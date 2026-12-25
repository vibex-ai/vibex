//! GitHub Forge provider built on top of the local `gh` CLI (`>= 2.40.0`).
//!
//! Uses `gh api graphql` for structured, cursor-paginated reads and `gh` subcommands
//! for writes, delegating all authentication to `gh`'s OS keyring.

use std::sync::Arc;

use async_trait::async_trait;
use chrono::DateTime;
use semver::Version;
use serde_json::Value;
use vibex_core::{
    AddForgeReactionInput, AddProjectDraftIssueInput, CancelCiRunInput, ChangeRequestDetail,
    ChangeRequestListQuery, ChangeRequestPage, ChangeRequestState, ChangeRequestSummary,
    CheckRollupState, CiRunListQuery, CiRunPage, CloseChangeRequestInput, CreateChangeRequestInput,
    CreateIssueInput, CreateReleaseDraftInput, DispatchWorkflowInput, ForgeCapabilities,
    ForgeCheckAnnotation, ForgeCheckRun, ForgeCiJob, ForgeCiStep, ForgeComment, ForgeDiffFile,
    ForgeEntityKind, ForgeIssueDetail, ForgeIssueSummary, ForgeKind, ForgeProjectBoard,
    ForgeProjectColumn, ForgeProjectItem, ForgeReactionTargetKind, ForgeReadiness,
    ForgeReleaseAsset, ForgeReleaseDetail, ForgeReleaseSummary, ForgeRepoLabel, ForgeRepoRef,
    ForgeReview, ForgeReviewThread, ForgeWorkflowDefinition, ForgeWorkflowRun, IssueListQuery,
    IssuePage, MergeChangeRequestInput, MergeMethod, PostCommentInput, RedactedLogTail,
    ReplyReviewThreadInput, RerunCiInput, ReviewEvent, SetIssueStateInput,
    SetReviewThreadResolvedInput, SubmitReviewInput, UpdateForgeEntityInput,
    UpdateProjectItemStatusInput,
};

use crate::cli_runner::{CliOutput, CliRequest, CliRunner};
use crate::error::{ForgeError, ForgeResult};
use crate::provider::{
    ChangeRequestProvider, CiRunProvider, ForgeCallContext, ForgeProvider, IssueProvider,
    ProjectBoardProvider, ReleaseProvider, RemoteWriteOutcome,
};
use crate::rate_limit::{RateLimitBreaker, detect_rate_limit_signal};
use crate::redaction::{
    DEFAULT_LOG_TAIL_MAX_BYTES, append_op_marker, classify_ci_failure, ensure_closes_issue,
    extract_op_marker, redact_and_tail_log, redact_text,
};

pub const MIN_GH_VERSION: &str = "2.40.0";
const MAX_DIFF_PATCH_BYTES: usize = 64 * 1024;

/// GitHub adapter backed by `gh`.
pub struct GhForgeProvider {
    runner: Arc<dyn CliRunner>,
    breaker: Arc<RateLimitBreaker>,
}

impl GhForgeProvider {
    pub fn new(runner: Arc<dyn CliRunner>, breaker: Arc<RateLimitBreaker>) -> Self {
        Self { runner, breaker }
    }

    fn gh_repo_arg(repo: &ForgeRepoRef) -> String {
        if repo.host.eq_ignore_ascii_case("github.com") {
            repo.full_name()
        } else {
            repo.repo_key()
        }
    }

    /// Resolves a transient per-invocation token when an explicit `account_login` override is bound.
    /// The token is never persisted or logged.
    async fn resolve_transient_token(
        &self,
        host: &str,
        account_login: Option<&str>,
    ) -> ForgeResult<Option<String>> {
        let Some(login) = account_login.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(None);
        };
        let req = CliRequest::new(
            "gh",
            vec![
                "auth".into(),
                "token".into(),
                "--hostname".into(),
                host.to_string(),
                "--user".into(),
                login.to_string(),
            ],
        )
        .with_host(host)
        .with_timeout_ms(5_000);
        let out = self.runner.run(req).await?;
        if !out.success() {
            return Err(ForgeError::NotAuthenticated {
                host: host.to_string(),
                detail: format!("failed to obtain gh token for account '{login}'"),
            });
        }
        let token = out.stdout.trim().to_string();
        if token.is_empty() {
            Ok(None)
        } else {
            Ok(Some(token))
        }
    }

    async fn run_gh(
        &self,
        host: &str,
        args: Vec<String>,
        stdin: Option<Vec<u8>>,
        dedup_key: Option<String>,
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

        let mut req = CliRequest::new("gh", args).with_host(host);
        if let Some(bytes) = stdin {
            req = req.with_stdin(bytes);
        }
        if let Some(key) = dedup_key {
            let scoped = match ctx.account_login.as_deref() {
                Some(login) => format!("{login}@{key}"),
                None => key,
            };
            req = req.with_dedup_key(scoped);
        }
        if !host.eq_ignore_ascii_case("github.com") {
            req = req.with_env("GH_HOST", host.to_string());
        }
        let token_override = if let Some(ephemeral) = ctx
            .ephemeral_token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(ephemeral.to_string())
        } else {
            self.resolve_transient_token(host, ctx.account_login.as_deref())
                .await?
        };
        if let Some(token) = token_override {
            let env_var = if host.eq_ignore_ascii_case("github.com") {
                "GH_TOKEN"
            } else {
                "GH_ENTERPRISE_TOKEN"
            };
            req = req.with_env(env_var, token);
        }

        let output = self.runner.run(req).await?;
        if output.success() {
            self.breaker
                .record_success(host, ctx.account_login.as_deref());
            return Ok(output);
        }

        let combined_err = format!("{}\n{}", output.stderr, output.stdout);
        if let Some((explicit_reset, secondary)) = detect_rate_limit_signal(&combined_err) {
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

        let lower = combined_err.to_ascii_lowercase();
        if lower.contains("not logged into")
            || lower.contains("authentication failed")
            || lower.contains("http 401")
        {
            return Err(ForgeError::NotAuthenticated {
                host: host.to_string(),
                detail: redact_text(output.stderr.trim()),
            });
        }

        if lower.contains("head branch was modified")
            || lower.contains("does not match")
            || lower.contains("expected head sha")
        {
            return Err(ForgeError::HeadShaMismatch {
                expected: "pinned".to_string(),
                actual: redact_text(output.stderr.trim()),
            });
        }

        let raw_message = if output.stderr.trim().is_empty() {
            output.stdout.trim()
        } else {
            output.stderr.trim()
        };
        if let Some(concise_scope_err) = summarize_gh_missing_scope_error(host, raw_message) {
            return Err(ForgeError::CommandFailed {
                exit_code: output.exit_code,
                message: concise_scope_err,
                definitely_not_executed: true,
            });
        }

        // For 4xx validation errors we know remote state did not mutate.
        let definitely_not_executed = !is_write
            || lower.contains("http 422")
            || lower.contains("http 404")
            || lower.contains("http 403")
            || lower.contains("already exists")
            || lower.contains("not mergeable");

        Err(ForgeError::CommandFailed {
            exit_code: output.exit_code,
            message: redact_text(raw_message),
            definitely_not_executed,
        })
    }

    async fn run_graphql(
        &self,
        repo: &ForgeRepoRef,
        query: &str,
        vars: Vec<(&str, String)>,
        dedup_key: Option<String>,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<Value> {
        let mut args = vec![
            "api".to_string(),
            "graphql".to_string(),
            "--hostname".to_string(),
            repo.host.clone(),
            "-f".to_string(),
            format!("query={query}"),
        ];
        for (name, val) in vars {
            if val.chars().all(|c| c.is_ascii_digit()) && !val.is_empty() {
                args.push("-F".to_string());
            } else {
                args.push("-f".to_string());
            }
            args.push(format!("{name}={val}"));
        }

        let out = self
            .run_gh(&repo.host, args, None, dedup_key, ctx, false)
            .await?;
        let parsed: Value = serde_json::from_str(&out.stdout)
            .map_err(|e| ForgeError::ParseError(format!("invalid graphql JSON: {e}")))?;
        if let Some(errors) = parsed.get("errors").and_then(Value::as_array)
            && !errors.is_empty()
            && parsed.get("data").is_none_or(Value::is_null)
        {
            let msg = errors
                .iter()
                .filter_map(|e| e.get("message").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("; ");
            return Err(ForgeError::CommandFailed {
                exit_code: Some(1),
                message: redact_text(&msg),
                definitely_not_executed: true,
            });
        }
        Ok(parsed)
    }

    async fn run_graphql_mutation(
        &self,
        repo: &ForgeRepoRef,
        query: &str,
        variables: Value,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<Value> {
        let payload = serde_json::json!({
            "query": query,
            "variables": variables,
        });
        let stdin = serde_json::to_vec(&payload).map_err(|e| {
            ForgeError::ParseError(format!("failed to encode graphql payload: {e}"))
        })?;
        let args = vec![
            "api".to_string(),
            "graphql".to_string(),
            "--hostname".to_string(),
            repo.host.clone(),
            "--input".to_string(),
            "-".to_string(),
        ];

        let out = self
            .run_gh(&repo.host, args, Some(stdin), None, ctx, true)
            .await?;
        let parsed: Value = serde_json::from_str(&out.stdout)
            .map_err(|e| ForgeError::ParseError(format!("invalid graphql mutation JSON: {e}")))?;
        if let Some(errors) = parsed.get("errors").and_then(Value::as_array)
            && !errors.is_empty()
        {
            let msg = errors
                .iter()
                .filter_map(|e| e.get("message").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("; ");
            return Err(ForgeError::CommandFailed {
                exit_code: Some(1),
                message: redact_text(&msg),
                definitely_not_executed: false,
            });
        }
        Ok(parsed)
    }

    async fn edit_entity_cli(
        &self,
        subcmd: &str,
        input: &UpdateForgeEntityInput,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome> {
        let mut args = vec![
            subcmd.to_string(),
            "edit".to_string(),
            input.number.to_string(),
            "--repo".to_string(),
            Self::gh_repo_arg(&input.repo),
        ];
        let mut mutated = false;

        if let Some(title) = input.title.as_deref() {
            let trimmed = title.trim();
            if trimmed.is_empty() {
                return Err(ForgeError::PolicyRejected(
                    "title cannot be empty".to_string(),
                ));
            }
            args.push("--title".to_string());
            args.push(trimmed.to_string());
            mutated = true;
        }

        let stdin_bytes = if let Some(body) = input.body.as_ref() {
            args.push("--body-file".to_string());
            args.push("-".to_string());
            mutated = true;
            Some(body.as_bytes().to_vec())
        } else {
            None
        };

        for label in &input.add_labels {
            let trimmed = label.trim();
            if !trimmed.is_empty() {
                args.push("--add-label".to_string());
                args.push(trimmed.to_string());
                mutated = true;
            }
        }
        for label in &input.remove_labels {
            let trimmed = label.trim();
            if !trimmed.is_empty() {
                args.push("--remove-label".to_string());
                args.push(trimmed.to_string());
                mutated = true;
            }
        }
        for assignee in &input.add_assignees {
            let normalized = normalize_gh_assignee(assignee);
            if !normalized.is_empty() {
                args.push("--add-assignee".to_string());
                args.push(normalized);
                mutated = true;
            }
        }
        for assignee in &input.remove_assignees {
            let normalized = normalize_gh_assignee(assignee);
            if !normalized.is_empty() {
                args.push("--remove-assignee".to_string());
                args.push(normalized);
                mutated = true;
            }
        }

        if !mutated {
            return Err(ForgeError::PolicyRejected(
                "no changes specified for edit".to_string(),
            ));
        }

        let out = self
            .run_gh(&input.repo.host, args, stdin_bytes, None, ctx, true)
            .await?;

        let label = if subcmd == "pr" {
            "Pull Request updated"
        } else {
            "Issue updated"
        };
        Ok(RemoteWriteOutcome {
            entity_number: Some(input.number),
            html_url: extract_first_url(&out.stdout),
            message: Some(label.to_string()),
        })
    }
}

fn normalize_gh_assignee(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("@me") || trimmed.eq_ignore_ascii_case("@copilot") {
        trimmed.to_ascii_lowercase()
    } else {
        trimmed.trim_start_matches('@').to_string()
    }
}

#[async_trait]
impl ForgeProvider for GhForgeProvider {
    fn kind(&self) -> ForgeKind {
        ForgeKind::GitHub
    }

    fn capabilities(&self) -> ForgeCapabilities {
        ForgeCapabilities::github()
    }

    async fn probe_readiness(
        &self,
        host: &str,
        account_login: Option<&str>,
    ) -> ForgeResult<ForgeReadiness> {
        let rate_limit_reset_at_ms = self.breaker.active_reset_at_ms(host, account_login);

        let ver_res = self
            .runner
            .run(CliRequest::new("gh", vec!["--version".into()]).with_timeout_ms(5_000))
            .await;

        let ver_out = match ver_res {
            Ok(out) if out.success() => out,
            Ok(out) => {
                return Ok(ForgeReadiness {
                    kind: ForgeKind::GitHub,
                    host: host.to_string(),
                    binary_present: true,
                    cli_version: None,
                    version_supported: false,
                    authenticated: false,
                    active_login: None,
                    missing_scopes: Vec::new(),
                    rate_limit_reset_at_ms,
                    diagnostic: Some(redact_text(out.stderr.trim())),
                });
            }
            Err(ForgeError::BinaryNotFound { .. }) => {
                return Ok(ForgeReadiness {
                    kind: ForgeKind::GitHub,
                    host: host.to_string(),
                    binary_present: false,
                    cli_version: None,
                    version_supported: false,
                    authenticated: false,
                    active_login: None,
                    missing_scopes: Vec::new(),
                    rate_limit_reset_at_ms,
                    diagnostic: Some(
                        "Install GitHub CLI (`gh >= 2.40.0`) to enable Repo Hub.".into(),
                    ),
                });
            }
            Err(err) => return Err(err),
        };

        let parsed_ver = parse_gh_version(&ver_out.stdout);
        let min_ver = Version::parse(MIN_GH_VERSION).expect("valid min gh version");
        let version_supported = parsed_ver.as_ref().is_some_and(|v| *v >= min_ver);
        let cli_version = parsed_ver.as_ref().map(ToString::to_string);

        let auth_out = self
            .runner
            .run(
                CliRequest::new(
                    "gh",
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

        let combined = format!("{}\n{}", auth_out.stdout, auth_out.stderr);
        let authenticated = auth_out.success();
        let active_login = parse_active_login(&combined, account_login);
        let missing_scopes = detect_missing_scopes(&combined, authenticated);

        let diagnostic = if !version_supported {
            Some(format!(
                "gh version {} is older than minimum supported {MIN_GH_VERSION}",
                cli_version.as_deref().unwrap_or("unknown")
            ))
        } else if !authenticated {
            Some(format!(
                "Run `gh auth login --hostname {host}` to authenticate."
            ))
        } else if !missing_scopes.is_empty() {
            Some(format!(
                "Missing token scopes: {}",
                missing_scopes.join(", ")
            ))
        } else {
            None
        };

        Ok(ForgeReadiness {
            kind: ForgeKind::GitHub,
            host: host.to_string(),
            binary_present: true,
            cli_version,
            version_supported,
            authenticated,
            active_login,
            missing_scopes,
            rate_limit_reset_at_ms,
            diagnostic,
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

    fn project_boards(&self) -> Option<&dyn ProjectBoardProvider> {
        Some(self)
    }
}

#[async_trait]
impl ChangeRequestProvider for GhForgeProvider {
    async fn list_change_requests(
        &self,
        repo: &ForgeRepoRef,
        query: &ChangeRequestListQuery,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<ChangeRequestPage> {
        let limit = query.limit.clamp(1, 50);
        let state_clause = match query.state.as_deref().unwrap_or("open") {
            "closed" => "is:closed is:unmerged",
            "merged" => "is:merged",
            "all" => "",
            _ => "is:open",
        };
        let mut search_parts = vec![format!("repo:{}", repo.full_name()), "is:pr".to_string()];
        if !state_clause.is_empty() {
            search_parts.push(state_clause.to_string());
        }
        if let Some(author) = query.author.as_deref().filter(|s| !s.trim().is_empty()) {
            search_parts.push(format_gh_search_author(author));
        }
        if query.review_requested {
            search_parts.push("review-requested:@me".to_string());
        }
        if let Some(search) = query.search.as_deref().filter(|s| !s.trim().is_empty()) {
            search_parts.push(search.trim().to_string());
        }
        let search_query = search_parts.join(" ");

        const GQL_LIST_PRS: &str = r#"
query($q: String!, $first: Int!, $after: String) {
  search(query: $q, type: ISSUE, first: $first, after: $after) {
    pageInfo { hasNextPage endCursor }
    nodes {
      ... on PullRequest {
        number
        title
        state
        isDraft
        url
        updatedAt
        headRefName
        headRefOid
        baseRefName
        isCrossRepository
        reviewDecision
        mergeable
        additions
        deletions
        changedFiles
        author { __typename login }
        comments { totalCount }
        reviewThreads(first: 50) { nodes { isResolved } }
        commits(last: 1) {
          nodes {
            commit {
              statusCheckRollup {
                state
                contexts(first: 25) {
                  totalCount
                  nodes {
                    ... on CheckRun { conclusion }
                    ... on StatusContext { state }
                  }
                }
              }
            }
          }
        }
      }
    }
  }
}
"#;

        let mut vars = vec![("q", search_query.clone()), ("first", limit.to_string())];
        if let Some(cursor) = query.cursor.as_deref().filter(|s| !s.is_empty()) {
            vars.push(("after", cursor.to_string()));
        }
        let dedup = format!(
            "gh:list_prs:{}:{}:{}:{:?}",
            repo.repo_key(),
            search_query,
            limit,
            query.cursor
        );
        let json = self
            .run_graphql(repo, GQL_LIST_PRS, vars, Some(dedup), ctx)
            .await?;

        let search = &json["data"]["search"];
        let next_cursor = if search["pageInfo"]["hasNextPage"].as_bool().unwrap_or(false) {
            search["pageInfo"]["endCursor"].as_str().map(String::from)
        } else {
            None
        };

        let items = search["nodes"]
            .as_array()
            .map(|nodes| {
                nodes
                    .iter()
                    .filter_map(|node| parse_pr_summary(repo, node))
                    .collect()
            })
            .unwrap_or_default();

        Ok(ChangeRequestPage {
            items,
            next_cursor,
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
        const GQL_PR_DETAIL: &str = r#"
query($owner: String!, $name: String!, $number: Int!) {
  repository(owner: $owner, name: $name) {
    pullRequest(number: $number) {
      number
      title
      body
      state
      isDraft
      url
      updatedAt
      headRefName
      headRefOid
      baseRefName
      isCrossRepository
      reviewDecision
      mergeable
      additions
      deletions
      changedFiles
      author { __typename login }
      labels(first: 20) { nodes { name } }
      assignees(first: 20) { nodes { login } }
      reviewRequests(first: 20) {
        nodes {
          requestedReviewer {
            ... on User { login }
            ... on Team { slug }
          }
        }
      }
      commits(last: 1) {
        totalCount
        nodes {
          commit {
            statusCheckRollup {
              state
              contexts(first: 50) {
                totalCount
                nodes {
                  ... on CheckRun {
                    id
                    name
                    status
                    conclusion
                    detailsUrl
                    startedAt
                    completedAt
                    checkSuite { workflowRun { databaseId workflow { name } } }
                  }
                  ... on StatusContext {
                    id
                    context
                    state
                    targetUrl
                    createdAt
                  }
                }
              }
            }
          }
        }
      }
      reviews(first: 50) {
        nodes {
          id
          state
          body
          url
          submittedAt
          author { __typename login }
        }
      }
      comments(last: 50) {
        totalCount
        nodes {
          id
          body
          url
          createdAt
          updatedAt
          author { __typename login }
        }
      }
      reviewThreads(first: 50) {
        nodes {
          id
          path
          line
          diffSide
          isResolved
          isOutdated
          comments(first: 20) {
            nodes {
              id
              body
              url
              createdAt
              updatedAt
              author { __typename login }
            }
          }
        }
      }
    }
  }
}
"#;

        let vars = vec![
            ("owner", repo.owner.clone()),
            ("name", repo.name.clone()),
            ("number", number.to_string()),
        ];
        let dedup = format!("gh:pr_detail:{}#{}", repo.repo_key(), number);
        let json = self
            .run_graphql(repo, GQL_PR_DETAIL, vars, Some(dedup), ctx)
            .await?;

        let pr = &json["data"]["repository"]["pullRequest"];
        if pr.is_null() {
            return Err(ForgeError::CommandFailed {
                exit_code: Some(1),
                message: format!("PR #{number} not found in {}", repo.repo_key()),
                definitely_not_executed: true,
            });
        }
        let summary = parse_pr_summary(repo, pr)
            .ok_or_else(|| ForgeError::ParseError("missing required PR fields".to_string()))?;

        let body = pr["body"].as_str().unwrap_or_default().to_string();
        let labels = extract_string_nodes(&pr["labels"]["nodes"], "name");
        let assignees = extract_string_nodes(&pr["assignees"]["nodes"], "login");
        let requested_reviewers = pr["reviewRequests"]["nodes"]
            .as_array()
            .map(|nodes| {
                nodes
                    .iter()
                    .filter_map(|n| {
                        n["requestedReviewer"]["login"]
                            .as_str()
                            .or_else(|| n["requestedReviewer"]["slug"].as_str())
                            .map(String::from)
                    })
                    .collect()
            })
            .unwrap_or_default();

        let commits_count = pr["commits"]["totalCount"].as_u64().unwrap_or(0) as u32;
        let checks = parse_check_runs(&pr["commits"]["nodes"]);
        let reviews = parse_reviews(&pr["reviews"]["nodes"]);
        let timeline_comments = parse_comments(&pr["comments"]["nodes"]);
        let review_threads = parse_review_threads(&pr["reviewThreads"]["nodes"]);

        Ok(ChangeRequestDetail {
            summary,
            body,
            labels,
            assignees,
            requested_reviewers,
            commits_count,
            checks,
            reviews,
            timeline_comments,
            review_threads,
            usage_attribution: None,
        })
    }

    async fn get_change_request_for_branch(
        &self,
        repo: &ForgeRepoRef,
        branch: &str,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<Option<ChangeRequestSummary>> {
        const GQL_PR_FOR_BRANCH: &str = r#"
query($owner: String!, $name: String!, $headRefName: String!) {
  repository(owner: $owner, name: $name) {
    pullRequests(headRefName: $headRefName, first: 5, orderBy: {field: UPDATED_AT, direction: DESC}) {
      nodes {
        number
        title
        state
        isDraft
        url
        updatedAt
        headRefName
        headRefOid
        baseRefName
        isCrossRepository
        reviewDecision
        mergeable
        additions
        deletions
        changedFiles
        author { __typename login }
        comments { totalCount }
        reviewThreads(first: 50) { nodes { isResolved } }
        commits(last: 1) {
          nodes {
            commit {
              statusCheckRollup { state }
            }
          }
        }
      }
    }
  }
}
"#;
        let vars = vec![
            ("owner", repo.owner.clone()),
            ("name", repo.name.clone()),
            ("headRefName", branch.to_string()),
        ];
        let dedup = format!("gh:pr_branch:{}:{}", repo.repo_key(), branch);
        let json = self
            .run_graphql(repo, GQL_PR_FOR_BRANCH, vars, Some(dedup), ctx)
            .await?;

        let nodes = json["data"]["repository"]["pullRequests"]["nodes"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let summaries: Vec<ChangeRequestSummary> = nodes
            .iter()
            .filter_map(|n| parse_pr_summary(repo, n))
            .collect();

        // Prefer open/draft PR over previously merged/closed PR on the same branch name.
        let chosen = summaries
            .iter()
            .find(|pr| {
                matches!(
                    pr.state,
                    ChangeRequestState::Open | ChangeRequestState::Draft
                )
            })
            .or_else(|| summaries.first())
            .cloned();
        Ok(chosen)
    }

    async fn get_change_request_diff(
        &self,
        repo: &ForgeRepoRef,
        number: u64,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<Vec<ForgeDiffFile>> {
        let endpoint = format!("repos/{}/{}/pulls/{number}/files", repo.owner, repo.name);
        let args = vec![
            "api".to_string(),
            "--hostname".to_string(),
            repo.host.clone(),
            endpoint,
            "--paginate".to_string(),
        ];
        let dedup = format!("gh:pr_diff:{}#{}", repo.repo_key(), number);
        let out = self
            .run_gh(&repo.host, args, None, Some(dedup), ctx, false)
            .await?;

        let files = parse_paginated_json_array(&out.stdout)?;
        let mut out_files = Vec::with_capacity(files.len());
        for f in files {
            let path = f["filename"].as_str().unwrap_or_default().to_string();
            let previous_path = f["previous_filename"].as_str().map(String::from);
            let status = f["status"].as_str().unwrap_or("modified").to_string();
            let additions = f["additions"].as_u64().unwrap_or(0) as u32;
            let deletions = f["deletions"].as_u64().unwrap_or(0) as u32;
            let raw_patch = f["patch"].as_str();
            let (patch, truncated) = match raw_patch {
                Some(p) if p.len() > MAX_DIFF_PATCH_BYTES => {
                    let mut end = MAX_DIFF_PATCH_BYTES;
                    while end > 0 && !p.is_char_boundary(end) {
                        end -= 1;
                    }
                    (Some(p[..end].to_string()), true)
                }
                Some(p) => (Some(p.to_string()), false),
                None => (None, true),
            };
            out_files.push(ForgeDiffFile {
                path,
                previous_path,
                status,
                additions,
                deletions,
                patch,
                truncated,
                viewed: false,
            });
        }
        Ok(out_files)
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
            "pr".to_string(),
            "create".to_string(),
            "--repo".to_string(),
            Self::gh_repo_arg(&input.repo),
            "--head".to_string(),
            input.head_ref.clone(),
            "--base".to_string(),
            input.base_ref.clone(),
            "--title".to_string(),
            input.title.clone(),
            "--body-file".to_string(),
            "-".to_string(),
        ];
        if input.draft {
            args.push("--draft".to_string());
        }
        for reviewer in &input.reviewers {
            let trimmed = reviewer.trim().trim_start_matches('@');
            if !trimmed.is_empty() {
                args.push("--reviewer".to_string());
                args.push(trimmed.to_string());
            }
        }
        for label in &input.labels {
            let trimmed = label.trim();
            if !trimmed.is_empty() {
                args.push("--label".to_string());
                args.push(trimmed.to_string());
            }
        }

        let out = self
            .run_gh(
                &input.repo.host,
                args,
                Some(body.into_bytes()),
                None,
                ctx,
                true,
            )
            .await?;

        let url = extract_first_url(&out.stdout);
        let entity_number = url.as_deref().and_then(extract_trailing_number);

        Ok(RemoteWriteOutcome {
            entity_number,
            html_url: url,
            message: Some("Pull Request created".to_string()),
        })
    }

    async fn submit_review(
        &self,
        input: &SubmitReviewInput,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome> {
        // Hard invariant: agents/bots can never auto-approve a PR without explicit human confirmation.
        if input.event == ReviewEvent::Approve && !input.human_confirmed {
            return Err(ForgeError::PolicyRejected(
                "PR approval requires explicit human confirmation".to_string(),
            ));
        }

        let body = match ctx.op_marker.as_deref() {
            Some(marker) => append_op_marker(&input.body, marker),
            None => input.body.clone(),
        };

        let event_flag = match input.event {
            ReviewEvent::Comment => "--comment",
            ReviewEvent::Approve => "--approve",
            ReviewEvent::RequestChanges => "--request-changes",
        };

        let args = vec![
            "pr".to_string(),
            "review".to_string(),
            input.pr_number.to_string(),
            "--repo".to_string(),
            Self::gh_repo_arg(&input.repo),
            event_flag.to_string(),
            "--body-file".to_string(),
            "-".to_string(),
        ];

        self.run_gh(
            &input.repo.host,
            args,
            Some(body.into_bytes()),
            None,
            ctx,
            true,
        )
        .await?;

        Ok(RemoteWriteOutcome {
            entity_number: Some(input.pr_number),
            html_url: Some(format!(
                "https://{}/{}/pull/{}",
                input.repo.host,
                input.repo.full_name(),
                input.pr_number
            )),
            message: Some("Review submitted".to_string()),
        })
    }

    async fn reply_review_thread(
        &self,
        input: &ReplyReviewThreadInput,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome> {
        let thread_id = input.thread_id.trim();
        let raw_body = input.body.trim();
        if thread_id.is_empty() {
            return Err(ForgeError::PolicyRejected(
                "review thread id must not be empty".to_string(),
            ));
        }
        if raw_body.is_empty() {
            return Err(ForgeError::PolicyRejected(
                "review thread reply body must not be empty".to_string(),
            ));
        }

        let body = match ctx.op_marker.as_deref() {
            Some(marker) => append_op_marker(raw_body, marker),
            None => raw_body.to_string(),
        };

        const MUTATION_REPLY: &str = r#"
mutation($threadId: ID!, $body: String!) {
  addPullRequestReviewThreadReply(input: { pullRequestReviewThreadId: $threadId, body: $body }) {
    comment {
      id
      url
    }
  }
}
"#;
        let json = self
            .run_graphql_mutation(
                &input.repo,
                MUTATION_REPLY,
                serde_json::json!({
                    "threadId": thread_id,
                    "body": body,
                }),
                ctx,
            )
            .await?;

        let html_url = json["data"]["addPullRequestReviewThreadReply"]["comment"]["url"]
            .as_str()
            .map(String::from)
            .or_else(|| {
                Some(format!(
                    "https://{}/{}/pull/{}",
                    input.repo.host,
                    input.repo.full_name(),
                    input.pr_number
                ))
            });

        Ok(RemoteWriteOutcome {
            entity_number: Some(input.pr_number),
            html_url,
            message: Some("Review reply posted".to_string()),
        })
    }

    async fn set_review_thread_resolved(
        &self,
        input: &SetReviewThreadResolvedInput,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome> {
        let thread_id = input.thread_id.trim();
        if thread_id.is_empty() {
            return Err(ForgeError::PolicyRejected(
                "review thread id must not be empty".to_string(),
            ));
        }

        const MUTATION_RESOLVE: &str = r#"
mutation($threadId: ID!) {
  resolveReviewThread(input: { threadId: $threadId }) {
    thread {
      id
      isResolved
    }
  }
}
"#;
        const MUTATION_UNRESOLVE: &str = r#"
mutation($threadId: ID!) {
  unresolveReviewThread(input: { threadId: $threadId }) {
    thread {
      id
      isResolved
    }
  }
}
"#;

        let query = if input.resolved {
            MUTATION_RESOLVE
        } else {
            MUTATION_UNRESOLVE
        };
        self.run_graphql_mutation(
            &input.repo,
            query,
            serde_json::json!({ "threadId": thread_id }),
            ctx,
        )
        .await?;

        Ok(RemoteWriteOutcome {
            entity_number: Some(input.pr_number),
            html_url: Some(format!(
                "https://{}/{}/pull/{}",
                input.repo.host,
                input.repo.full_name(),
                input.pr_number
            )),
            message: Some(if input.resolved {
                "Review thread resolved".to_string()
            } else {
                "Review thread reopened".to_string()
            }),
        })
    }

    async fn merge_change_request(
        &self,
        input: &MergeChangeRequestInput,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome> {
        let sha = input.expected_head_sha.trim();
        if sha.is_empty() {
            return Err(ForgeError::PolicyRejected(
                "expected_head_sha is mandatory for merge operations".to_string(),
            ));
        }

        let method_flag = match input.method {
            MergeMethod::Merge => "--merge",
            MergeMethod::Squash => "--squash",
            MergeMethod::Rebase => "--rebase",
        };

        let mut args = vec![
            "pr".to_string(),
            "merge".to_string(),
            input.pr_number.to_string(),
            "--repo".to_string(),
            Self::gh_repo_arg(&input.repo),
            method_flag.to_string(),
            "--match-head-commit".to_string(),
            sha.to_string(),
        ];
        if input.delete_branch {
            args.push("--delete-branch".to_string());
        }
        if let Some(title) = input
            .commit_title
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            args.push("--subject".to_string());
            args.push(title.to_string());
        }
        if let Some(msg) = input
            .commit_message
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            args.push("--body".to_string());
            args.push(msg.to_string());
        }

        self.run_gh(&input.repo.host, args, None, None, ctx, true)
            .await?;

        Ok(RemoteWriteOutcome {
            entity_number: Some(input.pr_number),
            html_url: Some(format!(
                "https://{}/{}/pull/{}",
                input.repo.host,
                input.repo.full_name(),
                input.pr_number
            )),
            message: Some("Pull Request merged".to_string()),
        })
    }

    async fn close_change_request(
        &self,
        input: &CloseChangeRequestInput,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome> {
        let mut args = vec![
            "pr".to_string(),
            "close".to_string(),
            input.pr_number.to_string(),
            "--repo".to_string(),
            Self::gh_repo_arg(&input.repo),
        ];
        if let Some(comment) = input
            .comment
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let body = match ctx.op_marker.as_deref() {
                Some(marker) => append_op_marker(comment, marker),
                None => comment.to_string(),
            };
            args.push("--comment".to_string());
            args.push(body);
        }
        self.run_gh(&input.repo.host, args, None, None, ctx, true)
            .await?;

        Ok(RemoteWriteOutcome {
            entity_number: Some(input.pr_number),
            html_url: Some(format!(
                "https://{}/{}/pull/{}",
                input.repo.host,
                input.repo.full_name(),
                input.pr_number
            )),
            message: Some("Pull Request closed".to_string()),
        })
    }

    async fn update_change_request(
        &self,
        input: &UpdateForgeEntityInput,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome> {
        self.edit_entity_cli("pr", input, ctx).await
    }

    async fn post_comment(
        &self,
        input: &PostCommentInput,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome> {
        let body = match ctx.op_marker.as_deref() {
            Some(marker) => append_op_marker(&input.body, marker),
            None => input.body.clone(),
        };
        let subcmd = match input.entity_kind {
            ForgeEntityKind::Pr => "pr",
            ForgeEntityKind::Issue => "issue",
        };
        let args = vec![
            subcmd.to_string(),
            "comment".to_string(),
            input.entity_number.to_string(),
            "--repo".to_string(),
            Self::gh_repo_arg(&input.repo),
            "--body-file".to_string(),
            "-".to_string(),
        ];
        let out = self
            .run_gh(
                &input.repo.host,
                args,
                Some(body.into_bytes()),
                None,
                ctx,
                true,
            )
            .await?;

        Ok(RemoteWriteOutcome {
            entity_number: Some(input.entity_number),
            html_url: extract_first_url(&out.stdout),
            message: Some("Comment posted".to_string()),
        })
    }

    async fn reconcile_marker(
        &self,
        repo: &ForgeRepoRef,
        entity_kind: ForgeEntityKind,
        entity_number: Option<u64>,
        op_marker: &str,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<Option<RemoteWriteOutcome>> {
        if let Some(num) = entity_number {
            match entity_kind {
                ForgeEntityKind::Pr => {
                    let detail = self.get_change_request_detail(repo, num, ctx).await?;
                    if detail.body.contains(op_marker) {
                        return Ok(Some(RemoteWriteOutcome {
                            entity_number: Some(num),
                            html_url: Some(detail.summary.html_url),
                            message: Some("Reconciled from PR body".to_string()),
                        }));
                    }
                    if let Some(c) = detail
                        .timeline_comments
                        .iter()
                        .find(|c| c.body.contains(op_marker))
                    {
                        return Ok(Some(RemoteWriteOutcome {
                            entity_number: Some(num),
                            html_url: Some(c.html_url.clone()),
                            message: Some("Reconciled from PR comment".to_string()),
                        }));
                    }
                }
                ForgeEntityKind::Issue => {
                    let detail = self.get_issue_detail(repo, num, ctx).await?;
                    if detail.body.contains(op_marker) {
                        return Ok(Some(RemoteWriteOutcome {
                            entity_number: Some(num),
                            html_url: Some(detail.summary.html_url),
                            message: Some("Reconciled from Issue body".to_string()),
                        }));
                    }
                    if let Some(c) = detail.comments.iter().find(|c| c.body.contains(op_marker)) {
                        return Ok(Some(RemoteWriteOutcome {
                            entity_number: Some(num),
                            html_url: Some(c.html_url.clone()),
                            message: Some("Reconciled from Issue comment".to_string()),
                        }));
                    }
                }
            }
        }
        Ok(None)
    }
}

#[async_trait]
impl IssueProvider for GhForgeProvider {
    async fn list_issues(
        &self,
        repo: &ForgeRepoRef,
        query: &IssueListQuery,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<IssuePage> {
        let limit = query.limit.clamp(1, 50);
        let mut search_parts = vec![format!("repo:{}", repo.full_name()), "is:issue".to_string()];
        match query.state.as_deref().unwrap_or("open") {
            "closed" => search_parts.push("is:closed".to_string()),
            "all" => {}
            _ => search_parts.push("is:open".to_string()),
        }
        if let Some(author) = query.author.as_deref().filter(|s| !s.trim().is_empty()) {
            search_parts.push(format_gh_search_author(author));
        }
        if let Some(assignee) = query.assignee.as_deref().filter(|s| !s.trim().is_empty()) {
            search_parts.push(format!("assignee:{}", assignee.trim()));
        }
        if let Some(label) = query.label.as_deref().filter(|s| !s.trim().is_empty()) {
            search_parts.push(format!("label:\"{}\"", label.trim()));
        }
        if let Some(search) = query.search.as_deref().filter(|s| !s.trim().is_empty()) {
            search_parts.push(search.trim().to_string());
        }
        let search_query = search_parts.join(" ");

        const GQL_LIST_ISSUES: &str = r#"
query($q: String!, $first: Int!, $after: String) {
  search(query: $q, type: ISSUE, first: $first, after: $after) {
    pageInfo { hasNextPage endCursor }
    nodes {
      ... on Issue {
        number
        title
        state
        url
        updatedAt
        author { __typename login }
        labels(first: 10) { nodes { name } }
        assignees(first: 10) { nodes { login } }
        comments { totalCount }
      }
    }
  }
}
"#;
        let mut vars = vec![("q", search_query.clone()), ("first", limit.to_string())];
        if let Some(cursor) = query.cursor.as_deref().filter(|s| !s.is_empty()) {
            vars.push(("after", cursor.to_string()));
        }
        let dedup = format!(
            "gh:list_issues:{}:{}:{}:{:?}",
            repo.repo_key(),
            search_query,
            limit,
            query.cursor
        );
        let json = self
            .run_graphql(repo, GQL_LIST_ISSUES, vars, Some(dedup), ctx)
            .await?;

        let search = &json["data"]["search"];
        let next_cursor = if search["pageInfo"]["hasNextPage"].as_bool().unwrap_or(false) {
            search["pageInfo"]["endCursor"].as_str().map(String::from)
        } else {
            None
        };

        let items = search["nodes"]
            .as_array()
            .map(|nodes| {
                nodes
                    .iter()
                    .filter_map(|n| parse_issue_summary(repo, n))
                    .collect()
            })
            .unwrap_or_default();

        Ok(IssuePage {
            items,
            next_cursor,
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
        const GQL_ISSUE_DETAIL: &str = r#"
query($owner: String!, $name: String!, $number: Int!) {
  repository(owner: $owner, name: $name) {
    issue(number: $number) {
      number
      title
      body
      state
      url
      updatedAt
      author { __typename login }
      labels(first: 20) { nodes { name } }
      assignees(first: 20) { nodes { login } }
      comments(last: 50) {
        totalCount
        nodes {
          id
          body
          url
          createdAt
          updatedAt
          author { __typename login }
        }
      }
    }
  }
}
"#;
        let vars = vec![
            ("owner", repo.owner.clone()),
            ("name", repo.name.clone()),
            ("number", number.to_string()),
        ];
        let dedup = format!("gh:issue_detail:{}#{}", repo.repo_key(), number);
        let json = self
            .run_graphql(repo, GQL_ISSUE_DETAIL, vars, Some(dedup), ctx)
            .await?;

        let issue = &json["data"]["repository"]["issue"];
        if issue.is_null() {
            return Err(ForgeError::CommandFailed {
                exit_code: Some(1),
                message: format!("Issue #{number} not found in {}", repo.repo_key()),
                definitely_not_executed: true,
            });
        }
        let summary = parse_issue_summary(repo, issue)
            .ok_or_else(|| ForgeError::ParseError("missing required issue fields".to_string()))?;
        let body = issue["body"].as_str().unwrap_or_default().to_string();
        let comments = parse_comments(&issue["comments"]["nodes"]);

        Ok(ForgeIssueDetail {
            summary,
            body,
            comments,
            usage_attribution: None,
        })
    }

    async fn create_issue(
        &self,
        input: &CreateIssueInput,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome> {
        let body = match ctx.op_marker.as_deref() {
            Some(marker) => append_op_marker(&input.body, marker),
            None => input.body.clone(),
        };
        let mut args = vec![
            "issue".to_string(),
            "create".to_string(),
            "--repo".to_string(),
            Self::gh_repo_arg(&input.repo),
            "--title".to_string(),
            input.title.clone(),
            "--body-file".to_string(),
            "-".to_string(),
        ];
        for label in &input.labels {
            let trimmed = label.trim();
            if !trimmed.is_empty() {
                args.push("--label".to_string());
                args.push(trimmed.to_string());
            }
        }
        for assignee in &input.assignees {
            let trimmed = assignee.trim().trim_start_matches('@');
            if !trimmed.is_empty() {
                args.push("--assignee".to_string());
                args.push(trimmed.to_string());
            }
        }

        let out = self
            .run_gh(
                &input.repo.host,
                args,
                Some(body.into_bytes()),
                None,
                ctx,
                true,
            )
            .await?;

        let url = extract_first_url(&out.stdout);
        let entity_number = url.as_deref().and_then(extract_trailing_number);
        Ok(RemoteWriteOutcome {
            entity_number,
            html_url: url,
            message: Some("Issue created".to_string()),
        })
    }

    async fn update_issue(
        &self,
        input: &UpdateForgeEntityInput,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome> {
        self.edit_entity_cli("issue", input, ctx).await
    }

    async fn set_issue_state(
        &self,
        input: &SetIssueStateInput,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome> {
        let action = if input.closed { "close" } else { "reopen" };
        let args = vec![
            "issue".to_string(),
            action.to_string(),
            input.number.to_string(),
            "--repo".to_string(),
            Self::gh_repo_arg(&input.repo),
        ];
        let out = self
            .run_gh(&input.repo.host, args, None, None, ctx, true)
            .await?;
        Ok(RemoteWriteOutcome {
            entity_number: Some(input.number),
            html_url: extract_first_url(&out.stdout),
            message: Some(if input.closed {
                "Issue closed".to_string()
            } else {
                "Issue reopened".to_string()
            }),
        })
    }

    async fn list_repo_labels(
        &self,
        repo: &ForgeRepoRef,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<Vec<ForgeRepoLabel>> {
        let args = vec![
            "label".to_string(),
            "list".to_string(),
            "--repo".to_string(),
            Self::gh_repo_arg(repo),
            "--limit".to_string(),
            "100".to_string(),
            "--json".to_string(),
            "name,color,description".to_string(),
        ];
        let dedup = format!("gh:list_labels:{}", repo.repo_key());
        let out = self
            .run_gh(&repo.host, args, None, Some(dedup), ctx, false)
            .await?;
        let raw: Value = serde_json::from_str(&out.stdout)
            .map_err(|e| ForgeError::ParseError(format!("invalid label list JSON: {e}")))?;
        let labels = raw
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| {
                        let name = item.get("name").and_then(Value::as_str)?.trim().to_string();
                        if name.is_empty() {
                            return None;
                        }
                        let color = item
                            .get("color")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(String::from);
                        let description = item
                            .get("description")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(String::from);
                        Some(ForgeRepoLabel {
                            name,
                            color,
                            description,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(labels)
    }

    async fn add_reaction(
        &self,
        input: &AddForgeReactionInput,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome> {
        let endpoint = match input.target_kind {
            ForgeReactionTargetKind::Issue => format!(
                "repos/{}/{}/issues/{}/reactions",
                input.repo.owner, input.repo.name, input.target_id
            ),
            ForgeReactionTargetKind::IssueComment => format!(
                "repos/{}/{}/issues/comments/{}/reactions",
                input.repo.owner, input.repo.name, input.target_id
            ),
            ForgeReactionTargetKind::PullRequestReviewComment => format!(
                "repos/{}/{}/pulls/comments/{}/reactions",
                input.repo.owner, input.repo.name, input.target_id
            ),
        };
        let args = vec![
            "api".to_string(),
            "-X".to_string(),
            "POST".to_string(),
            "--hostname".to_string(),
            input.repo.host.clone(),
            endpoint,
            "-f".to_string(),
            format!("content={}", input.emoji.github_content()),
        ];
        self.run_gh(&input.repo.host, args, None, None, ctx, true)
            .await?;
        Ok(RemoteWriteOutcome {
            entity_number: Some(input.target_id),
            html_url: None,
            message: Some(format!("Reaction '{}' added", input.emoji.github_content())),
        })
    }
}

#[async_trait]
impl CiRunProvider for GhForgeProvider {
    async fn list_ci_runs(
        &self,
        repo: &ForgeRepoRef,
        query: &CiRunListQuery,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<CiRunPage> {
        let limit = query.limit.clamp(1, 50);
        let mut args = vec![
            "run".to_string(),
            "list".to_string(),
            "--repo".to_string(),
            Self::gh_repo_arg(repo),
            "--limit".to_string(),
            limit.to_string(),
            "--json".to_string(),
            "databaseId,workflowName,displayTitle,headBranch,headSha,event,status,conclusion,url,createdAt,updatedAt".to_string(),
        ];
        if let Some(branch) = query.branch.as_deref().filter(|s| !s.trim().is_empty()) {
            args.push("--branch".to_string());
            args.push(branch.trim().to_string());
        }
        let dedup = format!(
            "gh:ci_runs:{}:{:?}:{}",
            repo.repo_key(),
            query.branch,
            limit
        );
        let out = self
            .run_gh(&repo.host, args, None, Some(dedup), ctx, false)
            .await?;

        let arr: Vec<Value> = serde_json::from_str(&out.stdout)
            .map_err(|e| ForgeError::ParseError(format!("invalid gh run list JSON: {e}")))?;

        let items = arr
            .iter()
            .filter_map(|v| {
                let run_id = v["databaseId"].as_u64()?;
                let status = map_check_state(v["status"].as_str(), v["conclusion"].as_str());
                Some(ForgeWorkflowRun {
                    repo: repo.clone(),
                    run_id,
                    workflow_name: v["workflowName"].as_str().unwrap_or("Workflow").to_string(),
                    display_title: v["displayTitle"].as_str().unwrap_or_default().to_string(),
                    head_branch: v["headBranch"].as_str().unwrap_or_default().to_string(),
                    head_sha: v["headSha"].as_str().unwrap_or_default().to_string(),
                    event: v["event"].as_str().unwrap_or("push").to_string(),
                    status,
                    html_url: v["url"].as_str().unwrap_or_default().to_string(),
                    created_at_ms: parse_iso_ms(v["createdAt"].as_str()),
                    updated_at_ms: parse_iso_ms(v["updatedAt"].as_str()),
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

    async fn list_ci_run_jobs(
        &self,
        repo: &ForgeRepoRef,
        run_id: u64,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<Vec<ForgeCiJob>> {
        let args = vec![
            "run".to_string(),
            "view".to_string(),
            run_id.to_string(),
            "--repo".to_string(),
            Self::gh_repo_arg(repo),
            "--json".to_string(),
            "jobs".to_string(),
        ];
        let dedup = format!("gh:ci_jobs:{}:{run_id}", repo.repo_key());
        let out = self
            .run_gh(&repo.host, args, None, Some(dedup), ctx, false)
            .await?;

        let root: Value = serde_json::from_str(&out.stdout)
            .map_err(|e| ForgeError::ParseError(format!("invalid gh run view jobs JSON: {e}")))?;
        Ok(parse_ci_run_jobs(&root["jobs"]))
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
            "run".to_string(),
            "view".to_string(),
            run_id.to_string(),
            "--repo".to_string(),
            Self::gh_repo_arg(repo),
            "--log-failed".to_string(),
        ];
        let dedup = format!("gh:ci_log_failed:{}:{run_id}", repo.repo_key());
        let out = self
            .run_gh(&repo.host, args, None, Some(dedup), ctx, false)
            .await?;

        let redacted = redact_and_tail_log(&out.stdout, cap);
        let failure_categories = classify_ci_failure(&redacted.text);
        Ok(RedactedLogTail {
            repo: repo.clone(),
            run_id,
            failure_categories,
            content: redacted.text,
            truncated: redacted.truncated || out.stdout_truncated,
            redacted_secrets_count: redacted.redacted_count,
        })
    }

    async fn rerun_ci(
        &self,
        input: &RerunCiInput,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome> {
        let mut args = vec![
            "run".to_string(),
            "rerun".to_string(),
            input.run_id.to_string(),
            "--repo".to_string(),
            Self::gh_repo_arg(&input.repo),
        ];
        if input.failed_only {
            args.push("--failed".to_string());
        }
        self.run_gh(&input.repo.host, args, None, None, ctx, true)
            .await?;

        Ok(RemoteWriteOutcome {
            entity_number: Some(input.run_id),
            html_url: Some(format!(
                "https://{}/{}/actions/runs/{}",
                input.repo.host,
                input.repo.full_name(),
                input.run_id
            )),
            message: Some("CI run re-triggered".to_string()),
        })
    }

    async fn list_workflows(
        &self,
        repo: &ForgeRepoRef,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<Vec<ForgeWorkflowDefinition>> {
        let args = vec![
            "workflow".to_string(),
            "list".to_string(),
            "--repo".to_string(),
            Self::gh_repo_arg(repo),
            "--limit".to_string(),
            "50".to_string(),
            "--json".to_string(),
            "id,name,path,state".to_string(),
        ];
        let dedup = format!("gh:workflows:{}", repo.repo_key());
        let out = self
            .run_gh(&repo.host, args, None, Some(dedup), ctx, false)
            .await?;

        let arr: Vec<Value> = serde_json::from_str(&out.stdout)
            .map_err(|e| ForgeError::ParseError(format!("invalid gh workflow list JSON: {e}")))?;
        let items = arr
            .iter()
            .filter_map(|v| {
                let id = v["id"].as_u64()?;
                let name = v["name"].as_str().unwrap_or_default().trim().to_string();
                let path = v["path"].as_str().unwrap_or_default().trim().to_string();
                let state = v["state"].as_str().unwrap_or("active").to_string();
                let file_name = path.rsplit('/').next().unwrap_or(&path);
                let html_url = if file_name.is_empty() {
                    format!("https://{}/{}/actions", repo.host, repo.full_name())
                } else {
                    format!(
                        "https://{}/{}/actions/workflows/{file_name}",
                        repo.host,
                        repo.full_name()
                    )
                };
                Some(ForgeWorkflowDefinition {
                    repo: repo.clone(),
                    id,
                    name: if name.is_empty() { path.clone() } else { name },
                    path,
                    state,
                    html_url,
                })
            })
            .collect();
        Ok(items)
    }

    async fn dispatch_workflow(
        &self,
        input: &DispatchWorkflowInput,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome> {
        let workflow_id = input.workflow_id.trim();
        let git_ref = input.git_ref.trim();
        if workflow_id.is_empty() || git_ref.is_empty() {
            return Err(ForgeError::PolicyRejected(
                "workflow_id and git_ref are required to dispatch a workflow".to_string(),
            ));
        }

        let mut args = vec![
            "workflow".to_string(),
            "run".to_string(),
            workflow_id.to_string(),
            "--repo".to_string(),
            Self::gh_repo_arg(&input.repo),
            "--ref".to_string(),
            git_ref.to_string(),
        ];
        for (k, v) in &input.inputs {
            let key = k.trim();
            if !key.is_empty() {
                args.push("-f".to_string());
                args.push(format!("{key}={v}"));
            }
        }
        self.run_gh(&input.repo.host, args, None, None, ctx, true)
            .await?;

        Ok(RemoteWriteOutcome {
            entity_number: None,
            html_url: Some(format!(
                "https://{}/{}/actions/workflows/{workflow_id}",
                input.repo.host,
                input.repo.full_name()
            )),
            message: Some(format!(
                "Dispatched workflow '{workflow_id}' on ref '{git_ref}'"
            )),
        })
    }

    async fn cancel_ci_run(
        &self,
        input: &CancelCiRunInput,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome> {
        let args = vec![
            "run".to_string(),
            "cancel".to_string(),
            input.run_id.to_string(),
            "--repo".to_string(),
            Self::gh_repo_arg(&input.repo),
        ];
        self.run_gh(&input.repo.host, args, None, None, ctx, true)
            .await?;

        Ok(RemoteWriteOutcome {
            entity_number: Some(input.run_id),
            html_url: Some(format!(
                "https://{}/{}/actions/runs/{}",
                input.repo.host,
                input.repo.full_name(),
                input.run_id
            )),
            message: Some(format!("Canceled CI run #{}", input.run_id)),
        })
    }

    async fn list_check_annotations(
        &self,
        repo: &ForgeRepoRef,
        run_id: u64,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<Vec<ForgeCheckAnnotation>> {
        let jobs_endpoint = format!(
            "repos/{}/{}/actions/runs/{run_id}/jobs?per_page=30",
            repo.owner, repo.name
        );
        let jobs_args = vec!["api".to_string(), jobs_endpoint];
        let dedup = format!("gh:ci_jobs_for_annotations:{}:{run_id}", repo.repo_key());
        let jobs_out = self
            .run_gh(&repo.host, jobs_args, None, Some(dedup), ctx, false)
            .await?;
        let jobs_val: Value = serde_json::from_str(&jobs_out.stdout)
            .map_err(|e| ForgeError::ParseError(format!("invalid actions jobs JSON: {e}")))?;

        let jobs = jobs_val["jobs"].as_array().cloned().unwrap_or_default();
        let mut target_jobs: Vec<(u64, String)> = jobs
            .iter()
            .filter_map(|j| {
                let id = j["id"].as_u64()?;
                let name = j["name"].as_str().unwrap_or_default().to_string();
                let conclusion = j["conclusion"].as_str().unwrap_or_default();
                let is_failed = matches!(
                    conclusion.to_ascii_lowercase().as_str(),
                    "failure" | "timed_out" | "cancelled" | "action_required"
                );
                is_failed.then_some((id, name))
            })
            .take(5)
            .collect();

        if target_jobs.is_empty() {
            target_jobs = jobs
                .iter()
                .filter_map(|j| {
                    let id = j["id"].as_u64()?;
                    let name = j["name"].as_str().unwrap_or_default().to_string();
                    Some((id, name))
                })
                .take(3)
                .collect();
        }

        let mut annotations = Vec::new();
        for (job_id, job_name) in target_jobs {
            if annotations.len() >= 30 {
                break;
            }
            let ann_endpoint = format!(
                "repos/{}/{}/check-runs/{job_id}/annotations?per_page=20",
                repo.owner, repo.name
            );
            let ann_args = vec!["api".to_string(), ann_endpoint];
            let ann_dedup = format!("gh:check_annotations:{}:{job_id}", repo.repo_key());
            let Ok(ann_out) = self
                .run_gh(&repo.host, ann_args, None, Some(ann_dedup), ctx, false)
                .await
            else {
                continue;
            };
            let Ok(arr) = serde_json::from_str::<Vec<Value>>(&ann_out.stdout) else {
                continue;
            };
            for item in arr {
                if annotations.len() >= 30 {
                    break;
                }
                let raw_message = item["message"].as_str().unwrap_or_default().trim();
                if raw_message.is_empty() {
                    continue;
                }
                let path = item["path"].as_str().unwrap_or_default().to_string();
                let start_line = item["start_line"].as_u64().unwrap_or(0) as u32;
                let end_line = item["end_line"].as_u64().unwrap_or(start_line as u64) as u32;
                let annotation_level = item["annotation_level"]
                    .as_str()
                    .unwrap_or("notice")
                    .to_string();
                let title = item["title"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(redact_text);
                annotations.push(ForgeCheckAnnotation {
                    path,
                    start_line,
                    end_line,
                    annotation_level,
                    title,
                    message: redact_text(raw_message),
                    job_name: (!job_name.is_empty()).then(|| job_name.clone()),
                });
            }
        }
        Ok(annotations)
    }
}

#[async_trait]
impl ReleaseProvider for GhForgeProvider {
    async fn list_releases(
        &self,
        repo: &ForgeRepoRef,
        limit: u32,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<Vec<ForgeReleaseSummary>> {
        let cap = limit.clamp(1, 50);
        let args = vec![
            "release".to_string(),
            "list".to_string(),
            "--repo".to_string(),
            Self::gh_repo_arg(repo),
            "--limit".to_string(),
            cap.to_string(),
            "--json".to_string(),
            "tagName,name,isDraft,isPrerelease,isLatest,publishedAt".to_string(),
        ];
        let dedup = format!("gh:releases:{}:{cap}", repo.repo_key());
        let out = self
            .run_gh(&repo.host, args, None, Some(dedup), ctx, false)
            .await?;

        let arr: Vec<Value> = serde_json::from_str(&out.stdout)
            .map_err(|e| ForgeError::ParseError(format!("invalid gh release list JSON: {e}")))?;

        let items = arr
            .iter()
            .filter_map(|v| {
                let tag_name = v["tagName"].as_str()?.to_string();
                let name = v["name"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&tag_name)
                    .to_string();
                Some(ForgeReleaseSummary {
                    repo: repo.clone(),
                    html_url: format!(
                        "https://{}/{}/releases/tag/{tag_name}",
                        repo.host,
                        repo.full_name()
                    ),
                    tag_name,
                    name,
                    is_draft: v["isDraft"].as_bool().unwrap_or(false),
                    is_prerelease: v["isPrerelease"].as_bool().unwrap_or(false),
                    is_latest: v["isLatest"].as_bool().unwrap_or(false),
                    published_at_ms: v["publishedAt"].as_str().map(|s| parse_iso_ms(Some(s))),
                })
            })
            .collect();
        Ok(items)
    }

    async fn get_release(
        &self,
        repo: &ForgeRepoRef,
        tag_name: &str,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<ForgeReleaseDetail> {
        let tag = tag_name.trim();
        if tag.is_empty() {
            return Err(ForgeError::PolicyRejected(
                "release tag name must not be empty".to_string(),
            ));
        }
        let args = vec![
            "release".to_string(),
            "view".to_string(),
            tag.to_string(),
            "--repo".to_string(),
            Self::gh_repo_arg(repo),
            "--json".to_string(),
            "tagName,name,body,author,assets,isDraft,isPrerelease,createdAt,publishedAt,url,targetCommitish,tarballUrl,zipballUrl".to_string(),
        ];
        let dedup = format!("gh:release_detail:{}:{tag}", repo.repo_key());
        let out = self
            .run_gh(&repo.host, args, None, Some(dedup), ctx, false)
            .await?;

        let val: Value = serde_json::from_str(&out.stdout)
            .map_err(|e| ForgeError::ParseError(format!("invalid gh release view JSON: {e}")))?;
        parse_release_detail(repo, &val)
    }

    async fn create_release_draft(
        &self,
        input: &CreateReleaseDraftInput,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome> {
        let tag = input.tag_name.trim();
        let title = input.title.trim();
        if tag.is_empty() || title.is_empty() {
            return Err(ForgeError::PolicyRejected(
                "release tag_name and title are required".to_string(),
            ));
        }
        let mut args = vec![
            "release".to_string(),
            "create".to_string(),
            tag.to_string(),
            "--repo".to_string(),
            Self::gh_repo_arg(&input.repo),
            "--title".to_string(),
            title.to_string(),
            "--notes-file".to_string(),
            "-".to_string(),
        ];
        if let Some(target) = input
            .target_commitish
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            args.push("--target".to_string());
            args.push(target.to_string());
        }
        if input.draft {
            args.push("--draft".to_string());
        }
        if input.prerelease {
            args.push("--prerelease".to_string());
        }
        let out = self
            .run_gh(
                &input.repo.host,
                args,
                Some(input.notes.as_bytes().to_vec()),
                None,
                ctx,
                true,
            )
            .await?;
        let url = out
            .stdout
            .lines()
            .map(str::trim)
            .find(|line| line.starts_with("http://") || line.starts_with("https://"))
            .map(str::to_string)
            .or_else(|| {
                Some(format!(
                    "https://{}/{}/releases/tag/{tag}",
                    input.repo.host,
                    input.repo.full_name()
                ))
            });
        Ok(RemoteWriteOutcome {
            entity_number: None,
            html_url: url,
            message: Some(format!("Created release draft '{tag}'")),
        })
    }
}

#[async_trait]
impl ProjectBoardProvider for GhForgeProvider {
    async fn list_project_boards(
        &self,
        repo: &ForgeRepoRef,
        limit: u32,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<Vec<ForgeProjectBoard>> {
        let cap = limit.clamp(1, 10);
        let query = r#"query($owner: String!, $name: String!, $first: Int!) {
  repository(owner: $owner, name: $name) {
    projectsV2(first: $first) {
      nodes {
        id
        number
        title
        url
        field(name: "Status") {
          ... on ProjectV2SingleSelectField {
            id
            options {
              id
              name
            }
          }
        }
        items(first: 40) {
          nodes {
            id
            fieldValueByName(name: "Status") {
              ... on ProjectV2ItemFieldSingleSelectValue { name }
            }
            content {
              __typename
              ... on Issue {
                number
                title
                url
                repository { nameWithOwner }
                assignees(first: 5) { nodes { login } }
              }
              ... on PullRequest {
                number
                title
                url
                repository { nameWithOwner }
                assignees(first: 5) { nodes { login } }
              }
              ... on DraftIssue {
                title
                assignees(first: 5) { nodes { login } }
              }
            }
          }
        }
      }
    }
  }
}"#;
        let dedup = format!("gh:projects_v2:{}:{cap}", repo.repo_key());
        let args = vec![
            "api".to_string(),
            "graphql".to_string(),
            "--hostname".to_string(),
            repo.host.clone(),
            "-f".to_string(),
            format!("query={query}"),
            "-f".to_string(),
            format!("owner={}", repo.owner),
            "-f".to_string(),
            format!("name={}", repo.name),
            "-F".to_string(),
            format!("first={cap}"),
        ];
        let out = self
            .run_gh(&repo.host, args, None, Some(dedup), ctx, false)
            .await?;
        let root: Value = serde_json::from_str(&out.stdout)
            .map_err(|e| ForgeError::ParseError(format!("invalid projectsV2 JSON: {e}")))?;

        let nodes = root["data"]["repository"]["projectsV2"]["nodes"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let mut boards = Vec::with_capacity(nodes.len());
        for node in nodes {
            if node.is_null() {
                continue;
            }
            let id = node["id"].as_str().unwrap_or_default().to_string();
            let number = node["number"].as_u64().unwrap_or(0);
            let title = node["title"]
                .as_str()
                .unwrap_or("Untitled Project")
                .to_string();
            let html_url = node["url"].as_str().unwrap_or_default().to_string();
            let status_field_id = node["field"]["id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(String::from);

            let mut column_order: Vec<String> = Vec::new();
            let mut column_option_ids: std::collections::HashMap<String, Option<String>> =
                std::collections::HashMap::new();
            let mut column_items: std::collections::HashMap<String, Vec<ForgeProjectItem>> =
                std::collections::HashMap::new();

            // Seed columns from the board's configured Status options so empty columns stay visible.
            if let Some(opts) = node["field"]["options"].as_array() {
                for opt in opts {
                    let Some(name) = opt["name"].as_str().filter(|s| !s.is_empty()) else {
                        continue;
                    };
                    let opt_id = opt["id"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map(String::from);
                    if !column_option_ids.contains_key(name) {
                        column_order.push(name.to_string());
                    }
                    column_option_ids.insert(name.to_string(), opt_id);
                    column_items.entry(name.to_string()).or_default();
                }
            }

            if let Some(item_nodes) = node["items"]["nodes"].as_array() {
                for item in item_nodes {
                    if item.is_null() {
                        continue;
                    }
                    let status = item["fieldValueByName"]["name"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .unwrap_or("No Status")
                        .to_string();
                    let content = &item["content"];
                    let typename = content["__typename"].as_str().unwrap_or("");
                    let entity_kind = match typename {
                        "PullRequest" => Some(ForgeEntityKind::Pr),
                        "Issue" => Some(ForgeEntityKind::Issue),
                        _ => None,
                    };
                    let item_title = content["title"]
                        .as_str()
                        .unwrap_or("Untitled item")
                        .to_string();
                    let assignees = content["assignees"]["nodes"]
                        .as_array()
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|a| a["login"].as_str().map(String::from))
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default();
                    let entry = ForgeProjectItem {
                        id: item["id"].as_str().unwrap_or_default().to_string(),
                        title: item_title,
                        status: status.clone(),
                        entity_kind,
                        entity_number: content["number"].as_u64(),
                        repo_full_name: content["repository"]["nameWithOwner"]
                            .as_str()
                            .map(String::from),
                        html_url: content["url"].as_str().map(String::from),
                        assignees,
                    };
                    if !column_items.contains_key(&status) {
                        column_order.push(status.clone());
                        column_option_ids.entry(status.clone()).or_insert(None);
                    }
                    column_items.entry(status).or_default().push(entry);
                }
            }

            let columns = column_order
                .into_iter()
                .map(|name| ForgeProjectColumn {
                    option_id: column_option_ids.remove(&name).flatten(),
                    items: column_items.remove(&name).unwrap_or_default(),
                    name,
                })
                .collect();

            boards.push(ForgeProjectBoard {
                id,
                number,
                title,
                html_url,
                status_field_id,
                columns,
            });
        }
        Ok(boards)
    }

    async fn update_project_item_status(
        &self,
        input: &UpdateProjectItemStatusInput,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome> {
        let project_id = input.project_id.trim();
        let item_id = input.item_id.trim();
        let field_id = input.field_id.trim();
        if project_id.is_empty() || item_id.is_empty() || field_id.is_empty() {
            return Err(ForgeError::PolicyRejected(
                "project_id, item_id, and field_id are required".to_string(),
            ));
        }

        if let Some(option_id) = input
            .option_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            const MUTATION: &str = r#"
mutation($projectId: ID!, $itemId: ID!, $fieldId: ID!, $optionId: String!) {
  updateProjectV2ItemFieldValue(input: {
    projectId: $projectId,
    itemId: $itemId,
    fieldId: $fieldId,
    value: { singleSelectOptionId: $optionId }
  }) {
    projectV2Item { id }
  }
}
"#;
            let _ = self
                .run_graphql_mutation(
                    &input.repo,
                    MUTATION,
                    serde_json::json!({
                        "projectId": project_id,
                        "itemId": item_id,
                        "fieldId": field_id,
                        "optionId": option_id,
                    }),
                    ctx,
                )
                .await?;
        } else {
            const MUTATION: &str = r#"
mutation($projectId: ID!, $itemId: ID!, $fieldId: ID!) {
  clearProjectV2ItemFieldValue(input: {
    projectId: $projectId,
    itemId: $itemId,
    fieldId: $fieldId
  }) {
    projectV2Item { id }
  }
}
"#;
            let _ = self
                .run_graphql_mutation(
                    &input.repo,
                    MUTATION,
                    serde_json::json!({
                        "projectId": project_id,
                        "itemId": item_id,
                        "fieldId": field_id,
                    }),
                    ctx,
                )
                .await?;
        }

        Ok(RemoteWriteOutcome {
            entity_number: None,
            html_url: None,
            message: Some("Project item status updated".to_string()),
        })
    }

    async fn add_project_draft_issue(
        &self,
        input: &AddProjectDraftIssueInput,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome> {
        let project_id = input.project_id.trim();
        let title = input.title.trim();
        if project_id.is_empty() || title.is_empty() {
            return Err(ForgeError::PolicyRejected(
                "project_id and draft title are required".to_string(),
            ));
        }

        const ADD_MUTATION: &str = r#"
mutation($projectId: ID!, $title: String!, $body: String) {
  addProjectV2DraftIssue(input: {
    projectId: $projectId,
    title: $title,
    body: $body
  }) {
    projectItem { id }
  }
}
"#;
        let parsed = self
            .run_graphql_mutation(
                &input.repo,
                ADD_MUTATION,
                serde_json::json!({
                    "projectId": project_id,
                    "title": title,
                    "body": input.body.as_deref().unwrap_or(""),
                }),
                ctx,
            )
            .await?;

        let new_item_id = parsed["data"]["addProjectV2DraftIssue"]["projectItem"]["id"]
            .as_str()
            .filter(|s| !s.is_empty());

        if let (Some(item_id), Some(field_id), Some(option_id)) = (
            new_item_id,
            input
                .status_field_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty()),
            input
                .status_option_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty()),
        ) {
            let _ = self
                .update_project_item_status(
                    &UpdateProjectItemStatusInput {
                        repo: input.repo.clone(),
                        project_id: project_id.to_string(),
                        item_id: item_id.to_string(),
                        field_id: field_id.to_string(),
                        option_id: Some(option_id.to_string()),
                    },
                    ctx,
                )
                .await?;
        }

        Ok(RemoteWriteOutcome {
            entity_number: None,
            html_url: None,
            message: Some("Draft issue added to project".to_string()),
        })
    }
}

// ---------------------------------------------------------------------------
// Parsing helpers
// ---------------------------------------------------------------------------

fn parse_gh_version(stdout: &str) -> Option<Version> {
    for token in stdout.split_whitespace() {
        let cleaned = token.trim_start_matches('v').trim_end_matches(',');
        if let Ok(ver) = Version::parse(cleaned) {
            return Some(ver);
        }
    }
    None
}

fn parse_active_login(status_output: &str, account_override: Option<&str>) -> Option<String> {
    if let Some(login) = account_override.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(login.to_string());
    }
    for line in status_output.lines() {
        if let Some(idx) = line.find("account ") {
            let rest = &line[idx + "account ".len()..];
            if let Some(login) = rest.split_whitespace().next() {
                let cleaned = login
                    .trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_');
                if !cleaned.is_empty() {
                    return Some(cleaned.to_string());
                }
            }
        }
    }
    None
}

fn detect_missing_scopes(status_output: &str, authenticated: bool) -> Vec<String> {
    if !authenticated {
        return Vec::new();
    }
    // Fine-grained PATs and GitHub App OAuth tokens don't list classic `Token scopes:`.
    let Some(scope_line) = status_output
        .lines()
        .find(|line| line.to_ascii_lowercase().contains("token scopes:"))
    else {
        return Vec::new();
    };
    let lower = scope_line.to_ascii_lowercase();
    let mut missing = Vec::new();
    if !lower.contains("repo") && !lower.contains("public_repo") {
        missing.push("repo".to_string());
    }
    missing
}

fn parse_iso_ms(raw: Option<&str>) -> i64 {
    raw.and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.timestamp_millis())
        .unwrap_or(0)
}

/// Normalizes a GitHub GraphQL `Actor` node into the canonical REST/Webhook
/// login format.
///
/// GitHub GraphQL returns `{"__typename": "Bot", "login": "vibex-ai"}` without
/// the `[bot]` suffix, which would collide with an organization of the same
/// name (`repo.owner = "vibex-ai"`) and fail `[bot]`-based allowlist matching.
/// Normalizing `Bot` actors to `<login>[bot]` keeps GraphQL, REST, and Webhook
/// identities 100% consistent.
fn parse_actor_login(author: &Value) -> String {
    let Some(login) = author["login"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return "ghost".to_string();
    };
    if author["__typename"].as_str() == Some("Bot")
        && !login.to_ascii_lowercase().ends_with("[bot]")
    {
        format!("{login}[bot]")
    } else {
        login.to_string()
    }
}

/// Formats an author login for GitHub Search queries (`author:app/<slug>` for
/// GitHub App `[bot]` accounts, `author:<login>` for user accounts).
fn format_gh_search_author(author: &str) -> String {
    let trimmed = author.trim().trim_start_matches('@');
    if let Some(slug) = trimmed
        .strip_suffix("[bot]")
        .or_else(|| trimmed.strip_suffix("[BOT]"))
        .filter(|s| !s.is_empty())
    {
        format!("author:app/{slug}")
    } else {
        format!("author:{trimmed}")
    }
}

fn parse_pr_summary(repo: &ForgeRepoRef, node: &Value) -> Option<ChangeRequestSummary> {
    let number = node["number"].as_u64()?;
    let title = node["title"].as_str().unwrap_or_default().to_string();
    let is_draft = node["isDraft"].as_bool().unwrap_or(false);
    let state = match node["state"].as_str().unwrap_or("OPEN") {
        "MERGED" => ChangeRequestState::Merged,
        "CLOSED" => ChangeRequestState::Closed,
        _ if is_draft => ChangeRequestState::Draft,
        _ => ChangeRequestState::Open,
    };
    let author_login = parse_actor_login(&node["author"]);
    let unresolved_thread_count = node["reviewThreads"]["nodes"]
        .as_array()
        .map(|threads| {
            threads
                .iter()
                .filter(|t| !t["isResolved"].as_bool().unwrap_or(false))
                .count() as u32
        })
        .unwrap_or(0);
    let rollup = node["commits"]["nodes"]
        .as_array()
        .and_then(|arr| arr.last())
        .map(|n| &n["commit"]["statusCheckRollup"]);
    let rollup_str = rollup.and_then(|r| r["state"].as_str());
    let check_rollup = match rollup_str {
        Some("SUCCESS") => CheckRollupState::Passing,
        Some("FAILURE") | Some("ERROR") => CheckRollupState::Failing,
        Some("PENDING") | Some("EXPECTED") => CheckRollupState::Pending,
        _ => CheckRollupState::None,
    };
    let (checks_passed, checks_total) = rollup
        .map(|r| {
            let ctx = &r["contexts"];
            let nodes = ctx["nodes"].as_array();
            let total = ctx["totalCount"]
                .as_u64()
                .or_else(|| nodes.map(|n| n.len() as u64))
                .unwrap_or(0) as u32;
            let passed = nodes
                .map(|arr| {
                    arr.iter()
                        .filter(|c| {
                            if let Some(conc) = c["conclusion"].as_str() {
                                matches!(conc, "SUCCESS" | "NEUTRAL" | "SKIPPED")
                            } else if let Some(st) = c["state"].as_str() {
                                st == "SUCCESS"
                            } else {
                                false
                            }
                        })
                        .count() as u32
                })
                .unwrap_or(0);
            (passed, total)
        })
        .unwrap_or((0, 0));

    Some(ChangeRequestSummary {
        repo: repo.clone(),
        number,
        title,
        state,
        author_login,
        head_ref: node["headRefName"].as_str().unwrap_or_default().to_string(),
        head_sha: node["headRefOid"].as_str().unwrap_or_default().to_string(),
        base_ref: node["baseRefName"].as_str().unwrap_or_default().to_string(),
        is_cross_repository: node["isCrossRepository"].as_bool().unwrap_or(false),
        review_decision: node["reviewDecision"].as_str().map(String::from),
        check_rollup,
        checks_passed,
        checks_total,
        mergeable: node["mergeable"].as_str().map(String::from),
        comment_count: node["comments"]["totalCount"].as_u64().unwrap_or(0) as u32,
        unresolved_thread_count,
        additions: node["additions"].as_u64().unwrap_or(0) as u32,
        deletions: node["deletions"].as_u64().unwrap_or(0) as u32,
        changed_files: node["changedFiles"].as_u64().unwrap_or(0) as u32,
        html_url: node["url"].as_str().unwrap_or_default().to_string(),
        updated_at_ms: parse_iso_ms(node["updatedAt"].as_str()),
        linked_session_ids: Vec::new(),
        linked_bot_item_ids: Vec::new(),
        linked_issue_numbers: Vec::new(),
    })
}

fn parse_issue_summary(repo: &ForgeRepoRef, node: &Value) -> Option<ForgeIssueSummary> {
    let number = node["number"].as_u64()?;
    Some(ForgeIssueSummary {
        repo: repo.clone(),
        number,
        title: node["title"].as_str().unwrap_or_default().to_string(),
        state: node["state"]
            .as_str()
            .unwrap_or("OPEN")
            .to_ascii_lowercase(),
        author_login: parse_actor_login(&node["author"]),
        labels: extract_string_nodes(&node["labels"]["nodes"], "name"),
        assignees: extract_string_nodes(&node["assignees"]["nodes"], "login"),
        comment_count: node["comments"]["totalCount"].as_u64().unwrap_or(0) as u32,
        html_url: node["url"].as_str().unwrap_or_default().to_string(),
        updated_at_ms: parse_iso_ms(node["updatedAt"].as_str()),
        linked_session_ids: Vec::new(),
        linked_bot_item_ids: Vec::new(),
        linked_pr_numbers: Vec::new(),
    })
}

fn extract_string_nodes(val: &Value, field: &str) -> Vec<String> {
    val.as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|item| item[field].as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

fn parse_ci_run_jobs(val: &Value) -> Vec<ForgeCiJob> {
    val.as_array()
        .map(|arr| {
            arr.iter()
                .enumerate()
                .map(|(idx, job)| {
                    let job_id = job["databaseId"]
                        .as_u64()
                        .unwrap_or_else(|| (idx as u64) + 1);
                    let name = job["name"].as_str().unwrap_or("Job").to_string();
                    let state = map_check_state(job["status"].as_str(), job["conclusion"].as_str());
                    let html_url = job["url"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    let started_at_ms = job["startedAt"]
                        .as_str()
                        .map(|s| parse_iso_ms(Some(s)))
                        .filter(|&ms| ms > 0);
                    let completed_at_ms = job["completedAt"]
                        .as_str()
                        .map(|s| parse_iso_ms(Some(s)))
                        .filter(|&ms| ms > 0);
                    let duration_ms = match (started_at_ms, completed_at_ms) {
                        (Some(s), Some(e)) if e >= s => Some((e - s) as u64),
                        _ => None,
                    };
                    let steps = job["steps"]
                        .as_array()
                        .map(|steps_arr| {
                            steps_arr
                                .iter()
                                .enumerate()
                                .map(|(sidx, step)| {
                                    let number = step["number"]
                                        .as_u64()
                                        .map(|n| n as u32)
                                        .unwrap_or_else(|| (sidx as u32) + 1);
                                    let step_name =
                                        step["name"].as_str().unwrap_or("Step").to_string();
                                    let step_state = map_check_state(
                                        step["status"].as_str(),
                                        step["conclusion"].as_str(),
                                    );
                                    let s_start = step["startedAt"]
                                        .as_str()
                                        .map(|s| parse_iso_ms(Some(s)))
                                        .filter(|&ms| ms > 0);
                                    let s_end = step["completedAt"]
                                        .as_str()
                                        .map(|s| parse_iso_ms(Some(s)))
                                        .filter(|&ms| ms > 0);
                                    let step_duration = match (s_start, s_end) {
                                        (Some(s), Some(e)) if e >= s => Some((e - s) as u64),
                                        _ => None,
                                    };
                                    ForgeCiStep {
                                        number,
                                        name: step_name,
                                        state: step_state,
                                        duration_ms: step_duration,
                                    }
                                })
                                .collect()
                        })
                        .unwrap_or_default();

                    ForgeCiJob {
                        job_id,
                        name,
                        state,
                        html_url,
                        started_at_ms,
                        completed_at_ms,
                        duration_ms,
                        steps,
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_reviews(val: &Value) -> Vec<ForgeReview> {
    val.as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|r| {
                    let state = r["state"].as_str().unwrap_or_default().to_string();
                    if state.is_empty() || state.eq_ignore_ascii_case("PENDING") {
                        return None;
                    }
                    let body = r["body"].as_str().unwrap_or_default().to_string();
                    let is_verdict = matches!(
                        state.as_str(),
                        "APPROVED" | "CHANGES_REQUESTED" | "DISMISSED"
                    );
                    if !is_verdict && body.trim().is_empty() {
                        return None;
                    }
                    Some(ForgeReview {
                        id: r["id"].as_str().unwrap_or_default().to_string(),
                        author_login: parse_actor_login(&r["author"]),
                        state,
                        body,
                        html_url: r["url"].as_str().unwrap_or_default().to_string(),
                        submitted_at_ms: parse_iso_ms(r["submittedAt"].as_str()),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_comments(val: &Value) -> Vec<ForgeComment> {
    val.as_array()
        .map(|arr| {
            arr.iter()
                .map(|c| {
                    let body = c["body"].as_str().unwrap_or_default().to_string();
                    let op_marker = extract_op_marker(&body);
                    ForgeComment {
                        id: c["id"].as_str().unwrap_or_default().to_string(),
                        author_login: parse_actor_login(&c["author"]),
                        body,
                        html_url: c["url"].as_str().unwrap_or_default().to_string(),
                        created_at_ms: parse_iso_ms(c["createdAt"].as_str()),
                        updated_at_ms: parse_iso_ms(c["updatedAt"].as_str()),
                        op_marker,
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_review_threads(val: &Value) -> Vec<ForgeReviewThread> {
    val.as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|t| {
                    Some(ForgeReviewThread {
                        id: t["id"].as_str()?.to_string(),
                        path: t["path"].as_str().unwrap_or_default().to_string(),
                        line: t["line"].as_u64().map(|n| n as u32),
                        side: t["diffSide"].as_str().map(String::from),
                        is_resolved: t["isResolved"].as_bool().unwrap_or(false),
                        is_outdated: t["isOutdated"].as_bool().unwrap_or(false),
                        comments: parse_comments(&t["comments"]["nodes"]),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_check_runs(commit_nodes: &Value) -> Vec<ForgeCheckRun> {
    let Some(contexts) = commit_nodes
        .as_array()
        .and_then(|arr| arr.last())
        .and_then(|n| n["commit"]["statusCheckRollup"]["contexts"]["nodes"].as_array())
    else {
        return Vec::new();
    };
    contexts
        .iter()
        .filter_map(|ctx| {
            if let Some(name) = ctx["name"].as_str() {
                let status = map_check_state(ctx["status"].as_str(), ctx["conclusion"].as_str());
                let run_id = ctx["checkSuite"]["workflowRun"]["databaseId"].as_u64();
                let workflow_name = ctx["checkSuite"]["workflowRun"]["workflow"]["name"]
                    .as_str()
                    .map(String::from);
                Some(ForgeCheckRun {
                    id: ctx["id"].as_str().unwrap_or(name).to_string(),
                    name: name.to_string(),
                    workflow_name,
                    run_id,
                    job_id: None,
                    status,
                    conclusion: ctx["conclusion"].as_str().map(String::from),
                    details_url: ctx["detailsUrl"].as_str().map(String::from),
                    started_at_ms: ctx["startedAt"].as_str().map(|s| parse_iso_ms(Some(s))),
                    completed_at_ms: ctx["completedAt"].as_str().map(|s| parse_iso_ms(Some(s))),
                })
            } else {
                let name = ctx["context"].as_str()?;
                let status = map_check_state(Some("COMPLETED"), ctx["state"].as_str());
                Some(ForgeCheckRun {
                    id: ctx["id"].as_str().unwrap_or(name).to_string(),
                    name: name.to_string(),
                    workflow_name: None,
                    run_id: None,
                    job_id: None,
                    status,
                    conclusion: ctx["state"].as_str().map(String::from),
                    details_url: ctx["targetUrl"].as_str().map(String::from),
                    started_at_ms: ctx["createdAt"].as_str().map(|s| parse_iso_ms(Some(s))),
                    completed_at_ms: None,
                })
            }
        })
        .collect()
}

fn map_check_state(status: Option<&str>, conclusion: Option<&str>) -> CheckRollupState {
    let status_up = status.unwrap_or_default().to_ascii_uppercase();
    if matches!(
        status_up.as_str(),
        "QUEUED" | "IN_PROGRESS" | "PENDING" | "WAITING" | "REQUESTED"
    ) {
        return CheckRollupState::Pending;
    }
    match conclusion.unwrap_or_default().to_ascii_uppercase().as_str() {
        "SUCCESS" | "NEUTRAL" | "SKIPPED" => CheckRollupState::Passing,
        "CANCELLED" => CheckRollupState::Cancelled,
        "FAILURE" | "TIMED_OUT" | "ACTION_REQUIRED" | "STARTUP_FAILURE" | "ERROR" => {
            CheckRollupState::Failing
        }
        "" => CheckRollupState::Pending,
        _ => CheckRollupState::None,
    }
}

fn parse_paginated_json_array(stdout: &str) -> ForgeResult<Vec<Value>> {
    // `gh api --paginate` concatenates multiple JSON arrays like `[...][...]`.
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    if let Ok(single) = serde_json::from_str::<Vec<Value>>(trimmed) {
        return Ok(single);
    }
    let mut out = Vec::new();
    let stream = serde_json::Deserializer::from_str(trimmed).into_iter::<Value>();
    for item in stream {
        let val =
            item.map_err(|e| ForgeError::ParseError(format!("invalid paginated JSON: {e}")))?;
        match val {
            Value::Array(arr) => out.extend(arr),
            other => out.push(other),
        }
    }
    Ok(out)
}

fn extract_first_url(stdout: &str) -> Option<String> {
    stdout
        .split_whitespace()
        .find(|tok| tok.starts_with("http://") || tok.starts_with("https://"))
        .map(String::from)
}

fn extract_trailing_number(url: &str) -> Option<u64> {
    url.trim_end_matches('/')
        .rsplit('/')
        .next()
        .and_then(|seg| seg.parse::<u64>().ok())
}

fn summarize_gh_missing_scope_error(host: &str, raw: &str) -> Option<String> {
    let lower = raw.to_ascii_lowercase();
    if !lower.contains("not been granted the required scopes")
        && !lower.contains("requires one of the following scopes")
    {
        return None;
    }

    let mut required_scopes: Vec<String> = Vec::new();
    let marker = "following scopes: [";
    let mut search_from = 0;
    while let Some(idx) = lower[search_from..].find(marker) {
        let start = search_from + idx + marker.len();
        if let Some(end_rel) = raw[start..].find(']') {
            let list = &raw[start..start + end_rel];
            for item in list.split(',') {
                let scope = item.trim().trim_matches(|c| c == '\'' || c == '"');
                if !scope.is_empty() && !required_scopes.iter().any(|s| s == scope) {
                    required_scopes.push(scope.to_string());
                }
            }
            search_from = start + end_rel + 1;
        } else {
            break;
        }
    }

    let scope_arg = if required_scopes.is_empty() {
        "read:project".to_string()
    } else {
        required_scopes.join(",")
    };
    let refresh_cmd = if host.is_empty() || host.eq_ignore_ascii_case("github.com") {
        format!("gh auth refresh -s {scope_arg}")
    } else {
        format!("gh auth refresh --hostname {host} -s {scope_arg}")
    };

    Some(format!(
        "GitHub token is missing required scope ({scope_arg}). Run `{refresh_cmd}` and retry."
    ))
}

fn parse_release_detail(repo: &ForgeRepoRef, val: &Value) -> ForgeResult<ForgeReleaseDetail> {
    let tag_name = val["tagName"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ForgeError::ParseError("missing tagName in release detail".to_string()))?
        .to_string();
    let name = val["name"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or(&tag_name)
        .to_string();
    let html_url = val["url"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(String::from)
        .unwrap_or_else(|| {
            format!(
                "https://{}/{}/releases/tag/{tag_name}",
                repo.host,
                repo.full_name()
            )
        });
    let published_at_ms = val["publishedAt"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(|s| parse_iso_ms(Some(s)));
    let created_at_ms = val["createdAt"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(|s| parse_iso_ms(Some(s)));
    let author_login = val["author"]["login"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(String::from);
    let target_commitish = val["targetCommitish"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(String::from);
    let tarball_url = val["tarballUrl"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(String::from);
    let zipball_url = val["zipballUrl"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(String::from);

    let assets = val["assets"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|a| {
                    let name = a["name"].as_str()?.to_string();
                    let download_url = a["url"].as_str().filter(|s| !s.is_empty())?.to_string();
                    let id = a["id"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&name)
                        .to_string();
                    Some(ForgeReleaseAsset {
                        id,
                        name,
                        label: a["label"]
                            .as_str()
                            .filter(|s| !s.trim().is_empty())
                            .map(String::from),
                        size_bytes: a["size"].as_u64().unwrap_or(0),
                        download_count: a["downloadCount"].as_u64().unwrap_or(0),
                        content_type: a["contentType"]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .map(String::from),
                        digest: a["digest"]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .map(String::from),
                        download_url,
                        updated_at_ms: a["updatedAt"]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .map(|s| parse_iso_ms(Some(s))),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    Ok(ForgeReleaseDetail {
        summary: ForgeReleaseSummary {
            repo: repo.clone(),
            tag_name,
            name,
            is_draft: val["isDraft"].as_bool().unwrap_or(false),
            is_prerelease: val["isPrerelease"].as_bool().unwrap_or(false),
            is_latest: val["isLatest"].as_bool().unwrap_or(false),
            html_url,
            published_at_ms,
        },
        body: val["body"].as_str().unwrap_or_default().to_string(),
        author_login,
        target_commitish,
        created_at_ms,
        tarball_url,
        zipball_url,
        assets,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli_runner::MockCliRunner;
    use vibex_core::WorkspaceId;

    fn sample_repo() -> ForgeRepoRef {
        ForgeRepoRef {
            kind: ForgeKind::GitHub,
            host: "github.com".to_string(),
            owner: "vibex-ai".to_string(),
            name: "vibex".to_string(),
            remote_name: "origin".to_string(),
        }
    }

    #[tokio::test]
    async fn readiness_probe_parses_version_and_auth() {
        let mock = Arc::new(MockCliRunner::new());
        mock.push_ok_json("--version", "gh version 2.67.0 (2025-02-01)\n");
        mock.push_ok_json(
            "status",
            "github.com\n  ✓ Logged in to github.com account octocat (keyring)\n  - Token scopes: 'gist', 'read:org', 'repo'\n",
        );
        let provider = GhForgeProvider::new(mock, Arc::new(RateLimitBreaker::new()));
        let r = provider.probe_readiness("github.com", None).await.unwrap();
        assert!(r.is_ready());
        assert_eq!(r.cli_version.as_deref(), Some("2.67.0"));
        assert_eq!(r.active_login.as_deref(), Some("octocat"));
    }

    #[tokio::test]
    async fn review_rejects_unconfirmed_approval() {
        let mock = Arc::new(MockCliRunner::new());
        let provider = GhForgeProvider::new(mock, Arc::new(RateLimitBreaker::new()));
        let err = provider
            .submit_review(
                &SubmitReviewInput {
                    repo: sample_repo(),
                    pr_number: 42,
                    event: ReviewEvent::Approve,
                    body: "LGTM".to_string(),
                    human_confirmed: false,
                    include_local_drafts: false,
                },
                &ForgeCallContext::default(),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, ForgeError::PolicyRejected(_)));
        assert!(err.is_definitely_not_executed());
    }

    #[tokio::test]
    async fn merge_requires_head_sha_and_passes_match_head_commit() {
        let mock = Arc::new(MockCliRunner::new());
        mock.push_ok_json("merge", "Merged PR #42\n");
        let provider = GhForgeProvider::new(mock.clone(), Arc::new(RateLimitBreaker::new()));

        let err = provider
            .merge_change_request(
                &MergeChangeRequestInput {
                    repo: sample_repo(),
                    pr_number: 42,
                    expected_head_sha: "".to_string(),
                    method: MergeMethod::Squash,
                    delete_branch: true,
                    commit_title: None,
                    commit_message: None,
                },
                &ForgeCallContext::default(),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, ForgeError::PolicyRejected(_)));

        let ok = provider
            .merge_change_request(
                &MergeChangeRequestInput {
                    repo: sample_repo(),
                    pr_number: 42,
                    expected_head_sha: "abc123def".to_string(),
                    method: MergeMethod::Squash,
                    delete_branch: true,
                    commit_title: None,
                    commit_message: None,
                },
                &ForgeCallContext::default(),
            )
            .await
            .unwrap();
        assert_eq!(ok.entity_number, Some(42));
        let recorded = mock.recorded_requests();
        assert!(
            recorded[0]
                .args
                .contains(&"--match-head-commit".to_string())
        );
        assert!(recorded[0].args.contains(&"abc123def".to_string()));
    }

    #[tokio::test]
    async fn create_pr_injects_closes_issue_and_marker() {
        let mock = Arc::new(MockCliRunner::new());
        mock.push_ok_json("create", "https://github.com/vibex-ai/vibex/pull/418\n");
        let provider = GhForgeProvider::new(mock.clone(), Arc::new(RateLimitBreaker::new()));

        let res = provider
            .create_change_request(
                &CreateChangeRequestInput {
                    workspace_id: WorkspaceId::new(),
                    repo: sample_repo(),
                    title: "Add Repo Hub".to_string(),
                    body: "Implements Forge P0".to_string(),
                    head_ref: "feat/forge".to_string(),
                    base_ref: "main".to_string(),
                    draft: false,
                    reviewers: vec!["@reviewer".to_string()],
                    labels: vec!["forge".to_string()],
                    session_id: None,
                    linked_issue_number: Some(399),
                },
                &ForgeCallContext {
                    account_login: None,
                    ephemeral_token: None,
                    op_marker: Some("<!-- vibex-op:deadbeef -->".to_string()),
                },
            )
            .await
            .unwrap();
        assert_eq!(res.entity_number, Some(418));
        let req = &mock.recorded_requests()[0];
        let stdin = String::from_utf8(req.stdin.clone().unwrap()).unwrap();
        assert!(stdin.contains("Closes #399"));
        assert!(stdin.contains("<!-- vibex-op:deadbeef -->"));
    }

    #[tokio::test]
    async fn failed_log_tail_redacts_secrets_and_classifies() {
        let mock = Arc::new(MockCliRunner::new());
        mock.push_ok_json(
            "--log-failed",
            "Step failed: token=ghp_1234567890abcdefghij123456\ntest result: FAILED. 1 failed\n",
        );
        let provider = GhForgeProvider::new(mock, Arc::new(RateLimitBreaker::new()));
        let tail = provider
            .get_failed_log_tail(&sample_repo(), 9001, 4096, &ForgeCallContext::default())
            .await
            .unwrap();
        assert!(tail.redacted_secrets_count >= 1);
        assert!(!tail.content.contains("ghp_1234567890abcdefghij123456"));
        assert!(
            tail.failure_categories
                .contains(&"test_failure".to_string())
        );
    }

    #[test]
    fn summarize_missing_scope_error_deduplicates_graphql_fields() {
        let stderr = "gh: Your token has not been granted the required scopes to execute this query. The 'projectsV2' field requires one of the following scopes: ['read:project'], but your token has only been granted the: ['gist', 'read:org', 'repo', 'workflow'] scopes.\nYour token has not been granted the required scopes to execute this query. The 'id' field requires one of the following scopes: ['read:project'], but your token has only been granted the: ['gist', 'read:org', 'repo', 'workflow'] scopes.";
        let msg = summarize_gh_missing_scope_error("github.com", stderr).expect("summarized");
        assert!(msg.contains("read:project"));
        assert!(msg.contains("gh auth refresh -s read:project"));
        assert!(!msg.contains('\n'));

        let ghe = summarize_gh_missing_scope_error("git.example.com", stderr).expect("ghe");
        assert!(ghe.contains("--hostname git.example.com -s read:project"));
    }

    #[test]
    fn parse_reviews_filters_pending_and_empty_commented_reviews() {
        let nodes = serde_json::json!([
            {
                "id": "r1",
                "state": "APPROVED",
                "body": "",
                "url": "https://github.com/vibex-ai/vibex/pull/65#pullrequestreview-1",
                "submittedAt": "2026-04-15T10:00:00Z",
                "author": { "login": "alice" }
            },
            {
                "id": "r2",
                "state": "COMMENTED",
                "body": "   ",
                "url": "https://github.com/vibex-ai/vibex/pull/65#pullrequestreview-2",
                "submittedAt": "2026-04-15T10:05:00Z",
                "author": { "login": "bob" }
            },
            {
                "id": "r3",
                "state": "PENDING",
                "body": "draft note",
                "url": "https://github.com/vibex-ai/vibex/pull/65#pullrequestreview-3",
                "submittedAt": "2026-04-15T10:06:00Z",
                "author": { "login": "carol" }
            },
            {
                "id": "r4",
                "state": "CHANGES_REQUESTED",
                "body": "Please add a regression test.",
                "url": "https://github.com/vibex-ai/vibex/pull/65#pullrequestreview-4",
                "submittedAt": "2026-04-15T10:10:00Z",
                "author": { "login": "dave" }
            },
            {
                "id": "r5",
                "state": "COMMENTED",
                "body": "Looks promising overall.",
                "url": "https://github.com/vibex-ai/vibex/pull/65#pullrequestreview-5",
                "submittedAt": "2026-04-15T10:15:00Z",
                "author": { "login": "erin" }
            }
        ]);

        let parsed = parse_reviews(&nodes);
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0].author_login, "alice");
        assert_eq!(parsed[0].state, "APPROVED");
        assert_eq!(parsed[1].author_login, "dave");
        assert_eq!(parsed[1].state, "CHANGES_REQUESTED");
        assert_eq!(parsed[2].author_login, "erin");
        assert_eq!(parsed[2].state, "COMMENTED");
        assert!(parsed[0].submitted_at_ms > 0);
    }

    #[test]
    fn parse_pr_summary_computes_checks_passed_and_total() {
        let node = serde_json::json!({
            "number": 65,
            "title": "fix(runtime): cleanup reserved switch",
            "state": "OPEN",
            "isDraft": false,
            "url": "https://github.com/vibex-ai/vibex/pull/65",
            "updatedAt": "2026-04-15T10:00:00Z",
            "headRefName": "fix/switch",
            "headRefOid": "abcdef1234567",
            "baseRefName": "main",
            "isCrossRepository": false,
            "additions": 42,
            "deletions": 8,
            "changedFiles": 3,
            "author": { "login": "stillmoon" },
            "comments": { "totalCount": 2 },
            "commits": {
                "nodes": [{
                    "commit": {
                        "statusCheckRollup": {
                            "state": "FAILURE",
                            "contexts": {
                                "totalCount": 5,
                                "nodes": [
                                    { "conclusion": "SUCCESS" },
                                    { "conclusion": "NEUTRAL" },
                                    { "conclusion": "SKIPPED" },
                                    { "conclusion": "FAILURE" },
                                    { "state": "SUCCESS" }
                                ]
                            }
                        }
                    }
                }]
            }
        });

        let summary = parse_pr_summary(&sample_repo(), &node).expect("pr summary");
        assert_eq!(summary.check_rollup, CheckRollupState::Failing);
        assert_eq!(summary.checks_passed, 4);
        assert_eq!(summary.checks_total, 5);
    }

    #[test]
    fn parse_ci_run_jobs_extracts_jobs_steps_and_durations() {
        let jobs_json = serde_json::json!([
            {
                "databaseId": 9001,
                "name": "Rust check",
                "status": "completed",
                "conclusion": "failure",
                "url": "https://github.com/vibex-ai/vibex/actions/runs/42/job/9001",
                "startedAt": "2026-04-15T10:00:00Z",
                "completedAt": "2026-04-15T10:02:15Z",
                "steps": [
                    {
                        "number": 1,
                        "name": "Checkout",
                        "status": "completed",
                        "conclusion": "success",
                        "startedAt": "2026-04-15T10:00:00Z",
                        "completedAt": "2026-04-15T10:00:05Z"
                    },
                    {
                        "number": 2,
                        "name": "cargo clippy",
                        "status": "completed",
                        "conclusion": "failure",
                        "startedAt": "2026-04-15T10:00:05Z",
                        "completedAt": "2026-04-15T10:02:15Z"
                    }
                ]
            },
            {
                "databaseId": 9002,
                "name": "License audit",
                "status": "in_progress",
                "conclusion": null,
                "url": "https://github.com/vibex-ai/vibex/actions/runs/42/job/9002",
                "startedAt": "2026-04-15T10:00:00Z",
                "completedAt": null,
                "steps": []
            }
        ]);

        let parsed = parse_ci_run_jobs(&jobs_json);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].job_id, 9001);
        assert_eq!(parsed[0].name, "Rust check");
        assert_eq!(parsed[0].state, CheckRollupState::Failing);
        assert_eq!(parsed[0].duration_ms, Some(135_000));
        assert_eq!(parsed[0].steps.len(), 2);
        assert_eq!(parsed[0].steps[0].state, CheckRollupState::Passing);
        assert_eq!(parsed[0].steps[0].duration_ms, Some(5_000));
        assert_eq!(parsed[0].steps[1].state, CheckRollupState::Failing);
        assert_eq!(parsed[0].steps[1].duration_ms, Some(130_000));

        assert_eq!(parsed[1].job_id, 9002);
        assert_eq!(parsed[1].state, CheckRollupState::Pending);
        assert_eq!(parsed[1].duration_ms, None);
    }

    #[test]
    fn parse_release_detail_extracts_body_author_and_assets() {
        let json = serde_json::json!({
            "tagName": "v0.1.15",
            "name": "Vibex v0.1.15",
            "body": "## Highlights\n- Improved Repo Hub\n",
            "author": { "login": "stillmoon" },
            "targetCommitish": "main",
            "isDraft": false,
            "isPrerelease": false,
            "createdAt": "2026-12-13T17:00:00Z",
            "publishedAt": "2026-12-13T17:31:31Z",
            "url": "https://github.com/vibex-ai/vibex/releases/tag/v0.1.15",
            "tarballUrl": "https://api.github.com/repos/vibex-ai/vibex/tarball/v0.1.15",
            "zipballUrl": "https://api.github.com/repos/vibex-ai/vibex/zipball/v0.1.15",
            "assets": [
                {
                    "id": "RA_1",
                    "name": "vibex-0.1.15-macos-arm64.dmg",
                    "label": "macOS Apple Silicon",
                    "size": 52_428_800,
                    "downloadCount": 128,
                    "contentType": "application/x-apple-diskimage",
                    "digest": "sha256:abcdef123456",
                    "url": "https://github.com/vibex-ai/vibex/releases/download/v0.1.15/vibex-0.1.15-macos-arm64.dmg",
                    "updatedAt": "2026-12-13T17:31:33Z"
                }
            ]
        });

        let detail = parse_release_detail(&sample_repo(), &json).expect("release detail");
        assert_eq!(detail.summary.tag_name, "v0.1.15");
        assert_eq!(detail.summary.name, "Vibex v0.1.15");
        assert_eq!(detail.author_login.as_deref(), Some("stillmoon"));
        assert_eq!(detail.target_commitish.as_deref(), Some("main"));
        assert!(detail.body.contains("## Highlights"));
        assert_eq!(detail.assets.len(), 1);
        assert_eq!(detail.assets[0].name, "vibex-0.1.15-macos-arm64.dmg");
        assert_eq!(
            detail.assets[0].label.as_deref(),
            Some("macOS Apple Silicon")
        );
        assert_eq!(detail.assets[0].size_bytes, 52_428_800);
        assert_eq!(detail.assets[0].download_count, 128);
        assert_eq!(
            detail.assets[0].digest.as_deref(),
            Some("sha256:abcdef123456")
        );
    }

    #[tokio::test]
    async fn review_thread_reply_and_resolve_mutations_validate_and_dispatch() {
        let mock = Arc::new(MockCliRunner::new());
        mock.push_ok_json(
            "graphql",
            r#"{"data":{"addPullRequestReviewThreadReply":{"comment":{"id":"PRRC_1","url":"https://github.com/vibex-ai/vibex/pull/65#discussion_r1"}}}}"#,
        );
        mock.push_ok_json(
            "graphql",
            r#"{"data":{"resolveReviewThread":{"thread":{"id":"PRRT_1","isResolved":true}}}}"#,
        );
        let provider = GhForgeProvider::new(mock.clone(), Arc::new(RateLimitBreaker::new()));

        let err = provider
            .reply_review_thread(
                &ReplyReviewThreadInput {
                    repo: sample_repo(),
                    pr_number: 65,
                    thread_id: "PRRT_1".to_string(),
                    body: "   ".to_string(),
                },
                &ForgeCallContext::default(),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, ForgeError::PolicyRejected(_)));

        let reply_outcome = provider
            .reply_review_thread(
                &ReplyReviewThreadInput {
                    repo: sample_repo(),
                    pr_number: 65,
                    thread_id: "PRRT_1".to_string(),
                    body: "Fixed in the latest commit.".to_string(),
                },
                &ForgeCallContext::default(),
            )
            .await
            .expect("reply outcome");
        assert_eq!(reply_outcome.entity_number, Some(65));
        assert_eq!(
            reply_outcome.html_url.as_deref(),
            Some("https://github.com/vibex-ai/vibex/pull/65#discussion_r1")
        );

        let resolve_outcome = provider
            .set_review_thread_resolved(
                &SetReviewThreadResolvedInput {
                    repo: sample_repo(),
                    pr_number: 65,
                    thread_id: "PRRT_1".to_string(),
                    resolved: true,
                },
                &ForgeCallContext::default(),
            )
            .await
            .expect("resolve outcome");
        assert_eq!(resolve_outcome.entity_number, Some(65));
        assert_eq!(
            resolve_outcome.message.as_deref(),
            Some("Review thread resolved")
        );
    }

    #[tokio::test]
    async fn edit_entity_and_issue_state_build_expected_cli_args() {
        let mock = Arc::new(MockCliRunner::new());
        mock.push_ok_json("edit", "https://github.com/vibex-ai/vibex/pull/65\n");
        mock.push_ok_json("close", "https://github.com/vibex-ai/vibex/issues/61\n");
        let provider = GhForgeProvider::new(mock.clone(), Arc::new(RateLimitBreaker::new()));

        let err = provider
            .update_change_request(
                &UpdateForgeEntityInput {
                    repo: sample_repo(),
                    entity_kind: ForgeEntityKind::Pr,
                    number: 65,
                    title: None,
                    body: None,
                    add_labels: Vec::new(),
                    remove_labels: Vec::new(),
                    add_assignees: Vec::new(),
                    remove_assignees: Vec::new(),
                },
                &ForgeCallContext::default(),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, ForgeError::PolicyRejected(_)));

        let edited = provider
            .update_change_request(
                &UpdateForgeEntityInput {
                    repo: sample_repo(),
                    entity_kind: ForgeEntityKind::Pr,
                    number: 65,
                    title: Some("Updated PR title".to_string()),
                    body: Some("## Summary\nUpdated body".to_string()),
                    add_labels: vec!["bug".to_string()],
                    remove_labels: vec!["wontfix".to_string()],
                    add_assignees: vec!["@me".to_string(), "@octocat".to_string()],
                    remove_assignees: vec!["olduser".to_string()],
                },
                &ForgeCallContext::default(),
            )
            .await
            .expect("edit pr");
        assert_eq!(edited.entity_number, Some(65));

        let closed = provider
            .set_issue_state(
                &SetIssueStateInput {
                    repo: sample_repo(),
                    number: 61,
                    closed: true,
                },
                &ForgeCallContext::default(),
            )
            .await
            .expect("close issue");
        assert_eq!(closed.entity_number, Some(61));
        assert_eq!(closed.message.as_deref(), Some("Issue closed"));

        let calls = mock.recorded_requests();
        assert_eq!(calls.len(), 2);
        assert!(calls[0].args.contains(&"--title".to_string()));
        assert!(calls[0].args.contains(&"--body-file".to_string()));
        assert!(calls[0].args.contains(&"--add-label".to_string()));
        assert!(calls[0].args.contains(&"--remove-label".to_string()));
        assert!(calls[0].args.contains(&"@me".to_string()));
        assert!(calls[0].args.contains(&"octocat".to_string()));
        assert_eq!(calls[1].args[0], "issue");
        assert_eq!(calls[1].args[1], "close");
    }

    #[tokio::test]
    async fn projects_v2_parses_status_options_and_dispatches_mutations() {
        let mock = Arc::new(MockCliRunner::new());
        mock.push_ok_json(
            "graphql",
            r#"{"data":{"repository":{"projectsV2":{"nodes":[{
                "id":"PVT_1",
                "number":1,
                "title":"Roadmap",
                "url":"https://github.com/orgs/vibex-ai/projects/1",
                "field":{"id":"PVTSSF_status","options":[
                    {"id":"opt_todo","name":"Todo"},
                    {"id":"opt_prog","name":"In Progress"},
                    {"id":"opt_done","name":"Done"}
                ]},
                "items":{"nodes":[{
                    "id":"PVTI_1",
                    "fieldValueByName":{"name":"Todo"},
                    "content":{"__typename":"Issue","number":61,"title":"Fix sync","url":"https://github.com/vibex-ai/vibex/issues/61","repository":{"nameWithOwner":"vibex-ai/vibex"},"assignees":{"nodes":[{"login":"stillmoon"}]}}
                }]}
            }]}}}}"#,
        );
        mock.push_ok_json(
            "graphql",
            r#"{"data":{"updateProjectV2ItemFieldValue":{"projectV2Item":{"id":"PVTI_1"}}}}"#,
        );
        mock.push_ok_json(
            "graphql",
            r#"{"data":{"addProjectV2DraftIssue":{"projectItem":{"id":"PVTI_new"}}}}"#,
        );
        mock.push_ok_json(
            "graphql",
            r#"{"data":{"updateProjectV2ItemFieldValue":{"projectV2Item":{"id":"PVTI_new"}}}}"#,
        );

        let provider = GhForgeProvider::new(mock.clone(), Arc::new(RateLimitBreaker::new()));
        let boards = provider
            .list_project_boards(&sample_repo(), 5, &ForgeCallContext::default())
            .await
            .expect("boards");
        assert_eq!(boards.len(), 1);
        assert_eq!(boards[0].status_field_id.as_deref(), Some("PVTSSF_status"));
        assert_eq!(boards[0].columns.len(), 3);
        assert_eq!(boards[0].columns[0].name, "Todo");
        assert_eq!(boards[0].columns[0].option_id.as_deref(), Some("opt_todo"));
        assert_eq!(boards[0].columns[0].items.len(), 1);
        assert_eq!(boards[0].columns[1].name, "In Progress");
        assert_eq!(boards[0].columns[1].items.len(), 0);

        let moved = provider
            .update_project_item_status(
                &UpdateProjectItemStatusInput {
                    repo: sample_repo(),
                    project_id: "PVT_1".to_string(),
                    item_id: "PVTI_1".to_string(),
                    field_id: "PVTSSF_status".to_string(),
                    option_id: Some("opt_prog".to_string()),
                },
                &ForgeCallContext::default(),
            )
            .await
            .expect("move status");
        assert_eq!(
            moved.message.as_deref(),
            Some("Project item status updated")
        );

        let added = provider
            .add_project_draft_issue(
                &AddProjectDraftIssueInput {
                    repo: sample_repo(),
                    project_id: "PVT_1".to_string(),
                    title: "Draft follow-up".to_string(),
                    body: Some("Notes".to_string()),
                    status_field_id: Some("PVTSSF_status".to_string()),
                    status_option_id: Some("opt_todo".to_string()),
                },
                &ForgeCallContext::default(),
            )
            .await
            .expect("add draft");
        assert_eq!(
            added.message.as_deref(),
            Some("Draft issue added to project")
        );
        assert_eq!(mock.recorded_requests().len(), 4);
    }

    #[tokio::test]
    async fn labels_and_reactions_dispatch_expected_gh_commands() {
        let mock = Arc::new(MockCliRunner::new());
        mock.push_ok_json(
            "label",
            r#"[
                {"name":"bug","color":"d73a4a","description":"Something isn't working"},
                {"name":"bot:implement","color":"0e8a16","description":""}
            ]"#,
        );
        mock.push_ok_json("reactions", r#"{"id":99,"content":"eyes"}"#);
        mock.push_ok_json("reactions", r#"{"id":100,"content":"+1"}"#);

        let provider = GhForgeProvider::new(mock.clone(), Arc::new(RateLimitBreaker::new()));
        let labels = provider
            .list_repo_labels(&sample_repo(), &ForgeCallContext::default())
            .await
            .expect("list labels");
        assert_eq!(labels.len(), 2);
        assert_eq!(labels[0].name, "bug");
        assert_eq!(labels[0].color.as_deref(), Some("d73a4a"));
        assert_eq!(labels[1].name, "bot:implement");
        assert_eq!(labels[1].description, None);

        let r1 = provider
            .add_reaction(
                &AddForgeReactionInput {
                    repo: sample_repo(),
                    target_kind: ForgeReactionTargetKind::Issue,
                    target_id: 42,
                    emoji: vibex_core::ForgeReactionEmoji::Eyes,
                },
                &ForgeCallContext::default(),
            )
            .await
            .expect("issue reaction");
        assert_eq!(r1.entity_number, Some(42));

        let r2 = provider
            .add_reaction(
                &AddForgeReactionInput {
                    repo: sample_repo(),
                    target_kind: ForgeReactionTargetKind::IssueComment,
                    target_id: 7788,
                    emoji: vibex_core::ForgeReactionEmoji::ThumbsUp,
                },
                &ForgeCallContext::default(),
            )
            .await
            .expect("comment reaction");
        assert_eq!(r2.entity_number, Some(7788));

        let calls = mock.recorded_requests();
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[0].args[0], "label");
        assert_eq!(calls[0].args[1], "list");
        assert!(
            calls[1]
                .args
                .contains(&"repos/vibex-ai/vibex/issues/42/reactions".to_string())
        );
        assert!(calls[1].args.contains(&"content=eyes".to_string()));
        assert!(
            calls[2]
                .args
                .contains(&"repos/vibex-ai/vibex/issues/comments/7788/reactions".to_string())
        );
        assert!(calls[2].args.contains(&"content=+1".to_string()));
    }

    #[tokio::test]
    async fn workflows_cancel_annotations_and_release_draft_dispatch_expected_gh_commands() {
        let mock = Arc::new(MockCliRunner::new());
        mock.push_ok_json(
            "workflow",
            r#"[
                {"id":101,"name":"CI","path":".github/workflows/ci.yml","state":"active"},
                {"id":102,"name":"Release","path":".github/workflows/release.yml","state":"active"}
            ]"#,
        );
        mock.push_ok_json("workflow", "");
        mock.push_ok_json("cancel", "");
        mock.push_ok_json(
            "actions/runs/555/jobs",
            r#"{"jobs":[{"id":9001,"name":"cargo test","conclusion":"failure"}]}"#,
        );
        mock.push_ok_json(
            "check-runs/9001/annotations",
            r#"[
                {"path":"crates/forge/src/lib.rs","start_line":12,"end_line":12,"annotation_level":"failure","title":"compile error","message":"error[E0425] token=ghp_1234567890abcdefghij123456"}
            ]"#,
        );
        mock.push_ok_json(
            "release",
            "https://github.com/vibex-ai/vibex/releases/tag/v0.1.19\n",
        );

        let provider = GhForgeProvider::new(mock.clone(), Arc::new(RateLimitBreaker::new()));
        let workflows = provider
            .list_workflows(&sample_repo(), &ForgeCallContext::default())
            .await
            .expect("list workflows");
        assert_eq!(workflows.len(), 2);
        assert_eq!(workflows[0].name, "CI");
        assert!(workflows[0].html_url.ends_with("/actions/workflows/ci.yml"));

        let mut inputs = std::collections::BTreeMap::new();
        inputs.insert("target".to_string(), "linux".to_string());
        let dispatched = provider
            .dispatch_workflow(
                &DispatchWorkflowInput {
                    repo: sample_repo(),
                    workflow_id: "ci.yml".to_string(),
                    git_ref: "main".to_string(),
                    inputs,
                    human_confirmed: true,
                },
                &ForgeCallContext::default(),
            )
            .await
            .expect("dispatch workflow");
        assert!(dispatched.message.unwrap().contains("ci.yml"));

        let canceled = provider
            .cancel_ci_run(
                &CancelCiRunInput {
                    repo: sample_repo(),
                    run_id: 555,
                },
                &ForgeCallContext::default(),
            )
            .await
            .expect("cancel ci run");
        assert_eq!(canceled.entity_number, Some(555));

        let annotations = provider
            .list_check_annotations(&sample_repo(), 555, &ForgeCallContext::default())
            .await
            .expect("list check annotations");
        assert_eq!(annotations.len(), 1);
        assert_eq!(annotations[0].path, "crates/forge/src/lib.rs");
        assert_eq!(annotations[0].job_name.as_deref(), Some("cargo test"));
        assert!(!annotations[0].message.contains("ghp_1234567890"));

        let release = provider
            .create_release_draft(
                &CreateReleaseDraftInput {
                    repo: sample_repo(),
                    tag_name: "v0.1.19".to_string(),
                    target_commitish: Some("main".to_string()),
                    title: "Vibex v0.1.19".to_string(),
                    notes: "## Highlights\n- M6 CI triage".to_string(),
                    prerelease: false,
                    draft: true,
                },
                &ForgeCallContext::default(),
            )
            .await
            .expect("create release draft");
        assert_eq!(
            release.html_url.as_deref(),
            Some("https://github.com/vibex-ai/vibex/releases/tag/v0.1.19")
        );

        let calls = mock.recorded_requests();
        assert_eq!(calls.len(), 6);
        assert_eq!(calls[1].args[0], "workflow");
        assert_eq!(calls[1].args[1], "run");
        assert!(calls[1].args.contains(&"target=linux".to_string()));
        assert_eq!(calls[2].args[0], "run");
        assert_eq!(calls[2].args[1], "cancel");
        assert!(calls[5].args.contains(&"--draft".to_string()));
        assert!(calls[5].args.contains(&"--notes-file".to_string()));
    }

    #[test]
    fn graphql_bot_actor_normalization_disambiguates_org_name_and_matches_trusted_bots() {
        let vibex_bot = serde_json::json!({"__typename": "Bot", "login": "vibex-ai"});
        assert_eq!(parse_actor_login(&vibex_bot), "vibex-ai[bot]");

        let coderabbit = serde_json::json!({"__typename": "Bot", "login": "coderabbitai"});
        let normalized_cr = parse_actor_login(&coderabbit);
        assert_eq!(normalized_cr, "coderabbitai[bot]");
        assert!(vibex_core::is_known_review_bot_login(&normalized_cr, &[]));

        let already_suffixed = serde_json::json!({"__typename": "Bot", "login": "vibex-ai[bot]"});
        assert_eq!(parse_actor_login(&already_suffixed), "vibex-ai[bot]");

        let human = serde_json::json!({"__typename": "User", "login": "PeatBoy"});
        assert_eq!(parse_actor_login(&human), "PeatBoy");

        assert_eq!(
            format_gh_search_author("vibex-ai[bot]"),
            "author:app/vibex-ai"
        );
        assert_eq!(format_gh_search_author("@PeatBoy"), "author:PeatBoy");
    }

    #[tokio::test]
    async fn ephemeral_token_injects_gh_token_without_invoking_gh_auth_token() {
        let mock = Arc::new(MockCliRunner::new());
        mock.push_ok_json(
            "graphql",
            r#"{"data":{"search":{"pageInfo":{"hasNextPage":false,"endCursor":null},"nodes":[{"number":7,"title":"Bot PR","state":"OPEN","isDraft":false,"url":"https://github.com/vibex-ai/vibex/pull/7","updatedAt":"2026-12-25T08:00:00Z","headRefName":"bot/fix","headRefOid":"abc1234","baseRefName":"main","isCrossRepository":false,"reviewDecision":null,"mergeable":"MERGEABLE","additions":3,"deletions":1,"changedFiles":1,"author":{"__typename":"Bot","login":"vibex-ai"},"comments":{"totalCount":0},"reviewThreads":{"nodes":[]},"commits":{"nodes":[]}}]}}}"#,
        );
        let provider = GhForgeProvider::new(mock.clone(), Arc::new(RateLimitBreaker::new()));
        let ctx = ForgeCallContext {
            account_login: Some("vibex-ai[bot]".to_string()),
            ephemeral_token: Some("ghs_ephemeral_app_token_1234567890".to_string()),
            op_marker: None,
        };
        assert!(!format!("{ctx:?}").contains("ghs_ephemeral_app_token"));

        let page = provider
            .list_change_requests(
                &sample_repo(),
                &ChangeRequestListQuery {
                    workspace_id: None,
                    repo: Some(sample_repo()),
                    state: Some("open".to_string()),
                    author: Some("vibex-ai[bot]".to_string()),
                    review_requested: false,
                    search: None,
                    cursor: None,
                    limit: 10,
                },
                &ctx,
            )
            .await
            .unwrap();

        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].author_login, "vibex-ai[bot]");

        let recorded = mock.recorded_requests();
        assert_eq!(
            recorded.len(),
            1,
            "must not call `gh auth token` when ephemeral_token is set"
        );
        assert!(
            recorded[0]
                .args
                .iter()
                .any(|arg| arg.contains("author:app/vibex-ai")),
            "bot author search filter must translate to author:app/<slug>"
        );
        assert!(
            recorded[0]
                .extra_env
                .iter()
                .any(|(k, v)| k == "GH_TOKEN" && v == "ghs_ephemeral_app_token_1234567890")
        );
    }
}
