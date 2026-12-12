//! Fixture round-trips for the Workspace Snapshot packer/unpacker
//! (spec §A.6 / §C.6, local → local).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use vibex_core::workspace_snapshot::{
    SnapshotExclusionReason, SnapshotFileEntry, SnapshotFileKind, SnapshotFileOrigin,
    SnapshotGitMode, SnapshotRootKind, SnapshotSelection, SnapshotSymlinkPolicy,
};
use vibex_workspace_snapshot::{
    MANIFEST_FILE_NAME, ManagedWorktreeHint, PackOptions, RestoreOptions, STAGING_REPO_PREFIX,
    pack_workspace_snapshot, read_manifest, restore_workspace_snapshot, sweep_stale_staging_repos,
};

const SECRET_VALUE: &str = "sk-proj-abcdefghijklmnopqrstuvwx0123";

fn git_output(dir: &Path, args: &[&str]) -> Vec<u8> {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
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
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

fn git(dir: &Path, args: &[&str]) -> String {
    String::from_utf8(git_output(dir, args)).expect("utf8")
}

fn write(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, bytes).unwrap();
}

fn symlinks_supported(dir: &Path) -> bool {
    let target = dir.join("probe-target");
    let link = dir.join("probe-link");
    fs::write(&target, b"x").unwrap();
    #[cfg(unix)]
    let created = std::os::unix::fs::symlink("probe-target", &link).is_ok();
    #[cfg(windows)]
    let created = std::os::windows::fs::symlink_file("probe-target", &link).is_ok();
    let _ = fs::remove_file(&link);
    let _ = fs::remove_file(&target);
    created
}

struct Fixture {
    _temp: tempfile::TempDir,
    base: PathBuf,
    repo: PathBuf,
    managed_wt: PathBuf,
    external_wt: PathBuf,
    staging_root: PathBuf,
    with_symlink: bool,
}

/// Repo with 3 branches, an annotated tag, 2 stashes, staged + unstaged
/// changes, an untracked file, an ignored `.env`, an exec bit, CRLF content,
/// a deleted tracked file, and a managed + an external (locked, detached)
/// worktree.
fn fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().join("src-machine");
    let repo = base.join("app");
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["config", "core.autocrlf", "false"]);
    git(&repo, &["config", "core.symlinks", "true"]);

    write(&repo.join("README.md"), b"# app\n");
    write(&repo.join("src/lib.rs"), b"pub fn one() -> u32 { 1 }\n");
    write(&repo.join("script.sh"), b"#!/bin/sh\necho hi\n");
    write(&repo.join("crlf.txt"), b"line one\r\nline two\r\n");
    write(&repo.join("docs/note.crlf"), b"converted\nby attributes\n");
    write(&repo.join(".gitattributes"), b"*.crlf text eol=crlf\n");
    write(&repo.join("to_delete.txt"), b"bye\n");
    write(&repo.join(".gitignore"), b".env\ntarget/\n");
    git(&repo, &["add", "-A"]);
    git(&repo, &["update-index", "--chmod=+x", "script.sh"]);
    git(&repo, &["commit", "-q", "-m", "initial"]);
    git(&repo, &["tag", "-a", "v1", "-m", "release one"]);

    git(&repo, &["checkout", "-q", "-b", "feature-a"]);
    write(&repo.join("src/a.rs"), b"pub const A: u8 = 1;\n");
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "feature a"]);
    git(&repo, &["checkout", "-q", "-b", "feature-b", "main"]);
    write(&repo.join("src/b.rs"), b"pub const B: u8 = 2;\n");
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "feature b"]);
    git(&repo, &["checkout", "-q", "main"]);

    // Two stashes with distinct messages.
    write(&repo.join("README.md"), b"# app\nstash one\n");
    git(&repo, &["stash", "push", "-q", "-m", "first stash"]);
    write(&repo.join("src/lib.rs"), b"pub fn one() -> u32 { 11 }\n");
    git(&repo, &["stash", "push", "-q", "-m", "second stash"]);

    // Re-checkout so docs/note.crlf gets its CRLF working-tree form.
    fs::remove_file(repo.join("docs/note.crlf")).unwrap();
    git(&repo, &["checkout", "--", "docs/note.crlf"]);

    // Staged change, then a different unstaged change on top.
    write(&repo.join("src/lib.rs"), b"pub fn one() -> u32 { 2 }\n");
    git(&repo, &["add", "src/lib.rs"]);
    write(&repo.join("src/lib.rs"), b"pub fn one() -> u32 { 3 }\n");
    // Staged new file.
    write(&repo.join("src/new.rs"), b"pub fn new() {}\n");
    git(&repo, &["add", "src/new.rs"]);
    // Untracked, ignored-selected, ignored-unselected, deletion.
    write(
        &repo.join("notes/todo.md"),
        b"- port the project\r\n- keep CRLF\r\n",
    );
    write(
        &repo.join(".env"),
        format!("OPENAI_API_KEY={SECRET_VALUE}\n").as_bytes(),
    );
    write(&repo.join("target/big.bin"), &[0u8; 1024]);
    fs::remove_file(repo.join("to_delete.txt")).unwrap();

    let managed_wt = base.join("worktrees").join("app-feature-a");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            managed_wt.to_str().unwrap(),
            "feature-a",
        ],
    );
    write(&managed_wt.join("src/a.rs"), b"pub const A: u8 = 42;\n");
    write(
        &managed_wt.join("wt-untracked.txt"),
        b"only in the managed worktree\n",
    );
    git(&managed_wt, &["add", "wt-untracked.txt"]);

    let external_wt = base.join("app-hotfix");
    let feature_b = git(&repo, &["rev-parse", "feature-b"]);
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            external_wt.to_str().unwrap(),
            feature_b.trim(),
        ],
    );
    write(&external_wt.join("hotfix.txt"), b"external\n");
    git(&repo, &["worktree", "lock", external_wt.to_str().unwrap()]);

    let with_symlink = symlinks_supported(&base);
    if with_symlink {
        #[cfg(unix)]
        std::os::unix::fs::symlink("README.md", repo.join("readme-link")).unwrap();
        #[cfg(windows)]
        std::os::windows::fs::symlink_file("README.md", repo.join("readme-link")).unwrap();
    }

    let staging_root = temp.path().join("runtime-tmp");
    Fixture {
        base,
        repo,
        managed_wt,
        external_wt,
        staging_root,
        with_symlink,
        _temp: temp,
    }
}

fn pack_options(fx: &Fixture, git_mode: SnapshotGitMode) -> PackOptions {
    let mut options = PackOptions::new(&fx.staging_root);
    options.selection = SnapshotSelection {
        ignored_globs: vec![".env".to_string()],
        git_mode,
        ..SnapshotSelection::default()
    };
    options.managed_worktrees = vec![ManagedWorktreeHint {
        path: fx.managed_wt.clone(),
        name: "app-feature-a".to_string(),
    }];
    options
}

fn refs_without_stash(dir: &Path) -> String {
    git(dir, &["for-each-ref", "--format=%(objectname) %(refname)"])
        .lines()
        .filter(|line| !line.ends_with(" refs/stash"))
        .map(|line| format!("{line}\n"))
        .collect()
}

fn stash_list(dir: &Path) -> String {
    git(dir, &["stash", "list", "--format=%H %gs"])
}

fn index_tree(dir: &Path) -> String {
    git(dir, &["write-tree"])
}

fn status(dir: &Path) -> String {
    git(
        dir,
        &[
            "status",
            "--porcelain=v1",
            "--untracked-files=all",
            "--ignored=no",
        ],
    )
}

#[test]
fn all_mode_round_trip_restores_refs_stashes_index_overlay_and_worktrees() {
    let fx = fixture();
    let refs_before = refs_without_stash(&fx.repo);
    let status_before = status(&fx.repo);
    let snapshot_dir = fx.base.join("snapshot");

    let packed = pack_workspace_snapshot(
        &fx.repo,
        &snapshot_dir,
        &pack_options(&fx, SnapshotGitMode::All),
    )
    .expect("pack");
    let manifest = &packed.manifest;

    // The source repository's refs are never written and staging is gone.
    assert_eq!(refs_without_stash(&fx.repo), refs_before);
    assert!(!git(&fx.repo, &["for-each-ref"]).contains("refs/vibex-port"));
    assert_eq!(status(&fx.repo), status_before);
    let leftovers: Vec<_> = fs::read_dir(&fx.staging_root)
        .unwrap()
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(STAGING_REPO_PREFIX)
        })
        .collect();
    assert!(leftovers.is_empty(), "staging repo must be deleted");

    // Manifest shape.
    let git_section = manifest.git.as_ref().unwrap();
    assert_eq!(git_section.mode, SnapshotGitMode::All);
    assert_eq!(git_section.stashes.len(), 2);
    assert_eq!(git_section.stashes[0].index, 0);
    assert!(git_section.stashes[0].message.contains("second stash"));
    assert_eq!(git_section.index_trees.len(), 3);
    assert_eq!(manifest.source.roots.len(), 3);
    let root_of = |kind: SnapshotRootKind| {
        manifest
            .source
            .roots
            .iter()
            .find(|root| root.kind == kind)
            .unwrap_or_else(|| panic!("missing {kind:?} root"))
    };
    assert_eq!(manifest.source.roots[0].kind, SnapshotRootKind::Primary);
    let managed_root = root_of(SnapshotRootKind::ManagedWorktree);
    assert_eq!(
        managed_root.managed_worktree_name.as_deref(),
        Some("app-feature-a")
    );
    assert_eq!(managed_root.branch.as_deref(), Some("feature-a"));
    let external_root = root_of(SnapshotRootKind::ExternalWorktree);
    assert!(external_root.branch.is_none() && external_root.head.is_some());
    let primary_files = manifest.root_files("primary").unwrap();
    let entry = |path: &str| -> &SnapshotFileEntry {
        primary_files
            .entries
            .iter()
            .find(|entry| entry.rel_path == path)
            .unwrap_or_else(|| panic!("missing overlay entry {path}"))
    };
    assert_eq!(
        entry("src/lib.rs").origin,
        SnapshotFileOrigin::TrackedModified
    );
    assert_eq!(entry("notes/todo.md").origin, SnapshotFileOrigin::Untracked);
    assert_eq!(entry(".env").origin, SnapshotFileOrigin::IgnoredSelected);
    assert_eq!(
        entry("docs/note.crlf").origin,
        SnapshotFileOrigin::TrackedModified
    );
    assert!(
        primary_files
            .entries
            .iter()
            .all(|entry| entry.rel_path != "README.md" && !entry.rel_path.starts_with("target/")),
        "clean tracked and unselected ignored files stay out of the overlay"
    );
    assert_eq!(primary_files.deletions, ["to_delete.txt"]);
    assert!(
        manifest
            .secret_findings
            .iter()
            .any(|finding| finding.rel_path == ".env" && finding.rule_id == "filename.dotenv")
    );
    assert!(manifest.secret_findings.iter().any(|finding| {
        finding.rel_path == ".env"
            && finding.rule_id.starts_with("content.")
            && finding.line == Some(1)
    }));
    let manifest_text = fs::read_to_string(snapshot_dir.join(MANIFEST_FILE_NAME)).unwrap();
    assert!(!manifest_text.contains(SECRET_VALUE));
    assert!(!format!("{:?}", manifest.secret_findings).contains(SECRET_VALUE));
    if fx.with_symlink {
        let link = entry("readme-link");
        assert_eq!(link.kind, SnapshotFileKind::Symlink);
        assert_eq!(link.link_target.as_deref(), Some("README.md"));
    }

    // Restore onto a fresh location.
    let target_base = fx.base.parent().unwrap().join("dst-machine");
    let primary_target = target_base.join("app");
    let mut options = RestoreOptions::new(&primary_target);
    options.worktree_targets = BTreeMap::from([(
        managed_root.root_id.clone(),
        target_base.join("worktrees").join("app-feature-a"),
    )]);
    let report = restore_workspace_snapshot(&snapshot_dir, &options).expect("restore");
    assert!(
        report.verified,
        "verify failures: {:?}",
        report.verify_failures
    );
    assert!(report.skipped_symlinks.is_empty());
    let managed_target = target_base.join("worktrees").join("app-feature-a");
    let external_target = target_base.join("app-hotfix");

    // Refs, stashes (order + messages), and index trees equal the source.
    assert_eq!(
        refs_without_stash(&primary_target),
        refs_without_stash(&fx.repo)
    );
    assert_eq!(stash_list(&primary_target), stash_list(&fx.repo));
    assert!(!git(&primary_target, &["for-each-ref"]).contains("refs/vibex-port"));
    assert_eq!(index_tree(&primary_target), index_tree(&fx.repo));
    assert_eq!(index_tree(&managed_target), index_tree(&fx.managed_wt));
    assert_eq!(index_tree(&external_target), index_tree(&fx.external_wt));
    assert_eq!(
        git(&primary_target, &["diff", "--cached", "--name-status"]),
        git(&fx.repo, &["diff", "--cached", "--name-status"])
    );
    assert_eq!(status(&primary_target), status(&fx.repo));
    assert_eq!(status(&managed_target), status(&fx.managed_wt));
    assert_eq!(status(&external_target), status(&fx.external_wt));

    // Byte-for-byte content (CRLF preserved, no conversion).
    for path in [
        "crlf.txt",
        "docs/note.crlf",
        "src/lib.rs",
        "src/new.rs",
        "notes/todo.md",
        ".env",
        "README.md",
    ] {
        assert_eq!(
            fs::read(primary_target.join(path)).unwrap(),
            fs::read(fx.repo.join(path)).unwrap(),
            "{path}"
        );
    }
    assert_eq!(
        fs::read(primary_target.join("crlf.txt")).unwrap(),
        b"line one\r\nline two\r\n"
    );
    assert!(!primary_target.join("to_delete.txt").exists());
    assert!(!primary_target.join("target").exists());
    assert!(
        git(&primary_target, &["ls-files", "-s", "script.sh"]).starts_with("100755"),
        "exec bit restored from the index"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = fs::metadata(primary_target.join("script.sh"))
            .unwrap()
            .permissions()
            .mode();
        assert_ne!(mode & 0o111, 0);
    }
    if fx.with_symlink {
        assert_eq!(
            fs::read_link(primary_target.join("readme-link")).unwrap(),
            PathBuf::from("README.md")
        );
    }
    assert!(!primary_target.join(".git/info/attributes").exists());

    // Worktrees: branch, detached + locked, overlays.
    let listing = git(&primary_target, &["worktree", "list", "--porcelain"]);
    assert!(listing.contains("branch refs/heads/feature-a"));
    assert!(listing.contains("detached"));
    assert!(listing.contains("locked"));
    assert_eq!(
        fs::read(managed_target.join("src/a.rs")).unwrap(),
        b"pub const A: u8 = 42;\n"
    );
    assert!(managed_target.join("wt-untracked.txt").exists());
    assert_eq!(
        fs::read(external_target.join("hotfix.txt")).unwrap(),
        b"external\n"
    );

    // The rewrite map covers every root.
    let map = report.path_rewrite_map();
    assert_eq!(map.pairs.len(), 3);
    let rewriter = map.compile();
    let separator = std::path::MAIN_SEPARATOR;
    let source_file = format!("{}{separator}src{separator}a.rs", managed_root.path);
    assert_eq!(
        rewriter.rewrite_path(&source_file).map(PathBuf::from),
        Some(managed_target.join("src").join("a.rs"))
    );
}

#[test]
fn restore_refuses_existing_targets_and_corrupt_or_unsafe_manifests() {
    let fx = fixture();
    let snapshot_dir = fx.base.join("snapshot");
    pack_workspace_snapshot(
        &fx.repo,
        &snapshot_dir,
        &pack_options(&fx, SnapshotGitMode::All),
    )
    .expect("pack");
    let target_base = fx.base.parent().unwrap().join("dst");

    // Non-empty target.
    let occupied = target_base.join("occupied");
    write(&occupied.join("keep.txt"), b"mine");
    let error = restore_workspace_snapshot(&snapshot_dir, &RestoreOptions::new(&occupied))
        .expect_err("non-empty target");
    assert_eq!(error.code, "port_target_conflict");
    assert_eq!(fs::read(occupied.join("keep.txt")).unwrap(), b"mine");

    // Zip-slip entry in the manifest: rejected before anything is created.
    let manifest_path = snapshot_dir.join(MANIFEST_FILE_NAME);
    let original = fs::read_to_string(&manifest_path).unwrap();
    let mut manifest = read_manifest(&snapshot_dir).unwrap();
    manifest.files[0].entries[0].rel_path = "../escape.txt".to_string();
    fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    let fresh = target_base.join("fresh");
    let error = restore_workspace_snapshot(&snapshot_dir, &RestoreOptions::new(&fresh))
        .expect_err("zip slip");
    assert_eq!(error.code, "snapshot_path_invalid");
    assert!(!fresh.exists());

    // Windows-invalid names are rejected on Windows targets only.
    let mut manifest = read_manifest(&snapshot_dir).unwrap();
    manifest.files[0].entries[0].rel_path = "notes/aux.md".to_string();
    fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    if cfg!(windows) {
        let error = restore_workspace_snapshot(&snapshot_dir, &RestoreOptions::new(&fresh))
            .expect_err("reserved name");
        assert_eq!(error.code, "snapshot_path_unrepresentable");
        assert!(!fresh.exists());
    }

    // Corrupt part.
    fs::write(&manifest_path, &original).unwrap();
    let manifest = read_manifest(&snapshot_dir).unwrap();
    let pack = manifest
        .parts
        .iter()
        .find(|part| part.part_id.starts_with("blob-pack"))
        .unwrap();
    let pack_path = snapshot_dir.join("parts").join(&pack.part_id);
    let mut bytes = fs::read(&pack_path).unwrap();
    bytes[0] ^= 0xff;
    fs::write(&pack_path, bytes).unwrap();
    let error = restore_workspace_snapshot(&snapshot_dir, &RestoreOptions::new(&fresh))
        .expect_err("corrupt part");
    assert_eq!(error.code, "snapshot_part_corrupt");
    assert!(!fresh.exists());

    // Unknown schema major.
    let mut value: serde_json::Value = serde_json::from_str(&original).unwrap();
    value["schema"] = "vibex-workspace-snapshot.v2".into();
    fs::write(&manifest_path, serde_json::to_vec(&value).unwrap()).unwrap();
    assert_eq!(
        read_manifest(&snapshot_dir).unwrap_err().code,
        "snapshot_schema_unsupported"
    );
}

#[test]
fn symlink_entries_restore_or_fail_actionably_unless_skipped() {
    let fx = fixture();
    let snapshot_dir = fx.base.join("snapshot");
    let mut options = pack_options(&fx, SnapshotGitMode::All);
    options.selection.include_roots = vec!["primary".to_string()];
    pack_workspace_snapshot(&fx.repo, &snapshot_dir, &options).expect("pack");

    // Inject a link entry so the test runs on targets without symlink support.
    let manifest_path = snapshot_dir.join(MANIFEST_FILE_NAME);
    let mut manifest = read_manifest(&snapshot_dir).unwrap();
    let primary = manifest
        .files
        .iter_mut()
        .find(|files| files.root_id == "primary")
        .unwrap();
    primary
        .entries
        .retain(|entry| entry.rel_path != "injected-link");
    primary.entries.push(SnapshotFileEntry {
        rel_path: "injected-link".to_string(),
        kind: SnapshotFileKind::Symlink,
        size: 9,
        sha256: sha256_hex(b"README.md"),
        origin: SnapshotFileOrigin::Untracked,
        link_target: Some("README.md".to_string()),
    });
    fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();

    let target_base = fx.base.parent().unwrap().join("dst");
    let strict = restore_workspace_snapshot(
        &snapshot_dir,
        &RestoreOptions::new(target_base.join("strict")),
    );
    let can_link = symlinks_supported(&fx.base);
    match strict {
        Ok(report) => {
            assert!(can_link);
            assert!(report.verified, "{:?}", report.verify_failures);
            assert_eq!(
                fs::read_link(target_base.join("strict").join("injected-link")).unwrap(),
                PathBuf::from("README.md")
            );
        }
        Err(error) => {
            assert!(!can_link);
            assert_eq!(error.code, "snapshot_symlink_unsupported");
            assert!(
                error
                    .diagnostics
                    .iter()
                    .any(|diag| diag.key == "links" && diag.value.contains("injected-link"))
            );
            assert!(
                !target_base.join("strict").exists(),
                "failed restore rolls back"
            );
        }
    }

    let mut skip = RestoreOptions::new(target_base.join("skip"));
    skip.symlinks = SnapshotSymlinkPolicy::Skip;
    let report = restore_workspace_snapshot(&snapshot_dir, &skip).expect("skip restore");
    assert!(report.verified, "{:?}", report.verify_failures);
    if can_link {
        assert!(report.skipped_symlinks.is_empty());
    } else {
        assert_eq!(report.skipped_symlinks, ["primary:injected-link"]);
        assert!(!target_base.join("skip").join("injected-link").exists());
    }
}

#[test]
fn none_mode_ships_tracked_clean_files_without_git_and_honours_limits() {
    let fx = fixture();
    let snapshot_dir = fx.base.join("snapshot-none");
    let mut options = pack_options(&fx, SnapshotGitMode::None);
    options.selection.include_roots = vec!["primary".to_string()];
    options.selection.exclude_globs = vec!["notes/**".to_string()];
    options.selection.max_file_bytes = Some(512);
    let packed = pack_workspace_snapshot(&fx.repo, &snapshot_dir, &options).expect("pack");
    assert!(packed.manifest.git.is_none());
    assert_eq!(packed.manifest.source.roots.len(), 1);
    let files = packed.manifest.root_files("primary").unwrap();
    assert!(files.deletions.is_empty());
    assert!(files.entries.iter().any(|entry| {
        entry.rel_path == "README.md" && entry.origin == SnapshotFileOrigin::TrackedClean
    }));
    assert!(packed.manifest.exclusions.entries.iter().any(|exclusion| {
        exclusion.rel_path == "notes/todo.md"
            && exclusion.reason == SnapshotExclusionReason::ExcludeGlob
    }));

    let target = fx.base.parent().unwrap().join("worker-job").join("ws");
    let report = restore_workspace_snapshot(&snapshot_dir, &RestoreOptions::new(&target))
        .expect("restore none");
    assert!(report.verified, "{:?}", report.verify_failures);
    assert!(!target.join(".git").exists());
    assert_eq!(
        fs::read(target.join("crlf.txt")).unwrap(),
        b"line one\r\nline two\r\n"
    );
    assert_eq!(
        fs::read(target.join("src/lib.rs")).unwrap(),
        b"pub fn one() -> u32 { 3 }\n"
    );
    assert!(!target.join("notes").exists());

    let mut tiny = pack_options(&fx, SnapshotGitMode::None);
    tiny.selection.max_total_bytes = Some(16);
    let error = pack_workspace_snapshot(&fx.repo, &fx.base.join("snapshot-tiny"), &tiny)
        .expect_err("limit");
    assert_eq!(error.code, "snapshot_limit_exceeded");
    assert!(
        !fx.base
            .join("snapshot-tiny")
            .join(MANIFEST_FILE_NAME)
            .exists()
    );
}

#[test]
fn head_mode_bundles_only_head_and_restores_the_branch() {
    let fx = fixture();
    let snapshot_dir = fx.base.join("snapshot-head");
    let packed = pack_workspace_snapshot(
        &fx.repo,
        &snapshot_dir,
        &pack_options(&fx, SnapshotGitMode::Head),
    )
    .expect("pack");
    assert_eq!(packed.manifest.source.roots.len(), 1);
    let target = fx.base.parent().unwrap().join("head-target");
    let report = restore_workspace_snapshot(&snapshot_dir, &RestoreOptions::new(&target))
        .expect("restore head");
    assert!(report.verified, "{:?}", report.verify_failures);
    assert_eq!(
        git(&target, &["rev-parse", "HEAD"]),
        git(&fx.repo, &["rev-parse", "HEAD"])
    );
    assert_eq!(
        git(&target, &["symbolic-ref", "--short", "HEAD"]).trim(),
        "main"
    );
    assert!(
        git(&target, &["branch", "--list", "feature-a"])
            .trim()
            .is_empty()
    );
    assert_eq!(
        fs::read(target.join("src/lib.rs")).unwrap(),
        b"pub fn one() -> u32 { 3 }\n"
    );
}

#[test]
fn stale_staging_repositories_are_swept_by_prefix() {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir_all(
        temp.path()
            .join(format!("{STAGING_REPO_PREFIX}dead.git/objects")),
    )
    .unwrap();
    fs::create_dir_all(temp.path().join("unrelated.git")).unwrap();
    assert_eq!(
        sweep_stale_staging_repos(temp.path(), Duration::from_secs(3600)),
        0
    );
    assert_eq!(sweep_stale_staging_repos(temp.path(), Duration::ZERO), 1);
    assert!(temp.path().join("unrelated.git").exists());
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
