use std::collections::BTreeMap;

use betteroffice_docx::{Document, get_paragraph_text};
use betteroffice_pptx::Presentation;
use betteroffice_xlsx::{CalculationOptions, SheetId, Workbook};
use vibex_core::{
    OfficeEngineFamily, OfficeGitDiffSummary, OfficeProposalChangeHunk, VibexError, VibexResult,
    office_codes,
};

use crate::error::{map_docx_error, map_pptx_error, map_xlsx_error};
use crate::variants::{DetectedOfficeFormat, prepare_ooxml_engine_bytes, sniff_office_bytes};
use crate::verify::verify_ooxml_round_trip;

const MAX_DIFF_HUNKS: usize = 256;

/// Computes a structured semantic and OPC-part diff between two revisions of
/// the same OOXML document family (`base_bytes` vs `revised_bytes`).
pub fn diff_office_revisions(
    base_bytes: &[u8],
    revised_bytes: &[u8],
) -> VibexResult<OfficeGitDiffSummary> {
    let base_detected = sniff_office_bytes(base_bytes, None)?;
    let rev_detected = sniff_office_bytes(revised_bytes, None)?;

    let (DetectedOfficeFormat::Ooxml(base_pkg), DetectedOfficeFormat::Ooxml(rev_pkg)) =
        (base_detected, rev_detected)
    else {
        return Err(VibexError::capability(
            office_codes::EXPORT_UNSUPPORTED,
            "Semantic Office revision diff requires OOXML packages on both sides",
        ));
    };

    if base_pkg.engine != rev_pkg.engine {
        return Err(VibexError::validation(
            office_codes::FORMAT_UNRECOGNIZED,
            "Cannot diff two OOXML revisions belonging to different engine families",
        ));
    }

    let part_audit =
        verify_ooxml_round_trip(base_bytes, revised_bytes, rev_pkg.engine, Vec::new())?;

    let (base_clean, _) = prepare_ooxml_engine_bytes(base_bytes, &base_pkg, false)?;
    let (rev_clean, _) = prepare_ooxml_engine_bytes(revised_bytes, &rev_pkg, false)?;

    match rev_pkg.engine {
        OfficeEngineFamily::Docx => diff_docx(&base_clean, &rev_clean, part_audit),
        OfficeEngineFamily::Xlsx => diff_xlsx(&base_clean, &rev_clean, part_audit),
        OfficeEngineFamily::Pptx => diff_pptx(&base_clean, &rev_clean, part_audit),
        other => Err(VibexError::capability(
            office_codes::EXPORT_UNSUPPORTED,
            format!("Semantic diff is unsupported for {}", other.as_str()),
        )),
    }
}

fn diff_docx(
    base_bytes: &[u8],
    rev_bytes: &[u8],
    part_audit: vibex_core::OfficeVerifyReport,
) -> VibexResult<OfficeGitDiffSummary> {
    let opts = betteroffice_docx::OpenOptions {
        font_source: betteroffice_fonts::FontSource::Backstop,
        ..Default::default()
    };
    let base_doc =
        Document::open_with_options(base_bytes, &opts).map_err(|e| map_docx_error(&e))?;
    let rev_doc = Document::open_with_options(rev_bytes, &opts).map_err(|e| map_docx_error(&e))?;

    let base_paras: Vec<String> = base_doc
        .paragraphs()
        .into_iter()
        .map(get_paragraph_text)
        .collect();
    let rev_paras: Vec<String> = rev_doc
        .paragraphs()
        .into_iter()
        .map(get_paragraph_text)
        .collect();

    let max_len = base_paras.len().max(rev_paras.len());
    let mut changed_anchors = Vec::new();
    for idx in 0..max_len {
        let before = base_paras.get(idx).cloned().unwrap_or_default();
        let after = rev_paras.get(idx).cloned().unwrap_or_default();
        if before != after {
            changed_anchors.push(OfficeProposalChangeHunk {
                anchor: format!("p{idx}"),
                before_excerpt: truncate(&before, 160),
                after_excerpt: truncate(&after, 160),
            });
            if changed_anchors.len() >= MAX_DIFF_HUNKS {
                break;
            }
        }
    }

    Ok(OfficeGitDiffSummary {
        engine: OfficeEngineFamily::Docx,
        changed_anchors,
        recalculated_deltas: Vec::new(),
        affected_slides: Vec::new(),
        untouched_identical_parts: part_audit.untouched_identical_parts,
        modified_parts: part_audit.modified_parts,
    })
}

fn diff_xlsx(
    base_bytes: &[u8],
    rev_bytes: &[u8],
    part_audit: vibex_core::OfficeVerifyReport,
) -> VibexResult<OfficeGitDiffSummary> {
    let base_wb = Workbook::open_recalculated(base_bytes, CalculationOptions::default())
        .map_err(|e| map_xlsx_error(&e))?;
    let rev_wb = Workbook::open_recalculated(rev_bytes, CalculationOptions::default())
        .map_err(|e| map_xlsx_error(&e))?;

    let mut changed_anchors = Vec::new();
    let mut recalculated_deltas = Vec::new();

    let max_sheets = base_wb.sheet_count().max(rev_wb.sheet_count());
    for s_idx in 0..max_sheets {
        let sheet_id = SheetId(s_idx as u32);
        let base_sheet = base_wb.sheet(sheet_id).ok();
        let rev_sheet = rev_wb.sheet(sheet_id).ok();
        let sheet_name = rev_sheet
            .map(|s| s.name.as_str())
            .or_else(|| base_sheet.map(|s| s.name.as_str()))
            .unwrap_or("Sheet");

        let mut base_cells = BTreeMap::new();
        if let Some(s) = base_sheet {
            for (cell_ref, cell) in s.iter_cells() {
                let shown = base_wb
                    .cell(sheet_id, cell_ref)
                    .map(|c| (c.input, c.is_formula))
                    .unwrap_or_default();
                base_cells.insert(
                    (cell_ref.row, cell_ref.col),
                    (shown, format!("{:?}", cell.value)),
                );
            }
        }

        let mut rev_cells = BTreeMap::new();
        if let Some(s) = rev_sheet {
            for (cell_ref, cell) in s.iter_cells() {
                let shown = rev_wb
                    .cell(sheet_id, cell_ref)
                    .map(|c| (c.input, c.is_formula))
                    .unwrap_or_default();
                rev_cells.insert(
                    (cell_ref.row, cell_ref.col),
                    (shown, format!("{:?}", cell.value)),
                );
            }
        }

        let mut all_coords: Vec<(u32, u32)> = base_cells.keys().copied().collect();
        for coord in rev_cells.keys().copied() {
            if !base_cells.contains_key(&coord) {
                all_coords.push(coord);
            }
        }
        all_coords.sort_unstable();

        for (row, col) in all_coords {
            let a1 = crate::ods_fallback::format_a1(row, col);
            let anchor = format!("{sheet_name}!{a1}");
            let b_entry = base_cells.get(&(row, col));
            let r_entry = rev_cells.get(&(row, col));
            let b_input = b_entry.map(|((inp, _), _)| inp.as_str()).unwrap_or("");
            let r_input = r_entry.map(|((inp, _), _)| inp.as_str()).unwrap_or("");
            let b_val = b_entry.map(|(_, val)| val.as_str()).unwrap_or("");
            let r_val = r_entry.map(|(_, val)| val.as_str()).unwrap_or("");

            if b_input != r_input {
                if changed_anchors.len() < MAX_DIFF_HUNKS {
                    changed_anchors.push(OfficeProposalChangeHunk {
                        anchor,
                        before_excerpt: truncate(b_input, 120),
                        after_excerpt: truncate(r_input, 120),
                    });
                }
            } else if b_val != r_val && recalculated_deltas.len() < MAX_DIFF_HUNKS {
                recalculated_deltas.push(OfficeProposalChangeHunk {
                    anchor,
                    before_excerpt: truncate(b_val, 120),
                    after_excerpt: truncate(r_val, 120),
                });
            }
        }
    }

    Ok(OfficeGitDiffSummary {
        engine: OfficeEngineFamily::Xlsx,
        changed_anchors,
        recalculated_deltas,
        affected_slides: Vec::new(),
        untouched_identical_parts: part_audit.untouched_identical_parts,
        modified_parts: part_audit.modified_parts,
    })
}

fn diff_pptx(
    base_bytes: &[u8],
    rev_bytes: &[u8],
    part_audit: vibex_core::OfficeVerifyReport,
) -> VibexResult<OfficeGitDiffSummary> {
    let base_pres = Presentation::open(base_bytes).map_err(|e| map_pptx_error(&e))?;
    let rev_pres = Presentation::open(rev_bytes).map_err(|e| map_pptx_error(&e))?;

    let base_snap = base_pres.snapshot().map_err(|e| map_pptx_error(&e))?;
    let rev_snap = rev_pres.snapshot().map_err(|e| map_pptx_error(&e))?;

    let max_slides = base_snap.slides.len().max(rev_snap.slides.len());
    let mut changed_anchors = Vec::new();
    let mut affected_slides = Vec::new();

    for idx in 0..max_slides {
        let b_slide = base_snap.slides.get(idx);
        let r_slide = rev_snap.slides.get(idx);
        if b_slide != r_slide {
            affected_slides.push(idx);
            if changed_anchors.len() < MAX_DIFF_HUNKS {
                let b_text = b_slide.map(summarize_slide_text).unwrap_or_default();
                let r_text = r_slide.map(summarize_slide_text).unwrap_or_default();
                changed_anchors.push(OfficeProposalChangeHunk {
                    anchor: format!("slide-{}", idx + 1),
                    before_excerpt: truncate(&b_text, 160),
                    after_excerpt: truncate(&r_text, 160),
                });
            }
        }
    }

    Ok(OfficeGitDiffSummary {
        engine: OfficeEngineFamily::Pptx,
        changed_anchors,
        recalculated_deltas: Vec::new(),
        affected_slides,
        untouched_identical_parts: part_audit.untouched_identical_parts,
        modified_parts: part_audit.modified_parts,
    })
}

fn summarize_slide_text(slide: &betteroffice_pptx::SlideSnapshot) -> String {
    let mut pieces = Vec::new();
    for shape in &slide.shapes {
        for story in &shape.text_stories {
            for para in &story.paragraphs {
                let line: String = para.runs.iter().map(|r| r.text.as_str()).collect();
                if !line.trim().is_empty() {
                    pieces.push(line.trim().to_owned());
                }
            }
        }
    }
    pieces.join(" | ")
}

fn truncate(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}...")
    } else {
        head
    }
}
