use std::collections::{BTreeSet, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use regex::{Regex, RegexBuilder};
use sha2::{Digest as _, Sha256};
use vibex_core::{
    FILE_HEX_DEFAULT_PAGE_BYTES, FILE_HEX_SLICE_MAX_BYTES, FILE_LINES_MAX_LINE_BYTES,
    FILE_LINES_WINDOW_DEFAULT_LINES, FILE_LINES_WINDOW_MAX_LINES, FILE_WRITE_BYTES_MAX_TOTAL_BYTES,
    FileEncoding, FileEntryKind, FileHexSliceRequest, FileHexSliceResponse, FileLineEnding,
    FileLinesWindowRequest, FileLinesWindowResponse, FileMutationRequest, FilePreviewKind,
    FileReadRequest, FileReadResponse, FileSearchRequest, FileSearchResult, FileStreamLine,
    FileTreeEntry, FileTreeRequest, FileWriteBytesResponse, FileWriteRequest, VibexError,
    VibexResult, WorkspaceId, sniff_binary_magic_label, unix_timestamp_ms,
};

const DEFAULT_MAX_READ_BYTES: u64 = 1024 * 1024;
const MAX_SEARCH_RESULTS: usize = 200;
const MAX_SEARCH_DEPTH: usize = 64;
const MAX_SEARCH_SNIPPET_CHARS: usize = 240;
const MAX_TREE_ENTRIES: usize = 2000;
pub const MAX_NATIVE_TREE_ENTRIES: usize = 100_000;
/// Entry budget for multi-level recursive native file-tree prefetches
/// (`max_depth > 1`). Breadth-first traversal fills shallow workspace folders
/// first while preventing giant unignored cache/asset directories from pulling
/// 100k unexpanded descendants into memory at once.
pub const MAX_NATIVE_TREE_PREFETCH_ENTRIES: usize = 10_000;
pub const MAX_MENTION_INDEX_ENTRIES: usize = 10_000;
const FILE_READ_CHUNK_BYTES: usize = 64 * 1024;
const MAX_COPY_DEPTH: usize = 64;
const MAX_COPY_ENTRIES: usize = 16_384;
const MAX_COPY_TOTAL_BYTES: u64 = 1024 * 1024 * 1024;

/// Lightweight workspace entry for composer `@` file mention indexing and matching.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MentionFileEntry {
    pub path: String,
    pub name: String,
    pub path_lower: String,
    pub name_lower: String,
    pub is_dir: bool,
    pub ignored: bool,
}

static ACTIVE_MUTATIONS: OnceLock<Mutex<BTreeSet<PathBuf>>> = OnceLock::new();
static TEMP_FILE_SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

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

fn read_bounded_search_content<R: Read>(reader: R, max_bytes: u64) -> Option<String> {
    let mut buf = Vec::new();
    reader
        .take(max_bytes.saturating_add(1))
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() > max_bytes as usize {
        return None;
    }
    String::from_utf8(buf).ok()
}

struct FileMutationGuard {
    paths: Vec<PathBuf>,
}

/// RAII scope guard keeping `nested_ignores` push/pop balanced across early
/// returns and error exits during recursive directory search.
struct NestedIgnoreScope<'a> {
    ignores: &'a mut Vec<Gitignore>,
    pushed: bool,
}

impl<'a> NestedIgnoreScope<'a> {
    fn enter(ignores: &'a mut Vec<Gitignore>, dir: &Path, load_gitignore: bool) -> Self {
        let pushed = if load_gitignore {
            let candidate = dir.join(".gitignore");
            if candidate.is_file() {
                let mut builder = GitignoreBuilder::new(dir);
                let _ = builder.add(&candidate);
                if let Ok(gi) = builder.build() {
                    ignores.push(gi);
                    true
                } else {
                    false
                }
            } else {
                false
            }
        } else {
            false
        };
        Self { ignores, pushed }
    }
}

impl Drop for NestedIgnoreScope<'_> {
    fn drop(&mut self) {
        if self.pushed {
            self.ignores.pop();
        }
    }
}

struct FileSearchMatcher {
    regex: Option<Regex>,
    fuzzy_query: Option<String>,
    case_sensitive: bool,
    include_globs: Vec<Regex>,
    exclude_globs: Vec<Regex>,
}

impl FileSearchMatcher {
    fn new(request: &FileSearchRequest) -> VibexResult<Self> {
        let query = request.query.trim();
        if query.is_empty() {
            return Err(VibexError::validation(
                "file_search_empty_query",
                "file search query must not be empty",
            ));
        }
        let use_fuzzy = request.fuzzy && !request.include_content && !request.regex;
        let regex = if use_fuzzy {
            None
        } else {
            let source = if request.regex {
                query.to_string()
            } else {
                regex::escape(query)
            };
            let pattern = if request.whole_word {
                format!(r"\b(?:{source})\b")
            } else {
                source
            };
            let compiled = RegexBuilder::new(&pattern)
                .case_insensitive(!request.case_sensitive)
                .size_limit(1024 * 1024)
                .build()
                .map_err(|_| {
                    VibexError::validation(
                        "file_search_invalid_regex",
                        "search pattern is not a valid regular expression",
                    )
                })?;
            Some(compiled)
        };
        let include_globs = compile_glob_patterns(&request.include_globs);
        let exclude_globs = compile_glob_patterns(&request.exclude_globs);
        Ok(Self {
            regex,
            fuzzy_query: use_fuzzy.then(|| {
                if request.case_sensitive {
                    query.to_string()
                } else {
                    query.to_lowercase()
                }
            }),
            case_sensitive: request.case_sensitive,
            include_globs,
            exclude_globs,
        })
    }

    fn find(&self, value: &str) -> Option<std::ops::Range<usize>> {
        if let Some(regex) = &self.regex {
            return regex
                .find_iter(value)
                .find(|matched| !matched.is_empty())
                .map(|matched| matched.range());
        }
        let needle = self.fuzzy_query.as_deref()?;
        fuzzy_subsequence_span(value, needle, self.case_sensitive)
    }

    fn matches_path_filters(&self, rel_path: &str, name: &str) -> bool {
        if !self.exclude_globs.is_empty()
            && self
                .exclude_globs
                .iter()
                .any(|glob| glob.is_match(rel_path) || glob.is_match(name))
        {
            return false;
        }
        if !self.include_globs.is_empty()
            && !self
                .include_globs
                .iter()
                .any(|glob| glob.is_match(rel_path) || glob.is_match(name))
        {
            return false;
        }
        true
    }
}

fn compile_glob_patterns(patterns: &[String]) -> Vec<Regex> {
    patterns
        .iter()
        .filter_map(|raw| {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return None;
            }
            glob_to_regex(trimmed)
        })
        .collect()
}

fn glob_to_regex(glob: &str) -> Option<Regex> {
    let mut out = String::from("^");
    let chars: Vec<char> = glob.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '*' => {
                if i + 1 < chars.len() && chars[i + 1] == '*' {
                    i += 2;
                    if i < chars.len() && chars[i] == '/' {
                        i += 1;
                        out.push_str("(?:.*/)?");
                    } else {
                        out.push_str(".*");
                    }
                } else {
                    i += 1;
                    out.push_str("[^/]*");
                }
            }
            '?' => {
                i += 1;
                out.push_str("[^/]");
            }
            ch => {
                i += 1;
                out.push_str(&regex::escape(&ch.to_string()));
            }
        }
    }
    out.push('$');
    RegexBuilder::new(&out).case_insensitive(true).build().ok()
}

fn fuzzy_subsequence_span(
    haystack: &str,
    needle: &str,
    case_sensitive: bool,
) -> Option<std::ops::Range<usize>> {
    let mut needle_chars = needle.chars();
    let mut target = needle_chars.next()?;
    let mut first_byte: Option<usize> = None;
    for (byte_idx, ch) in haystack.char_indices() {
        let matched = if case_sensitive {
            ch == target
        } else {
            ch.to_lowercase().next() == Some(target)
        };
        if matched {
            if first_byte.is_none() {
                first_byte = Some(byte_idx);
            }
            let end = byte_idx + ch.len_utf8();
            match needle_chars.next() {
                Some(next) => target = next,
                None => return Some(first_byte.unwrap_or(0)..end),
            }
        }
    }
    None
}

impl FileMutationGuard {
    fn claim(paths: impl IntoIterator<Item = PathBuf>) -> VibexResult<Self> {
        let mut paths = paths.into_iter().collect::<Vec<_>>();
        paths.sort();
        paths.dedup();
        let active = ACTIVE_MUTATIONS.get_or_init(|| Mutex::new(BTreeSet::new()));
        let mut active = active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(path) = paths.iter().find(|path| {
            active
                .iter()
                .any(|claimed| mutation_paths_overlap(path, claimed))
        }) {
            return Err(VibexError::conflict(
                "file_mutation_in_progress",
                "another file mutation is already in progress for this path",
            )
            .with_diagnostic("path", path.display().to_string()));
        }
        active.extend(paths.iter().cloned());
        drop(active);
        Ok(Self { paths })
    }
}

impl Drop for FileMutationGuard {
    fn drop(&mut self) {
        let active = ACTIVE_MUTATIONS.get_or_init(|| Mutex::new(BTreeSet::new()));
        let mut active = active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for path in &self.paths {
            active.remove(path);
        }
    }
}

pub struct WorkspaceFileService {
    root: PathBuf,
    workspace_id: WorkspaceId,
    ignore_matcher: Gitignore,
}

impl WorkspaceFileService {
    pub fn new(root: impl AsRef<Path>, workspace_id: WorkspaceId) -> VibexResult<Self> {
        let root = root.as_ref();
        if !root.exists() {
            return Err(VibexError::validation(
                "workspace_root_missing",
                "workspace root does not exist",
            )
            .with_diagnostic("path", root.display().to_string()));
        }
        if !root.is_dir() {
            return Err(VibexError::validation(
                "workspace_root_not_directory",
                "workspace root must be a directory",
            )
            .with_diagnostic("path", root.display().to_string()));
        }
        let root = root.canonicalize().map_err(|err| {
            VibexError::storage(
                "workspace_root_canonicalize_failed",
                "failed to resolve workspace root",
            )
            .with_diagnostic("path", root.display().to_string())
            .with_diagnostic("error", err.to_string())
        })?;
        let ignore_matcher = build_workspace_ignore_matcher(&root)?;
        Ok(Self {
            root,
            workspace_id,
            ignore_matcher,
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn list_tree(&self, request: &FileTreeRequest) -> VibexResult<Vec<FileTreeEntry>> {
        self.list_tree_with_limit(request, MAX_TREE_ENTRIES)
    }

    pub fn list_tree_with_limit(
        &self,
        request: &FileTreeRequest,
        max_entries: usize,
    ) -> VibexResult<Vec<FileTreeEntry>> {
        self.ensure_workspace(&request.workspace_id)?;
        let base = self.resolve_existing_dir(request.path.as_deref().unwrap_or(""))?;
        let base_rel = self.relative_path(&base)?;
        let max_depth = request.max_depth.unwrap_or(2).min(8);
        let max_entries = max_entries.clamp(1, MAX_NATIVE_TREE_ENTRIES);
        let mut entries = Vec::new();
        self.collect_tree(
            &base,
            base_rel.as_deref(),
            0,
            max_depth,
            request.include_hidden,
            max_entries,
            &mut entries,
        )?;
        entries.sort_by_cached_key(|entry| {
            (
                entry.kind != FileEntryKind::Directory,
                entry.path.to_lowercase(),
            )
        });
        Ok(entries)
    }

    /// Walks the workspace breadth-first for composer `@` file mentions.
    ///
    /// Uses `DirEntry::file_type` instead of per-entry `lstat` syscalls, skips
    /// `.git`, and does not descend into gitignored directories (such as
    /// `target/` or `node_modules/`) while keeping the ignored directory entry
    /// itself discoverable so typing `@dir/` can still browse inside it.
    pub fn list_mention_index(
        &self,
        max_depth: u32,
        max_entries: usize,
    ) -> VibexResult<Vec<MentionFileEntry>> {
        let max_depth = max_depth.min(8);
        let max_entries = max_entries.clamp(1, MAX_NATIVE_TREE_ENTRIES);
        let mut entries = Vec::new();
        let mut queue = VecDeque::new();
        queue.push_back((self.root.clone(), None::<String>, 0_u32));

        while let Some((dir, parent_path, depth)) = queue.pop_front() {
            if entries.len() >= max_entries {
                break;
            }
            let read_dir = match fs::read_dir(&dir) {
                Ok(read_dir) => read_dir,
                Err(err) if depth == 0 => {
                    return Err(VibexError::storage(
                        "file_tree_read_failed",
                        "failed to read directory",
                    )
                    .with_diagnostic("path", dir.display().to_string())
                    .with_diagnostic("error", err.to_string()));
                }
                Err(_) => continue,
            };

            let mut child_dirs = Vec::new();
            for entry in read_dir {
                if entries.len() >= max_entries {
                    break;
                }
                let Ok(entry) = entry else {
                    continue;
                };
                let name = entry.file_name().to_string_lossy().to_string();
                if name == ".git" {
                    continue;
                }
                let Ok(file_type) = entry.file_type() else {
                    continue;
                };
                let is_dir = kind_for_entry(&entry.path(), file_type) == FileEntryKind::Directory;
                let relative_path = match parent_path.as_deref() {
                    Some(parent) => format!("{parent}/{name}"),
                    None => name.clone(),
                };
                let ignored = self
                    .ignore_matcher
                    .matched(&relative_path, is_dir)
                    .is_ignore();
                let path_lower = relative_path.to_lowercase();
                let name_lower = name.to_lowercase();
                if is_dir && !ignored && depth < max_depth {
                    child_dirs.push((entry.path(), relative_path.clone(), path_lower.clone()));
                }
                entries.push(MentionFileEntry {
                    path: relative_path,
                    name,
                    path_lower,
                    name_lower,
                    is_dir,
                    ignored,
                });
            }

            if depth < max_depth && !child_dirs.is_empty() {
                child_dirs.sort_by(|left, right| left.2.cmp(&right.2));
                for (path, rel, _) in child_dirs {
                    queue.push_back((path, Some(rel), depth + 1));
                }
            }
        }

        entries.sort_by(|left, right| {
            left.ignored
                .cmp(&right.ignored)
                .then_with(|| right.is_dir.cmp(&left.is_dir))
                .then_with(|| left.path_lower.cmp(&right.path_lower))
        });
        Ok(entries)
    }

    /// Lists direct children of `relative_dir` for scoped `@dir/` mentions.
    pub fn list_mention_dir(&self, relative_dir: &str) -> VibexResult<Vec<MentionFileEntry>> {
        let base = self.resolve_existing_dir(relative_dir)?;
        let base_rel = self.relative_path(&base)?;
        let read_dir = fs::read_dir(&base).map_err(|err| {
            VibexError::storage("file_tree_read_failed", "failed to read directory")
                .with_diagnostic("path", base.display().to_string())
                .with_diagnostic("error", err.to_string())
        })?;
        let mut entries = Vec::new();
        for entry in read_dir {
            if entries.len() >= MAX_TREE_ENTRIES {
                break;
            }
            let Ok(entry) = entry else {
                continue;
            };
            let name = entry.file_name().to_string_lossy().to_string();
            if name == ".git" {
                continue;
            }
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            let kind = kind_for_entry(&entry.path(), file_type);
            let is_dir = kind == FileEntryKind::Directory;
            let relative_path = match base_rel.as_deref() {
                Some(parent) => format!("{parent}/{name}"),
                None => name.clone(),
            };
            let ignored = self.is_gitignored(&relative_path, kind);
            let path_lower = relative_path.to_lowercase();
            let name_lower = name.to_lowercase();
            entries.push(MentionFileEntry {
                path: relative_path,
                name,
                path_lower,
                name_lower,
                is_dir,
                ignored,
            });
        }
        entries.sort_by(|left, right| {
            right
                .is_dir
                .cmp(&left.is_dir)
                .then_with(|| left.path_lower.cmp(&right.path_lower))
        });
        Ok(entries)
    }

    pub fn read_file(&self, request: &FileReadRequest) -> VibexResult<FileReadResponse> {
        self.ensure_workspace(&request.workspace_id)?;
        let path = self.resolve_existing_file(&request.path)?;
        let metadata = path_metadata(&path)?;
        let size_bytes = metadata.len();
        let max_bytes = request.max_bytes.unwrap_or(DEFAULT_MAX_READ_BYTES);
        let preview_kind = preview_kind(&path);
        let name = file_name(&path);
        let modified_at_ms = modified_at_ms(&metadata);
        let observation = read_file_observation(&path, max_bytes)?;

        if preview_kind == FilePreviewKind::Image || binary_preview_kind(&path) {
            return Ok(FileReadResponse {
                workspace_id: self.workspace_id.clone(),
                path: self.relative_path(&path)?.unwrap_or_default(),
                name,
                preview_kind: if preview_kind == FilePreviewKind::Image {
                    preview_kind
                } else {
                    FilePreviewKind::Binary
                },
                content: None,
                size_bytes,
                modified_at_ms,
                language: language_for_path(&path),
                truncated: false,
                encoding: FileEncoding::Binary,
                line_ending: FileLineEnding::None,
                content_revision: observation.revision,
            });
        }

        let truncated = size_bytes > max_bytes;
        let (preview_kind, content, encoding, line_ending) =
            match decode_text_bytes(&observation.prefix, truncated, request.encoding_override) {
                Some((text, encoding)) => {
                    (preview_kind, Some(text), encoding, observation.line_ending)
                }
                None => (
                    FilePreviewKind::Binary,
                    None,
                    FileEncoding::Binary,
                    FileLineEnding::None,
                ),
            };

        Ok(FileReadResponse {
            workspace_id: self.workspace_id.clone(),
            path: self.relative_path(&path)?.unwrap_or_default(),
            name,
            preview_kind,
            content,
            size_bytes,
            modified_at_ms,
            language: language_for_path(&path),
            truncated,
            encoding,
            line_ending,
            content_revision: observation.revision,
        })
    }

    pub fn read_file_hex_slice(
        &self,
        request: &FileHexSliceRequest,
    ) -> VibexResult<FileHexSliceResponse> {
        self.ensure_workspace(&request.workspace_id)?;
        let path = self.resolve_existing_file(&request.path)?;
        let rel = self.relative_path(&path)?.unwrap_or_default();
        read_local_hex_slice(
            &path,
            self.workspace_id.clone(),
            &rel,
            request.offset,
            request.length,
        )
    }

    pub fn read_file_lines_window(
        &self,
        request: &FileLinesWindowRequest,
    ) -> VibexResult<FileLinesWindowResponse> {
        self.ensure_workspace(&request.workspace_id)?;
        let path = self.resolve_existing_file(&request.path)?;
        let rel = self.relative_path(&path)?.unwrap_or_default();
        read_local_lines_window(&path, self.workspace_id.clone(), &rel, request)
    }

    pub fn write_file(&self, request: &FileWriteRequest) -> VibexResult<FileReadResponse> {
        self.ensure_workspace(&request.workspace_id)?;
        let path = self.resolve_for_write(&request.path)?;
        let _mutation = FileMutationGuard::claim([path.clone()])?;
        if path.exists() && path.is_dir() {
            return Err(VibexError::validation(
                "file_write_target_is_directory",
                "cannot write file content to a directory",
            ));
        }
        if path.exists()
            && fs::symlink_metadata(&path)
                .map(|metadata| is_symbolic_link(&path, metadata.file_type()))
                .unwrap_or(false)
        {
            return Err(VibexError::validation(
                "file_write_symlink_rejected",
                "file writes do not replace symbolic links",
            ));
        }
        if !path.exists() && !request.create_if_missing {
            return Err(VibexError::validation(
                "file_write_target_missing",
                "file does not exist and createIfMissing is false",
            ));
        }
        if let Some(expected_revision) = request
            .expected_revision
            .as_deref()
            .map(str::trim)
            .filter(|revision| !revision.is_empty())
        {
            let current_revision = if path.exists() {
                file_revision(&path)?
            } else {
                String::new()
            };
            if current_revision != expected_revision {
                return Err(VibexError::conflict(
                    "file_external_revision_changed",
                    "file changed outside the editor; reload or compare before saving",
                )
                .with_diagnostic("expectedRevision", expected_revision)
                .with_diagnostic("currentRevision", current_revision));
            }
        }
        let bytes = encode_file_content(&request.content, request.encoding, request.line_ending)?;
        atomic_replace(&path, &bytes)?;
        self.read_file(&FileReadRequest {
            workspace_id: request.workspace_id.clone(),
            path: request.path.clone(),
            max_bytes: None,
            encoding_override: request.encoding,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn write_bytes(
        &self,
        workspace_id: &WorkspaceId,
        relative: &str,
        bytes: &[u8],
        offset: u64,
        truncate: bool,
        create_if_missing: bool,
        overwrite: bool,
    ) -> VibexResult<FileWriteBytesResponse> {
        self.ensure_workspace(workspace_id)?;
        let end_offset = offset
            .checked_add(u64::try_from(bytes.len()).unwrap_or(u64::MAX))
            .ok_or_else(|| {
                VibexError::validation(
                    "file_write_bytes_limit_exceeded",
                    "binary file write offset overflows maximum file size",
                )
            })?;
        if end_offset > FILE_WRITE_BYTES_MAX_TOTAL_BYTES {
            return Err(VibexError::capability(
                "file_write_bytes_limit_exceeded",
                "binary file write exceeds the 64 MiB limit",
            )
            .with_diagnostic("endOffset", end_offset.to_string())
            .with_diagnostic("limitBytes", FILE_WRITE_BYTES_MAX_TOTAL_BYTES.to_string()));
        }
        let path = self.resolve_for_write(relative)?;
        let _mutation = FileMutationGuard::claim([path.clone()])?;
        let existing_meta = inspect_target_metadata(&path)?;
        if let Some(meta) = existing_meta.as_ref() {
            if is_symbolic_link(&path, meta.file_type()) {
                return Err(VibexError::validation(
                    "file_write_symlink_rejected",
                    "file writes do not replace symbolic links",
                ));
            }
            if meta.is_dir() {
                return Err(VibexError::validation(
                    "file_write_target_is_directory",
                    "cannot write file content to a directory",
                ));
            }
            if offset == 0 && !overwrite {
                return Err(VibexError::conflict(
                    "file_write_target_exists",
                    "target file already exists and overwrite is false",
                ));
            }
        } else if !create_if_missing {
            return Err(VibexError::validation(
                "file_write_target_missing",
                "file does not exist and createIfMissing is false",
            ));
        }

        let total_size = if offset == 0 && truncate {
            atomic_replace(&path, bytes)?;
            bytes.len() as u64
        } else {
            let mut options = OpenOptions::new();
            options.write(true);
            if create_if_missing {
                options.create(true);
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt as _;
                options.custom_flags(unix_o_nofollow_flag());
            }
            let mut file = options.open(&path).map_err(|err| {
                VibexError::storage("file_write_failed", "failed to open file for binary write")
                    .with_diagnostic("path", path.display().to_string())
                    .with_diagnostic("error", err.to_string())
            })?;
            let current_len = file
                .metadata()
                .map_err(|err| {
                    VibexError::storage("file_metadata_failed", "failed to read file metadata")
                        .with_diagnostic("error", err.to_string())
                })?
                .len();
            if offset > current_len {
                return Err(VibexError::validation(
                    "file_write_bytes_offset_invalid",
                    "binary write offset cannot exceed current file length",
                )
                .with_diagnostic("offset", offset.to_string())
                .with_diagnostic("currentLen", current_len.to_string()));
            }
            file.seek(SeekFrom::Start(offset)).map_err(|err| {
                VibexError::storage("file_write_failed", "failed to seek file for binary write")
                    .with_diagnostic("error", err.to_string())
            })?;
            file.write_all(bytes).map_err(|err| {
                VibexError::storage("file_write_failed", "failed to write binary file chunk")
                    .with_diagnostic("error", err.to_string())
            })?;
            if truncate {
                file.set_len(end_offset).map_err(|err| {
                    VibexError::storage("file_write_failed", "failed to truncate binary file")
                        .with_diagnostic("error", err.to_string())
                })?;
            }
            file.sync_all().map_err(|err| {
                VibexError::storage("file_write_failed", "failed to synchronize binary file")
                    .with_diagnostic("error", err.to_string())
            })?;
            file.metadata()
                .map_err(|err| {
                    VibexError::storage("file_metadata_failed", "failed to read file metadata")
                        .with_diagnostic("error", err.to_string())
                })?
                .len()
        };

        let rel_path = self
            .relative_path(&path)?
            .unwrap_or_else(|| relative.to_string());
        Ok(FileWriteBytesResponse {
            workspace_id: self.workspace_id.clone(),
            path: rel_path,
            bytes_written: bytes.len() as u64,
            total_size,
        })
    }

    pub fn create_directory(&self, request: &FileMutationRequest) -> VibexResult<FileTreeEntry> {
        self.ensure_workspace(&request.workspace_id)?;
        let path = self.resolve_for_write(&request.path)?;
        let _mutation = FileMutationGuard::claim([path.clone()])?;
        if path.exists() {
            if !request.overwrite {
                return Err(VibexError::conflict(
                    "file_create_directory_target_exists",
                    "directory target already exists",
                ));
            }
            if !path.is_dir() {
                return Err(VibexError::validation(
                    "file_create_directory_target_is_file",
                    "directory target is an existing file",
                ));
            }
            return self.entry_for_path(&path);
        }
        let create_result = if request.recursive {
            fs::create_dir_all(&path)
        } else {
            fs::create_dir(&path)
        };
        create_result.map_err(|err| {
            VibexError::storage("file_create_directory_failed", "failed to create directory")
                .with_diagnostic("path", path.display().to_string())
                .with_diagnostic("error", err.to_string())
        })?;
        self.entry_for_path(&path)
    }

    pub fn delete_path(&self, request: &FileMutationRequest) -> VibexResult<()> {
        self.ensure_workspace(&request.workspace_id)?;
        let path = self.resolve_existing_entry(&request.path)?;
        let _mutation = FileMutationGuard::claim([path.clone()])?;
        let metadata = fs::symlink_metadata(&path).map_err(|err| {
            VibexError::storage("file_metadata_failed", "failed to read file metadata")
                .with_diagnostic("path", path.display().to_string())
                .with_diagnostic("error", err.to_string())
        })?;
        if metadata.is_dir() {
            if request.recursive {
                fs::remove_dir_all(&path)
            } else {
                fs::remove_dir(&path)
            }
        } else {
            fs::remove_file(&path)
        }
        .map_err(|err| {
            VibexError::storage("file_delete_failed", "failed to delete path")
                .with_diagnostic("path", path.display().to_string())
                .with_diagnostic("error", err.to_string())
        })?;
        Ok(())
    }

    /// Moves validated workspace entries into a recoverable Trash folder on the
    /// host machine (XDG `~/.local/share/Trash/files` on Linux, `~/.Trash` on
    /// macOS, or `<workspace_root>/.vibex-trash/` when home trash is on a
    /// different mount or unavailable).
    pub fn trash_paths(&self, workspace_id: &WorkspaceId, paths: &[String]) -> VibexResult<usize> {
        self.ensure_workspace(workspace_id)?;
        let mut count = 0usize;
        for rel in paths {
            if rel.trim().is_empty() {
                continue;
            }
            let path = self.resolve_existing_entry(rel)?;
            let _mutation = FileMutationGuard::claim([path.clone()])?;
            move_entry_to_host_trash(&self.root, &path)?;
            count += 1;
        }
        Ok(count)
    }

    pub fn copy_path(&self, request: &FileMutationRequest) -> VibexResult<FileTreeEntry> {
        self.ensure_workspace(&request.workspace_id)?;
        let source = self.resolve_existing_entry(&request.path)?;
        let new_path = request.new_path.as_ref().ok_or_else(|| {
            VibexError::validation("file_copy_target_missing", "copy requires newPath")
        })?;
        let target = self.resolve_for_write(new_path)?;
        let _mutation = FileMutationGuard::claim([source.clone(), target.clone()])?;
        if source == target {
            return Err(VibexError::validation(
                "file_copy_target_same_as_source",
                "copy target must differ from source",
            ));
        }
        if inspect_target_metadata(&target)?.is_some() && !request.overwrite {
            return Err(VibexError::conflict(
                "file_copy_target_exists",
                "copy target already exists",
            ));
        }
        let source_metadata = fs::symlink_metadata(&source).map_err(|err| {
            VibexError::storage("file_metadata_failed", "failed to read file metadata")
                .with_diagnostic("path", source.display().to_string())
                .with_diagnostic("error", err.to_string())
        })?;
        if source_metadata.file_type().is_symlink() {
            return Err(VibexError::capability(
                "file_copy_symlink_unsupported",
                "copying symbolic links is not supported",
            ));
        }
        if !source_metadata.is_dir() && !source_metadata.is_file() {
            return Err(VibexError::validation(
                "file_copy_special_file_unsupported",
                "copying special files is not supported",
            ));
        }
        if source_metadata.is_dir() {
            if !request.recursive {
                return Err(VibexError::validation(
                    "file_copy_directory_requires_recursive",
                    "copying a directory requires recursive=true",
                ));
            }
            if target.starts_with(&source) {
                return Err(VibexError::validation(
                    "file_copy_target_inside_source",
                    "cannot copy a directory into itself",
                ));
            }
            copy_directory_recursive(&source, &target, request.overwrite)?;
        } else {
            copy_file(&source, &target, request.overwrite)?;
        }
        self.entry_for_path(&target)
    }

    pub fn rename_path(&self, request: &FileMutationRequest) -> VibexResult<FileTreeEntry> {
        self.ensure_workspace(&request.workspace_id)?;
        let source = self.resolve_existing_entry(&request.path)?;
        let new_path = request.new_path.as_ref().ok_or_else(|| {
            VibexError::validation("file_rename_target_missing", "rename requires newPath")
        })?;
        let target = self.resolve_for_write(new_path)?;
        let _mutation = FileMutationGuard::claim([source.clone(), target.clone()])?;
        if source == target {
            return Err(VibexError::validation(
                "file_rename_target_same_as_source",
                "rename target must differ from source",
            ));
        }
        if fs::symlink_metadata(&source)
            .map(|metadata| metadata.is_dir())
            .unwrap_or(false)
            && target.starts_with(&source)
        {
            return Err(VibexError::validation(
                "file_rename_target_inside_source",
                "cannot move a directory into itself",
            ));
        }
        if target.exists() && !request.overwrite {
            return Err(VibexError::conflict(
                "file_rename_target_exists",
                "rename target already exists",
            ));
        }
        fs::rename(&source, &target).map_err(|err| {
            VibexError::storage("file_rename_failed", "failed to rename path")
                .with_diagnostic("from", source.display().to_string())
                .with_diagnostic("to", target.display().to_string())
                .with_diagnostic("error", err.to_string())
        })?;
        self.entry_for_path(&target)
    }

    pub fn resolve_existing_path(
        &self,
        workspace_id: &WorkspaceId,
        relative: &str,
    ) -> VibexResult<PathBuf> {
        self.ensure_workspace(workspace_id)?;
        self.resolve_existing(relative)
    }

    pub fn read_bytes(
        &self,
        workspace_id: &WorkspaceId,
        relative: &str,
        max_bytes: usize,
    ) -> VibexResult<Vec<u8>> {
        self.ensure_workspace(workspace_id)?;
        let path = self.resolve_existing_file(relative)?;
        let metadata = path_metadata(&path)?;
        if metadata.len() > max_bytes as u64 {
            return Err(VibexError::capability(
                "file_binary_exceeds_limit",
                "file exceeds the bounded preview limit",
            )
            .with_diagnostic("sizeBytes", metadata.len().to_string())
            .with_diagnostic("limitBytes", max_bytes.to_string()));
        }
        let file = File::open(&path).map_err(|err| {
            VibexError::storage("file_read_failed", "failed to read file")
                .with_diagnostic("path", path.display().to_string())
                .with_diagnostic("error", err.to_string())
        })?;
        let mut bytes = Vec::with_capacity(metadata.len() as usize);
        file.take(max_bytes.saturating_add(1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|err| {
                VibexError::storage("file_read_failed", "failed to read file")
                    .with_diagnostic("path", path.display().to_string())
                    .with_diagnostic("error", err.to_string())
            })?;
        if bytes.len() > max_bytes {
            return Err(VibexError::capability(
                "file_binary_exceeds_limit",
                "file exceeds the bounded preview limit",
            ));
        }
        Ok(bytes)
    }

    pub fn search(&self, request: &FileSearchRequest) -> VibexResult<Vec<FileSearchResult>> {
        self.ensure_workspace(&request.workspace_id)?;
        let matcher = FileSearchMatcher::new(request)?;
        let limit = request
            .limit
            .unwrap_or(MAX_SEARCH_RESULTS as u32)
            .clamp(1, 500) as usize;
        let base_dir = match request
            .path_prefix
            .as_deref()
            .map(str::trim)
            .filter(|prefix| !prefix.is_empty())
        {
            Some(prefix) => self.resolve_existing_dir(prefix)?,
            None => self.root.clone(),
        };
        let match_rel_path = !request.include_content
            && (request.fuzzy || request.query.contains('/') || request.query.contains('\\'));
        let mut results = Vec::new();
        let mut nested_ignores = Vec::new();
        self.search_dir(
            &base_dir,
            &matcher,
            request.include_content,
            request.include_ignored,
            match_rel_path,
            limit,
            0,
            &mut nested_ignores,
            &mut results,
        )?;
        Ok(results)
    }

    #[allow(clippy::too_many_arguments)]
    fn collect_tree(
        &self,
        dir: &Path,
        parent_path: Option<&str>,
        depth: u32,
        max_depth: u32,
        include_hidden: bool,
        max_entries: usize,
        entries: &mut Vec<FileTreeEntry>,
    ) -> VibexResult<()> {
        if depth > max_depth || entries.len() >= max_entries {
            return Ok(());
        }

        // Traverse breadth-first, draining non-ignored directories before
        // ignored ones so shallow source folders are always populated before
        // deep cache/build subtrees can exhaust `max_entries`.
        let mut normal_queue = VecDeque::new();
        let mut ignored_queue = VecDeque::new();
        normal_queue.push_back((dir.to_path_buf(), parent_path.map(ToOwned::to_owned), depth));

        while entries.len() < max_entries {
            let Some((cur_dir, cur_parent, cur_depth)) = normal_queue
                .pop_front()
                .or_else(|| ignored_queue.pop_front())
            else {
                break;
            };
            if cur_depth > max_depth {
                continue;
            }
            let read_dir = match fs::read_dir(&cur_dir) {
                Ok(read_dir) => read_dir,
                Err(_) if cur_depth > depth => continue,
                Err(err) => {
                    return Err(VibexError::storage(
                        "file_tree_read_failed",
                        "failed to read directory",
                    )
                    .with_diagnostic("path", cur_dir.display().to_string())
                    .with_diagnostic("error", err.to_string()));
                }
            };
            let mut local_normal_dirs = Vec::new();
            let mut local_ignored_dirs = Vec::new();
            for entry in read_dir {
                if entries.len() >= max_entries {
                    break;
                }
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(_) if cur_depth > depth => continue,
                    Err(err) => {
                        return Err(VibexError::storage(
                            "file_tree_entry_failed",
                            "failed to read directory entry",
                        )
                        .with_diagnostic("error", err.to_string()));
                    }
                };
                let name = entry.file_name().to_string_lossy().to_string();
                if name == ".git" {
                    continue;
                }
                if !include_hidden && is_hidden_name(&name) {
                    continue;
                }
                let path = entry.path();
                // `DirEntry::metadata()` does not follow symlinks and reuses
                // `WIN32_FIND_DATA` on Windows instead of opening a second
                // handle per file.
                let metadata = match entry.metadata() {
                    Ok(metadata) => metadata,
                    Err(_) if cur_depth > depth => continue,
                    Err(err) => {
                        return Err(VibexError::storage(
                            "file_metadata_failed",
                            "failed to read file metadata",
                        )
                        .with_diagnostic("path", path.display().to_string())
                        .with_diagnostic("error", err.to_string()));
                    }
                };
                let relative_path = match cur_parent.as_deref() {
                    Some(parent) if !parent.is_empty() => format!("{parent}/{name}"),
                    _ => name.clone(),
                };
                let kind = kind_for_entry(&path, metadata.file_type());
                let is_dir = kind == FileEntryKind::Directory;
                let ignored = is_git_internal_path(&relative_path)
                    || self.is_gitignored(&relative_path, kind);
                let item = FileTreeEntry {
                    workspace_id: self.workspace_id.clone(),
                    path: relative_path.clone(),
                    name: name.clone(),
                    parent_path: cur_parent.clone(),
                    kind,
                    size_bytes: if metadata.is_file() {
                        Some(metadata.len())
                    } else {
                        None
                    },
                    modified_at_ms: modified_at_ms(&metadata),
                    hidden: is_hidden_name(&name),
                    ignored,
                };
                entries.push(item);
                if is_dir && cur_depth < max_depth {
                    let sort_key = relative_path.to_lowercase();
                    if ignored {
                        local_ignored_dirs.push((path, relative_path, sort_key));
                    } else {
                        local_normal_dirs.push((path, relative_path, sort_key));
                    }
                }
            }

            if cur_depth < max_depth && entries.len() < max_entries {
                local_normal_dirs.sort_by(|left, right| left.2.cmp(&right.2));
                for (path, rel, _) in local_normal_dirs {
                    normal_queue.push_back((path, Some(rel), cur_depth + 1));
                }
                local_ignored_dirs.sort_by(|left, right| left.2.cmp(&right.2));
                for (path, rel, _) in local_ignored_dirs {
                    ignored_queue.push_back((path, Some(rel), cur_depth + 1));
                }
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn search_dir(
        &self,
        dir: &Path,
        matcher: &FileSearchMatcher,
        include_content: bool,
        include_ignored: bool,
        match_rel_path: bool,
        limit: usize,
        depth: usize,
        nested_ignores: &mut Vec<Gitignore>,
        results: &mut Vec<FileSearchResult>,
    ) -> VibexResult<()> {
        if depth >= MAX_SEARCH_DEPTH || results.len() >= limit {
            return Ok(());
        }
        let ignore_scope =
            NestedIgnoreScope::enter(nested_ignores, dir, !include_ignored && dir != self.root);
        let read_dir = match fs::read_dir(dir) {
            Ok(read_dir) => read_dir,
            Err(err)
                if dir != self.root
                    && matches!(
                        err.kind(),
                        std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::NotFound
                    ) =>
            {
                return Ok(());
            }
            Err(_) if depth > 0 => {
                return Ok(());
            }
            Err(err) => {
                return Err(VibexError::storage(
                    "file_search_read_failed",
                    "failed to read directory during search",
                )
                .with_diagnostic("path", dir.display().to_string())
                .with_diagnostic("error", err.to_string()));
            }
        };
        for entry in read_dir {
            if results.len() >= limit {
                break;
            }
            let Ok(entry) = entry else {
                continue;
            };
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if name == ".git" {
                continue;
            }
            // Search is best-effort over a workspace that can change while it is
            // being traversed. An entry may disappear (or become inaccessible)
            // after `read_dir` returns it; skip that entry instead of failing the
            // entire search with a metadata error.
            let Ok(kind) = kind_for_path(&path) else {
                continue;
            };
            let is_dir = kind == FileEntryKind::Directory;
            if !include_ignored
                && self.is_path_ignored_with_nested(&path, is_dir, ignore_scope.ignores)
            {
                continue;
            }
            let rel_path = self.relative_path(&path)?.unwrap_or_default();
            if !include_content && matcher.matches_path_filters(&rel_path, &name) {
                let matched_in_name = matcher.find(&name);
                let matched_in_rel = if matched_in_name.is_none() && match_rel_path {
                    matcher.find(&rel_path)
                } else {
                    None
                };
                if let Some(matched) = matched_in_name {
                    results.push(FileSearchResult {
                        workspace_id: self.workspace_id.clone(),
                        path: rel_path.clone(),
                        name: name.clone(),
                        kind,
                        line: None,
                        snippet: None,
                        match_start: u32::try_from(matched.start).ok(),
                        match_end: u32::try_from(matched.end).ok(),
                        matched_text: Some(name[matched].to_string()),
                        snippet_match_start: None,
                        snippet_match_end: None,
                    });
                } else if let Some(matched) = matched_in_rel {
                    results.push(FileSearchResult {
                        workspace_id: self.workspace_id.clone(),
                        path: rel_path.clone(),
                        name: name.clone(),
                        kind,
                        line: None,
                        snippet: None,
                        match_start: None,
                        match_end: None,
                        matched_text: Some(rel_path[matched].to_string()),
                        snippet_match_start: None,
                        snippet_match_end: None,
                    });
                }
            }
            if is_dir {
                self.search_dir(
                    &path,
                    matcher,
                    include_content,
                    include_ignored,
                    match_rel_path,
                    limit,
                    depth + 1,
                    ignore_scope.ignores,
                    results,
                )?;
            // Never follow symlinks (or inspect special files) for content
            // search. A dangling link makes `metadata` fail, while a valid link
            // could otherwise make a workspace search read outside its root.
            } else if include_content
                && kind == FileEntryKind::File
                && results.len() < limit
                && matcher.matches_path_filters(&rel_path, &name)
            {
                self.search_file_content(&path, matcher, limit, results)?;
            }
        }
        Ok(())
    }

    fn is_path_ignored_with_nested(
        &self,
        path: &Path,
        is_dir: bool,
        nested_ignores: &[Gitignore],
    ) -> bool {
        let mut ignored = self
            .ignore_matcher
            .matched_path_or_any_parents(path, is_dir)
            .is_ignore();
        for gi in nested_ignores {
            let m = gi.matched_path_or_any_parents(path, is_dir);
            if m.is_ignore() {
                ignored = true;
            } else if m.is_whitelist() {
                ignored = false;
            }
        }
        ignored
    }

    fn search_file_content(
        &self,
        path: &Path,
        matcher: &FileSearchMatcher,
        limit: usize,
        results: &mut Vec<FileSearchResult>,
    ) -> VibexResult<()> {
        // The file may have disappeared or changed type since the directory
        // entry was read. Search should skip that entry rather than turning a
        // transient per-file race into a user-visible search failure.
        let Ok(sym_meta) = fs::symlink_metadata(path) else {
            return Ok(());
        };
        if sym_meta.file_type().is_symlink() || !sym_meta.file_type().is_file() {
            return Ok(());
        }
        if sym_meta.len() > DEFAULT_MAX_READ_BYTES
            || preview_kind(path) == FilePreviewKind::Image
            || binary_preview_kind(path)
        {
            return Ok(());
        }

        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.custom_flags(unix_o_nofollow_flag());
        }
        let Ok(file) = options.open(path) else {
            return Ok(());
        };
        let Ok(open_meta) = file.metadata() else {
            return Ok(());
        };
        if !open_meta.is_file() || open_meta.len() > DEFAULT_MAX_READ_BYTES {
            return Ok(());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            if open_meta.dev() != sym_meta.dev() || open_meta.ino() != sym_meta.ino() {
                return Ok(());
            }
        }

        let Some(content) = read_bounded_search_content(file, DEFAULT_MAX_READ_BYTES) else {
            return Ok(());
        };
        for (index, line) in content.lines().enumerate() {
            if results.len() >= limit {
                break;
            }
            if let Some(matched) = matcher.find(line) {
                let (snippet, matched_text, snippet_match) =
                    content_search_snippet(line, matched.clone());
                results.push(FileSearchResult {
                    workspace_id: self.workspace_id.clone(),
                    path: self.relative_path(path)?.unwrap_or_default(),
                    name: file_name(path),
                    kind: FileEntryKind::File,
                    line: Some((index + 1) as u32),
                    snippet: Some(snippet),
                    match_start: u32::try_from(matched.start).ok(),
                    match_end: u32::try_from(matched.end).ok(),
                    matched_text: Some(matched_text),
                    snippet_match_start: u32::try_from(snippet_match.start).ok(),
                    snippet_match_end: u32::try_from(snippet_match.end).ok(),
                });
            }
        }
        Ok(())
    }

    fn entry_for_path(&self, path: &Path) -> VibexResult<FileTreeEntry> {
        let parent = path
            .parent()
            .and_then(|parent| self.relative_path(parent).ok().flatten());
        self.entry_for_path_with_parent(path, parent)
    }

    fn entry_for_path_with_parent(
        &self,
        path: &Path,
        parent_path: Option<String>,
    ) -> VibexResult<FileTreeEntry> {
        let metadata = fs::symlink_metadata(path).map_err(|err| {
            VibexError::storage("file_metadata_failed", "failed to read file metadata")
                .with_diagnostic("path", path.display().to_string())
                .with_diagnostic("error", err.to_string())
        })?;
        let name = file_name(path);
        let relative_path = self.relative_path(path)?.unwrap_or_default();
        let kind = kind_for_entry(path, metadata.file_type());
        Ok(FileTreeEntry {
            workspace_id: self.workspace_id.clone(),
            path: relative_path.clone(),
            name: name.clone(),
            parent_path,
            kind,
            size_bytes: if metadata.is_file() {
                Some(metadata.len())
            } else {
                None
            },
            modified_at_ms: modified_at_ms(&metadata),
            hidden: is_hidden_name(&name),
            ignored: is_git_internal_path(&relative_path)
                || self.is_gitignored(&relative_path, kind),
        })
    }

    fn is_gitignored(&self, relative_path: &str, kind: FileEntryKind) -> bool {
        if relative_path.is_empty() {
            return false;
        }
        self.ignore_matcher
            .matched_path_or_any_parents(relative_path, kind == FileEntryKind::Directory)
            .is_ignore()
    }

    fn ensure_workspace(&self, workspace_id: &WorkspaceId) -> VibexResult<()> {
        if workspace_id != &self.workspace_id {
            return Err(VibexError::validation(
                "workspace_mismatch",
                "file request workspace does not match service workspace",
            ));
        }
        Ok(())
    }

    /// Resolves an existing workspace-relative path and returns the logical
    /// path the caller asked for, not the canonical target behind it.
    ///
    /// Authorization walks the path one component at a time. Symbolic links
    /// are resolved and must still point inside the workspace, so a link
    /// planted inside cannot be used to read or write outside it. Directory
    /// junctions (`mklink /J`) are not symbolic links: Windows reports them as
    /// directories, while `Path::canonicalize` follows them to their target.
    /// Keeping the returned path logical is what lets a junction entry inside
    /// the workspace point at a target outside it without failing the
    /// workspace containment check.
    fn resolve_existing(&self, relative: &str) -> VibexResult<PathBuf> {
        let path = self.resolve_child_path(relative)?;
        self.authorize_existing_path(&path, "file_path_missing")?;
        Ok(path)
    }

    fn resolve_existing_entry(&self, relative: &str) -> VibexResult<PathBuf> {
        let path = self.resolve_child_path(relative)?;
        self.authorize_existing_path(&path, "file_symlink_target_missing")?;
        Ok(path)
    }

    /// Verifies that `path` exists and that every symbolic link on the way
    /// from the workspace root still resolves inside the workspace.
    ///
    /// Junctions are intentionally followed through their logical path instead
    /// of being canonicalized: the workspace boundary is the junction entry,
    /// not the target it points at. `final_symlink_missing_code` lets the
    /// caller distinguish an unresolvable final link from a missing path.
    fn authorize_existing_path(
        &self,
        path: &Path,
        final_symlink_missing_code: &'static str,
    ) -> VibexResult<()> {
        self.ensure_inside_root(path)?;
        let relative = path.strip_prefix(&self.root).map_err(|err| {
            VibexError::storage(
                "file_relative_path_failed",
                "failed to compute relative path",
            )
            .with_diagnostic("error", err.to_string())
        })?;
        let mut components = relative.components().peekable();
        let mut current = self.root.clone();
        while let Some(component) = components.next() {
            let is_final = components.peek().is_none();
            current.push(component.as_os_str());
            let metadata = fs::symlink_metadata(&current).map_err(|err| {
                VibexError::validation("file_path_missing", "path does not exist")
                    .with_diagnostic("path", current.display().to_string())
                    .with_diagnostic("error", err.to_string())
            })?;
            if !is_symbolic_link(&current, metadata.file_type()) {
                continue;
            }
            let missing_code = if is_final {
                final_symlink_missing_code
            } else {
                "file_path_missing"
            };
            let target = current.canonicalize().map_err(|err| {
                let message = if missing_code == "file_symlink_target_missing" {
                    "symbolic link target does not exist"
                } else {
                    "path does not exist"
                };
                VibexError::validation(missing_code, message)
                    .with_diagnostic("path", current.display().to_string())
                    .with_diagnostic("error", err.to_string())
            })?;
            self.ensure_inside_root(&target)?;
            // Continue from the resolved target so a later link is checked
            // against the real location, not the link spelling that reached
            // it.
            current = target;
        }
        Ok(())
    }

    fn resolve_existing_dir(&self, relative: &str) -> VibexResult<PathBuf> {
        let path = self.resolve_existing(relative)?;
        if !path.is_dir() {
            return Err(VibexError::validation(
                "file_path_not_directory",
                "path is not a directory",
            ));
        }
        Ok(path)
    }

    fn resolve_existing_file(&self, relative: &str) -> VibexResult<PathBuf> {
        let path = self.resolve_existing(relative)?;
        if !path.is_file() {
            return Err(VibexError::validation(
                "file_path_not_file",
                "path is not a file",
            ));
        }
        Ok(path)
    }

    fn resolve_for_write(&self, relative: &str) -> VibexResult<PathBuf> {
        let path = self.resolve_child_path(relative)?;
        if let Some(parent) = path.parent() {
            self.ensure_inside_root(parent)?;
            self.authorize_existing_path(parent, "file_path_missing")?;
        }
        Ok(path)
    }

    fn resolve_child_path(&self, relative: &str) -> VibexResult<PathBuf> {
        validate_relative_path(relative)?;
        Ok(if relative.is_empty() {
            self.root.clone()
        } else {
            self.root.join(relative)
        })
    }

    fn relative_path(&self, path: &Path) -> VibexResult<Option<String>> {
        if path == self.root {
            return Ok(None);
        }
        self.ensure_inside_root(path)?;
        let rel = path.strip_prefix(&self.root).map_err(|err| {
            VibexError::storage(
                "file_relative_path_failed",
                "failed to compute relative path",
            )
            .with_diagnostic("error", err.to_string())
        })?;
        Ok(Some(path_to_slash(rel)))
    }

    fn ensure_inside_root(&self, path: &Path) -> VibexResult<()> {
        if !path.starts_with(&self.root) {
            return Err(VibexError::validation(
                "file_path_outside_workspace",
                "path must stay inside the workspace root",
            )
            .with_diagnostic("path", path.display().to_string())
            .with_diagnostic("root", self.root.display().to_string()));
        }
        Ok(())
    }
}

fn build_workspace_ignore_matcher(root: &Path) -> VibexResult<Gitignore> {
    let mut builder = GitignoreBuilder::new(root);
    add_gitignore_file(&mut builder, &root.join(".gitignore"));
    add_gitignore_file(
        &mut builder,
        &root.join(".git").join("info").join("exclude"),
    );
    builder.build().map_err(|err| {
        VibexError::storage(
            "gitignore_matcher_failed",
            "failed to build gitignore matcher",
        )
        .with_diagnostic("root", root.display().to_string())
        .with_diagnostic("error", err.to_string())
    })
}

fn add_gitignore_file(builder: &mut GitignoreBuilder, path: &Path) {
    if path.is_file() {
        let _ = builder.add(path);
    }
}

fn is_git_internal_path(relative_path: &str) -> bool {
    Path::new(relative_path)
        .components()
        .any(|component| component.as_os_str() == ".git")
}

fn validate_relative_path(path: &str) -> VibexResult<()> {
    let path = Path::new(path);
    if path.is_absolute() {
        return Err(VibexError::validation(
            "absolute_child_path_rejected",
            "workspace child path must be relative",
        ));
    }
    for component in path.components() {
        match component {
            Component::CurDir | Component::Normal(_) => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(VibexError::validation(
                    "path_traversal_rejected",
                    "workspace child path must not escape the workspace",
                ));
            }
        }
    }
    Ok(())
}

struct FileReadObservation {
    prefix: Vec<u8>,
    revision: String,
    line_ending: FileLineEnding,
}

fn read_file_observation(path: &Path, max_bytes: u64) -> VibexResult<FileReadObservation> {
    let mut file = File::open(path).map_err(|err| {
        VibexError::storage("file_read_failed", "failed to read file")
            .with_diagnostic("path", path.display().to_string())
            .with_diagnostic("error", err.to_string())
    })?;
    let prefix_limit = usize::try_from(max_bytes).unwrap_or(usize::MAX);
    let mut prefix = Vec::with_capacity(prefix_limit.min(FILE_READ_CHUNK_BYTES));
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; FILE_READ_CHUNK_BYTES].into_boxed_slice();
    let mut lf = 0_u64;
    let mut crlf = 0_u64;
    let mut lone_cr = 0_u64;
    let mut pending_cr = false;
    loop {
        let read = file.read(&mut buffer).map_err(|err| {
            VibexError::storage("file_read_failed", "failed to read file")
                .with_diagnostic("path", path.display().to_string())
                .with_diagnostic("error", err.to_string())
        })?;
        if read == 0 {
            break;
        }
        let chunk = &buffer[..read];
        hasher.update(chunk);
        if prefix.len() < prefix_limit {
            let remaining = prefix_limit - prefix.len();
            prefix.extend_from_slice(&chunk[..chunk.len().min(remaining)]);
        }
        for byte in chunk {
            if pending_cr {
                if *byte == b'\n' {
                    crlf = crlf.saturating_add(1);
                    pending_cr = false;
                    continue;
                }
                lone_cr = lone_cr.saturating_add(1);
                pending_cr = false;
            }
            match *byte {
                b'\r' => pending_cr = true,
                b'\n' => lf = lf.saturating_add(1),
                _ => {}
            }
        }
    }
    if pending_cr {
        lone_cr = lone_cr.saturating_add(1);
    }
    let line_ending = match (lf > 0, crlf > 0, lone_cr > 0) {
        (false, false, false) => FileLineEnding::None,
        (true, false, false) => FileLineEnding::Lf,
        (false, true, false) => FileLineEnding::Crlf,
        _ => FileLineEnding::Mixed,
    };
    Ok(FileReadObservation {
        prefix,
        revision: format!("sha256:{:x}", hasher.finalize()),
        line_ending,
    })
}

/// Decodes raw file bytes into UTF-8 text along with the detected (or explicitly
/// requested) [`FileEncoding`].
///
/// Auto-detection checks BOMs and strict UTF-8 first, rejects binary control bytes,
/// scores CJK legacy encodings (`GB18030` / `Big5` / `Shift-JIS` / `EUC-KR`) via
/// `encoding_rs`, falls back to `Windows-1252` / `Latin-1`, and returns `None` for
/// binary files.
pub fn decode_text_bytes(
    bytes: &[u8],
    truncated: bool,
    encoding_override: Option<FileEncoding>,
) -> Option<(String, FileEncoding)> {
    if let Some(requested) = encoding_override {
        return decode_with_explicit_encoding(bytes, truncated, requested);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return decode_utf8_slice(rest, truncated).map(|text| (text, FileEncoding::Utf8Bom));
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE])
        && let Some(text) = decode_utf16_le(rest, truncated)
    {
        return Some((text, FileEncoding::Utf16Le));
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF])
        && let Some(text) = decode_utf16_be(rest, truncated)
    {
        return Some((text, FileEncoding::Utf16Be));
    }
    if let Some(text) = decode_utf8_slice(bytes, truncated) {
        return Some((text, FileEncoding::Utf8));
    }
    if !is_plausible_legacy_text_bytes(bytes) {
        return None;
    }
    if let Some((text, encoding)) = detect_cjk_legacy_encoding(bytes, truncated) {
        return Some((text, encoding));
    }
    if bytes.iter().any(|&b| matches!(b, 0x80..=0x9F))
        && !bytes
            .iter()
            .any(|&b| matches!(b, 0x81 | 0x8D | 0x8F | 0x90 | 0x9D))
    {
        let (decoded, _) = encoding_rs::WINDOWS_1252.decode_without_bom_handling(bytes);
        return Some((decoded.into_owned(), FileEncoding::Windows1252));
    }
    let text: String = bytes.iter().map(|&b| char::from(b)).collect();
    Some((text, FileEncoding::Latin1))
}

const MAX_LOG_FILTER_SCAN_BYTES: u64 = 64 * 1024 * 1024;
const LOG_TAIL_WINDOW_MIN_BYTES: u64 = 64 * 1024;
const LOG_TAIL_WINDOW_MAX_BYTES: u64 = 2 * 1024 * 1024;

/// Reads a bounded raw byte window (`<= 64 KiB`) from any local file for the
/// HexBinary inspector, sniffing the leading magic header independently of `offset`.
pub fn read_local_hex_slice(
    path: &Path,
    workspace_id: WorkspaceId,
    display_path: &str,
    offset: u64,
    length: usize,
) -> VibexResult<FileHexSliceResponse> {
    let metadata = path_metadata(path)?;
    if !metadata.is_file() {
        return Err(VibexError::validation(
            "file_not_regular",
            "hex inspection requires a regular file",
        ));
    }
    let total_size = metadata.len();
    let name = file_name(path);
    let requested_len = if length == 0 {
        FILE_HEX_DEFAULT_PAGE_BYTES
    } else {
        length.min(FILE_HEX_SLICE_MAX_BYTES)
    };
    let mut file = File::open(path).map_err(|err| {
        VibexError::storage("file_read_failed", "failed to open file for hex slice")
            .with_diagnostic("path", path.display().to_string())
            .with_diagnostic("error", err.to_string())
    })?;

    let mut head = [0_u8; 32];
    let head_len = read_exact_or_eof(&mut file, &mut head)?;
    let magic_label = sniff_binary_magic_label(&head[..head_len]).to_string();

    let clamped_offset = offset.min(total_size);
    file.seek(SeekFrom::Start(clamped_offset)).map_err(|err| {
        VibexError::storage("file_seek_failed", "failed to seek hex slice offset")
            .with_diagnostic("offset", clamped_offset.to_string())
            .with_diagnostic("error", err.to_string())
    })?;

    let remaining =
        usize::try_from(total_size.saturating_sub(clamped_offset)).unwrap_or(usize::MAX);
    let to_read = requested_len.min(remaining);
    let mut buf = vec![0_u8; to_read];
    let actual_len = read_exact_or_eof(&mut file, &mut buf)?;
    buf.truncate(actual_len);
    let eof = clamped_offset.saturating_add(actual_len as u64) >= total_size;
    let bytes_base64 = base64::engine::general_purpose::STANDARD.encode(&buf);

    Ok(FileHexSliceResponse {
        workspace_id,
        path: display_path.to_string(),
        name,
        total_size,
        offset: clamped_offset,
        bytes_base64,
        byte_len: actual_len,
        eof,
        magic_label,
    })
}

/// Streams a bounded window of lines (`<= 500` lines/RPC, `<= 8 KiB`/line) from
/// a local text or log file without loading the full file into memory.
pub fn read_local_lines_window(
    path: &Path,
    workspace_id: WorkspaceId,
    display_path: &str,
    request: &FileLinesWindowRequest,
) -> VibexResult<FileLinesWindowResponse> {
    let metadata = path_metadata(path)?;
    if !metadata.is_file() {
        return Err(VibexError::validation(
            "file_not_regular",
            "line stream requires a regular file",
        ));
    }
    let file_size_bytes = metadata.len();
    let name = file_name(path);
    let line_count = if request.line_count == 0 {
        FILE_LINES_WINDOW_DEFAULT_LINES
    } else {
        request.line_count.min(FILE_LINES_WINDOW_MAX_LINES)
    };
    let filter_query = request
        .filter_query
        .as_deref()
        .map(str::trim)
        .filter(|q| !q.is_empty())
        .map(|q| q.to_lowercase());
    let filter_active = filter_query.is_some();

    let mut file = File::open(path).map_err(|err| {
        VibexError::storage("file_read_failed", "failed to open file for line stream")
            .with_diagnostic("path", path.display().to_string())
            .with_diagnostic("error", err.to_string())
    })?;

    // Sample leading 64 KiB for deterministic encoding detection.
    let mut sample = vec![0_u8; usize::try_from(file_size_bytes.min(64 * 1024)).unwrap_or(0)];
    let sample_len = read_exact_or_eof(&mut file, &mut sample)?;
    sample.truncate(sample_len);
    let encoding = decode_text_bytes(
        &sample,
        file_size_bytes > sample_len as u64,
        request.encoding_override,
    )
    .map(|(_, enc)| enc)
    .unwrap_or(FileEncoding::Utf8);

    // Fast O(1) tail seek when viewing the end of an unfiltered large file.
    if request.from_tail && !filter_active {
        let tail_window = ((line_count as u64).saturating_mul(1024))
            .clamp(LOG_TAIL_WINDOW_MIN_BYTES, LOG_TAIL_WINDOW_MAX_BYTES);
        let seek_pos = file_size_bytes.saturating_sub(tail_window);
        file.seek(SeekFrom::Start(seek_pos)).map_err(|err| {
            VibexError::storage("file_seek_failed", "failed to seek tail window")
                .with_diagnostic("error", err.to_string())
        })?;
        let mut reader = BufReader::with_capacity(FILE_READ_CHUNK_BYTES, file);
        let mut current_offset = seek_pos;
        let mut raw_buf = Vec::with_capacity(512);
        // When starting mid-file, discard the partial leading line cleanly.
        if seek_pos > 0 {
            let (consumed, _) =
                read_line_bounded(&mut reader, &mut raw_buf, FILE_LINES_MAX_LINE_BYTES)?;
            current_offset = current_offset.saturating_add(consumed);
        }
        let mut all_tail_lines: Vec<(u64, String, bool)> = Vec::new();
        let mut tail_bytes_total: u64 = 0;
        loop {
            raw_buf.clear();
            let line_offset = current_offset;
            let (consumed, truncated) =
                read_line_bounded(&mut reader, &mut raw_buf, FILE_LINES_MAX_LINE_BYTES)?;
            if consumed == 0 {
                break;
            }
            current_offset = current_offset.saturating_add(consumed);
            tail_bytes_total = tail_bytes_total.saturating_add(consumed);
            let text = decode_stream_line(&raw_buf, encoding);
            all_tail_lines.push((line_offset, text, truncated));
        }
        let observed = all_tail_lines.len() as u64;
        let estimated_total_lines = if seek_pos == 0 {
            Some(observed)
        } else if observed > 0 && tail_bytes_total > 0 {
            let avg_bytes = (tail_bytes_total / observed).max(1);
            Some((file_size_bytes / avg_bytes).max(observed))
        } else {
            None
        };
        let keep_start = all_tail_lines.len().saturating_sub(line_count);
        let kept = &all_tail_lines[keep_start..];
        let base_line_number = if seek_pos == 0 {
            (keep_start as u64).saturating_add(1)
        } else {
            estimated_total_lines
                .unwrap_or(kept.len() as u64)
                .saturating_sub(kept.len() as u64)
                .saturating_add(1)
        };
        let lines: Vec<FileStreamLine> = kept
            .iter()
            .enumerate()
            .map(|(idx, (byte_offset, text, truncated))| FileStreamLine {
                line_number: base_line_number.saturating_add(idx as u64),
                byte_offset: *byte_offset,
                text: text.clone(),
                truncated: *truncated,
            })
            .collect();
        let start_line = lines.first().map(|l| l.line_number).unwrap_or(1);
        let end_line = lines.last().map(|l| l.line_number).unwrap_or(start_line);
        return Ok(FileLinesWindowResponse {
            workspace_id,
            path: display_path.to_string(),
            name,
            file_size_bytes,
            encoding,
            start_line,
            end_line,
            estimated_total_lines,
            has_more: false,
            from_tail: true,
            filter_active: false,
            lines,
        });
    }

    // Forward streaming scan from file start (handles exact 1-based line jumps & bounded filter).
    file.seek(SeekFrom::Start(0)).map_err(|err| {
        VibexError::storage("file_seek_failed", "failed to rewind file for line stream")
            .with_diagnostic("error", err.to_string())
    })?;
    let mut reader = BufReader::with_capacity(FILE_READ_CHUNK_BYTES, file);
    let target_start = request.start_line.max(1);
    let mut current_line_no: u64 = 0;
    let mut current_offset: u64 = 0;
    let mut bytes_scanned_since_start: u64 = 0;
    let mut raw_buf = Vec::with_capacity(512);
    let mut lines = Vec::with_capacity(line_count.min(256));
    let mut has_more = false;
    let mut sample_bytes_for_estimate: u64 = 0;
    let mut sample_lines_for_estimate: u64 = 0;

    loop {
        raw_buf.clear();
        let line_offset = current_offset;
        let (consumed, truncated) = if current_line_no.saturating_add(1) < target_start {
            // Fast skip without decoding or keeping text.
            let skipped = skip_line_bytes(&mut reader)?;
            (skipped, false)
        } else {
            read_line_bounded(&mut reader, &mut raw_buf, FILE_LINES_MAX_LINE_BYTES)?
        };
        if consumed == 0 {
            break;
        }
        current_line_no = current_line_no.saturating_add(1);
        current_offset = current_offset.saturating_add(consumed);
        sample_bytes_for_estimate = sample_bytes_for_estimate.saturating_add(consumed);
        sample_lines_for_estimate = sample_lines_for_estimate.saturating_add(1);

        if current_line_no < target_start {
            continue;
        }
        bytes_scanned_since_start = bytes_scanned_since_start.saturating_add(consumed);

        let text = decode_stream_line(&raw_buf, encoding);
        let matches = match &filter_query {
            Some(needle) => text.to_lowercase().contains(needle),
            None => true,
        };
        if matches {
            if lines.len() < line_count {
                lines.push(FileStreamLine {
                    line_number: current_line_no,
                    byte_offset: line_offset,
                    text,
                    truncated,
                });
            } else {
                has_more = true;
                break;
            }
        }
        if filter_active && bytes_scanned_since_start >= MAX_LOG_FILTER_SCAN_BYTES {
            has_more = current_offset < file_size_bytes;
            break;
        }
    }

    let estimated_total_lines = if !has_more && current_offset >= file_size_bytes {
        Some(current_line_no)
    } else if sample_lines_for_estimate > 0 && sample_bytes_for_estimate > 0 {
        let avg_bytes = (sample_bytes_for_estimate / sample_lines_for_estimate).max(1);
        Some((file_size_bytes / avg_bytes).max(current_line_no))
    } else {
        None
    };

    let start_line = lines.first().map(|l| l.line_number).unwrap_or(target_start);
    let end_line = lines.last().map(|l| l.line_number).unwrap_or(start_line);

    Ok(FileLinesWindowResponse {
        workspace_id,
        path: display_path.to_string(),
        name,
        file_size_bytes,
        encoding,
        start_line,
        end_line,
        estimated_total_lines,
        has_more,
        from_tail: false,
        filter_active,
        lines,
    })
}

fn read_exact_or_eof(file: &mut File, buf: &mut [u8]) -> VibexResult<usize> {
    let mut total = 0;
    while total < buf.len() {
        let n = file.read(&mut buf[total..]).map_err(|err| {
            VibexError::storage("file_read_failed", "failed to read file bytes")
                .with_diagnostic("error", err.to_string())
        })?;
        if n == 0 {
            break;
        }
        total += n;
    }
    Ok(total)
}

fn skip_line_bytes<R: BufRead>(reader: &mut R) -> VibexResult<u64> {
    let mut total = 0_u64;
    loop {
        let available = reader.fill_buf().map_err(|err| {
            VibexError::storage("file_read_failed", "failed to scan file stream")
                .with_diagnostic("error", err.to_string())
        })?;
        if available.is_empty() {
            return Ok(total);
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            let consume = pos + 1;
            reader.consume(consume);
            return Ok(total.saturating_add(consume as u64));
        }
        let len = available.len();
        reader.consume(len);
        total = total.saturating_add(len as u64);
    }
}

fn read_line_bounded<R: BufRead>(
    reader: &mut R,
    out: &mut Vec<u8>,
    max_bytes: usize,
) -> VibexResult<(u64, bool)> {
    let mut total = 0_u64;
    let mut truncated = false;
    loop {
        let available = reader.fill_buf().map_err(|err| {
            VibexError::storage("file_read_failed", "failed to read line from stream")
                .with_diagnostic("error", err.to_string())
        })?;
        if available.is_empty() {
            return Ok((total, truncated));
        }
        let (chunk, done) = match available.iter().position(|&b| b == b'\n') {
            Some(pos) => (&available[..=pos], true),
            None => (available, false),
        };
        let remaining_cap = max_bytes.saturating_sub(out.len());
        if remaining_cap > 0 {
            let copy_len = chunk.len().min(remaining_cap);
            out.extend_from_slice(&chunk[..copy_len]);
            if copy_len < chunk.len() {
                truncated = true;
            }
        } else {
            truncated = true;
        }
        let consume = chunk.len();
        reader.consume(consume);
        total = total.saturating_add(consume as u64);
        if done {
            return Ok((total, truncated));
        }
    }
}

fn decode_stream_line(raw: &[u8], encoding: FileEncoding) -> String {
    let trimmed = raw
        .strip_suffix(b"\n")
        .unwrap_or(raw)
        .strip_suffix(b"\r")
        .unwrap_or_else(|| raw.strip_suffix(b"\n").unwrap_or(raw));
    decode_text_bytes(trimmed, true, Some(encoding))
        .map(|(text, _)| text)
        .unwrap_or_else(|| String::from_utf8_lossy(trimmed).into_owned())
}

fn decode_with_explicit_encoding(
    bytes: &[u8],
    truncated: bool,
    encoding: FileEncoding,
) -> Option<(String, FileEncoding)> {
    match encoding {
        FileEncoding::Binary => None,
        FileEncoding::Utf8 => {
            let text = decode_utf8_slice(bytes, truncated).unwrap_or_else(|| {
                encoding_rs::UTF_8
                    .decode_without_bom_handling(bytes)
                    .0
                    .into_owned()
            });
            Some((text, FileEncoding::Utf8))
        }
        FileEncoding::Utf8Bom => {
            let rest = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
            let text = decode_utf8_slice(rest, truncated).unwrap_or_else(|| {
                encoding_rs::UTF_8
                    .decode_without_bom_handling(rest)
                    .0
                    .into_owned()
            });
            Some((text, FileEncoding::Utf8Bom))
        }
        FileEncoding::Utf16Le => {
            let rest = bytes.strip_prefix(&[0xFF, 0xFE]).unwrap_or(bytes);
            let len = if truncated {
                rest.len() & !1
            } else {
                rest.len()
            };
            let (decoded, _) = encoding_rs::UTF_16LE.decode_without_bom_handling(&rest[..len]);
            Some((decoded.into_owned(), FileEncoding::Utf16Le))
        }
        FileEncoding::Utf16Be => {
            let rest = bytes.strip_prefix(&[0xFE, 0xFF]).unwrap_or(bytes);
            let len = if truncated {
                rest.len() & !1
            } else {
                rest.len()
            };
            let (decoded, _) = encoding_rs::UTF_16BE.decode_without_bom_handling(&rest[..len]);
            Some((decoded.into_owned(), FileEncoding::Utf16Be))
        }
        FileEncoding::Gb18030
        | FileEncoding::Big5
        | FileEncoding::ShiftJis
        | FileEncoding::EucKr
        | FileEncoding::Windows1252 => {
            let rs_enc = encoding_rs_for_file_encoding(encoding)?;
            let text = decode_legacy_strict(bytes, rs_enc, truncated)
                .unwrap_or_else(|| rs_enc.decode_without_bom_handling(bytes).0.into_owned());
            Some((text, encoding))
        }
        FileEncoding::Latin1 => {
            let text: String = bytes.iter().map(|&b| char::from(b)).collect();
            Some((text, FileEncoding::Latin1))
        }
    }
}

fn decode_utf16_le(rest: &[u8], truncated: bool) -> Option<String> {
    let len = if truncated {
        rest.len() & !1
    } else {
        rest.len()
    };
    if len % 2 != 0 {
        return None;
    }
    let units: Vec<u16> = rest[..len]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&pair| u16::from_le_bytes(pair))
        .collect();
    String::from_utf16(&units).ok()
}

fn decode_utf16_be(rest: &[u8], truncated: bool) -> Option<String> {
    let len = if truncated {
        rest.len() & !1
    } else {
        rest.len()
    };
    if len % 2 != 0 {
        return None;
    }
    let units: Vec<u16> = rest[..len]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&pair| u16::from_be_bytes(pair))
        .collect();
    String::from_utf16(&units).ok()
}

fn is_plausible_legacy_text_bytes(bytes: &[u8]) -> bool {
    !bytes.is_empty()
        && bytes.iter().all(|&b| {
            b == b'\t'
                || b == b'\n'
                || b == b'\r'
                || b == 0x0C
                || b == 0x1B
                || (b >= 0x20 && b != 0x7F)
        })
}

fn encoding_rs_for_file_encoding(encoding: FileEncoding) -> Option<&'static encoding_rs::Encoding> {
    match encoding {
        FileEncoding::Gb18030 => Some(encoding_rs::GB18030),
        FileEncoding::Big5 => Some(encoding_rs::BIG5),
        FileEncoding::ShiftJis => Some(encoding_rs::SHIFT_JIS),
        FileEncoding::EucKr => Some(encoding_rs::EUC_KR),
        FileEncoding::Windows1252 => Some(encoding_rs::WINDOWS_1252),
        _ => None,
    }
}

fn decode_legacy_strict(
    bytes: &[u8],
    encoding: &'static encoding_rs::Encoding,
    truncated: bool,
) -> Option<String> {
    let max_trim = if truncated { 3.min(bytes.len()) } else { 0 };
    for trim in 0..=max_trim {
        let slice = &bytes[..bytes.len() - trim];
        let (decoded, had_errors) = encoding.decode_without_bom_handling(slice);
        if !had_errors {
            return Some(decoded.into_owned());
        }
    }
    None
}

fn detect_cjk_legacy_encoding(bytes: &[u8], truncated: bool) -> Option<(String, FileEncoding)> {
    const COMMON_ZH_SIMPLIFIED: &str = "的一是不了我在人有这中大为上个国我以要他时来用们生到作地于出就分对成会可主发年动同工也能下过子说产种面而方后多定行学法所民得经十三之进着等部度家电力里如水化高自二理起小物现实加量都两体制机当使点从业本去把性好应开它合还因由其些然前外天政四日那社义事平形相全表间样与关各重新线内数正心反你明看原又么利比或但质气第向道命此变条只没结解问意建月公无系军很情者最立代想已通并提直题党程展五果料象员革位入常文总次品式活设及管特件长求老头基资边流路级少图山统接知较将组见计别她手角期根论运农指几九区强放决西被干做必战先回则任取据处队南给色光门即保治北造百规热领七海口东导器压志世金增争济阶油思术极交受联什认六共权收证改清己美再采转更单风切打白教速花带安场身车例真务具万每目至达走积示议声报斗完类八离华名确才科张信马节话米整空元况今集温传土许步群广石记需段研界拉林律叫且究观越织装影算低持音众书布复容儿须际商非验连断深难近矿千周委素技备半办青省列习响约支般史感劳便团往酸历市克何除消构府称太准精值号率族维划选标写存候毛亲快效斯院查江型眼王按格养易置派层片始却专状育厂京识适属圆包火住调满县局照参红细引听该铁价严测编试码文件配置日志错误";
    const COMMON_ZH_TRADITIONAL: &str = "的一是不了我在人有這中大為上個國以要他時來用們生到作地於出就分對成會可主發年動同工也能下過子說產種面而方後多定行學法所民得經十三之進著等部度家電裡如水化高自二理起小物現實加量都兩體制機當使點從業本去把性好應開它合還因由其些然前外天政四日那社義事平形相全表間樣與關各重新線內數正心反你明看原又麼利比或但質氣第向道命此變條只沒結解問意建月公無系軍很情者最立代想已通並提直題程展五果料象員革位入常文總次品式活設及管特件長求老頭基資邊流路級少圖山統接知較將組見計別她手角期根論運農指幾九區強放決西被幹做必戰先回則任取據處隊南給色光門即保治北造百規熱領七海口東導器壓志世金增爭濟階油思術極交受聯什認六共權收證改清己美再採轉更單風切打白教速花帶安場身車例真務具萬每目至達走積示議聲報斗完類八離華名確才科張信馬節話米整空元況今集溫傳土許步群廣石記需段研界拉林律叫且究觀越織裝影算低持音眾書布復容兒須際商非驗連斷深難近礦千週委素技備半辦青省列習響約支般史感勞便團往酸歷市克何除消構府稱太準精值號率族維劃選標寫存候毛親快效斯院查江型眼王按格養易置派層片始卻專狀育廠京識適屬圓包火住調滿縣局照參紅細引聽該鐵價嚴測編試碼檔案繁歡";
    const COMMON_KO_HANGUL: &str = "이다는은가을를의에로하고지한서수것들어아그기사대시인자리도나전제연보정성원스트입니요안녕세국학코딩테파일로그설정오류결과사용자문서";

    let sample = &bytes[..bytes.len().min(64 * 1024)];
    let sample_truncated = truncated || sample.len() < bytes.len();

    let candidates = [
        (FileEncoding::Gb18030, encoding_rs::GB18030),
        (FileEncoding::ShiftJis, encoding_rs::SHIFT_JIS),
        (FileEncoding::Big5, encoding_rs::BIG5),
        (FileEncoding::EucKr, encoding_rs::EUC_KR),
    ];

    let mut best: Option<(i64, usize, FileEncoding)> = None;
    for (enc, rs_enc) in candidates {
        let Some(decoded) = decode_legacy_strict(sample, rs_enc, sample_truncated) else {
            continue;
        };
        let mut score: i64 = 0;
        let mut cjk_chars: usize = 0;
        for ch in decoded.chars() {
            if ch.is_ascii() {
                continue;
            }
            let code = ch as u32;
            match enc {
                FileEncoding::ShiftJis => {
                    if matches!(code, 0x3040..=0x30FF) {
                        // Fullwidth Hiragana & Katakana strongly indicate genuine Shift-JIS.
                        score += 12;
                        cjk_chars += 1;
                    } else if matches!(code, 0xFF61..=0xFF9F) {
                        // Single-byte halfwidth Katakana (`0xA1..=0xDF`) overlaps heavily with
                        // GB2312/GBK/EUC-KR lead and trail bytes, so never reward it as a signal.
                        score -= 2;
                    } else if matches!(code, 0x3000..=0x303F | 0xFF01..=0xFF60) {
                        score += 5;
                        cjk_chars += 1;
                    } else if matches!(code, 0x4E00..=0x9FFF) {
                        score += 2;
                        cjk_chars += 1;
                    } else {
                        score -= 4;
                    }
                }
                FileEncoding::EucKr => {
                    if matches!(code, 0xAC00..=0xD7A3) {
                        score += if COMMON_KO_HANGUL.contains(ch) { 10 } else { 4 };
                        cjk_chars += 1;
                    } else if matches!(code, 0x3131..=0x318E) {
                        score += 4;
                        cjk_chars += 1;
                    } else if matches!(code, 0x4E00..=0x9FFF) {
                        score += 1;
                        cjk_chars += 1;
                    } else if matches!(code, 0x3000..=0x303F | 0xFF01..=0xFF60) {
                        score += 2;
                        cjk_chars += 1;
                    } else {
                        score -= 4;
                    }
                }
                FileEncoding::Gb18030 => {
                    if COMMON_ZH_SIMPLIFIED.contains(ch) {
                        score += 10;
                        cjk_chars += 1;
                    } else if matches!(code, 0x3000..=0x303F | 0xFF01..=0xFF60) {
                        score += 6;
                        cjk_chars += 1;
                    } else if matches!(code, 0x4E00..=0x9FFF) {
                        score += 2;
                        cjk_chars += 1;
                    } else if matches!(code, 0x2018..=0x2026) {
                        score += 3;
                        cjk_chars += 1;
                    } else {
                        score -= 5;
                    }
                }
                FileEncoding::Big5 => {
                    if COMMON_ZH_TRADITIONAL.contains(ch) {
                        score += 10;
                        cjk_chars += 1;
                    } else if matches!(code, 0x3000..=0x303F | 0xFF01..=0xFF60) {
                        score += 6;
                        cjk_chars += 1;
                    } else if matches!(code, 0x4E00..=0x9FFF) {
                        score += 2;
                        cjk_chars += 1;
                    } else {
                        score -= 5;
                    }
                }
                _ => {}
            }
        }
        // Bonus for Big5 ASCII-range trail bytes (`0x40..=0x7E`), which never occur
        // in GB2312 or EUC-KR and strongly separate Big5 from GB18030.
        if enc == FileEncoding::Big5 {
            let mut i = 0;
            while i + 1 < sample.len() {
                if (0xA1..=0xF9).contains(&sample[i]) {
                    if (0x40..=0x7E).contains(&sample[i + 1]) {
                        score += 3;
                    }
                    i += 2;
                } else {
                    i += 1;
                }
            }
        }
        if cjk_chars == 0 {
            continue;
        }
        // Guard against isolated 2-byte European accented pairs (e.g. `éà`)
        // accidentally decoding to a single rare Hanzi.
        if cjk_chars == 1 && score < 8 {
            continue;
        }
        if score < (cjk_chars as i64) * 3 {
            continue;
        }
        if best.is_none_or(|(best_score, _, _)| score > best_score) {
            best = Some((score, cjk_chars, enc));
        }
    }

    let (_, _, winner) = best?;
    let rs_enc = encoding_rs_for_file_encoding(winner)?;
    let full = decode_legacy_strict(bytes, rs_enc, truncated)?;
    Some((full, winner))
}

fn decode_utf8_slice(bytes: &[u8], truncated: bool) -> Option<String> {
    let mut end = bytes.len();
    while std::str::from_utf8(&bytes[..end]).is_err() {
        if !truncated || bytes.len().saturating_sub(end) >= 4 || end == 0 {
            return None;
        }
        end -= 1;
    }
    std::str::from_utf8(&bytes[..end]).ok().map(str::to_string)
}

fn file_revision(path: &Path) -> VibexResult<String> {
    read_file_observation(path, 0).map(|observation| observation.revision)
}

fn encode_file_content(
    content: &str,
    encoding: Option<FileEncoding>,
    line_ending: Option<FileLineEnding>,
) -> VibexResult<Vec<u8>> {
    if encoding == Some(FileEncoding::Binary) {
        return Err(VibexError::validation(
            "file_write_binary_encoding_rejected",
            "binary files cannot be written through the text editor",
        ));
    }
    let normalized = normalize_text_line_endings(content);
    let text = match line_ending.unwrap_or(FileLineEnding::None) {
        FileLineEnding::Crlf => normalized.replace('\n', "\r\n"),
        FileLineEnding::None | FileLineEnding::Lf | FileLineEnding::Mixed => normalized,
    };
    match encoding.unwrap_or(FileEncoding::Utf8) {
        FileEncoding::Utf8 => Ok(text.into_bytes()),
        FileEncoding::Utf8Bom => {
            let mut bytes = Vec::with_capacity(text.len().saturating_add(3));
            bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
            bytes.extend_from_slice(text.as_bytes());
            Ok(bytes)
        }
        FileEncoding::Utf16Le => {
            let mut bytes = Vec::with_capacity(text.len().saturating_mul(2).saturating_add(2));
            bytes.extend_from_slice(&[0xFF, 0xFE]);
            for unit in text.encode_utf16() {
                bytes.extend_from_slice(&unit.to_le_bytes());
            }
            Ok(bytes)
        }
        FileEncoding::Utf16Be => {
            let mut bytes = Vec::with_capacity(text.len().saturating_mul(2).saturating_add(2));
            bytes.extend_from_slice(&[0xFE, 0xFF]);
            for unit in text.encode_utf16() {
                bytes.extend_from_slice(&unit.to_be_bytes());
            }
            Ok(bytes)
        }
        FileEncoding::Gb18030
        | FileEncoding::Big5
        | FileEncoding::ShiftJis
        | FileEncoding::EucKr
        | FileEncoding::Windows1252 => {
            let target = encoding.unwrap_or(FileEncoding::Utf8);
            let rs_enc = encoding_rs_for_file_encoding(target).ok_or_else(|| {
                VibexError::validation(
                    "file_write_encoding_unsupported",
                    "requested text encoding is not supported",
                )
            })?;
            let (encoded, _, had_unmappable) = rs_enc.encode(&text);
            if had_unmappable {
                return Err(VibexError::validation(
                    "file_write_encoding_unmappable",
                    "file contains characters that cannot be represented in the selected encoding",
                ));
            }
            Ok(encoded.into_owned())
        }
        FileEncoding::Latin1 => {
            let mut bytes = Vec::with_capacity(text.len());
            for ch in text.chars() {
                let code = ch as u32;
                if code <= 0xFF {
                    bytes.push(code as u8);
                } else {
                    bytes.push(b'?');
                }
            }
            Ok(bytes)
        }
        FileEncoding::Binary => unreachable!("checked above"),
    }
}

fn normalize_text_line_endings(content: &str) -> String {
    let mut normalized = String::with_capacity(content.len());
    let mut chars = content.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            normalized.push('\n');
        } else {
            normalized.push(ch);
        }
    }
    normalized
}

fn atomic_replace(path: &Path, bytes: &[u8]) -> VibexResult<()> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| VibexError::validation("file_name_invalid", "file name is invalid"))?;
    let (temporary, mut file) = create_atomic_temp(path, name)?;
    let result = (|| {
        file.write_all(bytes).map_err(|err| {
            VibexError::storage(
                "file_atomic_temp_write_failed",
                "failed to write file content",
            )
            .with_diagnostic("error", err.to_string())
        })?;
        file.sync_all().map_err(|err| {
            VibexError::storage(
                "file_atomic_temp_sync_failed",
                "failed to synchronize file content",
            )
            .with_diagnostic("error", err.to_string())
        })?;
        drop(file);
        replace_file(&temporary, path).map_err(|err| {
            VibexError::storage("file_atomic_publish_failed", "failed to publish saved file")
                .with_diagnostic("path", path.display().to_string())
                .with_diagnostic("error", err.to_string())
        })?;
        sync_parent(path).map_err(|err| {
            VibexError::storage(
                "file_atomic_parent_sync_failed",
                "failed to synchronize the file directory",
            )
            .with_diagnostic("error", err.to_string())
        })?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn create_atomic_temp(path: &Path, name: &str) -> VibexResult<(PathBuf, File)> {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    for attempt in 0..16_u64 {
        let sequence = TEMP_FILE_SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let temporary = path.with_file_name(format!(
            ".{name}.vibex-tmp-{}-{timestamp}-{sequence}-{attempt}",
            std::process::id()
        ));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(file) => {
                if let Ok(metadata) = fs::metadata(path)
                    && let Err(error) = fs::set_permissions(&temporary, metadata.permissions())
                {
                    let _ = fs::remove_file(&temporary);
                    return Err(VibexError::storage(
                        "file_atomic_temp_permissions_failed",
                        "failed to preserve file permissions for atomic save",
                    )
                    .with_diagnostic("path", temporary.display().to_string())
                    .with_diagnostic("error", error.to_string()));
                }
                return Ok((temporary, file));
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(VibexError::storage(
                    "file_atomic_temp_create_failed",
                    "failed to create an atomic-write temporary file",
                )
                .with_diagnostic("path", temporary.display().to_string())
                .with_diagnostic("error", error.to_string()));
            }
        }
    }
    Err(VibexError::conflict(
        "file_atomic_temp_collision",
        "could not allocate an atomic-write temporary file",
    ))
}

fn mutation_paths_overlap(left: &Path, right: &Path) -> bool {
    left == right || left.starts_with(right) || right.starts_with(left)
}

#[cfg(not(target_os = "windows"))]
fn replace_file(source: &Path, destination: &Path) -> std::io::Result<()> {
    fs::rename(source, destination)
}

#[cfg(target_os = "windows")]
fn replace_file(source: &Path, destination: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt as _;
    use windows_sys::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };
    let source = source
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let destination = destination
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let result = unsafe {
        MoveFileExW(
            source.as_ptr(),
            destination.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if result == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn sync_parent(path: &Path) -> std::io::Result<()> {
    #[cfg(not(unix))]
    let _ = path;
    #[cfg(unix)]
    if let Some(parent) = path.parent() {
        File::open(parent)?.sync_all()?;
    }
    Ok(())
}

fn path_metadata(path: &Path) -> VibexResult<fs::Metadata> {
    fs::metadata(path).map_err(|err| {
        VibexError::storage("file_metadata_failed", "failed to read file metadata")
            .with_diagnostic("path", path.display().to_string())
            .with_diagnostic("error", err.to_string())
    })
}

#[derive(Debug, Clone, Copy)]
struct CopyBudget {
    max_depth: usize,
    max_entries: usize,
    max_bytes: u64,
    entries_copied: usize,
    bytes_copied: u64,
}

impl CopyBudget {
    fn default_limits() -> Self {
        Self {
            max_depth: MAX_COPY_DEPTH,
            max_entries: MAX_COPY_ENTRIES,
            max_bytes: MAX_COPY_TOTAL_BYTES,
            entries_copied: 0,
            bytes_copied: 0,
        }
    }

    fn reserve_entry(&mut self) -> VibexResult<()> {
        if self.entries_copied >= self.max_entries {
            return Err(VibexError::validation(
                "file_copy_limit_exceeded",
                format!("copy exceeded maximum entry limit ({})", self.max_entries),
            ));
        }
        self.entries_copied += 1;
        Ok(())
    }

    fn remaining_bytes(&self) -> u64 {
        self.max_bytes.saturating_sub(self.bytes_copied)
    }

    fn record_bytes(&mut self, count: u64) -> VibexResult<()> {
        let next = self.bytes_copied.saturating_add(count);
        if next > self.max_bytes {
            return Err(VibexError::validation(
                "file_copy_limit_exceeded",
                format!(
                    "copy exceeded maximum byte limit ({} bytes)",
                    self.max_bytes
                ),
            ));
        }
        self.bytes_copied = next;
        Ok(())
    }
}

fn inspect_target_metadata(target: &Path) -> VibexResult<Option<fs::Metadata>> {
    match fs::symlink_metadata(target) {
        Ok(meta) => Ok(Some(meta)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(VibexError::storage(
            "file_metadata_failed",
            "failed to read file metadata",
        )
        .with_diagnostic("path", target.display().to_string())
        .with_diagnostic("error", err.to_string())),
    }
}

fn create_copy_temp(target: &Path) -> VibexResult<(PathBuf, File)> {
    let name = target
        .file_name()
        .and_then(|value| value.to_str())
        .filter(|value| !value.is_empty())
        .unwrap_or("copy");
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    for attempt in 0..16_u64 {
        let sequence = TEMP_FILE_SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let temporary = target.with_file_name(format!(
            ".{name}.vibex-copy-tmp-{}-{timestamp}-{sequence}-{attempt}",
            std::process::id()
        ));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(file) => return Ok((temporary, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(VibexError::storage(
                    "file_copy_failed",
                    "failed to create temporary file for copy",
                )
                .with_diagnostic("path", temporary.display().to_string())
                .with_diagnostic("error", error.to_string()));
            }
        }
    }
    Err(VibexError::conflict(
        "file_copy_temp_collision",
        "could not allocate a temporary file for copy",
    ))
}

fn copy_file(source: &Path, target: &Path, overwrite: bool) -> VibexResult<()> {
    let mut budget = CopyBudget::default_limits();
    copy_file_bounded(source, target, overwrite, &mut budget)
}

fn copy_file_bounded(
    source: &Path,
    target: &Path,
    overwrite: bool,
    budget: &mut CopyBudget,
) -> VibexResult<()> {
    if let Some(target_meta) = inspect_target_metadata(target)? {
        if !overwrite {
            return Err(VibexError::conflict(
                "file_copy_target_exists",
                "copy target already exists",
            ));
        }
        if !target_meta.file_type().is_symlink() && target_meta.is_dir() {
            return Err(VibexError::validation(
                "file_copy_target_is_directory",
                "cannot overwrite a directory with a file",
            ));
        }
    }

    let source_lstat = fs::symlink_metadata(source).map_err(|err| {
        VibexError::storage("file_metadata_failed", "failed to read file metadata")
            .with_diagnostic("path", source.display().to_string())
            .with_diagnostic("error", err.to_string())
    })?;
    if source_lstat.file_type().is_symlink() {
        return Err(VibexError::capability(
            "file_copy_symlink_unsupported",
            "copying symbolic links is not supported",
        ));
    }
    if !source_lstat.file_type().is_file() {
        return Err(VibexError::validation(
            "file_copy_special_file_unsupported",
            "copying special files is not supported",
        ));
    }

    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(unix_o_nofollow_flag());
    }
    let mut source_file = options.open(source).map_err(|err| {
        VibexError::storage("file_copy_failed", "failed to open source file for copy")
            .with_diagnostic("from", source.display().to_string())
            .with_diagnostic("error", err.to_string())
    })?;
    let source_fstat = source_file.metadata().map_err(|err| {
        VibexError::storage("file_metadata_failed", "failed to read file metadata")
            .with_diagnostic("path", source.display().to_string())
            .with_diagnostic("error", err.to_string())
    })?;
    if !source_fstat.file_type().is_file() {
        return Err(VibexError::validation(
            "file_copy_special_file_unsupported",
            "copying special files is not supported",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if (source_lstat.dev(), source_lstat.ino()) != (source_fstat.dev(), source_fstat.ino()) {
            return Err(VibexError::storage(
                "file_copy_failed",
                "source file changed while copying",
            )
            .with_diagnostic("from", source.display().to_string()));
        }
    }
    if source_fstat.len() > MAX_COPY_TOTAL_BYTES || source_fstat.len() > budget.remaining_bytes() {
        return Err(VibexError::validation(
            "file_copy_limit_exceeded",
            format!(
                "copy exceeded maximum byte limit ({} bytes)",
                budget.max_bytes
            ),
        ));
    }

    let (temp_path, mut temp_file) = create_copy_temp(target)?;
    let result = (|| -> VibexResult<()> {
        let mut buf = vec![0u8; FILE_READ_CHUNK_BYTES];
        let mut copied_this_file = 0u64;
        loop {
            let read_len = source_file.read(&mut buf).map_err(|err| {
                VibexError::storage("file_copy_failed", "failed to read source file during copy")
                    .with_diagnostic("from", source.display().to_string())
                    .with_diagnostic("error", err.to_string())
            })?;
            if read_len == 0 {
                break;
            }
            copied_this_file = copied_this_file.saturating_add(read_len as u64);
            if copied_this_file > MAX_COPY_TOTAL_BYTES {
                return Err(VibexError::validation(
                    "file_copy_limit_exceeded",
                    format!(
                        "copy exceeded maximum file size limit ({} bytes)",
                        MAX_COPY_TOTAL_BYTES
                    ),
                ));
            }
            budget.record_bytes(read_len as u64)?;
            temp_file.write_all(&buf[..read_len]).map_err(|err| {
                VibexError::storage("file_copy_failed", "failed to write copied file content")
                    .with_diagnostic("to", target.display().to_string())
                    .with_diagnostic("error", err.to_string())
            })?;
        }
        temp_file
            .set_permissions(source_fstat.permissions())
            .map_err(|err| {
                VibexError::storage("file_copy_failed", "failed to preserve file permissions")
                    .with_diagnostic("to", target.display().to_string())
                    .with_diagnostic("error", err.to_string())
            })?;
        drop(temp_file);

        if !overwrite && inspect_target_metadata(target)?.is_some() {
            return Err(VibexError::conflict(
                "file_copy_target_exists",
                "copy target already exists",
            ));
        }
        replace_file(&temp_path, target).map_err(|err| {
            VibexError::storage("file_copy_failed", "failed to copy file")
                .with_diagnostic("from", source.display().to_string())
                .with_diagnostic("to", target.display().to_string())
                .with_diagnostic("error", err.to_string())
        })?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    result
}

fn copy_directory_recursive(source: &Path, target: &Path, overwrite: bool) -> VibexResult<()> {
    let mut budget = CopyBudget::default_limits();
    copy_directory_recursive_bounded(source, target, overwrite, 0, &mut budget)
}

fn copy_directory_recursive_bounded(
    source: &Path,
    target: &Path,
    overwrite: bool,
    depth: usize,
    budget: &mut CopyBudget,
) -> VibexResult<()> {
    if depth > budget.max_depth {
        return Err(VibexError::validation(
            "file_copy_limit_exceeded",
            format!(
                "copy exceeded maximum recursion depth ({})",
                budget.max_depth
            ),
        ));
    }
    let source_meta = fs::symlink_metadata(source).map_err(|err| {
        VibexError::storage("file_metadata_failed", "failed to read file metadata")
            .with_diagnostic("path", source.display().to_string())
            .with_diagnostic("error", err.to_string())
    })?;
    if source_meta.file_type().is_symlink() {
        return Err(VibexError::capability(
            "file_copy_symlink_unsupported",
            "copying symbolic links is not supported",
        ));
    }
    if !source_meta.is_dir() {
        return Err(VibexError::validation(
            "file_copy_special_file_unsupported",
            "copying special files is not supported",
        ));
    }

    if let Some(target_meta) = inspect_target_metadata(target)? {
        if !overwrite {
            return Err(VibexError::conflict(
                "file_copy_target_exists",
                "copy target already exists",
            ));
        }
        if target_meta.file_type().is_symlink() {
            return Err(VibexError::capability(
                "file_copy_symlink_unsupported",
                "overwriting a symbolic link with a directory is not supported",
            ));
        }
        if !target_meta.is_dir() {
            return Err(VibexError::validation(
                "file_copy_target_is_file",
                "cannot overwrite a file with a directory",
            ));
        }
    } else {
        fs::create_dir(target).map_err(|err| {
            VibexError::storage(
                "file_copy_directory_failed",
                "failed to create copied directory",
            )
            .with_diagnostic("path", target.display().to_string())
            .with_diagnostic("error", err.to_string())
        })?;
    }

    for entry in fs::read_dir(source).map_err(|err| {
        VibexError::storage(
            "file_copy_directory_read_failed",
            "failed to read source directory",
        )
        .with_diagnostic("path", source.display().to_string())
        .with_diagnostic("error", err.to_string())
    })? {
        budget.reserve_entry()?;
        let entry = entry.map_err(|err| {
            VibexError::storage(
                "file_copy_directory_entry_failed",
                "failed to read source directory entry",
            )
            .with_diagnostic("error", err.to_string())
        })?;
        let source_child = entry.path();
        let target_child = target.join(entry.file_name());
        let metadata = fs::symlink_metadata(&source_child).map_err(|err| {
            VibexError::storage("file_metadata_failed", "failed to read file metadata")
                .with_diagnostic("path", source_child.display().to_string())
                .with_diagnostic("error", err.to_string())
        })?;
        if metadata.file_type().is_symlink() {
            return Err(VibexError::capability(
                "file_copy_symlink_unsupported",
                "copying symbolic links is not supported",
            ));
        }
        if metadata.is_dir() {
            copy_directory_recursive_bounded(
                &source_child,
                &target_child,
                overwrite,
                depth + 1,
                budget,
            )?;
        } else if metadata.is_file() {
            copy_file_bounded(&source_child, &target_child, overwrite, budget)?;
        } else {
            return Err(VibexError::validation(
                "file_copy_special_file_unsupported",
                "copying special files is not supported",
            ));
        }
    }
    Ok(())
}

/// Returns `true` when `path` is a Windows NTFS directory junction
/// (`IO_REPARSE_TAG_MOUNT_POINT`).
///
/// Rust's `FileType::is_symlink()` reports `true` for both symbolic links
/// (`IO_REPARSE_TAG_SYMLINK`) and directory junctions
/// (`IO_REPARSE_TAG_MOUNT_POINT`) because both set the name-surrogate reparse
/// bit. Distinguishing junctions lets the workspace expand and read them as
/// directories through their logical path while still fencing real symlinks.
#[cfg(target_os = "windows")]
fn is_windows_directory_junction(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt as _;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FindClose, FindFirstFileW,
        WIN32_FIND_DATAW,
    };

    const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
    const INVALID_HANDLE: *mut std::ffi::c_void = -1isize as *mut std::ffi::c_void;

    let raw = path.as_os_str().to_string_lossy();
    let trimmed = if raw.len() > 3 {
        raw.trim_end_matches(['\\', '/'])
    } else {
        raw.as_ref()
    };
    let wide: Vec<u16> = std::ffi::OsStr::new(trimmed)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: `WIN32_FIND_DATAW` is a plain Win32 C struct of integers/arrays.
    let mut data: WIN32_FIND_DATAW = unsafe { std::mem::zeroed() };
    // SAFETY: `wide` is NUL-terminated and `data` is valid for writes.
    let handle = unsafe { FindFirstFileW(wide.as_ptr(), &mut data) };
    if handle == INVALID_HANDLE {
        return false;
    }
    // SAFETY: `handle` is a valid search handle returned by `FindFirstFileW`.
    unsafe {
        FindClose(handle);
    }
    (data.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0
        && (data.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) != 0
        && data.dwReserved0 == IO_REPARSE_TAG_MOUNT_POINT
}

#[cfg(not(target_os = "windows"))]
fn is_windows_directory_junction(_path: &Path) -> bool {
    false
}

fn is_symbolic_link(path: &Path, file_type: fs::FileType) -> bool {
    file_type.is_symlink() && !is_windows_directory_junction(path)
}

fn kind_for_path(path: &Path) -> VibexResult<FileEntryKind> {
    let metadata = fs::symlink_metadata(path).map_err(|err| {
        VibexError::storage("file_metadata_failed", "failed to read file metadata")
            .with_diagnostic("path", path.display().to_string())
            .with_diagnostic("error", err.to_string())
    })?;
    Ok(kind_for_entry(path, metadata.file_type()))
}

fn kind_for_entry(path: &Path, ty: fs::FileType) -> FileEntryKind {
    // On Windows, `FileType::is_symlink()` is true for both symbolic links and
    // NTFS directory junctions (with `is_dir()` false for both). Check the
    // reparse tag so junctions remain expandable directories while true
    // symbolic links stay classified as `FileEntryKind::Symlink`.
    if ty.is_symlink() {
        if is_windows_directory_junction(path) {
            FileEntryKind::Directory
        } else {
            FileEntryKind::Symlink
        }
    } else if ty.is_dir() {
        FileEntryKind::Directory
    } else if ty.is_file() {
        FileEntryKind::File
    } else {
        FileEntryKind::Other
    }
}

fn preview_kind(path: &Path) -> FilePreviewKind {
    match path
        .extension()
        .and_then(|value| value.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("md" | "mdx" | "markdown") => FilePreviewKind::Markdown,
        Some(
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "ico" | "tif" | "tiff"
            | "avif" | "heic" | "heif",
        ) => FilePreviewKind::Image,
        _ => FilePreviewKind::Text,
    }
}

fn binary_preview_kind(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|value| value.to_str())
            .map(|value| value.to_ascii_lowercase())
            .as_deref(),
        Some(
            "aac"
                | "avi"
                | "doc"
                | "docx"
                | "flac"
                | "m4a"
                | "mkv"
                | "mov"
                | "mp3"
                | "mp4"
                | "ods"
                | "ogg"
                | "pdf"
                | "ppt"
                | "pptx"
                | "wav"
                | "webm"
                | "xls"
                | "xlsx"
        )
    )
}

fn language_for_path(path: &Path) -> Option<String> {
    let ext = path
        .extension()
        .and_then(|value| value.to_str())
        .map(str::to_ascii_lowercase);
    let language = match ext.as_deref()? {
        "rs" => "rust",
        "ts" | "mts" | "cts" => "typescript",
        "tsx" => "typescriptreact",
        "js" | "mjs" | "cjs" => "javascript",
        "jsx" => "javascriptreact",
        "json" | "jsonc" | "jsonl" => "json",
        "md" | "mdx" | "markdown" => "markdown",
        "toml" => "toml",
        "yaml" | "yml" => "yaml",
        "css" | "scss" => "css",
        "html" | "htm" | "xhtml" | "xml" => "html",
        "py" | "pyi" => "python",
        "go" => "go",
        "java" => "java",
        "kt" | "kts" => "kotlin",
        "sh" | "bash" | "zsh" => "shell",
        "c" | "h" => "c",
        "cc" | "cpp" | "cxx" | "hpp" | "hh" | "hxx" => "cpp",
        "cs" => "csharp",
        "diff" | "patch" => "diff",
        "lua" => "lua",
        "php" => "php",
        "rb" => "ruby",
        "sql" => "sql",
        "swift" => "swift",
        "zig" => "zig",
        _ => return None,
    };
    Some(language.to_string())
}

fn modified_at_ms(metadata: &fs::Metadata) -> Option<i64> {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as i64)
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_string()
}

fn content_search_snippet(
    line: &str,
    matched: std::ops::Range<usize>,
) -> (String, String, std::ops::Range<usize>) {
    let characters = line.chars().collect::<Vec<_>>();
    let match_start = line[..matched.start].chars().count();
    let match_end = match_start.saturating_add(line[matched].chars().count());
    let visible_match_len = match_end
        .saturating_sub(match_start)
        .min(MAX_SEARCH_SNIPPET_CHARS);
    let leading_capacity = MAX_SEARCH_SNIPPET_CHARS.saturating_sub(visible_match_len) / 2;
    let start = match_start
        .saturating_sub(leading_capacity)
        .min(characters.len().saturating_sub(MAX_SEARCH_SNIPPET_CHARS));
    let end = start
        .saturating_add(MAX_SEARCH_SNIPPET_CHARS)
        .min(characters.len());
    let visible_match_end = match_end.min(end);
    let snippet_match_start = characters[start..match_start]
        .iter()
        .map(|character| character.len_utf8())
        .sum::<usize>();
    let snippet_match_len = characters[match_start..visible_match_end]
        .iter()
        .map(|character| character.len_utf8())
        .sum::<usize>();
    let snippet_match_end = snippet_match_start.saturating_add(snippet_match_len);
    let snippet = characters[start..end].iter().collect();
    let matched_text = characters[match_start..visible_match_end].iter().collect();
    (
        snippet,
        matched_text,
        snippet_match_start..snippet_match_end,
    )
}

fn is_hidden_name(name: &str) -> bool {
    name.starts_with('.')
}

fn path_to_slash(path: &Path) -> String {
    path.components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileSmokeResult {
    pub workspace_root: PathBuf,
    pub listed_entries: usize,
    pub read_path: String,
    pub search_hits: usize,
    #[serde(rename = "timestampMs")]
    pub timestamp_ms: i64,
}

pub fn run_files_smoke(root: impl AsRef<Path>) -> VibexResult<FileSmokeResult> {
    let root = root.as_ref();
    fs::create_dir_all(root).map_err(|err| {
        VibexError::storage(
            "files_smoke_root_failed",
            "failed to create files smoke root",
        )
        .with_diagnostic("path", root.display().to_string())
        .with_diagnostic("error", err.to_string())
    })?;
    let workspace_id = WorkspaceId::new();
    let service = WorkspaceFileService::new(root, workspace_id.clone())?;
    let marker_path = "vibex-files-smoke.txt";
    let content = format!("vibex files smoke {}", unix_timestamp_ms());
    let written = service.write_file(&FileWriteRequest {
        workspace_id: workspace_id.clone(),
        path: marker_path.to_string(),
        content: content.clone(),
        create_if_missing: true,
        expected_revision: None,
        encoding: None,
        line_ending: None,
    })?;
    let entries = service.list_tree(&FileTreeRequest {
        workspace_id: workspace_id.clone(),
        path: None,
        max_depth: Some(1),
        include_hidden: false,
    })?;
    let read = service.read_file(&FileReadRequest {
        workspace_id: workspace_id.clone(),
        path: marker_path.to_string(),
        max_bytes: None,
        encoding_override: None,
    })?;
    if read.content.as_deref() != Some(content.as_str()) {
        return Err(VibexError::storage(
            "files_smoke_mismatch",
            "file smoke content did not round-trip",
        ));
    }
    let hits = service.search(&FileSearchRequest {
        workspace_id,
        query: "vibex-files-smoke".to_string(),
        include_content: false,
        case_sensitive: false,
        whole_word: false,
        regex: false,
        include_ignored: false,
        path_prefix: None,
        include_globs: Vec::new(),
        exclude_globs: Vec::new(),
        fuzzy: false,
        limit: Some(10),
    })?;
    Ok(FileSmokeResult {
        workspace_root: root.to_path_buf(),
        listed_entries: entries.len(),
        read_path: written.path,
        search_hits: hits.len(),
        timestamp_ms: unix_timestamp_ms(),
    })
}

fn move_entry_to_host_trash(workspace_root: &Path, entry: &Path) -> VibexResult<()> {
    let Some(name) = entry.file_name().and_then(|n| n.to_str()) else {
        return Err(VibexError::validation(
            "file_trash_invalid_name",
            "cannot move root or unnamed entry to trash",
        ));
    };
    let stamp = unix_timestamp_ms();
    #[cfg(not(unix))]
    let candidate_dirs = vec![workspace_root.join(".vibex-trash")];
    #[cfg(unix)]
    let candidate_dirs = {
        let mut dirs = Vec::new();
        #[cfg(target_os = "macos")]
        if let Some(home) = std::env::var_os("HOME") {
            dirs.push(PathBuf::from(home).join(".Trash"));
        }
        #[cfg(not(target_os = "macos"))]
        {
            if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
                dirs.push(PathBuf::from(xdg).join("Trash").join("files"));
            } else if let Some(home) = std::env::var_os("HOME") {
                dirs.push(
                    PathBuf::from(home)
                        .join(".local")
                        .join("share")
                        .join("Trash")
                        .join("files"),
                );
            }
        }
        dirs.push(workspace_root.join(".vibex-trash"));
        dirs
    };

    let mut last_err = None;
    for trash_dir in candidate_dirs {
        if fs::create_dir_all(&trash_dir).is_err() {
            continue;
        }
        let mut dst = trash_dir.join(name);
        if dst.exists() {
            dst = trash_dir.join(format!("{stamp}-{name}"));
        }
        match fs::rename(entry, &dst) {
            Ok(()) => return Ok(()),
            Err(err) => last_err = Some(err),
        }
    }
    Err(VibexError::storage(
        "file_trash_failed",
        format!(
            "failed to move path to trash: {}",
            last_err
                .map(|e| e.to_string())
                .unwrap_or_else(|| "no writable trash directory".to_string())
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn search_req(
        workspace_id: WorkspaceId,
        query: &str,
        include_content: bool,
        limit: Option<u32>,
    ) -> FileSearchRequest {
        FileSearchRequest {
            workspace_id,
            query: query.to_string(),
            include_content,
            case_sensitive: false,
            whole_word: false,
            regex: false,
            include_ignored: false,
            path_prefix: None,
            include_globs: Vec::new(),
            exclude_globs: Vec::new(),
            fuzzy: false,
            limit,
        }
    }

    #[test]
    fn rejects_path_traversal() {
        let root = temp_root("traversal");
        fs::create_dir_all(&root).unwrap();
        let service = WorkspaceFileService::new(&root, WorkspaceId::new()).unwrap();
        let err = service.resolve_existing("../outside").unwrap_err();
        assert_eq!(err.code, "path_traversal_rejected");
        cleanup(root);
    }

    #[test]
    fn reads_writes_and_searches_text() {
        let root = temp_root("roundtrip");
        fs::create_dir_all(&root).unwrap();
        let workspace_id = WorkspaceId::new();
        let service = WorkspaceFileService::new(&root, workspace_id.clone()).unwrap();
        service
            .write_file(&FileWriteRequest {
                workspace_id: workspace_id.clone(),
                path: "src/main.rs".to_string(),
                content: "fn main() {}\n".to_string(),
                create_if_missing: true,
                expected_revision: None,
                encoding: None,
                line_ending: None,
            })
            .unwrap_err();
        fs::create_dir_all(root.join("src")).unwrap();
        service
            .write_file(&FileWriteRequest {
                workspace_id: workspace_id.clone(),
                path: "src/main.rs".to_string(),
                content: "fn main() {}\n".to_string(),
                create_if_missing: true,
                expected_revision: None,
                encoding: None,
                line_ending: None,
            })
            .unwrap();
        let read = service
            .read_file(&FileReadRequest {
                workspace_id: workspace_id.clone(),
                path: "src/main.rs".to_string(),
                max_bytes: None,
                encoding_override: None,
            })
            .unwrap();
        assert_eq!(read.language.as_deref(), Some("rust"));
        assert_eq!(read.content.as_deref(), Some("fn main() {}\n"));
        service
            .write_file(&FileWriteRequest {
                workspace_id: workspace_id.clone(),
                path: "src/App.tsx".to_string(),
                content: "export function App() { return <main />; }\n".to_string(),
                create_if_missing: true,
                expected_revision: None,
                encoding: None,
                line_ending: None,
            })
            .unwrap();
        let tsx = service
            .read_file(&FileReadRequest {
                workspace_id: workspace_id.clone(),
                path: "src/App.tsx".to_string(),
                max_bytes: None,
                encoding_override: None,
            })
            .unwrap();
        assert_eq!(tsx.language.as_deref(), Some("typescriptreact"));
        let hits = service
            .search(&search_req(workspace_id, "main.rs", false, Some(10)))
            .unwrap();
        assert_eq!(hits.len(), 1);
        cleanup(root);
    }

    #[test]
    fn content_search_returns_each_matching_line_within_the_global_limit() {
        let root = temp_root("content-search-lines");
        fs::create_dir_all(&root).unwrap();
        fs::write(
            root.join("notes.txt"),
            "first needle\nsecond NEEDLE\nthird needle\n",
        )
        .unwrap();
        let workspace_id = WorkspaceId::new();
        let service = WorkspaceFileService::new(&root, workspace_id.clone()).unwrap();

        let hits = service
            .search(&search_req(workspace_id, "needle", true, Some(2)))
            .unwrap();

        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].line, Some(1));
        assert_eq!(hits[0].snippet.as_deref(), Some("first needle"));
        assert_eq!(hits[0].matched_text.as_deref(), Some("needle"));
        assert_eq!(hits[0].match_start, Some(6));
        assert_eq!(hits[0].match_end, Some(12));
        assert_eq!(hits[0].snippet_match_start, Some(6));
        assert_eq!(hits[0].snippet_match_end, Some(12));
        assert_exact_snippet_match(&hits[0]);
        assert_eq!(hits[1].line, Some(2));
        assert_eq!(hits[1].snippet.as_deref(), Some("second NEEDLE"));
        assert_exact_snippet_match(&hits[1]);
        cleanup(root);
    }

    #[test]
    fn content_search_snippet_reports_utf8_byte_offsets_after_truncation() {
        let line = format!("{}needle{}", "界".repeat(200), "尾".repeat(200));
        let matched_start = line.find("needle").unwrap();
        let (snippet, matched_text, snippet_match) =
            content_search_snippet(&line, matched_start..matched_start + "needle".len());

        assert_eq!(snippet.chars().count(), MAX_SEARCH_SNIPPET_CHARS);
        assert_eq!(matched_text, "needle");
        assert!(snippet.is_char_boundary(snippet_match.start));
        assert!(snippet.is_char_boundary(snippet_match.end));
        assert_eq!(&snippet[snippet_match], "needle");
    }

    #[test]
    fn name_search_includes_directories() {
        let root = temp_root("search-options");
        fs::create_dir_all(root.join("Needle Folder")).unwrap();
        let workspace_id = WorkspaceId::new();
        let service = WorkspaceFileService::new(&root, workspace_id.clone()).unwrap();

        let names = service
            .search(&search_req(workspace_id, "needle folder", false, Some(10)))
            .unwrap();
        assert_eq!(names.len(), 1);
        assert_eq!(names[0].kind, FileEntryKind::Directory);
        cleanup(root);
    }

    #[test]
    fn content_search_options_filter_results_and_report_the_exact_match() {
        let root = temp_root("content-search-options");
        fs::create_dir_all(&root).unwrap();
        fs::write(
            root.join("notes.txt"),
            "Needle needle exact\nneedlework\nneedle exact\nNEEDLE42\nneedle42\n",
        )
        .unwrap();
        let workspace_id = WorkspaceId::new();
        let service = WorkspaceFileService::new(&root, workspace_id.clone()).unwrap();

        let mut req = search_req(workspace_id.clone(), "needle", true, Some(10));
        req.case_sensitive = true;
        let case_sensitive = service.search(&req).unwrap();
        assert_eq!(
            case_sensitive
                .iter()
                .filter_map(|result| result.line)
                .collect::<Vec<_>>(),
            [1, 2, 3, 5]
        );
        assert_eq!(case_sensitive[0].match_start, Some(7));
        assert_eq!(case_sensitive[0].snippet_match_start, Some(7));
        for result in &case_sensitive {
            assert_eq!(result.matched_text.as_deref(), Some("needle"));
            assert_exact_snippet_match(result);
        }

        let mut req = search_req(workspace_id.clone(), "needle", true, Some(10));
        req.case_sensitive = true;
        req.whole_word = true;
        let whole_word = service.search(&req).unwrap();
        assert_eq!(
            whole_word
                .iter()
                .filter_map(|result| result.line)
                .collect::<Vec<_>>(),
            [1, 3]
        );
        for result in &whole_word {
            assert_eq!(result.matched_text.as_deref(), Some("needle"));
            assert_exact_snippet_match(result);
        }

        let mut req = search_req(workspace_id.clone(), r"^needle\d+$", true, Some(10));
        req.case_sensitive = true;
        req.regex = true;
        let regex = service.search(&req).unwrap();
        assert_eq!(regex.len(), 1);
        assert_eq!(regex[0].line, Some(5));
        assert_eq!(regex[0].matched_text.as_deref(), Some("needle42"));
        assert_exact_snippet_match(&regex[0]);

        let mut req = search_req(workspace_id, "[", true, Some(10));
        req.regex = true;
        let error = service.search(&req).unwrap_err();
        assert_eq!(error.code, "file_search_invalid_regex");
        cleanup(root);
    }

    #[test]
    fn search_respects_gitignore_by_default_and_allows_opt_in_while_skipping_git_metadata() {
        let root = temp_root("search-ignored-hidden");
        fs::create_dir_all(root.join("ignored")).unwrap();
        fs::create_dir_all(root.join(".hidden")).unwrap();
        fs::create_dir_all(root.join(".git").join("objects")).unwrap();
        fs::write(root.join(".gitignore"), "ignored/\n").unwrap();
        fs::write(root.join("ignored").join("secret.txt"), "search needle\n").unwrap();
        fs::write(root.join(".hidden").join("secret.txt"), "search needle\n").unwrap();
        fs::write(
            root.join(".git").join("objects").join("secret.txt"),
            "search needle\n",
        )
        .unwrap();
        let workspace_id = WorkspaceId::new();
        let service = WorkspaceFileService::new(&root, workspace_id.clone()).unwrap();

        let default_paths = service
            .search(&search_req(workspace_id.clone(), "secret", false, Some(10)))
            .unwrap()
            .into_iter()
            .map(|result| result.path)
            .collect::<BTreeSet<_>>();
        assert_eq!(
            default_paths,
            BTreeSet::from([".hidden/secret.txt".to_string()])
        );

        let mut req_all = search_req(workspace_id.clone(), "secret", false, Some(10));
        req_all.include_ignored = true;
        let all_name_paths = service
            .search(&req_all)
            .unwrap()
            .into_iter()
            .map(|result| result.path)
            .collect::<BTreeSet<_>>();
        assert_eq!(
            all_name_paths,
            BTreeSet::from([
                ".hidden/secret.txt".to_string(),
                "ignored/secret.txt".to_string(),
            ])
        );

        let mut content_req = search_req(workspace_id, "needle", true, Some(10));
        content_req.include_ignored = true;
        let content_paths = service
            .search(&content_req)
            .unwrap()
            .into_iter()
            .map(|result| result.path)
            .collect::<BTreeSet<_>>();
        assert_eq!(content_paths, all_name_paths);
        cleanup(root);
    }

    #[cfg(unix)]
    #[test]
    fn content_search_skips_dangling_symlinks_without_failing() {
        use std::os::unix::fs::symlink;

        let root = temp_root("search-dangling-symlink");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("notes.txt"), "search needle\n").unwrap();
        symlink("missing.txt", root.join("broken-link.txt")).unwrap();
        let workspace_id = WorkspaceId::new();
        let service = WorkspaceFileService::new(&root, workspace_id.clone()).unwrap();

        let hits = service
            .search(&search_req(workspace_id, "needle", true, Some(10)))
            .unwrap();

        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path, "notes.txt");
        cleanup(root);
    }

    #[cfg(unix)]
    #[test]
    fn search_skips_unreadable_subdirectories_and_balances_nested_ignores() {
        use std::os::unix::fs::PermissionsExt as _;

        let root = temp_root("search-unreadable-subdir");
        let locked_dir = root.join("a_locked");
        let exec_only_dir = root.join("b_exec_only");
        let sibling_dir = root.join("c_sibling");
        fs::create_dir_all(&locked_dir).unwrap();
        fs::create_dir_all(&exec_only_dir).unwrap();
        fs::create_dir_all(&sibling_dir).unwrap();

        fs::write(locked_dir.join("hidden.txt"), "search needle\n").unwrap();
        // Execute-only dir allows stat/read of `.gitignore` while `read_dir` fails
        // with PermissionDenied, proving `nested_ignores` pops on early return.
        fs::write(exec_only_dir.join(".gitignore"), "*.txt\n").unwrap();
        fs::write(exec_only_dir.join("ignored.txt"), "search needle\n").unwrap();
        fs::write(sibling_dir.join("visible.txt"), "search needle\n").unwrap();
        let locked_file = sibling_dir.join("unreadable.txt");
        fs::write(&locked_file, "search needle\n").unwrap();

        fs::set_permissions(&locked_dir, fs::Permissions::from_mode(0o000)).unwrap();
        fs::set_permissions(&exec_only_dir, fs::Permissions::from_mode(0o111)).unwrap();
        fs::set_permissions(&locked_file, fs::Permissions::from_mode(0o000)).unwrap();

        struct RestorePermissions(Vec<(PathBuf, u32)>, PathBuf);
        impl Drop for RestorePermissions {
            fn drop(&mut self) {
                for (path, mode) in &self.0 {
                    let _ = fs::set_permissions(path, fs::Permissions::from_mode(*mode));
                }
                let _ = fs::remove_dir_all(&self.1);
            }
        }
        let _restore = RestorePermissions(
            vec![
                (locked_dir.clone(), 0o755),
                (exec_only_dir.clone(), 0o755),
                (locked_file.clone(), 0o644),
            ],
            root.clone(),
        );

        let workspace_id = WorkspaceId::new();
        let service = WorkspaceFileService::new(&root, workspace_id.clone()).unwrap();

        let name_hits = service
            .search(&search_req(
                workspace_id.clone(),
                "visible",
                false,
                Some(10),
            ))
            .unwrap();
        assert_eq!(name_hits.len(), 1);
        assert_eq!(name_hits[0].path, "c_sibling/visible.txt");

        let content_hits = service
            .search(&search_req(workspace_id.clone(), "needle", true, Some(10)))
            .unwrap();
        assert_eq!(content_hits.len(), 1);
        assert_eq!(content_hits[0].path, "c_sibling/visible.txt");

        // Direct `search_dir` on unreadable/missing subdirectories keeps `nested_ignores` balanced.
        let matcher =
            FileSearchMatcher::new(&search_req(workspace_id, "needle", true, Some(10))).unwrap();
        let mut nested_ignores = Vec::new();
        let mut results = Vec::new();
        service
            .search_dir(
                &exec_only_dir,
                &matcher,
                true,
                false,
                false,
                10,
                1,
                &mut nested_ignores,
                &mut results,
            )
            .unwrap();
        assert!(
            nested_ignores.is_empty(),
            "nested_ignores must be balanced after unreadable subdir early return"
        );

        let missing_dir = root.join("disappeared_subdir");
        service
            .search_dir(
                &missing_dir,
                &matcher,
                true,
                false,
                false,
                10,
                1,
                &mut nested_ignores,
                &mut results,
            )
            .unwrap();
        assert!(nested_ignores.is_empty());
    }

    #[test]
    fn search_enforces_max_recursion_depth() {
        let root = temp_root("search-max-depth");
        fs::create_dir_all(&root).unwrap();

        let mut current = root.clone();
        let mut shallow_dir = root.clone();
        for level in 0..(MAX_SEARCH_DEPTH + 4) {
            current = current.join(format!("d{level}"));
            fs::create_dir(&current).unwrap();
            if level == 4 {
                shallow_dir = current.clone();
            }
        }
        fs::write(shallow_dir.join("shallow_needle.txt"), "depth needle\n").unwrap();
        fs::write(current.join("deep_needle.txt"), "depth needle\n").unwrap();

        let workspace_id = WorkspaceId::new();
        let service = WorkspaceFileService::new(&root, workspace_id.clone()).unwrap();

        let name_hits = service
            .search(&search_req(workspace_id.clone(), "needle", false, Some(20)))
            .unwrap();
        assert!(
            name_hits.iter().any(|hit| hit.name == "shallow_needle.txt"),
            "shallow file within MAX_SEARCH_DEPTH must be found"
        );
        assert!(
            name_hits.iter().all(|hit| hit.name != "deep_needle.txt"),
            "file beyond MAX_SEARCH_DEPTH must not be traversed"
        );

        let content_hits = service
            .search(&search_req(workspace_id, "depth needle", true, Some(20)))
            .unwrap();
        assert_eq!(content_hits.len(), 1);
        assert_eq!(content_hits[0].name, "shallow_needle.txt");

        cleanup(root);
    }

    #[test]
    fn preserves_utf8_bom_and_crlf_and_rejects_a_stale_revision() {
        let root = temp_root("revision-crlf-bom");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("notes.txt"), b"\xef\xbb\xbfone\r\ntwo\r\n").unwrap();
        let workspace_id = WorkspaceId::new();
        let service = WorkspaceFileService::new(&root, workspace_id.clone()).unwrap();
        let first = service
            .read_file(&FileReadRequest {
                workspace_id: workspace_id.clone(),
                path: "notes.txt".into(),
                max_bytes: None,
                encoding_override: None,
            })
            .unwrap();
        assert_eq!(first.encoding, FileEncoding::Utf8Bom);
        assert_eq!(first.line_ending, FileLineEnding::Crlf);

        fs::write(root.join("notes.txt"), b"external\r\n").unwrap();
        let error = service
            .write_file(&FileWriteRequest {
                workspace_id: workspace_id.clone(),
                path: "notes.txt".into(),
                content: "local\n".into(),
                create_if_missing: false,
                expected_revision: Some(first.content_revision),
                encoding: Some(FileEncoding::Utf8Bom),
                line_ending: Some(FileLineEnding::Crlf),
            })
            .unwrap_err();
        assert_eq!(error.code, "file_external_revision_changed");

        let external = service
            .read_file(&FileReadRequest {
                workspace_id: workspace_id.clone(),
                path: "notes.txt".into(),
                max_bytes: None,
                encoding_override: None,
            })
            .unwrap();
        let saved = service
            .write_file(&FileWriteRequest {
                workspace_id,
                path: "notes.txt".into(),
                content: "local\nnext\n".into(),
                create_if_missing: false,
                expected_revision: Some(external.content_revision),
                encoding: Some(FileEncoding::Utf8Bom),
                line_ending: Some(FileLineEnding::Crlf),
            })
            .unwrap();
        assert_eq!(saved.encoding, FileEncoding::Utf8Bom);
        assert_eq!(saved.line_ending, FileLineEnding::Crlf);
        assert_eq!(
            fs::read(root.join("notes.txt")).unwrap(),
            b"\xef\xbb\xbflocal\r\nnext\r\n"
        );
        cleanup(root);
    }

    #[test]
    fn duplicate_mutation_claim_is_rejected_at_the_service_boundary() {
        let root = temp_root("mutation-claim");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("a.txt"), "one\n").unwrap();
        let workspace_id = WorkspaceId::new();
        let service = WorkspaceFileService::new(&root, workspace_id.clone()).unwrap();
        let _claim = FileMutationGuard::claim([service.root().to_path_buf()]).unwrap();
        let error = service
            .write_file(&FileWriteRequest {
                workspace_id,
                path: "a.txt".into(),
                content: "two\n".into(),
                create_if_missing: false,
                expected_revision: None,
                encoding: None,
                line_ending: None,
            })
            .unwrap_err();
        assert_eq!(error.code, "file_mutation_in_progress");
        cleanup(root);
    }

    #[cfg(unix)]
    #[test]
    fn atomic_save_preserves_executable_permissions() {
        use std::os::unix::fs::PermissionsExt as _;

        let root = temp_root("atomic-permissions");
        fs::create_dir_all(&root).unwrap();
        let path = root.join("script.sh");
        fs::write(&path, "#!/bin/sh\necho old\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        let workspace_id = WorkspaceId::new();
        let service = WorkspaceFileService::new(&root, workspace_id.clone()).unwrap();
        let read = service
            .read_file(&FileReadRequest {
                workspace_id: workspace_id.clone(),
                path: "script.sh".into(),
                max_bytes: None,
                encoding_override: None,
            })
            .unwrap();
        service
            .write_file(&FileWriteRequest {
                workspace_id,
                path: "script.sh".into(),
                content: "#!/bin/sh\necho new\n".into(),
                create_if_missing: false,
                expected_revision: Some(read.content_revision),
                encoding: Some(FileEncoding::Utf8),
                line_ending: Some(FileLineEnding::Lf),
            })
            .unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o755
        );
        cleanup(root);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_writes_and_copies_are_rejected_without_touching_the_target() {
        use std::os::unix::fs::symlink;

        let root = temp_root("symlink-mutation");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("target.txt"), "target\n").unwrap();
        symlink("target.txt", root.join("link.txt")).unwrap();
        let workspace_id = WorkspaceId::new();
        let service = WorkspaceFileService::new(&root, workspace_id.clone()).unwrap();
        let write_error = service
            .write_file(&FileWriteRequest {
                workspace_id: workspace_id.clone(),
                path: "link.txt".into(),
                content: "replacement\n".into(),
                create_if_missing: false,
                expected_revision: None,
                encoding: None,
                line_ending: None,
            })
            .unwrap_err();
        assert_eq!(write_error.code, "file_write_symlink_rejected");
        let copy_error = service
            .copy_path(&FileMutationRequest {
                workspace_id,
                path: "link.txt".into(),
                new_path: Some("copy.txt".into()),
                recursive: false,
                overwrite: false,
            })
            .unwrap_err();
        assert_eq!(copy_error.code, "file_copy_symlink_unsupported");
        assert_eq!(
            fs::read_to_string(root.join("target.txt")).unwrap(),
            "target\n"
        );
        cleanup(root);
    }

    #[cfg(unix)]
    #[test]
    fn symbolic_links_that_escape_the_workspace_are_still_rejected() {
        use std::os::unix::fs::symlink;

        let root = temp_root("symlink-escape");
        let outside = temp_root("symlink-escape-target");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("secret.txt"), "outside\n").unwrap();
        symlink(&outside, root.join("escape")).unwrap();
        symlink(outside.join("secret.txt"), root.join("secret-link.txt")).unwrap();
        let workspace_id = WorkspaceId::new();
        let service = WorkspaceFileService::new(&root, workspace_id.clone()).unwrap();

        let read_error = service
            .read_file(&FileReadRequest {
                workspace_id: workspace_id.clone(),
                path: "escape/secret.txt".into(),
                max_bytes: None,
                encoding_override: None,
            })
            .unwrap_err();
        assert_eq!(read_error.code, "file_path_outside_workspace");

        let tree_error = service
            .list_tree(&FileTreeRequest {
                workspace_id: workspace_id.clone(),
                path: Some("escape".into()),
                max_depth: Some(1),
                include_hidden: false,
            })
            .unwrap_err();
        assert_eq!(tree_error.code, "file_path_outside_workspace");

        let link_error = service
            .read_file(&FileReadRequest {
                workspace_id,
                path: "secret-link.txt".into(),
                max_bytes: None,
                encoding_override: None,
            })
            .unwrap_err();
        assert_eq!(link_error.code, "file_path_outside_workspace");

        fs::remove_file(root.join("secret-link.txt")).unwrap();
        fs::remove_file(root.join("escape")).unwrap();
        cleanup(root);
        cleanup(outside);
    }

    #[cfg(windows)]
    #[test]
    fn follows_in_workspace_directory_junctions() {
        use std::process::Command;

        let root = temp_root("junction-workspace");
        let target = temp_root("junction-target");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(target.join("nested")).unwrap();
        fs::write(
            target.join("nested").join("hello.txt"),
            "from the junction target\n",
        )
        .unwrap();
        let junction = root.join("shared");
        let status = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junction)
            .arg(&target)
            .status()
            .unwrap();
        assert!(status.success(), "mklink /J did not create the junction");

        let canonical_root = root.canonicalize().unwrap();
        let workspace_id = WorkspaceId::new();
        let service = WorkspaceFileService::new(&root, workspace_id.clone()).unwrap();

        let entries = service
            .list_tree(&FileTreeRequest {
                workspace_id: workspace_id.clone(),
                path: None,
                max_depth: Some(2),
                include_hidden: false,
            })
            .unwrap();
        assert_eq!(
            entry_by_path(&entries, "shared").kind,
            FileEntryKind::Directory
        );
        entry_by_path(&entries, "shared/nested/hello.txt");

        let nested = service
            .list_tree(&FileTreeRequest {
                workspace_id: workspace_id.clone(),
                path: Some("shared/nested".into()),
                max_depth: Some(1),
                include_hidden: false,
            })
            .unwrap();
        assert!(
            nested
                .iter()
                .any(|entry| entry.path == "shared/nested/hello.txt")
        );

        let read = service
            .read_file(&FileReadRequest {
                workspace_id: workspace_id.clone(),
                path: "shared/nested/hello.txt".into(),
                max_bytes: None,
                encoding_override: None,
            })
            .unwrap();
        assert_eq!(read.path, "shared/nested/hello.txt");
        assert_eq!(read.content.as_deref(), Some("from the junction target\n"));

        let written = service
            .write_file(&FileWriteRequest {
                workspace_id: workspace_id.clone(),
                path: "shared/nested/hello.txt".into(),
                content: "edited through the junction\n".into(),
                create_if_missing: false,
                expected_revision: Some(read.content_revision),
                encoding: None,
                line_ending: None,
            })
            .unwrap();
        assert_eq!(written.path, "shared/nested/hello.txt");
        assert_eq!(
            fs::read_to_string(target.join("nested").join("hello.txt")).unwrap(),
            "edited through the junction\n"
        );

        let resolved = service
            .resolve_existing_path(&workspace_id, "shared")
            .unwrap();
        assert_eq!(resolved, canonical_root.join("shared"));

        fs::remove_dir(&junction).unwrap();
        cleanup(root);
        cleanup(target);
    }

    #[test]
    fn creates_directories_and_copies_paths() {
        let root = temp_root("create-copy");
        fs::create_dir_all(&root).unwrap();
        let workspace_id = WorkspaceId::new();
        let service = WorkspaceFileService::new(&root, workspace_id.clone()).unwrap();

        let directory = service
            .create_directory(&FileMutationRequest {
                workspace_id: workspace_id.clone(),
                path: "docs".to_string(),
                new_path: None,
                recursive: false,
                overwrite: false,
            })
            .unwrap();
        assert_eq!(directory.kind, FileEntryKind::Directory);
        assert_eq!(directory.path, "docs");

        service
            .write_file(&FileWriteRequest {
                workspace_id: workspace_id.clone(),
                path: "docs/readme.md".to_string(),
                content: "# Docs\n".to_string(),
                create_if_missing: true,
                expected_revision: None,
                encoding: None,
                line_ending: None,
            })
            .unwrap();
        let copied = service
            .copy_path(&FileMutationRequest {
                workspace_id: workspace_id.clone(),
                path: "docs/readme.md".to_string(),
                new_path: Some("docs/copy.md".to_string()),
                recursive: false,
                overwrite: false,
            })
            .unwrap();
        assert_eq!(copied.path, "docs/copy.md");
        assert_eq!(
            fs::read_to_string(root.join("docs").join("copy.md")).unwrap(),
            "# Docs\n"
        );

        let copied_dir = service
            .copy_path(&FileMutationRequest {
                workspace_id,
                path: "docs".to_string(),
                new_path: Some("docs-copy".to_string()),
                recursive: true,
                overwrite: false,
            })
            .unwrap();
        assert_eq!(copied_dir.kind, FileEntryKind::Directory);
        assert!(root.join("docs-copy").join("readme.md").is_file());
        cleanup(root);
    }

    #[test]
    fn rejects_copying_directory_into_itself() {
        let root = temp_root("copy-self");
        fs::create_dir_all(root.join("docs")).unwrap();
        let workspace_id = WorkspaceId::new();
        let service = WorkspaceFileService::new(&root, workspace_id.clone()).unwrap();

        let err = service
            .copy_path(&FileMutationRequest {
                workspace_id,
                path: "docs".to_string(),
                new_path: Some("docs/nested".to_string()),
                recursive: true,
                overwrite: false,
            })
            .unwrap_err();
        assert_eq!(err.code, "file_copy_target_inside_source");
        cleanup(root);
    }

    #[test]
    fn marks_gitignored_files_and_directories() {
        let root = temp_root("gitignored");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("target")).unwrap();
        fs::write(root.join(".gitignore"), "target/\n*.log\n").unwrap();
        fs::write(root.join("src").join("main.rs"), "fn main() {}\n").unwrap();
        fs::write(root.join("target").join("build.log"), "ignored\n").unwrap();
        fs::write(root.join("debug.log"), "ignored\n").unwrap();

        let workspace_id = WorkspaceId::new();
        let service = WorkspaceFileService::new(&root, workspace_id.clone()).unwrap();
        let entries = service
            .list_tree(&FileTreeRequest {
                workspace_id,
                path: None,
                max_depth: Some(2),
                include_hidden: false,
            })
            .unwrap();

        assert!(!entry_by_path(&entries, "src").ignored);
        assert!(!entry_by_path(&entries, "src/main.rs").ignored);
        assert!(entry_by_path(&entries, "target").ignored);
        assert!(entry_by_path(&entries, "target/build.log").ignored);
        assert!(entry_by_path(&entries, "debug.log").ignored);
        cleanup(root);
    }

    #[test]
    fn hides_git_directories_from_tree() {
        let root = temp_root("hide-git");
        fs::create_dir_all(root.join(".git").join("objects")).unwrap();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join(".git").join("HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::write(root.join("src").join("main.rs"), "fn main() {}\n").unwrap();

        let workspace_id = WorkspaceId::new();
        let service = WorkspaceFileService::new(&root, workspace_id.clone()).unwrap();
        let entries = service
            .list_tree(&FileTreeRequest {
                workspace_id,
                path: None,
                max_depth: Some(2),
                include_hidden: true,
            })
            .unwrap();

        assert!(entries.iter().all(|entry| {
            !Path::new(&entry.path)
                .components()
                .any(|component| component.as_os_str() == ".git")
        }));
        assert!(entries.iter().any(|entry| entry.path == "src/main.rs"));
        cleanup(root);
    }

    #[test]
    fn prioritizes_normal_directory_children_before_large_ignored_subtree() {
        let root = temp_root("ignored-subtree-budget");
        let ignored_dir = root.join("node_modules");
        let source_dir = root.join("src");
        fs::create_dir_all(&ignored_dir).unwrap();
        fs::create_dir_all(&source_dir).unwrap();
        fs::write(root.join(".gitignore"), "node_modules/\n").unwrap();
        fs::write(source_dir.join("main.rs"), "fn main() {}\n").unwrap();
        for index in 0..(MAX_TREE_ENTRIES + 16) {
            fs::write(ignored_dir.join(format!("package-{index:04}.json")), "{}\n").unwrap();
        }

        let workspace_id = WorkspaceId::new();
        let service = WorkspaceFileService::new(&root, workspace_id.clone()).unwrap();
        let entries = service
            .list_tree(&FileTreeRequest {
                workspace_id,
                path: None,
                max_depth: Some(2),
                include_hidden: true,
            })
            .unwrap();

        assert!(entry_by_path(&entries, "node_modules").ignored);
        assert!(!entry_by_path(&entries, "src").ignored);
        assert!(!entry_by_path(&entries, "src/main.rs").ignored);
        cleanup(root);
    }

    #[test]
    fn keeps_root_siblings_when_large_child_directory_hits_entry_limit() {
        let root = temp_root("root-siblings");
        let large_dir = root.join("aaa-large");
        fs::create_dir_all(&large_dir).unwrap();
        fs::write(root.join("zzz-root.txt"), "root\n").unwrap();
        for index in 0..(MAX_TREE_ENTRIES + 16) {
            fs::write(large_dir.join(format!("entry-{index:04}.txt")), "nested\n").unwrap();
        }

        let workspace_id = WorkspaceId::new();
        let service = WorkspaceFileService::new(&root, workspace_id.clone()).unwrap();
        let entries = service
            .list_tree(&FileTreeRequest {
                workspace_id,
                path: None,
                max_depth: Some(2),
                include_hidden: true,
            })
            .unwrap();

        assert!(entries.len() <= MAX_TREE_ENTRIES);
        assert!(entries.iter().any(|entry| entry.path == "aaa-large"));
        assert!(entries.iter().any(|entry| entry.path == "zzz-root.txt"));
        cleanup(root);
    }

    #[test]
    fn lists_directory_subtree_when_root_scan_budget_was_exhausted() {
        let root = temp_root("subtree-budget");
        let large_dir = root.join("aaa-large");
        let late_dir = root.join("zzz-late");
        fs::create_dir_all(&large_dir).unwrap();
        fs::create_dir_all(&late_dir).unwrap();
        fs::write(late_dir.join("child.rs"), "fn child() {}\n").unwrap();
        for index in 0..(MAX_TREE_ENTRIES + 16) {
            fs::write(large_dir.join(format!("entry-{index:04}.txt")), "nested\n").unwrap();
        }

        let workspace_id = WorkspaceId::new();
        let service = WorkspaceFileService::new(&root, workspace_id.clone()).unwrap();
        let root_entries = service
            .list_tree(&FileTreeRequest {
                workspace_id: workspace_id.clone(),
                path: None,
                max_depth: Some(2),
                include_hidden: true,
            })
            .unwrap();
        let subtree_entries = service
            .list_tree(&FileTreeRequest {
                workspace_id,
                path: Some("zzz-late".to_string()),
                max_depth: Some(2),
                include_hidden: true,
            })
            .unwrap();

        assert!(root_entries.iter().any(|entry| entry.path == "zzz-late"));
        assert!(
            subtree_entries
                .iter()
                .any(|entry| entry.path == "zzz-late/child.rs")
        );
        cleanup(root);
    }

    #[test]
    fn tree_scan_uses_breadth_first_order_before_deep_blob_subtrees() {
        let root = temp_root("tree-bfs-order");
        let deep_cache = root.join("aaa-cache").join("blobs").join("00");
        let source_dir = root.join("zzz-src");
        fs::create_dir_all(&deep_cache).unwrap();
        fs::create_dir_all(&source_dir).unwrap();
        fs::write(source_dir.join("main.rs"), "fn main() {}\n").unwrap();
        for index in 0..120 {
            fs::write(deep_cache.join(format!("blob-{index:04}.bin")), "x").unwrap();
        }

        let workspace_id = WorkspaceId::new();
        let service = WorkspaceFileService::new(&root, workspace_id.clone()).unwrap();
        let entries = service
            .list_tree_with_limit(
                &FileTreeRequest {
                    workspace_id,
                    path: None,
                    max_depth: Some(4),
                    include_hidden: true,
                },
                32,
            )
            .unwrap();

        assert!(entries.len() <= 32);
        assert!(entries.iter().any(|entry| entry.path == "zzz-src"));
        assert!(
            entries.iter().any(|entry| entry.path == "zzz-src/main.rs"),
            "shallow sibling file must be discovered before deep cache blobs exhaust the budget"
        );
        cleanup(root);
    }

    #[test]
    fn mention_index_skips_ignored_subtrees_and_uses_bfs_order() {
        let root = temp_root("mention-index");
        let ignored_dir = root.join("node_modules");
        let large_dir = root.join("aaa-large");
        let sibling_dir = root.join("前端");
        fs::create_dir_all(&ignored_dir).unwrap();
        fs::create_dir_all(&large_dir).unwrap();
        fs::create_dir_all(&sibling_dir).unwrap();
        fs::create_dir_all(root.join(".git").join("objects")).unwrap();
        fs::write(root.join(".gitignore"), "node_modules/\n").unwrap();
        fs::write(ignored_dir.join("deep.js"), "ignored\n").unwrap();
        fs::write(sibling_dir.join("index.ts"), "export {}\n").unwrap();
        for index in 0..40 {
            fs::write(large_dir.join(format!("item-{index:02}.txt")), "x\n").unwrap();
        }

        let workspace_id = WorkspaceId::new();
        let service = WorkspaceFileService::new(&root, workspace_id).unwrap();
        let entries = service.list_mention_index(8, 30).unwrap();

        // `.git` is never surfaced; `node_modules` itself is kept as ignored
        // so `@node_modules/` can still browse inside, while its children are skipped.
        assert!(
            entries
                .iter()
                .all(|entry| entry.path != ".git" && !entry.path.starts_with(".git/"))
        );
        assert!(entries.iter().any(|entry| entry.path == ".gitignore"));
        assert!(
            entries
                .iter()
                .any(|entry| entry.path == "node_modules" && entry.ignored)
        );
        assert!(
            entries
                .iter()
                .all(|entry| entry.path != "node_modules/deep.js")
        );
        // BFS discovers top-level siblings before exhausting budget in `aaa-large`.
        assert!(
            entries
                .iter()
                .any(|entry| entry.path == "前端" && entry.is_dir)
        );
        // Ignored entries sort after non-ignored entries.
        let first_ignored = entries.iter().position(|entry| entry.ignored).unwrap();
        assert!(entries[..first_ignored].iter().all(|entry| !entry.ignored));

        // Scoped directory listing still browses inside ignored directories on demand.
        let ignored_children = service.list_mention_dir("node_modules").unwrap();
        assert!(
            ignored_children
                .iter()
                .any(|entry| entry.path == "node_modules/deep.js" && entry.ignored)
        );
        cleanup(root);
    }

    #[cfg(unix)]
    #[test]
    fn content_search_skips_symlinks_pointing_outside_workspace() {
        use std::os::unix::fs::symlink;

        let root = temp_root("search-symlink-workspace");
        let outside = temp_root("search-symlink-outside");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        let outside_secret = outside.join("secret.txt");
        fs::write(&outside_secret, "shared_needle outside_secret_token\n").unwrap();
        fs::write(root.join("inside.txt"), "shared_needle inside_ok\n").unwrap();
        let link_path = root.join("outside-link.txt");
        symlink(&outside_secret, &link_path).unwrap();

        let workspace_id = WorkspaceId::new();
        let service = WorkspaceFileService::new(&root, workspace_id.clone()).unwrap();
        let req = search_req(workspace_id, "shared_needle", true, Some(10));
        let hits = service.search(&req).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path, "inside.txt");

        // Directly calling `search_file_content` on a symlink must also skip it
        // without following the symlink to read outside target contents.
        let matcher = FileSearchMatcher::new(&req).unwrap();
        let mut direct_hits = Vec::new();
        service
            .search_file_content(&link_path, &matcher, 10, &mut direct_hits)
            .unwrap();
        assert!(
            direct_hits.is_empty(),
            "search_file_content must skip symlinks instead of reading target contents"
        );

        cleanup(root);
        cleanup(outside);
    }

    #[test]
    fn content_search_skips_oversized_files_and_bounds_streaming_reads() {
        struct CountingReader {
            remaining: usize,
            bytes_read: usize,
        }

        impl Read for CountingReader {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                if self.remaining == 0 {
                    return Ok(0);
                }
                let n = buf.len().min(self.remaining);
                buf[..n].fill(b'a');
                self.remaining -= n;
                self.bytes_read += n;
                Ok(n)
            }
        }

        let root = temp_root("search-oversized-file");
        fs::create_dir_all(&root).unwrap();

        let needle = b"needle_hit\n";
        let mut exact_bytes = vec![b'x'; DEFAULT_MAX_READ_BYTES as usize - needle.len()];
        exact_bytes.extend_from_slice(needle);
        assert_eq!(exact_bytes.len() as u64, DEFAULT_MAX_READ_BYTES);
        fs::write(root.join("exact.txt"), &exact_bytes).unwrap();

        let mut oversized_bytes = Vec::with_capacity(DEFAULT_MAX_READ_BYTES as usize + 64);
        oversized_bytes.extend_from_slice(needle);
        oversized_bytes.resize(DEFAULT_MAX_READ_BYTES as usize + 64, b'y');
        fs::write(root.join("oversized.txt"), &oversized_bytes).unwrap();

        let workspace_id = WorkspaceId::new();
        let service = WorkspaceFileService::new(&root, workspace_id.clone()).unwrap();
        let hits = service
            .search(&search_req(workspace_id, "needle_hit", true, Some(10)))
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path, "exact.txt");

        // Even if a file grows past DEFAULT_MAX_READ_BYTES mid-read, the bounded
        // reader stops at DEFAULT_MAX_READ_BYTES + 1 bytes and returns None.
        let mut growing = CountingReader {
            remaining: DEFAULT_MAX_READ_BYTES as usize + 8192,
            bytes_read: 0,
        };
        assert!(read_bounded_search_content(&mut growing, DEFAULT_MAX_READ_BYTES).is_none());
        assert_eq!(growing.bytes_read, DEFAULT_MAX_READ_BYTES as usize + 1);

        let mut at_limit = CountingReader {
            remaining: DEFAULT_MAX_READ_BYTES as usize,
            bytes_read: 0,
        };
        let exact = read_bounded_search_content(&mut at_limit, DEFAULT_MAX_READ_BYTES)
            .expect("content at exact limit should succeed");
        assert_eq!(exact.len(), DEFAULT_MAX_READ_BYTES as usize);
        assert_eq!(at_limit.bytes_read, DEFAULT_MAX_READ_BYTES as usize);

        cleanup(root);
    }

    #[cfg(unix)]
    #[test]
    fn copy_path_never_follows_dangling_or_live_symlink_targets() {
        use std::os::unix::fs::symlink;

        let root = temp_root("copy-symlink-target");
        let outside = temp_root("copy-symlink-outside");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(root.join("src.txt"), "new-payload\n").unwrap();

        let outside_missing = outside.join("should-not-exist.txt");
        let outside_secret = outside.join("secret.txt");
        fs::write(&outside_secret, "original-secret\n").unwrap();
        let outside_dir = outside.join("secret-dir");
        fs::create_dir_all(&outside_dir).unwrap();

        symlink(&outside_missing, root.join("dangling.txt")).unwrap();
        symlink(&outside_secret, root.join("live-link.txt")).unwrap();
        symlink(&outside_dir, root.join("dir-link")).unwrap();

        let workspace_id = WorkspaceId::new();
        let service = WorkspaceFileService::new(&root, workspace_id.clone()).unwrap();

        // 1. overwrite=false rejects dangling and live symlinks with file_copy_target_exists.
        let err = service
            .copy_path(&FileMutationRequest {
                workspace_id: workspace_id.clone(),
                path: "src.txt".into(),
                new_path: Some("dangling.txt".into()),
                recursive: false,
                overwrite: false,
            })
            .unwrap_err();
        assert_eq!(err.code, "file_copy_target_exists");
        assert!(!outside_missing.exists());

        let err = service
            .copy_path(&FileMutationRequest {
                workspace_id: workspace_id.clone(),
                path: "src.txt".into(),
                new_path: Some("live-link.txt".into()),
                recursive: false,
                overwrite: false,
            })
            .unwrap_err();
        assert_eq!(err.code, "file_copy_target_exists");
        assert_eq!(
            fs::read_to_string(&outside_secret).unwrap(),
            "original-secret\n"
        );

        // 2. overwrite=true atomically replaces dangling/live symlinks without touching referents.
        service
            .copy_path(&FileMutationRequest {
                workspace_id: workspace_id.clone(),
                path: "src.txt".into(),
                new_path: Some("dangling.txt".into()),
                recursive: false,
                overwrite: true,
            })
            .unwrap();
        assert!(
            !fs::symlink_metadata(root.join("dangling.txt"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            fs::read_to_string(root.join("dangling.txt")).unwrap(),
            "new-payload\n"
        );
        assert!(!outside_missing.exists());

        service
            .copy_path(&FileMutationRequest {
                workspace_id: workspace_id.clone(),
                path: "src.txt".into(),
                new_path: Some("live-link.txt".into()),
                recursive: false,
                overwrite: true,
            })
            .unwrap();
        assert!(
            !fs::symlink_metadata(root.join("live-link.txt"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            fs::read_to_string(root.join("live-link.txt")).unwrap(),
            "new-payload\n"
        );
        assert_eq!(
            fs::read_to_string(&outside_secret).unwrap(),
            "original-secret\n"
        );

        // 3. Recursive directory copy rejects overwriting a symlink target (and target_child symlinks).
        fs::create_dir_all(root.join("src-dir")).unwrap();
        fs::write(root.join("src-dir").join("child.txt"), "child-payload\n").unwrap();
        let err = service
            .copy_path(&FileMutationRequest {
                workspace_id: workspace_id.clone(),
                path: "src-dir".into(),
                new_path: Some("dir-link".into()),
                recursive: true,
                overwrite: true,
            })
            .unwrap_err();
        assert_eq!(err.code, "file_copy_symlink_unsupported");
        assert!(
            !outside_dir.join("child.txt").exists(),
            "recursive copy must never write through a directory symlink"
        );

        fs::create_dir_all(root.join("dst-dir")).unwrap();
        symlink(&outside_secret, root.join("dst-dir").join("child.txt")).unwrap();
        service
            .copy_path(&FileMutationRequest {
                workspace_id,
                path: "src-dir".into(),
                new_path: Some("dst-dir".into()),
                recursive: true,
                overwrite: true,
            })
            .unwrap();
        assert!(
            !fs::symlink_metadata(root.join("dst-dir").join("child.txt"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            fs::read_to_string(root.join("dst-dir").join("child.txt")).unwrap(),
            "child-payload\n"
        );
        assert_eq!(
            fs::read_to_string(&outside_secret).unwrap(),
            "original-secret\n"
        );

        cleanup(root);
        cleanup(outside);
    }

    #[cfg(unix)]
    #[test]
    fn copy_path_rejects_fifo_special_files_without_blocking() {
        let root = temp_root("copy-fifo");
        fs::create_dir_all(root.join("dir-with-fifo")).unwrap();
        let fifo = root.join("pipe.fifo");
        let nested_fifo = root.join("dir-with-fifo").join("nested.fifo");

        for path in [&fifo, &nested_fifo] {
            let status = std::process::Command::new("mkfifo")
                .arg(path)
                .status()
                .expect("spawn mkfifo");
            assert!(status.success(), "mkfifo failed for {}", path.display());
        }

        let workspace_id = WorkspaceId::new();
        let service = WorkspaceFileService::new(&root, workspace_id.clone()).unwrap();

        let start = std::time::Instant::now();
        let err = service
            .copy_path(&FileMutationRequest {
                workspace_id: workspace_id.clone(),
                path: "pipe.fifo".into(),
                new_path: Some("pipe-copy".into()),
                recursive: false,
                overwrite: false,
            })
            .unwrap_err();
        assert_eq!(err.code, "file_copy_special_file_unsupported");

        let dir_err = service
            .copy_path(&FileMutationRequest {
                workspace_id,
                path: "dir-with-fifo".into(),
                new_path: Some("dir-copy".into()),
                recursive: true,
                overwrite: false,
            })
            .unwrap_err();
        assert_eq!(dir_err.code, "file_copy_special_file_unsupported");
        assert!(
            start.elapsed() < std::time::Duration::from_secs(2),
            "FIFO rejection must not block"
        );

        cleanup(root);
    }

    #[test]
    fn copy_directory_enforces_depth_entry_and_byte_limits() {
        let defaults = CopyBudget::default_limits();
        assert_eq!(defaults.max_depth, 64);
        assert_eq!(defaults.max_entries, 16_384);
        assert_eq!(defaults.max_bytes, 1024 * 1024 * 1024);

        // 1. Real depth cap (> 64) enforced end-to-end through copy_path.
        let root = temp_root("copy-limits");
        let mut deep = root.join("deep-src");
        for level in 0..=MAX_COPY_DEPTH {
            deep = deep.join(format!("d{level}"));
        }
        fs::create_dir_all(&deep).unwrap();
        fs::write(deep.join("leaf.txt"), "x").unwrap();

        let workspace_id = WorkspaceId::new();
        let service = WorkspaceFileService::new(&root, workspace_id.clone()).unwrap();
        let depth_err = service
            .copy_path(&FileMutationRequest {
                workspace_id,
                path: "deep-src".into(),
                new_path: Some("deep-dst".into()),
                recursive: true,
                overwrite: false,
            })
            .unwrap_err();
        assert_eq!(depth_err.code, "file_copy_limit_exceeded");

        // 2. Entry cap enforced by bounded recursive copier.
        let many_src = root.join("many-src");
        fs::create_dir_all(&many_src).unwrap();
        for idx in 0..6 {
            fs::write(many_src.join(format!("f{idx}.txt")), "hi").unwrap();
        }
        let mut entry_budget = CopyBudget {
            max_depth: MAX_COPY_DEPTH,
            max_entries: 4,
            max_bytes: MAX_COPY_TOTAL_BYTES,
            entries_copied: 0,
            bytes_copied: 0,
        };
        let entry_err = copy_directory_recursive_bounded(
            &many_src,
            &root.join("many-dst"),
            false,
            0,
            &mut entry_budget,
        )
        .unwrap_err();
        assert_eq!(entry_err.code, "file_copy_limit_exceeded");

        // 3. Cumulative byte cap enforced across files and single-file copies.
        let bytes_src = root.join("bytes-src");
        fs::create_dir_all(&bytes_src).unwrap();
        fs::write(bytes_src.join("a.bin"), vec![b'a'; 60]).unwrap();
        fs::write(bytes_src.join("b.bin"), vec![b'b'; 60]).unwrap();
        let mut byte_budget = CopyBudget {
            max_depth: MAX_COPY_DEPTH,
            max_entries: MAX_COPY_ENTRIES,
            max_bytes: 100,
            entries_copied: 0,
            bytes_copied: 0,
        };
        let byte_err = copy_directory_recursive_bounded(
            &bytes_src,
            &root.join("bytes-dst"),
            false,
            0,
            &mut byte_budget,
        )
        .unwrap_err();
        assert_eq!(byte_err.code, "file_copy_limit_exceeded");

        cleanup(root);
    }

    #[test]
    fn write_bytes_supports_single_and_chunked_writes_and_rejects_unsafe_targets() {
        let root = temp_root("write-bytes");
        fs::create_dir_all(root.join("assets")).unwrap();
        let workspace_id = WorkspaceId::new();
        let service = WorkspaceFileService::new(&root, workspace_id.clone()).unwrap();

        let first = service
            .write_bytes(
                &workspace_id,
                "assets/image.bin",
                b"hello ",
                0,
                true,
                true,
                true,
            )
            .unwrap();
        assert_eq!(first.path, "assets/image.bin");
        assert_eq!(first.bytes_written, 6);
        assert_eq!(first.total_size, 6);

        let second = service
            .write_bytes(
                &workspace_id,
                "assets/image.bin",
                b"world!",
                6,
                false,
                true,
                true,
            )
            .unwrap();
        assert_eq!(second.bytes_written, 6);
        assert_eq!(second.total_size, 12);
        assert_eq!(
            fs::read(root.join("assets/image.bin")).unwrap(),
            b"hello world!"
        );

        // Truncating mid-file shrinks length to end_offset.
        let shrunk = service
            .write_bytes(
                &workspace_id,
                "assets/image.bin",
                b"!",
                5,
                true,
                false,
                true,
            )
            .unwrap();
        assert_eq!(shrunk.total_size, 6);
        assert_eq!(fs::read(root.join("assets/image.bin")).unwrap(), b"hello!");

        // Offset beyond current length fails cleanly.
        let oob = service
            .write_bytes(
                &workspace_id,
                "assets/image.bin",
                b"x",
                100,
                false,
                false,
                true,
            )
            .unwrap_err();
        assert_eq!(oob.code, "file_write_bytes_offset_invalid");

        // Directory target is rejected.
        fs::create_dir_all(root.join("subdir")).unwrap();
        let dir_err = service
            .write_bytes(&workspace_id, "subdir", b"x", 0, true, true, true)
            .unwrap_err();
        assert_eq!(dir_err.code, "file_write_target_is_directory");

        // Exceeding total size limit is rejected before touching disk.
        let over_limit = service
            .write_bytes(
                &workspace_id,
                "assets/image.bin",
                b"x",
                vibex_core::FILE_WRITE_BYTES_MAX_TOTAL_BYTES,
                false,
                true,
                true,
            )
            .unwrap_err();
        assert_eq!(over_limit.code, "file_write_bytes_limit_exceeded");

        #[cfg(unix)]
        {
            let outside = temp_root("write-bytes-outside");
            fs::create_dir_all(&outside).unwrap();
            let target = outside.join("secret.bin");
            fs::write(&target, b"original").unwrap();
            std::os::unix::fs::symlink(&target, root.join("link.bin")).unwrap();
            let link_err = service
                .write_bytes(&workspace_id, "link.bin", b"pwned", 0, true, true, true)
                .unwrap_err();
            assert!(
                link_err.code == "file_write_symlink_rejected"
                    || link_err.code == "file_path_outside_workspace"
                    || link_err.code == "file_symlink_blocked",
                "unexpected symlink error code: {}",
                link_err.code
            );
            assert_eq!(fs::read(&target).unwrap(), b"original");
            cleanup(outside);
        }

        cleanup(root);
    }

    #[test]
    fn detects_and_roundtrips_gb18030_big5_shift_jis_euc_kr_and_windows_1252() {
        let root = temp_root("multi-encoding-roundtrip");
        fs::create_dir_all(&root).unwrap();
        let workspace_id = WorkspaceId::new();
        let service = WorkspaceFileService::new(&root, workspace_id.clone()).unwrap();

        let cases = [
            (
                "cn_gbk.txt",
                "这是一段中文日志：服务器启动完成，耗时 12 毫秒。\n第二行内容正常。\n",
                encoding_rs::GB18030,
                FileEncoding::Gb18030,
            ),
            (
                "jp_sjis.txt",
                "こんにちは世界、これはシフトJISのテスト文書です。\n日本語の文字列。\n",
                encoding_rs::SHIFT_JIS,
                FileEncoding::ShiftJis,
            ),
            (
                "kr_euckr.txt",
                "안녕하세요 세계, 이것은 한국어 테스트 문서입니다.\n서버가 정상적으로 시작되었습니다.\n",
                encoding_rs::EUC_KR,
                FileEncoding::EucKr,
            ),
            (
                "eu_win1252.txt",
                "Café résumé — €42.00 “quoted”\n",
                encoding_rs::WINDOWS_1252,
                FileEncoding::Windows1252,
            ),
        ];

        for (name, text, codec, expected_encoding) in cases {
            let (encoded, _, had_unmappable) = codec.encode(text);
            assert!(
                !had_unmappable,
                "test fixture should encode cleanly: {name}"
            );
            fs::write(root.join(name), &*encoded).unwrap();

            let read = service
                .read_file(&FileReadRequest {
                    workspace_id: workspace_id.clone(),
                    path: name.to_string(),
                    max_bytes: None,
                    encoding_override: None,
                })
                .unwrap();
            assert_eq!(
                read.encoding, expected_encoding,
                "auto-detect mismatch for {name}"
            );
            assert_eq!(
                read.content.as_deref(),
                Some(text),
                "decoded text mismatch for {name}"
            );

            let saved = service
                .write_file(&FileWriteRequest {
                    workspace_id: workspace_id.clone(),
                    path: name.to_string(),
                    content: text.to_string(),
                    create_if_missing: false,
                    expected_revision: Some(read.content_revision),
                    encoding: Some(expected_encoding),
                    line_ending: Some(FileLineEnding::Lf),
                })
                .unwrap();
            assert_eq!(saved.encoding, expected_encoding);
            assert_eq!(fs::read(root.join(name)).unwrap(), &*encoded);
        }

        // Big5 explicit override and round-trip write (traditional Chinese can overlap with GB18030
        // byte ranges on short strings, so explicit reopen-with-encoding must always decode cleanly).
        let big5_text = "繁體中文測試文件：系統設定與檔案瀏覽器。\n";
        let (big5_bytes, _, had_unmappable) = encoding_rs::BIG5.encode(big5_text);
        assert!(!had_unmappable);
        fs::write(root.join("tw_big5.txt"), &*big5_bytes).unwrap();
        let big5_read = service
            .read_file(&FileReadRequest {
                workspace_id: workspace_id.clone(),
                path: "tw_big5.txt".to_string(),
                max_bytes: None,
                encoding_override: Some(FileEncoding::Big5),
            })
            .unwrap();
        assert_eq!(big5_read.encoding, FileEncoding::Big5);
        assert_eq!(big5_read.content.as_deref(), Some(big5_text));

        let big5_saved = service
            .write_file(&FileWriteRequest {
                workspace_id: workspace_id.clone(),
                path: "tw_big5.txt".to_string(),
                content: big5_text.to_string(),
                create_if_missing: false,
                expected_revision: Some(big5_read.content_revision),
                encoding: Some(FileEncoding::Big5),
                line_ending: Some(FileLineEnding::Lf),
            })
            .unwrap();
        assert_eq!(big5_saved.encoding, FileEncoding::Big5);
        assert_eq!(fs::read(root.join("tw_big5.txt")).unwrap(), &*big5_bytes);

        // Unmappable characters for a legacy encoding fail closed rather than silently corrupting.
        let unmappable_err = service
            .write_file(&FileWriteRequest {
                workspace_id: workspace_id.clone(),
                path: "tw_big5.txt".to_string(),
                content: "emoji 🚀 cannot map to Big5\n".to_string(),
                create_if_missing: false,
                expected_revision: Some(big5_saved.content_revision),
                encoding: Some(FileEncoding::Big5),
                line_ending: Some(FileLineEnding::Lf),
            })
            .unwrap_err();
        assert_eq!(unmappable_err.code, "file_write_encoding_unmappable");

        // Binary data with control bytes must not be misclassified as legacy text.
        fs::write(
            root.join("raw.bin"),
            b"\x89PNG\r\n\x1a\n\x01\x02\x03\x04\x05\x06\x07\x08\x0e\x0f",
        )
        .unwrap();
        let bin_read = service
            .read_file(&FileReadRequest {
                workspace_id,
                path: "raw.bin".to_string(),
                max_bytes: None,
                encoding_override: None,
            })
            .unwrap();
        assert_eq!(bin_read.preview_kind, FilePreviewKind::Binary);
        assert_eq!(bin_read.encoding, FileEncoding::Binary);
        assert!(bin_read.content.is_none());

        cleanup(root);
    }

    #[test]
    fn hex_slice_sniffs_magic_enforces_cap_and_log_stream_supports_tail_jump_and_filter() {
        let root = temp_root("hex-and-log-stream");
        fs::create_dir_all(&root).unwrap();
        let workspace_id = WorkspaceId::new();
        let service = WorkspaceFileService::new(&root, workspace_id.clone()).unwrap();

        // 1. HexBinary slice with WASM magic header + 80 KiB payload (larger than 64 KiB cap)
        let mut wasm = vec![0x00, 0x61, 0x73, 0x6D, 0x01, 0x00, 0x00, 0x00];
        wasm.resize(80 * 1024, 0xAB);
        fs::write(root.join("module.wasm"), &wasm).unwrap();

        let head_slice = service
            .read_file_hex_slice(&FileHexSliceRequest {
                workspace_id: workspace_id.clone(),
                path: "module.wasm".to_string(),
                offset: 0,
                length: 128 * 1024, // must be clamped to 64 KiB
            })
            .unwrap();
        assert_eq!(head_slice.magic_label, "WebAssembly binary (WASM)");
        assert_eq!(head_slice.total_size, 80 * 1024);
        assert_eq!(head_slice.byte_len, FILE_HEX_SLICE_MAX_BYTES);
        assert!(!head_slice.eof);

        let tail_slice = service
            .read_file_hex_slice(&FileHexSliceRequest {
                workspace_id: workspace_id.clone(),
                path: "module.wasm".to_string(),
                offset: 79 * 1024,
                length: 4096,
            })
            .unwrap();
        assert_eq!(tail_slice.magic_label, "WebAssembly binary (WASM)");
        assert_eq!(tail_slice.byte_len, 1024);
        assert!(tail_slice.eof);

        // 2. Large Log Stream: 1200 lines with ERROR needles
        let mut log_body = String::new();
        for i in 1..=1200 {
            if i % 250 == 0 {
                log_body.push_str(&format!(
                    "2027-01-01 INFO line-{i} ERROR timeout on shard\n"
                ));
            } else {
                log_body.push_str(&format!("2027-01-01 INFO line-{i} ok\n"));
            }
        }
        fs::write(root.join("server.log"), &log_body).unwrap();

        let page = service
            .read_file_lines_window(&FileLinesWindowRequest {
                workspace_id: workspace_id.clone(),
                path: "server.log".to_string(),
                start_line: 245,
                line_count: 10,
                from_tail: false,
                filter_query: None,
                encoding_override: None,
            })
            .unwrap();
        assert_eq!(page.start_line, 245);
        assert_eq!(page.end_line, 254);
        assert_eq!(page.lines.len(), 10);
        assert!(page.has_more);
        assert!(page.lines[5].text.contains("line-250 ERROR"));

        let tail = service
            .read_file_lines_window(&FileLinesWindowRequest {
                workspace_id: workspace_id.clone(),
                path: "server.log".to_string(),
                start_line: 1,
                line_count: 20,
                from_tail: true,
                filter_query: None,
                encoding_override: None,
            })
            .unwrap();
        assert!(tail.from_tail);
        assert_eq!(tail.lines.len(), 20);
        assert_eq!(tail.lines.last().unwrap().line_number, 1200);
        assert!(tail.lines.last().unwrap().text.contains("line-1200"));

        let filtered = service
            .read_file_lines_window(&FileLinesWindowRequest {
                workspace_id,
                path: "server.log".to_string(),
                start_line: 1,
                line_count: 50,
                from_tail: false,
                filter_query: Some("error".to_string()),
                encoding_override: None,
            })
            .unwrap();
        assert!(filtered.filter_active);
        assert_eq!(filtered.lines.len(), 4);
        assert_eq!(
            filtered
                .lines
                .iter()
                .map(|l| l.line_number)
                .collect::<Vec<_>>(),
            vec![250, 500, 750, 1000]
        );

        cleanup(root);
    }

    fn temp_root(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "vibex-fs-{label}-{}",
            vibex_core::RequestId::new().as_str()
        ))
    }

    fn entry_by_path<'a>(entries: &'a [FileTreeEntry], path: &str) -> &'a FileTreeEntry {
        entries
            .iter()
            .find(|entry| entry.path == path)
            .unwrap_or_else(|| panic!("missing file tree entry: {path}"))
    }

    fn assert_exact_snippet_match(result: &FileSearchResult) {
        let snippet = result.snippet.as_deref().unwrap();
        let range = result
            .snippet_match_start
            .zip(result.snippet_match_end)
            .map(|(start, end)| start as usize..end as usize)
            .unwrap();
        assert_eq!(&snippet[range], result.matched_text.as_deref().unwrap());
    }

    fn cleanup(path: PathBuf) {
        let _ = fs::remove_dir_all(path);
    }
}
