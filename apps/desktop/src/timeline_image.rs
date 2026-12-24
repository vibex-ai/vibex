//! Viewed-image cards in the activity timeline.
//!
//! When the Agent reads or views a local picture, a filename alone cannot carry
//! what the Agent saw. The activity row therefore renders as a quiet,
//! collapsible disclosure (`Viewed 1 image ⌄` / `已查看 1 张图像 ⌄`) that opens
//! by default to show a bounded, aspect-ratio-preserving preview card aligned
//! beside the timeline rail. Clicking the card opens the full-window image
//! preview used by transcript images.

use std::path::Component;

use gpui::{ImageSource, Resource, Size, size};
use gpui_component::menu::{ContextMenuExt as _, PopupMenuItem};

use super::*;

#[cfg(test)]
#[path = "timeline_image_tests.rs"]
mod tests;

/// Largest width a timeline viewed-image preview card may draw, in rem.
///
/// Sized like a compact figure beneath the `Viewed 1 image` disclosure so the
/// picture is immediately legible without pushing surrounding turns off screen.
pub(super) const PREVIEW_MAX_WIDTH_REMS: f32 = 17.5;

/// Largest height a timeline viewed-image preview card may draw, in rem.
pub(super) const PREVIEW_MAX_HEIGHT_REMS: f32 = 10.5;

/// Smallest edge a preview card may draw, in rem, keeping tiny icons clickable.
const PREVIEW_MIN_EDGE_REMS: f32 = 2.5;

/// Default aspect ratio when the image header cannot be read (e.g. an SVG
/// without a viewBox or a removed temporary screenshot).
const PREVIEW_FALLBACK_ASPECT_RATIO: f32 = 16.0 / 10.0;

/// Bottom padding under the preview card inside the disclosure body (`pb_2()`),
/// in rem.
pub(super) const PREVIEW_BODY_BOTTOM_PAD_REMS: f32 = 0.5;

const IMAGE_PATH_KEYS: &[&str] = &[
    "file_path",
    "FilePath",
    "path",
    "filePath",
    "absolute_path",
    "AbsolutePath",
    "target_file",
    "TargetFile",
    "targetFile",
    "file",
    "image_path",
    "ImagePath",
    "imagePath",
];

/// The picture a read activity points at.
///
/// Only successful reads qualify: an edit, a write, or a failed read keeps its
/// normal activity presentation. The destination may live outside the session
/// workspace — a capture in the home directory or temp directory is still the
/// picture the Agent looked at — so an absolute path and a `file://` URI are
/// used as written. A relative path is made absolute against the workspace
/// root.
#[cfg(test)]
pub(super) fn image_read_path(
    activity: &timeline_activity::Activity,
    workspace_root: Option<&str>,
) -> Option<PathBuf> {
    if activity.is_failed() || activity.icon() != vibex_ui::timeline::ActivityKind::FileRead {
        return None;
    }
    resolve_local_image_path(activity.path()?, workspace_root)
}

/// The picture a read activity points at, also consulting a `ToolCall`
/// payload's locations, structured input arguments, or stripped target when
/// `activity.path()` was not populated.
pub(super) fn image_read_path_for_payload(
    activity: &timeline_activity::Activity,
    payload: Option<&TimelinePayload>,
    workspace_root: Option<&str>,
) -> Option<PathBuf> {
    if activity.is_failed() || activity.icon() != vibex_ui::timeline::ActivityKind::FileRead {
        return None;
    }
    if let Some(path) = activity
        .path()
        .and_then(|raw| resolve_local_image_path(raw, workspace_root))
    {
        return Some(path);
    }
    let Some(TimelinePayload::ToolCall(tool)) = payload else {
        return None;
    };
    if let Some(uri) = tool
        .raw_extension
        .as_ref()
        .filter(|extension| extension.locations.len() == 1)
        .and_then(|extension| extension.locations.first())
        .map(|location| location.uri.as_str())
        && let Some(path) = resolve_local_image_path(uri, workspace_root)
    {
        return Some(path);
    }
    if let Some(raw) = tool_call_image_input_path(tool)
        && let Some(path) = resolve_local_image_path(&raw, workspace_root)
    {
        return Some(path);
    }
    let target = activity.target().trim();
    let target = target
        .strip_prefix("image ")
        .or_else(|| target.strip_prefix("Image "))
        .unwrap_or(target);
    resolve_local_image_path(target, workspace_root)
}

fn tool_call_image_input_path(tool: &vibex_core::ToolCallPayload) -> Option<String> {
    let source = tool
        .raw_extension
        .as_ref()
        .and_then(|extension| extension.raw_input.as_deref())
        .filter(|source| !source.trim().is_empty())
        .or(tool.input_summary.as_deref())?
        .trim();
    let serde_json::Value::Object(object) =
        serde_json::from_str::<serde_json::Value>(source).ok()?
    else {
        return None;
    };
    IMAGE_PATH_KEYS.iter().find_map(|key| {
        object
            .get(*key)?
            .as_str()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    })
}

fn resolve_local_image_path(raw: &str, workspace_root: Option<&str>) -> Option<PathBuf> {
    let path = read_image_path(raw, workspace_root)?;
    // The extension (or a MIME type, when one is known) decides whether the
    // preview can decode it. This runs per row per frame, so it must stay a
    // string check — the bytes are read by the asset loader, not here.
    attachment_preview_image_format(&path, None)?;
    Some(path)
}

/// Resolve a read's destination to the file it names.
///
/// An absolute path is already the file, wherever it lives. A relative path is
/// joined to the workspace root and normalised lexically, so `../shots/a.png`
/// names the sibling directory the read meant instead of failing the containment
/// check the file card's open action applies. A relative path with no workspace
/// has nothing to resolve against.
fn read_image_path(raw: &str, workspace_root: Option<&str>) -> Option<PathBuf> {
    let raw = raw.trim();
    if raw.is_empty() || vibex_core::is_data_uri(raw) {
        return None;
    }
    let path = match url::Url::parse(raw) {
        Ok(url) if url.scheme() == "file" => super::file_url_to_path(&url)?,
        // A Windows path parses as a one-letter scheme; it is a path, not a URL.
        Ok(_) if Path::new(raw).is_absolute() => PathBuf::from(raw),
        // A non-file scheme (`https:`, `asset:`, ...) names no local file.
        Ok(_) => return None,
        Err(_) => PathBuf::from(local_file_path(raw)),
    };
    let path = if path.is_absolute() || path.has_root() {
        path
    } else {
        let root = workspace_root?.trim();
        if root.is_empty() {
            return None;
        }
        Path::new(&local_file_path(root)).join(path)
    };
    Some(normalize_path(path))
}

/// Fold `.` and `..` without touching the filesystem.
///
/// The asset loader opens the path it is given, so a lexical normalisation is
/// only about identity: the same file reached as `shots/../a.png` and `a.png`
/// must produce one cache key, and a `..` above a workspace root means what it
/// says rather than silently naming the root.
fn normalize_path(path: PathBuf) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !normalized.pop() {
                    normalized.push(component.as_os_str());
                }
            }
            _ => normalized.push(component.as_os_str()),
        }
    }
    normalized
}

/// Localized header copy for an Agent image-read row.
pub(super) fn viewed_image_label(count: usize, running: bool) -> String {
    let count = count.max(1);
    match (running, count) {
        (true, 1) => {
            locale::text("Viewing 1 image", "正在查看 1 张图像", "正在檢視 1 張圖像").to_string()
        }
        (true, n) => locale::text(
            "Viewing {n} images",
            "正在查看 {n} 张图像",
            "正在檢視 {n} 張圖像",
        )
        .replace("{n}", &n.to_string()),
        (false, 1) => {
            locale::text("Viewed 1 image", "已查看 1 张图像", "已檢視 1 張圖像").to_string()
        }
        (false, n) => locale::text(
            "Viewed {n} images",
            "已查看 {n} 张图像",
            "已檢視 {n} 張圖像",
        )
        .replace("{n}", &n.to_string()),
    }
}

/// The bounded size a timeline viewed-image preview card occupies.
///
/// Preserves the image's aspect ratio when its header dimensions are known,
/// never upscales past its intrinsic pixels, shrinks with narrow panes, and
/// falls back to a clean 16:10 plate when header dimensions are unavailable.
pub(super) fn preview_size(
    intrinsic_size: Option<(u32, u32)>,
    available_width: f32,
    rem_size: f32,
) -> Size<Pixels> {
    let rem_size = if rem_size.is_finite() && rem_size > 0.0 {
        rem_size
    } else {
        16.0
    };
    let max_width = (rem_size * PREVIEW_MAX_WIDTH_REMS).min(if available_width.is_finite() {
        available_width
    } else {
        f32::INFINITY
    });
    let min_edge = rem_size * PREVIEW_MIN_EDGE_REMS;
    let max_width = max_width.max(min_edge);
    let max_height = rem_size * PREVIEW_MAX_HEIGHT_REMS;

    let Some((intrinsic_width, intrinsic_height)) = intrinsic_size
        .filter(|(width, height)| *width > 0 && *height > 0)
        .map(|(width, height)| (width as f32, height as f32))
    else {
        let width = max_width.min(max_height * PREVIEW_FALLBACK_ASPECT_RATIO);
        return size(
            px(width.round()),
            px((width / PREVIEW_FALLBACK_ASPECT_RATIO).round()),
        );
    };

    let scale = (max_width / intrinsic_width)
        .min(max_height / intrinsic_height)
        .min(1.0);
    let card_width = (intrinsic_width * scale)
        .clamp(min_edge.min(max_width), max_width)
        .round();
    let card_height = (intrinsic_height * scale)
        .clamp(min_edge.min(max_height), max_height)
        .round();
    size(px(card_width), px(card_height))
}

/// First-layout height of the expanded preview body (card plus bottom padding).
pub(super) fn estimated_preview_body_height(
    intrinsic_size: Option<(u32, u32)>,
    available_width: f32,
    rem_size: f32,
) -> f32 {
    let rem_size = if rem_size.is_finite() && rem_size > 0.0 {
        rem_size
    } else {
        16.0
    };
    f32::from(preview_size(intrinsic_size, available_width, rem_size).height)
        + rem_size * PREVIEW_BODY_BOTTOM_PAD_REMS
}

/// The rounded image preview card rendered inside a viewed-image row's body.
///
/// Clicking (or pressing Enter/Space while focused) opens the full-window image
/// preview used by transcript images. The left press claims text selection so
/// opening the preview never leaves a stale drag anchor behind it.
#[allow(clippy::too_many_arguments)]
pub(super) fn preview_card(
    row_id: &str,
    path: &Path,
    label: &str,
    intrinsic_size: Option<(u32, u32)>,
    available_width: f32,
    rem_size: f32,
    reveal_path: Option<String>,
    entity: WeakEntity<VibexWorkbench>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let border = theme.border;
    let hover_border = theme.ring;
    let plate = theme.muted;
    let fallback_color = theme.muted_foreground;
    let card_size = preview_size(intrinsic_size, available_width, rem_size);
    let source_path: Arc<Path> = Arc::from(path.to_path_buf().into_boxed_path());
    let source = ImageSource::Resource(Resource::Path(source_path));
    let display_label = if label.trim().is_empty() {
        path.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string())
    } else {
        label.to_string()
    };
    let action_label: SharedString = format!(
        "{}: {display_label}",
        locale::text("Preview image", "预览图片", "預覽圖片")
    )
    .into();
    let tooltip_label = action_label.clone();

    let click_entity = entity.clone();
    let click_path = path.to_path_buf();
    let click_label = display_label.clone();

    let key_entity = entity.clone();
    let key_path = path.to_path_buf();
    let key_label = display_label.clone();

    let menu_entity = entity;
    let menu_path = path.to_path_buf();
    let menu_label = display_label.clone();
    let copy_path_text = path.to_string_lossy().into_owned();
    let fallback_label = display_label;

    div()
        .id(ElementId::Name(
            format!("timeline-read-image:{row_id}").into(),
        ))
        .debug_selector(|| format!("timeline-read-image:{row_id}"))
        .flex_none()
        .w(card_size.width)
        .h(card_size.height)
        .max_w(relative(1.0))
        .overflow_hidden()
        .rounded(theme.radius_lg)
        .border_1()
        .border_color(border)
        .bg(plate)
        .cursor_pointer()
        .focusable()
        .tab_stop(true)
        .role(Role::Button)
        .aria_label(action_label)
        .tooltip(move |window, cx| Tooltip::new(tooltip_label.clone()).build(window, cx))
        .hover(move |style| style.border_color(hover_border))
        .focus_visible(move |style| style.border_color(hover_border))
        .active(|style| style.opacity(0.88))
        .on_mouse_down(MouseButton::Left, |_, _, cx| {
            gpui_base::GlobalState::suppress_text_selection(cx);
        })
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            let _ = click_entity.update(cx, |this, cx| {
                this.open_session_image_preview(
                    click_path.clone(),
                    click_label.clone(),
                    window,
                    cx,
                );
            });
        })
        .on_key_down(move |event, window, cx| {
            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                cx.stop_propagation();
                let _ = key_entity.update(cx, |this, cx| {
                    this.open_session_image_preview(
                        key_path.clone(),
                        key_label.clone(),
                        window,
                        cx,
                    );
                });
            }
        })
        .context_menu(move |menu, _, _| {
            let preview_entity = menu_entity.clone();
            let preview_path = menu_path.clone();
            let preview_label = menu_label.clone();
            let reveal_entity = menu_entity.clone();
            let reveal_address = reveal_path.clone();
            let copy_text = copy_path_text.clone();
            let menu = menu.item(
                PopupMenuItem::new(locale::text("Preview image", "预览图片", "預覽圖片"))
                    .icon(Icon::new(IconName::Eye))
                    .on_click(move |_, window, cx| {
                        let _ = preview_entity.update(cx, |this, cx| {
                            this.open_session_image_preview(
                                preview_path.clone(),
                                preview_label.clone(),
                                window,
                                cx,
                            );
                        });
                    }),
            );
            let menu = match reveal_address {
                Some(reveal_address) => menu.item(
                    PopupMenuItem::new(locale::text("Reveal in Files", "定位文件", "定位檔案"))
                        .icon(Icon::default().path("icons/vibex/files.svg"))
                        .on_click(move |_, window, cx| {
                            let _ = reveal_entity.update(cx, |this, cx| {
                                this.reveal_session_image_in_files(&reveal_address, window, cx);
                            });
                        }),
                ),
                None => menu,
            };
            menu.item(
                PopupMenuItem::new(locale::text("Copy Path", "复制路径", "複製路徑"))
                    .icon(Icon::new(IconName::Copy))
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy_text.clone()));
                    }),
            )
        })
        .child(
            img(source)
                .size_full()
                .object_fit(ObjectFit::ScaleDown)
                .with_fallback(move || {
                    v_flex()
                        .size_full()
                        .items_center()
                        .justify_center()
                        .gap_1()
                        .px_3()
                        .child(
                            Icon::default()
                                .path("icons/vibex/image.svg")
                                .size(px(16.0))
                                .text_color(fallback_color),
                        )
                        .child(
                            div()
                                .max_w_full()
                                .truncate()
                                .text_xs()
                                .text_color(fallback_color)
                                .child(fallback_label.clone()),
                        )
                        .into_any_element()
                }),
        )
        .into_any_element()
}
