//! Native Office document engine, format-sniffing security guards, externalized
//! font resolution, metafile SVG conversion, supervised worker isolation,
//! multi-session runtime service, and built-in loopback MCP server.

pub mod blank;
pub mod diff;
pub mod docx;
pub mod error;
pub mod fonts;
pub mod limits;
pub mod mcp;
pub mod metafile;
pub mod ods_fallback;
pub mod pptx;
pub mod proposals;
pub mod service;
pub mod session;
pub mod variants;
pub mod verify;
pub mod worker;
pub mod xlsx;
pub mod xlsx_ooxml;

pub use blank::{generate_blank_ooxml, instantiate_from_template};
pub use diff::diff_office_revisions;
pub use fonts::{HybridFontProvider, OfficeFontConfig};
pub use limits::{
    ArchiveBudget, normalize_archive_security_path, preflight_and_extract_zip_parts,
    read_office_source_file, validate_render_dimensions, validate_render_scale,
};
pub use mcp::{
    MAX_OFFICE_MCP_BODY_BYTES, OFFICE_MCP_ENDPOINT_ENV, OFFICE_MCP_TOKEN_ENV, OfficeMcpEndpoint,
    OfficeMcpHandler, OfficeMcpHost, OfficeMcpSession, OfficeOverwriteDecision,
    run_office_mcp_stdio,
};
pub use metafile::{
    convert_metafile_to_svg, is_supported_metafile, verify_script_free_self_contained_svg,
};
pub use ods_fallback::OdsReadOnlyWorkbook;
pub use proposals::StagedOfficeProposal;
pub use service::{
    OfficeLeaseOwner, OfficeService, WorkspaceRootResolver, compute_fs_revision,
    compute_path_fs_revision, resolve_confined_office_path,
};
pub use session::OfficeDocumentSession;
pub use variants::{
    DetectedOfficeFormat, DetectedOoxmlPackage, export_macro_free_copy_bytes,
    instantiate_document_from_template_bytes, prepare_ooxml_engine_bytes,
    restore_authored_main_content_type, sniff_office_bytes,
};
pub use verify::verify_ooxml_round_trip;
pub use worker::{
    IsolatedOfficeExecution, OFFICE_WORKER_CLI_FLAG, OFFICE_WORKER_TIMEOUT,
    OfficeCancellationToken, OfficeWorkerDisposition, OfficeWorkerFaultMode, OfficeWorkerJob,
    OfficeWorkerOutput, office_worker_temp_base_dir, run_isolated_office_job,
    run_office_worker_cli, try_run_office_worker_from_env_args,
};
