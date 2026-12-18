//! Root-layer borderless confirmation dialogs for destructive resource actions
//! and unsaved Prompt draft navigation guards.

use std::sync::Arc;

use nsh_core::prelude::*;
use vibex_desktop_model::ManagementSection;
use vibex_nsh_ui::{NshLocale, NshTheme, danger_btn, modal_dialog, secondary_btn};

use crate::bridge::{ManagementBridge, ManagementCommand};

/// Active confirmation modal mounted in the root overlay layer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConfirmModalState {
    UninstallAgent { id: String, name: String },
    DeleteProviderProfile { id: String, name: String },
    DeleteMcp { id: String, name: String },
    DeleteSkill { id: String, name: String },
    DeletePrompt { id: String, name: String },
    DiscardPromptChanges { target_section: ManagementSection },
}

/// Render the active confirmation dialog in the NSH root overlay portal.
pub fn render_confirm_modal(
    modal_state: Signal<Option<ConfirmModalState>>,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let Some(state) = modal_state.get() else {
        return view().size(px(0.0)).into_element();
    };

    let (title, description, confirm_label, cancel_label) = match &state {
        ConfirmModalState::UninstallAgent { name, .. } => (
            locale.tr_fmt(
                "Uninstall {name}?",
                "卸载 {name}？",
                "解除安裝 {name}？",
                &[("name", name.clone())],
            ),
            locale
                .tr(
                    "This removes the Vibex-managed runtime files for this Agent. Your projects, sessions, and external CLI installations are not affected.",
                    "此操作将移除 Vibex 托管的该 Agent 运行时文件。你的项目、会话以及外部自行安装的 CLI 不会受到影响。",
                    "此操作將移除 Vibex 託管的該 Agent 執行階段檔案。你的專案、工作階段以及外部自行安裝的 CLI 不會受到影響。",
                )
                .to_string(),
            locale.tr("Uninstall", "卸载", "解除安裝"),
            locale.tr("Cancel", "取消", "取消"),
        ),
        ConfirmModalState::DeleteProviderProfile { name, .. } => (
            locale.tr_fmt(
                "Delete {name}?",
                "删除 {name}？",
                "刪除 {name}？",
                &[("name", name.clone())],
            ),
            locale
                .tr(
                    "This removes this Provider configuration from the Agent. Shared Provider definitions in the Providers section remain available.",
                    "此操作将从该 Agent 中移除此模型供应商配置。Providers 分区中的共享供应商定义仍会保留。",
                    "此操作將從該 Agent 中移除此模型供應商設定。Providers 分區中的共用供應商定義仍會保留。",
                )
                .to_string(),
            locale.tr("Delete", "删除", "刪除"),
            locale.tr("Cancel", "取消", "取消"),
        ),
        ConfirmModalState::DeleteMcp { name, .. } => (
            locale.tr_fmt(
                "Delete {name}?",
                "删除 {name}？",
                "刪除 {name}？",
                &[("name", name.clone())],
            ),
            locale
                .tr(
                    "This removes the MCP server configuration from Vibex and disconnects it from enabled agents.",
                    "此操作将从 Vibex 中移除该 MCP 服务器配置，并取消与已启用 Agent 的关联。",
                    "此操作將從 Vibex 中移除該 MCP 伺服器設定，並取消與已啟用 Agent 的關聯。",
                )
                .to_string(),
            locale.tr("Delete", "删除", "刪除"),
            locale.tr("Cancel", "取消", "取消"),
        ),
        ConfirmModalState::DeleteSkill { name, .. } => (
            locale.tr_fmt(
                "Delete {name}?",
                "删除 {name}？",
                "刪除 {name}？",
                &[("name", name.clone())],
            ),
            locale
                .tr(
                    "This removes the Skill record from Vibex and disables it for all agents.",
                    "此操作将从 Vibex 中移除该 Skill 记录，并在所有 Agent 中停用。",
                    "此操作將從 Vibex 中移除該 Skill 記錄，並在所有 Agent 中停用。",
                )
                .to_string(),
            locale.tr("Delete", "删除", "刪除"),
            locale.tr("Cancel", "取消", "取消"),
        ),
        ConfirmModalState::DeletePrompt { name, .. } => (
            locale.tr_fmt(
                "Delete {name}?",
                "删除 {name}？",
                "刪除 {name}？",
                &[("name", name.clone())],
            ),
            locale
                .tr(
                    "This permanently deletes the reusable prompt from your library.",
                    "此操作将从提示词库中永久删除该可复用提示词。",
                    "此操作將從提示詞庫中永久刪除該可重複使用提示詞。",
                )
                .to_string(),
            locale.tr("Delete", "删除", "刪除"),
            locale.tr("Cancel", "取消", "取消"),
        ),
        ConfirmModalState::DiscardPromptChanges { .. } => (
            locale
                .tr(
                    "Discard unsaved Prompt changes?",
                    "放弃未保存的提示词修改？",
                    "放棄未儲存的提示詞修改？",
                )
                .to_string(),
            locale
                .tr(
                    "You have unsaved edits in the current Prompt. Switching sections will discard them.",
                    "当前提示词还有尚未保存的修改，切换分区将会丢弃这些改动。",
                    "目前提示詞還有尚未儲存的修改，切換分區將會丟棄這些改動。",
                )
                .to_string(),
            locale.tr("Discard and switch", "放弃并切换", "放棄並切換"),
            locale.tr("Keep editing", "继续编辑", "繼續編輯"),
        ),
    };

    let b_confirm = bridge;
    let state_confirm = state;
    let footer = vec![
        secondary_btn(cancel_label, None, false, true, 30.0, theme, move || {
            modal_state.set(None);
        }),
        danger_btn(confirm_label, None, true, false, 30.0, theme, move || {
            modal_state.set(None);
            match &state_confirm {
                ConfirmModalState::UninstallAgent { id, .. } => {
                    b_confirm.send(ManagementCommand::UninstallManagedAgent {
                        agent_id: id.clone(),
                    });
                }
                ConfirmModalState::DeleteProviderProfile { id, .. } => {
                    b_confirm.send(ManagementCommand::DeleteAgentProviderProfile {
                        profile_id: id.clone(),
                    });
                }
                ConfirmModalState::DeleteMcp { id, .. } => {
                    b_confirm.send(ManagementCommand::DeleteMcpServer { id: id.clone() });
                }
                ConfirmModalState::DeleteSkill { id, .. } => {
                    b_confirm.send(ManagementCommand::DeleteSkill { id: id.clone() });
                }
                ConfirmModalState::DeletePrompt { id, .. } => {
                    b_confirm.send(ManagementCommand::DeletePrompt { id: id.clone() });
                }
                ConfirmModalState::DiscardPromptChanges { target_section } => {
                    b_confirm.send(ManagementCommand::SetPromptDirty { dirty: false });
                    b_confirm.send(ManagementCommand::SelectSection {
                        section: *target_section,
                        discard_dirty: true,
                    });
                }
            }
        }),
    ];

    let body = text(description)
        .text_size(px(12.5))
        .line_height(px(19.0))
        .text_color(theme.fg_secondary)
        .into_element();

    modal_dialog(title, 420.0, body, footer, theme, move || {
        modal_state.set(None);
    })
}
