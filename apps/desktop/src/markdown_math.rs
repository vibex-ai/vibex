//! Native LaTeX math rendering plugins for `gpui-base`'s `TextView`.
//!
//! `gpui-base` enables `markdown-rs`'s `math_text` (`$...$`) and `math_flow`
//! (`$$...$$`) constructs by default and delegates their presentation to
//! application-registered [`MarkdownPlugin`] implementations. Without plugins,
//! inline math falls back to literal text and display math falls back to a
//! plain code block.
//!
//! This module implements both plugins with zero external dependencies:
//! - [`DisplayMathPlugin`] handles block `$$...$$` equations (centered display
//!   layout with stacked fractions, radical bars, large operator limits,
//!   matrices/cases, and a quiet copy-LaTeX control).
//! - [`InlineMathPlugin`] handles inline `$...$` expressions while declining
//!   ordinary currency prose such as `"$5 and $10"` so `gpui-base` restores it
//!   as normal Markdown prose.

use gpui::{
    AnyElement, App, FontWeight, IntoElement, ParentElement as _, SharedString, Styled as _,
    Window, div, prelude::FluentBuilder as _, px,
};
use gpui_base::text::{
    InlineElement, InlineRenderContext, MarkdownNode, MarkdownParseContext, MarkdownPlugin,
    markdown_ast,
};
use gpui_component::{ActiveTheme as _, Sizable as _, clipboard::Clipboard, h_flex, v_flex};

use crate::locale;

const DISPLAY_MATH_NODE_NAME: &str = "vibex-display-math";
const INLINE_MATH_NODE_NAME: &str = "vibex-inline-math";

#[derive(Debug, Clone, PartialEq)]
struct ParsedMath {
    raw: SharedString,
    exprs: Vec<MathExpr>,
}

/// Block-level `$$...$$` LaTeX math plugin for `TextView`.
#[derive(Default, Clone, Copy)]
pub struct DisplayMathPlugin;

impl DisplayMathPlugin {
    pub fn new() -> Self {
        Self
    }
}

impl MarkdownPlugin for DisplayMathPlugin {
    fn is_block(&self) -> bool {
        true
    }

    fn name(&self) -> &str {
        DISPLAY_MATH_NODE_NAME
    }

    fn parse(
        &self,
        node: &markdown_ast::Node,
        cx: &MarkdownParseContext<'_>,
    ) -> Option<MarkdownNode> {
        let markdown_ast::Node::Math(math) = node else {
            return None;
        };
        let raw = math.value.trim();
        if raw.is_empty() {
            return None;
        }
        let exprs = parse_latex(raw);
        let plain = math_exprs_to_plain_text(&exprs);
        let markdown = cx
            .node_source(node)
            .map(str::to_string)
            .unwrap_or_else(|| format!("$$\n{raw}\n$$"));
        Some(
            MarkdownNode::new(
                DISPLAY_MATH_NODE_NAME,
                ParsedMath {
                    raw: SharedString::from(raw.to_string()),
                    exprs,
                },
            )
            .text(plain)
            .markdown(markdown)
            .accessibility_label(format!("Math formula: {raw}")),
        )
    }

    fn render(&self, node: &MarkdownNode, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Some(parsed) = node.data::<ParsedMath>() else {
            return div().child(node.as_text().to_string()).into_any_element();
        };
        let theme = cx.theme();
        let fg = theme.foreground;
        let muted_fg = theme.muted_foreground;
        let bg = theme.muted.opacity(0.45);
        let border = theme.border;
        let radius = theme.semantic_tokens().radius.md;
        let font_size = px(15.5);
        let raw_tex = parsed.raw.clone();
        let copy_id = SharedString::from(format!(
            "copy-math-{}",
            node.source_range().map_or(0, |r| r.start)
        ));

        div()
            .relative()
            .w_full()
            .min_w_0()
            .rounded(radius)
            .bg(bg)
            .border_1()
            .border_color(border)
            .px_4()
            .py_3()
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .justify_center()
                    .items_center()
                    .pr_7()
                    .child(render_expr_list(&parsed.exprs, font_size, fg, true)),
            )
            .child(
                div()
                    .absolute()
                    .top_1p5()
                    .right_1p5()
                    .text_color(muted_fg)
                    .child(
                        Clipboard::new(copy_id)
                            .xsmall()
                            .value(raw_tex)
                            .tooltip(locale::text("Copy LaTeX", "复制 LaTeX", "複製 LaTeX"))
                            .accessibility_label(locale::text(
                                "Copy LaTeX",
                                "复制 LaTeX",
                                "複製 LaTeX",
                            )),
                    ),
            )
            .into_any_element()
    }
}

/// Inline `$...$` LaTeX math plugin for `TextView`.
#[derive(Default, Clone, Copy)]
pub struct InlineMathPlugin;

impl InlineMathPlugin {
    pub fn new() -> Self {
        Self
    }
}

impl MarkdownPlugin for InlineMathPlugin {
    fn is_block(&self) -> bool {
        false
    }

    fn name(&self) -> &str {
        INLINE_MATH_NODE_NAME
    }

    fn parse(
        &self,
        node: &markdown_ast::Node,
        cx: &MarkdownParseContext<'_>,
    ) -> Option<MarkdownNode> {
        let markdown_ast::Node::InlineMath(math) = node else {
            return None;
        };
        if !looks_like_inline_math(&math.value) {
            return None;
        }
        let raw = math.value.trim();
        let exprs = parse_latex(raw);
        let plain = math_exprs_to_plain_text(&exprs);
        let markdown = cx
            .node_source(node)
            .map(str::to_string)
            .unwrap_or_else(|| format!("${raw}$"));
        Some(
            MarkdownNode::new(
                INLINE_MATH_NODE_NAME,
                ParsedMath {
                    raw: SharedString::from(raw.to_string()),
                    exprs,
                },
            )
            .text(plain)
            .markdown(markdown)
            .accessibility_label(format!("Math: {raw}")),
        )
    }

    fn render_inline(
        &self,
        node: &MarkdownNode,
        context: &InlineRenderContext,
        _window: &mut Window,
        cx: &mut App,
    ) -> Option<InlineElement> {
        let parsed = node.data::<ParsedMath>()?;
        let fg = context.text_style().color;
        let _ = cx;
        let font_size = context.font_size();
        let has_tall_structure = exprs_have_tall_structure(&parsed.exprs);
        let element = h_flex().items_center().px(px(2.0)).child(render_expr_list(
            &parsed.exprs,
            font_size,
            fg,
            false,
        ));
        let mut inline = InlineElement::new(element);
        if !has_tall_structure {
            // Align ordinary inline expressions close to the surrounding text baseline.
            inline = inline.with_baseline(font_size * 0.92);
        }
        Some(inline)
    }
}

/// Distinguish real inline LaTeX math (`$x^2 + y^2 = r^2$`, `$\alpha$`, `$O(n)$`)
/// from currency prose like `"spent $5 and $10"` which `markdown-rs` also lexes
/// as `Node::InlineMath` when `math_text` is enabled.
pub(crate) fn looks_like_inline_math(raw: &str) -> bool {
    if raw.is_empty() || raw.contains('\n') || raw.contains('\r') {
        return false;
    }
    // Pandoc / KaTeX rule: inline math does not open or close with whitespace.
    if raw.starts_with(char::is_whitespace) || raw.ends_with(char::is_whitespace) {
        return false;
    }
    // Any LaTeX backslash command, script, or brace group is unambiguously math.
    if raw.contains('\\') || raw.contains('^') || raw.contains('_') || raw.contains('{') {
        return true;
    }
    // Currency prose: starts with digits followed by space and ordinary words ("5 and", "10 per month").
    let mut chars = raw.chars().peekable();
    if chars.peek().is_some_and(|ch| ch.is_ascii_digit()) {
        let after_number =
            raw.trim_start_matches(|ch: char| ch.is_ascii_digit() || ch == '.' || ch == ',');
        if after_number.starts_with(char::is_whitespace) {
            let tail = after_number.trim_start();
            if tail
                .chars()
                .next()
                .is_some_and(|ch| ch.is_ascii_alphabetic())
                && !raw.contains(['=', '<', '>', '+', '-', '*', '/', '|'])
            {
                return false;
            }
        }
    }
    // Explicit math relations / operators without long prose sentences.
    if raw.contains([
        '=', '<', '>', '+', '±', '×', '÷', '≠', '≤', '≥', '≈', '∈', '→',
    ]) {
        return true;
    }
    let words: Vec<&str> = raw.split_whitespace().collect();
    if words.len() >= 3 && !raw.contains(['(', ')', '[', ']', '|', '-', '*', '/']) {
        return false;
    }
    // Single short variable/call/expression like `x`, `n`, `f(x)`, `a - b`, `|S|`.
    raw.len() <= 48
        && !raw
            .chars()
            .all(|ch| ch.is_ascii_digit() || ch == '.' || ch == ',')
}

#[derive(Debug, Clone, PartialEq)]
enum MathExpr {
    Symbol {
        text: String,
        italic: bool,
        bold: bool,
        mono: bool,
    },
    Op(String),
    Space(f32),
    Group(Vec<MathExpr>),
    Frac {
        num: Vec<MathExpr>,
        den: Vec<MathExpr>,
        bar: bool,
    },
    Sqrt {
        index: Option<Vec<MathExpr>>,
        body: Vec<MathExpr>,
    },
    Script {
        base: Box<MathExpr>,
        sub: Option<Vec<MathExpr>>,
        sup: Option<Vec<MathExpr>>,
    },
    BigOp {
        symbol: String,
        limits_above_below: bool,
        sub: Option<Vec<MathExpr>>,
        sup: Option<Vec<MathExpr>>,
    },
    Delimited {
        left: String,
        right: String,
        body: Vec<MathExpr>,
    },
    Matrix {
        kind: MatrixKind,
        rows: Vec<Vec<Vec<MathExpr>>>,
    },
    Accent {
        kind: AccentKind,
        body: Vec<MathExpr>,
    },
    Text(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MatrixKind {
    Plain,
    Paren,
    Bracket,
    Brace,
    Bar,
    DoubleBar,
    Cases,
    Aligned,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AccentKind {
    Overline,
    Underline,
    Hat,
    Tilde,
    VecArrow,
    Dot,
    Ddot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct TextStyleMode {
    force_upright: bool,
    bold: bool,
    mono: bool,
    blackboard: bool,
}

struct LatexParser<'a> {
    input: &'a str,
    pos: usize,
}

impl<'a> LatexParser<'a> {
    fn new(input: &'a str) -> Self {
        Self { input, pos: 0 }
    }

    fn rest(&self) -> &'a str {
        &self.input[self.pos..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += ch.len_utf8();
        Some(ch)
    }

    fn skip_whitespace(&mut self) {
        while let Some(ch) = self.peek() {
            if ch.is_whitespace() {
                self.bump();
            } else {
                break;
            }
        }
    }

    fn starts_with(&self, s: &str) -> bool {
        self.rest().starts_with(s)
    }

    fn parse_sequence(&mut self, stop_at: &[&str], style: TextStyleMode) -> Vec<MathExpr> {
        let mut out = Vec::new();
        while self.pos < self.input.len() {
            self.skip_whitespace();
            if self.pos >= self.input.len() {
                break;
            }
            if stop_at.iter().any(|token| self.starts_with(token)) {
                break;
            }
            if let Some(expr) = self.parse_atom_with_scripts(style) {
                out.push(expr);
            }
        }
        out
    }

    fn parse_atom_with_scripts(&mut self, style: TextStyleMode) -> Option<MathExpr> {
        let mut base = self.parse_atom(style)?;
        let mut sub: Option<Vec<MathExpr>> = None;
        let mut sup: Option<Vec<MathExpr>> = None;

        loop {
            self.skip_whitespace();
            if self.starts_with("\\limits") {
                self.pos += "\\limits".len();
                if let MathExpr::BigOp {
                    limits_above_below, ..
                } = &mut base
                {
                    *limits_above_below = true;
                }
                continue;
            }
            if self.starts_with("\\nolimits") {
                self.pos += "\\nolimits".len();
                if let MathExpr::BigOp {
                    limits_above_below, ..
                } = &mut base
                {
                    *limits_above_below = false;
                }
                continue;
            }
            match self.peek() {
                Some('_') => {
                    self.bump();
                    sub = Some(self.parse_script_arg(style));
                }
                Some('^') => {
                    self.bump();
                    sup = Some(self.parse_script_arg(style));
                }
                Some('\'') => {
                    let mut primes = String::new();
                    while self.peek() == Some('\'') {
                        self.bump();
                        primes.push('′');
                    }
                    let prime_expr = MathExpr::Symbol {
                        text: primes,
                        italic: false,
                        bold: false,
                        mono: false,
                    };
                    match &mut sup {
                        Some(existing) => existing.push(prime_expr),
                        None => sup = Some(vec![prime_expr]),
                    }
                }
                _ => break,
            }
        }

        if sub.is_some() || sup.is_some() {
            if let MathExpr::BigOp {
                symbol,
                limits_above_below,
                sub: existing_sub,
                sup: existing_sup,
            } = base
            {
                return Some(MathExpr::BigOp {
                    symbol,
                    limits_above_below,
                    sub: sub.or(existing_sub),
                    sup: sup.or(existing_sup),
                });
            }
            return Some(MathExpr::Script {
                base: Box::new(base),
                sub,
                sup,
            });
        }
        Some(base)
    }

    fn parse_script_arg(&mut self, style: TextStyleMode) -> Vec<MathExpr> {
        self.skip_whitespace();
        if self.peek() == Some('{') {
            self.parse_braced_group(style)
        } else if let Some(atom) = self.parse_atom(style) {
            vec![atom]
        } else {
            Vec::new()
        }
    }

    fn parse_braced_group(&mut self, style: TextStyleMode) -> Vec<MathExpr> {
        self.skip_whitespace();
        if self.peek() != Some('{') {
            return self.parse_atom(style).into_iter().collect();
        }
        self.bump(); // '{'
        let content = self.parse_sequence(&["}"], style);
        if self.peek() == Some('}') {
            self.bump();
        }
        content
    }

    fn parse_optional_bracket_arg(&mut self, style: TextStyleMode) -> Option<Vec<MathExpr>> {
        self.skip_whitespace();
        if self.peek() != Some('[') {
            return None;
        }
        self.bump(); // '['
        let content = self.parse_sequence(&["]"], style);
        if self.peek() == Some(']') {
            self.bump();
        }
        Some(content)
    }

    fn parse_raw_braced_text(&mut self) -> String {
        self.skip_whitespace();
        if self.peek() != Some('{') {
            return self.bump().map(|c| c.to_string()).unwrap_or_default();
        }
        self.bump(); // '{'
        let mut depth = 1usize;
        let mut out = String::new();
        while let Some(ch) = self.bump() {
            match ch {
                '{' => {
                    depth += 1;
                    out.push(ch);
                }
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                    out.push(ch);
                }
                _ => out.push(ch),
            }
        }
        out
    }

    fn parse_command_name(&mut self) -> &'a str {
        let start = self.pos;
        if let Some(ch) = self.peek() {
            if ch.is_ascii_alphabetic() {
                while let Some(next) = self.peek() {
                    if next.is_ascii_alphabetic() {
                        self.bump();
                    } else {
                        break;
                    }
                }
            } else {
                self.bump();
            }
        }
        &self.input[start..self.pos]
    }

    fn parse_delimiter_token(&mut self) -> String {
        self.skip_whitespace();
        match self.peek() {
            Some('.') => {
                self.bump();
                String::new()
            }
            Some('\\') => {
                self.bump();
                let cmd = self.parse_command_name();
                match cmd {
                    "{" => "{".to_string(),
                    "}" => "}".to_string(),
                    "|" | "Vert" | "lVert" | "rVert" => "‖".to_string(),
                    "vert" | "lvert" | "rvert" => "|".to_string(),
                    "langle" => "⟨".to_string(),
                    "rangle" => "⟩".to_string(),
                    "lfloor" => "⌊".to_string(),
                    "rfloor" => "⌋".to_string(),
                    "lceil" => "⌈".to_string(),
                    "rceil" => "⌉".to_string(),
                    "backslash" => "\\".to_string(),
                    other => lookup_symbol(other).unwrap_or(other).to_string(),
                }
            }
            Some(ch) => {
                self.bump();
                ch.to_string()
            }
            None => String::new(),
        }
    }

    fn parse_atom(&mut self, style: TextStyleMode) -> Option<MathExpr> {
        self.skip_whitespace();
        let ch = self.peek()?;
        match ch {
            '{' => {
                let inner = self.parse_braced_group(style);
                Some(MathExpr::Group(inner))
            }
            '}' => {
                self.bump();
                None
            }
            '\\' => {
                self.bump();
                let cmd = self.parse_command_name();
                self.parse_command(cmd, style)
            }
            '~' => {
                self.bump();
                Some(MathExpr::Space(4.0))
            }
            '+' | '-' | '=' | '<' | '>' => {
                self.bump();
                let op = if ch == '-' {
                    "−"
                } else {
                    &self.input[self.pos - 1..self.pos]
                };
                Some(MathExpr::Op(op.to_string()))
            }
            '0'..='9' => {
                let start = self.pos;
                while let Some(c) = self.peek() {
                    if c.is_ascii_digit() || c == '.' {
                        self.bump();
                    } else {
                        break;
                    }
                }
                Some(MathExpr::Symbol {
                    text: self.input[start..self.pos].to_string(),
                    italic: false,
                    bold: style.bold,
                    mono: style.mono,
                })
            }
            c if c.is_ascii_alphabetic() => {
                self.bump();
                let text = if style.blackboard {
                    blackboard_char(c)
                        .map(|mapped| mapped.to_string())
                        .unwrap_or_else(|| c.to_string())
                } else {
                    c.to_string()
                };
                Some(MathExpr::Symbol {
                    text,
                    italic: !style.force_upright && !style.mono && !style.blackboard,
                    bold: style.bold,
                    mono: style.mono,
                })
            }
            _ => {
                self.bump();
                Some(MathExpr::Symbol {
                    text: ch.to_string(),
                    italic: false,
                    bold: style.bold,
                    mono: style.mono,
                })
            }
        }
    }

    fn parse_command(&mut self, cmd: &str, style: TextStyleMode) -> Option<MathExpr> {
        match cmd {
            "" => None,
            "frac" | "dfrac" | "tfrac" | "cfrac" => {
                let num = self.parse_braced_group(style);
                let den = self.parse_braced_group(style);
                Some(MathExpr::Frac {
                    num,
                    den,
                    bar: true,
                })
            }
            "binom" | "dbinom" | "tbinom" => {
                let num = self.parse_braced_group(style);
                let den = self.parse_braced_group(style);
                Some(MathExpr::Delimited {
                    left: "(".to_string(),
                    right: ")".to_string(),
                    body: vec![MathExpr::Frac {
                        num,
                        den,
                        bar: false,
                    }],
                })
            }
            "sqrt" => {
                let index = self.parse_optional_bracket_arg(style);
                let body = self.parse_braced_group(style);
                Some(MathExpr::Sqrt { index, body })
            }
            "left" => {
                let left = self.parse_delimiter_token();
                let body = self.parse_sequence(&["\\right"], style);
                let right = if self.starts_with("\\right") {
                    self.pos += "\\right".len();
                    self.parse_delimiter_token()
                } else {
                    String::new()
                };
                Some(MathExpr::Delimited { left, right, body })
            }
            "right" => {
                let _ = self.parse_delimiter_token();
                None
            }
            "big" | "Big" | "bigg" | "Bigg" | "bigl" | "bigr" | "Bigl" | "Bigr" | "biggl"
            | "biggr" | "Biggl" | "Biggr" => {
                let delim = self.parse_delimiter_token();
                Some(MathExpr::Symbol {
                    text: delim,
                    italic: false,
                    bold: false,
                    mono: false,
                })
            }
            "begin" => {
                let env = self.parse_raw_braced_text();
                let end_marker = format!("\\end{{{env}}}");
                if env == "array" {
                    // Skip column spec like `{cc}`.
                    let _ = self.parse_raw_braced_text();
                }
                let kind = match env.as_str() {
                    "pmatrix" => MatrixKind::Paren,
                    "bmatrix" => MatrixKind::Bracket,
                    "Bmatrix" => MatrixKind::Brace,
                    "vmatrix" => MatrixKind::Bar,
                    "Vmatrix" => MatrixKind::DoubleBar,
                    "cases" | "dcases" => MatrixKind::Cases,
                    "aligned" | "align" | "align*" | "gather" | "gathered" | "split"
                    | "equation" | "equation*" | "eqnarray" | "eqnarray*" => MatrixKind::Aligned,
                    _ => MatrixKind::Plain,
                };
                let rows = self.parse_matrix_rows(&end_marker, style);
                if self.starts_with(&end_marker) {
                    self.pos += end_marker.len();
                }
                Some(MathExpr::Matrix { kind, rows })
            }
            "text" | "textrm" | "mbox" | "hbox" | "operatorname" => {
                let text = self.parse_raw_braced_text();
                Some(MathExpr::Text(text))
            }
            "mathrm" | "rm" | "operatorname*" => {
                let mut inner_style = style;
                inner_style.force_upright = true;
                Some(MathExpr::Group(self.parse_braced_group(inner_style)))
            }
            "mathbf" | "textbf" | "boldsymbol" | "bm" => {
                let mut inner_style = style;
                inner_style.bold = true;
                inner_style.force_upright = cmd == "mathbf" || cmd == "textbf";
                Some(MathExpr::Group(self.parse_braced_group(inner_style)))
            }
            "mathtt" | "texttt" => {
                let mut inner_style = style;
                inner_style.mono = true;
                inner_style.force_upright = true;
                Some(MathExpr::Group(self.parse_braced_group(inner_style)))
            }
            "mathbb" => {
                let mut inner_style = style;
                inner_style.blackboard = true;
                inner_style.force_upright = true;
                Some(MathExpr::Group(self.parse_braced_group(inner_style)))
            }
            "mathcal" | "mathscr" | "mathfrak" | "mathit" | "textit" => {
                Some(MathExpr::Group(self.parse_braced_group(style)))
            }
            "overline" | "bar" => Some(MathExpr::Accent {
                kind: AccentKind::Overline,
                body: self.parse_braced_group(style),
            }),
            "underline" => Some(MathExpr::Accent {
                kind: AccentKind::Underline,
                body: self.parse_braced_group(style),
            }),
            "hat" | "widehat" => Some(MathExpr::Accent {
                kind: AccentKind::Hat,
                body: self.parse_braced_group(style),
            }),
            "tilde" | "widetilde" => Some(MathExpr::Accent {
                kind: AccentKind::Tilde,
                body: self.parse_braced_group(style),
            }),
            "vec" | "overrightarrow" => Some(MathExpr::Accent {
                kind: AccentKind::VecArrow,
                body: self.parse_braced_group(style),
            }),
            "dot" => Some(MathExpr::Accent {
                kind: AccentKind::Dot,
                body: self.parse_braced_group(style),
            }),
            "ddot" => Some(MathExpr::Accent {
                kind: AccentKind::Ddot,
                body: self.parse_braced_group(style),
            }),
            "color" | "textcolor" => {
                let _color = self.parse_raw_braced_text();
                if cmd == "textcolor" {
                    Some(MathExpr::Group(self.parse_braced_group(style)))
                } else {
                    None
                }
            }
            "displaystyle" | "textstyle" | "scriptstyle" | "scriptscriptstyle" | "limits"
            | "nolimits" | "notag" | "nonumber" => None,
            "," | ":" | ">" => Some(MathExpr::Space(3.0)),
            ";" => Some(MathExpr::Space(5.0)),
            " " => Some(MathExpr::Space(4.0)),
            "quad" => Some(MathExpr::Space(12.0)),
            "qquad" => Some(MathExpr::Space(24.0)),
            "!" => None,
            "{" | "}" | "%" | "$" | "#" | "&" | "_" => Some(MathExpr::Symbol {
                text: cmd.to_string(),
                italic: false,
                bold: style.bold,
                mono: style.mono,
            }),
            "\\" => Some(MathExpr::Space(8.0)),
            _ => {
                if let Some((big_sym, limits_above_below)) = lookup_big_operator(cmd) {
                    return Some(MathExpr::BigOp {
                        symbol: big_sym.to_string(),
                        limits_above_below,
                        sub: None,
                        sup: None,
                    });
                }
                if let Some(op) = lookup_operator(cmd) {
                    return Some(MathExpr::Op(op.to_string()));
                }
                if let Some(func) = lookup_function(cmd) {
                    return Some(MathExpr::Symbol {
                        text: func.to_string(),
                        italic: false,
                        bold: style.bold,
                        mono: style.mono,
                    });
                }
                if let Some(sym) = lookup_symbol(cmd) {
                    return Some(MathExpr::Symbol {
                        text: sym.to_string(),
                        italic: false,
                        bold: style.bold,
                        mono: style.mono,
                    });
                }
                // Unknown command: preserve readable name without silent loss.
                Some(MathExpr::Symbol {
                    text: format!("\\{cmd}"),
                    italic: false,
                    bold: false,
                    mono: true,
                })
            }
        }
    }

    fn parse_matrix_rows(
        &mut self,
        end_marker: &str,
        style: TextStyleMode,
    ) -> Vec<Vec<Vec<MathExpr>>> {
        let mut rows: Vec<Vec<Vec<MathExpr>>> = Vec::new();
        let mut current_row: Vec<Vec<MathExpr>> = Vec::new();

        while self.pos < self.input.len() {
            self.skip_whitespace();
            if self.starts_with(end_marker) {
                break;
            }
            let cell = self.parse_sequence(&["&", "\\\\", "\\cr", end_marker], style);
            current_row.push(cell);
            self.skip_whitespace();
            if self.starts_with("&") {
                self.pos += 1;
            } else if self.starts_with("\\\\") {
                self.pos += 2;
                // Optional spacing argument like `\\[4pt]`.
                let _ = self.parse_optional_bracket_arg(style);
                rows.push(std::mem::take(&mut current_row));
            } else if self.starts_with("\\cr") {
                self.pos += 3;
                rows.push(std::mem::take(&mut current_row));
            } else {
                break;
            }
        }
        if !current_row.is_empty() && !(current_row.len() == 1 && current_row[0].is_empty()) {
            rows.push(current_row);
        }
        rows
    }
}

fn parse_latex(input: &str) -> Vec<MathExpr> {
    LatexParser::new(input).parse_sequence(&[], TextStyleMode::default())
}

fn blackboard_char(ch: char) -> Option<char> {
    match ch {
        'C' => Some('ℂ'),
        'E' => Some('𝔼'),
        'F' => Some('𝔽'),
        'H' => Some('ℍ'),
        'N' => Some('ℕ'),
        'P' => Some('ℙ'),
        'Q' => Some('ℚ'),
        'R' => Some('ℝ'),
        'Z' => Some('ℤ'),
        _ => None,
    }
}

fn lookup_big_operator(cmd: &str) -> Option<(&'static str, bool)> {
    match cmd {
        "sum" => Some(("∑", true)),
        "prod" => Some(("∏", true)),
        "coprod" => Some(("∐", true)),
        "bigcup" => Some(("⋃", true)),
        "bigcap" => Some(("⋂", true)),
        "bigoplus" => Some(("⨁", true)),
        "bigotimes" => Some(("⨂", true)),
        "bigvee" => Some(("⋁", true)),
        "bigwedge" => Some(("⋀", true)),
        "int" => Some(("∫", false)),
        "iint" => Some(("∬", false)),
        "iiint" => Some(("∭", false)),
        "oint" => Some(("∮", false)),
        "lim" => Some(("lim", true)),
        "limsup" => Some(("lim sup", true)),
        "liminf" => Some(("lim inf", true)),
        "max" => Some(("max", true)),
        "min" => Some(("min", true)),
        "sup" => Some(("sup", true)),
        "inf" => Some(("inf", true)),
        "argmax" => Some(("arg max", true)),
        "argmin" => Some(("arg min", true)),
        _ => None,
    }
}

fn lookup_operator(cmd: &str) -> Option<&'static str> {
    match cmd {
        "pm" => Some("±"),
        "mp" => Some("∓"),
        "times" => Some("×"),
        "div" => Some("÷"),
        "cdot" | "centerdot" => Some("·"),
        "ast" => Some("∗"),
        "star" => Some("⋆"),
        "circ" => Some("∘"),
        "bullet" => Some("•"),
        "oplus" => Some("⊕"),
        "ominus" => Some("⊖"),
        "otimes" => Some("⊗"),
        "odot" => Some("⊙"),
        "neq" | "ne" => Some("≠"),
        "leq" | "le" | "leqslant" => Some("≤"),
        "geq" | "ge" | "geqslant" => Some("≥"),
        "ll" => Some("≪"),
        "gg" => Some("≫"),
        "approx" => Some("≈"),
        "sim" => Some("∼"),
        "simeq" => Some("≃"),
        "cong" => Some("≅"),
        "equiv" => Some("≡"),
        "propto" => Some("∝"),
        "in" => Some("∈"),
        "notin" => Some("∉"),
        "ni" => Some("∋"),
        "subset" => Some("⊂"),
        "supset" => Some("⊃"),
        "subseteq" => Some("⊆"),
        "supseteq" => Some("⊇"),
        "cup" => Some("∪"),
        "cap" => Some("∩"),
        "setminus" => Some("∖"),
        "land" | "wedge" => Some("∧"),
        "lor" | "vee" => Some("∨"),
        "to" | "rightarrow" => Some("→"),
        "leftarrow" | "gets" => Some("←"),
        "leftrightarrow" => Some("↔"),
        "Rightarrow" | "implies" => Some("⇒"),
        "Leftarrow" | "impliedby" => Some("⇐"),
        "Leftrightarrow" | "iff" => Some("⇔"),
        "longrightarrow" => Some("⟶"),
        "longleftarrow" => Some("⟵"),
        "longleftrightarrow" => Some("⟷"),
        "Longrightarrow" => Some("⟹"),
        "Longleftarrow" => Some("⟸"),
        "Longleftrightarrow" => Some("⟺"),
        "mapsto" => Some("↦"),
        "longmapsto" => Some("⟼"),
        "uparrow" => Some("↑"),
        "downarrow" => Some("↓"),
        "mid" => Some("∣"),
        "parallel" => Some("∥"),
        "perp" => Some("⊥"),
        "models" => Some("⊨"),
        "vdash" => Some("⊢"),
        "dashv" => Some("⊣"),
        "therefore" => Some("∴"),
        "because" => Some("∵"),
        _ => None,
    }
}

fn lookup_function(cmd: &str) -> Option<&'static str> {
    match cmd {
        "sin" | "cos" | "tan" | "cot" | "sec" | "csc" | "arcsin" | "arccos" | "arctan" | "sinh"
        | "cosh" | "tanh" | "coth" | "log" | "ln" | "lg" | "exp" | "det" | "dim" | "ker"
        | "hom" | "deg" | "gcd" | "lcm" | "Pr" | "mod" | "arg" => Some(match cmd {
            "sin" => "sin",
            "cos" => "cos",
            "tan" => "tan",
            "cot" => "cot",
            "sec" => "sec",
            "csc" => "csc",
            "arcsin" => "arcsin",
            "arccos" => "arccos",
            "arctan" => "arctan",
            "sinh" => "sinh",
            "cosh" => "cosh",
            "tanh" => "tanh",
            "coth" => "coth",
            "log" => "log",
            "ln" => "ln",
            "lg" => "lg",
            "exp" => "exp",
            "det" => "det",
            "dim" => "dim",
            "ker" => "ker",
            "hom" => "hom",
            "deg" => "deg",
            "gcd" => "gcd",
            "lcm" => "lcm",
            "Pr" => "Pr",
            "mod" => "mod",
            "arg" => "arg",
            _ => unreachable!(),
        }),
        _ => None,
    }
}

fn lookup_symbol(cmd: &str) -> Option<&'static str> {
    match cmd {
        // Lowercase Greek
        "alpha" => Some("α"),
        "beta" => Some("β"),
        "gamma" => Some("γ"),
        "delta" => Some("δ"),
        "epsilon" => Some("ϵ"),
        "varepsilon" => Some("ε"),
        "zeta" => Some("ζ"),
        "eta" => Some("η"),
        "theta" => Some("θ"),
        "vartheta" => Some("ϑ"),
        "iota" => Some("ι"),
        "kappa" => Some("κ"),
        "lambda" => Some("λ"),
        "mu" => Some("μ"),
        "nu" => Some("ν"),
        "xi" => Some("ξ"),
        "pi" => Some("π"),
        "varpi" => Some("ϖ"),
        "rho" => Some("ρ"),
        "varrho" => Some("ϱ"),
        "sigma" => Some("σ"),
        "varsigma" => Some("ς"),
        "tau" => Some("τ"),
        "upsilon" => Some("υ"),
        "phi" => Some("ϕ"),
        "varphi" => Some("φ"),
        "chi" => Some("χ"),
        "psi" => Some("ψ"),
        "omega" => Some("ω"),
        // Uppercase Greek
        "Gamma" => Some("Γ"),
        "Delta" => Some("Δ"),
        "Theta" => Some("Θ"),
        "Lambda" => Some("Λ"),
        "Xi" => Some("Ξ"),
        "Pi" => Some("Π"),
        "Sigma" => Some("Σ"),
        "Upsilon" => Some("Υ"),
        "Phi" => Some("Φ"),
        "Psi" => Some("Ψ"),
        "Omega" => Some("Ω"),
        // Miscellaneous math symbols
        "infty" => Some("∞"),
        "partial" => Some("∂"),
        "nabla" => Some("∇"),
        "forall" => Some("∀"),
        "exists" => Some("∃"),
        "nexists" => Some("∄"),
        "emptyset" | "varnothing" => Some("∅"),
        "neg" | "lnot" => Some("¬"),
        "aleph" => Some("ℵ"),
        "hbar" => Some("ℏ"),
        "ell" => Some("ℓ"),
        "Re" => Some("ℜ"),
        "Im" => Some("ℑ"),
        "wp" => Some("℘"),
        "dots" | "ldots" => Some("…"),
        "cdots" => Some("⋯"),
        "vdots" => Some("⋮"),
        "ddots" => Some("⋱"),
        "prime" => Some("′"),
        "angle" => Some("∠"),
        "degree" => Some("°"),
        "triangle" => Some("△"),
        "square" => Some("□"),
        "blacksquare" => Some("■"),
        "dagger" => Some("†"),
        "ddagger" => Some("‡"),
        "langle" => Some("⟨"),
        "rangle" => Some("⟩"),
        "lfloor" => Some("⌊"),
        "rfloor" => Some("⌋"),
        "lceil" => Some("⌈"),
        "rceil" => Some("⌉"),
        "vert" | "lvert" | "rvert" => Some("|"),
        "Vert" | "lVert" | "rVert" | "|" => Some("‖"),
        "backslash" => Some("\\"),
        _ => None,
    }
}

fn exprs_have_tall_structure(exprs: &[MathExpr]) -> bool {
    exprs.iter().any(|expr| match expr {
        MathExpr::Frac { .. } | MathExpr::Matrix { .. } | MathExpr::BigOp { .. } => true,
        MathExpr::Group(inner)
        | MathExpr::Sqrt { body: inner, .. }
        | MathExpr::Delimited { body: inner, .. }
        | MathExpr::Accent { body: inner, .. } => exprs_have_tall_structure(inner),
        MathExpr::Script { base, sub, sup } => {
            exprs_have_tall_structure(std::slice::from_ref(base))
                || sub.as_deref().is_some_and(exprs_have_tall_structure)
                || sup.as_deref().is_some_and(exprs_have_tall_structure)
        }
        _ => false,
    })
}

fn render_expr_list(
    exprs: &[MathExpr],
    font_size: gpui::Pixels,
    fg: gpui::Hsla,
    display: bool,
) -> AnyElement {
    h_flex()
        .items_center()
        .flex_wrap()
        .gap_0()
        .text_color(fg)
        .children(
            exprs
                .iter()
                .map(|expr| render_expr(expr, font_size, fg, display)),
        )
        .into_any_element()
}

fn render_expr(
    expr: &MathExpr,
    font_size: gpui::Pixels,
    fg: gpui::Hsla,
    display: bool,
) -> AnyElement {
    let min_script_size = px(9.5);
    let script_size = (font_size * 0.72).max(min_script_size);

    match expr {
        MathExpr::Symbol {
            text,
            italic,
            bold,
            mono,
        } => div()
            .text_size(font_size)
            .line_height(font_size * 1.25)
            .text_color(fg)
            .when(*italic, |this| this.italic())
            .when(*bold, |this| this.font_weight(FontWeight::BOLD))
            .when(*mono, |this| this.font_family("monospace"))
            .child(text.clone())
            .into_any_element(),
        MathExpr::Op(op) => div()
            .px(px(if display { 4.0 } else { 2.5 }))
            .text_size(font_size)
            .line_height(font_size * 1.25)
            .text_color(fg)
            .child(op.clone())
            .into_any_element(),
        MathExpr::Space(width) => div().w(px(*width)).h(px(1.0)).into_any_element(),
        MathExpr::Text(text) => div()
            .px(px(2.0))
            .text_size(font_size * 0.94)
            .line_height(font_size * 1.25)
            .text_color(fg)
            .child(text.clone())
            .into_any_element(),
        MathExpr::Group(inner) => render_expr_list(inner, font_size, fg, display),
        MathExpr::Frac { num, den, bar } => {
            let sub_size = if display {
                (font_size * 0.88).max(px(10.5))
            } else {
                (font_size * 0.76).max(px(9.5))
            };
            v_flex()
                .items_center()
                .justify_center()
                .mx(px(2.5))
                .child(
                    div()
                        .px(px(2.0))
                        .pb(px(1.0))
                        .child(render_expr_list(num, sub_size, fg, false)),
                )
                .when(*bar, |this| {
                    this.child(div().w_full().h(px(1.0)).bg(fg.opacity(0.85)))
                })
                .child(
                    div()
                        .px(px(2.0))
                        .pt(px(1.0))
                        .child(render_expr_list(den, sub_size, fg, false)),
                )
                .into_any_element()
        }
        MathExpr::Sqrt { index, body } => h_flex()
            .items_end()
            .mx(px(1.5))
            .when_some(index.as_ref(), |this, idx| {
                this.child(
                    div()
                        .pb(font_size * 0.45)
                        .mr(px(-2.0))
                        .child(render_expr_list(idx, script_size * 0.9, fg, false)),
                )
            })
            .child(
                div()
                    .text_size(font_size * 1.15)
                    .line_height(font_size * 1.15)
                    .text_color(fg)
                    .child("√"),
            )
            .child(
                div()
                    .border_t_1()
                    .border_color(fg.opacity(0.85))
                    .px(px(2.0))
                    .pt(px(1.0))
                    .child(render_expr_list(body, font_size, fg, false)),
            )
            .into_any_element(),
        MathExpr::Script { base, sub, sup } => {
            let base_el = render_expr(base, font_size, fg, display);
            match (sup.as_ref(), sub.as_ref()) {
                (Some(sup_exprs), Some(sub_exprs)) => h_flex()
                    .items_center()
                    .child(base_el)
                    .child(
                        v_flex()
                            .justify_between()
                            .items_start()
                            .ml(px(0.5))
                            .child(div().pb(px(1.0)).child(render_expr_list(
                                sup_exprs,
                                script_size,
                                fg,
                                false,
                            )))
                            .child(div().pt(px(1.0)).child(render_expr_list(
                                sub_exprs,
                                script_size,
                                fg,
                                false,
                            ))),
                    )
                    .into_any_element(),
                (Some(sup_exprs), None) => h_flex()
                    .items_start()
                    .child(base_el)
                    .child(div().mt(px(-2.0)).ml(px(0.5)).child(render_expr_list(
                        sup_exprs,
                        script_size,
                        fg,
                        false,
                    )))
                    .into_any_element(),
                (None, Some(sub_exprs)) => h_flex()
                    .items_end()
                    .child(base_el)
                    .child(div().mb(px(-2.0)).ml(px(0.5)).child(render_expr_list(
                        sub_exprs,
                        script_size,
                        fg,
                        false,
                    )))
                    .into_any_element(),
                (None, None) => base_el,
            }
        }
        MathExpr::BigOp {
            symbol,
            limits_above_below,
            sub,
            sup,
        } => {
            let is_word = symbol.chars().all(|c| c.is_ascii_alphabetic() || c == ' ');
            let op_size = if is_word {
                font_size
            } else if display {
                font_size * 1.48
            } else {
                font_size * 1.15
            };
            let op_el = div()
                .text_size(op_size)
                .line_height(op_size * 1.05)
                .text_color(fg)
                .child(symbol.clone());

            if display && *limits_above_below && (sub.is_some() || sup.is_some()) {
                v_flex()
                    .items_center()
                    .justify_center()
                    .mx(px(3.0))
                    .when_some(sup.as_ref(), |this, sup_exprs| {
                        this.child(render_expr_list(sup_exprs, script_size, fg, false))
                    })
                    .child(op_el)
                    .when_some(sub.as_ref(), |this, sub_exprs| {
                        this.child(render_expr_list(sub_exprs, script_size, fg, false))
                    })
                    .into_any_element()
            } else {
                h_flex()
                    .items_center()
                    .mx(px(2.0))
                    .child(op_el)
                    .when(sub.is_some() || sup.is_some(), |this| {
                        this.child(
                            v_flex()
                                .justify_between()
                                .ml(px(1.0))
                                .when_some(sup.as_ref(), |col, sup_exprs| {
                                    col.child(render_expr_list(sup_exprs, script_size, fg, false))
                                })
                                .when_some(sub.as_ref(), |col, sub_exprs| {
                                    col.child(render_expr_list(sub_exprs, script_size, fg, false))
                                }),
                        )
                    })
                    .into_any_element()
            }
        }
        MathExpr::Delimited { left, right, body } => {
            let tall = exprs_have_tall_structure(body);
            let delim_size = if tall { font_size * 1.35 } else { font_size };
            h_flex()
                .items_center()
                .when(!left.is_empty(), |this| {
                    this.child(
                        div()
                            .text_size(delim_size)
                            .line_height(delim_size * 1.1)
                            .text_color(fg.opacity(0.9))
                            .child(left.clone()),
                    )
                })
                .child(render_expr_list(body, font_size, fg, display))
                .when(!right.is_empty(), |this| {
                    this.child(
                        div()
                            .text_size(delim_size)
                            .line_height(delim_size * 1.1)
                            .text_color(fg.opacity(0.9))
                            .child(right.clone()),
                    )
                })
                .into_any_element()
        }
        MathExpr::Matrix { kind, rows } => {
            let col_count = rows.iter().map(Vec::len).max().unwrap_or(0);
            let cell_size = if display {
                font_size * 0.94
            } else {
                font_size * 0.85
            };
            let body = v_flex()
                .gap(px(4.0))
                .px(px(6.0))
                .py(px(2.0))
                .children(rows.iter().map(|row| {
                    h_flex()
                        .items_center()
                        .gap(px(if *kind == MatrixKind::Aligned {
                            6.0
                        } else {
                            12.0
                        }))
                        .children((0..col_count).map(|col_ix| {
                            let cell = row.get(col_ix).map(Vec::as_slice).unwrap_or(&[]);
                            div()
                                .flex_1()
                                .flex()
                                .when(
                                    *kind != MatrixKind::Cases && *kind != MatrixKind::Aligned,
                                    |d| d.justify_center(),
                                )
                                .child(render_expr_list(cell, cell_size, fg, false))
                        }))
                }));

            match kind {
                MatrixKind::Plain | MatrixKind::Aligned => body.into_any_element(),
                MatrixKind::Cases => h_flex()
                    .items_stretch()
                    .child(
                        div()
                            .w(px(6.0))
                            .border_l_2()
                            .border_t_1()
                            .border_b_1()
                            .rounded_l(px(6.0))
                            .border_color(fg.opacity(0.8)),
                    )
                    .child(body)
                    .into_any_element(),
                MatrixKind::Bracket => h_flex()
                    .items_stretch()
                    .child(
                        div()
                            .w(px(5.0))
                            .border_l_1()
                            .border_t_1()
                            .border_b_1()
                            .border_color(fg.opacity(0.85)),
                    )
                    .child(body)
                    .child(
                        div()
                            .w(px(5.0))
                            .border_r_1()
                            .border_t_1()
                            .border_b_1()
                            .border_color(fg.opacity(0.85)),
                    )
                    .into_any_element(),
                MatrixKind::Paren => h_flex()
                    .items_stretch()
                    .child(
                        div()
                            .w(px(6.0))
                            .border_l_1()
                            .rounded_l(px(8.0))
                            .border_color(fg.opacity(0.85)),
                    )
                    .child(body)
                    .child(
                        div()
                            .w(px(6.0))
                            .border_r_1()
                            .rounded_r(px(8.0))
                            .border_color(fg.opacity(0.85)),
                    )
                    .into_any_element(),
                MatrixKind::Brace => h_flex()
                    .items_stretch()
                    .child(
                        div()
                            .w(px(6.0))
                            .border_l_2()
                            .border_t_1()
                            .border_b_1()
                            .rounded_l(px(6.0))
                            .border_color(fg.opacity(0.85)),
                    )
                    .child(body)
                    .child(
                        div()
                            .w(px(6.0))
                            .border_r_2()
                            .border_t_1()
                            .border_b_1()
                            .rounded_r(px(6.0))
                            .border_color(fg.opacity(0.85)),
                    )
                    .into_any_element(),
                MatrixKind::Bar => h_flex()
                    .items_stretch()
                    .child(div().w(px(1.5)).bg(fg.opacity(0.85)))
                    .child(body)
                    .child(div().w(px(1.5)).bg(fg.opacity(0.85)))
                    .into_any_element(),
                MatrixKind::DoubleBar => h_flex()
                    .items_stretch()
                    .child(
                        h_flex()
                            .gap(px(2.0))
                            .child(div().w(px(1.0)).bg(fg.opacity(0.85)))
                            .child(div().w(px(1.0)).bg(fg.opacity(0.85))),
                    )
                    .child(body)
                    .child(
                        h_flex()
                            .gap(px(2.0))
                            .child(div().w(px(1.0)).bg(fg.opacity(0.85)))
                            .child(div().w(px(1.0)).bg(fg.opacity(0.85))),
                    )
                    .into_any_element(),
            }
        }
        MathExpr::Accent { kind, body } => match kind {
            AccentKind::Overline => div()
                .border_t_1()
                .border_color(fg.opacity(0.85))
                .pt(px(1.0))
                .child(render_expr_list(body, font_size, fg, false))
                .into_any_element(),
            AccentKind::Underline => div()
                .border_b_1()
                .border_color(fg.opacity(0.85))
                .pb(px(1.0))
                .child(render_expr_list(body, font_size, fg, false))
                .into_any_element(),
            AccentKind::Hat
            | AccentKind::Tilde
            | AccentKind::VecArrow
            | AccentKind::Dot
            | AccentKind::Ddot => {
                let mark = match kind {
                    AccentKind::Hat => "ˆ",
                    AccentKind::Tilde => "˜",
                    AccentKind::VecArrow => "→",
                    AccentKind::Dot => "˙",
                    AccentKind::Ddot => "¨",
                    _ => "",
                };
                v_flex()
                    .items_center()
                    .child(
                        div()
                            .text_size((font_size * 0.72).max(px(9.0)))
                            .line_height(px(8.0))
                            .text_color(fg)
                            .child(mark),
                    )
                    .child(render_expr_list(body, font_size, fg, false))
                    .into_any_element()
            }
        },
    }
}

fn math_exprs_to_plain_text(exprs: &[MathExpr]) -> String {
    let mut out = String::new();
    for expr in exprs {
        append_math_plain_text(expr, &mut out);
    }
    out
}

fn append_math_plain_text(expr: &MathExpr, out: &mut String) {
    match expr {
        MathExpr::Symbol { text, .. } | MathExpr::Text(text) => out.push_str(text),
        MathExpr::Op(op) => {
            out.push(' ');
            out.push_str(op);
            out.push(' ');
        }
        MathExpr::Space(_) => out.push(' '),
        MathExpr::Group(inner) | MathExpr::Accent { body: inner, .. } => {
            for item in inner {
                append_math_plain_text(item, out);
            }
        }
        MathExpr::Frac { num, den, bar } => {
            out.push('(');
            for item in num {
                append_math_plain_text(item, out);
            }
            out.push_str(if *bar { ")/(" } else { " choose " });
            for item in den {
                append_math_plain_text(item, out);
            }
            out.push(')');
        }
        MathExpr::Sqrt { index, body } => {
            if let Some(idx) = index {
                out.push('(');
                for item in idx {
                    append_math_plain_text(item, out);
                }
                out.push(')');
            }
            out.push_str("√(");
            for item in body {
                append_math_plain_text(item, out);
            }
            out.push(')');
        }
        MathExpr::Script { base, sub, sup } => {
            append_math_plain_text(base, out);
            if let Some(sub_exprs) = sub {
                out.push('_');
                for item in sub_exprs {
                    append_math_plain_text(item, out);
                }
            }
            if let Some(sup_exprs) = sup {
                out.push('^');
                for item in sup_exprs {
                    append_math_plain_text(item, out);
                }
            }
        }
        MathExpr::BigOp {
            symbol, sub, sup, ..
        } => {
            out.push_str(symbol);
            if let Some(sub_exprs) = sub {
                out.push('_');
                for item in sub_exprs {
                    append_math_plain_text(item, out);
                }
            }
            if let Some(sup_exprs) = sup {
                out.push('^');
                for item in sup_exprs {
                    append_math_plain_text(item, out);
                }
            }
        }
        MathExpr::Delimited { left, right, body } => {
            out.push_str(left);
            for item in body {
                append_math_plain_text(item, out);
            }
            out.push_str(right);
        }
        MathExpr::Matrix { rows, .. } => {
            for (row_ix, row) in rows.iter().enumerate() {
                if row_ix > 0 {
                    out.push_str("; ");
                }
                for (col_ix, cell) in row.iter().enumerate() {
                    if col_ix > 0 {
                        out.push_str(", ");
                    }
                    for item in cell {
                        append_math_plain_text(item, out);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn currency_prose_is_declined_while_real_inline_math_is_accepted() {
        for prose in ["5 and ", "5 and 10", "10 per month", " 2 + 2 ", "100"] {
            assert!(!looks_like_inline_math(prose), "should decline {prose:?}");
        }
        for math in [
            "x",
            "x^2 + y^2 = r^2",
            r"\alpha + \beta",
            r"\frac{1}{n}",
            "O(n log n)",
            "a_i",
            "E = mc^2",
        ] {
            assert!(looks_like_inline_math(math), "should accept {math:?}");
        }
    }

    #[test]
    fn latex_parser_handles_fractions_roots_big_ops_and_matrices() {
        let parsed = parse_latex(r"\sum_{i=1}^{n} \frac{\sqrt{x_i} + \alpha}{\mathbb{R}}");
        assert!(matches!(
            parsed.first(),
            Some(MathExpr::BigOp { symbol, sub: Some(_), sup: Some(_), .. }) if symbol == "∑"
        ));
        let plain = math_exprs_to_plain_text(&parsed);
        assert!(plain.contains('∑'));
        assert!(plain.contains('√'));
        assert!(plain.contains('α'));
        assert!(plain.contains('ℝ'));

        let matrix = parse_latex(r"\begin{bmatrix} 1 & 2 \\ 3 & 4 \end{bmatrix}");
        assert!(matches!(
            matrix.first(),
            Some(MathExpr::Matrix {
                kind: MatrixKind::Bracket,
                rows
            }) if rows.len() == 2 && rows[0].len() == 2
        ));
    }
}
