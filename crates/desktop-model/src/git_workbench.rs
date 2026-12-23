use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use vibex_core::{
    GitBlameResponse, GitBranchListResponse, GitChange, GitChangeKind, GitCommitDetail,
    GitHistoryAuthor, GitHistoryResponse, GitStashDetail, GitStashEntry, GitStatusSummary,
    GitWorktreeListResponse, WorkspaceId,
};

use crate::{
    PreparedDiffRow, UnifiedDiffFile, UnifiedDiffLineKind, VirtualDiffRows, parse_unified_diff,
};

pub const GIT_HISTORY_MAX_ROWS: usize = 10_000;
pub const GIT_CHANGE_MAX_ROWS: usize = 100_000;
pub const GIT_DIFF_CACHE_ITEM_LIMIT: usize = 32;
pub const GIT_DIFF_CACHE_ROW_LIMIT: usize = 200_000;
pub const GIT_DIFF_CACHE_BYTE_LIMIT: usize = 64 * 1024 * 1024;
pub const GIT_COMMIT_CACHE_ITEM_LIMIT: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GitQueryKind {
    Status,
    History,
    Diff,
    CommitDetail,
    Blame,
    Branches,
    Worktrees,
    Stashes,
    StashDetail,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitQueryTicket {
    pub workspace_id: WorkspaceId,
    pub workspace_generation: u64,
    pub revision_epoch: u64,
    pub query_generation: u64,
    pub kind: GitQueryKind,
    pub key: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GitWorkbenchMode {
    #[default]
    Changes,
    History,
    Stashes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitPathSelectionState {
    Checked,
    Unchecked,
    Indeterminate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitTreeRowKind {
    Directory,
    File,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitTreeSegment {
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitTreeRow {
    pub id: String,
    pub kind: GitTreeRowKind,
    pub path: String,
    pub segments: Vec<GitTreeSegment>,
    pub depth: usize,
    pub expanded: bool,
    pub change_index: Option<usize>,
}

#[derive(Debug, Clone, Default)]
struct GitTreeNode {
    name: String,
    path: String,
    change_index: Option<usize>,
    children: BTreeMap<String, GitTreeNode>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitSelectionKey {
    pub path: String,
    pub staged: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GitMutationKind {
    Stage,
    Unstage,
    Revert,
    Commit,
    Amend,
    Fetch,
    Pull,
    Push,
    MergeContinue,
    MergeAbort,
    RebaseContinue,
    RebaseAbort,
    BranchCreate,
    BranchCheckout,
    WorktreeCreate,
    WorktreeMerge,
    WorktreeDiscard,
    StashPush,
    StashApply,
    StashPop,
    StashDrop,
    StashClear,
    StashBranch,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitMutationScope {
    pub operation_id: String,
    pub kind: GitMutationKind,
    pub paths: Vec<String>,
    pub target: Option<String>,
    pub destructive: bool,
    pub confirmation_label: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitHistoryFilter {
    pub ref_name: Option<String>,
    #[serde(default)]
    pub all_branches: bool,
    pub author: Option<String>,
    pub query: Option<String>,
    pub authored_after_ms: Option<i64>,
    pub authored_before_ms: Option<i64>,
}

/// Presentation state of the Git panel that belongs to a workspace state
/// scope.
///
/// It holds what the panel is showing and what it has selected, not the loaded
/// status, history, or diffs: those are read for the workspace on screen and
/// stay shared by every scope looking at it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GitWorkbenchPresentation {
    pub mode: GitWorkbenchMode,
    pub history_filter: GitHistoryFilter,
    pub selected_changes: BTreeSet<GitSelectionKey>,
    pub expanded_change_directories: BTreeSet<String>,
    pub expanded_commit_directories: BTreeSet<String>,
    pub selected_commit_hash: Option<String>,
    pub expanded_stash_directories: BTreeSet<String>,
    pub selected_stash_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct GitDiffDocument {
    pub path: String,
    pub staged: bool,
    pub revision: String,
    pub truncated: bool,
    pub raw_diff: Arc<str>,
    pub files: Vec<UnifiedDiffFile>,
    pub rows: VirtualDiffRows,
}

impl GitDiffDocument {
    pub fn new(
        path: impl Into<String>,
        staged: bool,
        revision: impl Into<String>,
        diff: &str,
        truncated: bool,
    ) -> Self {
        let path = normalize_path(&path.into());
        let revision = revision.into();
        let raw_diff: Arc<str> = Arc::from(diff);
        let files = parse_unified_diff(diff);
        let rows = VirtualDiffRows::new(revision.clone(), &files);
        Self {
            path,
            staged,
            revision,
            truncated,
            raw_diff,
            files,
            rows,
        }
    }

    pub fn row_count(&self) -> usize {
        self.rows.len()
    }

    pub fn estimated_bytes(&self) -> usize {
        self.path
            .len()
            .saturating_add(self.revision.len())
            .saturating_add(self.raw_diff.len())
            .saturating_add(
                self.files
                    .iter()
                    .map(|file| {
                        file.header
                            .iter()
                            .map(String::len)
                            .sum::<usize>()
                            .saturating_add(
                                file.lines
                                    .iter()
                                    .map(|line| line.content.len())
                                    .sum::<usize>(),
                            )
                    })
                    .sum::<usize>(),
            )
            .saturating_add(self.rows.estimated_bytes())
    }
}

/// One visible row of a commit preview. `Split` is an aligned side-by-side
/// row: a side is absent when the hunk only changed the other one (a pure
/// addition or deletion).
#[derive(Debug, Clone, PartialEq, Eq)]
enum GitCommitPatchRowRef {
    FileHeader {
        file_index: usize,
    },
    Diff {
        row_index: usize,
    },
    Split {
        left: Option<usize>,
        right: Option<usize>,
    },
    Empty {
        file_index: usize,
    },
}

#[derive(Debug, Clone)]
pub enum GitCommitPatchRow {
    FileHeader {
        file_index: usize,
        path: String,
        original_path: Option<String>,
        additions: u32,
        deletions: u32,
        collapsed: bool,
    },
    Diff(PreparedDiffRow),
    SplitDiff {
        left: Option<PreparedDiffRow>,
        right: Option<PreparedDiffRow>,
    },
    Empty {
        file_index: usize,
        path: String,
    },
}

/// How one commit preview presents its patch. Both switches are presentation
/// state owned by the document so a tab keeps its layout across reloads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GitCommitViewOptions {
    pub split_view: bool,
    pub wrap_lines: bool,
}

impl Default for GitCommitViewOptions {
    fn default() -> Self {
        Self {
            split_view: false,
            wrap_lines: true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct GitCommitDocument {
    pub detail: GitCommitDetail,
    pub patch: Option<GitDiffDocument>,
    collapsed_files: BTreeSet<String>,
    view_options: GitCommitViewOptions,
    file_row_ranges: Vec<std::ops::Range<usize>>,
    visible_rows: Vec<GitCommitPatchRowRef>,
}

impl GitCommitDocument {
    fn new(
        detail: GitCommitDetail,
        collapsed_files: BTreeSet<String>,
        view_options: GitCommitViewOptions,
    ) -> Self {
        let patch = detail.patch.as_deref().map(|patch| {
            let content_hash = format!("sha256:{:x}", Sha256::digest(patch.as_bytes()));
            GitDiffDocument::new(
                format!("commit:{}", detail.summary.hash),
                true,
                format!("{}:{content_hash}", detail.summary.hash),
                patch,
                detail.patch_truncated,
            )
        });
        let mut document = Self {
            detail,
            patch,
            collapsed_files,
            view_options,
            file_row_ranges: Vec::new(),
            visible_rows: Vec::new(),
        };
        document.rebuild_visible_rows();
        document
    }

    pub fn view_options(&self) -> GitCommitViewOptions {
        self.view_options
    }

    /// Applies a presentation switch and rebuilds the visible projection only
    /// when it actually changed. Returns whether the document was rebuilt.
    pub fn set_view_options(&mut self, options: GitCommitViewOptions) -> bool {
        if self.view_options == options {
            return false;
        }
        let split_changed = self.view_options.split_view != options.split_view;
        self.view_options = options;
        if split_changed {
            self.rebuild_visible_rows();
        }
        true
    }

    pub fn all_files_collapsed(&self) -> bool {
        self.patch
            .as_ref()
            .is_some_and(|patch| !patch.files.is_empty())
            && patch_files_are_collapsed(self.patch.as_ref(), &self.collapsed_files)
    }

    pub fn set_all_files_collapsed(&mut self, collapsed: bool) -> bool {
        let Some(patch) = self.patch.as_ref() else {
            return false;
        };
        let next = if collapsed {
            patch
                .files
                .iter()
                .map(|file| file.display_path().to_string())
                .collect::<BTreeSet<_>>()
        } else {
            BTreeSet::new()
        };
        if self.collapsed_files == next {
            return false;
        }
        self.collapsed_files = next;
        self.rebuild_visible_rows();
        true
    }

    pub fn has_patch(&self) -> bool {
        self.patch.is_some()
    }

    pub fn row_count(&self) -> usize {
        self.visible_rows.len()
    }

    pub fn visible_window(&mut self, start: usize, length: usize) -> Vec<GitCommitPatchRow> {
        let start = start.min(self.visible_rows.len());
        let end = start.saturating_add(length).min(self.visible_rows.len());
        let refs = self.visible_rows[start..end].to_vec();
        refs.into_iter()
            .filter_map(|row| match row {
                GitCommitPatchRowRef::FileHeader { file_index } => {
                    let file = self.patch.as_ref()?.files.get(file_index)?;
                    let path = file.display_path().to_string();
                    let stat =
                        self.detail.files.iter().find(|candidate| {
                            normalize_path(&candidate.path) == normalize_path(&path)
                        });
                    let original_path =
                        stat.and_then(|stat| stat.original_path.clone())
                            .or_else(|| {
                                file.old_path
                                    .as_ref()
                                    .filter(|old_path| {
                                        normalize_path(old_path) != normalize_path(&path)
                                    })
                                    .cloned()
                            });
                    Some(GitCommitPatchRow::FileHeader {
                        file_index,
                        path: path.clone(),
                        original_path,
                        additions: stat.map(|stat| stat.additions).unwrap_or_default(),
                        deletions: stat.map(|stat| stat.deletions).unwrap_or_default(),
                        collapsed: self.collapsed_files.contains(&path),
                    })
                }
                GitCommitPatchRowRef::Diff { row_index } => self
                    .patch
                    .as_mut()?
                    .rows
                    .prepared_row(row_index)
                    .map(GitCommitPatchRow::Diff),
                GitCommitPatchRowRef::Split { left, right } => {
                    let rows = &mut self.patch.as_mut()?.rows;
                    Some(GitCommitPatchRow::SplitDiff {
                        left: left.and_then(|row_index| rows.prepared_row(row_index)),
                        right: right.and_then(|row_index| rows.prepared_row(row_index)),
                    })
                }
                GitCommitPatchRowRef::Empty { file_index } => {
                    let file = self.patch.as_ref()?.files.get(file_index)?;
                    Some(GitCommitPatchRow::Empty {
                        file_index,
                        path: file.display_path().to_string(),
                    })
                }
            })
            .collect()
    }

    pub fn toggle_file(&mut self, path: &str) -> bool {
        let Some(path) = self.matching_file_path(path) else {
            return false;
        };
        if !self.collapsed_files.remove(&path) {
            self.collapsed_files.insert(path);
        }
        self.rebuild_visible_rows();
        true
    }

    pub fn focus_file(&mut self, path: &str) -> Option<usize> {
        let path = self.matching_file_path(path)?;
        if self.collapsed_files.remove(&path) {
            self.rebuild_visible_rows();
        }
        self.visible_rows.iter().position(|row| {
            let GitCommitPatchRowRef::FileHeader { file_index } = row else {
                return false;
            };
            self.patch
                .as_ref()
                .and_then(|patch| patch.files.get(*file_index))
                .is_some_and(|file| file.display_path() == path)
        })
    }

    pub fn estimated_bytes(&self) -> usize {
        let detail_bytes = self
            .detail
            .summary
            .subject
            .len()
            .saturating_add(
                self.detail
                    .body
                    .as_deref()
                    .map(str::len)
                    .unwrap_or_default(),
            )
            .saturating_add(
                self.detail
                    .files
                    .iter()
                    .map(|file| {
                        file.path.len().saturating_add(
                            file.original_path.as_deref().map(str::len).unwrap_or(0),
                        )
                    })
                    .sum::<usize>(),
            );
        detail_bytes.saturating_add(
            self.patch
                .as_ref()
                .map(GitDiffDocument::estimated_bytes)
                .unwrap_or_default(),
        )
    }

    fn matching_file_path(&self, path: &str) -> Option<String> {
        let path = normalize_path(path);
        self.patch.as_ref()?.files.iter().find_map(|file| {
            let display_path = file.display_path();
            [
                Some(display_path),
                file.new_path.as_deref(),
                file.old_path.as_deref(),
            ]
            .into_iter()
            .flatten()
            .any(|candidate| normalize_path(candidate) == path)
            .then(|| display_path.to_string())
        })
    }

    fn rebuild_visible_rows(&mut self) {
        self.file_row_ranges.clear();
        self.visible_rows.clear();
        let Some(patch) = self.patch.as_ref() else {
            return;
        };
        self.file_row_ranges = vec![0..0; patch.files.len()];
        for row_index in 0..patch.rows.len() {
            let Some(row) = patch.rows.row(row_index) else {
                continue;
            };
            let Some(range) = self.file_row_ranges.get_mut(row.file_index) else {
                continue;
            };
            if range.start == range.end {
                range.start = row_index;
            }
            range.end = row_index.saturating_add(1);
        }
        for (file_index, file) in patch.files.iter().enumerate() {
            self.visible_rows
                .push(GitCommitPatchRowRef::FileHeader { file_index });
            if self.collapsed_files.contains(file.display_path()) {
                continue;
            }
            let Some(range) = self.file_row_ranges.get(file_index) else {
                continue;
            };
            if range.is_empty() {
                self.visible_rows
                    .push(GitCommitPatchRowRef::Empty { file_index });
            } else if self.view_options.split_view {
                self.visible_rows
                    .extend(split_row_refs(&patch.rows, range.clone()));
            } else {
                self.visible_rows.extend(
                    range
                        .clone()
                        .map(|row_index| GitCommitPatchRowRef::Diff { row_index }),
                );
            }
        }
    }
}

/// True when every file in the patch is already collapsed. An empty patch has
/// nothing to collapse, so it never reports the collapsed state.
fn patch_files_are_collapsed(
    patch: Option<&GitDiffDocument>,
    collapsed_files: &BTreeSet<String>,
) -> bool {
    patch.is_some_and(|patch| {
        !patch.files.is_empty()
            && patch
                .files
                .iter()
                .all(|file| collapsed_files.contains(file.display_path()))
    })
}

/// Pairs one file's patch rows into side-by-side rows. Hunk and metadata rows
/// keep the full width; context rows feed both columns, and a delete run is
/// zipped with the add run that follows it so an edit reads across the split.
fn split_row_refs(
    rows: &VirtualDiffRows,
    range: std::ops::Range<usize>,
) -> Vec<GitCommitPatchRowRef> {
    let mut refs = Vec::with_capacity(range.len());
    let mut index = range.start;
    while index < range.end {
        let Some(kind) = rows.row(index).map(|row| row.kind) else {
            index = index.saturating_add(1);
            continue;
        };
        match kind {
            UnifiedDiffLineKind::Hunk | UnifiedDiffLineKind::Meta => {
                refs.push(GitCommitPatchRowRef::Diff { row_index: index });
                index = index.saturating_add(1);
            }
            UnifiedDiffLineKind::Context => {
                refs.push(GitCommitPatchRowRef::Split {
                    left: Some(index),
                    right: Some(index),
                });
                index = index.saturating_add(1);
            }
            UnifiedDiffLineKind::Delete | UnifiedDiffLineKind::Add => {
                let deletes_start = index;
                while index < range.end
                    && rows.row(index).map(|row| row.kind) == Some(UnifiedDiffLineKind::Delete)
                {
                    index = index.saturating_add(1);
                }
                let deletes_end = index;
                let adds_start = index;
                while index < range.end
                    && rows.row(index).map(|row| row.kind) == Some(UnifiedDiffLineKind::Add)
                {
                    index = index.saturating_add(1);
                }
                let adds_end = index;
                let deletes = deletes_end.saturating_sub(deletes_start);
                let adds = adds_end.saturating_sub(adds_start);
                for offset in 0..deletes.max(adds) {
                    refs.push(GitCommitPatchRowRef::Split {
                        left: (offset < deletes).then_some(deletes_start + offset),
                        right: (offset < adds).then_some(adds_start + offset),
                    });
                }
            }
        }
    }
    refs
}

#[derive(Debug, Clone)]
pub struct GitStashDocument {
    pub detail: GitStashDetail,
    pub patch: Option<GitDiffDocument>,
    collapsed_files: BTreeSet<String>,
    view_options: GitCommitViewOptions,
    file_row_ranges: Vec<std::ops::Range<usize>>,
    visible_rows: Vec<GitCommitPatchRowRef>,
}

impl GitStashDocument {
    fn new(
        detail: GitStashDetail,
        collapsed_files: BTreeSet<String>,
        view_options: GitCommitViewOptions,
    ) -> Self {
        let stable_id = detail.entry.stable_id().to_string();
        let patch = detail.patch.as_deref().map(|patch| {
            let content_hash = format!("sha256:{:x}", Sha256::digest(patch.as_bytes()));
            GitDiffDocument::new(
                format!("stash:{stable_id}"),
                true,
                format!("{stable_id}:{content_hash}"),
                patch,
                detail.patch_truncated,
            )
        });
        let mut document = Self {
            detail,
            patch,
            collapsed_files,
            view_options,
            file_row_ranges: Vec::new(),
            visible_rows: Vec::new(),
        };
        document.rebuild_visible_rows();
        document
    }

    pub fn view_options(&self) -> GitCommitViewOptions {
        self.view_options
    }

    pub fn set_view_options(&mut self, options: GitCommitViewOptions) -> bool {
        if self.view_options == options {
            return false;
        }
        let split_changed = self.view_options.split_view != options.split_view;
        self.view_options = options;
        if split_changed {
            self.rebuild_visible_rows();
        }
        true
    }

    pub fn all_files_collapsed(&self) -> bool {
        self.patch
            .as_ref()
            .is_some_and(|patch| !patch.files.is_empty())
            && patch_files_are_collapsed(self.patch.as_ref(), &self.collapsed_files)
    }

    pub fn set_all_files_collapsed(&mut self, collapsed: bool) -> bool {
        let Some(patch) = self.patch.as_ref() else {
            return false;
        };
        let next = if collapsed {
            patch
                .files
                .iter()
                .map(|file| file.display_path().to_string())
                .collect::<BTreeSet<_>>()
        } else {
            BTreeSet::new()
        };
        if self.collapsed_files == next {
            return false;
        }
        self.collapsed_files = next;
        self.rebuild_visible_rows();
        true
    }

    pub fn has_patch(&self) -> bool {
        self.patch.is_some()
    }

    pub fn row_count(&self) -> usize {
        self.visible_rows.len()
    }

    pub fn visible_window(&mut self, start: usize, length: usize) -> Vec<GitCommitPatchRow> {
        let start = start.min(self.visible_rows.len());
        let end = start.saturating_add(length).min(self.visible_rows.len());
        let refs = self.visible_rows[start..end].to_vec();
        refs.into_iter()
            .filter_map(|row| match row {
                GitCommitPatchRowRef::FileHeader { file_index } => {
                    let file = self.patch.as_ref()?.files.get(file_index)?;
                    let path = file.display_path().to_string();
                    let stat =
                        self.detail.files.iter().find(|candidate| {
                            normalize_path(&candidate.path) == normalize_path(&path)
                        });
                    let original_path =
                        stat.and_then(|stat| stat.original_path.clone())
                            .or_else(|| {
                                file.old_path
                                    .as_ref()
                                    .filter(|old_path| {
                                        normalize_path(old_path) != normalize_path(&path)
                                    })
                                    .cloned()
                            });
                    Some(GitCommitPatchRow::FileHeader {
                        file_index,
                        path: path.clone(),
                        original_path,
                        additions: stat.map(|stat| stat.additions).unwrap_or_default(),
                        deletions: stat.map(|stat| stat.deletions).unwrap_or_default(),
                        collapsed: self.collapsed_files.contains(&path),
                    })
                }
                GitCommitPatchRowRef::Diff { row_index } => self
                    .patch
                    .as_mut()?
                    .rows
                    .prepared_row(row_index)
                    .map(GitCommitPatchRow::Diff),
                GitCommitPatchRowRef::Split { left, right } => {
                    let rows = &mut self.patch.as_mut()?.rows;
                    Some(GitCommitPatchRow::SplitDiff {
                        left: left.and_then(|row_index| rows.prepared_row(row_index)),
                        right: right.and_then(|row_index| rows.prepared_row(row_index)),
                    })
                }
                GitCommitPatchRowRef::Empty { file_index } => {
                    let file = self.patch.as_ref()?.files.get(file_index)?;
                    Some(GitCommitPatchRow::Empty {
                        file_index,
                        path: file.display_path().to_string(),
                    })
                }
            })
            .collect()
    }

    pub fn toggle_file(&mut self, path: &str) -> bool {
        let Some(path) = self.matching_file_path(path) else {
            return false;
        };
        if !self.collapsed_files.remove(&path) {
            self.collapsed_files.insert(path);
        }
        self.rebuild_visible_rows();
        true
    }

    pub fn focus_file(&mut self, path: &str) -> Option<usize> {
        let path = self.matching_file_path(path)?;
        if self.collapsed_files.remove(&path) {
            self.rebuild_visible_rows();
        }
        self.visible_rows.iter().position(|row| {
            let GitCommitPatchRowRef::FileHeader { file_index } = row else {
                return false;
            };
            self.patch
                .as_ref()
                .and_then(|patch| patch.files.get(*file_index))
                .is_some_and(|file| file.display_path() == path)
        })
    }

    fn matching_file_path(&self, path: &str) -> Option<String> {
        let path = normalize_path(path);
        self.patch.as_ref()?.files.iter().find_map(|file| {
            let display_path = file.display_path();
            [
                Some(display_path),
                file.new_path.as_deref(),
                file.old_path.as_deref(),
            ]
            .into_iter()
            .flatten()
            .any(|candidate| normalize_path(candidate) == path)
            .then(|| display_path.to_string())
        })
    }

    fn rebuild_visible_rows(&mut self) {
        self.file_row_ranges.clear();
        self.visible_rows.clear();
        let Some(patch) = self.patch.as_ref() else {
            return;
        };
        self.file_row_ranges = vec![0..0; patch.files.len()];
        for row_index in 0..patch.rows.len() {
            let Some(row) = patch.rows.row(row_index) else {
                continue;
            };
            let Some(range) = self.file_row_ranges.get_mut(row.file_index) else {
                continue;
            };
            if range.start == range.end {
                range.start = row_index;
            }
            range.end = row_index.saturating_add(1);
        }
        for (file_index, file) in patch.files.iter().enumerate() {
            self.visible_rows
                .push(GitCommitPatchRowRef::FileHeader { file_index });
            if self.collapsed_files.contains(file.display_path()) {
                continue;
            }
            let Some(range) = self.file_row_ranges.get(file_index) else {
                continue;
            };
            if range.is_empty() {
                self.visible_rows
                    .push(GitCommitPatchRowRef::Empty { file_index });
            } else if self.view_options.split_view {
                self.visible_rows
                    .extend(split_row_refs(&patch.rows, range.clone()));
            } else {
                self.visible_rows.extend(
                    range
                        .clone()
                        .map(|row_index| GitCommitPatchRowRef::Diff { row_index }),
                );
            }
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct GitWorkbenchState {
    workspace_id: Option<WorkspaceId>,
    workspace_generation: u64,
    revision_epoch: u64,
    presentation_revision: u64,
    next_query_generation: u64,
    active_queries: BTreeMap<(GitQueryKind, String), u64>,
    pub mode: GitWorkbenchMode,
    pub status: Option<GitStatusSummary>,
    pub selected_changes: BTreeSet<GitSelectionKey>,
    change_selection_seeded: bool,
    change_row_index: Vec<(usize, bool)>,
    change_tree_root: GitTreeNode,
    change_tree_rows: Vec<GitTreeRow>,
    lifecycle_conflict_paths: BTreeSet<String>,
    change_directory_paths: BTreeSet<String>,
    expanded_change_directories: BTreeSet<String>,
    pub history: Vec<vibex_core::GitCommitSummary>,
    pub history_has_more: bool,
    pub history_authors: Vec<GitHistoryAuthor>,
    pub history_filter: GitHistoryFilter,
    pub selected_commit_hash: Option<String>,
    pub commit_detail: Option<GitCommitDetail>,
    pub commit_documents: BTreeMap<String, GitCommitDocument>,
    commit_document_epochs: BTreeMap<String, u64>,
    commit_cache_epoch: u64,
    commit_tree_changes: Vec<GitChange>,
    commit_tree_root: GitTreeNode,
    commit_tree_rows: Vec<GitTreeRow>,
    commit_directory_paths: BTreeSet<String>,
    expanded_commit_directories: BTreeSet<String>,
    pub blame: Option<GitBlameResponse>,
    pub branches: Option<GitBranchListResponse>,
    pub worktrees: Option<GitWorktreeListResponse>,
    pub stashes: Vec<GitStashEntry>,
    pub stashes_loaded: bool,
    pub selected_stash_id: Option<String>,
    pub stash_detail: Option<GitStashDetail>,
    pub stash_documents: BTreeMap<String, GitStashDocument>,
    stash_document_epochs: BTreeMap<String, u64>,
    stash_cache_epoch: u64,
    stash_tree_changes: Vec<GitChange>,
    stash_tree_root: GitTreeNode,
    stash_tree_rows: Vec<GitTreeRow>,
    stash_directory_paths: BTreeSet<String>,
    expanded_stash_directories: BTreeSet<String>,
    pub diffs: BTreeMap<GitSelectionKey, GitDiffDocument>,
    diff_epochs: BTreeMap<GitSelectionKey, u64>,
    diff_cache_epoch: u64,
    pub pending_mutation: Option<GitMutationScope>,
    pub last_error_code: Option<String>,
}

impl GitWorkbenchState {
    pub fn workspace_id(&self) -> Option<&WorkspaceId> {
        self.workspace_id.as_ref()
    }

    pub fn workspace_generation(&self) -> u64 {
        self.workspace_generation
    }

    pub fn revision_epoch(&self) -> u64 {
        self.revision_epoch
    }

    pub fn presentation_revision(&self) -> u64 {
        self.presentation_revision
    }

    pub fn reset_workspace(&mut self, workspace_id: WorkspaceId) {
        self.workspace_id = Some(workspace_id);
        self.workspace_generation = self.workspace_generation.saturating_add(1).max(1);
        self.revision_epoch = 1;
        self.next_query_generation = 0;
        self.active_queries.clear();
        self.status = None;
        self.selected_changes.clear();
        self.change_selection_seeded = false;
        self.change_row_index.clear();
        self.change_tree_root = GitTreeNode::default();
        self.change_tree_rows.clear();
        self.lifecycle_conflict_paths.clear();
        self.change_directory_paths.clear();
        self.expanded_change_directories.clear();
        self.history.clear();
        self.history_has_more = false;
        self.history_authors.clear();
        self.history_filter = GitHistoryFilter::default();
        self.selected_commit_hash = None;
        self.commit_detail = None;
        self.commit_documents.clear();
        self.commit_document_epochs.clear();
        self.commit_cache_epoch = 0;
        self.commit_tree_changes.clear();
        self.commit_tree_root = GitTreeNode::default();
        self.commit_tree_rows.clear();
        self.commit_directory_paths.clear();
        self.expanded_commit_directories.clear();
        self.blame = None;
        self.branches = None;
        self.worktrees = None;
        self.stashes.clear();
        self.stashes_loaded = false;
        self.selected_stash_id = None;
        self.stash_detail = None;
        self.stash_documents.clear();
        self.stash_document_epochs.clear();
        self.stash_cache_epoch = 0;
        self.stash_tree_changes.clear();
        self.stash_tree_root = GitTreeNode::default();
        self.stash_tree_rows.clear();
        self.stash_directory_paths.clear();
        self.expanded_stash_directories.clear();
        self.diffs.clear();
        self.diff_epochs.clear();
        self.diff_cache_epoch = 0;
        self.pending_mutation = None;
        self.last_error_code = None;
        self.touch_presentation();
    }

    pub fn begin_query(
        &mut self,
        kind: GitQueryKind,
        key: impl Into<String>,
    ) -> Option<GitQueryTicket> {
        let workspace_id = self.workspace_id.clone()?;
        let key = bounded_text(&key.into(), 1_024);
        self.next_query_generation = self.next_query_generation.saturating_add(1).max(1);
        let query_generation = self.next_query_generation;
        self.active_queries
            .insert((kind, key.clone()), query_generation);
        Some(GitQueryTicket {
            workspace_id,
            workspace_generation: self.workspace_generation,
            revision_epoch: self.revision_epoch,
            query_generation,
            kind,
            key,
        })
    }

    pub fn accept_ticket(&self, ticket: &GitQueryTicket) -> bool {
        self.workspace_id.as_ref() == Some(&ticket.workspace_id)
            && self.workspace_generation == ticket.workspace_generation
            && self.revision_epoch == ticket.revision_epoch
            && self
                .active_queries
                .get(&(ticket.kind, ticket.key.clone()))
                .is_some_and(|generation| *generation == ticket.query_generation)
    }

    pub fn apply_status(&mut self, ticket: &GitQueryTicket, status: GitStatusSummary) -> bool {
        if ticket.kind != GitQueryKind::Status
            || !self.accept_ticket(ticket)
            || status.workspace_id != ticket.workspace_id
        {
            return false;
        }
        let selected_paths = self.selected_path_set();
        self.status = Some(status);
        self.rebuild_change_row_index();
        self.rebuild_change_tree();
        self.reconcile_path_selection(selected_paths);
        self.last_error_code = None;
        true
    }

    pub fn apply_history(
        &mut self,
        ticket: &GitQueryTicket,
        response: GitHistoryResponse,
        append: bool,
    ) -> bool {
        if ticket.kind != GitQueryKind::History
            || !self.accept_ticket(ticket)
            || response.workspace_id != ticket.workspace_id
        {
            return false;
        }
        if !append {
            self.history.clear();
        }
        let mut seen = self
            .history
            .iter()
            .map(|commit| commit.hash.clone())
            .collect::<BTreeSet<_>>();
        self.history.extend(
            response
                .commits
                .into_iter()
                .filter(|commit| seen.insert(commit.hash.clone()))
                .take(GIT_HISTORY_MAX_ROWS.saturating_sub(self.history.len())),
        );
        self.history_has_more = response.has_more;
        self.history_authors = response.authors;
        self.last_error_code = None;
        self.touch_presentation();
        true
    }

    pub fn apply_diff(
        &mut self,
        ticket: &GitQueryTicket,
        response: vibex_core::GitDiffResponse,
    ) -> bool {
        if ticket.kind != GitQueryKind::Diff
            || !self.accept_ticket(ticket)
            || response.workspace_id != ticket.workspace_id
        {
            return false;
        }
        let key = GitSelectionKey {
            path: normalize_path(&response.path),
            staged: response.staged,
        };
        let content_hash = format!("sha256:{:x}", Sha256::digest(response.diff.as_bytes()));
        let revision = format!(
            "{}:{}:{}:{}",
            self.revision_epoch, response.staged, response.path, content_hash
        );
        self.diff_cache_epoch = self.diff_cache_epoch.saturating_add(1).max(1);
        self.diff_epochs.insert(key.clone(), self.diff_cache_epoch);
        self.diffs.insert(
            key,
            GitDiffDocument::new(
                response.path,
                response.staged,
                revision,
                &response.diff,
                response.truncated,
            ),
        );
        self.enforce_diff_cache_budget();
        self.last_error_code = None;
        true
    }

    pub fn diff_mut(&mut self, key: &GitSelectionKey) -> Option<&mut GitDiffDocument> {
        if !self.diffs.contains_key(key) {
            return None;
        }
        self.diff_cache_epoch = self.diff_cache_epoch.saturating_add(1).max(1);
        self.diff_epochs.insert(key.clone(), self.diff_cache_epoch);
        self.diffs.get_mut(key)
    }

    pub fn apply_commit_detail(
        &mut self,
        ticket: &GitQueryTicket,
        detail: GitCommitDetail,
    ) -> bool {
        if ticket.kind != GitQueryKind::CommitDetail
            || !self.accept_ticket(ticket)
            || detail.workspace_id != ticket.workspace_id
            || detail.summary.hash != ticket.key
        {
            return false;
        }
        let hash = detail.summary.hash.clone();
        let previous = self.commit_documents.get(&hash).cloned();
        let document = if detail.patch.is_none()
            && previous.as_ref().is_some_and(GitCommitDocument::has_patch)
        {
            previous.expect("patch-bearing document checked above")
        } else {
            let collapsed_files = previous
                .as_ref()
                .map(|document| document.collapsed_files.clone())
                .unwrap_or_default();
            let view_options = previous
                .as_ref()
                .map(GitCommitDocument::view_options)
                .unwrap_or_default();
            GitCommitDocument::new(detail, collapsed_files, view_options)
        };
        self.commit_cache_epoch = self.commit_cache_epoch.saturating_add(1).max(1);
        self.commit_document_epochs
            .insert(hash.clone(), self.commit_cache_epoch);
        self.commit_documents.insert(hash.clone(), document);
        self.enforce_commit_cache_budget();
        if self.selected_commit_hash.as_deref() == Some(hash.as_str()) {
            self.sync_selected_commit_detail();
        }
        self.last_error_code = None;
        true
    }

    pub fn commit_detail_for(&self, hash: &str) -> Option<&GitCommitDetail> {
        self.commit_documents
            .get(hash)
            .map(|document| &document.detail)
    }

    pub fn commit_patch_ready(&self, hash: &str) -> bool {
        self.commit_documents
            .get(hash)
            .is_some_and(GitCommitDocument::has_patch)
    }

    pub fn commit_preview_row_count(&self, hash: &str) -> usize {
        self.commit_documents
            .get(hash)
            .map(GitCommitDocument::row_count)
            .unwrap_or_default()
    }

    pub fn commit_preview_window(
        &mut self,
        hash: &str,
        start: usize,
        length: usize,
    ) -> Vec<GitCommitPatchRow> {
        self.commit_documents
            .get_mut(hash)
            .map(|document| document.visible_window(start, length))
            .unwrap_or_default()
    }

    pub fn toggle_commit_file(&mut self, hash: &str, path: &str) -> bool {
        self.commit_documents
            .get_mut(hash)
            .is_some_and(|document| document.toggle_file(path))
    }

    pub fn commit_view_options(&self, hash: &str) -> GitCommitViewOptions {
        self.commit_documents
            .get(hash)
            .map(GitCommitDocument::view_options)
            .unwrap_or_default()
    }

    pub fn set_commit_view_options(&mut self, hash: &str, options: GitCommitViewOptions) -> bool {
        self.commit_documents
            .get_mut(hash)
            .is_some_and(|document| document.set_view_options(options))
    }

    pub fn commit_all_files_collapsed(&self, hash: &str) -> bool {
        self.commit_documents
            .get(hash)
            .is_some_and(GitCommitDocument::all_files_collapsed)
    }

    pub fn set_all_commit_files_collapsed(&mut self, hash: &str, collapsed: bool) -> bool {
        self.commit_documents
            .get_mut(hash)
            .is_some_and(|document| document.set_all_files_collapsed(collapsed))
    }

    pub fn focus_commit_file(&mut self, hash: &str, path: &str) -> Option<usize> {
        self.commit_documents
            .get_mut(hash)
            .and_then(|document| document.focus_file(path))
    }

    pub fn apply_blame(&mut self, ticket: &GitQueryTicket, blame: GitBlameResponse) -> bool {
        if ticket.kind != GitQueryKind::Blame
            || !self.accept_ticket(ticket)
            || blame.workspace_id != ticket.workspace_id
        {
            return false;
        }
        self.blame = Some(blame);
        self.last_error_code = None;
        true
    }

    pub fn apply_branches(
        &mut self,
        ticket: &GitQueryTicket,
        branches: GitBranchListResponse,
    ) -> bool {
        if ticket.kind != GitQueryKind::Branches
            || !self.accept_ticket(ticket)
            || branches.workspace_id != ticket.workspace_id
        {
            return false;
        }
        self.branches = Some(branches);
        self.last_error_code = None;
        self.touch_presentation();
        true
    }

    pub fn apply_worktrees(
        &mut self,
        ticket: &GitQueryTicket,
        worktrees: GitWorktreeListResponse,
    ) -> bool {
        if ticket.kind != GitQueryKind::Worktrees
            || !self.accept_ticket(ticket)
            || worktrees.workspace_id != ticket.workspace_id
        {
            return false;
        }
        self.worktrees = Some(worktrees);
        self.last_error_code = None;
        self.touch_presentation();
        true
    }

    pub fn apply_stashes(&mut self, ticket: &GitQueryTicket, entries: Vec<GitStashEntry>) -> bool {
        if ticket.kind != GitQueryKind::Stashes || !self.accept_ticket(ticket) {
            return false;
        }
        self.replace_stashes(entries);
        self.last_error_code = None;
        true
    }

    pub fn replace_stashes(&mut self, entries: Vec<GitStashEntry>) {
        self.stashes = entries;
        self.stashes_loaded = true;
        let fresh_by_id = self
            .stashes
            .iter()
            .map(|entry| (entry.stable_id().to_string(), entry.clone()))
            .collect::<BTreeMap<_, _>>();
        self.stash_documents
            .retain(|id, _| fresh_by_id.contains_key(id));
        for (id, document) in &mut self.stash_documents {
            if let Some(fresh_entry) = fresh_by_id.get(id) {
                document.detail.entry = fresh_entry.clone();
            }
        }
        self.stash_document_epochs
            .retain(|id, _| fresh_by_id.contains_key(id));
        if self
            .selected_stash_id
            .as_ref()
            .is_some_and(|id| !fresh_by_id.contains_key(id))
        {
            self.selected_stash_id = None;
            self.stash_detail = None;
            self.clear_stash_tree();
        } else {
            self.sync_selected_stash_detail();
        }
        self.touch_presentation();
    }

    pub fn apply_stash_detail(&mut self, ticket: &GitQueryTicket, detail: GitStashDetail) -> bool {
        let stable_id = detail.entry.stable_id().to_string();
        if ticket.kind != GitQueryKind::StashDetail
            || !self.accept_ticket(ticket)
            || detail.workspace_id != ticket.workspace_id
            || stable_id != ticket.key
        {
            return false;
        }
        let previous = self.stash_documents.get(&stable_id).cloned();
        let document = if detail.patch.is_none()
            && previous.as_ref().is_some_and(GitStashDocument::has_patch)
        {
            previous.expect("patch-bearing stash document checked above")
        } else {
            let collapsed_files = previous
                .as_ref()
                .map(|document| document.collapsed_files.clone())
                .unwrap_or_default();
            let view_options = previous
                .as_ref()
                .map(GitStashDocument::view_options)
                .unwrap_or_default();
            GitStashDocument::new(detail, collapsed_files, view_options)
        };
        self.stash_cache_epoch = self.stash_cache_epoch.saturating_add(1).max(1);
        self.stash_document_epochs
            .insert(stable_id.clone(), self.stash_cache_epoch);
        self.stash_documents.insert(stable_id.clone(), document);
        self.enforce_stash_cache_budget();
        if self.selected_stash_id.as_deref() == Some(stable_id.as_str()) {
            self.sync_selected_stash_detail();
        }
        self.last_error_code = None;
        true
    }

    pub fn stash_by_id(&self, id: &str) -> Option<&GitStashEntry> {
        self.stashes.iter().find(|entry| entry.stable_id() == id)
    }

    pub fn selected_stash(&self) -> Option<&GitStashEntry> {
        let id = self.selected_stash_id.as_deref()?;
        self.stash_by_id(id)
    }

    pub fn select_stash(&mut self, id: impl Into<String>) {
        let id = id.into();
        self.selected_stash_id = Some(id.clone());
        if self.stash_documents.contains_key(&id) {
            self.sync_selected_stash_detail();
        } else {
            self.stash_detail = None;
            self.clear_stash_tree();
        }
        self.touch_presentation();
    }

    pub fn clear_stash_selection(&mut self) {
        if self.selected_stash_id.is_none() && self.stash_detail.is_none() {
            return;
        }
        self.selected_stash_id = None;
        self.stash_detail = None;
        self.clear_stash_tree();
        self.touch_presentation();
    }

    pub fn stash_detail_for(&self, id: &str) -> Option<&GitStashDetail> {
        self.stash_documents
            .get(id)
            .map(|document| &document.detail)
    }

    pub fn stash_patch_ready(&self, id: &str) -> bool {
        self.stash_documents
            .get(id)
            .is_some_and(GitStashDocument::has_patch)
    }

    pub fn stash_preview_row_count(&self, id: &str) -> usize {
        self.stash_documents
            .get(id)
            .map(GitStashDocument::row_count)
            .unwrap_or_default()
    }

    pub fn stash_preview_window(
        &mut self,
        id: &str,
        start: usize,
        length: usize,
    ) -> Vec<GitCommitPatchRow> {
        self.stash_documents
            .get_mut(id)
            .map(|document| document.visible_window(start, length))
            .unwrap_or_default()
    }

    pub fn toggle_stash_file(&mut self, id: &str, path: &str) -> bool {
        self.stash_documents
            .get_mut(id)
            .is_some_and(|document| document.toggle_file(path))
    }

    pub fn stash_view_options(&self, id: &str) -> GitCommitViewOptions {
        self.stash_documents
            .get(id)
            .map(GitStashDocument::view_options)
            .unwrap_or_default()
    }

    pub fn set_stash_view_options(&mut self, id: &str, options: GitCommitViewOptions) -> bool {
        self.stash_documents
            .get_mut(id)
            .is_some_and(|document| document.set_view_options(options))
    }

    pub fn stash_all_files_collapsed(&self, id: &str) -> bool {
        self.stash_documents
            .get(id)
            .is_some_and(GitStashDocument::all_files_collapsed)
    }

    pub fn set_all_stash_files_collapsed(&mut self, id: &str, collapsed: bool) -> bool {
        self.stash_documents
            .get_mut(id)
            .is_some_and(|document| document.set_all_files_collapsed(collapsed))
    }

    pub fn focus_stash_file(&mut self, id: &str, path: &str) -> Option<usize> {
        self.stash_documents
            .get_mut(id)
            .and_then(|document| document.focus_file(path))
    }

    pub fn stash_tree_row_count(&self) -> usize {
        self.stash_tree_rows.len()
    }

    pub fn stash_tree_row(&self, index: usize) -> Option<(&GitTreeRow, Option<&GitChange>)> {
        let row = self.stash_tree_rows.get(index)?;
        let change = row
            .change_index
            .and_then(|change_index| self.stash_tree_changes.get(change_index));
        Some((row, change))
    }

    pub fn toggle_stash_directories(&mut self, paths: &[String]) {
        toggle_directories(&mut self.expanded_stash_directories, paths);
        self.rebuild_stash_tree_rows();
    }

    pub fn fail_query(&mut self, ticket: &GitQueryTicket, error_code: &str) -> bool {
        if !self.accept_ticket(ticket) {
            return false;
        }
        self.last_error_code = Some(bounded_text(error_code, 120));
        true
    }

    pub fn set_mode(&mut self, mode: GitWorkbenchMode) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        self.touch_presentation();
    }

    pub fn set_history_filter(&mut self, filter: GitHistoryFilter) {
        self.history_filter = GitHistoryFilter {
            ref_name: if filter.all_branches {
                None
            } else {
                filter.ref_name.and_then(normalized_optional)
            },
            all_branches: filter.all_branches,
            author: filter.author.and_then(normalized_optional),
            query: filter.query.and_then(normalized_optional),
            authored_after_ms: filter.authored_after_ms,
            authored_before_ms: filter.authored_before_ms,
        };
        self.history.clear();
        self.history_has_more = false;
        self.selected_commit_hash = None;
        self.commit_detail = None;
        self.clear_commit_tree();
        self.invalidate_queries();
        self.touch_presentation();
    }

    pub fn presentation_snapshot(&self) -> GitWorkbenchPresentation {
        GitWorkbenchPresentation {
            mode: self.mode,
            history_filter: self.history_filter.clone(),
            selected_changes: self.selected_changes.clone(),
            expanded_change_directories: self.expanded_change_directories.clone(),
            expanded_commit_directories: self.expanded_commit_directories.clone(),
            selected_commit_hash: self.selected_commit_hash.clone(),
            expanded_stash_directories: self.expanded_stash_directories.clone(),
            selected_stash_id: self.selected_stash_id.clone(),
        }
    }

    /// Restore a parked presentation.
    ///
    /// The loaded history is dropped only when the filter actually changes, so
    /// adopting a scope that shares this workspace's view keeps the rows that
    /// are already on screen. The caller reloads a restored commit selection,
    /// which this method only records.
    pub fn restore_presentation(&mut self, presentation: GitWorkbenchPresentation) -> bool {
        if self.presentation_snapshot() == presentation {
            return false;
        }
        if self.history_filter != presentation.history_filter {
            self.set_history_filter(presentation.history_filter);
        }
        self.set_mode(presentation.mode);
        self.selected_changes = presentation.selected_changes;
        self.expanded_change_directories = presentation.expanded_change_directories;
        self.expanded_commit_directories = presentation.expanded_commit_directories;
        self.selected_commit_hash = presentation.selected_commit_hash;
        if self
            .selected_commit_hash
            .as_ref()
            .is_some_and(|hash| self.commit_documents.contains_key(hash))
        {
            self.sync_selected_commit_detail();
        }
        self.expanded_stash_directories = presentation.expanded_stash_directories;
        self.selected_stash_id = presentation.selected_stash_id;
        if self
            .selected_stash_id
            .as_ref()
            .is_some_and(|id| self.stash_documents.contains_key(id))
        {
            self.sync_selected_stash_detail();
        }
        self.touch_presentation();
        true
    }

    pub fn select_commit(&mut self, hash: impl Into<String>) {
        let hash = hash.into();
        self.selected_commit_hash = Some(hash.clone());
        if self.commit_documents.contains_key(&hash) {
            self.sync_selected_commit_detail();
        } else {
            self.commit_detail = None;
            self.clear_commit_tree();
        }
        self.touch_presentation();
    }

    pub fn clear_commit_selection(&mut self) {
        if self.selected_commit_hash.is_none() && self.commit_detail.is_none() {
            return;
        }
        self.selected_commit_hash = None;
        self.commit_detail = None;
        self.clear_commit_tree();
        self.touch_presentation();
    }

    pub fn select_change(&mut self, key: GitSelectionKey, toggle: bool) -> bool {
        let key = GitSelectionKey {
            path: normalize_path(&key.path),
            staged: key.staged,
        };
        if !self.change_exists(&key) {
            return false;
        }
        self.change_selection_seeded = true;
        if toggle {
            if !self.selected_changes.remove(&key) {
                self.selected_changes.insert(key);
            }
        } else {
            self.selected_changes.clear();
            self.selected_changes.insert(key);
        }
        self.touch_presentation();
        true
    }

    pub fn select_all(&mut self, staged: Option<bool>) {
        self.change_selection_seeded = true;
        self.selected_changes = self
            .status
            .as_ref()
            .into_iter()
            .flat_map(|status| status.changes.iter())
            .filter(|change| !self.is_lifecycle_conflict(&change.path))
            .flat_map(change_selection_keys)
            .filter(|key| staged.is_none_or(|staged| key.staged == staged))
            .take(GIT_CHANGE_MAX_ROWS)
            .collect();
        self.touch_presentation();
    }

    pub fn select_path(&mut self, path: &str, selected: bool) -> bool {
        let path = normalize_path(path);
        if self.is_lifecycle_conflict(&path) {
            return false;
        }
        let Some(change) = self
            .status
            .as_ref()
            .and_then(|status| status.changes.iter().find(|change| change.path == path))
        else {
            return false;
        };
        let keys = change_selection_keys(change).collect::<Vec<_>>();
        self.change_selection_seeded = true;
        for key in keys {
            if selected {
                self.selected_changes.insert(key);
            } else {
                self.selected_changes.remove(&key);
            }
        }
        self.touch_presentation();
        true
    }

    pub fn select_path_prefix(&mut self, path: &str, selected: bool) -> bool {
        let path = normalize_path(path);
        let paths = self
            .status
            .as_ref()
            .into_iter()
            .flat_map(|status| status.changes.iter())
            .filter(|change| !self.is_lifecycle_conflict(&change.path))
            .filter(|change| path.is_empty() || path_is_equal_or_descendant(&change.path, &path))
            .map(|change| change.path.clone())
            .collect::<Vec<_>>();
        if paths.is_empty() {
            return false;
        }
        for candidate in paths {
            self.select_path(&candidate, selected);
        }
        true
    }

    pub fn selected_change_paths(&self) -> Vec<String> {
        self.selected_path_set().into_iter().collect()
    }

    pub fn selected_path_count(&self) -> usize {
        self.selected_path_set().len()
    }

    pub fn path_selection_state(&self, path: &str) -> GitPathSelectionState {
        let path = normalize_path(path);
        let available = self
            .status
            .as_ref()
            .into_iter()
            .flat_map(|status| status.changes.iter())
            .filter(|change| !self.is_lifecycle_conflict(&change.path))
            .filter(|change| path.is_empty() || path_is_equal_or_descendant(&change.path, &path))
            .map(|change| change.path.as_str())
            .collect::<BTreeSet<_>>();
        if available.is_empty() {
            return GitPathSelectionState::Unchecked;
        }
        let selected = self.selected_path_set();
        let selected_count = available
            .iter()
            .filter(|candidate| selected.contains(**candidate))
            .count();
        if selected_count == 0 {
            GitPathSelectionState::Unchecked
        } else if selected_count == available.len() {
            GitPathSelectionState::Checked
        } else {
            GitPathSelectionState::Indeterminate
        }
    }

    /// [`Self::path_selection_state`] for many paths at once.
    ///
    /// The single-path form walks the whole status snapshot and rebuilds the
    /// selected set on every call, so asking it once per tree row costs
    /// `O(rows × changes)` allocations. The right rail rebuilds its projection
    /// whenever the workbench notifies, so on a repository with thousands of
    /// untracked files that held the desktop main thread for seconds every
    /// poll. Here each change is visited once and its `(available, selected)`
    /// counts are added to every ancestor directory, which answers the same
    /// questions in `O(changes × depth + paths)`.
    ///
    /// The result is keyed by the caller's spelling of each path; the lookup
    /// normalizes it exactly like the single-path form.
    pub fn path_selection_states<I>(&self, paths: I) -> BTreeMap<String, GitPathSelectionState>
    where
        I: IntoIterator<Item = String>,
    {
        let available = self
            .status
            .as_ref()
            .into_iter()
            .flat_map(|status| status.changes.iter())
            .filter(|change| !self.is_lifecycle_conflict(&change.path))
            .map(|change| change.path.as_str())
            .collect::<BTreeSet<_>>();
        let selected = self.selected_path_set();
        // (available, selected) counts per path: every change path, every one
        // of its ancestor directories, and "" for the root, which contains all
        // of them.
        let mut counts = HashMap::<&str, (usize, usize)>::with_capacity(available.len() * 2);
        for &candidate in &available {
            let is_selected = usize::from(selected.contains(candidate));
            for key in std::iter::once("")
                .chain(
                    candidate
                        .match_indices('/')
                        .map(|(index, _)| &candidate[..index]),
                )
                .chain(std::iter::once(candidate))
            {
                let count = counts.entry(key).or_insert((0, 0));
                count.0 += 1;
                count.1 += is_selected;
            }
        }
        paths
            .into_iter()
            .map(|path| {
                let state = match counts.get(normalize_path(&path).as_str()) {
                    None | Some((0, _)) | Some((_, 0)) => GitPathSelectionState::Unchecked,
                    Some((total, chosen)) if chosen == total => GitPathSelectionState::Checked,
                    Some(_) => GitPathSelectionState::Indeterminate,
                };
                (path, state)
            })
            .collect()
    }

    pub fn selected_paths(&self, staged: bool) -> Vec<String> {
        self.selected_changes
            .iter()
            .filter(|key| key.staged == staged)
            .map(|key| key.path.clone())
            .collect()
    }

    pub fn change_row_count(&self) -> usize {
        self.change_row_index.len()
    }

    pub fn change_row(&self, index: usize) -> Option<(&GitChange, bool)> {
        let (change_index, staged) = *self.change_row_index.get(index)?;
        Some((self.status.as_ref()?.changes.get(change_index)?, staged))
    }

    pub fn change_tree_row_count(&self) -> usize {
        self.change_tree_rows.len()
    }

    pub fn change_tree_row(&self, index: usize) -> Option<(&GitTreeRow, Option<&GitChange>)> {
        let row = self.change_tree_rows.get(index)?;
        let change = row
            .change_index
            .and_then(|change_index| self.status.as_ref()?.changes.get(change_index));
        Some((row, change))
    }

    pub fn set_lifecycle_conflict_paths(
        &mut self,
        paths: impl IntoIterator<Item = String>,
    ) -> bool {
        let next = paths
            .into_iter()
            .map(|path| normalize_path(&path))
            .filter(|path| !path.is_empty())
            .collect::<BTreeSet<_>>();
        if self.lifecycle_conflict_paths == next {
            return false;
        }
        self.lifecycle_conflict_paths = next;
        let conflict_paths = &self.lifecycle_conflict_paths;
        self.selected_changes
            .retain(|key| !conflict_paths.contains(&normalize_path(&key.path)));
        self.rebuild_change_row_index();
        self.rebuild_change_tree();
        true
    }

    pub fn toggle_change_directories(&mut self, paths: &[String]) {
        toggle_directories(&mut self.expanded_change_directories, paths);
        self.rebuild_change_tree_rows();
    }

    pub fn toggle_all_change_directories(&mut self) {
        toggle_all_directories(
            &mut self.expanded_change_directories,
            &self.change_directory_paths,
        );
        self.rebuild_change_tree_rows();
    }

    pub fn all_change_directories_expanded(&self) -> bool {
        !self.change_directory_paths.is_empty()
            && self
                .change_directory_paths
                .iter()
                .all(|path| self.expanded_change_directories.contains(path))
    }

    pub fn has_change_directories(&self) -> bool {
        !self.change_directory_paths.is_empty()
    }

    pub fn history_row_count(&self) -> usize {
        self.history.len()
    }

    pub fn history_row(&self, index: usize) -> Option<&vibex_core::GitCommitSummary> {
        self.history.get(index)
    }

    pub fn commit_tree_row_count(&self) -> usize {
        self.commit_tree_rows.len()
    }

    pub fn commit_tree_row(&self, index: usize) -> Option<(&GitTreeRow, Option<&GitChange>)> {
        let row = self.commit_tree_rows.get(index)?;
        let change = row
            .change_index
            .and_then(|change_index| self.commit_tree_changes.get(change_index));
        Some((row, change))
    }

    pub fn toggle_commit_directories(&mut self, paths: &[String]) {
        toggle_directories(&mut self.expanded_commit_directories, paths);
        self.rebuild_commit_tree_rows();
    }

    pub fn move_path(&mut self, source: &str, destination: &str) {
        let source = normalize_path(source);
        let destination = normalize_path(destination);
        if source.is_empty() || destination.is_empty() || source == destination {
            return;
        }
        if let Some(status) = self.status.as_mut() {
            for change in &mut status.changes {
                change.path = replace_path_prefix(&change.path, &source, &destination);
                change.original_path = change
                    .original_path
                    .take()
                    .map(|path| replace_path_prefix(&path, &source, &destination));
            }
        }
        self.selected_changes = std::mem::take(&mut self.selected_changes)
            .into_iter()
            .map(|key| GitSelectionKey {
                path: replace_path_prefix(&key.path, &source, &destination),
                staged: key.staged,
            })
            .collect();
        self.rebuild_change_row_index();
        self.rebuild_change_tree();
        self.invalidate_queries();
        self.reconcile_change_selection();
        self.touch_presentation();
    }

    pub fn delete_path(&mut self, path: &str) {
        let path = normalize_path(path);
        if path.is_empty() {
            return;
        }
        self.selected_changes
            .retain(|key| !path_is_equal_or_descendant(&key.path, &path));
        self.invalidate_queries();
        self.touch_presentation();
    }

    pub fn history_window(
        &self,
        start: usize,
        length: usize,
        overscan: usize,
    ) -> &[vibex_core::GitCommitSummary] {
        let start = start.saturating_sub(overscan).min(self.history.len());
        let end = start
            .saturating_add(length)
            .saturating_add(overscan.saturating_mul(2))
            .min(self.history.len());
        &self.history[start..end]
    }

    pub fn begin_mutation(&mut self, scope: GitMutationScope) -> bool {
        if self.pending_mutation.is_some() || scope.operation_id.trim().is_empty() {
            return false;
        }
        self.pending_mutation = Some(GitMutationScope {
            operation_id: bounded_text(&scope.operation_id, 160),
            kind: scope.kind,
            paths: normalize_paths(scope.paths),
            target: scope.target.and_then(normalized_optional),
            destructive: scope.destructive,
            confirmation_label: bounded_text(&scope.confirmation_label, 240),
        });
        self.last_error_code = None;
        self.touch_presentation();
        true
    }

    pub fn finish_mutation(
        &mut self,
        operation_id: &str,
        status: Option<GitStatusSummary>,
    ) -> bool {
        if self
            .pending_mutation
            .as_ref()
            .is_none_or(|scope| scope.operation_id != operation_id)
        {
            return false;
        }
        self.pending_mutation = None;
        self.revision_epoch = self.revision_epoch.saturating_add(1).max(1);
        self.active_queries.clear();
        self.diffs.clear();
        self.diff_epochs.clear();
        self.commit_detail = None;
        self.commit_documents.clear();
        self.commit_document_epochs.clear();
        self.commit_cache_epoch = 0;
        self.clear_commit_tree();
        self.blame = None;
        let selected_paths = self.selected_path_set();
        if let Some(status) = status
            && self.workspace_id.as_ref() == Some(&status.workspace_id)
        {
            self.status = Some(status);
        }
        self.rebuild_change_row_index();
        self.rebuild_change_tree();
        self.reconcile_path_selection(selected_paths);
        self.last_error_code = None;
        self.touch_presentation();
        true
    }

    pub fn fail_mutation(&mut self, operation_id: &str, error_code: &str) -> bool {
        if self
            .pending_mutation
            .as_ref()
            .is_none_or(|scope| scope.operation_id != operation_id)
        {
            return false;
        }
        self.pending_mutation = None;
        self.last_error_code = Some(bounded_text(error_code, 120));
        self.touch_presentation();
        true
    }

    pub fn invalidate_queries(&mut self) {
        self.revision_epoch = self.revision_epoch.saturating_add(1).max(1);
        self.active_queries.clear();
        self.diffs.clear();
        self.diff_epochs.clear();
    }

    fn sync_selected_commit_detail(&mut self) {
        let Some(hash) = self.selected_commit_hash.clone() else {
            self.commit_detail = None;
            self.clear_commit_tree();
            return;
        };
        let Some(detail) = self
            .commit_documents
            .get(&hash)
            .map(|document| document.detail.clone())
        else {
            self.commit_detail = None;
            self.clear_commit_tree();
            return;
        };
        self.commit_tree_changes = detail
            .files
            .iter()
            .map(|file| GitChange {
                path: file.path.clone(),
                original_path: file.original_path.clone(),
                kind: file.kind,
                staged: true,
                unstaged: false,
                additions: file.additions,
                deletions: file.deletions,
            })
            .collect();
        self.commit_detail = Some(detail);
        self.rebuild_commit_tree();
    }

    fn enforce_commit_cache_budget(&mut self) {
        while self.commit_documents.len() > GIT_COMMIT_CACHE_ITEM_LIMIT {
            let Some(oldest) = self
                .commit_document_epochs
                .iter()
                .min_by_key(|(_, epoch)| *epoch)
                .map(|(hash, _)| hash.clone())
            else {
                break;
            };
            self.commit_document_epochs.remove(&oldest);
            self.commit_documents.remove(&oldest);
        }
    }

    fn sync_selected_stash_detail(&mut self) {
        let Some(id) = self.selected_stash_id.clone() else {
            self.stash_detail = None;
            self.clear_stash_tree();
            return;
        };
        let Some(detail) = self
            .stash_documents
            .get(&id)
            .map(|document| document.detail.clone())
        else {
            self.stash_detail = None;
            self.clear_stash_tree();
            return;
        };
        self.stash_tree_changes = detail
            .files
            .iter()
            .map(|file| GitChange {
                path: file.path.clone(),
                original_path: file.original_path.clone(),
                kind: file.kind,
                staged: true,
                unstaged: false,
                additions: file.additions,
                deletions: file.deletions,
            })
            .collect();
        self.stash_detail = Some(detail);
        self.rebuild_stash_tree();
    }

    fn enforce_stash_cache_budget(&mut self) {
        while self.stash_documents.len() > GIT_COMMIT_CACHE_ITEM_LIMIT {
            let Some(oldest) = self
                .stash_document_epochs
                .iter()
                .min_by_key(|(_, epoch)| *epoch)
                .map(|(id, _)| id.clone())
            else {
                break;
            };
            self.stash_document_epochs.remove(&oldest);
            self.stash_documents.remove(&oldest);
        }
    }

    fn rebuild_stash_tree(&mut self) {
        self.stash_tree_root = build_git_tree(&self.stash_tree_changes, None);
        self.stash_directory_paths = collect_git_directory_paths(&self.stash_tree_root);
        self.expanded_stash_directories = self.stash_directory_paths.clone();
        self.rebuild_stash_tree_rows();
    }

    fn rebuild_stash_tree_rows(&mut self) {
        self.stash_tree_rows.clear();
        flatten_git_tree(
            &self.stash_tree_root,
            0,
            &self.expanded_stash_directories,
            &mut self.stash_tree_rows,
        );
        self.touch_presentation();
    }

    fn clear_stash_tree(&mut self) {
        self.stash_tree_changes.clear();
        self.stash_tree_root = GitTreeNode::default();
        self.stash_tree_rows.clear();
        self.stash_directory_paths.clear();
        self.expanded_stash_directories.clear();
        self.touch_presentation();
    }

    fn enforce_diff_cache_budget(&mut self) {
        loop {
            let rows = self
                .diffs
                .values()
                .map(GitDiffDocument::row_count)
                .sum::<usize>();
            let bytes = self
                .diffs
                .values()
                .map(GitDiffDocument::estimated_bytes)
                .sum::<usize>();
            if self.diffs.len() <= GIT_DIFF_CACHE_ITEM_LIMIT
                && rows <= GIT_DIFF_CACHE_ROW_LIMIT
                && bytes <= GIT_DIFF_CACHE_BYTE_LIMIT
            {
                break;
            }
            let Some(oldest) = self
                .diff_epochs
                .iter()
                .min_by_key(|(_, epoch)| *epoch)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            self.diff_epochs.remove(&oldest);
            self.diffs.remove(&oldest);
        }
    }

    fn change_exists(&self, key: &GitSelectionKey) -> bool {
        if self.is_lifecycle_conflict(&key.path) {
            return false;
        }
        self.status.as_ref().is_some_and(|status| {
            status
                .changes
                .iter()
                .flat_map(change_selection_keys)
                .any(|candidate| candidate == *key)
        })
    }

    fn reconcile_change_selection(&mut self) {
        let valid = self
            .status
            .as_ref()
            .into_iter()
            .flat_map(|status| status.changes.iter())
            .filter(|change| !self.is_lifecycle_conflict(&change.path))
            .flat_map(change_selection_keys)
            .collect::<BTreeSet<_>>();
        self.selected_changes.retain(|key| valid.contains(key));
    }

    fn reconcile_path_selection(&mut self, selected_paths: BTreeSet<String>) {
        let available_paths = self
            .status
            .as_ref()
            .into_iter()
            .flat_map(|status| status.changes.iter())
            .filter(|change| !self.is_lifecycle_conflict(&change.path))
            .map(|change| normalize_path(&change.path))
            .collect::<BTreeSet<_>>();
        if available_paths.is_empty() {
            self.selected_changes.clear();
            self.change_selection_seeded = false;
            return;
        }
        let retained_paths = if self.change_selection_seeded {
            selected_paths
                .intersection(&available_paths)
                .cloned()
                .collect::<BTreeSet<_>>()
        } else {
            self.change_selection_seeded = true;
            available_paths
        };
        self.selected_changes = self
            .status
            .as_ref()
            .into_iter()
            .flat_map(|status| status.changes.iter())
            .filter(|change| !self.is_lifecycle_conflict(&change.path))
            .filter(|change| retained_paths.contains(&normalize_path(&change.path)))
            .flat_map(change_selection_keys)
            .collect();
    }

    fn selected_path_set(&self) -> BTreeSet<String> {
        self.selected_changes
            .iter()
            .map(|key| normalize_path(&key.path))
            .collect()
    }

    fn rebuild_change_tree(&mut self) {
        self.change_tree_root = build_git_tree(
            self.status
                .as_ref()
                .map(|status| status.changes.as_slice())
                .unwrap_or_default(),
            Some(&self.lifecycle_conflict_paths),
        );
        let next_paths = collect_git_directory_paths(&self.change_tree_root);
        if next_paths != self.change_directory_paths {
            self.expanded_change_directories = next_paths.clone();
        }
        self.change_directory_paths = next_paths;
        self.rebuild_change_tree_rows();
    }

    fn rebuild_change_tree_rows(&mut self) {
        self.change_tree_rows.clear();
        flatten_git_tree(
            &self.change_tree_root,
            0,
            &self.expanded_change_directories,
            &mut self.change_tree_rows,
        );
        self.touch_presentation();
    }

    fn rebuild_commit_tree(&mut self) {
        self.commit_tree_root = build_git_tree(&self.commit_tree_changes, None);
        self.commit_directory_paths = collect_git_directory_paths(&self.commit_tree_root);
        self.expanded_commit_directories = self.commit_directory_paths.clone();
        self.rebuild_commit_tree_rows();
    }

    fn rebuild_commit_tree_rows(&mut self) {
        self.commit_tree_rows.clear();
        flatten_git_tree(
            &self.commit_tree_root,
            0,
            &self.expanded_commit_directories,
            &mut self.commit_tree_rows,
        );
        self.touch_presentation();
    }

    fn clear_commit_tree(&mut self) {
        self.commit_tree_changes.clear();
        self.commit_tree_root = GitTreeNode::default();
        self.commit_tree_rows.clear();
        self.commit_directory_paths.clear();
        self.expanded_commit_directories.clear();
        self.touch_presentation();
    }

    fn rebuild_change_row_index(&mut self) {
        self.change_row_index.clear();
        let Some(status) = self.status.as_ref() else {
            return;
        };
        for (index, change) in status.changes.iter().enumerate() {
            if self
                .lifecycle_conflict_paths
                .contains(&normalize_path(&change.path))
            {
                continue;
            }
            if self.change_row_index.len() >= GIT_CHANGE_MAX_ROWS {
                break;
            }
            if change.staged {
                self.change_row_index.push((index, true));
            }
            if change.unstaged && self.change_row_index.len() < GIT_CHANGE_MAX_ROWS {
                self.change_row_index.push((index, false));
            }
        }
    }

    pub fn is_lifecycle_conflict_path(&self, path: &str) -> bool {
        self.is_lifecycle_conflict(path)
    }

    pub fn is_conflict_path(&self, path: &str) -> bool {
        let normalized = normalize_path(path);
        if self.lifecycle_conflict_paths.contains(&normalized) {
            return true;
        }
        self.status.as_ref().is_some_and(|status| {
            status.changes.iter().any(|change| {
                change.kind == GitChangeKind::Unmerged && normalize_path(&change.path) == normalized
            })
        })
    }

    fn is_lifecycle_conflict(&self, path: &str) -> bool {
        self.lifecycle_conflict_paths
            .contains(&normalize_path(path))
    }

    fn touch_presentation(&mut self) {
        self.presentation_revision = self.presentation_revision.saturating_add(1).max(1);
    }
}

fn build_git_tree(changes: &[GitChange], excluded_paths: Option<&BTreeSet<String>>) -> GitTreeNode {
    let mut root = GitTreeNode::default();
    for (change_index, change) in changes
        .iter()
        .enumerate()
        .filter(|(_, change)| {
            excluded_paths.is_none_or(|paths| !paths.contains(&normalize_path(&change.path)))
        })
        .take(GIT_CHANGE_MAX_ROWS)
    {
        let path = normalize_path(&change.path);
        let parts = path.split('/').filter(|part| !part.is_empty());
        let mut current = &mut root;
        let mut current_path = String::new();
        for part in parts {
            current_path = if current_path.is_empty() {
                part.to_string()
            } else {
                format!("{current_path}/{part}")
            };
            current = current
                .children
                .entry(part.to_string())
                .or_insert_with(|| GitTreeNode {
                    name: part.to_string(),
                    path: current_path.clone(),
                    change_index: None,
                    children: BTreeMap::new(),
                });
        }
        if !current.path.is_empty() {
            current.change_index = Some(change_index);
        }
    }
    root
}

fn collect_git_directory_paths(root: &GitTreeNode) -> BTreeSet<String> {
    fn collect(node: &GitTreeNode, paths: &mut BTreeSet<String>) {
        for child in node.children.values() {
            if !child.children.is_empty() {
                paths.insert(child.path.clone());
                collect(child, paths);
            }
        }
    }

    let mut paths = BTreeSet::new();
    collect(root, &mut paths);
    paths
}

fn flatten_git_tree(
    node: &GitTreeNode,
    depth: usize,
    expanded_directories: &BTreeSet<String>,
    rows: &mut Vec<GitTreeRow>,
) {
    for child in node
        .children
        .values()
        .filter(|child| !child.children.is_empty())
    {
        let mut chain = vec![child];
        let mut visible = child;
        loop {
            let mut directory_children = visible
                .children
                .values()
                .filter(|candidate| !candidate.children.is_empty());
            let Some(next) = directory_children.next() else {
                break;
            };
            if directory_children.next().is_some()
                || visible.children.len() != 1
                || visible.change_index.is_some()
            {
                break;
            }
            chain.push(next);
            visible = next;
        }
        let paths = chain
            .iter()
            .map(|segment| segment.path.clone())
            .collect::<Vec<_>>();
        let expanded = paths.iter().all(|path| expanded_directories.contains(path));
        rows.push(GitTreeRow {
            id: format!("git-directory:{}", visible.path),
            kind: GitTreeRowKind::Directory,
            path: visible.path.clone(),
            segments: chain
                .iter()
                .map(|segment| GitTreeSegment {
                    name: segment.name.clone(),
                    path: segment.path.clone(),
                })
                .collect(),
            depth,
            expanded,
            change_index: None,
        });
        if expanded {
            flatten_git_tree(visible, depth.saturating_add(1), expanded_directories, rows);
        }
    }

    for child in node
        .children
        .values()
        .filter(|child| child.children.is_empty() && child.change_index.is_some())
    {
        rows.push(GitTreeRow {
            id: format!("git-file:{}", child.path),
            kind: GitTreeRowKind::File,
            path: child.path.clone(),
            segments: vec![GitTreeSegment {
                name: child.name.clone(),
                path: child.path.clone(),
            }],
            depth,
            expanded: false,
            change_index: child.change_index,
        });
    }
}

fn toggle_directories(expanded: &mut BTreeSet<String>, paths: &[String]) {
    let paths = paths
        .iter()
        .map(|path| normalize_path(path))
        .filter(|path| !path.is_empty())
        .collect::<Vec<_>>();
    if paths.is_empty() {
        return;
    }
    let all_expanded = paths.iter().all(|path| expanded.contains(path));
    for path in paths {
        if all_expanded {
            expanded.remove(&path);
        } else {
            expanded.insert(path);
        }
    }
}

fn toggle_all_directories(expanded: &mut BTreeSet<String>, available: &BTreeSet<String>) {
    if available.is_empty() {
        return;
    }
    if available.iter().all(|path| expanded.contains(path)) {
        expanded.clear();
    } else {
        *expanded = available.clone();
    }
}

pub fn mutation_scope(
    operation_id: impl Into<String>,
    kind: GitMutationKind,
    paths: Vec<String>,
    target: Option<String>,
) -> GitMutationScope {
    let paths = normalize_paths(paths);
    let destructive = matches!(
        kind,
        GitMutationKind::Revert
            | GitMutationKind::Push
            | GitMutationKind::MergeAbort
            | GitMutationKind::RebaseAbort
            | GitMutationKind::BranchCheckout
            | GitMutationKind::WorktreeMerge
            | GitMutationKind::WorktreeDiscard
            | GitMutationKind::StashDrop
            | GitMutationKind::StashClear
    );
    let noun = match kind {
        GitMutationKind::Stage => "Stage",
        GitMutationKind::Unstage => "Unstage",
        GitMutationKind::Revert => "Revert",
        GitMutationKind::Commit => "Commit",
        GitMutationKind::Amend => "Amend commit",
        GitMutationKind::Fetch => "Fetch",
        GitMutationKind::Pull => "Pull",
        GitMutationKind::Push => "Push",
        GitMutationKind::MergeContinue => "Continue merge",
        GitMutationKind::MergeAbort => "Abort merge",
        GitMutationKind::RebaseContinue => "Continue rebase",
        GitMutationKind::RebaseAbort => "Abort rebase",
        GitMutationKind::BranchCreate => "Create branch",
        GitMutationKind::BranchCheckout => "Checkout branch",
        GitMutationKind::WorktreeCreate => "Create worktree",
        GitMutationKind::WorktreeMerge => "Merge worktree",
        GitMutationKind::WorktreeDiscard => "Discard worktree",
        GitMutationKind::StashPush => "Stash changes",
        GitMutationKind::StashApply => "Apply stash",
        GitMutationKind::StashPop => "Pop stash",
        GitMutationKind::StashDrop => "Drop stash",
        GitMutationKind::StashClear => "Clear stashes",
        GitMutationKind::StashBranch => "Create branch from stash",
    };
    let confirmation_label = if paths.is_empty() {
        target
            .as_deref()
            .map(|target| format!("{noun} {target}"))
            .unwrap_or_else(|| noun.to_string())
    } else {
        format!("{noun} {} selected path(s)", paths.len())
    };
    GitMutationScope {
        operation_id: operation_id.into(),
        kind,
        paths,
        target,
        destructive,
        confirmation_label,
    }
}

fn change_selection_keys(change: &GitChange) -> impl Iterator<Item = GitSelectionKey> + '_ {
    [
        change.staged.then_some(GitSelectionKey {
            path: normalize_path(&change.path),
            staged: true,
        }),
        change.unstaged.then_some(GitSelectionKey {
            path: normalize_path(&change.path),
            staged: false,
        }),
    ]
    .into_iter()
    .flatten()
}

fn normalize_paths(paths: Vec<String>) -> Vec<String> {
    paths
        .into_iter()
        .map(|path| normalize_path(&path))
        .filter(|path| !path.is_empty())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn normalize_path(path: &str) -> String {
    path.trim()
        .replace('\\', "/")
        .trim_matches('/')
        .trim_start_matches("./")
        .to_string()
}

fn path_is_equal_or_descendant(candidate: &str, ancestor: &str) -> bool {
    candidate == ancestor
        || candidate
            .strip_prefix(ancestor)
            .is_some_and(|suffix| suffix.starts_with('/'))
}

fn replace_path_prefix(path: &str, source: &str, destination: &str) -> String {
    let path = normalize_path(path);
    if path == source {
        destination.to_string()
    } else {
        path.strip_prefix(source)
            .filter(|suffix| suffix.starts_with('/'))
            .map(|suffix| format!("{destination}{suffix}"))
            .unwrap_or(path)
    }
}

fn normalized_optional(value: String) -> Option<String> {
    let value = bounded_text(&value, 1_024);
    (!value.is_empty()).then_some(value)
}

fn bounded_text(value: &str, max_chars: usize) -> String {
    value.trim().chars().take(max_chars).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{
        GitChangeKind, GitCommitDetail, GitCommitFileChange, GitCommitSummary, GitDiffResponse,
    };

    fn status(workspace_id: &WorkspaceId) -> GitStatusSummary {
        GitStatusSummary {
            workspace_id: workspace_id.clone(),
            repo_path: "/redacted/repo".into(),
            branch: Some("main".into()),
            short_commit: Some("abc1234".into()),
            detached: false,
            dirty: true,
            staged_count: 1,
            unstaged_count: 1,
            untracked_count: 0,
            changes: vec![GitChange {
                path: "src/lib.rs".into(),
                original_path: None,
                kind: GitChangeKind::Modified,
                staged: true,
                unstaged: true,
                additions: 1,
                deletions: 1,
            }],
            active_operation: None,
            captured_at_ms: 1,
        }
    }

    fn commit_detail(
        workspace_id: &WorkspaceId,
        hash: &str,
        patch: Option<&str>,
    ) -> GitCommitDetail {
        GitCommitDetail {
            workspace_id: workspace_id.clone(),
            summary: GitCommitSummary {
                hash: hash.into(),
                short_hash: hash.chars().take(8).collect(),
                parents: Vec::new(),
                author_name: "Ada".into(),
                author_email: "ada@example.test".into(),
                authored_at_ms: Some(1_700_000_000_000),
                subject: format!("Commit {hash}"),
                refs: Vec::new(),
                ref_decorations: Vec::new(),
            },
            body: Some("Commit body".into()),
            files: vec![
                GitCommitFileChange {
                    path: "src/one.rs".into(),
                    original_path: None,
                    kind: GitChangeKind::Modified,
                    additions: 1,
                    deletions: 1,
                },
                GitCommitFileChange {
                    path: "src/two.rs".into(),
                    original_path: None,
                    kind: GitChangeKind::Added,
                    additions: 1,
                    deletions: 0,
                },
            ],
            patch: patch.map(str::to_string),
            patch_truncated: false,
        }
    }

    #[test]
    fn a_parked_presentation_restores_mode_filter_selection_and_expansions() {
        let workspace_id = WorkspaceId::new();
        let mut state = GitWorkbenchState::default();
        state.reset_workspace(workspace_id.clone());
        let ticket = state.begin_query(GitQueryKind::Status, "status").unwrap();
        state.apply_status(&ticket, status(&workspace_id));
        state.set_mode(GitWorkbenchMode::History);
        state.set_history_filter(GitHistoryFilter {
            ref_name: Some("main".into()),
            query: Some("fix".into()),
            ..GitHistoryFilter::default()
        });
        state.select_change(
            GitSelectionKey {
                path: "src/lib.rs".into(),
                staged: true,
            },
            false,
        );
        state.toggle_change_directories(&["src".to_string()]);
        state.select_commit("abc1234");
        let parked = state.presentation_snapshot();

        // Another scope shares the workspace and leaves a different view.
        state.set_mode(GitWorkbenchMode::Changes);
        state.set_history_filter(GitHistoryFilter::default());
        state.selected_changes.clear();
        state.toggle_change_directories(&["src".to_string()]);
        state.clear_commit_selection();

        assert!(state.restore_presentation(parked.clone()));
        assert_eq!(state.presentation_snapshot(), parked);
        assert_eq!(state.mode, GitWorkbenchMode::History);
        assert_eq!(state.history_filter.query.as_deref(), Some("fix"));
        assert_eq!(state.selected_paths(true), vec!["src/lib.rs".to_string()]);
        assert_eq!(state.selected_commit_hash.as_deref(), Some("abc1234"));
        // Restoring the same view again is a no-op.
        assert!(!state.restore_presentation(parked));
    }

    #[test]
    fn stale_query_cannot_overwrite_a_new_revision_epoch() {
        let workspace_id = WorkspaceId::new();
        let mut state = GitWorkbenchState::default();
        state.reset_workspace(workspace_id.clone());
        let ticket = state.begin_query(GitQueryKind::Status, "status").unwrap();
        state.invalidate_queries();
        assert!(!state.apply_status(&ticket, status(&workspace_id)));
        assert!(state.status.is_none());
    }

    #[test]
    fn history_filter_normalizes_search_fields_and_keeps_date_bounds() {
        let mut state = GitWorkbenchState::default();
        state.set_history_filter(GitHistoryFilter {
            ref_name: Some("  main  ".into()),
            all_branches: false,
            author: Some("  Ada  ".into()),
            query: Some("  deadbeef  ".into()),
            authored_after_ms: Some(1_700_000_000_000),
            authored_before_ms: Some(1_700_086_400_000),
        });

        assert_eq!(state.history_filter.ref_name.as_deref(), Some("main"));
        assert_eq!(state.history_filter.author.as_deref(), Some("Ada"));
        assert_eq!(state.history_filter.query.as_deref(), Some("deadbeef"));
        assert_eq!(
            state.history_filter.authored_after_ms,
            Some(1_700_000_000_000)
        );
        assert_eq!(
            state.history_filter.authored_before_ms,
            Some(1_700_086_400_000)
        );

        state.reset_workspace(WorkspaceId::new());
        assert_eq!(state.history_filter, GitHistoryFilter::default());
    }

    #[test]
    fn staged_and_unstaged_selection_are_distinct_and_scoped() {
        let workspace_id = WorkspaceId::new();
        let mut state = GitWorkbenchState::default();
        state.reset_workspace(workspace_id.clone());
        let ticket = state.begin_query(GitQueryKind::Status, "status").unwrap();
        state.apply_status(&ticket, status(&workspace_id));
        state.select_all(None);
        assert_eq!(state.selected_changes.len(), 2);
        assert_eq!(state.selected_paths(true), vec!["src/lib.rs"]);
        assert_eq!(state.selected_paths(false), vec!["src/lib.rs"]);
        assert_eq!(state.change_row_count(), 2);
        assert!(state.change_row(0).unwrap().1);
        assert!(!state.change_row(1).unwrap().1);
    }

    #[test]
    fn lifecycle_conflicts_precede_the_ordinary_tree_and_cannot_use_generic_stage_selection() {
        let workspace_id = WorkspaceId::new();
        let mut response = status(&workspace_id);
        response.changes = vec![
            GitChange {
                path: "src/conflict.rs".into(),
                original_path: None,
                kind: GitChangeKind::Unmerged,
                staged: false,
                unstaged: true,
                additions: 0,
                deletions: 0,
            },
            GitChange {
                path: "src/ordinary.rs".into(),
                original_path: None,
                kind: GitChangeKind::Modified,
                staged: false,
                unstaged: true,
                additions: 1,
                deletions: 0,
            },
        ];
        let mut state = GitWorkbenchState::default();
        state.reset_workspace(workspace_id);
        let ticket = state.begin_query(GitQueryKind::Status, "status").unwrap();
        assert!(state.apply_status(&ticket, response));

        assert!(state.set_lifecycle_conflict_paths(vec!["src/conflict.rs".into()]));
        let visible_paths = (0..state.change_tree_row_count())
            .filter_map(|index| state.change_tree_row(index))
            .map(|(row, _)| row.path.clone())
            .collect::<Vec<_>>();
        assert!(!visible_paths.iter().any(|path| path == "src/conflict.rs"));
        assert!(visible_paths.iter().any(|path| path == "src/ordinary.rs"));
        assert!(!state.select_path("src/conflict.rs", true));
        assert_eq!(state.selected_change_paths(), vec!["src/ordinary.rs"]);
        assert_eq!(
            state.path_selection_state(""),
            GitPathSelectionState::Checked
        );
    }

    #[test]
    fn change_tree_compacts_directories_and_selects_paths_like_tauri() {
        let workspace_id = WorkspaceId::new();
        let mut response = status(&workspace_id);
        response.changes = vec![
            GitChange {
                path: "src/generated/one.rs".into(),
                original_path: None,
                kind: GitChangeKind::Modified,
                staged: true,
                unstaged: true,
                additions: 2,
                deletions: 1,
            },
            GitChange {
                path: "src/generated/two.rs".into(),
                original_path: None,
                kind: GitChangeKind::Untracked,
                staged: false,
                unstaged: true,
                additions: 4,
                deletions: 0,
            },
            GitChange {
                path: "Cargo.toml".into(),
                original_path: None,
                kind: GitChangeKind::Modified,
                staged: false,
                unstaged: true,
                additions: 1,
                deletions: 1,
            },
        ];
        let mut state = GitWorkbenchState::default();
        state.reset_workspace(workspace_id);
        let ticket = state.begin_query(GitQueryKind::Status, "status").unwrap();
        assert!(state.apply_status(&ticket, response));

        assert_eq!(state.selected_path_count(), 3);
        assert_eq!(state.change_tree_row_count(), 4);
        let (directory, change) = state.change_tree_row(0).unwrap();
        assert_eq!(directory.kind, GitTreeRowKind::Directory);
        assert_eq!(
            directory
                .segments
                .iter()
                .map(|segment| segment.name.as_str())
                .collect::<Vec<_>>(),
            vec!["src", "generated"]
        );
        assert!(directory.expanded);
        assert!(change.is_none());

        let directory_paths = directory
            .segments
            .iter()
            .map(|segment| segment.path.clone())
            .collect::<Vec<_>>();
        state.toggle_change_directories(&directory_paths);
        assert_eq!(state.change_tree_row_count(), 2);
        state.toggle_change_directories(&directory_paths);
        assert_eq!(state.change_tree_row_count(), 4);

        assert!(state.select_path("src/generated/one.rs", false));
        assert_eq!(state.selected_path_count(), 2);
        assert_eq!(
            state.path_selection_state("src/generated"),
            GitPathSelectionState::Indeterminate
        );
        assert!(state.select_path_prefix("src/generated", false));
        assert_eq!(
            state.path_selection_state("src/generated"),
            GitPathSelectionState::Unchecked
        );
        assert_eq!(state.selected_change_paths(), vec!["Cargo.toml"]);
    }

    #[test]
    fn batch_path_selection_states_agree_with_the_single_path_form() {
        fn change(path: &str, staged: bool, unstaged: bool) -> GitChange {
            GitChange {
                path: path.into(),
                original_path: None,
                kind: GitChangeKind::Modified,
                staged,
                unstaged,
                additions: 1,
                deletions: 0,
            }
        }

        let workspace_id = WorkspaceId::new();
        let mut response = status(&workspace_id);
        response.changes = vec![
            change("src/generated/one.rs", true, true),
            change("src/generated/two.rs", false, true),
            change("src/lib.rs", true, true),
            change("docs/guide/intro.md", false, true),
            change("Cargo.toml", false, true),
            change("src/conflict.rs", false, true),
        ];
        let mut state = GitWorkbenchState::default();
        state.reset_workspace(workspace_id);
        let ticket = state.begin_query(GitQueryKind::Status, "status").unwrap();
        assert!(state.apply_status(&ticket, response));
        assert!(state.set_lifecycle_conflict_paths(vec!["src/conflict.rs".into()]));

        // The status is applied with every available change selected.
        assert_eq!(
            state.path_selection_states([String::new()]).get(""),
            Some(&GitPathSelectionState::Checked)
        );
        assert_batch_selection_matches_single(&state);

        assert!(state.select_path("src/generated/one.rs", false));
        assert_batch_selection_matches_single(&state);

        assert!(state.select_path_prefix("src", false));
        assert_eq!(
            state.path_selection_states(["src".to_string(), "src/generated".to_string()]),
            BTreeMap::from([
                ("src".to_string(), GitPathSelectionState::Unchecked),
                (
                    "src/generated".to_string(),
                    GitPathSelectionState::Unchecked
                ),
            ])
        );
        assert_batch_selection_matches_single(&state);

        state.select_all(None);
        assert_batch_selection_matches_single(&state);
        assert_eq!(
            state.path_selection_states([String::new()]).get(""),
            Some(&GitPathSelectionState::Checked)
        );
    }

    /// Answers for paths the batch form must agree with the single-path form
    /// on: the root, directories, files, a lifecycle conflict, unknown paths
    /// and spellings that need normalizing.
    fn assert_batch_selection_matches_single(state: &GitWorkbenchState) {
        let paths = [
            "",
            "src",
            "src/generated",
            "src/generated/one.rs",
            "src/generated/two.rs",
            "src/lib.rs",
            "src/conflict.rs",
            "docs",
            "docs/guide",
            "docs/guide/intro.md",
            "Cargo.toml",
            "src/gen",
            "missing",
            "./src/generated/",
            "/src/",
            "  src/lib.rs  ",
            "src/generated/one.rs/",
        ]
        .map(str::to_string);
        let batch = state.path_selection_states(paths.clone());
        assert_eq!(batch.len(), paths.len());
        for path in paths {
            assert_eq!(
                batch.get(&path).copied(),
                Some(state.path_selection_state(&path)),
                "path {path:?}"
            );
        }
    }

    #[test]
    fn an_empty_workbench_reports_every_path_as_unchecked_in_one_batch() {
        let state = GitWorkbenchState::default();
        assert_eq!(
            state.path_selection_states([
                String::new(),
                "src".to_string(),
                "./src/lib.rs".to_string()
            ]),
            BTreeMap::from([
                (String::new(), GitPathSelectionState::Unchecked),
                ("src".to_string(), GitPathSelectionState::Unchecked),
                ("./src/lib.rs".to_string(), GitPathSelectionState::Unchecked),
            ])
        );
    }

    #[test]
    fn file_rename_and_delete_remap_git_selection_immediately() {
        let workspace_id = WorkspaceId::new();
        let mut state = GitWorkbenchState::default();
        state.reset_workspace(workspace_id.clone());
        let ticket = state.begin_query(GitQueryKind::Status, "status").unwrap();
        assert!(state.apply_status(&ticket, status(&workspace_id)));
        state.select_all(None);

        state.move_path("src", "source");
        assert_eq!(state.selected_paths(true), vec!["source/lib.rs"]);
        assert_eq!(state.selected_paths(false), vec!["source/lib.rs"]);
        assert_eq!(state.change_row(0).unwrap().0.path, "source/lib.rs");

        state.delete_path("source");
        assert!(state.selected_changes.is_empty());
    }

    #[test]
    fn only_one_mutation_can_claim_the_ui_state_and_completion_invalidates_queries() {
        let workspace_id = WorkspaceId::new();
        let mut state = GitWorkbenchState::default();
        state.reset_workspace(workspace_id.clone());
        let before = state.revision_epoch();
        assert!(state.begin_mutation(mutation_scope(
            "op-1",
            GitMutationKind::Revert,
            vec!["src/lib.rs".into()],
            None,
        )));
        assert!(!state.begin_mutation(mutation_scope(
            "op-2",
            GitMutationKind::Push,
            Vec::new(),
            None,
        )));
        assert!(state.finish_mutation("op-1", Some(status(&workspace_id))));
        assert!(state.revision_epoch() > before);
        assert!(state.pending_mutation.is_none());
    }

    #[test]
    fn equal_length_diffs_receive_distinct_content_revisions() {
        let workspace_id = WorkspaceId::new();
        let apply = |diff: &str| {
            let mut state = GitWorkbenchState::default();
            state.reset_workspace(workspace_id.clone());
            let ticket = state.begin_query(GitQueryKind::Diff, "false:a.rs").unwrap();
            assert!(state.apply_diff(
                &ticket,
                GitDiffResponse {
                    workspace_id: workspace_id.clone(),
                    path: "a.rs".into(),
                    staged: false,
                    diff: diff.into(),
                    truncated: false,
                },
            ));
            state
                .diffs
                .get(&GitSelectionKey {
                    path: "a.rs".into(),
                    staged: false,
                })
                .unwrap()
                .revision
                .clone()
        };
        assert_ne!(apply("-one\n+two\n"), apply("-red\n+tan\n"));
    }

    #[test]
    fn diff_cache_is_lru_bounded_by_item_count() {
        let workspace_id = WorkspaceId::new();
        let mut state = GitWorkbenchState::default();
        state.reset_workspace(workspace_id.clone());
        for index in 0..GIT_DIFF_CACHE_ITEM_LIMIT {
            let path = format!("file-{index}.rs");
            let ticket = state
                .begin_query(GitQueryKind::Diff, format!("false:{path}"))
                .unwrap();
            assert!(state.apply_diff(
                &ticket,
                GitDiffResponse {
                    workspace_id: workspace_id.clone(),
                    path,
                    staged: false,
                    diff: format!(
                        "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1 +1 @@\n-{index}\n+next\n"
                    ),
                    truncated: false,
                },
            ));
        }
        let first = GitSelectionKey {
            path: "file-0.rs".into(),
            staged: false,
        };
        assert!(state.diff_mut(&first).is_some());

        let path = format!("file-{}.rs", GIT_DIFF_CACHE_ITEM_LIMIT);
        let ticket = state
            .begin_query(GitQueryKind::Diff, format!("false:{path}"))
            .unwrap();
        state.apply_diff(
            &ticket,
            GitDiffResponse {
                workspace_id,
                path,
                staged: false,
                diff: "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1 +1 @@\n-old\n+new\n".into(),
                truncated: false,
            },
        );
        assert_eq!(state.diffs.len(), GIT_DIFF_CACHE_ITEM_LIMIT);
        assert!(state.diffs.contains_key(&first));
        assert!(!state.diffs.contains_key(&GitSelectionKey {
            path: "file-1.rs".into(),
            staged: false,
        }));
    }

    #[test]
    fn commit_details_are_cached_per_hash_without_hijacking_the_selected_commit() {
        let workspace_id = WorkspaceId::new();
        let patch = concat!(
            "diff --git a/src/one.rs b/src/one.rs\n",
            "--- a/src/one.rs\n",
            "+++ b/src/one.rs\n",
            "@@ -1 +1 @@\n",
            "-old\n",
            "+new\n",
        );
        let mut state = GitWorkbenchState::default();
        state.reset_workspace(workspace_id.clone());
        state.select_commit("commit-a");
        let ticket_a = state
            .begin_query(GitQueryKind::CommitDetail, "commit-a")
            .unwrap();
        assert!(state.apply_commit_detail(
            &ticket_a,
            commit_detail(&workspace_id, "commit-a", Some(patch)),
        ));

        let ticket_b = state
            .begin_query(GitQueryKind::CommitDetail, "commit-b")
            .unwrap();
        assert!(state.apply_commit_detail(
            &ticket_b,
            commit_detail(&workspace_id, "commit-b", Some(patch)),
        ));
        assert_eq!(state.selected_commit_hash.as_deref(), Some("commit-a"));
        assert_eq!(
            state
                .commit_detail
                .as_ref()
                .map(|detail| detail.summary.hash.as_str()),
            Some("commit-a")
        );
        assert!(state.commit_detail_for("commit-a").is_some());
        assert!(state.commit_detail_for("commit-b").is_some());

        let metadata_ticket = state
            .begin_query(GitQueryKind::CommitDetail, "commit-a")
            .unwrap();
        assert!(state.apply_commit_detail(
            &metadata_ticket,
            commit_detail(&workspace_id, "commit-a", None),
        ));
        assert!(state.commit_patch_ready("commit-a"));
    }

    #[test]
    fn commit_patch_projection_collapses_and_focus_expands_files() {
        let workspace_id = WorkspaceId::new();
        let patch = concat!(
            "diff --git a/src/one.rs b/src/one.rs\n",
            "--- a/src/one.rs\n",
            "+++ b/src/one.rs\n",
            "@@ -1 +1 @@\n",
            "-old\n",
            "+new\n",
            "diff --git a/src/two.rs b/src/two.rs\n",
            "--- /dev/null\n",
            "+++ b/src/two.rs\n",
            "@@ -0,0 +1 @@\n",
            "+two\n",
        );
        let mut state = GitWorkbenchState::default();
        state.reset_workspace(workspace_id.clone());
        let ticket = state
            .begin_query(GitQueryKind::CommitDetail, "commit-a")
            .unwrap();
        assert!(state.apply_commit_detail(
            &ticket,
            commit_detail(&workspace_id, "commit-a", Some(patch)),
        ));

        assert_eq!(state.commit_preview_row_count("commit-a"), 7);
        let rows = state.commit_preview_window("commit-a", 0, 1);
        assert!(matches!(
            rows.as_slice(),
            [GitCommitPatchRow::FileHeader {
                path,
                additions: 1,
                deletions: 1,
                collapsed: false,
                ..
            }] if path == "src/one.rs"
        ));

        assert!(state.toggle_commit_file("commit-a", "src/one.rs"));
        assert_eq!(state.commit_preview_row_count("commit-a"), 4);
        assert_eq!(state.focus_commit_file("commit-a", "src/one.rs"), Some(0));
        assert_eq!(state.commit_preview_row_count("commit-a"), 7);
        assert_eq!(state.focus_commit_file("commit-a", "src/two.rs"), Some(4));
    }

    #[test]
    fn commit_split_view_zips_delete_runs_with_the_add_run_that_follows() {
        let workspace_id = WorkspaceId::new();
        let patch = concat!(
            "diff --git a/src/one.rs b/src/one.rs\n",
            "--- a/src/one.rs\n",
            "+++ b/src/one.rs\n",
            "@@ -1,4 +1,3 @@\n",
            " context\n",
            "-old one\n",
            "-old two\n",
            "+new one\n",
            " tail\n",
            "diff --git a/src/two.rs b/src/two.rs\n",
            "--- /dev/null\n",
            "+++ b/src/two.rs\n",
            "@@ -0,0 +1 @@\n",
            "+two\n",
        );
        let mut state = GitWorkbenchState::default();
        state.reset_workspace(workspace_id.clone());
        let ticket = state
            .begin_query(GitQueryKind::CommitDetail, "commit-a")
            .unwrap();
        assert!(state.apply_commit_detail(
            &ticket,
            commit_detail(&workspace_id, "commit-a", Some(patch)),
        ));

        // Unified: header + (hunk, context, delete, delete, add, context) + header + (hunk, add).
        assert_eq!(state.commit_preview_row_count("commit-a"), 10);
        assert_eq!(
            state.commit_view_options("commit-a"),
            GitCommitViewOptions::default()
        );

        assert!(state.set_commit_view_options(
            "commit-a",
            GitCommitViewOptions {
                split_view: true,
                wrap_lines: true,
            },
        ));
        // Split: the two deletes zip against the single add, so the file's six
        // patch rows project onto five aligned rows.
        assert_eq!(state.commit_preview_row_count("commit-a"), 9);
        let rows = state.commit_preview_window("commit-a", 0, 9);
        assert!(matches!(
            rows.as_slice(),
            [
                GitCommitPatchRow::FileHeader { .. },
                GitCommitPatchRow::Diff(_),
                GitCommitPatchRow::SplitDiff {
                    left: Some(_),
                    right: Some(_)
                },
                GitCommitPatchRow::SplitDiff {
                    left: Some(_),
                    right: Some(_)
                },
                GitCommitPatchRow::SplitDiff {
                    left: Some(_),
                    right: None
                },
                GitCommitPatchRow::SplitDiff {
                    left: Some(_),
                    right: Some(_)
                },
                GitCommitPatchRow::FileHeader { .. },
                GitCommitPatchRow::Diff(_),
                GitCommitPatchRow::SplitDiff {
                    left: None,
                    right: Some(_)
                },
            ]
        ));

        // Toggling back restores the unified projection.
        assert!(state.set_commit_view_options(
            "commit-a",
            GitCommitViewOptions {
                split_view: false,
                wrap_lines: true,
            },
        ));
        assert_eq!(state.commit_preview_row_count("commit-a"), 10);
    }

    #[test]
    fn commit_preview_collapses_and_expands_every_file_at_once() {
        let workspace_id = WorkspaceId::new();
        let patch = concat!(
            "diff --git a/src/one.rs b/src/one.rs\n",
            "--- a/src/one.rs\n",
            "+++ b/src/one.rs\n",
            "@@ -1 +1 @@\n",
            "-old\n",
            "+new\n",
            "diff --git a/src/two.rs b/src/two.rs\n",
            "--- /dev/null\n",
            "+++ b/src/two.rs\n",
            "@@ -0,0 +1 @@\n",
            "+two\n",
        );
        let mut state = GitWorkbenchState::default();
        state.reset_workspace(workspace_id.clone());
        let ticket = state
            .begin_query(GitQueryKind::CommitDetail, "commit-a")
            .unwrap();
        assert!(state.apply_commit_detail(
            &ticket,
            commit_detail(&workspace_id, "commit-a", Some(patch)),
        ));

        assert!(!state.commit_all_files_collapsed("commit-a"));
        assert!(state.set_all_commit_files_collapsed("commit-a", true));
        assert!(state.commit_all_files_collapsed("commit-a"));
        assert_eq!(state.commit_preview_row_count("commit-a"), 2);
        assert!(!state.set_all_commit_files_collapsed("commit-a", true));
        assert!(state.set_all_commit_files_collapsed("commit-a", false));
        assert!(!state.commit_all_files_collapsed("commit-a"));
        assert_eq!(state.commit_preview_row_count("commit-a"), 7);
    }

    #[test]
    fn stashes_are_ticket_fenced_oid_keyed_and_preserve_presentation_scope() {
        let workspace_id = WorkspaceId::new();
        let mut state = GitWorkbenchState::default();
        state.reset_workspace(workspace_id.clone());

        let stale_ticket = state.begin_query(GitQueryKind::Stashes, "stashes").unwrap();
        let fresh_ticket = state.begin_query(GitQueryKind::Stashes, "stashes").unwrap();
        let entry_a = GitStashEntry {
            reference: "stash@{0}".into(),
            oid: Some("oid-aaa".into()),
            summary: "On main: stash a".into(),
            branch: Some("main".into()),
            created_at_ms: Some(1_700_000_000_000),
        };
        let entry_b = GitStashEntry {
            reference: "stash@{1}".into(),
            oid: Some("oid-bbb".into()),
            summary: "WIP on feat/x: stash b".into(),
            branch: Some("feat/x".into()),
            created_at_ms: Some(1_699_000_000_000),
        };
        assert!(!state.apply_stashes(&stale_ticket, vec![entry_a.clone()]));
        assert!(state.apply_stashes(&fresh_ticket, vec![entry_a.clone(), entry_b.clone()]));
        assert_eq!(state.stashes.len(), 2);

        state.set_mode(GitWorkbenchMode::Stashes);
        state.select_stash("oid-aaa");
        let detail_ticket = state
            .begin_query(GitQueryKind::StashDetail, "oid-aaa")
            .unwrap();
        let patch = concat!(
            "diff --git a/src/lib.rs b/src/lib.rs\n",
            "--- a/src/lib.rs\n",
            "+++ b/src/lib.rs\n",
            "@@ -1 +1 @@\n",
            "-old\n",
            "+new\n",
        );
        assert!(state.apply_stash_detail(
            &detail_ticket,
            GitStashDetail {
                workspace_id: workspace_id.clone(),
                entry: entry_a,
                files: vec![GitCommitFileChange {
                    path: "src/lib.rs".into(),
                    original_path: None,
                    kind: GitChangeKind::Modified,
                    additions: 1,
                    deletions: 1,
                }],
                patch: Some(patch.into()),
                patch_truncated: false,
            },
        ));
        assert!(state.stash_patch_ready("oid-aaa"));
        assert_eq!(state.stash_tree_row_count(), 2); // src dir + lib.rs

        let parked = state.presentation_snapshot();
        assert_eq!(parked.mode, GitWorkbenchMode::Stashes);
        assert_eq!(parked.selected_stash_id.as_deref(), Some("oid-aaa"));

        // Pushing a newer stash shifts oid-aaa to stash@{1}; cached detail must follow.
        let entry_c = GitStashEntry {
            reference: "stash@{0}".into(),
            oid: Some("oid-ccc".into()),
            summary: "On main: stash c".into(),
            branch: Some("main".into()),
            created_at_ms: Some(1_701_000_000_000),
        };
        let mut shifted_a = state.stash_by_id("oid-aaa").unwrap().clone();
        shifted_a.reference = "stash@{1}".into();
        state.replace_stashes(vec![entry_c, shifted_a, entry_b.clone()]);
        assert_eq!(
            state
                .stash_detail_for("oid-aaa")
                .map(|detail| detail.entry.reference.as_str()),
            Some("stash@{1}")
        );

        // Dropping oid-aaa removes its cached detail and clears selection.
        state.replace_stashes(vec![entry_b]);
        assert!(state.selected_stash_id.is_none());
        assert!(state.stash_detail_for("oid-aaa").is_none());
    }

    #[test]
    fn diff_document_preserves_raw_patch_and_detects_conflict_paths() {
        let workspace_id = WorkspaceId::new();
        let mut state = GitWorkbenchState::default();
        state.reset_workspace(workspace_id.clone());

        let patch = concat!(
            "diff --git a/src/lib.rs b/src/lib.rs\n",
            "--- a/src/lib.rs\n",
            "+++ b/src/lib.rs\n",
            "@@ -1 +1 @@\n",
            "-old\n",
            "+new\n",
        );
        let doc = GitDiffDocument::new("src/lib.rs", false, "rev-1", patch, false);
        assert_eq!(doc.raw_diff.as_ref(), patch);
        assert!(doc.estimated_bytes() >= patch.len());

        let status_ticket = state.begin_query(GitQueryKind::Status, "status").unwrap();
        let mut response = status(&workspace_id);
        response.changes = vec![GitChange {
            path: "src/merged.rs".into(),
            original_path: None,
            kind: GitChangeKind::Unmerged,
            staged: false,
            unstaged: true,
            additions: 0,
            deletions: 0,
        }];
        assert!(state.apply_status(&status_ticket, response));
        assert!(state.is_conflict_path("src/merged.rs"));
        assert!(!state.is_lifecycle_conflict_path("src/merged.rs"));
        assert!(!state.is_conflict_path("src/clean.rs"));

        assert!(state.set_lifecycle_conflict_paths(vec!["src/worktree.rs".into()]));
        assert!(state.is_conflict_path("src/worktree.rs"));
        assert!(state.is_lifecycle_conflict_path("src/worktree.rs"));
    }
}
