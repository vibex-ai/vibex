use std::{
    fs,
    io::{self, Read as _},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};

use gpui::{
    AnyElement, Context, IntoElement, Render, WeakEntity, Window, div, prelude::*, px, uniform_list,
};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    scroll::ScrollableElement as _,
    v_flex,
};
use vibex_content::{
    OFFICE_MAX_DECODED_BYTES, OfficeDocumentController, OfficeDocumentModel, OfficeFileKind,
    OfficePresentationDocument, OfficeSheetDocument, OfficeTextDocument,
};

use crate::locale;

#[derive(Debug, Clone, PartialEq, Eq)]
enum OfficeSurfacePhase {
    Empty,
    Loading,
    Ready(OfficeDocumentModel),
    Error { code: String, message: String },
    Closed,
}

pub struct OfficeSurface {
    controller: OfficeDocumentController,
    document_path: Option<PathBuf>,
    generation: u64,
    phase: OfficeSurfacePhase,
    active_sheet_index: usize,
    note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfficePhysicalObservation {
    pub ready: bool,
    pub closed: bool,
    pub kind: &'static str,
    pub visible_items: usize,
    pub resident_items: usize,
    pub resident_bytes: usize,
    pub system_open_available: bool,
}

/// Keep Windows helper processes (such as `rundll32.exe`) from briefly
/// flashing a console window when the GUI app opens a document through them.
#[cfg(any(target_os = "windows", test))]
fn suppress_child_console_window(command: &mut Command) {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt as _;

        command.creation_flags(0x0800_0000);
    }

    #[cfg(not(target_os = "windows"))]
    let _ = command;
}

#[cfg(any(target_os = "windows", test))]
fn build_windows_system_open_command(path: &Path) -> Command {
    let mut command = Command::new("rundll32.exe");
    command
        .arg("url.dll,FileProtocolHandler")
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    suppress_child_console_window(&mut command);
    command
}

#[cfg(any(all(not(target_os = "macos"), not(target_os = "windows")), test))]
fn build_unix_system_open_command(program: &str, args: &[&str], path: &Path) -> Command {
    let mut command = Command::new(program);
    command
        .args(args)
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    vibex_core::process_environment::sanitize_inherited_appimage_environment(&mut command);
    command
}

#[cfg(target_os = "macos")]
fn spawn_system_open(path: &Path) -> io::Result<Child> {
    let mut command = Command::new("open");
    command
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command.spawn()
}

#[cfg(target_os = "windows")]
fn spawn_system_open(path: &Path) -> io::Result<Child> {
    build_windows_system_open_command(path).spawn()
}

#[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
fn spawn_system_open(path: &Path) -> io::Result<Child> {
    match build_unix_system_open_command("xdg-open", &[], path).spawn() {
        Ok(child) => Ok(child),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            build_unix_system_open_command("gio", &["open"], path).spawn()
        }
        Err(error) => Err(error),
    }
}

impl OfficeSurface {
    pub fn physical_observation(&self) -> OfficePhysicalObservation {
        let (ready, closed, kind, visible_items, system_open_available) = match &self.phase {
            OfficeSurfacePhase::Ready(OfficeDocumentModel::Text(document)) => {
                (true, false, "docx", document.paragraphs.len(), true)
            }
            OfficeSurfacePhase::Ready(OfficeDocumentModel::Sheet(document)) => {
                let row_count = document
                    .sheets
                    .get(self.active_sheet_index)
                    .map(|tab| tab.rows.len())
                    .unwrap_or_else(|| document.rows.len());
                (
                    true,
                    false,
                    match document.kind {
                        OfficeFileKind::Ods => "ods",
                        _ => "xlsx",
                    },
                    row_count,
                    true,
                )
            }
            OfficeSurfacePhase::Ready(OfficeDocumentModel::Presentation(document)) => {
                (true, false, "pptx", document.slides.len(), true)
            }
            OfficeSurfacePhase::Ready(OfficeDocumentModel::Unsupported(document)) => (
                true,
                false,
                "unsupported",
                0,
                document.system_open_available,
            ),
            OfficeSurfacePhase::Closed => (false, true, "closed", 0, false),
            _ => (false, false, "unavailable", 0, self.document_path.is_some()),
        };
        let resources = self.controller.diagnostics().resources;
        OfficePhysicalObservation {
            ready,
            closed,
            kind,
            visible_items,
            resident_items: resources.resident_items,
            resident_bytes: resources.resident_bytes,
            system_open_available,
        }
    }

    pub fn physical_close(&mut self, cx: &mut Context<Self>) {
        self.close_document(cx);
    }

    pub fn new(document_path: Option<PathBuf>, cx: &mut Context<Self>) -> Self {
        let mut surface = Self {
            controller: OfficeDocumentController::new(),
            document_path: None,
            generation: 0,
            phase: OfficeSurfacePhase::Empty,
            active_sheet_index: 0,
            note: None,
        };
        if let Some(path) = document_path {
            surface.open_document(path, cx);
        }
        surface
    }

    fn open_document(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.generation = self.generation.saturating_add(1).max(1);
        let generation = self.generation;
        self.document_path = Some(path.clone());
        self.active_sheet_index = 0;
        self.phase = OfficeSurfacePhase::Loading;
        let load = cx.background_spawn(async move { load_office_document(path, generation) });
        cx.spawn(async move |entity: WeakEntity<Self>, cx| {
            let (controller, phase) = load.await;
            let _ = entity.update(cx, |this, cx| {
                // A newer open (generation) or an explicit close/retry (phase)
                // supersedes this load; drop the stale result.
                if this.generation != generation
                    || !matches!(this.phase, OfficeSurfacePhase::Loading)
                {
                    return;
                }
                this.controller = controller;
                this.active_sheet_index = 0;
                if matches!(phase, OfficeSurfacePhase::Ready(_)) {
                    this.note = None;
                }
                this.phase = phase;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn retry(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.document_path.clone() {
            self.open_document(path, cx);
        }
    }

    fn close_document(&mut self, cx: &mut Context<Self>) {
        let _ = self.controller.close(self.generation);
        self.document_path = None;
        self.active_sheet_index = 0;
        self.phase = OfficeSurfacePhase::Closed;
        self.note = Some(
            locale::text(
                "Office document closed and parsed content released",
                "已关闭 Office 文档并释放解析内容",
                "已關閉 Office 文件並釋放解析內容",
            )
            .into(),
        );
        cx.notify();
    }

    fn open_in_system(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.document_path.as_ref() else {
            return;
        };
        let result = spawn_system_open(path);
        self.note = Some(match result {
            Ok(mut child) => {
                let _ = std::thread::Builder::new()
                    .name("vibex-office-open-reaper".to_string())
                    .spawn(move || {
                        let _ = child.wait();
                    });
                locale::text(
                    "System open requested",
                    "已请求系统应用打开",
                    "已請求系統應用開啟",
                )
                .into()
            }
            Err(error) => locale::text_filled(
                "System open failed: {error}",
                "系统打开失败：{error}",
                "系統開啟失敗：{error}",
                &[("error", error.to_string())],
            ),
        });
        cx.notify();
    }

    fn render_model(&self, model: &OfficeDocumentModel, cx: &mut Context<Self>) -> AnyElement {
        match model {
            OfficeDocumentModel::Text(document) => self.render_text(document, cx),
            OfficeDocumentModel::Sheet(sheet) => self.render_sheet(sheet, cx),
            OfficeDocumentModel::Presentation(deck) => self.render_presentation(deck, cx),
            OfficeDocumentModel::Unsupported(document) => v_flex()
                .gap_2()
                .p_4()
                .child(div().font_semibold().child(locale::text(
                    "Legacy Office format is not previewable",
                    "旧版 Office 格式暂不支持预览",
                    "舊版 Office 格式暫不支援預覽",
                )))
                .child(div().text_sm().child(document.reason_code.clone()))
                .child(div().text_sm().child(locale::text(
                    "Use the explicit system-open action if needed.",
                    "如需查看，请点击“系统打开”。",
                    "如需檢視，請點擊「系統開啟」。",
                )))
                .into_any_element(),
        }
    }

    fn render_text(&self, document: &OfficeTextDocument, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .gap_3()
            .p_4()
            .child(div().text_lg().font_semibold().child(
                document.title.clone().unwrap_or_else(|| {
                    locale::text("DOCX document", "DOCX 文档", "DOCX 文件").into()
                }),
            ))
            .children(document.paragraphs.iter().cloned().map(|paragraph| {
                div()
                    .text_sm()
                    .text_color(cx.theme().foreground)
                    .child(paragraph)
            }))
            .into_any_element()
    }

    fn render_sheet(&self, sheet: &OfficeSheetDocument, cx: &mut Context<Self>) -> AnyElement {
        let sheet_count = sheet.sheets.len();
        let active_index = if sheet_count > 0 {
            self.active_sheet_index.min(sheet_count - 1)
        } else {
            0
        };
        let (active_name, active_rows, max_cols) = if let Some(tab) = sheet.sheets.get(active_index)
        {
            let cols = tab.rows.iter().map(Vec::len).max().unwrap_or(0);
            (tab.name.as_str(), tab.rows.as_slice(), cols)
        } else {
            let cols = sheet.rows.iter().map(Vec::len).max().unwrap_or(0);
            (sheet.sheet_name.as_str(), sheet.rows.as_slice(), cols)
        };
        let row_count = active_rows.len();
        let table_min_width = px(((max_cols.max(1) as f32) * 132.0) + 52.0);
        let sheet_tabs = sheet
            .sheets
            .iter()
            .enumerate()
            .map(|(idx, tab)| (idx, tab.name.clone()))
            .collect::<Vec<_>>();

        v_flex()
            .size_full()
            .min_h_0()
            .gap_2()
            .p_3()
            .child(
                h_flex()
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap_1()
                            .overflow_x_scrollbar()
                            .when(sheet_tabs.len() > 1, |this| {
                                this.children(sheet_tabs.into_iter().map(|(idx, name)| {
                                    let selected = idx == active_index;
                                    Button::new(format!("office-sheet-tab-{idx}"))
                                        .xsmall()
                                        .ghost()
                                        .when(selected, |btn| btn.secondary())
                                        .label(name)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.active_sheet_index = idx;
                                            cx.notify();
                                        }))
                                }))
                            })
                            .when(sheet_count <= 1, |this| {
                                this.child(
                                    div()
                                        .font_semibold()
                                        .text_sm()
                                        .child(active_name.to_string()),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("{row_count} × {max_cols}")),
                    ),
            )
            .child(
                div()
                    .id("office-sheet-horizontal-scroll")
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .overflow_x_scrollbar()
                    .child(
                        v_flex().h_full().min_h_0().min_w(table_min_width).child(
                            uniform_list(
                                ("office-sheet-rows", active_index),
                                row_count,
                                cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                                    let OfficeSurfacePhase::Ready(OfficeDocumentModel::Sheet(
                                        sheet,
                                    )) = &this.phase
                                    else {
                                        return Vec::new();
                                    };
                                    let rows = sheet
                                        .sheets
                                        .get(active_index)
                                        .map(|tab| tab.rows.as_slice())
                                        .unwrap_or(sheet.rows.as_slice());
                                    range
                                        .filter_map(|row_index| {
                                            rows.get(row_index).map(|row| (row_index, row))
                                        })
                                        .map(|(row_index, row)| {
                                            let is_header = row_index == 0;
                                            h_flex()
                                                .h(px(30.0))
                                                .child(
                                                    div()
                                                        .w(px(44.0))
                                                        .h_full()
                                                        .flex_none()
                                                        .border_1()
                                                        .border_color(cx.theme().border)
                                                        .bg(cx.theme().muted.opacity(0.45))
                                                        .px_1p5()
                                                        .py_1()
                                                        .text_xs()
                                                        .text_color(cx.theme().muted_foreground)
                                                        .child(format!("{}", row_index + 1)),
                                                )
                                                .children(row.iter().map(|value| {
                                                    div()
                                                        .w(px(132.0))
                                                        .h_full()
                                                        .flex_none()
                                                        .border_1()
                                                        .border_color(cx.theme().border)
                                                        .when(is_header, |cell| {
                                                            cell.bg(cx.theme().muted.opacity(0.35))
                                                                .font_semibold()
                                                        })
                                                        .px_2()
                                                        .py_1()
                                                        .text_xs()
                                                        .overflow_hidden()
                                                        .whitespace_nowrap()
                                                        .child(value.clone())
                                                }))
                                        })
                                        .collect()
                                }),
                            )
                            .flex_1()
                            .min_h_0(),
                        ),
                    ),
            )
            .into_any_element()
    }

    fn render_presentation(
        &self,
        deck: &OfficePresentationDocument,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        v_flex()
            .gap_3()
            .p_4()
            .children(deck.slides.iter().map(|slide| {
                v_flex()
                    .gap_2()
                    .rounded_lg()
                    .border_1()
                    .border_color(cx.theme().border)
                    .p_3()
                    .child(div().font_semibold().child(locale::text_filled(
                        "Slide {n}",
                        "第 {n} 页",
                        "第 {n} 頁",
                        &[("n", (slide.slide_index + 1).to_string())],
                    )))
                    .children(
                        slide
                            .text
                            .iter()
                            .cloned()
                            .map(|text| div().text_sm().child(text)),
                    )
            }))
            .into_any_element()
    }
}

impl Render for OfficeSurface {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let can_open = self.document_path.is_some();
        let can_retry = matches!(self.phase, OfficeSurfacePhase::Error { .. });
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .child(
                h_flex()
                    .h(px(42.0))
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .px_3()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(div().font_semibold().child(locale::text(
                        "Office preview (read-only)",
                        "Office 只读预览",
                        "Office 唯讀預覽",
                    )))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("office-retry")
                                    .label(locale::text("Retry", "重试", "重試"))
                                    .secondary()
                                    .small()
                                    .disabled(!can_retry)
                                    .on_click(cx.listener(|this, _, _, cx| this.retry(cx))),
                            )
                            .child(
                                Button::new("office-system-open")
                                    .label(locale::text("Open in system", "系统打开", "系統開啟"))
                                    .secondary()
                                    .small()
                                    .disabled(!can_open)
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.open_in_system(cx)),
                                    ),
                            )
                            .child(
                                Button::new("office-close")
                                    .label(locale::text("Close", "关闭", "關閉"))
                                    .secondary()
                                    .small()
                                    .disabled(!can_open)
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.close_document(cx)),
                                    ),
                            ),
                    ),
            )
            .child({
                let body = match &self.phase {
                    OfficeSurfacePhase::Empty => div()
                        .p_4()
                        .child(locale::text(
                            "No Office document selected",
                            "未选择 Office 文档",
                            "未選擇 Office 文件",
                        ))
                        .into_any_element(),
                    OfficeSurfacePhase::Loading => div()
                        .p_4()
                        .child(locale::text(
                            "Loading Office document…",
                            "正在加载 Office 文档…",
                            "正在載入 Office 文件…",
                        ))
                        .into_any_element(),
                    OfficeSurfacePhase::Ready(model) => self.render_model(model, cx),
                    OfficeSurfacePhase::Error { code, message } => v_flex()
                        .gap_2()
                        .p_4()
                        .child(div().font_semibold().child(locale::text(
                            "Office preview failed",
                            "Office 预览失败",
                            "Office 預覽失敗",
                        )))
                        .child(div().text_sm().child(code.clone()))
                        .child(div().text_sm().child(message.clone()))
                        .into_any_element(),
                    OfficeSurfacePhase::Closed => div()
                        .p_4()
                        .child(locale::text(
                            "Office preview closed",
                            "Office 预览已关闭",
                            "Office 預覽已關閉",
                        ))
                        .into_any_element(),
                };
                // Sheets scroll via their own uniform_list; wrapping them in the
                // outer scrollbar would defeat row virtualization.
                if matches!(
                    &self.phase,
                    OfficeSurfacePhase::Ready(OfficeDocumentModel::Sheet(_))
                ) {
                    v_flex().flex_1().min_h_0().child(body).into_any_element()
                } else {
                    v_flex()
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        // No gutter: every body below already insets its own
                        // content by at least the bar's lane.
                        .child(body)
                        .into_any_element()
                }
            })
            .when_some(self.note.clone(), |this, note| {
                this.child(
                    div()
                        .px_3()
                        .py_2()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(note),
                )
            })
    }
}

#[derive(Debug, PartialEq, Eq)]
enum OfficeSourceRead {
    Bytes(Vec<u8>),
    ExceedsLimit,
}

/// Opens a supported Office document once (`O_NONBLOCK` on Linux/macOS,
/// allowing symlinks to regular files while rejecting directories and FIFOs)
/// and bounds reads to `max_bytes + 1` bytes before `OfficeDocumentController::open`.
fn read_office_source_bounded(path: &Path, max_bytes: usize) -> io::Result<OfficeSourceRead> {
    let path_meta = fs::metadata(path)?;
    if !path_meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "office document is not a regular file",
        ));
    }

    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NONBLOCK);
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        // macOS `<sys/fcntl.h>`: `#define O_NONBLOCK 0x0004` (stable Darwin ABI).
        options.custom_flags(0x0004);
    }

    let file = match options.open(path) {
        Ok(file) => file,
        #[cfg(target_os = "linux")]
        Err(error) if error.raw_os_error() == Some(libc::EISDIR) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "office document is not a regular file",
            ));
        }
        #[cfg(target_os = "macos")]
        Err(error) if error.raw_os_error() == Some(21) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "office document is not a regular file",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::IsADirectory => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "office document is not a regular file",
            ));
        }
        Err(error) => return Err(error),
    };

    let fd_meta = file.metadata()?;
    if !fd_meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "office document is not a regular file",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if (fd_meta.dev(), fd_meta.ino()) != (path_meta.dev(), path_meta.ino()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "office document changed during open",
            ));
        }
    }
    if fd_meta.len() > max_bytes as u64 {
        return Ok(OfficeSourceRead::ExceedsLimit);
    }

    let initial_cap = fd_meta.len().min(max_bytes as u64).min(1024 * 1024) as usize;
    let mut bytes = Vec::with_capacity(initial_cap);
    file.take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() > max_bytes {
        return Ok(OfficeSourceRead::ExceedsLimit);
    }
    Ok(OfficeSourceRead::Bytes(bytes))
}

/// Runs off the UI thread: reads and parses the document into a fresh
/// controller so large files never block rendering.
fn load_office_document(
    path: PathBuf,
    generation: u64,
) -> (OfficeDocumentController, OfficeSurfacePhase) {
    let mut controller = OfficeDocumentController::new();
    if let Err(error) = controller.activate(generation) {
        return (
            controller,
            OfficeSurfacePhase::Error {
                code: error.code,
                message: error.message,
            },
        );
    }
    let bytes = if OfficeFileKind::from_path(&path).supported() {
        match read_office_source_bounded(&path, OFFICE_MAX_DECODED_BYTES) {
            Ok(OfficeSourceRead::Bytes(bytes)) => bytes,
            Ok(OfficeSourceRead::ExceedsLimit) => {
                // Delegate to `controller.open` with an empty buffer so it records
                // the exact `office_source_size_invalid` failure & lifecycle state
                // without allocating > OFFICE_MAX_DECODED_BYTES.
                Vec::new()
            }
            Err(error) => {
                return (
                    controller,
                    OfficeSurfacePhase::Error {
                        code: "office_source_read_failed".into(),
                        message: locale::text_filled(
                            "Office document could not be read: {error}",
                            "无法读取 Office 文档：{error}",
                            "無法讀取 Office 文件：{error}",
                            &[("error", error.to_string())],
                        ),
                    },
                );
            }
        }
    } else {
        Vec::new()
    };
    let phase = match controller.open(&path, bytes, generation) {
        Ok(model) => OfficeSurfacePhase::Ready(model.clone()),
        Err(error) => OfficeSurfacePhase::Error {
            code: error.code,
            message: error.message,
        },
    };
    (controller, phase)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_system_open_uses_rundll32_instead_of_cmd_start() {
        let path = Path::new(r"C:\Docs\Q1 & Q2 ^ (final) %TEMP%.xlsx");
        let command = build_windows_system_open_command(path);
        assert_eq!(command.get_program(), std::ffi::OsStr::new("rundll32.exe"));
        let args = command.get_args().collect::<Vec<_>>();
        assert_eq!(
            args,
            vec![
                std::ffi::OsStr::new("url.dll,FileProtocolHandler"),
                path.as_os_str(),
            ]
        );
    }

    #[test]
    fn unix_system_open_builds_xdg_open_and_gio_commands() {
        let path = Path::new("/docs/Q1 & Q2.docx");
        let xdg = build_unix_system_open_command("xdg-open", &[], path);
        assert_eq!(xdg.get_program(), std::ffi::OsStr::new("xdg-open"));
        assert_eq!(xdg.get_args().collect::<Vec<_>>(), vec![path.as_os_str()]);

        let gio = build_unix_system_open_command("gio", &["open"], path);
        assert_eq!(gio.get_program(), std::ffi::OsStr::new("gio"));
        assert_eq!(
            gio.get_args().collect::<Vec<_>>(),
            vec![std::ffi::OsStr::new("open"), path.as_os_str()]
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "invoked as an isolated subprocess by office_surface AppImage tests"]
    fn office_appimage_sanitization_test_helper() {
        use std::collections::BTreeMap;
        use std::ffi::OsStr;
        use std::os::unix::fs::PermissionsExt as _;

        if std::env::var_os("VIBEX_OFFICE_APPIMAGE_TEST").is_none() {
            return;
        }

        let target = Path::new("/docs/report & notes.docx");
        for (label, command) in [
            (
                "xdg-open",
                build_unix_system_open_command("xdg-open", &[], target),
            ),
            (
                "gio open",
                build_unix_system_open_command("gio", &["open"], target),
            ),
        ] {
            let envs = command.get_envs().collect::<BTreeMap<_, _>>();
            assert_eq!(
                envs.get(OsStr::new("APPDIR")),
                Some(&None),
                "{label}: APPDIR must be removed"
            );
            assert_eq!(
                envs.get(OsStr::new("APPIMAGE")),
                Some(&None),
                "{label}: APPIMAGE must be removed"
            );
            assert_eq!(
                envs.get(OsStr::new("LD_LIBRARY_PATH")),
                Some(&Some(OsStr::new("/usr/lib"))),
                "{label}: mount-local LD_LIBRARY_PATH entry must be stripped"
            );
            assert_eq!(
                envs.get(OsStr::new("QT_PLUGIN_PATH")),
                Some(&None),
                "{label}: mount-local QT_PLUGIN_PATH must be removed"
            );
            assert_eq!(
                envs.get(OsStr::new("XDG_DATA_DIRS")),
                Some(&Some(OsStr::new("/usr/share"))),
                "{label}: mount-local XDG_DATA_DIRS entry must be stripped"
            );
        }

        // Verify live fallback from missing xdg-open to sanitized gio open with null stdio.
        let out_path = PathBuf::from(
            std::env::var_os("VIBEX_OFFICE_GIO_OUT").expect("VIBEX_OFFICE_GIO_OUT env"),
        );
        let bin_dir = PathBuf::from(
            std::env::var_os("VIBEX_OFFICE_FAKE_BIN").expect("VIBEX_OFFICE_FAKE_BIN env"),
        );
        let gio_script = bin_dir.join("gio");
        fs::write(
            &gio_script,
            "#!/bin/sh\n\
             ORIG_PATH=\"$PATH\"\n\
             PATH=/usr/bin:/bin\n\
             printf '%s|%s|%s|%s|%s|%s|%s|%s|%s' \
               \"$1\" \"$2\" \
               \"${APPDIR:-UNSET}\" \
               \"${LD_LIBRARY_PATH:-UNSET}\" \
               \"${QT_PLUGIN_PATH:-UNSET}\" \
               \"$ORIG_PATH\" \
               \"$(readlink /proc/$$/fd/0)\" \
               \"$(readlink /proc/$$/fd/1)\" \
               \"$(readlink /proc/$$/fd/2)\" \
               > \"$VIBEX_OFFICE_GIO_OUT\"\n",
        )
        .expect("write fake gio script");
        fs::set_permissions(&gio_script, fs::Permissions::from_mode(0o755))
            .expect("chmod fake gio script");

        let mut child =
            spawn_system_open(target).expect("spawn_system_open should fall back to gio");
        assert!(
            child.wait().expect("wait fake gio").success(),
            "fake gio script should exit 0"
        );
        let observed = fs::read_to_string(&out_path).expect("read fake gio output");
        let expected = format!(
            "open|{}|UNSET|/usr/lib|UNSET|{}|/dev/null|/dev/null|/dev/null",
            target.display(),
            bin_dir.display()
        );
        assert_eq!(observed, expected);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_system_open_sanitizes_appimage_env_falls_back_to_gio_and_nulls_stdio() {
        let dir = tempfile::tempdir().expect("tempdir");
        let bin_dir = dir.path().join("bin");
        fs::create_dir_all(&bin_dir).expect("create fake bin dir");
        let out_path = dir.path().join("gio-out.txt");
        let appimage_path = format!("/opt/vibex-test-mount/usr/bin:{}", bin_dir.display());

        let output = Command::new(std::env::current_exe().expect("current_exe"))
            .args([
                "--exact",
                "office_surface::tests::office_appimage_sanitization_test_helper",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("VIBEX_OFFICE_APPIMAGE_TEST", "1")
            .env("VIBEX_OFFICE_FAKE_BIN", &bin_dir)
            .env("VIBEX_OFFICE_GIO_OUT", &out_path)
            .env("PATH", &appimage_path)
            .env("APPDIR", "/opt/vibex-test-mount")
            .env("APPIMAGE", "/opt/vibex-test.AppImage")
            .env("LD_LIBRARY_PATH", "/opt/vibex-test-mount/usr/lib:/usr/lib")
            .env("QT_PLUGIN_PATH", "/opt/vibex-test-mount/usr/plugins")
            .env(
                "XDG_DATA_DIRS",
                "/opt/vibex-test-mount/usr/share:/usr/share",
            )
            .output()
            .expect("run office_surface AppImage helper");
        assert!(
            output.status.success(),
            "office_surface AppImage helper failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn office_source_reader_bounds_oversized_files_allows_regular_symlinks_and_rejects_dirs_and_fifos()
     {
        let dir = tempfile::tempdir().expect("tempdir");

        // Regular file within bound reads cleanly; smaller custom limit returns ExceedsLimit.
        let regular = dir.path().join("notes.docx");
        fs::write(&regular, b"regular-office-bytes").expect("write regular");
        assert_eq!(
            read_office_source_bounded(&regular, OFFICE_MAX_DECODED_BYTES).expect("read regular"),
            OfficeSourceRead::Bytes(b"regular-office-bytes".to_vec())
        );
        assert_eq!(
            read_office_source_bounded(&regular, 8).expect("small limit"),
            OfficeSourceRead::ExceedsLimit
        );

        // Oversized (> OFFICE_MAX_DECODED_BYTES) regular file stops without slurping
        // and preserves OfficeDocumentController::open's exact size error contract.
        let huge = dir.path().join("huge.xlsx");
        let huge_file = fs::File::create(&huge).expect("create huge");
        huge_file
            .set_len((OFFICE_MAX_DECODED_BYTES as u64) + 4096)
            .expect("set_len huge");
        assert_eq!(
            read_office_source_bounded(&huge, OFFICE_MAX_DECODED_BYTES).expect("bounded huge"),
            OfficeSourceRead::ExceedsLimit
        );
        let (_, huge_phase) = load_office_document(huge, 1);
        match huge_phase {
            OfficeSurfacePhase::Error { code, .. } => {
                assert_eq!(code, "office_source_size_invalid");
            }
            other => panic!("expected office_source_size_invalid, got {other:?}"),
        }

        // Directory disguised with a supported extension is rejected as office_source_read_failed.
        let dir_doc = dir.path().join("folder.docx");
        fs::create_dir(&dir_doc).expect("mkdir");
        assert!(read_office_source_bounded(&dir_doc, OFFICE_MAX_DECODED_BYTES).is_err());
        let (_, dir_phase) = load_office_document(dir_doc, 1);
        match dir_phase {
            OfficeSurfacePhase::Error { code, .. } => {
                assert_eq!(code, "office_source_read_failed");
            }
            other => panic!("expected office_source_read_failed for directory, got {other:?}"),
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            // Symlink to a regular Office file MUST continue to be readable.
            let link_doc = dir.path().join("linked.docx");
            symlink(&regular, &link_doc).expect("symlink regular");
            assert_eq!(
                read_office_source_bounded(&link_doc, OFFICE_MAX_DECODED_BYTES)
                    .expect("read symlink to regular"),
                OfficeSourceRead::Bytes(b"regular-office-bytes".to_vec())
            );
            // Passing the symlink through load_office_document must reach controller.open
            // (failing archive parsing rather than office_source_read_failed).
            let (_, link_phase) = load_office_document(link_doc, 1);
            match link_phase {
                OfficeSurfacePhase::Error { code, .. } => {
                    assert_ne!(
                        code, "office_source_read_failed",
                        "symlink to regular file must be opened"
                    );
                }
                other => panic!("unexpected phase for non-zip docx symlink: {other:?}"),
            }

            // FIFO (and symlink to FIFO) must be rejected immediately without hanging.
            let fifo_doc = dir.path().join("pipe.xlsx");
            let status = Command::new("mkfifo")
                .arg(&fifo_doc)
                .status()
                .expect("run mkfifo");
            assert!(status.success(), "mkfifo should succeed");
            assert!(read_office_source_bounded(&fifo_doc, OFFICE_MAX_DECODED_BYTES).is_err());
            let (_, fifo_phase) = load_office_document(fifo_doc.clone(), 1);
            match fifo_phase {
                OfficeSurfacePhase::Error { code, .. } => {
                    assert_eq!(code, "office_source_read_failed");
                }
                other => panic!("expected office_source_read_failed for FIFO, got {other:?}"),
            }

            let fifo_link = dir.path().join("pipe-link.pptx");
            symlink(&fifo_doc, &fifo_link).expect("symlink fifo");
            let (_, fifo_link_phase) = load_office_document(fifo_link, 1);
            match fifo_link_phase {
                OfficeSurfacePhase::Error { code, .. } => {
                    assert_eq!(code, "office_source_read_failed");
                }
                other => {
                    panic!("expected office_source_read_failed for FIFO symlink, got {other:?}")
                }
            }
        }
    }
}
