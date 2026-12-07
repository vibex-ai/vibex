//! Full-width Bot Memory Document editor page rendered in the main workbench
//! stage when editing `MEMORY.md`, a topic note, or creating a new durable note.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputState, Textarea, TextareaState},
    v_flex,
};
use vibex_bot::redact_secrets;
use vibex_core::{BotId, BotMemorySnapshot, BotStatusSnapshot};

use crate::bot_avatar::render_bot_avatar;
use crate::locale::{text, text_filled};

/// Which memory document is currently open in the full-width editor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BotMemoryDocTarget {
    /// Direct full-document edit of `home/memory/MEMORY.md`.
    GlobalMemory,
    /// Direct full-document edit of `meta/SOUL.md`.
    Soul,
    /// Direct full-document edit of `home/memory/<slug>.md`.
    Topic { slug: String, title: String },
    /// Quick creation of a new durable memory note (works locally & remotely).
    NewNote,
}

impl BotMemoryDocTarget {
    pub fn display_title(&self) -> String {
        match self {
            Self::GlobalMemory => "MEMORY.md".to_string(),
            Self::Soul => "SOUL.md".to_string(),
            Self::Topic { title, .. } => title.clone(),
            Self::NewNote => text("New memory note", "新建记忆笔记", "新增記憶筆記").to_string(),
        }
    }

    pub fn relative_path(&self) -> String {
        match self {
            Self::GlobalMemory => "memory/MEMORY.md".to_string(),
            Self::Soul => "meta/SOUL.md".to_string(),
            Self::Topic { slug, .. } => format!("memory/{slug}.md"),
            Self::NewNote => "memory/MEMORY.md".to_string(),
        }
    }
}

/// Editable draft state for the full-width Bot Memory Document page.
pub struct BotMemoryDocDraft {
    pub bot_id: BotId,
    pub target: BotMemoryDocTarget,
    pub home_dir: String,
    pub topic_input: Option<Entity<InputState>>,
    pub content_input: Entity<TextareaState>,
    pub original_content: String,
    pub max_lines: usize,
    pub max_bytes: usize,
    pub saving: bool,
    pub error: Option<String>,
    pub notice: Option<String>,
}

impl BotMemoryDocDraft {
    pub fn open_global(
        bot_id: BotId,
        snapshot: &BotMemorySnapshot,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let initial = snapshot.global_markdown.clone();
        let placeholder = text(
            "Write durable facts, conventions, and standing preferences in Markdown",
            "使用 Markdown 记录长期事实、团队约定与常驻偏好",
            "使用 Markdown 記錄長期事實、團隊約定與常駐偏好",
        );
        let content_input = cx.new(|cx| {
            let mut input = TextareaState::new(window, cx)
                .auto_grow(14, 32)
                .placeholder(placeholder);
            input.set_value(initial.clone(), window, cx);
            input
        });
        Self {
            bot_id,
            target: BotMemoryDocTarget::GlobalMemory,
            home_dir: snapshot.home_dir.clone(),
            topic_input: None,
            content_input,
            original_content: initial,
            max_lines: snapshot.global_max_lines,
            max_bytes: snapshot.global_max_bytes,
            saving: false,
            error: None,
            notice: None,
        }
    }

    pub fn open_soul(
        bot_id: BotId,
        home_dir: String,
        initial_soul: String,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let placeholder = text(
            "Define this Bot's persona, tone, boundaries, and standing instructions in Markdown",
            "使用 Markdown 定义该 Bot 的人设、语气、边界与长期工作原则",
            "使用 Markdown 定義該 Bot 的人設、語氣、邊界與長期工作原則",
        );
        let content_input = cx.new(|cx| {
            let mut input = TextareaState::new(window, cx)
                .auto_grow(16, 36)
                .placeholder(placeholder);
            input.set_value(initial_soul.clone(), window, cx);
            input
        });
        Self {
            bot_id,
            target: BotMemoryDocTarget::Soul,
            home_dir,
            topic_input: None,
            content_input,
            original_content: initial_soul,
            max_lines: 400,
            max_bytes: 32 * 1024,
            saving: false,
            error: None,
            notice: None,
        }
    }

    pub fn open_topic(
        bot_id: BotId,
        snapshot: &BotMemorySnapshot,
        slug: String,
        title: String,
        initial: String,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let placeholder = text(
            "Write topic notes in Markdown",
            "使用 Markdown 编写主题笔记",
            "使用 Markdown 編寫主題筆記",
        );
        let content_input = cx.new(|cx| {
            let mut input = TextareaState::new(window, cx)
                .auto_grow(14, 32)
                .placeholder(placeholder);
            input.set_value(initial.clone(), window, cx);
            input
        });
        Self {
            bot_id,
            target: BotMemoryDocTarget::Topic { slug, title },
            home_dir: snapshot.home_dir.clone(),
            topic_input: None,
            content_input,
            original_content: initial,
            max_lines: snapshot.global_max_lines,
            max_bytes: snapshot.global_max_bytes,
            saving: false,
            error: None,
            notice: None,
        }
    }

    pub fn open_new_note(
        bot_id: BotId,
        snapshot: Option<&BotMemorySnapshot>,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let topic_placeholder = text(
            "Optional topic slug (leave empty for MEMORY.md)",
            "可选主题名称（留空则写入 MEMORY.md）",
            "可選主題名稱（留空則寫入 MEMORY.md）",
        );
        let topic_input = cx.new(|cx| InputState::new(window, cx).placeholder(topic_placeholder));
        let body_placeholder = text(
            "Write a durable memory note for this Bot",
            "为该 Bot 编写一条长期记忆",
            "為該 Bot 編寫一條長期記憶",
        );
        let content_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(14, 32)
                .placeholder(body_placeholder)
        });
        Self {
            bot_id,
            target: BotMemoryDocTarget::NewNote,
            home_dir: snapshot.map(|m| m.home_dir.clone()).unwrap_or_default(),
            topic_input: Some(topic_input),
            content_input,
            original_content: String::new(),
            max_lines: snapshot
                .map(|m| m.global_max_lines)
                .unwrap_or(vibex_core::BOT_MEMORY_MAX_LINES),
            max_bytes: snapshot
                .map(|m| m.global_max_bytes)
                .unwrap_or(vibex_core::BOT_MEMORY_MAX_BYTES),
            saving: false,
            error: None,
            notice: None,
        }
    }

    pub fn is_dirty(&self, cx: &App) -> bool {
        self.content_input.read(cx).value().as_ref() != self.original_content.as_str()
    }
}

/// Resolves and validates the local path for a Bot memory document inside
/// `home_dir/memory/`, rejecting traversal attempts.
pub fn resolve_bot_memory_doc_path(home_dir: &str, target: &BotMemoryDocTarget) -> Option<PathBuf> {
    if home_dir.trim().is_empty() {
        return None;
    }
    let home = Path::new(home_dir);
    let memory_dir = home.join("memory");
    match target {
        BotMemoryDocTarget::GlobalMemory => Some(memory_dir.join("MEMORY.md")),
        BotMemoryDocTarget::Soul => home.parent().map(|root| root.join("meta").join("SOUL.md")),
        BotMemoryDocTarget::Topic { slug, .. } => {
            let trimmed = slug.trim();
            if trimmed.is_empty()
                || trimmed.contains('/')
                || trimmed.contains('\\')
                || trimmed.contains("..")
            {
                return None;
            }
            Some(memory_dir.join(format!("{trimmed}.md")))
        }
        BotMemoryDocTarget::NewNote => None,
    }
}

/// Atomically writes a redacted memory document back to disk.
pub fn write_bot_memory_doc_file(path: &Path, raw_content: &str) -> Result<usize, String> {
    let redacted = redact_secrets(raw_content);
    let normalized = redacted.sanitized.replace('\r', "");
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    let tmp_path = path.with_extension("md.tmp");
    std::fs::write(&tmp_path, normalized.as_bytes()).map_err(|err| err.to_string())?;
    std::fs::rename(&tmp_path, path).map_err(|err| err.to_string())?;
    Ok(redacted.redaction_count)
}

#[derive(Clone)]
pub struct BotMemoryDocActions {
    pub on_back: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_revert: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_save: Rc<dyn Fn(&mut Window, &mut App)>,
}

pub fn render_bot_memory_doc_page(
    status: &BotStatusSnapshot,
    draft: &BotMemoryDocDraft,
    actions: BotMemoryDocActions,
    cx: &App,
) -> AnyElement {
    let bg = cx.theme().background;
    let secondary = cx.theme().secondary;
    let border = cx.theme().border;
    let fg = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;
    let warning = cx.theme().warning;
    let danger = cx.theme().danger;
    let success = cx.theme().success;

    let current_value = draft.content_input.read(cx).value();
    let line_count = if current_value.is_empty() {
        0
    } else {
        current_value.lines().count()
    };
    let byte_count = current_value.len();
    let over_budget = draft.target == BotMemoryDocTarget::GlobalMemory
        && (line_count > draft.max_lines || byte_count > draft.max_bytes);
    let dirty = draft.is_dirty(cx);

    let on_back = actions.on_back.clone();
    let on_revert = actions.on_revert.clone();
    let on_save = actions.on_save.clone();

    let header = h_flex()
        .id("bot-memory-doc-header")
        .w_full()
        .h(px(44.0))
        .px_4()
        .border_b_1()
        .border_color(border)
        .bg(bg)
        .items_center()
        .justify_between()
        .gap_3()
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap_2()
                .child(
                    Button::new("bot-memory-doc-back")
                        .xsmall()
                        .ghost()
                        .icon(IconName::ArrowLeft)
                        .label(text("Back to chat", "返回对话", "返回對話"))
                        .on_click(move |_, window, cx| (on_back)(window, cx)),
                )
                .child(div().w(px(1.0)).h(px(16.0)).bg(border))
                .child(render_bot_avatar(
                    &status.bot.avatar,
                    status.expression,
                    20.0,
                    cx,
                ))
                .child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .truncate()
                        .text_color(fg)
                        .child(draft.target.display_title()),
                )
                .child(
                    div()
                        .px_1p5()
                        .py(px(1.0))
                        .rounded(px(4.0))
                        .bg(secondary.opacity(0.6))
                        .text_xs()
                        .text_color(muted)
                        .child(draft.target.relative_path()),
                ),
        )
        .child(
            h_flex()
                .flex_none()
                .items_center()
                .gap_2()
                .when(draft.target == BotMemoryDocTarget::GlobalMemory, |row| {
                    row.child(
                        div()
                            .text_xs()
                            .text_color(if over_budget { warning } else { muted })
                            .child(text_filled(
                                "{lines}/{max_lines} lines · {kib}/{max_kib} KiB",
                                "{lines}/{max_lines} 行 · {kib}/{max_kib} KiB",
                                "{lines}/{max_lines} 行 · {kib}/{max_kib} KiB",
                                &[
                                    ("lines", line_count.to_string()),
                                    ("max_lines", draft.max_lines.to_string()),
                                    ("kib", (byte_count / 1024).to_string()),
                                    ("max_kib", (draft.max_bytes / 1024).to_string()),
                                ],
                            )),
                    )
                })
                .when(
                    dirty && draft.target != BotMemoryDocTarget::NewNote,
                    |row| {
                        row.child(
                            Button::new("bot-memory-doc-revert")
                                .xsmall()
                                .ghost()
                                .disabled(draft.saving)
                                .label(text("Revert", "还原", "還原"))
                                .on_click(move |_, window, cx| (on_revert)(window, cx)),
                        )
                    },
                )
                .child(
                    Button::new("bot-memory-doc-save")
                        .xsmall()
                        .primary()
                        .disabled(
                            draft.saving || (!dirty && draft.target != BotMemoryDocTarget::NewNote),
                        )
                        .label(if draft.saving {
                            text("Saving", "保存中", "儲存中")
                        } else {
                            text("Save", "保存", "儲存")
                        })
                        .on_click(move |_, window, cx| (on_save)(window, cx)),
                ),
        );

    let mut editor_column = v_flex()
        .w_full()
        .max_w(px(820.0))
        .mx_auto()
        .px_6()
        .py_5()
        .gap_3();

    if let Some(err) = &draft.error {
        editor_column = editor_column.child(
            div()
                .px_3()
                .py_2()
                .rounded(px(6.0))
                .bg(danger.opacity(0.12))
                .border_1()
                .border_color(danger.opacity(0.35))
                .text_xs()
                .text_color(danger)
                .child(err.clone()),
        );
    }

    if let Some(notice) = &draft.notice {
        editor_column = editor_column.child(
            h_flex()
                .px_3()
                .py_2()
                .rounded(px(6.0))
                .bg(success.opacity(0.12))
                .border_1()
                .border_color(success.opacity(0.3))
                .items_center()
                .gap_2()
                .child(Icon::new(IconName::Check).xsmall().text_color(success))
                .child(div().text_xs().text_color(fg).child(notice.clone())),
        );
    }

    if over_budget {
        editor_column = editor_column.child(
            div()
                .px_3()
                .py_2()
                .rounded(px(6.0))
                .bg(warning.opacity(0.12))
                .border_1()
                .border_color(warning.opacity(0.35))
                .text_xs()
                .text_color(fg)
                .child(text(
                    "MEMORY.md exceeds the recommended budget. Consider moving older details into topic notes.",
                    "MEMORY.md 已超出推荐预算，建议将较旧细节拆分到主题笔记中。",
                    "MEMORY.md 已超出建議預算，建議將較舊細節拆分到主題筆記中。",
                )),
        );
    }

    if let Some(topic_input) = &draft.topic_input {
        editor_column = editor_column.child(
            v_flex()
                .gap_1()
                .child(div().text_xs().font_medium().text_color(muted).child(text(
                    "Topic (optional)",
                    "主题（可选）",
                    "主題（可選）",
                )))
                .child(Input::new(topic_input)),
        );
    }

    editor_column = editor_column
        .child(div().text_xs().text_color(muted).child(text(
            "Secrets and tokens are automatically redacted before saving.",
            "保存前将自动脱敏密钥与令牌。",
            "儲存前將自動脫敏金鑰與權杖。",
        )))
        .child(
            div()
                .w_full()
                .min_h(px(420.0))
                .flex_1()
                .child(Textarea::new(&draft.content_input).h(px(460.0))),
        );

    v_flex()
        .id("bot-memory-doc-page")
        .size_full()
        .min_h_0()
        .bg(bg)
        .child(header)
        .child(
            div()
                .id("bot-memory-doc-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(editor_column),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_bot_memory_doc_path_rejects_path_traversal() {
        assert_eq!(
            resolve_bot_memory_doc_path("/tmp/bot-home", &BotMemoryDocTarget::GlobalMemory),
            Some(PathBuf::from("/tmp/bot-home/memory/MEMORY.md"))
        );
        assert_eq!(
            resolve_bot_memory_doc_path(
                "/tmp/bot-home",
                &BotMemoryDocTarget::Topic {
                    slug: "architecture".to_string(),
                    title: "Architecture".to_string(),
                }
            ),
            Some(PathBuf::from("/tmp/bot-home/memory/architecture.md"))
        );
        assert_eq!(
            resolve_bot_memory_doc_path(
                "/tmp/bot-home",
                &BotMemoryDocTarget::Topic {
                    slug: "../secrets".to_string(),
                    title: "Bad".to_string(),
                }
            ),
            None
        );
        assert_eq!(
            resolve_bot_memory_doc_path("", &BotMemoryDocTarget::GlobalMemory),
            None
        );
    }
}
