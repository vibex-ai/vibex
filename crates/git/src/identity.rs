use std::borrow::Cow;
use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};
#[cfg(test)]
use std::process::Command;

use vibex_core::{
    GitPathIdentity, GitProjectEligibility, GitProjectEligibilityState, GitProjectIneligibleReason,
    GitRepositoryIdentity, ProjectId, VibexError, VibexResult,
};

const MAX_SELECTABLE_BASE_REFS: usize = 256;

pub fn canonical_path_identity(path: impl AsRef<Path>) -> GitPathIdentity {
    canonical_path_identity_from_text(&path.as_ref().to_string_lossy())
}

pub fn same_path_identity(left: impl AsRef<Path>, right: impl AsRef<Path>) -> bool {
    let left = canonical_path_identity(left);
    let right = canonical_path_identity(right);
    left.comparison_key == right.comparison_key
}

pub fn repository_identity(repo_path: impl AsRef<Path>) -> VibexResult<GitRepositoryIdentity> {
    let (repository_root, common_dir) = repository_root_and_common_dir(repo_path.as_ref())?;
    Ok(build_repository_identity(repository_root, common_dir))
}

fn build_repository_identity(
    repository_root: PathBuf,
    common_dir: PathBuf,
) -> GitRepositoryIdentity {
    let repository_root = canonical_path_identity(repository_root);
    let git_common_dir = canonical_path_identity(common_dir);
    GitRepositoryIdentity {
        comparison_key: format!("git-common:{}", git_common_dir.comparison_key),
        repository_root,
        git_common_dir,
    }
}

fn repository_identity_verified_worktree(repo_path: &Path) -> VibexResult<GitRepositoryIdentity> {
    let (repository_root, common_dir) = repository_root_and_common_dir_verified(repo_path)?;
    Ok(build_repository_identity(repository_root, common_dir))
}

/// Resolves the on-disk path of the repository's common Git directory
/// (`rev-parse --git-common-dir`).
///
/// [`repository_identity`] reports the same directory, but as a *comparison*
/// value: it is lower-cased and separator-folded, so it is not a path that
/// filesystem calls are guaranteed to accept. Code that has to `open`,
/// `create`, or `remove` a file inside the Git directory must use this instead.
pub fn repository_common_dir(repo_path: impl AsRef<Path>) -> VibexResult<PathBuf> {
    let (_, common_dir) = repository_root_and_common_dir(repo_path.as_ref())?;
    // Canonicalizing keeps callers on one shared file when the same checkout is
    // reached through a symlink, an 8.3 short name, or a different case.
    Ok(std::fs::canonicalize(&common_dir).unwrap_or(common_dir))
}

fn repository_root_and_common_dir(repo_path: &Path) -> VibexResult<(PathBuf, PathBuf)> {
    ensure_working_tree(repo_path)?;
    repository_root_and_common_dir_verified(repo_path)
}

fn repository_root_and_common_dir_verified(repo_path: &Path) -> VibexResult<(PathBuf, PathBuf)> {
    let repository_root = git_stdout(repo_path, &["rev-parse", "--show-toplevel"])?;
    let repository_root = PathBuf::from(repository_root.trim());
    let common_dir = git_stdout(&repository_root, &["rev-parse", "--git-common-dir"])?;
    let common_dir = PathBuf::from(common_dir.trim());
    let common_dir = if common_dir.is_absolute() {
        common_dir
    } else {
        repository_root.join(common_dir)
    };
    Ok((repository_root, common_dir))
}

pub fn project_git_eligibility(
    project_id: ProjectId,
    project_path: impl AsRef<Path>,
) -> GitProjectEligibility {
    let project_path = project_path.as_ref();
    let project_canonical_path = canonical_path_identity(project_path);
    if !project_path.exists() {
        return ineligible(
            project_id,
            project_canonical_path,
            GitProjectIneligibleReason::PathMissing,
        );
    }
    if !project_path.is_dir() {
        return ineligible(
            project_id,
            project_canonical_path,
            GitProjectIneligibleReason::PathNotDirectory,
        );
    }

    let bare = match git_output(project_path, &["rev-parse", "--is-bare-repository"]) {
        Ok(output) if output.status.is_some_and(|status| status.success()) => {
            String::from_utf8_lossy(&output.stdout).trim() == "true"
        }
        Ok(_) => false,
        Err(_) => {
            return ineligible(
                project_id,
                project_canonical_path,
                GitProjectIneligibleReason::GitUnavailable,
            );
        }
    };
    if bare {
        return ineligible(
            project_id,
            project_canonical_path,
            GitProjectIneligibleReason::BareRepository,
        );
    }
    if ensure_working_tree(project_path).is_err() {
        return ineligible(
            project_id,
            project_canonical_path,
            GitProjectIneligibleReason::NotWorkingTree,
        );
    }

    let repository_identity = match repository_identity_verified_worktree(project_path) {
        Ok(identity) => identity,
        Err(_) => {
            return ineligible(
                project_id,
                project_canonical_path,
                GitProjectIneligibleReason::RepositoryIdentityUnavailable,
            );
        }
    };
    let root = Path::new(&repository_identity.repository_root.normalized_path);
    let observed_head = match resolve_ref_head_at_root(root, "HEAD") {
        Ok(head) => head,
        Err(_) => {
            return ineligible_with_repository(
                project_id,
                project_canonical_path,
                repository_identity,
                GitProjectIneligibleReason::UnbornHead,
            );
        }
    };
    let current_branch = git_stdout_optional(root, &["symbolic-ref", "--short", "-q", "HEAD"])
        .ok()
        .flatten()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let default_base_ref = current_branch.clone().or_else(|| Some("HEAD".to_string()));
    if let Some(branch) = current_branch.as_deref()
        && resolve_ref_head_at_root(root, branch).is_err()
    {
        return ineligible_with_repository(
            project_id,
            project_canonical_path,
            repository_identity,
            GitProjectIneligibleReason::BaseRefUnavailable,
        );
    }
    let selectable_base_refs = selectable_base_refs(root, default_base_ref.as_deref());
    let revision = eligibility_revision(
        &project_id,
        &project_canonical_path,
        &repository_identity,
        current_branch.as_deref(),
        &observed_head,
        &selectable_base_refs,
    );
    GitProjectEligibility {
        project_id,
        project_canonical_path,
        state: GitProjectEligibilityState::Eligible,
        repository_identity: Some(repository_identity),
        current_branch,
        default_base_ref,
        selectable_base_refs,
        observed_head: Some(observed_head),
        revision,
        disabled_reason: None,
    }
}

pub fn resolve_head(repo_path: impl AsRef<Path>) -> VibexResult<String> {
    resolve_ref_head(repo_path, "HEAD")
}

pub fn resolve_ref_head(repo_path: impl AsRef<Path>, reference: &str) -> VibexResult<String> {
    super::validate_ref_arg(reference)?;
    let identity = repository_identity(repo_path)?;
    let root = Path::new(&identity.repository_root.normalized_path);
    resolve_ref_head_at_root(root, reference)
}

fn is_valid_commit_oid(head: &str) -> bool {
    head.len() >= 40 && head.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn resolve_ref_head_at_root(root: &Path, reference: &str) -> VibexResult<String> {
    super::validate_ref_arg(reference)?;
    let reference = format!("{reference}^{{commit}}");
    let output = git_output(root, &["rev-parse", "--verify", &reference])?;
    if !output.status.is_some_and(|status| status.success()) {
        return Err(VibexError::validation(
            "git_ref_not_found",
            "Git ref does not resolve to a commit",
        )
        .with_diagnostic("ref", reference.trim_end_matches("^{commit}")));
    }
    let head = String::from_utf8(output.stdout)
        .map_err(|_| VibexError::process("git_output_not_utf8", "Git output was not valid UTF-8"))?
        .trim()
        .to_string();
    if !is_valid_commit_oid(&head) {
        return Err(VibexError::process(
            "git_head_invalid",
            "Git returned an invalid commit identity",
        ));
    }
    Ok(head)
}

pub fn local_branch_head(repo_path: impl AsRef<Path>, branch: &str) -> VibexResult<Option<String>> {
    super::validate_ref_arg(branch)?;
    let identity = repository_identity(repo_path)?;
    let root = Path::new(&identity.repository_root.normalized_path);
    let reference = format!("refs/heads/{branch}^{{commit}}");
    let output = git_output(root, &["rev-parse", "--verify", &reference])?;
    if !output.status.is_some_and(|status| status.success()) {
        return Ok(None);
    }
    let head = String::from_utf8(output.stdout)
        .map_err(|_| VibexError::process("git_output_not_utf8", "Git output was not valid UTF-8"))?
        .trim()
        .to_string();
    Ok(Some(head))
}

fn selectable_base_refs(root: &Path, default_base_ref: Option<&str>) -> Vec<String> {
    let mut refs = BTreeSet::new();
    if let Some(default_base_ref) = default_base_ref {
        refs.insert(default_base_ref.to_string());
    }
    // Resolve commit-backed refs in a single `for-each-ref` call instead of
    // spawning `repository_identity` + `rev-parse --verify` per branch, which
    // otherwise forks 4 subprocesses per ref on every eligibility probe.
    if let Ok(output) = git_stdout(
        root,
        &[
            "for-each-ref",
            "--format=%(objecttype)%09%(*objecttype)%09%(objectname)%09%(*objectname)%09%(refname:short)",
            "refs/heads",
            "refs/remotes",
        ],
    ) {
        for line in output.lines() {
            if refs.len() >= MAX_SELECTABLE_BASE_REFS {
                break;
            }
            let mut fields = line.splitn(5, '\t');
            let (
                Some(object_type),
                Some(peeled_type),
                Some(object_name),
                Some(peeled_name),
                Some(reference),
            ) = (
                fields.next().map(str::trim),
                fields.next().map(str::trim),
                fields.next().map(str::trim),
                fields.next().map(str::trim),
                fields.next().map(str::trim),
            )
            else {
                continue;
            };
            if reference.is_empty()
                || reference.ends_with("/HEAD")
                || super::validate_ref_arg(reference).is_err()
            {
                continue;
            }
            let resolves_to_commit = (object_type == "commit" && is_valid_commit_oid(object_name))
                || (peeled_type == "commit" && is_valid_commit_oid(peeled_name));
            if resolves_to_commit {
                refs.insert(reference.to_string());
            }
        }
    }
    refs.into_iter().take(MAX_SELECTABLE_BASE_REFS).collect()
}

fn ineligible(
    project_id: ProjectId,
    project_canonical_path: GitPathIdentity,
    reason: GitProjectIneligibleReason,
) -> GitProjectEligibility {
    let revision = bounded_revision(&[
        project_id.as_str(),
        &project_canonical_path.comparison_key,
        reason_label(reason),
    ]);
    GitProjectEligibility {
        project_id,
        project_canonical_path,
        state: GitProjectEligibilityState::Ineligible,
        repository_identity: None,
        current_branch: None,
        default_base_ref: None,
        selectable_base_refs: Vec::new(),
        observed_head: None,
        revision,
        disabled_reason: Some(reason),
    }
}

fn ineligible_with_repository(
    project_id: ProjectId,
    project_canonical_path: GitPathIdentity,
    repository_identity: GitRepositoryIdentity,
    reason: GitProjectIneligibleReason,
) -> GitProjectEligibility {
    let revision = bounded_revision(&[
        project_id.as_str(),
        &project_canonical_path.comparison_key,
        &repository_identity.comparison_key,
        reason_label(reason),
    ]);
    GitProjectEligibility {
        project_id,
        project_canonical_path,
        state: GitProjectEligibilityState::Ineligible,
        repository_identity: Some(repository_identity),
        current_branch: None,
        default_base_ref: None,
        selectable_base_refs: Vec::new(),
        observed_head: None,
        revision,
        disabled_reason: Some(reason),
    }
}

fn eligibility_revision(
    project_id: &ProjectId,
    project_path: &GitPathIdentity,
    repository: &GitRepositoryIdentity,
    current_branch: Option<&str>,
    head: &str,
    selectable_base_refs: &[String],
) -> String {
    let mut parts = vec![
        project_id.as_str(),
        &project_path.comparison_key,
        &repository.comparison_key,
        current_branch.unwrap_or("detached"),
        head,
    ];
    parts.extend(selectable_base_refs.iter().map(String::as_str));
    bounded_revision(&parts)
}

fn bounded_revision(parts: &[&str]) -> String {
    let mut hash = 0xcbf29ce484222325_u64;
    for part in parts {
        for byte in part.as_bytes().iter().copied().chain(std::iter::once(0xff)) {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
    }
    format!("git-eligibility-v1-{hash:016x}")
}

fn reason_label(reason: GitProjectIneligibleReason) -> &'static str {
    match reason {
        GitProjectIneligibleReason::PathMissing => "path_missing",
        GitProjectIneligibleReason::PathNotDirectory => "path_not_directory",
        GitProjectIneligibleReason::GitUnavailable => "git_unavailable",
        GitProjectIneligibleReason::NotWorkingTree => "not_working_tree",
        GitProjectIneligibleReason::BareRepository => "bare_repository",
        GitProjectIneligibleReason::UnbornHead => "unborn_head",
        GitProjectIneligibleReason::BaseRefUnavailable => "base_ref_unavailable",
        GitProjectIneligibleReason::RepositoryIdentityUnavailable => {
            "repository_identity_unavailable"
        }
        GitProjectIneligibleReason::Unknown => "unknown",
    }
}

fn ensure_working_tree(path: &Path) -> VibexResult<()> {
    let output = git_output(path, &["rev-parse", "--is-inside-work-tree"])?;
    if !output.status.is_some_and(|status| status.success())
        || String::from_utf8_lossy(&output.stdout).trim() != "true"
    {
        return Err(VibexError::validation(
            "not_git_repository",
            "path is not inside a Git work tree",
        ));
    }
    Ok(())
}

fn git_stdout(path: &Path, args: &[&str]) -> VibexResult<String> {
    let output = git_output(path, args)?;
    if !output.status.is_some_and(|status| status.success()) {
        return Err(VibexError::process(
            "git_identity_probe_failed",
            "Git repository identity probe failed",
        ));
    }
    String::from_utf8(output.stdout)
        .map_err(|_| VibexError::process("git_output_not_utf8", "Git output was not valid UTF-8"))
}

fn git_stdout_optional(path: &Path, args: &[&str]) -> VibexResult<Option<String>> {
    let output = git_output(path, args)?;
    if !output.status.is_some_and(|status| status.success()) {
        return Ok(None);
    }
    String::from_utf8(output.stdout)
        .map(Some)
        .map_err(|_| VibexError::process("git_output_not_utf8", "Git output was not valid UTF-8"))
}

fn git_output(path: &Path, args: &[&str]) -> VibexResult<crate::BoundedCommandOutput> {
    let mut command = crate::git_read_command();
    command.arg("-C").arg(path).args(args);
    let output = crate::run_command_with_timeout_and_cap(
        &mut command,
        Some(crate::MAX_GIT_READ_STDOUT_BYTES),
        crate::GIT_READ_TIMEOUT,
    )?;
    crate::ensure_git_stdout_within_cap(&output)?;
    Ok(output)
}

fn canonical_path_identity_from_text(original: &str) -> GitPathIdentity {
    let windows_semantics = looks_like_windows_path(original);
    let input = if windows_semantics {
        PathBuf::from(original)
    } else {
        let input = PathBuf::from(original);
        if input.is_absolute() {
            input
        } else {
            std::env::current_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join(input)
        }
    };
    let exists = input.exists();
    let canonical = canonicalize_with_missing_tail(&input);
    let normalized_path =
        normalize_path_text(canonical.as_deref().unwrap_or(&input), windows_semantics);
    let canonical_path = canonical
        .as_deref()
        .map(|path| normalize_path_text(path, windows_semantics));
    let filesystem_id = exists.then(|| filesystem_identity(&input)).flatten();
    let comparison_key = filesystem_id
        .as_ref()
        .map(|identity| format!("fs:{identity}"))
        .unwrap_or_else(|| format!("path:{normalized_path}"));
    GitPathIdentity {
        original_path: original.to_string(),
        normalized_path,
        canonical_path,
        filesystem_id,
        comparison_key,
        exists,
    }
}

fn canonicalize_with_missing_tail(path: &Path) -> Option<PathBuf> {
    if let Ok(path) = path.canonicalize() {
        return Some(path);
    }
    let mut cursor = path.to_path_buf();
    let mut missing = Vec::new();
    while !cursor.exists() {
        let name = cursor.file_name()?.to_os_string();
        missing.push(name);
        if !cursor.pop() {
            return None;
        }
    }
    let mut canonical = cursor.canonicalize().ok()?;
    for component in missing.into_iter().rev() {
        canonical.push(component);
    }
    Some(canonical)
}

fn normalize_path_text(path: &Path, windows_semantics: bool) -> String {
    if windows_semantics {
        return normalize_windows_path(&path.to_string_lossy());
    }
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !normalized.pop() && !normalized.has_root() {
                    normalized.push("..");
                }
            }
            _ => normalized.push(component.as_os_str()),
        }
    }
    let normalized = normalized.to_string_lossy().into_owned();
    if cfg!(target_os = "windows") {
        normalized.replace('\\', "/").to_ascii_lowercase()
    } else {
        normalized
    }
}

fn normalize_windows_path(value: &str) -> String {
    let replaced = value.replace('\\', "/");
    let replaced = strip_windows_namespace_prefix(&replaced);
    let replaced = replaced.as_ref();
    let (prefix, tail) = if replaced.as_bytes().get(1) == Some(&b':') {
        (&replaced[..2], &replaced[2..])
    } else {
        ("", replaced)
    };
    let absolute = tail.starts_with('/');
    let mut components: Vec<&str> = Vec::new();
    for component in tail.split('/') {
        match component {
            "" | "." => {}
            ".." if components.last().is_some_and(|value| *value != "..") => {
                components.pop();
            }
            ".." if !absolute => components.push(component),
            ".." => {}
            _ => components.push(component),
        }
    }
    let mut normalized = prefix.to_ascii_lowercase();
    if absolute {
        normalized.push('/');
    }
    normalized.push_str(&components.join("/"));
    normalized.to_ascii_lowercase()
}

/// Strips the Win32 namespace prefix that `std::fs::canonicalize` prepends on
/// Windows: `\\?\C:\...` for drive paths and `\\?\UNC\server\share` for
/// network paths.
///
/// This has to happen *before* separator normalization. Win32 only treats a
/// doubled leading separator as the verbatim marker, so once separators are
/// folded a retained prefix degenerates into a single leading `/`
/// (`/?/c:/...`): no longer a verbatim path, but a root-relative one whose
/// first component is a literal `?`. `CreateFileW` rejects that with
/// `ERROR_INVALID_NAME` (os error 123), and Git rejects it as an unknown path.
fn strip_windows_namespace_prefix(value: &str) -> Cow<'_, str> {
    let Some(rest) = value
        .strip_prefix("//?/")
        .or_else(|| value.strip_prefix("//./"))
    else {
        return Cow::Borrowed(value);
    };
    if rest
        .get(..4)
        .is_some_and(|head| head.eq_ignore_ascii_case("unc/"))
    {
        // `\\?\UNC\server\share` names the same location as `\\server\share`.
        return Cow::Owned(format!("//{}", &rest[4..]));
    }
    // Only a drive-letter tail (`C:/...`) is unambiguously absolute once the
    // prefix is gone. Anything else — a `Volume{...}` GUID path, for example —
    // is left alone rather than reinterpreted as a relative component.
    let drive_letter = rest.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && rest.as_bytes().get(1) == Some(&b':');
    if drive_letter {
        Cow::Borrowed(rest)
    } else {
        Cow::Borrowed(value)
    }
}

fn looks_like_windows_path(value: &str) -> bool {
    cfg!(target_os = "windows")
        || (value
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphabetic)
            && value.as_bytes().get(1) == Some(&b':'))
        || value.starts_with(r"\\")
}

#[cfg(unix)]
fn filesystem_identity(path: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt as _;
    let metadata = path.metadata().ok()?;
    Some(format!("unix:{}:{}", metadata.dev(), metadata.ino()))
}

#[cfg(not(unix))]
fn filesystem_identity(_path: &Path) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_identity_folds_case_and_separators() {
        let left = canonical_path_identity_from_text(r"C:\\Repo\\Feature");
        let right = canonical_path_identity_from_text("c:/repo/feature");
        assert_eq!(left.comparison_key, right.comparison_key);
    }

    #[test]
    fn windows_verbatim_prefix_does_not_become_a_rooted_component() {
        // `std::fs::canonicalize` returns `\\?\C:\...` on Windows. Folding the
        // separators without dropping the prefix first yields `/?/c:/...`,
        // which `CreateFileW` rejects with `ERROR_INVALID_NAME` (os error 123).
        assert_eq!(
            normalize_windows_path(r"\\?\C:\Repo\.git"),
            normalize_windows_path(r"C:\Repo\.git")
        );
        assert_eq!(normalize_windows_path(r"\\?\C:\Repo\.git"), "c:/repo/.git");
    }

    #[test]
    fn windows_verbatim_unc_prefix_matches_the_plain_unc_form() {
        assert_eq!(
            normalize_windows_path(r"\\?\UNC\Server\Share\repo"),
            normalize_windows_path(r"\\Server\Share\repo")
        );
    }

    #[test]
    fn canonical_identity_paths_are_openable() {
        let root = temp_path("identity-openable");
        std::fs::create_dir_all(&root).unwrap();
        let identity = canonical_path_identity(&root);
        for candidate in [
            Some(identity.normalized_path.as_str()),
            identity.canonical_path.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(Path::new(candidate).join("probe.lock"))
                .unwrap_or_else(|error| panic!("{candidate} is not openable: {error}"));
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn nonexistent_fallback_keeps_leading_parent_components() {
        assert_ne!(
            normalize_windows_path("../repo"),
            normalize_windows_path("repo")
        );
    }

    #[cfg(unix)]
    #[test]
    fn unix_backslash_is_not_treated_as_a_path_separator() {
        let with_backslash = canonical_path_identity_from_text(r"repo\feature");
        let with_separator = canonical_path_identity_from_text("repo/feature");
        assert_ne!(with_backslash.comparison_key, with_separator.comparison_key);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_aliases_share_filesystem_identity() {
        use std::os::unix::fs::symlink;

        let root = temp_path("identity-symlink");
        let real = root.join("real");
        let alias = root.join("alias");
        std::fs::create_dir_all(&real).unwrap();
        symlink(&real, &alias).unwrap();
        assert!(same_path_identity(&real, &alias));
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_private_var_alias_shares_filesystem_identity() {
        assert!(same_path_identity("/var", "/private/var"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_missing_paths_do_not_assume_case_insensitive_filesystem() {
        let root = temp_path("identity-macos-case");
        std::fs::create_dir_all(&root).unwrap();
        assert!(!same_path_identity(
            root.join("Feature"),
            root.join("feature")
        ));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn eligibility_supports_nested_and_linked_worktrees() {
        let root = temp_path("eligibility-main");
        std::fs::create_dir_all(root.join("nested/deeper")).unwrap();
        init_repo_with_commit(&root);
        let nested = project_git_eligibility(ProjectId::new(), root.join("nested/deeper"));
        assert!(nested.is_eligible());

        let linked = temp_path("eligibility-linked");
        run_git_raw(
            &root,
            &[
                "worktree",
                "add",
                "-b",
                "feature/linked-eligibility",
                linked.to_str().unwrap(),
                "HEAD",
            ],
        );
        let linked_snapshot = project_git_eligibility(ProjectId::new(), &linked);
        assert!(linked_snapshot.is_eligible());
        assert_eq!(
            nested.repository_identity.unwrap().comparison_key,
            linked_snapshot.repository_identity.unwrap().comparison_key
        );

        run_git_raw(&root, &["worktree", "remove", linked.to_str().unwrap()]);
        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(linked);
    }

    #[test]
    fn eligibility_rejects_bare_and_unborn_repositories() {
        let bare = temp_path("eligibility-bare");
        std::fs::create_dir_all(&bare).unwrap();
        run_git_raw(&bare, &["init", "--bare"]);
        let bare_snapshot = project_git_eligibility(ProjectId::new(), &bare);
        assert_eq!(
            bare_snapshot.disabled_reason,
            Some(GitProjectIneligibleReason::BareRepository)
        );

        let unborn = temp_path("eligibility-unborn");
        std::fs::create_dir_all(&unborn).unwrap();
        run_git_raw(&unborn, &["init"]);
        let unborn_snapshot = project_git_eligibility(ProjectId::new(), &unborn);
        assert_eq!(
            unborn_snapshot.disabled_reason,
            Some(GitProjectIneligibleReason::UnbornHead)
        );
        let _ = std::fs::remove_dir_all(bare);
        let _ = std::fs::remove_dir_all(unborn);
    }

    #[test]
    fn eligibility_selectable_base_refs_matches_commit_refs_in_one_pass() {
        let root = temp_path("eligibility-base-refs");
        std::fs::create_dir_all(&root).unwrap();
        init_repo_with_commit(&root);
        run_git_raw(&root, &["branch", "feature/alpha"]);
        run_git_raw(&root, &["branch", "release/v1"]);
        // A remote symbolic HEAD should be excluded while the remote branch is kept.
        let head = resolve_head(&root).unwrap();
        run_git_raw(&root, &["update-ref", "refs/remotes/origin/main", &head]);
        run_git_raw(
            &root,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
            ],
        );

        let snapshot = project_git_eligibility(ProjectId::new(), &root);
        assert!(snapshot.is_eligible());
        assert!(
            snapshot
                .selectable_base_refs
                .iter()
                .any(|r| r == "feature/alpha")
        );
        assert!(
            snapshot
                .selectable_base_refs
                .iter()
                .any(|r| r == "release/v1")
        );
        assert!(
            snapshot
                .selectable_base_refs
                .iter()
                .any(|r| r == "origin/main")
        );
        assert!(
            !snapshot
                .selectable_base_refs
                .iter()
                .any(|r| r.ends_with("/HEAD")),
            "remote symbolic HEAD must be excluded from selectable_base_refs"
        );
        for reference in &snapshot.selectable_base_refs {
            assert!(
                resolve_ref_head(&root, reference).is_ok(),
                "every selectable base ref ({reference}) must resolve to a commit"
            );
        }

        let _ = std::fs::remove_dir_all(root);
    }

    fn temp_path(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!("vibex-git-{label}-{}", temp_suffix()))
    }

    /// A short, collision-resistant directory suffix.
    ///
    /// Git for Windows enforces the 260 character `MAX_PATH` budget, and a
    /// linked worktree nests its state under
    /// `.git/worktrees/<name>/...`. Spending 40 characters of that budget on a
    /// full `request_<32 hex>` suffix leaves too little room for Git's own
    /// files.
    fn temp_suffix() -> String {
        let request_id = vibex_core::RequestId::new();
        let request_id = request_id.as_str().to_string();
        let hex = request_id.rsplit('_').next().unwrap_or(&request_id);
        hex.chars().take(12).collect()
    }

    fn init_repo_with_commit(root: &Path) {
        run_git_raw(root, &["init"]);
        run_git_raw(root, &["config", "user.email", "vibex@example.invalid"]);
        run_git_raw(root, &["config", "user.name", "Vibex Test"]);
        std::fs::write(root.join("README.md"), "hello\n").unwrap();
        run_git_raw(root, &["add", "README.md"]);
        run_git_raw(root, &["commit", "-m", "initial"]);
    }

    fn run_git_raw(root: &Path, args: &[&str]) {
        let output = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
