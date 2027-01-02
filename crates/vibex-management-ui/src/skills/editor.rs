//! Centered Create / Edit Skill form (Name, Description, SKILL.md body).

use std::sync::Arc;

use nsh_core::prelude::*;
use vibex_nsh_ui::{
    NshLocale, NshTheme, accent_cta_btn, callout_banner, centered_stage, icons, multiline_field,
    secondary_btn, section_card, status_badge, text_field, workbench_breadcrumb_bar,
};

use crate::{
    bridge::{ManagementBridge, ManagementCommand, ManagementSnapshot, SkillEditorSubmit},
    overlays::ConfirmModalState,
    shared::{DETAIL_STAGE_MAX_WIDTH, STAGE_HORIZONTAL_PADDING},
    skills::SkillsLocalState,
};

/// Live-snapshot Skill editor that keeps all form inputs stably mounted across
/// background snapshot updates so writing `SKILL.md` never loses focus or IME.
pub fn render_skill_editor_live(
    snap_sig: Signal<Arc<ManagementSnapshot>>,
    local: SkillsLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let busy_fn = move || snap_sig.get().skills.busy_action.is_some();
    let name_lookup = move || snap_sig.with_untracked(|snap| local.active_editor_name(snap));
    render_skill_editor_inner(
        busy_fn,
        name_lookup,
        local,
        confirm_modal,
        locale,
        theme,
        bridge,
    )
}

pub fn render_skill_editor(
    snap: &ManagementSnapshot,
    local: SkillsLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let busy = snap.skills.busy_action.is_some();
    let snap_owned = snap.clone();
    render_skill_editor_inner(
        move || busy,
        move || local.active_editor_name(&snap_owned),
        local,
        confirm_modal,
        locale,
        theme,
        bridge,
    )
}

#[allow(clippy::too_many_arguments)]
fn render_skill_editor_inner(
    is_busy: impl Fn() -> bool + Copy + 'static,
    resolve_name: impl Fn() -> Option<String> + Clone + 'static,
    local: SkillsLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let b_back = bridge.clone();
    let name_for_back = resolve_name.clone();
    let header = view().w_full().flex_shrink_0().child(dynamic(move || {
        let is_edit = local.draft_editing_id.get().is_some();
        let title = if is_edit {
            locale.tr("Edit Skill", "编辑 Skill", "編輯 Skill")
        } else {
            locale.tr("New Skill", "新建 Skill", "新增 Skill")
        };
        let dirty_badge = dynamic(move || {
            if local.is_dirty() {
                status_badge(locale.tr("Unsaved", "未保存", "未儲存"), theme.warning).into_element()
            } else {
                view().size(px(0.0)).into_element()
            }
        });
        let b_close = b_back.clone();
        let name_cb = name_for_back.clone();
        workbench_breadcrumb_bar(
            locale.tr("Skills", "Skills", "Skills"),
            title,
            Some(dirty_badge.into_element()),
            Vec::new(),
            DETAIL_STAGE_MAX_WIDTH,
            STAGE_HORIZONTAL_PADDING,
            theme,
            move || {
                if local.is_dirty_untracked() {
                    confirm_modal.set(Some(ConfirmModalState::DiscardSkillEditor {
                        name: name_cb(),
                    }));
                } else {
                    local.discard_draft();
                    b_close.send(ManagementCommand::CloseSkillEditor);
                }
            },
        )
    }));

    let error_slot = dynamic(move || {
        if let Some(err) = local.draft_error.get() {
            callout_banner(icons::alert_triangle(), err, theme.danger, None, theme)
        } else {
            view().size(px(0.0)).into_element()
        }
    });

    let b_name = bridge.clone();
    let b_desc = bridge.clone();
    let b_body = bridge.clone();
    let form_card = section_card(
        Some(locale.tr("Skill definition", "Skill 定义", "Skill 定義")),
        Some(locale.tr(
            "Define the Skill name, short summary, and Markdown instructions (SKILL.md).",
            "设置 Skill 名称、简介与完整的 Markdown 指令正文（SKILL.md）。",
            "設定 Skill 名稱、簡介與完整的 Markdown 指令正文（SKILL.md）。",
        )),
        None,
        vec![
            view()
                .w_full()
                .flex_col()
                .gap(px(5.0))
                .child(
                    text(locale.tr("Name", "名称", "名稱"))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg),
                )
                .child(text_field(
                    move || local.draft_name.get(),
                    locale.tr(
                        "e.g. Code Review Checklist",
                        "例如：代码审查清单",
                        "例如：程式碼審查清單",
                    ),
                    false,
                    false,
                    false,
                    None,
                    theme,
                    move |v| {
                        local.draft_name.set(v);
                        local.draft_error.set(None);
                        local.sync_dirty(&b_name);
                    },
                ))
                .into_element(),
            view()
                .w_full()
                .flex_col()
                .gap(px(5.0))
                .child(
                    text(locale.tr("Description", "描述", "描述"))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg),
                )
                .child(text_field(
                    move || local.draft_description.get(),
                    locale.tr(
                        "When should agents trigger this Skill?",
                        "说明 Agent 何时应启用该 Skill",
                        "說明 Agent 何時應啟用該 Skill",
                    ),
                    false,
                    false,
                    false,
                    None,
                    theme,
                    move |v| {
                        local.draft_description.set(v);
                        local.sync_dirty(&b_desc);
                    },
                ))
                .into_element(),
            view()
                .w_full()
                .flex_col()
                .gap(px(5.0))
                .child(
                    text(locale.tr(
                        "Instructions (SKILL.md)",
                        "指令正文（SKILL.md）",
                        "指令正文（SKILL.md）",
                    ))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg),
                )
                .child(multiline_field(
                    move || local.draft_body.get(),
                    locale.tr(
                        "# Skill instructions\n\nDescribe the workflow, rules, and examples",
                        "# 技能说明\n\n在此编写工作流、规则与示例",
                        "# 技能說明\n\n在此編寫工作流、規則與範例",
                    ),
                    true,
                    260.0,
                    false,
                    theme,
                    move |v| {
                        local.draft_body.set(v);
                        local.sync_dirty(&b_body);
                    },
                ))
                .into_element(),
        ],
        theme,
    );

    let b_cancel = bridge.clone();
    let b_save = bridge;
    let name_for_cancel = resolve_name;
    let save_button = dynamic(move || {
        let busy = is_busy();
        let b = b_save.clone();
        accent_cta_btn(
            locale.tr("Save", "保存", "儲存"),
            None,
            busy,
            32.0,
            theme,
            move || {
                let name = local.draft_name.get_untracked();
                if name.trim().is_empty() {
                    local.draft_error.set(Some(
                        locale
                            .tr(
                                "Enter a Skill name before saving.",
                                "请先输入 Skill 名称后再保存。",
                                "請先輸入 Skill 名稱後再儲存。",
                            )
                            .to_string(),
                    ));
                    return;
                }
                local.draft_error.set(None);
                local.discard_draft();
                b.send(ManagementCommand::SaveSkillEditor(SkillEditorSubmit {
                    editing_id: local.draft_editing_id.get_untracked(),
                    name,
                    description: local.draft_description.get_untracked(),
                    body: local.draft_body.get_untracked(),
                }));
            },
        )
    });

    let footer = view()
        .w_full()
        .flex_shrink_0()
        .py(px(12.0))
        .bg(theme.card_surface)
        .border_t_1()
        .border_t_color(theme.divider_border)
        .child(centered_stage(
            DETAIL_STAGE_MAX_WIDTH,
            STAGE_HORIZONTAL_PADDING,
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_end()
                .gap(px(8.0))
                .child(secondary_btn(
                    locale.tr("Cancel", "取消", "取消"),
                    None,
                    false,
                    false,
                    32.0,
                    theme,
                    move || {
                        if local.is_dirty_untracked() {
                            confirm_modal.set(Some(ConfirmModalState::DiscardSkillEditor {
                                name: name_for_cancel(),
                            }));
                        } else {
                            local.discard_draft();
                            b_cancel.send(ManagementCommand::CloseSkillEditor);
                        }
                    },
                ))
                .child(save_button),
        ));

    view()
        .size_full()
        .flex_col()
        .min_h(px(0.0))
        .min_w(px(0.0))
        .child(header)
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .child(centered_stage(
                    DETAIL_STAGE_MAX_WIDTH,
                    STAGE_HORIZONTAL_PADDING,
                    view()
                        .w_full()
                        .pb(px(28.0))
                        .flex_col()
                        .gap(px(14.0))
                        .child(error_slot)
                        .child(form_card),
                )),
        )
        .child(footer)
        .into_element()
}
