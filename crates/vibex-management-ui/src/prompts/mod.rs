//! Unified full-canvas Prompts workspace: 1120px centered overview grid with
//! compact header, status filter/search dock, and precision prompt cards,
//! drilling cleanly into a 900px centered full-height Markdown writing studio
//! with sticky breadcrumb toolbar, Cmd/Ctrl+S shortcut, and dirty-state guard.

use std::sync::Arc;

use nsh_base::input;
use nsh_core::{
    keymap::{OverFocused, When},
    prelude::*,
};
use vibex_core::{Prompt, PromptStatus};
use vibex_nsh_ui::{
    NshLocale, NshTheme, SegmentItem, accent_cta_btn, bind_card_grid_reveal_slot, card_grid,
    card_grid_columns, centered_stage, danger_btn, empty_state, icons, keycap, muted_pill,
    search_bar, secondary_btn, segmented_control, status_badge, status_pill, text_field,
    toggle_switch, workbench_breadcrumb_bar,
};

use crate::{
    bridge::{
        ManagementBridge, ManagementCommand, ManagementSnapshot, prompt_body_preview,
        prompt_draft_differs_from,
    },
    i18n,
    overlays::ConfirmModalState,
    shared::{
        PROMPT_WRITING_STAGE_MAX_WIDTH, STAGE_HORIZONTAL_PADDING, WORKBENCH_STAGE_MAX_WIDTH,
        card_footer_meta_text, card_summary_text, catalog_card_frame, catalog_card_skeleton,
        centered_full_height_stage, resource_mark_slot, reveal_block, workbench_section_header,
        workbench_toolbar_dock,
    },
};

/// Local NSH Signals owned by the Prompts workspace so typing stays
/// zero-latency and IME-safe, notifying the host only when `dirty` flips.
#[derive(Clone, Copy)]
pub struct PromptsLocalState {
    pub editor_open: Signal<bool>,
    /// `0` = All, `1` = Enabled, `2` = Disabled
    pub status_filter: Signal<usize>,
    pub sidebar_search: Signal<String>,
    pub editor_nonce: Signal<u64>,
    pub draft_selected_id: Signal<Option<String>>,
    pub draft_name: Signal<String>,
    pub draft_body: Signal<String>,
    pub dirty: Signal<bool>,
    /// Authoritative host dirty flag mirrored from `PromptsSlice::dirty`.
    pub host_dirty: Signal<bool>,
    /// Last processed `PromptsSlice::pending_discard_nonce`.
    pub pending_discard_nonce: Signal<u64>,
}

impl PromptsLocalState {
    pub fn init() -> Self {
        Self {
            editor_open: signal(false),
            status_filter: signal(0),
            sidebar_search: signal(String::new()),
            editor_nonce: signal(0),
            draft_selected_id: signal(None),
            draft_name: signal(String::new()),
            draft_body: signal(String::new()),
            dirty: signal(false),
            host_dirty: signal(false),
            pending_discard_nonce: signal(0),
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty.get() || self.host_dirty.get()
    }

    pub fn is_dirty_untracked(&self) -> bool {
        self.dirty.get_untracked() || self.host_dirty.get_untracked()
    }

    pub fn open_prompt_draft(&self, prompt: &Prompt) {
        self.draft_selected_id
            .set(Some(prompt.id.as_str().to_string()));
        self.draft_name.set(prompt.display_name.clone());
        self.draft_body.set(prompt.body.clone());
        self.dirty.set(false);
        self.host_dirty.set(false);
        self.editor_open.set(true);
    }

    pub fn open_new_prompt_draft(&self) {
        self.draft_selected_id.set(None);
        self.draft_name.set(String::new());
        self.draft_body.set(String::new());
        self.dirty.set(false);
        self.host_dirty.set(false);
        self.editor_open.set(true);
    }

    pub fn discard_draft(&self) {
        self.dirty.set(false);
        self.host_dirty.set(false);
        self.editor_open.set(false);
    }

    /// Resolve the `(prompt_id, display_name)` of the prompt currently holding
    /// an active or unsaved draft so confirmation dialogs can name it directly.
    pub fn active_prompt_identity(
        &self,
        snap: &ManagementSnapshot,
    ) -> (Option<String>, Option<String>) {
        let selected_id = self
            .draft_selected_id
            .get_untracked()
            .or_else(|| snap.prompts.selected_id.clone());
        let saved_name = selected_id.as_deref().and_then(|id| {
            snap.prompts
                .prompts
                .iter()
                .find(|p| p.id.as_str() == id)
                .map(|p| p.display_name.trim().to_string())
                .filter(|name| !name.is_empty())
        });
        let draft_name = {
            let current = self.draft_name.get_untracked();
            let trimmed = current.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        };
        (selected_id, saved_name.or(draft_name))
    }

    pub fn sync_from_snapshot(&self, snap: &ManagementSnapshot) {
        let prompts = &snap.prompts;
        if self.host_dirty.get_untracked() != prompts.dirty {
            self.host_dirty.set(prompts.dirty);
        }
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

/// Live-snapshot full-canvas Prompts workbench router (overview grid → writing
/// studio). Keeps the writing studio inputs stably mounted across host snapshot
/// updates so typing, IME composition, and dirty transitions never lose focus.
#[allow(clippy::too_many_arguments)]
pub fn render_prompts_workbench_live(
    snap_sig: Signal<Arc<ManagementSnapshot>>,
    local: PromptsLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    root_width: Signal<f32>,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    dynamic(move || {
        if local.editor_open.get() {
            return render_prompts_detail(
                snap_sig,
                local,
                confirm_modal,
                locale,
                theme,
                bridge.clone(),
            );
        }
        let snap = snap_sig.get();
        let workbench_width = root_width.get().max(0.0);
        render_prompts_overview_with_width(snap, local, workbench_width, theme, bridge.clone())
    })
    .into_element()
}

/// Full-canvas Prompts overview grid matching Agents, Providers, MCP, and Skills.
pub fn render_prompts_sidebar(
    snap: Arc<ManagementSnapshot>,
    local: PromptsLocalState,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    render_prompts_overview_with_width(snap, local, WORKBENCH_STAGE_MAX_WIDTH, theme, bridge)
}

fn render_prompts_overview_with_width(
    snap: Arc<ManagementSnapshot>,
    local: PromptsLocalState,
    workbench_width: f32,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let total_count = snap.prompts.prompts.len();
    let enabled_count = snap
        .prompts
        .prompts
        .iter()
        .filter(|p| matches!(p.status, PromptStatus::Enabled))
        .count();
    let busy = snap.prompts.busy_action.is_some();

    let grid_inner_width =
        (workbench_width.min(WORKBENCH_STAGE_MAX_WIDTH) - STAGE_HORIZONTAL_PADDING * 2.0).max(0.0);
    let columns = card_grid_columns(grid_inner_width);

    let summary = Some(if total_count > 0 {
        locale.tr_fmt(
            "{enabled} enabled · type / in composer to insert",
            "已启用 {enabled} 条 · 在输入框键入 / 快速插入",
            "已啟用 {enabled} 條 · 在輸入框鍵入 / 快速插入",
            &[("enabled", enabled_count.to_string())],
        )
    } else {
        locale
            .tr(
                "Reusable prompt templates inserted from the composer / menu",
                "可在输入框通过 / 菜单快速插入的可复用提示词库",
                "可在輸入框透過 / 選單快速插入的可重複使用提示詞庫",
            )
            .to_string()
    });

    let b_new = bridge.clone();
    let header_row = workbench_section_header(
        locale.tr("Prompts", "提示词", "提示詞"),
        summary,
        vec![accent_cta_btn(
            locale.tr("New prompt", "新建提示词", "新增提示詞"),
            Some(icons::plus()),
            busy,
            30.0,
            theme,
            move || {
                local.open_new_prompt_draft();
                b_new.send(ManagementCommand::NewPrompt);
            },
        )],
        theme,
    );

    let search = view().w(px(252.0)).flex_shrink_0().child(search_bar(
        local.sidebar_search,
        locale.tr("Search prompts", "搜索提示词", "搜尋提示詞"),
        false,
        32.0,
        theme,
        move |val| local.sidebar_search.set(val),
    ));

    let disabled_count = total_count.saturating_sub(enabled_count);
    let toolbar_dock = dynamic(move || {
        let active_filter = local.status_filter.get();
        let switcher = segmented_control(
            vec![
                SegmentItem::text(locale.tr("All", "全部", "全部")),
                SegmentItem::text(if enabled_count > 0 {
                    format!(
                        "{} {}",
                        locale.tr("Enabled", "已启用", "已啟用"),
                        enabled_count
                    )
                } else {
                    locale.tr("Enabled", "已启用", "已啟用").to_string()
                }),
                SegmentItem::text(if disabled_count > 0 {
                    format!(
                        "{} {}",
                        locale.tr("Disabled", "已停用", "已停用"),
                        disabled_count
                    )
                } else {
                    locale.tr("Disabled", "已停用", "已停用").to_string()
                }),
            ],
            active_filter,
            false,
            32.0,
            false,
            theme,
            move |idx| local.status_filter.set(idx),
        );

        workbench_toolbar_dock(switcher, search.clone().into_element())
    });

    let snap_for_grid = snap;
    let bridge_for_grid = bridge;
    let grid_body = dynamic(move || {
        let query = local.sidebar_search.get();
        let status_filter = local.status_filter.get();
        let prompts = &snap_for_grid.prompts;

        if prompts.loading && prompts.prompts.is_empty() {
            let skeletons: Vec<AnyElement> = (0..6).map(|_| catalog_card_skeleton(theme)).collect();
            return card_grid(skeletons, columns, 16.0).into_element();
        }

        let filtered: Vec<&Prompt> = filter_prompts(&prompts.prompts, &query, locale)
            .into_iter()
            .filter(|p| match status_filter {
                1 => matches!(p.status, PromptStatus::Enabled),
                2 => !matches!(p.status, PromptStatus::Enabled),
                _ => true,
            })
            .collect();

        if filtered.is_empty() {
            if prompts.prompts.is_empty() {
                let b_create = bridge_for_grid.clone();
                return reveal_block(
                    empty_state(
                        icons::file_text(),
                        locale.tr("No prompts yet", "暂无提示词", "暫無提示詞"),
                        Some(
                            locale
                                .tr(
                                    "Create reusable prompts to insert quickly from the composer's / menu.",
                                    "创建可复用提示词，在输入框输入 / 即可快速插入。",
                                    "建立可重複使用提示詞，在輸入框輸入 / 即可快速插入。",
                                )
                                .to_string(),
                        ),
                        Some(accent_cta_btn(
                            locale.tr("New prompt", "新建提示词", "新增提示詞"),
                            Some(icons::plus()),
                            busy,
                            30.0,
                            theme,
                            move || {
                                local.open_new_prompt_draft();
                                b_create.send(ManagementCommand::NewPrompt);
                            },
                        )),
                        theme,
                    ),
                    2,
                );
            }

            return reveal_block(
                empty_state(
                    icons::file_text(),
                    locale.tr(
                        "No matching prompts",
                        "未找到匹配的提示词",
                        "找不到符合的提示詞",
                    ),
                    Some(
                        locale
                            .tr(
                                "Try another search query or reset the status filter.",
                                "请尝试其他搜索词或重置状态筛选。",
                                "請嘗試其他搜尋詞或重設狀態篩選。",
                            )
                            .to_string(),
                    ),
                    Some(secondary_btn(
                        locale.tr("Reset filters", "重置筛选", "重設篩選"),
                        None,
                        false,
                        false,
                        30.0,
                        theme,
                        move || {
                            local.sidebar_search.set(String::new());
                            local.status_filter.set(0);
                        },
                    )),
                    theme,
                ),
                2,
            );
        }

        let unsaved_prompt_id = if local.is_dirty() {
            local
                .draft_selected_id
                .get()
                .or_else(|| snap_for_grid.prompts.selected_id.clone())
        } else {
            None
        };

        let cards: Vec<AnyElement> = filtered
            .into_iter()
            .map(|prompt| {
                let id = prompt.id.as_str().to_string();
                let enabled = matches!(prompt.status, PromptStatus::Enabled);
                let preview = prompt_body_preview(&prompt.body);
                let preview_empty = preview.trim().is_empty();
                let body = card_summary_text(
                    if preview_empty {
                        locale.tr(
                            "Empty prompt body. Click to start writing in Markdown.",
                            "暂无正文内容，点击进入 Markdown 编辑视图。",
                            "暫無正文內容，點擊進入 Markdown 編輯檢視。",
                        )
                    } else {
                        preview.as_str()
                    },
                    preview_empty,
                    theme,
                );

                let status_dot = view()
                    .size(px(6.5))
                    .rounded_full()
                    .flex_shrink_0()
                    .bg(if enabled {
                        theme.success
                    } else {
                        theme.fg_muted
                    })
                    .into_element();

                let unsaved_badge =
                    (unsaved_prompt_id.as_deref() == Some(id.as_str())).then(|| {
                        status_badge(locale.tr("Unsaved", "未保存", "未儲存"), theme.warning)
                            .into_element()
                    });

                let footer_meta = card_footer_meta_text(
                    format!(
                        "{} · {}",
                        i18n::prompt_scope_label(prompt.scope_kind, locale),
                        i18n::prompt_kind_label(prompt.kind, locale),
                    ),
                    false,
                    None,
                    theme,
                );

                let id_status = id.clone();
                let next_status = if enabled {
                    PromptStatus::Disabled
                } else {
                    PromptStatus::Enabled
                };
                let b_status = bridge_for_grid.clone();
                let trailing_action = toggle_switch(enabled, busy, theme, move || {
                    b_status.send(ManagementCommand::SetPromptStatus {
                        id: id_status.clone(),
                        status: next_status,
                    });
                });

                let icon = resource_mark_slot(None, icons::file_text(), 36.0, theme).into_element();
                let b_sel = bridge_for_grid.clone();
                let prompt_for_open = prompt.clone();
                let id_open = id;

                catalog_card_frame(
                    icon,
                    prompt.display_name.clone(),
                    Some(status_dot),
                    None,
                    unsaved_badge,
                    body,
                    footer_meta,
                    trailing_action,
                    theme,
                    move || {
                        let resuming_unsaved = local.is_dirty_untracked()
                            && local.draft_selected_id.get_untracked().as_deref()
                                == Some(id_open.as_str());
                        if resuming_unsaved {
                            local.editor_open.set(true);
                        } else {
                            local.open_prompt_draft(&prompt_for_open);
                            b_sel.send(ManagementCommand::SelectPrompt {
                                id: id_open.clone(),
                            });
                        }
                    },
                )
            })
            .collect();

        card_grid(cards, columns, 16.0).into_element()
    });

    let stage = view()
        .w_full()
        .pt(px(22.0))
        .pb(px(48.0))
        .flex_col()
        .gap(px(16.0))
        .child(header_row)
        .child(toolbar_dock)
        .child(view().w_full().pt(px(2.0)).child(grid_body));

    scroll()
        .size_full()
        .min_h(px(0.0))
        .min_w(px(0.0))
        .child(centered_stage(
            WORKBENCH_STAGE_MAX_WIDTH,
            STAGE_HORIZONTAL_PADDING,
            stage,
        ))
        .into_element()
}

/// Full-height centered Markdown Prompt writing workbench with sticky
/// breadcrumb top toolbar.
pub fn render_prompts_detail(
    snap_sig: Signal<Arc<ManagementSnapshot>>,
    local: PromptsLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let b_dirty_name = bridge.clone();
    let b_dirty_body = bridge.clone();
    let b_toolbar = bridge.clone();
    let b_shortcut = bridge;

    let update_dirty = move |name: &str, body: &str, b: &Arc<ManagementBridge>| {
        let selected_id = local.draft_selected_id.get_untracked();
        let saved = snap_sig.with_untracked(|snap| {
            selected_id
                .as_deref()
                .and_then(|id| snap.prompts.prompts.iter().find(|p| p.id.as_str() == id))
                .cloned()
        });
        let next = prompt_draft_differs_from(saved.as_ref(), name, body, locale);
        if local.dirty.get_untracked() != next || local.host_dirty.get_untracked() != next {
            local.dirty.set(next);
            local.host_dirty.set(next);
            b.send(ManagementCommand::SetPromptDirty { dirty: next });
        }
    };

    let toolbar = view().w_full().flex_shrink_0().child(dynamic(move || {
        let snap = snap_sig.get();
        let busy = snap.prompts.busy_action.is_some();
        let active_id = local
            .draft_selected_id
            .get()
            .or_else(|| snap.prompts.selected_id.clone());
        let selected = active_id
            .as_deref()
            .and_then(|id| snap.prompts.prompts.iter().find(|p| p.id.as_str() == id))
            .cloned();
        let is_editing = selected.is_some();

        let dirty_badge = dynamic(move || {
            if local.is_dirty() {
                status_badge(locale.tr("Unsaved", "未保存", "未儲存"), theme.warning).into_element()
            } else {
                view().size(px(0.0)).into_element()
            }
        });

        let current_title = selected
            .as_ref()
            .map(|p| p.display_name.clone())
            .unwrap_or_else(|| {
                locale
                    .tr("New prompt", "新建提示词", "新增提示詞")
                    .to_string()
            });

        let mut toolbar_actions: Vec<AnyElement> = Vec::new();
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
            let b_status = b_toolbar.clone();
            let id_del = prompt.id.as_str().to_string();
            let name_del = prompt.display_name.clone();

            toolbar_actions.push(secondary_btn(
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
            ));
            toolbar_actions.push(danger_btn(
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
            ));
        }

        let b_save = b_toolbar.clone();
        toolbar_actions.push(accent_cta_btn(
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

        let b_back = b_toolbar.clone();
        let prompt_name_back = selected
            .as_ref()
            .map(|p| p.display_name.trim().to_string())
            .filter(|name| !name.is_empty());

        workbench_breadcrumb_bar(
            locale.tr("Prompts", "提示词", "提示詞"),
            current_title,
            Some(dirty_badge.into_element()),
            toolbar_actions,
            WORKBENCH_STAGE_MAX_WIDTH,
            STAGE_HORIZONTAL_PADDING,
            theme,
            move || {
                if local.is_dirty_untracked() {
                    let prompt_name = prompt_name_back.clone().or_else(|| {
                        let current = local.draft_name.get_untracked();
                        let trimmed = current.trim();
                        (!trimmed.is_empty()).then(|| trimmed.to_string())
                    });
                    confirm_modal.set(Some(ConfirmModalState::DiscardPromptBackToList {
                        prompt_name,
                    }));
                } else {
                    local.discard_draft();
                    b_back.send(ManagementCommand::SetPromptDirty { dirty: false });
                }
            },
        )
    }));

    let meta_row = view().w_full().flex_shrink_0().child(dynamic(move || {
        let snap = snap_sig.get();
        let active_id = local
            .draft_selected_id
            .get()
            .or_else(|| snap.prompts.selected_id.clone());
        let selected = active_id
            .as_deref()
            .and_then(|id| snap.prompts.prompts.iter().find(|p| p.id.as_str() == id))
            .cloned();

        let mut row = view()
            .w_full()
            .flex_row()
            .items_center()
            .flex_wrap()
            .gap(px(6.0));
        if let Some(prompt) = &selected {
            let tone = match prompt.status {
                PromptStatus::Enabled => theme.success,
                PromptStatus::Disabled | PromptStatus::Archived => theme.fg_muted,
            };
            row = row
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
            row = row.child(muted_pill(
                locale.tr("New draft", "新建草稿", "新增草稿"),
                false,
                theme,
            ));
        }
        row.child(
            text(locale.tr(
                "Inserted via / in the session composer.",
                "可在会话输入框通过 / 快捷插入。",
                "可在工作階段輸入框透過 / 快速插入。",
            ))
            .text_size(px(12.0))
            .text_color(theme.fg_muted),
        )
        .into_element()
    }));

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
                update_dirty(&val, &body, &b_dirty_name);
            },
        ));

    // Full remaining viewport height Markdown editor inside the 900px writing canvas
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
                .rounded(px(12.0))
                .bg(theme.card_surface)
                .border_1()
                .border_color(theme.card_border)
                .p(px(16.0))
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
                        .caret_color(theme.info)
                        .font_family(SharedString::from("monospace"))
                        .text_size(px(13.0))
                        .line_height(px(21.0))
                        .text_color(theme.fg)
                        .size_full()
                        .on_change(move |v: &str| {
                            let val = v.to_string();
                            local.draft_body.set(val.clone());
                            let name = local.draft_name.get_untracked();
                            update_dirty(&name, &val, &b_dirty_body);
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
        .child(bind_card_grid_reveal_slot(toolbar, 0))
        .child(centered_full_height_stage(
            PROMPT_WRITING_STAGE_MAX_WIDTH,
            STAGE_HORIZONTAL_PADDING,
            bind_card_grid_reveal_slot(
                view()
                    .flex_1()
                    .min_h(px(0.0))
                    .w_full()
                    .pt(px(18.0))
                    .pb(px(24.0))
                    .flex_col()
                    .gap(px(14.0))
                    .child(meta_row)
                    .child(name_field)
                    .child(body_editor),
                1,
            ),
        ))
        .into_element()
}
