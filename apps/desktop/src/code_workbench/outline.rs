//! Lightweight Document Symbol / Outline extractor for code files and Markdown
//! headings. Powers `Cmd/Ctrl+Shift+O` and the Markdown TOC drawer.

use regex::Regex;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocumentSymbolKind {
    Function,
    Type,
    Interface,
    Enum,
    Module,
    Constant,
    Heading,
    Property,
}

impl DocumentSymbolKind {
    pub fn badge(self) -> &'static str {
        match self {
            Self::Function => "fn",
            Self::Type => "ty",
            Self::Interface => "if",
            Self::Enum => "en",
            Self::Module => "mod",
            Self::Constant => "val",
            Self::Heading => "H",
            Self::Property => "key",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentSymbol {
    pub name: String,
    pub kind: DocumentSymbolKind,
    /// 1-based line number.
    pub line: usize,
    pub depth: usize,
}

pub fn extract_document_symbols(content: &str, language: Option<&str>) -> Vec<DocumentSymbol> {
    let lang = language
        .map(str::trim)
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();

    if matches!(lang.as_str(), "markdown" | "md") {
        return extract_markdown_headings(content);
    }

    let patterns: Vec<(DocumentSymbolKind, Regex)> = match lang.as_str() {
        "rust" => compile_patterns(&[
            (
                DocumentSymbolKind::Function,
                r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?(?:unsafe\s+)?(?:const\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)",
            ),
            (
                DocumentSymbolKind::Type,
                r"^\s*(?:pub(?:\([^)]*\))?\s+)?struct\s+([A-Za-z_][A-Za-z0-9_]*)",
            ),
            (
                DocumentSymbolKind::Enum,
                r"^\s*(?:pub(?:\([^)]*\))?\s+)?enum\s+([A-Za-z_][A-Za-z0-9_]*)",
            ),
            (
                DocumentSymbolKind::Interface,
                r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:unsafe\s+)?trait\s+([A-Za-z_][A-Za-z0-9_]*)",
            ),
            (
                DocumentSymbolKind::Type,
                r"^\s*impl(?:<[^>]*>)?\s+([A-Za-z_][A-Za-z0-9_:<>\s]+?)\s*\{",
            ),
            (
                DocumentSymbolKind::Module,
                r"^\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+([A-Za-z_][A-Za-z0-9_]*)",
            ),
            (
                DocumentSymbolKind::Constant,
                r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:const|static)\s+([A-Za-z_][A-Za-z0-9_]*)",
            ),
        ]),
        "typescript" | "tsx" | "javascript" | "jsx" => compile_patterns(&[
            (
                DocumentSymbolKind::Function,
                r"^\s*(?:export\s+)?(?:default\s+)?(?:async\s+)?function\s+([A-Za-z_$][A-Za-z0-9_$]*)",
            ),
            (
                DocumentSymbolKind::Type,
                r"^\s*(?:export\s+)?(?:default\s+)?(?:abstract\s+)?class\s+([A-Za-z_$][A-Za-z0-9_$]*)",
            ),
            (
                DocumentSymbolKind::Interface,
                r"^\s*(?:export\s+)?interface\s+([A-Za-z_$][A-Za-z0-9_$]*)",
            ),
            (
                DocumentSymbolKind::Type,
                r"^\s*(?:export\s+)?type\s+([A-Za-z_$][A-Za-z0-9_$]*)",
            ),
            (
                DocumentSymbolKind::Enum,
                r"^\s*(?:export\s+)?(?:const\s+)?enum\s+([A-Za-z_$][A-Za-z0-9_$]*)",
            ),
            (
                DocumentSymbolKind::Constant,
                r"^\s*(?:export\s+)?const\s+([A-Za-z_$][A-Za-z0-9_$]*)\s*=\s*(?:async\s+)?\(",
            ),
        ]),
        "python" => compile_patterns(&[
            (
                DocumentSymbolKind::Type,
                r"^\s*class\s+([A-Za-z_][A-Za-z0-9_]*)",
            ),
            (
                DocumentSymbolKind::Function,
                r"^\s*(?:async\s+)?def\s+([A-Za-z_][A-Za-z0-9_]*)",
            ),
        ]),
        "go" => compile_patterns(&[
            (
                DocumentSymbolKind::Function,
                r"^func\s+(?:\([^)]*\)\s+)?([A-Za-z_][A-Za-z0-9_]*)",
            ),
            (
                DocumentSymbolKind::Type,
                r"^type\s+([A-Za-z_][A-Za-z0-9_]*)\s+struct\b",
            ),
            (
                DocumentSymbolKind::Interface,
                r"^type\s+([A-Za-z_][A-Za-z0-9_]*)\s+interface\b",
            ),
            (
                DocumentSymbolKind::Type,
                r"^type\s+([A-Za-z_][A-Za-z0-9_]*)",
            ),
        ]),
        "json" => compile_patterns(&[(
            DocumentSymbolKind::Property,
            r#"^\s{0,4}"([^"]+)"\s*:\s*[\{\[]"#,
        )]),
        "toml" => compile_patterns(&[(DocumentSymbolKind::Module, r"^\s*\[+([^\]]+)\]+")]),
        "yaml" => compile_patterns(&[(
            DocumentSymbolKind::Property,
            r"^([A-Za-z0-9_.-]+):\s*(?:#.*)?$",
        )]),
        "css" | "scss" => compile_patterns(&[(
            DocumentSymbolKind::Type,
            r"^([.#@][A-Za-z0-9_\-\s,>+~:()]+?)\s*\{",
        )]),
        _ => compile_patterns(&[
            (
                DocumentSymbolKind::Type,
                r"^\s*(?:public\s+|private\s+|protected\s+|export\s+|pub\s+)?(?:class|struct|record|interface|trait|enum)\s+([A-Za-z_][A-Za-z0-9_]*)",
            ),
            (
                DocumentSymbolKind::Function,
                r"^\s*(?:public\s+|private\s+|protected\s+|export\s+|pub\s+)?(?:static\s+|async\s+)?(?:fn|func|function|def|fun|sub)\s+([A-Za-z_][A-Za-z0-9_]*)",
            ),
        ]),
    };

    let mut symbols = Vec::new();
    for (idx, line) in content.lines().enumerate() {
        if symbols.len() >= 1000 {
            break;
        }
        let indent_spaces = line
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .map(|c| if c == '\t' { 4 } else { 1 })
            .sum::<usize>();
        let depth = (indent_spaces / 4).min(4);
        for (kind, regex) in &patterns {
            if let Some(caps) = regex.captures(line)
                && let Some(matched) = caps.get(1)
            {
                let name = matched.as_str().trim();
                if !name.is_empty() {
                    symbols.push(DocumentSymbol {
                        name: name.to_string(),
                        kind: *kind,
                        line: idx + 1,
                        depth,
                    });
                    break;
                }
            }
        }
    }
    symbols
}

pub fn extract_markdown_headings(content: &str) -> Vec<DocumentSymbol> {
    let mut headings = Vec::new();
    let mut in_fence = false;
    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let hashes = trimmed.bytes().take_while(|b| *b == b'#').count();
        if (1..=6).contains(&hashes) {
            let rest = trimmed[hashes..].trim();
            let title = rest.trim_end_matches('#').trim();
            if !title.is_empty() {
                headings.push(DocumentSymbol {
                    name: title.to_string(),
                    kind: DocumentSymbolKind::Heading,
                    line: idx + 1,
                    depth: hashes - 1,
                });
            }
        }
    }
    headings
}

fn compile_patterns(specs: &[(DocumentSymbolKind, &str)]) -> Vec<(DocumentSymbolKind, Regex)> {
    specs
        .iter()
        .filter_map(|(kind, pat)| Regex::new(pat).ok().map(|re| (*kind, re)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_rust_and_markdown_symbols() {
        let rs = "pub struct Foo {}\nimpl Foo {\n    pub async fn bar() {}\n}\n";
        let syms = extract_document_symbols(rs, Some("rust"));
        assert!(syms.iter().any(|s| s.name == "Foo" && s.line == 1));
        assert!(syms.iter().any(|s| s.name == "bar" && s.line == 3));

        let md = "# Title\n```md\n# Not a heading\n```\n## Section\n";
        let headings = extract_markdown_headings(md);
        assert_eq!(headings.len(), 2);
        assert_eq!(headings[0].name, "Title");
        assert_eq!(headings[1].name, "Section");
        assert_eq!(headings[1].depth, 1);
    }
}
