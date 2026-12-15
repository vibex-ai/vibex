//! GitLab Forge provider backed by the local `glab` CLI (P3 multi-forge extension).
//!
//! Declares GitLab-native capability nouns (`Merge Requests`, `MR`, `Pipelines`)
//! so Desktop and Mobile UIs adapt seamlessly without platform-specific branches.

use std::sync::Arc;

use async_trait::async_trait;
use chrono::DateTime;
use serde_json::Value;
use vibex_core::{
    ChangeRequestDetail, ChangeRequestListQuery, ChangeRequestPage, ChangeRequestState,
    ChangeRequestSummary, CheckRollupState, CiRunListQuery, CiRunPage, CreateChangeRequestInput,
    CreateIssueInput, ForgeCapabilities, ForgeDiffFile, ForgeEntityKind, ForgeIssueDetail,
    ForgeIssueSummary, ForgeKind, ForgeReadiness, ForgeReleaseSummary, ForgeRepoRef,
    ForgeWorkflowRun, IssueListQuery, IssuePage, MergeChangeRequestInput, PostCommentInput,
    RedactedLogTail, RerunCiInput, ReviewEvent, SubmitReviewInput,
};

use crate::cli_runner::{CliOutput, CliRequest, CliRunner};
use crate::error::{ForgeError, ForgeResult};
use crate::provider::{
    ChangeRequestProvider, CiRunProvider, ForgeCallContext, ForgeProvider, IssueProvider,
    ReleaseProvider, RemoteWriteOutcome,
};
use crate::rate_limit::{RateLimitBreaker, detect_rate_limit_signal};
use crate::redaction::{
    DEFAULT_LOG_TAIL_MAX_BYTES, append_op_marker, classify_ci_failure, ensure_closes_issue,
    redact_and_tail_log, redact_text,
};

pub struct GlabForgeProvider {
    runner: Arc<dyn CliRunner>,
    breaker: Arc<RateLimitBreaker>,
}

impl GlabForgeProvider {
    pub fn new(runner: Arc<dyn CliRunner>, breaker: Arc<RateLimitBreaker>) -> Self {
        Self { runner, breaker }
    }

    async fn run_glab(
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
        let req = CliRequest::new("glab", args)
            .with_host(host)
            .with_env("GITLAB_HOST", host);
        let output = self.runner.run(req).await?;
        if output.success() {
            self.breaker
                .record_success(host, ctx.account_login.as_deref());
            return Ok(output);
        }
        let combined = format!("{}\n{}", output.stderr, output.stdout);
        if let Some((explicit_reset, secondary)) = detect_rate_limit_signal(&combined) {
            let reset_at = self.breaker.record_rate_limit(
                host,
                ctx.account_login.as_deref(),
                explicit_reset,
                secondary,
            );
            return Err(ForgeError::RateLimited {
                host: host.to_string(),
                reset_at_ms: Some(reset_at),
                detail: redact_text(output.stderr.trim()),
            });
        }
        Err(ForgeError::CommandFailed {
            exit_code: output.exit_code,
            message: redact_text(output.stderr.trim()),
            definitely_not_executed: !is_write,
        })
    }
}

#[async_trait]
impl ForgeProvider for GlabForgeProvider {
    fn kind(&self) -> ForgeKind {
        ForgeKind::GitLab
    }

    fn capabilities(&self) -> ForgeCapabilities {
        ForgeCapabilities::gitlab()
    }

    async fn probe_readiness(
        &self,
        host: &str,
        account_login: Option<&str>,
    ) -> ForgeResult<ForgeReadiness> {
        let rate_limit_reset_at_ms = self.breaker.active_reset_at_ms(host, account_login);
        let ver_res = self
            .runner
            .run(CliRequest::new("glab", vec!["--version".into()]).with_timeout_ms(5_000))
            .await;
        let ver_out = match ver_res {
            Ok(o) if o.success() => o,
            Err(ForgeError::BinaryNotFound { .. }) => {
                return Ok(ForgeReadiness {
                    kind: ForgeKind::GitLab,
                    host: host.to_string(),
                    binary_present: false,
                    cli_version: None,
                    version_supported: false,
                    authenticated: false,
                    active_login: None,
                    missing_scopes: Vec::new(),
                    rate_limit_reset_at_ms,
                    diagnostic: Some(
                        "Install GitLab CLI (`glab`) to enable Repo Hub for GitLab.".into(),
                    ),
                });
            }
            Ok(o) => {
                return Ok(ForgeReadiness {
                    kind: ForgeKind::GitLab,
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

        let cli_version = ver_out
            .stdout
            .split_whitespace()
            .find(|tok| tok.chars().next().is_some_and(|c| c.is_ascii_digit()))
            .map(String::from);

        let auth_out = self
            .runner
            .run(
                CliRequest::new(
                    "glab",
                    vec![
                        "auth".into(),
                        "status".into(),
                        "--hostname".into(),
                        host.to_string(),
                    ],
                )
                .with_host(host)
                .with_timeout_ms(5_000),
            )
            .await?;

        let authenticated = auth_out.success();
        Ok(ForgeReadiness {
            kind: ForgeKind::GitLab,
            host: host.to_string(),
            binary_present: true,
            cli_version,
            version_supported: true,
            authenticated,
            active_login: account_login.map(String::from),
            missing_scopes: Vec::new(),
            rate_limit_reset_at_ms,
            diagnostic: if authenticated {
                None
            } else {
                Some(format!(
                    "Run `glab auth login --hostname {host}` to authenticate."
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

    fn ci_runs(&self) -> Option<&dyn CiRunProvider> {
        Some(self)
    }

    fn releases(&self) -> Option<&dyn ReleaseProvider> {
        Some(self)
    }
}

#[async_trait]
impl ChangeRequestProvider for GlabForgeProvider {
    async fn list_change_requests(
        &self,
        repo: &ForgeRepoRef,
        query: &ChangeRequestListQuery,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<ChangeRequestPage> {
        let mut args = vec![
            "mr".to_string(),
            "list".to_string(),
            "--repo".to_string(),
            repo.full_name(),
            "--output".to_string(),
            "json".to_string(),
            "--per-page".to_string(),
            query.limit.clamp(1, 50).to_string(),
        ];
        match query.state.as_deref().unwrap_or("open") {
            "closed" => args.push("--closed".to_string()),
            "merged" => args.push("--merged".to_string()),
            "all" => args.push("--all".to_string()),
            _ => {}
        }
        let out = self.run_glab(&repo.host, args, ctx, false).await?;
        let arr: Vec<Value> = serde_json::from_str(&out.stdout)
            .map_err(|e| ForgeError::ParseError(format!("invalid glab mr list JSON: {e}")))?;
        let items = arr
            .iter()
            .filter_map(|v| parse_mr_summary(repo, v))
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
        let args = vec![
            "mr".to_string(),
            "view".to_string(),
            number.to_string(),
            "--repo".to_string(),
            repo.full_name(),
            "--output".to_string(),
            "json".to_string(),
        ];
        let out = self.run_glab(&repo.host, args, ctx, false).await?;
        let v: Value = serde_json::from_str(&out.stdout)
            .map_err(|e| ForgeError::ParseError(format!("invalid glab mr view JSON: {e}")))?;
        let summary = parse_mr_summary(repo, &v)
            .ok_or_else(|| ForgeError::ParseError("missing MR fields".to_string()))?;
        Ok(ChangeRequestDetail {
            summary,
            body: v["description"].as_str().unwrap_or_default().to_string(),
            labels: v["labels"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|l| l.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default(),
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
        Ok(page.items.into_iter().find(|mr| mr.head_ref == branch))
    }

    async fn get_change_request_diff(
        &self,
        repo: &ForgeRepoRef,
        number: u64,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<Vec<ForgeDiffFile>> {
        let args = vec![
            "mr".to_string(),
            "diff".to_string(),
            number.to_string(),
            "--repo".to_string(),
            repo.full_name(),
        ];
        let out = self.run_glab(&repo.host, args, ctx, false).await?;
        if out.stdout.trim().is_empty() {
            return Ok(Vec::new());
        }
        Ok(vec![ForgeDiffFile {
            path: format!("MR !{number} unified diff"),
            previous_path: None,
            status: "modified".to_string(),
            additions: 0,
            deletions: 0,
            patch: Some(out.stdout),
            truncated: out.stdout_truncated,
            viewed: false,
        }])
    }

    async fn create_change_request(
        &self,
        input: &CreateChangeRequestInput,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome> {
        let mut body = input.body.clone();
        if let Some(issue_num) = input.linked_issue_number {
            body = ensure_closes_issue(&body, issue_num);
        }
        if let Some(marker) = ctx.op_marker.as_deref() {
            body = append_op_marker(&body, marker);
        }
        let mut args = vec![
            "mr".to_string(),
            "create".to_string(),
            "--repo".to_string(),
            input.repo.full_name(),
            "--source-branch".to_string(),
            input.head_ref.clone(),
            "--target-branch".to_string(),
            input.base_ref.clone(),
            "--title".to_string(),
            input.title.clone(),
            "--description".to_string(),
            body,
            "--yes".to_string(),
        ];
        if input.draft {
            args.push("--draft".to_string());
        }
        let out = self.run_glab(&input.repo.host, args, ctx, true).await?;
        let url = out
            .stdout
            .split_whitespace()
            .find(|t| t.starts_with("http"))
            .map(String::from);
        let num = url
            .as_deref()
            .and_then(|u| u.trim_end_matches('/').rsplit('/').next())
            .and_then(|s| s.parse::<u64>().ok());
        Ok(RemoteWriteOutcome {
            entity_number: num,
            html_url: url,
            message: Some("Merge Request created".to_string()),
        })
    }

    async fn submit_review(
        &self,
        input: &SubmitReviewInput,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome> {
        if input.event == ReviewEvent::Approve && !input.human_confirmed {
            return Err(ForgeError::PolicyRejected(
                "MR approval requires explicit human confirmation".to_string(),
            ));
        }
        if input.event == ReviewEvent::Approve {
            let args = vec![
                "mr".to_string(),
                "approve".to_string(),
                input.pr_number.to_string(),
                "--repo".to_string(),
                input.repo.full_name(),
            ];
            self.run_glab(&input.repo.host, args, ctx, true).await?;
        }
        if !input.body.trim().is_empty() {
            let body = match ctx.op_marker.as_deref() {
                Some(m) => append_op_marker(&input.body, m),
                None => input.body.clone(),
            };
            let args = vec![
                "mr".to_string(),
                "note".to_string(),
                input.pr_number.to_string(),
                "--repo".to_string(),
                input.repo.full_name(),
                "--message".to_string(),
                body,
            ];
            self.run_glab(&input.repo.host, args, ctx, true).await?;
        }
        Ok(RemoteWriteOutcome {
            entity_number: Some(input.pr_number),
            html_url: None,
            message: Some("MR review submitted".to_string()),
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
        let mut args = vec![
            "mr".to_string(),
            "merge".to_string(),
            input.pr_number.to_string(),
            "--repo".to_string(),
            input.repo.full_name(),
            "--sha".to_string(),
            input.expected_head_sha.clone(),
            "--yes".to_string(),
        ];
        if input.delete_branch {
            args.push("--remove-source-branch".to_string());
        }
        self.run_glab(&input.repo.host, args, ctx, true).await?;
        Ok(RemoteWriteOutcome {
            entity_number: Some(input.pr_number),
            html_url: None,
            message: Some("Merge Request merged".to_string()),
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
        let sub = match input.entity_kind {
            ForgeEntityKind::Pr => "mr",
            ForgeEntityKind::Issue => "issue",
        };
        let args = vec![
            sub.to_string(),
            "note".to_string(),
            input.entity_number.to_string(),
            "--repo".to_string(),
            input.repo.full_name(),
            "--message".to_string(),
            body,
        ];
        self.run_glab(&input.repo.host, args, ctx, true).await?;
        Ok(RemoteWriteOutcome {
            entity_number: Some(input.entity_number),
            html_url: None,
            message: Some("Note posted".to_string()),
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
impl IssueProvider for GlabForgeProvider {
    async fn list_issues(
        &self,
        repo: &ForgeRepoRef,
        query: &IssueListQuery,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<IssuePage> {
        let mut args = vec![
            "issue".to_string(),
            "list".to_string(),
            "--repo".to_string(),
            repo.full_name(),
            "--output".to_string(),
            "json".to_string(),
            "--per-page".to_string(),
            query.limit.clamp(1, 50).to_string(),
        ];
        match query.state.as_deref().unwrap_or("open") {
            "closed" => args.push("--closed".to_string()),
            "all" => args.push("--all".to_string()),
            _ => {}
        }
        let out = self.run_glab(&repo.host, args, ctx, false).await?;
        let arr: Vec<Value> = serde_json::from_str(&out.stdout)
            .map_err(|e| ForgeError::ParseError(format!("invalid glab issue list JSON: {e}")))?;
        let items = arr
            .iter()
            .filter_map(|v| {
                Some(ForgeIssueSummary {
                    repo: repo.clone(),
                    number: v["iid"].as_u64()?,
                    title: v["title"].as_str().unwrap_or_default().to_string(),
                    state: v["state"].as_str().unwrap_or("opened").to_string(),
                    author_login: v["author"]["username"]
                        .as_str()
                        .unwrap_or("unknown")
                        .to_string(),
                    labels: v["labels"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(|l| l.as_str().map(String::from))
                                .collect()
                        })
                        .unwrap_or_default(),
                    assignees: Vec::new(),
                    comment_count: v["user_notes_count"].as_u64().unwrap_or(0) as u32,
                    html_url: v["web_url"].as_str().unwrap_or_default().to_string(),
                    updated_at_ms: parse_iso_ms(v["updated_at"].as_str()),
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
        let args = vec![
            "issue".to_string(),
            "view".to_string(),
            number.to_string(),
            "--repo".to_string(),
            repo.full_name(),
            "--output".to_string(),
            "json".to_string(),
        ];
        let out = self.run_glab(&repo.host, args, ctx, false).await?;
        let v: Value = serde_json::from_str(&out.stdout)
            .map_err(|e| ForgeError::ParseError(format!("invalid glab issue view JSON: {e}")))?;
        let summary = ForgeIssueSummary {
            repo: repo.clone(),
            number: v["iid"].as_u64().unwrap_or(number),
            title: v["title"].as_str().unwrap_or_default().to_string(),
            state: v["state"].as_str().unwrap_or("opened").to_string(),
            author_login: v["author"]["username"]
                .as_str()
                .unwrap_or("unknown")
                .to_string(),
            labels: Vec::new(),
            assignees: Vec::new(),
            comment_count: v["user_notes_count"].as_u64().unwrap_or(0) as u32,
            html_url: v["web_url"].as_str().unwrap_or_default().to_string(),
            updated_at_ms: parse_iso_ms(v["updated_at"].as_str()),
            linked_session_ids: Vec::new(),
            linked_bot_item_ids: Vec::new(),
            linked_pr_numbers: Vec::new(),
        };
        Ok(ForgeIssueDetail {
            summary,
            body: v["description"].as_str().unwrap_or_default().to_string(),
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
            "issue".to_string(),
            "create".to_string(),
            "--repo".to_string(),
            input.repo.full_name(),
            "--title".to_string(),
            input.title.clone(),
            "--description".to_string(),
            body,
            "--yes".to_string(),
        ];
        let out = self.run_glab(&input.repo.host, args, ctx, true).await?;
        let url = out
            .stdout
            .split_whitespace()
            .find(|t| t.starts_with("http"))
            .map(String::from);
        let num = url
            .as_deref()
            .and_then(|u| u.trim_end_matches('/').rsplit('/').next())
            .and_then(|s| s.parse::<u64>().ok());
        Ok(RemoteWriteOutcome {
            entity_number: num,
            html_url: url,
            message: Some("Issue created".to_string()),
        })
    }
}

#[async_trait]
impl CiRunProvider for GlabForgeProvider {
    async fn list_ci_runs(
        &self,
        repo: &ForgeRepoRef,
        query: &CiRunListQuery,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<CiRunPage> {
        let args = vec![
            "ci".to_string(),
            "list".to_string(),
            "--repo".to_string(),
            repo.full_name(),
            "--output".to_string(),
            "json".to_string(),
            "--per-page".to_string(),
            query.limit.clamp(1, 50).to_string(),
        ];
        let out = self.run_glab(&repo.host, args, ctx, false).await?;
        let arr: Vec<Value> = serde_json::from_str(&out.stdout).unwrap_or_default();
        let items = arr
            .iter()
            .filter_map(|v| {
                let status = match v["status"].as_str().unwrap_or_default() {
                    "success" => CheckRollupState::Passing,
                    "failed" => CheckRollupState::Failing,
                    "canceled" => CheckRollupState::Cancelled,
                    "running" | "pending" | "created" => CheckRollupState::Pending,
                    _ => CheckRollupState::None,
                };
                Some(ForgeWorkflowRun {
                    repo: repo.clone(),
                    run_id: v["id"].as_u64()?,
                    workflow_name: "Pipeline".to_string(),
                    display_title: v["ref"].as_str().unwrap_or_default().to_string(),
                    head_branch: v["ref"].as_str().unwrap_or_default().to_string(),
                    head_sha: v["sha"].as_str().unwrap_or_default().to_string(),
                    event: v["source"].as_str().unwrap_or("push").to_string(),
                    status,
                    html_url: v["web_url"].as_str().unwrap_or_default().to_string(),
                    created_at_ms: parse_iso_ms(v["created_at"].as_str()),
                    updated_at_ms: parse_iso_ms(v["updated_at"].as_str()),
                })
            })
            .collect();
        Ok(CiRunPage {
            items,
            next_cursor: None,
            stale: false,
            rate_limit_reset_at_ms: None,
        })
    }

    async fn get_failed_log_tail(
        &self,
        repo: &ForgeRepoRef,
        run_id: u64,
        max_bytes: usize,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<RedactedLogTail> {
        let cap = if max_bytes == 0 {
            DEFAULT_LOG_TAIL_MAX_BYTES
        } else {
            max_bytes
        };
        let args = vec![
            "ci".to_string(),
            "trace".to_string(),
            run_id.to_string(),
            "--repo".to_string(),
            repo.full_name(),
        ];
        let out = self.run_glab(&repo.host, args, ctx, false).await?;
        let redacted = redact_and_tail_log(&out.stdout, cap);
        let failure_categories = classify_ci_failure(&redacted.text);
        Ok(RedactedLogTail {
            repo: repo.clone(),
            run_id,
            failure_categories,
            content: redacted.text,
            truncated: redacted.truncated,
            redacted_secrets_count: redacted.redacted_count,
        })
    }

    async fn rerun_ci(
        &self,
        input: &RerunCiInput,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome> {
        let args = vec![
            "ci".to_string(),
            "retry".to_string(),
            input.run_id.to_string(),
            "--repo".to_string(),
            input.repo.full_name(),
        ];
        self.run_glab(&input.repo.host, args, ctx, true).await?;
        Ok(RemoteWriteOutcome {
            entity_number: Some(input.run_id),
            html_url: None,
            message: Some("Pipeline retried".to_string()),
        })
    }
}

#[async_trait]
impl ReleaseProvider for GlabForgeProvider {
    async fn list_releases(
        &self,
        repo: &ForgeRepoRef,
        limit: u32,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<Vec<ForgeReleaseSummary>> {
        let args = vec![
            "release".to_string(),
            "list".to_string(),
            "--repo".to_string(),
            repo.full_name(),
            "--output".to_string(),
            "json".to_string(),
            "--per-page".to_string(),
            limit.clamp(1, 50).to_string(),
        ];
        let out = self.run_glab(&repo.host, args, ctx, false).await?;
        let arr: Vec<Value> = serde_json::from_str(&out.stdout).unwrap_or_default();
        Ok(arr
            .iter()
            .filter_map(|v| {
                let tag_name = v["tag_name"].as_str()?.to_string();
                Some(ForgeReleaseSummary {
                    repo: repo.clone(),
                    name: v["name"].as_str().unwrap_or(&tag_name).to_string(),
                    tag_name,
                    is_draft: false,
                    is_prerelease: false,
                    is_latest: false,
                    html_url: v["_links"]["self"].as_str().unwrap_or_default().to_string(),
                    published_at_ms: v["released_at"].as_str().map(|s| parse_iso_ms(Some(s))),
                })
            })
            .collect())
    }
}

fn parse_mr_summary(repo: &ForgeRepoRef, v: &Value) -> Option<ChangeRequestSummary> {
    let number = v["iid"].as_u64()?;
    let draft =
        v["draft"].as_bool().unwrap_or(false) || v["work_in_progress"].as_bool().unwrap_or(false);
    let state = match v["state"].as_str().unwrap_or("opened") {
        "merged" => ChangeRequestState::Merged,
        "closed" => ChangeRequestState::Closed,
        _ if draft => ChangeRequestState::Draft,
        _ => ChangeRequestState::Open,
    };
    Some(ChangeRequestSummary {
        repo: repo.clone(),
        number,
        title: v["title"].as_str().unwrap_or_default().to_string(),
        state,
        author_login: v["author"]["username"]
            .as_str()
            .unwrap_or("unknown")
            .to_string(),
        head_ref: v["source_branch"].as_str().unwrap_or_default().to_string(),
        head_sha: v["sha"].as_str().unwrap_or_default().to_string(),
        base_ref: v["target_branch"].as_str().unwrap_or_default().to_string(),
        is_cross_repository: v["source_project_id"] != v["target_project_id"],
        review_decision: None,
        check_rollup: CheckRollupState::None,
        checks_passed: 0,
        checks_total: 0,
        mergeable: v["merge_status"].as_str().map(String::from),
        comment_count: v["user_notes_count"].as_u64().unwrap_or(0) as u32,
        unresolved_thread_count: 0,
        additions: 0,
        deletions: 0,
        changed_files: 0,
        html_url: v["web_url"].as_str().unwrap_or_default().to_string(),
        updated_at_ms: parse_iso_ms(v["updated_at"].as_str()),
        linked_session_ids: Vec::new(),
        linked_bot_item_ids: Vec::new(),
        linked_issue_numbers: Vec::new(),
    })
}

fn parse_iso_ms(raw: Option<&str>) -> i64 {
    raw.and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.timestamp_millis())
        .unwrap_or(0)
}
