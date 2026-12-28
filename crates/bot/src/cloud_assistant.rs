//! Pure domain policies, redaction gates, URL validation, echo normalization,
//! and handoff formatting for third-party hosted Cloud Assistants.

use std::net::IpAddr;

use vibex_core::{
    BotBackingKind, BotRecord, BotTimelineEventKind, BotTimelineEventPayload,
    CLOUD_ASSISTANT_MAX_HANDOFF_RESULT_BYTES, CloudAssistantAccountId,
    CloudAssistantApprovalOption, CloudAssistantHandoffCardPayload, CloudAssistantHandoffRecord,
    VibexError, VibexResult, VibexSessionId,
};

use crate::home_fs::sha256_hex;
use crate::provenance::ProvenanceEnvelope;
use crate::redaction::{find_secret_matches, redact_secrets};

/// Enforces the hard invariant that Cloud Assistant Bots cannot host local
/// coding sessions, managed worktrees, ACP runtime switches, or local routines.
pub fn assert_not_cloud_assistant_coding_target(bot: &BotRecord) -> VibexResult<()> {
    if bot.backing_kind == BotBackingKind::CloudAssistant {
        return Err(VibexError::capability(
            "cloud_assistant_coding_unsupported",
            format!(
                "Bot '{}' is backed by an external Cloud Assistant and cannot run local coding sessions or worktrees",
                bot.name
            ),
        ));
    }
    Ok(())
}

/// Outcome of scanning an outbound local-Bot -> Cloud Assistant handoff for secrets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudOutboundRedactionDecision {
    pub sanitized_prompt: String,
    pub sanitized_summary: String,
    pub redaction_warning: bool,
    pub matched_rule_ids: Vec<&'static str>,
}

/// Scans and pre-masks outbound handoff text before it can leave the local host.
///
/// Any match forces explicit owner review (`ApproveHandoffSend`) regardless of
/// whether a `(source_bot, target_account)` auto-approve grant exists.
pub fn evaluate_cloud_handoff_redaction(
    prompt: &str,
    summary: &str,
) -> CloudOutboundRedactionDecision {
    let mut rules: Vec<&'static str> = find_secret_matches(prompt)
        .into_iter()
        .chain(find_secret_matches(summary))
        .map(|m| m.rule_id)
        .collect();
    rules.sort_unstable();
    rules.dedup();

    if rules.is_empty() {
        return CloudOutboundRedactionDecision {
            sanitized_prompt: prompt.to_string(),
            sanitized_summary: summary.to_string(),
            redaction_warning: false,
            matched_rule_ids: Vec::new(),
        };
    }

    let prompt_redacted = redact_secrets(prompt);
    let summary_redacted = redact_secrets(summary);
    CloudOutboundRedactionDecision {
        sanitized_prompt: prompt_redacted.sanitized,
        sanitized_summary: summary_redacted.sanitized,
        redaction_warning: true,
        matched_rule_ids: rules,
    }
}

/// Narrows approval options during delegated handoffs (`once_only == true`) so
/// a delegated job cannot permanently widen permissions on the user's cloud account.
pub fn narrow_cloud_approval_options(
    options: &[CloudAssistantApprovalOption],
    once_only: bool,
) -> Vec<CloudAssistantApprovalOption> {
    if !once_only {
        return options.to_vec();
    }
    let single_use: Vec<CloudAssistantApprovalOption> = options
        .iter()
        .filter(|option| option.kind.is_single_use())
        .cloned()
        .collect();
    if single_use.iter().any(|option| option.kind.is_allow()) {
        single_use
    } else {
        options.to_vec()
    }
}

/// Normalizes whitespace and hashes outbound user text for deterministic echo matching.
pub fn normalize_cloud_echo_text_sha256(text: &str) -> String {
    let normalized: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    sha256_hex(normalized.as_bytes())
}

/// Truncates UTF-8 text safely at a char boundary so payloads stay within wire budgets.
pub fn truncate_utf8_bytes(input: &str, max_bytes: usize) -> String {
    if input.len() <= max_bytes {
        return input.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = input[..end].to_string();
    out.push('…');
    out
}

/// Returns `true` when an IP address is globally routable (not loopback, private,
/// link-local, unspecified, documentation, or multicast).
pub fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let octets = v4.octets();
            let is_cgnat = octets[0] == 100 && (octets[1] & 0b1100_0000) == 0b0100_0000;
            let is_benchmark = octets[0] == 198 && (octets[1] == 18 || octets[1] == 19);
            !v4.is_private()
                && !v4.is_loopback()
                && !v4.is_link_local()
                && !v4.is_broadcast()
                && !v4.is_documentation()
                && !v4.is_multicast()
                && !v4.is_unspecified()
                && !is_cgnat
                && !is_benchmark
                && octets[0] != 0
        }
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_public_ip(IpAddr::V4(mapped));
            }
            let segs = v6.segments();
            let is_unique_local = (segs[0] & 0xfe00) == 0xfc00;
            let is_link_local = (segs[0] & 0xffc0) == 0xfe80;
            let is_doc = segs[0] == 0x2001 && segs[1] == 0x0db8;
            !v6.is_loopback()
                && !v6.is_unspecified()
                && !v6.is_multicast()
                && !is_unique_local
                && !is_link_local
                && !is_doc
        }
    }
}

/// Validates a third-party external URL (e.g. `answer_there` deep link or attachment URL):
/// requires `https://`, rejects embedded credentials (`user@host`), rejects loopback/local
/// hostnames and non-public IP literals.
pub fn validate_public_https_url(raw: &str) -> VibexResult<String> {
    let trimmed = raw.trim();
    let Some(rest) = trimmed.strip_prefix("https://") else {
        return Err(VibexError::permission(
            "cloud_assistant_ssrf_blocked",
            "external URL must use https://",
        ));
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() || authority.contains('@') {
        return Err(VibexError::permission(
            "cloud_assistant_ssrf_blocked",
            "external URL must not contain empty host or embedded credentials",
        ));
    }

    let host = if let Some(after_bracket) = authority.strip_prefix('[') {
        let Some(end_bracket) = after_bracket.find(']') else {
            return Err(VibexError::permission(
                "cloud_assistant_ssrf_blocked",
                "malformed IPv6 host in external URL",
            ));
        };
        &after_bracket[..end_bracket]
    } else {
        authority.split(':').next().unwrap_or("")
    };

    let lower = host.trim_end_matches('.').to_ascii_lowercase();
    if lower.is_empty()
        || lower == "localhost"
        || lower.ends_with(".localhost")
        || lower.ends_with(".local")
        || lower.ends_with(".internal")
        || lower.ends_with(".home.arpa")
    {
        return Err(VibexError::permission(
            "cloud_assistant_ssrf_blocked",
            "private or local hostnames are forbidden for Cloud Assistant URLs",
        ));
    }
    if let Ok(ip) = lower.parse::<IpAddr>()
        && !is_public_ip(ip)
    {
        return Err(VibexError::permission(
            "cloud_assistant_ssrf_blocked",
            "non-public IP address is forbidden for Cloud Assistant URLs",
        ));
    }
    Ok(trimmed.to_string())
}

/// Formats the host-enforced `InfoOnly` return prompt that wakes an initiating
/// local Bot once a Cloud Assistant handoff settles.
pub fn format_cloud_handoff_return_wake_prompt(
    cloud_bot_name: &str,
    account_id: &CloudAssistantAccountId,
    handoff: &CloudAssistantHandoffRecord,
) -> String {
    let summary = handoff
        .result_summary
        .as_deref()
        .map(|s| truncate_utf8_bytes(s, CLOUD_ASSISTANT_MAX_HANDOFF_RESULT_BYTES))
        .unwrap_or_else(|| {
            handoff.failure_message.clone().unwrap_or_else(|| {
                format!("Handoff ended with status: {}", handoff.phase.as_db_str())
            })
        });
    let body = format!(
        "Cloud Assistant handoff \"{title}\" ({handoff_id}) settled with status `{phase}`.\n\nResult summary:\n{summary}",
        title = handoff.title,
        handoff_id = handoff.handoff_id,
        phase = handoff.phase.as_db_str(),
    );
    ProvenanceEnvelope::from_cloud_assistant(
        cloud_bot_name,
        account_id.as_str(),
        "cloud_assistant_handoff_result",
        body,
    )
    .format_for_prompt()
}

/// Builds the inline `BotTimelineEventPayload` for a local Bot's collapsible
/// Cloud Assistant Handoff Card.
pub fn build_cloud_handoff_timeline_event(
    handoff: &CloudAssistantHandoffRecord,
    target_bot_name: &str,
    connector_display_name: &str,
    cloud_session_id: Option<VibexSessionId>,
) -> BotTimelineEventPayload {
    let card = CloudAssistantHandoffCardPayload {
        handoff_id: handoff.handoff_id.clone(),
        target_account_id: handoff.target_account_id.clone(),
        target_bot_id: handoff.target_bot_id.clone(),
        target_bot_name: target_bot_name.to_string(),
        connector_display_name: connector_display_name.to_string(),
        cloud_session_id,
        phase: handoff.phase,
        title: handoff.title.clone(),
        outbound_prompt: handoff.outbound_prompt.clone(),
        result_summary: handoff.result_summary.clone(),
        failure_message: handoff.failure_message.clone(),
        redaction_warning: handoff.redaction_warning,
        updated_at_ms: handoff.updated_at_ms,
    };
    BotTimelineEventPayload {
        kind: BotTimelineEventKind::CloudAssistantHandoffCard,
        bot_id: Some(handoff.target_bot_id.clone()),
        bot_name: Some(target_bot_name.to_string()),
        task_id: None,
        title: Some(handoff.title.clone()),
        detail: serde_json::to_string(&card).ok(),
        avatar: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::CloudAssistantApprovalOptionKind;

    #[test]
    fn outbound_redaction_flags_and_masks_secrets() {
        let clean = evaluate_cloud_handoff_redaction("Research OAuth PKCE RFC 7636", "Context ok");
        assert!(!clean.redaction_warning);
        assert!(clean.matched_rule_ids.is_empty());

        let leaky = evaluate_cloud_handoff_redaction(
            "Check account with key sk-proj-abcdefghijklmnopqrstuvwxyz1234",
            "",
        );
        assert!(leaky.redaction_warning);
        assert!(leaky.sanitized_prompt.contains("[REDACTED"));
        assert!(!leaky.sanitized_prompt.contains("sk-proj-"));
    }

    #[test]
    fn narrow_approval_options_strips_persistent_grants_when_once_only() {
        let options = vec![
            CloudAssistantApprovalOption {
                id: "allow_once".to_string(),
                label: None,
                kind: CloudAssistantApprovalOptionKind::AllowOnce,
            },
            CloudAssistantApprovalOption {
                id: "allow_always".to_string(),
                label: None,
                kind: CloudAssistantApprovalOptionKind::AllowAlways,
            },
            CloudAssistantApprovalOption {
                id: "reject_once".to_string(),
                label: None,
                kind: CloudAssistantApprovalOptionKind::RejectOnce,
            },
        ];
        let narrowed = narrow_cloud_approval_options(&options, true);
        assert_eq!(narrowed.len(), 2);
        assert!(narrowed.iter().all(|o| o.kind.is_single_use()));
        assert_eq!(narrow_cloud_approval_options(&options, false).len(), 3);
    }

    #[test]
    fn public_https_url_validator_blocks_ssrf_targets() {
        assert!(validate_public_https_url("https://manus.im/app").is_ok());
        assert!(validate_public_https_url("http://manus.im/app").is_err());
        assert!(validate_public_https_url("https://127.0.0.1/secret").is_err());
        assert!(validate_public_https_url("https://169.254.169.254/latest/meta-data").is_err());
        assert!(validate_public_https_url("https://10.0.0.5/internal").is_err());
        assert!(validate_public_https_url("https://localhost:8080/a").is_err());
        assert!(validate_public_https_url("https://user:pass@manus.im/a").is_err());
        assert!(validate_public_https_url("https://[::1]/a").is_err());
    }

    #[test]
    fn echo_hash_normalizes_whitespace() {
        assert_eq!(
            normalize_cloud_echo_text_sha256("hello   world\n\t!"),
            normalize_cloud_echo_text_sha256(" hello world ! ")
        );
    }
}
