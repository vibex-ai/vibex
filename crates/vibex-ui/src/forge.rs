//! Shared Forge & Repository Hub UI projections, capability-driven navigation,
//! 5-state branch card view-model, and Composer `#`/`@pr`/`@issue`/`@ci` helpers.
//!
//! Compiled without GPUI (`default-features = false`) so Desktop and Native Mobile
//! share one authoritative projection layer.

use std::cmp::Ordering;
use std::collections::HashMap;

use vibex_backend::WorkspaceSummary;
use vibex_core::{
    AutomationRuleMode, BotId, BotOfferCard, BranchForgeLifecycle, BranchForgeStatus,
    ChangeRequestState, ChangeRequestSummary, CheckRollupState, ForgeAutomationPolicyDecision,
    ForgeAutomationRun, ForgeAutomationRunStatus, ForgeCapabilities, ForgeEntityKind,
    ForgeIssueSummary, ForgeRepoRef, ForgeReviewThread, ForgeStewardWorkflow,
    ForgeUsageAttribution, GitRefDecoration, GitRefKind, ProjectId, RedactedLogTail,
    RepoAutomationPolicy, RepoStewardBinding, ReviewStrictness, StewardWatchScope,
    StewardWorkflowStage, WorkspaceId, WorkspaceMode,
};
use vibex_locale::locale::Locale;

/// Canonical per-project workspace projection for Repo Hub dropdowns, pickers,
/// and all-projects aggregation.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CanonicalProjectWorkspaces {
    /// One canonical workspace per eligible project, sorted deterministically
    /// by project name (case-insensitive), primary checkout preference, root
    /// path, and workspace id.
    pub workspaces: Vec<WorkspaceSummary>,
    /// Maps every eligible workspace id (including non-canonical worktrees of a
    /// project) to its project's canonical workspace id.
    pub canonical_by_workspace_id: HashMap<WorkspaceId, WorkspaceId>,
}

impl CanonicalProjectWorkspaces {
    /// Resolves any eligible workspace id (including a worktree session's
    /// workspace id) to its project's canonical workspace id.
    pub fn resolve_canonical_id(&self, workspace_id: &WorkspaceId) -> Option<&WorkspaceId> {
        self.canonical_by_workspace_id.get(workspace_id)
    }

    /// Returns `true` when `workspace_id` belongs to one of the eligible
    /// projects represented in [`Self::workspaces`].
    pub fn contains_workspace(&self, workspace_id: &WorkspaceId) -> bool {
        self.canonical_by_workspace_id.contains_key(workspace_id)
    }
}

fn is_windows_drive_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes.len() == 2 || matches!(bytes[2], b'/' | b'\\'))
}

fn is_temporary_session_root_path(raw_path: &str) -> bool {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return false;
    }
    let segments: Vec<&str> = trimmed
        .split(['/', '\\'])
        .filter(|segment| !segment.is_empty() && *segment != ".")
        .collect();
    let len = segments.len();
    if len < 2 {
        return false;
    }
    let is_windows_style =
        is_windows_drive_path(trimmed) || trimmed.starts_with(r"\\") || trimmed.contains('\\');
    if is_windows_style {
        segments[len - 1].eq_ignore_ascii_case("sessions")
            && segments[len - 2].eq_ignore_ascii_case("vibex")
    } else {
        segments[len - 1] == "sessions" && segments[len - 2] == "vibex"
    }
}

/// Returns whether a workspace summary is eligible to appear in Repo Hub
/// project lists and all-projects probes (excluding temporary session roots
/// and internal Bot home directories).
pub fn is_eligible_repo_hub_workspace(summary: &WorkspaceSummary) -> bool {
    !summary.project.is_temporary()
        && !is_temporary_session_root_path(&summary.project.root_path)
        && !is_temporary_session_root_path(&summary.workspace.root_path)
        && !vibex_core::is_bot_home_root_path(&summary.workspace.root_path, None)
        && !vibex_core::is_bot_home_root_path(&summary.project.root_path, None)
}

fn normalize_path_for_comparison(raw: &str) -> String {
    let trimmed = raw.trim().replace('\\', "/");
    if trimmed.is_empty() {
        return trimmed;
    }
    if trimmed == "/" {
        return trimmed;
    }
    let without_trailing = trimmed.trim_end_matches('/');
    let mut normalized = if without_trailing.is_empty() {
        "/".to_string()
    } else if without_trailing.len() == 2
        && without_trailing.as_bytes()[0].is_ascii_alphabetic()
        && without_trailing.as_bytes()[1] == b':'
    {
        format!("{without_trailing}/")
    } else {
        without_trailing.to_string()
    };
    if is_windows_drive_path(&normalized) {
        normalized.replace_range(0..1, &normalized[0..1].to_ascii_uppercase());
    }
    normalized
}

fn paths_match_normalized(a: &str, b: &str) -> bool {
    let norm_a = normalize_path_for_comparison(a);
    let norm_b = normalize_path_for_comparison(b);
    if norm_a.is_empty() || norm_b.is_empty() {
        return false;
    }
    if is_windows_drive_path(&norm_a) && is_windows_drive_path(&norm_b) {
        norm_a.eq_ignore_ascii_case(&norm_b)
    } else {
        norm_a == norm_b
    }
}

fn has_non_empty_git_branch(summary: &WorkspaceSummary) -> bool {
    summary
        .git_branch
        .as_deref()
        .is_some_and(|branch| !branch.trim().is_empty())
}

fn compare_canonical_preference(a: &WorkspaceSummary, b: &WorkspaceSummary) -> Ordering {
    let a_primary = a.workspace.mode == WorkspaceMode::CurrentCheckout;
    let b_primary = b.workspace.mode == WorkspaceMode::CurrentCheckout;
    a_primary
        .cmp(&b_primary)
        .then_with(|| {
            let a_matches_root =
                paths_match_normalized(&a.workspace.root_path, &a.project.root_path);
            let b_matches_root =
                paths_match_normalized(&b.workspace.root_path, &b.project.root_path);
            a_matches_root.cmp(&b_matches_root)
        })
        .then_with(|| has_non_empty_git_branch(a).cmp(&has_non_empty_git_branch(b)))
        .then_with(|| a.workspace.updated_at_ms.cmp(&b.workspace.updated_at_ms))
        .then_with(|| b.workspace.id.as_str().cmp(a.workspace.id.as_str()))
        .then_with(|| b.workspace.root_path.cmp(&a.workspace.root_path))
}

/// Deduplicates workspace summaries by `project.id`, picking one canonical
/// workspace per eligible project (strongly preferring
/// [`WorkspaceMode::CurrentCheckout`] over worktrees) and building a reverse
/// mapping from every eligible workspace id to its project's canonical id.
pub fn select_canonical_project_workspaces(
    summaries: &[WorkspaceSummary],
) -> CanonicalProjectWorkspaces {
    let mut best_by_project: HashMap<ProjectId, &WorkspaceSummary> = HashMap::new();
    let mut eligible: Vec<&WorkspaceSummary> = Vec::new();

    for summary in summaries {
        if !is_eligible_repo_hub_workspace(summary) {
            continue;
        }
        eligible.push(summary);
        best_by_project
            .entry(summary.project.id.clone())
            .and_modify(|current| {
                if compare_canonical_preference(summary, current) == Ordering::Greater {
                    *current = summary;
                }
            })
            .or_insert(summary);
    }

    let mut canonical_by_workspace_id = HashMap::with_capacity(eligible.len());
    for summary in eligible {
        if let Some(best) = best_by_project.get(&summary.project.id) {
            canonical_by_workspace_id
                .insert(summary.workspace.id.clone(), best.workspace.id.clone());
        }
    }

    let mut workspaces: Vec<WorkspaceSummary> = best_by_project.into_values().cloned().collect();
    workspaces.sort_by(|a, b| {
        a.project
            .name
            .to_ascii_lowercase()
            .cmp(&b.project.name.to_ascii_lowercase())
            .then_with(|| a.project.name.cmp(&b.project.name))
            .then_with(|| {
                let a_is_worktree = a.workspace.mode != WorkspaceMode::CurrentCheckout;
                let b_is_worktree = b.workspace.mode != WorkspaceMode::CurrentCheckout;
                a_is_worktree.cmp(&b_is_worktree)
            })
            .then_with(|| a.workspace.root_path.cmp(&b.workspace.root_path))
            .then_with(|| a.workspace.id.as_str().cmp(b.workspace.id.as_str()))
    });

    CanonicalProjectWorkspaces {
        workspaces,
        canonical_by_workspace_id,
    }
}

/// Top-level Repo Hub workspace tabs (filtered dynamically by `ForgeCapabilities`
/// and local Git repository availability).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RepoHubTab {
    ChangeRequests,
    Issues,
    CiRuns,
    Releases,
    Projects,
    Branches,
    Automation,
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
    if caps.issues {
        tabs.push(RepoHubTabDescriptor {
            tab: RepoHubTab::Issues,
            label: "Issues".to_string(),
        });
    }
    if caps.pull_requests {
        tabs.push(RepoHubTabDescriptor {
            tab: RepoHubTab::ChangeRequests,
            label: caps.change_request_plural.clone(),
        });
    }
    if caps.ci_runs {
        tabs.push(RepoHubTabDescriptor {
            tab: RepoHubTab::CiRuns,
            label: caps.ci_label.clone(),
        });
    }
    if caps.project_boards {
        tabs.push(RepoHubTabDescriptor {
            tab: RepoHubTab::Projects,
            label: "Projects".to_string(),
        });
    }
    if caps.releases {
        tabs.push(RepoHubTabDescriptor {
            tab: RepoHubTab::Releases,
            label: "Releases".to_string(),
        });
    }
    if caps.pull_requests || caps.issues {
        tabs.push(RepoHubTabDescriptor {
            tab: RepoHubTab::Automation,
            label: "Automation".to_string(),
        });
    }
    tabs
}

/// Computes visible Repo Hub tabs taking local Git availability and remote
/// forge presence into account.
///
/// - Local-only Git repositories (`!has_remote_forge && is_git_repo`) expose a
///   dedicated `Branches` tab without gating behind remote CLI setup.
/// - Remote repositories with local Git include `Branches` alongside remote
///   forge tabs (omitted in `All Projects` cross-repo scope).
pub fn visible_repo_hub_tabs_for_workspace(
    caps: &ForgeCapabilities,
    has_remote_forge: bool,
    is_git_repo: bool,
    all_projects_scope: bool,
) -> Vec<RepoHubTabDescriptor> {
    if !all_projects_scope && !has_remote_forge && is_git_repo {
        return vec![RepoHubTabDescriptor {
            tab: RepoHubTab::Branches,
            label: "Branches".to_string(),
        }];
    }
    let mut tabs = visible_repo_hub_tabs(caps);
    if is_git_repo && !all_projects_scope {
        let insert_pos = tabs
            .iter()
            .position(|d| d.tab == RepoHubTab::Releases || d.tab == RepoHubTab::Automation)
            .unwrap_or(tabs.len());
        tabs.insert(
            insert_pos,
            RepoHubTabDescriptor {
                tab: RepoHubTab::Branches,
                label: "Branches".to_string(),
            },
        );
    }
    tabs
}

/// Visual classification of a rendered commit ref badge (IDEA-style Git Log).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CommitRefBadgeKind {
    Head,
    LocalBranch,
    RemoteBranch,
    Tag,
}

/// Projected commit ref badge shared by Desktop Git History and Repo Hub Branches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitRefBadge {
    pub label: String,
    pub kind: CommitRefBadgeKind,
    pub is_head: bool,
    /// When a local branch and one or more remote tracking branches point to the
    /// exact same commit, the matching remote names (e.g. `"origin"`) are folded
    /// onto the local badge to save horizontal space.
    pub folded_remotes: Vec<String>,
}

/// Orders, deduplicates, and folds commit ref decorations into concise badges
/// (`HEAD` / current branch -> local branches -> remote branches -> tags) and
/// returns `(visible_badges, overflow_count)`.
pub fn project_commit_ref_badges(
    decorations: &[GitRefDecoration],
    fallback_refs: &[String],
    max_visible: usize,
) -> (Vec<CommitRefBadge>, usize) {
    let parsed_fallback: Vec<GitRefDecoration>;
    let source: &[GitRefDecoration] = if !decorations.is_empty() {
        decorations
    } else {
        parsed_fallback = fallback_refs
            .iter()
            .filter_map(|raw| parse_fallback_short_ref(raw))
            .collect();
        &parsed_fallback
    };

    let mut head_detached: Option<CommitRefBadge> = None;
    let mut locals: Vec<CommitRefBadge> = Vec::new();
    let mut remotes: Vec<GitRefDecoration> = Vec::new();
    let mut tags: Vec<CommitRefBadge> = Vec::new();

    for dec in source {
        match dec.kind {
            GitRefKind::Head => {
                head_detached = Some(CommitRefBadge {
                    label: dec.name.clone(),
                    kind: CommitRefBadgeKind::Head,
                    is_head: true,
                    folded_remotes: Vec::new(),
                });
            }
            GitRefKind::LocalBranch => {
                if !locals.iter().any(|b| b.label == dec.name) {
                    locals.push(CommitRefBadge {
                        label: dec.name.clone(),
                        kind: if dec.is_head {
                            CommitRefBadgeKind::Head
                        } else {
                            CommitRefBadgeKind::LocalBranch
                        },
                        is_head: dec.is_head,
                        folded_remotes: Vec::new(),
                    });
                }
            }
            GitRefKind::RemoteBranch => {
                remotes.push(dec.clone());
            }
            GitRefKind::Tag => {
                if !tags.iter().any(|b| b.label == dec.name) {
                    tags.push(CommitRefBadge {
                        label: dec.name.clone(),
                        kind: CommitRefBadgeKind::Tag,
                        is_head: false,
                        folded_remotes: Vec::new(),
                    });
                }
            }
        }
    }

    // Fold matching remote branches (e.g. `origin/main`) onto the local branch
    // (`main`) when both point to this commit.
    let mut remaining_remotes: Vec<CommitRefBadge> = Vec::new();
    for rem in remotes {
        let mut folded = false;
        if let Some(remote_name) = rem.remote.as_deref()
            && let Some(branch_tail) = rem.name.strip_prefix(&format!("{remote_name}/"))
            && let Some(local) = locals.iter_mut().find(|l| l.label == branch_tail)
        {
            if !local.folded_remotes.iter().any(|r| r == remote_name) {
                local.folded_remotes.push(remote_name.to_string());
            }
            folded = true;
        }
        if !folded && !remaining_remotes.iter().any(|b| b.label == rem.name) {
            remaining_remotes.push(CommitRefBadge {
                label: rem.name,
                kind: CommitRefBadgeKind::RemoteBranch,
                is_head: false,
                folded_remotes: Vec::new(),
            });
        }
    }

    locals.sort_by(|a, b| {
        b.is_head.cmp(&a.is_head).then_with(|| {
            a.label
                .to_ascii_lowercase()
                .cmp(&b.label.to_ascii_lowercase())
        })
    });
    remaining_remotes.sort_by(|a, b| {
        a.label
            .to_ascii_lowercase()
            .cmp(&b.label.to_ascii_lowercase())
    });
    tags.sort_by(|a, b| {
        a.label
            .to_ascii_lowercase()
            .cmp(&b.label.to_ascii_lowercase())
    });

    let mut all = Vec::with_capacity(
        usize::from(head_detached.is_some()) + locals.len() + remaining_remotes.len() + tags.len(),
    );
    if let Some(head) = head_detached {
        all.push(head);
    }
    all.extend(locals);
    all.extend(remaining_remotes);
    all.extend(tags);

    let limit = max_visible.max(1);
    if all.len() > limit {
        let overflow = all.len() - limit;
        all.truncate(limit);
        (all, overflow)
    } else {
        (all, 0)
    }
}

fn parse_fallback_short_ref(raw: &str) -> Option<GitRefDecoration> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(branch) = trimmed.strip_prefix("HEAD -> ") {
        let branch = branch.trim();
        return (!branch.is_empty()).then(|| GitRefDecoration {
            name: branch.to_string(),
            kind: GitRefKind::LocalBranch,
            remote: None,
            is_head: true,
        });
    }
    if trimmed == "HEAD" {
        return Some(GitRefDecoration {
            name: "HEAD".to_string(),
            kind: GitRefKind::Head,
            remote: None,
            is_head: true,
        });
    }
    if let Some(tag) = trimmed.strip_prefix("tag: ") {
        let tag = tag.trim();
        return (!tag.is_empty()).then(|| GitRefDecoration {
            name: tag.to_string(),
            kind: GitRefKind::Tag,
            remote: None,
            is_head: false,
        });
    }
    if trimmed.ends_with("/HEAD") {
        return None;
    }
    Some(GitRefDecoration {
        name: trimmed.to_string(),
        kind: GitRefKind::LocalBranch,
        remote: None,
        is_head: false,
    })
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

/// Builds a structured Agent prompt for addressing unresolved PR review threads.
pub fn build_address_review_prompt(
    pr: &ChangeRequestSummary,
    threads: &[ForgeReviewThread],
) -> String {
    let mut unresolved_lines = Vec::new();
    for thread in threads.iter().filter(|t| !t.is_resolved).take(12) {
        let loc = match thread.line {
            Some(line) => format!("{}:{line}", thread.path),
            None => thread.path.clone(),
        };
        let latest = thread.comments.last();
        let author = latest
            .map(|c| c.author_login.as_str())
            .filter(|a| !a.is_empty())
            .unwrap_or("reviewer");
        let raw_body = latest.map(|c| c.body.trim()).unwrap_or("");
        let bounded = if raw_body.len() > 400 {
            &raw_body[..raw_body.floor_char_boundary(400)]
        } else {
            raw_body
        };
        unresolved_lines.push(format!(
            "- `{loc}` (thread `{}` · @{author}): {}",
            thread.id,
            bounded.replace('\n', " ")
        ));
    }

    let threads_section = if unresolved_lines.is_empty() {
        "No inline review threads were pre-loaded; inspect the PR review comments and requested changes on the current branch.".to_string()
    } else {
        format!(
            "Unresolved review threads ({}):\n{}",
            unresolved_lines.len(),
            unresolved_lines.join("\n")
        )
    };

    format!(
        "Address the review feedback on PR #{} (`{}` -> `{}`) in `{}`.\nURL: {}\n\n{}\n\nGuidelines:\n- Verify each review comment against the codebase before editing.\n- Apply fixes cleanly, run targeted tests/checks, and push normal follow-up commits (never force-push).\n- Summarize which comments were addressed and note any suggestions you intentionally declined with technical justification.",
        pr.number,
        pr.head_ref,
        pr.base_ref,
        pr.repo.full_name(),
        pr.html_url,
        threads_section
    )
}

/// Builds a structured Agent prompt for resolving PR merge conflicts safely without force-push.
pub fn build_resolve_conflicts_prompt(pr: &ChangeRequestSummary) -> String {
    let base = if pr.base_ref.trim().is_empty() {
        "main"
    } else {
        pr.base_ref.trim()
    };
    format!(
        "Resolve merge conflicts on PR #{} (`{}` -> `{base}`) in `{}`.\nURL: {}\n\nRequired safe workflow:\n1. Ensure you are on branch `{}` and run `git fetch origin`.\n2. Run `git merge origin/{base}` to bring in upstream changes.\n3. NEVER rewrite shared PR history with `git rebase` or `git push --force` / `--force-with-lease`.\n4. Resolve all conflict markers carefully while preserving both the PR intent and upstream changes.\n5. Run targeted build/test verification, commit the merge resolution, and `git push` normally.",
        pr.number,
        pr.head_ref,
        pr.repo.full_name(),
        pr.html_url,
        pr.head_ref
    )
}

/// Builds a read-only Agent prompt for performing a deep multi-angle code review on a PR.
pub fn build_deep_review_prompt(pr: &ChangeRequestSummary) -> String {
    format!(
        "Perform a thorough, read-only deep code review of PR #{} (`{}` -> `{}`) in `{}`.\nTitle: {}\nURL: {}\n\nReview dimensions:\n1. Correctness, edge cases, concurrency, and regressions.\n2. Security, untrusted input boundaries, permissions, and error handling.\n3. Architecture, maintainability, and test coverage.\n\nHard constraints:\n- Keep the review read-only: do NOT modify repository files or push commits.\n- NEVER submit a GitHub `APPROVE` review; only stage local review drafts or post `COMMENT` feedback with concrete file:line references.",
        pr.number,
        pr.head_ref,
        pr.base_ref,
        pr.repo.full_name(),
        pr.title,
        pr.html_url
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

// ---------------------------------------------------------------------------
// Repo Steward Automation UI Projections (shared by Desktop & Native Mobile)
// ---------------------------------------------------------------------------

/// High-level policy presets for quick Repo Steward configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StewardPolicyPreset {
    Conservative,
    Balanced,
    Autonomous,
    Contributor,
}

impl StewardPolicyPreset {
    pub const ALL: [Self; 4] = [
        Self::Conservative,
        Self::Balanced,
        Self::Autonomous,
        Self::Contributor,
    ];

    pub fn label(self, locale: Locale) -> &'static str {
        match self {
            Self::Conservative => locale.text("Conservative", "保守模式", "保守模式"),
            Self::Balanced => locale.text("Balanced", "平衡模式", "平衡模式"),
            Self::Autonomous => locale.text("Autonomous", "自主模式", "自主模式"),
            Self::Contributor => locale.text("Contributor", "贡献者模式", "貢獻者模式"),
        }
    }

    pub fn description(self, locale: Locale) -> &'static str {
        match self {
            Self::Conservative => locale.text(
                "Ask before writing comments, code fixes, or reviews.",
                "所有评论、代码修复和评审均先征求确认。",
                "所有評論、程式碼修復與評審皆先徵求確認。",
            ),
            Self::Balanced => locale.text(
                "Auto-triage issues, fix PR CI & owner feedback; ask before implementing or merging.",
                "自动分诊议题、修复 PR CI 与维护者反馈；实现议题与合并前先确认。",
                "自動分診議題、修復 PR CI 與維護者回饋；實作議題與合併前先確認。",
            ),
            Self::Autonomous => locale.text(
                "Auto-implement labeled issues, run deep AI reviews, and keep PRs green.",
                "自动实现带标签议题、深度 AI 评审并持续保持 PR CI 绿灯。",
                "自動實作帶標籤議題、深度 AI 評審並持續保持 PR CI 綠燈。",
            ),
            Self::Contributor => locale.text(
                "Watch only your own Issues & PRs: handle review feedback, conflicts, and flaky PR CI without touching other users' items.",
                "仅监听自己提交的议题与 PR：响应评审意见、解冲突与处理本人 PR CI，绝不干扰他人单子。",
                "僅監聽自己提交的議題與 PR：回應評審意見、解衝突與處理本人 PR CI，絕不干擾他人單子。",
            ),
        }
    }

    /// Builds a fresh `RepoAutomationPolicy` matching this preset.
    pub fn to_policy(self) -> RepoAutomationPolicy {
        let mut policy = RepoAutomationPolicy::default();
        self.apply_to_policy(&mut policy);
        policy
    }

    /// Applies this preset's rule matrix onto an existing policy while
    /// preserving custom labels, trusted logins, and safety flags.
    pub fn apply_to_policy(self, policy: &mut RepoAutomationPolicy) {
        match self {
            Self::Conservative => {
                policy.watch_scope = StewardWatchScope::Repository;
                policy.issue_triage_and_label = AutomationRuleMode::DraftOrAsk;
                policy.issue_auto_reply = AutomationRuleMode::Off;
                policy.issue_implement_mode = AutomationRuleMode::Off;
                policy.pr_ai_review = AutomationRuleMode::DraftOrAsk;
                policy.pr_review_strictness = ReviewStrictness::Standard;
                policy.pr_address_owner_feedback = AutomationRuleMode::DraftOrAsk;
                policy.pr_address_trusted_bot_feedback = AutomationRuleMode::Off;
                policy.pr_address_external_feedback = AutomationRuleMode::Off;
                policy.pr_resolve_conflicts = AutomationRuleMode::Off;
                policy.pr_merge_when_green = AutomationRuleMode::Off;
                policy.ci_triage_and_rerun_flake = AutomationRuleMode::DraftOrAsk;
                policy.ci_auto_fix_pr = AutomationRuleMode::Off;
                policy.ci_watch_default_branch = AutomationRuleMode::DraftOrAsk;
                policy.workflow_dispatch = AutomationRuleMode::Off;
            }
            Self::Balanced => {
                policy.watch_scope = StewardWatchScope::Repository;
                policy.issue_triage_and_label = AutomationRuleMode::Auto;
                policy.issue_auto_reply = AutomationRuleMode::Auto;
                policy.issue_implement_mode = AutomationRuleMode::DraftOrAsk;
                policy.pr_ai_review = AutomationRuleMode::DraftOrAsk;
                policy.pr_review_strictness = ReviewStrictness::Standard;
                policy.pr_address_owner_feedback = AutomationRuleMode::Auto;
                policy.pr_address_trusted_bot_feedback = AutomationRuleMode::Auto;
                policy.pr_address_external_feedback = AutomationRuleMode::DraftOrAsk;
                policy.pr_resolve_conflicts = AutomationRuleMode::Auto;
                policy.pr_merge_when_green = AutomationRuleMode::DraftOrAsk;
                policy.ci_triage_and_rerun_flake = AutomationRuleMode::Auto;
                policy.ci_auto_fix_pr = AutomationRuleMode::Auto;
                policy.ci_watch_default_branch = AutomationRuleMode::DraftOrAsk;
                policy.workflow_dispatch = AutomationRuleMode::DraftOrAsk;
            }
            Self::Autonomous => {
                policy.watch_scope = StewardWatchScope::Repository;
                policy.issue_triage_and_label = AutomationRuleMode::Auto;
                policy.issue_auto_reply = AutomationRuleMode::Auto;
                policy.issue_implement_mode = AutomationRuleMode::Auto;
                policy.pr_ai_review = AutomationRuleMode::Auto;
                policy.pr_review_strictness = ReviewStrictness::DeepMultiExpert;
                policy.pr_address_owner_feedback = AutomationRuleMode::Auto;
                policy.pr_address_trusted_bot_feedback = AutomationRuleMode::Auto;
                policy.pr_address_external_feedback = AutomationRuleMode::DraftOrAsk;
                policy.pr_resolve_conflicts = AutomationRuleMode::Auto;
                policy.pr_merge_when_green = AutomationRuleMode::DraftOrAsk;
                policy.ci_triage_and_rerun_flake = AutomationRuleMode::Auto;
                policy.ci_auto_fix_pr = AutomationRuleMode::Auto;
                policy.ci_watch_default_branch = AutomationRuleMode::Auto;
                policy.workflow_dispatch = AutomationRuleMode::DraftOrAsk;
            }
            Self::Contributor => {
                policy.watch_scope = StewardWatchScope::AuthoredByMe;
                policy.issue_triage_and_label = AutomationRuleMode::Off;
                policy.issue_auto_reply = AutomationRuleMode::DraftOrAsk;
                policy.issue_implement_mode = AutomationRuleMode::Off;
                policy.pr_ai_review = AutomationRuleMode::Off;
                policy.pr_review_strictness = ReviewStrictness::Standard;
                policy.pr_address_owner_feedback = AutomationRuleMode::DraftOrAsk;
                policy.pr_address_trusted_bot_feedback = AutomationRuleMode::Auto;
                policy.pr_address_external_feedback = AutomationRuleMode::DraftOrAsk;
                policy.pr_resolve_conflicts = AutomationRuleMode::Auto;
                policy.pr_merge_when_green = AutomationRuleMode::Off;
                policy.ci_triage_and_rerun_flake = AutomationRuleMode::Auto;
                policy.ci_auto_fix_pr = AutomationRuleMode::DraftOrAsk;
                policy.ci_watch_default_branch = AutomationRuleMode::Off;
                policy.workflow_dispatch = AutomationRuleMode::Off;
                policy.emoji_progress_reactions = false;
            }
        }
    }

    /// Infers which built-in preset matches `policy`'s core rule matrix, or
    /// `None` if customized.
    pub fn infer_from_policy(policy: &RepoAutomationPolicy) -> Option<Self> {
        Self::ALL.into_iter().find(|preset| {
            let mut probe = policy.clone();
            preset.apply_to_policy(&mut probe);
            probe.watch_scope == policy.watch_scope
                && probe.issue_triage_and_label == policy.issue_triage_and_label
                && probe.issue_auto_reply == policy.issue_auto_reply
                && probe.issue_implement_mode == policy.issue_implement_mode
                && probe.pr_ai_review == policy.pr_ai_review
                && probe.pr_review_strictness == policy.pr_review_strictness
                && probe.pr_address_owner_feedback == policy.pr_address_owner_feedback
                && probe.pr_address_trusted_bot_feedback == policy.pr_address_trusted_bot_feedback
                && probe.pr_resolve_conflicts == policy.pr_resolve_conflicts
                && probe.pr_merge_when_green == policy.pr_merge_when_green
                && probe.ci_triage_and_rerun_flake == policy.ci_triage_and_rerun_flake
                && probe.ci_auto_fix_pr == policy.ci_auto_fix_pr
        })
    }
}

pub fn steward_watch_scope_label(scope: StewardWatchScope, locale: Locale) -> &'static str {
    match scope {
        StewardWatchScope::Repository => locale.text("All repo", "整个仓库", "整個倉庫"),
        StewardWatchScope::AuthoredByMe => {
            locale.text("My Issues & PRs", "仅我的议题与 PR", "僅我的議題與 PR")
        }
    }
}

pub fn steward_watch_scope_description(scope: StewardWatchScope, locale: Locale) -> &'static str {
    match scope {
        StewardWatchScope::Repository => locale.text(
            "Watch all open Issues, PRs, and CI runs in this repository (for maintainers).",
            "监听仓库内全部开放的议题、PR 与 CI 运行（适合仓库维护者）。",
            "監聽倉庫內全部開放的議題、PR 與 CI 執行（適合倉庫維護者）。",
        ),
        StewardWatchScope::AuthoredByMe => locale.text(
            "Only react to Issues & PRs authored by your bound account and CI on those PR branches.",
            "仅响应当前绑定账号创建的议题、PR 及对应 PR 分支的 CI，绝不触碰他人内容。",
            "僅回應目前綁定帳號建立的議題、PR 及對應 PR 分支的 CI，絕不觸碰他人內容。",
        ),
    }
}

/// Logical grouping of automation rules in the policy matrix.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StewardRuleGroup {
    Issues,
    PullRequests,
    Ci,
}

impl StewardRuleGroup {
    pub const ALL: [Self; 3] = [Self::Issues, Self::PullRequests, Self::Ci];

    pub fn label(self, locale: Locale) -> &'static str {
        match self {
            Self::Issues => locale.text("Issues", "议题", "議題"),
            Self::PullRequests => locale.text("Pull Requests", "拉取请求", "拉取請求"),
            Self::Ci => locale.text("CI & Checks", "CI 与检查", "CI 與檢查"),
        }
    }
}

/// Canonical rule identifiers exposed in Desktop & Mobile policy editors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StewardPolicyRuleKey {
    IssueTriageAndLabel,
    IssueAutoReply,
    IssueImplement,
    PrAiReview,
    PrAddressOwnerFeedback,
    PrAddressTrustedBotFeedback,
    PrResolveConflicts,
    PrMergeWhenGreen,
    CiTriageAndRerunFlake,
    CiAutoFixPr,
}

impl StewardPolicyRuleKey {
    pub const ALL: [Self; 10] = [
        Self::IssueTriageAndLabel,
        Self::IssueAutoReply,
        Self::IssueImplement,
        Self::PrAiReview,
        Self::PrAddressOwnerFeedback,
        Self::PrAddressTrustedBotFeedback,
        Self::PrResolveConflicts,
        Self::PrMergeWhenGreen,
        Self::CiTriageAndRerunFlake,
        Self::CiAutoFixPr,
    ];

    pub const fn group(self) -> StewardRuleGroup {
        match self {
            Self::IssueTriageAndLabel | Self::IssueAutoReply | Self::IssueImplement => {
                StewardRuleGroup::Issues
            }
            Self::PrAiReview
            | Self::PrAddressOwnerFeedback
            | Self::PrAddressTrustedBotFeedback
            | Self::PrResolveConflicts
            | Self::PrMergeWhenGreen => StewardRuleGroup::PullRequests,
            Self::CiTriageAndRerunFlake | Self::CiAutoFixPr => StewardRuleGroup::Ci,
        }
    }

    pub const fn requires_local_project(self) -> bool {
        matches!(
            self,
            Self::IssueImplement
                | Self::PrAddressOwnerFeedback
                | Self::PrAddressTrustedBotFeedback
                | Self::PrResolveConflicts
                | Self::CiAutoFixPr
        )
    }

    pub const fn mode(self, policy: &RepoAutomationPolicy) -> AutomationRuleMode {
        match self {
            Self::IssueTriageAndLabel => policy.issue_triage_and_label,
            Self::IssueAutoReply => policy.issue_auto_reply,
            Self::IssueImplement => policy.issue_implement_mode,
            Self::PrAiReview => policy.pr_ai_review,
            Self::PrAddressOwnerFeedback => policy.pr_address_owner_feedback,
            Self::PrAddressTrustedBotFeedback => policy.pr_address_trusted_bot_feedback,
            Self::PrResolveConflicts => policy.pr_resolve_conflicts,
            Self::PrMergeWhenGreen => policy.pr_merge_when_green,
            Self::CiTriageAndRerunFlake => policy.ci_triage_and_rerun_flake,
            Self::CiAutoFixPr => policy.ci_auto_fix_pr,
        }
    }

    pub fn set_mode(self, policy: &mut RepoAutomationPolicy, mode: AutomationRuleMode) {
        match self {
            Self::IssueTriageAndLabel => policy.issue_triage_and_label = mode,
            Self::IssueAutoReply => policy.issue_auto_reply = mode,
            Self::IssueImplement => policy.issue_implement_mode = mode,
            Self::PrAiReview => policy.pr_ai_review = mode,
            Self::PrAddressOwnerFeedback => policy.pr_address_owner_feedback = mode,
            Self::PrAddressTrustedBotFeedback => policy.pr_address_trusted_bot_feedback = mode,
            Self::PrResolveConflicts => policy.pr_resolve_conflicts = mode,
            Self::PrMergeWhenGreen => policy.pr_merge_when_green = mode,
            Self::CiTriageAndRerunFlake => policy.ci_triage_and_rerun_flake = mode,
            Self::CiAutoFixPr => policy.ci_auto_fix_pr = mode,
        }
    }

    pub fn label(self, locale: Locale) -> &'static str {
        match self {
            Self::IssueTriageAndLabel => {
                locale.text("Triage & label issues", "自动分诊与打标", "自動分診與貼標")
            }
            Self::IssueAutoReply => locale.text("Reply to new issues", "回复新议题", "回覆新議題"),
            Self::IssueImplement => locale.text(
                "Implement labeled issues",
                "实现带标签议题",
                "實作帶標籤議題",
            ),
            Self::PrAiReview => locale.text("AI code review", "AI 代码评审", "AI 程式碼評審"),
            Self::PrAddressOwnerFeedback => {
                locale.text("Address owner feedback", "响应维护者反馈", "回應維護者回饋")
            }
            Self::PrAddressTrustedBotFeedback => locale.text(
                "Address review bots",
                "响应评审 Bot 意见",
                "回應評審 Bot 意見",
            ),
            Self::PrResolveConflicts => {
                locale.text("Resolve merge conflicts", "解决合并冲突", "解決合併衝突")
            }
            Self::PrMergeWhenGreen => locale.text("Merge when green", "绿灯后合并", "綠燈後合併"),
            Self::CiTriageAndRerunFlake => {
                locale.text("Rerun flaky CI", "重跑偶发失败 CI", "重跑偶發失敗 CI")
            }
            Self::CiAutoFixPr => {
                locale.text("Auto-fix failing PR CI", "自动修复 PR CI", "自動修復 PR CI")
            }
        }
    }
}

/// Cycles an `AutomationRuleMode` (`Off -> DraftOrAsk -> Auto -> Off`).
pub const fn next_automation_rule_mode(mode: AutomationRuleMode) -> AutomationRuleMode {
    match mode {
        AutomationRuleMode::Off => AutomationRuleMode::DraftOrAsk,
        AutomationRuleMode::DraftOrAsk => AutomationRuleMode::Auto,
        AutomationRuleMode::Auto => AutomationRuleMode::Off,
    }
}

pub fn automation_rule_mode_label(mode: AutomationRuleMode, locale: Locale) -> &'static str {
    match mode {
        AutomationRuleMode::Off => locale.text("Off", "关闭", "關閉"),
        AutomationRuleMode::DraftOrAsk => locale.text("Ask", "询问", "詢問"),
        AutomationRuleMode::Auto => locale.text("Auto", "自动", "自動"),
    }
}

pub fn review_strictness_label(strictness: ReviewStrictness, locale: Locale) -> &'static str {
    match strictness {
        ReviewStrictness::Standard => locale.text("Standard", "标准", "標準"),
        ReviewStrictness::DeepMultiExpert => {
            locale.text("Deep Multi-Expert", "深度多专家", "深度多專家")
        }
    }
}

pub fn automation_run_status_label(
    status: ForgeAutomationRunStatus,
    locale: Locale,
) -> &'static str {
    match status {
        ForgeAutomationRunStatus::Queued => locale.text("Queued", "排队中", "排隊中"),
        ForgeAutomationRunStatus::Running => locale.text("Running", "运行中", "執行中"),
        ForgeAutomationRunStatus::WaitingApproval => {
            locale.text("Needs Approval", "待审批", "待審批")
        }
        ForgeAutomationRunStatus::Done => locale.text("Done", "已完成", "已完成"),
        ForgeAutomationRunStatus::Failed => locale.text("Failed", "失败", "失敗"),
        ForgeAutomationRunStatus::Canceled => locale.text("Canceled", "已取消", "已取消"),
    }
}

pub const fn automation_run_status_tone(status: ForgeAutomationRunStatus) -> ForgeStatusTone {
    match status {
        ForgeAutomationRunStatus::Queued => ForgeStatusTone::Neutral,
        ForgeAutomationRunStatus::Running => ForgeStatusTone::Info,
        ForgeAutomationRunStatus::WaitingApproval => ForgeStatusTone::Warning,
        ForgeAutomationRunStatus::Done => ForgeStatusTone::Success,
        ForgeAutomationRunStatus::Failed => ForgeStatusTone::Danger,
        ForgeAutomationRunStatus::Canceled => ForgeStatusTone::Neutral,
    }
}

pub fn automation_policy_decision_label(
    decision: ForgeAutomationPolicyDecision,
    locale: Locale,
) -> &'static str {
    match decision {
        ForgeAutomationPolicyDecision::Auto => locale.text("Auto", "自动执行", "自動執行"),
        ForgeAutomationPolicyDecision::Ask => locale.text("Ask", "需确认", "需確認"),
        ForgeAutomationPolicyDecision::Skipped => locale.text("Skipped", "已跳过", "已跳過"),
        ForgeAutomationPolicyDecision::BudgetBlocked => {
            locale.text("Budget Cap", "预算受限", "預算受限")
        }
    }
}

pub fn automation_event_kind_label(event_kind: &str, locale: Locale) -> &'static str {
    match event_kind {
        "issue_opened" => locale.text("Issue opened", "新议题", "新議題"),
        "issue_commented" => locale.text("Issue comment", "议题评论", "議題評論"),
        "issue_labeled" => locale.text("Issue labeled", "议题打标", "議題貼標"),
        "pr_opened_or_ready" => locale.text("PR opened", "新 PR", "新 PR"),
        "pr_synchronized" => locale.text("PR updated", "PR 更新", "PR 更新"),
        "pr_review_commented" => locale.text("PR review comment", "PR 评审意见", "PR 評審意見"),
        "pr_merge_conflict_detected" => locale.text("Merge conflict", "合并冲突", "合併衝突"),
        "ci_run_failed" => locale.text("CI failed", "CI 失败", "CI 失敗"),
        "ci_flake_detected" => locale.text("Flaky CI", "CI 偶发失败", "CI 偶發失敗"),
        "ci_flake_rerun" => locale.text("Flaky CI rerun", "偶发 CI 自动重跑", "偶發 CI 自動重跑"),
        "ci_run_stuck" => locale.text("Stuck CI", "CI 运行卡死", "CI 執行卡死"),
        "ci_default_branch_failed" => {
            locale.text("Default-branch CI", "默认分支 CI 失败", "預設分支 CI 失敗")
        }
        "workflow_dispatched" => locale.text("Workflow dispatched", "触发工作流", "觸發工作流"),
        "pr_ai_review_completed" => locale.text("AI review", "AI 评审完成", "AI 評審完成"),
        "steward_workflow_escalated" => {
            locale.text("Workflow escalated", "工作流升级", "工作流升級")
        }
        "pr_ready_to_merge" => locale.text("PR ready to merge", "PR 可合并", "PR 可合併"),
        "pr_merged" => locale.text("PR merged", "PR 已合并", "PR 已合併"),
        _ => locale.text("Repo event", "仓库事件", "倉庫事件"),
    }
}

/// Parses an automation run's `entity_kind` + `entity_ref` into `(pr_number, issue_number)`.
pub fn parse_automation_entity_target(
    entity_kind: &str,
    entity_ref: &str,
) -> (Option<u64>, Option<u64>) {
    let trimmed = entity_ref.trim().trim_start_matches('#');
    let number = trimmed.parse::<u64>().ok();
    match entity_kind.trim().to_ascii_lowercase().as_str() {
        "pr" | "pull_request" | "change_request" => (number, None),
        "issue" => (None, number),
        _ => (None, None),
    }
}

/// Formats a token count compactly (`12.4k`, `1.2M`, `850`).
pub fn format_compact_tokens(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        format!("{:.1}M", tokens as f64 / 1_000_000.0)
    } else if tokens >= 1_000 {
        format!("{:.1}k", tokens as f64 / 1_000.0)
    } else {
        tokens.to_string()
    }
}

/// Formats micro-USD (`1_000_000 = $1.00`) compactly for status pills and bars.
pub fn format_micro_usd(micro_usd: u64) -> String {
    let usd = micro_usd as f64 / 1_000_000.0;
    if micro_usd == 0 {
        "$0.00".to_string()
    } else if usd >= 10.0 && micro_usd.is_multiple_of(1_000_000) {
        format!("${:.0}", usd)
    } else if usd < 0.01 {
        "<$0.01".to_string()
    } else {
        format!("${usd:.2}")
    }
}

/// Projected Repo Steward status & daily budget summary shared by Desktop & Mobile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StewardStatusSummary {
    pub bound: bool,
    pub enabled: bool,
    pub remote_only: bool,
    pub bot_name: Option<String>,
    pub status_label: String,
    pub status_tone: ForgeStatusTone,
    pub today_run_count: usize,
    pub today_spend_micro_usd: u64,
    pub daily_budget_micro_usd: Option<u64>,
    pub budget_ratio_pct: Option<u8>,
    pub budget_label: String,
    pub capsule_metric: String,
}

const DAY_MS: i64 = 86_400_000;

/// Computes the compact Repo Steward status capsule & budget bar view-model.
pub fn project_steward_status(
    binding: Option<&RepoStewardBinding>,
    bot_name: Option<&str>,
    runs: &[ForgeAutomationRun],
    now_ms: i64,
    locale: Locale,
) -> StewardStatusSummary {
    let Some(binding) = binding else {
        return StewardStatusSummary {
            bound: false,
            enabled: false,
            remote_only: false,
            bot_name: None,
            status_label: locale.text("Unassigned", "未指派", "未指派").to_string(),
            status_tone: ForgeStatusTone::Neutral,
            today_run_count: 0,
            today_spend_micro_usd: 0,
            daily_budget_micro_usd: None,
            budget_ratio_pct: None,
            budget_label: "$0.00".to_string(),
            capsule_metric: String::new(),
        };
    };

    let cutoff_ms = if now_ms > DAY_MS { now_ms - DAY_MS } else { 0 };
    let mut today_run_count = 0usize;
    let mut today_spend_micro_usd = 0u64;
    let mut has_budget_blocked = false;
    for run in runs {
        if run.created_at_ms >= cutoff_ms {
            today_run_count = today_run_count.saturating_add(1);
            today_spend_micro_usd =
                today_spend_micro_usd.saturating_add(run.estimated_cost_micro_usd);
            if run.policy_decision == ForgeAutomationPolicyDecision::BudgetBlocked {
                has_budget_blocked = true;
            }
        }
    }

    let daily_budget = binding.daily_budget_micro_usd;
    let budget_ratio_pct = daily_budget.and_then(|cap| {
        if cap == 0 {
            None
        } else {
            let pct = ((today_spend_micro_usd as u128).saturating_mul(100) / (cap as u128)).min(100)
                as u8;
            Some(pct)
        }
    });
    let spend_str = format_micro_usd(today_spend_micro_usd);
    let budget_label = match daily_budget {
        Some(cap) => format!("{spend_str} / {}", format_micro_usd(cap)),
        None => spend_str.clone(),
    };

    let remote_only = binding.primary_project_id.is_none();
    let (status_label, status_tone) = if !binding.enabled {
        (
            locale.text("Paused", "已暂停", "已暫停").to_string(),
            ForgeStatusTone::Warning,
        )
    } else if has_budget_blocked || budget_ratio_pct.is_some_and(|pct| pct >= 100) {
        (
            locale
                .text("Budget Cap", "已达预算", "已達預算")
                .to_string(),
            ForgeStatusTone::Danger,
        )
    } else {
        (
            locale.text("Active", "运行中", "執行中").to_string(),
            ForgeStatusTone::Success,
        )
    };

    let runs_unit = locale.text("runs", "次", "次");
    let runs_text = format!("{today_run_count} {runs_unit}");
    let capsule_metric = match daily_budget {
        Some(cap) => format!("{runs_text} · {spend_str}/{}", format_micro_usd(cap)),
        None => format!("{runs_text} · {spend_str}"),
    };

    let resolved_name = bot_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| binding.bot_id.as_str().to_string());

    StewardStatusSummary {
        bound: true,
        enabled: binding.enabled,
        remote_only,
        bot_name: Some(resolved_name),
        status_label,
        status_tone,
        today_run_count,
        today_spend_micro_usd,
        daily_budget_micro_usd: daily_budget,
        budget_ratio_pct,
        budget_label,
        capsule_metric,
    }
}

/// Locale-aware display label for a [`StewardWorkflowStage`].
pub fn steward_workflow_stage_label(stage: StewardWorkflowStage, locale: Locale) -> &'static str {
    match stage {
        StewardWorkflowStage::NewIssue => locale.text("New Issue", "新议题", "新議題"),
        StewardWorkflowStage::Triage => locale.text("Triage", "分诊中", "分診中"),
        StewardWorkflowStage::WaitingInfo => {
            locale.text("Waiting Info", "待补充信息", "待補充資訊")
        }
        StewardWorkflowStage::Planned => locale.text("Planned", "已规划", "已規劃"),
        StewardWorkflowStage::Implementing => locale.text("Implementing", "实现中", "實作中"),
        StewardWorkflowStage::PrOpen => locale.text("PR Open", "PR 评审中", "PR 評審中"),
        StewardWorkflowStage::CiTriage => locale.text("CI Triage", "修复 CI", "修復 CI"),
        StewardWorkflowStage::ConflictFix => locale.text("Conflict Fix", "解冲突", "解衝突"),
        StewardWorkflowStage::ReviewFix => locale.text("Review Fix", "修评审意见", "修評審意見"),
        StewardWorkflowStage::ReadyToMerge => {
            locale.text("Ready to Merge", "待合并确认", "待合併確認")
        }
        StewardWorkflowStage::Merged => locale.text("Merged", "已合并", "已合併"),
        StewardWorkflowStage::Done => locale.text("Done", "已完成", "已完成"),
        StewardWorkflowStage::Escalated => locale.text("Escalated", "需人工介入", "需人工介入"),
    }
}

/// Semantic tone for a [`StewardWorkflowStage`] pill.
pub const fn steward_workflow_stage_tone(stage: StewardWorkflowStage) -> ForgeStatusTone {
    match stage {
        StewardWorkflowStage::NewIssue
        | StewardWorkflowStage::Triage
        | StewardWorkflowStage::Planned => ForgeStatusTone::Neutral,
        StewardWorkflowStage::WaitingInfo
        | StewardWorkflowStage::CiTriage
        | StewardWorkflowStage::ConflictFix
        | StewardWorkflowStage::ReviewFix => ForgeStatusTone::Warning,
        StewardWorkflowStage::Implementing | StewardWorkflowStage::PrOpen => ForgeStatusTone::Info,
        StewardWorkflowStage::ReadyToMerge | StewardWorkflowStage::Done => ForgeStatusTone::Success,
        StewardWorkflowStage::Merged => ForgeStatusTone::Merged,
        StewardWorkflowStage::Escalated => ForgeStatusTone::Danger,
    }
}

/// Pipeline progress step (`1..=6`) for the compact 6-stage Steward progress bar:
/// 1=Triage, 2=Plan, 3=Implement, 4=PR/Checks/Review, 5=ReadyToMerge, 6=Merged/Done.
pub const fn steward_workflow_stage_step(stage: StewardWorkflowStage) -> u8 {
    match stage {
        StewardWorkflowStage::NewIssue
        | StewardWorkflowStage::Triage
        | StewardWorkflowStage::WaitingInfo => 1,
        StewardWorkflowStage::Planned => 2,
        StewardWorkflowStage::Implementing => 3,
        StewardWorkflowStage::PrOpen
        | StewardWorkflowStage::CiTriage
        | StewardWorkflowStage::ConflictFix
        | StewardWorkflowStage::ReviewFix => 4,
        StewardWorkflowStage::ReadyToMerge => 5,
        StewardWorkflowStage::Merged | StewardWorkflowStage::Done => 6,
        StewardWorkflowStage::Escalated => 4,
    }
}

/// Priority sort rank for listing workflows (urgent/active items first, completed last).
pub const fn steward_workflow_sort_rank(stage: StewardWorkflowStage) -> u8 {
    match stage {
        StewardWorkflowStage::Escalated => 0,
        StewardWorkflowStage::ReadyToMerge => 1,
        StewardWorkflowStage::Implementing
        | StewardWorkflowStage::CiTriage
        | StewardWorkflowStage::ConflictFix
        | StewardWorkflowStage::ReviewFix => 2,
        StewardWorkflowStage::PrOpen
        | StewardWorkflowStage::WaitingInfo
        | StewardWorkflowStage::Planned
        | StewardWorkflowStage::Triage
        | StewardWorkflowStage::NewIssue => 3,
        StewardWorkflowStage::Merged => 4,
        StewardWorkflowStage::Done => 5,
    }
}

/// Activity stream filter options in the Repo Steward console.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum StewardActivityFilter {
    #[default]
    All,
    WaitingApproval,
    Failed,
    Done,
}

impl StewardActivityFilter {
    pub const ALL: [Self; 4] = [Self::All, Self::WaitingApproval, Self::Failed, Self::Done];

    pub fn label(self, locale: Locale) -> &'static str {
        match self {
            Self::All => locale.text("All", "全部", "全部"),
            Self::WaitingApproval => locale.text("Pending", "待审批", "待審批"),
            Self::Failed => locale.text("Failed", "失败", "失敗"),
            Self::Done => locale.text("Done", "已完成", "已完成"),
        }
    }

    pub fn matches(self, run: &ForgeAutomationRun) -> bool {
        match self {
            Self::All => true,
            Self::WaitingApproval => run.status == ForgeAutomationRunStatus::WaitingApproval,
            Self::Failed => run.status == ForgeAutomationRunStatus::Failed,
            Self::Done => run.status == ForgeAutomationRunStatus::Done,
        }
    }
}

/// Display label for a Forge Steward approval offer card kind.
pub fn steward_offer_kind_label(kind: &str, locale: Locale) -> &'static str {
    match kind {
        "forge_approve_pr_merge" => locale.text("Merge PR", "合并 PR", "合併 PR"),
        "forge_rerun_ci_flake" => locale.text("Rerun Flaky CI", "重跑偶发 CI", "重跑偶發 CI"),
        "forge_cancel_ci_run" => locale.text("Cancel Stuck CI", "取消卡死 CI", "取消卡死 CI"),
        "forge_ci_permission_escalation" => locale.text(
            "CI Permission Alert",
            "CI 权限/配额告警",
            "CI 權限/配額告警",
        ),
        "forge_dispatch_workflow" => locale.text("Dispatch Workflow", "触发工作流", "觸發工作流"),
        "forge_default_branch_ci_fix" => {
            locale.text("Default-Branch CI", "默认分支 CI 修复", "預設分支 CI 修復")
        }
        "forge_ai_review_staged" => locale.text("Review Drafts", "评审草稿", "評審草稿"),
        "forge_approve_issue_comment" => locale.text("Issue Reply", "议题回复", "議題回覆"),
        "forge_cleanup_worktree" => {
            locale.text("Worktree Cleanup", "清理 Worktree", "清理 Worktree")
        }
        _ => locale.text("Steward Approval", "管家审批", "管家審批"),
    }
}

/// Semantic tone for a Forge Steward approval offer card kind.
pub fn steward_offer_kind_tone(kind: &str) -> ForgeStatusTone {
    match kind {
        "forge_approve_pr_merge" => ForgeStatusTone::Success,
        "forge_default_branch_ci_fix" | "forge_ci_permission_escalation" => ForgeStatusTone::Danger,
        "forge_rerun_ci_flake"
        | "forge_cancel_ci_run"
        | "forge_dispatch_workflow"
        | "forge_approve_issue_comment" => ForgeStatusTone::Warning,
        "forge_ai_review_staged" | "forge_cleanup_worktree" => ForgeStatusTone::Info,
        _ => ForgeStatusTone::Warning,
    }
}

/// Lightweight projected pending Steward approval card scoped to a repository,
/// shared by Desktop and Mobile Automation Consoles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StewardPendingOffer {
    pub bot_id: BotId,
    pub offer_id: String,
    pub kind: String,
    pub title: String,
    pub description: String,
    pub action_label: String,
    pub linked_pr: Option<u64>,
    pub linked_issue: Option<u64>,
    pub head_sha: Option<String>,
}

/// Filters a Steward Bot's `pending_offers` down to unaccepted Forge offers
/// belonging to `repo_key` and extracts linked PR/Issue/SHA metadata.
pub fn extract_repo_steward_pending_offers(
    bot_id: &BotId,
    repo_key: &str,
    offers: &[BotOfferCard],
) -> Vec<StewardPendingOffer> {
    let mut out = Vec::new();
    for card in offers {
        if card.accepted || card.dismissed || !card.kind.starts_with("forge_") {
            continue;
        }
        if !offer_matches_repo_key(card, repo_key) {
            continue;
        }
        let linked_pr = card
            .payload
            .get("prNumber")
            .or_else(|| card.payload.get("pr_number"))
            .or_else(|| card.payload.get("changeRequestNumber"))
            .and_then(serde_json::Value::as_u64)
            .or_else(|| {
                let kind = card
                    .payload
                    .get("entityKind")
                    .or_else(|| card.payload.get("entity_kind"))
                    .and_then(serde_json::Value::as_str);
                let num = card
                    .payload
                    .get("number")
                    .and_then(serde_json::Value::as_u64);
                if matches!(kind, Some("pr" | "pull_request" | "change_request")) {
                    num
                } else {
                    None
                }
            });
        let linked_issue = card
            .payload
            .get("issueNumber")
            .or_else(|| card.payload.get("issue_number"))
            .and_then(serde_json::Value::as_u64)
            .or_else(|| {
                let kind = card
                    .payload
                    .get("entityKind")
                    .or_else(|| card.payload.get("entity_kind"))
                    .and_then(serde_json::Value::as_str);
                let num = card
                    .payload
                    .get("number")
                    .and_then(serde_json::Value::as_u64);
                if matches!(kind, Some("issue")) {
                    num
                } else {
                    None
                }
            });
        let head_sha = card
            .payload
            .get("expectedHeadSha")
            .or_else(|| card.payload.get("expected_head_sha"))
            .or_else(|| card.payload.get("headSha"))
            .or_else(|| card.payload.get("head_sha"))
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        out.push(StewardPendingOffer {
            bot_id: bot_id.clone(),
            offer_id: card.offer_id.clone(),
            kind: card.kind.clone(),
            title: card.title.clone(),
            description: card.description.clone(),
            action_label: card.action_label.clone(),
            linked_pr,
            linked_issue,
            head_sha,
        });
    }
    out
}

/// Finds the `RepoStewardBinding` matching `repo_key` using ASCII
/// case-insensitive comparison. SQLite persists `repo_key` lowercased via
/// `normalize_repo_key`, whereas `ForgeRepoRef::repo_key()` preserves the
/// original git remote casing for `owner` and `name`.
pub fn find_repo_steward_binding<'a>(
    bindings: &'a [RepoStewardBinding],
    repo_key: &str,
) -> Option<&'a RepoStewardBinding> {
    let target = repo_key.trim();
    if target.is_empty() {
        return None;
    }
    bindings
        .iter()
        .find(|binding| binding.repo_key.trim().eq_ignore_ascii_case(target))
}

fn offer_matches_repo_key(card: &BotOfferCard, repo_key: &str) -> bool {
    let target = repo_key.trim();
    if target.is_empty() {
        return false;
    }
    if card
        .offer_id
        .to_ascii_lowercase()
        .contains(&target.to_ascii_lowercase())
    {
        return true;
    }
    if card
        .payload
        .get("repoKey")
        .or_else(|| card.payload.get("repo_key"))
        .and_then(serde_json::Value::as_str)
        .is_some_and(|rk| rk.trim().eq_ignore_ascii_case(target))
    {
        return true;
    }
    if let Some(repo_val) = card.payload.get("repo")
        && let Ok(repo) = serde_json::from_value::<ForgeRepoRef>(repo_val.clone())
        && repo.repo_key().trim().eq_ignore_ascii_case(target)
    {
        return true;
    }
    false
}

/// Live operational health, worker occupancy, workflow counts, and circuit-breaker
/// telemetry shared by Desktop and Mobile Repo Steward consoles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StewardHealthSummary {
    pub active_worker_count: usize,
    pub max_concurrent_workers: u32,
    pub worker_occupancy_label: String,
    pub worker_at_capacity: bool,
    pub active_workflow_count: usize,
    pub escalated_workflow_count: usize,
    pub ready_to_merge_count: usize,
    pub pending_approval_count: usize,
    pub consecutive_failures: usize,
    pub circuit_breaker_tripped: bool,
    pub rate_limited_until_ms: Option<i64>,
    pub today_tokens_used: u64,
    pub today_failed_count: usize,
    pub today_waiting_approval_count: usize,
    pub effective_tone: ForgeStatusTone,
    pub effective_status_label: String,
    pub alert_message: Option<String>,
}

/// Computes live Steward health telemetry (worker occupancy, workflow pressure,
/// consecutive-failure circuit breaker, rate-limit cooldown, and approval queue depth).
#[allow(clippy::too_many_arguments)]
pub fn project_steward_health(
    status: &StewardStatusSummary,
    binding: Option<&RepoStewardBinding>,
    workflows: &[ForgeStewardWorkflow],
    runs: &[ForgeAutomationRun],
    reported_active_workers: usize,
    pending_approval_count: usize,
    quota_resume_at_ms: Option<i64>,
    now_ms: i64,
    locale: Locale,
) -> StewardHealthSummary {
    let coding_workflows = workflows
        .iter()
        .filter(|wf| wf.stage.is_active_coding())
        .count();
    let active_workflow_count = workflows
        .iter()
        .filter(|wf| !wf.stage.is_terminal() && wf.stage != StewardWorkflowStage::Merged)
        .count();
    let escalated_workflow_count = workflows
        .iter()
        .filter(|wf| wf.stage == StewardWorkflowStage::Escalated)
        .count();
    let ready_to_merge_count = workflows
        .iter()
        .filter(|wf| wf.stage == StewardWorkflowStage::ReadyToMerge)
        .count();

    let active_worker_count = reported_active_workers.max(coding_workflows);
    let max_concurrent_workers = binding
        .map(|b| b.max_concurrent_workers.max(1))
        .unwrap_or(2);
    let worker_occupancy_label = format!("{active_worker_count} / {max_concurrent_workers}");
    let worker_at_capacity = active_worker_count >= max_concurrent_workers as usize;

    let consecutive_failures = runs
        .iter()
        .take_while(|run| run.status == ForgeAutomationRunStatus::Failed)
        .count();
    let circuit_breaker_tripped = consecutive_failures >= 3;
    let rate_limited_until_ms = quota_resume_at_ms.filter(|&ts| ts > now_ms);

    let cutoff_ms = if now_ms > DAY_MS { now_ms - DAY_MS } else { 0 };
    let mut today_tokens_used = 0u64;
    let mut today_failed_count = 0usize;
    let mut today_waiting_approval_count = 0usize;
    for run in runs {
        if run.created_at_ms >= cutoff_ms {
            today_tokens_used = today_tokens_used.saturating_add(run.tokens_used);
            match run.status {
                ForgeAutomationRunStatus::Failed => {
                    today_failed_count = today_failed_count.saturating_add(1);
                }
                ForgeAutomationRunStatus::WaitingApproval => {
                    today_waiting_approval_count = today_waiting_approval_count.saturating_add(1);
                }
                _ => {}
            }
        }
    }

    let contributor_missing_login = binding.is_some_and(|b| {
        b.policy.watch_scope == StewardWatchScope::AuthoredByMe
            && b.account_login
                .as_deref()
                .map(str::trim)
                .is_none_or(str::is_empty)
    });

    let (effective_tone, effective_status_label, alert_message) = if !status.bound
        || !status.enabled
    {
        (status.status_tone, status.status_label.clone(), None)
    } else if contributor_missing_login {
        (
            ForgeStatusTone::Warning,
            locale
                .text("Login Required", "缺少账号", "缺少帳號")
                .to_string(),
            Some(
                locale
                    .text(
                        "Contributor scope is fail-closed because no Forge account login is resolved. Re-authenticate CLI and save policy to resume.",
                        "贡献者模式因未解析到登录账号已安全静默。请确认 CLI 已登录并重新保存策略。",
                        "貢獻者模式因未解析到登入帳號已安全靜默。請確認 CLI 已登入並重新儲存策略。",
                    )
                    .to_string(),
            ),
        )
    } else if status.status_tone == ForgeStatusTone::Danger {
        (
            ForgeStatusTone::Danger,
            status.status_label.clone(),
            Some(
                locale
                    .text(
                        "Daily spend cap reached. Automated runs are paused until the next 24h window or cap increase.",
                        "今日消费已触达预算上限，自动执行已暂停，可提高预算或等待下个周期恢复。",
                        "今日消費已達預算上限，自動執行已暫停，可提高預算或等待下個週期恢復。",
                    )
                    .to_string(),
            ),
        )
    } else if circuit_breaker_tripped {
        let msg = match locale {
            Locale::ZhCn => format!(
                "连续失败 {consecutive_failures} 次，触发熔断提醒。请检查近期错误日志或暂停管家排查。"
            ),
            Locale::ZhTw => format!(
                "連續失敗 {consecutive_failures} 次，觸發熔斷提醒。請檢查近期錯誤日誌或暫停管家排查。"
            ),
            _ => format!(
                "{consecutive_failures} consecutive failures detected. Inspect recent error runs or pause the steward."
            ),
        };
        (
            ForgeStatusTone::Danger,
            locale
                .text("Circuit Alert", "连续失败", "連續失敗")
                .to_string(),
            Some(msg),
        )
    } else if let Some(until_ms) = rate_limited_until_ms {
        let remain_mins = ((until_ms - now_ms).max(60_000) + 59_999) / 60_000;
        let msg = match locale {
            Locale::ZhCn => {
                format!("模型或平台额度冷却中，预计约 {remain_mins} 分钟后自动恢复调度。")
            }
            Locale::ZhTw => {
                format!("模型或平台額度冷卻中，預計約 {remain_mins} 分鐘後自動恢復排程。")
            }
            _ => format!(
                "Quota or rate-limit cooldown active. Scheduling resumes in about {remain_mins}m."
            ),
        };
        (
            ForgeStatusTone::Warning,
            locale.text("Rate Limited", "冷却中", "冷卻中").to_string(),
            Some(msg),
        )
    } else if escalated_workflow_count > 0 {
        let msg = match locale {
            Locale::ZhCn => {
                format!("{escalated_workflow_count} 条工作流达到重试上限，已升级为人工介入。")
            }
            Locale::ZhTw => {
                format!("{escalated_workflow_count} 條工作流達到重試上限，已升級為人工介入。")
            }
            _ => format!(
                "{escalated_workflow_count} workflow(s) hit retry limits and escalated for owner review."
            ),
        };
        (
            ForgeStatusTone::Warning,
            locale.text("Escalated", "需介入", "需介入").to_string(),
            Some(msg),
        )
    } else {
        (status.status_tone, status.status_label.clone(), None)
    };

    StewardHealthSummary {
        active_worker_count,
        max_concurrent_workers,
        worker_occupancy_label,
        worker_at_capacity,
        active_workflow_count,
        escalated_workflow_count,
        ready_to_merge_count,
        pending_approval_count,
        consecutive_failures,
        circuit_breaker_tripped,
        rate_limited_until_ms,
        today_tokens_used,
        today_failed_count,
        today_waiting_approval_count,
        effective_tone,
        effective_status_label,
        alert_message,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{BotId, ForgeKind, ForgeRepoRef, RepoActorTrust, WorkspaceId};

    #[test]
    fn visible_tabs_respect_platform_capabilities() {
        let gh = visible_repo_hub_tabs(&ForgeCapabilities::github());
        assert_eq!(
            gh.iter().map(|t| t.tab).collect::<Vec<_>>(),
            vec![
                RepoHubTab::Issues,
                RepoHubTab::ChangeRequests,
                RepoHubTab::CiRuns,
                RepoHubTab::Projects,
                RepoHubTab::Releases,
                RepoHubTab::Automation,
            ]
        );
        assert_eq!(gh[0].label, "Issues");
        assert_eq!(gh[1].label, "Pull Requests");
        assert_eq!(gh[2].label, "Actions");
        assert!(gh.iter().any(|t| t.tab == RepoHubTab::Projects));
        assert!(gh.iter().any(|t| t.tab == RepoHubTab::Automation));

        let gh_ws =
            visible_repo_hub_tabs_for_workspace(&ForgeCapabilities::github(), true, true, false);
        assert_eq!(
            gh_ws.iter().map(|t| t.tab).collect::<Vec<_>>(),
            vec![
                RepoHubTab::Issues,
                RepoHubTab::ChangeRequests,
                RepoHubTab::CiRuns,
                RepoHubTab::Projects,
                RepoHubTab::Branches,
                RepoHubTab::Releases,
                RepoHubTab::Automation,
            ]
        );

        let gl = visible_repo_hub_tabs(&ForgeCapabilities::gitlab());
        assert_eq!(
            gl.iter().map(|t| t.tab).collect::<Vec<_>>(),
            vec![
                RepoHubTab::Issues,
                RepoHubTab::ChangeRequests,
                RepoHubTab::CiRuns,
                RepoHubTab::Releases,
                RepoHubTab::Automation,
            ]
        );
        assert_eq!(gl[1].label, "Merge Requests");
        assert_eq!(gl[2].label, "Pipelines");
        assert!(!gl.iter().any(|t| t.tab == RepoHubTab::Projects));
        assert!(gl.iter().any(|t| t.tab == RepoHubTab::Automation));
    }

    #[test]
    fn steward_policy_presets_roundtrip_and_detect_custom() {
        for preset in StewardPolicyPreset::ALL {
            let policy = preset.to_policy();
            assert_eq!(
                StewardPolicyPreset::infer_from_policy(&policy),
                Some(preset)
            );
        }

        let mut custom = StewardPolicyPreset::Balanced.to_policy();
        StewardPolicyRuleKey::PrMergeWhenGreen.set_mode(&mut custom, AutomationRuleMode::Auto);
        assert_eq!(
            StewardPolicyRuleKey::PrMergeWhenGreen.mode(&custom),
            AutomationRuleMode::Auto
        );
        assert_eq!(StewardPolicyPreset::infer_from_policy(&custom), None);
    }

    #[test]
    fn steward_status_projection_computes_today_metrics_and_budget() {
        let now_ms = 1_700_000_000_000_i64;
        let repo = ForgeRepoRef {
            kind: ForgeKind::GitHub,
            host: "github.com".to_string(),
            owner: "vibex-ai".to_string(),
            name: "vibex".to_string(),
            remote_name: "origin".to_string(),
        };
        let binding = RepoStewardBinding {
            repo_key: repo.repo_key(),
            repo: repo.clone(),
            primary_project_id: None,
            primary_workspace_id: None,
            account_login: Some("owner".to_string()),
            auth_identity: vibex_core::StewardAuthIdentity::InheritedCli,
            bot_id: BotId::parse("bot_steward").unwrap(),
            enabled: true,
            policy: StewardPolicyPreset::Balanced.to_policy(),
            poll_interval_secs: 120,
            daily_budget_micro_usd: Some(10_000_000),
            max_concurrent_workers: 2,
            webhook_secret_ref: None,
            created_at_ms: now_ms - 10_000,
            updated_at_ms: now_ms - 5_000,
        };
        let runs = vec![
            ForgeAutomationRun {
                id: "r1".to_string(),
                repo_key: repo.repo_key(),
                bot_id: BotId::parse("bot_steward").unwrap(),
                event_kind: "pr_opened_or_ready".to_string(),
                entity_kind: "pr".to_string(),
                entity_ref: "#42".to_string(),
                dedup_digest: "d1".to_string(),
                actor_login: Some("alice".to_string()),
                actor_trust: RepoActorTrust::Owner,
                policy_decision: ForgeAutomationPolicyDecision::Auto,
                status: ForgeAutomationRunStatus::Done,
                summary: Some("Reviewed PR".to_string()),
                linked_bot_item_id: None,
                linked_session_id: None,
                linked_offer_id: None,
                tokens_used: 12_000,
                estimated_cost_micro_usd: 1_840_000,
                created_at_ms: now_ms - 3_600_000,
                updated_at_ms: now_ms - 3_500_000,
            },
            ForgeAutomationRun {
                id: "r_old".to_string(),
                repo_key: repo.repo_key(),
                bot_id: BotId::parse("bot_steward").unwrap(),
                event_kind: "issue_opened".to_string(),
                entity_kind: "issue".to_string(),
                entity_ref: "#10".to_string(),
                dedup_digest: "d0".to_string(),
                actor_login: Some("bob".to_string()),
                actor_trust: RepoActorTrust::External,
                policy_decision: ForgeAutomationPolicyDecision::Ask,
                status: ForgeAutomationRunStatus::Done,
                summary: None,
                linked_bot_item_id: None,
                linked_session_id: None,
                linked_offer_id: None,
                tokens_used: 5_000,
                estimated_cost_micro_usd: 500_000,
                created_at_ms: now_ms - DAY_MS - 1_000,
                updated_at_ms: now_ms - DAY_MS - 1_000,
            },
        ];

        let summary =
            project_steward_status(Some(&binding), Some("Steward"), &runs, now_ms, Locale::En);
        assert!(summary.bound);
        assert!(summary.enabled);
        assert!(summary.remote_only);
        assert_eq!(summary.bot_name.as_deref(), Some("Steward"));
        assert_eq!(summary.today_run_count, 1);
        assert_eq!(summary.today_spend_micro_usd, 1_840_000);
        assert_eq!(summary.budget_ratio_pct, Some(18));
        assert_eq!(summary.budget_label, "$1.84 / $10");
        assert_eq!(summary.capsule_metric, "1 runs · $1.84/$10");
        assert_eq!(
            parse_automation_entity_target("pr", "#42"),
            (Some(42), None)
        );
        assert_eq!(
            parse_automation_entity_target("issue", "18"),
            (None, Some(18))
        );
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

    #[test]
    fn pr_handoff_prompts_enforce_review_conflict_and_readonly_rules() {
        let repo = ForgeRepoRef {
            kind: ForgeKind::GitHub,
            host: "github.com".to_string(),
            owner: "vibex-ai".to_string(),
            name: "vibex".to_string(),
            remote_name: "origin".to_string(),
        };
        let pr = ChangeRequestSummary {
            repo,
            number: 88,
            title: "feat: deep review engine".to_string(),
            state: ChangeRequestState::Open,
            author_login: "dev".to_string(),
            head_ref: "feat/m4-review".to_string(),
            head_sha: "deadbeef".to_string(),
            base_ref: "main".to_string(),
            is_cross_repository: false,
            review_decision: Some("CHANGES_REQUESTED".to_string()),
            check_rollup: CheckRollupState::Passing,
            checks_passed: 3,
            checks_total: 3,
            mergeable: Some("CONFLICTING".to_string()),
            comment_count: 2,
            unresolved_thread_count: 1,
            additions: 42,
            deletions: 7,
            changed_files: 3,
            html_url: "https://github.com/vibex-ai/vibex/pull/88".to_string(),
            updated_at_ms: 1,
            linked_session_ids: Vec::new(),
            linked_bot_item_ids: Vec::new(),
            linked_issue_numbers: Vec::new(),
        };

        let threads = vec![
            ForgeReviewThread {
                id: "thread-open".to_string(),
                path: "crates/desktop-runtime/src/forge_review.rs".to_string(),
                line: Some(120),
                side: Some("RIGHT".to_string()),
                is_resolved: false,
                is_outdated: false,
                comments: vec![vibex_core::ForgeComment {
                    id: "c1".to_string(),
                    author_login: "maintainer".to_string(),
                    body: "Guard against empty diff patches.".to_string(),
                    html_url: String::new(),
                    created_at_ms: 1,
                    updated_at_ms: 1,
                    op_marker: None,
                }],
            },
            ForgeReviewThread {
                id: "thread-done".to_string(),
                path: "README.md".to_string(),
                line: Some(5),
                side: None,
                is_resolved: true,
                is_outdated: false,
                comments: vec![vibex_core::ForgeComment {
                    id: "c2".to_string(),
                    author_login: "bot".to_string(),
                    body: "Already fixed.".to_string(),
                    html_url: String::new(),
                    created_at_ms: 1,
                    updated_at_ms: 1,
                    op_marker: None,
                }],
            },
        ];

        let review_prompt = build_address_review_prompt(&pr, &threads);
        assert!(review_prompt.contains("thread-open"));
        assert!(review_prompt.contains("Guard against empty diff patches."));
        assert!(!review_prompt.contains("thread-done"));
        assert!(review_prompt.contains("never force-push"));

        let conflict_prompt = build_resolve_conflicts_prompt(&pr);
        assert!(conflict_prompt.contains("git merge origin/main"));
        assert!(conflict_prompt.contains("NEVER rewrite shared PR history"));
        assert!(conflict_prompt.contains("git push --force"));

        let deep_prompt = build_deep_review_prompt(&pr);
        assert!(deep_prompt.contains("read-only"));
        assert!(deep_prompt.contains("NEVER submit a GitHub `APPROVE`"));
    }

    #[test]
    fn steward_health_and_offer_projections_cover_occupancy_circuit_breaker_and_filtering() {
        let now_ms = 1_700_000_000_000_i64;
        let repo = ForgeRepoRef {
            kind: ForgeKind::GitHub,
            host: "github.com".to_string(),
            owner: "vibex-ai".to_string(),
            name: "vibex".to_string(),
            remote_name: "origin".to_string(),
        };
        let repo_key = repo.repo_key();
        let bot_id = BotId::parse("bot_steward").unwrap();
        let binding = RepoStewardBinding {
            repo_key: repo_key.clone(),
            repo: repo.clone(),
            primary_project_id: None,
            primary_workspace_id: None,
            account_login: Some("owner".to_string()),
            auth_identity: vibex_core::StewardAuthIdentity::InheritedCli,
            bot_id: bot_id.clone(),
            enabled: true,
            policy: StewardPolicyPreset::Balanced.to_policy(),
            poll_interval_secs: 120,
            daily_budget_micro_usd: Some(10_000_000),
            max_concurrent_workers: 2,
            webhook_secret_ref: None,
            created_at_ms: now_ms - 10_000,
            updated_at_ms: now_ms - 5_000,
        };
        let mk_run = |id: &str, status: ForgeAutomationRunStatus, tokens: u64| ForgeAutomationRun {
            id: id.to_string(),
            repo_key: repo_key.clone(),
            bot_id: bot_id.clone(),
            event_kind: "ci_flake_detected".to_string(),
            entity_kind: "pr".to_string(),
            entity_ref: "#88".to_string(),
            dedup_digest: id.to_string(),
            actor_login: Some("ci".to_string()),
            actor_trust: RepoActorTrust::TrustedBot,
            policy_decision: ForgeAutomationPolicyDecision::Auto,
            status,
            summary: Some("Flake retry".to_string()),
            linked_bot_item_id: None,
            linked_session_id: None,
            linked_offer_id: None,
            tokens_used: tokens,
            estimated_cost_micro_usd: 250_000,
            created_at_ms: now_ms - 60_000,
            updated_at_ms: now_ms - 30_000,
        };
        let runs = vec![
            mk_run("f1", ForgeAutomationRunStatus::Failed, 4_000),
            mk_run("f2", ForgeAutomationRunStatus::Failed, 5_000),
            mk_run("f3", ForgeAutomationRunStatus::Failed, 6_000),
            mk_run("d1", ForgeAutomationRunStatus::Done, 3_000),
        ];
        let workflows = vec![
            ForgeStewardWorkflow {
                id: "wf-1".to_string(),
                repo_key: repo_key.clone(),
                bot_id: bot_id.clone(),
                issue_number: Some(42),
                pr_number: Some(88),
                branch_name: Some("steward/issue-42".to_string()),
                head_sha: Some("deadbeef".to_string()),
                worker_session_id: None,
                worktree_path: None,
                bot_item_id: None,
                stage: StewardWorkflowStage::CiTriage,
                ci_retry_count: 1,
                review_retry_count: 0,
                conflict_retry_count: 0,
                last_feedback_digest: None,
                approval_offer_id: None,
                last_summary: Some("Fixing lint failure".to_string()),
                created_at_ms: now_ms - 10_000,
                updated_at_ms: now_ms - 1_000,
            },
            ForgeStewardWorkflow {
                id: "wf-2".to_string(),
                repo_key: repo_key.clone(),
                bot_id: bot_id.clone(),
                issue_number: Some(43),
                pr_number: Some(89),
                branch_name: Some("steward/issue-43".to_string()),
                head_sha: Some("cafebabe".to_string()),
                worker_session_id: None,
                worktree_path: None,
                bot_item_id: None,
                stage: StewardWorkflowStage::Escalated,
                ci_retry_count: 2,
                review_retry_count: 0,
                conflict_retry_count: 0,
                last_feedback_digest: None,
                approval_offer_id: None,
                last_summary: Some("Hit CI retry limit".to_string()),
                created_at_ms: now_ms - 20_000,
                updated_at_ms: now_ms - 2_000,
            },
        ];

        let status =
            project_steward_status(Some(&binding), Some("Steward"), &runs, now_ms, Locale::En);
        let health = project_steward_health(
            &status,
            Some(&binding),
            &workflows,
            &runs,
            2,
            1,
            None,
            now_ms,
            Locale::En,
        );
        assert_eq!(health.active_worker_count, 2);
        assert_eq!(health.worker_occupancy_label, "2 / 2");
        assert!(health.worker_at_capacity);
        assert_eq!(health.active_workflow_count, 2);
        assert_eq!(health.escalated_workflow_count, 1);
        assert_eq!(health.consecutive_failures, 3);
        assert!(health.circuit_breaker_tripped);
        assert_eq!(health.effective_tone, ForgeStatusTone::Danger);
        assert_eq!(health.today_tokens_used, 18_000);
        assert_eq!(health.today_failed_count, 3);
        assert!(
            health
                .alert_message
                .as_deref()
                .unwrap_or("")
                .contains("3 consecutive")
        );

        assert!(StewardActivityFilter::Failed.matches(&runs[0]));
        assert!(!StewardActivityFilter::Done.matches(&runs[0]));
        assert!(StewardActivityFilter::Done.matches(&runs[3]));

        assert!(
            steward_workflow_sort_rank(StewardWorkflowStage::Escalated)
                < steward_workflow_sort_rank(StewardWorkflowStage::ReadyToMerge)
        );
        assert_eq!(
            steward_workflow_stage_step(StewardWorkflowStage::ReadyToMerge),
            5
        );
        assert_eq!(steward_workflow_stage_step(StewardWorkflowStage::Merged), 6);

        let cards = vec![
            BotOfferCard {
                offer_id: format!("forge_approve_pr_merge:{repo_key}#88:deadbeef"),
                kind: "forge_approve_pr_merge".to_string(),
                title: "Approve merge for PR #88".to_string(),
                description: "All checks green".to_string(),
                action_label: "Approve & Merge".to_string(),
                payload: serde_json::json!({
                    "repoKey": repo_key,
                    "prNumber": 88,
                    "expectedHeadSha": "deadbeef"
                }),
                accepted: false,
                dismissed: false,
                created_at_ms: 0,
                session_id: None,
            },
            BotOfferCard {
                offer_id: "forge_approve_pr_merge:github.com/other/repo#1:abc".to_string(),
                kind: "forge_approve_pr_merge".to_string(),
                title: "Other repo".to_string(),
                description: "Ignore".to_string(),
                action_label: "Merge".to_string(),
                payload: serde_json::json!({ "repoKey": "github.com/other/repo", "prNumber": 1 }),
                accepted: false,
                dismissed: false,
                created_at_ms: 0,
                session_id: None,
            },
            BotOfferCard {
                offer_id: format!("forge_rerun_ci_flake:{repo_key}:run:999"),
                kind: "forge_rerun_ci_flake".to_string(),
                title: "Already accepted".to_string(),
                description: "Done".to_string(),
                action_label: "Rerun".to_string(),
                payload: serde_json::json!({ "repoKey": repo_key }),
                accepted: true,
                dismissed: false,
                created_at_ms: 0,
                session_id: None,
            },
            BotOfferCard {
                offer_id: format!("forge_investigate_ci:{repo_key}:run:1000"),
                kind: "forge_investigate_ci".to_string(),
                title: "Already dismissed".to_string(),
                description: "Dismissed by user".to_string(),
                action_label: "Investigate".to_string(),
                payload: serde_json::json!({ "repoKey": repo_key }),
                accepted: false,
                dismissed: true,
                created_at_ms: 0,
                session_id: None,
            },
        ];
        let extracted = extract_repo_steward_pending_offers(&bot_id, &repo_key, &cards);
        assert_eq!(extracted.len(), 1);
        assert_eq!(extracted[0].linked_pr, Some(88));
        assert_eq!(extracted[0].head_sha.as_deref(), Some("deadbeef"));
    }

    #[test]
    fn m6_ci_offer_and_event_labels_map_cleanly() {
        assert_eq!(
            steward_offer_kind_label("forge_cancel_ci_run", Locale::En),
            "Cancel Stuck CI"
        );
        assert_eq!(
            steward_offer_kind_tone("forge_cancel_ci_run"),
            ForgeStatusTone::Warning
        );
        assert_eq!(
            steward_offer_kind_label("forge_ci_permission_escalation", Locale::ZhCn),
            "CI 权限/配额告警"
        );
        assert_eq!(
            steward_offer_kind_tone("forge_ci_permission_escalation"),
            ForgeStatusTone::Danger
        );
        assert_eq!(
            automation_event_kind_label("ci_flake_rerun", Locale::En),
            "Flaky CI rerun"
        );
        assert_eq!(
            automation_event_kind_label("ci_run_stuck", Locale::ZhCn),
            "CI 运行卡死"
        );
    }

    #[test]
    fn contributor_preset_and_watch_scope_projection_behave_safely() {
        let mut policy = StewardPolicyPreset::Contributor.to_policy();
        assert_eq!(policy.watch_scope, StewardWatchScope::AuthoredByMe);
        assert_eq!(policy.issue_triage_and_label, AutomationRuleMode::Off);
        assert_eq!(policy.issue_implement_mode, AutomationRuleMode::Off);
        assert_eq!(policy.pr_ai_review, AutomationRuleMode::Off);
        assert_eq!(policy.ci_watch_default_branch, AutomationRuleMode::Off);
        assert!(!policy.emoji_progress_reactions);
        assert_eq!(
            StewardPolicyPreset::infer_from_policy(&policy),
            Some(StewardPolicyPreset::Contributor)
        );

        // Remote-only downgrade must preserve Off rules rather than re-enabling them.
        policy.downgrade_to_remote_only();
        assert_eq!(policy.issue_implement_mode, AutomationRuleMode::Off);
        assert_eq!(policy.pr_resolve_conflicts, AutomationRuleMode::DraftOrAsk);

        // Switching scope to Repository no longer matches Contributor preset.
        let mut custom = StewardPolicyPreset::Contributor.to_policy();
        custom.watch_scope = StewardWatchScope::Repository;
        assert_eq!(StewardPolicyPreset::infer_from_policy(&custom), None);

        // Missing login under Contributor scope surfaces a warning alert.
        let binding = RepoStewardBinding {
            repo_key: "github.com/upstream/repo".to_string(),
            repo: ForgeRepoRef {
                kind: vibex_core::ForgeKind::GitHub,
                host: "github.com".to_string(),
                owner: "upstream".to_string(),
                name: "repo".to_string(),
                remote_name: "origin".to_string(),
            },
            primary_project_id: None,
            primary_workspace_id: None,
            account_login: None,
            auth_identity: vibex_core::StewardAuthIdentity::InheritedCli,
            bot_id: BotId::new(),
            enabled: true,
            policy: StewardPolicyPreset::Contributor.to_policy(),
            poll_interval_secs: 120,
            daily_budget_micro_usd: None,
            max_concurrent_workers: 2,
            webhook_secret_ref: None,
            created_at_ms: 0,
            updated_at_ms: 0,
        };
        let status = project_steward_status(Some(&binding), Some("Steward"), &[], 1000, Locale::En);
        let health = project_steward_health(
            &status,
            Some(&binding),
            &[],
            &[],
            0,
            0,
            None,
            1000,
            Locale::En,
        );
        assert_eq!(health.effective_tone, ForgeStatusTone::Warning);
        assert!(health.alert_message.is_some());
    }

    #[test]
    fn commit_ref_badges_prioritize_head_fold_matching_remotes_and_count_overflow() {
        let decorations = vec![
            GitRefDecoration {
                name: "v1.0.0".to_string(),
                kind: GitRefKind::Tag,
                remote: None,
                is_head: false,
            },
            GitRefDecoration {
                name: "origin/main".to_string(),
                kind: GitRefKind::RemoteBranch,
                remote: Some("origin".to_string()),
                is_head: false,
            },
            GitRefDecoration {
                name: "main".to_string(),
                kind: GitRefKind::LocalBranch,
                remote: None,
                is_head: true,
            },
            GitRefDecoration {
                name: "origin/release".to_string(),
                kind: GitRefKind::RemoteBranch,
                remote: Some("origin".to_string()),
                is_head: false,
            },
            GitRefDecoration {
                name: "feat/alpha".to_string(),
                kind: GitRefKind::LocalBranch,
                remote: None,
                is_head: false,
            },
        ];

        let (visible, overflow) = project_commit_ref_badges(&decorations, &[], 3);
        assert_eq!(visible.len(), 3);
        assert_eq!(overflow, 1);
        assert_eq!(visible[0].label, "main");
        assert!(visible[0].is_head);
        assert_eq!(visible[0].kind, CommitRefBadgeKind::Head);
        assert_eq!(visible[0].folded_remotes, vec!["origin"]);
        assert_eq!(visible[1].label, "feat/alpha");
        assert_eq!(visible[1].kind, CommitRefBadgeKind::LocalBranch);
        assert_eq!(visible[2].label, "origin/release");
        assert_eq!(visible[2].kind, CommitRefBadgeKind::RemoteBranch);

        // Local-only Git repo exposes Branches tab cleanly without remote forge tabs.
        let local_tabs =
            visible_repo_hub_tabs_for_workspace(&ForgeCapabilities::github(), false, true, false);
        assert_eq!(local_tabs.len(), 1);
        assert_eq!(local_tabs[0].tab, RepoHubTab::Branches);
    }

    #[allow(clippy::too_many_arguments)]
    fn make_workspace_summary(
        project_id: &str,
        project_name: &str,
        project_root: &str,
        workspace_id: &str,
        workspace_root: &str,
        mode: WorkspaceMode,
        updated_at_ms: i64,
        git_branch: Option<&str>,
    ) -> WorkspaceSummary {
        let pid = ProjectId::parse(project_id).expect("valid project id");
        let wid = WorkspaceId::parse(workspace_id).expect("valid workspace id");
        WorkspaceSummary {
            project: vibex_core::ProjectRecord {
                id: pid.clone(),
                name: project_name.to_string(),
                root_path: project_root.to_string(),
                created_at_ms: 100,
                updated_at_ms,
            },
            workspace: vibex_core::WorkspaceRecord {
                id: wid,
                project_id: pid,
                root_path: workspace_root.to_string(),
                mode,
                created_at_ms: 100,
                updated_at_ms,
            },
            git_branch: git_branch.map(str::to_string),
        }
    }

    #[test]
    fn canonical_project_workspaces_prefers_current_checkout_and_maps_worktrees() {
        let main_ws = make_workspace_summary(
            "project_vibex",
            "vibex",
            "/code/vibex",
            "workspace_main",
            "/code/vibex",
            WorkspaceMode::CurrentCheckout,
            1_000,
            Some("main"),
        );
        let wt_newer = make_workspace_summary(
            "project_vibex",
            "vibex",
            "/code/vibex",
            "workspace_wt_1",
            "/home/user/.vibex/worktrees/project_vibex/wt-1",
            WorkspaceMode::VibexWorktree,
            9_000,
            Some("feat/new"),
        );
        let wt_stale = make_workspace_summary(
            "project_vibex",
            "vibex",
            "/code/vibex",
            "workspace_wt_2",
            "/home/user/.vibex/worktrees/project_vibex/wt-2",
            WorkspaceMode::VibexWorktree,
            5_000,
            None,
        );

        let result = select_canonical_project_workspaces(&[wt_newer, wt_stale, main_ws]);
        assert_eq!(result.workspaces.len(), 1);
        assert_eq!(result.workspaces[0].workspace.id.as_str(), "workspace_main");
        assert_eq!(
            result
                .resolve_canonical_id(&WorkspaceId::parse("workspace_wt_1").unwrap())
                .map(WorkspaceId::as_str),
            Some("workspace_main")
        );
        assert_eq!(
            result
                .resolve_canonical_id(&WorkspaceId::parse("workspace_wt_2").unwrap())
                .map(WorkspaceId::as_str),
            Some("workspace_main")
        );
        assert!(result.contains_workspace(&WorkspaceId::parse("workspace_wt_1").unwrap()));
        assert!(!result.contains_workspace(&WorkspaceId::parse("workspace_missing").unwrap()));
    }

    #[test]
    fn canonical_project_workspaces_filters_temporary_and_bot_home_paths() {
        let valid = make_workspace_summary(
            "project_ok",
            "alpha",
            "/work/alpha",
            "workspace_ok",
            "/work/alpha",
            WorkspaceMode::CurrentCheckout,
            1_000,
            Some("main"),
        );
        let temp_unix = make_workspace_summary(
            "project_temp_1",
            "sessions",
            "/tmp/vibex/sessions",
            "workspace_temp_1",
            "/tmp/vibex/sessions",
            WorkspaceMode::CurrentCheckout,
            5_000,
            None,
        );
        let temp_remote = make_workspace_summary(
            "project_temp_2",
            "sessions",
            "/var/lib/vibex/tmp/vibex/sessions",
            "workspace_temp_2",
            "/var/lib/vibex/tmp/vibex/sessions",
            WorkspaceMode::CurrentCheckout,
            5_000,
            None,
        );
        let temp_win = make_workspace_summary(
            "project_temp_win",
            "sessions",
            r"C:\Users\alice\AppData\Local\Temp\vibex\sessions",
            "workspace_temp_win",
            r"C:\Users\alice\AppData\Local\Temp\vibex\sessions",
            WorkspaceMode::CurrentCheckout,
            5_000,
            None,
        );
        let temp_win_trailing = make_workspace_summary(
            "project_temp_win_trailing",
            "sessions",
            r"C:\Users\alice\AppData\Local\Temp\Vibex\Sessions\",
            "workspace_temp_win_trailing",
            r"C:\Users\alice\AppData\Local\Temp\Vibex\Sessions\",
            WorkspaceMode::CurrentCheckout,
            5_000,
            None,
        );
        let non_temp_sessions = make_workspace_summary(
            "project_real_sessions",
            "sessions",
            r"C:\Users\alice\projects\sessions",
            "workspace_real_sessions",
            r"C:\Users\alice\projects\sessions",
            WorkspaceMode::CurrentCheckout,
            1_000,
            Some("main"),
        );
        let bot_home_ws = make_workspace_summary(
            "project_bot_1",
            "steward",
            "/work/steward",
            "workspace_bot_1",
            "/home/user/.vibex/bots/steward/home",
            WorkspaceMode::CurrentCheckout,
            5_000,
            Some("main"),
        );
        let bot_home_proj = make_workspace_summary(
            "project_bot_2",
            "helper",
            r"C:\Users\alice\.vibex\desktop-stable\bots\helper\home",
            "workspace_bot_2",
            r"C:\Users\alice\.vibex\desktop-stable\worktrees\project_bot_2\wt",
            WorkspaceMode::VibexWorktree,
            5_000,
            Some("main"),
        );

        let result = select_canonical_project_workspaces(&[
            temp_unix,
            temp_remote,
            temp_win,
            temp_win_trailing,
            bot_home_ws,
            bot_home_proj,
            non_temp_sessions,
            valid,
        ]);
        let ids: Vec<&str> = result
            .workspaces
            .iter()
            .map(|w| w.workspace.id.as_str())
            .collect();
        assert_eq!(ids, vec!["workspace_ok", "workspace_real_sessions"]);
        assert!(!result.contains_workspace(&WorkspaceId::parse("workspace_temp_1").unwrap()));
        assert!(!result.contains_workspace(&WorkspaceId::parse("workspace_temp_win").unwrap()));
        assert!(
            !result.contains_workspace(&WorkspaceId::parse("workspace_temp_win_trailing").unwrap())
        );
        assert!(!result.contains_workspace(&WorkspaceId::parse("workspace_bot_1").unwrap()));
        assert!(!result.contains_workspace(&WorkspaceId::parse("workspace_bot_2").unwrap()));
    }

    #[test]
    fn canonical_project_workspaces_falls_back_cleanly_for_worktree_only_projects_and_tie_breaks() {
        // Worktree-only project: prefers branch + recent update, then deterministic id.
        let wt_no_branch = make_workspace_summary(
            "project_wt_only",
            "worktree-only",
            "/repos/wt-only",
            "workspace_wt_a",
            "/home/u/.vibex/worktrees/project_wt_only/a",
            WorkspaceMode::VibexWorktree,
            9_000,
            None,
        );
        let wt_older_branch = make_workspace_summary(
            "project_wt_only",
            "worktree-only",
            "/repos/wt-only",
            "workspace_wt_b",
            "/home/u/.vibex/worktrees/project_wt_only/b",
            WorkspaceMode::VibexWorktree,
            2_000,
            Some("feat/old"),
        );
        let wt_newer_branch_z = make_workspace_summary(
            "project_wt_only",
            "worktree-only",
            "/repos/wt-only",
            "workspace_wt_z",
            "/home/u/.vibex/worktrees/project_wt_only/z",
            WorkspaceMode::VibexWorktree,
            4_000,
            Some("feat/new"),
        );
        let wt_newer_branch_c = make_workspace_summary(
            "project_wt_only",
            "worktree-only",
            "/repos/wt-only",
            "workspace_wt_c",
            "/home/u/.vibex/worktrees/project_wt_only/c",
            WorkspaceMode::VibexWorktree,
            4_000,
            Some("feat/new"),
        );

        // Two CurrentCheckout rows: normalized root_path matching project.root_path wins
        // even when updated_at_ms is older, including mixed-case Windows drive letters.
        let primary_mismatch = make_workspace_summary(
            "project_root_tie",
            "root-tie",
            r"C:\code\repo",
            "workspace_root_other",
            r"C:\code\repo-copy",
            WorkspaceMode::CurrentCheckout,
            9_999,
            Some("main"),
        );
        let primary_normalized_match = make_workspace_summary(
            "project_root_tie",
            "root-tie",
            r"C:\code\repo",
            "workspace_root_exact",
            "c:/Code/Repo/",
            WorkspaceMode::CurrentCheckout,
            1_000,
            None,
        );

        assert!(paths_match_normalized(r"C:\code\repo", "c:/code/repo"));
        assert!(paths_match_normalized(r"c:\Code\Repo\", "C:/code/repo"));
        assert!(!paths_match_normalized("/Code/Repo", "/code/repo"));

        let result_a = select_canonical_project_workspaces(&[
            wt_no_branch.clone(),
            wt_older_branch.clone(),
            wt_newer_branch_z.clone(),
            wt_newer_branch_c.clone(),
            primary_mismatch.clone(),
            primary_normalized_match.clone(),
        ]);
        let result_b = select_canonical_project_workspaces(&[
            primary_normalized_match,
            primary_mismatch,
            wt_newer_branch_c,
            wt_newer_branch_z,
            wt_older_branch,
            wt_no_branch,
        ]);

        // Input order must never change selection or ordering.
        assert_eq!(result_a, result_b);
        assert_eq!(result_a.workspaces.len(), 2);
        assert_eq!(result_a.workspaces[0].project.name, "root-tie");
        assert_eq!(
            result_a.workspaces[0].workspace.id.as_str(),
            "workspace_root_exact"
        );
        assert_eq!(result_a.workspaces[1].project.name, "worktree-only");
        assert_eq!(
            result_a.workspaces[1].workspace.id.as_str(),
            "workspace_wt_c"
        );
        assert_eq!(
            result_a
                .resolve_canonical_id(&WorkspaceId::parse("workspace_wt_a").unwrap())
                .map(WorkspaceId::as_str),
            Some("workspace_wt_c")
        );
    }

    #[test]
    fn canonical_project_workspaces_sorts_case_insensitively_and_deterministically() {
        let proj_zeta = make_workspace_summary(
            "project_zeta",
            "Zeta",
            "/code/zeta",
            "workspace_zeta",
            "/code/zeta",
            WorkspaceMode::CurrentCheckout,
            1_000,
            Some("main"),
        );
        let proj_alpha = make_workspace_summary(
            "project_alpha",
            "alpha",
            "/code/alpha",
            "workspace_alpha",
            "/code/alpha",
            WorkspaceMode::CurrentCheckout,
            1_000,
            Some("main"),
        );
        let proj_beta_wt = make_workspace_summary(
            "project_beta_wt",
            "Beta",
            "/code/beta-wt",
            "workspace_beta_wt",
            "/home/u/.vibex/worktrees/project_beta_wt/1",
            WorkspaceMode::VibexWorktree,
            1_000,
            Some("feat/x"),
        );
        let proj_beta_main = make_workspace_summary(
            "project_beta_main",
            "Beta",
            "/code/beta-main",
            "workspace_beta_main",
            "/code/beta-main",
            WorkspaceMode::CurrentCheckout,
            1_000,
            Some("main"),
        );

        let result = select_canonical_project_workspaces(&[
            proj_zeta,
            proj_beta_wt,
            proj_alpha,
            proj_beta_main,
        ]);
        let ordered_ids: Vec<&str> = result
            .workspaces
            .iter()
            .map(|w| w.workspace.id.as_str())
            .collect();
        assert_eq!(
            ordered_ids,
            vec![
                "workspace_alpha",
                "workspace_beta_main",
                "workspace_beta_wt",
                "workspace_zeta"
            ]
        );
    }

    #[test]
    fn find_repo_steward_binding_matches_mixed_case_repo_key_and_preserves_github_app_identity() {
        let remote_repo = ForgeRepoRef {
            kind: vibex_core::ForgeKind::GitHub,
            host: "github.com".to_string(),
            owner: "PeatBoy".to_string(),
            name: "Vibex-Demo".to_string(),
            remote_name: "origin".to_string(),
        };
        let app_identity = vibex_core::StewardAuthIdentity::GitHubApp {
            app_profile_id: "ghapp_1".to_string(),
            installation_id: 6389293,
            bot_login: "vibex-ai[bot]".to_string(),
            bot_user_id: Some(987654),
        };
        // SQLite persists `repo_key` lowercased via `normalize_repo_key`.
        let persisted = RepoStewardBinding {
            repo_key: remote_repo.repo_key().to_ascii_lowercase(),
            repo: remote_repo.clone(),
            primary_project_id: None,
            primary_workspace_id: None,
            account_login: Some("PeatBoy".to_string()),
            auth_identity: app_identity.clone(),
            bot_id: BotId::new(),
            enabled: true,
            policy: RepoAutomationPolicy::default(),
            poll_interval_secs: 120,
            daily_budget_micro_usd: None,
            max_concurrent_workers: 2,
            webhook_secret_ref: None,
            created_at_ms: 1_000,
            updated_at_ms: 2_000,
        };
        let bindings = vec![persisted];

        let matched = find_repo_steward_binding(&bindings, &remote_repo.repo_key())
            .expect("mixed-case ForgeRepoRef::repo_key() should match lowercased DB repo_key");
        assert_eq!(matched.auth_identity, app_identity);
        assert_eq!(matched.auth_identity.bot_login(), Some("vibex-ai[bot]"));

        assert!(
            find_repo_steward_binding(&bindings, "  github.com/PeatBoy/Vibex-Demo  ").is_some()
        );
        assert!(find_repo_steward_binding(&bindings, "").is_none());
        assert!(find_repo_steward_binding(&bindings, "   ").is_none());
        assert!(find_repo_steward_binding(&bindings, "github.com/PeatBoy/OtherRepo").is_none());
    }

    #[test]
    fn extract_repo_steward_pending_offers_matches_mixed_case_offer_id() {
        let bot_id = BotId::new();
        let card = BotOfferCard {
            offer_id: "forge_merge:github.com/peatboy/vibex-demo#42".to_string(),
            kind: "forge_merge_pr".to_string(),
            title: "Merge PR #42".to_string(),
            description: "All checks green".to_string(),
            action_label: "Merge".to_string(),
            payload: serde_json::json!({ "prNumber": 42 }),
            accepted: false,
            dismissed: false,
            created_at_ms: 0,
            session_id: None,
        };

        let extracted =
            extract_repo_steward_pending_offers(&bot_id, "github.com/PeatBoy/Vibex-Demo", &[card]);
        assert_eq!(extracted.len(), 1);
        assert_eq!(extracted[0].linked_pr, Some(42));
    }
}
