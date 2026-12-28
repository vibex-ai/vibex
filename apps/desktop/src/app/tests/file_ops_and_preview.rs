use super::*;

#[test]
fn agent_file_operation_paths_resolve_inside_the_session_workspace() {
    let workspace_root = "/work/vibex";

    assert_eq!(
        agent_file_operation_preview_path(
            "/work/vibex/docs/specs/runtime/remote-protocol.md",
            Some(workspace_root),
        )
        .as_deref(),
        Some("docs/specs/runtime/remote-protocol.md")
    );
    assert_eq!(
        agent_file_operation_preview_path(
            "file:///work/vibex/apps/desktop/src/app.rs",
            Some(workspace_root),
        )
        .as_deref(),
        Some("apps/desktop/src/app.rs")
    );
    assert_eq!(
        agent_file_operation_preview_path("./crates/core/src/timeline.rs", Some(workspace_root))
            .as_deref(),
        Some("crates/core/src/timeline.rs")
    );
}

#[test]
fn agent_file_operation_paths_reject_workspace_escape() {
    assert_eq!(
        agent_file_operation_preview_path("/work/other/private.txt", Some("/work/vibex")),
        None
    );
    assert_eq!(
        agent_file_operation_preview_path("../../private.txt", Some("/work/vibex")),
        None
    );
    assert_eq!(
        agent_file_operation_preview_path("https://example.com/file.rs", Some("/work/vibex")),
        None
    );
}

#[test]
fn agent_file_operation_platform_paths_name_the_local_file() {
    // A local file outside the workspace still yields an absolute platform
    // path, which is what a Markdown link uses to open it.
    assert_eq!(
        agent_file_operation_platform_path("/work/other/private.txt"),
        Some(std::path::PathBuf::from("/work/other/private.txt"))
    );
    assert_eq!(
        agent_file_operation_platform_path("file:///work/other/private.txt"),
        Some(std::path::PathBuf::from("/work/other/private.txt"))
    );
    // A relative destination stays relative; the workspace resolver owns it.
    assert_eq!(
        agent_file_operation_platform_path("crates/core/src/timeline.rs"),
        Some(std::path::PathBuf::from("crates/core/src/timeline.rs"))
    );
    // A non-file scheme names no local file.
    assert_eq!(
        agent_file_operation_platform_path("https://example.com/file.rs"),
        None
    );
}

#[test]
fn agent_turn_preview_markdown_does_not_parse_past_its_source_budget() {
    let source = format!(
        "[early](src/early.rs){}[late](src/late.rs)",
        "x".repeat(AGENT_TURN_PREVIEW_MARKDOWN_MAX_BYTES)
    );
    let paths = agent_markdown_summary(&source).1;

    assert_eq!(paths, ["src/early.rs"]);
    assert!(!paths.iter().any(|path| path == "src/late.rs"));
}

#[test]
fn agent_file_diff_preview_keeps_context_and_bounds_large_changes() {
    let preview = agent_file_diff_preview(Some("same\nold\ntail"), Some("same\nnew\ntail"));
    assert_eq!(preview.removed_lines, 1);
    assert_eq!(preview.added_lines, 1);
    assert_eq!(
        preview
            .lines
            .iter()
            .map(|line| (line.kind, line.text.as_str()))
            .collect::<Vec<_>>(),
        [
            (AgentFileDiffLineKind::Context, "same"),
            (AgentFileDiffLineKind::Delete, "old"),
            (AgentFileDiffLineKind::Add, "new"),
            (AgentFileDiffLineKind::Context, "tail"),
        ]
    );

    let old = (0..400)
        .map(|index| format!("old-{index}"))
        .collect::<Vec<_>>()
        .join("\n");
    let new = (0..400)
        .map(|index| format!("new-{index}"))
        .collect::<Vec<_>>()
        .join("\n");
    let bounded = agent_file_diff_preview(Some(&old), Some(&new));
    assert_eq!(bounded.omitted_lines, 640);
    assert_eq!(
        bounded
            .lines
            .iter()
            .filter(|line| line.kind == AgentFileDiffLineKind::Omitted)
            .count(),
        1
    );
    assert_eq!(bounded.lines.len(), AGENT_FILE_DIFF_MAX_PREVIEW_LINES + 1);
}

#[test]
fn agent_file_diff_preview_counts_distant_edits_independently() {
    let old_lines = (0..220)
        .map(|index| format!("line-{index}"))
        .collect::<Vec<_>>();
    let mut new_lines = old_lines.clone();
    new_lines[12] = "edited-near-start".into();
    new_lines[207] = "edited-near-end".into();

    let preview = agent_file_diff_preview(Some(&old_lines.join("\n")), Some(&new_lines.join("\n")));

    assert_eq!(preview.removed_lines, 2);
    assert_eq!(preview.added_lines, 2);
    assert_eq!(
        preview
            .lines
            .iter()
            .filter(|line| line.kind == AgentFileDiffLineKind::Delete)
            .count(),
        2
    );
    assert_eq!(
        preview
            .lines
            .iter()
            .filter(|line| line.kind == AgentFileDiffLineKind::Add)
            .count(),
        2
    );
    assert!(preview.lines.iter().any(|line| {
        line.kind == AgentFileDiffLineKind::Omitted && line.text.contains("unchanged lines omitted")
    }));
}

#[test]
fn agent_file_diff_preview_renders_patch_only_timeline_records() {
    let old_text = (0..220)
        .map(|index| format!("line-{index}"))
        .collect::<Vec<_>>()
        .join("\n");
    let new_text = old_text.replace("line-110", "line-110-edited");
    let mut operation = FileOperationPayload {
        operation: FileOperationKind::Edit,
        path: "src/lib.rs".into(),
        summary: "Edit".into(),
        old_text: Some(old_text),
        new_text: Some(new_text),
        patch: None,
        raw_extension: None,
    };
    operation.patch = operation.generated_patch();
    operation.old_text = None;
    operation.new_text = None;

    assert!(file_operation_has_diff(&operation));
    let preview = agent_file_operation_diff_preview(&operation);
    assert_eq!(preview.removed_lines, 1);
    assert_eq!(preview.added_lines, 1);
    assert!(
        preview
            .lines
            .iter()
            .any(|line| { line.kind == AgentFileDiffLineKind::Delete && line.text == "line-110" })
    );
    assert!(
        preview.lines.iter().any(|line| {
            line.kind == AgentFileDiffLineKind::Add && line.text == "line-110-edited"
        })
    );
}

#[gpui::test]
fn agent_file_diff_preview_scrolls_without_moving_parent(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let scroll = gpui::ScrollHandle::new();
    let observed_scroll = scroll.clone();
    let parent_scroll = gpui::ScrollHandle::new();
    let observed_parent_scroll = parent_scroll.clone();
    let (_, cx) = cx.add_window_view(|_, _| AgentFileDiffScrollProbe {
        scroll,
        parent_scroll,
    });

    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    assert!(observed_parent_scroll.max_offset().y > px(0.0));
    let initial_y = cx
        .debug_bounds("agent-file-diff-last-row")
        .expect("last diff row should be laid out")
        .origin
        .y;

    cx.simulate_event(ScrollEvent {
        position: point(px(20.0), px(20.0)),
        delta: ScrollDelta::Pixels(point(px(0.0), px(-120.0))),
        modifiers: Default::default(),
        touch_phase: gpui::TouchPhase::Moved,
        ..Default::default()
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });

    let scrolled_y = cx
        .debug_bounds("agent-file-diff-last-row")
        .expect("last diff row should remain laid out")
        .origin
        .y;
    assert!(
        scrolled_y < initial_y,
        "initial: {initial_y:?}, scrolled: {scrolled_y:?}"
    );
    assert!(observed_scroll.offset().y < px(0.0));
    assert_eq!(observed_parent_scroll.offset().y, px(0.0));

    cx.simulate_event(ScrollEvent {
        position: point(px(20.0), px(20.0)),
        delta: ScrollDelta::Pixels(point(px(-120.0), px(0.0))),
        modifiers: Default::default(),
        touch_phase: gpui::TouchPhase::Moved,
        ..Default::default()
    });
    cx.run_until_parked();
    assert!(observed_scroll.offset().x < px(0.0));
}

#[test]
fn agent_file_diff_preview_is_empty_when_text_is_unchanged() {
    let preview = agent_file_diff_preview(Some("same\ntext"), Some("same\ntext"));

    assert!(preview.lines.is_empty());
    assert_eq!(preview.added_lines, 0);
    assert_eq!(preview.removed_lines, 0);
    assert_eq!(preview.omitted_lines, 0);
}

#[test]
fn agent_file_diff_preview_truncates_oversized_lines() {
    let source = "x".repeat(AGENT_FILE_DIFF_MAX_LINE_BYTES + 1);
    let preview = agent_file_diff_preview(None, Some(&source));
    let line = preview.lines.first().expect("added diff line");

    assert_eq!(line.kind, AgentFileDiffLineKind::Add);
    assert!(line.text.ends_with("...(truncated)"));
    assert_eq!(
        line.text.len(),
        AGENT_FILE_DIFF_MAX_LINE_BYTES + "...(truncated)".len()
    );
}

#[test]
fn agent_file_diff_virtual_window_bounds_mounted_rows_with_hysteresis() {
    assert_eq!(agent_file_diff_virtual_window(20, px(0.0)), 0..20);
    assert!(!agent_file_diff_virtual_window_needs_update(
        20,
        &(0..20),
        px(-160.0)
    ));

    let total = 161;
    let top_window = agent_file_diff_virtual_window(total, px(0.0));
    assert_eq!(top_window.start, 0);
    assert!(top_window.len() <= 32, "top window: {top_window:?}");
    assert!(!agent_file_diff_virtual_window_needs_update(
        total,
        &top_window,
        px(0.0)
    ));
    assert!(!agent_file_diff_virtual_window_needs_update(
        total,
        &top_window,
        px(-60.0)
    ));
    assert!(agent_file_diff_virtual_window_needs_update(
        total,
        &top_window,
        px(-260.0)
    ));

    let mid_window = agent_file_diff_virtual_window(total, px(-800.0));
    assert!(mid_window.start > 20 && mid_window.end < total);
    assert!(mid_window.len() <= 32, "mid window: {mid_window:?}");
    assert!(!agent_file_diff_virtual_window_needs_update(
        total,
        &mid_window,
        px(-800.0)
    ));
    assert!(!agent_file_diff_virtual_window_needs_update(
        total,
        &mid_window,
        px(-840.0)
    ));

    let bottom_window = agent_file_diff_virtual_window(total, px(-3_200.0));
    assert_eq!(bottom_window.end, total);
    assert!(
        bottom_window.len() <= 32,
        "bottom window: {bottom_window:?}"
    );
}

#[test]
fn file_operation_diff_pipeline_avoids_per_frame_payload_clones_and_spurious_shell_notifies() {
    let source = crate::app::app_source();
    let entry = source
        .split_once("    fn render_file_operation_entry(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_agent_file_diff_preview("))
        .map(|(body, _)| body)
        .expect("render_file_operation_entry should remain inspectable");
    assert!(entry.contains("agent_file_diff_preview_cached_for_row"));
    assert!(
        !entry.contains("operation.clone()"),
        "file operation rendering must not deep-clone old_text/new_text payloads per frame"
    );

    let settled = source
        .split_once("    fn try_render_settled_timeline_turn_cached(")
        .and_then(|(_, tail)| tail.split_once("\n    fn timeline_turn_has_pending_markdown_parse("))
        .map(|(body, _)| body)
        .expect("try_render_settled_timeline_turn_cached should remain inspectable");
    assert!(settled.contains("timeline_turn_uses_windowed_process_rows(turn)"));
    assert!(settled.contains("|| (process_expanded\n            && turn.process_rows.iter().any("));

    let signals = source
        .split_once("RuntimeUiSignal::SidebarInvalidated => {")
        .and_then(|(_, tail)| tail.split_once("RuntimeUiSignal::GitInvalidated => {"))
        .map(|(body, _)| body)
        .expect("SidebarInvalidated arm should remain inspectable");
    assert!(
        !signals.contains("RuntimeUiRepaint::shell()"),
        "SidebarInvalidated only schedules a coalesced async overview read and must not force synchronous shell rebuilds"
    );
}

#[gpui::test]
fn multi_file_edit_turn_windows_tall_diff_cards_and_updates_turn_signatures_on_row_toggle(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_component::init);
    let operations = (0..10)
        .map(|index| FileOperationPayload {
            operation: FileOperationKind::Edit,
            path: format!("src/module_{index}.rs"),
            summary: format!("Edit module_{index}.rs"),
            old_text: Some(format!("fn v{index}() {{ 1 }}\n")),
            new_text: Some(format!("fn v{index}() {{ 2 }}\n")),
            patch: None,
            raw_extension: None,
        })
        .collect::<Vec<_>>();
    let (_items, turn) = completed_turn_with_file_operations(operations);

    let (workbench, cx) = cx.add_window_view(|window, cx| {
        VibexWorkbench::with_initial_state(None, DesktopUiStateV1::default(), None, window, cx)
    });
    let file_rows = turn
        .process_rows
        .iter()
        .filter(|row| row.kind == TimelineRowKind::FileOperation)
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(file_rows.len(), 10);

    workbench.update(cx, |this, _| {
        for row in &file_rows {
            assert!(
                !this.timeline_group_row_expanded(row),
                "file edit {} should start collapsed as a single-line activity row",
                row.id
            );
        }

        let layout_collapsed = this.timeline_turn_layout_signature(&turn, Some(true));
        let estimate_collapsed = this.timeline_turn_estimate_signature(&turn, Some(true));
        let height_exceeds_small_budget = {
            let units = [
                TimelineProcessUnit {
                    rows: 0..1,
                    id: "u1".into(),
                    revision: 1,
                    streaming: false,
                    estimated_height: 360.0,
                    kind: TimelineProcessUnitKind::Row,
                },
                TimelineProcessUnit {
                    rows: 1..2,
                    id: "u2".into(),
                    revision: 2,
                    streaming: false,
                    estimated_height: 380.0,
                    kind: TimelineProcessUnitKind::Row,
                },
            ];
            this.timeline_process_units_exceed_flow_budget(&units)
        };
        assert!(
            height_exceeds_small_budget,
            "2 tall expanded diff cards (>720px) must activate TimelineProcessRun windowing"
        );

        // Expanding an individual file diff row invalidates the turn layout and height signatures.
        this.set_timeline_disclosure(file_rows[0].id.clone(), Some(&turn.id), true);
        assert!(this.timeline_group_row_expanded(&file_rows[0]));
        assert!(!this.timeline_group_row_expanded(&file_rows[1]));
        assert_ne!(
            layout_collapsed,
            this.timeline_turn_layout_signature(&turn, Some(true))
        );
        assert_ne!(
            estimate_collapsed,
            this.timeline_turn_estimate_signature(&turn, Some(true))
        );
    });
}

#[test]
fn generated_image_preview_accepts_http_and_workspace_local_sources_only() {
    assert!(matches!(
        generated_image_preview_source("https://example.com/result.png", Some("/workspace")),
        Some(GeneratedImagePreviewSource::Remote(_))
    ));
    assert!(matches!(
        generated_image_preview_source("artifacts/result.png", Some("/workspace")),
        Some(GeneratedImagePreviewSource::Local(path))
            if path.as_ref() == std::path::Path::new("/workspace/artifacts/result.png")
    ));
    assert!(generated_image_preview_source("../secret.png", Some("/workspace")).is_none());
    assert!(generated_image_preview_source("/outside/result.png", Some("/workspace")).is_none());
    assert!(generated_image_preview_source("asset:private", Some("/workspace")).is_none());
}

#[test]
fn closing_the_palette_keeps_the_full_text_index_warm() {
    let source = crate::app::app_source();
    let close = source
        .split_once("    fn close_command_palette(")
        .and_then(|(_, tail)| tail.split_once("\n    fn clear_session_search_highlight("))
        .map(|(body, _)| body)
        .expect("palette close handler should remain inspectable");

    assert!(close.contains("self.session_search_generation"));
    assert!(close.contains("self.session_search_index_task = None;"));
    // Building the index reads every session's full timeline — tens of
    // seconds of CPU for a large history — so closing the palette releases
    // the in-flight work but not the documents.
    assert!(!close.contains("self.session_search_index.clear();"));
    assert!(close.contains("self.session_search_scan_task = None;"));
    // An action confirmed from the palette may have opened a dialog that now
    // owns focus.
    assert!(close.contains("window.has_active_dialog(cx)"));
}

#[test]
fn reopening_the_palette_refreshes_only_changed_sessions() {
    let source = crate::app::app_source();
    let refresh = source
        .split_once("    fn refresh_session_search_index(")
        .and_then(|(_, tail)| tail.split_once("\n    fn session_search_scan_sessions("))
        .map(|(body, _)| body)
        .expect("session search index refresh should remain inspectable");

    assert!(refresh.contains("entry.session_updated_at_ms != session.updated_at_ms"));
    assert!(refresh.contains("if stale_sessions.is_empty()"));
    // A changed session resumes from its last indexed turn.
    assert!(refresh.contains("index_session_search_documents("));
    assert!(refresh.contains(".resume_from_sequence"));
    // The index build must not hold one of the shared Tokio workers while
    // it projects a session into documents, and it reads bounded pages.
    let index = source
        .split_once("async fn index_session_search_documents(")
        .and_then(|(_, tail)| tail.split_once("\n/// The newest window of one session"))
        .map(|(body, _)| body)
        .expect("session indexing should remain inspectable");
    assert!(index.contains("tokio::task::spawn_blocking"));
    let fetch = source
        .split_once("async fn fetch_session_search_timeline(")
        .and_then(|(_, tail)| tail.split_once("\n/// Indexes one session"))
        .map(|(body, _)| body)
        .expect("session search reads should remain inspectable");
    assert!(fetch.contains("max_bytes: Some(SESSION_SEARCH_INDEX_PAGE_MAX_BYTES)"));
}

/// Opening the palette to run a command reads no history; the first query
/// is what brings the index up to date.
#[test]
fn the_session_search_index_is_built_on_the_first_query_not_on_open() {
    let source = crate::app::app_source();
    let open = source
        .split_once("    fn open_command_palette(")
        .and_then(|(_, tail)| tail.split_once("\n    fn close_command_palette("))
        .map(|(body, _)| body)
        .expect("palette open handler should remain inspectable");
    assert!(!open.contains("self.refresh_session_search_index(cx);"));
    let query = source
        .split_once("    fn on_command_palette_query_changed(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Confirms the palette's highlighted row"))
        .map(|(body, _)| body)
        .expect("palette query handler should remain inspectable");
    assert!(query.contains("if self.session_search_index_task.is_none()"));
    assert!(query.contains("self.refresh_session_search_index(cx);"));
}

#[test]
fn command_palette_agent_candidates_cover_the_supported_catalog() {
    let candidates = command_palette_agent_candidates(&[]);
    let ids = candidates
        .iter()
        .map(|candidate| candidate.agent_id.as_str())
        .collect::<Vec<_>>();

    assert_eq!(ids.first().copied(), Some("claude"));
    for expected in ["claude", "codex", "opencode", "gemini", "kimi"] {
        assert!(ids.contains(&expected), "{expected} should be searchable");
    }
    // The palette offers the same Agents the Config Center lists, and none
    // of the catalog entries Vibex keeps hidden.
    assert!(
        candidates
            .iter()
            .all(|candidate| vibex_core::is_user_visible_agent(&candidate.agent_id))
    );
    assert!(ids.contains(&"goose"));
    assert!(!ids.contains(&"unlisted-catalog-agent"));
}

#[test]
fn command_palette_agent_labels_prefer_the_live_catalog() {
    let mut codex = AgentSnapshotEntry::from_definition(
        &vibex_core::builtin_agent_definitions()
            .into_iter()
            .find(|definition| definition.id.as_str() == "codex")
            .expect("codex is a builtin Agent"),
        None,
        None,
    );
    codex.label = "Renamed Codex".to_string();
    let candidates = command_palette_agent_candidates(&[codex]);
    let label = |agent_id: &str| {
        candidates
            .iter()
            .find(|candidate| candidate.agent_id.as_str() == agent_id)
            .map(|candidate| candidate.label.as_str())
    };

    // A configured Agent is searchable under the name the user gave it...
    assert_eq!(label("codex"), Some("Renamed Codex"));
    // ...and an Agent with no live row keeps Vibex's own label.
    assert_eq!(label("claude"), Some("Claude Code"));
}

#[test]
fn command_palette_agent_matching_follows_the_typed_name() {
    let candidates = command_palette_agent_candidates(&[]);
    let candidate = |agent_id: &str| {
        candidates
            .iter()
            .find(|candidate| candidate.agent_id.as_str() == agent_id)
            .expect("catalog Agent")
    };

    assert!(command_palette_agent_matches(candidate("codex"), "code"));
    assert!(command_palette_agent_matches(candidate("codex"), "CODEX"));
    assert!(command_palette_agent_matches(
        candidate("opencode"),
        "open code"
    ));
    assert!(command_palette_agent_matches(
        candidate("opencode"),
        "open-code"
    ));
    assert!(command_palette_agent_matches(
        candidate("claude"),
        "claudecode"
    ));
    assert!(!command_palette_agent_matches(candidate("codex"), "gemini"));
    assert!(!command_palette_agent_matches(candidate("codex"), ""));
    // The query has to sit inside the name: a sentence that merely contains
    // a short id is not an Agent match.
    assert!(!command_palette_agent_matches(
        candidate("pi"),
        "pick a file"
    ));
}

#[test]
fn command_palette_offers_the_agent_config_center_shortcut() {
    let source = crate::app::app_source();
    let sections = source
        .split_once("    fn command_palette_sections(")
        .and_then(|(_, tail)| tail.split_once("\n    fn build_global_search_snapshot("))
        .map(|(body, _)| body)
        .expect("command palette sections should remain inspectable");

    assert!(sections.contains("command_palette_agent_candidates(&self.agent_snapshots)"));
    assert!(sections.contains("command_palette_agent_matches(candidate, query)"));
    // Agents lead the groups a non-empty query produces, so a matching
    // Agent is not buried under dozens of session rows.
    let agents = sections
        .find("strings.command_palette_agents")
        .expect("agent group");
    let sessions = sections
        .find("strings.command_palette_sessions")
        .expect("session group");
    assert!(agents < sessions);

    let activate = source
        .split_once("    fn activate_command_palette_agent(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Opens a session result"))
        .map(|(body, _)| body)
        .expect("agent activation should remain inspectable");
    assert!(activate.contains("self.close_command_palette(window, cx);"));
    assert!(activate.contains("self.open_agent_auth_management(candidate.agent_id, cx);"));

    let snapshot = source
        .split_once("    fn build_global_search_snapshot(")
        .and_then(|(_, tail)| tail.split_once("\n    fn ensure_global_search_nsh("))
        .map(|(body, _)| body)
        .expect("global search snapshot builder should remain inspectable");
    assert!(snapshot.contains("GlobalSearchEntry::Agent {"));
    assert!(snapshot.contains("strings.command_palette_agent_config_hint"));
}

#[test]
fn command_palette_renders_the_cached_scan() {
    let source = crate::app::app_source();
    let snapshot = source
        .split_once("    fn build_global_search_snapshot(")
        .and_then(|(_, tail)| tail.split_once("\n    fn ensure_global_search_nsh("))
        .map(|(body, _)| body)
        .expect("global search snapshot builder should remain inspectable");
    let overlay = source
        .split_once("    fn render_command_palette_overlay(")
        .and_then(|(_, tail)| tail.split_once("\n    fn update_docked_panel_animation("))
        .map(|(body, _)| body)
        .expect("command palette overlay should remain inspectable");

    // The scan walks every indexed document, so running it in `render`
    // pinned the workbench at single-digit fps while the palette was open.
    assert!(!overlay.contains("session_search_results(cx)"));
    assert!(!snapshot.contains("session_search_results(cx)"));
    assert!(snapshot.contains("self.command_palette_sections(&query, strings)"));
    assert!(overlay.contains("self.ensure_global_search_nsh(window, cx)"));
    // Borderless tonal floating container hosting the NSH view.
    assert!(!overlay.contains(".border_1()"));
    assert!(!overlay.contains(".border_color("));
    // Legacy GPUI-kit Command implementation must be completely removed.
    assert!(!source.contains(concat!("Command::new(&self.", "command_palette)")));
    assert!(!source.contains(concat!("fn command_palette_", "row(")));
    assert!(!source.contains(concat!("fn skeleton_session_", "search(")));
    assert!(!source.contains(concat!("Command", "State::new(")));
}

#[test]
fn palette_rows_are_addressed_by_the_group_order_they_are_built_in() {
    let source = crate::app::app_source();
    let sections = source
        .split_once("    fn command_palette_sections(")
        .and_then(|(_, tail)| tail.split_once("\n    fn build_global_search_snapshot("))
        .map(|(body, _)| body)
        .expect("palette section builder should remain inspectable");
    let confirm = source
        .split_once("    fn on_command_palette_confirm(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Opens the Config Center"))
        .map(|(body, _)| body)
        .expect("palette confirm handler should remain inspectable");

    // Sessions, then settings, then actions: the order the builder pushes
    // the groups is the order `(section, row)` indexes them by, and the
    // confirm handler has to resolve a row through the same list.
    let sessions = sections
        .find("strings.command_palette_recent")
        .expect("recent sessions group should exist");
    let settings = sections
        .find("strings.command_palette_settings")
        .expect("settings group should exist");
    let actions = sections
        .find("strings.command_palette_actions")
        .expect("quick actions group should exist");
    assert!(sessions < settings && settings < actions);
    assert!(confirm.contains("self.command_palette_sections(&query, strings)"));
    // A row the workbench cannot run yet is disabled rather than silently
    // inert: the enabled flag travels with the entry, not with the render.
    assert!(sections.contains("command_palette_action_enabled(action, self)"));
    assert!(confirm.contains("sections"));
    assert!(confirm.contains(".entries.get(row)"));
    assert!(confirm.contains("command_palette_action(action)"));

    // Every curated action must resolve to a real Action, or the row would
    // render a command that silently does nothing.
    for action in [
        "new_session",
        "open_settings",
        "open_runtime_manager",
        "open_conversation_find",
        "toggle_sidebar",
        "toggle_composer_mode",
        "toggle_preview",
        "toggle_right_rail",
        "navigate_back",
        "navigate_forward",
        "pair_mobile_device",
    ] {
        assert!(
            source.contains(&format!("\"{action}\" => Box::new(")),
            "{action} is offered by the palette but dispatches nothing"
        );
    }
}

#[gpui::test]
fn expanded_reasoning_first_line_stays_horizontal(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let measured = Rc::new(Cell::new((0.0_f32, 0.0_f32)));
    let (_, cx) = cx.add_window_view(|_, _| ReasoningFirstLineProbe {
        first_line_source: Arc::from("这是一段足够长的中文思考内容用来验证首行排版是否保持水平"),
        remaining_source: Some(Arc::from("后续的思考内容保持正常的水平排版。")),
        with_control: false,
        measured: measured.clone(),
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    let (width, height) = measured.get();
    assert!(
        width > 500.0,
        "reasoning row should span the probe width, got {width}"
    );
    assert!(
        height < 120.0,
        "first reasoning line should wrap horizontally instead of stacking one character per line, got height {height}"
    );
}

/// The fold control a long thought carries must not take the body's width.
///
/// The control is `w_full()`, which is right in the vertical column of a
/// message row and wrong beside one: it used to hang off the expanded
/// reasoning row's horizontal root, bid for the whole row, and leave the
/// `flex_1` body column at zero. The body then laid out one character per
/// line — a 4959-byte thought measured 46814px tall — and everything below
/// the row was pushed out of the viewport.
#[gpui::test]
fn an_expanded_reasoning_row_keeps_its_width_beside_the_fold_control(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let measured = Rc::new(Cell::new((0.0_f32, 0.0_f32)));
    let (_, cx) = cx.add_window_view(|_, _| ReasoningFirstLineProbe {
        first_line_source: Arc::from("Now let me plan the implementation of the providers page."),
        remaining_source: Some(Arc::from(
            "The reader asked for the whole thought, so the body draws under the \
             connector instead of behind a fold.",
        )),
        with_control: true,
        measured: measured.clone(),
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    let (width, height) = measured.get();
    assert!(
        width > 500.0,
        "the fold control must not take the body's width: row is {width} wide"
    );
    assert!(
        height < 260.0,
        "the body should wrap into a few lines, not one character per line: row is {height} tall"
    );
}

#[gpui::test]
fn sidebar_session_run_builds_only_the_rows_the_viewport_shows(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    const ROWS: usize = 500;
    let built = Rc::new(RefCell::new(Vec::new()));
    let reserved_height = Rc::new(Cell::new(0.0));
    let scroll = ScrollHandle::new();
    let (_, cx) = cx.add_window_view({
        let built = built.clone();
        let reserved_height = reserved_height.clone();
        let scroll = scroll.clone();
        move |_, _| SidebarSessionRunProbe {
            rows: ROWS,
            windowed: true,
            built,
            reserved_height,
            scroll,
        }
    });
    cx.run_until_parked();
    // One frame with a forced repaint, so the probe reports exactly the rows
    // a single render builds.
    built.borrow_mut().clear();
    cx.update(|window, cx| {
        window.refresh();
        let _ = window.draw(cx);
    });

    // The run reserves the height every row would have taken in the flow,
    // so the scrollbar still spans the whole folder.
    let expected = sidebar_session_run_flow_height(ROWS);
    assert!(
        (reserved_height.get() - expected).abs() < 0.5,
        "a windowed run must keep its rows' flow height: {} vs {expected}",
        reserved_height.get()
    );

    let built_at_top = built.borrow().clone();
    assert!(
        built_at_top.len() < 60,
        "a 500-row folder should build a viewport's worth of rows, built {}",
        built_at_top.len()
    );
    assert_eq!(
        built_at_top.first(),
        Some(&0),
        "the first row is visible at the top of the folder"
    );
    assert!(
        built_at_top.windows(2).all(|pair| pair[1] == pair[0] + 1),
        "the window is one contiguous band: {built_at_top:?}"
    );

    // Scrolling moves the window instead of growing it.
    scroll.set_offset(point(px(0.0), px(-10_000.0)));
    built.borrow_mut().clear();
    cx.update(|window, cx| {
        window.refresh();
        let _ = window.draw(cx);
    });
    let built_scrolled = built.borrow().clone();
    let first = *built_scrolled
        .first()
        .expect("the scrolled window builds rows");
    assert!(
        first > 200,
        "scrolling past 10,000px should skip the rows above it, first was {first}"
    );
    assert!(
        built_scrolled.len() < 60,
        "the scrolled window stays bounded, built {}",
        built_scrolled.len()
    );
}

#[gpui::test]
fn sidebar_session_run_lays_short_bands_out_in_flow(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    const ROWS: usize = SIDEBAR_SESSION_RUN_FLOW_LIMIT;
    let built = Rc::new(RefCell::new(Vec::new()));
    let reserved_height = Rc::new(Cell::new(0.0));
    let scroll = ScrollHandle::new();
    let (_, cx) = cx.add_window_view({
        let built = built.clone();
        let reserved_height = reserved_height.clone();
        let scroll = scroll.clone();
        move |_, _| SidebarSessionRunProbe {
            rows: ROWS,
            windowed: false,
            built,
            reserved_height,
            scroll,
        }
    });
    cx.run_until_parked();
    built.borrow_mut().clear();
    cx.update(|window, cx| {
        window.refresh();
        let _ = window.draw(cx);
    });
    assert_eq!(
        built.borrow().as_slice(),
        (0..ROWS).collect::<Vec<_>>(),
        "a short band keeps every row in the flow"
    );
    let expected = sidebar_session_run_flow_height(ROWS);
    assert!(
        (reserved_height.get() - expected).abs() < 0.5,
        "flow and windowed runs must reserve the same height: {} vs {expected}",
        reserved_height.get()
    );
}

#[test]
fn a_streaming_process_unit_never_shrinks_between_parses() {
    // A streaming unit's revision advances with every chunk and incomplete
    // Markdown transiently lays out shorter between parses. Following
    // either makes the run — and with it the whole timeline — bounce while
    // a turn streams, so the measured extent only ever grows.
    let box_800 = measured_process_unit(240.0, 800.0);
    assert_eq!(
        stable_process_unit_height(Some(box_800), 120.0, true, Some(800.0)),
        240.0,
        "a streaming unit keeps the larger extent"
    );
    assert_eq!(
        stable_process_unit_height(
            Some(measured_process_unit(120.0, 800.0)),
            240.0,
            true,
            Some(800.0)
        ),
        240.0,
        "a streaming unit still grows"
    );
    assert_eq!(
        stable_process_unit_height(Some(box_800), 120.0, false, Some(800.0)),
        120.0,
        "a settled unit accepts a real shrink"
    );
    assert_eq!(
        stable_process_unit_height(None, 120.0, true, Some(800.0)),
        120.0,
        "the first measurement is always taken"
    );
    // Sub-pixel noise is not a change at all.
    assert_eq!(
        stable_process_unit_height(Some(box_800), 240.4, true, Some(800.0)),
        240.0
    );
    assert_eq!(
        stable_process_unit_height(Some(box_800), 240.4, false, Some(800.0)),
        240.0
    );
}

#[test]
fn a_layout_width_change_releases_a_held_process_unit_height() {
    // Squeezing the timeline wraps the unit into more lines, so it measures
    // taller. Coming back to the wider pane it measures shorter again, and
    // that shorter height has to be taken: holding it — the bug — left the
    // run reserving the narrow wrapping as blank height under every unit it
    // had touched, which grew with each squeeze and never healed.
    let squeezed = measured_process_unit(240.0, 420.0);
    assert_eq!(
        stable_process_unit_height(Some(squeezed), 120.0, true, Some(880.0)),
        120.0,
        "a measurement from another content box is a reflow, not a transient dip"
    );
    let settled = settle_timeline_process_unit_height(Some(squeezed), 7, 120.0, true, Some(880.0));
    assert_eq!(settled.height, 120.0);
    assert_eq!(settled.layout_width, Some(880.0));

    // Within one box the hold still protects a streaming row, so the
    // reflow rule must not have replaced it.
    let same_box = measured_process_unit(240.0, 880.0);
    assert_eq!(
        stable_process_unit_height(Some(same_box), 120.0, true, Some(880.0)),
        240.0,
        "a transient dip in the same box is still held"
    );

    // A height the run cannot place is still the best answer it has: the
    // stale measurement beats the text-only estimate until the prepaint
    // corrects it.
    assert_eq!(
        cached_timeline_process_unit_height(Some(&squeezed), 7, false),
        Some(240.0)
    );
    // Only a unit whose content is gone falls back.
    assert_eq!(
        cached_timeline_process_unit_height(Some(&squeezed), 8, false),
        None
    );
    assert_eq!(
        cached_timeline_process_unit_height(Some(&squeezed), 8, true),
        Some(240.0),
        "a streaming unit's revision advances with every chunk"
    );

    // An unknown box cannot prove a measurement stale, so the hold stays.
    assert!(same_timeline_layout_width(None, Some(800.0)));
    assert!(same_timeline_layout_width(Some(800.0), None));
    assert!(same_timeline_layout_width(Some(800.0), Some(800.4)));
    assert!(!same_timeline_layout_width(Some(420.0), Some(880.0)));
}

#[test]
fn the_timeline_estimator_wraps_against_the_pane_it_paints_into() {
    // The first-layout estimate has to follow the content box: a fixed
    // column count sized every row of a narrow pane against a wide one's
    // wrapping (and the reverse), which the width change then turned into
    // clipped rows and slack.
    assert_eq!(estimated_chars_per_line(420.0), 60);
    assert_eq!(estimated_chars_per_line(880.0), 125);
    assert!(estimated_chars_per_line(420.0) < estimated_chars_per_line(880.0));
    // Degenerate boxes fall back to the floor instead of dividing by zero.
    assert_eq!(
        estimated_chars_per_line(0.0),
        TIMELINE_ESTIMATED_CHARS_PER_LINE_MIN
    );
    assert_eq!(
        estimated_chars_per_line(f32::NAN),
        TIMELINE_ESTIMATED_CHARS_PER_LINE_MIN
    );
    assert_eq!(
        estimated_chars_per_line(20.0),
        TIMELINE_ESTIMATED_CHARS_PER_LINE_MIN
    );
    assert_eq!(
        estimated_chars_per_line(100_000.0),
        TIMELINE_ESTIMATED_CHARS_PER_LINE_MAX
    );

    // The body estimate is what the row heights are built from, so it has
    // to move with the box too.
    let body = "The pagination work has landed five commits while its gates run.";
    assert!(
        estimated_markdown_body_height(body, estimated_chars_per_line(420.0))
            > estimated_markdown_body_height(body, estimated_chars_per_line(880.0)),
        "a narrower box wraps the same body into more lines"
    );
}

/// Every estimator path reads the pane, so a row that has never reported an
/// intrinsic height is still sized against the box it is about to be laid
/// out in.
#[test]
fn timeline_estimates_read_the_content_box_they_will_paint_into() {
    let source = crate::app::app_source();
    let content_width = source
        .split_once("    fn estimated_timeline_content_width(")
        .and_then(|(_, tail)| tail.split_once("\n    // Height estimation provides"))
        .map(|(body, _)| body)
        .expect("the estimator's content box should remain inspectable");
    assert!(content_width.contains("self.timeline_layout_width"));
    assert!(content_width.contains("timeline_content_width("));
    assert!(content_width.contains("self.session_content_insets().horizontal"));
    assert!(content_width.contains("session_content_max_width("));

    let row = source
        .split_once("    fn estimated_timeline_row_height_projected(")
        .and_then(|(_, tail)| tail.split_once("\n            TimelineRowKind::Command"))
        .map(|(body, _)| body)
        .expect("the row estimator should remain inspectable");
    assert!(row.contains("let chars_per_line = self.estimated_timeline_chars_per_line();"));
    assert!(row.contains("bubble_chars_per_line"));
    assert!(row.contains("detail_chars_per_line"));
    assert!(
        !row.contains("estimated_markdown_body_height(&row.body, 72)")
            && !row.contains("estimated_wrapped_lines(&row.body, 72)"),
        "the row body estimate must follow the content box, not a fixed column count"
    );

    let turn = source
        .split_once("    fn estimated_timeline_turn_height_projected(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_inline_user_message_editor("))
        .map(|(body, _)| body)
        .expect("the turn estimator should remain inspectable");
    assert!(turn.contains("let chars_per_line = self.estimated_timeline_chars_per_line();"));
    assert!(!turn.contains("estimated_markdown_body_height(body, 72)"));

    // The memoized estimate keys on the box it was computed for.
    let signature = source
        .split_once("    fn timeline_turn_estimate_signature(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Parks a turn height prepaint observed"))
        .map(|(body, _)| body)
        .expect("the estimate signature should remain inspectable");
    assert!(signature.contains("self.estimated_timeline_chars_per_line().hash(&mut hasher);"));
}

/// A pane resize is a reflow, not an invalidation.
///
/// The docked editor panel tweens its width over ~200ms and a resize seam
/// moves it every frame, so the timeline sees a new width on every frame of
/// the gesture. Rebuilding the row table from the estimator there — and
/// dropping the heights prepaint had just parked for the box being painted —
/// painted the whole gesture from estimates: rows were sized against a
/// wrapping they no longer had, the extent jumped as estimates replaced
/// measurements, and the table snapped once the width settled.
#[test]
fn a_pane_resize_keeps_the_measured_row_extents() {
    let source = crate::app::app_source();

    let sync = source
        .split_once("    fn sync_timeline_layout_width(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Re-points the timeline's row table"))
        .map(|(body, _)| body)
        .expect("the pane width sync should remain inspectable");
    assert!(sync.contains("self.retarget_timeline_layout_width();"));
    assert!(
        !sync.contains("invalidate_timeline_layout_measurements"),
        "a resize must not drop every measured height"
    );

    let retarget = source
        .split_once("    fn retarget_timeline_layout_width(")
        .and_then(|(_, tail)| tail.split_once("\n    fn streaming_timeline_row_state("))
        .map(|(body, _)| body)
        .expect("the width retarget should remain inspectable");
    assert!(
        !retarget.contains("timeline_measured_turn_heights.clear()"),
        "the measurements stay as the seed the next prepaint corrects"
    );
    assert!(
        !retarget.contains("invalidate_deferred_timeline_turn_heights"),
        "the heights parked for the box being painted are not stale"
    );
    assert!(retarget.contains("self.timeline_estimated_turn_heights.clear();"));
    assert!(retarget.contains("self.timeline_turn_layout_signature_cache.clear();"));
    assert!(
        retarget.contains("self.timeline_measured_turn_layout_signatures.clear();"),
        "a smaller measurement across a reflow is not a shrink to hold"
    );
    assert!(retarget.contains("self.timeline_streaming_shrink_candidates.clear();"));
    assert!(retarget.contains("self.rebuild_timeline_sizes();"));
}

/// The run's unit heights are stamped with the content box they were
/// measured in, and the run settles them through the width-aware rule.
#[test]
fn process_unit_heights_are_stamped_with_their_content_box() {
    let source = crate::app::app_source();

    let recorder = source
        .split_once("    fn record_timeline_process_unit_heights(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// The unit holding the find bar's pending reveal")
        })
        .map(|(body, _)| body)
        .expect("the process unit recorder should remain inspectable");
    assert!(recorder.contains("let layout_width = self.timeline_layout_width;"));
    assert!(recorder.contains("settle_timeline_process_unit_height("));
    assert!(!recorder.contains("stable_process_unit_height(current, measured, unit.streaming)"));

    let layout = source
        .split_once("    fn timeline_process_run_layout(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Records what the windowed run measured"))
        .map(|(body, _)| body)
        .expect("the process run layout should remain inspectable");
    assert!(layout.contains("cached_timeline_process_unit_height("));

    // A content-box change that really does invalidate the measurements
    // takes the process units with it: their wrapping follows the same box,
    // so a taller height kept across it is the slack the resize fix removes.
    let invalidation = source
        .split_once("    fn invalidate_timeline_layout_measurements(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Records the width a pane measured"))
        .map(|(body, _)| body)
        .expect("timeline layout invalidation should remain inspectable");
    assert!(invalidation.contains("self.timeline_process_unit_heights.clear();"));
    assert!(invalidation.contains("self.invalidate_deferred_timeline_turn_heights();"));
}

#[test]
fn timeline_process_run_window_covers_only_the_units_the_viewport_shows() {
    // A hundred units of 100px with the response column's 12px gap between
    // them: unit origins step by 112.
    let origins: Vec<Pixels> = (0..100).map(|index| px(index as f32 * 112.0)).collect();
    let total_height = px(99.0 * 112.0 + 100.0);
    let viewport = Bounds {
        origin: point(px(0.0), px(0.0)),
        size: size(px(800.0), px(600.0)),
    };
    let at_top = Bounds {
        origin: point(px(0.0), px(0.0)),
        size: size(px(800.0), total_height),
    };
    let run_overscan = px(TIMELINE_PROCESS_RUN_OVERSCAN_PX);
    let visible =
        timeline_process_visible_units(&origins, total_height, at_top, viewport, run_overscan);
    assert_eq!(visible.start, 0);
    // The band is the viewport plus one overscan on each edge, not the run:
    // 600 + 2 * 640 reaches into the twelfth unit.
    assert!(
        (11..=13).contains(&visible.len()),
        "the band is the viewport plus overscan, got {visible:?}"
    );

    // A run scrolled far up builds the units around the viewport instead of
    // rescanning from zero, and the band stays the same size.
    let scrolled = Bounds {
        origin: point(px(0.0), px(-5_600.0)),
        size: at_top.size,
    };
    let visible =
        timeline_process_visible_units(&origins, total_height, scrolled, viewport, run_overscan);
    assert!(visible.start >= 44 && visible.start <= 46, "{visible:?}");
    // Away from the ends the band is the viewport plus both overscans —
    // 1880px, or eighteen units of 112px — and never the whole run.
    assert!(
        (16..=19).contains(&visible.len()),
        "the scrolled band stays viewport-sized, got {visible:?}"
    );

    // A run entirely below the viewport builds nothing, and so does one
    // scrolled entirely past it.
    let below = Bounds {
        origin: point(px(0.0), px(40_000.0)),
        size: at_top.size,
    };
    assert!(
        timeline_process_visible_units(&origins, total_height, below, viewport, run_overscan)
            .is_empty()
    );
    let above = Bounds {
        origin: point(px(0.0), px(-40_000.0)),
        size: at_top.size,
    };
    assert!(
        timeline_process_visible_units(&origins, total_height, above, viewport, run_overscan)
            .is_empty()
    );
    assert_eq!(
        timeline_process_visible_units(&[], px(0.0), at_top, viewport, run_overscan),
        0..0
    );
}

#[test]
fn sidebar_session_run_window_is_arithmetic_on_a_uniform_stride() {
    let run = SidebarSessionRun {
        row_count: 500,
        windowed: true,
        selected_row: None,
        build_row: Box::new(|_, _, _| Empty.into_any_element()),
    };
    let viewport = Bounds {
        origin: point(px(0.0), px(0.0)),
        size: size(px(320.0), px(600.0)),
    };
    let top = Bounds {
        origin: point(px(0.0), px(0.0)),
        size: size(px(320.0), px(run.flow_height())),
    };
    let visible = run.visible_rows(top, viewport);
    assert_eq!(visible.start, 0);
    assert!(visible.end < 60, "visible rows: {visible:?}");

    // A run scrolled up by one viewport starts at the row covering the
    // first offset the overscan cannot still see, rather than rescanning
    // every row above it. The first row it must still hold is the one
    // under the overscan band, so the expected start follows the band
    // rather than a number written out beside it: an overscan wider than
    // the viewport keeps the first row, and one narrower skips the rows
    // the band already covers.
    let scrolled = Bounds {
        origin: point(px(0.0), px(-600.0)),
        size: top.size,
    };
    let visible = run.visible_rows(scrolled, viewport);
    let band = 600.0 - SIDEBAR_SESSION_RUN_OVERSCAN_PX;
    let expected = (band / SIDEBAR_SESSION_ROW_STRIDE).ceil() as usize;
    assert!(
        visible.start.abs_diff(expected) <= 1,
        "visible rows: {visible:?}, expected to start near {expected}"
    );

    // A run entirely below the viewport builds nothing.
    let below = Bounds {
        origin: point(px(0.0), px(4_000.0)),
        size: top.size,
    };
    assert_eq!(run.visible_rows(below, viewport), 0..0);
}

#[test]
fn sidebar_rows_render_through_one_windowed_run_per_band() {
    let source = crate::app::app_source();
    let project_children = source
        .split_once("    fn render_sidebar_project_children(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_workspace_children("))
        .map(|(body, _)| body)
        .expect("the project children renderer should remain inspectable");
    assert!(
        project_children.contains("push_sidebar_session_run("),
        "project sessions must render through a windowed run"
    );
    assert!(
        !project_children.contains(".find(|session| session.id.as_str() == session_id)"),
        "session rows must resolve by index, not by rescanning the project per row"
    );

    let workspace_children = source
        .split_once("    fn render_sidebar_workspace_children(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_folder("))
        .map(|(body, _)| body)
        .expect("the workspace children renderer should remain inspectable");
    assert!(
        workspace_children.contains("push_sidebar_session_run("),
        "worktree sessions must render through a windowed run"
    );

    let reconcile = source
        .split_once("    fn reconcile_legacy_sidebar_folder_worktree_owners(")
        .and_then(|(_, tail)| tail.split_once("\n    fn ordered_sidebar_session_projects("))
        .map(|(body, _)| body)
        .expect("the legacy folder migration should remain inspectable");
    assert!(
        reconcile.contains("if legacy_folder_ids.is_empty()"),
        "the migration must leave before indexing when no folder is legacy"
    );
    assert!(
        !reconcile.contains("self.workspaces\n                .iter()\n                .find("),
        "the migration must index workspaces instead of rescanning them per session"
    );
}

/// A shift click spans every row between the one the user sees selected and
/// the one it landed on, and it leaves that first row as the anchor the next
/// range starts from.
#[test]
fn a_shift_click_selects_the_whole_range_its_anchor_spans() {
    let rows = ["a", "b", "c", "d"].map(|id| SidebarOrganizationItem::Session(id.to_string()));

    let update = sidebar_move_selection_after_click(
        sidebar_selection_rows(&["a"]),
        &rows[3],
        Some(&rows[0]),
        &rows,
        true,
        false,
        true,
    );
    assert_eq!(update.items, sidebar_selection_rows(&["a", "b", "c", "d"]));
    assert_eq!(update.anchor, Some(rows[0].clone()));

    // The clicked row alone when there is no row to span a range from.
    let update = sidebar_move_selection_after_click(
        BTreeSet::new(),
        &rows[3],
        None,
        &rows,
        true,
        false,
        false,
    );
    assert_eq!(update.items, sidebar_selection_rows(&["d"]));
    assert_eq!(update.anchor, Some(rows[3].clone()));
}

/// A shift range spans the rows the column painted, not the order the
/// organization tree places them in.
///
/// A session band is painted through the reader's session order and split
/// into a pinned and an unpinned run, and a group paints members the
/// placement tree does not order, so the two orders disagree. Reading the
/// placements left the rows that sat between the two ends on screen
/// unselected, which is the interrupted selection the range has to avoid.
#[test]
fn a_shift_range_follows_the_rows_the_column_painted() {
    let project = ProjectId::new();
    let scopes = ["a", "b", "c", "d"]
        .into_iter()
        .map(|id| {
            (
                id.to_string(),
                SidebarRowScope {
                    project_scope: Some(project.as_str().to_string()),
                    project_id: project.clone(),
                },
            )
        })
        .collect::<BTreeMap<_, _>>();
    // Paint order: the band follows the reader's session order, which is not
    // the placement order the organization tree walks.
    let painted = ["d", "a", "c", "b"].map(str::to_string);

    let rows = ["a", "b", "c", "d"].map(|id| SidebarOrganizationItem::Session(id.to_string()));
    let order = sidebar_painted_session_order(&painted, &rows[1], &scopes);
    assert_eq!(
        order,
        painted
            .iter()
            .cloned()
            .map(SidebarOrganizationItem::Session)
            .collect::<Vec<_>>()
    );

    let update = sidebar_move_selection_after_click(
        sidebar_selection_rows(&["d"]),
        &rows[1],
        Some(&rows[0]),
        &order,
        true,
        false,
        true,
    );
    // Between "a" and "b" on screen sits "c", so the range is a, c, b in the
    // order the column drew them — including the row the placement walk
    // would have skipped.
    assert_eq!(update.items, sidebar_selection_rows(&["a", "b", "c"]));

    // A row the pass has not drawn keeps its own selection rather than
    // resolving to an empty range.
    let order = sidebar_painted_session_order(&[], &rows[1], &scopes);
    assert_eq!(order, vec![rows[1].clone()]);

    // The recording is the whole column, so a range must not reach into a
    // project the clicked row does not belong to.
    let other = ProjectId::new();
    let mut scopes = scopes;
    scopes.insert(
        "other".to_string(),
        SidebarRowScope {
            project_scope: Some(other.as_str().to_string()),
            project_id: other,
        },
    );
    let painted = ["a", "other", "b"].map(str::to_string);
    let order = sidebar_painted_session_order(&painted, &rows[1], &scopes);
    assert_eq!(
        order,
        vec![rows[0].clone(), rows[1].clone()],
        "a range never spans two projects"
    );
}

/// A ctrl click toggles one row of the selection the sidebar paints, so the
/// two rows a user sees are the two a batch command acts on, and shift with
/// ctrl adds the range instead of replacing what is selected.
#[test]
fn a_ctrl_click_toggles_the_row_inside_the_painted_selection() {
    let rows = ["a", "b", "c"].map(|id| SidebarOrganizationItem::Session(id.to_string()));

    let update = sidebar_move_selection_after_click(
        sidebar_selection_rows(&["a"]),
        &rows[1],
        Some(&rows[1]),
        &[],
        false,
        true,
        true,
    );
    assert_eq!(update.items, sidebar_selection_rows(&["a", "b"]));
    assert_eq!(update.anchor, Some(rows[1].clone()));

    let update = sidebar_move_selection_after_click(
        sidebar_selection_rows(&["a", "b"]),
        &rows[1],
        Some(&rows[1]),
        &[],
        false,
        true,
        true,
    );
    assert_eq!(update.items, sidebar_selection_rows(&["a"]));

    let update = sidebar_move_selection_after_click(
        sidebar_selection_rows(&["c"]),
        &rows[1],
        Some(&rows[0]),
        &rows,
        true,
        true,
        true,
    );
    assert_eq!(update.items, sidebar_selection_rows(&["a", "b", "c"]));

    // A click with no modifier replaces the selection outright.
    let update = sidebar_move_selection_after_click(
        sidebar_selection_rows(&["a", "b"]),
        &rows[2],
        Some(&rows[2]),
        &rows,
        false,
        false,
        false,
    );
    assert_eq!(update.items, sidebar_selection_rows(&["c"]));
    assert_eq!(update.anchor, Some(rows[2].clone()));
}

/// The clicks that extend the selection read the rows the sidebar paints,
/// not the clicked set alone: the current session's row wears the same wash
/// without being in the set, and a plain click navigates to its row, which
/// drops the anchor that click had just written.
#[test]
fn the_click_handlers_extend_the_painted_selection() {
    let source = crate::app::app_source();
    let update = source
        .split_once("    fn update_sidebar_move_selection(")
        .and_then(|(_, tail)| tail.split_once("\n    fn clear_sidebar_move_selection("))
        .map(|(body, _)| body)
        .expect("the click handler should remain inspectable");
    assert!(update.contains("self.sidebar_current_session_item()"));
    assert!(update.contains("let mut selected = self.sidebar_move_selected_items.clone();"));
    assert!(update.contains(".or_else(|| self.sidebar_current_session_item())"));
    assert!(update.contains("sidebar_move_selection_after_click("));
    // The range follows the rows the column painted, not the placement
    // tree: the two disagree once a band is sorted, pinned, grouped, or
    // virtualized, and a placement range then leaves holes in the
    // selection the reader sees.
    assert!(update.contains("self.sidebar_painted_move_order(&item, &groups, &project_scopes)"));
    assert!(!update.contains("sidebar_move_selection_order(&item, &groups, &project_scopes)"));

    let batch = source
        .split_once("    fn sidebar_batch_selection(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Every session row's move scope"))
        .map(|(body, _)| body)
        .expect("the batch gate should remain inspectable");
    assert!(batch.contains("self.sidebar_row_is_move_selected(primary)"));
    assert!(batch.contains("self.sidebar_selection_index.effective_members.len() < 2"));
    assert!(!batch.contains("sidebar_move_selected_items.len() < 2"));

    assert!(
        source
            .contains("fn sidebar_current_session_item(&self) -> Option<SidebarOrganizationItem>")
    );
}

#[test]
fn project_session_timeline_mounts_smooth_non_interactive_top_fade_veil() {
    let total_height: f32 = AGENT_TIMELINE_TOP_FADE_BANDS
        .iter()
        .map(|(height, _, _)| *height)
        .sum();
    assert_eq!(total_height, 48.0);
    assert_eq!(AGENT_TIMELINE_TOP_FADE_BANDS.first().unwrap().1, 1.0);
    assert_eq!(AGENT_TIMELINE_TOP_FADE_BANDS.last().unwrap().2, 0.0);
    for (height, from_alpha, to_alpha) in AGENT_TIMELINE_TOP_FADE_BANDS {
        assert!(height > 0.0);
        assert_eq!(
            height % 4.0,
            0.0,
            "band heights should align on integer physical pixels across standard DPI scales"
        );
        assert!(from_alpha > to_alpha);
        assert!((0.0..=1.0).contains(&from_alpha));
        assert!((0.0..=1.0).contains(&to_alpha));
    }
    for pair in AGENT_TIMELINE_TOP_FADE_BANDS.windows(2) {
        assert_eq!(
            pair[0].2, pair[1].1,
            "adjacent fade bands must share exact boundary alpha to avoid a visible seam"
        );
    }

    let source = crate::app::app_source();
    let veil = source
        .split_once("fn render_timeline_top_fade_veil(")
        .and_then(|(_, tail)| tail.split_once("\n/// Placeholder turns for a cold session open."))
        .map(|(body, _)| body)
        .expect("timeline top fade helper should remain inspectable");
    assert!(veil.contains(".absolute()"));
    assert!(veil.contains(".top_0()"));
    assert!(veil.contains(".left_0()"));
    assert!(veil.contains(".right_0()"));
    assert!(veil.contains("linear_gradient("));
    assert!(veil.contains("background.opacity(from_alpha)"));
    assert!(veil.contains("background.opacity(to_alpha)"));
    assert!(
        !veil.contains(".occlude()"),
        "the top fade veil is purely visual and must not intercept pointer or wheel events"
    );
    assert!(!veil.contains(".on_mouse_down("));
    assert!(!veil.contains(".on_scroll_wheel("));

    let surface = source
        .split_once("    fn render_timeline_surface(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_agent_workbench_for("))
        .map(|(body, _)| body)
        .expect("timeline surface renderer should remain inspectable");
    assert!(
        surface.contains(".id(\"agent-timeline-context\")\n                        .relative()"),
        "the timeline context container must anchor the absolute top fade veil"
    );
    let list_pos = surface
        .find("gpui::list(")
        .expect("scrolling transcript list should remain inspectable");
    let veil_pos = surface
        .find("render_timeline_top_fade_veil(cx.theme().background)")
        .expect("project session timeline must mount the top fade veil");
    assert!(
        list_pos < veil_pos,
        "the fade veil must paint above scrolled messages"
    );
    let workbench_for = source
        .split_once("    fn render_agent_workbench_for(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_session_pane_rail("))
        .map(|(body, _)| body)
        .expect("agent workbench renderer should remain inspectable");
    let surface_pos = workbench_for
        .find("ensure_timeline_surface_view(")
        .expect("cached timeline surface should remain inspectable");
    let scrollbar_pos = workbench_for
        .find("crate::gpui_ext::pinned_scrollbar_overlay(")
        .expect("vertical scrollbar overlay should remain inspectable");
    assert!(
        surface_pos < scrollbar_pos,
        "the pinned scrollbar overlay must paint above the timeline surface and its fade veil"
    );

    let group_panel = source
        .split_once("    fn render_session_group_workspace(")
        .and_then(|(_, tail)| tail.split_once("\n    fn ensure_session_group_views("))
        .map(|(body, _)| body)
        .expect("group session panel should remain inspectable");
    assert!(
        !group_panel.contains("render_timeline_top_fade_veil("),
        "the top fade veil is scoped to project sessions, not group sessions"
    );
}

#[test]
fn timeline_surface_render_never_mutates_timeline_scroll_or_calls_scroll_by() {
    let source = crate::app::app_source();
    let surface = source
        .split_once("    fn render_timeline_surface(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_agent_workbench_for("))
        .map(|(body, _)| body)
        .expect("timeline surface renderer should remain inspectable");
    for forbidden in [
        "self.flush_deferred_timeline_turn_heights(",
        "self.apply_pending_timeline_row_heights(",
        "self.apply_pending_timeline_scroll(",
        "self.step_timeline_smooth_scroll(",
        "self.timeline_scroll.scroll_by(",
        "self.timeline_scroll.scroll_to(",
        "self.timeline_scroll.scroll_to_end(",
        "self.timeline_scroll.pause_following_tail(",
        "self.timeline_scroll.set_follow_mode(",
    ] {
        assert!(
            !surface.contains(forbidden),
            "TimelineSurfaceView::render() must not call `{forbidden}` inside gpui-fast's try_splice_prepaint"
        );
    }

    let motion_frame = source
        .split_once("    fn should_notify_timeline_motion_frame(")
        .and_then(|(_, tail)| tail.split_once("\n    fn request_timeline_scroll_to_latest("))
        .map(|(body, _)| body)
        .expect("timeline motion frame callback should remain inspectable");
    assert!(
        motion_frame.contains("this.step_timeline_smooth_scroll(cx)"),
        "smooth scroll must advance in window.on_next_frame before window.draw"
    );
    assert!(
        motion_frame.contains("this.flush_timeline_surface_state_outside_draw(cx)"),
        "deferred surface heights/scrolls must flush before window.draw"
    );

    let reveal = source
        .split_once("    fn apply_pending_timeline_reveal(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Prints a frame's scroll move"))
        .map(|(body, _)| body)
        .expect("pending timeline reveal should remain inspectable");
    assert!(
        !reveal.contains(".scroll_by("),
        "apply_pending_timeline_reveal must use Scroll::Jump (`scroll_to`), not continuous `scroll_by`"
    );
}
