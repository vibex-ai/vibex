//! Helper AI translation for conversation selections and turns.
//!
//! Supports two translation modes powered by the user's configured Helper AI:
//!
//! 1. **Selection translation**: Translates a selected passage inside a message,
//!    paints a subtle underline beneath the selected text, and shows the
//!    translation inside a hover popover when the pointer rests on the underline.
//! 2. **Turn translation**: Triggered from the turn context menu ("Translate
//!    Turn"), translates existing text messages in the turn and displays the
//!    translated Markdown directly beneath each original message.
//!
//! When the source text is already in the user's currently selected Vibex
//! interface language, translation is skipped automatically.

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Bounds, ClipboardItem, Entity, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Pixels, Point, Size, Styled as _, Window, canvas, div, fill,
    point, px, relative,
};
use gpui_base::text::{CaretAffinity, TextViewState};
use gpui_component::ActiveTheme as _;
use gpui_component::StyledExt as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ElementExt as _, IconName, Sizable as _};
use vibex_core::{HELPER_MAX_OUTPUT_TOKENS, HelperCompletionRequest};
use vibex_desktop_model::HelperAiUiState;

use crate::locale::{self, ResolvedLocale};
use crate::motion::{self, CubicBezier};
use crate::selection_menu::floor_char_boundary;
use crate::spinner::Spinner;

/// Sentinel the Helper AI returns when input prose is already in the target
/// language, avoiding unnecessary duplicate translations.
pub const SAME_LANGUAGE_SENTINEL: &str = "__SAME_LANGUAGE__";

/// Maximum visual lines computed for a single underlined selection range.
const MAX_UNDERLINE_LINES: usize = 64;
/// Grace delay before hiding the hover popover once the pointer leaves both
/// the underlined text and the popover card itself.
pub const TRANSLATION_POPOVER_LEAVE_GRACE: Duration = Duration::from_millis(160);
/// Popover enter/exit animation specs.
const POPOVER_ENTER_CURVE: CubicBezier = CubicBezier::new(0.2, 0.0, 0.0, 1.0);
const POPOVER_EXIT_CURVE: CubicBezier = CubicBezier::new(0.0, 0.0, 0.58, 1.0);
const POPOVER_ENTER_MS: u64 = 120;
const POPOVER_EXIT_MS: u64 = 90;
const POPOVER_MAX_WIDTH: f32 = 380.0;
const POPOVER_ESTIMATED_HEIGHT: f32 = 96.0;
const POPOVER_SIDE_OFFSET: f32 = 8.0;
const POPOVER_COLLISION_PADDING: f32 = 10.0;
const POPOVER_TOP_CLEARANCE: f32 = 48.0;

/// Target language metadata derived from the active Vibex UI locale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TargetLanguageSpec {
    pub locale: ResolvedLocale,
    pub english_name: &'static str,
    pub native_name: &'static str,
}

pub const fn target_language_for_locale(locale: ResolvedLocale) -> TargetLanguageSpec {
    match locale {
        ResolvedLocale::En => TargetLanguageSpec {
            locale,
            english_name: "English",
            native_name: "English",
        },
        ResolvedLocale::ZhCn => TargetLanguageSpec {
            locale,
            english_name: "Simplified Chinese",
            native_name: "简体中文",
        },
        ResolvedLocale::ZhTw => TargetLanguageSpec {
            locale,
            english_name: "Traditional Chinese",
            native_name: "繁體中文",
        },
        ResolvedLocale::Ja => TargetLanguageSpec {
            locale,
            english_name: "Japanese",
            native_name: "日本語",
        },
        ResolvedLocale::Ko => TargetLanguageSpec {
            locale,
            english_name: "Korean",
            native_name: "한국어",
        },
        ResolvedLocale::De => TargetLanguageSpec {
            locale,
            english_name: "German",
            native_name: "Deutsch",
        },
        ResolvedLocale::Fr => TargetLanguageSpec {
            locale,
            english_name: "French",
            native_name: "Français",
        },
        ResolvedLocale::Es => TargetLanguageSpec {
            locale,
            english_name: "Spanish",
            native_name: "Español",
        },
        ResolvedLocale::PtBr => TargetLanguageSpec {
            locale,
            english_name: "Brazilian Portuguese",
            native_name: "Português (Brasil)",
        },
        ResolvedLocale::Ru => TargetLanguageSpec {
            locale,
            english_name: "Russian",
            native_name: "Русский",
        },
    }
}

/// Conservative local check for whether `text` is unmistakably already in
/// `target_locale` (or contains no translatable natural-language prose at all).
///
/// False negatives are intentionally preferred over false positives: ambiguous
/// cases (such as short words, mixed scripts, or Latin-script European
/// languages) fall through to the Helper AI prompt's `__SAME_LANGUAGE__` check.
pub fn is_obviously_same_language(text: &str, target_locale: ResolvedLocale) -> bool {
    let prose = extract_natural_language_prose(text);
    let mut total_letters = 0usize;
    let mut han = 0usize;
    let mut kana = 0usize;
    let mut hangul = 0usize;
    let mut cyrillic = 0usize;
    let mut ascii_latin = 0usize;
    let mut non_ascii_latin = 0usize;

    for ch in prose.chars() {
        if is_han(ch) {
            han += 1;
            total_letters += 1;
        } else if is_kana(ch) {
            kana += 1;
            total_letters += 1;
        } else if is_hangul(ch) {
            hangul += 1;
            total_letters += 1;
        } else if is_cyrillic(ch) {
            cyrillic += 1;
            total_letters += 1;
        } else if ch.is_ascii_alphabetic() {
            ascii_latin += 1;
            total_letters += 1;
        } else if ch.is_alphabetic() {
            non_ascii_latin += 1;
            total_letters += 1;
        }
    }

    // Pure code, numbers, URLs, or punctuation have nothing to translate.
    if total_letters == 0 {
        return true;
    }

    let ratio = |count: usize| count as f32 / total_letters as f32;

    match target_locale {
        ResolvedLocale::ZhCn => {
            // Predominantly Han prose without Kana/Hangul/Cyrillic and without
            // unmistakable Traditional-only glyphs.
            ratio(han) >= 0.65
                && kana == 0
                && hangul == 0
                && cyrillic == 0
                && ratio(ascii_latin + non_ascii_latin) <= 0.30
                && !contains_traditional_only_han(&prose)
        }
        ResolvedLocale::ZhTw => {
            ratio(han) >= 0.65
                && kana == 0
                && hangul == 0
                && cyrillic == 0
                && ratio(ascii_latin + non_ascii_latin) <= 0.30
                && !contains_simplified_only_han(&prose)
        }
        ResolvedLocale::Ja => {
            kana > 0
                && ratio(kana + han) >= 0.55
                && hangul == 0
                && cyrillic == 0
                && ratio(ascii_latin + non_ascii_latin) <= 0.35
        }
        ResolvedLocale::Ko => {
            ratio(hangul) >= 0.55 && kana == 0 && cyrillic == 0 && ratio(ascii_latin) <= 0.35
        }
        ResolvedLocale::Ru => ratio(cyrillic) >= 0.65 && han == 0 && kana == 0 && hangul == 0,
        ResolvedLocale::En => {
            // Only short-circuit English when purely ASCII Latin prose with
            // multiple unmistakable English function words so French/German/
            // Spanish/Portuguese sentences without diacritics still get checked.
            if han > 0 || kana > 0 || hangul > 0 || cyrillic > 0 || non_ascii_latin > 0 {
                return false;
            }
            if ratio(ascii_latin) < 0.95 {
                return false;
            }
            let words: Vec<&str> = prose
                .split(|c: char| !c.is_ascii_alphabetic() && c != '\'')
                .filter(|w| !w.is_empty())
                .collect();
            if words.len() < 4 {
                return false;
            }
            let stop_hits = words
                .iter()
                .filter(|w| is_english_stopword(&w.to_ascii_lowercase()))
                .count();
            stop_hits >= 2 && (stop_hits as f32 / words.len() as f32) >= 0.12
        }
        // For Latin-script non-English targets, let Helper AI confirm language
        // identity via SAME_LANGUAGE_SENTINEL to avoid cross-language confusion.
        ResolvedLocale::De | ResolvedLocale::Fr | ResolvedLocale::Es | ResolvedLocale::PtBr => {
            false
        }
    }
}

/// Strips fenced code blocks, inline code spans, and URLs so language detection
/// inspects only natural-language prose.
fn extract_natural_language_prose(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_fence = false;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        // Strip inline `...` code spans.
        let mut in_inline_code = false;
        let mut buf = String::new();
        for ch in line.chars() {
            if ch == '`' {
                in_inline_code = !in_inline_code;
                buf.push(' ');
                continue;
            }
            if !in_inline_code {
                buf.push(ch);
            }
        }
        for token in buf.split_whitespace() {
            if token.starts_with("http://")
                || token.starts_with("https://")
                || token.starts_with("file://")
                || token.starts_with("vibex://")
                || (token.contains('/') && !token.chars().any(is_han))
            {
                continue;
            }
            out.push_str(token);
            out.push(' ');
        }
    }
    out
}

fn is_han(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF
    )
}

fn is_kana(ch: char) -> bool {
    matches!(ch as u32, 0x3040..=0x30FF)
}

fn is_hangul(ch: char) -> bool {
    matches!(
        ch as u32,
        0x1100..=0x11FF | 0x3130..=0x318F | 0xAC00..=0xD7AF
    )
}

fn is_cyrillic(ch: char) -> bool {
    matches!(ch as u32, 0x0400..=0x04FF)
}

fn contains_traditional_only_han(s: &str) -> bool {
    const MARKERS: &[char] = &[
        '這', '為', '與', '請', '說', '點', '們', '個', '會', '經', '過', '關', '開', '來', '時',
        '從', '進', '還', '讓', '並', '對', '實', '現', '選', '擇', '譯', '訊', '體', '應', '該',
        '無', '結', '構', '檔', '案', '視', '窗', '編', '輯', '輸', '入',
    ];
    s.chars().any(|ch| MARKERS.contains(&ch))
}

fn contains_simplified_only_han(s: &str) -> bool {
    const MARKERS: &[char] = &[
        '这', '为', '与', '请', '说', '点', '们', '个', '会', '经', '过', '关', '开', '来', '时',
        '从', '进', '还', '让', '并', '对', '实', '现', '选', '择', '译', '讯', '体', '应', '该',
        '无', '结', '构', '档', '视', '编', '辑', '输', '发', '现',
    ];
    s.chars().any(|ch| MARKERS.contains(&ch))
}

fn is_english_stopword(word: &str) -> bool {
    matches!(
        word,
        "the"
            | "and"
            | "for"
            | "with"
            | "that"
            | "this"
            | "from"
            | "are"
            | "was"
            | "were"
            | "have"
            | "has"
            | "not"
            | "but"
            | "you"
            | "your"
            | "can"
            | "will"
            | "when"
            | "where"
            | "which"
            | "their"
            | "there"
            | "should"
            | "would"
            | "could"
            | "into"
            | "about"
            | "only"
            | "also"
            | "been"
            | "being"
            | "does"
            | "did"
    )
}

/// Builds a Helper AI request to translate a selected snippet.
pub fn build_selection_translation_request(
    preferences: &HelperAiUiState,
    text: &str,
    target_locale: ResolvedLocale,
) -> Option<HelperCompletionRequest> {
    let target = preferences.target()?;
    let lang = target_language_for_locale(target_locale);
    let system = format!(
        "You are a precise technical translator. Translate the user's selected text into \
         {english} ({native}).\n\
         Rules:\n\
         - Preserve technical identifiers, code tokens, file paths, and API names accurately.\n\
         - If the input text is already written in {english} (ignoring code identifiers, file paths, \
           and standard technical terms), respond with ONLY the exact token: {SAME_LANGUAGE_SENTINEL}\n\
         - Output ONLY the translated text with no explanation, commentary, or surrounding quotes.",
        english = lang.english_name,
        native = lang.native_name,
    );
    let max_tokens = preferences
        .max_output_tokens
        .clamp(512, HELPER_MAX_OUTPUT_TOKENS);
    Some(HelperCompletionRequest {
        target,
        system,
        user: text.trim().to_string(),
        temperature: Some(preferences.temperature().min(0.3)),
        max_tokens,
        timeout: Duration::from_secs(u64::from(preferences.timeout_secs.max(15))),
    })
}

/// Builds a Helper AI request to translate a full Markdown message in a turn.
pub fn build_turn_message_translation_request(
    preferences: &HelperAiUiState,
    markdown: &str,
    target_locale: ResolvedLocale,
) -> Option<HelperCompletionRequest> {
    let target = preferences.target()?;
    let lang = target_language_for_locale(target_locale);
    let system = format!(
        "You are a precise technical Markdown translator. Translate the prose in the user's \
         Markdown message into {english} ({native}).\n\
         Rules:\n\
         - Preserve all Markdown structure: headings, lists, blockquotes, links, emphasis, tables, \
           and inline code spans (`...`).\n\
         - Keep code identifiers, file paths, commands, URLs, and fenced code block contents intact.\n\
         - If the natural-language prose is already written in {english} (ignoring code, paths, and \
           technical terms), respond with ONLY the exact token: {SAME_LANGUAGE_SENTINEL}\n\
         - Output ONLY the translated Markdown with no preamble, explanation, or extra wrapper fence.",
        english = lang.english_name,
        native = lang.native_name,
    );
    let max_tokens = preferences
        .max_output_tokens
        .clamp(2048, HELPER_MAX_OUTPUT_TOKENS);
    Some(HelperCompletionRequest {
        target,
        system,
        user: markdown.trim().to_string(),
        temperature: Some(preferences.temperature().min(0.3)),
        max_tokens,
        timeout: Duration::from_secs(u64::from(preferences.timeout_secs.max(25))),
    })
}

/// Interpreted outcome of a Helper AI translation reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TranslationOutcome {
    SameLanguage,
    Translated(String),
}

pub fn parse_translation_reply(
    raw: &str,
    original: &str,
    preserve_markdown: bool,
) -> TranslationOutcome {
    let cleaned = if preserve_markdown {
        unwrap_outer_markdown_fence(raw)
    } else {
        vibex_desktop_runtime::helper_ai::unwrap_reply(raw)
    }
    .trim();

    if cleaned.is_empty()
        || cleaned.eq_ignore_ascii_case(SAME_LANGUAGE_SENTINEL)
        || normalize_for_equality(cleaned) == normalize_for_equality(original)
    {
        return TranslationOutcome::SameLanguage;
    }

    TranslationOutcome::Translated(cleaned.to_string())
}

fn unwrap_outer_markdown_fence(text: &str) -> &str {
    let trimmed = text.trim();
    if let Some(rest) = trimmed.strip_prefix("```")
        && let Some((info, body)) = rest.split_once('\n')
        && matches!(
            info.trim().to_ascii_lowercase().as_str(),
            "" | "md" | "markdown"
        )
        && let Some(inner) = body.strip_suffix("```")
        && !inner.contains("```")
    {
        return inner.trim();
    }
    trimmed
}

fn normalize_for_equality(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Lifecycle state of one translation request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TranslationEntryState {
    Loading,
    Ready(String),
    Error(String),
}

/// An underlined selection translation anchored to a specific Markdown surface
/// and source byte range.
#[derive(Debug, Clone)]
pub struct SelectionTranslationEntry {
    pub id: u64,
    pub session_id: String,
    pub surface_key: String,
    pub source_range: Range<usize>,
    pub original_text: String,
    pub target_locale: ResolvedLocale,
    pub state: TranslationEntryState,
    /// Last painted visual line boxes in window coordinates (updated on paint).
    pub painted_rects: Vec<Bounds<Pixels>>,
}

/// A turn-level inline translation attached directly beneath a timeline row.
#[derive(Debug, Clone)]
pub struct TurnRowTranslationEntry {
    pub session_id: String,
    pub turn_id: String,
    pub row_id: String,
    pub row_sequence: i64,
    pub target_locale: ResolvedLocale,
    pub state: TurnRowTranslationState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnRowTranslationState {
    Loading,
    Ready(Arc<str>),
    Error(String),
}

/// Hover popover state for viewing an underlined selection translation.
#[derive(Debug, Default)]
pub struct TranslationHoverState {
    /// Entry id currently hovered (either on its underline or inside its card).
    active_entry_id: Option<u64>,
    /// Last rendered entry id retained while fading out.
    rendered_entry_id: Option<u64>,
    /// Line rect the popover anchors to in window coordinates.
    anchor_rect: Option<Bounds<Pixels>>,
    /// Whether the pointer is currently inside the popover card itself.
    pointer_in_popover: bool,
    /// Last bounds painted by the popover card (for hit testing).
    popover_bounds: Option<Bounds<Pixels>>,
    /// Deadline after pointer leaves both underline & popover before closing.
    pending_leave_at: Option<Instant>,
    /// Smooth fade/slide progress.
    origin_progress: f32,
    target_progress: f32,
    transition_started: Option<Instant>,
    transition_duration: Duration,
}

/// Container holding all selection-level and turn-level translations for the
/// desktop workbench.
#[derive(Debug, Default)]
pub struct ConversationTranslationState {
    next_id: u64,
    /// Underlined selection translations keyed by entry id.
    pub selection_entries: BTreeMap<u64, SelectionTranslationEntry>,
    /// Turn-level row translations keyed by `(session_id, row_id)`.
    pub turn_row_entries: BTreeMap<(String, String), TurnRowTranslationEntry>,
    /// Hover popover controller for underlined selection translations.
    pub hover: TranslationHoverState,
}

impl ConversationTranslationState {
    pub fn insert_selection_loading(
        &mut self,
        session_id: String,
        surface_key: String,
        source_range: Range<usize>,
        original_text: String,
        target_locale: ResolvedLocale,
    ) -> u64 {
        // Reuse/replace an existing translation over the exact same range.
        if let Some(existing_id) = self
            .selection_entries
            .values()
            .find(|entry| {
                entry.session_id == session_id
                    && entry.surface_key == surface_key
                    && entry.source_range == source_range
            })
            .map(|entry| entry.id)
        {
            if let Some(entry) = self.selection_entries.get_mut(&existing_id) {
                entry.original_text = original_text;
                entry.target_locale = target_locale;
                entry.state = TranslationEntryState::Loading;
            }
            return existing_id;
        }

        self.next_id = self.next_id.saturating_add(1).max(1);
        let id = self.next_id;
        self.selection_entries.insert(
            id,
            SelectionTranslationEntry {
                id,
                session_id,
                surface_key,
                source_range,
                original_text,
                target_locale,
                state: TranslationEntryState::Loading,
                painted_rects: Vec::new(),
            },
        );
        id
    }

    pub fn remove_selection(&mut self, id: u64, reduced_motion: bool) {
        self.selection_entries.remove(&id);
        if self.hover.active_entry_id == Some(id) || self.hover.rendered_entry_id == Some(id) {
            self.hover.close_now(reduced_motion);
        }
    }

    pub fn selection_entries_for_surface(
        &self,
        session_id: &str,
        surface_key: &str,
    ) -> Vec<SelectionTranslationEntry> {
        self.selection_entries
            .values()
            .filter(|entry| entry.session_id == session_id && entry.surface_key == surface_key)
            .cloned()
            .collect()
    }

    pub fn update_painted_rects(&mut self, updates: Vec<(u64, Vec<Bounds<Pixels>>)>) {
        for (id, rects) in updates {
            if let Some(entry) = self.selection_entries.get_mut(&id) {
                entry.painted_rects = rects;
            }
        }
    }

    /// Returns whether any row in `turn_id` currently has an active or loading
    /// turn-level translation.
    pub fn turn_has_translation(&self, session_id: &str, turn_id: &str) -> bool {
        self.turn_row_entries
            .values()
            .any(|entry| entry.session_id == session_id && entry.turn_id == turn_id)
    }

    pub fn clear_turn_translations(&mut self, session_id: &str, turn_id: &str) {
        self.turn_row_entries
            .retain(|_, entry| !(entry.session_id == session_id && entry.turn_id == turn_id));
    }

    pub fn turn_row_translation(
        &self,
        session_id: &str,
        row_id: &str,
    ) -> Option<&TurnRowTranslationEntry> {
        self.turn_row_entries
            .get(&(session_id.to_string(), row_id.to_string()))
    }

    pub fn clear_session(&mut self, session_id: &str, reduced_motion: bool) {
        self.selection_entries
            .retain(|_, entry| entry.session_id != session_id);
        self.turn_row_entries
            .retain(|(sid, _), _| sid != session_id);
        if let Some(active_id) = self.hover.active_entry_id
            && !self.selection_entries.contains_key(&active_id)
        {
            self.hover.close_now(reduced_motion);
        }
    }

    /// Hit-tests `position` against all painted underlined selection ranges
    /// and updates the hover popover target smoothly.
    ///
    /// Returns `(changed, needs_leave_timer)`.
    pub fn handle_pointer_move(
        &mut self,
        position: Point<Pixels>,
        reduced_motion: bool,
    ) -> (bool, bool) {
        let in_popover = self
            .hover
            .popover_bounds
            .is_some_and(|bounds| expand_bounds(bounds, px(4.0)).contains(&position));
        self.hover.pointer_in_popover = in_popover;
        if in_popover && self.hover.active_entry_id.is_some() {
            let had_leave = self.hover.pending_leave_at.take().is_some();
            return (had_leave, false);
        }

        let hit = self.selection_entries.values().find_map(|entry| {
            entry
                .painted_rects
                .iter()
                .find(|rect| expand_bounds(**rect, px(3.0)).contains(&position))
                .map(|rect| (entry.id, *rect))
        });

        match hit {
            Some((entry_id, rect)) => {
                let changed = self.hover.set_hovered(entry_id, rect, reduced_motion);
                (changed, false)
            }
            None => {
                if self.hover.active_entry_id.is_some() && !in_popover {
                    if self.hover.pending_leave_at.is_none() {
                        self.hover.pending_leave_at = Some(Instant::now());
                        return (false, true);
                    }
                    return (false, false);
                }
                (false, false)
            }
        }
    }

    /// Called when the leave-grace timer fires; closes the hover popover if
    /// the pointer is still outside both the underline and the popover card.
    pub fn flush_pending_leave(&mut self, reduced_motion: bool) -> bool {
        let Some(left_at) = self.hover.pending_leave_at else {
            return false;
        };
        if self.hover.pointer_in_popover {
            self.hover.pending_leave_at = None;
            return false;
        }
        if left_at.elapsed() >= TRANSLATION_POPOVER_LEAVE_GRACE {
            self.hover.pending_leave_at = None;
            return self.hover.close_soft(reduced_motion);
        }
        false
    }
}

impl TranslationHoverState {
    pub fn set_popover_bounds(&mut self, bounds: Bounds<Pixels>) {
        self.popover_bounds = Some(bounds);
    }

    pub fn has_visual(&self) -> bool {
        self.active_entry_id.is_some() || self.rendered_entry_id.is_some()
    }

    fn set_hovered(
        &mut self,
        entry_id: u64,
        anchor_rect: Bounds<Pixels>,
        reduced_motion: bool,
    ) -> bool {
        self.pending_leave_at = None;
        let same_entry = self.active_entry_id == Some(entry_id);
        let moved = self.anchor_rect != Some(anchor_rect);
        self.active_entry_id = Some(entry_id);
        self.rendered_entry_id = Some(entry_id);
        self.anchor_rect = Some(anchor_rect);

        if same_entry && self.target_progress >= 1.0 {
            return moved;
        }

        let now = Instant::now();
        let current = self.sample_at(now);
        if reduced_motion {
            self.origin_progress = 1.0;
            self.target_progress = 1.0;
            self.transition_started = None;
            self.transition_duration = Duration::ZERO;
        } else {
            let remaining = (1.0 - current).abs().clamp(0.15, 1.0);
            let ms = (POPOVER_ENTER_MS as f32 * remaining * motion::speed_scale())
                .round()
                .max(1.0) as u64;
            self.origin_progress = current;
            self.target_progress = 1.0;
            self.transition_started = Some(now);
            self.transition_duration = Duration::from_millis(ms);
        }
        true
    }

    pub fn close_soft(&mut self, reduced_motion: bool) -> bool {
        if self.active_entry_id.is_none() {
            return false;
        }
        self.active_entry_id = None;
        self.pointer_in_popover = false;
        self.popover_bounds = None;
        let now = Instant::now();
        let current = self.sample_at(now);
        if reduced_motion {
            self.origin_progress = 0.0;
            self.target_progress = 0.0;
            self.transition_started = None;
            self.transition_duration = Duration::ZERO;
            self.rendered_entry_id = None;
        } else {
            let remaining = current.clamp(0.15, 1.0);
            let ms = (POPOVER_EXIT_MS as f32 * remaining * motion::speed_scale())
                .round()
                .max(1.0) as u64;
            self.origin_progress = current;
            self.target_progress = 0.0;
            self.transition_started = Some(now);
            self.transition_duration = Duration::from_millis(ms);
        }
        true
    }

    pub fn close_now(&mut self, reduced_motion: bool) {
        self.pending_leave_at = None;
        self.close_soft(reduced_motion);
        if reduced_motion {
            self.rendered_entry_id = None;
            self.anchor_rect = None;
        }
    }

    fn sample_at(&self, now: Instant) -> f32 {
        let Some(started) = self.transition_started else {
            return self.target_progress;
        };
        if self.transition_duration.is_zero() {
            return self.target_progress;
        }
        let elapsed = now.saturating_duration_since(started);
        if elapsed >= self.transition_duration {
            return self.target_progress;
        }
        let raw = (elapsed.as_secs_f32() / self.transition_duration.as_secs_f32()).clamp(0.0, 1.0);
        let curve = if self.target_progress > self.origin_progress {
            POPOVER_ENTER_CURVE
        } else {
            POPOVER_EXIT_CURVE
        };
        self.origin_progress + (self.target_progress - self.origin_progress) * curve.eval(raw)
    }

    pub fn sample_and_advance(&mut self) -> Option<(u64, Bounds<Pixels>, f32, bool)> {
        let now = Instant::now();
        let progress = self.sample_at(now);
        let animating = self.transition_started.is_some_and(|started| {
            !self.transition_duration.is_zero()
                && now.saturating_duration_since(started) < self.transition_duration
        });
        if !animating {
            self.origin_progress = self.target_progress;
            self.transition_started = None;
            if self.target_progress <= 0.0 {
                self.rendered_entry_id = None;
                self.popover_bounds = None;
                return None;
            }
        }
        let entry_id = self.rendered_entry_id?;
        let anchor = self.anchor_rect?;
        if progress <= 0.001 && self.active_entry_id.is_none() {
            return None;
        }
        Some((entry_id, anchor, progress.clamp(0.0, 1.0), animating))
    }
}

fn expand_bounds(bounds: Bounds<Pixels>, pad: Pixels) -> Bounds<Pixels> {
    Bounds {
        origin: point(bounds.origin.x - pad, bounds.origin.y - pad),
        size: gpui::size(
            bounds.size.width + pad * 2.0,
            bounds.size.height + pad * 2.0,
        ),
    }
}

/// Computes per-line window-coordinate bounding rectangles for `source_range`
/// inside `state` using binary search across line breaks.
pub fn compute_range_line_rects(
    state: &TextViewState,
    source: &str,
    range: Range<usize>,
) -> Vec<Bounds<Pixels>> {
    if range.start >= range.end || range.end > source.len() {
        return Vec::new();
    }
    let start = floor_char_boundary(source, range.start);
    let end = floor_char_boundary(source, range.end);
    if start >= end {
        return Vec::new();
    }

    let Some(first_box) = state.bounds_for_source_offset(start, CaretAffinity::Downstream) else {
        return Vec::new();
    };
    let end_box = state.bounds_for_source_offset(end, CaretAffinity::Upstream);

    // Fast path: single-line selection (only 2 bounds queries total).
    if let Some(eb) = end_box
        && (f32::from(eb.origin.y) - f32::from(first_box.origin.y)).abs() <= 4.0
    {
        return vec![merge_line_boxes(first_box, eb)];
    }

    let Some(slice) = source.get(start..end) else {
        return Vec::new();
    };
    let mut offsets: Vec<usize> = slice.char_indices().map(|(i, _)| start + i).collect();
    offsets.push(end);
    if offsets.len() < 2 {
        return vec![first_box];
    }

    let mut rects = Vec::new();
    let mut line_start_idx = 0usize;
    let total = offsets.len();

    while line_start_idx + 1 < total && rects.len() < MAX_UNDERLINE_LINES {
        let Some(start_box) =
            state.bounds_for_source_offset(offsets[line_start_idx], CaretAffinity::Downstream)
        else {
            line_start_idx += 1;
            continue;
        };
        let line_y = f32::from(start_box.origin.y);

        // Binary search the last offset in `line_start_idx..total` on this line.
        let mut lo = line_start_idx;
        let mut hi = total - 1;
        let mut best_idx = line_start_idx;
        let mut best_box = start_box;

        while lo <= hi {
            let mid = lo + (hi - lo) / 2;
            let affinity = if mid == line_start_idx {
                CaretAffinity::Downstream
            } else {
                CaretAffinity::Upstream
            };
            if let Some(box_at) = state.bounds_for_source_offset(offsets[mid], affinity) {
                let y = f32::from(box_at.origin.y);
                if (y - line_y).abs() <= 4.0 {
                    best_idx = mid;
                    best_box = box_at;
                    lo = mid.saturating_add(1);
                } else if y < line_y {
                    lo = mid.saturating_add(1);
                } else if mid == 0 {
                    break;
                } else {
                    hi = mid - 1;
                }
            } else if mid <= line_start_idx {
                break;
            } else {
                hi = mid - 1;
            }
        }

        rects.push(merge_line_boxes(start_box, best_box));
        if best_idx + 1 >= total {
            break;
        }
        line_start_idx = best_idx.max(line_start_idx + 1);
    }

    rects
}

fn merge_line_boxes(start_box: Bounds<Pixels>, end_box: Bounds<Pixels>) -> Bounds<Pixels> {
    let left = start_box.origin.x.min(end_box.origin.x);
    let top = start_box.origin.y.min(end_box.origin.y);
    let right =
        (start_box.origin.x + start_box.size.width).max(end_box.origin.x + end_box.size.width);
    let bottom =
        (start_box.origin.y + start_box.size.height).max(end_box.origin.y + end_box.size.height);
    Bounds {
        origin: point(left, top),
        size: gpui::size((right - left).max(px(6.0)), (bottom - top).max(px(14.0))),
    }
}

/// Renders the floating hover popover displaying a selection's translation.
pub fn render_translation_hover_popover(
    entry: &SelectionTranslationEntry,
    anchor_rect: Bounds<Pixels>,
    progress: f32,
    viewport: Size<Pixels>,
    on_bounds: impl Fn(Bounds<Pixels>, &mut App) + 'static,
    on_dismiss: impl Fn(u64, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let viewport_w =
        f32::from(viewport.width).max(POPOVER_MAX_WIDTH + POPOVER_COLLISION_PADDING * 2.0);
    let viewport_h =
        f32::from(viewport.height).max(POPOVER_ESTIMATED_HEIGHT + POPOVER_COLLISION_PADDING);
    let card_w = POPOVER_MAX_WIDTH.min(viewport_w - POPOVER_COLLISION_PADDING * 2.0);

    let anchor_center_x = f32::from(anchor_rect.origin.x) + f32::from(anchor_rect.size.width) * 0.5;
    let x = (anchor_center_x - card_w * 0.5).clamp(
        POPOVER_COLLISION_PADDING,
        (viewport_w - card_w - POPOVER_COLLISION_PADDING).max(POPOVER_COLLISION_PADDING),
    );

    let above_y = f32::from(anchor_rect.origin.y) - POPOVER_ESTIMATED_HEIGHT - POPOVER_SIDE_OFFSET;
    let (y, above) = if above_y >= POPOVER_TOP_CLEARANCE {
        (
            (f32::from(anchor_rect.origin.y) - POPOVER_SIDE_OFFSET).max(POPOVER_TOP_CLEARANCE),
            true,
        )
    } else {
        (
            (f32::from(anchor_rect.origin.y + anchor_rect.size.height) + POPOVER_SIDE_OFFSET)
                .min((viewport_h - POPOVER_ESTIMATED_HEIGHT - POPOVER_COLLISION_PADDING).max(0.0)),
            false,
        )
    };

    let slide = 5.0 * (1.0 - progress);
    let slide_y = if above { slide } else { -slide };

    let entry_id = entry.id;
    let copy_text = match &entry.state {
        TranslationEntryState::Ready(text) => Some(text.clone()),
        _ => None,
    };

    let lang = target_language_for_locale(entry.target_locale);
    let header_title = format!(
        "{} · {}",
        locale::text("Translation", "译文", "譯文"),
        lang.native_name
    );

    let body: AnyElement = match &entry.state {
        TranslationEntryState::Loading => div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(Spinner::status_indicator().with_size(gpui_component::Size::XSmall))
            .child(locale::text("Translating", "正在翻译", "正在翻譯"))
            .into_any_element(),
        TranslationEntryState::Ready(translated) => div()
            .w_full()
            .min_w_0()
            .text_sm()
            .line_height(relative(1.5))
            .text_color(cx.theme().popover_foreground)
            .whitespace_normal()
            .child(translated.clone())
            .into_any_element(),
        TranslationEntryState::Error(error) => div()
            .w_full()
            .min_w_0()
            .text_xs()
            .text_color(cx.theme().danger)
            .whitespace_normal()
            .child(error.clone())
            .into_any_element(),
    };

    let on_bounds = std::rc::Rc::new(on_bounds);
    let on_dismiss = std::rc::Rc::new(on_dismiss);

    let card = div()
        .id(("selection-translation-popover", entry_id))
        .relative()
        .w(px(card_w))
        .max_w(px(card_w))
        .p_3()
        .flex()
        .flex_col()
        .gap_1p5()
        .rounded_lg()
        .bg(cx.theme().popover)
        .border_1()
        .border_color(cx.theme().border)
        .shadow_lg()
        .opacity(progress)
        .top(px(slide_y))
        .on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        })
        .on_prepaint(move |bounds, _, cx| {
            on_bounds(bounds, cx);
        })
        .child(
            div()
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .font_medium()
                        .text_color(cx.theme().muted_foreground)
                        .child(header_title),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .when_some(copy_text, |this, text| {
                            this.child(
                                Button::new(("copy-selection-translation", entry_id))
                                    .xsmall()
                                    .ghost()
                                    .compact()
                                    .size(px(22.0))
                                    .icon(IconName::Copy)
                                    .tooltip(locale::text("Copy", "复制", "複製"))
                                    .on_click(move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            text.clone(),
                                        ));
                                    }),
                            )
                        })
                        .child(
                            Button::new(("remove-selection-translation", entry_id))
                                .xsmall()
                                .ghost()
                                .compact()
                                .size(px(22.0))
                                .icon(IconName::Close)
                                .tooltip(locale::text("Remove translation", "移除译文", "移除譯文"))
                                .on_click(move |_, window, cx| {
                                    on_dismiss(entry_id, window, cx);
                                }),
                        ),
                ),
        )
        .child(body);

    // When anchored above, align bottom edge of the popover at `y` by placing
    // the wrapper anchored from bottom of viewport (`bottom = viewport_h - y`).
    if above {
        let bottom = (viewport_h - y).max(POPOVER_COLLISION_PADDING);
        div()
            .absolute()
            .left(px(x))
            .bottom(px(bottom))
            .child(card)
            .into_any_element()
    } else {
        div()
            .absolute()
            .left(px(x))
            .top(px(y))
            .child(card)
            .into_any_element()
    }
}

/// Paints bottom underlines for every selection translation anchored to
/// `text_state` and reports the painted window-coordinate line rects back for
/// hover hit-testing (without triggering a re-render).
pub fn render_selection_underlines_overlay(
    text_state: Entity<TextViewState>,
    prepared_source: Arc<str>,
    entries: Vec<SelectionTranslationEntry>,
    on_rects: impl Fn(Vec<(u64, Vec<Bounds<Pixels>>)>, &mut App) + 'static,
) -> AnyElement {
    let on_rects = std::rc::Rc::new(on_rects);
    canvas(
        |bounds, _, _| bounds,
        move |container_bounds, _, window, cx| {
            let ready_color = cx.theme().primary.opacity(0.68);
            let loading_color = cx.theme().muted_foreground.opacity(0.48);
            let error_color = cx.theme().danger.opacity(0.65);

            let mut updates = Vec::with_capacity(entries.len());
            for entry in &entries {
                let rects = {
                    let state = text_state.read(cx);
                    compute_range_line_rects(state, &prepared_source, entry.source_range.clone())
                };
                let color = match entry.state {
                    TranslationEntryState::Ready(_) => ready_color,
                    TranslationEntryState::Loading => loading_color,
                    TranslationEntryState::Error(_) => error_color,
                };
                for rect in &rects {
                    // Clip underline horizontally to the container so scrolled or
                    // overflowed ranges never draw outside the text surface.
                    if rect.origin.y + rect.size.height < container_bounds.origin.y
                        || rect.origin.y > container_bounds.origin.y + container_bounds.size.height
                    {
                        continue;
                    }
                    let underline = Bounds {
                        origin: point(rect.origin.x, rect.origin.y + rect.size.height - px(1.5)),
                        size: gpui::size(rect.size.width, px(1.5)),
                    };
                    window.paint_quad(fill(underline, color));
                }
                updates.push((entry.id, rects));
            }
            on_rects(updates, cx);
        },
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn obvious_same_language_detects_chinese_english_japanese_korean_and_code() {
        assert!(is_obviously_same_language(
            "请帮我检查这段代码的边界条件和错误处理。",
            ResolvedLocale::ZhCn
        ));
        assert!(!is_obviously_same_language(
            "Restores the `main` CI baseline by resolving the pre-existing error.",
            ResolvedLocale::ZhCn
        ));
        assert!(is_obviously_same_language(
            "Restores the `main` CI baseline by resolving the pre-existing error and tests.",
            ResolvedLocale::En
        ));
        assert!(!is_obviously_same_language(
            "通过解决预先存在的编译错误恢复基线。",
            ResolvedLocale::En
        ));
        assert!(is_obviously_same_language(
            "この変更ではキャッシュの無効化ロジックを修正します。",
            ResolvedLocale::Ja
        ));
        assert!(is_obviously_same_language(
            "이 변경 사항은 캐시 무효화 로직을 수정합니다.",
            ResolvedLocale::Ko
        ));
        // Pure code / identifiers require no translation in any locale.
        assert!(is_obviously_same_language(
            "`vibex-desktop-model` 12345 https://example.com/foo/bar",
            ResolvedLocale::ZhCn
        ));
        // Traditional Chinese is not short-circuited when target is Simplified.
        assert!(!is_obviously_same_language(
            "請幫我檢查這段程式碼的邊界條件與錯誤處理。",
            ResolvedLocale::ZhCn
        ));
    }

    #[test]
    fn parse_translation_reply_handles_sentinel_and_markdown_fences() {
        assert_eq!(
            parse_translation_reply(SAME_LANGUAGE_SENTINEL, "hello", false),
            TranslationOutcome::SameLanguage
        );
        assert_eq!(
            parse_translation_reply("  hello   world ", "hello world", false),
            TranslationOutcome::SameLanguage
        );
        assert_eq!(
            parse_translation_reply(
                "```markdown\n恢复 `main` 基线\n```",
                "Restores `main`",
                true
            ),
            TranslationOutcome::Translated("恢复 `main` 基线".to_string())
        );
    }

    #[test]
    fn selection_translation_request_requires_configured_helper_ai() {
        let mut prefs = HelperAiUiState::default();
        assert!(
            build_selection_translation_request(&prefs, "hello", ResolvedLocale::ZhCn).is_none()
        );

        prefs.source = vibex_desktop_model::HelperAiSource::Gateway;
        prefs.gateway_model = Some("group/default/gpt-4o-mini".to_string());
        let req = build_selection_translation_request(&prefs, "hello", ResolvedLocale::ZhCn)
            .expect("configured helper AI should build request");
        assert!(req.system.contains("Simplified Chinese"));
        assert!(req.system.contains(SAME_LANGUAGE_SENTINEL));
        assert_eq!(req.user, "hello");
    }
}
