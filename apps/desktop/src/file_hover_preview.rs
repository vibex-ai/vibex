//! Interactive hover preview popover for workspace file and folder references
//! inside session Markdown messages.
//!
//! Holds a bounded short-lived LRU cache (with in-flight deduplication and
//! cached tree-sitter line syntax highlights) so hovering repeated file chips
//! across long transcripts stays fast and low-memory.

use std::collections::{BTreeMap, BTreeSet, VecDeque, hash_map::DefaultHasher};
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    Anchor, AnyElement, App, Bounds, FontWeight, HighlightStyle, InteractiveElement as _,
    IntoElement as _, ObjectFit, ParentElement as _, Pixels, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, StyledText, WeakEntity, Window,
    div, img, point, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    ActiveTheme as _, Icon, IconName, Rope, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    highlighter::{HighlightTheme, SyntaxHighlighter},
    hover_card::HoverCardState,
    v_flex,
};
use vibex_core::{FileEntryKind, FilePreviewKind, FileReadResponse, FileTreeEntry};
use vibex_desktop_model::{FileIconKind, file_icon_descriptor};
use vibex_ui::file_preview::{
    FILE_HOVER_MAX_FOLDER_ITEMS, FileLineRange, PreviewSliceLimits, basename_of, parent_folder_of,
    slice_preview_text,
};

use crate::assets::file_icon_element;
use crate::locale::{self, ResolvedLocale};

/// Pointer dwell before opening a file hover preview popover.
pub const FILE_HOVER_OPEN_DELAY: Duration = Duration::from_millis(600);
/// Close grace delay so the pointer can travel into the scrollable preview card.
pub const FILE_HOVER_CLOSE_DELAY: Duration = Duration::from_millis(200);
/// Maximum file read byte limit requested for hover previews (512 KiB).
pub const FILE_HOVER_MAX_READ_BYTES: u64 = 512 * 1024;
/// Cache lifetime for a loaded file or folder preview.
const FILE_PREVIEW_CACHE_TTL: Duration = Duration::from_secs(15);
const MAX_CACHE_ENTRIES: usize = 32;
const MAX_CACHE_WEIGHT_BYTES: usize = 2 * 1024 * 1024;
const NON_TEXT_CACHE_WEIGHT: usize = 1024;
const MAX_HIGHLIGHT_CACHE_ENTRIES: usize = 16;
const CODE_ROW_LINE_HEIGHT_PX: f32 = 19.0;
const CODE_BODY_MAX_HEIGHT_PX: f32 = 296.0;
const POPOVER_WIDTH_PX: f32 = 520.0;
const POPOVER_MAX_HEIGHT_PX: f32 = 400.0;
const POPOVER_GAP_PX: f32 = 4.0;
const POPOVER_VIEWPORT_MARGIN_PX: f32 = 8.0;

/// Chooses the vertical anchor for a file hover preview popover:
/// defaults to opening downward (`Anchor::TopLeft`, attaching the card's
/// top-left corner to the chip's bottom-left), and flips upward
/// (`Anchor::BottomLeft`) only when the room below cannot fit the preview card
/// and there is more room above.
pub fn resolve_file_hover_anchor(
    trigger_bounds: Option<Bounds<Pixels>>,
    viewport_height: Pixels,
) -> Anchor {
    let Some(bounds) = trigger_bounds else {
        return Anchor::TopLeft;
    };
    let margin = px(POPOVER_VIEWPORT_MARGIN_PX);
    let required = px(POPOVER_MAX_HEIGHT_PX + POPOVER_GAP_PX);
    let available_below = (viewport_height - bounds.bottom() - margin).max(px(0.0));
    let available_above = (bounds.top() - margin).max(px(0.0));
    if available_below >= required || available_below >= available_above {
        Anchor::TopLeft
    } else {
        Anchor::BottomLeft
    }
}

/// Target file or directory represented by an inline file chip.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FileHoverTarget {
    /// Workspace-relative path (or normalized local absolute path for external files).
    pub path: String,
    /// Optional 1-based inclusive line range to highlight and center.
    pub range: Option<FileLineRange>,
    /// Whether this target is already known to be a directory.
    pub is_directory: bool,
}

impl FileHoverTarget {
    pub fn cache_key(&self, workspace_scope: &str) -> String {
        let kind = if self.is_directory { "dir" } else { "file" };
        format!("{workspace_scope}\0{kind}\0{}", self.path)
    }

    pub fn scroll_key(&self, workspace_scope: &str) -> String {
        match self.range {
            Some(range) => format!(
                "{}:{}-{}",
                self.cache_key(workspace_scope),
                range.start,
                range.end
            ),
            None => self.cache_key(workspace_scope),
        }
    }
}

/// One child item displayed inside a directory hover preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderPreviewEntry {
    pub path: String,
    pub name: String,
    pub is_directory: bool,
}

/// Cached payload rendered inside a file hover preview card.
#[derive(Debug, Clone)]
pub enum FileHoverPreviewContent {
    Text {
        text: Arc<str>,
        language: Option<String>,
        size_bytes: u64,
    },
    Folder {
        entries: Vec<FolderPreviewEntry>,
        truncated: bool,
    },
    Image {
        local_path: Option<PathBuf>,
        size_bytes: u64,
    },
    Binary {
        size_bytes: u64,
    },
    TooLarge {
        size_bytes: u64,
        limit_bytes: u64,
    },
    Missing,
    Error(String),
}

impl FileHoverPreviewContent {
    fn weight_bytes(&self) -> usize {
        match self {
            Self::Text { text, .. } => text.len().max(NON_TEXT_CACHE_WEIGHT),
            _ => NON_TEXT_CACHE_WEIGHT,
        }
    }

    /// Converts a backend [`FileReadResponse`] into preview content.
    pub fn from_read_response(response: FileReadResponse, local_path: Option<PathBuf>) -> Self {
        if response.size_bytes > FILE_HOVER_MAX_READ_BYTES && response.content.is_none() {
            return Self::TooLarge {
                size_bytes: response.size_bytes,
                limit_bytes: FILE_HOVER_MAX_READ_BYTES,
            };
        }
        match response.preview_kind {
            FilePreviewKind::Text | FilePreviewKind::Markdown => {
                if let Some(content) = response.content {
                    Self::Text {
                        text: Arc::from(content),
                        language: response.language,
                        size_bytes: response.size_bytes,
                    }
                } else {
                    Self::TooLarge {
                        size_bytes: response.size_bytes,
                        limit_bytes: FILE_HOVER_MAX_READ_BYTES,
                    }
                }
            }
            FilePreviewKind::Image => Self::Image {
                local_path,
                size_bytes: response.size_bytes,
            },
            FilePreviewKind::Binary => Self::Binary {
                size_bytes: response.size_bytes,
            },
        }
    }

    /// Converts a backend directory tree listing into a bounded folder preview.
    pub fn from_tree_entries(parent_path: &str, entries: Vec<FileTreeEntry>) -> Self {
        let normalized_parent = parent_path.trim().trim_matches('/');
        let mut folders = Vec::new();
        let mut files = Vec::new();
        for entry in entries {
            let entry_path = entry.path.trim().trim_matches('/').to_string();
            if entry_path.is_empty() || entry_path == normalized_parent {
                continue;
            }
            // Keep direct children of `parent_path`.
            let entry_parent = entry
                .parent_path
                .as_deref()
                .map(|p| p.trim().trim_matches('/'))
                .unwrap_or_else(|| parent_folder_of(&entry_path).unwrap_or(""));
            if entry_parent != normalized_parent {
                continue;
            }
            let item = FolderPreviewEntry {
                name: if entry.name.trim().is_empty() {
                    basename_of(&entry_path).to_string()
                } else {
                    entry.name
                },
                path: entry_path,
                is_directory: entry.kind == FileEntryKind::Directory,
            };
            if item.is_directory {
                folders.push(item);
            } else {
                files.push(item);
            }
        }
        folders.sort_by_key(|a| a.name.to_lowercase());
        files.sort_by_key(|a| a.name.to_lowercase());
        let total = folders.len() + files.len();
        let truncated = total > FILE_HOVER_MAX_FOLDER_ITEMS;
        let mut merged = Vec::with_capacity(total.min(FILE_HOVER_MAX_FOLDER_ITEMS));
        for item in folders.into_iter().chain(files) {
            if merged.len() >= FILE_HOVER_MAX_FOLDER_ITEMS {
                break;
            }
            merged.push(item);
        }
        Self::Folder {
            entries: merged,
            truncated,
        }
    }
}

struct CachedPreviewEntry {
    content: FileHoverPreviewContent,
    fetched_at: Instant,
    weight_bytes: usize,
}

#[derive(Clone, Hash, PartialEq, Eq)]
struct HighlightCacheKey {
    path: String,
    theme_name: String,
    is_dark: bool,
    code_hash: u64,
}

type LineHighlightRuns = Arc<Vec<Vec<(Range<usize>, HighlightStyle)>>>;

/// Bounded per-workbench cache and scroll state for file hover previews.
#[derive(Default)]
pub struct FileHoverPreviewStore {
    entries: BTreeMap<String, CachedPreviewEntry>,
    lru_order: VecDeque<String>,
    total_weight_bytes: usize,
    in_flight: BTreeSet<String>,
    detected_directories: BTreeSet<String>,
    generation: u64,
    highlights: Vec<(HighlightCacheKey, LineHighlightRuns)>,
    scroll_handles: BTreeMap<String, ScrollHandle>,
    scrolled_targets: BTreeSet<String>,
    active_hover_card: Option<WeakEntity<HoverCardState>>,
}

impl FileHoverPreviewStore {
    pub fn set_active_hover_card(&mut self, card: WeakEntity<HoverCardState>) {
        self.active_hover_card = Some(card);
    }

    pub fn notify_active_hover_card(&self, cx: &mut App) {
        if let Some(card) = self.active_hover_card.as_ref() {
            let _ = card.update(cx, |_, cx| cx.notify());
        }
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn is_detected_directory(&self, workspace_scope: &str, path: &str) -> bool {
        self.detected_directories
            .contains(&format!("{workspace_scope}\0{path}"))
    }

    pub fn mark_detected_directory(&mut self, workspace_scope: &str, path: &str) {
        self.detected_directories
            .insert(format!("{workspace_scope}\0{path}"));
    }

    pub fn get_fresh(&self, key: &str) -> Option<&FileHoverPreviewContent> {
        let entry = self.entries.get(key)?;
        if entry.fetched_at.elapsed() > FILE_PREVIEW_CACHE_TTL {
            return None;
        }
        Some(&entry.content)
    }

    pub fn is_in_flight(&self, key: &str) -> bool {
        self.in_flight.contains(key)
    }

    pub fn begin_load(&mut self, key: String, force: bool) -> Option<u64> {
        if force {
            self.remove_entry(&key);
        } else if self.get_fresh(&key).is_some() {
            return None;
        }
        if !self.in_flight.insert(key) {
            return None;
        }
        Some(self.generation)
    }

    pub fn finish_load(
        &mut self,
        key: &str,
        started_generation: u64,
        content: Option<FileHoverPreviewContent>,
    ) {
        self.in_flight.remove(key);
        if started_generation != self.generation {
            return;
        }
        let Some(content) = content else {
            return;
        };
        // Transient errors are shown immediately without sticking for 15s,
        // except Missing / Binary / TooLarge / Text / Folder / Image which
        // benefit from caching.
        self.insert_entry(key.to_string(), content);
    }

    pub fn invalidate_all(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.entries.clear();
        self.lru_order.clear();
        self.total_weight_bytes = 0;
        self.in_flight.clear();
        self.detected_directories.clear();
        self.highlights.clear();
        self.scrolled_targets.clear();
    }

    pub fn invalidate_path(&mut self, path: &str) {
        let suffix = format!("\0{path}");
        let doomed: Vec<String> = self
            .entries
            .keys()
            .filter(|key| key.ends_with(&suffix))
            .cloned()
            .collect();
        for key in doomed {
            self.remove_entry(&key);
        }
        self.highlights.retain(|(key, _)| key.path != path);
        self.scrolled_targets
            .retain(|key| !key.contains(&format!("\0{path}")));
    }

    pub fn scroll_handle(&mut self, scroll_key: &str) -> ScrollHandle {
        if self.scroll_handles.len() > 24 && !self.scroll_handles.contains_key(scroll_key) {
            self.scroll_handles.clear();
            self.scrolled_targets.clear();
        }
        self.scroll_handles
            .entry(scroll_key.to_string())
            .or_default()
            .clone()
    }

    pub fn claim_initial_scroll(&mut self, scroll_key: &str) -> bool {
        self.scrolled_targets.insert(scroll_key.to_string())
    }

    pub fn clear_scroll_claim(&mut self, scroll_key: &str) {
        self.scrolled_targets.remove(scroll_key);
    }

    pub fn highlight_lines(
        &mut self,
        path: &str,
        language_hint: Option<&str>,
        lines: &[String],
        theme: &HighlightTheme,
        is_dark: bool,
    ) -> LineHighlightRuns {
        let mut hasher = DefaultHasher::new();
        for line in lines {
            line.hash(&mut hasher);
            '\n'.hash(&mut hasher);
        }
        let cache_key = HighlightCacheKey {
            path: path.to_string(),
            theme_name: theme.name.clone(),
            is_dark,
            code_hash: hasher.finish(),
        };
        if let Some((_, cached)) = self.highlights.iter().find(|(k, _)| *k == cache_key) {
            return cached.clone();
        }

        let computed = Arc::new(compute_line_highlights(path, language_hint, lines, theme));
        if self.highlights.len() >= MAX_HIGHLIGHT_CACHE_ENTRIES {
            self.highlights.remove(0);
        }
        self.highlights.push((cache_key, computed.clone()));
        computed
    }

    fn insert_entry(&mut self, key: String, content: FileHoverPreviewContent) {
        self.remove_entry(&key);
        let weight_bytes = content.weight_bytes();
        if weight_bytes > MAX_CACHE_WEIGHT_BYTES {
            return;
        }
        self.total_weight_bytes += weight_bytes;
        self.entries.insert(
            key.clone(),
            CachedPreviewEntry {
                content,
                fetched_at: Instant::now(),
                weight_bytes,
            },
        );
        self.lru_order.push_back(key);

        while (self.entries.len() > MAX_CACHE_ENTRIES
            || self.total_weight_bytes > MAX_CACHE_WEIGHT_BYTES)
            && self.entries.len() > 1
        {
            let Some(oldest) = self.lru_order.pop_front() else {
                break;
            };
            self.remove_entry(&oldest);
        }
    }

    fn remove_entry(&mut self, key: &str) {
        if let Some(removed) = self.entries.remove(key) {
            self.total_weight_bytes = self.total_weight_bytes.saturating_sub(removed.weight_bytes);
            self.lru_order.retain(|item| item != key);
        }
    }
}

/// Highlights a slice of code lines using GPUI Component's tree-sitter
/// highlighter and projects document-byte ranges into per-line byte ranges.
fn compute_line_highlights(
    path: &str,
    language_hint: Option<&str>,
    lines: &[String],
    theme: &HighlightTheme,
) -> Vec<Vec<(Range<usize>, HighlightStyle)>> {
    let lang = language_hint
        .map(str::trim)
        .filter(|lang| !lang.is_empty() && *lang != "text")
        .unwrap_or_else(|| crate::code_workbench::language_for_path(path));
    if lang == "text" || lines.is_empty() {
        return vec![Vec::new(); lines.len()];
    }

    let joined = lines.join("\n");
    let rope = Rope::from(joined.as_str());
    let mut highlighter = SyntaxHighlighter::new(lang);
    highlighter.update(None, &rope, Some(Duration::from_millis(35)));
    let doc_styles = highlighter.styles(&(0..joined.len()), theme);

    let mut per_line: Vec<Vec<(Range<usize>, HighlightStyle)>> = vec![Vec::new(); lines.len()];
    let mut line_offsets = Vec::with_capacity(lines.len());
    let mut offset = 0usize;
    for line in lines {
        let start = offset;
        let end = start + line.len();
        line_offsets.push(start..end);
        offset = end + 1; // '\n'
    }

    let mut line_idx = 0usize;
    for (range, style) in doc_styles {
        if style == HighlightStyle::default() || range.is_empty() {
            continue;
        }
        while line_idx < line_offsets.len() && line_offsets[line_idx].end <= range.start {
            line_idx += 1;
        }
        let mut cursor = line_idx;
        while cursor < line_offsets.len() && line_offsets[cursor].start < range.end {
            let line_span = &line_offsets[cursor];
            let seg_start = range.start.max(line_span.start);
            let seg_end = range.end.min(line_span.end);
            if seg_end > seg_start {
                let rel_start = seg_start - line_span.start;
                let rel_end = seg_end - line_span.start;
                if lines[cursor].is_char_boundary(rel_start)
                    && lines[cursor].is_char_boundary(rel_end)
                {
                    per_line[cursor].push((rel_start..rel_end, style));
                }
            }
            cursor += 1;
        }
    }

    per_line
}

/// Opens a file or directory at an optional 1-based line number.
pub type OpenPreviewFileCallback =
    Arc<dyn Fn(String, Option<u32>, &mut Window, &mut App) + Send + Sync>;

/// Retries loading a failed file hover preview.
pub type RetryPreviewCallback = Arc<dyn Fn(&mut App) + Send + Sync>;

/// Callbacks wired by the workbench for interactive preview actions.
pub struct FileHoverPreviewCallbacks {
    pub on_open_file: OpenPreviewFileCallback,
    pub on_retry: RetryPreviewCallback,
}

/// Renders the three-part file/folder hover preview popover card:
/// compact header (icon, filename, muted folder, line badge, quick open),
/// scrollable preview body, and optional truncation footer.
#[allow(clippy::too_many_arguments)]
pub fn render_file_hover_preview_card(
    target: &FileHoverTarget,
    workspace_scope: &str,
    locale: ResolvedLocale,
    store: &mut FileHoverPreviewStore,
    callbacks: FileHoverPreviewCallbacks,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let detected_dir =
        !target.is_directory && store.is_detected_directory(workspace_scope, &target.path);
    let effective_target = if detected_dir {
        FileHoverTarget {
            path: target.path.clone(),
            range: None,
            is_directory: true,
        }
    } else {
        target.clone()
    };

    let cache_key = effective_target.cache_key(workspace_scope);
    let scroll_key = effective_target.scroll_key(workspace_scope);
    let cached = store.get_fresh(&cache_key).cloned();
    let loading = cached.is_none() && store.is_in_flight(&cache_key);

    let file_name = basename_of(&effective_target.path).to_string();
    let folder = parent_folder_of(&effective_target.path).map(str::to_string);
    let file_kind = if effective_target.is_directory {
        FileIconKind::Directory
    } else {
        file_icon_descriptor(&file_name, FileEntryKind::File).kind
    };
    let line_badge = (!effective_target.is_directory)
        .then_some(effective_target.range)
        .flatten()
        .map(|range| {
            let formatted = range.format_compact();
            format!(
                "{}{}{}",
                locale::text_for(locale, "Line ", "第 ", "第 "),
                formatted,
                locale::text_for(locale, "", " 行", " 行"),
            )
        });

    let theme = cx.theme();
    let border = theme.border;
    let surface = theme.popover;
    let fg = theme.popover_foreground;
    let muted_fg = theme.muted_foreground;
    let accent_info = theme.info;

    let open_path = effective_target.path.clone();
    let open_line = (!effective_target.is_directory)
        .then_some(effective_target.range.map(|r| r.start as u32))
        .flatten();
    let on_open_header = callbacks.on_open_file.clone();

    let header = h_flex()
        .w_full()
        .min_w_0()
        .flex_none()
        .items_center()
        .justify_between()
        .gap_2()
        .px_3()
        .py_2()
        .border_b_1()
        .border_color(border.opacity(0.75))
        .child(
            h_flex()
                .min_w_0()
                .flex_1()
                .items_center()
                .gap_2()
                .child(file_icon_element(file_kind, px(15.0), false, cx))
                .child(
                    div()
                        .flex_none()
                        .max_w(px(180.0))
                        .truncate()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(fg)
                        .child(file_name.clone()),
                )
                .when_some(folder, |this, folder| {
                    this.child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .font_family(theme.mono_font_family.clone())
                            .text_size(px(11.0))
                            .text_color(muted_fg)
                            .child(folder),
                    )
                }),
        )
        .child(
            h_flex()
                .flex_none()
                .items_center()
                .gap_1p5()
                .when_some(line_badge, |this, badge| {
                    this.child(
                        div()
                            .flex_none()
                            .rounded(px(4.0))
                            .px_1p5()
                            .py(px(1.5))
                            .bg(accent_info.opacity(0.14))
                            .text_color(accent_info)
                            .font_family(theme.mono_font_family.clone())
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .child(badge),
                    )
                })
                .child(
                    Button::new(SharedString::from(format!("file-hover-open:{cache_key}")))
                        .xsmall()
                        .ghost()
                        .compact()
                        .label(locale::text_for(
                            locale,
                            "Open in Files",
                            "在文件面板打开",
                            "在檔案面板開啟",
                        ))
                        .icon(IconName::ExternalLink)
                        .on_click(move |_, window, cx| {
                            on_open_header(open_path.clone(), open_line, window, cx);
                        }),
                ),
        );

    let (body, footer) = match cached {
        None if loading => (render_loading_skeleton(cx), None),
        None => (render_loading_skeleton(cx), None),
        Some(FileHoverPreviewContent::Text {
            text,
            language,
            size_bytes: _,
        }) => render_text_code_body(
            &effective_target,
            &scroll_key,
            &text,
            language.as_deref(),
            locale,
            store,
            callbacks.on_open_file.clone(),
            window,
            cx,
        ),
        Some(FileHoverPreviewContent::Folder { entries, truncated }) => render_folder_body(
            &effective_target.path,
            &entries,
            truncated,
            locale,
            callbacks.on_open_file.clone(),
            cx,
        ),
        Some(FileHoverPreviewContent::Image {
            local_path,
            size_bytes,
        }) => (
            render_image_body(&file_name, local_path.as_deref(), size_bytes, locale, cx),
            None,
        ),
        Some(FileHoverPreviewContent::Binary { size_bytes }) => (
            render_meta_notice(
                IconName::File,
                locale::text_for(locale, "Binary file", "二进制文件", "二進位檔案"),
                format_byte_size(size_bytes),
                None,
                cx,
            ),
            None,
        ),
        Some(FileHoverPreviewContent::TooLarge {
            size_bytes,
            limit_bytes,
        }) => (
            render_meta_notice(
                IconName::File,
                locale::text_for(
                    locale,
                    "File too large for inline preview",
                    "文件过大，暂不支持悬浮预览",
                    "檔案過大，暫不支援懸停預覽",
                ),
                format!(
                    "{} / {}",
                    format_byte_size(size_bytes),
                    format_byte_size(limit_bytes)
                ),
                None,
                cx,
            ),
            None,
        ),
        Some(FileHoverPreviewContent::Missing) => (
            render_meta_notice(
                IconName::File,
                locale::text_for(locale, "File not found", "找不到该文件", "找不到該檔案"),
                effective_target.path.clone(),
                None,
                cx,
            ),
            None,
        ),
        Some(FileHoverPreviewContent::Error(err)) => {
            let retry = callbacks.on_retry;
            let retry_btn =
                Button::new(SharedString::from(format!("file-hover-retry:{cache_key}")))
                    .xsmall()
                    .outline()
                    .label(locale::text_for(locale, "Retry", "重试", "重試"))
                    .on_click(move |_, _, cx| retry(cx))
                    .into_any_element();
            (
                render_meta_notice(
                    IconName::TriangleAlert,
                    locale::text_for(
                        locale,
                        "Failed to load preview",
                        "预览加载失败",
                        "預覽載入失敗",
                    ),
                    err,
                    Some(retry_btn),
                    cx,
                ),
                None,
            )
        }
    };

    v_flex()
        .id(SharedString::from(format!(
            "file-hover-preview-card:{scroll_key}"
        )))
        .w(px(POPOVER_WIDTH_PX))
        .max_w(px(540.0))
        .max_h(px(POPOVER_MAX_HEIGHT_PX))
        .bg(surface)
        .text_color(fg)
        .overflow_hidden()
        .child(header)
        .child(body)
        .when_some(footer, |this, footer| this.child(footer))
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_text_code_body(
    target: &FileHoverTarget,
    scroll_key: &str,
    text: &str,
    language_hint: Option<&str>,
    locale: ResolvedLocale,
    store: &mut FileHoverPreviewStore,
    on_open_file: OpenPreviewFileCallback,
    window: &mut Window,
    cx: &mut App,
) -> (AnyElement, Option<AnyElement>) {
    let slice = slice_preview_text(text, target.range, PreviewSliceLimits::default());
    if slice.empty {
        let empty = div()
            .px_3p5()
            .py_4()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(locale::text_for(locale, "Empty file", "空文件", "空檔案"))
            .into_any_element();
        return (empty, None);
    }

    let theme = cx.theme();
    let is_dark = theme.is_dark();
    let code_bg = theme.muted.opacity(if is_dark { 0.35 } else { 0.45 });
    let fg = theme.foreground;
    let muted_fg = theme.muted_foreground;
    let accent_info = theme.info;
    let border = theme.border;
    let mono_font = theme.mono_font_family.clone();

    let line_texts: Vec<String> = slice.lines.iter().map(|line| line.text.clone()).collect();
    let highlights = store.highlight_lines(
        &target.path,
        language_hint,
        &line_texts,
        &theme.highlight_theme,
        is_dark,
    );

    let scroll_handle = store.scroll_handle(scroll_key);
    if let Some(hl) = slice.highlight
        && store.claim_initial_scroll(scroll_key)
    {
        let start_idx = hl.start.saturating_sub(slice.start_line);
        let span_rows = hl.end.saturating_sub(hl.start).saturating_add(1);
        let row_top = start_idx as f32 * CODE_ROW_LINE_HEIGHT_PX;
        let highlight_height = span_rows as f32 * CODE_ROW_LINE_HEIGHT_PX;
        let total_height = slice.lines.len() as f32 * CODE_ROW_LINE_HEIGHT_PX + 16.0;
        let max_scroll = (total_height - CODE_BODY_MAX_HEIGHT_PX).max(0.0);
        let desired = if highlight_height <= CODE_BODY_MAX_HEIGHT_PX {
            row_top - (CODE_BODY_MAX_HEIGHT_PX - highlight_height) * 0.5
        } else {
            row_top - (CODE_ROW_LINE_HEIGHT_PX * 2.5)
        };
        let scroll_top = desired.clamp(0.0, max_scroll);
        let handle = scroll_handle.clone();
        window.on_next_frame(move |_, _| {
            handle.set_offset(point(px(0.0), px(-scroll_top)));
        });
    }

    let gutter_digits = slice.end_line.to_string().len().max(2);
    let gutter_width = px((gutter_digits as f32 * 7.6 + 18.0).max(34.0));
    let highlight_bg = accent_info.opacity(if is_dark { 0.16 } else { 0.11 });

    let mut rows = Vec::with_capacity(slice.lines.len());
    for (idx, line) in slice.lines.iter().enumerate() {
        let marked = slice
            .highlight
            .is_some_and(|hl| line.number >= hl.start && line.number <= hl.end);
        let line_highlights = highlights.get(idx).cloned().unwrap_or_default();
        let display_text = if line.text.is_empty() {
            " ".to_string()
        } else {
            line.text.clone()
        };
        let code_text = if line_highlights.is_empty() {
            StyledText::new(display_text)
        } else {
            StyledText::new(display_text).with_highlights(line_highlights)
        };

        rows.push(
            h_flex()
                .w_full()
                .min_w_full()
                .items_center()
                .h(px(CODE_ROW_LINE_HEIGHT_PX))
                .pr_3()
                .when(marked, |this| {
                    this.bg(highlight_bg).border_l_2().border_color(accent_info)
                })
                .when(!marked, |this| this.pl(px(2.0)))
                .child(
                    div()
                        .w(gutter_width)
                        .flex_none()
                        .pr_2p5()
                        .pl_2()
                        .text_right()
                        .font_family(mono_font.clone())
                        .text_size(px(11.5))
                        .text_color(if marked {
                            accent_info
                        } else {
                            muted_fg.opacity(0.75)
                        })
                        .when(marked, |this| this.font_weight(FontWeight::MEDIUM))
                        .child(line.number.to_string()),
                )
                .child(
                    div()
                        .flex_none()
                        .whitespace_nowrap()
                        .font_family(mono_font.clone())
                        .text_size(px(12.0))
                        .text_color(fg)
                        .child(code_text),
                ),
        );
    }

    let body = div()
        .id(SharedString::from(format!(
            "file-hover-code-scroll:{scroll_key}"
        )))
        .w_full()
        .max_h(px(CODE_BODY_MAX_HEIGHT_PX))
        .overflow_scroll()
        .track_scroll(&scroll_handle)
        .bg(code_bg)
        .py_2()
        .child(v_flex().min_w_full().children(rows))
        .into_any_element();

    let footer = slice.truncated.then(|| {
        let summary = if slice.truncated_before || slice.truncated_after {
            let prefix = locale::text_for(locale, "Showing lines ", "仅显示第 ", "僅顯示第 ");
            let mid = locale::text_for(locale, " of ", " 行（共 ", " 行（共 ");
            let suffix = locale::text_for(locale, "", " 行）", " 行）");
            format!(
                "{prefix}{}\u{2013}{}{mid}{}{suffix}",
                slice.start_line, slice.end_line, slice.total_lines
            )
        } else {
            locale::text_for(
                locale,
                "Long lines clipped",
                "超长行已截断显示",
                "超長行已截斷顯示",
            )
            .to_string()
        };
        let open_path = target.path.clone();
        let open_line = target.range.map(|r| r.start as u32);
        h_flex()
            .w_full()
            .flex_none()
            .items_center()
            .justify_between()
            .gap_2()
            .px_3()
            .py_1p5()
            .border_t_1()
            .border_color(border.opacity(0.75))
            .bg(theme.secondary.opacity(0.45))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(11.0))
                    .text_color(muted_fg)
                    .child(summary),
            )
            .child(
                Button::new(SharedString::from(format!(
                    "file-hover-open-full:{scroll_key}"
                )))
                .xsmall()
                .ghost()
                .compact()
                .label(locale::text_for(
                    locale,
                    "Open full file",
                    "打开完整文件",
                    "開啟完整檔案",
                ))
                .on_click(move |_, window, cx| {
                    on_open_file(open_path.clone(), open_line, window, cx);
                }),
            )
            .into_any_element()
    });

    (body, footer)
}

fn render_folder_body(
    folder_path: &str,
    entries: &[FolderPreviewEntry],
    truncated: bool,
    locale: ResolvedLocale,
    on_open_file: OpenPreviewFileCallback,
    cx: &App,
) -> (AnyElement, Option<AnyElement>) {
    let theme = cx.theme();
    let muted_fg = theme.muted_foreground;
    let fg = theme.foreground;
    let hover_bg = theme.accent.opacity(0.6);

    if entries.is_empty() {
        let empty = div()
            .px_3p5()
            .py_4()
            .text_xs()
            .text_color(muted_fg)
            .child(locale::text_for(
                locale,
                "Empty folder",
                "空文件夹",
                "空資料夾",
            ))
            .into_any_element();
        return (empty, None);
    }

    let rows: Vec<AnyElement> = entries
        .iter()
        .enumerate()
        .map(|(idx, entry)| {
            let kind = if entry.is_directory {
                FileIconKind::Directory
            } else {
                file_icon_descriptor(&entry.name, FileEntryKind::File).kind
            };
            let entry_path = entry.path.clone();
            let on_open = on_open_file.clone();
            h_flex()
                .id(SharedString::from(format!(
                    "file-hover-folder-row:{folder_path}:{idx}"
                )))
                .w_full()
                .items_center()
                .gap_2()
                .px_3()
                .py_1()
                .cursor_pointer()
                .text_xs()
                .text_color(fg)
                .hover(move |style| style.bg(hover_bg))
                .on_click(move |_, window, cx| {
                    on_open(entry_path.clone(), None, window, cx);
                })
                .child(file_icon_element(kind, px(14.0), false, cx))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .child(entry.name.clone()),
                )
                .into_any_element()
        })
        .collect();

    let body = div()
        .id(SharedString::from(format!(
            "file-hover-folder-scroll:{folder_path}"
        )))
        .w_full()
        .max_h(px(CODE_BODY_MAX_HEIGHT_PX))
        .overflow_y_scroll()
        .py_1p5()
        .child(v_flex().w_full().children(rows))
        .into_any_element();

    let footer = truncated.then(|| {
        let open_dir = folder_path.to_string();
        h_flex()
            .w_full()
            .flex_none()
            .items_center()
            .justify_between()
            .gap_2()
            .px_3()
            .py_1p5()
            .border_t_1()
            .border_color(theme.border.opacity(0.75))
            .bg(theme.secondary.opacity(0.45))
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(muted_fg)
                    .child(locale::text_for(
                        locale,
                        "Showing first 100 items",
                        "仅显示前 100 项",
                        "僅顯示前 100 項",
                    )),
            )
            .child(
                Button::new(SharedString::from(format!(
                    "file-hover-folder-open:{folder_path}"
                )))
                .xsmall()
                .ghost()
                .compact()
                .label(locale::text_for(
                    locale,
                    "Open in Files",
                    "在文件面板打开",
                    "在檔案面板開啟",
                ))
                .on_click(move |_, window, cx| {
                    on_open_file(open_dir.clone(), None, window, cx);
                }),
            )
            .into_any_element()
    });

    (body, footer)
}

fn render_image_body(
    name: &str,
    local_path: Option<&Path>,
    size_bytes: u64,
    locale: ResolvedLocale,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    if let Some(path) = local_path.filter(|path| path.is_file()) {
        return v_flex()
            .w_full()
            .gap_2()
            .p_2p5()
            .child(
                div()
                    .w_full()
                    .max_h(px(240.0))
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border.opacity(0.7))
                    .bg(theme.muted.opacity(0.3))
                    .flex()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .p_2()
                    .child(
                        img(path.to_path_buf())
                            .max_h(px(224.0))
                            .max_w_full()
                            .object_fit(ObjectFit::Contain),
                    ),
            )
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(theme.muted_foreground)
                    .child(format!("{name} · {}", format_byte_size(size_bytes))),
            )
            .into_any_element();
    }
    render_meta_notice(
        IconName::File,
        locale::text_for(locale, "Image file", "图片文件", "圖片檔案"),
        format!("{name} · {}", format_byte_size(size_bytes)),
        None,
        cx,
    )
}

fn render_loading_skeleton(cx: &App) -> AnyElement {
    let bar = cx.theme().muted.opacity(0.7);
    v_flex()
        .w_full()
        .gap_2()
        .p_3()
        .child(div().h(px(10.0)).w(px(340.0)).rounded_sm().bg(bar))
        .child(div().h(px(10.0)).w(px(430.0)).rounded_sm().bg(bar))
        .child(div().h(px(10.0)).w(px(290.0)).rounded_sm().bg(bar))
        .child(div().h(px(10.0)).w(px(380.0)).rounded_sm().bg(bar))
        .child(div().h(px(10.0)).w(px(220.0)).rounded_sm().bg(bar))
        .into_any_element()
}

fn render_meta_notice(
    icon: IconName,
    title: &str,
    description: String,
    action: Option<AnyElement>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    h_flex()
        .w_full()
        .items_start()
        .gap_2p5()
        .p_3p5()
        .child(
            Icon::new(icon)
                .size(px(16.0))
                .text_color(theme.muted_foreground),
        )
        .child(
            v_flex()
                .min_w_0()
                .flex_1()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.foreground)
                        .child(title.to_string()),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(theme.muted_foreground)
                        .child(description),
                )
                .when_some(action, |this, btn| this.child(div().pt_1().child(btn))),
        )
        .into_any_element()
}

fn format_byte_size(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= MIB {
        format!("{:.1} MB", b / MIB)
    } else if b >= KIB {
        format!("{:.1} KB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

/// Reads a local file directly as a fallback when no workspace backend is attached.
pub fn read_local_file_preview(path: &Path) -> FileHoverPreviewContent {
    let Ok(meta) = std::fs::metadata(path) else {
        return FileHoverPreviewContent::Missing;
    };
    if meta.is_dir() {
        let Ok(read_dir) = std::fs::read_dir(path) else {
            return FileHoverPreviewContent::Error("Unable to read directory".to_string());
        };
        let mut folders = Vec::new();
        let mut files = Vec::new();
        for entry in read_dir.flatten() {
            let entry_path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let is_directory = entry.file_type().is_ok_and(|ft| ft.is_dir());
            let item = FolderPreviewEntry {
                path: entry_path.to_string_lossy().into_owned(),
                name,
                is_directory,
            };
            if is_directory {
                folders.push(item);
            } else {
                files.push(item);
            }
        }
        folders.sort_by_key(|a| a.name.to_lowercase());
        files.sort_by_key(|a| a.name.to_lowercase());
        let total = folders.len() + files.len();
        let truncated = total > FILE_HOVER_MAX_FOLDER_ITEMS;
        let entries = folders
            .into_iter()
            .chain(files)
            .take(FILE_HOVER_MAX_FOLDER_ITEMS)
            .collect();
        return FileHoverPreviewContent::Folder { entries, truncated };
    }

    let size_bytes = meta.len();
    if is_image_path(path) {
        return FileHoverPreviewContent::Image {
            local_path: Some(path.to_path_buf()),
            size_bytes,
        };
    }
    if size_bytes > FILE_HOVER_MAX_READ_BYTES {
        return FileHoverPreviewContent::TooLarge {
            size_bytes,
            limit_bytes: FILE_HOVER_MAX_READ_BYTES,
        };
    }
    match std::fs::read(path) {
        Ok(bytes) => {
            if bytes.iter().take(4096).any(|&b| b == 0) {
                FileHoverPreviewContent::Binary { size_bytes }
            } else {
                let text = String::from_utf8_lossy(&bytes).into_owned();
                FileHoverPreviewContent::Text {
                    text: Arc::from(text),
                    language: None,
                    size_bytes,
                }
            }
        }
        Err(err) => FileHoverPreviewContent::Error(err.to_string()),
    }
}

fn is_image_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp"
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_evicts_oldest_entries_beyond_capacity() {
        let mut store = FileHoverPreviewStore::default();
        for idx in 0..(MAX_CACHE_ENTRIES + 5) {
            let key = format!("ws\0file\0file_{idx}.rs");
            let started_gen = store.begin_load(key.clone(), false).unwrap();
            store.finish_load(
                &key,
                started_gen,
                Some(FileHoverPreviewContent::Text {
                    text: Arc::from("fn main() {}"),
                    language: Some("rust".into()),
                    size_bytes: 12,
                }),
            );
        }
        assert!(store.entries.len() <= MAX_CACHE_ENTRIES);
        assert!(store.get_fresh("ws\0file\0file_0.rs").is_none());
        assert!(
            store
                .get_fresh(&format!("ws\0file\0file_{}.rs", MAX_CACHE_ENTRIES + 4))
                .is_some()
        );
    }

    #[test]
    fn compute_line_highlights_maps_rust_tokens_into_per_line_ranges() {
        let lines = vec![
            "pub fn hello(name: &str) -> usize {".to_string(),
            "    name.len()".to_string(),
            "}".to_string(),
        ];
        let theme = HighlightTheme::default_dark();
        let highlighted = compute_line_highlights("src/lib.rs", Some("rust"), &lines, &theme);
        assert_eq!(highlighted.len(), 3);
        assert!(
            !highlighted[0].is_empty(),
            "expected syntax highlight spans on rust signature line"
        );
    }

    #[test]
    fn resolve_file_hover_anchor_defaults_downward_and_flips_upward_near_bottom() {
        use gpui::size;

        let viewport_h = px(900.0);
        // Unmeasured trigger defaults downward.
        assert_eq!(resolve_file_hover_anchor(None, viewport_h), Anchor::TopLeft);

        // Near top / middle with plenty of space below -> opens downward.
        let top_chip = Bounds::new(point(px(120.0), px(180.0)), size(px(140.0), px(22.0)));
        assert_eq!(
            resolve_file_hover_anchor(Some(top_chip), viewport_h),
            Anchor::TopLeft
        );

        let mid_chip = Bounds::new(point(px(120.0), px(460.0)), size(px(140.0), px(22.0)));
        assert_eq!(
            resolve_file_hover_anchor(Some(mid_chip), viewport_h),
            Anchor::TopLeft
        );

        // Near bottom without room below -> flips upward.
        let low_chip = Bounds::new(point(px(120.0), px(640.0)), size(px(140.0), px(22.0)));
        assert_eq!(
            resolve_file_hover_anchor(Some(low_chip), viewport_h),
            Anchor::BottomLeft
        );

        // In a very short window where neither side fits 404px, picks whichever
        // side has more space (downward when chip is in the upper half).
        let short_viewport = px(500.0);
        let upper_chip = Bounds::new(point(px(120.0), px(160.0)), size(px(140.0), px(22.0)));
        assert_eq!(
            resolve_file_hover_anchor(Some(upper_chip), short_viewport),
            Anchor::TopLeft
        );
    }
}
