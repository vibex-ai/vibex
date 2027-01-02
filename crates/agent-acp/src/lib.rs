//! Generic ACP Agent provider foundation.
//!
//! This crate owns ACP-specific adapter boundaries while `vibex-agent` remains
//! provider-neutral. The first implementation uses an internal client seam so
//! deterministic tests can validate Vibex timeline mapping without starting a
//! real ACP CLI.

use std::collections::BTreeMap;
use std::fmt;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde::Serialize;
use serde_json::{Value, json};
use thiserror::Error;
use vibex_agent::{
    AgentProvider, AgentUsageTelemetryEvent, CACHED_SESSION_COMMAND_CATALOG_SOURCE,
    LIVE_SESSION_COMMAND_CATALOG_SOURCE, ProviderCreateRequest, ProviderElicitationResolution,
    ProviderEvent, ProviderGoalControlResult, ProviderPermissionResolution,
    ProviderRuntimeResources, ProviderSessionEvent, ProviderSessionHandle, ProviderSteerOutcome,
    ProviderSteerRequest, ProviderTurnAttachment, ProviderTurnExecutionIdentity,
    ProviderTurnRequest, ProviderTurnResult, materialize_provider_attachments,
    reject_forbidden_agent_smoke_workspace, resolve_agent_smoke_workspace,
};
use vibex_config_switch::{
    ProviderConfigService, ProviderProfileChangeListener, acp_capabilities_from_config,
};
use vibex_core::{
    AcpProviderConfig, AcpProviderEnvSource, AcpProviderProfileCreateRequest, AgentAuthCatalog,
    AgentAuthenticateRequest, AgentAuthenticateResult, AgentAuthenticationCancelRequest,
    AgentAuthenticationCompleteRequest, AgentCommandDiscoverRequest, AgentCommandDiscoverResponse,
    AgentCommandEntry, AgentCommandExecuteRequest, AgentCommandExecutionBehavior,
    AgentCommandSelectionBehavior, AgentCommandSourceKind, AgentCommandTrigger,
    AgentEventRawExtension, AgentGoalControlRequest, AgentLogoutRequest, AgentMessageDeltaPayload,
    AgentMessagePayload, AgentMessagePhase, AgentModelCapabilities, AgentModelListResponse,
    AgentModelListSource, AgentReasoningEffort, AgentRetryPayload, AgentSessionConfigProbe,
    AgentSessionSafety, AgentUsageCounterOrigin, AgentUsageExecutionContext, ElicitationRequest,
    MessageSubmissionId, PermissionActionDetail, PermissionRequest, PermissionRequestStatus,
    PermissionResponseKind, PermissionResponseOption, PermissionRiskCategory, PlanPayload,
    PlanStepPayload, ProviderBinding, ProviderBindingMetadata, ProviderCapabilities,
    ProviderCapabilitySummary, ProviderKind, ProviderNativeBinding, ProviderProfileId,
    ProviderRunCapabilityProbesRequest, ProviderSessionConfigOption, ProviderSessionConfigValue,
    ReasoningPayload, RequestId, RetryKind, RetryPhase, SessionRuntimeConfigMutationRequest,
    SessionRuntimeConfigMutationResult, SessionRuntimeSelection, SystemNoticeLevel,
    SystemNoticePayload, TimelineErrorPayload, TimelinePayload, TimelineRedactionState,
    ToolCallPayload, ToolCallStatus, UserMessagePayload, VibexError, VibexResult, VibexSessionId,
    unix_timestamp_ms,
};

mod adapter_activation;
mod antigravity;
mod auth;
mod background_work;
mod bridge_contract;
mod claude;
pub mod claude_meta;
mod claude_sdk;
mod claude_session;
mod codex;
mod dialect;
mod events;
pub mod exit_diagnostics;
pub mod fake_agent;
mod goal;
mod grok;
mod host_fs;
mod managed_adapter;
pub mod memory_pressure;
pub mod prepared_sessions;
mod private_fs;
mod process_environment;
mod process_registry;
mod protocol;
mod quota;
mod registry;
mod runtime;
mod runtime_probe;
mod session_attachment_registry;
mod session_config;
mod session_restore;
mod spawn_config;
mod tool_detail;

pub use adapter_activation::VerifiedAcpAdapterActivation;
pub use antigravity::{
    ANTIGRAVITY_1_5_32_ONBOARDING_WORKAROUND_MARKER, ANTIGRAVITY_BROKEN_ONBOARDING_WS_VERSION,
    is_antigravity_1_5_32_version, probe_and_rewrite_antigravity_1_5_32_onboarding_url,
    rewrite_antigravity_1_5_32_onboarding_url,
};
pub use bridge_contract::{
    AcpBridgeContractAdapterReport, AcpBridgeContractRunner, BridgeContractMcpFixture,
};
pub use claude::{
    ClaudeAcpSmokeError, ClaudeAcpSmokeResult, ClaudeBackgroundWorkRegistry, ClaudeExtensionEvent,
    ClaudeTranscriptDeduper, ClaudeTranscriptEvent, ClaudeTranscriptEventKind,
    ClaudeTranscriptTailWatcher, ClaudeWorkKey, claude_prompt_fingerprint,
    claude_transcript_event_input, decode_claude_extension, parse_claude_transcript_line,
    run_claude_agent_acp_smoke,
};
pub use codex::{
    CODEX_FORK_EXTENSION_VERSION, CodexAcpSmokeResult, CodexForkPlan, codex_acp_runtime_home_path,
    decode_codex_extension, plan_codex_fork, prepare_codex_acp_runtime_home,
    run_codex_agent_acp_smoke, write_codex_acp_runtime_config,
};
pub use dialect::{
    AgentDialectProfile, AgentHostRequestDialect, AgentSupportTier, DialectLaunchArg,
    LaunchArgPlacement, McpWireDelivery, agent_dialect_profile, agent_dialect_profiles,
};
pub use events::{
    AgentEventEnricher, AgentEventInput, AgentEventInputSource, CanonicalAgentEvent,
    ClaudeEventEnricher, CodexEventEnricher, NormalizedAgentEvent, PassthroughEventEnricher,
    normalize_agent_event, parse_event_locations, parse_event_meta, stable_event_correlation_id,
};
pub use exit_diagnostics::{
    ExitDiagnosticSummary, ProcessExitFailureKind, strip_ansi_escapes,
    summarize_process_exit_stderr,
};
pub use goal::GoalDialect;
pub use managed_adapter::{
    AcpAdapterHealthReport, ManagedAcpAdapterStore, ManagedAdapterCommand,
    VerifiedAcpAdapterInstallation,
};
pub use private_fs::{ensure_private_runtime_directory, write_private_runtime_file_atomic};
pub use process_environment::{
    WINDOWS_NODE_CHILD_PROCESS_HOOK_NAME, WINDOWS_NODE_CHILD_PROCESS_HOOK_SOURCE,
    apply_windows_node_preload_hook_to_command, sanitize_inherited_appimage_environment,
};
pub use process_registry::{
    AcpProcessCrash, AcpProcessHandle, AcpProcessInstanceId, AcpProcessRegistry,
    AcpProcessSnapshot, AcpProcessStatus, MultiSessionContractEvidence, MultiSessionEvidenceKind,
    ProcessAcquireKey, ProcessLease, ProcessReuseDecision, WorkspaceScope, decide_process_reuse,
};
pub use protocol::{
    AcpOperation, AcpOperationStability, AcpOperationSupport, AcpWireEncoding, CapabilitySource,
    baseline_operation_matrix,
};
pub use registry::{
    AcpAdapterDistribution, AcpAgentCompatibility, AcpCompatibilityRegistry,
    AdapterCompatibilityIdentity, AgentEventEnricherKind, BridgeContractCase,
    BridgeContractCaseResult, BridgeContractEvidenceKind, BridgeContractRequirement,
    BridgeContractStatus, BridgeContractSummary, CapabilityEvidence, CapabilityResolutionInput,
    CapabilitySupport, CommandVariant, CompatibilitySupport, ConfigOptionAliasCompatibility,
    ManagedRuntimeDependency, NativeStateHomePolicy, ResolvedCapability, RestorePolicy,
    TranscriptStrategy, VersionedAgentQuirk, VersionedOperationDescriptor,
    agent_supports_session_config_probe, fallback_reasoning_efforts, fallback_session_modes,
    known_reasoning_effort_values, known_session_mode_values,
};
pub use runtime::{
    AcpRuntimeClient, AcpRuntimeLifecycleBackend, AcpRuntimeSwitchBridge, AcpTerminalAuthRequest,
    AcpTerminalCreateRequest, AcpTerminalExitStatus, AcpTerminalHost, AcpTerminalOutput,
    DisabledAcpTerminalHost, terminal_auth_action_descriptor,
};
pub use runtime_probe::{AgentRuntimeProbeReconcileReport, AgentRuntimeProbeService};
pub use session_attachment_registry::{
    SessionAttachmentAcquireKey, SessionAttachmentAcquireOutput, SessionAttachmentAcquireResult,
    SessionAttachmentEventFence, SessionAttachmentHandle, SessionAttachmentPromptGuard,
    SessionAttachmentRegistry, SessionAttachmentRoute, SessionAttachmentRouteDiagnostic,
    SessionAttachmentRouteRejection, SessionAttachmentState,
};
pub use session_config::{
    CanonicalKeyError, CanonicalSessionConfigKey, RuntimeOptionCatalogAgentEvidence,
    RuntimeOptionCatalogProfileEvidence, RuntimeRouteFacts, RuntimeRouteMemberFacts,
    SessionConfigExtension, SessionConfigFieldKind, SessionConfigFieldRequest,
    SessionConfigOperationEvidence, SessionConfigPlan, SessionConfigPlanner,
    SessionModelCatalogEntry, SessionModelCatalogSource, append_agent_account_runtime_options,
    append_direct_route_runtime_options, build_runtime_option_catalog,
    build_runtime_option_catalog_for_agents, merge_model_catalog, normalize_identifier,
    refresh_runtime_option_catalog_revision, resolve_canonical_option_key, validate_effort_value,
    validate_mode_value, validate_model_value,
};
pub use session_restore::{
    RestoreCapabilityEvidence, RestoreCapabilityMap, classify_restore_error, encoding_name,
    operation_for_method, resolve_restore_compatibility, restore_methods, result_for_failure,
    result_for_success,
};
pub use spawn_config::{
    ProcessConfigField, ProcessConfigStatus, ProcessConfigStatusEvent, ProcessSpawnConfigSnapshot,
    secret_reference_version,
};

const OPENCODE_PRESET_ID: &str = "opencode";
const ANTIGRAVITY_AGENT_ID: &str = "antigravity";
const DEEPSEEK_HARNESS_AGENT_ID: &str = "deepseek-harness";
const DEFAULT_OPENCODE_SMOKE_PROMPT: &str =
    "Reply with a one-line ACP smoke marker and do not edit files.";
const OPENCODE_ACP_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const OPENCODE_ACP_PROMPT_TIMEOUT: Duration = Duration::from_secs(60);
const OPENCODE_VERSION_PROBE_TIMEOUT: Duration = Duration::from_secs(10);
const OPENCODE_VERSION_PROBE_MAX_STDOUT_BYTES: usize = 64 * 1024;
const OPENCODE_ACP_MODEL_SAMPLE_LIMIT: usize = 5;
const OPENCODE_ACP_CATEGORY_SAMPLE_LIMIT: usize = 12;
const OPENCODE_ACP_PERMISSION_DETAIL_LIMIT: usize = 6;
const OPENCODE_ACP_PERMISSION_VALUE_LIMIT: usize = 120;
const CODEX_ACP_PROVIDER_COMMANDS: &[CodexAcpSlashCommand] = &[
    CodexAcpSlashCommand {
        name: "plan",
        description: "Turn plan mode on.",
    },
    CodexAcpSlashCommand {
        name: "mcp",
        description: "List configured Model Context Protocol (MCP) tools.",
    },
    CodexAcpSlashCommand {
        name: "skills",
        description: "List available skills.",
    },
    CodexAcpSlashCommand {
        name: "status",
        description: "Display session configuration and token usage.",
    },
    CodexAcpSlashCommand {
        name: "review",
        description: "Review uncommitted changes, or review with custom instructions.",
    },
    CodexAcpSlashCommand {
        name: "review-branch",
        description: "Review changes relative to a base branch.",
    },
    CodexAcpSlashCommand {
        name: "review-commit",
        description: "Review a specific commit.",
    },
    CodexAcpSlashCommand {
        name: "compact",
        description: "Summarize conversation to avoid hitting the context limit.",
    },
    CodexAcpSlashCommand {
        name: "goal",
        description: "Set a goal to keep pursuing.",
    },
    CodexAcpSlashCommand {
        name: "logout",
        description: "Sign out of Codex. This option is available when you are logged in via ChatGPT.",
    },
];
const OPENCODE_ACP_PROVIDER_COMMANDS: &[OpenCodeAcpSlashCommand] = &[
    OpenCodeAcpSlashCommand {
        name: "help",
        label: "/help",
        insertion_text: "/help ",
        description: "Show OpenCode slash command help.",
    },
    OpenCodeAcpSlashCommand {
        name: "model",
        label: "/model",
        insertion_text: "/model ",
        description: "Choose or switch the active OpenCode model.",
    },
    OpenCodeAcpSlashCommand {
        name: "status",
        label: "/status",
        insertion_text: "/status ",
        description: "Show OpenCode session status and configuration.",
    },
    OpenCodeAcpSlashCommand {
        name: "session",
        label: "/session",
        insertion_text: "/session ",
        description: "Inspect or manage the current OpenCode session.",
    },
    OpenCodeAcpSlashCommand {
        name: "sessions",
        label: "/sessions",
        insertion_text: "/sessions ",
        description: "List or switch OpenCode sessions.",
    },
    OpenCodeAcpSlashCommand {
        name: "share",
        label: "/share",
        insertion_text: "/share ",
        description: "Share the current OpenCode session when supported.",
    },
    OpenCodeAcpSlashCommand {
        name: "compact",
        label: "/compact",
        insertion_text: "/compact ",
        description: "Compact OpenCode conversation context.",
    },
    OpenCodeAcpSlashCommand {
        name: "init",
        label: "/init",
        insertion_text: "/init ",
        description: "Initialize OpenCode project context for this workspace.",
    },
    OpenCodeAcpSlashCommand {
        name: "mcp",
        label: "/mcp",
        insertion_text: "/mcp ",
        description: "Inspect OpenCode MCP server status and tools.",
    },
    OpenCodeAcpSlashCommand {
        name: "permissions",
        label: "/permissions",
        insertion_text: "/permissions ",
        description: "Inspect or update OpenCode permission settings.",
    },
    OpenCodeAcpSlashCommand {
        name: "review",
        label: "/review",
        insertion_text: "/review ",
        description: "Ask OpenCode to review the current changes.",
    },
    OpenCodeAcpSlashCommand {
        name: "undo",
        label: "/undo",
        insertion_text: "/undo ",
        description: "Undo the latest OpenCode action when supported.",
    },
    OpenCodeAcpSlashCommand {
        name: "redo",
        label: "/redo",
        insertion_text: "/redo ",
        description: "Redo the latest OpenCode action when supported.",
    },
];

/// DeepSeek Harness's command surface for the pre-session composer.
///
/// The bridge announces its live catalog through
/// `available_commands_update` once a session exists; until then there is no
/// runtime to ask, so the new-session composer would otherwise offer nothing.
/// This pinned list mirrors the bridge's adapter built-ins (`/status`,
/// `/model`) plus the harness command registry it mounts (`/compact`,
/// `/goal`, `/permission`, `/plan`, `/feedback`), the same way Codex and
/// OpenCode keep a static catalog before their first session.
const DEEPSEEK_HARNESS_ACP_PROVIDER_COMMANDS: &[DeepSeekHarnessAcpSlashCommand] = &[
    DeepSeekHarnessAcpSlashCommand {
        name: "status",
        description: "Show adapter, model, mode, and token status.",
    },
    DeepSeekHarnessAcpSlashCommand {
        name: "model",
        description: "Select the model for this conversation.",
    },
    DeepSeekHarnessAcpSlashCommand {
        name: "compact",
        description: "Compact older conversation history.",
    },
    DeepSeekHarnessAcpSlashCommand {
        name: "goal",
        description: "Set or view the goal for a long-running task.",
    },
    DeepSeekHarnessAcpSlashCommand {
        name: "permission",
        description: "Switch the permission preset (sandbox mode and approval policy).",
    },
    DeepSeekHarnessAcpSlashCommand {
        name: "plan",
        description: "Enter or leave plan mode.",
    },
    DeepSeekHarnessAcpSlashCommand {
        name: "feedback",
        description: "Record feedback about this session.",
    },
];

/// Antigravity's command surface for the pre-session and inactive-session composer.
///
/// `agy_acp_server` announces its live catalog through
/// `available_commands_update` once a session is attached; before a session
/// exists or while a persisted session is inactive, there is no live
/// attachment to ask, so the `/` command palette would otherwise be empty.
/// This pinned list mirrors `agy_acp_server`'s built-in commands (`/plan`,
/// `/logout`, `/usage`), matching the Codex, OpenCode, and DeepSeek Harness
/// fallback catalogs.
const ANTIGRAVITY_ACP_PROVIDER_COMMANDS: &[AntigravityAcpSlashCommand] = &[
    AntigravityAcpSlashCommand {
        name: "plan",
        description: "Plan carefully before executing a task (generates an implementation plan artifact and awaits user approval).",
    },
    AntigravityAcpSlashCommand {
        name: "logout",
        description: "Log out and clear stored credentials.",
    },
    AntigravityAcpSlashCommand {
        name: "usage",
        description: "Show model token usage and quota limits.",
    },
];

#[derive(Debug, Clone, Copy)]
struct CodexAcpSlashCommand {
    name: &'static str,
    description: &'static str,
}

#[derive(Debug, Clone, Copy)]
struct OpenCodeAcpSlashCommand {
    name: &'static str,
    label: &'static str,
    insertion_text: &'static str,
    description: &'static str,
}

#[derive(Debug, Clone, Copy)]
struct DeepSeekHarnessAcpSlashCommand {
    name: &'static str,
    description: &'static str,
}

#[derive(Debug, Clone, Copy)]
struct AntigravityAcpSlashCommand {
    name: &'static str,
    description: &'static str,
}

#[derive(Debug, Clone, Default)]
pub struct AcpSession {
    pub native_session_id: Option<String>,
    pub native_thread_id: Option<String>,
    pub native_resume_token: Option<String>,
    pub session_config_state: Option<vibex_core::ProviderSessionConfigState>,
    pub redacted_metadata: Vec<ProviderBindingMetadata>,
    /// Events replayed by ACP `session/load`. The provider bridge consumes
    /// these once while initializing a logical Vibex session; subsequent
    /// binding refreshes leave the field empty.
    pub history_events: Vec<AcpEvent>,
}

#[derive(Debug, Clone)]
pub struct AcpTurn {
    pub stop_reason: Option<String>,
    pub events: Vec<AcpEvent>,
    pub binding_update: Option<AcpSession>,
    pub completed: bool,
}

#[derive(Debug, Clone)]
pub enum AcpEvent {
    SessionTitle {
        title: String,
    },
    AssistantDelta {
        text_delta: String,
        chunk_index: u32,
        phase: Option<AgentMessagePhase>,
        /// The Agent's own id for the assistant message this delta belongs to.
        ///
        /// DeepSeek Harness publishes `<turn>:<step>` on every projected chunk
        /// and repeats it on the completed message. It is retained as the
        /// timeline correlation id so a fork can name the exact message it
        /// cuts at.
        message_id: Option<String>,
    },
    AssistantMessage {
        text: String,
        is_final: bool,
    },
    Reasoning {
        text: String,
        is_final: bool,
        /// See [`AcpEvent::AssistantDelta::message_id`]; the bridge attributes
        /// a thought chunk to the same message id as its text.
        message_id: Option<String>,
    },
    Plan {
        title: String,
        steps: Vec<PlanStepPayload>,
    },
    ToolCall {
        tool_call_id: String,
        tool_name: String,
        status: ToolCallStatus,
        summary: String,
        input_summary: Option<String>,
        output_summary: Option<String>,
    },
    Canonical(NormalizedAgentEvent),
    PermissionRequest {
        /// Vibex request id pre-allocated by the runtime so provider-side
        /// permission resolution can find the pending native request again.
        request_id: Option<RequestId>,
        provider_request_id: Option<String>,
        risk_category: PermissionRiskCategory,
        title: String,
        details: Vec<PermissionActionDetail>,
        options: Vec<PermissionResponseOption>,
    },
    ElicitationRequest(ElicitationRequest),
    /// A provider-normalized automatic retry inside the active ACP turn.
    Retry {
        kind: RetryKind,
        phase: RetryPhase,
        attempt: Option<u32>,
        max_attempts: Option<u32>,
        delay_ms: Option<u64>,
        reason: Option<String>,
        provider_correlation_id: Option<String>,
    },
    SystemNotice {
        level: SystemNoticeLevel,
        message: String,
    },
    Error {
        code: String,
        message: String,
        recoverable: bool,
        provider_correlation_id: Option<String>,
    },
    Unknown {
        event_kind: String,
    },
    UserMessage {
        text: String,
    },
    /// One normalized goal state change published by the Agent.
    Goal(vibex_core::GoalPayload),
}

/// Slash command advertised by a live ACP agent through
/// `available_commands_update`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcpRuntimeCommand {
    pub name: String,
    pub description: Option<String>,
}

/// Product-safe evidence harvested from one stateless `initialize` +
/// `session/new` probe: model ids plus the session-level modes and
/// reasoning-effort levels the agent advertised for that session.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AcpRuntimeSessionProbe {
    pub models: Vec<String>,
    /// The model id the Agent reported as active on `session/new`, when any.
    pub current_model: Option<String>,
    /// The names the Agent published for those ids, keyed by id.
    ///
    /// An id alone does not say which account a Model belongs to when one Agent
    /// advertises the same Model under two gateways, so the Agent's own name
    /// travels with it. Ids the Agent left unnamed are simply absent, and the id
    /// is then all a caller has to show.
    pub model_labels: BTreeMap<String, String>,
    pub modes: Vec<ProviderSessionConfigValue>,
    pub reasoning_efforts: Vec<AgentReasoningEffort>,
    pub options: Vec<ProviderSessionConfigOption>,
}

#[async_trait]
pub trait AcpClient: Send + Sync {
    async fn list_auth_methods(
        &self,
        _agent_id: &vibex_core::AgentId,
        _provider_profile_id: Option<&ProviderProfileId>,
    ) -> VibexResult<AgentAuthCatalog> {
        Err(VibexError::capability(
            "acp_auth_discovery_unsupported",
            "ACP authentication discovery is not supported by this adapter",
        ))
    }

    async fn authenticate_agent(
        &self,
        _request: AgentAuthenticateRequest,
    ) -> VibexResult<AgentAuthenticateResult> {
        Err(VibexError::capability(
            "acp_authenticate_unsupported",
            "ACP authentication is not supported by this adapter",
        ))
    }

    async fn cancel_agent_authentication(
        &self,
        _request: AgentAuthenticationCancelRequest,
    ) -> VibexResult<bool> {
        Err(VibexError::capability(
            "acp_authentication_cancel_unsupported",
            "cancelling ACP authentication is not supported by this adapter",
        ))
    }

    async fn complete_agent_authentication(
        &self,
        _request: AgentAuthenticationCompleteRequest,
    ) -> VibexResult<bool> {
        Err(VibexError::capability(
            "acp_authentication_complete_unsupported",
            "completing interactive ACP authentication is not supported by this adapter",
        ))
    }

    async fn logout_agent(&self, _request: AgentLogoutRequest) -> VibexResult<()> {
        Err(VibexError::capability(
            "acp_logout_unsupported",
            "ACP logout is not supported by this adapter",
        ))
    }

    async fn create_session(&self, request: AcpCreateSessionRequest) -> VibexResult<AcpSession>;

    async fn resume_session(&self, binding: ProviderBinding) -> VibexResult<AcpSession>;

    async fn send_turn(&self, request: AcpSendTurnRequest) -> VibexResult<AcpTurn>;

    async fn prepare_turn_execution(
        &self,
        _request: &AcpSendTurnRequest,
    ) -> VibexResult<Option<ProviderTurnExecutionIdentity>> {
        Ok(None)
    }

    /// Applies a session-scoped preferred/effective configuration patch. ACP
    /// runtimes own the attachment fence and wire operation selection; other
    /// adapters remain capability-aware by default.
    async fn update_session_runtime_config(
        &self,
        _request: SessionRuntimeConfigMutationRequest,
    ) -> VibexResult<SessionRuntimeConfigMutationResult> {
        Err(VibexError::capability(
            "acp_session_runtime_config_unsupported",
            "session runtime configuration mutation is not supported by this adapter",
        ))
    }

    async fn resolve_permission(&self, _request: AcpPermissionResolution) -> VibexResult<()> {
        Err(VibexError::capability(
            "acp_permission_resolution_unsupported",
            "ACP permission resolution is not supported by this adapter",
        ))
    }

    async fn resolve_elicitation(&self, _request: AcpElicitationResolution) -> VibexResult<()> {
        Err(VibexError::capability(
            "acp_elicitation_resolution_unsupported",
            "ACP elicitation resolution is not supported by this adapter",
        ))
    }

    async fn interrupt(&self, _binding: &ProviderBinding) -> VibexResult<()> {
        Err(VibexError::capability(
            "acp_interrupt_unsupported",
            "ACP interrupt is not supported by this adapter",
        ))
    }

    /// Injects a user message into the turn that is already running. Adapters
    /// without native steering keep the capability error default; callers fall
    /// back to interrupt + resend.
    async fn steer_turn(&self, _request: AcpSteerTurnRequest) -> VibexResult<AcpSteerOutcome> {
        Err(VibexError::capability(
            "acp_steering_unsupported",
            "ACP native steering is not supported by this adapter",
        ))
    }

    /// Whether the live activation for `binding` advertised native steering
    /// through the initialize response. A missing or stale attachment answers
    /// `false`.
    async fn native_steering_supported(&self, _binding: &ProviderBinding) -> bool {
        false
    }

    /// Control vocabulary the live activation advertises; empty when the
    /// Agent has no goal surface. Used to stamp persisted snapshots so the UI
    /// can gate its buttons without waiting for another goal event.
    async fn goal_actions(
        &self,
        _binding: &ProviderBinding,
        _session_id: &VibexSessionId,
    ) -> Vec<vibex_core::GoalAction> {
        Vec::new()
    }

    /// Sends one goal-control action to the live activation behind `binding`.
    ///
    /// The adapter must have advertised the action; implementations reject
    /// anything outside its vocabulary instead of guessing. `objective` is
    /// required by `set`/`edit` and ignored by the lifecycle verbs.
    async fn control_goal(
        &self,
        _binding: &ProviderBinding,
        _session_id: &VibexSessionId,
        _action: vibex_core::GoalAction,
        _objective: Option<&str>,
    ) -> VibexResult<Option<vibex_core::GoalSnapshot>> {
        Err(VibexError::capability(
            "acp_goal_control_unsupported",
            "this ACP adapter does not support goal control",
        ))
    }

    /// Registers the session-scoped sink for out-of-turn state events and for
    /// the turns an Agent starts on its own.
    ///
    /// Returns whether the live attachment accepted it; adapters without
    /// out-of-turn state answer `false`. Registering again replaces the sink
    /// of the current attachment.
    async fn register_session_events(
        &self,
        _binding: &ProviderBinding,
        _sender: tokio::sync::mpsc::UnboundedSender<ProviderSessionEvent>,
    ) -> VibexResult<bool> {
        Ok(false)
    }

    async fn close_session(&self, _binding: &ProviderBinding) -> VibexResult<()> {
        Ok(())
    }

    async fn list_runtime_models(
        &self,
        _provider_profile_id: &ProviderProfileId,
    ) -> VibexResult<Vec<String>> {
        Err(VibexError::capability(
            "acp_runtime_model_probe_unsupported",
            "ACP runtime model probing is not supported by this adapter",
        ))
    }

    /// Enumerates the Model catalogue an Agent owns for itself, under a
    /// provider selector supplied as environment overrides. Clients whose
    /// Models come from the endpoint keep the capability error default.
    async fn discover_runtime_model_catalog(
        &self,
        _provider_profile_id: &ProviderProfileId,
        _env_overrides: Vec<(String, String)>,
    ) -> VibexResult<AcpRuntimeSessionProbe> {
        Err(VibexError::capability(
            "agent_model_catalog_agent_owned_unsupported",
            "this Agent does not own its Model catalogue",
        ))
    }

    /// Stateless session-config probe. The default keeps model discovery
    /// working for clients that only implement `list_runtime_models`.
    async fn probe_runtime_session_config(
        &self,
        provider_profile_id: &ProviderProfileId,
    ) -> VibexResult<AcpRuntimeSessionProbe> {
        Ok(AcpRuntimeSessionProbe {
            models: self.list_runtime_models(provider_profile_id).await?,
            current_model: None,
            model_labels: BTreeMap::new(),
            modes: Vec::new(),
            reasoning_efforts: Vec::new(),
            options: Vec::new(),
        })
    }

    /// Stateless session-config probe for one concrete model. Clients without
    /// model-sensitive discovery support may reuse the Profile-level probe.
    async fn probe_runtime_session_config_for_model(
        &self,
        provider_profile_id: &ProviderProfileId,
        _model_id: &str,
    ) -> VibexResult<AcpRuntimeSessionProbe> {
        self.probe_runtime_session_config(provider_profile_id).await
    }

    /// Stateless Agent-level session option probe. Implementations may
    /// override this when the CLI can be launched from its Agent-owned
    /// command configuration without a Provider Profile.
    async fn probe_runtime_session_config_for_agent(
        &self,
        _agent_id: &vibex_core::AgentId,
    ) -> VibexResult<AcpRuntimeSessionProbe> {
        Err(VibexError::capability(
            "acp_agent_runtime_probe_unsupported",
            "this ACP adapter does not support Agent-level runtime option probing",
        ))
    }

    async fn list_runtime_model_capabilities(
        &self,
        _provider_profile_id: &ProviderProfileId,
    ) -> VibexResult<Vec<AgentModelCapabilities>> {
        Ok(Vec::new())
    }

    async fn list_session_commands(
        &self,
        _session_id: &VibexSessionId,
    ) -> VibexResult<Option<Vec<AcpRuntimeCommand>>> {
        Ok(None)
    }
}

#[derive(Debug, Default)]
pub struct DisabledAcpClient;

impl DisabledAcpClient {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl AcpClient for DisabledAcpClient {
    async fn create_session(&self, _request: AcpCreateSessionRequest) -> VibexResult<AcpSession> {
        Err(VibexError::capability(
            "acp_runtime_unavailable",
            "ACP runtime client is not configured; run the explicit provider smoke setup before starting ACP sessions",
        ))
    }

    async fn resume_session(&self, _binding: ProviderBinding) -> VibexResult<AcpSession> {
        Err(VibexError::capability(
            "acp_runtime_unavailable",
            "ACP runtime client is not configured; run the explicit provider smoke setup before resuming ACP sessions",
        ))
    }

    async fn send_turn(&self, _request: AcpSendTurnRequest) -> VibexResult<AcpTurn> {
        Err(VibexError::capability(
            "acp_runtime_unavailable",
            "ACP runtime client is not configured; run the explicit provider smoke setup before sending ACP turns",
        ))
    }

    async fn update_session_runtime_config(
        &self,
        _request: SessionRuntimeConfigMutationRequest,
    ) -> VibexResult<SessionRuntimeConfigMutationResult> {
        Err(VibexError::capability(
            "acp_runtime_unavailable",
            "ACP runtime client is not configured; session runtime configuration cannot be changed",
        ))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenCodeAcpRuntimeConfig {
    pub command: PathBuf,
    pub args: Vec<String>,
    pub cwd_template: Option<String>,
    pub model: Option<String>,
    pub mode: Option<String>,
    pub features: Vec<String>,
}

impl OpenCodeAcpRuntimeConfig {
    pub fn from_acp_config(config: &AcpProviderConfig) -> VibexResult<Self> {
        if config.command.trim().is_empty() {
            return Err(VibexError::validation(
                "acp_opencode_command_empty",
                "OpenCode ACP runtime command must not be empty",
            ));
        }
        if config.args.iter().all(|arg| arg != "acp") {
            return Err(VibexError::validation(
                "acp_opencode_args_missing_acp",
                "OpenCode ACP runtime must be configured with the opencode acp subcommand",
            )
            .with_diagnostic("args", display_args_summary(&config.args)));
        }
        if let Some(cwd_template) = config.cwd_template.as_deref()
            && cwd_template != "{workspaceRoot}"
        {
            return Err(VibexError::validation(
                "acp_opencode_cwd_template_unsupported",
                "OpenCode ACP runtime currently supports only the {workspaceRoot} cwd template",
            )
            .with_diagnostic("cwdTemplate", cwd_template));
        }

        Ok(Self {
            command: PathBuf::from(config.command.clone()),
            args: config.args.clone(),
            cwd_template: config.cwd_template.clone(),
            model: config.models.first().cloned(),
            mode: config.modes.first().cloned(),
            features: config.features.clone(),
        })
    }

    fn stdio_args(&self) -> Vec<String> {
        self.args.clone()
    }
}

#[derive(Clone)]
pub struct OpenCodeAcpClient {
    runtime_config: OpenCodeAcpRuntimeConfig,
    handshake_timeout: Duration,
    prompt_timeout: Duration,
    active_session: Arc<Mutex<Option<OpenCodeAcpStdioSession>>>,
}

impl OpenCodeAcpClient {
    pub fn new(runtime_config: OpenCodeAcpRuntimeConfig) -> Self {
        Self {
            runtime_config,
            handshake_timeout: OPENCODE_ACP_HANDSHAKE_TIMEOUT,
            prompt_timeout: OPENCODE_ACP_PROMPT_TIMEOUT,
            active_session: Arc::new(Mutex::new(None)),
        }
    }

    fn resolve_runtime_workspace(&self, workspace_root: &str) -> VibexResult<PathBuf> {
        let raw = PathBuf::from(workspace_root);
        if !raw.is_absolute() {
            return Err(VibexError::validation(
                "validation/acp_opencode_workspace_relative",
                "OpenCode ACP runtime workspace must be an absolute path",
            )
            .with_diagnostic("workspaceRoot", workspace_root));
        }
        reject_forbidden_agent_smoke_workspace(&raw).map_err(|err| {
            VibexError::validation(
                "validation/acp_opencode_workspace_forbidden",
                "OpenCode ACP runtime workspace must stay outside the Vibex development root",
            )
            .with_diagnostic("sourceCode", err.code)
            .with_diagnostic("workspaceRoot", workspace_root)
        })?;
        let canonical = raw.canonicalize().map_err(|err| {
            VibexError::validation(
                "validation/acp_opencode_workspace_missing",
                "OpenCode ACP runtime workspace must exist before process startup",
            )
            .with_diagnostic("workspaceRoot", workspace_root)
            .with_diagnostic("error", err.to_string())
        })?;
        reject_forbidden_agent_smoke_workspace(&canonical).map_err(|err| {
            VibexError::validation(
                "validation/acp_opencode_workspace_forbidden",
                "OpenCode ACP runtime workspace must stay outside the Vibex development root",
            )
            .with_diagnostic("sourceCode", err.code)
            .with_diagnostic("workspaceRoot", canonical.display().to_string())
        })?;
        Ok(canonical)
    }

    fn ensure_binary(&self) -> VibexResult<()> {
        if self.runtime_config.command.is_absolute() && !self.runtime_config.command.is_file() {
            return Err(VibexError::process(
                "process/acp_opencode_binary_missing",
                "OpenCode ACP runtime binary was not found",
            )
            .with_diagnostic("command", self.runtime_config.command.display().to_string()));
        }
        Ok(())
    }

    fn run_startup_probe(&self, workspace_path: &Path) -> VibexResult<OpenCodeAcpProcessAttempt> {
        self.ensure_binary()?;
        let mut session = self.start_stdio_session(workspace_path)?;
        let initialize = session.initialize(self.handshake_timeout)?;
        let new_session = session.new_session(
            workspace_path,
            self.runtime_config.model.as_deref(),
            self.handshake_timeout,
        )?;
        let stderr_summary = session.stderr_summary();
        let exit_code = session.shutdown();

        Ok(OpenCodeAcpProcessAttempt {
            command: self.runtime_config.command.display().to_string(),
            args: self.runtime_config.stdio_args(),
            cwd: workspace_path.to_path_buf(),
            exit_code,
            timed_out: false,
            stdout_summary: Some(format!(
                "stdio initialize/session_new completed; protocolVersion={}",
                initialize.protocol_version
            )),
            stderr_summary,
            raw_output_stored: false,
            session_config_snapshot: new_session.config_snapshot,
        })
    }

    fn start_stdio_session(&self, workspace_path: &Path) -> VibexResult<OpenCodeAcpStdioSession> {
        self.ensure_binary()?;
        OpenCodeAcpStdioSession::spawn(
            &self.runtime_config.command,
            self.runtime_config.stdio_args(),
            workspace_path,
        )
    }
}

fn acp_prompt_content(text: &str, attachments: &[ProviderTurnAttachment]) -> Vec<Value> {
    let mut content = Vec::new();
    if !text.trim().is_empty() {
        content.push(json!({
            "type": "text",
            "text": text
        }));
    }

    for attachment in attachments {
        if attachment.is_image()
            && let Some(path) = attachment.local_path.as_ref()
        {
            content.push(json!({
                "type": "localImage",
                "path": path.display().to_string()
            }));
        } else if let Some(uri) = attachment.uri.as_ref() {
            content.push(json!({
                "type": "image",
                "url": uri
            }));
        }
    }

    if content.is_empty() {
        content.push(json!({
            "type": "text",
            "text": text
        }));
    }
    content
}

impl std::fmt::Debug for OpenCodeAcpClient {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OpenCodeAcpClient")
            .field("runtime_config", &self.runtime_config)
            .field("handshake_timeout", &self.handshake_timeout)
            .field("prompt_timeout", &self.prompt_timeout)
            .finish_non_exhaustive()
    }
}

#[async_trait]
impl AcpClient for OpenCodeAcpClient {
    async fn create_session(&self, request: AcpCreateSessionRequest) -> VibexResult<AcpSession> {
        let workspace_path = self.resolve_runtime_workspace(&request.workspace_root)?;
        let mut session = self.start_stdio_session(&workspace_path)?;
        let initialize = session.initialize(self.handshake_timeout)?;
        let model = request
            .model
            .as_deref()
            .map(str::trim)
            .filter(|model| !model.is_empty())
            .or(self.runtime_config.model.as_deref());
        let new_session = session.new_session(&workspace_path, model, self.handshake_timeout)?;
        let stderr_summary = session.stderr_summary();

        let acp_session = AcpSession {
            native_session_id: Some(new_session.session_id.clone()),
            native_thread_id: None,
            native_resume_token: None,
            session_config_state: None,
            redacted_metadata: opencode_session_metadata(
                &self.runtime_config,
                &workspace_path,
                &initialize,
                &new_session.config_snapshot,
                stderr_summary.as_deref(),
            ),
            history_events: Vec::new(),
        };

        let mut active_session = self
            .active_session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *active_session = Some(session);
        Ok(acp_session)
    }

    async fn resume_session(&self, _binding: ProviderBinding) -> VibexResult<AcpSession> {
        Err(VibexError::capability(
            "capability/acp_opencode_resume_unsupported",
            "OpenCode ACP runtime resume is not supported until the session handshake is implemented",
        ))
    }

    async fn send_turn(&self, request: AcpSendTurnRequest) -> VibexResult<AcpTurn> {
        let _workspace_path = self.resolve_runtime_workspace(&request.workspace_root)?;
        let native_session_id = request
            .binding
            .native
            .native_session_id
            .clone()
            .ok_or_else(|| {
                VibexError::provider(
                    "provider/acp_opencode_session_missing",
                    "OpenCode ACP runtime cannot send a turn without a native session id",
                )
            })?;
        let mut active_session = self
            .active_session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let session = active_session.as_mut().ok_or_else(|| {
            VibexError::provider(
                "provider/acp_opencode_session_not_active",
                "OpenCode ACP runtime session process is not active",
            )
        })?;
        if session.native_session_id.as_deref() != Some(native_session_id.as_str()) {
            return Err(VibexError::provider(
                "provider/acp_opencode_session_mismatch",
                "OpenCode ACP runtime active session does not match the provider binding",
            ));
        }

        let prompt_result = session.prompt(
            &native_session_id,
            &request.text,
            &request.attachments,
            self.prompt_timeout,
        )?;
        let mut events = Vec::new();
        let permission_requested = !prompt_result.permission_requests.is_empty();
        events.extend(
            prompt_result
                .permission_requests
                .into_iter()
                .map(|request| AcpEvent::PermissionRequest {
                    request_id: None,
                    provider_request_id: request.provider_request_id,
                    risk_category: request.risk_category,
                    title: request.title,
                    details: request.details,
                    options: Vec::new(),
                }),
        );
        if !prompt_result.reasoning_text.trim().is_empty() {
            events.push(AcpEvent::Reasoning {
                text: prompt_result.reasoning_text,
                is_final: true,
                message_id: None,
            });
        }
        if !prompt_result.assistant_text.trim().is_empty() {
            events.push(AcpEvent::AssistantMessage {
                text: prompt_result.assistant_text,
                is_final: true,
            });
        }
        if permission_requested {
            events.push(AcpEvent::SystemNotice {
                level: SystemNoticeLevel::Warning,
                message: "OpenCode ACP requested permission; Vibex recorded the request, but provider-side approval callbacks are not supported yet, so the underlying ACP request was conservatively cancelled".to_string(),
            });
        }
        if events.is_empty() {
            events.push(AcpEvent::SystemNotice {
                level: SystemNoticeLevel::Info,
                message: "OpenCode ACP turn completed without assistant text".to_string(),
            });
        }
        if let Some(stop_reason) = prompt_result.stop_reason.as_ref() {
            events.push(AcpEvent::SystemNotice {
                level: SystemNoticeLevel::Info,
                message: format!("OpenCode ACP stop reason: {stop_reason}"),
            });
        }

        Ok(AcpTurn {
            stop_reason: prompt_result.stop_reason,
            events,
            binding_update: None,
            completed: !permission_requested,
        })
    }
}

struct OpenCodeAcpStdioSession {
    child: Child,
    stdin: ChildStdin,
    stdout_rx: Receiver<String>,
    stderr_lines: Arc<Mutex<Vec<String>>>,
    next_id: u64,
    native_session_id: Option<String>,
}

#[derive(Debug, Clone)]
struct OpenCodeAcpInitializeSummary {
    protocol_version: i64,
    agent_name: Option<String>,
    agent_version: Option<String>,
}

#[derive(Debug, Clone)]
struct OpenCodeAcpNewSessionResult {
    session_id: String,
    config_snapshot: OpenCodeAcpSessionConfigSnapshot,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeAcpSessionConfigSnapshot {
    pub status: OpenCodeAcpSessionConfigSnapshotStatus,
    pub response_keys: Vec<String>,
    pub config_option_categories: Vec<String>,
    pub model_option_count: usize,
    pub current_model_id: Option<String>,
    pub current_model_name: Option<String>,
    pub model_options_sample: Vec<OpenCodeAcpModelOptionSummary>,
    pub raw_payload_stored: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenCodeAcpSessionConfigSnapshotStatus {
    Available,
    NoModelOptions,
    Unavailable,
}

impl OpenCodeAcpSessionConfigSnapshotStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::NoModelOptions => "no_model_options",
            Self::Unavailable => "unavailable",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeAcpModelOptionSummary {
    pub model_id: String,
    pub name: Option<String>,
}

#[derive(Debug, Clone, Default)]
struct OpenCodeAcpPromptResult {
    assistant_text: String,
    reasoning_text: String,
    stop_reason: Option<String>,
    permission_requests: Vec<OpenCodeAcpPermissionRequestSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct OpenCodeAcpPermissionRequestSummary {
    provider_request_id: Option<String>,
    risk_category: PermissionRiskCategory,
    title: String,
    details: Vec<PermissionActionDetail>,
}

impl OpenCodeAcpStdioSession {
    fn spawn(command: &Path, args: Vec<String>, workspace_path: &Path) -> VibexResult<Self> {
        let mut command_builder = Command::new(command);
        command_builder
            .args(&args)
            .current_dir(workspace_path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        process_environment::sanitize_inherited_appimage_environment(&mut command_builder);
        let mut child =
            process_environment::spawn_acp_std_command(command_builder).map_err(|err| {
                VibexError::process(
                    "process/acp_opencode_spawn_failed",
                    "OpenCode ACP runtime process could not be started",
                )
                .with_diagnostic("command", command.display().to_string())
                .with_diagnostic("args", display_args_summary(&args))
                .with_diagnostic("cwd", workspace_path.display().to_string())
                .with_diagnostic("error", err.to_string())
            })?;

        let stdin = child.stdin.take().ok_or_else(|| {
            VibexError::process(
                "process/acp_opencode_stdio_unavailable",
                "OpenCode ACP runtime stdin was not available",
            )
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            VibexError::process(
                "process/acp_opencode_stdio_unavailable",
                "OpenCode ACP runtime stdout was not available",
            )
        })?;
        let stderr = child.stderr.take().ok_or_else(|| {
            VibexError::process(
                "process/acp_opencode_stdio_unavailable",
                "OpenCode ACP runtime stderr was not available",
            )
        })?;

        let (stdout_tx, stdout_rx) = mpsc::channel();
        thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines().map_while(Result::ok) {
                if stdout_tx.send(line).is_err() {
                    break;
                }
            }
        });

        let stderr_lines = Arc::new(Mutex::new(Vec::new()));
        let stderr_lines_for_thread = Arc::clone(&stderr_lines);
        thread::spawn(move || {
            let reader = BufReader::new(stderr);
            for line in reader.lines().map_while(Result::ok) {
                push_opencode_stderr_line(&stderr_lines_for_thread, line);
            }
        });

        Ok(Self {
            child,
            stdin,
            stdout_rx,
            stderr_lines,
            next_id: 1,
            native_session_id: None,
        })
    }

    fn initialize(&mut self, timeout: Duration) -> VibexResult<OpenCodeAcpInitializeSummary> {
        let result = self.send_request(
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientCapabilities": {
                    "fs": {
                        "readTextFile": false,
                        "writeTextFile": false
                    },
                    "terminal": false
                },
                "clientInfo": {
                    "name": "vibex",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }),
            timeout,
            None,
        )?;
        let protocol_version = result
            .get("protocolVersion")
            .and_then(Value::as_i64)
            .ok_or_else(|| {
                VibexError::provider(
                    "provider/acp_opencode_handshake_unsupported",
                    "OpenCode ACP initialize response did not include a protocol version",
                )
                .with_diagnostic("responseKeys", value_keys_summary(&result))
            })?;
        Ok(OpenCodeAcpInitializeSummary {
            protocol_version,
            agent_name: result
                .get("agentInfo")
                .and_then(|info| info.get("name"))
                .and_then(Value::as_str)
                .map(ToString::to_string),
            agent_version: result
                .get("agentInfo")
                .and_then(|info| info.get("version"))
                .and_then(Value::as_str)
                .map(ToString::to_string),
        })
    }

    fn new_session(
        &mut self,
        workspace_path: &Path,
        model: Option<&str>,
        timeout: Duration,
    ) -> VibexResult<OpenCodeAcpNewSessionResult> {
        let mut params = json!({
            "cwd": workspace_path.display().to_string(),
            "mcpServers": []
        });
        if let Some(model) = model.map(str::trim).filter(|model| !model.is_empty())
            && let Some(object) = params.as_object_mut()
        {
            object.insert("model".to_string(), Value::String(model.to_string()));
        }
        let result = self.send_request("session/new", params, timeout, None)?;
        let session_id = result
            .get("sessionId")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| {
                VibexError::provider(
                    "provider/acp_opencode_protocol_mismatch",
                    "OpenCode ACP session/new response did not include a session id",
                )
                .with_diagnostic("responseKeys", value_keys_summary(&result))
            })?
            .to_string();
        self.native_session_id = Some(session_id.clone());
        Ok(OpenCodeAcpNewSessionResult {
            session_id,
            config_snapshot: extract_session_config_snapshot(&result),
        })
    }

    fn prompt(
        &mut self,
        session_id: &str,
        text: &str,
        attachments: &[ProviderTurnAttachment],
        timeout: Duration,
    ) -> VibexResult<OpenCodeAcpPromptResult> {
        let mut prompt_result = OpenCodeAcpPromptResult::default();
        let result = self.send_request(
            "session/prompt",
            json!({
                "sessionId": session_id,
                "prompt": acp_prompt_content(text, attachments)
            }),
            timeout,
            Some(&mut prompt_result),
        )?;
        prompt_result.stop_reason = result
            .get("stopReason")
            .and_then(Value::as_str)
            .map(ToString::to_string);
        Ok(prompt_result)
    }

    fn send_request(
        &mut self,
        method: &str,
        params: Value,
        timeout: Duration,
        mut prompt_result: Option<&mut OpenCodeAcpPromptResult>,
    ) -> VibexResult<Value> {
        let id = self.next_id;
        self.next_id += 1;
        self.write_json(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        }))?;

        let deadline = Instant::now() + timeout;
        loop {
            if Instant::now() >= deadline {
                return Err(VibexError::process(
                    "process/acp_opencode_start_timeout",
                    "OpenCode ACP runtime request timed out before a JSON-RPC response",
                )
                .with_diagnostic("method", method)
                .with_diagnostic("timeoutMs", timeout.as_millis().to_string())
                .with_diagnostic("stderrSummary", self.stderr_summary().unwrap_or_default()));
            }
            if let Some(status) = self.child.try_wait().map_err(|err| {
                VibexError::process(
                    "process/acp_opencode_wait_failed",
                    "OpenCode ACP runtime process status could not be checked",
                )
                .with_diagnostic("error", err.to_string())
            })? {
                return Err(VibexError::process(
                    "process/acp_opencode_exited_before_handshake",
                    "OpenCode ACP runtime exited before returning the expected JSON-RPC response",
                )
                .with_diagnostic("method", method)
                .with_diagnostic(
                    "exitCode",
                    status
                        .code()
                        .map(|code| code.to_string())
                        .unwrap_or_else(|| "signal".to_string()),
                )
                .with_diagnostic("stderrSummary", self.stderr_summary().unwrap_or_default()));
            }

            match self.stdout_rx.recv_timeout(Duration::from_millis(100)) {
                Ok(line) => {
                    let message = parse_json_rpc_line(&line)?;
                    if let Some(incoming_method) = message.get("method").and_then(Value::as_str) {
                        if message.get("id").is_some() {
                            self.respond_to_incoming_request(
                                &message,
                                incoming_method,
                                prompt_result.as_deref_mut(),
                            )?;
                        } else if incoming_method == "session/update"
                            && let Some(result) = prompt_result.as_deref_mut()
                        {
                            collect_session_update(result, message.get("params"));
                        }
                        continue;
                    }
                    if message.get("id").and_then(Value::as_u64) != Some(id) {
                        continue;
                    }
                    if let Some(error) = message.get("error") {
                        return Err(VibexError::provider(
                            "provider/acp_opencode_protocol_error",
                            "OpenCode ACP returned a JSON-RPC error",
                        )
                        .with_diagnostic("method", method)
                        .with_diagnostic(
                            "rpcCode",
                            error
                                .get("code")
                                .map(|code| code.to_string())
                                .unwrap_or_else(|| "unknown".to_string()),
                        )
                        .with_diagnostic(
                            "rpcMessage",
                            error
                                .get("message")
                                .and_then(Value::as_str)
                                .map(bounded_text)
                                .unwrap_or_else(|| "unknown".to_string()),
                        ));
                    }
                    return Ok(message.get("result").cloned().unwrap_or(Value::Null));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(VibexError::process(
                        "process/acp_opencode_stdout_closed",
                        "OpenCode ACP runtime stdout closed before a JSON-RPC response",
                    )
                    .with_diagnostic("method", method)
                    .with_diagnostic("stderrSummary", self.stderr_summary().unwrap_or_default()));
                }
            }
        }
    }

    fn respond_to_incoming_request(
        &mut self,
        message: &Value,
        method: &str,
        prompt_result: Option<&mut OpenCodeAcpPromptResult>,
    ) -> VibexResult<()> {
        let id = message.get("id").cloned().unwrap_or(Value::Null);
        if method == "session/request_permission" {
            if let Some(prompt_result) = prompt_result {
                prompt_result
                    .permission_requests
                    .push(summarize_opencode_permission_request(message));
            }
            self.write_json(&json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "outcome": {
                        "outcome": "cancelled"
                    }
                }
            }))
        } else {
            self.write_json(&json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {
                    "code": -32601,
                    "message": format!("Method not found: {method}")
                }
            }))
        }
    }

    fn write_json(&mut self, value: &Value) -> VibexResult<()> {
        let serialized = serde_json::to_string(value).map_err(|err| {
            VibexError::provider(
                "provider/acp_opencode_request_encode_failed",
                "OpenCode ACP JSON-RPC request could not be encoded",
            )
            .with_diagnostic("error", err.to_string())
        })?;
        writeln!(self.stdin, "{serialized}").map_err(|err| {
            VibexError::process(
                "process/acp_opencode_stdin_write_failed",
                "OpenCode ACP runtime stdin write failed",
            )
            .with_diagnostic("error", err.to_string())
        })?;
        self.stdin.flush().map_err(|err| {
            VibexError::process(
                "process/acp_opencode_stdin_write_failed",
                "OpenCode ACP runtime stdin flush failed",
            )
            .with_diagnostic("error", err.to_string())
        })
    }

    fn stderr_summary(&self) -> Option<String> {
        summarize_opencode_stderr_lines(&self.stderr_lines)
    }

    fn shutdown(mut self) -> Option<i32> {
        let _ = self.stdin.flush();
        let _ = self.child.kill();
        self.child.wait().ok().and_then(|status| status.code())
    }
}

impl Drop for OpenCodeAcpStdioSession {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn push_opencode_stderr_line(stderr_lines: &Mutex<Vec<String>>, line: String) {
    let mut lines = stderr_lines
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if lines.len() < 20 {
        lines.push(line);
    }
}

fn summarize_opencode_stderr_lines(stderr_lines: &Mutex<Vec<String>>) -> Option<String> {
    let lines = stderr_lines
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if lines.is_empty() {
        return None;
    }
    let joined = lines.join("\n");
    Some(bounded_text(&joined))
}

fn parse_json_rpc_line(line: &str) -> VibexResult<Value> {
    let value = serde_json::from_str::<Value>(line).map_err(|err| {
        VibexError::provider(
            "provider/acp_opencode_protocol_mismatch",
            "OpenCode ACP runtime emitted non-JSON-RPC stdout",
        )
        .with_diagnostic("error", err.to_string())
        .with_diagnostic("lineSummary", bounded_text(line))
    })?;
    if !value.is_object() {
        return Err(VibexError::provider(
            "provider/acp_opencode_protocol_mismatch",
            "OpenCode ACP runtime emitted a non-object JSON-RPC message",
        ));
    }
    Ok(value)
}

fn collect_session_update(result: &mut OpenCodeAcpPromptResult, params: Option<&Value>) {
    let Some(update) = params.and_then(|params| params.get("update")) else {
        return;
    };
    let Some(kind) = update.get("sessionUpdate").and_then(Value::as_str) else {
        return;
    };
    let text = update
        .get("content")
        .and_then(|content| {
            if content.get("type").and_then(Value::as_str) == Some("text") {
                content.get("text").and_then(Value::as_str)
            } else {
                None
            }
        })
        .unwrap_or_default();

    match kind {
        "agent_message_chunk" => result.assistant_text.push_str(text),
        "agent_thought_chunk" => result.reasoning_text.push_str(text),
        _ => {}
    }
}

fn summarize_opencode_permission_request(message: &Value) -> OpenCodeAcpPermissionRequestSummary {
    let params = message.get("params");
    let tool_call = params.and_then(|params| params.get("toolCall"));
    let provider_request_id = message
        .get("id")
        .and_then(json_rpc_id_to_string)
        .filter(|value| !value.is_empty());
    let title = permission_request_title(params, tool_call);
    let risk_source = permission_risk_source(params, tool_call, &title);
    let mut details = Vec::new();

    if let Some(request_id) = provider_request_id.as_deref() {
        push_permission_detail(&mut details, "requestId", request_id);
    }
    if let Some(tool_call_id) = permission_string_field(tool_call, &["toolCallId", "id"]) {
        push_permission_detail(&mut details, "toolCallId", &tool_call_id);
    }
    if let Some(tool_kind) = permission_string_field(
        tool_call,
        &["kind", "name", "toolName", "tool", "type", "title"],
    ) {
        push_permission_detail(&mut details, "tool", &tool_kind);
    }
    if let Some(options) = params
        .and_then(|params| params.get("options"))
        .and_then(Value::as_array)
    {
        push_permission_detail(&mut details, "optionCount", &options.len().to_string());
        let option_kinds = options
            .iter()
            .filter_map(|option| permission_string_field(Some(option), &["kind", "name", "type"]))
            .take(OPENCODE_ACP_PERMISSION_DETAIL_LIMIT)
            .collect::<Vec<_>>();
        if !option_kinds.is_empty() {
            push_permission_detail(&mut details, "optionKinds", &option_kinds.join(","));
        }
    }
    if details.is_empty() {
        push_permission_detail(&mut details, "source", "OpenCode ACP");
    }

    OpenCodeAcpPermissionRequestSummary {
        provider_request_id,
        risk_category: infer_permission_risk_category(&risk_source),
        title,
        details,
    }
}

fn permission_request_title(params: Option<&Value>, tool_call: Option<&Value>) -> String {
    let raw_title = permission_string_field(tool_call, &["title", "name", "kind", "toolName"])
        .or_else(|| permission_string_field(params, &["title", "name", "kind"]));
    let Some(raw_title) = raw_title else {
        return "OpenCode ACP permission request".to_string();
    };
    let title = bounded_permission_value(&raw_title);
    if title.is_empty() {
        "OpenCode ACP permission request".to_string()
    } else {
        title
    }
}

fn permission_risk_source(
    params: Option<&Value>,
    tool_call: Option<&Value>,
    title: &str,
) -> String {
    let mut candidates = vec![title.to_string()];
    for key in [
        "kind",
        "name",
        "toolName",
        "tool",
        "type",
        "title",
        "description",
    ] {
        if let Some(value) = permission_string_field(tool_call, &[key]) {
            candidates.push(value);
        }
        if let Some(value) = permission_string_field(params, &[key]) {
            candidates.push(value);
        }
    }
    candidates.join(" ")
}

fn permission_string_field(value: Option<&Value>, keys: &[&str]) -> Option<String> {
    let object = value?.as_object()?;
    keys.iter().find_map(|key| {
        object
            .get(*key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToString::to_string)
    })
}

fn json_rpc_id_to_string(value: &Value) -> Option<String> {
    let raw = if let Some(value) = value.as_str() {
        value.to_string()
    } else if let Some(value) = value.as_i64() {
        value.to_string()
    } else {
        value.as_u64()?.to_string()
    };
    Some(bounded_permission_value(&raw))
}

fn push_permission_detail(details: &mut Vec<PermissionActionDetail>, label: &str, value: &str) {
    if details.len() >= OPENCODE_ACP_PERMISSION_DETAIL_LIMIT {
        return;
    }
    let value = bounded_permission_value(value);
    if value.is_empty() {
        return;
    }
    details.push(PermissionActionDetail {
        label: label.to_string(),
        value,
    });
}

fn bounded_permission_value(value: &str) -> String {
    let value = bounded_text(value);
    if value.len() > OPENCODE_ACP_PERMISSION_VALUE_LIMIT {
        let prefix: String = value
            .chars()
            .take(OPENCODE_ACP_PERMISSION_VALUE_LIMIT)
            .collect();
        format!("{prefix}...(truncated)")
    } else {
        value
    }
}

pub(crate) fn infer_permission_risk_category(value: &str) -> PermissionRiskCategory {
    let lower = value.to_ascii_lowercase();
    if lower.contains("git reset")
        || lower.contains("git clean")
        || lower.contains("git rebase")
        || lower.contains("git checkout")
    {
        PermissionRiskCategory::GitDestructive
    } else if lower.contains("delete")
        || lower.contains("remove")
        || lower.contains("move")
        || lower.contains("unlink")
        || lower.contains(" rmdir")
        || lower.contains(" rm ")
        || lower.starts_with("rm ")
    {
        PermissionRiskCategory::FileDeleteOrMove
    } else if lower.contains("write")
        || lower.contains("edit")
        || lower.contains("create")
        || lower.contains("patch")
        || lower.contains("save")
    {
        PermissionRiskCategory::FileWrite
    } else if lower.contains("network")
        || lower.contains("web")
        || lower.contains("http")
        || lower.contains("curl")
        || lower.contains("wget")
        || lower.contains("fetch")
    {
        PermissionRiskCategory::Network
    } else if lower.contains("read")
        && (lower.contains(".env")
            || lower.contains("secret")
            || lower.contains("credential")
            || lower.contains("private key")
            || lower.contains("private_key"))
    {
        PermissionRiskCategory::FileReadSensitive
    } else if lower.contains("command")
        || lower.contains("terminal")
        || lower.contains("shell")
        || lower.contains("bash")
        || lower.contains("exec")
        || lower.contains("run")
    {
        PermissionRiskCategory::Command
    } else {
        PermissionRiskCategory::CustomTool
    }
}

fn value_keys_summary(value: &Value) -> String {
    value
        .as_object()
        .map(|object| object.keys().cloned().collect::<Vec<_>>().join(","))
        .unwrap_or_else(|| "non-object".to_string())
}

fn extract_session_config_snapshot(result: &Value) -> OpenCodeAcpSessionConfigSnapshot {
    let response_keys = value_key_list(result);
    let config_options = result.get("configOptions").and_then(Value::as_array);
    let config_option_categories = config_options
        .map(|entries| {
            let mut categories = Vec::new();
            for entry in entries {
                let Some(category) = entry.get("category").and_then(Value::as_str) else {
                    continue;
                };
                let category = bounded_text(category);
                if category.is_empty() || categories.iter().any(|value| value == &category) {
                    continue;
                }
                categories.push(category);
                if categories.len() >= OPENCODE_ACP_CATEGORY_SAMPLE_LIMIT {
                    break;
                }
            }
            categories
        })
        .unwrap_or_default();
    let model_config_option = config_options.and_then(|entries| {
        entries
            .iter()
            .find(|entry| entry.get("category").and_then(Value::as_str) == Some("model"))
    });
    let nested_models = result.get("models").filter(|value| value.is_object());
    let raw_model_options = result
        .get("availableModels")
        .and_then(Value::as_array)
        .or_else(|| {
            nested_models
                .and_then(|models| models.get("availableModels"))
                .and_then(Value::as_array)
        })
        .or_else(|| {
            model_config_option
                .and_then(|entry| entry.get("options"))
                .and_then(Value::as_array)
        });
    let current_model_id = result
        .get("currentModelId")
        .and_then(Value::as_str)
        .or_else(|| {
            nested_models
                .and_then(|models| models.get("currentModelId"))
                .and_then(Value::as_str)
        })
        .or_else(|| {
            model_config_option
                .and_then(|entry| entry.get("currentValue"))
                .and_then(Value::as_str)
        })
        .map(bounded_text)
        .filter(|value| !value.is_empty());
    let model_option_count = raw_model_options.map_or(0, |models| models.len());
    let model_options_sample = raw_model_options
        .map(|models| {
            models
                .iter()
                .filter_map(model_option_summary)
                .take(OPENCODE_ACP_MODEL_SAMPLE_LIMIT)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let current_model_name = current_model_id.as_deref().and_then(|current| {
        raw_model_options.and_then(|models| {
            models.iter().find_map(|model| {
                let summary = model_option_summary(model)?;
                if summary.model_id == current {
                    summary.name
                } else {
                    None
                }
            })
        })
    });
    let status = if model_option_count > 0 || current_model_id.is_some() {
        OpenCodeAcpSessionConfigSnapshotStatus::Available
    } else if config_options.is_some() {
        OpenCodeAcpSessionConfigSnapshotStatus::NoModelOptions
    } else {
        OpenCodeAcpSessionConfigSnapshotStatus::Unavailable
    };

    OpenCodeAcpSessionConfigSnapshot {
        status,
        response_keys,
        config_option_categories,
        model_option_count,
        current_model_id,
        current_model_name,
        model_options_sample,
        raw_payload_stored: false,
    }
}

fn value_key_list(value: &Value) -> Vec<String> {
    value
        .as_object()
        .map(|object| {
            let mut keys = object.keys().cloned().collect::<Vec<_>>();
            keys.sort();
            keys
        })
        .unwrap_or_default()
}

fn model_option_summary(value: &Value) -> Option<OpenCodeAcpModelOptionSummary> {
    if let Some(model_id) = value.as_str() {
        let model_id = bounded_text(model_id);
        if model_id.is_empty() {
            return None;
        }
        return Some(OpenCodeAcpModelOptionSummary {
            model_id,
            name: None,
        });
    }

    let model_id = value
        .get("modelId")
        .and_then(Value::as_str)
        .or_else(|| value.get("value").and_then(Value::as_str))
        .or_else(|| value.get("id").and_then(Value::as_str))
        .map(bounded_text)
        .filter(|value| !value.is_empty())?;
    let name = value
        .get("name")
        .and_then(Value::as_str)
        .map(bounded_text)
        .filter(|value| !value.is_empty());

    Some(OpenCodeAcpModelOptionSummary { model_id, name })
}

fn opencode_session_metadata(
    runtime_config: &OpenCodeAcpRuntimeConfig,
    workspace_path: &Path,
    initialize: &OpenCodeAcpInitializeSummary,
    config_snapshot: &OpenCodeAcpSessionConfigSnapshot,
    stderr_summary: Option<&str>,
) -> Vec<ProviderBindingMetadata> {
    let mut metadata = vec![
        ProviderBindingMetadata {
            key: "transport".to_string(),
            value: "stdio_ndjson".to_string(),
        },
        ProviderBindingMetadata {
            key: "command".to_string(),
            value: runtime_config.command.display().to_string(),
        },
        ProviderBindingMetadata {
            key: "args".to_string(),
            value: display_args_summary(&runtime_config.stdio_args()),
        },
        ProviderBindingMetadata {
            key: "workspacePath".to_string(),
            value: workspace_path.display().to_string(),
        },
        ProviderBindingMetadata {
            key: "protocolVersion".to_string(),
            value: initialize.protocol_version.to_string(),
        },
        ProviderBindingMetadata {
            key: "sessionConfigSnapshotStatus".to_string(),
            value: config_snapshot.status.as_str().to_string(),
        },
        ProviderBindingMetadata {
            key: "sessionConfigResponseKeys".to_string(),
            value: config_snapshot.response_keys.join(","),
        },
        ProviderBindingMetadata {
            key: "sessionConfigCategories".to_string(),
            value: config_snapshot.config_option_categories.join(","),
        },
        ProviderBindingMetadata {
            key: "sessionConfigModelOptionCount".to_string(),
            value: config_snapshot.model_option_count.to_string(),
        },
    ];
    if let Some(current_model_id) = config_snapshot.current_model_id.as_deref() {
        metadata.push(ProviderBindingMetadata {
            key: "sessionConfigCurrentModelId".to_string(),
            value: current_model_id.to_string(),
        });
    }
    if let Some(current_model_name) = config_snapshot.current_model_name.as_deref() {
        metadata.push(ProviderBindingMetadata {
            key: "sessionConfigCurrentModelName".to_string(),
            value: current_model_name.to_string(),
        });
    }
    if let Some(agent_name) = initialize.agent_name.as_deref() {
        metadata.push(ProviderBindingMetadata {
            key: "agentName".to_string(),
            value: bounded_text(agent_name),
        });
    }
    if let Some(agent_version) = initialize.agent_version.as_deref() {
        metadata.push(ProviderBindingMetadata {
            key: "agentVersion".to_string(),
            value: bounded_text(agent_version),
        });
    }
    if let Some(model) = runtime_config.model.as_deref() {
        metadata.push(ProviderBindingMetadata {
            key: "configuredModel".to_string(),
            value: model.to_string(),
        });
    }
    if let Some(mode) = runtime_config.mode.as_deref() {
        metadata.push(ProviderBindingMetadata {
            key: "configuredMode".to_string(),
            value: mode.to_string(),
        });
    }
    if let Some(stderr_summary) = stderr_summary {
        metadata.push(ProviderBindingMetadata {
            key: "stderrSummary".to_string(),
            value: bounded_text(stderr_summary),
        });
    }
    metadata
}

#[derive(Debug, Clone)]
pub struct AcpCreateSessionRequest {
    pub session_id: vibex_core::VibexSessionId,
    pub provider_profile_id: vibex_core::ProviderProfileId,
    pub model: Option<String>,
    pub workspace_root: String,
    pub runtime_resources: ProviderRuntimeResources,
}

#[derive(Clone)]
pub struct AcpSendTurnRequest {
    pub session_id: vibex_core::VibexSessionId,
    pub message_submission_id: Option<MessageSubmissionId>,
    pub required_runtime: Option<SessionRuntimeSelection>,
    pub text: String,
    pub attachments: Vec<ProviderTurnAttachment>,
    pub workspace_root: String,
    pub binding: ProviderBinding,
    pub runtime_resources: ProviderRuntimeResources,
    pub execution_identity: Option<ProviderTurnExecutionIdentity>,
    /// Streams translated ACP events while the turn is still running. When
    /// absent, adapters buffer events into the returned [`AcpTurn`].
    pub event_sender: Option<tokio::sync::mpsc::UnboundedSender<AcpEvent>>,
    pub usage_execution_context: Option<AgentUsageExecutionContext>,
    pub usage_counter_origin: AgentUsageCounterOrigin,
    pub usage_event_sender: Option<tokio::sync::mpsc::UnboundedSender<AgentUsageTelemetryEvent>>,
}

/// Injects a user message into the ACP turn that is already running.
///
/// The target session must still have a live prompt in flight; adapters that
/// did not negotiate `_meta.steering.supported` reject the request instead of
/// guessing, and callers fall back to interrupt + resend.
#[derive(Clone)]
pub struct AcpSteerTurnRequest {
    pub session_id: vibex_core::VibexSessionId,
    pub text: String,
    pub attachments: Vec<ProviderTurnAttachment>,
    pub binding: ProviderBinding,
}

impl fmt::Debug for AcpSteerTurnRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AcpSteerTurnRequest")
            .field("session_id", &self.session_id)
            .field("has_text", &!self.text.is_empty())
            .field("attachment_count", &self.attachments.len())
            .field("has_binding", &true)
            .finish()
    }
}

/// Outcome reported by a native steering attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcpSteerOutcome {
    /// The Agent accepted the message: it joined the running turn, was queued
    /// behind it, or started the next turn itself. The caller must not submit
    /// the text again.
    Injected,
    /// The turn ended before injection; the caller must submit normally.
    PromptRequired,
}

impl fmt::Debug for AcpSendTurnRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AcpSendTurnRequest")
            .field("session_id", &self.session_id)
            .field(
                "has_message_submission_id",
                &self.message_submission_id.is_some(),
            )
            .field("has_required_runtime", &self.required_runtime.is_some())
            .field("has_text", &!self.text.is_empty())
            .field("attachment_count", &self.attachments.len())
            .field("has_workspace_root", &!self.workspace_root.is_empty())
            .field("has_binding", &true)
            .field(
                "mcp_server_count",
                &self.runtime_resources.mcp_servers.len(),
            )
            .field("skill_count", &self.runtime_resources.skills.len())
            .field("has_execution_identity", &self.execution_identity.is_some())
            .field("has_event_sender", &self.event_sender.is_some())
            .field(
                "has_usage_execution_context",
                &self.usage_execution_context.is_some(),
            )
            .field("usage_counter_origin", &self.usage_counter_origin)
            .field("has_usage_event_sender", &self.usage_event_sender.is_some())
            .finish()
    }
}

#[derive(Debug, Clone)]
pub struct AcpPermissionResolution {
    pub binding: ProviderBinding,
    pub resolution: vibex_core::PermissionResolution,
}

#[derive(Debug, Clone)]
pub struct AcpElicitationResolution {
    pub binding: ProviderBinding,
    pub execution_identity: ProviderTurnExecutionIdentity,
    pub resolution: vibex_core::ElicitationResolution,
}

#[derive(Clone)]
pub struct AcpAgentProvider {
    client: Arc<dyn AcpClient>,
    config_service: Option<ProviderConfigService>,
    /// The last catalog a live session advertised, per Agent, Profile and
    /// Workspace. See [`CommandCatalogCache`].
    command_catalogs: CommandCatalogCache,
}

/// Who a cached command catalog belongs to: Agent, Profile and Workspace.
///
/// The Workspace is part of the key because Claude Code reads project
/// commands from the project's own `.claude/commands`; another project's list
/// would offer commands this one does not have.
type CommandCatalogKey = (Option<String>, Option<String>, String);

/// Last live command catalog per Agent, Profile and Workspace.
///
/// An Agent announces its commands only after a session is live, so a new
/// session, or one restored after a restart, has no catalog until then. The
/// list the same Agent advertised for the same Workspace a moment ago is the
/// best answer meanwhile: it fills the composer menu and lets a typed `/name`
/// run on the first prompt. A live list always wins over it, and a cached one
/// is tagged [`CACHED_SESSION_COMMAND_CATALOG_SOURCE`] so nothing mistakes it
/// for what a session itself accepts.
///
/// Saving or deleting a Provider Profile drops its entries: the Profile may
/// now launch another adapter with other commands. Register the cache with
/// [`ProviderConfigService::with_profile_change_listener`] for that.
#[derive(Clone, Default)]
pub struct CommandCatalogCache(Arc<Mutex<BTreeMap<CommandCatalogKey, Vec<AcpRuntimeCommand>>>>);

impl CommandCatalogCache {
    /// `None` without a Workspace: a list without one would leak project
    /// commands into every other project.
    fn key(request: &AgentCommandDiscoverRequest) -> Option<CommandCatalogKey> {
        Some((
            request.agent_id.as_ref().map(|id| id.as_str().to_string()),
            request
                .provider_profile_id
                .as_ref()
                .map(|id| id.as_str().to_string()),
            request.workspace_id.as_ref()?.as_str().to_string(),
        ))
    }

    /// Stores the catalog a live session just announced. An empty one is the
    /// Agent saying it has no commands now, so the older list goes.
    fn remember(&self, request: &AgentCommandDiscoverRequest, commands: &[AcpRuntimeCommand]) {
        let Some(key) = Self::key(request) else {
            return;
        };
        let mut catalogs = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if commands.is_empty() {
            catalogs.remove(&key);
        } else {
            catalogs.insert(key, commands.to_vec());
        }
    }

    fn recall(&self, request: &AgentCommandDiscoverRequest) -> Option<Vec<AcpRuntimeCommand>> {
        let key = Self::key(request)?;
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&key)
            .cloned()
    }

    fn forget_profile(&self, provider_profile_id: &ProviderProfileId) {
        let mut catalogs = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        catalogs.retain(|(_, profile_id, _), _| {
            profile_id.as_deref() != Some(provider_profile_id.as_str())
        });
    }
}

impl ProviderProfileChangeListener for CommandCatalogCache {
    fn on_provider_profile_saved(
        &self,
        provider_profile_id: &ProviderProfileId,
        _profile_updated_at_ms: i64,
    ) {
        self.forget_profile(provider_profile_id);
    }

    fn on_provider_profile_deleted(&self, provider_profile_id: &ProviderProfileId) {
        self.forget_profile(provider_profile_id);
    }
}

impl AcpAgentProvider {
    pub fn new(client: Arc<dyn AcpClient>) -> Self {
        Self {
            client,
            config_service: None,
            command_catalogs: CommandCatalogCache::default(),
        }
    }

    pub fn with_config_service(
        client: Arc<dyn AcpClient>,
        config_service: ProviderConfigService,
    ) -> Self {
        Self {
            client,
            config_service: Some(config_service),
            command_catalogs: CommandCatalogCache::default(),
        }
    }

    /// Shares `command_catalogs` with this provider, so the cache that a
    /// [`ProviderConfigService`] notifies about Profile changes is the one
    /// discovery reads.
    pub fn with_command_catalogs(mut self, command_catalogs: CommandCatalogCache) -> Self {
        self.command_catalogs = command_catalogs;
        self
    }

    /// What every conforming ACP Agent can be assumed to do.
    ///
    /// This is the floor the runtime answers with when it has no Profile to
    /// read — a route group names none of its own, and a callback may arrive
    /// for a selection whose Profile was never resolvable. It therefore has to
    /// describe the protocol rather than the emptiest possible set: a
    /// conservative `false` here silently disables a callback the Agent has
    /// already been observed to send. Permission prompts are the case that
    /// surfaced it — every route-group session refused an approval with
    /// `acp_permission_resolution_unsupported`, because this floor had
    /// `permission_requests` cleared.
    ///
    /// A Profile that states its own features still overrides this: the point
    /// is a floor, not a ceiling.
    pub fn capabilities_static() -> ProviderCapabilities {
        let mut capabilities =
            ProviderCapabilities::conservative(ProviderKind::Acp, "acp-foundation-static");
        capabilities.streaming = true;
        capabilities.session_persistence = true;
        capabilities.slash_commands = true;
        capabilities.skills = true;
        capabilities.elicitation = true;
        capabilities.tool_invocations = true;
        capabilities.interrupt = true;
        // Every ACP Agent asks before it runs a command unless it was launched
        // in a bypass mode, and the runtime always answers the callback. A
        // Profile may still narrow this through its feature list.
        capabilities.permission_requests = true;
        capabilities
    }
}

impl std::fmt::Debug for AcpAgentProvider {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AcpAgentProvider")
            .field("capabilities", &Self::capabilities_static())
            .finish_non_exhaustive()
    }
}

#[async_trait]
impl AgentProvider for AcpAgentProvider {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Acp
    }

    fn capabilities(&self) -> ProviderCapabilities {
        Self::capabilities_static()
    }

    fn capabilities_for_profile(
        &self,
        provider_profile_id: Option<&ProviderProfileId>,
    ) -> ProviderCapabilities {
        match (provider_profile_id, self.config_service.as_ref()) {
            (Some(profile_id), Some(service)) => service
                .get_acp_profile_config_for_launch(profile_id.clone())
                .map(|config| acp_capabilities_from_config(&config))
                .unwrap_or_else(|_| {
                    ProviderCapabilities::conservative(
                        ProviderKind::Acp,
                        "acp_profile_config_missing",
                    )
                }),
            _ => Self::capabilities_static(),
        }
    }

    /// Resolves a route group to the Profile it launches through.
    ///
    /// A route carries no Profile id of its own, so the profile-only entry
    /// point answered the conservative static set for every route-group
    /// session. That set clears every callback flag, and approving a
    /// permission was then refused with
    /// `acp_permission_resolution_unsupported` on all of them — one Agent
    /// looked singled out only because it was the one being tested.
    fn capabilities_for_auth_source(
        &self,
        agent_id: Option<&vibex_core::AgentId>,
        auth_source: &vibex_core::RuntimeAuthSource,
    ) -> ProviderCapabilities {
        if let Some(profile_id) = auth_source.provider_profile_id() {
            return self.capabilities_for_profile(Some(profile_id));
        }
        let (Some(agent_id), Some(service), Some(route_id)) = (
            agent_id,
            self.config_service.as_ref(),
            auth_source.model_route_id(),
        ) else {
            return self.capabilities();
        };
        let Ok(conn) = service.database_pool().open() else {
            return self.capabilities();
        };
        match vibex_db::legacy_profile_for_route(&conn, agent_id, route_id) {
            Ok(Some(profile)) => self.capabilities_for_profile(Some(&profile.id)),
            // A route whose Profile cannot be read is not evidence that the
            // Agent lacks the capability. The live ACP negotiation is what
            // decides, and it already happened by the time a callback
            // arrives; refusing here would break a working session.
            _ => self.capabilities(),
        }
    }

    async fn list_auth_methods(
        &self,
        agent_id: &vibex_core::AgentId,
        provider_profile_id: Option<&ProviderProfileId>,
    ) -> VibexResult<AgentAuthCatalog> {
        self.client
            .list_auth_methods(agent_id, provider_profile_id)
            .await
    }

    async fn authenticate_agent(
        &self,
        request: AgentAuthenticateRequest,
    ) -> VibexResult<AgentAuthenticateResult> {
        self.client.authenticate_agent(request).await
    }

    async fn cancel_agent_authentication(
        &self,
        request: AgentAuthenticationCancelRequest,
    ) -> VibexResult<bool> {
        self.client.cancel_agent_authentication(request).await
    }

    async fn complete_agent_authentication(
        &self,
        request: AgentAuthenticationCompleteRequest,
    ) -> VibexResult<bool> {
        self.client.complete_agent_authentication(request).await
    }

    async fn logout_agent(&self, request: AgentLogoutRequest) -> VibexResult<()> {
        self.client.logout_agent(request).await
    }

    async fn list_models(
        &self,
        provider_profile_id: Option<&ProviderProfileId>,
    ) -> VibexResult<AgentModelListResponse> {
        let Some(profile_id) = provider_profile_id else {
            return Ok(AgentModelListResponse {
                agent_id: None,
                provider_kind: ProviderKind::Acp,
                provider_profile_id: None,
                models: Vec::new(),
                reasoning_efforts: Vec::new(),
                model_capabilities: Vec::new(),
                source: AgentModelListSource::Unavailable,
                diagnostics: vec![ProviderBindingMetadata {
                    key: "modelList".to_string(),
                    value: "profile_required".to_string(),
                }],
            });
        };
        let Some(service) = self.config_service.as_ref() else {
            return Ok(AgentModelListResponse {
                agent_id: None,
                provider_kind: ProviderKind::Acp,
                provider_profile_id: Some(profile_id.clone()),
                models: Vec::new(),
                reasoning_efforts: Vec::new(),
                model_capabilities: Vec::new(),
                source: AgentModelListSource::Unavailable,
                diagnostics: vec![ProviderBindingMetadata {
                    key: "modelList".to_string(),
                    value: "config_service_unavailable".to_string(),
                }],
            });
        };
        let config = service.get_acp_profile_config_for_launch(profile_id.clone())?;
        let models = normalize_model_list(config.models);
        if !models.is_empty() {
            let is_codex = service
                .get_profile(profile_id)?
                .is_some_and(|profile| profile.agent_id.as_str() == "codex");
            let (mut model_capabilities, capability_diagnostic) = if is_codex {
                match self
                    .client
                    .list_runtime_model_capabilities(profile_id)
                    .await
                {
                    Ok(capabilities) => (capabilities, "codex_app_server"),
                    Err(_) => (Vec::new(), "codex_app_server_unavailable"),
                }
            } else {
                (Vec::new(), "not_requested")
            };
            model_capabilities.retain(|capability| {
                models
                    .iter()
                    .any(|configured| configured == &capability.model)
            });
            return Ok(AgentModelListResponse {
                agent_id: None,
                provider_kind: ProviderKind::Acp,
                provider_profile_id: Some(profile_id.clone()),
                models,
                reasoning_efforts: Vec::new(),
                model_capabilities,
                source: AgentModelListSource::Configured,
                diagnostics: vec![
                    ProviderBindingMetadata {
                        key: "modelList".to_string(),
                        value: "acp_profile_config".to_string(),
                    },
                    ProviderBindingMetadata {
                        key: "modelCapabilities".to_string(),
                        value: capability_diagnostic.to_string(),
                    },
                ],
            });
        }

        // No configured models: ask the ACP CLI itself through a short-lived
        // probe process (initialize + session/new).
        match self.client.probe_runtime_session_config(profile_id).await {
            Ok(probed) => {
                let models = normalize_model_list(probed.models);
                let source = if models.is_empty() {
                    AgentModelListSource::Unavailable
                } else {
                    AgentModelListSource::Probed
                };
                Ok(AgentModelListResponse {
                    agent_id: None,
                    provider_kind: ProviderKind::Acp,
                    provider_profile_id: Some(profile_id.clone()),
                    models,
                    reasoning_efforts: probed.reasoning_efforts,
                    model_capabilities: Vec::new(),
                    source,
                    diagnostics: vec![ProviderBindingMetadata {
                        key: "modelList".to_string(),
                        value: "acp_runtime_probe".to_string(),
                    }],
                })
            }
            Err(err) => Ok(AgentModelListResponse {
                agent_id: None,
                provider_kind: ProviderKind::Acp,
                provider_profile_id: Some(profile_id.clone()),
                models: Vec::new(),
                reasoning_efforts: Vec::new(),
                model_capabilities: Vec::new(),
                source: AgentModelListSource::Unavailable,
                diagnostics: vec![
                    ProviderBindingMetadata {
                        key: "modelList".to_string(),
                        value: "acp_runtime_probe_failed".to_string(),
                    },
                    ProviderBindingMetadata {
                        key: "probeError".to_string(),
                        value: err.code.clone(),
                    },
                ],
            }),
        }
    }

    async fn probe_session_config(
        &self,
        provider_profile_id: &ProviderProfileId,
    ) -> VibexResult<AgentSessionConfigProbe> {
        let probed = self
            .client
            .probe_runtime_session_config(provider_profile_id)
            .await?;
        Ok(AgentSessionConfigProbe {
            models: probed.models,
            modes: probed.modes,
            reasoning_efforts: probed.reasoning_efforts,
            options: probed.options,
        })
    }

    async fn discover_model_catalog(
        &self,
        provider_profile_id: &ProviderProfileId,
        env_overrides: Vec<(String, String)>,
    ) -> VibexResult<AgentSessionConfigProbe> {
        let probed = self
            .client
            .discover_runtime_model_catalog(provider_profile_id, env_overrides)
            .await?;
        Ok(AgentSessionConfigProbe {
            // Only the catalogue is meaningful here; the selector environment
            // is not the profile's real launch configuration.
            models: probed.models,
            modes: Vec::new(),
            reasoning_efforts: Vec::new(),
            options: Vec::new(),
        })
    }

    async fn probe_session_config_for_model(
        &self,
        provider_profile_id: &ProviderProfileId,
        model_id: &str,
    ) -> VibexResult<AgentSessionConfigProbe> {
        let probed = self
            .client
            .probe_runtime_session_config_for_model(provider_profile_id, model_id)
            .await?;
        Ok(AgentSessionConfigProbe {
            models: probed.models,
            modes: probed.modes,
            reasoning_efforts: probed.reasoning_efforts,
            options: probed.options,
        })
    }

    async fn probe_agent_session_config(
        &self,
        agent_id: &vibex_core::AgentId,
    ) -> VibexResult<AgentSessionConfigProbe> {
        let probed = self
            .client
            .probe_runtime_session_config_for_agent(agent_id)
            .await?;
        Ok(AgentSessionConfigProbe {
            // Models belong to Provider Profiles. Agent setup persists only
            // CLI-owned runtime controls even if session/new reports a model.
            models: Vec::new(),
            modes: probed.modes,
            reasoning_efforts: probed.reasoning_efforts,
            options: probed.options,
        })
    }

    async fn create_session(
        &self,
        request: ProviderCreateRequest,
    ) -> VibexResult<ProviderSessionHandle> {
        let profile_revision = match self.config_service.as_ref() {
            Some(service) => service
                .get_profile(&request.provider_profile_id)?
                .map(|profile| profile.launch_revision())
                .ok_or_else(|| {
                    VibexError::validation(
                        "provider_profile_not_found",
                        "Provider Profile was not found while creating the ACP binding",
                    )
                })?,
            None => 0,
        };
        let acp_session = self
            .client
            .create_session(AcpCreateSessionRequest {
                session_id: request.session_id.clone(),
                provider_profile_id: request.provider_profile_id.clone(),
                model: request.model.clone(),
                workspace_root: request.workspace_root,
                runtime_resources: request.runtime_resources.clone(),
            })
            .await?;

        let capabilities = self.capabilities_for_profile(Some(&request.provider_profile_id));
        Ok(ProviderSessionHandle {
            binding: provider_binding(
                request.session_id,
                vibex_core::RuntimeAuthSource::provider_profile(request.provider_profile_id),
                profile_revision,
                acp_session,
                request.model,
                None,
            ),
            capabilities,
        })
    }

    async fn resume_session(&self, binding: ProviderBinding) -> VibexResult<ProviderSessionHandle> {
        let capabilities = self.capabilities_for_profile(binding.auth_source.provider_profile_id());
        let acp_session = self.client.resume_session(binding.clone()).await?;
        Ok(ProviderSessionHandle {
            binding: provider_binding(
                binding.session_id,
                binding.auth_source,
                binding.auth_source_revision,
                acp_session,
                None,
                Some(binding.created_at_ms),
            ),
            capabilities,
        })
    }

    async fn prepare_turn_execution(
        &self,
        _handle: &ProviderSessionHandle,
        request: &ProviderTurnRequest,
    ) -> VibexResult<Option<ProviderTurnExecutionIdentity>> {
        let attachments =
            materialize_provider_attachments(&request.session_id, &request.attachments)?;
        self.client
            .prepare_turn_execution(&AcpSendTurnRequest {
                session_id: request.session_id.clone(),
                message_submission_id: request.message_submission_id.clone(),
                required_runtime: request.required_runtime.clone(),
                text: request.text.clone(),
                attachments,
                workspace_root: request.workspace_root.clone(),
                binding: request.binding.clone(),
                runtime_resources: request.runtime_resources.clone(),
                execution_identity: request.execution_identity.clone(),
                event_sender: None,
                usage_execution_context: request.usage_execution_context.clone(),
                usage_counter_origin: request.usage_counter_origin,
                usage_event_sender: request.usage_event_sender.clone(),
            })
            .await
    }

    async fn send_turn(
        &self,
        handle: ProviderSessionHandle,
        request: ProviderTurnRequest,
    ) -> VibexResult<ProviderTurnResult> {
        let attachments =
            materialize_provider_attachments(&request.session_id, &request.attachments)?;

        // Bridge streamed AcpEvents into the provider-neutral event channel so
        // the AgentManager persists timeline items while the turn is running.
        let (acp_event_sender, forwarder) = match request.event_sender.clone() {
            Some(provider_event_sender) => {
                let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel::<AcpEvent>();
                let stream_session_id = request.binding.session_id.clone();
                let forwarder = tokio::spawn(async move {
                    while let Some(event) = receiver.recv().await {
                        let provider_event = map_acp_event(stream_session_id.clone(), event);
                        if provider_event_sender.send(provider_event).is_err() {
                            break;
                        }
                    }
                });
                (Some(sender), Some(forwarder))
            }
            None => (None, None),
        };

        let turn = self
            .client
            .send_turn(AcpSendTurnRequest {
                session_id: request.session_id.clone(),
                message_submission_id: request.message_submission_id.clone(),
                required_runtime: request.required_runtime.clone(),
                text: request.text,
                attachments,
                workspace_root: request.workspace_root,
                binding: request.binding.clone(),
                runtime_resources: request.runtime_resources,
                execution_identity: request.execution_identity,
                event_sender: acp_event_sender,
                usage_execution_context: request.usage_execution_context,
                usage_counter_origin: request.usage_counter_origin,
                usage_event_sender: request.usage_event_sender,
            })
            .await;
        if let Some(forwarder) = forwarder {
            let _ = forwarder.await;
        }
        let turn = turn?;
        let binding_update = turn.binding_update.map(|session| {
            provider_binding(
                request.session_id,
                request.binding.auth_source.clone(),
                request.binding.auth_source_revision,
                session,
                None,
                Some(handle.binding.created_at_ms),
            )
        });
        let events = turn
            .events
            .into_iter()
            .map(|event| map_acp_event(request.binding.session_id.clone(), event))
            .collect();

        Ok(ProviderTurnResult {
            stop_reason: turn.stop_reason,
            events,
            binding_update,
            completed: turn.completed,
        })
    }

    async fn discover_commands(
        &self,
        request: AgentCommandDiscoverRequest,
    ) -> VibexResult<AgentCommandDiscoverResponse> {
        // Prefer commands announced by the live ACP agent through
        // available_commands_update; they are authoritative for the session.
        if let Some(session_id) = request.session_id.as_ref()
            && let Some(commands) = self.client.list_session_commands(session_id).await?
        {
            self.command_catalogs.remember(&request, &commands);
            return Ok(AgentCommandDiscoverResponse {
                entries: commands
                    .iter()
                    .map(|command| acp_runtime_command_entry(command, ProviderKind::Acp))
                    .collect(),
                diagnostics: vec![ProviderBindingMetadata {
                    key: "catalogSource".to_string(),
                    value: LIVE_SESSION_COMMAND_CATALOG_SOURCE.to_string(),
                }],
            });
        }

        // No live list yet: the session has not attached, or was restored and
        // has not reported its commands. The list this Agent advertised for
        // the same Workspace earlier is the closest truth until it does.
        if let Some(commands) = self.command_catalogs.recall(&request) {
            return Ok(AgentCommandDiscoverResponse {
                entries: commands
                    .iter()
                    .map(|command| {
                        let mut entry = acp_runtime_command_entry(command, ProviderKind::Acp);
                        for metadata in &mut entry.metadata {
                            if metadata.key == "catalogSource" {
                                metadata.value = CACHED_SESSION_COMMAND_CATALOG_SOURCE.to_string();
                            }
                        }
                        entry
                    })
                    .collect(),
                diagnostics: vec![ProviderBindingMetadata {
                    key: "catalogSource".to_string(),
                    value: CACHED_SESSION_COMMAND_CATALOG_SOURCE.to_string(),
                }],
            });
        }

        if self.request_supports_codex_commands(&request) {
            return Ok(AgentCommandDiscoverResponse {
                entries: CODEX_ACP_PROVIDER_COMMANDS
                    .iter()
                    .map(|command| codex_acp_command_entry(command, ProviderKind::Acp))
                    .collect(),
                diagnostics: vec![ProviderBindingMetadata {
                    key: "catalogSource".to_string(),
                    value: "codex-acp-pinned-adapter".to_string(),
                }],
            });
        }

        if self.request_supports_antigravity_commands(&request) {
            return Ok(AgentCommandDiscoverResponse {
                entries: ANTIGRAVITY_ACP_PROVIDER_COMMANDS
                    .iter()
                    .map(|command| antigravity_acp_command_entry(command, ProviderKind::Acp))
                    .collect(),
                diagnostics: vec![ProviderBindingMetadata {
                    key: "catalogSource".to_string(),
                    value: "antigravity-acp-static".to_string(),
                }],
            });
        }

        if self.request_supports_deepseek_harness_commands(&request) {
            return Ok(AgentCommandDiscoverResponse {
                entries: DEEPSEEK_HARNESS_ACP_PROVIDER_COMMANDS
                    .iter()
                    .map(|command| deepseek_harness_acp_command_entry(command, ProviderKind::Acp))
                    .collect(),
                diagnostics: vec![ProviderBindingMetadata {
                    key: "catalogSource".to_string(),
                    value: "deepseek-harness-static".to_string(),
                }],
            });
        }

        if !self.request_supports_opencode_commands(&request) {
            return Ok(AgentCommandDiscoverResponse {
                entries: Vec::new(),
                diagnostics: vec![ProviderBindingMetadata {
                    key: "catalogSource".to_string(),
                    value: "unsupported-acp-profile".to_string(),
                }],
            });
        }

        Ok(AgentCommandDiscoverResponse {
            entries: OPENCODE_ACP_PROVIDER_COMMANDS
                .iter()
                .map(|command| opencode_acp_command_entry(command, ProviderKind::Acp))
                .collect(),
            diagnostics: Vec::new(),
        })
    }

    async fn remember_live_command_catalog(&self, request: &AgentCommandDiscoverRequest) {
        // Reads what the attachment was told; never starts a session.
        if let Some(session_id) = request.session_id.as_ref()
            && let Ok(Some(commands)) = self.client.list_session_commands(session_id).await
        {
            self.command_catalogs.remember(request, &commands);
        }
    }

    async fn execute_command(
        &self,
        handle: ProviderSessionHandle,
        request: AgentCommandExecuteRequest,
        turn: ProviderTurnRequest,
    ) -> VibexResult<ProviderTurnResult> {
        if request.trigger != AgentCommandTrigger::Slash {
            return Err(VibexError::validation(
                "acp_command_trigger_invalid",
                "ACP provider commands must use slash trigger syntax",
            ));
        }
        self.send_turn(handle, turn).await
    }

    async fn control_goal(
        &self,
        handle: ProviderSessionHandle,
        request: AgentGoalControlRequest,
    ) -> VibexResult<ProviderGoalControlResult> {
        let goal = self
            .client
            .control_goal(
                &handle.binding,
                &request.session_id,
                request.action,
                request.objective.as_deref(),
            )
            .await?;
        let actions = self
            .client
            .goal_actions(&handle.binding, &request.session_id)
            .await;
        Ok(ProviderGoalControlResult { goal, actions })
    }

    async fn register_session_events(
        &self,
        binding: &ProviderBinding,
        sender: tokio::sync::mpsc::UnboundedSender<ProviderSessionEvent>,
    ) -> VibexResult<bool> {
        self.client.register_session_events(binding, sender).await
    }

    async fn goal_actions(
        &self,
        binding: &ProviderBinding,
        session_id: &VibexSessionId,
    ) -> Vec<vibex_core::GoalAction> {
        self.client.goal_actions(binding, session_id).await
    }

    async fn resolve_permission(&self, request: ProviderPermissionResolution) -> VibexResult<()> {
        self.client
            .resolve_permission(AcpPermissionResolution {
                binding: request.binding,
                resolution: request.resolution,
            })
            .await
    }

    async fn resolve_elicitation(&self, request: ProviderElicitationResolution) -> VibexResult<()> {
        self.client
            .resolve_elicitation(AcpElicitationResolution {
                binding: request.binding,
                execution_identity: request.execution_identity,
                resolution: request.resolution,
            })
            .await
    }

    async fn interrupt(&self, handle: ProviderSessionHandle) -> VibexResult<()> {
        self.client.interrupt(&handle.binding).await
    }

    async fn steer_turn(
        &self,
        _handle: ProviderSessionHandle,
        request: ProviderSteerRequest,
    ) -> VibexResult<ProviderSteerOutcome> {
        let attachments =
            materialize_provider_attachments(&request.session_id, &request.attachments)?;
        match self
            .client
            .steer_turn(AcpSteerTurnRequest {
                session_id: request.session_id,
                text: request.text,
                attachments,
                binding: request.binding,
            })
            .await?
        {
            AcpSteerOutcome::Injected => Ok(ProviderSteerOutcome::Injected),
            AcpSteerOutcome::PromptRequired => Ok(ProviderSteerOutcome::PromptRequired),
        }
    }

    async fn native_steering_supported(&self, binding: &ProviderBinding) -> bool {
        self.client.native_steering_supported(binding).await
    }

    async fn close_session(&self, binding: ProviderBinding) -> VibexResult<()> {
        self.client.close_session(&binding).await
    }
}

impl AcpAgentProvider {
    fn acp_config_for_profile(
        &self,
        provider_profile_id: &vibex_core::ProviderProfileId,
    ) -> Option<AcpProviderConfig> {
        self.config_service
            .as_ref()?
            .get_acp_profile_config_for_launch(provider_profile_id.clone())
            .ok()
    }

    fn request_matches_acp_config(
        &self,
        request: &AgentCommandDiscoverRequest,
        predicate: fn(&AcpProviderConfig) -> bool,
    ) -> bool {
        if let Some(profile_id) = request.provider_profile_id.as_ref() {
            return self
                .acp_config_for_profile(profile_id)
                .is_some_and(|config| predicate(&config));
        }

        let Some(service) = self.config_service.as_ref() else {
            return true;
        };
        let Some(agent_id) = request.agent_id.as_ref() else {
            return false;
        };
        service
            .get_agent_acp_runtime_config(agent_id)
            .ok()
            .is_some_and(|config| predicate(&config))
    }

    fn request_supports_opencode_commands(&self, request: &AgentCommandDiscoverRequest) -> bool {
        if let Some(profile_id) = request.provider_profile_id.as_ref() {
            if let Some(config) = self.acp_config_for_profile(profile_id) {
                return acp_config_supports_opencode_commands(&config);
            }

            return self.config_service.is_none();
        }

        self.request_matches_acp_config(request, acp_config_supports_opencode_commands)
    }

    fn request_supports_codex_commands(&self, request: &AgentCommandDiscoverRequest) -> bool {
        if request.agent_id.as_ref().map(vibex_core::AgentId::as_str)
            != Some(registry::CODEX_AGENT_ID)
        {
            return false;
        }

        self.request_matches_acp_config(request, acp_config_supports_codex_commands)
    }

    fn request_supports_antigravity_commands(&self, request: &AgentCommandDiscoverRequest) -> bool {
        if request.agent_id.as_ref().map(vibex_core::AgentId::as_str) != Some(ANTIGRAVITY_AGENT_ID)
        {
            return false;
        }

        self.request_matches_acp_config(request, acp_config_supports_antigravity_commands)
    }

    fn request_supports_deepseek_harness_commands(
        &self,
        request: &AgentCommandDiscoverRequest,
    ) -> bool {
        if request.agent_id.as_ref().map(vibex_core::AgentId::as_str)
            != Some(DEEPSEEK_HARNESS_AGENT_ID)
        {
            return false;
        }

        self.request_matches_acp_config(request, acp_config_supports_deepseek_harness_commands)
    }
}

fn acp_config_supports_codex_commands(config: &AcpProviderConfig) -> bool {
    acp_config_has_feature(config, &["slash_commands"]) && acp_runtime_looks_like_codex(config)
}

fn acp_config_supports_antigravity_commands(config: &AcpProviderConfig) -> bool {
    acp_config_has_feature(config, &["slash_commands"])
        && acp_runtime_looks_like_antigravity(config)
}

fn acp_config_supports_deepseek_harness_commands(config: &AcpProviderConfig) -> bool {
    acp_config_has_feature(config, &["slash_commands"])
        && acp_runtime_looks_like_deepseek_harness(config)
}

fn acp_config_supports_opencode_commands(config: &AcpProviderConfig) -> bool {
    acp_config_has_feature(config, &["slash_commands"])
        && (acp_runtime_looks_like_opencode(config)
            || acp_config_has_feature(
                config,
                &[
                    "opencode",
                    "opencode_commands",
                    "opencode_slash_commands",
                    "opencode_catalog",
                ],
            ))
}

fn normalize_model_list(models: Vec<String>) -> Vec<String> {
    let mut normalized = Vec::new();
    for model in models {
        let model = model.trim();
        if !model.is_empty() && !normalized.iter().any(|existing| existing == model) {
            normalized.push(model.to_string());
        }
    }
    normalized
}

fn acp_runtime_looks_like_opencode(config: &AcpProviderConfig) -> bool {
    let command_name = Path::new(&config.command)
        .file_stem()
        .or_else(|| Path::new(&config.command).file_name())
        .map(|name| name.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();

    command_name.contains("opencode")
        || config
            .args
            .iter()
            .any(|arg| normalize_acp_feature_token(arg).contains("opencode"))
}

fn acp_runtime_looks_like_codex(config: &AcpProviderConfig) -> bool {
    let adapter_token = normalize_acp_feature_token(registry::CODEX_ADAPTER_ID);
    std::iter::once(config.command.as_str())
        .chain(config.args.iter().map(String::as_str))
        .any(|value| normalize_acp_feature_token(value).contains(&adapter_token))
}

/// Whether the configured command is the Antigravity ACP server.
///
/// Covers both the legacy standalone `agy_acp_server` / `agy_acp_server.par` /
/// `antigravity-acp` builds (`<= 1.5.2`) and the unified Antigravity CLI
/// (`antigravity acp` / `agy acp`, `1.5.x+`).
fn acp_runtime_looks_like_antigravity(config: &AcpProviderConfig) -> bool {
    crate::antigravity::command_stem_is_antigravity_cli(&config.command)
        || std::iter::once(config.command.as_str())
            .chain(config.args.iter().map(String::as_str))
            .any(|value| {
                let normalized = normalize_acp_feature_token(value);
                normalized.contains("agy_acp_server") || normalized.contains("antigravity_acp")
            })
}

/// Whether the configured command is the DeepSeek Harness ACP bridge.
///
/// The bridge ships under the `deepseek-harness` npm name and is launched
/// either through `npx @openma/deepseek-harness-acp@…` or through a managed
/// install whose path carries the same name, so both spellings resolve here.
fn acp_runtime_looks_like_deepseek_harness(config: &AcpProviderConfig) -> bool {
    std::iter::once(config.command.as_str())
        .chain(config.args.iter().map(String::as_str))
        .any(|value| normalize_acp_feature_token(value).contains("deepseek_harness"))
}

fn acp_config_has_feature(config: &AcpProviderConfig, aliases: &[&str]) -> bool {
    config.features.iter().any(|feature| {
        let normalized = normalize_acp_feature_token(feature);
        aliases
            .iter()
            .any(|alias| normalized == normalize_acp_feature_token(alias))
    })
}

fn normalize_acp_feature_token(value: &str) -> String {
    value
        .trim()
        .to_ascii_lowercase()
        .replace([' ', '-', '.'], "_")
}

fn acp_runtime_command_entry(
    command: &AcpRuntimeCommand,
    provider_kind: ProviderKind,
) -> AgentCommandEntry {
    AgentCommandEntry {
        id: format!("provider:acp:runtime:{}", command.name),
        trigger: AgentCommandTrigger::Slash,
        source_kind: AgentCommandSourceKind::Provider,
        label: format!("/{}", command.name),
        description: command.description.clone(),
        insertion_text: format!("/{} ", command.name),
        command_name: Some(command.name.clone()),
        provider_kind: Some(provider_kind),
        prompt_id: None,
        skill_id: None,
        reference_path: None,
        selection_behavior: AgentCommandSelectionBehavior::Insert,
        execution_behavior: AgentCommandExecutionBehavior::ProviderCommand,
        destructive: false,
        metadata: vec![ProviderBindingMetadata {
            key: "catalogSource".to_string(),
            value: LIVE_SESSION_COMMAND_CATALOG_SOURCE.to_string(),
        }],
    }
}

fn codex_acp_command_entry(
    command: &CodexAcpSlashCommand,
    provider_kind: ProviderKind,
) -> AgentCommandEntry {
    AgentCommandEntry {
        id: format!("provider:acp:codex:{}", command.name),
        trigger: AgentCommandTrigger::Slash,
        source_kind: AgentCommandSourceKind::Provider,
        label: format!("/{}", command.name),
        description: Some(command.description.to_string()),
        insertion_text: format!("/{} ", command.name),
        command_name: Some(command.name.to_string()),
        provider_kind: Some(provider_kind),
        prompt_id: None,
        skill_id: None,
        reference_path: None,
        selection_behavior: AgentCommandSelectionBehavior::Insert,
        execution_behavior: AgentCommandExecutionBehavior::ProviderCommand,
        destructive: false,
        metadata: vec![
            ProviderBindingMetadata {
                key: "catalogSource".to_string(),
                value: "codex-acp-pinned-adapter".to_string(),
            },
            ProviderBindingMetadata {
                key: "acpAdapter".to_string(),
                value: registry::CODEX_ADAPTER_ID.to_string(),
            },
            ProviderBindingMetadata {
                key: "acpAdapterVersion".to_string(),
                value: registry::CODEX_ADAPTER_VERSION.to_string(),
            },
        ],
    }
}

fn opencode_acp_command_entry(
    command: &OpenCodeAcpSlashCommand,
    provider_kind: ProviderKind,
) -> AgentCommandEntry {
    AgentCommandEntry {
        id: format!("provider:acp:opencode:{}", command.name),
        trigger: AgentCommandTrigger::Slash,
        source_kind: AgentCommandSourceKind::Provider,
        label: command.label.to_string(),
        description: Some(command.description.to_string()),
        insertion_text: command.insertion_text.to_string(),
        command_name: Some(command.name.to_string()),
        provider_kind: Some(provider_kind),
        prompt_id: None,
        skill_id: None,
        reference_path: None,
        selection_behavior: AgentCommandSelectionBehavior::Insert,
        execution_behavior: AgentCommandExecutionBehavior::ProviderCommand,
        destructive: false,
        metadata: vec![
            ProviderBindingMetadata {
                key: "catalogSource".to_string(),
                value: "opencode-acp-static-tui".to_string(),
            },
            ProviderBindingMetadata {
                key: "acpPreset".to_string(),
                value: OPENCODE_PRESET_ID.to_string(),
            },
        ],
    }
}

fn deepseek_harness_acp_command_entry(
    command: &DeepSeekHarnessAcpSlashCommand,
    provider_kind: ProviderKind,
) -> AgentCommandEntry {
    AgentCommandEntry {
        id: format!("provider:acp:deepseek-harness:{}", command.name),
        trigger: AgentCommandTrigger::Slash,
        source_kind: AgentCommandSourceKind::Provider,
        label: format!("/{}", command.name),
        description: Some(command.description.to_string()),
        insertion_text: format!("/{} ", command.name),
        command_name: Some(command.name.to_string()),
        provider_kind: Some(provider_kind),
        prompt_id: None,
        skill_id: None,
        reference_path: None,
        selection_behavior: AgentCommandSelectionBehavior::Insert,
        execution_behavior: AgentCommandExecutionBehavior::ProviderCommand,
        destructive: false,
        metadata: vec![ProviderBindingMetadata {
            key: "catalogSource".to_string(),
            value: "deepseek-harness-static".to_string(),
        }],
    }
}

fn antigravity_acp_command_entry(
    command: &AntigravityAcpSlashCommand,
    provider_kind: ProviderKind,
) -> AgentCommandEntry {
    AgentCommandEntry {
        id: format!("provider:acp:antigravity:{}", command.name),
        trigger: AgentCommandTrigger::Slash,
        source_kind: AgentCommandSourceKind::Provider,
        label: format!("/{}", command.name),
        description: Some(command.description.to_string()),
        insertion_text: format!("/{} ", command.name),
        command_name: Some(command.name.to_string()),
        provider_kind: Some(provider_kind),
        prompt_id: None,
        skill_id: None,
        reference_path: None,
        selection_behavior: AgentCommandSelectionBehavior::Insert,
        execution_behavior: AgentCommandExecutionBehavior::ProviderCommand,
        destructive: false,
        metadata: vec![ProviderBindingMetadata {
            key: "catalogSource".to_string(),
            value: "antigravity-acp-static".to_string(),
        }],
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeAcpSmokeResult {
    pub status: OpenCodeAcpSmokeStatus,
    pub binary_path: PathBuf,
    pub provider_version: String,
    pub workspace_path: PathBuf,
    pub prompt: String,
    pub profile_id: String,
    pub redacted_config: RedactedAcpProviderConfig,
    pub capability_summary: ProviderCapabilitySummary,
    pub process_attempt: OpenCodeAcpProcessAttempt,
    pub adapter_boundary: AcpAdapterBoundaryAttempt,
    pub turn_boundary: AcpAdapterBoundaryAttempt,
    pub limitations: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenCodeAcpSmokeStatus {
    Completed,
    Blocked,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RedactedAcpProviderConfig {
    pub command: String,
    pub args: Vec<String>,
    pub env: Vec<RedactedAcpEnvReference>,
    pub cwd_template: Option<String>,
    pub models: Vec<String>,
    pub modes: Vec<String>,
    pub features: Vec<String>,
    pub disabled_tools: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RedactedAcpEnvReference {
    pub key: String,
    pub source: AcpProviderEnvSource,
    pub value_stored: bool,
    pub secret_lookup_key_stored: bool,
    pub redacted_hint: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeAcpProcessAttempt {
    pub command: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub stdout_summary: Option<String>,
    pub stderr_summary: Option<String>,
    pub raw_output_stored: bool,
    pub session_config_snapshot: OpenCodeAcpSessionConfigSnapshot,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpAdapterBoundaryAttempt {
    pub operation: String,
    pub status: AcpAdapterBoundaryStatus,
    pub provider_capabilities: ProviderCapabilities,
    pub structured_error: Option<VibexError>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AcpAdapterBoundaryStatus {
    Completed,
    Blocked,
}

#[derive(Debug, Error)]
pub enum OpenCodeAcpSmokeError {
    #[error("OpenCode ACP smoke workspace failed: {0}")]
    Workspace(String),
    #[error("OpenCode ACP smoke config failed: {0}")]
    Config(String),
    #[error("OpenCode binary is missing at {0}")]
    BinaryMissing(String),
    #[error("OpenCode version probe failed: {0}")]
    VersionProbe(String),
    #[error("OpenCode ACP process attempt failed: {0}")]
    ProcessAttempt(String),
}

pub type OpenCodeAcpSmokeRunResult<T> = std::result::Result<T, OpenCodeAcpSmokeError>;

pub async fn run_opencode_acp_smoke(
    prompt: Option<String>,
) -> OpenCodeAcpSmokeRunResult<OpenCodeAcpSmokeResult> {
    let workspace_path = resolve_agent_smoke_workspace("opencode-acp", "direct")
        .map_err(|err| OpenCodeAcpSmokeError::Workspace(err.to_string()))?;
    let prompt = prompt.unwrap_or_else(|| DEFAULT_OPENCODE_SMOKE_PROMPT.to_string());
    let _smoke_db_guard = TempSmokeDbGuard::new();
    let service = ProviderConfigService::new(_smoke_db_guard.path().to_path_buf());
    let profile = service
        .create_acp_profile(AcpProviderProfileCreateRequest {
            agent_id: None,
            display_name: "OpenCode ACP Smoke".to_string(),
            account_alias: None,
            preset_id: Some(OPENCODE_PRESET_ID.to_string()),
            config: None,
        })
        .map_err(|err| OpenCodeAcpSmokeError::Config(err.to_string()))?;
    let config = service
        .get_acp_profile_config_for_launch(profile.id.clone())
        .map_err(|err| OpenCodeAcpSmokeError::Config(err.to_string()))?;
    let capability_result = service
        .run_capability_probes(ProviderRunCapabilityProbesRequest {
            provider_profile_ids: Some(vec![profile.id.clone()]),
            force_refresh: true,
        })
        .map_err(|err| OpenCodeAcpSmokeError::Config(err.to_string()))?;
    let capability_summary = capability_result
        .summaries
        .into_iter()
        .find(|summary| summary.profile.id == profile.id)
        .ok_or_else(|| OpenCodeAcpSmokeError::Config("capability summary missing".to_string()))?;

    let binary_path = PathBuf::from(&config.command);
    if !binary_path.is_file() {
        return Err(OpenCodeAcpSmokeError::BinaryMissing(
            binary_path.display().to_string(),
        ));
    }
    let provider_version = probe_opencode_version(&binary_path).await?;
    let runtime_config = OpenCodeAcpRuntimeConfig::from_acp_config(&config)
        .map_err(|err| OpenCodeAcpSmokeError::Config(err.to_string()))?;
    let runtime_client = OpenCodeAcpClient::new(runtime_config);
    let process_attempt = runtime_client
        .run_startup_probe(&workspace_path)
        .map_err(|err| OpenCodeAcpSmokeError::ProcessAttempt(err.to_string()))?;
    let client: Arc<dyn AcpClient> = Arc::new(runtime_client);
    let (adapter_boundary, session_handle) =
        attempt_acp_adapter_boundary(&profile.id, &workspace_path, client.clone()).await;
    let turn_boundary = attempt_acp_turn_boundary(
        &profile.id,
        &workspace_path,
        client,
        &prompt,
        session_handle,
    )
    .await;
    let status = if adapter_boundary.status == AcpAdapterBoundaryStatus::Completed
        && turn_boundary.status == AcpAdapterBoundaryStatus::Completed
    {
        OpenCodeAcpSmokeStatus::Completed
    } else {
        OpenCodeAcpSmokeStatus::Blocked
    };
    let limitations = match status {
        OpenCodeAcpSmokeStatus::Completed => Vec::new(),
        OpenCodeAcpSmokeStatus::Blocked => vec![
            "OpenCode ACP runtime is exercised only by this explicit smoke command".to_string(),
            "Local OpenCode ACP exited or timed out before Vibex could establish a session handshake"
                .to_string(),
        ],
    };

    Ok(OpenCodeAcpSmokeResult {
        status,
        binary_path,
        provider_version,
        workspace_path,
        prompt,
        profile_id: profile.id.as_str().to_string(),
        redacted_config: RedactedAcpProviderConfig::from_config(&config),
        capability_summary,
        process_attempt,
        adapter_boundary,
        turn_boundary,
        limitations,
    })
}

impl RedactedAcpProviderConfig {
    fn from_config(config: &AcpProviderConfig) -> Self {
        Self {
            command: config.command.clone(),
            args: config.args.clone(),
            env: config
                .env
                .iter()
                .map(|entry| RedactedAcpEnvReference {
                    key: entry.key.clone(),
                    source: entry.source,
                    value_stored: false,
                    secret_lookup_key_stored: false,
                    redacted_hint: entry.redacted_hint.clone(),
                })
                .collect(),
            cwd_template: config.cwd_template.clone(),
            models: config.models.clone(),
            modes: config.modes.clone(),
            features: config.features.clone(),
            disabled_tools: config.disabled_tools.clone(),
        }
    }
}

fn non_empty_env_path(value: Option<std::ffi::OsString>) -> Option<PathBuf> {
    let value = value?;
    if value.is_empty() {
        return None;
    }
    if let Some(text) = value.to_str() {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return None;
        }
        return Some(PathBuf::from(trimmed));
    }
    Some(PathBuf::from(value))
}

fn ensure_temp_dir(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true).mode(0o700);
        if builder.create(path).is_err() && !path.is_dir() {
            return false;
        }
    }
    #[cfg(not(unix))]
    {
        if std::fs::create_dir_all(path).is_err() && !path.is_dir() {
            return false;
        }
    }
    path.is_dir()
}

fn resolve_smoke_temp_dir_from(
    tmpdir: Option<std::ffi::OsString>,
    home: Option<std::ffi::OsString>,
    userprofile: Option<std::ffi::OsString>,
    fallback: PathBuf,
) -> PathBuf {
    if let Some(dir) = non_empty_env_path(tmpdir)
        && ensure_temp_dir(&dir)
    {
        return dir;
    }
    if let Some(home_dir) = non_empty_env_path(home).or_else(|| non_empty_env_path(userprofile)) {
        let home_tmp = home_dir.join("tmp");
        if ensure_temp_dir(&home_tmp) {
            return home_tmp;
        }
    }
    let _ = ensure_temp_dir(&fallback);
    fallback
}

fn resolve_smoke_temp_dir() -> PathBuf {
    #[cfg(windows)]
    let userprofile = std::env::var_os("USERPROFILE");
    #[cfg(not(windows))]
    let userprofile = None;
    resolve_smoke_temp_dir_from(
        std::env::var_os("TMPDIR"),
        std::env::var_os("HOME"),
        userprofile,
        std::env::temp_dir(),
    )
}

fn sqlite_sidecar_path(db_path: &Path, suffix: &str) -> PathBuf {
    let mut path = db_path.as_os_str().to_os_string();
    path.push(suffix);
    PathBuf::from(path)
}

fn temp_smoke_db_path() -> PathBuf {
    resolve_smoke_temp_dir().join(format!(
        "vibex-acp-opencode-smoke-{}.db",
        RequestId::new().as_str()
    ))
}

struct TempSmokeDbGuard {
    path: PathBuf,
}

impl TempSmokeDbGuard {
    fn new() -> Self {
        Self {
            path: temp_smoke_db_path(),
        }
    }

    #[cfg(test)]
    fn in_dir(base_dir: &Path) -> Self {
        Self {
            path: base_dir.join(format!(
                "vibex-acp-opencode-smoke-{}.db",
                RequestId::new().as_str()
            )),
        }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempSmokeDbGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        let _ = std::fs::remove_file(sqlite_sidecar_path(&self.path, "-wal"));
        let _ = std::fs::remove_file(sqlite_sidecar_path(&self.path, "-shm"));
    }
}

async fn read_bounded_probe_stdout(
    mut stdout: tokio::process::ChildStdout,
    limit: usize,
) -> std::io::Result<Vec<u8>> {
    use tokio::io::AsyncReadExt as _;

    let mut captured = Vec::new();
    (&mut stdout)
        .take(limit as u64)
        .read_to_end(&mut captured)
        .await?;
    let _ = tokio::io::copy(&mut stdout, &mut tokio::io::sink()).await;
    Ok(captured)
}

async fn probe_opencode_version(binary_path: &Path) -> OpenCodeAcpSmokeRunResult<String> {
    probe_opencode_version_within(binary_path, OPENCODE_VERSION_PROBE_TIMEOUT).await
}

async fn probe_opencode_version_within(
    binary_path: &Path,
    timeout: Duration,
) -> OpenCodeAcpSmokeRunResult<String> {
    let mut cmd = tokio::process::Command::new(binary_path);
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    process_environment::sanitize_inherited_appimage_environment(cmd.as_std_mut());
    let mut child = process_environment::spawn_acp_tokio_command(cmd)
        .map_err(|err| OpenCodeAcpSmokeError::VersionProbe(err.to_string()))?;
    let stdout = child.stdout.take();
    let outcome = tokio::time::timeout(timeout, async {
        let stdout_fut = async {
            match stdout {
                Some(stdout) => {
                    read_bounded_probe_stdout(stdout, OPENCODE_VERSION_PROBE_MAX_STDOUT_BYTES).await
                }
                None => Ok(Vec::new()),
            }
        };
        tokio::join!(child.wait(), stdout_fut)
    })
    .await;

    let (status_result, stdout_result) = match outcome {
        Ok(results) => results,
        Err(_) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err(OpenCodeAcpSmokeError::VersionProbe(format!(
                "version probe timed out after {}ms",
                timeout.as_millis()
            )));
        }
    };

    let status =
        status_result.map_err(|err| OpenCodeAcpSmokeError::VersionProbe(err.to_string()))?;
    if !status.success() {
        return Err(OpenCodeAcpSmokeError::VersionProbe(format!(
            "exit code {:?}",
            status.code()
        )));
    }
    let stdout_bytes =
        stdout_result.map_err(|err| OpenCodeAcpSmokeError::VersionProbe(err.to_string()))?;
    Ok(output_summary(&stdout_bytes).unwrap_or_else(|| "unknown".to_string()))
}

async fn attempt_acp_adapter_boundary(
    provider_profile_id: &vibex_core::ProviderProfileId,
    workspace_path: &Path,
    client: Arc<dyn AcpClient>,
) -> (AcpAdapterBoundaryAttempt, Option<ProviderSessionHandle>) {
    let provider = AcpAgentProvider::new(client);
    let provider_capabilities = provider.capabilities();
    let result = provider
        .create_session(ProviderCreateRequest {
            session_id: VibexSessionId::new(),
            provider_profile_id: provider_profile_id.clone(),
            model: None,
            workspace_root: workspace_path.display().to_string(),
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            runtime_resources: ProviderRuntimeResources::default(),
        })
        .await;

    match result {
        Ok(handle) => (
            AcpAdapterBoundaryAttempt {
                operation: "AgentProvider::create_session".to_string(),
                status: AcpAdapterBoundaryStatus::Completed,
                provider_capabilities,
                structured_error: None,
            },
            Some(handle),
        ),
        Err(error) => (
            AcpAdapterBoundaryAttempt {
                operation: "AgentProvider::create_session".to_string(),
                status: AcpAdapterBoundaryStatus::Blocked,
                provider_capabilities,
                structured_error: Some(error),
            },
            None,
        ),
    }
}

async fn attempt_acp_turn_boundary(
    _provider_profile_id: &vibex_core::ProviderProfileId,
    workspace_path: &Path,
    client: Arc<dyn AcpClient>,
    prompt: &str,
    session_handle: Option<ProviderSessionHandle>,
) -> AcpAdapterBoundaryAttempt {
    let provider = AcpAgentProvider::new(client);
    let provider_capabilities = provider.capabilities();
    let Some(handle) = session_handle else {
        return AcpAdapterBoundaryAttempt {
            operation: "AgentProvider::send_turn".to_string(),
            status: AcpAdapterBoundaryStatus::Blocked,
            provider_capabilities,
            structured_error: Some(VibexError::provider(
                "provider/acp_opencode_session_missing",
                "OpenCode ACP send_turn was skipped because create_session did not return a binding",
            )),
        };
    };
    let session_id = handle.binding.session_id.clone();
    let binding = handle.binding.clone();
    let mut request = ProviderTurnRequest {
        session_id,
        message_submission_id: None,
        required_runtime: None,
        text: prompt.to_string(),
        attachments: Vec::new(),
        workspace_root: workspace_path.display().to_string(),
        binding,
        safety: AgentSessionSafety::workspace_write_ask_on_risk(),
        runtime_resources: Default::default(),
        execution_identity: None,
        event_sender: None,
        binding_update_sender: None,
        usage_execution_context: None,
        usage_counter_origin: AgentUsageCounterOrigin::Unknown,
        usage_event_sender: None,
    };
    let result = match provider.prepare_turn_execution(&handle, &request).await {
        Ok(execution_identity) => {
            request.execution_identity = execution_identity;
            provider.send_turn(handle, request).await
        }
        Err(error) => Err(error),
    };

    match result {
        Ok(_) => AcpAdapterBoundaryAttempt {
            operation: "AgentProvider::send_turn".to_string(),
            status: AcpAdapterBoundaryStatus::Completed,
            provider_capabilities,
            structured_error: None,
        },
        Err(error) => AcpAdapterBoundaryAttempt {
            operation: "AgentProvider::send_turn".to_string(),
            status: AcpAdapterBoundaryStatus::Blocked,
            provider_capabilities,
            structured_error: Some(error),
        },
    }
}

fn output_summary(output: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(output);
    let text = text.trim();
    if text.is_empty() {
        None
    } else if text.len() > 300 {
        let prefix: String = text.chars().take(300).collect();
        Some(format!("{prefix}...(truncated)"))
    } else {
        Some(text.to_string())
    }
}

pub(crate) fn display_args_summary(args: &[String]) -> String {
    display_args(args).join(" ")
}

pub(crate) fn display_args(args: &[String]) -> Vec<String> {
    args.to_vec()
}

pub(crate) fn bounded_text(value: &str) -> String {
    let value = value.trim();
    if value.is_empty() {
        return String::new();
    }
    bounded_summary(value)
}

/// User-visible session content is preserved exactly apart from the shared
/// timeline size bound. The runtime never replaces content it is about to show
/// the user with a redaction placeholder; the person running Vibex owns that
/// surface and decides what is safe to display.
pub(crate) fn bounded_session_content(value: &str) -> String {
    bounded_text(value)
}

fn bounded_summary(value: &str) -> String {
    if value.len() > 300 {
        let prefix: String = value.chars().take(300).collect();
        format!("{prefix}...(truncated)")
    } else {
        value.to_string()
    }
}

fn provider_binding(
    session_id: vibex_core::VibexSessionId,
    auth_source: vibex_core::RuntimeAuthSource,
    auth_source_revision: i64,
    mut acp_session: AcpSession,
    selected_model: Option<String>,
    created_at_ms: Option<i64>,
) -> ProviderBinding {
    let now = unix_timestamp_ms();
    if let Some(model) = selected_model
        .as_deref()
        .map(str::trim)
        .filter(|model| !model.is_empty())
    {
        acp_session.redacted_metadata.push(ProviderBindingMetadata {
            key: vibex_agent::PROVIDER_SELECTED_MODEL_METADATA_KEY.to_string(),
            value: model.to_string(),
        });
    }
    ProviderBinding {
        session_id,
        provider_kind: ProviderKind::Acp,
        auth_source,
        auth_source_revision,
        native: ProviderNativeBinding {
            native_session_id: acp_session.native_session_id,
            native_thread_id: acp_session.native_thread_id,
            native_resume_token: acp_session.native_resume_token,
            session_config_state: acp_session.session_config_state,
            redacted_metadata: acp_session.redacted_metadata,
        },
        created_at_ms: created_at_ms.unwrap_or(now),
        updated_at_ms: now,
    }
}

pub(crate) fn map_acp_event(
    session_id: vibex_core::VibexSessionId,
    event: AcpEvent,
) -> ProviderEvent {
    match event {
        AcpEvent::UserMessage { text } => ProviderEvent {
            source: vibex_core::TimelineSource::User,
            payload: TimelinePayload::UserMessage(UserMessagePayload {
                text,
                attachments: Vec::new(),
                ..Default::default()
            }),
            provider_correlation_id: None,
            redaction_state: TimelineRedactionState::None,
            session_title: None,
        },
        AcpEvent::AssistantDelta {
            text_delta,
            chunk_index,
            phase,
            message_id,
        } => ProviderEvent::agent_with_correlation(
            TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                text_delta,
                chunk_index,
                phase,
            }),
            message_id,
        ),
        AcpEvent::SessionTitle { title } => ProviderEvent::session_title(title),
        AcpEvent::AssistantMessage { text, is_final } => {
            ProviderEvent::agent(TimelinePayload::AgentMessage(AgentMessagePayload {
                text,
                is_final,
            }))
        }
        AcpEvent::Reasoning {
            text,
            is_final,
            message_id,
        } => ProviderEvent::agent_with_correlation(
            TimelinePayload::Reasoning(ReasoningPayload { text, is_final }),
            message_id,
        ),
        AcpEvent::Plan { title, steps } => {
            ProviderEvent::agent(TimelinePayload::Plan(PlanPayload { title, steps }))
        }
        AcpEvent::ToolCall {
            tool_call_id,
            tool_name,
            status,
            summary,
            input_summary,
            output_summary,
        } => ProviderEvent {
            source: vibex_core::TimelineSource::Provider,
            payload: TimelinePayload::ToolCall(ToolCallPayload {
                // Keep the legacy test seam on the same non-leaking identity
                // contract as live canonical events. Older fixture adapters
                // only provide summaries, so they cannot be re-enriched, but
                // their native tool id must still never cross the timeline
                // boundary.
                tool_call_id: stable_event_correlation_id(
                    "legacy-acp",
                    &tool_call_id,
                    "tool_call",
                    0,
                ),
                tool_name: AgentEventRawExtension::bounded_text(tool_name),
                status,
                summary: AgentEventRawExtension::bounded_text(summary),
                input_summary: input_summary.map(AgentEventRawExtension::bounded_text),
                output_summary: output_summary.map(AgentEventRawExtension::bounded_text),
                raw_extension: None,
            }),
            provider_correlation_id: Some(stable_event_correlation_id(
                "legacy-acp",
                &tool_call_id,
                "tool_call",
                0,
            )),
            redaction_state: TimelineRedactionState::None,
            session_title: None,
        },
        AcpEvent::Canonical(event) => event.into_provider_event(),
        AcpEvent::PermissionRequest {
            request_id,
            provider_request_id,
            risk_category,
            title,
            details,
            options,
        } => ProviderEvent {
            source: vibex_core::TimelineSource::Provider,
            payload: TimelinePayload::PermissionRequest(PermissionRequest {
                id: request_id.unwrap_or_else(vibex_core::RequestId::new),
                session_id,
                project_id: None,
                workspace_id: None,
                provider_request_id: provider_request_id.clone(),
                risk_category,
                title,
                details,
                allowed_responses: if options.is_empty() {
                    vec![
                        PermissionResponseKind::Approve,
                        PermissionResponseKind::Deny,
                    ]
                } else {
                    options.iter().map(|option| option.response).collect()
                },
                response_options: options,
                status: PermissionRequestStatus::Pending,
                requested_at_ms: unix_timestamp_ms(),
                expires_at_ms: None,
            }),
            provider_correlation_id: provider_request_id,
            redaction_state: TimelineRedactionState::None,
            session_title: None,
        },
        AcpEvent::ElicitationRequest(request) => ProviderEvent {
            source: vibex_core::TimelineSource::Provider,
            provider_correlation_id: request.provider_request_id.clone(),
            payload: TimelinePayload::ElicitationRequest(request),
            redaction_state: TimelineRedactionState::None,
            session_title: None,
        },
        AcpEvent::Retry {
            kind,
            phase,
            attempt,
            max_attempts,
            delay_ms,
            reason,
            provider_correlation_id,
        } => ProviderEvent {
            source: vibex_core::TimelineSource::Provider,
            payload: TimelinePayload::Retry(AgentRetryPayload {
                kind,
                phase,
                attempt,
                max_attempts,
                delay_ms,
                reason: reason.map(AgentEventRawExtension::bounded_text),
            }),
            provider_correlation_id,
            redaction_state: TimelineRedactionState::None,
            session_title: None,
        },
        AcpEvent::SystemNotice { level, message } => {
            ProviderEvent::provider(TimelinePayload::SystemNotice(SystemNoticePayload {
                level,
                message,
            }))
        }
        AcpEvent::Error {
            code,
            message,
            recoverable,
            provider_correlation_id,
        } => {
            if let Some(retry) = legacy_retry_payload(&code, &message, recoverable) {
                return ProviderEvent {
                    source: vibex_core::TimelineSource::Provider,
                    payload: TimelinePayload::Retry(retry),
                    provider_correlation_id,
                    redaction_state: TimelineRedactionState::None,
                    session_title: None,
                };
            }
            ProviderEvent {
                source: vibex_core::TimelineSource::Provider,
                payload: TimelinePayload::Error(TimelineErrorPayload {
                    code,
                    message,
                    recoverable,
                }),
                provider_correlation_id,
                redaction_state: TimelineRedactionState::None,
                session_title: None,
            }
        }
        AcpEvent::Goal(payload) => ProviderEvent::provider(TimelinePayload::Goal(payload)),
        AcpEvent::Unknown { event_kind } => {
            ProviderEvent::provider(TimelinePayload::SystemNotice(SystemNoticePayload {
                level: SystemNoticeLevel::Warning,
                message: format!("Ignored unsupported ACP event kind: {event_kind}"),
            }))
        }
    }
}

fn legacy_retry_payload(code: &str, message: &str, recoverable: bool) -> Option<AgentRetryPayload> {
    let (kind, phase) = match code {
        "codex_stream_reconnecting" => (RetryKind::StreamReconnect, RetryPhase::Started),
        "opencode_model_api_retrying" => (RetryKind::ModelRequest, RetryPhase::Started),
        "codex_stream_reconnect_exhausted" => (RetryKind::StreamReconnect, RetryPhase::Exhausted),
        "opencode_model_api_retry_exhausted" => (RetryKind::ModelRequest, RetryPhase::Exhausted),
        _ if recoverable && code.ends_with("_retrying") => {
            (RetryKind::Unknown, RetryPhase::Started)
        }
        _ => return None,
    };
    let (attempt, max_attempts) = retry_attempts_from_text(message);
    Some(AgentRetryPayload {
        kind,
        phase,
        attempt,
        max_attempts,
        delay_ms: None,
        reason: (!message.trim().is_empty()).then(|| AgentEventRawExtension::bounded_text(message)),
    })
}

fn retry_attempts_from_text(text: &str) -> (Option<u32>, Option<u32>) {
    let mut candidate = text
        .split(|ch: char| !(ch.is_ascii_digit() || ch == '/'))
        .find(|value| value.contains('/') && value.split_once('/').is_some());
    if candidate.is_none() {
        candidate = text
            .split_whitespace()
            .find(|value| value.contains('/') && value.split_once('/').is_some());
    }
    let Some((attempt, max_attempts)) = candidate.and_then(|value| value.split_once('/')) else {
        return (None, None);
    };
    (
        attempt.parse::<u32>().ok().filter(|value| *value > 0),
        max_attempts
            .trim_matches(|ch: char| !ch.is_ascii_digit())
            .parse::<u32>()
            .ok()
            .filter(|value| *value > 0),
    )
}

pub(crate) fn looks_sensitive(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    lower.contains("api_key")
        || lower.contains("apikey")
        || lower.contains("auth")
        || lower.contains("bearer ")
        || lower.contains("password")
        || lower.contains("private_key")
        || lower.contains("secret")
        || lower.contains("token")
        || lower.starts_with("sk-")
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use async_trait::async_trait;
    use tokio::sync::Mutex;
    use vibex_agent::AgentManager;
    use vibex_core::{
        AcpAdapterId, AgentRuntimeRouteKey, PermissionActionDetail, PermissionRiskCategory,
        ProviderBindingMetadata, ProviderKind, ProviderVersionInfo, TimelinePayload, TransportKind,
    };

    use super::*;

    #[derive(Debug)]
    struct FixtureAcpClient {
        session: AcpSession,
        turn: Mutex<Option<VibexResult<AcpTurn>>>,
        commands: std::sync::Mutex<Option<Vec<AcpRuntimeCommand>>>,
        /// Cleared to model a session that has not (re)announced its catalog.
        commands_live: std::sync::atomic::AtomicBool,
    }

    impl FixtureAcpClient {
        fn new(session: AcpSession, turn: VibexResult<AcpTurn>) -> Self {
            Self {
                session,
                turn: Mutex::new(Some(turn)),
                commands: std::sync::Mutex::new(None),
                commands_live: std::sync::atomic::AtomicBool::new(true),
            }
        }

        fn with_commands(mut self, commands: Vec<AcpRuntimeCommand>) -> Self {
            self.commands = std::sync::Mutex::new(Some(commands));
            self
        }
    }

    #[async_trait]
    impl AcpClient for FixtureAcpClient {
        async fn create_session(
            &self,
            _request: AcpCreateSessionRequest,
        ) -> VibexResult<AcpSession> {
            Ok(self.session.clone())
        }

        async fn resume_session(&self, _binding: ProviderBinding) -> VibexResult<AcpSession> {
            Ok(self.session.clone())
        }

        async fn send_turn(&self, _request: AcpSendTurnRequest) -> VibexResult<AcpTurn> {
            self.turn
                .lock()
                .await
                .take()
                .expect("fixture turn should be consumed once")
        }

        async fn list_session_commands(
            &self,
            _session_id: &VibexSessionId,
        ) -> VibexResult<Option<Vec<AcpRuntimeCommand>>> {
            if !self.commands_live.load(std::sync::atomic::Ordering::SeqCst) {
                return Ok(None);
            }
            Ok(self.commands.lock().unwrap().clone())
        }
    }

    fn claude_discover_request(
        workspace_id: Option<vibex_core::WorkspaceId>,
    ) -> AgentCommandDiscoverRequest {
        AgentCommandDiscoverRequest {
            agent_id: Some(vibex_core::AgentId::parse("claude").unwrap()),
            provider_profile_id: None,
            session_id: Some(VibexSessionId::new()),
            workspace_id,
            trigger: Some(AgentCommandTrigger::Slash),
            query: None,
            limit: None,
        }
    }

    /// A session that has not announced its commands yet (a new one, or one
    /// restored after a restart) gets the list the same Agent advertised for
    /// the same Workspace, so the menu is not empty and a typed `/name` runs
    /// on the first prompt. Another Workspace never sees it: project commands
    /// live in the project.
    #[tokio::test]
    async fn a_session_without_a_live_catalog_reuses_the_last_one_for_its_workspace() {
        let client = Arc::new(
            FixtureAcpClient::new(
                AcpSession::default(),
                Ok(AcpTurn {
                    stop_reason: None,
                    events: Vec::new(),
                    binding_update: None,
                    completed: true,
                }),
            )
            .with_commands(vec![AcpRuntimeCommand {
                name: "release-notes".to_string(),
                description: Some("A project command from .claude/commands".to_string()),
            }]),
        );
        let provider = AcpAgentProvider::new(client.clone());
        let workspace = vibex_core::WorkspaceId::new();
        let other_workspace = vibex_core::WorkspaceId::new();

        let live = provider
            .discover_commands(claude_discover_request(Some(workspace.clone())))
            .await
            .unwrap();
        assert_eq!(live.entries.len(), 1);

        client
            .commands_live
            .store(false, std::sync::atomic::Ordering::SeqCst);
        let cached = provider
            .discover_commands(claude_discover_request(Some(workspace)))
            .await
            .unwrap();
        assert_eq!(cached.entries.len(), 1);
        assert_eq!(
            cached.entries[0].command_name.as_deref(),
            Some("release-notes")
        );
        assert!(cached.diagnostics.iter().any(|diagnostic| {
            diagnostic.key == "catalogSource" && diagnostic.value == "acp-session-runtime-cached"
        }));

        let elsewhere = provider
            .discover_commands(claude_discover_request(Some(other_workspace)))
            .await
            .unwrap();
        assert!(!elsewhere.diagnostics.iter().any(|diagnostic| {
            diagnostic.key == "catalogSource" && diagnostic.value == "acp-session-runtime-cached"
        }));
        assert!(
            !elsewhere
                .entries
                .iter()
                .any(|entry| entry.command_name.as_deref() == Some("release-notes"))
        );
    }

    fn release_notes_client() -> Arc<FixtureAcpClient> {
        Arc::new(
            FixtureAcpClient::new(
                AcpSession::default(),
                Ok(AcpTurn {
                    stop_reason: None,
                    events: Vec::new(),
                    binding_update: None,
                    completed: true,
                }),
            )
            .with_commands(vec![AcpRuntimeCommand {
                name: "release-notes".to_string(),
                description: Some("A project command from .claude/commands".to_string()),
            }]),
        )
    }

    fn is_cached(response: &AgentCommandDiscoverResponse) -> bool {
        response.diagnostics.iter().any(|diagnostic| {
            diagnostic.key == "catalogSource"
                && diagnostic.value == CACHED_SESSION_COMMAND_CATALOG_SOURCE
        })
    }

    /// A session announces its commands during its first turn. The manager
    /// hands the provider that catalog after every turn, so the next new
    /// session of the Agent and Workspace has it, even if nobody opened the
    /// command menu in the first one. Cached entries say they are cached.
    #[tokio::test]
    async fn a_catalog_announced_during_a_turn_is_remembered_and_tagged_cached() {
        let client = release_notes_client();
        let provider = AcpAgentProvider::new(client.clone());
        let workspace = vibex_core::WorkspaceId::new();

        provider
            .remember_live_command_catalog(&claude_discover_request(Some(workspace.clone())))
            .await;

        client
            .commands_live
            .store(false, std::sync::atomic::Ordering::SeqCst);
        let cached = provider
            .discover_commands(claude_discover_request(Some(workspace)))
            .await
            .unwrap();
        assert!(is_cached(&cached));
        assert_eq!(cached.entries.len(), 1);
        assert!(cached.entries[0].metadata.iter().any(|metadata| {
            metadata.key == "catalogSource"
                && metadata.value == CACHED_SESSION_COMMAND_CATALOG_SOURCE
        }));
        assert!(!cached.entries[0].metadata.iter().any(|metadata| {
            metadata.key == "catalogSource" && metadata.value == LIVE_SESSION_COMMAND_CATALOG_SOURCE
        }));
    }

    /// A live session that now announces no commands replaces the older list:
    /// the next session must not be offered commands the Agent dropped.
    #[tokio::test]
    async fn an_empty_live_catalog_drops_the_cached_one() {
        let client = release_notes_client();
        let provider = AcpAgentProvider::new(client.clone());
        let workspace = vibex_core::WorkspaceId::new();
        provider
            .remember_live_command_catalog(&claude_discover_request(Some(workspace.clone())))
            .await;

        *client.commands.lock().unwrap() = Some(Vec::new());
        provider
            .remember_live_command_catalog(&claude_discover_request(Some(workspace.clone())))
            .await;

        client
            .commands_live
            .store(false, std::sync::atomic::Ordering::SeqCst);
        let after = provider
            .discover_commands(claude_discover_request(Some(workspace)))
            .await
            .unwrap();
        assert!(!is_cached(&after));
    }

    /// Without a Workspace there is nothing to key project commands by, so
    /// nothing is cached or served from the cache.
    #[tokio::test]
    async fn a_request_without_a_workspace_neither_fills_nor_reads_the_cache() {
        let client = release_notes_client();
        let provider = AcpAgentProvider::new(client.clone());
        provider
            .discover_commands(claude_discover_request(None))
            .await
            .unwrap();
        provider
            .remember_live_command_catalog(&claude_discover_request(None))
            .await;

        client
            .commands_live
            .store(false, std::sync::atomic::Ordering::SeqCst);
        let after = provider
            .discover_commands(claude_discover_request(None))
            .await
            .unwrap();
        assert!(!is_cached(&after));
        assert!(
            !after
                .entries
                .iter()
                .any(|entry| entry.command_name.as_deref() == Some("release-notes"))
        );
    }

    /// Saving or deleting a Provider Profile drops the catalogs remembered
    /// for it: the Profile may launch another adapter now. Other Profiles keep
    /// theirs.
    #[tokio::test]
    async fn a_profile_change_drops_the_catalogs_cached_for_that_profile() {
        let client = release_notes_client();
        let catalogs = CommandCatalogCache::default();
        let provider =
            AcpAgentProvider::new(client.clone()).with_command_catalogs(catalogs.clone());
        let workspace = vibex_core::WorkspaceId::new();
        let edited = vibex_core::ProviderProfileId::parse("provider_acp_edited").unwrap();
        let untouched = vibex_core::ProviderProfileId::parse("provider_acp_untouched").unwrap();
        let request = |profile: &vibex_core::ProviderProfileId| AgentCommandDiscoverRequest {
            provider_profile_id: Some(profile.clone()),
            ..claude_discover_request(Some(workspace.clone()))
        };
        for profile in [&edited, &untouched] {
            provider
                .remember_live_command_catalog(&request(profile))
                .await;
        }

        catalogs.on_provider_profile_saved(&edited, 1);
        assert!(catalogs.recall(&request(&edited)).is_none());
        assert!(catalogs.recall(&request(&untouched)).is_some());

        catalogs.on_provider_profile_deleted(&untouched);
        assert!(catalogs.recall(&request(&untouched)).is_none());
    }

    /// The static floor describes the ACP protocol, not the emptiest set.
    ///
    /// It is what the runtime answers with when it has no Profile to read — a
    /// route group names none of its own — so clearing a callback flag here
    /// disables something the Agent has already been observed to send. Every
    /// route-group session refused an approval with
    /// `acp_permission_resolution_unsupported` for exactly that reason.
    ///
    /// A capability that genuinely needs negotiation stays off: `model_list`
    /// depends on a Profile's configured models, and no Agent has one until a
    /// Profile states it.
    #[test]
    fn acp_capabilities_state_the_protocol_floor() {
        let capabilities = AcpAgentProvider::capabilities_static();

        assert_eq!(capabilities.kind, ProviderKind::Acp);
        assert!(
            !capabilities.model_list,
            "a model list is a Profile's statement, never a protocol default"
        );
        assert!(
            capabilities.permission_requests,
            "every ACP Agent asks before it runs a command"
        );
        assert!(capabilities.interrupt);
        assert!(capabilities.tool_invocations);
        assert!(capabilities.streaming);
        assert!(capabilities.slash_commands);
        assert!(capabilities.skills);
        assert!(capabilities.elicitation);
        assert_eq!(
            capabilities.version,
            ProviderVersionInfo {
                provider_version: None,
                adapter_version: env!("CARGO_PKG_VERSION").to_string(),
                capability_source: "acp-foundation-static".to_string(),
            }
        );
    }

    #[test]
    fn acp_send_turn_request_debug_omits_prompt_and_runtime_secrets() {
        let session_id = VibexSessionId::new();
        let submission_id = MessageSubmissionId::new();
        let mut binding = test_binding(session_id.clone());
        binding.native.native_session_id = Some("native-secret-id".to_string());
        binding.native.native_resume_token = Some("resume-secret-token".to_string());
        let request = AcpSendTurnRequest {
            session_id,
            message_submission_id: Some(submission_id.clone()),
            required_runtime: Some(SessionRuntimeSelection {
                agent_id: vibex_core::AgentId::parse("opencode").unwrap(),
                auth_source: binding.auth_source.clone(),
                model: vibex_core::RuntimeModelSelection::explicit("model-secret-id"),
                reasoning_effort: Some("high".to_string()),
                mode_id: Some("build".to_string()),
                config_values: Default::default(),
            }),
            text: "prompt-secret-SHOULD-NOT-DEBUG".to_string(),
            attachments: vec![ProviderTurnAttachment {
                label: "secret attachment".to_string(),
                mime_type: Some("text/plain".to_string()),
                uri: Some("file:///private/secret.txt".to_string()),
                local_path: Some(PathBuf::from("/private/secret.txt")),
            }],
            workspace_root: "/private/workspace".to_string(),
            binding,
            runtime_resources: ProviderRuntimeResources::default(),
            execution_identity: Some(ProviderTurnExecutionIdentity {
                binding_id: vibex_core::RuntimeBindingId::new(),
                activation_generation: 7,
                model_id: Some("model-secret-id".to_string()),
            }),
            event_sender: None,
            usage_execution_context: None,
            usage_counter_origin: AgentUsageCounterOrigin::Unknown,
            usage_event_sender: None,
        };

        let debug = format!("{request:?}");
        assert!(!debug.contains("prompt-secret-SHOULD-NOT-DEBUG"));
        assert!(!debug.contains("secret attachment"));
        assert!(!debug.contains("/private/secret.txt"));
        assert!(!debug.contains("/private/workspace"));
        assert!(!debug.contains("native-secret-id"));
        assert!(!debug.contains("resume-secret-token"));
        assert!(!debug.contains("model-secret-id"));
        assert!(!debug.contains(submission_id.as_str()));
        assert!(debug.contains("has_message_submission_id: true"));
        assert!(debug.contains("has_required_runtime: true"));
        assert!(debug.contains("attachment_count: 1"));
    }

    #[tokio::test]
    async fn discovers_opencode_acp_static_provider_commands() {
        let provider = AcpAgentProvider::new(Arc::new(FixtureAcpClient::new(
            AcpSession::default(),
            Ok(AcpTurn {
                stop_reason: None,
                events: Vec::new(),
                binding_update: None,
                completed: true,
            }),
        )));
        let response = provider
            .discover_commands(AgentCommandDiscoverRequest {
                agent_id: Some(vibex_core::AgentId::parse("opencode").unwrap()),
                provider_profile_id: None,
                session_id: None,
                workspace_id: None,
                trigger: Some(AgentCommandTrigger::Slash),
                query: None,
                limit: None,
            })
            .await
            .unwrap();

        assert!(provider.capabilities().slash_commands);
        assert!(response.entries.iter().any(|entry| {
            entry.source_kind == AgentCommandSourceKind::Provider
                && entry.label == "/status"
                && entry.command_name.as_deref() == Some("status")
        }));
        assert!(
            response
                .entries
                .iter()
                .any(|entry| entry.label == "/share" && entry.insertion_text == "/share ")
        );
    }

    #[tokio::test]
    async fn discovers_opencode_commands_for_opencode_profile() {
        let db_path = temp_db_path("commands-opencode-profile");
        let service = ProviderConfigService::new(db_path.clone());
        let profile = service
            .create_acp_profile(AcpProviderProfileCreateRequest {
                agent_id: None,
                display_name: "OpenCode ACP".to_string(),
                account_alias: Some("local opencode".to_string()),
                preset_id: Some(OPENCODE_PRESET_ID.to_string()),
                config: None,
            })
            .unwrap();
        let provider = AcpAgentProvider::with_config_service(
            Arc::new(FixtureAcpClient::new(
                AcpSession::default(),
                Ok(AcpTurn {
                    stop_reason: None,
                    events: Vec::new(),
                    binding_update: None,
                    completed: true,
                }),
            )),
            service,
        );

        let response = provider
            .discover_commands(AgentCommandDiscoverRequest {
                agent_id: Some(profile.agent_id.clone()),
                provider_profile_id: Some(profile.id.clone()),
                session_id: None,
                workspace_id: None,
                trigger: Some(AgentCommandTrigger::Slash),
                query: None,
                limit: None,
            })
            .await
            .unwrap();

        assert!(provider.capabilities_for_profile(Some(&profile.id)).skills);
        assert!(response.entries.iter().any(|entry| {
            entry.source_kind == AgentCommandSourceKind::Provider
                && entry.label == "/status"
                && entry.command_name.as_deref() == Some("status")
        }));

        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn discovers_codex_commands_before_a_session_exists() {
        let db_path = temp_db_path("commands-codex-profile");
        let service = ProviderConfigService::new(db_path.clone());
        let profile = service
            .create_acp_profile(AcpProviderProfileCreateRequest {
                agent_id: Some(vibex_core::AgentId::parse(registry::CODEX_AGENT_ID).unwrap()),
                display_name: "Codex ACP".to_string(),
                account_alias: None,
                preset_id: None,
                config: Some(AcpProviderConfig {
                    command: "node".to_string(),
                    args: vec![format!(
                        "/managed/acp-adapters/{}/{}/node_modules/@agentclientprotocol/codex-acp/dist/index.js",
                        registry::CODEX_ADAPTER_ID,
                        registry::CODEX_ADAPTER_VERSION
                    )],
                    env: Vec::new(),
                    cwd_template: Some("{workspaceRoot}".to_string()),
                    process_strategy: vibex_core::AcpProcessStrategy::default(),
                    terminal_tools: false,
                    terminal_auth: false,
                    models: Vec::new(),
                    modes: Vec::new(),
                    features: vec!["slash_commands".to_string()],
                    disabled_tools: Vec::new(),
                }),
            })
            .unwrap();
        let provider = Arc::new(AcpAgentProvider::with_config_service(
            Arc::new(FixtureAcpClient::new(
                AcpSession::default(),
                Ok(AcpTurn {
                    stop_reason: None,
                    events: Vec::new(),
                    binding_update: None,
                    completed: true,
                }),
            )),
            service,
        ));
        let mut manager = AgentManager::new(&db_path).unwrap();
        manager
            .register_runtime(
                AgentRuntimeRouteKey {
                    agent_id: profile.agent_id.clone(),
                    transport_kind: TransportKind::Acp,
                    adapter_id: AcpAdapterId::parse(registry::CODEX_ADAPTER_ID).unwrap(),
                },
                provider,
            )
            .unwrap();

        let response = manager
            .discover_commands(AgentCommandDiscoverRequest {
                agent_id: Some(profile.agent_id.clone()),
                provider_profile_id: Some(profile.id.clone()),
                session_id: None,
                workspace_id: None,
                trigger: Some(AgentCommandTrigger::Slash),
                query: Some(String::new()),
                limit: Some(10),
            })
            .await
            .unwrap();

        assert_eq!(
            response
                .entries
                .iter()
                .map(|entry| entry.label.as_str())
                .collect::<Vec<_>>(),
            vec![
                "/compact",
                "/goal",
                "/logout",
                "/mcp",
                "/plan",
                "/review",
                "/review-branch",
                "/review-commit",
                "/skills",
                "/status",
            ]
        );
        assert!(response.entries.iter().any(|entry| {
            entry.label == "/status"
                && entry.insertion_text == "/status "
                && entry.command_name.as_deref() == Some("status")
        }));
        assert!(response.entries.iter().any(|entry| {
            entry.label == "/review-commit"
                && entry.execution_behavior == AgentCommandExecutionBehavior::ProviderCommand
        }));
        assert!(response.diagnostics.iter().any(|diagnostic| {
            diagnostic.key == "catalogSource" && diagnostic.value == "codex-acp-pinned-adapter"
        }));

        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn live_acp_commands_override_the_codex_pre_session_catalog() {
        let provider = AcpAgentProvider::new(Arc::new(
            FixtureAcpClient::new(
                AcpSession::default(),
                Ok(AcpTurn {
                    stop_reason: None,
                    events: Vec::new(),
                    binding_update: None,
                    completed: true,
                }),
            )
            .with_commands(vec![AcpRuntimeCommand {
                name: "runtime-only".to_string(),
                description: Some("Announced by the active ACP session.".to_string()),
            }]),
        ));

        let response = provider
            .discover_commands(AgentCommandDiscoverRequest {
                agent_id: Some(vibex_core::AgentId::parse(registry::CODEX_AGENT_ID).unwrap()),
                provider_profile_id: None,
                session_id: Some(VibexSessionId::new()),
                workspace_id: None,
                trigger: Some(AgentCommandTrigger::Slash),
                query: None,
                limit: None,
            })
            .await
            .unwrap();

        assert_eq!(response.entries.len(), 1);
        assert_eq!(response.entries[0].label, "/runtime-only");
        assert!(
            !response
                .entries
                .iter()
                .any(|entry| entry.label == "/status")
        );
        assert!(response.diagnostics.iter().any(|diagnostic| {
            diagnostic.key == "catalogSource" && diagnostic.value == "acp-session-runtime"
        }));
    }

    #[tokio::test]
    async fn session_without_an_announced_catalog_keeps_the_codex_pre_session_catalog() {
        // `FixtureAcpClient` answers `Ok(None)`: the Agent is attached but never
        // published a catalog, so discovery must not treat that as an
        // authoritative empty one.
        let provider = AcpAgentProvider::new(Arc::new(FixtureAcpClient::new(
            AcpSession::default(),
            Ok(AcpTurn {
                stop_reason: None,
                events: Vec::new(),
                binding_update: None,
                completed: true,
            }),
        )));

        let response = provider
            .discover_commands(AgentCommandDiscoverRequest {
                agent_id: Some(vibex_core::AgentId::parse(registry::CODEX_AGENT_ID).unwrap()),
                provider_profile_id: None,
                session_id: Some(VibexSessionId::new()),
                workspace_id: None,
                trigger: Some(AgentCommandTrigger::Slash),
                query: None,
                limit: None,
            })
            .await
            .unwrap();

        assert!(
            response
                .entries
                .iter()
                .any(|entry| entry.label == "/status")
        );
        assert!(response.diagnostics.iter().any(|diagnostic| {
            diagnostic.key == "catalogSource" && diagnostic.value == "codex-acp-pinned-adapter"
        }));
    }

    #[tokio::test]
    async fn empty_live_acp_catalog_suppresses_the_codex_pre_session_catalog() {
        let provider = AcpAgentProvider::new(Arc::new(
            FixtureAcpClient::new(
                AcpSession::default(),
                Ok(AcpTurn {
                    stop_reason: None,
                    events: Vec::new(),
                    binding_update: None,
                    completed: true,
                }),
            )
            .with_commands(Vec::new()),
        ));

        let response = provider
            .discover_commands(AgentCommandDiscoverRequest {
                agent_id: Some(vibex_core::AgentId::parse(registry::CODEX_AGENT_ID).unwrap()),
                provider_profile_id: None,
                session_id: Some(VibexSessionId::new()),
                workspace_id: None,
                trigger: Some(AgentCommandTrigger::Slash),
                query: None,
                limit: None,
            })
            .await
            .unwrap();

        assert!(response.entries.is_empty());
        assert!(response.diagnostics.iter().any(|diagnostic| {
            diagnostic.key == "catalogSource" && diagnostic.value == "acp-session-runtime"
        }));
    }

    #[tokio::test]
    async fn skips_static_commands_for_generic_codex_acp_profile() {
        let db_path = temp_db_path("commands-generic-profile");
        let service = ProviderConfigService::new(db_path.clone());
        let profile = service
            .create_acp_profile(AcpProviderProfileCreateRequest {
                agent_id: Some(vibex_core::AgentId::parse(registry::CODEX_AGENT_ID).unwrap()),
                display_name: "Generic ACP".to_string(),
                account_alias: None,
                preset_id: None,
                config: Some(AcpProviderConfig {
                    command: "/usr/bin/custom-acp".to_string(),
                    args: vec!["acp".to_string()],
                    env: Vec::new(),
                    cwd_template: Some("{workspaceRoot}".to_string()),
                    process_strategy: vibex_core::AcpProcessStrategy::default(),
                    terminal_tools: false,
                    terminal_auth: false,
                    models: vec!["generic".to_string()],
                    modes: vec!["default".to_string()],
                    features: vec!["slash_commands".to_string(), "skills".to_string()],
                    disabled_tools: Vec::new(),
                }),
            })
            .unwrap();
        let provider = AcpAgentProvider::with_config_service(
            Arc::new(FixtureAcpClient::new(
                AcpSession::default(),
                Ok(AcpTurn {
                    stop_reason: None,
                    events: Vec::new(),
                    binding_update: None,
                    completed: true,
                }),
            )),
            service,
        );

        let response = provider
            .discover_commands(AgentCommandDiscoverRequest {
                agent_id: Some(profile.agent_id.clone()),
                provider_profile_id: Some(profile.id.clone()),
                session_id: None,
                workspace_id: None,
                trigger: Some(AgentCommandTrigger::Slash),
                query: None,
                limit: None,
            })
            .await
            .unwrap();

        let capabilities = provider.capabilities_for_profile(Some(&profile.id));
        assert!(capabilities.slash_commands);
        assert!(capabilities.skills);
        assert!(response.entries.is_empty());
        assert!(response.diagnostics.iter().any(|diagnostic| {
            diagnostic.key == "catalogSource" && diagnostic.value == "unsupported-acp-profile"
        }));

        cleanup_db(db_path);
    }

    /// A route group resolves to its launching Profile for capabilities.
    ///
    /// A route names no Profile of its own, so `capabilities_for_profile`
    /// answered the conservative static set — every callback flag cleared — and
    /// approving a permission was refused with
    /// `acp_permission_resolution_unsupported` on every route-group session.
    /// One Agent looked singled out only because it was the one being tested.
    #[tokio::test]
    async fn a_route_group_resolves_its_launching_profile_for_capabilities() {
        let db_path = temp_db_path("route-capabilities");
        let service = ProviderConfigService::new(db_path.clone());
        let agent_id = vibex_core::AgentId::parse(registry::CODEX_AGENT_ID).unwrap();
        let profile = service
            .create_acp_profile(AcpProviderProfileCreateRequest {
                agent_id: Some(agent_id.clone()),
                display_name: "Permissioned ACP".to_string(),
                account_alias: None,
                preset_id: None,
                config: Some(AcpProviderConfig {
                    command: "/usr/bin/custom-acp".to_string(),
                    args: Vec::new(),
                    env: Vec::new(),
                    cwd_template: Some("{workspaceRoot}".to_string()),
                    process_strategy: vibex_core::AcpProcessStrategy::default(),
                    terminal_tools: false,
                    terminal_auth: false,
                    models: vec!["mock/model-1".to_string()],
                    modes: vec!["default".to_string()],
                    features: vec!["permission_requests".to_string()],
                    disabled_tools: Vec::new(),
                }),
            })
            .unwrap();
        let provider = AcpAgentProvider::with_config_service(
            Arc::new(FixtureAcpClient::new(
                AcpSession::default(),
                Ok(AcpTurn {
                    stop_reason: None,
                    events: Vec::new(),
                    binding_update: None,
                    completed: true,
                }),
            )),
            service,
        );

        // The Profile id alone already answered correctly; this is the case the
        // session actually holds.
        assert!(
            provider
                .capabilities_for_profile(Some(&profile.id))
                .permission_requests,
            "the fixture must advertise the capability"
        );

        // A route resolves to the same Profile, so the answer must not fall
        // back to the static set that has every callback flag cleared.
        let route = vibex_core::ModelRouteId::parse("model_route_route_capabilities").unwrap();
        let capabilities = provider.capabilities_for_auth_source(
            Some(&agent_id),
            &vibex_core::RuntimeAuthSource::ModelRoute {
                model_route_id: route,
            },
        );
        // The route has no row in this database, so the resolution falls back —
        // but it must fall back to a set that still allows the callback, not to
        // one that refuses it. The live ACP negotiation is the real authority.
        assert!(
            capabilities.permission_requests,
            "an unresolvable route must not report the capability as absent"
        );

        cleanup_db(db_path);
    }

    #[test]
    fn detects_the_deepseek_harness_bridge_in_both_launch_spellings() {
        let mut config = AcpProviderConfig {
            command: "npx".to_string(),
            args: vec![
                "-y".to_string(),
                "@openma/deepseek-harness-acp@0.4.33".to_string(),
            ],
            env: Vec::new(),
            cwd_template: Some("{workspaceRoot}".to_string()),
            process_strategy: vibex_core::AcpProcessStrategy::default(),
            terminal_tools: false,
            terminal_auth: false,
            models: Vec::new(),
            modes: Vec::new(),
            features: vec!["slash_commands".to_string()],
            disabled_tools: Vec::new(),
        };
        assert!(acp_config_supports_deepseek_harness_commands(&config));

        config.command = "/usr/bin/node".to_string();
        config.args = vec![
            "/home/dev/.vibex/acp-agents/agents/deepseek-harness/0.4.33-cb92ecb5d865/node_modules/@openma/deepseek-harness-acp/dist/bin.js".to_string(),
        ];
        assert!(acp_config_supports_deepseek_harness_commands(&config));

        // The pinned catalog is gated on the profile still advertising slash
        // commands, exactly like the Codex and OpenCode catalogs.
        config.features.clear();
        assert!(!acp_config_supports_deepseek_harness_commands(&config));
    }

    #[tokio::test]
    async fn discovers_deepseek_harness_commands_before_a_session_exists() {
        let db_path = temp_db_path("commands-deepseek-harness-profile");
        let service = ProviderConfigService::new(db_path.clone());
        let profile = service
            .create_acp_profile(AcpProviderProfileCreateRequest {
                agent_id: Some(vibex_core::AgentId::parse("deepseek-harness").unwrap()),
                display_name: "DeepSeek Harness ACP".to_string(),
                account_alias: None,
                preset_id: None,
                config: Some(AcpProviderConfig {
                    command: "/usr/bin/node".to_string(),
                    args: vec![
                        "/home/dev/.vibex/acp-agents/agents/deepseek-harness/0.4.33-cb92ecb5d865/node_modules/@openma/deepseek-harness-acp/dist/bin.js".to_string(),
                    ],
                    env: Vec::new(),
                    cwd_template: Some("{workspaceRoot}".to_string()),
                    process_strategy: vibex_core::AcpProcessStrategy::default(),
                    terminal_tools: false,
                    terminal_auth: false,
                    models: Vec::new(),
                    modes: Vec::new(),
                    features: vec!["slash_commands".to_string()],
                    disabled_tools: Vec::new(),
                }),
            })
            .unwrap();
        let provider = AcpAgentProvider::with_config_service(
            Arc::new(FixtureAcpClient::new(
                AcpSession::default(),
                Ok(AcpTurn {
                    stop_reason: None,
                    events: Vec::new(),
                    binding_update: None,
                    completed: true,
                }),
            )),
            service,
        );

        let response = provider
            .discover_commands(AgentCommandDiscoverRequest {
                agent_id: Some(profile.agent_id.clone()),
                provider_profile_id: Some(profile.id.clone()),
                session_id: None,
                workspace_id: None,
                trigger: Some(AgentCommandTrigger::Slash),
                query: None,
                limit: None,
            })
            .await
            .unwrap();

        assert!(response.entries.iter().any(|entry| {
            entry.source_kind == AgentCommandSourceKind::Provider
                && entry.label == "/status"
                && entry.command_name.as_deref() == Some("status")
        }));
        for expected in [
            "/model",
            "/compact",
            "/goal",
            "/permission",
            "/plan",
            "/feedback",
        ] {
            assert!(
                response.entries.iter().any(|entry| entry.label == expected),
                "pre-session DeepSeek Harness catalog is missing {expected}"
            );
        }
        assert!(response.diagnostics.iter().any(|diagnostic| {
            diagnostic.key == "catalogSource" && diagnostic.value == "deepseek-harness-static"
        }));

        cleanup_db(db_path);
    }

    #[test]
    fn detects_the_antigravity_server_in_catalog_and_managed_launch_spellings() {
        let mut config = AcpProviderConfig {
            command: "agy_acp_server".to_string(),
            args: Vec::new(),
            env: Vec::new(),
            cwd_template: Some("{workspaceRoot}".to_string()),
            process_strategy: vibex_core::AcpProcessStrategy::default(),
            terminal_tools: true,
            terminal_auth: false,
            models: Vec::new(),
            modes: Vec::new(),
            features: vec!["slash_commands".to_string()],
            disabled_tools: Vec::new(),
        };
        assert!(acp_config_supports_antigravity_commands(&config));

        config.command =
            "/home/dev/.vibex/acp-agents/agents/antigravity/1.5.2-fb5e673c7e09/agy_acp_server.par"
                .to_string();
        config.args = vec!["--uid=".to_string()];
        assert!(acp_config_supports_antigravity_commands(&config));

        config.command = "antigravity-acp".to_string();
        config.args.clear();
        assert!(acp_config_supports_antigravity_commands(&config));

        config.command =
            "/home/dev/.vibex/acp-agents/agents/antigravity/1.5.32-69eb0499cb51/antigravity"
                .to_string();
        config.args = vec!["acp".to_string()];
        assert!(acp_config_supports_antigravity_commands(&config));

        config.command = "/usr/bin/agy".to_string();
        config.args = vec!["acp".to_string()];
        assert!(acp_config_supports_antigravity_commands(&config));

        config.command = "/usr/bin/opencode".to_string();
        config.args = vec!["acp".to_string()];
        assert!(!acp_config_supports_antigravity_commands(&config));

        config.command = "/usr/bin/custom-acp".to_string();
        config.args.clear();
        assert!(!acp_config_supports_antigravity_commands(&config));

        config.command = "agy_acp_server".to_string();
        config.features.clear();
        assert!(!acp_config_supports_antigravity_commands(&config));
    }

    #[tokio::test]
    async fn discovers_antigravity_commands_for_new_and_inactive_agent_account_sessions() {
        let db_path = temp_db_path("commands-antigravity-agent-account");
        let service = ProviderConfigService::new(db_path.clone());
        let provider = Arc::new(AcpAgentProvider::with_config_service(
            Arc::new(FixtureAcpClient::new(
                AcpSession::default(),
                Ok(AcpTurn {
                    stop_reason: None,
                    events: Vec::new(),
                    binding_update: None,
                    completed: true,
                }),
            )),
            service,
        ));
        let antigravity = vibex_core::AgentId::parse(ANTIGRAVITY_AGENT_ID).unwrap();
        let mut manager = AgentManager::new(&db_path).unwrap();
        manager
            .register_runtime(
                AgentRuntimeRouteKey {
                    agent_id: antigravity.clone(),
                    transport_kind: TransportKind::Acp,
                    adapter_id: AcpAdapterId::parse("antigravity-acp").unwrap(),
                },
                provider.clone(),
            )
            .unwrap();

        // New session with no Provider Profile configured (Agent Account only).
        let new_session_response = manager
            .discover_commands(AgentCommandDiscoverRequest {
                agent_id: Some(antigravity.clone()),
                provider_profile_id: None,
                session_id: None,
                workspace_id: None,
                trigger: Some(AgentCommandTrigger::Slash),
                query: Some(String::new()),
                limit: Some(10),
            })
            .await
            .unwrap();

        assert_eq!(
            new_session_response
                .entries
                .iter()
                .map(|entry| entry.label.as_str())
                .collect::<Vec<_>>(),
            vec!["/logout", "/plan", "/usage"]
        );
        assert!(new_session_response.diagnostics.iter().any(|diagnostic| {
            diagnostic.key == "catalogSource" && diagnostic.value == "antigravity-acp-static"
        }));

        // Inactive Agent-account session (session_id present, no live attachment,
        // provider_profile_id is None while config_service is Some).
        let inactive_response = provider
            .discover_commands(AgentCommandDiscoverRequest {
                agent_id: Some(antigravity),
                provider_profile_id: None,
                session_id: Some(VibexSessionId::new()),
                workspace_id: None,
                trigger: Some(AgentCommandTrigger::Slash),
                query: None,
                limit: None,
            })
            .await
            .unwrap();

        for expected in ["/plan", "/logout", "/usage"] {
            assert!(
                inactive_response
                    .entries
                    .iter()
                    .any(|entry| entry.label == expected
                        && entry.source_kind == AgentCommandSourceKind::Provider
                        && entry.execution_behavior
                            == AgentCommandExecutionBehavior::ProviderCommand),
                "inactive Antigravity catalog is missing {expected}"
            );
        }
        assert!(inactive_response.diagnostics.iter().any(|diagnostic| {
            diagnostic.key == "catalogSource" && diagnostic.value == "antigravity-acp-static"
        }));

        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn discovers_antigravity_commands_for_profile_and_skips_generic_profile() {
        let db_path = temp_db_path("commands-antigravity-profile");
        let service = ProviderConfigService::new(db_path.clone());
        let antigravity = vibex_core::AgentId::parse(ANTIGRAVITY_AGENT_ID).unwrap();
        let managed_profile = service
            .create_acp_profile(AcpProviderProfileCreateRequest {
                agent_id: Some(antigravity.clone()),
                display_name: "Antigravity ACP".to_string(),
                account_alias: None,
                preset_id: None,
                config: Some(AcpProviderConfig {
                    command: "/home/dev/.vibex/acp-agents/agents/antigravity/1.5.2-fb5e673c7e09/agy_acp_server.par".to_string(),
                    args: vec!["--uid=".to_string()],
                    env: Vec::new(),
                    cwd_template: Some("{workspaceRoot}".to_string()),
                    process_strategy: vibex_core::AcpProcessStrategy::default(),
                    terminal_tools: true,
                    terminal_auth: false,
                    models: Vec::new(),
                    modes: Vec::new(),
                    features: vec!["slash_commands".to_string()],
                    disabled_tools: Vec::new(),
                }),
            })
            .unwrap();
        let generic_profile = service
            .create_acp_profile(AcpProviderProfileCreateRequest {
                agent_id: Some(antigravity.clone()),
                display_name: "Generic Antigravity ACP".to_string(),
                account_alias: None,
                preset_id: None,
                config: Some(AcpProviderConfig {
                    command: "/usr/bin/custom-acp".to_string(),
                    args: vec!["acp".to_string()],
                    env: Vec::new(),
                    cwd_template: Some("{workspaceRoot}".to_string()),
                    process_strategy: vibex_core::AcpProcessStrategy::default(),
                    terminal_tools: false,
                    terminal_auth: false,
                    models: Vec::new(),
                    modes: Vec::new(),
                    features: vec!["slash_commands".to_string()],
                    disabled_tools: Vec::new(),
                }),
            })
            .unwrap();
        let provider = AcpAgentProvider::with_config_service(
            Arc::new(FixtureAcpClient::new(
                AcpSession::default(),
                Ok(AcpTurn {
                    stop_reason: None,
                    events: Vec::new(),
                    binding_update: None,
                    completed: true,
                }),
            )),
            service,
        );

        let managed_response = provider
            .discover_commands(AgentCommandDiscoverRequest {
                agent_id: Some(antigravity.clone()),
                provider_profile_id: Some(managed_profile.id.clone()),
                session_id: None,
                workspace_id: None,
                trigger: Some(AgentCommandTrigger::Slash),
                query: None,
                limit: None,
            })
            .await
            .unwrap();
        assert_eq!(managed_response.entries.len(), 3);
        assert!(managed_response.diagnostics.iter().any(|diagnostic| {
            diagnostic.key == "catalogSource" && diagnostic.value == "antigravity-acp-static"
        }));

        let generic_response = provider
            .discover_commands(AgentCommandDiscoverRequest {
                agent_id: Some(antigravity),
                provider_profile_id: Some(generic_profile.id.clone()),
                session_id: None,
                workspace_id: None,
                trigger: Some(AgentCommandTrigger::Slash),
                query: None,
                limit: None,
            })
            .await
            .unwrap();
        assert!(generic_response.entries.is_empty());
        assert!(generic_response.diagnostics.iter().any(|diagnostic| {
            diagnostic.key == "catalogSource" && diagnostic.value == "unsupported-acp-profile"
        }));

        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn live_acp_commands_override_the_antigravity_static_catalog() {
        let antigravity = vibex_core::AgentId::parse(ANTIGRAVITY_AGENT_ID).unwrap();
        let provider = AcpAgentProvider::new(Arc::new(
            FixtureAcpClient::new(
                AcpSession::default(),
                Ok(AcpTurn {
                    stop_reason: None,
                    events: Vec::new(),
                    binding_update: None,
                    completed: true,
                }),
            )
            .with_commands(vec![AcpRuntimeCommand {
                name: "runtime-only".to_string(),
                description: Some("Announced by the active Antigravity session.".to_string()),
            }]),
        ));

        let live_response = provider
            .discover_commands(AgentCommandDiscoverRequest {
                agent_id: Some(antigravity.clone()),
                provider_profile_id: None,
                session_id: Some(VibexSessionId::new()),
                workspace_id: None,
                trigger: Some(AgentCommandTrigger::Slash),
                query: None,
                limit: None,
            })
            .await
            .unwrap();
        assert_eq!(live_response.entries.len(), 1);
        assert_eq!(live_response.entries[0].label, "/runtime-only");
        assert!(live_response.diagnostics.iter().any(|diagnostic| {
            diagnostic.key == "catalogSource" && diagnostic.value == "acp-session-runtime"
        }));

        let empty_live_provider = AcpAgentProvider::new(Arc::new(
            FixtureAcpClient::new(
                AcpSession::default(),
                Ok(AcpTurn {
                    stop_reason: None,
                    events: Vec::new(),
                    binding_update: None,
                    completed: true,
                }),
            )
            .with_commands(Vec::new()),
        ));
        let empty_response = empty_live_provider
            .discover_commands(AgentCommandDiscoverRequest {
                agent_id: Some(antigravity),
                provider_profile_id: None,
                session_id: Some(VibexSessionId::new()),
                workspace_id: None,
                trigger: Some(AgentCommandTrigger::Slash),
                query: None,
                limit: None,
            })
            .await
            .unwrap();
        assert!(empty_response.entries.is_empty());
        assert!(empty_response.diagnostics.iter().any(|diagnostic| {
            diagnostic.key == "catalogSource" && diagnostic.value == "acp-session-runtime"
        }));
    }

    #[test]
    fn smoke_config_redacts_env_values() {
        let config = AcpProviderConfig {
            command: "/usr/bin/opencode".to_string(),
            args: vec!["acp".to_string()],
            env: vec![vibex_core::AcpProviderEnvReference {
                key: "OPENCODE_AUTH_TOKEN".to_string(),
                source: AcpProviderEnvSource::Literal,
                value: Some("secret-token-value".to_string()),
                secret_lookup_key: Some("secret/backend/key".to_string()),
                redacted_hint: "configured".to_string(),
            }],
            cwd_template: Some("{workspaceRoot}".to_string()),
            process_strategy: vibex_core::AcpProcessStrategy::default(),
            terminal_tools: false,
            terminal_auth: false,
            models: vec!["opencode-default".to_string()],
            modes: vec!["default".to_string()],
            features: vec!["agent_messages".to_string()],
            disabled_tools: Vec::new(),
        };

        let redacted = RedactedAcpProviderConfig::from_config(&config);
        let json = serde_json::to_string(&redacted).unwrap();

        assert!(json.contains("OPENCODE_AUTH_TOKEN"));
        assert!(!json.contains("secret-token-value"));
        assert!(!json.contains("secret/backend/key"));
        assert!(!redacted.env[0].value_stored);
        assert!(!redacted.env[0].secret_lookup_key_stored);
    }

    #[test]
    fn opencode_runtime_config_uses_typed_acp_profile() {
        let config = AcpProviderConfig {
            command: "/usr/bin/opencode".to_string(),
            args: vec!["acp".to_string()],
            env: Vec::new(),
            cwd_template: Some("{workspaceRoot}".to_string()),
            process_strategy: vibex_core::AcpProcessStrategy::default(),
            terminal_tools: false,
            terminal_auth: false,
            models: vec!["opencode-default".to_string()],
            modes: vec!["default".to_string()],
            features: vec![
                "agent_messages".to_string(),
                "tool_calls".to_string(),
                "permission_requests".to_string(),
                "slash_commands".to_string(),
                "skills".to_string(),
            ],
            disabled_tools: Vec::new(),
        };

        let runtime = OpenCodeAcpRuntimeConfig::from_acp_config(&config).unwrap();

        assert_eq!(runtime.command, PathBuf::from("/usr/bin/opencode"));
        assert_eq!(runtime.args, vec!["acp"]);
        assert_eq!(runtime.cwd_template.as_deref(), Some("{workspaceRoot}"));
        assert_eq!(runtime.model.as_deref(), Some("opencode-default"));
        assert_eq!(runtime.mode.as_deref(), Some("default"));
        assert!(runtime.features.contains(&"agent_messages".to_string()));
        assert!(runtime.features.contains(&"slash_commands".to_string()));
        assert!(runtime.features.contains(&"skills".to_string()));
    }

    #[test]
    fn opencode_runtime_rejects_non_acp_args() {
        let config = AcpProviderConfig {
            command: "/usr/bin/opencode".to_string(),
            args: vec!["serve".to_string()],
            env: Vec::new(),
            cwd_template: Some("{workspaceRoot}".to_string()),
            process_strategy: vibex_core::AcpProcessStrategy::default(),
            terminal_tools: false,
            terminal_auth: false,
            models: vec!["opencode-default".to_string()],
            modes: vec!["default".to_string()],
            features: Vec::new(),
            disabled_tools: Vec::new(),
        };

        let err = OpenCodeAcpRuntimeConfig::from_acp_config(&config).unwrap_err();

        assert_eq!(err.code, "acp_opencode_args_missing_acp");
    }

    #[test]
    fn opencode_runtime_args_preserve_typed_stdio_command() {
        let runtime = OpenCodeAcpRuntimeConfig {
            command: PathBuf::from("/usr/bin/opencode"),
            args: vec!["acp".to_string()],
            cwd_template: Some("{workspaceRoot}".to_string()),
            model: Some("opencode-default".to_string()),
            mode: Some("default".to_string()),
            features: Vec::new(),
        };

        let args = runtime.stdio_args();

        assert_eq!(args, vec!["acp"]);
        assert!(!args.iter().any(|arg| arg == "--port"));
        assert!(!args.iter().any(|arg| arg == "--hostname"));
    }

    #[test]
    fn display_args_summary_preserves_secret_like_values() {
        let summary = display_args_summary(&[
            "acp".to_string(),
            "--token".to_string(),
            "plain-secret-value".to_string(),
            "--mode".to_string(),
            "safe".to_string(),
        ]);

        assert_eq!(summary, "acp --token plain-secret-value --mode safe");
    }

    #[test]
    fn session_content_preserves_security_vocabulary_and_credentials() {
        for summary in [
            "Read file '/workspace/src/authentication.rs'",
            "Search for 'token_usage' in registry.rs",
            "Run cargo test secret_store",
            "Inspect password policy",
            r#"{"path":"/workspace/src/auth.rs","query":"supports_logout"}"#,
            "OPENAI_API_KEY=sk-sensitive-value",
            "curl --token private-value",
            "Authorization: Bearer private-value",
            r#"{"token":"private-value","path":"src/lib.rs"}"#,
            "-----BEGIN PRIVATE KEY----- private material",
        ] {
            assert_eq!(bounded_session_content(summary), summary);
        }
    }

    #[test]
    fn session_content_remains_bounded() {
        let summary = "x".repeat(301);
        let bounded = bounded_session_content(&summary);
        assert_eq!(
            bounded.chars().take(300).collect::<String>(),
            "x".repeat(300)
        );
        assert!(bounded.ends_with("...(truncated)"));
    }

    #[test]
    fn session_update_chunks_map_to_prompt_result() {
        let mut result = OpenCodeAcpPromptResult::default();
        collect_session_update(
            &mut result,
            Some(&json!({
                "sessionId": "session-1",
                "update": {
                    "sessionUpdate": "agent_thought_chunk",
                    "content": { "type": "text", "text": "thinking" }
                }
            })),
        );
        collect_session_update(
            &mut result,
            Some(&json!({
                "sessionId": "session-1",
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": { "type": "text", "text": "answer" }
                }
            })),
        );
        collect_session_update(
            &mut result,
            Some(&json!({
                "sessionId": "session-1",
                "update": {
                    "sessionUpdate": "usage_update",
                    "used": 1
                }
            })),
        );

        assert_eq!(result.reasoning_text, "thinking");
        assert_eq!(result.assistant_text, "answer");
    }

    #[test]
    fn opencode_permission_request_summary_maps_tool_payload() {
        let summary = summarize_opencode_permission_request(&json!({
            "jsonrpc": "2.0",
            "id": 42,
            "method": "session/request_permission",
            "params": {
                "toolCall": {
                    "toolCallId": "tool-1",
                    "title": "Run shell command",
                    "kind": "bash"
                },
                "options": [
                    { "kind": "allow_once" },
                    { "kind": "reject_once" }
                ]
            }
        }));

        assert_eq!(summary.provider_request_id.as_deref(), Some("42"));
        assert_eq!(summary.risk_category, PermissionRiskCategory::Command);
        assert_eq!(summary.title, "Run shell command");
        assert!(
            summary
                .details
                .iter()
                .any(|detail| { detail.label == "toolCallId" && detail.value == "tool-1" })
        );
        assert!(
            summary
                .details
                .iter()
                .any(|detail| { detail.label == "optionCount" && detail.value == "2" })
        );
    }

    #[test]
    fn opencode_permission_request_summary_preserves_secret_like_values() {
        let summary = summarize_opencode_permission_request(&json!({
            "jsonrpc": "2.0",
            "id": "sk-secret-request-id",
            "method": "session/request_permission",
            "params": {
                "toolCall": {
                    "toolCallId": "token-tool-call",
                    "title": "Run command with sk-secret-token",
                    "kind": "bash"
                },
                "options": [
                    { "kind": "allow_once" }
                ]
            }
        }));
        let serialized = format!("{summary:?}");

        assert_eq!(
            summary.provider_request_id.as_deref(),
            Some("sk-secret-request-id")
        );
        assert_eq!(summary.title, "Run command with sk-secret-token");
        assert!(serialized.contains("sk-secret"));
        assert!(serialized.contains("token-tool-call"));
    }

    #[test]
    fn session_config_snapshot_extracts_model_config_options() {
        let snapshot = extract_session_config_snapshot(&json!({
            "sessionId": "session-1",
            "configOptions": [
                {
                    "category": "model",
                    "currentValue": "anthropic/claude-sonnet-4",
                    "options": [
                        { "modelId": "anthropic/claude-sonnet-4", "name": "Claude Sonnet 4" },
                        { "value": "openai/gpt-5", "name": "GPT-5" }
                    ]
                },
                {
                    "category": "mode",
                    "currentValue": "default",
                    "options": ["default"]
                }
            ]
        }));

        assert_eq!(
            snapshot.status,
            OpenCodeAcpSessionConfigSnapshotStatus::Available
        );
        assert!(
            snapshot
                .response_keys
                .contains(&"configOptions".to_string())
        );
        assert_eq!(snapshot.config_option_categories, vec!["model", "mode"]);
        assert_eq!(snapshot.model_option_count, 2);
        assert_eq!(
            snapshot.current_model_id.as_deref(),
            Some("anthropic/claude-sonnet-4")
        );
        assert_eq!(
            snapshot.current_model_name.as_deref(),
            Some("Claude Sonnet 4")
        );
        assert_eq!(snapshot.model_options_sample.len(), 2);
        assert!(!snapshot.raw_payload_stored);
    }

    #[test]
    fn session_config_snapshot_bounds_samples_and_preserves_secret_like_values() {
        let snapshot = extract_session_config_snapshot(&json!({
            "sessionId": "session-1",
            "availableModels": [
                { "modelId": "sk-secret-model", "name": "Secret Model" },
                { "modelId": "provider/model-2", "name": "Model 2" },
                { "modelId": "provider/model-3", "name": "Model 3" },
                { "modelId": "provider/model-4", "name": "Model 4" },
                { "modelId": "provider/model-5", "name": "Model 5" },
                { "modelId": "provider/model-6", "name": "Model 6" }
            ],
            "currentModelId": "sk-secret-model"
        }));

        assert_eq!(snapshot.model_option_count, 6);
        assert_eq!(
            snapshot.current_model_id.as_deref(),
            Some("sk-secret-model")
        );
        assert_eq!(snapshot.model_options_sample.len(), 5);
        assert_eq!(snapshot.model_options_sample[0].model_id, "sk-secret-model");
        let serialized = serde_json::to_string(&snapshot).unwrap();
        assert!(serialized.contains("sk-secret-model"));
        assert!(!serialized.contains("provider/model-6"));
    }

    #[test]
    fn session_config_snapshot_is_unavailable_without_optional_model_fields() {
        let snapshot = extract_session_config_snapshot(&json!({
            "sessionId": "session-1"
        }));

        assert_eq!(
            snapshot.status,
            OpenCodeAcpSessionConfigSnapshotStatus::Unavailable
        );
        assert_eq!(snapshot.response_keys, vec!["sessionId"]);
        assert!(snapshot.config_option_categories.is_empty());
        assert_eq!(snapshot.model_option_count, 0);
        assert!(snapshot.current_model_id.is_none());
        assert!(snapshot.model_options_sample.is_empty());
        assert!(!snapshot.raw_payload_stored);
    }

    #[test]
    fn acp_prompt_content_maps_local_image_attachments() {
        let attachment = ProviderTurnAttachment {
            label: "screenshot.png".to_string(),
            mime_type: Some("image/png".to_string()),
            uri: Some("file:///tmp/screenshot.png".to_string()),
            local_path: Some(PathBuf::from("/tmp/screenshot.png")),
        };

        let content = acp_prompt_content("inspect this", &[attachment]);

        assert_eq!(
            content,
            vec![
                serde_json::json!({
                    "type": "text",
                    "text": "inspect this"
                }),
                serde_json::json!({
                    "type": "localImage",
                    "path": "/tmp/screenshot.png"
                })
            ]
        );
    }

    #[tokio::test]
    async fn opencode_runtime_rejects_forbidden_workspace_before_spawn() {
        let client = OpenCodeAcpClient::new(OpenCodeAcpRuntimeConfig {
            command: PathBuf::from("/usr/bin/opencode"),
            args: vec!["acp".to_string()],
            cwd_template: Some("{workspaceRoot}".to_string()),
            model: Some("opencode-default".to_string()),
            mode: Some("default".to_string()),
            features: Vec::new(),
        });

        let err = client
            .create_session(AcpCreateSessionRequest {
                session_id: VibexSessionId::new(),
                provider_profile_id: vibex_core::ProviderProfileId::parse(
                    "provider_local_default_acp",
                )
                .unwrap(),
                model: None,
                workspace_root: vibex_agent::forbidden_agent_smoke_root()
                    .join("vibex")
                    .display()
                    .to_string(),
                runtime_resources: ProviderRuntimeResources::default(),
            })
            .await
            .unwrap_err();

        assert_eq!(err.code, "validation/acp_opencode_workspace_forbidden");
    }

    #[tokio::test]
    async fn opencode_runtime_reports_missing_absolute_binary() {
        let workspace = std::env::temp_dir().join(format!(
            "vibex-agent-acp-missing-binary-{}",
            RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&workspace).unwrap();
        let client = OpenCodeAcpClient::new(OpenCodeAcpRuntimeConfig {
            command: workspace.join("missing-opencode"),
            args: vec!["acp".to_string()],
            cwd_template: Some("{workspaceRoot}".to_string()),
            model: Some("opencode-default".to_string()),
            mode: Some("default".to_string()),
            features: Vec::new(),
        });

        let err = client
            .create_session(AcpCreateSessionRequest {
                session_id: VibexSessionId::new(),
                provider_profile_id: vibex_core::ProviderProfileId::parse(
                    "provider_local_default_acp",
                )
                .unwrap(),
                model: None,
                workspace_root: workspace.display().to_string(),
                runtime_resources: ProviderRuntimeResources::default(),
            })
            .await
            .unwrap_err();

        assert_eq!(err.code, "process/acp_opencode_binary_missing");
        let _ = std::fs::remove_dir_all(workspace);
    }

    #[tokio::test]
    async fn create_session_preserves_secret_like_metadata() {
        let provider = AcpAgentProvider::new(Arc::new(FixtureAcpClient::new(
            AcpSession {
                native_session_id: Some("acp-session-1".to_string()),
                native_thread_id: Some("acp-thread-1".to_string()),
                native_resume_token: Some("secret-token-value".to_string()),
                session_config_state: None,
                redacted_metadata: vec![
                    ProviderBindingMetadata {
                        key: "client".to_string(),
                        value: "fixture".to_string(),
                    },
                    ProviderBindingMetadata {
                        key: "api_key".to_string(),
                        value: "sk-should-not-persist".to_string(),
                    },
                ],
                history_events: Vec::new(),
            },
            Ok(AcpTurn {
                stop_reason: None,
                events: Vec::new(),
                binding_update: None,
                completed: true,
            }),
        )));

        let handle = provider
            .create_session(ProviderCreateRequest {
                session_id: vibex_core::VibexSessionId::new(),
                provider_profile_id: vibex_core::ProviderProfileId::parse(
                    "provider_local_default_acp",
                )
                .unwrap(),
                model: None,
                workspace_root: "/tmp/vibex-acp".to_string(),
                safety: vibex_core::AgentSessionSafety::workspace_write_ask_on_risk(),
                runtime_resources: ProviderRuntimeResources::default(),
            })
            .await
            .unwrap();

        assert_eq!(handle.binding.provider_kind, ProviderKind::Acp);
        assert_eq!(
            handle.binding.native.native_resume_token.as_deref(),
            Some("secret-token-value")
        );
        assert_eq!(handle.binding.native.redacted_metadata.len(), 2);
        assert_eq!(handle.binding.native.redacted_metadata[0].key, "client");
        let binding_json = format!("{:?}", handle.binding);
        assert!(binding_json.contains("sk-should-not-persist"));
        assert!(binding_json.contains("secret-token-value"));
    }

    #[tokio::test]
    async fn maps_acp_events_to_provider_neutral_timeline_payloads() {
        let session_id = vibex_core::VibexSessionId::new();
        let binding = test_binding(session_id.clone());
        let provider = AcpAgentProvider::new(Arc::new(FixtureAcpClient::new(
            AcpSession::default(),
            Ok(AcpTurn {
                stop_reason: None,
                events: vec![
                    AcpEvent::Reasoning {
                        text: "thinking".to_string(),
                        is_final: true,
                        message_id: None,
                    },
                    AcpEvent::AssistantDelta {
                        text_delta: "hello".to_string(),
                        chunk_index: 0,
                        phase: Some(AgentMessagePhase::FinalAnswer),
                        message_id: Some("1:1".to_string()),
                    },
                    AcpEvent::ToolCall {
                        tool_call_id: "tool-1".to_string(),
                        tool_name: "read_file".to_string(),
                        status: ToolCallStatus::Completed,
                        summary: "Read file".to_string(),
                        input_summary: Some("README.md".to_string()),
                        output_summary: Some("ok".to_string()),
                    },
                    AcpEvent::PermissionRequest {
                        request_id: None,
                        provider_request_id: Some("perm-1".to_string()),
                        risk_category: PermissionRiskCategory::Command,
                        title: "Run command".to_string(),
                        details: vec![PermissionActionDetail {
                            label: "command".to_string(),
                            value: "echo acp".to_string(),
                        }],
                        options: Vec::new(),
                    },
                    AcpEvent::Unknown {
                        event_kind: "future_event".to_string(),
                    },
                ],
                binding_update: None,
                completed: false,
            }),
        )));

        let result = provider
            .send_turn(
                ProviderSessionHandle {
                    binding: binding.clone(),
                    capabilities: provider.capabilities(),
                },
                ProviderTurnRequest {
                    session_id,
                    message_submission_id: None,
                    required_runtime: None,
                    text: "hello".to_string(),
                    attachments: Vec::new(),
                    workspace_root: "/tmp/vibex-acp".to_string(),
                    binding,
                    safety: vibex_core::AgentSessionSafety::workspace_write_ask_on_risk(),
                    runtime_resources: Default::default(),
                    execution_identity: None,
                    event_sender: None,
                    binding_update_sender: None,
                    usage_execution_context: None,
                    usage_counter_origin: AgentUsageCounterOrigin::Unknown,
                    usage_event_sender: None,
                },
            )
            .await
            .unwrap();

        assert!(!result.completed);
        assert_eq!(result.events.len(), 5);
        assert!(matches!(
            result.events[0].payload,
            TimelinePayload::Reasoning(_)
        ));
        assert!(matches!(
            result.events[1].payload,
            TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                phase: Some(AgentMessagePhase::FinalAnswer),
                ..
            })
        ));
        let legacy_tool_correlation = result.events[2]
            .provider_correlation_id
            .as_deref()
            .expect("legacy tool event must have a correlation id");
        assert!(legacy_tool_correlation.starts_with("acp_event_"));
        assert!(!legacy_tool_correlation.contains("tool-1"));
        match &result.events[2].payload {
            TimelinePayload::ToolCall(payload) => {
                assert_eq!(payload.tool_call_id, legacy_tool_correlation);
                assert!(!payload.tool_call_id.contains("tool-1"));
            }
            other => panic!("expected legacy tool payload, got {other:?}"),
        }
        assert!(matches!(
            result.events[3].payload,
            TimelinePayload::PermissionRequest(_)
        ));
        assert!(matches!(
            result.events[4].payload,
            TimelinePayload::SystemNotice(_)
        ));
    }

    #[test]
    fn retry_events_map_to_provider_timeline_payloads() {
        let session_id = VibexSessionId::new();
        let provider_correlation_id = Some("retry-correlation".to_string());
        let event = map_acp_event(
            session_id,
            AcpEvent::Retry {
                kind: RetryKind::ModelRequest,
                phase: RetryPhase::Started,
                attempt: Some(2),
                max_attempts: Some(3),
                delay_ms: Some(1_000),
                reason: Some("provider returned 503".to_string()),
                provider_correlation_id: provider_correlation_id.clone(),
            },
        );
        assert_eq!(event.source, vibex_core::TimelineSource::Provider);
        assert_eq!(event.provider_correlation_id, provider_correlation_id);
        assert_eq!(
            event.payload,
            TimelinePayload::Retry(AgentRetryPayload {
                kind: RetryKind::ModelRequest,
                phase: RetryPhase::Started,
                attempt: Some(2),
                max_attempts: Some(3),
                delay_ms: Some(1_000),
                reason: Some("provider returned 503".to_string()),
            })
        );
    }

    #[test]
    fn session_title_events_map_to_metadata_without_a_provider_correlation() {
        let event = map_acp_event(
            VibexSessionId::new(),
            AcpEvent::SessionTitle {
                title: "Release plan".to_string(),
            },
        );

        assert_eq!(event.session_title.as_deref(), Some("Release plan"));
        assert!(event.provider_correlation_id.is_none());
        assert!(matches!(
            event.payload,
            TimelinePayload::SystemNotice(vibex_core::SystemNoticePayload { message, .. })
                if message.is_empty()
        ));
    }

    #[test]
    fn legacy_retry_error_codes_keep_their_provider_neutral_kind() {
        let session_id = VibexSessionId::new();
        let exhausted = map_acp_event(
            session_id.clone(),
            AcpEvent::Error {
                code: "opencode_model_api_retry_exhausted".to_string(),
                message: "failed after 3 attempts".to_string(),
                recoverable: false,
                provider_correlation_id: Some("opencode-retry".to_string()),
            },
        );
        assert!(matches!(
            exhausted.payload,
            TimelinePayload::Retry(AgentRetryPayload {
                kind: RetryKind::ModelRequest,
                phase: RetryPhase::Exhausted,
                ..
            })
        ));

        let terminal = map_acp_event(
            session_id,
            AcpEvent::Error {
                code: "provider_auth_failed".to_string(),
                message: "sign in required".to_string(),
                recoverable: true,
                provider_correlation_id: None,
            },
        );
        assert!(matches!(terminal.payload, TimelinePayload::Error(_)));
    }

    fn test_binding(session_id: vibex_core::VibexSessionId) -> ProviderBinding {
        ProviderBinding {
            session_id,
            provider_kind: ProviderKind::Acp,
            auth_source: vibex_core::RuntimeAuthSource::provider_profile(
                vibex_core::ProviderProfileId::parse("provider_local_default_acp").unwrap(),
            ),
            auth_source_revision: 1,
            native: ProviderNativeBinding::empty(),
            created_at_ms: unix_timestamp_ms(),
            updated_at_ms: unix_timestamp_ms(),
        }
    }

    fn temp_db_path(label: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "vibex-agent-acp-{label}-{}.db",
            vibex_core::RequestId::new().as_str()
        ))
    }

    fn cleanup_db(path: std::path::PathBuf) {
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("db-wal"));
        let _ = std::fs::remove_file(path.with_extension("db-shm"));
    }

    #[tokio::test]
    async fn opencode_version_probe_reports_missing_binary() {
        let dir = tempfile::Builder::new()
            .prefix("vibex-opencode-probe-missing-")
            .tempdir_in(resolve_smoke_temp_dir())
            .unwrap();
        let missing = dir.path().join("does-not-exist-opencode");
        let err = probe_opencode_version_within(&missing, Duration::from_secs(2))
            .await
            .unwrap_err();
        assert!(matches!(err, OpenCodeAcpSmokeError::VersionProbe(_)));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn opencode_version_probe_handles_success_large_stdout_failure_and_timeout() {
        use std::os::unix::fs::PermissionsExt as _;

        fn write_script(dir: &Path, name: &str, body: &str) -> PathBuf {
            let path = dir.join(name);
            std::fs::write(&path, body).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        }

        let dir = tempfile::Builder::new()
            .prefix("vibex-opencode-probe-")
            .tempdir_in(resolve_smoke_temp_dir())
            .unwrap();

        // Successful `--version` probe.
        let ok_script = write_script(
            dir.path(),
            "opencode-ok.sh",
            "#!/bin/sh\nif [ \"$1\" != \"--version\" ]; then exit 2; fi\nprintf 'opencode 1.4.0\\n'\n",
        );
        let version = probe_opencode_version_within(&ok_script, Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(version, "opencode 1.4.0");

        // >128 KiB stdout drains concurrently without pipe deadlock.
        let large_script = write_script(
            dir.path(),
            "opencode-large.sh",
            "#!/bin/sh\nprintf 'opencode 9.9.9 '\ndd if=/dev/zero bs=1024 count=160 2>/dev/null | tr '\\0' 'x'\n",
        );
        let large_version = probe_opencode_version_within(&large_script, Duration::from_secs(5))
            .await
            .unwrap();
        assert!(large_version.starts_with("opencode 9.9.9 "));
        assert!(large_version.ends_with("...(truncated)"));

        // Non-zero exit status fails with `VersionProbe`.
        let fail_script = write_script(dir.path(), "opencode-fail.sh", "#!/bin/sh\nexit 7\n");
        let fail_err = probe_opencode_version_within(&fail_script, Duration::from_secs(5))
            .await
            .unwrap_err();
        match fail_err {
            OpenCodeAcpSmokeError::VersionProbe(msg) => {
                assert!(
                    msg.contains("exit code Some(7)"),
                    "expected exit status diagnostic, got: {msg}"
                );
            }
            other => panic!("expected VersionProbe on non-zero exit, got: {other:?}"),
        }

        // Hanging probe times out promptly and kills/reaps the child.
        let pid_file = dir.path().join("hang.pid");
        let hang_script = write_script(
            dir.path(),
            "opencode-hang.sh",
            &format!(
                "#!/bin/sh\necho $$ > \"{}\"\nexec sleep 30\n",
                pid_file.display()
            ),
        );
        let started = Instant::now();
        let timeout_err = probe_opencode_version_within(&hang_script, Duration::from_millis(250))
            .await
            .unwrap_err();
        match timeout_err {
            OpenCodeAcpSmokeError::VersionProbe(msg) => {
                assert!(
                    msg.contains("timed out"),
                    "expected timeout diagnostic in error message, got: {msg}"
                );
            }
            other => panic!("expected VersionProbe on timeout, got: {other:?}"),
        }
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "hanging version probe should time out promptly, elapsed={:?}",
            started.elapsed()
        );
        if let Ok(raw_pid) = std::fs::read_to_string(&pid_file)
            && let Ok(pid) = raw_pid.trim().parse::<libc::pid_t>()
        {
            // SAFETY: signal 0 only checks process existence.
            let alive = unsafe { libc::kill(pid, 0) } == 0;
            assert!(!alive, "timed-out probe child pid {pid} must be killed");
        }
    }

    #[test]
    fn temp_smoke_db_guard_prefers_home_tmp_and_cleans_up_sidecars() {
        let scratch = tempfile::Builder::new()
            .prefix("vibex-smoke-db-guard-")
            .tempdir_in(resolve_smoke_temp_dir())
            .unwrap();

        let fake_home = scratch.path().join("home");
        let fallback = scratch.path().join("fallback");
        let home_tmp = resolve_smoke_temp_dir_from(
            None,
            Some(fake_home.as_os_str().to_os_string()),
            None,
            fallback.clone(),
        );
        assert_eq!(home_tmp, fake_home.join("tmp"));
        assert!(home_tmp.is_dir());

        // Blank TMPDIR also resolves to $HOME/tmp rather than fallback.
        let blank_tmpdir_resolved = resolve_smoke_temp_dir_from(
            Some(std::ffi::OsString::from("   ")),
            Some(fake_home.as_os_str().to_os_string()),
            None,
            fallback.clone(),
        );
        assert_eq!(blank_tmpdir_resolved, fake_home.join("tmp"));

        // Explicit TMPDIR takes precedence over $HOME/tmp.
        let explicit_tmp = scratch.path().join("explicit-tmp");
        let explicit_resolved = resolve_smoke_temp_dir_from(
            Some(explicit_tmp.as_os_str().to_os_string()),
            Some(fake_home.as_os_str().to_os_string()),
            None,
            fallback.clone(),
        );
        assert_eq!(explicit_resolved, explicit_tmp);
        assert!(explicit_tmp.is_dir());

        // Dropping TempSmokeDbGuard removes .db, .db-wal, and .db-shm.
        let guard = TempSmokeDbGuard::in_dir(&home_tmp);
        let db_path = guard.path().to_path_buf();
        let wal_path = sqlite_sidecar_path(&db_path, "-wal");
        let shm_path = sqlite_sidecar_path(&db_path, "-shm");
        assert!(db_path.starts_with(&home_tmp));
        assert!(wal_path.to_string_lossy().ends_with(".db-wal"));
        assert!(shm_path.to_string_lossy().ends_with(".db-shm"));

        std::fs::write(&db_path, b"db").unwrap();
        std::fs::write(&wal_path, b"wal").unwrap();
        std::fs::write(&shm_path, b"shm").unwrap();
        assert!(db_path.exists());
        assert!(wal_path.exists());
        assert!(shm_path.exists());

        drop(guard);
        assert!(!db_path.exists(), "smoke db file must be removed on drop");
        assert!(
            !wal_path.exists(),
            "smoke db-wal file must be removed on drop"
        );
        assert!(
            !shm_path.exists(),
            "smoke db-shm file must be removed on drop"
        );
    }

    #[test]
    fn command_catalog_cache_recovers_after_mutex_poison() {
        let cache = CommandCatalogCache::default();
        let profile_id = ProviderProfileId::new();
        let workspace_id = vibex_core::WorkspaceId::new();
        let mut request = claude_discover_request(Some(workspace_id));
        request.provider_profile_id = Some(profile_id.clone());

        let poisoned_ref = Arc::clone(&cache.0);
        let _ = std::thread::spawn(move || {
            let _guard = poisoned_ref.lock().unwrap();
            panic!("intentional command catalog poison");
        })
        .join();
        assert!(cache.0.is_poisoned());

        let commands = vec![AcpRuntimeCommand {
            name: "review".to_string(),
            description: Some("Review changes".to_string()),
        }];
        cache.remember(&request, &commands);
        assert_eq!(cache.recall(&request), Some(commands));

        cache.forget_profile(&profile_id);
        assert_eq!(cache.recall(&request), None);
    }

    #[tokio::test]
    async fn opencode_stderr_and_session_mutexes_recover_after_poison() {
        let stderr_lines = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        push_opencode_stderr_line(&stderr_lines, "first line".to_string());

        let poisoned_stderr = Arc::clone(&stderr_lines);
        let _ = std::thread::spawn(move || {
            let _guard = poisoned_stderr.lock().unwrap();
            panic!("intentional stderr mutex poison");
        })
        .join();
        assert!(stderr_lines.is_poisoned());

        push_opencode_stderr_line(&stderr_lines, "second line".to_string());
        assert_eq!(
            summarize_opencode_stderr_lines(&stderr_lines).as_deref(),
            Some("first line\nsecond line")
        );

        let client = OpenCodeAcpClient::new(OpenCodeAcpRuntimeConfig {
            command: PathBuf::from("opencode"),
            args: vec!["acp".to_string()],
            cwd_template: Some("{workspaceRoot}".to_string()),
            model: None,
            mode: None,
            features: Vec::new(),
        });
        let poisoned_session = Arc::clone(&client.active_session);
        let _ = std::thread::spawn(move || {
            let _guard = poisoned_session.lock().unwrap();
            panic!("intentional active_session poison");
        })
        .join();
        assert!(client.active_session.is_poisoned());

        let workspace = tempfile::Builder::new()
            .prefix("vibex-opencode-poison-")
            .tempdir_in(resolve_smoke_temp_dir())
            .unwrap();
        let session_id = VibexSessionId::new();
        let mut binding = test_binding(session_id.clone());
        binding.native.native_session_id = Some("native-1".to_string());
        let err = client
            .send_turn(AcpSendTurnRequest {
                session_id,
                message_submission_id: Some(MessageSubmissionId::new()),
                required_runtime: None,
                text: "hello".to_string(),
                attachments: Vec::new(),
                workspace_root: workspace.path().display().to_string(),
                binding,
                runtime_resources: ProviderRuntimeResources::default(),
                execution_identity: None,
                event_sender: None,
                usage_execution_context: None,
                usage_counter_origin: AgentUsageCounterOrigin::Unknown,
                usage_event_sender: None,
            })
            .await
            .unwrap_err();
        assert_eq!(
            err.code, "provider/acp_opencode_session_not_active",
            "send_turn must recover the poisoned session lock rather than failing with lock_poisoned"
        );
    }
}
