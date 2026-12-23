//! Lightweight live diagnostics for open code editors:
//! - instant structural checks (Git conflict markers, JSON syntax, broken Markdown links)
//! - compiler / linter output ingestion (Rust/Cargo, TypeScript, ESLint, Go, GCC/Clang)
//! - conversion into `gpui_base::input::Diagnostic` for squiggly underlines & hover popovers
//! - one-click structured "Fix with Agent" prompt formatting.

use std::collections::BTreeMap;
use std::path::Path;

use gpui::SharedString;
use gpui_base::input::{Diagnostic, DiagnosticSeverity, Position};

/// One diagnostic attached to a workspace file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct EditorDiagnostic {
    /// 1-based start line.
    pub(super) line: u32,
    /// 1-based UTF-16 start column.
    pub(super) column: u32,
    /// 1-based end line.
    pub(super) end_line: u32,
    /// 1-based UTF-16 end column (exclusive when > column).
    pub(super) end_column: u32,
    pub(super) severity: DiagnosticSeverity,
    pub(super) source: SharedString,
    pub(super) code: Option<SharedString>,
    pub(super) message: SharedString,
}

impl EditorDiagnostic {
    pub(super) fn to_gpui_diagnostic(&self, content: &str) -> Diagnostic {
        let lines: Vec<&str> = content.split('\n').collect();
        let line_count = lines.len().max(1);
        let start_line_ix = self.line.saturating_sub(1).min((line_count - 1) as u32);
        let end_line_ix = self
            .end_line
            .max(self.line)
            .saturating_sub(1)
            .min((line_count - 1) as u32);

        let line_utf16_len = |line_ix: u32| -> u32 {
            lines
                .get(line_ix as usize)
                .map(|line| {
                    line.strip_suffix('\r')
                        .unwrap_or(line)
                        .encode_utf16()
                        .count() as u32
                })
                .unwrap_or(0)
        };

        let start_max = line_utf16_len(start_line_ix);
        let start_col = self.column.saturating_sub(1).min(start_max);
        let end_max = line_utf16_len(end_line_ix);
        let raw_end_col = self.end_column.saturating_sub(1).min(end_max);
        let end_col = if end_line_ix == start_line_ix && raw_end_col <= start_col {
            // Ensure a visible squiggly span of at least one character when possible.
            (start_col + 1).min(end_max)
        } else {
            raw_end_col
        };

        let mut diag = Diagnostic::new(
            Position::new(start_line_ix, start_col)..Position::new(end_line_ix, end_col),
            self.message.clone(),
        )
        .with_severity(self.severity)
        .with_source(self.source.clone());
        if let Some(code) = self.code.clone() {
            diag = diag.with_code(code);
        }
        diag
    }
}

/// Compute fast, zero-subprocess structural diagnostics for an open file buffer.
pub(super) fn compute_local_file_diagnostics(
    path: &str,
    content: &str,
    workspace_path_exists: Option<&dyn Fn(&str) -> bool>,
) -> Vec<EditorDiagnostic> {
    let mut diagnostics = Vec::new();

    // 1. Unresolved Git merge conflict markers in any text file.
    for (idx, raw_line) in content.split('\n').enumerate() {
        let trimmed = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let is_marker = (trimmed.starts_with("<<<<<<< ")
            || trimmed == "<<<<<<<"
            || trimmed == "======="
            || trimmed.starts_with(">>>>>>> ")
            || trimmed == ">>>>>>>")
            && !trimmed.starts_with("========");
        if is_marker {
            let line_no = (idx + 1) as u32;
            let len = trimmed.encode_utf16().count() as u32;
            diagnostics.push(EditorDiagnostic {
                line: line_no,
                column: 1,
                end_line: line_no,
                end_column: len.saturating_add(1),
                severity: DiagnosticSeverity::Error,
                source: SharedString::new_static("git"),
                code: Some(SharedString::new_static("conflict-marker")),
                message: SharedString::new_static("Unresolved Git merge conflict marker"),
            });
            if diagnostics.len() >= 32 {
                break;
            }
        }
    }

    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);

    // 2. Strict JSON syntax validation (skip .jsonc / .json5 which allow comments).
    if matches!(ext.as_deref(), Some("json" | "webmanifest"))
        && !content.trim().is_empty()
        && let Err(err) = serde_json::from_str::<serde_json::Value>(content)
    {
        let line = err.line().max(1) as u32;
        let col = err.column().max(1) as u32;
        diagnostics.push(EditorDiagnostic {
            line,
            column: col,
            end_line: line,
            end_column: col.saturating_add(1),
            severity: DiagnosticSeverity::Error,
            source: SharedString::new_static("json"),
            code: None,
            message: SharedString::from(err.to_string()),
        });
    }

    // 3. Broken workspace-relative links/images in Markdown files.
    if matches!(ext.as_deref(), Some("md" | "markdown" | "mdx"))
        && let Some(exists) = workspace_path_exists
    {
        let base_dir = vibex_ui::markdown::base_path_for_file(path);
        let mut checked = std::collections::BTreeSet::new();
        for resource in vibex_ui::markdown::resources(content) {
            if !checked.insert(resource.url.clone()) {
                continue;
            }
            let Some(resolved) =
                vibex_ui::markdown::resolve_workspace_path(&base_dir, &resource.url)
            else {
                continue;
            };
            if exists(&resolved) {
                continue;
            }
            // Locate the first occurrence line of the destination URL for accurate underlining.
            if let Some((line, col, end_col)) = find_token_line_col(content, &resource.url) {
                let kind = if resource.image { "image" } else { "link" };
                diagnostics.push(EditorDiagnostic {
                    line,
                    column: col,
                    end_line: line,
                    end_column: end_col,
                    severity: DiagnosticSeverity::Warning,
                    source: SharedString::new_static("markdown"),
                    code: Some(SharedString::new_static("broken-path")),
                    message: SharedString::from(format!(
                        "Broken workspace {kind} target: `{resolved}`"
                    )),
                });
                if diagnostics.len() >= 64 {
                    break;
                }
            }
        }
    }

    diagnostics
}

fn find_token_line_col(content: &str, needle: &str) -> Option<(u32, u32, u32)> {
    if needle.is_empty() {
        return None;
    }
    for (idx, raw_line) in content.split('\n').enumerate() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if let Some(byte_pos) = line.find(needle) {
            let col = line[..byte_pos].encode_utf16().count() as u32 + 1;
            let len = needle.encode_utf16().count() as u32;
            return Some(((idx + 1) as u32, col, col + len.max(1)));
        }
    }
    None
}

/// Parse standard compiler & linter diagnostics (Rust/Cargo, TypeScript,
/// Go/GCC/Clang/ESLint) from command output into per-file diagnostic lists.
pub(super) fn parse_command_diagnostics(
    output: &str,
    workspace_root: Option<&Path>,
) -> BTreeMap<String, Vec<EditorDiagnostic>> {
    let mut by_file: BTreeMap<String, Vec<EditorDiagnostic>> = BTreeMap::new();
    let lines: Vec<&str> = output.lines().collect();
    let mut pending_rust: Option<(DiagnosticSeverity, Option<String>, String)> = None;

    for raw in lines {
        let line = strip_ansi_codes(raw);
        let trimmed = line.trim();

        // Rust/Cargo diagnostic header: `error[E0308]: mismatched types` or `warning: ...`
        if let Some((sev, code, msg)) = parse_rust_header(trimmed) {
            pending_rust = Some((sev, code, msg));
            continue;
        }
        // Rust/Cargo location line: `--> apps/desktop/src/lib.rs:42:13`
        if let Some(loc) = trimmed.strip_prefix("--> ")
            && let Some((sev, code, msg)) = pending_rust.take()
            && let Some((path, ln, col)) = parse_path_line_col(loc.trim(), workspace_root)
        {
            push_unique_diagnostic(
                &mut by_file,
                path,
                EditorDiagnostic {
                    line: ln,
                    column: col,
                    end_line: ln,
                    end_column: col.saturating_add(1),
                    severity: sev,
                    source: SharedString::new_static("rustc"),
                    code: code.map(SharedString::from),
                    message: SharedString::from(msg),
                },
            );
            continue;
        }

        // TypeScript parens form: `src/app.ts(12,5): error TS2322: Type ...`
        if let Some((path, diag)) = parse_tsc_parens_line(trimmed, workspace_root) {
            push_unique_diagnostic(&mut by_file, path, diag);
            continue;
        }

        // TypeScript dash form: `src/app.ts:12:5 - error TS2322: Type ...`
        if let Some((path, diag)) = parse_tsc_dash_line(trimmed, workspace_root) {
            push_unique_diagnostic(&mut by_file, path, diag);
            continue;
        }

        // Generic `path:line:col: error|warning: message` (GCC, Clang, Go, ESLint, etc.)
        if let Some((path, diag)) = parse_colon_diagnostic_line(trimmed, workspace_root) {
            push_unique_diagnostic(&mut by_file, path, diag);
        }
    }

    by_file
}

fn push_unique_diagnostic(
    by_file: &mut BTreeMap<String, Vec<EditorDiagnostic>>,
    path: String,
    diag: EditorDiagnostic,
) {
    let entry = by_file.entry(path).or_default();
    if entry.len() < 128 && !entry.contains(&diag) {
        entry.push(diag);
    }
}

fn strip_ansi_codes(input: &str) -> String {
    if !input.contains('\x1b') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for next in chars.by_ref() {
                if ('@'..='~').contains(&next) {
                    break;
                }
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn parse_rust_header(trimmed: &str) -> Option<(DiagnosticSeverity, Option<String>, String)> {
    let (severity, rest) = if let Some(rest) = trimmed.strip_prefix("error") {
        (DiagnosticSeverity::Error, rest)
    } else {
        let rest = trimmed.strip_prefix("warning")?;
        (DiagnosticSeverity::Warning, rest)
    };
    if let Some(rest) = rest.strip_prefix('[') {
        let (code, tail) = rest.split_once("]: ")?;
        let msg = tail.trim();
        if msg.is_empty() {
            return None;
        }
        return Some((severity, Some(code.to_string()), msg.to_string()));
    }
    if let Some(tail) = rest.strip_prefix(": ") {
        let msg = tail.trim();
        if msg.is_empty()
            || msg.starts_with("aborting due to")
            || msg.starts_with("could not compile")
        {
            return None;
        }
        return Some((severity, None, msg.to_string()));
    }
    None
}

fn parse_tsc_parens_line(
    trimmed: &str,
    workspace_root: Option<&Path>,
) -> Option<(String, EditorDiagnostic)> {
    let open = trimmed.find('(')?;
    let close = trimmed[open + 1..].find("): ")? + open + 1;
    let raw_path = trimmed[..open].trim();
    let coords = &trimmed[open + 1..close];
    let (ln_str, col_str) = coords.split_once(',')?;
    let line = ln_str.trim().parse::<u32>().ok()?;
    let col = col_str.trim().parse::<u32>().ok()?;
    let rest = trimmed[close + 3..].trim();
    let (severity, code, msg) = parse_ts_message(rest)?;
    let path = normalize_diagnostic_path(raw_path, workspace_root)?;
    Some((
        path,
        EditorDiagnostic {
            line: line.max(1),
            column: col.max(1),
            end_line: line.max(1),
            end_column: col.max(1).saturating_add(1),
            severity,
            source: SharedString::new_static("tsc"),
            code: code.map(SharedString::from),
            message: SharedString::from(msg),
        },
    ))
}

fn parse_tsc_dash_line(
    trimmed: &str,
    workspace_root: Option<&Path>,
) -> Option<(String, EditorDiagnostic)> {
    let (loc, rest) = trimmed.split_once(" - ")?;
    let (path, line, col) = parse_path_line_col(loc.trim(), workspace_root)?;
    let (severity, code, msg) = parse_ts_message(rest.trim())?;
    Some((
        path,
        EditorDiagnostic {
            line,
            column: col,
            end_line: line,
            end_column: col.saturating_add(1),
            severity,
            source: SharedString::new_static("tsc"),
            code: code.map(SharedString::from),
            message: SharedString::from(msg),
        },
    ))
}

fn parse_ts_message(rest: &str) -> Option<(DiagnosticSeverity, Option<String>, String)> {
    let (severity, tail) = if let Some(t) = rest.strip_prefix("error ") {
        (DiagnosticSeverity::Error, t)
    } else {
        let t = rest.strip_prefix("warning ")?;
        (DiagnosticSeverity::Warning, t)
    };
    let (code, msg) = tail.split_once(": ")?;
    let code = code.trim();
    let msg = msg.trim();
    if msg.is_empty() {
        return None;
    }
    Some((
        severity,
        (!code.is_empty()).then(|| code.to_string()),
        msg.to_string(),
    ))
}

fn parse_colon_diagnostic_line(
    trimmed: &str,
    workspace_root: Option<&Path>,
) -> Option<(String, EditorDiagnostic)> {
    let (loc, severity, msg) = if let Some((loc, msg)) = trimmed.split_once(": error: ") {
        (loc, DiagnosticSeverity::Error, msg)
    } else if let Some((loc, msg)) = trimmed.split_once(": warning: ") {
        (loc, DiagnosticSeverity::Warning, msg)
    } else {
        return None;
    };
    let (path, line, col) = parse_path_line_col(loc.trim(), workspace_root)?;
    let msg = msg.trim();
    if msg.is_empty() {
        return None;
    }
    Some((
        path,
        EditorDiagnostic {
            line,
            column: col,
            end_line: line,
            end_column: col.saturating_add(1),
            severity,
            source: SharedString::new_static("diagnostics"),
            code: None,
            message: SharedString::from(msg.to_string()),
        },
    ))
}

fn parse_path_line_col(loc: &str, workspace_root: Option<&Path>) -> Option<(String, u32, u32)> {
    let mut parts = loc.rsplitn(3, ':');
    let col_str = parts.next()?;
    let line_str = parts.next()?;
    let raw_path = parts.next()?;
    let col = col_str.trim().parse::<u32>().ok()?;
    let line = line_str.trim().parse::<u32>().ok()?;
    let path = normalize_diagnostic_path(raw_path.trim(), workspace_root)?;
    Some((path, line.max(1), col.max(1)))
}

fn normalize_diagnostic_path(raw: &str, workspace_root: Option<&Path>) -> Option<String> {
    if raw.is_empty() || raw.contains(' ') {
        return None;
    }
    let normalized = raw.replace('\\', "/");
    if let Some(root) = workspace_root {
        let candidate = Path::new(raw);
        if candidate.is_absolute() {
            let rel = candidate.strip_prefix(root).ok()?;
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            return (!rel_str.is_empty()).then_some(rel_str);
        }
    }
    let trimmed = normalized.trim_start_matches("./");
    if trimmed.is_empty() || trimmed.starts_with('/') || trimmed.starts_with("..") {
        return None;
    }
    // Require a file-like path with an extension or directory separator.
    if !trimmed.contains('.') && !trimmed.contains('/') {
        return None;
    }
    Some(trimmed.to_string())
}

/// Format one or more file diagnostics into a concise, actionable Agent fix
/// prompt with `@path#L...` references and line excerpts.
pub(super) fn format_fix_diagnostics_prompt(
    path: &str,
    language: &str,
    content: &str,
    items: &[EditorDiagnostic],
) -> String {
    if items.is_empty() {
        return String::new();
    }
    let lines: Vec<&str> = content.split('\n').collect();
    let lang = if language == "text" { "" } else { language };
    let mut out = format!("Please fix the following diagnostics in `@{path}`:\n");
    for (idx, item) in items.iter().take(12).enumerate() {
        let sev = match item.severity {
            DiagnosticSeverity::Error => "error",
            DiagnosticSeverity::Warning => "warning",
            DiagnosticSeverity::Info => "info",
            DiagnosticSeverity::Hint => "hint",
        };
        let code = item
            .code
            .as_ref()
            .map(|c| format!("[{c}]"))
            .unwrap_or_default();
        out.push_str(&format!(
            "\n{}. @{path}#L{} ({sev}{code}): {}\n",
            idx + 1,
            item.line,
            item.message
        ));
        let line_ix = item.line.saturating_sub(1) as usize;
        if let Some(src_line) = lines.get(line_ix) {
            let trimmed = src_line.strip_suffix('\r').unwrap_or(src_line);
            if !trimmed.trim().is_empty() {
                out.push_str(&format!("```{lang}\n{trimmed}\n```\n"));
            }
        }
    }
    out.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_conflict_markers_json_errors_and_broken_markdown_links() {
        let conflicted = "fn a() {\n<<<<<<< HEAD\n1\n=======\n2\n>>>>>>> feat\n}\n";
        let conflict_diags = compute_local_file_diagnostics("src/lib.rs", conflicted, None);
        assert_eq!(conflict_diags.len(), 3);
        assert_eq!(conflict_diags[0].line, 2);
        assert_eq!(conflict_diags[0].severity, DiagnosticSeverity::Error);

        let bad_json = "{\n  \"a\": 1,\n}\n";
        let json_diags = compute_local_file_diagnostics("config.json", bad_json, None);
        assert_eq!(json_diags.len(), 1);
        assert_eq!(json_diags[0].source.as_ref(), "json");
        assert_eq!(json_diags[0].severity, DiagnosticSeverity::Error);

        let md = "See [missing](docs/nope.md) and ![ok](assets/a.png)\n";
        let exists = |p: &str| p == "assets/a.png";
        let md_diags = compute_local_file_diagnostics("README.md", md, Some(&exists));
        assert_eq!(md_diags.len(), 1);
        assert_eq!(md_diags[0].severity, DiagnosticSeverity::Warning);
        assert!(md_diags[0].message.contains("docs/nope.md"));
    }

    #[test]
    fn parses_rust_typescript_and_generic_command_diagnostics() {
        let output = concat!(
            "\x1b[1;31merror[E0308]\x1b[0m: mismatched types\n",
            "  --> apps/desktop/src/lib.rs:42:13\n",
            "src/view.ts(10,5): error TS2322: Type 'string' is not assignable to type 'number'.\n",
            "src/util.go:7:2: warning: unused variable x\n",
        );
        let parsed = parse_command_diagnostics(output, None);
        assert_eq!(parsed["apps/desktop/src/lib.rs"].len(), 1);
        assert_eq!(parsed["apps/desktop/src/lib.rs"][0].line, 42);
        assert_eq!(
            parsed["apps/desktop/src/lib.rs"][0].code.as_deref(),
            Some("E0308")
        );
        assert_eq!(parsed["src/view.ts"][0].line, 10);
        assert_eq!(parsed["src/view.ts"][0].code.as_deref(), Some("TS2322"));
        assert_eq!(
            parsed["src/util.go"][0].severity,
            DiagnosticSeverity::Warning
        );
    }

    #[test]
    fn formats_fix_diagnostics_prompt_with_anchors_and_code() {
        let items = vec![EditorDiagnostic {
            line: 2,
            column: 5,
            end_line: 2,
            end_column: 10,
            severity: DiagnosticSeverity::Error,
            source: SharedString::new_static("rustc"),
            code: Some(SharedString::new_static("E0308")),
            message: SharedString::new_static("mismatched types"),
        }];
        let prompt =
            format_fix_diagnostics_prompt("src/lib.rs", "rust", "fn a() {\n    bad()\n}", &items);
        assert!(prompt.contains("@src/lib.rs#L2 (error[E0308]): mismatched types"));
        assert!(prompt.contains("```rust\n    bad()\n```"));
    }
}
