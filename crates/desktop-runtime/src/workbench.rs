use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use base64::Engine as _;
use vibex_core::{
    FILE_WRITE_BYTES_MAX_CHUNK_BYTES, FileHexSliceRequest, FileHexSliceResponse,
    FileLinesWindowRequest, FileLinesWindowResponse, FileMutationRequest, FileReadRequest,
    FileReadResponse, FileSearchRequest, FileSearchResult, FileTreeEntry, FileTreeRequest,
    FileWriteBytesRequest, FileWriteBytesResponse, FileWriteRequest, GitApplyPatchMode,
    GitApplyPatchRequest, GitBlameRequest, GitBlameResponse, GitBranchCheckoutRequest,
    GitBranchCreateRequest, GitBranchDeleteRequest, GitBranchListResponse, GitBranchRenameRequest,
    GitCommitDetail, GitCommitDetailRequest, GitCommitRequest, GitCommitResult, GitDiffRequest,
    GitDiffResponse, GitHistoryRequest, GitHistoryResponse, GitMergeRequest, GitMergeResult,
    GitRebaseRequest, GitRebaseResult, GitRemoteActionRequest, GitRemoteActionResult,
    GitStageRequest, GitStashAction, GitStashDetail, GitStashDetailRequest, GitStashRequest,
    GitStashResult, GitStatusSummary, VibexError, VibexResult, WorkspaceId, WorkspaceRecord,
};
use vibex_db::{GitSnapshotRepository, WorkspaceRepository};
use vibex_fs::{
    MAX_MENTION_INDEX_ENTRIES, MAX_NATIVE_TREE_ENTRIES, MAX_NATIVE_TREE_PREFETCH_ENTRIES,
    MentionFileEntry, WorkspaceFileService,
};

use crate::{FileHandle, GitHandle};

const MENTION_INDEX_FRESH_TTL: Duration = Duration::from_secs(10);
const MENTION_INDEX_STALE_TTL: Duration = Duration::from_secs(60);
const MENTION_INDEX_MAX_DEPTH: u32 = 8;
const MENTION_CACHE_MAX_WORKSPACES: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    modified: Option<SystemTime>,
    len: u64,
}

impl FileStamp {
    fn of(path: &Path) -> Option<Self> {
        let metadata = fs::metadata(path).ok()?;
        Some(Self {
            modified: metadata.modified().ok(),
            len: metadata.len(),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WorkspaceStamps {
    root: Option<FileStamp>,
    gitignore: Option<FileStamp>,
    exclude: Option<FileStamp>,
}

impl WorkspaceStamps {
    fn of(root: &Path) -> Self {
        Self {
            root: FileStamp::of(root),
            gitignore: FileStamp::of(&root.join(".gitignore")),
            exclude: FileStamp::of(&root.join(".git").join("info").join("exclude")),
        }
    }

    fn ignore_matches(&self, other: &Self) -> bool {
        self.gitignore == other.gitignore && self.exclude == other.exclude
    }
}

struct MentionWorkspaceCacheEntry {
    service: Arc<WorkspaceFileService>,
    stamps: WorkspaceStamps,
    entries: Arc<Vec<MentionFileEntry>>,
    built_at: Instant,
    refreshing: bool,
}

#[derive(Default)]
pub(crate) struct MentionFileIndexCache {
    workspaces: Mutex<HashMap<WorkspaceId, MentionWorkspaceCacheEntry>>,
}

impl MentionFileIndexCache {
    fn invalidate(&self, workspace_id: &WorkspaceId) {
        let mut cache = self
            .workspaces
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        cache.remove(workspace_id);
    }

    fn invalidate_if_path_missing(&self, workspace_id: &WorkspaceId, path: &str) {
        let mut cache = self
            .workspaces
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let missing = cache
            .get(workspace_id)
            .is_some_and(|entry| !entry.entries.iter().any(|item| item.path == path));
        if missing {
            cache.remove(workspace_id);
        }
    }

    fn store(&self, workspace_id: WorkspaceId, entry: MentionWorkspaceCacheEntry) {
        let mut cache = self
            .workspaces
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !cache.contains_key(&workspace_id)
            && cache.len() >= MENTION_CACHE_MAX_WORKSPACES
            && let Some(oldest_key) = cache
                .iter()
                .min_by_key(|(_, cached)| cached.built_at)
                .map(|(key, _)| key.clone())
        {
            cache.remove(&oldest_key);
        }
        cache.insert(workspace_id, entry);
    }
}

struct RefreshGuard {
    cache: Arc<MentionFileIndexCache>,
    workspace_id: WorkspaceId,
}

impl Drop for RefreshGuard {
    fn drop(&mut self) {
        let mut cache = self
            .cache
            .workspaces
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(entry) = cache.get_mut(&self.workspace_id) {
            entry.refreshing = false;
        }
    }
}

impl FileHandle {
    pub fn list_tree(&self, request: &FileTreeRequest) -> VibexResult<Vec<FileTreeEntry>> {
        self.service(&request.workspace_id)?.list_tree(request)
    }

    pub fn list_native_tree(&self, request: &FileTreeRequest) -> VibexResult<Vec<FileTreeEntry>> {
        let max_depth = request.max_depth.unwrap_or(2);
        let limit = if max_depth <= 1 {
            MAX_NATIVE_TREE_ENTRIES
        } else {
            MAX_NATIVE_TREE_PREFETCH_ENTRIES
        };
        self.service(&request.workspace_id)?
            .list_tree_with_limit(request, limit)
    }

    /// Returns a cached breadth-first workspace file index for composer `@` mentions.
    ///
    /// Fresh hits return in memory without opening SQLite or reading directories.
    /// Moderately stale entries return immediately while refreshing in the background.
    pub(crate) fn mention_index(
        &self,
        workspace_id: &WorkspaceId,
    ) -> VibexResult<Arc<Vec<MentionFileEntry>>> {
        let cached = {
            let cache = self
                .mention_cache
                .workspaces
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            cache.get(workspace_id).map(|entry| {
                (
                    entry.service.clone(),
                    entry.stamps,
                    entry.entries.clone(),
                    entry.built_at,
                    entry.refreshing,
                )
            })
        };

        if let Some((service, stamps, entries, built_at, refreshing)) = cached {
            let current_stamps = WorkspaceStamps::of(service.root());
            if current_stamps == stamps {
                let age = Instant::now().saturating_duration_since(built_at);
                if age < MENTION_INDEX_FRESH_TTL {
                    return Ok(entries);
                }
                if age < MENTION_INDEX_STALE_TTL {
                    if !refreshing {
                        self.spawn_mention_index_refresh(workspace_id.clone());
                    }
                    return Ok(entries);
                }
            }
        }

        self.rebuild_mention_index(workspace_id)
    }

    /// Lists direct children of `relative_dir` for scoped `@dir/` mentions,
    /// reusing the cached `WorkspaceFileService` when its ignore rules are unchanged.
    pub(crate) fn mention_dir(
        &self,
        workspace_id: &WorkspaceId,
        relative_dir: &str,
    ) -> VibexResult<Vec<MentionFileEntry>> {
        let cached = {
            let cache = self
                .mention_cache
                .workspaces
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            cache
                .get(workspace_id)
                .map(|entry| (entry.service.clone(), entry.stamps))
        };
        if let Some((service, stamps)) = cached
            && WorkspaceStamps::of(service.root()).ignore_matches(&stamps)
        {
            return service.list_mention_dir(relative_dir);
        }
        self.service(workspace_id)?.list_mention_dir(relative_dir)
    }

    fn rebuild_mention_index(
        &self,
        workspace_id: &WorkspaceId,
    ) -> VibexResult<Arc<Vec<MentionFileEntry>>> {
        let service = Arc::new(self.service(workspace_id)?);
        let stamps = WorkspaceStamps::of(service.root());
        let entries = Arc::new(
            service.list_mention_index(MENTION_INDEX_MAX_DEPTH, MAX_MENTION_INDEX_ENTRIES)?,
        );
        self.mention_cache.store(
            workspace_id.clone(),
            MentionWorkspaceCacheEntry {
                service,
                stamps,
                entries: entries.clone(),
                built_at: Instant::now(),
                refreshing: false,
            },
        );
        Ok(entries)
    }

    fn spawn_mention_index_refresh(&self, workspace_id: WorkspaceId) {
        let should_spawn = {
            let mut cache = self
                .mention_cache
                .workspaces
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            match cache.get_mut(&workspace_id) {
                Some(entry) if !entry.refreshing => {
                    entry.refreshing = true;
                    true
                }
                _ => false,
            }
        };
        if !should_spawn {
            return;
        }
        let handle = self.clone();
        let thread_workspace_id = workspace_id.clone();
        let spawned = std::thread::Builder::new()
            .name("vibex-mention-index-refresh".to_string())
            .spawn(move || {
                let _guard = RefreshGuard {
                    cache: handle.mention_cache.clone(),
                    workspace_id: thread_workspace_id.clone(),
                };
                let _ = handle.rebuild_mention_index(&thread_workspace_id);
            });
        if spawned.is_err() {
            let mut cache = self
                .mention_cache
                .workspaces
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(entry) = cache.get_mut(&workspace_id) {
                entry.refreshing = false;
            }
        }
    }

    pub fn read(&self, request: &FileReadRequest) -> VibexResult<FileReadResponse> {
        self.service(&request.workspace_id)?.read_file(request)
    }

    pub fn read_hex_slice(
        &self,
        request: &FileHexSliceRequest,
    ) -> VibexResult<FileHexSliceResponse> {
        self.service(&request.workspace_id)?
            .read_file_hex_slice(request)
    }

    pub fn read_lines_window(
        &self,
        request: &FileLinesWindowRequest,
    ) -> VibexResult<FileLinesWindowResponse> {
        self.service(&request.workspace_id)?
            .read_file_lines_window(request)
    }

    pub fn read_bytes(
        &self,
        workspace_id: &WorkspaceId,
        path: &str,
        max_bytes: usize,
    ) -> VibexResult<Vec<u8>> {
        self.service(workspace_id)?
            .read_bytes(workspace_id, path, max_bytes)
    }

    pub fn write(&self, request: &FileWriteRequest) -> VibexResult<FileReadResponse> {
        let response = self.service(&request.workspace_id)?.write_file(request)?;
        if request.create_if_missing {
            self.mention_cache
                .invalidate_if_path_missing(&request.workspace_id, &response.path);
        }
        if let Some(hooks) = &self.plugin_hooks {
            hooks.dispatch_background(
                "workspace.file.saved",
                serde_json::json!({
                    "workspaceId": request.workspace_id.as_str(),
                    "path": response.path,
                    "revision": response.content_revision,
                }),
            );
        }
        Ok(response)
    }

    pub fn write_bytes(
        &self,
        request: &FileWriteBytesRequest,
    ) -> VibexResult<FileWriteBytesResponse> {
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(request.bytes_base64.trim())
            .map_err(|error| {
                VibexError::validation(
                    "file_write_bytes_invalid_base64",
                    "binary file payload is not valid base64",
                )
                .with_diagnostic("error", error.to_string())
            })?;
        if decoded.len() > FILE_WRITE_BYTES_MAX_CHUNK_BYTES {
            return Err(VibexError::capability(
                "file_write_bytes_chunk_too_large",
                "binary file write chunk exceeds maximum chunk size",
            )
            .with_diagnostic("chunkBytes", decoded.len().to_string())
            .with_diagnostic("limitBytes", FILE_WRITE_BYTES_MAX_CHUNK_BYTES.to_string()));
        }
        let response = self.service(&request.workspace_id)?.write_bytes(
            &request.workspace_id,
            &request.path,
            &decoded,
            request.offset,
            request.truncate,
            request.create_if_missing,
            request.overwrite,
        )?;
        if request.create_if_missing && request.offset == 0 {
            self.mention_cache
                .invalidate_if_path_missing(&request.workspace_id, &response.path);
        }
        Ok(response)
    }

    pub fn create_directory(&self, request: &FileMutationRequest) -> VibexResult<FileTreeEntry> {
        let entry = self
            .service(&request.workspace_id)?
            .create_directory(request)?;
        self.mention_cache.invalidate(&request.workspace_id);
        Ok(entry)
    }

    pub fn copy(&self, request: &FileMutationRequest) -> VibexResult<FileTreeEntry> {
        let entry = self.service(&request.workspace_id)?.copy_path(request)?;
        self.mention_cache.invalidate(&request.workspace_id);
        Ok(entry)
    }

    pub fn rename(&self, request: &FileMutationRequest) -> VibexResult<FileTreeEntry> {
        let entry = self.service(&request.workspace_id)?.rename_path(request)?;
        self.mention_cache.invalidate(&request.workspace_id);
        Ok(entry)
    }

    pub fn delete(&self, request: &FileMutationRequest) -> VibexResult<()> {
        self.service(&request.workspace_id)?.delete_path(request)?;
        self.mention_cache.invalidate(&request.workspace_id);
        Ok(())
    }

    pub fn search(&self, request: &FileSearchRequest) -> VibexResult<Vec<FileSearchResult>> {
        self.service(&request.workspace_id)?.search(request)
    }

    pub fn resolve_existing_path(
        &self,
        workspace_id: &WorkspaceId,
        path: &str,
    ) -> VibexResult<PathBuf> {
        self.service(workspace_id)?
            .resolve_existing_path(workspace_id, path)
    }

    fn service(&self, workspace_id: &WorkspaceId) -> VibexResult<WorkspaceFileService> {
        let connection = self.db_pool.open()?;
        let (_, workspace) =
            WorkspaceRepository::get(&connection, workspace_id)?.ok_or_else(|| {
                VibexError::validation("workspace_not_found", "workspace was not found")
            })?;
        WorkspaceFileService::new(workspace.root_path, workspace_id.clone())
    }
}

#[derive(Debug)]
struct GitMutationClaim {
    claims: Arc<Mutex<BTreeSet<String>>>,
    key: String,
}

impl GitMutationClaim {
    fn claim(
        claims: Arc<Mutex<BTreeSet<String>>>,
        workspace_id: &WorkspaceId,
    ) -> VibexResult<Self> {
        let key = workspace_id.as_str().to_string();
        let mut active = claims
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !active.insert(key.clone()) {
            return Err(VibexError::conflict(
                "git_mutation_in_progress",
                "another Git mutation is already in progress for this workspace",
            )
            .with_diagnostic("workspaceId", workspace_id.as_str()));
        }
        drop(active);
        Ok(Self { claims, key })
    }
}

impl Drop for GitMutationClaim {
    fn drop(&mut self) {
        self.claims
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&self.key);
    }
}

impl GitHandle {
    pub fn status(&self, workspace_id: &WorkspaceId) -> VibexResult<GitStatusSummary> {
        let connection = self.db_pool.open()?;
        let workspace = workspace_record(&connection, workspace_id)?.1;
        let status = vibex_git::status(workspace.id, &workspace.root_path)?;
        persist_git_snapshot(&connection, &status)?;
        Ok(status)
    }

    pub fn diff(&self, request: &GitDiffRequest) -> VibexResult<GitDiffResponse> {
        let connection = self.db_pool.open()?;
        let workspace = workspace_record(&connection, &request.workspace_id)?.1;
        vibex_git::diff(&workspace.root_path, request)
    }

    pub fn history(&self, request: &GitHistoryRequest) -> VibexResult<GitHistoryResponse> {
        let connection = self.db_pool.open()?;
        let workspace = workspace_record(&connection, &request.workspace_id)?.1;
        vibex_git::history(&workspace.root_path, request)
    }

    pub fn commit_detail(&self, request: &GitCommitDetailRequest) -> VibexResult<GitCommitDetail> {
        let connection = self.db_pool.open()?;
        let workspace = workspace_record(&connection, &request.workspace_id)?.1;
        vibex_git::commit_detail(&workspace.root_path, request)
    }

    pub fn blame(&self, request: &GitBlameRequest) -> VibexResult<GitBlameResponse> {
        let connection = self.db_pool.open()?;
        let workspace = workspace_record(&connection, &request.workspace_id)?.1;
        vibex_git::blame(&workspace.root_path, request)
    }

    pub fn branch_list(&self, workspace_id: &WorkspaceId) -> VibexResult<GitBranchListResponse> {
        let connection = self.db_pool.open()?;
        let workspace = workspace_record(&connection, workspace_id)?.1;
        vibex_git::branch_list(workspace.id, &workspace.root_path)
    }

    pub fn stage(&self, request: &GitStageRequest) -> VibexResult<GitStatusSummary> {
        let _claim = GitMutationClaim::claim(self.mutation_claims.clone(), &request.workspace_id)?;
        self.stage_inner(request, GitStageOperation::Stage)
    }

    pub fn unstage(&self, request: &GitStageRequest) -> VibexResult<GitStatusSummary> {
        let _claim = GitMutationClaim::claim(self.mutation_claims.clone(), &request.workspace_id)?;
        self.stage_inner(request, GitStageOperation::Unstage)
    }

    pub fn revert(&self, request: &GitStageRequest) -> VibexResult<GitStatusSummary> {
        let _claim = GitMutationClaim::claim(self.mutation_claims.clone(), &request.workspace_id)?;
        self.worktrees
            .assert_target_operation_fence(&request.workspace_id, "revert")?;
        self.stage_inner(request, GitStageOperation::Revert)
    }

    pub fn apply_patch(&self, request: &GitApplyPatchRequest) -> VibexResult<GitStatusSummary> {
        let _claim = GitMutationClaim::claim(self.mutation_claims.clone(), &request.workspace_id)?;
        if request.mode == GitApplyPatchMode::Revert {
            self.worktrees
                .assert_target_operation_fence(&request.workspace_id, "revert")?;
        }
        let connection = self.db_pool.open()?;
        let workspace = workspace_record(&connection, &request.workspace_id)?.1;
        let status = vibex_git::apply_patch(workspace.id.clone(), &workspace.root_path, request)?;
        persist_git_snapshot(&connection, &status)?;
        Ok(status)
    }

    fn stage_inner(
        &self,
        request: &GitStageRequest,
        operation: GitStageOperation,
    ) -> VibexResult<GitStatusSummary> {
        let connection = self.db_pool.open()?;
        let workspace = workspace_record(&connection, &request.workspace_id)?.1;
        let status = match operation {
            GitStageOperation::Stage => {
                vibex_git::stage(workspace.id.clone(), &workspace.root_path, request)?
            }
            GitStageOperation::Unstage => {
                vibex_git::unstage(workspace.id.clone(), &workspace.root_path, request)?
            }
            GitStageOperation::Revert => {
                vibex_git::revert(workspace.id.clone(), &workspace.root_path, request)?
            }
        };
        persist_git_snapshot(&connection, &status)?;
        Ok(status)
    }

    pub fn commit(&self, request: &GitCommitRequest) -> VibexResult<GitCommitResult> {
        let _claim = GitMutationClaim::claim(self.mutation_claims.clone(), &request.workspace_id)?;
        self.worktrees
            .assert_target_operation_fence(&request.workspace_id, "commit")?;
        let connection = self.db_pool.open()?;
        let workspace = workspace_record(&connection, &request.workspace_id)?.1;
        let result = vibex_git::commit(workspace.id.clone(), &workspace.root_path, request)?;
        let status = vibex_git::status(workspace.id, &workspace.root_path)?;
        persist_git_snapshot(&connection, &status)?;
        if let Some(hooks) = &self.plugin_hooks {
            hooks.dispatch_background(
                "git.committed",
                serde_json::json!({
                    "workspaceId": result.workspace_id.as_str(),
                    "shortCommit": result.short_commit,
                    "summary": result.summary,
                    "committedAtMs": result.committed_at_ms,
                }),
            );
        }
        Ok(result)
    }

    pub fn branch_create(&self, request: &GitBranchCreateRequest) -> VibexResult<GitStatusSummary> {
        let _claim = GitMutationClaim::claim(self.mutation_claims.clone(), &request.workspace_id)?;
        if request.checkout {
            self.worktrees
                .assert_target_operation_fence(&request.workspace_id, "branch_checkout")?;
        }
        let connection = self.db_pool.open()?;
        let workspace = workspace_record(&connection, &request.workspace_id)?.1;
        let status = vibex_git::branch_create(workspace.id, &workspace.root_path, request)?;
        persist_git_snapshot(&connection, &status)?;
        Ok(status)
    }

    pub fn branch_checkout(
        &self,
        request: &GitBranchCheckoutRequest,
    ) -> VibexResult<GitStatusSummary> {
        let _claim = GitMutationClaim::claim(self.mutation_claims.clone(), &request.workspace_id)?;
        self.worktrees
            .assert_target_operation_fence(&request.workspace_id, "branch_checkout")?;
        let connection = self.db_pool.open()?;
        let workspace = workspace_record(&connection, &request.workspace_id)?.1;
        let status = vibex_git::branch_checkout(workspace.id, &workspace.root_path, request)?;
        persist_git_snapshot(&connection, &status)?;
        Ok(status)
    }

    pub fn branch_delete(&self, request: &GitBranchDeleteRequest) -> VibexResult<GitStatusSummary> {
        let _claim = GitMutationClaim::claim(self.mutation_claims.clone(), &request.workspace_id)?;
        self.worktrees
            .assert_target_operation_fence(&request.workspace_id, "branch_delete")?;
        let connection = self.db_pool.open()?;
        let workspace = workspace_record(&connection, &request.workspace_id)?.1;
        vibex_git::branch_delete(&workspace.root_path, &request.name, request.force)?;
        let status = vibex_git::status(workspace.id, &workspace.root_path)?;
        persist_git_snapshot(&connection, &status)?;
        Ok(status)
    }

    pub fn branch_rename(&self, request: &GitBranchRenameRequest) -> VibexResult<GitStatusSummary> {
        let _claim = GitMutationClaim::claim(self.mutation_claims.clone(), &request.workspace_id)?;
        self.worktrees
            .assert_target_operation_fence(&request.workspace_id, "branch_rename")?;
        let connection = self.db_pool.open()?;
        let workspace = workspace_record(&connection, &request.workspace_id)?.1;
        vibex_git::branch_rename(&workspace.root_path, &request.old_name, &request.new_name)?;
        let status = vibex_git::status(workspace.id, &workspace.root_path)?;
        persist_git_snapshot(&connection, &status)?;
        Ok(status)
    }

    pub fn remote_action(
        &self,
        request: &GitRemoteActionRequest,
    ) -> VibexResult<GitRemoteActionResult> {
        let _claim = GitMutationClaim::claim(self.mutation_claims.clone(), &request.workspace_id)?;
        let connection = self.db_pool.open()?;
        let workspace = workspace_record(&connection, &request.workspace_id)?.1;
        let result = vibex_git::remote_action(workspace.id, &workspace.root_path, request)?;
        if let Some(status) = result.status_after.as_ref() {
            persist_git_snapshot(&connection, status)?;
        }
        Ok(result)
    }

    pub fn merge(&self, request: &GitMergeRequest) -> VibexResult<GitMergeResult> {
        let _claim = GitMutationClaim::claim(self.mutation_claims.clone(), &request.workspace_id)?;
        self.worktrees
            .assert_target_operation_fence(&request.workspace_id, "merge")?;
        let connection = self.db_pool.open()?;
        let workspace = workspace_record(&connection, &request.workspace_id)?.1;
        let result = vibex_git::merge(workspace.id, &workspace.root_path, request)?;
        if let Some(status) = result.status_after.as_ref() {
            persist_git_snapshot(&connection, status)?;
        }
        Ok(result)
    }

    pub fn rebase(&self, request: &GitRebaseRequest) -> VibexResult<GitRebaseResult> {
        let _claim = GitMutationClaim::claim(self.mutation_claims.clone(), &request.workspace_id)?;
        self.worktrees
            .assert_target_operation_fence(&request.workspace_id, "rebase")?;
        let connection = self.db_pool.open()?;
        let workspace = workspace_record(&connection, &request.workspace_id)?.1;
        let result = vibex_git::rebase(workspace.id, &workspace.root_path, request)?;
        if let Some(status) = result.status_after.as_ref() {
            persist_git_snapshot(&connection, status)?;
        }
        Ok(result)
    }

    pub fn stash(&self, request: &GitStashRequest) -> VibexResult<GitStashResult> {
        let _claim = if request.action != GitStashAction::List {
            self.worktrees
                .assert_target_operation_fence(&request.workspace_id, "stash")?;
            Some(GitMutationClaim::claim(
                self.mutation_claims.clone(),
                &request.workspace_id,
            )?)
        } else {
            None
        };
        let connection = self.db_pool.open()?;
        let workspace = workspace_record(&connection, &request.workspace_id)?.1;
        let result = vibex_git::stash(workspace.id, &workspace.root_path, request)?;
        if let Some(status) = result.status_after.as_ref() {
            persist_git_snapshot(&connection, status)?;
        }
        Ok(result)
    }

    pub fn stash_detail(&self, request: &GitStashDetailRequest) -> VibexResult<GitStashDetail> {
        let connection = self.db_pool.open()?;
        let workspace = workspace_record(&connection, &request.workspace_id)?.1;
        vibex_git::stash_detail(&workspace.root_path, request)
    }
}

#[derive(Debug, Clone, Copy)]
enum GitStageOperation {
    Stage,
    Unstage,
    Revert,
}

pub(crate) fn workspace_record(
    connection: &vibex_db::DbConnection,
    workspace_id: &WorkspaceId,
) -> VibexResult<(vibex_core::ProjectRecord, WorkspaceRecord)> {
    WorkspaceRepository::get(connection, workspace_id)?
        .ok_or_else(|| VibexError::validation("workspace_not_found", "workspace was not found"))
}

fn persist_git_snapshot(
    connection: &vibex_db::DbConnection,
    status: &GitStatusSummary,
) -> VibexResult<()> {
    GitSnapshotRepository::upsert(
        connection,
        &status.workspace_id,
        status.branch.as_deref(),
        status.short_commit.as_deref(),
        status.dirty,
        status.changes.len() as u32,
        status.captured_at_ms,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mutation_claim_rejects_a_duplicate_workspace_side_effect() {
        let claims = Arc::new(Mutex::new(BTreeSet::new()));
        let workspace_id = WorkspaceId::new();
        let first = GitMutationClaim::claim(claims.clone(), &workspace_id).unwrap();
        let error = GitMutationClaim::claim(claims.clone(), &workspace_id).unwrap_err();
        assert_eq!(error.code, "git_mutation_in_progress");
        drop(first);
        assert!(GitMutationClaim::claim(claims, &workspace_id).is_ok());
    }
}
