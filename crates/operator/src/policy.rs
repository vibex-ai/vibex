//! Approval policy evaluation for Operator permission and elicitation resolutions.

use vibex_core::{
    ElicitationResolutionAction, OperatorApprovalDecision, OperatorApprovalPolicy,
    OperatorApprovalRule, PermissionRequest, PermissionResponseKind, VibexError, VibexResult,
    normalize_workspace_path_str,
};

/// Evaluates whether an operator principal's approval policy permits resolving
/// `permission` with `response` for `(workspace_root, agent_id)`.
///
/// Rules:
/// - `PermissionResponseKind::Deny` is always allowed so an operator can always
///   fail-closed on risky actions.
/// - When `policy` is `None`:
///   - `AllowOnce` is permitted (subject to `approvals.resolve` scope already checked).
///   - `AllowSession` is rejected unless an explicit policy rule grants
///     `allow_session_grant = true`.
/// - When `policy` is `Some`:
///   - First matching rule (workspace prefix + agent id + risk category) decides.
///   - If no rule matches, `policy.default_decision` applies (`AllowSession`
///     always requires a matching rule with `allow_session_grant = true`).
pub fn evaluate_permission_policy(
    policy: Option<&OperatorApprovalPolicy>,
    permission: &PermissionRequest,
    response: PermissionResponseKind,
    workspace_root: &str,
    agent_id: &str,
) -> VibexResult<()> {
    if response == PermissionResponseKind::Deny {
        return Ok(());
    }

    let Some(policy) = policy else {
        if response == PermissionResponseKind::AlwaysAllowForSession {
            return Err(VibexError::permission(
                "operator_session_grant_forbidden",
                "always_allow_for_session permission responses require an explicit approvalPolicy rule with allowSessionGrant=true",
            ));
        }
        return Ok(());
    };

    let matched_rule = policy
        .rules
        .iter()
        .find(|rule| rule_matches(rule, workspace_root, agent_id, permission));

    let (decision, allow_session_grant) = match matched_rule {
        Some(rule) => (rule.decision, rule.allow_session_grant),
        None => (policy.default_decision, false),
    };

    match decision {
        OperatorApprovalDecision::Allow => {
            if response == PermissionResponseKind::AlwaysAllowForSession && !allow_session_grant {
                return Err(VibexError::permission(
                    "operator_session_grant_forbidden",
                    "matching approval policy rule does not permit always_allow_for_session grants",
                ));
            }
            Ok(())
        }
        OperatorApprovalDecision::Escalate => Err(VibexError::permission(
            "operator_approval_escalated",
            "approval policy requires human escalation for this permission request",
        )),
        OperatorApprovalDecision::Deny => Err(VibexError::permission(
            "operator_approval_policy_denied",
            "approval policy forbids granting this permission request",
        )),
    }
}

/// Evaluates whether an operator principal's approval policy permits resolving
/// an `ElicitationRequest` with `action`.
///
/// `Decline` and `Cancel` are always allowed; `Accept` is governed by
/// `policy.elicitation_decision` when a policy is configured.
pub fn evaluate_elicitation_policy(
    policy: Option<&OperatorApprovalPolicy>,
    action: ElicitationResolutionAction,
) -> VibexResult<()> {
    if matches!(
        action,
        ElicitationResolutionAction::Decline | ElicitationResolutionAction::Cancel
    ) {
        return Ok(());
    }

    let Some(policy) = policy else {
        return Ok(());
    };

    match policy.elicitation_decision {
        OperatorApprovalDecision::Allow => Ok(()),
        OperatorApprovalDecision::Escalate => Err(VibexError::permission(
            "operator_elicitation_escalated",
            "approval policy requires human escalation before accepting elicitation prompts",
        )),
        OperatorApprovalDecision::Deny => Err(VibexError::permission(
            "operator_elicitation_policy_denied",
            "approval policy forbids accepting elicitation prompts",
        )),
    }
}

fn rule_matches(
    rule: &OperatorApprovalRule,
    workspace_root: &str,
    agent_id: &str,
    permission: &PermissionRequest,
) -> bool {
    if !rule.workspaces.is_empty() {
        let target = normalize_workspace_path_str(workspace_root);
        let ws_ok = rule.workspaces.iter().any(|allowed| {
            let root = normalize_workspace_path_str(allowed);
            target == root
                || target
                    .strip_prefix(&root)
                    .is_some_and(|rest| rest.starts_with('/') || rest.starts_with('\\'))
        });
        if !ws_ok {
            return false;
        }
    }

    if !rule.agents.is_empty() && !rule.agents.iter().any(|a| a == agent_id) {
        return false;
    }

    if !rule.risk_categories.is_empty() && !rule.risk_categories.contains(&permission.risk_category)
    {
        return false;
    }

    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{
        PermissionRequestStatus, PermissionRiskCategory, ProjectId, RequestId, VibexSessionId,
        WorkspaceId,
    };

    fn sample_permission(category: PermissionRiskCategory) -> PermissionRequest {
        PermissionRequest {
            id: RequestId::new(),
            session_id: VibexSessionId::new(),
            project_id: Some(ProjectId::new()),
            workspace_id: Some(WorkspaceId::new()),
            provider_request_id: Some("req-1".to_string()),
            risk_category: category,
            title: "Run command".to_string(),
            details: Vec::new(),
            allowed_responses: vec![
                PermissionResponseKind::Approve,
                PermissionResponseKind::AlwaysAllowForSession,
                PermissionResponseKind::Deny,
            ],
            response_options: Vec::new(),
            status: PermissionRequestStatus::Pending,
            requested_at_ms: 100,
            expires_at_ms: None,
        }
    }

    #[test]
    fn policy_enforces_workspace_agent_category_and_session_grant() {
        let policy = OperatorApprovalPolicy {
            rules: vec![OperatorApprovalRule {
                workspaces: vec!["/srv/safe".to_string()],
                agents: vec!["codex".to_string()],
                risk_categories: vec![PermissionRiskCategory::FileWrite],
                decision: OperatorApprovalDecision::Allow,
                allow_session_grant: false,
            }],
            default_decision: OperatorApprovalDecision::Escalate,
            elicitation_decision: OperatorApprovalDecision::Escalate,
        };

        let write_req = sample_permission(PermissionRiskCategory::FileWrite);
        assert!(
            evaluate_permission_policy(
                Some(&policy),
                &write_req,
                PermissionResponseKind::Approve,
                "/srv/safe/app",
                "codex"
            )
            .is_ok()
        );
        assert_eq!(
            evaluate_permission_policy(
                Some(&policy),
                &write_req,
                PermissionResponseKind::AlwaysAllowForSession,
                "/srv/safe/app",
                "codex"
            )
            .unwrap_err()
            .code,
            "operator_session_grant_forbidden"
        );
        assert_eq!(
            evaluate_permission_policy(
                Some(&policy),
                &write_req,
                PermissionResponseKind::Approve,
                "/srv/other",
                "codex"
            )
            .unwrap_err()
            .code,
            "operator_approval_escalated"
        );

        let shell_req = sample_permission(PermissionRiskCategory::Command);
        assert!(
            evaluate_permission_policy(
                Some(&policy),
                &shell_req,
                PermissionResponseKind::Deny,
                "/srv/other",
                "claude-code"
            )
            .is_ok()
        );

        assert!(
            evaluate_elicitation_policy(Some(&policy), ElicitationResolutionAction::Decline)
                .is_ok()
        );
        assert_eq!(
            evaluate_elicitation_policy(Some(&policy), ElicitationResolutionAction::Accept)
                .unwrap_err()
                .code,
            "operator_elicitation_escalated"
        );
    }
}
