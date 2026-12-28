use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use std::collections::hash_map::DefaultHasher;
use std::fmt;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use tokio::sync::mpsc;
use vibex_core::{
    AgentAuthCatalog, AgentAuthenticateRequest, AgentAuthenticateResult,
    AgentAuthenticationCancelRequest, AgentAuthenticationCompleteRequest,
    AgentCommandDiscoverRequest, AgentCommandDiscoverResponse, AgentCommandExecuteRequest,
    AgentGoalControlRequest, AgentId, AgentLogoutRequest, AgentModelListResponse,
    AgentModelListSource, AgentSessionConfigProbe, AgentSessionSafety, AgentUsageCounterOrigin,
    AgentUsageExecution, AgentUsageExecutionContext, AgentUsageExecutionStatusUpdate,
    AgentUsageObservation, ElicitationResolution, MessageAttachment, MessageSubmissionId,
    PermissionResolution, ProviderBinding, ProviderBindingMetadata, ProviderCapabilities,
    ProviderKind, ProviderProfileId, RuntimeBindingId, SessionRuntimeSelection, TimelinePayload,
    TimelineRedactionState, TimelineSource, VibexError, VibexResult, VibexSessionId,
};

/// `catalogSource` of a command catalog that the session's own live runtime
/// announced. Only this one says what the session itself accepts right now.
pub const LIVE_SESSION_COMMAND_CATALOG_SOURCE: &str = "acp-session-runtime";

/// `catalogSource` of a catalog that another live session of the same Agent,
/// Profile and Workspace announced, served while this session has none.
pub const CACHED_SESSION_COMMAND_CATALOG_SOURCE: &str = "acp-session-runtime-cached";

#[derive(Debug, Clone)]
pub struct ProviderCreateRequest {
    pub session_id: VibexSessionId,
    pub provider_profile_id: ProviderProfileId,
    pub model: Option<String>,
    pub workspace_root: String,
    pub safety: AgentSessionSafety,
    pub runtime_resources: ProviderRuntimeResources,
}

#[derive(Debug, Clone)]
pub struct ProviderSessionHandle {
    pub binding: ProviderBinding,
    pub capabilities: ProviderCapabilities,
}

#[derive(Debug, Clone, Default)]
pub struct ProviderRuntimeResources {
    pub mcp_servers: Vec<ProviderRuntimeMcpServer>,
    pub skills: Vec<ProviderRuntimeSkill>,
    /// Environment the Agent process itself needs for this session.
    ///
    /// The MCP descriptors carry their own environment, but an Agent whose
    /// only delivery path is a shell command has no descriptor to read: it
    /// needs the endpoint and its session token in *its* environment, so the
    /// command it runs can reach the runtime. These travel with the launch,
    /// never into a file.
    pub env: Vec<(String, String)>,
}

impl ProviderRuntimeResources {
    pub fn is_empty(&self) -> bool {
        self.mcp_servers.is_empty() && self.skills.is_empty() && self.env.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderRuntimeMcpTransport {
    Stdio,
    Sse,
    Http,
}

#[derive(Debug, Clone)]
pub struct ProviderRuntimeMcpServer {
    pub id: String,
    pub display_name: String,
    pub transport: ProviderRuntimeMcpTransport,
    pub command: Option<String>,
    pub args: Vec<String>,
    /// Environment for a stdio server, with resolved secrets already merged
    /// in. Required on the ACP wire.
    pub env: Vec<(String, String)>,
    pub url: Option<String>,
    /// Headers for an HTTP or SSE server, with resolved secrets already merged
    /// in. Required on the ACP wire.
    pub headers: Vec<(String, String)>,
}

#[derive(Debug, Clone)]
pub struct ProviderRuntimeSkill {
    pub id: String,
    pub display_name: String,
    pub source_uri: Option<String>,
}

#[derive(Clone)]
pub struct ProviderTurnRequest {
    pub session_id: VibexSessionId,
    /// Stable durable submission identity. Adapters may use this as a native
    /// idempotency token only when that capability is explicitly supported.
    pub message_submission_id: Option<MessageSubmissionId>,
    /// Product runtime captured by a durable submission or resolved at
    /// admission for a fenced command such as Continue. When present, the
    /// adapter must use the current committed runtime and fail closed if its
    /// execution fence or effective configuration no longer matches.
    pub required_runtime: Option<SessionRuntimeSelection>,
    pub text: String,
    pub attachments: Vec<MessageAttachment>,
    pub workspace_root: String,
    pub binding: ProviderBinding,
    pub safety: AgentSessionSafety,
    pub runtime_resources: ProviderRuntimeResources,
    pub execution_identity: Option<ProviderTurnExecutionIdentity>,
    pub event_sender: Option<mpsc::UnboundedSender<ProviderEvent>>,
    pub binding_update_sender: Option<mpsc::UnboundedSender<ProviderBinding>>,
    pub usage_execution_context: Option<AgentUsageExecutionContext>,
    pub usage_counter_origin: AgentUsageCounterOrigin,
    pub usage_event_sender: Option<mpsc::UnboundedSender<AgentUsageTelemetryEvent>>,
}

impl fmt::Debug for ProviderTurnRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProviderTurnRequest")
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
                "has_binding_update_sender",
                &self.binding_update_sender.is_some(),
            )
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
#[allow(clippy::large_enum_variant)]
pub enum AgentUsageTelemetryEvent {
    ExecutionDispatched {
        execution: AgentUsageExecution,
        counter_origin: AgentUsageCounterOrigin,
    },
    Observation(AgentUsageObservation),
    ExecutionStatus(AgentUsageExecutionStatusUpdate),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderTurnExecutionIdentity {
    pub binding_id: RuntimeBindingId,
    pub activation_generation: i64,
    /// The concrete model reported by the Agent for this turn. Agent-default
    /// selections may legitimately leave this unknown.
    pub model_id: Option<String>,
}

pub fn legacy_provider_runtime_binding_id(binding: &ProviderBinding) -> RuntimeBindingId {
    RuntimeBindingId::parse(format!(
        "binding_legacy_{}_{}_{}",
        binding.provider_kind,
        binding.session_id.as_str(),
        binding.auth_source.id()
    ))
    .expect("legacy provider binding identity must use the binding_ prefix")
}

pub fn validate_legacy_provider_turn_execution_identity(
    binding: &ProviderBinding,
    identity: &ProviderTurnExecutionIdentity,
) -> VibexResult<()> {
    if identity.binding_id != legacy_provider_runtime_binding_id(binding)
        || identity.activation_generation != 0
    {
        return Err(VibexError::conflict(
            "turn_execution_identity_mismatch",
            "provider turn execution identity no longer matches the prepared binding",
        ));
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct ProviderTurnAttachment {
    pub label: String,
    pub mime_type: Option<String>,
    pub uri: Option<String>,
    pub local_path: Option<PathBuf>,
}

impl ProviderTurnAttachment {
    pub fn is_image(&self) -> bool {
        self.mime_type
            .as_deref()
            .map(|mime_type| mime_type.starts_with("image/"))
            .unwrap_or_else(|| {
                self.local_path
                    .as_ref()
                    .and_then(|path| infer_image_mime_type(path.to_string_lossy().as_ref()))
                    .is_some()
            })
    }
}

pub fn materialize_provider_attachments(
    session_id: &VibexSessionId,
    attachments: &[MessageAttachment],
) -> VibexResult<Vec<ProviderTurnAttachment>> {
    attachments
        .iter()
        .enumerate()
        .map(|(index, attachment)| materialize_provider_attachment(session_id, index, attachment))
        .collect()
}

fn materialize_provider_attachment(
    session_id: &VibexSessionId,
    index: usize,
    attachment: &MessageAttachment,
) -> VibexResult<ProviderTurnAttachment> {
    let local_path = match attachment.uri.as_deref() {
        Some(uri) if uri.starts_with("data:") => Some(write_data_url_attachment(
            session_id, index, attachment, uri,
        )?),
        Some(uri) => local_path_from_attachment_uri(uri),
        None => None,
    };

    Ok(ProviderTurnAttachment {
        label: attachment.label.clone(),
        mime_type: attachment.mime_type.clone().or_else(|| {
            local_path
                .as_ref()
                .and_then(|path| infer_image_mime_type(path.to_string_lossy().as_ref()))
        }),
        uri: attachment.uri.clone(),
        local_path,
    })
}

fn write_data_url_attachment(
    session_id: &VibexSessionId,
    index: usize,
    attachment: &MessageAttachment,
    uri: &str,
) -> VibexResult<PathBuf> {
    let Some((metadata, payload)) = uri.split_once(',') else {
        return Err(VibexError::validation(
            "attachment_data_url_invalid",
            "attachment data URL is missing its payload",
        ));
    };
    if !metadata.contains(";base64") {
        return Err(VibexError::validation(
            "attachment_data_url_not_base64",
            "attachment data URL must be base64 encoded before provider use",
        ));
    }

    let bytes = BASE64.decode(payload).map_err(|err| {
        VibexError::validation(
            "attachment_data_url_base64_invalid",
            "attachment data URL payload is invalid",
        )
        .with_diagnostic("error", err.to_string())
    })?;
    let mime_type = attachment
        .mime_type
        .as_deref()
        .or_else(|| {
            metadata
                .strip_prefix("data:")
                .and_then(|value| value.split(';').next())
        })
        .filter(|value| !value.trim().is_empty())
        .unwrap_or("application/octet-stream");
    let extension = extension_for_mime_type(mime_type);
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    let digest = hasher.finish();
    let (root, private_tmp_dir) = attachment_root();
    let dir = root.join(sanitize_path_segment(session_id.as_str()));
    ensure_private_attachment_dir(&dir, &root, private_tmp_dir.as_deref()).map_err(|err| {
        VibexError::storage(
            "attachment_materialize_dir_failed",
            "failed to create provider attachment directory",
        )
        .with_diagnostic("error", err.to_string())
    })?;
    let path = dir.join(format!(
        "{}-{}-{:016x}.{}",
        index,
        sanitize_path_segment(&attachment.label),
        digest,
        extension
    ));
    write_private_attachment_atomic(&dir, &path, &bytes).map_err(|err| {
        VibexError::storage(
            "attachment_materialize_write_failed",
            "failed to write provider attachment file",
        )
        .with_diagnostic("error", err.to_string())
    })?;
    Ok(path)
}

fn non_empty_env_path(value: std::ffi::OsString) -> Option<PathBuf> {
    if value.is_empty() {
        return None;
    }
    if let Some(text) = value.to_str()
        && text.trim().is_empty()
    {
        return None;
    }
    Some(PathBuf::from(value))
}

fn attachment_root_from(
    env_vibex_home: Option<std::ffi::OsString>,
    home_dir: Option<PathBuf>,
) -> (PathBuf, Option<PathBuf>) {
    let vibex_home = env_vibex_home.and_then(non_empty_env_path).or_else(|| {
        home_dir
            .filter(|path| !path.as_os_str().is_empty())
            .map(|home| home.join(".vibex"))
    });
    if let Some(home) = vibex_home {
        let tmp_dir = home.join("tmp");
        (tmp_dir.join("agent-attachments"), Some(tmp_dir))
    } else {
        (std::env::temp_dir().join("vibex-agent-attachments"), None)
    }
}

fn attachment_root() -> (PathBuf, Option<PathBuf>) {
    attachment_root_from(std::env::var_os("VIBEX_HOME"), dirs::home_dir())
}

fn ensure_private_attachment_dir(
    session_dir: &Path,
    root_dir: &Path,
    private_tmp_dir: Option<&Path>,
) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};

        let mut builder = fs::DirBuilder::new();
        builder.recursive(true).mode(0o700);
        builder.create(session_dir)?;
        if let Some(tmp_dir) = private_tmp_dir {
            let _ = fs::set_permissions(tmp_dir, fs::Permissions::from_mode(0o700));
        }
        let _ = fs::set_permissions(root_dir, fs::Permissions::from_mode(0o700));
        let _ = fs::set_permissions(session_dir, fs::Permissions::from_mode(0o700));
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = (root_dir, private_tmp_dir);
        fs::create_dir_all(session_dir)
    }
}

fn write_private_attachment_atomic(dir: &Path, target: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_path = dir.join(format!(".tmp-{}-{seq}.part", std::process::id()));

    let write_result = (|| -> std::io::Result<()> {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp_path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = file.set_permissions(fs::Permissions::from_mode(0o600));
        }
        file.write_all(bytes)?;
        file.flush()?;
        Ok(())
    })();

    if let Err(err) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    match fs::rename(&tmp_path, target) {
        Ok(()) => Ok(()),
        Err(err) => {
            let _ = fs::remove_file(&tmp_path);
            if target.exists() { Ok(()) } else { Err(err) }
        }
    }
}

fn local_path_from_attachment_uri(uri: &str) -> Option<PathBuf> {
    if let Some(path) = vibex_core::local_path_from_file_uri(uri) {
        return Some(path);
    }

    let path = Path::new(uri);
    path.is_absolute().then(|| path.to_path_buf())
}

fn sanitize_path_segment(value: &str) -> String {
    let sanitized: String = value
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
                ch
            } else {
                '-'
            }
        })
        .collect();
    let sanitized: String = sanitized.trim_matches('-').chars().take(80).collect();
    if sanitized.trim().is_empty() {
        "attachment".to_string()
    } else {
        sanitized
    }
}

fn extension_for_mime_type(mime_type: &str) -> &'static str {
    match mime_type {
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/bmp" => "bmp",
        "image/svg+xml" => "svg",
        "audio/mp4" | "audio/m4a" | "audio/x-m4a" => "m4a",
        "audio/mpeg" => "mp3",
        "audio/wav" | "audio/x-wav" => "wav",
        "audio/ogg" => "ogg",
        "audio/webm" => "webm",
        "application/pdf" => "pdf",
        "text/plain" => "txt",
        "text/markdown" => "md",
        "application/json" => "json",
        _ => "bin",
    }
}

fn infer_image_mime_type(path: &str) -> Option<String> {
    let path = path
        .split(['?', '#'])
        .next()
        .unwrap_or(path)
        .to_ascii_lowercase();
    let mime_type = if path.ends_with(".jpg") || path.ends_with(".jpeg") {
        "image/jpeg"
    } else if path.ends_with(".png") {
        "image/png"
    } else if path.ends_with(".gif") {
        "image/gif"
    } else if path.ends_with(".webp") {
        "image/webp"
    } else if path.ends_with(".bmp") {
        "image/bmp"
    } else if path.ends_with(".svg") {
        "image/svg+xml"
    } else {
        return None;
    };
    Some(mime_type.to_string())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderEvent {
    pub source: TimelineSource,
    pub payload: TimelinePayload,
    pub provider_correlation_id: Option<String>,
    pub redaction_state: TimelineRedactionState,
    /// Optional session metadata update. Metadata events are consumed by the
    /// manager and never persisted as timeline items.
    pub session_title: Option<String>,
}

impl ProviderEvent {
    pub fn agent(payload: TimelinePayload) -> Self {
        Self {
            source: TimelineSource::Agent,
            payload,
            provider_correlation_id: None,
            redaction_state: TimelineRedactionState::None,
            session_title: None,
        }
    }

    /// One Agent event carrying the provider-native id it belongs to.
    ///
    /// A streamed segment keeps the Agent's own message id so a later
    /// operation — a native session fork at that exact message — can name the
    /// durable row again.
    pub fn agent_with_correlation(
        payload: TimelinePayload,
        provider_correlation_id: Option<String>,
    ) -> Self {
        Self {
            provider_correlation_id,
            ..Self::agent(payload)
        }
    }

    pub fn provider(payload: TimelinePayload) -> Self {
        Self {
            source: TimelineSource::Provider,
            payload,
            provider_correlation_id: None,
            redaction_state: TimelineRedactionState::None,
            session_title: None,
        }
    }

    pub fn session_title(title: String) -> Self {
        Self {
            source: TimelineSource::Provider,
            payload: TimelinePayload::SystemNotice(vibex_core::SystemNoticePayload {
                level: vibex_core::SystemNoticeLevel::Info,
                message: String::new(),
            }),
            provider_correlation_id: None,
            redaction_state: TimelineRedactionState::None,
            session_title: Some(title),
        }
    }
}

/// One event a provider reports through its session-scoped sink, that is,
/// while no prompt the manager sent is open.
///
/// Most out-of-turn events are session state (a goal-loop transition). An
/// Agent can also start a turn of its own, with no prompt: Claude Code answers
/// a background task that finished. That turn arrives bracketed by
/// [`ProviderSessionEvent::AgentTurnStarted`] and
/// [`ProviderSessionEvent::AgentTurnEnded`] so the manager can record it as a
/// turn and move the session through `running` and back.
// Nearly every event is `Event`; boxing it would cost an allocation per
// streamed chunk to shrink the two rare boundary markers.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderSessionEvent {
    /// One event to record on the timeline. Between the two turn markers it
    /// belongs to the Agent's own turn.
    Event(ProviderEvent),
    /// The Agent started a turn that no prompt asked for. `turn_id` pairs it
    /// with its end.
    AgentTurnStarted { turn_id: String },
    /// The Agent's own turn ended: its output stopped, the user sent a prompt
    /// that takes the session over, or the user stopped it.
    AgentTurnEnded { turn_id: String },
}

impl From<ProviderEvent> for ProviderSessionEvent {
    fn from(event: ProviderEvent) -> Self {
        Self::Event(event)
    }
}

/// Result of one goal-control mutation.
#[derive(Debug, Clone, Default)]
pub struct ProviderGoalControlResult {
    /// The snapshot the provider returned inline, when it returned one. A
    /// provider that only publishes snapshots asynchronously leaves this
    /// `None`; the manager still records the control request.
    pub goal: Option<vibex_core::GoalSnapshot>,
    /// The control vocabulary the live activation advertises. Carried on the
    /// result so the persisted snapshot keeps gating the UI even when the
    /// session-scoped goal event never re-announces it.
    pub actions: Vec<vibex_core::GoalAction>,
}

#[derive(Debug, Clone)]
pub struct ProviderTurnResult {
    pub stop_reason: Option<String>,
    pub events: Vec<ProviderEvent>,
    pub binding_update: Option<ProviderBinding>,
    pub completed: bool,
}

/// Request for injecting a user message into the turn that is already running.
#[derive(Debug, Clone)]
pub struct ProviderSteerRequest {
    pub session_id: VibexSessionId,
    pub text: String,
    pub attachments: Vec<MessageAttachment>,
    pub binding: ProviderBinding,
}

/// Outcome reported by a provider's native steering attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderSteerOutcome {
    /// The message joined the running turn.
    Injected,
    /// The turn ended before injection; the caller must submit normally.
    PromptRequired,
}

#[derive(Debug, Clone)]
pub struct ProviderPermissionResolution {
    pub session_id: VibexSessionId,
    pub binding: ProviderBinding,
    pub resolution: PermissionResolution,
}

#[derive(Debug, Clone)]
pub struct ProviderElicitationResolution {
    pub session_id: VibexSessionId,
    pub binding: ProviderBinding,
    pub execution_identity: ProviderTurnExecutionIdentity,
    pub resolution: ElicitationResolution,
}

#[async_trait]
pub trait AgentProvider: Send + Sync {
    fn kind(&self) -> ProviderKind;

    fn capabilities(&self) -> ProviderCapabilities;

    fn capabilities_for_profile(
        &self,
        _provider_profile_id: Option<&ProviderProfileId>,
    ) -> ProviderCapabilities {
        self.capabilities()
    }

    /// Capabilities for the source a session actually runs on.
    ///
    /// `capabilities_for_profile` cannot answer this alone: a route group
    /// launches through a resolved Profile but carries no Profile id of its
    /// own, so a caller that only has the selection's auth source falls back
    /// to the conservative static set. That set has every callback flag
    /// cleared, which is why approving a permission on any route-group session
    /// — not just one Agent — was refused with
    /// `acp_permission_resolution_unsupported`. Adapters that can resolve a
    /// route to its launching Profile override this; the default keeps the
    /// profile-only contract.
    fn capabilities_for_auth_source(
        &self,
        _agent_id: Option<&AgentId>,
        auth_source: &vibex_core::RuntimeAuthSource,
    ) -> ProviderCapabilities {
        self.capabilities_for_profile(auth_source.provider_profile_id())
    }

    async fn list_auth_methods(
        &self,
        _agent_id: &AgentId,
        _provider_profile_id: Option<&ProviderProfileId>,
    ) -> VibexResult<AgentAuthCatalog> {
        Err(VibexError::capability(
            "agent_auth_discovery_unsupported",
            "authentication discovery is not supported by this provider",
        ))
    }

    async fn authenticate_agent(
        &self,
        _request: AgentAuthenticateRequest,
    ) -> VibexResult<AgentAuthenticateResult> {
        Err(VibexError::capability(
            "agent_authenticate_unsupported",
            "authentication is not supported by this provider",
        ))
    }

    async fn cancel_agent_authentication(
        &self,
        _request: AgentAuthenticationCancelRequest,
    ) -> VibexResult<bool> {
        Err(VibexError::capability(
            "agent_authentication_cancel_unsupported",
            "cancelling authentication is not supported by this provider",
        ))
    }

    async fn complete_agent_authentication(
        &self,
        _request: AgentAuthenticationCompleteRequest,
    ) -> VibexResult<bool> {
        Err(VibexError::capability(
            "agent_authentication_complete_unsupported",
            "completing interactive authentication is not supported by this provider",
        ))
    }

    async fn logout_agent(&self, _request: AgentLogoutRequest) -> VibexResult<()> {
        Err(VibexError::capability(
            "agent_logout_unsupported",
            "logout is not supported by this provider",
        ))
    }

    async fn list_models(
        &self,
        provider_profile_id: Option<&ProviderProfileId>,
    ) -> VibexResult<AgentModelListResponse> {
        Ok(AgentModelListResponse {
            agent_id: None,
            provider_kind: self.kind(),
            provider_profile_id: provider_profile_id.cloned(),
            models: Vec::new(),
            reasoning_efforts: Vec::new(),
            model_capabilities: Vec::new(),
            source: AgentModelListSource::Unavailable,
            diagnostics: vec![ProviderBindingMetadata {
                key: "modelList".to_string(),
                value: "unavailable".to_string(),
            }],
        })
    }

    /// Enumerates the Model catalogue an Agent owns for itself, for a provider
    /// selector passed as environment overrides. Providers whose Models come
    /// from the endpoint return a capability error instead.
    async fn discover_model_catalog(
        &self,
        _provider_profile_id: &ProviderProfileId,
        _env_overrides: Vec<(String, String)>,
    ) -> VibexResult<AgentSessionConfigProbe> {
        Err(VibexError::capability(
            "agent_model_catalog_agent_owned_unsupported",
            "this Agent does not own its Model catalogue",
        ))
    }

    /// Stateless probe for session-level configuration choices (modes,
    /// reasoning efforts). Providers without discovery return empty evidence;
    /// callers apply their own fallbacks.
    async fn probe_session_config(
        &self,
        _provider_profile_id: &ProviderProfileId,
    ) -> VibexResult<AgentSessionConfigProbe> {
        Ok(AgentSessionConfigProbe::default())
    }

    /// Stateless session-config probe for one concrete model. Providers that
    /// do not expose model-sensitive options may reuse their Profile probe.
    async fn probe_session_config_for_model(
        &self,
        provider_profile_id: &ProviderProfileId,
        _model_id: &str,
    ) -> VibexResult<AgentSessionConfigProbe> {
        self.probe_session_config(provider_profile_id).await
    }

    /// Stateless Agent-level probe used during Agent setup. Unlike
    /// `probe_session_config`, this path deliberately has no Provider Profile
    /// and therefore must not resolve credentials, models, or provider
    /// projections.
    async fn probe_agent_session_config(
        &self,
        _agent_id: &AgentId,
    ) -> VibexResult<AgentSessionConfigProbe> {
        Ok(AgentSessionConfigProbe::default())
    }

    async fn create_session(
        &self,
        request: ProviderCreateRequest,
    ) -> VibexResult<ProviderSessionHandle>;

    async fn resume_session(&self, binding: ProviderBinding) -> VibexResult<ProviderSessionHandle>;

    async fn prepare_turn_execution(
        &self,
        _handle: &ProviderSessionHandle,
        _request: &ProviderTurnRequest,
    ) -> VibexResult<Option<ProviderTurnExecutionIdentity>> {
        Ok(None)
    }

    async fn send_turn(
        &self,
        handle: ProviderSessionHandle,
        request: ProviderTurnRequest,
    ) -> VibexResult<ProviderTurnResult>;

    async fn discover_commands(
        &self,
        _request: AgentCommandDiscoverRequest,
    ) -> VibexResult<AgentCommandDiscoverResponse> {
        Ok(AgentCommandDiscoverResponse {
            entries: Vec::new(),
            diagnostics: Vec::new(),
        })
    }

    /// Lets a provider that keeps command catalogs pick up the one the
    /// session in `request` has announced by now.
    ///
    /// Called after every turn, because an Agent announces its commands once
    /// the session is live, which is usually during its first turn. It must be
    /// cheap and must never start or wake a session. Providers without a cache
    /// ignore it.
    async fn remember_live_command_catalog(&self, _request: &AgentCommandDiscoverRequest) {}

    async fn execute_command(
        &self,
        _handle: ProviderSessionHandle,
        _request: AgentCommandExecuteRequest,
        _turn: ProviderTurnRequest,
    ) -> VibexResult<ProviderTurnResult> {
        Err(VibexError::capability(
            "provider_command_execution_unsupported",
            "this provider does not support command execution",
        ))
    }

    /// Control vocabulary the live activation advertises; empty when the
    /// Agent has no goal surface. Used to stamp persisted goal snapshots so
    /// clients can gate their buttons without waiting for another event.
    async fn goal_actions(
        &self,
        _binding: &ProviderBinding,
        _session_id: &VibexSessionId,
    ) -> Vec<vibex_core::GoalAction> {
        Vec::new()
    }

    /// Applies one goal-control action (pause/resume/clear/edit/set).
    ///
    /// Providers without a goal surface keep the capability error default;
    /// callers must gate on the advertised goal capability first.
    async fn control_goal(
        &self,
        _handle: ProviderSessionHandle,
        _request: AgentGoalControlRequest,
    ) -> VibexResult<ProviderGoalControlResult> {
        Err(VibexError::capability(
            "provider_goal_control_unsupported",
            "this provider does not support goal control",
        ))
    }

    /// Registers a session-scoped event sink for provider state that arrives
    /// while no turn is active (for example goal-loop transitions), and for
    /// turns the Agent starts on its own. Returns whether the provider
    /// accepted the sink; providers without out-of-turn state answer `false`
    /// and keep dropping such events.
    async fn register_session_events(
        &self,
        _binding: &ProviderBinding,
        _sender: tokio::sync::mpsc::UnboundedSender<ProviderSessionEvent>,
    ) -> VibexResult<bool> {
        Ok(false)
    }

    async fn interrupt(&self, _handle: ProviderSessionHandle) -> VibexResult<()> {
        Err(VibexError::capability(
            "interrupt_unsupported",
            "this provider does not support interrupt",
        ))
    }

    /// Injects a user message into the turn that is already running. Providers
    /// without native steering keep the capability error default; callers fall
    /// back to interrupt + resend.
    async fn steer_turn(
        &self,
        _handle: ProviderSessionHandle,
        _request: ProviderSteerRequest,
    ) -> VibexResult<ProviderSteerOutcome> {
        Err(VibexError::capability(
            "provider_steering_unsupported",
            "this provider does not support native steering",
        ))
    }

    /// Whether the live activation behind `binding` advertised native
    /// steering support. Static providers answer `false`.
    async fn native_steering_supported(&self, _binding: &ProviderBinding) -> bool {
        false
    }

    async fn resolve_permission(&self, _request: ProviderPermissionResolution) -> VibexResult<()> {
        Err(VibexError::capability(
            "permission_resolution_unsupported",
            "this provider does not support permission resolution callbacks",
        ))
    }

    async fn resolve_elicitation(
        &self,
        _request: ProviderElicitationResolution,
    ) -> VibexResult<()> {
        Err(VibexError::capability(
            "elicitation_resolution_unsupported",
            "this provider does not support elicitation callbacks",
        ))
    }

    /// Releases provider-side runtime resources for a session (for example a
    /// long-lived ACP agent process). Called when a session is archived or
    /// deleted; providers without long-lived runtime state can keep the
    /// default no-op.
    async fn close_session(&self, _binding: ProviderBinding) -> VibexResult<()> {
        Ok(())
    }
}

/// Diagnostic key set by a provider runtime when a turn failed before
/// producing any user-visible output or side effects because the worker
/// process/attachment was half-initialized and has already been detached.
///
/// When present with value `"true"` on a `Provider` error and the session has
/// not been interrupted or produced any timeline output in the failed attempt,
/// `AgentManager` performs a single bounded runtime re-materialization and
/// prompt retry without duplicating the user message timeline entry.
pub const PROVIDER_TURN_REBUILD_RETRYABLE_DIAGNOSTIC_KEY: &str = "runtimeRebuildRetryable";

pub fn provider_error_allows_runtime_rebuild_retry(error: &VibexError) -> bool {
    error.category == vibex_core::ErrorCategory::Provider
        && error.diagnostics.iter().any(|diagnostic| {
            diagnostic.key == PROVIDER_TURN_REBUILD_RETRYABLE_DIAGNOSTIC_KEY
                && diagnostic.value == "true"
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_turn_request_debug_omits_prompt_and_runtime_secrets() {
        let session_id = VibexSessionId::new();
        let profile_id = ProviderProfileId::parse("provider_debug_test").unwrap();
        let request = ProviderTurnRequest {
            session_id: session_id.clone(),
            message_submission_id: Some(MessageSubmissionId::new()),
            required_runtime: None,
            text: "prompt-secret-SHOULD-NOT-DEBUG".to_string(),
            attachments: vec![MessageAttachment {
                label: "secret-attachment".to_string(),
                mime_type: Some("text/plain".to_string()),
                uri: Some("file:///private/secret.txt".to_string()),
                inline_text_offset: None,
            }],
            workspace_root: "/private/workspace".to_string(),
            binding: ProviderBinding {
                session_id,
                provider_kind: ProviderKind::Acp,
                auth_source: vibex_core::RuntimeAuthSource::provider_profile(profile_id),
                auth_source_revision: 1,
                native: vibex_core::ProviderNativeBinding {
                    native_session_id: Some("native-secret-id".to_string()),
                    native_thread_id: None,
                    native_resume_token: Some("resume-secret-token".to_string()),
                    session_config_state: None,
                    redacted_metadata: Vec::new(),
                },
                created_at_ms: 0,
                updated_at_ms: 0,
            },
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            runtime_resources: ProviderRuntimeResources::default(),
            execution_identity: None,
            event_sender: None,
            binding_update_sender: None,
            usage_execution_context: None,
            usage_counter_origin: AgentUsageCounterOrigin::Unknown,
            usage_event_sender: None,
        };

        let debug = format!("{request:?}");
        for sensitive in [
            "prompt-secret-SHOULD-NOT-DEBUG",
            "secret-attachment",
            "/private/secret.txt",
            "/private/workspace",
            "native-secret-id",
            "resume-secret-token",
        ] {
            assert!(!debug.contains(sensitive));
        }
    }

    struct ScopedVibexHome {
        _lock: std::sync::MutexGuard<'static, ()>,
        previous: Option<std::ffi::OsString>,
    }

    impl ScopedVibexHome {
        fn set(path: &Path) -> Self {
            static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
            let lock = ENV_LOCK.lock().unwrap_or_else(|err| err.into_inner());
            let previous = std::env::var_os("VIBEX_HOME");
            // SAFETY: serialized across adapter tests via `ENV_LOCK`.
            unsafe {
                std::env::set_var("VIBEX_HOME", path);
            }
            Self {
                _lock: lock,
                previous,
            }
        }
    }

    impl Drop for ScopedVibexHome {
        fn drop(&mut self) {
            // SAFETY: serialized across adapter tests via `ENV_LOCK`.
            unsafe {
                match self.previous.take() {
                    Some(value) => std::env::set_var("VIBEX_HOME", value),
                    None => std::env::remove_var("VIBEX_HOME"),
                }
            }
        }
    }

    #[test]
    fn materializes_data_url_attachments_to_local_files() {
        let vibex_home = tempfile::tempdir().expect("isolated VIBEX_HOME");
        let _env = ScopedVibexHome::set(vibex_home.path());

        let session_id = VibexSessionId::new();
        let attachment = MessageAttachment {
            label: "pasted image.png".to_string(),
            mime_type: Some("image/png".to_string()),
            uri: Some("data:image/png;base64,aGVsbG8=".to_string()),
            inline_text_offset: Some(6),
        };

        let materialized =
            materialize_provider_attachments(&session_id, std::slice::from_ref(&attachment))
                .unwrap();

        assert_eq!(materialized.len(), 1);
        let path = materialized[0].local_path.as_ref().unwrap();
        let expected_tmp = vibex_home.path().join("tmp");
        let expected_root = expected_tmp.join("agent-attachments");
        let expected_session_dir = expected_root.join(sanitize_path_segment(session_id.as_str()));
        assert_eq!(path.parent(), Some(expected_session_dir.as_path()));
        assert!(path.exists());
        assert_eq!(
            path.extension().and_then(|value| value.to_str()),
            Some("png")
        );
        assert_eq!(std::fs::read(path).unwrap(), b"hello");
        assert_eq!(materialized[0].label, attachment.label);
        assert_eq!(materialized[0].mime_type.as_deref(), Some("image/png"));
        assert!(materialized[0].is_image());

        // Atomic write should not leave temporary siblings behind.
        let entries: Vec<_> = std::fs::read_dir(&expected_session_dir)
            .unwrap()
            .flatten()
            .collect();
        assert_eq!(entries.len(), 1);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            assert_eq!(
                std::fs::metadata(&expected_tmp)
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o700
            );
            assert_eq!(
                std::fs::metadata(&expected_root)
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o700
            );
            assert_eq!(
                std::fs::metadata(&expected_session_dir)
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o700
            );
            assert_eq!(
                std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }

    #[test]
    fn attachment_root_prefers_vibex_home_then_default_home_then_temp_dir() {
        let custom = PathBuf::from("/private/vibex-home");
        assert_eq!(
            attachment_root_from(
                Some(custom.clone().into_os_string()),
                Some(PathBuf::from("/ignored/user")),
            ),
            (
                custom.join("tmp").join("agent-attachments"),
                Some(custom.join("tmp")),
            )
        );

        let user_home = PathBuf::from("/home/alice");
        assert_eq!(
            attachment_root_from(
                Some(std::ffi::OsString::from("  ")),
                Some(user_home.clone()),
            ),
            (
                user_home
                    .join(".vibex")
                    .join("tmp")
                    .join("agent-attachments"),
                Some(user_home.join(".vibex").join("tmp")),
            )
        );

        assert_eq!(
            attachment_root_from(None, None),
            (std::env::temp_dir().join("vibex-agent-attachments"), None)
        );
    }

    #[test]
    fn materializes_absolute_image_paths_without_copying() {
        let session_id = VibexSessionId::new();
        let expected_path = std::env::temp_dir().join("vibex-screenshot.PNG");
        let attachment = MessageAttachment {
            label: "screenshot".to_string(),
            mime_type: None,
            uri: Some(expected_path.to_string_lossy().into_owned()),
            inline_text_offset: None,
        };

        let materialized = materialize_provider_attachments(&session_id, &[attachment]).unwrap();

        assert_eq!(
            materialized[0].local_path.as_deref(),
            Some(expected_path.as_path())
        );
        assert_eq!(materialized[0].mime_type.as_deref(), Some("image/png"));
        assert!(materialized[0].is_image());
    }

    #[test]
    fn decodes_rfc8089_file_uri_attachments_with_spaces_cjk_localhost_and_windows_drives() {
        assert_eq!(
            local_path_from_attachment_uri(
                "file:///Users/alice/My%20Screenshots/%E6%88%AA%E5%9B%BE.png"
            ),
            Some(PathBuf::from("/Users/alice/My Screenshots/截图.png"))
        );
        assert_eq!(
            local_path_from_attachment_uri("file://localhost/tmp/my%20file.txt"),
            Some(PathBuf::from("/tmp/my file.txt"))
        );
        assert_eq!(
            local_path_from_attachment_uri("file:///C:/Users/Alice/My%20Docs/notes.md"),
            Some(PathBuf::from("C:/Users/Alice/My Docs/notes.md"))
        );
    }
}
