//! Multi-root workspace path rewriting for ported sessions.
//!
//! A [`PathRewriteMap`] maps every workspace root of a project (the primary
//! checkout and each worktree, plus an optional home directory) from the
//! source machine to the target machine. It replaces the single-pair prefix
//! swap Session Clone used before, and is applied to the *imported copy* of a
//! transcript only; exports are never mutated.
//!
//! Matching rules (see `docs/specs/runtime/workspace-snapshot-compute-port.md`
//! §C.3 "Path rewriting"):
//!
//! - Whole-string prefix matches ([`PathRewriter::rewrite_path`]) and embedded
//!   occurrences inside larger strings ([`PathRewriter::rewrite_text`]), bounded
//!   on the left by start/whitespace/quote/`=`/`(`/… and on the right by a
//!   separator, the end, a quote, whitespace, or punctuation, so `/a/app` never
//!   rewrites `/a/app-2`.
//! - Pairs are tried longest-first; the home pair is tried last, so it only
//!   rewrites paths no root covers.
//! - Windows sources match case-insensitively and accept both separators. When
//!   source and target styles differ, separators inside the matched path token
//!   are converted (`C:\u\app\src\a.rs` → `/home/u/app/src/a.rs`).
//!   An embedded path that follows a quote extends to the closing quote, so
//!   quoted paths with spaces convert completely.
//! - `file://` URIs are percent-decoded for matching and re-encoded; a
//!   `?query` or `#fragment` is kept verbatim.
//! - String values that parse as JSON objects or arrays are rewritten
//!   recursively and re-serialised (JSON-in-JSON, for example Codex
//!   `function_call.arguments`). Other string leaves and object keys that
//!   look like a single path are rewritten as a whole path first, so
//!   `C:\u\app\my folder\a.rs` converts past the space.

use std::borrow::Cow;

use percent_encoding::{AsciiSet, CONTROLS, percent_decode_str, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Maximum number of root pairs one rewrite map may carry.
pub const MAX_PATH_REWRITE_PAIRS: usize = 256;

/// The absolute-path convention a path was written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PathStyle {
    Posix,
    Windows,
}

impl PathStyle {
    /// The style of absolute paths on the machine running this code.
    pub const fn native() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else {
            Self::Posix
        }
    }

    /// Infers the style of an absolute path: a drive letter (`C:`) or a UNC
    /// prefix (`\\server`) is Windows; anything else is POSIX.
    pub fn detect(path: &str) -> Self {
        let bytes = path.as_bytes();
        let drive = bytes.len() >= 2
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && (bytes.len() == 2 || bytes[2] == b'\\' || bytes[2] == b'/');
        if drive || path.starts_with("\\\\") {
            Self::Windows
        } else {
            Self::Posix
        }
    }
}

/// One `source → target` root pair.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PathRewritePair {
    pub source: String,
    pub target: String,
}

/// Ordered root map used to rewrite absolute paths from one machine to another.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PathRewriteMap {
    /// Root pairs. Order does not matter: matching is longest-first.
    #[serde(default)]
    pub pairs: Vec<PathRewritePair>,
    /// Source home directory, applied last and only to paths no root covers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_home: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_home: Option<String>,
    /// Style of every source path. Inferred per path when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_style: Option<PathStyle>,
    /// Style of every target path. Inferred per path when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_style: Option<PathStyle>,
}

impl PathRewriteMap {
    /// A map with a single root pair (the legacy Session Clone behaviour).
    pub fn single(source: impl Into<String>, target: impl Into<String>) -> Self {
        Self::default().with_pair(source, target)
    }

    /// Adds a root pair.
    pub fn with_pair(mut self, source: impl Into<String>, target: impl Into<String>) -> Self {
        self.push_pair(source, target);
        self
    }

    /// Adds a root pair unless one with the same source is already present.
    pub fn push_pair(&mut self, source: impl Into<String>, target: impl Into<String>) {
        let source = source.into();
        let target = target.into();
        let key = normalized_root_key(&source);
        if key.is_empty()
            || self
                .pairs
                .iter()
                .any(|pair| normalized_root_key(&pair.source) == key)
        {
            return;
        }
        self.pairs.push(PathRewritePair { source, target });
    }

    /// Sets the home fallback pair.
    pub fn with_home(mut self, source: impl Into<String>, target: impl Into<String>) -> Self {
        self.source_home = Some(source.into());
        self.target_home = Some(target.into());
        self
    }

    pub fn is_empty(&self) -> bool {
        self.pairs.is_empty() && (self.source_home.is_none() || self.target_home.is_none())
    }

    /// Compiles the map into a reusable matcher.
    pub fn compile(&self) -> PathRewriter {
        let mut roots: Vec<CompiledPair> = self
            .pairs
            .iter()
            .filter_map(|pair| CompiledPair::new(&pair.source, &pair.target, self))
            .collect();
        roots.sort_by(|left, right| {
            right
                .source
                .chars()
                .count()
                .cmp(&left.source.chars().count())
        });
        if let (Some(source_home), Some(target_home)) = (&self.source_home, &self.target_home)
            && let Some(home) = CompiledPair::new(source_home, target_home, self)
        {
            roots.push(home);
        }
        let mut start_chars = Vec::new();
        for pair in &roots {
            if let Some(first) = pair.source.chars().next() {
                match pair.source_style {
                    PathStyle::Posix => start_chars.push(first),
                    PathStyle::Windows if is_separator(first) => {
                        start_chars.extend(['/', '\\']);
                    }
                    PathStyle::Windows => {
                        start_chars.extend(first.to_lowercase());
                        start_chars.extend(first.to_uppercase());
                    }
                }
            }
        }
        if !roots.is_empty() {
            start_chars.extend(['f', 'F']);
        }
        start_chars.sort_unstable();
        start_chars.dedup();
        PathRewriter {
            pairs: roots,
            start_chars,
        }
    }

    /// Whole-string rewrite; `None` when no root covers `raw`.
    pub fn rewrite_path(&self, raw: &str) -> Option<String> {
        self.compile().rewrite_path(raw)
    }

    /// Rewrites every bounded occurrence of a source root inside `text`.
    pub fn rewrite_text(&self, text: &str) -> String {
        self.compile().rewrite_text(text).into_owned()
    }
}

#[derive(Debug, Clone)]
struct CompiledPair {
    source: String,
    target: String,
    source_style: PathStyle,
    target_style: PathStyle,
}

impl CompiledPair {
    fn new(source: &str, target: &str, map: &PathRewriteMap) -> Option<Self> {
        let source = trim_root(source.trim());
        let target = trim_root(target.trim());
        if source.is_empty() || target.is_empty() {
            return None;
        }
        Some(Self {
            source_style: map
                .source_style
                .unwrap_or_else(|| PathStyle::detect(source)),
            target_style: map
                .target_style
                .unwrap_or_else(|| PathStyle::detect(target)),
            source: source.to_string(),
            target: target.to_string(),
        })
    }

    /// Byte length of the source root matched at the start of `text`.
    fn match_prefix(&self, text: &str) -> Option<usize> {
        match self.source_style {
            PathStyle::Posix => text.starts_with(&self.source).then_some(self.source.len()),
            PathStyle::Windows => {
                let mut consumed = 0;
                let mut candidate = text.chars();
                for expected in self.source.chars() {
                    let actual = candidate.next()?;
                    let same = actual == expected
                        || (is_separator(actual) && is_separator(expected))
                        || actual.to_lowercase().eq(expected.to_lowercase());
                    if !same {
                        return None;
                    }
                    consumed += actual.len_utf8();
                }
                Some(consumed)
            }
        }
    }

    fn convert_rest(&self, rest: &str) -> String {
        convert_separators(rest, self.source_style, self.target_style)
    }
}

/// A compiled [`PathRewriteMap`].
#[derive(Debug, Clone)]
pub struct PathRewriter {
    pairs: Vec<CompiledPair>,
    start_chars: Vec<char>,
}

impl PathRewriter {
    pub fn is_empty(&self) -> bool {
        self.pairs.is_empty()
    }

    /// Whole-string rewrite of an absolute path (or `file://` URI); `None`
    /// when no root covers it.
    pub fn rewrite_path(&self, raw: &str) -> Option<String> {
        if starts_with_ignore_ascii_case(raw, "file://") {
            let (consumed, rewritten) = self.rewrite_file_uri_at(raw, 0)?;
            let suffix = &raw[consumed..];
            return (suffix.is_empty() || suffix.starts_with(['?', '#']))
                .then(|| format!("{rewritten}{suffix}"));
        }
        self.rewrite_plain_path(raw)
    }

    /// Rewrites a string that may be one whole path (a JSON leaf or key):
    /// as a whole path when it plausibly is one, otherwise every embedded
    /// occurrence.
    fn rewrite_leaf_text<'a>(&self, raw: &'a str) -> Cow<'a, str> {
        if looks_like_single_path(raw)
            && let Some(rewritten) = self.rewrite_path(raw)
        {
            return Cow::Owned(rewritten);
        }
        self.rewrite_text(raw)
    }

    fn rewrite_plain_path(&self, raw: &str) -> Option<String> {
        for pair in &self.pairs {
            let Some(len) = pair.match_prefix(raw) else {
                continue;
            };
            let rest = &raw[len..];
            if rest.is_empty() || rest.starts_with(is_separator) {
                return Some(format!("{}{}", pair.target, pair.convert_rest(rest)));
            }
        }
        None
    }

    /// Rewrites every bounded occurrence of a source root inside `text`.
    pub fn rewrite_text<'a>(&self, text: &'a str) -> Cow<'a, str> {
        if self.pairs.is_empty() {
            return Cow::Borrowed(text);
        }
        let mut out: Option<String> = None;
        let mut copied_upto = 0;
        let mut pos = 0;
        while pos < text.len() {
            let Some(ch) = text[pos..].chars().next() else {
                break;
            };
            if self.start_chars.binary_search(&ch).is_ok()
                && left_boundary_ok(text, pos)
                && let Some((consumed, replacement)) = self
                    .rewrite_file_uri_at(text, pos)
                    .or_else(|| self.rewrite_embedded_path_at(text, pos))
            {
                let buffer = out.get_or_insert_with(|| String::with_capacity(text.len() + 32));
                buffer.push_str(&text[copied_upto..pos]);
                buffer.push_str(&replacement);
                pos += consumed;
                copied_upto = pos;
                continue;
            }
            pos += ch.len_utf8();
        }
        match out {
            None => Cow::Borrowed(text),
            Some(mut buffer) => {
                buffer.push_str(&text[copied_upto..]);
                Cow::Owned(buffer)
            }
        }
    }

    fn rewrite_embedded_path_at(&self, text: &str, pos: usize) -> Option<(usize, String)> {
        let tail = &text[pos..];
        for pair in &self.pairs {
            let Some(len) = pair.match_prefix(tail) else {
                continue;
            };
            if !right_boundary_ok(&tail[len..]) {
                continue;
            }
            if pair.source_style == pair.target_style {
                return Some((len, pair.target.clone()));
            }
            let rest = &tail[len..];
            // A quoted path runs to the closing quote on the same line.
            let quoted_len = text[..pos]
                .chars()
                .next_back()
                .filter(|quote| matches!(quote, '"' | '\''))
                .and_then(|quote| {
                    rest.find([quote, '\n'])
                        .filter(|&end| rest[end..].starts_with(quote))
                });
            let token_end = len + quoted_len.unwrap_or_else(|| token_len(rest));
            let rest = &tail[len..token_end];
            return Some((
                token_end,
                format!("{}{}", pair.target, pair.convert_rest(rest)),
            ));
        }
        None
    }

    fn rewrite_file_uri_at(&self, text: &str, pos: usize) -> Option<(usize, String)> {
        let tail = &text[pos..];
        if !starts_with_ignore_ascii_case(tail, "file://") {
            return None;
        }
        let after_scheme = &tail[7..];
        let host_len = if after_scheme.starts_with('/') {
            0
        } else if starts_with_ignore_ascii_case(after_scheme, "localhost/") {
            9
        } else {
            return None;
        };
        let path_start = 7 + host_len;
        let path_len = uri_token_len(&tail[path_start..]);
        let encoded_path = &tail[path_start..path_start + path_len];
        let decoded = percent_decode_str(encoded_path).decode_utf8().ok()?;
        let decoded_bytes = decoded.as_bytes();
        let local = if decoded_bytes.len() >= 3
            && decoded_bytes[0] == b'/'
            && decoded_bytes[1].is_ascii_alphabetic()
            && decoded_bytes[2] == b':'
        {
            &decoded[1..]
        } else {
            &decoded[..]
        };
        let rewritten = self.rewrite_plain_path(local)?;
        let uri_path = if PathStyle::detect(&rewritten) == PathStyle::Windows {
            format!("/{}", rewritten.replace('\\', "/"))
        } else {
            rewritten
        };
        Some((
            path_start + path_len,
            format!("file://{}", utf8_percent_encode(&uri_path, FILE_URI_PATH)),
        ))
    }

    /// Rewrites one JSON string leaf: JSON objects/arrays encoded inside the
    /// string are rewritten recursively and re-serialised, a string that
    /// looks like a single path is rewritten as a whole path, anything else
    /// as text. `None` when nothing changed.
    pub fn rewrite_string_leaf(&self, raw: &str) -> Option<String> {
        let trimmed = raw.trim_start();
        if (trimmed.starts_with('{') || trimmed.starts_with('['))
            && let Ok(mut nested) = serde_json::from_str::<Value>(raw)
            && (nested.is_object() || nested.is_array())
        {
            return self
                .rewrite_json(&mut nested)
                .then(|| serde_json::to_string(&nested).ok())
                .flatten();
        }
        match self.rewrite_leaf_text(raw) {
            Cow::Borrowed(_) => None,
            Cow::Owned(changed) => Some(changed),
        }
    }

    /// Rewrites every string leaf and object key of `value` in place.
    /// Returns whether anything changed.
    pub fn rewrite_json(&self, value: &mut Value) -> bool {
        if self.pairs.is_empty() {
            return false;
        }
        match value {
            Value::String(text) => match self.rewrite_string_leaf(text) {
                Some(changed) => {
                    *text = changed;
                    true
                }
                None => false,
            },
            Value::Array(items) => {
                let mut changed = false;
                for item in items {
                    changed |= self.rewrite_json(item);
                }
                changed
            }
            Value::Object(map) => {
                let mut changed = false;
                for item in map.values_mut() {
                    changed |= self.rewrite_json(item);
                }
                let renamed: Vec<(String, String)> = map
                    .keys()
                    .filter_map(|key| match self.rewrite_leaf_text(key) {
                        Cow::Owned(new_key) if !map.contains_key(&new_key) => {
                            Some((key.clone(), new_key))
                        }
                        _ => None,
                    })
                    .collect();
                for (old_key, new_key) in renamed {
                    if let Some(item) = map.remove(&old_key) {
                        map.insert(new_key, item);
                        changed = true;
                    }
                }
                changed
            }
            _ => false,
        }
    }

    /// Rewrites only the path-bearing header lines of a unified diff or an
    /// `apply_patch` envelope, never the content lines.
    pub fn rewrite_patch_headers<'a>(&self, patch: &'a str) -> Cow<'a, str> {
        const HEADERS: [&str; 10] = [
            "--- ",
            "+++ ",
            "diff --git ",
            "Index: ",
            "rename from ",
            "rename to ",
            "*** Update File: ",
            "*** Add File: ",
            "*** Delete File: ",
            "*** Move to: ",
        ];
        if self.pairs.is_empty() {
            return Cow::Borrowed(patch);
        }
        let mut out: Option<String> = None;
        let mut offset = 0;
        for line in patch.split_inclusive('\n') {
            let rewritten = if HEADERS.iter().any(|header| line.starts_with(header)) {
                self.rewrite_text(line)
            } else {
                Cow::Borrowed(line)
            };
            if let Cow::Owned(changed) = rewritten {
                let buffer = out.get_or_insert_with(|| {
                    let mut buffer = String::with_capacity(patch.len() + 32);
                    buffer.push_str(&patch[..offset]);
                    buffer
                });
                buffer.push_str(&changed);
            } else if let Some(buffer) = out.as_mut() {
                buffer.push_str(line);
            }
            offset += line.len();
        }
        match out {
            Some(buffer) => Cow::Owned(buffer),
            None => Cow::Borrowed(patch),
        }
    }
}

/// Characters percent-encoded in a `file://` URI path.
const FILE_URI_PATH: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'`')
    .add(b'{')
    .add(b'}');

fn is_separator(ch: char) -> bool {
    ch == '/' || ch == '\\'
}

/// ASCII case-insensitive prefix test that never slices inside a character.
fn starts_with_ignore_ascii_case(text: &str, prefix: &str) -> bool {
    text.as_bytes()
        .get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix.as_bytes()))
}

/// Whether a whole string plausibly is one path (possibly with spaces in
/// its components) rather than a command line or prose: no shell
/// metacharacters or control characters, and no later word that starts an
/// option, another absolute path, or a URI.
fn looks_like_single_path(raw: &str) -> bool {
    if raw
        .chars()
        .any(|ch| ch.is_control() || matches!(ch, '"' | '\'' | '`' | '|' | '&' | ';' | '<' | '>'))
    {
        return false;
    }
    !raw.split(' ').skip(1).any(|word| {
        word.starts_with(['-', '/', '\\'])
            || PathStyle::detect(word) == PathStyle::Windows
            || starts_with_ignore_ascii_case(word, "file:")
    })
}

/// Strips trailing separators. `/` becomes empty and is therefore never used
/// as a root; a bare drive stays `C:`.
fn trim_root(root: &str) -> &str {
    root.trim_end_matches(['/', '\\'])
}

fn normalized_root_key(root: &str) -> String {
    let trimmed = trim_root(root.trim());
    match PathStyle::detect(trimmed) {
        PathStyle::Windows => trimmed.replace('\\', "/").to_lowercase(),
        PathStyle::Posix => trimmed.to_string(),
    }
}

fn convert_separators(rest: &str, source: PathStyle, target: PathStyle) -> String {
    match (source, target) {
        (PathStyle::Windows, PathStyle::Posix) => rest.replace('\\', "/"),
        (PathStyle::Posix, PathStyle::Windows) => rest.replace('/', "\\"),
        _ => rest.to_string(),
    }
}

fn left_boundary_ok(text: &str, pos: usize) -> bool {
    match text[..pos].chars().next_back() {
        None => true,
        Some(prev) => {
            prev.is_whitespace()
                || matches!(
                    prev,
                    '"' | '\'' | '`' | '=' | '(' | '[' | '{' | ',' | ';' | '<' | '>' | '|'
                )
        }
    }
}

fn right_boundary_ok(rest: &str) -> bool {
    match rest.chars().next() {
        None => true,
        Some(next) => {
            next.is_whitespace()
                || matches!(
                    next,
                    '/' | '\\'
                        | '"'
                        | '\''
                        | '`'
                        | ')'
                        | ']'
                        | '}'
                        | ','
                        | ';'
                        | ':'
                        | '|'
                        | '&'
                        | '<'
                        | '>'
                )
        }
    }
}

fn is_token_terminator(ch: char) -> bool {
    ch.is_whitespace()
        || matches!(
            ch,
            '"' | '\'' | '`' | ')' | ']' | '}' | ',' | ';' | '|' | '&' | '<' | '>'
        )
}

fn token_len(rest: &str) -> usize {
    rest.find(is_token_terminator).unwrap_or(rest.len())
}

/// Length of a `file://` URI path; a `?query` or `#fragment` ends it.
fn uri_token_len(rest: &str) -> usize {
    rest.find(|ch: char| {
        ch.is_whitespace()
            || matches!(
                ch,
                '"' | '\'' | '`' | '<' | '>' | ')' | ']' | '}' | '?' | '#'
            )
    })
    .unwrap_or(rest.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn posix_map() -> PathRewriter {
        PathRewriteMap::default()
            .with_pair("/src/app", "/dst/app")
            .with_pair("/src/app-wt", "/dst/wt")
            .with_pair(
                "/home/u/.vibex/worktrees/p1/feat-1a2b",
                "/home/t/.vibex/worktrees/p9/feat-1a2b",
            )
            .with_home("/home/u", "/home/t")
            .compile()
    }

    #[test]
    fn whole_string_prefix_matches_respect_separator_boundaries() {
        let map = posix_map();
        assert_eq!(map.rewrite_path("/src/app").as_deref(), Some("/dst/app"));
        assert_eq!(
            map.rewrite_path("/src/app/crates/core").as_deref(),
            Some("/dst/app/crates/core")
        );
        assert_eq!(
            map.rewrite_path("/src/app-wt/x.rs").as_deref(),
            Some("/dst/wt/x.rs")
        );
        assert_eq!(map.rewrite_path("/src/app-2/file.rs"), None);
        assert_eq!(map.rewrite_path("relative/src/app"), None);
    }

    #[test]
    fn embedded_occurrences_are_bounded_and_longest_first() {
        let map = posix_map();
        assert_eq!(
            map.rewrite_text("cd /src/app && cargo test --manifest-path=/src/app-wt/Cargo.toml"),
            "cd /dst/app && cargo test --manifest-path=/dst/wt/Cargo.toml"
        );
        assert_eq!(
            map.rewrite_text("*** Update File: /src/app/x.rs"),
            "*** Update File: /dst/app/x.rs"
        );
        assert_eq!(
            map.rewrite_text("open \"/src/app/a b.rs\" and '/src/app'"),
            "open \"/dst/app/a b.rs\" and '/dst/app'"
        );
        assert_eq!(map.rewrite_text("(/src/app/x)"), "(/dst/app/x)");
        // Lookalikes stay untouched.
        for untouched in [
            "/src/app-2/file.rs",
            "/opt/src/app/x",
            "https://example.com/src/app/x",
            "C:/src/app",
            "/src/apple",
        ] {
            assert_eq!(map.rewrite_text(untouched), untouched, "{untouched}");
        }
    }

    #[test]
    fn home_pair_applies_only_to_paths_no_root_covers() {
        let map = posix_map();
        assert_eq!(
            map.rewrite_text("cat /home/u/.gitconfig"),
            "cat /home/t/.gitconfig"
        );
        assert_eq!(
            map.rewrite_path("/home/u/.vibex/worktrees/p1/feat-1a2b/src/lib.rs")
                .as_deref(),
            Some("/home/t/.vibex/worktrees/p9/feat-1a2b/src/lib.rs")
        );
        assert_eq!(map.rewrite_path("/home/uu/x"), None);
    }

    #[test]
    fn windows_sources_match_case_insensitively_and_convert_separators() {
        let map = PathRewriteMap::single(r"C:\Users\me\app", "/home/me/app").compile();
        assert_eq!(
            map.rewrite_path(r"C:\Users\me\app\src\a.rs").as_deref(),
            Some("/home/me/app/src/a.rs")
        );
        assert_eq!(
            map.rewrite_path(r"c:/users/ME/App/src/a.rs").as_deref(),
            Some("/home/me/app/src/a.rs")
        );
        assert_eq!(
            map.rewrite_text(r#"type "C:\Users\me\app\README.md" && dir C:\Users\me\app-2"#),
            r#"type "/home/me/app/README.md" && dir C:\Users\me\app-2"#
        );

        let reverse = PathRewriteMap::single("/home/me/app", r"D:\work\app").compile();
        assert_eq!(
            reverse.rewrite_path("/home/me/app/src/a.rs").as_deref(),
            Some(r"D:\work\app\src\a.rs")
        );
        assert_eq!(
            reverse.rewrite_text("cargo test --manifest-path /home/me/app/Cargo.toml --lib"),
            r"cargo test --manifest-path D:\work\app\Cargo.toml --lib"
        );
    }

    #[test]
    fn file_uris_are_decoded_for_matching_and_re_encoded() {
        let map = PathRewriteMap::single("/src/my app", "/dst/my app").compile();
        assert_eq!(
            map.rewrite_text("see file:///src/my%20app/a.rs for details"),
            "see file:///dst/my%20app/a.rs for details"
        );
        assert_eq!(
            map.rewrite_path("file:///src/my%20app").as_deref(),
            Some("file:///dst/my%20app")
        );

        let windows = PathRewriteMap::single(r"C:\Users\me\app", "/home/me/app").compile();
        assert_eq!(
            windows.rewrite_text("file:///c%3A/Users/me/app/src/a.rs"),
            "file:///home/me/app/src/a.rs"
        );
        let to_windows = PathRewriteMap::single("/home/me/app", r"C:\w\app").compile();
        assert_eq!(
            to_windows.rewrite_text("file:///home/me/app/src/a.rs"),
            "file:///C:/w/app/src/a.rs"
        );
        assert_eq!(
            map.rewrite_text("file://server/src/my%20app/a.rs"),
            "file://server/src/my%20app/a.rs"
        );
    }

    #[test]
    fn file_uri_query_and_fragment_are_kept_verbatim() {
        let map = PathRewriteMap::single("/src/app", "/dst/app").compile();
        assert_eq!(
            map.rewrite_path("file:///src/app/a.rs#L10").as_deref(),
            Some("file:///dst/app/a.rs#L10")
        );
        assert_eq!(
            map.rewrite_path("file:///src/app/a.rs?line=3#L3")
                .as_deref(),
            Some("file:///dst/app/a.rs?line=3#L3")
        );
        assert_eq!(
            map.rewrite_text("open file:///src/app/a.rs#L10-L12 and file:///src/app?x=1."),
            "open file:///dst/app/a.rs#L10-L12 and file:///dst/app?x=1."
        );
        assert_eq!(map.rewrite_path("file:///src/app/a.rs junk"), None);
        let to_windows = PathRewriteMap::single("/src/app", r"C:\w\app").compile();
        assert_eq!(
            to_windows.rewrite_text("file:///src/app/a.rs#L1"),
            "file:///C:/w/app/a.rs#L1"
        );
        // Non-ASCII text right after an `f` never panics on a char boundary.
        assert_eq!(map.rewrite_text("f€€ file€"), "f€€ file€");
        assert_eq!(map.rewrite_path("fi€"), None);
    }

    #[test]
    fn paths_with_spaces_convert_completely_across_styles() {
        let map = PathRewriteMap::single(r"C:\Users\me\app", "/home/me/app").compile();
        assert_eq!(
            map.rewrite_string_leaf(r"C:\Users\me\app\my folder\a.rs")
                .as_deref(),
            Some("/home/me/app/my folder/a.rs")
        );
        assert_eq!(
            map.rewrite_text(r#"type "C:\Users\me\app\my folder\a.rs" now"#),
            r#"type "/home/me/app/my folder/a.rs" now"#
        );
        assert_eq!(
            map.rewrite_text(r"open 'C:\Users\me\app\a b\c.rs' C:\Users\me\app\d e"),
            r"open '/home/me/app/a b/c.rs' /home/me/app/d e"
        );
        // A command line is not one path: only the root token converts.
        assert_eq!(
            map.rewrite_string_leaf(r"C:\Users\me\app\run.bat --out C:\tmp\x")
                .as_deref(),
            Some(r"/home/me/app/run.bat --out C:\tmp\x")
        );
        let mut value = json!({
            "file_path": r"C:\Users\me\app\my folder\a.rs",
            "changes": { r"C:\Users\me\app\my folder\b.rs": {"type": "add"} }
        });
        assert!(map.rewrite_json(&mut value));
        assert_eq!(value["file_path"], "/home/me/app/my folder/a.rs");
        assert!(
            value["changes"]
                .get("/home/me/app/my folder/b.rs")
                .is_some()
        );

        let reverse = PathRewriteMap::single("/home/me/app", r"D:\w\app").compile();
        assert_eq!(
            reverse
                .rewrite_string_leaf("/home/me/app/my folder/a.rs")
                .as_deref(),
            Some(r"D:\w\app\my folder\a.rs")
        );
        assert_eq!(
            reverse
                .rewrite_string_leaf("/home/me/app/x.sh /etc/hosts")
                .as_deref(),
            Some(r"D:\w\app\x.sh /etc/hosts")
        );
    }

    #[test]
    fn json_leaves_keys_and_json_in_json_are_rewritten() {
        let map = posix_map();
        let mut value = json!({
            "cwd": "/src/app",
            "arguments": "{\"command\":[\"bash\",\"-lc\",\"ls /src/app-wt\"],\"workdir\":\"/src/app\"}",
            "changes": { "/src/app/a.rs": { "type": "update" } },
            "count": 3,
            "note": "/src/app-2 stays"
        });
        assert!(map.rewrite_json(&mut value));
        assert_eq!(value["cwd"], "/dst/app");
        let arguments: Value = serde_json::from_str(value["arguments"].as_str().unwrap()).unwrap();
        assert_eq!(arguments["command"][2], "ls /dst/wt");
        assert_eq!(arguments["workdir"], "/dst/app");
        assert!(value["changes"].get("/dst/app/a.rs").is_some());
        assert_eq!(value["note"], "/src/app-2 stays");

        let mut unchanged = json!({"a": "/elsewhere", "b": "{\"x\":1}"});
        assert!(!map.rewrite_json(&mut unchanged));
        assert_eq!(unchanged["b"], "{\"x\":1}");
    }

    #[test]
    fn patch_rewrite_touches_headers_only() {
        let map = posix_map();
        let patch = "--- /src/app/a.rs\n+++ /src/app/a.rs\n@@ -1 +1 @@\n-let p = \"/src/app\";\n+let p = \"/src/app/x\";\n";
        let rewritten = map.rewrite_patch_headers(patch);
        assert_eq!(
            rewritten,
            "--- /dst/app/a.rs\n+++ /dst/app/a.rs\n@@ -1 +1 @@\n-let p = \"/src/app\";\n+let p = \"/src/app/x\";\n"
        );
    }

    #[test]
    fn map_serde_is_camel_case_and_optional_fields_default() {
        let map = PathRewriteMap::single("/a", "/b").with_home("/h", "/t");
        let json = serde_json::to_value(&map).unwrap();
        assert_eq!(json["sourceHome"], "/h");
        let decoded: PathRewriteMap =
            serde_json::from_str(r#"{"pairs":[{"source":"/a","target":"/b"}]}"#).unwrap();
        assert_eq!(decoded, PathRewriteMap::single("/a", "/b"));
        assert_eq!(PathStyle::detect(r"C:\x"), PathStyle::Windows);
        assert_eq!(PathStyle::detect(r"\\srv\share"), PathStyle::Windows);
        assert_eq!(PathStyle::detect("/x"), PathStyle::Posix);
        assert!(PathRewriteMap::default().is_empty());
        let mut deduped = PathRewriteMap::single(r"C:\A", "/x");
        deduped.push_pair(r"c:/a/", "/y");
        assert_eq!(deduped.pairs.len(), 1);
    }
}
