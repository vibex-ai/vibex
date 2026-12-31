use std::path::Path;

use betteroffice_opc::{
    DocumentKind, detect_package_kind, parse_content_types, rezip_parts_preserving,
    sanitize_package, unzip_parts,
};
use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, Writer};
use vibex_core::{
    OfficeAccessMode, OfficeEngineFamily, OfficeMetafileKind, OfficeVariantRole, VibexError,
    VibexResult, office_codes,
};

use crate::limits::{ArchiveBudget, preflight_and_extract_zip_parts};
use crate::metafile::is_supported_metafile;

const OLE2_CFB_MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
const ZIP_LOCAL_MAGIC: [u8; 4] = [b'P', b'K', 0x03, 0x04];
const ZIP_EMPTY_MAGIC: [u8; 4] = [b'P', b'K', 0x05, 0x06];

const DOCX_MAIN_CONTENT_TYPE: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml";
const XLSX_MAIN_CONTENT_TYPE: &str =
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml";
const PPTX_MAIN_CONTENT_TYPE: &str =
    "application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedOoxmlPackage {
    pub detected_extension: String,
    pub engine: OfficeEngineFamily,
    pub role: OfficeVariantRole,
    pub access_mode: OfficeAccessMode,
    pub is_macro_package: bool,
    pub is_signed_package: bool,
    pub main_part_path: Option<String>,
    pub authored_main_content_type: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DetectedOfficeFormat {
    Ooxml(DetectedOoxmlPackage),
    Metafile {
        kind: OfficeMetafileKind,
        detected_extension: String,
    },
    OdsReadOnly,
    VsdxReserved {
        detected_extension: String,
    },
    LegacyUnsupported {
        detected_extension: String,
        reason_code: &'static str,
    },
}

/// Content-sniffs raw document bytes using magic headers and OPC
/// `[Content_Types].xml` + `_rels/.rels` inspection. Filename extensions are
/// treated strictly as fallback hints for unrecognized legacy binary containers
/// and are never trusted to bypass macro or format policies.
pub fn sniff_office_bytes(
    bytes: &[u8],
    path_hint: Option<&Path>,
) -> VibexResult<DetectedOfficeFormat> {
    if bytes.is_empty() {
        return Err(VibexError::validation(
            office_codes::SOURCE_SIZE_INVALID,
            "Office document source is empty",
        ));
    }

    let hint_ext = path_hint
        .and_then(Path::extension)
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase());

    if bytes.starts_with(&OLE2_CFB_MAGIC) {
        let ext = match hint_ext.as_deref() {
            Some("doc" | "dot") => "doc",
            Some("xls" | "xlt") => "xls",
            Some("ppt" | "pot" | "pps") => "ppt",
            _ => "ole2",
        };
        return Ok(DetectedOfficeFormat::LegacyUnsupported {
            detected_extension: ext.to_owned(),
            reason_code: office_codes::LEGACY_BINARY_UNSUPPORTED,
        });
    }

    if is_supported_metafile(bytes) {
        let kind = if betteroffice_metafile::is_wmf(bytes) {
            OfficeMetafileKind::Wmf
        } else {
            OfficeMetafileKind::Emf
        };
        let detected_extension = match kind {
            OfficeMetafileKind::Emf => "emf".to_owned(),
            OfficeMetafileKind::Wmf => "wmf".to_owned(),
        };
        return Ok(DetectedOfficeFormat::Metafile {
            kind,
            detected_extension,
        });
    }

    if bytes.starts_with(&ZIP_LOCAL_MAGIC) || bytes.starts_with(&ZIP_EMPTY_MAGIC) {
        if looks_like_ods_archive(bytes) {
            let _ = preflight_and_extract_zip_parts(bytes, ArchiveBudget::ods())?;
            return Ok(DetectedOfficeFormat::OdsReadOnly);
        }

        let parts = preflight_and_extract_zip_parts(bytes, ArchiveBudget::ooxml())?;
        if is_xlsb_package(&parts) {
            return Ok(DetectedOfficeFormat::LegacyUnsupported {
                detected_extension: "xlsb".to_owned(),
                reason_code: office_codes::LEGACY_BINARY_UNSUPPORTED,
            });
        }

        let kind = detect_package_kind(&parts).map_err(|_| {
            VibexError::validation(
                office_codes::FORMAT_UNRECOGNIZED,
                "ZIP container does not declare a recognized OOXML main document part",
            )
        })?;

        return classify_ooxml_kind(kind, &parts);
    }

    if let Some(ext @ ("doc" | "xls" | "ppt" | "xlsb")) = hint_ext.as_deref() {
        return Ok(DetectedOfficeFormat::LegacyUnsupported {
            detected_extension: ext.to_owned(),
            reason_code: office_codes::LEGACY_BINARY_UNSUPPORTED,
        });
    }

    Err(VibexError::validation(
        office_codes::FORMAT_UNRECOGNIZED,
        "Input bytes are not a recognized OOXML package, OpenDocument sheet, or Windows metafile",
    ))
}

/// Prepares in-memory OOXML bytes for engine loading according to the five-tier
/// policy:
/// - Macro-enabled or macro-carrying packages are sanitized in memory via
///   `betteroffice_opc::sanitize_package`, stripping VBA projects, Excel 4.0
///   macrosheets, ActiveX controls, and external OLE embeddings before parsing.
/// - Templates requested with `instantiate_as_new_document = true` have their
///   main-part `ContentType` normalized to a standard editable document.
pub fn prepare_ooxml_engine_bytes(
    source_bytes: &[u8],
    detected: &DetectedOoxmlPackage,
    instantiate_as_new_document: bool,
) -> VibexResult<(Vec<u8>, DetectedOoxmlPackage)> {
    if detected.is_macro_package {
        let sanitized = sanitize_package(source_bytes).map_err(|_| {
            VibexError::validation(
                office_codes::ARCHIVE_INVALID,
                "Macro-enabled OOXML package failed clean-room sanitization",
            )
        })?;
        // If sanitize_package produced a template content-type (e.g. .dotm -> .dotx),
        // normalize main content-type in memory so the family engine opens it cleanly
        // while keeping `access_mode = ReadOnlyMacroPackage`.
        let engine_ready = normalize_main_content_type_if_needed(&sanitized, detected.engine)?;
        return Ok((engine_ready, detected.clone()));
    }

    if instantiate_as_new_document
        && matches!(
            detected.role,
            OfficeVariantRole::Template | OfficeVariantRole::Slideshow
        )
    {
        let instantiated = instantiate_document_from_template_bytes(source_bytes, detected)?;
        let promoted_ext = standard_document_extension(detected.engine).to_owned();
        let promoted = DetectedOoxmlPackage {
            detected_extension: promoted_ext,
            engine: detected.engine,
            role: OfficeVariantRole::Document,
            access_mode: if detected.is_signed_package {
                OfficeAccessMode::ReadOnlySignedPackage
            } else {
                OfficeAccessMode::Editable
            },
            is_macro_package: false,
            is_signed_package: detected.is_signed_package,
            main_part_path: detected.main_part_path.clone(),
            authored_main_content_type: standard_main_content_type(detected.engine)
                .map(str::to_owned),
        };
        return Ok((instantiated, promoted));
    }

    // Even when viewing a `.dotx` / `.xltx` / `.potx` / `.ppsx` directly, some
    // engines require the normalized family main ContentType during in-memory
    // parsing; we normalize the working copy in memory and restore
    // `authored_main_content_type` when saving an unlocked template in place.
    let engine_ready = normalize_main_content_type_if_needed(source_bytes, detected.engine)?;
    Ok((engine_ready, detected.clone()))
}

/// Converts a `.dotx` / `.xltx` / `.potx` / `.ppsx` package into an editable
/// standard `.docx` / `.xlsx` / `.pptx` archive while preserving every other
/// package entry verbatim.
pub fn instantiate_document_from_template_bytes(
    template_bytes: &[u8],
    detected: &DetectedOoxmlPackage,
) -> VibexResult<Vec<u8>> {
    let Some(target_ct) = standard_main_content_type(detected.engine) else {
        return Err(VibexError::validation(
            office_codes::FORMAT_UNRECOGNIZED,
            "Template engine family cannot instantiate a standard OOXML document",
        ));
    };
    let Some(main_part) = detected.main_part_path.as_deref() else {
        return Err(VibexError::validation(
            office_codes::FORMAT_UNRECOGNIZED,
            "Template package is missing a main document part path",
        ));
    };
    rewrite_main_part_content_type(template_bytes, main_part, target_ct)
}

/// Produces a clean, macro-free standard `.docx` / `.xlsx` / `.pptx` archive
/// from a macro-enabled package for the `Save macro-free copy` workflow.
pub fn export_macro_free_copy_bytes(
    source_bytes: &[u8],
    detected: &DetectedOoxmlPackage,
) -> VibexResult<(String, Vec<u8>)> {
    let sanitized = sanitize_package(source_bytes).map_err(|_| {
        VibexError::validation(
            office_codes::ARCHIVE_INVALID,
            "Macro-enabled OOXML package failed clean-room sanitization",
        )
    })?;
    let normalized = normalize_main_content_type_if_needed(&sanitized, detected.engine)?;
    Ok((
        standard_document_extension(detected.engine).to_owned(),
        normalized,
    ))
}

/// Restores the authored template or slideshow main-part `ContentType` override
/// in `[Content_Types].xml` when an unlocked `.dotx` / `.xltx` / `.potx` / `.ppsx`
/// is explicitly saved in place.
pub fn restore_authored_main_content_type(
    saved_bytes: &[u8],
    detected: &DetectedOoxmlPackage,
) -> VibexResult<Vec<u8>> {
    if !matches!(
        detected.role,
        OfficeVariantRole::Template | OfficeVariantRole::Slideshow
    ) {
        return Ok(saved_bytes.to_vec());
    }
    let (Some(main_part), Some(authored_ct)) = (
        detected.main_part_path.as_deref(),
        detected.authored_main_content_type.as_deref(),
    ) else {
        return Ok(saved_bytes.to_vec());
    };
    rewrite_main_part_content_type(saved_bytes, main_part, authored_ct)
}

pub const fn standard_document_extension(engine: OfficeEngineFamily) -> &'static str {
    match engine {
        OfficeEngineFamily::Docx => "docx",
        OfficeEngineFamily::Xlsx => "xlsx",
        OfficeEngineFamily::Pptx => "pptx",
        OfficeEngineFamily::Metafile => "emf",
        OfficeEngineFamily::OdsReadOnly => "ods",
        OfficeEngineFamily::VsdxReserved => "vsdx",
        OfficeEngineFamily::LegacyUnsupported => "bin",
    }
}

pub const fn standard_main_content_type(engine: OfficeEngineFamily) -> Option<&'static str> {
    match engine {
        OfficeEngineFamily::Docx => Some(DOCX_MAIN_CONTENT_TYPE),
        OfficeEngineFamily::Xlsx => Some(XLSX_MAIN_CONTENT_TYPE),
        OfficeEngineFamily::Pptx => Some(PPTX_MAIN_CONTENT_TYPE),
        _ => None,
    }
}

fn normalize_main_content_type_if_needed(
    package_bytes: &[u8],
    engine: OfficeEngineFamily,
) -> VibexResult<Vec<u8>> {
    let Some(target_ct) = standard_main_content_type(engine) else {
        return Ok(package_bytes.to_vec());
    };
    let parts = unzip_parts(package_bytes).map_err(|_| {
        VibexError::validation(
            office_codes::ARCHIVE_INVALID,
            "OOXML archive could not be unpacked for content-type inspection",
        )
    })?;
    let Ok(content_types) = parse_content_types(&parts) else {
        return Ok(package_bytes.to_vec());
    };
    let Some(main_part) = discover_main_part_path(&parts, engine) else {
        return Ok(package_bytes.to_vec());
    };
    if content_types
        .content_type_for(&main_part)
        .is_some_and(|current| current.eq_ignore_ascii_case(target_ct))
    {
        return Ok(package_bytes.to_vec());
    }
    rewrite_main_part_content_type(package_bytes, &main_part, target_ct)
}

fn rewrite_main_part_content_type(
    package_bytes: &[u8],
    main_part_path: &str,
    target_content_type: &str,
) -> VibexResult<Vec<u8>> {
    let mut parts = unzip_parts(package_bytes).map_err(|_| {
        VibexError::validation(
            office_codes::ARCHIVE_INVALID,
            "OOXML archive could not be unpacked for content-type rewrite",
        )
    })?;
    let normalized_target_part = format!("/{}", main_part_path.trim_start_matches('/'));

    for (path, bytes) in &mut parts {
        if path.eq_ignore_ascii_case("[Content_Types].xml") {
            *bytes =
                patch_content_types_override(bytes, &normalized_target_part, target_content_type)?;
        }
    }

    rezip_parts_preserving(&parts, package_bytes).map_err(|_| {
        VibexError::process(
            office_codes::ARCHIVE_INVALID,
            "OOXML archive could not be reassembled after content-type rewrite",
        )
    })
}

fn patch_content_types_override(
    xml_bytes: &[u8],
    normalized_part_name: &str,
    new_content_type: &str,
) -> VibexResult<Vec<u8>> {
    let mut reader = Reader::from_reader(xml_bytes);
    let mut writer = Writer::new(Vec::with_capacity(xml_bytes.len() + 128));
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf).map_err(|_| {
            VibexError::validation(
                office_codes::XML_MALFORMED,
                "Invalid [Content_Types].xml while rewriting main content type",
            )
        })? {
            Event::Empty(elem)
                if local_name(elem.name().as_ref()).eq_ignore_ascii_case(b"Override") =>
            {
                let rewritten =
                    rewrite_override_element(&elem, normalized_part_name, new_content_type)?;
                writer.write_event(Event::Empty(rewritten)).map_err(|_| {
                    VibexError::process(
                        office_codes::XML_MALFORMED,
                        "Failed to serialize [Content_Types].xml Override",
                    )
                })?;
            }
            Event::Start(elem)
                if local_name(elem.name().as_ref()).eq_ignore_ascii_case(b"Override") =>
            {
                let rewritten =
                    rewrite_override_element(&elem, normalized_part_name, new_content_type)?;
                writer.write_event(Event::Start(rewritten)).map_err(|_| {
                    VibexError::process(
                        office_codes::XML_MALFORMED,
                        "Failed to serialize [Content_Types].xml Override",
                    )
                })?;
            }
            Event::Eof => break,
            other => {
                writer.write_event(other).map_err(|_| {
                    VibexError::process(
                        office_codes::XML_MALFORMED,
                        "Failed to serialize [Content_Types].xml event",
                    )
                })?;
            }
        }
        buf.clear();
    }

    Ok(writer.into_inner())
}

fn rewrite_override_element<'a>(
    elem: &BytesStart<'a>,
    normalized_part_name: &str,
    new_content_type: &str,
) -> VibexResult<BytesStart<'static>> {
    let tag_name = String::from_utf8_lossy(elem.name().as_ref()).into_owned();
    let mut out = BytesStart::new(tag_name);
    let mut matches_part = false;
    let mut attrs = Vec::new();

    for attr in elem.attributes() {
        let attr = attr.map_err(|_| {
            VibexError::validation(
                office_codes::XML_MALFORMED,
                "Malformed attribute in [Content_Types].xml",
            )
        })?;
        let key = String::from_utf8_lossy(attr.key.as_ref()).into_owned();
        let val = attr
            .normalized_value(quick_xml::XmlVersion::Implicit1_0)
            .map_err(|_| {
                VibexError::validation(
                    office_codes::XML_MALFORMED,
                    "Invalid attribute value in [Content_Types].xml",
                )
            })?
            .into_owned();
        if local_name(key.as_bytes()).eq_ignore_ascii_case(b"PartName") {
            let candidate = format!("/{}", val.trim_start_matches('/').replace('\\', "/"));
            if candidate.eq_ignore_ascii_case(normalized_part_name) {
                matches_part = true;
            }
        }
        attrs.push((key, val));
    }

    for (key, val) in attrs {
        if matches_part && local_name(key.as_bytes()).eq_ignore_ascii_case(b"ContentType") {
            out.push_attribute((key.as_str(), new_content_type));
        } else {
            out.push_attribute((key.as_str(), val.as_str()));
        }
    }
    Ok(out)
}

fn classify_ooxml_kind(
    kind: DocumentKind,
    parts: &[(String, Vec<u8>)],
) -> VibexResult<DetectedOfficeFormat> {
    if matches!(
        kind,
        DocumentKind::Vsdx
            | DocumentKind::Vsdm
            | DocumentKind::Vssx
            | DocumentKind::Vssm
            | DocumentKind::Vstx
            | DocumentKind::Vstm
    ) {
        return Ok(DetectedOfficeFormat::VsdxReserved {
            detected_extension: kind.format().to_owned(),
        });
    }

    let engine = match kind {
        DocumentKind::Docx | DocumentKind::Docm | DocumentKind::Dotx | DocumentKind::Dotm => {
            OfficeEngineFamily::Docx
        }
        DocumentKind::Xlsx
        | DocumentKind::Xlsm
        | DocumentKind::Xltx
        | DocumentKind::Xltm
        | DocumentKind::Xlam => OfficeEngineFamily::Xlsx,
        DocumentKind::Pptx
        | DocumentKind::Pptm
        | DocumentKind::Potx
        | DocumentKind::Potm
        | DocumentKind::Ppsx
        | DocumentKind::Ppsm
        | DocumentKind::Ppam => OfficeEngineFamily::Pptx,
        _ => {
            return Err(VibexError::validation(
                office_codes::FORMAT_UNRECOGNIZED,
                "Unsupported OOXML document kind",
            ));
        }
    };

    let role = match kind {
        DocumentKind::Dotx
        | DocumentKind::Dotm
        | DocumentKind::Xltx
        | DocumentKind::Xltm
        | DocumentKind::Potx
        | DocumentKind::Potm => OfficeVariantRole::Template,
        DocumentKind::Ppsx | DocumentKind::Ppsm => OfficeVariantRole::Slideshow,
        DocumentKind::Xlam | DocumentKind::Ppam => OfficeVariantRole::AddIn,
        _ => OfficeVariantRole::Document,
    };

    let kind_is_macro = matches!(
        kind,
        DocumentKind::Docm
            | DocumentKind::Dotm
            | DocumentKind::Xlsm
            | DocumentKind::Xltm
            | DocumentKind::Xlam
            | DocumentKind::Pptm
            | DocumentKind::Potm
            | DocumentKind::Ppsm
            | DocumentKind::Ppam
    );
    let has_hidden_macro_parts = package_carries_macro_or_activex_parts(parts);
    let is_macro_package = kind_is_macro || has_hidden_macro_parts;
    let is_signed_package = package_carries_digital_signatures(parts);

    let detected_extension = if !kind_is_macro && has_hidden_macro_parts {
        // Surface spoofed macro-bearing packages under their true macro-bearing extension.
        match (engine, role) {
            (OfficeEngineFamily::Docx, OfficeVariantRole::Template) => "dotm",
            (OfficeEngineFamily::Docx, _) => "docm",
            (OfficeEngineFamily::Xlsx, OfficeVariantRole::Template) => "xltm",
            (OfficeEngineFamily::Xlsx, _) => "xlsm",
            (OfficeEngineFamily::Pptx, OfficeVariantRole::Template) => "potm",
            (OfficeEngineFamily::Pptx, OfficeVariantRole::Slideshow) => "ppsm",
            (OfficeEngineFamily::Pptx, _) => "pptm",
            _ => kind.format(),
        }
        .to_owned()
    } else {
        kind.format().to_owned()
    };

    let access_mode = if is_macro_package {
        OfficeAccessMode::ReadOnlyMacroPackage
    } else if is_signed_package {
        OfficeAccessMode::ReadOnlySignedPackage
    } else if matches!(
        role,
        OfficeVariantRole::Template | OfficeVariantRole::Slideshow
    ) {
        OfficeAccessMode::TemplateDefaultNew {
            can_unlock_in_place: true,
        }
    } else {
        OfficeAccessMode::Editable
    };

    let content_types = parse_content_types(parts).ok();
    let main_part_path = discover_main_part_path(parts, engine);
    let authored_main_content_type = main_part_path
        .as_deref()
        .and_then(|main| {
            content_types
                .as_ref()
                .and_then(|ct| ct.content_type_for(main))
        })
        .map(str::to_owned);

    Ok(DetectedOfficeFormat::Ooxml(DetectedOoxmlPackage {
        detected_extension,
        engine,
        role,
        access_mode,
        is_macro_package,
        is_signed_package,
        main_part_path,
        authored_main_content_type,
    }))
}

fn discover_main_part_path(
    parts: &[(String, Vec<u8>)],
    engine: OfficeEngineFamily,
) -> Option<String> {
    let preferred_prefix = match engine {
        OfficeEngineFamily::Docx => "word/",
        OfficeEngineFamily::Xlsx => "xl/",
        OfficeEngineFamily::Pptx => "ppt/",
        _ => return None,
    };
    let default_candidate = match engine {
        OfficeEngineFamily::Docx => "word/document.xml",
        OfficeEngineFamily::Xlsx => "xl/workbook.xml",
        OfficeEngineFamily::Pptx => "ppt/presentation.xml",
        _ => return None,
    };
    if let Some((found, _)) = parts
        .iter()
        .find(|(path, _)| normalize_rel_path(path).eq_ignore_ascii_case(default_candidate))
    {
        return Some(normalize_rel_path(found));
    }
    if let Ok(content_types) = parse_content_types(parts) {
        for (path, _) in parts {
            let norm = normalize_rel_path(path);
            if norm.to_ascii_lowercase().starts_with(preferred_prefix)
                && content_types
                    .content_type_for(&norm)
                    .is_some_and(|ct| ct.to_ascii_lowercase().contains(".main+xml"))
            {
                return Some(norm);
            }
        }
    }
    None
}

fn package_carries_macro_or_activex_parts(parts: &[(String, Vec<u8>)]) -> bool {
    for (path, bytes) in parts {
        let lower = normalize_rel_path(path).to_ascii_lowercase();
        if lower.ends_with("vbaproject.bin")
            || lower.contains("/vbaproject")
            || lower.contains("/macrosheets/")
            || lower.contains("/activex/")
            || lower.ends_with("vbadata.xml")
        {
            return true;
        }
        if lower == "[content_types].xml"
            && let Ok(xml) = std::str::from_utf8(bytes)
        {
            let lower_xml = xml.to_ascii_lowercase();
            if lower_xml.contains("vnd.ms-office.vbaproject")
                || lower_xml.contains("macroenabled")
                || lower_xml.contains("macrosheet")
                || lower_xml.contains("vnd.ms-office.activex")
            {
                return true;
            }
        }
    }
    false
}

fn package_carries_digital_signatures(parts: &[(String, Vec<u8>)]) -> bool {
    parts.iter().any(|(path, _)| {
        let lower = normalize_rel_path(path).to_ascii_lowercase();
        lower.starts_with("_xmlsignatures/")
    })
}

fn is_xlsb_package(parts: &[(String, Vec<u8>)]) -> bool {
    parts.iter().any(|(path, bytes)| {
        let lower = normalize_rel_path(path).to_ascii_lowercase();
        if lower == "xl/workbook.bin" {
            return true;
        }
        lower == "[content_types].xml"
            && std::str::from_utf8(bytes).is_ok_and(|xml| {
                xml.to_ascii_lowercase()
                    .contains("vnd.ms-excel.sheet.binary.macroenabled.main")
            })
    })
}

fn looks_like_ods_archive(bytes: &[u8]) -> bool {
    let Ok(mut archive) = zip::ZipArchive::new(std::io::Cursor::new(bytes)) else {
        return false;
    };
    let Ok(mut file) = archive.by_name("mimetype") else {
        return false;
    };
    let mut buf = [0u8; 128];
    let Ok(read) = std::io::Read::read(&mut file, &mut buf) else {
        return false;
    };
    std::str::from_utf8(&buf[..read]).is_ok_and(|mime| {
        mime.trim()
            .starts_with("application/vnd.oasis.opendocument.spreadsheet")
    })
}

fn normalize_rel_path(path: &str) -> String {
    path.trim_start_matches(['/', '\\']).replace('\\', "/")
}

fn local_name(name: &[u8]) -> &[u8] {
    name.iter()
        .rposition(|byte| *byte == b':')
        .map_or(name, |idx| &name[idx + 1..])
}
