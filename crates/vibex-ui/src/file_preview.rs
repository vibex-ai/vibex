//! Pure file-reference parsing, line-range slicing, and workspace path
//! resolution shared by desktop file hover previews and inline file chips.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

/// Maximum rendered lines inside a hover preview popover.
pub const FILE_HOVER_MAX_LINES: usize = 400;
/// Maximum rendered characters inside a hover preview popover.
pub const FILE_HOVER_MAX_CHARS: usize = 40_000;
/// Maximum characters kept per line before clipping with an ellipsis.
pub const FILE_HOVER_MAX_LINE_CHARS: usize = 2_000;
/// Context lines kept before a targeted line when slicing a long file.
pub const FILE_HOVER_CONTEXT_BEFORE: usize = 120;
/// Maximum entries shown in a folder hover preview.
pub const FILE_HOVER_MAX_FOLDER_ITEMS: usize = 100;
/// Maximum workspace entries retained in [`WorkspaceFileIndex`] so giant
/// non-source workspaces (e.g. shader/asset caches) cannot bloat memory or
/// stall indexing. Shallower entries are prioritized first when capped.
pub const WORKSPACE_FILE_INDEX_MAX_ENTRIES: usize = 20_000;

/// Inclusive 1-based line range within a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FileLineRange {
    pub start: usize,
    pub end: usize,
}

impl FileLineRange {
    /// Normalizes a 1-based start line and optional end line into an inclusive range.
    pub fn normalize(start: usize, end: Option<usize>) -> Option<Self> {
        if start == 0 {
            return None;
        }
        let end = end.filter(|&value| value >= start).unwrap_or(start);
        Some(Self { start, end })
    }

    /// Formats concisely as `"42"` or `"42–50"`.
    pub fn format_compact(self) -> String {
        if self.end > self.start {
            format!("{}\u{2013}{}", self.start, self.end)
        } else {
            self.start.to_string()
        }
    }
}

/// Limits applied by [`slice_preview_text`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreviewSliceLimits {
    pub max_lines: usize,
    pub max_chars: usize,
    pub max_line_chars: usize,
    pub context_before: usize,
}

impl Default for PreviewSliceLimits {
    fn default() -> Self {
        Self {
            max_lines: FILE_HOVER_MAX_LINES,
            max_chars: FILE_HOVER_MAX_CHARS,
            max_line_chars: FILE_HOVER_MAX_LINE_CHARS,
            context_before: FILE_HOVER_CONTEXT_BEFORE,
        }
    }
}

/// One displayed line inside a bounded text preview slice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewLine {
    /// 1-based line number in the original file.
    pub number: usize,
    pub text: String,
    pub line_truncated: bool,
}

/// Bounded slice of source text ready for hover preview rendering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewTextSlice {
    pub lines: Vec<PreviewLine>,
    /// 1-based first displayed line number, or 0 when empty.
    pub start_line: usize,
    /// 1-based last displayed line number, or 0 when empty.
    pub end_line: usize,
    /// Total line count of the source text.
    pub total_lines: usize,
    /// Targeted line range clamped to `[1, total_lines]`, if requested.
    pub highlight: Option<FileLineRange>,
    pub truncated_before: bool,
    pub truncated_after: bool,
    pub truncated: bool,
    pub empty: bool,
}

/// Parses a file target with an optional trailing line/range suffix such as
/// `path.rs:42`, `path.rs:42-50`, `path.rs:42–50`, `path.rs:42:8`,
/// `path.rs#L42`, or `path.rs#L42-L50`.
pub fn parse_file_target_with_range(raw: &str) -> (String, Option<FileLineRange>) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return (String::new(), None);
    }

    if let Some((before_hash, fragment)) = trimmed.rsplit_once('#')
        && let Some(range) = parse_hash_line_range(fragment)
    {
        return (before_hash.to_string(), Some(range));
    }

    if let Some((path, range)) = split_colon_line_range(trimmed) {
        return (path.to_string(), Some(range));
    }

    (trimmed.to_string(), None)
}

fn parse_hash_line_range(fragment: &str) -> Option<FileLineRange> {
    fn strip_col(part: &str) -> &str {
        part.split_once(['C', 'c']).map_or(part, |(line, _)| line)
    }

    let frag = fragment.trim();
    let rest = frag.strip_prefix('L').or_else(|| frag.strip_prefix('l'))?;
    if let Some((start_str, end_str)) = rest.split_once('-').or_else(|| rest.split_once('\u{2013}'))
    {
        let start = parse_positive_usize(strip_col(start_str))?;
        let end_clean = end_str
            .strip_prefix('L')
            .or_else(|| end_str.strip_prefix('l'))
            .unwrap_or(end_str);
        let end = parse_positive_usize(strip_col(end_clean))?;
        return FileLineRange::normalize(start, Some(end));
    }
    let start = parse_positive_usize(strip_col(rest))?;
    FileLineRange::normalize(start, None)
}

fn split_colon_line_range(raw: &str) -> Option<(&str, FileLineRange)> {
    // Strip optional `:line:col` first.
    if let Some((without_col, col_str)) = raw.rsplit_once(':')
        && parse_positive_usize(col_str).is_some()
        && let Some((path, line_str)) = without_col.rsplit_once(':')
        && !path.is_empty()
        && !looks_like_scheme_or_drive_prefix(path)
        && let Some(line) = parse_positive_usize(line_str)
    {
        return FileLineRange::normalize(line, None).map(|range| (path, range));
    }

    let (path, suffix) = raw.rsplit_once(':')?;
    if path.is_empty() || looks_like_scheme_or_drive_prefix(path) {
        return None;
    }

    if let Some((start_str, end_str)) = suffix
        .split_once('-')
        .or_else(|| suffix.split_once('\u{2013}'))
    {
        let start = parse_positive_usize(start_str)?;
        let end = parse_positive_usize(end_str)?;
        return FileLineRange::normalize(start, Some(end)).map(|range| (path, range));
    }

    let line = parse_positive_usize(suffix)?;
    FileLineRange::normalize(line, None).map(|range| (path, range))
}

fn looks_like_scheme_or_drive_prefix(prefix: &str) -> bool {
    prefix.eq_ignore_ascii_case("file")
        || prefix.eq_ignore_ascii_case("http")
        || prefix.eq_ignore_ascii_case("https")
        || (prefix.len() == 1 && prefix.as_bytes()[0].is_ascii_alphabetic())
}

fn parse_positive_usize(value: &str) -> Option<usize> {
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let parsed = value.parse::<usize>().ok()?;
    (parsed > 0).then_some(parsed)
}

/// Slices source text into a bounded window suitable for a hover preview.
///
/// Small files render completely; large files slice around `range` (keeping
/// `context_before` lines ahead of `range.start`) while respecting line,
/// character, and per-line character caps.
pub fn slice_preview_text(
    text: &str,
    range: Option<FileLineRange>,
    limits: PreviewSliceLimits,
) -> PreviewTextSlice {
    let max_lines = limits.max_lines.max(1);
    let max_chars = limits.max_chars.max(1);
    let max_line_chars = limits.max_line_chars.max(16);
    let context_before = limits.context_before;

    let all_lines = split_logical_lines(text);
    let total_lines = all_lines.len();
    if total_lines == 0 {
        return PreviewTextSlice {
            lines: Vec::new(),
            start_line: 0,
            end_line: 0,
            total_lines: 0,
            highlight: None,
            truncated_before: false,
            truncated_after: false,
            truncated: false,
            empty: true,
        };
    }

    let highlight = range.map(|r| {
        let start = r.start.clamp(1, total_lines);
        let end = r.end.clamp(start, total_lines);
        FileLineRange { start, end }
    });

    let mut window_start = 1usize;
    if total_lines > max_lines
        && let Some(hl) = highlight
        && hl.end > max_lines
    {
        let desired = hl.start.saturating_sub(context_before).max(1);
        let max_start = total_lines.saturating_sub(max_lines).saturating_add(1);
        window_start = desired.min(max_start).max(1);
    }
    let window_end = total_lines.min(window_start.saturating_add(max_lines).saturating_sub(1));

    let build_window = |from: usize, to: usize| -> (Vec<PreviewLine>, bool, bool) {
        let mut out = Vec::with_capacity(to.saturating_sub(from).saturating_add(1));
        let mut chars = 0usize;
        let mut hit_char_limit = false;
        let mut any_line_truncated = false;
        for number in from..=to {
            let raw_line = all_lines.get(number - 1).copied().unwrap_or("");
            let (clipped, line_truncated) = clip_line_chars(raw_line, max_line_chars);
            let next_chars = chars
                .saturating_add(clipped.chars().count())
                .saturating_add(1);
            if !out.is_empty() && next_chars > max_chars {
                hit_char_limit = true;
                break;
            }
            if line_truncated {
                any_line_truncated = true;
            }
            chars = next_chars;
            out.push(PreviewLine {
                number,
                text: clipped,
                line_truncated,
            });
        }
        (out, hit_char_limit, any_line_truncated)
    };

    let (mut lines, mut hit_char_limit, mut any_line_truncated) =
        build_window(window_start, window_end);

    // If extremely long lines exhausted the character budget before reaching
    // the targeted line, recenter closer to the target.
    if let Some(hl) = highlight
        && lines.last().is_some_and(|last| last.number < hl.start)
        && window_start < hl.start
    {
        let recentered_start = hl.start.saturating_sub(context_before.min(8)).max(1);
        let recentered_end =
            total_lines.min(recentered_start.saturating_add(max_lines).saturating_sub(1));
        window_start = recentered_start;
        (lines, hit_char_limit, any_line_truncated) = build_window(window_start, recentered_end);
        if lines.last().is_some_and(|last| last.number < hl.start) {
            let fallback_end =
                total_lines.min(hl.start.saturating_add(max_lines).saturating_sub(1));
            (lines, hit_char_limit, any_line_truncated) = build_window(hl.start, fallback_end);
        }
    }

    let start_line = lines.first().map_or(0, |line| line.number);
    let end_line = lines.last().map_or(0, |line| line.number);
    let truncated_before = start_line > 1;
    let truncated_after = end_line < total_lines || hit_char_limit;
    PreviewTextSlice {
        lines,
        start_line,
        end_line,
        total_lines,
        highlight,
        truncated_before,
        truncated_after,
        truncated: truncated_before || truncated_after || any_line_truncated,
        empty: false,
    }
}

fn split_logical_lines(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut lines = Vec::new();
    let mut start = 0usize;
    let bytes = text.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'\n' {
            let line_end = if index > start && bytes[index - 1] == b'\r' {
                index - 1
            } else {
                index
            };
            lines.push(&text[start..line_end]);
            start = index + 1;
        }
        index += 1;
    }
    if start < text.len() {
        let mut end = text.len();
        if bytes.last() == Some(&b'\r') {
            end -= 1;
        }
        lines.push(&text[start..end]);
    }
    lines
}

fn clip_line_chars(line: &str, max_chars: usize) -> (String, bool) {
    for (count, (byte_idx, _)) in line.char_indices().enumerate() {
        if count == max_chars {
            let mut out = String::with_capacity(byte_idx + 3);
            out.push_str(&line[..byte_idx]);
            out.push('\u{2026}');
            return (out, true);
        }
    }
    (line.to_string(), false)
}

/// Snapshot of known workspace paths used to upgrade inline-code file mentions
/// (such as `` `src/lib.rs:298-300` `` or `` `ConnectionService.java:170-185` ``)
/// into interactive file chips without false positives on ordinary identifiers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkspaceFileIndex {
    pub workspace_root: Option<String>,
    /// Exact workspace-relative file paths (`/`-separated).
    files: HashSet<Arc<str>>,
    /// Exact workspace-relative directory paths (`/`-separated, no trailing `/`).
    directories: HashSet<Arc<str>>,
    /// Basename -> matching relative file paths (for unambiguous short mentions
    /// and O(k) suffix lookup without scanning every indexed file).
    by_basename: HashMap<Arc<str>, Vec<Arc<str>>>,
    /// Compact deterministic fingerprint for plugin parser-revision invalidation.
    fingerprint: u64,
}

fn deterministic_str_hash(value: &str) -> u64 {
    use std::hash::{Hash, Hasher};

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

fn path_slash_depth(path: &str) -> usize {
    path.bytes().filter(|&b| b == b'/').count()
}

fn retain_shallowest_entries(entries: &mut Vec<(String, bool)>, cap: usize) {
    if entries.len() <= cap {
        return;
    }
    const MAX_DEPTH_BUCKET: usize = 32;
    let mut counts = [0usize; MAX_DEPTH_BUCKET + 1];
    for (path, _) in entries.iter() {
        let depth = path_slash_depth(path).min(MAX_DEPTH_BUCKET);
        counts[depth] += 1;
    }
    let mut remaining = cap;
    let mut cutoff_depth = MAX_DEPTH_BUCKET;
    for (depth, &count) in counts.iter().enumerate() {
        if count <= remaining {
            remaining -= count;
        } else {
            cutoff_depth = depth;
            break;
        }
    }
    let mut cutoff_budget = remaining;
    entries.retain(|(path, _)| {
        let depth = path_slash_depth(path).min(MAX_DEPTH_BUCKET);
        if depth < cutoff_depth {
            true
        } else if depth == cutoff_depth && cutoff_budget > 0 {
            cutoff_budget -= 1;
            true
        } else {
            false
        }
    });
}

impl WorkspaceFileIndex {
    pub fn new(
        workspace_root: Option<String>,
        entries: impl IntoIterator<Item = (String, bool)>,
    ) -> Self {
        use std::hash::{Hash, Hasher};

        let mut normalized: Vec<(String, bool)> = entries
            .into_iter()
            .filter_map(|(raw_path, is_dir)| {
                let norm = normalize_relative_slash_path(&raw_path);
                (!norm.is_empty()).then_some((norm, is_dir))
            })
            .collect();
        retain_shallowest_entries(&mut normalized, WORKSPACE_FILE_INDEX_MAX_ENTRIES);

        let estimated_files = normalized.iter().filter(|(_, is_dir)| !*is_dir).count();
        let estimated_dirs = normalized.len().saturating_sub(estimated_files);
        let mut files: HashSet<Arc<str>> = HashSet::with_capacity(estimated_files);
        let mut directories: HashSet<Arc<str>> = HashSet::with_capacity(estimated_dirs);
        let mut by_basename: HashMap<Arc<str>, Vec<Arc<str>>> =
            HashMap::with_capacity(estimated_files);
        let mut files_mix: u64 = 0;
        let mut dirs_mix: u64 = 0;

        for (norm, is_dir) in normalized {
            if is_dir {
                let path_arc = if directories.contains(norm.as_str()) {
                    None
                } else {
                    let arc: Arc<str> = Arc::from(norm.as_str());
                    dirs_mix = dirs_mix.wrapping_add(deterministic_str_hash(&arc));
                    directories.insert(arc.clone());
                    Some(arc)
                };
                let mut cursor = path_arc.as_deref().unwrap_or(norm.as_str());
                while let Some((parent, _)) = cursor.rsplit_once('/') {
                    if parent.is_empty() || directories.contains(parent) {
                        break;
                    }
                    let parent_arc: Arc<str> = Arc::from(parent);
                    dirs_mix = dirs_mix.wrapping_add(deterministic_str_hash(&parent_arc));
                    directories.insert(parent_arc);
                    cursor = parent;
                }
            } else {
                let inserted_arc = if files.contains(norm.as_str()) {
                    None
                } else {
                    let arc: Arc<str> = Arc::from(norm.as_str());
                    files_mix = files_mix.wrapping_add(deterministic_str_hash(&arc));
                    files.insert(arc.clone());
                    if let Some(base) = arc.rsplit('/').next().filter(|s| !s.is_empty()) {
                        if let Some(bucket) = by_basename.get_mut(base) {
                            bucket.push(arc.clone());
                        } else {
                            by_basename.insert(Arc::from(base), vec![arc.clone()]);
                        }
                    }
                    Some(arc)
                };
                let mut cursor = inserted_arc.as_deref().unwrap_or(norm.as_str());
                while let Some((parent, _)) = cursor.rsplit_once('/') {
                    if parent.is_empty() || directories.contains(parent) {
                        break;
                    }
                    let parent_arc: Arc<str> = Arc::from(parent);
                    dirs_mix = dirs_mix.wrapping_add(deterministic_str_hash(&parent_arc));
                    directories.insert(parent_arc);
                    cursor = parent;
                }
            }
        }

        for bucket in by_basename.values_mut() {
            if bucket.len() > 1 {
                bucket.sort_unstable();
            }
        }

        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        workspace_root.hash(&mut hasher);
        files.len().hash(&mut hasher);
        directories.len().hash(&mut hasher);
        files_mix.hash(&mut hasher);
        dirs_mix.hash(&mut hasher);
        Self {
            workspace_root,
            files,
            directories,
            by_basename,
            fingerprint: hasher.finish(),
        }
    }

    pub fn fingerprint(&self) -> u64 {
        self.fingerprint
    }

    pub fn file_count(&self) -> usize {
        self.files.len()
    }

    pub fn directory_count(&self) -> usize {
        self.directories.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.directories.is_empty() && self.workspace_root.is_none()
    }

    pub fn contains_file(&self, relative: &str) -> bool {
        self.files.contains(relative)
    }

    pub fn contains_directory(&self, relative: &str) -> bool {
        self.directories.contains(relative)
    }

    /// Resolves an unambiguous `/`-delimited path suffix by indexing into
    /// `by_basename` on the trailing filename segment, avoiding an O(N) scan
    /// over all indexed workspace files.
    fn resolve_unique_suffix(&self, norm: &str) -> Option<&str> {
        let base = norm.rsplit('/').next()?;
        if base.is_empty() {
            return None;
        }
        let candidates = self.by_basename.get(base)?;
        let suffix = format!("/{norm}");
        let mut matched: Option<&str> = None;
        for file in candidates {
            if file.ends_with(&suffix) {
                if matched.is_some() {
                    return None;
                }
                matched = Some(file.as_ref());
            }
        }
        matched
    }

    /// Resolves a normalized workspace-relative path, unambiguous suffix, or
    /// unique filename basename against the indexed workspace tree.
    ///
    /// Returns `(resolved_relative_path, is_directory)`.
    pub fn resolve_relative_entry(&self, candidate: &str) -> Option<(String, bool)> {
        let norm = normalize_relative_slash_path(candidate);
        if norm.is_empty() {
            return None;
        }
        if self.files.contains(norm.as_str()) {
            return Some((norm, false));
        }
        if self.directories.contains(norm.as_str()) {
            return Some((norm, true));
        }
        if norm.contains('/') {
            if let Some(found) = self.resolve_unique_suffix(&norm) {
                return Some((found.to_string(), false));
            }
        } else if looks_like_filename(&norm)
            && let Some(matches) = self.by_basename.get(norm.as_str())
            && matches.len() == 1
        {
            return Some((matches[0].to_string(), false));
        }
        None
    }
}

/// Resolved inline-code reference pointing to a real workspace file or folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedInlineFileRef {
    /// Workspace-relative path (`/`-separated).
    pub path: String,
    /// Concise display label (e.g. `"lib.rs"` or `"apps/mobile/src"`).
    pub display_name: String,
    pub range: Option<FileLineRange>,
    pub is_directory: bool,
}

impl ResolvedInlineFileRef {
    /// Target string combining path and optional line range (`"path:start-end"`).
    pub fn target_with_range(&self) -> String {
        match self.range {
            Some(range) if !self.is_directory => {
                format!("{}:{}", self.path, range.format_compact())
            }
            _ => self.path.clone(),
        }
    }

    /// Visible chip label combining display name and optional line range.
    pub fn chip_label(&self) -> String {
        match self.range {
            Some(range) if !self.is_directory => {
                format!("{}:{}", self.display_name, range.format_compact())
            }
            _ => self.display_name.clone(),
        }
    }
}

/// Resolves a Markdown inline-code span into a workspace file/folder reference
/// when it clearly names a real workspace entry. Ordinary code identifiers
/// (`stopReason`, `session/prompt`, `IMPORTANCE_LOW`) return `None`.
pub fn resolve_inline_code_file_ref(
    raw: &str,
    index: &WorkspaceFileIndex,
) -> Option<ResolvedInlineFileRef> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.contains('\0')
        || trimmed.contains('\n')
        || trimmed.contains('\r')
        || trimmed.starts_with('#')
        || trimmed.starts_with("//")
        || trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
        || trimmed.starts_with("vibex://")
    {
        return None;
    }

    let has_whitespace = trimmed.chars().any(char::is_whitespace);
    if has_whitespace && !looks_like_explicit_spaced_path(trimmed) {
        return None;
    }

    let (raw_path, range) = parse_file_target_with_range(trimmed);
    let decoded = if crate::markdown::is_file_url(&raw_path) {
        crate::markdown::normalize_local_file_path(&raw_path)
    } else {
        raw_path
    };
    let cleaned = decoded.trim().trim_start_matches('@');
    if cleaned.is_empty() {
        return None;
    }

    // 1. Strip workspace root prefix if the inline code gave an absolute path.
    let relative_candidate = strip_workspace_root(cleaned, index.workspace_root.as_deref())
        .unwrap_or_else(|| normalize_relative_slash_path(cleaned));
    if relative_candidate.is_empty() {
        return None;
    }

    // 2. Exact file match in workspace index.
    if index.files.contains(relative_candidate.as_str()) {
        return Some(ResolvedInlineFileRef {
            display_name: basename_of(&relative_candidate).to_string(),
            path: relative_candidate,
            range,
            is_directory: false,
        });
    }

    // 3. Exact directory match in workspace index (only if it has a path
    //    separator, trailing slash, or no line range, to avoid matching plain
    //    words like `src` unless written with `/` or known project dir).
    if range.is_none()
        && index.directories.contains(relative_candidate.as_str())
        && (cleaned.contains('/') || cleaned.contains('\\') || relative_candidate.contains('-'))
    {
        return Some(ResolvedInlineFileRef {
            display_name: basename_of(&relative_candidate).to_string(),
            path: relative_candidate,
            range: None,
            is_directory: true,
        });
    }

    // 4. Suffix path match (e.g. `src/lib.rs` or `android/app/build.gradle`)
    //    when unambiguous in the workspace index.
    if relative_candidate.contains('/')
        && let Some(found) = index.resolve_unique_suffix(&relative_candidate)
    {
        return Some(ResolvedInlineFileRef {
            display_name: basename_of(found).to_string(),
            path: found.to_string(),
            range,
            is_directory: false,
        });
    }

    // 5. Unique basename match for filename-shaped tokens (e.g.
    //    `ConnectionService.java:170-185`, `Cargo.toml`, `build.gradle:1-4`).
    if !relative_candidate.contains('/')
        && looks_like_filename(&relative_candidate)
        && let Some(matches) = index.by_basename.get(relative_candidate.as_str())
        && matches.len() == 1
    {
        let found = &matches[0];
        return Some(ResolvedInlineFileRef {
            display_name: relative_candidate,
            path: found.to_string(),
            range,
            is_directory: false,
        });
    }

    // 6. Local filesystem fallback for deeper directories not yet expanded in
    //    the lazy file tree (requires a path separator or known filename shape).
    if let Some(root) = index.workspace_root.as_deref()
        && (cleaned.contains('/')
            || cleaned.contains('\\')
            || looks_like_filename(&relative_candidate))
    {
        let candidate_path = Path::new(root).join(&relative_candidate);
        if let Ok(meta) = std::fs::metadata(&candidate_path) {
            if meta.is_file() {
                return Some(ResolvedInlineFileRef {
                    display_name: basename_of(&relative_candidate).to_string(),
                    path: relative_candidate,
                    range,
                    is_directory: false,
                });
            }
            if meta.is_dir() && range.is_none() && (cleaned.contains('/') || cleaned.contains('\\'))
            {
                return Some(ResolvedInlineFileRef {
                    display_name: basename_of(&relative_candidate).to_string(),
                    path: relative_candidate,
                    range: None,
                    is_directory: true,
                });
            }
        }
    }

    None
}

fn looks_like_explicit_spaced_path(text: &str) -> bool {
    text.starts_with('/')
        || text.starts_with("~/")
        || text.starts_with("~\\")
        || text.starts_with("file:")
        || (text.len() >= 3
            && text.as_bytes()[0].is_ascii_alphabetic()
            && text.as_bytes()[1] == b':'
            && matches!(text.as_bytes()[2], b'/' | b'\\'))
}

/// Strips `workspace_root` from an absolute `path`, enforcing a real path
/// segment boundary so sibling directories sharing a prefix (e.g. `/repo-other`
/// vs `/repo`) never match. Handles `/` vs `\` separators and Windows drive
/// letters with or without a leading POSIX `/`.
pub fn strip_workspace_root(path: &str, workspace_root: Option<&str>) -> Option<String> {
    let root = workspace_root?;
    let norm_root = normalize_absolute_slash_path(root);
    if norm_root.is_empty() {
        return None;
    }
    let norm_path = normalize_absolute_slash_path(path);
    let rest = strip_path_prefix_boundary(&norm_path, &norm_root)?;
    let rest = rest.trim_start_matches('/');
    (!rest.is_empty()).then(|| normalize_relative_slash_path(rest))
}

fn strip_path_prefix_boundary<'a>(path: &'a str, root: &str) -> Option<&'a str> {
    if let Some(rest) = path.strip_prefix(root) {
        if rest.is_empty() || rest.starts_with('/') {
            return Some(rest);
        }
        return None;
    }
    // Windows drive letters may differ only in ASCII case (`c:/...` vs `C:/...`).
    if crate::markdown::is_windows_drive_path(path)
        && crate::markdown::is_windows_drive_path(root)
        && path.len() >= root.len()
        && path.is_char_boundary(root.len())
        && path[..root.len()].eq_ignore_ascii_case(root)
    {
        let rest = &path[root.len()..];
        if rest.is_empty() || rest.starts_with('/') {
            return Some(rest);
        }
    }
    None
}

fn normalize_absolute_slash_path(path: &str) -> String {
    let replaced = path.trim().replace('\\', "/");
    let stripped = if crate::markdown::is_windows_drive_path(&replaced) {
        replaced.trim_start_matches('/')
    } else {
        replaced.as_str()
    };
    stripped.trim_end_matches('/').to_string()
}

pub fn normalize_relative_slash_path(path: &str) -> String {
    let replaced = path.trim().replace('\\', "/");
    let stripped = replaced
        .trim_start_matches("./")
        .trim_start_matches('/')
        .trim_end_matches('/');
    stripped.to_string()
}

pub fn basename_of(path: &str) -> &str {
    let trimmed = path.trim_end_matches(['/', '\\']);
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(trimmed)
}

pub fn parent_folder_of(path: &str) -> Option<&str> {
    let trimmed = path.trim_end_matches(['/', '\\']);
    let (parent, _) = trimmed.rsplit_once(['/', '\\'])?;
    (!parent.is_empty()).then_some(parent)
}

fn looks_like_filename(name: &str) -> bool {
    if matches!(
        name,
        "Makefile" | "Dockerfile" | "Gemfile" | "Rakefile" | "Justfile" | "Procfile" | "LICENSE"
    ) {
        return true;
    }
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    if stem.is_empty() || ext.is_empty() || ext.len() > 10 {
        return false;
    }
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "rs" | "ts"
            | "tsx"
            | "mts"
            | "cts"
            | "js"
            | "jsx"
            | "mjs"
            | "cjs"
            | "json"
            | "jsonc"
            | "toml"
            | "yaml"
            | "yml"
            | "md"
            | "mdx"
            | "txt"
            | "java"
            | "kt"
            | "kts"
            | "swift"
            | "py"
            | "go"
            | "c"
            | "h"
            | "cc"
            | "cpp"
            | "hpp"
            | "cs"
            | "rb"
            | "php"
            | "zig"
            | "lua"
            | "sql"
            | "css"
            | "scss"
            | "less"
            | "html"
            | "htm"
            | "xml"
            | "svg"
            | "sh"
            | "bash"
            | "zsh"
            | "gradle"
            | "proto"
            | "graphql"
            | "dockerfile"
            | "lock"
            | "png"
            | "jpg"
            | "jpeg"
            | "webp"
            | "gif"
            | "pdf"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_colon_and_hash_line_ranges() {
        assert_eq!(
            parse_file_target_with_range("apps/relay-server/src/lib.rs:298-300"),
            (
                "apps/relay-server/src/lib.rs".to_string(),
                Some(FileLineRange {
                    start: 298,
                    end: 300
                })
            )
        );
        assert_eq!(
            parse_file_target_with_range("ConnectionService.java:170\u{2013}185"),
            (
                "ConnectionService.java".to_string(),
                Some(FileLineRange {
                    start: 170,
                    end: 185
                })
            )
        );
        assert_eq!(
            parse_file_target_with_range("src/app.rs:42:8"),
            (
                "src/app.rs".to_string(),
                Some(FileLineRange { start: 42, end: 42 })
            )
        );
        assert_eq!(
            parse_file_target_with_range("file:///repo/src/lib.rs#L10-L24"),
            (
                "file:///repo/src/lib.rs".to_string(),
                Some(FileLineRange { start: 10, end: 24 })
            )
        );
        assert_eq!(
            parse_file_target_with_range("session/prompt"),
            ("session/prompt".to_string(), None)
        );
    }

    #[test]
    fn slices_large_files_around_target_line_with_context() {
        let text = (1..=1357)
            .map(|i| format!("let line_{i} = {i};"))
            .collect::<Vec<_>>()
            .join("\n");
        let slice = slice_preview_text(
            &text,
            Some(FileLineRange {
                start: 735,
                end: 780,
            }),
            PreviewSliceLimits::default(),
        );
        assert!(!slice.empty);
        assert_eq!(slice.start_line, 615);
        assert_eq!(slice.end_line, 1014);
        assert_eq!(slice.total_lines, 1357);
        assert!(slice.truncated_before);
        assert!(slice.truncated_after);
        assert!(slice.truncated);
        assert_eq!(
            slice.highlight,
            Some(FileLineRange {
                start: 735,
                end: 780
            })
        );
    }

    #[test]
    fn resolves_workspace_files_and_skips_plain_identifiers() {
        let index = WorkspaceFileIndex::new(
            None,
            [
                (
                    "apps/mobile/android/ConnectionService.java".to_string(),
                    false,
                ),
                ("apps/relay-server/src/lib.rs".to_string(), false),
                ("apps/mobile/src/lib.rs".to_string(), false),
                ("Cargo.toml".to_string(), false),
            ],
        );

        let java = resolve_inline_code_file_ref("ConnectionService.java:170-185", &index)
            .expect("unique basename should resolve");
        assert_eq!(java.path, "apps/mobile/android/ConnectionService.java");
        assert_eq!(java.chip_label(), "ConnectionService.java:170\u{2013}185");

        let exact = resolve_inline_code_file_ref("apps/relay-server/src/lib.rs:298-300", &index)
            .expect("exact path should resolve");
        assert_eq!(exact.path, "apps/relay-server/src/lib.rs");
        assert_eq!(exact.chip_label(), "lib.rs:298\u{2013}300");

        // Ambiguous bare `lib.rs` must not guess.
        assert!(resolve_inline_code_file_ref("lib.rs:10", &index).is_none());

        // Ordinary code identifiers and RPC methods must remain inline code.
        assert!(resolve_inline_code_file_ref("stopReason", &index).is_none());
        assert!(resolve_inline_code_file_ref("session/prompt", &index).is_none());
        assert!(resolve_inline_code_file_ref("IMPORTANCE_LOW", &index).is_none());
    }

    #[test]
    fn strip_workspace_root_enforces_segment_boundary_and_windows_drives() {
        assert_eq!(
            strip_workspace_root(
                "/home/peatboy/vibex/apps/server/Cargo.toml",
                Some("/home/peatboy/vibex"),
            ),
            Some("apps/server/Cargo.toml".to_string())
        );
        // Sibling directory sharing a prefix must not be treated as inside the workspace.
        assert_eq!(
            strip_workspace_root(
                "/home/peatboy/vibex-other/Cargo.toml",
                Some("/home/peatboy/vibex"),
            ),
            None
        );
        assert_eq!(
            strip_workspace_root(
                "/c:/Users/Alice/repo/src/lib.rs",
                Some(r"C:\Users\Alice\repo\"),
            ),
            Some("src/lib.rs".to_string())
        );
        assert_eq!(
            parse_file_target_with_range("file:///repo/src/lib.rs#L10C4-L24C12"),
            (
                "file:///repo/src/lib.rs".to_string(),
                Some(FileLineRange { start: 10, end: 24 })
            )
        );
    }

    #[test]
    fn suffix_lookup_uses_basename_bucket_and_rejects_ambiguous_matches() {
        let index = WorkspaceFileIndex::new(
            None,
            [
                ("apps/mobile/src/lib.rs".to_string(), false),
                ("apps/server/src/lib.rs".to_string(), false),
                ("crates/fs/src/watcher.rs".to_string(), false),
            ],
        );

        assert_eq!(
            index.resolve_relative_entry("mobile/src/lib.rs"),
            Some(("apps/mobile/src/lib.rs".to_string(), false))
        );
        assert_eq!(
            resolve_inline_code_file_ref("fs/src/watcher.rs:12", &index).map(|r| (r.path, r.range)),
            Some((
                "crates/fs/src/watcher.rs".to_string(),
                Some(FileLineRange { start: 12, end: 12 })
            ))
        );
        // `src/lib.rs` matches two files and must stay unresolved.
        assert_eq!(index.resolve_relative_entry("src/lib.rs"), None);
        assert!(resolve_inline_code_file_ref("src/lib.rs", &index).is_none());
        // Unknown basename exits in O(1) without false matches.
        assert_eq!(index.resolve_relative_entry("foo/nonexistent.rs"), None);
    }

    #[test]
    fn workspace_file_index_fingerprint_is_order_independent_and_depth_capped() {
        let forward = WorkspaceFileIndex::new(
            Some("/repo".to_string()),
            [
                ("Cargo.toml".to_string(), false),
                ("src/main.rs".to_string(), false),
                ("src/lib.rs".to_string(), false),
                ("docs".to_string(), true),
            ],
        );
        let reverse = WorkspaceFileIndex::new(
            Some("/repo".to_string()),
            [
                ("docs".to_string(), true),
                ("src/lib.rs".to_string(), false),
                ("src/main.rs".to_string(), false),
                ("Cargo.toml".to_string(), false),
            ],
        );
        assert_eq!(forward, reverse);
        assert_eq!(forward.fingerprint(), reverse.fingerprint());

        let mut huge = Vec::with_capacity(WORKSPACE_FILE_INDEX_MAX_ENTRIES + 500);
        for i in 0..(WORKSPACE_FILE_INDEX_MAX_ENTRIES + 498) {
            huge.push((
                format!("cache/pipelines/blobs/{:02}/blob_{i:06}", i % 256),
                false,
            ));
        }
        huge.push(("series-s.cmd".to_string(), false));
        huge.push(("larp/options.ini".to_string(), false));

        let capped = WorkspaceFileIndex::new(None, huge);
        assert!(capped.file_count() <= WORKSPACE_FILE_INDEX_MAX_ENTRIES);
        assert!(capped.contains_file("series-s.cmd"));
        assert!(capped.contains_file("larp/options.ini"));
    }
}
