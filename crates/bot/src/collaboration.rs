//! Bot-to-Bot three-semantic collaboration policy, Worker anti-escalation
//! guard, active teammate steering selection, and dual stall/loop circuit
//! breaker (`P3-T01`).

use vibex_core::{BotId, BotPeerMessageKind, BotStallReason, VibexSessionId};

/// Consecutive zero-tool continuations before triggering `failed(stalled)`.
pub const BOT_STALL_MAX_ZERO_TOOL_CONTINUATIONS: u32 = 2;

/// Consecutive identical error signatures before triggering `failed(stalled)`.
pub const BOT_STALL_MAX_IDENTICAL_ERRORS: u32 = 3;

/// Identity of the caller attempting a Bot-to-Bot collaboration message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BotPeerCallerRole {
    /// A top-level Manager Bot (home or thread session owned by a Bot).
    ManagerBot { bot_id: BotId },
    /// A delegated coding Worker child session launched by a Manager Bot.
    WorkerSession {
        owner_bot_id: BotId,
        parent_session_id: VibexSessionId,
    },
    /// Human operator triggering a collaboration action directly from the UI.
    Human,
}

/// Host-enforced decision for a Bot-to-Bot collaboration request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BotPeerPolicyDecision {
    /// Transfer/delegate a task to the target Manager Bot.
    AllowHandoff {
        wake_target: bool,
        prefer_steer: bool,
    },
    /// Read-only consultation that must not mutate files or trigger side effects.
    AllowConsultReadOnly {
        wake_target: bool,
        prefer_steer: bool,
        read_only_instruction: String,
    },
    /// Write an Item/status summary only; never wake the receiving Bot.
    RecordStatusOnlyNoWake,
    /// Reject the request at the host boundary.
    Reject { code: &'static str, reason: String },
}

/// Evaluates the three-semantic collaboration rules (`handoff` / `consult` /
/// `status`) and host-level Worker anti-escalation guard.
pub fn evaluate_peer_collaboration(
    caller: &BotPeerCallerRole,
    target_bot_id: &BotId,
    kind: BotPeerMessageKind,
    target_has_active_turn: bool,
    prefer_steer: bool,
) -> BotPeerPolicyDecision {
    match caller {
        BotPeerCallerRole::ManagerBot { bot_id } if bot_id == target_bot_id => {
            return BotPeerPolicyDecision::Reject {
                code: "cannot_collaborate_with_self",
                reason: "A Bot cannot send a peer collaboration message to itself.".to_string(),
            };
        }
        BotPeerCallerRole::WorkerSession { owner_bot_id, .. } => match kind {
            BotPeerMessageKind::Handoff => {
                return BotPeerPolicyDecision::Reject {
                    code: "worker_cannot_handoff_to_bot",
                    reason: "Delegated Worker sessions cannot hand off work directly to another Bot; report back to the owning Manager Bot instead.".to_string(),
                };
            }
            BotPeerMessageKind::Consult | BotPeerMessageKind::Status
                if owner_bot_id != target_bot_id =>
            {
                return BotPeerPolicyDecision::Reject {
                    code: "worker_cannot_contact_other_bot",
                    reason: "Delegated Worker sessions may only report status or consult their owning Manager Bot.".to_string(),
                };
            }
            BotPeerMessageKind::Consult | BotPeerMessageKind::Status => {}
        },
        BotPeerCallerRole::ManagerBot { .. } | BotPeerCallerRole::Human => {}
    }

    let should_steer = prefer_steer && target_has_active_turn;
    match kind {
        BotPeerMessageKind::Status => BotPeerPolicyDecision::RecordStatusOnlyNoWake,
        BotPeerMessageKind::Consult => BotPeerPolicyDecision::AllowConsultReadOnly {
            wake_target: true,
            prefer_steer: should_steer,
            read_only_instruction: "READ-ONLY CONSULT: Answer from existing context or read-only inspection only. Do not edit files, create commits, push branches, run mutating commands, or spawn external side effects.".to_string(),
        },
        BotPeerMessageKind::Handoff => BotPeerPolicyDecision::AllowHandoff {
            wake_target: true,
            prefer_steer: should_steer,
        },
    }
}

/// Tracks dual anti-loop stall conditions for autonomous Bot/Worker loops.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BotStallTracker {
    consecutive_zero_tool_continuations: u32,
    last_error_signature: Option<String>,
    consecutive_same_error: u32,
}

impl BotStallTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records an autonomous continuation turn and returns `Some(ZeroToolContinuations)`
    /// once 2 consecutive continuations make zero productive tool calls.
    pub fn record_continuation(&mut self, productive_tool_calls: usize) -> Option<BotStallReason> {
        if productive_tool_calls > 0 {
            self.consecutive_zero_tool_continuations = 0;
            return None;
        }
        self.consecutive_zero_tool_continuations =
            self.consecutive_zero_tool_continuations.saturating_add(1);
        if self.consecutive_zero_tool_continuations >= BOT_STALL_MAX_ZERO_TOOL_CONTINUATIONS {
            Some(BotStallReason::ZeroToolContinuations)
        } else {
            None
        }
    }

    /// Records a turn error and returns `Some(RepeatedIdenticalError)` once the
    /// same normalized error signature occurs 3 times in a row.
    pub fn record_error(&mut self, error_text: &str) -> Option<BotStallReason> {
        let signature = normalize_error_signature(error_text);
        if signature.is_empty() {
            return None;
        }
        if self.last_error_signature.as_deref() == Some(signature.as_str()) {
            self.consecutive_same_error = self.consecutive_same_error.saturating_add(1);
        } else {
            self.last_error_signature = Some(signature);
            self.consecutive_same_error = 1;
        }
        if self.consecutive_same_error >= BOT_STALL_MAX_IDENTICAL_ERRORS {
            Some(BotStallReason::RepeatedIdenticalError)
        } else {
            None
        }
    }

    /// Resets error streak after a clean, non-error turn.
    pub fn record_success(&mut self) {
        self.last_error_signature = None;
        self.consecutive_same_error = 0;
    }

    pub fn zero_tool_streak(&self) -> u32 {
        self.consecutive_zero_tool_continuations
    }

    pub fn repeated_error_streak(&self) -> u32 {
        self.consecutive_same_error
    }
}

/// Normalizes an error string into a stable signature for loop detection.
pub fn normalize_error_signature(error_text: &str) -> String {
    let first_line = error_text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    let collapsed: String = first_line
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    collapsed.chars().take(160).collect()
}

/// Formats a concise `failed(stalled)` summary for Item / timeline reporting.
pub fn format_stalled_summary(reason: BotStallReason, detail: &str) -> String {
    let label = match reason {
        BotStallReason::ZeroToolContinuations => {
            "2 consecutive continuations made zero productive tool calls"
        }
        BotStallReason::RepeatedIdenticalError => {
            "3 consecutive attempts produced the same error signature"
        }
    };
    let trimmed = detail.trim();
    if trimmed.is_empty() {
        format!("failed(stalled): {label}")
    } else {
        format!("failed(stalled): {label} ({trimmed})")
    }
}

/// Rejection returned by [`validate_peer_collaboration_envelope`] when a
/// cross-instance collaboration envelope violates hop or cycle invariants.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerEnvelopeGuardError {
    pub code: &'static str,
    pub reason: String,
}

/// Validates an inbound cross-instance [`vibex_core::PeerCollaborationEnvelope`]
/// against hop-count limits (default 3, hard cap 5) and `visited_nodes` cycle
/// detection before waking the target Bot.
pub fn validate_peer_collaboration_envelope(
    envelope: &vibex_core::PeerCollaborationEnvelope,
    local_instance_id: &str,
    target_bot_id: &BotId,
) -> Result<(), PeerEnvelopeGuardError> {
    if envelope.trace_id.trim().is_empty() || envelope.idempotency_key.trim().is_empty() {
        return Err(PeerEnvelopeGuardError {
            code: "peer_collaboration_envelope_invalid",
            reason: "Peer collaboration envelope requires non-empty trace_id and idempotency_key."
                .to_string(),
        });
    }
    let effective_max = envelope.effective_max_hops();
    if envelope.hop_count >= effective_max {
        return Err(PeerEnvelopeGuardError {
            code: "peer_collaboration_hop_limit_exceeded",
            reason: format!(
                "Cross-instance collaboration hop limit exceeded (hop_count={}, max_hops={effective_max}).",
                envelope.hop_count
            ),
        });
    }
    let target_node =
        vibex_core::PeerCollaborationEnvelope::node_key(local_instance_id, target_bot_id);
    if envelope
        .visited_nodes
        .iter()
        .any(|node| node == &target_node)
    {
        return Err(PeerEnvelopeGuardError {
            code: "peer_collaboration_cycle_detected",
            reason: format!(
                "Cross-instance collaboration cycle detected: target node '{target_node}' is already in visited_nodes."
            ),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_messages_never_wake_target_bot() {
        let b1 = BotId::new();
        let b2 = BotId::new();
        let decision = evaluate_peer_collaboration(
            &BotPeerCallerRole::ManagerBot { bot_id: b1 },
            &b2,
            BotPeerMessageKind::Status,
            true,
            true,
        );
        assert_eq!(decision, BotPeerPolicyDecision::RecordStatusOnlyNoWake);
    }

    #[test]
    fn worker_cannot_handoff_to_another_bot_or_self_owner() {
        let owner = BotId::new();
        let other = BotId::new();
        let worker_caller = BotPeerCallerRole::WorkerSession {
            owner_bot_id: owner.clone(),
            parent_session_id: VibexSessionId::new(),
        };

        let escalated = evaluate_peer_collaboration(
            &worker_caller,
            &other,
            BotPeerMessageKind::Handoff,
            false,
            true,
        );
        assert!(matches!(
            escalated,
            BotPeerPolicyDecision::Reject {
                code: "worker_cannot_handoff_to_bot",
                ..
            }
        ));

        let cross_consult = evaluate_peer_collaboration(
            &worker_caller,
            &other,
            BotPeerMessageKind::Consult,
            false,
            true,
        );
        assert!(matches!(
            cross_consult,
            BotPeerPolicyDecision::Reject {
                code: "worker_cannot_contact_other_bot",
                ..
            }
        ));

        let owner_status = evaluate_peer_collaboration(
            &worker_caller,
            &owner,
            BotPeerMessageKind::Status,
            false,
            true,
        );
        assert_eq!(owner_status, BotPeerPolicyDecision::RecordStatusOnlyNoWake);
    }

    #[test]
    fn handoff_prefers_steer_when_target_is_active_and_consult_enforces_read_only() {
        let b1 = BotId::new();
        let b2 = BotId::new();
        let caller = BotPeerCallerRole::ManagerBot { bot_id: b1 };

        let handoff =
            evaluate_peer_collaboration(&caller, &b2, BotPeerMessageKind::Handoff, true, true);
        assert_eq!(
            handoff,
            BotPeerPolicyDecision::AllowHandoff {
                wake_target: true,
                prefer_steer: true,
            }
        );

        let consult =
            evaluate_peer_collaboration(&caller, &b2, BotPeerMessageKind::Consult, false, true);
        match consult {
            BotPeerPolicyDecision::AllowConsultReadOnly {
                wake_target,
                prefer_steer,
                read_only_instruction,
            } => {
                assert!(wake_target);
                assert!(!prefer_steer);
                assert!(read_only_instruction.contains("READ-ONLY CONSULT"));
            }
            other => panic!("expected read-only consult decision, got {other:?}"),
        }
    }

    #[test]
    fn stall_tracker_trips_on_two_zero_tool_continuations_and_resets_on_progress() {
        let mut tracker = BotStallTracker::new();
        assert_eq!(tracker.record_continuation(0), None);
        assert_eq!(
            tracker.record_continuation(0),
            Some(BotStallReason::ZeroToolContinuations)
        );
        assert_eq!(tracker.record_continuation(2), None);
        assert_eq!(tracker.zero_tool_streak(), 0);
        assert_eq!(tracker.record_continuation(0), None);
    }

    #[test]
    fn stall_tracker_trips_on_three_identical_errors_and_formats_stalled_status() {
        let mut tracker = BotStallTracker::new();
        assert_eq!(tracker.record_error("Permission denied: /etc/hosts"), None);
        assert_eq!(
            tracker.record_error("  permission   DENIED: /etc/hosts\nextra trace"),
            None
        );
        let tripped = tracker.record_error("PERMISSION DENIED: /etc/hosts");
        assert_eq!(tripped, Some(BotStallReason::RepeatedIdenticalError));
        let summary = format_stalled_summary(tripped.unwrap(), "shell_exec");
        assert!(summary.starts_with("failed(stalled):"));

        tracker.record_success();
        assert_eq!(tracker.repeated_error_streak(), 0);
    }

    #[test]
    fn peer_envelope_guard_enforces_hop_limit_hard_cap_and_cycle_detection() {
        let bot_a = BotId::new();
        let bot_b = BotId::new();
        let bot_c = BotId::new();
        let root = vibex_core::PeerCollaborationEnvelope::new_root(
            "trace-1".to_string(),
            "idem-1".to_string(),
            "inst-a".to_string(),
            bot_a.clone(),
            "BotA".to_string(),
            vibex_core::BotInputAuthority::Owner,
            None,
        );

        // First hop to inst-b/bot_b succeeds.
        assert!(validate_peer_collaboration_envelope(&root, "inst-b", &bot_b).is_ok());

        // Cycle back to inst-a/bot_a is rejected.
        let hop1 = root.next_hop("inst-b", &bot_b);
        let cycle_err = validate_peer_collaboration_envelope(&hop1, "inst-a", &bot_a).unwrap_err();
        assert_eq!(cycle_err.code, "peer_collaboration_cycle_detected");

        // Hop limit (default 3) rejects hop_count == 3.
        let mut at_limit = root.clone();
        at_limit.hop_count = 3;
        let hop_err =
            validate_peer_collaboration_envelope(&at_limit, "inst-c", &bot_c).unwrap_err();
        assert_eq!(hop_err.code, "peer_collaboration_hop_limit_exceeded");

        // Caller requesting max_hops=99 is clamped to hard cap 5.
        let mut oversized = root;
        oversized.max_hops = 99;
        oversized.hop_count = 5;
        let cap_err =
            validate_peer_collaboration_envelope(&oversized, "inst-c", &bot_c).unwrap_err();
        assert_eq!(cap_err.code, "peer_collaboration_hop_limit_exceeded");
    }
}
