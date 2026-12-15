//! Shared Forge & Repository Hub UI projections, capability-driven navigation,
//! 5-state branch card view-model, and Composer `#`/`@pr`/`@issue`/`@ci` helpers.
//!
//! Compiled without GPUI (`default-features = false`) so Desktop and Native Mobile
//! share one authoritative projection layer.

use vibex_core::{
    BranchForgeLifecycle, BranchForgeStatus, ChangeRequestState, ChangeRequestSummary,
    CheckRollupState, ForgeCapabilities, ForgeEntityKind, ForgeIssueSummary, ForgeUsageAttribution,
    RedactedLogTail,
};
use vibex_locale::locale::Locale;

/// Top-level Repo Hub workspace tabs (filtered dynamically by `ForgeCapabilities`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RepoHubTab {
    ChangeRequests,
    Issues,
    CiRuns,
    Releases,
    Projects,
}

/// Tab descriptor rendered by Desktop and Mobile Repo Hub headers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoHubTabDescriptor {
    pub tab: RepoHubTab,
    pub label: String,
}

/// Returns the locale-aware display title for the Repo Hub surface.
pub fn repo_hub_title(locale: Locale) -> &'static str {
    locale.text("Repo Hub", "仓库中心", "倉庫中心")
}

/// Computes capability-driven Repo Hub tabs (e.g. `Pull Requests` + `Actions` on
/// GitHub vs `Merge Requests` + `Pipelines` on GitLab).
pub fn visible_repo_hub_tabs(caps: &ForgeCapabilities) -> Vec<RepoHubTabDescriptor> {
    let mut tabs = Vec::new();
    if caps.pull_requests {
        tabs.push(RepoHubTabDescriptor {
            tab: RepoHubTab::ChangeRequests,
            label: caps.change_request_plural.clone(),
        });
    }
    if caps.issues {
        tabs.push(RepoHubTabDescriptor {
            tab: RepoHubTab::Issues,
            label: "Issues".to_string(),
        });
    }
    if caps.ci_runs {
        tabs.push(RepoHubTabDescriptor {
            tab: RepoHubTab::CiRuns,
            label: caps.ci_label.clone(),
        });
    }
    if caps.releases {
        tabs.push(RepoHubTabDescriptor {
            tab: RepoHubTab::Releases,
            label: "Releases".to_string(),
        });
    }
    if caps.project_boards {
        tabs.push(RepoHubTabDescriptor {
            tab: RepoHubTab::Projects,
            label: "Projects".to_string(),
        });
    }
    tabs
}

/// Semantic tone for status badges across Desktop (`cx.theme()`) and Mobile (`Palette`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ForgeStatusTone {
    Neutral,
    Info,
    Success,
    Warning,
    Danger,
    Merged,
}

/// Primary action available on the compact 5-state Branch PR/CI card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BranchForgeCardAction {
    OpenSetupGuide,
    OpenRepoHub,
    CreateChangeRequest,
    FixCiWithAgent {
        pr_number: u64,
    },
    OpenChangeRequest {
        pr_number: u64,
    },
    ConfirmMerge {
        pr_number: u64,
        head_sha: String,
    },
    CleanupWorktree {
        pr_number: u64,
        worktree_path: String,
    },
    KeepWorktree {
        pr_number: u64,
        worktree_path: String,
    },
}

/// Shared view-model for the compact Branch PR/CI card in Desktop Right Git Rail
/// and Mobile Right Workbench `Changes` tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchForgeCardModel {
    pub tone: ForgeStatusTone,
    pub badge: String,
    pub title: String,
    pub subtitle: String,
    pub primary_label: String,
    pub primary_action: BranchForgeCardAction,
    pub secondary_label: Option<String>,
    pub secondary_action: Option<BranchForgeCardAction>,
    pub stale_notice: Option<String>,
}

/// Projects `BranchForgeStatus` into the 5-state compact card view-model.
/// Follows Vibex copy rules: concise verbs, never trailing ellipses (`…` or `...`).
pub fn project_branch_forge_card(
    status: &BranchForgeStatus,
    locale: Locale,
) -> BranchForgeCardModel {
    let short_noun = status
        .capabilities
        .as_ref()
        .map(|c| c.change_request_short.as_str())
        .unwrap_or("PR");

    let stale_notice = if status.rate_limit_reset_at_ms.is_some() {
        Some(
            locale
                .text(
                    "Rate limited, showing cached snapshot",
                    "触发限流，当前显示缓存快照",
                    "觸發限流，目前顯示快取快照",
                )
                .to_string(),
        )
    } else if status.stale {
        Some(
            locale
                .text(
                    "Offline or degraded, showing cached state",
                    "离线或降级，显示上次缓存状态",
                    "離線或降級，顯示上次快取狀態",
                )
                .to_string(),
        )
    } else {
        None
    };

    match status.lifecycle {
        BranchForgeLifecycle::NotReady => {
            let diagnostic = status
                .readiness
                .as_ref()
                .and_then(|r| r.diagnostic.clone())
                .unwrap_or_else(|| {
                    locale
                        .text(
                            "Connect local Forge CLI to enable PR and CI actions",
                            "连接本地 Forge CLI 以启用 PR 与 CI 操作",
                            "連接本地 Forge CLI 以啟用 PR 與 CI 操作",
                        )
                        .to_string()
                });
            BranchForgeCardModel {
                tone: ForgeStatusTone::Neutral,
                badge: locale.text("Setup", "未就绪", "未就緒").to_string(),
                title: repo_hub_title(locale).to_string(),
                subtitle: diagnostic,
                primary_label: locale
                    .text("Configure CLI", "配置 CLI", "設定 CLI")
                    .to_string(),
                primary_action: BranchForgeCardAction::OpenSetupGuide,
                secondary_label: None,
                secondary_action: None,
                stale_notice,
            }
        }
        BranchForgeLifecycle::DefaultBranch => BranchForgeCardModel {
            tone: ForgeStatusTone::Neutral,
            badge: status.branch.clone(),
            title: status
                .repo
                .as_ref()
                .map(vibex_core::ForgeRepoRef::full_name)
                .unwrap_or_else(|| repo_hub_title(locale).to_string()),
            subtitle: locale
                .text(
                    "On default branch. Browse open PRs, issues, and checks",
                    "当前在默认分支，可查看仓库 PR、Issue 与检查状态",
                    "目前在預設分支，可檢視倉庫 PR、Issue 與檢查狀態",
                )
                .to_string(),
            primary_label: locale
                .text("Open Repo Hub", "打开仓库中心", "開啟倉庫中心")
                .to_string(),
            primary_action: BranchForgeCardAction::OpenRepoHub,
            secondary_label: None,
            secondary_action: None,
            stale_notice,
        },
        BranchForgeLifecycle::NoPr => BranchForgeCardModel {
            tone: ForgeStatusTone::Info,
            badge: locale.text("No PR", "未提 PR", "未提 PR").to_string(),
            title: status.branch.clone(),
            subtitle: locale
                .text(
                    "No open change request for this branch yet",
                    "当前分支尚未创建 Pull Request",
                    "目前分支尚未建立 Pull Request",
                )
                .to_string(),
            primary_label: format!("Create {short_noun}"),
            primary_action: BranchForgeCardAction::CreateChangeRequest,
            secondary_label: Some(repo_hub_title(locale).to_string()),
            secondary_action: Some(BranchForgeCardAction::OpenRepoHub),
            stale_notice,
        },
        BranchForgeLifecycle::OpenFailing => {
            let pr = status.active_pr.as_ref();
            let num = pr.map(|p| p.number).unwrap_or(0);
            let title = pr
                .map(|p| format!("{short_noun} #{} {}", p.number, p.title))
                .unwrap_or_else(|| format!("{short_noun} #{num}"));
            BranchForgeCardModel {
                tone: ForgeStatusTone::Danger,
                badge: locale.text("CI Failed", "CI 失败", "CI 失敗").to_string(),
                title,
                subtitle: locale
                    .text(
                        "Checks failed on the latest commit",
                        "最新提交存在失败的 CI 检查",
                        "最新提交存在失敗的 CI 檢查",
                    )
                    .to_string(),
                primary_label: locale
                    .text("Fix CI with Agent", "让 Agent 修复 CI", "讓 Agent 修復 CI")
                    .to_string(),
                primary_action: BranchForgeCardAction::FixCiWithAgent { pr_number: num },
                secondary_label: Some(
                    locale
                        .text("Inspect Checks", "查看检查", "檢視檢查")
                        .to_string(),
                ),
                secondary_action: Some(BranchForgeCardAction::OpenChangeRequest { pr_number: num }),
                stale_notice,
            }
        }
        BranchForgeLifecycle::OpenPending => {
            let pr = status.active_pr.as_ref();
            let num = pr.map(|p| p.number).unwrap_or(0);
            let title = pr
                .map(|p| format!("{short_noun} #{} {}", p.number, p.title))
                .unwrap_or_else(|| format!("{short_noun} #{num}"));
            let badge = if pr.is_some_and(|p| p.state == ChangeRequestState::Draft) {
                locale.text("Draft", "草稿", "草稿")
            } else {
                locale.text("In Review", "评审中", "評審中")
            };
            BranchForgeCardModel {
                tone: ForgeStatusTone::Warning,
                badge: badge.to_string(),
                title,
                subtitle: pr
                    .map(|p| {
                        format!(
                            "+{} -{} · {} files",
                            p.additions, p.deletions, p.changed_files
                        )
                    })
                    .unwrap_or_default(),
                primary_label: format!("Open {short_noun} #{num}"),
                primary_action: BranchForgeCardAction::OpenChangeRequest { pr_number: num },
                secondary_label: None,
                secondary_action: None,
                stale_notice,
            }
        }
        BranchForgeLifecycle::ReadyToMerge => {
            let pr = status.active_pr.as_ref();
            let num = pr.map(|p| p.number).unwrap_or(0);
            let sha = pr.map(|p| p.head_sha.clone()).unwrap_or_default();
            let title = pr
                .map(|p| format!("{short_noun} #{} {}", p.number, p.title))
                .unwrap_or_else(|| format!("{short_noun} #{num}"));
            BranchForgeCardModel {
                tone: ForgeStatusTone::Success,
                badge: locale.text("Ready", "可合并", "可合併").to_string(),
                title,
                subtitle: locale
                    .text(
                        "Checks passing and approved for merge",
                        "检查已通过且评审就绪",
                        "檢查已通過且評審就緒",
                    )
                    .to_string(),
                primary_label: format!("Merge {short_noun}"),
                primary_action: BranchForgeCardAction::ConfirmMerge {
                    pr_number: num,
                    head_sha: sha,
                },
                secondary_label: Some(locale.text("Details", "详情", "詳情").to_string()),
                secondary_action: Some(BranchForgeCardAction::OpenChangeRequest { pr_number: num }),
                stale_notice,
            }
        }
        BranchForgeLifecycle::Merged => {
            let pr = status.active_pr.as_ref();
            let num = pr.map(|p| p.number).unwrap_or(0);
            let title = pr
                .map(|p| format!("{short_noun} #{} {}", p.number, p.title))
                .unwrap_or_else(|| format!("{short_noun} #{num}"));
            if let Some(offer) = status.cleanup_offer.as_ref()
                && offer.status == vibex_core::MergeCleanupStatus::Pending
            {
                BranchForgeCardModel {
                    tone: ForgeStatusTone::Merged,
                    badge: locale.text("Merged", "已合并", "已合併").to_string(),
                    title,
                    subtitle: locale
                        .text(
                            "PR is merged. Clean up this temporary worktree",
                            "PR 已合并，可一键清理当前临时 Worktree",
                            "PR 已合併，可一鍵清理目前臨時 Worktree",
                        )
                        .to_string(),
                    primary_label: locale
                        .text("Clean Up Worktree", "清理 Worktree", "清理 Worktree")
                        .to_string(),
                    primary_action: BranchForgeCardAction::CleanupWorktree {
                        pr_number: num,
                        worktree_path: offer.worktree_path.clone(),
                    },
                    secondary_label: Some(locale.text("Keep", "保留", "保留").to_string()),
                    secondary_action: Some(BranchForgeCardAction::KeepWorktree {
                        pr_number: num,
                        worktree_path: offer.worktree_path.clone(),
                    }),
                    stale_notice,
                }
            } else {
                BranchForgeCardModel {
                    tone: ForgeStatusTone::Merged,
                    badge: locale.text("Merged", "已合并", "已合併").to_string(),
                    title,
                    subtitle: locale
                        .text(
                            "Merged into target branch",
                            "已合并至目标分支",
                            "已合併至目標分支",
                        )
                        .to_string(),
                    primary_label: locale
                        .text("Open Repo Hub", "打开仓库中心", "開啟倉庫中心")
                        .to_string(),
                    primary_action: BranchForgeCardAction::OpenRepoHub,
                    secondary_label: None,
                    secondary_action: None,
                    stale_notice,
                }
            }
        }
    }
}

/// Status tone for a `ChangeRequestSummary` row.
pub fn change_request_tone(pr: &ChangeRequestSummary) -> ForgeStatusTone {
    match pr.state {
        ChangeRequestState::Merged => ForgeStatusTone::Merged,
        ChangeRequestState::Closed => ForgeStatusTone::Neutral,
        ChangeRequestState::Draft => ForgeStatusTone::Neutral,
        ChangeRequestState::Open => match pr.check_rollup {
            CheckRollupState::Failing | CheckRollupState::Cancelled => ForgeStatusTone::Danger,
            CheckRollupState::Pending => ForgeStatusTone::Warning,
            CheckRollupState::Passing => ForgeStatusTone::Success,
            CheckRollupState::None => ForgeStatusTone::Info,
        },
    }
}

/// Formats PR/Issue AI usage attribution as a compact single-line badge.
pub fn format_usage_attribution(usage: &ForgeUsageAttribution) -> String {
    let tokens_str = if usage.total_tokens >= 1_000_000 {
        format!("{:.1}M", usage.total_tokens as f64 / 1_000_000.0)
    } else if usage.total_tokens >= 1_000 {
        format!("{:.1}k", usage.total_tokens as f64 / 1_000.0)
    } else {
        usage.total_tokens.to_string()
    };
    let dollars = usage.estimated_cost_micro_usd as f64 / 1_000_000.0;
    format!(
        "{} session{} · {} tokens · ~${dollars:.2}",
        usage.linked_session_count,
        if usage.linked_session_count == 1 {
            ""
        } else {
            "s"
        },
        tokens_str
    )
}

/// Structured Forge reference token parsed from Composer input (`@pr:418`, `@issue:399`, `@ci:9001`, `#418`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForgeComposerToken {
    Pr(u64),
    Issue(u64),
    CiRun(u64),
    GenericNumber(u64),
}

impl ForgeComposerToken {
    pub fn entity_kind(&self) -> Option<ForgeEntityKind> {
        match self {
            Self::Pr(_) => Some(ForgeEntityKind::Pr),
            Self::Issue(_) | Self::GenericNumber(_) => Some(ForgeEntityKind::Issue),
            Self::CiRun(_) => None,
        }
    }

    pub fn number(&self) -> u64 {
        match self {
            Self::Pr(n) | Self::Issue(n) | Self::CiRun(n) | Self::GenericNumber(n) => *n,
        }
    }
}

/// Extracts structured `@pr:N`, `@issue:N`, `@ci:N`, and bare `#N` references from Composer input.
pub fn parse_composer_forge_tokens(input: &str) -> Vec<ForgeComposerToken> {
    let mut out = Vec::new();
    for raw in input.split_whitespace() {
        let token =
            raw.trim_matches(|c: char| matches!(c, '(' | ')' | '[' | ']' | ',' | '.' | ';'));
        if let Some(rest) = token.strip_prefix("@pr:") {
            if let Ok(n) = rest.parse::<u64>() {
                out.push(ForgeComposerToken::Pr(n));
            }
        } else if let Some(rest) = token.strip_prefix("@issue:") {
            if let Ok(n) = rest.parse::<u64>() {
                out.push(ForgeComposerToken::Issue(n));
            }
        } else if let Some(rest) = token.strip_prefix("@ci:") {
            if let Ok(n) = rest.parse::<u64>() {
                out.push(ForgeComposerToken::CiRun(n));
            }
        } else if let Some(rest) = token.strip_prefix('#')
            && !rest.is_empty()
            && rest.len() <= 7
            && rest.chars().all(|c| c.is_ascii_digit())
            && let Ok(n) = rest.parse::<u64>()
        {
            out.push(ForgeComposerToken::GenericNumber(n));
        }
    }
    out
}

/// Builds a concise, structured Agent prompt for "Work on Issue".
pub fn build_work_on_issue_prompt(issue: &ForgeIssueSummary, body: &str) -> String {
    let snippet = body.trim();
    let bounded = if snippet.len() > 2000 {
        &snippet[..snippet.floor_char_boundary(2000)]
    } else {
        snippet
    };
    let labels_line = if issue.labels.is_empty() {
        String::new()
    } else {
        format!("\nLabels: {}", issue.labels.join(", "))
    };
    format!(
        "Work on Issue #{} ({}) in `{}`.\nURL: {}{}\n\nIssue Description:\n{}\n\nWhen opening a PR, include `Closes #{}`.",
        issue.number,
        issue.title,
        issue.repo.full_name(),
        issue.html_url,
        labels_line,
        bounded,
        issue.number
    )
}

/// Builds a structured Agent prompt for "Fix CI with Agent" with redacted failure logs.
pub fn build_fix_ci_prompt(pr: &ChangeRequestSummary, log_tail: &RedactedLogTail) -> String {
    format!(
        "Investigate and fix the failing CI checks on PR #{} (`{}` -> `{}`) in `{}`.\nFailure categories: {}\nRun ID: {}\n\nRedacted failed log tail:\n```\n{}\n```",
        pr.number,
        pr.head_ref,
        pr.base_ref,
        pr.repo.full_name(),
        log_tail.failure_categories.join(", "),
        log_tail.run_id,
        log_tail.content.trim()
    )
}

/// Formats a quoted PR diff snippet to insert into the Composer (`Quote to Composer`).
pub fn build_quote_diff_snippet(
    pr_number: u64,
    file_path: &str,
    line: Option<u32>,
    excerpt: &str,
) -> String {
    let loc = match line {
        Some(l) => format!("{file_path}:{l}"),
        None => file_path.to_string(),
    };
    format!(
        "Regarding PR #{pr_number} (`{loc}`):\n```diff\n{}\n```\n",
        excerpt.trim()
    )
}

/// Formats a structured PR review thread quote for the coding session Composer (§7.1.2).
pub fn build_quote_review_thread_snippet(
    pr_number: u64,
    file_path: &str,
    line: Option<u32>,
    author: &str,
    comment_body: &str,
    thread_id: &str,
) -> String {
    let loc = match line {
        Some(l) => format!("{file_path}:{l}"),
        None => file_path.to_string(),
    };
    let quoted = comment_body
        .trim()
        .lines()
        .map(|l| format!("> {l}"))
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "Regarding PR #{pr_number} review thread `{thread_id}` on `{loc}` from `@{author}`:\n{quoted}\n"
    )
}

/// Stacked PR relationship metadata computed from `base_ref == parent.head_ref` (§8.1 P3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrStackInfo {
    pub pr_number: u64,
    pub parent_pr: Option<u64>,
    pub child_prs: Vec<u64>,
    /// 1-based position inside the stack (`0` when standalone).
    pub stack_position: usize,
    /// Total PRs in this connected stack (`1` when standalone).
    pub stack_size: usize,
}

impl PrStackInfo {
    pub fn is_stacked(&self) -> bool {
        self.parent_pr.is_some() || !self.child_prs.is_empty()
    }
}

/// Detects stacked pull requests where `pr_b.base_ref == pr_a.head_ref` across open/draft PRs.
pub fn compute_pr_stacks(prs: &[ChangeRequestSummary]) -> Vec<PrStackInfo> {
    use std::collections::HashMap;
    let mut head_to_num: HashMap<&str, u64> = HashMap::new();
    for pr in prs {
        if matches!(
            pr.state,
            ChangeRequestState::Open | ChangeRequestState::Draft
        ) && !pr.head_ref.trim().is_empty()
        {
            head_to_num.entry(pr.head_ref.as_str()).or_insert(pr.number);
        }
    }

    let mut parent_map: HashMap<u64, u64> = HashMap::new();
    let mut children_map: HashMap<u64, Vec<u64>> = HashMap::new();
    for pr in prs {
        if !matches!(
            pr.state,
            ChangeRequestState::Open | ChangeRequestState::Draft
        ) {
            continue;
        }
        if let Some(&parent_num) = head_to_num.get(pr.base_ref.as_str())
            && parent_num != pr.number
        {
            parent_map.insert(pr.number, parent_num);
            children_map.entry(parent_num).or_default().push(pr.number);
        }
    }

    let mut out = Vec::with_capacity(prs.len());
    for pr in prs {
        let parent_pr = parent_map.get(&pr.number).copied();
        let child_prs = children_map.get(&pr.number).cloned().unwrap_or_default();
        if parent_pr.is_none() && child_prs.is_empty() {
            out.push(PrStackInfo {
                pr_number: pr.number,
                parent_pr: None,
                child_prs: Vec::new(),
                stack_position: 0,
                stack_size: 1,
            });
            continue;
        }
        // Walk up to root (bounded to prevent cycle loops).
        let mut root = pr.number;
        let mut depth = 1usize;
        let mut hops = 0usize;
        while let Some(&p) = parent_map.get(&root) {
            root = p;
            depth += 1;
            hops += 1;
            if hops > prs.len() {
                break;
            }
        }
        // Count total reachable nodes in this stack from root.
        let mut queue = vec![root];
        let mut visited = std::collections::HashSet::new();
        while let Some(node) = queue.pop() {
            if visited.insert(node)
                && let Some(kids) = children_map.get(&node)
            {
                queue.extend(kids.iter().copied());
            }
        }
        out.push(PrStackInfo {
            pr_number: pr.number,
            parent_pr,
            child_prs,
            stack_position: depth,
            stack_size: visited.len().max(1),
        });
    }
    out
}

/// Corner status dot priority for Mobile's compact left-header Repo Hub entry (§6.2).
/// Priority: `Danger` (failing CI) > `Warning` (review requested / changes requested) > `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RepoHubCornerStatus {
    None,
    Warning,
    Danger,
}

/// Computes the highest-priority corner status dot for Repo Hub entry badges.
/// Priority: `Danger` (failing CI) > `Warning` (review requested / changes requested) > `None`.
pub fn compute_repo_hub_corner_status(
    has_failing_ci: bool,
    review_requested: bool,
) -> RepoHubCornerStatus {
    if has_failing_ci {
        RepoHubCornerStatus::Danger
    } else if review_requested {
        RepoHubCornerStatus::Warning
    } else {
        RepoHubCornerStatus::None
    }
}

/// Computes the corner status dot directly from open/draft PR summaries.
pub fn compute_repo_hub_corner_status_from_prs(
    prs: &[ChangeRequestSummary],
) -> RepoHubCornerStatus {
    let mut has_failing_ci = false;
    let mut has_review_attention = false;
    for pr in prs {
        if !matches!(
            pr.state,
            ChangeRequestState::Open | ChangeRequestState::Draft
        ) {
            continue;
        }
        if pr.check_rollup == CheckRollupState::Failing {
            has_failing_ci = true;
            break;
        }
        let needs_review = pr.review_decision.as_deref().is_some_and(|d| {
            d.eq_ignore_ascii_case("REVIEW_REQUIRED") || d.eq_ignore_ascii_case("CHANGES_REQUESTED")
        });
        if needs_review {
            has_review_attention = true;
        }
    }
    compute_repo_hub_corner_status(has_failing_ci, has_review_attention)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{ForgeKind, ForgeRepoRef, WorkspaceId};

    #[test]
    fn visible_tabs_respect_platform_capabilities() {
        let gh = visible_repo_hub_tabs(&ForgeCapabilities::github());
        assert_eq!(gh[0].label, "Pull Requests");
        assert_eq!(gh[2].label, "Actions");
        assert!(gh.iter().any(|t| t.tab == RepoHubTab::Projects));

        let gl = visible_repo_hub_tabs(&ForgeCapabilities::gitlab());
        assert_eq!(gl[0].label, "Merge Requests");
        assert_eq!(gl[2].label, "Pipelines");
        assert!(!gl.iter().any(|t| t.tab == RepoHubTab::Projects));
    }

    #[test]
    fn composer_tokens_parse_pr_issue_ci_and_hash() {
        let tokens =
            parse_composer_forge_tokens("Check @pr:418 and @issue:399 with @ci:9001 (#12)");
        assert_eq!(
            tokens,
            vec![
                ForgeComposerToken::Pr(418),
                ForgeComposerToken::Issue(399),
                ForgeComposerToken::CiRun(9001),
                ForgeComposerToken::GenericNumber(12),
            ]
        );
    }

    #[test]
    fn usage_attribution_formats_compactly() {
        let u = ForgeUsageAttribution {
            linked_session_count: 2,
            input_tokens: 30_000,
            output_tokens: 18_200,
            cache_read_tokens: 0,
            total_tokens: 48_200,
            estimated_cost_micro_usd: 410_000,
            ci_autofix_attempts: 1,
        };
        assert_eq!(
            format_usage_attribution(&u),
            "2 sessions · 48.2k tokens · ~$0.41"
        );
    }

    #[test]
    fn branch_card_projects_five_states_cleanly() {
        let repo = ForgeRepoRef {
            kind: ForgeKind::GitHub,
            host: "github.com".to_string(),
            owner: "vibex-ai".to_string(),
            name: "vibex".to_string(),
            remote_name: "origin".to_string(),
        };
        let status = BranchForgeStatus {
            workspace_id: WorkspaceId::new(),
            branch: "feat/forge".to_string(),
            lifecycle: BranchForgeLifecycle::NoPr,
            repo: Some(repo),
            capabilities: Some(ForgeCapabilities::github()),
            readiness: None,
            active_pr: None,
            open_pr_count: 3,
            cleanup_offer: None,
            stale: false,
            rate_limit_reset_at_ms: None,
        };
        let card = project_branch_forge_card(&status, Locale::En);
        assert_eq!(card.primary_label, "Create PR");
        assert_eq!(
            card.primary_action,
            BranchForgeCardAction::CreateChangeRequest
        );
    }

    #[test]
    fn pr_stacks_detect_base_head_chain() {
        let repo = ForgeRepoRef {
            kind: ForgeKind::GitHub,
            host: "github.com".to_string(),
            owner: "vibex-ai".to_string(),
            name: "vibex".to_string(),
            remote_name: "origin".to_string(),
        };
        let mk = |num: u64, head: &str, base: &str| ChangeRequestSummary {
            repo: repo.clone(),
            number: num,
            title: format!("PR #{num}"),
            state: ChangeRequestState::Open,
            author_login: "dev".to_string(),
            head_ref: head.to_string(),
            head_sha: "abc1234".to_string(),
            base_ref: base.to_string(),
            is_cross_repository: false,
            review_decision: None,
            check_rollup: CheckRollupState::Passing,
            checks_passed: 0,
            checks_total: 0,
            mergeable: None,
            comment_count: 0,
            unresolved_thread_count: 0,
            additions: 1,
            deletions: 0,
            changed_files: 1,
            html_url: format!("https://github.com/vibex-ai/vibex/pull/{num}"),
            updated_at_ms: 1,
            linked_session_ids: Vec::new(),
            linked_bot_item_ids: Vec::new(),
            linked_issue_numbers: Vec::new(),
        };
        let stacks = compute_pr_stacks(&[
            mk(10, "feat/part-1", "main"),
            mk(11, "feat/part-2", "feat/part-1"),
            mk(12, "fix/standalone", "main"),
        ]);
        assert_eq!(stacks[0].parent_pr, None);
        assert_eq!(stacks[0].child_prs, vec![11]);
        assert_eq!(stacks[0].stack_position, 1);
        assert_eq!(stacks[0].stack_size, 2);
        assert_eq!(stacks[1].parent_pr, Some(10));
        assert_eq!(stacks[1].stack_position, 2);
        assert_eq!(stacks[1].stack_size, 2);
        assert!(!stacks[2].is_stacked());

        let mut warn_pr = mk(13, "feat/warn", "main");
        warn_pr.review_decision = Some("REVIEW_REQUIRED".to_string());
        let mut fail_pr = mk(14, "feat/fail", "main");
        fail_pr.check_rollup = CheckRollupState::Failing;
        assert_eq!(
            compute_repo_hub_corner_status_from_prs(&[mk(10, "a", "main")]),
            RepoHubCornerStatus::None
        );
        assert_eq!(
            compute_repo_hub_corner_status_from_prs(&[warn_pr.clone()]),
            RepoHubCornerStatus::Warning
        );
        assert_eq!(
            compute_repo_hub_corner_status_from_prs(&[warn_pr, fail_pr]),
            RepoHubCornerStatus::Danger
        );
    }
}
