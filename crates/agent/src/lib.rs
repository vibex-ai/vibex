//! Provider-neutral Agent session orchestration.

pub mod adapter;
pub mod automation;
pub mod context_bridge;
pub mod delegation;
pub mod local_history;
pub mod manager;
pub mod mcp_apps;
pub mod message_submission;
pub mod observability;
pub mod runtime_lifecycle;
pub mod runtime_route;
pub mod runtime_selection;
pub mod runtime_switch;
pub mod scheduler;
pub mod session_clone;
pub(crate) mod session_clone_agents;
pub mod session_terminal;
pub mod smoke_workspace;
pub mod state_machine;
pub(crate) mod storage_retry;
pub(crate) mod terminal_settings;
#[cfg(test)]
pub(crate) mod test_support;

pub use adapter::{
    AgentProvider, AgentUsageTelemetryEvent, CACHED_SESSION_COMMAND_CATALOG_SOURCE,
    LIVE_SESSION_COMMAND_CATALOG_SOURCE, PROVIDER_TURN_REBUILD_RETRYABLE_DIAGNOSTIC_KEY,
    ProviderCreateRequest, ProviderElicitationResolution, ProviderEvent, ProviderGoalControlResult,
    ProviderPermissionResolution, ProviderRuntimeMcpServer, ProviderRuntimeMcpTransport,
    ProviderRuntimeResources, ProviderRuntimeSkill, ProviderSessionEvent, ProviderSessionHandle,
    ProviderSteerOutcome, ProviderSteerRequest, ProviderTurnAttachment,
    ProviderTurnExecutionIdentity, ProviderTurnRequest, ProviderTurnResult,
    legacy_provider_runtime_binding_id, materialize_provider_attachments,
    provider_error_allows_runtime_rebuild_retry, validate_legacy_provider_turn_execution_identity,
};
pub use automation::{AutomationGraphRunner, DEFAULT_AUTOMATION_STALE_AFTER_MS, ResumePreparation};
pub use context_bridge::{CONTEXT_BRIDGE_VERSION, ContextBridgeService, PreparedContextBridge};
pub use delegation::{
    AGENT_DELEGATION_MCP_SERVER_ID, run_delegation_mcp_stdio, run_forge_git_credential_helper,
    start_delegation_broker,
};
pub use local_history::{
    LocalHistorySourceRoot, local_history_source_roots, materialize_local_history,
    materialize_local_history_from, scan_local_history, scan_local_history_from,
    session_shell_for_materialized,
};
pub use manager::{
    AgentDelegationToolConfig, AgentManager, AgentSessionTitleOutcome, BrowserMcpToolConfig,
    ComputerMcpToolConfig, DEFAULT_USER_INPUT_EXPIRY_INTERVAL, OfficeMcpToolConfig,
    PROVIDER_SELECTED_MODE_METADATA_KEY, PROVIDER_SELECTED_MODEL_METADATA_KEY,
    PROVIDER_SELECTED_REASONING_EFFORT_METADATA_KEY, PhoneMcpToolConfig, PluginMcpProxyConfig,
};
pub use mcp_apps::{
    MCP_APP_HTML_MIME_TYPE, MCP_APPS_EXTENSION_ID, McpAppClient, McpAppInitializeOutcome,
    McpAppTransport, McpToolCallOutcome, McpToolCatalog, McpToolDescriptor, McpToolVisibility,
    McpUiResourceDocument, StreamMcpTransport, build_mcp_client_initialize_params,
    extract_mcp_app_csp, extract_ui_resource_uri, filter_mcp_tools_for_model,
    parse_mcp_tool_descriptor, parse_mcp_ui_resource_read_result, server_supports_mcp_apps,
    validate_ui_resource_uri,
};
pub use message_submission::{
    DEFAULT_MESSAGE_SUBMISSION_POLL_INTERVAL, MessageDispatchExecutor, MessageRuntimeSelection,
    MessageSubmissionCoordinator, MessageSubmissionCoordinatorConfig,
    MessageSubmissionReconcileReport, ReplaceUserMessageRequest, manager_message_dispatcher,
};
pub use observability::{
    RUNTIME_METRIC_SERIES_LIMIT, RuntimeLogContext, RuntimeLogLevel, RuntimeMetricName,
    RuntimeMetricOperation, RuntimeMetricResult, RuntimeMetricSeries, RuntimeMetricSnapshot,
    RuntimeObservability,
};
pub use runtime_lifecycle::{
    DEFAULT_RUNTIME_CLIENT_HEARTBEAT, DEFAULT_RUNTIME_CLIENT_TTL,
    DEFAULT_RUNTIME_EVENT_BATCH_LIMIT, DEFAULT_RUNTIME_EVENT_CAPACITY,
    DEFAULT_RUNTIME_SWEEP_INTERVAL, RuntimeBackendSnapshot, RuntimeLeaseGuard, RuntimeLeaseTarget,
    RuntimeLifecycleBackend, RuntimeLifecycleClock, RuntimeLifecycleConfig,
    RuntimeLifecyclePublisher, RuntimeLifecycleService, RuntimeSweepReport,
    SystemRuntimeLifecycleClock,
};
pub use runtime_route::default_adapter_for_agent;
pub use runtime_selection::{
    DEFAULT_RUNTIME_SELECTION_POLL_INTERVAL, DEFAULT_SEAMLESS_RUNTIME_SWITCH_WAIT_DEADLINE_MS,
    ResolvedInitialRuntimeSelection, ResolvedRuntimeSelection, RuntimeSelectionResolver,
    RuntimeSelectionService, RuntimeSelectionServiceConfig,
};
pub use runtime_switch::{
    ActiveWorkGate, ActiveWorkSnapshot, JournaledOperation, OperationReconcileOutcome,
    PreparedAttachment, PreparedProcess, RestoreAssessment, RuntimeSwitchCoordinator,
    RuntimeSwitchCoordinatorConfig, RuntimeSwitchReconcileError, RuntimeSwitchReconcileReport,
    RuntimeSwitchRequest, RuntimeSwitchStrategy, SwitchIntent, SwitchOutcome,
    SwitchTargetAssessment, SwitchTargetExecutor, decide_switch_strategy,
};
pub use scheduler::{
    DEFAULT_SCHEDULED_TASK_DUE_LIMIT, DEFAULT_SCHEDULED_TASK_STALE_AFTER_MS,
    ScheduledTaskRunOutcome, ScheduledTaskRunner, ScheduledTaskTickResult, next_run_after,
};
pub use session_terminal::{
    RecordingTerminalLauncher, SessionTerminalLauncher, TerminalSessionEnvironment,
    TerminalWorkspace,
};
pub use smoke_workspace::{
    AGENT_SMOKE_FORBIDDEN_ROOT_ENV, AGENT_SMOKE_WORKSPACE_ENV, forbidden_agent_smoke_root,
    reject_forbidden_agent_smoke_workspace, resolve_agent_smoke_workspace,
};
pub use state_machine::{is_transition_allowed, validate_transition};
pub use terminal_settings::apply_claude_settings_argument;
