use super::*;

fn tool_with_output(output: &str) -> vibex_core::ToolCallPayload {
    vibex_core::ToolCallPayload {
        tool_call_id: "call-1".into(),
        tool_name: "mcp__vibex-phone__phone_observe".into(),
        status: vibex_core::ToolCallStatus::Completed,
        summary: "Observed virtual screen".into(),
        input_summary: None,
        output_summary: Some(output.into()),
        raw_extension: None,
    }
}

#[test]
fn a_plain_observation_marker_carries_the_frame_and_no_gesture() {
    let frame = parse_marker(
        "[phone-frame] ref=/home/me/.vibex/phone-frames/s1/1-a-720x1600.jpg width=720 height=1600\n\
         device=Pixel snapshot=snap-1\n<screen-data>...</screen-data>",
    )
    .expect("the marker line resolves");
    assert_eq!(frame.width, 720);
    assert_eq!(frame.height, 1600);
    assert_eq!(frame.gesture, None);
    assert!(frame.path.ends_with("1-a-720x1600.jpg"));
}

#[test]
fn a_tap_marker_carries_the_point_it_touched() {
    let frame =
        parse_marker("[phone-frame] ref=/tmp/f.jpg width=720 height=1600 kind=tap x=412 y=968")
            .expect("the marker line resolves");
    assert_eq!(frame.gesture, Some(PhoneGesture::Point { x: 412, y: 968 }));
}

#[test]
fn a_swipe_marker_carries_both_ends() {
    let frame = parse_marker(
        "[phone-frame] ref=/tmp/f.jpg width=720 height=1600 kind=swipe x=10 y=20 x2=30 y2=40",
    )
    .expect("the marker line resolves");
    assert_eq!(
        frame.gesture,
        Some(PhoneGesture::Swipe {
            x: 10,
            y: 20,
            x2: 30,
            y2: 40,
        })
    );
}

#[test]
fn a_marker_without_a_frame_reference_is_ignored() {
    assert!(parse_marker("[phone-frame] width=720 height=1600").is_none());
    assert!(parse_marker("[phone-frame] ref=/tmp/f.jpg width=0 height=1600").is_none());
    assert!(parse_marker("no marker here").is_none());
}

#[test]
fn a_gesture_whose_coordinates_are_missing_still_shows_the_frame() {
    let frame = parse_marker("[phone-frame] ref=/tmp/f.jpg width=720 height=1600 kind=tap")
        .expect("the frame still resolves");
    assert_eq!(frame.gesture, None);
}

#[test]
fn the_marker_is_found_in_the_output_summary_the_timeline_keeps() {
    let tool = tool_with_output(
        "[phone-frame] ref=/tmp/f.jpg width=720 height=1600 kind=tap x=1 y=2\nrest of the text",
    );
    let frame = frame_for_tool(&tool).expect("the summary carries the marker");
    assert_eq!(frame.gesture, Some(PhoneGesture::Point { x: 1, y: 2 }));
}

#[test]
fn a_tool_without_a_marker_projects_no_frame() {
    assert!(frame_for_tool(&tool_with_output("just an observation")).is_none());
}

#[test]
fn a_gesture_is_placed_inside_the_card_it_is_drawn_on() {
    let frame = PhoneFrame {
        path: PathBuf::from("/tmp/f.jpg"),
        width: 720,
        height: 1600,
        gesture: Some(PhoneGesture::Point { x: 360, y: 800 }),
    };
    let (start, end) = gesture_points(&frame, gpui::size(px(180.0), px(400.0)))
        .expect("a point gesture places a point");
    assert!(end.is_none());
    assert_eq!((f32::from(start.x), f32::from(start.y)), (90.0, 200.0));
}

#[test]
fn a_coordinate_past_the_frame_edge_is_clamped_onto_the_card() {
    let frame = PhoneFrame {
        path: PathBuf::from("/tmp/f.jpg"),
        width: 720,
        height: 1600,
        gesture: Some(PhoneGesture::Point { x: 5_000, y: -40 }),
    };
    let (start, _) =
        gesture_points(&frame, gpui::size(px(180.0), px(400.0))).expect("the point still places");
    assert_eq!((f32::from(start.x), f32::from(start.y)), (180.0, 0.0));
}

#[test]
fn a_swipe_trail_leaves_the_ends_to_the_dots() {
    let trail = trail(point(px(0.0), px(0.0)), point(px(100.0), px(0.0)));
    assert!(!trail.is_empty());
    assert!(f32::from(trail[0].x) > 0.0);
    assert!(f32::from(trail.last().unwrap().x) < 100.0);
}
