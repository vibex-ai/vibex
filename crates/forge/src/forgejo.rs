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
        ctx: &ForgeCallContext,
        is_write: bool,
    ) -> ForgeResult<CliOutput> {
        if let Some(reset_at) = self
            .breaker
            .active_reset_at_ms(host, ctx.account_login.as_deref())
        {
            return Err(ForgeError::RateLimited {
                host: host.to_string(),
                reset_at_ms: Some(reset_at),
                detail: "rate-limit circuit breaker active".to_string(),
            });
        }
        let req = CliRequest::new("tea", args).with_host(host);
        let out = self.runner.run(req).await?;
        if out.success() {
            self.breaker
                .record_success(host, ctx.account_login.as_deref());
            return Ok(out);
        }
        let combined = format!("{}\n{}", out.stderr, out.stdout);
        if let Some((explicit_reset, secondary)) =
            crate::rate_limit::detect_rate_limit_signal(&combined)
        {
            let reset_at = self.breaker.record_rate_limit(
                host,
                ctx.account_login.as_deref(),
                explicit_reset,
                secondary,
            );
            return Err(ForgeError::RateLimited {
                host: host.to_string(),
                reset_at_ms: Some(reset_at),
                detail: redact_text(out.stderr.trim()),
            });
        }
        Err(ForgeError::CommandFailed {
            exit_code: out.exit_code,
            message: redact_text(out.stderr.trim()),
            definitely_not_executed: !is_write,
        })
    }
}

fn tea_logins_output_mentions_host(stdout: &str, host: &str) -> bool {
    let needle = host.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return false;
    }
    let haystack = stdout.to_ascii_lowercase();
    let mut search_from = 0;
    while let Some(rel) = haystack[search_from..].find(&needle) {
        let start = search_from + rel;
        let end = start + needle.len();
        let left_ok = haystack[..start]
            .chars()
            .next_back()
            .is_none_or(|c| c.is_whitespace() || matches!(c, '/' | '|' | '"' | '\''));
        let right_ok = haystack[end..]
            .chars()
            .next()
            .is_none_or(|c| c.is_whitespace() || matches!(c, ':' | '/' | '|' | '"' | '\''));
        if left_ok && right_ok {
            return true;
        }
        let step = haystack[start..].chars().next().map_or(1, char::len_utf8);
        search_from = start + step;
    }
    false
}

fn parse_tea_json_list(stdout: &str) -> ForgeResult<Vec<Value>> {
    if stdout.trim().is_empty() {
        return Ok(Vec::new());
    }
    serde_json::from_str::<Vec<Value>>(stdout)
        .map_err(|e| ForgeError::ParseError(format!("invalid tea JSON: {e}")))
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
        let authenticated =
            logins.success() && tea_logins_output_mentions_host(&logins.stdout, host);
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
        ctx: &ForgeCallContext,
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
        let out = self.run_tea(&repo.host, args, ctx, false).await?;
        let arr = parse_tea_json_list(&out.stdout)?;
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
            rate_limit_reset_at_ms: self
                .breaker
                .active_reset_at_ms(&repo.host, ctx.account_login.as_deref()),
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
        self.run_tea(&input.repo.host, args, ctx, true).await?;
        Ok(RemoteWriteOutcome {
            entity_number: None,
            html_url: None,
            message: Some("Pull Request created".to_string()),
        })
    }

    async fn submit_review(
        &self,
        input: &SubmitReviewInput,
        ctx: &ForgeCallContext,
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
            "--".to_string(),
            input.body.clone(),
        ];
        self.run_tea(&input.repo.host, args, ctx, true).await?;
        Ok(RemoteWriteOutcome {
            entity_number: Some(input.pr_number),
            html_url: None,
            message: Some("Review submitted".to_string()),
        })
    }

    async fn merge_change_request(
        &self,
        input: &MergeChangeRequestInput,
        ctx: &ForgeCallContext,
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
        self.run_tea(&input.repo.host, args, ctx, true).await?;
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
            "--".to_string(),
            body,
        ];
        self.run_tea(&input.repo.host, args, ctx, true).await?;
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
        ctx: &ForgeCallContext,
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
        let out = self.run_tea(&repo.host, args, ctx, false).await?;
        let arr = parse_tea_json_list(&out.stdout)?;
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
            rate_limit_reset_at_ms: self
                .breaker
                .active_reset_at_ms(&repo.host, ctx.account_login.as_deref()),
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
        self.run_tea(&input.repo.host, args, ctx, true).await?;
        Ok(RemoteWriteOutcome {
            entity_number: None,
            html_url: None,
            message: Some("Issue created".to_string()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli_runner::MockCliRunner;

    fn sample_repo(host: &str) -> ForgeRepoRef {
        ForgeRepoRef {
            kind: ForgeKind::Forgejo,
            host: host.to_string(),
            owner: "acme".to_string(),
            name: "demo".to_string(),
            remote_name: "origin".to_string(),
        }
    }

    fn ok_output(stdout: &str) -> CliOutput {
        CliOutput {
            exit_code: Some(0),
            stdout: stdout.to_string(),
            stderr: String::new(),
            stdout_truncated: false,
            stderr_truncated: false,
        }
    }

    fn err_output(exit_code: i32, stderr: &str, stdout: &str) -> CliOutput {
        CliOutput {
            exit_code: Some(exit_code),
            stdout: stdout.to_string(),
            stderr: stderr.to_string(),
            stdout_truncated: false,
            stderr_truncated: false,
        }
    }

    #[tokio::test]
    async fn run_tea_enforces_rate_limit_breaker_and_fast_fails() {
        let mock = Arc::new(MockCliRunner::new());
        let breaker = Arc::new(RateLimitBreaker::new());
        let provider = ForgejoForgeProvider::new(ForgeKind::Forgejo, mock.clone(), breaker.clone());
        let repo = sample_repo("codeberg.org");
        let alice_ctx = ForgeCallContext {
            account_login: Some("alice".to_string()),
            ..Default::default()
        };
        let bob_ctx = ForgeCallContext {
            account_login: Some("bob".to_string()),
            ..Default::default()
        };

        mock.push_match(
            |req| req.program == "tea" && req.args.first().map(String::as_str) == Some("pulls"),
            Ok(err_output(
                1,
                "HTTP 429 Too Many Requests. Retry-After: 45",
                "",
            )),
        );
        mock.push_match(
            |req| req.program == "tea" && req.args.first().map(String::as_str) == Some("issues"),
            Ok(ok_output("[]")),
        );

        let pr_query = ChangeRequestListQuery {
            workspace_id: None,
            repo: Some(repo.clone()),
            state: Some("open".to_string()),
            author: None,
            review_requested: false,
            search: None,
            limit: 10,
            cursor: None,
        };
        let err = provider
            .list_change_requests(&repo, &pr_query, &alice_ctx)
            .await
            .expect_err("rate limit stderr must trip breaker");
        let reset_at = match err {
            ForgeError::RateLimited {
                host,
                reset_at_ms: Some(reset),
                ..
            } => {
                assert_eq!(host, "codeberg.org");
                reset
            }
            other => panic!("expected RateLimited with reset_at_ms, got {other:?}"),
        };
        assert_eq!(
            breaker.active_reset_at_ms("codeberg.org", Some("alice")),
            Some(reset_at)
        );
        assert_eq!(mock.recorded_requests().len(), 1);

        // Subsequent call for alice fast-fails without invoking the CLI runner.
        let issue_query = IssueListQuery {
            workspace_id: None,
            repo: Some(repo.clone()),
            state: Some("open".to_string()),
            author: None,
            assignee: None,
            label: None,
            search: None,
            limit: 10,
            cursor: None,
        };
        let fast_fail = provider
            .list_issues(&repo, &issue_query, &alice_ctx)
            .await
            .expect_err("open breaker must fast-fail");
        assert!(matches!(
            fast_fail,
            ForgeError::RateLimited {
                reset_at_ms: Some(ts),
                ref detail,
                ..
            } if ts == reset_at && detail.contains("circuit breaker active")
        ));
        assert_eq!(
            mock.recorded_requests().len(),
            1,
            "fast-fail must not execute tea subprocess"
        );

        // Another account is unaffected and succeeds cleanly.
        let bob_page = provider
            .list_issues(&repo, &issue_query, &bob_ctx)
            .await
            .expect("bob should not be blocked by alice's breaker");
        assert!(bob_page.items.is_empty());
        assert_eq!(bob_page.rate_limit_reset_at_ms, None);
        assert_eq!(mock.recorded_requests().len(), 2);
    }

    #[tokio::test]
    async fn submit_review_and_post_comment_insert_double_dash_before_leading_hyphen_body() {
        let mock = Arc::new(MockCliRunner::new());
        let breaker = Arc::new(RateLimitBreaker::new());
        let provider = ForgejoForgeProvider::new(ForgeKind::Forgejo, mock.clone(), breaker);
        let repo = sample_repo("codeberg.org");

        mock.push_match(
            |req| req.args.first().map(String::as_str) == Some("pulls"),
            Ok(ok_output("")),
        );
        mock.push_match(
            |req| req.args.first().map(String::as_str) == Some("comment"),
            Ok(ok_output("")),
        );

        let review_body = "- Fixed race condition\n- Added regression tests".to_string();
        provider
            .submit_review(
                &SubmitReviewInput {
                    repo: repo.clone(),
                    pr_number: 17,
                    event: ReviewEvent::Comment,
                    body: review_body.clone(),
                    human_confirmed: false,
                    include_local_drafts: false,
                },
                &ForgeCallContext::default(),
            )
            .await
            .expect("submit_review should succeed");

        let comment_body = "- Looks good to merge".to_string();
        provider
            .post_comment(
                &PostCommentInput {
                    repo: repo.clone(),
                    entity_kind: ForgeEntityKind::Pr,
                    entity_number: 17,
                    body: comment_body.clone(),
                },
                &ForgeCallContext::default(),
            )
            .await
            .expect("post_comment should succeed");

        let recorded = mock.recorded_requests();
        assert_eq!(recorded.len(), 2);
        assert_eq!(
            recorded[0].args,
            vec![
                "pulls",
                "comment",
                "17",
                "--repo",
                "acme/demo",
                "--",
                review_body.as_str(),
            ]
        );
        assert_eq!(
            recorded[1].args,
            vec![
                "comment",
                "17",
                "--repo",
                "acme/demo",
                "--",
                comment_body.as_str(),
            ]
        );
    }

    #[tokio::test]
    async fn list_endpoints_return_parse_error_on_malformed_json_and_accept_empty_stdout() {
        let mock = Arc::new(MockCliRunner::new());
        let breaker = Arc::new(RateLimitBreaker::new());
        let provider = ForgejoForgeProvider::new(ForgeKind::Forgejo, mock.clone(), breaker);
        let repo = sample_repo("codeberg.org");
        let ctx = ForgeCallContext::default();
        let pr_query = ChangeRequestListQuery {
            workspace_id: None,
            repo: Some(repo.clone()),
            state: Some("open".to_string()),
            author: None,
            review_requested: false,
            search: None,
            limit: 10,
            cursor: None,
        };
        let issue_query = IssueListQuery {
            workspace_id: None,
            repo: Some(repo.clone()),
            state: Some("open".to_string()),
            author: None,
            assignee: None,
            label: None,
            search: None,
            limit: 10,
            cursor: None,
        };

        mock.push_match(
            |req| req.args.first().map(String::as_str) == Some("pulls"),
            Ok(ok_output("   \n")),
        );
        mock.push_match(
            |req| req.args.first().map(String::as_str) == Some("pulls"),
            Ok(ok_output("{not-a-json-array")),
        );
        mock.push_match(
            |req| req.args.first().map(String::as_str) == Some("issues"),
            Ok(ok_output("")),
        );
        mock.push_match(
            |req| req.args.first().map(String::as_str) == Some("issues"),
            Ok(ok_output("invalid-json")),
        );

        let empty_prs = provider
            .list_change_requests(&repo, &pr_query, &ctx)
            .await
            .expect("whitespace stdout should yield empty PR page");
        assert!(empty_prs.items.is_empty());

        let bad_prs = provider
            .list_change_requests(&repo, &pr_query, &ctx)
            .await
            .expect_err("malformed PR JSON must fail with ParseError");
        assert!(matches!(bad_prs, ForgeError::ParseError(_)));

        let empty_issues = provider
            .list_issues(&repo, &issue_query, &ctx)
            .await
            .expect("empty stdout should yield empty issue page");
        assert!(empty_issues.items.is_empty());

        let bad_issues = provider
            .list_issues(&repo, &issue_query, &ctx)
            .await
            .expect_err("malformed issue JSON must fail with ParseError");
        assert!(matches!(bad_issues, ForgeError::ParseError(_)));
    }

    #[test]
    fn host_boundary_matcher_rejects_partial_domains_and_accepts_exact_hosts() {
        assert!(tea_logins_output_mentions_host(
            "| main | https://git.io | alice | true |",
            "git.io"
        ));
        assert!(tea_logins_output_mentions_host(
            "| main | https://GIT.IO:3000/org | alice |",
            "git.io"
        ));
        assert!(tea_logins_output_mentions_host("|git.io|", "git.io"));
        assert!(tea_logins_output_mentions_host("\"git.io\"", "git.io"));
        assert!(tea_logins_output_mentions_host("'git.io'", "git.io"));
        assert!(tea_logins_output_mentions_host("git.io", "git.io"));
        assert!(tea_logins_output_mentions_host(
            "| decoy | https://notgit.io |\n| real | https://git.io |",
            "git.io"
        ));

        for non_match in [
            "| a | https://notgit.io | alice |",
            "| b | https://sub.git.io | alice |",
            "| c | https://my-git.io | alice |",
            "| d | https://git.io.evil.com | alice |",
            "| e | https://git.io-evil.com | alice |",
            "| f | https://git.io2 | alice |",
        ] {
            assert!(
                !tea_logins_output_mentions_host(non_match, "git.io"),
                "must not match substring host in: {non_match}"
            );
        }
        assert!(!tea_logins_output_mentions_host("https://git.io", ""));
        assert!(!tea_logins_output_mentions_host("https://git.io", "   "));
    }

    #[tokio::test]
    async fn probe_readiness_uses_host_boundary_matching() {
        let mock = Arc::new(MockCliRunner::new());
        let breaker = Arc::new(RateLimitBreaker::new());
        let provider = ForgejoForgeProvider::new(ForgeKind::Forgejo, mock.clone(), breaker);

        // First probe: only substring decoy hosts appear -> not authenticated.
        mock.push_match(
            |req| req.args == vec!["--version"],
            Ok(ok_output("Version: 0.9.2")),
        );
        mock.push_match(
            |req| req.args == vec!["logins", "list"],
            Ok(ok_output(
                "| decoy1 | https://notgit.io | alice |\n| decoy2 | https://git.io.evil.com | alice |\n",
            )),
        );
        let unauth = provider
            .probe_readiness("git.io", Some("alice"))
            .await
            .expect("probe_readiness should succeed");
        assert!(!unauth.authenticated);
        assert!(unauth.diagnostic.is_some());

        // Second probe: decoy followed by exact host with port -> authenticated.
        mock.push_match(
            |req| req.args == vec!["--version"],
            Ok(ok_output("Version: 0.9.2")),
        );
        mock.push_match(
            |req| req.args == vec!["logins", "list"],
            Ok(ok_output(
                "| decoy | https://git.io.evil.com | alice |\n| real | https://GIT.IO:3000/ | alice |\n",
            )),
        );
        let auth = provider
            .probe_readiness("git.io", Some("alice"))
            .await
            .expect("probe_readiness should succeed");
        assert!(auth.authenticated);
        assert!(auth.diagnostic.is_none());
    }
}
