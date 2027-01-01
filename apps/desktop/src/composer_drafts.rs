//! Saved Composer prompt drafts (`草稿`).
//!
//! Drafts are temporary unsent prompt snapshots stored in `DesktopUiStateV1`
//! (`composer.prompt_drafts`). Restoring a draft puts editable text, inline
//! reference tokens, attachments, and compatible command metadata back into
//! the Composer — never submitting automatically and never carrying a send
//! schedule. Selecting a draft while the Composer holds unsent content performs
//! an atomic swap so neither prompt is lost.

use std::collections::BTreeSet;
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{
    App, FocusHandle, Focusable, InteractiveElement as _, KeyDownEvent, MouseButton, ScrollHandle,
    SharedString, StatefulInteractiveElement as _, Window,
};
use gpui_component::popover::Popover;
use sha2::{Digest, Sha256};
use vibex_desktop_model::{
    COMPOSER_DRAFT_BLOB_URI_PREFIX, ComposerDraftScope, ComposerPromptDraftEntry,
    ComposerQueueCommand, PersistedInlineToken, draft_blob_file_name_is_valid,
    prompt_draft_blob_name, push_prompt_draft, remove_prompt_drafts_for_session,
    restore_removed_prompt_drafts, swap_prompt_draft,
};

use super::*;
use crate::undo_toast::{self, UNDO_TOAST_DURATION};

const DRAFT_ICON: &str = "icons/vibex/archive.svg";
const UNDO_ICON: &str = "icons/vibex/rotate-ccw.svg";
const TRASH_ICON: &str = "icons/vibex/trash-2.svg";
const ATTACHMENT_ICON: &str = "icons/vibex/paperclip.svg";

pub(super) const DRAFT_ATTACHMENTS_DIR: &str = "draft-attachments";
const DRAFT_POPOVER_MIN_REM: f32 = 18.0;
const DRAFT_POPOVER_MAX_REM: f32 = 26.0;
const DRAFT_ROW_HEIGHT_PX: f32 = 32.0;
const DRAFT_LIST_VISIBLE_ROWS: f32 = 8.5;
const DRAFT_MAX_MANAGED_BLOB_BYTES: usize = 20 * 1024 * 1024;

struct PromptDraftUndoToastFamily;

/// Which Composer surface owns a Drafts trigger and popover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum PromptDraftTarget {
    NewSession,
    Session(VibexSessionId),
}

struct ComposerDraftWriteState {
    content: InputContent,
    attachments: Vec<InlineComposerAttachment>,
    attachment_serial: u64,
    command_entry: Option<AgentCommandEntry>,
}

impl PromptDraftTarget {
    fn popover_id(&self) -> String {
        match self {
            Self::NewSession => "new-session-drafts".to_string(),
            Self::Session(id) => format!("composer-drafts-{}", id.as_str()),
        }
    }
}

/// Active tab filter inside the Drafts popover.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum PromptDraftFilter {
    #[default]
    CurrentScope,
    All,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PromptDraftUndoKind {
    Removed,
    Cleared,
}

/// Reversible 6-second undo buffer for deleted or cleared drafts.
pub(super) struct PromptDraftUndoState {
    pub(super) authority_id: String,
    pub(super) kind: PromptDraftUndoKind,
    pub(super) entries: Vec<ComposerPromptDraftEntry>,
    pub(super) _expiry_task: Option<Task<()>>,
}

/// Active empty-composer hover/focus preview driven by the Drafts popover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PromptDraftPreview {
    pub(super) target: PromptDraftTarget,
    pub(super) text: String,
}

/// Retained Drafts popover state owned by the workbench while the panel is open.
pub(super) struct PromptDraftPopover {
    target: PromptDraftTarget,
    view: Entity<PromptDraftPopoverView>,
}

impl PromptDraftPopover {
    fn new(
        target: PromptDraftTarget,
        snapshot: PromptDraftPopoverSnapshot,
        callbacks: PromptDraftPopoverCallbacks,
        cx: &mut App,
    ) -> Self {
        let view = cx.new(|cx| PromptDraftPopoverView::new(snapshot, callbacks, cx));
        Self { target, view }
    }

    pub(super) fn target(&self) -> &PromptDraftTarget {
        &self.target
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PromptDraftRowSnapshot {
    id: String,
    preview: String,
    full_preview: String,
    has_text: bool,
    attachment_count: usize,
    source_label: Option<String>,
    is_foreign_scope: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct PromptDraftPopoverSnapshot {
    is_new_session: bool,
    composer_has_content: bool,
    controls_disabled: bool,
    disabled_reason: Option<SharedString>,
    shortcut_display: String,
    current_scope_count: usize,
    all_visible_count: usize,
    other_scopes_count: usize,
    filter: PromptDraftFilter,
    rows: Vec<PromptDraftRowSnapshot>,
    undo_kind: Option<PromptDraftUndoKind>,
    max_width_px: Option<f32>,
}

type PromptDraftActionCallback = Rc<dyn Fn(&mut Window, &mut App)>;
type PromptDraftIdCallback = Rc<dyn Fn(String, &mut Window, &mut App)>;
type PromptDraftFilterCallback = Rc<dyn Fn(PromptDraftFilter, &mut Window, &mut App)>;
type PromptDraftPreviewCallback = Rc<dyn Fn(Option<String>, &mut Window, &mut App)>;

#[derive(Clone)]
struct PromptDraftPopoverCallbacks {
    on_save_current: PromptDraftActionCallback,
    on_restore: PromptDraftIdCallback,
    on_remove: PromptDraftIdCallback,
    on_clear_visible: PromptDraftFilterCallback,
    on_undo: PromptDraftActionCallback,
    on_filter_change: PromptDraftFilterCallback,
    on_preview: PromptDraftPreviewCallback,
    on_dismiss: PromptDraftActionCallback,
}

struct PromptDraftPopoverView {
    focus_handle: FocusHandle,
    scroll_handle: ScrollHandle,
    snapshot: PromptDraftPopoverSnapshot,
    callbacks: PromptDraftPopoverCallbacks,
    /// Selected row index within `snapshot.rows` (for keyboard navigation & hover highlight).
    selected_row: Option<usize>,
    hovered_row: Option<usize>,
}

impl PromptDraftPopoverView {
    fn new(
        snapshot: PromptDraftPopoverSnapshot,
        callbacks: PromptDraftPopoverCallbacks,
        cx: &mut Context<Self>,
    ) -> Self {
        let selected_row = (!snapshot.rows.is_empty()).then_some(0);
        Self {
            focus_handle: cx.focus_handle(),
            scroll_handle: ScrollHandle::new(),
            snapshot,
            callbacks,
            selected_row,
            hovered_row: None,
        }
    }

    fn apply_snapshot(
        &mut self,
        snapshot: PromptDraftPopoverSnapshot,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let count = snapshot.rows.len();
        self.snapshot = snapshot;
        self.selected_row = if count == 0 {
            None
        } else {
            Some(self.selected_row.unwrap_or(0).min(count - 1))
        };
        if let Some(hovered) = self.hovered_row
            && hovered >= count
        {
            self.hovered_row = None;
        }
        cx.notify();
        self.active_preview_text()
    }

    fn focus_initial(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        self.emit_active_preview(window, cx);
    }

    fn active_row_index(&self) -> Option<usize> {
        self.hovered_row.or(self.selected_row)
    }

    fn active_preview_text(&self) -> Option<String> {
        if self.snapshot.composer_has_content {
            return None;
        }
        self.active_row_index()
            .and_then(|idx| self.snapshot.rows.get(idx))
            .map(|row| row.full_preview.clone())
            .filter(|text| !text.trim().is_empty())
    }

    fn emit_active_preview(&self, window: &mut Window, cx: &mut App) {
        (self.callbacks.on_preview)(self.active_preview_text(), window, cx);
    }

    fn move_selection(&mut self, next: usize, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.snapshot.rows.len();
        if count == 0 {
            return;
        }
        let clamped = next.min(count - 1);
        self.selected_row = Some(clamped);
        self.hovered_row = None;
        self.scroll_handle.scroll_to_item(clamped);
        self.emit_active_preview(window, cx);
        cx.notify();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        match key {
            "escape" => {
                cx.stop_propagation();
                (self.callbacks.on_preview)(None, window, cx);
                (self.callbacks.on_dismiss)(window, cx);
            }
            "down" => {
                cx.stop_propagation();
                let next = self.selected_row.map_or(0, |index| index.saturating_add(1));
                self.move_selection(next, window, cx);
            }
            "up" => {
                cx.stop_propagation();
                let count = self.snapshot.rows.len();
                if count > 0 {
                    let next = self
                        .selected_row
                        .map_or(count - 1, |index| index.saturating_sub(1));
                    self.move_selection(next, window, cx);
                }
            }
            "home" => {
                cx.stop_propagation();
                self.move_selection(0, window, cx);
            }
            "end" => {
                cx.stop_propagation();
                if !self.snapshot.rows.is_empty() {
                    self.move_selection(self.snapshot.rows.len() - 1, window, cx);
                }
            }
            "enter" | "space" => {
                if self.snapshot.controls_disabled {
                    return;
                }
                cx.stop_propagation();
                if let Some(row) = self
                    .active_row_index()
                    .and_then(|idx| self.snapshot.rows.get(idx))
                {
                    let id = row.id.clone();
                    (self.callbacks.on_restore)(id, window, cx);
                } else if self.snapshot.composer_has_content {
                    (self.callbacks.on_save_current)(window, cx);
                }
            }
            "delete" | "backspace" => {
                if let Some(row) = self
                    .active_row_index()
                    .and_then(|idx| self.snapshot.rows.get(idx))
                {
                    cx.stop_propagation();
                    let id = row.id.clone();
                    (self.callbacks.on_remove)(id, window, cx);
                }
            }
            _ => {}
        }
    }
}

impl Focusable for PromptDraftPopoverView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for PromptDraftPopoverView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rem = f32::from(window.rem_size());
        let max_width = (DRAFT_POPOVER_MAX_REM * rem).min(
            self.snapshot
                .max_width_px
                .unwrap_or(DRAFT_POPOVER_MAX_REM * rem)
                .max(DRAFT_POPOVER_MIN_REM * rem),
        );
        let min_width = (DRAFT_POPOVER_MIN_REM * rem).min(max_width);
        let show_scope_tabs = self.snapshot.other_scopes_count > 0;
        let current_tab_label = if self.snapshot.is_new_session {
            format!(
                "{} ({})",
                locale::text("New session", "新建会话", "新增工作階段"),
                self.snapshot.current_scope_count
            )
        } else {
            format!(
                "{} ({})",
                locale::text("Current session", "当前会话", "目前工作階段"),
                self.snapshot.current_scope_count
            )
        };
        let all_tab_label = format!(
            "{} ({})",
            locale::text("All", "全部", "全部"),
            self.snapshot.all_visible_count
        );
        let disabled = self.snapshot.controls_disabled;
        let active_index = self.active_row_index();
        let show_clear = self.snapshot.undo_kind.is_none() && self.snapshot.rows.len() >= 2;
        let show_footer = self.snapshot.undo_kind.is_some() || show_clear;

        let on_filter_change = self.callbacks.on_filter_change.clone();
        let on_save_current = self.callbacks.on_save_current.clone();
        let on_undo = self.callbacks.on_undo.clone();
        let on_clear = self.callbacks.on_clear_visible.clone();
        let active_filter = self.snapshot.filter;

        v_flex()
            .id("composer-prompt-drafts-panel")
            .debug_selector(|| "composer-prompt-drafts-panel".into())
            .track_focus(&self.focus_handle)
            .min_w(px(min_width))
            .max_w(px(max_width))
            .gap_1p5()
            .on_key_down(cx.listener(Self::on_key_down))
            .when(show_scope_tabs, |this| {
                this.child(
                    TabBar::new("composer-prompt-drafts-scope-tabs")
                        .segmented()
                        .small()
                        .selected_index(usize::from(self.snapshot.filter == PromptDraftFilter::All))
                        .child(
                            Tab::new()
                                .debug_selector(|| "prompt-drafts-tab-current".into())
                                .child(current_tab_label),
                        )
                        .child(
                            Tab::new()
                                .debug_selector(|| "prompt-drafts-tab-all".into())
                                .child(all_tab_label),
                        )
                        .on_click(move |ix: &usize, window, cx| {
                            let next = if *ix == 1 {
                                PromptDraftFilter::All
                            } else {
                                PromptDraftFilter::CurrentScope
                            };
                            on_filter_change(next, window, cx);
                        }),
                )
            })
            .when_some(self.snapshot.disabled_reason.clone(), |this, reason| {
                this.child(
                    div()
                        .px_2()
                        .py_1()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(reason),
                )
            })
            .when(self.snapshot.composer_has_content, |this| {
                let save_label = locale::text("Save as draft", "保存为草稿", "儲存為草稿");
                let shortcut = self.snapshot.shortcut_display.clone();
                this.child(
                    h_flex()
                        .id("composer-prompt-drafts-save-current")
                        .debug_selector(|| "composer-prompt-drafts-save-current".into())
                        .w_full()
                        .h(px(DRAFT_ROW_HEIGHT_PX))
                        .px_2()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .rounded(cx.theme().radius)
                        .text_sm()
                        .font_medium()
                        .text_color(if disabled {
                            cx.theme().muted_foreground
                        } else {
                            cx.theme().primary
                        })
                        .when(!disabled, |row| {
                            row.hover(|style| style.bg(cx.theme().secondary))
                                .on_click(move |_, window, cx| on_save_current(window, cx))
                        })
                        .child(
                            h_flex()
                                .min_w_0()
                                .items_center()
                                .gap_2()
                                .child(Icon::default().path(DRAFT_ICON).size(px(14.0)).text_color(
                                    if disabled {
                                        cx.theme().muted_foreground
                                    } else {
                                        cx.theme().primary
                                    },
                                ))
                                .child(save_label),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(shortcut),
                        ),
                )
                .when(!self.snapshot.rows.is_empty(), |col| {
                    col.child(
                        div()
                            .px_2()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(locale::text(
                                "Picking a draft puts your current input into drafts",
                                "选择一条草稿取回，当前输入将自动保存为草稿",
                                "選擇一筆草稿取回，目前輸入將自動儲存為草稿",
                            )),
                    )
                })
            })
            .child(if self.snapshot.rows.is_empty() {
                let shortcut = self.snapshot.shortcut_display.clone();
                let empty_hint = match locale::current_locale() {
                    locale::ResolvedLocale::En => {
                        format!("Press {shortcut} to save unfinished input for later")
                    }
                    locale::ResolvedLocale::ZhCn => {
                        format!("按 {shortcut} 将未发送的输入保存为草稿，随时取回继续编辑")
                    }
                    locale::ResolvedLocale::ZhTw => {
                        format!("按 {shortcut} 將未傳送的輸入儲存為草稿，隨時取回繼續編輯")
                    }
                    _ => format!("Press {shortcut} to save unfinished input for later"),
                };
                v_flex()
                    .id("composer-prompt-drafts-empty")
                    .px_2()
                    .py_2()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().popover_foreground)
                            .child(locale::text("No drafts yet", "还没有草稿", "還沒有草稿")),
                    )
                    .when(self.snapshot.undo_kind.is_none(), |col| {
                        col.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(empty_hint),
                        )
                    })
                    .into_any_element()
            } else {
                v_flex()
                    .id("composer-prompt-drafts-list")
                    .w_full()
                    .max_h(px(DRAFT_ROW_HEIGHT_PX * DRAFT_LIST_VISIBLE_ROWS))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll_handle)
                    .children(self.snapshot.rows.iter().enumerate().map(|(index, row)| {
                        let is_active = active_index == Some(index);
                        let row_id = row.id.clone();
                        let restore_id = row.id.clone();
                        let remove_id = row.id.clone();
                        let on_restore = self.callbacks.on_restore.clone();
                        let on_remove = self.callbacks.on_remove.clone();
                        let remove_label = locale::text("Remove", "删除", "刪除");

                        h_flex()
                            .id(format!("composer-prompt-draft-row:{row_id}"))
                            .w_full()
                            .h(px(DRAFT_ROW_HEIGHT_PX))
                            .px_2()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .rounded(cx.theme().radius)
                            .when(is_active, |el| el.bg(cx.theme().secondary))
                            .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                                if *hovered {
                                    this.hovered_row = Some(index);
                                    this.selected_row = Some(index);
                                } else if this.hovered_row == Some(index) {
                                    this.hovered_row = None;
                                }
                                this.emit_active_preview(window, cx);
                                cx.notify();
                            }))
                            .when(!disabled, |el| {
                                el.on_click(move |_, window, cx| {
                                    on_restore(restore_id.clone(), window, cx);
                                })
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_sm()
                                    .text_color(if disabled || !row.has_text {
                                        cx.theme().muted_foreground
                                    } else {
                                        cx.theme().popover_foreground
                                    })
                                    .child(row.preview.clone()),
                            )
                            .child(
                                h_flex()
                                    .flex_none()
                                    .items_center()
                                    .justify_end()
                                    .gap_1p5()
                                    .when(
                                        !is_active
                                            && row.is_foreign_scope
                                            && row.source_label.is_some(),
                                        |trailing| {
                                            trailing.child(
                                                div()
                                                    .max_w(px(88.0))
                                                    .truncate()
                                                    .text_xs()
                                                    .text_color(cx.theme().muted_foreground)
                                                    .child(
                                                        row.source_label
                                                            .clone()
                                                            .unwrap_or_default(),
                                                    ),
                                            )
                                        },
                                    )
                                    .when(!is_active && row.attachment_count > 0, |trailing| {
                                        trailing.child(
                                            h_flex()
                                                .items_center()
                                                .gap_0p5()
                                                .text_xs()
                                                .text_color(cx.theme().muted_foreground)
                                                .child(
                                                    Icon::default()
                                                        .path(ATTACHMENT_ICON)
                                                        .size(px(12.0))
                                                        .text_color(cx.theme().muted_foreground),
                                                )
                                                .child(row.attachment_count.to_string()),
                                        )
                                    })
                                    .when(is_active, |trailing| {
                                        trailing.child(
                                            div()
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation();
                                                })
                                                .child(button_with_aria_label(
                                                    Button::new(format!(
                                                        "remove-prompt-draft:{remove_id}"
                                                    ))
                                                    .xsmall()
                                                    .ghost()
                                                    .compact()
                                                    .size(px(22.0))
                                                    .icon(IconName::Close)
                                                    .tooltip(remove_label)
                                                    .on_click(move |_, window, cx| {
                                                        cx.stop_propagation();
                                                        on_remove(remove_id.clone(), window, cx);
                                                    }),
                                                    remove_label,
                                                )),
                                        )
                                    }),
                            )
                    }))
                    .into_any_element()
            })
            .when(show_footer, |this| {
                this.child(
                    div()
                        .w_full()
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .pt_1()
                        .child(if let Some(undo_kind) = self.snapshot.undo_kind {
                            let label = match undo_kind {
                                PromptDraftUndoKind::Removed => {
                                    locale::text("Undo remove", "撤销删除", "復原刪除")
                                }
                                PromptDraftUndoKind::Cleared => {
                                    locale::text("Undo clear", "撤销清空", "復原清空")
                                }
                            };
                            h_flex()
                                .id("composer-prompt-drafts-undo")
                                .debug_selector(|| "composer-prompt-drafts-undo".into())
                                .w_full()
                                .h(px(DRAFT_ROW_HEIGHT_PX))
                                .px_2()
                                .items_center()
                                .gap_2()
                                .rounded(cx.theme().radius)
                                .text_sm()
                                .text_color(cx.theme().primary)
                                .hover(|style| style.bg(cx.theme().secondary))
                                .on_click(move |_, window, cx| on_undo(window, cx))
                                .child(
                                    Icon::default()
                                        .path(UNDO_ICON)
                                        .size(px(14.0))
                                        .text_color(cx.theme().primary),
                                )
                                .child(label)
                                .into_any_element()
                        } else {
                            let label = locale::text("Clear drafts", "清空草稿", "清空草稿");
                            h_flex()
                                .id("composer-prompt-drafts-clear")
                                .debug_selector(|| "composer-prompt-drafts-clear".into())
                                .w_full()
                                .h(px(DRAFT_ROW_HEIGHT_PX))
                                .px_2()
                                .items_center()
                                .gap_2()
                                .rounded(cx.theme().radius)
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .hover(|style| {
                                    style
                                        .bg(cx.theme().danger.opacity(0.10))
                                        .text_color(cx.theme().danger)
                                })
                                .on_click(move |_, window, cx| on_clear(active_filter, window, cx))
                                .child(
                                    Icon::default()
                                        .path(TRASH_ICON)
                                        .size(px(14.0))
                                        .text_color(cx.theme().muted_foreground),
                                )
                                .child(label)
                                .into_any_element()
                        }),
                )
            })
    }
}

/// Extracts marker-free text, inline token byte offsets, and positioned
/// attachments from a live Composer [`InputContent`] and attachment list.
pub(super) fn build_prompt_draft_payload(
    content: &InputContent,
    inline_attachments: &[InlineComposerAttachment],
) -> (String, Vec<PersistedInlineToken>, Vec<MessageAttachment>) {
    let raw_text = content.text().as_ref();
    let mut positioned = inline_attachments
        .iter()
        .filter_map(|item| {
            item.range_in(raw_text).map(|range| {
                (
                    inline_composer_attachment_padded_range(raw_text, range),
                    item,
                )
            })
        })
        .collect::<Vec<_>>();
    positioned.sort_by_key(|(range, _)| range.start);

    let mut clean_text = String::with_capacity(raw_text.len());
    let mut attachments = Vec::with_capacity(positioned.len());
    let mut segments: Vec<(Range<usize>, usize)> = Vec::with_capacity(positioned.len() + 1);
    let mut cursor = 0usize;

    for (range, item) in positioned {
        if range.start < cursor {
            continue;
        }
        let clean_start = clean_text.len();
        clean_text.push_str(&raw_text[cursor..range.start]);
        if range.start > cursor {
            segments.push((cursor..range.start, clean_start));
        }
        let inline_text_offset =
            u32::try_from(clean_text.encode_utf16().count()).unwrap_or(u32::MAX);
        attachments.push(MessageAttachment {
            label: item.attachment.label.clone(),
            mime_type: item.attachment.mime_type.clone(),
            uri: item.attachment.path.as_ref().map(|path| {
                if path.starts_with(vibex_core::UI_SURFACE_QUOTE_URI_PREFIX)
                    || vibex_core::is_data_uri(path)
                {
                    path.clone()
                } else {
                    format!("file://{path}")
                }
            }),
            inline_text_offset: Some(inline_text_offset),
        });
        let previous = clean_text.chars().next_back();
        let next = raw_text[range.end..].chars().next();
        if previous.is_some_and(|ch| !ch.is_whitespace())
            && next.is_some_and(|ch| !ch.is_whitespace())
        {
            clean_text.push(' ');
        }
        cursor = range.end;
    }
    let tail_clean_start = clean_text.len();
    clean_text.push_str(&raw_text[cursor..]);
    if raw_text.len() > cursor {
        segments.push((cursor..raw_text.len(), tail_clean_start));
    }

    let mut tokens = Vec::new();
    for span in content.tokens() {
        let range = span.range();
        let Some((raw_seg, clean_base)) = segments
            .iter()
            .find(|(seg, _)| range.start >= seg.start && range.end <= seg.end)
        else {
            continue;
        };
        let mapped_start = clean_base + (range.start - raw_seg.start);
        let mapped_end = clean_base + (range.end - raw_seg.start);
        let token = span.token();
        if clean_text.get(mapped_start..mapped_end) == Some(token.text().as_ref()) {
            tokens.push(PersistedInlineToken {
                id: token.id().to_string(),
                start: mapped_start,
                end: mapped_end,
                text: token.text().to_string(),
            });
        }
    }

    (clean_text, tokens, attachments)
}

/// Rebuilds a live Composer [`InputContent`] (preserving atomic inline tokens
/// and inline attachment markers) from a persisted draft payload.
pub(super) fn restore_prompt_draft_content(
    text: &str,
    tokens: &[PersistedInlineToken],
    attachments: &[MessageAttachment],
    mut serial: u64,
) -> (InputContent, Vec<InlineComposerAttachment>, u64) {
    let segments = user_message_inline_segment_refs(text, attachments);
    let mut insertion = String::with_capacity(text.len());
    let mut inline_attachments = Vec::with_capacity(attachments.len());
    let mut text_map: Vec<(Range<usize>, usize)> = Vec::new();
    let mut src_cursor = 0usize;

    for segment in segments {
        match segment {
            UserMessageInlineSegmentRef::Text(slice) => {
                let dst_start = insertion.len();
                insertion.push_str(slice);
                if !slice.is_empty() {
                    text_map.push((src_cursor..src_cursor + slice.len(), dst_start));
                    src_cursor += slice.len();
                }
            }
            UserMessageInlineSegmentRef::Attachment { attachment, .. } => {
                serial = serial.saturating_add(1);
                let marker = inline_composer_attachment_marker(serial);
                let mut composer_attachment =
                    composer_attachment_from_message(attachment, format!("attachment:{serial}"));
                composer_attachment.id = format!("attachment:{serial}");
                insertion.push_str(&inline_composer_attachment_insertion(&marker));
                inline_attachments.push(InlineComposerAttachment {
                    attachment: composer_attachment,
                    marker,
                });
            }
        }
    }

    let mut content = InputContent::new(insertion);
    for token in tokens {
        let Some((src_seg, dst_base)) = text_map
            .iter()
            .find(|(seg, _)| token.start >= seg.start && token.end <= seg.end)
        else {
            continue;
        };
        let dst_start = dst_base + (token.start - src_seg.start);
        let dst_end = dst_base + (token.end - src_seg.start);
        if content.text().get(dst_start..dst_end) != Some(token.text.as_str()) {
            continue;
        }
        let inline_token =
            gpui_component::input::InlineToken::new(token.id.clone(), token.text.clone());
        if let Ok(updated) = content.clone().with_token(dst_start..dst_end, inline_token) {
            content = updated;
        }
    }

    (content, inline_attachments, serial)
}

fn persisted_command_from_entry(entry: &AgentCommandEntry) -> ComposerQueueCommand {
    ComposerQueueCommand {
        command_id: Some(entry.id.clone()),
        trigger: entry.trigger,
        source_kind: entry.source_kind,
        command_text: entry.insertion_text.clone(),
        command_name: entry.command_name.clone(),
        arguments: None,
        prompt_id: entry.prompt_id.clone(),
    }
}

fn command_entry_from_persisted(command: &ComposerQueueCommand) -> AgentCommandEntry {
    AgentCommandEntry {
        id: command
            .command_id
            .clone()
            .unwrap_or_else(|| command.command_text.clone()),
        trigger: command.trigger,
        source_kind: command.source_kind,
        label: command
            .command_name
            .clone()
            .unwrap_or_else(|| command.command_text.clone()),
        description: None,
        insertion_text: command.command_text.clone(),
        command_name: command.command_name.clone(),
        provider_kind: None,
        prompt_id: command.prompt_id.clone(),
        skill_id: None,
        reference_path: None,
        selection_behavior: vibex_core::AgentCommandSelectionBehavior::Insert,
        execution_behavior: if command.trigger == AgentCommandTrigger::Slash {
            match command.source_kind {
                AgentCommandSourceKind::Provider => AgentCommandExecutionBehavior::ProviderCommand,
                AgentCommandSourceKind::Prompt => {
                    AgentCommandExecutionBehavior::ExpandPromptAndSend
                }
                _ => AgentCommandExecutionBehavior::None,
            }
        } else {
            AgentCommandExecutionBehavior::None
        },
        destructive: false,
        metadata: Vec::new(),
    }
}

/// Formats a draft's full multi-line preview for the empty Composer placeholder.
pub(super) fn format_draft_full_preview(entry: &ComposerPromptDraftEntry) -> String {
    if entry.attachments.is_empty() {
        return entry.text.clone();
    }
    let mut out = String::with_capacity(entry.text.len() + entry.attachments.len() * 16);
    for segment in user_message_inline_segment_refs(&entry.text, &entry.attachments) {
        match segment {
            UserMessageInlineSegmentRef::Text(slice) => out.push_str(slice),
            UserMessageInlineSegmentRef::Attachment { attachment, .. } => {
                if out
                    .chars()
                    .next_back()
                    .is_some_and(|ch| !ch.is_whitespace())
                {
                    out.push(' ');
                }
                out.push('[');
                out.push_str(attachment.display_label());
                out.push(']');
                out.push(' ');
            }
        }
    }
    out.trim().to_string()
}

/// Formats a compact single-line preview for one row in the Drafts popover.
pub(super) fn format_draft_single_line_preview(entry: &ComposerPromptDraftEntry) -> (String, bool) {
    let collapsed = entry.text.split_whitespace().collect::<Vec<_>>().join(" ");
    if !collapsed.is_empty() {
        return (collapsed, true);
    }
    let count = entry.attachments.len();
    let fallback = match locale::current_locale() {
        locale::ResolvedLocale::En => {
            if count == 1 {
                "1 attachment".to_string()
            } else {
                format!("{count} attachments")
            }
        }
        locale::ResolvedLocale::ZhCn => format!("{count} 个附件"),
        locale::ResolvedLocale::ZhTw => format!("{count} 個附件"),
        _ => format!("{count} attachments"),
    };
    (fallback, false)
}

fn extension_for_mime(mime: Option<&str>, path_hint: Option<&Path>) -> &'static str {
    if let Some(mime) = mime {
        let lower = mime.trim().to_ascii_lowercase();
        let subtype = lower.split(';').next().unwrap_or("").trim();
        match subtype {
            "image/png" => return "png",
            "image/jpeg" | "image/jpg" => return "jpg",
            "image/webp" => return "webp",
            "image/gif" => return "gif",
            "image/bmp" => return "bmp",
            "image/x-icon" | "image/vnd.microsoft.icon" => return "ico",
            "image/avif" => return "avif",
            "image/tiff" => return "tiff",
            "image/svg+xml" => return "svg",
            _ => {}
        }
    }
    if let Some(ext) = path_hint
        .and_then(|path| path.extension())
        .and_then(|ext| ext.to_str())
    {
        match ext.to_ascii_lowercase().as_str() {
            "png" => return "png",
            "jpg" | "jpeg" => return "jpg",
            "webp" => return "webp",
            "gif" => return "gif",
            "bmp" => return "bmp",
            "ico" => return "ico",
            "avif" => return "avif",
            "tiff" | "tif" => return "tiff",
            "svg" => return "svg",
            _ => {}
        }
    }
    "bin"
}

fn decode_data_uri_bytes(uri: &str) -> Option<(String, Vec<u8>)> {
    let rest = uri.strip_prefix("data:")?;
    let (header, payload) = rest.split_once(',')?;
    if !header.to_ascii_lowercase().ends_with(";base64") {
        return None;
    }
    let mime = header
        .split(';')
        .next()
        .unwrap_or("application/octet-stream")
        .trim()
        .to_string();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(payload.trim())
        .ok()?;
    if bytes.is_empty() || bytes.len() > DRAFT_MAX_MANAGED_BLOB_BYTES {
        return None;
    }
    Some((mime, bytes))
}

fn write_managed_draft_blob(home_dir: &Path, bytes: &[u8], ext: &str) -> Option<String> {
    if bytes.is_empty() || bytes.len() > DRAFT_MAX_MANAGED_BLOB_BYTES {
        return None;
    }
    let digest = format!("{:x}", Sha256::digest(bytes));
    let file_name = format!("{digest}.{ext}");
    if !draft_blob_file_name_is_valid(&file_name) {
        return None;
    }
    let dir = home_dir.join(DRAFT_ATTACHMENTS_DIR);
    fs::create_dir_all(&dir).ok()?;
    let target = dir.join(&file_name);
    if target.is_file() {
        return Some(file_name);
    }
    let temp = dir.join(format!(".tmp-{file_name}-{}", RequestId::new()));
    if fs::write(&temp, bytes).is_err() {
        let _ = fs::remove_file(&temp);
        return None;
    }
    if fs::rename(&temp, &target).is_err() {
        let _ = fs::remove_file(&temp);
        return target.is_file().then_some(file_name);
    }
    Some(file_name)
}

fn path_is_ephemeral_clipboard_file(path: &Path, home_dir: &Path) -> bool {
    let temp_dir = std::env::temp_dir();
    if path.starts_with(&temp_dir) {
        return true;
    }
    let clipboard_dir = home_dir.join("clipboard");
    let clipboard_images_dir = home_dir.join("clipboard-images");
    path.starts_with(clipboard_dir) || path.starts_with(clipboard_images_dir)
}

/// Converts inline `data:` image URIs and ephemeral clipboard image files into
/// content-addressed managed blob references under `<home>/draft-attachments/`.
pub(super) fn persist_draft_attachments(
    mut attachments: Vec<MessageAttachment>,
    home_dir: Option<&Path>,
) -> Vec<MessageAttachment> {
    let Some(home_dir) = home_dir else {
        return attachments;
    };
    for attachment in &mut attachments {
        let Some(uri) = attachment.uri.as_deref() else {
            continue;
        };
        if prompt_draft_blob_name(Some(uri)).is_some() {
            continue;
        }
        if vibex_core::is_data_uri(uri) {
            if let Some((mime, bytes)) = decode_data_uri_bytes(uri) {
                let ext = extension_for_mime(Some(&mime), None);
                if let Some(blob_name) = write_managed_draft_blob(home_dir, &bytes, ext) {
                    attachment.uri = Some(format!("{COMPOSER_DRAFT_BLOB_URI_PREFIX}{blob_name}"));
                    if attachment.mime_type.is_none() {
                        attachment.mime_type = Some(mime);
                    }
                }
            }
            continue;
        }
        if let Some(local_path) = attachment_local_path(uri) {
            let path = PathBuf::from(&local_path);
            let is_image = attachment
                .mime_type
                .as_deref()
                .is_some_and(|mime| mime.to_ascii_lowercase().starts_with("image/"));
            if is_image
                && path_is_ephemeral_clipboard_file(&path, home_dir)
                && let Ok(bytes) = fs::read(&path)
                && bytes.len() <= DRAFT_MAX_MANAGED_BLOB_BYTES
            {
                let ext = extension_for_mime(attachment.mime_type.as_deref(), Some(&path));
                if let Some(blob_name) = write_managed_draft_blob(home_dir, &bytes, ext) {
                    attachment.uri = Some(format!("{COMPOSER_DRAFT_BLOB_URI_PREFIX}{blob_name}"));
                }
            }
        }
    }
    attachments
}

/// Resolves managed `vibex-draft-blob:` URIs back into `file://` paths for the
/// live Composer. Missing managed blobs are omitted and counted in the return
/// tuple so the caller can notify the user without aborting text restoration.
pub(super) fn resolve_draft_attachments_for_restore(
    attachments: &[MessageAttachment],
    home_dir: Option<&Path>,
) -> (Vec<MessageAttachment>, usize) {
    let mut resolved = Vec::with_capacity(attachments.len());
    let mut missing = 0usize;
    for attachment in attachments {
        if let Some(blob_name) = prompt_draft_blob_name(attachment.uri.as_deref()) {
            let Some(home_dir) = home_dir else {
                missing += 1;
                continue;
            };
            let path = home_dir.join(DRAFT_ATTACHMENTS_DIR).join(blob_name);
            if !path.is_file() {
                missing += 1;
                continue;
            }
            let mut copy = attachment.clone();
            copy.uri = Some(format!("file://{}", path.to_string_lossy()));
            resolved.push(copy);
        } else {
            resolved.push(attachment.clone());
        }
    }
    (resolved, missing)
}

/// Deletes any managed blob file under `<home>/draft-attachments/` that is no
/// longer referenced by any saved draft, undo buffer, live composer, or queue.
pub(super) fn gc_unreferenced_draft_blobs(home_dir: &Path, referenced: &BTreeSet<String>) {
    let dir = home_dir.join(DRAFT_ATTACHMENTS_DIR);
    let Ok(entries) = fs::read_dir(&dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if draft_blob_file_name_is_valid(name) && !referenced.contains(name) {
            let _ = fs::remove_file(&path);
        }
    }
}

fn managed_blob_name_from_local_path(path: &str, home_dir: &Path) -> Option<String> {
    let blob_dir = home_dir.join(DRAFT_ATTACHMENTS_DIR);
    let candidate = Path::new(path);
    if candidate.parent() != Some(blob_dir.as_path()) {
        return None;
    }
    let name = candidate.file_name()?.to_str()?;
    draft_blob_file_name_is_valid(name).then(|| name.to_string())
}

impl VibexWorkbench {
    pub(super) fn prompt_draft_authority_id(&self) -> String {
        self.ui_state.sidebar.active_authority().to_string()
    }

    fn prompt_draft_scope_for_target(&self, target: &PromptDraftTarget) -> ComposerDraftScope {
        match target {
            PromptDraftTarget::NewSession => ComposerDraftScope::NewSession {
                project_id: self
                    .new_session_workspace
                    .project_id
                    .as_ref()
                    .map(|id| id.as_str().to_string()),
            },
            PromptDraftTarget::Session(session_id) => ComposerDraftScope::Session {
                session_id: session_id.as_str().to_string(),
            },
        }
    }

    fn prompt_draft_source_label(&self, target: &PromptDraftTarget) -> Option<String> {
        let locale = self.resolved_locale();
        match target {
            PromptDraftTarget::NewSession => self
                .new_session_workspace
                .project_id
                .as_ref()
                .and_then(|project_id| {
                    self.workspaces
                        .iter()
                        .find(|(project, _)| &project.id == project_id)
                        .map(|(project, _)| project_display_name(locale, project))
                })
                .or_else(|| {
                    Some(
                        locale::text_for(locale, "New session", "新建会话", "新增工作階段")
                            .to_string(),
                    )
                }),
            PromptDraftTarget::Session(session_id) => {
                self.registered_session(session_id.as_str()).map(|session| {
                    let display = self.display_session_title(session);
                    let trimmed = display.trim();
                    if !trimmed.is_empty() {
                        trimmed.to_string()
                    } else {
                        self.workspaces
                            .iter()
                            .find(|(project, _)| project.id == session.project_id)
                            .map_or_else(
                                || project_name_from_root(locale, &session.workspace_root),
                                |(project, _)| project_display_name(locale, project),
                            )
                    }
                })
            }
        }
    }

    fn is_draft_entry_visible_in_all_tab(&self, entry: &ComposerPromptDraftEntry) -> bool {
        match &entry.scope {
            ComposerDraftScope::NewSession { .. } => true,
            ComposerDraftScope::Session { session_id } => {
                if self
                    .optimistically_archived_session_ids
                    .contains(session_id)
                    || self.optimistically_removed_session_ids.contains(session_id)
                {
                    return false;
                }
                if !self.sessions_loaded {
                    return true;
                }
                self.registered_session(session_id).is_some_and(|session| {
                    session.archived_at_ms.is_none() && session.deleted_at_ms.is_none()
                })
            }
        }
    }

    /// Count of saved drafts owned by `target`'s exact scope on the active authority.
    pub(super) fn prompt_draft_count_for_target(&self, target: &PromptDraftTarget) -> usize {
        let authority = self.prompt_draft_authority_id();
        let scope = self.prompt_draft_scope_for_target(target);
        self.ui_state
            .composer
            .prompt_drafts
            .iter()
            .filter(|entry| entry.authority_id == authority && entry.scope.matches_target(&scope))
            .count()
    }

    fn prompt_drafts_for_target<'a>(
        &'a self,
        target: &PromptDraftTarget,
        filter: PromptDraftFilter,
    ) -> Vec<&'a ComposerPromptDraftEntry> {
        let authority = self.prompt_draft_authority_id();
        let scope = self.prompt_draft_scope_for_target(target);
        self.ui_state
            .composer
            .prompt_drafts
            .iter()
            .filter(|entry| {
                if entry.authority_id != authority {
                    return false;
                }
                match filter {
                    PromptDraftFilter::CurrentScope => entry.scope.matches_target(&scope),
                    PromptDraftFilter::All => {
                        entry.scope.matches_target(&scope)
                            || self.is_draft_entry_visible_in_all_tab(entry)
                    }
                }
            })
            .collect()
    }

    fn composer_has_draftable_content(&mut self, target: &PromptDraftTarget, cx: &App) -> bool {
        match target {
            PromptDraftTarget::NewSession => self.new_session_draft_has_content(cx),
            PromptDraftTarget::Session(session_id) => {
                self.with_session_view_for_render(Some(session_id), |this| {
                    let text = this
                        .composer_input
                        .as_ref()
                        .map(|input| input.read(cx).value().to_string())
                        .unwrap_or_default();
                    let (clean, attachments) =
                        composer_submission_payload(&text, &this.composer_attachments);
                    !clean.trim().is_empty() || !attachments.is_empty()
                })
            }
        }
    }

    fn target_editing_queued_message(&mut self, target: &PromptDraftTarget) -> bool {
        match target {
            PromptDraftTarget::NewSession => false,
            PromptDraftTarget::Session(session_id) => self
                .with_session_view_for_render(Some(session_id), |this| {
                    this.composer_queue_edit_in_composer.is_some()
                }),
        }
    }

    fn draft_shortcut_display(&self, cx: &App) -> String {
        let raw = effective_shortcut(
            &self.ui_state.keyboard.shortcuts,
            "save_or_open_composer_draft",
        )
        .unwrap_or("cmd-shift-s");
        format_palette_shortcut(raw, cx)
    }

    fn referenced_draft_blob_names(&self) -> BTreeSet<String> {
        let mut names = BTreeSet::new();
        let home_dir = self.plugin_local_home_dir();
        let mut record_uri = |uri: Option<&str>| {
            if let Some(name) = prompt_draft_blob_name(uri) {
                names.insert(name.to_string());
            } else if let Some(home) = home_dir.as_deref()
                && let Some(local) = uri.and_then(attachment_local_path)
                && let Some(name) = managed_blob_name_from_local_path(&local, home)
            {
                names.insert(name);
            }
        };

        for entry in &self.ui_state.composer.prompt_drafts {
            for att in &entry.attachments {
                record_uri(att.uri.as_deref());
            }
        }
        if let Some(undo) = self.prompt_draft_undo.as_ref() {
            for entry in &undo.entries {
                for att in &entry.attachments {
                    record_uri(att.uri.as_deref());
                }
            }
        }
        for queued in &self.composer_queue {
            for att in &queued.attachments {
                record_uri(att.uri.as_deref());
            }
        }
        if let Some(home) = home_dir.as_deref() {
            let mut record_inline = |attachments: &[InlineComposerAttachment]| {
                for item in attachments {
                    if let Some(path) = item.attachment.path.as_deref()
                        && let Some(name) = managed_blob_name_from_local_path(path, home)
                    {
                        names.insert(name);
                    }
                }
            };
            record_inline(&self.composer_attachments);
            record_inline(&self.new_session_attachments);
            for draft in self.composer_drafts.drafts.values() {
                record_inline(&draft.attachments);
            }
            for view in self.session_views.values() {
                record_inline(&view.composer_attachments);
            }
        }
        names
    }

    fn gc_prompt_draft_blobs(&self) {
        let Some(home) = self.plugin_local_home_dir() else {
            return;
        };
        let referenced = self.referenced_draft_blob_names();
        gc_unreferenced_draft_blobs(&home, &referenced);
    }

    fn capture_composer_draft_entry(
        &mut self,
        target: &PromptDraftTarget,
        cx: &App,
    ) -> Option<ComposerPromptDraftEntry> {
        let authority_id = self.prompt_draft_authority_id();
        let scope = self.prompt_draft_scope_for_target(target);
        let source_label = self.prompt_draft_source_label(target);
        let home_dir = self.plugin_local_home_dir();

        let (content, inline_attachments, command_entry) = match target {
            PromptDraftTarget::NewSession => (
                self.new_session_input.read(cx).content(),
                self.new_session_attachments.clone(),
                self.new_session_command_entry.clone(),
            ),
            PromptDraftTarget::Session(session_id) => {
                self.with_session_view_for_render(Some(session_id), |this| {
                    let content = this
                        .composer_input
                        .as_ref()
                        .map(|input| input.read(cx).content())
                        .unwrap_or_else(|| InputContent::new(""));
                    (
                        content,
                        this.composer_attachments.clone(),
                        this.composer_command_entry.clone(),
                    )
                })
            }
        };

        let (text, tokens, raw_attachments) =
            build_prompt_draft_payload(&content, &inline_attachments);
        if text.trim().is_empty() && raw_attachments.is_empty() {
            return None;
        }
        let attachments = persist_draft_attachments(raw_attachments, home_dir.as_deref());
        let command = command_entry
            .as_ref()
            .filter(|entry| command_entry_matches_draft(&text, Some(entry)))
            .map(persisted_command_from_entry);

        Some(ComposerPromptDraftEntry {
            id: format!("draft_{}", RequestId::new()),
            authority_id,
            scope,
            source_label,
            created_at_ms: unix_timestamp_ms(),
            text,
            tokens,
            attachments,
            command,
        })
    }

    fn write_composer_draft_state(
        &mut self,
        target: &PromptDraftTarget,
        draft: ComposerDraftWriteState,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ComposerDraftWriteState {
            content,
            attachments,
            attachment_serial,
            command_entry,
        } = draft;
        match target {
            PromptDraftTarget::NewSession => {
                self.composer_attachment_serial =
                    self.composer_attachment_serial.max(attachment_serial);
                self.new_session_attachments = attachments;
                self.new_session_command_entry = command_entry;
                self.new_session_schedule = None;
                self.reset_new_session_rephrase();
                self.clear_suggestions();
                self.new_session_input.update(cx, |input, cx| {
                    input.set_value(content, window, cx);
                    let end = input.value().len();
                    input.set_selected_range(end..end, cx);
                    if focus {
                        input.focus(window, cx);
                    }
                });
                self.sync_inline_composer_attachments(true, cx);
                self.sync_composer_command_entry(ComposerTarget::NewSession, cx);
            }
            PromptDraftTarget::Session(session_id) => {
                self.with_session_view_for_render(Some(session_id), |this| {
                    let input = this.ensure_composer_input(window, cx);
                    this.composer_attachment_serial =
                        this.composer_attachment_serial.max(attachment_serial);
                    this.composer_attachments = attachments;
                    this.composer_command_entry = command_entry;
                    this.reset_composer_rephrase();
                    this.clear_suggestions();
                    input.update(cx, |input, cx| {
                        input.set_value(content, window, cx);
                        let end = input.value().len();
                        input.set_selected_range(end..end, cx);
                        if focus {
                            input.focus(window, cx);
                        }
                    });
                    this.sync_inline_composer_attachments(false, cx);
                    this.sync_composer_command_entry(ComposerTarget::Session, cx);
                    // Clear any pending schedule attached to the replaced draft.
                    if let Some(mut saved) = this.composer_drafts.get(session_id.as_str()).cloned()
                    {
                        saved.schedule = None;
                        this.composer_drafts.save(session_id.as_str(), saved);
                    }
                    this.remember_composer_draft(cx);
                    // Ensure the schedule stays cleared on the newly remembered draft.
                    if let Some(mut saved) = this.composer_drafts.get(session_id.as_str()).cloned()
                        && saved.schedule.is_some()
                    {
                        saved.schedule = None;
                        this.composer_drafts.save(session_id.as_str(), saved);
                    }
                });
            }
        }
    }

    fn focus_composer_for_draft_target(
        &mut self,
        target: &PromptDraftTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match target {
            PromptDraftTarget::NewSession => {
                self.new_session_input
                    .update(cx, |input, cx| input.focus(window, cx));
            }
            PromptDraftTarget::Session(session_id) => {
                self.with_session_view_for_render(Some(session_id), |this| {
                    if let Some(input) = this.composer_input.as_ref() {
                        input.update(cx, |input, cx| input.focus(window, cx));
                    }
                });
            }
        }
    }

    /// Saves the current input of `target` as a prompt draft and clears the input.
    pub(super) fn save_current_composer_to_drafts(
        &mut self,
        target: &PromptDraftTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.target_editing_queued_message(target) {
            return false;
        }
        let Some(entry) = self.capture_composer_draft_entry(target, cx) else {
            return false;
        };
        let evicted = push_prompt_draft(&mut self.ui_state.composer.prompt_drafts, entry);
        self.queue_ui_state();
        self.write_composer_draft_state(
            target,
            ComposerDraftWriteState {
                content: InputContent::new(""),
                attachments: Vec::new(),
                attachment_serial: 0,
                command_entry: None,
            },
            true,
            window,
            cx,
        );
        self.close_prompt_drafts_popover(window, cx);
        if !evicted.is_empty() {
            self.gc_prompt_draft_blobs();
        }
        cx.notify();
        true
    }

    /// Restores saved draft `draft_id` into `target`. When `target` already holds
    /// unsent content, atomically swaps that content onto the top of drafts.
    pub(super) fn restore_prompt_draft(
        &mut self,
        target: &PromptDraftTarget,
        draft_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.target_editing_queued_message(target) {
            return false;
        }
        let replacement = self.capture_composer_draft_entry(target, cx);
        let Some((restored, evicted)) = swap_prompt_draft(
            &mut self.ui_state.composer.prompt_drafts,
            draft_id,
            replacement,
        ) else {
            return false;
        };
        self.queue_ui_state();

        let home_dir = self.plugin_local_home_dir();
        let (resolved_attachments, missing_blobs) =
            resolve_draft_attachments_for_restore(&restored.attachments, home_dir.as_deref());
        let serial = match target {
            PromptDraftTarget::NewSession => self.composer_attachment_serial,
            PromptDraftTarget::Session(session_id) => self
                .with_session_view_for_render(Some(session_id), |this| {
                    this.composer_attachment_serial
                }),
        };
        let (content, inline_attachments, next_serial) = restore_prompt_draft_content(
            &restored.text,
            &restored.tokens,
            &resolved_attachments,
            serial,
        );
        let target_scope = self.prompt_draft_scope_for_target(target);
        let command_entry = if restored.scope.matches_target(&target_scope) {
            restored.command.as_ref().map(command_entry_from_persisted)
        } else {
            None
        };

        self.write_composer_draft_state(
            target,
            ComposerDraftWriteState {
                content,
                attachments: inline_attachments,
                attachment_serial: next_serial,
                command_entry,
            },
            true,
            window,
            cx,
        );
        self.close_prompt_drafts_popover(window, cx);
        if !evicted.is_empty() {
            self.gc_prompt_draft_blobs();
        }
        if missing_blobs > 0 {
            let notice = match locale::current_locale() {
                locale::ResolvedLocale::En => {
                    if missing_blobs == 1 {
                        "1 saved attachment copy is no longer available and was skipped."
                            .to_string()
                    } else {
                        format!(
                            "{missing_blobs} saved attachment copies are no longer available and were skipped."
                        )
                    }
                }
                locale::ResolvedLocale::ZhCn => {
                    format!("有 {missing_blobs} 个已保存的附件副本已不可用，已自动跳过。")
                }
                locale::ResolvedLocale::ZhTw => {
                    format!("有 {missing_blobs} 個已儲存的附件副本已不可用，已自動略過。")
                }
                _ => format!(
                    "{missing_blobs} saved attachment copies are no longer available and were skipped."
                ),
            };
            let _ = hint_layer::push_if_mounted(
                window,
                hint_layer::hint_notification(NotificationType::Warning, notice),
                cx,
            );
        }
        cx.notify();
        true
    }

    fn arm_prompt_draft_undo(
        &mut self,
        kind: PromptDraftUndoKind,
        removed: Vec<ComposerPromptDraftEntry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if removed.is_empty() {
            return;
        }
        let authority_id = self.prompt_draft_authority_id();
        let mut entries = if let Some(prev) = self.prompt_draft_undo.take()
            && prev.authority_id == authority_id
        {
            prev.entries
        } else {
            Vec::new()
        };
        entries.extend(removed);

        let message = match kind {
            PromptDraftUndoKind::Removed => {
                locale::text("Draft removed", "已删除草稿", "已刪除草稿")
            }
            PromptDraftUndoKind::Cleared => {
                locale::text("Drafts cleared", "已清空草稿", "已清空草稿")
            }
        };
        let undo_workbench = cx.weak_entity();
        undo_toast::push_undo_toast::<PromptDraftUndoToastFamily>(
            window,
            message,
            move |window, cx| {
                let _ = undo_workbench.update(cx, |this, cx| {
                    this.undo_prompt_draft_removal(window, cx);
                });
            },
            cx,
        );

        let expiry_task = cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(UNDO_TOAST_DURATION).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.prompt_draft_undo = None;
                this.gc_prompt_draft_blobs();
                this.sync_prompt_drafts_popover(window, cx);
                cx.notify();
            });
        });

        self.prompt_draft_undo = Some(PromptDraftUndoState {
            authority_id,
            kind,
            entries,
            _expiry_task: Some(expiry_task),
        });
    }

    /// Removes one saved prompt draft by id and arms the 6-second undo window.
    pub(super) fn remove_prompt_draft(
        &mut self,
        draft_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self
            .ui_state
            .composer
            .prompt_drafts
            .iter()
            .position(|entry| entry.id == draft_id)
        else {
            return;
        };
        let removed = self.ui_state.composer.prompt_drafts.remove(index);
        self.queue_ui_state();
        self.arm_prompt_draft_undo(PromptDraftUndoKind::Removed, vec![removed], window, cx);
        self.sync_prompt_drafts_popover(window, cx);
        cx.notify();
    }

    /// Clears all saved drafts currently visible in `target` under `filter`.
    pub(super) fn clear_prompt_drafts_for_target(
        &mut self,
        target: &PromptDraftTarget,
        filter: PromptDraftFilter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let visible_ids: BTreeSet<String> = self
            .prompt_drafts_for_target(target, filter)
            .into_iter()
            .map(|entry| entry.id.clone())
            .collect();
        if visible_ids.is_empty() {
            return;
        }
        let mut kept = Vec::with_capacity(self.ui_state.composer.prompt_drafts.len());
        let mut removed = Vec::new();
        for entry in std::mem::take(&mut self.ui_state.composer.prompt_drafts) {
            if visible_ids.contains(&entry.id) {
                removed.push(entry);
            } else {
                kept.push(entry);
            }
        }
        self.ui_state.composer.prompt_drafts = kept;
        self.queue_ui_state();
        self.arm_prompt_draft_undo(PromptDraftUndoKind::Cleared, removed, window, cx);
        self.sync_prompt_drafts_popover(window, cx);
        cx.notify();
    }

    /// Restores the entries currently held in the 6-second undo buffer.
    pub(super) fn undo_prompt_draft_removal(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(undo) = self.prompt_draft_undo.take() else {
            return;
        };
        let evicted =
            restore_removed_prompt_drafts(&mut self.ui_state.composer.prompt_drafts, undo.entries);
        self.queue_ui_state();
        if !evicted.is_empty() {
            self.gc_prompt_draft_blobs();
        }
        self.sync_prompt_drafts_popover(window, cx);
        cx.notify();
    }

    /// Permanently removes drafts owned by a deleted session on the active authority.
    pub(super) fn remove_saved_prompt_drafts_for_session(&mut self, session_id: &str) {
        let authority = self.prompt_draft_authority_id();
        let removed = remove_prompt_drafts_for_session(
            &mut self.ui_state.composer.prompt_drafts,
            &authority,
            session_id,
        );
        if !removed.is_empty() {
            self.queue_ui_state();
            self.gc_prompt_draft_blobs();
        }
        if self.prompt_drafts_open.as_ref().is_some_and(
            |target| matches!(target, PromptDraftTarget::Session(id) if id.as_str() == session_id),
        ) {
            self.prompt_drafts_open = None;
            self.prompt_drafts_popover = None;
            self.prompt_draft_preview = None;
        }
    }

    /// Returns active empty-composer hover preview text for `target`, if any.
    pub(super) fn active_prompt_draft_preview(&self, target: &PromptDraftTarget) -> Option<&str> {
        self.prompt_draft_preview
            .as_ref()
            .filter(|preview| &preview.target == target)
            .map(|preview| preview.text.as_str())
    }

    fn set_prompt_draft_preview(
        &mut self,
        target: &PromptDraftTarget,
        text: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let next = text
            .filter(|value| !value.trim().is_empty())
            .map(|value| PromptDraftPreview {
                target: target.clone(),
                text: value,
            });
        if self.prompt_draft_preview == next {
            return;
        }
        let was_new_session = self
            .prompt_draft_preview
            .as_ref()
            .is_some_and(|p| p.target == PromptDraftTarget::NewSession);
        let is_new_session = next
            .as_ref()
            .is_some_and(|p| p.target == PromptDraftTarget::NewSession);
        self.prompt_draft_preview = next;
        if was_new_session || is_new_session {
            self.sync_new_session_input_placeholder(window, cx);
        }
        cx.notify();
    }

    fn build_prompt_draft_popover_snapshot(
        &mut self,
        target: &PromptDraftTarget,
        filter: PromptDraftFilter,
        cx: &App,
    ) -> PromptDraftPopoverSnapshot {
        let current_scope = self.prompt_draft_scope_for_target(target);
        let current_count = self.prompt_draft_count_for_target(target);
        let all_entries = self.prompt_drafts_for_target(target, PromptDraftFilter::All);
        let all_count = all_entries.len();
        let other_scopes_count = all_count.saturating_sub(current_count);
        let effective_filter = if other_scopes_count == 0 {
            PromptDraftFilter::CurrentScope
        } else {
            filter
        };
        let rows = self
            .prompt_drafts_for_target(target, effective_filter)
            .into_iter()
            .map(|entry| {
                let (preview, has_text) = format_draft_single_line_preview(entry);
                let full_preview = format_draft_full_preview(entry);
                let is_foreign_scope = !entry.scope.matches_target(&current_scope);
                let source_label = if is_foreign_scope {
                    entry.source_label.clone().or_else(|| match &entry.scope {
                        ComposerDraftScope::NewSession { .. } => Some(
                            locale::text("New session", "新建会话", "新增工作階段").to_string(),
                        ),
                        ComposerDraftScope::Session { session_id } => self
                            .registered_session(session_id)
                            .map(|session| self.display_session_title(session)),
                    })
                } else {
                    None
                };
                PromptDraftRowSnapshot {
                    id: entry.id.clone(),
                    preview,
                    full_preview,
                    has_text,
                    attachment_count: entry.attachments.len(),
                    source_label,
                    is_foreign_scope,
                }
            })
            .collect::<Vec<_>>();

        let editing_queue = self.target_editing_queued_message(target);
        let composer_has_content = self.composer_has_draftable_content(target, cx);
        let disabled_reason = editing_queue.then(|| {
            SharedString::from(locale::text(
                "Drafts are unavailable while editing a queued message",
                "正在编辑待发送队列消息，暂不可操作草稿",
                "正在編輯待傳送佇列訊息，暫不可操作草稿",
            ))
        });
        let authority = self.prompt_draft_authority_id();
        let undo_kind = self
            .prompt_draft_undo
            .as_ref()
            .filter(|undo| undo.authority_id == authority)
            .map(|undo| undo.kind);
        let max_width_px = match target {
            PromptDraftTarget::NewSession => self
                .new_session_composer_geometry
                .surface_bounds
                .map(|bounds| f32::from(bounds.size.width)),
            PromptDraftTarget::Session(session_id) => {
                self.with_session_view_for_render(Some(session_id), |this| {
                    this.composer_geometry
                        .surface_bounds
                        .map(|bounds| f32::from(bounds.size.width))
                })
            }
        };

        PromptDraftPopoverSnapshot {
            is_new_session: matches!(target, PromptDraftTarget::NewSession),
            composer_has_content,
            controls_disabled: editing_queue || self.agent_action_pending,
            disabled_reason,
            shortcut_display: self.draft_shortcut_display(cx),
            current_scope_count: current_count,
            all_visible_count: all_count,
            other_scopes_count,
            filter: effective_filter,
            rows,
            undo_kind,
            max_width_px,
        }
    }

    fn sync_prompt_drafts_popover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((target, view, current_filter)) = self.prompt_drafts_popover.as_ref().map(|p| {
            let filter = p.view.read(cx).snapshot.filter;
            (p.target.clone(), p.view.clone(), filter)
        }) else {
            return;
        };
        let snapshot = self.build_prompt_draft_popover_snapshot(&target, current_filter, cx);
        let preview = view.update(cx, |view, cx| view.apply_snapshot(snapshot, cx));
        self.set_prompt_draft_preview(&target, preview, window, cx);
    }

    pub(super) fn open_prompt_drafts_popover(
        &mut self,
        target: PromptDraftTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .prompt_drafts_popover
            .as_ref()
            .is_some_and(|popover| popover.target() == &target)
        {
            self.prompt_drafts_open = Some(target);
            self.sync_prompt_drafts_popover(window, cx);
            return;
        }
        // Close any competing composer popover.
        self.message_schedule_open = None;
        self.message_schedule_editor = None;

        let snapshot =
            self.build_prompt_draft_popover_snapshot(&target, PromptDraftFilter::CurrentScope, cx);
        let wb = cx.weak_entity();
        let save_target = target.clone();
        let restore_target = target.clone();
        let clear_target = target.clone();
        let filter_target = target.clone();
        let preview_target = target.clone();
        let dismiss_target = target.clone();

        let callbacks = PromptDraftPopoverCallbacks {
            on_save_current: Rc::new({
                let wb = wb.clone();
                move |window, cx| {
                    let _ = wb.update(cx, |this, cx| {
                        this.save_current_composer_to_drafts(&save_target, window, cx);
                    });
                }
            }),
            on_restore: Rc::new({
                let wb = wb.clone();
                move |id, window, cx| {
                    let _ = wb.update(cx, |this, cx| {
                        this.restore_prompt_draft(&restore_target, &id, window, cx);
                    });
                }
            }),
            on_remove: Rc::new({
                let wb = wb.clone();
                move |id, window, cx| {
                    let _ = wb.update(cx, |this, cx| {
                        this.remove_prompt_draft(&id, window, cx);
                    });
                }
            }),
            on_clear_visible: Rc::new({
                let wb = wb.clone();
                move |filter, window, cx| {
                    let _ = wb.update(cx, |this, cx| {
                        this.clear_prompt_drafts_for_target(&clear_target, filter, window, cx);
                    });
                }
            }),
            on_undo: Rc::new({
                let wb = wb.clone();
                move |window, cx| {
                    let _ = wb.update(cx, |this, cx| {
                        this.undo_prompt_draft_removal(window, cx);
                    });
                }
            }),
            on_filter_change: Rc::new({
                let wb = wb.clone();
                move |next_filter, window, cx| {
                    let _ = wb.update(cx, |this, cx| {
                        let Some(view) = this
                            .prompt_drafts_popover
                            .as_ref()
                            .filter(|p| p.target() == &filter_target)
                            .map(|p| p.view.clone())
                        else {
                            return;
                        };
                        let next_snapshot = this.build_prompt_draft_popover_snapshot(
                            &filter_target,
                            next_filter,
                            cx,
                        );
                        let preview = view.update(cx, |v, cx| v.apply_snapshot(next_snapshot, cx));
                        this.set_prompt_draft_preview(&filter_target, preview, window, cx);
                    });
                }
            }),
            on_preview: Rc::new({
                let wb = wb.clone();
                move |preview_text, window, cx| {
                    let _ = wb.update(cx, |this, cx| {
                        this.set_prompt_draft_preview(&preview_target, preview_text, window, cx);
                    });
                }
            }),
            on_dismiss: Rc::new(move |window, cx| {
                let _ = wb.update(cx, |this, cx| {
                    this.close_prompt_drafts_popover(window, cx);
                    this.focus_composer_for_draft_target(&dismiss_target, window, cx);
                });
            }),
        };

        let popover = PromptDraftPopover::new(target.clone(), snapshot, callbacks, cx);
        let view = popover.view.clone();
        window.on_next_frame(move |window, cx| {
            view.update(cx, |view, cx| view.focus_initial(window, cx));
        });
        self.prompt_drafts_open = Some(target);
        self.prompt_drafts_popover = Some(popover);
        cx.notify();
    }

    pub(super) fn close_prompt_drafts_popover(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let had_open =
            self.prompt_drafts_open.take().is_some() || self.prompt_drafts_popover.take().is_some();
        let had_preview = self.prompt_draft_preview.take();
        if had_preview
            .as_ref()
            .is_some_and(|preview| preview.target == PromptDraftTarget::NewSession)
        {
            self.sync_new_session_input_placeholder(window, cx);
        }
        if had_open || had_preview.is_some() {
            cx.notify();
        }
    }

    pub(super) fn clear_prompt_drafts_popover_without_window(&mut self) {
        self.prompt_drafts_open = None;
        self.prompt_drafts_popover = None;
        self.prompt_draft_preview = None;
    }

    /// Dual-purpose shortcut (`cmd-shift-s`, rendered as `Shift+Super+S` / `⇧⌘S` by default):
    /// - non-empty Composer -> save draft, clear input, keep focus;
    /// - empty Composer -> toggle the Drafts popover for the active Composer.
    pub(super) fn on_save_or_open_composer_draft(
        &mut self,
        _: &SaveOrOpenComposerDraft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.onboarding.open || self.bot_shell.bot_mode {
            return;
        }
        let target = if self.ui_state.workbench.active_tab == "agent" && self.new_session_open {
            Some(PromptDraftTarget::NewSession)
        } else if self.conversation_context_active()
            && !self.composer_terminal_mode
            && !self
                .selected_session()
                .is_some_and(AgentSession::is_terminal)
        {
            self.selected_session_id
                .clone()
                .map(PromptDraftTarget::Session)
        } else {
            None
        };
        let Some(target) = target else {
            return;
        };
        if self.composer_has_draftable_content(&target, cx) {
            let _ = self.save_current_composer_to_drafts(&target, window, cx);
            return;
        }
        if self.prompt_drafts_open.as_ref() == Some(&target) {
            self.close_prompt_drafts_popover(window, cx);
            self.focus_composer_for_draft_target(&target, window, cx);
        } else {
            self.open_prompt_drafts_popover(target, window, cx);
        }
    }

    /// The Drafts button + popover for the new-session home Composer rail.
    pub(super) fn render_prompt_drafts_button(
        &self,
        target: PromptDraftTarget,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.render_prompt_drafts_button_at(target, enabled, None, cx)
    }

    /// The Drafts button + popover sized to match the session Composer footer.
    pub(super) fn render_prompt_drafts_button_sized(
        &self,
        target: PromptDraftTarget,
        enabled: bool,
        size: f32,
        glyph: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.render_prompt_drafts_button_at(target, enabled, Some((size, glyph)), cx)
    }

    fn render_prompt_drafts_button_at(
        &self,
        target: PromptDraftTarget,
        enabled: bool,
        size: Option<(f32, f32)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let count = self.prompt_draft_count_for_target(&target);
        let label = locale::text("Drafts", "草稿", "草稿");
        let shortcut = self.draft_shortcut_display(cx);
        let tooltip = if count > 0 {
            match locale::current_locale() {
                locale::ResolvedLocale::En => format!("{label} · {count} ({shortcut})"),
                locale::ResolvedLocale::ZhCn => format!("{label} · {count} 条 ({shortcut})"),
                locale::ResolvedLocale::ZhTw => format!("{label} · {count} 筆 ({shortcut})"),
                _ => format!("{label} · {count} ({shortcut})"),
            }
        } else {
            format!("{label} ({shortcut})")
        };

        let popover_id = target.popover_id();
        let sized_hover_key = size.map(|_| format!("composer-footer-drafts:{popover_id}"));
        let sized_icon_t = if enabled {
            sized_hover_key.as_deref().map_or(0.0, motion::icon_hover_t)
        } else {
            0.0
        };
        let sized_ink = size.map(|_| {
            composer_instrument_ink(
                sized_hover_key.as_deref().map_or(0.0, motion::hover_t),
                COMPOSER_FOOTER_INSTRUMENT_REST_INK,
                cx,
            )
        });

        let trigger = button_with_aria_label(
            Button::new(popover_id.clone())
                .small()
                .ghost()
                .compact()
                .when_some(size.zip(sized_ink), |button, ((size, glyph), ink)| {
                    if count > 0 {
                        button.h(px(size)).px(px(4.0)).py(px(0.0)).child(
                            h_flex()
                                .items_center()
                                .gap(px(3.0))
                                .child(composer_instrument_glyph(
                                    crate::animated_icon::AnimatedIcon::new(
                                        crate::animated_icon::AnimatedIconKind::Archive,
                                        sized_icon_t,
                                    ),
                                    glyph,
                                    ink,
                                ))
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .line_height(px(11.0))
                                        .font_medium()
                                        .text_color(ink)
                                        .child(count.to_string()),
                                ),
                        )
                    } else {
                        button
                            .size(px(size))
                            .p(px(0.0))
                            .child(composer_instrument_glyph(
                                crate::animated_icon::AnimatedIcon::new(
                                    crate::animated_icon::AnimatedIconKind::Archive,
                                    sized_icon_t,
                                ),
                                glyph,
                                ink,
                            ))
                    }
                })
                .map(|button| {
                    if size.is_none() {
                        button.icon(sidebar_icon(DRAFT_ICON))
                    } else {
                        button
                    }
                })
                .selected(count > 0 && size.is_none())
                .tooltip(tooltip)
                .disabled(!enabled),
            label,
        );

        let open = self.prompt_drafts_open.as_ref() == Some(&target)
            && self
                .prompt_drafts_popover
                .as_ref()
                .is_some_and(|popover| popover.target() == &target);
        let view = self
            .prompt_drafts_popover
            .as_ref()
            .filter(|popover| popover.target() == &target)
            .map(|popover| popover.view.clone());
        let content_target = target.clone();

        let popover = Popover::new(popover_id)
            .anchor(Anchor::BottomRight)
            .offset(px(8.0))
            .overlay_closable(true)
            .trigger(trigger)
            .open(open)
            .on_open_change(cx.listener(move |this, open: &bool, window, cx| {
                if *open {
                    this.open_prompt_drafts_popover(content_target.clone(), window, cx);
                } else {
                    this.close_prompt_drafts_popover(window, cx);
                }
            }))
            .content(move |_state, _window, _cx| match view.clone() {
                Some(view) => view.into_any_element(),
                None => div().into_any_element(),
            })
            .into_any_element();

        match sized_hover_key {
            Some(key) => composer_instrument_hover_target(&key, cx.entity_id(), popover),
            None => popover,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_component::input::InlineToken;

    fn sample_inline_attachment(serial: u64, label: &str, path: &str) -> InlineComposerAttachment {
        let marker = inline_composer_attachment_marker(serial);
        InlineComposerAttachment {
            attachment: ComposerAttachment {
                id: format!("attachment:{serial}"),
                label: label.to_string(),
                path: Some(path.to_string()),
                mime_type: Some("image/png".to_string()),
            },
            marker,
        }
    }

    #[test]
    fn draft_payload_round_trips_cjk_inline_tokens_and_attachments_losslessly() {
        let att_a = sample_inline_attachment(1, "shot.png", "/tmp/shot.png");
        let att_b = sample_inline_attachment(2, "diagram.png", "/tmp/diagram.png");
        let token_file = InlineToken::new("reference:file:src/lib.rs", "@src/lib.rs");
        let token_skill = InlineToken::new("skill:review", "$review");

        let p1 = "请检查 ";
        let m1 = inline_composer_attachment_insertion(&att_a.marker);
        let p2 = "里的 ";
        let p3 = " 和 ";
        let m2 = inline_composer_attachment_insertion(&att_b.marker);
        let raw = format!(
            "{p1}{m1}{p2}{}{p3}{}{m2}完成",
            token_file.text(),
            token_skill.text()
        );
        let file_start = p1.len() + m1.len() + p2.len();
        let skill_start = file_start + token_file.text().len() + p3.len();
        let content = InputContent::new(raw)
            .with_token(
                file_start..file_start + token_file.text().len(),
                token_file.clone(),
            )
            .unwrap()
            .with_token(
                skill_start..skill_start + token_skill.text().len(),
                token_skill.clone(),
            )
            .unwrap();

        let (clean_text, tokens, attachments) =
            build_prompt_draft_payload(&content, &[att_a.clone(), att_b.clone()]);
        assert_eq!(attachments.len(), 2);
        assert_eq!(tokens.len(), 2);
        assert_eq!(tokens[0].id, "reference:file:src/lib.rs");
        assert_eq!(tokens[1].id, "skill:review");
        assert_eq!(&clean_text[tokens[0].start..tokens[0].end], "@src/lib.rs");
        assert_eq!(&clean_text[tokens[1].start..tokens[1].end], "$review");

        let (restored, restored_atts, next_serial) =
            restore_prompt_draft_content(&clean_text, &tokens, &attachments, 10);
        assert_eq!(next_serial, 12);
        assert_eq!(restored_atts.len(), 2);
        assert_eq!(restored.tokens().len(), 2);
        assert_eq!(
            restored.tokens()[0].token().id(),
            "reference:file:src/lib.rs"
        );
        assert_eq!(restored.tokens()[1].token().id(), "skill:review");

        // Second round-trip preserves exact clean text and token spans.
        let (clean_again, tokens_again, atts_again) =
            build_prompt_draft_payload(&restored, &restored_atts);
        assert_eq!(clean_again, clean_text);
        assert_eq!(tokens_again, tokens);
        assert_eq!(atts_again.len(), 2);
    }

    #[test]
    fn managed_draft_blobs_persist_resolve_handle_missing_and_gc_orphans() {
        let home = tempfile::tempdir().expect("temp home");
        let png_bytes = b"\x89PNG\r\n\x1a\nfake-image-bytes";
        let encoded = base64::engine::general_purpose::STANDARD.encode(png_bytes);
        let data_uri = format!("data:image/png;base64,{encoded}");

        let persisted = persist_draft_attachments(
            vec![MessageAttachment {
                label: "pasted.png".into(),
                mime_type: Some("image/png".into()),
                uri: Some(data_uri),
                inline_text_offset: Some(0),
            }],
            Some(home.path()),
        );
        let blob_uri = persisted[0]
            .uri
            .as_deref()
            .expect("data URI becomes managed blob URI");
        let blob_name = prompt_draft_blob_name(Some(blob_uri))
            .expect("blob URI carries valid content-addressed name")
            .to_string();
        assert!(
            home.path()
                .join(DRAFT_ATTACHMENTS_DIR)
                .join(&blob_name)
                .is_file()
        );

        // Restore resolves the blob back to a local file:// URI.
        let (resolved, missing) =
            resolve_draft_attachments_for_restore(&persisted, Some(home.path()));
        assert_eq!(missing, 0);
        assert_eq!(resolved.len(), 1);
        assert!(resolved[0].uri.as_deref().unwrap().starts_with("file://"));

        // Referenced blob survives GC; unreferenced blob is deleted.
        let referenced = BTreeSet::from([blob_name.clone()]);
        gc_unreferenced_draft_blobs(home.path(), &referenced);
        assert!(
            home.path()
                .join(DRAFT_ATTACHMENTS_DIR)
                .join(&blob_name)
                .is_file()
        );

        gc_unreferenced_draft_blobs(home.path(), &BTreeSet::new());
        assert!(
            !home
                .path()
                .join(DRAFT_ATTACHMENTS_DIR)
                .join(&blob_name)
                .is_file()
        );

        // Missing blob is skipped cleanly and counted.
        let (after_delete, missing_after) =
            resolve_draft_attachments_for_restore(&persisted, Some(home.path()));
        assert_eq!(after_delete.len(), 0);
        assert_eq!(missing_after, 1);
    }

    #[test]
    fn preview_formatters_collapse_whitespace_and_expand_inline_attachments() {
        let entry = ComposerPromptDraftEntry {
            id: "d1".into(),
            authority_id: "local".into(),
            scope: ComposerDraftScope::NewSession { project_id: None },
            source_label: None,
            created_at_ms: 1,
            text: "line one\n\nline two".into(),
            tokens: Vec::new(),
            attachments: vec![MessageAttachment {
                label: "err.png".into(),
                mime_type: Some("image/png".into()),
                uri: None,
                inline_text_offset: Some(8),
            }],
            command: None,
        };
        let (single, has_text) = format_draft_single_line_preview(&entry);
        assert!(has_text);
        assert_eq!(single, "line one line two");

        let full = format_draft_full_preview(&entry);
        assert!(full.contains("[err.png]"));
        assert!(full.contains("line one"));
        assert!(full.contains("line two"));
    }

    fn open_draft_workbench(
        cx: &mut gpui::TestAppContext,
    ) -> (Entity<VibexWorkbench>, &mut gpui::VisualTestContext) {
        cx.update(gpui_component::init);
        cx.update(hint_layer::init);
        cx.update(|cx| cx.set_reduce_motion(true));
        let workbench = Rc::new(RefCell::new(None));
        let slot = workbench.clone();
        let (_, cx) = cx.add_window_view(|window, cx| {
            let mut ui_state = DesktopUiStateV1::default();
            ui_state.appearance.locale = LocaleMode::En;
            let view =
                cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
            *slot.borrow_mut() = Some(view.clone());
            Root::new(view, window, cx)
        });
        let workbench = workbench
            .borrow()
            .clone()
            .expect("the test window should build the workbench");
        (workbench, cx)
    }

    fn test_session(id: &str, title: &str, archived: bool) -> AgentSession {
        AgentSession {
            id: VibexSessionId::parse(id).expect("valid session id"),
            title: title.to_string(),
            project_id: ProjectId::parse("project_test").expect("valid project id"),
            workspace_id: vibex_core::WorkspaceId::parse("workspace_test")
                .expect("valid workspace id"),
            workspace_root: "/tmp/test-project".to_string(),
            workspace_mode: WorkspaceMode::CurrentCheckout,
            agent_id: AgentId::parse("codex").expect("valid agent id"),
            state: AgentSessionState::Idle,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
            last_message_at_ms: 1_000,
            archived_at_ms: archived.then_some(2_000),
            deleted_at_ms: None,
            tools: Default::default(),
            transport: Default::default(),
            terminal: None,
        }
    }

    #[gpui::test]
    fn save_restore_and_atomic_swap_preserve_tokens_and_clear_schedule(
        cx: &mut gpui::TestAppContext,
    ) {
        let (workbench, cx) = open_draft_workbench(cx);
        cx.update(|window, cx| {
            workbench.update(cx, |this, cx| {
                this.new_session_open = true;
                let token = InlineToken::new("reference:file:src/main.rs", "@src/main.rs");
                let text = format!("inspect {} carefully", token.text());
                let start = "inspect ".len();
                let content = InputContent::new(text)
                    .with_token(start..start + token.text().len(), token)
                    .unwrap();
                this.new_session_input
                    .update(cx, |input, cx| input.set_value(content, window, cx));
                this.new_session_schedule = Some(MessageSchedule::After(120));

                assert!(this.save_current_composer_to_drafts(
                    &PromptDraftTarget::NewSession,
                    window,
                    cx
                ));
                assert!(this.new_session_input.read(cx).value().is_empty());
                assert_eq!(this.new_session_schedule, None);
                assert_eq!(
                    this.prompt_draft_count_for_target(&PromptDraftTarget::NewSession),
                    1
                );

                // Type a second draft, then restore the first -> atomic swap!
                let first_id = this.ui_state.composer.prompt_drafts[0].id.clone();
                this.new_session_input.update(cx, |input, cx| {
                    input.set_value("urgent question", window, cx)
                });
                assert!(this.restore_prompt_draft(
                    &PromptDraftTarget::NewSession,
                    &first_id,
                    window,
                    cx
                ));

                // First draft + its inline token came back into the composer.
                let restored_content = this.new_session_input.read(cx).content();
                assert_eq!(
                    restored_content.text().as_ref(),
                    "inspect @src/main.rs carefully"
                );
                assert_eq!(restored_content.tokens().len(), 1);
                assert_eq!(
                    restored_content.tokens()[0].token().id(),
                    "reference:file:src/main.rs"
                );
                // The urgent question was atomically pushed to the top of drafts.
                assert_eq!(this.ui_state.composer.prompt_drafts.len(), 1);
                assert_eq!(
                    this.ui_state.composer.prompt_drafts[0].text,
                    "urgent question"
                );
            });
        });
    }

    #[gpui::test]
    fn scope_counts_all_tab_hides_archived_and_cross_scope_restore_works(
        cx: &mut gpui::TestAppContext,
    ) {
        let (workbench, cx) = open_draft_workbench(cx);
        cx.update(|window, cx| {
            workbench.update(cx, |this, cx| {
                let s1 = test_session("session_active_1", "Alpha", false);
                let s2 = test_session("session_active_2", "Beta", false);
                let s3 = test_session("session_archived", "Old", true);
                this.sessions = vec![s1.clone(), s2.clone(), s3.clone()];
                this.sessions_loaded = true;
                this.selected_session_id = Some(s1.id.clone());
                this.view_session_id = Some(s1.id.clone());
                this.new_session_open = false;

                this.ui_state.composer.prompt_drafts = vec![
                    ComposerPromptDraftEntry {
                        id: "d_s1".into(),
                        authority_id: "local".into(),
                        scope: ComposerDraftScope::Session {
                            session_id: s1.id.as_str().to_string(),
                        },
                        source_label: Some("Alpha".into()),
                        created_at_ms: 400,
                        text: "alpha draft".into(),
                        tokens: Vec::new(),
                        attachments: Vec::new(),
                        command: None,
                    },
                    ComposerPromptDraftEntry {
                        id: "d_home".into(),
                        authority_id: "local".into(),
                        scope: ComposerDraftScope::NewSession { project_id: None },
                        source_label: Some("Home".into()),
                        created_at_ms: 300,
                        text: "home draft".into(),
                        tokens: Vec::new(),
                        attachments: Vec::new(),
                        command: None,
                    },
                    ComposerPromptDraftEntry {
                        id: "d_s2".into(),
                        authority_id: "local".into(),
                        scope: ComposerDraftScope::Session {
                            session_id: s2.id.as_str().to_string(),
                        },
                        source_label: Some("Beta".into()),
                        created_at_ms: 200,
                        text: "beta draft".into(),
                        tokens: Vec::new(),
                        attachments: Vec::new(),
                        command: None,
                    },
                    ComposerPromptDraftEntry {
                        id: "d_arch".into(),
                        authority_id: "local".into(),
                        scope: ComposerDraftScope::Session {
                            session_id: s3.id.as_str().to_string(),
                        },
                        source_label: Some("Old".into()),
                        created_at_ms: 100,
                        text: "archived draft".into(),
                        tokens: Vec::new(),
                        attachments: Vec::new(),
                        command: None,
                    },
                ];

                let target = PromptDraftTarget::Session(s1.id.clone());
                assert_eq!(this.prompt_draft_count_for_target(&target), 1);

                let all_snapshot =
                    this.build_prompt_draft_popover_snapshot(&target, PromptDraftFilter::All, cx);
                assert_eq!(all_snapshot.current_scope_count, 1);
                assert_eq!(all_snapshot.other_scopes_count, 2);
                assert_eq!(all_snapshot.all_visible_count, 3);
                let visible_ids: Vec<&str> =
                    all_snapshot.rows.iter().map(|r| r.id.as_str()).collect();
                assert_eq!(visible_ids, vec!["d_s1", "d_home", "d_s2"]);
                assert!(
                    !visible_ids.contains(&"d_arch"),
                    "archived session drafts stay hidden from the All tab"
                );

                // Cross-scope restore pulls the home draft into session 1.
                assert!(this.restore_prompt_draft(&target, "d_home", window, cx));
                let input_text = this
                    .composer_input
                    .as_ref()
                    .map(|input| input.read(cx).value().to_string())
                    .unwrap_or_default();
                assert_eq!(input_text, "home draft");
                assert!(
                    !this
                        .ui_state
                        .composer
                        .prompt_drafts
                        .iter()
                        .any(|d| d.id == "d_home")
                );
            });
        });
    }

    #[gpui::test]
    fn merged_undo_restores_deleted_and_cleared_drafts_and_session_delete_cleans_up(
        cx: &mut gpui::TestAppContext,
    ) {
        let (workbench, cx) = open_draft_workbench(cx);
        cx.update(|window, cx| {
            workbench.update(cx, |this, cx| {
                this.ui_state.composer.prompt_drafts = vec![
                    ComposerPromptDraftEntry {
                        id: "d3".into(),
                        authority_id: "local".into(),
                        scope: ComposerDraftScope::NewSession { project_id: None },
                        source_label: None,
                        created_at_ms: 300,
                        text: "third".into(),
                        tokens: Vec::new(),
                        attachments: Vec::new(),
                        command: None,
                    },
                    ComposerPromptDraftEntry {
                        id: "d2".into(),
                        authority_id: "local".into(),
                        scope: ComposerDraftScope::NewSession { project_id: None },
                        source_label: None,
                        created_at_ms: 200,
                        text: "second".into(),
                        tokens: Vec::new(),
                        attachments: Vec::new(),
                        command: None,
                    },
                    ComposerPromptDraftEntry {
                        id: "d1".into(),
                        authority_id: "local".into(),
                        scope: ComposerDraftScope::Session {
                            session_id: "sess_drop".into(),
                        },
                        source_label: None,
                        created_at_ms: 100,
                        text: "session only".into(),
                        tokens: Vec::new(),
                        attachments: Vec::new(),
                        command: None,
                    },
                ];

                // Remove one, then clear the remaining new-session entry within the undo window.
                this.remove_prompt_draft("d3", window, cx);
                this.clear_prompt_drafts_for_target(
                    &PromptDraftTarget::NewSession,
                    PromptDraftFilter::CurrentScope,
                    window,
                    cx,
                );
                assert_eq!(this.ui_state.composer.prompt_drafts.len(), 1);
                assert_eq!(this.ui_state.composer.prompt_drafts[0].id, "d1");

                // Single undo restores both d3 and d2 in newest-first order.
                this.undo_prompt_draft_removal(window, cx);
                let ids: Vec<&str> = this
                    .ui_state
                    .composer
                    .prompt_drafts
                    .iter()
                    .map(|d| d.id.as_str())
                    .collect();
                assert_eq!(ids, vec!["d3", "d2", "d1"]);

                // Deleting sess_drop permanently removes only d1.
                this.remove_saved_prompt_drafts_for_session("sess_drop");
                let ids_after: Vec<&str> = this
                    .ui_state
                    .composer
                    .prompt_drafts
                    .iter()
                    .map(|d| d.id.as_str())
                    .collect();
                assert_eq!(ids_after, vec!["d3", "d2"]);
            });
        });
    }

    #[gpui::test]
    fn shortcut_saves_non_empty_toggles_empty_and_respects_guards_and_queue_edit_lock(
        cx: &mut gpui::TestAppContext,
    ) {
        let (workbench, cx) = open_draft_workbench(cx);
        cx.update(|window, cx| {
            workbench.update(cx, |this, cx| {
                this.onboarding.open = false;
                this.bot_shell.bot_mode = false;
                this.ui_state.workbench.active_tab = "agent".to_string();
                this.new_session_open = true;

                // Non-empty input + shortcut saves immediately and clears box.
                this.new_session_input
                    .update(cx, |input, cx| input.set_value("half written", window, cx));
                this.on_save_or_open_composer_draft(&SaveOrOpenComposerDraft, window, cx);
                assert!(this.new_session_input.read(cx).value().is_empty());
                assert_eq!(this.prompt_drafts_open, None);
                assert_eq!(this.ui_state.composer.prompt_drafts.len(), 1);

                // Empty input + shortcut toggles popover open then closed.
                this.on_save_or_open_composer_draft(&SaveOrOpenComposerDraft, window, cx);
                assert_eq!(this.prompt_drafts_open, Some(PromptDraftTarget::NewSession));
                this.on_save_or_open_composer_draft(&SaveOrOpenComposerDraft, window, cx);
                assert_eq!(this.prompt_drafts_open, None);

                // Hover preview sets placeholder on empty box and clears on close.
                this.open_prompt_drafts_popover(PromptDraftTarget::NewSession, window, cx);
                this.set_prompt_draft_preview(
                    &PromptDraftTarget::NewSession,
                    Some("half written".to_string()),
                    window,
                    cx,
                );
                assert_eq!(
                    this.active_prompt_draft_preview(&PromptDraftTarget::NewSession),
                    Some("half written")
                );
                this.close_prompt_drafts_popover(window, cx);
                assert_eq!(
                    this.active_prompt_draft_preview(&PromptDraftTarget::NewSession),
                    None
                );

                // Bot mode & onboarding guard block the shortcut.
                this.bot_shell.bot_mode = true;
                this.on_save_or_open_composer_draft(&SaveOrOpenComposerDraft, window, cx);
                assert_eq!(this.prompt_drafts_open, None);
                this.bot_shell.bot_mode = false;

                // Deleting with popover open updates the popover without re-entrancy panic.
                let removed_id = this.ui_state.composer.prompt_drafts[0].id.clone();
                this.open_prompt_drafts_popover(PromptDraftTarget::NewSession, window, cx);
                this.remove_prompt_draft(&removed_id, window, cx);
                assert!(this.ui_state.composer.prompt_drafts.is_empty());
                this.undo_prompt_draft_removal(window, cx);
                assert_eq!(this.ui_state.composer.prompt_drafts.len(), 1);
                this.close_prompt_drafts_popover(window, cx);

                // Queue edit lock blocks save/restore on a session composer.
                let s1 = test_session("session_lock", "Locked", false);
                this.sessions = vec![s1.clone()];
                this.selected_session_id = Some(s1.id.clone());
                this.view_session_id = Some(s1.id.clone());
                this.new_session_open = false;
                let input = this.ensure_composer_input(window, cx);
                input.update(cx, |input, cx| input.set_value("queued edit", window, cx));
                this.composer_queue_edit_in_composer =
                    Some(ComposerQueueEditInComposer { message_id: 9 });
                let draft_id = this.ui_state.composer.prompt_drafts[0].id.clone();
                let session_target = PromptDraftTarget::Session(s1.id.clone());
                assert!(!this.save_current_composer_to_drafts(&session_target, window, cx));
                assert!(!this.restore_prompt_draft(&session_target, &draft_id, window, cx));
            });
        });
    }
}
