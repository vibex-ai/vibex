use betteroffice_metafile::{ReplayBudget, is_metafile, is_wmf, to_svg_with_limits};
use vibex_core::{
    OFFICE_MAX_COMPACT_SOURCE_BYTES, OFFICE_MAX_METAFILE_SVG_BYTES, OfficeMetafileKind,
    OfficeMetafilePayload, OfficeMetafileSummary, VibexError, VibexResult, office_codes,
};

/// Inspects whether `bytes` start with a recognized Windows EMF, EMF+, or WMF header.
pub fn is_supported_metafile(bytes: &[u8]) -> bool {
    is_metafile(bytes)
}

/// Replays a bounded EMF, EMF+, or WMF byte slice into a self-contained,
/// script-free SVG payload governed by `ReplayBudget::default()` and an 8 MiB
/// SVG output ceiling.
pub fn convert_metafile_to_svg(bytes: &[u8]) -> VibexResult<OfficeMetafilePayload> {
    if bytes.is_empty() || bytes.len() > OFFICE_MAX_COMPACT_SOURCE_BYTES {
        return Err(VibexError::validation(
            office_codes::SOURCE_SIZE_INVALID,
            "Metafile is empty or exceeds the 32 MiB source size budget",
        ));
    }
    if !is_metafile(bytes) {
        return Err(VibexError::validation(
            office_codes::METAFILE_INVALID,
            "Input bytes do not carry a valid EMF or WMF header",
        ));
    }

    let kind = if is_wmf(bytes) {
        OfficeMetafileKind::Wmf
    } else {
        OfficeMetafileKind::Emf
    };

    let mut budget = ReplayBudget::default();
    let mut remaining_svg_bytes = OFFICE_MAX_METAFILE_SVG_BYTES;
    let svg =
        to_svg_with_limits(bytes, &mut budget, &mut remaining_svg_bytes).map_err(|refusal| {
            let lowered = refusal.0.to_ascii_lowercase();
            if lowered.contains("exceed") || lowered.contains("limit") || lowered.contains("more") {
                VibexError::capability(
                    office_codes::METAFILE_EXCEEDS_BUDGET,
                    "Metafile replay or SVG output exceeded the safety budget",
                )
            } else {
                VibexError::validation(
                    office_codes::METAFILE_INVALID,
                    "Metafile stream is malformed or unsupported",
                )
            }
        })?;

    if svg.markup.len() > OFFICE_MAX_METAFILE_SVG_BYTES {
        return Err(VibexError::capability(
            office_codes::METAFILE_EXCEEDS_BUDGET,
            "Metafile SVG output exceeded the 8 MiB safety budget",
        ));
    }

    verify_script_free_self_contained_svg(&svg.markup)?;

    let width_px = sanitize_dimension_px(svg.width);
    let height_px = sanitize_dimension_px(svg.height);
    let omitted_records: u64 = svg
        .omissions
        .iter()
        .map(|omission| omission.count as u64)
        .sum();

    Ok(OfficeMetafilePayload {
        kind,
        width_px,
        height_px,
        svg_bytes: svg.markup.into_bytes(),
        omitted_records,
    })
}

pub fn summarize_metafile(payload: &OfficeMetafilePayload) -> OfficeMetafileSummary {
    OfficeMetafileSummary {
        kind: payload.kind,
        width_px: payload.width_px,
        height_px: payload.height_px,
        omitted_records: payload.omitted_records,
    }
}

fn sanitize_dimension_px(dim: f64) -> u32 {
    if !dim.is_finite() || dim <= 0.0 {
        1
    } else {
        dim.ceil().clamp(1.0, 16_384.0) as u32
    }
}

/// Defense-in-depth verification ensuring generated SVG markup never carries
/// executable scripts, inline event handlers, `<style>` blocks, or external
/// network references.
pub fn verify_script_free_self_contained_svg(markup: &str) -> VibexResult<()> {
    let trimmed = markup.trim();
    if !trimmed.starts_with("<svg") || !trimmed.ends_with("</svg>") {
        return Err(VibexError::validation(
            office_codes::METAFILE_INVALID,
            "Metafile converter did not produce a valid root <svg> element",
        ));
    }

    let lowered = trimmed
        .to_ascii_lowercase()
        .replace("xmlns=\"http://www.w3.org/2000/svg\"", "")
        .replace("xmlns:xlink=\"http://www.w3.org/1999/xlink\"", "");

    const FORBIDDEN_PATTERNS: &[&str] = &[
        "<script",
        "</script",
        "<style",
        "<foreignobject",
        "javascript:",
        "vbscript:",
        "http://",
        "https://",
        "onload=",
        "onerror=",
        "onclick=",
    ];

    for pattern in FORBIDDEN_PATTERNS {
        if lowered.contains(pattern) {
            return Err(VibexError::capability(
                office_codes::METAFILE_INVALID,
                "Metafile SVG output contained disallowed active or external content",
            ));
        }
    }
    Ok(())
}
