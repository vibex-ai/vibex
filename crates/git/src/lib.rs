use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs::{File, OpenOptions};
use std::io::{Read as _, Write as _};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, ExitStatus, Output, Stdio};
use std::sync::{OnceLock, RwLock};
use std::time::{Duration, Instant};

use fs2::FileExt as _;
use serde::Serialize;
use sha2::{Digest, Sha256};
use vibex_core::{
    GitApplyPatchMode, GitApplyPatchRequest, GitBlameLine, GitBlameRequest, GitBlameResponse,
    GitBranchCheckoutRequest, GitBranchCreateRequest, GitBranchListResponse, GitBranchSummary,
    GitChange, GitChangeKind, GitCommitDetail, GitCommitDetailRequest, GitCommitFileChange,
    GitCommitRequest, GitCommitResult, GitCommitSummary, GitDiffRequest, GitDiffResponse,
    GitHistoryAuthor, GitHistoryRequest, GitHistoryResponse, GitMergeAction, GitMergeRequest,
    GitMergeResult, GitPullStrategy, GitRebaseAction, GitRebaseRequest, GitRebaseResult,
    GitRefDecoration, GitRefKind, GitRemoteActionKind, GitRemoteActionRequest,
    GitRemoteActionResult, GitRemoteSummary, GitStageRequest, GitStashAction, GitStashDetail,
    GitStashDetailRequest, GitStashEntry, GitStashRequest, GitStashResult, GitStatusSummary,
    GitWorktreeChangeSummary, GitWorktreeConflictFile, GitWorktreeConflictKind,
    GitWorktreeConflictVersion, GitWorktreeCreateRequest, GitWorktreeDiscardRequest,
    GitWorktreeListResponse, GitWorktreeMergeRequest, GitWorktreeMergeStrategy, GitWorktreeSummary,
    VibexError, VibexResult, WorkspaceId, unix_timestamp_ms,
};

mod identity;
pub use identity::*;

const MAX_DIFF_BYTES: usize = 512 * 1024;
const DIFF_STREAM_CEILING_BYTES: usize = MAX_DIFF_BYTES + 64 * 1024;
const MAX_STDERR_BYTES: usize = 64 * 1024;
const MAX_GIT_METADATA_FILE_BYTES: usize = 64 * 1024;
const MAX_CONFLICT_BINARY_PROBE_BYTES: usize = 8 * 1024;
pub(crate) const MAX_GIT_READ_STDOUT_BYTES: usize = 16 * 1024 * 1024;
pub(crate) const GIT_READ_TIMEOUT: Duration = Duration::from_secs(30);
pub(crate) const GIT_MUTATION_TIMEOUT: Duration = Duration::from_secs(60);
pub(crate) const GIT_REMOTE_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_HISTORY_LIMIT: u32 = 100;
const DEFAULT_HISTORY_LIMIT: u32 = 50;
const MAX_HISTORY_SEARCH_SCAN: u32 = 10_000;
const MAX_HISTORY_QUERY_BYTES: usize = 256;
const MAX_BLAME_LINES: u32 = 500;
const VIBEX_GIT_MUTATION_LOCK_FILE: &str = "vibex-mutation.lock";

#[derive(Debug, Clone, Default)]
struct HostShellEnvState {
    search_paths: Vec<PathBuf>,
    vars: BTreeMap<String, String>,
}

static HOST_SHELL_ENV: OnceLock<RwLock<HostShellEnvState>> = OnceLock::new();

const BLOCKED_HOST_SHELL_ENV_KEYS: &[&str] = &[
    "PATH",
    "LD_LIBRARY_PATH",
    "LD_PRELOAD",
    "DYLD_LIBRARY_PATH",
    "DYLD_INSERT_LIBRARIES",
    "APPDIR",
    "APPIMAGE",
    "ARGV0",
    "OWD",
    "PYTHONDONTWRITEBYTECODE",
    "NODE_OPTIONS",
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_PREFIX",
    "GIT_SUPER_PREFIX",
];

fn host_shell_env_lock() -> &'static RwLock<HostShellEnvState> {
    HOST_SHELL_ENV.get_or_init(|| RwLock::new(HostShellEnvState::default()))
}

/// Registers login-shell search paths and environment variables captured by the
/// runtime so GUI-launched `git` subprocesses inherit user-configured `PATH`,
/// proxy settings, SSH agent sockets, and credential helpers.
pub fn set_host_shell_env(search_paths: Vec<PathBuf>, vars: BTreeMap<String, String>) {
    let mut guard = host_shell_env_lock()
        .write()
        .unwrap_or_else(|e| e.into_inner());
    guard.search_paths = search_paths;
    guard.vars = vars;
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;

        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        metadata.is_file()
    }
}

fn resolve_git_program(search_paths: &[PathBuf]) -> PathBuf {
    let executable = if cfg!(windows) { "git.exe" } else { "git" };
    for dir in search_paths {
        let candidate = dir.join(executable);
        if is_executable_file(&candidate) {
            return candidate;
        }
    }
    PathBuf::from("git")
}

fn merge_host_shell_paths(
    search_paths: &[PathBuf],
    inherited_path: Option<&OsStr>,
    app_dir: Option<&Path>,
) -> Option<OsString> {
    if search_paths.is_empty() {
        return None;
    }
    let mut merged = Vec::new();
    let mut seen = HashSet::new();
    let mut push_dir = |dir: PathBuf| {
        if dir.as_os_str().is_empty() {
            return;
        }
        if app_dir.is_some_and(|root| dir.starts_with(root)) {
            return;
        }
        let key = if cfg!(windows) {
            dir.to_string_lossy().to_ascii_lowercase()
        } else {
            dir.to_string_lossy().into_owned()
        };
        if seen.insert(key) {
            merged.push(dir);
        }
    };
    for dir in search_paths {
        push_dir(dir.clone());
    }
    if let Some(inherited_path) = inherited_path {
        for dir in std::env::split_paths(inherited_path) {
            push_dir(dir);
        }
    }
    std::env::join_paths(merged).ok()
}

fn apply_host_shell_env_to_command(
    command: &mut Command,
    search_paths: &[PathBuf],
    vars: &BTreeMap<String, String>,
    inherited_var: impl Fn(&str) -> Option<OsString>,
    app_dir: Option<&Path>,
) {
    if let Some(merged_path) =
        merge_host_shell_paths(search_paths, inherited_var("PATH").as_deref(), app_dir)
    {
        command.env("PATH", merged_path);
    }
    for (key, value) in vars {
        if value.is_empty()
            || BLOCKED_HOST_SHELL_ENV_KEYS
                .iter()
                .any(|blocked| blocked.eq_ignore_ascii_case(key))
            || inherited_var(key).is_some()
        {
            continue;
        }
        command.env(key, value);
    }
}

fn git_command() -> Command {
    let snapshot = host_shell_env_lock()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let mut command = Command::new(resolve_git_program(&snapshot.search_paths));
    vibex_core::process_environment::sanitize_inherited_appimage_environment(&mut command);
    vibex_core::process_environment::apply_windows_no_window(&mut command);
    let app_dir = if cfg!(target_os = "linux") {
        std::env::var_os("APPDIR")
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute())
    } else {
        None
    };
    apply_host_shell_env_to_command(
        &mut command,
        &snapshot.search_paths,
        &snapshot.vars,
        |key| std::env::var_os(key),
        app_dir.as_deref(),
    );
    command.stdin(Stdio::null());
    command.env("GIT_TERMINAL_PROMPT", "0");
    command.env("GCM_INTERACTIVE", "never");
    command
}

fn git_read_command() -> Command {
    let mut command = git_command();
    command.env("GIT_OPTIONAL_LOCKS", "0");
    command
}

struct GitMutationGuard {
    file: File,
}

impl GitMutationGuard {
    fn claim(root: &Path) -> VibexResult<Self> {
        let lock_path = repository_common_dir(root)?.join(VIBEX_GIT_MUTATION_LOCK_FILE);
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|error| {
                VibexError::storage(
                    "git_mutation_lock_open_failed",
                    "failed to open the Git mutation lock",
                )
                .with_diagnostic("path", lock_path.display().to_string())
                .with_diagnostic("error", error.to_string())
            })?;
        file.try_lock_exclusive().map_err(|error| {
            let mut conflict = VibexError::conflict(
                "git_mutation_in_progress",
                "another Git mutation is already in progress for this repository",
            )
            .with_diagnostic("path", root.display().to_string());
            if error.kind() != std::io::ErrorKind::WouldBlock {
                conflict = conflict.with_diagnostic("error", error.to_string());
            }
            conflict
        })?;
        Ok(Self { file })
    }
}

impl Drop for GitMutationGuard {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitSmokeResult {
    pub status: GitStatusSummary,
    pub diff_available: bool,
}

pub fn git_status(repo_path: impl AsRef<Path>) -> VibexResult<GitStatusSummary> {
    status(WorkspaceId::new(), repo_path)
}

#[cfg(unix)]
const fn unix_o_nofollow_flag() -> i32 {
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    {
        0x0100
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        any(
            target_arch = "arm",
            target_arch = "aarch64",
            target_arch = "powerpc",
            target_arch = "powerpc64",
            target_arch = "m68k"
        )
    ))]
    {
        0x8000
    }
    #[cfg(all(target_os = "android", target_arch = "riscv64"))]
    {
        0x0040_0000
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        not(any(
            target_arch = "arm",
            target_arch = "aarch64",
            target_arch = "powerpc",
            target_arch = "powerpc64",
            target_arch = "m68k"
        )),
        not(all(target_os = "android", target_arch = "riscv64"))
    ))]
    {
        0x20000
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
        target_os = "linux",
        target_os = "android"
    )))]
    {
        0
    }
}

fn open_non_symlink_regular_file(path: &Path) -> std::io::Result<(File, std::fs::Metadata)> {
    let lstat = std::fs::symlink_metadata(path)?;
    if lstat.file_type().is_symlink() || !lstat.file_type().is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("refusing symlink or non-regular file: {}", path.display()),
        ));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(unix_o_nofollow_flag());
    }
    let file = options.open(path)?;
    let fstat = file.metadata()?;
    if !fstat.file_type().is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("refusing non-regular file: {}", path.display()),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if lstat.dev() != fstat.dev() || lstat.ino() != fstat.ino() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("file changed while opening: {}", path.display()),
            ));
        }
    }
    Ok((file, fstat))
}

fn read_regular_utf8_bounded(path: &Path, max_bytes: usize) -> std::io::Result<String> {
    let (file, fstat) = open_non_symlink_regular_file(path)?;
    if fstat.len() > max_bytes as u64 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("file exceeds {max_bytes}-byte limit: {}", path.display()),
        ));
    }
    let cap = usize::try_from(fstat.len()).unwrap_or(0).min(max_bytes);
    let mut bytes = Vec::with_capacity(cap);
    file.take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() > max_bytes {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("file exceeds {max_bytes}-byte limit: {}", path.display()),
        ));
    }
    String::from_utf8(bytes)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))
}

/// Reads the checked-out local branch name directly from `.git/HEAD` (or a
/// linked worktree's `.git` `gitdir:` target) without spawning any `git`
/// subprocess.
///
/// Walks ancestor directories when `repo_path` is a subdirectory of a Git
/// repository or linked worktree. Returns `None` for detached `HEAD`,
/// non-Git directories, or missing/invalid paths and metadata files.
pub fn current_branch_fast(repo_path: impl AsRef<Path>) -> Option<String> {
    let repo_path = repo_path.as_ref();
    if !repo_path.is_dir() {
        return None;
    }

    let git_dir = repo_path.ancestors().find_map(|candidate| {
        let dot_git = candidate.join(".git");
        if dot_git.is_dir() {
            Some(Some(dot_git))
        } else if dot_git.is_file() {
            let parsed = read_regular_utf8_bounded(&dot_git, MAX_GIT_METADATA_FILE_BYTES)
                .ok()
                .and_then(|raw| {
                    let first_line = raw.lines().next()?.trim();
                    let gitdir_spec = first_line.strip_prefix("gitdir:")?.trim();
                    (!gitdir_spec.is_empty()).then(|| PathBuf::from(gitdir_spec))
                })
                .map(|parsed| {
                    if parsed.is_absolute() {
                        parsed
                    } else {
                        candidate.join(parsed)
                    }
                });
            // A `.git` file establishes a repository boundary; if it is
            // malformed, stop rather than leaking an unrelated outer repo.
            Some(parsed)
        } else {
            None
        }
    })??;

    let head =
        read_regular_utf8_bounded(&git_dir.join("HEAD"), MAX_GIT_METADATA_FILE_BYTES).ok()?;
    let target = head.trim().strip_prefix("ref:")?.trim();
    let branch = target.strip_prefix("refs/heads/")?.trim();
    (!branch.is_empty()).then(|| branch.to_string())
}

pub fn status(
    workspace_id: WorkspaceId,
    repo_path: impl AsRef<Path>,
) -> VibexResult<GitStatusSummary> {
    let repo_path = repo_path.as_ref();
    ensure_git_repo(repo_path)?;
    let root = repo_root(repo_path)?;

    let symbolic_branch = run_git_optional(&root, &["symbolic-ref", "--short", "-q", "HEAD"])?;
    let branch = symbolic_branch.map(|value| value.trim().to_string());
    let detached = branch.is_none();
    let short_commit = run_git_optional(&root, &["rev-parse", "--short", "HEAD"])?
        .map(|value| value.trim().to_string());
    let porcelain = run_git_read(
        &root,
        // `-z` is load-bearing: the line-based porcelain format C-quotes any
        // path containing spaces or non-ASCII bytes, which would leave the
        // parsed paths unusable as git pathspecs for staging and committing.
        &["status", "--porcelain=v1", "-z"],
    )?;
    let changes = enrich_status_changes(&root, parse_porcelain(&root, &porcelain))?;
    let staged_count = changes.iter().filter(|change| change.staged).count() as u32;
    let unstaged_count = changes.iter().filter(|change| change.unstaged).count() as u32;
    let untracked_count = changes
        .iter()
        .filter(|change| change.kind == GitChangeKind::Untracked)
        .count() as u32;

    let active_operation = active_git_operation(&root).ok().flatten();

    Ok(GitStatusSummary {
        workspace_id,
        repo_path: root.to_string_lossy().to_string(),
        branch,
        short_commit,
        detached,
        dirty: !changes.is_empty(),
        staged_count,
        unstaged_count,
        untracked_count,
        changes,
        active_operation,
        captured_at_ms: unix_timestamp_ms(),
    })
}

pub fn diff(repo_path: impl AsRef<Path>, request: &GitDiffRequest) -> VibexResult<GitDiffResponse> {
    let root = repo_root(repo_path.as_ref())?;
    validate_git_path(&request.path)?;
    let (raw, capped) = if request.staged {
        run_git_diff_bounded(&root, &["diff", "--staged", "--", &request.path], false)?
    } else if is_untracked(&root, &request.path)? {
        run_git_no_index_for_untracked(&root, &request.path)?
    } else {
        run_git_diff_bounded(&root, &["diff", "--", &request.path], false)?
    };
    let (diff, truncated) = truncate_diff_capped(raw, capped);
    Ok(GitDiffResponse {
        workspace_id: request.workspace_id.clone(),
        path: request.path.clone(),
        staged: request.staged,
        diff,
        truncated,
    })
}

pub fn history(
    repo_path: impl AsRef<Path>,
    request: &GitHistoryRequest,
) -> VibexResult<GitHistoryResponse> {
    let root = repo_root(repo_path.as_ref())?;
    if run_git_optional(&root, &["rev-parse", "--verify", "HEAD"])?.is_none() {
        return Ok(GitHistoryResponse {
            workspace_id: request.workspace_id.clone(),
            commits: Vec::new(),
            has_more: false,
            authors: Vec::new(),
        });
    }

    let all_branches = request.all_branches;
    let skip = request.skip.unwrap_or(0);
    if !all_branches && let Some(before_commit) = request.before_commit.as_deref() {
        validate_commitish(before_commit)?;
    }
    let ref_name = if all_branches {
        None
    } else {
        normalized_optional(&request.ref_name)
    };
    if let Some(ref_name) = ref_name {
        validate_existing_commitish(&root, ref_name)?;
    }
    let author = normalized_optional(&request.author);
    let query = normalized_optional(&request.query);
    if query.is_some_and(|query| query.len() > MAX_HISTORY_QUERY_BYTES) {
        return Err(VibexError::validation(
            "git_history_query_too_long",
            "git history query is too long",
        ));
    }
    if request
        .authored_after_ms
        .zip(request.authored_before_ms)
        .is_some_and(|(after, before)| after >= before)
    {
        return Err(VibexError::validation(
            "git_history_invalid_date_range",
            "git history start date must be before the end date",
        ));
    }

    let limit = request
        .limit
        .unwrap_or(DEFAULT_HISTORY_LIMIT)
        .clamp(1, MAX_HISTORY_LIMIT);
    // Git's --since/--until use committer dates, while the history contract
    // exposes authored_at_ms. Scan a bounded window and filter authored dates
    // locally so the UI's range is exact for the timestamp it displays.
    let requires_local_scan = query.is_some()
        || request.authored_after_ms.is_some()
        || request.authored_before_ms.is_some();
    let command_limit = if requires_local_scan {
        MAX_HISTORY_SEARCH_SCAN
    } else {
        limit + 1
    };
    let mut args = vec![
        "log".to_string(),
        format!("-n{command_limit}"),
        "--decorate=full".to_string(),
        "--date=unix".to_string(),
        "--pretty=format:%H%x1f%h%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%D%x1f%s%x1e".to_string(),
    ];
    if let Some(author) = author {
        args.push(format!("--author={author}"));
    }
    if all_branches {
        // Walk all local branches, remote branches, tags, and HEAD (if detached)
        // in topological order while deliberately excluding `refs/stash`.
        args.push("--topo-order".to_string());
        if !requires_local_scan && skip > 0 {
            args.push(format!("--skip={skip}"));
        }
        args.push("--branches".to_string());
        args.push("--remotes".to_string());
        args.push("--tags".to_string());
        args.push("HEAD".to_string());
    } else if let Some(before_commit) = request.before_commit.as_deref() {
        args.push("--skip=1".to_string());
        args.push(before_commit.to_string());
    } else if let Some(ref_name) = ref_name {
        args.push(ref_name.to_string());
    }
    let authors = history_authors(&root, ref_name, all_branches)?;
    let output = run_git_read_owned(&root, &args)?;
    let mut commits = parse_history_output(&output)?;
    let scan_exhausted = requires_local_scan && commits.len() as u32 >= command_limit;
    if let Some(query) = query {
        let query = query.to_lowercase();
        commits.retain(|commit| {
            commit.hash.to_ascii_lowercase().contains(&query)
                || commit.short_hash.to_ascii_lowercase().contains(&query)
                || commit.subject.to_lowercase().contains(&query)
        });
    }
    commits.retain(|commit| {
        request.authored_after_ms.is_none_or(|after| {
            commit
                .authored_at_ms
                .is_some_and(|timestamp| timestamp >= after)
        }) && request.authored_before_ms.is_none_or(|before| {
            commit
                .authored_at_ms
                .is_some_and(|timestamp| timestamp < before)
        })
    });
    if all_branches && requires_local_scan && skip > 0 {
        let skip_n = (skip as usize).min(commits.len());
        commits.drain(..skip_n);
    }
    let has_more = commits.len() as u32 > limit || (scan_exhausted && !commits.is_empty());
    if has_more {
        commits.truncate(limit as usize);
    }
    Ok(GitHistoryResponse {
        workspace_id: request.workspace_id.clone(),
        commits,
        has_more,
        authors,
    })
}

pub fn commit_detail(
    repo_path: impl AsRef<Path>,
    request: &GitCommitDetailRequest,
) -> VibexResult<GitCommitDetail> {
    let root = repo_root(repo_path.as_ref())?;
    validate_commitish(&request.commit_hash)?;
    let summary_output = run_git_read_owned(
        &root,
        &[
            "show".to_string(),
            "-s".to_string(),
            "--decorate=full".to_string(),
            "--date=unix".to_string(),
            "--pretty=format:%H%x1f%h%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%D%x1f%s%x1f%B".to_string(),
            request.commit_hash.clone(),
        ],
    )?;
    let (summary, body) = parse_commit_detail_header(&summary_output)?;
    let files = commit_file_changes(&root, &request.commit_hash)?;
    let (patch, patch_truncated) = if request.include_patch {
        let (raw, capped) = run_git_diff_bounded_owned(
            &root,
            &[
                "show".to_string(),
                "--format=".to_string(),
                "--patch".to_string(),
                "--no-ext-diff".to_string(),
                "--find-renames".to_string(),
                request.commit_hash.clone(),
            ],
            false,
        )?;
        let (patch, truncated) = truncate_diff_capped(raw, capped);
        (Some(patch), truncated)
    } else {
        (None, false)
    };

    Ok(GitCommitDetail {
        workspace_id: request.workspace_id.clone(),
        summary,
        body,
        files,
        patch,
        patch_truncated,
    })
}

pub fn blame(
    repo_path: impl AsRef<Path>,
    request: &GitBlameRequest,
) -> VibexResult<GitBlameResponse> {
    let root = repo_root(repo_path.as_ref())?;
    validate_git_path(&request.path)?;
    let (start, end, truncated_by_range) =
        bounded_line_range(request.start_line, request.end_line)?;
    let mut args = vec!["blame".to_string(), "--line-porcelain".to_string()];
    if let Some(start) = start {
        let end = end.unwrap_or(start.saturating_add(MAX_BLAME_LINES - 1));
        args.push(format!("-L{},{}", start, end));
    }
    args.push("--".to_string());
    args.push(request.path.clone());

    let output = run_git_read_owned_lossy(&root, &args)?;
    let lines = parse_blame_output(&output)?;
    let truncated = truncated_by_range || lines.len() as u32 >= MAX_BLAME_LINES;
    Ok(GitBlameResponse {
        workspace_id: request.workspace_id.clone(),
        path: request.path.clone(),
        lines,
        truncated,
    })
}

pub fn branch_list(
    workspace_id: WorkspaceId,
    repo_path: impl AsRef<Path>,
) -> VibexResult<GitBranchListResponse> {
    let root = repo_root(repo_path.as_ref())?;
    let branches = list_branches(&root)?;
    let remotes = list_remotes(&root)?;
    Ok(GitBranchListResponse {
        workspace_id,
        branches,
        remotes,
    })
}

pub fn branch_create(
    workspace_id: WorkspaceId,
    repo_path: impl AsRef<Path>,
    request: &GitBranchCreateRequest,
) -> VibexResult<GitStatusSummary> {
    let root = repo_root(repo_path.as_ref())?;
    let _mutation = GitMutationGuard::claim(&root)?;
    validate_branch_name(&root, &request.name)?;
    if let Some(base_ref) = request.base_ref.as_deref() {
        validate_commitish(base_ref)?;
    }
    let mut args = if request.checkout {
        vec!["switch".to_string(), "-c".to_string(), request.name.clone()]
    } else {
        vec!["branch".to_string(), request.name.clone()]
    };
    if let Some(base_ref) = request.base_ref.as_deref() {
        if should_disable_branch_tracking(&request.name, base_ref) {
            args.insert(1, "--no-track".to_string());
        }
        args.push(base_ref.to_string());
    }
    run_git_owned(&root, &args)?;
    status(workspace_id, root)
}

pub fn branch_checkout(
    workspace_id: WorkspaceId,
    repo_path: impl AsRef<Path>,
    request: &GitBranchCheckoutRequest,
) -> VibexResult<GitStatusSummary> {
    let root = repo_root(repo_path.as_ref())?;
    let _mutation = GitMutationGuard::claim(&root)?;
    validate_branch_name(&root, &request.name)?;
    run_git_owned(&root, &["switch".to_string(), request.name.clone()])?;
    status(workspace_id, root)
}

/// Rename a local branch while holding the repository mutation guard. A
/// managed Worktree keeps its durable identity separate from this Git ref, so
/// callers are responsible for updating that record after this command
/// succeeds.
pub fn branch_rename(
    repo_path: impl AsRef<Path>,
    old_name: &str,
    new_name: &str,
) -> VibexResult<()> {
    let root = repo_root(repo_path.as_ref())?;
    let _mutation = GitMutationGuard::claim(&root)?;
    validate_branch_name(&root, old_name)?;
    validate_branch_name(&root, new_name)?;
    if old_name == new_name {
        return Ok(());
    }
    run_git_owned(
        &root,
        &[
            "branch".to_string(),
            "-m".to_string(),
            old_name.to_string(),
            new_name.to_string(),
        ],
    )?;
    Ok(())
}

pub fn branch_delete(repo_path: impl AsRef<Path>, name: &str, force: bool) -> VibexResult<()> {
    let root = repo_root(repo_path.as_ref())?;
    let _mutation = GitMutationGuard::claim(&root)?;
    validate_branch_name(&root, name)?;
    let flag = if force { "-D" } else { "-d" };
    run_git_owned(
        &root,
        &["branch".to_string(), flag.to_string(), name.to_string()],
    )?;
    Ok(())
}

pub fn remote_action(
    workspace_id: WorkspaceId,
    repo_path: impl AsRef<Path>,
    request: &GitRemoteActionRequest,
) -> VibexResult<GitRemoteActionResult> {
    let root = repo_root(repo_path.as_ref())?;
    let _mutation = GitMutationGuard::claim(&root)?;
    remote_action_inner(workspace_id, &root, request)
}

fn remote_action_inner(
    workspace_id: WorkspaceId,
    root: &Path,
    request: &GitRemoteActionRequest,
) -> VibexResult<GitRemoteActionResult> {
    let output = match request.kind {
        GitRemoteActionKind::Fetch => fetch_output(root, request)?,
        GitRemoteActionKind::Pull => pull_output(root, request)?,
        GitRemoteActionKind::Push => push_output(root, request)?,
    };
    let status_after = status(workspace_id.clone(), root).ok();
    Ok(GitRemoteActionResult {
        workspace_id,
        kind: request.kind,
        summary: remote_action_summary(request.kind, &output),
        status_after,
    })
}

pub fn worktree_list(
    workspace_id: WorkspaceId,
    repo_path: impl AsRef<Path>,
) -> VibexResult<GitWorktreeListResponse> {
    let root = repo_root(repo_path.as_ref())?;
    let repository_identity = repository_identity(&root)?;
    let output = run_git_read(&root, &["worktree", "list", "--porcelain"])?;
    let mut worktrees = parse_worktree_list(&output);
    for worktree in &mut worktrees {
        worktree.path_identity = Some(canonical_path_identity(&worktree.path));
        worktree.repository_identity = Some(repository_identity.clone());
    }
    Ok(GitWorktreeListResponse {
        workspace_id,
        worktrees,
    })
}

pub fn worktree_add(
    repo_path: impl AsRef<Path>,
    path: impl AsRef<Path>,
    request: &GitWorktreeCreateRequest,
) -> VibexResult<GitWorktreeSummary> {
    worktree_add_recoverable(repo_path, path, request, None, false)
}

pub fn validate_worktree_create(
    repo_path: impl AsRef<Path>,
    request: &GitWorktreeCreateRequest,
) -> VibexResult<()> {
    let root = repo_root(repo_path.as_ref())?;
    validate_branch_name(&root, &request.branch_name)?;
    if request.name.as_deref().is_some_and(|name| {
        name.trim().is_empty() || name.len() > 128 || name.chars().any(char::is_control)
    }) {
        return Err(VibexError::validation(
            "worktree_name_invalid",
            "worktree name must be non-empty and bounded",
        ));
    }
    if let Some(worktree_path) = request.worktree_path.as_deref() {
        validate_requested_worktree_path(worktree_path)?;
    }
    if let Some(base_ref) = request.base_ref.as_deref() {
        validate_existing_commitish(&root, base_ref)?;
    }
    if local_branch_head(&root, &request.branch_name)?.is_some() {
        return Err(VibexError::conflict(
            "worktree_branch_exists",
            "Git branch already exists",
        ));
    }
    Ok(())
}

fn validate_requested_worktree_path(worktree_path: &str) -> VibexResult<()> {
    if worktree_path.trim().is_empty()
        || worktree_path.len() > 4_096
        || worktree_path.chars().any(char::is_control)
    {
        return Err(VibexError::validation(
            "worktree_path_invalid",
            "custom worktree path must be non-empty and bounded",
        ));
    }
    if !Path::new(worktree_path).is_absolute() {
        return Err(VibexError::validation(
            "worktree_path_not_absolute",
            "custom worktree path must be absolute",
        ));
    }
    Ok(())
}

pub fn worktree_add_recoverable(
    repo_path: impl AsRef<Path>,
    path: impl AsRef<Path>,
    request: &GitWorktreeCreateRequest,
    expected_base_head: Option<&str>,
    allow_existing_branch: bool,
) -> VibexResult<GitWorktreeSummary> {
    let root = repo_root(repo_path.as_ref())?;
    let _mutation = GitMutationGuard::claim(&root)?;
    validate_branch_name(&root, &request.branch_name)?;
    if let Some(base_ref) = request.base_ref.as_deref() {
        validate_commitish(base_ref)?;
    }
    let path = path.as_ref();
    let path_text = path.to_string_lossy().to_string();
    let existing = worktree_list(request.workspace_id.clone(), &root)?
        .worktrees
        .into_iter()
        .find(|worktree| same_path_identity(&worktree.path, path));
    if let Some(worktree) = existing {
        verify_created_worktree(&worktree, request, expected_base_head)?;
        return Ok(worktree);
    }
    if path.exists() {
        return Err(VibexError::conflict(
            "worktree_unregistered_path_exists",
            "managed worktree path exists without matching Git registration",
        ));
    }

    let existing_branch_head = local_branch_head(&root, &request.branch_name)?;
    let mut args = vec!["worktree".to_string(), "add".to_string()];
    match existing_branch_head {
        Some(branch_head) => {
            if !allow_existing_branch || expected_base_head != Some(branch_head.as_str()) {
                return Err(VibexError::conflict(
                    "worktree_branch_recovery_conflict",
                    "managed worktree branch already exists with unproven ownership",
                ));
            }
            args.push(path_text);
            args.push(request.branch_name.clone());
        }
        None => {
            if request.base_ref.as_deref().is_some_and(|base_ref| {
                should_disable_branch_tracking(&request.branch_name, base_ref)
            }) {
                args.push("--no-track".to_string());
            }
            args.push("-b".to_string());
            args.push(request.branch_name.clone());
            args.push(path_text);
            if let Some(base_ref) = request.base_ref.as_deref() {
                args.push(base_ref.to_string());
            }
        }
    }
    run_git_owned(&root, &args)?;
    let list = worktree_list(request.workspace_id.clone(), &root)?;
    let worktree = list
        .worktrees
        .into_iter()
        .find(|worktree| same_path_identity(&worktree.path, path))
        .ok_or_else(|| {
            VibexError::process(
                "worktree_create_missing_after_add",
                "created worktree was not found in Git worktree list",
            )
        })?;
    verify_created_worktree(&worktree, request, expected_base_head)?;
    Ok(worktree)
}

fn verify_created_worktree(
    worktree: &GitWorktreeSummary,
    request: &GitWorktreeCreateRequest,
    expected_base_head: Option<&str>,
) -> VibexResult<()> {
    if worktree.branch.as_deref() != Some(request.branch_name.as_str()) {
        return Err(VibexError::conflict(
            "worktree_branch_identity_mismatch",
            "Git worktree branch does not match the durable create intent",
        ));
    }
    if expected_base_head.is_some_and(|expected| worktree.head.as_deref() != Some(expected)) {
        return Err(VibexError::conflict(
            "worktree_head_identity_mismatch",
            "Git worktree head does not match the durable create baseline",
        ));
    }
    Ok(())
}

pub fn worktree_merge_preflight(
    target_repo_path: impl AsRef<Path>,
    request: &GitWorktreeMergeRequest,
) -> VibexResult<()> {
    let target_root = repo_root(target_repo_path.as_ref())?;
    if status(request.workspace_id.clone(), &target_root)?.dirty {
        return Err(VibexError::conflict(
            "worktree_merge_dirty_target",
            "target checkout has uncommitted changes",
        ));
    }
    Ok(())
}

pub fn worktree_merge(
    target_repo_path: impl AsRef<Path>,
    source_ref: &str,
    expected_source_head: &str,
    expected_target_branch: &str,
    expected_target_head: &str,
) -> VibexResult<String> {
    let target_root = repo_root(target_repo_path.as_ref())?;
    let _mutation = GitMutationGuard::claim(&target_root)?;
    validate_ref_arg(source_ref)?;
    validate_ref_arg(expected_target_branch)?;
    let source_head = resolve_ref_head(&target_root, source_ref)?;
    if source_head != expected_source_head {
        return Err(VibexError::conflict(
            "worktree_source_head_changed",
            "source head changed after worktree preflight",
        ));
    }
    if current_branch(&target_root)?.as_deref() != Some(expected_target_branch) {
        return Err(VibexError::conflict(
            "worktree_target_branch_changed",
            "target branch changed after worktree preflight",
        ));
    }
    if resolve_head(&target_root)? != expected_target_head {
        return Err(VibexError::conflict(
            "worktree_target_head_changed",
            "target head changed after worktree preflight",
        ));
    }
    if status(WorkspaceId::new(), &target_root)?.dirty {
        return Err(VibexError::conflict(
            "worktree_merge_dirty_target",
            "target checkout has uncommitted changes",
        ));
    }
    let output = run_git_owned(
        &target_root,
        &[
            "merge".to_string(),
            "--no-ff".to_string(),
            "--no-edit".to_string(),
            expected_source_head.to_string(),
        ],
    )?;
    Ok(output.trim().to_string())
}

pub fn worktree_rebase_source(
    source_repo_path: impl AsRef<Path>,
    target_repo_path: impl AsRef<Path>,
    source_branch: &str,
    expected_source_head: &str,
    expected_target_branch: &str,
    expected_target_head: &str,
) -> VibexResult<String> {
    let source_root = repo_root(source_repo_path.as_ref())?;
    let target_root = repo_root(target_repo_path.as_ref())?;
    let _mutation = GitMutationGuard::claim(&source_root)?;
    verify_rebase_start(
        &source_root,
        &target_root,
        source_branch,
        expected_source_head,
        expected_target_branch,
        expected_target_head,
    )?;
    run_git_owned(
        &source_root,
        &[
            "-c".to_string(),
            "rebase.updateRefs=false".to_string(),
            "rebase".to_string(),
            "--no-autostash".to_string(),
            "--no-rebase-merges".to_string(),
            expected_target_head.to_string(),
        ],
    )?;
    verify_rebase_completed_source(
        &source_root,
        &target_root,
        source_branch,
        expected_target_branch,
        expected_target_head,
    )
}

pub fn worktree_rebase_continue(
    source_repo_path: impl AsRef<Path>,
    target_repo_path: impl AsRef<Path>,
    source_branch: &str,
    expected_source_head: &str,
    expected_target_branch: &str,
    expected_target_head: &str,
) -> VibexResult<String> {
    let source_root = repo_root(source_repo_path.as_ref())?;
    let target_root = repo_root(target_repo_path.as_ref())?;
    let _mutation = GitMutationGuard::claim(&source_root)?;
    verify_rebase_scene(
        &source_root,
        &target_root,
        source_branch,
        expected_source_head,
        expected_target_branch,
        expected_target_head,
    )?;
    if !worktree_conflicts(&source_root)?.is_empty() {
        return Err(VibexError::conflict(
            "worktree_conflicts_unresolved",
            "all rebase conflicts must be staged before continuing",
        ));
    }
    run_git_owned(
        &source_root,
        &[
            "-c".to_string(),
            "core.editor=true".to_string(),
            "-c".to_string(),
            "rebase.updateRefs=false".to_string(),
            "rebase".to_string(),
            "--continue".to_string(),
        ],
    )?;
    verify_rebase_completed_source(
        &source_root,
        &target_root,
        source_branch,
        expected_target_branch,
        expected_target_head,
    )
}

pub fn worktree_rebase_finish(
    source_repo_path: impl AsRef<Path>,
    target_repo_path: impl AsRef<Path>,
    source_branch: &str,
    rebased_source_head: &str,
    expected_target_branch: &str,
    expected_target_head: &str,
) -> VibexResult<String> {
    let source_root = repo_root(source_repo_path.as_ref())?;
    let target_root = repo_root(target_repo_path.as_ref())?;
    let _mutation = GitMutationGuard::claim(&source_root)?;
    validate_ref_arg(source_branch)?;
    validate_commitish(rebased_source_head)?;
    validate_ref_arg(expected_target_branch)?;
    validate_commitish(expected_target_head)?;
    verify_same_repository(&source_root, &target_root)?;
    if current_branch(&source_root)?.as_deref() != Some(source_branch)
        || resolve_head(&source_root)? != rebased_source_head
        || resolve_ref_head(&source_root, source_branch)? != rebased_source_head
        || status(WorkspaceId::new(), &source_root)?.dirty
    {
        return Err(VibexError::conflict(
            "worktree_rebased_source_changed",
            "rebased source no longer matches the recorded head",
        ));
    }
    verify_target_for_rebase(&target_root, expected_target_branch, expected_target_head)?;
    run_git_owned(
        &target_root,
        &[
            "merge".to_string(),
            "--ff-only".to_string(),
            "--no-edit".to_string(),
            rebased_source_head.to_string(),
        ],
    )?;
    let head_after = resolve_head(&target_root)?;
    if head_after != rebased_source_head {
        return Err(VibexError::conflict(
            "worktree_rebase_fast_forward_unproven",
            "target did not reach the exact rebased source head",
        ));
    }
    Ok(head_after)
}

pub fn worktree_rebase_abort(
    source_repo_path: impl AsRef<Path>,
    target_repo_path: impl AsRef<Path>,
    source_branch: &str,
    expected_source_head: &str,
    expected_target_branch: &str,
    expected_target_head: &str,
) -> VibexResult<()> {
    let source_root = repo_root(source_repo_path.as_ref())?;
    let target_root = repo_root(target_repo_path.as_ref())?;
    let _mutation = GitMutationGuard::claim(&source_root)?;
    verify_rebase_scene(
        &source_root,
        &target_root,
        source_branch,
        expected_source_head,
        expected_target_branch,
        expected_target_head,
    )?;
    run_git_owned(&source_root, &["rebase".to_string(), "--abort".to_string()])?;
    if current_branch(&source_root)?.as_deref() != Some(source_branch)
        || resolve_head(&source_root)? != expected_source_head
        || resolve_ref_head(&source_root, source_branch)? != expected_source_head
        || status(WorkspaceId::new(), &source_root)?.dirty
    {
        return Err(VibexError::conflict(
            "worktree_rebase_abort_unproven",
            "rebase abort did not restore the exact clean source state",
        ));
    }
    verify_target_for_rebase(&target_root, expected_target_branch, expected_target_head)?;
    Ok(())
}

pub fn worktree_rebase_scene_matches(
    source_repo_path: impl AsRef<Path>,
    target_repo_path: impl AsRef<Path>,
    source_branch: &str,
    expected_source_head: &str,
    expected_target_branch: &str,
    expected_target_head: &str,
) -> VibexResult<bool> {
    let source_root = repo_root(source_repo_path.as_ref())?;
    let target_root = repo_root(target_repo_path.as_ref())?;
    match verify_rebase_scene(
        &source_root,
        &target_root,
        source_branch,
        expected_source_head,
        expected_target_branch,
        expected_target_head,
    ) {
        Ok(()) => Ok(true),
        Err(error)
            if matches!(
                error.code.as_str(),
                "worktree_rebase_resolution_scene_changed"
                    | "worktree_target_branch_changed"
                    | "worktree_target_head_changed"
                    | "worktree_merge_dirty_target"
                    | "worktree_repository_identity_mismatch"
            ) =>
        {
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

pub fn worktree_dirty_fingerprint(repo_path: impl AsRef<Path>) -> VibexResult<String> {
    let root = repo_root(repo_path.as_ref())?;
    let head = resolve_head(&root)?;
    let porcelain = run_git_read_owned(
        &root,
        &[
            "status".to_string(),
            "--porcelain=v1".to_string(),
            "--untracked-files=all".to_string(),
            "-z".to_string(),
        ],
    )?;
    let mut digest = Sha256::new();
    digest.update(head.as_bytes());
    digest.update([0]);
    digest.update(porcelain.as_bytes());
    Ok(format!("worktree-dirty-v1:{:x}", digest.finalize()))
}

pub fn worktree_merge_summary(
    repo_path: impl AsRef<Path>,
    target_head: &str,
    source_head: &str,
) -> VibexResult<GitWorktreeChangeSummary> {
    let root = repo_root(repo_path.as_ref())?;
    validate_commitish(target_head)?;
    validate_commitish(source_head)?;
    let commit_count = run_git_read_owned(
        &root,
        &[
            "rev-list".to_string(),
            "--count".to_string(),
            format!("{target_head}..{source_head}"),
        ],
    )?
    .trim()
    .parse::<u32>()
    .map_err(|error| {
        VibexError::process(
            "worktree_merge_summary_parse_failed",
            "failed to parse merge commit count",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    let numstat = run_git_read_owned(
        &root,
        &[
            "diff".to_string(),
            "--numstat".to_string(),
            format!("{target_head}...{source_head}"),
        ],
    )?;
    let mut file_count = 0_u32;
    let mut additions = 0_u32;
    let mut deletions = 0_u32;
    for line in numstat.lines() {
        let mut fields = line.splitn(3, '\t');
        let Some(added) = fields.next() else {
            continue;
        };
        let Some(deleted) = fields.next() else {
            continue;
        };
        if fields.next().is_none() {
            continue;
        }
        file_count = file_count.saturating_add(1);
        additions = additions.saturating_add(parse_numstat_count(added));
        deletions = deletions.saturating_add(parse_numstat_count(deleted));
    }
    Ok(GitWorktreeChangeSummary {
        commit_count,
        file_count,
        additions,
        deletions,
    })
}

pub fn unpushed_commit_count(
    repo_path: impl AsRef<Path>,
    branch: &str,
) -> VibexResult<Option<u32>> {
    let root = repo_root(repo_path.as_ref())?;
    validate_ref_arg(branch)?;
    let upstream = run_git_optional(
        &root,
        &[
            "rev-parse",
            "--abbrev-ref",
            "--symbolic-full-name",
            &format!("{branch}@{{upstream}}"),
        ],
    )?;
    let Some(upstream) = upstream
        .as_deref()
        .map(str::trim)
        .filter(|upstream| !upstream.is_empty())
    else {
        return Ok(None);
    };
    let count = run_git_read_owned(
        &root,
        &[
            "rev-list".to_string(),
            "--count".to_string(),
            format!("{upstream}..{branch}"),
        ],
    )?
    .trim()
    .parse::<u32>()
    .map_err(|error| {
        VibexError::process(
            "git_unpushed_count_parse_failed",
            "failed to parse unpushed commit count",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    Ok(Some(count))
}

pub fn active_git_operation(repo_path: impl AsRef<Path>) -> VibexResult<Option<String>> {
    let root = repo_root(repo_path.as_ref())?;
    if merge_head(&root)?.is_some() {
        return Ok(Some("merge".to_string()));
    }
    if run_git_optional(&root, &["rev-parse", "-q", "--verify", "CHERRY_PICK_HEAD"])?.is_some() {
        return Ok(Some("cherry_pick".to_string()));
    }
    let git_dir = run_git_read(&root, &["rev-parse", "--absolute-git-dir"])?;
    let git_dir = PathBuf::from(git_dir.trim());
    if git_dir.join("rebase-merge").exists() || git_dir.join("rebase-apply").exists() {
        return Ok(Some("rebase".to_string()));
    }
    Ok(None)
}

pub fn merge_head(repo_path: impl AsRef<Path>) -> VibexResult<Option<String>> {
    let root = repo_root(repo_path.as_ref())?;
    Ok(
        run_git_optional(&root, &["rev-parse", "-q", "--verify", "MERGE_HEAD"])?
            .map(|head| head.trim().to_string())
            .filter(|head| !head.is_empty()),
    )
}

pub fn worktree_conflicts(
    repo_path: impl AsRef<Path>,
) -> VibexResult<Vec<GitWorktreeConflictFile>> {
    let root = repo_root(repo_path.as_ref())?;
    let output = run_git_read_owned(
        &root,
        &["ls-files".to_string(), "-u".to_string(), "-z".to_string()],
    )?;
    let mut stages_by_path: HashMap<String, Vec<u8>> = HashMap::new();
    for entry in output.split('\0').filter(|entry| !entry.is_empty()) {
        let Some((metadata, path)) = entry.split_once('\t') else {
            continue;
        };
        let Some(stage) = metadata
            .split_whitespace()
            .nth(2)
            .and_then(|value| value.parse::<u8>().ok())
        else {
            continue;
        };
        stages_by_path
            .entry(path.to_string())
            .or_default()
            .push(stage);
    }
    let mut conflicts = stages_by_path
        .into_iter()
        .map(|(path, mut stages)| {
            stages.sort_unstable();
            stages.dedup();
            let binary = conflict_path_is_binary(&root, &path);
            let kind = if binary {
                GitWorktreeConflictKind::Binary
            } else {
                match stages.as_slice() {
                    [2, 3] => GitWorktreeConflictKind::BothAdded,
                    [1, 2] => GitWorktreeConflictKind::DeletedBySource,
                    [1, 3] => GitWorktreeConflictKind::DeletedByTarget,
                    [1, 2, 3] => GitWorktreeConflictKind::BothModified,
                    _ => GitWorktreeConflictKind::Other,
                }
            };
            GitWorktreeConflictFile {
                path,
                kind,
                binary,
                resolved: false,
            }
        })
        .collect::<Vec<_>>();
    conflicts.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(conflicts)
}

pub fn worktree_select_conflict_version(
    repo_path: impl AsRef<Path>,
    path: &str,
    version: GitWorktreeConflictVersion,
) -> VibexResult<Vec<GitWorktreeConflictFile>> {
    worktree_select_conflict_version_for_strategy(
        repo_path,
        path,
        version,
        GitWorktreeMergeStrategy::NoFfMerge,
    )
}

pub fn worktree_select_conflict_version_for_strategy(
    repo_path: impl AsRef<Path>,
    path: &str,
    version: GitWorktreeConflictVersion,
    strategy: GitWorktreeMergeStrategy,
) -> VibexResult<Vec<GitWorktreeConflictFile>> {
    let root = repo_root(repo_path.as_ref())?;
    let _mutation = GitMutationGuard::claim(&root)?;
    validate_git_path(path)?;
    let operation_matches = match strategy {
        GitWorktreeMergeStrategy::NoFfMerge => merge_head(&root)?.is_some(),
        GitWorktreeMergeStrategy::RebaseAndMerge => {
            active_git_operation(&root)?.as_deref() == Some("rebase")
        }
        GitWorktreeMergeStrategy::Unknown => false,
    };
    if !operation_matches {
        return Err(VibexError::conflict(
            "worktree_merge_scene_missing",
            "workspace no longer has the expected integration operation",
        ));
    }
    let conflicts = worktree_conflicts(&root)?;
    let _conflict = conflicts
        .iter()
        .find(|conflict| conflict.path == path)
        .ok_or_else(|| {
            VibexError::conflict(
                "worktree_conflict_path_missing",
                "path is not an unresolved merge conflict",
            )
        })?;
    let stage = match version {
        GitWorktreeConflictVersion::Target => 2,
        GitWorktreeConflictVersion::Source => 3,
    };
    let has_stage = conflict_has_stage(&root, path, stage)?;
    if has_stage {
        run_git_owned(
            &root,
            &[
                "checkout-index".to_string(),
                "--force".to_string(),
                format!("--stage={stage}"),
                "--".to_string(),
                path.to_string(),
            ],
        )?;
    } else {
        let full_path = root.join(path);
        if full_path.is_file() || full_path.is_symlink() {
            std::fs::remove_file(&full_path).map_err(|error| {
                VibexError::storage(
                    "worktree_conflict_version_remove_failed",
                    "failed to apply the selected deleted file version",
                )
                .with_diagnostic("path", path)
                .with_diagnostic("error", error.to_string())
            })?;
        }
    }
    worktree_conflicts(&root)
}

pub fn worktree_stage_conflicts(
    workspace_id: WorkspaceId,
    repo_path: impl AsRef<Path>,
    paths: &[String],
) -> VibexResult<Vec<GitWorktreeConflictFile>> {
    let root = repo_root(repo_path.as_ref())?;
    let _mutation = GitMutationGuard::claim(&root)?;
    if paths.is_empty() {
        return Err(VibexError::validation(
            "worktree_conflict_paths_empty",
            "at least one conflict path is required",
        ));
    }
    let current = worktree_conflicts(&root)?;
    for path in paths {
        validate_git_path(path)?;
        if !current.iter().any(|conflict| conflict.path == *path) {
            return Err(VibexError::conflict(
                "worktree_conflict_path_missing",
                "path is not an unresolved merge conflict",
            )
            .with_diagnostic("path", path));
        }
    }
    let _ = workspace_id;
    let paths = validate_paths(paths)?;
    run_git_paths(&root, &["add"], &paths)?;
    worktree_conflicts(&root)
}

pub fn worktree_merge_continue(
    target_repo_path: impl AsRef<Path>,
    expected_source_head: &str,
    expected_target_branch: &str,
    expected_target_head: &str,
) -> VibexResult<String> {
    let root = repo_root(target_repo_path.as_ref())?;
    let _mutation = GitMutationGuard::claim(&root)?;
    verify_merge_scene(
        &root,
        expected_source_head,
        expected_target_branch,
        expected_target_head,
    )?;
    if !worktree_conflicts(&root)?.is_empty() {
        return Err(VibexError::conflict(
            "worktree_conflicts_unresolved",
            "all merge conflicts must be staged before continuing",
        ));
    }
    run_git_owned(
        &root,
        &[
            "-c".to_string(),
            "core.editor=true".to_string(),
            "commit".to_string(),
            "--no-edit".to_string(),
        ],
    )?;
    let head_after = resolve_head(&root)?;
    let parents = run_git_owned(
        &root,
        &[
            "rev-list".to_string(),
            "--parents".to_string(),
            "-n".to_string(),
            "1".to_string(),
            head_after.clone(),
        ],
    )?;
    let fields = parents.split_whitespace().collect::<Vec<_>>();
    if fields.len() != 3 || fields[1] != expected_target_head || fields[2] != expected_source_head {
        return Err(VibexError::conflict(
            "worktree_merge_commit_identity_mismatch",
            "completed merge commit does not have the expected parents",
        ));
    }
    Ok(head_after)
}

pub fn is_expected_merge_commit(
    repo_path: impl AsRef<Path>,
    commit: &str,
    expected_target_parent: &str,
    expected_source_parent: &str,
) -> VibexResult<bool> {
    let root = repo_root(repo_path.as_ref())?;
    validate_commitish(commit)?;
    validate_commitish(expected_target_parent)?;
    validate_commitish(expected_source_parent)?;
    let parents = run_git_owned(
        &root,
        &[
            "rev-list".to_string(),
            "--parents".to_string(),
            "-n".to_string(),
            "1".to_string(),
            commit.to_string(),
        ],
    )?;
    let fields = parents.split_whitespace().collect::<Vec<_>>();
    Ok(fields.len() == 3
        && fields[0] == commit
        && fields[1] == expected_target_parent
        && fields[2] == expected_source_parent)
}

pub fn worktree_merge_abort(
    target_repo_path: impl AsRef<Path>,
    expected_source_head: &str,
    expected_target_branch: &str,
    expected_target_head: &str,
) -> VibexResult<()> {
    let root = repo_root(target_repo_path.as_ref())?;
    let _mutation = GitMutationGuard::claim(&root)?;
    verify_merge_scene(
        &root,
        expected_source_head,
        expected_target_branch,
        expected_target_head,
    )?;
    run_git_owned(&root, &["merge".to_string(), "--abort".to_string()])?;
    if merge_head(&root)?.is_some()
        || resolve_head(&root)? != expected_target_head
        || status(WorkspaceId::new(), &root)?.dirty
    {
        return Err(VibexError::conflict(
            "worktree_merge_abort_unproven",
            "merge abort did not restore the exact clean target state",
        ));
    }
    Ok(())
}

pub fn worktree_restore(
    repo_path: impl AsRef<Path>,
    worktree_path: impl AsRef<Path>,
    branch: &str,
    expected_head: &str,
) -> VibexResult<GitWorktreeSummary> {
    let root = repo_root(repo_path.as_ref())?;
    let _mutation = GitMutationGuard::claim(&root)?;
    let path = worktree_path.as_ref();
    if !path.is_absolute() {
        return Err(VibexError::validation(
            "worktree_path_not_absolute",
            "restored worktree path must be absolute",
        ));
    }
    if path.exists() {
        return Err(VibexError::conflict(
            "worktree_restore_path_exists",
            "original worktree path is already occupied",
        ));
    }
    validate_ref_arg(branch)?;
    if resolve_ref_head(&root, branch)? != expected_head {
        return Err(VibexError::conflict(
            "worktree_source_head_changed",
            "worktree branch changed after archive",
        ));
    }
    run_git_owned(
        &root,
        &[
            "worktree".to_string(),
            "add".to_string(),
            path.to_string_lossy().to_string(),
            branch.to_string(),
        ],
    )?;
    worktree_list(WorkspaceId::new(), &root)?
        .worktrees
        .into_iter()
        .find(|worktree| same_path_identity(&worktree.path, path))
        .ok_or_else(|| {
            VibexError::process(
                "worktree_restore_missing_after_add",
                "restored worktree is missing from Git registration",
            )
        })
}

pub fn worktree_remove(
    repo_path: impl AsRef<Path>,
    request: &GitWorktreeDiscardRequest,
) -> VibexResult<String> {
    let root = repo_root(repo_path.as_ref())?;
    let _mutation = GitMutationGuard::claim(&root)?;
    let path = Path::new(&request.worktree_path);
    if path.as_os_str().is_empty() {
        return Err(VibexError::validation(
            "worktree_path_empty",
            "worktree path must not be empty",
        ));
    }
    if let Some(expected_head) = request.expected_head.as_deref() {
        let registered = worktree_list(request.workspace_id.clone(), &root)?
            .worktrees
            .into_iter()
            .find(|worktree| same_path_identity(&worktree.path, path))
            .ok_or_else(|| {
                VibexError::conflict(
                    "worktree_registration_missing",
                    "managed worktree is no longer registered with Git",
                )
            })?;
        if registered.head.as_deref() != Some(expected_head) {
            return Err(VibexError::conflict(
                "worktree_source_head_changed",
                "source head changed after worktree preflight",
            ));
        }
    }
    let mut args = vec!["worktree".to_string(), "remove".to_string()];
    if request.force {
        args.push("--force".to_string());
    }
    args.push(request.worktree_path.clone());
    let output = run_git_owned(&root, &args)?;
    Ok(output.trim().to_string())
}

pub fn stage(
    workspace_id: WorkspaceId,
    repo_path: impl AsRef<Path>,
    request: &GitStageRequest,
) -> VibexResult<GitStatusSummary> {
    let root = repo_root(repo_path.as_ref())?;
    let _mutation = GitMutationGuard::claim(&root)?;
    let paths = validate_paths(&request.paths)?;
    run_git_paths(&root, &["add"], &paths)?;
    status(workspace_id, root)
}

pub fn unstage(
    workspace_id: WorkspaceId,
    repo_path: impl AsRef<Path>,
    request: &GitStageRequest,
) -> VibexResult<GitStatusSummary> {
    let root = repo_root(repo_path.as_ref())?;
    let _mutation = GitMutationGuard::claim(&root)?;
    let paths = validate_paths(&request.paths)?;
    if run_git_paths(&root, &["restore", "--staged"], &paths).is_err() {
        run_git_paths(&root, &["reset"], &paths)?;
    }
    status(workspace_id, root)
}

pub fn revert(
    workspace_id: WorkspaceId,
    repo_path: impl AsRef<Path>,
    request: &GitStageRequest,
) -> VibexResult<GitStatusSummary> {
    let root = repo_root(repo_path.as_ref())?;
    let _mutation = GitMutationGuard::claim(&root)?;
    let paths = validate_paths(&request.paths)?;
    let status_before = status(workspace_id.clone(), &root)?;
    let mut tracked = Vec::new();
    for path in &paths {
        let untracked = status_before
            .changes
            .iter()
            .any(|change| change.path == *path && change.kind == GitChangeKind::Untracked);
        if untracked {
            let absolute = root.join(path);
            if absolute.is_dir() {
                std::fs::remove_dir_all(&absolute).map_err(|err| {
                    VibexError::storage(
                        "git_revert_untracked_failed",
                        "failed to remove untracked directory",
                    )
                    .with_diagnostic("path", path)
                    .with_diagnostic("error", err.to_string())
                })?;
            } else if absolute.exists() {
                std::fs::remove_file(&absolute).map_err(|err| {
                    VibexError::storage(
                        "git_revert_untracked_failed",
                        "failed to remove untracked file",
                    )
                    .with_diagnostic("path", path)
                    .with_diagnostic("error", err.to_string())
                })?;
            }
        } else {
            tracked.push(path.clone());
        }
    }
    if !tracked.is_empty() {
        run_git_paths(&root, &["restore", "--staged", "--worktree"], &tracked)?;
    }
    status(workspace_id, root)
}

/// Apply a single-hunk or partial unified patch to the Git index (`Stage` /
/// `Unstage`) or working tree (`Revert`) via `git apply`.
pub fn apply_patch(
    workspace_id: WorkspaceId,
    repo_path: impl AsRef<Path>,
    request: &GitApplyPatchRequest,
) -> VibexResult<GitStatusSummary> {
    let root = repo_root(repo_path.as_ref())?;
    let _mutation = GitMutationGuard::claim(&root)?;
    validate_git_path(&request.path)?;
    if request.patch.trim().is_empty() {
        return Err(VibexError::validation(
            "git_patch_empty",
            "git patch payload must not be empty",
        ));
    }
    if request.patch.len() > MAX_DIFF_BYTES {
        return Err(VibexError::validation(
            "git_patch_too_large",
            "git patch payload exceeds maximum allowed size",
        ));
    }
    let args: &[&str] = match request.mode {
        GitApplyPatchMode::Stage => &["apply", "--cached", "--recount", "--whitespace=nowarn"],
        GitApplyPatchMode::Unstage => &[
            "apply",
            "--cached",
            "--reverse",
            "--recount",
            "--whitespace=nowarn",
        ],
        GitApplyPatchMode::Revert => &["apply", "--reverse", "--recount", "--whitespace=nowarn"],
    };
    let mut child = git_command()
        .arg("-C")
        .arg(&root)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| {
            VibexError::process("git_spawn_failed", "failed to spawn git apply")
                .with_diagnostic("error", err.to_string())
        })?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(request.patch.as_bytes()).map_err(|err| {
            VibexError::process("git_apply_stdin_failed", "failed to write patch to git")
                .with_diagnostic("error", err.to_string())
        })?;
        if !request.patch.ends_with('\n') {
            stdin.write_all(b"\n").map_err(|err| {
                VibexError::process("git_apply_stdin_failed", "failed to write patch to git")
                    .with_diagnostic("error", err.to_string())
            })?;
        }
    }
    let output = child.wait_with_output().map_err(|err| {
        VibexError::process("git_apply_wait_failed", "failed to wait on git apply")
            .with_diagnostic("error", err.to_string())
    })?;
    if !output.status.success() {
        return Err(git_command_error(
            "git_apply_patch_failed",
            "git apply failed for selected hunk",
            &output,
        ));
    }
    status(workspace_id, root)
}

pub fn commit(
    workspace_id: WorkspaceId,
    repo_path: impl AsRef<Path>,
    request: &GitCommitRequest,
) -> VibexResult<GitCommitResult> {
    let root = repo_root(repo_path.as_ref())?;
    let _mutation = GitMutationGuard::claim(&root)?;
    let message = request.message.trim();
    if message.is_empty() {
        return Err(VibexError::validation(
            "empty_commit_message",
            "commit message must not be empty",
        ));
    }
    let paths = if request.paths.is_empty() {
        Vec::new()
    } else {
        validate_paths(&request.paths)?
    };
    if paths.is_empty() && !has_staged_changes(&root)? {
        return Err(VibexError::conflict(
            "no_staged_changes",
            "there are no staged changes to commit",
        ));
    }
    if !paths.is_empty() {
        let status_before = status(workspace_id.clone(), &root)?;
        // Selected paths can reference work-tree changes git would not include
        // in a plain commit: untracked files (and untracked directories
        // reported with a trailing slash) must be staged first, otherwise the
        // pathspec-based commit fails. Staging here makes the intent explicit:
        // checking a file in the workbench panel means "add it and commit it".
        let untracked_paths = status_before
            .changes
            .iter()
            .filter(|change| change.kind == GitChangeKind::Untracked)
            .map(|change| normalize_repo_path(&change.path))
            .collect::<std::collections::HashSet<_>>();
        let stageable = paths
            .iter()
            .filter(|path| untracked_paths.contains(&normalize_repo_path(path)))
            .cloned()
            .collect::<Vec<_>>();
        if !stageable.is_empty() {
            run_git_paths(&root, &["add"], &stageable)?;
        }
    }
    let output = commit_output(&root, message, &paths, request.amend)?;
    let short_commit = run_git(&root, &["rev-parse", "--short", "HEAD"])?
        .trim()
        .to_string();
    let push_result = if request.push_after {
        let push_request = GitRemoteActionRequest {
            workspace_id: workspace_id.clone(),
            kind: GitRemoteActionKind::Push,
            remote: None,
            branch: None,
            pull_strategy: None,
        };
        Some(remote_action_inner(
            workspace_id.clone(),
            &root,
            &push_request,
        )?)
    } else {
        None
    };
    Ok(GitCommitResult {
        workspace_id,
        short_commit,
        summary: output.trim().to_string(),
        committed_at_ms: unix_timestamp_ms(),
        push_result,
    })
}

pub fn merge(
    workspace_id: WorkspaceId,
    repo_path: impl AsRef<Path>,
    request: &GitMergeRequest,
) -> VibexResult<GitMergeResult> {
    let root = repo_root(repo_path.as_ref())?;
    let _mutation = GitMutationGuard::claim(&root)?;

    let mut args = vec!["merge".to_string()];
    match request.action {
        GitMergeAction::Merge => {
            let source_ref = request
                .source_ref
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    VibexError::validation(
                        "git_merge_source_required",
                        "sourceRef is required when action is `merge`",
                    )
                })?;
            validate_existing_commitish(&root, source_ref)?;
            if request.no_ff {
                args.push("--no-ff".to_string());
            }
            if request.squash {
                args.push("--squash".to_string());
            }
            if let Some(message) = request
                .message
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                args.push("-m".to_string());
                args.push(message.to_string());
            }
            args.push(source_ref.to_string());
        }
        GitMergeAction::Continue => {
            args.push("--continue".to_string());
        }
        GitMergeAction::Abort => {
            args.push("--abort".to_string());
        }
    }

    let output = run_git_non_interactive(&root, &args)?;
    let combined = combine_git_output(&output);
    if !output.status.success() {
        let conflicts = worktree_conflicts(&root).unwrap_or_default();
        if !conflicts.is_empty() {
            let status_after = status(workspace_id.clone(), &root).ok();
            return Ok(GitMergeResult {
                workspace_id,
                action: request.action,
                summary: if combined.is_empty() {
                    "Merge stopped with conflicts.".to_string()
                } else {
                    combined
                },
                conflicted: true,
                conflicts,
                status_after,
            });
        }
        return Err(git_command_error(
            "git_merge_failed",
            "git merge command failed",
            &output,
        ));
    }

    let status_after = status(workspace_id.clone(), &root).ok();
    Ok(GitMergeResult {
        workspace_id,
        action: request.action,
        summary: if combined.is_empty() {
            format!("git merge ({:?}) completed.", request.action)
        } else {
            combined
        },
        conflicted: false,
        conflicts: Vec::new(),
        status_after,
    })
}

pub fn rebase(
    workspace_id: WorkspaceId,
    repo_path: impl AsRef<Path>,
    request: &GitRebaseRequest,
) -> VibexResult<GitRebaseResult> {
    let root = repo_root(repo_path.as_ref())?;
    let _mutation = GitMutationGuard::claim(&root)?;

    let mut args = vec!["rebase".to_string()];
    match request.action {
        GitRebaseAction::Rebase => {
            let onto_ref = request
                .onto_ref
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    VibexError::validation(
                        "git_rebase_onto_required",
                        "ontoRef is required when action is `rebase`",
                    )
                })?;
            validate_existing_commitish(&root, onto_ref)?;
            args.push(onto_ref.to_string());
        }
        GitRebaseAction::Continue => {
            args.push("--continue".to_string());
        }
        GitRebaseAction::Skip => {
            args.push("--skip".to_string());
        }
        GitRebaseAction::Abort => {
            args.push("--abort".to_string());
        }
    }

    let output = run_git_non_interactive(&root, &args)?;
    let combined = combine_git_output(&output);
    if !output.status.success() {
        let conflicts = worktree_conflicts(&root).unwrap_or_default();
        let active_rebase = active_git_operation(&root)
            .ok()
            .flatten()
            .is_some_and(|op| op == "rebase");
        if !conflicts.is_empty() || active_rebase {
            let status_after = status(workspace_id.clone(), &root).ok();
            return Ok(GitRebaseResult {
                workspace_id,
                action: request.action,
                summary: if combined.is_empty() {
                    "Rebase stopped with conflicts.".to_string()
                } else {
                    combined
                },
                conflicted: true,
                conflicts,
                status_after,
            });
        }
        return Err(git_command_error(
            "git_rebase_failed",
            "git rebase command failed",
            &output,
        ));
    }

    let status_after = status(workspace_id.clone(), &root).ok();
    Ok(GitRebaseResult {
        workspace_id,
        action: request.action,
        summary: if combined.is_empty() {
            format!("git rebase ({:?}) completed.", request.action)
        } else {
            combined
        },
        conflicted: false,
        conflicts: Vec::new(),
        status_after,
    })
}

pub fn stash(
    workspace_id: WorkspaceId,
    repo_path: impl AsRef<Path>,
    request: &GitStashRequest,
) -> VibexResult<GitStashResult> {
    let root = repo_root(repo_path.as_ref())?;
    if request.action == GitStashAction::List {
        let entries = stash_list_entries(&root)?;
        let summary = if entries.is_empty() {
            "No stash entries.".to_string()
        } else {
            format!("{} stash entries.", entries.len())
        };
        return Ok(GitStashResult {
            workspace_id,
            action: request.action,
            summary,
            entries,
            status_after: None,
            conflicted: false,
            conflicts: Vec::new(),
        });
    }

    let _mutation = GitMutationGuard::claim(&root)?;
    let before_top_oid = if request.action == GitStashAction::Push {
        run_git_optional(&root, &["rev-parse", "--verify", "--quiet", "refs/stash"])?
            .map(|value| value.trim().to_string())
    } else {
        None
    };
    let mut args = vec!["stash".to_string()];
    match request.action {
        GitStashAction::List => unreachable!(),
        GitStashAction::Push => {
            args.push("push".to_string());
            if request.include_untracked {
                args.push("--include-untracked".to_string());
            }
            if let Some(message) = request
                .message
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                args.push("-m".to_string());
                args.push(message.to_string());
            }
            if !request.paths.is_empty() {
                let mut clean_paths = Vec::with_capacity(request.paths.len());
                for path in &request.paths {
                    let trimmed = path.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    validate_git_path(trimmed)?;
                    clean_paths.push(trimmed.to_string());
                }
                if !clean_paths.is_empty() {
                    args.push("--".to_string());
                    args.extend(clean_paths);
                }
            }
        }
        GitStashAction::Apply => {
            let stash_ref = validate_optional_stash_ref(request.stash_ref.as_deref())?;
            verify_expected_stash_oid(&root, stash_ref, request.expected_oid.as_deref())?;
            args.push("apply".to_string());
            if let Some(stash_ref) = stash_ref {
                args.push(stash_ref.to_string());
            }
        }
        GitStashAction::Pop => {
            let stash_ref = validate_optional_stash_ref(request.stash_ref.as_deref())?;
            verify_expected_stash_oid(&root, stash_ref, request.expected_oid.as_deref())?;
            args.push("pop".to_string());
            if let Some(stash_ref) = stash_ref {
                args.push(stash_ref.to_string());
            }
        }
        GitStashAction::Drop => {
            let stash_ref = validate_optional_stash_ref(request.stash_ref.as_deref())?;
            verify_expected_stash_oid(&root, stash_ref, request.expected_oid.as_deref())?;
            args.push("drop".to_string());
            if let Some(stash_ref) = stash_ref {
                args.push(stash_ref.to_string());
            }
        }
        GitStashAction::Clear => {
            args.push("clear".to_string());
        }
        GitStashAction::Branch => {
            let branch_name = request
                .branch_name
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    VibexError::validation(
                        "git_stash_branch_required",
                        "branch name is required to create a branch from a stash",
                    )
                })?;
            validate_branch_name(&root, branch_name)?;
            let stash_ref = validate_optional_stash_ref(request.stash_ref.as_deref())?;
            verify_expected_stash_oid(&root, stash_ref, request.expected_oid.as_deref())?;
            args.push("branch".to_string());
            args.push(branch_name.to_string());
            if let Some(stash_ref) = stash_ref {
                args.push(stash_ref.to_string());
            }
        }
    }

    let output = run_git_non_interactive(&root, &args)?;
    let combined = combine_git_output(&output);
    if !output.status.success() {
        if matches!(request.action, GitStashAction::Apply | GitStashAction::Pop) {
            let conflicts = worktree_conflicts(&root).unwrap_or_default();
            if !conflicts.is_empty() {
                let entries = stash_list_entries(&root).unwrap_or_default();
                let status_after = status(workspace_id.clone(), &root).ok();
                return Ok(GitStashResult {
                    workspace_id,
                    action: request.action,
                    summary: if combined.is_empty() {
                        "Stash applied with merge conflicts; the stash entry was kept.".to_string()
                    } else {
                        combined
                    },
                    entries,
                    status_after,
                    conflicted: true,
                    conflicts,
                });
            }
        }
        return Err(git_command_error(
            "git_stash_failed",
            "git stash command failed",
            &output,
        ));
    }

    let entries = stash_list_entries(&root)?;
    if request.action == GitStashAction::Push
        && entries.first().and_then(|entry| entry.oid.as_deref()) == before_top_oid.as_deref()
    {
        return Err(VibexError::validation(
            "git_stash_nothing_to_save",
            "No local changes to stash. Enable include untracked files to stash untracked changes.",
        ));
    }
    let status_after = status(workspace_id.clone(), &root).ok();
    Ok(GitStashResult {
        workspace_id,
        action: request.action,
        summary: if combined.is_empty() {
            format!("git stash ({:?}) completed.", request.action)
        } else {
            combined
        },
        entries,
        status_after,
        conflicted: false,
        conflicts: Vec::new(),
    })
}

pub fn stash_detail(
    repo_path: impl AsRef<Path>,
    request: &GitStashDetailRequest,
) -> VibexResult<GitStashDetail> {
    let root = repo_root(repo_path.as_ref())?;
    let stash_ref = request.stash_ref.trim();
    if stash_ref.is_empty() {
        return Err(VibexError::validation(
            "git_stash_ref_required",
            "stash reference is required",
        ));
    }
    validate_ref_arg(stash_ref)?;
    verify_expected_stash_oid(&root, Some(stash_ref), request.expected_oid.as_deref())?;

    let entries = stash_list_entries(&root)?;
    let entry = entries
        .into_iter()
        .find(|candidate| {
            candidate.reference == stash_ref
                || request
                    .expected_oid
                    .as_deref()
                    .is_some_and(|oid| candidate.oid.as_deref() == Some(oid))
        })
        .ok_or_else(|| {
            VibexError::validation("git_stash_not_found", "stash entry was not found")
        })?;

    let files = stash_file_changes(&root, &entry.reference)?;
    let (patch, patch_truncated) = if request.include_patch {
        let (raw, capped) = run_git_diff_bounded_owned(
            &root,
            &[
                "-c".to_string(),
                "core.quotePath=false".to_string(),
                "stash".to_string(),
                "show".to_string(),
                "--include-untracked".to_string(),
                "--patch".to_string(),
                "--no-ext-diff".to_string(),
                "--find-renames".to_string(),
                entry.reference.clone(),
            ],
            false,
        )?;
        let (patch, truncated) = truncate_diff_capped(raw, capped);
        (Some(patch), truncated)
    } else {
        (None, false)
    };

    Ok(GitStashDetail {
        workspace_id: request.workspace_id.clone(),
        entry,
        files,
        patch,
        patch_truncated,
    })
}

fn stash_file_changes(root: &Path, stash_ref: &str) -> VibexResult<Vec<GitCommitFileChange>> {
    let numstat = run_git_read_owned(
        root,
        &[
            "-c".to_string(),
            "core.quotePath=false".to_string(),
            "stash".to_string(),
            "show".to_string(),
            "--include-untracked".to_string(),
            "--numstat".to_string(),
            "-z".to_string(),
            "-M".to_string(),
            stash_ref.to_string(),
        ],
    )?;
    let name_status = run_git_read_owned(
        root,
        &[
            "-c".to_string(),
            "core.quotePath=false".to_string(),
            "stash".to_string(),
            "show".to_string(),
            "--include-untracked".to_string(),
            "--name-status".to_string(),
            "-z".to_string(),
            "-M".to_string(),
            stash_ref.to_string(),
        ],
    )?;
    let status_by_path = parse_name_status(&name_status);
    Ok(parse_numstat(&numstat, &status_by_path))
}

fn verify_expected_stash_oid(
    root: &Path,
    stash_ref: Option<&str>,
    expected_oid: Option<&str>,
) -> VibexResult<()> {
    let Some(expected) = expected_oid
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return Ok(());
    };
    validate_commitish(expected)?;
    let target = stash_ref.unwrap_or("stash@{0}");
    let spec = format!("{target}^{{commit}}");
    let actual = run_git_optional(root, &["rev-parse", "--verify", "--quiet", &spec])?
        .map(|value| value.trim().to_string());
    if actual.as_deref() != Some(expected) {
        return Err(VibexError::conflict(
            "git_stash_oid_mismatch",
            "stash entry changed before operation; refresh stashes and try again",
        ));
    }
    Ok(())
}

fn validate_optional_stash_ref(value: Option<&str>) -> VibexResult<Option<&str>> {
    let Some(trimmed) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    validate_ref_arg(trimmed)?;
    Ok(Some(trimmed))
}

fn stash_list_entries(root: &Path) -> VibexResult<Vec<GitStashEntry>> {
    let output = run_git_read_owned(
        root,
        &[
            "stash".to_string(),
            "list".to_string(),
            "--format=%H%x1f%gd%x1f%ct%x1f%gs".to_string(),
        ],
    )?;
    let mut entries = Vec::new();
    for line in output.lines().filter(|line| !line.trim().is_empty()) {
        let mut parts = line.splitn(4, '\u{1f}');
        let oid = parts
            .next()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        let reference = parts.next().unwrap_or_default().trim().to_string();
        let created_at_ms = parts
            .next()
            .and_then(|value| unix_seconds_to_ms(value.trim()));
        let summary = parts.next().unwrap_or_default().trim().to_string();
        let branch = parse_stash_branch(&summary);
        if !reference.is_empty() {
            entries.push(GitStashEntry {
                reference,
                oid,
                summary,
                branch,
                created_at_ms,
            });
        }
    }
    Ok(entries)
}

fn parse_stash_branch(summary: &str) -> Option<String> {
    let rest = summary
        .strip_prefix("WIP on ")
        .or_else(|| summary.strip_prefix("On "))?;
    let branch = rest.split(':').next()?.trim();
    (!branch.is_empty()).then(|| branch.to_string())
}

fn run_git_non_interactive(root: &Path, args: &[String]) -> VibexResult<Output> {
    let mut command = git_command();
    command
        .current_dir(root)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_EDITOR", "true")
        .args(["-c", "core.editor=true"])
        .args(args);
    run_bounded_command_output(
        &mut command,
        MAX_GIT_READ_STDOUT_BYTES,
        GIT_MUTATION_TIMEOUT,
    )
    .map_err(|error| error.with_diagnostic("path", root.display().to_string()))
}

fn combine_git_output(output: &Output) -> String {
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    match (stdout.is_empty(), stderr.is_empty()) {
        (true, true) => String::new(),
        (false, true) => stdout,
        (true, false) => stderr,
        (false, false) => format!("{stdout}\n{stderr}"),
    }
}

pub fn run_git_smoke(repo_path: impl AsRef<Path>) -> VibexResult<GitSmokeResult> {
    let status = git_status(repo_path)?;
    Ok(GitSmokeResult {
        diff_available: true,
        status,
    })
}

fn ensure_git_repo(repo_path: &Path) -> VibexResult<()> {
    if !repo_path.exists() {
        return Err(
            VibexError::validation("repo_path_missing", "Git path does not exist")
                .with_diagnostic("path", repo_path.display().to_string()),
        );
    }

    let mut command = git_read_command();
    command
        .arg("-C")
        .arg(repo_path)
        .args(["rev-parse", "--is-inside-work-tree"]);
    let output = run_command_with_timeout_and_cap(
        &mut command,
        Some(MAX_GIT_READ_STDOUT_BYTES),
        GIT_READ_TIMEOUT,
    )?;
    ensure_git_stdout_within_cap(&output)?;

    if !output.status.is_some_and(|status| status.success())
        || String::from_utf8_lossy(&output.stdout).trim() != "true"
    {
        return Err(VibexError::validation(
            "not_git_repository",
            "path is not inside a Git work tree",
        )
        .with_diagnostic("path", repo_path.display().to_string()));
    }

    Ok(())
}

fn repo_root(repo_path: &Path) -> VibexResult<PathBuf> {
    ensure_git_repo(repo_path)?;
    Ok(PathBuf::from(
        run_git_read(repo_path, &["rev-parse", "--show-toplevel"])?.trim(),
    ))
}

fn parse_porcelain(root: &Path, porcelain: &str) -> Vec<GitChange> {
    // `-z` records are NUL separated as `XY <path>`; rename and copy entries
    // are followed by a second NUL-separated field carrying the original path.
    let mut records = porcelain.split('\0').peekable();
    let mut changes = Vec::new();
    while let Some(record) = records.next() {
        if record.len() < 4 {
            continue;
        }
        let bytes = record.as_bytes();
        let x = bytes[0] as char;
        let y = bytes[1] as char;
        let path = record[3..].to_string();
        let original_path = if x == 'R' || x == 'C' {
            records.next().map(str::to_string)
        } else {
            None
        };
        if x == '?' && y == '?' {
            // `git status` collapses untracked directories to `dir/`; the
            // working tree needs one change per file so each file can be
            // staged and committed individually.
            changes.extend(expand_untracked_directory(root, &path));
            continue;
        }
        let kind = change_kind(x, y);
        changes.push(GitChange {
            path,
            original_path,
            kind,
            staged: x != ' ' && x != '?',
            unstaged: y != ' ' || x == '?',
            additions: 0,
            deletions: 0,
        });
    }
    changes
}

fn expand_untracked_directory(root: &Path, raw_path: &str) -> Vec<GitChange> {
    let Some(directory) = raw_path.strip_suffix('/') else {
        return vec![GitChange {
            path: raw_path.to_string(),
            original_path: None,
            kind: GitChangeKind::Untracked,
            staged: false,
            unstaged: true,
            additions: 0,
            deletions: 0,
        }];
    };
    // `-z` keeps every path unquoted and new-line separated even when a
    // repository contains quoted or newline-bearing names.
    let mut command = git_read_command();
    command
        .arg("-C")
        .arg(root)
        .args(["ls-files", "--others", "--exclude-standard", "-z", "--"])
        .arg(directory);
    let Ok(output) = run_command_with_timeout_and_cap(
        &mut command,
        Some(MAX_GIT_READ_STDOUT_BYTES),
        GIT_READ_TIMEOUT,
    ) else {
        return Vec::new();
    };
    if output.stdout_capped || !output.status.is_some_and(|status| status.success()) {
        return Vec::new();
    }
    let Ok(stdout) = String::from_utf8(output.stdout) else {
        return Vec::new();
    };
    stdout
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(|path| GitChange {
            path: path.to_string(),
            original_path: None,
            kind: GitChangeKind::Untracked,
            staged: false,
            unstaged: true,
            additions: 0,
            deletions: 0,
        })
        .collect()
}

fn enrich_status_changes(root: &Path, mut changes: Vec<GitChange>) -> VibexResult<Vec<GitChange>> {
    let stats = status_numstat(root)?;
    for change in &mut changes {
        if change.kind == GitChangeKind::Untracked {
            change.additions = count_untracked_file_lines(root, &change.path);
            change.deletions = 0;
            continue;
        }
        if let Some((additions, deletions)) = stats.get(&change.path) {
            change.additions = *additions;
            change.deletions = *deletions;
        }
    }
    Ok(changes)
}

fn status_numstat(root: &Path) -> VibexResult<HashMap<String, (u32, u32)>> {
    let mut stats = HashMap::new();
    merge_status_numstat(
        &mut stats,
        &run_git_read_owned(
            root,
            &[
                "-c".to_string(),
                "core.quotePath=false".to_string(),
                "diff".to_string(),
                "--numstat".to_string(),
                "-z".to_string(),
                "-M".to_string(),
            ],
        )?,
    );
    merge_status_numstat(
        &mut stats,
        &run_git_read_owned(
            root,
            &[
                "-c".to_string(),
                "core.quotePath=false".to_string(),
                "diff".to_string(),
                "--cached".to_string(),
                "--numstat".to_string(),
                "-z".to_string(),
                "-M".to_string(),
            ],
        )?,
    );
    Ok(stats)
}

/// One record of `git diff --numstat -z`.
///
/// A plain record is `additions\tdeletions\tpath`. A rename or copy record
/// stops after the second tab and carries its two paths as separate
/// NUL-separated fields, source first: `additions\tdeletions\t\0source\0dest`.
/// `path` is therefore the destination, which is the path `git status` also
/// reports for the change.
struct NumstatRecord<'a> {
    additions: &'a str,
    deletions: &'a str,
    path: &'a str,
    original_path: Option<&'a str>,
}

fn parse_numstat_records(output: &str) -> Vec<NumstatRecord<'_>> {
    let mut records = output.split('\0');
    let mut parsed = Vec::new();
    while let Some(record) = records.next() {
        if record.is_empty() {
            continue;
        }
        let mut fields = record.split('\t');
        let (Some(additions), Some(deletions), Some(path)) =
            (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let (path, original_path) = if path.is_empty() {
            // Rename/copy: the inline path is empty and the two real paths
            // follow as their own NUL-separated fields.
            let (Some(source), Some(destination)) = (records.next(), records.next()) else {
                continue;
            };
            (destination, Some(source))
        } else {
            (path, None)
        };
        parsed.push(NumstatRecord {
            additions,
            deletions,
            path,
            original_path,
        });
    }
    parsed
}

fn merge_status_numstat(stats: &mut HashMap<String, (u32, u32)>, output: &str) {
    for record in parse_numstat_records(output) {
        let entry = stats.entry(record.path.to_string()).or_insert((0, 0));
        entry.0 += parse_numstat_count(record.additions);
        entry.1 += parse_numstat_count(record.deletions);
    }
}

fn count_untracked_file_lines(root: &Path, path: &str) -> u32 {
    let full_path = root.join(path);
    let Ok(content) = read_regular_utf8_bounded(&full_path, MAX_DIFF_BYTES) else {
        return 0;
    };
    if content.is_empty() {
        return 0;
    }
    content.lines().count() as u32
}

fn change_kind(x: char, y: char) -> GitChangeKind {
    if x == '?' {
        return GitChangeKind::Untracked;
    }
    if x == 'U' || y == 'U' || (x == 'A' && y == 'A') || (x == 'D' && y == 'D') {
        return GitChangeKind::Unmerged;
    }
    let code = if y != ' ' { y } else { x };
    match code {
        'A' => GitChangeKind::Added,
        'M' => GitChangeKind::Modified,
        'D' => GitChangeKind::Deleted,
        'R' => GitChangeKind::Renamed,
        'C' => GitChangeKind::Copied,
        'T' => GitChangeKind::TypeChanged,
        _ => GitChangeKind::Unknown,
    }
}

fn conflict_has_stage(root: &Path, path: &str, expected_stage: u8) -> VibexResult<bool> {
    let output = run_git_read_owned(
        root,
        &[
            "ls-files".to_string(),
            "-u".to_string(),
            "--".to_string(),
            path.to_string(),
        ],
    )?;
    Ok(output.lines().any(|line| {
        line.split_once('\t')
            .and_then(|(metadata, _)| metadata.split_whitespace().nth(2))
            .and_then(|stage| stage.parse::<u8>().ok())
            == Some(expected_stage)
    }))
}

fn conflict_path_is_binary(root: &Path, path: &str) -> bool {
    let Ok((file, _metadata)) = open_non_symlink_regular_file(&root.join(path)) else {
        return false;
    };
    let mut bytes = Vec::with_capacity(MAX_CONFLICT_BINARY_PROBE_BYTES);
    if file
        .take(MAX_CONFLICT_BINARY_PROBE_BYTES as u64)
        .read_to_end(&mut bytes)
        .is_err()
    {
        return false;
    }
    bytes.contains(&0)
}

fn verify_merge_scene(
    root: &Path,
    expected_source_head: &str,
    expected_target_branch: &str,
    expected_target_head: &str,
) -> VibexResult<()> {
    validate_commitish(expected_source_head)?;
    validate_ref_arg(expected_target_branch)?;
    validate_commitish(expected_target_head)?;
    if merge_head(root)?.as_deref() != Some(expected_source_head) {
        return Err(VibexError::conflict(
            "worktree_merge_head_changed",
            "active merge does not match the fixed source head",
        ));
    }
    if current_branch(root)?.as_deref() != Some(expected_target_branch) {
        return Err(VibexError::conflict(
            "worktree_target_branch_changed",
            "target branch changed during merge resolution",
        ));
    }
    if resolve_head(root)? != expected_target_head {
        return Err(VibexError::conflict(
            "worktree_target_head_changed",
            "target head changed during merge resolution",
        ));
    }
    Ok(())
}

fn verify_rebase_start(
    source_root: &Path,
    target_root: &Path,
    source_branch: &str,
    expected_source_head: &str,
    expected_target_branch: &str,
    expected_target_head: &str,
) -> VibexResult<()> {
    validate_ref_arg(source_branch)?;
    validate_commitish(expected_source_head)?;
    validate_ref_arg(expected_target_branch)?;
    validate_commitish(expected_target_head)?;
    verify_same_repository(source_root, target_root)?;
    if current_branch(source_root)?.as_deref() != Some(source_branch)
        || resolve_head(source_root)? != expected_source_head
        || resolve_ref_head(source_root, source_branch)? != expected_source_head
    {
        return Err(VibexError::conflict(
            "worktree_source_head_changed",
            "source branch changed before rebase",
        ));
    }
    if status(WorkspaceId::new(), source_root)?.dirty {
        return Err(VibexError::conflict(
            "worktree_rebase_dirty_source",
            "source worktree has uncommitted changes",
        ));
    }
    verify_target_for_rebase(target_root, expected_target_branch, expected_target_head)
}

fn verify_rebase_completed_source(
    source_root: &Path,
    target_root: &Path,
    source_branch: &str,
    expected_target_branch: &str,
    expected_target_head: &str,
) -> VibexResult<String> {
    if active_git_operation(source_root)?.is_some() {
        return Err(VibexError::conflict(
            "worktree_rebase_incomplete",
            "source worktree still has an active Git operation",
        ));
    }
    let rebased_head = resolve_head(source_root)?;
    if current_branch(source_root)?.as_deref() != Some(source_branch)
        || resolve_ref_head(source_root, source_branch)? != rebased_head
        || status(WorkspaceId::new(), source_root)?.dirty
    {
        return Err(VibexError::conflict(
            "worktree_rebased_source_changed",
            "rebased source does not have the expected clean branch identity",
        ));
    }
    verify_target_for_rebase(target_root, expected_target_branch, expected_target_head)?;
    if !is_ancestor(target_root, expected_target_head, &rebased_head)? {
        return Err(VibexError::conflict(
            "worktree_rebase_result_invalid",
            "rebased source is not based on the fixed target head",
        ));
    }
    Ok(rebased_head)
}

fn verify_rebase_scene(
    source_root: &Path,
    target_root: &Path,
    source_branch: &str,
    expected_source_head: &str,
    expected_target_branch: &str,
    expected_target_head: &str,
) -> VibexResult<()> {
    validate_ref_arg(source_branch)?;
    validate_commitish(expected_source_head)?;
    validate_ref_arg(expected_target_branch)?;
    validate_commitish(expected_target_head)?;
    verify_same_repository(source_root, target_root)?;
    if active_git_operation(source_root)?.as_deref() != Some("rebase")
        || resolve_ref_head(source_root, source_branch)? != expected_source_head
        || rebase_state_value(source_root, "orig-head")?.as_deref() != Some(expected_source_head)
        || rebase_state_value(source_root, "onto")?.as_deref() != Some(expected_target_head)
        || rebase_state_value(source_root, "head-name")?.as_deref()
            != Some(format!("refs/heads/{source_branch}").as_str())
    {
        return Err(VibexError::conflict(
            "worktree_rebase_resolution_scene_changed",
            "source Git scene no longer matches the durable rebase operation",
        ));
    }
    verify_target_for_rebase(target_root, expected_target_branch, expected_target_head)
}

fn verify_target_for_rebase(
    target_root: &Path,
    expected_target_branch: &str,
    expected_target_head: &str,
) -> VibexResult<()> {
    if current_branch(target_root)?.as_deref() != Some(expected_target_branch) {
        return Err(VibexError::conflict(
            "worktree_target_branch_changed",
            "target branch changed during rebase integration",
        ));
    }
    if resolve_head(target_root)? != expected_target_head {
        return Err(VibexError::conflict(
            "worktree_target_head_changed",
            "target head changed during rebase integration",
        ));
    }
    if status(WorkspaceId::new(), target_root)?.dirty {
        return Err(VibexError::conflict(
            "worktree_merge_dirty_target",
            "target checkout has uncommitted changes",
        ));
    }
    Ok(())
}

fn verify_same_repository(left: &Path, right: &Path) -> VibexResult<()> {
    if repository_identity(left)?.comparison_key != repository_identity(right)?.comparison_key {
        return Err(VibexError::conflict(
            "worktree_repository_identity_mismatch",
            "source and target belong to different Git repositories",
        ));
    }
    Ok(())
}

fn rebase_state_value(root: &Path, name: &str) -> VibexResult<Option<String>> {
    let git_dir = PathBuf::from(run_git_read(root, &["rev-parse", "--absolute-git-dir"])?.trim());
    for directory in ["rebase-merge", "rebase-apply"] {
        let path = git_dir.join(directory).join(name);
        match read_regular_utf8_bounded(&path, MAX_GIT_METADATA_FILE_BYTES) {
            Ok(value) => return Ok(Some(value.trim().to_string())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(VibexError::storage(
                    "worktree_rebase_state_read_failed",
                    "failed to inspect the active rebase state",
                )
                .with_diagnostic("path", path.display().to_string())
                .with_diagnostic("error", error.to_string()));
            }
        }
    }
    Ok(None)
}

fn is_ancestor(root: &Path, ancestor: &str, descendant: &str) -> VibexResult<bool> {
    validate_commitish(ancestor)?;
    validate_commitish(descendant)?;
    let mut command = git_read_command();
    command
        .arg("-C")
        .arg(root)
        .args(["merge-base", "--is-ancestor", ancestor, descendant]);
    let output = run_command_with_timeout_and_cap(
        &mut command,
        Some(MAX_GIT_READ_STDOUT_BYTES),
        GIT_READ_TIMEOUT,
    )?;
    ensure_git_stdout_within_cap(&output)?;
    match output.status.and_then(|status| status.code()) {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(git_command_error_from_parts(
            "git_command_failed",
            "git merge-base failed",
            output.status,
            &output.stdout,
            &output.stderr,
        )),
    }
}

fn is_untracked(root: &Path, path: &str) -> VibexResult<bool> {
    let porcelain = run_git_read(
        root,
        &[
            "-c",
            "core.quotePath=false",
            "status",
            "--porcelain=v1",
            "--",
            path,
        ],
    )?;
    Ok(porcelain.lines().any(|line| line.starts_with("?? ")))
}

fn has_staged_changes(root: &Path) -> VibexResult<bool> {
    let mut command = git_read_command();
    command
        .arg("-C")
        .arg(root)
        .args(["diff", "--staged", "--quiet"]);
    let output = run_command_with_timeout_and_cap(
        &mut command,
        Some(MAX_GIT_READ_STDOUT_BYTES),
        GIT_READ_TIMEOUT,
    )?;
    ensure_git_stdout_within_cap(&output)?;
    match output.status.and_then(|status| status.code()) {
        Some(0) => Ok(false),
        Some(1) => Ok(true),
        _ => Err(git_command_error_from_parts(
            "git_command_failed",
            "git staged diff check failed",
            output.status,
            &output.stdout,
            &output.stderr,
        )),
    }
}

fn commit_output(root: &Path, message: &str, paths: &[String], amend: bool) -> VibexResult<String> {
    let mut args = vec!["commit".to_string()];
    if amend {
        args.push("--amend".to_string());
    }
    if !paths.is_empty() {
        args.push("--only".to_string());
    }
    args.push("-m".to_string());
    args.push(message.to_string());
    if !paths.is_empty() {
        args.push("--".to_string());
        args.extend(paths.iter().cloned());
    }
    run_git_owned(root, &args)
}

/// The `git fetch` invocation a remote action asks for.
fn fetch_args(request: &GitRemoteActionRequest) -> VibexResult<Vec<String>> {
    let mut args = vec!["fetch".to_string()];
    if let Some(remote) = request.remote.as_deref() {
        validate_remote_name(remote)?;
        args.push(remote.to_string());
    }
    if let Some(branch) = request.branch.as_deref() {
        validate_ref_arg(branch)?;
        args.push(branch.to_string());
    }
    Ok(args)
}

/// Update the remote-tracking refs without touching the checked-out branch.
///
/// This is the panel's refresh action: it makes new upstream commits visible —
/// the ahead/behind badges and history — and leaves the working tree for the
/// developer to pull when they are ready. A repository without remotes has
/// nothing to fetch; the refresh behind this still succeeds locally.
fn fetch_output(root: &Path, request: &GitRemoteActionRequest) -> VibexResult<String> {
    if normalized_optional(&request.remote).is_none() && list_remotes(root)?.is_empty() {
        return Ok(String::new());
    }
    let args = fetch_args(request)?;
    let mut command = git_command();
    command
        .arg("-C")
        .arg(root)
        .stdin(std::process::Stdio::null())
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(&args);
    let output =
        run_bounded_command_output(&mut command, MAX_GIT_READ_STDOUT_BYTES, GIT_REMOTE_TIMEOUT)
            .map_err(|err| err.with_diagnostic("args", args.join(" ")))?;
    if !output.status.success() {
        return Err(
            git_command_error("git_command_failed", "git command failed", &output)
                .with_diagnostic("args", args.join(" ")),
        );
    }
    String::from_utf8(output.stdout).map_err(|err| {
        VibexError::process("git_output_not_utf8", "git output was not valid UTF-8")
            .with_diagnostic("error", err.to_string())
    })
}

/// Fetch, then integrate the checked-out branch with its upstream using the
/// requested [`GitPullStrategy`].
///
/// The default strategy (`FastForwardOnly`) performs a `--ff-only` merge so it
/// never silently invents a merge commit or enters a conflict state; when the
/// branch has diverged, it returns `git_pull_diverged` with `upstream`,
/// `ahead`, `behind`, and `branch` diagnostics so the caller can prompt for
/// `Rebase` or `Merge`. Explicit `Rebase` (`--autostash`) and `Merge`
/// (`--no-edit`) strategies integrate diverged branches non-interactively and
/// report conflict states with dedicated error codes.
fn pull_output(root: &Path, request: &GitRemoteActionRequest) -> VibexResult<String> {
    fetch_output(root, request)?;
    // When the branch moves, the integration output is the answer the caller
    // asked for; the ref plumbing the fetch printed is already implied by it.
    let strategy = request.pull_strategy.unwrap_or_default();
    Ok(sync_with_upstream(root, strategy)?.unwrap_or_default())
}

/// Integrate the checked-out branch with its upstream according to `strategy`.
///
/// Returns the git output when the branch moved and `None` when there was
/// nothing to do.
fn sync_with_upstream(root: &Path, strategy: GitPullStrategy) -> VibexResult<Option<String>> {
    if !matches!(strategy, GitPullStrategy::FastForwardOnly)
        && let Some(operation) = active_git_operation(root)?
    {
        return Err(VibexError::conflict(
            "git_pull_operation_in_progress",
            format!("cannot pull while a git {operation} is already in progress"),
        )
        .with_diagnostic("operation", operation));
    }
    let Some(upstream) = current_upstream(root)? else {
        return Err(VibexError::conflict(
            "git_pull_no_upstream",
            "the branch has no upstream to pull from",
        ));
    };
    let (ahead, behind) = ahead_behind(root, "HEAD", &upstream)?;
    if behind == 0 {
        return Ok(None);
    }

    match strategy {
        GitPullStrategy::FastForwardOnly => {
            if ahead > 0 {
                let mut error = VibexError::conflict(
                    "git_pull_diverged",
                    "the branch and its upstream have diverged; pull cannot fast-forward",
                )
                .with_diagnostic("upstream", &upstream)
                .with_diagnostic("ahead", ahead.to_string())
                .with_diagnostic("behind", behind.to_string());
                if let Some(branch) = current_branch(root).ok().flatten() {
                    error = error.with_diagnostic("branch", branch);
                }
                return Err(error);
            }
            // A merge, rebase or cherry-pick in progress owns the working tree;
            // keep the default pull from failing on an operation the developer
            // is already resolving.
            if active_git_operation(root)?.is_some() {
                return Ok(None);
            }
            let output = run_git_owned(
                root,
                &[
                    "merge".to_string(),
                    "--ff-only".to_string(),
                    "--no-edit".to_string(),
                    upstream.clone(),
                ],
            )?;
            if resolve_head(root)? != resolve_ref_head(root, &upstream)? {
                return Err(VibexError::conflict(
                    "git_pull_fast_forward_unproven",
                    "the fetch did not advance the local branch to its upstream",
                ));
            }
            Ok(Some(output))
        }
        GitPullStrategy::Rebase => {
            let output = run_git_non_interactive(
                root,
                &[
                    "rebase".to_string(),
                    "--autostash".to_string(),
                    upstream.clone(),
                ],
            )?;
            if !output.status.success() {
                let conflicts = worktree_conflicts(root).unwrap_or_default();
                let active_rebase = active_git_operation(root)
                    .ok()
                    .flatten()
                    .is_some_and(|op| op == "rebase");
                if !conflicts.is_empty() || active_rebase {
                    return Err(VibexError::conflict(
                        "git_pull_rebase_conflicts",
                        "pull with rebase stopped with conflicts; resolve conflicts and continue or abort rebase",
                    )
                    .with_diagnostic("upstream", &upstream)
                    .with_diagnostic("conflict_count", conflicts.len().to_string()));
                }
                return Err(git_command_error(
                    "git_pull_rebase_failed",
                    "git pull with rebase failed",
                    &output,
                ));
            }
            Ok(Some(combine_git_output(&output)))
        }
        GitPullStrategy::Merge => {
            let output = run_git_non_interactive(
                root,
                &[
                    "merge".to_string(),
                    "--no-edit".to_string(),
                    upstream.clone(),
                ],
            )?;
            if !output.status.success() {
                let conflicts = worktree_conflicts(root).unwrap_or_default();
                let active_merge = active_git_operation(root)
                    .ok()
                    .flatten()
                    .is_some_and(|op| op == "merge");
                if !conflicts.is_empty() || active_merge {
                    return Err(VibexError::conflict(
                        "git_pull_merge_conflicts",
                        "pull with merge stopped with conflicts; resolve conflicts and commit or abort merge",
                    )
                    .with_diagnostic("upstream", &upstream)
                    .with_diagnostic("conflict_count", conflicts.len().to_string()));
                }
                return Err(git_command_error(
                    "git_pull_merge_failed",
                    "git pull with merge failed",
                    &output,
                ));
            }
            Ok(Some(combine_git_output(&output)))
        }
    }
}

fn should_disable_branch_tracking(branch_name: &str, base_ref: &str) -> bool {
    let normalized = base_ref.strip_prefix("refs/remotes/").unwrap_or(base_ref);
    // Keep Git's automatic upstream tracking only when creating a local branch
    // with the same name as a remote-tracking ref (for example `feat/a` from
    // `origin/feat/a`). Creating `feat/a` from `origin/main` must pass
    // `--no-track` so subsequent `git push` does not fail under
    // `push.default=simple`.
    let same_remote_branch = normalized
        .split_once('/')
        .is_some_and(|(remote, remote_branch)| !remote.is_empty() && remote_branch == branch_name);
    !same_remote_branch
}

fn push_output(root: &Path, request: &GitRemoteActionRequest) -> VibexResult<String> {
    let remote = normalized_optional(&request.remote);
    let branch = normalized_optional(&request.branch);
    let explicit_target = remote.is_some() || branch.is_some();
    let args = match (remote, branch) {
        (Some(remote), Some(branch)) => {
            validate_remote_name(remote)?;
            validate_ref_arg(branch)?;
            vec![
                "push".to_string(),
                "--porcelain".to_string(),
                "-u".to_string(),
                remote.to_string(),
                branch.to_string(),
            ]
        }
        (Some(_), None) | (None, Some(_)) => {
            return Err(VibexError::validation(
                "git_push_target_incomplete",
                "push target requires both remote and branch",
            ));
        }
        (None, None) => {
            if current_upstream(root)?.is_some() {
                vec!["push".to_string(), "--porcelain".to_string()]
            } else {
                let branch = current_branch(root)?.ok_or_else(|| {
                    VibexError::conflict(
                        "git_push_detached_head",
                        "cannot push automatically from a detached HEAD",
                    )
                })?;
                if !remote_exists(root, "origin")? {
                    return Err(VibexError::conflict(
                        "git_push_no_origin",
                        "cannot push automatically because remote 'origin' is not configured",
                    ));
                }
                vec![
                    "push".to_string(),
                    "--porcelain".to_string(),
                    "-u".to_string(),
                    "origin".to_string(),
                    branch,
                ]
            }
        }
    };
    run_git_push(root, &args, explicit_target)
}

fn run_git_push(root: &Path, args: &[String], explicit_target: bool) -> VibexResult<String> {
    let mut command = git_command();
    command
        .arg("-C")
        .arg(root)
        .stdin(std::process::Stdio::null())
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(args);
    let output =
        run_bounded_command_output(&mut command, MAX_GIT_READ_STDOUT_BYTES, GIT_REMOTE_TIMEOUT)
            .map_err(|err| err.with_diagnostic("args", args.join(" ")))?;

    if !output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        if is_push_rejected_non_fast_forward(&stdout, &stderr) {
            return Err(push_rejected_non_fast_forward_error(root, &output, args));
        }
        if !explicit_target
            && let Some(mismatch_error) = detect_push_upstream_mismatch(root, &output, args)
        {
            return Err(mismatch_error);
        }
        return Err(
            git_command_error("git_command_failed", "git command failed", &output)
                .with_diagnostic("args", args.join(" ")),
        );
    }

    String::from_utf8(output.stdout).map_err(|err| {
        VibexError::process("git_output_not_utf8", "git output was not valid UTF-8")
            .with_diagnostic("error", err.to_string())
    })
}

fn detect_push_upstream_mismatch(
    root: &Path,
    output: &Output,
    args: &[String],
) -> Option<VibexError> {
    if output.status.code() != Some(128) || !output.stdout.is_empty() {
        return None;
    }
    let branch = current_branch(root).ok().flatten()?;
    let remote = run_git_optional(
        root,
        &["config", "--get", &format!("branch.{branch}.remote")],
    )
    .ok()
    .flatten()
    .map(|value| value.trim().to_string())
    .filter(|value| !value.is_empty() && value != ".")?;
    let merge_ref = run_git_optional(
        root,
        &["config", "--get", &format!("branch.{branch}.merge")],
    )
    .ok()
    .flatten()
    .map(|value| value.trim().to_string())?;
    let upstream_branch = merge_ref.strip_prefix("refs/heads/")?.trim();
    if upstream_branch.is_empty() || upstream_branch == branch {
        return None;
    }
    // Only `push.default=simple` (Git's default when unset) rejects an
    // upstream whose remote branch name differs from the local branch name,
    // and only when the push remote matches the fetch remote and no explicit
    // `remote.<remote>.push` refspec overrides default push resolution.
    let push_default = run_git_optional(root, &["config", "--get", "push.default"])
        .ok()
        .flatten()
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty());
    if push_default.as_deref().is_some_and(|mode| mode != "simple") {
        return None;
    }
    let push_remote = run_git_optional(
        root,
        &["config", "--get", &format!("branch.{branch}.pushRemote")],
    )
    .ok()
    .flatten()
    .or_else(|| {
        run_git_optional(root, &["config", "--get", "remote.pushDefault"])
            .ok()
            .flatten()
    })
    .map(|value| value.trim().to_string())
    .filter(|value| !value.is_empty());
    if push_remote
        .as_deref()
        .is_some_and(|target| target != remote.as_str())
    {
        return None;
    }
    if run_git_optional(
        root,
        &["config", "--get-all", &format!("remote.{remote}.push")],
    )
    .ok()
    .flatten()
    .is_some_and(|value| !value.trim().is_empty())
    {
        return None;
    }

    let upstream = current_upstream(root)
        .ok()
        .flatten()
        .unwrap_or_else(|| format!("{remote}/{upstream_branch}"));
    let mut error = VibexError::conflict(
        "git_push_upstream_mismatch",
        "the upstream branch name does not match the current branch name; choose an explicit push target",
    )
    .with_diagnostic("status", output.status.to_string())
    .with_diagnostic("args", args.join(" "))
    .with_diagnostic("branch", branch)
    .with_diagnostic("remote", remote)
    .with_diagnostic("upstream", upstream)
    .with_diagnostic("upstream_branch", upstream_branch);
    let detail = git_command_failure_detail(output);
    if !detail.is_empty() {
        error = error.with_diagnostic("stderr", detail);
    }
    Some(error)
}

fn is_push_rejected_non_fast_forward(stdout: &str, stderr: &str) -> bool {
    let matches_rejection_summary = |line: &str| {
        let lower = line.to_ascii_lowercase();
        lower.contains("[rejected]")
            && !lower.contains("[remote rejected]")
            && (lower.contains("(fetch first)") || lower.contains("(non-fast-forward)"))
    };

    stdout.lines().any(|line| {
        let mut fields = line.split('\t');
        matches!(fields.next(), Some("!"))
            && fields.next().is_some()
            && fields.next().is_some_and(matches_rejection_summary)
    }) || stderr.lines().any(matches_rejection_summary)
}

fn push_rejected_non_fast_forward_error(
    root: &Path,
    output: &Output,
    args: &[String],
) -> VibexError {
    let mut error = VibexError::conflict(
        "git_push_rejected_non_fast_forward",
        "remote contains commits that are not present locally; pull and integrate before pushing",
    )
    .with_diagnostic("status", output.status.to_string())
    .with_diagnostic("args", args.join(" "));
    let detail = git_command_failure_detail(output);
    if !detail.is_empty() {
        error = error.with_diagnostic("stderr", detail);
    }
    if let Some(branch) = current_branch(root).ok().flatten() {
        error = error.with_diagnostic("branch", branch);
    }
    if let Some(upstream) = current_upstream(root).ok().flatten() {
        if let Ok((ahead, behind)) = ahead_behind(root, "HEAD", &upstream) {
            error = error
                .with_diagnostic("ahead", ahead.to_string())
                .with_diagnostic("behind", behind.to_string());
        }
        error = error.with_diagnostic("upstream", upstream);
    }
    error
}

fn current_branch(root: &Path) -> VibexResult<Option<String>> {
    Ok(
        run_git_optional(root, &["symbolic-ref", "--short", "-q", "HEAD"])?
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty()),
    )
}

fn current_upstream(root: &Path) -> VibexResult<Option<String>> {
    Ok(run_git_optional(
        root,
        &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"],
    )?
    .map(|value| value.trim().to_string())
    .filter(|value| !value.is_empty()))
}

fn remote_exists(root: &Path, name: &str) -> VibexResult<bool> {
    Ok(list_remotes(root)?
        .iter()
        .any(|remote| remote.name.as_str() == name))
}

fn remote_action_summary(kind: GitRemoteActionKind, output: &str) -> String {
    let output = output.trim();
    if !output.is_empty() {
        return output.to_string();
    }
    match kind {
        GitRemoteActionKind::Fetch => "fetch completed".to_string(),
        GitRemoteActionKind::Pull => "pull completed".to_string(),
        GitRemoteActionKind::Push => "push completed".to_string(),
    }
}

fn history_authors(
    root: &Path,
    ref_name: Option<&str>,
    all_branches: bool,
) -> VibexResult<Vec<GitHistoryAuthor>> {
    let mut args = vec![
        "log".to_string(),
        "--pretty=format:%an%x1f%ae%x1e".to_string(),
    ];
    if all_branches {
        args.push("--branches".to_string());
        args.push("--remotes".to_string());
        args.push("--tags".to_string());
        args.push("HEAD".to_string());
    } else if let Some(ref_name) = ref_name {
        args.push(ref_name.to_string());
    }
    let output = run_git_read_owned(root, &args)?;
    let mut authors = Vec::new();
    for record in output.trim_end_matches('\x1e').split('\x1e') {
        if record.trim().is_empty() {
            continue;
        }
        let fields: Vec<&str> = record.trim_start_matches('\n').split('\x1f').collect();
        if fields.len() != 2 {
            continue;
        }
        let author = GitHistoryAuthor {
            name: fields[0].to_string(),
            email: fields[1].to_string(),
        };
        if !authors.iter().any(|existing: &GitHistoryAuthor| {
            existing.name == author.name && existing.email == author.email
        }) {
            authors.push(author);
        }
    }
    Ok(authors)
}

fn parse_history_output(output: &str) -> VibexResult<Vec<GitCommitSummary>> {
    output
        .trim_end_matches('\x1e')
        .split('\x1e')
        .filter(|record| !record.trim().is_empty())
        .map(parse_history_record)
        .collect()
}

fn parse_history_record(record: &str) -> VibexResult<GitCommitSummary> {
    let fields: Vec<&str> = record.trim_start_matches('\n').split('\x1f').collect();
    if fields.len() != 8 {
        return Err(VibexError::process(
            "git_history_parse_failed",
            "failed to parse git history output",
        )
        .with_diagnostic("fieldCount", fields.len().to_string()));
    }
    let (refs, ref_decorations) = parse_full_ref_decorations(fields[6]);
    Ok(GitCommitSummary {
        hash: fields[0].to_string(),
        short_hash: fields[1].to_string(),
        parents: split_space_list(fields[2]),
        author_name: fields[3].to_string(),
        author_email: fields[4].to_string(),
        authored_at_ms: unix_seconds_to_ms(fields[5]),
        refs,
        ref_decorations,
        subject: fields[7].trim_end().to_string(),
    })
}

fn parse_commit_detail_header(output: &str) -> VibexResult<(GitCommitSummary, Option<String>)> {
    let fields: Vec<&str> = output.splitn(9, '\x1f').collect();
    if fields.len() != 9 {
        return Err(VibexError::process(
            "git_commit_detail_parse_failed",
            "failed to parse git commit detail output",
        )
        .with_diagnostic("fieldCount", fields.len().to_string()));
    }
    let (refs, ref_decorations) = parse_full_ref_decorations(fields[6]);
    let summary = GitCommitSummary {
        hash: fields[0].to_string(),
        short_hash: fields[1].to_string(),
        parents: split_space_list(fields[2]),
        author_name: fields[3].to_string(),
        author_email: fields[4].to_string(),
        authored_at_ms: unix_seconds_to_ms(fields[5]),
        refs,
        ref_decorations,
        subject: fields[7].to_string(),
    };
    let body = fields[8].trim().to_string();
    Ok((summary, (!body.is_empty()).then_some(body)))
}

fn commit_file_changes(root: &Path, commit_hash: &str) -> VibexResult<Vec<GitCommitFileChange>> {
    let numstat = run_git_read_owned(
        root,
        &[
            "-c".to_string(),
            "core.quotePath=false".to_string(),
            "diff-tree".to_string(),
            "--root".to_string(),
            "--no-commit-id".to_string(),
            "--numstat".to_string(),
            "-z".to_string(),
            "-r".to_string(),
            "-M".to_string(),
            commit_hash.to_string(),
        ],
    )?;
    let name_status = run_git_read_owned(
        root,
        &[
            "-c".to_string(),
            "core.quotePath=false".to_string(),
            "diff-tree".to_string(),
            "--root".to_string(),
            "--no-commit-id".to_string(),
            "--name-status".to_string(),
            "-z".to_string(),
            "-r".to_string(),
            "-M".to_string(),
            commit_hash.to_string(),
        ],
    )?;
    let status_by_path = parse_name_status(&name_status);
    Ok(parse_numstat(&numstat, &status_by_path))
}

fn parse_name_status(output: &str) -> HashMap<String, (GitChangeKind, Option<String>)> {
    // `-z` records: `M\0path\0` for a plain change, `R075\0source\0dest\0` for
    // a rename or copy.
    let mut out = HashMap::new();
    let mut records = output.split('\0').filter(|record| !record.is_empty());
    while let Some(status) = records.next() {
        let renamed = status.starts_with('R') || status.starts_with('C');
        let (original_path, path) = if renamed {
            let (Some(source), Some(destination)) = (records.next(), records.next()) else {
                break;
            };
            (Some(source.to_string()), destination)
        } else {
            let Some(path) = records.next() else {
                break;
            };
            (None, path)
        };
        out.insert(path.to_string(), (status_code_kind(status), original_path));
    }
    out
}

fn parse_numstat(
    output: &str,
    status_by_path: &HashMap<String, (GitChangeKind, Option<String>)>,
) -> Vec<GitCommitFileChange> {
    parse_numstat_records(output)
        .into_iter()
        .map(|record| {
            let (kind, status_original_path) = status_by_path
                .get(record.path)
                .cloned()
                .unwrap_or((GitChangeKind::Modified, None));
            GitCommitFileChange {
                path: record.path.to_string(),
                original_path: record
                    .original_path
                    .map(str::to_string)
                    .or(status_original_path),
                kind,
                additions: parse_numstat_count(record.additions),
                deletions: parse_numstat_count(record.deletions),
            }
        })
        .collect()
}

fn parse_blame_output(output: &str) -> VibexResult<Vec<GitBlameLine>> {
    let mut lines = Vec::new();
    let mut commit_hash = String::new();
    let mut final_line_number = 0_u32;
    let mut author_name = String::new();
    let mut authored_at_ms = None;
    let mut summary = String::new();

    for line in output.lines() {
        if let Some(content) = line.strip_prefix('\t') {
            lines.push(GitBlameLine {
                line_number: final_line_number,
                commit_hash: commit_hash.clone(),
                short_hash: commit_hash.chars().take(8).collect(),
                author_name: author_name.clone(),
                authored_at_ms,
                summary: summary.clone(),
                content: content.to_string(),
            });
            continue;
        }
        if let Some(value) = line.strip_prefix("author ") {
            author_name = value.to_string();
            continue;
        }
        if let Some(value) = line.strip_prefix("author-time ") {
            authored_at_ms = unix_seconds_to_ms(value);
            continue;
        }
        if let Some(value) = line.strip_prefix("summary ") {
            summary = value.to_string();
            continue;
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() >= 3 && is_hash_like(parts[0]) {
            commit_hash = parts[0].to_string();
            final_line_number = parts[2].parse::<u32>().unwrap_or(0);
        }
    }

    Ok(lines)
}

fn list_branches(root: &Path) -> VibexResult<Vec<GitBranchSummary>> {
    let output = run_git_read(
        root,
        &[
            "for-each-ref",
            "--format=%(refname:short)%1f%(HEAD)%1f%(upstream:short)%1e",
            "refs/heads",
            "refs/remotes",
        ],
    )?;
    let records = output
        .trim_end_matches('\x1e')
        .split('\x1e')
        .filter_map(|record| {
            if record.trim().is_empty() {
                return None;
            }
            let fields = record
                .trim_start_matches('\n')
                .split('\x1f')
                .collect::<Vec<_>>();
            (fields.len() == 3 && !fields[0].ends_with("/HEAD")).then(|| {
                (
                    fields[0].to_string(),
                    fields[1] == "*",
                    (!fields[2].is_empty()).then(|| fields[2].to_string()),
                )
            })
        })
        .collect::<Vec<_>>();
    let current_ref = records
        .iter()
        .find(|(_, current, _)| *current)
        .map(|(name, _, _)| name.clone())
        .or_else(|| {
            run_git_optional(root, &["rev-parse", "--verify", "HEAD"])
                .ok()
                .flatten()
                .map(|_| "HEAD".to_string())
        });
    let mut branches = Vec::new();
    for (name, current, upstream) in records {
        let (ahead, behind) = upstream
            .as_deref()
            .map(|upstream| ahead_behind(root, &name, upstream).unwrap_or((0, 0)))
            .unwrap_or((0, 0));
        let (current_ahead, current_behind) = current_ref
            .as_deref()
            .filter(|current_ref| *current_ref != name)
            .map(|current_ref| ahead_behind(root, current_ref, &name).unwrap_or((0, 0)))
            .unwrap_or((0, 0));
        branches.push(GitBranchSummary {
            name,
            current,
            upstream,
            ahead,
            behind,
            current_ahead,
            current_behind,
            detached: false,
        });
    }
    if branches.iter().all(|branch| !branch.current)
        && let Some(short_commit) = run_git_optional(root, &["rev-parse", "--short", "HEAD"])?
    {
        branches.push(GitBranchSummary {
            name: short_commit.trim().to_string(),
            current: true,
            upstream: None,
            ahead: 0,
            behind: 0,
            current_ahead: 0,
            current_behind: 0,
            detached: true,
        });
    }
    Ok(branches)
}

fn list_remotes(root: &Path) -> VibexResult<Vec<GitRemoteSummary>> {
    let output = run_git_read(root, &["remote", "-v"])?;
    let mut by_name: HashMap<String, GitRemoteSummary> = HashMap::new();
    for line in output.lines() {
        let mut fields = line.split_whitespace();
        let Some(name) = fields.next() else {
            continue;
        };
        let Some(url) = fields.next() else {
            continue;
        };
        let kind = fields.next().unwrap_or_default();
        let entry = by_name.entry(name.to_string()).or_insert(GitRemoteSummary {
            name: name.to_string(),
            fetch_url: None,
            push_url: None,
        });
        match kind {
            "(fetch)" => entry.fetch_url = Some(url.to_string()),
            "(push)" => entry.push_url = Some(url.to_string()),
            _ => {}
        }
    }
    let mut remotes: Vec<_> = by_name.into_values().collect();
    remotes.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(remotes)
}

fn parse_worktree_list(output: &str) -> Vec<GitWorktreeSummary> {
    let mut worktrees = Vec::new();
    let mut current: Option<GitWorktreeSummary> = None;
    for line in output.lines() {
        if line.trim().is_empty() {
            if let Some(worktree) = current.take() {
                worktrees.push(worktree);
            }
            continue;
        }
        if let Some(path) = line.strip_prefix("worktree ") {
            if let Some(worktree) = current.take() {
                worktrees.push(worktree);
            }
            current = Some(GitWorktreeSummary {
                path: path.to_string(),
                path_identity: None,
                repository_identity: None,
                branch: None,
                head: None,
                detached: false,
                bare: false,
                prunable: false,
                workspace_id: None,
                managed: false,
            });
            continue;
        }
        let Some(worktree) = current.as_mut() else {
            continue;
        };
        if let Some(head) = line.strip_prefix("HEAD ") {
            worktree.head = Some(head.to_string());
        } else if let Some(branch) = line.strip_prefix("branch ") {
            worktree.branch = Some(branch.trim_start_matches("refs/heads/").to_string());
        } else if line == "detached" {
            worktree.detached = true;
        } else if line == "bare" {
            worktree.bare = true;
        } else if line.starts_with("prunable") {
            worktree.prunable = true;
        }
    }
    if let Some(worktree) = current.take() {
        worktrees.push(worktree);
    }
    worktrees
}

fn ahead_behind(root: &Path, local: &str, upstream: &str) -> VibexResult<(u32, u32)> {
    let output = run_git_read_owned(
        root,
        &[
            "rev-list".to_string(),
            "--left-right".to_string(),
            "--count".to_string(),
            format!("{local}...{upstream}"),
        ],
    )?;
    let counts: Vec<&str> = output.split_whitespace().collect();
    if counts.len() != 2 {
        return Ok((0, 0));
    }
    Ok((
        counts[0].parse::<u32>().unwrap_or(0),
        counts[1].parse::<u32>().unwrap_or(0),
    ))
}

fn bounded_line_range(
    start_line: Option<u32>,
    end_line: Option<u32>,
) -> VibexResult<(Option<u32>, Option<u32>, bool)> {
    let start = start_line.unwrap_or(1).max(1);
    let requested_end = end_line.unwrap_or(start.saturating_add(MAX_BLAME_LINES - 1));
    if requested_end < start {
        return Err(VibexError::validation(
            "git_blame_invalid_range",
            "blame end line must be greater than or equal to start line",
        ));
    }
    let max_end = start.saturating_add(MAX_BLAME_LINES - 1);
    Ok((
        Some(start),
        Some(requested_end.min(max_end)),
        requested_end > max_end,
    ))
}

fn split_space_list(value: &str) -> Vec<String> {
    value
        .split_whitespace()
        .filter(|part| !part.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

fn parse_full_ref_decorations(value: &str) -> (Vec<String>, Vec<GitRefDecoration>) {
    let mut short_refs = Vec::new();
    let mut decorations = Vec::new();
    for part in value.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        if let Some(target) = part.strip_prefix("HEAD -> ") {
            let branch = target.strip_prefix("refs/heads/").unwrap_or(target).trim();
            if !branch.is_empty() {
                short_refs.push(format!("HEAD -> {branch}"));
                decorations.push(GitRefDecoration {
                    name: branch.to_string(),
                    kind: GitRefKind::LocalBranch,
                    remote: None,
                    is_head: true,
                });
            }
        } else if part == "HEAD" {
            short_refs.push("HEAD".to_string());
            decorations.push(GitRefDecoration {
                name: "HEAD".to_string(),
                kind: GitRefKind::Head,
                remote: None,
                is_head: true,
            });
        } else if let Some(branch) = part.strip_prefix("refs/heads/") {
            let branch = branch.trim();
            if !branch.is_empty() {
                short_refs.push(branch.to_string());
                decorations.push(GitRefDecoration {
                    name: branch.to_string(),
                    kind: GitRefKind::LocalBranch,
                    remote: None,
                    is_head: false,
                });
            }
        } else if let Some(remote_ref) = part.strip_prefix("refs/remotes/") {
            let remote_ref = remote_ref.trim();
            // Skip symbolic remote HEAD pointers like `origin/HEAD`.
            if remote_ref.is_empty() || remote_ref.ends_with("/HEAD") {
                continue;
            }
            let remote = remote_ref.split('/').next().map(str::to_string);
            short_refs.push(remote_ref.to_string());
            decorations.push(GitRefDecoration {
                name: remote_ref.to_string(),
                kind: GitRefKind::RemoteBranch,
                remote,
                is_head: false,
            });
        } else if let Some(tag_rest) = part.strip_prefix("tag: ") {
            let tag = tag_rest
                .strip_prefix("refs/tags/")
                .unwrap_or(tag_rest)
                .trim();
            if !tag.is_empty() {
                short_refs.push(format!("tag: {tag}"));
                decorations.push(GitRefDecoration {
                    name: tag.to_string(),
                    kind: GitRefKind::Tag,
                    remote: None,
                    is_head: false,
                });
            }
        } else if let Some(tag) = part.strip_prefix("refs/tags/") {
            let tag = tag.trim();
            if !tag.is_empty() {
                short_refs.push(format!("tag: {tag}"));
                decorations.push(GitRefDecoration {
                    name: tag.to_string(),
                    kind: GitRefKind::Tag,
                    remote: None,
                    is_head: false,
                });
            }
        } else if part.starts_with("refs/stash") {
            continue;
        } else {
            short_refs.push(part.to_string());
            decorations.push(GitRefDecoration {
                name: part.to_string(),
                kind: GitRefKind::LocalBranch,
                remote: None,
                is_head: false,
            });
        }
    }
    (short_refs, decorations)
}

fn unix_seconds_to_ms(value: &str) -> Option<i64> {
    value
        .trim()
        .parse::<i64>()
        .ok()
        .map(|seconds| seconds * 1000)
}

fn status_code_kind(code: &str) -> GitChangeKind {
    match code.chars().next() {
        Some('A') => GitChangeKind::Added,
        Some('D') => GitChangeKind::Deleted,
        Some('R') => GitChangeKind::Renamed,
        Some('C') => GitChangeKind::Copied,
        Some('T') => GitChangeKind::TypeChanged,
        Some('U') => GitChangeKind::Unmerged,
        Some('M') => GitChangeKind::Modified,
        _ => GitChangeKind::Unknown,
    }
}

fn parse_numstat_count(value: &str) -> u32 {
    value.parse::<u32>().unwrap_or(0)
}

fn is_hash_like(value: &str) -> bool {
    let value = value.strip_prefix('^').unwrap_or(value);
    value.len() >= 8 && value.chars().all(|character| character.is_ascii_hexdigit())
}

fn normalized_optional(value: &Option<String>) -> Option<&str> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn validate_commitish(value: &str) -> VibexResult<()> {
    validate_ref_arg(value)
}

fn validate_existing_commitish(root: &Path, value: &str) -> VibexResult<()> {
    validate_commitish(value)?;
    let verify_ref = format!("{value}^{{commit}}");
    let mut command = git_read_command();
    command
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "--verify", &verify_ref]);
    let output = run_command_with_timeout_and_cap(
        &mut command,
        Some(MAX_GIT_READ_STDOUT_BYTES),
        GIT_READ_TIMEOUT,
    )?;
    ensure_git_stdout_within_cap(&output)?;
    if !output.status.is_some_and(|status| status.success()) {
        return Err(
            VibexError::validation("git_ref_not_found", "Git ref was not found")
                .with_diagnostic("ref", value)
                .with_diagnostic(
                    "stderr",
                    String::from_utf8_lossy(&output.stderr)
                        .trim()
                        .chars()
                        .take(2000)
                        .collect::<String>(),
                ),
        );
    }
    Ok(())
}

fn validate_branch_name(root: &Path, value: &str) -> VibexResult<()> {
    validate_ref_arg(value)?;
    let mut command = git_read_command();
    command
        .arg("-C")
        .arg(root)
        .args(["check-ref-format", "--branch", value]);
    let output = run_command_with_timeout_and_cap(
        &mut command,
        Some(MAX_GIT_READ_STDOUT_BYTES),
        GIT_READ_TIMEOUT,
    )?;
    ensure_git_stdout_within_cap(&output)?;
    if !output.status.is_some_and(|status| status.success()) {
        return Err(VibexError::validation(
            "git_invalid_branch_name",
            "Git branch name is invalid",
        )
        .with_diagnostic("branch", value)
        .with_diagnostic("stderr", String::from_utf8_lossy(&output.stderr).trim()));
    }
    Ok(())
}

fn validate_remote_name(value: &str) -> VibexResult<()> {
    validate_ref_arg(value)
}

fn validate_ref_arg(value: &str) -> VibexResult<()> {
    if value.trim().is_empty() {
        return Err(VibexError::validation(
            "git_ref_empty",
            "Git ref must not be empty",
        ));
    }
    if value.starts_with('-') || value.contains('\0') || value.chars().any(char::is_whitespace) {
        return Err(VibexError::validation(
            "git_ref_invalid",
            "Git ref contains unsupported characters",
        )
        .with_diagnostic("ref", value));
    }
    Ok(())
}

pub(crate) struct BoundedCommandOutput {
    pub(crate) status: Option<ExitStatus>,
    pub(crate) stdout: Vec<u8>,
    pub(crate) stderr: Vec<u8>,
    pub(crate) stdout_capped: bool,
}

pub(crate) fn ensure_git_stdout_within_cap(output: &BoundedCommandOutput) -> VibexResult<()> {
    if output.stdout_capped {
        return Err(VibexError::process(
            "git_output_too_large",
            "git output exceeded safety limit",
        ));
    }
    Ok(())
}

enum StdoutReadOutcome {
    Complete(std::io::Result<Vec<u8>>),
    Capped(Vec<u8>),
}

fn wait_child_until(child: &mut std::process::Child, deadline: Instant) -> VibexResult<ExitStatus> {
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) => {
                let now = Instant::now();
                if now >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(VibexError::process(
                        "git_command_timed_out",
                        "git command timed out",
                    ));
                }
                let sleep_for = (deadline - now).min(Duration::from_millis(5));
                std::thread::sleep(sleep_for);
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(
                    VibexError::process("git_wait_failed", "failed to wait for git")
                        .with_diagnostic("error", err.to_string()),
                );
            }
        }
    }
}

pub(crate) fn run_command_with_timeout_and_cap(
    command: &mut Command,
    max_stdout_bytes: Option<usize>,
    timeout: Duration,
) -> VibexResult<BoundedCommandOutput> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = command.spawn().map_err(|err| {
        VibexError::process("git_spawn_failed", "failed to spawn git")
            .with_diagnostic("error", err.to_string())
    })?;

    let mut stdout_pipe = child
        .stdout
        .take()
        .ok_or_else(|| VibexError::process("git_spawn_failed", "failed to capture git stdout"))?;
    let mut stderr_pipe = child
        .stderr
        .take()
        .ok_or_else(|| VibexError::process("git_spawn_failed", "failed to capture git stderr"))?;

    let (stdout_tx, stdout_rx) = std::sync::mpsc::channel::<StdoutReadOutcome>();
    let stdout_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let mut chunk = [0_u8; 8192];
        loop {
            match stdout_pipe.read(&mut chunk) {
                Ok(0) => {
                    let _ = stdout_tx.send(StdoutReadOutcome::Complete(Ok(buf)));
                    return;
                }
                Ok(n) => {
                    if let Some(ceiling) = max_stdout_bytes {
                        let remaining = ceiling.saturating_sub(buf.len());
                        if n > remaining {
                            buf.extend_from_slice(&chunk[..remaining]);
                            // Close read end promptly so the child stops producing output.
                            drop(stdout_pipe);
                            let _ = stdout_tx.send(StdoutReadOutcome::Capped(buf));
                            return;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                    } else {
                        buf.extend_from_slice(&chunk[..n]);
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(err) => {
                    let _ = stdout_tx.send(StdoutReadOutcome::Complete(Err(err)));
                    return;
                }
            }
        }
    });

    let (stderr_tx, stderr_rx) = std::sync::mpsc::channel::<Vec<u8>>();
    let stderr_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let mut chunk = [0_u8; 4096];
        loop {
            match stderr_pipe.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    if buf.len() < MAX_STDERR_BYTES {
                        let keep = n.min(MAX_STDERR_BYTES - buf.len());
                        buf.extend_from_slice(&chunk[..keep]);
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
        let _ = stderr_tx.send(buf);
    });

    let deadline = Instant::now() + timeout;
    let outcome = match stdout_rx.recv_timeout(timeout) {
        Ok(outcome) => outcome,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(
                VibexError::process("git_command_timed_out", "git command timed out")
                    .with_diagnostic("timeoutMs", timeout.as_millis().to_string()),
            );
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(VibexError::process(
                "git_stdout_read_failed",
                "failed to read git stdout",
            ));
        }
    };

    match outcome {
        StdoutReadOutcome::Capped(stdout) => {
            let _ = child.kill();
            let status = child.wait().ok();
            let _ = stdout_handle.join();
            let stderr = match stderr_rx.recv_timeout(Duration::from_millis(250)) {
                Ok(bytes) => {
                    let _ = stderr_handle.join();
                    bytes
                }
                Err(_) => Vec::new(),
            };
            Ok(BoundedCommandOutput {
                status,
                stdout,
                stderr,
                stdout_capped: true,
            })
        }
        StdoutReadOutcome::Complete(read_result) => {
            let stdout = read_result.map_err(|err| {
                let _ = child.kill();
                let _ = child.wait();
                VibexError::process("git_stdout_read_failed", "failed to read git stdout")
                    .with_diagnostic("error", err.to_string())
            })?;
            let status = wait_child_until(&mut child, deadline)?;
            let _ = stdout_handle.join();
            let stderr = match stderr_rx.recv_timeout(Duration::from_millis(250)) {
                Ok(bytes) => {
                    let _ = stderr_handle.join();
                    bytes
                }
                Err(_) => Vec::new(),
            };
            Ok(BoundedCommandOutput {
                status: Some(status),
                stdout,
                stderr,
                stdout_capped: false,
            })
        }
    }
}

fn run_bounded_command_output(
    command: &mut Command,
    max_stdout_bytes: usize,
    timeout: Duration,
) -> VibexResult<Output> {
    let output = run_command_with_timeout_and_cap(command, Some(max_stdout_bytes), timeout)?;
    ensure_git_stdout_within_cap(&output)?;
    let status = output.status.ok_or_else(|| {
        VibexError::process(
            "git_wait_failed",
            "git command terminated without exit status",
        )
    })?;
    Ok(Output {
        status,
        stdout: output.stdout,
        stderr: output.stderr,
    })
}

fn run_git_read(root: &Path, args: &[&str]) -> VibexResult<String> {
    let mut command = git_read_command();
    command.arg("-C").arg(root).args(args);
    let output = run_command_with_timeout_and_cap(
        &mut command,
        Some(MAX_GIT_READ_STDOUT_BYTES),
        GIT_READ_TIMEOUT,
    )?;
    ensure_git_stdout_within_cap(&output)?;
    let status = output.status;
    if !status.is_some_and(|s| s.success()) {
        return Err(git_command_error_from_parts(
            "git_command_failed",
            "git command failed",
            status,
            &output.stdout,
            &output.stderr,
        )
        .with_diagnostic("args", args.join(" ")));
    }
    String::from_utf8(output.stdout).map_err(|err| {
        VibexError::process("git_output_not_utf8", "git output was not valid UTF-8")
            .with_diagnostic("error", err.to_string())
    })
}

fn run_git_read_owned(root: &Path, args: &[String]) -> VibexResult<String> {
    let mut command = git_read_command();
    command.arg("-C").arg(root).args(args);
    let output = run_command_with_timeout_and_cap(
        &mut command,
        Some(MAX_GIT_READ_STDOUT_BYTES),
        GIT_READ_TIMEOUT,
    )?;
    ensure_git_stdout_within_cap(&output)?;
    let status = output.status;
    if !status.is_some_and(|s| s.success()) {
        return Err(git_command_error_from_parts(
            "git_command_failed",
            "git command failed",
            status,
            &output.stdout,
            &output.stderr,
        )
        .with_diagnostic("args", args.join(" ")));
    }
    String::from_utf8(output.stdout).map_err(|err| {
        VibexError::process("git_output_not_utf8", "git output was not valid UTF-8")
            .with_diagnostic("error", err.to_string())
    })
}

fn run_git_read_owned_lossy(root: &Path, args: &[String]) -> VibexResult<String> {
    let mut command = git_read_command();
    command.arg("-C").arg(root).args(args);
    let output = run_command_with_timeout_and_cap(
        &mut command,
        Some(MAX_GIT_READ_STDOUT_BYTES),
        GIT_READ_TIMEOUT,
    )?;
    ensure_git_stdout_within_cap(&output)?;
    let status = output.status;
    if !status.is_some_and(|s| s.success()) {
        return Err(git_command_error_from_parts(
            "git_command_failed",
            "git command failed",
            status,
            &output.stdout,
            &output.stderr,
        )
        .with_diagnostic("args", args.join(" ")));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn run_git_diff_bounded_command(
    mut command: Command,
    allow_exit_one: bool,
    error_code: &'static str,
    error_message: &'static str,
    args_diag: Option<String>,
) -> VibexResult<(String, bool)> {
    let output = run_command_with_timeout_and_cap(
        &mut command,
        Some(DIFF_STREAM_CEILING_BYTES),
        GIT_READ_TIMEOUT,
    )?;
    if output.stdout_capped {
        return Ok((String::from_utf8_lossy(&output.stdout).into_owned(), true));
    }
    let exit_ok = match output.status.and_then(|s| s.code()) {
        Some(0) => true,
        Some(1) => allow_exit_one,
        _ => false,
    };
    if !exit_ok {
        let mut err = git_command_error_from_parts(
            error_code,
            error_message,
            output.status,
            &output.stdout,
            &output.stderr,
        );
        if let Some(args) = args_diag {
            err = err.with_diagnostic("args", args);
        }
        return Err(err);
    }
    Ok((String::from_utf8_lossy(&output.stdout).into_owned(), false))
}

fn run_git_diff_bounded(
    root: &Path,
    args: &[&str],
    allow_exit_one: bool,
) -> VibexResult<(String, bool)> {
    let mut command = git_read_command();
    command.arg("-C").arg(root).args(args);
    run_git_diff_bounded_command(
        command,
        allow_exit_one,
        "git_command_failed",
        "git command failed",
        Some(args.join(" ")),
    )
}

fn run_git_diff_bounded_owned(
    root: &Path,
    args: &[String],
    allow_exit_one: bool,
) -> VibexResult<(String, bool)> {
    let mut command = git_read_command();
    command.arg("-C").arg(root).args(args);
    run_git_diff_bounded_command(
        command,
        allow_exit_one,
        "git_command_failed",
        "git command failed",
        Some(args.join(" ")),
    )
}

fn run_git_owned(root: &Path, args: &[String]) -> VibexResult<String> {
    let mut command = git_command();
    command.arg("-C").arg(root).args(args);
    if args.iter().any(|arg| arg == "core.editor=true") {
        command.env("GIT_EDITOR", "true");
    }
    let output = run_bounded_command_output(
        &mut command,
        MAX_GIT_READ_STDOUT_BYTES,
        GIT_MUTATION_TIMEOUT,
    )
    .map_err(|err| err.with_diagnostic("args", args.join(" ")))?;

    if !output.status.success() {
        return Err(
            git_command_error("git_command_failed", "git command failed", &output)
                .with_diagnostic("args", args.join(" ")),
        );
    }

    String::from_utf8(output.stdout).map_err(|err| {
        VibexError::process("git_output_not_utf8", "git output was not valid UTF-8")
            .with_diagnostic("error", err.to_string())
    })
}

fn run_git(root: &Path, args: &[&str]) -> VibexResult<String> {
    let mut command = git_command();
    command.arg("-C").arg(root).args(args);
    let output = run_bounded_command_output(
        &mut command,
        MAX_GIT_READ_STDOUT_BYTES,
        GIT_MUTATION_TIMEOUT,
    )
    .map_err(|err| err.with_diagnostic("args", args.join(" ")))?;

    if !output.status.success() {
        return Err(
            git_command_error("git_command_failed", "git command failed", &output)
                .with_diagnostic("args", args.join(" ")),
        );
    }

    String::from_utf8(output.stdout).map_err(|err| {
        VibexError::process("git_output_not_utf8", "git output was not valid UTF-8")
            .with_diagnostic("error", err.to_string())
    })
}

fn run_git_optional(root: &Path, args: &[&str]) -> VibexResult<Option<String>> {
    let mut command = git_read_command();
    command.arg("-C").arg(root).args(args);
    let output = run_command_with_timeout_and_cap(
        &mut command,
        Some(MAX_GIT_READ_STDOUT_BYTES),
        GIT_READ_TIMEOUT,
    )?;
    ensure_git_stdout_within_cap(&output)?;

    if !output.status.is_some_and(|s| s.success()) {
        return Ok(None);
    }

    String::from_utf8(output.stdout).map(Some).map_err(|err| {
        VibexError::process("git_output_not_utf8", "git output was not valid UTF-8")
            .with_diagnostic("error", err.to_string())
    })
}

fn run_git_paths(root: &Path, args: &[&str], paths: &[String]) -> VibexResult<String> {
    let mut command = git_command();
    command.arg("-C").arg(root).args(args).arg("--");
    for path in paths {
        command.arg(path);
    }
    let output = run_bounded_command_output(
        &mut command,
        MAX_GIT_READ_STDOUT_BYTES,
        GIT_MUTATION_TIMEOUT,
    )
    .map_err(|err| err.with_diagnostic("args", args.join(" ")))?;
    if !output.status.success() {
        return Err(
            git_command_error("git_command_failed", "git command failed", &output)
                .with_diagnostic("args", args.join(" ")),
        );
    }
    String::from_utf8(output.stdout).map_err(|err| {
        VibexError::process("git_output_not_utf8", "git output was not valid UTF-8")
            .with_diagnostic("error", err.to_string())
    })
}

fn run_git_no_index_for_untracked(root: &Path, path: &str) -> VibexResult<(String, bool)> {
    let null_path = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let mut command = git_read_command();
    command
        .arg("-C")
        .arg(root)
        .args(["diff", "--no-index", "--", null_path, path]);
    run_git_diff_bounded_command(
        command,
        true,
        "git_untracked_diff_failed",
        "failed to create untracked file diff",
        None,
    )
}

fn git_command_failure_detail_bytes(stdout: &[u8], stderr: &[u8]) -> String {
    let stderr = String::from_utf8_lossy(stderr).trim().to_string();
    let stdout = String::from_utf8_lossy(stdout).trim().to_string();
    let detail = if !stderr.is_empty() {
        // `git push --porcelain` writes per-ref rejection reasons (`!\t...`)
        // to stdout while stderr holds transport/hook prose. Keep any
        // porcelain rejection line so callers can surface why the ref failed.
        let porcelain_rejections = stdout
            .lines()
            .filter(|line| line.starts_with("!\t"))
            .collect::<Vec<_>>();
        if porcelain_rejections.is_empty() {
            stderr
        } else {
            format!("{}\n{stderr}", porcelain_rejections.join("\n"))
        }
    } else {
        stdout
    };
    detail.chars().take(2000).collect()
}

fn git_command_failure_detail(output: &Output) -> String {
    git_command_failure_detail_bytes(&output.stdout, &output.stderr)
}

fn git_command_error(code: &'static str, message: &'static str, output: &Output) -> VibexError {
    git_command_error_from_parts(
        code,
        message,
        Some(output.status),
        &output.stdout,
        &output.stderr,
    )
}

fn git_command_error_from_parts(
    code: &'static str,
    message: &'static str,
    status: Option<ExitStatus>,
    stdout: &[u8],
    stderr: &[u8],
) -> VibexError {
    let status_text = status
        .map(|s| s.to_string())
        .unwrap_or_else(|| "terminated".to_string());
    VibexError::process(code, message)
        .with_diagnostic("status", status_text)
        .with_diagnostic("stderr", git_command_failure_detail_bytes(stdout, stderr))
}

fn validate_paths(paths: &[String]) -> VibexResult<Vec<String>> {
    if paths.is_empty() {
        return Err(VibexError::validation(
            "git_paths_empty",
            "at least one Git path is required",
        ));
    }
    for path in paths {
        validate_git_path(path)?;
    }
    Ok(paths.to_vec())
}

fn normalize_repo_path(path: &str) -> String {
    path.trim()
        .replace('\\', "/")
        .trim_matches('/')
        .trim_start_matches("./")
        .to_string()
}

fn validate_git_path(path: &str) -> VibexResult<()> {
    if path.trim().is_empty() {
        return Err(VibexError::validation(
            "git_path_empty",
            "Git path must not be empty",
        ));
    }
    let path = Path::new(path);
    if path.is_absolute() {
        return Err(VibexError::validation(
            "git_absolute_path_rejected",
            "Git path must be relative to the repository",
        ));
    }
    for component in path.components() {
        match component {
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(VibexError::validation(
                    "git_path_traversal_rejected",
                    "Git path must not escape the repository",
                ));
            }
        }
    }
    Ok(())
}

fn truncate_diff_capped(diff: String, capped: bool) -> (String, bool) {
    let (truncated_text, was_truncated) = truncate_diff(diff);
    (truncated_text, was_truncated || capped)
}

fn truncate_diff(diff: String) -> (String, bool) {
    if diff.len() <= MAX_DIFF_BYTES {
        return (diff, false);
    }
    let mut end = MAX_DIFF_BYTES;
    while !diff.is_char_boundary(end) {
        end -= 1;
    }
    (diff[..end].to_string(), true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_workspace_reports_status() {
        let status = git_status(".").unwrap();
        assert!(status.branch.is_some() || status.short_commit.is_some());
    }

    #[test]
    fn non_git_directory_is_typed_error() {
        let temp_dir = std::env::temp_dir();
        let err = git_status(temp_dir).unwrap_err();
        assert_eq!(err.code, "not_git_repository");
    }

    #[test]
    fn repository_lock_rejects_duplicate_mutations_at_the_service_boundary() {
        let root = temp_repo("mutation-lock");
        std::fs::create_dir_all(&root).unwrap();
        init_repo_with_commit(&root, "a.txt", "one\n", "initial");
        std::fs::write(root.join("a.txt"), "two\n").unwrap();
        let workspace_id = WorkspaceId::new();
        let request = GitStageRequest {
            workspace_id: workspace_id.clone(),
            paths: vec!["a.txt".into()],
        };
        let repo_root = repo_root(&root).unwrap();
        let guard = GitMutationGuard::claim(&repo_root).unwrap();
        let error = stage(workspace_id.clone(), &root, &request).unwrap_err();
        assert_eq!(error.code, "git_mutation_in_progress");
        drop(guard);
        assert!(stage(workspace_id, &root, &request).is_ok());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn stage_unstage_revert_and_commit_in_temp_repo() {
        let root = temp_repo("ops");
        std::fs::create_dir_all(&root).unwrap();
        init_test_repo(&root);
        run_raw(&root, &["config", "user.email", "vibex@example.invalid"]).unwrap();
        run_raw(&root, &["config", "user.name", "Vibex Test"]).unwrap();
        std::fs::write(root.join("README.md"), "hello\n").unwrap();
        run_raw(&root, &["add", "README.md"]).unwrap();
        run_raw(&root, &["commit", "-m", "initial"]).unwrap();

        std::fs::write(root.join("README.md"), "hello\nworld\n").unwrap();
        let workspace_id = WorkspaceId::new();
        let request = GitStageRequest {
            workspace_id: workspace_id.clone(),
            paths: vec!["README.md".to_string()],
        };
        let staged = stage(workspace_id.clone(), &root, &request).unwrap();
        assert_eq!(staged.staged_count, 1);
        let unstaged = unstage(workspace_id.clone(), &root, &request).unwrap();
        assert_eq!(unstaged.staged_count, 0);
        let reverted = revert(workspace_id.clone(), &root, &request).unwrap();
        assert!(!reverted.dirty);

        std::fs::write(root.join("README.md"), "changed\n").unwrap();
        stage(workspace_id.clone(), &root, &request).unwrap();
        let committed = commit(
            workspace_id,
            &root,
            &GitCommitRequest {
                workspace_id: request.workspace_id,
                message: "update readme".to_string(),
                paths: Vec::new(),
                amend: false,
                push_after: false,
            },
        )
        .unwrap();
        assert!(!committed.short_commit.is_empty());

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn selected_file_commit_leaves_unchecked_staged_paths_staged() {
        let root = temp_repo("selected-commit");
        std::fs::create_dir_all(&root).unwrap();
        init_test_repo(&root);
        run_raw(&root, &["config", "user.email", "vibex@example.invalid"]).unwrap();
        run_raw(&root, &["config", "user.name", "Vibex Test"]).unwrap();
        std::fs::write(root.join("a.txt"), "a1\n").unwrap();
        std::fs::write(root.join("b.txt"), "b1\n").unwrap();
        run_raw(&root, &["add", "a.txt", "b.txt"]).unwrap();
        run_raw(&root, &["commit", "-m", "initial"]).unwrap();

        std::fs::write(root.join("a.txt"), "a2\n").unwrap();
        std::fs::write(root.join("b.txt"), "b2\n").unwrap();
        run_raw(&root, &["add", "b.txt"]).unwrap();
        let workspace_id = WorkspaceId::new();
        commit(
            workspace_id.clone(),
            &root,
            &GitCommitRequest {
                workspace_id,
                message: "commit selected a".to_string(),
                paths: vec!["a.txt".to_string()],
                amend: false,
                push_after: false,
            },
        )
        .unwrap();

        let staged = run_git(&root, &["diff", "--staged", "--name-only"]).unwrap();
        assert_eq!(staged.trim(), "b.txt");
        let committed_files =
            run_git(&root, &["show", "--name-only", "--format=", "HEAD"]).unwrap();
        assert!(committed_files.lines().any(|line| line == "a.txt"));
        assert!(!committed_files.lines().any(|line| line == "b.txt"));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn selected_untracked_file_is_added_before_commit() {
        let root = temp_repo("selected-untracked");
        std::fs::create_dir_all(&root).unwrap();
        init_repo_with_commit(&root, "README.md", "hello\n", "initial");
        std::fs::write(root.join("new.txt"), "new\n").unwrap();

        let workspace_id = WorkspaceId::new();
        commit(
            workspace_id.clone(),
            &root,
            &GitCommitRequest {
                workspace_id,
                message: "add selected file".to_string(),
                paths: vec!["new.txt".to_string()],
                amend: false,
                push_after: false,
            },
        )
        .unwrap();

        let committed_files =
            run_git(&root, &["show", "--name-only", "--format=", "HEAD"]).unwrap();
        assert!(committed_files.lines().any(|line| line == "new.txt"));
        assert!(!status(WorkspaceId::new(), &root).unwrap().dirty);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn status_reports_untracked_directory_files_without_quoting() {
        let root = temp_repo("status-untracked-quoting");
        std::fs::create_dir_all(&root).unwrap();
        init_repo_with_commit(&root, "README.md", "hello\n", "initial");
        std::fs::create_dir_all(root.join("新目录")).unwrap();
        std::fs::write(root.join("新目录/新文件.txt"), "内容\n").unwrap();
        std::fs::write(root.join("b c.txt"), "spaces\n").unwrap();

        let summary = status(WorkspaceId::new(), &root).unwrap();
        let paths = summary
            .changes
            .iter()
            .map(|change| change.path.as_str())
            .collect::<Vec<_>>();
        assert!(paths.contains(&"新目录/新文件.txt"));
        assert!(paths.contains(&"b c.txt"));
        assert!(!paths.iter().any(|path| path.contains('"')));
        assert!(!paths.iter().any(|path| path.ends_with('/')));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn status_keeps_line_counts_for_every_changed_file() {
        let root = temp_repo("status-line-counts");
        std::fs::create_dir_all(&root).unwrap();
        init_repo_with_commit(&root, "a.txt", &numbered_lines(20), "initial");
        for file in ["b.txt", "c.txt", "d.txt"] {
            std::fs::write(root.join(file), "1\n2\n3\n").unwrap();
        }
        run_raw(&root, &["add", "-A"]).unwrap();
        run_raw(&root, &["commit", "-m", "seed"]).unwrap();

        // Four modified files in a row: a parser that drops every other
        // numstat record leaves half of them at +0 -0.
        std::fs::write(root.join("a.txt"), numbered_lines_edited(20, 10)).unwrap();
        std::fs::write(root.join("b.txt"), "1\n2\n3\n4\n").unwrap();
        std::fs::write(root.join("c.txt"), "1\nchanged\n3\n").unwrap();
        std::fs::write(root.join("d.txt"), "1\n2\n3\n4\n").unwrap();

        let summary = status(WorkspaceId::new(), &root).unwrap();
        let counts = |summary: &GitStatusSummary, path: &str| {
            let change = summary
                .changes
                .iter()
                .find(|change| change.path == path)
                .unwrap_or_else(|| panic!("{path} is reported by git status"));
            (change.additions, change.deletions)
        };
        assert_eq!(counts(&summary, "a.txt"), (1, 1));
        assert_eq!(counts(&summary, "b.txt"), (1, 0));
        assert_eq!(counts(&summary, "c.txt"), (1, 1));
        assert_eq!(counts(&summary, "d.txt"), (1, 0));

        // Stage everything, then rename a nearly identical file so git
        // reports it as a rename: its counts belong to the destination path.
        run_raw(&root, &["add", "-A"]).unwrap();
        run_raw(&root, &["mv", "a.txt", "renamed.txt"]).unwrap();

        let summary = status(WorkspaceId::new(), &root).unwrap();
        let renamed = summary
            .changes
            .iter()
            .find(|change| change.path == "renamed.txt")
            .expect("renamed file is reported");
        assert_eq!(renamed.kind, GitChangeKind::Renamed);
        assert_eq!(renamed.original_path.as_deref(), Some("a.txt"));
        assert_eq!((renamed.additions, renamed.deletions), (1, 1));
        assert_eq!(counts(&summary, "b.txt"), (1, 0));
        assert_eq!(counts(&summary, "c.txt"), (1, 1));
        assert_eq!(counts(&summary, "d.txt"), (1, 0));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn commit_detail_reports_renamed_files_with_counts() {
        let root = temp_repo("commit-detail-rename");
        std::fs::create_dir_all(&root).unwrap();
        init_repo_with_commit(&root, "old_name.txt", &numbered_lines(20), "base");
        run_raw(&root, &["mv", "old_name.txt", "new_name.txt"]).unwrap();
        std::fs::write(root.join("new_name.txt"), numbered_lines_edited(20, 10)).unwrap();
        run_raw(&root, &["add", "-A"]).unwrap();
        run_raw(&root, &["commit", "-m", "rename"]).unwrap();

        let detail = commit_detail(
            &root,
            &GitCommitDetailRequest {
                workspace_id: WorkspaceId::new(),
                commit_hash: resolve_head(&root).unwrap(),
                include_patch: false,
            },
        )
        .unwrap();
        assert_eq!(detail.files.len(), 1);
        let file = &detail.files[0];
        assert_eq!(file.path, "new_name.txt");
        assert_eq!(file.original_path.as_deref(), Some("old_name.txt"));
        assert_eq!(file.kind, GitChangeKind::Renamed);
        assert_eq!((file.additions, file.deletions), (1, 1));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn selected_untracked_directory_file_is_added_before_commit() {
        let root = temp_repo("selected-untracked-directory");
        std::fs::create_dir_all(&root).unwrap();
        init_repo_with_commit(&root, "README.md", "hello\n", "initial");
        std::fs::create_dir_all(root.join("新目录")).unwrap();
        std::fs::write(root.join("新目录/新文件.txt"), "内容\n").unwrap();

        let workspace_id = WorkspaceId::new();
        commit(
            workspace_id.clone(),
            &root,
            &GitCommitRequest {
                workspace_id,
                message: "add untracked directory file".to_string(),
                paths: vec!["新目录/新文件.txt".to_string()],
                amend: false,
                push_after: false,
            },
        )
        .unwrap();

        let committed_files = run_git(
            &root,
            &[
                "-c",
                "core.quotePath=false",
                "show",
                "--name-only",
                "--format=",
                "HEAD",
            ],
        )
        .unwrap();
        assert!(
            committed_files
                .lines()
                .any(|line| line == "新目录/新文件.txt")
        );
        assert!(!status(WorkspaceId::new(), &root).unwrap().dirty);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn selected_unstaged_and_untracked_paths_are_staged_before_commit() {
        let root = temp_repo("selected-unstaged-commit");
        std::fs::create_dir_all(&root).unwrap();
        init_repo_with_commit(&root, "a.txt", "one\n", "initial");
        std::fs::write(root.join("a.txt"), "one\ntwo\n").unwrap();
        std::fs::write(root.join("new.txt"), "new\n").unwrap();

        let workspace_id = WorkspaceId::new();
        commit(
            workspace_id.clone(),
            &root,
            &GitCommitRequest {
                workspace_id,
                message: "commit unstaged and untracked".to_string(),
                paths: vec!["a.txt".to_string(), "new.txt".to_string()],
                amend: false,
                push_after: false,
            },
        )
        .unwrap();

        let committed_files =
            run_git(&root, &["show", "--name-only", "--format=", "HEAD"]).unwrap();
        assert!(committed_files.lines().any(|line| line == "a.txt"));
        assert!(committed_files.lines().any(|line| line == "new.txt"));
        let head_a = run_git(&root, &["show", "HEAD:a.txt"]).unwrap();
        assert_eq!(head_a, "one\ntwo\n");
        assert!(!status(WorkspaceId::new(), &root).unwrap().dirty);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn amend_selected_file_commit_rewrites_head_without_new_commit() {
        let root = temp_repo("selected-amend");
        std::fs::create_dir_all(&root).unwrap();
        init_repo_with_commit(&root, "README.md", "hello\n", "initial");
        let original_head = run_git(&root, &["rev-parse", "HEAD"]).unwrap();
        std::fs::write(root.join("README.md"), "amended\n").unwrap();

        let workspace_id = WorkspaceId::new();
        commit(
            workspace_id.clone(),
            &root,
            &GitCommitRequest {
                workspace_id,
                message: "initial amended".to_string(),
                paths: vec!["README.md".to_string()],
                amend: true,
                push_after: false,
            },
        )
        .unwrap();

        let commit_count = run_git(&root, &["rev-list", "--count", "HEAD"]).unwrap();
        let new_head = run_git(&root, &["rev-parse", "HEAD"]).unwrap();
        let content = run_git(&root, &["show", "HEAD:README.md"]).unwrap();
        assert_eq!(commit_count.trim(), "1");
        assert_ne!(original_head.trim(), new_head.trim());
        assert_eq!(content, "amended\n");

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn history_detail_and_blame_are_bounded_and_typed() {
        let root = temp_repo("inspect");
        std::fs::create_dir_all(&root).unwrap();
        init_repo_with_commit(&root, "README.md", "hello\nworld\n", "initial");
        std::fs::write(root.join("README.md"), "hello\nworld\nagain\n").unwrap();
        run_raw(&root, &["add", "README.md"]).unwrap();
        run_raw(&root, &["commit", "-m", "update readme"]).unwrap();

        let workspace_id = WorkspaceId::new();
        let history = history(
            &root,
            &GitHistoryRequest {
                workspace_id: workspace_id.clone(),
                limit: Some(1),
                before_commit: None,
                ref_name: None,
                all_branches: false,
                skip: None,
                author: None,
                query: None,
                authored_after_ms: None,
                authored_before_ms: None,
            },
        )
        .unwrap();
        assert_eq!(history.commits.len(), 1);
        assert!(history.has_more);
        assert_eq!(history.commits[0].subject, "update readme");

        let detail = commit_detail(
            &root,
            &GitCommitDetailRequest {
                workspace_id: workspace_id.clone(),
                commit_hash: history.commits[0].hash.clone(),
                include_patch: true,
            },
        )
        .unwrap();
        assert!(detail.files.iter().any(|file| file.path == "README.md"));
        assert!(
            detail
                .patch
                .as_deref()
                .unwrap_or_default()
                .contains("again")
        );

        let blame = blame(
            &root,
            &GitBlameRequest {
                workspace_id,
                path: "README.md".to_string(),
                start_line: Some(1),
                end_line: Some(2),
            },
        )
        .unwrap();
        assert_eq!(blame.lines.len(), 2);
        assert_eq!(blame.lines[0].line_number, 1);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn history_filters_by_ref_and_author_with_independent_author_list() {
        let root = temp_repo("history-filter");
        std::fs::create_dir_all(&root).unwrap();
        init_repo_with_commit(&root, "README.md", "hello\n", "initial");
        let default_branch = run_git(&root, &["rev-parse", "--abbrev-ref", "HEAD"]).unwrap();
        run_raw(&root, &["checkout", "-b", "feature/history-filter"]).unwrap();
        std::fs::write(root.join("alice.txt"), "alice\n").unwrap();
        run_raw(&root, &["add", "alice.txt"]).unwrap();
        run_raw(
            &root,
            &[
                "-c",
                "user.name=Alice",
                "-c",
                "user.email=alice@example.invalid",
                "commit",
                "-m",
                "alice feature",
            ],
        )
        .unwrap();
        std::fs::write(root.join("bob.txt"), "bob\n").unwrap();
        run_raw(&root, &["add", "bob.txt"]).unwrap();
        run_raw(
            &root,
            &[
                "-c",
                "user.name=Bob",
                "-c",
                "user.email=bob@example.invalid",
                "commit",
                "-m",
                "bob feature",
            ],
        )
        .unwrap();
        run_raw(&root, &["checkout", default_branch.trim()]).unwrap();
        std::fs::write(root.join("main.txt"), "main\n").unwrap();
        run_raw(&root, &["add", "main.txt"]).unwrap();
        run_raw(&root, &["commit", "-m", "main only"]).unwrap();

        let history = history(
            &root,
            &GitHistoryRequest {
                workspace_id: WorkspaceId::new(),
                limit: Some(10),
                before_commit: None,
                ref_name: Some("feature/history-filter".to_string()),
                all_branches: false,
                skip: None,
                author: Some("Bob".to_string()),
                query: None,
                authored_after_ms: None,
                authored_before_ms: None,
            },
        )
        .unwrap();

        assert_eq!(history.commits.len(), 1);
        assert_eq!(history.commits[0].subject, "bob feature");
        assert!(
            history
                .commits
                .iter()
                .all(|commit| commit.author_name == "Bob")
        );
        assert!(
            !history
                .commits
                .iter()
                .any(|commit| commit.subject == "main only")
        );
        assert!(
            history
                .authors
                .iter()
                .any(|author| author.name == "Alice" && author.email == "alice@example.invalid")
        );
        assert!(
            history
                .authors
                .iter()
                .any(|author| author.name == "Bob" && author.email == "bob@example.invalid")
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn history_filters_by_message_hash_and_authored_date() {
        let root = temp_repo("history-search-date");
        std::fs::create_dir_all(&root).unwrap();
        init_test_repo(&root);
        run_raw(&root, &["config", "user.email", "vibex@example.invalid"]).unwrap();
        run_raw(&root, &["config", "user.name", "Vibex Test"]).unwrap();
        commit_file_at(
            &root,
            "first.txt",
            "first\n",
            "ordinary change",
            1_700_000_000,
        );
        commit_file_at(
            &root,
            "second.txt",
            "second\n",
            "Needle feature",
            1_700_086_400,
        );

        let workspace_id = WorkspaceId::new();
        let request = |query: Option<String>, after, before| GitHistoryRequest {
            workspace_id: workspace_id.clone(),
            limit: Some(10),
            before_commit: None,
            ref_name: None,
            all_branches: false,
            skip: None,
            author: None,
            query,
            authored_after_ms: after,
            authored_before_ms: before,
        };
        let by_message = history(&root, &request(Some("NEEDLE".into()), None, None)).unwrap();
        assert_eq!(by_message.commits.len(), 1);
        assert_eq!(by_message.commits[0].subject, "Needle feature");

        let full_hash = by_message.commits[0].hash.clone();
        let short_hash = by_message.commits[0].short_hash.clone();
        let by_full_hash = history(&root, &request(Some(full_hash), None, None)).unwrap();
        assert_eq!(by_full_hash.commits.len(), 1);
        assert_eq!(by_full_hash.commits[0].subject, "Needle feature");
        let by_short_hash = history(&root, &request(Some(short_hash), None, None)).unwrap();
        assert_eq!(by_short_hash.commits.len(), 1);
        assert_eq!(by_short_hash.commits[0].subject, "Needle feature");

        let second_timestamp_ms = 1_700_086_400_000;
        let by_date = history(
            &root,
            &request(
                None,
                Some(second_timestamp_ms),
                Some(second_timestamp_ms + 1_000),
            ),
        )
        .unwrap();
        assert_eq!(by_date.commits.len(), 1);
        assert_eq!(by_date.commits[0].subject, "Needle feature");

        let error = history(
            &root,
            &request(None, Some(second_timestamp_ms), Some(second_timestamp_ms)),
        )
        .unwrap_err();
        assert_eq!(error.code, "git_history_invalid_date_range");

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn history_all_branches_walks_parallel_tips_paginates_with_skip_and_classifies_refs() {
        let root = temp_repo("history-all-branches");
        std::fs::create_dir_all(&root).unwrap();
        init_repo_with_commit(&root, "README.md", "base\n", "base commit");
        let default_branch = run_git(&root, &["rev-parse", "--abbrev-ref", "HEAD"])
            .unwrap()
            .trim()
            .to_string();
        run_raw(&root, &["tag", "v0.1.0"]).unwrap();

        // Create branch A with a commit.
        run_raw(&root, &["checkout", "-b", "feat/alpha"]).unwrap();
        std::fs::write(root.join("alpha.txt"), "alpha\n").unwrap();
        run_raw(&root, &["add", "alpha.txt"]).unwrap();
        run_raw(&root, &["commit", "-m", "alpha commit"]).unwrap();

        // Create branch B from default branch with a commit.
        run_raw(&root, &["checkout", &default_branch]).unwrap();
        run_raw(&root, &["checkout", "-b", "feat/beta"]).unwrap();
        std::fs::write(root.join("beta.txt"), "beta\n").unwrap();
        run_raw(&root, &["add", "beta.txt"]).unwrap();
        run_raw(&root, &["commit", "-m", "beta commit"]).unwrap();

        // Create a stash entry and confirm it does not pollute all-branches history.
        std::fs::write(root.join("beta.txt"), "beta stashed\n").unwrap();
        run_raw(&root, &["stash", "push", "-m", "hidden stash"]).unwrap();

        let workspace_id = WorkspaceId::new();
        let page1 = history(
            &root,
            &GitHistoryRequest {
                workspace_id: workspace_id.clone(),
                limit: Some(2),
                before_commit: None,
                ref_name: None,
                all_branches: true,
                skip: Some(0),
                author: None,
                query: None,
                authored_after_ms: None,
                authored_before_ms: None,
            },
        )
        .unwrap();
        assert_eq!(page1.commits.len(), 2);
        assert!(page1.has_more);

        let page2 = history(
            &root,
            &GitHistoryRequest {
                workspace_id,
                limit: Some(10),
                before_commit: None,
                ref_name: None,
                all_branches: true,
                skip: Some(2),
                author: None,
                query: None,
                authored_after_ms: None,
                authored_before_ms: None,
            },
        )
        .unwrap();
        let all_commits: Vec<_> = page1.commits.into_iter().chain(page2.commits).collect();
        let subjects: Vec<&str> = all_commits.iter().map(|c| c.subject.as_str()).collect();
        assert!(subjects.contains(&"alpha commit"));
        assert!(subjects.contains(&"beta commit"));
        assert!(subjects.contains(&"base commit"));
        assert!(!subjects.iter().any(|s| s.contains("hidden stash")));

        let beta = all_commits
            .iter()
            .find(|c| c.subject == "beta commit")
            .unwrap();
        assert!(
            beta.ref_decorations.iter().any(|d| {
                d.name == "feat/beta" && d.kind == GitRefKind::LocalBranch && d.is_head
            })
        );

        let base = all_commits
            .iter()
            .find(|c| c.subject == "base commit")
            .unwrap();
        assert!(
            base.ref_decorations
                .iter()
                .any(|d| d.name == "v0.1.0" && d.kind == GitRefKind::Tag)
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn branch_list_reports_divergence_from_the_current_branch() {
        let root = temp_repo("branch-divergence");
        std::fs::create_dir_all(&root).unwrap();
        init_repo_with_commit(&root, "base.txt", "base\n", "base");
        let current_branch = run_git(&root, &["rev-parse", "--abbrev-ref", "HEAD"]).unwrap();
        let current_branch = current_branch.trim();

        run_raw(&root, &["switch", "-c", "feature/diverged"]).unwrap();
        commit_file_at(
            &root,
            "feature.txt",
            "feature\n",
            "feature commit",
            1_700_000_100,
        );
        run_raw(&root, &["switch", current_branch]).unwrap();
        commit_file_at(&root, "main-one.txt", "one\n", "main one", 1_700_000_200);
        commit_file_at(&root, "main-two.txt", "two\n", "main two", 1_700_000_300);

        let response = branch_list(WorkspaceId::new(), &root).unwrap();
        let feature = response
            .branches
            .iter()
            .find(|branch| branch.name == "feature/diverged")
            .unwrap();
        assert_eq!(feature.current_ahead, 2);
        assert_eq!(feature.current_behind, 1);
        let current = response
            .branches
            .iter()
            .find(|branch| branch.current)
            .unwrap();
        assert_eq!((current.current_ahead, current.current_behind), (0, 0));

        run_raw(&root, &["switch", "--detach"]).unwrap();
        let detached_response = branch_list(WorkspaceId::new(), &root).unwrap();
        let detached_feature = detached_response
            .branches
            .iter()
            .find(|branch| branch.name == "feature/diverged")
            .unwrap();
        assert_eq!(
            (
                detached_feature.current_ahead,
                detached_feature.current_behind
            ),
            (2, 1)
        );
        assert!(
            detached_response
                .branches
                .iter()
                .any(|branch| branch.current && branch.detached)
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn branch_create_checkout_and_local_fetch_work() {
        let root = temp_repo("branch");
        std::fs::create_dir_all(&root).unwrap();
        init_repo_with_commit(&root, "README.md", "hello\n", "initial");
        let workspace_id = WorkspaceId::new();
        let created = branch_create(
            workspace_id.clone(),
            &root,
            &GitBranchCreateRequest {
                workspace_id: workspace_id.clone(),
                name: "feature/test-branch".to_string(),
                base_ref: Some("HEAD".to_string()),
                checkout: true,
            },
        )
        .unwrap();
        assert_eq!(created.branch.as_deref(), Some("feature/test-branch"));
        let checked_out = branch_checkout(
            workspace_id.clone(),
            &root,
            &GitBranchCheckoutRequest {
                workspace_id: workspace_id.clone(),
                name: "master".to_string(),
            },
        )
        .unwrap();
        assert_eq!(checked_out.branch.as_deref(), Some("master"));
        let branches = branch_list(workspace_id.clone(), &root).unwrap();
        assert!(
            branches
                .branches
                .iter()
                .any(|branch| branch.name == "feature/test-branch")
        );

        let bare = temp_repo("bare");
        run_raw(&root, &["init", "--bare", bare.to_str().unwrap()]).unwrap();
        run_raw(&root, &["remote", "add", "origin", bare.to_str().unwrap()]).unwrap();
        run_raw(&root, &["push", "-u", "origin", "master"]).unwrap();
        let result = remote_action(
            workspace_id,
            &root,
            &GitRemoteActionRequest {
                workspace_id: WorkspaceId::new(),
                kind: GitRemoteActionKind::Fetch,
                remote: Some("origin".to_string()),
                branch: None,
                pull_strategy: None,
            },
        )
        .unwrap();
        assert!(result.summary.contains("fetch"));

        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(bare);
    }

    #[test]
    fn fetch_updates_the_tracking_ref_without_moving_the_branch() {
        let root = temp_repo("fetch-tracking");
        std::fs::create_dir_all(&root).unwrap();
        init_repo_with_commit(&root, "README.md", "hello\n", "initial");
        let bare = temp_repo("fetch-tracking-bare");
        run_raw(&root, &["init", "--bare", bare.to_str().unwrap()]).unwrap();
        run_raw(&root, &["remote", "add", "origin", bare.to_str().unwrap()]).unwrap();
        let branch = current_branch(&root).unwrap().unwrap();
        run_raw(&root, &["push", "-u", "origin", &branch]).unwrap();

        // A second checkout pushes while this one stays where it is.
        let peer = temp_repo("fetch-tracking-peer");
        run_raw(
            &root,
            &["clone", bare.to_str().unwrap(), peer.to_str().unwrap()],
        )
        .unwrap();
        run_raw(&peer, &["config", "user.email", "vibex@example.invalid"]).unwrap();
        run_raw(&peer, &["config", "user.name", "Vibex Test"]).unwrap();
        commit_file_at(
            &peer,
            "remote.txt",
            "remote\n",
            "remote commit",
            1_700_000_100,
        );
        run_raw(&peer, &["push", "origin", &branch]).unwrap();
        let peer_head = resolve_head(&peer).unwrap();
        let local_head = resolve_head(&root).unwrap();

        let workspace_id = WorkspaceId::new();
        let result = remote_action(
            workspace_id.clone(),
            &root,
            &GitRemoteActionRequest {
                workspace_id,
                kind: GitRemoteActionKind::Fetch,
                remote: None,
                branch: None,
                pull_strategy: None,
            },
        )
        .unwrap();

        assert_eq!(result.kind, GitRemoteActionKind::Fetch);
        assert_eq!(resolve_head(&root).unwrap(), local_head);
        assert!(!root.join("remote.txt").exists());
        assert_eq!(
            resolve_ref_head(&root, &format!("origin/{branch}")).unwrap(),
            peer_head
        );
        let branches = branch_list(WorkspaceId::new(), &root).unwrap();
        let current = branches
            .branches
            .iter()
            .find(|branch| branch.current)
            .unwrap();
        assert_eq!((current.ahead, current.behind), (0, 1));

        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(peer);
        let _ = std::fs::remove_dir_all(bare);
    }

    #[test]
    fn fetch_without_a_remote_is_a_local_no_op() {
        let root = temp_repo("fetch-no-remote");
        std::fs::create_dir_all(&root).unwrap();
        init_repo_with_commit(&root, "README.md", "hello\n", "initial");

        let result = remote_action(
            WorkspaceId::new(),
            &root,
            &GitRemoteActionRequest {
                workspace_id: WorkspaceId::new(),
                kind: GitRemoteActionKind::Fetch,
                remote: None,
                branch: None,
                pull_strategy: None,
            },
        )
        .unwrap();

        assert_eq!(result.summary, "fetch completed");

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn pull_without_an_upstream_reports_it() {
        let root = temp_repo("pull-no-upstream");
        std::fs::create_dir_all(&root).unwrap();
        init_repo_with_commit(&root, "README.md", "hello\n", "initial");

        let error = remote_action(
            WorkspaceId::new(),
            &root,
            &GitRemoteActionRequest {
                workspace_id: WorkspaceId::new(),
                kind: GitRemoteActionKind::Pull,
                remote: None,
                branch: None,
                pull_strategy: None,
            },
        )
        .unwrap_err();

        assert_eq!(error.code, "git_pull_no_upstream");

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn pull_fast_forwards_the_current_branch() {
        let root = temp_repo("pull-fast-forward");
        std::fs::create_dir_all(&root).unwrap();
        init_repo_with_commit(&root, "README.md", "hello\n", "initial");
        let bare = temp_repo("pull-fast-forward-bare");
        run_raw(&root, &["init", "--bare", bare.to_str().unwrap()]).unwrap();
        run_raw(&root, &["remote", "add", "origin", bare.to_str().unwrap()]).unwrap();
        let branch = current_branch(&root).unwrap().unwrap();
        run_raw(&root, &["push", "-u", "origin", &branch]).unwrap();

        commit_file_at(
            &root,
            "remote.txt",
            "remote\n",
            "remote commit",
            1_700_000_100,
        );
        run_raw(&root, &["push", "origin", &branch]).unwrap();
        run_raw(&root, &["reset", "--hard", "HEAD~1"]).unwrap();
        let upstream = format!("origin/{branch}");
        let upstream_head = resolve_ref_head(&root, &upstream).unwrap();
        assert_ne!(resolve_head(&root).unwrap(), upstream_head);
        assert!(!root.join("remote.txt").exists());

        let workspace_id = WorkspaceId::new();
        let result = remote_action(
            workspace_id.clone(),
            &root,
            &GitRemoteActionRequest {
                workspace_id,
                kind: GitRemoteActionKind::Pull,
                remote: None,
                branch: None,
                pull_strategy: None,
            },
        )
        .unwrap();

        assert_eq!(result.kind, GitRemoteActionKind::Pull);
        assert_eq!(resolve_head(&root).unwrap(), upstream_head);
        assert!(root.join("remote.txt").exists());
        let branches = branch_list(WorkspaceId::new(), &root).unwrap();
        let current = branches
            .branches
            .iter()
            .find(|branch| branch.current)
            .unwrap();
        assert_eq!((current.ahead, current.behind), (0, 0));

        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(bare);
    }

    #[test]
    fn pull_refuses_a_diverged_branch_and_leaves_it_in_place() {
        let root = temp_repo("pull-diverged");
        std::fs::create_dir_all(&root).unwrap();
        init_repo_with_commit(&root, "README.md", "hello\n", "initial");
        let bare = temp_repo("pull-diverged-bare");
        run_raw(&root, &["init", "--bare", bare.to_str().unwrap()]).unwrap();
        run_raw(&root, &["remote", "add", "origin", bare.to_str().unwrap()]).unwrap();
        let branch = current_branch(&root).unwrap().unwrap();
        run_raw(&root, &["push", "-u", "origin", &branch]).unwrap();

        commit_file_at(
            &root,
            "remote.txt",
            "remote\n",
            "remote commit",
            1_700_000_100,
        );
        run_raw(&root, &["push", "origin", &branch]).unwrap();
        run_raw(&root, &["reset", "--hard", "HEAD~1"]).unwrap();
        commit_file_at(&root, "local.txt", "local\n", "local commit", 1_700_000_200);
        let local_head = resolve_head(&root).unwrap();

        let workspace_id = WorkspaceId::new();
        let error = remote_action(
            workspace_id.clone(),
            &root,
            &GitRemoteActionRequest {
                workspace_id,
                kind: GitRemoteActionKind::Pull,
                remote: None,
                branch: None,
                pull_strategy: None,
            },
        )
        .unwrap_err();

        assert_eq!(error.code, "git_pull_diverged");
        assert!(
            error
                .diagnostics
                .iter()
                .any(|diag| diag.key == "ahead" && diag.value == "1")
        );
        assert!(
            error
                .diagnostics
                .iter()
                .any(|diag| diag.key == "behind" && diag.value == "1")
        );
        assert!(
            error
                .diagnostics
                .iter()
                .any(|diag| diag.key == "upstream" && diag.value == format!("origin/{branch}"))
        );
        assert_eq!(resolve_head(&root).unwrap(), local_head);
        assert!(!root.join("remote.txt").exists());
        let branches = branch_list(WorkspaceId::new(), &root).unwrap();
        let current = branches
            .branches
            .iter()
            .find(|branch| branch.current)
            .unwrap();
        assert_eq!((current.ahead, current.behind), (1, 1));

        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(bare);
    }

    #[test]
    fn pull_with_rebase_replays_local_commits_and_autostashes_dirty_files() {
        let root = temp_repo("pull-rebase");
        std::fs::create_dir_all(&root).unwrap();
        init_repo_with_commit(&root, "README.md", "hello\n", "initial");
        let bare = temp_repo("pull-rebase-bare");
        run_raw(&root, &["init", "--bare", bare.to_str().unwrap()]).unwrap();
        run_raw(&root, &["remote", "add", "origin", bare.to_str().unwrap()]).unwrap();
        let branch = current_branch(&root).unwrap().unwrap();
        run_raw(&root, &["push", "-u", "origin", &branch]).unwrap();

        commit_file_at(
            &root,
            "remote.txt",
            "remote\n",
            "remote commit",
            1_700_000_100,
        );
        run_raw(&root, &["push", "origin", &branch]).unwrap();
        run_raw(&root, &["reset", "--hard", "HEAD~1"]).unwrap();
        commit_file_at(&root, "local.txt", "local\n", "local commit", 1_700_000_200);
        // Dirty an unrelated tracked file to verify --autostash preserves it.
        std::fs::write(root.join("README.md"), "hello\nlocal edit\n").unwrap();

        let workspace_id = WorkspaceId::new();
        let result = remote_action(
            workspace_id.clone(),
            &root,
            &GitRemoteActionRequest {
                workspace_id,
                kind: GitRemoteActionKind::Pull,
                remote: None,
                branch: None,
                pull_strategy: Some(GitPullStrategy::Rebase),
            },
        )
        .unwrap();

        assert_eq!(result.kind, GitRemoteActionKind::Pull);
        assert!(root.join("remote.txt").exists());
        assert!(root.join("local.txt").exists());
        assert_eq!(
            std::fs::read_to_string(root.join("README.md")).unwrap(),
            "hello\nlocal edit\n"
        );
        // Linear history: HEAD has a single parent (no merge commit) and is 1 ahead, 0 behind.
        let parents = run_git(&root, &["rev-list", "--parents", "-n", "1", "HEAD"]).unwrap();
        assert_eq!(parents.split_whitespace().count(), 2);
        let branches = branch_list(WorkspaceId::new(), &root).unwrap();
        let current = branches
            .branches
            .iter()
            .find(|branch| branch.current)
            .unwrap();
        assert_eq!((current.ahead, current.behind), (1, 0));

        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(bare);
    }

    #[test]
    fn pull_with_merge_creates_a_merge_commit_for_diverged_branch() {
        let root = temp_repo("pull-merge");
        std::fs::create_dir_all(&root).unwrap();
        init_repo_with_commit(&root, "README.md", "hello\n", "initial");
        let bare = temp_repo("pull-merge-bare");
        run_raw(&root, &["init", "--bare", bare.to_str().unwrap()]).unwrap();
        run_raw(&root, &["remote", "add", "origin", bare.to_str().unwrap()]).unwrap();
        let branch = current_branch(&root).unwrap().unwrap();
        run_raw(&root, &["push", "-u", "origin", &branch]).unwrap();

        commit_file_at(
            &root,
            "remote.txt",
            "remote\n",
            "remote commit",
            1_700_000_100,
        );
        run_raw(&root, &["push", "origin", &branch]).unwrap();
        run_raw(&root, &["reset", "--hard", "HEAD~1"]).unwrap();
        commit_file_at(&root, "local.txt", "local\n", "local commit", 1_700_000_200);

        let workspace_id = WorkspaceId::new();
        let result = remote_action(
            workspace_id.clone(),
            &root,
            &GitRemoteActionRequest {
                workspace_id,
                kind: GitRemoteActionKind::Pull,
                remote: None,
                branch: None,
                pull_strategy: Some(GitPullStrategy::Merge),
            },
        )
        .unwrap();

        assert_eq!(result.kind, GitRemoteActionKind::Pull);
        assert!(root.join("remote.txt").exists());
        assert!(root.join("local.txt").exists());
        // Merge commit has two parents (HEAD + two parent hashes = 3 tokens).
        let parents = run_git(&root, &["rev-list", "--parents", "-n", "1", "HEAD"]).unwrap();
        assert_eq!(parents.split_whitespace().count(), 3);
        let branches = branch_list(WorkspaceId::new(), &root).unwrap();
        let current = branches
            .branches
            .iter()
            .find(|branch| branch.current)
            .unwrap();
        assert_eq!((current.ahead, current.behind), (2, 0));

        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(bare);
    }

    #[test]
    fn pull_with_rebase_and_merge_report_conflicts_cleanly() {
        let root = temp_repo("pull-conflicts");
        std::fs::create_dir_all(&root).unwrap();
        init_repo_with_commit(&root, "shared.txt", "base\n", "initial");
        let bare = temp_repo("pull-conflicts-bare");
        run_raw(&root, &["init", "--bare", bare.to_str().unwrap()]).unwrap();
        run_raw(&root, &["remote", "add", "origin", bare.to_str().unwrap()]).unwrap();
        let branch = current_branch(&root).unwrap().unwrap();
        run_raw(&root, &["push", "-u", "origin", &branch]).unwrap();

        commit_file_at(
            &root,
            "shared.txt",
            "remote change\n",
            "remote change",
            1_700_000_100,
        );
        run_raw(&root, &["push", "origin", &branch]).unwrap();
        run_raw(&root, &["reset", "--hard", "HEAD~1"]).unwrap();
        commit_file_at(
            &root,
            "shared.txt",
            "local change\n",
            "local change",
            1_700_000_200,
        );

        let workspace_id = WorkspaceId::new();
        let rebase_err = remote_action(
            workspace_id.clone(),
            &root,
            &GitRemoteActionRequest {
                workspace_id: workspace_id.clone(),
                kind: GitRemoteActionKind::Pull,
                remote: None,
                branch: None,
                pull_strategy: Some(GitPullStrategy::Rebase),
            },
        )
        .unwrap_err();
        assert_eq!(rebase_err.code, "git_pull_rebase_conflicts");
        let rebase_status = status(workspace_id.clone(), &root).unwrap();
        assert_eq!(rebase_status.active_operation.as_deref(), Some("rebase"));
        assert!(
            rebase_status
                .changes
                .iter()
                .any(|change| change.path == "shared.txt" && change.kind == GitChangeKind::Unmerged)
        );

        // Attempting another strategy pull while rebase is active reports in-progress.
        let in_progress_err = remote_action(
            workspace_id.clone(),
            &root,
            &GitRemoteActionRequest {
                workspace_id: workspace_id.clone(),
                kind: GitRemoteActionKind::Pull,
                remote: None,
                branch: None,
                pull_strategy: Some(GitPullStrategy::Merge),
            },
        )
        .unwrap_err();
        assert_eq!(in_progress_err.code, "git_pull_operation_in_progress");

        let aborted_rebase = rebase(
            workspace_id.clone(),
            &root,
            &GitRebaseRequest {
                workspace_id: workspace_id.clone(),
                action: GitRebaseAction::Abort,
                onto_ref: None,
            },
        )
        .unwrap();
        assert!(!aborted_rebase.conflicted);
        assert_eq!(
            aborted_rebase
                .status_after
                .as_ref()
                .and_then(|s| s.active_operation.as_deref()),
            None
        );

        let merge_err = remote_action(
            workspace_id.clone(),
            &root,
            &GitRemoteActionRequest {
                workspace_id: workspace_id.clone(),
                kind: GitRemoteActionKind::Pull,
                remote: None,
                branch: None,
                pull_strategy: Some(GitPullStrategy::Merge),
            },
        )
        .unwrap_err();
        assert_eq!(merge_err.code, "git_pull_merge_conflicts");
        let merge_status = status(workspace_id.clone(), &root).unwrap();
        assert_eq!(merge_status.active_operation.as_deref(), Some("merge"));
        assert!(
            merge_status
                .changes
                .iter()
                .any(|change| change.path == "shared.txt" && change.kind == GitChangeKind::Unmerged)
        );

        // Resolve conflict, stage via `stage()`, and finish with `merge(Continue)`.
        std::fs::write(root.join("shared.txt"), "resolved change\n").unwrap();
        let staged_status = stage(
            workspace_id.clone(),
            &root,
            &GitStageRequest {
                workspace_id: workspace_id.clone(),
                paths: vec!["shared.txt".to_string()],
            },
        )
        .unwrap();
        assert_eq!(staged_status.active_operation.as_deref(), Some("merge"));
        assert!(
            !staged_status
                .changes
                .iter()
                .any(|change| change.kind == GitChangeKind::Unmerged)
        );

        let continued_merge = merge(
            workspace_id.clone(),
            &root,
            &GitMergeRequest {
                workspace_id,
                action: GitMergeAction::Continue,
                source_ref: None,
                no_ff: false,
                squash: false,
                message: None,
            },
        )
        .unwrap();
        assert!(!continued_merge.conflicted);
        assert_eq!(
            continued_merge
                .status_after
                .as_ref()
                .and_then(|s| s.active_operation.as_deref()),
            None
        );
        assert_eq!(
            std::fs::read_to_string(root.join("shared.txt")).unwrap(),
            "resolved change\n"
        );

        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(bare);
    }

    #[test]
    fn push_without_upstream_uses_origin_and_reports_failures() {
        let root = temp_repo("push-origin");
        std::fs::create_dir_all(&root).unwrap();
        init_repo_with_commit(&root, "README.md", "hello\n", "initial");
        let bare = temp_repo("push-origin-bare");
        run_raw(&root, &["init", "--bare", bare.to_str().unwrap()]).unwrap();
        run_raw(&root, &["remote", "add", "origin", bare.to_str().unwrap()]).unwrap();
        let workspace_id = WorkspaceId::new();

        let pushed = remote_action(
            workspace_id.clone(),
            &root,
            &GitRemoteActionRequest {
                workspace_id: workspace_id.clone(),
                kind: GitRemoteActionKind::Push,
                remote: None,
                branch: None,
                pull_strategy: None,
            },
        )
        .unwrap();
        assert_eq!(pushed.kind, GitRemoteActionKind::Push);
        assert!(!pushed.summary.trim().is_empty());
        let upstream = current_upstream(&root).unwrap().unwrap();
        assert!(upstream.starts_with("origin/"));

        let no_origin = temp_repo("push-no-origin");
        std::fs::create_dir_all(&no_origin).unwrap();
        init_repo_with_commit(&no_origin, "README.md", "hello\n", "initial");
        let err = remote_action(
            WorkspaceId::new(),
            &no_origin,
            &GitRemoteActionRequest {
                workspace_id: WorkspaceId::new(),
                kind: GitRemoteActionKind::Push,
                remote: None,
                branch: None,
                pull_strategy: None,
            },
        )
        .unwrap_err();
        assert_eq!(err.code, "git_push_no_origin");

        let detached = temp_repo("push-detached");
        std::fs::create_dir_all(&detached).unwrap();
        init_repo_with_commit(&detached, "README.md", "hello\n", "initial");
        let detached_bare = temp_repo("push-detached-bare");
        run_raw(
            &detached,
            &["init", "--bare", detached_bare.to_str().unwrap()],
        )
        .unwrap();
        run_raw(
            &detached,
            &["remote", "add", "origin", detached_bare.to_str().unwrap()],
        )
        .unwrap();
        run_raw(&detached, &["checkout", "--detach", "HEAD"]).unwrap();
        let err = remote_action(
            WorkspaceId::new(),
            &detached,
            &GitRemoteActionRequest {
                workspace_id: WorkspaceId::new(),
                kind: GitRemoteActionKind::Push,
                remote: None,
                branch: None,
                pull_strategy: None,
            },
        )
        .unwrap_err();
        assert_eq!(err.code, "git_push_detached_head");

        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(bare);
        let _ = std::fs::remove_dir_all(no_origin);
        let _ = std::fs::remove_dir_all(detached);
        let _ = std::fs::remove_dir_all(detached_bare);
    }

    #[test]
    fn push_rejected_non_fast_forward_reports_conflict_and_allows_rebase_then_push() {
        let bare = temp_repo("push-nff-bare");
        let peer = temp_repo("push-nff-peer");
        let local = temp_repo("push-nff-local");
        std::fs::create_dir_all(&bare).unwrap();
        run_raw(&bare, &["init", "--bare"]).unwrap();

        std::fs::create_dir_all(&local).unwrap();
        init_repo_with_commit(&local, "README.md", "base\n", "initial");
        run_raw(&local, &["remote", "add", "origin", bare.to_str().unwrap()]).unwrap();
        let workspace_id = WorkspaceId::new();
        remote_action(
            workspace_id.clone(),
            &local,
            &GitRemoteActionRequest {
                workspace_id: workspace_id.clone(),
                kind: GitRemoteActionKind::Push,
                remote: None,
                branch: None,
                pull_strategy: None,
            },
        )
        .unwrap();

        run_raw(
            &bare,
            &["clone", bare.to_str().unwrap(), peer.to_str().unwrap()],
        )
        .unwrap();
        run_raw(&peer, &["config", "user.email", "peer@example.invalid"]).unwrap();
        run_raw(&peer, &["config", "user.name", "Peer"]).unwrap();
        std::fs::write(peer.join("remote.txt"), "from remote\n").unwrap();
        run_raw(&peer, &["add", "remote.txt"]).unwrap();
        run_raw(&peer, &["commit", "-m", "remote commit"]).unwrap();
        run_raw(&peer, &["push"]).unwrap();

        std::fs::write(local.join("local.txt"), "from local\n").unwrap();
        run_raw(&local, &["add", "local.txt"]).unwrap();
        run_raw(&local, &["commit", "-m", "local commit"]).unwrap();

        // Case 1: remote has un-fetched commits (`fetch first`).
        let err = remote_action(
            workspace_id.clone(),
            &local,
            &GitRemoteActionRequest {
                workspace_id: workspace_id.clone(),
                kind: GitRemoteActionKind::Push,
                remote: None,
                branch: None,
                pull_strategy: None,
            },
        )
        .unwrap_err();
        assert_eq!(err.code, "git_push_rejected_non_fast_forward");
        assert_eq!(err.category, vibex_core::ErrorCategory::Conflict);
        assert!(
            err.diagnostics
                .iter()
                .any(|d| d.key == "upstream" && d.value.starts_with("origin/"))
        );
        assert!(
            err.diagnostics
                .iter()
                .any(|d| d.key == "stderr" && !d.value.trim().is_empty())
        );

        // Case 2: after fetch, rejection switches to `non-fast-forward` and carries counts.
        remote_action(
            workspace_id.clone(),
            &local,
            &GitRemoteActionRequest {
                workspace_id: workspace_id.clone(),
                kind: GitRemoteActionKind::Fetch,
                remote: None,
                branch: None,
                pull_strategy: None,
            },
        )
        .unwrap();
        let err_after_fetch = remote_action(
            workspace_id.clone(),
            &local,
            &GitRemoteActionRequest {
                workspace_id: workspace_id.clone(),
                kind: GitRemoteActionKind::Push,
                remote: None,
                branch: None,
                pull_strategy: None,
            },
        )
        .unwrap_err();
        assert_eq!(err_after_fetch.code, "git_push_rejected_non_fast_forward");
        assert!(
            err_after_fetch
                .diagnostics
                .iter()
                .any(|d| d.key == "ahead" && d.value == "1")
        );
        assert!(
            err_after_fetch
                .diagnostics
                .iter()
                .any(|d| d.key == "behind" && d.value == "1")
        );

        // Pulling with rebase and then pushing succeeds cleanly.
        remote_action(
            workspace_id.clone(),
            &local,
            &GitRemoteActionRequest {
                workspace_id: workspace_id.clone(),
                kind: GitRemoteActionKind::Pull,
                remote: None,
                branch: None,
                pull_strategy: Some(GitPullStrategy::Rebase),
            },
        )
        .unwrap();
        let pushed = remote_action(
            workspace_id.clone(),
            &local,
            &GitRemoteActionRequest {
                workspace_id,
                kind: GitRemoteActionKind::Push,
                remote: None,
                branch: None,
                pull_strategy: None,
            },
        )
        .unwrap();
        assert_eq!(pushed.kind, GitRemoteActionKind::Push);

        let _ = std::fs::remove_dir_all(local);
        let _ = std::fs::remove_dir_all(peer);
        let _ = std::fs::remove_dir_all(bare);
    }

    #[test]
    fn push_non_fast_forward_classifier_ignores_remote_hook_rejections() {
        assert!(is_push_rejected_non_fast_forward(
            "To origin\n!\trefs/heads/main:refs/heads/main\t[rejected] (fetch first)\nDone\n",
            "错误：无法推送一些引用"
        ));
        assert!(is_push_rejected_non_fast_forward(
            "To origin\n!\trefs/heads/main:refs/heads/main\t[rejected] (non-fast-forward)\nDone\n",
            ""
        ));
        assert!(!is_push_rejected_non_fast_forward(
            "To origin\n!\trefs/heads/main:refs/heads/main\t[remote rejected] (pre-receive hook declined)\nDone\n",
            "remote: protected branch"
        ));
    }

    #[test]
    fn push_upstream_mismatch_reports_conflict_and_allows_explicit_targets() {
        let bare = temp_repo("push-mismatch-bare");
        let local = temp_repo("push-mismatch-local");
        std::fs::create_dir_all(&bare).unwrap();
        run_raw(&bare, &["init", "--bare"]).unwrap();

        std::fs::create_dir_all(&local).unwrap();
        init_repo_with_commit(&local, "README.md", "base\n", "initial");
        run_raw(&local, &["remote", "add", "origin", bare.to_str().unwrap()]).unwrap();
        let workspace_id = WorkspaceId::new();
        remote_action(
            workspace_id.clone(),
            &local,
            &GitRemoteActionRequest {
                workspace_id: workspace_id.clone(),
                kind: GitRemoteActionKind::Push,
                remote: None,
                branch: None,
                pull_strategy: None,
            },
        )
        .unwrap();
        let default_branch = current_branch(&local).unwrap().unwrap();
        run_raw(
            &local,
            &[
                "switch",
                "-c",
                "feat/mismatched",
                &format!("origin/{default_branch}"),
            ],
        )
        .unwrap();
        std::fs::write(local.join("feature.txt"), "feature work\n").unwrap();
        run_raw(&local, &["add", "feature.txt"]).unwrap();
        run_raw(&local, &["commit", "-m", "feature commit"]).unwrap();

        let err = remote_action(
            workspace_id.clone(),
            &local,
            &GitRemoteActionRequest {
                workspace_id: workspace_id.clone(),
                kind: GitRemoteActionKind::Push,
                remote: None,
                branch: None,
                pull_strategy: None,
            },
        )
        .unwrap_err();
        assert_eq!(err.code, "git_push_upstream_mismatch");
        assert_eq!(err.category, vibex_core::ErrorCategory::Conflict);
        assert!(
            err.diagnostics
                .iter()
                .any(|d| d.key == "branch" && d.value == "feat/mismatched")
        );
        assert!(
            err.diagnostics
                .iter()
                .any(|d| d.key == "remote" && d.value == "origin")
        );
        assert!(
            err.diagnostics
                .iter()
                .any(|d| d.key == "upstream_branch" && d.value == default_branch)
        );

        // Explicit same-name push publishes `origin/feat/mismatched` and updates upstream.
        let pushed = remote_action(
            workspace_id.clone(),
            &local,
            &GitRemoteActionRequest {
                workspace_id: workspace_id.clone(),
                kind: GitRemoteActionKind::Push,
                remote: Some("origin".to_string()),
                branch: Some("feat/mismatched".to_string()),
                pull_strategy: None,
            },
        )
        .unwrap();
        assert_eq!(pushed.kind, GitRemoteActionKind::Push);
        assert_eq!(
            current_upstream(&local).unwrap().as_deref(),
            Some("origin/feat/mismatched")
        );

        // Explicit `HEAD:refs/heads/<upstream>` push works for a renamed local branch too.
        run_raw(
            &local,
            &["switch", "-c", "local-alias", "origin/feat/mismatched"],
        )
        .unwrap();
        std::fs::write(local.join("alias.txt"), "alias work\n").unwrap();
        run_raw(&local, &["add", "alias.txt"]).unwrap();
        run_raw(&local, &["commit", "-m", "alias commit"]).unwrap();
        let alias_err = remote_action(
            workspace_id.clone(),
            &local,
            &GitRemoteActionRequest {
                workspace_id: workspace_id.clone(),
                kind: GitRemoteActionKind::Push,
                remote: None,
                branch: None,
                pull_strategy: None,
            },
        )
        .unwrap_err();
        assert_eq!(alias_err.code, "git_push_upstream_mismatch");
        remote_action(
            workspace_id.clone(),
            &local,
            &GitRemoteActionRequest {
                workspace_id,
                kind: GitRemoteActionKind::Push,
                remote: Some("origin".to_string()),
                branch: Some("HEAD:refs/heads/feat/mismatched".to_string()),
                pull_strategy: None,
            },
        )
        .unwrap();

        let _ = std::fs::remove_dir_all(local);
        let _ = std::fs::remove_dir_all(bare);
    }

    #[test]
    fn branch_create_and_worktree_add_disable_tracking_for_mismatched_remote_base() {
        let bare = temp_repo("notrack-bare");
        let local = temp_repo("notrack-local");
        let wt = temp_repo("notrack-wt");
        std::fs::create_dir_all(&bare).unwrap();
        run_raw(&bare, &["init", "--bare"]).unwrap();

        std::fs::create_dir_all(&local).unwrap();
        init_repo_with_commit(&local, "README.md", "base\n", "initial");
        run_raw(&local, &["remote", "add", "origin", bare.to_str().unwrap()]).unwrap();
        let workspace_id = WorkspaceId::new();
        remote_action(
            workspace_id.clone(),
            &local,
            &GitRemoteActionRequest {
                workspace_id: workspace_id.clone(),
                kind: GitRemoteActionKind::Push,
                remote: None,
                branch: None,
                pull_strategy: None,
            },
        )
        .unwrap();
        let default_branch = current_branch(&local).unwrap().unwrap();
        let remote_base = format!("origin/{default_branch}");

        branch_create(
            workspace_id.clone(),
            &local,
            &GitBranchCreateRequest {
                workspace_id: workspace_id.clone(),
                name: "feat/from-remote".to_string(),
                base_ref: Some(remote_base.clone()),
                checkout: true,
            },
        )
        .unwrap();
        assert_eq!(current_upstream(&local).unwrap(), None);

        worktree_add(
            &local,
            &wt,
            &GitWorktreeCreateRequest {
                workspace_id: workspace_id.clone(),
                branch_name: "feat/wt-from-remote".to_string(),
                base_ref: Some(remote_base),
                name: None,
                worktree_path: None,
                target_workspace_id: None,
                target_branch: None,
            },
        )
        .unwrap();
        assert_eq!(current_upstream(&wt).unwrap(), None);
        assert!(!should_disable_branch_tracking(
            "feat/same",
            "origin/feat/same"
        ));
        assert!(should_disable_branch_tracking("feat/other", "origin/main"));

        let _ = std::fs::remove_dir_all(wt);
        let _ = std::fs::remove_dir_all(local);
        let _ = std::fs::remove_dir_all(bare);
    }

    #[test]
    fn host_shell_env_helper_merges_path_and_filters_unsafe_vars() {
        let mut command = Command::new("git");
        let search_paths = vec![PathBuf::from("/opt/custom/bin"), PathBuf::from("/usr/bin")];
        let mut vars = BTreeMap::new();
        vars.insert(
            "SSH_AUTH_SOCK".to_string(),
            "/run/user/1000/ssh.sock".to_string(),
        );
        vars.insert(
            "https_proxy".to_string(),
            "http://127.0.0.1:7890".to_string(),
        );
        vars.insert(
            "http_proxy".to_string(),
            "http://from-shell:7890".to_string(),
        );
        vars.insert("GIT_DIR".to_string(), "/tmp/hijack".to_string());
        vars.insert(
            "LD_LIBRARY_PATH".to_string(),
            "/tmp/.mount_vibex/usr/lib".to_string(),
        );
        vars.insert("NODE_OPTIONS".to_string(), "--inspect".to_string());
        vars.insert("PATH".to_string(), "/ignored".to_string());

        let app_dir = Path::new("/tmp/.mount_vibex");
        let inherited_path = std::env::join_paths([
            PathBuf::from("/tmp/.mount_vibex/usr/bin"),
            PathBuf::from("/usr/bin"),
            PathBuf::from("/usr/local/bin"),
        ])
        .unwrap();
        apply_host_shell_env_to_command(
            &mut command,
            &search_paths,
            &vars,
            |key| match key {
                "PATH" => Some(inherited_path.clone()),
                "http_proxy" => Some(OsString::from("http://from-process:8080")),
                _ => None,
            },
            Some(app_dir),
        );

        let envs = command
            .get_envs()
            .filter_map(|(k, v)| {
                Some((
                    k.to_string_lossy().into_owned(),
                    v?.to_string_lossy().into_owned(),
                ))
            })
            .collect::<HashMap<_, _>>();
        assert_eq!(
            envs.get("SSH_AUTH_SOCK").map(String::as_str),
            Some("/run/user/1000/ssh.sock")
        );
        assert_eq!(
            envs.get("https_proxy").map(String::as_str),
            Some("http://127.0.0.1:7890")
        );
        // Existing process env wins over login-shell snapshot.
        assert!(!envs.contains_key("http_proxy"));
        // Unsafe loader and repo-hijacking vars are never injected.
        assert!(!envs.contains_key("GIT_DIR"));
        assert!(!envs.contains_key("LD_LIBRARY_PATH"));
        assert!(!envs.contains_key("NODE_OPTIONS"));
        let merged_dirs = std::env::split_paths(envs.get("PATH").unwrap()).collect::<Vec<_>>();
        assert_eq!(
            merged_dirs,
            vec![
                PathBuf::from("/opt/custom/bin"),
                PathBuf::from("/usr/bin"),
                PathBuf::from("/usr/local/bin"),
            ]
        );
    }

    #[test]
    fn worktree_add_list_and_remove_work() {
        let root = temp_repo("worktree-main");
        std::fs::create_dir_all(&root).unwrap();
        init_repo_with_commit(&root, "README.md", "hello\n", "initial");
        let worktree_path = temp_repo("worktree-feature");
        let workspace_id = WorkspaceId::new();
        let request = GitWorktreeCreateRequest {
            workspace_id: workspace_id.clone(),
            branch_name: "feature/worktree-test".to_string(),
            base_ref: Some("HEAD".to_string()),
            name: None,
            worktree_path: None,
            target_workspace_id: None,
            target_branch: None,
        };
        let created = worktree_add(&root, &worktree_path, &request).unwrap();
        assert!(same_path_identity(&created.path, &worktree_path));

        let list = worktree_list(workspace_id.clone(), &root).unwrap();
        assert!(
            list.worktrees
                .iter()
                .any(|worktree| same_path_identity(&worktree.path, &worktree_path))
        );

        let removed = worktree_remove(
            &root,
            &GitWorktreeDiscardRequest {
                workspace_id,
                worktree_path: worktree_path.to_string_lossy().to_string(),
                force: false,
                delete_branch: false,
                expected_head: created.head,
                preflight_revision: None,
            },
        )
        .unwrap();
        assert!(removed.is_empty() || removed.contains("Preparing"));

        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(worktree_path);
    }

    #[test]
    fn branch_rename_and_delete_worktree_branch() {
        let root = temp_repo("worktree-branch-lifecycle-main");
        std::fs::create_dir_all(&root).unwrap();
        init_repo_with_commit(&root, "README.md", "hello\n", "initial");
        let worktree_path = temp_repo("worktree-branch-lifecycle-feature");
        let workspace_id = WorkspaceId::new();
        let request = GitWorktreeCreateRequest {
            workspace_id: workspace_id.clone(),
            branch_name: "feature/old-name".to_string(),
            base_ref: Some("HEAD".to_string()),
            name: None,
            worktree_path: None,
            target_workspace_id: None,
            target_branch: None,
        };
        let created = worktree_add(&root, &worktree_path, &request).unwrap();

        branch_rename(&root, "feature/old-name", "feature/new-name").unwrap();
        let listed = worktree_list(workspace_id.clone(), &root).unwrap();
        let renamed = listed
            .worktrees
            .iter()
            .find(|worktree| same_path_identity(&worktree.path, &worktree_path))
            .expect("renamed worktree should remain registered");
        assert_eq!(renamed.branch.as_deref(), Some("feature/new-name"));

        worktree_remove(
            &root,
            &GitWorktreeDiscardRequest {
                workspace_id,
                worktree_path: worktree_path.to_string_lossy().to_string(),
                force: true,
                delete_branch: true,
                expected_head: created.head,
                preflight_revision: None,
            },
        )
        .unwrap();
        branch_delete(&root, "feature/new-name", true).unwrap();
        assert!(!worktree_path.exists());
        assert!(
            local_branch_head(&root, "feature/new-name")
                .unwrap()
                .is_none()
        );

        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(worktree_path);
    }

    #[test]
    fn worktree_create_rejects_invalid_custom_name_and_path() {
        let root = temp_repo("worktree-validation-main");
        std::fs::create_dir_all(&root).unwrap();
        init_repo_with_commit(&root, "README.md", "hello\n", "initial");
        let mut request = GitWorktreeCreateRequest {
            workspace_id: WorkspaceId::new(),
            branch_name: "feature/validation".to_string(),
            base_ref: Some("HEAD".to_string()),
            name: Some("valid".to_string()),
            worktree_path: Some("relative/worktree".to_string()),
            target_workspace_id: None,
            target_branch: None,
        };
        assert_eq!(
            validate_worktree_create(&root, &request).unwrap_err().code,
            "worktree_path_not_absolute"
        );

        request.worktree_path = Some(
            temp_repo("worktree-validation-target")
                .to_string_lossy()
                .into_owned(),
        );
        request.name = Some("bad\nname".to_string());
        assert_eq!(
            validate_worktree_create(&root, &request).unwrap_err().code,
            "worktree_name_invalid"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn worktree_merge_revalidates_source_and_target_under_mutation_lock() {
        let root = temp_repo("worktree-verified-merge-main");
        std::fs::create_dir_all(&root).unwrap();
        init_repo_with_commit(&root, "README.md", "hello\n", "initial");
        let worktree_path = temp_repo("worktree-verified-merge-feature");
        let workspace_id = WorkspaceId::new();
        let branch = "feature/verified-merge";
        let _created = worktree_add(
            &root,
            &worktree_path,
            &GitWorktreeCreateRequest {
                workspace_id: workspace_id.clone(),
                branch_name: branch.to_string(),
                base_ref: Some("HEAD".to_string()),
                name: None,
                worktree_path: None,
                target_workspace_id: None,
                target_branch: None,
            },
        )
        .unwrap();
        std::fs::write(worktree_path.join("feature.txt"), "feature\n").unwrap();
        run_raw(&worktree_path, &["add", "feature.txt"]).unwrap();
        run_raw(&worktree_path, &["commit", "-m", "feature"]).unwrap();
        let source_head = resolve_ref_head(&root, branch).unwrap();
        let target_branch = current_branch(&root).unwrap().unwrap();
        let target_head = resolve_head(&root).unwrap();

        let error = worktree_merge(&root, branch, &"0".repeat(40), &target_branch, &target_head)
            .unwrap_err();
        assert_eq!(error.code, "worktree_source_head_changed");
        let error = worktree_merge(&root, branch, &source_head, &target_branch, &"0".repeat(40))
            .unwrap_err();
        assert_eq!(error.code, "worktree_target_head_changed");
        assert!(!root.join("feature.txt").exists());

        worktree_merge(&root, branch, &source_head, &target_branch, &target_head).unwrap();
        assert!(root.join("feature.txt").is_file());
        worktree_remove(
            &root,
            &GitWorktreeDiscardRequest {
                workspace_id,
                worktree_path: worktree_path.to_string_lossy().to_string(),
                force: false,
                delete_branch: false,
                expected_head: Some(source_head),
                preflight_revision: None,
            },
        )
        .unwrap();

        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(worktree_path);
    }

    #[test]
    fn worktree_rebase_and_merge_rewrites_source_then_fast_forwards_target() {
        let root = temp_repo("worktree-rebase-main");
        std::fs::create_dir_all(&root).unwrap();
        init_repo_with_commit(&root, "README.md", "base\n", "base");
        let source_path = temp_repo("worktree-rebase-source");
        let source_branch = "feature/rebase";
        worktree_add(
            &root,
            &source_path,
            &GitWorktreeCreateRequest {
                workspace_id: WorkspaceId::new(),
                branch_name: source_branch.to_string(),
                base_ref: Some("HEAD".to_string()),
                name: None,
                worktree_path: None,
                target_workspace_id: None,
                target_branch: None,
            },
        )
        .unwrap();
        std::fs::write(source_path.join("source.txt"), "source\n").unwrap();
        run_raw(&source_path, &["add", "source.txt"]).unwrap();
        run_raw(&source_path, &["commit", "-m", "source"]).unwrap();
        let source_head = resolve_head(&source_path).unwrap();
        std::fs::write(root.join("target.txt"), "target\n").unwrap();
        run_raw(&root, &["add", "target.txt"]).unwrap();
        run_raw(&root, &["commit", "-m", "target"]).unwrap();
        let target_branch = current_branch(&root).unwrap().unwrap();
        let target_head = resolve_head(&root).unwrap();

        let rebased_head = worktree_rebase_source(
            &source_path,
            &root,
            source_branch,
            &source_head,
            &target_branch,
            &target_head,
        )
        .unwrap();
        assert_ne!(rebased_head, source_head);
        assert_eq!(resolve_head(&root).unwrap(), target_head);
        let head_after = worktree_rebase_finish(
            &source_path,
            &root,
            source_branch,
            &rebased_head,
            &target_branch,
            &target_head,
        )
        .unwrap();
        assert_eq!(head_after, rebased_head);
        let parents = run_git(&root, &["rev-list", "--parents", "-n", "1", &head_after]).unwrap();
        assert_eq!(parents.split_whitespace().count(), 2);

        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(source_path);
    }

    #[test]
    fn worktree_rebase_conflicts_can_continue_or_abort_exactly() {
        let root = temp_repo("worktree-rebase-conflict-main");
        std::fs::create_dir_all(&root).unwrap();
        init_repo_with_commit(&root, "conflict.txt", "base\n", "base");
        let source_path = temp_repo("worktree-rebase-conflict-source");
        let source_branch = "feature/rebase-conflict";
        worktree_add(
            &root,
            &source_path,
            &GitWorktreeCreateRequest {
                workspace_id: WorkspaceId::new(),
                branch_name: source_branch.to_string(),
                base_ref: Some("HEAD".to_string()),
                name: None,
                worktree_path: None,
                target_workspace_id: None,
                target_branch: None,
            },
        )
        .unwrap();
        std::fs::write(source_path.join("conflict.txt"), "source\n").unwrap();
        run_raw(&source_path, &["add", "conflict.txt"]).unwrap();
        run_raw(&source_path, &["commit", "-m", "source"]).unwrap();
        let source_head = resolve_head(&source_path).unwrap();
        std::fs::write(root.join("conflict.txt"), "target\n").unwrap();
        run_raw(&root, &["add", "conflict.txt"]).unwrap();
        run_raw(&root, &["commit", "-m", "target"]).unwrap();
        let target_branch = current_branch(&root).unwrap().unwrap();
        let target_head = resolve_head(&root).unwrap();

        worktree_rebase_source(
            &source_path,
            &root,
            source_branch,
            &source_head,
            &target_branch,
            &target_head,
        )
        .unwrap_err();
        assert!(
            worktree_rebase_scene_matches(
                &source_path,
                &root,
                source_branch,
                &source_head,
                &target_branch,
                &target_head,
            )
            .unwrap()
        );
        worktree_select_conflict_version_for_strategy(
            &source_path,
            "conflict.txt",
            GitWorktreeConflictVersion::Source,
            GitWorktreeMergeStrategy::RebaseAndMerge,
        )
        .unwrap();
        worktree_stage_conflicts(
            WorkspaceId::new(),
            &source_path,
            &["conflict.txt".to_string()],
        )
        .unwrap();
        let rebased_head = worktree_rebase_continue(
            &source_path,
            &root,
            source_branch,
            &source_head,
            &target_branch,
            &target_head,
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(source_path.join("conflict.txt")).unwrap(),
            "source\n"
        );
        worktree_rebase_finish(
            &source_path,
            &root,
            source_branch,
            &rebased_head,
            &target_branch,
            &target_head,
        )
        .unwrap();

        let abort_root = temp_repo("worktree-rebase-abort-main");
        std::fs::create_dir_all(&abort_root).unwrap();
        init_repo_with_commit(&abort_root, "conflict.txt", "base\n", "base");
        let abort_source = temp_repo("worktree-rebase-abort-source");
        let abort_branch = "feature/rebase-abort";
        worktree_add(
            &abort_root,
            &abort_source,
            &GitWorktreeCreateRequest {
                workspace_id: WorkspaceId::new(),
                branch_name: abort_branch.to_string(),
                base_ref: Some("HEAD".to_string()),
                name: None,
                worktree_path: None,
                target_workspace_id: None,
                target_branch: None,
            },
        )
        .unwrap();
        std::fs::write(abort_source.join("conflict.txt"), "source\n").unwrap();
        run_raw(&abort_source, &["add", "conflict.txt"]).unwrap();
        run_raw(&abort_source, &["commit", "-m", "source"]).unwrap();
        let abort_source_head = resolve_head(&abort_source).unwrap();
        std::fs::write(abort_root.join("conflict.txt"), "target\n").unwrap();
        run_raw(&abort_root, &["add", "conflict.txt"]).unwrap();
        run_raw(&abort_root, &["commit", "-m", "target"]).unwrap();
        let abort_target_branch = current_branch(&abort_root).unwrap().unwrap();
        let abort_target_head = resolve_head(&abort_root).unwrap();
        worktree_rebase_source(
            &abort_source,
            &abort_root,
            abort_branch,
            &abort_source_head,
            &abort_target_branch,
            &abort_target_head,
        )
        .unwrap_err();
        worktree_rebase_abort(
            &abort_source,
            &abort_root,
            abort_branch,
            &abort_source_head,
            &abort_target_branch,
            &abort_target_head,
        )
        .unwrap();
        assert_eq!(resolve_head(&abort_source).unwrap(), abort_source_head);
        assert_eq!(resolve_head(&abort_root).unwrap(), abort_target_head);

        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(source_path);
        let _ = std::fs::remove_dir_all(abort_root);
        let _ = std::fs::remove_dir_all(abort_source);
    }

    #[test]
    fn merge_readiness_facts_and_conflict_lifecycle_are_exact() {
        let root = temp_repo("worktree-conflict-continue");
        let (source_branch, source_head, target_branch, target_head) =
            prepare_conflict(&root, Some(b"base\n"), Some(b"source\n"), Some(b"target\n"));
        let clean_fingerprint = worktree_dirty_fingerprint(&root).unwrap();
        assert!(!clean_fingerprint.is_empty());
        let summary = worktree_merge_summary(&root, &target_head, &source_head).unwrap();
        assert_eq!(summary.commit_count, 1);
        assert_eq!(summary.file_count, 1);

        let error = worktree_merge(
            &root,
            &source_branch,
            &source_head,
            &target_branch,
            &target_head,
        )
        .unwrap_err();
        assert_eq!(
            active_git_operation(&root).unwrap().as_deref(),
            Some("merge")
        );
        assert!(!error.code.is_empty());
        let conflicts = worktree_conflicts(&root).unwrap();
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].kind, GitWorktreeConflictKind::BothModified);
        assert_ne!(
            worktree_dirty_fingerprint(&root).unwrap(),
            clean_fingerprint
        );

        worktree_select_conflict_version(&root, "conflict.bin", GitWorktreeConflictVersion::Source)
            .unwrap();
        assert_eq!(
            std::fs::read(root.join("conflict.bin")).unwrap(),
            b"source\n"
        );
        assert_eq!(
            worktree_stage_conflicts(WorkspaceId::new(), &root, &["conflict.bin".to_string()])
                .unwrap(),
            Vec::new()
        );
        let head_after =
            worktree_merge_continue(&root, &source_head, &target_branch, &target_head).unwrap();
        assert_eq!(resolve_head(&root).unwrap(), head_after);
        assert!(merge_head(&root).unwrap().is_none());

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn conflict_categories_and_abort_preserve_the_target() {
        type ConflictScenario<'a> = (
            &'a str,
            Option<&'a [u8]>,
            Option<&'a [u8]>,
            Option<&'a [u8]>,
            GitWorktreeConflictKind,
        );
        let scenarios: [ConflictScenario<'_>; 3] = [
            (
                "both-added",
                None,
                Some(b"source\n"),
                Some(b"target\n"),
                GitWorktreeConflictKind::BothAdded,
            ),
            (
                "delete-modify",
                Some(b"base\n"),
                None,
                Some(b"target\n"),
                GitWorktreeConflictKind::DeletedBySource,
            ),
            (
                "binary",
                Some(b"base\0value"),
                Some(b"source\0value"),
                Some(b"target\0value"),
                GitWorktreeConflictKind::Binary,
            ),
        ];
        for (label, base, source, target, expected_kind) in scenarios {
            let root = temp_repo(label);
            let (source_branch, source_head, target_branch, target_head) =
                prepare_conflict(&root, base, source, target);
            worktree_merge(
                &root,
                &source_branch,
                &source_head,
                &target_branch,
                &target_head,
            )
            .unwrap_err();
            let conflicts = worktree_conflicts(&root).unwrap();
            assert_eq!(conflicts.len(), 1, "{label}");
            assert_eq!(conflicts[0].kind, expected_kind, "{label}");
            worktree_merge_abort(&root, &source_head, &target_branch, &target_head).unwrap();
            assert_eq!(resolve_head(&root).unwrap(), target_head, "{label}");
            assert!(merge_head(&root).unwrap().is_none(), "{label}");
            assert!(!status(WorkspaceId::new(), &root).unwrap().dirty, "{label}");
            let _ = std::fs::remove_dir_all(root);
        }
    }

    #[test]
    fn archived_worktree_restores_the_exact_path_branch_and_head() {
        let root = temp_repo("worktree-restore-main");
        std::fs::create_dir_all(&root).unwrap();
        init_repo_with_commit(&root, "README.md", "hello\n", "initial");
        let path = temp_repo("worktree-restore-feature");
        let branch = "feature/restore";
        let workspace_id = WorkspaceId::new();
        let created = worktree_add(
            &root,
            &path,
            &GitWorktreeCreateRequest {
                workspace_id: workspace_id.clone(),
                branch_name: branch.to_string(),
                base_ref: Some("HEAD".to_string()),
                name: None,
                worktree_path: None,
                target_workspace_id: None,
                target_branch: None,
            },
        )
        .unwrap();
        let expected_head = created.head.unwrap();
        worktree_remove(
            &root,
            &GitWorktreeDiscardRequest {
                workspace_id,
                worktree_path: path.to_string_lossy().into_owned(),
                force: false,
                delete_branch: false,
                expected_head: Some(expected_head.clone()),
                preflight_revision: None,
            },
        )
        .unwrap();
        assert!(!path.exists());
        let restored = worktree_restore(&root, &path, branch, &expected_head).unwrap();
        assert!(same_path_identity(&restored.path, &path));
        assert_eq!(restored.branch.as_deref(), Some(branch));
        assert_eq!(restored.head.as_deref(), Some(expected_head.as_str()));

        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(path);
    }

    #[test]
    fn same_path_identity_matches_canonical_aliases() {
        let root = temp_repo("path-alias");
        let child = root.join("child");
        std::fs::create_dir_all(&child).unwrap();
        let aliased = child.join("..");

        assert!(same_path_identity(&root, &aliased));

        let _ = std::fs::remove_dir_all(root);
    }

    fn temp_repo(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!("vibex-git-{label}-{}", temp_suffix()))
    }

    /// A short, collision-resistant directory suffix.
    ///
    /// Git for Windows enforces the 260 character `MAX_PATH` budget, and nested
    /// state such as
    /// `.git/worktrees/<name>/rebase-merge/git-rebase-todo.backup` adds well
    /// over a hundred characters on top of the worktree path. A full
    /// `request_<32 hex>` suffix spends a quarter of that budget on nothing,
    /// which pushed the rebase tests past the limit.
    fn temp_suffix() -> String {
        let request_id = vibex_core::RequestId::new();
        let request_id = request_id.as_str().to_string();
        let hex = request_id.rsplit('_').next().unwrap_or(&request_id);
        hex.chars().take(12).collect()
    }

    fn prepare_conflict(
        root: &Path,
        base: Option<&[u8]>,
        source: Option<&[u8]>,
        target: Option<&[u8]>,
    ) -> (String, String, String, String) {
        std::fs::create_dir_all(root).unwrap();
        init_test_repo(root);
        run_raw(root, &["config", "user.email", "vibex@example.invalid"]).unwrap();
        run_raw(root, &["config", "user.name", "Vibex Test"]).unwrap();
        std::fs::write(root.join("seed.txt"), b"seed\n").unwrap();
        if let Some(base) = base {
            std::fs::write(root.join("conflict.bin"), base).unwrap();
        }
        run_raw(root, &["add", "-A"]).unwrap();
        run_raw(root, &["commit", "-m", "base"]).unwrap();
        let target_branch = current_branch(root).unwrap().unwrap();
        let source_branch = format!("feature/{}", vibex_core::RequestId::new().as_str());
        run_raw(root, &["switch", "-c", &source_branch]).unwrap();
        match source {
            Some(content) => std::fs::write(root.join("conflict.bin"), content).unwrap(),
            None => {
                if root.join("conflict.bin").exists() {
                    std::fs::remove_file(root.join("conflict.bin")).unwrap();
                }
            }
        }
        run_raw(root, &["add", "-A"]).unwrap();
        run_raw(root, &["commit", "-m", "source"]).unwrap();
        let source_head = resolve_head(root).unwrap();
        run_raw(root, &["switch", &target_branch]).unwrap();
        match target {
            Some(content) => std::fs::write(root.join("conflict.bin"), content).unwrap(),
            None => {
                if root.join("conflict.bin").exists() {
                    std::fs::remove_file(root.join("conflict.bin")).unwrap();
                }
            }
        }
        run_raw(root, &["add", "-A"]).unwrap();
        run_raw(root, &["commit", "-m", "target"]).unwrap();
        let target_head = resolve_head(root).unwrap();
        (source_branch, source_head, target_branch, target_head)
    }

    /// Creates a test repository whose line endings do not depend on the
    /// machine-level `core.autocrlf` setting.
    ///
    /// Git for Windows defaults `core.autocrlf` to `true` system-wide, which
    /// makes every checkout of a text file produce CRLF. Tests here assert
    /// exact file bytes, so they have to pin the conversion off rather than
    /// inherit whatever the developer's machine happens to be configured with.
    fn init_test_repo(root: &Path) {
        run_raw(root, &["init"]).unwrap();
        run_raw(root, &["config", "core.autocrlf", "false"]).unwrap();
    }

    fn run_raw(root: &Path, args: &[&str]) -> std::io::Result<()> {
        let output = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .output()?;
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(())
    }

    fn commit_file_at(root: &Path, file: &str, content: &str, message: &str, unix_seconds: i64) {
        std::fs::write(root.join(file), content).unwrap();
        run_raw(root, &["add", file]).unwrap();
        let raw_date = format!("{unix_seconds} +0000");
        let output = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["commit", "-m", message])
            .env("GIT_AUTHOR_DATE", &raw_date)
            .env("GIT_COMMITTER_DATE", &raw_date)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn numbered_lines(count: usize) -> String {
        (1..=count).map(|line| format!("line {line}\n")).collect()
    }

    fn numbered_lines_edited(count: usize, edited: usize) -> String {
        (1..=count)
            .map(|line| {
                if line == edited {
                    format!("line {line} changed\n")
                } else {
                    format!("line {line}\n")
                }
            })
            .collect()
    }

    fn init_repo_with_commit(root: &Path, file: &str, content: &str, message: &str) {
        init_test_repo(root);
        run_raw(root, &["config", "user.email", "vibex@example.invalid"]).unwrap();
        run_raw(root, &["config", "user.name", "Vibex Test"]).unwrap();
        std::fs::write(root.join(file), content).unwrap();
        run_raw(root, &["add", file]).unwrap();
        run_raw(root, &["commit", "-m", message]).unwrap();
    }

    #[test]
    fn merge_rebase_and_stash_roundtrip() {
        let dir = temp_repo("merge-rebase-stash");
        std::fs::create_dir_all(&dir).unwrap();
        init_repo_with_commit(&dir, "note.txt", "base\n", "initial commit");
        let ws = WorkspaceId::new();

        // Stash push, list, pop
        std::fs::write(dir.join("note.txt"), "base\nwip\n").unwrap();
        let pushed = stash(
            ws.clone(),
            &dir,
            &GitStashRequest {
                workspace_id: ws.clone(),
                action: GitStashAction::Push,
                message: Some("save wip".to_string()),
                include_untracked: false,
                stash_ref: None,
                expected_oid: None,
                paths: Vec::new(),
                branch_name: None,
            },
        )
        .unwrap();
        assert_eq!(pushed.entries.len(), 1);
        assert!(pushed.entries[0].summary.contains("save wip"));
        assert!(pushed.entries[0].oid.is_some());

        let listed = stash(
            ws.clone(),
            &dir,
            &GitStashRequest {
                workspace_id: ws.clone(),
                action: GitStashAction::List,
                message: None,
                include_untracked: false,
                stash_ref: None,
                expected_oid: None,
                paths: Vec::new(),
                branch_name: None,
            },
        )
        .unwrap();
        assert_eq!(listed.entries.len(), 1);

        let popped = stash(
            ws.clone(),
            &dir,
            &GitStashRequest {
                workspace_id: ws.clone(),
                action: GitStashAction::Pop,
                message: None,
                include_untracked: false,
                stash_ref: Some("stash@{0}".to_string()),
                expected_oid: listed.entries[0].oid.clone(),
                paths: Vec::new(),
                branch_name: None,
            },
        )
        .unwrap();
        assert!(popped.entries.is_empty());
        assert!(!popped.conflicted);
        assert_eq!(
            std::fs::read_to_string(dir.join("note.txt")).unwrap(),
            "base\nwip\n"
        );

        // Discard unstaged changes back to clean base
        revert(
            ws.clone(),
            &dir,
            &GitStageRequest {
                workspace_id: ws.clone(),
                paths: vec!["note.txt".to_string()],
            },
        )
        .unwrap();

        // Branch create + commit + merge (clean)
        let default_branch = current_branch(&dir).unwrap().unwrap();
        branch_create(
            ws.clone(),
            &dir,
            &GitBranchCreateRequest {
                workspace_id: ws.clone(),
                name: "feat/add-file".to_string(),
                base_ref: None,
                checkout: true,
            },
        )
        .unwrap();
        std::fs::write(dir.join("extra.txt"), "hello\n").unwrap();
        stage(
            ws.clone(),
            &dir,
            &GitStageRequest {
                workspace_id: ws.clone(),
                paths: vec!["extra.txt".to_string()],
            },
        )
        .unwrap();
        commit(
            ws.clone(),
            &dir,
            &GitCommitRequest {
                workspace_id: ws.clone(),
                message: "add extra".to_string(),
                paths: vec![],
                amend: false,
                push_after: false,
            },
        )
        .unwrap();
        branch_checkout(
            ws.clone(),
            &dir,
            &GitBranchCheckoutRequest {
                workspace_id: ws.clone(),
                name: default_branch.clone(),
            },
        )
        .unwrap();
        let merged = merge(
            ws.clone(),
            &dir,
            &GitMergeRequest {
                workspace_id: ws.clone(),
                action: GitMergeAction::Merge,
                source_ref: Some("feat/add-file".to_string()),
                no_ff: true,
                squash: false,
                message: Some("merge feat/add-file".to_string()),
            },
        )
        .unwrap();
        assert!(!merged.conflicted);
        assert!(dir.join("extra.txt").exists());

        // Rebase a diverged branch cleanly onto default_branch
        branch_create(
            ws.clone(),
            &dir,
            &GitBranchCreateRequest {
                workspace_id: ws.clone(),
                name: "feat/rebase".to_string(),
                base_ref: Some("HEAD~1".to_string()),
                checkout: true,
            },
        )
        .unwrap();
        std::fs::write(dir.join("rebased.txt"), "ok\n").unwrap();
        run_raw(&dir, &["add", "rebased.txt"]).unwrap();
        run_raw(&dir, &["commit", "-m", "branch commit"]).unwrap();
        let rebased = rebase(
            ws.clone(),
            &dir,
            &GitRebaseRequest {
                workspace_id: ws.clone(),
                action: GitRebaseAction::Rebase,
                onto_ref: Some(default_branch),
            },
        )
        .unwrap();
        assert!(!rebased.conflicted);
        assert!(dir.join("extra.txt").exists());
        assert!(dir.join("rebased.txt").exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn current_branch_fast_handles_regular_repo_worktrees_detached_and_missing() {
        let base = temp_repo("current-branch-fast");
        std::fs::create_dir_all(&base).unwrap();

        // 1. Regular Git repository (.git/HEAD)
        let regular_repo = base.join("regular");
        std::fs::create_dir_all(regular_repo.join(".git")).unwrap();
        std::fs::write(
            regular_repo.join(".git").join("HEAD"),
            "ref: refs/heads/perf/fast-branch\n",
        )
        .unwrap();
        assert_eq!(
            current_branch_fast(&regular_repo).as_deref(),
            Some("perf/fast-branch")
        );

        // 2. Linked worktree with absolute gitdir (including CRLF and trailing spaces)
        let abs_gitdir = base
            .join("main-repo")
            .join(".git")
            .join("worktrees")
            .join("wt-abs");
        std::fs::create_dir_all(&abs_gitdir).unwrap();
        std::fs::write(
            abs_gitdir.join("HEAD"),
            "ref: refs/heads/bot/nova/pr-42 \r\n",
        )
        .unwrap();
        let wt_abs = base.join("wt-abs");
        std::fs::create_dir_all(&wt_abs).unwrap();
        std::fs::write(
            wt_abs.join(".git"),
            format!("  gitdir: {}  \r\n", abs_gitdir.display()),
        )
        .unwrap();
        assert_eq!(
            current_branch_fast(&wt_abs).as_deref(),
            Some("bot/nova/pr-42")
        );

        // 3. Linked worktree with relative gitdir
        let rel_gitdir = base
            .join("main-repo")
            .join(".git")
            .join("worktrees")
            .join("wt-rel");
        std::fs::create_dir_all(&rel_gitdir).unwrap();
        std::fs::write(
            rel_gitdir.join("HEAD"),
            "ref: refs/heads/feat/rel-worktree\n",
        )
        .unwrap();
        let wt_rel = base.join("worktrees").join("wt-rel");
        std::fs::create_dir_all(&wt_rel).unwrap();
        std::fs::write(
            wt_rel.join(".git"),
            "gitdir: ../../main-repo/.git/worktrees/wt-rel\n",
        )
        .unwrap();
        assert_eq!(
            current_branch_fast(&wt_rel).as_deref(),
            Some("feat/rel-worktree")
        );

        // 3b. Nested subdirectories inside regular repo & linked worktree
        let regular_sub = regular_repo.join("crates").join("deep").join("src");
        std::fs::create_dir_all(&regular_sub).unwrap();
        assert_eq!(
            current_branch_fast(&regular_sub).as_deref(),
            Some("perf/fast-branch")
        );
        let wt_rel_sub = wt_rel.join("apps").join("desktop");
        std::fs::create_dir_all(&wt_rel_sub).unwrap();
        assert_eq!(
            current_branch_fast(&wt_rel_sub).as_deref(),
            Some("feat/rel-worktree")
        );
        // Non-existent subdirectory inside a valid repo must still return None.
        assert_eq!(current_branch_fast(regular_repo.join("missing-dir")), None);

        // 4. Detached HEAD (raw commit SHA)
        let detached_repo = base.join("detached");
        std::fs::create_dir_all(detached_repo.join(".git")).unwrap();
        std::fs::write(
            detached_repo.join(".git").join("HEAD"),
            "392447f0a1b2c3d4e5f60718293a4b5c6d7e8f90\n",
        )
        .unwrap();
        assert_eq!(current_branch_fast(&detached_repo), None);

        // 5. Non-Git directory and missing directory
        let non_git = base.join("not-a-repo");
        std::fs::create_dir_all(&non_git).unwrap();
        assert_eq!(current_branch_fast(&non_git), None);
        assert_eq!(current_branch_fast(base.join("does-not-exist")), None);

        // 6. Malformed .git file (missing gitdir prefix / empty gitdir),
        //    including nested inside a valid outer repo so it must not leak.
        let malformed = regular_repo.join("malformed");
        std::fs::create_dir_all(&malformed).unwrap();
        std::fs::write(malformed.join(".git"), "not-a-gitdir-pointer\n").unwrap();
        assert_eq!(current_branch_fast(&malformed), None);
        std::fs::write(malformed.join(".git"), "gitdir:   \n").unwrap();
        assert_eq!(current_branch_fast(&malformed), None);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn stash_paths_detail_oid_guard_conflict_branch_and_clear() {
        let dir = temp_repo("stash-full-workflow");
        std::fs::create_dir_all(&dir).unwrap();
        init_repo_with_commit(&dir, "a.txt", "line1\n", "initial");
        std::fs::write(dir.join("b.txt"), "b-base\n").unwrap();
        run_raw(&dir, &["add", "b.txt"]).unwrap();
        run_raw(&dir, &["commit", "-m", "add b"]).unwrap();
        let ws = WorkspaceId::new();

        // Modify both a.txt and b.txt plus an untracked file; stash only a.txt + c.txt.
        std::fs::write(dir.join("a.txt"), "line1\na-wip\n").unwrap();
        std::fs::write(dir.join("b.txt"), "b-base\nb-keep\n").unwrap();
        std::fs::write(dir.join("c.txt"), "new-untracked\n").unwrap();

        let pushed = stash(
            ws.clone(),
            &dir,
            &GitStashRequest {
                workspace_id: ws.clone(),
                action: GitStashAction::Push,
                message: Some("partial stash".to_string()),
                include_untracked: true,
                stash_ref: None,
                expected_oid: None,
                paths: vec!["a.txt".to_string(), "c.txt".to_string()],
                branch_name: None,
            },
        )
        .unwrap();
        assert_eq!(pushed.entries.len(), 1);
        let first_oid = pushed.entries[0].oid.clone().expect("stash oid");
        // b.txt remained dirty in the working tree; a.txt & c.txt were stashed.
        assert_eq!(
            std::fs::read_to_string(dir.join("a.txt")).unwrap(),
            "line1\n"
        );
        assert!(!dir.join("c.txt").exists());
        assert_eq!(
            std::fs::read_to_string(dir.join("b.txt")).unwrap(),
            "b-base\nb-keep\n"
        );

        // Stash detail includes both tracked and untracked files plus patch.
        let detail = stash_detail(
            &dir,
            &GitStashDetailRequest {
                workspace_id: ws.clone(),
                stash_ref: "stash@{0}".to_string(),
                expected_oid: Some(first_oid.clone()),
                include_patch: true,
            },
        )
        .unwrap();
        assert_eq!(detail.entry.oid.as_deref(), Some(first_oid.as_str()));
        assert!(detail.files.iter().any(|f| f.path == "a.txt"));
        assert!(detail.files.iter().any(|f| f.path == "c.txt"));
        let patch = detail.patch.as_deref().unwrap_or_default();
        assert!(patch.contains("a-wip"));
        assert!(patch.contains("new-untracked"));

        // Push a second stash so stash@{0} shifts; using old OID against stash@{0} must fail.
        let pushed_second = stash(
            ws.clone(),
            &dir,
            &GitStashRequest {
                workspace_id: ws.clone(),
                action: GitStashAction::Push,
                message: Some("second stash".to_string()),
                include_untracked: false,
                stash_ref: None,
                expected_oid: None,
                paths: Vec::new(),
                branch_name: None,
            },
        )
        .unwrap();
        assert_eq!(pushed_second.entries.len(), 2);

        let mismatch_err = stash(
            ws.clone(),
            &dir,
            &GitStashRequest {
                workspace_id: ws.clone(),
                action: GitStashAction::Drop,
                message: None,
                include_untracked: false,
                stash_ref: Some("stash@{0}".to_string()),
                expected_oid: Some(first_oid.clone()),
                paths: Vec::new(),
                branch_name: None,
            },
        )
        .unwrap_err();
        assert_eq!(mismatch_err.code, "git_stash_oid_mismatch");

        // Create branch from stash@{0} (second stash).
        let second_oid = pushed_second.entries[0].oid.clone();
        let branched = stash(
            ws.clone(),
            &dir,
            &GitStashRequest {
                workspace_id: ws.clone(),
                action: GitStashAction::Branch,
                message: None,
                include_untracked: false,
                stash_ref: Some("stash@{0}".to_string()),
                expected_oid: second_oid,
                paths: Vec::new(),
                branch_name: Some("feat/from-stash".to_string()),
            },
        )
        .unwrap();
        assert_eq!(branched.entries.len(), 1);
        assert_eq!(
            branched
                .status_after
                .as_ref()
                .and_then(|s| s.branch.as_deref()),
            Some("feat/from-stash")
        );
        // Commit b.txt change cleanly, then make a conflicting commit on a.txt.
        run_raw(&dir, &["add", "b.txt"]).unwrap();
        run_raw(&dir, &["commit", "-m", "commit b"]).unwrap();
        std::fs::write(dir.join("a.txt"), "line1\na-conflict\n").unwrap();
        run_raw(&dir, &["add", "a.txt"]).unwrap();
        run_raw(&dir, &["commit", "-m", "conflict a"]).unwrap();

        // Popping stash@{0} (a-wip) must report conflicted=true and preserve the stash entry.
        let popped_conflict = stash(
            ws.clone(),
            &dir,
            &GitStashRequest {
                workspace_id: ws.clone(),
                action: GitStashAction::Pop,
                message: None,
                include_untracked: false,
                stash_ref: Some("stash@{0}".to_string()),
                expected_oid: Some(first_oid),
                paths: Vec::new(),
                branch_name: None,
            },
        )
        .unwrap();
        assert!(popped_conflict.conflicted);
        assert!(!popped_conflict.conflicts.is_empty());
        assert_eq!(popped_conflict.entries.len(), 1);

        // Clear all stashes.
        let cleared = stash(
            ws.clone(),
            &dir,
            &GitStashRequest {
                workspace_id: ws.clone(),
                action: GitStashAction::Clear,
                message: None,
                include_untracked: false,
                stash_ref: None,
                expected_oid: None,
                paths: Vec::new(),
                branch_name: None,
            },
        )
        .unwrap();
        assert!(cleared.entries.is_empty());

        // Untracked-only file without include_untracked must report git_stash_nothing_to_save.
        run_raw(&dir, &["reset", "--hard", "HEAD"]).unwrap();
        let _ = std::fs::remove_file(dir.join("c.txt"));
        std::fs::write(dir.join("only_untracked.txt"), "brand new\n").unwrap();
        let nothing_err = stash(
            ws.clone(),
            &dir,
            &GitStashRequest {
                workspace_id: ws.clone(),
                action: GitStashAction::Push,
                message: Some("should fail without -u".to_string()),
                include_untracked: false,
                stash_ref: None,
                expected_oid: None,
                paths: Vec::new(),
                branch_name: None,
            },
        )
        .unwrap_err();
        assert_eq!(nothing_err.code, "git_stash_nothing_to_save");

        // With include_untracked, untracked-only stash succeeds and stash_detail inspects it.
        let untracked_pushed = stash(
            ws.clone(),
            &dir,
            &GitStashRequest {
                workspace_id: ws.clone(),
                action: GitStashAction::Push,
                message: Some("only untracked".to_string()),
                include_untracked: true,
                stash_ref: None,
                expected_oid: None,
                paths: vec!["only_untracked.txt".to_string()],
                branch_name: None,
            },
        )
        .unwrap();
        assert_eq!(untracked_pushed.entries.len(), 1);
        let untracked_detail = stash_detail(
            &dir,
            &GitStashDetailRequest {
                workspace_id: ws,
                stash_ref: "stash@{0}".to_string(),
                expected_oid: untracked_pushed.entries[0].oid.clone(),
                include_patch: true,
            },
        )
        .unwrap();
        assert_eq!(untracked_detail.files.len(), 1);
        assert_eq!(untracked_detail.files[0].path, "only_untracked.txt");
        assert!(
            untracked_detail
                .patch
                .as_deref()
                .unwrap_or_default()
                .contains("brand new")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_patch_stages_unstages_and_reverts_individual_hunks() {
        let dir = temp_repo("apply-patch-hunks");
        std::fs::create_dir_all(&dir).unwrap();
        let mut initial = String::new();
        for i in 1..=20 {
            initial.push_str(&format!("line {i}\n"));
        }
        init_repo_with_commit(&dir, "notes.txt", &initial, "initial");

        let modified = initial
            .replace("line 2\n", "line 2 edited\n")
            .replace("line 19\n", "line 19 edited\n");
        std::fs::write(dir.join("notes.txt"), &modified).unwrap();

        let ws = WorkspaceId::new();
        let full = diff(
            &dir,
            &GitDiffRequest {
                workspace_id: ws.clone(),
                path: "notes.txt".into(),
                staged: false,
            },
        )
        .unwrap();
        let hunks: Vec<&str> = full.diff.split("\n@@ ").collect();
        assert_eq!(hunks.len(), 3, "expected 2 hunks in diff: {}", full.diff);
        let header = hunks[0];
        let hunk1_patch = format!("{header}\n@@ {}\n", hunks[1]);
        let hunk2_patch = format!("{header}\n@@ {}", hunks[2]);

        // 1. Stage only hunk 1.
        let after_stage = apply_patch(
            ws.clone(),
            &dir,
            &GitApplyPatchRequest {
                workspace_id: ws.clone(),
                path: "notes.txt".into(),
                patch: hunk1_patch.clone(),
                mode: GitApplyPatchMode::Stage,
            },
        )
        .unwrap();
        assert_eq!(after_stage.staged_count, 1);
        assert_eq!(after_stage.unstaged_count, 1);
        let staged_diff = diff(
            &dir,
            &GitDiffRequest {
                workspace_id: ws.clone(),
                path: "notes.txt".into(),
                staged: true,
            },
        )
        .unwrap();
        assert!(staged_diff.diff.contains("line 2 edited"));
        assert!(!staged_diff.diff.contains("line 19 edited"));

        // 2. Unstage hunk 1 -> index clean again.
        let after_unstage = apply_patch(
            ws.clone(),
            &dir,
            &GitApplyPatchRequest {
                workspace_id: ws.clone(),
                path: "notes.txt".into(),
                patch: hunk1_patch,
                mode: GitApplyPatchMode::Unstage,
            },
        )
        .unwrap();
        assert_eq!(after_unstage.staged_count, 0);
        assert_eq!(after_unstage.unstaged_count, 1);

        // 3. Revert only hunk 2 -> working tree keeps hunk 1 and restores line 19.
        let _ = apply_patch(
            ws.clone(),
            &dir,
            &GitApplyPatchRequest {
                workspace_id: ws,
                path: "notes.txt".into(),
                patch: hunk2_patch,
                mode: GitApplyPatchMode::Revert,
            },
        )
        .unwrap();
        let final_content = std::fs::read_to_string(dir.join("notes.txt")).unwrap();
        assert!(final_content.contains("line 2 edited\n"));
        assert!(final_content.contains("line 19\n"));
        assert!(!final_content.contains("line 19 edited\n"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn git_command_sets_terminal_prompt_zero_and_read_command_sets_optional_locks_zero() {
        let base_envs: HashMap<String, String> = git_command()
            .get_envs()
            .filter_map(|(k, v)| {
                Some((
                    k.to_string_lossy().into_owned(),
                    v?.to_string_lossy().into_owned(),
                ))
            })
            .collect();
        assert_eq!(
            base_envs.get("GIT_TERMINAL_PROMPT").map(String::as_str),
            Some("0")
        );
        assert_eq!(
            base_envs.get("GCM_INTERACTIVE").map(String::as_str),
            Some("never")
        );
        assert!(!base_envs.contains_key("GIT_OPTIONAL_LOCKS"));

        let read_envs: HashMap<String, String> = git_read_command()
            .get_envs()
            .filter_map(|(k, v)| {
                Some((
                    k.to_string_lossy().into_owned(),
                    v?.to_string_lossy().into_owned(),
                ))
            })
            .collect();
        assert_eq!(
            read_envs.get("GIT_TERMINAL_PROMPT").map(String::as_str),
            Some("0")
        );
        assert_eq!(
            read_envs.get("GCM_INTERACTIVE").map(String::as_str),
            Some("never")
        );
        assert_eq!(
            read_envs.get("GIT_OPTIONAL_LOCKS").map(String::as_str),
            Some("0")
        );
    }

    #[test]
    fn diff_huge_untracked_and_tracked_files_caps_stdout_memory_and_truncates() {
        let dir = temp_repo("huge-bounded-diff");
        std::fs::create_dir_all(&dir).unwrap();
        init_repo_with_commit(&dir, "tracked.txt", "seed\n", "initial");

        // > 3 MiB (> 6x MAX_DIFF_BYTES) of line-oriented text.
        let line = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcde\n";
        let payload = line.repeat(50 * 1024);
        assert!(payload.len() > 3 * 1024 * 1024);

        // 1. Untracked file: bounded streaming helper must cap raw bytes read
        //    to DIFF_STREAM_CEILING_BYTES and mark capped == true.
        std::fs::write(dir.join("huge_untracked.txt"), &payload).unwrap();
        let (raw_untracked, capped) =
            run_git_no_index_for_untracked(&dir, "huge_untracked.txt").unwrap();
        assert!(capped, "huge untracked diff should hit stream byte cap");
        assert!(
            raw_untracked.len() <= DIFF_STREAM_CEILING_BYTES,
            "raw untracked diff exceeded stream ceiling: {} > {}",
            raw_untracked.len(),
            DIFF_STREAM_CEILING_BYTES
        );

        let ws = WorkspaceId::new();
        let untracked_diff = diff(
            &dir,
            &GitDiffRequest {
                workspace_id: ws.clone(),
                path: "huge_untracked.txt".into(),
                staged: false,
            },
        )
        .unwrap();
        assert!(untracked_diff.truncated);
        assert!(untracked_diff.diff.len() <= MAX_DIFF_BYTES);
        assert!(untracked_diff.diff.starts_with("diff --git"));

        // 2. Tracked unstaged + staged huge file diffs must also bound memory
        //    and report truncated == true.
        std::fs::write(dir.join("tracked.txt"), &payload).unwrap();
        let unstaged_diff = diff(
            &dir,
            &GitDiffRequest {
                workspace_id: ws.clone(),
                path: "tracked.txt".into(),
                staged: false,
            },
        )
        .unwrap();
        assert!(unstaged_diff.truncated);
        assert!(unstaged_diff.diff.len() <= MAX_DIFF_BYTES);

        run_raw(&dir, &["add", "tracked.txt"]).unwrap();
        let staged_diff = diff(
            &dir,
            &GitDiffRequest {
                workspace_id: ws,
                path: "tracked.txt".into(),
                staged: true,
            },
        )
        .unwrap();
        assert!(staged_diff.truncated);
        assert!(staged_diff.diff.len() <= MAX_DIFF_BYTES);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn diff_non_utf8_tracked_and_untracked_files_decodes_lossily() {
        let dir = temp_repo("non-utf8-diff");
        std::fs::create_dir_all(&dir).unwrap();
        init_repo_with_commit(&dir, "legacy.txt", "before\n", "initial");

        // GBK bytes for "中文" (\xd6\xd0\xce\xc4) plus invalid UTF-8 bytes (\xff\xfe),
        // without NUL bytes so git treats the file as text rather than binary.
        let non_utf8_bytes: &[u8] = b"header\nlegacy \xd6\xd0\xce\xc4 \xff\xfe tail\n";
        let ws = WorkspaceId::new();

        // 1. Untracked non-UTF-8 file.
        std::fs::write(dir.join("untracked_gbk.txt"), non_utf8_bytes).unwrap();
        let untracked = diff(
            &dir,
            &GitDiffRequest {
                workspace_id: ws.clone(),
                path: "untracked_gbk.txt".into(),
                staged: false,
            },
        )
        .unwrap();
        assert!(untracked.diff.contains("header"));
        assert!(untracked.diff.contains("tail"));
        assert!(untracked.diff.contains('\u{FFFD}'));

        // 2. Tracked unstaged non-UTF-8 modification.
        std::fs::write(dir.join("legacy.txt"), non_utf8_bytes).unwrap();
        let unstaged = diff(
            &dir,
            &GitDiffRequest {
                workspace_id: ws.clone(),
                path: "legacy.txt".into(),
                staged: false,
            },
        )
        .unwrap();
        assert!(unstaged.diff.contains("tail"));
        assert!(unstaged.diff.contains('\u{FFFD}'));

        // 3. Staged non-UTF-8 modification.
        run_raw(&dir, &["add", "legacy.txt"]).unwrap();
        let staged = diff(
            &dir,
            &GitDiffRequest {
                workspace_id: ws.clone(),
                path: "legacy.txt".into(),
                staged: true,
            },
        )
        .unwrap();
        assert!(staged.diff.contains("tail"));
        assert!(staged.diff.contains('\u{FFFD}'));

        // 4. Commit detail patch on a commit containing non-UTF-8 content.
        run_raw(&dir, &["commit", "-m", "commit non-utf8"]).unwrap();
        let head = run_git(&dir, &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_string();
        let detail = commit_detail(
            &dir,
            &GitCommitDetailRequest {
                workspace_id: ws,
                commit_hash: head,
                include_patch: true,
            },
        )
        .unwrap();
        let patch = detail.patch.as_deref().unwrap_or_default();
        assert!(patch.contains("tail"));
        assert!(patch.contains('\u{FFFD}'));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn concurrent_read_only_git_status_does_not_contend_on_or_leave_index_lock() {
        let dir = temp_repo("optional-locks");
        std::fs::create_dir_all(&dir).unwrap();
        init_repo_with_commit(&dir, "a.txt", "one\n", "initial");
        std::fs::write(dir.join("a.txt"), "two\n").unwrap();

        let index_lock = dir.join(".git").join("index.lock");

        // 1. Even while a concurrent mutation holds `.git/index.lock`, parallel
        //    read-only `git_status` calls must succeed because GIT_OPTIONAL_LOCKS=0.
        std::fs::write(&index_lock, b"held-by-concurrent-commit").unwrap();
        let handles: Vec<_> = (0..4)
            .map(|_| {
                let repo = dir.clone();
                std::thread::spawn(move || git_status(&repo))
            })
            .collect();
        for handle in handles {
            let summary = handle
                .join()
                .unwrap()
                .expect("read-only git_status should succeed even while .git/index.lock is held");
            assert!(summary.dirty);
            assert_eq!(summary.unstaged_count, 1);
        }

        // 2. When no lock is held, concurrent `git_status` calls must succeed
        //    and leave no `.git/index.lock` behind.
        std::fs::remove_file(&index_lock).unwrap();
        let handles: Vec<_> = (0..4)
            .map(|_| {
                let repo = dir.clone();
                std::thread::spawn(move || git_status(&repo))
            })
            .collect();
        for handle in handles {
            let summary = handle.join().unwrap().unwrap();
            assert!(summary.dirty);
        }
        assert!(
            !index_lock.exists(),
            "read-only git_status must not leave .git/index.lock behind"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn read_command_timeout_kills_hung_subprocess() {
        let mut command = Command::new("sleep");
        command.arg("10");
        let start = Instant::now();
        let err = run_command_with_timeout_and_cap(&mut command, None, Duration::from_millis(50))
            .err()
            .expect("hung subprocess should time out");
        assert_eq!(err.code, "git_command_timed_out");
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "timeout should terminate promptly, took {:?}",
            start.elapsed()
        );
    }

    #[test]
    fn host_shell_env_lock_recovers_after_poison() {
        struct RestoreGuard;
        impl Drop for RestoreGuard {
            fn drop(&mut self) {
                set_host_shell_env(Vec::new(), BTreeMap::new());
                host_shell_env_lock().clear_poison();
            }
        }

        let _restore = RestoreGuard;
        let _ = std::thread::spawn(|| {
            let _guard = host_shell_env_lock()
                .write()
                .unwrap_or_else(|e| e.into_inner());
            panic!("intentional poison for RwLock recovery test");
        })
        .join();
        assert!(host_shell_env_lock().is_poisoned());

        let mut vars = BTreeMap::new();
        vars.insert(
            "VIBEX_GIT_POISON_TEST".to_string(),
            "recovered_ok".to_string(),
        );
        set_host_shell_env(Vec::new(), vars);

        let envs: HashMap<String, String> = git_command()
            .get_envs()
            .filter_map(|(k, v)| {
                Some((
                    k.to_string_lossy().into_owned(),
                    v?.to_string_lossy().into_owned(),
                ))
            })
            .collect();
        assert_eq!(
            envs.get("VIBEX_GIT_POISON_TEST").map(String::as_str),
            Some("recovered_ok")
        );
        assert_eq!(
            envs.get("GIT_TERMINAL_PROMPT").map(String::as_str),
            Some("0")
        );
    }

    #[test]
    fn git_command_closes_stdin_and_read_probes_bound_stdout_cap() {
        // `git hash-object --stdin` exits immediately with the empty-blob SHA
        // only because `git_command()` wires `Stdio::null()`.
        let output = git_command()
            .args(["hash-object", "--stdin"])
            .output()
            .expect("git hash-object --stdin should run without blocking");
        assert!(output.status.success());
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).trim(),
            "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391"
        );

        assert_eq!(MAX_GIT_READ_STDOUT_BYTES, 16 * 1024 * 1024);

        #[cfg(unix)]
        {
            let mut noisy = Command::new("/bin/sh");
            noisy.args([
                "-c",
                "dd if=/dev/zero bs=1024 count=32 2>/dev/null | tr '\\0' 'a'",
            ]);
            let bounded =
                run_command_with_timeout_and_cap(&mut noisy, Some(1024), Duration::from_secs(5))
                    .expect("capped read should return BoundedCommandOutput");
            assert!(bounded.stdout_capped);
            assert_eq!(bounded.stdout.len(), 1024);
            let err = ensure_git_stdout_within_cap(&bounded).unwrap_err();
            assert_eq!(err.code, "git_output_too_large");
        }
    }

    #[test]
    fn conflict_path_is_binary_probes_at_most_8kib_and_rejects_symlinks() {
        let dir = temp_repo("conflict-binary-probe");
        std::fs::create_dir_all(&dir).unwrap();

        // A 1 GiB sparse file whose first 8 KiB are ASCII text followed by NUL
        // holes beyond 8 KiB must return `false` without slurping the file.
        let huge_text_prefix = dir.join("huge-text-prefix.bin");
        let mut file = File::create(&huge_text_prefix).unwrap();
        file.write_all(&vec![b'a'; MAX_CONFLICT_BINARY_PROBE_BYTES])
            .unwrap();
        file.set_len(1024 * 1024 * 1024).unwrap();
        drop(file);
        assert!(
            !conflict_path_is_binary(&dir, "huge-text-prefix.bin"),
            "NUL bytes beyond the first 8 KiB must not be read"
        );

        // A 1 GiB sparse file with a NUL byte inside the first 8 KiB returns `true`.
        let huge_binary_prefix = dir.join("huge-binary-prefix.bin");
        let mut file = File::create(&huge_binary_prefix).unwrap();
        file.write_all(b"abc\0def").unwrap();
        file.set_len(1024 * 1024 * 1024).unwrap();
        drop(file);
        assert!(conflict_path_is_binary(&dir, "huge-binary-prefix.bin"));

        // Directory returns `false`.
        std::fs::create_dir(dir.join("subdir")).unwrap();
        assert!(!conflict_path_is_binary(&dir, "subdir"));

        // Symlink to a binary file is rejected.
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let real_bin = dir.join("real.bin");
            std::fs::write(&real_bin, b"\0\x01\x02").unwrap();
            let link = dir.join("link.bin");
            symlink(&real_bin, &link).unwrap();
            assert!(
                !conflict_path_is_binary(&dir, "link.bin"),
                "conflict_path_is_binary must not follow symlinks"
            );
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn count_untracked_file_lines_and_git_metadata_readers_reject_symlinks_and_oversized_files() {
        let dir = temp_repo("bounded-git-readers");
        std::fs::create_dir_all(&dir).unwrap();

        // Regular UTF-8 file counts lines.
        let ok = dir.join("ok.txt");
        std::fs::write(&ok, "one\ntwo\nthree\n").unwrap();
        assert_eq!(count_untracked_file_lines(&dir, "ok.txt"), 3);

        // Oversized (> MAX_DIFF_BYTES) regular file returns 0 without slurping.
        let huge = dir.join("huge.txt");
        let file = File::create(&huge).unwrap();
        file.set_len((MAX_DIFF_BYTES as u64) + 1).unwrap();
        drop(file);
        assert_eq!(count_untracked_file_lines(&dir, "huge.txt"), 0);

        // Symlink to regular UTF-8 file returns 0.
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let link = dir.join("link.txt");
            symlink(&ok, &link).unwrap();
            assert_eq!(
                count_untracked_file_lines(&dir, "link.txt"),
                0,
                "count_untracked_file_lines must reject symlinks"
            );
        }

        // `current_branch_fast` rejects oversized or symlinked HEAD files.
        let oversized_repo = dir.join("oversized-head");
        std::fs::create_dir_all(oversized_repo.join(".git")).unwrap();
        let mut oversized_head = String::from("ref: refs/heads/main\n");
        oversized_head.push_str(&"x".repeat(MAX_GIT_METADATA_FILE_BYTES + 1));
        std::fs::write(oversized_repo.join(".git").join("HEAD"), oversized_head).unwrap();
        assert_eq!(current_branch_fast(&oversized_repo), None);

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let symlink_repo = dir.join("symlink-head");
            std::fs::create_dir_all(symlink_repo.join(".git")).unwrap();
            let external_head = dir.join("external-HEAD");
            std::fs::write(&external_head, "ref: refs/heads/main\n").unwrap();
            symlink(&external_head, symlink_repo.join(".git").join("HEAD")).unwrap();
            assert_eq!(
                current_branch_fast(&symlink_repo),
                None,
                "current_branch_fast must reject symlinked HEAD"
            );
        }

        // `rebase_state_value` returns Ok(None) on missing files, Ok(Some) on
        // regular files, and Err on oversized or symlinked rebase metadata.
        let rebase_repo = temp_repo("rebase-state-bounded");
        std::fs::create_dir_all(&rebase_repo).unwrap();
        init_test_repo(&rebase_repo);
        assert_eq!(rebase_state_value(&rebase_repo, "orig-head").unwrap(), None);
        let rebase_merge = rebase_repo.join(".git").join("rebase-merge");
        std::fs::create_dir_all(&rebase_merge).unwrap();
        std::fs::write(rebase_merge.join("orig-head"), "abc123\n").unwrap();
        assert_eq!(
            rebase_state_value(&rebase_repo, "orig-head")
                .unwrap()
                .as_deref(),
            Some("abc123")
        );
        let huge_onto = File::create(rebase_merge.join("onto")).unwrap();
        huge_onto
            .set_len((MAX_GIT_METADATA_FILE_BYTES as u64) + 1)
            .unwrap();
        drop(huge_onto);
        assert_eq!(
            rebase_state_value(&rebase_repo, "onto").unwrap_err().code,
            "worktree_rebase_state_read_failed"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let external = dir.join("external-head-name");
            std::fs::write(&external, "refs/heads/main\n").unwrap();
            symlink(&external, rebase_merge.join("head-name")).unwrap();
            assert_eq!(
                rebase_state_value(&rebase_repo, "head-name")
                    .unwrap_err()
                    .code,
                "worktree_rebase_state_read_failed"
            );
        }

        let _ = std::fs::remove_dir_all(&rebase_repo);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bounded_mutation_runner_enforces_timeout_and_stdout_cap() {
        assert_eq!(GIT_MUTATION_TIMEOUT, Duration::from_secs(60));
        assert_eq!(GIT_REMOTE_TIMEOUT, Duration::from_secs(120));

        let dir = temp_repo("bounded-mutation-runner");
        std::fs::create_dir_all(&dir).unwrap();
        init_repo_with_commit(&dir, "note.txt", "seed\n", "initial");

        let non_interactive = run_git_non_interactive(&dir, &["status".into(), "--short".into()])
            .expect("non-interactive bounded helper should succeed");
        assert!(non_interactive.status.success());

        #[cfg(unix)]
        {
            let mut hung = Command::new("sleep");
            hung.arg("10");
            let started = Instant::now();
            let timeout_err =
                run_bounded_command_output(&mut hung, 1024, Duration::from_millis(50))
                    .expect_err("hung child should time out");
            assert_eq!(timeout_err.code, "git_command_timed_out");
            assert!(
                started.elapsed() < Duration::from_secs(3),
                "hung child should be killed promptly, took {:?}",
                started.elapsed()
            );

            let mut noisy = Command::new("/bin/sh");
            noisy.args([
                "-c",
                "dd if=/dev/zero bs=1024 count=32 2>/dev/null | tr '\\0' 'a'",
            ]);
            let cap_err = run_bounded_command_output(&mut noisy, 1024, Duration::from_secs(5))
                .expect_err("oversized stdout should be rejected");
            assert_eq!(cap_err.code, "git_output_too_large");
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}
