//! Typed ACP protocol layer with bounded raw-envelope preservation (P2-01).
//!
//! Plan references: §7.1 (typed stable core), §7.2 (operation matrix),
//! §7.3 (raw envelope preservation), §7.4 (version identity), §25.1 (tests).
//!
//! Design rules enforced here:
//! - Stable-core outbound messages (`initialize`, `session/new`,
//!   `session/load`, `session/prompt`, `session/cancel`) are built through the
//!   official typed ACP v1 schema instead of hand-written field strings.
//! - Method name strings are centralized in [`AcpOperation::method`].
//! - Inbound traffic is classified through [`decode_incoming`], which keeps a
//!   redacted, bounded [`BoundedRawAcpEnvelope`] next to the typed
//!   interpretation instead of replacing the original message.
//! - `method-not-found` maps to a single-operation downgrade signal
//!   ([`AcpProtocolError::MethodNotFound`]), never a connection failure.
//!
//! ## Known quirks between the fixed official schema and the current Vibex
//! wire behavior (wire behavior wins; do NOT change the wire to match the
//! schema):
//!
//! 1. `initialize.clientCapabilities` on the current wire carries the
//!    adapter-extension keys `mcpServers` and `meta` (plain `meta`, not the
//!    spec's `_meta`). The typed
//!    [`agent_client_protocol_schema::v1::ClientCapabilities`] surface covers
//!    `fs`, `terminal`, `auth`, `session`, and `elicitation` natively, while
//!    [`build_initialize_params`] splices the legacy extension keys and the
//!    reserved `_meta` keys back in. Agents whose dialect advertises
//!    `parameterized_model_picker` additionally receive the reserved
//!    `_meta.parameterizedModelPicker` capability.
//! 2. `session/new.mcpServers` and `session/load.mcpServers` are serialized by
//!    the runtime through the official
//!    [`agent_client_protocol_schema::v1::McpServer`] types and spliced into
//!    the typed request base, because the pinned request builders do not
//!    expose the field. Real adapters wrap `mcpServers` in a skip-on-error
//!    array, so a non-conforming entry is dropped without any error on either
//!    side; the shape must stay schema-exact (`env` / `headers` are required
//!    arrays, HTTP and SSE carry the `type` discriminator).
//! 3. Inbound decoding is deliberately tolerant: the runtime accepts looser
//!    shapes than the fixed schema (e.g. permissive permission-request and
//!    `session/update` payloads from real adapters). [`decode_incoming`]
//!    therefore classifies by method through the operation matrix and keeps
//!    the raw params authoritative; strict typed enforcement of inbound
//!    bodies is deferred to the compatibility registry (P2-02+).

use std::fmt;
use std::path::{Path, PathBuf};

use agent_client_protocol_schema::{
    ProtocolVersion,
    v1::{
        AuthCapabilities, AuthenticateRequest, BooleanConfigOptionCapabilities, CancelNotification,
        ClientCapabilities, ClientSessionCapabilities, CompactionCapabilities, ContentBlock,
        ElicitationCapabilities, ElicitationFormCapabilities, ElicitationUrlCapabilities,
        FileSystemCapabilities, Implementation, InitializeRequest, LoadSessionRequest,
        LogoutRequest, NewSessionRequest, NoticeCapabilities, PromptRequest, QuotaStatusRequest,
        ResumeSessionRequest, SessionConfigOptionsCapabilities, SessionId,
        SetSessionConfigOptionRequest, SetSessionModeRequest, TokenUsageCapabilities,
    },
};
use serde_json::{Value, json};

/// Default bound applied to preserved raw envelopes before they enter logs,
/// diagnostics storage or the timeline.
pub(crate) const DEFAULT_RAW_ENVELOPE_LIMIT_BYTES: usize = 8 * 1024;
const ACP_METHOD_METADATA_LIMIT: usize = 128;

/// Wire value of the JSON-RPC `method not found` error code.
pub(crate) const JSON_RPC_METHOD_NOT_FOUND: i64 = -32601;

// ---------------------------------------------------------------------------
// Operation matrix (§7.2)
// ---------------------------------------------------------------------------

/// Every ACP operation Vibex knows about, standard or adapter extension.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AcpOperation {
    Initialize,
    Authenticate,
    Logout,
    AuthStatusUpdate,
    QuotaStatus,
    QuotaStatusUpdate,
    SessionNew,
    SessionPrompt,
    SessionCancel,
    /// Adapter extension `_session/steering`: injects a user message into the
    /// turn that is already running instead of starting a new turn.
    SessionSteering,
    /// Adapter extension `_session/goal`: provider-neutral goal control
    /// (claude-agent-acp 0.66+, codex-acp 1.2+).
    SessionGoalControl,
    /// Codex's bespoke `_codex/session/goal_control`, still accepted by newer
    /// codex-acp builds as an alias.
    SessionGoalControlLegacy,
    SessionLoad,
    SessionList,
    SessionSetMode,
    SessionResume,
    SessionFork,
    SessionSetConfigOption,
    SessionSetModel,
    SessionUpdate,
    PermissionRequest,
    ElicitationCreate,
    ElicitationComplete,
    FsReadTextFile,
    FsWriteTextFile,
    TerminalCreate,
    TerminalKill,
    TerminalRelease,
    TerminalOutput,
    TerminalWaitForExit,
    /// Adapter-private method (for example `_claude/*`).
    Extension(String),
}

impl AcpOperation {
    /// Canonical wire method name. Single source of truth for standard ACP
    /// method strings; hand-written method literals are not allowed outside
    /// this function.
    pub fn method(&self) -> &str {
        match self {
            Self::Initialize => "initialize",
            Self::Authenticate => "authenticate",
            Self::Logout => "logout",
            Self::AuthStatusUpdate => "auth/status_update",
            Self::QuotaStatus => "quota/status",
            Self::QuotaStatusUpdate => "quota/status_update",
            Self::SessionNew => "session/new",
            Self::SessionPrompt => "session/prompt",
            Self::SessionCancel => "session/cancel",
            Self::SessionSteering => "_session/steering",
            Self::SessionGoalControl => "_session/goal",
            Self::SessionGoalControlLegacy => "_codex/session/goal_control",
            Self::SessionLoad => "session/load",
            Self::SessionList => "session/list",
            Self::SessionSetMode => "session/set_mode",
            Self::SessionResume => "session/resume",
            Self::SessionFork => "session/fork",
            Self::SessionSetConfigOption => "session/set_config_option",
            Self::SessionSetModel => "session/set_model",
            Self::SessionUpdate => "session/update",
            Self::PermissionRequest => "session/request_permission",
            Self::ElicitationCreate => "elicitation/create",
            Self::ElicitationComplete => "elicitation/complete",
            Self::FsReadTextFile => "fs/read_text_file",
            Self::FsWriteTextFile => "fs/write_text_file",
            Self::TerminalCreate => "terminal/create",
            Self::TerminalKill => "terminal/kill",
            Self::TerminalRelease => "terminal/release",
            Self::TerminalOutput => "terminal/output",
            Self::TerminalWaitForExit => "terminal/wait_for_exit",
            Self::Extension(method) => method,
        }
    }

    /// Reverse lookup used by inbound dispatch; unknown methods become
    /// [`AcpOperation::Extension`].
    pub(crate) fn from_method(method: &str) -> Self {
        match method {
            "initialize" => Self::Initialize,
            "authenticate" => Self::Authenticate,
            "logout" => Self::Logout,
            "auth/status_update" => Self::AuthStatusUpdate,
            "quota/status" => Self::QuotaStatus,
            "quota/status_update" => Self::QuotaStatusUpdate,
            "session/new" => Self::SessionNew,
            "session/prompt" => Self::SessionPrompt,
            "session/cancel" => Self::SessionCancel,
            "_session/steering" => Self::SessionSteering,
            "_session/goal" => Self::SessionGoalControl,
            "_codex/session/goal_control" => Self::SessionGoalControlLegacy,
            "session/load" => Self::SessionLoad,
            "session/list" => Self::SessionList,
            "session/set_mode" => Self::SessionSetMode,
            "session/resume" => Self::SessionResume,
            "session/fork" => Self::SessionFork,
            "session/set_config_option" => Self::SessionSetConfigOption,
            "session/set_model" => Self::SessionSetModel,
            "session/update" => Self::SessionUpdate,
            "session/request_permission" => Self::PermissionRequest,
            "elicitation/create" => Self::ElicitationCreate,
            "elicitation/complete" => Self::ElicitationComplete,
            "fs/read_text_file" => Self::FsReadTextFile,
            "fs/write_text_file" => Self::FsWriteTextFile,
            "terminal/create" => Self::TerminalCreate,
            "terminal/kill" => Self::TerminalKill,
            "terminal/release" => Self::TerminalRelease,
            "terminal/output" => Self::TerminalOutput,
            "terminal/wait_for_exit" => Self::TerminalWaitForExit,
            other => Self::Extension(other.to_string()),
        }
    }
}

/// Protocol-level stability class recorded for every operation (§7.2).
///
/// Consumed by the Compatibility Registry (P2-02) and session-config
/// negotiation (P3-02); until those land only tests exercise the matrix.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcpOperationStability {
    /// Supported by the fixed schema version; typed encode/decode always.
    StableCore,
    /// Standard operation, but only callable after the initialize result
    /// (or negotiated capability snapshot) declares support.
    CapabilityGated,
    /// Versioned / unstable operation; typed preferred, versioned raw
    /// request when the SDK lacks the surface. Encoding selection happens
    /// through negotiation (P3-02/P3-03), never by assumption.
    VersionedUnstable,
    /// Adapter-private method requiring an exact adapter compatibility
    /// identity match and a dedicated extension codec.
    AdapterExtension,
}

/// Wire encoding strategy attached to an operation support entry.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcpWireEncoding {
    Typed,
    VersionedRaw,
    ExtensionCodec,
}

/// Where a support decision came from. The baseline matrix only uses
/// `FixedSchema`; runtime negotiation (P2-02/P3-02) overrides `source`.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapabilitySource {
    /// Static boundary derived from the pinned schema version.
    FixedSchema,
    /// Conservative fallback when no stronger evidence exists.
    ConservativeDefault,
    /// Declared by a Provider Profile.
    DeclaredProfile,
    /// Declared by an exact-version compatibility descriptor.
    VersionedRegistry,
    /// Declared by the initialize result or another negotiated runtime result.
    NegotiatedRuntime,
    /// Observed while invoking the live runtime (e.g. method-not-found).
    ObservedRuntime,
}

/// Per-operation support record (§7.2 recommended shape).
#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcpOperationSupport {
    pub operation: AcpOperation,
    pub stability: AcpOperationStability,
    pub encoding: AcpWireEncoding,
    pub source: CapabilitySource,
    pub protocol_version: Option<String>,
    pub adapter_compatibility_identity: String,
}

#[allow(dead_code)]
fn support(
    operation: AcpOperation,
    stability: AcpOperationStability,
    encoding: AcpWireEncoding,
) -> AcpOperationSupport {
    AcpOperationSupport {
        operation,
        stability,
        encoding,
        source: CapabilitySource::FixedSchema,
        protocol_version: Some(ProtocolVersion::V1.to_string()),
        adapter_compatibility_identity: "generic-acp".to_string(),
    }
}

/// Static operation boundary for the pinned schema version (§7.2 table).
///
/// Runtime negotiation results (initialize response, adapter descriptor,
/// contract tests) override `source`/`encoding` per process instance in
/// later phases; this baseline never authorizes calling capability-gated or
/// unstable operations by itself.
#[allow(dead_code)] // consumed by P2-02 Compatibility Registry
pub fn baseline_operation_matrix() -> Vec<AcpOperationSupport> {
    use AcpOperation as Op;
    use AcpOperationStability as St;
    use AcpWireEncoding as Enc;
    vec![
        // Stable core: fixed schema support, always typed.
        support(Op::Initialize, St::StableCore, Enc::Typed),
        support(Op::SessionNew, St::StableCore, Enc::Typed),
        support(Op::SessionPrompt, St::StableCore, Enc::Typed),
        support(Op::SessionCancel, St::StableCore, Enc::Typed),
        support(Op::SessionUpdate, St::StableCore, Enc::Typed),
        support(Op::PermissionRequest, St::StableCore, Enc::Typed),
        support(Op::FsReadTextFile, St::StableCore, Enc::Typed),
        support(Op::FsWriteTextFile, St::StableCore, Enc::Typed),
        support(Op::TerminalCreate, St::StableCore, Enc::Typed),
        support(Op::TerminalKill, St::StableCore, Enc::Typed),
        support(Op::TerminalRelease, St::StableCore, Enc::Typed),
        support(Op::TerminalOutput, St::StableCore, Enc::Typed),
        support(Op::TerminalWaitForExit, St::StableCore, Enc::Typed),
        // Capability-gated standard: initialize must declare support;
        // method-not-found downgrades only this capability.
        support(Op::Authenticate, St::CapabilityGated, Enc::Typed),
        support(Op::Logout, St::CapabilityGated, Enc::Typed),
        support(Op::AuthStatusUpdate, St::CapabilityGated, Enc::Typed),
        support(Op::QuotaStatus, St::CapabilityGated, Enc::Typed),
        support(Op::QuotaStatusUpdate, St::CapabilityGated, Enc::Typed),
        support(Op::SessionLoad, St::CapabilityGated, Enc::Typed),
        support(Op::SessionResume, St::CapabilityGated, Enc::Typed),
        support(Op::SessionSetMode, St::CapabilityGated, Enc::Typed),
        support(Op::SessionList, St::CapabilityGated, Enc::Typed),
        support(Op::ElicitationCreate, St::CapabilityGated, Enc::Typed),
        support(Op::ElicitationComplete, St::CapabilityGated, Enc::Typed),
        // Versioned / unstable: typed preferred, versioned raw fallback; the
        // actual encoding choice is negotiated (P3-02/P3-03).
        support(Op::SessionFork, St::VersionedUnstable, Enc::VersionedRaw),
        // Adapter-private extension: exact-identity, capability-gated at the
        // initialize boundary and encoded by a dedicated codec.
        support(
            Op::SessionSteering,
            St::AdapterExtension,
            Enc::ExtensionCodec,
        ),
        support(
            Op::SessionSetConfigOption,
            St::VersionedUnstable,
            Enc::VersionedRaw,
        ),
        support(
            Op::SessionSetModel,
            St::VersionedUnstable,
            Enc::VersionedRaw,
        ),
    ]
}

// ---------------------------------------------------------------------------
// Error taxonomy (§7.2 / design §4)
// ---------------------------------------------------------------------------

/// Unified protocol error taxonomy. `MethodNotFound` is a single-operation
/// downgrade signal: callers mark the operation unsupported and keep the
/// connection alive.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)] // variants constructed incrementally (P2-03 transport, P3-02 negotiation)
pub(crate) enum AcpProtocolError {
    /// The agent answered `-32601`; only `operation` is downgraded.
    MethodNotFound { operation: AcpOperation },
    /// The agent proved that the native resource needed by a restore
    /// operation no longer exists. Callers may continue the bounded restore
    /// chain without treating every provider error as recoverable.
    ResourceNotFound { operation: AcpOperation },
    /// A response arrived but did not carry the shape the operation
    /// requires (e.g. `session/new` without `sessionId`).
    InvalidResponseShape {
        operation: AcpOperation,
        detail: String,
    },
    /// The negotiated protocol version does not match expectations.
    ProtocolVersionMismatch,
    /// A payload could not be decoded at all.
    DecodeFailure,
    /// The transport (process stdio) closed underneath the request.
    TransportClosed,
    /// The agent reported a JSON-RPC error other than method-not-found.
    AgentReportedError {
        code: String,
        message_redacted: String,
    },
}

impl AcpProtocolError {
    /// Stable identifier used in structured error diagnostics.
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            Self::MethodNotFound { .. } => "method_not_found",
            Self::ResourceNotFound { .. } => "resource_not_found",
            Self::InvalidResponseShape { .. } => "invalid_response_shape",
            Self::ProtocolVersionMismatch => "protocol_version_mismatch",
            Self::DecodeFailure => "decode_failure",
            Self::TransportClosed => "transport_closed",
            Self::AgentReportedError { .. } => "agent_reported_error",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AcpRpcFailureDataKind {
    Other,
    ResourceNotFound,
}

/// The JSON-RPC error code ACP uses for "Quota exceeded".
pub(crate) const ACP_QUOTA_EXCEEDED_RPC_CODE: &str = "-32003";

/// A turn refused because an account usage limit was hit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AcpUsageLimitFailure {
    /// When the limit resets, as the Agent spelled it (RFC 3339).
    pub(crate) resets_at: Option<String>,
}

impl AcpUsageLimitFailure {
    /// `-32003` is a refused quota; the same error kind on another code is a
    /// transient rate limit.
    pub(crate) fn access_failure_kind(
        &self,
        rpc_code: &str,
    ) -> crate::runtime::ProviderAccessFailureKind {
        if rpc_code == ACP_QUOTA_EXCEEDED_RPC_CODE {
            crate::runtime::ProviderAccessFailureKind::QuotaExceeded
        } else {
            crate::runtime::ProviderAccessFailureKind::RateLimit
        }
    }
}

/// The first epoch second (2286-11-20) that `rateLimit.resetsAt` cannot be:
/// any later value is a timestamp in milliseconds.
const USAGE_LIMIT_RESET_MAX_EPOCH_SECONDS: i64 = 10_000_000_000;

/// Reads the structured usage-limit failure `claude-agent-acp` attaches to a
/// refused turn: `data.errorKind == "rate_limit"`, with the reset time in
/// `data.resetsAt` (or, from older adapters, `data.rateLimit.resetsAt` in
/// epoch seconds). `None` for any other error.
pub(crate) fn classify_usage_limit_failure(data: Option<&Value>) -> Option<AcpUsageLimitFailure> {
    let data = data?;
    if data.get("errorKind").and_then(Value::as_str) != Some("rate_limit") {
        return None;
    }
    let resets_at = data
        .get("resetsAt")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| {
            !value.is_empty()
                && value.len() <= 64
                && chrono::DateTime::parse_from_rfc3339(value).is_ok()
        })
        .map(str::to_string)
        .or_else(|| {
            // Epoch seconds. Zero, a negative value or one in the millisecond
            // range (past the year 2286 read as seconds) is not a reset time.
            let seconds = data
                .pointer("/rateLimit/resetsAt")?
                .as_i64()
                .filter(|seconds| (1..USAGE_LIMIT_RESET_MAX_EPOCH_SECONDS).contains(seconds))?;
            chrono::DateTime::from_timestamp(seconds, 0)
                .map(|time| time.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        });
    Some(AcpUsageLimitFailure { resets_at })
}

pub(crate) fn classify_rpc_failure_data(data: Option<&Value>) -> AcpRpcFailureDataKind {
    if data.is_some_and(|data| rpc_failure_data_contains_missing_resource(data, 0)) {
        AcpRpcFailureDataKind::ResourceNotFound
    } else {
        AcpRpcFailureDataKind::Other
    }
}

fn rpc_failure_data_contains_missing_resource(value: &Value, depth: usize) -> bool {
    if depth > 4 {
        return false;
    }
    match value {
        Value::String(value) => {
            let normalized = value
                .chars()
                .take(512)
                .collect::<String>()
                .to_ascii_lowercase();
            [
                "no rollout found for thread id",
                "no rollout found for thread",
                "session not found",
                "unknown session",
                "thread not found",
                "unknown thread",
            ]
            .iter()
            .any(|needle| normalized.contains(needle))
        }
        Value::Array(values) => values
            .iter()
            .take(16)
            .any(|value| rpc_failure_data_contains_missing_resource(value, depth + 1)),
        Value::Object(values) => values
            .values()
            .take(16)
            .any(|value| rpc_failure_data_contains_missing_resource(value, depth + 1)),
        _ => false,
    }
}

/// Classify a JSON-RPC error response for an outbound operation.
/// `-32601` becomes the per-operation downgrade signal.
pub(crate) fn classify_rpc_failure(
    operation: AcpOperation,
    code: &str,
    redacted_message: &str,
    data_kind: AcpRpcFailureDataKind,
) -> AcpProtocolError {
    if code
        .trim()
        .parse::<i64>()
        .map(|code| code == JSON_RPC_METHOD_NOT_FOUND)
        .unwrap_or(false)
    {
        AcpProtocolError::MethodNotFound { operation }
    } else if data_kind == AcpRpcFailureDataKind::ResourceNotFound
        && matches!(
            operation,
            AcpOperation::SessionResume | AcpOperation::SessionLoad
        )
    {
        AcpProtocolError::ResourceNotFound { operation }
    } else {
        AcpProtocolError::AgentReportedError {
            code: code.to_string(),
            message_redacted: redacted_message.to_string(),
        }
    }
}

// ---------------------------------------------------------------------------
// Bounded raw envelope + redaction (§7.3)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)] // Outgoing capture lands with P2-03 process registry
pub(crate) enum AcpMessageDirection {
    Incoming,
    Outgoing,
}

/// Redacted, size-bounded copy of a wire message kept next to its typed
/// interpretation. Request id, method and native session id survive so
/// replay / compatibility triage stays possible; unknown non-sensitive
/// fields are preserved inside `redacted_body`.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct BoundedRawAcpEnvelope {
    pub direction: AcpMessageDirection,
    pub method: Option<String>,
    pub request_id: Option<Value>,
    pub native_session_id: Option<String>,
    /// Redacted JSON body, truncated to the byte limit when needed.
    pub redacted_body: String,
    pub truncated: bool,
    /// Byte length of the redacted body before truncation.
    pub byte_len: usize,
}

impl fmt::Debug for BoundedRawAcpEnvelope {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("BoundedRawAcpEnvelope")
            .field("direction", &self.direction)
            .field("method", &self.method)
            .field("has_request_id", &self.request_id.is_some())
            .field(
                "native_session_id_hash",
                &self
                    .native_session_id
                    .as_deref()
                    .map(crate::session_attachment_registry::redact_native_id),
            )
            .field("truncated", &self.truncated)
            .field("byte_len", &self.byte_len)
            .finish()
    }
}

impl BoundedRawAcpEnvelope {
    pub(crate) fn capture(
        direction: AcpMessageDirection,
        message: &Value,
        limit_bytes: usize,
    ) -> Self {
        let method = message
            .get("method")
            .and_then(Value::as_str)
            .map(safe_method_metadata);
        let request_id = message.get("id").cloned();
        let native_session_id = message
            .get("params")
            .and_then(|params| params.get("sessionId"))
            .and_then(Value::as_str)
            .map(ToString::to_string);
        let redacted = redact_envelope(message);
        let serialized = serde_json::to_string(&redacted).unwrap_or_else(|_| "{}".to_string());
        let byte_len = serialized.len();
        let (redacted_body, truncated) = if byte_len > limit_bytes {
            let mut cut = limit_bytes;
            while cut > 0 && !serialized.is_char_boundary(cut) {
                cut -= 1;
            }
            (serialized[..cut].to_string(), true)
        } else {
            (serialized, false)
        };
        Self {
            direction,
            method,
            request_id,
            native_session_id,
            redacted_body,
            truncated,
            byte_len,
        }
    }

    fn retain_metadata_only(&mut self) {
        let source_truncated = self.truncated;
        self.redacted_body = json!({
            "method": self.method.as_deref(),
            "hasRequestId": self.request_id.is_some(),
            "hasNativeSessionId": self.native_session_id.is_some(),
            "payloadRedacted": true,
            "sourceTruncated": source_truncated,
            "byteLen": self.byte_len,
        })
        .to_string();
        self.truncated = true;
    }
}

/// Redact a wire message before it may enter logs, diagnostics storage or
/// the timeline: sensitive key values are replaced and absolute home paths
/// inside strings are masked. Unknown non-sensitive fields are preserved.
pub(crate) fn redact_envelope(value: &Value) -> Value {
    let home = std::env::var("HOME").ok().filter(|home| home.len() > 1);
    redact_envelope_value(value, home.as_deref())
}

fn redact_envelope_value(value: &Value, home: Option<&str>) -> Value {
    match value {
        Value::Object(object) => Value::Object(
            object
                .iter()
                .map(|(key, value)| {
                    if envelope_key_is_sensitive(key) {
                        (key.clone(), Value::String("[redacted]".to_string()))
                    } else {
                        (key.clone(), redact_envelope_value(value, home))
                    }
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| redact_envelope_value(item, home))
                .collect(),
        ),
        Value::String(text) => {
            let masked = match home {
                Some(home) if text.contains(home) => text.replace(home, "~"),
                _ => text.clone(),
            };
            if crate::looks_sensitive(&masked) {
                Value::String("[redacted]".to_string())
            } else {
                Value::String(masked)
            }
        }
        other => other.clone(),
    }
}

pub(crate) fn safe_method_metadata(method: &str) -> String {
    let method = method.trim();
    if method.is_empty()
        || method.len() > ACP_METHOD_METADATA_LIMIT
        || !method.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '.' | '/' | ':')
        })
    {
        "invalid_method".to_string()
    } else {
        method.to_string()
    }
}

fn envelope_key_is_sensitive(key: &str) -> bool {
    let key = key
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .map(|character| character.to_ascii_lowercase())
        .collect::<String>();
    key.contains("apikey")
        || key.contains("token")
        || key.contains("authorization")
        || key.contains("secret")
        || key.contains("password")
        || key.contains("credential")
        || matches!(
            key.as_str(),
            "env"
                | "headers"
                | "prompt"
                | "content"
                | "rawinput"
                | "rawoutput"
                | "rawpayload"
                | "payload"
                | "sessionid"
                | "nativesessionid"
        )
}

// ---------------------------------------------------------------------------
// Typed decode with raw preservation (§7.3)
// ---------------------------------------------------------------------------

/// A standard (matrix-known) inbound message. The raw `params` stay
/// authoritative for the runtime handlers (quirk 3 in the module docs);
/// `operation` is the typed interpretation of the method.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct StandardAcpMessage {
    pub operation: AcpOperation,
    pub request_id: Option<Value>,
    pub params: Value,
}

#[derive(Clone, PartialEq)]
pub(crate) enum AcpDecodedPayload {
    Standard(StandardAcpMessage),
    Extension {
        method: String,
        params: Value,
    },
    Malformed {
        error: AcpProtocolError,
        detail: String,
    },
}

impl fmt::Debug for AcpDecodedPayload {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Standard(message) => formatter
                .debug_struct("Standard")
                .field("operation", &message.operation)
                .field("has_request_id", &message.request_id.is_some())
                .finish(),
            Self::Extension { method, .. } => formatter
                .debug_struct("Extension")
                .field("method", &safe_method_metadata(method))
                .field("params", &"<redacted>")
                .finish(),
            Self::Malformed { error, .. } => formatter
                .debug_struct("Malformed")
                .field("error_code", &error.kind())
                .finish(),
        }
    }
}

/// Typed interpretation plus the preserved raw envelope (§7.3).
#[derive(Clone, PartialEq)]
pub(crate) struct DecodedAcpMessage {
    pub raw: BoundedRawAcpEnvelope,
    pub decoded: AcpDecodedPayload,
}

impl fmt::Debug for DecodedAcpMessage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DecodedAcpMessage")
            .field("raw", &self.raw)
            .field("decoded", &self.decoded)
            .finish()
    }
}

/// Decode a method-bearing inbound message (request or notification).
/// Unknown methods are classified as `Extension`; structurally invalid
/// messages become `Malformed` with a taxonomy entry. Raw preservation is
/// unconditional.
pub(crate) fn decode_incoming(message: &Value) -> DecodedAcpMessage {
    let mut raw = BoundedRawAcpEnvelope::capture(
        AcpMessageDirection::Incoming,
        message,
        DEFAULT_RAW_ENVELOPE_LIMIT_BYTES,
    );
    let Some(method) = message.get("method").and_then(Value::as_str) else {
        raw.retain_metadata_only();
        return DecodedAcpMessage {
            raw,
            decoded: AcpDecodedPayload::Malformed {
                error: AcpProtocolError::DecodeFailure,
                detail: "message carries no method".to_string(),
            },
        };
    };
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let request_id = message.get("id").cloned();
    let decoded = match AcpOperation::from_method(method) {
        AcpOperation::Extension(method) => {
            raw.retain_metadata_only();
            AcpDecodedPayload::Extension { method, params }
        }
        operation => AcpDecodedPayload::Standard(StandardAcpMessage {
            operation,
            request_id,
            params,
        }),
    };
    DecodedAcpMessage { raw, decoded }
}

// ---------------------------------------------------------------------------
// Stable-core typed builders (§7.1)
// ---------------------------------------------------------------------------

/// Per-agent policy controlling which ACP v1 `1.26.0` client capabilities
/// Vibex advertises during `initialize`.
///
/// Defaults to [`Self::full_v1`] for all Tier 1/2/3 agents while letting any
/// agent dialect selectively opt out without diverging wire builders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientV1CapabilitiesPolicy {
    pub session_notices: bool,
    pub session_compaction: bool,
    pub session_token_usage: bool,
    pub url_elicitation: bool,
    /// Ask for a running command's output as it comes: advertise
    /// `_meta.terminal_output` and `_meta.terminal_output_delta` without the
    /// ACP `terminal` capability.
    ///
    /// For an Agent that runs commands itself and only shows the host their
    /// output (`claude-agent-acp`). Off by default: an Agent that runs
    /// commands through the host's terminal declares it with `terminal_tools`.
    pub streamed_terminal_output: bool,
}

impl ClientV1CapabilitiesPolicy {
    pub const fn full_v1() -> Self {
        Self {
            session_notices: true,
            session_compaction: true,
            session_token_usage: true,
            url_elicitation: true,
            streamed_terminal_output: false,
        }
    }

    pub const fn baseline() -> Self {
        Self {
            session_notices: false,
            session_compaction: false,
            session_token_usage: false,
            url_elicitation: false,
            streamed_terminal_output: false,
        }
    }

    /// This policy, also asking for streamed command output.
    pub const fn with_streamed_terminal_output(mut self) -> Self {
        self.streamed_terminal_output = true;
        self
    }
}

impl Default for ClientV1CapabilitiesPolicy {
    fn default() -> Self {
        Self::full_v1()
    }
}

/// Build `initialize` params through the typed schema using Vibex's default
/// ACP v1 `1.26.0` capability policy, then re-apply the adapter-extension
/// capability keys the current wire requires (quirk 1).
pub(crate) fn build_initialize_params(
    read_text_file: bool,
    write_text_file: bool,
    terminal_tools: bool,
    terminal_auth: bool,
    mcp_servers: bool,
    parameterized_model_picker: bool,
) -> Value {
    build_initialize_params_with_policy(
        read_text_file,
        write_text_file,
        terminal_tools,
        terminal_auth,
        mcp_servers,
        parameterized_model_picker,
        ClientV1CapabilitiesPolicy::full_v1(),
    )
}

/// Build `initialize` params through the typed schema with an explicit
/// [`ClientV1CapabilitiesPolicy`] for per-agent dialect gating.
pub(crate) fn build_initialize_params_with_policy(
    read_text_file: bool,
    write_text_file: bool,
    terminal_tools: bool,
    terminal_auth: bool,
    mcp_servers: bool,
    parameterized_model_picker: bool,
    v1_policy: ClientV1CapabilitiesPolicy,
) -> Value {
    let mut fs = FileSystemCapabilities::new();
    fs.read_text_file = read_text_file;
    fs.write_text_file = write_text_file;
    let mut session = ClientSessionCapabilities::new();
    // ACP 1.6+ gates every `type: "boolean"` config option on the client
    // declaring `session.configOptions.boolean`. Agents MUST fall back to a
    // two-value `select` without it — current claude-agent-acp and codex-acp
    // both read exactly this key before deciding the shape of their Fast mode
    // / ultracode toggles. Vibex renders a Boolean option natively
    // (`SessionRuntimeFeatureKind::Toggle`) and writes it with the tagged
    // `{ configId, type: "boolean", value }` request, so it can advertise the
    // capability; leaving it undeclared silently downgraded those controls to
    // selects.
    session.config_options = Some(
        SessionConfigOptionsCapabilities::new().boolean(BooleanConfigOptionCapabilities::default()),
    );
    if v1_policy.session_notices {
        session.notices = Some(NoticeCapabilities::new());
    }
    if v1_policy.session_compaction {
        session.compaction = Some(CompactionCapabilities::new());
    }
    if v1_policy.session_token_usage {
        session.token_usage = Some(TokenUsageCapabilities::new());
    }
    let mut elicitation = ElicitationCapabilities::new().form(ElicitationFormCapabilities::new());
    if v1_policy.url_elicitation {
        elicitation = elicitation.url(ElicitationUrlCapabilities::new());
    }
    let mut capabilities = ClientCapabilities::new();
    capabilities.fs = fs;
    capabilities.terminal = terminal_tools;
    capabilities.auth = AuthCapabilities::new().terminal(terminal_auth);
    capabilities.session = Some(session);
    capabilities.elicitation = Some(elicitation);
    let mut request = InitializeRequest::new(ProtocolVersion::V1);
    request.client_capabilities = capabilities;
    request.client_info = Some(Implementation::new("vibex", env!("CARGO_PKG_VERSION")));

    let mut params = serde_json::to_value(&request).unwrap_or_else(|_| json!({}));
    // Keep this defensive normalization so a schema serialization change
    // cannot silently add a nullable field to Vibex's frozen wire contract.
    if let Some(client_info) = params.get_mut("clientInfo").and_then(Value::as_object_mut)
        && client_info.get("title") == Some(&Value::Null)
    {
        client_info.remove("title");
    }
    // Adapter-extension capability keys not representable in the stable
    // schema's ClientCapabilities.
    if let Some(capabilities) = params
        .get_mut("clientCapabilities")
        .and_then(Value::as_object_mut)
    {
        capabilities.insert("mcpServers".to_string(), Value::Bool(mcp_servers));
        let terminal_output = terminal_tools || v1_policy.streamed_terminal_output;
        capabilities.insert(
            "meta".to_string(),
            json!({
                "terminal_output": terminal_output,
                "terminal-auth": terminal_auth,
                "mcpServers": mcp_servers
            }),
        );
        // Both spellings are advertised on purpose, and they are not
        // interchangeable. `meta` is the adapter-extension key Vibex already
        // shipped; `_meta` is the spec's reserved key, and the Agents that
        // stream terminal output read the capability from there — DeepSeek
        // Harness gates `_meta.terminal_output` on
        // `clientCapabilities._meta.terminal_output === true` and stays silent
        // without it. Advertising only the extension spelling therefore left
        // the feature permanently off rather than merely degraded.
        let mut reserved_meta = serde_json::Map::new();
        reserved_meta.insert("terminal_output".to_string(), json!(terminal_output));
        if v1_policy.streamed_terminal_output {
            // `claude-agent-acp` polls a running command's output only for a
            // client that appends chunks; without it the output arrives once,
            // with the result.
            reserved_meta.insert("terminal_output_delta".to_string(), json!(true));
        }
        // `terminal-auth` needs the reserved spelling for the same reason
        // `terminal_output` does, and the two are not interchangeable. OpenCode
        // gates its terminal login method on
        // `clientCapabilities._meta["terminal-auth"] === true`; without it the
        // Agent still reports the method, but as a bare `Agent` method whose
        // `authenticate` answers with an empty result and no side effect. Vibex
        // then offers "re-authenticate", runs that no-op, and declares success
        // without ever opening a login. The agent-extension `meta` spelling
        // above does not satisfy OpenCode, and Claude Code reads the reserved
        // key as well.
        reserved_meta.insert("terminal-auth".to_string(), json!(terminal_auth));
        // DeepSeek Harness reads this to relay a subagent's transcript onto the
        // root session, tagging every relayed update with `_meta.dsh.subagent`.
        // Vibex scopes those updates to the child that produced them, so the
        // statement holds for every Agent: one that ignores the key behaves
        // exactly as before. Claude Code's adapter reads the same key and then
        // also forwards a subagent's consolidated text; every subagent chunk
        // carries `_meta.claudeCode.parentToolUseId`, which the runtime turns
        // into the subagent's own rows, so that text is nested under its
        // `Agent` call rather than read as Claude's answer.
        reserved_meta.insert("subagent-transcript".to_string(), json!(true));
        if parameterized_model_picker {
            // Cursor reads the spec's reserved `_meta` (not the plain `meta`
            // extension above) to decide whether each model parameter becomes
            // its own config option instead of a frozen variant id.
            reserved_meta.insert("parameterizedModelPicker".to_string(), json!(true));
        }
        capabilities.insert("_meta".to_string(), Value::Object(reserved_meta));
    }
    params
}

/// Build `authenticate` params through the pinned ACP schema. Callers must
/// first verify that `method_id` was advertised by the same initialize result.
pub(crate) fn build_authenticate_params(method_id: &str) -> Value {
    serde_json::to_value(AuthenticateRequest::new(method_id.to_string()))
        .unwrap_or_else(|_| json!({ "methodId": method_id }))
}

/// Build `logout` params through the pinned ACP schema. The operation remains
/// capability-gated by `agentCapabilities.auth.logout`.
pub(crate) fn build_logout_params() -> Value {
    serde_json::to_value(LogoutRequest::new()).unwrap_or_else(|_| json!({}))
}

/// Build `quota/status` params through the pinned ACP schema. The operation
/// remains capability-gated by `agentCapabilities.quota`.
pub(crate) fn build_quota_status_params() -> Value {
    serde_json::to_value(QuotaStatusRequest::new()).unwrap_or_else(|_| json!({}))
}

/// Build `session/new` params: typed base (`cwd`) plus the local
/// schema-exact `mcpServers` serialization (quirk 2).
pub(crate) fn build_session_new_params(cwd: &Path, mcp_servers: Value) -> Value {
    let request = NewSessionRequest::new(cwd.display().to_string());
    let mut params = serde_json::to_value(&request).unwrap_or_else(|_| json!({}));
    if let Some(object) = params.as_object_mut() {
        object.insert("mcpServers".to_string(), mcp_servers);
    }
    params
}

/// Build `session/load` params (capability-gated; caller must have verified
/// the initialize capability). The primary cwd and additional roots mirror
/// the ACP SessionInfo project scope. Same `mcpServers` quirk as `session/new`.
pub(crate) fn build_session_load_params(
    native_session_id: &str,
    cwd: &Path,
    additional_directories: &[PathBuf],
    mcp_servers: Value,
) -> Value {
    let request =
        LoadSessionRequest::new(SessionId::new(native_session_id), cwd.display().to_string())
            .additional_directories(additional_directories.to_vec());
    let mut params = serde_json::to_value(&request).unwrap_or_else(|_| json!({}));
    if let Some(object) = params.as_object_mut() {
        object.insert("mcpServers".to_string(), mcp_servers);
    }
    params
}

/// Build `session/resume` through the official v1 schema while retaining the
/// existing exact-version/current-generation capability gate at the caller.
pub(crate) fn build_session_resume_params(
    native_session_id: &str,
    cwd: &Path,
    mcp_servers: Value,
) -> Value {
    let request =
        ResumeSessionRequest::new(SessionId::new(native_session_id), cwd.display().to_string());
    let mut params = serde_json::to_value(&request).unwrap_or_else(|_| json!({}));
    if let Some(object) = params.as_object_mut() {
        object.insert("mcpServers".to_string(), mcp_servers);
    }
    params
}

/// Attaches agent-specific `_meta` entries to a session request payload.
///
/// Merges top-level keys when both the payload and `meta` are JSON objects so
/// existing `_meta` namespaces are preserved; otherwise inserts `_meta` as-is.
pub(crate) fn attach_session_request_meta(params: &mut Value, meta: Option<&Value>) {
    let Some(meta) = meta else {
        return;
    };
    let Some(params) = params.as_object_mut() else {
        return;
    };
    if let (Some(existing), Some(incoming)) = (
        params.get_mut("_meta").and_then(Value::as_object_mut),
        meta.as_object(),
    ) {
        for (key, value) in incoming {
            existing.insert(key.clone(), value.clone());
        }
    } else {
        params.insert("_meta".to_string(), meta.clone());
    }
}

/// Build `session/fork` params with the same shape as `session/resume`:
/// `{ sessionId, cwd, mcpServers }`. Fork is not part of the pinned
/// agent-client-protocol schema yet, so the params are assembled directly;
/// Codex dialects override this via the versioned `_meta` extension in
/// [`crate::codex::plan_codex_fork`].
pub(crate) fn build_session_fork_params(
    native_session_id: &str,
    cwd: &Path,
    mcp_servers: Value,
) -> Value {
    json!({
        "sessionId": native_session_id,
        "cwd": cwd.display().to_string(),
        "mcpServers": mcp_servers,
    })
}

/// The inclusive-fork extension version this runtime knows how to request.
///
/// Advertised by an Agent as `agentCapabilities._meta.jetbrains.air.fork`;
/// a request must echo the same version or the Agent answers `-32602` rather
/// than guessing a cut.
pub(crate) const ACP_INCLUSIVE_FORK_VERSION: u32 = 1;

/// Build `session/fork` params that keep one assistant message and drop every
/// later one.
///
/// The extension block is what DeepSeek Harness 0.4.37 reads to cut at
/// `message_id` (its own `<turn>:<step>` id); without it the bridge copies the
/// source's whole committed log instead of cutting.
pub(crate) fn build_inclusive_session_fork_params(
    native_session_id: &str,
    cwd: &Path,
    mcp_servers: Value,
    message_id: &str,
) -> Value {
    let mut params = build_session_fork_params(native_session_id, cwd, mcp_servers);
    if let Some(object) = params.as_object_mut() {
        object.insert(
            "_meta".to_string(),
            json!({
                "jetbrains": {
                    "air": {
                        "fork": {
                            "version": ACP_INCLUSIVE_FORK_VERSION,
                            "messageId": message_id,
                        }
                    }
                }
            }),
        );
    }
    params
}

/// Build `session/prompt` params through the typed `PromptRequest`.
///
/// The runtime assembles content blocks as JSON values; they are decoded into
/// typed [`ContentBlock`]s for validation and re-serialized. If a block does
/// not fit the fixed schema (adapter-specific content), the original blocks
/// pass through unchanged so wire behavior is preserved.
pub(crate) fn build_session_prompt_params(native_session_id: &str, prompt: Vec<Value>) -> Value {
    let typed_blocks: Result<Vec<ContentBlock>, _> = prompt
        .iter()
        .map(|block| serde_json::from_value::<ContentBlock>(block.clone()))
        .collect();
    match typed_blocks {
        Ok(blocks) => {
            let request = PromptRequest::new(SessionId::new(native_session_id), blocks);
            serde_json::to_value(&request)
                .unwrap_or_else(|_| json!({ "sessionId": native_session_id, "prompt": prompt }))
        }
        // Raw preservation gate: never drop adapter-specific content.
        Err(_) => json!({ "sessionId": native_session_id, "prompt": prompt }),
    }
}

/// Build `session/steer` params.
///
/// This is not an ACP core method: Agents that implement it expose it over the
/// extension channel, so nothing in `initialize` announces it and support can
/// only be discovered by asking. The content-block array is the same shape as
/// `session/prompt`'s, and the Agent rejects an empty one as `invalidParams`.
pub(crate) fn build_session_steer_params(
    native_session_id: &str,
    content_blocks: Vec<Value>,
) -> Value {
    json!({
        "sessionId": native_session_id,
        "contentBlocks": content_blocks,
    })
}

/// Build `_session/steering` params.
///
/// The bridge accepts the same content-block array as `session/prompt`, plus a
/// reserved `_meta.steering.idleBehavior`. `promptRequired` asks the agent to
/// report a finished turn as a typed outcome instead of an error, so the
/// caller can fall back to an ordinary `session/prompt`.
pub(crate) fn build_session_steering_params(native_session_id: &str, prompt: Vec<Value>) -> Value {
    let mut params = build_session_prompt_params(native_session_id, prompt);
    if let Some(object) = params.as_object_mut() {
        object.insert(
            "_meta".to_string(),
            json!({ "steering": { "idleBehavior": "promptRequired" } }),
        );
    }
    params
}

/// Build `session/cancel` notification params through the typed schema.
pub(crate) fn build_session_cancel_params(native_session_id: &str) -> Value {
    let notification = CancelNotification::new(SessionId::new(native_session_id));
    serde_json::to_value(&notification)
        .unwrap_or_else(|_| json!({ "sessionId": native_session_id }))
}

/// Typed stable-schema request builder for `session/set_mode`.
pub(crate) fn build_session_set_mode_params(native_session_id: &str, mode_id: &str) -> Value {
    serde_json::to_value(SetSessionModeRequest::new(
        native_session_id.to_string(),
        mode_id.to_string(),
    ))
    .expect("ACP set_mode request is serializable")
}

/// Versioned `session/set_model` request.  ACP adapters in the supported
/// compatibility matrix use this raw envelope even when the pinned schema
/// does not expose a typed request.
pub(crate) fn build_session_set_model_params(native_session_id: &str, model_id: &str) -> Value {
    json!({
        "sessionId": native_session_id,
        "modelId": model_id,
    })
}

/// Typed schema request builder for select-valued `session/set_config_option`.
/// Boolean/string extensions are encoded by the versioned raw path in the
/// session-config planner because the pinned schema feature is intentionally
/// not enabled globally.
pub(crate) fn build_session_set_config_option_params(
    native_session_id: &str,
    config_id: &str,
    value: &str,
) -> Value {
    serde_json::to_value(SetSessionConfigOptionRequest::new(
        native_session_id.to_string(),
        config_id.to_string(),
        value,
    ))
    .expect("ACP set_config_option request is serializable")
}

/// Versioned raw config-option envelope.  This is intentionally separate from
/// the select-only typed builder so boolean/string options cannot be silently
/// coerced into a schema type the adapter did not negotiate.
pub(crate) fn build_session_set_config_option_raw_params(
    native_session_id: &str,
    config_id: &str,
    value: Value,
) -> Value {
    json!({
        "sessionId": native_session_id,
        "configId": config_id,
        "value": value,
    })
}

/// ACP 1.6 boolean option update.
///
/// The `type` discriminator is a sibling of `value`, not part of it: the schema
/// flattens `SessionConfigOptionValue` into the request, so a boolean option is
/// `{ sessionId, configId, type: "boolean", value: true }`. A bare `value: true`
/// is read as a select's value id and answered with `expected string, received
/// boolean`, which fails the whole configuration step even though the setting
/// itself was acceptable.
pub(crate) fn build_session_set_config_option_boolean_params(
    native_session_id: &str,
    config_id: &str,
    value: bool,
) -> Value {
    json!({
        "sessionId": native_session_id,
        "configId": config_id,
        "type": "boolean",
        "value": value,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // §25.1: standard request serialization matches the frozen wire shapes.
    #[test]
    fn typed_initialize_params_match_frozen_wire_shape() {
        let params = build_initialize_params(true, true, false, true, true, false);
        assert_eq!(
            params,
            json!({
                "protocolVersion": 1,
                "clientCapabilities": {
                    "fs": { "readTextFile": true, "writeTextFile": true },
                    "terminal": false,
                    "session": {
                        "compaction": {},
                        "configOptions": { "boolean": {} },
                        "notices": {},
                        "tokenUsage": {}
                    },
                    "elicitation": { "form": {}, "url": {} },
                    "auth": { "terminal": true },
                    "mcpServers": true,
                    "meta": {
                        "terminal_output": false,
                        "terminal-auth": true,
                        "mcpServers": true
                    },
                    "_meta": {
                        "terminal_output": false,
                        "terminal-auth": true,
                        "subagent-transcript": true
                    }
                },
                "clientInfo": {
                    "name": "vibex",
                    "version": env!("CARGO_PKG_VERSION")
                }
            })
        );
    }

    #[test]
    fn v1_capability_policy_selectively_gates_session_and_elicitation_extensions() {
        let baseline = build_initialize_params_with_policy(
            true,
            true,
            false,
            false,
            false,
            false,
            ClientV1CapabilitiesPolicy::baseline(),
        );
        assert_eq!(
            baseline["clientCapabilities"]["session"],
            json!({ "configOptions": { "boolean": {} } })
        );
        assert_eq!(
            baseline["clientCapabilities"]["elicitation"],
            json!({ "form": {} })
        );
        assert_eq!(build_quota_status_params(), json!({}));
    }

    /// ACP 1.6 requires this key before an Agent may send a `type: "boolean"`
    /// config option, and both current `claude-agent-acp` and `codex-acp` read
    /// exactly `session.configOptions.boolean` to decide whether their Fast mode
    /// and ultracode toggles are native switches or two-value selects.
    #[test]
    fn boolean_config_options_are_advertised_unconditionally() {
        for parameterized in [false, true] {
            let capabilities = &build_initialize_params(
                true,
                true,
                false,
                false,
                false,
                parameterized,
            )["clientCapabilities"];
            assert_eq!(
                capabilities["session"]["configOptions"],
                json!({ "boolean": {} }),
                "the capability is not gated on the Agent's dialect"
            );
        }
    }

    /// Cursor reads the spec's reserved `_meta`, so the capability must not be
    /// folded into the plain `meta` extension key above.
    ///
    /// `terminal_output` and `terminal-auth` share that reserved key because
    /// the Agents that stream terminal output or offer a terminal login read
    /// them from there. They are reported even when the feature is off, so that
    /// an Agent cannot mistake silence for a client that never looked.
    #[test]
    fn parameterized_model_picker_is_advertised_through_the_reserved_meta_key() {
        let capabilities =
            &build_initialize_params(true, true, false, false, false, true)["clientCapabilities"];
        assert_eq!(
            capabilities["_meta"],
            json!({
                "terminal_output": false,
                "terminal-auth": false,
                "subagent-transcript": true,
                "parameterizedModelPicker": true
            })
        );
        assert_eq!(capabilities["meta"]["mcpServers"], json!(false));

        let without =
            &build_initialize_params(true, true, false, false, false, false)["clientCapabilities"];
        assert_eq!(
            without["_meta"],
            json!({
                "terminal_output": false,
                "terminal-auth": false,
                "subagent-transcript": true
            }),
            "subagent-transcript is unconditional; the picker stays opt-in"
        );
    }

    /// OpenCode gates its terminal login method on the reserved
    /// `_meta.terminal-auth` key. Advertising only the plain `meta` extension
    /// left its method downgraded to a bare `Agent` method, whose `authenticate`
    /// is a no-op — so "re-authenticate" reported success without a login.
    #[test]
    fn terminal_auth_is_advertised_through_the_reserved_meta_key() {
        let enabled =
            &build_initialize_params(true, true, false, true, false, false)["clientCapabilities"];
        assert_eq!(enabled["_meta"]["terminal-auth"], json!(true));
        assert_eq!(enabled["meta"]["terminal-auth"], json!(true));

        let disabled =
            &build_initialize_params(true, true, false, false, false, false)["clientCapabilities"];
        assert_eq!(
            disabled["_meta"]["terminal-auth"],
            json!(false),
            "the reserved key is reported as an explicit false, never omitted"
        );
    }

    /// A `session/fork` request that names a message must carry the extension
    /// the Agent advertised. The plain shape is the whole-log copy the Agent
    /// performs when the block is absent.
    #[test]
    fn session_fork_params_carry_the_inclusive_cut_only_when_asked() {
        let servers = json!([]);
        assert_eq!(
            build_session_fork_params("native-1", Path::new("/tmp/w"), servers.clone()),
            json!({ "sessionId": "native-1", "cwd": "/tmp/w", "mcpServers": [] })
        );
        assert_eq!(
            build_inclusive_session_fork_params("native-1", Path::new("/tmp/w"), servers, "3:1",),
            json!({
                "sessionId": "native-1",
                "cwd": "/tmp/w",
                "mcpServers": [],
                "_meta": {
                    "jetbrains": {
                        "air": {
                            "fork": { "version": ACP_INCLUSIVE_FORK_VERSION, "messageId": "3:1" }
                        }
                    }
                }
            })
        );
    }

    #[test]
    fn typed_session_new_and_load_params_match_frozen_wire_shape() {
        let servers = json!([{
            "id": "filesystem",
            "name": "Filesystem",
            "transport": "stdio",
            "command": "mcp-server-filesystem",
            "args": ["--root", "/tmp/w"]
        }]);
        assert_eq!(
            build_session_new_params(Path::new("/tmp/w"), servers.clone()),
            json!({ "cwd": "/tmp/w", "mcpServers": servers })
        );
        assert_eq!(
            build_session_load_params("native-1", Path::new("/tmp/w"), &[], servers.clone()),
            json!({ "sessionId": "native-1", "cwd": "/tmp/w", "mcpServers": servers })
        );
        assert_eq!(
            build_session_load_params(
                "native-1",
                Path::new("/tmp/w"),
                &[PathBuf::from("/tmp/extra")],
                json!([]),
            ),
            json!({
                "sessionId": "native-1",
                "cwd": "/tmp/w",
                "additionalDirectories": ["/tmp/extra"],
                "mcpServers": []
            })
        );
        let servers = json!([]);
        assert_eq!(
            build_session_resume_params("native-1", Path::new("/tmp/w"), servers.clone()),
            json!({ "sessionId": "native-1", "cwd": "/tmp/w", "mcpServers": servers })
        );
    }

    #[test]
    fn typed_auth_params_match_frozen_wire_shape() {
        assert_eq!(
            build_authenticate_params("browser-login"),
            json!({ "methodId": "browser-login" })
        );
        assert_eq!(build_logout_params(), json!({}));
    }

    #[cfg(unix)]
    #[test]
    fn typed_session_paths_preserve_the_existing_lossy_wire_encoding() {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        use std::path::PathBuf;

        let cwd = PathBuf::from(OsString::from_vec(b"/tmp/non-utf8-\xff".to_vec()));
        let expected = cwd.display().to_string();
        assert_eq!(build_session_new_params(&cwd, json!([]))["cwd"], expected);
        assert_eq!(
            build_session_load_params("native-1", &cwd, &[], json!([]))["cwd"],
            expected
        );
        assert_eq!(
            build_session_resume_params("native-1", &cwd, json!([]))["cwd"],
            expected
        );
    }

    #[test]
    fn typed_prompt_params_round_trip_standard_content_blocks() {
        let prompt = vec![
            json!({ "type": "text", "text": "hello" }),
            json!({
                "type": "resource_link",
                "uri": "file:///tmp/notes.txt",
                "name": "notes.txt"
            }),
            json!({ "type": "image", "data": "aGk=", "mimeType": "image/png" }),
        ];
        let params = build_session_prompt_params("native-1", prompt.clone());
        assert_eq!(params["sessionId"], "native-1");
        assert_eq!(params["prompt"], Value::Array(prompt));
    }

    #[test]
    fn prompt_params_preserve_non_schema_content_blocks() {
        let prompt = vec![json!({ "type": "adapter_custom", "blob": "x" })];
        let params = build_session_prompt_params("native-1", prompt.clone());
        assert_eq!(params["prompt"], Value::Array(prompt));
    }

    #[test]
    fn typed_cancel_params_match_frozen_wire_shape() {
        assert_eq!(
            build_session_cancel_params("native-1"),
            json!({ "sessionId": "native-1" })
        );
    }

    #[test]
    fn steering_params_carry_prompt_blocks_and_prompt_required_idle_behavior() {
        let params = build_session_steering_params(
            "native-1",
            vec![json!({ "type": "text", "text": "focus on tests" })],
        );
        assert_eq!(
            params,
            json!({
                "sessionId": "native-1",
                "prompt": [{ "type": "text", "text": "focus on tests" }],
                "_meta": { "steering": { "idleBehavior": "promptRequired" } },
            })
        );
    }

    /// `session/steer` names its content array differently from
    /// `session/prompt` and carries no reserved `_meta`: it is an adapter
    /// extension that happens not to be namespaced, so its shape is the
    /// adapter's own rather than the prompt shape under another name.
    #[test]
    fn standard_steer_params_use_the_adapters_own_content_key() {
        let params = build_session_steer_params(
            "native-1",
            vec![json!({ "type": "text", "text": "focus on tests" })],
        );
        assert_eq!(
            params,
            json!({
                "sessionId": "native-1",
                "contentBlocks": [{ "type": "text", "text": "focus on tests" }],
            })
        );
        assert!(params.get("prompt").is_none());
        assert!(params.get("_meta").is_none());
    }

    #[test]
    fn session_config_request_builders_keep_typed_and_raw_shapes_distinct() {
        assert_eq!(
            build_session_set_mode_params("native-1", "review"),
            json!({ "sessionId": "native-1", "modeId": "review" })
        );
        assert_eq!(
            build_session_set_model_params("native-1", "model-b"),
            json!({ "sessionId": "native-1", "modelId": "model-b" })
        );
        assert_eq!(
            build_session_set_config_option_params("native-1", "effort", "high"),
            json!({ "sessionId": "native-1", "configId": "effort", "value": "high" })
        );
        assert_eq!(
            build_session_set_config_option_raw_params("native-1", "approval", json!(true)),
            json!({ "sessionId": "native-1", "configId": "approval", "value": true })
        );
        // ACP 1.6 tags a boolean option's value beside it. Without the tag the
        // Agent reads the value as a select id and answers "expected string,
        // received boolean", which fails the whole configuration step.
        assert_eq!(
            build_session_set_config_option_boolean_params("native-1", "approval", true),
            json!({
                "sessionId": "native-1",
                "configId": "approval",
                "type": "boolean",
                "value": true
            })
        );
        assert_eq!(
            build_session_set_config_option_boolean_params("native-1", "approval", false),
            json!({
                "sessionId": "native-1",
                "configId": "approval",
                "type": "boolean",
                "value": false
            })
        );
    }

    // §25.1: operation matrix agrees with the fixed schema boundary.
    #[test]
    fn baseline_matrix_matches_fixed_schema_boundary() {
        let matrix = baseline_operation_matrix();
        let stability = |operation: &AcpOperation| {
            matrix
                .iter()
                .find(|entry| &entry.operation == operation)
                .map(|entry| entry.stability)
                .unwrap_or_else(|| panic!("matrix missing {operation:?}"))
        };
        for operation in [
            AcpOperation::Initialize,
            AcpOperation::SessionNew,
            AcpOperation::SessionPrompt,
            AcpOperation::SessionCancel,
            AcpOperation::SessionUpdate,
            AcpOperation::PermissionRequest,
            AcpOperation::FsReadTextFile,
            AcpOperation::FsWriteTextFile,
            AcpOperation::TerminalCreate,
            AcpOperation::TerminalKill,
            AcpOperation::TerminalRelease,
            AcpOperation::TerminalOutput,
            AcpOperation::TerminalWaitForExit,
        ] {
            assert_eq!(stability(&operation), AcpOperationStability::StableCore);
        }
        assert_eq!(
            stability(&AcpOperation::SessionLoad),
            AcpOperationStability::CapabilityGated
        );
        assert_eq!(
            stability(&AcpOperation::SessionResume),
            AcpOperationStability::CapabilityGated
        );
        assert_eq!(
            stability(&AcpOperation::SessionSetMode),
            AcpOperationStability::CapabilityGated
        );
        for operation in [
            AcpOperation::SessionFork,
            AcpOperation::SessionSetConfigOption,
            AcpOperation::SessionSetModel,
        ] {
            assert_eq!(
                stability(&operation),
                AcpOperationStability::VersionedUnstable
            );
        }
        for entry in &matrix {
            assert_eq!(entry.source, CapabilitySource::FixedSchema);
            assert_eq!(entry.protocol_version.as_deref(), Some("1"));
        }
    }

    #[test]
    fn method_names_round_trip_through_operation_enum() {
        for entry in baseline_operation_matrix() {
            assert_eq!(
                AcpOperation::from_method(entry.operation.method()),
                entry.operation
            );
        }
        assert_eq!(
            AcpOperation::from_method("_claude/private"),
            AcpOperation::Extension("_claude/private".to_string())
        );
    }

    // §25.1: method-not-found downgrades exactly one operation.
    #[test]
    fn method_not_found_maps_to_single_operation_downgrade() {
        let error = classify_rpc_failure(
            AcpOperation::SessionSetModel,
            "-32601",
            "not found",
            AcpRpcFailureDataKind::Other,
        );
        assert_eq!(
            error,
            AcpProtocolError::MethodNotFound {
                operation: AcpOperation::SessionSetModel
            }
        );
        assert_eq!(error.kind(), "method_not_found");
        let other = classify_rpc_failure(
            AcpOperation::SessionSetModel,
            "-32000",
            "boom",
            AcpRpcFailureDataKind::Other,
        );
        assert_eq!(other.kind(), "agent_reported_error");
    }

    #[test]
    fn structured_missing_rollout_is_restore_resource_not_found() {
        let data = json!({
            "details": "no rollout found for thread id 019f0000-0000-0000-0000-000000000000"
        });
        let data_kind = classify_rpc_failure_data(Some(&data));
        assert_eq!(data_kind, AcpRpcFailureDataKind::ResourceNotFound);
        assert_eq!(
            classify_rpc_failure(
                AcpOperation::SessionResume,
                "-32603",
                "Internal error",
                data_kind,
            ),
            AcpProtocolError::ResourceNotFound {
                operation: AcpOperation::SessionResume
            }
        );
        assert_eq!(
            classify_rpc_failure(
                AcpOperation::SessionPrompt,
                "-32603",
                "Internal error",
                data_kind,
            )
            .kind(),
            "agent_reported_error"
        );
    }

    // §25.1: invalid responses have an explicit classification.
    #[test]
    fn invalid_response_shape_is_classified() {
        let error = AcpProtocolError::InvalidResponseShape {
            operation: AcpOperation::SessionNew,
            detail: "sessionId missing".to_string(),
        };
        assert_eq!(error.kind(), "invalid_response_shape");
    }

    // §25.1: raw envelope keeps unknown fields, redacted and bounded.
    #[test]
    fn raw_envelope_preserves_unknown_fields_and_redacts_sensitive_keys() {
        let message = json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "native-1",
                "unknownFutureField": { "keep": "me" },
                "apiKey": "sk-super-secret",
                "nested": { "authToken": "abc", "plain": "ok" }
            }
        });
        let envelope = BoundedRawAcpEnvelope::capture(
            AcpMessageDirection::Incoming,
            &message,
            DEFAULT_RAW_ENVELOPE_LIMIT_BYTES,
        );
        assert_eq!(envelope.method.as_deref(), Some("session/update"));
        assert_eq!(envelope.native_session_id.as_deref(), Some("native-1"));
        assert!(!envelope.truncated);
        let body: Value = serde_json::from_str(&envelope.redacted_body).unwrap();
        assert_eq!(body["params"]["unknownFutureField"]["keep"], "me");
        assert_eq!(body["params"]["apiKey"], "[redacted]");
        assert_eq!(body["params"]["nested"]["authToken"], "[redacted]");
        assert_eq!(body["params"]["nested"]["plain"], "ok");
        assert!(!envelope.redacted_body.contains("sk-super-secret"));
    }

    #[test]
    fn raw_envelope_masks_home_paths() {
        // SAFETY: test-scoped env mutation.
        unsafe { std::env::set_var("HOME", "/home/vibex-test-user") };
        let message = json!({
            "method": "fs/read_text_file",
            "params": { "path": "/home/vibex-test-user/project/file.rs" }
        });
        let envelope = redact_envelope(&message);
        assert_eq!(envelope["params"]["path"], "~/project/file.rs");
    }

    #[test]
    fn raw_envelope_truncates_with_marker_and_byte_len() {
        let message = json!({
            "method": "session/update",
            "params": { "sessionId": "native-1", "blob": "x".repeat(64 * 1024) }
        });
        let envelope = BoundedRawAcpEnvelope::capture(AcpMessageDirection::Incoming, &message, 512);
        assert!(envelope.truncated);
        assert!(envelope.redacted_body.len() <= 512);
        assert!(envelope.byte_len > 64 * 1024);
        // Identity fields survive truncation.
        assert_eq!(envelope.method.as_deref(), Some("session/update"));
        assert_eq!(envelope.native_session_id.as_deref(), Some("native-1"));
    }

    // §25.1: typed decode preserves raw and classifies extensions.
    #[test]
    fn decode_incoming_classifies_standard_extension_and_malformed() {
        let standard = decode_incoming(&json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": { "sessionId": "native-1", "update": {} }
        }));
        match standard.decoded {
            AcpDecodedPayload::Standard(message) => {
                assert_eq!(message.operation, AcpOperation::SessionUpdate);
                assert_eq!(message.params["sessionId"], "native-1");
            }
            other => panic!("expected standard payload, got {other:?}"),
        }

        let extension = decode_incoming(&json!({
            "jsonrpc": "2.0",
            "method": "_claude/private_stream",
            "params": { "sessionId": "native-1", "blob": true }
        }));
        match extension.decoded {
            AcpDecodedPayload::Extension { method, params } => {
                assert_eq!(method, "_claude/private_stream");
                assert_eq!(params["blob"], true);
            }
            other => panic!("expected extension payload, got {other:?}"),
        }
        assert_eq!(
            extension.raw.method.as_deref(),
            Some("_claude/private_stream")
        );

        let malformed = decode_incoming(&json!({ "jsonrpc": "2.0", "params": {} }));
        match malformed.decoded {
            AcpDecodedPayload::Malformed { error, .. } => {
                assert_eq!(error, AcpProtocolError::DecodeFailure);
            }
            other => panic!("expected malformed payload, got {other:?}"),
        }
    }

    #[test]
    fn usage_limit_failures_are_read_from_structured_error_data() {
        let limit = classify_usage_limit_failure(Some(&json!({
            "errorKind": "rate_limit",
            "resetsAt": "2026-12-22T15:00:00Z"
        })))
        .expect("a rate-limit error kind");
        assert_eq!(limit.resets_at.as_deref(), Some("2026-12-22T15:00:00Z"));
        assert_eq!(
            limit.access_failure_kind("-32003"),
            crate::runtime::ProviderAccessFailureKind::QuotaExceeded
        );
        assert_eq!(
            limit.access_failure_kind("-32603"),
            crate::runtime::ProviderAccessFailureKind::RateLimit
        );

        let epoch = classify_usage_limit_failure(Some(&json!({
            "errorKind": "rate_limit",
            "rateLimit": { "resetsAt": 1_797_588_000 }
        })))
        .expect("a rate-limit error kind");
        assert!(
            epoch
                .resets_at
                .as_deref()
                .is_some_and(|value| value.ends_with('Z'))
        );

        for implausible in [json!(0), json!(-60), json!(1_797_588_000_000_i64)] {
            let limit = classify_usage_limit_failure(Some(&json!({
                "errorKind": "rate_limit",
                "rateLimit": { "resetsAt": implausible }
            })))
            .expect("a rate-limit error kind");
            assert_eq!(limit.resets_at, None, "{implausible} is no reset time");
        }

        let unparseable = classify_usage_limit_failure(Some(&json!({
            "errorKind": "rate_limit",
            "resetsAt": "soon"
        })))
        .expect("a rate-limit error kind");
        assert_eq!(unparseable.resets_at, None);

        assert!(
            classify_usage_limit_failure(Some(&json!({ "errorKind": "server_error" }))).is_none()
        );
        assert!(classify_usage_limit_failure(None).is_none());
    }

    #[test]
    fn attach_session_request_meta_inserts_and_merges_namespaces() {
        let mut params = build_session_new_params(Path::new("/tmp/w"), json!([]));
        attach_session_request_meta(&mut params, None);
        assert!(params.get("_meta").is_none());

        let first = json!({ "existing": { "flag": true } });
        attach_session_request_meta(&mut params, Some(&first));
        assert_eq!(params["_meta"], first);

        let second = json!({ "antigravity": { "disabledTools": ["run_workflow"] } });
        attach_session_request_meta(&mut params, Some(&second));
        assert_eq!(
            params["_meta"],
            json!({
                "existing": { "flag": true },
                "antigravity": { "disabledTools": ["run_workflow"] },
            })
        );
    }
}
