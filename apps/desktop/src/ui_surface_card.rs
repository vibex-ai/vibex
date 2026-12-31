use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use gpui::{
    Anchor, AnyElement, ClipboardItem, Context, ElementId, Entity, Image, ImageFormat, ObjectFit,
    SharedString, Subscription, WeakEntity, Window, div, img, linear_color_stop, linear_gradient,
    prelude::*, px, relative,
};
use gpui_base::{SelectableText, TextSelection, TextSelectionHandle};
use gpui_component::{
    ActiveTheme as _, Disableable as _, ElementExt as _, Icon, IconName, Sizable as _,
    StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputState, Textarea, TextareaState},
    menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem},
    tab::{Tab, TabBar},
    v_flex,
};
use vibex_backend::MutationRequest;
use vibex_core::{
    DismissUiSurfaceRequest, ReadUiSurfaceHtmlRequest, ReadUiSurfaceSnapshotRequest,
    SetUiSurfacePinnedRequest, TimelinePayload, UiButtonKind, UiChartKind, UiGap,
    UiInteractionMode, UiNode, UiNodeKind, UiNumber, UiSemanticTone, UiSpecDocument,
    UiStackDirection, UiSurfaceActionPayload, UiSurfaceMode, UiSurfacePayload,
    UiSurfaceQuoteReference, UiSurfaceStatus, UiTableColumn, format_ui_surface_quote_attachment,
};
use vibex_desktop_model::{ComposerAttachment, TimelineRow};
use vibex_ui::{
    ResolvedUiSurface, UiSurfaceFormState, UiSurfaceRevisionEntry,
    build_ui_surface_quote_reference, resolve_session_ui_surface_revisions,
    resolve_session_ui_surfaces,
};

use super::{
    InlineComposerAttachment, SelectionMenuContext, VibexWorkbench, format_timeline_hover_time,
    inline_composer_attachment_insertion, inline_composer_attachment_marker,
};
use crate::artifact_pins::{
    self, CanvasEditSession, CanvasHeightPreset, CanvasThemeOverride, CanvasViewMode,
    CanvasViewportPreset,
};
use crate::code_workbench::UiSurfacePreviewMeta;
use crate::locale;
use crate::undo_toast;

#[derive(Clone)]
pub(super) struct CanvasStudioTarget {
    pub surface: UiSurfacePayload,
    pub session_id: Option<vibex_core::VibexSessionId>,
    pub bot_id: Option<vibex_core::BotId>,
    pub for_bot: bool,
    pub viewing_history: bool,
    pub can_export_png: bool,
    pub allow_height_controls: bool,
    pub resolved_height_px: Option<f32>,
}

struct ArtifactPinUndoNotification;

const MAX_UI_SURFACE_SELECTION_SURFACES: usize = 32;
static UI_SURFACE_FILE_TEMP_SEQ: AtomicU64 = AtomicU64::new(0);
const MAX_UI_SURFACE_TEMP_ATTEMPTS: usize = 64;
const HTML_CANVAS_PREVIEW_MIN_HEIGHT_PX: f32 = 160.0;
const HTML_CANVAS_PREVIEW_MAX_HEIGHT_PX: f32 = 304.0;

fn format_canvas_card_time(
    timestamp_ms: i64,
    now_ms: i64,
    resolved_locale: locale::ResolvedLocale,
) -> String {
    let delta_secs = now_ms.saturating_sub(timestamp_ms).max(0) / 1000;
    if delta_secs < 60 {
        return locale::text_for(resolved_locale, "Just now", "刚刚", "剛剛").to_string();
    }
    let minutes = delta_secs / 60;
    if minutes < 60 {
        return match resolved_locale {
            locale::ResolvedLocale::ZhCn => format!("{minutes} 分钟前"),
            locale::ResolvedLocale::ZhTw => format!("{minutes} 分鐘前"),
            _ => format!("{minutes}m ago"),
        };
    }
    let hours = minutes / 60;
    if hours < 24 {
        return match resolved_locale {
            locale::ResolvedLocale::ZhCn => format!("{hours} 小时前"),
            locale::ResolvedLocale::ZhTw => format!("{hours} 小時前"),
            _ => format!("{hours}h ago"),
        };
    }
    let Some(dt) = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(timestamp_ms)
        .map(|dt| dt.with_timezone(&chrono::Local))
    else {
        return String::new();
    };
    match resolved_locale {
        locale::ResolvedLocale::ZhCn | locale::ResolvedLocale::ZhTw => {
            dt.format("%-m月%-d日").to_string()
        }
        _ => dt.format("%b %-d").to_string(),
    }
}

fn html_canvas_preview_aspect_ratio(
    width: Option<u32>,
    height: Option<u32>,
    preferred_height_px: Option<u32>,
) -> f32 {
    if let (Some(w), Some(h)) = (width, height)
        && w > 0
        && h > 0
    {
        return (w as f32 / h as f32).clamp(0.75, 3.6);
    }
    if let Some(pref_h) = preferred_height_px
        && pref_h > 0
    {
        return (900.0 / pref_h as f32).clamp(1.0, 2.8);
    }
    16.0 / 10.0
}

#[derive(Debug)]
enum UiSurfaceWriteStage {
    Directory,
    File,
}

fn ensure_private_ui_surface_dir(dir: &Path) -> std::io::Result<()> {
    if dir.as_os_str().is_empty() || dir == Path::new(".") {
        return Ok(());
    }
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder.create(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        if let Ok(meta) = std::fs::symlink_metadata(dir)
            && meta.file_type().is_dir()
        {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
    }
    Ok(())
}

fn create_unique_private_ui_surface_temp(
    path: &Path,
    file_name: &str,
    seq_counter: &AtomicU64,
) -> std::io::Result<(PathBuf, std::fs::File)> {
    let pid = std::process::id();
    for _ in 0..MAX_UI_SURFACE_TEMP_ATTEMPTS {
        let seq = seq_counter.fetch_add(1, Ordering::Relaxed);
        let candidate = path.with_file_name(format!(".{file_name}.tmp.{pid}.{seq}"));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        match options.open(&candidate) {
            Ok(file) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt as _;
                    if let Err(error) = file.set_permissions(std::fs::Permissions::from_mode(0o600))
                    {
                        drop(file);
                        let _ = std::fs::remove_file(&candidate);
                        return Err(error);
                    }
                }
                return Ok((candidate, file));
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }

    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        format!(
            "failed to allocate unique temporary UI surface file for {}",
            path.display()
        ),
    ))
}

fn rename_ui_surface_file_replacing(from: &Path, to: &Path) -> std::io::Result<()> {
    match std::fs::rename(from, to) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::PermissionDenied
            ) && std::fs::symlink_metadata(to).is_ok_and(|meta| !meta.is_dir()) =>
        {
            std::fs::remove_file(to)?;
            std::fs::rename(from, to)
        }
        Err(error) => Err(error),
    }
}

fn write_ui_surface_file_atomic_with_seq(
    path: &Path,
    bytes: &[u8],
    seq_counter: &AtomicU64,
) -> std::io::Result<()> {
    use std::io::Write as _;

    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy())
        .filter(|name| !name.is_empty())
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "UI surface file path must include a file name",
            )
        })?;
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        ensure_private_ui_surface_dir(parent)?;
    }
    let (tmp_path, mut file) =
        create_unique_private_ui_surface_temp(path, &file_name, seq_counter)?;
    let write_result = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(error) = write_result {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(error);
    }
    if let Err(error) = rename_ui_surface_file_replacing(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(error);
    }
    Ok(())
}

fn write_ui_surface_file_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_ui_surface_file_atomic_with_seq(path, bytes, &UI_SURFACE_FILE_TEMP_SEQ)
}

fn write_private_ui_surface_artifact(
    preview_dir: &Path,
    subdir: Option<&str>,
    file_name: &str,
    bytes: &[u8],
) -> Result<PathBuf, (UiSurfaceWriteStage, std::io::Error)> {
    ensure_private_ui_surface_dir(preview_dir)
        .map_err(|error| (UiSurfaceWriteStage::Directory, error))?;
    let target_dir = match subdir {
        Some(child) => {
            let dir = preview_dir.join(child);
            ensure_private_ui_surface_dir(&dir)
                .map_err(|error| (UiSurfaceWriteStage::Directory, error))?;
            dir
        }
        None => preview_dir.to_path_buf(),
    };
    let path = target_dir.join(file_name);
    write_ui_surface_file_atomic(&path, bytes)
        .map_err(|error| (UiSurfaceWriteStage::File, error))?;
    Ok(path)
}

pub(super) enum UiSurfaceInputEntity {
    Single(Entity<InputState>),
    Multi(Entity<TextareaState>),
}

pub(super) struct UiSurfaceSelectionEntry {
    handle: TextSelectionHandle,
    last_text: SharedString,
    _refresh: Subscription,
}

pub(super) struct UiSurfaceSelectionHandles {
    revision: u32,
    entries: BTreeMap<String, UiSurfaceSelectionEntry>,
}

impl UiSurfaceSelectionHandles {
    fn new(revision: u32) -> Self {
        Self {
            revision,
            entries: BTreeMap::new(),
        }
    }
}

#[derive(Clone)]
struct UiSurfaceMenuContext {
    resolved: ResolvedUiSurface,
    timestamp_ms: Option<i64>,
    row_is_live_view: bool,
    can_export_png: bool,
}

/// Authoritative Markdown text for copying an Agent UI surface.
///
/// Prefers `surface.fallback_markdown`, falling back to rendering the
/// declarative spec when `fallback_markdown` is empty, and finally to the
/// card's title and subtitle.
pub(super) fn ui_surface_copy_markdown(surface: &UiSurfacePayload) -> String {
    if !surface.fallback_markdown.trim().is_empty() {
        return surface.fallback_markdown.clone();
    }
    if let Some(spec) = surface.spec.as_ref() {
        let rendered =
            vibex_core::render_fallback_markdown(&surface.title, surface.subtitle.as_deref(), spec);
        if !rendered.trim().is_empty() {
            return rendered;
        }
    }
    let title = surface.title.trim();
    match surface
        .subtitle
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(subtitle) if !title.is_empty() => format!("{title}\n{subtitle}"),
        Some(subtitle) => subtitle.to_string(),
        None => surface.title.clone(),
    }
}

fn selectable_text_element(
    id: impl Into<ElementId>,
    handle: Option<TextSelectionHandle>,
    text: impl Into<SharedString>,
) -> AnyElement {
    let text = text.into();
    if text.is_empty() {
        return div().into_any_element();
    }
    match handle {
        Some(handle) => SelectableText::with_handle(id, handle, text)
            .in_paint_order()
            .into_any_element(),
        None => SelectableText::new(id, text)
            .in_paint_order()
            .into_any_element(),
    }
}

#[derive(Clone)]
pub(super) enum UiSurfaceSnapshotEntry {
    Loading,
    Ready {
        image: Arc<Image>,
        png_bytes: Vec<u8>,
        cache_path: Option<String>,
        width: Option<u32>,
        height: Option<u32>,
    },
    Failed,
}

fn parse_png_dimensions(bytes: &[u8]) -> (Option<u32>, Option<u32>) {
    const PNG_SIG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    if bytes.len() < 24 || bytes[..8] != PNG_SIG || &bytes[12..16] != b"IHDR" {
        return (None, None);
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    if width == 0 || height == 0 {
        (None, None)
    } else {
        (Some(width), Some(height))
    }
}

pub(super) fn should_auto_activate_inline_ui_surface(
    latest_timestamp_ms: Option<i64>,
    app_started_at_ms: i64,
    inline_browser_capable: bool,
    already_auto_activated: bool,
) -> bool {
    inline_browser_capable
        && !already_auto_activated
        && latest_timestamp_ms.is_some_and(|ts| ts >= app_started_at_ms)
}

impl VibexWorkbench {
    pub(super) fn ui_surface_input_key(surface_id: &str, state_key: &str) -> String {
        format!("{surface_id}:{state_key}")
    }

    fn prepare_ui_surface_selection_handles(&mut self, surface_id: &str, revision: u32) {
        if !self.ui_surface_selection_handles.contains_key(surface_id) {
            while self.ui_surface_selection_handles.len() >= MAX_UI_SURFACE_SELECTION_SURFACES {
                if self.ui_surface_selection_handles.pop_first().is_none() {
                    break;
                }
            }
        }
        let slot = self
            .ui_surface_selection_handles
            .entry(surface_id.to_string())
            .or_insert_with(|| UiSurfaceSelectionHandles::new(revision));
        if slot.revision != revision {
            slot.entries.clear();
            slot.revision = revision;
        }
    }

    fn ui_surface_selection_handle(
        &mut self,
        surface_id: &str,
        revision: u32,
        slot_key: &str,
        text: &SharedString,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> TextSelectionHandle {
        self.prepare_ui_surface_selection_handles(surface_id, revision);
        let entries = &mut self
            .ui_surface_selection_handles
            .entry(surface_id.to_string())
            .or_insert_with(|| UiSurfaceSelectionHandles::new(revision))
            .entries;
        if let Some(entry) = entries.get_mut(slot_key) {
            if entry.last_text != *text {
                entry.handle.set_fallback_copy_text(text.as_str(), cx);
                entry.last_text = text.clone();
            }
            return entry.handle.clone();
        }
        let handle = TextSelectionHandle::new(text.as_str(), cx);
        let refresh = handle.refresh_window_on_change(window, cx);
        entries.insert(
            slot_key.to_string(),
            UiSurfaceSelectionEntry {
                handle: handle.clone(),
                last_text: text.clone(),
                _refresh: refresh,
            },
        );
        handle
    }

    fn ui_surface_selectable_text(
        &mut self,
        surface_id: &str,
        revision: u32,
        slot_key: impl AsRef<str>,
        text: impl Into<SharedString>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let text = text.into();
        if text.is_empty() {
            return div().into_any_element();
        }
        let slot_key = slot_key.as_ref();
        let handle =
            self.ui_surface_selection_handle(surface_id, revision, slot_key, &text, window, cx);
        selectable_text_element(
            SharedString::from(format!("ui-sel:{surface_id}:{slot_key}")),
            Some(handle),
            text,
        )
    }

    pub(super) fn ui_surface_has_selection(&self, surface_id: &str, cx: &gpui::App) -> bool {
        self.ui_surface_selection_handles
            .get(surface_id)
            .is_some_and(|surface| {
                surface.entries.values().any(|entry| {
                    entry.handle.snapshot(cx).is_some() || entry.handle.has_local_selection(cx)
                })
            })
    }

    fn ui_surface_selected_text(
        &self,
        surface_id: &str,
        window: &mut Window,
        cx: &mut gpui::App,
    ) -> Option<String> {
        if !TextSelection::has_selection(window, cx)
            || !self.ui_surface_has_selection(surface_id, cx)
        {
            return None;
        }
        let text = TextSelection::selected_text(window, cx);
        (!text.trim().is_empty()).then_some(text)
    }

    fn build_ui_surface_context_menu(
        &mut self,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut gpui::App,
        entity: WeakEntity<Self>,
        context: UiSurfaceMenuContext,
    ) -> PopupMenu {
        let surface = &context.resolved.payload;
        let surface_id = surface.surface_id.to_string();
        let full_markdown = ui_surface_copy_markdown(surface);

        if let Some(selected) = self.ui_surface_selected_text(&surface_id, window, cx) {
            let session_id = self.timeline.session_id.clone();
            let mut menu = self.build_selection_context_menu(
                menu,
                entity,
                session_id,
                SelectionMenuContext {
                    text: selected,
                    markdown: None,
                },
            );
            if !full_markdown.trim().is_empty() {
                let copy_full = full_markdown;
                menu = menu.separator().item(
                    PopupMenuItem::new(locale::text(
                        "Copy Full Content",
                        "复制完整内容",
                        "複製完整內容",
                    ))
                    .icon(IconName::Copy)
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy_full.clone()));
                    }),
                );
            }
            return menu;
        }

        let origin_label = if surface.origin_label.trim().is_empty() {
            match surface.mode {
                UiSurfaceMode::McpApp => {
                    locale::text("MCP App", "MCP 应用", "MCP 應用").to_string()
                }
                UiSurfaceMode::Html => {
                    locale::text("Agent Canvas", "Agent 画布", "Agent 畫布").to_string()
                }
                UiSurfaceMode::Spec => {
                    locale::text("Agent UI", "Agent 界面", "Agent 介面").to_string()
                }
            }
        } else {
            surface.origin_label.clone()
        };
        let mut header = origin_label;
        if let Some(timestamp) = context.timestamp_ms {
            let formatted = format_timeline_hover_time(timestamp, self.resolved_locale());
            if !formatted.is_empty() {
                header.push_str(" · ");
                header.push_str(&formatted);
            }
        }

        let mut menu = menu
            .min_w(px(220.0))
            .max_w(px(320.0))
            .item(PopupMenuItem::label(header))
            .separator();

        if matches!(surface.mode, UiSurfaceMode::Html | UiSurfaceMode::McpApp) {
            if context.row_is_live_view {
                let preview_entity = entity.clone();
                let preview_surface = surface.clone();
                menu = menu.item(
                    PopupMenuItem::new(locale::text("Side Preview", "右侧预览", "右側預覽"))
                        .icon(Icon::default().path("icons/vibex/sidebar-right.svg"))
                        .on_click(move |_, window, cx| {
                            let surface = preview_surface.clone();
                            let _ = preview_entity.update(cx, |this, cx| {
                                this.open_ui_surface_in_preview(surface, window, cx);
                            });
                        }),
                );

                let ext_entity = entity.clone();
                let ext_surface = surface.clone();
                menu = menu.item(
                    PopupMenuItem::new(locale::text("Open External", "外部打开", "外部開啟"))
                        .icon(IconName::Globe)
                        .on_click(move |_, _, cx| {
                            let surface = ext_surface.clone();
                            let _ = ext_entity.update(cx, |this, cx| {
                                this.open_ui_surface_external(surface, cx);
                            });
                        }),
                );

                let quote_entity = entity.clone();
                let quote_surface = surface.clone();
                menu = menu.separator().item(
                    PopupMenuItem::new(locale::text(
                        "Quote in Composer",
                        "引用到输入框",
                        "引用到輸入框",
                    ))
                    .icon(Icon::default().path("icons/vibex/corner-down-right.svg"))
                    .on_click(move |_, window, cx| {
                        let surface = quote_surface.clone();
                        let _ = quote_entity.update(cx, |this, cx| {
                            this.quote_ui_surface(&surface, window, cx);
                        });
                    }),
                );

                let pin_entity = entity.clone();
                let pin_surface = surface.clone();
                let is_pinned = surface.pinned;
                menu = menu.item(
                    PopupMenuItem::new(if is_pinned {
                        locale::text("Unpin", "取消置顶", "取消釘選")
                    } else {
                        locale::text("Pin to Top", "置顶到会话顶部", "釘選到會話頂部")
                    })
                    .icon(if is_pinned {
                        IconName::StarFill
                    } else {
                        IconName::Star
                    })
                    .on_click(move |_, _, cx| {
                        let surface = pin_surface.clone();
                        let _ = pin_entity.update(cx, |this, cx| {
                            this.toggle_ui_surface_pin(surface, !is_pinned, cx);
                        });
                    }),
                );

                let copy_html_entity = entity.clone();
                let copy_html_surface = surface.clone();
                menu = menu.separator().item(
                    PopupMenuItem::new(locale::text("Copy HTML", "复制源码", "複製原始碼"))
                        .icon(IconName::Copy)
                        .on_click(move |_, _, cx| {
                            let surface = copy_html_surface.clone();
                            let _ = copy_html_entity.update(cx, |this, cx| {
                                this.copy_ui_surface_html_source(surface, cx);
                            });
                        }),
                );

                let export_html_entity = entity.clone();
                let export_html_surface = surface.clone();
                menu = menu.item(
                    PopupMenuItem::new(locale::text("Export HTML", "导出 HTML", "匯出 HTML"))
                        .icon(Icon::default().path("icons/vibex/download.svg"))
                        .on_click(move |_, _, cx| {
                            let surface = export_html_surface.clone();
                            let _ = export_html_entity.update(cx, |this, cx| {
                                this.export_ui_surface_html(surface, cx);
                            });
                        }),
                );

                if context.can_export_png {
                    let png_entity = entity.clone();
                    let png_surface = surface.clone();
                    menu = menu.item(
                        PopupMenuItem::new(locale::text("Export PNG", "导出 PNG", "匯出 PNG"))
                            .icon(IconName::File)
                            .on_click(move |_, _, cx| {
                                let surface = png_surface.clone();
                                let _ = png_entity.update(cx, |this, cx| {
                                    this.export_ui_surface_png(surface, cx);
                                });
                            }),
                    );
                }
            }
            if !full_markdown.trim().is_empty() {
                let copy_summary = full_markdown;
                menu = menu.item(
                    PopupMenuItem::new(locale::text("Copy Summary", "复制摘要", "複製摘要"))
                        .icon(IconName::Copy)
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy_summary.clone()));
                        }),
                );
            }
            return menu;
        }

        if !full_markdown.trim().is_empty() {
            let copy_md = full_markdown.clone();
            menu = menu.item(
                PopupMenuItem::new(locale::text("Copy", "复制", "複製"))
                    .icon(IconName::Copy)
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy_md.clone()));
                    }),
            );

            let plain_text = crate::markdown::plain_text(&full_markdown);
            if !plain_text.trim().is_empty() && plain_text.trim() != full_markdown.trim() {
                menu = menu.item(
                    PopupMenuItem::new(locale::text(
                        "Copy as Plain Text",
                        "复制为纯文本",
                        "複製為純文字",
                    ))
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(plain_text.clone()));
                    }),
                );
            }
        }

        if let Some(spec) = surface.spec.as_ref()
            && let Ok(pretty_json) = serde_json::to_string_pretty(spec)
        {
            menu = menu.item(
                PopupMenuItem::new(locale::text("Copy JSON", "复制 JSON", "複製 JSON")).on_click(
                    move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(pretty_json.clone()));
                    },
                ),
            );
        }

        if context.row_is_live_view {
            let quote_entity = entity.clone();
            let quote_surface = surface.clone();
            menu = menu.item(
                PopupMenuItem::new(locale::text(
                    "Quote in Composer",
                    "引用到输入框",
                    "引用到輸入框",
                ))
                .on_click(move |_, window, cx| {
                    let surface = quote_surface.clone();
                    let _ = quote_entity.update(cx, |this, cx| {
                        this.quote_ui_surface(&surface, window, cx);
                    });
                }),
            );
        }

        let is_settled = context.resolved.collapsed_by_default();
        let expanded = self
            .ui_surface_forms
            .get(&surface_id)
            .is_some_and(|form| form.expanded_after_settled);
        let show_raw_json = self
            .ui_surface_forms
            .get(&surface_id)
            .is_some_and(|form| form.show_raw_json);
        let can_toggle_json = surface.spec.is_some() && (!is_settled || expanded);

        if context.row_is_live_view || can_toggle_json || is_settled {
            menu = menu.separator();
        }

        if context.row_is_live_view {
            let pin_entity = entity.clone();
            let pin_surface = surface.clone();
            let is_pinned = surface.pinned;
            menu = menu.item(
                PopupMenuItem::new(if is_pinned {
                    locale::text("Unpin", "取消置顶", "取消釘選")
                } else {
                    locale::text("Pin to Top", "置顶到会话顶部", "釘選到會話頂部")
                })
                .icon(if is_pinned {
                    IconName::StarFill
                } else {
                    IconName::Star
                })
                .on_click(move |_, _, cx| {
                    let surface = pin_surface.clone();
                    let _ = pin_entity.update(cx, |this, cx| {
                        this.toggle_ui_surface_pin(surface, !is_pinned, cx);
                    });
                }),
            );
        }

        if can_toggle_json {
            let toggle_json_entity = entity.clone();
            let toggle_json_id = surface_id.clone();
            menu = menu.item(
                PopupMenuItem::new(if show_raw_json {
                    locale::text("Show Card", "查看卡片", "查看卡片")
                } else {
                    locale::text("Show Raw JSON", "查看 JSON", "查看 JSON")
                })
                .on_click(move |_, _, cx| {
                    let sid = toggle_json_id.clone();
                    let _ = toggle_json_entity.update(cx, |this, cx| {
                        let entry = this.ui_surface_forms.entry(sid.clone()).or_default();
                        entry.show_raw_json = !entry.show_raw_json;
                        this.invalidate_ui_surface_turn_measurement(&sid);
                        cx.notify();
                    });
                }),
            );
        }

        if is_settled {
            let toggle_expand_entity = entity.clone();
            let toggle_expand_id = surface_id;
            menu = menu.item(
                PopupMenuItem::new(if expanded {
                    locale::text("Collapse Card", "收起卡片", "收起卡片")
                } else {
                    locale::text("Expand Card", "展开卡片", "展開卡片")
                })
                .on_click(move |_, _, cx| {
                    let sid = toggle_expand_id.clone();
                    let _ = toggle_expand_entity.update(cx, |this, cx| {
                        let entry = this.ui_surface_forms.entry(sid.clone()).or_default();
                        entry.expanded_after_settled = !expanded;
                        this.invalidate_ui_surface_turn_measurement(&sid);
                        cx.notify();
                    });
                }),
            );
        }

        menu
    }

    pub(super) fn resolved_ui_surfaces_cached(
        &self,
    ) -> std::rc::Rc<std::collections::BTreeMap<vibex_core::UiSurfaceId, ResolvedUiSurface>> {
        let timeline = self.active_timeline();
        let revision = timeline.revision;
        let item_count = timeline.items.len();
        if let Some(entry) = self.timeline_resolved_ui_surfaces_cache.borrow().as_ref()
            && entry.session_id == timeline.session_id
            && entry.revision == revision
            && entry.item_count == item_count
        {
            return entry.surfaces.clone();
        }
        let surfaces = std::rc::Rc::new(resolve_session_ui_surfaces(&timeline.items));
        *self.timeline_resolved_ui_surfaces_cache.borrow_mut() =
            Some(super::ResolvedUiSurfacesCacheEntry {
                session_id: timeline.session_id.clone(),
                revision,
                item_count,
                surfaces: surfaces.clone(),
            });
        surfaces
    }

    pub(super) fn ui_surface_in_resolved<'a>(
        &self,
        resolved: &'a std::collections::BTreeMap<vibex_core::UiSurfaceId, ResolvedUiSurface>,
        row: &TimelineRow,
    ) -> Option<&'a ResolvedUiSurface> {
        if let Some(surface_id_str) = row.id.strip_prefix("ui-surface:")
            && let Ok(surface_id) = vibex_core::UiSurfaceId::parse(surface_id_str.to_string())
            && let Some(entry) = resolved.get(&surface_id)
        {
            return Some(entry);
        }
        let item = self.timeline_row_latest_item(row)?;
        let TimelinePayload::UiSurface(surface) = &item.payload else {
            return None;
        };
        resolved.get(&surface.surface_id)
    }

    pub(super) fn ui_surface_for_row(&self, row: &TimelineRow) -> Option<ResolvedUiSurface> {
        let resolved = self.resolved_ui_surfaces_cached();
        if let Some(entry) = self.ui_surface_in_resolved(&resolved, row) {
            return Some(entry.clone());
        }
        let item = self.timeline_row_latest_item(row)?;
        let TimelinePayload::UiSurface(surface) = &item.payload else {
            return None;
        };
        Some(ResolvedUiSurface {
            effective_status: surface.status,
            payload: surface.clone(),
            action: None,
            latest_sequence: item.sequence,
        })
    }

    fn ui_surface_latest_timestamp_ms(&self, resolved: &ResolvedUiSurface) -> Option<i64> {
        self.active_timeline()
            .items
            .iter()
            .rev()
            .find(|item| item.sequence == resolved.latest_sequence)
            .map(|item| item.timestamp_ms)
    }

    pub(super) fn inline_html_canvas_height(&self, surface: &UiSurfacePayload) -> f32 {
        let raw_height = self
            .ui_surface_measured_heights
            .get(surface.surface_id.as_str())
            .copied()
            .or_else(|| {
                surface
                    .html_meta
                    .as_ref()
                    .and_then(|meta| meta.preferred_height_px)
            })
            .unwrap_or(480);
        raw_height.clamp(240, 960) as f32
    }

    pub(super) fn estimated_ui_surface_height(
        &self,
        row: &TimelineRow,
        surface: &UiSurfacePayload,
    ) -> f32 {
        let resolved = self.ui_surface_for_row(row);
        let settled = resolved
            .as_ref()
            .map(ResolvedUiSurface::collapsed_by_default)
            .unwrap_or_else(|| surface.status.is_terminal());
        let expanded = self
            .ui_surface_forms
            .get(surface.surface_id.as_str())
            .is_some_and(|form| form.expanded_after_settled);
        if settled && !expanded {
            return 44.0;
        }
        if matches!(surface.mode, UiSurfaceMode::Html | UiSurfaceMode::McpApp) {
            let surface_id = surface.surface_id.as_str();
            let auto_key = format!("{surface_id}:{}", surface.revision);
            let latest_ts = resolved
                .as_ref()
                .and_then(|entry| self.ui_surface_latest_timestamp_ms(entry));
            let will_show_inline = self.ui_surface_inline_activated.contains(surface_id)
                || should_auto_activate_inline_ui_surface(
                    latest_ts,
                    self.app_started_at_ms,
                    true,
                    self.ui_surface_auto_activated.contains(&auto_key),
                );
            if will_show_inline {
                return self.effective_inline_html_canvas_height(surface) + 112.0;
            }
            let has_snapshot = surface
                .html_meta
                .as_ref()
                .and_then(|meta| meta.snapshot_artifact_id.as_ref())
                .is_some();
            return if has_snapshot { 364.0 } else { 156.0 };
        }
        let node_count = surface
            .spec
            .as_ref()
            .map(UiSpecDocument::node_count)
            .unwrap_or(2);
        let field_count = surface
            .spec
            .as_ref()
            .map(UiSpecDocument::input_field_count)
            .unwrap_or(0);
        (110.0 + (node_count as f32 * 24.0) + (field_count as f32 * 36.0)).clamp(120.0, 560.0)
    }

    fn ensure_ui_surface_form(
        &mut self,
        surface: &UiSurfacePayload,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let surface_id = surface.surface_id.to_string();
        let entry = self
            .ui_surface_forms
            .entry(surface_id.clone())
            .or_insert_with(|| UiSurfaceFormState::from_spec(surface.spec.as_ref()));
        if let Some(spec) = &surface.spec {
            entry.sync_defaults_from_spec(spec);
            let mut text_inputs = Vec::new();
            collect_text_inputs(&spec.root, &mut text_inputs);
            for (state_key, placeholder, multiline) in text_inputs {
                let key = Self::ui_surface_input_key(&surface_id, &state_key);
                if self.ui_surface_inputs.contains_key(&key) {
                    continue;
                }
                let initial = self
                    .ui_surface_forms
                    .get(&surface_id)
                    .map(|form| form.string_value(&state_key))
                    .unwrap_or_default();
                let placeholder_text = placeholder.unwrap_or_default();
                let input = if multiline {
                    UiSurfaceInputEntity::Multi(cx.new(|cx| {
                        let mut state = TextareaState::new(window, cx)
                            .auto_grow(2, 6)
                            .placeholder(placeholder_text);
                        if !initial.is_empty() {
                            state.set_value(initial, window, cx);
                        }
                        state
                    }))
                } else {
                    UiSurfaceInputEntity::Single(cx.new(|cx| {
                        let mut state = InputState::new(window, cx).placeholder(placeholder_text);
                        if !initial.is_empty() {
                            state.set_value(initial, window, cx);
                        }
                        state
                    }))
                };
                self.ui_surface_inputs.insert(key, input);
            }
        }
    }

    pub(super) fn submit_ui_surface(
        &mut self,
        surface: UiSurfacePayload,
        action_id: Option<String>,
        label: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.agent_action_pending {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(session_id) = self.selected_session_id.clone() else {
            return;
        };
        let surface_id = surface.surface_id.to_string();
        // Sync current text inputs into the shared form state.
        let mut live_text_values: Vec<(String, String)> = Vec::new();
        if let Some(spec) = &surface.spec {
            let mut text_inputs = Vec::new();
            collect_text_inputs(&spec.root, &mut text_inputs);
            for (state_key, _, _) in text_inputs {
                let key = Self::ui_surface_input_key(&surface_id, &state_key);
                if let Some(input) = self.ui_surface_inputs.get(&key) {
                    let value = match input {
                        UiSurfaceInputEntity::Single(entity) => entity.read(cx).value().to_string(),
                        UiSurfaceInputEntity::Multi(entity) => entity.read(cx).value().to_string(),
                    };
                    live_text_values.push((state_key, value));
                }
            }
        }
        let form = self
            .ui_surface_forms
            .entry(surface_id.clone())
            .or_insert_with(|| UiSurfaceFormState::from_spec(surface.spec.as_ref()));
        for (state_key, value) in live_text_values {
            form.set_string(state_key, value);
        }
        if let Some(spec) = &surface.spec
            && let Err(message) = form.validate(spec)
        {
            self.agent_error = Some(message);
            cx.notify();
            return;
        }
        let request = form.build_submit_request(session_id, &surface, action_id, label, None);
        form.submitting = true;
        self.agent_action_pending = true;
        let generation = self.session_generation;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .submit_ui_surface(MutationRequest::new(request))
                .await
        });
        self.agent_action_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.agent_action_pending = false;
                    if let Some(form) = this.ui_surface_forms.get_mut(&surface_id) {
                        form.submitting = false;
                    }
                    if this.session_generation != generation {
                        return;
                    }
                    match outcome {
                        Ok(Ok(_)) => {
                            let prefix = format!("{surface_id}:");
                            this.ui_surface_inputs
                                .retain(|key, _| !key.starts_with(&prefix));
                        }
                        Ok(Err(error)) => {
                            let message = format!("{}: {}", error.code, error.message);
                            if let Some(form) = this.ui_surface_forms.get_mut(&surface_id) {
                                form.submit_error = Some(message.clone());
                            }
                            this.agent_error = Some(message);
                        }
                        Err(error) => {
                            this.agent_error = Some(error.to_string());
                        }
                    }
                    cx.notify();
                });
            },
        ));
        cx.notify();
    }

    pub(super) fn dismiss_ui_surface(
        &mut self,
        surface: UiSurfacePayload,
        reason: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.agent_action_pending {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(session_id) = self.selected_session_id.clone() else {
            return;
        };
        let surface_id = surface.surface_id.to_string();
        let request = DismissUiSurfaceRequest {
            session_id,
            surface_id: surface.surface_id.clone(),
            revision: surface.revision,
            reason,
            actor_device_id: None,
        };
        self.agent_action_pending = true;
        let generation = self.session_generation;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .dismiss_ui_surface(MutationRequest::new(request))
                .await
        });
        self.agent_action_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.agent_action_pending = false;
                    if this.session_generation != generation {
                        return;
                    }
                    match outcome {
                        Ok(Ok(_)) => {
                            let prefix = format!("{surface_id}:");
                            this.ui_surface_inputs
                                .retain(|key, _| !key.starts_with(&prefix));
                        }
                        Ok(Err(error)) => {
                            this.agent_error = Some(format!("{}: {}", error.code, error.message));
                        }
                        Err(error) => {
                            this.agent_error = Some(error.to_string());
                        }
                    }
                    cx.notify();
                });
            },
        ));
        cx.notify();
    }

    fn ui_surface_preview_dir(&self) -> PathBuf {
        let base = self
            .config
            .as_ref()
            .map(|config| config.home_dir.clone())
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".vibex")))
            .unwrap_or_else(|| PathBuf::from(".vibex"));
        base.join("ui-surface-preview")
    }

    fn ui_surface_safe_filename(surface_id: &str) -> String {
        let safe: String = surface_id
            .chars()
            .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '_' || *ch == '-')
            .take(64)
            .collect();
        if safe.is_empty() {
            "surface".to_string()
        } else {
            safe
        }
    }

    pub(super) fn write_ui_surface_preview_html(
        &self,
        surface_id: &str,
        html: &str,
    ) -> Result<PathBuf, String> {
        let dir = self.ui_surface_preview_dir();
        let filename = format!("{}.html", Self::ui_surface_safe_filename(surface_id));
        let normalized = normalize_legacy_sandbox_html(html);
        write_private_ui_surface_artifact(&dir, None, &filename, normalized.as_bytes()).map_err(
            |(stage, err)| match stage {
                UiSurfaceWriteStage::Directory => {
                    format!("failed to prepare preview directory: {err}")
                }
                UiSurfaceWriteStage::File => format!("failed to write preview HTML: {err}"),
            },
        )
    }

    pub(super) fn insert_ui_surface_html_cache(&mut self, cache_key: String, html: String) {
        const MAX_UI_SURFACE_HTML_CACHE: usize = 16;
        if !self.ui_surface_html_cache.contains_key(&cache_key) {
            while self.ui_surface_html_cache.len() >= MAX_UI_SURFACE_HTML_CACHE {
                if self.ui_surface_html_cache.pop_first().is_none() {
                    break;
                }
            }
        }
        self.ui_surface_html_cache.insert(cache_key, html);
    }

    fn insert_ui_surface_snapshot_cache(
        &mut self,
        cache_key: String,
        entry: UiSurfaceSnapshotEntry,
    ) {
        const MAX_UI_SURFACE_SNAPSHOT_CACHE: usize = 12;
        if !self.ui_surface_snapshots.contains_key(&cache_key) {
            while self.ui_surface_snapshots.len() >= MAX_UI_SURFACE_SNAPSHOT_CACHE {
                if self.ui_surface_snapshots.pop_first().is_none() {
                    break;
                }
            }
        }
        self.ui_surface_snapshots.insert(cache_key, entry);
    }

    fn write_ui_surface_snapshot_cache_png(
        &self,
        surface_id: &str,
        revision: u32,
        png_bytes: &[u8],
    ) -> Option<String> {
        let dir = self.ui_surface_preview_dir();
        let filename = format!(
            "{}-r{revision}.png",
            Self::ui_surface_safe_filename(surface_id)
        );
        let path = write_private_ui_surface_artifact(&dir, Some("snapshots"), &filename, png_bytes)
            .ok()?;
        Some(path.to_string_lossy().to_string())
    }

    fn record_ui_surface_error(&mut self, for_bot: bool, message: String) {
        if for_bot {
            self.bot_shell.set_action_error(message);
        } else {
            self.agent_error = Some(message);
        }
    }

    pub(super) fn resolve_ui_surface_workspace_id(
        &self,
        session_id: &vibex_core::VibexSessionId,
        bot_id: Option<&vibex_core::BotId>,
    ) -> Option<vibex_core::WorkspaceId> {
        self.registered_session(session_id.as_str())
            .map(|session| session.workspace_id.clone())
            .or_else(|| {
                bot_id.and_then(|bid| {
                    self.bot_shell
                        .bots
                        .iter()
                        .find(|bot| &bot.id == bid)
                        .map(|bot| bot.home_workspace_id.clone())
                })
            })
            .or_else(|| {
                self.selected_session()
                    .map(|session| session.workspace_id.clone())
            })
            .or_else(|| self.workspaces.first().map(|(_, ws)| ws.id.clone()))
    }

    fn ensure_ui_surface_snapshot_loaded(
        &mut self,
        surface: &UiSurfacePayload,
        cx: &mut Context<Self>,
    ) {
        let Some(session_id) = self.selected_session_id.clone() else {
            return;
        };
        self.ensure_ui_surface_snapshot_loaded_for(&session_id, surface, cx);
    }

    pub(super) fn ensure_ui_surface_snapshot_loaded_for(
        &mut self,
        session_id: &vibex_core::VibexSessionId,
        surface: &UiSurfacePayload,
        cx: &mut Context<Self>,
    ) {
        let has_snapshot = surface
            .html_meta
            .as_ref()
            .and_then(|meta| meta.snapshot_artifact_id.as_ref())
            .is_some();
        if !has_snapshot {
            return;
        }
        let cache_key = format!("{}:{}", surface.surface_id, surface.revision);
        if self.ui_surface_snapshots.contains_key(&cache_key) {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.insert_ui_surface_snapshot_cache(cache_key.clone(), UiSurfaceSnapshotEntry::Loading);

        let surface_id_str = surface.surface_id.to_string();
        let revision = surface.revision;
        let request = ReadUiSurfaceSnapshotRequest {
            session_id: session_id.clone(),
            surface_id: surface.surface_id.clone(),
            revision: Some(revision),
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.agent().read_ui_surface_snapshot(request).await
        });
        cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    let entry = match outcome {
                        Ok(Ok(response)) => BASE64_STANDARD
                            .decode(response.png_base64.as_bytes())
                            .ok()
                            .filter(|bytes| !bytes.is_empty())
                            .map(|png_bytes| {
                                let cache_path = this.write_ui_surface_snapshot_cache_png(
                                    &surface_id_str,
                                    revision,
                                    &png_bytes,
                                );
                                let (width, height) = parse_png_dimensions(&png_bytes);
                                let image = Arc::new(Image::from_bytes(
                                    ImageFormat::Png,
                                    png_bytes.clone(),
                                ));
                                UiSurfaceSnapshotEntry::Ready {
                                    image,
                                    png_bytes,
                                    cache_path,
                                    width,
                                    height,
                                }
                            })
                            .unwrap_or(UiSurfaceSnapshotEntry::Failed),
                        _ => UiSurfaceSnapshotEntry::Failed,
                    };
                    this.insert_ui_surface_snapshot_cache(cache_key, entry);
                    cx.notify();
                });
            },
        )
        .detach();
    }

    pub(super) fn open_ui_surface_in_preview(
        &mut self,
        surface: UiSurfacePayload,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session_id) = self.selected_session_id.clone() else {
            return;
        };
        self.open_ui_surface_in_preview_for(session_id, surface, None, window, cx);
    }

    pub(super) fn open_ui_surface_in_preview_for(
        &mut self,
        session_id: vibex_core::VibexSessionId,
        surface: UiSurfacePayload,
        bot_id: Option<vibex_core::BotId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let for_bot = bot_id.is_some();
        let workspace_id = self.resolve_ui_surface_workspace_id(&session_id, bot_id.as_ref());
        let preview_meta = UiSurfacePreviewMeta {
            session_id: session_id.clone(),
            workspace_id,
            surface_id: surface.surface_id.clone(),
            revision: surface.revision,
            mode: surface.mode,
            title: surface.title.clone(),
            origin_label: if surface.origin_label.trim().is_empty() {
                match surface.mode {
                    UiSurfaceMode::McpApp => {
                        locale::text("MCP App", "MCP 应用", "MCP 應用").to_string()
                    }
                    UiSurfaceMode::Html => {
                        locale::text("Agent Canvas", "Agent 画布", "Agent 畫布").to_string()
                    }
                    UiSurfaceMode::Spec => {
                        locale::text("Agent UI", "Agent 界面", "Agent 介面").to_string()
                    }
                }
            } else {
                surface.origin_label.clone()
            },
            fallback_markdown: surface.fallback_markdown.clone(),
        };
        let is_dark = cx.theme().is_dark();
        let surface_id_str = surface.surface_id.to_string();
        let revision = surface.revision;
        let cache_key = format!(
            "{}:{}:{}",
            surface_id_str,
            revision,
            if is_dark { "dark" } else { "light" }
        );
        if let Some(html) = self.ui_surface_html_cache.get(&cache_key).cloned() {
            match self.write_ui_surface_preview_html(&surface_id_str, &html) {
                Ok(path) => {
                    self.code_workbench.update(cx, |workbench, cx| {
                        workbench.open_ui_surface_html_preview(path, preview_meta, window, cx);
                    });
                    self.reveal_code_preview(cx);
                }
                Err(error) => {
                    self.record_ui_surface_error(for_bot, error);
                    cx.notify();
                }
            }
            return;
        }

        let expected_session_id = session_id.clone();
        let request = ReadUiSurfaceHtmlRequest {
            session_id,
            surface_id: surface.surface_id.clone(),
            revision: Some(revision),
            dark_mode: Some(is_dark),
        };
        let generation = self.session_generation;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.agent().read_ui_surface_html(request).await
        });
        cx.spawn_in(window, async move |entity, cx| {
            let outcome = runner.await;
            let _ = entity.update_in(cx, |this, window, cx| {
                let still_active = if for_bot {
                    this.is_bot_stage_open()
                        && this.active_bot_direct_session_id().as_ref()
                            == Some(&expected_session_id)
                } else {
                    this.session_generation == generation
                };
                if !still_active {
                    return;
                }
                match outcome {
                    Ok(Ok(response)) => {
                        this.insert_ui_surface_html_cache(cache_key, response.html.clone());
                        match this.write_ui_surface_preview_html(&surface_id_str, &response.html) {
                            Ok(path) => {
                                this.code_workbench.update(cx, |workbench, cx| {
                                    workbench.open_ui_surface_html_preview(
                                        path,
                                        preview_meta.clone(),
                                        window,
                                        cx,
                                    );
                                });
                                this.reveal_code_preview(cx);
                            }
                            Err(error) => {
                                this.record_ui_surface_error(for_bot, error);
                            }
                        }
                    }
                    Ok(Err(error)) => {
                        this.record_ui_surface_error(
                            for_bot,
                            format!("{}: {}", error.code, error.message),
                        );
                    }
                    Err(error) => {
                        this.record_ui_surface_error(for_bot, error.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn toggle_ui_surface_pin(
        &mut self,
        surface: UiSurfacePayload,
        pinned: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(session_id) = self.selected_session_id.clone() else {
            return;
        };
        self.toggle_ui_surface_pin_for(session_id, surface, pinned, None, cx);
    }

    pub(super) fn toggle_ui_surface_pin_for(
        &mut self,
        session_id: vibex_core::VibexSessionId,
        surface: UiSurfacePayload,
        pinned: bool,
        bot_id: Option<vibex_core::BotId>,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let for_bot = bot_id.is_some();
        let expected_session_id = session_id.clone();
        let request = SetUiSurfacePinnedRequest {
            session_id,
            surface_id: surface.surface_id,
            pinned,
            actor_device_id: None,
        };
        let generation = self.session_generation;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .set_ui_surface_pinned(MutationRequest::new(request))
                .await
        });
        cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    let still_active = if for_bot {
                        this.bot_shell.bot_mode
                            && this.active_bot_direct_session_id().as_ref()
                                == Some(&expected_session_id)
                    } else {
                        this.session_generation == generation
                    };
                    if !still_active {
                        return;
                    }
                    match outcome {
                        Ok(Ok(_)) => {
                            if let Some(bid) = bot_id.clone() {
                                this.refresh_bot_detail(bid, cx);
                            }
                        }
                        Ok(Err(error)) => {
                            this.record_ui_surface_error(
                                for_bot,
                                format!("{}: {}", error.code, error.message),
                            );
                        }
                        Err(error) => {
                            this.record_ui_surface_error(for_bot, error.to_string());
                        }
                    }
                    cx.notify();
                });
            },
        )
        .detach();
    }

    pub(crate) fn quote_ui_surface_reference(
        &mut self,
        reference: UiSurfaceQuoteReference,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_bot_stage_open()
            && let Some(scope_key) = self.active_bot_composer_scope_key()
        {
            let excerpt = reference
                .selected_summary
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&reference.title)
                .to_string();
            self.bot_shell.reply_quote_seq = self.bot_shell.reply_quote_seq.wrapping_add(1).max(1);
            let seq = self.bot_shell.reply_quote_seq;
            self.bot_shell.pending_reply_quote = Some((seq, scope_key, reference.title, excerpt));
            cx.notify();
            return;
        }
        let attachment = format_ui_surface_quote_attachment(&reference);
        self.composer_attachment_serial = self.composer_attachment_serial.saturating_add(1);
        let serial = self.composer_attachment_serial;
        let marker = inline_composer_attachment_marker(serial);
        let inline_attachment = InlineComposerAttachment {
            attachment: ComposerAttachment {
                id: format!("ui-surface-quote:{serial}"),
                label: attachment.label,
                path: attachment.uri,
                mime_type: attachment.mime_type,
            },
            marker: marker.clone(),
        };
        self.composer_attachments.push(inline_attachment);
        let input = self.ensure_composer_input(window, cx);
        input.update(cx, |input, cx| {
            input.replace(inline_composer_attachment_insertion(&marker), window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    pub(super) fn quote_ui_surface(
        &mut self,
        surface: &UiSurfacePayload,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let form = self.ui_surface_forms.get(surface.surface_id.as_str());
        let reference = build_ui_surface_quote_reference(surface, form);
        self.quote_ui_surface_reference(reference, window, cx);
    }

    pub(super) fn reveal_ui_surface_in_timeline(
        &mut self,
        surface_id: &str,
        cx: &mut Context<Self>,
    ) {
        self.ui_surface_forms
            .entry(surface_id.to_string())
            .or_default()
            .expanded_after_settled = true;

        let target_row_id = format!("ui-surface:{surface_id}");
        let turns = self.conversation_turns_cached();
        let target = turns
            .iter()
            .enumerate()
            .rev()
            .find_map(|(turn_index, turn)| {
                let row = turn.process_rows.iter().rev().find(|row| {
                    row.kind == vibex_desktop_model::TimelineRowKind::UiSurface
                        && (row.id == target_row_id
                            || self.ui_surface_for_row(row).is_some_and(|resolved| {
                                resolved.payload.surface_id.as_str() == surface_id
                            }))
                })?;
                let item_id = row.item_ids.last()?.clone();
                Some((turn.id.clone(), turn_index, item_id))
            });

        if let Some((turn_id, turn_index, item_id)) = target {
            self.timeline_scroll_wheel_idle_task = None;
            self.timeline_follow.set_following_bottom(false);
            self.timeline_scroll_to_latest_pending = false;
            self.timeline_scroll_anchor_pending = false;
            self.pending_session_search_reveal_item_id = None;
            self.invalidate_timeline_turn_measurement(&turn_id);
            self.rebuild_timeline_sizes();
            self.pending_permission_reveal_item_id = Some(item_id);
            self.timeline_scroll.scroll_to_reveal_item(turn_index);
        }
        cx.notify();
    }

    pub(super) fn invalidate_ui_surface_turn_measurement(&mut self, surface_id: &str) {
        let target_row_id = format!("ui-surface:{surface_id}");
        let turns = self.conversation_turns_cached();
        let turn_id = turns.iter().rev().find_map(|turn| {
            let matches = turn.process_rows.iter().any(|row| {
                row.kind == vibex_desktop_model::TimelineRowKind::UiSurface
                    && (row.id == target_row_id
                        || self.ui_surface_for_row(row).is_some_and(|resolved| {
                            resolved.payload.surface_id.as_str() == surface_id
                        }))
            });
            matches.then(|| turn.id.clone())
        });
        if let Some(turn_id) = turn_id {
            self.invalidate_timeline_turn_measurement(&turn_id);
            self.rebuild_timeline_sizes();
        }
    }

    pub(super) fn render_pinned_ui_surfaces_strip(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let resolved = self.resolved_ui_surfaces_cached();
        let mut pinned: Vec<ResolvedUiSurface> = resolved
            .values()
            .filter(|surface| surface.payload.pinned)
            .cloned()
            .collect();
        if pinned.is_empty() {
            return None;
        }
        pinned.sort_by_key(|surface| surface.latest_sequence);
        Some(
            h_flex()
                .id("pinned-ui-surfaces-strip")
                .w_full()
                .flex_none()
                .items_center()
                .gap_2()
                .px_4()
                .py_1p5()
                .border_b_1()
                .border_color(cx.theme().border.opacity(0.75))
                .bg(cx.theme().secondary.opacity(0.42))
                .overflow_x_hidden()
                .child(
                    h_flex()
                        .flex_none()
                        .items_center()
                        .gap_1()
                        .text_xs()
                        .font_semibold()
                        .text_color(cx.theme().muted_foreground)
                        .child(
                            Icon::new(IconName::StarFill)
                                .size(px(11.0))
                                .text_color(cx.theme().warning),
                        )
                        .child(locale::text("Pinned", "已置顶", "已釘選")),
                )
                .children(pinned.into_iter().map(|entry| {
                    let surface = entry.payload;
                    let surface_id = surface.surface_id.to_string();
                    let is_mcp_app = surface.mode == UiSurfaceMode::McpApp;
                    let reveal_surface_id = surface_id.clone();
                    let unpin_surface = surface.clone();
                    let origin = if surface.origin_label.trim().is_empty() {
                        "UI".to_string()
                    } else {
                        surface.origin_label.clone()
                    };
                    let origin_color = if is_mcp_app {
                        cx.theme().primary
                    } else {
                        cx.theme().info
                    };
                    h_flex()
                        .id(format!("pinned-ui-chip:{surface_id}"))
                        .flex_none()
                        .items_center()
                        .gap_1p5()
                        .rounded_full()
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().background)
                        .pl_2()
                        .pr_1()
                        .py(px(2.0))
                        .child(
                            h_flex()
                                .id(format!("pinned-ui-open:{surface_id}"))
                                .items_center()
                                .gap_1p5()
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.reveal_ui_surface_in_timeline(&reveal_surface_id, cx);
                                }))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_medium()
                                        .text_color(origin_color)
                                        .child(origin),
                                )
                                .child(
                                    div()
                                        .max_w(px(180.0))
                                        .truncate()
                                        .text_xs()
                                        .font_medium()
                                        .text_color(cx.theme().foreground)
                                        .child(surface.title.clone()),
                                ),
                        )
                        .child(
                            Button::new(format!("pinned-ui-unpin:{surface_id}"))
                                .xsmall()
                                .ghost()
                                .icon(IconName::Close)
                                .tooltip(locale::text("Unpin", "取消置顶", "取消釘選"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_ui_surface_pin(unpin_surface.clone(), false, cx);
                                })),
                        )
                }))
                .into_any_element(),
        )
    }

    fn copy_ui_surface_html_source(&mut self, surface: UiSurfacePayload, cx: &mut Context<Self>) {
        let Some(session_id) = self.selected_session_id.clone() else {
            return;
        };
        self.copy_ui_surface_html_source_for(session_id, surface, false, cx);
    }

    pub(super) fn copy_ui_surface_html_source_for(
        &mut self,
        session_id: vibex_core::VibexSessionId,
        surface: UiSurfacePayload,
        for_bot: bool,
        cx: &mut Context<Self>,
    ) {
        let is_dark = self.effective_canvas_is_dark(surface.surface_id.as_str(), cx);
        if let Some(edited_html) = self.canvas_sandboxed_override_html(&surface, is_dark) {
            cx.write_to_clipboard(ClipboardItem::new_string(edited_html));
            if for_bot {
                self.bot_shell.copy_notice = Some(
                    locale::text(
                        "Copied HTML source",
                        "已复制 HTML 源码",
                        "已複製 HTML 原始碼",
                    )
                    .to_string(),
                );
                cx.notify();
            }
            return;
        }
        let cache_key = format!(
            "{}:{}:{}",
            surface.surface_id,
            surface.revision,
            if is_dark { "dark" } else { "light" }
        );
        if let Some(html) = self.ui_surface_html_cache.get(&cache_key).cloned() {
            cx.write_to_clipboard(ClipboardItem::new_string(html));
            if for_bot {
                self.bot_shell.copy_notice = Some(
                    locale::text(
                        "Copied HTML source",
                        "已复制 HTML 源码",
                        "已複製 HTML 原始碼",
                    )
                    .to_string(),
                );
                cx.notify();
            }
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let request = ReadUiSurfaceHtmlRequest {
            session_id,
            surface_id: surface.surface_id.clone(),
            revision: Some(surface.revision),
            dark_mode: Some(is_dark),
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.agent().read_ui_surface_html(request).await
        });
        cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| match outcome {
                    Ok(Ok(response)) => {
                        this.insert_ui_surface_html_cache(cache_key, response.html.clone());
                        cx.write_to_clipboard(ClipboardItem::new_string(response.html));
                        if for_bot {
                            this.bot_shell.copy_notice = Some(
                                locale::text(
                                    "Copied HTML source",
                                    "已复制 HTML 源码",
                                    "已複製 HTML 原始碼",
                                )
                                .to_string(),
                            );
                            cx.notify();
                        }
                    }
                    Ok(Err(error)) => {
                        this.record_ui_surface_error(
                            for_bot,
                            format!("{}: {}", error.code, error.message),
                        );
                        cx.notify();
                    }
                    Err(error) => {
                        this.record_ui_surface_error(for_bot, error.to_string());
                        cx.notify();
                    }
                });
            },
        )
        .detach();
    }

    fn write_and_reveal_ui_surface_png(
        &mut self,
        surface_id: &str,
        revision: u32,
        png_bytes: &[u8],
        for_bot: bool,
        cx: &mut Context<Self>,
    ) {
        let preview_dir = self.ui_surface_preview_dir();
        let filename = format!(
            "{}-r{}.png",
            Self::ui_surface_safe_filename(surface_id),
            revision
        );
        let export_path = match write_private_ui_surface_artifact(
            &preview_dir,
            Some("exports"),
            &filename,
            png_bytes,
        ) {
            Ok(path) => path,
            Err((stage, error)) => {
                let message = match stage {
                    UiSurfaceWriteStage::Directory => {
                        format!("failed to create export directory: {error}")
                    }
                    UiSurfaceWriteStage::File => {
                        format!("failed to export PNG snapshot: {error}")
                    }
                };
                self.record_ui_surface_error(for_bot, message);
                cx.notify();
                return;
            }
        };
        let _ = crate::platform::reveal_path_in_file_manager(&export_path);
        if for_bot {
            self.bot_shell.export_notice = Some(
                locale::text(
                    "Exported PNG snapshot",
                    "已导出 PNG 快照",
                    "已匯出 PNG 快照",
                )
                .to_string(),
            );
            cx.notify();
        }
    }

    fn export_ui_surface_png(&mut self, surface: UiSurfacePayload, cx: &mut Context<Self>) {
        let Some(session_id) = self.selected_session_id.clone() else {
            return;
        };
        self.export_ui_surface_png_for(session_id, surface, false, cx);
    }

    pub(super) fn export_ui_surface_png_for(
        &mut self,
        session_id: vibex_core::VibexSessionId,
        surface: UiSurfacePayload,
        for_bot: bool,
        cx: &mut Context<Self>,
    ) {
        let cache_key = format!("{}:{}", surface.surface_id, surface.revision);
        if let Some(UiSurfaceSnapshotEntry::Ready { png_bytes, .. }) =
            self.ui_surface_snapshots.get(&cache_key).cloned()
        {
            self.write_and_reveal_ui_surface_png(
                surface.surface_id.as_str(),
                surface.revision,
                &png_bytes,
                for_bot,
                cx,
            );
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let surface_id_str = surface.surface_id.to_string();
        let revision = surface.revision;
        let request = ReadUiSurfaceSnapshotRequest {
            session_id,
            surface_id: surface.surface_id.clone(),
            revision: Some(revision),
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.agent().read_ui_surface_snapshot(request).await
        });
        cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| match outcome {
                    Ok(Ok(response)) => {
                        if let Ok(png_bytes) =
                            BASE64_STANDARD.decode(response.png_base64.as_bytes())
                            && !png_bytes.is_empty()
                        {
                            this.write_and_reveal_ui_surface_png(
                                &surface_id_str,
                                revision,
                                &png_bytes,
                                for_bot,
                                cx,
                            );
                        } else {
                            this.record_ui_surface_error(
                                for_bot,
                                "failed to decode UI surface PNG snapshot".to_string(),
                            );
                            cx.notify();
                        }
                    }
                    Ok(Err(error)) => {
                        this.record_ui_surface_error(
                            for_bot,
                            format!("{}: {}", error.code, error.message),
                        );
                        cx.notify();
                    }
                    Err(error) => {
                        this.record_ui_surface_error(for_bot, error.to_string());
                        cx.notify();
                    }
                });
            },
        )
        .detach();
    }

    fn export_ui_surface_html(&mut self, surface: UiSurfacePayload, cx: &mut Context<Self>) {
        let Some(session_id) = self.selected_session_id.clone() else {
            return;
        };
        self.export_ui_surface_html_for(session_id, surface, false, cx);
    }

    pub(super) fn export_ui_surface_html_for(
        &mut self,
        session_id: vibex_core::VibexSessionId,
        surface: UiSurfacePayload,
        for_bot: bool,
        cx: &mut Context<Self>,
    ) {
        let is_dark = self.effective_canvas_is_dark(surface.surface_id.as_str(), cx);
        if let Some(edited_html) = self.canvas_sandboxed_override_html(&surface, is_dark) {
            match self.write_ui_surface_preview_html(surface.surface_id.as_str(), &edited_html) {
                Ok(path) => {
                    let _ = crate::platform::reveal_path_in_file_manager(&path);
                    if for_bot {
                        self.bot_shell.export_notice = Some(
                            locale::text(
                                "Exported HTML file",
                                "已导出 HTML 文件",
                                "已匯出 HTML 檔案",
                            )
                            .to_string(),
                        );
                        cx.notify();
                    }
                }
                Err(error) => {
                    self.record_ui_surface_error(for_bot, error);
                    cx.notify();
                }
            }
            return;
        }
        let cache_key = format!(
            "{}:{}:{}",
            surface.surface_id,
            surface.revision,
            if is_dark { "dark" } else { "light" }
        );
        if let Some(html) = self.ui_surface_html_cache.get(&cache_key).cloned() {
            match self.write_ui_surface_preview_html(surface.surface_id.as_str(), &html) {
                Ok(path) => {
                    let _ = crate::platform::reveal_path_in_file_manager(&path);
                    if for_bot {
                        self.bot_shell.export_notice = Some(
                            locale::text(
                                "Exported HTML file",
                                "已导出 HTML 文件",
                                "已匯出 HTML 檔案",
                            )
                            .to_string(),
                        );
                        cx.notify();
                    }
                }
                Err(error) => {
                    self.record_ui_surface_error(for_bot, error);
                    cx.notify();
                }
            }
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let surface_id_str = surface.surface_id.to_string();
        let request = ReadUiSurfaceHtmlRequest {
            session_id,
            surface_id: surface.surface_id.clone(),
            revision: Some(surface.revision),
            dark_mode: Some(is_dark),
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.agent().read_ui_surface_html(request).await
        });
        cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| match outcome {
                    Ok(Ok(response)) => {
                        this.insert_ui_surface_html_cache(cache_key, response.html.clone());
                        match this.write_ui_surface_preview_html(&surface_id_str, &response.html) {
                            Ok(path) => {
                                let _ = crate::platform::reveal_path_in_file_manager(&path);
                                if for_bot {
                                    this.bot_shell.export_notice = Some(
                                        locale::text(
                                            "Exported HTML file",
                                            "已导出 HTML 文件",
                                            "已匯出 HTML 檔案",
                                        )
                                        .to_string(),
                                    );
                                    cx.notify();
                                }
                            }
                            Err(error) => {
                                this.record_ui_surface_error(for_bot, error);
                                cx.notify();
                            }
                        }
                    }
                    Ok(Err(error)) => {
                        this.record_ui_surface_error(
                            for_bot,
                            format!("{}: {}", error.code, error.message),
                        );
                        cx.notify();
                    }
                    Err(error) => {
                        this.record_ui_surface_error(for_bot, error.to_string());
                        cx.notify();
                    }
                });
            },
        )
        .detach();
    }

    fn artifact_revisions_for_surface(
        &self,
        surface_id: &vibex_core::UiSurfaceId,
    ) -> Vec<UiSurfaceRevisionEntry> {
        resolve_session_ui_surface_revisions(&self.timeline.items)
            .remove(surface_id)
            .unwrap_or_default()
    }

    fn toggle_artifact_pin_mode(&mut self, surface_id: String, cx: &mut Context<Self>) {
        let entering = !self.artifact_pin_mode.remove(&surface_id);
        if entering {
            self.artifact_pin_mode.insert(surface_id.clone());
            self.artifact_pin_store.studio_mut(&surface_id).mode = CanvasViewMode::Comment;
        } else if self.artifact_pin_store.studio(&surface_id).mode == CanvasViewMode::Comment {
            self.artifact_pin_store.studio_mut(&surface_id).mode = CanvasViewMode::Preview;
        }
        self.invalidate_ui_surface_turn_measurement(&surface_id);
        cx.notify();
    }

    fn select_artifact_revision(
        &mut self,
        surface_id: String,
        revision: u32,
        latest_revision: u32,
        cx: &mut Context<Self>,
    ) {
        if revision >= latest_revision {
            self.artifact_selected_revision.remove(&surface_id);
        } else {
            self.artifact_selected_revision
                .insert(surface_id.clone(), revision);
            self.artifact_pin_mode.remove(&surface_id);
        }
        self.invalidate_ui_surface_turn_measurement(&surface_id);
        cx.notify();
    }

    fn toggle_artifact_revision_delta(&mut self, surface_id: String, cx: &mut Context<Self>) {
        if !self.artifact_show_delta.remove(&surface_id) {
            self.artifact_show_delta.insert(surface_id.clone());
        }
        self.invalidate_ui_surface_turn_measurement(&surface_id);
        cx.notify();
    }

    pub(super) fn drop_artifact_pin_at(
        &mut self,
        surface_id: String,
        revision: u32,
        position: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let bounds = self.artifact_pin_store.bounds(&surface_id);
        let (x_pct, y_pct) = artifact_pins::normalized_pin_position(position, bounds);
        let pin = self.artifact_pin_store.drop_pin(
            &surface_id,
            revision,
            x_pct,
            y_pct,
            None,
            artifact_pins::now_pin_timestamp_ms(),
        );
        self.artifact_active_pin_id = Some((surface_id.clone(), pin.id));
        self.artifact_pin_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        self.invalidate_ui_surface_turn_measurement(&surface_id);
        cx.notify();
    }

    pub(super) fn select_artifact_pin(
        &mut self,
        surface_id: String,
        pin_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let existing = self
            .artifact_pin_store
            .pin(&surface_id, &pin_id)
            .map(|pin| pin.comment.clone())
            .unwrap_or_default();
        self.artifact_active_pin_id = Some((surface_id.clone(), pin_id));
        self.artifact_pin_input.update(cx, |input, cx| {
            input.set_value(existing, window, cx);
            input.focus(window, cx);
        });
        self.invalidate_ui_surface_turn_measurement(&surface_id);
        cx.notify();
    }

    pub(super) fn save_artifact_pin_comment(
        &mut self,
        surface_id: String,
        pin_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let comment = self.artifact_pin_input.read(cx).value().to_string();
        if self.artifact_pin_store.update_comment(
            &surface_id,
            &pin_id,
            comment,
            artifact_pins::now_pin_timestamp_ms(),
        ) {
            self.artifact_active_pin_id = None;
            self.artifact_pin_input
                .update(cx, |input, cx| input.set_value("", window, cx));
            self.invalidate_ui_surface_turn_measurement(&surface_id);
            cx.notify();
        }
    }

    pub(super) fn toggle_artifact_pin_resolved(
        &mut self,
        surface_id: String,
        pin_id: String,
        cx: &mut Context<Self>,
    ) {
        if self
            .artifact_pin_store
            .toggle_resolved(&surface_id, &pin_id, artifact_pins::now_pin_timestamp_ms())
            .is_some()
        {
            self.invalidate_ui_surface_turn_measurement(&surface_id);
            cx.notify();
        }
    }

    pub(super) fn delete_artifact_pin_with_undo(
        &mut self,
        surface_id: String,
        pin_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((idx, removed)) = self.artifact_pin_store.remove_pin(&surface_id, &pin_id) else {
            return;
        };
        if self.artifact_active_pin_id.as_ref() == Some(&(surface_id.clone(), pin_id)) {
            self.artifact_active_pin_id = None;
        }
        let number = removed.number;
        let restore_surface = surface_id.clone();
        let entity = cx.weak_entity();
        undo_toast::push_undo_toast::<ArtifactPinUndoNotification>(
            window,
            format!(
                "{} #{number}",
                locale::text("Removed annotation pin", "已移除批注图钉", "已移除批註圖釘")
            ),
            move |_, cx| {
                let _ = entity.update(cx, |this, cx| {
                    this.artifact_pin_store.restore_pin(idx, removed.clone());
                    this.invalidate_ui_surface_turn_measurement(&restore_surface);
                    cx.notify();
                });
            },
            cx,
        );
        self.invalidate_ui_surface_turn_measurement(&surface_id);
        cx.notify();
    }

    fn dispatch_artifact_pins_to_agent(
        &mut self,
        surface: UiSurfacePayload,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dispatch_artifact_pins_to_agent_for(surface, false, window, cx);
    }

    pub(super) fn dispatch_artifact_pins_to_agent_for(
        &mut self,
        surface: UiSurfacePayload,
        for_bot: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let surface_id = surface.surface_id.to_string();
        let agent_label = if for_bot {
            Some("Bot".to_string())
        } else {
            self.selected_session()
                .map(|session| session.agent_id.as_str().to_string())
        };
        let Some((_count, prompt)) = self.artifact_pin_store.dispatch_pending_pins(
            &surface_id,
            &surface.title,
            surface.revision,
            agent_label,
            artifact_pins::now_pin_timestamp_ms(),
        ) else {
            return;
        };
        self.artifact_pin_mode.remove(&surface_id);
        self.artifact_pin_store.studio_mut(&surface_id).mode = CanvasViewMode::Preview;
        self.artifact_active_pin_id = None;
        if for_bot || self.bot_shell.bot_mode {
            let reference = UiSurfaceQuoteReference {
                surface_id: surface.surface_id.clone(),
                revision: surface.revision,
                title: surface.title.clone(),
                origin_label: if surface.origin_label.trim().is_empty() {
                    locale::text("Agent Canvas", "Agent 画布", "Agent 畫布").to_string()
                } else {
                    surface.origin_label.clone()
                },
                selected_summary: Some(prompt),
                selected_values: BTreeMap::new(),
            };
            self.quote_ui_surface_reference(reference, window, cx);
        } else {
            let workspace_id = self.selected_session().map(|s| s.workspace_id.clone());
            self.send_diff_review_to_agent(workspace_id, prompt, true, window, cx);
        }
        self.invalidate_ui_surface_turn_measurement(&surface_id);
        cx.notify();
    }

    fn open_ui_surface_external(&mut self, surface: UiSurfacePayload, cx: &mut Context<Self>) {
        let Some(session_id) = self.selected_session_id.clone() else {
            return;
        };
        self.open_ui_surface_external_for(session_id, surface, false, cx);
    }

    pub(super) fn open_ui_surface_external_for(
        &mut self,
        session_id: vibex_core::VibexSessionId,
        surface: UiSurfacePayload,
        for_bot: bool,
        cx: &mut Context<Self>,
    ) {
        let is_dark = self.effective_canvas_is_dark(surface.surface_id.as_str(), cx);
        if let Some(edited_html) = self.canvas_sandboxed_override_html(&surface, is_dark) {
            match self.write_ui_surface_preview_html(surface.surface_id.as_str(), &edited_html) {
                Ok(path) => {
                    if let Err(error) = crate::platform::open_path_with_default_app(&path) {
                        self.record_ui_surface_error(
                            for_bot,
                            format!("{}: {}", error.code, error.message),
                        );
                        cx.notify();
                    }
                }
                Err(error) => {
                    self.record_ui_surface_error(for_bot, error);
                    cx.notify();
                }
            }
            return;
        }
        let cache_key = format!(
            "{}:{}:{}",
            surface.surface_id,
            surface.revision,
            if is_dark { "dark" } else { "light" }
        );
        if let Some(html) = self.ui_surface_html_cache.get(&cache_key).cloned() {
            match self.write_ui_surface_preview_html(surface.surface_id.as_str(), &html) {
                Ok(path) => {
                    if let Err(error) = crate::platform::open_path_with_default_app(&path) {
                        self.record_ui_surface_error(
                            for_bot,
                            format!("{}: {}", error.code, error.message),
                        );
                        cx.notify();
                    }
                }
                Err(error) => {
                    self.record_ui_surface_error(for_bot, error);
                    cx.notify();
                }
            }
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let surface_id_str = surface.surface_id.to_string();
        let request = ReadUiSurfaceHtmlRequest {
            session_id,
            surface_id: surface.surface_id.clone(),
            revision: Some(surface.revision),
            dark_mode: Some(is_dark),
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.agent().read_ui_surface_html(request).await
        });
        cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    match outcome {
                        Ok(Ok(response)) => {
                            this.insert_ui_surface_html_cache(cache_key, response.html.clone());
                            match this
                                .write_ui_surface_preview_html(&surface_id_str, &response.html)
                            {
                                Ok(path) => {
                                    if let Err(error) =
                                        crate::platform::open_path_with_default_app(&path)
                                    {
                                        this.record_ui_surface_error(
                                            for_bot,
                                            format!("{}: {}", error.code, error.message),
                                        );
                                    }
                                }
                                Err(error) => {
                                    this.record_ui_surface_error(for_bot, error);
                                }
                            }
                        }
                        Ok(Err(error)) => {
                            this.record_ui_surface_error(
                                for_bot,
                                format!("{}: {}", error.code, error.message),
                            );
                        }
                        Err(error) => {
                            this.record_ui_surface_error(for_bot, error.to_string());
                        }
                    }
                    cx.notify();
                });
            },
        )
        .detach();
    }

    fn canvas_html_editor_key(surface_id: &str) -> String {
        format!("__canvas_html_editor:{surface_id}")
    }

    pub(super) fn effective_canvas_is_dark(&self, surface_id: &str, cx: &Context<Self>) -> bool {
        self.artifact_pin_store
            .studio(surface_id)
            .theme_override
            .resolve_is_dark(cx.theme().is_dark())
    }

    pub(super) fn effective_inline_html_canvas_height(&self, surface: &UiSurfacePayload) -> f32 {
        self.artifact_pin_store
            .studio(surface.surface_id.as_str())
            .height
            .resolve(self.inline_html_canvas_height(surface))
    }

    pub(super) fn canvas_sandboxed_override_html(
        &self,
        surface: &UiSurfacePayload,
        is_dark: bool,
    ) -> Option<String> {
        let raw_override = self
            .artifact_pin_store
            .applied_html_override(surface.surface_id.as_str(), surface.revision)?;
        let theme_mode = if is_dark { "dark" } else { "light" };
        vibex_desktop_runtime::ui_sandbox::build_sandboxed_html_document(
            &surface.title,
            raw_override,
            surface.surface_id.as_str(),
            surface.revision,
            Some(theme_mode),
        )
        .ok()
    }

    fn ensure_canvas_html_editor(
        &mut self,
        surface_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TextareaState> {
        let key = Self::canvas_html_editor_key(surface_id);
        if let Some(UiSurfaceInputEntity::Multi(entity)) = self.ui_surface_inputs.get(&key) {
            return entity.clone();
        }
        let placeholder = locale::text(
            "Edit HTML, CSS, or SVG source",
            "在此编辑 HTML / CSS / SVG 源码",
            "在此編輯 HTML / CSS / SVG 原始碼",
        )
        .to_string();
        let entity = cx.new(|cx| TextareaState::new(window, cx).placeholder(placeholder));
        self.ui_surface_inputs
            .insert(key, UiSurfaceInputEntity::Multi(entity.clone()));
        entity
    }

    pub(super) fn set_canvas_view_mode(
        &mut self,
        target: CanvasStudioTarget,
        mode: CanvasViewMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let surface_id = target.surface.surface_id.to_string();
        if target.viewing_history && mode != CanvasViewMode::Preview {
            return;
        }
        if target.surface.mode == UiSurfaceMode::McpApp && mode == CanvasViewMode::Edit {
            return;
        }
        self.artifact_pin_store.studio_mut(&surface_id).mode = mode;
        if mode == CanvasViewMode::Comment {
            self.artifact_pin_mode.insert(surface_id.clone());
        } else {
            self.artifact_pin_mode.remove(&surface_id);
        }
        if mode == CanvasViewMode::Edit {
            self.load_canvas_html_for_editor(target, window, cx);
        }
        self.invalidate_ui_surface_turn_measurement(&surface_id);
        cx.notify();
    }

    fn load_canvas_html_for_editor(
        &mut self,
        target: CanvasStudioTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let surface = target.surface;
        let surface_id = surface.surface_id.to_string();
        let revision = surface.revision;
        let editor = self.ensure_canvas_html_editor(&surface_id, window, cx);

        if let Some(existing) = self.artifact_pin_store.studio(&surface_id).edit
            && existing.revision == revision
            && (!existing.original_html.is_empty() || existing.loading)
        {
            if !existing.loading {
                editor.update(cx, |state, cx| state.focus(window, cx));
            }
            return;
        }

        let is_dark = self.effective_canvas_is_dark(&surface_id, cx);
        let cache_key = format!(
            "{}:{}:{}",
            surface_id,
            revision,
            if is_dark { "dark" } else { "light" }
        );
        if let Some(cached_html) = self.ui_surface_html_cache.get(&cache_key).cloned() {
            let editable = artifact_pins::extract_editable_canvas_html(&cached_html);
            editor.update(cx, |state, cx| {
                state.set_value(editable.clone(), window, cx);
                state.focus(window, cx);
            });
            self.artifact_pin_store.studio_mut(&surface_id).edit = Some(CanvasEditSession {
                revision,
                original_html: editable,
                applied_html: None,
                loading: false,
                error: None,
            });
            cx.notify();
            return;
        }

        let session_id = target
            .session_id
            .or_else(|| self.selected_session_id.clone());
        let (Some(backend), Some(session_id)) = (self.backend.clone(), session_id) else {
            self.artifact_pin_store.studio_mut(&surface_id).edit = Some(CanvasEditSession {
                revision,
                original_html: String::new(),
                applied_html: None,
                loading: false,
                error: Some(
                    locale::text(
                        "Canvas source is unavailable in this session.",
                        "当前会话无法读取画布源码。",
                        "目前會話無法讀取畫布原始碼。",
                    )
                    .to_string(),
                ),
            });
            cx.notify();
            return;
        };

        self.artifact_pin_store.studio_mut(&surface_id).edit = Some(CanvasEditSession {
            revision,
            original_html: String::new(),
            applied_html: None,
            loading: true,
            error: None,
        });
        let request = ReadUiSurfaceHtmlRequest {
            session_id,
            surface_id: surface.surface_id.clone(),
            revision: Some(revision),
            dark_mode: Some(is_dark),
        };
        let sid_cb = surface_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.agent().read_ui_surface_html(request).await
        });
        cx.spawn_in(window, async move |entity, cx| {
            let outcome = runner.await;
            let _ = entity.update_in(cx, |this, window, cx| {
                match outcome {
                    Ok(Ok(response)) => {
                        this.insert_ui_surface_html_cache(cache_key, response.html.clone());
                        let editable = artifact_pins::extract_editable_canvas_html(&response.html);
                        let editor = this.ensure_canvas_html_editor(&sid_cb, window, cx);
                        editor.update(cx, |state, cx| {
                            state.set_value(editable.clone(), window, cx);
                            state.focus(window, cx);
                        });
                        this.artifact_pin_store.studio_mut(&sid_cb).edit =
                            Some(CanvasEditSession {
                                revision,
                                original_html: editable,
                                applied_html: None,
                                loading: false,
                                error: None,
                            });
                    }
                    Ok(Err(error)) => {
                        this.artifact_pin_store.studio_mut(&sid_cb).edit =
                            Some(CanvasEditSession {
                                revision,
                                original_html: String::new(),
                                applied_html: None,
                                loading: false,
                                error: Some(format!("{}: {}", error.code, error.message)),
                            });
                    }
                    Err(error) => {
                        this.artifact_pin_store.studio_mut(&sid_cb).edit =
                            Some(CanvasEditSession {
                                revision,
                                original_html: String::new(),
                                applied_html: None,
                                loading: false,
                                error: Some(error.to_string()),
                            });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_canvas_html_edit(
        &mut self,
        target: CanvasStudioTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let surface = target.surface.clone();
        let surface_id = surface.surface_id.to_string();
        let revision = surface.revision;
        let editor = self.ensure_canvas_html_editor(&surface_id, window, cx);
        let edited_raw = editor.read(cx).value().to_string();
        let is_dark = self.effective_canvas_is_dark(&surface_id, cx);
        let theme_mode = if is_dark { "dark" } else { "light" };
        let wrapped = match vibex_desktop_runtime::ui_sandbox::build_sandboxed_html_document(
            &surface.title,
            &edited_raw,
            &surface_id,
            revision,
            Some(theme_mode),
        ) {
            Ok(doc) => doc,
            Err(error) => {
                if let Some(edit) = self
                    .artifact_pin_store
                    .studio_mut(&surface_id)
                    .edit
                    .as_mut()
                {
                    edit.error = Some(error.message);
                }
                cx.notify();
                return;
            }
        };

        {
            let studio = self.artifact_pin_store.studio_mut(&surface_id);
            let edit = studio.edit.get_or_insert_with(|| CanvasEditSession {
                revision,
                original_html: edited_raw.clone(),
                applied_html: None,
                loading: false,
                error: None,
            });
            edit.revision = revision;
            edit.applied_html = Some(edited_raw);
            edit.loading = false;
            edit.error = None;
            studio.mode = CanvasViewMode::Preview;
        }
        self.artifact_pin_mode.remove(&surface_id);

        if target.for_bot {
            if let (Some(bot_id), Some(session_id)) = (target.bot_id, target.session_id) {
                self.apply_bot_canvas_html_override(
                    bot_id, session_id, surface, wrapped, is_dark, window, cx,
                );
            }
        } else if let Ok(path) = self.write_ui_surface_preview_html(&surface_id, &wrapped) {
            self.ui_surface_inline_activated.insert(surface_id.clone());
            if let Some(browser) = self
                .code_workbench
                .read(cx)
                .inline_ui_surface_browser(&surface_id)
            {
                browser.update(cx, |b, cx| b.reload_page(cx));
            } else if let Some(session_id) = target
                .session_id
                .or_else(|| self.selected_session_id.clone())
            {
                let preview_meta = UiSurfacePreviewMeta {
                    session_id: session_id.clone(),
                    workspace_id: self.resolve_ui_surface_workspace_id(&session_id, None),
                    surface_id: surface.surface_id.clone(),
                    revision,
                    mode: surface.mode,
                    title: surface.title.clone(),
                    origin_label: surface.origin_label.clone(),
                    fallback_markdown: surface.fallback_markdown.clone(),
                };
                self.code_workbench.update(cx, |workbench, cx| {
                    workbench.ensure_inline_ui_surface_browser(
                        path,
                        preview_meta,
                        revision,
                        is_dark,
                        window,
                        cx,
                    );
                });
            }
        }
        self.invalidate_ui_surface_turn_measurement(&surface_id);
        cx.notify();
    }

    fn revert_canvas_html_edit(
        &mut self,
        target: CanvasStudioTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let surface_id = target.surface.surface_id.to_string();
        let Some(original_html) = self
            .artifact_pin_store
            .studio(&surface_id)
            .edit
            .map(|edit| edit.original_html)
        else {
            return;
        };
        let editor = self.ensure_canvas_html_editor(&surface_id, window, cx);
        editor.update(cx, |state, cx| {
            state.set_value(original_html.clone(), window, cx);
        });
        if let Some(edit) = self
            .artifact_pin_store
            .studio_mut(&surface_id)
            .edit
            .as_mut()
        {
            edit.applied_html = None;
            edit.error = None;
        }
        self.reload_canvas_surface(target, window, cx);
        cx.notify();
    }

    fn dispatch_canvas_html_edit_to_agent(
        &mut self,
        target: CanvasStudioTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let surface = target.surface;
        let surface_id = surface.surface_id.to_string();
        let original_html = self
            .artifact_pin_store
            .studio(&surface_id)
            .edit
            .map(|edit| edit.original_html)
            .unwrap_or_default();
        let editor = self.ensure_canvas_html_editor(&surface_id, window, cx);
        let edited_html = editor.read(cx).value().to_string();
        let Some(prompt) = artifact_pins::format_canvas_html_edit_prompt(
            &surface.title,
            &surface_id,
            surface.revision,
            &original_html,
            &edited_html,
        ) else {
            return;
        };
        if target.for_bot || self.bot_shell.bot_mode {
            let reference = UiSurfaceQuoteReference {
                surface_id: surface.surface_id.clone(),
                revision: surface.revision,
                title: surface.title.clone(),
                origin_label: if surface.origin_label.trim().is_empty() {
                    locale::text("Agent Canvas", "Agent 画布", "Agent 畫布").to_string()
                } else {
                    surface.origin_label.clone()
                },
                selected_summary: Some(prompt),
                selected_values: BTreeMap::new(),
            };
            self.quote_ui_surface_reference(reference, window, cx);
        } else {
            let workspace_id = self.selected_session().map(|s| s.workspace_id.clone());
            self.send_diff_review_to_agent(workspace_id, prompt, true, window, cx);
        }
        cx.notify();
    }

    fn set_canvas_viewport_preset(
        &mut self,
        surface_id: String,
        preset: CanvasViewportPreset,
        cx: &mut Context<Self>,
    ) {
        self.artifact_pin_store.studio_mut(&surface_id).viewport = preset;
        cx.notify();
    }

    fn set_canvas_height_preset(
        &mut self,
        surface_id: String,
        preset: CanvasHeightPreset,
        cx: &mut Context<Self>,
    ) {
        self.artifact_pin_store.studio_mut(&surface_id).height = preset;
        self.invalidate_ui_surface_turn_measurement(&surface_id);
        cx.notify();
    }

    fn cycle_canvas_theme_override(
        &mut self,
        target: CanvasStudioTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let surface_id = target.surface.surface_id.to_string();
        let next = self
            .artifact_pin_store
            .studio(&surface_id)
            .theme_override
            .next();
        self.artifact_pin_store
            .studio_mut(&surface_id)
            .theme_override = next;
        self.reload_canvas_surface(target, window, cx);
        cx.notify();
    }

    pub(super) fn reload_canvas_surface(
        &mut self,
        target: CanvasStudioTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let surface = target.surface;
        let surface_id = surface.surface_id.to_string();
        let is_dark = self.effective_canvas_is_dark(&surface_id, cx);

        if let Some(edited_wrapped) = self.canvas_sandboxed_override_html(&surface, is_dark) {
            if target.for_bot {
                if let (Some(bot_id), Some(session_id)) = (target.bot_id, target.session_id) {
                    self.apply_bot_canvas_html_override(
                        bot_id,
                        session_id,
                        surface,
                        edited_wrapped,
                        is_dark,
                        window,
                        cx,
                    );
                }
            } else if self
                .write_ui_surface_preview_html(&surface_id, &edited_wrapped)
                .is_ok()
                && let Some(browser) = self
                    .code_workbench
                    .read(cx)
                    .inline_ui_surface_browser(&surface_id)
            {
                browser.update(cx, |b, cx| b.reload_page(cx));
            }
            cx.notify();
            return;
        }

        if target.for_bot {
            if let (Some(bot_id), Some(session_id)) = (target.bot_id, target.session_id) {
                self.ensure_bot_canvas_loaded(bot_id, session_id, surface, false, true, window, cx);
            }
            return;
        }

        let cache_key = format!(
            "{}:{}:{}",
            surface_id,
            surface.revision,
            if is_dark { "dark" } else { "light" }
        );
        if let Some(cached_html) = self.ui_surface_html_cache.get(&cache_key).cloned()
            && self
                .write_ui_surface_preview_html(&surface_id, &cached_html)
                .is_ok()
            && let Some(browser) = self
                .code_workbench
                .read(cx)
                .inline_ui_surface_browser(&surface_id)
        {
            browser.update(cx, |b, cx| b.reload_page(cx));
            cx.notify();
            return;
        }
        self.ensure_inline_ui_surface_loaded(&surface, window, cx);
        if let Some(browser) = self
            .code_workbench
            .read(cx)
            .inline_ui_surface_browser(&surface_id)
        {
            browser.update(cx, |b, cx| b.reload_page(cx));
        }
        cx.notify();
    }

    pub(super) fn render_canvas_studio_toolbar(
        &mut self,
        target: CanvasStudioTarget,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let surface_id = target.surface.surface_id.to_string();
        let studio = self.artifact_pin_store.studio(&surface_id);
        let pin_mode = !target.viewing_history && self.artifact_pin_mode.contains(&surface_id);
        let active_mode = if target.viewing_history {
            CanvasViewMode::Preview
        } else if studio.mode == CanvasViewMode::Edit {
            CanvasViewMode::Edit
        } else if pin_mode || studio.mode == CanvasViewMode::Comment {
            CanvasViewMode::Comment
        } else {
            CanvasViewMode::Preview
        };
        let open_pin_count = self.artifact_pin_store.open_count(&surface_id);
        let has_applied_edit = self
            .artifact_pin_store
            .applied_html_override(&surface_id, target.surface.revision)
            .is_some();
        let is_mcp_app = target.surface.mode == UiSurfaceMode::McpApp;
        let resolved_height = target.resolved_height_px.unwrap_or(520.0);
        let scope_tag = if target.for_bot { "bot" } else { "inline" };

        let target_preview = target.clone();
        let target_comment = target.clone();
        let target_edit = target.clone();
        let target_theme = target.clone();
        let target_reload = target.clone();
        let target_quote = target.clone();
        let target_export = target.clone();
        let sid_viewport = surface_id.clone();
        let sid_height = surface_id.clone();
        let sid_dec = surface_id.clone();
        let sid_inc = surface_id.clone();

        let viewport_entity = cx.weak_entity();
        let height_entity = cx.weak_entity();
        let export_entity = cx.weak_entity();

        let active_seg_bg = cx.theme().background;
        let active_seg_border = cx.theme().border;
        let track_bg = cx.theme().muted.opacity(0.65);

        let mode_segment = h_flex()
            .flex_none()
            .items_center()
            .p(px(2.0))
            .gap(px(2.0))
            .rounded(px(7.0))
            .bg(track_bg)
            .child(
                h_flex()
                    .id(format!("canvas-mode-preview:{scope_tag}:{surface_id}"))
                    .cursor_pointer()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .py(px(3.0))
                    .rounded(px(5.0))
                    .text_xs()
                    .when(active_mode == CanvasViewMode::Preview, |this| {
                        this.bg(active_seg_bg)
                            .border_1()
                            .border_color(active_seg_border)
                            .font_medium()
                            .text_color(cx.theme().foreground)
                    })
                    .when(active_mode != CanvasViewMode::Preview, |this| {
                        this.text_color(cx.theme().muted_foreground)
                    })
                    .child(Icon::new(IconName::Eye).size(px(12.0)))
                    .child(locale::text("Preview", "预览", "預覽"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.set_canvas_view_mode(
                            target_preview.clone(),
                            CanvasViewMode::Preview,
                            window,
                            cx,
                        );
                    })),
            )
            .child(
                h_flex()
                    .id(format!("canvas-mode-comment:{scope_tag}:{surface_id}"))
                    .when(!target.viewing_history, |this| this.cursor_pointer())
                    .when(target.viewing_history, |this| this.opacity(0.45))
                    .items_center()
                    .gap_1()
                    .px_2()
                    .py(px(3.0))
                    .rounded(px(5.0))
                    .text_xs()
                    .when(active_mode == CanvasViewMode::Comment, |this| {
                        this.bg(active_seg_bg)
                            .border_1()
                            .border_color(active_seg_border)
                            .font_medium()
                            .text_color(cx.theme().foreground)
                    })
                    .when(active_mode != CanvasViewMode::Comment, |this| {
                        this.text_color(cx.theme().muted_foreground)
                    })
                    .child(
                        Icon::default()
                            .path(
                                if active_mode == CanvasViewMode::Comment || open_pin_count > 0 {
                                    "icons/vibex/pin-filled.svg"
                                } else {
                                    "icons/vibex/pin.svg"
                                },
                            )
                            .size(px(12.0)),
                    )
                    .child(if open_pin_count > 0 {
                        format!(
                            "{} ({open_pin_count})",
                            locale::text("Comment", "批注", "批註")
                        )
                    } else {
                        locale::text("Comment", "批注", "批註").to_string()
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.set_canvas_view_mode(
                            target_comment.clone(),
                            CanvasViewMode::Comment,
                            window,
                            cx,
                        );
                    })),
            )
            .when(!is_mcp_app, |this| {
                this.child(
                    h_flex()
                        .id(format!("canvas-mode-edit:{scope_tag}:{surface_id}"))
                        .when(!target.viewing_history, |this| this.cursor_pointer())
                        .when(target.viewing_history, |this| this.opacity(0.45))
                        .items_center()
                        .gap_1()
                        .px_2()
                        .py(px(3.0))
                        .rounded(px(5.0))
                        .text_xs()
                        .when(active_mode == CanvasViewMode::Edit, |this| {
                            this.bg(active_seg_bg)
                                .border_1()
                                .border_color(active_seg_border)
                                .font_medium()
                                .text_color(cx.theme().foreground)
                        })
                        .when(active_mode != CanvasViewMode::Edit, |this| {
                            this.text_color(cx.theme().muted_foreground)
                        })
                        .child(
                            Icon::default()
                                .path("icons/vibex/code-xml.svg")
                                .size(px(12.0)),
                        )
                        .child(locale::text("Edit", "编辑", "編輯"))
                        .when(has_applied_edit, |el| {
                            el.child(
                                div()
                                    .w(px(5.0))
                                    .h(px(5.0))
                                    .rounded_full()
                                    .bg(cx.theme().primary),
                            )
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.set_canvas_view_mode(
                                target_edit.clone(),
                                CanvasViewMode::Edit,
                                window,
                                cx,
                            );
                        })),
                )
            });

        let theme_icon = match studio.theme_override {
            CanvasThemeOverride::Auto => Icon::default()
                .path("icons/vibex/palette.svg")
                .size(px(13.0)),
            CanvasThemeOverride::Light => Icon::new(IconName::Sun).size(px(13.0)),
            CanvasThemeOverride::Dark => Icon::new(IconName::Moon).size(px(13.0)),
        };

        h_flex()
            .id(format!("canvas-studio-bar:{scope_tag}:{surface_id}"))
            .w_full()
            .min_w_0()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_2()
            .px_2()
            .py_1()
            .rounded(px(8.0))
            .border_1()
            .border_color(cx.theme().border.opacity(0.6))
            .bg(cx.theme().muted.opacity(0.36))
            .child(
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(mode_segment)
                    .when(active_mode != CanvasViewMode::Edit, |this| {
                        let current_viewport = studio.viewport;
                        let current_height_preset = studio.height;
                        let height_label = current_height_preset.label(resolved_height);
                        let can_dec = resolved_height > CanvasHeightPreset::MIN_PX + 1.0;
                        let can_inc = resolved_height < CanvasHeightPreset::MAX_PX - 1.0;
                        this.child(
                            Button::new(format!("canvas-viewport-menu:{scope_tag}:{surface_id}"))
                                .xsmall()
                                .ghost()
                                .icon(
                                    Icon::default()
                                        .path(current_viewport.icon_path())
                                        .size(px(13.0)),
                                )
                                .label(current_viewport.label())
                                .tooltip(locale::text(
                                    "Viewport width preset",
                                    "切换预览视口宽度",
                                    "切換預覽視口寬度",
                                ))
                                .dropdown_menu(move |mut menu, _, _| {
                                    menu = menu.min_w(px(176.0));
                                    for preset in CanvasViewportPreset::ALL {
                                        let entity = viewport_entity.clone();
                                        let sid = sid_viewport.clone();
                                        let is_active = preset == current_viewport;
                                        let mut item = PopupMenuItem::new(preset.menu_label())
                                            .icon(if is_active {
                                                Icon::new(IconName::Check)
                                            } else {
                                                Icon::default().path(preset.icon_path())
                                            });
                                        item = item.on_click(move |_, _, cx| {
                                            let sid = sid.clone();
                                            let _ = entity.update(cx, |this, cx| {
                                                this.set_canvas_viewport_preset(sid, preset, cx);
                                            });
                                        });
                                        menu = menu.item(item);
                                    }
                                    menu
                                })
                                .anchor(Anchor::TopLeft),
                        )
                        .when(target.allow_height_controls, |bar| {
                            bar.child(
                                h_flex()
                                    .flex_none()
                                    .items_center()
                                    .gap(px(1.0))
                                    .child(
                                        Button::new(format!(
                                            "canvas-height-dec:{scope_tag}:{surface_id}"
                                        ))
                                        .xsmall()
                                        .ghost()
                                        .compact()
                                        .disabled(!can_dec)
                                        .icon(IconName::Minus)
                                        .tooltip(locale::text(
                                            "Decrease canvas height",
                                            "减小画布高度",
                                            "減小畫布高度",
                                        ))
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.set_canvas_height_preset(
                                                    sid_dec.clone(),
                                                    CanvasHeightPreset::step_down(resolved_height),
                                                    cx,
                                                );
                                            }),
                                        ),
                                    )
                                    .child(
                                        Button::new(format!(
                                            "canvas-height-menu:{scope_tag}:{surface_id}"
                                        ))
                                        .xsmall()
                                        .ghost()
                                        .label(height_label)
                                        .tooltip(locale::text(
                                            "Canvas height preset",
                                            "画布高度预设",
                                            "畫布高度預設",
                                        ))
                                        .dropdown_menu(move |menu, _, _| {
                                            let presets = [
                                                (
                                                    CanvasHeightPreset::Auto,
                                                    locale::text(
                                                        "Auto Height",
                                                        "自动高度",
                                                        "自動高度",
                                                    ),
                                                ),
                                                (
                                                    CanvasHeightPreset::Compact,
                                                    locale::text(
                                                        "Compact · 340px",
                                                        "紧凑 · 340px",
                                                        "緊湊 · 340px",
                                                    ),
                                                ),
                                                (
                                                    CanvasHeightPreset::Balanced,
                                                    locale::text(
                                                        "Balanced · 520px",
                                                        "标准 · 520px",
                                                        "標準 · 520px",
                                                    ),
                                                ),
                                                (
                                                    CanvasHeightPreset::Tall,
                                                    locale::text(
                                                        "Tall · 720px",
                                                        "展开 · 720px",
                                                        "展開 · 720px",
                                                    ),
                                                ),
                                            ];
                                            let mut menu = menu.min_w(px(156.0));
                                            for (preset, label) in presets {
                                                let entity = height_entity.clone();
                                                let sid = sid_height.clone();
                                                let selected = preset == current_height_preset;
                                                let mut item = PopupMenuItem::new(label);
                                                if selected {
                                                    item = item.icon(IconName::Check);
                                                }
                                                item = item.on_click(move |_, _, cx| {
                                                    let sid = sid.clone();
                                                    let _ = entity.update(cx, |this, cx| {
                                                        this.set_canvas_height_preset(
                                                            sid, preset, cx,
                                                        );
                                                    });
                                                });
                                                menu = menu.item(item);
                                            }
                                            menu
                                        })
                                        .anchor(Anchor::TopLeft),
                                    )
                                    .child(
                                        Button::new(format!(
                                            "canvas-height-inc:{scope_tag}:{surface_id}"
                                        ))
                                        .xsmall()
                                        .ghost()
                                        .compact()
                                        .disabled(!can_inc)
                                        .icon(IconName::Plus)
                                        .tooltip(locale::text(
                                            "Increase canvas height",
                                            "增大画布高度",
                                            "增大畫布高度",
                                        ))
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.set_canvas_height_preset(
                                                    sid_inc.clone(),
                                                    CanvasHeightPreset::step_up(resolved_height),
                                                    cx,
                                                );
                                            }),
                                        ),
                                    ),
                            )
                        })
                        .child(
                            Button::new(format!("canvas-theme-toggle:{scope_tag}:{surface_id}"))
                                .xsmall()
                                .ghost()
                                .compact()
                                .icon(theme_icon)
                                .tooltip(studio.theme_override.label())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.cycle_canvas_theme_override(
                                        target_theme.clone(),
                                        window,
                                        cx,
                                    );
                                })),
                        )
                    }),
            )
            .child(
                h_flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .child(
                        Button::new(format!("canvas-reload:{scope_tag}:{surface_id}"))
                            .xsmall()
                            .ghost()
                            .compact()
                            .icon(IconName::Redo)
                            .tooltip(locale::text("Reload canvas", "刷新画布", "重新整理畫布"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.reload_canvas_surface(target_reload.clone(), window, cx);
                            })),
                    )
                    .child(
                        Button::new(format!("canvas-quote:{scope_tag}:{surface_id}"))
                            .xsmall()
                            .ghost()
                            .icon(
                                Icon::default()
                                    .path("icons/vibex/corner-down-right.svg")
                                    .size(px(12.5)),
                            )
                            .label(locale::text("Quote", "引用", "引用"))
                            .tooltip(locale::text(
                                "Quote in composer",
                                "引用到输入框",
                                "引用到輸入框",
                            ))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.quote_ui_surface(&target_quote.surface, window, cx);
                            })),
                    )
                    .child(
                        Button::new(format!("canvas-export-menu:{scope_tag}:{surface_id}"))
                            .xsmall()
                            .ghost()
                            .icon(
                                Icon::default()
                                    .path("icons/vibex/download.svg")
                                    .size(px(12.5)),
                            )
                            .label(locale::text("Export", "导出", "匯出"))
                            .tooltip(locale::text("Export options", "导出与源码", "匯出與原始碼"))
                            .dropdown_menu(move |menu, _, _| {
                                let surf = target_export.surface.clone();
                                let for_bot = target_export.for_bot;
                                let session_id = target_export.session_id.clone();
                                let can_export_png = target_export.can_export_png;
                                let summary = ui_surface_copy_markdown(&surf);

                                let mut menu = menu.min_w(px(196.0));
                                {
                                    let entity = export_entity.clone();
                                    let surf = surf.clone();
                                    let sid = session_id.clone();
                                    menu =
                                        menu.item(
                                            PopupMenuItem::new(locale::text(
                                                "Export HTML",
                                                "导出 HTML",
                                                "匯出 HTML",
                                            ))
                                            .icon(Icon::default().path("icons/vibex/download.svg"))
                                            .on_click(move |_, _, cx| {
                                                let surf = surf.clone();
                                                let sid = sid.clone();
                                                let _ = entity.update(cx, |this, cx| {
                                                    let Some(session_id) = sid.or_else(|| {
                                                        this.selected_session_id.clone()
                                                    }) else {
                                                        return;
                                                    };
                                                    this.export_ui_surface_html_for(
                                                        session_id, surf, for_bot, cx,
                                                    );
                                                });
                                            }),
                                        );
                                }
                                if can_export_png {
                                    let entity = export_entity.clone();
                                    let surf = surf.clone();
                                    let sid = session_id.clone();
                                    menu =
                                        menu.item(
                                            PopupMenuItem::new(locale::text(
                                                "Export PNG",
                                                "导出 PNG",
                                                "匯出 PNG",
                                            ))
                                            .icon(IconName::File)
                                            .on_click(move |_, _, cx| {
                                                let surf = surf.clone();
                                                let sid = sid.clone();
                                                let _ = entity.update(cx, |this, cx| {
                                                    let Some(session_id) = sid.or_else(|| {
                                                        this.selected_session_id.clone()
                                                    }) else {
                                                        return;
                                                    };
                                                    this.export_ui_surface_png_for(
                                                        session_id, surf, for_bot, cx,
                                                    );
                                                });
                                            }),
                                        );
                                }
                                menu = menu.separator();
                                {
                                    let entity = export_entity.clone();
                                    let surf = surf.clone();
                                    let sid = session_id.clone();
                                    menu =
                                        menu.item(
                                            PopupMenuItem::new(locale::text(
                                                "Copy HTML",
                                                "复制源码",
                                                "複製原始碼",
                                            ))
                                            .icon(IconName::Copy)
                                            .on_click(move |_, _, cx| {
                                                let surf = surf.clone();
                                                let sid = sid.clone();
                                                let _ = entity.update(cx, |this, cx| {
                                                    let Some(session_id) = sid.or_else(|| {
                                                        this.selected_session_id.clone()
                                                    }) else {
                                                        return;
                                                    };
                                                    this.copy_ui_surface_html_source_for(
                                                        session_id, surf, for_bot, cx,
                                                    );
                                                });
                                            }),
                                        );
                                }
                                if !summary.trim().is_empty() {
                                    let copy_summary = summary;
                                    menu =
                                        menu.item(
                                            PopupMenuItem::new(locale::text(
                                                "Copy Summary",
                                                "复制摘要",
                                                "複製摘要",
                                            ))
                                            .icon(IconName::Copy)
                                            .on_click(move |_, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    copy_summary.clone(),
                                                ));
                                            }),
                                        );
                                }
                                {
                                    let entity = export_entity.clone();
                                    menu =
                                        menu.separator().item(
                                            PopupMenuItem::new(locale::text(
                                                "Open External",
                                                "外部打开",
                                                "外部開啟",
                                            ))
                                            .icon(IconName::Globe)
                                            .on_click(move |_, _, cx| {
                                                let surf = surf.clone();
                                                let sid = session_id.clone();
                                                let _ = entity.update(cx, |this, cx| {
                                                    let Some(session_id) = sid.or_else(|| {
                                                        this.selected_session_id.clone()
                                                    }) else {
                                                        return;
                                                    };
                                                    this.open_ui_surface_external_for(
                                                        session_id, surf, for_bot, cx,
                                                    );
                                                });
                                            }),
                                        );
                                }
                                menu
                            })
                            .anchor(Anchor::TopRight),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn render_canvas_responsive_stage(
        &self,
        surface_id: &str,
        viewport: CanvasViewportPreset,
        height_px: Option<f32>,
        content: AnyElement,
        cx: &Context<Self>,
    ) -> AnyElement {
        let is_dark = cx.theme().is_dark();
        let stage_border = cx.theme().border.opacity(if is_dark { 0.72 } else { 0.85 });
        let stage_bg = if is_dark {
            cx.theme().background.opacity(0.72)
        } else {
            cx.theme().muted.opacity(0.48)
        };
        let mut frame = div()
            .id(format!("ui-html-live-canvas:{surface_id}"))
            .w_full()
            .overflow_hidden()
            .rounded(px(8.0))
            .border_1()
            .border_color(stage_border);
        if let Some(h) = height_px {
            frame = frame.h(px(h));
        } else {
            frame = frame.flex_1().min_h_0();
        }
        let Some(target_width) = viewport.width_px() else {
            return frame
                .bg(cx.theme().background)
                .child(content)
                .into_any_element();
        };
        let dim_label = match height_px {
            Some(h) => format!("{} × {}", target_width as u32, h.round() as u32),
            None => format!("{}px", target_width as u32),
        };
        frame
            .relative()
            .flex()
            .justify_center()
            .px_3()
            .py_2()
            .bg(stage_bg)
            .child(
                div()
                    .h_full()
                    .w(px(target_width))
                    .max_w_full()
                    .overflow_hidden()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().background)
                    .shadow_xs()
                    .child(content),
            )
            .child(
                div()
                    .absolute()
                    .top_1p5()
                    .right_2()
                    .px_1p5()
                    .py(px(1.0))
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(cx.theme().border.opacity(0.75))
                    .bg(cx.theme().popover.opacity(0.88))
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(px(10.5))
                    .text_color(cx.theme().muted_foreground)
                    .child(dim_label),
            )
            .into_any_element()
    }

    pub(super) fn render_canvas_html_editor(
        &mut self,
        target: CanvasStudioTarget,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let surface_id = target.surface.surface_id.to_string();
        let editor = match self
            .ui_surface_inputs
            .get(&Self::canvas_html_editor_key(&surface_id))
        {
            Some(UiSurfaceInputEntity::Multi(entity)) => Some(entity.clone()),
            _ => None,
        };
        let edit_state = self
            .artifact_pin_store
            .studio(&surface_id)
            .edit
            .unwrap_or_default();
        let current_text = editor
            .as_ref()
            .map(|entity| entity.read(cx).value().to_string())
            .unwrap_or_else(|| edit_state.original_html.clone());
        let line_count = current_text.lines().count().max(1);
        let has_changes = !edit_state.original_html.is_empty()
            && current_text.trim() != edit_state.original_html.trim();
        let has_applied = edit_state.applied_html.is_some();
        let is_dark = cx.theme().is_dark();
        let scope_tag = if target.for_bot { "bot" } else { "inline" };

        let target_revert = target.clone();
        let target_send = target.clone();
        let target_apply = target.clone();

        let mut container = v_flex()
            .id(format!("canvas-html-editor:{scope_tag}:{surface_id}"))
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .rounded(px(8.0))
            .border_1()
            .border_color(cx.theme().border.opacity(if is_dark { 0.78 } else { 0.9 }))
            .bg(cx.theme().background);
        if let Some(h) = target.resolved_height_px {
            container = container.h(px(h.max(380.0)));
        } else {
            container = container.flex_1().min_h_0();
        }

        container
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_2p5()
                    .py_1p5()
                    .border_b_1()
                    .border_color(cx.theme().border.opacity(0.65))
                    .bg(cx.theme().muted.opacity(0.32))
                    .child(
                        h_flex()
                            .min_w_0()
                            .items_center()
                            .gap_1p5()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(
                                Icon::default()
                                    .path("icons/vibex/code-xml.svg")
                                    .size(px(12.5))
                                    .text_color(cx.theme().primary),
                            )
                            .child(
                                div()
                                    .font_medium()
                                    .text_color(cx.theme().foreground)
                                    .child(locale::text("HTML Source", "HTML 源码", "HTML 原始碼")),
                            )
                            .child(div().opacity(0.55).child("·"))
                            .child(format!(
                                "{line_count} {}",
                                locale::text("lines", "行", "行")
                            ))
                            .when(has_changes, |this| {
                                this.child(
                                    div()
                                        .px_1p5()
                                        .py(px(1.0))
                                        .rounded_full()
                                        .bg(cx.theme().warning.opacity(0.14))
                                        .text_color(cx.theme().warning)
                                        .text_size(px(10.5))
                                        .font_medium()
                                        .child(locale::text("Modified", "已修改", "已修改")),
                                )
                            })
                            .when(!has_changes && has_applied, |this| {
                                this.child(
                                    div()
                                        .px_1p5()
                                        .py(px(1.0))
                                        .rounded_full()
                                        .bg(cx.theme().success.opacity(0.14))
                                        .text_color(cx.theme().success)
                                        .text_size(px(10.5))
                                        .font_medium()
                                        .child(locale::text("Applied", "已应用", "已套用")),
                                )
                            }),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .items_center()
                            .gap_1()
                            .child(
                                Button::new(format!(
                                    "canvas-editor-revert:{scope_tag}:{surface_id}"
                                ))
                                .xsmall()
                                .ghost()
                                .disabled((!has_changes && !has_applied) || edit_state.loading)
                                .icon(
                                    Icon::default()
                                        .path("icons/vibex/rotate-ccw.svg")
                                        .size(px(12.0)),
                                )
                                .label(locale::text("Revert", "还原", "還原"))
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        this.revert_canvas_html_edit(
                                            target_revert.clone(),
                                            window,
                                            cx,
                                        );
                                    },
                                )),
                            )
                            .child(
                                Button::new(format!("canvas-editor-send:{scope_tag}:{surface_id}"))
                                    .xsmall()
                                    .ghost()
                                    .disabled(!has_changes || edit_state.loading)
                                    .icon(
                                        Icon::default().path("icons/vibex/send.svg").size(px(12.0)),
                                    )
                                    .label(if target.for_bot {
                                        locale::text("Send to Bot", "发给 Bot", "傳送給 Bot")
                                    } else {
                                        locale::text("Send Edits", "发给 Agent", "傳送修改")
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.dispatch_canvas_html_edit_to_agent(
                                            target_send.clone(),
                                            window,
                                            cx,
                                        );
                                    })),
                            )
                            .child(
                                Button::new(format!(
                                    "canvas-editor-apply:{scope_tag}:{surface_id}"
                                ))
                                .xsmall()
                                .primary()
                                .disabled(edit_state.loading)
                                .icon(IconName::Check)
                                .label(locale::text("Apply Preview", "应用预览", "套用預覽"))
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        this.apply_canvas_html_edit(
                                            target_apply.clone(),
                                            window,
                                            cx,
                                        );
                                    },
                                )),
                            ),
                    ),
            )
            .when_some(edit_state.error, |this, err| {
                this.child(
                    div()
                        .w_full()
                        .px_2p5()
                        .py_1()
                        .border_b_1()
                        .border_color(cx.theme().danger.opacity(0.25))
                        .bg(cx.theme().danger.opacity(0.08))
                        .text_xs()
                        .text_color(cx.theme().danger)
                        .child(err),
                )
            })
            .child(if edit_state.loading || editor.is_none() {
                v_flex()
                    .flex_1()
                    .w_full()
                    .min_h_0()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(locale::text(
                        "Loading HTML source…",
                        "正在读取 HTML 源码…",
                        "正在讀取 HTML 原始碼…",
                    ))
                    .into_any_element()
            } else if let Some(editor) = editor {
                div()
                    .flex_1()
                    .w_full()
                    .min_h_0()
                    .p_1p5()
                    .child(
                        Textarea::new(&editor)
                            .small()
                            .w_full()
                            .h_full()
                            .font_family(cx.theme().mono_font_family.clone()),
                    )
                    .into_any_element()
            } else {
                div().into_any_element()
            })
            .into_any_element()
    }

    fn ensure_inline_ui_surface_loaded(
        &mut self,
        surface: &UiSurfacePayload,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let surface_id_str = surface.surface_id.to_string();
        let is_dark = self.effective_canvas_is_dark(&surface_id_str, cx);
        let workbench = self.code_workbench.read(cx);
        if workbench.inline_ui_surface_browser_matches(
            &surface_id_str,
            surface.revision,
            is_dark,
            cx,
        ) || !workbench.can_host_inline_ui_surface_browser(&surface_id_str)
        {
            return;
        }
        if self.code_workbench.update(cx, |workbench, cx| {
            workbench.resume_inline_ui_surface_browser_if_matching(
                &surface_id_str,
                surface.revision,
                is_dark,
                cx,
            )
        }) {
            return;
        }
        let Some(session_id) = self.selected_session_id.clone() else {
            return;
        };
        let preview_meta = UiSurfacePreviewMeta {
            session_id: session_id.clone(),
            workspace_id: self.resolve_ui_surface_workspace_id(&session_id, None),
            surface_id: surface.surface_id.clone(),
            revision: surface.revision,
            mode: surface.mode,
            title: surface.title.clone(),
            origin_label: surface.origin_label.clone(),
            fallback_markdown: surface.fallback_markdown.clone(),
        };
        if let Some(edited_html) = self.canvas_sandboxed_override_html(surface, is_dark) {
            match self.write_ui_surface_preview_html(&surface_id_str, &edited_html) {
                Ok(path) => {
                    let revision = surface.revision;
                    self.code_workbench.update(cx, |workbench, cx| {
                        workbench.ensure_inline_ui_surface_browser(
                            path,
                            preview_meta,
                            revision,
                            is_dark,
                            window,
                            cx,
                        );
                    });
                }
                Err(_) => {
                    self.code_workbench.update(cx, |workbench, cx| {
                        workbench.mark_inline_ui_surface_browser_failed(surface_id_str, cx);
                    });
                }
            }
            return;
        }
        let cache_key = format!(
            "{}:{}:{}",
            surface_id_str,
            surface.revision,
            if is_dark { "dark" } else { "light" }
        );
        if let Some(html) = self.ui_surface_html_cache.get(&cache_key).cloned() {
            match self.write_ui_surface_preview_html(&surface_id_str, &html) {
                Ok(path) => {
                    let revision = surface.revision;
                    self.code_workbench.update(cx, |workbench, cx| {
                        workbench.ensure_inline_ui_surface_browser(
                            path,
                            preview_meta,
                            revision,
                            is_dark,
                            window,
                            cx,
                        );
                    });
                }
                Err(_) => {
                    self.code_workbench.update(cx, |workbench, cx| {
                        workbench.mark_inline_ui_surface_browser_failed(surface_id_str, cx);
                    });
                }
            }
            return;
        }
        if self.ui_surface_inline_loading.contains(&cache_key) {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.ui_surface_inline_loading.insert(cache_key.clone());
        let revision = surface.revision;
        let request = ReadUiSurfaceHtmlRequest {
            session_id,
            surface_id: surface.surface_id.clone(),
            revision: Some(revision),
            dark_mode: Some(is_dark),
        };
        let generation = self.session_generation;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.agent().read_ui_surface_html(request).await
        });
        cx.spawn_in(window, async move |entity, cx| {
            let outcome = runner.await;
            let _ = entity.update_in(cx, |this, window, cx| {
                this.ui_surface_inline_loading.remove(&cache_key);
                if this.session_generation != generation {
                    return;
                }
                if let Ok(Ok(response)) = outcome {
                    this.insert_ui_surface_html_cache(cache_key, response.html.clone());
                    if let Ok(path) =
                        this.write_ui_surface_preview_html(&surface_id_str, &response.html)
                    {
                        this.code_workbench.update(cx, |workbench, cx| {
                            workbench.ensure_inline_ui_surface_browser(
                                path,
                                preview_meta,
                                revision,
                                is_dark,
                                window,
                                cx,
                            );
                        });
                        return;
                    }
                }
                this.code_workbench.update(cx, |workbench, cx| {
                    workbench.mark_inline_ui_surface_browser_failed(surface_id_str, cx);
                });
            });
        })
        .detach();
    }

    fn activate_inline_ui_surface(
        &mut self,
        surface: UiSurfacePayload,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let surface_id = surface.surface_id.to_string();
        let inserted = self.ui_surface_inline_activated.insert(surface_id.clone());
        self.ensure_inline_ui_surface_loaded(&surface, window, cx);
        if inserted {
            self.invalidate_ui_surface_turn_measurement(&surface_id);
        }
        cx.notify();
    }

    fn render_html_ui_surface_card(
        &mut self,
        row: &TimelineRow,
        resolved: ResolvedUiSurface,
        latest_timestamp_ms: Option<i64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let latest_surface = resolved.payload.clone();
        let surface_id = latest_surface.surface_id.to_string();
        let latest_revision = latest_surface.revision;
        self.artifact_pin_store.reconcile_revision(
            &surface_id,
            latest_revision,
            artifact_pins::now_pin_timestamp_ms(),
        );
        let revisions = self.artifact_revisions_for_surface(&latest_surface.surface_id);
        let viewed_revision = self
            .artifact_selected_revision
            .get(&surface_id)
            .copied()
            .filter(|rev| revisions.iter().any(|entry| entry.revision == *rev))
            .unwrap_or(latest_revision);
        let viewing_history = viewed_revision < latest_revision;
        let surface = revisions
            .iter()
            .find(|entry| entry.revision == viewed_revision)
            .map(|entry| entry.payload.clone())
            .unwrap_or(latest_surface);
        let revision = surface.revision;
        let pin_mode = !viewing_history && self.artifact_pin_mode.contains(&surface_id);
        let open_pin_count = self.artifact_pin_store.open_count(&surface_id);
        let surface_pins = self.artifact_pin_store.pins(&surface_id).to_vec();
        let active_pin_id = self
            .artifact_active_pin_id
            .as_ref()
            .filter(|(sid, _)| sid == &surface_id)
            .map(|(_, pid)| pid.clone());
        let show_delta = self.artifact_show_delta.contains(&surface_id);
        self.prepare_ui_surface_selection_handles(&surface_id, revision);
        let inline_browser_capable = self
            .code_workbench
            .read(cx)
            .can_host_inline_ui_surface_browser(&surface_id);
        let auto_key = format!("{surface_id}:{}", surface.revision);
        if should_auto_activate_inline_ui_surface(
            latest_timestamp_ms,
            self.app_started_at_ms,
            inline_browser_capable,
            self.ui_surface_auto_activated.contains(&auto_key),
        ) {
            self.ui_surface_auto_activated.insert(auto_key);
            self.ui_surface_inline_activated.insert(surface_id.clone());
        }

        let already_hosted = self
            .code_workbench
            .read(cx)
            .inline_ui_surface_browser(&surface_id)
            .is_some();
        let inline_activated =
            already_hosted || self.ui_surface_inline_activated.contains(&surface_id);
        if inline_activated && inline_browser_capable {
            self.ensure_inline_ui_surface_loaded(&surface, window, cx);
        }

        let inline_browser = self
            .code_workbench
            .read(cx)
            .inline_ui_surface_browser(&surface_id);
        let has_inline_browser = inline_browser.is_some();
        let expect_inline_canvas =
            has_inline_browser || (inline_activated && inline_browser_capable);
        if !expect_inline_canvas {
            self.ensure_ui_surface_snapshot_loaded(&surface, cx);
        }

        let cache_key = format!("{surface_id}:{}", surface.revision);
        let snapshot_state = self.ui_surface_snapshots.get(&cache_key).cloned();
        let has_ready_png = matches!(snapshot_state, Some(UiSurfaceSnapshotEntry::Ready { .. }));
        let can_export_png = has_ready_png
            || surface
                .html_meta
                .as_ref()
                .and_then(|meta| meta.snapshot_artifact_id.as_ref())
                .is_some();
        let canvas_height = self.effective_inline_html_canvas_height(&surface);
        let studio = self.artifact_pin_store.studio(&surface_id);
        let is_edit_mode = !viewing_history
            && surface.mode != UiSurfaceMode::McpApp
            && studio.mode == CanvasViewMode::Edit;
        let show_studio_bar = expect_inline_canvas || is_edit_mode || pin_mode;
        let studio_target = CanvasStudioTarget {
            surface: surface.clone(),
            session_id: self.selected_session_id.clone(),
            bot_id: None,
            for_bot: false,
            viewing_history,
            can_export_png,
            allow_height_controls: true,
            resolved_height_px: Some(canvas_height),
        };
        let menu_edit_target = studio_target.clone();

        let is_dark = cx.theme().is_dark();
        let is_mcp_app = surface.mode == UiSurfaceMode::McpApp;
        let origin_label = if surface.origin_label.trim().is_empty() {
            if is_mcp_app {
                locale::text("MCP App", "MCP 应用", "MCP 應用").to_string()
            } else {
                locale::text("Agent Canvas", "Agent 画布", "Agent 畫布").to_string()
            }
        } else {
            surface.origin_label.clone()
        };
        let origin_color = if is_mcp_app {
            cx.theme().primary
        } else {
            cx.theme().info
        };
        let card_hover_group: SharedString = format!("ui-html-card:{surface_id}").into();

        let activate_surface = surface.clone();
        let preview_surface = surface.clone();
        let menu_preview_surface = surface.clone();
        let thumb_surface = surface.clone();
        let fallback_surface = surface.clone();
        let loading_surface = surface.clone();
        let pin_surface = surface.clone();
        let quote_surface = surface.clone();
        let copy_html_surface = surface.clone();
        let export_html_surface = surface.clone();
        let export_png_surface = surface.clone();
        let external_surface = surface.clone();
        let dispatch_pins_surface = surface.clone();
        let pin_toggle_surface_id = surface_id.clone();
        let menu_pin_toggle_surface_id = surface_id.clone();
        let is_pinned = surface.pinned;
        let show_activate_button = !expect_inline_canvas && inline_browser_capable;
        let full_summary_markdown = ui_surface_copy_markdown(&surface);

        let summary_excerpt: String = surface
            .fallback_markdown
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .take(3)
            .collect::<Vec<_>>()
            .join("\n");

        let timestamp_ms = latest_timestamp_ms.or_else(|| self.timeline_row_timestamp(row));
        let relative_time = timestamp_ms
            .map(|ts| {
                format_canvas_card_time(ts, vibex_core::unix_timestamp_ms(), self.resolved_locale())
            })
            .filter(|label| !label.is_empty());

        let title_el = self.ui_surface_selectable_text(
            &surface_id,
            revision,
            "html-title",
            surface.title.clone(),
            window,
            cx,
        );
        let subtitle_el = surface
            .subtitle
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|subtitle| {
                self.ui_surface_selectable_text(
                    &surface_id,
                    revision,
                    "html-subtitle",
                    subtitle.to_string(),
                    window,
                    cx,
                )
            });
        let fallback_summary_el =
            (!expect_inline_canvas && !has_ready_png && !summary_excerpt.is_empty()).then(|| {
                self.ui_surface_selectable_text(
                    &surface_id,
                    revision,
                    "html-summary",
                    summary_excerpt.clone(),
                    window,
                    cx,
                )
            });

        let menu_entity = cx.weak_entity();
        let more_menu_entity = cx.weak_entity();
        let menu_context = UiSurfaceMenuContext {
            resolved: resolved.clone(),
            timestamp_ms: self.timeline_row_timestamp(row),
            row_is_live_view: self.timeline.session_id.as_ref() == self.view_session_id.as_ref(),
            can_export_png,
        };
        let sandbox_policy_label = if is_mcp_app {
            locale::text(
                "MCP App · Sandboxed Bridge",
                "MCP App · 沙箱桥接",
                "MCP App · 沙箱橋接",
            )
        } else {
            locale::text(
                "Sandboxed HTML · Offline CSP",
                "沙箱 HTML · 离线安全策略",
                "沙箱 HTML · 離線安全策略",
            )
        };

        let show_inline_pin_control = !show_studio_bar && open_pin_count > 0;
        let show_pin_label = open_pin_count > 0;
        let header = h_flex()
            .id(format!("ui-html-header:{surface_id}"))
            .w_full()
            .min_w_0()
            .items_start()
            .justify_between()
            .gap_3()
            .px_2p5()
            .pt_1p5()
            .pb_1p5()
            .child(
                v_flex()
                    .min_w_0()
                    .flex_1()
                    .gap(px(3.0))
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_sm()
                                    .font_semibold()
                                    .text_color(cx.theme().foreground)
                                    .cursor_text()
                                    .child(title_el),
                            )
                            .when(is_pinned, |this| {
                                this.child(
                                    Icon::new(IconName::StarFill)
                                        .size(px(12.0))
                                        .flex_none()
                                        .text_color(cx.theme().warning),
                                )
                            }),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .gap_1p5()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(
                                Icon::default()
                                    .path(if is_mcp_app {
                                        "icons/vibex/puzzle.svg"
                                    } else {
                                        "icons/vibex/layers.svg"
                                    })
                                    .size(px(12.0))
                                    .flex_none()
                                    .text_color(origin_color.opacity(0.85)),
                            )
                            .child(div().flex_none().child(origin_label))
                            .child(div().flex_none().opacity(0.55).child("·"))
                            .child(div().flex_none().child(format!("v{revision}")))
                            .when(has_inline_browser, |this| {
                                this.child(div().flex_none().opacity(0.55).child("·"))
                                    .child(
                                        h_flex()
                                            .flex_none()
                                            .items_center()
                                            .gap_1()
                                            .text_color(cx.theme().success)
                                            .child(
                                                div()
                                                    .w(px(6.0))
                                                    .h(px(6.0))
                                                    .rounded_full()
                                                    .bg(cx.theme().success),
                                            )
                                            .child(locale::text("Live", "实时交互", "即時互動")),
                                    )
                            })
                            .when(!has_inline_browser && expect_inline_canvas, |this| {
                                this.child(div().flex_none().opacity(0.55).child("·"))
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_color(origin_color)
                                            .child(locale::text("Loading", "加载中", "載入中")),
                                    )
                            })
                            .when(
                                resolved.effective_status == UiSurfaceStatus::Streaming,
                                |this| {
                                    this.child(div().flex_none().opacity(0.55).child("·"))
                                        .child(
                                            div().flex_none().text_color(cx.theme().info).child(
                                                locale::text("Updating", "更新中", "更新中"),
                                            ),
                                        )
                                },
                            )
                            .when(
                                resolved.effective_status == UiSurfaceStatus::Error,
                                |this| {
                                    this.child(div().flex_none().opacity(0.55).child("·"))
                                        .child(
                                            div()
                                                .flex_none()
                                                .text_color(cx.theme().danger)
                                                .child(locale::text("Error", "出错", "出錯")),
                                        )
                                },
                            )
                            .when(viewing_history, |this| {
                                this.child(div().flex_none().opacity(0.55).child("·"))
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_color(cx.theme().warning)
                                            .child(locale::text("History", "历史版本", "歷史版本")),
                                    )
                            })
                            .when_some(relative_time, |this, time_label| {
                                this.child(div().flex_none().opacity(0.55).child("·"))
                                    .child(div().flex_none().child(time_label))
                            })
                            .when_some(subtitle_el, |this, subtitle| {
                                this.child(div().flex_none().opacity(0.55).child("·"))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .flex_1()
                                            .truncate()
                                            .text_color(cx.theme().muted_foreground.opacity(0.88))
                                            .cursor_text()
                                            .child(subtitle),
                                    )
                            }),
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .when(show_inline_pin_control, |this| {
                        let pin_btn = Button::new(format!("ui-html-annotate:{surface_id}"))
                            .xsmall()
                            .when(pin_mode, Button::primary)
                            .when(!pin_mode, Button::ghost)
                            .when(!show_pin_label, Button::compact)
                            .disabled(viewing_history)
                            .icon(
                                Icon::default()
                                    .path(if pin_mode || open_pin_count > 0 {
                                        "icons/vibex/pin-filled.svg"
                                    } else {
                                        "icons/vibex/pin.svg"
                                    })
                                    .size(px(13.0)),
                            )
                            .tooltip(locale::text(
                                "Drop spatial comment pins on this canvas",
                                "在画面上插图钉批注改稿",
                                "在畫面上插圖釘批註改稿",
                            ))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_artifact_pin_mode(pin_toggle_surface_id.clone(), cx);
                            }));
                        let pin_btn = if open_pin_count > 0 {
                            pin_btn.label(format!(
                                "{} ({open_pin_count})",
                                locale::text("Pin", "批注", "批註")
                            ))
                        } else if pin_mode {
                            pin_btn.label(locale::text("Pin", "批注", "批註"))
                        } else {
                            pin_btn
                        };
                        this.child(pin_btn)
                    })
                    .child(
                        Button::new(format!("ui-html-open-preview:{surface_id}"))
                            .xsmall()
                            .ghost()
                            .compact()
                            .icon(
                                Icon::default()
                                    .path("icons/vibex/sidebar-right.svg")
                                    .size(px(14.0)),
                            )
                            .tooltip(locale::text("Side Preview", "右侧预览", "右側預覽"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_ui_surface_in_preview(
                                    preview_surface.clone(),
                                    window,
                                    cx,
                                );
                            })),
                    )
                    .child(
                        Button::new(format!("ui-html-more:{surface_id}"))
                            .xsmall()
                            .ghost()
                            .compact()
                            .icon(IconName::Ellipsis)
                            .tooltip(locale::text("More actions", "更多操作", "更多操作"))
                            .dropdown_menu(move |menu, _, _| {
                                let mut menu = menu
                                    .min_w(px(216.0))
                                    .max_w(px(300.0))
                                    .item(PopupMenuItem::label(sandbox_policy_label))
                                    .separator();

                                if show_activate_button {
                                    let entity = more_menu_entity.clone();
                                    let surf = activate_surface.clone();
                                    menu =
                                        menu.item(
                                            PopupMenuItem::new(locale::text(
                                                "Load Interactive",
                                                "加载交互画布",
                                                "載入互動畫布",
                                            ))
                                            .icon(IconName::Play)
                                            .on_click(move |_, window, cx| {
                                                let surf = surf.clone();
                                                let _ = entity.update(cx, |this, cx| {
                                                    this.activate_inline_ui_surface(
                                                        surf, window, cx,
                                                    );
                                                });
                                            }),
                                        );
                                }

                                {
                                    let entity = more_menu_entity.clone();
                                    let surf = menu_preview_surface.clone();
                                    menu = menu.item(
                                        PopupMenuItem::new(locale::text(
                                            "Side Preview",
                                            "右侧预览",
                                            "右側預覽",
                                        ))
                                        .icon(Icon::default().path("icons/vibex/sidebar-right.svg"))
                                        .on_click(
                                            move |_, window, cx| {
                                                let surf = surf.clone();
                                                let _ = entity.update(cx, |this, cx| {
                                                    this.open_ui_surface_in_preview(
                                                        surf, window, cx,
                                                    );
                                                });
                                            },
                                        ),
                                    );
                                }

                                {
                                    let entity = more_menu_entity.clone();
                                    let surf = external_surface.clone();
                                    menu =
                                        menu.item(
                                            PopupMenuItem::new(locale::text(
                                                "Open External",
                                                "外部打开",
                                                "外部開啟",
                                            ))
                                            .icon(IconName::Globe)
                                            .on_click(move |_, _, cx| {
                                                let surf = surf.clone();
                                                let _ = entity.update(cx, |this, cx| {
                                                    this.open_ui_surface_external(surf, cx);
                                                });
                                            }),
                                        );
                                }

                                menu = menu.separator();

                                {
                                    let entity = more_menu_entity.clone();
                                    let sid = menu_pin_toggle_surface_id.clone();
                                    let annotate_label = if open_pin_count > 0 {
                                        format!(
                                            "{} ({open_pin_count})",
                                            locale::text("Annotate", "插针批注", "插針批註")
                                        )
                                    } else {
                                        locale::text("Annotate", "插针批注", "插針批註").to_string()
                                    };
                                    menu = menu.item(
                                        PopupMenuItem::new(annotate_label)
                                            .icon(Icon::default().path(
                                                if pin_mode || open_pin_count > 0 {
                                                    "icons/vibex/pin-filled.svg"
                                                } else {
                                                    "icons/vibex/pin.svg"
                                                },
                                            ))
                                            .disabled(viewing_history)
                                            .on_click(move |_, _, cx| {
                                                let sid = sid.clone();
                                                let _ = entity.update(cx, |this, cx| {
                                                    this.toggle_artifact_pin_mode(sid, cx);
                                                });
                                            }),
                                    );
                                }

                                if !is_mcp_app {
                                    let entity = more_menu_entity.clone();
                                    let edit_target = menu_edit_target.clone();
                                    menu =
                                        menu.item(
                                            PopupMenuItem::new(locale::text(
                                                "Edit HTML",
                                                "编辑源码",
                                                "編輯原始碼",
                                            ))
                                            .icon(Icon::default().path("icons/vibex/code-xml.svg"))
                                            .disabled(viewing_history)
                                            .on_click(move |_, window, cx| {
                                                let edit_target = edit_target.clone();
                                                let _ = entity.update(cx, |this, cx| {
                                                    this.set_canvas_view_mode(
                                                        edit_target,
                                                        CanvasViewMode::Edit,
                                                        window,
                                                        cx,
                                                    );
                                                });
                                            }),
                                        );
                                }

                                {
                                    let entity = more_menu_entity.clone();
                                    let surf = quote_surface.clone();
                                    menu =
                                        menu.item(
                                            PopupMenuItem::new(locale::text(
                                                "Quote in Composer",
                                                "引用到输入框",
                                                "引用到輸入框",
                                            ))
                                            .icon(
                                                Icon::default()
                                                    .path("icons/vibex/corner-down-right.svg"),
                                            )
                                            .on_click(move |_, window, cx| {
                                                let surf = surf.clone();
                                                let _ = entity.update(cx, |this, cx| {
                                                    this.quote_ui_surface(&surf, window, cx);
                                                });
                                            }),
                                        );
                                }

                                {
                                    let entity = more_menu_entity.clone();
                                    let surf = pin_surface.clone();
                                    menu =
                                        menu.item(
                                            PopupMenuItem::new(if is_pinned {
                                                locale::text("Unpin", "取消置顶", "取消釘選")
                                            } else {
                                                locale::text(
                                                    "Pin to Top",
                                                    "置顶到会话顶部",
                                                    "釘選到會話頂部",
                                                )
                                            })
                                            .icon(if is_pinned {
                                                IconName::StarFill
                                            } else {
                                                IconName::Star
                                            })
                                            .on_click(move |_, _, cx| {
                                                let surf = surf.clone();
                                                let _ = entity.update(cx, |this, cx| {
                                                    this.toggle_ui_surface_pin(
                                                        surf, !is_pinned, cx,
                                                    );
                                                });
                                            }),
                                        );
                                }

                                menu = menu.separator();

                                {
                                    let entity = more_menu_entity.clone();
                                    let surf = copy_html_surface.clone();
                                    menu =
                                        menu.item(
                                            PopupMenuItem::new(locale::text(
                                                "Copy HTML",
                                                "复制源码",
                                                "複製原始碼",
                                            ))
                                            .icon(IconName::Copy)
                                            .on_click(move |_, _, cx| {
                                                let surf = surf.clone();
                                                let _ = entity.update(cx, |this, cx| {
                                                    this.copy_ui_surface_html_source(surf, cx);
                                                });
                                            }),
                                        );
                                }

                                {
                                    let entity = more_menu_entity.clone();
                                    let surf = export_html_surface.clone();
                                    menu =
                                        menu.item(
                                            PopupMenuItem::new(locale::text(
                                                "Export HTML",
                                                "导出 HTML",
                                                "匯出 HTML",
                                            ))
                                            .icon(Icon::default().path("icons/vibex/download.svg"))
                                            .on_click(move |_, _, cx| {
                                                let surf = surf.clone();
                                                let _ = entity.update(cx, |this, cx| {
                                                    this.export_ui_surface_html(surf, cx);
                                                });
                                            }),
                                        );
                                }

                                if can_export_png {
                                    let entity = more_menu_entity.clone();
                                    let surf = export_png_surface.clone();
                                    menu =
                                        menu.item(
                                            PopupMenuItem::new(locale::text(
                                                "Export PNG",
                                                "导出 PNG",
                                                "匯出 PNG",
                                            ))
                                            .icon(IconName::File)
                                            .on_click(move |_, _, cx| {
                                                let surf = surf.clone();
                                                let _ = entity.update(cx, |this, cx| {
                                                    this.export_ui_surface_png(surf, cx);
                                                });
                                            }),
                                        );
                                }

                                if !full_summary_markdown.trim().is_empty() {
                                    let copy_summary = full_summary_markdown.clone();
                                    menu =
                                        menu.item(
                                            PopupMenuItem::new(locale::text(
                                                "Copy Summary",
                                                "复制摘要",
                                                "複製摘要",
                                            ))
                                            .icon(IconName::Copy)
                                            .on_click(move |_, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    copy_summary.clone(),
                                                ));
                                            }),
                                        );
                                }

                                menu
                            })
                            .anchor(Anchor::TopRight),
                    ),
            );

        let stage_bg = if is_dark {
            cx.theme().background.opacity(0.72)
        } else {
            cx.theme().muted.opacity(0.48)
        };
        let stage_border = cx.theme().border.opacity(if is_dark { 0.72 } else { 0.85 });
        let stage_hover_border = cx.theme().primary.opacity(0.48);
        let scrim_base = cx.theme().background;
        let cue_hover_border = cx.theme().primary.opacity(0.65);
        let cue_hover_bg = cx.theme().popover;
        let pref_h = surface
            .html_meta
            .as_ref()
            .and_then(|meta| meta.preferred_height_px);
        let meta_w = surface
            .html_meta
            .as_ref()
            .and_then(|meta| meta.snapshot_width);
        let meta_h = surface
            .html_meta
            .as_ref()
            .and_then(|meta| meta.snapshot_height);

        let studio_bar =
            show_studio_bar.then(|| self.render_canvas_studio_toolbar(studio_target.clone(), cx));

        let canvas_block: Option<AnyElement> = if is_edit_mode {
            Some(self.render_canvas_html_editor(studio_target, cx))
        } else if let Some(browser) = inline_browser {
            Some(self.render_canvas_responsive_stage(
                &surface_id,
                studio.viewport,
                Some(canvas_height),
                browser.into_any_element(),
                cx,
            ))
        } else if expect_inline_canvas {
            Some(
                v_flex()
                    .id(format!("ui-html-live-canvas-loading:{surface_id}"))
                    .w_full()
                    .h(px(canvas_height))
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .overflow_hidden()
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(stage_border)
                    .bg(stage_bg)
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(
                        Icon::default()
                            .path(if is_mcp_app {
                                "icons/vibex/puzzle.svg"
                            } else {
                                "icons/vibex/layers.svg"
                            })
                            .size(px(16.0))
                            .text_color(origin_color.opacity(0.7)),
                    )
                    .child(locale::text(
                        "Loading live canvas…",
                        "正在加载交互画布…",
                        "正在載入互動畫布…",
                    ))
                    .into_any_element(),
            )
        } else {
            match snapshot_state {
                Some(UiSurfaceSnapshotEntry::Ready {
                    image,
                    width,
                    height,
                    ..
                }) => {
                    let preview_aspect = html_canvas_preview_aspect_ratio(
                        width.or(meta_w),
                        height.or(meta_h),
                        pref_h,
                    );
                    let cue_mid_alpha = if is_dark { 0.16 } else { 0.10 };
                    let cue_end_alpha = if is_dark { 0.62 } else { 0.42 };
                    let thumb_debug_id = format!("ui-html-thumb:{surface_id}");
                    let frame_debug_id = format!("ui-html-thumb-frame:{surface_id}");
                    let cue_debug_id = format!("ui-html-thumb-cue:{surface_id}");
                    Some(
                        v_flex()
                            .id(thumb_debug_id.clone())
                            .debug_selector(move || thumb_debug_id.clone())
                            .relative()
                            .w_full()
                            .min_h(px(HTML_CANVAS_PREVIEW_MIN_HEIGHT_PX))
                            .max_h(px(HTML_CANVAS_PREVIEW_MAX_HEIGHT_PX))
                            .overflow_hidden()
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(stage_border)
                            .group_hover(card_hover_group.clone(), move |style| {
                                style.border_color(stage_hover_border)
                            })
                            .bg(stage_bg)
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if inline_browser_capable {
                                    this.activate_inline_ui_surface(
                                        thumb_surface.clone(),
                                        window,
                                        cx,
                                    );
                                } else {
                                    this.open_ui_surface_in_preview(
                                        thumb_surface.clone(),
                                        window,
                                        cx,
                                    );
                                }
                            }))
                            .child(
                                div()
                                    .id(frame_debug_id.clone())
                                    .debug_selector(move || frame_debug_id.clone())
                                    .w_full()
                                    .flex_none()
                                    .aspect_ratio(preview_aspect)
                                    .child(img(image).size_full().object_fit(ObjectFit::Cover)),
                            )
                            .child(
                                v_flex()
                                    .absolute()
                                    .left_0()
                                    .right_0()
                                    .bottom_0()
                                    .overflow_hidden()
                                    .child(div().w_full().h(px(28.0)).flex_none().bg(
                                        linear_gradient(
                                            180.0,
                                            linear_color_stop(scrim_base.opacity(0.0), 0.0),
                                            linear_color_stop(
                                                scrim_base.opacity(cue_mid_alpha),
                                                1.0,
                                            ),
                                        ),
                                    ))
                                    .child(div().w_full().h(px(28.0)).flex_none().bg(
                                        linear_gradient(
                                            180.0,
                                            linear_color_stop(
                                                scrim_base.opacity(cue_mid_alpha),
                                                0.0,
                                            ),
                                            linear_color_stop(
                                                scrim_base.opacity(cue_end_alpha),
                                                1.0,
                                            ),
                                        ),
                                    )),
                            )
                            .child(
                                h_flex()
                                    .id(cue_debug_id.clone())
                                    .debug_selector(move || cue_debug_id.clone())
                                    .absolute()
                                    .right_2p5()
                                    .bottom_2p5()
                                    .items_center()
                                    .gap_1p5()
                                    .px_2p5()
                                    .py_1()
                                    .rounded_full()
                                    .border_1()
                                    .border_color(cx.theme().border.opacity(0.9))
                                    .bg(cx.theme().popover.opacity(if is_dark {
                                        0.90
                                    } else {
                                        0.95
                                    }))
                                    .shadow_xs()
                                    .group_hover(card_hover_group.clone(), move |style| {
                                        style.border_color(cue_hover_border).bg(cue_hover_bg)
                                    })
                                    .child(
                                        Icon::new(if inline_browser_capable {
                                            IconName::Play
                                        } else {
                                            IconName::ExternalLink
                                        })
                                        .size(px(11.0))
                                        .text_color(cx.theme().primary),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_medium()
                                            .text_color(cx.theme().foreground)
                                            .child(if inline_browser_capable {
                                                locale::text("Interact", "交互预览", "互動預覽")
                                            } else {
                                                locale::text("Open Preview", "打开预览", "開啟預覽")
                                            }),
                                    ),
                            )
                            .into_any_element(),
                    )
                }
                Some(UiSurfaceSnapshotEntry::Loading) => Some(
                    v_flex()
                        .id(format!("ui-html-thumb-loading:{surface_id}"))
                        .w_full()
                        .h(px(184.0))
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .rounded(px(8.0))
                        .border_1()
                        .border_color(stage_border)
                        .bg(stage_bg)
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if inline_browser_capable {
                                this.activate_inline_ui_surface(
                                    loading_surface.clone(),
                                    window,
                                    cx,
                                );
                            } else {
                                this.open_ui_surface_in_preview(
                                    loading_surface.clone(),
                                    window,
                                    cx,
                                );
                            }
                        }))
                        .child(
                            Icon::default()
                                .path(if is_mcp_app {
                                    "icons/vibex/puzzle.svg"
                                } else {
                                    "icons/vibex/layers.svg"
                                })
                                .size(px(16.0))
                                .text_color(origin_color.opacity(0.65)),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(locale::text(
                                    "Preparing canvas preview…",
                                    "正在生成画布预览…",
                                    "正在產生畫布預覽…",
                                )),
                        )
                        .into_any_element(),
                ),
                _ => Some(
                    v_flex()
                        .id(format!("ui-html-fallback:{surface_id}"))
                        .w_full()
                        .min_w_0()
                        .rounded(px(8.0))
                        .border_1()
                        .border_color(stage_border)
                        .group_hover(card_hover_group.clone(), move |style| {
                            style.border_color(stage_hover_border)
                        })
                        .bg(stage_bg)
                        .px_3()
                        .py_2p5()
                        .gap_2()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if inline_browser_capable {
                                this.activate_inline_ui_surface(
                                    fallback_surface.clone(),
                                    window,
                                    cx,
                                );
                            } else {
                                this.open_ui_surface_in_preview(
                                    fallback_surface.clone(),
                                    window,
                                    cx,
                                );
                            }
                        }))
                        .when_some(fallback_summary_el, |this, summary| {
                            this.child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .whitespace_normal()
                                    .overflow_hidden()
                                    .text_xs()
                                    .line_height(relative(1.45))
                                    .text_color(cx.theme().muted_foreground)
                                    .cursor_text()
                                    .child(summary),
                            )
                        })
                        .child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    h_flex()
                                        .min_w_0()
                                        .items_center()
                                        .gap_1p5()
                                        .child(
                                            Icon::new(if inline_browser_capable {
                                                IconName::Play
                                            } else {
                                                IconName::ExternalLink
                                            })
                                            .size(px(12.0))
                                            .flex_none()
                                            .text_color(cx.theme().primary),
                                        )
                                        .child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .text_xs()
                                                .font_medium()
                                                .text_color(cx.theme().foreground)
                                                .child(if inline_browser_capable {
                                                    locale::text(
                                                        "Launch interactive canvas",
                                                        "点击加载实时交互画布",
                                                        "點擊載入即時互動畫布",
                                                    )
                                                } else {
                                                    locale::text(
                                                        "Open in side preview",
                                                        "点击在右侧预览打开",
                                                        "點擊在右側預覽開啟",
                                                    )
                                                }),
                                        ),
                                )
                                .child(
                                    Icon::new(IconName::ChevronRight)
                                        .size(px(12.0))
                                        .flex_none()
                                        .text_color(cx.theme().muted_foreground),
                                ),
                        )
                        .into_any_element(),
                ),
            }
        };

        let version_bar = {
            let sid_rev = surface_id.clone();
            let sid_delta = surface_id.clone();
            artifact_pins::render_version_switcher_bar(
                &surface_id,
                &revisions,
                viewed_revision,
                show_delta,
                move |rev, this, cx| {
                    this.select_artifact_revision(sid_rev.clone(), rev, latest_revision, cx);
                },
                move |this, cx| {
                    this.toggle_artifact_revision_delta(sid_delta.clone(), cx);
                },
                cx,
            )
        };

        let pin_overlay = {
            let sid_drop = surface_id.clone();
            let sid_select = surface_id.clone();
            artifact_pins::render_pin_overlay(
                &surface_id,
                &surface_pins,
                pin_mode,
                active_pin_id.as_deref(),
                move |pos, this, window, cx| {
                    this.drop_artifact_pin_at(sid_drop.clone(), revision, pos, window, cx);
                },
                move |pid, this, window, cx| {
                    this.select_artifact_pin(sid_select.clone(), pid, window, cx);
                },
                cx,
            )
        };

        let pin_tray = {
            let sid_select = surface_id.clone();
            let sid_save = surface_id.clone();
            let sid_resolve = surface_id.clone();
            let sid_delete = surface_id.clone();
            let pin_input = self.artifact_pin_input.clone();
            artifact_pins::render_pin_comments_tray(
                &surface,
                &surface_pins,
                active_pin_id.as_deref(),
                &pin_input,
                move |pid, this, window, cx| {
                    this.select_artifact_pin(sid_select.clone(), pid, window, cx);
                },
                move |pid, this, window, cx| {
                    this.save_artifact_pin_comment(sid_save.clone(), pid, window, cx);
                },
                move |pid, this, cx| {
                    this.toggle_artifact_pin_resolved(sid_resolve.clone(), pid, cx);
                },
                move |pid, this, window, cx| {
                    this.delete_artifact_pin_with_undo(sid_delete.clone(), pid, window, cx);
                },
                move |this, window, cx| {
                    this.dispatch_artifact_pins_to_agent(dispatch_pins_surface.clone(), window, cx);
                },
                cx,
            )
        };

        let bounds_cell = self.artifact_pin_store.bounds_cell();
        let bounds_sid = surface_id.clone();
        let wrapped_canvas = canvas_block.map(|block| {
            div()
                .relative()
                .w_full()
                .on_prepaint(move |bounds, _, _| {
                    bounds_cell.borrow_mut().insert(bounds_sid.clone(), bounds);
                })
                .child(block)
                .when_some(pin_overlay, |this, overlay| this.child(overlay))
                .into_any_element()
        });

        let card_border = if pin_mode {
            cx.theme().primary.opacity(0.55)
        } else {
            cx.theme().border.opacity(if is_dark { 0.85 } else { 0.92 })
        };
        let card_hover_border = if pin_mode {
            cx.theme().primary.opacity(0.75)
        } else {
            cx.theme()
                .foreground
                .opacity(if is_dark { 0.22 } else { 0.18 })
        };

        v_flex()
            .id(row.id.clone())
            .group(card_hover_group)
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .rounded(px(14.0))
            .border_1()
            .border_color(card_border)
            .hover(move |style| style.border_color(card_hover_border))
            .bg(cx.theme().group_box)
            .p(px(6.0))
            .gap(px(4.0))
            .child(header)
            .when_some(version_bar, |this, bar| this.child(bar))
            .when_some(studio_bar, |this, bar| this.child(bar))
            .when_some(wrapped_canvas, |this, block| this.child(block))
            .when_some(pin_tray, |this, tray| this.child(tray))
            .context_menu(move |menu, window, cx| {
                let Some(entity) = menu_entity.upgrade() else {
                    return menu;
                };
                let context = menu_context.clone();
                entity.update(cx, |this, cx| {
                    this.build_ui_surface_context_menu(
                        menu,
                        window,
                        cx,
                        menu_entity.clone(),
                        context,
                    )
                })
            })
            .into_any_element()
    }

    pub(super) fn render_ui_surface_card(
        &mut self,
        row: &TimelineRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(resolved) = self.ui_surface_for_row(row) else {
            return self.render_fallback_process_row(row, cx);
        };
        let latest_surface = resolved.payload.clone();
        if matches!(
            latest_surface.mode,
            UiSurfaceMode::Html | UiSurfaceMode::McpApp
        ) {
            let latest_timestamp_ms = self.ui_surface_latest_timestamp_ms(&resolved);
            return self.render_html_ui_surface_card(
                row,
                resolved,
                latest_timestamp_ms,
                window,
                cx,
            );
        }
        let surface_id = latest_surface.surface_id.to_string();
        let latest_revision = latest_surface.revision;
        self.artifact_pin_store.reconcile_revision(
            &surface_id,
            latest_revision,
            artifact_pins::now_pin_timestamp_ms(),
        );
        let revisions = self.artifact_revisions_for_surface(&latest_surface.surface_id);
        let viewed_revision = self
            .artifact_selected_revision
            .get(&surface_id)
            .copied()
            .filter(|rev| revisions.iter().any(|entry| entry.revision == *rev))
            .unwrap_or(latest_revision);
        let viewing_history = viewed_revision < latest_revision;
        let surface = revisions
            .iter()
            .find(|entry| entry.revision == viewed_revision)
            .map(|entry| entry.payload.clone())
            .unwrap_or(latest_surface);
        let revision = surface.revision;
        let pin_mode = !viewing_history && self.artifact_pin_mode.contains(&surface_id);
        let open_pin_count = self.artifact_pin_store.open_count(&surface_id);
        let surface_pins = self.artifact_pin_store.pins(&surface_id).to_vec();
        let active_pin_id = self
            .artifact_active_pin_id
            .as_ref()
            .filter(|(sid, _)| sid == &surface_id)
            .map(|(_, pid)| pid.clone());
        let show_delta = self.artifact_show_delta.contains(&surface_id);
        self.prepare_ui_surface_selection_handles(&surface_id, revision);
        let is_waiting = resolved.is_waiting();
        let is_settled = resolved.collapsed_by_default();

        if is_waiting {
            self.ensure_ui_surface_form(&surface, window, cx);
        }

        let expanded_after_settled = self
            .ui_surface_forms
            .get(&surface_id)
            .is_some_and(|form| form.expanded_after_settled);
        let show_raw_json = self
            .ui_surface_forms
            .get(&surface_id)
            .is_some_and(|form| form.show_raw_json);
        let submit_error = self
            .ui_surface_forms
            .get(&surface_id)
            .and_then(|form| form.submit_error.clone());

        if is_settled && !expanded_after_settled {
            return self.render_collapsed_ui_surface_row(row, &resolved, window, cx);
        }

        let border_color = if is_waiting {
            cx.theme().info.opacity(0.55)
        } else {
            cx.theme().border
        };
        let card_bg = if is_waiting {
            cx.theme()
                .info
                .opacity(if cx.theme().is_dark() { 0.06 } else { 0.035 })
        } else if cx.theme().is_dark() {
            cx.theme().secondary.opacity(0.26)
        } else {
            cx.theme().background
        };
        let is_passive_card = !is_waiting
            && !is_settled
            && !surface.pinned
            && !show_raw_json
            && !pin_mode
            && surface_pins.is_empty()
            && !viewing_history
            && resolved.effective_status != UiSurfaceStatus::Streaming
            && resolved.effective_status != UiSurfaceStatus::Error;
        let show_origin_pill = !is_passive_card
            || (!surface.origin_label.trim().is_empty()
                && !surface.origin_label.eq_ignore_ascii_case("Agent UI"));
        let card_hover_group: SharedString = format!("ui-surface-card:{surface_id}").into();

        let status_color = match resolved.effective_status {
            UiSurfaceStatus::Waiting => cx.theme().info,
            UiSurfaceStatus::Settled => cx.theme().success,
            UiSurfaceStatus::Error => cx.theme().danger,
            _ => cx.theme().muted_foreground,
        };
        let origin_label = if surface.origin_label.trim().is_empty() {
            locale::text("Agent UI", "Agent 界面", "Agent 介面").to_string()
        } else {
            surface.origin_label.clone()
        };

        let copy_markdown = ui_surface_copy_markdown(&surface);
        let toggle_json_id = surface_id.clone();
        let collapse_id = surface_id.clone();
        let pin_surface = surface.clone();
        let quote_surface = surface.clone();
        let dispatch_pins_surface = surface.clone();
        let pin_toggle_surface_id = surface_id.clone();
        let is_pinned = surface.pinned;
        let title_el = self.ui_surface_selectable_text(
            &surface_id,
            revision,
            "title",
            surface.title.clone(),
            window,
            cx,
        );
        let subtitle_el = surface.subtitle.clone().map(|subtitle| {
            self.ui_surface_selectable_text(&surface_id, revision, "subtitle", subtitle, window, cx)
        });
        let submit_error_el = submit_error.map(|err| {
            self.ui_surface_selectable_text(&surface_id, revision, "submit-error", err, window, cx)
        });
        let menu_entity = cx.weak_entity();
        let menu_context = UiSurfaceMenuContext {
            resolved: resolved.clone(),
            timestamp_ms: self.timeline_row_timestamp(row),
            row_is_live_view: self.timeline.session_id.as_ref() == self.view_session_id.as_ref(),
            can_export_png: false,
        };

        let header = h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                h_flex()
                    .min_w_0()
                    .flex_1()
                    .items_center()
                    .gap_2()
                    .when(show_origin_pill, |this| {
                        this.child(
                            div()
                                .flex_none()
                                .rounded(px(5.0))
                                .px_1p5()
                                .py(px(1.0))
                                .text_size(px(11.0))
                                .font_medium()
                                .bg(if is_waiting {
                                    cx.theme().info.opacity(0.14)
                                } else {
                                    cx.theme().muted.opacity(0.65)
                                })
                                .text_color(if is_waiting {
                                    cx.theme().info
                                } else {
                                    cx.theme().muted_foreground
                                })
                                .child(origin_label),
                        )
                    })
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .cursor_text()
                            .child(title_el),
                    )
                    .when(
                        is_waiting
                            || is_settled
                            || resolved.effective_status == UiSurfaceStatus::Streaming,
                        |this| {
                            this.child(
                                div()
                                    .flex_none()
                                    .rounded_full()
                                    .px_2()
                                    .py(px(1.0))
                                    .text_xs()
                                    .font_medium()
                                    .bg(status_color.opacity(0.14))
                                    .text_color(status_color)
                                    .child(resolved.status_badge()),
                            )
                        },
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .when(is_passive_card, |this| {
                        this.opacity(0.0)
                            .group_hover(card_hover_group.clone(), |style| style.opacity(1.0))
                    })
                    .child(
                        Button::new(format!("ui-surface-pin:{surface_id}"))
                            .xsmall()
                            .ghost()
                            .icon(if is_pinned {
                                IconName::StarFill
                            } else {
                                IconName::Star
                            })
                            .tooltip(if is_pinned {
                                locale::text("Unpin view", "取消置顶视图", "取消釘選檢視")
                            } else {
                                locale::text("Pin to top", "置顶到会话顶部", "釘選到會話頂部")
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_ui_surface_pin(pin_surface.clone(), !is_pinned, cx);
                            })),
                    )
                    .child(
                        Button::new(format!("ui-surface-annotate:{surface_id}"))
                            .xsmall()
                            .when(pin_mode, Button::primary)
                            .when(!pin_mode, Button::ghost)
                            .disabled(viewing_history)
                            .icon(
                                Icon::default()
                                    .path(if pin_mode || open_pin_count > 0 {
                                        "icons/vibex/pin-filled.svg"
                                    } else {
                                        "icons/vibex/pin.svg"
                                    })
                                    .size(px(13.0)),
                            )
                            .label(if open_pin_count > 0 {
                                format!(
                                    "{} ({open_pin_count})",
                                    locale::text("Pin", "批注", "批註")
                                )
                            } else {
                                locale::text("Pin", "批注", "批註").to_string()
                            })
                            .tooltip(locale::text(
                                "Drop spatial comment pins on this card",
                                "在卡片上插图钉批注改稿",
                                "在卡片上插圖釘批註改稿",
                            ))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_artifact_pin_mode(pin_toggle_surface_id.clone(), cx);
                            })),
                    )
                    .child(
                        Button::new(format!("ui-surface-quote:{surface_id}"))
                            .xsmall()
                            .ghost()
                            .label(locale::text("Quote", "引用", "引用"))
                            .tooltip(locale::text(
                                "Quote in follow-up message",
                                "引用并追问",
                                "引用並追問",
                            ))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.quote_ui_surface(&quote_surface, window, cx);
                            })),
                    )
                    .child(
                        Button::new(format!("ui-surface-copy-md:{surface_id}"))
                            .xsmall()
                            .ghost()
                            .icon(IconName::Copy)
                            .tooltip(locale::text(
                                "Copy Markdown",
                                "复制 Markdown",
                                "複製 Markdown",
                            ))
                            .on_click(cx.listener(move |_this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    copy_markdown.clone(),
                                ));
                            })),
                    )
                    .when(surface.spec.is_some(), |this| {
                        this.child(
                            Button::new(format!("ui-surface-toggle-json:{surface_id}"))
                                .xsmall()
                                .ghost()
                                .label(if show_raw_json {
                                    locale::text("Card", "卡片", "卡片")
                                } else {
                                    "JSON"
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let entry = this
                                        .ui_surface_forms
                                        .entry(toggle_json_id.clone())
                                        .or_default();
                                    entry.show_raw_json = !entry.show_raw_json;
                                    this.invalidate_ui_surface_turn_measurement(&toggle_json_id);
                                    cx.notify();
                                })),
                        )
                    })
                    .when(is_settled, |this| {
                        this.child(
                            Button::new(format!("ui-surface-collapse:{surface_id}"))
                                .xsmall()
                                .ghost()
                                .icon(IconName::ChevronUp)
                                .tooltip(locale::text("Collapse", "收起", "收起"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let entry = this
                                        .ui_surface_forms
                                        .entry(collapse_id.clone())
                                        .or_default();
                                    entry.expanded_after_settled = false;
                                    this.invalidate_ui_surface_turn_measurement(&collapse_id);
                                    cx.notify();
                                })),
                        )
                    }),
            );

        let body: AnyElement = if show_raw_json {
            let pretty = surface
                .spec
                .as_ref()
                .and_then(|spec| serde_json::to_string_pretty(spec).ok())
                .unwrap_or_else(|| ui_surface_copy_markdown(&surface));
            let pretty_el = self.ui_surface_selectable_text(
                &surface_id,
                revision,
                "raw-json",
                pretty,
                window,
                cx,
            );
            div()
                .w_full()
                .min_w_0()
                .whitespace_normal()
                .overflow_hidden()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().secondary)
                .p_2()
                .text_xs()
                .font_family(cx.theme().mono_font_family.clone())
                .text_color(cx.theme().foreground)
                .cursor_text()
                .child(pretty_el)
                .into_any_element()
        } else if let Some(spec) = &surface.spec {
            self.render_ui_node(
                &surface,
                &spec.root,
                is_waiting,
                resolved.action.as_ref(),
                window,
                cx,
            )
        } else {
            let fallback_el = self.ui_surface_selectable_text(
                &surface_id,
                revision,
                "fallback-markdown",
                surface.fallback_markdown.clone(),
                window,
                cx,
            );
            div()
                .w_full()
                .min_w_0()
                .whitespace_normal()
                .overflow_hidden()
                .text_sm()
                .line_height(relative(1.5))
                .text_color(cx.theme().foreground)
                .cursor_text()
                .child(fallback_el)
                .into_any_element()
        };

        let has_explicit_submit = surface
            .spec
            .as_ref()
            .is_some_and(|spec| !spec.buttons().is_empty());
        let has_inputs = surface
            .spec
            .as_ref()
            .is_some_and(|spec| spec.input_field_count() > 0);
        let needs_default_submit = is_waiting && has_inputs && !has_explicit_submit;

        let dismiss_surface = surface.clone();
        let default_submit_surface = surface.clone();
        let footer = is_waiting.then(|| {
            h_flex()
                .w_full()
                .min_w_0()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .pt_2()
                .border_t_1()
                .border_color(cx.theme().border.opacity(0.6))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .whitespace_normal()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(if surface.interaction == UiInteractionMode::Blocking {
                            locale::text(
                                "Agent is waiting for your input",
                                "Agent 正在等待你的输入",
                                "Agent 正在等待你的輸入",
                            )
                        } else {
                            locale::text("Interactive card", "交互卡片", "互動卡片")
                        }),
                )
                .child(
                    h_flex()
                        .flex_none()
                        .items_center()
                        .gap_2()
                        .child(
                            Button::new(format!("ui-surface-dismiss:{surface_id}"))
                                .small()
                                .ghost()
                                .icon(IconName::Close)
                                .label(locale::text("Dismiss", "关闭", "關閉"))
                                .disabled(self.agent_action_pending)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.dismiss_ui_surface(
                                        dismiss_surface.clone(),
                                        Some("user_dismissed".to_string()),
                                        cx,
                                    );
                                })),
                        )
                        .when(needs_default_submit, |this| {
                            this.child(
                                Button::new(format!("ui-surface-default-submit:{surface_id}"))
                                    .small()
                                    .primary()
                                    .icon(IconName::Check)
                                    .label(locale::text("Submit", "提交", "提交"))
                                    .disabled(self.agent_action_pending)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.submit_ui_surface(
                                            default_submit_surface.clone(),
                                            Some("submit".to_string()),
                                            Some("Submit".to_string()),
                                            cx,
                                        );
                                    })),
                            )
                        }),
                )
        });

        let version_bar = {
            let sid_rev = surface_id.clone();
            let sid_delta = surface_id.clone();
            artifact_pins::render_version_switcher_bar(
                &surface_id,
                &revisions,
                viewed_revision,
                show_delta,
                move |rev, this, cx| {
                    this.select_artifact_revision(sid_rev.clone(), rev, latest_revision, cx);
                },
                move |this, cx| {
                    this.toggle_artifact_revision_delta(sid_delta.clone(), cx);
                },
                cx,
            )
        };

        let pin_overlay = {
            let sid_drop = surface_id.clone();
            let sid_select = surface_id.clone();
            artifact_pins::render_pin_overlay(
                &surface_id,
                &surface_pins,
                pin_mode,
                active_pin_id.as_deref(),
                move |pos, this, window, cx| {
                    this.drop_artifact_pin_at(sid_drop.clone(), revision, pos, window, cx);
                },
                move |pid, this, window, cx| {
                    this.select_artifact_pin(sid_select.clone(), pid, window, cx);
                },
                cx,
            )
        };

        let pin_tray = {
            let sid_select = surface_id.clone();
            let sid_save = surface_id.clone();
            let sid_resolve = surface_id.clone();
            let sid_delete = surface_id.clone();
            let pin_input = self.artifact_pin_input.clone();
            artifact_pins::render_pin_comments_tray(
                &surface,
                &surface_pins,
                active_pin_id.as_deref(),
                &pin_input,
                move |pid, this, window, cx| {
                    this.select_artifact_pin(sid_select.clone(), pid, window, cx);
                },
                move |pid, this, window, cx| {
                    this.save_artifact_pin_comment(sid_save.clone(), pid, window, cx);
                },
                move |pid, this, cx| {
                    this.toggle_artifact_pin_resolved(sid_resolve.clone(), pid, cx);
                },
                move |pid, this, window, cx| {
                    this.delete_artifact_pin_with_undo(sid_delete.clone(), pid, window, cx);
                },
                move |this, window, cx| {
                    this.dispatch_artifact_pins_to_agent(dispatch_pins_surface.clone(), window, cx);
                },
                cx,
            )
        };

        let bounds_cell = self.artifact_pin_store.bounds_cell();
        let bounds_sid = surface_id.clone();
        let wrapped_body = div()
            .relative()
            .w_full()
            .min_w_0()
            .on_prepaint(move |bounds, _, _| {
                bounds_cell.borrow_mut().insert(bounds_sid.clone(), bounds);
            })
            .child(body)
            .when_some(pin_overlay, |this, overlay| this.child(overlay));

        v_flex()
            .id(row.id.clone())
            .group(card_hover_group)
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .gap_3()
            .rounded(px(12.0))
            .border_1()
            .border_color(border_color)
            .bg(card_bg)
            .px_4()
            .py_3p5()
            .child(header)
            .when_some(version_bar, |this, bar| this.child(bar))
            .when_some(subtitle_el, |this, subtitle| {
                this.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .whitespace_normal()
                        .overflow_hidden()
                        .text_xs()
                        .line_height(relative(1.45))
                        .text_color(cx.theme().muted_foreground)
                        .cursor_text()
                        .child(subtitle),
                )
            })
            .child(wrapped_body)
            .when_some(pin_tray, |this, tray| this.child(tray))
            .when_some(submit_error_el, |this, err| {
                this.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .whitespace_normal()
                        .overflow_hidden()
                        .rounded_md()
                        .border_1()
                        .border_color(cx.theme().danger.opacity(0.45))
                        .bg(cx.theme().danger.opacity(0.08))
                        .px_2p5()
                        .py_1p5()
                        .text_xs()
                        .text_color(cx.theme().danger)
                        .cursor_text()
                        .child(err),
                )
            })
            .when_some(footer, |this, footer| this.child(footer))
            .context_menu(move |menu, window, cx| {
                let Some(entity) = menu_entity.upgrade() else {
                    return menu;
                };
                let context = menu_context.clone();
                entity.update(cx, |this, cx| {
                    this.build_ui_surface_context_menu(
                        menu,
                        window,
                        cx,
                        menu_entity.clone(),
                        context,
                    )
                })
            })
            .into_any_element()
    }

    fn render_collapsed_ui_surface_row(
        &mut self,
        row: &TimelineRow,
        resolved: &ResolvedUiSurface,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let surface_id = resolved.payload.surface_id.to_string();
        let revision = resolved.payload.revision;
        self.prepare_ui_surface_selection_handles(&surface_id, revision);
        let status_color = match resolved.effective_status {
            UiSurfaceStatus::Settled => cx.theme().success,
            UiSurfaceStatus::Error => cx.theme().danger,
            _ => cx.theme().muted_foreground,
        };
        let status_icon = match resolved.effective_status {
            UiSurfaceStatus::Settled => IconName::CircleCheck,
            UiSurfaceStatus::Error => IconName::CircleX,
            _ => IconName::Dash,
        };
        let summary = resolved.summary_line();
        let expand_id = surface_id.clone();
        let title_el = self.ui_surface_selectable_text(
            &surface_id,
            revision,
            "collapsed-title",
            resolved.payload.title.clone(),
            window,
            cx,
        );
        let summary_el = (!summary.is_empty()).then(|| {
            self.ui_surface_selectable_text(
                &surface_id,
                revision,
                "collapsed-summary",
                format!("· {summary}"),
                window,
                cx,
            )
        });
        let menu_entity = cx.weak_entity();
        let menu_context = UiSurfaceMenuContext {
            resolved: resolved.clone(),
            timestamp_ms: self.timeline_row_timestamp(row),
            row_is_live_view: self.timeline.session_id.as_ref() == self.view_session_id.as_ref(),
            can_export_png: false,
        };

        h_flex()
            .id(row.id.clone())
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .items_center()
            .gap_2()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border.opacity(0.75))
            .bg(cx.theme().secondary.opacity(0.32))
            .px_2p5()
            .py_1p5()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                if TextSelection::has_selection(window, cx) {
                    return;
                }
                let entry = this.ui_surface_forms.entry(expand_id.clone()).or_default();
                entry.expanded_after_settled = true;
                this.invalidate_ui_surface_turn_measurement(&expand_id);
                cx.notify();
            }))
            .child(
                Icon::new(status_icon)
                    .size(px(14.0))
                    .flex_none()
                    .text_color(status_color),
            )
            .child(
                div()
                    .flex_none()
                    .rounded_full()
                    .px_1p5()
                    .py(px(1.0))
                    .text_xs()
                    .bg(cx.theme().info.opacity(0.14))
                    .text_color(cx.theme().info)
                    .child(resolved.payload.origin_label.clone()),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .font_medium()
                    .text_color(cx.theme().foreground)
                    .cursor_text()
                    .child(title_el),
            )
            .when_some(summary_el, |this, summary| {
                this.child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .cursor_text()
                        .child(summary),
                )
            })
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .font_medium()
                    .text_color(status_color)
                    .child(resolved.status_badge()),
            )
            .child(
                Icon::new(IconName::ChevronRight)
                    .size(px(14.0))
                    .flex_none()
                    .text_color(cx.theme().muted_foreground),
            )
            .context_menu(move |menu, window, cx| {
                let Some(entity) = menu_entity.upgrade() else {
                    return menu;
                };
                let context = menu_context.clone();
                entity.update(cx, |this, cx| {
                    this.build_ui_surface_context_menu(
                        menu,
                        window,
                        cx,
                        menu_entity.clone(),
                        context,
                    )
                })
            })
            .into_any_element()
    }

    #[allow(clippy::only_used_in_recursion)]
    fn render_ui_node(
        &mut self,
        surface: &UiSurfacePayload,
        node: &UiNode,
        interactive: bool,
        settled_action: Option<&UiSurfaceActionPayload>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let surface_id = surface.surface_id.as_str();
        let revision = surface.revision;
        let node_id = node.id.as_str();
        match &node.kind {
            UiNodeKind::Stack {
                direction,
                gap,
                children,
            } => {
                let rendered: Vec<AnyElement> = children
                    .iter()
                    .map(|child| {
                        self.render_ui_node(surface, child, interactive, settled_action, window, cx)
                    })
                    .collect();
                let spacing = ui_gap_px(*gap);
                match direction {
                    UiStackDirection::Vertical => v_flex()
                        .w_full()
                        .min_w_0()
                        .gap(px(spacing))
                        .children(rendered)
                        .into_any_element(),
                    UiStackDirection::Horizontal => h_flex()
                        .w_full()
                        .min_w_0()
                        .flex_wrap()
                        .items_center()
                        .gap(px(spacing))
                        .children(rendered)
                        .into_any_element(),
                }
            }
            UiNodeKind::Grid {
                columns,
                gap,
                children,
            } => {
                let seen_width = f32::from(self.timeline_list_seen_width);
                let available_width = (seen_width > 0.0).then(|| (seen_width - 64.0).max(0.0));
                let cols = effective_grid_columns(*columns, available_width);
                let spacing = ui_gap_px(*gap);
                let mut rows = Vec::new();
                for chunk in children.chunks(cols) {
                    let row_items: Vec<AnyElement> = chunk
                        .iter()
                        .map(|child| {
                            v_flex()
                                .min_w_0()
                                .flex_1()
                                .overflow_hidden()
                                .child(self.render_ui_node(
                                    surface,
                                    child,
                                    interactive,
                                    settled_action,
                                    window,
                                    cx,
                                ))
                                .into_any_element()
                        })
                        .collect();
                    rows.push(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_stretch()
                            .gap(px(spacing))
                            .children(row_items)
                            .into_any_element(),
                    );
                }
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap(px(spacing))
                    .children(rows)
                    .into_any_element()
            }
            UiNodeKind::Section {
                title,
                subtitle,
                children,
            } => {
                let title_el = self.ui_surface_selectable_text(
                    surface_id,
                    revision,
                    format!("{node_id}:title"),
                    title.clone(),
                    window,
                    cx,
                );
                let subtitle_el = subtitle.clone().map(|sub| {
                    self.ui_surface_selectable_text(
                        surface_id,
                        revision,
                        format!("{node_id}:subtitle"),
                        sub,
                        window,
                        cx,
                    )
                });
                let rendered: Vec<AnyElement> = children
                    .iter()
                    .map(|child| {
                        self.render_ui_node(surface, child, interactive, settled_action, window, cx)
                    })
                    .collect();
                v_flex()
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .gap_2()
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().border.opacity(0.7))
                    .bg(cx.theme().background.opacity(0.55))
                    .p_2p5()
                    .child(
                        v_flex()
                            .w_full()
                            .min_w_0()
                            .gap_0p5()
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .whitespace_normal()
                                    .text_sm()
                                    .font_semibold()
                                    .text_color(cx.theme().foreground)
                                    .cursor_text()
                                    .child(title_el),
                            )
                            .when_some(subtitle_el, |this, sub| {
                                this.child(
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .whitespace_normal()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .cursor_text()
                                        .child(sub),
                                )
                            }),
                    )
                    .children(rendered)
                    .into_any_element()
            }
            UiNodeKind::Divider => div()
                .w_full()
                .h(px(1.0))
                .bg(cx.theme().border.opacity(0.8))
                .into_any_element(),
            UiNodeKind::Text {
                text,
                tone,
                emphasis,
                monospace,
            } => {
                let text_el = self.ui_surface_selectable_text(
                    surface_id,
                    revision,
                    format!("{node_id}:text"),
                    text.clone(),
                    window,
                    cx,
                );
                let color = ui_tone_color(*tone, cx);
                let mut el = div()
                    .w_full()
                    .min_w_0()
                    .whitespace_normal()
                    .overflow_hidden()
                    .text_sm()
                    .line_height(relative(1.5))
                    .text_color(color)
                    .cursor_text();
                if *emphasis {
                    el = el.font_semibold();
                }
                if *monospace {
                    el = el
                        .font_family(cx.theme().mono_font_family.clone())
                        .rounded_md()
                        .bg(cx.theme().secondary)
                        .px_2()
                        .py_1()
                        .text_xs();
                }
                el.child(text_el).into_any_element()
            }
            UiNodeKind::Metric {
                label,
                value,
                delta,
                tone,
            } => {
                let label_text = SharedString::from(label.clone());
                let value_text = SharedString::from(value.clone());
                let label_handle = (!label_text.is_empty()).then(|| {
                    self.ui_surface_selection_handle(
                        surface_id,
                        revision,
                        &format!("{node_id}:label"),
                        &label_text,
                        window,
                        cx,
                    )
                });
                let value_handle = (!value_text.is_empty()).then(|| {
                    self.ui_surface_selection_handle(
                        surface_id,
                        revision,
                        &format!("{node_id}:value"),
                        &value_text,
                        window,
                        cx,
                    )
                });
                let delta_handle = delta.as_deref().and_then(|d| {
                    let delta_text = SharedString::from(d.to_string());
                    (!delta_text.is_empty()).then(|| {
                        self.ui_surface_selection_handle(
                            surface_id,
                            revision,
                            &format!("{node_id}:delta"),
                            &delta_text,
                            window,
                            cx,
                        )
                    })
                });
                let tone_color = ui_tone_color(*tone, cx);
                render_metric_card_with_selection(
                    label,
                    value,
                    delta.as_deref(),
                    tone_color,
                    Some(MetricSelectionSlots {
                        id_prefix: format!("{surface_id}:{node_id}"),
                        label_handle,
                        value_handle,
                        delta_handle,
                    }),
                    None,
                    cx,
                )
                .into_any_element()
            }
            UiNodeKind::Badge { label, tone } => {
                let label_el = self.ui_surface_selectable_text(
                    surface_id,
                    revision,
                    format!("{node_id}:badge"),
                    label.clone(),
                    window,
                    cx,
                );
                let tone_color = ui_tone_color(*tone, cx);
                div()
                    .flex_none()
                    .max_w_full()
                    .min_w_0()
                    .truncate()
                    .rounded_full()
                    .px_2()
                    .py(px(2.0))
                    .text_xs()
                    .font_medium()
                    .bg(tone_color.opacity(0.14))
                    .text_color(tone_color)
                    .cursor_text()
                    .child(label_el)
                    .into_any_element()
            }
            UiNodeKind::Kv { items } => {
                let rows: Vec<AnyElement> = items
                    .iter()
                    .enumerate()
                    .map(|(idx, item)| {
                        let key_el = self.ui_surface_selectable_text(
                            surface_id,
                            revision,
                            format!("{node_id}:kv:{idx}:k"),
                            item.key.clone(),
                            window,
                            cx,
                        );
                        let value_el = self.ui_surface_selectable_text(
                            surface_id,
                            revision,
                            format!("{node_id}:kv:{idx}:v"),
                            item.value.clone(),
                            window,
                            cx,
                        );
                        let value_color = item
                            .tone
                            .map(|tone| ui_tone_color(tone, cx))
                            .unwrap_or_else(|| cx.theme().foreground);
                        let align_left =
                            display_text_width(&item.value) > 40 || item.value.contains('\n');
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_start()
                            .justify_between()
                            .gap_3()
                            .px_2p5()
                            .py_1p5()
                            .when(idx > 0, |this| {
                                this.border_t_1()
                                    .border_color(cx.theme().border.opacity(0.5))
                            })
                            .child(
                                div()
                                    .min_w_0()
                                    .max_w(relative(0.42))
                                    .whitespace_normal()
                                    .overflow_hidden()
                                    .text_xs()
                                    .line_height(relative(1.45))
                                    .text_color(cx.theme().muted_foreground)
                                    .cursor_text()
                                    .child(key_el),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .whitespace_normal()
                                    .overflow_hidden()
                                    .when(!align_left, |this| this.text_right())
                                    .text_xs()
                                    .line_height(relative(1.45))
                                    .font_medium()
                                    .text_color(value_color)
                                    .cursor_text()
                                    .child(value_el),
                            )
                            .into_any_element()
                    })
                    .collect();
                v_flex()
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().border.opacity(0.7))
                    .bg(cx.theme().background.opacity(0.5))
                    .children(rows)
                    .into_any_element()
            }
            UiNodeKind::Table { columns, rows } => {
                let surface_id_str = surface.surface_id.to_string();
                let table_node_id = node.id.clone();
                let selected_row_idx = self
                    .ui_surface_forms
                    .get(&surface_id_str)
                    .and_then(|form| form.selected_table_row(&table_node_id));
                let col_weights = compute_table_column_weights(columns, rows);
                let header_cells: Vec<AnyElement> = columns
                    .iter()
                    .enumerate()
                    .map(|(col_idx, col)| {
                        let weight = col_weights.get(col_idx).copied().unwrap_or(1.0);
                        let label_el = self.ui_surface_selectable_text(
                            &surface_id_str,
                            revision,
                            format!("{table_node_id}:th:{col_idx}"),
                            col.label.clone(),
                            window,
                            cx,
                        );
                        flex_column_cell(weight)
                            .whitespace_normal()
                            .overflow_hidden()
                            .text_xs()
                            .line_height(relative(1.4))
                            .font_semibold()
                            .text_color(cx.theme().muted_foreground)
                            .cursor_text()
                            .child(label_el)
                            .into_any_element()
                    })
                    .collect();

                let body_rows: Vec<AnyElement> = rows
                    .iter()
                    .enumerate()
                    .map(|(row_idx, row_cells)| {
                        let is_selected = selected_row_idx == Some(row_idx);
                        let sid = surface_id_str.clone();
                        let tid = table_node_id.clone();
                        let quote_ref =
                            build_table_row_quote_reference(surface, columns, row_idx, row_cells);
                        let copy_text = format_table_row_copy_text(columns, row_cells);
                        let collapse_sid = surface_id_str.clone();
                        let collapse_tid = table_node_id.clone();
                        let row_detail_title = row_cells
                            .iter()
                            .find(|cell| !cell.trim().is_empty())
                            .cloned()
                            .unwrap_or_default();

                        let rendered_cells: Vec<AnyElement> = columns
                            .iter()
                            .enumerate()
                            .map(|(col_idx, _)| {
                                let weight = col_weights.get(col_idx).copied().unwrap_or(1.0);
                                let cell = row_cells.get(col_idx).cloned().unwrap_or_default();
                                let cell_el = self.ui_surface_selectable_text(
                                    &surface_id_str,
                                    revision,
                                    format!("{table_node_id}:td:{row_idx}:{col_idx}"),
                                    cell,
                                    window,
                                    cx,
                                );
                                flex_column_cell(weight)
                                    .whitespace_normal()
                                    .overflow_hidden()
                                    .text_xs()
                                    .line_height(relative(1.45))
                                    .text_color(cx.theme().foreground)
                                    .cursor_text()
                                    .child(cell_el)
                                    .into_any_element()
                            })
                            .collect();

                        let detail_panel = is_selected.then(|| {
                            let detail_title_el = (!row_detail_title.is_empty()).then(|| {
                                self.ui_surface_selectable_text(
                                    &surface_id_str,
                                    revision,
                                    format!("{table_node_id}:detail-title:{row_idx}"),
                                    row_detail_title.clone(),
                                    window,
                                    cx,
                                )
                            });
                            let detail_fields: Vec<AnyElement> = columns
                                .iter()
                                .enumerate()
                                .map(|(col_idx, col)| {
                                    let value = row_cells
                                        .get(col_idx)
                                        .map(|s| s.trim())
                                        .filter(|s| !s.is_empty())
                                        .unwrap_or("—")
                                        .to_string();
                                    let col_label_el = self.ui_surface_selectable_text(
                                        &surface_id_str,
                                        revision,
                                        format!("{table_node_id}:detail-k:{row_idx}:{col_idx}"),
                                        col.label.clone(),
                                        window,
                                        cx,
                                    );
                                    let col_value_el = self.ui_surface_selectable_text(
                                        &surface_id_str,
                                        revision,
                                        format!("{table_node_id}:detail-v:{row_idx}:{col_idx}"),
                                        value,
                                        window,
                                        cx,
                                    );
                                    v_flex()
                                        .w_full()
                                        .min_w_0()
                                        .gap_0p5()
                                        .when(col_idx > 0, |this| {
                                            this.pt_1p5()
                                                .border_t_1()
                                                .border_color(cx.theme().border.opacity(0.45))
                                        })
                                        .child(
                                            div()
                                                .w_full()
                                                .min_w_0()
                                                .whitespace_normal()
                                                .text_xs()
                                                .font_semibold()
                                                .text_color(cx.theme().muted_foreground)
                                                .cursor_text()
                                                .child(col_label_el),
                                        )
                                        .child(
                                            div()
                                                .w_full()
                                                .min_w_0()
                                                .whitespace_normal()
                                                .overflow_hidden()
                                                .text_xs()
                                                .line_height(relative(1.55))
                                                .text_color(cx.theme().foreground)
                                                .cursor_text()
                                                .child(col_value_el),
                                        )
                                        .into_any_element()
                                })
                                .collect();

                            v_flex()
                                .id(format!(
                                    "ui-table-row-detail:{surface_id_str}:{table_node_id}:{row_idx}"
                                ))
                                .w_full()
                                .min_w_0()
                                .gap_2()
                                .border_t_1()
                                .border_color(cx.theme().primary.opacity(0.25))
                                .bg(cx.theme().background.opacity(0.85))
                                .px_3()
                                .py_2p5()
                                .child(
                                    h_flex()
                                        .w_full()
                                        .min_w_0()
                                        .items_center()
                                        .justify_between()
                                        .gap_2()
                                        .child(
                                            h_flex()
                                                .min_w_0()
                                                .flex_1()
                                                .items_center()
                                                .gap_1p5()
                                                .child(
                                                    div()
                                                        .flex_none()
                                                        .rounded(px(4.0))
                                                        .bg(cx.theme().primary.opacity(0.14))
                                                        .px_1p5()
                                                        .py(px(1.0))
                                                        .text_xs()
                                                        .font_semibold()
                                                        .text_color(cx.theme().primary)
                                                        .child(format!(
                                                            "{} #{}",
                                                            locale::text(
                                                                "Details",
                                                                "详情",
                                                                "詳情",
                                                            ),
                                                            row_idx + 1
                                                        )),
                                                )
                                                .when_some(detail_title_el, |this, title| {
                                                    this.child(
                                                        div()
                                                            .min_w_0()
                                                            .flex_1()
                                                            .truncate()
                                                            .text_xs()
                                                            .font_medium()
                                                            .text_color(
                                                                cx.theme().muted_foreground,
                                                            )
                                                            .cursor_text()
                                                            .child(title),
                                                    )
                                                }),
                                        )
                                        .child(
                                            h_flex()
                                                .flex_none()
                                                .items_center()
                                                .gap_1()
                                                .child(
                                                    Button::new(format!(
                                                        "ui-table-row-quote:{surface_id_str}:{table_node_id}:{row_idx}"
                                                    ))
                                                    .xsmall()
                                                    .ghost()
                                                    .label(locale::text(
                                                        "Quote row",
                                                        "引用此行",
                                                        "引用此行",
                                                    ))
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.quote_ui_surface_reference(
                                                                quote_ref.clone(),
                                                                window,
                                                                cx,
                                                            );
                                                        },
                                                    )),
                                                )
                                                .child(
                                                    Button::new(format!(
                                                        "ui-table-row-copy:{surface_id_str}:{table_node_id}:{row_idx}"
                                                    ))
                                                    .xsmall()
                                                    .ghost()
                                                    .icon(IconName::Copy)
                                                    .label(locale::text(
                                                        "Copy",
                                                        "复制",
                                                        "複製",
                                                    ))
                                                    .on_click(cx.listener(
                                                        move |_, _, _, cx| {
                                                            cx.write_to_clipboard(
                                                                ClipboardItem::new_string(
                                                                    copy_text.clone(),
                                                                ),
                                                            );
                                                        },
                                                    )),
                                                )
                                                .child(
                                                    Button::new(format!(
                                                        "ui-table-row-close:{surface_id_str}:{table_node_id}:{row_idx}"
                                                    ))
                                                    .xsmall()
                                                    .ghost()
                                                    .label(locale::text(
                                                        "Collapse",
                                                        "收起",
                                                        "收起",
                                                    ))
                                                    .on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            let form = this
                                                                .ui_surface_forms
                                                                .entry(collapse_sid.clone())
                                                                .or_default();
                                                            form.toggle_table_row(
                                                                collapse_tid.clone(),
                                                                row_idx,
                                                            );
                                                            this.invalidate_ui_surface_turn_measurement(
                                                                &collapse_sid,
                                                            );
                                                            cx.notify();
                                                        },
                                                    )),
                                                ),
                                        ),
                                )
                                .child(
                                    v_flex()
                                        .w_full()
                                        .min_w_0()
                                        .gap_2()
                                        .children(detail_fields),
                                )
                                .into_any_element()
                        });

                        v_flex()
                            .w_full()
                            .min_w_0()
                            .border_t_1()
                            .border_color(cx.theme().border.opacity(0.55))
                            .child(
                                h_flex()
                                    .id(format!(
                                        "ui-table-row:{surface_id_str}:{table_node_id}:{row_idx}"
                                    ))
                                    .w_full()
                                    .min_w_0()
                                    .items_start()
                                    .px_2p5()
                                    .py_2()
                                    .gap_2()
                                    .cursor_pointer()
                                    .when(is_selected, |this| {
                                        this.bg(cx.theme().primary.opacity(0.12))
                                    })
                                    .when(!is_selected, |this| {
                                        this.hover(|style| {
                                            style.bg(cx.theme().secondary.opacity(0.42))
                                        })
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if TextSelection::has_selection(window, cx) {
                                            return;
                                        }
                                        let form =
                                            this.ui_surface_forms.entry(sid.clone()).or_default();
                                        form.toggle_table_row(tid.clone(), row_idx);
                                        this.invalidate_ui_surface_turn_measurement(&sid);
                                        cx.notify();
                                    }))
                                    .children(rendered_cells)
                                    .child(
                                        div()
                                            .w(px(16.0))
                                            .flex_none()
                                            .pt(px(2.0))
                                            .flex()
                                            .justify_end()
                                            .child(
                                                Icon::new(if is_selected {
                                                    IconName::ChevronDown
                                                } else {
                                                    IconName::ChevronRight
                                                })
                                                .size(px(12.0))
                                                .text_color(if is_selected {
                                                    cx.theme().primary
                                                } else {
                                                    cx.theme().muted_foreground.opacity(0.7)
                                                }),
                                            ),
                                    ),
                            )
                            .when_some(detail_panel, |this, panel| this.child(panel))
                            .into_any_element()
                    })
                    .collect();

                v_flex()
                    .w_full()
                    .min_w_0()
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().border.opacity(0.75))
                    .overflow_hidden()
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_start()
                            .bg(cx.theme().secondary.opacity(0.75))
                            .px_2p5()
                            .py_1p5()
                            .gap_2()
                            .children(header_cells)
                            .child(div().w(px(16.0)).flex_none()),
                    )
                    .children(body_rows)
                    .into_any_element()
            }
            UiNodeKind::Callout { title, text, tone } => {
                let heading_el = title.clone().map(|heading| {
                    self.ui_surface_selectable_text(
                        surface_id,
                        revision,
                        format!("{node_id}:title"),
                        heading,
                        window,
                        cx,
                    )
                });
                let body_el = self.ui_surface_selectable_text(
                    surface_id,
                    revision,
                    format!("{node_id}:text"),
                    text.clone(),
                    window,
                    cx,
                );
                let tone_color = ui_tone_color(*tone, cx);
                v_flex()
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .gap_1()
                    .rounded_md()
                    .border_1()
                    .border_color(tone_color.opacity(0.35))
                    .border_l_2()
                    .bg(tone_color.opacity(0.08))
                    .px_3()
                    .py_2()
                    .when_some(heading_el, |this, heading| {
                        this.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .whitespace_normal()
                                .text_xs()
                                .font_semibold()
                                .text_color(tone_color)
                                .cursor_text()
                                .child(heading),
                        )
                    })
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .whitespace_normal()
                            .overflow_hidden()
                            .text_sm()
                            .line_height(relative(1.45))
                            .text_color(cx.theme().foreground)
                            .cursor_text()
                            .child(body_el),
                    )
                    .into_any_element()
            }
            UiNodeKind::FileLink {
                path,
                line,
                end_line,
                label,
            } => {
                let display = label.clone().unwrap_or_else(|| match (line, end_line) {
                    (Some(start), Some(end)) if end > start => format!("{path}:{start}-{end}"),
                    (Some(start), _) => format!("{path}:{start}"),
                    _ => path.clone(),
                });
                let open_path = path.clone();
                Button::new(format!("ui-surface-file:{surface_id}:{}", node.id))
                    .xsmall()
                    .secondary()
                    .max_w_full()
                    .icon(IconName::File)
                    .label(display)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_code_file(open_path.clone(), window, cx);
                    }))
                    .into_any_element()
            }
            UiNodeKind::TextInput {
                state_key,
                label,
                description,
                required,
                ..
            } => {
                let key = Self::ui_surface_input_key(surface_id, state_key);
                let field_error = self
                    .ui_surface_forms
                    .get(surface_id)
                    .and_then(|form| form.field_errors.get(state_key).cloned());
                let recorded_value = settled_action
                    .and_then(|a| a.values.get(state_key))
                    .map(format_json_value)
                    .or_else(|| {
                        self.ui_surface_forms
                            .get(surface_id)
                            .map(|f| f.string_value(state_key))
                    })
                    .unwrap_or_default();
                let label_el = self.render_ui_field_label(
                    surface_id,
                    revision,
                    &format!("{node_id}:label"),
                    label,
                    *required,
                    window,
                    cx,
                );
                let desc_el = description.clone().map(|desc| {
                    self.ui_surface_selectable_text(
                        surface_id,
                        revision,
                        format!("{node_id}:desc"),
                        desc,
                        window,
                        cx,
                    )
                });
                let err_el = field_error.map(|err| {
                    self.ui_surface_selectable_text(
                        surface_id,
                        revision,
                        format!("{node_id}:err"),
                        err,
                        window,
                        cx,
                    )
                });
                let control_el = if interactive {
                    if let Some(input_entity) = self.ui_surface_inputs.get(&key) {
                        match input_entity {
                            UiSurfaceInputEntity::Single(entity) => {
                                Input::new(entity).small().into_any_element()
                            }
                            UiSurfaceInputEntity::Multi(entity) => Textarea::new(entity)
                                .small()
                                .w_full()
                                .h(px(72.0))
                                .into_any_element(),
                        }
                    } else {
                        let val_el = self.ui_surface_selectable_text(
                            surface_id,
                            revision,
                            format!("{node_id}:value"),
                            recorded_value,
                            window,
                            cx,
                        );
                        div()
                            .w_full()
                            .min_w_0()
                            .whitespace_normal()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .cursor_text()
                            .child(val_el)
                            .into_any_element()
                    }
                } else {
                    let display_value = if recorded_value.is_empty() {
                        "—".to_string()
                    } else {
                        recorded_value
                    };
                    let val_el = self.ui_surface_selectable_text(
                        surface_id,
                        revision,
                        format!("{node_id}:value"),
                        display_value,
                        window,
                        cx,
                    );
                    div()
                        .w_full()
                        .min_w_0()
                        .whitespace_normal()
                        .overflow_hidden()
                        .rounded_md()
                        .border_1()
                        .border_color(cx.theme().border.opacity(0.6))
                        .bg(cx.theme().secondary.opacity(0.4))
                        .px_2p5()
                        .py_1p5()
                        .text_xs()
                        .text_color(cx.theme().foreground)
                        .cursor_text()
                        .child(val_el)
                        .into_any_element()
                };

                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_1()
                    .child(label_el)
                    .when_some(desc_el, |this, desc| {
                        this.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .whitespace_normal()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .cursor_text()
                                .child(desc),
                        )
                    })
                    .child(control_el)
                    .when_some(err_el, |this, err| {
                        this.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .whitespace_normal()
                                .text_xs()
                                .text_color(cx.theme().danger)
                                .cursor_text()
                                .child(err),
                        )
                    })
                    .into_any_element()
            }
            UiNodeKind::Select {
                state_key,
                label,
                description,
                options,
                required,
                ..
            } => {
                let selected_val = if interactive {
                    self.ui_surface_forms
                        .get(surface_id)
                        .map(|f| f.string_value(state_key))
                        .unwrap_or_default()
                } else {
                    settled_action
                        .and_then(|a| a.values.get(state_key))
                        .map(format_json_value)
                        .unwrap_or_default()
                };
                let field_error = self
                    .ui_surface_forms
                    .get(surface_id)
                    .and_then(|form| form.field_errors.get(state_key).cloned());
                let surface_id_owned = surface_id.to_string();
                let key_owned = state_key.clone();
                let label_el = self.render_ui_field_label(
                    surface_id,
                    revision,
                    &format!("{node_id}:label"),
                    label,
                    *required,
                    window,
                    cx,
                );
                let desc_el = description.clone().map(|desc| {
                    self.ui_surface_selectable_text(
                        surface_id,
                        revision,
                        format!("{node_id}:desc"),
                        desc,
                        window,
                        cx,
                    )
                });
                let err_el = field_error.map(|err| {
                    self.ui_surface_selectable_text(
                        surface_id,
                        revision,
                        format!("{node_id}:err"),
                        err,
                        window,
                        cx,
                    )
                });

                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_1p5()
                    .child(label_el)
                    .when_some(desc_el, |this, desc| {
                        this.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .whitespace_normal()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .cursor_text()
                                .child(desc),
                        )
                    })
                    .child(h_flex().w_full().min_w_0().flex_wrap().gap_1p5().children(
                        options.iter().enumerate().map(|(idx, opt)| {
                            let is_selected = selected_val == opt.value;
                            let sid = surface_id_owned.clone();
                            let sk = key_owned.clone();
                            let val = opt.value.clone();
                            let btn = Button::new(format!(
                                "ui-surface-select:{surface_id}:{state_key}:{idx}"
                            ))
                            .small()
                            .max_w_full()
                            .disabled(!interactive || self.agent_action_pending)
                            .label(opt.label.clone());
                            let btn = if is_selected {
                                btn.primary().icon(IconName::Check)
                            } else {
                                btn.secondary()
                            };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                let form = this.ui_surface_forms.entry(sid.clone()).or_default();
                                form.set_string(sk.clone(), val.clone());
                                cx.notify();
                            }))
                        }),
                    ))
                    .when_some(err_el, |this, err| {
                        this.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .whitespace_normal()
                                .text_xs()
                                .text_color(cx.theme().danger)
                                .cursor_text()
                                .child(err),
                        )
                    })
                    .into_any_element()
            }
            UiNodeKind::CheckboxGroup {
                state_key,
                label,
                description,
                options,
                required,
                ..
            } => {
                let checked_values: Vec<String> = if interactive {
                    self.ui_surface_forms
                        .get(surface_id)
                        .map(|f| f.selected_array(state_key))
                        .unwrap_or_default()
                } else {
                    settled_action
                        .and_then(|a| a.values.get(state_key))
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|v| v.as_str().map(ToOwned::to_owned))
                                .collect()
                        })
                        .unwrap_or_default()
                };
                let field_error = self
                    .ui_surface_forms
                    .get(surface_id)
                    .and_then(|form| form.field_errors.get(state_key).cloned());
                let surface_id_owned = surface_id.to_string();
                let key_owned = state_key.clone();
                let label_el = self.render_ui_field_label(
                    surface_id,
                    revision,
                    &format!("{node_id}:label"),
                    label,
                    *required,
                    window,
                    cx,
                );
                let desc_el = description.clone().map(|desc| {
                    self.ui_surface_selectable_text(
                        surface_id,
                        revision,
                        format!("{node_id}:desc"),
                        desc,
                        window,
                        cx,
                    )
                });
                let err_el = field_error.map(|err| {
                    self.ui_surface_selectable_text(
                        surface_id,
                        revision,
                        format!("{node_id}:err"),
                        err,
                        window,
                        cx,
                    )
                });

                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_1p5()
                    .child(label_el)
                    .when_some(desc_el, |this, desc| {
                        this.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .whitespace_normal()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .cursor_text()
                                .child(desc),
                        )
                    })
                    .child(h_flex().w_full().min_w_0().flex_wrap().gap_1p5().children(
                        options.iter().enumerate().map(|(idx, opt)| {
                            let is_checked = checked_values.iter().any(|v| v == &opt.value);
                            let sid = surface_id_owned.clone();
                            let sk = key_owned.clone();
                            let val = opt.value.clone();
                            let btn = Button::new(format!(
                                "ui-surface-check:{surface_id}:{state_key}:{idx}"
                            ))
                            .small()
                            .max_w_full()
                            .disabled(!interactive || self.agent_action_pending)
                            .label(opt.label.clone());
                            let btn = if is_checked {
                                btn.primary().icon(IconName::Check)
                            } else {
                                btn.secondary()
                            };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                let form = this.ui_surface_forms.entry(sid.clone()).or_default();
                                form.toggle_checkbox(&sk, &val);
                                cx.notify();
                            }))
                        }),
                    ))
                    .when_some(err_el, |this, err| {
                        this.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .whitespace_normal()
                                .text_xs()
                                .text_color(cx.theme().danger)
                                .cursor_text()
                                .child(err),
                        )
                    })
                    .into_any_element()
            }
            UiNodeKind::Button {
                action_id,
                label,
                kind,
                ..
            } => {
                let surface_clone = surface.clone();
                let aid = action_id.clone();
                let lbl = label.clone();
                let btn = Button::new(format!(
                    "ui-surface-btn:{surface_id}:{}:{action_id}",
                    node.id
                ))
                .small()
                .max_w_full()
                .label(label.clone())
                .disabled(!interactive || self.agent_action_pending);
                let btn = match kind {
                    UiButtonKind::Primary => btn.primary(),
                    UiButtonKind::Secondary => btn.secondary(),
                    UiButtonKind::Danger => btn.danger(),
                    UiButtonKind::Ghost => btn.ghost(),
                };
                btn.on_click(cx.listener(move |this, _, _, cx| {
                    this.submit_ui_surface(
                        surface_clone.clone(),
                        Some(aid.clone()),
                        Some(lbl.clone()),
                        cx,
                    );
                }))
                .into_any_element()
            }
            UiNodeKind::Tabs { default_tab, tabs } => {
                let active_id = self
                    .ui_surface_forms
                    .get(surface_id)
                    .map(|form| {
                        form.active_tab(&node.id, default_tab.as_deref(), tabs)
                            .to_string()
                    })
                    .unwrap_or_else(|| {
                        default_tab
                            .clone()
                            .or_else(|| tabs.first().map(|t| t.id.clone()))
                            .unwrap_or_default()
                    });
                let active_idx = tabs.iter().position(|tab| tab.id == active_id).unwrap_or(0);
                let sid = surface_id.to_string();
                let nid = node.id.clone();
                let tab_ids: Vec<String> = tabs.iter().map(|tab| tab.id.clone()).collect();
                let tab_bar = (!tabs.is_empty()).then(|| {
                    TabBar::new(format!("ui-surface-tabs:{surface_id}:{}", node.id))
                        .segmented()
                        .small()
                        .selected_index(active_idx)
                        .on_click(cx.listener(move |this, index: &usize, _, cx| {
                            let Some(tid) = tab_ids.get(*index).cloned() else {
                                return;
                            };
                            let form = this.ui_surface_forms.entry(sid.clone()).or_default();
                            form.set_active_tab(nid.clone(), tid);
                            this.invalidate_ui_surface_turn_measurement(&sid);
                            cx.notify();
                        }))
                        .children(tabs.iter().enumerate().map(|(idx, tab)| {
                            let debug_id = format!("ui-surface-tab:{surface_id}:{}:{idx}", node.id);
                            Tab::new()
                                .label(tab.label.clone())
                                .debug_selector(move || debug_id.clone())
                        }))
                });
                let active_children: Vec<AnyElement> = tabs
                    .iter()
                    .find(|tab| tab.id == active_id)
                    .or_else(|| tabs.first())
                    .map(|tab| {
                        tab.children
                            .iter()
                            .map(|child| {
                                self.render_ui_node(
                                    surface,
                                    child,
                                    interactive,
                                    settled_action,
                                    window,
                                    cx,
                                )
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .when_some(tab_bar, |this, tab_bar| {
                        this.child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .pb_1()
                                .border_b_1()
                                .border_color(cx.theme().border.opacity(0.65))
                                .child(tab_bar),
                        )
                    })
                    .children(active_children)
                    .into_any_element()
            }
            UiNodeKind::Chart {
                kind,
                title,
                labels,
                series,
                unit,
            } => {
                let kind_badge = match kind {
                    UiChartKind::Bar => locale::text("Bar", "柱状图", "長條圖"),
                    UiChartKind::Line => locale::text("Line", "折线图", "折線圖"),
                    UiChartKind::Area => locale::text("Area", "面积图", "區域圖"),
                    UiChartKind::Pie => locale::text("Pie", "饼图", "圓餅圖"),
                };
                let unit_suffix = unit.as_deref().unwrap_or("");
                let chart_title_text = title.clone().unwrap_or_else(|| {
                    locale::text_filled(
                        "{kind} Chart",
                        "{kind}",
                        "{kind}",
                        &[("kind", kind_badge.to_string())],
                    )
                });
                let chart_title_el = self.ui_surface_selectable_text(
                    surface_id,
                    revision,
                    format!("{node_id}:title"),
                    chart_title_text,
                    window,
                    cx,
                );
                let mut container = v_flex()
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .gap_2()
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().border.opacity(0.75))
                    .bg(cx.theme().background.opacity(0.55))
                    .p_2p5();
                container = container.child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .text_xs()
                                .font_semibold()
                                .text_color(cx.theme().foreground)
                                .cursor_text()
                                .child(chart_title_el),
                        )
                        .child(
                            div()
                                .flex_none()
                                .rounded_full()
                                .px_1p5()
                                .py(px(1.0))
                                .text_xs()
                                .bg(cx.theme().secondary)
                                .text_color(cx.theme().muted_foreground)
                                .child(kind_badge),
                        ),
                );
                if labels.is_empty() || series.is_empty() {
                    return container
                        .child(
                            div()
                                .w_full()
                                .py_3()
                                .text_center()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(locale::text(
                                    "No chart data",
                                    "暂无图表数据",
                                    "暫無圖表資料",
                                )),
                        )
                        .into_any_element();
                }

                if series.len() > 1 || matches!(kind, UiChartKind::Line | UiChartKind::Area) {
                    let legends: Vec<AnyElement> = series
                        .iter()
                        .enumerate()
                        .map(|(s_idx, s)| {
                            let name_el = self.ui_surface_selectable_text(
                                surface_id,
                                revision,
                                format!("{node_id}:legend:{s_idx}"),
                                s.name.clone(),
                                window,
                                cx,
                            );
                            let color = ui_chart_color(s.color_slot, cx);
                            h_flex()
                                .min_w_0()
                                .max_w_full()
                                .items_center()
                                .gap_1()
                                .child(div().flex_none().size(px(8.0)).rounded_full().bg(color))
                                .child(
                                    div()
                                        .min_w_0()
                                        .whitespace_normal()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .cursor_text()
                                        .child(name_el),
                                )
                                .into_any_element()
                        })
                        .collect();
                    container = container.child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .flex_wrap()
                            .gap_3()
                            .children(legends),
                    );
                }

                match kind {
                    UiChartKind::Bar => {
                        let mut max_abs = 0.0_f64;
                        let mut has_negative = false;
                        for s in series {
                            for v in &s.values {
                                let x = v.get();
                                if x < 0.0 {
                                    has_negative = true;
                                }
                                max_abs = max_abs.max(x.abs());
                            }
                        }
                        let scale = if max_abs <= f64::EPSILON {
                            1.0
                        } else {
                            max_abs
                        };
                        let bar_groups: Vec<AnyElement> = labels
                            .iter()
                            .enumerate()
                            .map(|(idx, lbl)| {
                                let lbl_el = self.ui_surface_selectable_text(
                                    surface_id,
                                    revision,
                                    format!("{node_id}:bar-lbl:{idx}"),
                                    lbl.clone(),
                                    window,
                                    cx,
                                );
                                let bars: Vec<AnyElement> = series
                                    .iter()
                                    .enumerate()
                                    .map(|(s_idx, s)| {
                                        let val = s
                                            .values
                                            .get(idx)
                                            .copied()
                                            .unwrap_or_else(|| UiNumber::new(0.0).unwrap());
                                        let val_el = self.ui_surface_selectable_text(
                                            surface_id,
                                            revision,
                                            format!("{node_id}:bar-val:{idx}:{s_idx}"),
                                            format!("{val}{unit_suffix}"),
                                            window,
                                            cx,
                                        );
                                        let frac = (val.get().abs() / scale).clamp(0.0, 1.0) as f32;
                                        let color = ui_chart_color(s.color_slot, cx);
                                        let track = if has_negative {
                                            let neg_frac = if val.get() < 0.0 { frac } else { 0.0 };
                                            let pos_frac = if val.get() > 0.0 { frac } else { 0.0 };
                                            h_flex()
                                                .flex_1()
                                                .min_w_0()
                                                .h(px(10.0))
                                                .rounded_sm()
                                                .bg(cx.theme().secondary.opacity(0.65))
                                                .overflow_hidden()
                                                .child(
                                                    h_flex()
                                                        .w(relative(0.5))
                                                        .h_full()
                                                        .justify_end()
                                                        .border_r_1()
                                                        .border_color(cx.theme().border)
                                                        .child(
                                                            div()
                                                                .w(relative(neg_frac))
                                                                .h_full()
                                                                .bg(color.opacity(0.85)),
                                                        ),
                                                )
                                                .child(
                                                    h_flex()
                                                        .w(relative(0.5))
                                                        .h_full()
                                                        .justify_start()
                                                        .child(
                                                            div()
                                                                .w(relative(pos_frac))
                                                                .h_full()
                                                                .bg(color),
                                                        ),
                                                )
                                                .into_any_element()
                                        } else {
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .h(px(10.0))
                                                .rounded_sm()
                                                .bg(cx.theme().secondary.opacity(0.65))
                                                .overflow_hidden()
                                                .child(div().w(relative(frac)).h_full().bg(color))
                                                .into_any_element()
                                        };
                                        h_flex()
                                            .w_full()
                                            .min_w_0()
                                            .items_center()
                                            .gap_2()
                                            .child(track)
                                            .child(
                                                div()
                                                    .flex_none()
                                                    .w(px(72.0))
                                                    .truncate()
                                                    .text_right()
                                                    .text_xs()
                                                    .font_family(
                                                        cx.theme().mono_font_family.clone(),
                                                    )
                                                    .text_color(cx.theme().foreground)
                                                    .cursor_text()
                                                    .child(val_el),
                                            )
                                            .into_any_element()
                                    })
                                    .collect();
                                v_flex()
                                    .w_full()
                                    .min_w_0()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .w_full()
                                            .min_w_0()
                                            .whitespace_normal()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .cursor_text()
                                            .child(lbl_el),
                                    )
                                    .children(bars)
                                    .into_any_element()
                            })
                            .collect();
                        container = container.children(bar_groups);
                    }
                    UiChartKind::Line | UiChartKind::Area => {
                        let mut min_v = f64::INFINITY;
                        let mut max_v = f64::NEG_INFINITY;
                        for s in series {
                            for v in &s.values {
                                min_v = min_v.min(v.get());
                                max_v = max_v.max(v.get());
                            }
                        }
                        if !min_v.is_finite() || !max_v.is_finite() {
                            min_v = 0.0;
                            max_v = 1.0;
                        }
                        let span = if (max_v - min_v).abs() <= f64::EPSILON {
                            1.0
                        } else {
                            max_v - min_v
                        };
                        let is_area = matches!(kind, UiChartKind::Area);
                        let primary = &series[0];
                        let primary_color = ui_chart_color(primary.color_slot, cx);
                        let plot_h = 84.0_f32;
                        let min_text = locale::text_filled(
                            "Min: {value}",
                            "最小值：{value}",
                            "最小值：{value}",
                            &[(
                                "value",
                                format!("{}{unit_suffix}", UiNumber::new(min_v).unwrap()),
                            )],
                        );
                        let max_text = locale::text_filled(
                            "Max: {value}",
                            "最大值：{value}",
                            "最大值：{value}",
                            &[(
                                "value",
                                format!("{}{unit_suffix}", UiNumber::new(max_v).unwrap()),
                            )],
                        );
                        let min_el = self.ui_surface_selectable_text(
                            surface_id,
                            revision,
                            format!("{node_id}:min"),
                            min_text,
                            window,
                            cx,
                        );
                        let max_el = self.ui_surface_selectable_text(
                            surface_id,
                            revision,
                            format!("{node_id}:max"),
                            max_text,
                            window,
                            cx,
                        );
                        let columns: Vec<AnyElement> = labels
                            .iter()
                            .enumerate()
                            .map(|(idx, lbl)| {
                                let lbl_el = self.ui_surface_selectable_text(
                                    surface_id,
                                    revision,
                                    format!("{node_id}:x:{idx}"),
                                    lbl.clone(),
                                    window,
                                    cx,
                                );
                                let val = primary
                                    .values
                                    .get(idx)
                                    .copied()
                                    .unwrap_or_else(|| UiNumber::new(min_v).unwrap());
                                let norm = ((val.get() - min_v) / span).clamp(0.0, 1.0) as f32;
                                let bar_h = (norm * (plot_h - 10.0)).max(2.0);
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        div()
                                            .w_full()
                                            .h(px(plot_h))
                                            .flex()
                                            .flex_col()
                                            .justify_end()
                                            .items_center()
                                            .border_b_1()
                                            .border_color(cx.theme().border.opacity(0.6))
                                            .child(
                                                div()
                                                    .size(px(6.0))
                                                    .rounded_full()
                                                    .bg(primary_color),
                                            )
                                            .child(
                                                div()
                                                    .w(if is_area {
                                                        relative(0.75)
                                                    } else {
                                                        relative(0.16)
                                                    })
                                                    .h(px(bar_h))
                                                    .bg(if is_area {
                                                        primary_color.opacity(0.28)
                                                    } else {
                                                        primary_color.opacity(0.55)
                                                    }),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .w_full()
                                            .truncate()
                                            .text_center()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .cursor_text()
                                            .child(lbl_el),
                                    )
                                    .into_any_element()
                            })
                            .collect();
                        container = container
                            .child(
                                h_flex()
                                    .w_full()
                                    .min_w_0()
                                    .flex_wrap()
                                    .justify_between()
                                    .gap_2()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(div().cursor_text().child(min_el))
                                    .child(div().cursor_text().child(max_el)),
                            )
                            .child(h_flex().w_full().min_w_0().gap_1().children(columns));
                    }
                    UiChartKind::Pie => {
                        let primary = &series[0];
                        let total: f64 = labels
                            .iter()
                            .enumerate()
                            .map(|(idx, _)| {
                                primary
                                    .values
                                    .get(idx)
                                    .map(|v| v.get().max(0.0))
                                    .unwrap_or(0.0)
                            })
                            .sum();
                        let safe_total = if total <= f64::EPSILON { 1.0 } else { total };
                        container = container.child(
                            h_flex()
                                .w_full()
                                .h(px(12.0))
                                .rounded_full()
                                .bg(cx.theme().secondary)
                                .overflow_hidden()
                                .children(labels.iter().enumerate().map(|(idx, _)| {
                                    let v = primary
                                        .values
                                        .get(idx)
                                        .map(|n| n.get().max(0.0))
                                        .unwrap_or(0.0);
                                    let frac = (v / safe_total).clamp(0.0, 1.0) as f32;
                                    let color = ui_chart_color(((idx % 6) + 1) as u8, cx);
                                    div().w(relative(frac)).h_full().bg(color)
                                })),
                        );
                        let pie_rows: Vec<AnyElement> = labels
                            .iter()
                            .enumerate()
                            .map(|(idx, lbl)| {
                                let val = primary
                                    .values
                                    .get(idx)
                                    .copied()
                                    .unwrap_or_else(|| UiNumber::new(0.0).unwrap());
                                let pct = if total <= f64::EPSILON {
                                    0.0
                                } else {
                                    (val.get().max(0.0) / total) * 100.0
                                };
                                let lbl_el = self.ui_surface_selectable_text(
                                    surface_id,
                                    revision,
                                    format!("{node_id}:pie-lbl:{idx}"),
                                    lbl.clone(),
                                    window,
                                    cx,
                                );
                                let val_el = self.ui_surface_selectable_text(
                                    surface_id,
                                    revision,
                                    format!("{node_id}:pie-val:{idx}"),
                                    format!("{val}{unit_suffix} ({pct:.1}%)"),
                                    window,
                                    cx,
                                );
                                let color = ui_chart_color(((idx % 6) + 1) as u8, cx);
                                h_flex()
                                    .w_full()
                                    .min_w_0()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(
                                        h_flex()
                                            .min_w_0()
                                            .flex_1()
                                            .items_center()
                                            .gap_1p5()
                                            .child(
                                                div()
                                                    .flex_none()
                                                    .size(px(8.0))
                                                    .rounded_full()
                                                    .bg(color),
                                            )
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .flex_1()
                                                    .whitespace_normal()
                                                    .text_xs()
                                                    .text_color(cx.theme().foreground)
                                                    .cursor_text()
                                                    .child(lbl_el),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_xs()
                                            .font_family(cx.theme().mono_font_family.clone())
                                            .text_color(cx.theme().muted_foreground)
                                            .cursor_text()
                                            .child(val_el),
                                    )
                                    .into_any_element()
                            })
                            .collect();
                        container = container.children(pie_rows);
                    }
                }
                container.into_any_element()
            }
            UiNodeKind::Progress {
                label,
                value,
                max,
                display_value,
                tone,
            } => {
                let frac = (value.get() / max.get()).clamp(0.0, 1.0) as f32;
                let pct = (frac * 100.0).round() as u32;
                let readout = display_value.clone().unwrap_or_else(|| format!("{pct}%"));
                let label_text = label
                    .clone()
                    .unwrap_or_else(|| locale::text("Progress", "进度", "進度").to_string());
                let label_el = self.ui_surface_selectable_text(
                    surface_id,
                    revision,
                    format!("{node_id}:label"),
                    label_text,
                    window,
                    cx,
                );
                let readout_el = self.ui_surface_selectable_text(
                    surface_id,
                    revision,
                    format!("{node_id}:readout"),
                    readout,
                    window,
                    cx,
                );
                let fill_color = ui_tone_color(*tone, cx);
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_1()
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .whitespace_normal()
                                    .text_xs()
                                    .font_medium()
                                    .text_color(cx.theme().foreground)
                                    .cursor_text()
                                    .child(label_el),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_xs()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .text_color(cx.theme().muted_foreground)
                                    .cursor_text()
                                    .child(readout_el),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(8.0))
                            .rounded_full()
                            .bg(cx.theme().secondary)
                            .overflow_hidden()
                            .child(div().w(relative(frac)).h_full().bg(fill_color)),
                    )
                    .into_any_element()
            }
            UiNodeKind::DiffSnippet {
                path, title, diff, ..
            } => {
                let header_text = title.clone().or_else(|| path.clone());
                let open_path = path.clone();
                let header_el = header_text.map(|header| {
                    self.ui_surface_selectable_text(
                        surface_id,
                        revision,
                        format!("{node_id}:header"),
                        header,
                        window,
                        cx,
                    )
                });
                let mut container = v_flex()
                    .w_full()
                    .min_w_0()
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().border.opacity(0.75))
                    .bg(cx.theme().background.opacity(0.7))
                    .overflow_hidden();
                if let Some(header) = header_el {
                    let mut bar = h_flex()
                        .w_full()
                        .min_w_0()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .px_2p5()
                        .py_1()
                        .bg(cx.theme().secondary.opacity(0.75))
                        .border_b_1()
                        .border_color(cx.theme().border.opacity(0.6))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .text_xs()
                                .font_family(cx.theme().mono_font_family.clone())
                                .font_medium()
                                .text_color(cx.theme().foreground)
                                .cursor_text()
                                .child(header),
                        );
                    if let Some(target_path) = open_path {
                        bar = bar.child(
                            Button::new(format!("ui-surface-diff-open:{surface_id}:{}", node.id))
                                .xsmall()
                                .ghost()
                                .icon(IconName::File)
                                .label(locale::text("Open", "打开", "開啟"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_code_file(target_path.clone(), window, cx);
                                })),
                        );
                    }
                    container = container.child(bar);
                }
                let lines: Vec<AnyElement> = diff
                    .lines()
                    .take(120)
                    .enumerate()
                    .map(|(line_idx, line)| {
                        let (bg, fg) = if line.starts_with('+') && !line.starts_with("+++") {
                            (cx.theme().success.opacity(0.14), cx.theme().success)
                        } else if line.starts_with('-') && !line.starts_with("---") {
                            (cx.theme().danger.opacity(0.14), cx.theme().danger)
                        } else if line.starts_with("@@") {
                            (cx.theme().info.opacity(0.12), cx.theme().info)
                        } else {
                            (gpui::transparent_black(), cx.theme().foreground)
                        };
                        let line_child: AnyElement = if line.is_empty() {
                            div().child(" ").into_any_element()
                        } else {
                            self.ui_surface_selectable_text(
                                surface_id,
                                revision,
                                format!("{node_id}:line:{line_idx}"),
                                line.to_string(),
                                window,
                                cx,
                            )
                        };
                        div()
                            .w_full()
                            .min_w_0()
                            .whitespace_normal()
                            .px_2p5()
                            .py(px(1.0))
                            .bg(bg)
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_xs()
                            .text_color(fg)
                            .cursor_text()
                            .child(line_child)
                            .into_any_element()
                    })
                    .collect();
                container.children(lines).into_any_element()
            }
            UiNodeKind::Slider {
                state_key,
                label,
                description,
                min,
                max,
                step,
                default,
                unit,
            } => {
                let current = if interactive {
                    self.ui_surface_forms
                        .get(surface_id)
                        .map(|f| f.number_value(state_key, default.get()))
                        .unwrap_or(default.get())
                } else {
                    settled_action
                        .and_then(|a| a.values.get(state_key))
                        .and_then(|v| v.as_f64())
                        .unwrap_or(default.get())
                }
                .clamp(min.get(), max.get());
                let frac = ((current - min.get()) / (max.get() - min.get())).clamp(0.0, 1.0) as f32;
                let suffix = unit.as_deref().unwrap_or("");
                let current_display = UiNumber::new(current)
                    .map(|n| format!("{n}{suffix}"))
                    .unwrap_or_else(|| format!("{current}{suffix}"));
                let label_el = self.render_ui_field_label(
                    surface_id,
                    revision,
                    &format!("{node_id}:label"),
                    label,
                    false,
                    window,
                    cx,
                );
                let val_el = self.ui_surface_selectable_text(
                    surface_id,
                    revision,
                    format!("{node_id}:val"),
                    current_display,
                    window,
                    cx,
                );
                let desc_el = description.clone().map(|desc| {
                    self.ui_surface_selectable_text(
                        surface_id,
                        revision,
                        format!("{node_id}:desc"),
                        desc,
                        window,
                        cx,
                    )
                });
                let min_v = min.get();
                let max_v = max.get();
                let step_v = step.get();
                let sid_dec = surface_id.to_string();
                let sk_dec = state_key.clone();
                let sid_inc = surface_id.to_string();
                let sk_inc = state_key.clone();
                let dec_val = (current - step_v).clamp(min_v, max_v);
                let inc_val = (current + step_v).clamp(min_v, max_v);
                let presets = [0.0_f64, 0.25, 0.5, 0.75, 1.0];
                let sid_preset = surface_id.to_string();
                let sk_preset = state_key.clone();

                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_1p5()
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(div().min_w_0().flex_1().child(label_el))
                            .child(
                                div()
                                    .flex_none()
                                    .text_xs()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .font_semibold()
                                    .text_color(cx.theme().info)
                                    .cursor_text()
                                    .child(val_el),
                            ),
                    )
                    .when_some(desc_el, |this, desc| {
                        this.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .whitespace_normal()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .cursor_text()
                                .child(desc),
                        )
                    })
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new(format!(
                                    "ui-surface-slider-dec:{surface_id}:{state_key}"
                                ))
                                .xsmall()
                                .secondary()
                                .label("-")
                                .disabled(
                                    !interactive || self.agent_action_pending || current <= min_v,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        let form = this
                                            .ui_surface_forms
                                            .entry(sid_dec.clone())
                                            .or_default();
                                        form.set_number(sk_dec.clone(), dec_val);
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .h(px(8.0))
                                    .rounded_full()
                                    .bg(cx.theme().secondary)
                                    .overflow_hidden()
                                    .child(div().w(relative(frac)).h_full().bg(cx.theme().info)),
                            )
                            .child(
                                Button::new(format!(
                                    "ui-surface-slider-inc:{surface_id}:{state_key}"
                                ))
                                .xsmall()
                                .secondary()
                                .label("+")
                                .disabled(
                                    !interactive || self.agent_action_pending || current >= max_v,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        let form = this
                                            .ui_surface_forms
                                            .entry(sid_inc.clone())
                                            .or_default();
                                        form.set_number(sk_inc.clone(), inc_val);
                                        cx.notify();
                                    },
                                )),
                            ),
                    )
                    .when(interactive, |this| {
                        this.child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .flex_wrap()
                                .justify_between()
                                .gap_1()
                                .children(presets.iter().enumerate().map(|(idx, ratio)| {
                                    let raw = min_v + (max_v - min_v) * ratio;
                                    let snapped = (min_v
                                        + ((raw - min_v) / step_v).round() * step_v)
                                        .clamp(min_v, max_v);
                                    let lbl = UiNumber::new(snapped)
                                        .map(|n| format!("{n}{suffix}"))
                                        .unwrap_or_default();
                                    let sid = sid_preset.clone();
                                    let sk = sk_preset.clone();
                                    Button::new(format!(
                                        "ui-surface-slider-tick:{surface_id}:{state_key}:{idx}"
                                    ))
                                    .xsmall()
                                    .ghost()
                                    .disabled(self.agent_action_pending)
                                    .label(lbl)
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            let form = this
                                                .ui_surface_forms
                                                .entry(sid.clone())
                                                .or_default();
                                            form.set_number(sk.clone(), snapped);
                                            cx.notify();
                                        },
                                    ))
                                })),
                        )
                    })
                    .into_any_element()
            }
            UiNodeKind::Switch {
                state_key,
                label,
                description,
                default,
            } => {
                let checked = if interactive {
                    self.ui_surface_forms
                        .get(surface_id)
                        .map(|f| f.bool_value(state_key, *default))
                        .unwrap_or(*default)
                } else {
                    settled_action
                        .and_then(|a| a.values.get(state_key))
                        .and_then(|v| v.as_bool())
                        .unwrap_or(*default)
                };
                let label_el = self.render_ui_field_label(
                    surface_id,
                    revision,
                    &format!("{node_id}:label"),
                    label,
                    false,
                    window,
                    cx,
                );
                let desc_el = description.clone().map(|desc| {
                    self.ui_surface_selectable_text(
                        surface_id,
                        revision,
                        format!("{node_id}:desc"),
                        desc,
                        window,
                        cx,
                    )
                });
                let sid = surface_id.to_string();
                let sk = state_key.clone();
                let next_val = !checked;
                let btn = Button::new(format!("ui-surface-switch:{surface_id}:{state_key}"))
                    .small()
                    .disabled(!interactive || self.agent_action_pending)
                    .label(if checked {
                        locale::text("On", "开", "開")
                    } else {
                        locale::text("Off", "关", "關")
                    });
                let btn = if checked {
                    btn.primary().icon(IconName::Check)
                } else {
                    btn.secondary()
                };

                h_flex()
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().border.opacity(0.65))
                    .bg(cx.theme().background.opacity(0.45))
                    .px_2p5()
                    .py_1p5()
                    .child(
                        v_flex()
                            .min_w_0()
                            .flex_1()
                            .gap_0p5()
                            .child(label_el)
                            .when_some(desc_el, |this, desc| {
                                this.child(
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .whitespace_normal()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .cursor_text()
                                        .child(desc),
                                )
                            }),
                    )
                    .child(btn.on_click(cx.listener(move |this, _, _, cx| {
                        let form = this.ui_surface_forms.entry(sid.clone()).or_default();
                        form.set_bool(sk.clone(), next_val);
                        cx.notify();
                    })))
                    .into_any_element()
            }
            UiNodeKind::NumberInput {
                state_key,
                label,
                description,
                min,
                max,
                step,
                unit,
                required,
                ..
            } => {
                let key = Self::ui_surface_input_key(surface_id, state_key);
                let field_error = self
                    .ui_surface_forms
                    .get(surface_id)
                    .and_then(|form| form.field_errors.get(state_key).cloned());
                let recorded_value = settled_action
                    .and_then(|a| a.values.get(state_key))
                    .map(format_json_value)
                    .or_else(|| {
                        self.ui_surface_forms
                            .get(surface_id)
                            .map(|f| f.string_value(state_key))
                    })
                    .unwrap_or_default();
                let step_v = step.map(UiNumber::get).unwrap_or(1.0);
                let min_v = min.map(UiNumber::get);
                let max_v = max.map(UiNumber::get);
                let current_num = self
                    .ui_surface_forms
                    .get(surface_id)
                    .map(|f| f.number_value(state_key, min_v.unwrap_or(0.0)))
                    .unwrap_or(min_v.unwrap_or(0.0));
                let suffix = unit.clone();
                let sid_dec = surface_id.to_string();
                let sk_dec = state_key.clone();
                let key_dec = key.clone();
                let sid_inc = surface_id.to_string();
                let sk_inc = state_key.clone();
                let key_inc = key.clone();
                let label_el = self.render_ui_field_label(
                    surface_id,
                    revision,
                    &format!("{node_id}:label"),
                    label,
                    *required,
                    window,
                    cx,
                );
                let desc_el = description.clone().map(|desc| {
                    self.ui_surface_selectable_text(
                        surface_id,
                        revision,
                        format!("{node_id}:desc"),
                        desc,
                        window,
                        cx,
                    )
                });
                let err_el = field_error.map(|err| {
                    self.ui_surface_selectable_text(
                        surface_id,
                        revision,
                        format!("{node_id}:err"),
                        err,
                        window,
                        cx,
                    )
                });
                let control_el = if interactive {
                    let input_slot = if let Some(UiSurfaceInputEntity::Single(entity)) =
                        self.ui_surface_inputs.get(&key)
                    {
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(Input::new(entity).small())
                            .into_any_element()
                    } else {
                        let fallback_el = self.ui_surface_selectable_text(
                            surface_id,
                            revision,
                            format!("{node_id}:value"),
                            recorded_value.clone(),
                            window,
                            cx,
                        );
                        div()
                            .min_w_0()
                            .flex_1()
                            .whitespace_normal()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .cursor_text()
                            .child(fallback_el)
                            .into_any_element()
                    };
                    let unit_el = suffix.map(|unit_lbl| {
                        self.ui_surface_selectable_text(
                            surface_id,
                            revision,
                            format!("{node_id}:unit"),
                            unit_lbl,
                            window,
                            cx,
                        )
                    });
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .items_center()
                        .gap_1p5()
                        .child(
                            Button::new(format!("ui-surface-num-dec:{surface_id}:{state_key}"))
                                .small()
                                .secondary()
                                .label("-")
                                .disabled(self.agent_action_pending)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let mut next = current_num - step_v;
                                    if let Some(lo) = min_v {
                                        next = next.max(lo);
                                    }
                                    if let Some(hi) = max_v {
                                        next = next.min(hi);
                                    }
                                    let formatted = UiNumber::new(next)
                                        .map(|n| n.to_string())
                                        .unwrap_or_default();
                                    let form =
                                        this.ui_surface_forms.entry(sid_dec.clone()).or_default();
                                    form.set_number(sk_dec.clone(), next);
                                    if let Some(UiSurfaceInputEntity::Single(entity)) =
                                        this.ui_surface_inputs.get(&key_dec)
                                    {
                                        entity.update(cx, |state, cx| {
                                            state.set_value(formatted, window, cx);
                                        });
                                    }
                                    cx.notify();
                                })),
                        )
                        .child(input_slot)
                        .child(
                            Button::new(format!("ui-surface-num-inc:{surface_id}:{state_key}"))
                                .small()
                                .secondary()
                                .label("+")
                                .disabled(self.agent_action_pending)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let mut next = current_num + step_v;
                                    if let Some(lo) = min_v {
                                        next = next.max(lo);
                                    }
                                    if let Some(hi) = max_v {
                                        next = next.min(hi);
                                    }
                                    let formatted = UiNumber::new(next)
                                        .map(|n| n.to_string())
                                        .unwrap_or_default();
                                    let form =
                                        this.ui_surface_forms.entry(sid_inc.clone()).or_default();
                                    form.set_number(sk_inc.clone(), next);
                                    if let Some(UiSurfaceInputEntity::Single(entity)) =
                                        this.ui_surface_inputs.get(&key_inc)
                                    {
                                        entity.update(cx, |state, cx| {
                                            state.set_value(formatted, window, cx);
                                        });
                                    }
                                    cx.notify();
                                })),
                        )
                        .when_some(unit_el, |this, unit_lbl| {
                            this.child(
                                div()
                                    .flex_none()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .cursor_text()
                                    .child(unit_lbl),
                            )
                        })
                        .into_any_element()
                } else {
                    let display_value = if recorded_value.is_empty() {
                        "—".to_string()
                    } else if let Some(unit_lbl) = suffix {
                        format!("{recorded_value} {unit_lbl}")
                    } else {
                        recorded_value
                    };
                    let val_el = self.ui_surface_selectable_text(
                        surface_id,
                        revision,
                        format!("{node_id}:value"),
                        display_value,
                        window,
                        cx,
                    );
                    div()
                        .w_full()
                        .min_w_0()
                        .whitespace_normal()
                        .overflow_hidden()
                        .rounded_md()
                        .border_1()
                        .border_color(cx.theme().border.opacity(0.6))
                        .bg(cx.theme().secondary.opacity(0.4))
                        .px_2p5()
                        .py_1p5()
                        .text_xs()
                        .text_color(cx.theme().foreground)
                        .cursor_text()
                        .child(val_el)
                        .into_any_element()
                };

                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_1()
                    .child(label_el)
                    .when_some(desc_el, |this, desc| {
                        this.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .whitespace_normal()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .cursor_text()
                                .child(desc),
                        )
                    })
                    .child(control_el)
                    .when_some(err_el, |this, err| {
                        this.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .whitespace_normal()
                                .text_xs()
                                .text_color(cx.theme().danger)
                                .cursor_text()
                                .child(err),
                        )
                    })
                    .into_any_element()
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_ui_field_label(
        &mut self,
        surface_id: &str,
        revision: u32,
        slot_key: &str,
        label: &str,
        required: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let label_el = self.ui_surface_selectable_text(
            surface_id,
            revision,
            slot_key,
            label.to_string(),
            window,
            cx,
        );
        h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap_1()
            .child(
                div()
                    .min_w_0()
                    .whitespace_normal()
                    .text_xs()
                    .font_medium()
                    .text_color(cx.theme().foreground)
                    .cursor_text()
                    .child(label_el),
            )
            .when(required, |this| {
                this.child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(cx.theme().danger)
                        .child("*"),
                )
            })
            .into_any_element()
    }
}

struct MetricSelectionSlots {
    id_prefix: String,
    label_handle: Option<TextSelectionHandle>,
    value_handle: Option<TextSelectionHandle>,
    delta_handle: Option<TextSelectionHandle>,
}

fn effective_grid_columns(requested: u8, available_width_px: Option<f32>) -> usize {
    let requested = usize::from(requested.clamp(1, 4));
    let Some(width) = available_width_px.filter(|w| w.is_finite() && *w > 0.0) else {
        return requested;
    };
    let max_fit = ((width / 180.0).floor() as usize).clamp(1, 4);
    requested.min(max_fit)
}

#[cfg(test)]
fn render_metric_card_with_debug_prefix(
    label: &str,
    value: &str,
    delta: Option<&str>,
    tone_color: gpui::Hsla,
    debug_prefix: Option<&str>,
    cx: &gpui::App,
) -> gpui::Div {
    render_metric_card_with_selection(label, value, delta, tone_color, None, debug_prefix, cx)
}

fn render_metric_card_with_selection(
    label: &str,
    value: &str,
    delta: Option<&str>,
    tone_color: gpui::Hsla,
    selection: Option<MetricSelectionSlots>,
    debug_prefix: Option<&str>,
    cx: &gpui::App,
) -> gpui::Div {
    let (id_prefix, label_handle, value_handle, delta_handle) = match selection {
        Some(slots) => (
            slots.id_prefix,
            slots.label_handle,
            slots.value_handle,
            slots.delta_handle,
        ),
        None => (
            format!("metric-test:{}", debug_prefix.unwrap_or("metric")),
            None,
            None,
            None,
        ),
    };
    let label_text = selectable_text_element(
        SharedString::from(format!("ui-sel:{id_prefix}:label")),
        label_handle,
        SharedString::from(label.to_string()),
    );
    let value_text = selectable_text_element(
        SharedString::from(format!("ui-sel:{id_prefix}:value")),
        value_handle,
        SharedString::from(value.to_string()),
    );
    let label_el = {
        let el = div()
            .w_full()
            .min_w_0()
            .whitespace_normal()
            .text_xs()
            .line_height(relative(1.4))
            .text_color(cx.theme().muted_foreground)
            .cursor_text()
            .child(label_text);
        if let Some(prefix) = debug_prefix {
            let selector = format!("{prefix}-label");
            el.debug_selector(move || selector.clone())
        } else {
            el
        }
    };
    let value_el = {
        let el = div()
            .min_w_0()
            .max_w_full()
            .whitespace_normal()
            .text_lg()
            .line_height(relative(1.25))
            .font_semibold()
            .text_color(cx.theme().foreground)
            .cursor_text()
            .child(value_text);
        if let Some(prefix) = debug_prefix {
            let selector = format!("{prefix}-value");
            el.debug_selector(move || selector.clone())
        } else {
            el
        }
    };
    let card = v_flex()
        .w_full()
        .h_full()
        .min_w_0()
        .overflow_hidden()
        .gap_1()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border.opacity(0.75))
        .bg(cx.theme().background.opacity(0.65))
        .px_3()
        .py_2()
        .child(label_el)
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .flex_wrap()
                .items_baseline()
                .gap_x_2()
                .gap_y_0p5()
                .child(value_el)
                .when_some(delta, |this, delta_text| {
                    let delta_child = selectable_text_element(
                        SharedString::from(format!("ui-sel:{id_prefix}:delta")),
                        delta_handle,
                        SharedString::from(delta_text.to_string()),
                    );
                    let delta_el = div()
                        .min_w_0()
                        .max_w_full()
                        .whitespace_normal()
                        .text_xs()
                        .line_height(relative(1.4))
                        .font_medium()
                        .text_color(tone_color)
                        .cursor_text()
                        .child(delta_child);
                    let delta_el = if let Some(prefix) = debug_prefix {
                        let selector = format!("{prefix}-delta");
                        delta_el.debug_selector(move || selector.clone())
                    } else {
                        delta_el
                    };
                    this.child(delta_el)
                }),
        );
    if let Some(prefix) = debug_prefix {
        let selector = format!("{prefix}-card");
        card.debug_selector(move || selector.clone())
    } else {
        card
    }
}

fn collect_text_inputs(node: &UiNode, out: &mut Vec<(String, Option<String>, bool)>) {
    match &node.kind {
        UiNodeKind::Stack { children, .. }
        | UiNodeKind::Grid { children, .. }
        | UiNodeKind::Section { children, .. } => {
            for child in children {
                collect_text_inputs(child, out);
            }
        }
        UiNodeKind::Tabs { tabs, .. } => {
            for tab in tabs {
                for child in &tab.children {
                    collect_text_inputs(child, out);
                }
            }
        }
        UiNodeKind::TextInput {
            state_key,
            placeholder,
            multiline,
            ..
        } => {
            out.push((state_key.clone(), placeholder.clone(), *multiline));
        }
        UiNodeKind::NumberInput {
            state_key,
            placeholder,
            ..
        } => {
            out.push((state_key.clone(), placeholder.clone(), false));
        }
        _ => {}
    }
}

fn ui_gap_px(gap: UiGap) -> f32 {
    match gap {
        UiGap::Xs => 4.0,
        UiGap::Sm => 8.0,
        UiGap::Md => 12.0,
        UiGap::Lg => 16.0,
    }
}

fn ui_chart_color(slot: u8, cx: &Context<VibexWorkbench>) -> gpui::Hsla {
    match slot {
        1 => cx.theme().chart_1,
        2 => cx.theme().chart_2,
        3 => cx.theme().chart_3,
        4 => cx.theme().chart_4,
        5 => cx.theme().chart_5,
        _ => cx.theme().info,
    }
}

fn ui_tone_color(tone: UiSemanticTone, cx: &Context<VibexWorkbench>) -> gpui::Hsla {
    match tone {
        UiSemanticTone::Neutral => cx.theme().foreground,
        UiSemanticTone::Accent => cx.theme().info,
        UiSemanticTone::Success => cx.theme().success,
        UiSemanticTone::Warning => cx.theme().warning,
        UiSemanticTone::Danger => cx.theme().danger,
    }
}

fn format_json_value(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Bool(b) => b.to_string(),
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::Array(items) => items
            .iter()
            .map(format_json_value)
            .collect::<Vec<_>>()
            .join(", "),
        serde_json::Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn display_text_width(text: &str) -> usize {
    vibex_ui::ui_surface::display_text_width(text)
}

fn compute_table_column_weights(columns: &[UiTableColumn], rows: &[Vec<String>]) -> Vec<f32> {
    vibex_ui::ui_surface::compute_table_column_weights(columns, rows)
}

fn flex_column_cell(weight: f32) -> gpui::Div {
    let mut cell = div().min_w_0();
    cell.style().flex_grow = Some(weight.max(0.25));
    cell.style().flex_shrink = Some(1.0);
    cell.style().flex_basis = Some(px(0.0).into());
    cell
}

fn build_table_row_quote_reference(
    surface: &UiSurfacePayload,
    columns: &[UiTableColumn],
    row_idx: usize,
    row_cells: &[String],
) -> UiSurfaceQuoteReference {
    let mut parts = Vec::new();
    let mut selected_values = BTreeMap::new();
    for (col_idx, col) in columns.iter().enumerate() {
        let cell = row_cells.get(col_idx).map(String::as_str).unwrap_or("");
        if !cell.is_empty() {
            parts.push(format!("{}={cell}", col.label));
        }
        selected_values.insert(col.key.clone(), serde_json::Value::String(cell.to_string()));
    }
    let selected_summary = if parts.is_empty() {
        locale::text_filled(
            "Row #{n}",
            "第 {n} 行",
            "第 {n} 列",
            &[("n", (row_idx + 1).to_string())],
        )
    } else {
        locale::text_filled(
            "Row #{n}: {values}",
            "第 {n} 行：{values}",
            "第 {n} 列：{values}",
            &[
                ("n", (row_idx + 1).to_string()),
                ("values", parts.join(", ")),
            ],
        )
    };
    UiSurfaceQuoteReference {
        surface_id: surface.surface_id.clone(),
        revision: surface.revision,
        title: surface.title.clone(),
        origin_label: surface.origin_label.clone(),
        selected_summary: Some(selected_summary),
        selected_values,
    }
}

fn format_table_row_copy_text(columns: &[UiTableColumn], row_cells: &[String]) -> String {
    vibex_ui::ui_surface::format_table_row_copy_text(columns, row_cells)
}

/// Upgrades legacy sandboxed HTML documents saved before the zero-specificity
/// theme reset fix. Previously the injected `<style id="vibex-theme-tokens">`
/// block applied `padding: 16px` to both `html` and `body` with element
/// specificity, which beat `* { padding: 0 }` and caused `min-height: 100vh`
/// pages to inflate by +64px on every viewport resize.
fn normalize_legacy_sandbox_html(html: &str) -> std::borrow::Cow<'_, str> {
    const LEGACY_RULE: &str = "html, body {\n  margin: 0;\n  padding: 16px;";
    const NORMALIZED_RULE: &str = ":where(html) {\n  margin: 0;\n  padding: 0;\n  background: var(--background);\n}\n:where(body) {\n  margin: 0;\n  padding: 16px;";
    if html.contains("id=\"vibex-theme-tokens\"") && html.contains(LEGACY_RULE) {
        std::borrow::Cow::Owned(html.replacen(LEGACY_RULE, NORMALIZED_RULE, 1))
    } else {
        std::borrow::Cow::Borrowed(html)
    }
}

#[allow(dead_code)]
fn _unused_map_guard(_: &BTreeMap<String, serde_json::Value>) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_column_weights_give_long_prose_more_room_than_short_tags() {
        let columns = vec![
            UiTableColumn {
                key: "priority".to_string(),
                label: "优先级".to_string(),
            },
            UiTableColumn {
                key: "topic".to_string(),
                label: "优化点".to_string(),
            },
            UiTableColumn {
                key: "pain".to_string(),
                label: "现状痛点".to_string(),
            },
            UiTableColumn {
                key: "plan".to_string(),
                label: "建议方案".to_string(),
            },
        ];
        let rows = vec![
            vec![
                "P0".to_string(),
                "Bot 侧栏融入原生 Right Rail".to_string(),
                "打开 Bot 检查器直接替换整个右侧栏，无法同时查看文件和记忆上下文。".to_string(),
                "把 Bot 任务、记忆和工作区作为原生 Right Rail 标签页并存，点击即切。".to_string(),
            ],
            vec![
                "P1".to_string(),
                "记忆全宽编辑".to_string(),
                "Memory 偏只读列表，缺乏沉浸式编辑与历史对比能力。".to_string(),
                "右侧保持轻速查，点击某条记忆展开全宽编辑器并支持版本回溯。".to_string(),
            ],
        ];
        let weights = compute_table_column_weights(&columns, &rows);
        assert_eq!(weights.len(), 4);
        assert!(
            weights[0] < weights[1],
            "short priority column should stay narrower than topic column: {weights:?}"
        );
        assert!(
            weights[2] > weights[0] * 3.0 && weights[3] > weights[0] * 3.0,
            "long prose columns should receive substantially wider share than P0 tag: {weights:?}"
        );
    }

    #[test]
    fn format_table_row_copy_text_preserves_full_values_and_empty_dash() {
        let columns = vec![
            UiTableColumn {
                key: "priority".to_string(),
                label: "优先级".to_string(),
            },
            UiTableColumn {
                key: "plan".to_string(),
                label: "建议方案".to_string(),
            },
            UiTableColumn {
                key: "owner".to_string(),
                label: "负责人".to_string(),
            },
        ];
        let row = vec![
            "P0".to_string(),
            "完整展示每一行的所有文字，不再用省略号截断，支持点击查看详情并一键复制或引用。"
                .to_string(),
            String::new(),
        ];
        let text = format_table_row_copy_text(&columns, &row);
        assert_eq!(
            text,
            "优先级: P0\n建议方案: 完整展示每一行的所有文字，不再用省略号截断，支持点击查看详情并一键复制或引用。\n负责人: —"
        );
    }

    #[test]
    fn normalize_legacy_sandbox_html_rewrites_only_legacy_theme_tokens() {
        let legacy = "<head><style id=\"vibex-theme-tokens\">\n*, *::before, *::after { box-sizing: border-box; }\nhtml, body {\n  margin: 0;\n  padding: 16px;\n  background: var(--background);\n}\n</style></head>";
        let normalized = normalize_legacy_sandbox_html(legacy);
        assert!(matches!(normalized, std::borrow::Cow::Owned(_)));
        assert!(normalized.contains(":where(html) {\n  margin: 0;\n  padding: 0;"));
        assert!(normalized.contains(":where(body) {\n  margin: 0;\n  padding: 16px;"));
        assert!(!normalized.contains("html, body {\n  margin: 0;\n  padding: 16px;"));

        let modern = "<head><style id=\"vibex-theme-tokens\">\n:where(html) { margin: 0; padding: 0; }\n</style></head>";
        assert!(matches!(
            normalize_legacy_sandbox_html(modern),
            std::borrow::Cow::Borrowed(_)
        ));
    }

    #[test]
    fn historical_html_surfaces_do_not_auto_activate_inline_browser() {
        let app_started_at = 1_700_000_000_000;
        assert!(!should_auto_activate_inline_ui_surface(
            Some(app_started_at - 1),
            app_started_at,
            true,
            false,
        ));
        assert!(!should_auto_activate_inline_ui_surface(
            None,
            app_started_at,
            true,
            false,
        ));
    }

    #[test]
    fn live_html_surfaces_auto_activate_once_when_capable() {
        let app_started_at = 1_700_000_000_000;
        assert!(should_auto_activate_inline_ui_surface(
            Some(app_started_at),
            app_started_at,
            true,
            false,
        ));
        assert!(should_auto_activate_inline_ui_surface(
            Some(app_started_at + 5_000),
            app_started_at,
            true,
            false,
        ));
        // Once auto-activated (and potentially reclaimed later), do not silently respawn Chrome.
        assert!(!should_auto_activate_inline_ui_surface(
            Some(app_started_at + 5_000),
            app_started_at,
            true,
            true,
        ));
        // Non-capable host never auto-activates.
        assert!(!should_auto_activate_inline_ui_surface(
            Some(app_started_at + 5_000),
            app_started_at,
            false,
            false,
        ));
    }

    #[test]
    fn effective_grid_columns_adapts_to_narrow_viewports() {
        assert_eq!(effective_grid_columns(4, None), 4);
        assert_eq!(effective_grid_columns(4, Some(0.0)), 4);
        assert_eq!(effective_grid_columns(4, Some(820.0)), 4);
        assert_eq!(effective_grid_columns(4, Some(600.0)), 3);
        assert_eq!(effective_grid_columns(4, Some(420.0)), 2);
        assert_eq!(effective_grid_columns(4, Some(300.0)), 1);
        assert_eq!(effective_grid_columns(2, Some(820.0)), 2);
        assert_eq!(effective_grid_columns(0, Some(820.0)), 1);
        assert_eq!(effective_grid_columns(9, Some(1200.0)), 4);
    }

    #[gpui::test]
    fn metric_grid_cards_keep_long_values_and_deltas_within_card_bounds(
        cx: &mut gpui::TestAppContext,
    ) {
        struct MetricGridHost;

        impl gpui::Render for MetricGridHost {
            fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let metrics = [
                    (
                        "m0",
                        "REQ-05 资料完整性检查",
                        "降级可用",
                        Some("字段非空 + 生效合同"),
                    ),
                    (
                        "m1",
                        "REQ-06 资料上传提醒",
                        "降级可用",
                        Some("双模式网关已建，子Agent未挂载"),
                    ),
                    (
                        "m2",
                        "内置校验规则数",
                        "9 条通用规则",
                        Some("7必填 + 2选填（未细分维度）"),
                    ),
                    (
                        "m3",
                        "REQ-06 通知开关",
                        "notice.enabled=false",
                        Some("默认 CHAT_FALLBACK"),
                    ),
                ];
                let tone_color = cx.theme().warning;
                v_flex()
                    .w(px(800.0))
                    .gap_3()
                    .p_3()
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_stretch()
                            .gap_2()
                            .children(metrics.into_iter().map(|(prefix, label, value, delta)| {
                                v_flex().min_w_0().flex_1().overflow_hidden().child(
                                    render_metric_card_with_debug_prefix(
                                        label,
                                        value,
                                        delta,
                                        tone_color,
                                        Some(prefix),
                                        cx,
                                    ),
                                )
                            })),
                    )
                    .child(render_metric_card_with_debug_prefix(
                        "Latency",
                        "42ms",
                        Some("+3%"),
                        cx.theme().success,
                        Some("standalone"),
                        cx,
                    ))
            }
        }

        cx.update(gpui_component::init);
        let (_, cx) = cx.add_window_view(|_, _| MetricGridHost);
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.refresh();
            let _ = window.draw(cx);
        });

        let mut prev_right = None;
        let mut first_card_height = None;
        for (card_sel, label_sel, value_sel, delta_sel) in [
            ("m0-card", "m0-label", "m0-value", "m0-delta"),
            ("m1-card", "m1-label", "m1-value", "m1-delta"),
            ("m2-card", "m2-label", "m2-value", "m2-delta"),
            ("m3-card", "m3-label", "m3-value", "m3-delta"),
        ] {
            let card = cx
                .debug_bounds(card_sel)
                .unwrap_or_else(|| panic!("missing bounds for {card_sel}"));
            assert!(card.size.width > px(0.0) && card.size.height > px(0.0));
            if let Some(prev) = prev_right {
                assert!(
                    card.left() >= prev - px(0.5),
                    "{card_sel} overlapped previous card: prev_right={prev:?}, left={:?}",
                    card.left()
                );
            }
            prev_right = Some(card.right());
            if let Some(expected_h) = first_card_height {
                assert!(
                    (card.size.height - expected_h).abs() <= px(1.0),
                    "grid row cards should stretch to equal height: expected={expected_h:?}, got={:?}",
                    card.size.height
                );
            } else {
                first_card_height = Some(card.size.height);
            }

            for part_sel in [label_sel, value_sel, delta_sel] {
                let bounds = cx
                    .debug_bounds(part_sel)
                    .unwrap_or_else(|| panic!("missing bounds for {part_sel}"));
                assert!(
                    bounds.left() >= card.left() - px(0.5)
                        && bounds.right() <= card.right() + px(0.5)
                        && bounds.bottom() <= card.bottom() + px(0.5),
                    "{part_sel} overflowed {card_sel}: part={bounds:?}, card={card:?}"
                );
            }
        }

        let standalone_card = cx
            .debug_bounds("standalone-card")
            .expect("missing bounds for standalone-card");
        assert!(
            standalone_card.size.height > px(20.0),
            "standalone metric card should keep natural height, got {standalone_card:?}"
        );
        let standalone_val = cx
            .debug_bounds("standalone-value")
            .expect("missing bounds for standalone-value");
        let standalone_delta = cx
            .debug_bounds("standalone-delta")
            .expect("missing bounds for standalone-delta");
        assert!(
            standalone_delta.left() >= standalone_val.right() - px(0.5),
            "short value + delta should stay on the same row: val={standalone_val:?}, delta={standalone_delta:?}"
        );
    }

    #[test]
    fn ui_surface_copy_markdown_falls_back_to_spec_and_title() {
        let surface_id = vibex_core::UiSurfaceId::new();
        let spec = UiSpecDocument {
            version: 1,
            root: UiNode {
                id: "body".to_string(),
                kind: UiNodeKind::Text {
                    text: "Rendered body content".to_string(),
                    tone: UiSemanticTone::Neutral,
                    emphasis: false,
                    monospace: false,
                },
            },
        };
        let with_markdown = UiSurfacePayload {
            surface_id: surface_id.clone(),
            revision: 1,
            mode: UiSurfaceMode::Spec,
            interaction: UiInteractionMode::Passive,
            status: UiSurfaceStatus::Active,
            title: "Card Title".to_string(),
            subtitle: Some("Card Subtitle".to_string()),
            origin_label: "Agent UI".to_string(),
            fallback_markdown: "Explicit markdown".to_string(),
            spec: Some(spec.clone()),
            html_meta: None,
            pinned: false,
        };
        assert_eq!(
            ui_surface_copy_markdown(&with_markdown),
            "Explicit markdown"
        );

        let mut from_spec = with_markdown.clone();
        from_spec.fallback_markdown.clear();
        let rendered = ui_surface_copy_markdown(&from_spec);
        assert!(
            rendered.contains("Card Title") && rendered.contains("Rendered body content"),
            "empty fallback_markdown should render from spec, got: {rendered:?}"
        );

        let mut title_only = from_spec;
        title_only.spec = None;
        assert_eq!(
            ui_surface_copy_markdown(&title_only),
            "Card Title\nCard Subtitle"
        );
    }

    #[gpui::test]
    fn agent_ui_card_supports_pointer_selection_table_drag_guard_and_context_menu(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::{AppContext as _, Modifiers, MouseButton, point};
        use gpui_base::Root;
        use std::cell::RefCell;
        use std::rc::Rc;
        use vibex_core::{
            TimelineItem, TimelineItemId, TimelineItemKind, TimelinePayloadDepth,
            TimelineRedactionState, TimelineSource, UiSurfaceId, VibexSessionId,
        };
        use vibex_desktop_model::{DesktopUiStateV1, LocaleMode, timeline_rows};

        struct AgentUiCardHost {
            workbench: Entity<VibexWorkbench>,
            primary_row: TimelineRow,
            secondary_row: TimelineRow,
        }

        impl gpui::Render for AgentUiCardHost {
            fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let primary_card = self.workbench.update(cx, |this, cx| {
                    this.render_ui_surface_card(&self.primary_row, window, cx)
                });
                let secondary_card = self.workbench.update(cx, |this, cx| {
                    this.render_ui_surface_card(&self.secondary_row, window, cx)
                });
                v_flex()
                    .w(px(720.0))
                    .gap_4()
                    .p_4()
                    .child(
                        div()
                            .id("primary-agent-ui-host")
                            .debug_selector(|| "primary-agent-ui-host".into())
                            .w_full()
                            .child(primary_card),
                    )
                    .child(
                        div()
                            .id("secondary-agent-ui-host")
                            .debug_selector(|| "secondary-agent-ui-host".into())
                            .w_full()
                            .child(secondary_card),
                    )
            }
        }

        cx.update(gpui_component::init);
        let session_id = VibexSessionId::parse("session_agent_ui_selection_test").unwrap();
        let primary_id = UiSurfaceId::new();
        let secondary_id = UiSurfaceId::new();

        let primary_spec = UiSpecDocument {
            version: 1,
            root: UiNode {
                id: "root".to_string(),
                kind: UiNodeKind::Stack {
                    direction: UiStackDirection::Vertical,
                    gap: UiGap::Sm,
                    children: vec![
                        UiNode {
                            id: "summary".to_string(),
                            kind: UiNodeKind::Text {
                                text: "alpha beta gamma delta epsilon".to_string(),
                                tone: UiSemanticTone::Neutral,
                                emphasis: false,
                                monospace: false,
                            },
                        },
                        UiNode {
                            id: "tbl".to_string(),
                            kind: UiNodeKind::Table {
                                columns: vec![
                                    UiTableColumn {
                                        key: "service".to_string(),
                                        label: "Service".to_string(),
                                    },
                                    UiTableColumn {
                                        key: "detail".to_string(),
                                        label: "Detail".to_string(),
                                    },
                                ],
                                rows: vec![vec![
                                    "gateway".to_string(),
                                    "selectable table cell content".to_string(),
                                ]],
                            },
                        },
                    ],
                },
            },
        };
        let primary_payload = UiSurfacePayload {
            surface_id: primary_id.clone(),
            revision: 1,
            mode: UiSurfaceMode::Spec,
            interaction: UiInteractionMode::Passive,
            status: UiSurfaceStatus::Active,
            title: "Deployment Report".to_string(),
            subtitle: None,
            origin_label: "Agent UI".to_string(),
            fallback_markdown: "Deployment Report\nalpha beta gamma delta epsilon".to_string(),
            spec: Some(primary_spec),
            html_meta: None,
            pinned: false,
        };
        let secondary_payload = UiSurfacePayload {
            surface_id: secondary_id.clone(),
            revision: 1,
            mode: UiSurfaceMode::Spec,
            interaction: UiInteractionMode::Passive,
            status: UiSurfaceStatus::Active,
            title: "Other Card".to_string(),
            subtitle: None,
            origin_label: "Agent UI".to_string(),
            fallback_markdown: "Other Card body".to_string(),
            spec: Some(UiSpecDocument {
                version: 1,
                root: UiNode {
                    id: "other_body".to_string(),
                    kind: UiNodeKind::Text {
                        text: "other card content".to_string(),
                        tone: UiSemanticTone::Neutral,
                        emphasis: false,
                        monospace: false,
                    },
                },
            }),
            html_meta: None,
            pinned: false,
        };

        let items = vec![
            TimelineItem {
                id: TimelineItemId::new(),
                session_id: session_id.clone(),
                sequence: 1,
                timestamp_ms: 1_700_000_001_000,
                kind: TimelineItemKind::UiSurface,
                source: TimelineSource::Agent,
                correlation_id: None,
                provider_correlation_id: None,
                redaction_state: TimelineRedactionState::None,
                execution_attribution: None,
                payload_depth: TimelinePayloadDepth::Detail,
                payload: TimelinePayload::UiSurface(primary_payload.clone()),
            },
            TimelineItem {
                id: TimelineItemId::new(),
                session_id: session_id.clone(),
                sequence: 2,
                timestamp_ms: 1_700_000_002_000,
                kind: TimelineItemKind::UiSurface,
                source: TimelineSource::Agent,
                correlation_id: None,
                provider_correlation_id: None,
                redaction_state: TimelineRedactionState::None,
                execution_attribution: None,
                payload_depth: TimelinePayloadDepth::Detail,
                payload: TimelinePayload::UiSurface(secondary_payload),
            },
        ];
        let rows = timeline_rows(&items);
        let primary_row = rows
            .iter()
            .find(|r| r.id == format!("ui-surface:{primary_id}"))
            .expect("primary ui surface row")
            .clone();
        let secondary_row = rows
            .iter()
            .find(|r| r.id == format!("ui-surface:{secondary_id}"))
            .expect("secondary ui surface row")
            .clone();

        let workbench_slot: Rc<RefCell<Option<Entity<VibexWorkbench>>>> =
            Rc::new(RefCell::new(None));
        let stored_slot = workbench_slot.clone();
        let init_items = items.clone();
        let init_session = session_id.clone();
        let init_primary = primary_row.clone();
        let init_secondary = secondary_row.clone();

        let (_, cx) = cx.add_window_view(move |window, cx| {
            let mut ui_state = DesktopUiStateV1::default();
            ui_state.appearance.locale = LocaleMode::En;
            let workbench = cx.new(|cx| {
                let mut wb = VibexWorkbench::with_initial_state(None, ui_state, None, window, cx);
                wb.selected_session_id = Some(init_session.clone());
                wb.view_session_id = Some(init_session.clone());
                wb.timeline.session_id = Some(init_session);
                wb.timeline.items = init_items;
                wb.timeline.revision = 1;
                wb
            });
            *stored_slot.borrow_mut() = Some(workbench.clone());
            let host = cx.new(|_| AgentUiCardHost {
                workbench,
                primary_row: init_primary,
                secondary_row: init_secondary,
            });
            Root::new(host, window, cx)
        });
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });

        let workbench = workbench_slot.borrow().clone().expect("workbench created");
        let card_bounds = cx
            .debug_bounds("primary-agent-ui-host")
            .expect("primary card bounds");

        // 1. Drag across the primary card body into the second table cell to select text.
        let drag_start = point(card_bounds.left() + px(14.0), card_bounds.top() + px(48.0));
        let drag_end = point(
            card_bounds.right() - px(52.0),
            card_bounds.bottom() - px(28.0),
        );
        cx.simulate_mouse_down(drag_start, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(drag_end, Some(MouseButton::Left), Modifiers::none());
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.simulate_mouse_up(drag_end, MouseButton::Left, Modifiers::none());
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });

        let selected = cx.update(TextSelection::selected_text);
        assert!(
            selected.contains("alpha") && selected.contains("selectable table cell content"),
            "dragging across Agent UI card must select text across nodes and table cells, got {selected:?}"
        );

        // 2. Selection ownership is isolated to the selected card.
        cx.update(|window, cx| {
            assert!(
                workbench
                    .read(cx)
                    .ui_surface_has_selection(primary_id.as_str(), cx),
                "primary card must report active selection"
            );
            assert!(
                !workbench
                    .read(cx)
                    .ui_surface_has_selection(secondary_id.as_str(), cx),
                "unrelated card must not report active selection"
            );
            assert!(
                workbench
                    .update(cx, |wb, cx| {
                        wb.ui_surface_selected_text(primary_id.as_str(), window, cx)
                    })
                    .is_some(),
                "primary card selected_text should be available for context menu"
            );
            assert!(
                workbench
                    .update(cx, |wb, cx| {
                        wb.ui_surface_selected_text(secondary_id.as_str(), window, cx)
                    })
                    .is_none(),
                "unrelated card selected_text must be None"
            );
            // Dragging across the table row must not have toggled row expansion.
            let expanded_row = workbench
                .read(cx)
                .ui_surface_forms
                .get(primary_id.as_str())
                .and_then(|form| form.selected_table_row("tbl"));
            assert_eq!(
                expanded_row, None,
                "drag-selecting across a table row must not toggle row expansion"
            );
        });

        // 3. Right-click keeps selection intact and builds non-empty context menus both with and without selection.
        cx.simulate_mouse_down(drag_end, MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_up(drag_end, MouseButton::Right, Modifiers::none());
        cx.update(|window, cx| {
            let _ = window.draw(cx);
            assert!(
                TextSelection::has_selection(window, cx),
                "right-clicking an Agent UI card must preserve the active selection"
            );
            let resolved = ResolvedUiSurface {
                payload: primary_payload.clone(),
                effective_status: UiSurfaceStatus::Active,
                action: None,
                latest_sequence: 1,
            };
            let menu_ctx = UiSurfaceMenuContext {
                resolved,
                timestamp_ms: Some(1_700_000_001_000),
                row_is_live_view: true,
                can_export_png: false,
            };
            let weak = workbench.downgrade();
            let menu_with_sel = PopupMenu::build(window, cx, |menu, window, cx| {
                workbench.update(cx, |this, cx| {
                    this.build_ui_surface_context_menu(
                        menu,
                        window,
                        cx,
                        weak.clone(),
                        menu_ctx.clone(),
                    )
                })
            });
            assert!(
                !menu_with_sel.read(cx).is_empty(),
                "selection context menu on Agent UI card must have items"
            );

            TextSelection::clear(window, cx);
            let menu_without_sel = PopupMenu::build(window, cx, |menu, window, cx| {
                workbench.update(cx, |this, cx| {
                    this.build_ui_surface_context_menu(menu, window, cx, weak, menu_ctx)
                })
            });
            assert!(
                !menu_without_sel.read(cx).is_empty(),
                "card context menu on Agent UI card must have items"
            );
        });

        // 4. Plain click on the table row (with no drag) still toggles row expansion.
        let table_row_click = point(
            card_bounds.left() + px(28.0),
            card_bounds.bottom() - px(24.0),
        );
        cx.simulate_mouse_down(table_row_click, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(table_row_click, MouseButton::Left, Modifiers::none());
        cx.update(|window, cx| {
            let _ = window.draw(cx);
            let expanded_row = workbench
                .read(cx)
                .ui_surface_forms
                .get(primary_id.as_str())
                .and_then(|form| form.selected_table_row("tbl"));
            assert_eq!(
                expanded_row,
                Some(0),
                "plain click on an Agent UI table row must still expand row details"
            );
        });
    }

    fn ui_surface_tmp_entries(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .expect("read_dir")
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp."))
            .collect()
    }

    #[test]
    fn private_ui_surface_artifact_enforces_0700_0600_and_overwrites_atomically() {
        let temp = tempfile::tempdir().expect("tempdir");
        let preview_dir = temp.path().join("ui-surface-preview");
        let snapshots_dir = preview_dir.join("snapshots");
        let exports_dir = preview_dir.join("exports");

        // Pre-create permissive directories and file to confirm tightening on write.
        std::fs::create_dir_all(&snapshots_dir).unwrap();
        std::fs::create_dir_all(&exports_dir).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            for dir in [&preview_dir, &snapshots_dir, &exports_dir] {
                std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            let stale_html = preview_dir.join("card-1.html");
            std::fs::write(&stale_html, b"old-html").unwrap();
            std::fs::set_permissions(&stale_html, std::fs::Permissions::from_mode(0o644)).unwrap();
        }

        let html_path = write_private_ui_surface_artifact(
            &preview_dir,
            None,
            "card-1.html",
            b"<html>v1</html>",
        )
        .expect("write preview html");
        let snap_path = write_private_ui_surface_artifact(
            &preview_dir,
            Some("snapshots"),
            "card-1-r1.png",
            b"png-v1",
        )
        .expect("write snapshot png");
        let export_path = write_private_ui_surface_artifact(
            &preview_dir,
            Some("exports"),
            "card-1-r1.png",
            b"export-v1",
        )
        .expect("write export png");

        assert_eq!(std::fs::read(&html_path).unwrap(), b"<html>v1</html>");
        assert_eq!(std::fs::read(&snap_path).unwrap(), b"png-v1");
        assert_eq!(std::fs::read(&export_path).unwrap(), b"export-v1");

        // Overwrite atomically.
        write_private_ui_surface_artifact(&preview_dir, None, "card-1.html", b"<html>v2</html>")
            .expect("overwrite preview html");
        assert_eq!(std::fs::read(&html_path).unwrap(), b"<html>v2</html>");

        for dir in [&preview_dir, &snapshots_dir, &exports_dir] {
            assert!(ui_surface_tmp_entries(dir).is_empty());
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            for dir in [&preview_dir, &snapshots_dir, &exports_dir] {
                assert_eq!(
                    std::fs::metadata(dir).unwrap().permissions().mode() & 0o777,
                    0o700,
                    "UI surface directory {dir:?} must be restricted to 0700"
                );
            }
            for file in [&html_path, &snap_path, &export_path] {
                assert_eq!(
                    std::fs::metadata(file).unwrap().permissions().mode() & 0o777,
                    0o600,
                    "UI surface artifact {file:?} must be restricted to 0600"
                );
            }
        }

        // "." must be accepted as a safe no-op.
        ensure_private_ui_surface_dir(Path::new(".")).expect("dot dir no-op");
    }

    #[test]
    fn private_ui_surface_artifact_blocks_symlink_traversal_and_cleans_up_on_rename_error() {
        let temp = tempfile::tempdir().expect("tempdir");
        let preview_dir = temp.path().join("ui-surface-preview");
        std::fs::create_dir_all(&preview_dir).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::{PermissionsExt as _, symlink};

            // 1. Directory tightening must never follow symlinks.
            let external_dir = temp.path().join("external-dir");
            std::fs::create_dir_all(&external_dir).unwrap();
            std::fs::set_permissions(&external_dir, std::fs::Permissions::from_mode(0o755))
                .unwrap();
            let linked_dir = temp.path().join("linked-preview");
            symlink(&external_dir, &linked_dir).unwrap();
            ensure_private_ui_surface_dir(&linked_dir).unwrap();
            assert_eq!(
                std::fs::metadata(&external_dir)
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o755,
                "ensure_private_ui_surface_dir must not follow symlinked directories"
            );

            // 2. Planted sibling .tmp. symlinks (live and dangling) must be skipped by create_new(true).
            let victim = temp.path().join("victim.txt");
            std::fs::write(&victim, b"untouched").unwrap();
            let dangling_victim = temp.path().join("dangling-victim.txt");
            let pid = std::process::id();
            let target = preview_dir.join("card-symlink.html");
            symlink(
                &victim,
                preview_dir.join(format!(".card-symlink.html.tmp.{pid}.10")),
            )
            .unwrap();
            symlink(
                &dangling_victim,
                preview_dir.join(format!(".card-symlink.html.tmp.{pid}.11")),
            )
            .unwrap();
            let seq = AtomicU64::new(10);
            write_ui_surface_file_atomic_with_seq(&target, b"<html>safe</html>", &seq)
                .expect("write must skip colliding symlinks");
            assert_eq!(std::fs::read(&target).unwrap(), b"<html>safe</html>");
            assert_eq!(std::fs::read(&victim).unwrap(), b"untouched");
            assert!(!dangling_victim.exists());
            assert_eq!(seq.load(Ordering::Relaxed), 13);

            // 3. Replacing a symlink at the target path replaces the link itself without traversing it.
            let target_symlink = preview_dir.join("target-link.html");
            symlink(&victim, &target_symlink).unwrap();
            write_ui_surface_file_atomic(&target_symlink, b"<html>replaced</html>")
                .expect("atomic rename replaces target symlink");
            assert!(
                !std::fs::symlink_metadata(&target_symlink)
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );
            assert_eq!(
                std::fs::read(&target_symlink).unwrap(),
                b"<html>replaced</html>"
            );
            assert_eq!(
                std::fs::read(&victim).unwrap(),
                b"untouched",
                "atomic rename must never overwrite the target of a pre-existing symlink"
            );

            // 4. Exhausting all 64 sibling .tmp. slots fails cleanly without traversing symlinks.
            let exhausted = preview_dir.join("exhausted.html");
            for offset in 0..MAX_UI_SURFACE_TEMP_ATTEMPTS as u64 {
                symlink(
                    &victim,
                    preview_dir.join(format!(".exhausted.html.tmp.{pid}.{offset}")),
                )
                .unwrap();
            }
            let exhausted_seq = AtomicU64::new(0);
            let err = write_ui_surface_file_atomic_with_seq(
                &exhausted,
                b"<html>nope</html>",
                &exhausted_seq,
            )
            .expect_err("exhausted temp slots must error");
            assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
            assert!(!exhausted.exists());
            assert_eq!(std::fs::read(&victim).unwrap(), b"untouched");
        }

        // Rename failure over an existing directory must remove the allocated sibling temp file.
        let rename_fail_dir = temp.path().join("rename-fail-root");
        let blocking_dir = rename_fail_dir.join("blocked.png");
        std::fs::create_dir_all(&blocking_dir).unwrap();
        let err = write_private_ui_surface_artifact(&rename_fail_dir, None, "blocked.png", b"png")
            .expect_err("rename over existing directory must fail");
        assert!(matches!(err.0, UiSurfaceWriteStage::File));
        assert!(
            ui_surface_tmp_entries(&rename_fail_dir).is_empty(),
            "failed rename must clean up sibling .tmp. files"
        );
    }

    #[test]
    fn html_canvas_preview_aspect_ratio_and_relative_time_are_well_bounded() {
        assert!((html_canvas_preview_aspect_ratio(Some(900), Some(600), None) - 1.5).abs() < 0.01);
        assert!(
            (html_canvas_preview_aspect_ratio(Some(900), Some(100), None) - 3.6).abs() < 0.01,
            "ultra-wide banners should clamp aspect ratio"
        );
        assert!(
            (html_canvas_preview_aspect_ratio(Some(200), Some(1200), None) - 0.75).abs() < 0.01,
            "tall portrait images should clamp aspect ratio"
        );
        assert!(
            (html_canvas_preview_aspect_ratio(None, None, Some(450)) - 2.0).abs() < 0.01,
            "preferred height should derive fallback aspect ratio against 900px capture width"
        );
        assert!((html_canvas_preview_aspect_ratio(None, None, None) - 1.6).abs() < 0.01);

        let now = 1_750_000_000_000;
        assert_eq!(
            format_canvas_card_time(now - 20_000, now, locale::ResolvedLocale::ZhCn),
            "刚刚"
        );
        assert_eq!(
            format_canvas_card_time(now - 20_000, now, locale::ResolvedLocale::En),
            "Just now"
        );
        assert_eq!(
            format_canvas_card_time(now - 12 * 60_000, now, locale::ResolvedLocale::ZhCn),
            "12 分钟前"
        );
        assert_eq!(
            format_canvas_card_time(now - 3 * 3_600_000, now, locale::ResolvedLocale::En),
            "3h ago"
        );
    }

    #[gpui::test]
    fn html_canvas_snapshot_preview_fills_full_width_top_aligned_with_visible_launch_cue(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::AppContext as _;
        use gpui_base::Root;
        use std::io::Cursor;
        use vibex_core::{
            TimelineItem, TimelineItemId, TimelineItemKind, TimelinePayloadDepth,
            TimelineRedactionState, TimelineSource, UiHtmlSurfaceMeta, UiSurfaceId, VibexSessionId,
        };
        use vibex_desktop_model::{DesktopUiStateV1, LocaleMode, timeline_rows};

        struct HtmlCanvasCardHost {
            workbench: Entity<VibexWorkbench>,
            row: TimelineRow,
        }

        impl gpui::Render for HtmlCanvasCardHost {
            fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let card = self.workbench.update(cx, |this, cx| {
                    this.render_ui_surface_card(&self.row, window, cx)
                });
                v_flex().w(px(720.0)).p_4().child(card)
            }
        }

        cx.update(gpui_component::init);
        let session_id = VibexSessionId::parse("session_html_canvas_layout_test").unwrap();
        let surface_id = UiSurfaceId::parse("uisurf_html_canvas_layout_test").unwrap();
        let surface_id_str = surface_id.to_string();

        // Encode a valid 3:2 (180x120) PNG representing a 900x600 HTML canvas snapshot.
        let mut png_bytes = Vec::new();
        let rgb_img = image::RgbImage::from_pixel(180, 120, image::Rgb([30, 34, 46]));
        image::DynamicImage::ImageRgb8(rgb_img)
            .write_to(&mut Cursor::new(&mut png_bytes), image::ImageFormat::Png)
            .expect("encode test png");

        let payload = UiSurfacePayload {
            surface_id: surface_id.clone(),
            revision: 1,
            mode: UiSurfaceMode::Html,
            interaction: UiInteractionMode::Passive,
            status: UiSurfaceStatus::Active,
            title: "Architecture Prototype".to_string(),
            subtitle: Some("Interactive layout and optical surface explorer".to_string()),
            origin_label: "Agent Canvas".to_string(),
            fallback_markdown: "Prototype summary.".to_string(),
            spec: None,
            html_meta: Some(UiHtmlSurfaceMeta {
                artifact_id: Some("art_html_layout".to_string()),
                snapshot_artifact_id: Some("art_png_layout".to_string()),
                preferred_height_px: Some(600),
                snapshot_width: Some(900),
                snapshot_height: Some(600),
                ..Default::default()
            }),
            pinned: false,
        };

        // Historical timestamp so the card stays in its unopened snapshot silhouette.
        let historical_ts = 1_700_000_001_000;
        let items = vec![TimelineItem {
            id: TimelineItemId::new(),
            session_id: session_id.clone(),
            sequence: 1,
            timestamp_ms: historical_ts,
            kind: TimelineItemKind::UiSurface,
            source: TimelineSource::Agent,
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: TimelinePayloadDepth::Detail,
            payload: TimelinePayload::UiSurface(payload),
        }];
        let row = timeline_rows(&items)
            .into_iter()
            .find(|r| r.id == format!("ui-surface:{surface_id}"))
            .expect("html ui surface row");

        let init_items = items;
        let init_session = session_id;
        let init_sid = surface_id_str;
        let (_, cx) = cx.add_window_view(move |window, cx| {
            let mut ui_state = DesktopUiStateV1::default();
            ui_state.appearance.locale = LocaleMode::En;
            let workbench = cx.new(|cx| {
                let mut wb = VibexWorkbench::with_initial_state(None, ui_state, None, window, cx);
                wb.selected_session_id = Some(init_session.clone());
                wb.view_session_id = Some(init_session.clone());
                wb.timeline.session_id = Some(init_session);
                wb.timeline.items = init_items;
                wb.timeline.revision = 1;
                let image = Arc::new(Image::from_bytes(ImageFormat::Png, png_bytes.clone()));
                wb.ui_surface_snapshots.insert(
                    format!("{init_sid}:1"),
                    UiSurfaceSnapshotEntry::Ready {
                        image,
                        png_bytes,
                        cache_path: None,
                        width: Some(900),
                        height: Some(600),
                    },
                );
                wb
            });
            let host = cx.new(|_| HtmlCanvasCardHost { workbench, row });
            Root::new(host, window, cx)
        });
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });

        let viewport = cx
            .debug_bounds("ui-html-thumb:uisurf_html_canvas_layout_test")
            .expect("optical viewport bounds");
        let frame = cx
            .debug_bounds("ui-html-thumb-frame:uisurf_html_canvas_layout_test")
            .expect("snapshot frame bounds");
        let cue = cx
            .debug_bounds("ui-html-thumb-cue:uisurf_html_canvas_layout_test")
            .expect("floating launch cue bounds");

        assert!(
            viewport.size.width >= px(640.0),
            "viewport should span the card width, got {:?}",
            viewport.size.width
        );
        assert!(
            (frame.size.width - viewport.size.width).abs() <= px(3.0),
            "snapshot frame must span 100% of viewport width without dead side letterboxing: frame={:?}, viewport={:?}",
            frame,
            viewport
        );
        assert!(
            (frame.top() - viewport.top()).abs() <= px(2.0),
            "tall snapshot must anchor to the top of the viewport so headers stay visible: frame={:?}, viewport={:?}",
            frame,
            viewport
        );
        assert!(
            viewport.size.height <= px(HTML_CANVAS_PREVIEW_MAX_HEIGHT_PX + 2.0),
            "viewport height must stay bounded, got {:?}",
            viewport.size.height
        );
        assert!(
            cue.right() <= viewport.right() && cue.bottom() <= viewport.bottom(),
            "floating launch cue must stay inside visible viewport bounds: cue={:?}, viewport={:?}",
            cue,
            viewport
        );
    }
}
