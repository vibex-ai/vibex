use std::collections::HashSet;
use std::fs::OpenOptions;
use std::io::{Cursor, Read};
use std::path::Path;

use quick_xml::Reader;
use quick_xml::events::{BytesRef, Event};
use vibex_core::{
    OFFICE_MAX_COMPACT_SOURCE_BYTES, OFFICE_MAX_COMPRESSION_RATIO, OFFICE_MAX_DECODED_ODS_BYTES,
    OFFICE_MAX_DECODED_OOXML_BYTES, OFFICE_MAX_ODS_ARCHIVE_ENTRIES,
    OFFICE_MAX_OOXML_ARCHIVE_ENTRIES, OFFICE_MAX_OOXML_SOURCE_BYTES, OFFICE_MAX_RENDER_PIXELS,
    OFFICE_MAX_RENDER_SIDE_PX, OFFICE_MAX_XML_DEPTH, OFFICE_MAX_XML_EVENTS, VibexError,
    VibexResult, office_codes,
};
use zip::ZipArchive;

const MAX_INITIAL_READ_CAPACITY_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArchiveBudget {
    pub max_source_bytes: usize,
    pub max_entries: usize,
    pub max_decoded_bytes: u64,
    pub max_compression_ratio: u64,
    pub max_xml_depth: usize,
    pub max_xml_events: usize,
}

impl ArchiveBudget {
    pub const fn ooxml() -> Self {
        Self {
            max_source_bytes: OFFICE_MAX_OOXML_SOURCE_BYTES,
            max_entries: OFFICE_MAX_OOXML_ARCHIVE_ENTRIES,
            max_decoded_bytes: OFFICE_MAX_DECODED_OOXML_BYTES,
            max_compression_ratio: OFFICE_MAX_COMPRESSION_RATIO,
            max_xml_depth: OFFICE_MAX_XML_DEPTH,
            max_xml_events: OFFICE_MAX_XML_EVENTS,
        }
    }

    pub const fn ods() -> Self {
        Self {
            max_source_bytes: OFFICE_MAX_COMPACT_SOURCE_BYTES,
            max_entries: OFFICE_MAX_ODS_ARCHIVE_ENTRIES,
            max_decoded_bytes: OFFICE_MAX_DECODED_ODS_BYTES,
            max_compression_ratio: OFFICE_MAX_COMPRESSION_RATIO,
            max_xml_depth: OFFICE_MAX_XML_DEPTH,
            max_xml_events: OFFICE_MAX_XML_EVENTS,
        }
    }
}

#[cfg(unix)]
const fn unix_o_nonblock_flag() -> i32 {
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    {
        0x0004
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        libc::O_NONBLOCK
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
        target_os = "linux",
        target_os = "android"
    )))]
    {
        0
    }
}

/// Safely reads an Office document from disk without blocking on FIFOs or
/// leaking filesystem paths into error messages or diagnostics.
pub fn read_office_source_file(path: impl AsRef<Path>, max_bytes: usize) -> VibexResult<Vec<u8>> {
    let path = path.as_ref();
    let pre_meta = std::fs::metadata(path).map_err(|_| {
        VibexError::storage(
            office_codes::SOURCE_READ_FAILED,
            "Office document metadata could not be read",
        )
    })?;
    if !pre_meta.is_file() {
        return Err(VibexError::validation(
            office_codes::SOURCE_NOT_REGULAR_FILE,
            "Office document source must be a regular file",
        ));
    }
    if !(1..=max_bytes as u64).contains(&pre_meta.len()) {
        return Err(VibexError::validation(
            office_codes::SOURCE_SIZE_INVALID,
            "Office document is empty or exceeds the source size budget",
        ));
    }

    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        let nonblock = unix_o_nonblock_flag();
        if nonblock != 0 {
            options.custom_flags(nonblock);
        }
    }
    let file = options.open(path).map_err(|_| {
        VibexError::storage(
            office_codes::SOURCE_READ_FAILED,
            "Office document could not be opened for reading",
        )
    })?;
    let opened_meta = file.metadata().map_err(|_| {
        VibexError::storage(
            office_codes::SOURCE_READ_FAILED,
            "Office document metadata could not be verified",
        )
    })?;
    if !opened_meta.is_file() {
        return Err(VibexError::validation(
            office_codes::SOURCE_NOT_REGULAR_FILE,
            "Office document source must be a regular file",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if (pre_meta.dev(), pre_meta.ino()) != (opened_meta.dev(), opened_meta.ino()) {
            return Err(VibexError::storage(
                office_codes::SOURCE_READ_FAILED,
                "Office document changed on disk while opening",
            ));
        }
    }
    if !(1..=max_bytes as u64).contains(&opened_meta.len()) {
        return Err(VibexError::validation(
            office_codes::SOURCE_SIZE_INVALID,
            "Office document is empty or exceeds the source size budget",
        ));
    }

    let initial_capacity = usize::try_from(opened_meta.len())
        .unwrap_or(MAX_INITIAL_READ_CAPACITY_BYTES)
        .min(MAX_INITIAL_READ_CAPACITY_BYTES);
    let mut bytes = Vec::with_capacity(initial_capacity);
    file.take(max_bytes as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| {
            VibexError::storage(
                office_codes::SOURCE_READ_FAILED,
                "Office document bytes could not be read",
            )
        })?;
    if !(1..=max_bytes).contains(&bytes.len()) {
        return Err(VibexError::validation(
            office_codes::SOURCE_SIZE_INVALID,
            "Office document is empty or exceeds the source size budget",
        ));
    }
    Ok(bytes)
}

/// Normalizes an archive entry name for path-traversal and duplicate-alias
/// enforcement. Rejects absolute paths, drive letters, NUL/control characters,
/// and `..` segments on both `/` and `\` separators.
pub fn normalize_archive_security_path(name: &str) -> Option<String> {
    if name.is_empty() || name.chars().any(char::is_control) {
        return None;
    }
    let normalized = name.replace('\\', "/");
    if normalized.starts_with('/') {
        return None;
    }
    if normalized.len() >= 2 && normalized.as_bytes()[1] == b':' {
        return None;
    }
    let mut segments = Vec::new();
    for segment in normalized.split('/') {
        match segment {
            "" | "." => {}
            ".." => return None,
            valid => segments.push(valid),
        }
    }
    if segments.is_empty() {
        return None;
    }
    Some(segments.join("/").to_ascii_lowercase())
}

/// Preflights and extracts all non-directory entries of an OOXML or `.ods` ZIP
/// archive, enforcing source size, entry count, path safety, duplicate normalized
/// OPC aliases, compression ratios, cumulative inflated bytes, and XML entity/DTD/depth budgets.
pub fn preflight_and_extract_zip_parts(
    bytes: &[u8],
    budget: ArchiveBudget,
) -> VibexResult<Vec<(String, Vec<u8>)>> {
    if bytes.is_empty() || bytes.len() > budget.max_source_bytes {
        return Err(VibexError::validation(
            office_codes::SOURCE_SIZE_INVALID,
            "Office archive is empty or exceeds the maximum source size budget",
        ));
    }

    let mut archive = ZipArchive::new(Cursor::new(bytes)).map_err(|_| {
        VibexError::validation(
            office_codes::ARCHIVE_INVALID,
            "Office archive is not a valid ZIP container",
        )
    })?;

    if archive.is_empty() || archive.len() > budget.max_entries {
        return Err(VibexError::validation(
            office_codes::ARCHIVE_ENTRY_COUNT_INVALID,
            "Office archive entry count is outside the permitted budget",
        ));
    }

    let mut parts = Vec::with_capacity(archive.len());
    let mut seen_paths = HashSet::with_capacity(archive.len());
    let mut total_decoded: u64 = 0;
    let mut total_xml_events: usize = 0;

    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|_| {
            VibexError::validation(
                office_codes::ARCHIVE_INVALID,
                "Office archive entry header is unreadable",
            )
        })?;
        let raw_name = entry
            .name()
            .map_err(|_| {
                VibexError::validation(
                    office_codes::ARCHIVE_PATH_INVALID,
                    "Office archive entry name is not valid UTF-8",
                )
            })?
            .into_owned();

        if entry.is_dir() {
            let trimmed = raw_name.trim_end_matches(['/', '\\']);
            if !trimmed.is_empty() && normalize_archive_security_path(trimmed).is_none() {
                return Err(VibexError::validation(
                    office_codes::ARCHIVE_PATH_INVALID,
                    "Office archive directory entry path is unsafe",
                ));
            }
            continue;
        }

        let Some(security_path) = normalize_archive_security_path(&raw_name) else {
            return Err(VibexError::validation(
                office_codes::ARCHIVE_PATH_INVALID,
                "Office archive contains a traversal or absolute entry path",
            ));
        };
        if !seen_paths.insert(security_path.clone()) {
            return Err(VibexError::validation(
                office_codes::ARCHIVE_PATH_INVALID,
                "Office archive contains duplicate normalized OPC part names",
            ));
        }

        let declared = entry.size();
        let compressed = entry.compressed_size();
        if declared > budget.max_decoded_bytes {
            return Err(VibexError::capability(
                office_codes::ARCHIVE_DECODED_SIZE_EXCEEDED,
                "Office archive entry exceeds the decoded byte budget",
            ));
        }
        if compressed > 0 && declared / compressed.max(1) > budget.max_compression_ratio {
            return Err(VibexError::capability(
                office_codes::ARCHIVE_ZIP_BOMB,
                "Office archive entry exceeds the maximum compression ratio budget",
            ));
        }

        let remaining = budget.max_decoded_bytes.saturating_sub(total_decoded);
        let initial_cap = usize::try_from(
            declared
                .min(compressed.max(1))
                .min(remaining)
                .min(MAX_INITIAL_READ_CAPACITY_BYTES as u64),
        )
        .unwrap_or(0);

        let mut buf = Vec::with_capacity(initial_cap);
        entry
            .by_ref()
            .take(remaining.saturating_add(1))
            .read_to_end(&mut buf)
            .map_err(|_| {
                VibexError::validation(
                    office_codes::ARCHIVE_INVALID,
                    "Office archive entry decompression failed",
                )
            })?;

        let actual_len = buf.len() as u64;
        if actual_len > remaining {
            return Err(VibexError::capability(
                office_codes::ARCHIVE_DECODED_SIZE_EXCEEDED,
                "Office archive total inflated bytes exceed the decoded budget",
            ));
        }
        if (compressed == 0 && actual_len > 0)
            || (compressed > 0 && actual_len / compressed.max(1) > budget.max_compression_ratio)
        {
            return Err(VibexError::capability(
                office_codes::ARCHIVE_ZIP_BOMB,
                "Office archive entry decompression exceeded the compression ratio budget",
            ));
        }
        total_decoded = total_decoded.saturating_add(actual_len);

        if is_xml_like_part(&security_path) {
            preflight_xml_part(&buf, &budget, &mut total_xml_events)?;
        }

        parts.push((raw_name, buf));
    }

    if parts.is_empty() {
        return Err(VibexError::validation(
            office_codes::ARCHIVE_ENTRY_COUNT_INVALID,
            "Office archive contains no file entries",
        ));
    }

    Ok(parts)
}

fn is_xml_like_part(lower_path: &str) -> bool {
    lower_path.ends_with(".xml") || lower_path.ends_with(".rels") || lower_path.ends_with(".vml")
}

/// Validates XML structure, nesting depth, total event count, DTD absence, and
/// general entity safety without leaking XML contents on failure.
pub fn preflight_xml_part(
    xml_bytes: &[u8],
    budget: &ArchiveBudget,
    total_events: &mut usize,
) -> VibexResult<()> {
    let mut reader = Reader::from_reader(xml_bytes);
    reader.config_mut().check_end_names = true;
    let mut buf = Vec::with_capacity(1024);
    let mut depth = 0usize;

    loop {
        *total_events = total_events.saturating_add(1);
        if *total_events > budget.max_xml_events {
            return Err(VibexError::capability(
                office_codes::XML_EVENT_LIMIT_EXCEEDED,
                "Office XML event count exceeded the package parse budget",
            ));
        }

        let event = reader.read_event_into(&mut buf).map_err(|_| {
            VibexError::validation(office_codes::XML_MALFORMED, "Office XML part is malformed")
        })?;

        match event {
            Event::Start(_) => {
                depth = depth.saturating_add(1);
                if depth > budget.max_xml_depth {
                    return Err(VibexError::capability(
                        office_codes::XML_DEPTH_EXCEEDED,
                        "Office XML nesting depth exceeded the maximum budget",
                    ));
                }
            }
            Event::End(_) => {
                depth = depth.saturating_sub(1);
            }
            Event::DocType(_) => {
                return Err(VibexError::capability(
                    office_codes::XML_DOCTYPE_UNSUPPORTED,
                    "Office XML document type declarations (DTD) are unsupported",
                ));
            }
            Event::GeneralRef(reference) => {
                validate_xml_general_reference(&reference)?;
            }
            Event::Eof if depth != 0 => {
                return Err(VibexError::validation(
                    office_codes::XML_MALFORMED,
                    "Office XML part ended with unclosed elements",
                ));
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    Ok(())
}

pub fn validate_xml_general_reference(reference: &BytesRef<'_>) -> VibexResult<String> {
    if let Some(ch) = reference.resolve_char_ref().map_err(|_| {
        VibexError::capability(
            office_codes::XML_ENTITY_UNSUPPORTED,
            "Office XML contains an invalid character reference",
        )
    })? {
        return Ok(ch.to_string());
    }
    let name = reference.decode().map_err(|_| {
        VibexError::validation(
            office_codes::XML_MALFORMED,
            "Office XML entity reference encoding is invalid",
        )
    })?;
    match name.as_ref() {
        "amp" => Ok("&".to_owned()),
        "lt" => Ok("<".to_owned()),
        "gt" => Ok(">".to_owned()),
        "apos" => Ok("'".to_owned()),
        "quot" => Ok("\"".to_owned()),
        _ => Err(VibexError::capability(
            office_codes::XML_ENTITY_UNSUPPORTED,
            "Office XML custom general entities are unsupported",
        )),
    }
}

/// Validates requested raster dimensions before allocating RGBA surfaces.
pub fn validate_render_dimensions(width_px: u32, height_px: u32) -> VibexResult<()> {
    if width_px == 0
        || height_px == 0
        || width_px > OFFICE_MAX_RENDER_SIDE_PX
        || height_px > OFFICE_MAX_RENDER_SIDE_PX
        || u64::from(width_px) * u64::from(height_px) > OFFICE_MAX_RENDER_PIXELS
    {
        return Err(VibexError::capability(
            office_codes::RENDER_EXCEEDS_BUDGET,
            "Requested Office page raster dimensions exceed the 4096px / 16MP budget",
        ));
    }
    Ok(())
}

pub fn validate_render_scale(scale: f32) -> VibexResult<f32> {
    if !scale.is_finite() || scale <= 0.0 || scale > 4.0 {
        return Err(VibexError::validation(
            office_codes::RENDER_EXCEEDS_BUDGET,
            "Office render scale must be finite and within (0.0, 4.0]",
        ));
    }
    Ok(scale)
}
