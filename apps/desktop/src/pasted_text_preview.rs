//! Collapsed long-text paste persistence, hover preview snippets, and full-content
//! modal viewer for Vibex Desktop.
//!
//! When a user pastes a large block of text into a composer, the raw text is
//! persisted content-addressed under `<home>/clipboard-attachments/clipboard-paste-<sha>.txt`
//! and represented in both the composer and the sent user message as a compact
//! placeholder chip/card — keeping the conversation clean while expanding back
//! verbatim when dispatched to the agent runtime.

use std::{
    collections::{HashMap, VecDeque, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use gpui::{
    Anchor, AnyElement, App, Bounds, ClipboardItem, Context, Entity, FocusHandle, FontWeight,
    InteractiveElement as _, IntoElement as _, KeyDownEvent, MouseButton, ParentElement as _,
    Pixels, SharedString, Size, StatefulInteractiveElement as _, Styled as _, Subscription,
    WeakEntity, Window, div, prelude::FluentBuilder as _, px, relative,
};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Rope, RopeExt as _, Sizable as _,
    StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    hover_card::HoverCardState,
    input::{Editor, EditorState, Escape as InputEscape},
    v_flex,
};
use sha2::{Digest, Sha256};
use vibex_core::{
    MAX_PASTED_TEXT_ATTACHMENT_BYTES, MessageAttachment, PASTED_TEXT_ATTACHMENT_MIME_TYPE,
    VibexSessionId, decode_data_pasted_text_uri, is_pasted_text_attachment,
    read_pasted_text_attachment_content,
};
use vibex_ui::inline_token::InlineTokenKind;

use crate::{
    actions::SaveActiveFile,
    app::{VibexWorkbench, inline_tokens},
    locale::{self, ResolvedLocale},
    motion,
};

/// Minimum logical line count that collapses a pasted text block into a chip.
pub const COMPOSER_PASTE_COLLAPSE_MIN_LINES: usize = 10;

/// Minimum Unicode scalar character count that collapses a pasted text block
/// into a chip even when it has fewer than [`COMPOSER_PASTE_COLLAPSE_MIN_LINES`] lines.
pub const COMPOSER_PASTE_COLLAPSE_MIN_CHARS: usize = 700;

/// Pointer dwell before opening a pasted-text hover preview popover.
pub const PASTE_HOVER_OPEN_DELAY: Duration = Duration::from_millis(220);

/// Close grace delay so the pointer can travel into an interactive hover preview.
pub const PASTE_HOVER_CLOSE_DELAY: Duration = Duration::from_millis(200);

const HOVER_PREVIEW_MAX_LINES: usize = 14;
const HOVER_PREVIEW_MAX_LINE_CHARS: usize = 110;
const HOVER_PREVIEW_MAX_TOTAL_CHARS: usize = 1_100;
const SUMMARY_LINE_MAX_CHARS: usize = 72;
const PREVIEW_CACHE_MAX_ENTRIES: usize = 32;
const HOVER_CARD_WIDTH_PX: f32 = 460.0;
const HOVER_CARD_MAX_HEIGHT_PX: f32 = 340.0;
const HOVER_CARD_GAP_PX: f32 = 6.0;
const HOVER_CARD_VIEWPORT_MARGIN_PX: f32 = 12.0;
const MODAL_MIN_WIDTH_PX: f32 = 420.0;
const MODAL_MAX_WIDTH_PX: f32 = 860.0;
const MODAL_MIN_HEIGHT_PX: f32 = 320.0;
const MODAL_MAX_HEIGHT_PX: f32 = 680.0;

/// Basic size metrics of a pasted text block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PastedTextStats {
    pub lines: usize,
    pub chars: usize,
    pub bytes: usize,
}

/// Counts logical lines, Unicode scalar characters, and UTF-8 bytes of `text`.
///
/// Treats `\r\n`, `\n`, and bare `\r` uniformly as line breaks and ignores one
/// trailing line terminator so copying 10 full lines ending in `\n` reports 10
/// lines rather than 11.
pub fn pasted_text_stats(text: &str) -> PastedTextStats {
    let bytes = text.len();
    let chars = text.chars().count();
    let lines = count_logical_lines(text);
    PastedTextStats {
        lines,
        chars,
        bytes,
    }
}

fn strip_one_trailing_newline(text: &str) -> &str {
    if let Some(stripped) = text.strip_suffix("\r\n") {
        stripped
    } else if let Some(stripped) = text.strip_suffix('\n') {
        stripped
    } else if let Some(stripped) = text.strip_suffix('\r') {
        stripped
    } else {
        text
    }
}

fn iter_logical_lines(text: &str) -> impl Iterator<Item = &str> {
    struct LogicalLines<'a> {
        rest: &'a str,
        finished: bool,
    }

    impl<'a> Iterator for LogicalLines<'a> {
        type Item = &'a str;

        fn next(&mut self) -> Option<Self::Item> {
            if self.finished {
                return None;
            }
            let bytes = self.rest.as_bytes();
            let mut idx = 0;
            while idx < bytes.len() {
                match bytes[idx] {
                    b'\n' => {
                        let line = &self.rest[..idx];
                        self.rest = &self.rest[idx + 1..];
                        return Some(line);
                    }
                    b'\r' => {
                        let line = &self.rest[..idx];
                        let advance = if bytes.get(idx + 1) == Some(&b'\n') {
                            2
                        } else {
                            1
                        };
                        self.rest = &self.rest[idx + advance..];
                        return Some(line);
                    }
                    _ => idx += 1,
                }
            }
            self.finished = true;
            Some(self.rest)
        }
    }

    let trimmed = strip_one_trailing_newline(text);
    LogicalLines {
        rest: trimmed,
        finished: text.is_empty(),
    }
}

fn count_logical_lines(text: &str) -> usize {
    if text.is_empty() {
        return 0;
    }
    iter_logical_lines(text).count().max(1)
}

/// Whether `text` is long enough to collapse into an inline pasted-text placeholder block.
pub fn should_collapse_pasted_text(text: &str) -> bool {
    if text.is_empty() || text.len() > MAX_PASTED_TEXT_ATTACHMENT_BYTES || text.trim().is_empty() {
        return false;
    }
    let stats = pasted_text_stats(text);
    stats.lines >= COMPOSER_PASTE_COLLAPSE_MIN_LINES
        || stats.chars >= COMPOSER_PASTE_COLLAPSE_MIN_CHARS
}

/// Formats a compact human-readable byte size (`512 B`, `2.4 KB`, `1.2 MB`).
pub fn format_compact_bytes(bytes: usize) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        let kb = bytes as f64 / 1024.0;
        if kb >= 100.0 {
            format!("{} KB", kb.round() as usize)
        } else {
            format!("{kb:.1} KB")
        }
    } else {
        format!("{bytes} B")
    }
}

/// Counts logical lines, Unicode scalar characters, and UTF-8 bytes of a [`Rope`]
/// in O(1) without materializing a contiguous `String`.
pub fn rope_pasted_text_stats(rope: &Rope) -> PastedTextStats {
    let bytes = rope.len();
    if bytes == 0 {
        return PastedTextStats {
            lines: 0,
            chars: 0,
            bytes: 0,
        };
    }
    let chars = rope.len_chars();
    let ends_with_newline = matches!(rope.chars_at(bytes).reversed().next(), Some('\n' | '\r'));
    let raw_lines = rope.lines_len();
    let lines = if ends_with_newline {
        raw_lines.saturating_sub(1).max(1)
    } else {
        raw_lines.max(1)
    };
    PastedTextStats {
        lines,
        chars,
        bytes,
    }
}

/// Checks whether a [`Rope`] has the exact UTF-8 contents of `expected` without allocating.
pub fn rope_equals_str(rope: &Rope, expected: &str) -> bool {
    if rope.len() != expected.len() {
        return false;
    }
    let mut rest = expected.as_bytes();
    for chunk in rope.chunks() {
        let bytes = chunk.as_bytes();
        if !rest.starts_with(bytes) {
            return false;
        }
        rest = &rest[bytes.len()..];
    }
    rest.is_empty()
}

/// Compact localized label drawn inside a pasted-text chip or attachment card.
pub fn pasted_text_attachment_label(text: &str, locale: ResolvedLocale) -> String {
    pasted_text_attachment_label_for_stats(pasted_text_stats(text), locale)
}

/// Compact localized label computed directly from pre-measured [`PastedTextStats`].
pub fn pasted_text_attachment_label_for_stats(
    stats: PastedTextStats,
    locale: ResolvedLocale,
) -> String {
    if stats.lines > 1 {
        match locale {
            ResolvedLocale::ZhCn => format!("粘贴文本 · {} 行", stats.lines),
            ResolvedLocale::ZhTw => format!("貼上文字 · {} 行", stats.lines),
            _ => format!("Pasted · {} lines", stats.lines),
        }
    } else {
        match locale {
            ResolvedLocale::ZhCn => format!("粘贴文本 · {} 字", stats.chars),
            ResolvedLocale::ZhTw => format!("貼上文字 · {} 字", stats.chars),
            _ => format!("Pasted · {} chars", stats.chars),
        }
    }
}

/// Compact metadata line (`42 lines · 1280 chars · 2.4 KB`).
pub fn pasted_text_meta_summary(stats: PastedTextStats, locale: ResolvedLocale) -> String {
    let bytes = format_compact_bytes(stats.bytes);
    match locale {
        ResolvedLocale::ZhCn => format!("{} 行 · {} 字 · {bytes}", stats.lines, stats.chars),
        ResolvedLocale::ZhTw => format!("{} 行 · {} 字 · {bytes}", stats.lines, stats.chars),
        _ => {
            let line_word = if stats.lines == 1 { "line" } else { "lines" };
            format!(
                "{} {line_word} · {} chars · {bytes}",
                stats.lines, stats.chars
            )
        }
    }
}

/// Writes UTF-8 pasted text into the content-addressed `clipboard-attachments`
/// bucket atomically and returns its file path.
pub fn persist_clipboard_pasted_text(root: &Path, text: &str) -> std::io::Result<PathBuf> {
    static TEMP_NONCE: AtomicU64 = AtomicU64::new(0);

    let bytes = text.as_bytes();
    if bytes.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "clipboard pasted text is empty",
        ));
    }
    if bytes.len() > MAX_PASTED_TEXT_ATTACHMENT_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "clipboard pasted text exceeds 8 MiB",
        ));
    }
    std::fs::create_dir_all(root)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700));
    }
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    let destination = root.join(format!("clipboard-paste-{hex}.txt"));
    let already_persisted = std::fs::symlink_metadata(&destination)
        .ok()
        .is_some_and(|meta| meta.is_file() && meta.len() == bytes.len() as u64);
    if !already_persisted {
        let nonce = TEMP_NONCE.fetch_add(1, Ordering::Relaxed);
        let temporary = root.join(format!(
            ".clipboard-paste-{hex}-{}-{nonce}.tmp",
            std::process::id()
        ));
        if let Err(error) = std::fs::write(&temporary, bytes) {
            let _ = std::fs::remove_file(&temporary);
            return Err(error);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let _ = std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o600));
        }
        if let Err(error) = std::fs::rename(&temporary, &destination) {
            let _ = std::fs::remove_file(&temporary);
            if !destination.is_file() {
                return Err(error);
            }
        }
    }
    Ok(destination)
}

fn local_path_from_uri(uri: &str) -> Option<String> {
    let trimmed = uri.trim();
    if trimmed.is_empty()
        || vibex_core::is_data_uri(trimmed)
        || trimmed.starts_with(vibex_core::INLINE_ATTACHMENT_URI_PREFIX)
        || trimmed.starts_with(vibex_core::UI_SURFACE_QUOTE_URI_PREFIX)
    {
        return None;
    }
    if let Some(decoded) = vibex_core::local_path_string_from_file_uri(trimmed) {
        return Some(decoded);
    }
    Path::new(trimmed)
        .is_absolute()
        .then(|| trimmed.to_string())
}

/// Resolves a pasted-text attachment to a local file path, materializing an
/// inline `data:` URI into `clipboard_bucket` when needed.
pub fn message_attachment_pasted_text_file(
    attachment: &MessageAttachment,
    clipboard_bucket: Option<&Path>,
) -> Option<PathBuf> {
    if !is_pasted_text_attachment(attachment) {
        return None;
    }
    let uri = attachment.uri.as_deref()?;
    if let Some(path) = local_path_from_uri(uri) {
        return Some(PathBuf::from(path));
    }
    let text = decode_data_pasted_text_uri(uri)?;
    persist_clipboard_pasted_text(clipboard_bucket?, &text).ok()
}

/// Bounded, pre-sliced preview snippet cached for hover popovers and card
/// descriptions without retaining multi-megabyte payloads in memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PastedTextPreviewSnippet {
    pub stats: PastedTextStats,
    pub summary_line: String,
    pub preview_lines: Vec<String>,
    pub hidden_lines: usize,
    pub truncated: bool,
}

fn truncate_chars_with_ellipsis(text: &str, max_chars: usize) -> (String, bool) {
    let mut out = String::new();
    let mut truncated = false;
    for (count, ch) in text.chars().enumerate() {
        if count >= max_chars {
            truncated = true;
            break;
        }
        out.push(ch);
    }
    if truncated {
        out.push('…');
    }
    (out, truncated)
}

/// Builds a bounded preview snippet from full pasted text.
pub fn snippet_from_text(text: &str) -> PastedTextPreviewSnippet {
    let stats = pasted_text_stats(text);
    let summary_line = iter_logical_lines(text)
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| truncate_chars_with_ellipsis(line, SUMMARY_LINE_MAX_CHARS).0)
        .unwrap_or_default();

    let mut preview_lines = Vec::with_capacity(HOVER_PREVIEW_MAX_LINES);
    let mut total_chars = 0usize;
    let mut truncated = false;

    for (idx, line) in iter_logical_lines(text).enumerate() {
        if idx >= HOVER_PREVIEW_MAX_LINES {
            truncated = true;
            break;
        }
        let remaining = HOVER_PREVIEW_MAX_TOTAL_CHARS.saturating_sub(total_chars);
        if remaining == 0 {
            truncated = true;
            break;
        }
        let line_limit = HOVER_PREVIEW_MAX_LINE_CHARS.min(remaining);
        let (sliced, line_cut) = truncate_chars_with_ellipsis(line, line_limit);
        total_chars = total_chars.saturating_add(sliced.chars().count());
        truncated |= line_cut;
        preview_lines.push(sliced);
        if total_chars >= HOVER_PREVIEW_MAX_TOTAL_CHARS {
            if idx + 1 < stats.lines {
                truncated = true;
            }
            break;
        }
    }

    let hidden_lines = stats.lines.saturating_sub(preview_lines.len());
    if hidden_lines > 0 {
        truncated = true;
    }

    PastedTextPreviewSnippet {
        stats,
        summary_line,
        preview_lines,
        hidden_lines,
        truncated,
    }
}

fn cache_key_for_uri(uri: &str) -> String {
    let trimmed = uri.trim();
    if vibex_core::is_data_uri(trimmed) {
        let mut hasher = DefaultHasher::new();
        let bytes = trimmed.as_bytes();
        bytes.len().hash(&mut hasher);
        bytes[..bytes.len().min(256)].hash(&mut hasher);
        bytes[bytes.len().saturating_sub(256)..].hash(&mut hasher);
        format!("data:{}:{:016x}", bytes.len(), hasher.finish())
    } else {
        trimmed.to_string()
    }
}

/// Bounded LRU cache of lightweight pasted-text preview snippets.
#[derive(Default)]
pub struct PastedTextPreviewCache {
    entries: HashMap<String, PastedTextPreviewSnippet>,
    order: VecDeque<String>,
}

impl PastedTextPreviewCache {
    fn touch_or_insert(&mut self, key: String, snippet: PastedTextPreviewSnippet) {
        self.order.retain(|existing| existing != &key);
        self.order.push_back(key.clone());
        self.entries.insert(key, snippet);
        while self.entries.len() > PREVIEW_CACHE_MAX_ENTRIES {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
            } else {
                break;
            }
        }
    }

    fn touch_existing(&mut self, key: &str) -> Option<&PastedTextPreviewSnippet> {
        if !self.entries.contains_key(key) {
            return None;
        }
        self.order.retain(|existing| existing != key);
        self.order.push_back(key.to_string());
        self.entries.get(key)
    }

    /// Seeds the cache immediately when text is pasted so the very first hover
    /// renders without even one disk read.
    pub fn insert_for_path(&mut self, path: &Path, text: &str) {
        let key = path.to_string_lossy().into_owned();
        self.touch_or_insert(key, snippet_from_text(text));
    }

    /// Returns the cached preview snippet for a local file path, loading it on miss.
    pub fn get_or_load_path(&mut self, path: &Path) -> Option<PastedTextPreviewSnippet> {
        let key = path.to_string_lossy().into_owned();
        if let Some(snippet) = self.touch_existing(&key) {
            return Some(snippet.clone());
        }
        let attachment = MessageAttachment {
            label: String::new(),
            mime_type: Some(PASTED_TEXT_ATTACHMENT_MIME_TYPE.to_string()),
            uri: Some(key.clone()),
            inline_text_offset: None,
        };
        let text = read_pasted_text_attachment_content(&attachment)?;
        let snippet = snippet_from_text(&text);
        self.touch_or_insert(key, snippet.clone());
        Some(snippet)
    }

    /// Returns the cached preview snippet for a [`MessageAttachment`], loading it on miss.
    pub fn get_or_load_attachment(
        &mut self,
        attachment: &MessageAttachment,
    ) -> Option<PastedTextPreviewSnippet> {
        if !is_pasted_text_attachment(attachment) {
            return None;
        }
        let uri = attachment.uri.as_deref()?.trim();
        if uri.is_empty() || uri.starts_with(vibex_core::INLINE_ATTACHMENT_URI_PREFIX) {
            return None;
        }
        let key = local_path_from_uri(uri).unwrap_or_else(|| cache_key_for_uri(uri));
        if let Some(snippet) = self.touch_existing(&key) {
            return Some(snippet.clone());
        }
        let text = read_pasted_text_attachment_content(attachment)?;
        let snippet = snippet_from_text(&text);
        self.touch_or_insert(key, snippet.clone());
        Some(snippet)
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }
}

/// Identifies the composer buffer that owns a pasted-text attachment so the
/// full-content modal can save edits back to it (and, for inline composer chips,
/// expand the text directly into the input).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComposerPasteTarget {
    MainComposer {
        session_id: Option<VibexSessionId>,
        attachment_id: String,
    },
    NewSession {
        attachment_id: String,
    },
    UserMessageEdit {
        attachment_id: String,
    },
    QueueEdit {
        attachment_id: String,
    },
    BotComposer {
        scope_key: String,
        index: usize,
        original_uri: Option<String>,
    },
}

impl ComposerPasteTarget {
    /// Whether this target represents an inline composer marker that can be
    /// expanded verbatim back into its text buffer.
    pub fn supports_expand(&self) -> bool {
        !matches!(self, Self::BotComposer { .. })
    }
}

/// Active state of the full-content pasted-text viewer/editor modal.
pub struct PastedTextPreviewState {
    pub label: String,
    pub original_content: String,
    pub content: String,
    pub stats: PastedTextStats,
    pub target: Option<ComposerPasteTarget>,
    pub editor: Option<Entity<EditorState>>,
    pub editor_subscription: Option<Subscription>,
    pub focus_handle: FocusHandle,
    pub soft_wrap: bool,
    pub copied: bool,
    pub dirty: bool,
    pub save_error: Option<String>,
}

impl PastedTextPreviewState {
    pub fn new(
        label: String,
        content: String,
        target: Option<ComposerPasteTarget>,
        focus_handle: FocusHandle,
    ) -> Self {
        let stats = pasted_text_stats(&content);
        Self {
            label,
            original_content: content.clone(),
            content,
            stats,
            target,
            editor: None,
            editor_subscription: None,
            focus_handle,
            soft_wrap: true,
            copied: false,
            dirty: false,
            save_error: None,
        }
    }

    pub fn editable(&self) -> bool {
        self.target.is_some()
    }

    pub fn can_expand(&self) -> bool {
        self.target
            .as_ref()
            .is_some_and(ComposerPasteTarget::supports_expand)
    }

    pub fn validation_error(&self, locale: ResolvedLocale) -> Option<String> {
        if self.stats.bytes == 0 {
            Some(
                locale::text_for(
                    locale,
                    "Content cannot be empty",
                    "内容不能为空",
                    "內容不能為空",
                )
                .to_string(),
            )
        } else if self.stats.bytes > MAX_PASTED_TEXT_ATTACHMENT_BYTES {
            Some(
                locale::text_for(
                    locale,
                    "Content exceeds 8 MB limit",
                    "内容超过 8 MB 限制",
                    "內容超過 8 MB 限制",
                )
                .to_string(),
            )
        } else {
            self.save_error.clone()
        }
    }

    pub fn can_save(&self) -> bool {
        self.editable()
            && self.dirty
            && self.stats.bytes > 0
            && self.stats.bytes <= MAX_PASTED_TEXT_ATTACHMENT_BYTES
    }

    /// Synchronizes live header metrics, dirty state, and editable title from the
    /// editor's underlying [`Rope`] without cloning the full buffer.
    pub fn sync_from_rope(&mut self, rope: &Rope, locale: ResolvedLocale) {
        self.stats = rope_pasted_text_stats(rope);
        self.dirty = self.editable() && !rope_equals_str(rope, &self.original_content);
        if self.editable() {
            self.label = pasted_text_attachment_label_for_stats(self.stats, locale);
        }
        self.copied = false;
        self.save_error = None;
    }
}

/// Picks a popover anchor that keeps the preview card inside the window both
/// vertically and horizontally.
pub fn resolve_pasted_text_hover_anchor(
    trigger_bounds: Option<Bounds<Pixels>>,
    viewport: Size<Pixels>,
    prefer_right: bool,
) -> Anchor {
    let Some(bounds) = trigger_bounds else {
        return if prefer_right {
            Anchor::TopRight
        } else {
            Anchor::TopLeft
        };
    };
    let margin = px(HOVER_CARD_VIEWPORT_MARGIN_PX);
    let required_h = px(HOVER_CARD_MAX_HEIGHT_PX + HOVER_CARD_GAP_PX);
    let available_below = (viewport.height - bounds.bottom() - margin).max(px(0.0));
    let available_above = (bounds.top() - margin).max(px(0.0));
    let open_down = available_below >= required_h || available_below >= available_above;

    let required_w = px(HOVER_CARD_WIDTH_PX);
    let room_right = (viewport.width - bounds.left() - margin).max(px(0.0));
    let room_left = (bounds.right() - margin).max(px(0.0));
    let align_right = if prefer_right {
        room_left >= required_w || room_left >= room_right
    } else {
        room_right < required_w && room_left > room_right
    };

    match (open_down, align_right) {
        (true, false) => Anchor::TopLeft,
        (true, true) => Anchor::TopRight,
        (false, false) => Anchor::BottomLeft,
        (false, true) => Anchor::BottomRight,
    }
}

/// Renders a compact non-interactive hover preview card suitable for GPUI
/// `Tooltip::element` (used on composer and queued-message chips so hovering
/// never steals keyboard focus from the textarea).
pub fn render_pasted_text_tooltip_body(
    label: &str,
    snippet: Option<&PastedTextPreviewSnippet>,
    locale: ResolvedLocale,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let is_dark = theme.is_dark();
    let accent = inline_tokens::inline_token_color(InlineTokenKind::Paste, cx);
    let code_bg = theme.muted.opacity(if is_dark { 0.40 } else { 0.50 });
    let mono_font = theme.mono_font_family.clone();

    let header_stats = snippet
        .map(|s| pasted_text_meta_summary(s.stats, locale))
        .unwrap_or_default();

    let body = match snippet {
        Some(snippet) if !snippet.preview_lines.is_empty() => {
            let mut lines_box = v_flex().w_full().gap(px(2.0));
            for line in &snippet.preview_lines {
                let text = if line.is_empty() {
                    " ".to_string()
                } else {
                    line.clone()
                };
                lines_box = lines_box.child(
                    div()
                        .w_full()
                        .truncate()
                        .font_family(mono_font.clone())
                        .text_size(px(11.5))
                        .line_height(px(17.0))
                        .text_color(theme.popover_foreground)
                        .child(text),
                );
            }
            div()
                .w_full()
                .rounded(px(6.0))
                .border_1()
                .border_color(theme.border.opacity(0.65))
                .bg(code_bg)
                .px_2p5()
                .py_2()
                .overflow_hidden()
                .child(lines_box)
                .into_any_element()
        }
        _ => div()
            .w_full()
            .rounded(px(6.0))
            .bg(code_bg)
            .px_2p5()
            .py_2()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(locale::text_for(
                locale,
                "Click to view full pasted content",
                "点击查看完整粘贴内容",
                "點擊查看完整貼上內容",
            ))
            .into_any_element(),
    };

    let footer_left = snippet.and_then(|s| {
        if s.hidden_lines > 0 {
            Some(match locale {
                ResolvedLocale::ZhCn => format!("还有 {} 行", s.hidden_lines),
                ResolvedLocale::ZhTw => format!("還有 {} 行", s.hidden_lines),
                _ => format!("+{} more lines", s.hidden_lines),
            })
        } else if s.truncated {
            Some(
                locale::text_for(locale, "Preview truncated", "已截断预览", "已截斷預覽")
                    .to_string(),
            )
        } else {
            None
        }
    });

    // Outer `Tooltip` already paints `theme.tokens.popover`; keep the inner
    // body transparent so translucent frosted tooltips do not double-composite.
    v_flex()
        .w(px(420.0))
        .max_w(px(460.0))
        .gap_2()
        .p_2p5()
        .rounded(px(10.0))
        .text_color(theme.popover_foreground)
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    h_flex()
                        .min_w_0()
                        .flex_1()
                        .items_center()
                        .gap_1p5()
                        .child(
                            Icon::new(IconName::Copy)
                                .size(px(13.0))
                                .flex_none()
                                .text_color(accent),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.popover_foreground)
                                .child(label.to_string()),
                        ),
                )
                .when(!header_stats.is_empty(), |this| {
                    this.child(
                        div()
                            .flex_none()
                            .text_size(px(11.0))
                            .text_color(theme.muted_foreground)
                            .child(header_stats),
                    )
                }),
        )
        .child(body)
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap_2()
                .text_size(px(11.0))
                .text_color(theme.muted_foreground)
                .child(div().child(footer_left.unwrap_or_default()))
                .child(div().child(locale::text_for(
                    locale,
                    "Click to view full content",
                    "点击查看完整内容",
                    "點擊查看完整內容",
                ))),
        )
        .into_any_element()
}

/// Callback invoked by action buttons inside a pasted-text hover preview card.
pub type PastedTextHoverAction = Arc<dyn Fn(&mut Window, &mut App) + Send + Sync>;

/// Interactive `HoverCard` content for a user-message pasted-text chip or strip
/// card, supporting scrollable preview, one-click Copy, and View Full modal.
#[allow(clippy::too_many_arguments)]
pub fn render_pasted_text_hover_card_content(
    card_id: &str,
    label: &str,
    snippet: Option<&PastedTextPreviewSnippet>,
    _hover_card: WeakEntity<HoverCardState>,
    locale: ResolvedLocale,
    on_copy: PastedTextHoverAction,
    on_open_full: PastedTextHoverAction,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let is_dark = theme.is_dark();
    let accent = inline_tokens::inline_token_color(InlineTokenKind::Paste, cx);
    let code_bg = theme.muted.opacity(if is_dark { 0.36 } else { 0.46 });
    let mono_font = theme.mono_font_family.clone();

    let header_stats = snippet
        .map(|s| pasted_text_meta_summary(s.stats, locale))
        .unwrap_or_default();

    let body = match snippet {
        Some(snippet) if !snippet.preview_lines.is_empty() => {
            let gutter_digits = snippet.preview_lines.len().to_string().len().max(2);
            let gutter_width = px((gutter_digits as f32 * 7.2 + 14.0).max(28.0));
            let mut rows = Vec::with_capacity(snippet.preview_lines.len());
            for (idx, line) in snippet.preview_lines.iter().enumerate() {
                let text = if line.is_empty() {
                    " ".to_string()
                } else {
                    line.clone()
                };
                rows.push(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .items_start()
                        .gap_1p5()
                        .child(
                            div()
                                .w(gutter_width)
                                .flex_none()
                                .text_right()
                                .font_family(mono_font.clone())
                                .text_size(px(11.0))
                                .line_height(px(18.0))
                                .text_color(theme.muted_foreground.opacity(0.70))
                                .child((idx + 1).to_string()),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .font_family(mono_font.clone())
                                .text_size(px(11.5))
                                .line_height(px(18.0))
                                .text_color(theme.popover_foreground)
                                .child(text),
                        ),
                );
            }
            div()
                .id(SharedString::from(format!("paste-hover-scroll:{card_id}")))
                .w_full()
                .max_h(px(236.0))
                .overflow_y_scroll()
                .bg(code_bg)
                .px_2p5()
                .py_2()
                .child(v_flex().w_full().gap(px(1.0)).children(rows))
                .into_any_element()
        }
        _ => div()
            .w_full()
            .bg(code_bg)
            .px_3()
            .py_3()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(locale::text_for(
                locale,
                "Preview unavailable. Click to inspect content.",
                "暂无预览，点击查看内容。",
                "暫無預覽，點擊查看內容。",
            ))
            .into_any_element(),
    };

    let footer_note = snippet.and_then(|s| {
        if s.hidden_lines > 0 {
            Some(match locale {
                ResolvedLocale::ZhCn => format!("还有 {} 行", s.hidden_lines),
                ResolvedLocale::ZhTw => format!("還有 {} 行", s.hidden_lines),
                _ => format!("+{} more lines", s.hidden_lines),
            })
        } else if s.truncated {
            Some(
                locale::text_for(locale, "Preview truncated", "已截断预览", "已截斷預覽")
                    .to_string(),
            )
        } else {
            None
        }
    });

    // Outer `HoverCard` already paints `.popover_style(cx)`; keep the inner
    // content container transparent so frosted glass does not double-composite.
    v_flex()
        .id(SharedString::from(format!("paste-hover-card:{card_id}")))
        .w(px(HOVER_CARD_WIDTH_PX))
        .max_w(px(480.0))
        .max_h(px(HOVER_CARD_MAX_HEIGHT_PX))
        .overflow_hidden()
        .rounded(px(10.0))
        .text_color(theme.popover_foreground)
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap_2()
                .px_3()
                .py_2()
                .border_b_1()
                .border_color(theme.border.opacity(0.8))
                .child(
                    h_flex()
                        .min_w_0()
                        .flex_1()
                        .items_center()
                        .gap_1p5()
                        .child(
                            Icon::new(IconName::Copy)
                                .size(px(13.5))
                                .flex_none()
                                .text_color(accent),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.popover_foreground)
                                .child(label.to_string()),
                        ),
                )
                .when(!header_stats.is_empty(), |this| {
                    this.child(
                        div()
                            .flex_none()
                            .text_size(px(11.0))
                            .text_color(theme.muted_foreground)
                            .child(header_stats),
                    )
                }),
        )
        .child(body)
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap_2()
                .px_3()
                .py_1p5()
                .border_t_1()
                .border_color(theme.border.opacity(0.8))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(11.0))
                        .text_color(theme.muted_foreground)
                        .child(footer_note.unwrap_or_default()),
                )
                .child(
                    h_flex()
                        .flex_none()
                        .items_center()
                        .gap_1()
                        .child(
                            Button::new(SharedString::from(format!("paste-hover-copy:{card_id}")))
                                .xsmall()
                                .ghost()
                                .compact()
                                .icon(IconName::Copy)
                                .label(locale::text_for(locale, "Copy", "复制", "複製"))
                                .on_click(move |_, window, cx| {
                                    cx.stop_propagation();
                                    on_copy(window, cx);
                                }),
                        )
                        .child(
                            Button::new(SharedString::from(format!("paste-hover-full:{card_id}")))
                                .xsmall()
                                .outline()
                                .compact()
                                .label(locale::text_for(
                                    locale,
                                    "View full",
                                    "查看完整内容",
                                    "查看完整內容",
                                ))
                                .on_click(move |_, window, cx| {
                                    cx.stop_propagation();
                                    on_open_full(window, cx);
                                }),
                        ),
                ),
        )
        .into_any_element()
}

/// Renders the centered full-content pasted-text modal overlay when open.
pub fn render_pasted_text_preview_overlay(
    workbench: &mut VibexWorkbench,
    window: &mut Window,
    cx: &mut Context<VibexWorkbench>,
) -> Option<AnyElement> {
    workbench.pasted_text_preview.as_ref()?;

    // Ensure the virtualized EditorState is initialized (windowed open paths
    // create it upfront; windowless paths such as Bot mode initialize lazily here).
    let editor = workbench.ensure_pasted_text_preview_editor(window, cx)?;

    let preview = workbench.pasted_text_preview.as_ref()?;
    let locale = locale::current_locale();
    let viewport = window.viewport_size();
    let modal_width =
        (f32::from(viewport.width) - 64.0).clamp(MODAL_MIN_WIDTH_PX, MODAL_MAX_WIDTH_PX);
    let modal_height =
        (f32::from(viewport.height) - 96.0).clamp(MODAL_MIN_HEIGHT_PX, MODAL_MAX_HEIGHT_PX);

    let title = preview.label.clone();
    let meta = pasted_text_meta_summary(preview.stats, locale);
    let soft_wrap = preview.soft_wrap;
    let copied = preview.copied;
    let editable = preview.editable();
    let dirty = preview.dirty;
    let can_expand = preview.can_expand();
    let can_save = preview.can_save();
    let is_empty = preview.stats.bytes == 0;
    let validation_error = editable.then(|| preview.validation_error(locale)).flatten();
    let focus_handle = preview.focus_handle.clone();
    let accent = inline_tokens::inline_token_color(InlineTokenKind::Paste, cx);
    let theme = cx.theme();
    let footer_hint = if cfg!(target_os = "macos") {
        locale::text_for(
            locale,
            "Editable · ⌘S Save · Esc Cancel",
            "可直接编辑 · ⌘S 保存 · Esc 取消",
            "可直接編輯 · ⌘S 儲存 · Esc 取消",
        )
    } else {
        locale::text_for(
            locale,
            "Editable · Ctrl+S Save · Esc Cancel",
            "可直接编辑 · Ctrl+S 保存 · Esc 取消",
            "可直接編輯 · Ctrl+S 儲存 · Esc 取消",
        )
    };

    let card = v_flex()
        .id("pasted-text-preview-dialog")
        .track_focus(&focus_handle)
        .w(px(modal_width))
        .h(px(modal_height))
        .max_w_full()
        .max_h_full()
        .overflow_hidden()
        .rounded(px(12.0))
        .border_1()
        .border_color(theme.border)
        .bg(theme.popover)
        .text_color(theme.popover_foreground)
        .shadow_xl()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        })
        .on_action(cx.listener(|this, _: &InputEscape, window, cx| {
            this.close_pasted_text_preview(Some(window), cx);
            cx.stop_propagation();
        }))
        .on_action(cx.listener(|this, _: &SaveActiveFile, window, cx| {
            this.save_active_pasted_text_preview(Some(window), cx);
            cx.stop_propagation();
        }))
        .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
            if event.keystroke.key.eq_ignore_ascii_case("escape") {
                this.close_pasted_text_preview(Some(window), cx);
                cx.stop_propagation();
            } else if event.keystroke.modifiers.secondary(cx)
                && !event.keystroke.modifiers.alt
                && !event.keystroke.modifiers.shift
                && event.keystroke.key.eq_ignore_ascii_case("s")
            {
                this.save_active_pasted_text_preview(Some(window), cx);
                cx.stop_propagation();
            }
        }))
        // Header
        .child(
            h_flex()
                .w_full()
                .flex_none()
                .items_center()
                .justify_between()
                .gap_3()
                .px_4()
                .py_3()
                .border_b_1()
                .border_color(theme.border)
                .child(
                    h_flex()
                        .min_w_0()
                        .flex_1()
                        .items_center()
                        .gap_2p5()
                        .child(
                            div()
                                .flex_none()
                                .size(px(28.0))
                                .rounded(px(7.0))
                                .bg(accent.opacity(0.14))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(Icon::new(IconName::Copy).size(px(14.0)).text_color(accent)),
                        )
                        .child(
                            v_flex()
                                .min_w_0()
                                .flex_1()
                                .gap(px(1.0))
                                .child(
                                    h_flex()
                                        .min_w_0()
                                        .items_center()
                                        .gap_1p5()
                                        .child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .text_sm()
                                                .font_semibold()
                                                .text_color(theme.popover_foreground)
                                                .child(title),
                                        )
                                        .when(dirty, |this| {
                                            this.child(
                                                div()
                                                    .flex_none()
                                                    .px_1p5()
                                                    .py_0p5()
                                                    .rounded(px(4.0))
                                                    .bg(theme.secondary)
                                                    .text_size(px(11.0))
                                                    .line_height(px(14.0))
                                                    .text_color(theme.secondary_foreground)
                                                    .child(locale::text_for(
                                                        locale,
                                                        "Unsaved",
                                                        "未保存",
                                                        "未儲存",
                                                    )),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(meta),
                                ),
                        ),
                )
                .child(
                    h_flex()
                        .flex_none()
                        .items_center()
                        .gap_1p5()
                        .child(
                            Button::new("pasted-text-preview-wrap")
                                .xsmall()
                                .map(|btn| {
                                    if soft_wrap {
                                        btn.secondary()
                                    } else {
                                        btn.ghost()
                                    }
                                })
                                .label(locale::text_for(locale, "Wrap", "自动换行", "自動換行"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.toggle_pasted_text_preview_wrap(window, cx);
                                })),
                        )
                        .when(can_expand, |this| {
                            this.child(
                                Button::new("pasted-text-preview-expand")
                                    .xsmall()
                                    .outline()
                                    .disabled(is_empty)
                                    .label(locale::text_for(
                                        locale,
                                        "Expand to input",
                                        "展开到输入框",
                                        "展開到輸入框",
                                    ))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.expand_active_pasted_text_into_composer(window, cx);
                                    })),
                            )
                        })
                        .child(
                            Button::new("pasted-text-preview-copy")
                                .xsmall()
                                .disabled(is_empty)
                                .map(|btn| {
                                    if copied {
                                        if editable {
                                            btn.secondary()
                                        } else {
                                            btn.primary()
                                        }
                                    } else {
                                        btn.outline()
                                    }
                                })
                                .icon(if copied {
                                    IconName::Check
                                } else {
                                    IconName::Copy
                                })
                                .label(if copied {
                                    locale::text_for(locale, "Copied", "已复制", "已複製")
                                } else {
                                    locale::text_for(locale, "Copy", "复制", "複製")
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.copy_active_pasted_text_preview(cx);
                                })),
                        )
                        .child(
                            Button::new("pasted-text-preview-close")
                                .xsmall()
                                .ghost()
                                .compact()
                                .size(px(26.0))
                                .icon(IconName::Close)
                                .tooltip(locale::text_for(locale, "Close", "关闭", "關閉"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.close_pasted_text_preview(Some(window), cx);
                                })),
                        ),
                ),
        )
        // Virtualized full text body (editable for composer attachments, read-only for history)
        .child(
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .bg(theme.background)
                .font_family(theme.mono_font_family.clone())
                .text_size(px(13.0))
                .line_height(relative(1.5))
                .child(
                    Editor::new(&editor)
                        .appearance(false)
                        .h_full()
                        .readonly(!editable),
                ),
        )
        // Footer for editable composer pasted-text attachments
        .when(editable, |this| {
            this.child(
                h_flex()
                    .flex_none()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .px_4()
                    .py_2p5()
                    .border_t_1()
                    .border_color(theme.border)
                    .bg(theme.secondary.opacity(0.25))
                    .child(match validation_error {
                        Some(error) => div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_xs()
                            .text_color(theme.danger)
                            .child(error),
                        None => div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(footer_hint),
                    })
                    .child(
                        h_flex()
                            .flex_none()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new("pasted-text-preview-cancel")
                                    .small()
                                    .ghost()
                                    .label(locale::text_for(locale, "Cancel", "取消", "取消"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.close_pasted_text_preview(Some(window), cx);
                                    })),
                            )
                            .child(
                                Button::new("pasted-text-preview-save")
                                    .small()
                                    .primary()
                                    .disabled(!can_save)
                                    .label(locale::text_for(locale, "Save", "保存", "儲存"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.save_active_pasted_text_preview(Some(window), cx);
                                    })),
                            ),
                    ),
            )
        });

    let backdrop = div()
        .id("pasted-text-preview-overlay")
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .p_4()
        .bg(theme.overlay)
        .occlude()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, window, cx| {
                let is_dirty = this
                    .pasted_text_preview
                    .as_ref()
                    .is_some_and(|preview| preview.dirty);
                if !is_dirty {
                    this.close_pasted_text_preview(Some(window), cx);
                } else if let Some(preview) = this.pasted_text_preview.as_ref() {
                    if let Some(editor) = preview.editor.clone() {
                        editor.update(cx, |editor, cx| editor.focus(window, cx));
                    } else {
                        preview.focus_handle.focus(window, cx);
                    }
                }
                cx.stop_propagation();
            }),
        )
        .child(motion::dialog_in("pasted-text-preview-enter", card));

    Some(backdrop.into_any_element())
}

/// Copies the full content of a pasted-text attachment to the system clipboard.
pub fn copy_pasted_text_attachment_to_clipboard(
    attachment: &MessageAttachment,
    cx: &mut App,
) -> bool {
    let Some(content) = read_pasted_text_attachment_content(attachment) else {
        return false;
    };
    cx.write_to_clipboard(ClipboardItem::new_string(content));
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasted_text_stats_handles_mixed_line_endings_and_trailing_newline() {
        assert_eq!(
            pasted_text_stats(""),
            PastedTextStats {
                lines: 0,
                chars: 0,
                bytes: 0
            }
        );
        assert_eq!(
            pasted_text_stats("hello\nworld\n"),
            PastedTextStats {
                lines: 2,
                chars: 12,
                bytes: 12
            }
        );
        assert_eq!(
            pasted_text_stats("a\r\nb\rc"),
            PastedTextStats {
                lines: 3,
                chars: 6,
                bytes: 6
            }
        );
        let cjk = "第一行\n第二行";
        assert_eq!(
            pasted_text_stats(cjk),
            PastedTextStats {
                lines: 2,
                chars: 7,
                bytes: cjk.len()
            }
        );
    }

    #[test]
    fn should_collapse_respects_line_and_char_thresholds() {
        let short_lines = (1..COMPOSER_PASTE_COLLAPSE_MIN_LINES)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!should_collapse_pasted_text(&short_lines));

        let enough_lines = (1..=COMPOSER_PASTE_COLLAPSE_MIN_LINES)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(should_collapse_pasted_text(&enough_lines));

        let short_single_line = "a".repeat(COMPOSER_PASTE_COLLAPSE_MIN_CHARS - 1);
        assert!(!should_collapse_pasted_text(&short_single_line));

        let long_single_line = "a".repeat(COMPOSER_PASTE_COLLAPSE_MIN_CHARS);
        assert!(should_collapse_pasted_text(&long_single_line));

        let long_cjk = "测".repeat(COMPOSER_PASTE_COLLAPSE_MIN_CHARS);
        assert!(should_collapse_pasted_text(&long_cjk));

        let blank = "\n".repeat(COMPOSER_PASTE_COLLAPSE_MIN_LINES + 5);
        assert!(!should_collapse_pasted_text(&blank));
    }

    #[test]
    fn labels_localize_multiline_and_single_line_pastes() {
        let multi = (1..=12)
            .map(|i| format!("row {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(
            pasted_text_attachment_label(&multi, ResolvedLocale::En),
            "Pasted · 12 lines"
        );
        assert_eq!(
            pasted_text_attachment_label(&multi, ResolvedLocale::ZhCn),
            "粘贴文本 · 12 行"
        );
        assert_eq!(
            pasted_text_attachment_label(&multi, ResolvedLocale::ZhTw),
            "貼上文字 · 12 行"
        );

        let single = "x".repeat(850);
        assert_eq!(
            pasted_text_attachment_label(&single, ResolvedLocale::En),
            "Pasted · 850 chars"
        );
        assert_eq!(
            pasted_text_attachment_label(&single, ResolvedLocale::ZhCn),
            "粘贴文本 · 850 字"
        );
    }

    #[test]
    fn persist_clipboard_pasted_text_deduplicates_by_sha256_and_rejects_empty() {
        let dir = tempfile::tempdir().expect("tempdir");
        assert!(persist_clipboard_pasted_text(dir.path(), "").is_err());

        let text = "line 1\nline 2\nline 3\n".repeat(10);
        let first = persist_clipboard_pasted_text(dir.path(), &text).expect("first write");
        let second = persist_clipboard_pasted_text(dir.path(), &text).expect("second write");
        assert_eq!(first, second);
        assert!(
            first
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|name| name.starts_with("clipboard-paste-") && name.ends_with(".txt"))
        );
        assert_eq!(std::fs::read_to_string(&first).expect("read back"), text);
    }

    #[test]
    fn preview_cache_bounds_entries_and_truncates_long_snippets() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut cache = PastedTextPreviewCache::default();

        let long_text = (1..=40)
            .map(|i| format!("log entry {i}: something happened here"))
            .collect::<Vec<_>>()
            .join("\n");
        let path = persist_clipboard_pasted_text(dir.path(), &long_text).expect("persist");
        let snippet = cache.get_or_load_path(&path).expect("snippet");
        assert_eq!(snippet.stats.lines, 40);
        assert_eq!(snippet.preview_lines.len(), HOVER_PREVIEW_MAX_LINES);
        assert_eq!(snippet.hidden_lines, 40 - HOVER_PREVIEW_MAX_LINES);
        assert!(snippet.truncated);
        assert_eq!(snippet.summary_line, "log entry 1: something happened here");

        // Eviction keeps cache bounded at PREVIEW_CACHE_MAX_ENTRIES.
        for idx in 0..(PREVIEW_CACHE_MAX_ENTRIES + 8) {
            let p = dir.path().join(format!("item-{idx}.txt"));
            cache.insert_for_path(&p, &format!("sample {idx}"));
        }
        assert_eq!(cache.len(), PREVIEW_CACHE_MAX_ENTRIES);
    }

    #[test]
    fn hover_anchor_flips_when_near_viewport_edges() {
        let viewport = Size {
            width: px(1200.0),
            height: px(800.0),
        };
        let top_left = Bounds {
            origin: gpui::point(px(40.0), px(80.0)),
            size: Size {
                width: px(120.0),
                height: px(24.0),
            },
        };
        assert_eq!(
            resolve_pasted_text_hover_anchor(Some(top_left), viewport, false),
            Anchor::TopLeft
        );

        let bottom_right = Bounds {
            origin: gpui::point(px(1000.0), px(720.0)),
            size: Size {
                width: px(120.0),
                height: px(24.0),
            },
        };
        assert_eq!(
            resolve_pasted_text_hover_anchor(Some(bottom_right), viewport, true),
            Anchor::BottomRight
        );
    }

    #[test]
    fn rope_stats_and_equality_match_string_helpers() {
        let samples = [
            "",
            "\n",
            "hello",
            "hello\n",
            "hello\nworld\n",
            "a\r\nb\r\n",
            "第一行\n第二行",
            "SELECT 1\nFROM orders\nWHERE active = 1\nORDER BY id DESC;",
        ];
        for sample in samples {
            let rope = Rope::from(sample);
            assert_eq!(
                rope_pasted_text_stats(&rope),
                pasted_text_stats(sample),
                "stats mismatch for {sample:?}"
            );
            assert!(rope_equals_str(&rope, sample));
            assert!(!rope_equals_str(&rope, &format!("{sample}!")));
        }

        let rope = Rope::from("abcdef");
        assert!(!rope_equals_str(&rope, "abcdeg"));
        assert!(!rope_equals_str(&rope, "abcde"));
    }

    #[gpui::test]
    fn preview_state_tracks_dirty_validation_and_label_updates(cx: &mut gpui::TestAppContext) {
        let original = (1..=12)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let focus = cx.update(|cx| cx.focus_handle());

        let mut editable = PastedTextPreviewState::new(
            pasted_text_attachment_label(&original, ResolvedLocale::ZhCn),
            original.clone(),
            Some(ComposerPasteTarget::MainComposer {
                session_id: None,
                attachment_id: "attachment:1".to_string(),
            }),
            focus.clone(),
        );
        assert!(editable.editable());
        assert!(editable.can_expand());
        assert!(!editable.dirty);
        assert!(!editable.can_save());
        assert_eq!(editable.validation_error(ResolvedLocale::ZhCn), None);

        // Editing updates stats, label, dirty flag, and resets copied/save_error.
        editable.copied = true;
        editable.save_error = Some("disk full".to_string());
        let edited = format!("{original}\nline 13\nline 14");
        editable.sync_from_rope(&Rope::from(edited.as_str()), ResolvedLocale::ZhCn);
        assert!(editable.dirty);
        assert!(editable.can_save());
        assert!(!editable.copied);
        assert_eq!(editable.save_error, None);
        assert_eq!(editable.stats.lines, 14);
        assert_eq!(editable.label, "粘贴文本 · 14 行");

        // Clearing the editor blocks saving with a localized validation error.
        editable.sync_from_rope(&Rope::from(""), ResolvedLocale::ZhCn);
        assert!(editable.dirty);
        assert!(!editable.can_save());
        assert_eq!(
            editable.validation_error(ResolvedLocale::ZhCn).as_deref(),
            Some("内容不能为空")
        );

        // Reverting back to the original content clears dirty and disables Save.
        editable.sync_from_rope(&Rope::from(original.as_str()), ResolvedLocale::ZhCn);
        assert!(!editable.dirty);
        assert!(!editable.can_save());
        assert_eq!(editable.label, "粘贴文本 · 12 行");

        // Bot composer target is editable but does not advertise inline expansion.
        let bot_state = PastedTextPreviewState::new(
            "粘贴文本 · 12 行".to_string(),
            original.clone(),
            Some(ComposerPasteTarget::BotComposer {
                scope_key: "bot:1".to_string(),
                index: 0,
                original_uri: None,
            }),
            focus.clone(),
        );
        assert!(bot_state.editable());
        assert!(!bot_state.can_expand());

        // Sent-message target is read-only and never becomes dirty or savable.
        let mut readonly =
            PastedTextPreviewState::new("粘贴文本 · 12 行".to_string(), original, None, focus);
        assert!(!readonly.editable());
        assert!(!readonly.can_expand());
        readonly.sync_from_rope(&Rope::from("changed"), ResolvedLocale::ZhCn);
        assert!(!readonly.dirty);
        assert!(!readonly.can_save());
    }
}
