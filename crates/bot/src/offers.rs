//! Idempotent inline interactive offer cards (`P2-T03`).
//!
//! Bots emit offers inside conversations (e.g. requesting allowlist access to a
//! repository, connecting an IM channel, or splitting out a specialist Bot).
//! Accepting an offer writes its deterministic key to `bot.accepted_offers` so
//! re-clicks or reconnects never duplicate side effects.

use serde::{Deserialize, Serialize};
use vibex_core::{BotOfferCard, BotTemplateId, ProjectId};

/// Supported Phase 2 inline offer specifications.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BotOfferSpec {
    AuthorizeProject {
        project_id: ProjectId,
        project_name: String,
    },
    BindImChannel {
        channel_kind: String,
        channel_label: String,
    },
    SplitSpecialistBot {
        suggested_name: String,
        template_id: BotTemplateId,
        reason: String,
    },
    ApproveIssueComment {
        repo: String,
        issue_number: u64,
        preview: String,
    },
    ApprovePrMerge {
        repo: String,
        pr_number: u64,
        expected_head_sha: String,
        title: String,
    },
    CleanupMergedWorktree {
        repo: String,
        pr_number: u64,
        worktree_path: String,
    },
}

impl BotOfferSpec {
    /// Deterministic idempotency key persisted in `BotRecord.accepted_offers`.
    pub fn offer_key(&self) -> String {
        match self {
            Self::AuthorizeProject { project_id, .. } => {
                format!("authorize_project:{}", project_id.as_str())
            }
            Self::BindImChannel { channel_kind, .. } => {
                format!("bind_im:{}", channel_kind.trim().to_lowercase())
            }
            Self::SplitSpecialistBot {
                suggested_name,
                template_id,
                ..
            } => {
                let slug = crate::home_fs::slugify_bot_name(suggested_name);
                format!("split_bot:{:?}:{slug}", template_id).to_lowercase()
            }
            Self::ApproveIssueComment {
                repo, issue_number, ..
            } => format!(
                "forge_approve_issue_comment:{}#{issue_number}",
                repo.trim().to_lowercase()
            ),
            Self::ApprovePrMerge {
                repo,
                pr_number,
                expected_head_sha,
                ..
            } => format!(
                "forge_approve_pr_merge:{}#{pr_number}:{}",
                repo.trim().to_lowercase(),
                expected_head_sha.trim()
            ),
            Self::CleanupMergedWorktree {
                repo, pr_number, ..
            } => format!(
                "forge_cleanup_worktree:{}#{pr_number}",
                repo.trim().to_lowercase()
            ),
        }
    }

    /// Renders a UI-ready `BotOfferCard` reflecting whether this offer has
    /// already been accepted on the Bot.
    pub fn to_card(&self, accepted_offers: &[String]) -> BotOfferCard {
        let offer_id = self.offer_key();
        let accepted = is_offer_accepted(accepted_offers, &offer_id);
        match self {
            Self::AuthorizeProject {
                project_id,
                project_name,
            } => BotOfferCard {
                offer_id,
                kind: "authorize_project".to_string(),
                title: format!("Authorize access to {project_name}"),
                description: format!(
                    "Allow this Bot to delegate worktree workers inside {project_name}."
                ),
                action_label: if accepted {
                    "Authorized".to_string()
                } else {
                    "Authorize project".to_string()
                },
                payload: serde_json::json!({
                    "projectId": project_id.as_str(),
                    "projectName": project_name,
                }),
                accepted,
                dismissed: false,
                created_at_ms: 0,
                session_id: None,
            },
            Self::BindImChannel {
                channel_kind,
                channel_label,
            } => BotOfferCard {
                offer_id,
                kind: "bind_im_channel".to_string(),
                title: format!("Connect {channel_label}"),
                description: format!(
                    "Route chats and blocking approvals for this Bot through {channel_label}."
                ),
                action_label: if accepted {
                    "Connected".to_string()
                } else {
                    "Connect channel".to_string()
                },
                payload: serde_json::json!({
                    "channelKind": channel_kind,
                    "channelLabel": channel_label,
                }),
                accepted,
                dismissed: false,
                created_at_ms: 0,
                session_id: None,
            },
            Self::SplitSpecialistBot {
                suggested_name,
                template_id,
                reason,
            } => BotOfferCard {
                offer_id,
                kind: "split_specialist_bot".to_string(),
                title: format!("Create specialist Bot: {suggested_name}"),
                description: reason.clone(),
                action_label: if accepted {
                    "Created".to_string()
                } else {
                    "Create Bot".to_string()
                },
                payload: serde_json::json!({
                    "suggestedName": suggested_name,
                    "templateId": template_id,
                }),
                accepted,
                dismissed: false,
                created_at_ms: 0,
                session_id: None,
            },
            Self::ApproveIssueComment {
                repo,
                issue_number,
                preview,
            } => BotOfferCard {
                offer_id,
                kind: "forge_approve_issue_comment".to_string(),
                title: format!("Approve comment on {repo}#{issue_number}"),
                description: preview.clone(),
                action_label: if accepted {
                    "Posted".to_string()
                } else {
                    "Post Comment".to_string()
                },
                payload: serde_json::json!({
                    "repo": repo,
                    "issueNumber": issue_number,
                    "preview": preview,
                }),
                accepted,
                dismissed: false,
                created_at_ms: 0,
                session_id: None,
            },
            Self::ApprovePrMerge {
                repo,
                pr_number,
                expected_head_sha,
                title,
            } => BotOfferCard {
                offer_id,
                kind: "forge_approve_pr_merge".to_string(),
                title: format!("Merge {repo}#{pr_number}: {title}"),
                description: format!(
                    "Pinned head commit: {}",
                    &expected_head_sha[..expected_head_sha.len().min(8)]
                ),
                action_label: if accepted {
                    "Merged".to_string()
                } else {
                    "Merge PR".to_string()
                },
                payload: serde_json::json!({
                    "repo": repo,
                    "prNumber": pr_number,
                    "expectedHeadSha": expected_head_sha,
                }),
                accepted,
                dismissed: false,
                created_at_ms: 0,
                session_id: None,
            },
            Self::CleanupMergedWorktree {
                repo,
                pr_number,
                worktree_path,
            } => BotOfferCard {
                offer_id,
                kind: "forge_cleanup_worktree".to_string(),
                title: format!("Clean up worktree for merged PR {repo}#{pr_number}"),
                description: worktree_path.clone(),
                action_label: if accepted {
                    "Cleaned".to_string()
                } else {
                    "Clean Up Worktree".to_string()
                },
                payload: serde_json::json!({
                    "repo": repo,
                    "prNumber": pr_number,
                    "worktreePath": worktree_path,
                }),
                accepted,
                dismissed: false,
                created_at_ms: 0,
                session_id: None,
            },
        }
    }
}

/// Checks whether `offer_key` is already recorded in `accepted_offers`.
pub fn is_offer_accepted(accepted_offers: &[String], offer_key: &str) -> bool {
    let needle = offer_key.trim();
    accepted_offers.iter().any(|existing| existing == needle)
}

/// Idempotently records `offer_key`. Returns `true` if newly inserted, or
/// `false` if it was already accepted (indicating callers must skip duplicate
/// side effects).
pub fn record_accepted_offer(accepted_offers: &mut Vec<String>, offer_key: &str) -> bool {
    let key = offer_key.trim();
    if key.is_empty() || is_offer_accepted(accepted_offers, key) {
        return false;
    }
    accepted_offers.push(key.to_string());
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offer_acceptance_is_strictly_idempotent() {
        let project_id = ProjectId::new();
        let spec = BotOfferSpec::AuthorizeProject {
            project_id: project_id.clone(),
            project_name: "vibex".to_string(),
        };
        let mut accepted = Vec::new();
        let card_before = spec.to_card(&accepted);
        assert!(!card_before.accepted);
        assert_eq!(card_before.action_label, "Authorize project");

        assert!(record_accepted_offer(&mut accepted, &spec.offer_key()));
        // Re-clicking must return false so side effects never fire twice.
        assert!(!record_accepted_offer(&mut accepted, &spec.offer_key()));
        assert_eq!(accepted.len(), 1);

        let card_after = spec.to_card(&accepted);
        assert!(card_after.accepted);
        assert_eq!(card_after.action_label, "Authorized");
    }
}
