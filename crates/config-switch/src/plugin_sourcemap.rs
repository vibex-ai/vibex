//! Zero-dependency SourceMap v3 decoder and QuickJS error / stack-frame remapper.
//!
//! Resolves original TypeScript / TSX file, line, column, and symbol locations
//! from either a sidecar `<entry>.map` file in the plugin directory or an inline
//! `//# sourceMappingURL=data:application/json;base64,...` trailer inside the
//! compiled `ui/bundle.js` bundle.

use std::fs;
use std::io::Read as _;
use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use serde::Deserialize;

/// Maximum SourceMap file size accepted for diagnostic remapping (4 MiB).
pub const MAX_PLUGIN_SOURCEMAP_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedSourceLocation {
    pub source: String,
    /// 1-based original line number.
    pub line: u32,
    /// 1-based original column number.
    pub column: u32,
    pub name: Option<String>,
}

#[derive(Debug, Clone, Copy)]
struct MappingSegment {
    gen_col: u32,
    source_idx: u32,
    orig_line: u32,
    orig_col: u32,
    name_idx: Option<u32>,
}

/// Parsed SourceMap v3 lookup table.
#[derive(Debug, Clone)]
pub struct PluginSourceMap {
    sources: Vec<String>,
    names: Vec<String>,
    /// 0-indexed generated line -> sorted segments by 0-indexed `gen_col`.
    lines: Vec<Vec<MappingSegment>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawSourceMapV3 {
    version: u8,
    #[serde(default)]
    source_root: Option<String>,
    #[serde(default)]
    sources: Vec<Option<String>>,
    #[serde(default)]
    names: Vec<String>,
    mappings: String,
}

impl PluginSourceMap {
    /// Parses a SourceMap v3 JSON document.
    pub fn parse_json(raw_json: &str) -> Result<Self, String> {
        if raw_json.len() > MAX_PLUGIN_SOURCEMAP_BYTES {
            return Err("sourcemap exceeds maximum byte limit".to_owned());
        }
        let raw: RawSourceMapV3 = serde_json::from_str(raw_json)
            .map_err(|err| format!("invalid SourceMap JSON: {err}"))?;
        if raw.version != 3 {
            return Err(format!("unsupported SourceMap version {}", raw.version));
        }

        let root_prefix = raw
            .source_root
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.trim_end_matches('/').to_owned());

        let sources: Vec<String> = raw
            .sources
            .into_iter()
            .map(|opt| {
                let path = opt.unwrap_or_else(|| "<unknown>".to_owned());
                let combined = match &root_prefix {
                    Some(prefix) if !path.starts_with('/') && !path.contains("://") => {
                        format!("{prefix}/{path}")
                    }
                    _ => path,
                };
                normalize_display_source_path(&combined)
            })
            .collect();

        let lines = decode_vlq_mappings(&raw.mappings, sources.len(), raw.names.len())?;
        Ok(Self {
            sources,
            names: raw.names,
            lines,
        })
    }

    /// Attempts to load a SourceMap for `entry_rel_path` from a sidecar
    /// `<entry_rel_path>.map` inside `install_dir`, falling back to an inline
    /// `data:application/json;base64,...` `sourceMappingURL` in `bundle_source`.
    pub fn load_for_entry(
        install_dir: Option<&Path>,
        entry_rel_path: &str,
        bundle_source: Option<&str>,
    ) -> Option<Self> {
        if let Some(dir) = install_dir {
            let map_rel = format!("{}.map", entry_rel_path.trim());
            if vibex_core::is_safe_plugin_relative_path(&map_rel)
                && let Some(raw_map) = read_regular_utf8_no_symlink(dir, &map_rel)
                && let Ok(parsed) = Self::parse_json(&raw_map)
            {
                return Some(parsed);
            }
        }
        if let Some(src) = bundle_source
            && let Some(inline_json) = extract_inline_sourcemap_json(src)
            && let Ok(parsed) = Self::parse_json(&inline_json)
        {
            return Some(parsed);
        }
        None
    }

    /// Resolves a 1-based `(generated_line, generated_column)` pair into its
    /// original TypeScript/TSX source location.
    pub fn lookup(
        &self,
        generated_line_1: u32,
        generated_column_1: u32,
    ) -> Option<ResolvedSourceLocation> {
        let line_idx = generated_line_1.checked_sub(1)? as usize;
        let segments = self.lines.get(line_idx)?;
        if segments.is_empty() {
            return None;
        }
        let target_col = generated_column_1.saturating_sub(1);
        let seg = match segments.binary_search_by_key(&target_col, |s| s.gen_col) {
            Ok(mut idx) => {
                while idx > 0 && segments[idx - 1].gen_col == target_col {
                    idx -= 1;
                }
                &segments[idx]
            }
            Err(0) => &segments[0],
            Err(insert_idx) => &segments[insert_idx - 1],
        };
        let source = self.sources.get(seg.source_idx as usize)?.clone();
        let name = seg
            .name_idx
            .and_then(|idx| self.names.get(idx as usize).cloned())
            .filter(|s| !s.is_empty());
        Some(ResolvedSourceLocation {
            source,
            line: seg.orig_line.saturating_add(1),
            column: seg.orig_col.saturating_add(1),
            name,
        })
    }

    /// Rewrites QuickJS / `nsh-engine` error messages and stack frames that
    /// reference `entry_rel_path` (or its basename / `<input>` / `bundle.js`)
    /// with resolved original `.ts` / `.tsx` source coordinates.
    pub fn remap_error_text(&self, entry_rel_path: &str, error_text: &str) -> String {
        let trimmed_entry = entry_rel_path.trim();
        let basename = trimmed_entry.rsplit('/').next().unwrap_or(trimmed_entry);
        let mut candidate_names = vec![trimmed_entry, basename, "bundle.js", "<input>", "<eval>"];
        candidate_names.retain(|s| !s.is_empty());
        candidate_names.dedup();

        let mut out = String::with_capacity(error_text.len() + 64);
        for (idx, line) in error_text.split('\n').enumerate() {
            if idx > 0 {
                out.push('\n');
            }
            out.push_str(&remap_single_line(self, &candidate_names, line));
        }
        out
    }
}

/// Convenience helper that loads any available sidecar or inline SourceMap for
/// `entry_rel_path` and remaps `error_text`. Returns `error_text` unchanged when
/// no SourceMap is present.
pub fn remap_plugin_error_with_sourcemap(
    install_dir: Option<&Path>,
    entry_rel_path: &str,
    bundle_source: Option<&str>,
    error_text: &str,
) -> String {
    match PluginSourceMap::load_for_entry(install_dir, entry_rel_path, bundle_source) {
        Some(sm) => sm.remap_error_text(entry_rel_path, error_text),
        None => error_text.to_owned(),
    }
}

fn remap_single_line(sm: &PluginSourceMap, candidates: &[&str], line: &str) -> String {
    for &name in candidates {
        let needle = format!("{name}:");
        if let Some(pos) = line.find(&needle) {
            // Ensure `name` is not just the suffix of a totally different path
            // unless preceded by `/`, `(`, whitespace, `@`, or start of line.
            if pos > 0 {
                let prev = line.as_bytes()[pos - 1];
                if prev.is_ascii_alphanumeric() || prev == b'_' || prev == b'-' {
                    continue;
                }
            }
            let after_colon = pos + needle.len();
            let rest = &line[after_colon..];
            let (line_digits, after_line) = split_leading_digits(rest);
            if line_digits.is_empty() {
                continue;
            }
            let Ok(gen_line) = line_digits.parse::<u32>() else {
                continue;
            };
            let (gen_col, consumed_end) =
                if let Some(after_second_colon) = after_line.strip_prefix(':') {
                    let (col_digits, _) = split_leading_digits(after_second_colon);
                    if let Ok(col) = col_digits.parse::<u32>() {
                        (col, after_colon + line_digits.len() + 1 + col_digits.len())
                    } else {
                        (1, after_colon + line_digits.len())
                    }
                } else {
                    (1, after_colon + line_digits.len())
                };

            if let Some(loc) = sm.lookup(gen_line, gen_col) {
                let replacement = match &loc.name {
                    Some(sym) => format!("{}:{}:{} [{}]", loc.source, loc.line, loc.column, sym),
                    None => format!("{}:{}:{}", loc.source, loc.line, loc.column),
                };
                let mut rebuilt = String::with_capacity(line.len() + replacement.len());
                rebuilt.push_str(&line[..pos]);
                rebuilt.push_str(&replacement);
                rebuilt.push_str(&line[consumed_end..]);
                return rebuilt;
            }
        }
    }
    line.to_owned()
}

fn split_leading_digits(input: &str) -> (&str, &str) {
    let end = input.bytes().take_while(|b| b.is_ascii_digit()).count();
    (&input[..end], &input[end..])
}

fn normalize_display_source_path(raw: &str) -> String {
    let normalized = raw.trim().replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for seg in normalized.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        raw.trim().to_owned()
    } else {
        parts.join("/")
    }
}

fn extract_inline_sourcemap_json(bundle_source: &str) -> Option<String> {
    for line in bundle_source.lines().rev().take(16) {
        let trimmed = line.trim();
        let rest = trimmed
            .strip_prefix("//# sourceMappingURL=")
            .or_else(|| trimmed.strip_prefix("//@ sourceMappingURL="))?;
        let rest = rest.trim();
        if let Some(after_data) = rest.strip_prefix("data:")
            && let Some((_, b64)) = after_data.split_once(";base64,")
        {
            let clean_b64 = b64.trim_end_matches("*/").trim();
            if clean_b64.len() > MAX_PLUGIN_SOURCEMAP_BYTES * 4 / 3 + 16 {
                return None;
            }
            let bytes = BASE64_STANDARD.decode(clean_b64).ok()?;
            if bytes.len() > MAX_PLUGIN_SOURCEMAP_BYTES {
                return None;
            }
            return String::from_utf8(bytes).ok();
        }
    }
    None
}

fn read_regular_utf8_no_symlink(root: &Path, rel: &str) -> Option<String> {
    let canonical_root = fs::canonicalize(root).ok()?;
    let mut cursor = canonical_root;
    for seg in rel.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return None;
        }
        cursor.push(seg);
        let meta = fs::symlink_metadata(&cursor).ok()?;
        if meta.file_type().is_symlink() {
            return None;
        }
    }
    let file = fs::File::open(&cursor).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_PLUGIN_SOURCEMAP_BYTES as u64 {
        return None;
    }
    let mut buf = Vec::with_capacity(meta.len() as usize);
    file.take((MAX_PLUGIN_SOURCEMAP_BYTES as u64) + 1)
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() > MAX_PLUGIN_SOURCEMAP_BYTES {
        return None;
    }
    String::from_utf8(buf).ok()
}

fn decode_base64_digit(byte: u8) -> Option<u32> {
    match byte {
        b'A'..=b'Z' => Some((byte - b'A') as u32),
        b'a'..=b'z' => Some((byte - b'a' + 26) as u32),
        b'0'..=b'9' => Some((byte - b'0' + 52) as u32),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

fn decode_next_vlq(bytes: &[u8], cursor: &mut usize) -> Result<i64, String> {
    let mut result: u64 = 0;
    let mut shift: u32 = 0;
    loop {
        let Some(&b) = bytes.get(*cursor) else {
            return Err("unexpected end of VLQ sequence".to_owned());
        };
        *cursor += 1;
        let digit = decode_base64_digit(b)
            .ok_or_else(|| format!("invalid Base64 VLQ character `{}`", b as char))?
            as u64;
        if shift > 45 {
            return Err("VLQ integer overflow".to_owned());
        }
        result |= (digit & 0x1F) << shift;
        if (digit & 0x20) == 0 {
            break;
        }
        shift += 5;
    }
    let is_neg = (result & 1) == 1;
    let magnitude = (result >> 1) as i64;
    Ok(if is_neg { -magnitude } else { magnitude })
}

fn checked_non_neg_i64_to_u32(val: i64, label: &str) -> Result<u32, String> {
    if val < 0 || val > u32::MAX as i64 {
        return Err(format!("SourceMap `{label}` index out of range: {val}"));
    }
    Ok(val as u32)
}

fn decode_vlq_mappings(
    mappings: &str,
    sources_len: usize,
    names_len: usize,
) -> Result<Vec<Vec<MappingSegment>>, String> {
    let mut lines: Vec<Vec<MappingSegment>> = Vec::new();
    let mut prev_source: i64 = 0;
    let mut prev_orig_line: i64 = 0;
    let mut prev_orig_col: i64 = 0;
    let mut prev_name: i64 = 0;

    for raw_line in mappings.split(';') {
        let mut line_segments: Vec<MappingSegment> = Vec::new();
        let mut prev_gen_col: i64 = 0;

        if !raw_line.is_empty() {
            for seg_str in raw_line.split(',') {
                if seg_str.is_empty() {
                    continue;
                }
                let bytes = seg_str.as_bytes();
                let mut cursor = 0usize;
                let mut fields = [0i64; 5];
                let mut count = 0usize;
                while cursor < bytes.len() {
                    if count >= 5 {
                        return Err("SourceMap segment has more than 5 VLQ fields".to_owned());
                    }
                    fields[count] = decode_next_vlq(bytes, &mut cursor)?;
                    count += 1;
                }

                prev_gen_col += fields[0];
                let gen_col = checked_non_neg_i64_to_u32(prev_gen_col, "generatedColumn")?;

                if count == 1 {
                    continue;
                }
                if count != 4 && count != 5 {
                    return Err(format!("invalid SourceMap segment field count {count}"));
                }

                prev_source += fields[1];
                prev_orig_line += fields[2];
                prev_orig_col += fields[3];

                let source_idx = checked_non_neg_i64_to_u32(prev_source, "sourceIndex")?;
                if source_idx as usize >= sources_len {
                    return Err(format!(
                        "SourceMap source index {source_idx} exceeds sources length {sources_len}"
                    ));
                }
                let orig_line = checked_non_neg_i64_to_u32(prev_orig_line, "originalLine")?;
                let orig_col = checked_non_neg_i64_to_u32(prev_orig_col, "originalColumn")?;

                let name_idx = if count == 5 {
                    prev_name += fields[4];
                    let idx = checked_non_neg_i64_to_u32(prev_name, "nameIndex")?;
                    if idx as usize >= names_len {
                        return Err(format!(
                            "SourceMap name index {idx} exceeds names length {names_len}"
                        ));
                    }
                    Some(idx)
                } else {
                    None
                };

                line_segments.push(MappingSegment {
                    gen_col,
                    source_idx,
                    orig_line,
                    orig_col,
                    name_idx,
                });
            }
            line_segments.sort_by_key(|s| s.gen_col);
        }
        lines.push(line_segments);
    }

    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn decodes_sourcemap_v3_and_remaps_quickjs_tsx_stack_frames() {
        // Segment `IAuBC`:
        // - gen_col = +4 ('I' -> 8 -> +4) => col 5 (1-based)
        // - source_idx = +0 ('A' -> 0) => src/Panel.tsx
        // - orig_line = +23 ('uB' -> 20 + (1<<4)=23? Let's verify exact VLQ:
        //   +23 => (23 << 1) = 46 = 0b101110 -> low 5 bits 14 + cont 32 = 46 ('u'), high bits 1 ('B')!
        //   So orig_line = 23 => line 24 (1-based)!
        // - orig_col = +1 ('C' -> 2 -> +1) => col 2 (1-based)!
        let map_json = json!({
            "version": 3,
            "sourceRoot": "",
            "sources": ["../src/Panel.tsx"],
            "names": ["handleSyncClick"],
            "mappings": ";IAuBCA"
        })
        .to_string();

        let sm = PluginSourceMap::parse_json(&map_json).expect("valid v3 map");
        let loc = sm.lookup(2, 6).expect("mapped location");
        assert_eq!(loc.source, "src/Panel.tsx");
        assert_eq!(loc.line, 24);
        assert_eq!(loc.column, 2);
        assert_eq!(loc.name.as_deref(), Some("handleSyncClick"));

        let stack = "TypeError: cannot read property 'id' of undefined\n    at onClick (ui/bundle.js:2:6)\n    at dispatch (ui/bundle.js:1:1)";
        let remapped = sm.remap_error_text("ui/bundle.js", stack);
        assert!(
            remapped.contains("src/Panel.tsx:24:2 [handleSyncClick]"),
            "unexpected remapped stack: {remapped}"
        );
    }

    #[test]
    fn loads_inline_base64_sourcemap_trailer() {
        let map_json = json!({
            "version": 3,
            "sources": ["src/index.ts"],
            "names": [],
            "mappings": "AAAA"
        })
        .to_string();
        let b64 = BASE64_STANDARD.encode(map_json.as_bytes());
        let bundle = format!(
            "console.log('hi');\n//# sourceMappingURL=data:application/json;charset=utf-8;base64,{b64}\n"
        );
        let remapped = remap_plugin_error_with_sourcemap(
            None,
            "ui/bundle.js",
            Some(&bundle),
            "ReferenceError: x is not defined at ui/bundle.js:1:1",
        );
        assert!(remapped.contains("src/index.ts:1:1"), "got: {remapped}");
    }
}
