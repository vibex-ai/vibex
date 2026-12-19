//! Prompts management workspace: Master sidebar with search & 2-line preview,
//! 880px centered Markdown writing canvas with unified top toolbar,
//! Cmd/Ctrl+S save shortcut, and live dirty-state tracking.

use std::sync::Arc;

use nsh_base::input;
use nsh_core::{
    keymap::{OverFocused, When},
    prelude::*,
};
use vibex_core::{Prompt, PromptStatus};
use vibex_nsh_ui::{
    NshLocale, NshTheme, accent_cta_btn, centered_stage, danger_btn, empty_state, icons, keycap,
    muted_pill, search_bar, secondary_btn, status_badge, status_pill, text_field,
};

use crate::{
    bridge::{
        ManagementBridge, ManagementCommand, ManagementSnapshot, prompt_body_preview,
        prompt_draft_differs_from,
    },
    i18n,
    overlays::ConfirmModalState,
    shared::{
        PROMPT_WRITING_STAGE_MAX_WIDTH, centered_full_height_stage, resource_sidebar_row,
        resource_sidebar_skeleton,
    },
};

/// Local NSH Signals owned by the Prompts editor so typing stays zero-latency
/// and IME-safe, notifying the host only when `dirty` flips.
#[derive(Clone, Copy)]
pub struct PromptsLocalState {
    pub sidebar_search: Signal<String>,
    pub editor_nonce: Signal<u64>,
    pub draft_selected_id: Signal<Option<String>>,
    pub draft_name: Signal<String>,
    pub draft_body: Signal<String>,
    pub dirty: Signal<bool>,
}

impl PromptsLocalState {
    pub fn init() -> Self {
        Self {
            sidebar_search: signal(String::new()),
            editor_nonce: signal(0),
            draft_selected_id: signal(None),
            draft_name: signal(String::new()),
            draft_body: signal(String::new()),
            dirty: signal(false),
        }
    }

    pub fn sync_from_snapshot(&self, snap: &ManagementSnapshot) {
        let prompts = &snap.prompts;
        if self.editor_nonce.get_untracked() != prompts.editor_nonce {
            self.editor_nonce.set(prompts.editor_nonce);
            self.draft_selected_id
                .set(prompts.editor_init.selected_id.clone());
            self.draft_name.set(prompts.editor_init.name.clone());
            self.draft_body.set(prompts.editor_init.body.clone());
            let saved = prompts
                .editor_init
                .selected_id
                .as_deref()
                .and_then(|id| prompts.prompts.iter().find(|p| p.id.as_str() == id));
            let next_dirty = prompt_draft_differs_from(
                saved,
                &prompts.editor_init.name,
                &prompts.editor_init.body,
                snap.locale,
            );
            self.dirty.set(next_dirty);
        }
    }
}

/// Filter Prompts by case-insensitive search query across name, body, tags,
/// kind, and scope.
pub fn filter_prompts<'a>(
    prompts: &'a [Prompt],
    query: &str,
    locale: NshLocale,
) -> Vec<&'a Prompt> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return prompts.iter().collect();
    }
    prompts
        .iter()
        .filter(|p| {
            p.display_name.to_lowercase().contains(&q)
                || p.body.to_lowercase().contains(&q)
                || p.tags.iter().any(|t| t.to_lowercase().contains(&q))
                || i18n::prompt_kind_label(p.kind, locale)
                    .to_lowercase()
                    .contains(&q)
                || i18n::prompt_scope_label(p.scope_kind, locale)
                    .to_lowercase()
                    .contains(&q)
        })
        .collect()
}

/// Master sidebar for the Prompts section.
pub fn render_prompts_sidebar(
    snap: ManagementSnapshot,
    local: PromptsLocalState,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let total_count = snap.prompts.prompts.len();
    let b_new = bridge.clone();

    let header = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .min_w(px(0.0))
                .child(
                    text(locale.tr("Prompts", "提示词", "提示詞"))
                        .text_size(px(14.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg)
                        .truncate(),
                )
                .children(
                    (total_count > 0).then(|| muted_pill(total_count.to_string(), true, theme)),
                ),
        )
        .child(secondary_btn(
            locale.tr("New", "新建", "新增"),
            Some(icons::plus()),
            false,
            false,
            28.0,
            theme,
            move || b_new.send(ManagementCommand::NewPrompt),
        ));

    let search = search_bar(
        local.sidebar_search,
        locale.tr("Search prompts", "搜索提示词", "搜尋提示詞"),
        false,
        32.0,
        theme,
        move |val| local.sidebar_search.set(val),
    );

    let list = dynamic(move || {
        let query = local.sidebar_search.get();
        let prompts = &snap.prompts;
        if prompts.loading && prompts.prompts.is_empty() {
            return resource_sidebar_skeleton(5, theme);
        }
        let filtered = filter_prompts(&prompts.prompts, &query, locale);
        if filtered.is_empty() {
            let desc = if query.trim().is_empty() {
                locale.tr(
                    "Create reusable prompts to insert quickly from the composer's / menu.",
                    "创建可复用提示词，在输入框输入 / 即可快速插入。",
                    "建立可重複使用提示詞，在輸入框輸入 / 即可快速插入。",
                )
            } else {
                locale.tr(
                    "No prompts match the current filter.",
                    "没有匹配当前搜索词的提示词。",
                    "沒有符合目前搜尋詞的提示詞。",
                )
            };
            return empty_state(
                icons::file_text(),
                locale.tr("No prompts yet", "暂无提示词", "暫無提示詞"),
                Some(desc.to_string()),
                None,
                theme,
            );
        }

        let mut col = view().w_full().flex_col().gap(px(2.0));
        for prompt in filtered {
            let id = prompt.id.as_str().to_string();
            let is_selected = prompts.selected_id.as_deref() == Some(id.as_str());
            let enabled = matches!(prompt.status, PromptStatus::Enabled);
            let preview = prompt_body_preview(&prompt.body);
            let b_sel = bridge.clone();
            let id_click = id.clone();

            col = col.child(resource_sidebar_row(
                prompt.display_name.clone(),
                preview,
                None,
                icons::file_text(),
                enabled,
                is_selected,
                &[],
                &[],
                theme,
                move || {
                    if !is_selected {
                        b_sel.send(ManagementCommand::SelectPrompt {
                            id: id_click.clone(),
                        });
                    }
                },
            ));
        }
        col.into_element()
    });

    view()
        .size_full()
        .flex_col()
        .min_h(px(0.0))
        .bg(theme.sidebar_bg)
        .border_r_1()
        .border_color(theme.divider_border)
        .p(px(14.0))
        .gap(px(10.0))
        .child(header)
        .child(search)
        .child(scroll().flex_1().min_h(px(0.0)).w_full().child(list))
        .into_element()
}

/// Full-height centered Markdown Prompt writing workbench with unified top toolbar.
pub fn render_prompts_detail(
    snap: ManagementSnapshot,
    local: PromptsLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let busy = snap.prompts.busy_action.is_some();
    let selected = snap
        .prompts
        .selected_id
        .as_deref()
        .and_then(|id| snap.prompts.prompts.iter().find(|p| p.id.as_str() == id))
        .cloned();
    let is_editing = selected.is_some();

    let saved_for_name = selected.clone();
    let saved_for_body = selected.clone();
    let b_dirty_name = bridge.clone();
    let b_dirty_body = bridge.clone();

    let update_dirty =
        move |saved: Option<&Prompt>, name: &str, body: &str, b: &Arc<ManagementBridge>| {
            let next = prompt_draft_differs_from(saved, name, body, locale);
            if local.dirty.get_untracked() != next {
                local.dirty.set(next);
                b.send(ManagementCommand::SetPromptDirty { dirty: next });
            }
        };

    let dirty_badge = dynamic(move || {
        if local.dirty.get() {
            status_badge(locale.tr("Unsaved", "未保存", "未儲存"), theme.warning).into_element()
        } else {
            view().size(px(0.0)).into_element()
        }
    });

    let mut meta_row = view()
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap(px(6.0))
        .child(
            text(locale.tr("Prompt", "提示词", "提示詞"))
                .text_size(px(17.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg),
        );

    if let Some(prompt) = &selected {
        let tone = match prompt.status {
            PromptStatus::Enabled => theme.success,
            PromptStatus::Disabled | PromptStatus::Archived => theme.fg_muted,
        };
        meta_row = meta_row
            .child(status_pill(
                i18n::prompt_status_label(prompt.status, locale),
                tone,
                true,
                theme,
            ))
            .child(muted_pill(
                i18n::prompt_kind_label(prompt.kind, locale),
                false,
                theme,
            ))
            .child(muted_pill(
                i18n::prompt_scope_label(prompt.scope_kind, locale),
                false,
                theme,
            ));
    } else {
        meta_row = meta_row.child(muted_pill(
            locale.tr("New draft", "新建草稿", "新增草稿"),
            false,
            theme,
        ));
    }
    meta_row = meta_row.child(dirty_badge);

    // Unified top toolbar consolidating status toggle, delete, cancel, and save/create
    let b_cancel = bridge.clone();
    let b_save = bridge.clone();
    let b_shortcut = bridge.clone();

    let mut toolbar_actions = view()
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap(px(6.0))
        .flex_shrink_0();

    if let Some(prompt) = &selected {
        let next_status = if prompt.status == PromptStatus::Enabled {
            PromptStatus::Disabled
        } else {
            PromptStatus::Enabled
        };
        let toggle_label = if prompt.status == PromptStatus::Enabled {
            locale.tr("Disable", "停用", "停用")
        } else {
            locale.tr("Enable", "启用", "啟用")
        };
        let id_status = prompt.id.as_str().to_string();
        let b_status = bridge.clone();
        let id_del = prompt.id.as_str().to_string();
        let name_del = prompt.display_name.clone();

        toolbar_actions = toolbar_actions
            .child(secondary_btn(
                toggle_label,
                None,
                busy,
                false,
                28.0,
                theme,
                move || {
                    b_status.send(ManagementCommand::SetPromptStatus {
                        id: id_status.clone(),
                        status: next_status,
                    });
                },
            ))
            .child(danger_btn(
                locale.tr("Delete", "删除", "刪除"),
                None,
                false,
                busy,
                28.0,
                theme,
                move || {
                    confirm_modal.set(Some(ConfirmModalState::DeletePrompt {
                        id: id_del.clone(),
                        name: name_del.clone(),
                    }));
                },
            ))
            .child(
                view()
                    .w(px(1.0))
                    .h(px(16.0))
                    .mx(px(2.0))
                    .bg(theme.divider_border)
                    .flex_shrink_0(),
            )
            .child(secondary_btn(
                locale.tr("Cancel", "取消", "取消"),
                None,
                busy,
                false,
                28.0,
                theme,
                move || b_cancel.send(ManagementCommand::NewPrompt),
            ));
    }

    toolbar_actions = toolbar_actions.child(accent_cta_btn(
        if is_editing {
            locale.tr("Save", "保存", "儲存")
        } else {
            locale.tr("Create", "创建", "建立")
        },
        None,
        busy,
        28.0,
        theme,
        move || {
            b_save.send(ManagementCommand::SavePrompt {
                selected_id: local.draft_selected_id.get_untracked(),
                name: local.draft_name.get_untracked(),
                body: local.draft_body.get_untracked(),
            });
        },
    ));

    let toolbar = view()
        .w_full()
        .flex_shrink_0()
        .bg(theme.canvas_bg)
        .border_b_1()
        .border_color(theme.divider_border)
        .child(centered_stage(
            PROMPT_WRITING_STAGE_MAX_WIDTH,
            24.0,
            view()
                .w_full()
                .pt(px(18.0))
                .pb(px(14.0))
                .flex_col()
                .gap(px(6.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .flex_wrap()
                        .gap(px(12.0))
                        .child(view().flex_1().min_w(px(220.0)).child(meta_row))
                        .child(toolbar_actions),
                )
                .child(
                    text(locale.tr(
                        "Reusable prompts that the composer's / menu inserts as quick phrases.",
                        "可在对话输入框中通过 / 菜单快速插入的可复用提示词。",
                        "可在對話輸入框中透過 / 選單快速插入的可重複使用提示詞。",
                    ))
                    .text_size(px(12.0))
                    .line_height(px(17.0))
                    .text_color(theme.fg_muted),
                ),
        ));

    let name_field = view()
        .w_full()
        .flex_shrink_0()
        .flex_col()
        .gap(px(6.0))
        .child(
            text(locale.tr("Name", "名称", "名稱"))
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg),
        )
        .child(text_field(
            move || local.draft_name.get(),
            locale.tr("Reusable prompt", "可复用提示词", "可重複使用提示詞"),
            false,
            false,
            false,
            None,
            theme,
            move |val| {
                local.draft_name.set(val.clone());
                let body = local.draft_body.get_untracked();
                update_dirty(saved_for_name.as_ref(), &val, &body, &b_dirty_name);
            },
        ));

    // Full remaining viewport height Markdown editor inside the 880px writing canvas
    let body_editor = view()
        .flex_1()
        .min_h(px(180.0))
        .w_full()
        .flex_col()
        .gap(px(6.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text(locale.tr(
                        "Prompt body (Markdown)",
                        "提示词正文（Markdown）",
                        "提示詞正文（Markdown）",
                    ))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(keycap(
                            if cfg!(target_os = "macos") {
                                "⌘S"
                            } else {
                                "Ctrl+S"
                            },
                            theme,
                        ))
                        .child(
                            text(locale.tr("Save", "保存", "儲存"))
                                .text_size(px(11.0))
                                .text_color(theme.fg_muted),
                        ),
                ),
        )
        .child(
            view()
                .flex_1()
                .min_h(px(160.0))
                .w_full()
                .rounded(px(10.0))
                .bg(theme.card_surface)
                .border_1()
                .border_color(theme.card_border)
                .p(px(14.0))
                .child(
                    input()
                        .multiline(true)
                        .value(move || local.draft_body.get())
                        .placeholder(locale.tr(
                            "Write reusable prompt instructions in Markdown",
                            "在此使用 Markdown 编写可复用提示词正文",
                            "在此使用 Markdown 編寫可重複使用提示詞正文",
                        ))
                        .placeholder_color(theme.fg_muted)
                        .caret_color(theme.primary)
                        .font_family(SharedString::from("monospace"))
                        .text_size(px(13.0))
                        .line_height(px(21.0))
                        .text_color(theme.fg)
                        .size_full()
                        .on_change(move |v: &str| {
                            let val = v.to_string();
                            local.draft_body.set(val.clone());
                            let name = local.draft_name.get_untracked();
                            update_dirty(saved_for_body.as_ref(), &name, &val, &b_dirty_body);
                        }),
                ),
        );

    // Scoped Cmd/Ctrl+S save shortcut active even while focused inside text inputs.
    let save_keybinding = dynamic(move || {
        let b = b_shortcut.clone();
        on_key_with(
            "mod+s",
            KeyOptions {
                when: When::Always,
                over_focused: OverFocused::Always,
                repeat: false,
                pass_through: false,
                ..Default::default()
            },
            move |_| {
                b.send(ManagementCommand::SavePrompt {
                    selected_id: local.draft_selected_id.get_untracked(),
                    name: local.draft_name.get_untracked(),
                    body: local.draft_body.get_untracked(),
                });
            },
        );
        view()
            .absolute()
            .size(px(0.0))
            .pointer_events(PointerEvents::None)
            .into_element()
    });

    view()
        .size_full()
        .flex_col()
        .min_h(px(0.0))
        .min_w(px(0.0))
        .bg(theme.canvas_bg)
        .child(save_keybinding)
        .child(toolbar)
        .child(centered_full_height_stage(
            PROMPT_WRITING_STAGE_MAX_WIDTH,
            24.0,
            view()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .pt(px(18.0))
                .pb(px(22.0))
                .flex_col()
                .gap(px(14.0))
                .child(name_field)
                .child(body_editor),
        ))
        .into_element()
}
