//! Deterministic, version-gated Agent/provider projection.
//!
//! Planning is display-safe and performs no Secret or filesystem IO. Secret
//! resolution and private overlay materialization happen together immediately
//! before an Agent process is prepared.

use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};
use vibex_core::{
    AgentConfiguredModelBinding, AgentCredential, AgentCredentialControl, AgentCredentialKind,
    AgentCredentialStatus, AgentModelControl, AgentModelProviderBinding,
    AgentModelProviderBindingCreateRequest, AgentModelProviderBindingId,
    AgentModelProviderBindingListRequest, AgentModelProviderBindingStatus,
    AgentModelProviderBindingUpdateRequest, AgentProviderControl,
    AgentProviderProjectionCapability, AgentProviderProjectionCapabilityRequest,
    AgentProviderProjectionDescriptor, AgentProviderProjectionPlan, AgentProviderProjectionPreview,
    AgentProviderProjectionPreviewRequest, AgentProviderProjectionRegistry, AgentRuntimeProfile,
    AgentRuntimeProfileCreateRequest, AgentRuntimeProfileId, AgentRuntimeProfileUpdateRequest,
    ConfigOverlayStrategy, ManagedProjectionOverlay, ModelProviderCatalogEntry,
    ModelProviderCredentialReference, ModelProviderEndpoint, ModelProviderHeaderReference,
    ModelProviderHeaderValue, ModelProviderHeaderVariable, ModelProviderProfile,
    ModelProviderProfileCreateRequest, ModelProviderProfileId, ModelProviderProfileUpdateRequest,
    ModelProviderProxyPolicy, ProjectionAuthState, ProjectionDescriptorMatch,
    ProjectionEvidenceState, ProjectionOverlayPreview, ProjectionSecretEnvReference,
    ProjectionTargetKind, ProjectionTargetPreview, ProjectionVerificationState,
    ProviderBindingMetadata, ProviderCredentialSecretMutationRequest, ProviderModelCapabilities,
    ProviderModelReasoningEfforts, ProviderReasoningEffortLevel, ProviderSecretBackend,
    ProviderSecretSetupState, ProviderSwitchBehavior, RequestId, SessionHeaderEnv, VibexError,
    VibexResult, unix_timestamp_ms,
};
use vibex_db::{
    AgentModelProviderBindingRepository, AgentRuntimeProfileRepository,
    ModelProviderAccountStateRepository, ModelProviderProfileRepository,
    ProviderProjectionCompatibilityRepository,
};

use super::{ProviderConfigService, secrets};

const MAX_WORKSPACE_KEY_LEN: usize = 192;
const PROJECTION_FINGERPRINT_DOMAIN: &str = "vibex/provider-projection-plan/v1";
const PROJECTION_RUNTIME_DIR: &str = "provider-projections";
const OPENCODE_CONFIG_ENV: &str = "OPENCODE_CONFIG_CONTENT";
const OPENCODE_SECRET_ENV: &str = "VIBEX_OPENCODE_PROVIDER_API_KEY";
/// Vibex-managed OpenCode primary agent. The `opencode acp` server advertises
/// every primary agent as a session mode, so this is how Vibex exposes an
/// explicit auto-accept choice in the Agent session mode selector. The name is
/// namespaced to avoid colliding with user-defined agents.
const OPENCODE_AUTO_ACCEPT_AGENT_ID: &str = "vibex-auto";
const CODEX_MODEL_PROVIDER_ENV: &str = "MODEL_PROVIDER";
const CODEX_DEFAULT_AUTH_REQUEST_ENV: &str = "DEFAULT_AUTH_REQUEST";
const CODEX_DEFAULT_API_KEY_AUTH_REQUEST: &str = r#"{"methodId":"api-key"}"#;
const CODEX_PROVIDER_ORIGINATOR: &str = "codex_cli_rs";
/// The catalogue Codex reads its `model/list` from, relative to `CODEX_HOME`.
///
/// A profile that declares thinking levels for an alias Model needs one: the
/// bundled catalogue only describes OpenAI's own model ids, so codex-acp has no
/// effort list to publish for `daily` or `local` and never renders the control.
const CODEX_MODEL_CATALOG_FILE: &str = "vibex-models.json";
/// Developer instructions every projected catalogue entry carries.
///
/// The catalogue replaces Codex's own, and an entry without a prompt leaves the
/// session without a system prompt at all. This is the reduced prompt Codex
/// itself assembles for a model it does not know: it names the same tools and
/// the same working rules, and it is byte-identical to the prompt an alias
/// Model receives today, so projecting a catalogue does not rewrite the
/// instructions a session runs under.
const CODEX_MODEL_INSTRUCTIONS: &str = include_str!("../assets/codex-model-instructions.md");
/// The context window a Model that declares none is projected with.
const CODEX_DEFAULT_CONTEXT_WINDOW: u64 = 272_000;
const CLAUDE_AGENT_ID: &str = "claude";
const CLAUDE_API_KEY_ENV: &str = "ANTHROPIC_API_KEY";
const CLAUDE_AUTH_TOKEN_ENV: &str = "ANTHROPIC_AUTH_TOKEN";
/// The file a terminal-mode Claude Code session passes through `--settings`.
///
/// It lives beside the projection's other private files because it carries the
/// resolved credential: Claude Code must read it from a 0600 file, never from a
/// JSON string in the argv.
const CLAUDE_TERMINAL_SETTINGS_FILE: &str = "claude-terminal-settings.json";
const OVERLAY_SECRET_PLACEHOLDER_PREFIX: &str = "__VIBEX_SECRET_ENV_";
const OVERLAY_SECRET_PLACEHOLDER_SUFFIX: &str = "__";

#[derive(Clone, PartialEq, Eq)]
pub struct ResolvedProjectionSecret(String);

impl ResolvedProjectionSecret {
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ResolvedProjectionSecret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("[redacted]")
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct ResolvedProjectionSecretEnv {
    pub key: String,
    pub value: ResolvedProjectionSecret,
}

impl fmt::Debug for ResolvedProjectionSecretEnv {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ResolvedProjectionSecretEnv")
            .field("key", &self.key)
            .field("value", &"[redacted]")
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct ResolvedAgentProviderProjection {
    pub binding_id: AgentModelProviderBindingId,
    pub non_secret_env: BTreeMap<String, String>,
    pub secret_env: Vec<ResolvedProjectionSecretEnv>,
    pub overlay_root: PathBuf,
    pub overlay_files: Vec<PathBuf>,
    pub process_args: Vec<String>,
    pub session_config: Vec<ProviderBindingMetadata>,
    pub effective_model: Option<String>,
    pub switch_behavior: ProviderSwitchBehavior,
    pub fingerprint: String,
    /// Environment keys referenced by the projected route's dynamic request
    /// headers, in stable order. The launch fills them with the current Vibex
    /// session id when the Agent process is session-scoped.
    pub session_env_keys: Vec<String>,
    /// Environment variables whose value is a request-header list carrying the
    /// current session id. The launch substitutes the id when the Agent process
    /// is session-scoped.
    pub session_header_env: Vec<SessionHeaderEnv>,
}

/// Stable, non-secret launch identity for a legacy provider profile binding.
/// A missing compatibility binding is represented as `None` by the service
/// method that creates this value, so ordinary ACP profiles retain their
/// existing environment-only launch path.
#[derive(Clone)]
pub struct LegacyAgentProviderProjectionRuntimePlan {
    pub plan: AgentProviderProjectionPlan,
    pub non_secret_env: BTreeMap<String, String>,
    pub process_args: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyAgentProviderModelIdProjection {
    pub product_model_id: String,
    pub runtime_model_id: String,
    /// Additional runtime spellings the Agent may report back for this Model
    /// even though `runtime_model_id` is the spelling Vibex sends.
    ///
    /// An Agent that qualifies its own option ids can echo a value the
    /// projected form never produced. The projected form stays authoritative
    /// on the way out — an older Adapter rejects the qualified spelling — so
    /// these are read-back aliases only and never become a wire value.
    pub runtime_model_id_aliases: Vec<String>,
}

impl ResolvedAgentProviderProjection {
    pub fn child_environment(&self) -> Vec<(String, String)> {
        self.non_secret_env
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .chain(
                self.secret_env
                    .iter()
                    .map(|entry| (entry.key.clone(), entry.value.expose().to_string())),
            )
            .collect()
    }

    /// Writes the settings file a terminal-mode Claude Code session loads.
    ///
    /// Claude Code applies `~/.claude/settings.json`'s `env` block *after* the
    /// subprocess environment, so a Provider Profile's projected endpoint and
    /// credential lose to whatever the reader's own file defines. `--settings`
    /// is a command-line argument and is applied after that file, so restating
    /// the projection's environment there is what makes the selected Provider
    /// authoritative for a terminal session, the way `_meta.claudeCode` is for
    /// an ACP one.
    ///
    /// Returns `None` when the projection carries no environment to restate, so
    /// a Profile that projects nothing does not get a pointless file. The file
    /// is written into the projection's private directory with mode 0600; a
    /// caller must pass the path, never the JSON, because the content includes
    /// the resolved credential.
    pub fn write_claude_terminal_settings(&self) -> VibexResult<Option<PathBuf>> {
        let environment = self.child_environment();
        if environment.is_empty() {
            return Ok(None);
        }
        let settings = serde_json::json!({
            "env": environment.into_iter().collect::<BTreeMap<_, _>>(),
        });
        let path = self.overlay_root.join(CLAUDE_TERMINAL_SETTINGS_FILE);
        write_private_file_atomic(&path, settings.to_string().as_bytes())?;
        Ok(Some(path))
    }
}

impl fmt::Debug for ResolvedAgentProviderProjection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ResolvedAgentProviderProjection")
            .field("binding_id", &self.binding_id)
            .field(
                "non_secret_env_keys",
                &self.non_secret_env.keys().collect::<Vec<_>>(),
            )
            .field(
                "secret_env_keys",
                &self
                    .secret_env
                    .iter()
                    .map(|entry| entry.key.as_str())
                    .collect::<Vec<_>>(),
            )
            .field("overlay_file_count", &self.overlay_files.len())
            .field("process_arg_count", &self.process_args.len())
            .field("effective_model", &self.effective_model)
            .field("switch_behavior", &self.switch_behavior)
            .field("fingerprint", &self.fingerprint)
            .field("session_env_keys", &self.session_env_keys)
            .finish()
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct AgentProviderProjectionEngine;

impl AgentProviderProjectionEngine {
    /// Resolve the non-secret portion of a projection without materializing
    /// overlay files or looking up credentials. Process snapshots use this
    /// same calculation as the eventual launch so their fingerprint remains
    /// stable across acquisition and spawn.
    pub fn non_secret_environment_for_plan(
        plan: &AgentProviderProjectionPlan,
        runtime_root: &Path,
        workspace_key: &str,
    ) -> VibexResult<BTreeMap<String, String>> {
        validate_workspace_key(workspace_key)?;
        let overlay_root = projection_overlay_root(runtime_root, &plan.binding_id, workspace_key);
        let mut non_secret_env = plan.non_secret_env.clone();
        if let Some(key) = plan.runtime_home_env_key.as_deref() {
            non_secret_env.insert(
                key.to_string(),
                runtime_home_env_value(key, &overlay_root, &plan.overlay_files),
            );
            if key == "JCODE_HOME" {
                non_secret_env.insert(
                    "JCODE_SOCKET".to_string(),
                    jcode_isolated_socket_path(&overlay_root),
                );
            }
        }
        Ok(non_secret_env)
    }

    /// Resolve launch argument templates without resolving credentials or
    /// writing files. The returned paths are deterministic for a binding and
    /// workspace, so process snapshots and actual launches share one identity.
    pub fn process_args_for_plan(
        plan: &AgentProviderProjectionPlan,
        runtime_root: &Path,
        workspace_key: &str,
    ) -> VibexResult<Vec<String>> {
        validate_workspace_key(workspace_key)?;
        let overlay_root = projection_overlay_root(runtime_root, &plan.binding_id, workspace_key);
        Ok(process_args_for_overlay_root(
            &plan.process_args,
            &overlay_root,
        ))
    }

    pub fn plan(
        model_provider: &ModelProviderProfile,
        runtime: &AgentRuntimeProfile,
        binding: &AgentModelProviderBinding,
        descriptor: &AgentProviderProjectionDescriptor,
        workspace_key: &str,
    ) -> VibexResult<AgentProviderProjectionPlan> {
        validate_workspace_key(workspace_key)?;
        model_provider.validate()?;
        runtime.validate()?;
        binding.validate()?;
        descriptor.validate()?;
        if binding.agent_id != runtime.version_identity.route.agent_id
            || binding.runtime_profile_id != runtime.id
            || binding.model_provider_profile_id.as_ref() != Some(&model_provider.id)
            || binding.projection_descriptor_id != descriptor.id
            || binding.agent_id != descriptor.route.agent_id
            || runtime.version_identity.route != descriptor.route
        {
            return Err(VibexError::validation(
                "agent_projection_input_mismatch",
                "projection input entities do not describe the same Agent binding",
            ));
        }
        if !descriptor.model_interfaces.is_empty() {
            binding.validate_against_descriptor(descriptor)?;
        }

        let selected_model = selected_model(model_provider, binding)?;
        let endpoint = selected_endpoint(model_provider, binding, selected_model)?;
        let credential = selected_credential(model_provider, binding)?;
        if let Some(credential) = credential
            && !descriptor
                .credential_kinds
                .contains(&credential.credential.kind())
            && !descriptor.credential_kinds.is_empty()
        {
            return Err(VibexError::validation(
                "agent_projection_credential_kind_unsupported",
                "selected credential kind is not supported by the selected projection descriptor",
            ));
        }
        let effective_model = selected_model
            .map(|model| projected_runtime_model_id(model_provider, descriptor, model));

        let mut non_secret_env = binding.projection_overrides.non_secret_env.clone();
        let mut secret_env = Vec::new();
        let mut overlays = Vec::new();
        let mut session_config = Vec::new();
        let mut session_header_env = Vec::new();
        let mut targets = Vec::new();
        let mut diagnostics = Vec::new();

        project_provider_control(
            descriptor,
            model_provider,
            binding,
            endpoint,
            selected_model,
            &mut non_secret_env,
            &mut overlays,
            &mut session_config,
            &mut targets,
            &mut diagnostics,
        )?;
        project_credential_control(
            descriptor,
            model_provider,
            credential,
            &mut secret_env,
            &mut targets,
            &mut diagnostics,
        )?;
        project_model_control(
            descriptor,
            selected_model,
            &mut non_secret_env,
            &mut session_config,
            &mut targets,
        );
        apply_agent_projection_defaults(
            descriptor,
            model_provider,
            binding,
            selected_model,
            endpoint,
            &mut non_secret_env,
        );
        project_environment_headers(
            descriptor.route.agent_id.as_str(),
            &model_provider.headers,
            &mut non_secret_env,
            &mut session_header_env,
        );
        for overlay in agent_specific_overlays(
            descriptor,
            model_provider,
            binding,
            endpoint,
            selected_model,
            descriptor_secret_env_key(descriptor),
        )? {
            targets.push(ProjectionTargetPreview {
                field: "auth".to_string(),
                target_kind: ProjectionTargetKind::ManagedOverlay,
                target: overlay.relative_path.clone(),
                value_preview: "API key".to_string(),
                secret: overlay.contains_secret_reference,
            });
            overlays.push(overlay);
        }

        let runtime_home_env_key =
            private_home_env_key(descriptor.route.agent_id.as_str()).map(ToOwned::to_owned);
        let process_args = projection_process_arg_templates(descriptor.route.agent_id.as_str());

        if let ModelProviderProxyPolicy::Endpoint(proxy) = &model_provider.proxy_policy {
            non_secret_env.insert("HTTPS_PROXY".to_string(), proxy.clone());
            targets.push(ProjectionTargetPreview {
                field: "proxy".to_string(),
                target_kind: ProjectionTargetKind::Environment,
                target: "HTTPS_PROXY".to_string(),
                value_preview: endpoint_preview(proxy),
                secret: false,
            });
        }
        let header_names = model_provider
            .headers
            .iter()
            .map(|header| header.name.trim())
            .filter(|name| !name.is_empty())
            .collect::<Vec<_>>();
        if !header_names.is_empty() {
            let projected = projection_supports_request_headers(
                &descriptor.provider_control,
                descriptor.route.agent_id.as_str(),
            );
            session_config.push(ProviderBindingMetadata {
                key: "headerNames".to_string(),
                value: header_names.join(","),
            });
            targets.push(ProjectionTargetPreview {
                field: "headers".to_string(),
                target_kind: ProjectionTargetKind::AcpConfigOption,
                target: "provider request headers".to_string(),
                value_preview: if projected {
                    format!("{} configured", header_names.len())
                } else {
                    "not projected by this Agent".to_string()
                },
                secret: model_provider.headers.iter().any(|header| {
                    matches!(header.value, ModelProviderHeaderValue::SecretReference(_))
                }),
            });
            if !projected {
                diagnostics.push(ProviderBindingMetadata {
                    key: "agent_projection_header_unsupported".to_string(),
                    value: header_names.join(","),
                });
            } else if has_dynamic_headers(&model_provider.headers)
                && !projection_supports_dynamic_header(
                    &descriptor.provider_control,
                    descriptor.route.agent_id.as_str(),
                )
            {
                let dynamic_names = model_provider
                    .headers
                    .iter()
                    .filter(|header| header.value.dynamic_variable().is_some())
                    .map(|header| header.name.trim())
                    .collect::<Vec<_>>();
                diagnostics.push(ProviderBindingMetadata {
                    key: "agent_projection_header_dynamic_unsupported".to_string(),
                    value: dynamic_names.join(","),
                });
            }
        }

        let fingerprint = projection_fingerprint(
            model_provider,
            runtime,
            binding,
            descriptor,
            selected_model,
            &non_secret_env,
            &secret_env,
            &overlays,
            runtime_home_env_key.as_deref(),
            &process_args,
        )?;
        let overlay_previews = overlays
            .iter()
            .map(|overlay| ProjectionOverlayPreview {
                relative_path: overlay.relative_path.clone(),
                format: overlay.format.clone(),
                contains_secret_reference: overlay.contains_secret_reference,
            })
            .collect();
        let preview = AgentProviderProjectionPreview {
            schema_version: vibex_core::PROVIDER_PROJECTION_SCHEMA_VERSION,
            binding_id: binding.id.clone(),
            descriptor_id: descriptor.id.clone(),
            descriptor_version: descriptor.descriptor_version.clone(),
            evidence_state: descriptor.evidence.state,
            command_summary: command_summary(runtime),
            targets,
            overlay_files: overlay_previews,
            effective_model: effective_model.clone(),
            switch_behavior: descriptor.switch_behavior,
            projection_fingerprint: fingerprint.clone(),
            diagnostics: diagnostics.clone(),
        };
        Ok(AgentProviderProjectionPlan {
            binding_id: binding.id.clone(),
            descriptor_id: descriptor.id.clone(),
            non_secret_env,
            secret_env,
            overlay_files: overlays,
            runtime_home_env_key,
            process_args,
            session_config,
            effective_model,
            switch_behavior: descriptor.switch_behavior,
            fingerprint,
            preview,
            diagnostics,
            session_env_keys: ModelProviderHeaderReference::dynamic_variable_env_keys(
                &model_provider.headers,
            ),
            session_header_env,
            // The gateway ignores whatever credential the Agent sends and
            // authenticates to the upstream itself, so its Profile holds no
            // Secret. Without this the resolver saw a missing credential and
            // refused the launch with `agent_projection_secret_missing`.
            local_placeholder_secret: gateway_placeholder_secret(binding),
        })
    }

    pub fn resolve_and_materialize(
        plan: &AgentProviderProjectionPlan,
        runtime_root: &Path,
        workspace_key: &str,
    ) -> VibexResult<ResolvedAgentProviderProjection> {
        validate_workspace_key(workspace_key)?;
        let mut secret_env = Vec::with_capacity(plan.secret_env.len());
        for reference in &plan.secret_env {
            // A gateway Profile carries no real credential, so its Secret has no
            // stored value to resolve. The placeholder is what the Agent sends
            // and the gateway ignores; asking the secret store for it treated a
            // by-design absence as a missing credential and refused the launch.
            let value = match plan.local_placeholder_secret.as_deref() {
                Some(placeholder) => Some(placeholder.to_string()),
                None => secrets::resolve_provider_secret_reference(
                    reference.secret_reference.backend,
                    reference.secret_reference.setup_state,
                    &reference.secret_reference.lookup_key,
                )?,
            }
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| {
                VibexError::validation(
                    "agent_projection_secret_missing",
                    "required provider credential is not available",
                )
                .with_diagnostic("credentialId", reference.credential_id.as_str())
                .with_diagnostic("target", reference.key.as_str())
            })?;
            secret_env.push(ResolvedProjectionSecretEnv {
                key: reference.key.clone(),
                value: ResolvedProjectionSecret(value),
            });
        }

        ensure_private_directory(runtime_root)?;
        let binding_root = runtime_root.join(plan.binding_id.as_str());
        ensure_private_directory(&binding_root)?;
        let overlay_root = projection_overlay_root(runtime_root, &plan.binding_id, workspace_key);
        ensure_private_directory(&overlay_root)?;
        let mut overlay_files = Vec::with_capacity(plan.overlay_files.len());
        for overlay in &plan.overlay_files {
            let path = safe_overlay_path(&overlay_root, &overlay.relative_path)?;
            let content = materialize_overlay_secrets(overlay, &secret_env)?;
            write_private_file_atomic(&path, content.as_bytes())?;
            overlay_files.push(path);
        }
        let non_secret_env =
            Self::non_secret_environment_for_plan(plan, runtime_root, workspace_key)?;
        if let Some(socket_path) = non_secret_env.get("JCODE_SOCKET")
            && let Some(parent) = Path::new(socket_path).parent()
        {
            ensure_private_directory(parent)?;
        }
        let process_args = process_args_for_overlay_root(&plan.process_args, &overlay_root);
        Ok(ResolvedAgentProviderProjection {
            binding_id: plan.binding_id.clone(),
            non_secret_env,
            secret_env,
            overlay_root,
            overlay_files,
            process_args,
            session_config: plan.session_config.clone(),
            effective_model: plan.effective_model.clone(),
            switch_behavior: plan.switch_behavior,
            fingerprint: plan.fingerprint.clone(),
            session_env_keys: plan.session_env_keys.clone(),
            session_header_env: plan.session_header_env.clone(),
        })
    }
}

fn overlay_secret_placeholder(secret_env_key: &str) -> String {
    format!(
        "{OVERLAY_SECRET_PLACEHOLDER_PREFIX}{secret_env_key}{OVERLAY_SECRET_PLACEHOLDER_SUFFIX}"
    )
}

fn materialize_overlay_secrets(
    overlay: &ManagedProjectionOverlay,
    secrets: &[ResolvedProjectionSecretEnv],
) -> VibexResult<String> {
    if !overlay.contains_secret_reference
        || !overlay.content.contains(OVERLAY_SECRET_PLACEHOLDER_PREFIX)
    {
        return Ok(overlay.content.clone());
    }
    let content = match overlay.format.as_str() {
        "yaml" => {
            let mut value =
                serde_yaml::from_str::<serde_yaml::Value>(&overlay.content).map_err(|error| {
                    VibexError::validation(
                        "agent_projection_overlay_secret_decode_failed",
                        "managed overlay could not be decoded before Secret materialization",
                    )
                    .with_diagnostic("format", overlay.format.as_str())
                    .with_diagnostic("error", error.to_string())
                })?;
            for secret in secrets {
                replace_yaml_scalar(
                    &mut value,
                    &overlay_secret_placeholder(&secret.key),
                    secret.value.expose(),
                );
            }
            serde_yaml::to_string(&value).map_err(|error| {
                VibexError::validation(
                    "agent_projection_overlay_secret_encode_failed",
                    "managed overlay could not be encoded after Secret materialization",
                )
                .with_diagnostic("format", overlay.format.as_str())
                .with_diagnostic("error", error.to_string())
            })?
        }
        "toml" => {
            let mut value = toml::from_str::<toml::Value>(&overlay.content).map_err(|error| {
                VibexError::validation(
                    "agent_projection_overlay_secret_decode_failed",
                    "managed overlay could not be decoded before Secret materialization",
                )
                .with_diagnostic("format", overlay.format.as_str())
                .with_diagnostic("error", error.to_string())
            })?;
            for secret in secrets {
                replace_toml_scalar(
                    &mut value,
                    &overlay_secret_placeholder(&secret.key),
                    secret.value.expose(),
                );
            }
            toml::to_string(&value).map_err(|error| {
                VibexError::validation(
                    "agent_projection_overlay_secret_encode_failed",
                    "managed overlay could not be encoded after Secret materialization",
                )
                .with_diagnostic("format", overlay.format.as_str())
                .with_diagnostic("error", error.to_string())
            })?
        }
        "json" => {
            let mut value =
                serde_json::from_str::<serde_json::Value>(&overlay.content).map_err(|error| {
                    VibexError::validation(
                        "agent_projection_overlay_secret_decode_failed",
                        "managed overlay could not be decoded before Secret materialization",
                    )
                    .with_diagnostic("format", overlay.format.as_str())
                    .with_diagnostic("error", error.to_string())
                })?;
            for secret in secrets {
                replace_json_scalar(
                    &mut value,
                    &overlay_secret_placeholder(&secret.key),
                    secret.value.expose(),
                );
            }
            serde_json::to_string(&value).map_err(|error| {
                VibexError::validation(
                    "agent_projection_overlay_secret_encode_failed",
                    "managed overlay could not be encoded after Secret materialization",
                )
                .with_diagnostic("format", overlay.format.as_str())
                .with_diagnostic("error", error.to_string())
            })?
        }
        _ => {
            return Err(VibexError::capability(
                "agent_projection_overlay_secret_format_unsupported",
                "managed overlay Secret materialization is not supported for this format",
            ));
        }
    };
    if content.contains(OVERLAY_SECRET_PLACEHOLDER_PREFIX) {
        return Err(VibexError::validation(
            "agent_projection_overlay_secret_missing",
            "managed overlay references a Secret that was not resolved",
        ));
    }
    Ok(content)
}

fn replace_json_scalar(value: &mut serde_json::Value, marker: &str, replacement: &str) {
    match value {
        serde_json::Value::String(candidate) if candidate == marker => {
            *candidate = replacement.to_string();
        }
        serde_json::Value::Array(values) => {
            for value in values {
                replace_json_scalar(value, marker, replacement);
            }
        }
        serde_json::Value::Object(values) => {
            for value in values.values_mut() {
                replace_json_scalar(value, marker, replacement);
            }
        }
        _ => {}
    }
}

fn replace_toml_scalar(value: &mut toml::Value, marker: &str, replacement: &str) {
    match value {
        toml::Value::String(candidate) if candidate == marker => {
            *candidate = replacement.to_string();
        }
        toml::Value::Array(values) => {
            for value in values {
                replace_toml_scalar(value, marker, replacement);
            }
        }
        toml::Value::Table(values) => {
            for (_, value) in values.iter_mut() {
                replace_toml_scalar(value, marker, replacement);
            }
        }
        _ => {}
    }
}

fn replace_yaml_scalar(value: &mut serde_yaml::Value, marker: &str, replacement: &str) {
    match value {
        serde_yaml::Value::String(candidate) if candidate == marker => {
            *candidate = replacement.to_string();
        }
        serde_yaml::Value::Sequence(values) => {
            for value in values {
                replace_yaml_scalar(value, marker, replacement);
            }
        }
        serde_yaml::Value::Mapping(values) => {
            for value in values.values_mut() {
                replace_yaml_scalar(value, marker, replacement);
            }
        }
        serde_yaml::Value::Tagged(tagged) => {
            replace_yaml_scalar(&mut tagged.value, marker, replacement);
        }
        _ => {}
    }
}

impl ProviderConfigService {
    /// The shared Providers a reader created, without the machinery.
    ///
    /// The store holds three kinds of row that are not Providers anyone added:
    /// a per-kind `local default`占位, an `XXX ACP` launch config per Agent, and
    /// the gateway's own hidden Profile. They have to exist — the ACP runtime
    /// launches through the second, and the third is the gateway itself — but they
    /// are not what the Providers page is listing, and showing them made the page
    /// look like it contained Suppliers the reader never created.
    ///
    /// The legacy list has filtered these since it was written
    /// (`visible_model_provider_profiles`). This is the same filter for the shared
    /// side, which the v2 migration left out.
    pub fn list_visible_model_provider_profiles(&self) -> VibexResult<Vec<ModelProviderProfile>> {
        let conn = self.open_connection()?;
        let profiles = ModelProviderProfileRepository::list(&conn)?;
        let legacy_ids = vibex_db::ProviderProfileRepository::list_all(&conn)?
            .into_iter()
            .map(|profile| (profile.id.clone(), profile))
            .collect::<std::collections::BTreeMap<_, _>>();
        Ok(profiles
            .into_iter()
            .filter(|profile| {
                // The rules live on the legacy row: the shared shape has no place
                // for the role marker, and the local-default and ACP-scaffold
                // identifiers are legacy ids. A shared record that projects from
                // one of those is machinery too.
                profile
                    .legacy_provider_profile_id
                    .as_ref()
                    .and_then(|id| legacy_ids.get(id))
                    .is_none_or(|legacy| !crate::is_internal_profile_for_listing(legacy))
            })
            .collect())
    }

    pub fn list_model_provider_profiles(&self) -> VibexResult<Vec<ModelProviderProfile>> {
        let conn = self.open_connection()?;
        let mut profiles = ModelProviderProfileRepository::list(&conn)?;
        // A Key written before the mask existed still has to identify itself
        // without showing its credential id. Reading its Secret once fills the
        // mask in memory; the next replacement persists a fresh one.
        hydrate_provider_credential_masks(&mut profiles);
        Ok(profiles)
    }

    pub fn create_model_provider_profile(
        &self,
        request: ModelProviderProfileCreateRequest,
    ) -> VibexResult<ModelProviderProfile> {
        let now = unix_timestamp_ms().max(1);
        let mut credentials = request.credentials;
        for credential in &mut credentials {
            credential.revision = credential.revision.max(1);
        }
        let profile = ModelProviderProfile {
            id: ModelProviderProfileId::new(),
            legacy_provider_profile_id: None,
            display_name: request.display_name,
            vendor_hint: request.vendor_hint,
            endpoints: request.endpoints,
            proxy_policy: request.proxy_policy,
            credentials,
            configured_models: request.configured_models,
            default_model_id: request.default_model_id,
            headers: request.headers,
            metadata: request.metadata,
            status: request.status,
            revision: 1,
            created_at_ms: now,
            updated_at_ms: now,
            deleted_at_ms: None,
        };
        let conn = self.open_connection()?;
        ModelProviderProfileRepository::insert(&conn, &profile)?;
        // A Provider created here has no legacy row on purpose. A shared Provider
        // is not owned by an Agent, and it may carry several protocols at once —
        // so which Agent's launch contract it corresponds to is undecidable at
        // creation time. Borrowing an Agent here was the bug the global
        // Providers page hit: a Provider whose protocol that Agent cannot speak
        // was refused even though nothing about the Provider was wrong.
        //
        // The legacy row is created when an Agent binds the Provider, because
        // only then is there an Agent to project onto.
        Ok(profile)
    }

    /// Deletes a shared Provider and its bindings.
    ///
    /// The whole reason this exists separately from `delete_profile`: a Provider
    /// created on the global page has no legacy row, so the legacy delete path has
    /// nothing to reach. Both end up marking the same records; only the entry
    /// point differs.
    pub fn delete_model_provider_profile(
        &self,
        provider_id: &ModelProviderProfileId,
    ) -> VibexResult<()> {
        let conn = self.open_connection()?;
        // The delete retires every launch row behind this Provider, and those
        // rows are what each Agent's pages and selectors read. Announcing only a
        // record the caller never listed left those rows alive in the UI.
        let mut retired =
            AgentModelProviderBindingRepository::list_for_model_provider(&conn, provider_id)?
                .into_iter()
                .filter_map(|binding| binding.legacy_provider_profile_id)
                .collect::<Vec<_>>();
        if let Some(legacy_id) = ModelProviderProfileRepository::get(&conn, provider_id)?
            .and_then(|profile| profile.legacy_provider_profile_id)
        {
            retired.push(legacy_id);
        }
        ModelProviderProfileRepository::soft_delete(&conn, provider_id, unix_timestamp_ms())?;
        for legacy_id in &retired {
            self.notify_profile_deleted(legacy_id);
        }
        Ok(())
    }

    pub fn update_model_provider_profile(
        &self,
        request: ModelProviderProfileUpdateRequest,
    ) -> VibexResult<ModelProviderProfile> {
        let mut profile = request.profile;
        // The request carries the revision observed by the client. The
        // repository owns the write contract and requires the replacement
        // record to advance exactly once from that expected revision. Keep
        // that calculation here so remote clients do not need to manufacture
        // a second, derived revision before submitting a full profile.
        profile.revision = request.expected_revision.saturating_add(1);
        profile.updated_at_ms = unix_timestamp_ms().max(profile.updated_at_ms.saturating_add(1));
        let conn = self.open_connection()?;
        let previous = ModelProviderProfileRepository::get(&conn, &profile.id)?;
        let updated =
            ModelProviderProfileRepository::update(&conn, &profile, request.expected_revision)?;
        // An authentication failure never expires on its own. A change to how
        // the Provider is reached or authenticated makes that old verdict
        // stale, so it has to be cleared; otherwise repairing the endpoint or
        // auth header would still leave every Key refused until the user
        // replaced the Secret.
        if let Some(previous) = previous
            && provider_auth_surface_changed(&previous, &updated)
        {
            for credential in &updated.credentials {
                ModelProviderAccountStateRepository::clear_cooldown(
                    &conn,
                    &updated.id,
                    &credential.id,
                )?;
            }
        }
        self.refresh_bindings_for_model_provider(&conn, &updated.id)?;
        Ok(updated)
    }

    pub fn list_agent_runtime_profiles(
        &self,
        agent_id: &vibex_core::AgentId,
    ) -> VibexResult<Vec<AgentRuntimeProfile>> {
        let conn = self.open_connection()?;
        AgentRuntimeProfileRepository::list_for_agent(&conn, agent_id)
    }

    pub fn create_agent_runtime_profile(
        &self,
        request: AgentRuntimeProfileCreateRequest,
    ) -> VibexResult<AgentRuntimeProfile> {
        let now = unix_timestamp_ms().max(1);
        let profile = AgentRuntimeProfile {
            id: AgentRuntimeProfileId::new(),
            legacy_provider_profile_id: None,
            version_identity: request.version_identity,
            command: request.command,
            args: request.args,
            safe_env_references: request.safe_env_references,
            cwd_template: request.cwd_template,
            process_strategy: request.process_strategy,
            runtime_home_strategy: request.runtime_home_strategy,
            host_capabilities: request.host_capabilities,
            resource_policy: request.resource_policy,
            models: request.models,
            modes: request.modes,
            features: request.features,
            disabled_tools: request.disabled_tools,
            revision: 1,
            created_at_ms: now,
            updated_at_ms: now,
            deleted_at_ms: None,
        };
        let conn = self.open_connection()?;
        AgentRuntimeProfileRepository::insert(&conn, &profile)?;
        Ok(profile)
    }

    pub fn update_agent_runtime_profile(
        &self,
        request: AgentRuntimeProfileUpdateRequest,
    ) -> VibexResult<AgentRuntimeProfile> {
        let mut profile = request.profile;
        profile.updated_at_ms = unix_timestamp_ms().max(profile.updated_at_ms.saturating_add(1));
        let conn = self.open_connection()?;
        let updated =
            AgentRuntimeProfileRepository::update(&conn, &profile, request.expected_revision)?;
        self.refresh_bindings_for_runtime(&conn, &updated.id)?;
        Ok(updated)
    }

    pub fn list_agent_model_provider_bindings(
        &self,
        request: AgentModelProviderBindingListRequest,
    ) -> VibexResult<Vec<AgentModelProviderBinding>> {
        let conn = self.open_connection()?;
        match (request.agent_id, request.model_provider_profile_id) {
            (Some(agent_id), Some(provider_id)) => Ok(
                AgentModelProviderBindingRepository::list_for_agent(&conn, &agent_id)?
                    .into_iter()
                    .filter(|binding| {
                        binding.model_provider_profile_id.as_ref() == Some(&provider_id)
                    })
                    .collect(),
            ),
            (Some(agent_id), None) => {
                AgentModelProviderBindingRepository::list_for_agent(&conn, &agent_id)
            }
            (None, Some(provider_id)) => {
                AgentModelProviderBindingRepository::list_for_model_provider(&conn, &provider_id)
            }
            (None, None) => Err(VibexError::validation(
                "agent_model_provider_binding_filter_missing",
                "binding list requires an Agent or model provider filter",
            )),
        }
    }

    /// Every binding, for a reader that aggregates across Agents.
    ///
    /// The Config Center's global Providers page answers "which Agents use this
    /// Provider", which is the inverse of both indexed lookups above. It is a
    /// separate entry point rather than an unfiltered call to
    /// [`Self::list_agent_model_provider_bindings`]: that one refuses a request
    /// naming neither an Agent nor a Provider, so a missing filter stays a
    /// caller bug instead of becoming a silent table scan.
    pub fn list_all_agent_model_provider_bindings(
        &self,
    ) -> VibexResult<Vec<AgentModelProviderBinding>> {
        let conn = self.open_connection()?;
        AgentModelProviderBindingRepository::list_all(&conn)
    }

    pub fn create_agent_model_provider_binding(
        &self,
        request: AgentModelProviderBindingCreateRequest,
    ) -> VibexResult<AgentModelProviderBinding> {
        let conn = self.open_connection()?;
        let runtime = require_runtime(&conn, &request.runtime_profile_id)?;
        let provider = require_model_provider(&conn, &request.model_provider_profile_id)?;
        if request.agent_id != runtime.version_identity.route.agent_id {
            return Err(VibexError::validation(
                "agent_model_provider_binding_agent_mismatch",
                "binding Agent does not match the selected runtime profile",
            ));
        }
        let resolution =
            AgentProviderProjectionRegistry::builtin()?.resolve(&runtime.version_identity)?;
        if request.projection_descriptor_id != resolution.descriptor.id {
            return Err(VibexError::validation(
                "agent_projection_descriptor_mismatch",
                "binding descriptor does not match the compatible runtime identity",
            ));
        }
        let now = unix_timestamp_ms().max(1);
        let mut binding = AgentModelProviderBinding {
            id: AgentModelProviderBindingId::new(),
            legacy_provider_profile_id: None,
            agent_id: request.agent_id,
            runtime_profile_id: request.runtime_profile_id,
            model_provider_profile_id: Some(request.model_provider_profile_id),
            projection_descriptor_id: request.projection_descriptor_id,
            projection_overrides: request.projection_overrides,
            configured_models: request.configured_models,
            // Carried from the request: these describe how this Agent calls the
            // Provider, so they cannot be derived from the shared record.
            account_alias: request.account_alias,
            reasoning_effort: request.reasoning_effort,
            provider_options: request.provider_options,
            projection_fingerprint: None,
            status: status_for_resolution(resolution.match_kind, &resolution.descriptor),
            verification: verification_from_descriptor(&resolution.descriptor),
            revision: 1,
            created_at_ms: now,
            updated_at_ms: now,
            deleted_at_ms: None,
        };
        let plan = AgentProviderProjectionEngine::plan(
            &provider,
            &runtime,
            &binding,
            &resolution.descriptor,
            "binding-create",
        )?;
        if binding.status == AgentModelProviderBindingStatus::Ready {
            binding.projection_fingerprint = Some(plan.fingerprint);
        }
        AgentModelProviderBindingRepository::insert(&conn, &binding)?;
        Ok(binding)
    }

    pub fn update_agent_model_provider_binding(
        &self,
        request: AgentModelProviderBindingUpdateRequest,
    ) -> VibexResult<AgentModelProviderBinding> {
        let conn = self.open_connection()?;
        let existing = AgentModelProviderBindingRepository::get(&conn, &request.binding.id)?
            .ok_or_else(|| {
                VibexError::validation(
                    "agent_model_provider_binding_not_found",
                    "Agent model provider binding was not found",
                )
            })?;
        let runtime = require_runtime(&conn, &request.binding.runtime_profile_id)?;
        // A projection only exists when both halves do: there is no endpoint to
        // describe for an Agent that authenticates as itself.
        let provider =
            optional_model_provider(&conn, request.binding.model_provider_profile_id.as_ref())?
                .ok_or_else(|| {
                    VibexError::validation(
                        "agent_projection_requires_provider",
                        "a projection cannot be written for a binding with no Provider",
                    )
                })?;
        let resolution =
            AgentProviderProjectionRegistry::builtin()?.resolve(&runtime.version_identity)?;
        if request.binding.projection_descriptor_id != resolution.descriptor.id {
            return Err(VibexError::validation(
                "agent_projection_descriptor_mismatch",
                "binding descriptor does not match the compatible runtime identity",
            ));
        }
        let mut binding = request.binding;
        binding.revision = request.expected_revision.saturating_add(1);
        binding.updated_at_ms = unix_timestamp_ms().max(existing.updated_at_ms.saturating_add(1));
        binding.projection_fingerprint = existing.projection_fingerprint.clone();
        binding.verification = verification_from_descriptor(&resolution.descriptor);
        let plan = AgentProviderProjectionEngine::plan(
            &provider,
            &runtime,
            &binding,
            &resolution.descriptor,
            "binding-update",
        )?;
        apply_stale_state(&mut binding, &plan.fingerprint, resolution.match_kind);
        AgentModelProviderBindingRepository::update(&conn, &binding, request.expected_revision)
    }

    pub fn agent_provider_projection_capability(
        &self,
        request: AgentProviderProjectionCapabilityRequest,
    ) -> VibexResult<AgentProviderProjectionCapability> {
        let conn = self.open_connection()?;
        let runtime = require_runtime(&conn, &request.runtime_profile_id)?;
        let resolution =
            AgentProviderProjectionRegistry::builtin()?.resolve(&runtime.version_identity)?;
        let auth_state = request
            .binding_id
            .as_ref()
            .map(|binding_id| require_binding(&conn, binding_id))
            .transpose()?
            .map(|binding| {
                optional_model_provider(&conn, binding.model_provider_profile_id.as_ref())
            })
            .transpose()?
            .flatten()
            .as_ref()
            .map_or(ProjectionAuthState::Unknown, projection_auth_state);
        Ok(AgentProviderProjectionCapability::from_resolution(
            &runtime.version_identity,
            &resolution,
            auth_state,
        ))
    }

    pub fn preview_agent_provider_projection(
        &self,
        request: AgentProviderProjectionPreviewRequest,
    ) -> VibexResult<AgentProviderProjectionPreview> {
        Ok(self.plan_agent_provider_projection(&request)?.preview)
    }

    pub fn plan_agent_provider_projection(
        &self,
        request: &AgentProviderProjectionPreviewRequest,
    ) -> VibexResult<AgentProviderProjectionPlan> {
        let conn = self.open_connection()?;
        let (provider, runtime, binding, descriptor) =
            load_projection_input(&conn, &request.binding_id)?;
        AgentProviderProjectionEngine::plan(
            &provider,
            &runtime,
            &binding,
            &descriptor,
            &request.workspace_key,
        )
    }

    pub fn resolve_agent_provider_projection(
        &self,
        request: &AgentProviderProjectionPreviewRequest,
    ) -> VibexResult<ResolvedAgentProviderProjection> {
        let plan = self.plan_agent_provider_projection(request)?;
        let runtime_root = self.projection_runtime_root()?;
        AgentProviderProjectionEngine::resolve_and_materialize(
            &plan,
            &runtime_root,
            &request.workspace_key,
        )
    }

    pub fn resolve_legacy_agent_provider_projection(
        &self,
        provider_profile_id: &vibex_core::ProviderProfileId,
        workspace_key: &str,
    ) -> VibexResult<ResolvedAgentProviderProjection> {
        let plan =
            self.plan_legacy_agent_provider_projection(provider_profile_id, workspace_key)?;
        let runtime_root = self.projection_runtime_root()?;
        AgentProviderProjectionEngine::resolve_and_materialize(&plan, &runtime_root, workspace_key)
    }

    /// Return the projection launch identity when a legacy profile is backed
    /// by an Agent/model-provider binding. ACP profiles that have not been
    /// migrated into that compatibility path deliberately return `None`.
    pub fn legacy_agent_provider_projection_runtime_plan(
        &self,
        provider_profile_id: &vibex_core::ProviderProfileId,
        workspace_key: &str,
    ) -> VibexResult<Option<LegacyAgentProviderProjectionRuntimePlan>> {
        let plan =
            match self.plan_legacy_agent_provider_projection(provider_profile_id, workspace_key) {
                Ok(plan) => plan,
                Err(error) if error.code == "agent_projection_legacy_binding_missing" => {
                    return Ok(None);
                }
                Err(error) => return Err(error),
            };
        let runtime_root = self.projection_runtime_root()?;
        let non_secret_env = AgentProviderProjectionEngine::non_secret_environment_for_plan(
            &plan,
            &runtime_root,
            workspace_key,
        )?;
        let process_args = AgentProviderProjectionEngine::process_args_for_plan(
            &plan,
            &runtime_root,
            workspace_key,
        )?;
        Ok(Some(LegacyAgentProviderProjectionRuntimePlan {
            plan,
            non_secret_env,
            process_args,
        }))
    }

    /// Maps product-facing configured model ids to the exact ids understood by
    /// the selected Agent projection. OpenCode namespaces models by the
    /// generated provider id; other projections retain their declared Agent id.
    pub fn legacy_agent_provider_model_id_projections(
        &self,
        provider_profile_id: &vibex_core::ProviderProfileId,
    ) -> VibexResult<Option<Vec<LegacyAgentProviderModelIdProjection>>> {
        let conn = self.open_connection()?;
        let Some(binding) =
            AgentModelProviderBindingRepository::get_by_legacy_profile(&conn, provider_profile_id)?
        else {
            return Ok(None);
        };
        let (provider, _, binding, descriptor) = load_projection_input(&conn, &binding.id)?;
        Ok(Some(legacy_model_id_projection_entries(
            &provider,
            &descriptor,
            &binding,
        )))
    }

    /// The provider key an Agent's projected model ids are namespaced under.
    ///
    /// pi's adapter addresses a model as `<provider>/<id>` and reads the first
    /// path segment as the provider. A Model the binding's projection does not
    /// carry — a selection that survived a Model edit — would otherwise travel
    /// bare and pi would resolve it against the wrong provider, or reject it
    /// when the id itself contains a `/`. Returning the namespace lets the
    /// runtime qualify such an id.
    pub fn legacy_agent_provider_model_id_namespace(
        &self,
        provider_profile_id: &vibex_core::ProviderProfileId,
    ) -> VibexResult<Option<String>> {
        let conn = self.open_connection()?;
        let Some(binding) =
            AgentModelProviderBindingRepository::get_by_legacy_profile(&conn, provider_profile_id)?
        else {
            return Ok(None);
        };
        let (provider, _, _, descriptor) = load_projection_input(&conn, &binding.id)?;
        if !matches!(
            descriptor.provider_control,
            AgentProviderControl::ManagedConfigOverlay {
                strategy: ConfigOverlayStrategy::PiModelsJson
                    | ConfigOverlayStrategy::KimchiModelsJson
                    | ConfigOverlayStrategy::OmpModelsJson
            }
        ) && !matches!(
            descriptor.model_control,
            AgentModelControl::ManagedConfigOverlay {
                strategy: ConfigOverlayStrategy::PiModelsJson
                    | ConfigOverlayStrategy::KimchiModelsJson
                    | ConfigOverlayStrategy::OmpModelsJson
            }
        ) {
            return Ok(None);
        }
        Ok(Some(sanitize_provider_id(
            provider
                .vendor_hint
                .as_deref()
                .unwrap_or_else(|| provider.id.as_str()),
        )))
    }

    pub fn plan_legacy_agent_provider_projection(
        &self,
        provider_profile_id: &vibex_core::ProviderProfileId,
        workspace_key: &str,
    ) -> VibexResult<AgentProviderProjectionPlan> {
        let conn = self.open_connection()?;
        let binding =
            AgentModelProviderBindingRepository::get_by_legacy_profile(&conn, provider_profile_id)?
                .ok_or_else(|| {
                    VibexError::validation(
                        "agent_projection_legacy_binding_missing",
                        "legacy provider profile has no projection binding",
                    )
                })?;
        drop(conn);
        self.plan_agent_provider_projection(&AgentProviderProjectionPreviewRequest {
            binding_id: binding.id,
            workspace_key: workspace_key.to_string(),
        })
    }

    /// Adds one API key to a shared Provider Profile.
    ///
    /// The reference is created first with a placeholder, then the value is
    /// written through the same store the rest of the secrets use, so the
    /// plaintext never enters the profile row. A failure to store the value
    /// removes the reference again rather than leaving a Key that cannot work.
    pub fn add_model_provider_credential(
        &self,
        request: vibex_core::AddModelProviderCredentialRequest,
    ) -> VibexResult<ModelProviderProfile> {
        let value = request.value.trim();
        if value.is_empty() {
            return Err(VibexError::validation(
                "model_provider_credential_empty",
                "an API key must not be empty",
            ));
        }
        let display_name = request
            .display_name
            .map(|name| name.trim().to_string())
            .filter(|name| !name.is_empty())
            .unwrap_or_default();
        let masked_hint = vibex_core::masked_secret_hint(value);
        let conn = self.open_connection()?;
        let mut profile = require_model_provider(&conn, &request.model_provider_profile_id)?;
        let credential_id = RequestId::new();
        let lookup_key = format!("vibex-provider-secret-{}", credential_id.as_str());
        secrets::store_provider_secret(&lookup_key, value)?;
        let backend = secrets::provider_secret_write_backend();
        profile.credentials.push(ModelProviderCredentialReference {
            id: credential_id,
            display_name,
            masked_hint,
            status: AgentCredentialStatus::Ready,
            credential: AgentCredential::ApiKey {
                secret: vibex_core::ProjectionSecretReference {
                    id: RequestId::new(),
                    backend,
                    setup_state: ProviderSecretSetupState::Available,
                    lookup_key,
                    redacted_hint: secrets::provider_secret_storage_hint(backend).to_string(),
                    revision: 1,
                    legacy_secret_reference_id: None,
                },
                target_hint: None,
            },
            revision: 1,

            models: Vec::new(),
            proxy_url: None,
        });
        let expected = profile.revision;
        profile.revision = expected.saturating_add(1);
        profile.updated_at_ms = unix_timestamp_ms().max(profile.updated_at_ms.saturating_add(1));
        let updated = ModelProviderProfileRepository::update(&conn, &profile, expected)?;
        self.refresh_bindings_for_model_provider(&conn, &updated.id)?;
        Ok(updated)
    }

    /// Removes one key from a shared Provider Profile.
    ///
    /// The stored Secret is deleted too: leaving it behind would keep a value
    /// the user asked to remove. The last Key may be removed, which simply
    /// leaves the Provider unable to answer until another is added.
    pub fn remove_model_provider_credential(
        &self,
        request: vibex_core::RemoveModelProviderCredentialRequest,
    ) -> VibexResult<ModelProviderProfile> {
        let conn = self.open_connection()?;
        let mut profile = require_model_provider(&conn, &request.model_provider_profile_id)?;
        let Some(credential) = profile
            .credentials
            .iter()
            .find(|credential| credential.id == request.credential_id)
            .cloned()
        else {
            return Err(VibexError::validation(
                "model_provider_credential_not_found",
                "model provider credential was not found",
            ));
        };
        if let Some(reference) = credential.credential.secret_reference()
            && secrets::is_local_secret_backend(reference.backend)
        {
            let _ = secrets::delete_provider_secret(&reference.lookup_key);
        }
        profile
            .credentials
            .retain(|candidate| candidate.id != request.credential_id);
        let expected = profile.revision;
        profile.revision = expected.saturating_add(1);
        profile.updated_at_ms = unix_timestamp_ms().max(profile.updated_at_ms.saturating_add(1));
        let updated = ModelProviderProfileRepository::update(&conn, &profile, expected)?;
        self.refresh_bindings_for_model_provider(&conn, &updated.id)?;
        Ok(updated)
    }

    pub fn mutate_provider_credential_secret(
        &self,
        request: ProviderCredentialSecretMutationRequest,
    ) -> VibexResult<ModelProviderProfile> {
        let conn = self.open_connection()?;
        let mut profile = require_model_provider(&conn, &request.model_provider_profile_id)?;
        if !request.touched {
            return Ok(profile);
        }
        let credential = profile
            .credentials
            .iter_mut()
            .find(|credential| credential.id == request.credential_id)
            .ok_or_else(|| {
                VibexError::validation(
                    "model_provider_credential_not_found",
                    "model provider credential was not found",
                )
            })?;
        let secret = credential
            .credential
            .secret_reference()
            .cloned()
            .ok_or_else(|| {
                VibexError::validation(
                    "model_provider_credential_secret_unsupported",
                    "selected credential does not use a host-managed Secret value",
                )
            })?;
        let next_value = request
            .value
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        if !request.clear && next_value.is_none() {
            return Err(VibexError::validation(
                "model_provider_credential_secret_empty",
                "an explicitly touched Secret must contain a value or request clear",
            ));
        }

        let mut next_secret = secret.clone();
        if request.clear {
            if secrets::is_local_secret_backend(secret.backend) {
                secrets::delete_provider_secret(&secret.lookup_key)?;
            }
            next_secret.backend = ProviderSecretBackend::Placeholder;
            next_secret.setup_state = ProviderSecretSetupState::Missing;
            next_secret.redacted_hint = "not configured".to_string();
        } else if let Some(value) = next_value {
            let lookup_key = if secrets::is_local_secret_backend(secret.backend)
                && !secret.lookup_key.trim().is_empty()
            {
                secret.lookup_key.clone()
            } else {
                format!("vibex-provider-secret-{}", RequestId::new().as_str())
            };
            secrets::store_provider_secret(&lookup_key, value)?;
            let backend = secrets::provider_secret_write_backend();
            next_secret.backend = backend;
            next_secret.setup_state = ProviderSecretSetupState::Available;
            next_secret.lookup_key = lookup_key;
            next_secret.redacted_hint = secrets::provider_secret_storage_hint(backend).to_string();
        }
        next_secret.revision = next_secret.revision.saturating_add(1).max(1);
        replace_credential_secret(&mut credential.credential, next_secret)?;
        credential.status = if request.clear {
            AgentCredentialStatus::Missing
        } else {
            AgentCredentialStatus::Ready
        };
        credential.masked_hint = if request.clear {
            String::new()
        } else {
            next_value
                .map(vibex_core::masked_secret_hint)
                .unwrap_or_default()
        };
        credential.revision = credential.revision.saturating_add(1).max(1);
        let expected_revision = profile.revision;
        profile.revision = profile.revision.saturating_add(1);
        profile.updated_at_ms = unix_timestamp_ms().max(profile.updated_at_ms.saturating_add(1));
        let updated = ModelProviderProfileRepository::update(&conn, &profile, expected_revision)?;
        // A new value is a new chance: an authentication failure never expires
        // on its own, so replacing the secret has to clear the state that keeps
        // the Key out of rotation. Clearing the value does not revive it.
        if !request.clear && next_value.is_some() {
            vibex_db::ModelProviderAccountStateRepository::clear_cooldown(
                &conn,
                &updated.id,
                &request.credential_id,
            )?;
        }
        self.refresh_bindings_for_model_provider(&conn, &updated.id)?;
        Ok(updated)
    }

    /// Reads one shared Provider credential's stored Secret on request.
    ///
    /// This is the single explicit reveal path. Ordinary profile reads carry
    /// only `masked_hint`, so a Key value never enters a list, a fingerprint,
    /// or a gateway request unless the user asked to see it.
    pub fn get_model_provider_credential_secret(
        &self,
        request: vibex_core::ModelProviderCredentialSecretRequest,
    ) -> VibexResult<vibex_core::ModelProviderCredentialSecretResponse> {
        let conn = self.open_connection()?;
        let profile = require_model_provider(&conn, &request.model_provider_profile_id)?;
        let credential = profile
            .credentials
            .iter()
            .find(|credential| credential.id == request.credential_id)
            .ok_or_else(|| {
                VibexError::validation(
                    "model_provider_credential_not_found",
                    "model provider credential was not found",
                )
            })?;
        let value = match credential.credential.secret_reference() {
            Some(reference) => secrets::resolve_provider_secret_reference(
                reference.backend,
                reference.setup_state,
                &reference.lookup_key,
            )?,
            None => None,
        };
        let masked_hint = if credential.masked_hint.is_empty() {
            value
                .as_deref()
                .map(vibex_core::masked_secret_hint)
                .unwrap_or_default()
        } else {
            credential.masked_hint.clone()
        };
        Ok(vibex_core::ModelProviderCredentialSecretResponse {
            model_provider_profile_id: profile.id,
            credential_id: credential.id.clone(),
            display_name: credential.display_label(),
            masked_hint,
            value,
        })
    }

    pub(crate) fn sync_legacy_projection(
        &self,
        conn: &vibex_db::DbConnection,
        legacy: &vibex_core::ProviderProfile,
    ) -> VibexResult<bool> {
        let previous_model_provider =
            ModelProviderProfileRepository::get_by_legacy_profile(conn, &legacy.id)?;
        let previous_agent_runtime =
            AgentRuntimeProfileRepository::get_by_legacy_profile(conn, &legacy.id)?;
        let previous_binding =
            AgentModelProviderBindingRepository::get_by_legacy_profile(conn, &legacy.id)?;
        // An explicit write: this runs when a v1 entry point edits a Profile, and
        // the edit has to reach the authoritative record. A backfill must not
        // overwrite it, an edit must.
        let records =
            ProviderProjectionCompatibilityRepository::sync_legacy_profile_from_edit(conn, legacy)?;
        let projection_rows_changed = previous_model_provider.as_ref()
            != Some(&records.model_provider)
            || previous_agent_runtime.as_ref() != Some(&records.agent_runtime)
            || previous_binding.as_ref() != Some(&records.binding);
        let projection_state_changed = self.refresh_one_binding(conn, records.binding)?;
        Ok(projection_rows_changed || projection_state_changed)
    }

    pub(crate) fn mark_legacy_projection_deleted(
        &self,
        conn: &vibex_db::DbConnection,
        legacy_id: &vibex_core::ProviderProfileId,
        deleted_at_ms: i64,
    ) -> VibexResult<()> {
        ProviderProjectionCompatibilityRepository::mark_legacy_deleted(
            conn,
            legacy_id,
            deleted_at_ms,
        )
    }

    fn projection_runtime_root(&self) -> VibexResult<PathBuf> {
        self.database_path()
            .parent()
            .map(|parent| parent.join("runtime").join(PROJECTION_RUNTIME_DIR))
            .ok_or_else(|| {
                VibexError::storage(
                    "agent_projection_runtime_parent_missing",
                    "projection database path has no parent directory",
                )
            })
    }

    /// Mirrors a v2 write onto every Agent that binds the Provider, then
    /// restales those bindings and announces their launch rows.
    ///
    /// Every v2 mutation funnels through here so the two shapes cannot drift.
    /// The legacy Profile is what the launch path reads for its protocol, its
    /// `provider_options` and its Keys, so a v2 edit that never reached it would
    /// be invisible to the Agent and would be reverted by the next v1 write.
    ///
    /// One Provider has one launch row per Agent that bound it, and the record
    /// names only the first of them — `legacy_provider_profile_id` is `UNIQUE`.
    /// Projecting just that row is why a Model added on the global Providers page
    /// showed up for the Agent the record was derived from and for nobody else.
    /// The fan-out walks the bindings, because they are the only link to the
    /// other Agents' rows.
    pub(crate) fn refresh_bindings_for_model_provider(
        &self,
        conn: &vibex_db::DbConnection,
        provider_id: &ModelProviderProfileId,
    ) -> VibexResult<()> {
        let Some(provider) = ModelProviderProfileRepository::get(conn, provider_id)? else {
            return Ok(());
        };
        // The one row the record names is projected first, so a Provider whose
        // credential list changed keeps the ids its own binding already uses.
        vibex_db::ProviderProjectionCompatibilityRepository::project_model_provider_to_legacy(
            conn, &provider,
        )?;
        let rows =
            vibex_db::ProviderProjectionCompatibilityRepository::sync_shared_provider_to_bindings(
                conn, &provider,
            )?;
        // A binding written directly on v2 has no launch row to project onto, so
        // its copy of the catalogue is rebuilt on its own.
        vibex_db::ProviderProjectionCompatibilityRepository::sync_v2_binding_models(
            conn, &provider,
        )?;
        for binding in
            AgentModelProviderBindingRepository::list_for_model_provider(conn, provider_id)?
        {
            self.refresh_one_binding(conn, binding)?;
        }
        // Each row is a Profile the Agent selects its Provider through, so it is
        // also what the desktop reloads: a Model the row gained is not in any
        // picker until the listener hears about it.
        for row in &rows {
            self.notify_profile_saved(row);
        }
        Ok(())
    }

    fn refresh_bindings_for_runtime(
        &self,
        conn: &vibex_db::DbConnection,
        runtime_id: &AgentRuntimeProfileId,
    ) -> VibexResult<()> {
        for binding in AgentModelProviderBindingRepository::list_for_runtime(conn, runtime_id)? {
            self.refresh_one_binding(conn, binding)?;
        }
        Ok(())
    }

    fn refresh_one_binding(
        &self,
        conn: &vibex_db::DbConnection,
        mut binding: AgentModelProviderBinding,
    ) -> VibexResult<bool> {
        // Without a Provider there is nothing to project an endpoint or a
        // credential from. The runtime half still applies, so the binding keeps its
        // launch contract; only the Provider-derived state is left alone.
        let Some(provider) =
            optional_model_provider(conn, binding.model_provider_profile_id.as_ref())?
        else {
            return persist_projection_state_if_changed(conn, &binding, None);
        };
        let runtime = require_runtime(conn, &binding.runtime_profile_id)?;
        let resolution =
            AgentProviderProjectionRegistry::builtin()?.resolve(&runtime.version_identity)?;
        if binding.projection_descriptor_id != resolution.descriptor.id {
            binding.status = AgentModelProviderBindingStatus::Unsupported;
            binding.verification.state = ProjectionEvidenceState::Stale;
            return persist_projection_state_if_changed(conn, &binding, None);
        }
        let plan = AgentProviderProjectionEngine::plan(
            &provider,
            &runtime,
            &binding,
            &resolution.descriptor,
            "stale-check",
        )?;
        let active_fingerprint = binding.projection_fingerprint.clone();
        binding.verification = verification_from_descriptor(&resolution.descriptor);
        apply_stale_state(&mut binding, &plan.fingerprint, resolution.match_kind);
        persist_projection_state_if_changed(conn, &binding, active_fingerprint.as_deref())
    }
}

fn selected_endpoint<'a>(
    provider: &'a ModelProviderProfile,
    binding: &AgentModelProviderBinding,
    model: Option<&AgentConfiguredModelBinding>,
) -> VibexResult<Option<&'a ModelProviderEndpoint>> {
    if let Some(endpoint_id) = binding.projection_overrides.endpoint_id.as_deref() {
        let endpoint = provider
            .endpoints
            .iter()
            .find(|endpoint| endpoint.id == endpoint_id)
            .ok_or_else(|| {
                VibexError::validation(
                    "agent_projection_endpoint_not_found",
                    "binding endpoint override was not found in the model provider profile",
                )
            })?;
        if let (Some(endpoint_protocol), Some(model)) =
            (endpoint.wire_protocol_id.as_deref(), model)
            && endpoint_protocol != model.wire_protocol_id
        {
            return Err(VibexError::validation(
                "agent_projection_endpoint_protocol_mismatch",
                "binding endpoint does not support the selected model wire protocol",
            )
            .with_diagnostic("endpointId", endpoint.id.as_str())
            .with_diagnostic("wireProtocolId", model.wire_protocol_id.as_str()));
        }
        return Ok(Some(endpoint));
    }
    Ok(model.map_or_else(
        || provider.primary_api_endpoint(),
        |model| provider.primary_api_endpoint_for_protocol(&model.wire_protocol_id),
    ))
}

/// The placeholder Secret a gateway Profile materialises instead of a real one.
///
/// The hidden gateway Profile is machinery: it points at the loopback listener,
/// which ignores the inbound credential and authenticates each upstream request
/// with the Key it selects. Storing a real Secret there would be a credential a
/// local process never needs. The consequence is that the Profile has nothing for
/// the resolver to look up, and treating that as a missing credential refused
/// every session that launched a route — which is every gateway-backed Agent.
///
/// The role marker lives on the binding, not on the shared Provider record: the
/// Provider is the upstream shape, while "this Agent talks to its own gateway"
/// is a property of the Agent's binding.
///
/// The value names the binding's Agent so requests remain attributable even
/// when the Agent's User-Agent is a generic SDK string. It is a printable-ASCII
/// token because the Agent validates credential shape before it opens a
/// connection, and one that contains a space is rejected outright.
///
/// Returns `None` for anything that is not a gateway binding, so an ordinary
/// Provider with an unset Key still fails loudly.
fn is_gateway_binding(binding: &AgentModelProviderBinding) -> bool {
    binding.provider_options.entries.iter().any(|entry| {
        entry.key.trim() == crate::GATEWAY_PROFILE_ROLE_OPTION_KEY
            && entry.value.trim() == crate::GATEWAY_PROFILE_ROLE
    })
}

fn gateway_placeholder_secret(binding: &AgentModelProviderBinding) -> Option<String> {
    is_gateway_binding(binding).then(|| vibex_core::gateway_agent_token(binding.agent_id.as_str()))
}

fn selected_credential<'a>(
    provider: &'a ModelProviderProfile,
    binding: &AgentModelProviderBinding,
) -> VibexResult<Option<&'a ModelProviderCredentialReference>> {
    if let Some(credential_id) = binding.projection_overrides.credential_id.as_ref() {
        return provider
            .credentials
            .iter()
            .find(|credential| &credential.id == credential_id)
            .map(Some)
            .ok_or_else(|| {
                VibexError::validation(
                    "agent_projection_credential_not_found",
                    "binding credential override was not found in the model provider profile",
                )
            });
    }
    Ok(provider.credentials.first())
}

fn selected_model<'a>(
    provider: &ModelProviderProfile,
    binding: &'a AgentModelProviderBinding,
) -> VibexResult<Option<&'a AgentConfiguredModelBinding>> {
    if let Some(binding_id) = binding
        .projection_overrides
        .default_model_binding_id
        .as_ref()
    {
        return binding
            .configured_models
            .iter()
            .find(|model| &model.id == binding_id && model.enabled)
            .map(Some)
            .ok_or_else(|| {
                VibexError::validation(
                    "agent_projection_default_model_binding_invalid",
                    "default model binding override must reference an enabled model binding",
                )
            });
    }
    Ok(provider
        .default_model_id
        .as_deref()
        .and_then(|model_id| {
            binding
                .configured_models
                .iter()
                .find(|model| model.provider_model_id == model_id && model.enabled)
        })
        .or_else(|| binding.configured_models.iter().find(|model| model.enabled)))
}

#[allow(clippy::too_many_arguments)]
fn project_provider_control(
    descriptor: &AgentProviderProjectionDescriptor,
    provider: &ModelProviderProfile,
    binding: &AgentModelProviderBinding,
    endpoint: Option<&ModelProviderEndpoint>,
    model: Option<&AgentConfiguredModelBinding>,
    env: &mut BTreeMap<String, String>,
    overlays: &mut Vec<ManagedProjectionOverlay>,
    session: &mut Vec<ProviderBindingMetadata>,
    targets: &mut Vec<ProjectionTargetPreview>,
    diagnostics: &mut Vec<ProviderBindingMetadata>,
) -> VibexResult<()> {
    match &descriptor.provider_control {
        AgentProviderControl::Environment { base_url_key } => {
            if let (Some(key), Some(endpoint)) = (base_url_key, endpoint) {
                // Agents that can speak more than one Google-flavoured protocol
                // read a different environment variable per protocol, so the
                // descriptor's declared key is only the first-party default.
                let key = environment_base_url_key(descriptor, model, key);
                let endpoint_url = environment_base_url(descriptor, model, &endpoint.url);
                env.insert(key.to_string(), endpoint_url.clone());
                targets.push(endpoint_target(key, &endpoint_url));
            }
        }
        AgentProviderControl::ManagedConfigOverlay { strategy } => {
            let overlay = build_overlay(
                strategy,
                provider,
                binding,
                endpoint,
                model,
                descriptor_secret_env_key(descriptor),
            )?;
            if *strategy == ConfigOverlayStrategy::OpenCodeInlineProvider {
                env.insert(OPENCODE_CONFIG_ENV.to_string(), overlay.content.clone());
            } else if *strategy == ConfigOverlayStrategy::CodexStableHome {
                env.insert(
                    CODEX_MODEL_PROVIDER_ENV.to_string(),
                    sanitize_provider_id(
                        provider
                            .vendor_hint
                            .as_deref()
                            .unwrap_or_else(|| provider.id.as_str()),
                    ),
                );
                env.insert(
                    CODEX_DEFAULT_AUTH_REQUEST_ENV.to_string(),
                    CODEX_DEFAULT_API_KEY_AUTH_REQUEST.to_string(),
                );
            } else if let Some(key) = inline_overlay_env_key(strategy) {
                env.insert(key.to_string(), overlay.content.clone());
            }
            targets.push(ProjectionTargetPreview {
                field: "endpoint".to_string(),
                target_kind: ProjectionTargetKind::ManagedOverlay,
                target: overlay.relative_path.clone(),
                value_preview: endpoint
                    .map(|endpoint| endpoint_preview(&endpoint.url))
                    .unwrap_or_else(|| "not configured".to_string()),
                secret: false,
            });
            overlays.push(overlay);
            if *strategy == ConfigOverlayStrategy::CodexStableHome
                && let Some(catalog) = codex_model_catalog_overlay(provider, binding)?
            {
                // The catalogue is what turns a declared thinking depth into a
                // control and carries a declared context window: codex-acp
                // publishes `reasoning_effort` only when `model/list` reports
                // levels for the selected Model, and the bundled catalogue
                // knows no Provider alias id.
                if codex_projects_reasoning_efforts(provider, binding) {
                    targets.push(ProjectionTargetPreview {
                        field: "reasoningEfforts".to_string(),
                        target_kind: ProjectionTargetKind::ManagedOverlay,
                        target: catalog.relative_path.clone(),
                        value_preview: "declared thinking depth".to_string(),
                        secret: false,
                    });
                }
                if codex_projects_context_window(provider, binding) {
                    targets.push(ProjectionTargetPreview {
                        field: "contextTokens".to_string(),
                        target_kind: ProjectionTargetKind::ManagedOverlay,
                        target: catalog.relative_path.clone(),
                        value_preview: "declared context window".to_string(),
                        secret: false,
                    });
                }
                overlays.push(catalog);
            }
            if *strategy == ConfigOverlayStrategy::DeepseekHarnessSettingsYaml {
                // 0.1.7 of the bundled runtime stopped reading this Agent's
                // `settings.yaml` for llm routes, so the same route is also
                // written as the `$DSH_HOME/cordis.patch.yml` home patch the ACP
                // bridge composes on every launch. Both files describe one
                // route: 0.1.5 reads either and 0.1.7 reads the home patch.
                overlays.push(ManagedProjectionOverlay {
                    relative_path: "cordis.patch.yml".to_string(),
                    format: "yaml".to_string(),
                    content: deepseek_harness_cordis_patch(
                        provider,
                        binding,
                        endpoint,
                        model,
                        require_secret_env_key(descriptor_secret_env_key(descriptor))?,
                    )?,
                    contains_secret_reference: false,
                });
            }
            if *strategy == ConfigOverlayStrategy::KimiToml {
                overlays.push(kimi_auth_compatibility_overlay(require_secret_env_key(
                    descriptor_secret_env_key(descriptor),
                )?));
            }
        }
        AgentProviderControl::AdvertisedSessionOption { option_ids } => {
            session.push(ProviderBindingMetadata {
                key: "providerOptionIds".to_string(),
                value: option_ids.join(","),
            });
        }
        AgentProviderControl::FixedEndpoint { base_url } => {
            // The Agent owns the endpoint and accepts no caller-supplied base
            // URL, so nothing is projected from the profile. The pinned origin
            // is still previewed so the plan matches what the Agent will call.
            targets.push(ProjectionTargetPreview {
                field: "endpoint".to_string(),
                target_kind: ProjectionTargetKind::AgentManaged,
                target: "Agent-owned endpoint".to_string(),
                value_preview: endpoint_preview(base_url),
                secret: false,
            });
        }
        AgentProviderControl::AgentManaged => targets.push(state_target(
            ProjectionTargetKind::AgentManaged,
            "Agent account settings",
        )),
        AgentProviderControl::LocalModel => targets.push(state_target(
            ProjectionTargetKind::LocalRuntime,
            "local model runtime",
        )),
        AgentProviderControl::ServiceMarketplace => targets.push(state_target(
            ProjectionTargetKind::ServiceMarketplace,
            "service marketplace",
        )),
        AgentProviderControl::Unsupported | AgentProviderControl::Unverified => {
            diagnostics.push(ProviderBindingMetadata {
                key: "providerProjection".to_string(),
                value: "automatic projection disabled".to_string(),
            });
            targets.push(state_target(
                ProjectionTargetKind::None,
                "no automatic target",
            ));
        }
    }
    Ok(())
}

fn project_credential_control(
    descriptor: &AgentProviderProjectionDescriptor,
    provider: &ModelProviderProfile,
    credential: Option<&ModelProviderCredentialReference>,
    secret_env: &mut Vec<ProjectionSecretEnvReference>,
    targets: &mut Vec<ProjectionTargetPreview>,
    diagnostics: &mut Vec<ProviderBindingMetadata>,
) -> VibexResult<()> {
    match &descriptor.credential_control {
        AgentCredentialControl::Environment { secret_env_key, .. } => {
            let Some(credential) = credential else {
                diagnostics.push(ProviderBindingMetadata {
                    key: "credential".to_string(),
                    value: "missing".to_string(),
                });
                return Ok(());
            };
            let Some(secret_reference) = credential.credential.secret_reference() else {
                return Err(VibexError::validation(
                    "agent_projection_secret_reference_missing",
                    "selected credential cannot be projected to the required Secret environment target",
                ));
            };
            // The declared key is always the first Secret environment entry: it
            // is the name the Agent reads for the launch-level credential. Any
            // additional name is one the Agent derives on its own from the
            // projected route, and must carry the same Secret.
            let mut secret_env_keys =
                vec![credential_secret_env_key(descriptor, credential, secret_env_key).to_string()];
            for alias in deepseek_harness_credential_env_aliases(descriptor, provider) {
                if !secret_env_keys.contains(&alias) {
                    secret_env_keys.push(alias);
                }
            }
            for key in secret_env_keys {
                secret_env.push(ProjectionSecretEnvReference {
                    key: key.clone(),
                    credential_id: credential.id.clone(),
                    secret_reference: secret_reference.clone(),
                });
                targets.push(ProjectionTargetPreview {
                    field: "credential".to_string(),
                    target_kind: ProjectionTargetKind::Environment,
                    target: key,
                    value_preview: if secret_reference.setup_state
                        == ProviderSecretSetupState::Available
                    {
                        "configured".to_string()
                    } else {
                        "missing".to_string()
                    },
                    secret: true,
                });
            }
        }
        AgentCredentialControl::ManagedConfigOverlay { .. } => {
            if credential
                .and_then(|value| value.credential.secret_reference())
                .is_some()
            {
                return Err(VibexError::capability(
                    "agent_projection_overlay_secret_strategy_unavailable",
                    "this descriptor version does not have a code-owned Secret overlay strategy",
                ));
            }
        }
        AgentCredentialControl::AdvertisedAuthMethod { method_ids } => {
            targets.push(ProjectionTargetPreview {
                field: "credential".to_string(),
                target_kind: ProjectionTargetKind::AdvertisedAuthMethod,
                target: method_ids.join(","),
                value_preview: "Agent advertised auth".to_string(),
                secret: false,
            });
        }
        AgentCredentialControl::OAuthAgentManaged | AgentCredentialControl::AgentManaged => {
            targets.push(state_target(
                ProjectionTargetKind::AgentManaged,
                "Agent login state",
            ));
        }
        AgentCredentialControl::Local => targets.push(state_target(
            ProjectionTargetKind::LocalRuntime,
            "local credential state",
        )),
        AgentCredentialControl::ServiceMarketplace => targets.push(state_target(
            ProjectionTargetKind::ServiceMarketplace,
            "marketplace credential state",
        )),
        AgentCredentialControl::Unsupported | AgentCredentialControl::Unverified => {}
    }
    Ok(())
}

fn project_model_control(
    descriptor: &AgentProviderProjectionDescriptor,
    model: Option<&AgentConfiguredModelBinding>,
    env: &mut BTreeMap<String, String>,
    session: &mut Vec<ProviderBindingMetadata>,
    targets: &mut Vec<ProjectionTargetPreview>,
) {
    let Some(model) = model else {
        return;
    };
    match &descriptor.model_control {
        AgentModelControl::AcpSetModel => {
            session.push(metadata("model", &model.agent_model_id));
            targets.push(model_target(
                ProjectionTargetKind::AcpModel,
                "session/set_model",
                model,
            ));
        }
        AgentModelControl::AcpConfigOption { aliases } => {
            session.push(metadata("model", &model.agent_model_id));
            targets.push(model_target(
                ProjectionTargetKind::AcpConfigOption,
                &aliases.join(","),
                model,
            ));
        }
        AgentModelControl::ProcessEnvironment { key } => {
            env.insert(key.clone(), model.agent_model_id.clone());
            targets.push(model_target(ProjectionTargetKind::Environment, key, model));
        }
        AgentModelControl::ManagedConfigOverlay { .. } => targets.push(model_target(
            ProjectionTargetKind::ManagedOverlay,
            "managed provider overlay",
            model,
        )),
        AgentModelControl::AgentManaged => targets.push(model_target(
            ProjectionTargetKind::AgentManaged,
            "Agent model settings",
            model,
        )),
        AgentModelControl::LocalModel => targets.push(model_target(
            ProjectionTargetKind::LocalRuntime,
            "local model runtime",
            model,
        )),
        AgentModelControl::ServiceMarketplace => targets.push(model_target(
            ProjectionTargetKind::ServiceMarketplace,
            "service marketplace",
            model,
        )),
        AgentModelControl::Unsupported | AgentModelControl::Unverified => {}
    }
}

/// Agents whose Google support spans both the first-party Generative Language
/// API and Vertex AI read a protocol-specific origin variable. Selecting the
/// Vertex wire protocol while writing `GOOGLE_GEMINI_BASE_URL` would silently
/// keep the Agent on the first-party route, so the key follows the selected
/// Model's protocol and falls back to the descriptor's declared default.
fn environment_base_url_key<'a>(
    descriptor: &AgentProviderProjectionDescriptor,
    model: Option<&AgentConfiguredModelBinding>,
    declared_key: &'a str,
) -> &'a str {
    if projection_wire_protocol(model) != vibex_core::WIRE_PROTOCOL_GOOGLE_VERTEX {
        return declared_key;
    }
    match descriptor.route.agent_id.as_str() {
        "antigravity" | "gemini" => "GOOGLE_VERTEX_BASE_URL",
        _ => declared_key,
    }
}

/// Gemini CLI and Antigravity treat `GOOGLE_GEMINI_BASE_URL` as an origin and
/// append the Google Generative Language API path themselves. Provider forms
/// commonly store an OpenAI-style `/v1` suffix; forwarding it verbatim produces
/// `/v1/v1beta/models/...` and makes every prompt fail after a successful ACP
/// handshake. Vertex resolves the same way because the SDK appends
/// `/v1beta1/publishers/google/models/...` to whatever origin it is given. Keep
/// other Agents byte-for-byte unchanged.
fn environment_base_url(
    descriptor: &AgentProviderProjectionDescriptor,
    _model: Option<&AgentConfiguredModelBinding>,
    endpoint_url: &str,
) -> String {
    if !matches!(descriptor.route.agent_id.as_str(), "antigravity" | "gemini") {
        return endpoint_url.to_string();
    }
    strip_google_api_path_suffix(endpoint_url)
}

fn strip_google_api_path_suffix(endpoint_url: &str) -> String {
    let trimmed = endpoint_url.trim_end_matches('/');
    for api_suffix in ["/v1beta", "/v1"] {
        if let Some(origin) = trimmed.strip_suffix(api_suffix)
            && !origin.is_empty()
        {
            return origin.to_string();
        }
    }
    trimmed.to_string()
}

#[cfg(test)]
mod google_generative_ai_base_url_tests {
    use super::*;

    #[test]
    fn google_generative_ai_environment_base_url_removes_api_path_suffixes() {
        let registry = AgentProviderProjectionRegistry::builtin().unwrap();

        for agent_id in ["antigravity", "gemini"] {
            let descriptor = registry
                .descriptors()
                .find(|descriptor| descriptor.route.agent_id.as_str() == agent_id)
                .cloned()
                .unwrap();

            assert_eq!(
                environment_base_url(&descriptor, None, "https://gateway.example/v1"),
                "https://gateway.example"
            );
            assert_eq!(
                environment_base_url(&descriptor, None, "https://gateway.example/v1beta/"),
                "https://gateway.example"
            );
            assert_eq!(
                environment_base_url(&descriptor, None, "https://gateway.example/custom/"),
                "https://gateway.example/custom"
            );
        }
    }
}

fn descriptor_secret_env_key(descriptor: &AgentProviderProjectionDescriptor) -> Option<&str> {
    match &descriptor.credential_control {
        AgentCredentialControl::Environment { secret_env_key, .. } => Some(secret_env_key),
        _ => None,
    }
}

fn credential_secret_env_key<'a>(
    descriptor: &AgentProviderProjectionDescriptor,
    credential: &ModelProviderCredentialReference,
    fallback: &'a str,
) -> &'a str {
    if descriptor.route.agent_id.as_str() != CLAUDE_AGENT_ID {
        return fallback;
    }
    match credential.display_name.trim() {
        CLAUDE_AUTH_TOKEN_ENV => CLAUDE_AUTH_TOKEN_ENV,
        CLAUDE_API_KEY_ENV => CLAUDE_API_KEY_ENV,
        _ => fallback,
    }
}

fn inline_overlay_env_key(strategy: &ConfigOverlayStrategy) -> Option<&'static str> {
    match strategy {
        ConfigOverlayStrategy::KiloInlineJson => Some("KILO_CONFIG_CONTENT"),
        _ => None,
    }
}

fn private_home_env_key(agent_id: &str) -> Option<&'static str> {
    match agent_id {
        "antigravity" => Some("GEMINI_HOME"),
        // Cline reads and writes its provider store under
        // `<CLINE_DATA_DIR>/settings/`, so the projected root is the data dir
        // itself rather than a home directory.
        "cline" => Some("CLINE_DATA_DIR"),
        "copilot" => Some("COPILOT_HOME"),
        "codewhale" => Some("CODEWHALE_HOME"),
        "codex" => Some("CODEX_HOME"),
        // Keep Harness credentials and product state in Vibex-owned storage
        // instead of inheriting the user's ~/.dsh configuration.
        "deepseek-harness" => Some("DSH_HOME"),
        "crow-cli" => None,
        "dirac" => Some("DIRAC_DIR"),
        "factory-droid" => Some("FACTORY_HOME_OVERRIDE"),
        "gemini" => Some("GEMINI_HOME"),
        "goose" => Some("GOOSE_PATH_ROOT"),
        "grok" => Some("GROK_HOME"),
        "hermes" => Some("HERMES_HOME"),
        // Keep Jcode profile config, MCP servers, and isolated daemon state
        // inside Vibex's private projection home rather than mutating ~/.jcode.
        "jcode" => Some("JCODE_HOME"),
        "kilo" => None,
        "kimchi" => Some("KIMCHI_CODING_AGENT_DIR"),
        // Kimi Code CLI resolves its state root from `KIMI_CODE_HOME` and
        // defaults to `~/.kimi-code`. The archived Python CLI used
        // `KIMI_SHARE_DIR` and `~/.kimi`, and 2.x reads that name only inside
        // its one-shot `kimi migrate` source resolver, so the private root has
        // to be published under the new name or the Agent would read the user's
        // real home while Vibex wrote a config it never loads.
        "kimi" => Some("KIMI_CODE_HOME"),
        "mistral-vibe" => Some("VIBE_HOME"),
        "omp" => Some("OMP_CONFIG_DIR"),
        "openclaw" => Some("OPENCLAW_HOME"),
        "openhands" => Some("OPENHANDS_HOME"),
        "pi" => Some("PI_CODING_AGENT_DIR"),
        "qwen-code" => Some("QWEN_HOME"),
        "stakpak" => None,
        "trae" => Some("TRAE_HOME"),
        "vtcode" => Some("VTCODE_CONFIG_PATH"),
        // zcode-acp-server resolves provider state from
        // $HOME/.zcode/v2/config.json. Point HOME at the stable private
        // projection root so Provider Profiles never rewrite native ZCode
        // configuration in the user's real home.
        "zcode" => Some("HOME"),
        _ => None,
    }
}

fn runtime_home_env_value(
    key: &str,
    overlay_root: &Path,
    overlays: &[ManagedProjectionOverlay],
) -> String {
    if key == "VTCODE_CONFIG_PATH"
        && overlays
            .iter()
            .any(|overlay| overlay.relative_path == "vtcode.toml")
    {
        return overlay_root
            .join("vtcode.toml")
            .to_string_lossy()
            .into_owned();
    }
    overlay_root.to_string_lossy().into_owned()
}

fn process_args_for_overlay_root(args: &[String], overlay_root: &Path) -> Vec<String> {
    let root = overlay_root.to_string_lossy();
    args.iter()
        .map(|argument| argument.replace("{projectionRoot}", &root))
        .collect()
}

fn projection_process_arg_templates(agent_id: &str) -> Vec<String> {
    match agent_id {
        // Unified Antigravity CLI (`antigravity acp` / `agy acp`, 1.5.x+)
        // ignores `GEMINI_HOME` and falls back to `~/.gemini`, so provider-
        // backed launches must pass `--gemini-dir <projectionRoot>` to isolate
        // `acp-auth-state.json` and `antigravity-acp/settings.json` from the
        // user's native Google OAuth state. Legacy `agy_acp_server` (`<= 1.5.2`)
        // reads `GEMINI_HOME` directly and does not accept `--gemini-dir`, so
        // `vibex-agent-acp` only forwards this flag to unified CLI binaries.
        "antigravity" => vec!["--gemini-dir".to_string(), "{projectionRoot}".to_string()],
        "crow-cli" => vec!["--config-dir".to_string(), "{projectionRoot}".to_string()],
        "jcode" => vec!["--provider-profile".to_string(), "vibex".to_string()],
        "stakpak" => vec![
            "--profile".to_string(),
            "vibex".to_string(),
            "--config".to_string(),
            "{projectionRoot}/stakpak.toml".to_string(),
        ],
        _ => Vec::new(),
    }
}

fn apply_agent_projection_defaults(
    descriptor: &AgentProviderProjectionDescriptor,
    provider: &ModelProviderProfile,
    binding: &AgentModelProviderBinding,
    model: Option<&AgentConfiguredModelBinding>,
    endpoint: Option<&ModelProviderEndpoint>,
    env: &mut BTreeMap<String, String>,
) {
    let agent_id = descriptor.route.agent_id.as_str();
    match agent_id {
        "codewhale" => {
            env.insert("CODEWHALE_PROVIDER".to_string(), "openai".to_string());
        }
        "jcode" => {
            // Isolate Vibex-launched Jcode daemons from the user's terminal
            // daemon and make them self-retire after idle disconnect. Also
            // prevent `~/.claude.json` MCP entries from leaking into the
            // private projection home.
            env.insert("JCODE_TEMP_SERVER".to_string(), "1".to_string());
            env.insert("JCODE_TEMP_SERVER_IDLE_SECS".to_string(), "120".to_string());
            env.insert("JCODE_DISABLE_CLAUDE_MCP".to_string(), "1".to_string());
        }
        "goose" => {
            env.insert("GOOSE_PROVIDER".to_string(), goose_provider_id(provider));
            env.insert(
                "GOOSE_MODEL".to_string(),
                projection_model_id(model)
                    .unwrap_or("vibex-model")
                    .to_string(),
            );
        }
        // Vibex's own local model-gateway bindings use Antigravity's gateway
        // mode (allowlisting route-group model ids while authenticating against
        // loopback). Direct Provider Profiles stay in `gemini-api-key` mode so
        // `agy_acp_server` forwards the real `GEMINI_API_KEY` instead of its
        // hardcoded `dummy_api_key`, and receive the selected model via
        // `AGY_ACP_DEFAULT_MODEL` so custom/third-party ids are admitted into
        // the session catalogue.
        "antigravity" => {
            if is_gateway_binding(binding) {
                for (key, value) in
                    antigravity_gateway_env(endpoint, binding, model, descriptor, provider)
                {
                    env.insert(key, value);
                }
            } else if let Some(model) = model {
                let model_id = projected_runtime_model_id(provider, descriptor, model);
                if !model_id.trim().is_empty() {
                    env.insert("AGY_ACP_DEFAULT_MODEL".to_string(), model_id);
                }
            }
        }
        "poolside" => {
            if let Some(endpoint) = endpoint {
                env.insert(
                    "POOLSIDE_STANDALONE_BASE_URL".to_string(),
                    normalize_poolside_base_url(&endpoint.url),
                );
            }
        }
        // Cline resolves the provider id from `CLINE_PROVIDER` and the Model
        // from `CLINE_MODEL`; the same id keys the provider store the overlay
        // writes.
        "cline" => {
            if let Some(provider_id) = cline_provider_id(model) {
                env.insert("CLINE_PROVIDER".to_string(), provider_id.to_string());
            }
            if let Some(model_id) = projection_model_id(model) {
                env.insert("CLINE_MODEL".to_string(), model_id.to_string());
            }
        }
        // `COPILOT_PROVIDER_BASE_URL` alone only switches Copilot CLI into
        // BYOK mode; the wire protocol stays on its `openai` / `completions`
        // default until these are set. Without them an Anthropic or Responses
        // profile is silently spoken to the wrong route.
        "copilot" => {
            env.insert(
                "COPILOT_PROVIDER_TYPE".to_string(),
                copilot_provider_type(model).to_string(),
            );
            env.insert(
                "COPILOT_PROVIDER_WIRE_API".to_string(),
                copilot_wire_api(model).to_string(),
            );
        }
        _ => {}
    }
}

/// Cline's provider id for the selected Model. `None` means the wire protocol
/// has no base-URL-capable Cline provider, so nothing is projected.
pub fn cline_provider_id(model: Option<&AgentConfiguredModelBinding>) -> Option<&'static str> {
    vibex_core::cline_provider_id(projection_wire_protocol(model))
}

/// Overlays an Agent needs beyond the one its provider control describes.
///
/// Antigravity resolves its credential from `settings.json` in its state home
/// and does not infer it from `GEMINI_API_KEY` being present, unlike Gemini CLI
/// which reads a user-level `security.auth.selectedType`. Without this file the
/// ACP `session/new` is refused with `Authentication required`, so the session
/// never reaches the prompt.
fn agent_specific_overlays(
    descriptor: &AgentProviderProjectionDescriptor,
    provider: &ModelProviderProfile,
    binding: &AgentModelProviderBinding,
    endpoint: Option<&ModelProviderEndpoint>,
    model: Option<&AgentConfiguredModelBinding>,
    secret_env_key: Option<&str>,
) -> VibexResult<Vec<ManagedProjectionOverlay>> {
    match descriptor.route.agent_id.as_str() {
        "antigravity" => {
            let auth_type = if is_gateway_binding(binding) {
                // Gateway mode is reserved for Vibex's internal model-gateway
                // bindings: `agy_acp_server` hardcodes `api_key="dummy_api_key"`
                // in gateway mode, which only the loopback gateway ignores.
                // There, `AGY_LLM_GATEWAY_MODELS` replaces the built-in
                // catalogue with the projected route-group allowlist.
                "gateway"
            } else {
                // Direct Provider Profiles must use `gemini-api-key` so
                // `agy_acp_server` sends `GEMINI_API_KEY` as `X-Goog-Api-Key`.
                // Custom model ids are admitted via `AGY_ACP_DEFAULT_MODEL`.
                "gemini-api-key"
            };
            Ok(vec![ManagedProjectionOverlay {
                relative_path: "antigravity-acp/settings.json".to_string(),
                format: "json".to_string(),
                content: serde_json::json!({ "auth": { "type": auth_type } }).to_string(),
                contains_secret_reference: false,
            }])
        }
        // ZCode's ACP bridge lists user-added providers from the legacy
        // `config.json` provider map, but the backend registry that actually
        // resolves a Model id is built from the personal provider table
        // (`provider_config.json`). Writing only `config.json` is enough for
        // the picker to advertise the route model and not enough for a turn to
        // run: the backend answers `Select a model before continuing`, because
        // its registry never learned about the Provider at all. Both files are
        // therefore projected from the same binding.
        "zcode" => {
            let secret_env_key = require_secret_env_key(secret_env_key)?;
            Ok(vec![zcode_personal_provider_overlay(
                provider,
                binding,
                endpoint,
                model,
                secret_env_key,
            )?])
        }
        _ => Ok(Vec::new()),
    }
}

/// The gateway-mode environment Antigravity needs to accept a projected Model.
///
/// Antigravity keeps a built-in catalogue of its own Gemini model ids and
/// refuses any other id through the `model` config option:
///
/// ```text
/// Model 'group/<route>/<model>' is not available for the current
/// authentication method.
/// ```
///
/// Its `gateway` auth type replaces that catalogue with an allowlist read from
/// `AGY_LLM_GATEWAY_MODELS`, so the projected route id becomes a legitimate
/// model rather than an unknown one. `AGY_ACP_ENABLE_GATEWAY_AUTH` is what lets
/// the ACP surface use the gateway credential instead of demanding a login.
fn antigravity_gateway_env(
    endpoint: Option<&ModelProviderEndpoint>,
    binding: &AgentModelProviderBinding,
    model: Option<&AgentConfiguredModelBinding>,
    descriptor: &AgentProviderProjectionDescriptor,
    provider: &ModelProviderProfile,
) -> Vec<(String, String)> {
    let Some(endpoint) = endpoint else {
        return Vec::new();
    };
    let mut allowlist = Vec::new();
    if let Some(model) = model {
        let model_id = projected_runtime_model_id(provider, descriptor, model);
        if !model_id.trim().is_empty() {
            allowlist.push(model_id);
        }
    }
    for configured in &binding.configured_models {
        if !configured.enabled {
            continue;
        }
        let model_id = projected_runtime_model_id(provider, descriptor, configured);
        if !model_id.trim().is_empty() && !allowlist.contains(&model_id) {
            allowlist.push(model_id);
        }
    }
    if allowlist.is_empty() {
        return Vec::new();
    }
    vec![
        // The origin only: Antigravity appends the Google API path itself, and
        // an OpenAI-style `/v1` suffix would produce `/v1/v1beta/models/...`.
        (
            "AGY_LLM_GATEWAY_URL".to_string(),
            strip_google_api_path_suffix(&endpoint.url),
        ),
        ("AGY_LLM_GATEWAY_MODELS".to_string(), allowlist.join(",")),
        (
            "AGY_ACP_ENABLE_GATEWAY_AUTH".to_string(),
            "true".to_string(),
        ),
    ]
}

/// Copilot CLI's BYOK provider type. Anthropic Messages is its own type; both
/// OpenAI protocols are served by the `openai` type and differ only by
/// `COPILOT_PROVIDER_WIRE_API`.
fn copilot_provider_type(model: Option<&AgentConfiguredModelBinding>) -> &'static str {
    match projection_wire_protocol(model) {
        vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES => "anthropic",
        _ => "openai",
    }
}

fn copilot_wire_api(model: Option<&AgentConfiguredModelBinding>) -> &'static str {
    match projection_wire_protocol(model) {
        vibex_core::WIRE_PROTOCOL_OPENAI_RESPONSES => "responses",
        _ => "completions",
    }
}

fn normalize_poolside_base_url(value: &str) -> String {
    let trimmed = value.trim().trim_end_matches('/');
    if let Ok(mut url) = reqwest::Url::parse(trimmed) {
        let path = url.path().trim_end_matches('/');
        if path == "/v1" {
            url.set_path("");
        }
        return url.to_string().trim_end_matches('/').to_string();
    }
    trimmed
        .strip_suffix("/v1")
        .unwrap_or(trimmed)
        .trim_end_matches('/')
        .to_string()
}

/// How an Agent expects several custom headers in one environment value.
#[derive(Clone, Copy, PartialEq, Eq)]
enum HeaderEnvFormat {
    /// `Name: Value` per line, as Claude Code and CodeBuddy parse it.
    Newline,
    /// `Name: Value` separated by a comma, as Gemini CLI parses it.
    Comma,
}

impl HeaderEnvFormat {
    const fn separator(self) -> &'static str {
        match self {
            Self::Newline => "\n",
            Self::Comma => ", ",
        }
    }
}

/// The environment key an environment-only Agent reads custom headers from.
///
/// Only Agents whose pinned build was verified to read such a key are listed.
fn header_env_settings(agent_id: &str) -> Option<(&'static str, HeaderEnvFormat)> {
    match agent_id {
        "claude" => Some(("ANTHROPIC_CUSTOM_HEADERS", HeaderEnvFormat::Newline)),
        "gemini" => Some(("GEMINI_CLI_CUSTOM_HEADERS", HeaderEnvFormat::Comma)),
        "codebuddy-code" => Some(("CODEBUDDY_CUSTOM_HEADERS", HeaderEnvFormat::Newline)),
        _ => None,
    }
}

/// Whether the descriptor's projection owns a request-header surface.
fn projection_supports_request_headers(control: &AgentProviderControl, agent_id: &str) -> bool {
    match control {
        AgentProviderControl::ManagedConfigOverlay { strategy } => {
            strategy.supports_request_headers()
        }
        AgentProviderControl::Environment { .. } => header_env_settings(agent_id).is_some(),
        _ => false,
    }
}

/// Whether the descriptor's projection can spell the dynamic `session_id`.
fn projection_supports_dynamic_header(control: &AgentProviderControl, agent_id: &str) -> bool {
    match control {
        AgentProviderControl::ManagedConfigOverlay { strategy } => {
            strategy.supports_dynamic_session_header()
        }
        AgentProviderControl::Environment { .. } => header_env_settings(agent_id).is_some(),
        _ => false,
    }
}

fn has_dynamic_headers(headers: &[ModelProviderHeaderReference]) -> bool {
    headers
        .iter()
        .any(|header| header.value.dynamic_variable().is_some())
}

/// Literal headers in the stable order a config writer should emit them.
fn literal_headers(headers: &[ModelProviderHeaderReference]) -> Vec<(String, String)> {
    headers
        .iter()
        .filter_map(|header| match &header.value {
            ModelProviderHeaderValue::NonSecretLiteral(value) => {
                let name = header.name.trim();
                (!name.is_empty()).then(|| (name.to_string(), value.clone()))
            }
            ModelProviderHeaderValue::SecretReference(_)
            | ModelProviderHeaderValue::DynamicVariable(_) => None,
        })
        .collect()
}

/// Dynamic headers paired with the variable they carry.
fn dynamic_headers(
    headers: &[ModelProviderHeaderReference],
) -> Vec<(String, ModelProviderHeaderVariable)> {
    headers
        .iter()
        .filter_map(|header| {
            let variable = header.value.dynamic_variable()?;
            let name = header.name.trim();
            (!name.is_empty()).then(|| (name.to_string(), variable))
        })
        .collect()
}

/// Build one `Name: Value` list for an Agent that reads headers from a single
/// environment value.
///
/// `session` is `None` while the projection is planned, because no session
/// exists yet; a dynamic value is then written as the placeholder the launch
/// substitutes. Literal-only profiles never need the substitution.
fn header_env_value(
    headers: &[ModelProviderHeaderReference],
    format: HeaderEnvFormat,
    session: Option<&str>,
) -> String {
    let parts = headers
        .iter()
        .filter_map(|header| {
            let name = header.name.trim();
            if name.is_empty() {
                return None;
            }
            let value = match &header.value {
                ModelProviderHeaderValue::NonSecretLiteral(value) => value.clone(),
                ModelProviderHeaderValue::DynamicVariable(_) => session
                    .map(str::to_string)
                    .unwrap_or_else(|| SessionHeaderEnv::placeholder().to_string()),
                ModelProviderHeaderValue::SecretReference(_) => return None,
            };
            Some(format!("{name}: {value}"))
        })
        .collect::<Vec<_>>();
    parts.join(format.separator())
}

/// Project headers onto an environment-only Agent.
///
/// A literal-only list travels as ordinary process environment. A list with a
/// dynamic value becomes a [`SessionHeaderEnv`] template instead, because the
/// value must be rebuilt for the session that owns the process.
fn project_environment_headers(
    agent_id: &str,
    headers: &[ModelProviderHeaderReference],
    non_secret_env: &mut BTreeMap<String, String>,
    session_header_env: &mut Vec<SessionHeaderEnv>,
) {
    let Some((key, format)) = header_env_settings(agent_id) else {
        return;
    };
    if headers.is_empty() {
        return;
    }
    let value = header_env_value(headers, format, None);
    if value.is_empty() {
        return;
    }
    if has_dynamic_headers(headers) {
        session_header_env.push(SessionHeaderEnv {
            key: key.to_string(),
            template: value,
        });
    } else {
        non_secret_env.insert(key.to_string(), value);
    }
}

fn build_overlay(
    strategy: &ConfigOverlayStrategy,
    provider: &ModelProviderProfile,
    binding: &AgentModelProviderBinding,
    endpoint: Option<&ModelProviderEndpoint>,
    model: Option<&AgentConfiguredModelBinding>,
    secret_env_key: Option<&str>,
) -> VibexResult<ManagedProjectionOverlay> {
    let (relative_path, format, content, contains_secret_reference) = match strategy {
        ConfigOverlayStrategy::CodexStableHome => (
            "config.toml",
            "toml",
            codex_overlay(
                provider,
                endpoint,
                model,
                codex_projects_model_catalog(provider, binding),
            ),
            false,
        ),
        ConfigOverlayStrategy::DeepseekHarnessSettingsYaml => (
            "settings.yaml",
            "yaml",
            deepseek_harness_overlay(
                provider,
                binding,
                endpoint,
                model,
                require_secret_env_key(secret_env_key)?,
            )?,
            false,
        ),
        ConfigOverlayStrategy::OpenCodeInlineProvider => (
            "opencode.json",
            "json",
            opencode_overlay(provider, binding, endpoint)?,
            provider
                .credentials
                .iter()
                .any(|credential| credential.credential.secret_reference().is_some()),
        ),
        ConfigOverlayStrategy::StructuredJsonOverlay => (
            "provider.json",
            "json",
            structured_json_overlay(provider, endpoint, model)?,
            false,
        ),
        ConfigOverlayStrategy::StructuredTomlOverlay => (
            "provider.toml",
            "toml",
            structured_toml_overlay(provider, endpoint, model)?,
            false,
        ),
        ConfigOverlayStrategy::StructuredYamlOverlay => (
            "provider.yaml",
            "yaml",
            structured_yaml_overlay(provider, endpoint, model)?,
            false,
        ),
        ConfigOverlayStrategy::ClineProvidersJson => (
            "settings/providers.json",
            "json",
            cline_overlay(
                provider,
                binding,
                endpoint,
                model,
                require_secret_env_key(secret_env_key)?,
            )?,
            true,
        ),
        ConfigOverlayStrategy::CrowCliYaml => (
            "config.yaml",
            "yaml",
            crow_cli_overlay(
                provider,
                binding,
                endpoint,
                model,
                require_secret_env_key(secret_env_key)?,
            )?,
            true,
        ),
        ConfigOverlayStrategy::DiracToml => (
            "data/globalState.json",
            "json",
            dirac_overlay(provider, endpoint, model)?,
            false,
        ),
        ConfigOverlayStrategy::FactoryDroidJson => (
            "settings.json",
            "json",
            factory_droid_overlay(
                provider,
                binding,
                endpoint,
                model,
                require_secret_env_key(secret_env_key)?,
            )?,
            true,
        ),
        ConfigOverlayStrategy::GooseJson => (
            "config/custom_providers/vibex.json",
            "json",
            goose_overlay(
                provider,
                binding,
                endpoint,
                model,
                require_secret_env_key(secret_env_key)?,
            )?,
            true,
        ),
        ConfigOverlayStrategy::GrokToml => (
            "config.toml",
            "toml",
            grok_overlay(
                provider,
                binding,
                endpoint,
                model,
                require_secret_env_key(secret_env_key)?,
            )?,
            true,
        ),
        ConfigOverlayStrategy::HermesYaml => (
            "config.yaml",
            "yaml",
            hermes_overlay(
                provider,
                binding,
                endpoint,
                model,
                require_secret_env_key(secret_env_key)?,
            )?,
            true,
        ),
        ConfigOverlayStrategy::JcodeConfigToml => (
            "config.toml",
            "toml",
            jcode_overlay(
                provider,
                binding,
                endpoint,
                model,
                require_secret_env_key(secret_env_key)?,
            )?,
            true,
        ),
        ConfigOverlayStrategy::KiloInlineJson => (
            "kilo.json",
            "json",
            kilo_overlay(
                provider,
                binding,
                endpoint,
                model,
                require_secret_env_key(secret_env_key)?,
            )?,
            true,
        ),
        ConfigOverlayStrategy::KimchiModelsJson
        | ConfigOverlayStrategy::OmpModelsJson
        | ConfigOverlayStrategy::PiModelsJson => (
            "models.json",
            "json",
            pi_overlay(
                provider,
                binding,
                endpoint,
                model,
                require_secret_env_key(secret_env_key)?,
            )?,
            true,
        ),
        ConfigOverlayStrategy::KimiToml => (
            "config.toml",
            "toml",
            kimi_overlay(
                provider,
                binding,
                endpoint,
                model,
                require_secret_env_key(secret_env_key)?,
            )?,
            true,
        ),
        ConfigOverlayStrategy::MistralVibeToml => (
            "config.toml",
            "toml",
            mistral_vibe_overlay(
                provider,
                binding,
                endpoint,
                model,
                require_secret_env_key(secret_env_key)?,
            )?,
            true,
        ),
        ConfigOverlayStrategy::QwenCodeJson => (
            "settings.json",
            "json",
            qwen_code_overlay(
                provider,
                binding,
                endpoint,
                model,
                require_secret_env_key(secret_env_key)?,
            )?,
            true,
        ),
        ConfigOverlayStrategy::StakpakToml => (
            "stakpak.toml",
            "toml",
            stakpak_overlay(
                provider,
                endpoint,
                model,
                require_secret_env_key(secret_env_key)?,
            )?,
            false,
        ),
        ConfigOverlayStrategy::TraeToml => (
            "config.toml",
            "toml",
            trae_overlay(endpoint, model, require_secret_env_key(secret_env_key)?)?,
            true,
        ),
        ConfigOverlayStrategy::VtcodeToml => (
            "vtcode.toml",
            "toml",
            vtcode_overlay(
                provider,
                endpoint,
                model,
                require_secret_env_key(secret_env_key)?,
            )?,
            true,
        ),
        ConfigOverlayStrategy::ZcodeJson => (
            ".zcode/v2/config.json",
            "json",
            zcode_overlay(
                provider,
                binding,
                endpoint,
                model,
                require_secret_env_key(secret_env_key)?,
            )?,
            true,
        ),
        ConfigOverlayStrategy::ClaudeEnvironment
        | ConfigOverlayStrategy::GenericEnvironmentDescriptor => {
            return Err(VibexError::validation(
                "agent_projection_overlay_strategy_invalid",
                "environment projection strategy cannot be used as a managed overlay",
            ));
        }
    };
    Ok(ManagedProjectionOverlay {
        relative_path: relative_path.to_string(),
        format: format.to_string(),
        content,
        contains_secret_reference,
    })
}

fn codex_overlay(
    provider: &ModelProviderProfile,
    endpoint: Option<&ModelProviderEndpoint>,
    model: Option<&AgentConfiguredModelBinding>,
    has_model_catalog: bool,
) -> String {
    let provider_id = sanitize_provider_id(
        provider
            .vendor_hint
            .as_deref()
            .unwrap_or_else(|| provider.id.as_str()),
    );
    let mut lines = vec![format!("model_provider = {}", toml_quote(&provider_id))];
    if let Some(model) = model {
        // Select Provider-configured models before codex-acp creates the
        // session. codex-acp's model/list is its built-in catalogue and its
        // live set-model path rejects otherwise valid custom-provider ids.
        lines.push(format!("model = {}", toml_quote(&model.agent_model_id)));
    }
    if has_model_catalog {
        // Codex answers `model/list` from this file instead of its bundled
        // catalogue, and codex-acp derives the `reasoning_effort` control from
        // that answer. Without it a Provider Model's alias id matches no
        // bundled entry, `supportedReasoningEfforts` comes back empty, and the
        // adapter never publishes the control. A path keeps the JSON beside
        // `config.toml` inside the private `CODEX_HOME`.
        lines.push(format!(
            "model_catalog_json = {}",
            toml_quote(CODEX_MODEL_CATALOG_FILE)
        ));
    }
    lines.push(String::new());
    lines.push(format!("[model_providers.{}]", toml_quote(&provider_id)));
    lines.push(format!("name = {}", toml_quote(&provider.display_name)));
    if let Some(endpoint) = endpoint {
        lines.push(format!("base_url = {}", toml_quote(&endpoint.url)));
    }
    lines.push("wire_api = \"responses\"".to_string());
    lines.push("requires_openai_auth = true".to_string());
    lines.push("env_key = \"CODEX_API_KEY\"".to_string());
    // Codex app-server derives its default originator from the ACP client name.
    // Keep the ACP identity truthful while identifying the actual HTTP engine to
    // Codex-compatible gateways that route or authorize by request originator.
    let mut http_headers = vec![(
        "originator".to_string(),
        CODEX_PROVIDER_ORIGINATOR.to_string(),
    )];
    for (name, value) in literal_headers(&provider.headers) {
        // The built-in originator is an identity claim, not a user setting;
        // a case-insensitive duplicate would encode an invalid TOML table.
        if !name.eq_ignore_ascii_case("originator") {
            http_headers.push((name, value));
        }
    }
    let http_headers = http_headers
        .iter()
        .map(|(name, value)| format!("{} = {}", toml_quote(name), toml_quote(value)))
        .collect::<Vec<_>>()
        .join(", ");
    lines.push(format!("http_headers = {{ {http_headers} }}"));
    // A dynamic header travels as an env indirection Codex resolves when it
    // builds the client, so one profile still describes every session. The
    // launch fills VIBEX_SESSION_ID only for a session-scoped process.
    let env_http_headers = dynamic_headers(&provider.headers)
        .into_iter()
        .map(|(name, variable)| {
            format!("{} = {}", toml_quote(&name), toml_quote(variable.env_key()))
        })
        .collect::<Vec<_>>();
    if !env_http_headers.is_empty() {
        lines.push(format!(
            "env_http_headers = {{ {} }}",
            env_http_headers.join(", ")
        ));
    }
    format!("{}\n", lines.join("\n"))
}

/// True when any enabled Model of the binding declares a thinking depth.
fn codex_projects_reasoning_efforts(
    provider: &ModelProviderProfile,
    binding: &AgentModelProviderBinding,
) -> bool {
    binding
        .configured_models
        .iter()
        .filter(|model| model.enabled)
        .any(|model| {
            codex_configured_model(provider, model)
                .is_some_and(|configured| configured.capabilities.reasoning_efforts.is_some())
        })
}

/// True when any enabled Model of the binding declares a context window.
fn codex_projects_context_window(
    provider: &ModelProviderProfile,
    binding: &AgentModelProviderBinding,
) -> bool {
    binding
        .configured_models
        .iter()
        .filter(|model| model.enabled)
        .any(|model| {
            codex_configured_model(provider, model)
                .is_some_and(|configured| configured.capabilities.context_tokens.is_some())
        })
}

/// True when the binding projects a catalogue of its own.
///
/// A profile where no Model declares metadata the bundled catalogue cannot
/// express — a thinking depth or a context window — keeps the bundled
/// catalogue byte-for-byte: it has nothing to add, and `config.toml` must not
/// start pointing at a file that would repeat the bundled answer.
fn codex_projects_model_catalog(
    provider: &ModelProviderProfile,
    binding: &AgentModelProviderBinding,
) -> bool {
    codex_projects_reasoning_efforts(provider, binding)
        || codex_projects_context_window(provider, binding)
}

/// The catalogue Codex answers `model/list` from, when a Model declares
/// metadata the bundled catalogue cannot express.
///
/// The reasoning-effort control is derived from `model/list` alone, and Codex
/// answers that from its bundled catalogue: OpenAI's own model ids, with no
/// entry for a Provider alias such as `daily` or `local`. The unknown id
/// therefore reported no supported levels, codex-acp never published the
/// `reasoning_effort` option, and `session/set_config_option` had nothing to
/// apply. Projecting this file makes the Model's declared levels the answer.
///
/// The same entry carries a declared context window. Without the catalogue
/// Codex answers from its bundled entry and reports that entry's window — and
/// its `effective_context_window_percent` — instead of the declaration.
///
/// The file *replaces* the bundled catalogue instead of extending it, so every
/// enabled Model of the binding is listed: an omitted Provider id would fall
/// back to bundled metadata and, with it, to a vocabulary it never declared.
/// A Model that declares no levels is still listed, with an empty level list —
/// selectable, and honestly offering no thinking depth.
fn codex_model_catalog_overlay(
    provider: &ModelProviderProfile,
    binding: &AgentModelProviderBinding,
) -> VibexResult<Option<ManagedProjectionOverlay>> {
    let mut models = binding
        .configured_models
        .iter()
        .filter(|model| model.enabled)
        .collect::<Vec<_>>();
    if !codex_projects_model_catalog(provider, binding) {
        return Ok(None);
    }
    // Codex sorts the picker by `priority` ascending and marks the first entry
    // as its recommendation, so the Provider's own default Model is listed
    // first and the rest keep the order the binding has them in.
    if let Some(default_id) = provider.default_model_id.as_deref() {
        models.sort_by_key(|model| model.provider_model_id != default_id);
    }
    let mut entries = Vec::with_capacity(models.len());
    for (index, model) in models.iter().enumerate() {
        entries.push(codex_catalog_entry(provider, model, index)?);
    }
    Ok(Some(ManagedProjectionOverlay {
        relative_path: CODEX_MODEL_CATALOG_FILE.to_string(),
        format: "json".to_string(),
        content: serialized_json(serde_json::json!({ "models": entries }))?,
        contains_secret_reference: false,
    }))
}

/// The Provider record a binding Model projects, if the Provider still has it.
fn codex_configured_model<'a>(
    provider: &'a ModelProviderProfile,
    model: &AgentConfiguredModelBinding,
) -> Option<&'a ModelProviderCatalogEntry> {
    provider.configured_models.iter().find(|configured| {
        configured.id == model.provider_model_id || configured.id == model.agent_model_id
    })
}

/// One `models[]` entry of the projected catalogue.
///
/// Every field Codex deserializes without a default has to be present, and an
/// entry without a prompt is worse than rejected: it runs the session with no
/// developer instructions at all. The prompt is the reduced one Codex itself
/// assembles for a Model it does not know, so projecting an alias id does not
/// rewrite the instructions that session ran under before this catalogue
/// existed.
fn codex_catalog_entry(
    provider: &ModelProviderProfile,
    model: &AgentConfiguredModelBinding,
    index: usize,
) -> VibexResult<serde_json::Value> {
    let configured = codex_configured_model(provider, model);
    let capabilities = configured.map(|configured| &configured.capabilities);
    let declared = capabilities.and_then(|capabilities| capabilities.reasoning_efforts.as_ref());
    let levels = match declared {
        Some(declared) => {
            // The control cannot offer a table it cannot label, and the
            // Provider editor refuses to save one; a stale record names the
            // Model here rather than projecting a half-written ladder.
            declared.validate().map_err(|reason| {
                VibexError::validation(
                    "codex_model_reasoning_efforts_invalid",
                    "the Model's declared thinking depth cannot be projected to Codex",
                )
                .with_diagnostic("model", model.agent_model_id.as_str())
                .with_diagnostic("reason", reason)
            })?;
            declared
                .declared_levels()
                .map(|(level, wire)| codex_reasoning_preset(level, wire))
                .collect::<Vec<_>>()
        }
        None => Vec::new(),
    };
    let context_window = capabilities
        .and_then(|capabilities| capabilities.context_tokens)
        .map(u64::from)
        .unwrap_or(CODEX_DEFAULT_CONTEXT_WINDOW);
    let display_name = configured
        .and_then(|configured| configured.display_name.clone())
        .unwrap_or_else(|| model.agent_model_id.clone());
    let mut entry = serde_json::Map::new();
    entry.insert("slug".to_string(), serde_json::json!(model.agent_model_id));
    entry.insert("display_name".to_string(), serde_json::json!(display_name));
    entry.insert("shell_type".to_string(), serde_json::json!("unified_exec"));
    entry.insert("visibility".to_string(), serde_json::json!("list"));
    entry.insert("supported_in_api".to_string(), serde_json::json!(true));
    // Codex ranks the picker by priority and treats the highest one as the
    // default Model; the binding's own order is the order the Provider lists.
    entry.insert(
        "priority".to_string(),
        serde_json::json!(i32::try_from(index).unwrap_or(i32::MAX)),
    );
    entry.insert("support_verbosity".to_string(), serde_json::json!(false));
    entry.insert(
        "truncation_policy".to_string(),
        serde_json::json!({ "mode": "bytes", "limit": 10_000 }),
    );
    entry.insert(
        "experimental_supported_tools".to_string(),
        serde_json::json!([]),
    );
    entry.insert(
        "context_window".to_string(),
        serde_json::json!(context_window),
    );
    entry.insert(
        "max_context_window".to_string(),
        serde_json::json!(context_window),
    );
    entry.insert(
        "supported_reasoning_levels".to_string(),
        serde_json::Value::Array(levels.clone()),
    );
    if let Some(default_level) = codex_default_reasoning_level(declared) {
        entry.insert(
            "default_reasoning_level".to_string(),
            serde_json::json!(default_level),
        );
    }
    entry.insert(
        "model_messages".to_string(),
        serde_json::json!({ "instructions_template": CODEX_MODEL_INSTRUCTIONS }),
    );
    Ok(serde_json::Value::Object(entry))
}

/// One selectable level, spelled the way dispatch would send it.
fn codex_reasoning_preset(
    level: ProviderReasoningEffortLevel,
    wire: Option<&str>,
) -> serde_json::Value {
    serde_json::json!({
        "effort": codex_effort_spelling(level, wire),
        "description": codex_reasoning_description(level),
    })
}

/// The string Codex holds for a level, which is what it sends as `effort`.
///
/// A declaration that names its own spelling wins: an endpoint's vocabulary is
/// the only authority on what it accepts. `off` without a spelling becomes
/// `none`, the Responses word for the same state — Codex always sends the level
/// its control holds, so the empty spelling cannot travel as "no field".
fn codex_effort_spelling(level: ProviderReasoningEffortLevel, wire: Option<&str>) -> String {
    match wire {
        Some(wire) => wire.to_string(),
        None if level == ProviderReasoningEffortLevel::Off => "none".to_string(),
        None => level.as_str().to_string(),
    }
}

fn codex_reasoning_description(level: ProviderReasoningEffortLevel) -> &'static str {
    match level {
        ProviderReasoningEffortLevel::Off => "Turns reasoning off",
        ProviderReasoningEffortLevel::Minimal => "Fastest responses with the least reasoning",
        ProviderReasoningEffortLevel::Low => "Fast responses with lighter reasoning",
        ProviderReasoningEffortLevel::Medium => "Balances speed and reasoning depth",
        ProviderReasoningEffortLevel::High => "Greater reasoning depth for complex problems",
        ProviderReasoningEffortLevel::Xhigh => "Extra high reasoning depth",
        ProviderReasoningEffortLevel::Max => "Maximum reasoning depth",
    }
}

/// The level the session starts on before the reader picks one.
///
/// Codex applies it to the first turn, so it must be a level the Model really
/// offers — never the `off`/`none` entry, which would begin a reasoning Model
/// with reasoning disabled. The preference matches the composer's own default
/// (`xhigh`, `high`, `medium`); a ladder without those starts at its shallowest
/// declared thinking level.
fn codex_default_reasoning_level(
    declared: Option<&ProviderModelReasoningEfforts>,
) -> Option<String> {
    const PREFERRED: [&str; 3] = ["xhigh", "high", "medium"];
    let thinking = declared?
        .declared_levels()
        .filter(|(level, _)| *level != ProviderReasoningEffortLevel::Off)
        .map(|(level, wire)| codex_effort_spelling(level, wire))
        .collect::<Vec<_>>();
    PREFERRED
        .iter()
        .find_map(|candidate| {
            thinking
                .iter()
                .find(|effort| effort.eq_ignore_ascii_case(candidate))
                .cloned()
        })
        .or_else(|| thinking.first().cloned())
}

fn opencode_overlay(
    provider: &ModelProviderProfile,
    binding: &AgentModelProviderBinding,
    endpoint: Option<&ModelProviderEndpoint>,
) -> VibexResult<String> {
    let base_provider_id = sanitize_provider_id(
        provider
            .vendor_hint
            .as_deref()
            .unwrap_or_else(|| provider.id.as_str()),
    );
    let mut providers = BTreeMap::<String, serde_json::Value>::new();
    for model in binding
        .configured_models
        .iter()
        .filter(|model| model.enabled)
    {
        let (provider_id, npm) = opencode_provider_identity(&base_provider_id, model);
        let model_endpoint = opencode_endpoint_for_model(provider, binding, endpoint, model);
        let model_endpoint_url = model_endpoint
            .map(|endpoint| opencode_base_url_for_model(&endpoint.url, &model.wire_protocol_id));
        let entry = providers.entry(provider_id.clone()).or_insert_with(|| {
            let mut options = serde_json::Map::new();
            if let Some(endpoint) = model_endpoint_url.as_deref() {
                options.insert(
                    "baseURL".to_string(),
                    serde_json::Value::String(endpoint.to_string()),
                );
            }
            serde_json::json!({
                "name": provider.display_name,
                "npm": npm,
                "options": options,
                "models": {}
            })
        });
        if let Some(models) = entry
            .get_mut("models")
            .and_then(serde_json::Value::as_object_mut)
        {
            let catalog_entry = provider
                .configured_models
                .iter()
                .find(|entry| entry.id == model.provider_model_id);
            let mut model_config = serde_json::Map::new();
            if let Some(display_name) = catalog_entry.and_then(|entry| entry.display_name.clone()) {
                model_config.insert("name".to_string(), serde_json::Value::String(display_name));
            }
            opencode_apply_model_capabilities(
                &mut model_config,
                catalog_entry.map(|entry| &entry.capabilities),
                npm,
                &model.agent_model_id,
            )?;
            models.insert(
                opencode_model_key(&provider_id, &model.agent_model_id),
                serde_json::Value::Object(model_config),
            );
        }
    }
    if providers.is_empty() {
        providers.insert(
            base_provider_id.clone(),
            serde_json::json!({
                "name": provider.display_name,
                "npm": "@ai-sdk/openai",
                "options": endpoint.map_or_else(serde_json::Map::new, |endpoint| {
                    serde_json::Map::from_iter([(
                        "baseURL".to_string(),
                        serde_json::Value::String(endpoint.url.clone()),
                    )])
                }),
                "models": {}
            }),
        );
    }
    for value in providers.values_mut() {
        let npm = value
            .get("npm")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string();
        if let Some(options) = value
            .get_mut("options")
            .and_then(serde_json::Value::as_object_mut)
        {
            if provider
                .credentials
                .iter()
                .any(|credential| credential.credential.secret_reference().is_some())
            {
                let secret_reference = format!("{{env:{OPENCODE_SECRET_ENV}}}");
                if npm == "@ai-sdk/amazon-bedrock" {
                    let headers = options
                        .entry("headers".to_string())
                        .or_insert_with(|| serde_json::json!({}));
                    if let Some(headers) = headers.as_object_mut() {
                        headers.insert(
                            "Authorization".to_string(),
                            serde_json::Value::String(format!("Bearer {secret_reference}")),
                        );
                    }
                } else {
                    options.insert(
                        "apiKey".to_string(),
                        serde_json::Value::String(secret_reference),
                    );
                }
            }
            for header in &provider.headers {
                match &header.value {
                    ModelProviderHeaderValue::NonSecretLiteral(value) => {
                        let headers = options
                            .entry("headers".to_string())
                            .or_insert_with(|| serde_json::json!({}));
                        if let Some(headers) = headers.as_object_mut() {
                            headers.insert(
                                header.name.clone(),
                                serde_json::Value::String(value.clone()),
                            );
                        }
                    }
                    // OpenCode substitutes `{env:...}` across its config, so a
                    // session variable travels as an environment reference the
                    // launch fills from the session that owns the process.
                    ModelProviderHeaderValue::DynamicVariable(variable) => {
                        let headers = options
                            .entry("headers".to_string())
                            .or_insert_with(|| serde_json::json!({}));
                        if let Some(headers) = headers.as_object_mut() {
                            headers.insert(
                                header.name.clone(),
                                serde_json::Value::String(format!(
                                    "{{env:{}}}",
                                    variable.env_key()
                                )),
                            );
                        }
                    }
                    ModelProviderHeaderValue::SecretReference(_) => {}
                }
            }
        }
    }
    let enabled_providers = providers.keys().cloned().collect::<Vec<_>>();
    let mut root = BTreeMap::<String, serde_json::Value>::new();
    root.insert(
        "$schema".to_string(),
        serde_json::Value::String("https://opencode.ai/config.json".to_string()),
    );
    root.insert(
        "provider".to_string(),
        serde_json::to_value(providers).map_err(encode_error)?,
    );
    root.insert(
        "enabled_providers".to_string(),
        serde_json::to_value(enabled_providers).map_err(encode_error)?,
    );
    // OpenCode resolves permissions per agent and gives agent rules precedence
    // over global rules. `external_directory` has to be listed explicitly: it
    // defaults to `ask`, so without it every workspace-external read (a user
    // config file, a sibling checkout) still prompts in an "auto" mode.
    // `read` and `doom_loop` stay unset so the built-in `.env` rules and the
    // repeated-tool-call guard keep asking.
    let mut auto_accept_agent = serde_json::Map::new();
    auto_accept_agent.insert(
        OPENCODE_AUTO_ACCEPT_AGENT_ID.to_string(),
        serde_json::json!({
            "description": "Auto-accept file edits, shell commands, web access, and paths outside the workspace. Vibex-managed; .env reads and repeated-tool-loop guards still ask.",
            "mode": "primary",
            "permission": {
                "edit": "allow",
                "bash": "allow",
                "webfetch": "allow",
                "websearch": "allow",
                "external_directory": "allow"
            }
        }),
    );
    root.insert(
        "agent".to_string(),
        serde_json::Value::Object(auto_accept_agent),
    );
    if let Some(default_model) = provider.default_model_id.as_deref() {
        let qualified = binding
            .configured_models
            .iter()
            .find(|model| model.enabled && model.provider_model_id == default_model)
            .map(|model| {
                let (provider_id, _) = opencode_provider_identity(&base_provider_id, model);
                format!(
                    "{provider_id}/{}",
                    opencode_model_key(&provider_id, &model.agent_model_id)
                )
            })
            .unwrap_or_else(|| format!("{base_provider_id}/{default_model}"));
        root.insert("model".to_string(), serde_json::Value::String(qualified));
    }
    serde_json::to_string(&root).map_err(encode_error)
}

fn opencode_endpoint_for_model<'a>(
    provider: &'a ModelProviderProfile,
    binding: &AgentModelProviderBinding,
    selected_endpoint: Option<&'a ModelProviderEndpoint>,
    model: &AgentConfiguredModelBinding,
) -> Option<&'a ModelProviderEndpoint> {
    if binding.projection_overrides.endpoint_id.is_some()
        && let Some(endpoint) = selected_endpoint
        && endpoint
            .wire_protocol_id
            .as_deref()
            .is_none_or(|protocol| protocol == model.wire_protocol_id)
    {
        return Some(endpoint);
    }
    provider.primary_api_endpoint_for_protocol(&model.wire_protocol_id)
}

/// OpenCode delegates Anthropic requests to the AI SDK, whose `baseURL` is the
/// API root and whose transport appends `/messages`. Vibex provider endpoints
/// are stored as provider roots, so add the Anthropic `/v1` prefix at this
/// boundary while preserving already-versioned or full `/messages` URLs.
fn opencode_base_url_for_model(endpoint: &str, wire_protocol_id: &str) -> String {
    if wire_protocol_id != vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES {
        return endpoint.to_string();
    }
    let trimmed = endpoint.trim().trim_end_matches('/');

    let Ok(mut url) = reqwest::Url::parse(trimmed) else {
        return if trimmed.ends_with("/v1") || trimmed.ends_with("/messages") {
            trimmed.to_string()
        } else {
            format!("{trimmed}/v1")
        };
    };
    let path = url.path().trim_end_matches('/').to_string();
    if path.ends_with("/messages") {
        url.set_path(path.trim_end_matches("/messages"));
    } else if !path.ends_with("/v1") {
        let versioned_path = if path.is_empty() {
            "/v1".to_string()
        } else {
            format!("{path}/v1")
        };
        url.set_path(&versioned_path);
    }
    url.to_string().trim_end_matches('/').to_string()
}

fn opencode_provider_identity<'a>(
    base_provider_id: &str,
    model: &'a AgentConfiguredModelBinding,
) -> (String, &'a str) {
    let npm = model.sdk_adapter_id.as_deref().unwrap_or("@ai-sdk/openai");
    let suffix = match model.wire_protocol_id.as_str() {
        vibex_core::WIRE_PROTOCOL_OPENAI_RESPONSES => "responses",
        vibex_core::WIRE_PROTOCOL_OPENAI_CHAT_COMPLETIONS => "chat",
        vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES => "anthropic",
        vibex_core::WIRE_PROTOCOL_GOOGLE_GENERATIVE_AI => "google",
        vibex_core::WIRE_PROTOCOL_GOOGLE_VERTEX => "google-vertex",
        vibex_core::WIRE_PROTOCOL_AWS_BEDROCK_CONVERSE => "bedrock",
        _ => "custom",
    };
    let provider_id = if suffix == "responses" {
        base_provider_id.to_string()
    } else {
        format!("{base_provider_id}-{suffix}")
    };
    (provider_id, npm)
}

/// Project declared Model capabilities into an OpenCode model object.
///
/// OpenCode resolves every capability it is not told about to `false`, because
/// a Vibex-generated provider id never matches a models.dev provider and so
/// inherits no upstream metadata. An omitted flag therefore reads as
/// "unsupported" and silently disables reasoning depth, run modes, and image
/// input for the Model.
///
/// Only explicitly declared capabilities are emitted. An undeclared field stays
/// absent so a Model with nothing declared still projects as `{}`, which keeps
/// the documented empty-model-object contract intact. Vibex never infers a
/// capability from a Model id.
///
/// When `reasoning_efforts` is explicitly declared, Vibex projects it into
/// OpenCode's `variants` map using the target AI SDK adapter's option shape so
/// custom/proxied Model ids expose the declared effort levels (such as `xhigh`
/// on `@ai-sdk/google`). When `reasoning` is explicitly `false`, an empty
/// `variants: {}` is also emitted because OpenCode 2.x ignores a bare
/// `reasoning: false` on legacy inline model entries and would otherwise derive
/// default effort variants. When `reasoning_efforts` is unset and `reasoning`
/// is not `false`, `variants` stays absent so OpenCode keeps its own defaults.
fn opencode_apply_model_capabilities(
    model_config: &mut serde_json::Map<String, serde_json::Value>,
    capabilities: Option<&ProviderModelCapabilities>,
    npm: &str,
    model_id: &str,
) -> VibexResult<()> {
    let Some(capabilities) = capabilities.filter(|capabilities| !capabilities.is_empty()) else {
        return Ok(());
    };
    if let Some(reasoning) = capabilities.reasoning {
        model_config.insert("reasoning".to_string(), serde_json::Value::Bool(reasoning));
    }
    if capabilities.reasoning == Some(false) {
        model_config.insert(
            "variants".to_string(),
            serde_json::Value::Object(serde_json::Map::new()),
        );
    } else if let Some(declared) = capabilities.reasoning_efforts.as_ref() {
        declared.validate().map_err(|reason| {
            VibexError::validation(
                "opencode_model_reasoning_efforts_invalid",
                "the Model's declared thinking depth cannot be projected to OpenCode",
            )
            .with_diagnostic("model", model_id)
            .with_diagnostic("reason", reason)
        })?;
        let mut variants = serde_json::Map::new();
        for (level, wire) in declared.declared_levels() {
            variants.insert(
                level.as_str().to_string(),
                opencode_reasoning_variant(npm, level, wire),
            );
        }
        model_config.insert("variants".to_string(), serde_json::Value::Object(variants));
    }
    if let Some(temperature) = capabilities.temperature {
        model_config.insert(
            "temperature".to_string(),
            serde_json::Value::Bool(temperature),
        );
    }

    // `attachment` gates prompt attachments as a whole; `modalities.input`
    // gates the individual part types. OpenCode needs both to accept an image.
    let image_input = capabilities.image_input.unwrap_or(false);
    let pdf_input = capabilities.pdf_input.unwrap_or(false);
    if capabilities.image_input.is_some() || capabilities.pdf_input.is_some() {
        model_config.insert(
            "attachment".to_string(),
            serde_json::Value::Bool(image_input || pdf_input),
        );
        let mut input = vec![serde_json::Value::String("text".to_string())];
        if image_input {
            input.push(serde_json::Value::String("image".to_string()));
        }
        if pdf_input {
            input.push(serde_json::Value::String("pdf".to_string()));
        }
        model_config.insert(
            "modalities".to_string(),
            serde_json::json!({
                "input": input,
                "output": ["text"],
            }),
        );
    }

    // OpenCode requires both bounds together, and treats zero as "unknown".
    if let (Some(context), Some(output)) = (capabilities.context_tokens, capabilities.output_tokens)
    {
        model_config.insert(
            "limit".to_string(),
            serde_json::json!({ "context": context, "output": output }),
        );
    }
    Ok(())
}

/// Build one OpenCode `models.<id>.variants.<level>` object for the target AI
/// SDK adapter.
///
/// A `None` wire spelling (valid only for `off`) maps to `{}` so OpenCode
/// exposes the level without attaching reasoning parameters to the request.
/// Numeric wire spellings (e.g. `"0"`, `"8192"`) project as explicit token
/// budgets for `@ai-sdk/anthropic` (`thinking.type = "enabled", budgetTokens`)
/// and `@ai-sdk/google` / `@ai-sdk/google-vertex` (`thinkingConfig.thinkingBudget`),
/// while symbolic spellings project as adaptive effort / `thinkingLevel`. For
/// non-numeric disabled spellings (`"none"`, `"disabled"`), Google omits
/// `thinkingBudget` so Gemini 4+ models that reject `thinkingBudget` do not fail
/// with HTTP 400, and OpenAI omits `reasoningSummary` / `include`.
fn opencode_reasoning_variant(
    npm: &str,
    level: vibex_core::ProviderReasoningEffortLevel,
    wire: Option<&str>,
) -> serde_json::Value {
    let Some(wire) = wire else {
        return serde_json::json!({});
    };
    let wire = wire.trim();
    let numeric_budget = wire.parse::<u64>().ok();
    let is_disabled = level == vibex_core::ProviderReasoningEffortLevel::Off
        || wire.eq_ignore_ascii_case("none")
        || wire.eq_ignore_ascii_case("disabled")
        || numeric_budget == Some(0);
    match npm {
        "@ai-sdk/openai" => {
            if is_disabled {
                serde_json::json!({
                    "reasoningEffort": wire,
                })
            } else {
                serde_json::json!({
                    "reasoningEffort": wire,
                    "reasoningSummary": "auto",
                    "include": ["reasoning.encrypted_content"],
                })
            }
        }
        "@ai-sdk/openai-compatible" => serde_json::json!({
            "reasoningEffort": wire,
        }),
        "@ai-sdk/anthropic" => {
            if is_disabled {
                serde_json::json!({
                    "thinking": { "type": "disabled" },
                })
            } else if let Some(budget_tokens) = numeric_budget {
                serde_json::json!({
                    "thinking": {
                        "type": "enabled",
                        "budgetTokens": budget_tokens,
                    },
                })
            } else {
                serde_json::json!({
                    "thinking": {
                        "type": "adaptive",
                        "display": "summarized",
                    },
                    "effort": wire,
                })
            }
        }
        "@ai-sdk/google" | "@ai-sdk/google-vertex" => {
            if let Some(budget) = numeric_budget {
                serde_json::json!({
                    "thinkingConfig": {
                        "includeThoughts": budget > 0,
                        "thinkingBudget": budget,
                    },
                })
            } else if is_disabled {
                serde_json::json!({
                    "thinkingConfig": {
                        "includeThoughts": false,
                    },
                })
            } else {
                serde_json::json!({
                    "thinkingConfig": {
                        "includeThoughts": true,
                        "thinkingLevel": wire,
                    },
                })
            }
        }
        "@ai-sdk/amazon-bedrock" => {
            if is_disabled {
                serde_json::json!({
                    "reasoningConfig": { "type": "disabled" },
                })
            } else {
                serde_json::json!({
                    "reasoningConfig": {
                        "type": "enabled",
                        "maxReasoningEffort": wire,
                    },
                })
            }
        }
        _ => serde_json::json!({
            "reasoningEffort": wire,
        }),
    }
}

fn opencode_model_key(provider_id: &str, model_id: &str) -> String {
    model_id
        .strip_prefix(&format!("{provider_id}/"))
        .unwrap_or(model_id)
        .to_string()
}

/// The product-to-runtime model id mapping for one persisted binding. Disabled
/// Models are omitted so a Model the user turned off cannot claim a runtime id
/// that an enabled Model needs.
fn legacy_model_id_projection_entries(
    provider: &ModelProviderProfile,
    descriptor: &AgentProviderProjectionDescriptor,
    binding: &AgentModelProviderBinding,
) -> Vec<LegacyAgentProviderModelIdProjection> {
    binding
        .configured_models
        .iter()
        .filter(|model| model.enabled)
        .map(|model| LegacyAgentProviderModelIdProjection {
            product_model_id: model.provider_model_id.clone(),
            runtime_model_id: projected_runtime_model_id(provider, descriptor, model),
            runtime_model_id_aliases: projected_runtime_model_id_aliases(
                provider, descriptor, model,
            ),
        })
        .collect()
}

const ANTIGRAVITY_THINKING_SUFFIXES: [&str; 6] = [
    "-extra_high",
    "-xhigh",
    "-high",
    "-medium",
    "-low",
    "-minimal",
];

const ANTIGRAVITY_BUILTIN_THINKING_FAMILIES: [&str; 10] = [
    "gemini-4-carbon",
    "gemini-4-neon",
    "gemini-4-hydrogen",
    "gemini-4-argon",
    "gemini-helium",
    "gemini-3.8-flash",
    "gemini-3.7-flash",
    "gemini-3.6-flash",
    "gemini-3.5-flash",
    "gemini-3.1-pro",
];

/// Thinking levels advertised by `agy_acp_server`'s built-in
/// `DEFAULT_MODEL_METADATA_MAP` for `model_id`, in ascending effort order.
pub fn antigravity_thinking_levels(model_id: &str) -> &'static [&'static str] {
    match antigravity_thinking_family(model_id) {
        Some("gemini-4-neon" | "gemini-4-hydrogen" | "gemini-helium") => {
            &["low", "medium", "high", "extra_high"]
        }
        Some("gemini-3.1-pro") => &["low", "high"],
        Some(_) => &["low", "medium", "high"],
        None => &[],
    }
}

/// Strips a built-in Antigravity thinking-level suffix (`-minimal`, `-low`,
/// `-medium`, `-high`, `-xhigh`, `-extra_high`) only when the base name is one
/// of Antigravity's own thinking-level model families.
///
/// `agy_acp_server` only translates suffixes for exact keys in its built-in
/// `DEFAULT_MODEL_METADATA_MAP`. Any other id (including namespaced proxy ids
/// like `models/any/gemini-4-neon`, route-group ids like `group/...`, or
/// unmapped Gemini ids) is forwarded verbatim on the wire, so synthesizing a
/// `-high` suffix for it corrupts the upstream model name.
pub fn antigravity_thinking_family(model_id: &str) -> Option<&str> {
    let trimmed = model_id.trim();
    if trimmed.is_empty() || trimmed.contains('/') {
        return None;
    }
    let family = ANTIGRAVITY_THINKING_SUFFIXES
        .iter()
        .find_map(|suffix| trimmed.strip_suffix(suffix))
        .unwrap_or(trimmed);
    ANTIGRAVITY_BUILTIN_THINKING_FAMILIES
        .contains(&family)
        .then_some(family)
}

/// Whether `model_id` is a built-in Antigravity thinking-level family (bare or
/// already suffixed) whose `-low`/`-medium`/`-high`/`-extra_high` suffix
/// `agy_acp_server` strips into `thinkingConfig.thinkingLevel`.
pub fn antigravity_supports_thinking_suffix(model_id: &str) -> bool {
    antigravity_thinking_family(model_id).is_some()
}

/// Projects an Antigravity model id into the runtime spelling `agy_acp_server`
/// expects: built-in bare thinking families default to `-high` (already-suffixed
/// ids stay unchanged), while custom, namespaced, and route-group model ids
/// remain verbatim.
pub fn antigravity_projected_model_id(model_id: &str) -> String {
    let trimmed = model_id.trim();
    if !antigravity_supports_thinking_suffix(trimmed) {
        return trimmed.to_string();
    }
    if ANTIGRAVITY_THINKING_SUFFIXES
        .iter()
        .any(|suffix| trimmed.ends_with(suffix))
    {
        return trimmed.to_string();
    }
    format!("{trimmed}-high")
}

fn projected_runtime_model_id(
    provider: &ModelProviderProfile,
    descriptor: &AgentProviderProjectionDescriptor,
    model: &AgentConfiguredModelBinding,
) -> String {
    if descriptor.route.agent_id.as_str() == "antigravity" {
        return antigravity_projected_model_id(&model.agent_model_id);
    }
    if matches!(
        descriptor.provider_control,
        AgentProviderControl::ManagedConfigOverlay {
            strategy: ConfigOverlayStrategy::OpenCodeInlineProvider
        }
    ) || matches!(
        descriptor.model_control,
        AgentModelControl::ManagedConfigOverlay {
            strategy: ConfigOverlayStrategy::OpenCodeInlineProvider
        }
    ) {
        let base_provider_id = sanitize_provider_id(
            provider
                .vendor_hint
                .as_deref()
                .unwrap_or_else(|| provider.id.as_str()),
        );
        let (provider_id, _) = opencode_provider_identity(&base_provider_id, model);
        return format!(
            "{provider_id}/{}",
            opencode_model_key(&provider_id, &model.agent_model_id)
        );
    }
    if matches!(
        descriptor.provider_control,
        AgentProviderControl::ManagedConfigOverlay {
            strategy: ConfigOverlayStrategy::ZcodeJson
        }
    ) || matches!(
        descriptor.model_control,
        AgentModelControl::ManagedConfigOverlay {
            strategy: ConfigOverlayStrategy::ZcodeJson
        }
    ) {
        // zcode-acp-server uses a bare model id for built-in ZCode plans and
        // `providerId\\modelId` for projected third-party providers. Vibex
        // projections are always custom providers, so preserve that ownership
        // in the ACP model option instead of letting the bridge resolve the id
        // against an unrelated built-in plan.
        let provider_id = sanitize_provider_id(
            provider
                .vendor_hint
                .as_deref()
                .unwrap_or_else(|| provider.id.as_str()),
        );
        return format!("{provider_id}\\{}", model.agent_model_id);
    }
    if matches!(
        descriptor.provider_control,
        AgentProviderControl::ManagedConfigOverlay {
            strategy: ConfigOverlayStrategy::PiModelsJson
                | ConfigOverlayStrategy::KimchiModelsJson
                | ConfigOverlayStrategy::OmpModelsJson
        }
    ) || matches!(
        descriptor.model_control,
        AgentModelControl::ManagedConfigOverlay {
            strategy: ConfigOverlayStrategy::PiModelsJson
                | ConfigOverlayStrategy::KimchiModelsJson
                | ConfigOverlayStrategy::OmpModelsJson
        }
    ) {
        let provider_id = sanitize_provider_id(
            provider
                .vendor_hint
                .as_deref()
                .unwrap_or_else(|| provider.id.as_str()),
        );
        return format!(
            "{provider_id}/{}",
            model
                .agent_model_id
                .strip_prefix(&format!("{provider_id}/"))
                .unwrap_or(&model.agent_model_id)
        );
    }
    if matches!(
        descriptor.provider_control,
        AgentProviderControl::ManagedConfigOverlay {
            strategy: ConfigOverlayStrategy::HermesYaml
        }
    ) || matches!(
        descriptor.model_control,
        AgentModelControl::ManagedConfigOverlay {
            strategy: ConfigOverlayStrategy::HermesYaml
        }
    ) {
        // Hermes exposes custom-provider models through ACP as `custom:<model>`
        // regardless of the provider name in config.yaml. Keep this mapping
        // idempotent for callers that already supplied the qualified form.
        let model_id = model
            .agent_model_id
            .strip_prefix("custom:")
            .unwrap_or(&model.agent_model_id);
        return format!("custom:{model_id}");
    }
    model.agent_model_id.clone()
}

/// Whether a descriptor projects the DeepSeek Harness `settings.yaml` overlay.
///
/// Every Harness-specific derivation — the route id, the read-back model alias,
/// and the route-derived credential name — keys off this same shape, so they
/// cannot disagree about which Agent they are describing.
fn projects_deepseek_harness_settings(descriptor: &AgentProviderProjectionDescriptor) -> bool {
    matches!(
        descriptor.provider_control,
        AgentProviderControl::ManagedConfigOverlay {
            strategy: ConfigOverlayStrategy::DeepseekHarnessSettingsYaml
        }
    ) || matches!(
        descriptor.model_control,
        AgentModelControl::ManagedConfigOverlay {
            strategy: ConfigOverlayStrategy::DeepseekHarnessSettingsYaml
        }
    )
}

/// Runtime spellings the Agent may report for a Model whose projected ACP
/// option id is not the one it echoes.
///
/// The DeepSeek Harness names every model option `route::model` once more than
/// one provider route is registered — `deepseek-harness-acp` 0.4.33 changed
/// that trigger from "not the current default route" to "more than one route",
/// and the Harness always mounts its own `deepseek-official` route beside the
/// projected `llm-pi-ai` one, so the qualifier is always present. The bare id
/// stays the projected form because 0.4.32 answers `route::model` with
/// `-32602 unknown model`; the qualified spelling is therefore a read-back
/// alias, which is what keeps both Adapter versions working against one
/// projection. Vibex derives the route id exactly as the settings projection
/// writes it, so the two cannot drift.
fn projected_runtime_model_id_aliases(
    provider: &ModelProviderProfile,
    descriptor: &AgentProviderProjectionDescriptor,
    model: &AgentConfiguredModelBinding,
) -> Vec<String> {
    if !projects_deepseek_harness_settings(descriptor) {
        return Vec::new();
    }
    let model_id = projection_model_id(Some(model));
    let Some(model_id) = model_id else {
        return Vec::new();
    };
    vec![format!(
        "{}::{model_id}",
        deepseek_harness_route_id(provider)
    )]
}

/// The `llm-pi-ai` route id the Harness settings projection registers for a
/// Vibex Profile. The Harness qualifies model option ids with exactly this
/// name, so the settings overlay and the read-back alias must derive it the
/// same way.
fn deepseek_harness_route_id(provider: &ModelProviderProfile) -> String {
    sanitize_provider_id(
        provider
            .vendor_hint
            .as_deref()
            .unwrap_or_else(|| provider.id.as_str()),
    )
}

/// The Secret environment name the ACP wrapper derives from a route id.
///
/// The wrapper gates every prompt on the name it computes from the *route*, not
/// on the `apiKeyEnv` the route's `llm-pi-ai` entry declares: a route that is
/// neither DeepSeek's own nor a known vendor resolves to
/// `<ROUTE_ID>_API_KEY`. `deepseek-harness-acp` 0.4.33 started recording the
/// resolved route id on the session record when a Model switch happens, so the
/// first prompt after a switch asks for the derived name while `session/new` —
/// which still sees no `--provider` — asks for `DEEPSEEK_API_KEY`.
///
/// The transform mirrors the wrapper exactly (collapse runs of non-alphanumeric
/// characters into one `_`, then upper-case), so the projected route id and the
/// credential name it implies cannot drift.
fn deepseek_harness_credential_env_key(route_id: &str) -> String {
    let mut key = String::with_capacity(route_id.len() + "_API_KEY".len());
    let mut separated = false;
    for character in route_id.chars() {
        if character.is_ascii_alphanumeric() {
            key.push(character.to_ascii_uppercase());
            separated = false;
        } else if !separated {
            key.push('_');
            separated = true;
        }
    }
    key.push_str("_API_KEY");
    key
}

/// Secret environment names the projected Harness route may be gated on, beyond
/// the `apiKeyEnv` its settings overlay declares.
fn deepseek_harness_credential_env_aliases(
    descriptor: &AgentProviderProjectionDescriptor,
    provider: &ModelProviderProfile,
) -> Vec<String> {
    if !projects_deepseek_harness_settings(descriptor) {
        return Vec::new();
    }
    vec![deepseek_harness_credential_env_key(
        &deepseek_harness_route_id(provider),
    )]
}

fn require_secret_env_key(key: Option<&str>) -> VibexResult<&str> {
    key.map(str::trim)
        .filter(|key| !key.is_empty())
        .ok_or_else(|| {
            VibexError::validation(
                "agent_projection_secret_env_key_missing",
                "typed Agent overlay is missing its code-owned Secret environment key",
            )
        })
}

fn projection_model_id(model: Option<&AgentConfiguredModelBinding>) -> Option<&str> {
    model
        .map(|model| model.agent_model_id.trim())
        .filter(|model| !model.is_empty())
}

fn projection_wire_protocol(model: Option<&AgentConfiguredModelBinding>) -> &str {
    model
        .map(|model| model.wire_protocol_id.as_str())
        .unwrap_or(vibex_core::WIRE_PROTOCOL_OPENAI_CHAT_COMPLETIONS)
}

fn hermes_api_mode(model: Option<&AgentConfiguredModelBinding>) -> &'static str {
    match projection_wire_protocol(model) {
        vibex_core::WIRE_PROTOCOL_OPENAI_RESPONSES => "codex_responses",
        vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES => "anthropic_messages",
        vibex_core::WIRE_PROTOCOL_AWS_BEDROCK_CONVERSE => "bedrock_converse",
        _ => "chat_completions",
    }
}

fn mistral_vibe_api_style(model: Option<&AgentConfiguredModelBinding>) -> &'static str {
    match projection_wire_protocol(model) {
        vibex_core::WIRE_PROTOCOL_OPENAI_RESPONSES => "openai-responses",
        vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES => "anthropic",
        _ => "openai",
    }
}

fn pi_api_kind(model: Option<&AgentConfiguredModelBinding>) -> &'static str {
    match projection_wire_protocol(model) {
        vibex_core::WIRE_PROTOCOL_OPENAI_RESPONSES => "openai-responses",
        vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES => "anthropic-messages",
        vibex_core::WIRE_PROTOCOL_GOOGLE_GENERATIVE_AI => "google-generative-ai",
        vibex_core::WIRE_PROTOCOL_GOOGLE_VERTEX => "google-vertex",
        vibex_core::WIRE_PROTOCOL_AWS_BEDROCK_CONVERSE => "bedrock-converse-stream",
        _ => "openai-completions",
    }
}

fn factory_droid_provider_kind(model: Option<&AgentConfiguredModelBinding>) -> &'static str {
    match projection_wire_protocol(model) {
        vibex_core::WIRE_PROTOCOL_OPENAI_RESPONSES => "openai",
        vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES => "anthropic",
        _ => "generic-chat-completion-api",
    }
}

fn json_string_if_present(
    object: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    value: Option<&str>,
) {
    if let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) {
        object.insert(
            key.to_string(),
            serde_json::Value::String(value.to_string()),
        );
    }
}

fn serialized_json(value: serde_json::Value) -> VibexResult<String> {
    serde_json::to_string(&value).map_err(encode_error)
}

fn serialized_toml(value: serde_json::Value) -> VibexResult<String> {
    toml::to_string(&value).map_err(|error| {
        VibexError::validation(
            "agent_projection_overlay_encode_failed",
            "typed Agent TOML overlay could not be encoded",
        )
        .with_diagnostic("format", "toml")
        .with_diagnostic("error", error.to_string())
    })
}

fn serialized_yaml(value: serde_json::Value) -> VibexResult<String> {
    serde_yaml::to_string(&value).map_err(|error| {
        VibexError::validation(
            "agent_projection_overlay_encode_failed",
            "typed Agent YAML overlay could not be encoded",
        )
        .with_diagnostic("format", "yaml")
        .with_diagnostic("error", error.to_string())
    })
}

/// Enabled model bindings served by a managed overlay's provider entry.
///
/// Managed overlays describe one provider entry with one API kind, so only
/// bindings whose wire protocol maps to the selected model's kind join the
/// projected model registry. The selected model always leads the group so
/// defaults and serialized ordering stay deterministic; with no selected
/// model every enabled binding is served. Bindings on other wire protocols
/// keep the previous behavior: the Agent only receives the selected default
/// model.
fn overlay_model_group<'a>(
    binding: &'a AgentModelProviderBinding,
    selected: Option<&'a AgentConfiguredModelBinding>,
    kind_of: impl Fn(&AgentConfiguredModelBinding) -> &'static str,
) -> Vec<&'a AgentConfiguredModelBinding> {
    let mut models: Vec<&AgentConfiguredModelBinding> = binding
        .configured_models
        .iter()
        .filter(|model| model.enabled)
        .collect();
    let Some(selected) = selected else {
        return models;
    };
    let selected_kind = kind_of(selected);
    models.retain(|model| model.id == selected.id || kind_of(model) == selected_kind);
    models.sort_by_key(|model| model.id != selected.id);
    models
}

fn zcode_provider_kind(model: &AgentConfiguredModelBinding) -> &'static str {
    match model.wire_protocol_id.as_str() {
        vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES => "anthropic",
        _ => "openai-compatible",
    }
}

fn kimi_provider_type(model: &AgentConfiguredModelBinding) -> &'static str {
    // Kimi Code CLI's accepted provider types are `anthropic`, `openai`,
    // `kimi`, `google-genai`, `openai_responses` and `vertexai`. The archived
    // Python CLI spelled two of them differently — `openai_legacy` and
    // `google_genai` — and 2.x keeps those spellings only in the migration
    // map it applies to an imported legacy config, not at runtime: an entry
    // whose type is outside the set is dropped rather than translated.
    match model.wire_protocol_id.as_str() {
        vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES => "anthropic",
        vibex_core::WIRE_PROTOCOL_OPENAI_RESPONSES => "openai_responses",
        vibex_core::WIRE_PROTOCOL_GOOGLE_GENERATIVE_AI => "google-genai",
        _ => "openai",
    }
}

/// Reasoning variants projected for ZCode model entries.
///
/// This mirrors the capability ZCode itself hardcodes for its always-thinking
/// reference models (levels low/high/max with a `max` default), which is the
/// same vocabulary such gateways advertise when they reject a request.
const ZCODE_PROJECTED_REASONING_VARIANTS: &[&str] = &["low", "high", "max"];
const ZCODE_PROJECTED_REASONING_DEFAULT_VARIANT: &str = "max";

fn zcode_model_entry(
    provider: &ModelProviderProfile,
    model: &AgentConfiguredModelBinding,
    model_id: &str,
) -> serde_json::Value {
    let capabilities = provider
        .configured_models
        .iter()
        .find(|configured| configured.id == model.provider_model_id)
        .map(|configured| &configured.capabilities);
    let mut model_entry = serde_json::Map::new();
    model_entry.insert(
        "name".to_string(),
        serde_json::Value::String(model_id.to_string()),
    );
    if let Some(context) = capabilities.and_then(|value| value.context_tokens) {
        model_entry.insert(
            "limit".to_string(),
            serde_json::json!({ "context": context }),
        );
    }
    // ZCode derives a model's thought-level vocabulary from the `reasoning`
    // declaration on its catalog entry. An entry without concrete variants —
    // or with a bare `enabled` — makes ZCode fall back to a 2-state
    // enabled/disabled vocabulary whose disabled level force-disables thinking
    // in request options. Always-thinking gateways reject those requests with
    // HTTP 400 — including ZCode's internal background queries (session
    // titles, compaction), which always disable thinking — and the failure
    // aborts the whole session. Declaring concrete variants keeps the
    // vocabulary free of a disable-thinking level, so ZCode never emits a
    // thinking-off option for these models. Only an explicit reasoning=false
    // declaration opts out.
    let reasoning_capable = capabilities.is_none_or(|value| value.reasoning != Some(false));
    if reasoning_capable {
        model_entry.insert(
            "reasoning".to_string(),
            serde_json::json!({
                "enabled": true,
                "variants": ZCODE_PROJECTED_REASONING_VARIANTS,
                "defaultVariant": ZCODE_PROJECTED_REASONING_DEFAULT_VARIANT,
            }),
        );
    }
    serde_json::Value::Object(model_entry)
}

fn zcode_overlay(
    provider: &ModelProviderProfile,
    binding: &AgentModelProviderBinding,
    endpoint: Option<&ModelProviderEndpoint>,
    model: Option<&AgentConfiguredModelBinding>,
    secret_env_key: &str,
) -> VibexResult<String> {
    let provider_id = sanitize_provider_id(
        provider
            .vendor_hint
            .as_deref()
            .unwrap_or_else(|| provider.id.as_str()),
    );
    let model_id = projection_model_id(model).unwrap_or("vibex-model");
    let kind = model
        .map(zcode_provider_kind)
        .unwrap_or("openai-compatible");
    let mut options = serde_json::Map::new();
    json_string_if_present(
        &mut options,
        "baseURL",
        endpoint.map(|endpoint| endpoint.url.as_str()),
    );
    options.insert(
        "apiKey".to_string(),
        serde_json::Value::String(overlay_secret_placeholder(secret_env_key)),
    );
    options.insert("apiKeyRequired".to_string(), serde_json::Value::Bool(true));

    // Project every enabled binding on the selected model's wire protocol so
    // the Agent recognizes any of them when a session switches models, not
    // just the profile default.
    let group = overlay_model_group(binding, model, zcode_provider_kind);
    let mut models = serde_json::Map::new();
    if group.is_empty() {
        // No enabled bindings to group: still project the selected model with
        // the same reasoning declaration so the vocabulary guard holds.
        let mut entry = serde_json::Map::new();
        entry.insert(
            "name".to_string(),
            serde_json::Value::String(model_id.to_string()),
        );
        entry.insert(
            "reasoning".to_string(),
            serde_json::json!({
                "enabled": true,
                "variants": ZCODE_PROJECTED_REASONING_VARIANTS,
                "defaultVariant": ZCODE_PROJECTED_REASONING_DEFAULT_VARIANT,
            }),
        );
        models.insert(model_id.to_string(), serde_json::Value::Object(entry));
    } else {
        for model_binding in group {
            let model_id = projection_model_id(Some(model_binding)).unwrap_or("vibex-model");
            models.insert(
                model_id.to_string(),
                zcode_model_entry(provider, model_binding, model_id),
            );
        }
    }

    serialized_json(serde_json::json!({
        "provider": {
            provider_id: {
                "name": provider.display_name,
                "kind": kind,
                "enabled": true,
                "source": "custom",
                "options": options,
                "models": models,
            }
        }
    }))
}

/// ZCode's personal provider table (`<home>/.zcode/v2/provider_config.json`).
///
/// The ACP bridge lists a user-added Provider from the legacy `config.json`
/// provider map, but the backend registry that a Model id is resolved against
/// is built from this table instead: since ZCode 3.12 its desktop writes
/// user-added Providers here and the legacy map stopped syncing. Projecting
/// only `config.json` is therefore enough for the picker — it advertises the
/// route model — and not enough to run a turn. The first prompt materializes
/// the real session, the backend cannot resolve the model, and the turn fails
/// with `CONFIGURATION_ERROR Select a model before continuing` at
/// `turnPhase: model_creation`, while the ACP journal still records a
/// successful `session/new`.
///
/// The schema is ZCode's, validated when the CLI loads the file:
/// `schemaVersion` plus `providerConfigRules.providerRules` for the Provider and
/// `modelConfigRules.providerModelRules` for each model's capabilities. A
/// Provider in the `standard-personal` group must not declare `group`-level
/// model lists (they belong to the built-in groups), and `access` is where the
/// credential lives for a personal Provider.
fn zcode_personal_provider_overlay(
    provider: &ModelProviderProfile,
    binding: &AgentModelProviderBinding,
    endpoint: Option<&ModelProviderEndpoint>,
    model: Option<&AgentConfiguredModelBinding>,
    secret_env_key: &str,
) -> VibexResult<ManagedProjectionOverlay> {
    let provider_id = sanitize_provider_id(
        provider
            .vendor_hint
            .as_deref()
            .unwrap_or_else(|| provider.id.as_str()),
    );
    let secret = serde_json::Value::String(overlay_secret_placeholder(secret_env_key));
    // The wire protocol ZCode speaks to the upstream. `openai-compatible` is
    // ZCode's own name for anything that is not Anthropic Messages.
    let api_type = match model.map(zcode_provider_kind) {
        Some("anthropic") => "anthropic-messages",
        _ => "openai-chat-completions",
    };
    let group = overlay_model_group(binding, model, zcode_provider_kind);
    let mut model_ids = Vec::new();
    let mut model_rules = Vec::new();
    for model_binding in &group {
        let Some(model_id) = projection_model_id(Some(model_binding)) else {
            continue;
        };
        model_ids.push(serde_json::Value::String(model_id.to_string()));
        let configured = provider
            .configured_models
            .iter()
            .find(|configured| configured.id == model_binding.provider_model_id);
        let capabilities = configured.map(|configured| &configured.capabilities);
        let mut config = serde_json::Map::new();
        config.insert("enabled".to_string(), serde_json::Value::Bool(true));
        let mut properties = serde_json::Map::new();
        if let Some(context) = capabilities.and_then(|value| value.context_tokens) {
            properties.insert(
                "contextWindow".to_string(),
                serde_json::Value::from(context),
            );
        }
        if !properties.is_empty() {
            config.insert(
                "properties".to_string(),
                serde_json::Value::Object(properties),
            );
        }
        // An always-thinking gateway rejects the thinking-off level ZCode emits
        // for its own background queries, so the vocabulary keeps the concrete
        // variants and never a disable level. Same reasoning as the
        // `config.json` entry: see `zcode_model_entry`.
        if capabilities.is_none_or(|value| value.reasoning != Some(false)) {
            config.insert(
                "optionSpecs".to_string(),
                serde_json::json!({
                    "reasoningLevel": {
                        "values": ZCODE_PROJECTED_REASONING_VARIANTS,
                    },
                }),
            );
        }
        model_rules.push(serde_json::json!({
            "providerId": provider_id,
            "modelId": model_id,
            "config": serde_json::Value::Object(config),
        }));
    }
    if model_ids.is_empty()
        && let Some(model_id) = projection_model_id(model)
    {
        model_ids.push(serde_json::Value::String(model_id.to_string()));
    }

    let mut provider_config = serde_json::Map::new();
    provider_config.insert(
        "group".to_string(),
        serde_json::Value::String("standard-personal".to_string()),
    );
    provider_config.insert(
        "api".to_string(),
        serde_json::json!({
            "type": api_type,
            "baseUrl": endpoint.map(|endpoint| endpoint.url.as_str()),
        }),
    );
    provider_config.insert(
        "access".to_string(),
        serde_json::json!({"type": "api-key", "apiKey": secret}),
    );
    provider_config.insert(
        "personalModelIds".to_string(),
        serde_json::Value::Array(model_ids.clone()),
    );
    provider_config.insert(
        "modelOrder".to_string(),
        serde_json::Value::Array(model_ids),
    );

    let content = serialized_json(serde_json::json!({
        "schemaVersion": 1,
        "config": {
            "providerConfigRules": {
                "providerRules": [{
                    "providerId": provider_id,
                    "providerName": provider.display_name,
                    "enabled": true,
                    "config": serde_json::Value::Object(provider_config),
                }],
            },
            "modelConfigRules": {
                "providerModelRules": model_rules,
                "manualProviderModelRules": [],
            },
        },
    }))?;
    Ok(ManagedProjectionOverlay {
        relative_path: ".zcode/v2/provider_config.json".to_string(),
        format: "json".to_string(),
        content,
        contains_secret_reference: true,
    })
}

/// Cline CLI's provider store.
///
/// The bridge keys every entry by provider id and reads `provider`, `apiKey`,
/// `model`, and `baseUrl` from that entry's `settings` object. The provider id
/// is one of the two OpenAI-shaped ids Cline accepts a caller-supplied base URL
/// for, and the same id travels in `CLINE_PROVIDER`.
///
/// `version`, `lastUsedProvider`, and `modes` are part of the file Cline itself
/// writes. `tokenSource` and `updatedAt` are what make Cline treat the entry as
/// a hand-configured provider: without them it keeps its own defaults and the
/// request goes out with the provider's built-in model (`gpt-4o`) instead of the
/// projected one. `updatedAt` is derived from the binding rather than read from
/// the clock, so the projection fingerprint stays stable across rebuilds.
/// Formats a binding's creation time the way Cline writes `updatedAt`.
///
/// The value only has to be a valid timestamp of the right shape — Cline uses
/// it to decide the entry is not a stale default — and deriving it from the
/// binding keeps the projection fingerprint deterministic.
fn binding_timestamp(binding: &AgentModelProviderBinding) -> String {
    let millis = binding.updated_at_ms.max(binding.created_at_ms);
    let seconds = millis.div_euclid(1000);
    let remainder = millis.rem_euclid(1000);
    let days = seconds.div_euclid(86_400);
    let time_of_day = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_date_from_days(days);
    let hour = time_of_day / 3600;
    let minute = (time_of_day % 3600) / 60;
    let second = time_of_day % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{remainder:03}Z")
}

/// Converts days since the Unix epoch to a civil date.
fn civil_date_from_days(days: i64) -> (i64, u32, u32) {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * month_prime + 2) / 5 + 1) as u32;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    } as u32;
    let year = if month <= 2 { year + 1 } else { year };
    (year, month, day)
}

fn cline_overlay(
    provider: &ModelProviderProfile,
    binding: &AgentModelProviderBinding,
    endpoint: Option<&ModelProviderEndpoint>,
    model: Option<&AgentConfiguredModelBinding>,
    secret_env_key: &str,
) -> VibexResult<String> {
    // The store entry must describe the Model the session will select. A
    // selected Model whose protocol Cline cannot point at a caller-supplied
    // endpoint must fail rather than silently store a different provider; the
    // first enabled Model is only a fallback for a binding with no selection.
    //
    // A binding with no enabled Model at all is not a mismatch, so it must not
    // fail here. Vibex seeds an internal ACP Profile for every enabled Agent
    // (so "enable and chat" works before a Provider exists) and that row
    // carries no Models; it is not even listed in the Config Center. Refusing
    // to plan it made the whole management snapshot fail, so every unrelated
    // Config Center action reported this error. Such a binding has no Model
    // protocol to derive an id from, so it takes the same Chat-Completions
    // default the environment projection uses and leaves `model` out of the
    // store entry: the launch carries no `CLINE_MODEL` either, and Cline keeps
    // its own catalogue default instead of being told to run an id nobody
    // selected.
    let enabled_models = binding
        .configured_models
        .iter()
        .filter(|configured| configured.enabled)
        .collect::<Vec<_>>();
    let provider_id = match model {
        Some(selected) => cline_provider_id(Some(selected)),
        None if enabled_models.is_empty() => cline_provider_id(None),
        None => enabled_models
            .into_iter()
            .find_map(|configured| cline_provider_id(Some(configured))),
    }
    .ok_or_else(|| {
        VibexError::validation(
            "agent_projection_cline_provider_unsupported",
            "the selected Model has no Cline provider that accepts a custom base URL",
        )
    })?;

    let mut settings = serde_json::Map::new();
    settings.insert(
        "provider".to_string(),
        serde_json::Value::String(provider_id.to_string()),
    );
    settings.insert(
        "apiKey".to_string(),
        serde_json::Value::String(overlay_secret_placeholder(secret_env_key)),
    );
    if let Some(model_id) = projection_model_id(model) {
        settings.insert(
            "model".to_string(),
            serde_json::Value::String(model_id.to_string()),
        );
    }
    json_string_if_present(
        &mut settings,
        "baseUrl",
        endpoint.map(|endpoint| endpoint.url.as_str()),
    );
    // Cline stores per-provider headers as `openAiHeaders` inside the same
    // settings object the CLI reads. Its values are literal.
    let headers = literal_headers(&provider.headers);
    if !headers.is_empty() {
        settings.insert(
            "openAiHeaders".to_string(),
            serde_json::Value::Object(
                headers
                    .into_iter()
                    .map(|(name, value)| (name, serde_json::json!(value)))
                    .collect(),
            ),
        );
    }

    serialized_json(serde_json::json!({
        "version": 1,
        "lastUsedProvider": provider_id,
        "modes": {},
        "providers": {
            provider_id: {
                "settings": serde_json::Value::Object(settings),
                // `cline auth` writes these two, and its ACP bridge reads the
                // entry as "configured by hand" only when `tokenSource` says so.
                // Without `updatedAt` the store entry is ignored and the call
                // goes out with the provider's built-in model (`gpt-4o`)
                // instead of the projected one.
                "tokenSource": "manual",
                "updatedAt": binding_timestamp(binding),
            }
        }
    }))
}

fn crow_cli_overlay(
    provider: &ModelProviderProfile,
    binding: &AgentModelProviderBinding,
    endpoint: Option<&ModelProviderEndpoint>,
    model: Option<&AgentConfiguredModelBinding>,
    secret_env_key: &str,
) -> VibexResult<String> {
    let provider_id = sanitize_provider_id(
        provider
            .vendor_hint
            .as_deref()
            .unwrap_or_else(|| provider.id.as_str()),
    );
    let mut provider_config = serde_json::Map::new();
    provider_config.insert(
        "base_url".to_string(),
        endpoint.map_or(serde_json::Value::Null, |endpoint| {
            serde_json::Value::String(endpoint.url.clone())
        }),
    );
    provider_config.insert(
        "api_key".to_string(),
        serde_json::Value::String(format!("${{{secret_env_key}}}")),
    );
    let mut providers = serde_json::Map::new();
    providers.insert(
        provider_id.clone(),
        serde_json::Value::Object(provider_config),
    );
    let model_id = projection_model_id(model).unwrap_or("vibex-model");
    let group = overlay_model_group(binding, model, |_| "openai-chat-completions");
    let mut models = serde_json::Map::new();
    if group.is_empty() {
        models.insert(
            model_id.to_string(),
            serde_json::json!({"provider": provider_id, "model": model_id}),
        );
    } else {
        for model_binding in group {
            let model_id = projection_model_id(Some(model_binding)).unwrap_or("vibex-model");
            models.insert(
                model_id.to_string(),
                serde_json::json!({"provider": provider_id, "model": model_id}),
            );
        }
    }
    serialized_yaml(serde_json::json!({
        "providers": providers,
        "models": models,
    }))
}

fn dirac_overlay(
    provider: &ModelProviderProfile,
    endpoint: Option<&ModelProviderEndpoint>,
    model: Option<&AgentConfiguredModelBinding>,
) -> VibexResult<String> {
    let endpoint = endpoint.map(|endpoint| endpoint.url.as_str()).unwrap_or("");
    let model_id = projection_model_id(model).unwrap_or("vibex-model");
    let headers = literal_headers(&provider.headers);
    let mut settings = serde_json::json!({
        "actModeApiProvider": "openai",
        "planModeApiProvider": "openai",
        "openAiBaseUrl": endpoint,
        "actModeOpenAiModelId": model_id,
        "planModeOpenAiModelId": model_id,
    });
    // Dirac keeps Cline's flat settings state, where request headers live on
    // `openAiHeaders`. Values are literal.
    if !headers.is_empty()
        && let Some(object) = settings.as_object_mut()
    {
        object.insert(
            "openAiHeaders".to_string(),
            serde_json::Value::Object(
                headers
                    .into_iter()
                    .map(|(name, value)| (name, serde_json::json!(value)))
                    .collect(),
            ),
        );
    }
    serialized_json(settings)
}

fn factory_droid_overlay(
    provider: &ModelProviderProfile,
    binding: &AgentModelProviderBinding,
    endpoint: Option<&ModelProviderEndpoint>,
    model: Option<&AgentConfiguredModelBinding>,
    secret_env_key: &str,
) -> VibexResult<String> {
    let model_id = projection_model_id(model).unwrap_or("vibex-model");
    let vendor = provider
        .vendor_hint
        .as_deref()
        .unwrap_or_else(|| provider.id.as_str());
    let selected_custom_id = sanitize_provider_id(&format!("vibex-{}-{model_id}", vendor));
    let group = overlay_model_group(binding, model, |model| {
        factory_droid_provider_kind(Some(model))
    });
    let mut custom_models = Vec::with_capacity(group.len().max(1));
    if group.is_empty() {
        custom_models.push(factory_droid_custom_model(
            vendor,
            model,
            model_id,
            endpoint,
            secret_env_key,
            &provider.headers,
        ));
    } else {
        for model_binding in group {
            let model_id = projection_model_id(Some(model_binding)).unwrap_or("vibex-model");
            custom_models.push(factory_droid_custom_model(
                vendor,
                Some(model_binding),
                model_id,
                endpoint,
                secret_env_key,
                &provider.headers,
            ));
        }
    }
    serialized_json(serde_json::json!({
        "customModels": custom_models,
        "model": format!("custom:{selected_custom_id}"),
    }))
}

fn factory_droid_custom_model(
    vendor: &str,
    model: Option<&AgentConfiguredModelBinding>,
    model_id: &str,
    endpoint: Option<&ModelProviderEndpoint>,
    secret_env_key: &str,
    headers: &[ModelProviderHeaderReference],
) -> serde_json::Value {
    let custom_id = sanitize_provider_id(&format!("vibex-{vendor}-{model_id}"));
    let mut custom = serde_json::Map::new();
    custom.insert("id".to_string(), serde_json::json!(custom_id));
    custom.insert("model".to_string(), serde_json::json!(model_id));
    json_string_if_present(
        &mut custom,
        "baseUrl",
        endpoint.map(|endpoint| endpoint.url.as_str()),
    );
    custom.insert(
        "provider".to_string(),
        serde_json::json!(factory_droid_provider_kind(model)),
    );
    custom.insert(
        "apiKey".to_string(),
        serde_json::json!(format!("${{{secret_env_key}}}")),
    );
    // Droid's custom-model record owns `extraHeaders`. Values are literal.
    let headers = literal_headers(headers);
    if !headers.is_empty() {
        custom.insert(
            "extraHeaders".to_string(),
            serde_json::Value::Object(
                headers
                    .into_iter()
                    .map(|(name, value)| (name, serde_json::json!(value)))
                    .collect(),
            ),
        );
    }
    serde_json::Value::Object(custom)
}

fn goose_overlay(
    provider: &ModelProviderProfile,
    binding: &AgentModelProviderBinding,
    endpoint: Option<&ModelProviderEndpoint>,
    model: Option<&AgentConfiguredModelBinding>,
    secret_env_key: &str,
) -> VibexResult<String> {
    let provider_id = goose_provider_id(provider);
    let model_id = projection_model_id(model).unwrap_or("vibex-model");
    let mut root = serde_json::Map::new();
    root.insert("name".to_string(), serde_json::json!(provider_id));
    root.insert("engine".to_string(), serde_json::json!("openai"));
    root.insert(
        "display_name".to_string(),
        serde_json::json!(provider.display_name),
    );
    root.insert("api_key_env".to_string(), serde_json::json!(secret_env_key));
    json_string_if_present(
        &mut root,
        "base_url",
        endpoint.map(|endpoint| endpoint.url.as_str()),
    );
    let group = overlay_model_group(binding, model, |_| "openai-chat-completions");
    let mut models = Vec::with_capacity(group.len().max(1));
    if group.is_empty() {
        models.push(goose_model_entry(model_id));
    } else {
        for model_binding in group {
            let model_id = projection_model_id(Some(model_binding)).unwrap_or("vibex-model");
            models.push(goose_model_entry(model_id));
        }
    }
    root.insert("models".to_string(), serde_json::Value::Array(models));
    root.insert("supports_streaming".to_string(), serde_json::json!(true));
    root.insert("requires_auth".to_string(), serde_json::json!(true));
    serialized_json(serde_json::Value::Object(root))
}

fn goose_model_entry(model_id: &str) -> serde_json::Value {
    serde_json::json!({
        "name": model_id,
        "context_limit": 128000,
    })
}

fn grok_model_config(
    provider: &ModelProviderProfile,
    model_id: &str,
    model: Option<&AgentConfiguredModelBinding>,
    endpoint: Option<&ModelProviderEndpoint>,
    secret_env_key: &str,
) -> serde_json::Value {
    let mut config = serde_json::Map::new();
    config.insert("model".to_string(), serde_json::json!(model_id));
    json_string_if_present(
        &mut config,
        "base_url",
        endpoint.map(|endpoint| endpoint.url.as_str()),
    );
    config.insert("name".to_string(), serde_json::json!(provider.display_name));
    config.insert("env_key".to_string(), serde_json::json!(secret_env_key));
    // `api_backend` is grok's per-model protocol selector and defaults to
    // `chat_completions`. Pinning it to `responses` made every
    // chat-completions-only gateway answer on a route it never serves.
    config.insert(
        "api_backend".to_string(),
        serde_json::json!(grok_api_backend(model)),
    );
    serde_json::Value::Object(config)
}

/// Maps Vibex wire protocols onto grok's `api_backend` values. grok's own
/// default is `chat_completions`, so an undeclared protocol resolves there
/// instead of the previous hardcoded `responses`.
fn grok_api_backend(model: Option<&AgentConfiguredModelBinding>) -> &'static str {
    match projection_wire_protocol(model) {
        vibex_core::WIRE_PROTOCOL_OPENAI_RESPONSES => "responses",
        vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES => "messages",
        _ => "chat_completions",
    }
}

fn grok_overlay(
    provider: &ModelProviderProfile,
    binding: &AgentModelProviderBinding,
    endpoint: Option<&ModelProviderEndpoint>,
    model: Option<&AgentConfiguredModelBinding>,
    secret_env_key: &str,
) -> VibexResult<String> {
    let model_id = projection_model_id(model).unwrap_or("vibex-model");
    // Group by the protocol each Model actually declares: `api_backend` is
    // per-model, so a group keyed on a fixed protocol would emit the wrong
    // backend for every sibling Model.
    let group = overlay_model_group(binding, model, |_| "");
    let mut model_table = serde_json::Map::new();
    if group.is_empty() {
        model_table.insert(
            model_id.to_string(),
            grok_model_config(provider, model_id, model, endpoint, secret_env_key),
        );
    } else {
        for model_binding in group {
            let model_id = projection_model_id(Some(model_binding)).unwrap_or("vibex-model");
            model_table.insert(
                model_id.to_string(),
                grok_model_config(
                    provider,
                    model_id,
                    Some(model_binding),
                    endpoint,
                    secret_env_key,
                ),
            );
        }
    }
    let mut models = serde_json::Map::new();
    models.insert("default".to_string(), serde_json::json!(model_id));
    // grok's `[models]` table is the per-model default, so one map covers
    // every Model this Provider projects. A dynamic value rides an env
    // indirection grok resolves when it builds the client.
    let literals = literal_headers(&provider.headers);
    if !literals.is_empty() {
        models.insert(
            "extra_headers".to_string(),
            serde_json::Value::Object(
                literals
                    .into_iter()
                    .map(|(name, value)| (name, serde_json::json!(value)))
                    .collect(),
            ),
        );
    }
    let dynamic = dynamic_headers(&provider.headers);
    if !dynamic.is_empty() {
        models.insert(
            "env_http_headers".to_string(),
            serde_json::Value::Object(
                dynamic
                    .into_iter()
                    .map(|(name, variable)| (name, serde_json::json!(variable.env_key())))
                    .collect(),
            ),
        );
    }
    serialized_toml(serde_json::json!({
        "model": serde_json::Value::Object(model_table),
        "models": serde_json::Value::Object(models),
        // Vibex owns the install, so the Agent must not swap its own binary out
        // from under a live ACP session. xAI documents `[cli] auto_update`
        // ("check for CLI updates on launch", on when unset) in the same
        // user-level `config.toml` this overlay already writes `[model.<id>]`
        // into, and that the project-level file would ignore. The other
        // managed Agents in this catalog switch self-update off the same way.
        "cli": {"auto_update": false},
    }))
}

fn goose_provider_id(provider: &ModelProviderProfile) -> String {
    sanitize_provider_id(
        provider
            .vendor_hint
            .as_deref()
            .unwrap_or_else(|| provider.id.as_str()),
    )
}

fn hermes_overlay(
    provider: &ModelProviderProfile,
    binding: &AgentModelProviderBinding,
    endpoint: Option<&ModelProviderEndpoint>,
    model: Option<&AgentConfiguredModelBinding>,
    secret_env_key: &str,
) -> VibexResult<String> {
    let model_id = projection_model_id(model).unwrap_or("vibex-model");
    let provider_id = sanitize_provider_id(
        provider
            .vendor_hint
            .as_deref()
            .unwrap_or_else(|| provider.id.as_str()),
    );
    let mut provider_config = serde_json::Map::new();
    json_string_if_present(
        &mut provider_config,
        "base_url",
        endpoint.map(|endpoint| endpoint.url.as_str()),
    );
    json_string_if_present(&mut provider_config, "name", Some(provider_id.as_str()));
    let secret_placeholder = overlay_secret_placeholder(secret_env_key);
    json_string_if_present(&mut provider_config, "api_key", Some(&secret_placeholder));
    json_string_if_present(
        &mut provider_config,
        "api_mode",
        Some(hermes_api_mode(model)),
    );
    let group = overlay_model_group(binding, model, |model| hermes_api_mode(Some(model)));
    let mut models = serde_json::Map::new();
    if group.is_empty() {
        models.insert(
            model_id.to_string(),
            serde_json::json!({"context_length": 128000}),
        );
    } else {
        for model_binding in group {
            let model_id = projection_model_id(Some(model_binding)).unwrap_or("vibex-model");
            models.insert(
                model_id.to_string(),
                serde_json::json!({"context_length": 128000}),
            );
        }
    }
    provider_config.insert("models".to_string(), serde_json::Value::Object(models));
    serialized_yaml(serde_json::json!({
        "custom_providers": [provider_config],
        "model": {"provider": provider_id, "default": model_id},
    }))
}

fn jcode_isolated_socket_path(overlay_root: &Path) -> String {
    #[cfg(unix)]
    {
        let digest =
            hex_digest(Sha256::digest(overlay_root.to_string_lossy().as_bytes()).as_slice());
        let file_name = format!("{}.sock", &digest[..16]);
        let candidates = [
            std::env::var_os("XDG_RUNTIME_DIR")
                .map(PathBuf::from)
                .map(|dir| dir.join("vx-jc")),
            Some(std::env::temp_dir().join("vx-jc")),
            Some(PathBuf::from("/tmp/vx-jc")),
        ];
        for dir in candidates.into_iter().flatten() {
            let candidate = dir.join(&file_name);
            // Unix domain sockets have a 104-byte SUN_LEN ceiling on macOS
            // (108 on Linux), so keep the path short and deterministic.
            if candidate.to_string_lossy().len() <= 92 {
                return candidate.to_string_lossy().into_owned();
            }
        }
        format!("/tmp/vx-jc/{file_name}")
    }
    #[cfg(not(unix))]
    {
        overlay_root
            .join("jcode.sock")
            .to_string_lossy()
            .into_owned()
    }
}

fn jcode_provider_type(model: Option<&AgentConfiguredModelBinding>) -> &'static str {
    match projection_wire_protocol(model) {
        vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES => "anthropic-compatible",
        _ => "openai-compatible",
    }
}

fn json_value_to_toml_value(value: &serde_json::Value) -> Option<toml::Value> {
    match value {
        serde_json::Value::Null => None,
        serde_json::Value::Bool(value) => Some(toml::Value::Boolean(*value)),
        serde_json::Value::Number(value) => value
            .as_i64()
            .map(toml::Value::Integer)
            .or_else(|| value.as_f64().map(toml::Value::Float)),
        serde_json::Value::String(value) => Some(toml::Value::String(value.clone())),
        serde_json::Value::Array(items) => items
            .iter()
            .map(json_value_to_toml_value)
            .collect::<Option<Vec<_>>>()
            .map(toml::Value::Array),
        serde_json::Value::Object(entries) => {
            let mut table = toml::map::Map::new();
            for (key, item) in entries {
                if let Some(converted) = json_value_to_toml_value(item) {
                    table.insert(key.clone(), converted);
                }
            }
            Some(toml::Value::Table(table))
        }
    }
}

fn jcode_model_entry(
    provider: &ModelProviderProfile,
    model_binding: Option<&AgentConfiguredModelBinding>,
    model_id: &str,
) -> toml::Value {
    let configured_model = model_binding.and_then(|binding| {
        provider.configured_models.iter().find(|configured| {
            configured.id == binding.provider_model_id || configured.id == binding.agent_model_id
        })
    });
    let capabilities = configured_model.map(|entry| &entry.capabilities);
    let mut table = toml::map::Map::new();
    table.insert("id".to_string(), toml::Value::String(model_id.to_string()));
    if let Some(context_tokens) = capabilities.and_then(|cap| cap.context_tokens) {
        table.insert(
            "context_window".to_string(),
            toml::Value::Integer(i64::from(context_tokens)),
        );
    }
    if let Some(reasoning) = capabilities.and_then(|cap| cap.reasoning) {
        table.insert("reasoning".to_string(), toml::Value::Boolean(reasoning));
    }
    if let Some(image_input) = capabilities.and_then(|cap| cap.image_input) {
        let mut modalities = vec![toml::Value::String("text".to_string())];
        if image_input {
            modalities.push(toml::Value::String("image".to_string()));
        }
        table.insert("input".to_string(), toml::Value::Array(modalities));
    }
    toml::Value::Table(table)
}

fn jcode_overlay(
    provider: &ModelProviderProfile,
    binding: &AgentModelProviderBinding,
    endpoint: Option<&ModelProviderEndpoint>,
    model: Option<&AgentConfiguredModelBinding>,
    secret_env_key: &str,
) -> VibexResult<String> {
    let model_id = projection_model_id(model).unwrap_or("vibex-model");
    let provider_type = jcode_provider_type(model);
    let is_anthropic = provider_type == "anthropic-compatible";

    let mut provider_table = toml::map::Map::new();
    provider_table.insert(
        "type".to_string(),
        toml::Value::String(provider_type.to_string()),
    );
    if let Some(raw_url) = endpoint
        .map(|endpoint| endpoint.url.trim())
        .filter(|url| !url.is_empty())
    {
        let base_url = if is_anthropic {
            opencode_base_url_for_model(raw_url, vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES)
        } else {
            raw_url.trim_end_matches('/').to_string()
        };
        provider_table.insert("base_url".to_string(), toml::Value::String(base_url));
    }
    provider_table.insert(
        "api_key_env".to_string(),
        toml::Value::String(secret_env_key.to_string()),
    );
    if is_anthropic {
        provider_table.insert(
            "auth".to_string(),
            toml::Value::String("header".to_string()),
        );
        provider_table.insert(
            "auth_header".to_string(),
            toml::Value::String("x-api-key".to_string()),
        );
        let literal = literal_headers(&provider.headers);
        if !literal.is_empty() {
            let mut headers_table = toml::map::Map::new();
            for (name, value) in literal {
                headers_table.insert(name, toml::Value::String(value));
            }
            provider_table.insert("headers".to_string(), toml::Value::Table(headers_table));
        }
    } else {
        provider_table.insert(
            "auth".to_string(),
            toml::Value::String("bearer".to_string()),
        );
    }
    provider_table.insert(
        "default_model".to_string(),
        toml::Value::String(model_id.to_string()),
    );
    provider_table.insert("model_catalog".to_string(), toml::Value::Boolean(false));

    let extra_body = vibex_core::ModelProviderExtraBody::for_request(&provider.metadata);
    if !extra_body.is_empty() {
        let mut extra_table = toml::map::Map::new();
        for (key, value) in extra_body.fields() {
            if let Some(converted) = json_value_to_toml_value(value) {
                extra_table.insert(key.to_string(), converted);
            }
        }
        if !extra_table.is_empty() {
            provider_table.insert("extra_body".to_string(), toml::Value::Table(extra_table));
        }
    }

    let group = overlay_model_group(binding, model, |item| jcode_provider_type(Some(item)));
    let models = if group.is_empty() {
        vec![jcode_model_entry(provider, model, model_id)]
    } else {
        group
            .into_iter()
            .map(|item| {
                let id = projection_model_id(Some(item)).unwrap_or("vibex-model");
                jcode_model_entry(provider, Some(item), id)
            })
            .collect()
    };
    provider_table.insert("models".to_string(), toml::Value::Array(models));

    let mut providers_table = toml::map::Map::new();
    providers_table.insert("vibex".to_string(), toml::Value::Table(provider_table));

    let mut default_provider_table = toml::map::Map::new();
    default_provider_table.insert(
        "default_provider".to_string(),
        toml::Value::String("vibex".to_string()),
    );
    default_provider_table.insert(
        "default_model".to_string(),
        toml::Value::String(model_id.to_string()),
    );

    let mut root = toml::map::Map::new();
    root.insert(
        "provider".to_string(),
        toml::Value::Table(default_provider_table),
    );
    root.insert("providers".to_string(), toml::Value::Table(providers_table));
    toml::to_string_pretty(&toml::Value::Table(root)).map_err(|error| {
        VibexError::validation(
            "agent_projection_overlay_serialize_failed",
            "Jcode TOML overlay could not be serialized",
        )
        .with_diagnostic("error", error.to_string())
    })
}

/// Kilo's inline provider options, with dynamic values spelled as the
/// environment reference its config loader substitutes.
fn kilo_headers(
    headers: &[ModelProviderHeaderReference],
) -> serde_json::Map<String, serde_json::Value> {
    let mut values = serde_json::Map::new();
    for (name, value) in literal_headers(headers) {
        values.insert(name, serde_json::json!(value));
    }
    for (name, variable) in dynamic_headers(headers) {
        values.insert(
            name,
            serde_json::json!(format!("{{env:{}}}", variable.env_key())),
        );
    }
    values
}

fn kilo_overlay(
    provider: &ModelProviderProfile,
    binding: &AgentModelProviderBinding,
    endpoint: Option<&ModelProviderEndpoint>,
    model: Option<&AgentConfiguredModelBinding>,
    secret_env_key: &str,
) -> VibexResult<String> {
    let model_id = projection_model_id(model).unwrap_or("vibex-model");
    let provider_id = sanitize_provider_id(
        provider
            .vendor_hint
            .as_deref()
            .unwrap_or_else(|| provider.id.as_str()),
    );
    let mut options = serde_json::Map::new();
    json_string_if_present(
        &mut options,
        "baseURL",
        endpoint.map(|endpoint| endpoint.url.as_str()),
    );
    options.insert(
        "apiKey".to_string(),
        serde_json::json!(format!("{{env:{secret_env_key}}}")),
    );
    // Kilo keeps OpenCode's inline-provider shape, including `{env:...}`
    // substitution in config strings, so a dynamic session value is spelled
    // the same way OpenCode spells it.
    let headers = kilo_headers(&provider.headers);
    if !headers.is_empty() {
        options.insert("headers".to_string(), serde_json::Value::Object(headers));
    }
    let mut model_provider = serde_json::Map::new();
    model_provider.insert(
        "npm".to_string(),
        serde_json::json!("@ai-sdk/openai-compatible"),
    );
    json_string_if_present(
        &mut model_provider,
        "api",
        endpoint.map(|endpoint| endpoint.url.as_str()),
    );
    let model_provider = serde_json::Value::Object(model_provider);
    let group = overlay_model_group(binding, model, |_| "openai-chat-completions");
    let mut models = serde_json::Map::new();
    if group.is_empty() {
        models.insert(
            model_id.to_string(),
            serde_json::json!({
                "name": model_id,
                "provider": model_provider.clone(),
            }),
        );
    } else {
        for model_binding in group {
            let model_id = projection_model_id(Some(model_binding)).unwrap_or("vibex-model");
            models.insert(
                model_id.to_string(),
                serde_json::json!({
                    "name": model_id,
                    "provider": model_provider.clone(),
                }),
            );
        }
    }
    let mut entry = serde_json::Map::new();
    entry.insert("name".to_string(), serde_json::json!(provider.display_name));
    entry.insert("options".to_string(), serde_json::Value::Object(options));
    entry.insert("models".to_string(), serde_json::Value::Object(models));
    serialized_json(serde_json::json!({
        "provider": {provider_id.clone(): entry},
        "model": format!("{provider_id}/{model_id}"),
    }))
}

fn kimi_auth_compatibility_overlay(secret_env_key: &str) -> ManagedProjectionOverlay {
    ManagedProjectionOverlay {
        relative_path: "credentials/kimi-code.json".to_string(),
        format: "json".to_string(),
        content: serde_json::json!({
            "access_token": overlay_secret_placeholder(secret_env_key),
            "refresh_token": "",
            "expires_at": 0,
            "expires_in": 0,
        })
        .to_string(),
        contains_secret_reference: true,
    }
}

fn kimi_model_entry(model_id: &str) -> toml::Value {
    toml::Value::Table(toml::map::Map::from_iter([
        (
            "provider".to_string(),
            toml::Value::String("vibex".to_string()),
        ),
        (
            "model".to_string(),
            toml::Value::String(model_id.to_string()),
        ),
        (
            "max_context_size".to_string(),
            toml::Value::Integer(262_144),
        ),
        (
            "capabilities".to_string(),
            toml::Value::Array(vec![
                toml::Value::String("thinking".to_string()),
                toml::Value::String("image_in".to_string()),
            ]),
        ),
    ]))
}

fn kimi_overlay(
    provider: &ModelProviderProfile,
    binding: &AgentModelProviderBinding,
    endpoint: Option<&ModelProviderEndpoint>,
    model: Option<&AgentConfiguredModelBinding>,
    secret_env_key: &str,
) -> VibexResult<String> {
    let model_id = projection_model_id(model).unwrap_or("vibex-model");
    let provider_type = model.map(kimi_provider_type).unwrap_or("openai");
    let endpoint = endpoint
        .map(|endpoint| endpoint.url.as_str())
        .unwrap_or_default();
    let secret_placeholder = overlay_secret_placeholder(secret_env_key);
    let mut root = toml::map::Map::new();
    root.insert(
        "default_model".to_string(),
        toml::Value::String(model_id.to_string()),
    );
    root.insert("default_thinking".to_string(), toml::Value::Boolean(false));
    let mut provider_table = toml::map::Map::new();
    provider_table.insert(
        "type".to_string(),
        toml::Value::String(provider_type.to_string()),
    );
    provider_table.insert(
        "base_url".to_string(),
        toml::Value::String(endpoint.to_string()),
    );
    provider_table.insert(
        "api_key".to_string(),
        toml::Value::String(secret_placeholder),
    );
    // Kimi's provider table owns `custom_headers`, but its values are literal:
    // the loader has no environment interpolation for them. A dynamic row is
    // therefore reported by the plan instead of being written as its own
    // expression text.
    let headers = literal_headers(&provider.headers);
    if !headers.is_empty() {
        provider_table.insert(
            "custom_headers".to_string(),
            toml::Value::Table(
                headers
                    .into_iter()
                    .map(|(name, value)| (name, toml::Value::String(value)))
                    .collect(),
            ),
        );
    }
    root.insert(
        "providers".to_string(),
        toml::Value::Table(toml::map::Map::from_iter([(
            "vibex".to_string(),
            toml::Value::Table(provider_table),
        )])),
    );
    let group = overlay_model_group(binding, model, kimi_provider_type);
    let mut models = toml::map::Map::new();
    if group.is_empty() {
        models.insert(model_id.to_string(), kimi_model_entry(model_id));
    } else {
        for model_binding in group {
            let model_id = projection_model_id(Some(model_binding)).unwrap_or("vibex-model");
            models.insert(model_id.to_string(), kimi_model_entry(model_id));
        }
    }
    root.insert("models".to_string(), toml::Value::Table(models));
    toml::to_string(&toml::Value::Table(root)).map_err(|error| {
        VibexError::validation(
            "agent_projection_overlay_encode_failed",
            "managed Kimi TOML overlay could not be encoded",
        )
        .with_diagnostic("format", "toml")
        .with_diagnostic("error", error.to_string())
    })
}

fn mistral_vibe_overlay(
    provider: &ModelProviderProfile,
    binding: &AgentModelProviderBinding,
    endpoint: Option<&ModelProviderEndpoint>,
    model: Option<&AgentConfiguredModelBinding>,
    secret_env_key: &str,
) -> VibexResult<String> {
    let provider_id = sanitize_provider_id(
        provider
            .vendor_hint
            .as_deref()
            .unwrap_or_else(|| provider.id.as_str()),
    );
    let model_id = projection_model_id(model).unwrap_or("vibex-model");
    let mut provider_config = serde_json::Map::new();
    provider_config.insert("name".to_string(), serde_json::json!(provider_id));
    json_string_if_present(
        &mut provider_config,
        "api_base",
        endpoint.map(|endpoint| endpoint.url.as_str()),
    );
    provider_config.insert(
        "api_key_env_var".to_string(),
        serde_json::json!(secret_env_key),
    );
    provider_config.insert(
        "api_style".to_string(),
        serde_json::json!(mistral_vibe_api_style(model)),
    );
    provider_config.insert("backend".to_string(), serde_json::json!("generic"));
    // Mistral Vibe's `ProviderConfig` owns `extra_headers` (literal values)
    // and, from 3.2.x onward, `env_http_headers` (mapping header names onto
    // environment variables resolved per session; ignored by older 2.9.x
    // Pydantic models).
    let headers = literal_headers(&provider.headers);
    if !headers.is_empty() {
        provider_config.insert(
            "extra_headers".to_string(),
            serde_json::Value::Object(
                headers
                    .into_iter()
                    .map(|(name, value)| (name, serde_json::json!(value)))
                    .collect(),
            ),
        );
    }
    let dynamic = dynamic_headers(&provider.headers);
    if !dynamic.is_empty() {
        provider_config.insert(
            "env_http_headers".to_string(),
            serde_json::Value::Object(
                dynamic
                    .into_iter()
                    .map(|(name, variable)| (name, serde_json::json!(variable.env_key())))
                    .collect(),
            ),
        );
    }
    let group = overlay_model_group(binding, model, |model| mistral_vibe_api_style(Some(model)));
    let mut models = Vec::with_capacity(group.len().max(1));
    if group.is_empty() {
        models.push(mistral_vibe_model_entry(&provider_id, model_id));
    } else {
        for model_binding in group {
            let model_id = projection_model_id(Some(model_binding)).unwrap_or("vibex-model");
            models.push(mistral_vibe_model_entry(&provider_id, model_id));
        }
    }
    serialized_toml(serde_json::json!({
        "active_model": model_id,
        "providers": [provider_config],
        "models": models,
    }))
}

fn mistral_vibe_model_entry(provider_id: &str, model_id: &str) -> serde_json::Value {
    serde_json::json!({
        "name": model_id,
        "provider": provider_id,
        "alias": model_id,
    })
}

/// Reasoning-effort levels projected for a DeepSeek Harness route Model that
/// declares no table of its own.
///
/// Each key is a level the selector offers; the value is the spelling pi-ai's
/// dispatch sends on the wire, and `None` is pi-ai's "offered, send nothing".
/// The set mirrors the levels the Harness's own `deepseek` route exposes
/// (`off`/`high`/`max`), so a Vibex route Model offers the same choices as an
/// Agent-account Model. `low` and `medium` are deliberately absent: pi-ai pins
/// an undeclared level to unsupported, and DeepSeek has no such budget.
const DEEPSEEK_HARNESS_REASONING_EFFORTS: [(&str, Option<&str>); 3] =
    [("off", None), ("high", Some("high")), ("max", Some("max"))];

/// The reasoning levels one route Model's Harness entry carries.
///
/// A Model's own declaration wins: the installed pi-ai catalog cannot describe
/// a Vibex route (`acp` is not a pi-ai provider), so only what the Provider
/// profile declares is authoritative for these ids. An undeclared Model keeps
/// the Harness's DeepSeek vocabulary, and an explicit `reasoning: false` is the
/// one answer that removes the control entirely.
fn deepseek_harness_reasoning_efforts(
    capabilities: Option<&ProviderModelCapabilities>,
    model_id: &str,
) -> VibexResult<serde_json::Value> {
    let declared = capabilities.and_then(|capabilities| capabilities.reasoning_efforts.as_ref());
    let Some(declared) = declared else {
        let mut fallback = serde_json::Map::new();
        for (level, wire) in DEEPSEEK_HARNESS_REASONING_EFFORTS {
            fallback.insert(
                level.to_string(),
                wire.map_or(serde_json::Value::Null, |wire| serde_json::json!(wire)),
            );
        }
        return Ok(serde_json::Value::Object(fallback));
    };
    // The Harness refuses the whole settings file when a table offers nothing
    // to think with, so the diagnostic names the Model here instead of leaving
    // a route that cannot resolve.
    declared.validate().map_err(|reason| {
        VibexError::validation(
            "deepseek_harness_reasoning_efforts_invalid",
            "the Model's declared thinking depth cannot be projected to DeepSeek Harness",
        )
        .with_diagnostic("model", model_id)
        .with_diagnostic("reason", reason)
    })?;
    let mut efforts = serde_json::Map::new();
    for (level, wire) in declared.declared_levels() {
        efforts.insert(
            level.as_str().to_string(),
            wire.map_or(serde_json::Value::Null, |wire| serde_json::json!(wire)),
        );
    }
    Ok(serde_json::Value::Object(efforts))
}

/// Harness wire protocols whose pi-ai compatibility report reads
/// `supportsDeveloperRole`.
///
/// Anthropic Messages carries no such switch, and the Harness refuses a
/// route-level switch no Model on the route can apply rather than leaving it
/// looking applied, so the pin must not be written for it.
const DEEPSEEK_HARNESS_DEVELOPER_ROLE_PROTOCOLS: [&str; 2] =
    ["openai-completions", "openai-responses"];

fn deepseek_harness_model_entry(
    provider: &ModelProviderProfile,
    model: Option<&AgentConfiguredModelBinding>,
    model_id: &str,
) -> VibexResult<serde_json::Value> {
    let configured_model = model.and_then(|model| {
        provider.configured_models.iter().find(|configured| {
            configured.id == model.provider_model_id || configured.id == model.agent_model_id
        })
    });
    let capabilities = configured_model.map(|model| &model.capabilities);
    let context_window = capabilities
        .and_then(|capabilities| capabilities.context_tokens)
        .unwrap_or(262_144);
    let max_tokens = capabilities
        .and_then(|capabilities| capabilities.output_tokens)
        .unwrap_or(32_768);
    let mut model_entry = serde_json::Map::new();
    model_entry.insert("id".to_string(), serde_json::json!(model_id));
    if let Some(display_name) = configured_model.and_then(|model| model.display_name.as_deref()) {
        model_entry.insert("name".to_string(), serde_json::json!(display_name));
    }
    model_entry.insert(
        "contextWindow".to_string(),
        serde_json::json!(context_window),
    );
    model_entry.insert("maxTokens".to_string(), serde_json::json!(max_tokens));
    // Only a declared modality is written. Emitting an explicit `["text"]` for
    // an undeclared Model overrode the Harness's own answer: its pi-ai catalog
    // knows which Models accept images, and a Model it describes as
    // image-capable had every prompt image replaced with a text placeholder
    // before the request left the process.
    if let Some(image_input) = capabilities.and_then(|capabilities| capabilities.image_input) {
        let mut input = vec!["text"];
        if image_input {
            input.push("image");
        }
        model_entry.insert("input".to_string(), serde_json::json!(input));
    }
    // The Harness only advertises its `effort` ACP control when the Model's
    // `reasoning` metadata carries at least two levels, and it resolves that
    // metadata from the installed pi-ai catalog entry of the same id under the
    // same route. A Vibex route id is never a pi-ai provider, so a route Model
    // has no installed entry to inherit from: an omitted `reasoningEfforts`
    // means "does not reason" and the run options lose the thinking-depth
    // selector entirely. A Model that declares its own levels gets exactly
    // those; a Model that declares none gets the Harness's DeepSeek
    // vocabulary, so the control exists and each selected level reaches the
    // request. Only an explicit `reasoning: false` opts a Model out.
    let reasoning_efforts = match capabilities.and_then(|capabilities| capabilities.reasoning) {
        Some(false) => serde_json::json!(false),
        _ => deepseek_harness_reasoning_efforts(capabilities, model_id)?,
    };
    model_entry.insert("reasoningEfforts".to_string(), reasoning_efforts);
    Ok(serde_json::Value::Object(model_entry))
}

/// The `llm-pi-ai` route entry the Harness projections register.
///
/// Returns the projected route id beside the entry, because `settings.yaml`
/// needs the id for both its providers map and its `agent-default-model` pin.
fn deepseek_harness_route(
    provider: &ModelProviderProfile,
    binding: &AgentModelProviderBinding,
    endpoint: Option<&ModelProviderEndpoint>,
    model: Option<&AgentConfiguredModelBinding>,
    secret_env_key: &str,
    dynamic_headers: DeepseekHarnessDynamicHeaders,
) -> VibexResult<(String, serde_json::Value)> {
    let model_id = projection_model_id(model).unwrap_or("vibex-model");
    let provider_id = deepseek_harness_route_id(provider);
    let api = deepseek_harness_api(model);
    let group = overlay_model_group(binding, model, |model| deepseek_harness_api(Some(model)));
    let model_entries: Vec<serde_json::Value> = if group.is_empty() {
        vec![deepseek_harness_model_entry(provider, model, model_id)?]
    } else {
        group
            .iter()
            .map(|model_binding| {
                let model_id = projection_model_id(Some(model_binding)).unwrap_or("vibex-model");
                deepseek_harness_model_entry(provider, Some(model_binding), model_id)
            })
            .collect::<VibexResult<Vec<_>>>()?
    };

    let mut route = serde_json::Map::new();
    route.insert(
        "displayName".to_string(),
        serde_json::json!(provider.display_name),
    );
    route.insert("apiKeyEnv".to_string(), serde_json::json!(secret_env_key));
    route.insert("api".to_string(), serde_json::json!(api));
    // Vibex-owned routes are unknown to the Harness's pi-ai catalog, so this
    // route default is what every Model without its own declaration resolves
    // to. Admitting images keeps attachments usable; a Model that declares
    // `image_input: false` still writes its own text-only `input`, and a
    // genuinely text-only endpoint rejects the image loudly instead of the
    // Harness quietly swapping it for a placeholder.
    route.insert(
        "defaultInput".to_string(),
        serde_json::json!(["text", "image"]),
    );
    // `reasoningEfforts` makes pi-ai treat the Model as reasoning, and pi-ai
    // sends a reasoning Model's system prompt in the `developer` role unless
    // the endpoint's compatibility report says the endpoint takes it. It
    // resolves that report by detecting the provider id and the endpoint,
    // neither of which recognizes a Vibex route, so the OpenAI default `true`
    // stays in force — and a gateway that only speaks OpenAI's older
    // vocabulary rejects the whole request (`400`, unknown variant
    // `developer`), failing every turn while the same Model on an Agent
    // account keeps working. `system` is the role every OpenAI-compatible
    // endpoint accepts, so the route pins it for every Model it serves. The
    // switch is written only where pi-ai reads it: the Harness refuses a route
    // switch no Model on the route can apply.
    if DEEPSEEK_HARNESS_DEVELOPER_ROLE_PROTOCOLS.contains(&api) {
        route.insert(
            "compat".to_string(),
            serde_json::json!({"supportsDeveloperRole": false}),
        );
    }
    let headers = deepseek_harness_headers(provider, dynamic_headers);
    if !headers.is_empty() {
        route.insert("headers".to_string(), serde_json::Value::Object(headers));
    }
    json_string_if_present(
        &mut route,
        "baseURL",
        endpoint.map(|endpoint| endpoint.url.as_str()),
    );
    route.insert(
        "models".to_string(),
        serde_json::Value::Array(model_entries),
    );

    Ok((provider_id, serde_json::Value::Object(route)))
}

/// How a Harness route spells a header whose value is a session variable.
///
/// The two overlay files do not support the same spelling. `settings.yaml` is
/// read as plain YAML by the bundled runtime's own settings loader, which has
/// no notion of an evaluated expression; `cordis.patch.yml` is composed by the
/// Cordis loader, which evaluates `!!js` on every launch. A session variable
/// therefore travels only through the home patch — the 0.1.5 settings loader
/// would otherwise send the expression itself as the header value — while a
/// literal header is written to both files unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeepseekHarnessDynamicHeaders {
    /// Drop dynamic header rows, leaving only literal ones.
    Omit,
    /// Spell a dynamic value as a placeholder that the YAML encoder leaves as
    /// a plain scalar and the writer expands into `!!js process.env.<KEY>`.
    ///
    /// `serde_yaml` cannot emit a secondary (`!!`) tag, so the expression is
    /// assembled as text after encoding. The prefix is reserved for this
    /// projection: an overlay that carries it in any other shape is refused
    /// rather than expanded into an expression the user never asked for.
    CordisExpression,
}

const DEEPSEEK_HARNESS_DYNAMIC_HEADER_PREFIX: &str = "VIBEX_DYNAMIC_HEADER_ENV_";

fn deepseek_harness_headers(
    provider: &ModelProviderProfile,
    dynamic_headers: DeepseekHarnessDynamicHeaders,
) -> serde_json::Map<String, serde_json::Value> {
    let mut headers = serde_json::Map::new();
    for header in &provider.headers {
        match &header.value {
            ModelProviderHeaderValue::NonSecretLiteral(value) => {
                headers.insert(header.name.clone(), serde_json::json!(value));
            }
            ModelProviderHeaderValue::DynamicVariable(variable) => {
                if dynamic_headers == DeepseekHarnessDynamicHeaders::CordisExpression {
                    headers.insert(
                        header.name.clone(),
                        serde_json::json!(format!(
                            "{DEEPSEEK_HARNESS_DYNAMIC_HEADER_PREFIX}{}",
                            variable.env_key()
                        )),
                    );
                }
            }
            // A Secret reference names the Profile credential, which the route
            // already carries as `apiKeyEnv`; repeating it as a header would
            // leak the credential into a second surface.
            ModelProviderHeaderValue::SecretReference(_) => {}
        }
    }
    headers
}

/// Expands the reserved dynamic-header placeholders into Core expression tags.
///
/// The encoded overlay is a plain scalar per placeholder because the whole
/// document is ordinary YAML; only the reserved prefix turns one into an
/// expression, and only when an environment key follows it.
fn deepseek_harness_expand_dynamic_headers(overlay: String) -> VibexResult<String> {
    let prefix = DEEPSEEK_HARNESS_DYNAMIC_HEADER_PREFIX;
    if !overlay.contains(prefix) {
        return Ok(overlay);
    }
    let mut rendered = String::with_capacity(overlay.len());
    let mut rest = overlay.as_str();
    while let Some(index) = rest.find(prefix) {
        rendered.push_str(&rest[..index]);
        let after = &rest[index + prefix.len()..];
        let key_len = after
            .bytes()
            .take_while(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || *byte == b'_')
            .count();
        if key_len == 0 {
            return Err(VibexError::validation(
                "agent_projection_overlay_encode_failed",
                "typed Agent YAML overlay left a dynamic header placeholder unresolved",
            )
            .with_diagnostic("format", "yaml"));
        }
        rendered.push_str("!!js process.env.");
        rendered.push_str(&after[..key_len]);
        rest = &after[key_len..];
    }
    rendered.push_str(rest);
    Ok(rendered)
}

/// The Harness `settings.yaml` overlay.
///
/// The ACP bridge reads this file for its standalone `agent-default-model`
/// pin, and 0.1.5 of the bundled runtime additionally derives its llm routes
/// from the `llm-pi-ai` section here. 0.1.7 dropped that second use, so the
/// route is also mirrored into the `cordis.patch.yml` home patch the bridge
/// always composes; see [`deepseek_harness_cordis_patch`].
fn deepseek_harness_overlay(
    provider: &ModelProviderProfile,
    binding: &AgentModelProviderBinding,
    endpoint: Option<&ModelProviderEndpoint>,
    model: Option<&AgentConfiguredModelBinding>,
    secret_env_key: &str,
) -> VibexResult<String> {
    let model_id = projection_model_id(model).unwrap_or("vibex-model");
    let (provider_id, route) = deepseek_harness_route(
        provider,
        binding,
        endpoint,
        model,
        secret_env_key,
        DeepseekHarnessDynamicHeaders::Omit,
    )?;
    serialized_yaml(serde_json::json!({
        "llm-pi-ai": {
            "providers": {provider_id.clone(): route},
        },
        "agent-default-model": {
            "provider": provider_id,
            "model": model_id,
        },
    }))
}

/// The Harness `$DSH_HOME/cordis.patch.yml` home patch that registers the route.
///
/// The ACP bridge composes this patch into its cordis entry list on every
/// launch, and that held across the 0.1.5 -> 0.1.7 runtime move. 0.1.5 also
/// read the `llm-pi-ai` section of `settings.yaml` through its bundled
/// `dsh-settings-file` plugin, but 0.1.7 removed that package and now derives
/// routes from the composed entries alone: a route that lives only in
/// `settings.yaml` is never registered, the bridge's model discovery skips it,
/// and the `effort` ACP control disappears because the route cannot be
/// resolved. Writing both files keeps 0.1.5 and 0.1.7 projecting the same route.
fn deepseek_harness_cordis_patch(
    provider: &ModelProviderProfile,
    binding: &AgentModelProviderBinding,
    endpoint: Option<&ModelProviderEndpoint>,
    model: Option<&AgentConfiguredModelBinding>,
    secret_env_key: &str,
) -> VibexResult<String> {
    let (provider_id, route) = deepseek_harness_route(
        provider,
        binding,
        endpoint,
        model,
        secret_env_key,
        DeepseekHarnessDynamicHeaders::CordisExpression,
    )?;
    let document = serde_yaml::to_string(&serde_json::json!([
        {
            "id": "llm-pi-ai",
            "config": {
                "providers": {provider_id: route},
            },
        }
    ]))
    .map_err(|error| {
        VibexError::validation(
            "agent_projection_overlay_encode_failed",
            "typed Agent YAML overlay could not be encoded",
        )
        .with_diagnostic("format", "yaml")
        .with_diagnostic("error", error.to_string())
    })?;
    deepseek_harness_expand_dynamic_headers(document)
}

fn deepseek_harness_api(model: Option<&AgentConfiguredModelBinding>) -> &'static str {
    match projection_wire_protocol(model) {
        vibex_core::WIRE_PROTOCOL_OPENAI_RESPONSES => "openai-responses",
        vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES => "anthropic-messages",
        // Only the runtime bundled with adapter 0.4.36+ accepts this spelling.
        // The capability resolver keeps the interface out of an older install's
        // descriptor, and the projection engine refuses the binding before the
        // route is written, so this arm is never reached for one.
        vibex_core::WIRE_PROTOCOL_MISTRAL_CONVERSATIONS => "mistral-conversations",
        _ => "openai-completions",
    }
}

fn pi_model_registry_entry(
    provider: &ModelProviderProfile,
    model: Option<&AgentConfiguredModelBinding>,
    model_id: &str,
) -> serde_json::Value {
    serde_json::json!({
        "id": model_id,
        "name": model_id,
        "reasoning": pi_model_reasoning(provider, model),
        "input": ["text"],
        "contextWindow": 128000,
        "maxTokens": 16384,
        "cost": {
            "input": 0,
            "output": 0,
            "cacheRead": 0,
            "cacheWrite": 0,
        },
    })
}

/// pi resolves a header value like an API key: `$NAME` reads the environment
/// and `!command` executes. A dynamic session value therefore needs no
/// domain-specific spelling beyond the environment reference.
fn pi_headers(
    headers: &[ModelProviderHeaderReference],
) -> serde_json::Map<String, serde_json::Value> {
    let mut values = serde_json::Map::new();
    for (name, value) in literal_headers(headers) {
        values.insert(name, serde_json::json!(value));
    }
    for (name, variable) in dynamic_headers(headers) {
        values.insert(name, serde_json::json!(format!("${}", variable.env_key())));
    }
    values
}

fn pi_overlay(
    provider: &ModelProviderProfile,
    binding: &AgentModelProviderBinding,
    endpoint: Option<&ModelProviderEndpoint>,
    model: Option<&AgentConfiguredModelBinding>,
    secret_env_key: &str,
) -> VibexResult<String> {
    let provider_id = sanitize_provider_id(
        provider
            .vendor_hint
            .as_deref()
            .unwrap_or_else(|| provider.id.as_str()),
    );
    let model_id = pi_registry_model_id(&provider_id, model);
    let mut entry = serde_json::Map::new();
    json_string_if_present(
        &mut entry,
        "baseUrl",
        endpoint.map(|endpoint| endpoint.url.as_str()),
    );
    entry.insert(
        "apiKey".to_string(),
        serde_json::json!(format!("${secret_env_key}")),
    );
    entry.insert("api".to_string(), serde_json::json!(pi_api_kind(model)));
    let headers = pi_headers(&provider.headers);
    if !headers.is_empty() {
        entry.insert("headers".to_string(), serde_json::Value::Object(headers));
    }

    let group = overlay_model_group(binding, model, |model| pi_api_kind(Some(model)));
    let models: Vec<serde_json::Value> = if group.is_empty() {
        vec![pi_model_registry_entry(provider, model, &model_id)]
    } else {
        group
            .iter()
            .map(|model_binding| {
                let model_id = pi_registry_model_id(&provider_id, Some(model_binding));
                pi_model_registry_entry(provider, Some(model_binding), &model_id)
            })
            .collect()
    };
    entry.insert("models".to_string(), serde_json::Value::Array(models));
    serialized_json(serde_json::json!({
        "providers": {provider_id: entry},
    }))
}

/// The model id pi's `models.json` registers for a Provider Profile.
///
/// pi's ACP adapter addresses a model as `<provider>/<id>`, so the registry
/// entry stays unqualified. Stripping the prefix here keeps the entry and the
/// ACP option id the projection sends in one vocabulary: a product id that
/// already spells the provider would otherwise be read back as
/// `<provider>/<provider>/<id>` while the wire form is `<provider>/<id>`.
fn pi_registry_model_id(provider_id: &str, model: Option<&AgentConfiguredModelBinding>) -> String {
    let model_id = projection_model_id(model).unwrap_or("vibex-model");
    model_id
        .strip_prefix(&format!("{provider_id}/"))
        .unwrap_or(model_id)
        .to_string()
}

fn trae_overlay(
    endpoint: Option<&ModelProviderEndpoint>,
    model: Option<&AgentConfiguredModelBinding>,
    secret_env_key: &str,
) -> VibexResult<String> {
    let model_id = projection_model_id(model).unwrap_or("vibex-model");
    let block = match model.map(|entry| entry.wire_protocol_id.as_str()) {
        Some(vibex_core::WIRE_PROTOCOL_OPENAI_RESPONSES) => "byted_gpt",
        Some(vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES) => "claude",
        Some(vibex_core::WIRE_PROTOCOL_GOOGLE_GENERATIVE_AI) => "gemini",
        _ => "open_ai",
    };
    let mut provider_block = toml::map::Map::new();
    provider_block.insert(
        "model".to_string(),
        toml::Value::String(model_id.to_string()),
    );
    if let Some(url) = endpoint.map(|endpoint| endpoint.url.trim_end_matches('/'))
        && !url.is_empty()
    {
        provider_block.insert("base_url".to_string(), toml::Value::String(url.to_string()));
    }
    provider_block.insert(
        "api_key".to_string(),
        toml::Value::String(format!("${{{secret_env_key}}}")),
    );
    let mut model_table = toml::map::Map::new();
    model_table.insert("name".to_string(), toml::Value::String("vibex".to_string()));
    model_table.insert(
        "description".to_string(),
        toml::Value::String("Vibex Model Provider".to_string()),
    );
    model_table.insert(block.to_string(), toml::Value::Table(provider_block));

    let mut root = toml::map::Map::new();
    root.insert(
        "model_provider".to_string(),
        toml::Value::String("custom".to_string()),
    );
    root.insert(
        "model".to_string(),
        toml::Value::String("vibex".to_string()),
    );
    root.insert(
        "cli_auth_credentials_store".to_string(),
        toml::Value::String("ephemeral".to_string()),
    );
    root.insert(
        "models".to_string(),
        toml::Value::Array(vec![toml::Value::Table(model_table)]),
    );
    toml::to_string_pretty(&toml::Value::Table(root)).map_err(|error| {
        VibexError::validation(
            "agent_projection_overlay_serialize_failed",
            "TRAE CLI TOML overlay could not be serialized",
        )
        .with_diagnostic("error", error.to_string())
    })
}

fn pi_model_reasoning(
    provider: &ModelProviderProfile,
    model: Option<&AgentConfiguredModelBinding>,
) -> bool {
    model
        .and_then(|model| {
            provider.configured_models.iter().find(|configured| {
                configured.id == model.provider_model_id || configured.id == model.agent_model_id
            })
        })
        .and_then(|model| model.capabilities.reasoning)
        .unwrap_or(false)
}

fn qwen_code_model_entry(
    model_id: &str,
    endpoint: Option<&ModelProviderEndpoint>,
    secret_env_key: &str,
    headers: &[ModelProviderHeaderReference],
) -> serde_json::Value {
    let mut entry = serde_json::Map::new();
    entry.insert("id".to_string(), serde_json::json!(model_id));
    entry.insert("name".to_string(), serde_json::json!(model_id));
    json_string_if_present(
        &mut entry,
        "baseUrl",
        endpoint.map(|endpoint| endpoint.url.as_str()),
    );
    entry.insert("envKey".to_string(), serde_json::json!(secret_env_key));
    // Qwen's provider entry carries headers under `generationConfig`; the
    // values are literal, with no environment interpolation.
    let headers = literal_headers(headers);
    if !headers.is_empty() {
        entry.insert(
            "generationConfig".to_string(),
            serde_json::json!({
                "customHeaders": headers
                    .into_iter()
                    .map(|(name, value)| (name, serde_json::json!(value)))
                    .collect::<serde_json::Map<_, _>>(),
            }),
        );
    }
    serde_json::Value::Object(entry)
}

fn qwen_code_overlay(
    provider: &ModelProviderProfile,
    binding: &AgentModelProviderBinding,
    endpoint: Option<&ModelProviderEndpoint>,
    model: Option<&AgentConfiguredModelBinding>,
    secret_env_key: &str,
) -> VibexResult<String> {
    let model_id = projection_model_id(model).unwrap_or("vibex-model");
    let group = overlay_model_group(binding, model, |_| "openai-chat-completions");
    let mut model_providers = Vec::with_capacity(group.len().max(1));
    if group.is_empty() {
        model_providers.push(qwen_code_model_entry(
            model_id,
            endpoint,
            secret_env_key,
            &provider.headers,
        ));
    } else {
        for model_binding in group {
            let model_id = projection_model_id(Some(model_binding)).unwrap_or("vibex-model");
            model_providers.push(qwen_code_model_entry(
                model_id,
                endpoint,
                secret_env_key,
                &provider.headers,
            ));
        }
    }
    serialized_json(serde_json::json!({
        "modelProviders": {"openai": model_providers},
        "security": {"auth": {"selectedType": "openai"}},
        "model": {"name": model_id},
    }))
}

fn stakpak_overlay(
    _provider: &ModelProviderProfile,
    endpoint: Option<&ModelProviderEndpoint>,
    model: Option<&AgentConfiguredModelBinding>,
    secret_env_key: &str,
) -> VibexResult<String> {
    let model_id = projection_model_id(model).unwrap_or("vibex-model");
    let provider_id = "openai";
    let mut provider = serde_json::Map::new();
    provider.insert("type".to_string(), serde_json::json!("openai"));
    json_string_if_present(
        &mut provider,
        "api_endpoint",
        endpoint.map(|endpoint| endpoint.url.as_str()),
    );
    let mut profile = serde_json::Map::new();
    profile.insert("provider".to_string(), serde_json::json!("local"));
    profile.insert(
        "model".to_string(),
        serde_json::json!(format!("{provider_id}/{model_id}")),
    );
    profile.insert(
        "providers".to_string(),
        serde_json::json!({provider_id: provider}),
    );
    let _ = secret_env_key;
    serialized_toml(serde_json::json!({
        "profiles": {"vibex": profile},
    }))
}

fn vtcode_overlay(
    provider: &ModelProviderProfile,
    endpoint: Option<&ModelProviderEndpoint>,
    model: Option<&AgentConfiguredModelBinding>,
    secret_env_key: &str,
) -> VibexResult<String> {
    let model_id = projection_model_id(model).unwrap_or("vibex-model");
    let provider_id = sanitize_provider_id(&format!(
        "vibex-{}",
        provider
            .vendor_hint
            .as_deref()
            .unwrap_or_else(|| provider.id.as_str())
    ));
    let mut entry = serde_json::Map::new();
    entry.insert("name".to_string(), serde_json::json!(provider_id));
    entry.insert(
        "display_name".to_string(),
        serde_json::json!(provider.display_name),
    );
    json_string_if_present(
        &mut entry,
        "base_url",
        endpoint.map(|endpoint| endpoint.url.as_str()),
    );
    entry.insert("model".to_string(), serde_json::json!(model_id));
    entry.insert("api_key_env".to_string(), serde_json::json!(secret_env_key));
    serialized_toml(serde_json::json!({
        "agent": {
            "provider": provider_id,
            "default_model": model_id,
        },
        "custom_providers": [entry],
    }))
}

fn structured_map(
    provider: &ModelProviderProfile,
    endpoint: Option<&ModelProviderEndpoint>,
    model: Option<&AgentConfiguredModelBinding>,
) -> BTreeMap<String, String> {
    let mut values = BTreeMap::from([
        ("provider_id".to_string(), provider.id.as_str().to_string()),
        ("provider_name".to_string(), provider.display_name.clone()),
    ]);
    if let Some(endpoint) = endpoint {
        values.insert("base_url".to_string(), endpoint.url.clone());
    }
    if let Some(model) = model {
        values.insert("model".to_string(), model.agent_model_id.clone());
        values.insert("wire_protocol".to_string(), model.wire_protocol_id.clone());
    }
    values
}

fn structured_json_overlay(
    provider: &ModelProviderProfile,
    endpoint: Option<&ModelProviderEndpoint>,
    model: Option<&AgentConfiguredModelBinding>,
) -> VibexResult<String> {
    serde_json::to_string(&structured_map(provider, endpoint, model)).map_err(encode_error)
}

fn structured_toml_overlay(
    provider: &ModelProviderProfile,
    endpoint: Option<&ModelProviderEndpoint>,
    model: Option<&AgentConfiguredModelBinding>,
) -> VibexResult<String> {
    toml::to_string(&structured_map(provider, endpoint, model)).map_err(|error| {
        VibexError::validation(
            "agent_projection_overlay_encode_failed",
            "managed TOML overlay could not be encoded",
        )
        .with_diagnostic("format", "toml")
        .with_diagnostic("error", error.to_string())
    })
}

fn structured_yaml_overlay(
    provider: &ModelProviderProfile,
    endpoint: Option<&ModelProviderEndpoint>,
    model: Option<&AgentConfiguredModelBinding>,
) -> VibexResult<String> {
    serde_yaml::to_string(&structured_map(provider, endpoint, model)).map_err(|error| {
        VibexError::validation(
            "agent_projection_overlay_encode_failed",
            "managed YAML overlay could not be encoded",
        )
        .with_diagnostic("format", "yaml")
        .with_diagnostic("error", error.to_string())
    })
}

#[allow(clippy::too_many_arguments)]
fn projection_fingerprint(
    provider: &ModelProviderProfile,
    runtime: &AgentRuntimeProfile,
    binding: &AgentModelProviderBinding,
    descriptor: &AgentProviderProjectionDescriptor,
    model: Option<&AgentConfiguredModelBinding>,
    env: &BTreeMap<String, String>,
    secrets: &[ProjectionSecretEnvReference],
    overlays: &[ManagedProjectionOverlay],
    runtime_home_env_key: Option<&str>,
    process_args: &[String],
) -> VibexResult<String> {
    let process_model = model.filter(|model| {
        model.process_scoped
            || descriptor.model_interfaces.iter().any(|interface| {
                interface.wire_protocol_id == model.wire_protocol_id
                    && interface.sdk_adapter_id == model.sdk_adapter_id
                    && interface.process_scoped
            })
            || matches!(
                descriptor.model_control,
                AgentModelControl::ProcessEnvironment { .. }
                    | AgentModelControl::ManagedConfigOverlay { .. }
            )
    });
    let secret_revisions = secrets
        .iter()
        .map(|entry| {
            (
                entry.key.clone(),
                format!(
                    "{}:{}:{:?}:{:?}",
                    entry.credential_id,
                    entry.secret_reference.revision,
                    entry.secret_reference.backend,
                    entry.secret_reference.setup_state
                ),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let overlay_fingerprints = overlays
        .iter()
        .map(|overlay| {
            (
                overlay.relative_path.clone(),
                hex_digest(Sha256::digest(overlay.content.as_bytes()).as_slice()),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let mut canonical = serde_json::json!({
        "domain": PROJECTION_FINGERPRINT_DOMAIN,
        "bindingId": binding.id,
        "descriptorId": descriptor.id,
        "descriptorVersion": descriptor.descriptor_version,
        "route": runtime.version_identity.route,
        "adapterVersion": runtime.version_identity.adapter_version,
        "agentVersion": runtime.version_identity.agent_version,
        "runtimeDependencies": runtime.version_identity.runtime_dependencies,
        "command": runtime.command,
        "args": runtime.args,
        "safeEnvReferences": runtime.safe_env_references,
        "runtimeHomeEnvKey": runtime_home_env_key,
        "processArgs": process_args,
        "providerId": provider.id,
        "providerStatus": provider.status,
        "endpoint": selected_endpoint(provider, binding, model)?.map(|value| &value.url),
        "proxyPolicy": provider.proxy_policy,
        "nonSecretEnv": env,
        "secretReferenceRevisions": secret_revisions,
        "overlays": overlay_fingerprints,
        "processModel": process_model,
    });
    // Only projected Profiles that actually declare request headers gain the
    // field, so a header change always moves the fingerprint while a Profile
    // that never had one keeps the fingerprint it was launched with.
    if !provider.headers.is_empty() {
        canonical["headers"] = serde_json::to_value(&provider.headers).map_err(encode_error)?;
    }
    let bytes = serde_json::to_vec(&canonical).map_err(encode_error)?;
    Ok(format!(
        "sha256:{}",
        hex_digest(Sha256::digest(bytes).as_slice())
    ))
}

fn load_projection_input(
    conn: &vibex_db::DbConnection,
    binding_id: &AgentModelProviderBindingId,
) -> VibexResult<(
    ModelProviderProfile,
    AgentRuntimeProfile,
    AgentModelProviderBinding,
    AgentProviderProjectionDescriptor,
)> {
    let binding = require_binding(conn, binding_id)?;
    let runtime = require_runtime(conn, &binding.runtime_profile_id)?;
    let provider = optional_model_provider(conn, binding.model_provider_profile_id.as_ref())?
        .ok_or_else(|| {
            VibexError::validation(
                "agent_projection_requires_provider",
                "this binding has no Provider to project from",
            )
        })?;
    let resolution =
        AgentProviderProjectionRegistry::builtin()?.resolve(&runtime.version_identity)?;
    if binding.projection_descriptor_id != resolution.descriptor.id {
        return Err(VibexError::validation(
            "agent_projection_descriptor_mismatch",
            "persisted binding descriptor does not match the compatible runtime identity",
        ));
    }
    Ok((provider, runtime, binding, resolution.descriptor))
}

/// The Provider a binding names, when it names one.
///
/// A binding with no Provider is not an error: an Agent that authenticates as
/// itself has a launch command and no endpoint. Callers that need a Provider check
/// the `Option`; callers that only annotate a projection let `None` mean "no
/// endpoint to describe".
fn optional_model_provider(
    conn: &vibex_db::DbConnection,
    id: Option<&ModelProviderProfileId>,
) -> VibexResult<Option<ModelProviderProfile>> {
    let Some(id) = id else {
        return Ok(None);
    };
    ModelProviderProfileRepository::get(conn, id)
}

fn require_model_provider(
    conn: &vibex_db::DbConnection,
    id: &ModelProviderProfileId,
) -> VibexResult<ModelProviderProfile> {
    ModelProviderProfileRepository::get(conn, id)?.ok_or_else(|| {
        VibexError::validation(
            "model_provider_profile_not_found",
            "model provider profile was not found",
        )
    })
}

fn require_runtime(
    conn: &vibex_db::DbConnection,
    id: &AgentRuntimeProfileId,
) -> VibexResult<AgentRuntimeProfile> {
    AgentRuntimeProfileRepository::get(conn, id)?.ok_or_else(|| {
        VibexError::validation(
            "agent_runtime_profile_not_found",
            "Agent runtime profile was not found",
        )
    })
}

fn require_binding(
    conn: &vibex_db::DbConnection,
    id: &AgentModelProviderBindingId,
) -> VibexResult<AgentModelProviderBinding> {
    AgentModelProviderBindingRepository::get(conn, id)?.ok_or_else(|| {
        VibexError::validation(
            "agent_model_provider_binding_not_found",
            "Agent model provider binding was not found",
        )
    })
}

fn verification_from_descriptor(
    descriptor: &AgentProviderProjectionDescriptor,
) -> ProjectionVerificationState {
    ProjectionVerificationState {
        state: descriptor.evidence.state,
        descriptor_version: descriptor.descriptor_version.clone(),
        source_evidence_reference: descriptor.evidence.source_reference.clone(),
        runtime_evidence_reference: descriptor.evidence.runtime_reference.clone(),
        verified_at_ms: None,
    }
}

fn status_for_resolution(
    match_kind: ProjectionDescriptorMatch,
    descriptor: &AgentProviderProjectionDescriptor,
) -> AgentModelProviderBindingStatus {
    if match_kind == ProjectionDescriptorMatch::Conservative {
        AgentModelProviderBindingStatus::Unverified
    } else {
        match descriptor.evidence.state {
            ProjectionEvidenceState::Verified => AgentModelProviderBindingStatus::Ready,
            ProjectionEvidenceState::Unsupported => AgentModelProviderBindingStatus::Unsupported,
            ProjectionEvidenceState::Documented
            | ProjectionEvidenceState::AgentManaged
            | ProjectionEvidenceState::Local
            | ProjectionEvidenceState::ServiceMarketplace
            | ProjectionEvidenceState::Unverified
            | ProjectionEvidenceState::Stale => AgentModelProviderBindingStatus::Unverified,
        }
    }
}

fn apply_stale_state(
    binding: &mut AgentModelProviderBinding,
    next_fingerprint: &str,
    match_kind: ProjectionDescriptorMatch,
) {
    if binding.verification.state == ProjectionEvidenceState::Unsupported {
        binding.status = AgentModelProviderBindingStatus::Unsupported;
        binding.projection_fingerprint = None;
        return;
    }
    if match_kind == ProjectionDescriptorMatch::Conservative
        || binding.verification.state != ProjectionEvidenceState::Verified
    {
        binding.status = AgentModelProviderBindingStatus::Unverified;
        binding.projection_fingerprint = None;
        if match_kind == ProjectionDescriptorMatch::Conservative {
            binding.verification.state = ProjectionEvidenceState::Unverified;
        }
        return;
    }
    match binding.projection_fingerprint.as_deref() {
        None => {
            binding.projection_fingerprint = Some(next_fingerprint.to_string());
            binding.status = AgentModelProviderBindingStatus::Ready;
        }
        Some(active) if active == next_fingerprint => {
            binding.status = AgentModelProviderBindingStatus::Ready;
        }
        Some(_) => {
            binding.status = AgentModelProviderBindingStatus::StaleRestartRequired;
            binding.verification.state = ProjectionEvidenceState::Stale;
        }
    }
}

fn persist_projection_state_if_changed(
    conn: &vibex_db::DbConnection,
    binding: &AgentModelProviderBinding,
    fingerprint: Option<&str>,
) -> VibexResult<bool> {
    let existing = require_binding(conn, &binding.id)?;
    if existing.projection_fingerprint.as_deref() == fingerprint
        && existing.status == binding.status
        && existing.verification == binding.verification
    {
        return Ok(false);
    }
    AgentModelProviderBindingRepository::set_projection_state(
        conn,
        &binding.id,
        existing.revision,
        fingerprint,
        binding.status,
        &binding.verification,
        unix_timestamp_ms().max(existing.updated_at_ms.saturating_add(1)),
    )?;
    Ok(true)
}

fn projection_auth_state(provider: &ModelProviderProfile) -> ProjectionAuthState {
    if provider.credentials.is_empty() {
        return ProjectionAuthState::Missing;
    }
    if provider.credentials.iter().any(|credential| {
        matches!(
            credential.credential.kind(),
            AgentCredentialKind::OAuth | AgentCredentialKind::ManagedSubscription
        )
    }) {
        return ProjectionAuthState::AgentManaged;
    }
    if provider.credentials.iter().any(|credential| {
        matches!(
            credential.status,
            AgentCredentialStatus::Ready | AgentCredentialStatus::Referenced
        )
    }) {
        ProjectionAuthState::Ready
    } else {
        ProjectionAuthState::Missing
    }
}

fn replace_credential_secret(
    credential: &mut AgentCredential,
    secret: vibex_core::ProjectionSecretReference,
) -> VibexResult<()> {
    match credential {
        AgentCredential::ApiKey { secret: value, .. } => *value = secret,
        AgentCredential::Aws { secret: value, .. } => *value = Some(secret),
        AgentCredential::Gcp {
            credential: value, ..
        }
        | AgentCredential::Azure {
            credential: value, ..
        }
        | AgentCredential::Snowflake {
            credential: value, ..
        } => *value = Some(secret),
        AgentCredential::OAuth { .. }
        | AgentCredential::Local { .. }
        | AgentCredential::ManagedSubscription { .. } => {
            return Err(VibexError::validation(
                "model_provider_credential_secret_unsupported",
                "selected credential does not use a host-managed Secret value",
            ));
        }
    }
    Ok(())
}

/// Fills the display mask for Keys written before the field existed.
///
/// A failure to read one Secret leaves its mask empty rather than failing the
/// whole list; the row then falls back to a fixed mask and the eye reports the
/// read error on its own.
fn hydrate_provider_credential_masks(profiles: &mut [ModelProviderProfile]) {
    for profile in profiles {
        for credential in &mut profile.credentials {
            if !credential.masked_hint.trim().is_empty() {
                continue;
            }
            let Some(reference) = credential.credential.secret_reference() else {
                continue;
            };
            let Ok(Some(value)) = secrets::resolve_provider_secret_reference(
                reference.backend,
                reference.setup_state,
                &reference.lookup_key,
            ) else {
                continue;
            };
            credential.masked_hint = vibex_core::masked_secret_hint(&value);
        }
    }
}

/// Derives the projection workspace key for a checkout.
///
/// The key must be a bounded, non-path identity — the projection directory is
/// named after it and it is validated on the way in — so the working directory
/// is hashed into a stable token rather than passed through. Two callers use
/// this: the ACP launch path and the terminal launch path. Keeping one function
/// is what makes a session that moved between the two land on the *same*
/// projection instead of materializing a second one.
pub fn workspace_projection_key(cwd: &std::path::Path) -> String {
    let mut hasher = Sha256::new();
    // The derivation is byte-for-byte the one the ACP launch path has always
    // used. Matching it is load-bearing: a session that moves between ACP and
    // terminal mode must land on the *same* overlay directory, and an existing
    // ACP session must not be moved to a fresh one by this refactor.
    hash_component(&mut hasher, b"vibex/acp/codex-profile-workspace-home/v1");
    hash_component(&mut hasher, cwd.to_string_lossy().as_bytes());
    let digest = hex_digest(hasher.finalize().as_slice());
    format!("workspace_{}", &digest[..32])
}

fn hash_component(hasher: &mut Sha256, bytes: &[u8]) {
    hasher.update((bytes.len() as u64).to_be_bytes());
    hasher.update(bytes);
}

fn validate_workspace_key(value: &str) -> VibexResult<()> {
    let value = value.trim();
    if value.is_empty()
        || value.len() > MAX_WORKSPACE_KEY_LEN
        || !value.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.')
        })
    {
        return Err(VibexError::validation(
            "agent_projection_workspace_key_invalid",
            "projection workspace key must be a bounded, non-path stable identity",
        ));
    }
    Ok(())
}

fn projection_overlay_root(
    runtime_root: &Path,
    binding_id: &AgentModelProviderBindingId,
    workspace_key: &str,
) -> PathBuf {
    let workspace_digest = hex_digest(Sha256::digest(workspace_key.as_bytes()).as_slice());
    runtime_root
        .join(binding_id.as_str())
        .join(format!("workspace_{}", &workspace_digest[..32]))
}

fn ensure_private_directory(path: &Path) -> VibexResult<()> {
    if reject_symlink_if_present(path)? {
        if !path.is_dir() {
            return Err(VibexError::validation(
                "agent_projection_runtime_directory_invalid",
                "managed projection runtime path is not a directory",
            ));
        }
    } else {
        fs::create_dir_all(path).map_err(|error| {
            VibexError::storage(
                "agent_projection_runtime_directory_create_failed",
                "failed to create private projection runtime directory",
            )
            .with_diagnostic("error", error.to_string())
        })?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).map_err(|error| {
            VibexError::storage(
                "agent_projection_runtime_directory_permissions_failed",
                "failed to apply private projection runtime directory permissions",
            )
            .with_diagnostic("error", error.to_string())
        })?;
    }
    Ok(())
}

fn safe_overlay_path(root: &Path, relative_path: &str) -> VibexResult<PathBuf> {
    let relative = Path::new(relative_path);
    if relative.as_os_str().is_empty()
        || relative.is_absolute()
        || relative
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(VibexError::validation(
            "agent_projection_overlay_path_unsafe",
            "managed projection overlay path must remain inside the private runtime root",
        ));
    }
    let mut path = root.to_path_buf();
    let components = relative.components().collect::<Vec<_>>();
    for (index, component) in components.iter().enumerate() {
        let Component::Normal(component) = component else {
            unreachable!("components were validated above");
        };
        path.push(component);
        if index + 1 < components.len() {
            ensure_private_directory(&path)?;
        }
    }
    reject_symlink_if_present(&path)?;
    Ok(path)
}

fn reject_symlink_if_present(path: &Path) -> VibexResult<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => Err(VibexError::validation(
            "agent_projection_overlay_symlink_rejected",
            "managed projection paths must not traverse symlinks",
        )),
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(VibexError::storage(
            "agent_projection_overlay_metadata_failed",
            "failed to inspect managed projection path",
        )
        .with_diagnostic("error", error.to_string())),
    }
}

fn write_private_file_atomic(path: &Path, content: &[u8]) -> VibexResult<()> {
    let parent = path.parent().ok_or_else(|| {
        VibexError::validation(
            "agent_projection_overlay_parent_missing",
            "managed projection overlay has no parent directory",
        )
    })?;
    let temp = parent.join(format!(".projection-{}.tmp", RequestId::new().as_str()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temp).map_err(|error| {
        VibexError::storage(
            "agent_projection_overlay_temp_create_failed",
            "failed to create private projection overlay temporary file",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    let write_result = file
        .write_all(content)
        .and_then(|_| file.sync_all())
        .and_then(|_| fs::rename(&temp, path));
    if let Err(error) = write_result {
        let _ = fs::remove_file(&temp);
        return Err(VibexError::storage(
            "agent_projection_overlay_write_failed",
            "failed to atomically write private projection overlay",
        )
        .with_diagnostic("error", error.to_string()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(|error| {
            VibexError::storage(
                "agent_projection_overlay_permissions_failed",
                "failed to apply private projection overlay permissions",
            )
            .with_diagnostic("error", error.to_string())
        })?;
    }
    Ok(())
}

fn endpoint_target(key: &str, value: &str) -> ProjectionTargetPreview {
    ProjectionTargetPreview {
        field: "endpoint".to_string(),
        target_kind: ProjectionTargetKind::Environment,
        target: key.to_string(),
        value_preview: endpoint_preview(value),
        secret: false,
    }
}

fn state_target(kind: ProjectionTargetKind, target: &str) -> ProjectionTargetPreview {
    ProjectionTargetPreview {
        field: "state".to_string(),
        target_kind: kind,
        target: target.to_string(),
        value_preview: "managed outside automatic projection".to_string(),
        secret: false,
    }
}

fn model_target(
    kind: ProjectionTargetKind,
    target: &str,
    model: &AgentConfiguredModelBinding,
) -> ProjectionTargetPreview {
    ProjectionTargetPreview {
        field: "model".to_string(),
        target_kind: kind,
        target: target.to_string(),
        value_preview: model.agent_model_id.clone(),
        secret: false,
    }
}

fn metadata(key: &str, value: &str) -> ProviderBindingMetadata {
    ProviderBindingMetadata {
        key: key.to_string(),
        value: value.to_string(),
    }
}

fn command_summary(runtime: &AgentRuntimeProfile) -> String {
    let command = Path::new(&runtime.command)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("managed-agent");
    format!("{command} ({} argument(s))", runtime.args.len())
}

fn endpoint_preview(value: &str) -> String {
    value.to_string()
}

fn sanitize_provider_id(value: &str) -> String {
    let mut output = String::new();
    for character in value.trim().to_ascii_lowercase().chars() {
        if character.is_ascii_alphanumeric() || matches!(character, '-' | '_') {
            output.push(character);
        } else if !output.ends_with('-') && !output.is_empty() {
            output.push('-');
        }
        if output.len() >= 80 {
            break;
        }
    }
    let output = output.trim_matches(['-', '_']);
    if output.is_empty() {
        "vibex".to_string()
    } else {
        output.to_string()
    }
}

fn toml_quote(value: &str) -> String {
    toml::Value::String(value.to_string()).to_string()
}

fn encode_error(error: serde_json::Error) -> VibexError {
    VibexError::validation(
        "agent_projection_overlay_encode_failed",
        "managed projection overlay could not be encoded",
    )
    .with_diagnostic("format", "json")
    .with_diagnostic("error", error.to_string())
}

fn hex_digest(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push(HEX[(byte >> 4) as usize] as char);
        output.push(HEX[(byte & 0x0f) as usize] as char);
    }
    output
}

/// Whether an update changed a fact the gateway used when it judged a Key.
///
/// An authentication verdict is about how the Provider is reached and
/// authenticated, not about its display name or model catalogue. Comparing only
/// that surface lets a repaired endpoint or auth header revive a Key without
/// turning every cosmetic edit into a retry.
fn provider_auth_surface_changed(
    before: &ModelProviderProfile,
    after: &ModelProviderProfile,
) -> bool {
    before.endpoints != after.endpoints
        || before.proxy_policy != after.proxy_policy
        || before.headers != after.headers
        || before.status != after.status
        || before.metadata.auth_header_mode != after.metadata.auth_header_mode
        || before.metadata.extra_body_json != after.metadata.extra_body_json
        || before.metadata.user_agent_mode != after.metadata.user_agent_mode
        || before.metadata.tls_accept_invalid != after.metadata.tls_accept_invalid
        || credentials_auth_surface_changed(&before.credentials, &after.credentials)
}

fn credentials_auth_surface_changed(
    before: &[ModelProviderCredentialReference],
    after: &[ModelProviderCredentialReference],
) -> bool {
    before.len() != after.len()
        || before.iter().zip(after).any(|(before, after)| {
            before.id != after.id
                || before.credential != after.credential
                || before.proxy_url != after.proxy_url
        })
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use tempfile::tempdir;
    use vibex_core::{
        AcpAdapterId, AcpProcessStrategy, AgentConfiguredModelBindingId, AgentHostCapabilities,
        AgentId, AgentModelInterfaceDescriptor, AgentProviderProjectionDescriptorId,
        AgentProviderProjectionOverrides, AgentRuntimeHomeStrategy, AgentRuntimeResourcePolicy,
        AgentRuntimeRouteKey, AgentRuntimeVersionIdentity, AgentVersionCompatibility,
        AgentVersionSource, ModelProviderCatalogEntry, ModelProviderEndpointKind,
        ModelProviderProfileStatus, ProjectionEvidenceReference, ProviderNetworkDefaults,
        ProviderPermissionDefaults, ProviderSandboxDefaults, ProviderSecretKind,
        ProviderSecretSetupState, TransportKind, WIRE_PROTOCOL_OPENAI_RESPONSES,
    };

    use super::*;

    /// The string members of a YAML sequence, for overlay assertions that must
    /// not depend on the serializer's JSON vocabulary.
    fn yaml_strings(value: &serde_yaml::Value) -> Vec<&str> {
        value
            .as_sequence()
            .map(|values| {
                values
                    .iter()
                    .filter_map(serde_yaml::Value::as_str)
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn deepseek_harness_overlay_projects_all_configurable_wire_protocols() {
        let (mut provider, _, binding, _) =
            fixture(ConfigOverlayStrategy::DeepseekHarnessSettingsYaml);
        provider.configured_models[0].display_name = Some("Model A".to_string());
        provider.configured_models[0].capabilities.context_tokens = Some(200_000);
        provider.configured_models[0].capabilities.output_tokens = Some(16_384);
        provider.configured_models[0].capabilities.image_input = Some(true);

        for (protocol, expected_api, takes_developer_role_switch) in [
            (
                vibex_core::WIRE_PROTOCOL_OPENAI_CHAT_COMPLETIONS,
                "openai-completions",
                true,
            ),
            (
                vibex_core::WIRE_PROTOCOL_OPENAI_RESPONSES,
                "openai-responses",
                true,
            ),
            (
                vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES,
                "anthropic-messages",
                false,
            ),
            (
                vibex_core::WIRE_PROTOCOL_MISTRAL_CONVERSATIONS,
                "mistral-conversations",
                false,
            ),
        ] {
            let mut model = binding.configured_models[0].clone();
            model.wire_protocol_id = protocol.to_string();
            let overlay = deepseek_harness_overlay(
                &provider,
                &binding,
                provider.endpoints.first(),
                Some(&model),
                "VIBEX_DEEPSEEK_HARNESS_API_KEY",
            )
            .unwrap();
            let settings: serde_yaml::Value = serde_yaml::from_str(&overlay).unwrap();
            let route = &settings["llm-pi-ai"]["providers"]["fake"];

            assert_eq!(route["api"].as_str(), Some(expected_api));
            assert_eq!(
                route["apiKeyEnv"].as_str(),
                Some("VIBEX_DEEPSEEK_HARNESS_API_KEY")
            );
            assert_eq!(route["models"][0]["id"].as_str(), Some("model-a"));
            assert_eq!(route["models"][0]["name"].as_str(), Some("Model A"));
            assert_eq!(route["models"][0]["contextWindow"].as_u64(), Some(200_000));
            assert_eq!(route["models"][0]["maxTokens"].as_u64(), Some(16_384));
            assert_eq!(route["models"][0]["input"][1].as_str(), Some("image"));
            assert_eq!(yaml_strings(&route["defaultInput"]), ["text", "image"]);
            assert_eq!(
                route["compat"]["supportsDeveloperRole"].as_bool(),
                takes_developer_role_switch.then_some(false),
                "the developer-role pin belongs only to a protocol that reads it: {overlay}"
            );
            let reasoning_efforts = route["models"][0]
                .get("reasoningEfforts")
                .expect("every route Model must project its reasoning levels");
            assert_eq!(reasoning_efforts.get("off"), Some(&serde_yaml::Value::Null));
            assert_eq!(
                reasoning_efforts
                    .get("high")
                    .and_then(serde_yaml::Value::as_str),
                Some("high")
            );
            assert_eq!(
                reasoning_efforts
                    .get("max")
                    .and_then(serde_yaml::Value::as_str),
                Some("max")
            );
            assert!(
                reasoning_efforts.get("low").is_none(),
                "an undeclared level must not be offered: {overlay}"
            );
            assert_eq!(
                settings["agent-default-model"]["provider"].as_str(),
                Some("fake")
            );
            assert_eq!(
                settings["agent-default-model"]["model"].as_str(),
                Some("model-a")
            );
            assert!(!overlay.contains("secret-value"));
        }
    }

    #[test]
    fn deepseek_harness_model_id_alias_tracks_the_projected_route_id() {
        let (provider, _, binding, descriptor) =
            fixture(ConfigOverlayStrategy::DeepseekHarnessSettingsYaml);
        let model = &binding.configured_models[0];

        let overlay = deepseek_harness_overlay(
            &provider,
            &binding,
            provider.endpoints.first(),
            Some(model),
            "DEEPSEEK_API_KEY",
        )
        .unwrap();
        let settings: serde_yaml::Value = serde_yaml::from_str(&overlay).unwrap();
        let route_id = settings["llm-pi-ai"]["providers"]
            .as_mapping()
            .and_then(|providers| providers.keys().next())
            .and_then(serde_yaml::Value::as_str)
            .expect("the overlay registers exactly one route");

        // The wire form stays bare: `deepseek-harness-acp` 0.4.32 answers the
        // qualified spelling with `-32602 unknown model`.
        assert_eq!(
            projected_runtime_model_id(&provider, &descriptor, model),
            "model-a"
        );
        // The read-back alias must be spelled exactly as the Harness will,
        // which means the same route id the settings overlay just wrote.
        assert_eq!(
            projected_runtime_model_id_aliases(&provider, &descriptor, model),
            vec![format!("{route_id}::model-a")]
        );
        assert_eq!(route_id, "fake");

        // The persisted binding must carry that same pair, so the runtime
        // never has to re-derive the route id.
        let entries = legacy_model_id_projection_entries(&provider, &descriptor, &binding);
        assert_eq!(
            entries,
            vec![LegacyAgentProviderModelIdProjection {
                product_model_id: "model-a".to_string(),
                runtime_model_id: "model-a".to_string(),
                runtime_model_id_aliases: vec![format!("{route_id}::model-a")],
            }]
        );
    }

    #[test]
    fn deepseek_harness_projects_the_route_derived_credential_name_beside_the_declared_one() {
        // The ACP wrapper gates every prompt on the name it derives from the
        // route, while the settings overlay only declares `apiKeyEnv`. Both
        // names must carry the selected Secret: `session/new` reads the
        // declared one, and the first prompt after a Model switch reads the
        // derived one, because 0.4.33 records the resolved route on the session
        // record.
        assert_eq!(deepseek_harness_credential_env_key("acp"), "ACP_API_KEY");
        assert_eq!(
            deepseek_harness_credential_env_key("my--route"),
            "MY_ROUTE_API_KEY",
            "the transform must collapse separator runs exactly as the wrapper does"
        );

        let descriptors = vibex_core::catalog_projection_descriptors().unwrap();
        let descriptor = descriptors
            .iter()
            .find(|descriptor| descriptor.route.agent_id.as_str() == "deepseek-harness")
            .expect("the DeepSeek Harness owns a projection descriptor");
        let (provider, runtime, binding) = typed_projection_fixture(descriptor);
        let plan = AgentProviderProjectionEngine::plan(
            &provider,
            &runtime,
            &binding,
            descriptor,
            "typed-matrix",
        )
        .unwrap();

        // The settings overlay keeps naming the declared key, which is what the
        // launch-level gate resolves before `session/new`.
        let overlay = plan
            .overlay_files
            .iter()
            .find(|overlay| overlay.relative_path == "settings.yaml")
            .expect("the projection writes the Harness settings");
        let settings: serde_yaml::Value = serde_yaml::from_str(&overlay.content).unwrap();
        let route = settings["llm-pi-ai"]["providers"]
            .as_mapping()
            .and_then(|providers| providers.values().next())
            .expect("the settings register exactly one route");
        assert_eq!(route["apiKeyEnv"].as_str(), Some("DEEPSEEK_API_KEY"));

        let keys = plan
            .secret_env
            .iter()
            .map(|reference| reference.key.as_str())
            .collect::<Vec<_>>();
        assert_eq!(keys, vec!["DEEPSEEK_API_KEY", "MATRIX_PROVIDER_API_KEY"]);
        assert_eq!(
            plan.secret_env[0].credential_id,
            plan.secret_env[1].credential_id
        );
        assert_eq!(
            plan.secret_env[0].secret_reference,
            plan.secret_env[1].secret_reference
        );
    }

    #[test]
    fn deepseek_harness_home_patch_registers_the_route_settings_can_no_longer_carry() {
        let (provider, _, binding, _) = fixture(ConfigOverlayStrategy::DeepseekHarnessSettingsYaml);

        for (protocol, expected_api) in [
            (
                vibex_core::WIRE_PROTOCOL_OPENAI_CHAT_COMPLETIONS,
                "openai-completions",
            ),
            (
                vibex_core::WIRE_PROTOCOL_OPENAI_RESPONSES,
                "openai-responses",
            ),
            (
                vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES,
                "anthropic-messages",
            ),
        ] {
            let mut model = binding.configured_models[0].clone();
            model.wire_protocol_id = protocol.to_string();
            let patch = deepseek_harness_cordis_patch(
                &provider,
                &binding,
                provider.endpoints.first(),
                Some(&model),
                "DEEPSEEK_API_KEY",
            )
            .unwrap();
            let rows: serde_yaml::Value = serde_yaml::from_str(&patch).unwrap();
            let rows = rows.as_sequence().expect("a home patch is a row list");
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0]["id"].as_str(), Some("llm-pi-ai"));
            let route = &rows[0]["config"]["providers"]["fake"];
            assert_eq!(route["api"].as_str(), Some(expected_api));
            assert_eq!(route["apiKeyEnv"].as_str(), Some("DEEPSEEK_API_KEY"));
            assert_eq!(
                route["baseURL"].as_str(),
                Some("https://user:pass@example.invalid/v1?token=never-preview")
            );
            assert_eq!(route["models"][0]["id"].as_str(), Some("model-a"));
            assert_eq!(
                route["models"][0]["reasoningEfforts"]["max"].as_str(),
                Some("max")
            );
            assert!(!patch.contains("secret-value"));
        }

        // The plan carries both files, with `settings.yaml` first so the
        // bridge's standalone default pin is unchanged.
        let descriptors = vibex_core::catalog_projection_descriptors().unwrap();
        let descriptor = descriptors
            .iter()
            .find(|descriptor| descriptor.route.agent_id.as_str() == "deepseek-harness")
            .expect("the DeepSeek Harness owns a projection descriptor");
        let (provider, runtime, binding) = typed_projection_fixture(descriptor);
        let plan = AgentProviderProjectionEngine::plan(
            &provider,
            &runtime,
            &binding,
            descriptor,
            "typed-matrix",
        )
        .unwrap();
        assert_eq!(plan.overlay_files.len(), 2);
        assert_eq!(plan.overlay_files[0].relative_path, "settings.yaml");
        assert_eq!(plan.overlay_files[1].relative_path, "cordis.patch.yml");
        let patch: serde_yaml::Value =
            serde_yaml::from_str(&plan.overlay_files[1].content).unwrap();
        assert_eq!(
            patch[0]["config"]["providers"]["matrix-provider"]["baseURL"].as_str(),
            Some("https://provider.example.invalid/v1/")
        );
    }

    #[test]
    fn deepseek_harness_headers_travel_literally_and_dynamic_values_ride_the_home_patch() {
        let (mut provider, _, binding, _) =
            fixture(ConfigOverlayStrategy::DeepseekHarnessSettingsYaml);
        provider.headers = vec![
            vibex_core::ModelProviderHeaderReference {
                name: "User-Agent".to_string(),
                value: vibex_core::ModelProviderHeaderValue::NonSecretLiteral(
                    "vibex/1.0".to_string(),
                ),
                redacted_hint: "non-secret header".to_string(),
            },
            vibex_core::ModelProviderHeaderReference {
                name: "x-opencode-session".to_string(),
                value: vibex_core::ModelProviderHeaderValue::DynamicVariable(
                    vibex_core::ModelProviderHeaderVariable::SessionId,
                ),
                redacted_hint: "session variable".to_string(),
            },
        ];

        // `settings.yaml` is read as plain YAML by the bundled runtime's own
        // loader, which cannot evaluate an expression: a dynamic value would
        // arrive as its own source text. Literal headers travel, dynamic ones
        // wait for the home patch.
        let settings_overlay = deepseek_harness_overlay(
            &provider,
            &binding,
            provider.endpoints.first(),
            binding.configured_models.first(),
            "DEEPSEEK_API_KEY",
        )
        .unwrap();
        let settings: serde_yaml::Value = serde_yaml::from_str(&settings_overlay).unwrap();
        let settings_headers = &settings["llm-pi-ai"]["providers"]["fake"]["headers"];
        assert_eq!(settings_headers["User-Agent"].as_str(), Some("vibex/1.0"));
        assert!(settings_headers.get("x-opencode-session").is_none());
        assert!(!settings_overlay.contains("process.env"));

        // The Cordis home patch evaluates `!!js` on every launch, so the
        // session variable is spelled as the expression the loader runs.
        let patch = deepseek_harness_cordis_patch(
            &provider,
            &binding,
            provider.endpoints.first(),
            binding.configured_models.first(),
            "DEEPSEEK_API_KEY",
        )
        .unwrap();
        assert!(
            patch.contains("!!js process.env.VIBEX_SESSION_ID"),
            "{patch}"
        );
        let patch: serde_yaml::Value = serde_yaml::from_str(&patch).unwrap();
        let patch_headers = &patch[0]["config"]["providers"]["fake"]["headers"];
        assert_eq!(patch_headers["User-Agent"].as_str(), Some("vibex/1.0"));

        // The plan names the environment keys the launch must fill.
        let (mut provider, runtime, binding) = typed_projection_fixture(
            vibex_core::catalog_projection_descriptors()
                .unwrap()
                .iter()
                .find(|descriptor| descriptor.route.agent_id.as_str() == "deepseek-harness")
                .expect("the DeepSeek Harness owns a projection descriptor"),
        );
        provider.headers = vec![vibex_core::ModelProviderHeaderReference {
            name: "x-opencode-session".to_string(),
            value: vibex_core::ModelProviderHeaderValue::DynamicVariable(
                vibex_core::ModelProviderHeaderVariable::SessionId,
            ),
            redacted_hint: "session variable".to_string(),
        }];
        let plan = AgentProviderProjectionEngine::plan(
            &provider,
            &runtime,
            &binding,
            vibex_core::catalog_projection_descriptors()
                .unwrap()
                .iter()
                .find(|descriptor| descriptor.route.agent_id.as_str() == "deepseek-harness")
                .unwrap(),
            "header-matrix",
        )
        .unwrap();
        assert_eq!(plan.session_env_keys, vec!["VIBEX_SESSION_ID".to_string()]);
    }

    #[test]
    fn opencode_inline_provider_spells_dynamic_headers_as_environment_references() {
        let (mut provider, runtime, binding, descriptor) =
            fixture(ConfigOverlayStrategy::OpenCodeInlineProvider);
        provider.headers = vec![vibex_core::ModelProviderHeaderReference {
            name: "x-opencode-session".to_string(),
            value: vibex_core::ModelProviderHeaderValue::DynamicVariable(
                vibex_core::ModelProviderHeaderVariable::SessionId,
            ),
            redacted_hint: "session variable".to_string(),
        }];
        let plan = AgentProviderProjectionEngine::plan(
            &provider,
            &runtime,
            &binding,
            &descriptor,
            "opencode-headers",
        )
        .unwrap();
        let config = plan
            .non_secret_env
            .get(OPENCODE_CONFIG_ENV)
            .expect("the OpenCode projection rides the config environment");
        let config: serde_json::Value = serde_json::from_str(config).unwrap();
        let options = &config["provider"]["fake"]["options"];
        assert_eq!(
            options["headers"]["x-opencode-session"].as_str(),
            Some("{env:VIBEX_SESSION_ID}")
        );
        assert_eq!(plan.session_env_keys, vec!["VIBEX_SESSION_ID".to_string()]);
    }

    fn literal_header(name: &str, value: &str) -> ModelProviderHeaderReference {
        ModelProviderHeaderReference {
            name: name.to_string(),
            value: ModelProviderHeaderValue::NonSecretLiteral(value.to_string()),
            redacted_hint: "non-secret header".to_string(),
        }
    }

    fn dynamic_header(name: &str) -> ModelProviderHeaderReference {
        ModelProviderHeaderReference {
            name: name.to_string(),
            value: ModelProviderHeaderValue::DynamicVariable(
                ModelProviderHeaderVariable::SessionId,
            ),
            redacted_hint: "session variable".to_string(),
        }
    }

    #[test]
    fn environment_header_lists_use_each_agents_separator() {
        let headers = vec![
            literal_header("User-Agent", "vibex/1.0"),
            dynamic_header("x-opencode-session"),
        ];
        assert_eq!(
            header_env_value(&headers, HeaderEnvFormat::Newline, Some("session-1")),
            "User-Agent: vibex/1.0\nx-opencode-session: session-1"
        );
        assert_eq!(
            header_env_value(&headers, HeaderEnvFormat::Comma, Some("session-1")),
            "User-Agent: vibex/1.0, x-opencode-session: session-1"
        );
    }

    #[test]
    fn environment_only_agents_get_a_session_header_template() {
        let mut env = BTreeMap::new();
        let mut templates = Vec::new();
        project_environment_headers(
            "claude",
            &[
                literal_header("User-Agent", "vibex/1.0"),
                dynamic_header("x-opencode-session"),
            ],
            &mut env,
            &mut templates,
        );
        assert!(env.is_empty());
        assert_eq!(templates.len(), 1);
        assert_eq!(templates[0].key, "ANTHROPIC_CUSTOM_HEADERS");
        assert_eq!(
            templates[0].value_for("session-1"),
            "User-Agent: vibex/1.0\nx-opencode-session: session-1"
        );

        let mut env = BTreeMap::new();
        let mut templates = Vec::new();
        project_environment_headers(
            "gemini",
            &[
                literal_header("User-Agent", "vibex/1.0"),
                literal_header("X-Trace", "on"),
            ],
            &mut env,
            &mut templates,
        );
        assert!(templates.is_empty());
        assert_eq!(
            env.get("GEMINI_CLI_CUSTOM_HEADERS").map(String::as_str),
            Some("User-Agent: vibex/1.0, X-Trace: on")
        );
    }

    #[test]
    fn codex_headers_ride_the_provider_table() {
        let (mut provider, _, binding, _) = fixture(ConfigOverlayStrategy::CodexStableHome);
        provider.headers = vec![
            literal_header("User-Agent", "vibex/1.0"),
            dynamic_header("x-opencode-session"),
        ];
        let overlay = build_overlay(
            &ConfigOverlayStrategy::CodexStableHome,
            &provider,
            &binding,
            provider.endpoints.first(),
            binding.configured_models.first(),
            Some("CODEX_API_KEY"),
        )
        .unwrap();
        let value: toml::Value = toml::from_str(&overlay.content).unwrap();
        let provider = &value["model_providers"]["fake"];
        assert_eq!(
            provider["http_headers"]["User-Agent"].as_str(),
            Some("vibex/1.0")
        );
        assert_eq!(
            provider["http_headers"]["originator"].as_str(),
            Some(CODEX_PROVIDER_ORIGINATOR)
        );
        assert_eq!(
            provider["env_http_headers"]["x-opencode-session"].as_str(),
            Some("VIBEX_SESSION_ID")
        );
    }

    #[test]
    fn grok_headers_ride_the_models_table() {
        let (mut provider, _, binding, _) = fixture(ConfigOverlayStrategy::GrokToml);
        provider.headers = vec![
            literal_header("User-Agent", "vibex/1.0"),
            dynamic_header("x-opencode-session"),
        ];
        let overlay = build_overlay(
            &ConfigOverlayStrategy::GrokToml,
            &provider,
            &binding,
            provider.endpoints.first(),
            binding.configured_models.first(),
            Some("VIBEX_GROK_API_KEY"),
        )
        .unwrap();
        let value: toml::Value = toml::from_str(&overlay.content).unwrap();
        assert_eq!(
            value["models"]["extra_headers"]["User-Agent"].as_str(),
            Some("vibex/1.0")
        );
        assert_eq!(
            value["models"]["env_http_headers"]["x-opencode-session"].as_str(),
            Some("VIBEX_SESSION_ID")
        );
    }

    #[test]
    fn pi_headers_use_environment_references() {
        let (mut provider, _, binding, _) = fixture(ConfigOverlayStrategy::PiModelsJson);
        provider.headers = vec![
            literal_header("User-Agent", "vibex/1.0"),
            dynamic_header("x-opencode-session"),
        ];
        let overlay = build_overlay(
            &ConfigOverlayStrategy::PiModelsJson,
            &provider,
            &binding,
            provider.endpoints.first(),
            binding.configured_models.first(),
            Some("VIBEX_PI_API_KEY"),
        )
        .unwrap();
        let value: serde_json::Value = serde_json::from_str(&overlay.content).unwrap();
        let headers = &value["providers"]["fake"]["headers"];
        assert_eq!(headers["User-Agent"].as_str(), Some("vibex/1.0"));
        assert_eq!(
            headers["x-opencode-session"].as_str(),
            Some("$VIBEX_SESSION_ID")
        );
    }

    #[test]
    fn config_file_projections_emit_their_native_header_field() {
        let cases = [
            (ConfigOverlayStrategy::ClineProvidersJson, "openAiHeaders"),
            (ConfigOverlayStrategy::DiracToml, "openAiHeaders"),
            (ConfigOverlayStrategy::FactoryDroidJson, "extraHeaders"),
            (ConfigOverlayStrategy::KiloInlineJson, "headers"),
            (ConfigOverlayStrategy::MistralVibeToml, "extra_headers"),
            (ConfigOverlayStrategy::QwenCodeJson, "customHeaders"),
        ];
        for (strategy, field) in cases {
            let (mut provider, _, binding, _) = fixture(strategy.clone());
            provider.headers = vec![literal_header("X-Trace", "on")];
            let overlay = build_overlay(
                &strategy,
                &provider,
                &binding,
                provider.endpoints.first(),
                binding.configured_models.first(),
                Some("VIBEX_SECRET"),
            )
            .unwrap();
            assert!(
                overlay.content.contains(field),
                "{strategy:?} overlay must carry {field}: {}",
                overlay.content
            );
            assert!(
                overlay.content.contains("X-Trace"),
                "{strategy:?} overlay must carry the header name: {}",
                overlay.content
            );
        }
    }

    #[test]
    fn mistral_vibe_headers_project_literal_and_env_http_headers() {
        let (mut provider, _, binding, _) = fixture(ConfigOverlayStrategy::MistralVibeToml);
        provider.headers = vec![
            literal_header("User-Agent", "vibex/1.0"),
            dynamic_header("x-opencode-session"),
        ];
        let overlay = build_overlay(
            &ConfigOverlayStrategy::MistralVibeToml,
            &provider,
            &binding,
            provider.endpoints.first(),
            binding.configured_models.first(),
            Some("VIBEX_MISTRAL_VIBE_API_KEY"),
        )
        .unwrap();
        let value: toml::Value = toml::from_str(&overlay.content).unwrap();
        let first_provider = &value["providers"][0];
        assert_eq!(
            first_provider["extra_headers"]["User-Agent"].as_str(),
            Some("vibex/1.0")
        );
        assert_eq!(
            first_provider["env_http_headers"]["x-opencode-session"].as_str(),
            Some("VIBEX_SESSION_ID")
        );
    }

    #[test]
    fn literal_only_header_maps_are_reported_when_a_dynamic_row_is_dropped() {
        for agent_id in ["cline", "dirac", "factory-droid", "kimi", "qwen-code"] {
            let descriptor = provider_descriptor(agent_id);
            let (mut provider, runtime, binding) = typed_projection_fixture(&descriptor);
            provider.headers = vec![dynamic_header("x-opencode-session")];
            let plan = AgentProviderProjectionEngine::plan(
                &provider,
                &runtime,
                &binding,
                &descriptor,
                "dynamic-header-dropped",
            )
            .unwrap();
            assert!(
                plan.diagnostics.iter().any(|diagnostic| {
                    diagnostic.key == "agent_projection_header_dynamic_unsupported"
                        && diagnostic.value == "x-opencode-session"
                }),
                "{agent_id} must report the dropped dynamic header"
            );
        }
    }

    #[test]
    fn disabled_models_claim_no_runtime_model_id() {
        let (provider, _, mut binding, descriptor) =
            fixture(ConfigOverlayStrategy::DeepseekHarnessSettingsYaml);
        let mut disabled = binding.configured_models[0].clone();
        disabled.provider_model_id = "model-b".to_string();
        disabled.agent_model_id = "model-b".to_string();
        disabled.enabled = false;
        binding.configured_models.push(disabled);

        let entries = legacy_model_id_projection_entries(&provider, &descriptor, &binding);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].product_model_id, "model-a");
    }

    #[test]
    fn other_projections_declare_no_model_id_alias() {
        for strategy in [
            ConfigOverlayStrategy::HermesYaml,
            ConfigOverlayStrategy::ZcodeJson,
            ConfigOverlayStrategy::PiModelsJson,
            ConfigOverlayStrategy::OpenCodeInlineProvider,
            ConfigOverlayStrategy::CodexStableHome,
        ] {
            let (provider, _, binding, descriptor) = fixture(strategy.clone());
            assert!(
                projected_runtime_model_id_aliases(
                    &provider,
                    &descriptor,
                    &binding.configured_models[0]
                )
                .is_empty(),
                "{strategy:?} must not declare a read-back alias"
            );
        }
    }

    #[test]
    fn deepseek_harness_overlay_leaves_undeclared_modality_to_the_harness() {
        let (provider, _, binding, _) = fixture(ConfigOverlayStrategy::DeepseekHarnessSettingsYaml);
        assert!(
            provider.configured_models[0]
                .capabilities
                .image_input
                .is_none(),
            "fixture must not declare image input"
        );

        let overlay = deepseek_harness_overlay(
            &provider,
            &binding,
            provider.endpoints.first(),
            binding.configured_models.first(),
            "VIBEX_DEEPSEEK_HARNESS_API_KEY",
        )
        .unwrap();
        let settings: serde_yaml::Value = serde_yaml::from_str(&overlay).unwrap();
        let route = &settings["llm-pi-ai"]["providers"]["fake"];

        // An undeclared capability must stay absent so the Harness resolves it
        // from its own catalog instead of reading an explicit text-only Model.
        assert!(
            route["models"][0].get("input").is_none(),
            "undeclared modality must not project an `input` list: {overlay}"
        );
        // The route default is the only thing a Model the Harness catalog does
        // not describe can fall back to, so it must keep images deliverable.
        assert_eq!(yaml_strings(&route["defaultInput"]), ["text", "image"]);
    }

    #[test]
    fn deepseek_harness_overlay_honors_a_declared_text_only_modality() {
        let (mut provider, _, binding, _) =
            fixture(ConfigOverlayStrategy::DeepseekHarnessSettingsYaml);
        provider.configured_models[0].capabilities.image_input = Some(false);

        let overlay = deepseek_harness_overlay(
            &provider,
            &binding,
            provider.endpoints.first(),
            binding.configured_models.first(),
            "VIBEX_DEEPSEEK_HARNESS_API_KEY",
        )
        .unwrap();
        let settings: serde_yaml::Value = serde_yaml::from_str(&overlay).unwrap();
        let route = &settings["llm-pi-ai"]["providers"]["fake"];

        // A declared `false` beats the route default, so a text-only endpoint
        // keeps the Harness's placeholder projection.
        assert_eq!(yaml_strings(&route["models"][0]["input"]), ["text"]);
    }

    #[test]
    fn deepseek_harness_overlay_projects_reasoning_efforts_unless_disabled() {
        let (mut provider, _, binding, _) =
            fixture(ConfigOverlayStrategy::DeepseekHarnessSettingsYaml);
        assert!(
            provider.configured_models[0]
                .capabilities
                .reasoning
                .is_none(),
            "fixture must not declare reasoning"
        );

        // A Vibex route id is never a pi-ai provider, so an omitted
        // `reasoningEfforts` means "does not reason" and the Harness never
        // advertises its `effort` control. Both an undeclared and an explicit
        // `true` capability must project the Harness's own `off`/`high`/`max`
        // vocabulary: the selector needs at least two levels, and each level's
        // wire spelling is what dispatch actually sends.
        for reasoning in [None, Some(true)] {
            provider.configured_models[0].capabilities.reasoning = reasoning;
            let overlay = deepseek_harness_overlay(
                &provider,
                &binding,
                provider.endpoints.first(),
                binding.configured_models.first(),
                "VIBEX_DEEPSEEK_HARNESS_API_KEY",
            )
            .unwrap();
            let settings: serde_yaml::Value = serde_yaml::from_str(&overlay).unwrap();
            let efforts = settings["llm-pi-ai"]["providers"]["fake"]["models"][0]
                .get("reasoningEfforts")
                .unwrap_or_else(|| panic!("missing reasoningEfforts for {reasoning:?}: {overlay}"));

            assert_eq!(efforts.get("off"), Some(&serde_yaml::Value::Null));
            assert_eq!(
                efforts.get("high").and_then(serde_yaml::Value::as_str),
                Some("high")
            );
            assert_eq!(
                efforts.get("max").and_then(serde_yaml::Value::as_str),
                Some("max")
            );
            assert!(
                efforts.get("low").is_none() && efforts.get("medium").is_none(),
                "only the projected levels may be offered: {overlay}"
            );
        }

        // Only an explicit `false` opts a Model out of reasoning.
        provider.configured_models[0].capabilities.reasoning = Some(false);
        let overlay = deepseek_harness_overlay(
            &provider,
            &binding,
            provider.endpoints.first(),
            binding.configured_models.first(),
            "VIBEX_DEEPSEEK_HARNESS_API_KEY",
        )
        .unwrap();
        let settings: serde_yaml::Value = serde_yaml::from_str(&overlay).unwrap();
        assert_eq!(
            settings["llm-pi-ai"]["providers"]["fake"]["models"][0]["reasoningEfforts"],
            serde_yaml::Value::Bool(false)
        );
    }

    #[test]
    fn deepseek_harness_overlay_projects_a_models_declared_reasoning_levels() {
        let (mut provider, _, binding, _) =
            fixture(ConfigOverlayStrategy::DeepseekHarnessSettingsYaml);
        let mut efforts = vibex_core::ProviderModelReasoningEfforts::new();
        efforts.insert(vibex_core::ProviderReasoningEffortLevel::Off, None);
        efforts.insert(
            vibex_core::ProviderReasoningEffortLevel::Low,
            Some("low".to_string()),
        );
        // A wire spelling the level name does not predict: the declaration is
        // the only place an endpoint's own vocabulary can come from, since the
        // installed pi-ai catalog describes no Vibex route.
        efforts.insert(
            vibex_core::ProviderReasoningEffortLevel::High,
            Some("HIGH".to_string()),
        );
        provider.configured_models[0].capabilities.reasoning = Some(true);
        provider.configured_models[0].capabilities.reasoning_efforts = Some(efforts);

        let overlay = deepseek_harness_overlay(
            &provider,
            &binding,
            provider.endpoints.first(),
            binding.configured_models.first(),
            "VIBEX_DEEPSEEK_HARNESS_API_KEY",
        )
        .unwrap();
        let settings: serde_yaml::Value = serde_yaml::from_str(&overlay).unwrap();
        let projected = settings["llm-pi-ai"]["providers"]["fake"]["models"][0]
            .get("reasoningEfforts")
            .expect("a declared table must be projected");

        assert_eq!(projected.get("off"), Some(&serde_yaml::Value::Null));
        assert_eq!(
            projected.get("low").and_then(serde_yaml::Value::as_str),
            Some("low")
        );
        assert_eq!(
            projected.get("high").and_then(serde_yaml::Value::as_str),
            Some("HIGH")
        );
        assert!(
            projected.get("medium").is_none()
                && projected.get("max").is_none()
                && projected.get("minimal").is_none(),
            "a declared table replaces the fallback instead of extending it: {overlay}"
        );
    }

    #[test]
    fn deepseek_harness_overlay_rejects_a_declaration_the_harness_would_refuse() {
        let (mut provider, _, binding, _) =
            fixture(ConfigOverlayStrategy::DeepseekHarnessSettingsYaml);
        let mut off_only = vibex_core::ProviderModelReasoningEfforts::new();
        off_only.insert(vibex_core::ProviderReasoningEffortLevel::Off, None);
        let mut missing_wire = vibex_core::ProviderModelReasoningEfforts::new();
        missing_wire.insert(vibex_core::ProviderReasoningEffortLevel::High, None);

        // Each of these makes the Harness reject the whole settings file, which
        // would surface as a failed session with no Model named. The projection
        // refuses it first, while it still knows which Model is at fault.
        for broken in [off_only, missing_wire] {
            provider.configured_models[0].capabilities.reasoning_efforts = Some(broken);
            let error = deepseek_harness_overlay(
                &provider,
                &binding,
                provider.endpoints.first(),
                binding.configured_models.first(),
                "VIBEX_DEEPSEEK_HARNESS_API_KEY",
            )
            .unwrap_err();
            assert_eq!(error.code, "deepseek_harness_reasoning_efforts_invalid");
        }

        // A non-reasoning Model keeps its opt-out even beside a declared table:
        // the flag is the Model's answer, and the table cannot override it.
        let mut declared = vibex_core::ProviderModelReasoningEfforts::new();
        declared.insert(
            vibex_core::ProviderReasoningEffortLevel::High,
            Some("high".to_string()),
        );
        provider.configured_models[0].capabilities.reasoning = Some(false);
        provider.configured_models[0].capabilities.reasoning_efforts = Some(declared);
        let overlay = deepseek_harness_overlay(
            &provider,
            &binding,
            provider.endpoints.first(),
            binding.configured_models.first(),
            "VIBEX_DEEPSEEK_HARNESS_API_KEY",
        )
        .unwrap();
        let settings: serde_yaml::Value = serde_yaml::from_str(&overlay).unwrap();
        assert_eq!(
            settings["llm-pi-ai"]["providers"]["fake"]["models"][0]["reasoningEfforts"],
            serde_yaml::Value::Bool(false)
        );
    }

    #[test]
    fn deepseek_harness_overlay_projects_each_models_own_reasoning_levels() {
        let (mut provider, _, binding, _) =
            fixture(ConfigOverlayStrategy::DeepseekHarnessSettingsYaml);
        // Two Models of the same provider with different real vocabularies —
        // the case the installed catalog distinguishes per Model and a Vibex
        // route cannot inherit.
        let mut first = provider.configured_models[0].clone();
        let mut first_efforts = vibex_core::ProviderModelReasoningEfforts::new();
        first_efforts.insert(vibex_core::ProviderReasoningEffortLevel::Off, None);
        first_efforts.insert(
            vibex_core::ProviderReasoningEffortLevel::Low,
            Some("low".to_string()),
        );
        first_efforts.insert(
            vibex_core::ProviderReasoningEffortLevel::High,
            Some("high".to_string()),
        );
        first.capabilities.reasoning = Some(true);
        first.capabilities.reasoning_efforts = Some(first_efforts);
        let mut second = first.clone();
        second.id = "model-b".to_string();
        let mut second_efforts = vibex_core::ProviderModelReasoningEfforts::new();
        second_efforts.insert(vibex_core::ProviderReasoningEffortLevel::Off, None);
        second_efforts.insert(
            vibex_core::ProviderReasoningEffortLevel::High,
            Some("high".to_string()),
        );
        second_efforts.insert(
            vibex_core::ProviderReasoningEffortLevel::Max,
            Some("max".to_string()),
        );
        second.capabilities.reasoning_efforts = Some(second_efforts);
        provider.configured_models = vec![first, second];
        let mut binding = binding.clone();
        binding.configured_models[0].provider_model_id = "model-a".to_string();
        binding.configured_models[0].agent_model_id = "model-a".to_string();
        let mut other = binding.configured_models[0].clone();
        other.id = AgentConfiguredModelBindingId::new();
        other.provider_model_id = "model-b".to_string();
        other.agent_model_id = "model-b".to_string();
        binding.configured_models.push(other);

        let overlay = deepseek_harness_overlay(
            &provider,
            &binding,
            provider.endpoints.first(),
            binding.configured_models.first(),
            "VIBEX_DEEPSEEK_HARNESS_API_KEY",
        )
        .unwrap();
        let settings: serde_yaml::Value = serde_yaml::from_str(&overlay).unwrap();
        let models = settings["llm-pi-ai"]["providers"]["fake"]["models"]
            .as_sequence()
            .expect("the route must list both Models");
        let efforts_of = |id: &str| {
            models
                .iter()
                .find(|model| model["id"].as_str() == Some(id))
                .and_then(|model| model.get("reasoningEfforts"))
                .cloned()
                .unwrap_or_else(|| panic!("missing reasoningEfforts for {id}: {overlay}"))
        };

        let first = efforts_of("model-a");
        assert_eq!(
            first.get("low").and_then(serde_yaml::Value::as_str),
            Some("low")
        );
        assert!(first.get("max").is_none());
        let second = efforts_of("model-b");
        assert_eq!(
            second.get("max").and_then(serde_yaml::Value::as_str),
            Some("max")
        );
        assert!(second.get("low").is_none());
    }

    #[test]
    fn deepseek_harness_overlay_keeps_the_system_role_for_reasoning_route_models() {
        let (provider, _, binding, _) = fixture(ConfigOverlayStrategy::DeepseekHarnessSettingsYaml);
        // A route Model newer than the Harness's pi-ai catalog: nothing about
        // the id or the endpoint is recognizable, so pi-ai's compatibility
        // detection answers for an OpenAI gateway and would send the system
        // prompt in the `developer` role as soon as the Model reasons. A
        // gateway that only speaks OpenAI's older vocabulary answers `400`
        // instead of a completion, which reaches the run options as a bare
        // JSON-RPC failure.
        let mut model = binding.configured_models[0].clone();
        model.wire_protocol_id = vibex_core::WIRE_PROTOCOL_OPENAI_CHAT_COMPLETIONS.to_string();
        let overlay = deepseek_harness_overlay(
            &provider,
            &binding,
            provider.endpoints.first(),
            Some(&model),
            "VIBEX_DEEPSEEK_HARNESS_API_KEY",
        )
        .unwrap();
        let settings: serde_yaml::Value = serde_yaml::from_str(&overlay).unwrap();
        let route = &settings["llm-pi-ai"]["providers"]["fake"];

        assert!(
            route["models"][0].get("reasoningEfforts").is_some(),
            "the fixture must project the reasoning levels this pin travels with: {overlay}"
        );
        assert_eq!(
            route["compat"]["supportsDeveloperRole"].as_bool(),
            Some(false),
            "a reasoning route Model must keep the role every endpoint accepts: {overlay}"
        );

        // Anthropic Messages takes no such switch, and the Harness refuses a
        // route switch none of its Models can apply, so the route must not
        // carry one: writing it there would fail the whole settings file.
        let mut model = binding.configured_models[0].clone();
        model.wire_protocol_id = vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES.to_string();
        let overlay = deepseek_harness_overlay(
            &provider,
            &binding,
            provider.endpoints.first(),
            Some(&model),
            "VIBEX_DEEPSEEK_HARNESS_API_KEY",
        )
        .unwrap();
        let settings: serde_yaml::Value = serde_yaml::from_str(&overlay).unwrap();
        assert!(
            settings["llm-pi-ai"]["providers"]["fake"]
                .get("compat")
                .is_none(),
            "Anthropic Messages must not carry an OpenAI-only switch: {overlay}"
        );
    }

    #[test]
    fn zcode_overlay_projects_private_provider_registry_config() {
        let (mut provider, _, binding, _) = fixture(ConfigOverlayStrategy::ZcodeJson);
        provider.endpoints[0].wire_protocol_id =
            Some(vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES.to_string());
        let mut model = binding.configured_models[0].clone();
        model.wire_protocol_id = vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES.to_string();

        let overlay = zcode_overlay(
            &provider,
            &binding,
            provider.endpoints.first(),
            Some(&model),
            "ANTHROPIC_API_KEY",
        )
        .unwrap();
        let value: serde_json::Value = serde_json::from_str(&overlay).unwrap();
        let projected = &value["provider"]["fake"];

        assert_eq!(projected["kind"], "anthropic");
        assert_eq!(projected["enabled"], true);
        assert_eq!(
            projected["options"]["baseURL"],
            "https://user:pass@example.invalid/v1?token=never-preview"
        );
        assert_eq!(
            projected["options"]["apiKey"],
            overlay_secret_placeholder("ANTHROPIC_API_KEY")
        );
        assert!(projected["models"]["model-a"].is_object());
        assert_eq!(
            projected["models"]["model-a"]["reasoning"],
            serde_json::json!({
                "enabled": true,
                "variants": ["low", "high", "max"],
                "defaultVariant": "max",
            })
        );

        let mut descriptor = fixture(ConfigOverlayStrategy::ZcodeJson).3;
        descriptor.route.agent_id = AgentId::parse("zcode").unwrap();
        descriptor.provider_control = AgentProviderControl::ManagedConfigOverlay {
            strategy: ConfigOverlayStrategy::ZcodeJson,
        };
        descriptor.model_control = AgentModelControl::ManagedConfigOverlay {
            strategy: ConfigOverlayStrategy::ZcodeJson,
        };
        assert_eq!(
            projected_runtime_model_id(&provider, &descriptor, &model),
            "fake\\model-a"
        );
    }

    /// ZCode's backend registry reads the personal provider table, not the
    /// legacy `config.json` provider map.
    ///
    /// Projecting only `config.json` made the ACP picker advertise the route
    /// model while the first prompt failed with
    /// `CONFIGURATION_ERROR Select a model before continuing`: the backend had
    /// never learned the Provider. Both files therefore describe the same
    /// binding.
    /// The ZCode plan writes both files from one binding.
    ///
    /// `config.json` is what the ACP bridge lists; `provider_config.json` is
    /// what the backend registry resolves the model against. A plan carrying
    /// only the first looks healthy and cannot run a turn.
    #[test]
    fn zcode_plan_projects_the_legacy_map_and_the_personal_table() {
        let descriptor = vibex_core::AgentProviderProjectionRegistry::builtin()
            .unwrap()
            .descriptors()
            .find(|descriptor| descriptor.route.agent_id.as_str() == "zcode")
            .cloned()
            .expect("zcode owns a projection descriptor");
        let (provider, runtime, binding) = typed_projection_fixture(&descriptor);
        let plan = AgentProviderProjectionEngine::plan(
            &provider,
            &runtime,
            &binding,
            &descriptor,
            "zcode-personal-table",
        )
        .unwrap();
        let paths = plan
            .overlay_files
            .iter()
            .map(|overlay| overlay.relative_path.as_str())
            .collect::<Vec<_>>();
        assert!(
            paths.contains(&".zcode/v2/config.json"),
            "the bridge lists providers from config.json: {paths:?}"
        );
        assert!(
            paths.contains(&".zcode/v2/provider_config.json"),
            "the backend registry resolves models from the personal table: {paths:?}"
        );

        let personal = plan
            .overlay_files
            .iter()
            .find(|overlay| overlay.relative_path == ".zcode/v2/provider_config.json")
            .unwrap();
        assert!(personal.contains_secret_reference);
        let value: serde_json::Value = serde_json::from_str(&personal.content).unwrap();
        assert_eq!(value["schemaVersion"], 1);
        // The Provider and the Model rule have to name the same Provider, or
        // the model is an orphan the registry cannot attach to anything.
        let provider_id = value["config"]["providerConfigRules"]["providerRules"][0]["providerId"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(!provider_id.is_empty());
        for rule in value["config"]["modelConfigRules"]["providerModelRules"]
            .as_array()
            .unwrap()
        {
            assert_eq!(rule["providerId"], provider_id.as_str());
        }

        // The preview has to say the file carries a Secret, or the editor
        // reports a plaintext write of the credential.
        assert!(
            plan.preview.targets.iter().any(|target| {
                target.target == ".zcode/v2/provider_config.json" && target.secret
            })
        );
    }

    #[test]
    fn zcode_personal_provider_table_matches_the_registry_schema() {
        let (mut provider, _, binding, _) = fixture(ConfigOverlayStrategy::ZcodeJson);
        provider.configured_models[0].capabilities.context_tokens = Some(1_000_000);
        let model = binding.configured_models[0].clone();

        let overlay = zcode_personal_provider_overlay(
            &provider,
            &binding,
            provider.endpoints.first(),
            Some(&model),
            "VIBEX_FAKE_API_KEY",
        )
        .unwrap();
        let value: serde_json::Value = serde_json::from_str(&overlay.content).unwrap();
        assert_eq!(overlay.relative_path, ".zcode/v2/provider_config.json");
        assert!(overlay.contains_secret_reference);
        assert_eq!(value["schemaVersion"], 1);

        let rule = &value["config"]["providerConfigRules"]["providerRules"][0];
        assert_eq!(rule["providerId"], "fake");
        assert_eq!(rule["enabled"], true);
        // A personal Provider groups under the personal family; the built-in
        // groups own their own model lists and reject one that carries these.
        assert_eq!(rule["config"]["group"], "standard-personal");
        assert_eq!(
            rule["config"]["api"]["baseUrl"],
            "https://user:pass@example.invalid/v1?token=never-preview"
        );
        assert_eq!(rule["config"]["api"]["type"], "openai-chat-completions");
        assert_eq!(rule["config"]["access"]["type"], "api-key");
        assert_eq!(
            rule["config"]["access"]["apiKey"],
            overlay_secret_placeholder("VIBEX_FAKE_API_KEY")
        );
        assert_eq!(
            rule["config"]["personalModelIds"],
            serde_json::json!(["model-a"])
        );
        assert_eq!(rule["config"]["modelOrder"], serde_json::json!(["model-a"]));

        let model_rule = &value["config"]["modelConfigRules"]["providerModelRules"][0];
        assert_eq!(model_rule["providerId"], "fake");
        assert_eq!(model_rule["modelId"], "model-a");
        assert_eq!(model_rule["config"]["enabled"], true);
        assert_eq!(
            model_rule["config"]["properties"]["contextWindow"],
            1_000_000
        );
        assert_eq!(
            model_rule["config"]["optionSpecs"]["reasoningLevel"]["values"],
            serde_json::json!(["low", "high", "max"])
        );

        // An anthropic Messages binding states that protocol so the backend
        // speaks it, rather than sending an Anthropic body to a Chat endpoint.
        let mut anthropic_model = model.clone();
        anthropic_model.wire_protocol_id = vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES.to_string();
        let overlay = zcode_personal_provider_overlay(
            &provider,
            &binding,
            provider.endpoints.first(),
            Some(&anthropic_model),
            "VIBEX_FAKE_API_KEY",
        )
        .unwrap();
        let value: serde_json::Value = serde_json::from_str(&overlay.content).unwrap();
        assert_eq!(
            value["config"]["providerConfigRules"]["providerRules"][0]["config"]["api"]["type"],
            "anthropic-messages"
        );
    }

    /// A Model that cannot think must not project a reasoning vocabulary: the
    /// backend would then offer levels whose requests the route rejects.
    #[test]
    fn zcode_personal_provider_table_omits_reasoning_for_non_reasoning_models() {
        let (mut provider, _, binding, _) = fixture(ConfigOverlayStrategy::ZcodeJson);
        provider.configured_models[0].capabilities.reasoning = Some(false);
        let model = binding.configured_models[0].clone();
        let overlay = zcode_personal_provider_overlay(
            &provider,
            &binding,
            provider.endpoints.first(),
            Some(&model),
            "VIBEX_FAKE_API_KEY",
        )
        .unwrap();
        let value: serde_json::Value = serde_json::from_str(&overlay.content).unwrap();
        assert!(
            value["config"]["modelConfigRules"]["providerModelRules"][0]["config"]
                .get("optionSpecs")
                .is_none()
        );
    }

    #[test]
    fn zcode_overlay_projects_concrete_reasoning_variants_over_heuristic_vocabulary() {
        // Always-thinking gateways (e.g. glm-5.3-flash endpoints) reject
        // ZCode's 2-state thought vocabulary: applying a level synthesizes
        // thinking-off provider options and ZCode's internal queries
        // (session titles, compaction) then send them, which aborts the
        // session with a non-retryable 400. Undeclared capabilities must
        // therefore still project concrete reasoning variants so no
        // disable-thinking level can exist, and an explicit reasoning=true
        // declaration must do the same instead of emitting a bare `enabled`
        // that the bridge drops.
        for reasoning in [None, Some(true)] {
            let (mut provider, _, binding, _) = fixture(ConfigOverlayStrategy::ZcodeJson);
            provider.configured_models[0].capabilities.reasoning = reasoning;
            let model = binding.configured_models[0].clone();

            let overlay = zcode_overlay(
                &provider,
                &binding,
                provider.endpoints.first(),
                Some(&model),
                "VIBEX_FAKE_API_KEY",
            )
            .unwrap();
            let value: serde_json::Value = serde_json::from_str(&overlay).unwrap();
            assert_eq!(
                value["provider"]["fake"]["models"]["model-a"]["reasoning"],
                serde_json::json!({
                    "enabled": true,
                    "variants": ["low", "high", "max"],
                    "defaultVariant": "max",
                })
            );
        }
    }

    #[test]
    fn zcode_overlay_omits_reasoning_for_non_reasoning_models() {
        let (mut provider, _, binding, _) = fixture(ConfigOverlayStrategy::ZcodeJson);
        provider.configured_models[0].capabilities.reasoning = Some(false);
        let model = binding.configured_models[0].clone();

        let overlay = zcode_overlay(
            &provider,
            &binding,
            provider.endpoints.first(),
            Some(&model),
            "VIBEX_FAKE_API_KEY",
        )
        .unwrap();
        let value: serde_json::Value = serde_json::from_str(&overlay).unwrap();
        assert!(
            value["provider"]["fake"]["models"]["model-a"]
                .get("reasoning")
                .is_none()
        );
    }

    fn fixture(
        strategy: ConfigOverlayStrategy,
    ) -> (
        ModelProviderProfile,
        AgentRuntimeProfile,
        AgentModelProviderBinding,
        AgentProviderProjectionDescriptor,
    ) {
        let now = 1;
        let route = AgentRuntimeRouteKey {
            agent_id: AgentId::parse("fake-agent").unwrap(),
            transport_kind: TransportKind::Acp,
            adapter_id: AcpAdapterId::parse("fake-adapter").unwrap(),
        };
        let provider = ModelProviderProfile {
            id: ModelProviderProfileId::new(),
            legacy_provider_profile_id: None,
            display_name: "Fake Provider".to_string(),
            vendor_hint: Some("fake".to_string()),
            endpoints: vec![ModelProviderEndpoint {
                id: "api".to_string(),
                kind: ModelProviderEndpointKind::Api,
                url: "https://user:pass@example.invalid/v1?token=never-preview".to_string(),
                wire_protocol_id: None,
            }],
            proxy_policy: ModelProviderProxyPolicy::InheritSystem,
            credentials: Vec::new(),
            configured_models: vec![ModelProviderCatalogEntry {
                id: "model-a".to_string(),
                display_name: None,
                enabled: true,
                metadata: Vec::new(),
                capabilities: Default::default(),
            }],
            default_model_id: Some("model-a".to_string()),
            headers: Vec::new(),
            metadata: Default::default(),
            status: ModelProviderProfileStatus::Enabled,
            revision: 1,
            created_at_ms: now,
            updated_at_ms: now,
            deleted_at_ms: None,
        };
        let runtime = AgentRuntimeProfile {
            id: AgentRuntimeProfileId::new(),
            legacy_provider_profile_id: None,
            version_identity: AgentRuntimeVersionIdentity {
                route: route.clone(),
                adapter_version: Some("1.0.0".to_string()),
                agent_version: None,
                runtime_dependencies: BTreeMap::new(),
                source: AgentVersionSource::Managed,
            },
            command: "/private/user/bin/fake-agent".to_string(),
            args: vec!["acp".to_string()],
            safe_env_references: Vec::new(),
            cwd_template: Some("{workspaceRoot}".to_string()),
            process_strategy: AcpProcessStrategy::PerSession,
            runtime_home_strategy: AgentRuntimeHomeStrategy::VibexPrivate,
            host_capabilities: AgentHostCapabilities::default(),
            resource_policy: AgentRuntimeResourcePolicy {
                sandbox: ProviderSandboxDefaults::workspace_write_ask_on_risk(),
                network: ProviderNetworkDefaults::local_default(),
                permissions: ProviderPermissionDefaults::ask_on_risk(),
            },
            models: Vec::new(),
            modes: Vec::new(),
            features: Vec::new(),
            disabled_tools: Vec::new(),
            revision: 1,
            created_at_ms: now,
            updated_at_ms: now,
            deleted_at_ms: None,
        };
        let descriptor = AgentProviderProjectionDescriptor {
            id: AgentProviderProjectionDescriptorId::parse("projection_fake_config_v1").unwrap(),
            descriptor_version: "1".to_string(),
            route,
            compatibility: AgentVersionCompatibility::Exact {
                adapter_version: Some("1.0.0".to_string()),
                agent_version: None,
                runtime_dependencies: BTreeMap::new(),
            },
            provider_control: AgentProviderControl::ManagedConfigOverlay { strategy },
            credential_control: AgentCredentialControl::Unsupported,
            model_control: AgentModelControl::ManagedConfigOverlay {
                strategy: ConfigOverlayStrategy::StructuredJsonOverlay,
            },
            credential_kinds: Vec::new(),
            model_interfaces: vec![AgentModelInterfaceDescriptor {
                wire_protocol_id: WIRE_PROTOCOL_OPENAI_RESPONSES.to_string(),
                sdk_adapter_id: None,
                transport: "https".to_string(),
                integration_kind: vibex_core::AgentModelInterfaceIntegrationKind::Direct,
                user_selectable: false,
                process_scoped: true,
            }],
            runtime_home_strategy: AgentRuntimeHomeStrategy::VibexPrivate,
            switch_behavior: ProviderSwitchBehavior::RestartAndResume,
            evidence: ProjectionEvidenceReference {
                state: ProjectionEvidenceState::Documented,
                source_reference: Some("test/source".to_string()),
                runtime_reference: None,
                diagnostic_code: None,
            },
        };
        let binding = AgentModelProviderBinding {
            id: AgentModelProviderBindingId::new(),
            legacy_provider_profile_id: None,
            agent_id: descriptor.route.agent_id.clone(),
            runtime_profile_id: runtime.id.clone(),
            model_provider_profile_id: Some(provider.id.clone()),
            projection_descriptor_id: descriptor.id.clone(),
            projection_overrides: AgentProviderProjectionOverrides::default(),
            configured_models: vec![AgentConfiguredModelBinding {
                id: AgentConfiguredModelBindingId::new(),
                provider_model_id: "model-a".to_string(),
                agent_model_id: "model-a".to_string(),
                wire_protocol_id: WIRE_PROTOCOL_OPENAI_RESPONSES.to_string(),
                sdk_adapter_id: None,
                deployment: None,
                enabled: true,
                process_scoped: true,
            }],
            projection_fingerprint: None,
            status: AgentModelProviderBindingStatus::Ready,
            verification: verification_from_descriptor(&descriptor),
            revision: 1,
            created_at_ms: now,
            updated_at_ms: now,
            deleted_at_ms: None,
            account_alias: None,
            reasoning_effort: None,
            provider_options: vibex_core::ProviderOptions::empty(),
        };
        (provider, runtime, binding, descriptor)
    }

    #[test]
    fn codex_overlay_identifies_the_codex_http_engine_to_compatible_gateways() {
        let (provider, _, _, _) = fixture(ConfigOverlayStrategy::CodexStableHome);
        let endpoint = provider.endpoints.first().unwrap();
        let model = AgentConfiguredModelBinding {
            id: AgentConfiguredModelBindingId::new(),
            provider_model_id: "model-a".to_string(),
            agent_model_id: "custom-model-a".to_string(),
            wire_protocol_id: WIRE_PROTOCOL_OPENAI_RESPONSES.to_string(),
            sdk_adapter_id: None,
            deployment: None,
            enabled: true,
            process_scoped: true,
        };
        let content = codex_overlay(&provider, Some(endpoint), Some(&model), false);
        let config: toml::Value = toml::from_str(&content).unwrap();
        let projected = &config["model_providers"]["fake"];

        assert_eq!(config["model"].as_str(), Some("custom-model-a"));
        assert_eq!(
            projected["http_headers"]["originator"].as_str(),
            Some(CODEX_PROVIDER_ORIGINATOR)
        );
        assert_eq!(projected["requires_openai_auth"].as_bool(), Some(true));
        assert_eq!(projected["env_key"].as_str(), Some("CODEX_API_KEY"));
    }

    /// A declared thinking depth is projected as a catalogue Codex can read.
    ///
    /// Codex derives the `reasoning_effort` control from `model/list`, and it
    /// answers that from its bundled catalogue — which describes OpenAI's own
    /// model ids only. An alias id therefore reported no supported levels,
    /// codex-acp never published the control, and a reader had nothing to pick.
    #[test]
    fn codex_projects_a_model_catalog_when_a_model_declares_a_thinking_depth() {
        let descriptor = provider_descriptor("codex");
        let (mut provider, runtime, binding) = typed_projection_fixture(&descriptor);

        // No catalogue metadata: the bundled catalogue stands, and
        // `config.toml` must not point at a file that would only repeat it.
        let plain = AgentProviderProjectionEngine::plan(
            &provider,
            &runtime,
            &binding,
            &descriptor,
            "codex-catalog",
        )
        .unwrap();
        assert_eq!(plain.overlay_files.len(), 1);
        assert_eq!(plain.overlay_files[0].relative_path, "config.toml");
        assert!(
            !plain.overlay_files[0]
                .content
                .contains("model_catalog_json")
        );

        let mut efforts = ProviderModelReasoningEfforts::new();
        efforts.insert(ProviderReasoningEffortLevel::Off, None);
        efforts.insert(ProviderReasoningEffortLevel::Low, Some("low".to_string()));
        efforts.insert(ProviderReasoningEffortLevel::High, Some("high".to_string()));
        provider.configured_models[0].capabilities.reasoning_efforts = Some(efforts);

        let plan = AgentProviderProjectionEngine::plan(
            &provider,
            &runtime,
            &binding,
            &descriptor,
            "codex-catalog",
        )
        .unwrap();
        assert_eq!(plan.overlay_files.len(), 2);
        assert_eq!(plan.overlay_files[0].relative_path, "config.toml");
        let config: toml::Value = toml::from_str(&plan.overlay_files[0].content).unwrap();
        assert_eq!(
            config["model_catalog_json"].as_str(),
            Some("vibex-models.json"),
            "Codex only reads a catalogue `config.toml` names"
        );
        assert_eq!(
            plan.preview
                .overlay_files
                .iter()
                .map(|overlay| overlay.relative_path.as_str())
                .collect::<Vec<_>>(),
            ["config.toml", "vibex-models.json"],
            "the preview has to name the file the launch will write"
        );
        assert!(
            plan.preview.targets.iter().any(|target| {
                target.target_kind == ProjectionTargetKind::ManagedOverlay
                    && target.target == "vibex-models.json"
            }),
            "the editor reports the file the control comes from"
        );

        let catalog = &plan.overlay_files[1];
        assert_eq!(catalog.relative_path, "vibex-models.json");
        assert_eq!(catalog.format, "json");
        assert!(!catalog.contains_secret_reference);
        let catalog: serde_json::Value = serde_json::from_str(&catalog.content).unwrap();
        let models = catalog["models"].as_array().expect("a catalogue is a list");
        assert_eq!(models.len(), 1);
        let model = &models[0];
        assert_eq!(model["slug"], "agent-model");
        assert_eq!(model["display_name"], "Matrix Model");
        assert_eq!(model["visibility"], "list");
        assert_eq!(
            model["supported_reasoning_levels"],
            serde_json::json!([
                { "effort": "none", "description": "Turns reasoning off" },
                { "effort": "low", "description": "Fast responses with lighter reasoning" },
                { "effort": "high", "description": "Greater reasoning depth for complex problems" },
            ])
        );
        // The first turn runs before the reader picks anything, so the default
        // has to be a thinking level the Model really offers.
        assert_eq!(model["default_reasoning_level"], "high");
        // An entry without a prompt is not rejected, it is run: the session
        // would lose its developer instructions entirely.
        assert_eq!(
            model["model_messages"]["instructions_template"],
            CODEX_MODEL_INSTRUCTIONS
        );
        assert!(!CODEX_MODEL_INSTRUCTIONS.trim().is_empty());
        // The catalogue replaces the bundled one instead of extending it, so
        // every field Codex deserializes without a default has to be there.
        for key in [
            "slug",
            "display_name",
            "shell_type",
            "visibility",
            "supported_in_api",
            "priority",
            "support_verbosity",
            "truncation_policy",
            "experimental_supported_tools",
            "context_window",
            "max_context_window",
        ] {
            assert!(
                !model[key].is_null(),
                "a projected catalogue entry needs {key}"
            );
        }
    }

    /// A declared context window alone still needs the catalogue.
    ///
    /// Codex answers `model/list` from its bundled catalogue, which carries
    /// the window of its own model ids — `gpt-6-astra` is 272,000 tokens with
    /// `effective_context_window_percent: 95`, so a session reports 258,400.
    /// A Provider Model that declares a window but no thinking depth must not
    /// fall back to that metadata: the declaration is catalogue metadata, not
    /// a reasoning-only concern.
    #[test]
    fn codex_catalog_projects_a_declared_context_window_without_a_thinking_depth() {
        let descriptor = provider_descriptor("codex");
        let (mut provider, runtime, binding) = typed_projection_fixture(&descriptor);
        provider.configured_models[0].capabilities.context_tokens = Some(1_000_000);

        let plan = AgentProviderProjectionEngine::plan(
            &provider,
            &runtime,
            &binding,
            &descriptor,
            "codex-context-catalog",
        )
        .unwrap();
        assert_eq!(
            plan.overlay_files.len(),
            2,
            "a declared context window has to project a catalogue"
        );
        let config: toml::Value = toml::from_str(&plan.overlay_files[0].content).unwrap();
        assert_eq!(
            config["model_catalog_json"].as_str(),
            Some("vibex-models.json"),
            "Codex only reads a catalogue `config.toml` names"
        );
        assert!(
            plan.preview.targets.iter().any(|target| {
                target.field == "contextTokens" && target.target == "vibex-models.json"
            }),
            "the editor reports where the declared window is projected"
        );
        let catalog: serde_json::Value =
            serde_json::from_str(&plan.overlay_files[1].content).unwrap();
        let model = &catalog["models"][0];
        assert_eq!(model["slug"], "agent-model");
        assert_eq!(model["context_window"], 1_000_000);
        assert_eq!(model["max_context_window"], 1_000_000);
        // The catalogue replaces the bundled one; a Model with no declared
        // depth honestly offers none rather than inheriting bundled levels.
        assert_eq!(model["supported_reasoning_levels"], serde_json::json!([]));
        assert!(model.get("default_reasoning_level").is_none());
    }

    /// A catalogue replaces the bundled one, so it cannot omit a Model.
    #[test]
    fn codex_catalog_lists_every_enabled_model_of_the_binding() {
        let descriptor = provider_descriptor("codex");
        let (mut provider, runtime, binding) = typed_projection_fixture(&descriptor);
        let mut efforts = ProviderModelReasoningEfforts::new();
        efforts.insert(ProviderReasoningEffortLevel::Max, Some("max".to_string()));
        provider.configured_models[0].capabilities.reasoning_efforts = Some(efforts);
        provider.configured_models[0].capabilities.context_tokens = Some(1_000_000);
        // A Model that declares nothing is still selectable, and an omitted id
        // would silently fall back to bundled metadata and a bundled prompt.
        provider.configured_models.push(ModelProviderCatalogEntry {
            id: "provider-sibling".to_string(),
            display_name: None,
            enabled: true,
            metadata: Vec::new(),
            capabilities: Default::default(),
        });
        provider.configured_models.push(ModelProviderCatalogEntry {
            id: "provider-retired".to_string(),
            display_name: Some("Retired".to_string()),
            enabled: false,
            metadata: Vec::new(),
            capabilities: Default::default(),
        });
        let mut binding = binding;
        binding.configured_models.push(AgentConfiguredModelBinding {
            id: AgentConfiguredModelBindingId::new(),
            provider_model_id: "provider-sibling".to_string(),
            agent_model_id: "sibling-model".to_string(),
            wire_protocol_id: WIRE_PROTOCOL_OPENAI_RESPONSES.to_string(),
            sdk_adapter_id: None,
            deployment: None,
            enabled: true,
            process_scoped: false,
        });
        binding.configured_models.push(AgentConfiguredModelBinding {
            id: AgentConfiguredModelBindingId::new(),
            provider_model_id: "provider-retired".to_string(),
            agent_model_id: "retired-model".to_string(),
            wire_protocol_id: WIRE_PROTOCOL_OPENAI_RESPONSES.to_string(),
            sdk_adapter_id: None,
            deployment: None,
            enabled: false,
            process_scoped: false,
        });

        let plan = AgentProviderProjectionEngine::plan(
            &provider,
            &runtime,
            &binding,
            &descriptor,
            "codex-catalog",
        )
        .unwrap();
        let catalog: serde_json::Value =
            serde_json::from_str(&plan.overlay_files[1].content).unwrap();
        let models = catalog["models"].as_array().unwrap();
        assert_eq!(
            models
                .iter()
                .map(|model| model["slug"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["agent-model", "sibling-model"],
            "a disabled Model is not offered, and an enabled one cannot be omitted"
        );
        assert_eq!(models[0]["context_window"], 1_000_000);
        assert_eq!(
            models[1]["context_window"], CODEX_DEFAULT_CONTEXT_WINDOW,
            "a Model that declares no window still needs one Codex can read"
        );
        assert_eq!(
            models[1]["supported_reasoning_levels"],
            serde_json::json!([]),
            "a Model with no declared depth offers none; it does not inherit one"
        );
        assert!(models[1].get("default_reasoning_level").is_none());
        assert_eq!(models[1]["display_name"], "sibling-model");
    }

    /// The declaration's own spelling is what reaches the endpoint.
    #[test]
    fn codex_catalog_keeps_the_declared_wire_spelling() {
        let descriptor = provider_descriptor("codex");
        let (mut provider, runtime, binding) = typed_projection_fixture(&descriptor);
        let mut efforts = ProviderModelReasoningEfforts::new();
        efforts.insert(
            ProviderReasoningEffortLevel::High,
            Some("thinking_budget_high".to_string()),
        );
        provider.configured_models[0].capabilities.reasoning_efforts = Some(efforts);

        let plan = AgentProviderProjectionEngine::plan(
            &provider,
            &runtime,
            &binding,
            &descriptor,
            "codex-catalog",
        )
        .unwrap();
        let catalog: serde_json::Value =
            serde_json::from_str(&plan.overlay_files[1].content).unwrap();
        assert_eq!(
            catalog["models"][0]["supported_reasoning_levels"][0]["effort"],
            "thinking_budget_high"
        );
        assert_eq!(
            catalog["models"][0]["default_reasoning_level"],
            "thinking_budget_high"
        );
    }

    /// The catalogue is a private file the launch writes beside `config.toml`.
    #[test]
    fn codex_catalog_materializes_inside_the_private_home() {
        let descriptor = provider_descriptor("codex");
        let (mut provider, runtime, binding) = typed_projection_fixture(&descriptor);
        let mut efforts = ProviderModelReasoningEfforts::new();
        efforts.insert(ProviderReasoningEffortLevel::High, Some("high".to_string()));
        provider.configured_models[0].capabilities.reasoning_efforts = Some(efforts);

        let mut plan = AgentProviderProjectionEngine::plan(
            &provider,
            &runtime,
            &binding,
            &descriptor,
            "codex-catalog-home",
        )
        .unwrap();
        plan.secret_env[0].secret_reference.backend = ProviderSecretBackend::OsKeychain;
        plan.secret_env[0].secret_reference.setup_state = ProviderSecretSetupState::Available;
        let lookup_key = plan.secret_env[0].secret_reference.lookup_key.clone();
        secrets::store_provider_secret(&lookup_key, TYPED_SECRET_SENTINEL).unwrap();
        let dir = tempdir().unwrap();
        let resolved = AgentProviderProjectionEngine::resolve_and_materialize(
            &plan,
            dir.path(),
            "codex-catalog-home",
        )
        .unwrap();
        // `model_catalog_json` is relative to `CODEX_HOME`, so the file has to
        // land in the directory the launch points Codex at.
        assert_eq!(resolved.overlay_files.len(), 2);
        assert_eq!(
            resolved.non_secret_env.get("CODEX_HOME").map(PathBuf::from),
            Some(resolved.overlay_root.clone())
        );
        assert_eq!(
            resolved
                .overlay_files
                .iter()
                .map(|path| path.strip_prefix(&resolved.overlay_root).unwrap())
                .collect::<Vec<_>>(),
            [Path::new("config.toml"), Path::new("vibex-models.json")]
        );
        let catalog = fs::read_to_string(&resolved.overlay_files[1]).unwrap();
        let catalog: serde_json::Value = serde_json::from_str(&catalog).unwrap();
        assert_eq!(catalog["models"][0]["slug"], "agent-model");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for path in &resolved.overlay_files {
                assert_eq!(
                    fs::metadata(path).unwrap().permissions().mode() & 0o777,
                    0o600,
                    "{} must stay private",
                    path.display()
                );
            }
        }
        // Overlay content participates in the fingerprint, so changing a
        // declared level re-materializes the catalogue instead of leaving the
        // previous one behind in the private home.
        let before = resolved.fingerprint.clone();
        provider.configured_models[0].capabilities.reasoning_efforts =
            ProviderModelReasoningEfforts::parse("low, high").unwrap();
        let changed = AgentProviderProjectionEngine::plan(
            &provider,
            &runtime,
            &binding,
            &descriptor,
            "codex-catalog-home",
        )
        .unwrap();
        assert_ne!(changed.fingerprint, before);
        secrets::delete_provider_secret(&lookup_key).unwrap();
    }

    const TYPED_SECRET_LOOKUP: &str = "opaque-typed-projection-secret";
    const TYPED_SECRET_SENTINEL: &str = "typed-projection-secret-must-not-leak";

    #[derive(Debug, Clone, Copy)]
    struct TypedProjectionExpectation {
        agent_id: &'static str,
        base_url_key: Option<&'static str>,
        fixed_base_url: Option<&'static str>,
        secret_env_key: &'static str,
        model_env_key: Option<&'static str>,
        overlay_path: Option<&'static str>,
        overlay_format: Option<&'static str>,
        runtime_home_env_key: Option<&'static str>,
    }

    impl TypedProjectionExpectation {
        /// Secret environment names the Agent derives from the projected route
        /// on top of the descriptor's declared key. The fixture route id is
        /// `matrix-provider`, so the derived spelling is fixed here too.
        fn derived_secret_env_keys(&self) -> &'static [&'static str] {
            match self.agent_id {
                "deepseek-harness" => &["MATRIX_PROVIDER_API_KEY"],
                _ => &[],
            }
        }
    }

    fn typed_projection_expectations() -> [TypedProjectionExpectation; 36] {
        [
            TypedProjectionExpectation {
                agent_id: "aider",
                base_url_key: Some("OPENAI_API_BASE"),
                fixed_base_url: None,
                secret_env_key: "OPENAI_API_KEY",
                model_env_key: Some("AIDER_MODEL"),
                overlay_path: None,
                overlay_format: None,
                runtime_home_env_key: None,
            },
            TypedProjectionExpectation {
                agent_id: "antigravity",
                base_url_key: Some("GOOGLE_GEMINI_BASE_URL"),
                fixed_base_url: None,
                secret_env_key: "GEMINI_API_KEY",
                model_env_key: None,
                overlay_path: None,
                overlay_format: None,
                runtime_home_env_key: Some("GEMINI_HOME"),
            },
            TypedProjectionExpectation {
                agent_id: "copilot",
                base_url_key: Some("COPILOT_PROVIDER_BASE_URL"),
                fixed_base_url: None,
                secret_env_key: "COPILOT_PROVIDER_API_KEY",
                model_env_key: Some("COPILOT_MODEL"),
                overlay_path: None,
                overlay_format: None,
                runtime_home_env_key: Some("COPILOT_HOME"),
            },
            TypedProjectionExpectation {
                agent_id: "cline",
                // The endpoint reaches Cline only through its provider store:
                // `openai-native` (the old provider for a Responses Model)
                // ignores a base URL entirely and always posts to
                // api.openai.com.
                base_url_key: None,
                fixed_base_url: None,
                secret_env_key: "CLINE_API_KEY",
                model_env_key: None,
                overlay_path: Some("settings/providers.json"),
                overlay_format: Some("json"),
                runtime_home_env_key: Some("CLINE_DATA_DIR"),
            },
            TypedProjectionExpectation {
                agent_id: "codebuddy-code",
                base_url_key: Some("CODEBUDDY_BASE_URL"),
                fixed_base_url: None,
                secret_env_key: "CODEBUDDY_API_KEY",
                model_env_key: Some("CODEBUDDY_MODEL"),
                overlay_path: None,
                overlay_format: None,
                runtime_home_env_key: None,
            },
            TypedProjectionExpectation {
                agent_id: "codewhale",
                base_url_key: Some("CODEWHALE_BASE_URL"),
                fixed_base_url: None,
                secret_env_key: "OPENAI_API_KEY",
                model_env_key: Some("CODEWHALE_MODEL"),
                overlay_path: None,
                overlay_format: None,
                runtime_home_env_key: Some("CODEWHALE_HOME"),
            },
            TypedProjectionExpectation {
                agent_id: "crow-cli",
                base_url_key: None,
                fixed_base_url: None,
                secret_env_key: "VIBEX_CROW_API_KEY",
                model_env_key: None,
                overlay_path: Some("config.yaml"),
                overlay_format: Some("yaml"),
                runtime_home_env_key: None,
            },
            TypedProjectionExpectation {
                agent_id: "deepseek-harness",
                base_url_key: None,
                fixed_base_url: None,
                secret_env_key: "DEEPSEEK_API_KEY",
                model_env_key: None,
                overlay_path: Some("settings.yaml"),
                overlay_format: Some("yaml"),
                runtime_home_env_key: Some("DSH_HOME"),
            },
            TypedProjectionExpectation {
                agent_id: "dirac",
                base_url_key: None,
                fixed_base_url: None,
                secret_env_key: "OPENAI_API_KEY",
                model_env_key: None,
                overlay_path: Some("data/globalState.json"),
                overlay_format: Some("json"),
                runtime_home_env_key: Some("DIRAC_DIR"),
            },
            TypedProjectionExpectation {
                agent_id: "factory-droid",
                base_url_key: None,
                fixed_base_url: None,
                secret_env_key: "VIBEX_FACTORY_DROID_API_KEY",
                model_env_key: None,
                overlay_path: Some("settings.json"),
                overlay_format: Some("json"),
                runtime_home_env_key: Some("FACTORY_HOME_OVERRIDE"),
            },
            TypedProjectionExpectation {
                agent_id: "gemini",
                base_url_key: Some("GOOGLE_GEMINI_BASE_URL"),
                fixed_base_url: None,
                secret_env_key: "GEMINI_API_KEY",
                model_env_key: Some("GEMINI_MODEL"),
                overlay_path: None,
                overlay_format: None,
                runtime_home_env_key: Some("GEMINI_HOME"),
            },
            TypedProjectionExpectation {
                agent_id: "glm-acp-agent",
                base_url_key: Some("ACP_GLM_BASE_URL"),
                fixed_base_url: None,
                secret_env_key: "Z_AI_API_KEY",
                model_env_key: Some("ACP_GLM_MODEL"),
                overlay_path: None,
                overlay_format: None,
                runtime_home_env_key: None,
            },
            TypedProjectionExpectation {
                agent_id: "goose",
                base_url_key: None,
                fixed_base_url: None,
                secret_env_key: "VIBEX_GOOSE_API_KEY",
                model_env_key: None,
                overlay_path: Some("config/custom_providers/vibex.json"),
                overlay_format: Some("json"),
                runtime_home_env_key: Some("GOOSE_PATH_ROOT"),
            },
            TypedProjectionExpectation {
                agent_id: "grok",
                base_url_key: None,
                fixed_base_url: None,
                secret_env_key: "VIBEX_GROK_API_KEY",
                model_env_key: None,
                overlay_path: Some("config.toml"),
                overlay_format: Some("toml"),
                runtime_home_env_key: Some("GROK_HOME"),
            },
            TypedProjectionExpectation {
                agent_id: "hermes",
                base_url_key: None,
                fixed_base_url: None,
                secret_env_key: "VIBEX_HERMES_API_KEY",
                model_env_key: None,
                overlay_path: Some("config.yaml"),
                overlay_format: Some("yaml"),
                runtime_home_env_key: Some("HERMES_HOME"),
            },
            TypedProjectionExpectation {
                agent_id: "jcode",
                base_url_key: None,
                fixed_base_url: None,
                secret_env_key: "VIBEX_JCODE_API_KEY",
                model_env_key: None,
                overlay_path: Some("config.toml"),
                overlay_format: Some("toml"),
                runtime_home_env_key: Some("JCODE_HOME"),
            },
            TypedProjectionExpectation {
                agent_id: "kilo",
                base_url_key: None,
                fixed_base_url: None,
                secret_env_key: "VIBEX_KILO_API_KEY",
                model_env_key: None,
                overlay_path: Some("kilo.json"),
                overlay_format: Some("json"),
                runtime_home_env_key: None,
            },
            TypedProjectionExpectation {
                agent_id: "kimi",
                base_url_key: None,
                fixed_base_url: None,
                secret_env_key: "VIBEX_KIMI_API_KEY",
                model_env_key: None,
                overlay_path: Some("config.toml"),
                overlay_format: Some("toml"),
                runtime_home_env_key: Some("KIMI_CODE_HOME"),
            },
            TypedProjectionExpectation {
                agent_id: "mistral-vibe",
                base_url_key: None,
                fixed_base_url: None,
                secret_env_key: "VIBEX_MISTRAL_VIBE_API_KEY",
                model_env_key: None,
                overlay_path: Some("config.toml"),
                overlay_format: Some("toml"),
                runtime_home_env_key: Some("VIBE_HOME"),
            },
            TypedProjectionExpectation {
                agent_id: "poolside",
                base_url_key: Some("POOLSIDE_STANDALONE_BASE_URL"),
                fixed_base_url: None,
                secret_env_key: "POOLSIDE_API_KEY",
                model_env_key: Some("POOLSIDE_STANDALONE_MODEL"),
                overlay_path: None,
                overlay_format: None,
                runtime_home_env_key: None,
            },
            TypedProjectionExpectation {
                agent_id: "pi",
                base_url_key: None,
                fixed_base_url: None,
                secret_env_key: "VIBEX_PI_API_KEY",
                model_env_key: None,
                overlay_path: Some("models.json"),
                overlay_format: Some("json"),
                runtime_home_env_key: Some("PI_CODING_AGENT_DIR"),
            },
            TypedProjectionExpectation {
                agent_id: "qwen-code",
                base_url_key: None,
                fixed_base_url: None,
                secret_env_key: "VIBEX_QWEN_CODE_API_KEY",
                model_env_key: None,
                overlay_path: Some("settings.json"),
                overlay_format: Some("json"),
                runtime_home_env_key: Some("QWEN_HOME"),
            },
            TypedProjectionExpectation {
                agent_id: "stakpak",
                base_url_key: None,
                fixed_base_url: None,
                secret_env_key: "OPENAI_API_KEY",
                model_env_key: None,
                overlay_path: Some("stakpak.toml"),
                overlay_format: Some("toml"),
                runtime_home_env_key: None,
            },
            TypedProjectionExpectation {
                agent_id: "vtcode",
                base_url_key: None,
                fixed_base_url: None,
                secret_env_key: "VIBEX_VTCODE_API_KEY",
                model_env_key: None,
                overlay_path: Some("vtcode.toml"),
                overlay_format: Some("toml"),
                runtime_home_env_key: Some("VTCODE_CONFIG_PATH"),
            },
            TypedProjectionExpectation {
                agent_id: "autodev",
                base_url_key: Some("OPENAI_BASE_URL"),
                fixed_base_url: None,
                secret_env_key: "OPENAI_API_KEY",
                model_env_key: Some("AUTODEV_MODEL"),
                overlay_path: None,
                overlay_format: None,
                runtime_home_env_key: None,
            },
            TypedProjectionExpectation {
                agent_id: "cagent",
                base_url_key: Some("OPENAI_BASE_URL"),
                fixed_base_url: None,
                secret_env_key: "OPENAI_API_KEY",
                model_env_key: Some("DOCKER_AGENT_MODEL"),
                overlay_path: None,
                overlay_format: None,
                runtime_home_env_key: None,
            },
            TypedProjectionExpectation {
                agent_id: "command-code",
                base_url_key: Some("OPENAI_BASE_URL"),
                fixed_base_url: None,
                secret_env_key: "OPENAI_API_KEY",
                model_env_key: Some("COMMAND_CODE_MODEL"),
                overlay_path: None,
                overlay_format: None,
                runtime_home_env_key: None,
            },
            TypedProjectionExpectation {
                agent_id: "crush",
                base_url_key: Some("OPENAI_BASE_URL"),
                fixed_base_url: None,
                secret_env_key: "OPENAI_API_KEY",
                model_env_key: Some("CRUSH_MODEL"),
                overlay_path: None,
                overlay_format: None,
                runtime_home_env_key: None,
            },
            TypedProjectionExpectation {
                agent_id: "fast-agent",
                base_url_key: Some("GENERIC_BASE_URL"),
                fixed_base_url: None,
                secret_env_key: "GENERIC_API_KEY",
                model_env_key: Some("FAST_AGENT_MODEL"),
                overlay_path: None,
                overlay_format: None,
                runtime_home_env_key: None,
            },
            TypedProjectionExpectation {
                agent_id: "kimchi",
                base_url_key: None,
                fixed_base_url: None,
                secret_env_key: "VIBEX_KIMCHI_API_KEY",
                model_env_key: None,
                overlay_path: Some("models.json"),
                overlay_format: Some("json"),
                runtime_home_env_key: Some("KIMCHI_CODING_AGENT_DIR"),
            },
            TypedProjectionExpectation {
                agent_id: "muse-code",
                base_url_key: Some("META_API_BASE_URL"),
                fixed_base_url: None,
                secret_env_key: "META_API_KEY",
                model_env_key: Some("MUSE_MODEL"),
                overlay_path: None,
                overlay_format: None,
                runtime_home_env_key: None,
            },
            TypedProjectionExpectation {
                agent_id: "omp",
                base_url_key: None,
                fixed_base_url: None,
                secret_env_key: "VIBEX_OMP_API_KEY",
                model_env_key: None,
                overlay_path: Some("models.json"),
                overlay_format: Some("json"),
                runtime_home_env_key: Some("OMP_CONFIG_DIR"),
            },
            TypedProjectionExpectation {
                agent_id: "openclaw",
                base_url_key: Some("OPENAI_BASE_URL"),
                fixed_base_url: None,
                secret_env_key: "OPENAI_API_KEY",
                model_env_key: Some("OPENCLAW_MODEL"),
                overlay_path: None,
                overlay_format: None,
                runtime_home_env_key: Some("OPENCLAW_HOME"),
            },
            TypedProjectionExpectation {
                agent_id: "openhands",
                base_url_key: Some("LLM_BASE_URL"),
                fixed_base_url: None,
                secret_env_key: "LLM_API_KEY",
                model_env_key: Some("LLM_MODEL"),
                overlay_path: None,
                overlay_format: None,
                runtime_home_env_key: Some("OPENHANDS_HOME"),
            },
            TypedProjectionExpectation {
                agent_id: "sigit",
                base_url_key: Some("OPENAI_BASE_URL"),
                fixed_base_url: None,
                secret_env_key: "OPENAI_API_KEY",
                model_env_key: Some("SIGIT_MODEL"),
                overlay_path: None,
                overlay_format: None,
                runtime_home_env_key: None,
            },
            TypedProjectionExpectation {
                agent_id: "trae",
                base_url_key: None,
                fixed_base_url: None,
                secret_env_key: "VIBEX_TRAE_API_KEY",
                model_env_key: None,
                overlay_path: Some("config.toml"),
                overlay_format: Some("toml"),
                runtime_home_env_key: Some("TRAE_HOME"),
            },
        ]
    }

    fn typed_projection_fixture(
        descriptor: &AgentProviderProjectionDescriptor,
    ) -> (
        ModelProviderProfile,
        AgentRuntimeProfile,
        AgentModelProviderBinding,
    ) {
        let now = 1;
        let provider_id = ModelProviderProfileId::new();
        let runtime_id = AgentRuntimeProfileId::new();
        let credential_id = RequestId::new();
        let interface = descriptor
            .model_interfaces
            .first()
            .expect("typed projector has a model interface");
        let provider = ModelProviderProfile {
            id: provider_id.clone(),
            legacy_provider_profile_id: None,
            display_name: "Matrix Provider".to_string(),
            vendor_hint: Some("matrix-provider".to_string()),
            endpoints: vec![ModelProviderEndpoint {
                id: "api".to_string(),
                kind: ModelProviderEndpointKind::Api,
                url: "https://provider.example.invalid/v1/".to_string(),
                wire_protocol_id: None,
            }],
            proxy_policy: ModelProviderProxyPolicy::InheritSystem,
            credentials: vec![ModelProviderCredentialReference {
                id: credential_id.clone(),
                display_name: "Matrix API key".to_string(),
                masked_hint: String::new(),
                status: AgentCredentialStatus::Referenced,
                credential: AgentCredential::ApiKey {
                    secret: vibex_core::ProjectionSecretReference {
                        id: credential_id,
                        backend: ProviderSecretBackend::Placeholder,
                        setup_state: ProviderSecretSetupState::Missing,
                        lookup_key: TYPED_SECRET_LOOKUP.to_string(),
                        redacted_hint: "configured".to_string(),
                        revision: 7,
                        legacy_secret_reference_id: None,
                    },
                    target_hint: Some(interface.wire_protocol_id.clone()),
                },
                revision: 1,

                models: Vec::new(),
                proxy_url: None,
            }],
            configured_models: vec![ModelProviderCatalogEntry {
                id: "provider-model".to_string(),
                display_name: Some("Matrix Model".to_string()),
                enabled: true,
                metadata: Vec::new(),
                capabilities: Default::default(),
            }],
            default_model_id: Some("provider-model".to_string()),
            headers: Vec::new(),
            metadata: Default::default(),
            status: ModelProviderProfileStatus::Enabled,
            revision: 1,
            created_at_ms: now,
            updated_at_ms: now,
            deleted_at_ms: None,
        };
        let runtime = AgentRuntimeProfile {
            id: runtime_id.clone(),
            legacy_provider_profile_id: None,
            version_identity: AgentRuntimeVersionIdentity {
                route: descriptor.route.clone(),
                adapter_version: Some("1.0.0".to_string()),
                agent_version: Some("1.0.0".to_string()),
                runtime_dependencies: BTreeMap::new(),
                source: AgentVersionSource::Detected,
            },
            command: format!("/managed/{}", descriptor.route.agent_id),
            args: vec!["acp".to_string()],
            safe_env_references: Vec::new(),
            cwd_template: Some("{workspaceRoot}".to_string()),
            process_strategy: AcpProcessStrategy::PerSession,
            runtime_home_strategy: descriptor.runtime_home_strategy.clone(),
            host_capabilities: AgentHostCapabilities::default(),
            resource_policy: AgentRuntimeResourcePolicy {
                sandbox: ProviderSandboxDefaults::workspace_write_ask_on_risk(),
                network: ProviderNetworkDefaults::local_default(),
                permissions: ProviderPermissionDefaults::ask_on_risk(),
            },
            models: Vec::new(),
            modes: Vec::new(),
            features: Vec::new(),
            disabled_tools: Vec::new(),
            revision: 1,
            created_at_ms: now,
            updated_at_ms: now,
            deleted_at_ms: None,
        };
        let binding = AgentModelProviderBinding {
            id: vibex_core::AgentModelProviderBindingId::new(),
            legacy_provider_profile_id: None,
            agent_id: descriptor.route.agent_id.clone(),
            runtime_profile_id: runtime_id,
            model_provider_profile_id: Some(provider_id),
            projection_descriptor_id: descriptor.id.clone(),
            projection_overrides: AgentProviderProjectionOverrides::default(),
            configured_models: vec![AgentConfiguredModelBinding {
                id: AgentConfiguredModelBindingId::new(),
                provider_model_id: "provider-model".to_string(),
                agent_model_id: "agent-model".to_string(),
                wire_protocol_id: interface.wire_protocol_id.clone(),
                sdk_adapter_id: interface.sdk_adapter_id.clone(),
                deployment: None,
                enabled: true,
                process_scoped: interface.process_scoped,
            }],
            projection_fingerprint: None,
            status: AgentModelProviderBindingStatus::Ready,
            verification: ProjectionVerificationState {
                state: descriptor.evidence.state,
                descriptor_version: descriptor.descriptor_version.clone(),
                source_evidence_reference: descriptor.evidence.source_reference.clone(),
                runtime_evidence_reference: descriptor.evidence.runtime_reference.clone(),
                verified_at_ms: None,
            },
            revision: 1,
            created_at_ms: now,
            updated_at_ms: now,
            deleted_at_ms: None,
            account_alias: None,
            reasoning_effort: None,
            provider_options: vibex_core::ProviderOptions::empty(),
        };
        (provider, runtime, binding)
    }

    fn assert_overlay_schema(agent_id: &str, overlay: &ManagedProjectionOverlay) {
        match overlay.format.as_str() {
            "json" => {
                let value: serde_json::Value = serde_json::from_str(&overlay.content).unwrap();
                assert!(
                    value.is_object(),
                    "{agent_id} JSON overlay must be an object"
                );
            }
            "toml" => {
                let value: toml::Value = toml::from_str(&overlay.content).unwrap();
                assert!(value.is_table(), "{agent_id} TOML overlay must be a table");
            }
            "yaml" => {
                let value: serde_yaml::Value = serde_yaml::from_str(&overlay.content).unwrap();
                assert!(
                    value.is_mapping(),
                    "{agent_id} YAML overlay must be a mapping"
                );
            }
            format => panic!("unexpected typed overlay format {format}"),
        }
        assert!(!overlay.content.contains(TYPED_SECRET_LOOKUP));
        assert!(!overlay.content.contains(TYPED_SECRET_SENTINEL));
    }

    fn assert_typed_overlay_contract(agent_id: &str, overlay: &ManagedProjectionOverlay) {
        const ENDPOINT: &str = "https://provider.example.invalid/v1/";
        match agent_id {
            "crow-cli" => {
                let value: serde_yaml::Value = serde_yaml::from_str(&overlay.content).unwrap();
                assert_eq!(value["providers"]["matrix-provider"]["base_url"], ENDPOINT);
                assert_eq!(
                    value["providers"]["matrix-provider"]["api_key"],
                    "${VIBEX_CROW_API_KEY}"
                );
                assert_eq!(
                    value["models"]["agent-model"]["provider"],
                    "matrix-provider"
                );
                assert_eq!(value["models"]["agent-model"]["model"], "agent-model");
            }
            "dirac" => {
                let value: serde_json::Value = serde_json::from_str(&overlay.content).unwrap();
                assert_eq!(value["actModeApiProvider"], "openai");
                assert_eq!(value["planModeApiProvider"], "openai");
                assert_eq!(value["openAiBaseUrl"], ENDPOINT);
                assert_eq!(value["actModeOpenAiModelId"], "agent-model");
                assert_eq!(value["planModeOpenAiModelId"], "agent-model");
            }
            "factory-droid" => {
                let value: serde_json::Value = serde_json::from_str(&overlay.content).unwrap();
                let custom = &value["customModels"][0];
                assert_eq!(custom["id"], "vibex-matrix-provider-agent-model");
                assert_eq!(custom["model"], "agent-model");
                assert_eq!(custom["baseUrl"], ENDPOINT);
                assert_eq!(custom["provider"], "openai");
                assert_eq!(custom["apiKey"], "${VIBEX_FACTORY_DROID_API_KEY}");
                assert_eq!(value["model"], "custom:vibex-matrix-provider-agent-model");
                assert!(custom.get("name").is_none());
                assert!(custom.get("protocol").is_none());
                assert!(value.get("defaultModel").is_none());
            }
            "goose" => {
                let value: serde_json::Value = serde_json::from_str(&overlay.content).unwrap();
                assert_eq!(value["name"], "matrix-provider");
                assert_eq!(value["engine"], "openai");
                assert_eq!(value["api_key_env"], "VIBEX_GOOSE_API_KEY");
                assert_eq!(value["base_url"], ENDPOINT);
                assert_eq!(value["models"][0]["name"], "agent-model");
            }
            "grok" => {
                let value: toml::Value = toml::from_str(&overlay.content).unwrap();
                let model = &value["model"]["agent-model"];
                assert_eq!(value["models"]["default"].as_str(), Some("agent-model"));
                assert_eq!(model["model"].as_str(), Some("agent-model"));
                assert_eq!(model["base_url"].as_str(), Some(ENDPOINT));
                assert_eq!(model["env_key"].as_str(), Some("VIBEX_GROK_API_KEY"));
                // grok defaults to `chat_completions`; the overlay must follow
                // the Model's declared protocol instead of pinning `responses`.
                assert_eq!(model["api_backend"].as_str(), Some("chat_completions"));
                assert!(model.get("auth_scheme").is_none());
            }
            "hermes" => {
                let value: serde_yaml::Value = serde_yaml::from_str(&overlay.content).unwrap();
                let provider = &value["custom_providers"][0];
                assert_eq!(provider["base_url"], ENDPOINT);
                assert_eq!(provider["name"], "matrix-provider");
                assert_eq!(
                    provider["api_key"],
                    overlay_secret_placeholder("VIBEX_HERMES_API_KEY")
                );
                assert_eq!(provider["api_mode"], "chat_completions");
                assert_eq!(provider["models"]["agent-model"]["context_length"], 128000);
                assert_eq!(value["model"]["provider"], "matrix-provider");
                assert_eq!(value["model"]["default"], "agent-model");
                assert!(value.get("providers").is_none());
            }
            "jcode" => {
                let value: toml::Value = toml::from_str(&overlay.content).unwrap();
                assert_eq!(
                    value["provider"]["default_provider"].as_str(),
                    Some("vibex")
                );
                assert_eq!(
                    value["provider"]["default_model"].as_str(),
                    Some("agent-model")
                );
                let provider = &value["providers"]["vibex"];
                assert_eq!(provider["type"].as_str(), Some("openai-compatible"));
                assert_eq!(
                    provider["base_url"].as_str(),
                    Some(ENDPOINT.trim_end_matches('/'))
                );
                assert_eq!(
                    provider["api_key_env"].as_str(),
                    Some("VIBEX_JCODE_API_KEY")
                );
                assert_eq!(provider["auth"].as_str(), Some("bearer"));
                assert_eq!(provider["default_model"].as_str(), Some("agent-model"));
                assert_eq!(provider["model_catalog"].as_bool(), Some(false));
                assert_eq!(provider["models"][0]["id"].as_str(), Some("agent-model"));
            }
            "kilo" => {
                let value: serde_json::Value = serde_json::from_str(&overlay.content).unwrap();
                let provider = &value["provider"]["matrix-provider"];
                assert_eq!(provider["options"]["baseURL"], ENDPOINT);
                assert_eq!(provider["options"]["apiKey"], "{env:VIBEX_KILO_API_KEY}");
                assert_eq!(provider["models"]["agent-model"]["name"], "agent-model");
                assert_eq!(
                    provider["models"]["agent-model"]["provider"]["npm"],
                    "@ai-sdk/openai-compatible"
                );
                assert_eq!(
                    provider["models"]["agent-model"]["provider"]["api"],
                    ENDPOINT
                );
                assert_eq!(value["model"], "matrix-provider/agent-model");
                assert!(value.get("providers").is_none());
            }
            "mistral-vibe" => {
                let value: toml::Value = toml::from_str(&overlay.content).unwrap();
                assert_eq!(value["active_model"].as_str(), Some("agent-model"));
                assert_eq!(
                    value["providers"][0]["name"].as_str(),
                    Some("matrix-provider")
                );
                assert_eq!(value["providers"][0]["api_base"].as_str(), Some(ENDPOINT));
                assert_eq!(
                    value["providers"][0]["api_key_env_var"].as_str(),
                    Some("VIBEX_MISTRAL_VIBE_API_KEY")
                );
                assert_eq!(value["providers"][0]["api_style"].as_str(), Some("openai"));
                assert_eq!(
                    value["models"][0]["provider"].as_str(),
                    Some("matrix-provider")
                );
            }
            "pi" => {
                let value: serde_json::Value = serde_json::from_str(&overlay.content).unwrap();
                let provider = &value["providers"]["matrix-provider"];
                assert_eq!(provider["baseUrl"], ENDPOINT);
                assert_eq!(provider["apiKey"], "$VIBEX_PI_API_KEY");
                assert_eq!(provider["api"], "openai-completions");
                let model = &provider["models"][0];
                assert_eq!(model["id"], "agent-model");
                assert_eq!(model["reasoning"], false);
                assert_eq!(model["input"], serde_json::json!(["text"]));
                assert_eq!(model["contextWindow"], 128000);
                assert_eq!(model["maxTokens"], 16384);
                assert_eq!(
                    model["cost"],
                    serde_json::json!({
                        "input": 0,
                        "output": 0,
                        "cacheRead": 0,
                        "cacheWrite": 0,
                    })
                );
                assert!(model.get("api").is_none());
                assert!(model.get("provider").is_none());
                assert!(model.get("baseUrl").is_none());
                assert!(value.get("defaultModel").is_none());
            }
            "qwen-code" => {
                let value: serde_json::Value = serde_json::from_str(&overlay.content).unwrap();
                let model = &value["modelProviders"]["openai"][0];
                assert_eq!(model["id"], "agent-model");
                assert_eq!(model["name"], "agent-model");
                assert_eq!(model["baseUrl"], ENDPOINT);
                assert_eq!(model["envKey"], "VIBEX_QWEN_CODE_API_KEY");
                assert_eq!(value["security"]["auth"]["selectedType"], "openai");
                assert_eq!(value["model"]["name"], "agent-model");
                assert!(model.get("model").is_none());
                assert!(value["security"]["auth"].get("apiKey").is_none());
            }
            "stakpak" => {
                assert!(!overlay.contains_secret_reference);
                let value: toml::Value = toml::from_str(&overlay.content).unwrap();
                let profile = &value["profiles"]["vibex"];
                assert_eq!(profile["provider"].as_str(), Some("local"));
                assert_eq!(profile["model"].as_str(), Some("openai/agent-model"));
                assert_eq!(
                    profile["providers"]["openai"]["type"].as_str(),
                    Some("openai")
                );
                assert_eq!(
                    profile["providers"]["openai"]["api_endpoint"].as_str(),
                    Some(ENDPOINT)
                );
                assert!(profile["providers"]["openai"].get("api_key").is_none());
            }
            "vtcode" => {
                let value: toml::Value = toml::from_str(&overlay.content).unwrap();
                assert_eq!(
                    value["agent"]["provider"].as_str(),
                    Some("vibex-matrix-provider")
                );
                assert_eq!(
                    value["agent"]["default_model"].as_str(),
                    Some("agent-model")
                );
                let provider = &value["custom_providers"][0];
                assert_eq!(provider["name"].as_str(), Some("vibex-matrix-provider"));
                assert_eq!(provider["base_url"].as_str(), Some(ENDPOINT));
                assert_eq!(provider["model"].as_str(), Some("agent-model"));
                assert_eq!(
                    provider["api_key_env"].as_str(),
                    Some("VIBEX_VTCODE_API_KEY")
                );
            }
            "kimchi" | "omp" => {
                let value: serde_json::Value = serde_json::from_str(&overlay.content).unwrap();
                let provider = &value["providers"]["matrix-provider"];
                assert_eq!(provider["baseUrl"], ENDPOINT);
                assert_eq!(
                    provider["apiKey"],
                    if agent_id == "kimchi" {
                        "$VIBEX_KIMCHI_API_KEY"
                    } else {
                        "$VIBEX_OMP_API_KEY"
                    }
                );
                assert_eq!(provider["models"][0]["id"], "agent-model");
            }
            "trae" => {
                let value: toml::Value = toml::from_str(&overlay.content).unwrap();
                assert_eq!(
                    value["models"][0]["open_ai"]["model"].as_str(),
                    Some("agent-model")
                );
                assert_eq!(
                    value["models"][0]["open_ai"]["api_key"].as_str(),
                    Some("${VIBEX_TRAE_API_KEY}")
                );
            }
            _ => {}
        }
    }

    /// A gateway binding launches with its local placeholder, not a stored Key.
    ///
    /// The hidden gateway Profile keeps no credential on purpose: it forwards to
    /// upstreams with the Key it selects, so a local Secret would be one nothing
    /// reads. Resolving it as if it were a real Provider rejected every
    /// gateway-backed session with `agent_projection_secret_missing`, which is
    /// what launching a route through the gateway did.
    #[test]
    fn a_gateway_binding_materializes_its_local_placeholder_secret() {
        let descriptors = vibex_core::catalog_projection_descriptors().unwrap();
        let descriptor = descriptors
            .iter()
            .find(|descriptor| descriptor.route.agent_id.as_str() == "kimi")
            .expect("kimi has a projection descriptor");
        let (provider, runtime, mut binding) = typed_projection_fixture(descriptor);
        // A gateway binding carries the role marker; an ordinary Provider's does
        // not, and that difference is the whole check.
        binding.provider_options = crate::ProviderOptions {
            schema_version: 1,
            entries: vec![
                vibex_core::ProviderBindingMetadata {
                    key: crate::GATEWAY_PROFILE_ROLE_OPTION_KEY.to_string(),
                    value: crate::GATEWAY_PROFILE_ROLE.to_string(),
                },
                vibex_core::ProviderBindingMetadata {
                    key: "modelGateway".to_string(),
                    value: "true".to_string(),
                },
            ],
        };
        // The stored credential stays missing, exactly as the gateway writes it.
        let plan = AgentProviderProjectionEngine::plan(
            &provider,
            &runtime,
            &binding,
            descriptor,
            "gateway-projection",
        )
        .unwrap();
        let expected_token = vibex_core::gateway_agent_token(binding.agent_id.as_str());
        assert_eq!(
            plan.local_placeholder_secret.as_deref(),
            Some(expected_token.as_str()),
            "the plan names the Agent instead of resolving a stored Secret"
        );
        assert!(
            plan.secret_env.iter().all(|entry| {
                entry.secret_reference.setup_state == ProviderSecretSetupState::Missing
            }),
            "the fixture really has no stored Secret, so the launch would fail without the placeholder"
        );

        let temp = tempdir().unwrap();
        let resolved = AgentProviderProjectionEngine::resolve_and_materialize(
            &plan,
            temp.path(),
            "gateway-projection",
        )
        .expect("a gateway launch resolves its placeholder instead of a Key");
        let injected = resolved
            .secret_env
            .iter()
            .find(|entry| entry.value.0 == expected_token)
            .expect("the Agent sends its named local token")
            .value
            .0
            .clone();
        // An Agent rejects a credential it cannot put in an HTTP header before
        // it ever reaches the gateway, so the placeholder has to be legal even
        // though nothing interprets it. DeepSeek Harness allows printable ASCII
        // only, which is the narrowest rule among the routed Agents.
        assert!(
            injected
                .chars()
                .all(|character| character.is_ascii_graphic()),
            "the injected placeholder must survive credential validation: {injected:?}"
        );
        assert_ne!(
            injected,
            crate::GATEWAY_LOCAL_KEY_HINT,
            "the display hint contains a space, which no Agent accepts as a Key"
        );
        assert!(
            vibex_core::gateway_agent_from_token(&injected).is_some(),
            "the gateway can attribute the injected token to an Agent"
        );
    }

    /// An ordinary Provider with no Key still fails loudly.
    #[test]
    fn a_provider_without_a_credential_still_reports_the_missing_secret() {
        let descriptors = vibex_core::catalog_projection_descriptors().unwrap();
        let descriptor = descriptors
            .iter()
            .find(|descriptor| descriptor.route.agent_id.as_str() == "kimi")
            .expect("kimi has a projection descriptor");
        let (provider, runtime, binding) = typed_projection_fixture(descriptor);
        let plan = AgentProviderProjectionEngine::plan(
            &provider,
            &runtime,
            &binding,
            descriptor,
            "plain-projection",
        )
        .unwrap();
        assert!(
            plan.local_placeholder_secret.is_none(),
            "only a gateway binding gets the placeholder"
        );
        let temp = tempdir().unwrap();
        let error = AgentProviderProjectionEngine::resolve_and_materialize(
            &plan,
            temp.path(),
            "plain-projection",
        )
        .unwrap_err();
        assert_eq!(error.code, "agent_projection_secret_missing");
    }

    #[test]
    fn kimi_projection_materializes_a_private_provider_config_and_auth_compatibility_token() {
        let descriptors = vibex_core::catalog_projection_descriptors().unwrap();
        let descriptor = descriptors
            .iter()
            .find(|descriptor| descriptor.route.agent_id.as_str() == "kimi")
            .unwrap();
        let (provider, runtime, binding) = typed_projection_fixture(descriptor);
        let mut plan = AgentProviderProjectionEngine::plan(
            &provider,
            &runtime,
            &binding,
            descriptor,
            "kimi-projection",
        )
        .unwrap();
        plan.secret_env[0].secret_reference.backend = ProviderSecretBackend::OsKeychain;
        plan.secret_env[0].secret_reference.setup_state = ProviderSecretSetupState::Available;
        assert_eq!(plan.overlay_files.len(), 2);
        assert_eq!(plan.overlay_files[0].relative_path, "config.toml");
        assert_eq!(
            plan.overlay_files[1].relative_path,
            "credentials/kimi-code.json"
        );
        let temp = tempdir().unwrap();
        let secret = plan.secret_env[0].secret_reference.clone();
        let lookup_key = secret.lookup_key.clone();
        secrets::store_provider_secret(&lookup_key, TYPED_SECRET_SENTINEL).unwrap();
        let resolved = AgentProviderProjectionEngine::resolve_and_materialize(
            &plan,
            temp.path(),
            "kimi-projection",
        )
        .unwrap();
        let config = fs::read_to_string(&resolved.overlay_files[0]).unwrap();
        let config: toml::Value = toml::from_str(&config).unwrap();
        assert_eq!(config["default_model"].as_str(), Some("agent-model"));
        assert_eq!(
            config["providers"]["vibex"]["type"].as_str(),
            Some("openai")
        );
        assert_eq!(
            config["providers"]["vibex"]["base_url"].as_str(),
            Some("https://provider.example.invalid/v1/")
        );
        assert_eq!(
            config["providers"]["vibex"]["api_key"].as_str(),
            Some(TYPED_SECRET_SENTINEL)
        );
        // Kimi Code CLI requires `provider`, `model` and `max_context_size` on
        // every declared Model and drops the entry when the provider type is
        // outside its accepted set, so the projection has to name all of them.
        assert_eq!(
            config["models"]["agent-model"]["provider"].as_str(),
            Some("vibex")
        );
        assert_eq!(
            config["models"]["agent-model"]["model"].as_str(),
            Some("agent-model")
        );
        assert!(
            config["models"]["agent-model"]["max_context_size"].is_integer(),
            "the successor CLI requires a declared context size"
        );
        let auth = fs::read_to_string(&resolved.overlay_files[1]).unwrap();
        let auth: serde_json::Value = serde_json::from_str(&auth).unwrap();
        assert_eq!(auth["access_token"], TYPED_SECRET_SENTINEL);
        assert_eq!(auth["expires_at"], 0);
        assert_eq!(
            resolved
                .non_secret_env
                .get("KIMI_CODE_HOME")
                .map(PathBuf::from),
            Some(resolved.overlay_root.clone())
        );
        secrets::delete_provider_secret(&lookup_key).unwrap();
    }

    #[test]
    fn all_typed_catalog_projectors_map_provider_env_secret_model_and_private_state() {
        let descriptors = vibex_core::catalog_projection_descriptors().unwrap();
        let expectations = typed_projection_expectations();
        assert_eq!(expectations.len(), 36);
        // Every catalog Agent that owns an automatic projector must be covered
        // here, so a new Agent cannot silently ship without assertions.
        let covered = expectations
            .iter()
            .map(|expectation| expectation.agent_id)
            .collect::<BTreeSet<_>>();
        let projecting = descriptors
            .iter()
            .filter(|descriptor| {
                matches!(
                    descriptor.provider_control,
                    AgentProviderControl::Environment { .. }
                        | AgentProviderControl::ManagedConfigOverlay { .. }
                        | AgentProviderControl::FixedEndpoint { .. }
                )
            })
            .map(|descriptor| descriptor.route.agent_id.as_str())
            .collect::<BTreeSet<_>>();
        assert_eq!(covered, projecting);

        for expected in expectations {
            let descriptor = descriptors
                .iter()
                .find(|descriptor| descriptor.route.agent_id.as_str() == expected.agent_id)
                .unwrap_or_else(|| panic!("missing descriptor for {}", expected.agent_id));
            assert_eq!(
                descriptor.evidence.state,
                ProjectionEvidenceState::Documented
            );
            assert_eq!(
                descriptor.runtime_home_strategy,
                AgentRuntimeHomeStrategy::VibexPrivate
            );
            assert_eq!(
                descriptor.switch_behavior,
                ProviderSwitchBehavior::RestartAndResume
            );

            let descriptor_secret_key = match &descriptor.credential_control {
                AgentCredentialControl::Environment { secret_env_key, .. } => {
                    secret_env_key.as_str()
                }
                control => panic!(
                    "{} has unexpected credential control {control:?}",
                    expected.agent_id
                ),
            };
            assert_eq!(descriptor_secret_key, expected.secret_env_key);

            match (
                &descriptor.provider_control,
                expected.base_url_key,
                expected.fixed_base_url,
            ) {
                (AgentProviderControl::Environment { base_url_key }, Some(expected_key), None) => {
                    assert_eq!(base_url_key.as_deref(), Some(expected_key))
                }
                (AgentProviderControl::ManagedConfigOverlay { .. }, None, None) => {}
                (AgentProviderControl::FixedEndpoint { base_url }, None, Some(expected_url)) => {
                    assert_eq!(base_url, expected_url)
                }
                (control, expected_key, fixed_url) => panic!(
                    "{} provider control {control:?} does not match base URL expectation {expected_key:?} / {fixed_url:?}",
                    expected.agent_id
                ),
            }
            match (&descriptor.model_control, expected.model_env_key) {
                (AgentModelControl::ProcessEnvironment { key }, Some(expected_key)) => {
                    assert_eq!(key, expected_key)
                }
                (AgentModelControl::ManagedConfigOverlay { .. }, None) => {}
                (AgentModelControl::AcpConfigOption { aliases }, None)
                    if matches!(expected.agent_id, "antigravity" | "cline") =>
                {
                    assert_eq!(aliases, &["model"])
                }
                (control, expected_key) => panic!(
                    "{} model control {control:?} does not match model env expectation {expected_key:?}",
                    expected.agent_id
                ),
            }

            let (provider, runtime, binding) = typed_projection_fixture(descriptor);
            let plan = AgentProviderProjectionEngine::plan(
                &provider,
                &runtime,
                &binding,
                descriptor,
                "typed-matrix",
            )
            .unwrap_or_else(|error| panic!("{} projection failed: {error:?}", expected.agent_id));
            let mut expected_secret_keys = vec![expected.secret_env_key];
            expected_secret_keys.extend(expected.derived_secret_env_keys());
            let projected_secret_keys = plan
                .secret_env
                .iter()
                .map(|reference| reference.key.as_str())
                .collect::<Vec<_>>();
            assert_eq!(
                projected_secret_keys, expected_secret_keys,
                "{}",
                expected.agent_id
            );
            // Every projected name must carry the same Secret, and must be
            // visible in the preview, or the editor cannot report the target.
            let credential_id = plan.secret_env[0].credential_id.clone();
            let secret_reference = plan.secret_env[0].secret_reference.clone();
            for reference in &plan.secret_env {
                assert_eq!(reference.credential_id, credential_id);
                assert_eq!(reference.secret_reference, secret_reference);
                assert!(
                    plan.preview.targets.iter().any(|target| {
                        target.target_kind == ProjectionTargetKind::Environment
                            && target.target == reference.key
                    }),
                    "{} does not preview the {} credential target",
                    expected.agent_id,
                    reference.key
                );
            }
            let expected_model = match expected.agent_id {
                "pi" | "kimchi" | "omp" => "matrix-provider/agent-model",
                "hermes" => "custom:agent-model",
                _ => "agent-model",
            };
            assert_eq!(plan.effective_model.as_deref(), Some(expected_model));
            assert_eq!(
                plan.overlay_files.len(),
                if expected.agent_id == "kimi" || expected.agent_id == "deepseek-harness" {
                    2
                } else if expected.agent_id == "antigravity" {
                    // The auth mode is its own file beside whatever the
                    // Provider control writes: Antigravity refuses
                    // `session/new` without it.
                    1
                } else if expected.overlay_path.is_some() {
                    1
                } else {
                    0
                }
            );
            if expected.agent_id == "deepseek-harness" {
                // The route must reach the runtime through the cordis home
                // patch as well, because 0.1.7 no longer reads `settings.yaml`
                // for llm routes.
                let patch = &plan.overlay_files[1];
                assert_eq!(patch.relative_path, "cordis.patch.yml");
                assert_eq!(patch.format, "yaml");
                assert!(!patch.contains_secret_reference);
                let rows: serde_yaml::Value = serde_yaml::from_str(&patch.content).unwrap();
                let rows = rows
                    .as_sequence()
                    .expect("a cordis home patch is a row list");
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0]["id"].as_str(), Some("llm-pi-ai"));
                assert_eq!(
                    rows[0]["config"]["providers"]["matrix-provider"]["baseURL"].as_str(),
                    Some("https://provider.example.invalid/v1/")
                );
            }
            if let Some((path, format)) = expected.overlay_path.zip(expected.overlay_format) {
                let overlay = &plan.overlay_files[0];
                assert_eq!(overlay.relative_path, path, "{}", expected.agent_id);
                assert_eq!(overlay.format, format, "{}", expected.agent_id);
                assert_overlay_schema(expected.agent_id, overlay);
                assert_typed_overlay_contract(expected.agent_id, overlay);
            }

            let rendered = format!("{plan:?}");
            assert!(!rendered.contains(TYPED_SECRET_LOOKUP));
            assert!(!rendered.contains(TYPED_SECRET_SENTINEL));
            let preview = serde_json::to_string(&plan.preview).unwrap();
            assert!(!preview.contains(TYPED_SECRET_LOOKUP));
            assert!(!preview.contains(TYPED_SECRET_SENTINEL));

            let runtime_root = tempdir().unwrap();
            let non_secret_env = AgentProviderProjectionEngine::non_secret_environment_for_plan(
                &plan,
                runtime_root.path(),
                "typed-matrix",
            )
            .unwrap();
            if let Some(home_key) = expected.runtime_home_env_key {
                let home = non_secret_env.get(home_key).unwrap();
                assert!(home.starts_with(runtime_root.path().to_string_lossy().as_ref()));
                if expected.agent_id == "vtcode" {
                    assert!(home.ends_with("vtcode.toml"));
                }
            }
            if let Some(base_url_key) = expected.base_url_key {
                let base_url = non_secret_env.get(base_url_key).unwrap();
                if matches!(expected.agent_id, "antigravity" | "gemini" | "poolside") {
                    assert_eq!(base_url, "https://provider.example.invalid");
                } else {
                    assert_eq!(base_url, "https://provider.example.invalid/v1/");
                }
            }
            if let Some(model_key) = expected.model_env_key {
                let model = non_secret_env.get(model_key).unwrap();
                assert_eq!(model, "agent-model");
            }
            match expected.agent_id {
                "codewhale" => assert_eq!(
                    non_secret_env.get("CODEWHALE_PROVIDER").map(String::as_str),
                    Some("openai")
                ),
                "jcode" => {
                    assert_eq!(
                        non_secret_env.get("JCODE_TEMP_SERVER").map(String::as_str),
                        Some("1")
                    );
                    assert_eq!(
                        non_secret_env
                            .get("JCODE_TEMP_SERVER_IDLE_SECS")
                            .map(String::as_str),
                        Some("120")
                    );
                    assert_eq!(
                        non_secret_env
                            .get("JCODE_DISABLE_CLAUDE_MCP")
                            .map(String::as_str),
                        Some("1")
                    );
                    let socket = non_secret_env
                        .get("JCODE_SOCKET")
                        .expect("jcode projection must isolate JCODE_SOCKET");
                    assert!(socket.ends_with(".sock"), "{socket}");
                    assert_eq!(
                        plan.process_args,
                        vec!["--provider-profile".to_string(), "vibex".to_string()]
                    );
                }
                "goose" => {
                    assert_eq!(
                        non_secret_env.get("GOOSE_PROVIDER").map(String::as_str),
                        Some("matrix-provider")
                    );
                    assert_eq!(
                        non_secret_env.get("GOOSE_MODEL").map(String::as_str),
                        Some("agent-model")
                    );
                }
                _ => {}
            }
            if expected.agent_id == "kilo" {
                let inline = non_secret_env.get("KILO_CONFIG_CONTENT").unwrap();
                let value: serde_json::Value = serde_json::from_str(inline).unwrap();
                assert!(value.get("provider").is_some());
                assert_eq!(inline, &plan.overlay_files[0].content);
                assert!(!inline.contains(TYPED_SECRET_LOOKUP));
            }

            let process_args = AgentProviderProjectionEngine::process_args_for_plan(
                &plan,
                runtime_root.path(),
                "typed-matrix",
            )
            .unwrap();
            match expected.agent_id {
                "antigravity" => {
                    assert_eq!(
                        process_args.first().map(String::as_str),
                        Some("--gemini-dir")
                    );
                    assert!(
                        process_args[1].starts_with(runtime_root.path().to_string_lossy().as_ref())
                    );
                }
                "crow-cli" => {
                    assert_eq!(
                        process_args.first().map(String::as_str),
                        Some("--config-dir")
                    );
                    assert!(
                        process_args[1].starts_with(runtime_root.path().to_string_lossy().as_ref())
                    );
                }
                "jcode" => {
                    assert_eq!(process_args, vec!["--provider-profile", "vibex"]);
                }
                "stakpak" => {
                    assert_eq!(process_args.len(), 4);
                    assert_eq!(process_args[0], "--profile");
                    assert_eq!(process_args[1], "vibex");
                    assert_eq!(process_args[2], "--config");
                    assert!(process_args[3].ends_with("/stakpak.toml"));
                }
                _ => assert!(process_args.is_empty(), "{}", expected.agent_id),
            }

            let mut changed_provider = provider.clone();
            if let AgentCredential::ApiKey { secret, .. } =
                &mut changed_provider.credentials[0].credential
            {
                secret.revision += 1;
            }
            let changed = AgentProviderProjectionEngine::plan(
                &changed_provider,
                &runtime,
                &binding,
                descriptor,
                "typed-matrix",
            )
            .unwrap();
            assert_ne!(
                plan.fingerprint, changed.fingerprint,
                "{}",
                expected.agent_id
            );
            assert!(plan.fingerprint.starts_with("sha256:"));
        }
    }

    #[test]
    fn claude_projection_preserves_declared_anthropic_credential_environment() {
        let descriptor = vibex_core::AgentProviderProjectionRegistry::builtin()
            .unwrap()
            .descriptors()
            .find(|descriptor| descriptor.route.agent_id.as_str() == CLAUDE_AGENT_ID)
            .cloned()
            .expect("builtin Claude projection descriptor");
        let (mut provider, runtime, binding) = typed_projection_fixture(&descriptor);

        for (display_name, expected_key) in [
            (CLAUDE_AUTH_TOKEN_ENV, CLAUDE_AUTH_TOKEN_ENV),
            (CLAUDE_API_KEY_ENV, CLAUDE_API_KEY_ENV),
            ("Claude API credential", CLAUDE_API_KEY_ENV),
        ] {
            provider.credentials[0].display_name = display_name.to_string();
            let plan = AgentProviderProjectionEngine::plan(
                &provider,
                &runtime,
                &binding,
                &descriptor,
                "claude-credential-environment",
            )
            .unwrap();
            assert_eq!(plan.secret_env[0].key, expected_key);
            assert!(
                plan.preview
                    .targets
                    .iter()
                    .any(|target| target.field == "credential" && target.target == expected_key)
            );
        }
    }

    #[test]
    fn structured_overlay_is_deterministic_private_and_exact() {
        let (provider, runtime, binding, descriptor) =
            fixture(ConfigOverlayStrategy::StructuredJsonOverlay);
        let first = AgentProviderProjectionEngine::plan(
            &provider,
            &runtime,
            &binding,
            &descriptor,
            "workspace-test",
        )
        .unwrap();
        let second = AgentProviderProjectionEngine::plan(
            &provider,
            &runtime,
            &binding,
            &descriptor,
            "workspace-test",
        )
        .unwrap();
        assert_eq!(first.fingerprint, second.fingerprint);
        let encoded = serde_json::to_string(&first.preview).unwrap();
        assert!(encoded.contains("https://user:pass@example.invalid/v1?token=never-preview"));
        assert!(!encoded.contains("/private/user"));

        let dir = tempdir().unwrap();
        let resolved = AgentProviderProjectionEngine::resolve_and_materialize(
            &first,
            dir.path(),
            "workspace-test",
        )
        .unwrap();
        assert_eq!(resolved.overlay_files.len(), 1);
        assert!(resolved.overlay_files[0].starts_with(dir.path()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&resolved.overlay_files[0])
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
    }

    #[test]
    fn opencode_overlay_omits_absent_model_display_name() {
        let (mut provider, _, binding, _) = fixture(ConfigOverlayStrategy::OpenCodeInlineProvider);
        let endpoint = provider.endpoints.first().unwrap();

        let content = opencode_overlay(&provider, &binding, Some(endpoint)).unwrap();
        let overlay: serde_json::Value = serde_json::from_str(&content).unwrap();
        assert_eq!(
            overlay["provider"]["fake"]["models"]["model-a"],
            serde_json::json!({})
        );

        provider.configured_models[0].display_name = Some("Model A".to_string());
        let content = opencode_overlay(&provider, &binding, Some(endpoint)).unwrap();
        let overlay: serde_json::Value = serde_json::from_str(&content).unwrap();
        assert_eq!(
            overlay["provider"]["fake"]["models"]["model-a"]["name"],
            "Model A"
        );
    }

    #[test]
    fn opencode_overlay_exposes_vibex_auto_accept_agent() {
        let (provider, _, binding, _) = fixture(ConfigOverlayStrategy::OpenCodeInlineProvider);
        let endpoint = provider.endpoints.first().unwrap();

        let content = opencode_overlay(&provider, &binding, Some(endpoint)).unwrap();
        let overlay: serde_json::Value = serde_json::from_str(&content).unwrap();
        let agent = &overlay["agent"][OPENCODE_AUTO_ACCEPT_AGENT_ID];

        // `opencode acp` advertises primary agents as session modes, so the
        // agent must stay primary and carry a user-facing description.
        assert_eq!(agent["mode"], "primary");
        assert!(agent["description"].as_str().is_some_and(|v| !v.is_empty()));

        assert_eq!(agent["permission"]["edit"], "allow");
        assert_eq!(agent["permission"]["bash"], "allow");
        assert_eq!(agent["permission"]["webfetch"], "allow");
        assert_eq!(agent["permission"]["websearch"], "allow");
        // `external_directory` defaults to `ask`, so an auto-accept mode that
        // omits it still prompts on every workspace-external read.
        assert_eq!(agent["permission"]["external_directory"], "allow");

        // The built-in `.env` read rules and the repeated-tool-call guard must
        // keep their OpenCode defaults, so these keys must never be written.
        assert!(agent["permission"].get("read").is_none());
        assert!(agent["permission"].get("doom_loop").is_none());
    }

    #[test]
    fn opencode_overlay_auto_accept_agent_coexists_with_provider_projection() {
        let (provider, _, binding, _) = fixture(ConfigOverlayStrategy::OpenCodeInlineProvider);
        let endpoint = provider.endpoints.first().unwrap();

        let content = opencode_overlay(&provider, &binding, Some(endpoint)).unwrap();
        let overlay: serde_json::Value = serde_json::from_str(&content).unwrap();

        // The overlay adds the agent alongside the provider projection instead
        // of replacing any of it.
        assert!(overlay["provider"]["fake"].is_object());
        assert!(overlay["enabled_providers"].is_array());
        assert_eq!(overlay["$schema"], "https://opencode.ai/config.json");
        assert!(overlay["agent"][OPENCODE_AUTO_ACCEPT_AGENT_ID].is_object());
    }

    #[test]
    fn opencode_overlay_projects_declared_model_capabilities() {
        let (mut provider, _, binding, _) = fixture(ConfigOverlayStrategy::OpenCodeInlineProvider);
        provider.configured_models[0].capabilities = ProviderModelCapabilities {
            sources: Default::default(),
            reasoning: Some(true),
            temperature: Some(false),
            image_input: Some(true),
            pdf_input: Some(true),
            context_tokens: Some(1_000_000),
            output_tokens: Some(128_000),
            reasoning_efforts: None,
        };
        let endpoint = provider.endpoints.first().unwrap();

        let content = opencode_overlay(&provider, &binding, Some(endpoint)).unwrap();
        let overlay: serde_json::Value = serde_json::from_str(&content).unwrap();
        let model = &overlay["provider"]["fake"]["models"]["model-a"];

        // Reasoning is what unlocks OpenCode's run-mode variants; when
        // `reasoning_efforts` is undeclared, Vibex omits `variants` so OpenCode
        // keeps its own defaults.
        assert_eq!(model["reasoning"], serde_json::json!(true));
        assert_eq!(model["temperature"], serde_json::json!(false));
        assert_eq!(model["attachment"], serde_json::json!(true));
        assert_eq!(
            model["modalities"],
            serde_json::json!({ "input": ["text", "image", "pdf"], "output": ["text"] })
        );
        assert_eq!(
            model["limit"],
            serde_json::json!({ "context": 1_000_000, "output": 128_000 })
        );
        assert!(
            model.get("variants").is_none(),
            "variants stay absent when reasoning_efforts is undeclared"
        );
    }

    #[test]
    fn opencode_overlay_projects_image_input_without_pdf() {
        let (mut provider, _, binding, _) = fixture(ConfigOverlayStrategy::OpenCodeInlineProvider);
        provider.configured_models[0].capabilities = ProviderModelCapabilities {
            sources: Default::default(),
            image_input: Some(true),
            ..ProviderModelCapabilities::default()
        };
        let endpoint = provider.endpoints.first().unwrap();

        let content = opencode_overlay(&provider, &binding, Some(endpoint)).unwrap();
        let overlay: serde_json::Value = serde_json::from_str(&content).unwrap();
        let model = &overlay["provider"]["fake"]["models"]["model-a"];

        assert_eq!(model["attachment"], serde_json::json!(true));
        assert_eq!(
            model["modalities"]["input"],
            serde_json::json!(["text", "image"])
        );
        // Undeclared capabilities stay absent rather than being guessed.
        assert!(model.get("reasoning").is_none());
        assert!(model.get("limit").is_none());
    }

    #[test]
    fn opencode_overlay_omits_partial_token_limits() {
        let (mut provider, _, binding, _) = fixture(ConfigOverlayStrategy::OpenCodeInlineProvider);
        provider.configured_models[0].capabilities = ProviderModelCapabilities {
            sources: Default::default(),
            context_tokens: Some(1_000_000),
            ..ProviderModelCapabilities::default()
        };
        let endpoint = provider.endpoints.first().unwrap();

        let content = opencode_overlay(&provider, &binding, Some(endpoint)).unwrap();
        let overlay: serde_json::Value = serde_json::from_str(&content).unwrap();

        // OpenCode needs both bounds; a half-declared limit is worse than none.
        assert_eq!(
            overlay["provider"]["fake"]["models"]["model-a"],
            serde_json::json!({})
        );
    }

    #[test]
    fn opencode_overlay_projects_explicitly_disabled_capabilities() {
        let (mut provider, _, binding, _) = fixture(ConfigOverlayStrategy::OpenCodeInlineProvider);
        provider.configured_models[0].capabilities = ProviderModelCapabilities {
            sources: Default::default(),
            reasoning: Some(false),
            image_input: Some(false),
            ..ProviderModelCapabilities::default()
        };
        let endpoint = provider.endpoints.first().unwrap();

        let content = opencode_overlay(&provider, &binding, Some(endpoint)).unwrap();
        let overlay: serde_json::Value = serde_json::from_str(&content).unwrap();
        let model = &overlay["provider"]["fake"]["models"]["model-a"];

        // A declared "false" is a real statement and must survive the round trip.
        // OpenCode 2.x ignores a bare `reasoning: false` on inline models, so an
        // empty `variants: {}` is emitted alongside it to suppress default efforts.
        assert_eq!(model["reasoning"], serde_json::json!(false));
        assert_eq!(model["variants"], serde_json::json!({}));
        assert_eq!(model["attachment"], serde_json::json!(false));
        assert_eq!(model["modalities"]["input"], serde_json::json!(["text"]));
    }

    #[test]
    fn opencode_overlay_projects_declared_reasoning_efforts_across_all_wire_protocols() {
        let cases: &[(&str, &str, serde_json::Value, serde_json::Value)] = &[
            (
                WIRE_PROTOCOL_OPENAI_RESPONSES,
                "@ai-sdk/openai",
                serde_json::json!({
                    "reasoningEffort": "low",
                    "reasoningSummary": "auto",
                    "include": ["reasoning.encrypted_content"],
                }),
                serde_json::json!({
                    "reasoningEffort": "xhigh",
                    "reasoningSummary": "auto",
                    "include": ["reasoning.encrypted_content"],
                }),
            ),
            (
                vibex_core::WIRE_PROTOCOL_OPENAI_CHAT_COMPLETIONS,
                "@ai-sdk/openai-compatible",
                serde_json::json!({ "reasoningEffort": "low" }),
                serde_json::json!({ "reasoningEffort": "xhigh" }),
            ),
            (
                vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES,
                "@ai-sdk/anthropic",
                serde_json::json!({
                    "thinking": { "type": "adaptive", "display": "summarized" },
                    "effort": "low",
                }),
                serde_json::json!({
                    "thinking": { "type": "adaptive", "display": "summarized" },
                    "effort": "xhigh",
                }),
            ),
            (
                vibex_core::WIRE_PROTOCOL_GOOGLE_GENERATIVE_AI,
                "@ai-sdk/google",
                serde_json::json!({
                    "thinkingConfig": {
                        "includeThoughts": true,
                        "thinkingLevel": "low",
                    },
                }),
                serde_json::json!({
                    "thinkingConfig": {
                        "includeThoughts": true,
                        "thinkingLevel": "xhigh",
                    },
                }),
            ),
            (
                vibex_core::WIRE_PROTOCOL_GOOGLE_VERTEX,
                "@ai-sdk/google-vertex",
                serde_json::json!({
                    "thinkingConfig": {
                        "includeThoughts": true,
                        "thinkingLevel": "low",
                    },
                }),
                serde_json::json!({
                    "thinkingConfig": {
                        "includeThoughts": true,
                        "thinkingLevel": "xhigh",
                    },
                }),
            ),
            (
                vibex_core::WIRE_PROTOCOL_AWS_BEDROCK_CONVERSE,
                "@ai-sdk/amazon-bedrock",
                serde_json::json!({
                    "reasoningConfig": {
                        "type": "enabled",
                        "maxReasoningEffort": "low",
                    },
                }),
                serde_json::json!({
                    "reasoningConfig": {
                        "type": "enabled",
                        "maxReasoningEffort": "xhigh",
                    },
                }),
            ),
        ];

        for (wire_protocol, sdk_adapter, expected_low, expected_xhigh) in cases {
            let (mut provider, _, mut binding, _) =
                fixture(ConfigOverlayStrategy::OpenCodeInlineProvider);
            provider.endpoints[0].wire_protocol_id = Some((*wire_protocol).to_string());
            binding.configured_models[0].wire_protocol_id = (*wire_protocol).to_string();
            binding.configured_models[0].sdk_adapter_id = Some((*sdk_adapter).to_string());
            provider.configured_models[0].capabilities = ProviderModelCapabilities {
                sources: Default::default(),
                reasoning: Some(true),
                reasoning_efforts: Some(vibex_core::ProviderModelReasoningEfforts(
                    std::collections::BTreeMap::from([
                        (vibex_core::ProviderReasoningEffortLevel::Off, None),
                        (
                            vibex_core::ProviderReasoningEffortLevel::Low,
                            Some("low".to_string()),
                        ),
                        (
                            vibex_core::ProviderReasoningEffortLevel::Xhigh,
                            Some("xhigh".to_string()),
                        ),
                    ]),
                )),
                ..Default::default()
            };
            let endpoint = provider.endpoints.first().unwrap();

            let content = opencode_overlay(&provider, &binding, Some(endpoint)).unwrap();
            let overlay: serde_json::Value = serde_json::from_str(&content).unwrap();
            let providers = overlay["provider"].as_object().unwrap();
            assert_eq!(providers.len(), 1, "protocol={wire_protocol}");
            let projected_provider = providers.values().next().unwrap();
            assert_eq!(projected_provider["npm"], *sdk_adapter);
            let model = &projected_provider["models"]["model-a"];

            assert_eq!(model["reasoning"], serde_json::json!(true));
            assert_eq!(
                model["variants"],
                serde_json::json!({
                    "off": {},
                    "low": expected_low,
                    "xhigh": expected_xhigh,
                }),
                "protocol={wire_protocol}"
            );
        }
    }

    #[test]
    fn opencode_overlay_projects_disabled_wire_variants_per_adapter() {
        let cases: &[(&str, &str, serde_json::Value)] = &[
            (
                vibex_core::WIRE_PROTOCOL_GOOGLE_GENERATIVE_AI,
                "@ai-sdk/google",
                serde_json::json!({
                    "thinkingConfig": {
                        "includeThoughts": false,
                    },
                }),
            ),
            (
                vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES,
                "@ai-sdk/anthropic",
                serde_json::json!({
                    "thinking": { "type": "disabled" },
                }),
            ),
            (
                vibex_core::WIRE_PROTOCOL_AWS_BEDROCK_CONVERSE,
                "@ai-sdk/amazon-bedrock",
                serde_json::json!({
                    "reasoningConfig": { "type": "disabled" },
                }),
            ),
            (
                WIRE_PROTOCOL_OPENAI_RESPONSES,
                "@ai-sdk/openai",
                serde_json::json!({
                    "reasoningEffort": "none",
                }),
            ),
        ];

        for (wire_protocol, sdk_adapter, expected_off) in cases {
            let (mut provider, _, mut binding, _) =
                fixture(ConfigOverlayStrategy::OpenCodeInlineProvider);
            provider.endpoints[0].wire_protocol_id = Some((*wire_protocol).to_string());
            binding.configured_models[0].wire_protocol_id = (*wire_protocol).to_string();
            binding.configured_models[0].sdk_adapter_id = Some((*sdk_adapter).to_string());
            provider.configured_models[0].capabilities = ProviderModelCapabilities {
                sources: Default::default(),
                reasoning: Some(true),
                reasoning_efforts: Some(vibex_core::ProviderModelReasoningEfforts(
                    std::collections::BTreeMap::from([
                        (
                            vibex_core::ProviderReasoningEffortLevel::Off,
                            Some("none".to_string()),
                        ),
                        (
                            vibex_core::ProviderReasoningEffortLevel::High,
                            Some("high".to_string()),
                        ),
                    ]),
                )),
                ..Default::default()
            };
            let endpoint = provider.endpoints.first().unwrap();

            let content = opencode_overlay(&provider, &binding, Some(endpoint)).unwrap();
            let overlay: serde_json::Value = serde_json::from_str(&content).unwrap();
            let projected_provider = overlay["provider"]
                .as_object()
                .unwrap()
                .values()
                .next()
                .unwrap();
            let model = &projected_provider["models"]["model-a"];

            assert_eq!(
                model["variants"]["off"], *expected_off,
                "protocol={wire_protocol}"
            );
        }
    }

    #[test]
    fn opencode_overlay_projects_numeric_thinking_budgets_for_anthropic_and_google() {
        let cases: &[(&str, &str, serde_json::Value, serde_json::Value)] = &[
            (
                vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES,
                "@ai-sdk/anthropic",
                serde_json::json!({
                    "thinking": { "type": "disabled" },
                }),
                serde_json::json!({
                    "thinking": {
                        "type": "enabled",
                        "budgetTokens": 16384,
                    },
                }),
            ),
            (
                vibex_core::WIRE_PROTOCOL_GOOGLE_GENERATIVE_AI,
                "@ai-sdk/google",
                serde_json::json!({
                    "thinkingConfig": {
                        "includeThoughts": false,
                        "thinkingBudget": 0,
                    },
                }),
                serde_json::json!({
                    "thinkingConfig": {
                        "includeThoughts": true,
                        "thinkingBudget": 16384,
                    },
                }),
            ),
        ];

        for (wire_protocol, sdk_adapter, expected_off, expected_high) in cases {
            let (mut provider, _, mut binding, _) =
                fixture(ConfigOverlayStrategy::OpenCodeInlineProvider);
            provider.endpoints[0].wire_protocol_id = Some((*wire_protocol).to_string());
            binding.configured_models[0].wire_protocol_id = (*wire_protocol).to_string();
            binding.configured_models[0].sdk_adapter_id = Some((*sdk_adapter).to_string());
            provider.configured_models[0].capabilities = ProviderModelCapabilities {
                sources: Default::default(),
                reasoning: Some(true),
                reasoning_efforts: Some(vibex_core::ProviderModelReasoningEfforts(
                    std::collections::BTreeMap::from([
                        (
                            vibex_core::ProviderReasoningEffortLevel::Off,
                            Some("0".to_string()),
                        ),
                        (
                            vibex_core::ProviderReasoningEffortLevel::High,
                            Some("16384".to_string()),
                        ),
                    ]),
                )),
                ..Default::default()
            };
            let endpoint = provider.endpoints.first().unwrap();

            let content = opencode_overlay(&provider, &binding, Some(endpoint)).unwrap();
            let overlay: serde_json::Value = serde_json::from_str(&content).unwrap();
            let projected_provider = overlay["provider"]
                .as_object()
                .unwrap()
                .values()
                .next()
                .unwrap();
            let model = &projected_provider["models"]["model-a"];

            assert_eq!(
                model["variants"]["off"], *expected_off,
                "protocol={wire_protocol}"
            );
            assert_eq!(
                model["variants"]["high"], *expected_high,
                "protocol={wire_protocol}"
            );
        }
    }

    #[test]
    fn opencode_overlay_ignores_reasoning_efforts_when_reasoning_is_disabled() {
        let (mut provider, _, binding, _) = fixture(ConfigOverlayStrategy::OpenCodeInlineProvider);
        provider.configured_models[0].capabilities = ProviderModelCapabilities {
            sources: Default::default(),
            reasoning: Some(false),
            reasoning_efforts: Some(vibex_core::ProviderModelReasoningEfforts(
                std::collections::BTreeMap::from([(
                    vibex_core::ProviderReasoningEffortLevel::High,
                    Some("high".to_string()),
                )]),
            )),
            ..Default::default()
        };
        let endpoint = provider.endpoints.first().unwrap();

        let content = opencode_overlay(&provider, &binding, Some(endpoint)).unwrap();
        let overlay: serde_json::Value = serde_json::from_str(&content).unwrap();
        let model = &overlay["provider"]["fake"]["models"]["model-a"];

        assert_eq!(model["reasoning"], serde_json::json!(false));
        assert_eq!(model["variants"], serde_json::json!({}));
    }

    #[test]
    fn opencode_overlay_rejects_invalid_reasoning_efforts() {
        let (mut provider, _, binding, _) = fixture(ConfigOverlayStrategy::OpenCodeInlineProvider);
        provider.configured_models[0].capabilities = ProviderModelCapabilities {
            sources: Default::default(),
            reasoning: Some(true),
            reasoning_efforts: Some(vibex_core::ProviderModelReasoningEfforts(
                std::collections::BTreeMap::from([(
                    vibex_core::ProviderReasoningEffortLevel::Off,
                    None,
                )]),
            )),
            ..Default::default()
        };
        let endpoint = provider.endpoints.first().unwrap();

        let error = opencode_overlay(&provider, &binding, Some(endpoint)).unwrap_err();
        assert_eq!(error.code, "opencode_model_reasoning_efforts_invalid");
    }

    #[test]
    fn jcode_anthropic_overlay_normalizes_base_url_headers_and_capabilities() {
        let descriptors = vibex_core::catalog_projection_descriptors().unwrap();
        let descriptor = descriptors
            .iter()
            .find(|descriptor| descriptor.route.agent_id.as_str() == "jcode")
            .expect("jcode descriptor");
        let (mut provider, runtime, mut binding) = typed_projection_fixture(descriptor);
        provider.endpoints[0].url = "https://anthropic-proxy.example".to_string();
        provider.headers.push(ModelProviderHeaderReference {
            name: "X-Custom-Tenant".to_string(),
            value: ModelProviderHeaderValue::NonSecretLiteral("team-a".to_string()),
            redacted_hint: "team-a".to_string(),
        });
        provider.configured_models[0].capabilities.context_tokens = Some(200_000);
        provider.configured_models[0].capabilities.reasoning = Some(true);
        provider.configured_models[0].capabilities.image_input = Some(true);
        provider.metadata.extra_body_json = Some(r#"{"top_k":40}"#.to_string());
        binding.configured_models[0].wire_protocol_id =
            vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES.to_string();

        let plan = AgentProviderProjectionEngine::plan(
            &provider,
            &runtime,
            &binding,
            descriptor,
            "jcode-anthropic",
        )
        .unwrap();
        let parsed: toml::Value = toml::from_str(&plan.overlay_files[0].content).unwrap();
        let projected = &parsed["providers"]["vibex"];
        assert_eq!(projected["type"].as_str(), Some("anthropic-compatible"));
        assert_eq!(
            projected["base_url"].as_str(),
            Some("https://anthropic-proxy.example/v1")
        );
        assert_eq!(projected["auth"].as_str(), Some("header"));
        assert_eq!(projected["auth_header"].as_str(), Some("x-api-key"));
        assert_eq!(
            projected["headers"]["X-Custom-Tenant"].as_str(),
            Some("team-a")
        );
        assert_eq!(projected["extra_body"]["top_k"].as_integer(), Some(40));
        assert_eq!(
            projected["models"][0]["context_window"].as_integer(),
            Some(200_000)
        );
        assert_eq!(projected["models"][0]["reasoning"].as_bool(), Some(true));
        let input = projected["models"][0]["input"]
            .as_array()
            .expect("jcode input modalities");
        assert_eq!(input.len(), 2);
        assert_eq!(input[0].as_str(), Some("text"));
        assert_eq!(input[1].as_str(), Some("image"));

        let runtime_root = tempdir().unwrap();
        let env = AgentProviderProjectionEngine::non_secret_environment_for_plan(
            &plan,
            runtime_root.path(),
            "jcode-anthropic",
        )
        .unwrap();
        let socket = env.get("JCODE_SOCKET").expect("JCODE_SOCKET");
        #[cfg(unix)]
        assert!(socket.len() <= 92, "socket path too long: {socket}");
        assert!(socket.ends_with(".sock"));
    }

    #[test]
    fn opencode_anthropic_base_url_targets_the_versioned_api_root() {
        for (endpoint, expected) in [
            (
                "https://agentrouter.example",
                "https://agentrouter.example/v1",
            ),
            (
                "https://agentrouter.example/anthropic/",
                "https://agentrouter.example/anthropic/v1",
            ),
            (
                "https://agentrouter.example/v1/",
                "https://agentrouter.example/v1",
            ),
            (
                "https://agentrouter.example/v1/messages",
                "https://agentrouter.example/v1",
            ),
        ] {
            assert_eq!(
                opencode_base_url_for_model(endpoint, vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES),
                expected
            );
        }
        assert_eq!(
            opencode_base_url_for_model(
                "https://agentrouter.example",
                vibex_core::WIRE_PROTOCOL_OPENAI_RESPONSES
            ),
            "https://agentrouter.example"
        );
    }

    #[test]
    fn opencode_projection_keeps_prequalified_model_ids_idempotent() {
        let (provider, _, mut binding, descriptor) =
            fixture(ConfigOverlayStrategy::OpenCodeInlineProvider);
        binding.configured_models[0].provider_model_id = "fake/model-a".to_string();
        binding.configured_models[0].agent_model_id = "fake/model-a".to_string();
        let endpoint = provider.endpoints.first().unwrap();

        let content = opencode_overlay(&provider, &binding, Some(endpoint)).unwrap();
        let overlay: serde_json::Value = serde_json::from_str(&content).unwrap();
        assert!(
            overlay["provider"]["fake"]["models"]
                .get("model-a")
                .is_some()
        );
        assert!(
            overlay["provider"]["fake"]["models"]
                .get("fake/model-a")
                .is_none()
        );
        assert_eq!(
            projected_runtime_model_id(&provider, &descriptor, &binding.configured_models[0]),
            "fake/model-a"
        );
    }

    #[test]
    fn pi_projection_namespaces_models_by_overlay_provider() {
        let (provider, _, binding, descriptor) = fixture(ConfigOverlayStrategy::PiModelsJson);

        assert_eq!(
            projected_runtime_model_id(&provider, &descriptor, &binding.configured_models[0]),
            "fake/model-a"
        );

        let mut prequalified = binding.configured_models[0].clone();
        prequalified.agent_model_id = "fake/model-a".to_string();
        assert_eq!(
            projected_runtime_model_id(&provider, &descriptor, &prequalified),
            "fake/model-a"
        );
    }

    #[test]
    fn pi_overlay_entry_ids_are_not_provider_qualified() {
        let (provider, _, mut binding, _) = fixture(ConfigOverlayStrategy::PiModelsJson);
        let endpoint = provider.endpoints.first().cloned().unwrap();
        binding.configured_models[0].agent_model_id = "fake/model-a".to_string();

        let content = pi_overlay(
            &provider,
            &binding,
            Some(&endpoint),
            binding.configured_models.first(),
            "PI_API_KEY",
        )
        .unwrap();
        let overlay: serde_json::Value = serde_json::from_str(&content).unwrap();
        // pi's adapter addresses the model as `fake/model-a`, matching the ACP
        // projection; an entry that kept the prefix would be reported back as
        // `fake/fake/model-a`.
        assert_eq!(overlay["providers"]["fake"]["models"][0]["id"], "model-a");
        assert_eq!(overlay["providers"]["fake"]["models"][0]["name"], "model-a");
    }

    #[test]
    fn pi_overlay_projects_declared_reasoning_capability() {
        let (mut provider, _, binding, _) = fixture(ConfigOverlayStrategy::PiModelsJson);
        let endpoint = provider.endpoints.first().cloned().unwrap();

        let content = pi_overlay(
            &provider,
            &binding,
            Some(&endpoint),
            binding.configured_models.first(),
            "PI_API_KEY",
        )
        .unwrap();
        let overlay: serde_json::Value = serde_json::from_str(&content).unwrap();
        assert_eq!(
            overlay["providers"]["fake"]["models"][0]["reasoning"],
            false
        );

        provider.configured_models[0].capabilities.reasoning = Some(true);
        let content = pi_overlay(
            &provider,
            &binding,
            Some(&endpoint),
            binding.configured_models.first(),
            "PI_API_KEY",
        )
        .unwrap();
        let overlay: serde_json::Value = serde_json::from_str(&content).unwrap();
        assert_eq!(overlay["providers"]["fake"]["models"][0]["reasoning"], true);
    }

    #[test]
    fn opencode_overlay_maps_all_five_protocols_to_their_sdk_adapters() {
        let (mut provider, _, mut binding, descriptor) =
            fixture(ConfigOverlayStrategy::OpenCodeInlineProvider);
        provider.endpoints.extend([
            ModelProviderEndpoint {
                id: "anthropic".to_string(),
                kind: ModelProviderEndpointKind::Api,
                url: "https://anthropic.example.invalid".to_string(),
                wire_protocol_id: Some(vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES.to_string()),
            },
            ModelProviderEndpoint {
                id: "google".to_string(),
                kind: ModelProviderEndpointKind::Api,
                url: "https://google.example.invalid/v1beta".to_string(),
                wire_protocol_id: Some(vibex_core::WIRE_PROTOCOL_GOOGLE_GENERATIVE_AI.to_string()),
            },
            ModelProviderEndpoint {
                id: "bedrock".to_string(),
                kind: ModelProviderEndpointKind::Api,
                url: "https://bedrock.example.invalid".to_string(),
                wire_protocol_id: Some(vibex_core::WIRE_PROTOCOL_AWS_BEDROCK_CONVERSE.to_string()),
            },
        ]);
        let credential_id = RequestId::new();
        provider.credentials = vec![ModelProviderCredentialReference {
            id: credential_id.clone(),
            display_name: "OpenCode API key".to_string(),
            masked_hint: String::new(),
            status: AgentCredentialStatus::Referenced,
            credential: AgentCredential::ApiKey {
                secret: vibex_core::ProjectionSecretReference {
                    id: credential_id,
                    backend: ProviderSecretBackend::Placeholder,
                    setup_state: ProviderSecretSetupState::Missing,
                    lookup_key: "opencode-test-secret".to_string(),
                    redacted_hint: "configured".to_string(),
                    revision: 1,
                    legacy_secret_reference_id: None,
                },
                target_hint: None,
            },
            revision: 1,

            models: Vec::new(),
            proxy_url: None,
        }];
        binding.configured_models = [
            (
                "responses",
                vibex_core::WIRE_PROTOCOL_OPENAI_RESPONSES,
                "@ai-sdk/openai",
            ),
            (
                "chat",
                vibex_core::WIRE_PROTOCOL_OPENAI_CHAT_COMPLETIONS,
                "@ai-sdk/openai-compatible",
            ),
            (
                "anthropic",
                vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES,
                "@ai-sdk/anthropic",
            ),
            (
                "google",
                vibex_core::WIRE_PROTOCOL_GOOGLE_GENERATIVE_AI,
                "@ai-sdk/google",
            ),
            (
                "bedrock",
                vibex_core::WIRE_PROTOCOL_AWS_BEDROCK_CONVERSE,
                "@ai-sdk/amazon-bedrock",
            ),
        ]
        .into_iter()
        .map(|(model, protocol, sdk)| AgentConfiguredModelBinding {
            id: AgentConfiguredModelBindingId::new(),
            provider_model_id: model.to_string(),
            agent_model_id: model.to_string(),
            wire_protocol_id: protocol.to_string(),
            sdk_adapter_id: Some(sdk.to_string()),
            deployment: None,
            enabled: true,
            process_scoped: true,
        })
        .collect();

        let endpoint = provider.endpoints.first().unwrap();
        let content = opencode_overlay(&provider, &binding, Some(endpoint)).unwrap();
        let overlay: serde_json::Value = serde_json::from_str(&content).unwrap();
        let providers = overlay["provider"].as_object().unwrap();
        for (provider_id, npm) in [
            ("fake", "@ai-sdk/openai"),
            ("fake-chat", "@ai-sdk/openai-compatible"),
            ("fake-anthropic", "@ai-sdk/anthropic"),
            ("fake-google", "@ai-sdk/google"),
            ("fake-bedrock", "@ai-sdk/amazon-bedrock"),
        ] {
            assert_eq!(providers[provider_id]["npm"], npm);
        }
        assert_eq!(
            providers["fake-bedrock"]["options"]["headers"]["Authorization"],
            "Bearer {env:VIBEX_OPENCODE_PROVIDER_API_KEY}"
        );
        assert!(providers["fake-bedrock"]["options"].get("apiKey").is_none());
        assert_eq!(
            providers["fake-google"]["options"]["apiKey"],
            "{env:VIBEX_OPENCODE_PROVIDER_API_KEY}"
        );
        assert_eq!(
            providers["fake-google"]["options"]["baseURL"],
            "https://google.example.invalid/v1beta"
        );
        assert_eq!(
            providers["fake-anthropic"]["options"]["baseURL"],
            "https://anthropic.example.invalid/v1"
        );
        assert_eq!(
            providers["fake-bedrock"]["options"]["baseURL"],
            "https://bedrock.example.invalid"
        );
        assert_eq!(providers["fake-chat"]["options"]["baseURL"], endpoint.url);
        for (model_id, runtime_model_id) in [
            ("responses", "fake/responses"),
            ("chat", "fake-chat/chat"),
            ("anthropic", "fake-anthropic/anthropic"),
            ("google", "fake-google/google"),
            ("bedrock", "fake-bedrock/bedrock"),
        ] {
            let model = binding
                .configured_models
                .iter()
                .find(|model| model.provider_model_id == model_id)
                .unwrap();
            assert_eq!(
                projected_runtime_model_id(&provider, &descriptor, model),
                runtime_model_id
            );
        }
    }

    /// A Cline store entry needs `tokenSource` and `updatedAt` to take effect.
    ///
    /// With only `provider`/`apiKey`/`model`/`baseUrl` Cline treats the entry
    /// as an untouched default: it still reads the base URL, but the request
    /// goes out with the provider's built-in model (`gpt-4o`) instead of the
    /// projected one, so the gateway answers `model_not_found`. The timestamp is
    /// derived from the binding, not the clock, so the projection fingerprint
    /// stays stable.
    #[test]
    fn a_cline_store_entry_carries_the_fields_that_make_it_authoritative() {
        let descriptor = provider_descriptor("cline");
        let (provider, runtime, binding) = typed_projection_fixture(&descriptor);
        let mut model = binding.configured_models[0].clone();
        model.wire_protocol_id = vibex_core::WIRE_PROTOCOL_OPENAI_RESPONSES.to_string();
        let mut binding = binding.clone();
        binding.configured_models = vec![model.clone()];

        let plan = AgentProviderProjectionEngine::plan(
            &provider,
            &runtime,
            &binding,
            &descriptor,
            "cline-store-metadata",
        )
        .unwrap();
        let store = plan
            .overlay_files
            .iter()
            .find(|overlay| overlay.relative_path == "settings/providers.json")
            .expect("Cline projects its provider store");
        let value: serde_json::Value = serde_json::from_str(&store.content).unwrap();
        assert_eq!(value["modes"], serde_json::json!({}));
        let entry = &value["providers"]["openai-compatible"];
        assert_eq!(entry["tokenSource"], "manual");
        let updated_at = entry["updatedAt"].as_str().expect("updatedAt is a string");
        assert!(
            updated_at.ends_with('Z') && updated_at.len() == 24,
            "Cline writes a millisecond ISO timestamp: {updated_at}"
        );

        // The same binding projects the same bytes, so the fingerprint holds.
        let again = AgentProviderProjectionEngine::plan(
            &provider,
            &runtime,
            &binding,
            &descriptor,
            "cline-store-metadata",
        )
        .unwrap();
        assert_eq!(
            again.overlay_files[0].content, plan.overlay_files[0].content,
            "a rebuild must not change the timestamp"
        );
        // A Responses Model also stores the compatible provider id.
        assert_eq!(
            value["providers"]["openai-compatible"]["settings"]["provider"],
            "openai-compatible"
        );
    }

    /// Antigravity reads its credential mode from `settings.json`.
    ///
    /// Direct Provider Profiles must stay in `gemini-api-key` mode so
    /// `agy_acp_server` forwards `GEMINI_API_KEY` as `X-Goog-Api-Key` (its
    /// `gateway` mode hardcodes `dummy_api_key`), admitting custom model ids
    /// via `AGY_ACP_DEFAULT_MODEL`. Only Vibex's internal model-gateway
    /// bindings switch into `gateway` mode with `AGY_LLM_GATEWAY_MODELS`.
    #[test]
    fn antigravity_projects_its_auth_mode_into_the_state_home() {
        let descriptor = vibex_core::catalog_projection_descriptors()
            .unwrap()
            .into_iter()
            .find(|descriptor| descriptor.route.agent_id.as_str() == "antigravity")
            .unwrap();
        let (provider, runtime, binding) = typed_projection_fixture(&descriptor);

        // 1. Direct Provider Profile (custom namespaced model id): uses
        // `gemini-api-key`, preserves the model id verbatim (no bogus `-high`),
        // and sets `AGY_ACP_DEFAULT_MODEL` without enabling gateway mode.
        let mut direct_model = binding.configured_models[0].clone();
        direct_model.agent_model_id = "models/any/gemini-4-neon".to_string();
        direct_model.provider_model_id = "models/any/gemini-4-neon".to_string();
        let mut direct_binding = binding.clone();
        direct_binding.configured_models = vec![direct_model];

        let direct_plan = AgentProviderProjectionEngine::plan(
            &provider,
            &runtime,
            &direct_binding,
            &descriptor,
            "antigravity-direct",
        )
        .unwrap();
        assert_eq!(
            direct_plan
                .non_secret_env
                .get("AGY_ACP_DEFAULT_MODEL")
                .map(String::as_str),
            Some("models/any/gemini-4-neon")
        );
        assert_eq!(
            direct_plan
                .non_secret_env
                .get("AGY_LLM_GATEWAY_URL")
                .map(String::as_str),
            None,
            "direct Provider Profiles must not enable gateway mode"
        );
        assert!(
            !direct_plan
                .non_secret_env
                .contains_key("AGY_LLM_GATEWAY_MODELS")
        );
        assert!(
            !direct_plan
                .non_secret_env
                .contains_key("AGY_ACP_ENABLE_GATEWAY_AUTH")
        );
        let direct_settings = direct_plan
            .overlay_files
            .iter()
            .find(|overlay| overlay.relative_path == "antigravity-acp/settings.json")
            .expect("Antigravity needs an auth overlay");
        let direct_value: serde_json::Value =
            serde_json::from_str(&direct_settings.content).unwrap();
        assert_eq!(
            direct_value["auth"]["type"], "gemini-api-key",
            "direct Provider Profiles must authenticate with GEMINI_API_KEY"
        );
        assert_eq!(
            direct_plan.process_args,
            vec!["--gemini-dir".to_string(), "{projectionRoot}".to_string()],
            "Antigravity projection must pass --gemini-dir so unified CLI honors the isolated state home"
        );
        let runtime_root = tempdir().unwrap();
        let direct_env = AgentProviderProjectionEngine::non_secret_environment_for_plan(
            &direct_plan,
            runtime_root.path(),
            "antigravity-direct",
        )
        .unwrap();
        let direct_args = AgentProviderProjectionEngine::process_args_for_plan(
            &direct_plan,
            runtime_root.path(),
            "antigravity-direct",
        )
        .unwrap();
        assert_eq!(
            direct_args,
            vec![
                "--gemini-dir".to_string(),
                direct_env
                    .get("GEMINI_HOME")
                    .expect("Antigravity projection must set GEMINI_HOME")
                    .clone(),
            ]
        );

        // 2. Internal Vibex model-gateway binding: switches into gateway mode
        // with the allowlist containing route-group ids verbatim (no `-high`).
        let mut gateway_model = binding.configured_models[0].clone();
        gateway_model.agent_model_id = "group/model_route_x/deepseek-v4.1-flash".to_string();
        gateway_model.provider_model_id = "group/model_route_x/deepseek-v4.1-flash".to_string();
        let mut gateway_binding = binding.clone();
        gateway_binding.configured_models = vec![gateway_model];
        gateway_binding
            .provider_options
            .entries
            .push(ProviderBindingMetadata {
                key: crate::GATEWAY_PROFILE_ROLE_OPTION_KEY.to_string(),
                value: crate::GATEWAY_PROFILE_ROLE.to_string(),
            });

        let gateway_plan = AgentProviderProjectionEngine::plan(
            &provider,
            &runtime,
            &gateway_binding,
            &descriptor,
            "antigravity-gateway",
        )
        .unwrap();
        assert_eq!(
            gateway_plan
                .non_secret_env
                .get("AGY_LLM_GATEWAY_URL")
                .map(String::as_str),
            Some("https://provider.example.invalid"),
            "the gateway origin carries no /v1 suffix"
        );
        assert_eq!(
            gateway_plan
                .non_secret_env
                .get("AGY_LLM_GATEWAY_MODELS")
                .map(String::as_str),
            Some("group/model_route_x/deepseek-v4.1-flash")
        );
        assert_eq!(
            gateway_plan
                .non_secret_env
                .get("AGY_ACP_ENABLE_GATEWAY_AUTH")
                .map(String::as_str),
            Some("true")
        );
        assert!(
            !gateway_plan
                .non_secret_env
                .contains_key("AGY_ACP_DEFAULT_MODEL")
        );

        let gateway_settings = gateway_plan
            .overlay_files
            .iter()
            .find(|overlay| overlay.relative_path == "antigravity-acp/settings.json")
            .expect("Antigravity needs an auth overlay");
        let gateway_value: serde_json::Value =
            serde_json::from_str(&gateway_settings.content).unwrap();
        assert_eq!(
            gateway_value["auth"]["type"], "gateway",
            "internal model-gateway bindings use gateway mode"
        );
    }

    /// Every other Agent keeps exactly the overlays its provider control
    /// described, and a second Antigravity file is not invented.
    #[test]
    fn only_antigravity_gets_an_extra_overlay() {
        let descriptor = vibex_core::catalog_projection_descriptors()
            .unwrap()
            .into_iter()
            .find(|descriptor| descriptor.route.agent_id.as_str() == "antigravity")
            .unwrap();
        let (provider, _, binding) = typed_projection_fixture(&descriptor);
        let overlays = agent_specific_overlays(
            &descriptor,
            &provider,
            &binding,
            provider.endpoints.first(),
            binding.configured_models.first(),
            Some("GEMINI_API_KEY"),
        )
        .unwrap();
        let overlay = overlays
            .iter()
            .find(|overlay| overlay.relative_path == "antigravity-acp/settings.json")
            .expect("Antigravity needs an auth overlay");
        let value: serde_json::Value = serde_json::from_str(&overlay.content).unwrap();
        assert_eq!(
            value["auth"]["type"], "gemini-api-key",
            "direct Provider Profiles authenticate with GEMINI_API_KEY"
        );
        assert!(
            !overlay.contains_secret_reference,
            "the credential itself stays in the environment, not in this file"
        );
        // With no endpoint there is nothing to allowlist, so no gateway
        // environment is projected.
        assert!(antigravity_gateway_env(None, &binding, None, &descriptor, &provider).is_empty());

        // Every other Agent keeps exactly the overlays its provider control
        // described.
        let kimi = vibex_core::catalog_projection_descriptors()
            .unwrap()
            .into_iter()
            .find(|descriptor| descriptor.route.agent_id.as_str() == "kimi")
            .unwrap();
        let (kimi_provider, _, kimi_binding) = typed_projection_fixture(&kimi);
        assert!(
            agent_specific_overlays(
                &kimi,
                &kimi_provider,
                &kimi_binding,
                kimi_provider.endpoints.first(),
                kimi_binding.configured_models.first(),
                Some("KIMI_API_KEY"),
            )
            .unwrap()
            .is_empty()
        );
    }

    #[test]
    fn antigravity_uses_high_as_the_initial_runtime_variant() {
        let descriptor = vibex_core::catalog_projection_descriptors()
            .unwrap()
            .into_iter()
            .find(|descriptor| descriptor.route.agent_id.as_str() == "antigravity")
            .unwrap();
        let (provider, _, binding) = typed_projection_fixture(&descriptor);
        let mut model = binding.configured_models[0].clone();

        // Built-in Antigravity thinking families default to `-high` unless
        // already suffixed.
        model.agent_model_id = "gemini-3.7-flash".to_string();
        assert_eq!(
            projected_runtime_model_id(&provider, &descriptor, &model),
            "gemini-3.7-flash-high"
        );

        model.agent_model_id = "gemini-4-neon".to_string();
        assert_eq!(
            projected_runtime_model_id(&provider, &descriptor, &model),
            "gemini-4-neon-high"
        );

        model.agent_model_id = "gemini-3.7-flash-medium".to_string();
        assert_eq!(
            projected_runtime_model_id(&provider, &descriptor, &model),
            "gemini-3.7-flash-medium"
        );

        model.agent_model_id = "gemini-4-neon-extra_high".to_string();
        assert_eq!(
            projected_runtime_model_id(&provider, &descriptor, &model),
            "gemini-4-neon-extra_high"
        );

        // Antigravity 1.5.x unified CLI advertises `-xhigh` alongside legacy `-extra_high`.
        model.agent_model_id = "gemini-4-neon-xhigh".to_string();
        assert_eq!(
            projected_runtime_model_id(&provider, &descriptor, &model),
            "gemini-4-neon-xhigh"
        );
        assert_eq!(
            antigravity_thinking_family("gemini-4-neon-xhigh"),
            Some("gemini-4-neon")
        );
        assert_eq!(
            antigravity_thinking_levels("gemini-4-neon-xhigh"),
            &["low", "medium", "high", "extra_high"]
        );

        model.agent_model_id = "gemini-4-hydrogen-xhigh".to_string();
        assert_eq!(
            projected_runtime_model_id(&provider, &descriptor, &model),
            "gemini-4-hydrogen-xhigh"
        );

        model.agent_model_id = "gemini-helium-xhigh".to_string();
        assert_eq!(
            projected_runtime_model_id(&provider, &descriptor, &model),
            "gemini-helium-xhigh"
        );
        assert_eq!(
            antigravity_thinking_family("gemini-helium-xhigh"),
            Some("gemini-helium")
        );
        assert_eq!(
            antigravity_thinking_levels("gemini-helium-xhigh"),
            &["low", "medium", "high", "extra_high"]
        );

        // Custom, namespaced, and route-group model ids are NOT in
        // `agy_acp_server`'s metadata map and must stay verbatim.
        for verbatim in [
            "models/any/gemini-4-neon",
            "any/gemini-4-neon",
            "group/model_route_x/deepseek-v4.1-flash",
            "gemini-2.5-pro",
            "agent-model",
        ] {
            model.agent_model_id = verbatim.to_string();
            assert_eq!(
                projected_runtime_model_id(&provider, &descriptor, &model),
                verbatim,
                "custom model id must not receive a synthetic thinking suffix"
            );
            assert!(
                antigravity_thinking_levels(verbatim).is_empty(),
                "custom model {verbatim} must not advertise synthetic thinking levels"
            );
        }

        assert_eq!(
            antigravity_thinking_levels("gemini-4-neon"),
            &["low", "medium", "high", "extra_high"]
        );
        assert_eq!(
            antigravity_thinking_levels("gemini-4-hydrogen-high"),
            &["low", "medium", "high", "extra_high"]
        );
        assert_eq!(
            antigravity_thinking_levels("gemini-3.1-pro"),
            &["low", "high"]
        );
        assert_eq!(
            antigravity_thinking_levels("gemini-3.7-flash"),
            &["low", "medium", "high"]
        );
    }

    #[test]
    fn hermes_protocol_modes_are_exact_and_secret_is_materialized_only_privately() {
        for (protocol, expected_mode) in [
            (
                vibex_core::WIRE_PROTOCOL_OPENAI_CHAT_COMPLETIONS,
                "chat_completions",
            ),
            (
                vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES,
                "anthropic_messages",
            ),
            (
                vibex_core::WIRE_PROTOCOL_OPENAI_RESPONSES,
                "codex_responses",
            ),
            (
                vibex_core::WIRE_PROTOCOL_AWS_BEDROCK_CONVERSE,
                "bedrock_converse",
            ),
        ] {
            let model = AgentConfiguredModelBinding {
                id: AgentConfiguredModelBindingId::new(),
                provider_model_id: "provider-model".to_string(),
                agent_model_id: "agent-model".to_string(),
                wire_protocol_id: protocol.to_string(),
                sdk_adapter_id: None,
                deployment: None,
                enabled: true,
                process_scoped: true,
            };
            assert_eq!(hermes_api_mode(Some(&model)), expected_mode);
        }

        let descriptor = vibex_core::catalog_projection_descriptors()
            .unwrap()
            .into_iter()
            .find(|descriptor| descriptor.route.agent_id.as_str() == "hermes")
            .unwrap();
        let (mut provider, runtime, binding) = typed_projection_fixture(&descriptor);
        assert_eq!(
            projected_runtime_model_id(&provider, &descriptor, &binding.configured_models[0]),
            "custom:agent-model"
        );
        let mut prequalified = binding.configured_models[0].clone();
        prequalified.agent_model_id = "custom:agent-model".to_string();
        assert_eq!(
            projected_runtime_model_id(&provider, &descriptor, &prequalified),
            "custom:agent-model"
        );
        let lookup_key = format!("hermes-materialize-{}", RequestId::new());
        let secret_value = "hermes-private-secret";
        let AgentCredential::ApiKey { secret, .. } = &mut provider.credentials[0].credential else {
            panic!("Hermes fixture must use an API key")
        };
        secret.backend = ProviderSecretBackend::OsKeychain;
        secret.setup_state = ProviderSecretSetupState::Available;
        secret.lookup_key = lookup_key.clone();

        let plan = AgentProviderProjectionEngine::plan(
            &provider,
            &runtime,
            &binding,
            &descriptor,
            "hermes-secret",
        )
        .unwrap();
        assert!(plan.overlay_files[0].contains_secret_reference);
        assert!(!plan.overlay_files[0].content.contains(secret_value));
        assert!(!format!("{plan:?}").contains(secret_value));

        secrets::store_provider_secret(&lookup_key, secret_value).unwrap();
        let runtime_root = tempdir().unwrap();
        let resolved = AgentProviderProjectionEngine::resolve_and_materialize(
            &plan,
            runtime_root.path(),
            "hermes-secret",
        )
        .unwrap();
        let materialized = fs::read_to_string(&resolved.overlay_files[0]).unwrap();
        let yaml: serde_yaml::Value = serde_yaml::from_str(&materialized).unwrap();
        assert_eq!(yaml["custom_providers"][0]["api_key"], secret_value);
        assert!(!materialized.contains(OVERLAY_SECRET_PLACEHOLDER_PREFIX));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&resolved.overlay_files[0])
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
        secrets::delete_provider_secret(&lookup_key).unwrap();
    }

    #[test]
    fn selected_endpoint_prefers_protocol_match_and_rejects_override_mismatch() {
        let (mut provider, _, mut binding, _) =
            fixture(ConfigOverlayStrategy::StructuredJsonOverlay);
        provider.endpoints = vec![
            ModelProviderEndpoint {
                id: "fallback".to_string(),
                kind: ModelProviderEndpointKind::Api,
                url: "https://fallback.example.invalid/v1".to_string(),
                wire_protocol_id: None,
            },
            ModelProviderEndpoint {
                id: "google".to_string(),
                kind: ModelProviderEndpointKind::Api,
                url: "https://google.example.invalid/v1beta".to_string(),
                wire_protocol_id: Some(vibex_core::WIRE_PROTOCOL_GOOGLE_GENERATIVE_AI.to_string()),
            },
        ];
        binding.configured_models[0].wire_protocol_id =
            vibex_core::WIRE_PROTOCOL_GOOGLE_GENERATIVE_AI.to_string();
        let model = binding.configured_models.first().unwrap();
        assert_eq!(
            selected_endpoint(&provider, &binding, Some(model))
                .unwrap()
                .map(|endpoint| endpoint.id.as_str()),
            Some("google")
        );

        binding.projection_overrides.endpoint_id = Some("fallback".to_string());
        assert_eq!(
            selected_endpoint(&provider, &binding, Some(model))
                .unwrap()
                .map(|endpoint| endpoint.id.as_str()),
            Some("fallback")
        );
        binding.projection_overrides.endpoint_id = Some("google".to_string());
        binding.configured_models[0].wire_protocol_id =
            vibex_core::WIRE_PROTOCOL_AWS_BEDROCK_CONVERSE.to_string();
        assert_eq!(
            selected_endpoint(&provider, &binding, binding.configured_models.first())
                .unwrap_err()
                .code,
            "agent_projection_endpoint_protocol_mismatch"
        );
    }

    #[test]
    fn exact_conservative_evidence_never_promotes_a_binding_to_ready() {
        let (_, _, mut binding, mut descriptor) =
            fixture(ConfigOverlayStrategy::StructuredJsonOverlay);

        descriptor.evidence.state = ProjectionEvidenceState::Documented;
        assert_eq!(
            status_for_resolution(ProjectionDescriptorMatch::Exact, &descriptor),
            AgentModelProviderBindingStatus::Unverified
        );
        binding.verification = verification_from_descriptor(&descriptor);
        binding.projection_fingerprint = Some("sha256:active".to_string());
        apply_stale_state(
            &mut binding,
            "sha256:next",
            ProjectionDescriptorMatch::Exact,
        );
        assert_eq!(binding.status, AgentModelProviderBindingStatus::Unverified);
        assert_eq!(
            binding.verification.state,
            ProjectionEvidenceState::Documented
        );
        assert!(binding.projection_fingerprint.is_none());

        descriptor.evidence.state = ProjectionEvidenceState::Unverified;
        assert_eq!(
            status_for_resolution(ProjectionDescriptorMatch::Exact, &descriptor),
            AgentModelProviderBindingStatus::Unverified
        );
        binding.verification = verification_from_descriptor(&descriptor);
        binding.projection_fingerprint = Some("sha256:active".to_string());
        apply_stale_state(
            &mut binding,
            "sha256:next",
            ProjectionDescriptorMatch::Exact,
        );
        assert_eq!(binding.status, AgentModelProviderBindingStatus::Unverified);
        assert!(binding.projection_fingerprint.is_none());

        descriptor.evidence.state = ProjectionEvidenceState::Unsupported;
        assert_eq!(
            status_for_resolution(ProjectionDescriptorMatch::Exact, &descriptor),
            AgentModelProviderBindingStatus::Unsupported
        );
        binding.verification = verification_from_descriptor(&descriptor);
        binding.projection_fingerprint = Some("sha256:active".to_string());
        apply_stale_state(
            &mut binding,
            "sha256:next",
            ProjectionDescriptorMatch::Exact,
        );
        assert_eq!(binding.status, AgentModelProviderBindingStatus::Unsupported);
        assert!(binding.projection_fingerprint.is_none());
    }

    #[test]
    fn overlay_rejects_parent_escape_and_symlink() {
        let dir = tempdir().unwrap();
        let root = dir.path().join("runtime");
        ensure_private_directory(&root).unwrap();
        assert_eq!(
            safe_overlay_path(&root, "../outside.json")
                .unwrap_err()
                .code,
            "agent_projection_overlay_path_unsafe"
        );
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.path().join("outside"), root.join("config.toml"))
                .unwrap();
            assert_eq!(
                safe_overlay_path(&root, "config.toml").unwrap_err().code,
                "agent_projection_overlay_symlink_rejected"
            );
        }
    }

    #[test]
    fn process_scoped_changes_affect_fingerprint_but_workspace_key_does_not() {
        let (provider, runtime, mut binding, descriptor) =
            fixture(ConfigOverlayStrategy::StructuredTomlOverlay);
        let first = AgentProviderProjectionEngine::plan(
            &provider,
            &runtime,
            &binding,
            &descriptor,
            "workspace-a",
        )
        .unwrap();
        let other_workspace = AgentProviderProjectionEngine::plan(
            &provider,
            &runtime,
            &binding,
            &descriptor,
            "workspace-b",
        )
        .unwrap();
        assert_eq!(first.fingerprint, other_workspace.fingerprint);
        binding.configured_models[0].agent_model_id = "model-b".to_string();
        let changed = AgentProviderProjectionEngine::plan(
            &provider,
            &runtime,
            &binding,
            &descriptor,
            "workspace-a",
        )
        .unwrap();
        assert_ne!(first.fingerprint, changed.fingerprint);
    }

    #[test]
    fn secret_resolution_is_late_and_debug_preview_remain_redacted() {
        let (mut provider, runtime, binding, mut descriptor) =
            fixture(ConfigOverlayStrategy::StructuredJsonOverlay);
        let secret_value = "projection-secret-must-not-leak";
        let lookup_key = format!("projection-test-{}", RequestId::new());
        let credential_id = RequestId::new();
        provider.credentials = vec![ModelProviderCredentialReference {
            id: credential_id.clone(),
            display_name: "Test API key".to_string(),
            masked_hint: String::new(),
            status: AgentCredentialStatus::Ready,
            credential: AgentCredential::ApiKey {
                secret: vibex_core::ProjectionSecretReference {
                    id: credential_id,
                    backend: ProviderSecretBackend::OsKeychain,
                    setup_state: ProviderSecretSetupState::Available,
                    lookup_key: lookup_key.clone(),
                    redacted_hint: "configured".to_string(),
                    revision: 1,
                    legacy_secret_reference_id: None,
                },
                target_hint: Some("FAKE_API_KEY".to_string()),
            },
            revision: 1,

            models: Vec::new(),
            proxy_url: None,
        }];
        descriptor.credential_control = AgentCredentialControl::Environment {
            secret_env_key: "FAKE_API_KEY".to_string(),
            accepted_secret_kinds: vec![ProviderSecretKind::ApiKey],
        };
        descriptor.credential_kinds = vec![AgentCredentialKind::ApiKey];

        let plan = AgentProviderProjectionEngine::plan(
            &provider,
            &runtime,
            &binding,
            &descriptor,
            "workspace-late-secret",
        )
        .unwrap();
        assert_eq!(plan.secret_env.len(), 1);
        assert!(!format!("{plan:?}").contains(secret_value));
        assert!(
            !serde_json::to_string(&plan.preview)
                .unwrap()
                .contains(&lookup_key)
        );

        secrets::store_provider_secret(&lookup_key, secret_value).unwrap();
        let dir = tempdir().unwrap();
        let resolved = AgentProviderProjectionEngine::resolve_and_materialize(
            &plan,
            dir.path(),
            "workspace-late-secret",
        )
        .unwrap();
        assert_eq!(resolved.secret_env[0].value.expose(), secret_value);
        assert!(!format!("{resolved:?}").contains(secret_value));
        assert!(!format!("{:?}", resolved.secret_env).contains(secret_value));
        secrets::delete_provider_secret(&lookup_key).unwrap();
    }

    /// Repairing how a Provider is reached must let its rejected Key be tried
    /// again; renaming the Provider must not.
    #[test]
    fn provider_auth_surface_update_clears_an_authentication_failure() {
        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let provider = service
            .create_model_provider_profile(ModelProviderProfileCreateRequest {
                display_name: "Free".to_string(),
                vendor_hint: None,
                endpoints: vec![ModelProviderEndpoint {
                    id: "api".to_string(),
                    kind: ModelProviderEndpointKind::Api,
                    url: "https://old.example.invalid/v1".to_string(),
                    wire_protocol_id: None,
                }],
                proxy_policy: ModelProviderProxyPolicy::InheritSystem,
                credentials: Vec::new(),
                configured_models: vec![ModelProviderCatalogEntry {
                    id: "deepseek-v4.1-flash".to_string(),
                    display_name: None,
                    enabled: true,
                    metadata: Vec::new(),
                    capabilities: Default::default(),
                }],
                default_model_id: Some("deepseek-v4.1-flash".to_string()),
                headers: Vec::new(),
                status: ModelProviderProfileStatus::Enabled,
                metadata: Default::default(),
            })
            .unwrap();
        let provider = service
            .add_model_provider_credential(vibex_core::AddModelProviderCredentialRequest {
                model_provider_profile_id: provider.id.clone(),
                display_name: None,
                value: "sk-original".to_string(),
            })
            .unwrap();
        let credential = provider.credentials[0].id.clone();
        {
            let connection = service.open_connection().unwrap();
            let mut state =
                vibex_core::ModelProviderAccountState::ready(provider.id.clone(), credential);
            state.cooldown_reason = Some(vibex_core::GatewayFailureKind::Auth);
            state.consecutive_failures = 1;
            ModelProviderAccountStateRepository::upsert(&connection, &state).unwrap();
        }

        // A cosmetic edit keeps the old verdict: the Key was not retried.
        let mut renamed = provider.clone();
        renamed.display_name = "Free renamed".to_string();
        renamed.metadata.note = Some("cosmetic note".to_string());
        let renamed = service
            .update_model_provider_profile(ModelProviderProfileUpdateRequest {
                profile: renamed,
                expected_revision: provider.revision,
            })
            .unwrap();
        {
            let connection = service.open_connection().unwrap();
            let states =
                ModelProviderAccountStateRepository::list(&connection, &renamed.id).unwrap();
            assert_eq!(
                states[0].cooldown_reason,
                Some(vibex_core::GatewayFailureKind::Auth)
            );
        }

        // Repairing the endpoint makes that verdict stale, so the Key is tried
        // again instead of staying invalid until the Secret is replaced.
        let mut repaired = renamed.clone();
        repaired.endpoints[0].url = "https://new.example.invalid/v1".to_string();
        let repaired = service
            .update_model_provider_profile(ModelProviderProfileUpdateRequest {
                profile: repaired,
                expected_revision: renamed.revision,
            })
            .unwrap();
        let connection = service.open_connection().unwrap();
        let states = ModelProviderAccountStateRepository::list(&connection, &repaired.id).unwrap();
        assert!(
            states[0].is_ready_at(vibex_core::unix_timestamp_ms()),
            "repairing the endpoint must clear the stale auth verdict: {states:?}"
        );
    }

    #[test]
    fn shared_provider_endpoint_update_marks_only_affected_binding_stale() {
        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let provider = service
            .create_model_provider_profile(ModelProviderProfileCreateRequest {
                display_name: "Shared gateway".to_string(),
                vendor_hint: Some("shared".to_string()),
                endpoints: vec![
                    ModelProviderEndpoint {
                        id: "claude-api".to_string(),
                        kind: ModelProviderEndpointKind::Api,
                        url: "https://claude.example.invalid/v1".to_string(),
                        wire_protocol_id: Some(
                            vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES.to_string(),
                        ),
                    },
                    ModelProviderEndpoint {
                        id: "codex-api".to_string(),
                        kind: ModelProviderEndpointKind::Api,
                        url: "https://codex.example.invalid/v1".to_string(),
                        wire_protocol_id: Some(
                            vibex_core::WIRE_PROTOCOL_OPENAI_RESPONSES.to_string(),
                        ),
                    },
                ],
                proxy_policy: ModelProviderProxyPolicy::InheritSystem,
                credentials: Vec::new(),
                configured_models: Vec::new(),
                default_model_id: None,
                headers: Vec::new(),
                status: ModelProviderProfileStatus::Enabled,
                metadata: Default::default(),
            })
            .unwrap();

        let runtime_request = |agent_id: &str, adapter_id: &str, adapter_version: &str| {
            let mut runtime_dependencies = BTreeMap::new();
            let agent_version = if agent_id == "codex" {
                runtime_dependencies.insert("@openai/codex".to_string(), "0.180.0".to_string());
                Some("0.180.0".to_string())
            } else {
                None
            };
            AgentRuntimeProfileCreateRequest {
                version_identity: AgentRuntimeVersionIdentity {
                    route: AgentRuntimeRouteKey {
                        agent_id: AgentId::parse(agent_id).unwrap(),
                        transport_kind: TransportKind::Acp,
                        adapter_id: AcpAdapterId::parse(adapter_id).unwrap(),
                    },
                    adapter_version: Some(adapter_version.to_string()),
                    agent_version,
                    runtime_dependencies,
                    source: AgentVersionSource::Managed,
                },
                command: adapter_id.to_string(),
                args: Vec::new(),
                safe_env_references: Vec::new(),
                cwd_template: Some("{workspaceRoot}".to_string()),
                process_strategy: AcpProcessStrategy::PerSession,
                runtime_home_strategy: AgentRuntimeHomeStrategy::VibexPrivate,
                host_capabilities: AgentHostCapabilities::default(),
                resource_policy: AgentRuntimeResourcePolicy {
                    sandbox: ProviderSandboxDefaults::workspace_write_ask_on_risk(),
                    network: ProviderNetworkDefaults::local_default(),
                    permissions: ProviderPermissionDefaults::ask_on_risk(),
                },
                models: Vec::new(),
                modes: Vec::new(),
                features: Vec::new(),
                disabled_tools: Vec::new(),
            }
        };
        let claude_runtime = service
            .create_agent_runtime_profile(runtime_request("claude", "claude-agent-acp", "0.71.0"))
            .unwrap();
        let codex_runtime = service
            .create_agent_runtime_profile(runtime_request("codex", "codex-acp", "2.18.0"))
            .unwrap();
        for (agent_id, runtime, descriptor_id, endpoint_id) in [
            (
                "claude",
                claude_runtime,
                vibex_core::CLAUDE_PROJECTION_DESCRIPTOR_ID,
                "claude-api",
            ),
            (
                "codex",
                codex_runtime,
                vibex_core::CODEX_PROJECTION_DESCRIPTOR_ID,
                "codex-api",
            ),
        ] {
            service
                .create_agent_model_provider_binding(AgentModelProviderBindingCreateRequest {
                    agent_id: AgentId::parse(agent_id).unwrap(),
                    runtime_profile_id: runtime.id,
                    model_provider_profile_id: provider.id.clone(),
                    projection_descriptor_id: AgentProviderProjectionDescriptorId::parse(
                        descriptor_id,
                    )
                    .unwrap(),
                    projection_overrides: AgentProviderProjectionOverrides {
                        endpoint_id: Some(endpoint_id.to_string()),
                        ..AgentProviderProjectionOverrides::default()
                    },
                    configured_models: Vec::new(),
                    account_alias: None,
                    reasoning_effort: None,
                    provider_options: vibex_core::ProviderOptions::empty(),
                })
                .unwrap();
        }

        let mut metadata_only = provider;
        let metadata_revision = metadata_only.revision;
        metadata_only.revision = metadata_revision.saturating_add(1);
        metadata_only
            .configured_models
            .push(ModelProviderCatalogEntry {
                id: "unused-disabled-model".to_string(),
                display_name: Some("Unused".to_string()),
                enabled: false,
                metadata: Vec::new(),
                capabilities: Default::default(),
            });
        let mut updated = service
            .update_model_provider_profile(ModelProviderProfileUpdateRequest {
                profile: metadata_only,
                expected_revision: metadata_revision,
            })
            .unwrap();
        let ready = service
            .list_agent_model_provider_bindings(AgentModelProviderBindingListRequest {
                agent_id: None,
                model_provider_profile_id: Some(updated.id.clone()),
            })
            .unwrap();
        assert!(
            ready
                .iter()
                .all(|binding| binding.status == AgentModelProviderBindingStatus::Ready)
        );

        let endpoint_revision = updated.revision;
        updated.revision = endpoint_revision.saturating_add(1);
        updated.endpoints[0].url = "https://claude-new.example.invalid/v1".to_string();
        let updated = service
            .update_model_provider_profile(ModelProviderProfileUpdateRequest {
                profile: updated,
                expected_revision: endpoint_revision,
            })
            .unwrap();
        let bindings = service
            .list_agent_model_provider_bindings(AgentModelProviderBindingListRequest {
                agent_id: None,
                model_provider_profile_id: Some(updated.id),
            })
            .unwrap();
        assert_eq!(bindings.len(), 2);
        assert_eq!(
            bindings
                .iter()
                .find(|binding| binding.agent_id.as_str() == "claude")
                .unwrap()
                .status,
            AgentModelProviderBindingStatus::StaleRestartRequired
        );
        assert_eq!(
            bindings
                .iter()
                .find(|binding| binding.agent_id.as_str() == "codex")
                .unwrap()
                .status,
            AgentModelProviderBindingStatus::Ready
        );
    }

    #[test]
    fn model_provider_update_derives_next_revision_from_expected_revision() {
        let dir = tempdir().unwrap();
        let service = ProviderConfigService::new(dir.path().join("vibex.db"));
        let created = service
            .create_model_provider_profile(ModelProviderProfileCreateRequest {
                display_name: "Revision test".to_string(),
                vendor_hint: None,
                endpoints: Vec::new(),
                proxy_policy: ModelProviderProxyPolicy::InheritSystem,
                credentials: Vec::new(),
                configured_models: Vec::new(),
                default_model_id: None,
                headers: Vec::new(),
                status: ModelProviderProfileStatus::Enabled,
                metadata: Default::default(),
            })
            .unwrap();

        // Clients submit the version they read in the profile and the
        // compare-and-swap token separately; the service derives the stored
        // replacement revision.
        let mut update = created.clone();
        update.display_name = "Revision test updated".to_string();
        let updated = service
            .update_model_provider_profile(ModelProviderProfileUpdateRequest {
                profile: update,
                expected_revision: created.revision,
            })
            .unwrap();

        assert_eq!(updated.display_name, "Revision test updated");
        assert_eq!(updated.revision, created.revision + 1);
    }

    /// Vibex owns the Agent's install, so the managed overlay switches grok's
    /// own updater off. Otherwise a background self-update can replace the
    /// binary a live ACP session was launched from, which is the same failure
    /// the other managed Agents already avoid.
    #[test]
    fn grok_overlay_switches_the_agents_own_updater_off() {
        let (provider, _, binding, _) = fixture(ConfigOverlayStrategy::GrokToml);
        let overlay = build_overlay(
            &ConfigOverlayStrategy::GrokToml,
            &provider,
            &binding,
            provider.endpoints.first(),
            None,
            Some("VIBEX_GROK_API_KEY"),
        )
        .unwrap();
        assert_eq!(overlay.relative_path, "config.toml");
        assert!(
            overlay.content.contains("auto_update = false"),
            "grok overlay must pin the updater off:\n{}",
            overlay.content
        );
        // The section it lives in is grok's, and the projection keeps writing
        // its own tables beside it.
        assert!(overlay.content.contains("[cli]"), "{}", overlay.content);
        assert!(overlay.content.contains("[models]"), "{}", overlay.content);
    }

    /// Each Agent exposes its own protocol vocabulary, and every selector must
    /// project the Model's declared wire protocol rather than a fixed default.
    #[test]
    fn agent_protocol_selectors_follow_the_declared_wire_protocol() {
        use vibex_core::{
            WIRE_PROTOCOL_ANTHROPIC_MESSAGES, WIRE_PROTOCOL_AWS_BEDROCK_CONVERSE,
            WIRE_PROTOCOL_GOOGLE_GENERATIVE_AI, WIRE_PROTOCOL_GOOGLE_VERTEX,
            WIRE_PROTOCOL_OPENAI_CHAT_COMPLETIONS,
        };

        let (_, _, binding, _) = fixture(ConfigOverlayStrategy::GrokToml);
        let base = binding.configured_models[0].clone();
        let with = |protocol: &str| {
            let mut model = base.clone();
            model.wire_protocol_id = protocol.to_string();
            model
        };

        // grok: `api_backend` defaults to chat_completions upstream, so an
        // undeclared protocol must not be pinned to `responses`.
        assert_eq!(grok_api_backend(None), "chat_completions");
        assert_eq!(
            grok_api_backend(Some(&with(WIRE_PROTOCOL_OPENAI_CHAT_COMPLETIONS))),
            "chat_completions"
        );
        assert_eq!(
            grok_api_backend(Some(&with(WIRE_PROTOCOL_OPENAI_RESPONSES))),
            "responses"
        );
        assert_eq!(
            grok_api_backend(Some(&with(WIRE_PROTOCOL_ANTHROPIC_MESSAGES))),
            "messages"
        );

        // Copilot CLI splits its BYOK switch across a provider type and a wire
        // API; both must follow the Model.
        assert_eq!(copilot_provider_type(None), "openai");
        assert_eq!(copilot_wire_api(None), "completions");
        assert_eq!(
            copilot_provider_type(Some(&with(WIRE_PROTOCOL_ANTHROPIC_MESSAGES))),
            "anthropic"
        );
        assert_eq!(
            copilot_wire_api(Some(&with(WIRE_PROTOCOL_ANTHROPIC_MESSAGES))),
            "completions"
        );
        assert_eq!(
            copilot_wire_api(Some(&with(WIRE_PROTOCOL_OPENAI_RESPONSES))),
            "responses"
        );

        // Kimi Code CLI names each chat provider in its `type` key.
        assert_eq!(
            kimi_provider_type(&with(WIRE_PROTOCOL_OPENAI_CHAT_COMPLETIONS)),
            "openai"
        );
        assert_eq!(
            kimi_provider_type(&with(WIRE_PROTOCOL_OPENAI_RESPONSES)),
            "openai_responses"
        );
        assert_eq!(
            kimi_provider_type(&with(WIRE_PROTOCOL_ANTHROPIC_MESSAGES)),
            "anthropic"
        );
        assert_eq!(
            kimi_provider_type(&with(WIRE_PROTOCOL_GOOGLE_GENERATIVE_AI)),
            "google-genai"
        );

        // pi names the protocol implementation directly in `models.json`.
        assert_eq!(
            pi_api_kind(Some(&with(WIRE_PROTOCOL_GOOGLE_GENERATIVE_AI))),
            "google-generative-ai"
        );
        assert_eq!(
            pi_api_kind(Some(&with(WIRE_PROTOCOL_GOOGLE_VERTEX))),
            "google-vertex"
        );
        assert_eq!(
            pi_api_kind(Some(&with(WIRE_PROTOCOL_AWS_BEDROCK_CONVERSE))),
            "bedrock-converse-stream"
        );

        // OpenCode namespaces its generated provider id by protocol and loads
        // a different AI SDK adapter per protocol.
        assert_eq!(
            opencode_provider_identity("vibex", &with(WIRE_PROTOCOL_GOOGLE_VERTEX)).0,
            "vibex-google-vertex"
        );

        // The Provider endpoint key for the Gemini-shaped Agents changes with
        // the protocol, otherwise a Vertex Model keeps writing the
        // first-party origin variable.
        let registry = vibex_core::AgentProviderProjectionRegistry::builtin().unwrap();
        for agent_id in ["gemini", "antigravity"] {
            let descriptor = registry
                .descriptors()
                .find(|descriptor| descriptor.route.agent_id.as_str() == agent_id)
                .cloned()
                .unwrap();
            assert_eq!(
                environment_base_url_key(&descriptor, None, "GOOGLE_GEMINI_BASE_URL"),
                "GOOGLE_GEMINI_BASE_URL"
            );
            assert_eq!(
                environment_base_url_key(
                    &descriptor,
                    Some(&with(WIRE_PROTOCOL_GOOGLE_VERTEX)),
                    "GOOGLE_GEMINI_BASE_URL"
                ),
                "GOOGLE_VERTEX_BASE_URL"
            );
        }
        assert_eq!(
            environment_base_url_key(
                &provider_descriptor("copilot"),
                Some(&with(WIRE_PROTOCOL_GOOGLE_VERTEX)),
                "COPILOT_PROVIDER_BASE_URL"
            ),
            "COPILOT_PROVIDER_BASE_URL"
        );
    }

    /// `COPILOT_PROVIDER_BASE_URL` only enables BYOK mode; the CLI keeps its
    /// OpenAI/Completions default until the type and wire API are supplied.
    #[test]
    fn copilot_projection_carries_the_byok_type_and_wire_api() {
        use vibex_core::{
            WIRE_PROTOCOL_ANTHROPIC_MESSAGES, WIRE_PROTOCOL_OPENAI_CHAT_COMPLETIONS,
            WIRE_PROTOCOL_OPENAI_RESPONSES,
        };

        let descriptor = provider_descriptor("copilot");
        let (provider, _, binding, _) = fixture(ConfigOverlayStrategy::StructuredJsonOverlay);
        let base = binding.configured_models[0].clone();

        for (protocol, expected_type, expected_wire) in [
            (
                WIRE_PROTOCOL_OPENAI_CHAT_COMPLETIONS,
                "openai",
                "completions",
            ),
            (WIRE_PROTOCOL_OPENAI_RESPONSES, "openai", "responses"),
            (WIRE_PROTOCOL_ANTHROPIC_MESSAGES, "anthropic", "completions"),
        ] {
            let mut model = base.clone();
            model.wire_protocol_id = protocol.to_string();
            let mut env = BTreeMap::new();
            apply_agent_projection_defaults(
                &descriptor,
                &provider,
                &binding,
                Some(&model),
                None,
                &mut env,
            );
            assert_eq!(
                env.get("COPILOT_PROVIDER_TYPE").map(String::as_str),
                Some(expected_type),
                "protocol {protocol}"
            );
            assert_eq!(
                env.get("COPILOT_PROVIDER_WIRE_API").map(String::as_str),
                Some(expected_wire),
                "protocol {protocol}"
            );
        }
    }

    /// Cline's bridge reads `CLINE_PROVIDER` / `CLINE_MODEL` from the
    /// environment and ignores the profile's base URL, so the descriptor pins
    /// the endpoint it actually calls and projects no provider store.
    #[test]
    fn cline_projection_pins_the_agent_endpoint_and_selects_the_provider_id() {
        use vibex_core::{
            AgentProviderControl, WIRE_PROTOCOL_ANTHROPIC_MESSAGES,
            WIRE_PROTOCOL_OPENAI_CHAT_COMPLETIONS, WIRE_PROTOCOL_OPENAI_RESPONSES,
        };

        let descriptor = provider_descriptor("cline");
        assert_eq!(
            descriptor.provider_control,
            AgentProviderControl::ManagedConfigOverlay {
                strategy: ConfigOverlayStrategy::ClineProvidersJson,
            }
        );
        let (provider, runtime, binding) = typed_projection_fixture(&descriptor);
        let base = binding.configured_models[0].clone();

        for (protocol, expected_provider) in [
            (WIRE_PROTOCOL_OPENAI_CHAT_COMPLETIONS, "openai-compatible"),
            (WIRE_PROTOCOL_OPENAI_RESPONSES, "openai-compatible"),
        ] {
            let mut model = base.clone();
            model.wire_protocol_id = protocol.to_string();
            let mut binding = binding.clone();
            binding.configured_models = vec![model.clone()];
            let plan = AgentProviderProjectionEngine::plan(
                &provider,
                &runtime,
                &binding,
                &descriptor,
                "cline-fixed-endpoint",
            )
            .unwrap();

            // The endpoint reaches Cline through its provider store, because
            // `CLINE_API_BASE_URL` and the ACP option surface offer no base URL
            // and `openai-native` would ignore one anyway. Without this overlay
            // every Cline call left for api.openai.com.
            assert_eq!(plan.overlay_files.len(), 1);
            let store = &plan.overlay_files[0];
            assert_eq!(store.relative_path, "settings/providers.json");
            let stored: serde_json::Value = serde_json::from_str(&store.content).unwrap();
            assert_eq!(stored["lastUsedProvider"], expected_provider);
            let settings = &stored["providers"][expected_provider]["settings"];
            assert_eq!(settings["baseUrl"], "https://provider.example.invalid/v1/");
            assert_eq!(settings["model"], "agent-model");
            assert_eq!(
                settings["apiKey"],
                overlay_secret_placeholder("CLINE_API_KEY")
            );

            let mut env = BTreeMap::new();
            apply_agent_projection_defaults(
                &descriptor,
                &provider,
                &binding,
                Some(&model),
                None,
                &mut env,
            );
            assert_eq!(
                env.get("CLINE_PROVIDER").map(String::as_str),
                Some(expected_provider)
            );
            assert_eq!(
                env.get("CLINE_MODEL").map(String::as_str),
                Some("agent-model")
            );
        }

        // A protocol Cline cannot express through a provider id must not
        // produce one.
        let mut anthropic = base.clone();
        anthropic.wire_protocol_id = WIRE_PROTOCOL_ANTHROPIC_MESSAGES.to_string();
        assert!(cline_provider_id(Some(&anthropic)).is_none());
    }

    /// A binding with no Model is a scaffold, not a mistake.
    ///
    /// Enabling a catalog Agent seeds an internal ACP Profile so a session can
    /// start before any Provider is configured. That row carries no Models, and
    /// the Config Center does not list it — but the version refresh reconciles
    /// it on every snapshot, so planning it used to fail with
    /// `agent_projection_cline_provider_unsupported` and took the whole
    /// management snapshot down with it. Every unrelated Config Center action
    /// then reported the error, which is what made a Prompt save look broken.
    #[test]
    fn cline_projection_accepts_a_binding_with_no_model() {
        let descriptor = provider_descriptor("cline");
        let (provider, runtime, binding) = typed_projection_fixture(&descriptor);
        let mut empty = binding.clone();
        empty.configured_models.clear();

        let plan = AgentProviderProjectionEngine::plan(
            &provider,
            &runtime,
            &empty,
            &descriptor,
            "cline-seeded-profile",
        )
        .expect("a Model-less binding is projected, not refused");

        // The store still carries the provider id and the endpoint, so a launch
        // from this scaffold is not left pointing at Cline's OpenAI default.
        assert_eq!(plan.overlay_files.len(), 1);
        let stored: serde_json::Value =
            serde_json::from_str(&plan.overlay_files[0].content).unwrap();
        assert_eq!(stored["lastUsedProvider"], "openai-compatible");
        let settings = &stored["providers"]["openai-compatible"]["settings"];
        assert_eq!(settings["baseUrl"], "https://provider.example.invalid/v1/");
        assert_eq!(
            settings["apiKey"],
            overlay_secret_placeholder("CLINE_API_KEY")
        );
        // No Model was selected, so none is invented.
        assert!(settings.get("model").is_none(), "{settings:?}");
        assert!(!plan.non_secret_env.contains_key("CLINE_MODEL"));
    }

    /// A Model Cline cannot express through a provider id is still a real
    /// mismatch. A stored binding can hold one — the descriptor's interface
    /// list only gates binding *validation*, not a row written before a
    /// protocol was removed — so the overlay must keep refusing it instead of
    /// silently storing a different provider.
    #[test]
    fn cline_projection_still_refuses_a_model_without_a_provider_id() {
        use vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES;

        let descriptor = provider_descriptor("cline");
        let (provider, _, binding) = typed_projection_fixture(&descriptor);
        let mut anthropic = binding.configured_models[0].clone();
        anthropic.wire_protocol_id = WIRE_PROTOCOL_ANTHROPIC_MESSAGES.to_string();

        // The selected Model is the one Cline cannot express, so the plan fails
        // rather than falling back to a Model the session would not select.
        let error = cline_overlay(
            &provider,
            &binding,
            provider.endpoints.first(),
            Some(&anthropic),
            "CLINE_API_KEY",
        )
        .unwrap_err();
        assert_eq!(error.code, "agent_projection_cline_provider_unsupported");

        // The same holds when the Model is only in the binding: no selection
        // falls back to the first *enabled* Model, which is this one.
        let mut stored = binding.clone();
        stored.configured_models = vec![anthropic];
        let error = cline_overlay(
            &provider,
            &stored,
            provider.endpoints.first(),
            None,
            "CLINE_API_KEY",
        )
        .unwrap_err();
        assert_eq!(error.code, "agent_projection_cline_provider_unsupported");
    }

    fn provider_descriptor(agent_id: &str) -> AgentProviderProjectionDescriptor {
        vibex_core::AgentProviderProjectionRegistry::builtin()
            .unwrap()
            .descriptors()
            .find(|descriptor| descriptor.route.agent_id.as_str() == agent_id)
            .cloned()
            .unwrap()
    }

    fn terminal_settings_projection(
        root: &std::path::Path,
        non_secret_env: BTreeMap<String, String>,
        secret_env: Vec<ResolvedProjectionSecretEnv>,
    ) -> ResolvedAgentProviderProjection {
        ResolvedAgentProviderProjection {
            binding_id: vibex_core::AgentModelProviderBindingId::new(),
            non_secret_env,
            secret_env,
            overlay_root: root.to_path_buf(),
            overlay_files: Vec::new(),
            process_args: Vec::new(),
            session_config: Vec::new(),
            effective_model: None,
            switch_behavior: ProviderSwitchBehavior::RestartAndResume,
            fingerprint: "sha256:terminal-settings".to_string(),
            session_env_keys: Vec::new(),
            session_header_env: Vec::new(),
        }
    }

    /// Claude Code only lets the profile win on the `--settings` tier, and the
    /// file that carries it must stay private because it holds the credential.
    #[test]
    fn claude_terminal_settings_restate_the_projection_environment_privately() {
        let root = tempdir().unwrap();
        let projection = terminal_settings_projection(
            root.path(),
            BTreeMap::from([
                (
                    "ANTHROPIC_BASE_URL".to_string(),
                    "https://claude.example.invalid".to_string(),
                ),
                (
                    "ANTHROPIC_CUSTOM_HEADERS".to_string(),
                    "X-Test: one".to_string(),
                ),
            ]),
            vec![ResolvedProjectionSecretEnv {
                key: "ANTHROPIC_AUTH_TOKEN".to_string(),
                value: ResolvedProjectionSecret("terminal-secret".to_string()),
            }],
        );

        let path = projection
            .write_claude_terminal_settings()
            .unwrap()
            .expect("a projection with environment writes the settings file");
        assert_eq!(path, root.path().join(CLAUDE_TERMINAL_SETTINGS_FILE));

        let settings: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            settings["env"]["ANTHROPIC_BASE_URL"],
            "https://claude.example.invalid"
        );
        assert_eq!(settings["env"]["ANTHROPIC_CUSTOM_HEADERS"], "X-Test: one");
        assert_eq!(settings["env"]["ANTHROPIC_AUTH_TOKEN"], "terminal-secret");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "the credential file must stay private");
        }
    }

    #[test]
    fn claude_terminal_settings_are_omitted_when_nothing_is_projected() {
        let root = tempdir().unwrap();
        let projection = terminal_settings_projection(root.path(), BTreeMap::new(), Vec::new());
        assert!(
            projection
                .write_claude_terminal_settings()
                .unwrap()
                .is_none(),
            "an empty projection must not write a settings file"
        );
        assert!(!root.path().join(CLAUDE_TERMINAL_SETTINGS_FILE).exists());
    }
}

#[cfg(test)]
mod shared_provider_launch_tests {
    use super::*;

    /// Binding a shared Provider gives the Agent a launchable row of its own.
    ///
    /// This is the reversal's real boundary today. A shared Provider is created
    /// without a legacy row on purpose — it belongs to no Agent and may carry
    /// several protocols, so which launch contract it corresponds to is
    /// undecidable then. Binding is the moment an Agent claims it, and
    /// `materialize_legacy_profile_for_agent` is what produces the row that
    /// Agent launches through.
    ///
    /// What the bind does *not* do is link the shared record back to that row:
    /// `legacy_provider_profile_id` is `UNIQUE`, and the compatibility sync
    /// already owns it with the row derived from the legacy id. Recording the
    /// gap here keeps the next reader from assuming the reverse projection can
    /// find a bound Agent's row.
    #[test]
    fn binding_a_shared_provider_gives_the_agent_a_launchable_row() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-shared-launch-{}",
            vibex_core::RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.db");
        let service = ProviderConfigService::new(&path);
        service.open_connection().unwrap();

        let shared = service
            .create_model_provider_profile(vibex_core::ModelProviderProfileCreateRequest {
                display_name: "Shared".to_string(),
                vendor_hint: None,
                endpoints: vec![vibex_core::ModelProviderEndpoint {
                    id: "api".to_string(),
                    kind: vibex_core::ModelProviderEndpointKind::Api,
                    url: "https://api.example.com".to_string(),
                    wire_protocol_id: Some(
                        vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES.to_string(),
                    ),
                }],
                proxy_policy: vibex_core::ModelProviderProxyPolicy::InheritSystem,
                credentials: Vec::new(),
                configured_models: vec![vibex_core::ModelProviderCatalogEntry {
                    id: "shared-model".to_string(),
                    display_name: None,
                    enabled: true,
                    capabilities: Default::default(),
                    metadata: Default::default(),
                }],
                default_model_id: Some("shared-model".to_string()),
                headers: Vec::new(),
                metadata: Default::default(),
                status: vibex_core::ModelProviderProfileStatus::Enabled,
            })
            .unwrap();

        // Nothing has claimed it, so there is no launch contract yet.
        assert!(
            shared.legacy_provider_profile_id.is_none(),
            "a shared Provider must not reserve an Agent's launch row at creation"
        );

        let bound = service
            .bind_provider_to_agent(vibex_core::AgentModelProviderBindRequest {
                provider_profile_id: vibex_core::ProviderProfileId::new(),
                model_provider_profile_id: Some(shared.id.clone()),
                agent_id: vibex_core::AgentId::parse("claude").unwrap(),
                make_default: true,
            })
            .unwrap();

        // Binding produces the Agent's own row, with the protocol it can speak
        // and the address the shared record published.
        assert_eq!(bound.agent_id.as_str(), "claude");
        assert_eq!(bound.display_name, "Shared");
        assert_eq!(bound.base_url.as_deref(), Some("https://api.example.com"));
        assert_eq!(
            bound.configured_models[0].wire_api,
            Some(vibex_core::ProviderModelWireApi::AnthropicMessages)
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// A multi-protocol record binds through the protocol the target Agent
    /// speaks, not the one the record happens to list first.
    ///
    /// This is the OpenCode Go case: its preset publishes Chat, Responses and
    /// Messages in that order, and a Claude binding used to be written with
    /// Chat — an interface Claude cannot speak — so the failure surfaced later
    /// as `agent_model_interface_unsupported` from the projection.
    #[test]
    fn a_multi_protocol_shared_provider_binds_on_the_agents_protocol() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-shared-protocol-{}",
            vibex_core::RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let service = ProviderConfigService::new(dir.join("state.db"));
        service.open_connection().unwrap();

        let shared = service
            .create_model_provider_profile(vibex_core::ModelProviderProfileCreateRequest {
                display_name: "OpenCode Go".to_string(),
                vendor_hint: None,
                endpoints: vec![
                    vibex_core::ModelProviderEndpoint {
                        id: "api-openai-chat-completions".to_string(),
                        kind: vibex_core::ModelProviderEndpointKind::Api,
                        url: "https://opencode.ai/zen/go/v1".to_string(),
                        wire_protocol_id: Some(
                            vibex_core::WIRE_PROTOCOL_OPENAI_CHAT_COMPLETIONS.to_string(),
                        ),
                    },
                    vibex_core::ModelProviderEndpoint {
                        id: "api-anthropic-messages".to_string(),
                        kind: vibex_core::ModelProviderEndpointKind::Api,
                        url: "https://opencode.ai/zen/go".to_string(),
                        wire_protocol_id: Some(
                            vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES.to_string(),
                        ),
                    },
                ],
                proxy_policy: vibex_core::ModelProviderProxyPolicy::InheritSystem,
                credentials: Vec::new(),
                configured_models: vec![vibex_core::ModelProviderCatalogEntry {
                    id: "claude-sonnet-4-5".to_string(),
                    display_name: None,
                    enabled: true,
                    capabilities: Default::default(),
                    metadata: vec![vibex_core::ProviderBindingMetadata {
                        key: "wireApi".to_string(),
                        value: vibex_core::WIRE_PROTOCOL_OPENAI_CHAT_COMPLETIONS.to_string(),
                    }],
                }],
                default_model_id: Some("claude-sonnet-4-5".to_string()),
                headers: vec![vibex_core::ModelProviderHeaderReference {
                    name: "x-opencode-session".to_string(),
                    value: vibex_core::ModelProviderHeaderValue::DynamicVariable(
                        vibex_core::ModelProviderHeaderVariable::SessionId,
                    ),
                    redacted_hint: "dynamic".to_string(),
                }],
                metadata: Default::default(),
                status: vibex_core::ModelProviderProfileStatus::Enabled,
            })
            .unwrap();

        let bound = service
            .bind_provider_to_agent(vibex_core::AgentModelProviderBindRequest {
                provider_profile_id: vibex_core::ProviderProfileId::new(),
                model_provider_profile_id: Some(shared.id.clone()),
                agent_id: vibex_core::AgentId::parse("claude").unwrap(),
                make_default: false,
            })
            .unwrap();

        assert_eq!(
            bound.configured_models[0].wire_api,
            Some(vibex_core::ProviderModelWireApi::AnthropicMessages)
        );
        assert_eq!(
            bound.base_url.as_deref(),
            Some("https://opencode.ai/zen/go")
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// A record that publishes only protocols the Agent cannot speak is refused
    /// at bind time, not stored as a binding the projection will reject.
    #[test]
    fn binding_a_record_with_no_supported_protocol_is_refused() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-shared-unsupported-{}",
            vibex_core::RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let service = ProviderConfigService::new(dir.join("state.db"));
        service.open_connection().unwrap();

        let shared = service
            .create_model_provider_profile(vibex_core::ModelProviderProfileCreateRequest {
                display_name: "Chat only".to_string(),
                vendor_hint: None,
                endpoints: vec![vibex_core::ModelProviderEndpoint {
                    id: "api-openai-chat-completions".to_string(),
                    kind: vibex_core::ModelProviderEndpointKind::Api,
                    url: "https://chat.example.invalid/v1".to_string(),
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

        let error = service
            .bind_provider_to_agent(vibex_core::AgentModelProviderBindRequest {
                provider_profile_id: vibex_core::ProviderProfileId::new(),
                model_provider_profile_id: Some(shared.id),
                agent_id: vibex_core::AgentId::parse("claude").unwrap(),
                make_default: false,
            })
            .unwrap_err();
        assert_eq!(error.code, "agent_model_interface_unsupported");

        std::fs::remove_dir_all(&dir).ok();
    }
}

#[cfg(test)]
mod provider_delete_scope_tests {
    use super::*;

    /// A Provider created on the global page has no legacy row to delete through.
    ///
    /// This is why adding a delete action to its detail pane is not just a button:
    /// the only delete path today is `delete_profile`, which soft-deletes a legacy
    /// row and marks its projection. A Provider created on the global page has no
    /// legacy row at all, so nothing that path can reach exists.
    #[test]
    fn a_globally_created_provider_has_no_legacy_row() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-delete-scope-{}",
            vibex_core::RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let service = ProviderConfigService::new(dir.join("state.db"));
        service.open_connection().unwrap();

        let created = service
            .create_model_provider_profile(vibex_core::ModelProviderProfileCreateRequest {
                display_name: "Global only".to_string(),
                vendor_hint: None,
                endpoints: vec![vibex_core::ModelProviderEndpoint {
                    id: "api".to_string(),
                    kind: vibex_core::ModelProviderEndpointKind::Api,
                    url: "https://api.example.com/v1".to_string(),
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

        assert!(
            created.legacy_provider_profile_id.is_none(),
            "a globally created Provider has no launch row, so `delete_profile` has nothing to reach"
        );

        std::fs::remove_dir_all(&dir).ok();
    }
}

#[cfg(test)]
mod provider_scope_tests {
    use super::*;

    /// A Provider created on the Agent page is visible on the Providers page.
    ///
    /// This is the question the two entry points raise: are they the same thing?
    /// They are. The Agent page writes a per-Agent legacy row and its projection
    /// creates the shared record, and the Providers page lists shared records. So
    /// a Provider added while configuring one Agent is a global Provider that any
    /// other Agent can then bind.
    #[test]
    fn a_provider_added_for_one_agent_is_global() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-provider-scope-{}",
            vibex_core::RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let service = ProviderConfigService::new(dir.join("state.db"));
        service.open_connection().unwrap();

        let before = service.list_model_provider_profiles().unwrap().len();
        service
            .create_agent_model_provider_profile(
                vibex_core::AgentModelProviderProfileCreateRequest {
                    agent_id: vibex_core::AgentId::parse("codex").unwrap(),
                    display_name: "From the Agent page".to_string(),
                    account_alias: None,
                    base_url: Some("https://api.example.com/v1".to_string()),
                    default_model: Some("gpt-5".to_string()),
                    small_model: None,
                    large_model: None,
                    configured_models: vec![vibex_core::ProviderConfiguredModel {
                        id: "gpt-5".to_string(),
                        display_name: None,
                        enabled: true,
                        wire_api: Some(vibex_core::ProviderModelWireApi::OpenaiResponses),
                        capabilities: Default::default(),
                    }],
                    reasoning_effort: None,
                    sandbox_defaults: None,
                    network_defaults: None,
                    permission_defaults: None,
                    provider_options: None,
                    secret_references: Vec::new(),
                },
            )
            .unwrap();

        let after = service.list_model_provider_profiles().unwrap();
        assert_eq!(
            after.len(),
            before + 1,
            "a Provider added from the Agent page must appear in the global list"
        );
        let shared = after
            .iter()
            .find(|profile| profile.display_name == "From the Agent page")
            .expect("the new Provider must be listed globally");
        assert!(
            shared.legacy_provider_profile_id.is_some(),
            "and it must carry the per-Agent launch row behind it"
        );

        std::fs::remove_dir_all(&dir).ok();
    }
}

#[cfg(test)]
mod v2_authority_tests {
    use super::*;

    /// Creating a Profile on the legacy path writes the shared record first.
    ///
    /// This is the reversal's evidence: the v2 row is no longer a side effect of
    /// a compatibility sync, it is the record the Provider *is*. The legacy row
    /// is derived from it, so a Provider created here is editable on the
    /// Providers page without a migration day.
    #[test]
    fn a_created_profile_has_a_shared_record() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-v2-authority-{}",
            vibex_core::RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.db");
        let service = ProviderConfigService::new(&path);
        service.open_connection().unwrap();

        let created = service
            .create_profile(vibex_core::ProviderProfileCreateRequest {
                agent_id: Some(vibex_core::AgentId::parse("codex").unwrap()),
                kind: vibex_core::ProviderKind::Codex,
                display_name: "DeepSeek".to_string(),
                account_alias: Some("Work".to_string()),
                base_url: Some("https://api.example.com/v1".to_string()),
                default_model: Some("deepseek-chat".to_string()),
                small_model: None,
                large_model: None,
                configured_models: vec![vibex_core::ProviderConfiguredModel {
                    id: "deepseek-chat".to_string(),
                    display_name: None,
                    enabled: true,
                    wire_api: Some(vibex_core::ProviderModelWireApi::OpenaiResponses),
                    capabilities: Default::default(),
                }],
                reasoning_effort: Some("high".to_string()),
                sandbox_defaults: None,
                network_defaults: None,
                permission_defaults: None,
                provider_options: None,
                secret_references: Vec::new(),
            })
            .unwrap();

        let conn = service.open_connection().unwrap();
        let shared =
            vibex_db::ModelProviderProfileRepository::get_by_legacy_profile(&conn, &created.id)
                .unwrap()
                .expect("a created Profile must have a shared record");

        assert_eq!(shared.display_name, "DeepSeek");
        assert_eq!(
            shared.legacy_provider_profile_id.as_ref(),
            Some(&created.id),
            "the two must point at each other, or the reverse projection cannot find the row"
        );
        assert_eq!(
            shared.default_model_id.as_deref(),
            Some("deepseek-chat"),
            "the model the reader chose must be on the shared record"
        );
        assert!(
            shared
                .endpoints
                .iter()
                .any(|endpoint| endpoint.url == "https://api.example.com/v1"),
            "the address must reach the shared record: {:?}",
            shared.endpoints
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// The shared record keeps the answers a legacy Profile can express but the
    /// shared shape cannot.
    ///
    /// A Profile may name a default model before its catalogue arrives. The v2
    /// model refuses that on a v2 edit, but the projection must carry it anyway:
    /// dropping it would silently change what the Agent launches with.
    #[test]
    fn a_default_model_survives_even_before_its_catalogue_arrives() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-v2-default-{}",
            vibex_core::RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.db");
        let service = ProviderConfigService::new(&path);
        service.open_connection().unwrap();

        let created = service
            .create_profile(vibex_core::ProviderProfileCreateRequest {
                agent_id: Some(vibex_core::AgentId::parse("codex").unwrap()),
                kind: vibex_core::ProviderKind::Codex,
                display_name: "Early".to_string(),
                account_alias: None,
                base_url: Some("https://api.example.com/v1".to_string()),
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
        let shared =
            vibex_db::ModelProviderProfileRepository::get_by_legacy_profile(&conn, &created.id)
                .unwrap()
                .expect("the shared record must exist even with no models yet");
        assert_eq!(
            shared.default_model_id.as_deref(),
            Some("gpt-5-codex"),
            "the projection must not drop a default whose catalogue has not arrived"
        );

        std::fs::remove_dir_all(&dir).ok();
    }
}

#[cfg(test)]
mod legacy_edit_projection_tests {
    use super::*;

    fn create(
        service: &ProviderConfigService,
        name: &str,
        model: &str,
    ) -> vibex_core::ProviderProfile {
        service
            .create_profile(vibex_core::ProviderProfileCreateRequest {
                agent_id: Some(vibex_core::AgentId::parse("codex").unwrap()),
                kind: vibex_core::ProviderKind::Codex,
                display_name: name.to_string(),
                account_alias: None,
                base_url: Some("https://api.example.com/v1".to_string()),
                default_model: Some(model.to_string()),
                small_model: None,
                large_model: None,
                configured_models: vec![vibex_core::ProviderConfiguredModel {
                    id: model.to_string(),
                    display_name: None,
                    enabled: true,
                    wire_api: Some(vibex_core::ProviderModelWireApi::OpenaiResponses),
                    capabilities: Default::default(),
                }],
                reasoning_effort: None,
                sandbox_defaults: None,
                network_defaults: None,
                permission_defaults: None,
                provider_options: None,
                secret_references: Vec::new(),
            })
            .unwrap()
    }

    /// An edit made through the legacy path reaches the shared record.
    ///
    /// Recorded because it is the thing that makes reversing the write direction
    /// safe rather than a migration: the compatibility sync has always carried a
    /// v1 edit onto v2, so no edit path needs rewriting for the two to agree.
    /// Creation was the only direction that did not exist, which is what the
    /// reversal added.
    #[test]
    fn a_legacy_edit_reaches_the_shared_record() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-v2-update-{}",
            vibex_core::RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let service = ProviderConfigService::new(dir.join("state.db"));
        service.open_connection().unwrap();

        let created = create(&service, "Original", "model-a");
        service
            .update_profile(vibex_core::ProviderProfileUpdateRequest {
                provider_profile_id: created.id.clone(),
                display_name: Some("Renamed".to_string()),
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
            })
            .unwrap();

        let conn = service.open_connection().unwrap();
        let shared =
            vibex_db::ModelProviderProfileRepository::get_by_legacy_profile(&conn, &created.id)
                .unwrap()
                .expect("the shared record must still exist");
        assert_eq!(
            shared.display_name, "Renamed",
            "an edit on the legacy path must reach the record that owns the Provider"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// An address change on the legacy path reaches the shared endpoints.
    #[test]
    fn an_address_edit_reaches_the_shared_endpoints() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-v2-address-{}",
            vibex_core::RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let service = ProviderConfigService::new(dir.join("state.db"));
        service.open_connection().unwrap();

        let created = create(&service, "Original", "model-a");
        service
            .update_profile(vibex_core::ProviderProfileUpdateRequest {
                provider_profile_id: created.id.clone(),
                display_name: None,
                status: None,
                account_alias: None,
                base_url: Some("https://moved.example.com/v1".to_string()),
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

        let conn = service.open_connection().unwrap();
        let shared =
            vibex_db::ModelProviderProfileRepository::get_by_legacy_profile(&conn, &created.id)
                .unwrap()
                .expect("the shared record must still exist");
        assert!(
            shared
                .endpoints
                .iter()
                .any(|endpoint| endpoint.url == "https://moved.example.com/v1"),
            "a new address must reach the shared record: {:?}",
            shared.endpoints
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// A field only the legacy shape holds stays put, and does not clear the
    /// shared record's own fields.
    ///
    /// The protocol pin is the case that matters: an edit that does not mention
    /// it must not drop it, or the Agent would start calling the Provider with
    /// the wrong protocol.
    #[test]
    fn a_legacy_only_edit_leaves_the_shared_record_intact() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-v2-isolated-{}",
            vibex_core::RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let service = ProviderConfigService::new(dir.join("state.db"));
        service.open_connection().unwrap();

        let created = create(&service, "Original", "model-a");
        service
            .update_profile(vibex_core::ProviderProfileUpdateRequest {
                provider_profile_id: created.id.clone(),
                display_name: None,
                status: None,
                account_alias: None,
                base_url: None,
                default_model: None,
                small_model: None,
                large_model: None,
                configured_models: None,
                reasoning_effort: Some("high".to_string()),
                sandbox_defaults: Some(
                    vibex_core::ProviderSandboxDefaults::workspace_write_ask_on_risk(),
                ),
                network_defaults: None,
                permission_defaults: None,
                provider_options: None,
            })
            .unwrap();

        let conn = service.open_connection().unwrap();
        let shared =
            vibex_db::ModelProviderProfileRepository::get_by_legacy_profile(&conn, &created.id)
                .unwrap()
                .expect("the shared record must still exist");
        assert_eq!(
            shared.display_name, "Original",
            "an edit that mentions only legacy fields must not rename the Provider"
        );
        assert!(
            shared
                .endpoints
                .iter()
                .any(|endpoint| endpoint.url == "https://api.example.com/v1"),
            "and must not drop the address either"
        );

        std::fs::remove_dir_all(&dir).ok();
    }
}

#[cfg(test)]
mod provider_delete_tests {
    use super::*;

    /// Deleting a shared Provider removes it from the list and from its Agent.
    ///
    /// The detail page offers this action, so it has to do what the page says: the
    /// Provider disappears, and the Agent that bound it stops listing it rather
    /// than pointing at a row that no longer resolves.
    #[test]
    fn deleting_a_shared_provider_removes_it_and_its_bindings() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-provider-delete-{}",
            vibex_core::RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let service = ProviderConfigService::new(dir.join("state.db"));
        service.open_connection().unwrap();

        // Created through the Agent path, so it has a launch row and a binding —
        // the case where a delete has to clean up more than one table.
        let created = service
            .create_agent_model_provider_profile(
                vibex_core::AgentModelProviderProfileCreateRequest {
                    agent_id: vibex_core::AgentId::parse("codex").unwrap(),
                    display_name: "Doomed".to_string(),
                    account_alias: None,
                    base_url: Some("https://api.example.com/v1".to_string()),
                    default_model: Some("gpt-5".to_string()),
                    small_model: None,
                    large_model: None,
                    configured_models: vec![vibex_core::ProviderConfiguredModel {
                        id: "gpt-5".to_string(),
                        display_name: None,
                        enabled: true,
                        wire_api: Some(vibex_core::ProviderModelWireApi::OpenaiResponses),
                        capabilities: Default::default(),
                    }],
                    reasoning_effort: None,
                    sandbox_defaults: None,
                    network_defaults: None,
                    permission_defaults: None,
                    provider_options: None,
                    secret_references: Vec::new(),
                },
            )
            .unwrap();
        let shared = service
            .list_model_provider_profiles()
            .unwrap()
            .into_iter()
            .find(|profile| profile.legacy_provider_profile_id.as_ref() == Some(&created.id))
            .expect("the shared record must exist");

        service.delete_model_provider_profile(&shared.id).unwrap();

        let conn = service.open_connection().unwrap();
        let rows: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM model_provider_profiles
                 WHERE model_provider_profile_id = ?1 AND deleted_at_ms IS NULL",
                rusqlite::params![shared.id.as_str()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(rows, 0, "a deleted Provider must leave the active set");
        let bindings =
            AgentModelProviderBindingRepository::list_for_model_provider(&conn, &shared.id)
                .unwrap();
        assert!(
            bindings.is_empty(),
            "and its bindings must go with it: {bindings:?}"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// Deleting a shared Provider also retires every Agent launch row that reached
    /// it through a binding.
    ///
    /// A shared Provider has no legacy id of its own, so deleting only through the
    /// Provider's legacy identity leaves those launch rows live. The next backfill
    /// then tries to insert a replacement binding whose legacy unique key is still
    /// held by the deleted binding, which fails the whole database open.
    #[test]
    fn deleting_a_shared_provider_retires_each_agents_launch_row() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-shared-provider-delete-{}",
            vibex_core::RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let database_path = dir.join("state.db");
        let service = ProviderConfigService::new(&database_path);
        service.open_connection().unwrap();

        let shared = service
            .create_model_provider_profile(vibex_core::ModelProviderProfileCreateRequest {
                display_name: "Shared".to_string(),
                vendor_hint: None,
                endpoints: vec![vibex_core::ModelProviderEndpoint {
                    id: "api".to_string(),
                    kind: vibex_core::ModelProviderEndpointKind::Api,
                    url: "https://api.example.com/v1".to_string(),
                    wire_protocol_id: Some(
                        vibex_core::WIRE_PROTOCOL_OPENAI_CHAT_COMPLETIONS.to_string(),
                    ),
                }],
                proxy_policy: vibex_core::ModelProviderProxyPolicy::InheritSystem,
                credentials: Vec::new(),
                configured_models: vec![vibex_core::ModelProviderCatalogEntry {
                    id: "shared-model".to_string(),
                    display_name: None,
                    enabled: true,
                    capabilities: Default::default(),
                    metadata: Default::default(),
                }],
                default_model_id: Some("shared-model".to_string()),
                headers: Vec::new(),
                metadata: Default::default(),
                status: vibex_core::ModelProviderProfileStatus::Enabled,
            })
            .unwrap();

        for agent in ["opencode", "pi"] {
            service
                .bind_provider_to_agent(vibex_core::AgentModelProviderBindRequest {
                    provider_profile_id: vibex_core::ProviderProfileId::new(),
                    model_provider_profile_id: Some(shared.id.clone()),
                    agent_id: vibex_core::AgentId::parse(agent).unwrap(),
                    make_default: false,
                })
                .unwrap();
        }

        let conn = service.open_connection().unwrap();
        let bindings =
            AgentModelProviderBindingRepository::list_for_model_provider(&conn, &shared.id)
                .unwrap();
        let legacy_ids = bindings
            .iter()
            .filter_map(|binding| binding.legacy_provider_profile_id.clone())
            .collect::<Vec<_>>();
        assert_eq!(legacy_ids.len(), 2, "both Agents must have a launch row");
        drop(conn);

        service.delete_model_provider_profile(&shared.id).unwrap();

        let mut conn = vibex_db::open_database(&database_path).unwrap();
        vibex_db::apply_migrations(&mut conn).unwrap();
        for legacy_id in &legacy_ids {
            let deleted_at_ms: Option<i64> = conn
                .query_row(
                    "SELECT deleted_at_ms FROM provider_profiles
                     WHERE provider_profile_id = ?1",
                    rusqlite::params![legacy_id.as_str()],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(
                deleted_at_ms.is_some(),
                "the launch row {legacy_id} must be retired with the shared Provider"
            );
        }
        assert!(
            AgentModelProviderBindingRepository::list_for_model_provider(&conn, &shared.id)
                .unwrap()
                .is_empty(),
            "no active binding may survive the delete"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// A database already damaged by the old shared-Provider delete self-heals on
    /// open instead of failing every read with the binding unique constraint.
    #[test]
    fn backfill_retires_a_live_launch_row_whose_binding_is_a_tombstone() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-shared-provider-delete-repair-{}",
            vibex_core::RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let database_path = dir.join("state.db");
        let service = ProviderConfigService::new(&database_path);
        service.open_connection().unwrap();

        let shared = service
            .create_model_provider_profile(vibex_core::ModelProviderProfileCreateRequest {
                display_name: "Legacy damage".to_string(),
                vendor_hint: None,
                endpoints: vec![vibex_core::ModelProviderEndpoint {
                    id: "api".to_string(),
                    kind: vibex_core::ModelProviderEndpointKind::Api,
                    url: "https://api.example.com/v1".to_string(),
                    wire_protocol_id: Some(
                        vibex_core::WIRE_PROTOCOL_OPENAI_CHAT_COMPLETIONS.to_string(),
                    ),
                }],
                proxy_policy: vibex_core::ModelProviderProxyPolicy::InheritSystem,
                credentials: Vec::new(),
                configured_models: vec![vibex_core::ModelProviderCatalogEntry {
                    id: "shared-model".to_string(),
                    display_name: None,
                    enabled: true,
                    capabilities: Default::default(),
                    metadata: Default::default(),
                }],
                default_model_id: Some("shared-model".to_string()),
                headers: Vec::new(),
                metadata: Default::default(),
                status: vibex_core::ModelProviderProfileStatus::Enabled,
            })
            .unwrap();
        service
            .bind_provider_to_agent(vibex_core::AgentModelProviderBindRequest {
                provider_profile_id: vibex_core::ProviderProfileId::new(),
                model_provider_profile_id: Some(shared.id.clone()),
                agent_id: vibex_core::AgentId::parse("opencode").unwrap(),
                make_default: false,
            })
            .unwrap();

        let conn = service.open_connection().unwrap();
        let binding =
            AgentModelProviderBindingRepository::list_for_model_provider(&conn, &shared.id)
                .unwrap()
                .pop()
                .expect("the bound Agent must have a binding");
        let legacy_id = binding
            .legacy_provider_profile_id
            .clone()
            .expect("the binding must name its launch row");

        // Reproduce the old delete: both v2 records become tombstones, while the
        // launch row remains active and therefore enters the next backfill.
        let deleted_at_ms = vibex_core::unix_timestamp_ms().max(1);
        conn.execute(
            "UPDATE agent_model_provider_bindings_v2
             SET deleted_at_ms = ?2
             WHERE agent_model_provider_binding_id = ?1",
            rusqlite::params![binding.id.as_str(), deleted_at_ms],
        )
        .unwrap();
        conn.execute(
            "UPDATE model_provider_profiles
             SET deleted_at_ms = ?2
             WHERE model_provider_profile_id = ?1",
            rusqlite::params![shared.id.as_str(), deleted_at_ms],
        )
        .unwrap();
        drop(conn);

        let mut conn = vibex_db::open_database(&database_path).unwrap();
        vibex_db::apply_migrations(&mut conn).unwrap();
        let launch_deleted_at_ms: Option<i64> = conn
            .query_row(
                "SELECT deleted_at_ms FROM provider_profiles
                 WHERE provider_profile_id = ?1",
                rusqlite::params![legacy_id.as_str()],
                |row| row.get(0),
            )
            .unwrap();
        assert!(
            launch_deleted_at_ms.is_some(),
            "backfill must retire the launch row instead of colliding with its tombstone"
        );
        assert!(
            vibex_db::apply_migrations(&mut conn).unwrap().is_empty(),
            "the repair must be idempotent"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// A Provider created on the global page has no legacy row to delete through.
    ///
    /// This is why the global page needed its own delete path: the only delete
    /// that existed, `delete_profile`, soft-deletes a legacy row, and this Provider
    /// has none.
    #[test]
    fn a_globally_created_provider_has_no_legacy_row_to_delete() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-provider-delete-global-{}",
            vibex_core::RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let service = ProviderConfigService::new(dir.join("state.db"));
        service.open_connection().unwrap();

        let created = service
            .create_model_provider_profile(vibex_core::ModelProviderProfileCreateRequest {
                display_name: "Global only".to_string(),
                vendor_hint: None,
                endpoints: vec![vibex_core::ModelProviderEndpoint {
                    id: "api".to_string(),
                    kind: vibex_core::ModelProviderEndpointKind::Api,
                    url: "https://api.example.com/v1".to_string(),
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
        assert!(created.legacy_provider_profile_id.is_none());

        service.delete_model_provider_profile(&created.id).unwrap();
        assert!(
            service
                .list_model_provider_profiles()
                .unwrap()
                .iter()
                .all(|profile| profile.id != created.id),
            "a globally created Provider must be deletable too"
        );

        std::fs::remove_dir_all(&dir).ok();
    }
}

#[cfg(test)]
mod shared_provider_reuse_tests {
    use super::*;

    /// Binding one shared Provider to a second Agent must not create a second row.
    ///
    /// The Providers page lists shared records, so a duplicate there means a
    /// duplicate record — not a duplicate row in the list. This reproduces the
    /// report: one Provider enabled for two Agents showed up twice.
    #[test]
    fn binding_one_provider_to_two_agents_keeps_one_shared_row() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-shared-reuse-{}",
            vibex_core::RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let service = ProviderConfigService::new(dir.join("state.db"));
        service.open_connection().unwrap();

        let shared = service
            .create_model_provider_profile(vibex_core::ModelProviderProfileCreateRequest {
                display_name: "Shared".to_string(),
                vendor_hint: None,
                endpoints: vec![vibex_core::ModelProviderEndpoint {
                    id: "api".to_string(),
                    kind: vibex_core::ModelProviderEndpointKind::Api,
                    url: "https://api.example.com/v1".to_string(),
                    wire_protocol_id: Some(
                        vibex_core::WIRE_PROTOCOL_OPENAI_CHAT_COMPLETIONS.to_string(),
                    ),
                }],
                proxy_policy: vibex_core::ModelProviderProxyPolicy::InheritSystem,
                credentials: Vec::new(),
                configured_models: vec![vibex_core::ModelProviderCatalogEntry {
                    id: "shared-model".to_string(),
                    display_name: None,
                    enabled: true,
                    capabilities: Default::default(),
                    metadata: Default::default(),
                }],
                default_model_id: Some("shared-model".to_string()),
                headers: Vec::new(),
                metadata: Default::default(),
                status: vibex_core::ModelProviderProfileStatus::Enabled,
            })
            .unwrap();

        for agent in ["goose", "opencode"] {
            service
                .bind_provider_to_agent(vibex_core::AgentModelProviderBindRequest {
                    provider_profile_id: vibex_core::ProviderProfileId::new(),
                    model_provider_profile_id: Some(shared.id.clone()),
                    agent_id: vibex_core::AgentId::parse(agent).unwrap(),
                    make_default: false,
                })
                .unwrap();
        }

        let listed = service
            .list_model_provider_profiles()
            .unwrap()
            .into_iter()
            .filter(|profile| profile.display_name == "Shared")
            .collect::<Vec<_>>();
        assert_eq!(
            listed.len(),
            1,
            "one shared Provider bound to two Agents must stay one record, found: {:?}",
            listed
                .iter()
                .map(|profile| profile.id.as_str())
                .collect::<Vec<_>>()
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// A refresh after the bind must not turn the second Agent's row into a Provider.
    ///
    /// This is the report: enabling a shared Provider for a second Agent added a
    /// second Provider to the sidebar. The bind itself links the new launch row to
    /// the shared record, but a refresh re-projects that row — and the projection
    /// derived a record from the row's own id, because only the first Agent's row
    /// carries the id the shared record was derived from. The visible symptom is one
    /// extra row, so the assertion is on the list the sidebar draws.
    #[test]
    fn a_refresh_after_binding_keeps_one_shared_row() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-shared-refresh-{}",
            vibex_core::RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let service = ProviderConfigService::new(dir.join("state.db"));
        service.open_connection().unwrap();

        let shared = service
            .create_model_provider_profile(vibex_core::ModelProviderProfileCreateRequest {
                display_name: "design".to_string(),
                vendor_hint: None,
                endpoints: vec![vibex_core::ModelProviderEndpoint {
                    id: "api".to_string(),
                    kind: vibex_core::ModelProviderEndpointKind::Api,
                    url: "https://api.example.com/v1".to_string(),
                    wire_protocol_id: None,
                }],
                proxy_policy: vibex_core::ModelProviderProxyPolicy::InheritSystem,
                credentials: Vec::new(),
                configured_models: vec![vibex_core::ModelProviderCatalogEntry {
                    id: "design-model".to_string(),
                    display_name: None,
                    enabled: true,
                    capabilities: Default::default(),
                    metadata: Default::default(),
                }],
                default_model_id: Some("design-model".to_string()),
                headers: Vec::new(),
                metadata: Default::default(),
                status: vibex_core::ModelProviderProfileStatus::Enabled,
            })
            .unwrap();

        for agent in ["deepseek-harness", "pi"] {
            service
                .bind_provider_to_agent(vibex_core::AgentModelProviderBindRequest {
                    provider_profile_id: vibex_core::ProviderProfileId::new(),
                    model_provider_profile_id: Some(shared.id.clone()),
                    agent_id: vibex_core::AgentId::parse(agent).unwrap(),
                    make_default: false,
                })
                .unwrap();
            // What the Config Center does on the next refresh: re-project every ACP
            // launch row this Agent has, which is where the duplicate appeared.
            service
                .refresh_agent_snapshot(vibex_core::AgentRefreshSnapshotRequest {
                    agent_id: vibex_core::AgentId::parse(agent).unwrap(),
                    cwd_scope: None,
                })
                .unwrap();

            let listed = service
                .list_visible_model_provider_profiles()
                .unwrap()
                .into_iter()
                .filter(|profile| profile.display_name == "design")
                .collect::<Vec<_>>();
            assert_eq!(
                listed.len(),
                1,
                "after binding {agent} and refreshing, one Provider must stay one row, found: {:?}",
                listed
                    .iter()
                    .map(|profile| profile.id.as_str())
                    .collect::<Vec<_>>()
            );
            assert_eq!(
                listed[0].id, shared.id,
                "the surviving record must be the one the user added"
            );
        }

        // The binding each Agent holds has to name that same record, or the sidebar
        // attributes the Agents to a Provider that is no longer theirs.
        let conn = service.open_connection().unwrap();
        for agent in ["deepseek-harness", "pi"] {
            let bindings = vibex_db::AgentModelProviderBindingRepository::list_for_agent(
                &conn,
                &vibex_core::AgentId::parse(agent).unwrap(),
            )
            .unwrap();
            assert_eq!(bindings.len(), 1, "{agent} should hold exactly one binding");
            assert_eq!(
                bindings[0].model_provider_profile_id.as_ref(),
                Some(&shared.id),
                "{agent}'s binding must reach the Provider it was given"
            );
        }

        std::fs::remove_dir_all(&dir).ok();
    }

    /// An edit made for one Agent reaches the shared record without taking its Keys.
    ///
    /// The launch row is a copy, so its own secret ids are not the Provider's. Writing
    /// them onto the shared record would rewrite the Key list the other Agents are
    /// bound through — the names would survive, the identities would not — while the
    /// ACP options the copy carries describe one Agent's launch, not the record.
    #[test]
    fn an_agent_edit_reaches_the_record_but_not_its_identity() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-shared-merge-{}",
            vibex_core::RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let service = ProviderConfigService::new(dir.join("state.db"));
        service.open_connection().unwrap();

        let shared = service
            .create_model_provider_profile(vibex_core::ModelProviderProfileCreateRequest {
                display_name: "design".to_string(),
                vendor_hint: None,
                endpoints: vec![vibex_core::ModelProviderEndpoint {
                    id: "api".to_string(),
                    kind: vibex_core::ModelProviderEndpointKind::Api,
                    url: "https://api.example.com/v1".to_string(),
                    wire_protocol_id: None,
                }],
                proxy_policy: vibex_core::ModelProviderProxyPolicy::InheritSystem,
                credentials: Vec::new(),
                configured_models: vec![vibex_core::ModelProviderCatalogEntry {
                    id: "design-model".to_string(),
                    display_name: None,
                    enabled: true,
                    capabilities: Default::default(),
                    metadata: Default::default(),
                }],
                default_model_id: Some("design-model".to_string()),
                headers: Vec::new(),
                metadata: Default::default(),
                status: vibex_core::ModelProviderProfileStatus::Enabled,
            })
            .unwrap();

        let bound = service
            .bind_provider_to_agent(vibex_core::AgentModelProviderBindRequest {
                provider_profile_id: vibex_core::ProviderProfileId::new(),
                model_provider_profile_id: Some(shared.id.clone()),
                agent_id: vibex_core::AgentId::parse("pi").unwrap(),
                make_default: false,
            })
            .unwrap();

        // A rename on the Agent page: the same gesture the page's own editor makes.
        service
            .update_agent_model_provider_profile(
                vibex_core::AgentModelProviderProfileUpdateRequest {
                    agent_id: vibex_core::AgentId::parse("pi").unwrap(),
                    provider_profile_id: bound.id.clone(),
                    display_name: Some("design renamed".to_string()),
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
                },
            )
            .unwrap();

        // Exactly one Provider, and it is the one the user added.
        let listed = service
            .list_visible_model_provider_profiles()
            .unwrap()
            .into_iter()
            .filter(|profile| profile.id == shared.id)
            .collect::<Vec<_>>();
        assert_eq!(listed.len(), 1);
        assert_eq!(
            listed[0].display_name, "design renamed",
            "an edit for one Agent must reach the Provider it is bound to"
        );
        assert_eq!(
            listed[0].legacy_provider_profile_id, shared.legacy_provider_profile_id,
            "and must not move the record's identity onto the Agent's row"
        );

        // The Agent's own row keeps the name too, so both sides agree.
        let conn = service.open_connection().unwrap();
        let legacy = vibex_db::ProviderProfileRepository::get(&conn, &bound.id)
            .unwrap()
            .expect("the Agent's launch row must still exist");
        assert_eq!(legacy.display_name, "design renamed");

        std::fs::remove_dir_all(&dir).ok();
    }
}

#[cfg(test)]
mod shared_bind_route_tests {
    use super::*;

    /// Binding a shared Provider creates no route — it is a direct connection.
    ///
    /// The question this answers is the one a reader asks after enabling a
    /// Provider for an Agent: does traffic go through the gateway now? It does
    /// not. Binding produces a launch row whose `base_url` is the Provider's own
    /// address, and no `ModelRoute` at all, so the Agent calls the Provider
    /// directly. Making it go through the gateway is a separate act — creating a
    /// gateway route and selecting it.
    #[test]
    fn binding_a_provider_creates_a_direct_connection_not_a_route() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-bind-route-{}",
            vibex_core::RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let service = ProviderConfigService::new(dir.join("state.db"));
        service.open_connection().unwrap();

        let shared = service
            .create_model_provider_profile(vibex_core::ModelProviderProfileCreateRequest {
                display_name: "Direct".to_string(),
                vendor_hint: None,
                endpoints: vec![vibex_core::ModelProviderEndpoint {
                    id: "api".to_string(),
                    kind: vibex_core::ModelProviderEndpointKind::Api,
                    url: "https://api.example.com/v1".to_string(),
                    wire_protocol_id: Some(
                        vibex_core::WIRE_PROTOCOL_OPENAI_CHAT_COMPLETIONS.to_string(),
                    ),
                }],
                proxy_policy: vibex_core::ModelProviderProxyPolicy::InheritSystem,
                credentials: Vec::new(),
                configured_models: vec![vibex_core::ModelProviderCatalogEntry {
                    id: "shared-model".to_string(),
                    display_name: None,
                    enabled: true,
                    capabilities: Default::default(),
                    metadata: Default::default(),
                }],
                default_model_id: Some("shared-model".to_string()),
                headers: Vec::new(),
                metadata: Default::default(),
                status: vibex_core::ModelProviderProfileStatus::Enabled,
            })
            .unwrap();

        let bound = service
            .bind_provider_to_agent(vibex_core::AgentModelProviderBindRequest {
                provider_profile_id: vibex_core::ProviderProfileId::new(),
                model_provider_profile_id: Some(shared.id.clone()),
                agent_id: vibex_core::AgentId::parse("goose").unwrap(),
                make_default: false,
            })
            .unwrap();

        assert_eq!(
            bound.base_url.as_deref(),
            Some("https://api.example.com/v1"),
            "the launch row must point at the Provider itself, not at the gateway"
        );
        assert!(
            service.list_enabled_model_routes().unwrap().is_empty(),
            "binding must not invent a route: routing is a separate choice"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// A row materialised from a shared Provider is always `Acp`.
    ///
    /// The `Claude` and `Codex` kinds name the config file an Agent owns, which is
    /// the native importer's business. They are not launchable: the ACP runtime
    /// refuses a Profile whose kind is not `Acp`, so a bound Provider materialised
    /// with one could not start a session and would not appear in the composer's
    /// selector. Binding therefore agrees with adding a Provider on the Agent page.
    #[test]
    fn a_bound_row_is_always_acp_whatever_the_agent() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-bind-kind-{}",
            vibex_core::RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let service = ProviderConfigService::new(dir.join("state.db"));
        service.open_connection().unwrap();

        for (agent, protocol) in [
            ("claude", vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES),
            ("codex", vibex_core::WIRE_PROTOCOL_OPENAI_RESPONSES),
            ("goose", vibex_core::WIRE_PROTOCOL_OPENAI_CHAT_COMPLETIONS),
        ] {
            let shared = service
                .create_model_provider_profile(vibex_core::ModelProviderProfileCreateRequest {
                    display_name: format!("For {agent}"),
                    vendor_hint: None,
                    endpoints: vec![vibex_core::ModelProviderEndpoint {
                        id: "api".to_string(),
                        kind: vibex_core::ModelProviderEndpointKind::Api,
                        url: "https://api.example.com/v1".to_string(),
                        wire_protocol_id: Some(protocol.to_string()),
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
            let bound = service
                .bind_provider_to_agent(vibex_core::AgentModelProviderBindRequest {
                    provider_profile_id: vibex_core::ProviderProfileId::new(),
                    model_provider_profile_id: Some(shared.id.clone()),
                    agent_id: vibex_core::AgentId::parse(agent).unwrap(),
                    make_default: false,
                })
                .unwrap();
            assert_eq!(
                bound.kind,
                vibex_core::ProviderKind::Acp,
                "{agent} must get an Acp Profile, or the ACP runtime would refuse to start it"
            );
        }

        std::fs::remove_dir_all(&dir).ok();
    }
}

#[cfg(test)]
mod agent_page_provider_kind_tests {
    use super::*;

    /// A Provider added on an Agent page is always `Acp`, whichever Agent it is.
    ///
    /// That is what makes it selectable in the composer: the selector lists `Acp`
    /// Profiles. The `Claude` and `Codex` kinds appear elsewhere — in the hook
    /// installer and the native-import reader, which need to know which config
    /// file an Agent owns — and a Provider added for claude or codex from the
    /// Agent page is not one of those.
    #[test]
    fn a_provider_added_for_claude_or_codex_is_still_acp() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-agent-page-kind-{}",
            vibex_core::RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let service = ProviderConfigService::new(dir.join("state.db"));
        service.open_connection().unwrap();

        // One protocol each Agent can speak: the create path validates that even
        // though it does not consult the Agent for the kind.
        for (agent, wire_api) in [
            (
                "claude",
                vibex_core::ProviderModelWireApi::AnthropicMessages,
            ),
            ("codex", vibex_core::ProviderModelWireApi::OpenaiResponses),
            (
                "goose",
                vibex_core::ProviderModelWireApi::OpenaiChatCompletions,
            ),
        ] {
            let created = service
                .create_agent_model_provider_profile(
                    vibex_core::AgentModelProviderProfileCreateRequest {
                        agent_id: vibex_core::AgentId::parse(agent).unwrap(),
                        display_name: format!("For {agent}"),
                        account_alias: None,
                        base_url: Some("https://api.example.com/v1".to_string()),
                        default_model: Some("shared-model".to_string()),
                        small_model: None,
                        large_model: None,
                        configured_models: vec![vibex_core::ProviderConfiguredModel {
                            id: "shared-model".to_string(),
                            display_name: None,
                            enabled: true,
                            wire_api: Some(wire_api),
                            capabilities: Default::default(),
                        }],
                        reasoning_effort: None,
                        sandbox_defaults: None,
                        network_defaults: None,
                        permission_defaults: None,
                        provider_options: None,
                        secret_references: Vec::new(),
                    },
                )
                .unwrap();
            assert_eq!(
                created.kind,
                vibex_core::ProviderKind::Acp,
                "{agent} must still get an Acp Profile from this entry point, or it would \
                 not appear in the composer's selector"
            );
        }

        std::fs::remove_dir_all(&dir).ok();
    }
}

#[cfg(test)]
mod bound_provider_usability_tests {
    use super::*;

    /// A bound Provider is launchable, like one added on the Agent page.
    ///
    /// The report: the same address, key and models work when added on the Agent
    /// page and fail when enabled from the Providers page. The difference is the
    /// ACP runtime config — the Agent page inherits it, and binding did not, so the
    /// row had no ACP configuration and launching stopped at
    /// `acp_config_missing`.
    #[test]
    fn a_bound_provider_can_be_launched() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-bound-launch-{}",
            vibex_core::RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let service = ProviderConfigService::new(dir.join("state.db"));
        service.open_connection().unwrap();
        let agent_id = vibex_core::AgentId::parse("opencode").unwrap();

        let shared = service
            .create_model_provider_profile(vibex_core::ModelProviderProfileCreateRequest {
                display_name: "Design".to_string(),
                vendor_hint: None,
                endpoints: vec![vibex_core::ModelProviderEndpoint {
                    id: "api".to_string(),
                    kind: vibex_core::ModelProviderEndpointKind::Api,
                    url: "https://api.example.com/v1".to_string(),
                    wire_protocol_id: Some(
                        vibex_core::WIRE_PROTOCOL_OPENAI_CHAT_COMPLETIONS.to_string(),
                    ),
                }],
                proxy_policy: vibex_core::ModelProviderProxyPolicy::InheritSystem,
                credentials: Vec::new(),
                configured_models: vec![vibex_core::ModelProviderCatalogEntry {
                    id: "design-model".to_string(),
                    display_name: None,
                    enabled: true,
                    capabilities: Default::default(),
                    metadata: Default::default(),
                }],
                default_model_id: Some("design-model".to_string()),
                headers: Vec::new(),
                metadata: Default::default(),
                status: vibex_core::ModelProviderProfileStatus::Enabled,
            })
            .unwrap();

        let bound = service
            .bind_provider_to_agent(vibex_core::AgentModelProviderBindRequest {
                provider_profile_id: vibex_core::ProviderProfileId::new(),
                model_provider_profile_id: Some(shared.id.clone()),
                agent_id: agent_id.clone(),
                make_default: false,
            })
            .unwrap();

        // The call the runtime makes when starting a session. It fails with
        // `acp_config_missing` when the row has no ACP configuration.
        let config = service
            .get_acp_profile_config(bound.id.clone())
            .expect("a bound Provider must carry the ACP config a session launches with");
        assert!(
            !config.command.trim().is_empty(),
            "the ACP config must name a command, or the runtime has nothing to spawn"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// Binding leaves the row as usable as creating it by hand does.
    #[test]
    fn a_bound_provider_matches_a_hand_added_one() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-bound-parity-{}",
            vibex_core::RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let service = ProviderConfigService::new(dir.join("state.db"));
        service.open_connection().unwrap();
        let agent_id = vibex_core::AgentId::parse("opencode").unwrap();

        // The hand-added one, which works.
        let manual = service
            .create_agent_model_provider_profile(
                vibex_core::AgentModelProviderProfileCreateRequest {
                    agent_id: agent_id.clone(),
                    display_name: "Design-2".to_string(),
                    account_alias: None,
                    base_url: Some("https://api.example.com/v1".to_string()),
                    default_model: Some("design-model".to_string()),
                    small_model: None,
                    large_model: None,
                    configured_models: vec![vibex_core::ProviderConfiguredModel {
                        id: "design-model".to_string(),
                        display_name: None,
                        enabled: true,
                        wire_api: Some(vibex_core::ProviderModelWireApi::OpenaiChatCompletions),
                        capabilities: Default::default(),
                    }],
                    reasoning_effort: None,
                    sandbox_defaults: None,
                    network_defaults: None,
                    permission_defaults: None,
                    provider_options: None,
                    secret_references: Vec::new(),
                },
            )
            .unwrap();
        let manual_config = service
            .get_acp_profile_config(manual.id.clone())
            .expect("the hand-added Provider is the working reference");

        // The bound one, which failed.
        let shared = service
            .create_model_provider_profile(vibex_core::ModelProviderProfileCreateRequest {
                display_name: "Design".to_string(),
                vendor_hint: None,
                endpoints: vec![vibex_core::ModelProviderEndpoint {
                    id: "api".to_string(),
                    kind: vibex_core::ModelProviderEndpointKind::Api,
                    url: "https://api.example.com/v1".to_string(),
                    wire_protocol_id: Some(
                        vibex_core::WIRE_PROTOCOL_OPENAI_CHAT_COMPLETIONS.to_string(),
                    ),
                }],
                proxy_policy: vibex_core::ModelProviderProxyPolicy::InheritSystem,
                credentials: Vec::new(),
                configured_models: vec![vibex_core::ModelProviderCatalogEntry {
                    id: "design-model".to_string(),
                    display_name: None,
                    enabled: true,
                    capabilities: Default::default(),
                    metadata: Default::default(),
                }],
                default_model_id: Some("design-model".to_string()),
                headers: Vec::new(),
                metadata: Default::default(),
                status: vibex_core::ModelProviderProfileStatus::Enabled,
            })
            .unwrap();
        let bound = service
            .bind_provider_to_agent(vibex_core::AgentModelProviderBindRequest {
                provider_profile_id: vibex_core::ProviderProfileId::new(),
                model_provider_profile_id: Some(shared.id.clone()),
                agent_id,
                make_default: false,
            })
            .unwrap();
        let bound_config = service
            .get_acp_profile_config(bound.id.clone())
            .expect("the bound Provider must carry ACP config too");

        assert_eq!(
            bound_config.command, manual_config.command,
            "both entry points must launch the same ACP command"
        );
        assert_eq!(
            bound_config.args, manual_config.args,
            "and the same arguments"
        );

        std::fs::remove_dir_all(&dir).ok();
    }
}

#[cfg(test)]
mod visible_shared_provider_tests {
    use super::*;

    /// The page's list omits the machinery the store has to hold.
    ///
    /// Three kinds of row are not Suppliers anyone added: the per-kind local
    /// defaults, the per-Agent `XXX ACP` launch configs, and the gateway's own
    /// hidden Profile. They have to exist — the ACP runtime launches through the
    /// second — but drawing them made the Providers page look like it contained
    /// entries nobody created.
    #[test]
    fn the_page_list_hides_scaffolding_and_keeps_real_providers() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-visible-list-{}",
            vibex_core::RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let service = ProviderConfigService::new(dir.join("state.db"));
        service.open_connection().unwrap();
        let agent_id = vibex_core::AgentId::parse("opencode").unwrap();

        // A real Provider, added the way a reader adds one.
        service
            .create_agent_model_provider_profile(
                vibex_core::AgentModelProviderProfileCreateRequest {
                    agent_id: agent_id.clone(),
                    display_name: "design".to_string(),
                    account_alias: None,
                    base_url: Some("https://api.example.com/v1".to_string()),
                    default_model: Some("design-model".to_string()),
                    small_model: None,
                    large_model: None,
                    configured_models: vec![vibex_core::ProviderConfiguredModel {
                        id: "design-model".to_string(),
                        display_name: None,
                        enabled: true,
                        wire_api: Some(vibex_core::ProviderModelWireApi::OpenaiChatCompletions),
                        capabilities: Default::default(),
                    }],
                    reasoning_effort: None,
                    sandbox_defaults: None,
                    network_defaults: None,
                    permission_defaults: None,
                    provider_options: None,
                    secret_references: Vec::new(),
                },
            )
            .unwrap();

        // With the per-kind placeholders gone, a fresh database holds only what the
        // reader added. The filter still earns its place — the `ACP` launch configs
        // and the gateway's own Profile are machinery — but it no longer has to hide
        // a placeholder per Provider kind.
        let every = service.list_model_provider_profiles().unwrap();
        let visible = service.list_visible_model_provider_profiles().unwrap();

        assert_eq!(
            every.len(),
            visible.len(),
            "nothing seeded should need hiding: every {every:?}"
        );
        assert!(
            visible
                .iter()
                .any(|profile| profile.display_name == "design"),
            "the Provider the reader added must survive the filter"
        );
        for hidden in ["local default", "ACP"] {
            assert!(
                visible
                    .iter()
                    .all(|profile| !profile.display_name.contains(hidden)),
                "{hidden} entries must not reach the page: {:?}",
                visible
                    .iter()
                    .map(|profile| profile.display_name.as_str())
                    .collect::<Vec<_>>()
            );
        }

        std::fs::remove_dir_all(&dir).ok();
    }
}

#[cfg(test)]
mod launch_reads_v2_tests {
    use super::*;

    /// A launch reads the ACP config from the v2 runtime Profile.
    ///
    /// The step this establishes is narrow and worth stating precisely: the launch
    /// path no longer needs the legacy row's serialised config, because the v2
    /// runtime Profile carries the whole `AcpProviderConfig`.
    ///
    /// It is not yet the case that v2 is authoritative. The compatibility backfill
    /// re-projects every legacy row on each migration run, so a change made directly
    /// on the v2 side is overwritten the next time a connection opens. Reversing that
    /// means writing v2 first and projecting to v1 — a separate step, and the one
    /// that actually retires the legacy row.
    #[test]
    fn a_launch_can_be_described_by_the_v2_runtime_profile_alone() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-launch-v2-{}",
            vibex_core::RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let service = ProviderConfigService::new(dir.join("state.db"));
        service.open_connection().unwrap();
        let agent_id = vibex_core::AgentId::parse("opencode").unwrap();

        let created = service
            .create_agent_model_provider_profile(
                vibex_core::AgentModelProviderProfileCreateRequest {
                    agent_id: agent_id.clone(),
                    display_name: "design".to_string(),
                    account_alias: None,
                    base_url: Some("https://api.example.com/v1".to_string()),
                    default_model: Some("model-a".to_string()),
                    small_model: None,
                    large_model: None,
                    configured_models: vec![vibex_core::ProviderConfiguredModel {
                        id: "model-a".to_string(),
                        display_name: None,
                        enabled: true,
                        wire_api: Some(vibex_core::ProviderModelWireApi::OpenaiChatCompletions),
                        capabilities: Default::default(),
                    }],
                    reasoning_effort: None,
                    sandbox_defaults: None,
                    network_defaults: None,
                    permission_defaults: None,
                    provider_options: None,
                    secret_references: Vec::new(),
                },
            )
            .unwrap();

        let legacy = service.get_acp_profile_config(created.id.clone()).unwrap();
        let launch = service
            .get_acp_profile_config_for_launch(created.id.clone())
            .unwrap();

        // Everything a session needs must survive the v2 round trip: a launch that
        // lost the catalogue would come back with no models to offer.
        assert_eq!(launch.command, legacy.command);
        assert_eq!(launch.args, legacy.args);
        assert_eq!(launch.models, legacy.models);
        assert_eq!(launch.modes, legacy.modes);
        assert_eq!(launch.features, legacy.features);
        assert_eq!(launch.disabled_tools, legacy.disabled_tools);
        assert_eq!(launch.process_strategy, legacy.process_strategy);
        assert_eq!(launch.terminal_tools, legacy.terminal_tools);

        std::fs::remove_dir_all(&dir).ok();
    }
}

#[cfg(test)]
mod shared_record_authority_tests {
    use super::*;

    /// After the cutover, a change made on the v2 side is not overwritten.
    ///
    /// This is what makes the shared record authoritative rather than merely equal.
    /// Before migration 73 recorded the decision, every connection ran the backfill,
    /// which re-projected the legacy row over the v2 one — so a v2 edit survived only
    /// until the next read.
    #[test]
    fn a_v2_edit_survives_reopening_the_database() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-authority-{}",
            vibex_core::RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let service = ProviderConfigService::new(dir.join("state.db"));
        service.open_connection().unwrap();
        let agent_id = vibex_core::AgentId::parse("opencode").unwrap();

        let created = service
            .create_agent_model_provider_profile(
                vibex_core::AgentModelProviderProfileCreateRequest {
                    agent_id: agent_id.clone(),
                    display_name: "design".to_string(),
                    account_alias: None,
                    base_url: Some("https://api.example.com/v1".to_string()),
                    default_model: Some("model-a".to_string()),
                    small_model: None,
                    large_model: None,
                    configured_models: vec![vibex_core::ProviderConfiguredModel {
                        id: "model-a".to_string(),
                        display_name: None,
                        enabled: true,
                        wire_api: Some(vibex_core::ProviderModelWireApi::OpenaiChatCompletions),
                        capabilities: Default::default(),
                    }],
                    reasoning_effort: None,
                    sandbox_defaults: None,
                    network_defaults: None,
                    permission_defaults: None,
                    provider_options: None,
                    secret_references: Vec::new(),
                },
            )
            .unwrap();

        // Change the shared record only, the way a v2-side edit would.
        let conn = service.open_connection().unwrap();
        let mut shared =
            vibex_db::ModelProviderProfileRepository::get_by_legacy_profile(&conn, &created.id)
                .unwrap()
                .expect("the shared record must exist");
        shared.display_name = "renamed-on-v2".to_string();
        shared.revision = shared.revision.saturating_add(1);
        shared.updated_at_ms = shared.updated_at_ms.saturating_add(1);
        vibex_db::ModelProviderProfileRepository::update(&conn, &shared, shared.revision - 1)
            .unwrap();
        drop(conn);

        // Reopening runs the migrations, and with them the backfill that used to
        // overwrite this.
        let conn = service.open_connection().unwrap();
        let after =
            vibex_db::ModelProviderProfileRepository::get_by_legacy_profile(&conn, &created.id)
                .unwrap()
                .expect("the shared record must still exist");
        assert_eq!(
            after.display_name, "renamed-on-v2",
            "the shared record is authoritative after the cutover; the backfill must not rewrite it"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// The compatibility backfill still creates a record that is missing.
    ///
    /// Authority is not the same as "stop projecting": a legacy row written
    /// without a shared record — by an older build, or by a writer that only
    /// knows the v1 shape — still needs one, or its Provider would vanish from
    /// the v2 side.
    ///
    /// The backfill runs as part of the migration chain, not on every
    /// connection: `open_connection` asks the database whether it is current
    /// and skips the chain when it is. So the case is exercised the way it
    /// really happens — a legacy row appears behind an already-current
    /// database, and the next migration run projects it.
    #[test]
    fn the_backfill_still_creates_a_missing_record() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-authority-missing-{}",
            vibex_core::RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let service = ProviderConfigService::new(dir.join("state.db"));
        service.open_connection().unwrap();

        // A legacy row written directly, with no projection behind it.
        let mut conn = service.open_connection().unwrap();
        let legacy = vibex_core::ProviderProfile {
            id: vibex_core::ProviderProfileId::new(),
            agent_id: vibex_core::AgentId::parse("opencode").unwrap(),
            kind: vibex_core::ProviderKind::Acp,
            display_name: "orphan".to_string(),
            status: vibex_core::ProviderProfileStatus::Enabled,
            account_alias: None,
            base_url: Some("https://api.example.com/v1".to_string()),
            default_model: Some("model-a".to_string()),
            small_model: None,
            large_model: None,
            configured_models: vec![vibex_core::ProviderConfiguredModel {
                id: "model-a".to_string(),
                display_name: None,
                enabled: true,
                wire_api: Some(vibex_core::ProviderModelWireApi::OpenaiChatCompletions),
                capabilities: Default::default(),
            }],
            reasoning_effort: None,
            sandbox_defaults: vibex_core::ProviderSandboxDefaults::workspace_write_ask_on_risk(),
            network_defaults: vibex_core::ProviderNetworkDefaults::local_default(),
            permission_defaults: vibex_core::ProviderPermissionDefaults::ask_on_risk(),
            provider_options: vibex_core::ProviderOptions::empty(),
            secrets: Vec::new(),
            created_at_ms: 1,
            updated_at_ms: 1,
            deleted_at_ms: None,
        };
        vibex_db::ProviderProfileRepository::insert(&conn, &legacy).unwrap();

        // A current database skips the chain, so this read proves the backfill
        // is what the projection depends on rather than something a plain open
        // performs.
        let unprojected =
            vibex_db::ModelProviderProfileRepository::get_by_legacy_profile(&conn, &legacy.id)
                .unwrap();
        assert!(
            unprojected.is_none(),
            "a plain open must not run the backfill on a current database"
        );

        vibex_db::apply_migrations(&mut conn).unwrap();
        let projected =
            vibex_db::ModelProviderProfileRepository::get_by_legacy_profile(&conn, &legacy.id)
                .unwrap();
        assert!(
            projected.is_some(),
            "a legacy row with no shared record must still be projected"
        );

        std::fs::remove_dir_all(&dir).ok();
    }
}

#[cfg(test)]
mod write_direction_tests {
    use super::*;

    /// Creation writes the shared record before the legacy launch row.
    ///
    /// The order is the whole point of the reversal: with the shared record written
    /// second, an interrupted create could leave a launch row whose Provider was
    /// never made, and the legacy shape would still be the thing that came first.
    ///
    /// What this can observe from outside is that a create which fails to project
    /// leaves nothing behind, rather than a launch row alone. So the test creates a
    /// Provider and asserts both records exist and point at each other — the
    /// observable consequence of having written the shared record first.
    #[test]
    fn creation_leaves_both_records_linked() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-write-order-{}",
            vibex_core::RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let service = ProviderConfigService::new(dir.join("state.db"));
        service.open_connection().unwrap();

        // The Agent page's entry point, because an ACP Profile needs the inherited
        // ACP config to be valid; the ordering guarantee is the same either way.
        let created = service
            .create_agent_model_provider_profile(
                vibex_core::AgentModelProviderProfileCreateRequest {
                    agent_id: vibex_core::AgentId::parse("opencode").unwrap(),
                    display_name: "design".to_string(),
                    account_alias: None,
                    base_url: Some("https://api.example.com/v1".to_string()),
                    default_model: Some("model-a".to_string()),
                    small_model: None,
                    large_model: None,
                    configured_models: vec![vibex_core::ProviderConfiguredModel {
                        id: "model-a".to_string(),
                        display_name: None,
                        enabled: true,
                        wire_api: Some(vibex_core::ProviderModelWireApi::OpenaiChatCompletions),
                        capabilities: Default::default(),
                    }],
                    reasoning_effort: None,
                    sandbox_defaults: None,
                    network_defaults: None,
                    permission_defaults: None,
                    provider_options: None,
                    secret_references: Vec::new(),
                },
            )
            .unwrap();

        let conn = service.open_connection().unwrap();
        let shared =
            vibex_db::ModelProviderProfileRepository::get_by_legacy_profile(&conn, &created.id)
                .unwrap()
                .expect("the shared record must exist");
        assert_eq!(
            shared.legacy_provider_profile_id.as_ref(),
            Some(&created.id),
            "the two must point at each other, or a later edit cannot find the row"
        );
        // And there must be exactly one, not one per write path.
        let all = vibex_db::ModelProviderProfileRepository::list(&conn).unwrap();
        let same_name = all
            .iter()
            .filter(|profile| profile.display_name == "design")
            .count();
        assert_eq!(
            same_name, 1,
            "a single create must leave a single shared record, found {same_name}"
        );

        std::fs::remove_dir_all(&dir).ok();
    }
}

#[cfg(test)]
mod write_order_tests {
    use super::*;

    /// An edit reaches the shared record even if the launch row never changes.
    ///
    /// The observable difference the ordering makes: the shared record is written
    /// first, so it reflects the edit as soon as it is made, rather than after the
    /// projection that follows. This asserts the edit lands on the shared record —
    /// which the previous direction also achieved, but through the legacy row, so a
    /// failure in between would have lost it.
    #[test]
    fn an_edit_is_on_the_shared_record_after_the_call_returns() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-write-order-edit-{}",
            vibex_core::RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let service = ProviderConfigService::new(dir.join("state.db"));
        service.open_connection().unwrap();

        let created = service
            .create_agent_model_provider_profile(
                vibex_core::AgentModelProviderProfileCreateRequest {
                    agent_id: vibex_core::AgentId::parse("opencode").unwrap(),
                    display_name: "before".to_string(),
                    account_alias: None,
                    base_url: Some("https://api.example.com/v1".to_string()),
                    default_model: Some("model-a".to_string()),
                    small_model: None,
                    large_model: None,
                    configured_models: vec![vibex_core::ProviderConfiguredModel {
                        id: "model-a".to_string(),
                        display_name: None,
                        enabled: true,
                        wire_api: Some(vibex_core::ProviderModelWireApi::OpenaiChatCompletions),
                        capabilities: Default::default(),
                    }],
                    reasoning_effort: None,
                    sandbox_defaults: None,
                    network_defaults: None,
                    permission_defaults: None,
                    provider_options: None,
                    secret_references: Vec::new(),
                },
            )
            .unwrap();
        service
            .update_profile(vibex_core::ProviderProfileUpdateRequest {
                provider_profile_id: created.id.clone(),
                display_name: Some("after".to_string()),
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
            })
            .unwrap();

        let conn = service.open_connection().unwrap();
        let shared =
            vibex_db::ModelProviderProfileRepository::get_by_legacy_profile(&conn, &created.id)
                .unwrap()
                .expect("the shared record must exist");
        assert_eq!(
            shared.display_name, "after",
            "the edit must be on the shared record, not only on the launch row"
        );

        std::fs::remove_dir_all(&dir).ok();
    }
}

#[cfg(test)]
mod workspace_key_tests {
    use super::*;
    use std::path::Path;

    /// The projection key is a bounded identity, never a path.
    ///
    /// The engine validates it before materializing an overlay, so a caller that
    /// hands it a checkout path fails the whole launch with
    /// `agent_projection_workspace_key_invalid`. That is exactly what a terminal
    /// session did before this was shared with the ACP path.
    #[test]
    fn the_workspace_key_is_a_stable_identity_not_a_path() {
        let key = workspace_projection_key(Path::new("/home/someone/code/a project"));
        assert!(key.starts_with("workspace_"));
        assert!(
            !key.contains('/') && !key.contains(' '),
            "the key must be a token, not a path: {key}"
        );
        assert!(
            key.chars()
                .all(|character| character.is_ascii_alphanumeric() || character == '_'),
            "the engine accepts only alphanumerics, `-`, `_` and `.`: {key}"
        );
        assert!(key.len() <= MAX_WORKSPACE_KEY_LEN);
    }

    /// The same checkout always derives the same key, so a session that switched
    /// between ACP and terminal mode stays on one projection.
    #[test]
    fn the_key_is_stable_for_one_checkout_and_distinct_across_checkouts() {
        let a = workspace_projection_key(Path::new("/code/vibex"));
        let b = workspace_projection_key(Path::new("/code/vibex"));
        let other = workspace_projection_key(Path::new("/code/vibex-other"));
        assert_eq!(a, b);
        assert_ne!(a, other);
    }
}

#[cfg(test)]
mod shared_provider_fanout_tests {
    use super::*;
    use crate::acp_config_from_options;

    /// A Provider created on an Agent page, with that Agent's launch row behind
    /// it, plus a second Agent bound to the same record.
    fn shared_with_two_agents(
        service: &ProviderConfigService,
    ) -> (
        vibex_core::ProviderProfile,
        vibex_core::ProviderProfile,
        ModelProviderProfile,
    ) {
        let first = service
            .create_agent_model_provider_profile(
                vibex_core::AgentModelProviderProfileCreateRequest {
                    agent_id: vibex_core::AgentId::parse("claude").unwrap(),
                    display_name: "Team".to_string(),
                    account_alias: None,
                    base_url: Some("https://api.example.invalid".to_string()),
                    default_model: Some("alpha".to_string()),
                    small_model: None,
                    large_model: None,
                    configured_models: vec![vibex_core::ProviderConfiguredModel {
                        id: "alpha".to_string(),
                        display_name: None,
                        enabled: true,
                        wire_api: Some(vibex_core::ProviderModelWireApi::AnthropicMessages),
                        capabilities: Default::default(),
                    }],
                    reasoning_effort: None,
                    sandbox_defaults: None,
                    network_defaults: None,
                    permission_defaults: None,
                    provider_options: None,
                    secret_references: Vec::new(),
                },
            )
            .unwrap();
        let second = service
            .bind_provider_to_agent(vibex_core::AgentModelProviderBindRequest {
                provider_profile_id: vibex_core::ProviderProfileId::new(),
                model_provider_profile_id: service
                    .list_model_provider_profiles()
                    .unwrap()
                    .into_iter()
                    .find(|profile| profile.legacy_provider_profile_id.as_ref() == Some(&first.id))
                    .map(|profile| profile.id),
                agent_id: vibex_core::AgentId::parse("deepseek-harness").unwrap(),
                make_default: false,
            })
            .unwrap();
        let shared = service
            .list_model_provider_profiles()
            .unwrap()
            .into_iter()
            .find(|profile| profile.legacy_provider_profile_id.as_ref() == Some(&first.id))
            .expect("the Agent page's Provider is a shared record");
        (first, second, shared)
    }

    fn model_ids(profile: &vibex_core::ProviderProfile) -> Vec<String> {
        profile
            .configured_models
            .iter()
            .map(|model| model.id.clone())
            .collect()
    }

    /// The report: a Model added on the Providers page never reached the Agents.
    ///
    /// The record names one launch row and the second Agent's row was reached
    /// only through its binding, so projecting the record's own pointer updated
    /// one Agent and silently skipped the other. Both rows, both bindings and
    /// both ACP catalogues have to gain the Model.
    #[test]
    fn a_model_added_on_the_providers_page_reaches_every_agent() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-shared-fanout-{}",
            vibex_core::RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let service = ProviderConfigService::new(dir.join("state.db"));
        service.open_connection().unwrap();
        let (first, second, shared) = shared_with_two_agents(&service);

        let mut next = shared.clone();
        next.configured_models
            .push(vibex_core::ModelProviderCatalogEntry {
                id: "beta".to_string(),
                display_name: Some("Beta".to_string()),
                enabled: true,
                metadata: Vec::new(),
                capabilities: Default::default(),
            });
        next.display_name = "Team renamed".to_string();
        service
            .update_model_provider_profile(vibex_core::ModelProviderProfileUpdateRequest {
                profile: next,
                expected_revision: shared.revision,
            })
            .unwrap();

        let conn = service.open_connection().unwrap();
        for row in [&first, &second] {
            let legacy = vibex_db::ProviderProfileRepository::get(&conn, &row.id)
                .unwrap()
                .expect("the launch row must still exist");
            assert!(
                model_ids(&legacy).contains(&"beta".to_string()),
                "{} must be offered the Model the Provider gained, has {:?}",
                row.agent_id.as_str(),
                model_ids(&legacy)
            );
            assert_eq!(legacy.display_name, "Team renamed");
            assert!(
                acp_config_from_options(&legacy.provider_options)
                    .unwrap()
                    .expect("the row keeps its ACP config")
                    .models
                    .contains(&"beta".to_string()),
                "the ACP catalogue is what a session reads its Models from"
            );
            let binding = vibex_db::AgentModelProviderBindingRepository::get_by_legacy_profile(
                &conn, &row.id,
            )
            .unwrap()
            .expect("the row must still have a binding");
            assert!(
                binding
                    .configured_models
                    .iter()
                    .any(|model| model.provider_model_id == "beta" && model.enabled),
                "the binding is what the projection engine reads, got {:?}",
                binding
                    .configured_models
                    .iter()
                    .map(|model| model.provider_model_id.clone())
                    .collect::<Vec<_>>()
            );
            let runtime =
                vibex_db::AgentRuntimeProfileRepository::get_by_legacy_profile(&conn, &row.id)
                    .unwrap()
                    .expect("the row must still have a runtime");
            assert!(
                runtime.models.contains(&"beta".to_string()),
                "the runtime Profile carries a second copy of the catalogue, got {:?}",
                runtime.models
            );
        }

        std::fs::remove_dir_all(&dir).ok();
    }

    /// The mirror case: removing a Model on the Providers page takes it away
    /// from every Agent, not just the one the record points at.
    #[test]
    fn a_model_removed_on_the_providers_page_leaves_every_agent() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-shared-fanout-remove-{}",
            vibex_core::RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let service = ProviderConfigService::new(dir.join("state.db"));
        service.open_connection().unwrap();
        let (first, second, shared) = shared_with_two_agents(&service);

        let mut next = shared.clone();
        next.configured_models.clear();
        next.default_model_id = None;
        service
            .update_model_provider_profile(vibex_core::ModelProviderProfileUpdateRequest {
                profile: next,
                expected_revision: shared.revision,
            })
            .unwrap();

        let conn = service.open_connection().unwrap();
        for row in [&first, &second] {
            let legacy = vibex_db::ProviderProfileRepository::get(&conn, &row.id)
                .unwrap()
                .expect("the launch row must still exist");
            assert!(
                legacy.configured_models.is_empty(),
                "{} must lose the Model the Provider dropped, has {:?}",
                row.agent_id.as_str(),
                model_ids(&legacy)
            );
            assert!(
                legacy.default_model.is_none(),
                "a default naming a Model that no longer exists would launch something else"
            );
            let binding = vibex_db::AgentModelProviderBindingRepository::get_by_legacy_profile(
                &conn, &row.id,
            )
            .unwrap()
            .expect("the row must still have a binding");
            assert!(binding.configured_models.is_empty());
        }

        std::fs::remove_dir_all(&dir).ok();
    }

    /// An edit made on an Agent page must not shrink the Provider.
    ///
    /// The Agent's list is a view narrowed to the protocols that Agent speaks,
    /// so folding it back wholesale deleted every Model the other Agents could
    /// reach. This is the regression the merge exists for.
    #[test]
    fn an_agent_page_edit_does_not_shrink_the_shared_catalogue() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-shared-narrow-{}",
            vibex_core::RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let service = ProviderConfigService::new(dir.join("state.db"));
        service.open_connection().unwrap();

        let shared = service
            .create_model_provider_profile(vibex_core::ModelProviderProfileCreateRequest {
                display_name: "Two protocols".to_string(),
                vendor_hint: None,
                endpoints: vec![
                    vibex_core::ModelProviderEndpoint {
                        id: "api-chat".to_string(),
                        kind: vibex_core::ModelProviderEndpointKind::Api,
                        url: "https://chat.example.invalid".to_string(),
                        wire_protocol_id: Some(
                            vibex_core::WIRE_PROTOCOL_OPENAI_CHAT_COMPLETIONS.to_string(),
                        ),
                    },
                    vibex_core::ModelProviderEndpoint {
                        id: "api-messages".to_string(),
                        kind: vibex_core::ModelProviderEndpointKind::Api,
                        url: "https://messages.example.invalid".to_string(),
                        wire_protocol_id: Some(
                            vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES.to_string(),
                        ),
                    },
                ],
                proxy_policy: vibex_core::ModelProviderProxyPolicy::InheritSystem,
                credentials: Vec::new(),
                configured_models: vec![
                    vibex_core::ModelProviderCatalogEntry {
                        id: "chat-model".to_string(),
                        display_name: None,
                        enabled: true,
                        metadata: vec![vibex_core::ProviderBindingMetadata {
                            key: "wireApi".to_string(),
                            value: vibex_core::WIRE_PROTOCOL_OPENAI_CHAT_COMPLETIONS.to_string(),
                        }],
                        capabilities: Default::default(),
                    },
                    vibex_core::ModelProviderCatalogEntry {
                        id: "claude-model".to_string(),
                        display_name: None,
                        enabled: true,
                        metadata: vec![vibex_core::ProviderBindingMetadata {
                            key: "wireApi".to_string(),
                            value: vibex_core::WIRE_PROTOCOL_ANTHROPIC_MESSAGES.to_string(),
                        }],
                        capabilities: Default::default(),
                    },
                ],
                default_model_id: Some("chat-model".to_string()),
                headers: Vec::new(),
                metadata: Default::default(),
                status: vibex_core::ModelProviderProfileStatus::Enabled,
            })
            .unwrap();

        // goose speaks Chat only, so its view of the record is the narrower one.
        let goose = service
            .bind_provider_to_agent(vibex_core::AgentModelProviderBindRequest {
                provider_profile_id: vibex_core::ProviderProfileId::new(),
                model_provider_profile_id: Some(shared.id.clone()),
                agent_id: vibex_core::AgentId::parse("goose").unwrap(),
                make_default: false,
            })
            .unwrap();
        // Saving a narrower list from the Agent page is what used to delete the
        // other Model from the record. The list it saves is the record's Models
        // filtered to the protocols this Agent speaks, which is exactly the view
        // the Agent's editor shows.
        let narrowed = goose
            .configured_models
            .iter()
            .filter(|model| model.id == "chat-model")
            .cloned()
            .collect::<Vec<_>>();
        service
            .update_agent_model_provider_profile(
                vibex_core::AgentModelProviderProfileUpdateRequest {
                    agent_id: goose.agent_id.clone(),
                    provider_profile_id: goose.id.clone(),
                    display_name: None,
                    status: None,
                    account_alias: None,
                    base_url: None,
                    default_model: None,
                    small_model: None,
                    large_model: None,
                    configured_models: Some(narrowed),
                    reasoning_effort: None,
                    sandbox_defaults: None,
                    network_defaults: None,
                    permission_defaults: None,
                    provider_options: None,
                },
            )
            .unwrap();

        let after = service
            .list_model_provider_profiles()
            .unwrap()
            .into_iter()
            .find(|profile| profile.id == shared.id)
            .expect("the record must still be listed");
        let ids = after
            .configured_models
            .iter()
            .map(|model| model.id.clone())
            .collect::<Vec<_>>();
        assert!(
            ids.contains(&"claude-model".to_string()),
            "an Agent's narrower view must not delete a Model the others can reach, got {ids:?}"
        );

        std::fs::remove_dir_all(&dir).ok();
    }
}
