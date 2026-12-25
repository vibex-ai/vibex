//! Fast, zero-dependency line-level syntax highlighter for PR unified diffs.
//!
//! Designed specifically for high-craft desktop diff reading:
//! - Lossless tokenization (`tokens.iter().map(|t| t.text.as_str()).collect::<String>() == line`)
//! - Adjacent runs of the same [`TokenKind`] are merged to keep GPUI node counts tiny
//! - Harmonized light & dark syntax palettes with crisp legibility over green/red diff tints

use nsh_core::prelude::*;

use crate::theme::ForgeTheme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffLang {
    Rust,
    TypeScript,
    Python,
    Go,
    Json,
    Toml,
    Yaml,
    Shell,
    Sql,
    CLike,
    Css,
    Html,
    Markdown,
    Plain,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Plain,
    Keyword,
    Type,
    String,
    Comment,
    Number,
    Attribute,
    Operator,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HighlightToken {
    pub text: String,
    pub kind: TokenKind,
}

/// Detects the syntax language from a repository-relative file path.
pub fn detect_language(path: &str) -> DiffLang {
    let file_name = path.rsplit('/').next().unwrap_or(path);
    let lower_name = file_name.to_ascii_lowercase();
    if matches!(
        lower_name.as_str(),
        "dockerfile" | "makefile" | "justfile" | ".bashrc" | ".zshrc" | ".env" | ".env.example"
    ) {
        return DiffLang::Shell;
    }
    if lower_name == "cargo.lock" {
        return DiffLang::Toml;
    }
    let ext = match file_name.rsplit_once('.') {
        Some((_, e)) => e.to_ascii_lowercase(),
        None => return DiffLang::Plain,
    };
    match ext.as_str() {
        "rs" => DiffLang::Rust,
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "mts" | "cts" => DiffLang::TypeScript,
        "py" | "pyi" => DiffLang::Python,
        "go" => DiffLang::Go,
        "json" | "jsonc" => DiffLang::Json,
        "toml" => DiffLang::Toml,
        "yml" | "yaml" => DiffLang::Yaml,
        "sh" | "bash" | "zsh" | "fish" => DiffLang::Shell,
        "sql" => DiffLang::Sql,
        "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "m" | "mm" | "swift" | "kt" | "kts" | "java"
        | "cs" => DiffLang::CLike,
        "css" | "scss" | "less" => DiffLang::Css,
        "html" | "htm" | "xml" | "svg" => DiffLang::Html,
        "md" | "markdown" | "mdx" => DiffLang::Markdown,
        _ => DiffLang::Plain,
    }
}

/// Maps a [`TokenKind`] to a calm, GitHub/Apple-grade foreground color for light & dark themes.
pub fn token_color(kind: TokenKind, theme: ForgeTheme) -> Hsla {
    if theme.dark {
        match kind {
            TokenKind::Plain => theme.fg,
            TokenKind::Keyword => rgb(0xFF7B72).into(),
            TokenKind::Type => rgb(0x79C0FF).into(),
            TokenKind::String => rgb(0xA5D6FF).into(),
            TokenKind::Comment => theme.fg_muted,
            TokenKind::Number => rgb(0xD2A8FF).into(),
            TokenKind::Attribute => rgb(0xFFA657).into(),
            TokenKind::Operator => theme.fg_secondary,
        }
    } else {
        match kind {
            TokenKind::Plain => theme.fg,
            TokenKind::Keyword => rgb(0xCF222E).into(),
            TokenKind::Type => rgb(0x0550AE).into(),
            TokenKind::String => rgb(0x0A3069).into(),
            TokenKind::Comment => theme.fg_muted,
            TokenKind::Number => rgb(0x8250DF).into(),
            TokenKind::Attribute => rgb(0x953800).into(),
            TokenKind::Operator => theme.fg_secondary,
        }
    }
}

/// Lines exceeding this byte length bail out to a single [`TokenKind::Plain`] span
/// so minified single-line diffs (JS/JSON/SVG) never stall the UI thread.
pub const MAX_HIGHLIGHT_LINE_BYTES: usize = 4096;

/// Tokenizes a single code line (without the leading `+`/`-`/` ` diff sign)
/// into coalesced syntax spans.
pub fn highlight_line(path: &str, line: &str) -> Vec<HighlightToken> {
    if line.is_empty() {
        return Vec::new();
    }
    if line.len() > MAX_HIGHLIGHT_LINE_BYTES {
        return vec![HighlightToken {
            text: line.to_string(),
            kind: TokenKind::Plain,
        }];
    }
    let lang = detect_language(path);
    match lang {
        DiffLang::Plain => vec![HighlightToken {
            text: line.to_string(),
            kind: TokenKind::Plain,
        }],
        DiffLang::Markdown => highlight_markdown_line(line),
        DiffLang::Json => highlight_json_line(line),
        DiffLang::Toml | DiffLang::Yaml => highlight_config_line(line, lang),
        _ => highlight_code_line(line, lang),
    }
}

fn push_token(out: &mut Vec<HighlightToken>, slice: &str, kind: TokenKind) {
    if slice.is_empty() {
        return;
    }
    if let Some(last) = out.last_mut()
        && last.kind == kind
    {
        last.text.push_str(slice);
        return;
    }
    out.push(HighlightToken {
        text: slice.to_string(),
        kind,
    });
}

fn highlight_markdown_line(line: &str) -> Vec<HighlightToken> {
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') {
        return vec![HighlightToken {
            text: line.to_string(),
            kind: TokenKind::Type,
        }];
    }
    if trimmed.starts_with("```") {
        return vec![HighlightToken {
            text: line.to_string(),
            kind: TokenKind::Comment,
        }];
    }
    let mut out = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let start = i;
            i += 1;
            while i < bytes.len() && bytes[i] != b'`' {
                i += 1;
            }
            if i < bytes.len() {
                i += 1;
            }
            push_token(&mut out, &line[start..i], TokenKind::String);
        } else {
            let start = i;
            let ch_len = line[i..].chars().next().map_or(1, char::len_utf8);
            i += ch_len;
            push_token(&mut out, &line[start..i], TokenKind::Plain);
        }
    }
    out
}

fn highlight_json_line(line: &str) -> Vec<HighlightToken> {
    let mut out = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                let start = i;
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\\' && i + 1 < bytes.len() {
                        i += 2;
                        continue;
                    }
                    if bytes[i] == b'"' {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                let rest = line[i..].trim_start();
                let kind = if rest.starts_with(':') {
                    TokenKind::Attribute
                } else {
                    TokenKind::String
                };
                push_token(&mut out, &line[start..i], kind);
            }
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'/' => {
                push_token(&mut out, &line[i..], TokenKind::Comment);
                break;
            }
            b'0'..=b'9' | b'-'
                if bytes[i] != b'-' || (i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit()) =>
            {
                let start = i;
                i += 1;
                while i < bytes.len()
                    && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'.' | b'+' | b'-'))
                {
                    i += 1;
                }
                push_token(&mut out, &line[start..i], TokenKind::Number);
            }
            c if c.is_ascii_alphabetic() => {
                let start = i;
                while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                    i += 1;
                }
                let word = &line[start..i];
                let kind = if matches!(word, "true" | "false" | "null") {
                    TokenKind::Keyword
                } else {
                    TokenKind::Plain
                };
                push_token(&mut out, word, kind);
            }
            _ => {
                let start = i;
                let ch_len = line[i..].chars().next().map_or(1, char::len_utf8);
                i += ch_len;
                push_token(&mut out, &line[start..i], TokenKind::Plain);
            }
        }
    }
    out
}

fn highlight_config_line(line: &str, lang: DiffLang) -> Vec<HighlightToken> {
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') {
        return vec![HighlightToken {
            text: line.to_string(),
            kind: TokenKind::Comment,
        }];
    }
    if lang == DiffLang::Toml && trimmed.starts_with('[') {
        return vec![HighlightToken {
            text: line.to_string(),
            kind: TokenKind::Type,
        }];
    }

    let sep = if lang == DiffLang::Toml { '=' } else { ':' };
    let mut out = Vec::new();
    if let Some(pos) = line.find(sep) {
        let key_part = &line[..pos];
        let trimmed_key = key_part.trim();
        let looks_like_key = !trimmed_key.is_empty()
            && !trimmed_key.starts_with('"')
            && !trimmed_key.starts_with('\'')
            && !trimmed_key.contains(' ');
        if looks_like_key {
            let leading = key_part.len() - key_part.trim_start().len();
            push_token(&mut out, &line[..leading], TokenKind::Plain);
            push_token(&mut out, &line[leading..pos], TokenKind::Attribute);
            push_token(&mut out, &line[pos..pos + 1], TokenKind::Operator);
            let value_tokens = highlight_code_line(&line[pos + 1..], lang);
            for tok in value_tokens {
                push_token(&mut out, &tok.text, tok.kind);
            }
            return out;
        }
    }
    highlight_code_line(line, lang)
}

fn highlight_code_line(line: &str, lang: DiffLang) -> Vec<HighlightToken> {
    let mut out = Vec::new();
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    let hash_comments = matches!(
        lang,
        DiffLang::Python | DiffLang::Shell | DiffLang::Toml | DiffLang::Yaml
    );
    let slash_comments = matches!(
        lang,
        DiffLang::Rust | DiffLang::TypeScript | DiffLang::Go | DiffLang::CLike | DiffLang::Css
    );
    let dash_comments = lang == DiffLang::Sql;

    // Rust attributes like `#[derive(...)]` or `#![allow(...)]`
    if lang == DiffLang::Rust {
        let trimmed = line.trim_start();
        if trimmed.starts_with("#[") || trimmed.starts_with("#![") {
            return vec![HighlightToken {
                text: line.to_string(),
                kind: TokenKind::Attribute,
            }];
        }
    }

    while i < len {
        let b = bytes[i];

        // Line comments
        if slash_comments && b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            push_token(&mut out, &line[i..], TokenKind::Comment);
            break;
        }
        if hash_comments && b == b'#' {
            push_token(&mut out, &line[i..], TokenKind::Comment);
            break;
        }
        if dash_comments && b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
            push_token(&mut out, &line[i..], TokenKind::Comment);
            break;
        }
        // Inline /* ... */ comment
        if slash_comments && b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let start = i;
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            if i + 1 < len {
                i += 2;
            } else {
                i = len;
            }
            push_token(&mut out, &line[start..i], TokenKind::Comment);
            continue;
        }
        // HTML/XML tags
        if lang == DiffLang::Html && b == b'<' {
            let start = i;
            i += 1;
            if i < len && (bytes[i] == b'/' || bytes[i] == b'!') {
                i += 1;
            }
            while i < len && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'-' | b'_')) {
                i += 1;
            }
            push_token(&mut out, &line[start..i], TokenKind::Type);
            continue;
        }

        // Strings ("...", '...', `...`)
        if b == b'"' || b == b'`' || (b == b'\'' && !is_rust_lifetime_or_non_string(lang, bytes, i))
        {
            let quote = b;
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            push_token(&mut out, &line[start..i], TokenKind::String);
            continue;
        }

        // Rust lifetimes like `'a`, `'static`
        if lang == DiffLang::Rust && b == b'\'' && i + 1 < len && is_ident_start(bytes[i + 1]) {
            let start = i;
            i += 1;
            while i < len && is_ident_cont(bytes[i]) {
                i += 1;
            }
            push_token(&mut out, &line[start..i], TokenKind::Attribute);
            continue;
        }

        // Decorators / CSS at-rules / shell `$VAR`
        if (b == b'@'
            && matches!(
                lang,
                DiffLang::Python | DiffLang::TypeScript | DiffLang::Css
            ))
            || (b == b'$' && lang == DiffLang::Shell)
        {
            let start = i;
            i += 1;
            while i < len && (is_ident_cont(bytes[i]) || bytes[i] == b'-') {
                i += 1;
            }
            if i > start + 1 {
                push_token(&mut out, &line[start..i], TokenKind::Attribute);
                continue;
            }
            push_token(&mut out, &line[start..i], TokenKind::Operator);
            continue;
        }

        // Numbers
        if b.is_ascii_digit() {
            let start = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'.')) {
                i += 1;
            }
            push_token(&mut out, &line[start..i], TokenKind::Number);
            continue;
        }

        // Identifiers, keywords, types, Rust macros
        if is_ident_start(b) {
            let start = i;
            i += 1;
            while i < len && is_ident_cont(bytes[i]) {
                i += 1;
            }
            let word = &line[start..i];

            if lang == DiffLang::Rust && i < len && bytes[i] == b'!' {
                i += 1;
                push_token(&mut out, &line[start..i], TokenKind::Attribute);
                continue;
            }

            let kind = classify_identifier(word, lang);
            push_token(&mut out, word, kind);
            continue;
        }

        // Single character fallback (preserves UTF-8 and exact whitespace)
        let start = i;
        let ch_len = line[i..].chars().next().map_or(1, char::len_utf8);
        i += ch_len;
        push_token(&mut out, &line[start..i], TokenKind::Plain);
    }

    out
}

fn is_rust_lifetime_or_non_string(lang: DiffLang, bytes: &[u8], i: usize) -> bool {
    if lang != DiffLang::Rust {
        return false;
    }
    // Check if it's a Rust char literal like `'a'` or `'\n'`
    if i + 2 < bytes.len() && bytes[i + 1] != b'\\' && bytes[i + 2] == b'\'' {
        return false;
    }
    if i + 3 < bytes.len() && bytes[i + 1] == b'\\' && bytes[i + 3] == b'\'' {
        return false;
    }
    true
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_ident_cont(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn classify_identifier(word: &str, lang: DiffLang) -> TokenKind {
    let is_kw = match lang {
        DiffLang::Rust => matches!(
            word,
            "as" | "async"
                | "await"
                | "break"
                | "const"
                | "continue"
                | "crate"
                | "dyn"
                | "else"
                | "enum"
                | "extern"
                | "false"
                | "fn"
                | "for"
                | "if"
                | "impl"
                | "in"
                | "let"
                | "loop"
                | "match"
                | "mod"
                | "move"
                | "mut"
                | "pub"
                | "ref"
                | "return"
                | "self"
                | "static"
                | "struct"
                | "super"
                | "trait"
                | "true"
                | "type"
                | "unsafe"
                | "use"
                | "where"
                | "while"
        ),
        DiffLang::TypeScript => matches!(
            word,
            "as" | "async"
                | "await"
                | "break"
                | "case"
                | "catch"
                | "class"
                | "const"
                | "continue"
                | "default"
                | "delete"
                | "do"
                | "else"
                | "enum"
                | "export"
                | "extends"
                | "false"
                | "finally"
                | "for"
                | "from"
                | "function"
                | "if"
                | "implements"
                | "import"
                | "in"
                | "instanceof"
                | "interface"
                | "let"
                | "new"
                | "null"
                | "of"
                | "private"
                | "protected"
                | "public"
                | "readonly"
                | "return"
                | "static"
                | "super"
                | "switch"
                | "this"
                | "throw"
                | "true"
                | "try"
                | "type"
                | "typeof"
                | "undefined"
                | "var"
                | "void"
                | "while"
                | "yield"
        ),
        DiffLang::Python => matches!(
            word,
            "and"
                | "as"
                | "assert"
                | "async"
                | "await"
                | "break"
                | "class"
                | "continue"
                | "def"
                | "del"
                | "elif"
                | "else"
                | "except"
                | "False"
                | "finally"
                | "for"
                | "from"
                | "global"
                | "if"
                | "import"
                | "in"
                | "is"
                | "lambda"
                | "None"
                | "nonlocal"
                | "not"
                | "or"
                | "pass"
                | "raise"
                | "return"
                | "True"
                | "try"
                | "while"
                | "with"
                | "yield"
        ),
        DiffLang::Go => matches!(
            word,
            "break"
                | "case"
                | "chan"
                | "const"
                | "continue"
                | "default"
                | "defer"
                | "else"
                | "fallthrough"
                | "false"
                | "for"
                | "func"
                | "go"
                | "goto"
                | "if"
                | "import"
                | "interface"
                | "map"
                | "nil"
                | "package"
                | "range"
                | "return"
                | "select"
                | "struct"
                | "switch"
                | "true"
                | "type"
                | "var"
        ),
        DiffLang::Shell => matches!(
            word,
            "if" | "then"
                | "else"
                | "elif"
                | "fi"
                | "for"
                | "in"
                | "do"
                | "done"
                | "while"
                | "case"
                | "esac"
                | "function"
                | "return"
                | "exit"
                | "export"
                | "local"
                | "set"
                | "true"
                | "false"
        ),
        DiffLang::Sql => {
            let up = word.to_ascii_uppercase();
            matches!(
                up.as_str(),
                "SELECT"
                    | "FROM"
                    | "WHERE"
                    | "INSERT"
                    | "INTO"
                    | "VALUES"
                    | "UPDATE"
                    | "SET"
                    | "DELETE"
                    | "CREATE"
                    | "TABLE"
                    | "INDEX"
                    | "ALTER"
                    | "DROP"
                    | "JOIN"
                    | "LEFT"
                    | "RIGHT"
                    | "INNER"
                    | "ON"
                    | "AND"
                    | "OR"
                    | "NOT"
                    | "NULL"
                    | "IS"
                    | "IN"
                    | "AS"
                    | "ORDER"
                    | "BY"
                    | "GROUP"
                    | "LIMIT"
                    | "PRIMARY"
                    | "KEY"
            )
        }
        DiffLang::CLike => matches!(
            word,
            "auto"
                | "bool"
                | "break"
                | "case"
                | "catch"
                | "class"
                | "const"
                | "continue"
                | "default"
                | "do"
                | "else"
                | "enum"
                | "extern"
                | "false"
                | "for"
                | "func"
                | "guard"
                | "if"
                | "import"
                | "in"
                | "inline"
                | "let"
                | "namespace"
                | "new"
                | "nil"
                | "null"
                | "nullptr"
                | "override"
                | "private"
                | "protected"
                | "public"
                | "return"
                | "self"
                | "sizeof"
                | "static"
                | "struct"
                | "switch"
                | "template"
                | "this"
                | "throw"
                | "true"
                | "try"
                | "typedef"
                | "typename"
                | "using"
                | "val"
                | "var"
                | "virtual"
                | "void"
                | "while"
        ),
        DiffLang::Toml | DiffLang::Yaml => matches!(word, "true" | "false" | "null"),
        _ => false,
    };

    if is_kw {
        return TokenKind::Keyword;
    }

    // Built-in Rust primitive types
    if lang == DiffLang::Rust
        && matches!(
            word,
            "bool"
                | "char"
                | "str"
                | "u8"
                | "u16"
                | "u32"
                | "u64"
                | "u128"
                | "usize"
                | "i8"
                | "i16"
                | "i32"
                | "i64"
                | "i128"
                | "isize"
                | "f32"
                | "f64"
                | "Self"
                | "Option"
                | "Result"
                | "String"
                | "Vec"
                | "Arc"
                | "Box"
        )
    {
        return TokenKind::Type;
    }

    // PascalCase identifiers as Type in typed / OO languages
    if matches!(
        lang,
        DiffLang::Rust | DiffLang::TypeScript | DiffLang::Go | DiffLang::Python | DiffLang::CLike
    ) && word.len() >= 2
        && word.as_bytes()[0].is_ascii_uppercase()
        && word.bytes().any(|c| c.is_ascii_lowercase())
    {
        return TokenKind::Type;
    }

    TokenKind::Plain
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip(path: &str, line: &str) -> Vec<HighlightToken> {
        let tokens = highlight_line(path, line);
        let joined: String = tokens.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(joined, line, "tokenization must be lossless for {path}");
        tokens
    }

    #[test]
    fn rust_highlighting_handles_keywords_types_lifetimes_macros_and_comments() {
        let line = "    pub async fn run<'a>(jobs: Vec<ForgeCiJob>) -> Result<()> { println!(\"ok\"); // done";
        let tokens = roundtrip("crates/forge/src/github.rs", line);
        assert!(
            tokens
                .iter()
                .any(|t| t.kind == TokenKind::Keyword && t.text.contains("pub"))
        );
        assert!(
            tokens
                .iter()
                .any(|t| t.kind == TokenKind::Attribute && t.text == "'a")
        );
        assert!(
            tokens
                .iter()
                .any(|t| t.kind == TokenKind::Type && t.text == "ForgeCiJob")
        );
        assert!(
            tokens
                .iter()
                .any(|t| t.kind == TokenKind::Attribute && t.text == "println!")
        );
        assert!(
            tokens
                .iter()
                .any(|t| t.kind == TokenKind::String && t.text == "\"ok\"")
        );
        assert!(
            tokens
                .iter()
                .any(|t| t.kind == TokenKind::Comment && t.text == "// done")
        );
    }

    #[test]
    fn json_and_toml_highlight_keys_strings_and_numbers() {
        let json_tokens = roundtrip("package.json", r#"  "version": "0.1.15", // current"#);
        assert!(
            json_tokens
                .iter()
                .any(|t| t.kind == TokenKind::Attribute && t.text == "\"version\"")
        );
        assert!(
            json_tokens
                .iter()
                .any(|t| t.kind == TokenKind::String && t.text == "\"0.1.15\"")
        );

        let toml_tokens = roundtrip("Cargo.toml", "edition = \"2024\" # rust edition");
        assert!(
            toml_tokens
                .iter()
                .any(|t| t.kind == TokenKind::Attribute && t.text.trim() == "edition")
        );
        assert!(
            toml_tokens
                .iter()
                .any(|t| t.kind == TokenKind::String && t.text == "\"2024\"")
        );
        assert!(
            toml_tokens
                .iter()
                .any(|t| t.kind == TokenKind::Comment && t.text == "# rust edition")
        );
    }

    #[test]
    fn typescript_and_python_preserve_unicode_losslessly() {
        let ts = roundtrip(
            "apps/ui/index.tsx",
            "export const title: string = \"中文标题\"; // 注释",
        );
        assert!(ts.iter().any(|t| t.kind == TokenKind::Keyword));
        assert!(ts.iter().any(|t| t.kind == TokenKind::String));
        assert!(ts.iter().any(|t| t.kind == TokenKind::Comment));

        let py = roundtrip("scripts/check.py", "def count_items(n: int = 42): # total");
        assert!(
            py.iter()
                .any(|t| t.kind == TokenKind::Keyword && t.text == "def")
        );
        assert!(
            py.iter()
                .any(|t| t.kind == TokenKind::Number && t.text == "42")
        );
    }

    #[test]
    fn long_lines_over_4kib_bail_out_to_single_plain_span() {
        let prefix = "export const payload = \"";
        let suffix = "\";";
        let exact_pad = MAX_HIGHLIGHT_LINE_BYTES - prefix.len() - suffix.len();
        let at_limit = format!("{prefix}{}{suffix}", "a".repeat(exact_pad));
        assert_eq!(at_limit.len(), MAX_HIGHLIGHT_LINE_BYTES);

        let highlighted = roundtrip("dist/bundle.js", &at_limit);
        assert!(
            highlighted
                .iter()
                .any(|t| t.kind == TokenKind::Keyword && t.text.contains("export")),
            "lines <= MAX_HIGHLIGHT_LINE_BYTES must highlight normally"
        );
        assert!(
            highlighted.iter().any(|t| t.kind == TokenKind::String),
            "lines <= MAX_HIGHLIGHT_LINE_BYTES must highlight string literals"
        );

        let over_limit = format!("{at_limit};");
        assert_eq!(over_limit.len(), MAX_HIGHLIGHT_LINE_BYTES + 1);
        let bailed = highlight_line("dist/bundle.js", &over_limit);
        assert_eq!(
            bailed,
            vec![HighlightToken {
                text: over_limit,
                kind: TokenKind::Plain,
            }]
        );

        let minified_json = format!("{{\"data\":\"{}\"}}", "x".repeat(200 * 1024));
        let bailed_json = highlight_line("payload.json", &minified_json);
        assert_eq!(bailed_json.len(), 1);
        assert_eq!(bailed_json[0].kind, TokenKind::Plain);
        assert_eq!(bailed_json[0].text, minified_json);
    }
}
