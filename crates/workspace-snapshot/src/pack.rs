//! Source side: enumerate roots, build the git section, collect the overlay.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use vibex_core::workspace_snapshot::{
    SecretFinding, SnapshotExclusion, SnapshotExclusionReason, SnapshotExclusionSummary,
    SnapshotFileEntry, SnapshotFileKind, SnapshotFileOrigin, SnapshotGit, SnapshotGitMode,
    SnapshotGitRef, SnapshotIndexTree, SnapshotLimits, SnapshotPartKind, SnapshotPartRef,
    SnapshotRoot, SnapshotRootFiles, SnapshotRootKind, SnapshotSelection, SnapshotSource,
    SnapshotStash, SnapshotWorktree, WORKSPACE_SNAPSHOT_MAX_ROOT_ALIAS_BYTES,
    WORKSPACE_SNAPSHOT_MAX_ROOT_ALIASES, WORKSPACE_SNAPSHOT_REF_NAMESPACE,
    WORKSPACE_SNAPSHOT_SCHEMA_V1, WORKSPACE_SNAPSHOT_SECRET_SCAN_MAX_BYTES,
    WorkspaceSnapshotManifest,
};
use vibex_core::{PathStyle, VibexError, VibexResult, unix_timestamp_ms};

use crate::blob_pack::{BlobPackWriter, chunk_count, discard_output, hash_file};
use crate::fsutil::{
    BoundedReadError, has_unsafe_ancestor, io_error, join_relative, native_path_string,
    read_regular_file_nofollow_bounded, same_path, sha256_hex,
};
use crate::git::{Git, ObjectFormat, split_z};
use crate::paths::{is_git_path, nfc_normalize, validate_relative_path};
use crate::secrets::{filename_secret_rule, scan_content_for_secrets};
use crate::staging::StagingRepo;
use crate::{MANIFEST_FILE_NAME, PARTS_DIR_NAME};

const GIT_BUNDLE_PART_ID: &str = "git-bundle";
const PRIMARY_ROOT_ID: &str = "primary";
const GITLINK_MODE: &str = "160000";
const SYMLINK_MODE: &str = "120000";
const EXEC_MODE: &str = "100755";
const SNAPSHOT_IDENTITY: [(&str, &str); 6] = [
    ("GIT_AUTHOR_NAME", "Vibex Snapshot"),
    ("GIT_AUTHOR_EMAIL", "snapshot@vibex.invalid"),
    ("GIT_AUTHOR_DATE", "2000-01-01T00:00:00Z"),
    ("GIT_COMMITTER_NAME", "Vibex Snapshot"),
    ("GIT_COMMITTER_EMAIL", "snapshot@vibex.invalid"),
    ("GIT_COMMITTER_DATE", "2000-01-01T00:00:00Z"),
];

/// A worktree the runtime manages (joined from `git_managed_worktrees`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedWorktreeHint {
    pub path: PathBuf,
    pub name: String,
}

#[derive(Debug, Clone)]
pub struct PackOptions {
    /// UUIDv4; generated when absent.
    pub snapshot_id: Option<String>,
    pub project_id: Option<String>,
    pub runtime_identity_key: Option<String>,
    pub selection: SnapshotSelection,
    pub limits: SnapshotLimits,
    pub managed_worktrees: Vec<ManagedWorktreeHint>,
    /// Paths the source runtime registered the project's workspaces under.
    /// Each one that resolves to a root but is spelled differently from it is
    /// recorded as that root's alias, so sessions using it are rewritten.
    pub root_aliases: Vec<PathBuf>,
    /// Commits the receiver already has (`--not <oid>` for the bundle).
    pub prerequisites: Vec<String>,
    /// Runtime temp directory holding `vibex-snapshot-<id>.git` staging repos.
    pub staging_root: PathBuf,
    pub secret_scan: bool,
    /// Pack only the worktree that contains `workspace_root`, as the
    /// snapshot's primary root, and no other worktree of the repository. A
    /// compute job ships exactly the session's checkout; requires
    /// `gitMode: none`, since a lone worktree's history cannot be rebuilt.
    pub single_root: bool,
}

impl PackOptions {
    pub fn new(staging_root: impl Into<PathBuf>) -> Self {
        Self {
            snapshot_id: None,
            project_id: None,
            runtime_identity_key: None,
            selection: SnapshotSelection::default(),
            limits: SnapshotLimits::port(),
            managed_worktrees: Vec::new(),
            root_aliases: Vec::new(),
            prerequisites: Vec::new(),
            staging_root: staging_root.into(),
            secret_scan: true,
            single_root: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct PackedSnapshot {
    pub dir: PathBuf,
    pub manifest: WorkspaceSnapshotManifest,
}

struct RootInfo {
    root: SnapshotRoot,
    dir: PathBuf,
    locked: bool,
}

/// Packs the project containing `workspace_root` into `output_dir`
/// (`manifest.json` + `parts/`). `output_dir` must be missing or empty.
pub fn pack_workspace_snapshot(
    workspace_root: &Path,
    output_dir: &Path,
    options: &PackOptions,
) -> VibexResult<PackedSnapshot> {
    prepare_output_dir(output_dir)?;
    let result = pack_into(workspace_root, output_dir, options);
    if result.is_err() {
        discard_output(output_dir);
    }
    result
}

fn prepare_output_dir(output_dir: &Path) -> VibexResult<()> {
    if output_dir.exists()
        && fs::read_dir(output_dir)
            .map_err(|error| io_error("snapshot_write_failed", output_dir, &error))?
            .next()
            .is_some()
    {
        return Err(VibexError::validation(
            "snapshot_output_not_empty",
            "workspace snapshot output directory must be empty",
        )
        .with_diagnostic("path", output_dir.display().to_string()));
    }
    let parts = output_dir.join(PARTS_DIR_NAME);
    fs::create_dir_all(&parts).map_err(|error| io_error("snapshot_write_failed", &parts, &error))
}

fn pack_into(
    workspace_root: &Path,
    output_dir: &Path,
    options: &PackOptions,
) -> VibexResult<PackedSnapshot> {
    let snapshot_id = match options.snapshot_id.as_deref() {
        Some(id) => uuid::Uuid::parse_str(id)
            .map_err(|_| {
                VibexError::validation(
                    "snapshot_id_invalid",
                    "workspace snapshot id must be a UUID",
                )
            })?
            .to_string(),
        None => uuid::Uuid::new_v4().to_string(),
    };
    let probe = Git::new(workspace_root, "snapshot_git_failed");
    let toplevel = probe
        .run_optional(&["rev-parse", "--show-toplevel"])?
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            VibexError::validation(
                "snapshot_not_a_git_repository",
                "workspace snapshots require a git repository",
            )
            .with_diagnostic("path", workspace_root.display().to_string())
        })?;
    let toplevel = PathBuf::from(native_path_string(&toplevel));
    let git = Git::new(&toplevel, "snapshot_git_failed");
    let object_format = ObjectFormat::detect(&git)?;
    let common_dir = {
        let raw = git.run_text("common_dir", &["rev-parse", "--git-common-dir"])?;
        let path = PathBuf::from(native_path_string(raw.trim()));
        if path.is_absolute() {
            path
        } else {
            toplevel.join(path)
        }
    };

    let roots = discover_roots(&git, &toplevel, options)?;
    let selection = &options.selection;
    let parts_dir = output_dir.join(PARTS_DIR_NAME);
    let mut parts = Vec::new();

    let git_section = match selection.git_mode {
        SnapshotGitMode::None => None,
        SnapshotGitMode::Head => Some(pack_git_head(
            &git,
            object_format,
            &roots,
            &parts_dir,
            options,
            &mut parts,
        )?),
        SnapshotGitMode::All => Some(pack_git_all(
            &git,
            object_format,
            &common_dir.join("objects"),
            &roots,
            &snapshot_id,
            &parts_dir,
            options,
            &mut parts,
        )?),
    };

    // Restore enforces the capped limits, so never pack beyond them.
    let mut limits = options.limits.capped();
    if let Some(max) = selection.max_file_bytes {
        limits.max_file_bytes = limits.max_file_bytes.min(max);
    }
    if let Some(max) = selection.max_total_bytes {
        limits.max_total_bytes = limits.max_total_bytes.min(max);
    }
    let excludes = build_globset(&selection.exclude_globs)?;
    let mut collector = OverlayCollector {
        writer: BlobPackWriter::new(&parts_dir, limits.blob_pack_max_bytes, limits.chunk_bytes),
        limits,
        excludes,
        object_format,
        selection,
        secret_scan: options.secret_scan,
        total_bytes: 0,
        file_count: 0,
        exclusions: Vec::new(),
        findings: Vec::new(),
    };
    let mut files = Vec::new();
    for info in &roots {
        files.push(collector.collect_root(info)?);
    }
    let OverlayCollector {
        writer,
        exclusions,
        findings,
        ..
    } = collector;
    parts.extend(writer.finish()?);

    let manifest = WorkspaceSnapshotManifest {
        schema: WORKSPACE_SNAPSHOT_SCHEMA_V1.to_string(),
        snapshot_id,
        created_at_ms: unix_timestamp_ms(),
        source: SnapshotSource {
            runtime_identity_key: options.runtime_identity_key.clone(),
            project_id: options.project_id.clone(),
            path_style: PathStyle::native(),
            roots: roots.iter().map(|info| info.root.clone()).collect(),
        },
        git: git_section,
        files,
        parts,
        exclusions: SnapshotExclusionSummary {
            entries: exclusions,
        },
        secret_findings: findings,
        limits,
    };
    let json = serde_json::to_vec_pretty(&manifest).map_err(|error| {
        VibexError::process(
            "snapshot_manifest_encode_failed",
            "failed to encode manifest",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    if json.len() as u64 > vibex_core::workspace_snapshot::WORKSPACE_SNAPSHOT_MAX_MANIFEST_BYTES {
        return Err(limit_exceeded("manifest_bytes"));
    }
    let manifest_path = output_dir.join(MANIFEST_FILE_NAME);
    crate::export::write_file_atomic(&manifest_path, &json)?;
    Ok(PackedSnapshot {
        dir: output_dir.to_path_buf(),
        manifest,
    })
}

fn limit_exceeded(limit: &'static str) -> VibexError {
    VibexError::validation(
        "snapshot_limit_exceeded",
        "workspace snapshot exceeds a configured limit",
    )
    .with_diagnostic("limit", limit)
}

fn build_globset(globs: &[String]) -> VibexResult<GlobSet> {
    let mut builder = GlobSetBuilder::new();
    for pattern in globs {
        let glob = GlobBuilder::new(pattern)
            .literal_separator(true)
            .build()
            .map_err(|error| {
                VibexError::validation("snapshot_selection_invalid", "invalid exclude glob")
                    .with_diagnostic("glob", pattern.clone())
                    .with_diagnostic("error", error.to_string())
            })?;
        builder.add(glob);
    }
    builder.build().map_err(|error| {
        VibexError::validation("snapshot_selection_invalid", "invalid exclude globs")
            .with_diagnostic("error", error.to_string())
    })
}

#[derive(Default)]
struct PorcelainWorktree {
    path: String,
    head: Option<String>,
    branch: Option<String>,
    detached: bool,
    bare: bool,
    locked: bool,
    prunable: bool,
}

fn parse_worktree_porcelain(output: &str) -> Vec<PorcelainWorktree> {
    let mut worktrees = Vec::new();
    let mut current: Option<PorcelainWorktree> = None;
    for line in output.lines() {
        if let Some(path) = line.strip_prefix("worktree ") {
            if let Some(done) = current.take() {
                worktrees.push(done);
            }
            current = Some(PorcelainWorktree {
                path: path.to_string(),
                ..PorcelainWorktree::default()
            });
            continue;
        }
        let Some(worktree) = current.as_mut() else {
            continue;
        };
        if let Some(head) = line.strip_prefix("HEAD ") {
            worktree.head = Some(head.to_string());
        } else if let Some(branch) = line.strip_prefix("branch ") {
            worktree.branch = branch.strip_prefix("refs/heads/").map(str::to_string);
        } else if line == "detached" {
            worktree.detached = true;
        } else if line == "bare" {
            worktree.bare = true;
        } else if line == "locked" || line.starts_with("locked ") {
            worktree.locked = true;
        } else if line == "prunable" || line.starts_with("prunable ") {
            worktree.prunable = true;
        }
    }
    if let Some(done) = current.take() {
        worktrees.push(done);
    }
    worktrees
}

fn discover_roots(git: &Git, toplevel: &Path, options: &PackOptions) -> VibexResult<Vec<RootInfo>> {
    let listing = git.run_text("worktree_list", &["worktree", "list", "--porcelain"])?;
    let mut worktrees: Vec<PorcelainWorktree> = parse_worktree_porcelain(&listing)
        .into_iter()
        .filter(|worktree| !worktree.bare && !worktree.prunable)
        .collect();
    if worktrees.is_empty() {
        worktrees.push(PorcelainWorktree {
            path: toplevel.to_string_lossy().into_owned(),
            ..PorcelainWorktree::default()
        });
    }
    let include = &options.selection.include_roots;
    if options.single_root && options.selection.git_mode != SnapshotGitMode::None {
        return Err(VibexError::validation(
            "snapshot_selection_invalid",
            "a single-root snapshot carries no git history",
        ));
    }
    let mut roots = Vec::new();
    for (index, worktree) in worktrees.into_iter().enumerate() {
        let dir = PathBuf::from(native_path_string(&worktree.path));
        if options.single_root {
            if !same_path(&dir, toplevel) {
                continue;
            }
            roots.push(RootInfo {
                root: SnapshotRoot {
                    root_id: PRIMARY_ROOT_ID.to_string(),
                    kind: SnapshotRootKind::Primary,
                    path: dir.to_string_lossy().into_owned(),
                    branch: None,
                    head: None,
                    managed_worktree_name: None,
                    aliases: root_aliases(options, &dir, &dir.to_string_lossy()),
                },
                dir,
                locked: worktree.locked,
            });
            break;
        }
        let root_id = if index == 0 {
            PRIMARY_ROOT_ID.to_string()
        } else {
            format!("worktree-{index}")
        };
        // `head` mode carries only the primary's history, so worktrees of
        // other branches cannot be rebuilt from it.
        if index > 0 && options.selection.git_mode == SnapshotGitMode::Head {
            break;
        }
        if index > 0
            && !include.is_empty()
            && !include
                .iter()
                .any(|wanted| wanted == &root_id || same_path(Path::new(wanted), &dir))
        {
            continue;
        }
        let managed = options
            .managed_worktrees
            .iter()
            .find(|hint| same_path(&hint.path, &dir));
        let kind = match (index, managed) {
            (0, _) => SnapshotRootKind::Primary,
            (_, Some(_)) => SnapshotRootKind::ManagedWorktree,
            (_, None) => SnapshotRootKind::ExternalWorktree,
        };
        let root_git = Git::new(&dir, "snapshot_git_failed");
        let head = root_git
            .run_optional(&["rev-parse", "-q", "--verify", "HEAD^{commit}"])?
            .filter(|value| !value.is_empty())
            .or(worktree
                .head
                .filter(|oid| crate::git::is_oid(oid) && !oid.bytes().all(|b| b == b'0')));
        let branch = root_git
            .run_optional(&["symbolic-ref", "-q", "HEAD"])?
            .and_then(|value| value.strip_prefix("refs/heads/").map(str::to_string))
            .filter(|branch| !branch.is_empty())
            .or(worktree.branch)
            .filter(|_| !worktree.detached);
        let path = dir.to_string_lossy().into_owned();
        let aliases = root_aliases(options, &dir, &path);
        roots.push(RootInfo {
            root: SnapshotRoot {
                root_id,
                kind,
                path,
                branch,
                head,
                managed_worktree_name: managed.map(|hint| hint.name.clone()),
                aliases,
            },
            dir,
            locked: worktree.locked,
        });
    }
    if roots.is_empty() {
        return Err(VibexError::validation(
            "snapshot_not_a_git_repository",
            "no workspace root found",
        ));
    }
    Ok(roots)
}

/// The other spellings of `dir` the caller registered (symlinked or short
/// paths), bounded like an incoming manifest's aliases.
fn root_aliases(options: &PackOptions, dir: &Path, path: &str) -> Vec<String> {
    let mut aliases: Vec<String> = Vec::new();
    for alias in &options.root_aliases {
        let text = alias.to_string_lossy().into_owned();
        if aliases.len() < WORKSPACE_SNAPSHOT_MAX_ROOT_ALIASES
            && alias.is_absolute()
            && text != path
            && text.len() <= WORKSPACE_SNAPSHOT_MAX_ROOT_ALIAS_BYTES
            && !aliases.contains(&text)
            && same_path(alias, dir)
        {
            aliases.push(text);
        }
    }
    aliases
}

fn git_worktrees(roots: &[RootInfo]) -> Vec<SnapshotWorktree> {
    roots
        .iter()
        .map(|info| SnapshotWorktree {
            root_id: info.root.root_id.clone(),
            path: info.root.path.clone(),
            branch: info.root.branch.clone(),
            head: info.root.head.clone(),
            detached: info.root.branch.is_none() && info.root.head.is_some(),
            locked: info.locked,
        })
        .collect()
}

fn bundle_part(bundle_path: &Path, options: &PackOptions) -> VibexResult<SnapshotPartRef> {
    let (sha256, size) = hash_file(bundle_path)?;
    if size > options.limits.capped().max_bundle_bytes {
        return Err(limit_exceeded("bundle_bytes"));
    }
    Ok(SnapshotPartRef {
        part_id: GIT_BUNDLE_PART_ID.to_string(),
        kind: SnapshotPartKind::GitBundle,
        sha256,
        size,
        chunk_bytes: options.limits.chunk_bytes,
        chunk_count: chunk_count(size, options.limits.chunk_bytes),
        blob_index: Vec::new(),
    })
}

fn validated_prerequisites(
    options: &PackOptions,
    object_format: ObjectFormat,
) -> VibexResult<Vec<String>> {
    options
        .prerequisites
        .iter()
        .map(|oid| {
            if object_format.is_oid(oid) {
                Ok(oid.to_ascii_lowercase())
            } else {
                Err(VibexError::validation(
                    "snapshot_selection_invalid",
                    "bundle prerequisites must be object ids",
                )
                .with_diagnostic("oid", oid.clone()))
            }
        })
        .collect()
}

fn pack_git_head(
    git: &Git,
    object_format: ObjectFormat,
    roots: &[RootInfo],
    parts_dir: &Path,
    options: &PackOptions,
    parts: &mut Vec<SnapshotPartRef>,
) -> VibexResult<SnapshotGit> {
    let primary = &roots[0].root;
    let prerequisites = validated_prerequisites(options, object_format)?;
    let mut refs = Vec::new();
    let mut bundle = None;
    if let Some(head) = primary.head.clone() {
        let bundle_path = parts_dir.join(GIT_BUNDLE_PART_ID);
        let mut args: Vec<std::ffi::OsString> = vec![
            "bundle".into(),
            "create".into(),
            bundle_path.clone().into_os_string(),
            "HEAD".into(),
        ];
        refs.push(SnapshotGitRef {
            name: "HEAD".to_string(),
            oid: head.clone(),
        });
        if let Some(branch) = primary.branch.as_deref() {
            args.push(format!("refs/heads/{branch}").into());
            refs.push(SnapshotGitRef {
                name: format!("refs/heads/{branch}"),
                oid: head,
            });
        }
        if !prerequisites.is_empty() {
            args.push("--not".into());
            args.extend(prerequisites.iter().map(Into::into));
        }
        git.run("bundle_head", &args)?;
        parts.push(bundle_part(&bundle_path, options)?);
        bundle = Some(GIT_BUNDLE_PART_ID.to_string());
    }
    Ok(SnapshotGit {
        mode: SnapshotGitMode::Head,
        object_format: object_format.manifest(),
        bundle_part: bundle,
        refs,
        prerequisites,
        stashes: Vec::new(),
        index_trees: Vec::new(),
        worktrees: git_worktrees(&roots[..1]),
    })
}

#[allow(clippy::too_many_arguments)]
fn pack_git_all(
    git: &Git,
    object_format: ObjectFormat,
    source_objects: &Path,
    roots: &[RootInfo],
    snapshot_id: &str,
    parts_dir: &Path,
    options: &PackOptions,
    parts: &mut Vec<SnapshotPartRef>,
) -> VibexResult<SnapshotGit> {
    let prerequisites = validated_prerequisites(options, object_format)?;
    let staging = StagingRepo::create(
        &options.staging_root,
        snapshot_id,
        source_objects,
        object_format,
    )?;
    let staging_git = staging.git();
    let namespace = format!("{WORKSPACE_SNAPSHOT_REF_NAMESPACE}/{snapshot_id}");

    // 1. Copy the source refs (read-only on the source).
    let listing = git.run_text(
        "for_each_ref",
        &["for-each-ref", "--format=%(objectname) %(refname)"],
    )?;
    let mut refs = Vec::new();
    for line in listing.lines() {
        let Some((oid, name)) = line.split_once(' ') else {
            continue;
        };
        if name == "refs/stash" || name.starts_with(&format!("{WORKSPACE_SNAPSHOT_REF_NAMESPACE}/"))
        {
            continue;
        }
        refs.push(SnapshotGitRef {
            name: name.to_string(),
            oid: oid.to_string(),
        });
    }
    let mut updates: Vec<(String, String)> = refs
        .iter()
        .map(|reference| (reference.name.clone(), reference.oid.clone()))
        .collect();

    // 2. Stashes, newest first; messages go in the manifest.
    let mut stashes = Vec::new();
    if git
        .run_optional(&["rev-parse", "-q", "--verify", "refs/stash"])?
        .is_some_and(|oid| !oid.is_empty())
    {
        let log = git.run_text(
            "stash_list",
            &[
                "log",
                "-g",
                "--no-color",
                "--format=%H%x00%gs",
                "refs/stash",
            ],
        )?;
        for (index, line) in log.lines().filter(|line| !line.is_empty()).enumerate() {
            let (oid, message) = line.split_once('\0').unwrap_or((line, ""));
            let index = u32::try_from(index).unwrap_or(u32::MAX);
            updates.push((format!("{namespace}/stash/{index}"), oid.to_string()));
            stashes.push(SnapshotStash {
                index,
                oid: oid.to_string(),
                message: message.to_string(),
            });
        }
    }

    // 3. Each root's index as a tree wrapped in a commit, and each HEAD.
    let mut index_trees = Vec::new();
    for info in roots {
        let root_id = &info.root.root_id;
        if let Some(head) = info.root.head.as_ref() {
            updates.push((format!("{namespace}/head/{root_id}"), head.clone()));
        }
        let tree = write_index_tree(info, &staging, source_objects)?;
        let commit = staging_git.clone().run_envs(&SNAPSHOT_IDENTITY).run_text(
            "index_commit",
            &[
                "commit-tree",
                "--no-gpg-sign",
                tree.as_str(),
                "-m",
                &format!("vibex snapshot index {root_id}"),
            ],
        )?;
        updates.push((
            format!("{namespace}/index/{root_id}"),
            commit.trim().to_string(),
        ));
        index_trees.push(SnapshotIndexTree {
            root_id: root_id.clone(),
            tree_oid: tree,
        });
    }

    let mut stdin = String::new();
    for (name, oid) in &updates {
        stdin.push_str(&format!("create {name} {oid}\n"));
    }
    staging_git.run_with_stdin(
        "staging_update_ref",
        &["update-ref", "--stdin"],
        Some(stdin.into_bytes()),
    )?;

    // 4. Bundle everything from the staging repository.
    let bundle_path = parts_dir.join(GIT_BUNDLE_PART_ID);
    let mut args: Vec<std::ffi::OsString> = vec![
        "bundle".into(),
        "create".into(),
        bundle_path.clone().into_os_string(),
        "--all".into(),
    ];
    if !prerequisites.is_empty() {
        args.push("--not".into());
        args.extend(prerequisites.iter().map(Into::into));
    }
    staging_git.run("bundle_all", &args)?;
    parts.push(bundle_part(&bundle_path, options)?);
    drop(staging);

    Ok(SnapshotGit {
        mode: SnapshotGitMode::All,
        object_format: object_format.manifest(),
        bundle_part: Some(GIT_BUNDLE_PART_ID.to_string()),
        refs,
        prerequisites,
        stashes,
        index_trees,
        worktrees: git_worktrees(roots),
    })
}

impl Git {
    fn run_envs(self, envs: &[(&str, &str)]) -> Self {
        envs.iter()
            .fold(self, |git, (key, value)| git.env(*key, *value))
    }
}

/// Writes the root's index as a tree. The index file is copied and the new
/// tree objects go into the staging repository, so neither the source index
/// nor its object store is touched. Falls back to the source index (whose
/// only side effect is unreferenced tree objects) if the copy cannot be used,
/// for example with a split index.
fn write_index_tree(
    info: &RootInfo,
    staging: &StagingRepo,
    source_objects: &Path,
) -> VibexResult<String> {
    let root_git = Git::new(&info.dir, "snapshot_git_failed");
    let unmerged = root_git.run("unmerged", &["ls-files", "-u", "-z"])?;
    if !unmerged.is_empty() {
        return Err(VibexError::conflict(
            "snapshot_index_unmerged",
            "a workspace root has unresolved merge conflicts",
        )
        .with_diagnostic("rootId", info.root.root_id.clone()));
    }
    let index_path = {
        let raw = root_git.run_text("index_path", &["rev-parse", "--git-path", "index"])?;
        let path = PathBuf::from(native_path_string(raw.trim()));
        if path.is_absolute() {
            path
        } else {
            info.dir.join(path)
        }
    };
    let copy = staging.path().join(format!("index-{}", info.root.root_id));
    let copied = match fs::copy(&index_path, &copy) {
        Ok(_) => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(io_error("snapshot_git_failed", &index_path, &error)),
    };
    let isolated = root_git
        .clone()
        .env("GIT_INDEX_FILE", &copy)
        .env("GIT_OBJECT_DIRECTORY", staging.objects_dir())
        .env("GIT_ALTERNATE_OBJECT_DIRECTORIES", source_objects);
    let result = isolated.run_text("write_tree", &["write-tree"]);
    let tree = match result {
        Ok(tree) => tree,
        Err(_) if copied => root_git.run_text("write_tree", &["write-tree"])?,
        Err(error) => return Err(error),
    };
    Ok(tree.trim().to_string())
}

struct HeadEntry {
    mode: String,
    oid: String,
}

struct IndexEntry {
    mode: String,
}

struct OverlayCollector<'a> {
    writer: BlobPackWriter,
    limits: SnapshotLimits,
    excludes: GlobSet,
    object_format: ObjectFormat,
    selection: &'a SnapshotSelection,
    secret_scan: bool,
    total_bytes: u64,
    file_count: u64,
    exclusions: Vec<SnapshotExclusion>,
    findings: Vec<SecretFinding>,
}

enum Disk {
    Missing,
    Directory,
    File { size: u64, unix_exec: Option<bool> },
    Symlink { target: String },
    Special,
}

fn inspect(path: &Path) -> VibexResult<Disk> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Disk::Missing),
        Err(error) => return Err(io_error("snapshot_read_failed", path, &error)),
    };
    let file_type = metadata.file_type();
    if file_type.is_symlink() {
        let target =
            fs::read_link(path).map_err(|error| io_error("snapshot_read_failed", path, &error))?;
        let target = target.to_string_lossy();
        let target = if cfg!(windows) {
            target.replace('\\', "/")
        } else {
            target.into_owned()
        };
        return Ok(Disk::Symlink { target });
    }
    if file_type.is_dir() {
        return Ok(Disk::Directory);
    }
    if file_type.is_file() {
        #[cfg(unix)]
        let unix_exec = {
            use std::os::unix::fs::PermissionsExt as _;
            Some(metadata.permissions().mode() & 0o111 != 0)
        };
        #[cfg(not(unix))]
        let unix_exec = None;
        return Ok(Disk::File {
            size: metadata.len(),
            unix_exec,
        });
    }
    Ok(Disk::Special)
}

/// The `HEAD` tree mode of a clean entry of `kind`.
fn expected_mode(kind: SnapshotFileKind) -> &'static str {
    match kind {
        SnapshotFileKind::Symlink => SYMLINK_MODE,
        SnapshotFileKind::Exec => EXEC_MODE,
        SnapshotFileKind::File => "100644",
    }
}

impl OverlayCollector<'_> {
    fn exclude(&mut self, root_id: &str, rel_path: &str, reason: SnapshotExclusionReason) {
        self.exclusions.push(SnapshotExclusion {
            root_id: root_id.to_string(),
            rel_path: rel_path.to_string(),
            reason,
        });
    }

    fn collect_root(&mut self, info: &RootInfo) -> VibexResult<SnapshotRootFiles> {
        let root_id = info.root.root_id.clone();
        let git = Git::new(&info.dir, "snapshot_git_failed");
        let git_mode = self.selection.git_mode;

        let mut head: BTreeMap<String, HeadEntry> = BTreeMap::new();
        if info.root.head.is_some() {
            let listing = git.run("ls_tree", &["ls-tree", "-r", "-z", "--full-tree", "HEAD"])?;
            for record in split_z(&listing)? {
                let Some((meta, path)) = record.split_once('\t') else {
                    continue;
                };
                let mut fields = meta.split(' ');
                let (Some(mode), Some(_kind), Some(oid)) =
                    (fields.next(), fields.next(), fields.next())
                else {
                    continue;
                };
                head.insert(
                    path.to_string(),
                    HeadEntry {
                        mode: mode.to_string(),
                        oid: oid.to_string(),
                    },
                );
            }
        }
        let mut index: HashMap<String, IndexEntry> = HashMap::new();
        let listing = git.run("ls_files_stage", &["ls-files", "-s", "-z"])?;
        for record in split_z(&listing)? {
            let Some((meta, path)) = record.split_once('\t') else {
                continue;
            };
            let mode = meta.split(' ').next().unwrap_or_default().to_string();
            index.insert(path.to_string(), IndexEntry { mode });
        }

        // Candidate paths with their origin.
        let mut candidates: BTreeMap<String, SnapshotFileOrigin> = BTreeMap::new();
        let tracked: BTreeSet<String> = head.keys().chain(index.keys()).cloned().collect();
        for path in &tracked {
            candidates.insert(path.clone(), SnapshotFileOrigin::TrackedModified);
        }
        if self.selection.include_untracked {
            let listing = git.run(
                "ls_files_untracked",
                &["ls-files", "-z", "--others", "--exclude-standard"],
            )?;
            for path in split_z(&listing)? {
                candidates
                    .entry(path)
                    .or_insert(SnapshotFileOrigin::Untracked);
            }
        }
        if !self.selection.ignored_globs.is_empty() {
            let mut args = vec![
                "ls-files".to_string(),
                "-z".to_string(),
                "--others".to_string(),
                "--ignored".to_string(),
                "--exclude-standard".to_string(),
                "--".to_string(),
            ];
            args.extend(
                self.selection
                    .ignored_globs
                    .iter()
                    .map(|glob| format!(":(glob){glob}")),
            );
            let listing = git.run("ls_files_ignored", &args)?;
            for path in split_z(&listing)? {
                candidates
                    .entry(path)
                    .or_insert(SnapshotFileOrigin::IgnoredSelected);
            }
        }

        let mut entries = Vec::new();
        let mut deletions = Vec::new();
        for (raw_path, origin) in candidates {
            if raw_path.ends_with('/') {
                self.exclude(
                    &root_id,
                    raw_path.trim_end_matches('/'),
                    SnapshotExclusionReason::NestedRepository,
                );
                continue;
            }
            let rel_path = nfc_normalize(&raw_path).into_owned();
            // A `.git` segment (a nested repository's git dir or an NTFS/HFS+
            // alias of one) never enters a manifest: restore rejects it.
            if is_git_path(&rel_path) {
                self.exclude(
                    &root_id,
                    &rel_path,
                    SnapshotExclusionReason::NestedRepository,
                );
                continue;
            }
            validate_relative_path(&rel_path)?;
            let head_entry = head.get(&raw_path);
            let index_mode = index.get(&raw_path).map(|entry| entry.mode.as_str());
            if head_entry.is_some_and(|entry| entry.mode == GITLINK_MODE)
                || index_mode == Some(GITLINK_MODE)
            {
                self.exclude(&root_id, &rel_path, SnapshotExclusionReason::Submodule);
                continue;
            }
            let disk_path = join_relative(&info.dir, &raw_path);
            let disk = if has_unsafe_ancestor(&info.dir, &raw_path) {
                Disk::Missing
            } else {
                inspect(&disk_path)?
            };
            let is_tracked = origin == SnapshotFileOrigin::TrackedModified;
            let mut clean_checked = false;
            let (kind, content, link_target) = match disk {
                Disk::Missing | Disk::Directory => {
                    if is_tracked && head_entry.is_some() && git_mode != SnapshotGitMode::None {
                        deletions.push(rel_path);
                    }
                    continue;
                }
                Disk::Special => {
                    self.exclude(&root_id, &rel_path, SnapshotExclusionReason::SpecialFile);
                    continue;
                }
                Disk::Symlink { target } => (SnapshotFileKind::Symlink, None, Some(target)),
                Disk::File { size, unix_exec } => {
                    // A symlink checked out as a plain file (core.symlinks=false).
                    let stored_as_link = unix_exec.is_none()
                        && (index_mode == Some(SYMLINK_MODE)
                            || (index_mode.is_none()
                                && head_entry.is_some_and(|entry| entry.mode == SYMLINK_MODE)));
                    let kind = if stored_as_link {
                        SnapshotFileKind::Symlink
                    } else if unix_exec.unwrap_or_else(|| {
                        index_mode
                            .or(head_entry.map(|entry| entry.mode.as_str()))
                            .is_some_and(|mode| mode == EXEC_MODE)
                    }) {
                        SnapshotFileKind::Exec
                    } else {
                        SnapshotFileKind::File
                    };
                    // With git history, a clean tracked file is skipped on a
                    // streamed hash before its size or exclusion matters and
                    // before it is read into memory.
                    if is_tracked
                        && git_mode != SnapshotGitMode::None
                        && let Some(entry) = head_entry
                    {
                        clean_checked = true;
                        if entry.mode == expected_mode(kind)
                            && self
                                .object_format
                                .blob_oid_of_file(&disk_path, size)
                                .is_ok_and(|oid| oid == entry.oid)
                        {
                            continue;
                        }
                    }
                    if self.excludes.is_match(&rel_path) {
                        self.exclude(&root_id, &rel_path, SnapshotExclusionReason::ExcludeGlob);
                        continue;
                    }
                    if size > self.limits.max_file_bytes {
                        self.exclude(&root_id, &rel_path, SnapshotExclusionReason::TooLarge);
                        continue;
                    }
                    let bytes = match read_regular_file_nofollow_bounded(
                        &disk_path,
                        self.limits.max_file_bytes,
                    ) {
                        Ok(bytes) => bytes,
                        Err(BoundedReadError::TooLarge) => {
                            self.exclude(&root_id, &rel_path, SnapshotExclusionReason::TooLarge);
                            continue;
                        }
                        Err(BoundedReadError::Io(error)) => {
                            return Err(io_error("snapshot_read_failed", &disk_path, &error));
                        }
                    };
                    if stored_as_link {
                        let target = String::from_utf8_lossy(&bytes).into_owned();
                        (kind, None, Some(target))
                    } else {
                        (kind, Some(bytes), None)
                    }
                }
            };

            // Clean tracked entries stay out of the overlay unless there is no
            // git history to check them out from.
            let raw_bytes: &[u8] = match (&content, &link_target) {
                (Some(bytes), _) => bytes,
                (None, Some(target)) => target.as_bytes(),
                (None, None) => &[],
            };
            let mut origin = origin;
            if is_tracked && !clean_checked {
                let clean = head_entry.is_some_and(|entry| {
                    entry.mode == expected_mode(kind)
                        && entry.oid == self.object_format.blob_oid(raw_bytes)
                });
                if clean {
                    if git_mode != SnapshotGitMode::None {
                        continue;
                    }
                    origin = SnapshotFileOrigin::TrackedClean;
                }
            }
            if self.excludes.is_match(&rel_path) {
                self.exclude(&root_id, &rel_path, SnapshotExclusionReason::ExcludeGlob);
                continue;
            }

            if self.secret_scan {
                if let Some(rule) = filename_secret_rule(&rel_path) {
                    self.findings.push(SecretFinding {
                        root_id: root_id.clone(),
                        rel_path: rel_path.clone(),
                        rule_id: rule.to_string(),
                        line: None,
                    });
                }
                if matches!(
                    origin,
                    SnapshotFileOrigin::Untracked | SnapshotFileOrigin::IgnoredSelected
                ) && let Some(bytes) = content.as_ref()
                    && bytes.len() as u64 <= WORKSPACE_SNAPSHOT_SECRET_SCAN_MAX_BYTES
                {
                    for (rule, line) in scan_content_for_secrets(bytes) {
                        self.findings.push(SecretFinding {
                            root_id: root_id.clone(),
                            rel_path: rel_path.clone(),
                            rule_id: rule.to_string(),
                            line: Some(line),
                        });
                    }
                }
            }

            let sha256 = sha256_hex(raw_bytes);
            let size = raw_bytes.len() as u64;
            self.file_count += 1;
            if self.file_count > self.limits.max_file_count {
                return Err(limit_exceeded("file_count"));
            }
            if let Some(bytes) = content.as_ref() {
                self.total_bytes += size;
                if self.total_bytes > self.limits.max_total_bytes {
                    return Err(limit_exceeded("total_bytes"));
                }
                self.writer.add(&sha256, bytes)?;
            }
            entries.push(SnapshotFileEntry {
                rel_path,
                kind,
                size,
                sha256,
                origin,
                link_target,
            });
        }
        Ok(SnapshotRootFiles {
            root_id,
            entries,
            deletions,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worktree_porcelain_parses_locked_detached_and_prunable() {
        let output = "worktree /src/app\nHEAD 1111111111111111111111111111111111111111\nbranch refs/heads/main\n\nworktree /src/wt\nHEAD 2222222222222222222222222222222222222222\ndetached\nlocked reason here\n\nworktree /src/gone\nHEAD 3333333333333333333333333333333333333333\nbranch refs/heads/gone\nprunable gitdir file points to non-existent location\n";
        let parsed = parse_worktree_porcelain(output);
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0].branch.as_deref(), Some("main"));
        assert!(parsed[1].detached && parsed[1].locked);
        assert!(parsed[2].prunable);
    }

    #[test]
    fn pack_workspace_snapshot_writes_manifest_atomically_without_tmp_leftovers() {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("repo");
        fs::create_dir_all(&repo).unwrap();
        let run_git = |args: &[&str]| {
            let output = std::process::Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(["-c", "core.autocrlf=false", "-c", "commit.gpgsign=false"])
                .args(args)
                .env("GIT_AUTHOR_NAME", "Fixture")
                .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
                .env("GIT_COMMITTER_NAME", "Fixture")
                .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
                .output()
                .expect("spawn git");
            assert!(
                output.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        run_git(&["init", "-q", "-b", "main"]);
        fs::write(repo.join("hello.txt"), b"hello\n").unwrap();
        run_git(&["add", "-A"]);
        run_git(&["commit", "-q", "-m", "initial"]);

        let out_dir = temp.path().join("packed");
        let packed = pack_workspace_snapshot(
            &repo,
            &out_dir,
            &PackOptions::new(temp.path().join("staging")),
        )
        .expect("pack snapshot");
        let loaded = crate::read_manifest(&out_dir).expect("read packed manifest");
        assert_eq!(loaded.snapshot_id, packed.manifest.snapshot_id);

        let entries: Vec<String> = fs::read_dir(&out_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            entries.iter().all(|name| !name.ends_with(".tmp")),
            "unexpected temp files alongside manifest.json: {entries:?}"
        );
        assert!(entries.iter().any(|name| name == MANIFEST_FILE_NAME));
    }
}
