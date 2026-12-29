//! Markdown rendering for the desktop surfaces.
//!
//! Vibex ships no Markdown renderer of its own. Every surface renders with the
//! text view behind `gpui_component::text::TextView` — `gpui_base::text::TextView`
//! — and this module only adapts Vibex data to it: the presentation style a
//! surface wears, the embedded-image decoding a preview's own resolver needs,
//! and the projections shared with the mobile client through
//! [`vibex_ui::markdown`].
//!
//! Nothing here renders: the component view owns layout, selection, code
//! highlighting, tables and images.

use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{
    App, Div, HighlightStyle, Hsla, InteractiveElement as _, IntoElement, Overflow,
    ParentElement as _, Rgba, StyleRefinement, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_base::text::{CodeBlock, MarkdownExtensions, TableData, TextViewStyle};
use gpui_component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, clipboard::Clipboard, h_flex,
    text::FrontmatterPlugin, v_flex,
};

use crate::{
    locale,
    markdown_diagrams::DiagramMarkdownPlugin,
    markdown_math::{DisplayMathPlugin, InlineMathPlugin},
};

pub use gpui_base::text::{RangeHighlight, RenderedText, TaskToggleEvent, TextView, TextViewState};

/// Stable base parser revision for Vibex's rich Markdown extensions (GitHub
/// alerts, math formulas, diagrams, and optional frontmatter) so rebuilding
/// extension handles across frames never triggers unnecessary document reparses.
pub(crate) const RICH_MARKDOWN_BASE_PARSER_REVISION: u64 = 0x5649_4258_4d44_0001;
const DOCUMENT_MARKDOWN_PARSER_REVISION: u64 = 0x5649_4258_4d44_0002;
const DOCUMENT_MDX_MARKDOWN_PARSER_REVISION: u64 = 0x5649_4258_4d44_0003;

/// Preserve the measured prefix and selection while an answer grows. A full
/// replacement is reserved for corrections, edits, or a different document.
pub(crate) fn update_timeline_text(
    state: &mut TextViewState,
    previous: &str,
    source: &str,
    streaming: bool,
    cx: &mut gpui::Context<TextViewState>,
) {
    state.set_motion(timeline_text_motion(streaming));
    if let Some(delta) = source.strip_prefix(previous) {
        state.push_str(delta, cx);
    } else {
        state.set_text(source, cx);
    }
}

/// Timeline Markdown motion policy for `gpui-base`'s `TextViewState`.
///
/// Always uses `Duration::ZERO` (no `StreamFadeTracker` opacity fade) because
/// `StreamFadeTracker` re-fades from `fade_out = 1.0` (completely invisible)
/// whenever a closing inline delimiter (`**`, `` ` ``, `[...]`), CJK emphasis
/// rewrite, inline token annotation, or block restructure shifts `common_prefix_len`
/// or `block.span().start`, causing already-generated text to vanish and fade
/// back in repeatedly. Smooth streaming reveal is owned strictly monotonically
/// by [`crate::timeline_motion::StreamingRevealPacer`] instead.
pub(crate) fn timeline_text_motion(_streaming: bool) -> gpui_base::text::TextViewMotion {
    gpui_base::text::TextViewMotion::default()
}
pub use vibex_ui::markdown::{
    MarkdownLinkKind, MarkdownResource, MarkdownSourceEdit, PreparedMarkdown, base_path_for_file,
    escape_markdown_literal, is_file_url, is_windows_drive_path, link_spans, local_file_path,
    map_prepared_source_range, map_raw_source_range_to_prepared, markdown_link_kind,
    normalize_local_file_path, plain_text, prepare_cjk_emphasis, resolve_workspace_path, resources,
    utf8_prefix,
};

/// Prepare a Markdown document for `gpui-base`'s `TextView`, keeping the
/// caller's `Arc<str>` allocation untouched when no CJK emphasis rewrites apply.
pub(crate) fn prepare_markdown_source(
    source: &std::sync::Arc<str>,
) -> (std::sync::Arc<str>, Vec<MarkdownSourceEdit>) {
    let prepared = prepare_cjk_emphasis(source);
    match prepared.text {
        std::borrow::Cow::Borrowed(_) => (source.clone(), prepared.edits),
        std::borrow::Cow::Owned(rewritten) => (std::sync::Arc::from(rewritten), prepared.edits),
    }
}

/// The largest embedded image a preview decodes, matching the previous
/// renderer's budget.
const DATA_IMAGE_MAX_ENCODED_BYTES: usize = 8 * 1024 * 1024;

/// The widest a link's destination tooltip may grow before it wraps.
///
/// A query string can be longer than the window is wide, and a tooltip is not
/// the place to read it in one line. The destination still wraps inside the
/// tooltip's own chrome, so the reader sees all of it without the plate
/// stretching past the edge of the screen.
const LINK_TOOLTIP_MAX_WIDTH: gpui::Rems = gpui::rems(32.0);

/// The tooltip a rendered link shows while the pointer rests on it.
///
/// A transcript states a destination only through the link's label, and a label
/// shortened for reading does not say where the link goes. The text view paints
/// this beside the pointer and keeps it while the pointer stays on the link, so
/// the builder only owns the content: the kit supplies the chrome, the delay and
/// the dismissal.
pub fn link_tooltip(
    url: &gpui::SharedString,
    window: &mut gpui::Window,
    cx: &mut App,
) -> gpui::AnyView {
    let destination = url.to_string();
    gpui_component::tooltip::Tooltip::element(move |_, _| {
        gpui::div()
            // `debug_bounds` looks the plate up by this name in tests; the
            // destination is the plate's only child, so seeing the plate is
            // seeing the destination.
            .debug_selector(|| "markdown-link-destination".to_string())
            .max_w(LINK_TOOLTIP_MAX_WIDTH)
            .child(destination.clone())
    })
    .build(window, cx)
}

/// Whether an embedded `data:` image URL fits within the preview's encoded-size
/// budget.
///
/// Since GPUI Kit 1.2.0 (`gpui-base`), returning an unchanged `data:` URI from
/// `TextView::image_source` delegates decoding and per-node caching to the text
/// view itself (covering both base64 raster images and inline UTF-8 SVGs). This
/// guard keeps the 8 MiB encoded-size ceiling in place before handing the URI
/// back to the text view.
pub fn is_within_data_image_budget(url: &str) -> bool {
    url.len() <= DATA_IMAGE_MAX_ENCODED_BYTES
}

/// Which surface a rendered document belongs to.
///
/// The distinction is presentation only: it selects the text view style and
/// nothing about parsing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MarkdownPresentation {
    /// A file preview or release note: the themed default.
    #[default]
    Document,
    /// An agent answer: the themed default.
    Agent,
    /// A reasoning thought: the themed default at the muted foreground.
    Thought,
}

/// Process-wide mirror of `SessionUiState::inline_code_highlight_enabled` so
/// every Markdown text view reflects the toggle immediately without threading
/// the flag through every renderer helper.
static INLINE_CODE_HIGHLIGHT_ENABLED: AtomicBool = AtomicBool::new(true);

/// Updates whether inline code spans render with tinted highlight coating.
pub fn set_inline_code_highlight_enabled(enabled: bool) {
    INLINE_CODE_HIGHLIGHT_ENABLED.store(enabled, Ordering::Relaxed);
}

/// Whether inline code spans currently render with tinted highlight coating.
pub fn inline_code_highlight_enabled() -> bool {
    INLINE_CODE_HIGHLIGHT_ENABLED.load(Ordering::Relaxed)
}

const INLINE_CODE_MIN_TINT_CHROMA: f32 = 0.08;
const INLINE_CODE_MIN_CONTRAST: f32 = 5.2;

fn rgb_chroma(color: Hsla) -> f32 {
    let rgba = Rgba::from(color.alpha(1.0));
    rgba.r.max(rgba.g).max(rgba.b) - rgba.r.min(rgba.g).min(rgba.b)
}

fn srgb_relative_luminance(color: Hsla) -> f32 {
    let rgba = Rgba::from(color.alpha(1.0));
    let linearize = |channel: f32| {
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linearize(rgba.r) + 0.7152 * linearize(rgba.g) + 0.0722 * linearize(rgba.b)
}

fn wcag_contrast_ratio(first: Hsla, second: Hsla) -> f32 {
    let (a, b) = (
        srgb_relative_luminance(first),
        srgb_relative_luminance(second),
    );
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn syntax_highlight_color(style: Option<gpui_component::highlighter::ThemeStyle>) -> Option<Hsla> {
    style.and_then(|entry| HighlightStyle::from(entry).color)
}

const VIBEX_DARK_THEME_NAME: &str = "Vibex Dark";
const VIBEX_DARK_INLINE_CODE_SEED: Hsla = Hsla {
    h: 20.0 / 360.0,
    s: 0.84,
    l: 0.71,
    a: 1.0,
};

fn is_vibex_dark_theme(theme: &gpui_component::Theme) -> bool {
    theme.is_dark() && theme.highlight_theme.name == VIBEX_DARK_THEME_NAME
}

/// Picks the active theme's signature chromatic hue for tinted inline code.
///
/// Custom/plugin themes that assign a chromatic `primary` take priority.
/// Built-in `vibex-dark` uses a warm orange seed matching `vibex-light` so
/// inline code stays visually distinct from blue file links (`#7FAEF9`)
/// instead of inheriting its indigo-blue `sidebar-primary`. Other themes use
/// `sidebar_primary` (the signature accent carried by built-in themes and
/// theme packs), falling back to their own syntax palette (`type`, `constant`,
/// `keyword`, `text.code.span`) and finally semantic `warning` / `info`.
fn inline_code_tint_seed(theme: &gpui_component::Theme) -> Hsla {
    if rgb_chroma(theme.primary) >= INLINE_CODE_MIN_TINT_CHROMA {
        return theme.primary;
    }
    if is_vibex_dark_theme(theme) {
        return VIBEX_DARK_INLINE_CODE_SEED;
    }
    let syntax = &theme.highlight_theme.style.syntax;
    let candidates = [
        Some(theme.sidebar_primary),
        syntax_highlight_color(syntax.type_),
        syntax_highlight_color(syntax.constant),
        syntax_highlight_color(syntax.keyword),
        syntax_highlight_color(syntax.text_code_span),
        Some(theme.warning),
        Some(theme.info),
    ];
    candidates
        .into_iter()
        .flatten()
        .find(|color| rgb_chroma(*color) >= INLINE_CODE_MIN_TINT_CHROMA)
        .unwrap_or(theme.warning)
}

/// Theme-adaptive, WCAG AA+ foreground and translucent pill background colors
/// for tinted inline code spans across built-in, custom, and plugin themes.
pub fn inline_code_tint_colors(theme: &gpui_component::Theme) -> (Hsla, Hsla) {
    let seed = inline_code_tint_seed(theme);
    let is_dark = theme.is_dark();
    let tint = |s: f32, l: f32, a: f32| Hsla { h: seed.h, s, l, a };
    let bg = tint(
        seed.s.clamp(0.28, 0.88),
        if is_dark { 0.56 } else { 0.50 },
        if is_dark { 0.15 } else { 0.10 },
    );
    let pill_surface = theme.background.alpha(1.0).blend(bg).alpha(1.0);
    let fg_s = seed.s.clamp(0.25, 0.82);

    let fg_l = if is_dark {
        let mut lo = seed.l.clamp(0.58, 0.84);
        if wcag_contrast_ratio(tint(fg_s, lo, 1.0), pill_surface) >= INLINE_CODE_MIN_CONTRAST {
            lo
        } else {
            let mut hi = 0.94_f32;
            for _ in 0..14 {
                let mid = (lo + hi) * 0.5;
                if wcag_contrast_ratio(tint(fg_s, mid, 1.0), pill_surface)
                    >= INLINE_CODE_MIN_CONTRAST
                {
                    hi = mid;
                } else {
                    lo = mid;
                }
            }
            hi
        }
    } else {
        let mut hi = seed.l.clamp(0.20, 0.48);
        if wcag_contrast_ratio(tint(fg_s, hi, 1.0), pill_surface) >= INLINE_CODE_MIN_CONTRAST {
            hi
        } else {
            let mut lo = 0.08_f32;
            for _ in 0..14 {
                let mid = (lo + hi) * 0.5;
                if wcag_contrast_ratio(tint(fg_s, mid, 1.0), pill_surface)
                    >= INLINE_CODE_MIN_CONTRAST
                {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            lo
        }
    };

    (tint(fg_s, fg_l, 1.0), bg)
}

/// The style a presentation renders with.
///
/// Mirrors the component theme adapter while enabling `gpui-base`'s adaptive
/// horizontal-scroll table layout (`overflow.x = Scroll`) so wide tables wrap
/// down to their column floor and scroll horizontally rather than crushing cells.
pub fn text_view_style(presentation: MarkdownPresentation, cx: &App) -> Option<TextViewStyle> {
    let theme = cx.theme();
    match presentation {
        MarkdownPresentation::Thought => {
            let mut style = themed_text_view_style(theme)
                .with_foreground(theme.muted_foreground)
                .with_strong(HighlightStyle {
                    color: Some(theme.foreground),
                    ..Default::default()
                });
            if inline_code_highlight_enabled() {
                let (fg, bg) = inline_code_tint_colors(theme);
                let muted_fg = fg.opacity(0.82);
                let muted_bg = bg.opacity(0.75);
                let pill_style = StyleRefinement::default()
                    .bg(muted_bg)
                    .text_color(muted_fg)
                    .rounded(px(4.0))
                    .px(px(4.0))
                    .py(px(0.5));
                style = style
                    .with_inline_code(HighlightStyle {
                        color: Some(muted_fg),
                        background_color: Some(muted_bg),
                        ..Default::default()
                    })
                    .with_inline_code_style(pill_style);
            }
            Some(style)
        }
        MarkdownPresentation::Document | MarkdownPresentation::Agent => {
            Some(themed_text_view_style(theme))
        }
    }
}

/// The base rich-text style the component theme derives.
///
/// Mirrors the component adapter: a text view that carries its own style
/// replaces the installed defaults wholesale, so the theme's palette and the
/// corner radii it gives code blocks and tables are repeated here.
fn themed_text_view_style(theme: &gpui_component::Theme) -> TextViewStyle {
    let radius = theme.semantic_tokens().radius.md;
    let mut table = StyleRefinement::default();
    table.corner_radii.top_left = Some(radius.into());
    table.corner_radii.top_right = Some(radius.into());
    table.corner_radii.bottom_left = Some(radius.into());
    table.corner_radii.bottom_right = Some(radius.into());
    table.overflow.x = Some(Overflow::Scroll);
    let code_block = StyleRefinement {
        corner_radii: table.corner_radii.clone(),
        ..StyleRefinement::default()
    };
    let table_head = StyleRefinement::default()
        .bg(theme.table_head)
        .text_color(theme.table_head_foreground);

    let (inline_highlight, inline_box_style) = if inline_code_highlight_enabled() {
        let (fg, bg) = inline_code_tint_colors(theme);
        (
            HighlightStyle {
                color: Some(fg),
                background_color: Some(bg),
                ..Default::default()
            },
            StyleRefinement::default()
                .bg(bg)
                .text_color(fg)
                .rounded(px(4.0))
                .px(px(4.0))
                .py(px(0.5)),
        )
    } else {
        (
            HighlightStyle {
                background_color: Some(theme.accent),
                ..Default::default()
            },
            StyleRefinement::default().rounded(px(4.0)).px(px(3.0)),
        )
    };

    TextViewStyle::default()
        .with_foreground(theme.foreground)
        .with_muted_foreground(theme.muted_foreground)
        .with_link(theme.link)
        .with_link_hover(theme.link_hover)
        .with_selection(theme.selection)
        .with_code_background(theme.muted)
        .with_border(theme.border)
        .with_code_block(code_block)
        .with_table(table)
        .with_table_head(table_head)
        // The component adapter gives table body rows a hover wash; a style
        // built here replaces that adapter wholesale, so the wash has to be
        // named again or a themed table stops answering the pointer.
        .with_table_row_hover(theme.table_hover)
        .with_inline_code(inline_highlight)
        .with_inline_code_style(inline_box_style)
        .with_dark(theme.is_dark())
}

/// Apply Vibex's shared rich Markdown extensions (GitHub Alert block surfaces,
/// native LaTeX math, and Mermaid/PlantUML diagram rendering) onto a
/// [`MarkdownExtensions`] registry.
pub(crate) fn apply_rich_markdown_extensions(extensions: MarkdownExtensions) -> MarkdownExtensions {
    extensions
        .block_surface("note", |_, cx| {
            github_alert_surface(GitHubAlertKind::Note, cx)
        })
        .block_surface("tip", |_, cx| {
            github_alert_surface(GitHubAlertKind::Tip, cx)
        })
        .block_surface("important", |_, cx| {
            github_alert_surface(GitHubAlertKind::Important, cx)
        })
        .block_surface("warning", |_, cx| {
            github_alert_surface(GitHubAlertKind::Warning, cx)
        })
        .block_surface("caution", |_, cx| {
            github_alert_surface(GitHubAlertKind::Caution, cx)
        })
        .plugin(DisplayMathPlugin::new())
        .plugin(InlineMathPlugin::new())
        .plugin(DiagramMarkdownPlugin::new())
}

/// Markdown extensions for workspace document previews in the editor:
/// YAML frontmatter rendering (`FrontmatterPlugin`), GitHub alerts, LaTeX math,
/// and Mermaid/PlantUML diagrams.
pub(crate) fn document_markdown_extensions() -> MarkdownExtensions {
    apply_rich_markdown_extensions(
        MarkdownExtensions::default()
            .frontmatter()
            .plugin(FrontmatterPlugin::new()),
    )
    .parser_revision(DOCUMENT_MARKDOWN_PARSER_REVISION)
}

/// Path-aware document Markdown extensions: enables `gpui-base`'s MDX JSX and
/// expression constructs for `.mdx` files while preserving raw HTML for
/// standard `.md` / `.markdown` documents.
pub(crate) fn document_markdown_extensions_for_path(path: &str) -> MarkdownExtensions {
    let is_mdx = std::path::Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("mdx"));
    if is_mdx {
        apply_rich_markdown_extensions(
            MarkdownExtensions::default()
                .frontmatter()
                .mdx()
                .plugin(FrontmatterPlugin::new()),
        )
        .parser_revision(DOCUMENT_MDX_MARKDOWN_PARSER_REVISION)
    } else {
        document_markdown_extensions()
    }
}

/// Quiet top-right action strip for fenced code blocks: displays the optional
/// language tag alongside a one-click copy button.
pub(crate) fn code_block_actions(
    block: &CodeBlock,
    _window: &mut Window,
    cx: &mut App,
) -> gpui::AnyElement {
    let theme = cx.theme();
    let lang = block
        .lang()
        .map(|lang| lang.trim().to_string())
        .filter(|lang| !lang.is_empty());
    let code = block.code();
    let ui_font = theme.font_family.clone();

    h_flex()
        .items_center()
        .gap_1()
        .px_1()
        .when_some(lang, |this, lang| {
            this.child(
                div()
                    .font_family(ui_font)
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .px_1()
                    .child(lang),
            )
        })
        .child(
            Clipboard::new("copy-code-block")
                .xsmall()
                .value(code)
                .tooltip(locale::text("Copy code", "复制代码", "複製程式碼"))
                .accessibility_label(locale::text("Copy code", "复制代码", "複製程式碼")),
        )
        .into_any_element()
}

/// Quiet action strip rendered below Markdown tables for copying the table as
/// GFM Markdown or RFC-4180 CSV.
pub(crate) fn table_actions(
    table: &TableData,
    _window: &mut Window,
    _cx: &mut App,
) -> gpui::AnyElement {
    let markdown = table.markdown.clone();
    let csv = table_data_to_csv(table);

    h_flex()
        .w_full()
        .justify_end()
        .items_center()
        .gap_1()
        .child(
            Clipboard::new("copy-table-markdown")
                .xsmall()
                .label("Markdown")
                .value(markdown)
                .tooltip(locale::text(
                    "Copy table as Markdown",
                    "复制为 Markdown 表格",
                    "複製為 Markdown 表格",
                ))
                .accessibility_label(locale::text(
                    "Copy table as Markdown",
                    "复制为 Markdown 表格",
                    "複製為 Markdown 表格",
                )),
        )
        .child(
            Clipboard::new("copy-table-csv")
                .xsmall()
                .label("CSV")
                .value(csv)
                .tooltip(locale::text(
                    "Copy table as CSV",
                    "复制为 CSV",
                    "複製為 CSV",
                ))
                .accessibility_label(locale::text(
                    "Copy table as CSV",
                    "复制为 CSV",
                    "複製為 CSV",
                )),
        )
        .into_any_element()
}

/// Serialize a [`TableData`] snapshot as RFC-4180 CSV.
pub(crate) fn table_data_to_csv(table: &TableData) -> String {
    fn push_csv_row(out: &mut String, cells: &[String]) {
        for (ix, cell) in cells.iter().enumerate() {
            if ix > 0 {
                out.push(',');
            }
            if cell.contains([',', '"', '\n', '\r']) {
                out.push('"');
                for ch in cell.chars() {
                    if ch == '"' {
                        out.push_str("\"\"");
                    } else {
                        out.push(ch);
                    }
                }
                out.push('"');
            } else {
                out.push_str(cell);
            }
        }
    }

    let mut out = String::new();
    if !table.headers.is_empty() {
        push_csv_row(&mut out, &table.headers);
    }
    for row in &table.rows {
        if !out.is_empty() {
            out.push('\n');
        }
        push_csv_row(&mut out, row);
    }
    out
}

#[derive(Clone, Copy)]
enum GitHubAlertKind {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

fn github_alert_surface(kind: GitHubAlertKind, cx: &App) -> Div {
    let theme = cx.theme();
    let radius = theme.semantic_tokens().radius.md;
    let (accent, icon, title) = match kind {
        GitHubAlertKind::Note => (
            theme.info,
            Icon::new(IconName::Info),
            locale::text("Note", "说明", "說明"),
        ),
        GitHubAlertKind::Tip => (
            theme.success,
            Icon::default().path("icons/vibex/sparkles.svg"),
            locale::text("Tip", "提示", "提示"),
        ),
        GitHubAlertKind::Important => (
            theme.link,
            Icon::new(IconName::Star),
            locale::text("Important", "重要", "重要"),
        ),
        GitHubAlertKind::Warning => (
            theme.warning,
            Icon::new(IconName::TriangleAlert),
            locale::text("Warning", "注意", "注意"),
        ),
        GitHubAlertKind::Caution => (
            theme.danger,
            Icon::default().path("icons/vibex/shield-alert.svg"),
            locale::text("Caution", "警告", "警告"),
        ),
    };

    v_flex()
        .w_full()
        .min_w_0()
        .rounded(radius)
        .border_1()
        .border_color(accent.opacity(0.28))
        .border_l(px(3.0))
        .bg(accent.opacity(0.08))
        .px_3()
        .py_2p5()
        .gap_1p5()
        .child(
            h_flex()
                .items_center()
                .gap_1p5()
                .text_xs()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(accent)
                .child(icon.size(px(14.0)).text_color(accent))
                .child(title),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext as _, Context, IntoElement, Render, TestAppContext, Window, div, px};

    /// The theme a surface's own style is derived from.
    fn themed_component_theme() -> gpui_component::Theme {
        gpui_component::Theme::default()
    }

    /// A style built here replaces the component adapter wholesale, so it has
    /// to carry the table row wash the adapter installs. The kit added the wash
    /// in 0.9.1; dropping it would leave every themed table inert to the
    /// pointer while the unthemed ones still answered it.
    #[test]
    fn the_themed_style_keeps_the_table_row_hover_wash() {
        let theme = themed_component_theme();
        let style = themed_text_view_style(&theme);
        assert_eq!(style.table_row_hover(), Some(theme.table_hover));
        assert_eq!(style.table().overflow.x, Some(Overflow::Scroll));
    }

    #[test]
    fn inline_code_highlight_setting_toggles_tinted_foreground_and_coating() {
        let theme = themed_component_theme();
        let previous = inline_code_highlight_enabled();

        set_inline_code_highlight_enabled(true);
        let tinted = themed_text_view_style(&theme);
        let (expected_fg, expected_bg) = inline_code_tint_colors(&theme);
        assert_eq!(tinted.inline_code().color, Some(expected_fg));
        assert_eq!(tinted.inline_code().background_color, Some(expected_bg));

        set_inline_code_highlight_enabled(false);
        let plain = themed_text_view_style(&theme);
        assert_eq!(plain.inline_code().color, None);
        assert_eq!(plain.inline_code().background_color, Some(theme.accent));

        set_inline_code_highlight_enabled(previous);
    }

    #[test]
    fn inline_code_tint_adapts_to_selected_theme_and_keeps_aa_contrast() {
        let mut catppuccin = themed_component_theme();
        catppuccin.sidebar_primary = gpui::rgb(0x8839ef).into();
        let (cat_fg, cat_bg) = inline_code_tint_colors(&catppuccin);

        let mut gruvbox = themed_component_theme();
        gruvbox.sidebar_primary = gpui::rgb(0x066678).into();
        let (gruv_fg, gruv_bg) = inline_code_tint_colors(&gruvbox);

        let mut custom_emerald = themed_component_theme();
        custom_emerald.primary = gpui::rgb(0x10b981).into();
        custom_emerald.sidebar_primary = gpui::rgb(0x8839ef).into();
        let (em_fg, _) = inline_code_tint_colors(&custom_emerald);

        // Distinct themes produce distinct hues instead of hardcoded orange.
        assert!((cat_fg.h - gruv_fg.h).abs() > 0.10);
        assert!((cat_bg.h - gruv_bg.h).abs() > 0.10);
        // A chromatic custom `primary` takes precedence over `sidebar_primary`.
        assert!((em_fg.h - cat_fg.h).abs() > 0.10);

        // Every bundled light and dark theme maintains WCAG AA+ readability on
        // its composited pill surface, and `vibex-dark` uses warm orange to
        // stay visually distinct from blue file links.
        assert_eq!(
            vibex_ui::default_theme(vibex_ui::GpuiThemeMode::Dark)
                .name
                .as_ref(),
            VIBEX_DARK_THEME_NAME
        );
        let mut vibex_dark_hue = None;
        let mut catppuccin_mocha_hue = None;
        for mode in vibex_ui::GpuiThemeMode::ALL {
            for definition in vibex_ui::themes_for(mode) {
                let mut theme = gpui_component::Theme::default();
                theme.mode = if mode.is_dark() {
                    gpui_component::ThemeMode::Dark
                } else {
                    gpui_component::ThemeMode::Light
                };
                theme.background = crate::theme::semantic_color_for(&definition, "background");
                theme.foreground = crate::theme::semantic_color_for(&definition, "foreground");
                theme.primary = crate::theme::semantic_color_for(&definition, "primary");
                theme.sidebar_primary =
                    crate::theme::semantic_color_for(&definition, "sidebar-primary");
                theme.warning = crate::theme::semantic_color_for(&definition, "warning");
                theme.info = crate::theme::semantic_color_for(&definition, "chart-category-1");
                if let Ok(style) = serde_json::from_str::<
                    gpui_component::highlighter::HighlightThemeStyle,
                >(&definition.highlight_json)
                {
                    let mut highlight = if mode.is_dark() {
                        gpui_component::highlighter::HighlightTheme::default_dark()
                    } else {
                        gpui_component::highlighter::HighlightTheme::default_light()
                    };
                    let highlight_mut = std::sync::Arc::make_mut(&mut highlight);
                    highlight_mut.name = definition.name.to_string();
                    highlight_mut.style = style;
                    theme.highlight_theme = highlight;
                }

                let (fg, bg) = inline_code_tint_colors(&theme);
                let pill_surface = theme.background.alpha(1.0).blend(bg).alpha(1.0);
                let contrast = wcag_contrast_ratio(fg, pill_surface);
                assert!(
                    contrast >= 4.5,
                    "{} ({:?}): inline code contrast too low ({contrast:.2}:1), fg={fg:?}, bg={bg:?}",
                    definition.id,
                    mode
                );
                if definition.id.as_ref() == "vibex-dark" {
                    assert!(
                        (10.0 / 360.0..=35.0 / 360.0).contains(&fg.h)
                            && (10.0 / 360.0..=35.0 / 360.0).contains(&bg.h),
                        "vibex-dark inline code should use warm orange, got fg={fg:?}, bg={bg:?}"
                    );
                    vibex_dark_hue = Some(fg.h);
                } else if definition.id.as_ref() == "catppuccin-mocha" {
                    catppuccin_mocha_hue = Some(fg.h);
                }
            }
        }
        let vibex_dark_h = vibex_dark_hue.expect("vibex-dark theme should be audited");
        let catppuccin_h = catppuccin_mocha_hue.expect("catppuccin-mocha theme should be audited");
        assert!(
            (vibex_dark_h - catppuccin_h).abs() > 0.20,
            "non-Vibex dark themes should keep their own accent hue"
        );
    }

    #[test]
    fn table_data_csv_quotes_commas_quotes_and_newlines() {
        let table = TableData {
            headers: vec!["Name".into(), "Note".into()],
            rows: vec![vec!["Vibex".into(), "Fast, \"native\"\nUI".into()]],
            markdown: String::new(),
            span: None,
        };
        assert_eq!(
            table_data_to_csv(&table),
            "Name,Note\nVibex,\"Fast, \"\"native\"\"\nUI\""
        );
    }

    /// Timeline Markdown surfaces never enable `gpui-base`'s `StreamFadeTracker`
    /// opacity fade so Markdown inline/block reparses cannot turn already-shown
    /// text transparent and re-fade it back in.
    #[test]
    fn timeline_text_motion_never_schedules_re_fade_on_reparses() {
        for streaming in [true, false] {
            let motion = timeline_text_motion(streaming);
            assert_eq!(motion.stream_fade(), std::time::Duration::ZERO);
            assert_eq!(motion.stream_fade_stagger(), std::time::Duration::ZERO);
        }
    }

    struct TooltipHost {
        view: gpui::AnyView,
    }

    impl Render for TooltipHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().child(self.view.clone())
        }
    }

    /// A link's tooltip states where the link goes, which the label may hide.
    #[gpui::test]
    fn a_links_tooltip_names_its_destination(cx: &mut TestAppContext) {
        cx.update(gpui_component::init);
        let url = "file:///tmp/report.json";
        let (_, cx) = cx.add_window_view(|window, cx| TooltipHost {
            view: link_tooltip(&gpui::SharedString::from(url), window, cx),
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.refresh();
            let _ = window.draw(cx);
        });
        let painted = cx
            .debug_bounds("markdown-link-destination")
            .unwrap_or_else(|| panic!("the tooltip should paint {url}"));
        assert!(
            painted.size.width > px(0.0) && painted.size.height > px(0.0),
            "the destination must take room in the tooltip, got {painted:?}"
        );
    }

    #[gpui::test]
    fn streaming_append_keeps_selection_and_accepts_unicode_and_corrections(
        cx: &mut TestAppContext,
    ) {
        cx.update(gpui_component::init);
        let initial = "**已有段落**\n\n";
        let state =
            cx.update(|cx| cx.new(|cx| TextViewState::markdown(initial, cx).selectable(true)));
        cx.run_until_parked();
        state.update(cx, |state, cx| state.select_all(cx));
        let appended = "**已有段落**\n\n下一段 🦀";
        state.update(cx, |state, cx| {
            update_timeline_text(state, initial, appended, true, cx)
        });
        cx.run_until_parked();
        state.read_with(cx, |state, _| {
            assert!(state.rendered_text().as_str().contains("下一段 🦀"));
            assert!(state.selected_text().contains("已有段落"));
        });
        state.update(cx, |state, cx| {
            update_timeline_text(state, appended, "修订后的内容", false, cx)
        });
        cx.run_until_parked();
        state.read_with(cx, |state, _| {
            assert_eq!(state.rendered_text().as_str().trim(), "修订后的内容")
        });
    }

    #[gpui::test]
    fn cjk_bold_beside_punctuation_renders_without_literal_asterisks(cx: &mut TestAppContext) {
        cx.update(gpui_component::init);
        let partial: std::sync::Arc<str> =
            std::sync::Arc::from("你截图里看到的是**默认分支（`main`）");
        let (prepared_partial, _) = prepare_markdown_source(&partial);
        let state = cx.update(|cx| {
            cx.new(|cx| TextViewState::markdown(&prepared_partial, cx).selectable(true))
        });
        cx.run_until_parked();

        let closed: std::sync::Arc<str> =
            std::sync::Arc::from("你截图里看到的是**默认分支（`main`）**下的状态");
        let (prepared_closed, edits) = prepare_markdown_source(&closed);
        assert!(!edits.is_empty());
        state.update(cx, |state, cx| {
            update_timeline_text(state, &prepared_partial, &prepared_closed, true, cx)
        });
        cx.run_until_parked();
        state.read_with(cx, |state, _| {
            let rendered = state.rendered_text();
            assert_eq!(
                rendered.as_str().trim(),
                "你截图里看到的是默认分支（main）下的状态"
            );
            assert!(!rendered.as_str().contains("**"));
            assert!(!rendered.as_str().contains("<strong>"));
        });

        let extended: std::sync::Arc<str> =
            std::sync::Arc::from("你截图里看到的是**默认分支（`main`）**下的状态，后续");
        let (prepared_extended, _) = prepare_markdown_source(&extended);
        state.update(cx, |state, cx| {
            update_timeline_text(state, &prepared_closed, &prepared_extended, false, cx)
        });
        cx.run_until_parked();
        state.read_with(cx, |state, _| {
            assert_eq!(
                state.rendered_text().as_str().trim(),
                "你截图里看到的是默认分支（main）下的状态，后续"
            );
        });
    }

    #[gpui::test]
    fn cjk_emphasis_works_across_blocks_styles_and_source_selection(cx: &mut TestAppContext) {
        cx.update(gpui_component::init);
        let source: std::sync::Arc<str> = std::sync::Arc::from(concat!(
            "**涨幅：**5%\n\n",
            "- **注意：**这里\n",
            "- 这是*「斜体」*和~~删除：~~了以及***「重点」***中\n\n",
            "| 列 |\n",
            "| --- |\n",
            "| **默认分支（`main`）**下的状态 |",
        ));
        let (prepared, edits) = prepare_markdown_source(&source);
        assert!(!edits.is_empty());
        let state =
            cx.update(|cx| cx.new(|cx| TextViewState::markdown(&prepared, cx).selectable(true)));
        cx.run_until_parked();
        state.update(cx, |state, cx| state.select_all(cx));
        state.read_with(cx, |state, _| {
            let rendered = state.rendered_text();
            let text = rendered.as_str();
            assert!(text.contains("涨幅：5%"), "got: {text:?}");
            assert!(text.contains("注意：这里"), "got: {text:?}");
            assert!(
                text.contains("这是「斜体」和删除：了以及「重点」中"),
                "got: {text:?}"
            );
            assert!(text.contains("默认分支（main）下的状态"), "got: {text:?}");
            assert!(!text.contains("**"), "got: {text:?}");
            assert!(!text.contains("~~"), "got: {text:?}");
            assert!(!text.contains("<strong>"), "got: {text:?}");
            assert!(!text.contains("<em>"), "got: {text:?}");
            assert!(!text.contains("<del>"), "got: {text:?}");

            if let Some(range) = state.selected_source_range() {
                let mapped = map_prepared_source_range(&edits, range);
                let slice = &source[mapped];
                assert!(
                    slice.contains("**默认分支（`main`）**下的状态"),
                    "mapped selection should recover original Markdown, got: {slice:?}"
                );
                assert!(!slice.contains("<strong>"));
            }
        });
    }

    struct RichDocumentHost {
        state: gpui::Entity<TextViewState>,
    }

    impl Render for RichDocumentHost {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let mut view = TextView::new(&self.state)
                .selectable(true)
                .code_block_actions(code_block_actions)
                .table_actions(table_actions)
                .markdown_extensions(document_markdown_extensions());
            if let Some(style) = text_view_style(MarkdownPresentation::Document, cx) {
                view = view.style(style);
            }
            div().w(px(640.0)).child(view)
        }
    }

    #[gpui::test]
    fn document_extensions_render_frontmatter_alerts_math_diagrams_and_preserve_currency(
        cx: &mut TestAppContext,
    ) {
        cx.update(gpui_component::init);
        let source = concat!(
            "---\n",
            "title: Spec\n",
            "owner: vibex\n",
            "---\n\n",
            "> [!NOTE]\n",
            "> Alert body.\n\n",
            "Spent $5 and $10 on coffee, while $E = mc^2$ holds.\n\n",
            "$$\n",
            "\\sum_{i=1}^{n} \\frac{1}{i}\n",
            "$$\n\n",
            "```mermaid\n",
            "flowchart LR\n",
            "  A[Input] --> B[Output]\n",
            "```\n\n",
            "| Col |\n",
            "| --- |\n",
            "| Val |\n",
        );
        let state = cx.update(|cx| cx.new(|cx| TextViewState::markdown(source, cx)));
        let (_, cx) = cx.add_window_view(|_, _| RichDocumentHost {
            state: state.clone(),
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.refresh();
            let _ = window.draw(cx);
        });
        cx.run_until_parked();
        state.read_with(cx, |state, _| {
            let rendered = state.rendered_text();
            let text = rendered.as_str();
            assert!(
                text.contains("title: Spec"),
                "frontmatter missing: {text:?}"
            );
            assert!(text.contains("Alert body."), "alert body missing: {text:?}");
            assert!(
                text.contains("$5 and $10"),
                "currency prose must stay literal: {text:?}"
            );
            assert!(text.contains('∑'), "display math missing: {text:?}");
            assert!(text.contains("Input"), "mermaid summary missing: {text:?}");
        });
    }
}
