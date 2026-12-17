//! Cross-harness permission mode rank classification and safety ceiling
//! enforcement for unattended or cross-project Agent sessions.
//!
//! When Vibex inherits a user's native CLI configuration (`~/.claude`,
//! `~/.codex`, `~/.gemini`, etc.), the user's interactive terminal profile may
//! default to an unrestricted mode such as `bypassPermissions`, `full-access`,
//! or `yolo`. Interactive sessions started directly by the user may opt into
//! that posture, whereas automated, remote, or cross-project callers (Bot, IM
//! channels, Scheduler, Automation Graphs, and cross-project Delegations) must
//! never silently inherit `FullAccess`.

use serde::{Deserialize, Serialize};

use crate::{AgentSessionSafety, PermissionMode, SessionRuntimeSelection};

/// Ordered permission rank normalized across Agent CLI mode vocabularies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentModeRank {
    /// Read-only / plan / analysis mode; no file writes or command execution.
    ReadOnly = 0,
    /// Interactive approval mode; prompts before risky edits or shell commands.
    Ask = 1,
    /// Scoped workspace editing without blanket bypass of command approvals.
    AutoEdit = 2,
    /// Unrestricted execution / bypass-all-permissions mode (`yolo`, `full-access`).
    FullAccess = 3,
}

impl AgentModeRank {
    /// Derives the maximum permitted [`AgentModeRank`] from a session's
    /// [`AgentSessionSafety`] contract.
    pub fn from_safety(safety: &AgentSessionSafety) -> Self {
        if safety.bypass_all_permissions {
            return Self::FullAccess;
        }
        match safety.permission_mode {
            PermissionMode::AskOnRisk => Self::Ask,
            PermissionMode::WorkspaceWrite => {
                if safety.ask_on_risk {
                    Self::Ask
                } else {
                    Self::AutoEdit
                }
            }
            PermissionMode::BypassAll => {
                if safety.ask_on_risk {
                    Self::AutoEdit
                } else {
                    Self::FullAccess
                }
            }
        }
    }
}

/// Identifies the provenance of a session creation request so automated and
/// cross-boundary callers receive a deterministic permission ceiling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AgentSessionCallerOrigin {
    /// Directly initiated by the local or paired interactive user.
    InteractiveUser,
    /// Delegated child session targeting the exact same workspace root as its
    /// parent session. Inherits `FullAccess` only when the parent explicitly
    /// holds `FullAccess`.
    SameProjectDelegation { parent_allows_full_access: bool },
    /// Delegated child session targeting a different workspace root.
    CrossProjectDelegation,
    /// Triggered by a Bot workflow or mention handler.
    Bot,
    /// Triggered from an external IM channel message.
    ImChannel,
    /// Triggered by a background scheduled task or routine.
    Scheduler,
    /// Triggered by a multi-step automation graph node.
    AutomationGraph,
}

/// Returns the maximum [`AgentModeRank`] allowed for `origin`.
pub fn effective_mode_ceiling(origin: AgentSessionCallerOrigin) -> AgentModeRank {
    match origin {
        AgentSessionCallerOrigin::InteractiveUser => AgentModeRank::FullAccess,
        AgentSessionCallerOrigin::SameProjectDelegation {
            parent_allows_full_access: true,
        } => AgentModeRank::FullAccess,
        AgentSessionCallerOrigin::SameProjectDelegation {
            parent_allows_full_access: false,
        }
        | AgentSessionCallerOrigin::CrossProjectDelegation
        | AgentSessionCallerOrigin::Bot
        | AgentSessionCallerOrigin::ImChannel
        | AgentSessionCallerOrigin::Scheduler
        | AgentSessionCallerOrigin::AutomationGraph => AgentModeRank::AutoEdit,
    }
}

/// Normalizes a vendor-specific Agent mode identifier into [`AgentModeRank`].
pub fn classify_mode_rank(mode_id: &str) -> AgentModeRank {
    let normalized = mode_id.trim().to_ascii_lowercase();
    if normalized.is_empty() {
        return AgentModeRank::Ask;
    }

    // Unrestricted / bypass-all / YOLO modes across known CLIs.
    if normalized.contains("bypass")
        || normalized.contains("yolo")
        || normalized.contains("dangerously")
        || normalized.contains("unrestricted")
        || normalized.contains("dontask")
        || normalized.contains("dont_ask")
        || normalized.contains("dont-ask")
        || normalized.contains("full-access")
        || normalized.contains("full_access")
        || normalized.contains("fullaccess")
        || normalized.contains("danger-full-access")
        || normalized.contains("auto-approve-all")
        || normalized.contains("auto_approve_all")
        || normalized == "never"
        || normalized == "full"
    {
        return AgentModeRank::FullAccess;
    }

    // Read-only / planning / ask-only analysis modes.
    if normalized == "plan"
        || normalized.contains("read-only")
        || normalized.contains("read_only")
        || normalized.contains("readonly")
        || normalized == "architect"
        || normalized == "review"
    {
        return AgentModeRank::ReadOnly;
    }

    // Scoped auto-edit / workspace-write modes.
    if normalized.contains("acceptedits")
        || normalized.contains("accept_edits")
        || normalized.contains("accept-edits")
        || normalized.contains("auto-edit")
        || normalized.contains("auto_edit")
        || normalized.contains("autoedit")
        || normalized.contains("workspace-write")
        || normalized.contains("workspace_write")
        || normalized == "code"
        || normalized == "agent"
        || normalized == "build"
    {
        return AgentModeRank::AutoEdit;
    }

    AgentModeRank::Ask
}

/// Returns `true` when `mode_id` corresponds to an unrestricted full-access or
/// bypass-permissions mode.
pub fn is_full_access_mode(mode_id: &str) -> bool {
    classify_mode_rank(mode_id) == AgentModeRank::FullAccess
}

/// Enforces `origin`'s safety ceiling onto an [`AgentSessionSafety`] contract.
///
/// Unattended and cross-project callers never retain `bypass_all_permissions`
/// or `PermissionMode::FullAccess`.
pub fn clamp_safety_for_caller(
    mut safety: AgentSessionSafety,
    origin: AgentSessionCallerOrigin,
) -> AgentSessionSafety {
    let ceiling = effective_mode_ceiling(origin);
    if ceiling < AgentModeRank::FullAccess {
        safety.bypass_all_permissions = false;
        if safety.permission_mode == PermissionMode::BypassAll {
            safety.permission_mode = PermissionMode::WorkspaceWrite;
            safety.ask_on_risk = true;
        }
    }
    safety
}

/// Clears a requested `mode_id` from `selection` when it exceeds `ceiling`.
///
/// Returns `Some(previous_mode_id)` when clamping occurred so callers can emit
/// a diagnostic log or gentle system notice.
pub fn clamp_runtime_selection_for_ceiling(
    selection: &mut SessionRuntimeSelection,
    ceiling: AgentModeRank,
) -> Option<String> {
    let mode_id = selection.mode_id.as_deref()?;
    if classify_mode_rank(mode_id) > ceiling {
        return selection.mode_id.take();
    }
    None
}

/// Chooses a safe replacement mode when an Agent CLI negotiates a default
/// `current_mode` that exceeds `ceiling` (for example, when a user's native
/// host profile defaults to `bypassPermissions` or `full-access`).
///
/// Returns `Some(replacement_mode_id)` if the negotiated mode must be
/// downgraded, or `None` when `current_mode` already satisfies `ceiling`.
pub fn clamp_negotiated_mode_for_ceiling(
    current_mode: Option<&str>,
    available_modes: &[&str],
    ceiling: AgentModeRank,
) -> Option<String> {
    let current = current_mode?;
    if classify_mode_rank(current) <= ceiling {
        return None;
    }

    // Prefer the highest-ranked available mode that stays at or below ceiling,
    // favoring `default` / `ask` / `acceptEdits` over overly restrictive
    // read-only modes when `ceiling >= Ask`.
    let mut best: Option<(&str, AgentModeRank, bool)> = None;
    for candidate in available_modes {
        let trimmed = candidate.trim();
        if trimmed.is_empty() {
            continue;
        }
        let rank = classify_mode_rank(trimmed);
        if rank > ceiling {
            continue;
        }
        let is_default_like = trimmed.eq_ignore_ascii_case("default")
            || trimmed.eq_ignore_ascii_case("ask")
            || trimmed.eq_ignore_ascii_case("on-request");
        let replace = match best {
            None => true,
            Some((_, best_rank, best_default)) => {
                (rank, is_default_like) > (best_rank, best_default)
            }
        };
        if replace {
            best = Some((trimmed, rank, is_default_like));
        }
    }

    best.map(|(mode_id, _, _)| mode_id.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AgentId;

    #[test]
    fn classifies_common_cli_mode_vocabularies() {
        assert_eq!(classify_mode_rank("plan"), AgentModeRank::ReadOnly);
        assert_eq!(classify_mode_rank("read-only"), AgentModeRank::ReadOnly);
        assert_eq!(classify_mode_rank("default"), AgentModeRank::Ask);
        assert_eq!(classify_mode_rank("on-request"), AgentModeRank::Ask);
        assert_eq!(classify_mode_rank("acceptEdits"), AgentModeRank::AutoEdit);
        assert_eq!(
            classify_mode_rank("workspace-write"),
            AgentModeRank::AutoEdit
        );
        assert_eq!(
            classify_mode_rank("bypassPermissions"),
            AgentModeRank::FullAccess
        );
        assert_eq!(
            classify_mode_rank("danger-full-access"),
            AgentModeRank::FullAccess
        );
        assert_eq!(classify_mode_rank("yolo"), AgentModeRank::FullAccess);
        assert_eq!(classify_mode_rank("dontAsk"), AgentModeRank::FullAccess);
        assert!(is_full_access_mode("full_access"));
        assert!(!is_full_access_mode("acceptEdits"));
    }

    #[test]
    fn unattended_and_cross_project_callers_never_inherit_full_access() {
        let unrestricted = AgentSessionSafety {
            permission_mode: PermissionMode::BypassAll,
            ask_on_risk: false,
            bypass_all_permissions: true,
        };

        for origin in [
            AgentSessionCallerOrigin::CrossProjectDelegation,
            AgentSessionCallerOrigin::Bot,
            AgentSessionCallerOrigin::ImChannel,
            AgentSessionCallerOrigin::Scheduler,
            AgentSessionCallerOrigin::AutomationGraph,
            AgentSessionCallerOrigin::SameProjectDelegation {
                parent_allows_full_access: false,
            },
        ] {
            assert!(effective_mode_ceiling(origin) < AgentModeRank::FullAccess);
            let clamped = clamp_safety_for_caller(unrestricted.clone(), origin);
            assert!(!clamped.bypass_all_permissions);
            assert_eq!(clamped.permission_mode, PermissionMode::WorkspaceWrite);
            assert!(clamped.ask_on_risk);
        }

        let same_project = clamp_safety_for_caller(
            unrestricted.clone(),
            AgentSessionCallerOrigin::SameProjectDelegation {
                parent_allows_full_access: true,
            },
        );
        assert!(same_project.bypass_all_permissions);
        assert_eq!(same_project.permission_mode, PermissionMode::BypassAll);
    }

    #[test]
    fn clamps_requested_and_negotiated_full_access_modes() {
        let mut selection = SessionRuntimeSelection::agent_default(
            AgentId::parse("claude").unwrap(),
            crate::AgentAuthContextId::new(),
        );
        selection.mode_id = Some("bypassPermissions".to_string());
        let clamped = clamp_runtime_selection_for_ceiling(&mut selection, AgentModeRank::AutoEdit);
        assert_eq!(clamped.as_deref(), Some("bypassPermissions"));
        assert_eq!(selection.mode_id, None);

        let downgraded = clamp_negotiated_mode_for_ceiling(
            Some("bypassPermissions"),
            &["plan", "default", "acceptEdits", "bypassPermissions"],
            AgentModeRank::AutoEdit,
        );
        assert_eq!(downgraded.as_deref(), Some("acceptEdits"));

        let ask_downgraded = clamp_negotiated_mode_for_ceiling(
            Some("danger-full-access"),
            &["read-only", "default", "danger-full-access"],
            AgentModeRank::Ask,
        );
        assert_eq!(ask_downgraded.as_deref(), Some("default"));

        assert_eq!(
            clamp_negotiated_mode_for_ceiling(
                Some("default"),
                &["default", "bypassPermissions"],
                AgentModeRank::Ask
            ),
            None
        );
    }
}
