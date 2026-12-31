use vibex_core::{OfficeEngineFamily, VibexError, office_codes};

/// Constructs a redacted validation error carrying only safe scalar diagnostics.
pub fn office_validation_error(code: &'static str, message: &'static str) -> VibexError {
    VibexError::validation(code, message)
}

/// Constructs a redacted capability refusal error.
pub fn office_capability_error(code: &'static str, message: &'static str) -> VibexError {
    VibexError::capability(code, message)
}

/// Constructs a redacted process/worker error.
pub fn office_process_error(code: &'static str, message: &'static str) -> VibexError {
    VibexError::process(code, message)
}

/// Constructs a redacted storage error without embedding filesystem paths.
pub fn office_storage_error(code: &'static str, message: &'static str) -> VibexError {
    VibexError::storage(code, message)
}

/// Constructs a redacted conflict error.
pub fn office_conflict_error(code: &'static str, message: &'static str) -> VibexError {
    VibexError::conflict(code, message)
}

/// Maps `betteroffice_docx::Error` to a redacted `VibexError` without leaking
/// document text, XML snippets, or filesystem paths.
pub fn map_docx_error(error: &betteroffice_docx::Error) -> VibexError {
    let raw = error.to_string().to_ascii_lowercase();
    classify_redacted_engine_failure(OfficeEngineFamily::Docx, &raw)
}

/// Maps `betteroffice_xlsx::Error` to a redacted `VibexError` without leaking
/// cell formulas, sheet names, or filesystem paths.
pub fn map_xlsx_error(error: &betteroffice_xlsx::Error) -> VibexError {
    let raw = error.to_string().to_ascii_lowercase();
    classify_redacted_engine_failure(OfficeEngineFamily::Xlsx, &raw)
}

/// Maps `betteroffice_pptx::Error` to a redacted `VibexError` without leaking
/// slide text, shape identifiers, or filesystem paths.
pub fn map_pptx_error(error: &betteroffice_pptx::Error) -> VibexError {
    let raw = error.to_string().to_ascii_lowercase();
    classify_redacted_engine_failure(OfficeEngineFamily::Pptx, &raw)
}

fn classify_redacted_engine_failure(engine: OfficeEngineFamily, lowered: &str) -> VibexError {
    let base = if lowered.contains("doctype") || lowered.contains("dtd") {
        VibexError::capability(
            office_codes::XML_DOCTYPE_UNSUPPORTED,
            "Office XML document type declarations are unsupported",
        )
    } else if lowered.contains("entity") {
        VibexError::capability(
            office_codes::XML_ENTITY_UNSUPPORTED,
            "Office XML custom entity references are unsupported",
        )
    } else if lowered.contains("depth") || lowered.contains("nesting") {
        VibexError::capability(
            office_codes::XML_DEPTH_EXCEEDED,
            "Office XML exceeds the maximum nesting depth budget",
        )
    } else if lowered.contains("inflated size exceeds")
        || lowered.contains("decompression")
        || lowered.contains("uncompressed")
    {
        VibexError::capability(
            office_codes::ARCHIVE_DECODED_SIZE_EXCEEDED,
            "Office archive exceeds the decoded byte budget",
        )
    } else if lowered.contains("entry count exceeds") {
        VibexError::validation(
            office_codes::ARCHIVE_ENTRY_COUNT_INVALID,
            "Office archive entry count exceeds the maximum budget",
        )
    } else if lowered.contains("unsafe zip entry path")
        || lowered.contains("duplicate normalized zip entry path")
    {
        VibexError::validation(
            office_codes::ARCHIVE_PATH_INVALID,
            "Office archive contains an unsafe or duplicate entry path",
        )
    } else if lowered.contains("render")
        && (lowered.contains("too large")
            || lowered.contains("exceed")
            || lowered.contains("pixel")
            || lowered.contains("dimension"))
    {
        VibexError::capability(
            office_codes::RENDER_EXCEEDS_BUDGET,
            "Office page render dimensions exceed the rasterization budget",
        )
    } else if lowered.contains("out of range")
        || lowered.contains("out of bounds")
        || lowered.contains("not found")
    {
        VibexError::validation(
            office_codes::TARGET_OUT_OF_BOUNDS,
            "Requested Office document target is out of bounds",
        )
    } else if lowered.contains("stale") || lowered.contains("version") {
        VibexError::conflict(
            office_codes::STALE_VERSION,
            "Office document version changed before the edit was applied",
        )
    } else if lowered.contains("bad zip") || lowered.contains("zip") {
        VibexError::validation(
            office_codes::ARCHIVE_INVALID,
            "Office archive structure is invalid",
        )
    } else if lowered.contains("xml") || lowered.contains("parse") || lowered.contains("malformed")
    {
        VibexError::validation(office_codes::XML_MALFORMED, "Office XML part is malformed")
    } else {
        VibexError::capability(
            office_codes::EDIT_REFUSED,
            "Office engine refused the requested operation to preserve document fidelity",
        )
    };

    base.with_diagnostic("engine", engine.as_str())
}
