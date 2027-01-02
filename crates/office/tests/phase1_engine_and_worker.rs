use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use vibex_core::{
    OfficeAccessMode, OfficeCreateKind, OfficeEditOperation, OfficeEditRequest, OfficeEngineFamily,
    OfficeFormatSummary, OfficeMetafileKind, OfficeRenderTarget, OfficeVariantRole, office_codes,
};
use vibex_office::{
    ArchiveBudget, DetectedOfficeFormat, OFFICE_WORKER_TIMEOUT, OfficeCancellationToken,
    OfficeDocumentSession, OfficeWorkerDisposition, OfficeWorkerFaultMode, OfficeWorkerJob,
    OfficeWorkerOutput, convert_metafile_to_svg, diff_office_revisions, generate_blank_ooxml,
    instantiate_from_template, office_worker_temp_base_dir, preflight_and_extract_zip_parts,
    run_isolated_office_job, sniff_office_bytes,
};

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(1);

struct HomeTmpTestDir(PathBuf);

impl HomeTmpTestDir {
    fn new(label: &str) -> Self {
        let base = office_worker_temp_base_dir();
        assert_ne!(
            base,
            Path::new("/tmp"),
            "tests must place temporary files under ~/tmp or TMPDIR, never /tmp"
        );
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = base.join(format!(
            "vibex-office-test-{label}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create test temp dir under ~/tmp");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for HomeTmpTestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn worker_bin_path() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_vibex-office-worker"))
}

fn rewrite_content_type_in_zip(archive_bytes: &[u8], from: &str, to: &str) -> Vec<u8> {
    let mut parts = betteroffice_opc::unzip_parts(archive_bytes).expect("unzip");
    for (name, bytes) in &mut parts {
        if name.eq_ignore_ascii_case("[Content_Types].xml") {
            let xml = String::from_utf8(bytes.clone()).expect("utf8 content types");
            *bytes = xml.replace(from, to).into_bytes();
        }
    }
    betteroffice_opc::rezip_parts(&parts).expect("rezip")
}

fn build_minimal_placeable_wmf() -> Vec<u8> {
    let mut bytes = Vec::new();
    // Placeable WMF header (22 bytes): magic 0x9AC6CDD7
    bytes.extend_from_slice(&0x9AC6_CDD7u32.to_le_bytes());
    bytes.extend_from_slice(&0u16.to_le_bytes()); // handle
    bytes.extend_from_slice(&0i16.to_le_bytes()); // left
    bytes.extend_from_slice(&0i16.to_le_bytes()); // top
    bytes.extend_from_slice(&120i16.to_le_bytes()); // right
    bytes.extend_from_slice(&80i16.to_le_bytes()); // bottom
    bytes.extend_from_slice(&96u16.to_le_bytes()); // inch = 96 DPI
    bytes.extend_from_slice(&0u32.to_le_bytes()); // reserved
    let mut checksum = 0u16;
    for &pair in bytes.as_chunks::<2>().0 {
        checksum ^= u16::from_le_bytes(pair);
    }
    bytes.extend_from_slice(&checksum.to_le_bytes());

    // Standard WMF header (18 bytes = 9 words)
    // Rectangle record: size = 7 words, func = 0x041B (META_RECTANGLE), bottom=60, right=100, top=10, left=10
    // EOF record: size = 3 words, func = 0x0000
    let total_words: u32 = 9 + 7 + 3;
    bytes.extend_from_slice(&1u16.to_le_bytes()); // mtType = memory/disk
    bytes.extend_from_slice(&9u16.to_le_bytes()); // mtHeaderSize = 9 words
    bytes.extend_from_slice(&0x0300u16.to_le_bytes()); // mtVersion = Windows 3.0
    bytes.extend_from_slice(&total_words.to_le_bytes()); // mtSize in 16-bit words
    bytes.extend_from_slice(&0u16.to_le_bytes()); // mtNoObjects
    bytes.extend_from_slice(&7u32.to_le_bytes()); // mtMaxRecord
    bytes.extend_from_slice(&0u16.to_le_bytes()); // mtNoParameters

    // META_RECTANGLE
    bytes.extend_from_slice(&7u32.to_le_bytes());
    bytes.extend_from_slice(&0x041Bu16.to_le_bytes());
    bytes.extend_from_slice(&60i16.to_le_bytes());
    bytes.extend_from_slice(&100i16.to_le_bytes());
    bytes.extend_from_slice(&10i16.to_le_bytes());
    bytes.extend_from_slice(&10i16.to_le_bytes());

    // META_EOF
    bytes.extend_from_slice(&3u32.to_le_bytes());
    bytes.extend_from_slice(&0x0000u16.to_le_bytes());
    bytes
}

fn build_minimal_emf() -> Vec<u8> {
    // Minimal GDI EMF: EMR_HEADER (88 bytes) + EMR_RECTANGLE (24 bytes) + EMR_EOF (20 bytes) = 132 bytes, 3 records.
    let total_bytes: u32 = 88 + 24 + 20;
    let mut bytes = Vec::with_capacity(total_bytes as usize);

    // EMR_HEADER (type = 1, size = 88)
    bytes.extend_from_slice(&1u32.to_le_bytes());
    bytes.extend_from_slice(&88u32.to_le_bytes());
    // rclBounds: left=0, top=0, right=120, bottom=80
    for v in [0i32, 0, 120, 80] {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    // rclFrame (0.01mm units): 0, 0, 3175, 2117
    for v in [0i32, 0, 3175, 2117] {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    // dSignature = 0x464D4520 (" EMF")
    bytes.extend_from_slice(&0x464D_4520u32.to_le_bytes());
    // nVersion = 0x00010000
    bytes.extend_from_slice(&0x0001_0000u32.to_le_bytes());
    // nBytes, nRecords
    bytes.extend_from_slice(&total_bytes.to_le_bytes());
    bytes.extend_from_slice(&3u32.to_le_bytes());
    // nHandles = 1, sReserved = 0
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&0u16.to_le_bytes());
    // nDescription = 0, offDescription = 0, nPalEntries = 0
    for _ in 0..3 {
        bytes.extend_from_slice(&0u32.to_le_bytes());
    }
    // szlDevice = (1024, 768)
    bytes.extend_from_slice(&1024i32.to_le_bytes());
    bytes.extend_from_slice(&768i32.to_le_bytes());
    // szlMillimeters = (271, 203)
    bytes.extend_from_slice(&271i32.to_le_bytes());
    bytes.extend_from_slice(&203i32.to_le_bytes());
    assert_eq!(bytes.len(), 88);

    // EMR_RECTANGLE (type = 43, size = 24): left=10, top=10, right=100, bottom=60
    bytes.extend_from_slice(&43u32.to_le_bytes());
    bytes.extend_from_slice(&24u32.to_le_bytes());
    for v in [10i32, 10, 100, 60] {
        bytes.extend_from_slice(&v.to_le_bytes());
    }

    // EMR_EOF (type = 14, size = 20): nPalEntries=0, offPalEntries=16, nSizeLast=20
    bytes.extend_from_slice(&14u32.to_le_bytes());
    bytes.extend_from_slice(&20u32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&20u32.to_le_bytes());
    assert_eq!(bytes.len(), total_bytes as usize);
    bytes
}

fn build_minimal_ods() -> Vec<u8> {
    let mut cursor = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut cursor);
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        writer.start_file("mimetype", stored).unwrap();
        writer
            .write_all(b"application/vnd.oasis.opendocument.spreadsheet")
            .unwrap();

        let deflated = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        writer.start_file("content.xml", deflated).unwrap();
        writer
            .write_all(
                br#"<?xml version="1.0" encoding="UTF-8"?>
<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
                         xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0"
                         xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">
  <office:body>
    <office:spreadsheet>
      <table:table table:name="Metrics">
        <table:table-row>
          <table:table-cell><text:p>Quarter</text:p></table:table-cell>
          <table:table-cell><text:p>Revenue</text:p></table:table-cell>
        </table:table-row>
        <table:table-row>
          <table:table-cell><text:p>Q1</text:p></table:table-cell>
          <table:table-cell><text:p>4200</text:p></table:table-cell>
        </table:table-row>
      </table:table>
    </office:spreadsheet>
  </office:body>
</office:document-content>"#,
            )
            .unwrap();
        writer.finish().unwrap();
    }
    cursor.into_inner()
}

#[test]
fn blank_docx_xlsx_pptx_round_trip_edit_render_pdf_verify_and_diff() {
    // 1. DOCX lifecycle: create -> edit -> undo/redo -> render PNG -> export PDF -> save & verify -> semantic diff
    let base_docx = generate_blank_ooxml(OfficeCreateKind::Docx).expect("blank docx");
    let mut docx_session = OfficeDocumentSession::open_bytes(
        None,
        Some("notes.docx".to_owned()),
        None,
        base_docx.clone(),
        false,
        None,
    )
    .expect("open docx");
    let snap0 = docx_session.snapshot().expect("docx snapshot");
    assert_eq!(snap0.engine, OfficeEngineFamily::Docx);
    assert_eq!(snap0.access_mode, OfficeAccessMode::Editable);
    assert!(snap0.can_export_pdf);

    let edit_outcome = docx_session
        .apply_edits(&OfficeEditRequest {
            expect_version: snap0.doc_version.clone(),
            operations: vec![OfficeEditOperation::DocxReplaceParagraphText {
                paragraph_index: 0,
                text: "Vibex Phase 1 Contract".to_owned(),
            }],
        })
        .expect("apply docx edit");
    assert!(edit_outcome.applied);
    assert_ne!(edit_outcome.doc_version, snap0.doc_version);

    // Stale version refusal leaves document untouched.
    let stale_outcome = docx_session
        .apply_edits(&OfficeEditRequest {
            expect_version: snap0.doc_version,
            operations: vec![OfficeEditOperation::DocxReplaceParagraphText {
                paragraph_index: 0,
                text: "Should be refused".to_owned(),
            }],
        })
        .expect("stale check");
    assert!(!stale_outcome.applied);
    assert_eq!(
        stale_outcome.refusal.as_ref().map(|r| r.code.as_str()),
        Some(office_codes::STALE_VERSION)
    );

    let search_hits = docx_session
        .search("phase 1", false, 10)
        .expect("search docx");
    assert_eq!(search_hits.hits.len(), 1);

    let rendered_docx = docx_session
        .render_target(&OfficeRenderTarget::DocxPage { page_index: 0 }, 1.0)
        .expect("render docx page");
    assert_eq!(&rendered_docx.png_bytes[..8], b"\x89PNG\r\n\x1a\n");

    let (pdf_bytes, _) = docx_session.export_pdf_bytes().expect("export docx pdf");
    assert!(pdf_bytes.starts_with(b"%PDF-"));

    let (saved_docx, report_docx) = docx_session.save_in_place_bytes().expect("save docx");
    assert!(report_docx.passed);
    assert!(report_docx.untouched_identical_parts >= 3);

    let docx_diff = diff_office_revisions(&base_docx, &saved_docx).expect("diff docx");
    assert_eq!(docx_diff.engine, OfficeEngineFamily::Docx);
    assert_eq!(docx_diff.changed_anchors.len(), 1);
    assert!(
        docx_diff.changed_anchors[0]
            .after_excerpt
            .contains("Vibex Phase 1 Contract")
    );

    // 2. XLSX lifecycle: create -> edit cells + formula recalculation -> viewport + selection stats -> render PNG -> save & diff
    let base_xlsx = generate_blank_ooxml(OfficeCreateKind::Xlsx).expect("blank xlsx");
    let mut xlsx_session = OfficeDocumentSession::open_bytes(
        None,
        Some("metrics.xlsx".to_owned()),
        None,
        base_xlsx.clone(),
        false,
        None,
    )
    .expect("open xlsx");
    let x_snap0 = xlsx_session.snapshot().expect("xlsx snapshot");
    let x_edit = xlsx_session
        .apply_edits(&OfficeEditRequest {
            expect_version: x_snap0.doc_version,
            operations: vec![
                OfficeEditOperation::XlsxSetCellInput {
                    sheet_index: 0,
                    cell_a1: "A1".to_owned(),
                    input: "120".to_owned(),
                },
                OfficeEditOperation::XlsxSetCellInput {
                    sheet_index: 0,
                    cell_a1: "A2".to_owned(),
                    input: "80".to_owned(),
                },
                OfficeEditOperation::XlsxSetCellInput {
                    sheet_index: 0,
                    cell_a1: "A3".to_owned(),
                    input: "=SUM(A1:A2)".to_owned(),
                },
            ],
        })
        .expect("apply xlsx edits");
    assert!(x_edit.applied);

    let viewport = xlsx_session
        .read_xlsx_viewport(0, 0, 0, 5, 3, Some("A1:A3"))
        .expect("read xlsx viewport");
    let a3 = viewport
        .cells
        .iter()
        .find(|c| c.a1 == "A3")
        .expect("cell A3 present");
    assert_eq!(a3.display_value, "200");
    assert_eq!(a3.formula.as_deref(), Some("=SUM(A1:A2)"));
    let stats = viewport.selection_stats.expect("selection stats");
    assert_eq!(stats.numeric_count, 3);
    assert_eq!(stats.sum, Some(400.0));

    // Viewport cap > 4,000 cells must be refused cleanly.
    let oversized_vp = xlsx_session
        .read_xlsx_viewport(0, 0, 0, 100, 50, None)
        .unwrap_err();
    assert_eq!(oversized_vp.code, office_codes::VIEWPORT_EXCEEDS_BUDGET);

    let rendered_xlsx = xlsx_session
        .render_target(
            &OfficeRenderTarget::XlsxRange {
                sheet_index: 0,
                range_a1: "A1:B3".to_owned(),
            },
            1.0,
        )
        .expect("render xlsx range");
    assert_eq!(&rendered_xlsx.png_bytes[..8], b"\x89PNG\r\n\x1a\n");

    let (saved_xlsx, x_report) = xlsx_session.save_in_place_bytes().expect("save xlsx");
    assert!(x_report.passed);
    let xlsx_diff = diff_office_revisions(&base_xlsx, &saved_xlsx).expect("diff xlsx");
    assert_eq!(xlsx_diff.changed_anchors.len(), 3);

    // 3. PPTX lifecycle: create -> edit shape text + notes + duplicate slide -> render PNG with hit boxes -> save & diff
    let base_pptx = generate_blank_ooxml(OfficeCreateKind::Pptx).expect("blank pptx");
    let mut pptx_session = OfficeDocumentSession::open_bytes(
        None,
        Some("roadmap.pptx".to_owned()),
        None,
        base_pptx.clone(),
        false,
        None,
    )
    .expect("open pptx");
    let p_snap0 = pptx_session.snapshot().expect("pptx snapshot");
    let OfficeFormatSummary::Pptx(p_summary) = &p_snap0.summary else {
        panic!("expected pptx summary");
    };
    assert_eq!(p_summary.slide_count, 1);

    let p_outline = pptx_session.read_outline(0, 20).expect("pptx outline");
    let first_shape_id = p_outline
        .items
        .iter()
        .find_map(|item| item.anchor.strip_prefix("slide-1/shape-"))
        .expect("slide 1 shape anchor")
        .to_owned();

    let p_edit = pptx_session
        .apply_edits(&OfficeEditRequest {
            expect_version: p_snap0.doc_version,
            operations: vec![
                OfficeEditOperation::PptxReplaceShapeText {
                    slide_index: 0,
                    shape_id: first_shape_id,
                    paragraphs: vec!["Vibex Office Deck".to_owned()],
                },
                OfficeEditOperation::PptxSetSlideNotes {
                    slide_index: 0,
                    text: "Presenter notes for slide 1".to_owned(),
                },
                OfficeEditOperation::PptxDuplicateSlide { slide_index: 0 },
            ],
        })
        .expect("edit pptx");
    assert!(p_edit.applied);

    let rendered_slide = pptx_session
        .render_target(&OfficeRenderTarget::PptxSlide { slide_index: 0 }, 1.0)
        .expect("render slide");
    assert_eq!(&rendered_slide.png_bytes[..8], b"\x89PNG\r\n\x1a\n");
    assert!(!rendered_slide.interactive_boxes.is_empty());

    let (saved_pptx, p_report) = pptx_session.save_in_place_bytes().expect("save pptx");
    assert!(p_report.passed);
    let pptx_diff = diff_office_revisions(&base_pptx, &saved_pptx).expect("diff pptx");
    assert_eq!(pptx_diff.affected_slides, vec![0, 1]);
}

#[test]
fn template_dotx_xltx_potx_ppsx_routing_instantiation_and_content_type_preservation() {
    let blank_docx = generate_blank_ooxml(OfficeCreateKind::Docx).unwrap();
    let dotx_bytes = rewrite_content_type_in_zip(
        &blank_docx,
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.template.main+xml",
    );

    // Direct open keeps template locked against accidental overwrite.
    let mut tpl_session = OfficeDocumentSession::open_bytes(
        None,
        Some("letterhead.dotx".to_owned()),
        None,
        dotx_bytes.clone(),
        false,
        None,
    )
    .expect("open dotx");
    let snap = tpl_session.snapshot().unwrap();
    assert_eq!(snap.detected_extension, "dotx");
    assert_eq!(snap.role, OfficeVariantRole::Template);
    assert_eq!(
        snap.access_mode,
        OfficeAccessMode::TemplateDefaultNew {
            can_unlock_in_place: true
        }
    );

    let locked_err = tpl_session
        .apply_edits(&OfficeEditRequest {
            expect_version: snap.doc_version.clone(),
            operations: vec![OfficeEditOperation::DocxReplaceParagraphText {
                paragraph_index: 0,
                text: "Blocked while locked".to_owned(),
            }],
        })
        .unwrap_err();
    assert_eq!(locked_err.code, office_codes::TEMPLATE_LOCKED);

    // Instantiating a new document from `.dotx` produces an editable `.docx`.
    let (inst_kind, inst_bytes) =
        instantiate_from_template(&dotx_bytes, Some(OfficeCreateKind::Docx)).expect("instantiate");
    assert_eq!(inst_kind, OfficeCreateKind::Docx);
    let DetectedOfficeFormat::Ooxml(inst_pkg) = sniff_office_bytes(&inst_bytes, None).unwrap()
    else {
        panic!("expected instantiated docx");
    };
    assert_eq!(inst_pkg.detected_extension, "docx");
    assert_eq!(inst_pkg.role, OfficeVariantRole::Document);
    assert_eq!(inst_pkg.access_mode, OfficeAccessMode::Editable);

    // Explicitly unlocking the `.dotx` template edits and restores template ContentType on save!
    let unlocked = tpl_session.unlock_template_in_place().expect("unlock dotx");
    assert_eq!(unlocked.access_mode, OfficeAccessMode::Editable);
    let edit_res = tpl_session
        .apply_edits(&OfficeEditRequest {
            expect_version: unlocked.doc_version,
            operations: vec![OfficeEditOperation::DocxReplaceParagraphText {
                paragraph_index: 0,
                text: "Updated Template Header".to_owned(),
            }],
        })
        .expect("edit unlocked dotx");
    assert!(edit_res.applied);
    let (saved_dotx, _) = tpl_session
        .save_in_place_bytes()
        .expect("save unlocked dotx");
    let DetectedOfficeFormat::Ooxml(saved_tpl_info) =
        sniff_office_bytes(&saved_dotx, None).unwrap()
    else {
        panic!("expected dotx after save");
    };
    assert_eq!(saved_tpl_info.detected_extension, "dotx");
    assert_eq!(saved_tpl_info.role, OfficeVariantRole::Template);

    // Verify `.xltx`, `.potx`, and `.ppsx` sniffing too.
    let xltx = rewrite_content_type_in_zip(
        &generate_blank_ooxml(OfficeCreateKind::Xlsx).unwrap(),
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.template.main+xml",
    );
    let DetectedOfficeFormat::Ooxml(xltx_info) = sniff_office_bytes(&xltx, None).unwrap() else {
        panic!("expected xltx");
    };
    assert_eq!(xltx_info.detected_extension, "xltx");
    assert_eq!(xltx_info.role, OfficeVariantRole::Template);

    let blank_pptx = generate_blank_ooxml(OfficeCreateKind::Pptx).unwrap();
    let potx = rewrite_content_type_in_zip(
        &blank_pptx,
        "application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml",
        "application/vnd.openxmlformats-officedocument.presentationml.template.main+xml",
    );
    let DetectedOfficeFormat::Ooxml(potx_info) = sniff_office_bytes(&potx, None).unwrap() else {
        panic!("expected potx");
    };
    assert_eq!(potx_info.detected_extension, "potx");
    assert_eq!(potx_info.role, OfficeVariantRole::Template);

    let ppsx = rewrite_content_type_in_zip(
        &blank_pptx,
        "application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml",
        "application/vnd.openxmlformats-officedocument.presentationml.slideshow.main+xml",
    );
    let DetectedOfficeFormat::Ooxml(ppsx_info) = sniff_office_bytes(&ppsx, None).unwrap() else {
        panic!("expected ppsx");
    };
    assert_eq!(ppsx_info.detected_extension, "ppsx");
    assert_eq!(ppsx_info.role, OfficeVariantRole::Slideshow);
}

#[test]
fn macro_spoofed_package_is_detected_sanitized_read_only_and_exports_macro_free_copy() {
    // Build a workbook claiming `.xlsx` extension on disk while carrying `xl/vbaProject.bin`.
    let base_xlsx = generate_blank_ooxml(OfficeCreateKind::Xlsx).unwrap();
    let mut parts = betteroffice_opc::unzip_parts(&base_xlsx).unwrap();
    for (name, bytes) in &mut parts {
        if name.eq_ignore_ascii_case("[Content_Types].xml") {
            let xml = String::from_utf8(bytes.clone()).unwrap().replace(
                "</Types>",
                r#"<Override PartName="/xl/vbaProject.bin" ContentType="application/vnd.ms-office.vbaProject"/></Types>"#,
            );
            *bytes = xml.into_bytes();
        }
    }
    parts.push(("xl/vbaProject.bin".to_owned(), b"FAKE_VBA_BINARY".to_vec()));
    let spoofed_bytes = betteroffice_opc::rezip_parts(&parts).unwrap();

    // Open under a misleading `.xlsx` filename.
    let mut session = OfficeDocumentSession::open_bytes(
        None,
        Some("innocent.xlsx".to_owned()),
        None,
        spoofed_bytes,
        false,
        None,
    )
    .expect("open spoofed macro workbook");

    let snap = session.snapshot().unwrap();
    assert_eq!(snap.detected_extension, "xlsm");
    assert_eq!(snap.access_mode, OfficeAccessMode::ReadOnlyMacroPackage);

    // Viewing still works cleanly on the sanitized in-memory copy.
    let vp = session
        .read_xlsx_viewport(0, 0, 0, 5, 5, None)
        .expect("read sanitized viewport");
    assert_eq!(vp.sheet_name, "Sheet1");

    // In-place edits and in-place saves are strictly refused.
    let edit_err = session
        .apply_edits(&OfficeEditRequest {
            expect_version: snap.doc_version,
            operations: vec![OfficeEditOperation::XlsxSetCellInput {
                sheet_index: 0,
                cell_a1: "A1".to_owned(),
                input: "1".to_owned(),
            }],
        })
        .unwrap_err();
    assert_eq!(edit_err.code, office_codes::MACRO_PACKAGE_READ_ONLY);
    assert_eq!(
        session.save_in_place_bytes().unwrap_err().code,
        office_codes::MACRO_PACKAGE_READ_ONLY
    );

    // Exporting a macro-free copy strips `vbaProject.bin` and yields an editable `.xlsx`.
    let (clean_ext, clean_bytes, report) = session
        .save_macro_free_copy_bytes()
        .expect("export macro-free copy");
    assert_eq!(clean_ext, "xlsx");
    assert!(
        report
            .removed_parts
            .contains(&"xl/vbaproject.bin".to_owned())
    );

    let reopened = OfficeDocumentSession::open_bytes(
        None,
        Some("clean.xlsx".to_owned()),
        None,
        clean_bytes,
        false,
        None,
    )
    .expect("reopen clean copy");
    assert_eq!(reopened.access_mode(), OfficeAccessMode::Editable);
}

#[test]
fn archive_and_xml_security_guards_reject_zip_bombs_traversal_duplicates_and_dtd() {
    // 1. Empty input
    assert_eq!(
        preflight_and_extract_zip_parts(&[], ArchiveBudget::ooxml())
            .unwrap_err()
            .code,
        office_codes::SOURCE_SIZE_INVALID
    );

    // 2. Zip bomb (> 100:1 compression ratio: 256 KiB of zeros compresses to ~300 bytes)
    let mut bomb_cursor = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut bomb_cursor);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        writer.start_file("word/document.xml", opts).unwrap();
        writer.write_all(&vec![b' '; 256 * 1024]).unwrap();
        writer.finish().unwrap();
    }
    let bomb_err =
        preflight_and_extract_zip_parts(bomb_cursor.get_ref(), ArchiveBudget::ooxml()).unwrap_err();
    assert_eq!(bomb_err.code, office_codes::ARCHIVE_ZIP_BOMB);

    // 3. Path traversal (`../evil.xml`)
    let mut traversal_cursor = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut traversal_cursor);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        writer.start_file("../evil.xml", opts).unwrap();
        writer.write_all(b"<root/>").unwrap();
        writer.finish().unwrap();
    }
    let traversal_err =
        preflight_and_extract_zip_parts(traversal_cursor.get_ref(), ArchiveBudget::ooxml())
            .unwrap_err();
    assert_eq!(traversal_err.code, office_codes::ARCHIVE_PATH_INVALID);

    // 4. Case-folded duplicate OPC entry alias (`word/document.xml` vs `WORD/./document.xml`)
    let mut dup_cursor = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut dup_cursor);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        writer.start_file("word/document.xml", opts).unwrap();
        writer.write_all(b"<a/>").unwrap();
        writer.start_file("WORD/./document.xml", opts).unwrap();
        writer.write_all(b"<b/>").unwrap();
        writer.finish().unwrap();
    }
    let dup_err =
        preflight_and_extract_zip_parts(dup_cursor.get_ref(), ArchiveBudget::ooxml()).unwrap_err();
    assert_eq!(dup_err.code, office_codes::ARCHIVE_PATH_INVALID);

    // 5. XML DOCTYPE / DTD rejection
    let mut dtd_cursor = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut dtd_cursor);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        writer.start_file("[Content_Types].xml", opts).unwrap();
        writer
            .write_all(br#"<?xml version="1.0"?><!DOCTYPE foo [<!ENTITY xxe "secret">]><Types/>"#)
            .unwrap();
        writer.finish().unwrap();
    }
    let dtd_err =
        preflight_and_extract_zip_parts(dtd_cursor.get_ref(), ArchiveBudget::ooxml()).unwrap_err();
    assert_eq!(dtd_err.code, office_codes::XML_DOCTYPE_UNSUPPORTED);
}

#[test]
fn emf_wmf_metafiles_ods_read_only_and_legacy_ole2_routing_work() {
    // WMF -> bounded script-free SVG
    let wmf = build_minimal_placeable_wmf();
    let wmf_payload = convert_metafile_to_svg(&wmf).expect("convert wmf");
    assert_eq!(wmf_payload.kind, OfficeMetafileKind::Wmf);
    let wmf_svg = String::from_utf8(wmf_payload.svg_bytes).expect("utf8 svg");
    assert!(wmf_svg.starts_with("<svg"));
    assert!(!wmf_svg.to_ascii_lowercase().contains("<script"));

    // EMF -> bounded script-free SVG via unified OfficeDocumentSession
    let emf = build_minimal_emf();
    let emf_session = OfficeDocumentSession::open_bytes(
        None,
        Some("diagram.emf".to_owned()),
        None,
        emf,
        false,
        None,
    )
    .expect("open emf session");
    let emf_snap = emf_session.snapshot().unwrap();
    assert_eq!(emf_snap.engine, OfficeEngineFamily::Metafile);
    assert_eq!(emf_snap.access_mode, OfficeAccessMode::ReadOnlyFormat);
    let emf_meta = emf_session.read_metafile().expect("read metafile");
    assert_eq!(emf_meta.kind, OfficeMetafileKind::Emf);
    assert!(emf_meta.width_px > 0 && emf_meta.height_px > 0);

    // ODS -> read-only fallback
    let ods = build_minimal_ods();
    let ods_session = OfficeDocumentSession::open_bytes(
        None,
        Some("budget.ods".to_owned()),
        None,
        ods,
        false,
        None,
    )
    .expect("open ods");
    assert_eq!(ods_session.engine(), OfficeEngineFamily::OdsReadOnly);
    let ods_vp = ods_session
        .read_xlsx_viewport(0, 0, 0, 10, 5, None)
        .expect("read ods viewport");
    assert_eq!(ods_vp.sheet_name, "Metrics");
    assert_eq!(ods_vp.cells.len(), 4);
    assert_eq!(ods_session.search("4200", false, 5).unwrap().hits.len(), 1);

    // Legacy OLE2 binary header disguised with `.docx` extension -> LegacyUnsupported
    let mut ole2 = vec![0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
    ole2.extend_from_slice(&[0u8; 64]);
    let ole2_session = OfficeDocumentSession::open_bytes(
        None,
        Some("legacy_disguised.docx".to_owned()),
        None,
        ole2,
        false,
        None,
    )
    .expect("classify legacy ole2");
    let ole2_snap = ole2_session.snapshot().unwrap();
    assert_eq!(ole2_snap.engine, OfficeEngineFamily::LegacyUnsupported);
    let OfficeFormatSummary::Unsupported(unsupported) = ole2_snap.summary else {
        panic!("expected unsupported summary");
    };
    assert_eq!(
        unsupported.reason_code,
        office_codes::LEGACY_BINARY_UNSUPPORTED
    );
    assert!(unsupported.system_open_available);
}

#[test]
fn isolated_worker_executes_renders_handles_crash_timeout_cancel_and_redacts_sentinels() {
    let dir = HomeTmpTestDir::new("worker");
    let worker_bin = worker_bin_path();
    let cancel_none = OfficeCancellationToken::new();

    // 1. Real child-process open + render + PDF export on a DOCX file
    let docx_path = dir.path().join("contract.docx");
    fs::write(
        &docx_path,
        generate_blank_ooxml(OfficeCreateKind::Docx).unwrap(),
    )
    .unwrap();

    let open_exec = run_isolated_office_job(
        &OfficeWorkerJob::PreflightAndOpen {
            document_path: docx_path.clone(),
            instantiate_template_as_new: false,
        },
        OFFICE_WORKER_TIMEOUT,
        &cancel_none,
        OfficeWorkerFaultMode::None,
        Some(&worker_bin),
    );
    assert_eq!(open_exec.disposition, OfficeWorkerDisposition::CleanExit);
    assert!(open_exec.child_started && open_exec.child_reaped);
    let Ok(OfficeWorkerOutput::Opened { snapshot, .. }) = open_exec.result else {
        panic!("expected opened worker output");
    };
    assert_eq!(snapshot.engine, OfficeEngineFamily::Docx);

    let render_exec = run_isolated_office_job(
        &OfficeWorkerJob::RenderPage {
            document_path: docx_path.clone(),
            target: OfficeRenderTarget::DocxPage { page_index: 0 },
            scale: 1.0,
        },
        OFFICE_WORKER_TIMEOUT,
        &cancel_none,
        OfficeWorkerFaultMode::None,
        Some(&worker_bin),
    );
    assert_eq!(render_exec.disposition, OfficeWorkerDisposition::CleanExit);
    let Ok(OfficeWorkerOutput::Rendered(rendered)) = render_exec.result else {
        panic!("expected rendered worker output");
    };
    assert_eq!(&rendered.png_bytes[..8], b"\x89PNG\r\n\x1a\n");

    // 2. Real child-process EMF conversion
    let emf_path = dir.path().join("figure.emf");
    fs::write(&emf_path, build_minimal_emf()).unwrap();
    let emf_exec = run_isolated_office_job(
        &OfficeWorkerJob::ConvertMetafile {
            document_path: emf_path,
        },
        OFFICE_WORKER_TIMEOUT,
        &cancel_none,
        OfficeWorkerFaultMode::None,
        Some(&worker_bin),
    );
    assert_eq!(emf_exec.disposition, OfficeWorkerDisposition::CleanExit);
    let Ok(OfficeWorkerOutput::ConvertedMetafile(emf_out)) = emf_exec.result else {
        panic!("expected converted metafile");
    };
    assert!(emf_out.svg_bytes.starts_with(b"<svg"));

    // 3. Injected worker crash -> reaped + `office_worker_crashed`
    let crash_exec = run_isolated_office_job(
        &OfficeWorkerJob::ExportPdf {
            document_path: docx_path.clone(),
        },
        OFFICE_WORKER_TIMEOUT,
        &cancel_none,
        OfficeWorkerFaultMode::Crash,
        Some(&worker_bin),
    );
    assert_eq!(crash_exec.disposition, OfficeWorkerDisposition::Crashed);
    assert!(crash_exec.child_started && crash_exec.child_reaped);
    assert_eq!(
        crash_exec.result.unwrap_err().code,
        office_codes::WORKER_CRASHED
    );

    // 4. Injected worker hang -> killed + reaped + `office_worker_timeout`
    let hang_exec = run_isolated_office_job(
        &OfficeWorkerJob::ExportPdf {
            document_path: docx_path.clone(),
        },
        Duration::from_millis(160),
        &cancel_none,
        OfficeWorkerFaultMode::Hang,
        Some(&worker_bin),
    );
    assert_eq!(hang_exec.disposition, OfficeWorkerDisposition::TimedOut);
    assert!(hang_exec.child_started && hang_exec.child_reaped);
    assert_eq!(
        hang_exec.result.unwrap_err().code,
        office_codes::WORKER_TIMEOUT
    );

    // 5. Pre-cancelled token -> `office_cancelled` without spawning child
    let cancelled = OfficeCancellationToken::new();
    cancelled.cancel();
    let cancel_exec = run_isolated_office_job(
        &OfficeWorkerJob::ExportPdf {
            document_path: docx_path,
        },
        OFFICE_WORKER_TIMEOUT,
        &cancelled,
        OfficeWorkerFaultMode::None,
        Some(&worker_bin),
    );
    assert_eq!(cancel_exec.disposition, OfficeWorkerDisposition::Cancelled);
    assert!(!cancel_exec.child_started);
    assert_eq!(
        cancel_exec.result.unwrap_err().code,
        office_codes::CANCELLED
    );

    // 6. Redaction sentinel check: malformed XML containing secret content at a secret path
    let secret_dir = dir.path().join("SECRET_PATH_SENTINEL_9941");
    fs::create_dir_all(&secret_dir).unwrap();
    let bad_file = secret_dir.join("CONFIDENTIAL_CLIENT_NAME.docx");
    let mut bad_zip = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut bad_zip);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        writer.start_file("word/document.xml", opts).unwrap();
        writer
            .write_all(b"<w:document><unclosed>SECRET_DOC_TEXT_8821</w:document>")
            .unwrap();
        writer.finish().unwrap();
    }
    fs::write(&bad_file, bad_zip.into_inner()).unwrap();

    let bad_exec = run_isolated_office_job(
        &OfficeWorkerJob::PreflightAndOpen {
            document_path: bad_file,
            instantiate_template_as_new: false,
        },
        OFFICE_WORKER_TIMEOUT,
        &cancel_none,
        OfficeWorkerFaultMode::None,
        Some(&worker_bin),
    );
    let err = bad_exec.result.unwrap_err();
    let serialized_err = serde_json::to_string(&err).unwrap();
    assert!(!serialized_err.contains("SECRET_PATH_SENTINEL_9941"));
    assert!(!serialized_err.contains("CONFIDENTIAL_CLIENT_NAME"));
    assert!(!serialized_err.contains("SECRET_DOC_TEXT_8821"));
}

#[test]
fn history_undo_redo_markdown_export_ttc_font_unpacking_and_vsdx_reserved_work() {
    // 1. Undo / Redo + Markdown export on DOCX and XLSX
    let mut docx =
        OfficeDocumentSession::create_new(None, OfficeCreateKind::Docx, None, None).unwrap();
    let v0 = docx.snapshot().unwrap().doc_version;
    let edit = docx
        .apply_edits(&OfficeEditRequest {
            expect_version: v0,
            operations: vec![OfficeEditOperation::DocxReplaceParagraphText {
                paragraph_index: 0,
                text: "中文与 English 混合排版验证".to_owned(),
            }],
        })
        .unwrap();
    assert!(edit.applied);
    assert!(docx.export_markdown().unwrap().contains("混合排版验证"));

    // Render CJK + Latin page through HybridFontProvider (exercises wqy-microhei.ttc unpacking when workspace assets exist)
    let page = docx
        .render_target(&OfficeRenderTarget::DocxPage { page_index: 0 }, 1.0)
        .expect("render cjk docx page");
    assert!(page.width_px > 100 && page.height_px > 100);

    let after_undo = docx.step_history(false).expect("undo docx");
    assert!(!after_undo.dirty);
    assert!(after_undo.can_redo);
    let after_redo = docx.step_history(true).expect("redo docx");
    assert!(after_redo.dirty);
    assert!(after_redo.can_undo);

    let mut xlsx =
        OfficeDocumentSession::create_new(None, OfficeCreateKind::Xlsx, None, None).unwrap();
    let xv0 = xlsx.snapshot().unwrap().doc_version;
    xlsx.apply_edits(&OfficeEditRequest {
        expect_version: xv0,
        operations: vec![OfficeEditOperation::XlsxSetCellInput {
            sheet_index: 0,
            cell_a1: "B2".to_owned(),
            input: "9876".to_owned(),
        }],
    })
    .unwrap();
    assert!(xlsx.export_markdown().unwrap().contains("9876"));
    let x_undone = xlsx.step_history(false).expect("undo xlsx");
    assert!(!x_undone.dirty);

    let pptx = OfficeDocumentSession::create_new(None, OfficeCreateKind::Pptx, None, None).unwrap();
    let _ = pptx.export_markdown().expect("export pptx markdown");

    // 2. Visio `.vsdx` package routes cleanly to `VsdxReserved` without attempting XML story edits
    let vsdx_parts = vec![
        (
            "[Content_Types].xml".to_owned(),
            br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/visio/document.xml" ContentType="application/vnd.ms-visio.drawing.main+xml"/>
</Types>"#
                .to_vec(),
        ),
        (
            "_rels/.rels".to_owned(),
            br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.microsoft.com/visio/2010/relationships/document" Target="visio/document.xml"/>
</Relationships>"#
                .to_vec(),
        ),
        (
            "visio/document.xml".to_owned(),
            br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><VisioDocument/>"#.to_vec(),
        ),
    ];
    let vsdx_bytes = betteroffice_opc::rezip_parts(&vsdx_parts).unwrap();
    let vsdx_session = OfficeDocumentSession::open_bytes(
        None,
        Some("architecture.vsdx".to_owned()),
        None,
        vsdx_bytes,
        false,
        None,
    )
    .expect("open vsdx reserved");
    let vsdx_snap = vsdx_session.snapshot().unwrap();
    assert_eq!(vsdx_snap.engine, OfficeEngineFamily::VsdxReserved);
    assert_eq!(vsdx_snap.detected_extension, "vsdx");
}

#[test]
fn non_paraid_docx_table_indexing_alignment_row_ops_and_xlsx_clear_range_work() {
    // 1. Build a valid OOXML DOCX without w14:paraId attributes containing a table between paragraphs.
    let docx_parts = vec![
        (
            "[Content_Types].xml".to_owned(),
            br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
</Types>"#
                .to_vec(),
        ),
        (
            "_rels/.rels".to_owned(),
            br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>"#
                .to_vec(),
        ),
        (
            "word/document.xml".to_owned(),
            br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p><w:r><w:t>Lead Title</w:t></w:r></w:p>
    <w:tbl>
      <w:tr>
        <w:tc><w:p><w:r><w:t>Col A</w:t></w:r></w:p></w:tc>
        <w:tc><w:p><w:r><w:t>Col B</w:t></w:r></w:p></w:tc>
      </w:tr>
      <w:tr>
        <w:tc><w:p><w:r><w:t>Val 1</w:t></w:r></w:p></w:tc>
        <w:tc><w:p><w:r><w:t>Val 2</w:t></w:r></w:p></w:tc>
      </w:tr>
    </w:tbl>
    <w:p><w:r><w:t>Post Table Summary</w:t></w:r></w:p>
  </w:body>
</w:document>"#
                .to_vec(),
        ),
    ];
    let raw_docx = betteroffice_opc::rezip_parts(&docx_parts).unwrap();
    let mut session = OfficeDocumentSession::open_bytes(
        None,
        Some("table_no_paraid.docx".to_owned()),
        None,
        raw_docx,
        false,
        None,
    )
    .expect("open non-paraId docx");

    let outline = session.read_outline(0, 50).expect("read outline");
    assert_eq!(outline.docx_blocks.len(), 3);
    // Block 0: p0, Block 1: table:0 (cells p1..p4), Block 2: p5 (NOT p1!)
    match &outline.docx_blocks[1] {
        vibex_core::OfficeDocxFlowBlock::Table { anchor, rows } => {
            assert_eq!(anchor, "table:0");
            assert_eq!(rows[0][0].para_anchor.as_deref(), Some("p1"));
            assert_eq!(rows[1][1].para_anchor.as_deref(), Some("p4"));
        }
        other => panic!("expected table block, got {other:?}"),
    }
    match &outline.docx_blocks[2] {
        vibex_core::OfficeDocxFlowBlock::Paragraph { anchor, text, .. } => {
            assert_eq!(anchor, "p5");
            assert_eq!(text, "Post Table Summary");
        }
        other => panic!("expected post-table paragraph p5, got {other:?}"),
    }

    let v0 = session.snapshot().unwrap().doc_version;
    let outcome = session
        .apply_edits(&OfficeEditRequest {
            expect_version: v0,
            operations: vec![
                OfficeEditOperation::DocxReplaceParagraphText {
                    paragraph_index: 5,
                    text: "Updated Post-Table Conclusion".to_owned(),
                },
                OfficeEditOperation::DocxFormatParagraph {
                    anchor: "p0".to_owned(),
                    bold: Some(true),
                    italic: None,
                    underline: None,
                    strike: None,
                    alignment: Some("center".to_owned()),
                    text_color: None,
                    highlight_color: None,
                    font_size_pt: None,
                    line_spacing_pct: None,
                    indent_delta: None,
                    clear_formatting: false,
                },
                OfficeEditOperation::DocxAddTableRow {
                    table_anchor: "table:0".to_owned(),
                    after_row: Some(1),
                },
            ],
        })
        .expect("apply non-paraId edits");
    assert!(outcome.applied, "refusal: {:?}", outcome.refusal);

    let updated = session.read_outline(0, 50).unwrap();
    match &updated.docx_blocks[0] {
        vibex_core::OfficeDocxFlowBlock::Paragraph {
            bold, alignment, ..
        } => {
            assert!(*bold);
            assert_eq!(alignment.as_deref(), Some("center"));
        }
        other => panic!("unexpected block 0: {other:?}"),
    }
    match &updated.docx_blocks[1] {
        vibex_core::OfficeDocxFlowBlock::Table { rows, .. } => {
            assert_eq!(rows.len(), 3, "row should have been added to table:0");
        }
        other => panic!("unexpected block 1: {other:?}"),
    }
    assert!(
        session
            .export_markdown()
            .unwrap()
            .contains("Updated Post-Table Conclusion")
    );

    // 2. XlsxClearRange clears cells and recalculates dependent formulas.
    let mut wb =
        OfficeDocumentSession::create_new(None, OfficeCreateKind::Xlsx, None, None).unwrap();
    let wv0 = wb.snapshot().unwrap().doc_version;
    let seeded = wb
        .apply_edits(&OfficeEditRequest {
            expect_version: wv0,
            operations: vec![
                OfficeEditOperation::XlsxSetCellInput {
                    sheet_index: 0,
                    cell_a1: "Sheet1!A1".to_owned(),
                    input: "40".to_owned(),
                },
                OfficeEditOperation::XlsxSetCellInput {
                    sheet_index: 0,
                    cell_a1: "Sheet1!A2".to_owned(),
                    input: "60".to_owned(),
                },
                OfficeEditOperation::XlsxSetCellInput {
                    sheet_index: 0,
                    cell_a1: "A3".to_owned(),
                    input: "=SUM(A1:A2)".to_owned(),
                },
            ],
        })
        .unwrap();
    assert!(seeded.applied);

    let vp_before = wb
        .read_xlsx_viewport(0, 0, 0, 10, 4, Some("Sheet1!A1:A2"))
        .unwrap();
    assert_eq!(
        vp_before.selection_stats.as_ref().and_then(|s| s.sum),
        Some(100.0)
    );

    let cleared = wb
        .apply_edits(&OfficeEditRequest {
            expect_version: seeded.doc_version,
            operations: vec![OfficeEditOperation::XlsxClearRange {
                sheet_index: 0,
                range_a1: "Sheet1!A1:A2".to_owned(),
            }],
        })
        .unwrap();
    assert!(cleared.applied);
    let vp_after = wb.read_xlsx_viewport(0, 0, 0, 10, 4, None).unwrap();
    let sum_cell = vp_after.cells.iter().find(|c| c.a1 == "A3").unwrap();
    assert_eq!(sum_cell.display_value, "0");

    // Atomic multi-row, multi-column paste (`XlsxSetRangeInputs`) populates an entire
    // 2D matrix, recalculates dependent formulas in one pass, and undoes/redoes in a single step.
    let pasted = wb
        .apply_edits(&OfficeEditRequest {
            expect_version: cleared.doc_version,
            operations: vec![OfficeEditOperation::XlsxSetRangeInputs {
                sheet_index: 0,
                range_a1: "Sheet1!B2:D4".to_owned(),
                inputs: vec![
                    vec!["Item".to_owned(), "Qty".to_owned(), "Total".to_owned()],
                    vec!["Pen".to_owned(), "12".to_owned(), "=C3*5".to_owned()],
                    vec!["Book".to_owned(), "8".to_owned(), "=C4*15".to_owned()],
                ],
            }],
        })
        .unwrap();
    assert!(pasted.applied);
    let vp_pasted = wb
        .read_xlsx_viewport(0, 0, 0, 10, 6, Some("Sheet1!D3:D4"))
        .unwrap();
    let d3 = vp_pasted.cells.iter().find(|c| c.a1 == "D3").unwrap();
    let d4 = vp_pasted.cells.iter().find(|c| c.a1 == "D4").unwrap();
    assert_eq!(d3.display_value, "60");
    assert_eq!(d4.display_value, "120");
    assert_eq!(
        vp_pasted.selection_stats.as_ref().and_then(|s| s.sum),
        Some(180.0)
    );

    // One single Undo reverts the entire 3x3 pasted matrix at once.
    let undone_snap = wb.step_history(false).unwrap();
    assert!(undone_snap.can_redo);
    let vp_undone = wb.read_xlsx_viewport(0, 0, 0, 10, 6, None).unwrap();
    assert!(!vp_undone.cells.iter().any(|c| c.a1 == "B2"));
    assert!(!vp_undone.cells.iter().any(|c| c.a1 == "D4"));

    // One single Redo restores the entire 3x3 matrix and formula results.
    let redone_snap = wb.step_history(true).unwrap();
    assert!(redone_snap.can_undo);
    let vp_redone = wb.read_xlsx_viewport(0, 0, 0, 10, 6, None).unwrap();
    assert_eq!(
        vp_redone
            .cells
            .iter()
            .find(|c| c.a1 == "D4")
            .map(|c| c.display_value.as_str()),
        Some("120")
    );

    // Same-sheet cut-and-move (`XlsxMoveRange`) clears vacated source cells, moves
    // overlapping or disjoint blocks, rewrites dependent formulas (`=SUM(C3:C4)` -> `=SUM(E5:E6)`),
    // and undoes in a single step.
    let with_sum = wb
        .apply_edits(&OfficeEditRequest {
            expect_version: redone_snap.doc_version,
            operations: vec![OfficeEditOperation::XlsxSetCellInput {
                sheet_index: 0,
                cell_a1: "A5".to_owned(),
                input: "=SUM(C3:C4)".to_owned(),
            }],
        })
        .unwrap();
    assert!(with_sum.applied);
    let moved_same = wb
        .apply_edits(&OfficeEditRequest {
            expect_version: with_sum.doc_version,
            operations: vec![OfficeEditOperation::XlsxMoveRange {
                source_sheet_index: 0,
                source_range_a1: "Sheet1!B2:D4".to_owned(),
                target_sheet_index: 0,
                target_cell_a1: "D4".to_owned(),
            }],
        })
        .unwrap();
    assert!(moved_same.applied);
    let vp_moved = wb.read_xlsx_viewport(0, 0, 0, 10, 8, None).unwrap();
    assert!(!vp_moved.cells.iter().any(|c| c.a1 == "B2"));
    assert!(!vp_moved.cells.iter().any(|c| c.a1 == "C3"));
    assert_eq!(
        vp_moved
            .cells
            .iter()
            .find(|c| c.a1 == "D4")
            .map(|c| c.display_value.as_str()),
        Some("Item")
    );
    assert_eq!(
        vp_moved
            .cells
            .iter()
            .find(|c| c.a1 == "F6")
            .map(|c| c.display_value.as_str()),
        Some("120")
    );
    let a5_sum = vp_moved.cells.iter().find(|c| c.a1 == "A5").unwrap();
    assert_eq!(a5_sum.display_value, "20");
    assert_eq!(a5_sum.formula.as_deref(), Some("=SUM(E5:E6)"));

    // Cross-sheet cut-and-move atomically moves cells to Sheet2 and clears Sheet1 in 1 Undo step.
    let added_sheet = wb
        .apply_edits(&OfficeEditRequest {
            expect_version: moved_same.doc_version,
            operations: vec![OfficeEditOperation::XlsxAddSheet {
                name: Some("Archive".to_owned()),
            }],
        })
        .unwrap();
    assert!(added_sheet.applied);
    let moved_cross = wb
        .apply_edits(&OfficeEditRequest {
            expect_version: added_sheet.doc_version,
            operations: vec![OfficeEditOperation::XlsxMoveRange {
                source_sheet_index: 0,
                source_range_a1: "D4:E6".to_owned(),
                target_sheet_index: 1,
                target_cell_a1: "A1".to_owned(),
            }],
        })
        .unwrap();
    assert!(moved_cross.applied);
    let vp_s0 = wb.read_xlsx_viewport(0, 0, 0, 10, 8, None).unwrap();
    assert!(!vp_s0.cells.iter().any(|c| c.a1 == "D4"));
    let vp_s1 = wb.read_xlsx_viewport(1, 0, 0, 10, 8, None).unwrap();
    assert_eq!(
        vp_s1
            .cells
            .iter()
            .find(|c| c.a1 == "B2")
            .map(|c| c.display_value.as_str()),
        Some("12")
    );
    let undone_cross = wb.step_history(false).unwrap();
    assert!(undone_cross.can_redo);
    let vp_s0_restored = wb.read_xlsx_viewport(0, 0, 0, 10, 8, None).unwrap();
    assert_eq!(
        vp_s0_restored
            .cells
            .iter()
            .find(|c| c.a1 == "D4")
            .map(|c| c.display_value.as_str()),
        Some("Item")
    );
}

#[test]
fn xlsx_smart_fill_pptx_shape_slide_ops_docx_table_list_and_cross_suite_replace_work() {
    // 1. XLSX Smart Fill (formulas + arithmetic progression + numbered labels + ISO dates + weekdays)
    let mut wb =
        OfficeDocumentSession::create_new(None, OfficeCreateKind::Xlsx, None, None).unwrap();
    let v0 = wb.snapshot().unwrap().doc_version;
    let seeded = wb
        .apply_edits(&OfficeEditRequest {
            expect_version: v0,
            operations: vec![
                OfficeEditOperation::XlsxSetCellInput {
                    sheet_index: 0,
                    cell_a1: "F1".to_owned(),
                    input: "3".to_owned(),
                },
                OfficeEditOperation::XlsxSetRangeInputs {
                    sheet_index: 0,
                    range_a1: "A1:E2".to_owned(),
                    inputs: vec![
                        vec![
                            "第1周".to_owned(),
                            "10".to_owned(),
                            "=B1*$F$1".to_owned(),
                            "2026-05-30".to_owned(),
                            "周六".to_owned(),
                        ],
                        vec![
                            "第2周".to_owned(),
                            "20".to_owned(),
                            "=B2*$F$1".to_owned(),
                            "2026-05-31".to_owned(),
                            "周日".to_owned(),
                        ],
                    ],
                },
                OfficeEditOperation::XlsxSetRangeNumberFormat {
                    sheet_index: 0,
                    range_a1: "D1:D2".to_owned(),
                    format_pattern: "yyyy-mm-dd".to_owned(),
                },
            ],
        })
        .unwrap();
    assert!(seeded.applied);

    let filled = wb
        .apply_edits(&OfficeEditRequest {
            expect_version: seeded.doc_version,
            operations: vec![OfficeEditOperation::XlsxFillRange {
                sheet_index: 0,
                source_range_a1: "A1:E2".to_owned(),
                target_range_a1: "A1:E4".to_owned(),
            }],
        })
        .unwrap();
    assert!(filled.applied);
    let vp = wb.read_xlsx_viewport(0, 0, 0, 10, 8, None).unwrap();
    let val_at = |a1: &str| {
        vp.cells
            .iter()
            .find(|c| c.a1 == a1)
            .map(|c| c.display_value.as_str())
    };
    assert_eq!(val_at("A3"), Some("第3周"));
    assert_eq!(val_at("A4"), Some("第4周"));
    assert_eq!(val_at("B3"), Some("30"));
    assert_eq!(val_at("B4"), Some("40"));
    assert_eq!(val_at("C3"), Some("90"));
    assert_eq!(val_at("C4"), Some("120"));
    assert_eq!(val_at("D3"), Some("2026-06-01"));
    assert_eq!(val_at("D4"), Some("2026-06-02"));
    assert_eq!(val_at("E3"), Some("周一"));
    assert_eq!(val_at("E4"), Some("周二"));

    // Replace text across workbook & delete row
    let replaced_xlsx = wb
        .apply_edits(&OfficeEditRequest {
            expect_version: filled.doc_version,
            operations: vec![
                OfficeEditOperation::ReplaceDocumentText {
                    query: "周".to_owned(),
                    replacement: "阶段".to_owned(),
                    replace_all: true,
                    match_case: false,
                },
                OfficeEditOperation::XlsxDeleteRows {
                    sheet_index: 0,
                    range_a1: "A4".to_owned(),
                },
            ],
        })
        .unwrap();
    assert!(replaced_xlsx.applied);
    let vp2 = wb.read_xlsx_viewport(0, 0, 0, 10, 8, None).unwrap();
    assert_eq!(
        vp2.cells
            .iter()
            .find(|c| c.a1 == "A3")
            .map(|c| c.display_value.as_str()),
        Some("第3阶段")
    );
    assert!(!vp2.cells.iter().any(|c| c.a1 == "A4"));

    // 2. DOCX table insertion, column add/delete, list toggle, and document replace
    let mut doc =
        OfficeDocumentSession::create_new(None, OfficeCreateKind::Docx, None, None).unwrap();
    let dv0 = doc.snapshot().unwrap().doc_version;
    let d_ed = doc
        .apply_edits(&OfficeEditRequest {
            expect_version: dv0,
            operations: vec![
                OfficeEditOperation::DocxReplaceParagraphText {
                    paragraph_index: 0,
                    text: "Project Alpha milestone".to_owned(),
                },
                OfficeEditOperation::DocxToggleList {
                    anchor: "p0".to_owned(),
                    ordered: false,
                },
                OfficeEditOperation::DocxInsertTable {
                    after_anchor: "p0".to_owned(),
                    rows: 2,
                    cols: 2,
                },
                OfficeEditOperation::DocxAddTableColumn {
                    table_anchor: "table:0".to_owned(),
                    after_col: None,
                },
                OfficeEditOperation::ReplaceDocumentText {
                    query: "alpha".to_owned(),
                    replacement: "Omega".to_owned(),
                    replace_all: true,
                    match_case: false,
                },
            ],
        })
        .unwrap();
    assert!(d_ed.applied);
    let md = doc.export_markdown().unwrap();
    assert!(md.contains("• Project Omega milestone"), "markdown: {md}");
    assert!(md.contains("列 3"), "markdown: {md}");

    // 3. PPTX shape duplication, layering, slide reorder, and presentation replace
    let mut deck =
        OfficeDocumentSession::create_new(None, OfficeCreateKind::Pptx, None, None).unwrap();
    let pv0 = deck.snapshot().unwrap().doc_version;
    let p1 = deck
        .apply_edits(&OfficeEditRequest {
            expect_version: pv0,
            operations: vec![
                OfficeEditOperation::PptxAddPresetShape {
                    slide_index: 0,
                    geometry: "roundRect".to_owned(),
                    text: Some("Draft Strategy".to_owned()),
                    fill_color: Some("#EEF2FF".to_owned()),
                },
                OfficeEditOperation::PptxInsertSlide { index: 1 },
            ],
        })
        .unwrap();
    assert!(p1.applied);
    let rendered = deck
        .render_target(&OfficeRenderTarget::PptxSlide { slide_index: 0 }, 1.0)
        .unwrap();
    let shape_anchor = &rendered.interactive_boxes.last().unwrap().anchor;
    let shape_id = shape_anchor
        .rsplit_once("/shape-")
        .map(|(_, id)| id.to_owned())
        .unwrap();
    let p2 = deck
        .apply_edits(&OfficeEditRequest {
            expect_version: p1.doc_version,
            operations: vec![
                OfficeEditOperation::PptxDuplicateShape {
                    slide_index: 0,
                    shape_id: shape_id.clone(),
                },
                OfficeEditOperation::PptxReorderShape {
                    slide_index: 0,
                    shape_id,
                    to_front: false,
                    step_only: false,
                },
                OfficeEditOperation::ReplaceDocumentText {
                    query: "Draft".to_owned(),
                    replacement: "Approved".to_owned(),
                    replace_all: true,
                    match_case: false,
                },
                OfficeEditOperation::PptxMoveSlide {
                    from_index: 0,
                    to_index: 1,
                },
            ],
        })
        .unwrap();
    assert!(p2.applied);
    let hits = deck.search("Approved Strategy", false, 10).unwrap();
    assert_eq!(hits.hits.len(), 2);
    assert!(hits.hits.iter().all(|h| h.anchor.starts_with("slide-2/")));
}

#[test]
fn xlsx_conditional_formats_and_sheet_copy_move_round_trip() {
    let mut workbook =
        OfficeDocumentSession::create_new(None, OfficeCreateKind::Xlsx, None, None).unwrap();
    let initial_version = workbook.snapshot().unwrap().doc_version;
    let seeded = workbook
        .apply_edits(&OfficeEditRequest {
            expect_version: initial_version,
            operations: vec![
                OfficeEditOperation::XlsxSetCellInput {
                    sheet_index: 0,
                    cell_a1: "A1".to_owned(),
                    input: "8".to_owned(),
                },
                OfficeEditOperation::XlsxSetCellInput {
                    sheet_index: 0,
                    cell_a1: "A2".to_owned(),
                    input: "=A1/2".to_owned(),
                },
                OfficeEditOperation::XlsxSetCellInput {
                    sheet_index: 0,
                    cell_a1: "A3".to_owned(),
                    input: "duplicate".to_owned(),
                },
                OfficeEditOperation::XlsxSetCellInput {
                    sheet_index: 0,
                    cell_a1: "A4".to_owned(),
                    input: "duplicate".to_owned(),
                },
                OfficeEditOperation::XlsxSetCellInput {
                    sheet_index: 0,
                    cell_a1: "B1".to_owned(),
                    input: "Merged header".to_owned(),
                },
                OfficeEditOperation::XlsxMergeCells {
                    sheet_index: 0,
                    range_a1: "B1:C1".to_owned(),
                },
                OfficeEditOperation::XlsxSetFreezePanes {
                    sheet_index: 0,
                    frozen_rows: 1,
                    frozen_cols: 0,
                },
                OfficeEditOperation::XlsxSetColumnWidth {
                    sheet_index: 0,
                    range_a1: "C1".to_owned(),
                    width_pt: Some(137),
                },
                OfficeEditOperation::XlsxAddConditionalFormat {
                    sheet_index: 0,
                    range_a1: "A1:A2".to_owned(),
                    rule_type: "cellIs".to_owned(),
                    operator: Some("greaterThan".to_owned()),
                    formulas: vec!["5".to_owned()],
                    fill_color: Some("#FFF2CC".to_owned()),
                    text_color: Some("#7F6000".to_owned()),
                    bold: None,
                    italic: None,
                },
                OfficeEditOperation::XlsxAddConditionalFormat {
                    sheet_index: 0,
                    range_a1: "A3:A4".to_owned(),
                    rule_type: "duplicateValues".to_owned(),
                    operator: None,
                    formulas: Vec::new(),
                    fill_color: Some("#FCE4D6".to_owned()),
                    text_color: Some("#9C0006".to_owned()),
                    bold: None,
                    italic: None,
                },
            ],
        })
        .unwrap();
    assert!(seeded.applied, "refusal: {:?}", seeded.refusal);

    let source = workbook.read_xlsx_viewport(0, 0, 0, 10, 4, None).unwrap();
    assert_eq!(
        source
            .cells
            .iter()
            .find(|cell| cell.a1 == "A1")
            .unwrap()
            .fill_color
            .as_deref(),
        Some("#FFF2CC")
    );
    assert_eq!(
        source
            .cells
            .iter()
            .find(|cell| cell.a1 == "A2")
            .unwrap()
            .fill_color
            .as_deref(),
        Some("#ffffff")
    );
    assert_eq!(
        source
            .cells
            .iter()
            .find(|cell| cell.a1 == "A3")
            .unwrap()
            .fill_color
            .as_deref(),
        Some("#FCE4D6")
    );
    assert_eq!(
        source
            .cells
            .iter()
            .find(|cell| cell.a1 == "A4")
            .unwrap()
            .fill_color
            .as_deref(),
        Some("#FCE4D6")
    );

    let duplicated = workbook
        .apply_edits(&OfficeEditRequest {
            expect_version: seeded.doc_version,
            operations: vec![OfficeEditOperation::XlsxDuplicateSheet {
                sheet_index: 0,
                new_name: None,
            }],
        })
        .unwrap();
    assert!(duplicated.applied, "refusal: {:?}", duplicated.refusal);

    let copied = workbook.read_xlsx_viewport(1, 0, 0, 10, 4, None).unwrap();
    assert_eq!(copied.sheet_name, "Sheet1 (2)");
    assert_eq!(copied.frozen_rows, 1);
    assert!((copied.column_widths_pt[2] - 137.0).abs() <= 0.5);
    assert_eq!(
        copied
            .cells
            .iter()
            .find(|cell| cell.a1 == "A2")
            .unwrap()
            .formula
            .as_deref(),
        Some("=A1/2")
    );
    assert_eq!(
        copied
            .cells
            .iter()
            .find(|cell| cell.a1 == "A1")
            .unwrap()
            .fill_color
            .as_deref(),
        Some("#FFF2CC")
    );
    assert_eq!(
        copied
            .cells
            .iter()
            .find(|cell| cell.a1 == "A3")
            .unwrap()
            .fill_color
            .as_deref(),
        Some("#FCE4D6")
    );
    assert_eq!(
        copied
            .cells
            .iter()
            .find(|cell| cell.a1 == "B1")
            .unwrap()
            .merge_span,
        Some((1, 2))
    );

    let cleared = workbook
        .apply_edits(&OfficeEditRequest {
            expect_version: duplicated.doc_version,
            operations: vec![OfficeEditOperation::XlsxClearConditionalFormats {
                sheet_index: 0,
                range_a1: None,
            }],
        })
        .unwrap();
    assert!(cleared.applied, "refusal: {:?}", cleared.refusal);
    let cleared_source = workbook.read_xlsx_viewport(0, 0, 0, 10, 4, None).unwrap();
    assert_eq!(
        cleared_source
            .cells
            .iter()
            .find(|cell| cell.a1 == "A1")
            .unwrap()
            .fill_color
            .as_deref(),
        Some("#ffffff")
    );

    let moved = workbook
        .apply_edits(&OfficeEditRequest {
            expect_version: cleared.doc_version,
            operations: vec![OfficeEditOperation::XlsxMoveSheet {
                from_index: 0,
                to_index: 1,
            }],
        })
        .unwrap();
    assert!(moved.applied, "refusal: {:?}", moved.refusal);
    let snapshot = workbook.snapshot().unwrap();
    let OfficeFormatSummary::Xlsx(summary) = snapshot.summary else {
        panic!("expected XLSX summary");
    };
    assert_eq!(summary.sheets[0].name, "Sheet1 (2)");
    assert_eq!(summary.sheets[1].name, "Sheet1");

    let (saved, verification) = workbook.save_in_place_bytes().unwrap();
    assert!(verification.passed, "{verification:?}");
    let reopened = OfficeDocumentSession::open_bytes(
        None,
        Some("copied.xlsx".to_owned()),
        None,
        saved,
        false,
        None,
    )
    .unwrap();
    let reopened_snapshot = reopened.snapshot().unwrap();
    let OfficeFormatSummary::Xlsx(reopened_summary) = reopened_snapshot.summary else {
        panic!("expected reopened XLSX summary");
    };
    assert_eq!(reopened_summary.sheets[0].name, "Sheet1 (2)");
    assert_eq!(reopened_summary.sheets[1].name, "Sheet1");
    let reopened_copy = reopened.read_xlsx_viewport(0, 0, 0, 10, 4, None).unwrap();
    assert_eq!(
        reopened_copy
            .cells
            .iter()
            .find(|cell| cell.a1 == "A3")
            .unwrap()
            .fill_color
            .as_deref(),
        Some("#fce4d6")
    );
}

#[test]
fn xlsx_arbitrary_freeze_panes_pinned_viewport_rows_and_column_autofit_round_trip() {
    let mut wb =
        OfficeDocumentSession::create_new(None, OfficeCreateKind::Xlsx, None, None).unwrap();
    let v0 = wb.snapshot().unwrap().doc_version;

    // Seed frozen header rows (`1..3`), a multi-column merged banner `B1:E1` that should NOT
    // blow out column B's AutoFit width, and a wide CJK label down on off-screen row 86 (`A86`).
    let seeded = wb
        .apply_edits(&OfficeEditRequest {
            expect_version: v0,
            operations: vec![
                OfficeEditOperation::XlsxSetCellInput {
                    sheet_index: 0,
                    cell_a1: "A1".to_owned(),
                    input: "订单分类".to_owned(),
                },
                OfficeEditOperation::XlsxSetCellInput {
                    sheet_index: 0,
                    cell_a1: "A3".to_owned(),
                    input: "子维度表头".to_owned(),
                },
                OfficeEditOperation::XlsxSetCellInput {
                    sheet_index: 0,
                    cell_a1: "A86".to_owned(),
                    input: "华东大区企业客户年度续费订单明细（2026Q4）".to_owned(),
                },
                OfficeEditOperation::XlsxSetCellInput {
                    sheet_index: 0,
                    cell_a1: "B1".to_owned(),
                    input: "跨四列合并的年度战略总标题不应撑大单列自动列宽".to_owned(),
                },
                OfficeEditOperation::XlsxMergeCells {
                    sheet_index: 0,
                    range_a1: "B1:E1".to_owned(),
                },
                OfficeEditOperation::XlsxSetCellInput {
                    sheet_index: 0,
                    cell_a1: "B4".to_owned(),
                    input: "OK".to_owned(),
                },
                OfficeEditOperation::XlsxSetFreezePanes {
                    sheet_index: 0,
                    frozen_rows: 3,
                    frozen_cols: 2,
                },
            ],
        })
        .unwrap();
    assert!(seeded.applied);

    // 1. Even when scrolled deep down to `row_start = 50`, `read_xlsx_viewport` retains the
    // frozen top rows `0..3` so sticky frozen row headers render seamlessly.
    let scrolled_vp = wb.read_xlsx_viewport(0, 50, 0, 40, 6, None).unwrap();
    assert_eq!(scrolled_vp.frozen_rows, 3);
    assert_eq!(scrolled_vp.frozen_cols, 2);
    assert_eq!(
        scrolled_vp
            .cells
            .iter()
            .find(|c| c.a1 == "A1")
            .map(|c| c.display_value.as_str()),
        Some("订单分类")
    );
    assert_eq!(
        scrolled_vp
            .cells
            .iter()
            .find(|c| c.a1 == "A3")
            .map(|c| c.display_value.as_str()),
        Some("子维度表头")
    );
    assert_eq!(
        scrolled_vp
            .cells
            .iter()
            .find(|c| c.a1 == "A86")
            .map(|c| c.display_value.as_str()),
        Some("华东大区企业客户年度续费订单明细（2026Q4）")
    );

    // 2. AutoFit `A1:B1` scans off-screen row 86 (`A86` CJK text -> wide column A) while
    // skipping multi-column merged banner `B1:E1` (`B4 = "OK"` -> compact column B), and
    // explicit `XlsxSetColumnWidth` sets column C to ~150 pt with full Undo & Save support.
    let default_w_a = scrolled_vp.column_widths_pt[0];
    let sized = wb
        .apply_edits(&OfficeEditRequest {
            expect_version: seeded.doc_version,
            operations: vec![
                OfficeEditOperation::XlsxAutoFitColumns {
                    sheet_index: 0,
                    range_a1: "A1:B1".to_owned(),
                },
                OfficeEditOperation::XlsxSetColumnWidth {
                    sheet_index: 0,
                    range_a1: "C1".to_owned(),
                    width_pt: Some(150),
                },
            ],
        })
        .unwrap();
    assert!(sized.applied);

    let vp_after = wb.read_xlsx_viewport(0, 0, 0, 20, 6, None).unwrap();
    assert!(
        vp_after.column_widths_pt[0] > 220.0,
        "expected col A AutoFit > 220pt for wide CJK off-screen row, got {}",
        vp_after.column_widths_pt[0]
    );
    assert!(
        vp_after.column_widths_pt[1] < 90.0,
        "expected col B AutoFit < 90pt (ignoring merged B1:E1 banner), got {}",
        vp_after.column_widths_pt[1]
    );
    assert!(
        (vp_after.column_widths_pt[2] - 150.0).abs() <= 1.5,
        "expected col C explicit width ~150pt, got {}",
        vp_after.column_widths_pt[2]
    );

    // Undo on `wb` reverts `XlsxSetColumnWidth` and `XlsxAutoFitColumns` cleanly, then Redo
    // restores them before save & reopen verification!
    let _ = wb.step_history(false).unwrap();
    let _ = wb.step_history(false).unwrap();
    let vp_undone = wb.read_xlsx_viewport(0, 0, 0, 10, 6, None).unwrap();
    assert!((vp_undone.column_widths_pt[0] - default_w_a).abs() <= 1.0);
    let _ = wb.step_history(true).unwrap();
    let _ = wb.step_history(true).unwrap();

    // Save & reopen round-trip preserves both arbitrary freeze panes `(3, 2)` and fitted widths!
    let (saved_bytes, verify_report) = wb.save_in_place_bytes().unwrap();
    assert!(verify_report.passed);
    let reopened = OfficeDocumentSession::open_bytes(
        None,
        Some("freeze_autofit.xlsx".to_owned()),
        None,
        saved_bytes,
        false,
        None,
    )
    .unwrap();
    let reopened_vp = reopened.read_xlsx_viewport(0, 0, 0, 10, 6, None).unwrap();
    assert_eq!(reopened_vp.frozen_rows, 3);
    assert_eq!(reopened_vp.frozen_cols, 2);
    assert!((reopened_vp.column_widths_pt[0] - vp_after.column_widths_pt[0]).abs() <= 1.0);
    assert!((reopened_vp.column_widths_pt[2] - 150.0).abs() <= 1.5);
}

#[test]
fn xlsx_column_value_filter_and_hide_unhide_rows_cols_round_trip() {
    let mut wb =
        OfficeDocumentSession::create_new(None, OfficeCreateKind::Xlsx, None, None).unwrap();
    let v0 = wb.snapshot().unwrap().doc_version;

    // Seed a 6-row table (header row 1 + 5 data rows 2..6):
    //   Row 1: Region | Status  | Amount
    //   Row 2: East   | Paid    | 100
    //   Row 3: West   | Pending | 200
    //   Row 4: East   | Pending | 300
    //   Row 5: North  | Paid    | 400
    //   Row 6: East   | (blank) | 500
    let seeded = wb
        .apply_edits(&OfficeEditRequest {
            expect_version: v0,
            operations: vec![OfficeEditOperation::XlsxSetRangeInputs {
                sheet_index: 0,
                range_a1: "A1:C6".to_owned(),
                inputs: vec![
                    vec![
                        "Region".to_owned(),
                        "Status".to_owned(),
                        "Amount".to_owned(),
                    ],
                    vec!["East".to_owned(), "Paid".to_owned(), "100".to_owned()],
                    vec!["West".to_owned(), "Pending".to_owned(), "200".to_owned()],
                    vec!["East".to_owned(), "Pending".to_owned(), "300".to_owned()],
                    vec!["North".to_owned(), "Paid".to_owned(), "400".to_owned()],
                    vec!["East".to_owned(), "".to_owned(), "500".to_owned()],
                ],
            }],
        })
        .unwrap();
    assert!(seeded.applied, "refusal: {:?}", seeded.refusal);

    // 1. Inspect column A filter summary before filtering: 3 distinct values (East=3, North=1, West=1).
    let vp_init = wb.read_xlsx_viewport(0, 0, 0, 10, 4, Some("A1")).unwrap();
    let flt_a = vp_init
        .active_column_filter
        .as_ref()
        .expect("column A filter summary");
    assert_eq!(flt_a.col, 0);
    assert_eq!(flt_a.header_label, "Region");
    assert_eq!(flt_a.values.len(), 3);
    assert_eq!(
        flt_a
            .values
            .iter()
            .find(|v| v.value == "East")
            .map(|v| (v.total_count, v.visible_count)),
        Some((3, 3))
    );

    // 2. Filter column A to keep only "East" -> rows 3 (index 2: West) and 5 (index 4: North) are hidden!
    let f1 = wb
        .apply_edits(&OfficeEditRequest {
            expect_version: seeded.doc_version,
            operations: vec![OfficeEditOperation::XlsxFilterColumnValues {
                sheet_index: 0,
                col: 0,
                range_a1: None,
                allowed_values: Some(vec!["East".to_owned()]),
            }],
        })
        .unwrap();
    assert!(f1.applied, "refusal: {:?}", f1.refusal);

    let vp_f1 = wb.read_xlsx_viewport(0, 0, 0, 4, 4, Some("A1")).unwrap();
    assert_eq!(vp_f1.hidden_rows, vec![2, 4]);
    assert_eq!(vp_f1.auto_filter_range.as_deref(), Some("A1:C6"));
    // Viewport skips hidden rows 2 & 4 and populates the next 4 visible Excel rows: 0, 1, 3, 5!
    assert!(vp_f1.cells.iter().any(|c| c.a1 == "A6"));
    assert!(!vp_f1.cells.iter().any(|c| c.a1 == "A3"));
    assert!(!vp_f1.cells.iter().any(|c| c.a1 == "A5"));
    // Active column filter summary STILL lists hidden values with visible_count == 0 so users can re-check them.
    let flt_a_after = vp_f1
        .active_column_filter
        .as_ref()
        .expect("column A summary after filter");
    assert_eq!(
        flt_a_after
            .values
            .iter()
            .find(|v| v.value == "West")
            .map(|v| (v.total_count, v.visible_count)),
        Some((1, 0))
    );

    // 3. Cascading multi-column AND filter on column B: keep "Paid" and blank ("") -> row 4 (index 3: East/Pending) also hides!
    let f2 = wb
        .apply_edits(&OfficeEditRequest {
            expect_version: f1.doc_version,
            operations: vec![OfficeEditOperation::XlsxFilterColumnValues {
                sheet_index: 0,
                col: 1,
                range_a1: None,
                allowed_values: Some(vec!["Paid".to_owned(), String::new()]),
            }],
        })
        .unwrap();
    assert!(f2.applied, "refusal: {:?}", f2.refusal);
    let vp_f2 = wb.read_xlsx_viewport(0, 0, 0, 10, 4, Some("B1")).unwrap();
    assert_eq!(vp_f2.hidden_rows, vec![2, 3, 4]);

    // 4. Clearing ONLY column B filter restores row 4 (index 3: East/Pending) while keeping column A ("East") filter active!
    let f3 = wb
        .apply_edits(&OfficeEditRequest {
            expect_version: f2.doc_version,
            operations: vec![OfficeEditOperation::XlsxFilterColumnValues {
                sheet_index: 0,
                col: 1,
                range_a1: None,
                allowed_values: None,
            }],
        })
        .unwrap();
    assert!(f3.applied, "refusal: {:?}", f3.refusal);
    let vp_f3 = wb.read_xlsx_viewport(0, 0, 0, 10, 4, Some("B1")).unwrap();
    assert_eq!(vp_f3.hidden_rows, vec![2, 4]);

    // 5. Explicit Hide Columns (`B1`) + Unhide Columns via adjacent column (`A1`) neighbor expansion + Hide Rows (`A2:A2`) + Unhide All Rows (`range_a1: None`).
    let hide_col = wb
        .apply_edits(&OfficeEditRequest {
            expect_version: f3.doc_version,
            operations: vec![OfficeEditOperation::XlsxSetColumnsHidden {
                sheet_index: 0,
                range_a1: Some("B1".to_owned()),
                hidden: true,
            }],
        })
        .unwrap();
    assert!(hide_col.applied);
    let vp_hc = wb.read_xlsx_viewport(0, 0, 0, 10, 4, None).unwrap();
    assert_eq!(vp_hc.hidden_cols, vec![1]);

    // Save & reopen round-trip MUST persist both hidden rows (`[2, 4]`), hidden column B (`[1]`), and AutoFilter range (`A1:C6`)!
    let (saved_bytes, verify_report) = wb.save_in_place_bytes().unwrap();
    assert!(verify_report.passed, "{verify_report:?}");
    let reopened = OfficeDocumentSession::open_bytes(
        None,
        Some("filtered_hidden.xlsx".to_owned()),
        None,
        saved_bytes,
        false,
        None,
    )
    .unwrap();
    let reopened_vp = reopened
        .read_xlsx_viewport(0, 0, 0, 10, 4, Some("A1"))
        .unwrap();
    assert_eq!(reopened_vp.hidden_rows, vec![2, 4]);
    assert_eq!(reopened_vp.hidden_cols, vec![1]);
    assert_eq!(reopened_vp.auto_filter_range.as_deref(), Some("A1:C6"));

    // Selecting adjacent column `A1` and clicking "Unhide selected columns" expands into contiguous hidden neighbor B!
    let unhide_col = wb
        .apply_edits(&OfficeEditRequest {
            expect_version: hide_col.doc_version,
            operations: vec![OfficeEditOperation::XlsxSetColumnsHidden {
                sheet_index: 0,
                range_a1: Some("A1".to_owned()),
                hidden: false,
            }],
        })
        .unwrap();
    assert!(unhide_col.applied);
    assert!(
        wb.read_xlsx_viewport(0, 0, 0, 10, 4, None)
            .unwrap()
            .hidden_cols
            .is_empty()
    );

    // Single-step Undo re-hides column B cleanly, Redo unhides it again.
    let _ = wb.step_history(false).unwrap();
    assert_eq!(
        wb.read_xlsx_viewport(0, 0, 0, 10, 4, None)
            .unwrap()
            .hidden_cols,
        vec![1]
    );
    let _ = wb.step_history(true).unwrap();
    assert!(
        wb.read_xlsx_viewport(0, 0, 0, 10, 4, None)
            .unwrap()
            .hidden_cols
            .is_empty()
    );

    // Unhide all rows (`range_a1: None`) restores every filtered/hidden row in one step.
    let v_before_show_all = wb.snapshot().unwrap().doc_version;
    let show_all = wb
        .apply_edits(&OfficeEditRequest {
            expect_version: v_before_show_all,
            operations: vec![OfficeEditOperation::XlsxSetRowsHidden {
                sheet_index: 0,
                range_a1: None,
                hidden: false,
            }],
        })
        .unwrap();
    assert!(show_all.applied);
    assert!(
        wb.read_xlsx_viewport(0, 0, 0, 10, 4, None)
            .unwrap()
            .hidden_rows
            .is_empty()
    );
}

#[test]
fn batch1_suite_authoring_ops_xlsx_docx_pptx_round_trip() {
    // 1. XLSX: Rich style (underline/strikethrough/fontSize/verticalAlign/double_bottom), Format Painter,
    //    Paste Values Only, Row Height + AutoFit Rows, Hyperlink set/remove, Remove Duplicates, Clear Formatting.
    let mut wb =
        OfficeDocumentSession::create_new(None, OfficeCreateKind::Xlsx, None, None).unwrap();
    let v0 = wb.snapshot().unwrap().doc_version;
    let step1 = wb
        .apply_edits(&OfficeEditRequest {
            expect_version: v0,
            operations: vec![
                OfficeEditOperation::XlsxSetRangeInputs {
                    sheet_index: 0,
                    range_a1: "A1:B5".to_owned(),
                    inputs: vec![
                        vec!["Item".to_owned(), "Price".to_owned()],
                        vec!["Alpha".to_owned(), "10".to_owned()],
                        vec!["Beta".to_owned(), "20".to_owned()],
                        vec!["Alpha".to_owned(), "10".to_owned()],
                        vec!["Line 1\nLine 2\nLine 3".to_owned(), "30".to_owned()],
                    ],
                },
                OfficeEditOperation::XlsxPatchRangeStyle {
                    sheet_index: 0,
                    range_a1: "A1".to_owned(),
                    bold: Some(true),
                    italic: None,
                    underline: Some(true),
                    strikethrough: Some(true),
                    font_size_pt: Some(16),
                    text_color: Some("#1D4ED8".to_owned()),
                    fill_color: Some("#DBEAFE".to_owned()),
                    border_preset: Some("double_bottom".to_owned()),
                    horizontal_align: Some("center".to_owned()),
                    vertical_align: Some("middle".to_owned()),
                    wrap_text: Some(true),
                    clear_formatting: false,
                },
                OfficeEditOperation::XlsxApplyFormat {
                    sheet_index: 0,
                    source_range_a1: "A1".to_owned(),
                    target_range_a1: "B1".to_owned(),
                },
                OfficeEditOperation::XlsxSetRowHeight {
                    sheet_index: 0,
                    range_a1: "A1".to_owned(),
                    height_pt: Some(36),
                },
                OfficeEditOperation::XlsxAutoFitRows {
                    sheet_index: 0,
                    range_a1: "A5".to_owned(),
                },
                OfficeEditOperation::XlsxSetHyperlink {
                    sheet_index: 0,
                    cell_a1: "C1".to_owned(),
                    url: Some("https://vibex.dev".to_owned()),
                    display_text: Some("Vibex Docs".to_owned()),
                },
                OfficeEditOperation::XlsxSetRangeValues {
                    sheet_index: 0,
                    range_a1: "D1:D2".to_owned(),
                    values: vec![vec!["=SUM(B2:B3)".to_owned()], vec!["42.5".to_owned()]],
                },
                OfficeEditOperation::XlsxRemoveDuplicates {
                    sheet_index: 0,
                    range_a1: "A1:B5".to_owned(),
                    has_header: true,
                },
            ],
        })
        .unwrap();
    assert!(step1.applied, "xlsx refusal: {:?}", step1.refusal);

    let vp = wb.read_xlsx_viewport(0, 0, 0, 8, 5, None).unwrap();
    // Format Painter painted A1's bold/underline/strikethrough/fontSize/verticalAlign onto B1!
    let b1 = vp.cells.iter().find(|c| c.a1 == "B1").expect("B1");
    assert!(b1.bold && b1.underline && b1.strikethrough);
    assert_eq!(b1.font_size_pt, Some(16));
    assert_eq!(b1.vertical_align.as_deref(), Some("middle"));
    // Row height explicit (36 pt on row 1) and AutoFit (> 40 pt on 3-line row 5)
    assert!((vp.row_heights_pt[0] - 36.0).abs() <= 1.5);
    assert!(
        vp.row_heights_pt[4] > 40.0,
        "expected multiline row 5 AutoFit > 40pt, got {}",
        vp.row_heights_pt[4]
    );
    // Hyperlink persisted on C1
    let c1 = vp.cells.iter().find(|c| c.a1 == "C1").expect("C1");
    assert_eq!(c1.display_value, "Vibex Docs");
    assert_eq!(c1.hyperlink.as_deref(), Some("https://vibex.dev"));
    // Paste Values Only wrote "=SUM(B2:B3)" literally as text (NOT evaluated as a formula!) and 42.5 as a number
    let d1 = vp.cells.iter().find(|c| c.a1 == "D1").expect("D1");
    assert!(d1.formula.is_none());
    assert_eq!(d1.display_value, "=SUM(B2:B3)");
    let d2 = vp.cells.iter().find(|c| c.a1 == "D2").expect("D2");
    assert_eq!(d2.value_kind, vibex_core::OfficeCellValueKind::Number);
    // Remove Duplicates collapsed the duplicate "Alpha/10" row (row 4 became the 3-line row, row 5 cleared!)
    assert_eq!(
        vp.cells
            .iter()
            .find(|c| c.a1 == "A4")
            .map(|c| c.display_value.as_str()),
        Some("Line 1\nLine 2\nLine 3")
    );
    assert!(vp.cells.iter().find(|c| c.a1 == "A5").is_none());

    // Clear formatting on B1 and remove hyperlink on C1 + save & reopen round-trip
    let step2 = wb
        .apply_edits(&OfficeEditRequest {
            expect_version: step1.doc_version,
            operations: vec![
                OfficeEditOperation::XlsxPatchRangeStyle {
                    sheet_index: 0,
                    range_a1: "B1".to_owned(),
                    bold: None,
                    italic: None,
                    underline: None,
                    strikethrough: None,
                    font_size_pt: None,
                    text_color: None,
                    fill_color: None,
                    border_preset: None,
                    horizontal_align: None,
                    vertical_align: None,
                    wrap_text: None,
                    clear_formatting: true,
                },
                OfficeEditOperation::XlsxSetHyperlink {
                    sheet_index: 0,
                    cell_a1: "C1".to_owned(),
                    url: None,
                    display_text: None,
                },
            ],
        })
        .unwrap();
    assert!(step2.applied, "xlsx clear refusal: {:?}", step2.refusal);
    let (saved_xlsx, verify_xlsx) = wb.save_in_place_bytes().unwrap();
    assert!(verify_xlsx.passed);
    let reopened_wb = OfficeDocumentSession::open_bytes(
        None,
        Some("batch1.xlsx".to_owned()),
        None,
        saved_xlsx,
        false,
        None,
    )
    .unwrap();
    let rvp = reopened_wb.read_xlsx_viewport(0, 0, 0, 8, 5, None).unwrap();
    assert!(!rvp.cells.iter().find(|c| c.a1 == "B1").unwrap().bold);
    assert!(
        rvp.cells
            .iter()
            .find(|c| c.a1 == "C1")
            .unwrap()
            .hyperlink
            .is_none()
    );

    // 2. DOCX: Text color, highlight, font size, line spacing, indent step, and Clear Formatting round-trip
    let mut doc =
        OfficeDocumentSession::create_new(None, OfficeCreateKind::Docx, None, None).unwrap();
    let dv0 = doc.snapshot().unwrap().doc_version;
    let d1 = doc
        .apply_edits(&OfficeEditRequest {
            expect_version: dv0,
            operations: vec![
                OfficeEditOperation::DocxReplaceParagraphText {
                    paragraph_index: 0,
                    text: "Styled Executive Summary".to_owned(),
                },
                OfficeEditOperation::DocxFormatParagraph {
                    anchor: "p0".to_owned(),
                    bold: Some(true),
                    italic: None,
                    underline: None,
                    strike: None,
                    alignment: Some("left".to_owned()),
                    text_color: Some("#DC2626".to_owned()),
                    highlight_color: Some("yellow".to_owned()),
                    font_size_pt: Some(18),
                    line_spacing_pct: Some(150),
                    indent_delta: Some(2),
                    clear_formatting: false,
                },
            ],
        })
        .unwrap();
    assert!(d1.applied, "docx refusal: {:?}", d1.refusal);
    let outline_d1 = doc.read_outline(0, 20).unwrap();
    match &outline_d1.docx_blocks[0] {
        vibex_core::OfficeDocxFlowBlock::Paragraph {
            text_color,
            highlight_color,
            font_size_pt,
            line_spacing_pct,
            indent_level,
            ..
        } => {
            assert_eq!(text_color.as_deref(), Some("#DC2626"));
            assert_eq!(highlight_color.as_deref(), Some("yellow"));
            assert_eq!(*font_size_pt, Some(18));
            assert_eq!(*line_spacing_pct, Some(150));
            assert_eq!(*indent_level, 2);
        }
        other => panic!("expected paragraph block, got {other:?}"),
    }
    let d2 = doc
        .apply_edits(&OfficeEditRequest {
            expect_version: d1.doc_version,
            operations: vec![OfficeEditOperation::DocxFormatParagraph {
                anchor: "p0".to_owned(),
                bold: None,
                italic: None,
                underline: None,
                strike: None,
                alignment: None,
                text_color: None,
                highlight_color: None,
                font_size_pt: None,
                line_spacing_pct: None,
                indent_delta: None,
                clear_formatting: true,
            }],
        })
        .unwrap();
    assert!(d2.applied);
    let outline_d2 = doc.read_outline(0, 20).unwrap();
    match &outline_d2.docx_blocks[0] {
        vibex_core::OfficeDocxFlowBlock::Paragraph {
            bold,
            text_color,
            highlight_color,
            indent_level,
            ..
        } => {
            assert!(!*bold);
            assert!(text_color.is_none());
            assert!(highlight_color.is_none());
            assert_eq!(*indent_level, 0);
        }
        other => panic!("expected paragraph block, got {other:?}"),
    }

    // 3. PPTX: Slide background color, shape stroke, shape rotation, and step-by-step Z-order round-trip
    let mut deck =
        OfficeDocumentSession::create_new(None, OfficeCreateKind::Pptx, None, None).unwrap();
    let pv0 = deck.snapshot().unwrap().doc_version;
    let p1 = deck
        .apply_edits(&OfficeEditRequest {
            expect_version: pv0,
            operations: vec![
                OfficeEditOperation::PptxSetSlideBackground {
                    slide_index: 0,
                    fill_color: Some("#0F172A".to_owned()),
                },
                OfficeEditOperation::PptxAddPresetShape {
                    slide_index: 0,
                    geometry: "roundRect".to_owned(),
                    text: Some("Hero Card".to_owned()),
                    fill_color: Some("#EEF2FF".to_owned()),
                },
            ],
        })
        .unwrap();
    assert!(p1.applied, "pptx p1 refusal: {:?}", p1.refusal);
    let rendered = deck
        .render_target(&OfficeRenderTarget::PptxSlide { slide_index: 0 }, 1.0)
        .unwrap();
    let shape_id = rendered
        .interactive_boxes
        .last()
        .unwrap()
        .anchor
        .rsplit_once("/shape-")
        .map(|(_, id)| id.to_owned())
        .unwrap();
    let p2 = deck
        .apply_edits(&OfficeEditRequest {
            expect_version: p1.doc_version,
            operations: vec![
                OfficeEditOperation::PptxPatchShapeStyle {
                    slide_index: 0,
                    shape_id: shape_id.clone(),
                    font_size_pt: None,
                    bold: None,
                    italic: None,
                    underline: None,
                    text_color: None,
                    fill_color: None,
                    alignment: None,
                    stroke_color: Some("#2563EB".to_owned()),
                    stroke_width_pt: Some(2),
                    rotation_deg: Some(90),
                    fill_opacity_pct: None,
                    bullet: None,
                    line_spacing_pct: None,
                },
                OfficeEditOperation::PptxReorderShape {
                    slide_index: 0,
                    shape_id,
                    to_front: false,
                    step_only: true,
                },
            ],
        })
        .unwrap();
    assert!(p2.applied, "pptx p2 refusal: {:?}", p2.refusal);
    let (saved_pptx, verify_pptx) = deck.save_in_place_bytes().unwrap();
    assert!(verify_pptx.passed);
    let mut reopened_deck = OfficeDocumentSession::open_bytes(
        None,
        Some("batch1.pptx".to_owned()),
        None,
        saved_pptx,
        false,
        None,
    )
    .unwrap();
    let re_rendered = reopened_deck
        .render_target(&OfficeRenderTarget::PptxSlide { slide_index: 0 }, 1.0)
        .unwrap();
    assert!(
        re_rendered
            .interactive_boxes
            .iter()
            .any(|b| b.rotation_deg == Some(90))
    );
}

#[test]
fn batch2_xlsx_data_tools_comments_validations_tab_color_and_charts_round_trip() {
    let mut wb =
        OfficeDocumentSession::create_new(None, OfficeCreateKind::Xlsx, None, None).unwrap();
    let v0 = wb.snapshot().unwrap().doc_version;

    // 1. Seed a table for multi-key sort, text-to-columns, comment, data validation, tab color & chart.
    let r1 = wb
        .apply_edits(&OfficeEditRequest {
            expect_version: v0,
            operations: vec![
                OfficeEditOperation::XlsxSetRangeInputs {
                    sheet_index: 0,
                    range_a1: "A1:C5".to_owned(),
                    inputs: vec![
                        vec!["Team".into(), "Score".into(), "Name".into()],
                        vec!["Beta".into(), "50".into(), "Zoe".into()],
                        vec!["Alpha".into(), "20".into(), "Mia".into()],
                        vec!["Alpha".into(), "90".into(), "Liam".into()],
                        vec!["Beta".into(), "80".into(), "Noah".into()],
                    ],
                },
                // Multi-key sort: Team ASC (col_offset 0), then Score DESC (col_offset 1) with header!
                OfficeEditOperation::XlsxSortRangeMulti {
                    sheet_index: 0,
                    range_a1: "A1:C5".to_owned(),
                    has_header: true,
                    keys: vec![
                        vibex_core::OfficeXlsxSortKey {
                            col_offset: 0,
                            ascending: true,
                        },
                        vibex_core::OfficeXlsxSortKey {
                            col_offset: 1,
                            ascending: false,
                        },
                    ],
                },
                // Text-to-Columns in column E -> splits into E & F & G
                OfficeEditOperation::XlsxSetRangeInputs {
                    sheet_index: 0,
                    range_a1: "E1:E2".to_owned(),
                    inputs: vec![vec!["Alice, 100, Eng".into()], vec!["Bob, 200, Ops".into()]],
                },
                OfficeEditOperation::XlsxSplitTextToColumns {
                    sheet_index: 0,
                    range_a1: "E1:E2".to_owned(),
                    delimiter: ",".to_owned(),
                    merge_consecutive: false,
                    trim_whitespace: true,
                },
            ],
        })
        .unwrap();
    assert!(r1.applied, "batch2 data ops refusal: {:?}", r1.refusal);

    let vp1 = wb.read_xlsx_viewport(0, 0, 0, 10, 10, None).unwrap();
    let val_at = |vp: &vibex_core::OfficeSheetViewport, r: u32, c: u32| -> String {
        vp.cells
            .iter()
            .find(|cell| cell.row == r && cell.col == c)
            .map(|cell| cell.display_value.clone())
            .unwrap_or_default()
    };
    // Header row stays intact; sorted order: Alpha 90, Alpha 20, Beta 80, Beta 50
    assert_eq!(val_at(&vp1, 0, 0), "Team");
    assert_eq!(val_at(&vp1, 1, 0), "Alpha");
    assert_eq!(val_at(&vp1, 1, 1), "90");
    assert_eq!(val_at(&vp1, 2, 0), "Alpha");
    assert_eq!(val_at(&vp1, 2, 1), "20");
    assert_eq!(val_at(&vp1, 3, 0), "Beta");
    assert_eq!(val_at(&vp1, 3, 1), "80");
    assert_eq!(val_at(&vp1, 4, 0), "Beta");
    assert_eq!(val_at(&vp1, 4, 1), "50");
    // Text-to-Columns split cleanly with numeric parsing
    assert_eq!(val_at(&vp1, 0, 4), "Alice");
    assert_eq!(val_at(&vp1, 0, 5), "100");
    assert_eq!(val_at(&vp1, 0, 6), "Eng");
    assert_eq!(val_at(&vp1, 1, 4), "Bob");
    assert_eq!(val_at(&vp1, 1, 5), "200");
    assert_eq!(val_at(&vp1, 1, 6), "Ops");

    // 2. Apply OOXML-level Batch 2 ops: Tab Color, Cell Comment, Data Validation Dropdown, and Chart Insertion!
    let r2 = wb
        .apply_edits(&OfficeEditRequest {
            expect_version: r1.doc_version,
            operations: vec![
                OfficeEditOperation::XlsxSetSheetTabColor {
                    sheet_index: 0,
                    color: Some("#2563EB".to_owned()),
                },
                OfficeEditOperation::XlsxSetCellComment {
                    sheet_index: 0,
                    cell_a1: "B2".to_owned(),
                    text: Some("Top Alpha score verified".to_owned()),
                    author: Some("Reviewer".to_owned()),
                },
                OfficeEditOperation::XlsxSetDataValidation {
                    sheet_index: 0,
                    range_a1: "D2:D5".to_owned(),
                    options: Some(vec!["Todo".into(), "Doing".into(), "Done".into()]),
                    allow_blank: true,
                },
                OfficeEditOperation::XlsxInsertChart {
                    sheet_index: 0,
                    data_range_a1: "A1:B5".to_owned(),
                    chart_kind: "column".to_owned(),
                    title: Some("Team Scores".to_owned()),
                    anchor_cell_a1: Some("H2".to_owned()),
                },
            ],
        })
        .unwrap();
    assert!(r2.applied, "batch2 ooxml ops refusal: {:?}", r2.refusal);
    assert!(wb.snapshot().unwrap().can_undo);

    // Verify immediate in-memory reflection before save
    let snap2 = wb.snapshot().unwrap();
    match &snap2.summary {
        vibex_core::OfficeFormatSummary::Xlsx(x) => {
            assert_eq!(x.sheets[0].tab_color.as_deref(), Some("#2563EB"));
            assert_eq!(x.sheets[0].chart_count, 1);
        }
        other => panic!("expected xlsx summary, got {other:?}"),
    }
    let vp2 = wb.read_xlsx_viewport(0, 0, 0, 10, 10, None).unwrap();
    let b2_cell = vp2.cells.iter().find(|c| c.row == 1 && c.col == 1).unwrap();
    assert_eq!(b2_cell.comment.as_deref(), Some("Top Alpha score verified"));
    assert_eq!(b2_cell.comment_author.as_deref(), Some("Reviewer"));
    // Empty cell D2 carries the dropdown validation list!
    let d2_cell = vp2.cells.iter().find(|c| c.row == 1 && c.col == 3).unwrap();
    assert_eq!(
        d2_cell.validation_options.as_deref(),
        Some(&["Todo".to_owned(), "Doing".to_owned(), "Done".to_owned()][..])
    );
    assert_eq!(vp2.charts.len(), 1);
    assert_eq!(vp2.charts[0].title.as_deref(), Some("Team Scores"));
    assert_eq!(vp2.charts[0].anchor_from_a1, "H2");

    // 3. Verify Undo & Redo across OOXML package patch + subsequent regular edit + save/reopen round-trip!
    let snap_after_undo = wb.step_history(false).unwrap(); // Undo chart insertion
    if let vibex_core::OfficeFormatSummary::Xlsx(x) = &snap_after_undo.summary {
        assert_eq!(x.sheets[0].chart_count, 0);
        assert_eq!(x.sheets[0].tab_color.as_deref(), Some("#2563EB"));
    }
    let snap_after_redo = wb.step_history(true).unwrap(); // Redo chart insertion
    if let vibex_core::OfficeFormatSummary::Xlsx(x) = &snap_after_redo.summary {
        assert_eq!(x.sheets[0].chart_count, 1);
    }

    // Subsequent regular cell edit MUST preserve tab color, comment, validation, and chart on save!
    let v_after_redo = wb.snapshot().unwrap().doc_version;
    let r3 = wb
        .apply_edits(&OfficeEditRequest {
            expect_version: v_after_redo,
            operations: vec![OfficeEditOperation::XlsxSetCellInput {
                sheet_index: 0,
                cell_a1: "D2".to_owned(),
                input: "Done".to_owned(),
            }],
        })
        .unwrap();
    assert!(r3.applied, "post-ooxml cell edit refusal: {:?}", r3.refusal);

    let (saved_xlsx, verify_xlsx) = wb.save_in_place_bytes().unwrap();
    assert!(verify_xlsx.passed);
    let reopened = OfficeDocumentSession::open_bytes(
        None,
        Some("batch2.xlsx".to_owned()),
        None,
        saved_xlsx,
        false,
        None,
    )
    .unwrap();
    if let vibex_core::OfficeFormatSummary::Xlsx(x) = &reopened.snapshot().unwrap().summary {
        assert_eq!(x.sheets[0].tab_color.as_deref(), Some("#2563EB"));
        assert_eq!(x.sheets[0].chart_count, 1);
    }
    let vp_re = reopened.read_xlsx_viewport(0, 0, 0, 10, 10, None).unwrap();
    assert_eq!(val_at(&vp_re, 1, 3), "Done");
    assert_eq!(
        vp_re
            .cells
            .iter()
            .find(|c| c.row == 1 && c.col == 1)
            .and_then(|c| c.comment.as_deref()),
        Some("Top Alpha score verified")
    );
    assert_eq!(
        vp_re
            .cells
            .iter()
            .find(|c| c.row == 1 && c.col == 3)
            .and_then(|c| c.validation_options.as_deref()),
        Some(&["Todo".to_owned(), "Doing".to_owned(), "Done".to_owned()][..])
    );
    assert_eq!(vp_re.charts.len(), 1);
    assert_eq!(vp_re.charts[0].title.as_deref(), Some("Team Scores"));
}

#[test]
fn batch3_docx_images_tables_headers_footnotes_pagesetup_links_round_trip() {
    use base64::Engine as _;

    // Minimal valid 1x1 red PNG (67 bytes)
    let tiny_png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
    let tiny_png_bytes = base64::engine::general_purpose::STANDARD
        .decode(tiny_png_b64)
        .unwrap();

    // 1. Create a blank DOCX and test all 6 Batch 3 capabilities in memory
    let mut doc = OfficeDocumentSession::create_new(None, OfficeCreateKind::Docx, None, None)
        .expect("create blank docx");
    let v0 = doc.snapshot().unwrap().doc_version;

    // Seed paragraph + insert table + insert inline image + hyperlink + footnote + endnote + header/footer/page numbers + page setup
    let r1 = doc
        .apply_edits(&OfficeEditRequest {
            expect_version: v0,
            operations: vec![
                OfficeEditOperation::DocxReplaceParagraphText {
                    paragraph_index: 0,
                    text: "Project Specification".to_owned(),
                },
                OfficeEditOperation::DocxSetParagraphHyperlink {
                    anchor: "p0".to_owned(),
                    url: Some("https://vibex.dev/docs".to_owned()),
                    display_text: Some("Vibex Docs".to_owned()),
                },
                OfficeEditOperation::DocxAddFootnote {
                    anchor: "p0".to_owned(),
                    text: "Primary architecture footnote.".to_owned(),
                    is_endnote: false,
                },
                OfficeEditOperation::DocxAddFootnote {
                    anchor: "p0".to_owned(),
                    text: "Appendix endnote citation.".to_owned(),
                    is_endnote: true,
                },
                OfficeEditOperation::DocxInsertImage {
                    after_anchor: "p0".to_owned(),
                    image_path: None,
                    data_base64: Some(tiny_png_b64.to_owned()),
                    mime_type: Some("image/png".to_owned()),
                    width_pt: Some(200),
                    height_pt: Some(120),
                    alt_text: Some("Architecture Diagram".to_owned()),
                },
                OfficeEditOperation::DocxInsertTable {
                    after_anchor: "p0".to_owned(),
                    rows: 3,
                    cols: 3,
                },
                OfficeEditOperation::DocxMergeTableCells {
                    table_anchor: "table:0".to_owned(),
                    row_index: 0,
                    col_index: 0,
                    direction: "right".to_owned(),
                },
                OfficeEditOperation::DocxMergeTableCells {
                    table_anchor: "table:0".to_owned(),
                    row_index: 1,
                    col_index: 0,
                    direction: "down".to_owned(),
                },
                OfficeEditOperation::DocxStyleTableCell {
                    table_anchor: "table:0".to_owned(),
                    row_index: 0,
                    col_index: 0,
                    fill_color: Some("#DBEAFE".to_owned()),
                    border_preset: Some("all".to_owned()),
                    border_color: Some("#3B82F6".to_owned()),
                    scope: Some("row".to_owned()),
                },
                OfficeEditOperation::DocxSetHeaderFooter {
                    header_text: Some("Confidential Draft".to_owned()),
                    footer_text: Some("Vibex Engineering".to_owned()),
                    include_page_numbers: Some(true),
                },
                OfficeEditOperation::DocxSetPageSetup {
                    orientation: Some("landscape".to_owned()),
                    page_size: Some("A4".to_owned()),
                    margin_preset: Some("narrow".to_owned()),
                    margin_top_pt: None,
                    margin_bottom_pt: None,
                    margin_left_pt: None,
                    margin_right_pt: None,
                },
            ],
        })
        .unwrap();
    assert!(r1.applied, "batch3 docx ops refusal: {:?}", r1.refusal);

    // Find the inserted image paragraph and resize it
    let outline1 = doc.read_outline(0, 100).unwrap();
    let img_para_anchor = outline1
        .docx_blocks
        .iter()
        .find_map(|b| match b {
            vibex_core::OfficeDocxFlowBlock::Paragraph { anchor, images, .. }
                if !images.is_empty() =>
            {
                assert_eq!(images[0].width_pt, 200);
                assert_eq!(images[0].height_pt, 120);
                assert_eq!(images[0].alt_text.as_deref(), Some("Architecture Diagram"));
                assert!(images[0].preview_data_url.is_some());
                Some(anchor.clone())
            }
            _ => None,
        })
        .expect("inserted inline image paragraph");

    let v1 = doc.snapshot().unwrap().doc_version;
    let r2 = doc
        .apply_edits(&OfficeEditRequest {
            expect_version: v1,
            operations: vec![OfficeEditOperation::DocxResizeImage {
                paragraph_anchor: img_para_anchor.clone(),
                image_index: 0,
                width_pt: Some(300),
                height_pt: None,
                delete: false,
            }],
        })
        .unwrap();
    assert!(r2.applied, "resize image refusal: {:?}", r2.refusal);

    // Verify resize + undo/redo + split cell
    let outline2 = doc.read_outline(0, 100).unwrap();
    let resized_dims = outline2
        .docx_blocks
        .iter()
        .find_map(|b| match b {
            vibex_core::OfficeDocxFlowBlock::Paragraph { anchor, images, .. }
                if anchor == &img_para_anchor =>
            {
                Some((images[0].width_pt, images[0].height_pt))
            }
            _ => None,
        })
        .unwrap();
    assert_eq!(resized_dims, (300, 180));

    // Undo resize -> back to (200, 120), Redo -> back to (300, 180)
    doc.step_history(false).unwrap();
    let outline_undo = doc.read_outline(0, 100).unwrap();
    let undone_w = outline_undo
        .docx_blocks
        .iter()
        .find_map(|b| match b {
            vibex_core::OfficeDocxFlowBlock::Paragraph { anchor, images, .. }
                if anchor == &img_para_anchor =>
            {
                Some(images[0].width_pt)
            }
            _ => None,
        })
        .unwrap();
    assert_eq!(undone_w, 200);
    doc.step_history(true).unwrap();

    // Save, verify round-trip, and reopen!
    let (saved_bytes, verify_report) = doc.save_in_place_bytes().unwrap();
    assert!(
        verify_report.passed,
        "verify warnings: {:?}",
        verify_report.warnings
    );

    // Also render page 0 after Batch 3 edits to prove print rasterizer succeeds cleanly!
    let rendered = doc
        .render_target(&OfficeRenderTarget::DocxPage { page_index: 0 }, 1.0)
        .expect("render batch3 docx page 0");
    assert!(
        rendered.width_px > rendered.height_px,
        "landscape page should be wider than tall: {}x{}",
        rendered.width_px,
        rendered.height_px
    );

    let mut reopened = OfficeDocumentSession::open_bytes(
        None,
        Some("batch3.docx".to_owned()),
        None,
        saved_bytes,
        false,
        None,
    )
    .unwrap();
    let snap_re = reopened.snapshot().unwrap();
    match &snap_re.summary {
        OfficeFormatSummary::Docx(d) => {
            assert_eq!(d.page_orientation.as_deref(), Some("landscape"));
            assert_eq!(d.page_size_name.as_deref(), Some("A4"));
            assert_eq!(d.margin_preset.as_deref(), Some("narrow"));
            assert_eq!(d.header_text.as_deref(), Some("Confidential Draft"));
            assert_eq!(d.footer_text.as_deref(), Some("Vibex Engineering"));
            assert!(d.has_page_numbers);
            assert_eq!(d.footnotes, 1);
            assert_eq!(d.endnotes, 1);
        }
        other => panic!("expected Docx summary, got {other:?}"),
    }

    let outline_re = reopened.read_outline(0, 100).unwrap();
    assert_eq!(outline_re.docx_notes.len(), 2);
    assert!(
        outline_re
            .docx_notes
            .iter()
            .any(|n| !n.is_endnote && n.text.contains("Primary architecture footnote."))
    );
    assert!(
        outline_re
            .docx_notes
            .iter()
            .any(|n| n.is_endnote && n.text.contains("Appendix endnote citation."))
    );

    // Verify hyperlink + note refs survived round-trip on p0
    let p0_block = outline_re
        .docx_blocks
        .iter()
        .find_map(|b| match b {
            vibex_core::OfficeDocxFlowBlock::Paragraph {
                text,
                hyperlink,
                note_refs,
                ..
            } if text.contains("Vibex Docs") => Some((hyperlink.clone(), note_refs.clone())),
            _ => None,
        })
        .expect("p0 block after reopen");
    assert_eq!(p0_block.0.as_deref(), Some("https://vibex.dev/docs"));
    assert_eq!(p0_block.1.len(), 2);

    // Verify table merge + shading + borders survived round-trip, then split cell & remove hyperlink & delete image!
    let table_rows = outline_re
        .docx_blocks
        .iter()
        .find_map(|b| match b {
            vibex_core::OfficeDocxFlowBlock::Table { rows, .. } => Some(rows.clone()),
            _ => None,
        })
        .expect("table block after reopen");
    assert_eq!(table_rows[0].len(), 2, "row 0 merged 3 cols -> 2 cells");
    assert_eq!(table_rows[0][0].col_span, 2);
    assert_eq!(table_rows[0][0].fill_color.as_deref(), Some("#DBEAFE"));
    assert_eq!(table_rows[0][0].border_preset.as_deref(), Some("all"));
    assert_eq!(table_rows[1][0].v_merge.as_deref(), Some("restart"));
    assert_eq!(table_rows[2][0].v_merge.as_deref(), Some("continue"));

    // Verify resized image survived round-trip
    let re_img_anchor = outline_re
        .docx_blocks
        .iter()
        .find_map(|b| match b {
            vibex_core::OfficeDocxFlowBlock::Paragraph { anchor, images, .. }
                if !images.is_empty() =>
            {
                assert_eq!(images[0].width_pt, 300);
                assert_eq!(images[0].height_pt, 180);
                Some(anchor.clone())
            }
            _ => None,
        })
        .expect("image survived round-trip");

    let v_re = reopened.snapshot().unwrap().doc_version;
    let r3 = reopened
        .apply_edits(&OfficeEditRequest {
            expect_version: v_re,
            operations: vec![
                OfficeEditOperation::DocxResizeImage {
                    paragraph_anchor: re_img_anchor,
                    image_index: 0,
                    width_pt: None,
                    height_pt: None,
                    delete: true,
                },
                OfficeEditOperation::DocxSplitTableCell {
                    table_anchor: "table:0".to_owned(),
                    row_index: 0,
                    col_index: 0,
                },
                OfficeEditOperation::DocxSplitTableCell {
                    table_anchor: "table:0".to_owned(),
                    row_index: 1,
                    col_index: 0,
                },
                OfficeEditOperation::DocxSetParagraphHyperlink {
                    anchor: "p0".to_owned(),
                    url: None,
                    display_text: None,
                },
            ],
        })
        .unwrap();
    assert!(r3.applied, "split/unlink/delete refusal: {:?}", r3.refusal);
    let outline_after_split = reopened.read_outline(0, 100).unwrap();
    let split_rows = outline_after_split
        .docx_blocks
        .iter()
        .find_map(|b| match b {
            vibex_core::OfficeDocxFlowBlock::Table { rows, .. } => Some(rows.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(split_rows[0].len(), 3, "row 0 split back to 3 cells");
    assert_eq!(split_rows[1][0].v_merge, None);
    assert_eq!(split_rows[2][0].v_merge, None);
    assert!(
        outline_after_split.docx_blocks.iter().all(|b| match b {
            vibex_core::OfficeDocxFlowBlock::Paragraph { images, .. } => images.is_empty(),
            _ => true,
        }),
        "image should be deleted"
    );

    // 2. Verify workspace-confined image_path materialization via OfficeService
    let dir = HomeTmpTestDir::new("batch3-img-path");
    let docx_path = dir.path().join("doc.docx");
    let png_path = dir.path().join("logo.png");
    fs::write(
        &docx_path,
        generate_blank_ooxml(OfficeCreateKind::Docx).unwrap(),
    )
    .unwrap();
    fs::write(&png_path, &tiny_png_bytes).unwrap();
    let root = dir.path().to_path_buf();
    let svc = vibex_office::OfficeService::new(
        vibex_office::OfficeFontConfig::default(),
        Some(std::sync::Arc::new(move |_| Some(root.clone()))),
    );
    let ws_id = vibex_core::WorkspaceId::new();
    let opened = svc
        .open_session(vibex_core::OpenOfficeSessionRequest {
            workspace_id: Some(ws_id),
            path: docx_path.to_string_lossy().into_owned(),
            instantiate_from_template: false,
        })
        .unwrap();
    let outcome = svc
        .apply_edits(vibex_core::ApplyOfficeEditsRequest {
            session_id: opened.session_id.clone(),
            edit: OfficeEditRequest {
                expect_version: opened.doc_version,
                operations: vec![OfficeEditOperation::DocxInsertImage {
                    after_anchor: "p0".to_owned(),
                    image_path: Some("logo.png".to_owned()),
                    data_base64: None,
                    mime_type: None,
                    width_pt: Some(150),
                    height_pt: None,
                    alt_text: None,
                }],
            },
        })
        .unwrap();
    assert!(
        outcome.applied,
        "image_path insert refusal: {:?}",
        outcome.refusal
    );
    let svc_outline = svc
        .read_outline(vibex_core::ReadOfficeOutlineRequest {
            session_id: opened.session_id,
            cursor: 0,
            limit: 50,
        })
        .unwrap();
    assert!(svc_outline.docx_blocks.iter().any(|b| match b {
        vibex_core::OfficeDocxFlowBlock::Paragraph { images, .. } => {
            images.len() == 1
                && images[0].width_pt == 150
                && images[0].alt_text.as_deref() == Some("logo")
        }
        _ => false,
    }));
}

#[test]
fn batch4_pptx_visual_canvas_images_tables_layouts_hidden_align_opacity_and_png_export() {
    use base64::Engine as _;

    // Minimal valid 1x1 PNG (same verified fixture used in Batch 3 DOCX tests).
    const TINY_PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
    let tiny_png_bytes = base64::engine::general_purpose::STANDARD
        .decode(TINY_PNG_B64)
        .expect("decode tiny png");

    let mut deck =
        OfficeDocumentSession::create_new(None, OfficeCreateKind::Pptx, None, None).unwrap();
    let snap0 = deck.snapshot().unwrap();
    let OfficeFormatSummary::Pptx(p0) = &snap0.summary else {
        panic!("expected pptx summary");
    };
    assert!(
        p0.layouts.len() >= 4,
        "blank pptx should provide switchable layouts, got {}",
        p0.layouts.len()
    );
    let title_content_layout = p0
        .layouts
        .iter()
        .find(|l| l.name.contains("Title and Content"))
        .expect("Title and Content layout")
        .part_path
        .clone();

    // 1. Insert picture, switch slide layout, add shapes for alignment/style tests, and insert connector line.
    let o1 = deck
        .apply_edits(&OfficeEditRequest {
            expect_version: snap0.doc_version,
            operations: vec![
                OfficeEditOperation::PptxSetSlideLayout {
                    slide_index: 0,
                    layout_part_path: title_content_layout.clone(),
                },
                OfficeEditOperation::PptxInsertImage {
                    slide_index: 0,
                    image_path: None,
                    data_base64: Some(TINY_PNG_B64.to_owned()),
                    mime_type: Some("image/png".to_owned()),
                    x_pt: Some(40),
                    y_pt: Some(40),
                    width_pt: Some(120),
                    height_pt: Some(120),
                    name: Some("BrandMark".to_owned()),
                },
                OfficeEditOperation::PptxAddPresetShape {
                    slide_index: 0,
                    geometry: "roundRect".to_owned(),
                    text: Some("Card A\nPoint 2".to_owned()),
                    fill_color: Some("#3B82F6".to_owned()),
                },
                OfficeEditOperation::PptxAddPresetShape {
                    slide_index: 0,
                    geometry: "rect".to_owned(),
                    text: Some("Card B".to_owned()),
                    fill_color: Some("#10B981".to_owned()),
                },
                OfficeEditOperation::PptxAddPresetShape {
                    slide_index: 0,
                    geometry: "line".to_owned(),
                    text: None,
                    fill_color: Some("#2563EB".to_owned()),
                },
            ],
        })
        .unwrap();
    assert!(o1.applied, "batch4 o1 refusal: {:?}", o1.refusal);

    let snap1 = deck.snapshot().unwrap();
    let OfficeFormatSummary::Pptx(p1) = &snap1.summary else {
        panic!("expected pptx summary");
    };
    assert_eq!(
        p1.slides[0].layout_part_path.as_deref(),
        Some(title_content_layout.as_str())
    );

    let r1 = deck
        .render_target(&OfficeRenderTarget::PptxSlide { slide_index: 0 }, 1.0)
        .unwrap();
    let card_a_id = r1
        .interactive_boxes
        .iter()
        .find(|b| {
            b.text_excerpt
                .as_deref()
                .is_some_and(|t| t.contains("Card A"))
        })
        .expect("Card A hit box")
        .anchor
        .rsplit_once("/shape-")
        .unwrap()
        .1
        .to_owned();
    let card_b_id = r1
        .interactive_boxes
        .iter()
        .find(|b| {
            b.text_excerpt
                .as_deref()
                .is_some_and(|t| t.contains("Card B"))
        })
        .expect("Card B hit box")
        .anchor
        .rsplit_once("/shape-")
        .unwrap()
        .1
        .to_owned();
    let pic_id = r1
        .interactive_boxes
        .iter()
        .find(|b| b.label.as_deref() == Some("BrandMark"))
        .expect("BrandMark picture hit box")
        .anchor
        .rsplit_once("/shape-")
        .unwrap()
        .1
        .to_owned();

    // 2. Multi-shape align/distribute + bullets + line spacing + shape fill opacity.
    let o2 = deck
        .apply_edits(&OfficeEditRequest {
            expect_version: snap1.doc_version,
            operations: vec![
                OfficeEditOperation::PptxTransformShape {
                    slide_index: 0,
                    shape_id: card_a_id.clone(),
                    x_pt: 20,
                    y_pt: 80,
                    width_pt: 140,
                    height_pt: 90,
                },
                OfficeEditOperation::PptxTransformShape {
                    slide_index: 0,
                    shape_id: card_b_id.clone(),
                    x_pt: 380,
                    y_pt: 120,
                    width_pt: 140,
                    height_pt: 90,
                },
                OfficeEditOperation::PptxAlignShapes {
                    slide_index: 0,
                    shape_ids: vec![pic_id.clone(), card_a_id.clone(), card_b_id.clone()],
                    alignment: "top".to_owned(),
                },
                OfficeEditOperation::PptxAlignShapes {
                    slide_index: 0,
                    shape_ids: vec![pic_id.clone(), card_a_id.clone(), card_b_id.clone()],
                    alignment: "distribute_h".to_owned(),
                },
                OfficeEditOperation::PptxPatchShapeStyle {
                    slide_index: 0,
                    shape_id: card_a_id.clone(),
                    font_size_pt: Some(16),
                    bold: Some(true),
                    italic: None,
                    underline: None,
                    text_color: None,
                    fill_color: None,
                    alignment: None,
                    stroke_color: None,
                    stroke_width_pt: None,
                    rotation_deg: None,
                    fill_opacity_pct: Some(50),
                    bullet: Some(true),
                    line_spacing_pct: Some(150),
                },
            ],
        })
        .unwrap();
    assert!(o2.applied, "batch4 o2 refusal: {:?}", o2.refusal);

    let r2 = deck
        .render_target(&OfficeRenderTarget::PptxSlide { slide_index: 0 }, 1.0)
        .unwrap();
    let card_a_box = r2
        .interactive_boxes
        .iter()
        .find(|b| {
            b.text_excerpt
                .as_deref()
                .is_some_and(|t| t.contains("Card A"))
        })
        .expect("Card A after style");
    assert!(card_a_box.has_bullets, "Card A should carry bullets");
    assert_eq!(card_a_box.fill_opacity_pct, Some(50));
    assert_eq!(card_a_box.line_spacing_pct, Some(150));

    // 3. Insert native OOXML table, edit cell, add/delete row & column, and hide slide (plus undo!).
    let o3 = deck
        .apply_edits(&OfficeEditRequest {
            expect_version: o2.doc_version,
            operations: vec![OfficeEditOperation::PptxInsertTable {
                slide_index: 0,
                rows: 2,
                cols: 2,
                headers: Some(vec!["Metric".to_owned(), "Value".to_owned()]),
                x_pt: Some(80),
                y_pt: Some(220),
                width_pt: Some(420),
                height_pt: Some(140),
            }],
        })
        .unwrap();
    assert!(
        o3.applied,
        "batch4 o3 insert table refusal: {:?}",
        o3.refusal
    );

    let r3 = deck
        .render_target(&OfficeRenderTarget::PptxSlide { slide_index: 0 }, 1.0)
        .unwrap();
    let table_box = r3
        .interactive_boxes
        .iter()
        .find(|b| b.table_dims == Some((2, 2)))
        .expect("native 2x2 table hit box");
    let table_shape_id = table_box
        .anchor
        .rsplit_once("/shape-")
        .unwrap()
        .1
        .to_owned();
    assert_eq!(
        table_box.table_cells.as_ref().unwrap()[0],
        vec!["Metric".to_owned(), "Value".to_owned()]
    );

    let o4 = deck
        .apply_edits(&OfficeEditRequest {
            expect_version: o3.doc_version,
            operations: vec![
                OfficeEditOperation::PptxEditTableCell {
                    slide_index: 0,
                    shape_id: table_shape_id.clone(),
                    row_index: 1,
                    col_index: 1,
                    text: "99.4%".to_owned(),
                },
                OfficeEditOperation::PptxModifyTableStructure {
                    slide_index: 0,
                    shape_id: table_shape_id.clone(),
                    action: "add_row".to_owned(),
                    index: None,
                },
                OfficeEditOperation::PptxModifyTableStructure {
                    slide_index: 0,
                    shape_id: table_shape_id.clone(),
                    action: "add_col".to_owned(),
                    index: None,
                },
            ],
        })
        .unwrap();
    assert!(o4.applied, "batch4 o4 table edit refusal: {:?}", o4.refusal);

    let r4 = deck
        .render_target(&OfficeRenderTarget::PptxSlide { slide_index: 0 }, 1.0)
        .unwrap();
    let grown_tbl = r4
        .interactive_boxes
        .iter()
        .find(|b| b.table_dims == Some((3, 3)))
        .expect("native 3x3 table after add_row + add_col");
    assert_eq!(grown_tbl.table_cells.as_ref().unwrap()[1][1], "99.4%");

    // 4. Hide slide, verify hidden flag, undo back to visible, redo back to hidden.
    let o5 = deck
        .apply_edits(&OfficeEditRequest {
            expect_version: o4.doc_version,
            operations: vec![OfficeEditOperation::PptxSetSlideHidden {
                slide_index: 0,
                hidden: true,
            }],
        })
        .unwrap();
    assert!(o5.applied, "batch4 o5 hide slide refusal: {:?}", o5.refusal);
    let OfficeFormatSummary::Pptx(p5) = &deck.snapshot().unwrap().summary else {
        panic!("expected pptx summary");
    };
    assert!(p5.slides[0].hidden, "slide 0 should be marked hidden");

    let snap_undo = deck.step_history(false).unwrap();
    let OfficeFormatSummary::Pptx(p_undo) = &snap_undo.summary else {
        panic!("expected pptx summary");
    };
    assert!(
        !p_undo.slides[0].hidden,
        "slide 0 should be visible after undo"
    );

    let snap_redo = deck.step_history(true).unwrap();
    let OfficeFormatSummary::Pptx(p_redo) = &snap_redo.summary else {
        panic!("expected pptx summary");
    };
    assert!(
        p_redo.slides[0].hidden,
        "slide 0 should be hidden after redo"
    );

    let (saved_bytes, verify_report) = deck.save_in_place_bytes().unwrap();
    assert!(verify_report.passed);

    // 5. Verify workspace-confined `PptxInsertImage` path materialization & high-res single-slide PNG export.
    let dir = tempfile::tempdir().unwrap();
    let pptx_path = dir.path().join("deck.pptx");
    let img_path = dir.path().join("hero.png");
    let png_out = dir.path().join("slide-01.png");
    fs::write(&pptx_path, &saved_bytes).unwrap();
    fs::write(&img_path, &tiny_png_bytes).unwrap();
    let root = dir.path().to_path_buf();
    let svc = vibex_office::OfficeService::new(
        vibex_office::OfficeFontConfig::default(),
        Some(std::sync::Arc::new(move |_| Some(root.clone()))),
    );
    let ws_id = vibex_core::WorkspaceId::new();
    let opened = svc
        .open_session(vibex_core::OpenOfficeSessionRequest {
            workspace_id: Some(ws_id),
            path: pptx_path.to_string_lossy().into_owned(),
            instantiate_from_template: false,
        })
        .unwrap();
    let pic_res = svc
        .apply_edits(vibex_core::ApplyOfficeEditsRequest {
            session_id: opened.session_id.clone(),
            edit: OfficeEditRequest {
                expect_version: opened.doc_version,
                operations: vec![OfficeEditOperation::PptxInsertImage {
                    slide_index: 0,
                    image_path: Some("hero.png".to_owned()),
                    data_base64: None,
                    mime_type: None,
                    x_pt: None,
                    y_pt: None,
                    width_pt: Some(180),
                    height_pt: None,
                    name: None,
                }],
            },
        })
        .unwrap();
    assert!(
        pic_res.applied,
        "workspace PptxInsertImage refusal: {:?}",
        pic_res.refusal
    );

    let export_receipt = svc
        .export_artifact(vibex_core::ExportOfficeArtifactRequest {
            session_id: opened.session_id,
            format: vibex_core::OfficeExportFormat::Png,
            output_path: png_out.to_string_lossy().into_owned(),
            render_target: Some(OfficeRenderTarget::PptxSlide { slide_index: 0 }),
        })
        .unwrap();
    assert_eq!(export_receipt.format, vibex_core::OfficeExportFormat::Png);
    let exported_png = fs::read(&png_out).unwrap();
    assert!(exported_png.starts_with(b"\x89PNG\r\n\x1a\n"));
    let pw = u32::from_be_bytes(exported_png[16..20].try_into().unwrap());
    let ph = u32::from_be_bytes(exported_png[20..24].try_into().unwrap());
    assert!(
        pw >= 1440 && ph >= 800,
        "crisp 2.0x slide PNG expected, got {pw}x{ph}"
    );
}
