//! Adapter helpers bridging Vibex Git patches and merge-conflict files into
//! `gpui_component::diff::{Diff, DiffState, DiffFile}`.

use std::ops::Range;
use std::sync::Arc;

use gpui::{Context, ElementId, Entity, Hsla, Subscription};
use gpui_component::{
    diff::{
        DiffAnnotation, DiffConflictResolution, DiffDecoration, DiffFile, DiffLinePosition,
        DiffLineRange, DiffParseError, DiffParseOptions, DiffSide, DiffSpanHighlight, DiffState,
    },
    input::TextareaState,
};
use vibex_core::{FileEncoding, FileLineEnding, GitBlameLine};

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
        // Span both columns in Split diff mode so the review composer and saved
        // comment card (bounded by max-width) stay legible instead of being
        // squeezed into a narrow half-column.
        DiffAnnotation::line(self.element_id(), self.anchor_position()).full_width()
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

/// One search hit inside an upstream [`DiffState`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DiffFindMatch {
    pub(super) position: DiffLinePosition,
    pub(super) span: Range<usize>,
}

/// Find every UTF-8 byte-range match of `query` across all files in `state`.
///
/// Caps total matches at 5,000 so searching a single character in a massive
/// patch stays responsive on the UI thread.
pub(super) fn collect_diff_find_matches(
    state: &DiffState,
    query: &str,
    case_sensitive: bool,
) -> Vec<DiffFindMatch> {
    const MAX_MATCHES: usize = 5_000;
    if query.is_empty() {
        return Vec::new();
    }
    let needle = if case_sensitive {
        query.to_string()
    } else {
        query.to_lowercase()
    };
    if needle.is_empty() {
        return Vec::new();
    }
    let mut matches = Vec::new();
    for file in state.files() {
        for (position, line_text) in file.source_lines() {
            let line = line_text.as_ref();
            if case_sensitive {
                for (start, matched) in line.match_indices(&needle) {
                    matches.push(DiffFindMatch {
                        position: position.clone(),
                        span: start..(start + matched.len()),
                    });
                    if matches.len() >= MAX_MATCHES {
                        return matches;
                    }
                }
            } else {
                // Map lowercase byte offsets back to original UTF-8 character
                // boundaries safely (handles ASCII and multi-byte CJK/Unicode).
                let lower = line.to_lowercase();
                if lower.len() == line.len() {
                    for (start, matched) in lower.match_indices(&needle) {
                        let end = start + matched.len();
                        if line.is_char_boundary(start) && line.is_char_boundary(end) {
                            matches.push(DiffFindMatch {
                                position: position.clone(),
                                span: start..end,
                            });
                            if matches.len() >= MAX_MATCHES {
                                return matches;
                            }
                        }
                    }
                } else {
                    let orig_chars: Vec<(usize, char)> = line.char_indices().collect();
                    let lower_chars: Vec<char> = needle.chars().collect();
                    let lower_line: Vec<char> = orig_chars
                        .iter()
                        .map(|(_, ch)| ch.to_lowercase().next().unwrap_or(*ch))
                        .collect();
                    let n = lower_chars.len();
                    if n > 0 && lower_line.len() >= n {
                        let mut i = 0;
                        while i + n <= lower_line.len() {
                            if lower_line[i..i + n] == lower_chars[..] {
                                let start = orig_chars[i].0;
                                let end = orig_chars
                                    .get(i + n)
                                    .map_or(line.len(), |(byte_ix, _)| *byte_ix);
                                matches.push(DiffFindMatch {
                                    position: position.clone(),
                                    span: start..end,
                                });
                                if matches.len() >= MAX_MATCHES {
                                    return matches;
                                }
                                i += n;
                            } else {
                                i += 1;
                            }
                        }
                    }
                }
            }
        }
    }
    matches
}

/// Convert Diff search hits into upstream [`DiffSpanHighlight`]s, emphasizing
/// the active match.
pub(super) fn build_diff_find_highlights(
    matches: &[DiffFindMatch],
    current: usize,
    match_bg: Hsla,
    active_bg: Hsla,
    active_fg: Hsla,
) -> Vec<DiffSpanHighlight> {
    matches
        .iter()
        .enumerate()
        .map(|(ix, hit)| {
            if ix == current {
                DiffSpanHighlight::new(hit.position.clone(), hit.span.clone())
                    .with_background(active_bg)
                    .with_foreground(active_fg)
            } else {
                DiffSpanHighlight::new(hit.position.clone(), hit.span.clone())
                    .with_background(match_bg)
            }
        })
        .collect()
}

/// Look up the Git blame record for a 1-based editor line number.
pub(super) fn lookup_blame_line(
    lines: &[GitBlameLine],
    one_based_line: u32,
) -> Option<&GitBlameLine> {
    lines
        .binary_search_by_key(&one_based_line, |line| line.line_number)
        .ok()
        .map(|ix| &lines[ix])
        .or_else(|| lines.iter().find(|line| line.line_number == one_based_line))
}

/// Format a compact relative age for a Git blame timestamp (e.g. `3d ago`).
pub(super) fn format_blame_age(authored_at_ms: Option<i64>, now_ms: i64) -> String {
    let Some(at_ms) = authored_at_ms else {
        return String::new();
    };
    let delta_secs = ((now_ms - at_ms) / 1000).max(0);
    if delta_secs < 60 {
        "just now".to_string()
    } else if delta_secs < 3_600 {
        format!("{}m ago", delta_secs / 60)
    } else if delta_secs < 86_400 {
        format!("{}h ago", delta_secs / 3_600)
    } else if delta_secs < 86_400 * 30 {
        format!("{}d ago", delta_secs / 86_400)
    } else if delta_secs < 86_400 * 365 {
        format!("{}mo ago", delta_secs / (86_400 * 30))
    } else {
        format!("{}y ago", delta_secs / (86_400 * 365))
    }
}

/// One self-contained single-hunk unified patch extracted from a single-file
/// Git diff so it can be staged, unstaged, or reverted via `git apply`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DiffHunkPatch {
    pub(super) index: usize,
    pub(super) original_start: usize,
    pub(super) modified_start: usize,
    pub(super) patch: String,
}

/// Split a single-file tracked unified diff into standalone `git apply`-ready
/// single-hunk patches. Returns empty for untracked/new files, binary patches,
/// or combined conflict diffs (`diff --cc`).
pub(super) fn extract_single_file_hunk_patches(raw_diff: &str) -> Vec<DiffHunkPatch> {
    if raw_diff.trim().is_empty() || is_combined_git_diff(raw_diff) {
        return Vec::new();
    }
    let mut header_lines = Vec::new();
    let mut hunk_starts = Vec::new();
    let lines: Vec<&str> = raw_diff.split_inclusive('\n').collect();
    let mut diff_header_count = 0usize;

    for (ix, &line) in lines.iter().enumerate() {
        let stripped = line.trim_end_matches(['\r', '\n']);
        if stripped.starts_with("diff --git ") {
            diff_header_count += 1;
            if diff_header_count > 1 {
                // Only extract hunk patches for single-file diffs.
                return Vec::new();
            }
        }
        if stripped.starts_with("Binary files ")
            || stripped == "GIT binary patch"
            || stripped.starts_with("new file mode ")
            || stripped == "--- /dev/null"
        {
            return Vec::new();
        }
        if stripped.starts_with("@@ ") {
            hunk_starts.push(ix);
        } else if hunk_starts.is_empty() {
            header_lines.push(line);
        }
    }

    if hunk_starts.is_empty() {
        return Vec::new();
    }
    let has_both_headers = header_lines.iter().any(|l| l.starts_with("--- "))
        && header_lines.iter().any(|l| l.starts_with("+++ "));
    if !has_both_headers {
        return Vec::new();
    }

    let file_header: String = header_lines.into_iter().collect();
    let mut out = Vec::with_capacity(hunk_starts.len());
    for (hunk_idx, &start_ix) in hunk_starts.iter().enumerate() {
        let end_ix = hunk_starts
            .get(hunk_idx + 1)
            .copied()
            .unwrap_or(lines.len());
        let header_line = lines[start_ix].trim_end_matches(['\r', '\n']);
        let (orig_start, mod_start) = parse_hunk_starts(header_line).unwrap_or((1, 1));
        let mut patch = String::with_capacity(file_header.len() + 256);
        patch.push_str(&file_header);
        for &line in &lines[start_ix..end_ix] {
            patch.push_str(line);
        }
        if !patch.ends_with('\n') {
            patch.push('\n');
        }
        out.push(DiffHunkPatch {
            index: hunk_idx,
            original_start: orig_start,
            modified_start: mod_start,
            patch,
        });
    }
    out
}

fn parse_hunk_starts(header: &str) -> Option<(usize, usize)> {
    let body = header.strip_prefix("@@ ")?;
    let (ranges, _) = body.split_once(" @@")?;
    let mut parts = ranges.split_whitespace();
    let old = parts.next()?.strip_prefix('-')?;
    let new = parts.next()?.strip_prefix('+')?;
    let old_start = old.split(',').next()?.parse::<usize>().ok()?;
    let new_start = new.split(',').next()?.parse::<usize>().ok()?;
    Some((old_start, new_start))
}

/// Choose the hunk index closest to (at or preceding) the top visible diff line.
pub(super) fn active_hunk_index(
    hunks: &[DiffHunkPatch],
    top_line: Option<&DiffLinePosition>,
) -> usize {
    if hunks.is_empty() {
        return 0;
    }
    let Some(pos) = top_line else {
        return 0;
    };
    let line = pos.line();
    let mut best = 0usize;
    for (ix, hunk) in hunks.iter().enumerate() {
        let hunk_line = match pos.side() {
            DiffSide::Original => hunk.original_start,
            DiffSide::Modified => hunk.modified_start,
        };
        if hunk_line <= line.saturating_add(2) {
            best = ix;
        } else {
            break;
        }
    }
    best
}

/// Retained upstream `DiffState` for one preview tab (Git diff, commit, stash,
/// or conflict resolution surface).
pub(super) struct UpstreamDiffStateEntry {
    pub(super) revision: String,
    pub(super) state: Entity<DiffState>,
    pub(super) hunk_patches: Arc<Vec<DiffHunkPatch>>,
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
    if end < raw_patch.len() {
        raw_patch.get(..end)
    } else {
        None
    }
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

    #[gpui::test]
    fn diff_find_matches_case_and_unicode_and_blame_lookup_finds_lines(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(gpui_component::init);
        let patch = concat!(
            "diff --git a/src/lib.rs b/src/lib.rs\n",
            "--- a/src/lib.rs\n",
            "+++ b/src/lib.rs\n",
            "@@ -1,2 +1,3 @@\n",
            " // 查找 Hello world\n",
            "-let hello = 1;\n",
            "+let HELLO = 2;\n",
            "+let 中文查找 = hello;\n",
        );
        let files = parse_git_patch_files(patch, false, test_language).expect("parse");
        let state = cx.new(|cx| DiffState::new(files, cx));
        cx.update(|cx| {
            let guard = state.read(cx);
            let insensitive = collect_diff_find_matches(guard, "hello", false);
            assert_eq!(insensitive.len(), 4);
            let sensitive = collect_diff_find_matches(guard, "HELLO", true);
            assert_eq!(sensitive.len(), 1);
            assert_eq!(sensitive[0].position.line(), 2);
            let cjk = collect_diff_find_matches(guard, "查找", false);
            assert_eq!(cjk.len(), 2);
        });

        let blame = vec![
            GitBlameLine {
                line_number: 1,
                commit_hash: "aaaa1111".into(),
                short_hash: "aaaa111".into(),
                author_name: "Ada".into(),
                authored_at_ms: Some(1_700_000_000_000),
                summary: "init".into(),
                content: "fn main() {}".into(),
            },
            GitBlameLine {
                line_number: 5,
                commit_hash: "bbbb2222".into(),
                short_hash: "bbbb222".into(),
                author_name: "Bob".into(),
                authored_at_ms: Some(1_700_003_600_000),
                summary: "fix".into(),
                content: "    run();".into(),
            },
        ];
        assert_eq!(
            lookup_blame_line(&blame, 5).map(|l| l.author_name.as_str()),
            Some("Bob")
        );
        assert!(lookup_blame_line(&blame, 3).is_none());
        assert_eq!(
            format_blame_age(Some(1_700_000_000_000), 1_700_007_200_000),
            "2h ago"
        );
    }

    #[test]
    fn extracts_standalone_single_hunk_patches_and_selects_active_hunk() {
        let two_hunk_diff = concat!(
            "diff --git a/src/lib.rs b/src/lib.rs\n",
            "index 1111111..2222222 100644\n",
            "--- a/src/lib.rs\n",
            "+++ b/src/lib.rs\n",
            "@@ -1,3 +1,3 @@\n",
            " fn a() {\n",
            "-    1\n",
            "+    2\n",
            " }\n",
            "@@ -30,3 +30,3 @@\n",
            " fn b() {\n",
            "-    3\n",
            "+    4\n",
            " }\n",
        );
        let hunks = extract_single_file_hunk_patches(two_hunk_diff);
        assert_eq!(hunks.len(), 2);
        assert_eq!(hunks[0].modified_start, 1);
        assert_eq!(hunks[1].modified_start, 30);
        assert!(hunks[0].patch.contains("@@ -1,3 +1,3 @@"));
        assert!(!hunks[0].patch.contains("@@ -30,3 +30,3 @@"));
        assert!(hunks[1].patch.contains("--- a/src/lib.rs"));
        assert!(hunks[1].patch.contains("@@ -30,3 +30,3 @@"));

        let top_near_second = DiffLinePosition::new("src/lib.rs", DiffSide::Modified, 31);
        assert_eq!(active_hunk_index(&hunks, Some(&top_near_second)), 1);
        let top_near_first = DiffLinePosition::new("src/lib.rs", DiffSide::Modified, 2);
        assert_eq!(active_hunk_index(&hunks, Some(&top_near_first)), 0);

        // New untracked files should return no hunk patches (whole-file stage applies).
        let untracked = "diff --git a/dev/null b/new.rs\nnew file mode 100644\n--- /dev/null\n+++ b/new.rs\n@@ -0,0 +1 @@\n+hi\n";
        assert!(extract_single_file_hunk_patches(untracked).is_empty());
    }

    #[test]
    fn review_annotations_span_full_width_in_split_diff() {
        let note = DiffReviewAnnotation {
            id: 7,
            range: DiffLineRange::new("src/lib.rs", DiffSide::Modified, 10, 12),
            excerpt: "let x = 1;".to_string(),
            language: "rust",
            scope: DiffAnnotationScope::WorkingTree { staged: false },
            draft_input: None,
            body: "Check overflow".to_string(),
            _input_subscription: None,
        };
        let annotation = note.to_diff_annotation();
        assert!(annotation.is_full_width());
    }
}
