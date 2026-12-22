//! Forgejo / Gitea Forge provider backed by `tea` CLI (P3 multi-forge extension).

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;
use vibex_core::{
    ChangeRequestDetail, ChangeRequestListQuery, ChangeRequestPage, ChangeRequestState,
    ChangeRequestSummary, CheckRollupState, CreateChangeRequestInput, CreateIssueInput,
    ForgeCapabilities, ForgeDiffFile, ForgeEntityKind, ForgeIssueDetail, ForgeIssueSummary,
    ForgeKind, ForgeReadiness, ForgeRepoRef, IssueListQuery, IssuePage, MergeChangeRequestInput,
    PostCommentInput, ReviewEvent, SubmitReviewInput,
};

use crate::cli_runner::{CliOutput, CliRequest, CliRunner};
use crate::error::{ForgeError, ForgeResult};
use crate::provider::{
    ChangeRequestProvider, ForgeCallContext, ForgeProvider, IssueProvider, RemoteWriteOutcome,
};
use crate::rate_limit::RateLimitBreaker;
use crate::redaction::{append_op_marker, ensure_closes_issue, redact_text};

pub struct ForgejoForgeProvider {
    kind: ForgeKind,
    runner: Arc<dyn CliRunner>,
    breaker: Arc<RateLimitBreaker>,
}

impl ForgejoForgeProvider {
    pub fn new(
        kind: ForgeKind,
        runner: Arc<dyn CliRunner>,
        breaker: Arc<RateLimitBreaker>,
    ) -> Self {
        Self {
            kind,
            runner,
            breaker,
        }
    }

    async fn run_tea(
        &self,
        host: &str,
        args: Vec<String>,
        is_write: bool,
    ) -> ForgeResult<CliOutput> {
        let req = CliRequest::new("tea", args).with_host(host);
        let out = self.runner.run(req).await?;
        if out.success() {
            Ok(out)
        } else {
            Err(ForgeError::CommandFailed {
                exit_code: out.exit_code,
                message: redact_text(out.stderr.trim()),
                definitely_not_executed: !is_write,
            })
        }
    }
}

#[async_trait]
impl ForgeProvider for ForgejoForgeProvider {
    fn kind(&self) -> ForgeKind {
        self.kind
    }

    fn capabilities(&self) -> ForgeCapabilities {
        ForgeCapabilities::forgejo_like(self.kind)
    }

    async fn probe_readiness(
        &self,
        host: &str,
        account_login: Option<&str>,
    ) -> ForgeResult<ForgeReadiness> {
        let rate_limit_reset_at_ms = self.breaker.active_reset_at_ms(host, account_login);
        let ver_res = self
            .runner
            .run(CliRequest::new("tea", vec!["--version".into()]).with_timeout_ms(5_000))
            .await;
        let ver_out = match ver_res {
            Ok(o) if o.success() => o,
            Err(ForgeError::BinaryNotFound { .. }) => {
                return Ok(ForgeReadiness {
                    kind: self.kind,
                    host: host.to_string(),
                    binary_present: false,
                    cli_version: None,
                    version_supported: false,
                    authenticated: false,
                    active_login: None,
                    missing_scopes: Vec::new(),
                    rate_limit_reset_at_ms,
                    diagnostic: Some(format!(
                        "Install `tea` CLI to enable Repo Hub for {}.",
                        self.kind.display_name()
                    )),
                });
            }
            Ok(o) => {
                return Ok(ForgeReadiness {
                    kind: self.kind,
                    host: host.to_string(),
                    binary_present: true,
                    cli_version: None,
                    version_supported: false,
                    authenticated: false,
                    active_login: None,
                    missing_scopes: Vec::new(),
                    rate_limit_reset_at_ms,
                    diagnostic: Some(redact_text(o.stderr.trim())),
                });
            }
            Err(err) => return Err(err),
        };

        let logins = self
            .runner
            .run(
                CliRequest::new("tea", vec!["logins".into(), "list".into()]).with_timeout_ms(5_000),
            )
            .await?;
        let authenticated = logins.success()
            && logins
                .stdout
                .to_ascii_lowercase()
                .contains(&host.to_ascii_lowercase());
        Ok(ForgeReadiness {
            kind: self.kind,
            host: host.to_string(),
            binary_present: true,
            cli_version: Some(ver_out.stdout.trim().to_string()),
            version_supported: true,
            authenticated,
            active_login: account_login.map(String::from),
            missing_scopes: Vec::new(),
            rate_limit_reset_at_ms,
            diagnostic: if authenticated {
                None
            } else {
                Some(format!(
                    "Run `tea login add --url https://{host}` to authenticate."
                ))
            },
        })
    }

    fn change_requests(&self) -> Option<&dyn ChangeRequestProvider> {
        Some(self)
    }

    fn issues(&self) -> Option<&dyn IssueProvider> {
        Some(self)
    }
}

#[async_trait]
impl ChangeRequestProvider for ForgejoForgeProvider {
    async fn list_change_requests(
        &self,
        repo: &ForgeRepoRef,
        query: &ChangeRequestListQuery,
        _ctx: &ForgeCallContext,
    ) -> ForgeResult<ChangeRequestPage> {
        let state = query.state.as_deref().unwrap_or("open");
        let args = vec![
            "pulls".to_string(),
            "list".to_string(),
            "--repo".to_string(),
            repo.full_name(),
            "--state".to_string(),
            state.to_string(),
            "--output".to_string(),
            "json".to_string(),
            "--limit".to_string(),
            query.limit.clamp(1, 50).to_string(),
        ];
        let out = self.run_tea(&repo.host, args, false).await?;
        let arr: Vec<Value> = serde_json::from_str(&out.stdout).unwrap_or_default();
        let items = arr
            .iter()
            .filter_map(|v| {
                let number = v["index"].as_u64().or_else(|| v["number"].as_u64())?;
                let state_enum = match v["state"].as_str().unwrap_or("open") {
                    "closed" => ChangeRequestState::Closed,
                    "merged" => ChangeRequestState::Merged,
                    _ => ChangeRequestState::Open,
                };
                Some(ChangeRequestSummary {
                    repo: repo.clone(),
                    number,
                    title: v["title"].as_str().unwrap_or_default().to_string(),
                    state: state_enum,
                    author_login: v["author"].as_str().unwrap_or("unknown").to_string(),
                    head_ref: v["head"].as_str().unwrap_or_default().to_string(),
                    head_sha: String::new(),
                    base_ref: v["base"].as_str().unwrap_or_default().to_string(),
                    is_cross_repository: false,
                    review_decision: None,
                    check_rollup: CheckRollupState::None,
                    checks_passed: 0,
                    checks_total: 0,
                    mergeable: None,
                    comment_count: 0,
                    unresolved_thread_count: 0,
                    additions: 0,
                    deletions: 0,
                    changed_files: 0,
                    html_url: v["url"].as_str().unwrap_or_default().to_string(),
                    updated_at_ms: 0,
                    linked_session_ids: Vec::new(),
                    linked_bot_item_ids: Vec::new(),
                    linked_issue_numbers: Vec::new(),
                })
            })
            .collect();
        Ok(ChangeRequestPage {
            items,
            next_cursor: None,
            stale: false,
            rate_limit_reset_at_ms: None,
        })
    }

    async fn get_change_request_detail(
        &self,
        repo: &ForgeRepoRef,
        number: u64,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<ChangeRequestDetail> {
        let page = self
            .list_change_requests(
                repo,
                &ChangeRequestListQuery {
                    workspace_id: None,
                    repo: Some(repo.clone()),
                    state: Some("all".to_string()),
                    author: None,
                    review_requested: false,
                    search: None,
                    limit: 50,
                    cursor: None,
                },
                ctx,
            )
            .await?;
        let summary = page
            .items
            .into_iter()
            .find(|p| p.number == number)
            .ok_or_else(|| ForgeError::CommandFailed {
                exit_code: Some(1),
                message: format!("PR #{number} not found"),
                definitely_not_executed: true,
            })?;
        Ok(ChangeRequestDetail {
            summary,
            body: String::new(),
            labels: Vec::new(),
            assignees: Vec::new(),
            requested_reviewers: Vec::new(),
            commits_count: 0,
            checks: Vec::new(),
            reviews: Vec::new(),
            timeline_comments: Vec::new(),
            review_threads: Vec::new(),
            usage_attribution: None,
        })
    }

    async fn get_change_request_for_branch(
        &self,
        repo: &ForgeRepoRef,
        branch: &str,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<Option<ChangeRequestSummary>> {
        let page = self
            .list_change_requests(
                repo,
                &ChangeRequestListQuery {
                    workspace_id: None,
                    repo: Some(repo.clone()),
                    state: Some("open".to_string()),
                    author: None,
                    review_requested: false,
                    search: None,
                    limit: 50,
                    cursor: None,
                },
                ctx,
            )
            .await?;
        Ok(page.items.into_iter().find(|pr| pr.head_ref == branch))
    }

    async fn get_change_request_diff(
        &self,
        _repo: &ForgeRepoRef,
        _number: u64,
        _ctx: &ForgeCallContext,
    ) -> ForgeResult<Vec<ForgeDiffFile>> {
        Ok(Vec::new())
    }

    async fn create_change_request(
        &self,
        input: &CreateChangeRequestInput,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome> {
        let mut body = input.body.clone();
        if let Some(issue) = input.linked_issue_number {
            body = ensure_closes_issue(&body, issue);
        }
        if let Some(m) = ctx.op_marker.as_deref() {
            body = append_op_marker(&body, m);
        }
        let args = vec![
            "pulls".to_string(),
            "create".to_string(),
            "--repo".to_string(),
            input.repo.full_name(),
            "--head".to_string(),
            input.head_ref.clone(),
            "--base".to_string(),
            input.base_ref.clone(),
            "--title".to_string(),
            input.title.clone(),
            "--description".to_string(),
            body,
        ];
        self.run_tea(&input.repo.host, args, true).await?;
        Ok(RemoteWriteOutcome {
            entity_number: None,
            html_url: None,
            message: Some("Pull Request created".to_string()),
        })
    }

    async fn submit_review(
        &self,
        input: &SubmitReviewInput,
        _ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome> {
        if input.event == ReviewEvent::Approve && !input.human_confirmed {
            return Err(ForgeError::PolicyRejected(
                "PR approval requires explicit human confirmation".to_string(),
            ));
        }
        let sub = match input.event {
            ReviewEvent::Approve => "approve",
            ReviewEvent::RequestChanges => "reject",
            ReviewEvent::Comment => "comment",
        };
        let args = vec![
            "pulls".to_string(),
            sub.to_string(),
            input.pr_number.to_string(),
            "--repo".to_string(),
            input.repo.full_name(),
            input.body.clone(),
        ];
        self.run_tea(&input.repo.host, args, true).await?;
        Ok(RemoteWriteOutcome {
            entity_number: Some(input.pr_number),
            html_url: None,
            message: Some("Review submitted".to_string()),
        })
    }

    async fn merge_change_request(
        &self,
        input: &MergeChangeRequestInput,
        _ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome> {
        if input.expected_head_sha.trim().is_empty() {
            return Err(ForgeError::PolicyRejected(
                "expected_head_sha is mandatory for merge operations".to_string(),
            ));
        }
        let args = vec![
            "pulls".to_string(),
            "merge".to_string(),
            input.pr_number.to_string(),
            "--repo".to_string(),
            input.repo.full_name(),
            "--style".to_string(),
            input.method.as_str().to_string(),
        ];
        self.run_tea(&input.repo.host, args, true).await?;
        Ok(RemoteWriteOutcome {
            entity_number: Some(input.pr_number),
            html_url: None,
            message: Some("Pull Request merged".to_string()),
        })
    }

    async fn post_comment(
        &self,
        input: &PostCommentInput,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome> {
        let body = match ctx.op_marker.as_deref() {
            Some(m) => append_op_marker(&input.body, m),
            None => input.body.clone(),
        };
        let args = vec![
            "comment".to_string(),
            input.entity_number.to_string(),
            "--repo".to_string(),
            input.repo.full_name(),
            body,
        ];
        self.run_tea(&input.repo.host, args, true).await?;
        Ok(RemoteWriteOutcome {
            entity_number: Some(input.entity_number),
            html_url: None,
            message: Some("Comment posted".to_string()),
        })
    }

    async fn reconcile_marker(
        &self,
        _repo: &ForgeRepoRef,
        _entity_kind: ForgeEntityKind,
        _entity_number: Option<u64>,
        _op_marker: &str,
        _ctx: &ForgeCallContext,
    ) -> ForgeResult<Option<RemoteWriteOutcome>> {
        Ok(None)
    }
}

#[async_trait]
impl IssueProvider for ForgejoForgeProvider {
    async fn list_issues(
        &self,
        repo: &ForgeRepoRef,
        query: &IssueListQuery,
        _ctx: &ForgeCallContext,
    ) -> ForgeResult<IssuePage> {
        let args = vec![
            "issues".to_string(),
            "list".to_string(),
            "--repo".to_string(),
            repo.full_name(),
            "--state".to_string(),
            query.state.as_deref().unwrap_or("open").to_string(),
            "--output".to_string(),
            "json".to_string(),
            "--limit".to_string(),
            query.limit.clamp(1, 50).to_string(),
        ];
        let out = self.run_tea(&repo.host, args, false).await?;
        let arr: Vec<Value> = serde_json::from_str(&out.stdout).unwrap_or_default();
        let items = arr
            .iter()
            .filter_map(|v| {
                Some(ForgeIssueSummary {
                    repo: repo.clone(),
                    number: v["index"].as_u64().or_else(|| v["number"].as_u64())?,
                    title: v["title"].as_str().unwrap_or_default().to_string(),
                    state: v["state"].as_str().unwrap_or("open").to_string(),
                    author_login: v["author"].as_str().unwrap_or("unknown").to_string(),
                    labels: Vec::new(),
                    assignees: Vec::new(),
                    comment_count: 0,
                    html_url: v["url"].as_str().unwrap_or_default().to_string(),
                    updated_at_ms: 0,
                    linked_session_ids: Vec::new(),
                    linked_bot_item_ids: Vec::new(),
                    linked_pr_numbers: Vec::new(),
                })
            })
            .collect();
        Ok(IssuePage {
            items,
            next_cursor: None,
            stale: false,
            rate_limit_reset_at_ms: None,
        })
    }

    async fn get_issue_detail(
        &self,
        repo: &ForgeRepoRef,
        number: u64,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<ForgeIssueDetail> {
        let page = self
            .list_issues(
                repo,
                &IssueListQuery {
                    workspace_id: None,
                    repo: Some(repo.clone()),
                    state: Some("all".to_string()),
                    author: None,
                    assignee: None,
                    label: None,
                    search: None,
                    limit: 50,
                    cursor: None,
                },
                ctx,
            )
            .await?;
        let summary = page
            .items
            .into_iter()
            .find(|i| i.number == number)
            .ok_or_else(|| ForgeError::CommandFailed {
                exit_code: Some(1),
                message: format!("Issue #{number} not found"),
                definitely_not_executed: true,
            })?;
        Ok(ForgeIssueDetail {
            summary,
            body: String::new(),
            comments: Vec::new(),
            usage_attribution: None,
        })
    }

    async fn create_issue(
        &self,
        input: &CreateIssueInput,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome> {
        let body = match ctx.op_marker.as_deref() {
            Some(m) => append_op_marker(&input.body, m),
            None => input.body.clone(),
        };
        let args = vec![
            "issues".to_string(),
            "create".to_string(),
            "--repo".to_string(),
            input.repo.full_name(),
            "--title".to_string(),
            input.title.clone(),
            "--description".to_string(),
            body,
        ];
        self.run_tea(&input.repo.host, args, true).await?;
        Ok(RemoteWriteOutcome {
            entity_number: None,
            html_url: None,
            message: Some("Issue created".to_string()),
        })
    }
}
