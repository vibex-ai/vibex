//! Phone virtual-screen frames in the activity timeline.
//!
//! A `phone_observe` / `phone_act` row is only legible against the picture it
//! ran on: "tapped (412, 968)" says nothing without the screen. The phone MCP
//! result therefore leads with one machine-readable line
//!
//! ```text
//! [phone-frame] ref=/home/me/.vibex/phone-frames/<session>/<id>.jpg width=720 height=1600 kind=tap x=412 y=968
//! ```
//!
//! which this module turns into a frame card: the observed screenshot with the
//! gesture drawn on top of it. The marker is a plain line inside the tool's own
//! text, so an Agent that never reads it still sees the observation it always
//! did, and an older runtime that never writes it simply has no card.

use std::path::{Path, PathBuf};

use gpui::{ImageSource, ObjectFit, Resource, Size};

use super::*;

#[cfg(test)]
#[path = "timeline_phone_tests.rs"]
mod tests;

/// Prefix that marks the machine-readable frame line.
pub(super) const FRAME_MARKER: &str = "[phone-frame]";

/// The gesture a phone action drove, in the frame's own upright pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PhoneGesture {
    /// A tap or long press at one point.
    Point { x: i32, y: i32 },
    /// A swipe or scroll between two points.
    Swipe { x: i32, y: i32, x2: i32, y2: i32 },
}

/// One observed frame plus the gesture that followed it, if any.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PhoneFrame {
    pub path: PathBuf,
    /// Upright logical width of the frame the coordinates are expressed in.
    pub width: u32,
    pub height: u32,
    pub gesture: Option<PhoneGesture>,
}

impl PhoneFrame {
    /// Whether the reference still names a file this machine can read.
    ///
    /// Frames are pruned per session, so a row restored from an old timeline
    /// can outlive its picture; such a row keeps its text and draws no card.
    pub fn is_readable(&self) -> bool {
        self.path.is_file()
    }
}

/// Parses the frame line out of a tool result, if one is present.
///
/// The marker is searched in the result text the timeline already carries:
/// the output summary first (that is what a bounded summary keeps), then any
/// content block, so both a complete and a summarized payload resolve.
pub(super) fn frame_for_tool(tool: &vibex_core::ToolCallPayload) -> Option<PhoneFrame> {
    let extension = tool.raw_extension.as_ref();
    extension
        .and_then(|extension| extension.raw_output.as_ref())
        .map(|output| output.text.as_str())
        .and_then(parse_marker)
        .or_else(|| tool.output_summary.as_deref().and_then(parse_marker))
        .or_else(|| {
            extension?
                .content_blocks
                .iter()
                .find_map(|block| parse_marker(&block.summary))
        })
        .or_else(|| parse_marker(&tool.summary))
}

/// Reads one `[phone-frame] ...` line into a [`PhoneFrame`].
fn parse_marker(text: &str) -> Option<PhoneFrame> {
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with(FRAME_MARKER))?;
    let mut reference: Option<&str> = None;
    let mut width: Option<u32> = None;
    let mut height: Option<u32> = None;
    let mut kind: Option<&str> = None;
    let mut coordinates: [Option<i32>; 4] = [None; 4];
    for token in line[FRAME_MARKER.len()..].split_whitespace() {
        let Some((key, value)) = token.split_once('=') else {
            continue;
        };
        match key {
            "ref" => reference = Some(value),
            "width" => width = value.parse().ok(),
            "height" => height = value.parse().ok(),
            "kind" => kind = Some(value),
            "x" => coordinates[0] = value.parse().ok(),
            "y" => coordinates[1] = value.parse().ok(),
            "x2" => coordinates[2] = value.parse().ok(),
            "y2" => coordinates[3] = value.parse().ok(),
            _ => {}
        }
    }
    let reference = reference.filter(|reference| !reference.is_empty())?;
    let (width, height) = (width?, height?);
    if width == 0 || height == 0 {
        return None;
    }
    let gesture = match (kind, coordinates) {
        (Some("tap" | "long_press"), [Some(x), Some(y), _, _]) => {
            Some(PhoneGesture::Point { x, y })
        }
        (Some("swipe" | "scroll"), [Some(x), Some(y), Some(x2), Some(y2)]) => {
            Some(PhoneGesture::Swipe { x, y, x2, y2 })
        }
        _ => None,
    };
    Some(PhoneFrame {
        path: PathBuf::from(reference),
        width,
        height,
        gesture,
    })
}

/// The label a frame row shows beside its activity icon.
pub(super) fn gesture_label(frame: &PhoneFrame) -> String {
    match frame.gesture {
        Some(PhoneGesture::Point { .. }) => locale::text("Tap", "点击", "點擊").to_string(),
        Some(PhoneGesture::Swipe { .. }) => locale::text("Swipe", "滑动", "滑動").to_string(),
        None => locale::text("Screen", "画面", "畫面").to_string(),
    }
}

/// Where a gesture lands inside a card of `size`, in card pixels.
///
/// Coordinates are clamped into the frame: a gesture reported against a frame
/// the device has since resized must still draw somewhere truthful rather than
/// off the card.
fn gesture_points(
    frame: &PhoneFrame,
    size: Size<Pixels>,
) -> Option<(Point<Pixels>, Option<Point<Pixels>>)> {
    let width = f32::from(size.width);
    let height = f32::from(size.height);
    if !(width.is_finite() && height.is_finite()) || width <= 0.0 || height <= 0.0 {
        return None;
    }
    let place = |x: i32, y: i32| {
        let normalized_x = (x as f32 / frame.width as f32).clamp(0.0, 1.0);
        let normalized_y = (y as f32 / frame.height as f32).clamp(0.0, 1.0);
        point(px(normalized_x * width), px(normalized_y * height))
    };
    match frame.gesture? {
        PhoneGesture::Point { x, y } => Some((place(x, y), None)),
        PhoneGesture::Swipe { x, y, x2, y2 } => Some((place(x, y), Some(place(x2, y2)))),
    }
}

/// The frame card: the observed screen with the gesture drawn over it.
///
/// Clicking opens the same full-window image preview a transcript picture uses,
/// so a reader can inspect the frame at full size.
pub(super) fn frame_card(
    row_id: &str,
    frame: &PhoneFrame,
    available_width: f32,
    rem_size: f32,
    entity: WeakEntity<VibexWorkbench>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let size =
        timeline_image::preview_size(Some((frame.width, frame.height)), available_width, rem_size);
    let source_path: Arc<Path> = Arc::from(frame.path.clone().into_boxed_path());
    let source = ImageSource::Resource(Resource::Path(source_path));
    let points = gesture_points(frame, size);
    let action_label: SharedString = format!(
        "{}: {}",
        locale::text("Phone frame", "手机画面", "手機畫面"),
        frame.path.file_name().unwrap_or_default().to_string_lossy()
    )
    .into();
    let tooltip_label = action_label.clone();
    let click_path = frame.path.clone();
    let click_label = gesture_label(frame);
    let marker_color = theme.primary;

    let mut card = div()
        .id(ElementId::Name(
            format!("timeline-phone-frame:{row_id}").into(),
        ))
        .debug_selector(|| format!("timeline-phone-frame:{row_id}"))
        .relative()
        .flex_none()
        .w(size.width)
        .h(size.height)
        .max_w(relative(1.0))
        .overflow_hidden()
        .rounded(theme.radius_lg)
        .border_1()
        .border_color(theme.border)
        .bg(theme.muted)
        .cursor_pointer()
        .focusable()
        .tab_stop(true)
        .role(Role::Button)
        .aria_label(action_label)
        .tooltip(move |window, cx| Tooltip::new(tooltip_label.clone()).build(window, cx))
        .hover(move |style| style.border_color(theme.ring))
        .focus_visible(move |style| style.border_color(theme.ring))
        .active(|style| style.opacity(0.9))
        .on_mouse_down(MouseButton::Left, |_, _, cx| {
            gpui_base::GlobalState::suppress_text_selection(cx);
        })
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            let _ = entity.update(cx, |this, cx| {
                this.open_session_image_preview(
                    click_path.clone(),
                    click_label.clone(),
                    window,
                    cx,
                );
            });
        })
        .child(img(source).size_full().object_fit(ObjectFit::ScaleDown));

    if let Some((start, end)) = points {
        // A swipe is a dotted trail from where the finger landed to where it
        // lifted; a tap is the single filled dot. The trail is drawn as dots
        // rather than one rotated bar so the card needs no transform at all.
        if let Some(end) = end {
            for position in trail(start, end) {
                card = card.child(gesture_dot(position, marker_color.opacity(0.85), true, 6.0));
            }
            card = card.child(gesture_dot(end, marker_color, false, DOT));
        }
        card = card.child(gesture_dot(start, marker_color, end.is_some(), DOT));
    }
    card.into_any_element()
}

/// Points spaced along a swipe, exclusive of both ends.
fn trail(start: Point<Pixels>, end: Point<Pixels>) -> Vec<Point<Pixels>> {
    const STEP: f32 = 9.0;
    let (x1, y1) = (f32::from(start.x), f32::from(start.y));
    let (x2, y2) = (f32::from(end.x), f32::from(end.y));
    let dx = x2 - x1;
    let dy = y2 - y1;
    let length = (dx * dx + dy * dy).sqrt();
    if !length.is_finite() || length <= STEP * 2.0 {
        return Vec::new();
    }
    let steps = (length / STEP).floor() as usize;
    (1..steps)
        .map(|index| {
            let t = index as f32 / steps as f32;
            point(px(x1 + dx * t), px(y1 + dy * t))
        })
        .collect()
}

/// The diameter of the dot marking where a gesture started or ended.
const DOT: f32 = 14.0;

/// One gesture dot of `size`, centered on `position`.
fn gesture_dot(position: Point<Pixels>, color: Hsla, hollow: bool, size: f32) -> AnyElement {
    div()
        .absolute()
        .left(px(f32::from(position.x) - size / 2.0))
        .top(px(f32::from(position.y) - size / 2.0))
        .size(px(size))
        .rounded_full()
        .border_2()
        .border_color(color)
        .when(!hollow, |this| this.bg(color.opacity(0.55)))
        .into_any_element()
}
