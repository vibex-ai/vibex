//! Adapter helpers bridging Vibex Git patches and merge-conflict files into
//! `gpui_component::diff::{Diff, DiffState, DiffFile}`.

use std::sync::Arc;

use gpui::{Context, ElementId, Entity, Hsla, Subscription};
use gpui_component::{
    diff::{
        DiffAnnotation, DiffConflictResolution, DiffDecoration, DiffFile, DiffLinePosition,
        DiffLineRange, DiffParseError, DiffParseOptions, DiffSide, DiffState,
    },
    input::TextareaState,
};
use vibex_core::{FileEncoding, FileLineEnding};

/// Maximum excerpt length embedded per diff annotation in the Agent prompt so
/// large multi-line selections stay concise and readable.
const DIFF_REVIEW_EXCERPT_MAX_LINES: usize = 40;
const DIFF_REVIEW_EXCERPT_MAX_BYTES: usize = 2_400;

/// Origin of a diff review comment, shown in the generated Agent prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum DiffAnnotationScope {
    WorkingTree { staged: bool },
    Conflict,
    Commit { short_hash: String },
    Stash { reference: String },
}

/// One inline line-range review annotation attached to a Diff tab.
pub(super) struct DiffReviewAnnotation {
    pub(super) id: u64,
    pub(super) range: DiffLineRange,
    pub(super) excerpt: String,
    pub(super) language: &'static str,
    pub(super) scope: DiffAnnotationScope,
    /// Present while the user is composing a new draft or editing a saved note.
    pub(super) draft_input: Option<Entity<TextareaState>>,
    /// Last saved body text (empty for an unsaved new draft).
    pub(super) body: String,
    pub(super) _input_subscription: Option<Subscription>,
}

/// Lightweight cloneable view snapshot captured before handing closures to
/// `Diff::render_annotation`, avoiding re-entrant reads on `CodeWorkbench`.
#[derive(Clone)]
pub(super) struct DiffReviewCardSnapshot {
    pub(super) id: u64,
    pub(super) range: DiffLineRange,
    pub(super) body: String,
    pub(super) draft_input: Option<Entity<TextareaState>>,
}

impl DiffReviewAnnotation {
    pub(super) fn element_id(&self) -> ElementId {
        ElementId::Name(format!("diff-review-note:{}", self.id).into())
    }

    pub(super) fn anchor_position(&self) -> DiffLinePosition {
        DiffLinePosition::new(
            self.range.path().clone(),
            self.range.end_side(),
            self.range.end(),
        )
    }

    pub(super) fn to_diff_annotation(&self) -> DiffAnnotation {
        DiffAnnotation::line(self.element_id(), self.anchor_position())
    }

    pub(super) fn to_diff_decoration(&self, draft_bg: Hsla, saved_bg: Hsla) -> DiffDecoration {
        let bg = if self.draft_input.is_some() {
            draft_bg
        } else {
            saved_bg
        };
        DiffDecoration::new(self.range.clone()).with_background(bg)
    }

    pub(super) fn is_saved(&self) -> bool {
        self.draft_input.is_none() && !self.body.trim().is_empty()
    }

    pub(super) fn snapshot(&self) -> DiffReviewCardSnapshot {
        DiffReviewCardSnapshot {
            id: self.id,
            range: self.range.clone(),
            body: self.body.clone(),
            draft_input: self.draft_input.clone(),
        }
    }
}

/// Read the exact source lines covered by `range` from `diff_state` using its
/// public selection projection, restoring any prior selection afterward.
pub(super) fn extract_diff_range_excerpt(
    state: &mut DiffState,
    range: &DiffLineRange,
    cx: &mut Context<DiffState>,
) -> String {
    let previous = state.selected_lines();
    state.set_selected_lines(Some(range.clone()), cx);
    let raw = state.selected_text(cx);
    // Clear selection once the user commits to annotating so the line-range
    // decoration owns the highlight cleanly without lingering blue selection.
    if previous.as_ref() == Some(range) {
        state.set_selected_lines(None, cx);
    } else {
        state.set_selected_lines(previous, cx);
    }
    truncate_review_excerpt(&raw)
}

fn truncate_review_excerpt(raw: &str) -> String {
    let trimmed = raw.trim_end_matches(['\r', '\n']);
    if trimmed.is_empty() {
        return String::new();
    }
    let mut lines = trimmed.lines();
    let mut out = String::new();
    let mut truncated = false;
    for (kept, line) in lines.by_ref().enumerate() {
        if kept >= DIFF_REVIEW_EXCERPT_MAX_LINES {
            truncated = true;
            break;
        }
        let next_len = out.len() + usize::from(!out.is_empty()) + line.len();
        if next_len > DIFF_REVIEW_EXCERPT_MAX_BYTES && !out.is_empty() {
            truncated = true;
            break;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(line);
    }
    if lines.next().is_some() {
        truncated = true;
    }
    if truncated {
        out.push_str("\n...");
    }
    out
}

/// Compact clickable-style location label shown on inline review cards and
/// embedded as `@path#L...` references in Agent prompts.
pub(super) fn format_diff_line_range_label(range: &DiffLineRange) -> String {
    let path = range.path();
    let start = range.start();
    let end = range.end();
    if range.side() != range.end_side() {
        format!(
            "{path}#L{start} ({})..L{end} ({})",
            diff_side_tag(range.side()),
            diff_side_tag(range.end_side())
        )
    } else if start == end {
        if range.side() == DiffSide::Original {
            format!("{path}#L{start} (original)")
        } else {
            format!("{path}#L{start}")
        }
    } else if range.side() == DiffSide::Original {
        format!("{path}#L{start}-L{end} (original)")
    } else {
        format!("{path}#L{start}-L{end}")
    }
}

fn format_diff_mention_anchor(range: &DiffLineRange) -> String {
    let path = range.path();
    let start = range.start();
    let end = range.end();
    if start == end {
        format!("@{path}#L{start}")
    } else {
        format!("@{path}#L{start}-L{end}")
    }
}

fn diff_side_tag(side: DiffSide) -> &'static str {
    match side {
        DiffSide::Original => "original",
        DiffSide::Modified => "modified",
    }
}

fn format_scope_tag(scope: &DiffAnnotationScope) -> String {
    match scope {
        DiffAnnotationScope::WorkingTree { staged: true } => "staged diff".to_string(),
        DiffAnnotationScope::WorkingTree { staged: false } => "unstaged diff".to_string(),
        DiffAnnotationScope::Conflict => "merge conflict".to_string(),
        DiffAnnotationScope::Commit { short_hash } => format!("commit {short_hash}"),
        DiffAnnotationScope::Stash { reference } => format!("stash {reference}"),
    }
}

/// Format one or more diff review comments into a structured Agent prompt with
/// `@path#L...` anchors and fenced code excerpts.
pub(super) fn format_diff_review_prompt(
    items: &[(&DiffLineRange, &str, &str, &DiffAnnotationScope, &str)],
) -> String {
    if items.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    if items.len() == 1 {
        let (range, excerpt, language, scope, comment) = items[0];
        let anchor = format_diff_mention_anchor(range);
        let side_note = if range.side() != range.end_side() {
            format!(
                " ({} → {})",
                diff_side_tag(range.side()),
                diff_side_tag(range.end_side())
            )
        } else if range.side() == DiffSide::Original {
            " (original)".to_string()
        } else {
            String::new()
        };
        out.push_str(&format!(
            "{anchor}{side_note} [{}]\n",
            format_scope_tag(scope)
        ));
        if !excerpt.trim().is_empty() {
            let lang = if language == "text" { "" } else { language };
            out.push_str(&format!("```{lang}\n{excerpt}\n```\n"));
        }
        out.push_str(comment.trim());
        return out;
    }

    out.push_str("Diff review comments:\n");
    for (idx, (range, excerpt, language, scope, comment)) in items.iter().enumerate() {
        let anchor = format_diff_mention_anchor(range);
        let side_note = if range.side() != range.end_side() {
            format!(
                " ({} → {})",
                diff_side_tag(range.side()),
                diff_side_tag(range.end_side())
            )
        } else if range.side() == DiffSide::Original {
            " (original)".to_string()
        } else {
            String::new()
        };
        out.push_str(&format!(
            "\n{}. {anchor}{side_note} [{}]\n",
            idx + 1,
            format_scope_tag(scope)
        ));
        if !excerpt.trim().is_empty() {
            let lang = if *language == "text" { "" } else { language };
            out.push_str(&format!("```{lang}\n{excerpt}\n```\n"));
        }
        out.push_str(comment.trim());
        out.push('\n');
    }
    out.trim_end().to_string()
}

/// Retained upstream `DiffState` for one preview tab (Git diff, commit, stash,
/// or conflict resolution surface).
pub(super) struct UpstreamDiffStateEntry {
    pub(super) revision: String,
    pub(super) state: Entity<DiffState>,
    pub(super) _subscription: Subscription,
}

/// Snapshot of a conflicted working-tree file read from the workspace backend
/// so it can be parsed into `DiffFile::parse_conflicts` and saved safely back
/// to disk with optimistic revision checking.
#[derive(Debug, Clone)]
pub(super) struct LoadedConflictFile {
    pub(super) revision: Option<String>,
    pub(super) content: Arc<str>,
    pub(super) encoding: FileEncoding,
    pub(super) line_ending: FileLineEnding,
    pub(super) is_binary: bool,
    pub(super) truncated: bool,
}

/// Returns `true` when `raw_patch` contains a Git combined/conflict diff header
/// (`diff --cc`, `diff --combined`, or `@@@`) that `DiffFile::parse` rejects.
pub(super) fn is_combined_git_diff(raw_patch: &str) -> bool {
    raw_patch.lines().any(|line| {
        line.starts_with("diff --cc ")
            || line.starts_with("diff --combined ")
            || line.starts_with("@@@")
    })
}

/// Parse a Git unified patch into upstream [`DiffFile`]s with Tree-sitter
/// language hints aligned to Vibex's `language_for_path` mapping.
///
/// When `truncated` is true, tolerates short hunks and retries once after
/// stripping an incomplete trailing header cut off at the byte limit.
pub(super) fn parse_git_patch_files(
    raw_patch: &str,
    truncated: bool,
    language_for_path: impl Fn(&str) -> &'static str,
) -> Result<Vec<DiffFile>, DiffParseError> {
    if raw_patch.trim().is_empty() {
        return Ok(Vec::new());
    }
    let options = DiffParseOptions::new().truncated_hunks(true);
    let parsed = match DiffFile::parse_with(raw_patch, options) {
        Ok(files) => Ok(files),
        Err(first_err) if truncated => {
            if let Some(trimmed) = trim_incomplete_truncated_tail(raw_patch) {
                if trimmed.trim().is_empty() {
                    Ok(Vec::new())
                } else {
                    DiffFile::parse_with(trimmed, options).or(Err(first_err))
                }
            } else {
                Err(first_err)
            }
        }
        Err(err) => Err(err),
    }?;
    Ok(parsed
        .into_iter()
        .map(|file| {
            let lang = language_for_path(file.path().as_ref());
            file.with_language(lang)
        })
        .collect())
}

/// When `truncate_diff` cuts a patch mid-header (for example right after
/// `diff --git ...` or `--- a/...` without its matching `+++ b/...`, or inside
/// an incomplete `@@ ...` hunk header), drop that trailing partial header so
/// every preceding file/hunk still renders with upstream `Diff`.
fn trim_incomplete_truncated_tail(raw_patch: &str) -> Option<&str> {
    let mut end = raw_patch.len();
    // Drop a trailing partial line without a terminating newline first.
    if !raw_patch.ends_with('\n')
        && let Some(pos) = raw_patch.rfind('\n')
    {
        end = pos + 1;
    }
    // Walk backward past any incomplete file-header tail lacking a hunk or
    // matching `+++` header.
    let slice = &raw_patch[..end];
    if let Some(last_diff) = slice.rfind("\ndiff --git ") {
        let tail = &slice[last_diff + 1..];
        let has_hunk = tail.lines().any(|line| line.starts_with("@@ "));
        let has_binary = tail
            .lines()
            .any(|line| line.starts_with("Binary files ") || line == "GIT binary patch");
        let has_both_sides = tail.lines().any(|line| line.starts_with("--- "))
            && tail.lines().any(|line| line.starts_with("+++ "));
        if !has_hunk && !has_binary && !has_both_sides {
            return Some(&raw_patch[..last_diff + 1]);
        }
    }
    // If the tail ends on a dangling `--- ` or incomplete `@@ ` line, trim it.
    let trimmed_end = slice.trim_end_matches('\n');
    if let Some(last_line_start) = trimmed_end.rfind('\n').map(|pos| pos + 1).or(Some(0)) {
        let last_line = &trimmed_end[last_line_start..];
        if last_line.starts_with("--- ")
            || last_line.starts_with("diff --git ")
            || (last_line.starts_with("@@ ") && !last_line[3..].contains(" @@"))
        {
            return Some(&raw_patch[..last_line_start]);
        }
    }
    (end < raw_patch.len()).then_some(&raw_patch[..end])
}

/// Parse a working-tree file containing Git conflict markers (`<<<<<<<`,
/// optional diff3 `|||||||`, `=======`, `>>>>>>>`) into an upstream
/// [`DiffFile`] with Vibex's aligned syntax language.
pub(super) fn parse_conflict_diff_file(
    path: &str,
    content: &str,
    language: &'static str,
) -> Result<DiffFile, DiffParseError> {
    DiffFile::parse_conflicts(path, content).map(|file| file.with_language(language))
}

/// Build an upstream [`DiffFile`] comparing two full snapshots of the same
/// file (for example, disk version vs unsaved local editor buffer).
pub(super) fn build_text_comparison_diff_file(
    path: &str,
    original: &str,
    modified: &str,
    language: &'static str,
) -> DiffFile {
    let diff = similar::TextDiff::from_lines(original, modified);
    let patch = diff
        .unified_diff()
        .context_radius(3)
        .header(&format!("a/{path}"), &format!("b/{path}"))
        .to_string();
    if patch.trim().is_empty() {
        return DiffFile::unchanged(path, modified).with_language(language);
    }
    DiffFile::parse_with(&patch, DiffParseOptions::new().truncated_hunks(true))
        .ok()
        .and_then(|mut files| files.drain(..).next())
        .map(|file| file.with_language(language))
        .unwrap_or_else(|| DiffFile::unchanged(path, modified).with_language(language))
}

/// Count `(resolved, total)` conflicts for `path` inside `state`.
pub(super) fn conflict_resolution_progress(state: &DiffState, path: &str) -> (usize, usize) {
    let Some(file) = state
        .files()
        .iter()
        .find(|file| file.path().as_ref() == path)
    else {
        return (0, 0);
    };
    let total = file.conflicts().len();
    let resolved = (0..total)
        .filter(|&ix| state.conflict_resolution(path, ix).is_some())
        .count();
    (resolved, total)
}

/// Apply one [`DiffConflictResolution`] to every unresolved conflict (or all
/// conflicts when `overwrite_existing` is true) in `path`.
pub(super) fn resolve_all_conflicts(
    state: &mut DiffState,
    path: &str,
    resolution: DiffConflictResolution,
    overwrite_existing: bool,
    cx: &mut Context<DiffState>,
) {
    let total = state
        .files()
        .iter()
        .find(|file| file.path().as_ref() == path)
        .map_or(0, |file| file.conflicts().len());
    for ix in 0..total {
        if overwrite_existing || state.conflict_resolution(path, ix).is_none() {
            state.resolve_conflict(path, ix, Some(resolution), cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AppContext as _;
    use gpui_component::diff::DiffFileStatus;

    fn test_language(path: &str) -> &'static str {
        if path.ends_with(".rs") {
            "rust"
        } else if path.ends_with(".jsx") {
            "tsx"
        } else {
            "text"
        }
    }

    #[test]
    fn parses_standard_and_untracked_git_patches_with_language_hints() {
        let patch = concat!(
            "diff --git a/src/App.jsx b/src/App.jsx\n",
            "index 1111111..2222222 100644\n",
            "--- a/src/App.jsx\n",
            "+++ b/src/App.jsx\n",
            "@@ -1,2 +1,2 @@\n",
            "-export const x = <Old />;\n",
            "+export const x = <New />;\n",
            " export default x;\n",
        );
        let files = parse_git_patch_files(patch, false, test_language).expect("parse patch");
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path().as_ref(), "src/App.jsx");
        assert_eq!(files[0].language().as_ref(), "tsx");
        assert_eq!(files[0].additions(), 1);
        assert_eq!(files[0].deletions(), 1);

        let untracked = concat!(
            "diff --git a/dev/null b/src/new.rs\n",
            "new file mode 100644\n",
            "--- /dev/null\n",
            "+++ b/src/new.rs\n",
            "@@ -0,0 +1,2 @@\n",
            "+pub fn hi() {}\n",
            "+pub fn bye() {}\n",
        );
        let added = parse_git_patch_files(untracked, false, test_language).expect("parse added");
        assert_eq!(added.len(), 1);
        assert_eq!(added[0].status(), DiffFileStatus::Added);
        assert_eq!(added[0].language().as_ref(), "rust");
        assert_eq!(added[0].additions(), 2);
    }

    #[test]
    fn recovers_truncated_patch_cut_inside_trailing_header() {
        let truncated_patch = concat!(
            "diff --git a/src/a.rs b/src/a.rs\n",
            "--- a/src/a.rs\n",
            "+++ b/src/a.rs\n",
            "@@ -1,2 +1,2 @@\n",
            "-old\n",
            "+new\n",
            " keep\n",
            "diff --git a/src/b.rs b/src/b.rs\n",
            "--- a/src/b.rs\n",
        );
        let files =
            parse_git_patch_files(truncated_patch, true, test_language).expect("recover patch");
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path().as_ref(), "src/a.rs");
    }

    #[test]
    fn detects_combined_diffs_and_parses_conflict_markers_including_diff3() {
        let combined = "diff --cc src/lib.rs\nindex a,b..c\n@@@ -1,2 -1,2 +1,6 @@@\n";
        assert!(is_combined_git_diff(combined));
        assert!(parse_git_patch_files(combined, false, test_language).is_err());

        let conflicted = concat!(
            "fn retry() -> u32 {\n",
            "<<<<<<< HEAD\n",
            "    3\n",
            "||||||| base\n",
            "    2\n",
            "=======\n",
            "    5\n",
            ">>>>>>> feature\n",
            "}\n",
        );
        let file = parse_conflict_diff_file("src/lib.rs", conflicted, "rust")
            .expect("parse conflict markers");
        assert_eq!(file.status(), DiffFileStatus::Conflicted);
        assert_eq!(file.language().as_ref(), "rust");
        assert_eq!(file.conflicts().len(), 1);
        assert_eq!(file.conflicts()[0].current_label().as_ref(), "HEAD");
        assert_eq!(
            file.conflicts()[0].base_label().map(|s| s.as_ref()),
            Some("base")
        );
        assert_eq!(file.conflicts()[0].incoming_label().as_ref(), "feature");
    }

    #[test]
    fn builds_text_comparison_diff_for_disk_vs_local_modal() {
        let file = build_text_comparison_diff_file(
            "src/lib.rs",
            "let a = 1;\nlet b = 2;\n",
            "let a = 1;\nlet b = 42;\n",
            "rust",
        );
        assert_eq!(file.status(), DiffFileStatus::Modified);
        assert_eq!(file.language().as_ref(), "rust");
        assert_eq!(file.additions(), 1);
        assert_eq!(file.deletions(), 1);

        let same = build_text_comparison_diff_file("src/lib.rs", "same\n", "same\n", "rust");
        assert_eq!(same.status(), DiffFileStatus::Unchanged);
    }

    #[gpui::test]
    fn resolves_conflicts_and_produces_marker_free_source_text(cx: &mut gpui::TestAppContext) {
        cx.update(gpui_component::init);
        let conflicted = concat!(
            "fn retry() -> u32 {\n",
            "<<<<<<< HEAD\n",
            "    3\n",
            "=======\n",
            "    5\n",
            ">>>>>>> feature\n",
            "}\n",
            "fn timeout() -> u32 {\n",
            "<<<<<<< HEAD\n",
            "    10\n",
            "=======\n",
            "    20\n",
            ">>>>>>> feature\n",
            "}\n",
        );
        let file = parse_conflict_diff_file("src/lib.rs", conflicted, "rust")
            .expect("parse two conflicts");
        let state = cx.new(|cx| DiffState::new([file], cx));

        cx.update(|cx| {
            assert_eq!(
                conflict_resolution_progress(state.read(cx), "src/lib.rs"),
                (0, 2)
            );
            assert!(state.read(cx).resolved_text("src/lib.rs").is_none());

            // Resolve first conflict to Current, then bulk-resolve remaining to Incoming.
            state.update(cx, |s, cx| {
                s.resolve_conflict("src/lib.rs", 0, Some(DiffConflictResolution::Current), cx);
            });
            assert_eq!(
                conflict_resolution_progress(state.read(cx), "src/lib.rs"),
                (1, 2)
            );
            assert!(state.read(cx).resolved_text("src/lib.rs").is_none());

            state.update(cx, |s, cx| {
                resolve_all_conflicts(s, "src/lib.rs", DiffConflictResolution::Incoming, false, cx);
            });
            assert_eq!(
                conflict_resolution_progress(state.read(cx), "src/lib.rs"),
                (2, 2)
            );
            let resolved = state
                .read(cx)
                .resolved_text("src/lib.rs")
                .expect("all conflicts resolved");
            assert_eq!(
                resolved,
                "fn retry() -> u32 {\n    3\n}\nfn timeout() -> u32 {\n    20\n}\n"
            );
        });
    }

    #[gpui::test]
    fn extracts_excerpt_and_formats_single_and_batch_review_prompts(cx: &mut gpui::TestAppContext) {
        cx.update(gpui_component::init);
        let patch = concat!(
            "diff --git a/src/lib.rs b/src/lib.rs\n",
            "--- a/src/lib.rs\n",
            "+++ b/src/lib.rs\n",
            "@@ -1,3 +1,4 @@\n",
            " pub fn run() {\n",
            "-    old();\n",
            "+    step_one();\n",
            "+    step_two();\n",
            " }\n",
        );
        let files = parse_git_patch_files(patch, false, test_language).expect("parse");
        let state = cx.new(|cx| DiffState::new(files, cx));
        let range = DiffLineRange::new("src/lib.rs", DiffSide::Modified, 2, 3);
        let excerpt = state.update(cx, |s, cx| extract_diff_range_excerpt(s, &range, cx));
        assert_eq!(excerpt, "    step_one();\n    step_two();");

        let scope = DiffAnnotationScope::WorkingTree { staged: false };
        let single = format_diff_review_prompt(&[(
            &range,
            &excerpt,
            "rust",
            &scope,
            "Handle errors here instead of panicking.",
        )]);
        assert!(single.starts_with("@src/lib.rs#L2-L3 [unstaged diff]\n```rust\n"));
        assert!(single.contains("step_one();"));
        assert!(single.ends_with("Handle errors here instead of panicking."));

        let old_range = DiffLineRange::new("src/lib.rs", DiffSide::Original, 2, 2);
        let commit_scope = DiffAnnotationScope::Commit {
            short_hash: "d6fc152f".into(),
        };
        let batch = format_diff_review_prompt(&[
            (&range, &excerpt, "rust", &scope, "Check error handling"),
            (
                &old_range,
                "    old();",
                "rust",
                &commit_scope,
                "Keep fallback path",
            ),
        ]);
        assert!(batch.starts_with("Diff review comments:\n"));
        assert!(batch.contains("1. @src/lib.rs#L2-L3 [unstaged diff]"));
        assert!(batch.contains("2. @src/lib.rs#L2 (original) [commit d6fc152f]"));
    }
}
