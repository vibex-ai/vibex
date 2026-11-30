//! ACP session restore planning and failure classification.
//!
//! This module is deliberately provider-neutral at its public boundary. It
//! decides which restore operations may be probed for one exact process
//! generation; the runtime supplies the wire executor and owns attachment
//! fences.

use std::collections::BTreeMap;

use vibex_core::{
    AgentSessionRestoreAttempt, AgentSessionRestoreCompatibility,
    AgentSessionRestoreCompatibilityKey, AgentSessionRestoreMethod, AgentSessionRestoreOutcome,
    AgentSessionRestoreResult, RestoreIncompatibilityReason, VibexError,
};

use crate::protocol::{AcpOperation, AcpOperationStability, AcpWireEncoding, CapabilitySource};
use crate::registry::{CapabilitySupport, RestorePolicy};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreCapabilityEvidence {
    pub support: CapabilitySupport,
    pub source: CapabilitySource,
    pub encoding: AcpWireEncoding,
    pub stability: AcpOperationStability,
    pub compatibility_identity: String,
    pub activation_generation: i64,
}

impl RestoreCapabilityEvidence {
    pub fn supported_for(&self, compatibility_identity: &str, generation: i64) -> bool {
        self.support == CapabilitySupport::Supported
            && self.compatibility_identity == compatibility_identity
            && self.activation_generation == generation
            && matches!(
                self.source,
                CapabilitySource::NegotiatedRuntime | CapabilitySource::ObservedRuntime
            )
    }

    pub fn unsupported_for(&self, compatibility_identity: &str, generation: i64) -> bool {
        self.support == CapabilitySupport::Unsupported
            && self.compatibility_identity == compatibility_identity
            && self.activation_generation == generation
    }
}

pub type RestoreCapabilityMap = BTreeMap<AgentSessionRestoreMethod, RestoreCapabilityEvidence>;

fn capability_for(
    capabilities: &RestoreCapabilityMap,
    method: AgentSessionRestoreMethod,
) -> Option<&RestoreCapabilityEvidence> {
    capabilities.get(&method)
}

/// Resolves exact identities and current-generation capability evidence. Static
/// descriptors and unknown values can only produce `ProbeRequired`.
pub fn resolve_restore_compatibility(
    source: &AgentSessionRestoreCompatibilityKey,
    target: &AgentSessionRestoreCompatibilityKey,
    capabilities: &RestoreCapabilityMap,
    generation: i64,
) -> AgentSessionRestoreCompatibility {
    if source.agent_id != target.agent_id {
        return AgentSessionRestoreCompatibility::Incompatible {
            reason: RestoreIncompatibilityReason::AgentMismatch,
        };
    }
    if source.auth_source != target.auth_source {
        return AgentSessionRestoreCompatibility::Incompatible {
            reason: RestoreIncompatibilityReason::AuthSourceMismatch,
        };
    }
    if source.auth_source_revision != target.auth_source_revision {
        return AgentSessionRestoreCompatibility::Incompatible {
            reason: RestoreIncompatibilityReason::AuthSourceRevisionMismatch,
        };
    }
    if source.native_state_home_id != target.native_state_home_id {
        return AgentSessionRestoreCompatibility::Incompatible {
            reason: RestoreIncompatibilityReason::NativeStateHomeMismatch,
        };
    }
    if source.adapter_compatibility_identity != target.adapter_compatibility_identity {
        return AgentSessionRestoreCompatibility::Incompatible {
            reason: RestoreIncompatibilityReason::AdapterCompatibilityMismatch,
        };
    }
    if source.agent_state_format_identity != target.agent_state_format_identity {
        return AgentSessionRestoreCompatibility::Incompatible {
            reason: RestoreIncompatibilityReason::AgentStateFormatMismatch,
        };
    }
    if source.provider_resume_identity != target.provider_resume_identity {
        return AgentSessionRestoreCompatibility::Incompatible {
            reason: RestoreIncompatibilityReason::ProviderResumeIdentityMismatch,
        };
    }
    if source.workspace_identity != target.workspace_identity {
        return AgentSessionRestoreCompatibility::Incompatible {
            reason: RestoreIncompatibilityReason::WorkspaceMismatch,
        };
    }
    if source.native_session_id.is_empty() {
        return AgentSessionRestoreCompatibility::Incompatible {
            reason: RestoreIncompatibilityReason::MissingIdentity,
        };
    }

    let identity = target.adapter_compatibility_identity.as_str();
    let mut negotiated_supported = Vec::new();
    let mut probe_methods = Vec::new();
    let mut explicitly_unsupported = 0;
    for method in [
        AgentSessionRestoreMethod::Resume,
        AgentSessionRestoreMethod::Load,
    ] {
        match capability_for(capabilities, method) {
            Some(evidence) if evidence.supported_for(identity, generation) => {
                negotiated_supported.push(method);
            }
            Some(evidence) if evidence.unsupported_for(identity, generation) => {
                explicitly_unsupported += 1;
            }
            Some(_) | None => probe_methods.push(method),
        }
    }
    if !negotiated_supported.is_empty() {
        return AgentSessionRestoreCompatibility::Compatible;
    }
    if !probe_methods.is_empty() {
        return AgentSessionRestoreCompatibility::ProbeRequired {
            allowed_methods: probe_methods,
        };
    }
    if explicitly_unsupported == 2 {
        AgentSessionRestoreCompatibility::Incompatible {
            reason: RestoreIncompatibilityReason::CapabilityUnavailable,
        }
    } else {
        AgentSessionRestoreCompatibility::ProbeRequired {
            allowed_methods: vec![
                AgentSessionRestoreMethod::Resume,
                AgentSessionRestoreMethod::Load,
            ],
        }
    }
}

pub fn operation_for_method(method: AgentSessionRestoreMethod) -> AcpOperation {
    match method {
        AgentSessionRestoreMethod::Resume => AcpOperation::SessionResume,
        AgentSessionRestoreMethod::Load => AcpOperation::SessionLoad,
        AgentSessionRestoreMethod::New => AcpOperation::SessionNew,
    }
}

pub fn encoding_name(encoding: AcpWireEncoding) -> &'static str {
    match encoding {
        AcpWireEncoding::Typed => "typed",
        AcpWireEncoding::VersionedRaw => "versioned_raw",
        AcpWireEncoding::ExtensionCodec => "extension_codec",
    }
}

/// A deterministic candidate order. `new` is never included unless explicitly
/// enabled by the caller; a load/resume miss remains observable as NotFound.
pub fn restore_methods(policy: RestorePolicy) -> Vec<AgentSessionRestoreMethod> {
    match policy {
        RestorePolicy::LoadThenNew => vec![AgentSessionRestoreMethod::Load],
        RestorePolicy::ResumeThenLoadThenNew => vec![
            AgentSessionRestoreMethod::Resume,
            AgentSessionRestoreMethod::Load,
        ],
    }
}

fn restore_error_text(error: &VibexError) -> String {
    let code = error.code.to_ascii_lowercase();
    let diagnostics = error
        .diagnostics
        .iter()
        .filter(|entry| {
            !entry.key.eq_ignore_ascii_case("stderrsummary")
                && !entry.key.eq_ignore_ascii_case("stderr_summary")
        })
        .map(|entry| entry.value.to_ascii_lowercase())
        .collect::<Vec<_>>()
        .join(" ");
    format!("{code} {diagnostics}")
}

fn is_transient_restore_text(text: &str) -> bool {
    [
        "timeout",
        "timed out",
        "transport",
        "process_exited",
        "network connection failed",
        "socket operation failed",
        "eof occurred in violation of protocol",
        "ssleoferror",
        "sslerror",
        "tls handshake",
        "ssl handshake",
        "httpsconnectionpool",
        "httpconnectionpool",
        "max retries exceeded",
        "connection reset",
        "connection refused",
        "connection aborted",
        "connection closed",
        "remote disconnected",
        "remotedisconnected",
        "broken pipe",
        "proxyerror",
        "proxy error",
        "name or service not known",
        "temporary failure in name resolution",
        "nodename nor servname",
        "getaddrinfo failed",
        "could not resolve host",
        "failed to resolve",
        "dns resolution",
        "dns lookup",
        "temporarily unavailable",
        "service unavailable",
        "bad gateway",
        "gateway timeout",
        "502 bad gateway",
        "503 service unavailable",
        "504 gateway timeout",
        "econnreset",
        "econnrefused",
        "etimedout",
        "ehostunreach",
        "enetunreach",
        "epipe",
    ]
    .iter()
    .any(|needle| text.contains(needle))
}

fn is_explicit_auth_code(code: &str) -> bool {
    matches!(
        code,
        "acp_auth_required"
            | "acp_restore_authentication_required"
            | "provider_authentication_required"
            | "agent_authentication_required"
            | "runtime_switch_authentication_required"
            | "authentication_required"
            | "auth_required"
    )
}

fn is_local_filesystem_permission_error(text: &str) -> bool {
    let has_fs_context = [
        "mkdir ",
        "failed to create workspace folder",
        "failed to create directory",
        "failed to open file",
        "cannot create directory",
        "eacces",
        "os error 13",
    ]
    .iter()
    .any(|needle| text.contains(needle));
    has_fs_context
        && (text.contains("permission denied")
            || text.contains("permission_denied")
            || text.contains("access denied")
            || text.contains("eacces")
            || text.contains("os error 13"))
}

fn is_auth_required_text(text: &str) -> bool {
    if is_local_filesystem_permission_error(text) {
        return false;
    }
    [
        "auth_required",
        "authentication_required",
        "authentication required",
        "auth required",
        "not authenticated",
        "unauthenticated",
        "not logged in",
        "login required",
        "please log in",
        "please login",
        "unauthorized",
        "permission denied",
        "permission_denied",
        "access denied",
        "access_denied",
        "forbidden",
        "invalid credentials",
        "invalid_grant",
        "token expired",
        "token revoked",
        "expired token",
        "revoked token",
    ]
    .iter()
    .any(|needle| text.contains(needle))
}

pub fn classify_restore_error(error: &VibexError) -> AgentSessionRestoreOutcome {
    let code = error.code.to_ascii_lowercase();
    let text = restore_error_text(error);
    if text.contains("method_not_found")
        || text.contains("method not found")
        || text.contains("unsupported")
        || matches!(error.category, vibex_core::ErrorCategory::Capability)
    {
        AgentSessionRestoreOutcome::Unsupported
    } else if text.contains("not_found")
        || text.contains("not found")
        || text.contains("session_missing")
        || text.contains("unknown_session")
        || text.contains("unknown session")
    {
        AgentSessionRestoreOutcome::NotFound
    } else if matches!(error.category, vibex_core::ErrorCategory::Process)
        || is_transient_restore_text(&text)
    {
        AgentSessionRestoreOutcome::TransientFailure
    } else if matches!(error.category, vibex_core::ErrorCategory::Permission)
        || is_explicit_auth_code(&code)
        || is_auth_required_text(&text)
    {
        AgentSessionRestoreOutcome::AuthenticationRequired
    } else {
        AgentSessionRestoreOutcome::FatalFailure
    }
}

/// Whether a failed `session/resume` or `session/load` attempt is a transient
/// RPC failure on a still-live adapter process that is safe to retry in place.
///
/// Process-level failures (timeouts, unexpected exits, broken stdio transport)
/// are excluded so callers do not stall behind dead or wedged child processes.
pub fn is_retryable_restore_transient_error(error: &VibexError) -> bool {
    error.code == "acp_rpc_error"
        && !matches!(error.category, vibex_core::ErrorCategory::Process)
        && classify_restore_error(error) == AgentSessionRestoreOutcome::TransientFailure
}

pub fn result_for_failure(
    compatibility: AgentSessionRestoreCompatibility,
    method: AgentSessionRestoreMethod,
    encoding: Option<AcpWireEncoding>,
    source: Option<CapabilitySource>,
    error: &VibexError,
    activation_generation: i64,
) -> AgentSessionRestoreResult {
    let outcome = classify_restore_error(error);
    AgentSessionRestoreResult {
        outcome,
        compatibility,
        attempts: vec![AgentSessionRestoreAttempt {
            method,
            encoding: encoding.map(encoding_name).map(str::to_string),
            capability_source: source.map(|value| format!("{value:?}").to_ascii_lowercase()),
            outcome,
            error_code: Some(error.code.chars().take(80).collect()),
        }],
        method: Some(method),
        encoding: encoding.map(encoding_name).map(str::to_string),
        capability_source: source.map(|value| format!("{value:?}").to_ascii_lowercase()),
        error_code: Some(error.code.chars().take(80).collect()),
        activation_generation,
        fresh_allowed: matches!(
            outcome,
            AgentSessionRestoreOutcome::NotFound | AgentSessionRestoreOutcome::Unsupported
        ),
    }
}

pub fn result_for_success(
    compatibility: AgentSessionRestoreCompatibility,
    method: AgentSessionRestoreMethod,
    evidence: &RestoreCapabilityEvidence,
    activation_generation: i64,
) -> AgentSessionRestoreResult {
    let outcome = match method {
        AgentSessionRestoreMethod::Resume => AgentSessionRestoreOutcome::Resumed,
        AgentSessionRestoreMethod::Load => AgentSessionRestoreOutcome::Loaded,
        AgentSessionRestoreMethod::New => AgentSessionRestoreOutcome::FatalFailure,
    };
    let encoding = encoding_name(evidence.encoding).to_string();
    let capability_source = format!("{:?}", evidence.source).to_ascii_lowercase();
    AgentSessionRestoreResult {
        outcome,
        compatibility,
        attempts: vec![AgentSessionRestoreAttempt {
            method,
            encoding: Some(encoding.clone()),
            capability_source: Some(capability_source.clone()),
            outcome,
            error_code: None,
        }],
        method: Some(method),
        encoding: Some(encoding),
        capability_source: Some(capability_source),
        error_code: None,
        activation_generation,
        fresh_allowed: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{AgentId, NativeStateHomeId, ProviderProfileId, RuntimeAuthSource};

    fn key(workspace: &str) -> AgentSessionRestoreCompatibilityKey {
        AgentSessionRestoreCompatibilityKey::new(
            AgentId::parse("codex").unwrap(),
            RuntimeAuthSource::provider_profile(ProviderProfileId::parse("provider_test").unwrap()),
            1,
            "native-1",
            NativeStateHomeId::parse("statehome_test").unwrap(),
            "codex-acp@v1",
            Some("state-v1".to_string()),
            "resume-v1",
            workspace,
        )
        .unwrap()
    }

    fn evidence(
        method: AgentSessionRestoreMethod,
        support: CapabilitySupport,
    ) -> (AgentSessionRestoreMethod, RestoreCapabilityEvidence) {
        (
            method,
            RestoreCapabilityEvidence {
                support,
                source: CapabilitySource::NegotiatedRuntime,
                encoding: AcpWireEncoding::Typed,
                stability: AcpOperationStability::CapabilityGated,
                compatibility_identity: "codex-acp@v1".to_string(),
                activation_generation: 3,
            },
        )
    }

    #[test]
    fn resolver_requires_exact_identity_and_generation_evidence() {
        let source = key("workspace:/repo");
        let target = key("workspace:/repo");
        let compatible = BTreeMap::from([evidence(
            AgentSessionRestoreMethod::Load,
            CapabilitySupport::Supported,
        )]);
        assert_eq!(
            resolve_restore_compatibility(&source, &target, &compatible, 3),
            AgentSessionRestoreCompatibility::Compatible
        );
        assert!(matches!(
            resolve_restore_compatibility(&source, &key("workspace:/other"), &compatible, 3),
            AgentSessionRestoreCompatibility::Incompatible {
                reason: RestoreIncompatibilityReason::WorkspaceMismatch
            }
        ));
        assert!(matches!(
            resolve_restore_compatibility(&source, &target, &compatible, 4),
            AgentSessionRestoreCompatibility::ProbeRequired { .. }
        ));
    }

    #[test]
    fn resolver_reports_each_stable_incompatibility_reason() {
        let source = key("workspace:/repo");
        let compatible = BTreeMap::from([evidence(
            AgentSessionRestoreMethod::Load,
            CapabilitySupport::Supported,
        )]);
        let cases = [
            (
                {
                    let mut target = source.clone();
                    target.agent_id = AgentId::parse("claude").unwrap();
                    target
                },
                RestoreIncompatibilityReason::AgentMismatch,
            ),
            (
                {
                    let mut target = source.clone();
                    target.auth_source =
                        RuntimeAuthSource::provider_profile(ProviderProfileId::new());
                    target
                },
                RestoreIncompatibilityReason::AuthSourceMismatch,
            ),
            (
                {
                    let mut target = source.clone();
                    target.auth_source_revision += 1;
                    target
                },
                RestoreIncompatibilityReason::AuthSourceRevisionMismatch,
            ),
            (
                {
                    let mut target = source.clone();
                    target.native_state_home_id =
                        NativeStateHomeId::parse("statehome_other").unwrap();
                    target
                },
                RestoreIncompatibilityReason::NativeStateHomeMismatch,
            ),
            (
                {
                    let mut target = source.clone();
                    target.adapter_compatibility_identity = "codex-acp@v2".to_string();
                    target
                },
                RestoreIncompatibilityReason::AdapterCompatibilityMismatch,
            ),
            (
                {
                    let mut target = source.clone();
                    target.agent_state_format_identity = Some("state-v2".to_string());
                    target
                },
                RestoreIncompatibilityReason::AgentStateFormatMismatch,
            ),
            (
                {
                    let mut target = source.clone();
                    target.provider_resume_identity = "resume-v2".to_string();
                    target
                },
                RestoreIncompatibilityReason::ProviderResumeIdentityMismatch,
            ),
            (
                key("workspace:/other"),
                RestoreIncompatibilityReason::WorkspaceMismatch,
            ),
        ];
        for (target, reason) in cases {
            assert_eq!(
                resolve_restore_compatibility(&source, &target, &compatible, 3),
                AgentSessionRestoreCompatibility::Incompatible { reason }
            );
        }

        let mut missing = source.clone();
        missing.native_session_id.clear();
        assert_eq!(
            resolve_restore_compatibility(&missing, &source, &compatible, 3),
            AgentSessionRestoreCompatibility::Incompatible {
                reason: RestoreIncompatibilityReason::MissingIdentity
            }
        );

        let unsupported = BTreeMap::from([
            evidence(
                AgentSessionRestoreMethod::Resume,
                CapabilitySupport::Unsupported,
            ),
            evidence(
                AgentSessionRestoreMethod::Load,
                CapabilitySupport::Unsupported,
            ),
        ]);
        assert_eq!(
            resolve_restore_compatibility(&source, &source, &unsupported, 3),
            AgentSessionRestoreCompatibility::Incompatible {
                reason: RestoreIncompatibilityReason::CapabilityUnavailable
            }
        );
    }

    #[test]
    fn unknown_and_static_capabilities_require_probe() {
        let source = key("workspace:/repo");
        let target = key("workspace:/repo");
        let static_evidence = RestoreCapabilityEvidence {
            support: CapabilitySupport::Supported,
            source: CapabilitySource::VersionedRegistry,
            encoding: AcpWireEncoding::Typed,
            stability: AcpOperationStability::CapabilityGated,
            compatibility_identity: "codex-acp@v1".to_string(),
            activation_generation: 3,
        };
        let capabilities = BTreeMap::from([(AgentSessionRestoreMethod::Resume, static_evidence)]);
        assert!(matches!(
            resolve_restore_compatibility(&source, &target, &capabilities, 3),
            AgentSessionRestoreCompatibility::ProbeRequired { .. }
        ));
    }

    #[test]
    fn error_classes_do_not_collapse_fatal_or_auth_into_fresh() {
        let auth = VibexError::provider("acp_auth_required", "authentication required");
        assert_eq!(
            classify_restore_error(&auth),
            AgentSessionRestoreOutcome::AuthenticationRequired
        );
        assert!(
            !result_for_failure(
                AgentSessionRestoreCompatibility::Compatible,
                AgentSessionRestoreMethod::Load,
                None,
                None,
                &auth,
                1
            )
            .fresh_allowed
        );
        let timeout = VibexError::process("acp_request_timeout", "timed out");
        assert_eq!(
            classify_restore_error(&timeout),
            AgentSessionRestoreOutcome::TransientFailure
        );
        let missing = VibexError::provider("session_not_found", "not found");
        assert!(
            result_for_failure(
                AgentSessionRestoreCompatibility::Compatible,
                AgentSessionRestoreMethod::Load,
                None,
                None,
                &missing,
                1
            )
            .fresh_allowed
        );
        let structured_missing =
            VibexError::provider("acp_rpc_error", "ACP agent returned a JSON-RPC error")
                .with_diagnostic("protocolErrorKind", "resource_not_found")
                .with_diagnostic("rpcMessage", "Internal error");
        assert_eq!(
            classify_restore_error(&structured_missing),
            AgentSessionRestoreOutcome::NotFound
        );
    }

    #[test]
    fn transient_network_and_oauth_ssl_errors_classify_as_transient_and_retryable() {
        let ccpa_ssl_eof =
            VibexError::provider("acp_rpc_error", "ACP agent returned a JSON-RPC error")
                .with_diagnostic("method", "session/resume")
                .with_diagnostic("rpcCode", "-32603")
                .with_diagnostic(
                    "rpcMessage",
                    "Internal error: Network connection failed to CCPA API: EOF occurred in violation of protocol (_ssl.c:1105)",
                )
                .with_diagnostic(
                    "stderrSummary",
                    "I0417 11:41:04.000000 auth_store.go:199] Using file-based secret storage",
                );
        assert_eq!(
            classify_restore_error(&ccpa_ssl_eof),
            AgentSessionRestoreOutcome::TransientFailure
        );
        assert!(is_retryable_restore_transient_error(&ccpa_ssl_eof));

        let oauth_ssl_eof =
            VibexError::provider("acp_rpc_error", "ACP agent returned a JSON-RPC error")
                .with_diagnostic("method", "session/resume")
                .with_diagnostic("rpcCode", "-32603")
                .with_diagnostic(
                    "rpcMessage",
                    "Internal error: HTTPSConnectionPool(host='oauth2.googleapis.com', port=443): Max retries exceeded with url: /token (Caused by SSLError(SSLEOFError(8, 'EOF occurred in violation of protocol (_ssl.c:1105)')))",
                )
                .with_diagnostic(
                    "stderrSummary",
                    "I0417 11:41:33.000000 auth_store.go:199] Using file-based secret storage",
                );
        assert_eq!(
            classify_restore_error(&oauth_ssl_eof),
            AgentSessionRestoreOutcome::TransientFailure
        );
        assert!(is_retryable_restore_transient_error(&oauth_ssl_eof));
    }

    #[test]
    fn noisy_stderr_auth_mentions_do_not_misclassify_process_or_fatal_failures() {
        let process_timeout = VibexError::process(
            "acp_request_timeout",
            "ACP agent did not answer the JSON-RPC request in time",
        )
        .with_diagnostic(
            "stderrSummary",
            "I0417 11:41:04.000000 auth_store.go:199] Using file-based secret storage",
        );
        assert_eq!(
            classify_restore_error(&process_timeout),
            AgentSessionRestoreOutcome::TransientFailure
        );
        assert!(!is_retryable_restore_transient_error(&process_timeout));

        let generic_provider_error =
            VibexError::provider("acp_rpc_error", "ACP agent returned a JSON-RPC error")
                .with_diagnostic(
                    "rpcMessage",
                    "Internal error: unexpected database corruption",
                )
                .with_diagnostic(
                    "stderrSummary",
                    "I0417 11:41:04.000000 auth_store.go:199] Using file-based secret storage",
                );
        assert_eq!(
            classify_restore_error(&generic_provider_error),
            AgentSessionRestoreOutcome::FatalFailure
        );
        assert!(!is_retryable_restore_transient_error(
            &generic_provider_error
        ));

        let real_auth =
            VibexError::provider("acp_rpc_error", "ACP agent returned a JSON-RPC error")
                .with_diagnostic("rpcCode", "-32003")
                .with_diagnostic("rpcMessage", "permission denied");
        assert_eq!(
            classify_restore_error(&real_auth),
            AgentSessionRestoreOutcome::AuthenticationRequired
        );
        assert!(!is_retryable_restore_transient_error(&real_auth));

        let local_mkdir_denied =
            VibexError::provider("acp_rpc_error", "ACP agent returned a JSON-RPC error")
                .with_diagnostic(
                    "rpcMessage",
                    "Internal error: Failed to create agent: failed to create workspace folder \"file:///home/source/repo\": mkdir /home/source: permission denied",
                );
        assert_eq!(
            classify_restore_error(&local_mkdir_denied),
            AgentSessionRestoreOutcome::FatalFailure
        );
    }
}
