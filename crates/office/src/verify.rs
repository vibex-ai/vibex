use std::collections::BTreeMap;

use vibex_core::{OfficeEngineFamily, OfficeVerifyReport, VibexResult};

use crate::error::{map_docx_error, map_pptx_error, map_xlsx_error};
use crate::limits::{ArchiveBudget, preflight_and_extract_zip_parts};

/// Audits a saved OOXML package against its original source archive:
/// 1. Preflights every ZIP entry and XML part of `saved_bytes` under `ArchiveBudget::ooxml()`.
/// 2. Compares normalized OPC part byte identity against `source_bytes` to measure
///    untouched part preservation, modified parts, added parts, and removed parts.
/// 3. Reopens `saved_bytes` through the authoritative family engine to guarantee
///    valid round-trip deserialization.
pub fn verify_ooxml_round_trip(
    source_bytes: &[u8],
    saved_bytes: &[u8],
    engine: OfficeEngineFamily,
    warnings: Vec<String>,
) -> VibexResult<OfficeVerifyReport> {
    let source_parts = preflight_and_extract_zip_parts(source_bytes, ArchiveBudget::ooxml())?;
    let saved_parts = preflight_and_extract_zip_parts(saved_bytes, ArchiveBudget::ooxml())?;

    let source_map: BTreeMap<String, &[u8]> = source_parts
        .iter()
        .map(|(path, data)| (normalize_opc_part_key(path), data.as_slice()))
        .collect();
    let saved_map: BTreeMap<String, &[u8]> = saved_parts
        .iter()
        .map(|(path, data)| (normalize_opc_part_key(path), data.as_slice()))
        .collect();

    let mut untouched_identical_parts = 0usize;
    let mut modified_parts = Vec::new();
    let mut removed_parts = Vec::new();
    let mut added_parts = Vec::new();

    for (part, src_bytes) in &source_map {
        match saved_map.get(part) {
            Some(dst_bytes) if dst_bytes == src_bytes => {
                untouched_identical_parts += 1;
            }
            Some(_) => {
                modified_parts.push(part.clone());
            }
            None => {
                removed_parts.push(part.clone());
            }
        }
    }

    for part in saved_map.keys() {
        if !source_map.contains_key(part) {
            added_parts.push(part.clone());
        }
    }

    // Reopen check in the matching engine family.
    match engine {
        OfficeEngineFamily::Docx => {
            let options = betteroffice_docx::OpenOptions {
                font_source: betteroffice_fonts::FontSource::Backstop,
                ..Default::default()
            };
            let _ = betteroffice_docx::Document::open_with_options(saved_bytes, &options)
                .map_err(|e| map_docx_error(&e))?;
        }
        OfficeEngineFamily::Xlsx => {
            let _ = betteroffice_xlsx::Workbook::open_for_read(saved_bytes)
                .map_err(|e| map_xlsx_error(&e))?;
        }
        OfficeEngineFamily::Pptx => {
            let _ = betteroffice_pptx::Presentation::open(saved_bytes)
                .map_err(|e| map_pptx_error(&e))?;
        }
        _ => {}
    }

    Ok(OfficeVerifyReport {
        passed: true,
        total_source_parts: source_map.len(),
        untouched_identical_parts,
        modified_parts,
        added_parts,
        removed_parts,
        warnings,
    })
}

fn normalize_opc_part_key(path: &str) -> String {
    path.trim_start_matches(['/', '\\'])
        .replace('\\', "/")
        .to_ascii_lowercase()
}
