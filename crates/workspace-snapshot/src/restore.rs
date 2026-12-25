//! Target side: validate, verify parts, rebuild the repository in a staging
//! directory, rename it into place, recreate worktrees, post-verify.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use vibex_core::workspace_snapshot::{
    SnapshotFileKind, SnapshotGitMode, SnapshotObjectFormat, SnapshotRoot, SnapshotRootFiles,
    SnapshotRootKind, SnapshotSymlinkPolicy, WORKSPACE_SNAPSHOT_MAX_MANIFEST_BYTES,
    WORKSPACE_SNAPSHOT_MAX_ROOT_ALIAS_BYTES, WORKSPACE_SNAPSHOT_MAX_ROOT_ALIASES,
    WORKSPACE_SNAPSHOT_REF_NAMESPACE, WorkspaceSnapshotManifest,
};
use vibex_core::{MAX_PATH_REWRITE_PAIRS, PathRewriteMap, PathStyle, VibexError, VibexResult};

use crate::blob_pack::PartStore;
use crate::fsutil::{
    BoundedReadError, absolute, hex, io_error, is_missing_or_empty_dir, join_relative,
    open_regular_file_nofollow, read_regular_file_nofollow_bounded, remove_tree, sha256_hex,
};
use crate::git::{Git, RAW_ATTRIBUTES, is_oid, needs_fallback_identity};
use crate::paths::{
    TargetOs, nfc_normalize, validate_manifest_paths, validate_relative_path,
    validate_representable,
};
use crate::{MANIFEST_FILE_NAME, PARTS_DIR_NAME, RESTORE_STAGING_PREFIX};

const RESTORE_ERROR: &str = "port_git_restore_failed";

#[derive(Debug, Clone)]
pub struct RestoreOptions {
    /// Where the primary root is created. Must be missing or empty.
    pub primary_target: PathBuf,
    /// Per worktree root id; defaults to `<primary parent>/<source basename>`.
    pub worktree_targets: BTreeMap<String, PathBuf>,
    pub symlinks: SnapshotSymlinkPolicy,
    /// Names the restore staging directory; generated when absent.
    pub import_id: Option<String>,
}

impl RestoreOptions {
    pub fn new(primary_target: impl Into<PathBuf>) -> Self {
        Self {
            primary_target: primary_target.into(),
            worktree_targets: BTreeMap::new(),
            symlinks: SnapshotSymlinkPolicy::Create,
            import_id: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoredRoot {
    pub root_id: String,
    pub kind: SnapshotRootKind,
    pub source_path: String,
    /// Other spellings of `source_path` on the source (manifest aliases).
    pub source_aliases: Vec<String>,
    pub target_path: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreReport {
    pub import_id: String,
    pub snapshot_id: String,
    pub source_path_style: PathStyle,
    pub roots: Vec<RestoredRoot>,
    /// Every overlay hash matched on disk and every deletion is absent.
    pub verified: bool,
    /// `<rootId>:<relPath>` of entries that failed post-verify.
    pub verify_failures: Vec<String>,
    pub symlink_policy: SnapshotSymlinkPolicy,
    /// `<rootId>:<relPath>` of links skipped under `symlinks: skip`.
    pub skipped_symlinks: Vec<String>,
}

impl RestoreReport {
    /// The root map for rewriting session transcripts onto the restored roots.
    pub fn path_rewrite_map(&self) -> PathRewriteMap {
        let mut map = PathRewriteMap {
            source_style: Some(self.source_path_style),
            target_style: Some(PathStyle::native()),
            ..PathRewriteMap::default()
        };
        for root in &self.roots {
            map.push_pair(
                root.source_path.clone(),
                root.target_path.to_string_lossy().into_owned(),
            );
        }
        // Aliases after every root, so a capped map still covers each root.
        for root in &self.roots {
            for alias in &root.source_aliases {
                if map.pairs.len() >= MAX_PATH_REWRITE_PAIRS {
                    return map;
                }
                map.push_pair(
                    alias.clone(),
                    root.target_path.to_string_lossy().into_owned(),
                );
            }
        }
        map
    }
}

/// Reads and schema-checks `manifest.json` from a snapshot directory.
pub fn read_manifest(snapshot_dir: &Path) -> VibexResult<WorkspaceSnapshotManifest> {
    let path = snapshot_dir.join(MANIFEST_FILE_NAME);
    let bytes =
        match read_regular_file_nofollow_bounded(&path, WORKSPACE_SNAPSHOT_MAX_MANIFEST_BYTES) {
            Ok(bytes) => bytes,
            Err(BoundedReadError::TooLarge) => {
                return Err(VibexError::validation(
                    "snapshot_limit_exceeded",
                    "workspace snapshot manifest is too large",
                )
                .with_diagnostic("limit", "manifest_bytes"));
            }
            Err(BoundedReadError::Io(error)) => {
                return Err(io_error("snapshot_manifest_missing", &path, &error));
            }
        };
    let manifest: WorkspaceSnapshotManifest = serde_json::from_slice(&bytes).map_err(|error| {
        VibexError::validation(
            "snapshot_schema_unsupported",
            "workspace snapshot manifest could not be decoded",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    manifest.validate_schema()?;
    Ok(manifest)
}

fn manifest_invalid(message: &'static str, key: &'static str, value: &str) -> VibexError {
    VibexError::validation("snapshot_manifest_invalid", message)
        .with_diagnostic(key, value.to_string())
}

pub(crate) fn validate_ids(manifest: &WorkspaceSnapshotManifest) -> VibexResult<()> {
    if uuid::Uuid::parse_str(&manifest.snapshot_id).is_err() {
        return Err(manifest_invalid(
            "workspace snapshot id must be a UUID",
            "snapshotId",
            &manifest.snapshot_id,
        ));
    }
    let mut seen = HashSet::new();
    for root in &manifest.source.roots {
        let valid = !root.root_id.is_empty()
            && root.root_id.len() <= 64
            && root
                .root_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
        if !valid || !seen.insert(root.root_id.as_str()) {
            return Err(manifest_invalid(
                "workspace snapshot root id is invalid or duplicated",
                "rootId",
                &root.root_id,
            ));
        }
        // Aliases only feed the session path rewrite, but they are still
        // untrusted: bounded, absolute for the source's path style, and free
        // of control characters.
        if root.aliases.len() > WORKSPACE_SNAPSHOT_MAX_ROOT_ALIASES {
            return Err(manifest_invalid(
                "workspace snapshot root has too many aliases",
                "rootId",
                &root.root_id,
            ));
        }
        for alias in &root.aliases {
            let absolute = match manifest.source.path_style {
                PathStyle::Windows => {
                    let bytes = alias.as_bytes();
                    alias.starts_with("\\\\")
                        || (bytes.len() >= 3
                            && bytes[0].is_ascii_alphabetic()
                            && bytes[1] == b':'
                            && matches!(bytes[2], b'\\' | b'/'))
                }
                PathStyle::Posix => alias.starts_with('/'),
            };
            if !absolute
                || alias.len() > WORKSPACE_SNAPSHOT_MAX_ROOT_ALIAS_BYTES
                || alias.chars().any(char::is_control)
            {
                return Err(manifest_invalid(
                    "workspace snapshot root alias is invalid",
                    "rootId",
                    &root.root_id,
                ));
            }
        }
    }
    for files in &manifest.files {
        if !seen.contains(files.root_id.as_str()) {
            return Err(manifest_invalid(
                "workspace snapshot files reference an unknown root",
                "rootId",
                &files.root_id,
            ));
        }
    }
    if let Some(git) = manifest.git.as_ref() {
        let oid_len = git.object_format.hex_len();
        let oids = git
            .refs
            .iter()
            .map(|reference| reference.oid.as_str())
            .chain(git.stashes.iter().map(|stash| stash.oid.as_str()))
            .chain(git.index_trees.iter().map(|tree| tree.tree_oid.as_str()))
            .chain(git.worktrees.iter().filter_map(|tree| tree.head.as_deref()))
            .chain(
                manifest
                    .source
                    .roots
                    .iter()
                    .filter_map(|root| root.head.as_deref()),
            );
        for oid in oids {
            if oid.len() != oid_len || !is_oid(oid) {
                return Err(manifest_invalid(
                    "workspace snapshot object id is invalid",
                    "oid",
                    oid,
                ));
            }
        }
        for root in &manifest.source.roots {
            if let Some(branch) = root.branch.as_deref()
                && (branch.is_empty() || branch.starts_with('-') || branch.contains(".."))
            {
                return Err(manifest_invalid(
                    "workspace snapshot branch name is invalid",
                    "branch",
                    branch,
                ));
            }
        }
    }
    Ok(())
}

struct Plan<'a> {
    root: &'a SnapshotRoot,
    target: PathBuf,
}

/// Removes everything a failed restore created.
struct Rollback {
    paths: Vec<PathBuf>,
    armed: bool,
}

impl Drop for Rollback {
    fn drop(&mut self) {
        if self.armed {
            for path in self.paths.iter().rev() {
                let _ = remove_tree(path);
            }
        }
    }
}

/// Restores the snapshot in `snapshot_dir` according to `options`.
pub fn restore_workspace_snapshot(
    snapshot_dir: &Path,
    options: &RestoreOptions,
) -> VibexResult<RestoreReport> {
    let manifest = read_manifest(snapshot_dir)?;
    validate_ids(&manifest)?;
    validate_manifest_paths(&manifest, TargetOs::current())?;
    let store = PartStore::open(&snapshot_dir.join(PARTS_DIR_NAME), &manifest)?;

    let mut primaries = manifest
        .source
        .roots
        .iter()
        .filter(|root| root.kind == SnapshotRootKind::Primary);
    let primary = primaries.next().ok_or_else(|| {
        manifest_invalid(
            "workspace snapshot has no primary root",
            "snapshotId",
            &manifest.snapshot_id,
        )
    })?;
    if primaries.next().is_some() {
        return Err(manifest_invalid(
            "workspace snapshot has several primary roots",
            "snapshotId",
            &manifest.snapshot_id,
        ));
    }

    let primary_target = absolute(&options.primary_target)?;
    let parent = primary_target
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| {
            VibexError::validation(
                "port_target_conflict",
                "target must not be a filesystem root",
            )
            .with_diagnostic("path", primary_target.display().to_string())
        })?;
    let mut plans = vec![Plan {
        root: primary,
        target: primary_target.clone(),
    }];
    for root in manifest
        .source
        .roots
        .iter()
        .filter(|root| root.kind != SnapshotRootKind::Primary)
    {
        let target = match options.worktree_targets.get(&root.root_id) {
            Some(target) => absolute(target)?,
            None => parent.join(default_worktree_name(&root.path)?),
        };
        plans.push(Plan { root, target });
    }
    let mut seen_targets = HashSet::new();
    for plan in &plans {
        if !seen_targets.insert(target_key(&plan.target)) {
            return Err(VibexError::validation(
                "port_target_conflict",
                "two workspace roots would be restored to the same path",
            )
            .with_diagnostic("path", plan.target.display().to_string()));
        }
        if !is_missing_or_empty_dir(&plan.target)? {
            return Err(VibexError::validation(
                "port_target_conflict",
                "restore target exists and is not empty",
            )
            .with_diagnostic("path", plan.target.display().to_string()));
        }
    }

    let import_id = match options.import_id.as_deref() {
        Some(id) => uuid::Uuid::parse_str(id)
            .map_err(|_| VibexError::validation("snapshot_id_invalid", "import id must be a UUID"))?
            .to_string(),
        None => uuid::Uuid::new_v4().to_string(),
    };
    let mut context = RestoreContext {
        manifest: &manifest,
        store: &store,
        policy: options.symlinks,
        skipped_symlinks: Vec::new(),
    };
    let mut rollback = Rollback {
        paths: Vec::new(),
        armed: true,
    };

    fs::create_dir_all(&parent)
        .map_err(|error| io_error("port_target_unwritable", &parent, &error))?;
    let staging = parent.join(format!("{RESTORE_STAGING_PREFIX}{import_id}"));
    fs::create_dir(&staging)
        .map_err(|error| io_error("port_target_unwritable", &staging, &error))?;
    rollback.paths.push(staging.clone());

    let git_mode = manifest
        .git
        .as_ref()
        .map_or(SnapshotGitMode::None, |git| git.mode);
    if git_mode == SnapshotGitMode::None {
        context.apply_root(primary, &staging)?;
    } else {
        context.restore_primary_repo(primary, &staging)?;
    }

    // Rename the fully built primary into place (same filesystem).
    remove_empty_target(&primary_target)?;
    fs::rename(&staging, &primary_target)
        .map_err(|error| io_error("port_target_unwritable", &primary_target, &error))?;
    rollback.paths.pop();
    rollback.paths.push(primary_target.clone());

    for plan in plans.iter().skip(1) {
        if let Some(target_parent) = plan.target.parent() {
            fs::create_dir_all(target_parent)
                .map_err(|error| io_error("port_target_unwritable", target_parent, &error))?;
        }
        // `git worktree add` refuses an existing directory, even an empty one,
        // so it gets a missing target; an overlay gets a freshly created one.
        claim_target(
            &plan.target,
            git_mode != SnapshotGitMode::All,
            &mut rollback,
        )?;
        if git_mode == SnapshotGitMode::All {
            context.restore_worktree(plan.root, &primary_target, &plan.target)?;
        } else {
            context.apply_root(plan.root, &plan.target)?;
        }
    }
    if git_mode != SnapshotGitMode::None {
        let attributes = primary_target.join(".git").join("info").join("attributes");
        let _ = fs::remove_file(attributes);
    }

    let mut verify_failures = Vec::new();
    let skipped: HashSet<String> = context.skipped_symlinks.iter().cloned().collect();
    for plan in &plans {
        if let Some(files) = manifest.root_files(&plan.root.root_id) {
            verify_root(files, &plan.target, &skipped, &mut verify_failures);
        }
    }
    rollback.armed = false;

    Ok(RestoreReport {
        import_id,
        snapshot_id: manifest.snapshot_id.clone(),
        source_path_style: manifest.source.path_style,
        roots: plans
            .iter()
            .map(|plan| RestoredRoot {
                root_id: plan.root.root_id.clone(),
                kind: plan.root.kind,
                source_path: plan.root.path.clone(),
                source_aliases: plan.root.aliases.clone(),
                target_path: plan.target.clone(),
            })
            .collect(),
        verified: verify_failures.is_empty(),
        verify_failures,
        symlink_policy: options.symlinks,
        skipped_symlinks: context.skipped_symlinks,
    })
}

/// Removes `target` if it is an (already validated) empty directory, so the
/// restored root can be renamed or added in its place.
fn remove_empty_target(target: &Path) -> VibexResult<()> {
    match fs::symlink_metadata(target) {
        Ok(metadata) if metadata.is_dir() => fs::remove_dir(target)
            .map_err(|error| io_error("port_target_unwritable", target, &error)),
        Ok(_) => Err(VibexError::validation(
            "port_target_conflict",
            "restore target exists and is not a directory",
        )
        .with_diagnostic("path", target.display().to_string())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io_error("port_target_unwritable", target, &error)),
    }
}

/// Takes ownership of a validated missing-or-empty restore target: removes
/// the empty directory, recreates it exclusively when `create` is set, and
/// only then registers it for rollback. A target that changed since the
/// pre-check fails the restore without ever being deleted by the rollback.
fn claim_target(target: &Path, create: bool, rollback: &mut Rollback) -> VibexResult<()> {
    remove_empty_target(target)?;
    if create {
        fs::create_dir(target).map_err(|error| {
            if error.kind() == io::ErrorKind::AlreadyExists {
                VibexError::validation(
                    "port_target_conflict",
                    "restore target appeared while restoring",
                )
                .with_diagnostic("path", target.display().to_string())
            } else {
                io_error("port_target_unwritable", target, &error)
            }
        })?;
    }
    rollback.paths.push(target.to_path_buf());
    Ok(())
}

/// Key under which two restore targets name the same directory. The default
/// filesystems of macOS and Windows are case-insensitive (and APFS/HFS+ are
/// normalisation-insensitive), so there components are NFC-normalised and
/// lowercased; elsewhere the path is compared as is.
fn target_key(target: &Path) -> PathBuf {
    if cfg!(any(windows, target_os = "macos")) {
        target
            .components()
            .map(|component| nfc_normalize(&component.as_os_str().to_string_lossy()).to_lowercase())
            .collect()
    } else {
        target.to_path_buf()
    }
}

/// Directory name for a worktree restored next to the primary: the last
/// component of its source path. The source path is untrusted, so it is split
/// on both separators whatever the source style and the name must be one safe
/// segment on this OS (no `.`/`..`/`.git`, drive prefix, `:` or reserved
/// name); otherwise `parent.join(name)` could leave `parent`.
fn default_worktree_name(source_path: &str) -> VibexResult<String> {
    let name = source_path
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or("worktree");
    let name = nfc_normalize(name).into_owned();
    let safe = !name.contains(':')
        && validate_relative_path(&name).is_ok()
        && validate_representable(&name, TargetOs::current()).is_ok();
    if !safe {
        return Err(VibexError::validation(
            "snapshot_manifest_invalid",
            "workspace snapshot worktree path has no safe default restore target; pass an explicit worktree target",
        )
        .with_diagnostic("path", source_path.to_string()));
    }
    Ok(name)
}

struct RestoreContext<'a> {
    manifest: &'a WorkspaceSnapshotManifest,
    store: &'a PartStore,
    policy: SnapshotSymlinkPolicy,
    skipped_symlinks: Vec<String>,
}

impl RestoreContext<'_> {
    fn git(&self, dir: &Path) -> Git {
        Git::new(dir, RESTORE_ERROR).raw()
    }

    fn restore_primary_repo(&mut self, primary: &SnapshotRoot, dir: &Path) -> VibexResult<()> {
        let git = self.git(dir);
        let object_format = self
            .manifest
            .git
            .as_ref()
            .map_or(SnapshotObjectFormat::Sha1, |git| git.object_format);
        let format_flag = format!("--object-format={}", object_format.as_str());
        let mut init = vec!["-c", "init.defaultBranch=vibex-restore", "init", "-q"];
        if object_format != SnapshotObjectFormat::Sha1 {
            init.push(&format_flag);
        }
        git.run("init", &init)?;
        let info = dir.join(".git").join("info");
        fs::create_dir_all(&info).map_err(|error| io_error(RESTORE_ERROR, &info, &error))?;
        let attributes = info.join("attributes");
        fs::write(&attributes, RAW_ATTRIBUTES)
            .map_err(|error| io_error(RESTORE_ERROR, &attributes, &error))?;

        let manifest_git = self.manifest.git.as_ref();
        let bundle = manifest_git
            .and_then(|git| git.bundle_part.as_deref())
            .map(|part| self.store.bundle_path(part))
            .transpose()?;
        if let Some(bundle) = bundle.as_ref() {
            git.run(
                "fetch_bundle",
                &[
                    "fetch".as_ref(),
                    "-q".as_ref(),
                    "--update-head-ok".as_ref(),
                    bundle.as_os_str(),
                    "refs/*:refs/*".as_ref(),
                ],
            )?;
            if manifest_git.is_some_and(|git| git.mode == SnapshotGitMode::Head) {
                git.run(
                    "fetch_bundle_head",
                    &[
                        "fetch".as_ref(),
                        "-q".as_ref(),
                        bundle.as_os_str(),
                        "HEAD".as_ref(),
                    ],
                )?;
            }
        }
        self.checkout_root(&git, primary)?;
        self.apply_root(primary, dir)?;
        self.restore_index(&git, primary)?;

        if let Some(manifest_git) = manifest_git {
            let mut stashes = manifest_git.stashes.clone();
            stashes.sort_by_key(|stash| std::cmp::Reverse(stash.index));
            let stash_git = if !stashes.is_empty() && needs_fallback_identity(&git)? {
                git.clone()
                    .env("GIT_COMMITTER_NAME", "Vibex")
                    .env("GIT_COMMITTER_EMAIL", "vibex@localhost")
            } else {
                git.clone()
            };
            for stash in &stashes {
                stash_git.run(
                    "stash_store",
                    &[
                        "stash",
                        "store",
                        "-m",
                        stash.message.as_str(),
                        stash.oid.as_str(),
                    ],
                )?;
            }
            // Drop the temporary namespace; it only ever existed in staging.
            let listing = git.run_text(
                "list_port_refs",
                &[
                    "for-each-ref",
                    "--format=%(refname)",
                    &format!("{WORKSPACE_SNAPSHOT_REF_NAMESPACE}/"),
                ],
            )?;
            let deletes: String = listing
                .lines()
                .filter(|line| !line.is_empty())
                .map(|name| format!("delete {name}\n"))
                .collect();
            if !deletes.is_empty() {
                git.run_with_stdin(
                    "delete_port_refs",
                    &["update-ref", "--stdin"],
                    Some(deletes.into_bytes()),
                )?;
            }
        }
        Ok(())
    }

    fn restore_worktree(
        &mut self,
        root: &SnapshotRoot,
        primary_dir: &Path,
        target: &Path,
    ) -> VibexResult<()> {
        let primary_git = self.git(primary_dir);
        let worktree = self.manifest.git.as_ref().and_then(|git| {
            git.worktrees
                .iter()
                .find(|tree| tree.root_id == root.root_id)
        });
        let mut args: Vec<std::ffi::OsString> =
            vec!["worktree".into(), "add".into(), "--no-checkout".into()];
        match (root.branch.as_deref(), root.head.as_deref()) {
            (Some(branch), _) => {
                args.push(target.as_os_str().to_os_string());
                args.push(branch.into());
            }
            (None, Some(head)) => {
                args.push("--detach".into());
                args.push(target.as_os_str().to_os_string());
                args.push(head.into());
            }
            (None, None) => {
                return Err(VibexError::validation(
                    RESTORE_ERROR,
                    "a worktree without HEAD cannot be restored",
                )
                .with_diagnostic("rootId", root.root_id.clone()));
            }
        }
        primary_git.run("worktree_add", &args)?;
        let git = self.git(target);
        self.checkout_root(&git, root)?;
        self.apply_root(root, target)?;
        self.restore_index(&git, root)?;
        if worktree.is_some_and(|tree| tree.locked) {
            primary_git.run(
                "worktree_lock",
                &["worktree".as_ref(), "lock".as_ref(), target.as_os_str()],
            )?;
        }
        Ok(())
    }

    /// Points `HEAD` at the source branch (or detached oid) and checks it out
    /// without any content conversion.
    fn checkout_root(&self, git: &Git, root: &SnapshotRoot) -> VibexResult<()> {
        match (root.branch.as_deref(), root.head.as_deref()) {
            (Some(branch), _) => {
                git.run(
                    "set_head",
                    &["symbolic-ref", "HEAD", &format!("refs/heads/{branch}")],
                )?;
            }
            (None, Some(head)) => {
                git.run("set_head", &["update-ref", "--no-deref", "HEAD", head])?;
            }
            (None, None) => {}
        }
        if root.head.is_some() {
            git.run("checkout", &["reset", "-q", "--hard"])?;
        }
        Ok(())
    }

    fn restore_index(&self, git: &Git, root: &SnapshotRoot) -> VibexResult<()> {
        let tree = self.manifest.git.as_ref().and_then(|manifest_git| {
            manifest_git
                .index_trees
                .iter()
                .find(|tree| tree.root_id == root.root_id)
        });
        if let Some(tree) = tree {
            git.run("read_tree", &["read-tree", tree.tree_oid.as_str()])?;
        }
        // Refresh stat data while conversions are still disabled so restored
        // files are not reported dirty once the target's own config applies.
        let _ = git.run_optional(&["update-index", "-q", "--refresh"]);
        Ok(())
    }

    /// Writes the overlay of `root` into `dir`: deletions, files with exec
    /// bits, then symlinks.
    fn apply_root(&mut self, root: &SnapshotRoot, dir: &Path) -> VibexResult<()> {
        let Some(files) = self.manifest.root_files(&root.root_id) else {
            return Ok(());
        };
        for rel_path in &files.deletions {
            let path = join_relative(dir, rel_path);
            ensure_inside(dir, rel_path)?;
            match fs::symlink_metadata(&path) {
                Ok(metadata) if metadata.is_dir() => {}
                Ok(_) => {
                    // Not a directory, so this removes exactly one entry, but
                    // also a Windows directory symlink or a read-only file.
                    remove_tree(&path).map_err(|error| io_error(RESTORE_ERROR, &path, &error))?;
                    // A tracked directory may have become a file (`dir/a` ->
                    // `dir`); drop the directories the deletions emptied.
                    prune_empty_parents(dir, &path);
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(io_error(RESTORE_ERROR, &path, &error)),
            }
        }
        let mut links = Vec::new();
        for entry in &files.entries {
            if entry.kind == SnapshotFileKind::Symlink {
                links.push(entry);
                continue;
            }
            let path = prepare_entry_path(dir, &entry.rel_path)?;
            let content = self.store.read_blob(&entry.sha256)?;
            fs::write(&path, &content).map_err(|error| io_error(RESTORE_ERROR, &path, &error))?;
            set_exec(&path, entry.kind == SnapshotFileKind::Exec)?;
        }
        let mut unsupported = Vec::new();
        for entry in links {
            let path = prepare_entry_path(dir, &entry.rel_path)?;
            let target = entry.link_target.as_deref().unwrap_or_default();
            if let Err(error) = create_symlink(target, &path) {
                if self.policy == SnapshotSymlinkPolicy::Skip {
                    self.skipped_symlinks
                        .push(format!("{}:{}", root.root_id, entry.rel_path));
                } else {
                    unsupported.push(format!("{} ({error})", entry.rel_path));
                }
            }
        }
        if !unsupported.is_empty() {
            return Err(VibexError::validation(
                "snapshot_symlink_unsupported",
                "symbolic links could not be created on this target; enable Developer Mode or restore with symlinks: skip",
            )
            .with_diagnostic("rootId", root.root_id.clone())
            .with_diagnostic("links", unsupported.join(", ")));
        }
        Ok(())
    }
}

/// Removes the now-empty directories between `path` and `root` (exclusive).
fn prune_empty_parents(root: &Path, path: &Path) {
    let mut current = path.parent();
    while let Some(parent) = current {
        if parent == root || !parent.starts_with(root) || fs::remove_dir(parent).is_err() {
            break;
        }
        current = parent.parent();
    }
}

fn ensure_inside(dir: &Path, rel_path: &str) -> VibexResult<()> {
    if crate::fsutil::has_unsafe_ancestor(dir, rel_path) {
        return Err(VibexError::validation(
            "snapshot_path_invalid",
            "workspace snapshot path would escape its root through a symlink",
        )
        .with_diagnostic("path", rel_path.to_string()));
    }
    Ok(())
}

/// Creates parent directories (refusing to traverse symlinks) and removes
/// whatever file or link currently occupies the entry path.
fn prepare_entry_path(dir: &Path, rel_path: &str) -> VibexResult<PathBuf> {
    ensure_inside(dir, rel_path)?;
    let path = join_relative(dir, rel_path);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| io_error(RESTORE_ERROR, parent, &error))?;
    }
    ensure_inside(dir, rel_path)?;
    match fs::symlink_metadata(&path) {
        // An empty directory (left by deletions) is simply replaced.
        Ok(metadata) if metadata.is_dir() && fs::remove_dir(&path).is_ok() => {}
        Ok(metadata) if metadata.is_dir() => {
            return Err(VibexError::validation(
                "snapshot_path_invalid",
                "a directory occupies a workspace snapshot file path",
            )
            .with_diagnostic("path", rel_path.to_string()));
        }
        Ok(_) => remove_tree(&path).map_err(|error| io_error(RESTORE_ERROR, &path, &error))?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(io_error(RESTORE_ERROR, &path, &error)),
    }
    Ok(path)
}

#[cfg(unix)]
fn set_exec(path: &Path, exec: bool) -> VibexResult<()> {
    use std::os::unix::fs::PermissionsExt as _;
    let mode = if exec { 0o755 } else { 0o644 };
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
        .map_err(|error| io_error(RESTORE_ERROR, path, &error))
}

#[cfg(not(unix))]
fn set_exec(_path: &Path, _exec: bool) -> VibexResult<()> {
    // Windows keeps the exec bit in the git index (restored via read-tree).
    Ok(())
}

#[cfg(unix)]
fn create_symlink(target: &str, link: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(windows)]
fn create_symlink(target: &str, link: &Path) -> io::Result<()> {
    let native_target = target.replace('/', "\\");
    let resolved = link
        .parent()
        .map(|parent| parent.join(&native_target))
        .unwrap_or_else(|| PathBuf::from(&native_target));
    if resolved.is_dir() {
        std::os::windows::fs::symlink_dir(&native_target, link)
    } else {
        std::os::windows::fs::symlink_file(&native_target, link)
    }
}

#[cfg(not(any(unix, windows)))]
fn create_symlink(_target: &str, _link: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "symlinks unsupported",
    ))
}

fn verify_root(
    files: &SnapshotRootFiles,
    dir: &Path,
    skipped: &HashSet<String>,
    failures: &mut Vec<String>,
) {
    for entry in &files.entries {
        let label = format!("{}:{}", files.root_id, entry.rel_path);
        let path = join_relative(dir, &entry.rel_path);
        let ok = match entry.kind {
            SnapshotFileKind::Symlink => {
                skipped.contains(&label)
                    || fs::read_link(&path).is_ok_and(|target| {
                        // Mirror the packer: only Windows link targets use `\`
                        // as a separator; on POSIX it is an ordinary byte.
                        let target = target.to_string_lossy();
                        let target = if cfg!(windows) {
                            target.replace('\\', "/")
                        } else {
                            target.into_owned()
                        };
                        sha256_hex(target.as_bytes()) == entry.sha256
                    })
            }
            SnapshotFileKind::File | SnapshotFileKind::Exec => verify_restored_regular_file(
                &path,
                &entry.sha256,
                entry.kind == SnapshotFileKind::Exec,
            ),
        };
        if !ok {
            failures.push(label);
        }
    }
    for rel_path in &files.deletions {
        let path = join_relative(dir, rel_path);
        if fs::symlink_metadata(&path).is_ok_and(|metadata| !metadata.is_dir()) {
            failures.push(format!("{}:{}", files.root_id, rel_path));
        }
    }
}

fn verify_restored_regular_file(path: &Path, expected_sha256: &str, expect_exec: bool) -> bool {
    let Ok((mut file, fstat)) = open_regular_file_nofollow(path) else {
        return false;
    };
    if !exec_matches(&fstat, expect_exec) {
        return false;
    }
    let mut hasher = Sha256::new();
    let mut chunk = [0u8; 8192];
    loop {
        match file.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => hasher.update(&chunk[..read]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return false,
        }
    }
    hex(&hasher.finalize()) == expected_sha256
}

#[cfg(unix)]
fn exec_matches(metadata: &fs::Metadata, exec: bool) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    (metadata.permissions().mode() & 0o111 != 0) == exec
}

#[cfg(not(unix))]
fn exec_matches(_metadata: &fs::Metadata, _exec: bool) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worktree_default_target_uses_source_basename() {
        assert_eq!(default_worktree_name("/src/app-wt/").unwrap(), "app-wt");
        assert_eq!(default_worktree_name(r"C:\src\feature").unwrap(), "feature");
        assert_eq!(default_worktree_name("/").unwrap(), "worktree");
    }

    #[test]
    fn worktree_default_target_never_escapes_the_parent() {
        let parent = Path::new("restore-parent");
        // Backslashes split as separators whatever the source style.
        for (source, expected) in [
            (r"/src/..\..\evil", "evil"),
            (r"/src/C:\evil", "evil"),
            (r"/src/x\..", ""),
        ] {
            match default_worktree_name(source) {
                Ok(name) => {
                    assert_eq!(name, expected, "{source:?}");
                    assert_eq!(parent.join(&name).parent(), Some(parent), "{source:?}");
                }
                Err(error) => {
                    assert!(expected.is_empty(), "{source:?}");
                    assert_eq!(error.code, "snapshot_manifest_invalid");
                }
            }
        }
        for bad in [
            "/src/..",
            "/src/.",
            "/src/C:evil",
            "/src/a:b",
            "C:",
            "/src/.git",
            "/src/.GIT.",
            "/src/GIT~1",
            "/src/nul\0byte",
        ] {
            assert_eq!(
                default_worktree_name(bad).unwrap_err().code,
                "snapshot_manifest_invalid",
                "{bad:?}"
            );
        }
        if cfg!(windows) {
            for bad in ["/src/CON", "/src/aux.txt", "/src/trailing."] {
                assert_eq!(
                    default_worktree_name(bad).unwrap_err().code,
                    "snapshot_manifest_invalid",
                    "{bad:?}"
                );
            }
        }
    }

    #[test]
    fn rollback_never_deletes_a_target_that_changed_after_the_pre_check() {
        let temp = tempfile::tempdir().unwrap();
        for create in [true, false] {
            // The target became non-empty, or a file, after validation.
            let non_empty = temp.path().join(format!("non-empty-{create}"));
            fs::create_dir(&non_empty).unwrap();
            fs::write(non_empty.join("keep.txt"), b"user data").unwrap();
            let file = temp.path().join(format!("file-{create}"));
            fs::write(&file, b"user file").unwrap();
            for target in [&non_empty, &file] {
                let mut rollback = Rollback {
                    paths: Vec::new(),
                    armed: true,
                };
                assert!(claim_target(target, create, &mut rollback).is_err());
                assert!(rollback.paths.is_empty(), "{target:?}");
                drop(rollback);
                assert!(target.exists(), "{target:?}");
            }
            assert_eq!(fs::read(non_empty.join("keep.txt")).unwrap(), b"user data");

            // A missing or empty target is claimed and rolled back.
            let empty = temp.path().join(format!("empty-{create}"));
            fs::create_dir(&empty).unwrap();
            for target in [&empty, &temp.path().join(format!("missing-{create}"))] {
                let mut rollback = Rollback {
                    paths: Vec::new(),
                    armed: true,
                };
                claim_target(target, create, &mut rollback).unwrap();
                assert_eq!(rollback.paths, vec![target.clone()]);
                assert_eq!(target.is_dir(), create, "{target:?}");
                fs::create_dir_all(target).unwrap();
                drop(rollback);
                assert!(!target.exists(), "{target:?}");
            }
        }
    }

    #[test]
    fn target_keys_fold_case_on_case_insensitive_platforms() {
        let upper = target_key(Path::new("/restore/App-WT"));
        let lower = target_key(Path::new("/restore/app-wt/"));
        assert_eq!(upper == lower, cfg!(any(windows, target_os = "macos")));
        assert_eq!(
            target_key(Path::new("/restore/a")),
            target_key(Path::new("/restore/a/"))
        );
        assert_ne!(
            target_key(Path::new("/restore/a")),
            target_key(Path::new("/restore/b"))
        );
    }

    #[test]
    fn verify_restored_regular_file_streams_hash_and_rejects_symlinks_and_exec_mismatch() {
        let temp = tempfile::tempdir().unwrap();
        // Multi-chunk payload (> 8192 bytes) exercises the streaming SHA-256 loop.
        let payload = vec![b'z'; 32 * 1024 + 137];
        let digest = sha256_hex(&payload);

        let plain = temp.path().join("plain.bin");
        fs::write(&plain, &payload).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&plain, fs::Permissions::from_mode(0o644)).unwrap();
        }
        assert!(verify_restored_regular_file(&plain, &digest, false));
        assert!(!verify_restored_regular_file(&plain, "0000", false));
        #[cfg(unix)]
        {
            use std::os::unix::fs::{PermissionsExt as _, symlink};

            assert!(
                !verify_restored_regular_file(&plain, &digest, true),
                "non-executable file must fail expect_exec=true"
            );

            let exec_file = temp.path().join("run.sh");
            fs::write(&exec_file, &payload).unwrap();
            fs::set_permissions(&exec_file, fs::Permissions::from_mode(0o755)).unwrap();
            assert!(verify_restored_regular_file(&exec_file, &digest, true));
            assert!(
                !verify_restored_regular_file(&exec_file, &digest, false),
                "executable file must fail expect_exec=false"
            );

            let link = temp.path().join("link.bin");
            symlink(&plain, &link).unwrap();
            assert!(
                !verify_restored_regular_file(&link, &digest, false),
                "symlink must be rejected by verify_restored_regular_file"
            );
        }

        let dir = temp.path().join("subdir");
        fs::create_dir(&dir).unwrap();
        assert!(!verify_restored_regular_file(&dir, &digest, false));
    }

    #[test]
    fn read_manifest_rejects_symlinks_non_regular_and_oversized_files() {
        let temp = tempfile::tempdir().unwrap();

        // Oversized manifest (sparse file avoids allocating real disk/RAM).
        let oversize_dir = temp.path().join("oversize");
        fs::create_dir(&oversize_dir).unwrap();
        let oversize_manifest = oversize_dir.join(MANIFEST_FILE_NAME);
        fs::File::create(&oversize_manifest)
            .and_then(|file| file.set_len(WORKSPACE_SNAPSHOT_MAX_MANIFEST_BYTES + 1))
            .unwrap();
        let err = read_manifest(&oversize_dir).unwrap_err();
        assert_eq!(err.code, "snapshot_limit_exceeded");

        // Directory at manifest.json path is rejected as missing/non-regular.
        let non_regular_dir = temp.path().join("non-regular");
        fs::create_dir_all(non_regular_dir.join(MANIFEST_FILE_NAME)).unwrap();
        let err = read_manifest(&non_regular_dir).unwrap_err();
        assert_eq!(err.code, "snapshot_manifest_missing");

        // Symlinked manifest.json is rejected without following the target.
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let symlink_dir = temp.path().join("symlinked");
            fs::create_dir(&symlink_dir).unwrap();
            let outside = temp.path().join("outside-manifest.json");
            fs::write(&outside, b"{}").unwrap();
            symlink(&outside, symlink_dir.join(MANIFEST_FILE_NAME)).unwrap();
            let err = read_manifest(&symlink_dir).unwrap_err();
            assert_eq!(err.code, "snapshot_manifest_missing");
        }
    }
}
