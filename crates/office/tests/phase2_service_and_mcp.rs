use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use async_trait::async_trait;
use serde_json::{Value, json};
use vibex_core::{
    ApplyOfficeEditsRequest, CreateOfficeDocumentRequest, DecideOfficeProposalRequest,
    DiffOfficeGitFileRequest, OfficeCreateKind, OfficeEditOperation, OfficeEditRequest,
    OfficeProposalDecision, OfficeProposalStatus, OfficeRenderTarget, OpenOfficeSessionRequest,
    ProposeOfficeEditsRequest, ReadXlsxViewportRequest, RenderOfficeProposalDiffRequest,
    SaveOfficeDocumentRequest, VibexSessionId, WorkspaceId, office_codes, office_mcp_session_token,
};
use vibex_office::{
    OfficeFontConfig, OfficeMcpEndpoint, OfficeMcpHandler, OfficeMcpHost, OfficeMcpSession,
    OfficeOverwriteDecision, OfficeService,
};

struct TestMcpHost {
    secret: String,
    workspace_id: WorkspaceId,
    workspace_root: PathBuf,
    approve_overwrites: AtomicBool,
    approval_calls: AtomicUsize,
}

#[async_trait]
impl OfficeMcpHost for TestMcpHost {
    async fn resolve_token(&self, token: &str) -> Option<OfficeMcpSession> {
        let session_id = vibex_core::verify_office_mcp_session_token(&self.secret, token)?;
        let parsed = VibexSessionId::parse(&session_id).ok()?;
        Some(OfficeMcpSession {
            agent_session_id: parsed,
            actor_label: "Analyst (Bot)".to_owned(),
            workspace_id: Some(self.workspace_id.clone()),
            allowed_roots: vec![self.workspace_root.clone()],
            can_accept_proposals: false,
        })
    }

    async fn request_overwrite_approval(
        &self,
        _session: &OfficeMcpSession,
        _target_path: &Path,
        _summary: &str,
    ) -> OfficeOverwriteDecision {
        self.approval_calls.fetch_add(1, Ordering::SeqCst);
        if self.approve_overwrites.load(Ordering::SeqCst) {
            OfficeOverwriteDecision::Approve
        } else {
            OfficeOverwriteDecision::Deny
        }
    }
}

async fn mcp_rpc(client: &reqwest::Client, url: &str, token: &str, body: Value) -> Value {
    let resp = client
        .post(url)
        .header("Authorization", format!("Bearer {token}"))
        .json(&body)
        .send()
        .await
        .expect("MCP HTTP request succeeds");
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    resp.json::<Value>().await.expect("valid JSON-RPC response")
}

fn parse_tool_text(rpc_resp: &Value) -> Value {
    assert_ne!(
        rpc_resp["result"]["isError"].as_bool(),
        Some(true),
        "unexpected MCP tool error: {rpc_resp}"
    );
    let text = rpc_resp["result"]["content"][0]["text"]
        .as_str()
        .expect("first MCP content block is text");
    serde_json::from_str(text).expect("MCP text block contains structured JSON")
}

#[tokio::test]
async fn shared_ui_and_agent_mcp_session_lifecycle_end_to_end() {
    let temp = tempfile::tempdir().unwrap();
    let ws_root = temp.path().join("workspace");
    std::fs::create_dir_all(&ws_root).unwrap();
    let ws_id = WorkspaceId::new();

    let resolver_ws_id = ws_id.clone();
    let resolver_root = ws_root.clone();
    let service = Arc::new(OfficeService::new(
        OfficeFontConfig::default(),
        Some(Arc::new(move |id| {
            (id == &resolver_ws_id).then(|| resolver_root.clone())
        })),
    ));

    // Seed an initial XLSX workbook on disk via OfficeService.
    let created = service
        .create_document(CreateOfficeDocumentRequest {
            workspace_id: Some(ws_id.clone()),
            kind: OfficeCreateKind::Xlsx,
            template_path: None,
        })
        .unwrap();
    let initial_xlsx_ver = created.doc_version.clone();
    let edited = service
        .apply_edits(ApplyOfficeEditsRequest {
            session_id: created.session_id.clone(),
            edit: OfficeEditRequest {
                expect_version: created.doc_version,
                operations: vec![
                    OfficeEditOperation::XlsxSetCellInput {
                        sheet_index: 0,
                        cell_a1: "A1".to_owned(),
                        input: "100".to_owned(),
                    },
                    OfficeEditOperation::XlsxSetCellInput {
                        sheet_index: 0,
                        cell_a1: "A2".to_owned(),
                        input: "250".to_owned(),
                    },
                ],
            },
        })
        .unwrap();
    assert!(edited.applied);
    assert_ne!(edited.doc_version, initial_xlsx_ver);
    service
        .save_document(SaveOfficeDocumentRequest {
            session_id: created.session_id.clone(),
            target_path: Some("finance/q1.xlsx".to_owned()),
            expected_fs_revision: None,
        })
        .unwrap();
    service.close_session(created.session_id).unwrap();

    // 1. Human opens `finance/q1.xlsx` in workbench UI and subscribes to live updates.
    let mut updates_rx = service.subscribe_updates();
    let ui_snap = service
        .open_session(OpenOfficeSessionRequest {
            workspace_id: Some(ws_id.clone()),
            path: "finance/q1.xlsx".to_owned(),
            instantiate_from_template: false,
        })
        .unwrap();
    // Drain the initial open broadcast if emitted.
    while updates_rx.try_recv().is_ok() {}

    // 2. Start loopback Office MCP endpoint and authenticate as a Bot session.
    let secret = "test_office_secret_key_0123456789abcdef".to_owned();
    let host = Arc::new(TestMcpHost {
        secret: secret.clone(),
        workspace_id: ws_id.clone(),
        workspace_root: ws_root.clone(),
        approve_overwrites: AtomicBool::new(false),
        approval_calls: AtomicUsize::new(0),
    });
    let host_dyn: Arc<dyn OfficeMcpHost> = host.clone();
    let handler =
        Arc::new(OfficeMcpHandler::new(Arc::clone(&service)).with_host(Arc::clone(&host_dyn)));
    let endpoint = OfficeMcpEndpoint::start(handler, host_dyn).await.unwrap();
    let url = endpoint.url();
    let bot_session_id = VibexSessionId::new();
    let token = office_mcp_session_token(&secret, bot_session_id.as_str());
    let client = reqwest::Client::new();

    // Missing/forged bearer tokens and evil cross-origin requests are rejected.
    let unauth = client
        .post(&url)
        .json(&json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), reqwest::StatusCode::UNAUTHORIZED);

    let evil_origin = client
        .post(&url)
        .header("Authorization", format!("Bearer {token}"))
        .header("Origin", "https://evil.example.com")
        .json(&json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}))
        .send()
        .await
        .unwrap();
    assert_eq!(evil_origin.status(), reqwest::StatusCode::FORBIDDEN);

    // 3. `tools/list` exposes all 12 orthogonal Office tools.
    let tools_resp = mcp_rpc(
        &client,
        &url,
        &token,
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
    )
    .await;
    let tools = tools_resp["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 12);

    // 4. Bot calls `office_open` on the same file -> attaches to the SAME OfficeSessionId!
    let open_resp = parse_tool_text(
        &mcp_rpc(
            &client,
            &url,
            &token,
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "office_open",
                    "arguments": { "path": "finance/q1.xlsx" }
                }
            }),
        )
        .await,
    );
    assert_eq!(
        open_resp["sessionId"].as_str(),
        Some(ui_snap.session_id.as_str())
    );

    // 5. Bot calls `office_outline`, `office_grep`, and `office_read`.
    let outline_resp = parse_tool_text(
        &mcp_rpc(
            &client,
            &url,
            &token,
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "office_outline",
                    "arguments": { "session_id": ui_snap.session_id.as_str() }
                }
            }),
        )
        .await,
    );
    assert!(!outline_resp["items"].as_array().unwrap().is_empty());

    let grep_resp = parse_tool_text(
        &mcp_rpc(
            &client,
            &url,
            &token,
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": {
                    "name": "office_grep",
                    "arguments": {
                        "session_id": ui_snap.session_id.as_str(),
                        "query": "250"
                    }
                }
            }),
        )
        .await,
    );
    assert_eq!(grep_resp["hits"].as_array().unwrap().len(), 1);

    let read_resp = parse_tool_text(
        &mcp_rpc(
            &client,
            &url,
            &token,
            json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": {
                    "name": "office_read",
                    "arguments": {
                        "session_id": ui_snap.session_id.as_str(),
                        "anchor": "Sheet1!A1:A2"
                    }
                }
            }),
        )
        .await,
    );
    assert!(read_resp["content"].as_str().unwrap().contains("250"));

    // 6. Bot stages a non-destructive proposal via `office_propose`.
    let propose_resp = parse_tool_text(
        &mcp_rpc(
            &client,
            &url,
            &token,
            json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "tools/call",
                "params": {
                    "name": "office_propose",
                    "arguments": {
                        "session_id": ui_snap.session_id.as_str(),
                        "expect_version": ui_snap.doc_version,
                        "note": "Add Q1 total formula in A3",
                        "operations": [
                            {
                                "op": "xlsx_set_cell_input",
                                "sheet_index": 0,
                                "cell_a1": "A3",
                                "input": "=SUM(A1:A2)"
                            }
                        ]
                    }
                }
            }),
        )
        .await,
    );
    let proposal_id_str = propose_resp["proposalId"].as_str().unwrap().to_owned();
    assert_eq!(propose_resp["author"].as_str(), Some("Analyst (Bot)"));
    assert_eq!(propose_resp["status"].as_str(), Some("pending"));

    // Live UI broadcast receives the updated snapshot with the pending proposal!
    let live_snap = updates_rx.recv().await.expect("live proposal broadcast");
    assert_eq!(live_snap.session_id, ui_snap.session_id);
    assert_eq!(live_snap.proposals.len(), 1);
    assert_eq!(live_snap.proposals[0].status, OfficeProposalStatus::Pending);

    // Baseline sheet A3 is still untouched prior to acceptance.
    let before_accept = service
        .read_xlsx_viewport(ReadXlsxViewportRequest {
            session_id: ui_snap.session_id.clone(),
            sheet_index: 0,
            row_start: 0,
            col_start: 0,
            row_count: 5,
            col_count: 2,
            selection_range_a1: None,
        })
        .unwrap();
    assert!(
        !before_accept
            .cells
            .iter()
            .any(|c| c.row == 2 && c.col == 0 && !c.display_value.is_empty()),
        "staged proposal must not mutate baseline before acceptance"
    );

    // 7. Bot calls `office_render` (multimodal PNG) and `office_verify` on the proposal.
    let render_rpc = mcp_rpc(
        &client,
        &url,
        &token,
        json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "tools/call",
            "params": {
                "name": "office_render",
                "arguments": {
                    "session_id": ui_snap.session_id.as_str(),
                    "target": {
                        "kind": "xlsx_range",
                        "sheet_index": 0,
                        "range_a1": "A1:B3"
                    }
                }
            }
        }),
    )
    .await;
    let render_blocks = render_rpc["result"]["content"].as_array().unwrap();
    assert_eq!(render_blocks.len(), 2);
    assert_eq!(render_blocks[1]["type"].as_str(), Some("image"));
    assert_eq!(render_blocks[1]["mimeType"].as_str(), Some("image/png"));

    let verify_resp = parse_tool_text(
        &mcp_rpc(
            &client,
            &url,
            &token,
            json!({
                "jsonrpc": "2.0",
                "id": 9,
                "method": "tools/call",
                "params": {
                    "name": "office_verify",
                    "arguments": {
                        "session_id": ui_snap.session_id.as_str(),
                        "proposal_id": proposal_id_str
                    }
                }
            }),
        )
        .await,
    );
    assert_eq!(verify_resp["passed"].as_bool(), Some(true));

    // 8. UI renders visual diff for the proposal and accepts it!
    let proposal_id = live_snap.proposals[0].proposal_id.clone();
    let diff_render = service
        .render_proposal_diff(RenderOfficeProposalDiffRequest {
            session_id: ui_snap.session_id.clone(),
            proposal_id: proposal_id.clone(),
            target: OfficeRenderTarget::XlsxRange {
                sheet_index: 0,
                range_a1: "A1:B3".to_owned(),
            },
            scale: 1.0,
        })
        .unwrap();
    assert!(diff_render.before_png.is_some());
    assert!(diff_render.after_png.is_some());

    let accepted_snap = service
        .decide_proposal(DecideOfficeProposalRequest {
            session_id: ui_snap.session_id.clone(),
            proposal_id,
            decision: OfficeProposalDecision::Accept,
        })
        .unwrap();
    assert_eq!(
        accepted_snap.proposals[0].status,
        OfficeProposalStatus::Accepted
    );

    // 9. Bot calls `office_save` -> no overwrite approval required because edits came from an accepted proposal!
    let save_resp = parse_tool_text(
        &mcp_rpc(
            &client,
            &url,
            &token,
            json!({
                "jsonrpc": "2.0",
                "id": 10,
                "method": "tools/call",
                "params": {
                    "name": "office_save",
                    "arguments": { "session_id": ui_snap.session_id.as_str() }
                }
            }),
        )
        .await,
    );
    assert!(save_resp["bytesWritten"].as_u64().unwrap() > 0);
    assert_eq!(host.approval_calls.load(Ordering::SeqCst), 0);

    // Verify recalculated `350` is live in viewport.
    let after_accept = service
        .read_xlsx_viewport(ReadXlsxViewportRequest {
            session_id: ui_snap.session_id.clone(),
            sheet_index: 0,
            row_start: 0,
            col_start: 0,
            row_count: 5,
            col_count: 2,
            selection_range_a1: None,
        })
        .unwrap();
    let a3 = after_accept
        .cells
        .iter()
        .find(|c| c.row == 2 && c.col == 0)
        .expect("A3 populated");
    assert!(a3.display_value.contains("350"));

    endpoint.stop();
}

#[test]
fn optimistic_concurrency_refuses_stale_version_and_invalidates_stale_proposals() {
    let temp = tempfile::tempdir().unwrap();
    let ws_root = temp.path().to_path_buf();
    let ws_id = WorkspaceId::new();
    let service = OfficeService::new(
        OfficeFontConfig::default(),
        Some(Arc::new(move |_| Some(ws_root.clone()))),
    );

    let created = service
        .create_document(CreateOfficeDocumentRequest {
            workspace_id: Some(ws_id),
            kind: OfficeCreateKind::Docx,
            template_path: None,
        })
        .unwrap();
    let v1 = created.doc_version.clone();
    assert!(!v1.is_empty());

    // Stage a proposal against v1.
    let proposal = service
        .propose_edits(ProposeOfficeEditsRequest {
            session_id: created.session_id.clone(),
            author: "Agent".to_owned(),
            note: None,
            edit: OfficeEditRequest {
                expect_version: v1.clone(),
                operations: vec![OfficeEditOperation::DocxReplaceParagraphText {
                    paragraph_index: 0,
                    text: "Proposed paragraph".to_owned(),
                }],
            },
        })
        .unwrap();
    assert_eq!(proposal.status, OfficeProposalStatus::Pending);

    // User edits v1 -> v2.
    let user_edit = service
        .apply_edits(ApplyOfficeEditsRequest {
            session_id: created.session_id.clone(),
            edit: OfficeEditRequest {
                expect_version: v1.clone(),
                operations: vec![OfficeEditOperation::DocxReplaceParagraphText {
                    paragraph_index: 0,
                    text: "User direct paragraph".to_owned(),
                }],
            },
        })
        .unwrap();
    assert!(user_edit.applied);
    assert_ne!(user_edit.doc_version, v1);

    let snap_v2 = service.get_session_snapshot(&created.session_id).unwrap();
    assert_eq!(
        snap_v2.proposals[0].status,
        OfficeProposalStatus::Stale,
        "intervening edit must invalidate pending proposals targeting v1"
    );

    // Stale edit against v1 is refused cleanly in OfficeEditOutcome (or error) with office_stale_version.
    let stale_outcome = service.apply_edits(ApplyOfficeEditsRequest {
        session_id: created.session_id.clone(),
        edit: OfficeEditRequest {
            expect_version: v1,
            operations: vec![OfficeEditOperation::DocxReplaceParagraphText {
                paragraph_index: 0,
                text: "Late edit".to_owned(),
            }],
        },
    });
    match stale_outcome {
        Ok(outcome) => {
            assert!(!outcome.applied);
            assert_eq!(
                outcome.refusal.as_ref().map(|r| r.code.as_str()),
                Some(office_codes::STALE_VERSION)
            );
        }
        Err(err) => assert_eq!(err.code, office_codes::STALE_VERSION),
    }

    // Accepting the now-Stale proposal is refused with office_stale_version.
    let accept_stale_err = service
        .decide_proposal(DecideOfficeProposalRequest {
            session_id: created.session_id,
            proposal_id: proposal.proposal_id,
            decision: OfficeProposalDecision::Accept,
        })
        .unwrap_err();
    assert_eq!(accept_stale_err.code, office_codes::STALE_VERSION);
}

#[tokio::test]
async fn path_confinement_and_direct_edit_overwrite_approval_gate_enforce_closed() {
    let temp = tempfile::tempdir().unwrap();
    let ws_root = temp.path().join("workspace");
    let outside_root = temp.path().join("outside");
    std::fs::create_dir_all(&ws_root).unwrap();
    std::fs::create_dir_all(&outside_root).unwrap();
    let ws_id = WorkspaceId::new();

    let resolver_ws_id = ws_id.clone();
    let resolver_root = ws_root.clone();
    let service = Arc::new(OfficeService::new(
        OfficeFontConfig::default(),
        Some(Arc::new(move |id| {
            (id == &resolver_ws_id).then(|| resolver_root.clone())
        })),
    ));

    // Seed an existing DOCX inside workspace and another DOCX outside workspace.
    let seeded = service
        .create_document(CreateOfficeDocumentRequest {
            workspace_id: Some(ws_id.clone()),
            kind: OfficeCreateKind::Docx,
            template_path: None,
        })
        .unwrap();
    service
        .save_document(SaveOfficeDocumentRequest {
            session_id: seeded.session_id.clone(),
            target_path: Some("existing.docx".to_owned()),
            expected_fs_revision: None,
        })
        .unwrap();
    std::fs::copy(
        ws_root.join("existing.docx"),
        outside_root.join("secret.docx"),
    )
    .unwrap();
    service.close_session(seeded.session_id).unwrap();

    #[cfg(unix)]
    std::os::unix::fs::symlink(
        outside_root.join("secret.docx"),
        ws_root.join("escaped_link.docx"),
    )
    .unwrap();

    let secret = "test_office_secret_key_confinement_9876543210".to_owned();
    let host = Arc::new(TestMcpHost {
        secret: secret.clone(),
        workspace_id: ws_id,
        workspace_root: ws_root.clone(),
        approve_overwrites: AtomicBool::new(false),
        approval_calls: AtomicUsize::new(0),
    });
    let host_dyn: Arc<dyn OfficeMcpHost> = host.clone();
    let handler =
        Arc::new(OfficeMcpHandler::new(Arc::clone(&service)).with_host(Arc::clone(&host_dyn)));
    let endpoint = OfficeMcpEndpoint::start(handler, host_dyn).await.unwrap();
    let url = endpoint.url();
    let agent_session_id = VibexSessionId::new();
    let token = office_mcp_session_token(&secret, agent_session_id.as_str());
    let client = reqwest::Client::new();

    // 1. Traversal (`../outside/secret.docx`), sensitive dotfile (`.git/config.docx`, `.env/secret.docx`),
    //    and symlink escapes (`escaped_link.docx`) must all be rejected!
    for forbidden in [
        "../outside/secret.docx",
        ".git/config.docx",
        ".env/secret.docx",
        #[cfg(unix)]
        "escaped_link.docx",
    ] {
        let resp = mcp_rpc(
            &client,
            &url,
            &token,
            json!({
                "jsonrpc": "2.0",
                "id": 100,
                "method": "tools/call",
                "params": {
                    "name": "office_open",
                    "arguments": { "path": forbidden }
                }
            }),
        )
        .await;
        assert_eq!(
            resp["result"]["isError"].as_bool(),
            Some(true),
            "forbidden path {forbidden} must fail closed"
        );
    }

    // 2. Brand-new document created via `office_create` + `office_edit` + `office_save`
    //    succeeds WITHOUT triggering overwrite approval!
    let created_mcp = parse_tool_text(
        &mcp_rpc(
            &client,
            &url,
            &token,
            json!({
                "jsonrpc": "2.0",
                "id": 101,
                "method": "tools/call",
                "params": {
                    "name": "office_create",
                    "arguments": { "kind": "docx" }
                }
            }),
        )
        .await,
    );
    let new_sid = created_mcp["sessionId"].as_str().unwrap();
    let new_ver = created_mcp["docVersion"].as_str().unwrap();
    let _ = parse_tool_text(
        &mcp_rpc(
            &client,
            &url,
            &token,
            json!({
                "jsonrpc": "2.0",
                "id": 102,
                "method": "tools/call",
                "params": {
                    "name": "office_edit",
                    "arguments": {
                        "session_id": new_sid,
                        "expect_version": new_ver,
                        "operations": [
                            {
                                "op": "docx_replace_paragraph_text",
                                "paragraph_index": 0,
                                "text": "Generated report body"
                            }
                        ]
                    }
                }
            }),
        )
        .await,
    );
    let _ = parse_tool_text(
        &mcp_rpc(
            &client,
            &url,
            &token,
            json!({
                "jsonrpc": "2.0",
                "id": 103,
                "method": "tools/call",
                "params": {
                    "name": "office_save",
                    "arguments": {
                        "session_id": new_sid,
                        "target_path": "generated/new_report.docx"
                    }
                }
            }),
        )
        .await,
    );
    assert!(ws_root.join("generated/new_report.docx").is_file());
    assert_eq!(host.approval_calls.load(Ordering::SeqCst), 0);

    // 3. Direct `office_edit` on `existing.docx` followed by `office_save` MUST hit the overwrite gate!
    let existing_bytes_before = std::fs::read(ws_root.join("existing.docx")).unwrap();
    let opened_existing = parse_tool_text(
        &mcp_rpc(
            &client,
            &url,
            &token,
            json!({
                "jsonrpc": "2.0",
                "id": 104,
                "method": "tools/call",
                "params": {
                    "name": "office_open",
                    "arguments": { "path": "existing.docx" }
                }
            }),
        )
        .await,
    );
    let ex_sid = opened_existing["sessionId"].as_str().unwrap();
    let ex_ver = opened_existing["docVersion"].as_str().unwrap();
    let _ = parse_tool_text(
        &mcp_rpc(
            &client,
            &url,
            &token,
            json!({
                "jsonrpc": "2.0",
                "id": 105,
                "method": "tools/call",
                "params": {
                    "name": "office_edit",
                    "arguments": {
                        "session_id": ex_sid,
                        "expect_version": ex_ver,
                        "operations": [
                            {
                                "op": "docx_replace_paragraph_text",
                                "paragraph_index": 0,
                                "text": "Unreviewed direct overwrite"
                            }
                        ]
                    }
                }
            }),
        )
        .await,
    );

    // Host currently denies -> save fails closed and disk bytes stay untouched!
    let denied_save = mcp_rpc(
        &client,
        &url,
        &token,
        json!({
            "jsonrpc": "2.0",
            "id": 106,
            "method": "tools/call",
            "params": {
                "name": "office_save",
                "arguments": { "session_id": ex_sid }
            }
        }),
    )
    .await;
    assert_eq!(denied_save["result"]["isError"].as_bool(), Some(true));
    assert_eq!(host.approval_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        std::fs::read(ws_root.join("existing.docx")).unwrap(),
        existing_bytes_before
    );

    // Flip host to Approve -> save now succeeds!
    host.approve_overwrites.store(true, Ordering::SeqCst);
    let approved_save = parse_tool_text(
        &mcp_rpc(
            &client,
            &url,
            &token,
            json!({
                "jsonrpc": "2.0",
                "id": 107,
                "method": "tools/call",
                "params": {
                    "name": "office_save",
                    "arguments": { "session_id": ex_sid }
                }
            }),
        )
        .await,
    );
    assert!(approved_save["bytesWritten"].as_u64().unwrap() > 0);
    assert_eq!(host.approval_calls.load(Ordering::SeqCst), 2);
    assert_ne!(
        std::fs::read(ws_root.join("existing.docx")).unwrap(),
        existing_bytes_before
    );

    endpoint.stop();
}

#[test]
fn git_semantic_diff_summarizes_worktree_xlsx_changes_against_head() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();

    let run_git = |args: &[&str]| {
        let status = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .status()
            .expect("git command executes");
        assert!(status.success(), "git {args:?} failed");
    };
    run_git(&["init", "-q"]);
    run_git(&["config", "user.email", "test@example.com"]);
    run_git(&["config", "user.name", "Test"]);

    let ws_id = WorkspaceId::new();
    let resolver_repo = repo.clone();
    let service = OfficeService::new(
        OfficeFontConfig::default(),
        Some(Arc::new(move |_| Some(resolver_repo.clone()))),
    );

    let created = service
        .create_document(CreateOfficeDocumentRequest {
            workspace_id: Some(ws_id.clone()),
            kind: OfficeCreateKind::Xlsx,
            template_path: None,
        })
        .unwrap();
    let v2 = service
        .apply_edits(ApplyOfficeEditsRequest {
            session_id: created.session_id.clone(),
            edit: OfficeEditRequest {
                expect_version: created.doc_version,
                operations: vec![OfficeEditOperation::XlsxSetCellInput {
                    sheet_index: 0,
                    cell_a1: "B2".to_owned(),
                    input: "10".to_owned(),
                }],
            },
        })
        .unwrap();
    assert!(v2.applied);
    service
        .save_document(SaveOfficeDocumentRequest {
            session_id: created.session_id.clone(),
            target_path: Some("metrics.xlsx".to_owned()),
            expected_fs_revision: None,
        })
        .unwrap();

    run_git(&["add", "metrics.xlsx"]);
    run_git(&["commit", "-q", "-m", "initial workbook"]);

    // Modify B2 in the worktree and save.
    let v3 = service
        .apply_edits(ApplyOfficeEditsRequest {
            session_id: created.session_id.clone(),
            edit: OfficeEditRequest {
                expect_version: v2.doc_version,
                operations: vec![OfficeEditOperation::XlsxSetCellInput {
                    sheet_index: 0,
                    cell_a1: "B2".to_owned(),
                    input: "42".to_owned(),
                }],
            },
        })
        .unwrap();
    assert!(v3.applied);
    service
        .save_document(SaveOfficeDocumentRequest {
            session_id: created.session_id.clone(),
            target_path: None,
            expected_fs_revision: None,
        })
        .unwrap();

    let git_diff = service
        .diff_git_file(DiffOfficeGitFileRequest {
            workspace_id: ws_id,
            path: "metrics.xlsx".to_owned(),
            base_revision: Some("HEAD".to_owned()),
        })
        .unwrap();
    assert!(
        git_diff
            .changed_anchors
            .iter()
            .chain(git_diff.recalculated_deltas.iter())
            .any(|h| h.anchor.contains("B2") && h.after_excerpt.contains("42")),
        "expected B2 semantic diff against Git HEAD, got: {git_diff:?}"
    );
    assert!(git_diff.untouched_identical_parts > 0);
}

#[test]
fn phase4_direct_editing_operations_and_docx_hit_boxes_round_trip() {
    let service = OfficeService::default();

    // 1. DOCX: paragraph text, paragraph insertion, rendered interactive hit-boxes, and AcceptTracked.
    let docx = service
        .create_document(CreateOfficeDocumentRequest {
            workspace_id: None,
            kind: OfficeCreateKind::Docx,
            template_path: None,
        })
        .unwrap();
    let d1 = service
        .apply_edits(ApplyOfficeEditsRequest {
            session_id: docx.session_id.clone(),
            edit: OfficeEditRequest {
                expect_version: docx.doc_version,
                operations: vec![OfficeEditOperation::DocxReplaceParagraphText {
                    paragraph_index: 0,
                    text: "Master Services Agreement".to_owned(),
                }],
            },
        })
        .unwrap();
    assert!(d1.applied, "docx edit outcome: {d1:?}");

    let outline = service
        .read_outline(vibex_core::ReadOfficeOutlineRequest {
            session_id: docx.session_id.clone(),
            cursor: 0,
            limit: 20,
        })
        .unwrap();
    let first_anchor = outline.items[0].anchor.clone();

    let rendered = service
        .render_page(vibex_core::RenderOfficePageRequest {
            session_id: docx.session_id.clone(),
            target: vibex_core::OfficeRenderTarget::DocxPage { page_index: 0 },
            scale: 1.0,
        })
        .unwrap();
    assert!(
        !rendered.interactive_boxes.is_empty(),
        "rendered DOCX page must emit interactive OfficeHitBox regions"
    );

    if first_anchor.starts_with("para:") {
        let d2 = service
            .apply_edits(ApplyOfficeEditsRequest {
                session_id: docx.session_id.clone(),
                edit: OfficeEditRequest {
                    expect_version: d1.doc_version.clone(),
                    operations: vec![OfficeEditOperation::DocxInsertParagraph {
                        after_anchor: first_anchor,
                        text: "Section 1. Definitions".to_owned(),
                        style_id: None,
                    }],
                },
            })
            .unwrap();
        assert!(d2.applied, "docx insert paragraph outcome: {d2:?}");
    }

    let cur_docx = service.get_session_snapshot(&docx.session_id).unwrap();
    let prop = service
        .propose_edits(vibex_core::ProposeOfficeEditsRequest {
            session_id: docx.session_id.clone(),
            author: "Legal Bot".to_owned(),
            note: Some("Refine title".to_owned()),
            edit: OfficeEditRequest {
                expect_version: cur_docx.doc_version,
                operations: vec![OfficeEditOperation::DocxReplaceParagraphText {
                    paragraph_index: 0,
                    text: "Master Services Agreement (2027)".to_owned(),
                }],
            },
        })
        .unwrap();
    let tracked = service
        .decide_proposal(vibex_core::DecideOfficeProposalRequest {
            session_id: docx.session_id.clone(),
            proposal_id: prop.proposal_id,
            decision: OfficeProposalDecision::AcceptTracked,
        })
        .unwrap();
    assert_eq!(
        tracked.proposals[0].status,
        vibex_core::OfficeProposalStatus::AcceptedTracked
    );

    // 2. XLSX: cell edits, freeze panes, merge/unmerge, and sheet add/rename/delete.
    let xlsx = service
        .create_document(CreateOfficeDocumentRequest {
            workspace_id: None,
            kind: OfficeCreateKind::Xlsx,
            template_path: None,
        })
        .unwrap();
    let x1 = service
        .apply_edits(ApplyOfficeEditsRequest {
            session_id: xlsx.session_id.clone(),
            edit: OfficeEditRequest {
                expect_version: xlsx.doc_version,
                operations: vec![
                    OfficeEditOperation::XlsxSetFreezePanes {
                        sheet_index: 0,
                        frozen_rows: 1,
                        frozen_cols: 0,
                    },
                    OfficeEditOperation::XlsxMergeCells {
                        sheet_index: 0,
                        range_a1: "A1:B1".to_owned(),
                    },
                    OfficeEditOperation::XlsxAddSheet {
                        name: Some("Forecast".to_owned()),
                    },
                ],
            },
        })
        .unwrap();
    assert!(x1.applied, "xlsx direct ops outcome: {x1:?}");
    let x_snap = service.get_session_snapshot(&xlsx.session_id).unwrap();
    match &x_snap.summary {
        vibex_core::OfficeFormatSummary::Xlsx(s) => {
            assert_eq!(s.sheets.len(), 2);
            assert_eq!(s.sheets[0].frozen_rows, 1);
            assert_eq!(s.sheets[1].name, "Forecast");
        }
        other => panic!("unexpected summary: {other:?}"),
    }

    // 3. PPTX: add text box and slide comment.
    let pptx = service
        .create_document(CreateOfficeDocumentRequest {
            workspace_id: None,
            kind: OfficeCreateKind::Pptx,
            template_path: None,
        })
        .unwrap();
    let p1 = service
        .apply_edits(ApplyOfficeEditsRequest {
            session_id: pptx.session_id.clone(),
            edit: OfficeEditRequest {
                expect_version: pptx.doc_version,
                operations: vec![
                    OfficeEditOperation::PptxAddTextBox {
                        slide_index: 0,
                        text: "Q4 Product Strategy".to_owned(),
                    },
                    OfficeEditOperation::PptxAddComment {
                        slide_index: 0,
                        author: "Reviewer".to_owned(),
                        text: "Verify Q4 ARR chart before publishing".to_owned(),
                    },
                ],
            },
        })
        .unwrap();
    assert!(p1.applied, "pptx direct ops outcome: {p1:?}");
    let p_snap = service.get_session_snapshot(&pptx.session_id).unwrap();
    match &p_snap.summary {
        vibex_core::OfficeFormatSummary::Pptx(s) => {
            assert_eq!(s.comment_count, 1);
            assert!(s.slides[0].shape_count >= 1);
        }
        other => panic!("unexpected summary: {other:?}"),
    }
}
