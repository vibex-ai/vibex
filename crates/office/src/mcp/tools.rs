//! Twelve orthogonal `Office` MCP tool schemas and execution handlers.

use base64::Engine as _;
use serde_json::{Value, json};
use vibex_core::{
    ApplyOfficeEditsRequest, CreateOfficeDocumentRequest, DecideOfficeProposalRequest,
    ExportOfficeArtifactRequest, OfficeCreateKind, OfficeEditOperation, OfficeEditRequest,
    OfficeExportFormat, OfficeProposalDecision, OfficeProposalId, OfficeReadContentRequest,
    OfficeRenderTarget, OfficeSessionId, OpenOfficeSessionRequest, ProposeOfficeEditsRequest,
    ReadOfficeOutlineRequest, RenderOfficePageRequest, RenderOfficeProposalDiffRequest,
    SaveOfficeDocumentRequest, SearchOfficeDocumentRequest, VibexError, VibexResult, office_codes,
};

use crate::mcp::{OfficeMcpHost, OfficeMcpSession, OfficeOverwriteDecision};
use crate::service::{OfficeLeaseOwner, OfficeService};

pub fn initialize_instructions() -> &'static str {
    "Built-in Vibex Office document engine for viewing, creating, searching, rendering, lossless verification, and proposal-first co-authoring of .docx, .xlsx, .pptx, templates (.dotx/.xltx/.potx/.ppsx), macro-enabled packages (read-only sanitized preview), .ods sheets, and .emf/.wmf vector diagrams. When modifying an existing user document, prefer `office_propose` so the user can review hunks and visual diffs before changes touch disk."
}

pub fn tools_list_payload() -> Value {
    json!({
        "tools": [
            {
                "name": "office_open",
                "description": "Open an existing .docx/.xlsx/.pptx/template/macro-package/.emf/.wmf/.ods file inside the workspace (attaching to the live workbench session if already open) and return session_id, engine, access_mode, doc_version, and structural summary.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string", "description": "Workspace-relative or confined absolute file path." },
                        "instantiate_from_template": { "type": "boolean", "description": "When true on a .dotx/.xltx/.potx/.ppsx template, instantiates a new untitled editable document instead of opening the template file itself." }
                    },
                    "required": ["path"]
                }
            },
            {
                "name": "office_create",
                "description": "Create an untitled editable .docx, .xlsx, or .pptx session in memory from a clean built-in skeleton or an existing .dotx/.xltx/.potx template.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "kind": { "type": "string", "enum": ["docx", "xlsx", "pptx"] },
                        "template_path": { "type": "string", "description": "Optional workspace path to a .dotx, .xltx, or .potx template." }
                    },
                    "required": ["kind"]
                }
            },
            {
                "name": "office_close",
                "description": "Release this Agent session's lease on an open Office session_id.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "session_id": { "type": "string" }
                    },
                    "required": ["session_id"]
                }
            },
            {
                "name": "office_outline",
                "description": "Read a paginated structural map of headings, paragraphs, tables, content controls, sheets, defined names, charts, slides, shapes, and speaker notes.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "session_id": { "type": "string" },
                        "cursor": { "type": "integer", "minimum": 0 },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 200 }
                    },
                    "required": ["session_id"]
                }
            },
            {
                "name": "office_grep",
                "description": "Search literal or case-insensitive text across paragraphs, displayed cell values, slide shapes, and speaker notes, returning version-bound anchors.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "session_id": { "type": "string" },
                        "query": { "type": "string" },
                        "case_sensitive": { "type": "boolean" },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 200 }
                    },
                    "required": ["session_id", "query"]
                }
            },
            {
                "name": "office_read",
                "description": "Read exact content at an anchor (e.g. 'p0', 'p0..p5', 'para:1A000001', 'Sheet1!A1:D20', 'slide-1', 'slide-1/shape-2', 'slide-1/notes') or export bounded Markdown when anchor is omitted.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "session_id": { "type": "string" },
                        "anchor": { "type": "string" },
                        "max_chars": { "type": "integer", "minimum": 128, "maximum": 131072 }
                    },
                    "required": ["session_id"]
                }
            },
            {
                "name": "office_edit",
                "description": "Apply a version-checked (expect_version) atomic edit batch (<= 128 steps) in memory. Best for newly created documents; for existing user files prefer office_propose.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "session_id": { "type": "string" },
                        "expect_version": { "type": "string" },
                        "operations": { "type": "array", "description": "Tagged OfficeEditOperation objects (`op`: docx_replace_paragraph_text, docx_replace_paragraph_by_id, docx_insert_paragraph, docx_set_paragraph_style, docx_set_content_control_text, docx_set_checkbox, docx_insert_table, docx_add_table_column, docx_delete_table_column, docx_merge_table_cells, docx_split_table_cell, docx_style_table_cell, docx_toggle_list, docx_insert_page_break, docx_insert_image, docx_resize_image, docx_set_header_footer, docx_add_footnote, docx_set_page_setup, docx_set_paragraph_hyperlink, xlsx_set_cell_input, xlsx_set_range_inputs, xlsx_set_range_values, xlsx_apply_format, xlsx_move_range, xlsx_fill_range, xlsx_delete_rows, xlsx_delete_columns, xlsx_set_column_width, xlsx_auto_fit_columns, xlsx_set_row_height, xlsx_auto_fit_rows, xlsx_set_hyperlink, xlsx_remove_duplicates, xlsx_sort_range, xlsx_sort_range_multi, xlsx_split_text_to_columns, xlsx_set_cell_comment, xlsx_set_data_validation, xlsx_set_sheet_tab_color, xlsx_insert_chart, xlsx_set_rows_hidden, xlsx_set_columns_hidden, xlsx_filter_column_values, xlsx_set_range_number_format, xlsx_set_freeze_panes, xlsx_add_sheet, xlsx_rename_sheet, xlsx_delete_sheet, xlsx_move_sheet, xlsx_duplicate_sheet, xlsx_add_conditional_format, xlsx_clear_conditional_formats, xlsx_merge_cells, xlsx_unmerge_cells, pptx_set_slide_notes, pptx_set_slide_background, pptx_replace_shape_text, pptx_insert_slide, pptx_duplicate_slide, pptx_delete_slide, pptx_move_slide, pptx_add_text_box, pptx_duplicate_shape, pptx_reorder_shape, pptx_add_comment, replace_document_text).", "items": { "type": "object" } }
                    },
                    "required": ["session_id", "expect_version", "operations"]
                }
            },
            {
                "name": "office_propose",
                "description": "Stage an attributed edit batch as a non-destructive pending proposal for human review without mutating the committed document baseline.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "session_id": { "type": "string" },
                        "expect_version": { "type": "string" },
                        "note": { "type": "string", "description": "Short rationale shown to the user in the proposal review drawer." },
                        "operations": { "type": "array", "description": "Tagged OfficeEditOperation objects (`op`: docx_replace_paragraph_text, docx_replace_paragraph_by_id, docx_insert_paragraph, docx_set_paragraph_style, docx_set_content_control_text, docx_set_checkbox, docx_insert_table, docx_add_table_column, docx_delete_table_column, docx_merge_table_cells, docx_split_table_cell, docx_style_table_cell, docx_toggle_list, docx_insert_page_break, docx_insert_image, docx_resize_image, docx_set_header_footer, docx_add_footnote, docx_set_page_setup, docx_set_paragraph_hyperlink, xlsx_set_cell_input, xlsx_set_range_inputs, xlsx_set_range_values, xlsx_apply_format, xlsx_move_range, xlsx_fill_range, xlsx_delete_rows, xlsx_delete_columns, xlsx_set_column_width, xlsx_auto_fit_columns, xlsx_set_row_height, xlsx_auto_fit_rows, xlsx_set_hyperlink, xlsx_remove_duplicates, xlsx_sort_range, xlsx_sort_range_multi, xlsx_split_text_to_columns, xlsx_set_cell_comment, xlsx_set_data_validation, xlsx_set_sheet_tab_color, xlsx_insert_chart, xlsx_set_rows_hidden, xlsx_set_columns_hidden, xlsx_filter_column_values, xlsx_set_range_number_format, xlsx_set_freeze_panes, xlsx_add_sheet, xlsx_rename_sheet, xlsx_delete_sheet, xlsx_move_sheet, xlsx_duplicate_sheet, xlsx_add_conditional_format, xlsx_clear_conditional_formats, xlsx_merge_cells, xlsx_unmerge_cells, pptx_set_slide_notes, pptx_set_slide_background, pptx_replace_shape_text, pptx_insert_slide, pptx_duplicate_slide, pptx_delete_slide, pptx_move_slide, pptx_add_text_box, pptx_duplicate_shape, pptx_reorder_shape, pptx_add_comment, replace_document_text).", "items": { "type": "object" } }
                    },
                    "required": ["session_id", "expect_version", "operations"]
                }
            },
            {
                "name": "office_proposal_decide",
                "description": "List proposals on a session (`action: 'list'`), withdraw a pending proposal (`action: 'withdraw'`), or apply an authorized decision (`accept`, `accept_tracked`, `reject`).",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "session_id": { "type": "string" },
                        "action": { "type": "string", "enum": ["list", "withdraw", "accept", "accept_tracked", "reject"] },
                        "proposal_id": { "type": "string" }
                    },
                    "required": ["session_id", "action"]
                }
            },
            {
                "name": "office_render",
                "description": "Render a DOCX page, PPTX slide, XLSX sheet/range, or pending proposal diff to PNG for visual self-verification.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "session_id": { "type": "string" },
                        "target": { "type": "object", "description": "Tagged OfficeRenderTarget: { kind: 'docx_page', page_index: 0 } | { kind: 'pptx_slide', slide_index: 0 } | { kind: 'xlsx_sheet_used_range', sheet_index: 0 } | { kind: 'xlsx_range', sheet_index: 0, range_a1: 'A1:D10' }" },
                        "proposal_id": { "type": "string", "description": "Optional proposal_id to render before/after visual diff." },
                        "scale": { "type": "number" }
                    },
                    "required": ["session_id", "target"]
                }
            },
            {
                "name": "office_verify",
                "description": "Trial-save and reopen the session (or a staged proposal_id) in memory, auditing untouched OPC part byte identity.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "session_id": { "type": "string" },
                        "proposal_id": { "type": "string" }
                    },
                    "required": ["session_id"]
                }
            },
            {
                "name": "office_save",
                "description": "Atomically write committed state (or export pdf / svg / png / markdown / macro_free_ooxml) to a workspace-confined path.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "session_id": { "type": "string" },
                        "target_path": { "type": "string" },
                        "export_format": { "type": "string", "enum": ["pdf", "svg", "png", "markdown", "macro_free_ooxml"] },
                        "render_target": { "type": "object" },
                        "expected_fs_revision": { "type": "string" }
                    },
                    "required": ["session_id"]
                }
            }
        ]
    })
}

pub async fn dispatch_tool_call(
    service: &OfficeService,
    host: Option<&dyn OfficeMcpHost>,
    session: &OfficeMcpSession,
    params: &Value,
) -> Value {
    let name = params.get("name").and_then(Value::as_str).unwrap_or("");
    let args = vibex_core::normalize_mcp_tool_arguments(params.get("arguments"));
    let outcome = match name {
        "office_open" => tool_open(service, session, &args),
        "office_create" => tool_create(service, session, &args),
        "office_close" => tool_close(service, session, &args),
        "office_outline" => tool_outline(service, &args),
        "office_grep" => tool_grep(service, &args),
        "office_read" => tool_read(service, &args),
        "office_edit" => tool_edit(service, &args),
        "office_propose" => tool_propose(service, session, &args),
        "office_proposal_decide" => tool_proposal_decide(service, session, &args),
        "office_render" => tool_render(service, &args),
        "office_verify" => tool_verify(service, &args),
        "office_save" => tool_save(service, host, session, &args).await,
        "" => Err(VibexError::validation(
            "office_mcp_tool_missing",
            "MCP tools/call `name` is required",
        )),
        other => Err(VibexError::validation(
            "office_mcp_tool_unknown",
            format!("Unknown Office MCP tool `{other}`"),
        )),
    };

    match outcome {
        Ok(val) => val,
        Err(err) => error_tool_result(&err),
    }
}

fn tool_open(
    service: &OfficeService,
    session: &OfficeMcpSession,
    args: &Value,
) -> VibexResult<Value> {
    let path = required_str(args, "path")?;
    let instantiate = args
        .get("instantiate_from_template")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let snap = service.open_session_for_owner(
        OpenOfficeSessionRequest {
            workspace_id: session.workspace_id.clone(),
            path,
            instantiate_from_template: instantiate,
        },
        OfficeLeaseOwner::AgentSession(session.agent_session_id.as_str().to_owned()),
        Some(&session.allowed_roots),
    )?;
    json_tool_result(&snap)
}

fn tool_create(
    service: &OfficeService,
    session: &OfficeMcpSession,
    args: &Value,
) -> VibexResult<Value> {
    let kind_raw = required_str(args, "kind")?;
    let kind: OfficeCreateKind = serde_json::from_value(Value::String(kind_raw)).map_err(|_| {
        VibexError::validation(
            office_codes::FORMAT_UNRECOGNIZED,
            "`kind` must be one of `docx`, `xlsx`, or `pptx`",
        )
    })?;
    let template_path = optional_str(args, "template_path");
    let snap = service.create_document_for_owner(
        CreateOfficeDocumentRequest {
            workspace_id: session.workspace_id.clone(),
            kind,
            template_path,
        },
        OfficeLeaseOwner::AgentSession(session.agent_session_id.as_str().to_owned()),
        Some(&session.allowed_roots),
    )?;
    json_tool_result(&snap)
}

fn tool_close(
    service: &OfficeService,
    session: &OfficeMcpSession,
    args: &Value,
) -> VibexResult<Value> {
    let session_id = parse_session_id(args)?;
    service.close_session_for_owner(
        &session_id,
        &OfficeLeaseOwner::AgentSession(session.agent_session_id.as_str().to_owned()),
    )?;
    json_tool_result(&json!({ "closed": true, "sessionId": session_id }))
}

fn tool_outline(service: &OfficeService, args: &Value) -> VibexResult<Value> {
    let session_id = parse_session_id(args)?;
    let cursor = args.get("cursor").and_then(Value::as_u64).unwrap_or(0) as usize;
    let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(50) as usize;
    let page = service.read_outline(ReadOfficeOutlineRequest {
        session_id,
        cursor,
        limit,
    })?;
    json_tool_result(&page)
}

fn tool_grep(service: &OfficeService, args: &Value) -> VibexResult<Value> {
    let session_id = parse_session_id(args)?;
    let query = required_str(args, "query")?;
    let case_sensitive = args
        .get("case_sensitive")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(50) as usize;
    let hits = service.search_document(SearchOfficeDocumentRequest {
        session_id,
        query,
        case_sensitive,
        limit,
    })?;
    json_tool_result(&hits)
}

fn tool_read(service: &OfficeService, args: &Value) -> VibexResult<Value> {
    let session_id = parse_session_id(args)?;
    let anchor = optional_str(args, "anchor");
    let max_chars = args
        .get("max_chars")
        .and_then(Value::as_u64)
        .map(|n| n as usize);
    let res = service.read_content(OfficeReadContentRequest {
        session_id,
        anchor,
        max_chars,
    })?;
    json_tool_result(&res)
}

fn tool_edit(service: &OfficeService, args: &Value) -> VibexResult<Value> {
    let session_id = parse_session_id(args)?;
    let expect_version = required_str(args, "expect_version")?;
    let operations = parse_edit_operations(args)?;
    let outcome = service.apply_edits(ApplyOfficeEditsRequest {
        session_id,
        edit: OfficeEditRequest {
            expect_version,
            operations,
        },
    })?;
    json_tool_result(&outcome)
}

fn tool_propose(
    service: &OfficeService,
    session: &OfficeMcpSession,
    args: &Value,
) -> VibexResult<Value> {
    let session_id = parse_session_id(args)?;
    let expect_version = required_str(args, "expect_version")?;
    let note = optional_str(args, "note");
    let operations = parse_edit_operations(args)?;
    let summary = service.propose_edits(ProposeOfficeEditsRequest {
        session_id,
        author: session.actor_label.clone(),
        note,
        edit: OfficeEditRequest {
            expect_version,
            operations,
        },
    })?;
    json_tool_result(&summary)
}

fn tool_proposal_decide(
    service: &OfficeService,
    session: &OfficeMcpSession,
    args: &Value,
) -> VibexResult<Value> {
    let session_id = parse_session_id(args)?;
    let action = required_str(args, "action")?;
    if action == "list" {
        let snap = service.get_session_snapshot(&session_id)?;
        return json_tool_result(&json!({
            "sessionId": session_id,
            "docVersion": snap.doc_version,
            "proposals": snap.proposals,
        }));
    }

    let proposal_id = OfficeProposalId::parse(required_str(args, "proposal_id")?)?;
    let decision = match action.as_str() {
        "withdraw" | "reject" => OfficeProposalDecision::Reject,
        "accept" => {
            if !session.can_accept_proposals {
                return Err(VibexError::permission(
                    "office_proposal_user_review_required",
                    "Pending proposals on existing user documents must be accepted by the user in the Office review bar",
                ));
            }
            OfficeProposalDecision::Accept
        }
        "accept_tracked" => {
            if !session.can_accept_proposals {
                return Err(VibexError::permission(
                    "office_proposal_user_review_required",
                    "Pending proposals on existing user documents must be accepted by the user in the Office review bar",
                ));
            }
            OfficeProposalDecision::AcceptTracked
        }
        _ => {
            return Err(VibexError::validation(
                "office_invalid_proposal_action",
                "`action` must be `list`, `withdraw`, `accept`, `accept_tracked`, or `reject`",
            ));
        }
    };

    let snap = service.decide_proposal(DecideOfficeProposalRequest {
        session_id,
        proposal_id,
        decision,
    })?;
    json_tool_result(&snap)
}

fn tool_render(service: &OfficeService, args: &Value) -> VibexResult<Value> {
    let session_id = parse_session_id(args)?;
    let target_val = args.get("target").cloned().ok_or_else(|| {
        VibexError::validation(
            "office_render_target_missing",
            "`target` object is required",
        )
    })?;
    let target: OfficeRenderTarget = serde_json::from_value(target_val).map_err(|_| {
        VibexError::validation(
            "office_render_target_invalid",
            "`target` does not match a valid OfficeRenderTarget variant",
        )
    })?;
    let scale = args
        .get("scale")
        .and_then(Value::as_f64)
        .map_or(1.0f32, |v| v as f32);

    if let Some(pid_raw) = optional_str(args, "proposal_id") {
        let proposal_id = OfficeProposalId::parse(pid_raw)?;
        let diff_render = service.render_proposal_diff(RenderOfficeProposalDiffRequest {
            session_id,
            proposal_id,
            target,
            scale,
        })?;
        let mut blocks = vec![json!({
            "type": "text",
            "text": serde_json::to_string_pretty(&json!({
                "proposalId": diff_render.proposal_id,
                "targetKey": diff_render.target_key,
                "hasBefore": diff_render.before_png.is_some(),
                "hasAfter": diff_render.after_png.is_some(),
            })).unwrap_or_default(),
        })];
        if let Some(after) = diff_render.after_png {
            blocks.push(json!({
                "type": "image",
                "data": base64::engine::general_purpose::STANDARD.encode(&after.png_bytes),
                "mimeType": "image/png",
            }));
        }
        return Ok(json!({ "content": blocks, "isError": false }));
    }

    let rendered = service.render_page(RenderOfficePageRequest {
        session_id,
        target,
        scale,
    })?;
    let meta_text = serde_json::to_string_pretty(&json!({
        "targetKey": rendered.target_key,
        "widthPx": rendered.width_px,
        "heightPx": rendered.height_px,
        "pageWidthPt": rendered.page_width_pt,
        "pageHeightPt": rendered.page_height_pt,
        "interactiveBoxCount": rendered.interactive_boxes.len(),
        "fontSubstitutions": rendered.font_substitutions,
    }))
    .unwrap_or_default();
    let b64 = base64::engine::general_purpose::STANDARD.encode(&rendered.png_bytes);

    Ok(json!({
        "content": [
            { "type": "text", "text": meta_text },
            { "type": "image", "data": b64, "mimeType": "image/png" }
        ],
        "isError": false,
    }))
}

fn tool_verify(service: &OfficeService, args: &Value) -> VibexResult<Value> {
    let session_id = parse_session_id(args)?;
    let proposal_id = optional_str(args, "proposal_id")
        .map(OfficeProposalId::parse)
        .transpose()?;
    let report = service.verify_session(&session_id, proposal_id.as_ref())?;
    json_tool_result(&report)
}

async fn tool_save(
    service: &OfficeService,
    host: Option<&dyn OfficeMcpHost>,
    session: &OfficeMcpSession,
    args: &Value,
) -> VibexResult<Value> {
    let session_id = parse_session_id(args)?;
    let target_path = optional_str(args, "target_path");

    if let Some(fmt_raw) = optional_str(args, "export_format") {
        let format: OfficeExportFormat =
            serde_json::from_value(Value::String(fmt_raw)).map_err(|_| {
                VibexError::validation(
                    office_codes::EXPORT_UNSUPPORTED,
                    "Unsupported `export_format`",
                )
            })?;
        let output_path = target_path.ok_or_else(|| {
            VibexError::validation(
                "office_target_path_required",
                "`target_path` is required when `export_format` is specified",
            )
        })?;
        let render_target = args
            .get("render_target")
            .cloned()
            .map(serde_json::from_value::<OfficeRenderTarget>)
            .transpose()
            .map_err(|_| {
                VibexError::validation(
                    "office_render_target_invalid",
                    "Invalid `render_target` for artifact export",
                )
            })?;

        let (resolved_dest, _) = service.inspect_mcp_save_policy(
            &session_id,
            Some(&output_path),
            &session.allowed_roots,
        )?;
        if resolved_dest.exists() {
            let decision = match host {
                Some(h) => {
                    h.request_overwrite_approval(
                        session,
                        &resolved_dest,
                        "Overwrite existing exported Office artifact on disk",
                    )
                    .await
                }
                None => OfficeOverwriteDecision::Deny,
            };
            if decision != OfficeOverwriteDecision::Approve {
                return Err(VibexError::permission(
                    "office_overwrite_approval_denied",
                    "Overwriting an existing file on disk requires explicit user approval",
                ));
            }
        }

        let receipt = service.export_artifact_confined(
            ExportOfficeArtifactRequest {
                session_id,
                format,
                output_path,
                render_target,
            },
            Some(&session.allowed_roots),
        )?;
        return json_tool_result(&receipt);
    }

    let (resolved_dest, requires_approval) = service.inspect_mcp_save_policy(
        &session_id,
        target_path.as_deref(),
        &session.allowed_roots,
    )?;
    if requires_approval {
        let decision = match host {
            Some(h) => {
                h.request_overwrite_approval(
                    session,
                    &resolved_dest,
                    "Overwrite existing Office document with unreviewed direct Agent edits",
                )
                .await
            }
            None => OfficeOverwriteDecision::Deny,
        };
        if decision != OfficeOverwriteDecision::Approve {
            return Err(VibexError::permission(
                "office_overwrite_approval_denied",
                "Overwriting an existing Office document with unreviewed direct edits was denied; use `office_propose` so the user can review changes first",
            ));
        }
    }

    let receipt = service.save_document_confined(
        SaveOfficeDocumentRequest {
            session_id,
            target_path,
            expected_fs_revision: optional_str(args, "expected_fs_revision"),
        },
        Some(&session.allowed_roots),
    )?;
    json_tool_result(&receipt)
}

fn parse_session_id(args: &Value) -> VibexResult<OfficeSessionId> {
    OfficeSessionId::parse(required_str(args, "session_id")?)
}

fn parse_edit_operations(args: &Value) -> VibexResult<Vec<OfficeEditOperation>> {
    let raw = args.get("operations").cloned().ok_or_else(|| {
        VibexError::validation(
            "office_operations_missing",
            "`operations` array is required",
        )
    })?;
    serde_json::from_value::<Vec<OfficeEditOperation>>(raw).map_err(|err| {
        VibexError::validation(
            "office_operations_invalid",
            format!("Invalid `operations` payload: {err}"),
        )
    })
}

fn required_str(args: &Value, key: &str) -> VibexResult<String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| {
            VibexError::validation(
                "office_mcp_invalid_argument",
                format!("`{key}` must be a non-empty string"),
            )
        })
}

fn optional_str(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn json_tool_result<T: serde::Serialize>(payload: &T) -> VibexResult<Value> {
    let text = serde_json::to_string_pretty(payload).map_err(|_| {
        VibexError::process(
            office_codes::WORKER_PROTOCOL_FAILED,
            "Failed to serialize Office MCP tool response",
        )
    })?;
    Ok(json!({
        "content": [{ "type": "text", "text": text }],
        "isError": false,
    }))
}

fn error_tool_result(err: &VibexError) -> Value {
    let text = serde_json::to_string_pretty(&json!({
        "category": err.category,
        "code": err.code,
        "message": err.message,
        "recoveryHint": err.recovery_hint,
    }))
    .unwrap_or_else(|_| format!("{}: {}", err.code, err.message));
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": true,
    })
}
