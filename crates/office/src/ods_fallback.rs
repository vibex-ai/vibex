use quick_xml::Reader;
use quick_xml::events::Event;
use vibex_core::{
    OFFICE_MAX_SHEET_VIEWPORT_CELLS, OfficeCellValueKind, OfficeOdsSummary, OfficeOutlineNode,
    OfficeOutlineNodeKind, OfficeOutlinePage, OfficeSearchHit, OfficeSearchPage,
    OfficeSheetViewport, OfficeViewportCell, VibexError, VibexResult, office_codes,
};

use crate::limits::{
    ArchiveBudget, preflight_and_extract_zip_parts, validate_xml_general_reference,
};

const MAX_ODS_SHEETS: usize = 32;
const MAX_ODS_ROWS_PER_SHEET: usize = 500;
const MAX_ODS_COLS_PER_ROW: usize = 64;

#[derive(Debug, Clone)]
pub struct OdsSheet {
    pub name: String,
    pub rows: Vec<Vec<String>>,
    pub truncated: bool,
}

#[derive(Debug, Clone)]
pub struct OdsReadOnlyWorkbook {
    pub sheets: Vec<OdsSheet>,
    pub doc_version: String,
}

impl OdsReadOnlyWorkbook {
    pub fn open(bytes: &[u8], doc_version: String) -> VibexResult<Self> {
        let parts = preflight_and_extract_zip_parts(bytes, ArchiveBudget::ods())?;
        let (_, content_bytes) = parts
            .iter()
            .find(|(path, _)| path.eq_ignore_ascii_case("content.xml"))
            .ok_or_else(|| {
                VibexError::validation(
                    office_codes::FORMAT_UNRECOGNIZED,
                    "OpenDocument spreadsheet is missing content.xml",
                )
            })?;
        let xml = std::str::from_utf8(content_bytes).map_err(|_| {
            VibexError::validation(
                office_codes::XML_MALFORMED,
                "OpenDocument content.xml is not valid UTF-8",
            )
        })?;
        let sheets = parse_ods_tables(xml)?;
        Ok(Self {
            sheets,
            doc_version,
        })
    }

    pub fn summary(&self) -> OfficeOdsSummary {
        let first = self.sheets.first();
        let active_sheet_rows = first.map_or(0, |s| s.rows.len());
        let active_sheet_cols = first
            .and_then(|s| s.rows.iter().map(Vec::len).max())
            .unwrap_or(0);
        let truncated = self.sheets.iter().any(|s| s.truncated);
        OfficeOdsSummary {
            sheet_names: self.sheets.iter().map(|s| s.name.clone()).collect(),
            active_sheet_rows,
            active_sheet_cols,
            truncated,
        }
    }

    pub fn read_outline(&self, cursor: usize, limit: usize) -> OfficeOutlinePage {
        let capped_limit = limit.clamp(1, 200);
        let total = self.sheets.len();
        let items: Vec<OfficeOutlineNode> = self
            .sheets
            .iter()
            .enumerate()
            .skip(cursor)
            .take(capped_limit)
            .map(|(idx, sheet)| OfficeOutlineNode {
                anchor: format!("sheet-{}", idx + 1),
                kind: OfficeOutlineNodeKind::Sheet,
                label: sheet.name.clone(),
                excerpt: Some(format!("{} rows", sheet.rows.len())),
                level: Some(1),
                page_or_slide: None,
            })
            .collect();
        let next_cursor = (cursor + items.len() < total).then_some(cursor + items.len());
        OfficeOutlinePage {
            doc_version: self.doc_version.clone(),
            items,
            next_cursor,
            total_items: total,
            docx_blocks: Vec::new(),
            docx_notes: Vec::new(),
        }
    }

    pub fn read_viewport(
        &self,
        sheet_index: usize,
        row_start: u32,
        col_start: u32,
        row_count: u32,
        col_count: u32,
    ) -> VibexResult<OfficeSheetViewport> {
        let requested_cells = (row_count as usize).saturating_mul(col_count as usize);
        if requested_cells > OFFICE_MAX_SHEET_VIEWPORT_CELLS {
            return Err(VibexError::capability(
                office_codes::VIEWPORT_EXCEEDS_BUDGET,
                "Requested spreadsheet viewport exceeds the 4,000-cell budget",
            ));
        }
        let sheet = self.sheets.get(sheet_index).ok_or_else(|| {
            VibexError::validation(
                office_codes::TARGET_OUT_OF_BOUNDS,
                "Requested ODS sheet index is out of bounds",
            )
        })?;
        let total_rows = sheet.rows.len() as u32;
        let total_cols = sheet.rows.iter().map(Vec::len).max().unwrap_or(0) as u32;

        let mut cells = Vec::new();
        for r_off in 0..row_count {
            let r = row_start.saturating_add(r_off);
            let Some(row_slice) = sheet.rows.get(r as usize) else {
                break;
            };
            for c_off in 0..col_count {
                let c = col_start.saturating_add(c_off);
                let Some(val) = row_slice.get(c as usize) else {
                    continue;
                };
                if val.is_empty() {
                    continue;
                }
                let value_kind = if val.parse::<f64>().is_ok() {
                    OfficeCellValueKind::Number
                } else {
                    OfficeCellValueKind::Text
                };
                cells.push(OfficeViewportCell {
                    row: r,
                    col: c,
                    a1: format_a1(r, c),
                    display_value: val.clone(),
                    raw_input: val.clone(),
                    formula: None,
                    value_kind,
                    bold: false,
                    italic: false,
                    text_color: None,
                    fill_color: None,
                    horizontal_align: None,
                    merge_span: None,
                    wrap_text: false,
                    has_border: false,
                    underline: false,
                    strikethrough: false,
                    font_size_pt: None,
                    vertical_align: None,
                    hyperlink: None,
                    comment: None,
                    comment_author: None,
                    validation_options: None,
                });
            }
        }

        Ok(OfficeSheetViewport {
            doc_version: self.doc_version.clone(),
            sheet_index,
            sheet_name: sheet.name.clone(),
            total_rows,
            total_cols,
            frozen_rows: 0,
            frozen_cols: 0,
            row_start,
            col_start,
            row_count,
            col_count,
            column_widths_pt: vec![84.0; col_count as usize],
            row_heights_pt: vec![20.0; row_count as usize],
            cells,
            selection_stats: None,
            charts: Vec::new(),
            hidden_rows: Vec::new(),
            hidden_cols: Vec::new(),
            auto_filter_range: None,
            active_column_filter: None,
        })
    }

    pub fn search(&self, query: &str, case_sensitive: bool, limit: usize) -> OfficeSearchPage {
        let capped_limit = limit.clamp(1, 200);
        let needle = if case_sensitive {
            query.to_owned()
        } else {
            query.to_lowercase()
        };
        let mut hits = Vec::new();
        let mut truncated = false;
        if !needle.is_empty() {
            'outer: for sheet in &self.sheets {
                for (r_idx, row) in sheet.rows.iter().enumerate() {
                    for (c_idx, cell) in row.iter().enumerate() {
                        let matched = if case_sensitive {
                            cell.contains(&needle)
                        } else {
                            cell.to_lowercase().contains(&needle)
                        };
                        if matched {
                            if hits.len() >= capped_limit {
                                truncated = true;
                                break 'outer;
                            }
                            let a1 = format_a1(r_idx as u32, c_idx as u32);
                            hits.push(OfficeSearchHit {
                                anchor: format!("{}!{a1}", sheet.name),
                                location_label: format!("{}!{a1}", sheet.name),
                                excerpt: cell.clone(),
                            });
                        }
                    }
                }
            }
        }
        OfficeSearchPage {
            doc_version: self.doc_version.clone(),
            hits,
            truncated,
        }
    }
}

pub fn format_a1(row: u32, col: u32) -> String {
    let mut n = col + 1;
    let mut letters = Vec::new();
    while n > 0 {
        let rem = ((n - 1) % 26) as u8;
        letters.push((b'A' + rem) as char);
        n = (n - 1) / 26;
    }
    let col_label: String = letters.into_iter().rev().collect();
    format!("{col_label}{}", row + 1)
}

fn parse_ods_tables(xml: &str) -> VibexResult<Vec<OdsSheet>> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();

    let mut sheets = Vec::new();
    let mut in_table = false;
    let mut current_sheet_name = String::new();
    let mut current_rows: Vec<Vec<String>> = Vec::new();
    let mut current_row: Vec<String> = Vec::new();
    let mut in_cell = false;
    let mut cell_repeat = 1usize;
    let mut cell_text = String::new();
    let mut truncated = false;

    loop {
        match reader.read_event_into(&mut buf).map_err(|_| {
            VibexError::validation(office_codes::XML_MALFORMED, "ODS content.xml is malformed")
        })? {
            Event::Start(event) => match local_name(event.name().as_ref()) {
                b"table" if !in_table => {
                    in_table = true;
                    truncated = false;
                    current_rows.clear();
                    current_sheet_name = attr_value(&event, b"name")
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| format!("Sheet{}", sheets.len() + 1));
                }
                b"table-row" if in_table => {
                    current_row.clear();
                }
                b"table-cell" if in_table => {
                    in_cell = true;
                    cell_text.clear();
                    cell_repeat = attr_value(&event, b"number-columns-repeated")
                        .and_then(|v| v.parse::<usize>().ok())
                        .unwrap_or(1)
                        .clamp(1, MAX_ODS_COLS_PER_ROW);
                }
                _ => {}
            },
            Event::Empty(event) if in_table => {
                if local_name(event.name().as_ref()) == b"table-cell" {
                    let repeat = attr_value(&event, b"number-columns-repeated")
                        .and_then(|v| v.parse::<usize>().ok())
                        .unwrap_or(1)
                        .clamp(1, MAX_ODS_COLS_PER_ROW);
                    for _ in 0..repeat {
                        if current_row.len() < MAX_ODS_COLS_PER_ROW {
                            current_row.push(String::new());
                        } else {
                            truncated = true;
                            break;
                        }
                    }
                }
            }
            Event::Text(event) if in_cell => {
                let text = event.decode().map_err(|_| {
                    VibexError::validation(
                        office_codes::XML_MALFORMED,
                        "ODS cell text encoding is invalid",
                    )
                })?;
                if !cell_text.is_empty() && !text.is_empty() {
                    cell_text.push(' ');
                }
                cell_text.push_str(text.trim());
            }
            Event::GeneralRef(reference) if in_cell => {
                cell_text.push_str(&validate_xml_general_reference(&reference)?);
            }
            Event::End(event) => match local_name(event.name().as_ref()) {
                b"table-cell" if in_cell => {
                    in_cell = false;
                    for _ in 0..cell_repeat {
                        if current_row.len() < MAX_ODS_COLS_PER_ROW {
                            current_row.push(cell_text.clone());
                        } else {
                            truncated = true;
                            break;
                        }
                    }
                }
                b"table-row" if in_table => {
                    while current_row.last().is_some_and(String::is_empty) {
                        current_row.pop();
                    }
                    if current_rows.len() < MAX_ODS_ROWS_PER_SHEET {
                        current_rows.push(current_row.clone());
                    } else if !current_row.is_empty() {
                        truncated = true;
                    }
                }
                b"table" if in_table => {
                    in_table = false;
                    while current_rows.last().is_some_and(Vec::is_empty) {
                        current_rows.pop();
                    }
                    if sheets.len() < MAX_ODS_SHEETS {
                        sheets.push(OdsSheet {
                            name: current_sheet_name.clone(),
                            rows: std::mem::take(&mut current_rows),
                            truncated,
                        });
                    }
                }
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }

    if sheets.is_empty() {
        sheets.push(OdsSheet {
            name: "Sheet1".to_owned(),
            rows: Vec::new(),
            truncated: false,
        });
    }

    Ok(sheets)
}

fn attr_value(event: &quick_xml::events::BytesStart<'_>, target_local: &[u8]) -> Option<String> {
    event
        .attributes()
        .flatten()
        .find(|attr| local_name(attr.key.as_ref()) == target_local)
        .and_then(|attr| {
            attr.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                .ok()
        })
        .map(|val| val.into_owned())
}

fn local_name(name: &[u8]) -> &[u8] {
    name.iter()
        .rposition(|byte| *byte == b':')
        .map_or(name, |idx| &name[idx + 1..])
}
