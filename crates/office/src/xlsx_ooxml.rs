//! Bounded, ECMA-376 schema-compliant OOXML package inspection & patching helpers
//! for worksheet-level XLSX metadata not directly exposed as `betteroffice_xlsx::Op`
//! variants: worksheet tab colors (`<sheetPr><tabColor>`), cell comments
//! (`xl/commentsN.xml`), list data validations (`<dataValidations>`), and native
//! OOXML charts (`xl/charts/chartN.xml` + `xl/drawings/drawingM.xml`).
//!
//! All untouched ZIP parts remain byte-for-byte identical, and every patched XML
//! fragment adheres strictly to `<worksheet>` child ordering so `betteroffice-xlsx`,
//! Microsoft Excel, and LibreOffice round-trip the workbook cleanly.

use std::collections::{BTreeMap, HashMap};
use std::io::{Cursor, Write};

use betteroffice_xlsx::{CellRange, CellRef};
use quick_xml::Reader;
use quick_xml::events::Event;
use vibex_core::{VibexError, VibexResult, office_codes};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::limits::{ArchiveBudget, preflight_and_extract_zip_parts};

const NS_REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const NS_PKG_REL: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const NS_CT: &str = "http://schemas.openxmlformats.org/package/2006/content-types";
const REL_TYPE_COMMENTS: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments";
const REL_TYPE_DRAWING: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/drawing";
const REL_TYPE_CHART: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/chart";
const CT_COMMENTS: &str =
    "application/vnd.openxmlformats-officedocument.spreadsheetml.comments+xml";
const CT_DRAWING: &str = "application/vnd.openxmlformats-officedocument.drawing+xml";
const CT_CHART: &str = "application/vnd.openxmlformats-officedocument.drawingml.chart+xml";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataValidationSource {
    InlineList(Vec<String>),
    FormulaRef(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedDataValidation {
    pub ranges: Vec<(u32, u32, u32, u32)>,
    pub source: DataValidationSource,
    pub allow_blank: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SheetOoxmlAnnotations {
    pub tab_color: Option<String>,
    pub comments: HashMap<(u32, u32), (Option<String>, String)>,
    pub validations: Vec<ParsedDataValidation>,
}

#[derive(Debug, Clone)]
pub struct ChartSeriesData {
    pub name: String,
    pub name_ref: Option<String>,
    pub values_ref: String,
    pub numeric_values: Vec<f64>,
}

#[derive(Debug, Clone)]
pub struct ChartDataSnapshot {
    pub categories_ref: Option<String>,
    pub category_labels: Vec<String>,
    pub series: Vec<ChartSeriesData>,
}

fn read_zip_parts(bytes: &[u8]) -> VibexResult<Vec<(String, Vec<u8>)>> {
    preflight_and_extract_zip_parts(bytes, ArchiveBudget::ooxml())
}

fn write_zip_parts(parts: &[(String, Vec<u8>)]) -> VibexResult<Vec<u8>> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for (name, data) in parts {
            writer.start_file(name, opts).map_err(|e| {
                VibexError::storage(
                    office_codes::ARCHIVE_INVALID,
                    format!("Failed to start XLSX archive entry `{name}`: {e}"),
                )
            })?;
            writer.write_all(data).map_err(|e| {
                VibexError::storage(
                    office_codes::ARCHIVE_INVALID,
                    format!("Failed to write XLSX archive entry `{name}`: {e}"),
                )
            })?;
        }
        writer.finish().map_err(|e| {
            VibexError::storage(
                office_codes::ARCHIVE_INVALID,
                format!("Failed to finalize XLSX archive: {e}"),
            )
        })?;
    }
    Ok(cursor.into_inner())
}

fn xml_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 8);
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn normalize_ooxml_argb(raw: &str) -> Option<(String, String)> {
    let cleaned = raw.trim().trim_start_matches('#');
    if cleaned.eq_ignore_ascii_case("none") || cleaned.is_empty() {
        return None;
    }
    let hex6 = if cleaned.len() == 8 && cleaned.chars().all(|c| c.is_ascii_hexdigit()) {
        &cleaned[2..]
    } else if cleaned.len() == 6 && cleaned.chars().all(|c| c.is_ascii_hexdigit()) {
        cleaned
    } else {
        return None;
    };
    let upper = hex6.to_ascii_uppercase();
    Some((format!("FF{upper}"), format!("#{upper}")))
}

fn parse_rels_map(xml_bytes: &[u8]) -> Vec<(String, String, String)> {
    let mut reader = Reader::from_reader(xml_bytes);
    let mut buf = Vec::new();
    let mut rels = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e) | Event::Empty(ref e))
                if e.local_name().as_ref() == b"Relationship" =>
            {
                let mut id = String::new();
                let mut rel_type = String::new();
                let mut target = String::new();
                for attr in e.attributes().flatten() {
                    let val = attr
                        .decoded_and_normalized_value(
                            quick_xml::XmlVersion::Implicit1_0,
                            reader.decoder(),
                        )
                        .map(|v| v.into_owned())
                        .unwrap_or_default();
                    match attr.key.local_name().as_ref() {
                        b"Id" => id = val,
                        b"Type" => rel_type = val,
                        b"Target" => target = val,
                        _ => {}
                    }
                }
                if !id.is_empty() && !target.is_empty() {
                    rels.push((id, rel_type, target));
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    rels
}

fn resolve_rel_path(base_dir: &str, target: &str) -> String {
    if let Some(stripped) = target.strip_prefix('/') {
        return stripped.to_owned();
    }
    let mut segments: Vec<&str> = base_dir.split('/').filter(|s| !s.is_empty()).collect();
    for seg in target.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            other => segments.push(other),
        }
    }
    segments.join("/")
}

fn rels_path_for_part(part_path: &str) -> String {
    match part_path.rsplit_once('/') {
        Some((dir, file)) => format!("{dir}/_rels/{file}.rels"),
        None => format!("_rels/{part_path}.rels"),
    }
}

fn resolve_sheet_part_paths(parts: &[(String, Vec<u8>)]) -> Vec<String> {
    let wb_xml = parts
        .iter()
        .find(|(p, _)| p.eq_ignore_ascii_case("xl/workbook.xml"))
        .map(|(_, b)| b.as_slice());
    let wb_rels = parts
        .iter()
        .find(|(p, _)| p.eq_ignore_ascii_case("xl/_rels/workbook.xml.rels"))
        .map(|(_, b)| b.as_slice());
    let (Some(wb_xml), Some(wb_rels)) = (wb_xml, wb_rels) else {
        return Vec::new();
    };
    let rels: HashMap<String, String> = parse_rels_map(wb_rels)
        .into_iter()
        .map(|(id, _, target)| (id, resolve_rel_path("xl", &target)))
        .collect();

    let mut reader = Reader::from_reader(wb_xml);
    let mut buf = Vec::new();
    let mut out = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e) | Event::Empty(ref e))
                if e.local_name().as_ref() == b"sheet" =>
            {
                let mut rid = None;
                for attr in e.attributes().flatten() {
                    if attr.key.local_name().as_ref() == b"id" {
                        rid = attr
                            .decoded_and_normalized_value(
                                quick_xml::XmlVersion::Implicit1_0,
                                reader.decoder(),
                            )
                            .ok()
                            .map(|v| v.into_owned());
                    }
                }
                if let Some(id) = rid
                    && let Some(path) = rels.get(&id)
                {
                    out.push(path.clone());
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    out
}

fn parse_sheet_tab_color_and_validations(
    sheet_xml: &[u8],
) -> (Option<String>, Vec<ParsedDataValidation>) {
    let mut reader = Reader::from_reader(sheet_xml);
    let mut buf = Vec::new();
    let mut tab_color = None;
    let mut validations = Vec::new();

    let mut in_dv = false;
    let mut dv_is_list = false;
    let mut dv_allow_blank = true;
    let mut dv_sqref = String::new();
    let mut in_formula1 = false;
    let mut formula1_text = String::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => match e.local_name().as_ref() {
                b"tabColor" => {
                    for attr in e.attributes().flatten() {
                        if attr.key.local_name().as_ref() == b"rgb"
                            && let Ok(val) = attr.decoded_and_normalized_value(
                                quick_xml::XmlVersion::Implicit1_0,
                                reader.decoder(),
                            )
                            && let Some((_, hex)) = normalize_ooxml_argb(&val)
                        {
                            tab_color = Some(hex);
                        }
                    }
                }
                b"dataValidation" => {
                    in_dv = true;
                    dv_is_list = false;
                    dv_allow_blank = true;
                    dv_sqref.clear();
                    formula1_text.clear();
                    for attr in e.attributes().flatten() {
                        let val = attr
                            .decoded_and_normalized_value(
                                quick_xml::XmlVersion::Implicit1_0,
                                reader.decoder(),
                            )
                            .map(|v| v.into_owned())
                            .unwrap_or_default();
                        match attr.key.local_name().as_ref() {
                            b"type" => dv_is_list = val.eq_ignore_ascii_case("list"),
                            b"allowBlank" => {
                                dv_allow_blank = val != "0" && !val.eq_ignore_ascii_case("false")
                            }
                            b"sqref" => dv_sqref = val,
                            _ => {}
                        }
                    }
                }
                b"formula1" if in_dv => {
                    in_formula1 = true;
                    formula1_text.clear();
                }
                _ => {}
            },
            Ok(Event::Empty(ref e)) => {
                if e.local_name().as_ref() == b"tabColor" {
                    for attr in e.attributes().flatten() {
                        if attr.key.local_name().as_ref() == b"rgb"
                            && let Ok(val) = attr.decoded_and_normalized_value(
                                quick_xml::XmlVersion::Implicit1_0,
                                reader.decoder(),
                            )
                            && let Some((_, hex)) = normalize_ooxml_argb(&val)
                        {
                            tab_color = Some(hex);
                        }
                    }
                }
            }
            Ok(Event::Text(ref t)) if in_formula1 => {
                if let Ok(decoded) = t.decode() {
                    formula1_text.push_str(&decoded);
                }
            }
            Ok(Event::GeneralRef(ref g)) if in_formula1 => {
                if let Ok(raw) = g.decode() {
                    let ch = match raw.as_ref() {
                        "amp" => "&",
                        "lt" => "<",
                        "gt" => ">",
                        "quot" => "\"",
                        "apos" => "'",
                        _ => "",
                    };
                    formula1_text.push_str(ch);
                }
            }
            Ok(Event::End(ref e)) => match e.local_name().as_ref() {
                b"formula1" => {
                    in_formula1 = false;
                }
                b"dataValidation" => {
                    if in_dv
                        && dv_is_list
                        && !dv_sqref.is_empty()
                        && !formula1_text.trim().is_empty()
                    {
                        let mut ranges = Vec::new();
                        for tok in dv_sqref.split_whitespace() {
                            if let Ok(rng) = CellRange::parse_a1(tok) {
                                ranges.push((
                                    rng.start.row.min(rng.end.row),
                                    rng.start.col.min(rng.end.col),
                                    rng.start.row.max(rng.end.row),
                                    rng.start.col.max(rng.end.col),
                                ));
                            } else if let Ok(cref) = CellRef::parse_a1(tok) {
                                ranges.push((cref.row, cref.col, cref.row, cref.col));
                            }
                        }
                        if !ranges.is_empty() {
                            let trimmed = formula1_text.trim();
                            let source = if trimmed.starts_with('"')
                                && trimmed.ends_with('"')
                                && trimmed.len() >= 2
                            {
                                let inner = &trimmed[1..trimmed.len() - 1];
                                let opts: Vec<String> = inner
                                    .split(',')
                                    .map(|s| s.trim().to_owned())
                                    .filter(|s| !s.is_empty())
                                    .collect();
                                DataValidationSource::InlineList(opts)
                            } else {
                                DataValidationSource::FormulaRef(
                                    trimmed.trim_start_matches('=').to_owned(),
                                )
                            };
                            validations.push(ParsedDataValidation {
                                ranges,
                                source,
                                allow_blank: dv_allow_blank,
                            });
                        }
                    }
                    in_dv = false;
                    in_formula1 = false;
                }
                _ => {}
            },
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

    (tab_color, validations)
}

fn parse_comments_part(xml_bytes: &[u8]) -> HashMap<(u32, u32), (Option<String>, String)> {
    let mut reader = Reader::from_reader(xml_bytes);
    let mut buf = Vec::new();
    let mut authors: Vec<String> = Vec::new();
    let mut in_author = false;
    let mut cur_author = String::new();

    let mut out = HashMap::new();
    let mut cur_ref: Option<(u32, u32)> = None;
    let mut cur_author_idx: Option<usize> = None;
    let mut in_t = false;
    let mut cur_text = String::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => match e.local_name().as_ref() {
                b"author" => {
                    in_author = true;
                    cur_author.clear();
                }
                b"comment" => {
                    cur_ref = None;
                    cur_author_idx = None;
                    cur_text.clear();
                    for attr in e.attributes().flatten() {
                        let val = attr
                            .decoded_and_normalized_value(
                                quick_xml::XmlVersion::Implicit1_0,
                                reader.decoder(),
                            )
                            .map(|v| v.into_owned())
                            .unwrap_or_default();
                        match attr.key.local_name().as_ref() {
                            b"ref" => {
                                if let Ok(c) = CellRef::parse_a1(&val) {
                                    cur_ref = Some((c.row, c.col));
                                }
                            }
                            b"authorId" => {
                                cur_author_idx = val.parse::<usize>().ok();
                            }
                            _ => {}
                        }
                    }
                }
                b"t" if cur_ref.is_some() => {
                    in_t = true;
                }
                _ => {}
            },
            Ok(Event::Text(ref t)) => {
                if in_author {
                    if let Ok(decoded) = t.decode() {
                        cur_author.push_str(&decoded);
                    }
                } else if in_t && let Ok(decoded) = t.decode() {
                    cur_text.push_str(&decoded);
                }
            }
            Ok(Event::GeneralRef(ref g)) => {
                let ch = match g.decode().ok().as_deref() {
                    Some("amp") => "&",
                    Some("lt") => "<",
                    Some("gt") => ">",
                    Some("quot") => "\"",
                    Some("apos") => "'",
                    _ => "",
                };
                if in_author {
                    cur_author.push_str(ch);
                } else if in_t {
                    cur_text.push_str(ch);
                }
            }
            Ok(Event::End(ref e)) => match e.local_name().as_ref() {
                b"author" => {
                    in_author = false;
                    authors.push(std::mem::take(&mut cur_author));
                }
                b"t" => {
                    in_t = false;
                }
                b"comment" => {
                    if let Some(coord) = cur_ref.take() {
                        let author = cur_author_idx
                            .and_then(|idx| authors.get(idx))
                            .filter(|s| !s.trim().is_empty())
                            .cloned();
                        let text = std::mem::take(&mut cur_text);
                        if !text.is_empty() {
                            out.insert(coord, (author, text));
                        }
                    }
                    in_t = false;
                }
                _ => {}
            },
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

    out
}

/// Reads worksheet tab colors, cell comments, and list data validations directly
/// from an `.xlsx` byte slice, keyed by 0-based `sheet_index`.
pub fn parse_workbook_annotations(bytes: &[u8]) -> HashMap<usize, SheetOoxmlAnnotations> {
    let Ok(parts) = read_zip_parts(bytes) else {
        return HashMap::new();
    };
    let part_map: HashMap<&str, &[u8]> = parts
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_slice()))
        .collect();
    let sheet_paths = resolve_sheet_part_paths(&parts);
    let mut result = HashMap::with_capacity(sheet_paths.len());

    for (idx, sheet_path) in sheet_paths.into_iter().enumerate() {
        let mut ann = SheetOoxmlAnnotations::default();
        if let Some(sheet_bytes) = part_map.get(sheet_path.as_str()) {
            let (tab_color, validations) = parse_sheet_tab_color_and_validations(sheet_bytes);
            ann.tab_color = tab_color;
            ann.validations = validations;
        }
        let rels_path = rels_path_for_part(&sheet_path);
        if let Some(rels_bytes) = part_map.get(rels_path.as_str()) {
            let sheet_dir = sheet_path.rsplit_once('/').map_or("", |(d, _)| d);
            for (_, rel_type, target) in parse_rels_map(rels_bytes) {
                if rel_type.ends_with("/comments") {
                    let comment_part = resolve_rel_path(sheet_dir, &target);
                    if let Some(c_bytes) = part_map.get(comment_part.as_str()) {
                        ann.comments = parse_comments_part(c_bytes);
                    }
                    break;
                }
            }
        }
        result.insert(idx, ann);
    }

    result
}

fn upsert_part(parts: &mut Vec<(String, Vec<u8>)>, path: String, bytes: Vec<u8>) {
    if let Some((_, slot)) = parts
        .iter_mut()
        .find(|(p, _)| p.eq_ignore_ascii_case(&path))
    {
        *slot = bytes;
    } else {
        parts.push((path, bytes));
    }
}

fn ensure_content_type_override(
    parts: &mut [(String, Vec<u8>)],
    part_name_with_slash: &str,
    content_type: &str,
) {
    let Some((_, ct_bytes)) = parts
        .iter_mut()
        .find(|(p, _)| p.eq_ignore_ascii_case("[Content_Types].xml"))
    else {
        return;
    };
    let Ok(mut xml) = String::from_utf8(ct_bytes.clone()) else {
        return;
    };
    let marker = format!("PartName=\"{part_name_with_slash}\"");
    if xml.contains(&marker) {
        return;
    }
    let tag = format!(
        "<Override PartName=\"{}\" ContentType=\"{}\"/>",
        xml_escape(part_name_with_slash),
        xml_escape(content_type)
    );
    if let Some(pos) = xml.rfind("</Types>") {
        xml.insert_str(pos, &tag);
        *ct_bytes = xml.into_bytes();
    } else {
        let fresh = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><Types xmlns=\"{NS_CT}\">{tag}</Types>"
        );
        *ct_bytes = fresh.into_bytes();
    }
}

fn ensure_relationship(
    parts: &mut Vec<(String, Vec<u8>)>,
    owner_part_path: &str,
    rel_type: &str,
    target: &str,
) -> String {
    let rels_path = rels_path_for_part(owner_part_path);
    let existing_rels = parts
        .iter()
        .find(|(p, _)| p.eq_ignore_ascii_case(&rels_path))
        .map(|(_, b)| parse_rels_map(b))
        .unwrap_or_default();

    if let Some((existing_id, _, _)) = existing_rels
        .iter()
        .find(|(_, rt, tgt)| rt == rel_type && tgt == target)
    {
        return existing_id.clone();
    }

    let mut max_num = 0u32;
    for (id, _, _) in &existing_rels {
        if let Some(rest) = id.strip_prefix("rId")
            && let Ok(n) = rest.parse::<u32>()
        {
            max_num = max_num.max(n);
        }
    }
    let new_id = format!("rId{}", max_num + 1);
    let rel_tag = format!(
        "<Relationship Id=\"{}\" Type=\"{}\" Target=\"{}\"/>",
        xml_escape(&new_id),
        xml_escape(rel_type),
        xml_escape(target)
    );

    if let Some((_, existing_bytes)) = parts
        .iter_mut()
        .find(|(p, _)| p.eq_ignore_ascii_case(&rels_path))
        && let Ok(mut xml) = String::from_utf8(existing_bytes.clone())
        && let Some(pos) = xml.rfind("</Relationships>")
    {
        xml.insert_str(pos, &rel_tag);
        *existing_bytes = xml.into_bytes();
        return new_id;
    }

    let fresh = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><Relationships xmlns=\"{NS_PKG_REL}\">{rel_tag}</Relationships>"
    );
    upsert_part(parts, rels_path, fresh.into_bytes());
    new_id
}

fn ensure_worksheet_xmlns_r(xml: &mut String) {
    let Some(ws_start) = xml.find("<worksheet") else {
        return;
    };
    let Some(ws_end_rel) = xml[ws_start..].find('>') else {
        return;
    };
    let ws_tag = &xml[ws_start..ws_start + ws_end_rel];
    if ws_tag.contains("xmlns:r=") {
        return;
    }
    let insert_at = ws_start + ws_end_rel;
    xml.insert_str(insert_at, &format!(" xmlns:r=\"{NS_REL}\""));
}

fn strip_tag_block(xml: &str, tag_name: &str) -> String {
    let open = format!("<{tag_name}");
    let close = format!("</{tag_name}>");
    let mut out = xml.to_owned();
    while let Some(start) = out.find(&open) {
        let after_name = start + open.len();
        let next_ch = out[after_name..].chars().next();
        if !matches!(next_ch, Some(' ' | '>' | '/' | '\t' | '\n' | '\r')) {
            break;
        }
        let Some(gt_rel) = out[start..].find('>') else {
            break;
        };
        let gt_idx = start + gt_rel;
        if out.as_bytes().get(gt_idx.saturating_sub(1)) == Some(&b'/') {
            out.replace_range(start..=gt_idx, "");
        } else if let Some(close_rel) = out[gt_idx + 1..].find(&close) {
            let end_idx = gt_idx + 1 + close_rel + close.len();
            out.replace_range(start..end_idx, "");
        } else {
            break;
        }
    }
    out
}

fn insert_before_any_anchor(xml: &str, anchors: &[&str], snippet: &str) -> String {
    let mut best_pos: Option<usize> = None;
    for anchor in anchors {
        if let Some(pos) = xml.find(anchor) {
            best_pos = Some(best_pos.map_or(pos, |cur| cur.min(pos)));
        }
    }
    let insert_at = best_pos
        .or_else(|| xml.rfind("</worksheet>"))
        .unwrap_or(xml.len());
    let mut out = String::with_capacity(xml.len() + snippet.len());
    out.push_str(&xml[..insert_at]);
    out.push_str(snippet);
    out.push_str(&xml[insert_at..]);
    out
}

/// Patches `<sheetPr><tabColor rgb="FFRRGGBB"/></sheetPr>` (or clears it when `color` is `None` / `"none"`).
pub fn patch_sheet_tab_color(
    xlsx_bytes: &[u8],
    sheet_index: usize,
    color: Option<&str>,
) -> VibexResult<Vec<u8>> {
    let mut parts = read_zip_parts(xlsx_bytes)?;
    let sheet_paths = resolve_sheet_part_paths(&parts);
    let sheet_path = sheet_paths.get(sheet_index).cloned().ok_or_else(|| {
        VibexError::validation(
            office_codes::TARGET_OUT_OF_BOUNDS,
            "Worksheet index is out of bounds",
        )
    })?;

    let argb_opt = color.and_then(normalize_ooxml_argb).map(|(argb, _)| argb);
    let (_, sheet_bytes) = parts
        .iter_mut()
        .find(|(p, _)| p.eq_ignore_ascii_case(&sheet_path))
        .ok_or_else(|| {
            VibexError::validation(office_codes::ARCHIVE_INVALID, "Missing sheet XML")
        })?;
    let xml = String::from_utf8(sheet_bytes.clone()).map_err(|_| {
        VibexError::validation(office_codes::XML_MALFORMED, "Sheet XML is not valid UTF-8")
    })?;

    let cleaned = strip_tag_block(&xml, "tabColor");
    let updated = if let Some(argb) = argb_opt {
        let tc_tag = format!("<tabColor rgb=\"{argb}\"/>");
        if let Some(spr_start) = cleaned.find("<sheetPr") {
            if let Some(gt_rel) = cleaned[spr_start..].find('>') {
                let gt_idx = spr_start + gt_rel;
                if cleaned.as_bytes().get(gt_idx.saturating_sub(1)) == Some(&b'/') {
                    let mut out = String::with_capacity(cleaned.len() + tc_tag.len() + 12);
                    out.push_str(&cleaned[..gt_idx - 1]);
                    out.push('>');
                    out.push_str(&tc_tag);
                    out.push_str("</sheetPr>");
                    out.push_str(&cleaned[gt_idx + 1..]);
                    out
                } else {
                    let mut out = String::with_capacity(cleaned.len() + tc_tag.len());
                    out.push_str(&cleaned[..=gt_idx]);
                    out.push_str(&tc_tag);
                    out.push_str(&cleaned[gt_idx + 1..]);
                    out
                }
            } else {
                cleaned
            }
        } else if let Some(ws_start) = cleaned.find("<worksheet")
            && let Some(gt_rel) = cleaned[ws_start..].find('>')
        {
            let gt_idx = ws_start + gt_rel;
            let spr_block = format!("<sheetPr>{tc_tag}</sheetPr>");
            let mut out = String::with_capacity(cleaned.len() + spr_block.len());
            out.push_str(&cleaned[..=gt_idx]);
            out.push_str(&spr_block);
            out.push_str(&cleaned[gt_idx + 1..]);
            out
        } else {
            cleaned
        }
    } else {
        cleaned
    };

    *sheet_bytes = updated.into_bytes();
    write_zip_parts(&parts)
}

/// Adds, updates, or deletes a cell comment in `xl/commentsN.xml` linked to `sheet_index`.
pub fn patch_sheet_cell_comment(
    xlsx_bytes: &[u8],
    sheet_index: usize,
    cell_a1: &str,
    text: Option<&str>,
    author: Option<&str>,
) -> VibexResult<Vec<u8>> {
    let cell_ref = CellRef::parse_a1(cell_a1).map_err(|_| {
        VibexError::validation(
            office_codes::TARGET_OUT_OF_BOUNDS,
            "Invalid A1 cell coordinate for comment",
        )
    })?;
    let mut parts = read_zip_parts(xlsx_bytes)?;
    let sheet_paths = resolve_sheet_part_paths(&parts);
    let sheet_path = sheet_paths.get(sheet_index).cloned().ok_or_else(|| {
        VibexError::validation(
            office_codes::TARGET_OUT_OF_BOUNDS,
            "Worksheet index is out of bounds",
        )
    })?;

    let rels_path = rels_path_for_part(&sheet_path);
    let sheet_dir = sheet_path.rsplit_once('/').map_or("", |(d, _)| d);
    let existing_comment_part = parts
        .iter()
        .find(|(p, _)| p.eq_ignore_ascii_case(&rels_path))
        .and_then(|(_, b)| {
            parse_rels_map(b)
                .into_iter()
                .find(|(_, rt, _)| rt.ends_with("/comments"))
                .map(|(_, _, tgt)| resolve_rel_path(sheet_dir, &tgt))
        });

    let mut comments_map = existing_comment_part
        .as_deref()
        .and_then(|cp| {
            parts
                .iter()
                .find(|(p, _)| p.eq_ignore_ascii_case(cp))
                .map(|(_, b)| parse_comments_part(b))
        })
        .unwrap_or_default();

    let trimmed_text = text.map(str::trim).filter(|s| !s.is_empty());
    if let Some(body) = trimmed_text {
        let author_name = author
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Vibex")
            .to_owned();
        comments_map.insert(
            (cell_ref.row, cell_ref.col),
            (Some(author_name), body.to_owned()),
        );
    } else {
        comments_map.remove(&(cell_ref.row, cell_ref.col));
    }

    let comment_part_path = if let Some(cp) = existing_comment_part {
        cp
    } else {
        if comments_map.is_empty() {
            return write_zip_parts(&parts);
        }
        let mut next_idx = 1usize;
        while parts
            .iter()
            .any(|(p, _)| p.eq_ignore_ascii_case(&format!("xl/comments{next_idx}.xml")))
        {
            next_idx += 1;
        }
        let new_path = format!("xl/comments{next_idx}.xml");
        let rel_target = format!("../comments{next_idx}.xml");
        let _ = ensure_relationship(&mut parts, &sheet_path, REL_TYPE_COMMENTS, &rel_target);
        ensure_content_type_override(&mut parts, &format!("/{new_path}"), CT_COMMENTS);
        new_path
    };

    // Build deterministic ECMA-376 `comments` XML.
    let mut author_list: Vec<String> = Vec::new();
    let mut author_index: HashMap<String, usize> = HashMap::new();
    let mut sorted_comments: BTreeMap<(u32, u32), (usize, String)> = BTreeMap::new();
    for ((r, c), (auth_opt, body)) in comments_map {
        let auth_str = auth_opt.unwrap_or_else(|| "Vibex".to_owned());
        let a_idx = *author_index.entry(auth_str.clone()).or_insert_with(|| {
            let idx = author_list.len();
            author_list.push(auth_str);
            idx
        });
        sorted_comments.insert((r, c), (a_idx, body));
    }
    if author_list.is_empty() {
        author_list.push("Vibex".to_owned());
    }

    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><comments xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><authors>",
    );
    for a in &author_list {
        xml.push_str("<author>");
        xml.push_str(&xml_escape(a));
        xml.push_str("</author>");
    }
    xml.push_str("</authors><commentList>");
    for ((r, c), (a_idx, body)) in sorted_comments {
        let a1 = CellRef::new(r, c).to_a1();
        xml.push_str(&format!(
            "<comment ref=\"{a1}\" authorId=\"{a_idx}\"><text><r><t xml:space=\"preserve\">{}</t></r></text></comment>",
            xml_escape(&body)
        ));
    }
    xml.push_str("</commentList></comments>");

    upsert_part(&mut parts, comment_part_path, xml.into_bytes());
    write_zip_parts(&parts)
}

/// Adds, replaces, or clears a dropdown list `<dataValidation type="list">` on `range_a1`.
pub fn patch_sheet_data_validation(
    xlsx_bytes: &[u8],
    sheet_index: usize,
    range_a1: &str,
    options: Option<&[String]>,
    allow_blank: bool,
) -> VibexResult<Vec<u8>> {
    let target_range = CellRange::parse_a1(range_a1).map_err(|_| {
        VibexError::validation(
            office_codes::TARGET_OUT_OF_BOUNDS,
            "Invalid A1 range for data validation",
        )
    })?;
    let target_sqref = target_range.to_a1();
    let target_bounds = (
        target_range.start.row.min(target_range.end.row),
        target_range.start.col.min(target_range.end.col),
        target_range.start.row.max(target_range.end.row),
        target_range.start.col.max(target_range.end.col),
    );

    let mut parts = read_zip_parts(xlsx_bytes)?;
    let sheet_paths = resolve_sheet_part_paths(&parts);
    let sheet_path = sheet_paths.get(sheet_index).cloned().ok_or_else(|| {
        VibexError::validation(
            office_codes::TARGET_OUT_OF_BOUNDS,
            "Worksheet index is out of bounds",
        )
    })?;

    let (_, sheet_bytes) = parts
        .iter_mut()
        .find(|(p, _)| p.eq_ignore_ascii_case(&sheet_path))
        .ok_or_else(|| {
            VibexError::validation(office_codes::ARCHIVE_INVALID, "Missing sheet XML")
        })?;
    let xml = String::from_utf8(sheet_bytes.clone()).map_err(|_| {
        VibexError::validation(office_codes::XML_MALFORMED, "Sheet XML is not valid UTF-8")
    })?;

    // Preserve any existing validations that don't overlap the target range.
    let (_, existing_dvs) = parse_sheet_tab_color_and_validations(sheet_bytes);
    let mut kept_xml_entries: Vec<String> = Vec::new();
    for dv in existing_dvs {
        let non_overlapping: Vec<String> = dv
            .ranges
            .into_iter()
            .filter(|&(r1, c1, r2, c2)| {
                r2 < target_bounds.0
                    || r1 > target_bounds.2
                    || c2 < target_bounds.1
                    || c1 > target_bounds.3
            })
            .map(|(r1, c1, r2, c2)| {
                CellRange::new(CellRef::new(r1, c1), CellRef::new(r2, c2)).to_a1()
            })
            .collect();
        if non_overlapping.is_empty() {
            continue;
        }
        let sqref = non_overlapping.join(" ");
        let formula1 = match dv.source {
            DataValidationSource::InlineList(opts) => format!("\"{}\"", opts.join(",")),
            DataValidationSource::FormulaRef(f) => f,
        };
        let ab = if dv.allow_blank { "1" } else { "0" };
        kept_xml_entries.push(format!(
            "<dataValidation type=\"list\" allowBlank=\"{ab}\" showInputMessage=\"1\" showErrorMessage=\"1\" sqref=\"{}\"><formula1>{}</formula1></dataValidation>",
            xml_escape(&sqref),
            xml_escape(&formula1)
        ));
    }

    if let Some(opts) = options {
        let clean_opts: Vec<String> = opts
            .iter()
            .map(|s| s.trim().replace(['"', ','], " "))
            .filter(|s| !s.is_empty())
            .collect();
        if !clean_opts.is_empty() {
            let joined = clean_opts.join(",");
            if joined.len() > 255 {
                return Err(VibexError::validation(
                    office_codes::EDIT_REFUSED,
                    "Inline dropdown list exceeds Excel's 255-character validation limit",
                ));
            }
            let formula1 = format!("\"{joined}\"");
            let ab = if allow_blank { "1" } else { "0" };
            kept_xml_entries.push(format!(
                "<dataValidation type=\"list\" allowBlank=\"{ab}\" showInputMessage=\"1\" showErrorMessage=\"1\" sqref=\"{}\"><formula1>{}</formula1></dataValidation>",
                xml_escape(&target_sqref),
                xml_escape(&formula1)
            ));
        }
    }

    let stripped = strip_tag_block(&xml, "dataValidations");
    let updated = if kept_xml_entries.is_empty() {
        stripped
    } else {
        let block = format!(
            "<dataValidations count=\"{}\">{}</dataValidations>",
            kept_xml_entries.len(),
            kept_xml_entries.join("")
        );
        // Schema index 17: directly before `<hyperlinks>` (18), `<printOptions>` (19),
        // `<pageMargins>` (20), `<pageSetup>` (21), `<drawing>` (29), `<legacyDrawing>` (30),
        // `<tableParts>` (36), `<extLst>` (37), or `</worksheet>`.
        insert_before_any_anchor(
            &stripped,
            &[
                "<hyperlinks",
                "<printOptions",
                "<pageMargins",
                "<pageSetup",
                "<headerFooter",
                "<rowBreaks",
                "<colBreaks",
                "<drawing",
                "<legacyDrawing",
                "<tableParts",
                "<extLst",
                "</worksheet>",
            ],
            &block,
        )
    };

    *sheet_bytes = updated.into_bytes();
    write_zip_parts(&parts)
}

/// Inserts a native OOXML chart (`column`, `bar`, `line`, `area`, `pie`) anchored
/// to `sheet_index` with live evaluated category/numeric caches so `betteroffice-xlsx`,
/// Excel, and LibreOffice display it immediately.
#[allow(clippy::too_many_arguments)]
pub fn insert_sheet_chart(
    xlsx_bytes: &[u8],
    sheet_index: usize,
    chart_kind: &str,
    title: Option<&str>,
    anchor_top_left: (u32, u32),
    data: &ChartDataSnapshot,
) -> VibexResult<Vec<u8>> {
    if data.series.is_empty() {
        return Err(VibexError::validation(
            office_codes::EDIT_REFUSED,
            "Selected range does not contain numeric data series for a chart",
        ));
    }
    let mut parts = read_zip_parts(xlsx_bytes)?;
    let sheet_paths = resolve_sheet_part_paths(&parts);
    let sheet_path = sheet_paths.get(sheet_index).cloned().ok_or_else(|| {
        VibexError::validation(
            office_codes::TARGET_OUT_OF_BOUNDS,
            "Worksheet index is out of bounds",
        )
    })?;

    // 1. Allocate next unique chart path `xl/charts/chartN.xml`.
    let mut chart_num = 1usize;
    while parts
        .iter()
        .any(|(p, _)| p.eq_ignore_ascii_case(&format!("xl/charts/chart{chart_num}.xml")))
    {
        chart_num += 1;
    }
    let chart_part = format!("xl/charts/chart{chart_num}.xml");
    let chart_xml = build_chart_space_xml(chart_kind, title, data);
    upsert_part(&mut parts, chart_part.clone(), chart_xml.into_bytes());
    ensure_content_type_override(&mut parts, &format!("/{chart_part}"), CT_CHART);

    // 2. Reuse existing sheet drawing part if present, otherwise allocate `xl/drawings/drawingM.xml`.
    let rels_path = rels_path_for_part(&sheet_path);
    let sheet_dir = sheet_path.rsplit_once('/').map_or("", |(d, _)| d);
    let existing_drawing = parts
        .iter()
        .find(|(p, _)| p.eq_ignore_ascii_case(&rels_path))
        .and_then(|(_, b)| {
            parse_rels_map(b)
                .into_iter()
                .find(|(_, rt, _)| rt.ends_with("/drawing"))
                .map(|(rid, _, tgt)| (rid, resolve_rel_path(sheet_dir, &tgt)))
        });

    let (drawing_rid, drawing_part, created_new_drawing) = if let Some((rid, dp)) = existing_drawing
    {
        (rid, dp, false)
    } else {
        let mut draw_num = 1usize;
        while parts
            .iter()
            .any(|(p, _)| p.eq_ignore_ascii_case(&format!("xl/drawings/drawing{draw_num}.xml")))
        {
            draw_num += 1;
        }
        let dp = format!("xl/drawings/drawing{draw_num}.xml");
        let rel_tgt = format!("../drawings/drawing{draw_num}.xml");
        let rid = ensure_relationship(&mut parts, &sheet_path, REL_TYPE_DRAWING, &rel_tgt);
        ensure_content_type_override(&mut parts, &format!("/{dp}"), CT_DRAWING);
        (rid, dp, true)
    };

    // 3. Link drawing -> chart.
    let chart_rel_target = format!("../charts/chart{chart_num}.xml");
    let chart_rid =
        ensure_relationship(&mut parts, &drawing_part, REL_TYPE_CHART, &chart_rel_target);

    // 4. Build `<xdr:twoCellAnchor>` (7 cols wide × 14 rows tall).
    let (from_r, from_c) = anchor_top_left;
    let to_r = from_r.saturating_add(14);
    let to_c = from_c.saturating_add(7);
    let frame_name = format!("Chart {chart_num}");
    let anchor_xml = format!(
        "<xdr:twoCellAnchor>\
            <xdr:from><xdr:col>{from_c}</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>{from_r}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from>\
            <xdr:to><xdr:col>{to_c}</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>{to_r}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to>\
            <xdr:graphicFrame macro=\"\">\
                <xdr:nvGraphicFramePr><xdr:cNvPr id=\"{}\" name=\"{}\"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr>\
                <xdr:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/></xdr:xfrm>\
                <a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/chart\">\
                    <c:chart xmlns:c=\"http://schemas.openxmlformats.org/drawingml/2006/chart\" xmlns:r=\"{NS_REL}\" r:id=\"{}\"/>\
                </a:graphicData></a:graphic>\
            </xdr:graphicFrame>\
            <xdr:clientData/>\
        </xdr:twoCellAnchor>",
        chart_num + 1,
        xml_escape(&frame_name),
        xml_escape(&chart_rid)
    );

    if !created_new_drawing
        && let Some((_, d_bytes)) = parts
            .iter_mut()
            .find(|(p, _)| p.eq_ignore_ascii_case(&drawing_part))
        && let Ok(mut d_xml) = String::from_utf8(d_bytes.clone())
        && let Some(pos) = d_xml.rfind("</xdr:wsDr>")
    {
        d_xml.insert_str(pos, &anchor_xml);
        *d_bytes = d_xml.into_bytes();
    } else {
        let fresh_drawing = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
            <xdr:wsDr xmlns:xdr=\"http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"{NS_REL}\">{anchor_xml}</xdr:wsDr>"
        );
        upsert_part(&mut parts, drawing_part, fresh_drawing.into_bytes());
    }

    // 5. Ensure `<drawing r:id="..."/>` sits in the sheet XML at schema position 29.
    if created_new_drawing {
        let (_, sheet_bytes) = parts
            .iter_mut()
            .find(|(p, _)| p.eq_ignore_ascii_case(&sheet_path))
            .ok_or_else(|| {
                VibexError::validation(office_codes::ARCHIVE_INVALID, "Missing sheet XML")
            })?;
        let mut s_xml = String::from_utf8(sheet_bytes.clone()).map_err(|_| {
            VibexError::validation(office_codes::XML_MALFORMED, "Sheet XML is not valid UTF-8")
        })?;
        ensure_worksheet_xmlns_r(&mut s_xml);
        let drawing_tag = format!("<drawing r:id=\"{}\"/>", xml_escape(&drawing_rid));
        if !s_xml.contains(&drawing_tag) {
            s_xml = insert_before_any_anchor(
                &s_xml,
                &["<legacyDrawing", "<tableParts", "<extLst", "</worksheet>"],
                &drawing_tag,
            );
        }
        *sheet_bytes = s_xml.into_bytes();
    }

    write_zip_parts(&parts)
}

fn build_chart_space_xml(
    chart_kind: &str,
    title: Option<&str>,
    data: &ChartDataSnapshot,
) -> String {
    let kind_norm = chart_kind.trim().to_ascii_lowercase();
    let is_pie = kind_norm == "pie";
    let mut series_xml = String::new();

    for (idx, ser) in data.series.iter().enumerate() {
        if is_pie && idx > 0 {
            break;
        }
        series_xml.push_str(&format!(
            "<c:ser><c:idx val=\"{idx}\"/><c:order val=\"{idx}\"/>"
        ));
        if let Some(name_ref) = &ser.name_ref {
            series_xml.push_str(&format!(
                "<c:tx><c:strRef><c:f>{}</c:f><c:strCache><c:ptCount val=\"1\"/><c:pt idx=\"0\"><c:v>{}</c:v></c:pt></c:strCache></c:strRef></c:tx>",
                xml_escape(name_ref),
                xml_escape(&ser.name)
            ));
        } else if !ser.name.is_empty() {
            series_xml.push_str(&format!(
                "<c:tx><c:v>{}</c:v></c:tx>",
                xml_escape(&ser.name)
            ));
        }
        if let Some(cat_ref) = &data.categories_ref {
            series_xml.push_str(&format!(
                "<c:cat><c:strRef><c:f>{}</c:f><c:strCache><c:ptCount val=\"{}\"/>",
                xml_escape(cat_ref),
                data.category_labels.len()
            ));
            for (ci, lbl) in data.category_labels.iter().enumerate() {
                series_xml.push_str(&format!(
                    "<c:pt idx=\"{ci}\"><c:v>{}</c:v></c:pt>",
                    xml_escape(lbl)
                ));
            }
            series_xml.push_str("</c:strCache></c:strRef></c:cat>");
        }
        series_xml.push_str(&format!(
            "<c:val><c:numRef><c:f>{}</c:f><c:numCache><c:formatCode>General</c:formatCode><c:ptCount val=\"{}\"/>",
            xml_escape(&ser.values_ref),
            ser.numeric_values.len()
        ));
        for (vi, &v) in ser.numeric_values.iter().enumerate() {
            let safe_v = if v.is_finite() { v } else { 0.0 };
            series_xml.push_str(&format!("<c:pt idx=\"{vi}\"><c:v>{safe_v}</c:v></c:pt>"));
        }
        series_xml.push_str("</c:numCache></c:numRef></c:val></c:ser>");
    }

    let plot_body = match kind_norm.as_str() {
        "bar" => format!(
            "<c:barChart><c:barDir val=\"bar\"/><c:grouping val=\"clustered\"/>{series_xml}<c:axId val=\"100\"/><c:axId val=\"200\"/></c:barChart>\
            <c:catAx><c:axId val=\"100\"/><c:scaling><c:orientation val=\"minMax\"/></c:scaling><c:delete val=\"0\"/><c:axPos val=\"l\"/><c:crossAx val=\"200\"/></c:catAx>\
            <c:valAx><c:axId val=\"200\"/><c:scaling><c:orientation val=\"minMax\"/></c:scaling><c:delete val=\"0\"/><c:axPos val=\"b\"/><c:crossAx val=\"100\"/></c:valAx>"
        ),
        "line" => format!(
            "<c:lineChart><c:grouping val=\"standard\"/>{series_xml}<c:axId val=\"100\"/><c:axId val=\"200\"/></c:lineChart>\
            <c:catAx><c:axId val=\"100\"/><c:scaling><c:orientation val=\"minMax\"/></c:scaling><c:delete val=\"0\"/><c:axPos val=\"b\"/><c:crossAx val=\"200\"/></c:catAx>\
            <c:valAx><c:axId val=\"200\"/><c:scaling><c:orientation val=\"minMax\"/></c:scaling><c:delete val=\"0\"/><c:axPos val=\"l\"/><c:crossAx val=\"100\"/></c:valAx>"
        ),
        "area" => format!(
            "<c:areaChart><c:grouping val=\"standard\"/>{series_xml}<c:axId val=\"100\"/><c:axId val=\"200\"/></c:areaChart>\
            <c:catAx><c:axId val=\"100\"/><c:scaling><c:orientation val=\"minMax\"/></c:scaling><c:delete val=\"0\"/><c:axPos val=\"b\"/><c:crossAx val=\"200\"/></c:catAx>\
            <c:valAx><c:axId val=\"200\"/><c:scaling><c:orientation val=\"minMax\"/></c:scaling><c:delete val=\"0\"/><c:axPos val=\"l\"/><c:crossAx val=\"100\"/></c:valAx>"
        ),
        "pie" => format!("<c:pieChart><c:varyColors val=\"1\"/>{series_xml}</c:pieChart>"),
        _ => format!(
            "<c:barChart><c:barDir val=\"col\"/><c:grouping val=\"clustered\"/>{series_xml}<c:axId val=\"100\"/><c:axId val=\"200\"/></c:barChart>\
            <c:catAx><c:axId val=\"100\"/><c:scaling><c:orientation val=\"minMax\"/></c:scaling><c:delete val=\"0\"/><c:axPos val=\"b\"/><c:crossAx val=\"200\"/></c:catAx>\
            <c:valAx><c:axId val=\"200\"/><c:scaling><c:orientation val=\"minMax\"/></c:scaling><c:delete val=\"0\"/><c:axPos val=\"l\"/><c:crossAx val=\"100\"/></c:valAx>"
        ),
    };

    let title_xml = title
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(|t| {
            format!(
                "<c:title><c:tx><c:rich><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>{}</a:t></a:r></a:p></c:rich></c:tx><c:overlay val=\"0\"/></c:title>",
                xml_escape(t)
            )
        })
        .unwrap_or_default();

    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
        <c:chartSpace xmlns:c=\"http://schemas.openxmlformats.org/drawingml/2006/chart\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"{NS_REL}\">\
            <c:chart>{title_xml}<c:plotArea><c:layout/>{plot_body}</c:plotArea><c:legend><c:legendPos val=\"b\"/><c:overlay val=\"0\"/></c:legend><c:plotVisOnly val=\"1\"/></c:chart>\
        </c:chartSpace>"
    )
}
