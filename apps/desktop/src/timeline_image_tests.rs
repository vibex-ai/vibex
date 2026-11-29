use super::*;
use vibex_core::{
    FileOperationKind, FileOperationPayload, TimelineItem, TimelineItemId, TimelinePayload,
    TimelineRedactionState, TimelineSource, VibexSessionId,
};

fn item(sequence: i64, payload: TimelinePayload) -> TimelineItem {
    TimelineItem {
        id: TimelineItemId::parse(format!("timeline_image-{sequence}")).unwrap(),
        session_id: VibexSessionId::parse("session_image").unwrap(),
        sequence,
        timestamp_ms: sequence,
        source: TimelineSource::Agent,
        kind: payload.kind(),
        correlation_id: None,
        provider_correlation_id: None,
        redaction_state: TimelineRedactionState::None,
        execution_attribution: None,
        payload_depth: vibex_core::TimelinePayloadDepth::Detail,
        payload,
    }
}

fn file(operation: FileOperationKind, path: &str) -> TimelinePayload {
    TimelinePayload::FileOperation(FileOperationPayload {
        operation,
        path: path.into(),
        summary: String::new(),
        old_text: None,
        new_text: None,
        patch: None,
        raw_extension: None,
    })
}

/// The activity a read row shows, projected the way the renderer projects it.
fn activity(operation: FileOperationKind, path: &str) -> timeline_activity::Activity {
    let payload = file(operation, path);
    let row = vibex_desktop_model::timeline_rows(&[item(1, payload.clone())]).remove(0);
    timeline_activity::project(&row, Some(&payload))
}

#[test]
fn a_read_resolves_workspace_and_external_pictures() {
    let workspace = "/work/vibex";
    assert_eq!(
        image_read_path(
            &activity(FileOperationKind::Read, "docs/doc-picker.png"),
            Some(workspace),
        ),
        Some(PathBuf::from("/work/vibex/docs/doc-picker.png"))
    );
    // An absolute path under the root and a `file://` URI name the same file.
    assert_eq!(
        image_read_path(
            &activity(FileOperationKind::Read, "/work/vibex/docs/final.png"),
            Some(workspace),
        ),
        Some(PathBuf::from("/work/vibex/docs/final.png"))
    );
    assert_eq!(
        image_read_path(
            &activity(
                FileOperationKind::Read,
                "file:///work/vibex/docs/final-scan.png"
            ),
            Some(workspace),
        ),
        Some(PathBuf::from("/work/vibex/docs/final-scan.png"))
    );
    // A picture outside the workspace is still the one the Agent looked at, so
    // an absolute path and a `file://` URI are used as written.
    assert_eq!(
        image_read_path(
            &activity(FileOperationKind::Read, "/home/peat/shots/find1.png"),
            Some(workspace),
        ),
        Some(PathBuf::from("/home/peat/shots/find1.png"))
    );
    assert_eq!(
        image_read_path(
            &activity(FileOperationKind::Read, "file:///tmp/vibex-capture.png"),
            Some(workspace),
        ),
        Some(PathBuf::from("/tmp/vibex-capture.png"))
    );
    // An absolute path needs no workspace at all.
    assert_eq!(
        image_read_path(
            &activity(FileOperationKind::Read, "/tmp/vibex-capture.png"),
            None,
        ),
        Some(PathBuf::from("/tmp/vibex-capture.png"))
    );
}

#[test]
fn relative_reads_are_normalised_against_the_workspace() {
    let workspace = Some("/work/vibex");
    // A read that steps out of the workspace means the sibling it names, not
    // the root, so both spellings land on the same file.
    assert_eq!(
        image_read_path(
            &activity(FileOperationKind::Read, "../shots/a.png"),
            workspace
        ),
        Some(PathBuf::from("/work/shots/a.png"))
    );
    assert_eq!(
        image_read_path(
            &activity(FileOperationKind::Read, "./docs/../shots/a.png"),
            workspace,
        ),
        Some(PathBuf::from("/work/vibex/shots/a.png"))
    );
}

#[test]
fn only_image_reads_of_local_files_get_a_thumbnail() {
    let workspace = Some("/work/vibex");
    // A text read keeps its file-type mark.
    assert_eq!(
        image_read_path(&activity(FileOperationKind::Read, "src/lib.rs"), workspace),
        None
    );
    // A non-file scheme names no local picture.
    assert_eq!(
        image_read_path(
            &activity(FileOperationKind::Read, "https://example.com/shot.png"),
            workspace,
        ),
        None
    );
    assert_eq!(
        image_read_path(
            &activity(FileOperationKind::Read, "asset://shots/shot.png"),
            workspace,
        ),
        None
    );
    // An edit or a write is not a read event.
    assert_eq!(
        image_read_path(
            &activity(FileOperationKind::Edit, "docs/pic.png"),
            workspace
        ),
        None
    );
    assert_eq!(
        image_read_path(
            &activity(FileOperationKind::Write, "docs/pic.png"),
            workspace,
        ),
        None
    );
    // A relative path with no workspace has nothing to resolve against.
    assert_eq!(
        image_read_path(&activity(FileOperationKind::Read, "docs/pic.png"), None),
        None
    );
    assert_eq!(
        image_read_path(
            &activity(FileOperationKind::Read, "docs/pic.png"),
            Some("  ")
        ),
        None
    );
    assert_eq!(
        image_read_path(&activity(FileOperationKind::Read, ""), workspace),
        None
    );
}

#[test]
fn failed_image_reads_keep_standard_error_presentation() {
    let payload = file(FileOperationKind::Read, "docs/missing.png");
    let mut row = vibex_desktop_model::timeline_rows(&[item(1, payload.clone())]).remove(0);
    row.failed = true;
    let projected = timeline_activity::project(&row, None);
    assert!(projected.is_failed());
    assert_eq!(image_read_path(&projected, Some("/work/vibex")), None);
    assert_eq!(
        image_read_path_for_payload(&projected, Some(&payload), Some("/work/vibex")),
        None
    );
}

#[test]
fn tool_call_image_reads_resolve_from_input_locations_and_target() {
    let workspace = Some("/work/vibex");

    // Structured `image_path` JSON argument (e.g. view_image tool).
    let image_path_payload = TimelinePayload::ToolCall(vibex_core::ToolCallPayload {
        tool_call_id: "view-image-1".into(),
        tool_name: "view_image".into(),
        status: vibex_core::ToolCallStatus::Completed,
        summary: "Viewed screenshot".into(),
        input_summary: Some(r#"{"image_path":"shots/screen.png"}"#.into()),
        output_summary: None,
        raw_extension: None,
    });
    let row = vibex_desktop_model::timeline_rows(&[item(1, image_path_payload.clone())]).remove(0);
    let projected = timeline_activity::project(&row, Some(&image_path_payload));
    assert_eq!(
        image_read_path_for_payload(&projected, Some(&image_path_payload), workspace),
        Some(PathBuf::from("/work/vibex/shots/screen.png"))
    );

    // ACP location URI fallback when `activity.path()` is empty.
    let location_payload = TimelinePayload::ToolCall(vibex_core::ToolCallPayload {
        tool_call_id: "view-file-1".into(),
        tool_name: "view_file".into(),
        status: vibex_core::ToolCallStatus::Completed,
        summary: "Viewed image".into(),
        input_summary: None,
        output_summary: None,
        raw_extension: Some(vibex_core::AgentEventRawExtension::new(
            Vec::new(),
            None,
            None,
            vec![vibex_core::AgentEventLocation::new("file:///home/peat/chart.webp", None, None).0],
            BTreeMap::new(),
            false,
        )),
    });
    let row = vibex_desktop_model::timeline_rows(&[item(2, location_payload.clone())]).remove(0);
    let projected = timeline_activity::project(&row, Some(&location_payload));
    assert_eq!(
        image_read_path_for_payload(&projected, Some(&location_payload), workspace),
        Some(PathBuf::from("/home/peat/chart.webp"))
    );

    // Summary target prefixed with `"image "`.
    let target_payload = TimelinePayload::ToolCall(vibex_core::ToolCallPayload {
        tool_call_id: "view-image-2".into(),
        tool_name: "view_image".into(),
        status: vibex_core::ToolCallStatus::Completed,
        summary: "image /home/peat/diagram.jpg".into(),
        input_summary: None,
        output_summary: None,
        raw_extension: None,
    });
    let row = vibex_desktop_model::timeline_rows(&[item(3, target_payload.clone())]).remove(0);
    let projected = timeline_activity::project(&row, Some(&target_payload));
    assert_eq!(
        image_read_path_for_payload(&projected, Some(&target_payload), workspace),
        Some(PathBuf::from("/home/peat/diagram.jpg"))
    );

    // Failed read tool call stays normal error presentation.
    let failed_payload = TimelinePayload::ToolCall(vibex_core::ToolCallPayload {
        tool_call_id: "view-image-3".into(),
        tool_name: "view_image".into(),
        status: vibex_core::ToolCallStatus::Failed,
        summary: "image /home/peat/missing.png".into(),
        input_summary: Some(r#"{"image_path":"/home/peat/missing.png"}"#.into()),
        output_summary: Some("ENOENT".into()),
        raw_extension: None,
    });
    let row = vibex_desktop_model::timeline_rows(&[item(4, failed_payload.clone())]).remove(0);
    let projected = timeline_activity::project(&row, Some(&failed_payload));
    assert_eq!(
        image_read_path_for_payload(&projected, Some(&failed_payload), workspace),
        None
    );
}

#[test]
fn viewed_image_label_covers_running_settled_and_counts() {
    let single_settled = viewed_image_label(1, false);
    assert!(single_settled.contains('1'));
    assert_eq!(viewed_image_label(0, false), single_settled);

    let multi_settled = viewed_image_label(3, false);
    assert!(multi_settled.contains('3'));
    assert_ne!(single_settled, multi_settled);

    let single_running = viewed_image_label(1, true);
    assert!(single_running.contains('1'));
    assert_ne!(single_running, single_settled);
}

#[test]
fn preview_size_preserves_aspect_ratio_clamps_narrow_panes_and_scales_with_zoom() {
    // Wide 16:9 image fits max width (17.5rem = 280px at 16px rem).
    let wide = preview_size(Some((1600, 900)), 640.0, 16.0);
    assert_eq!(wide, size(px(280.0), px(158.0)));

    // Tall 9:16 portrait image fits max height (10.5rem = 168px at 16px rem).
    let tall = preview_size(Some((900, 1600)), 640.0, 16.0);
    assert_eq!(tall, size(px(95.0), px(168.0)));

    // Small intrinsic image is not upscaled.
    let small = preview_size(Some((120, 80)), 640.0, 16.0);
    assert_eq!(small, size(px(120.0), px(80.0)));

    // Tiny icon respects the clickable minimum edge (2.5rem = 40px).
    let tiny = preview_size(Some((16, 16)), 640.0, 16.0);
    assert_eq!(tiny, size(px(40.0), px(40.0)));

    // Narrow pane clamps width and keeps aspect ratio.
    let narrow = preview_size(Some((1600, 900)), 160.0, 16.0);
    assert_eq!(narrow, size(px(160.0), px(90.0)));

    // Unknown dimensions fall back to a clean 16:10 plate.
    let fallback = preview_size(None, 640.0, 16.0);
    assert_eq!(fallback, size(px(269.0), px(168.0)));

    // Zoom scales both card dimensions and estimated body height.
    let base_body = estimated_preview_body_height(Some((1600, 900)), 1000.0, 16.0);
    let zoomed_body = estimated_preview_body_height(Some((1600, 900)), 1000.0, 24.0);
    assert!(zoomed_body > base_body * 1.4);
}

struct ViewedImageProbe {
    expanded: bool,
    path: PathBuf,
}

impl Render for ViewedImageProbe {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let progress = if self.expanded { 1.0 } else { 0.0 };
        let header = timeline_activity::viewed_image_header(
            "activity:img-1".into(),
            viewed_image_label(1, false),
            "Viewed 1 image (shot.png)".into(),
            false,
            self.expanded,
            progress,
            None,
            false,
            cx,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.expanded = !this.expanded;
            cx.notify();
        }));
        let detail = if progress > 0.0 {
            let rem_size = f32::from(window.rem_size());
            let card = preview_card(
                "img-1",
                &self.path,
                "shot.png",
                Some((1600, 900)),
                480.0,
                rem_size,
                None,
                WeakEntity::new_invalid(),
                cx,
            );
            Some(timeline_disclosure_body(
                "activity-detail:img-1".into(),
                progress,
                div()
                    .w_full()
                    .min_w_0()
                    .pb_2()
                    .child(card)
                    .into_any_element(),
            ))
        } else {
            None
        };
        div()
            .w(px(520.0))
            .child(timeline_activity::row_with_detail_rail(
                "img-1",
                ProcessActivityIcon::Image,
                false,
                None,
                detail.is_some().then_some(progress),
                header.into_any_element(),
                detail,
                cx,
            ))
    }
}

#[gpui::test]
fn viewed_image_row_renders_preview_card_aligned_with_detail_rail_and_toggles(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let view = cx.new(|_| ViewedImageProbe {
        expanded: true,
        path: PathBuf::from("/work/shots/shot.png"),
    });
    let (_, cx) =
        cx.add_window_view(|window, cx| gpui_component::Root::new(view.clone(), window, cx));
    cx.update(|window, cx| {
        window.set_rem_size(px(16.0));
        let _ = window.draw(cx);
    });

    let row_bounds = cx.debug_bounds("activity-row:img-1").unwrap();
    let icon_bounds = cx.debug_bounds("activity-rail-icon:img-1").unwrap();
    let rail_bounds = cx.debug_bounds("activity-rail-detail:img-1").unwrap();
    let card_bounds = cx.debug_bounds("timeline-read-image:img-1").unwrap();
    let label_bounds = cx
        .debug_bounds("activity-viewed-image-label:activity:img-1")
        .unwrap();

    // The detail rail sits directly beneath the rail icon and spans the card height.
    assert!((f32::from(rail_bounds.center().x) - f32::from(icon_bounds.center().x)).abs() <= 1.0);
    assert!((f32::from(rail_bounds.top()) - f32::from(card_bounds.top())).abs() <= 1.0);
    assert!((f32::from(rail_bounds.bottom()) - f32::from(card_bounds.bottom())).abs() <= 1.0);
    assert_eq!(card_bounds.size, size(px(280.0), px(158.0)));
    assert!(row_bounds.size.height > card_bounds.size.height);

    // Clicking the header collapses the preview card and its detail rail.
    cx.simulate_click(label_bounds.center(), gpui::Modifiers::default());
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    assert!(!view.read_with(cx, |view, _| view.expanded));
    assert!(cx.debug_bounds("timeline-read-image:img-1").is_none());
    assert!(cx.debug_bounds("activity-rail-detail:img-1").is_none());
    let collapsed_row = cx.debug_bounds("activity-row:img-1").unwrap();
    assert!(
        (f32::from(collapsed_row.size.height) - timeline_activity::ROW_HEIGHT_REM * 16.0).abs()
            <= 1.0
    );

    // Clicking again restores the preview card and rail.
    let label_bounds = cx
        .debug_bounds("activity-viewed-image-label:activity:img-1")
        .unwrap();
    cx.simulate_click(label_bounds.center(), gpui::Modifiers::default());
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    assert!(view.read_with(cx, |view, _| view.expanded));
    assert!(cx.debug_bounds("timeline-read-image:img-1").is_some());
    assert!(cx.debug_bounds("activity-rail-detail:img-1").is_some());
}
