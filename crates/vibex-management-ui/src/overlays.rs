//! Root-layer borderless confirmation dialogs for destructive resource actions
//! and unsaved Prompt draft navigation guards.

use std::collections::BTreeSet;
use std::sync::Arc;

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_desktop_model::ManagementSection;
use vibex_nsh_ui::{
    NshLocale, NshTheme, danger_btn, ghost_btn, icons, modal_dialog, primary_btn, secondary_btn,
    status_badge, with_alpha,
};

use crate::{
    bridge::{
        ManagementBridge, ManagementCommand, ManagementSnapshot, ProviderNativeImportModalView,
    },
    mcp::McpLocalState,
    prompts::PromptsLocalState,
    providers::{health_tone_color, ws_bare_provider_mark},
    skills::SkillsLocalState,
};

/// Active confirmation modal mounted in the root overlay layer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConfirmModalState {
    UninstallAgent {
        id: String,
        name: String,
    },
    DeleteCustomAgent {
        id: String,
        name: String,
    },
    DeleteProviderProfile {
        id: String,
        name: String,
    },
    DeleteMcp {
        id: String,
        name: String,
    },
    DeleteSkill {
        id: String,
        name: String,
    },
    DeletePrompt {
        id: String,
        name: String,
    },
    DiscardPromptChanges {
        target_section: ManagementSection,
        prompt_id: Option<String>,
        prompt_name: Option<String>,
        editor_was_open: bool,
    },
    DiscardPromptBackToList {
        prompt_name: Option<String>,
    },
    DiscardMcpChanges {
        target_section: ManagementSection,
        name: Option<String>,
    },
    DiscardMcpEditor {
        name: Option<String>,
    },
    DiscardSkillChanges {
        target_section: ManagementSection,
        name: Option<String>,
    },
    DiscardSkillEditor {
        name: Option<String>,
    },
    // Phase 3: Providers, Route Groups & Gateway
    DeleteSharedProvider {
        profile_id: String,
        name: String,
    },
    DeleteRouteGroup {
        route_id: String,
        name: String,
    },
    BatchDeleteWorkspaceRecords {
        provider_ids: Vec<String>,
        route_ids: Vec<String>,
    },
    DisableGateway,
    ClearGatewayRequests,
    RemoveLastProviderKey {
        profile_id: String,
        credential_id: String,
    },
    ClearGatewayTokenLimit,
    DismissUserPreset {
        preset_id: String,
        name: String,
    },
    UnbindDefaultModelSource {
        source_is_route_group: bool,
        source_id: String,
        agent_id: String,
        agent_name: String,
    },
}

/// Render the active confirmation dialog in the NSH root overlay portal.
#[allow(clippy::too_many_arguments)]
pub fn render_confirm_modal(
    modal_state: Signal<Option<ConfirmModalState>>,
    mcp_local: McpLocalState,
    skills_local: SkillsLocalState,
    prompts_local: PromptsLocalState,
    providers_detail_open: Signal<bool>,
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
        ConfirmModalState::DeleteCustomAgent { name, .. } => (
            locale.tr_fmt(
                "Delete {name}?",
                "删除 {name}？",
                "刪除 {name}？",
                &[("name", name.clone())],
            ),
            locale
                .tr(
                    "This removes this custom ACP Agent from Vibex. Your existing session history is preserved.",
                    "此操作将从 Vibex 中删除此自定义 ACP Agent 配置，既有会话历史将被保留。",
                    "此操作將從 Vibex 中刪除此自訂 ACP Agent 設定，既有工作階段歷史將被保留。",
                )
                .to_string(),
            locale.tr("Delete", "删除", "刪除"),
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
        ConfirmModalState::DiscardPromptChanges {
            prompt_name,
            editor_was_open,
            ..
        } => {
            let (title, description) = if let Some(name) = prompt_name.as_deref() {
                (
                    locale.tr_fmt(
                        "Discard changes to \"{name}\"?",
                        "放弃对「{name}」的修改？",
                        "放棄對「{name}」的修改？",
                        &[("name", name.to_string())],
                    ),
                    locale.tr_fmt(
                        "\"{name}\" has unsaved edits. Switching sections will discard them.",
                        "提示词「{name}」仍有未保存的修改，切换分区将会丢弃这些改动。",
                        "提示詞「{name}」仍有未儲存的修改，切換分區將會丟棄這些改動。",
                        &[("name", name.to_string())],
                    ),
                )
            } else {
                (
                    locale
                        .tr(
                            "Discard unsaved prompt changes?",
                            "放弃未保存的提示词修改？",
                            "放棄未儲存的提示詞修改？",
                        )
                        .to_string(),
                    locale
                        .tr(
                            "The current prompt draft has unsaved edits. Switching sections will discard them.",
                            "当前提示词草稿仍有未保存的修改，切换分区将会丢弃这些改动。",
                            "目前提示詞草稿仍有未儲存的修改，切換分區將會丟棄這些改動。",
                        )
                        .to_string(),
                )
            };
            let cancel_label = if *editor_was_open {
                locale.tr("Keep editing", "继续编辑", "繼續編輯")
            } else {
                locale.tr("Open prompt", "前往编辑", "前往編輯")
            };
            (
                title,
                description,
                locale.tr("Discard and switch", "放弃并切换", "放棄並切換"),
                cancel_label,
            )
        }
        ConfirmModalState::DiscardPromptBackToList { prompt_name } => {
            let (title, description) = if let Some(name) = prompt_name.as_deref() {
                (
                    locale.tr_fmt(
                        "Discard changes to \"{name}\"?",
                        "放弃对「{name}」的修改？",
                        "放棄對「{name}」的修改？",
                        &[("name", name.to_string())],
                    ),
                    locale.tr_fmt(
                        "\"{name}\" has unsaved edits. Returning to the Prompts list will discard them.",
                        "提示词「{name}」仍有未保存的修改，返回列表将会丢弃这些改动。",
                        "提示詞「{name}」仍有未儲存的修改，返回列表將會丟棄這些改動。",
                        &[("name", name.to_string())],
                    ),
                )
            } else {
                (
                    locale
                        .tr(
                            "Discard unsaved prompt changes?",
                            "放弃未保存的提示词修改？",
                            "放棄未儲存的提示詞修改？",
                        )
                        .to_string(),
                    locale
                        .tr(
                            "The current prompt draft has unsaved edits. Returning to the Prompts list will discard them.",
                            "当前提示词草稿仍有未保存的修改，返回列表将会丢弃这些改动。",
                            "目前提示詞草稿仍有未儲存的修改，返回列表將會丟棄這些改動。",
                        )
                        .to_string(),
                )
            };
            (
                title,
                description,
                locale.tr("Discard and return", "放弃并返回", "放棄並返回"),
                locale.tr("Keep editing", "继续编辑", "繼續編輯"),
            )
        }
        ConfirmModalState::DiscardMcpChanges { name, .. } => {
            let (title, description) = if let Some(name) = name.as_deref() {
                (
                    locale.tr_fmt(
                        "Discard changes to \"{name}\"?",
                        "放弃对「{name}」的修改？",
                        "放棄對「{name}」的修改？",
                        &[("name", name.to_string())],
                    ),
                    locale.tr_fmt(
                        "MCP server \"{name}\" has unsaved edits. Switching sections will discard them.",
                        "MCP 服务器「{name}」仍有未保存的修改，切换分区将会丢弃这些改动。",
                        "MCP 伺服器「{name}」仍有未儲存的修改，切換分區將會丟棄這些改動。",
                        &[("name", name.to_string())],
                    ),
                )
            } else {
                (
                    locale
                        .tr(
                            "Discard unsaved MCP changes?",
                            "放弃未保存的 MCP 修改？",
                            "放棄未儲存的 MCP 修改？",
                        )
                        .to_string(),
                    locale
                        .tr(
                            "The current MCP server draft has unsaved edits. Switching sections will discard them.",
                            "当前 MCP 服务器草稿仍有未保存的修改，切换分区将会丢弃这些改动。",
                            "目前 MCP 伺服器草稿仍有未儲存的修改，切換分區將會丟棄這些改動。",
                        )
                        .to_string(),
                )
            };
            (
                title,
                description,
                locale.tr("Discard and switch", "放弃并切换", "放棄並切換"),
                locale.tr("Keep editing", "继续编辑", "繼續編輯"),
            )
        }
        ConfirmModalState::DiscardMcpEditor { name } => {
            let (title, description) = if let Some(name) = name.as_deref() {
                (
                    locale.tr_fmt(
                        "Discard changes to \"{name}\"?",
                        "放弃对「{name}」的修改？",
                        "放棄對「{name}」的修改？",
                        &[("name", name.to_string())],
                    ),
                    locale.tr_fmt(
                        "MCP server \"{name}\" has unsaved edits. Leaving the editor will discard them.",
                        "MCP 服务器「{name}」仍有未保存的修改，离开编辑页将会丢弃这些改动。",
                        "MCP 伺服器「{name}」仍有未儲存的修改，離開編輯頁將會丟棄這些改動。",
                        &[("name", name.to_string())],
                    ),
                )
            } else {
                (
                    locale
                        .tr(
                            "Discard unsaved MCP changes?",
                            "放弃未保存的 MCP 修改？",
                            "放棄未儲存的 MCP 修改？",
                        )
                        .to_string(),
                    locale
                        .tr(
                            "The current MCP server draft has unsaved edits. Leaving the editor will discard them.",
                            "当前 MCP 服务器草稿仍有未保存的修改，离开编辑页将会丢弃这些改动。",
                            "目前 MCP 伺服器草稿仍有未儲存的修改，離開編輯頁將會丟棄這些改動。",
                        )
                        .to_string(),
                )
            };
            (
                title,
                description,
                locale.tr("Discard and return", "放弃并返回", "放棄並返回"),
                locale.tr("Keep editing", "继续编辑", "繼續編輯"),
            )
        }
        ConfirmModalState::DiscardSkillChanges { name, .. } => {
            let (title, description) = if let Some(name) = name.as_deref() {
                (
                    locale.tr_fmt(
                        "Discard changes to \"{name}\"?",
                        "放弃对「{name}」的修改？",
                        "放棄對「{name}」的修改？",
                        &[("name", name.to_string())],
                    ),
                    locale.tr_fmt(
                        "Skill \"{name}\" has unsaved edits. Switching sections will discard them.",
                        "Skill「{name}」仍有未保存的修改，切换分区将会丢弃这些改动。",
                        "Skill「{name}」仍有未儲存的修改，切換分區將會丟棄這些改動。",
                        &[("name", name.to_string())],
                    ),
                )
            } else {
                (
                    locale
                        .tr(
                            "Discard unsaved Skill changes?",
                            "放弃未保存的 Skill 修改？",
                            "放棄未儲存的 Skill 修改？",
                        )
                        .to_string(),
                    locale
                        .tr(
                            "The current Skill draft has unsaved edits. Switching sections will discard them.",
                            "当前 Skill 草稿仍有未保存的修改，切换分区将会丢弃这些改动。",
                            "目前 Skill 草稿仍有未儲存的修改，切換分區將會丟棄這些改動。",
                        )
                        .to_string(),
                )
            };
            (
                title,
                description,
                locale.tr("Discard and switch", "放弃并切换", "放棄並切換"),
                locale.tr("Keep editing", "继续编辑", "繼續編輯"),
            )
        }
        ConfirmModalState::DiscardSkillEditor { name } => {
            let (title, description) = if let Some(name) = name.as_deref() {
                (
                    locale.tr_fmt(
                        "Discard changes to \"{name}\"?",
                        "放弃对「{name}」的修改？",
                        "放棄對「{name}」的修改？",
                        &[("name", name.to_string())],
                    ),
                    locale.tr_fmt(
                        "Skill \"{name}\" has unsaved edits. Leaving the editor will discard them.",
                        "Skill「{name}」仍有未保存的修改，离开编辑页将会丢弃这些改动。",
                        "Skill「{name}」仍有未儲存的修改，離開編輯頁將會丟棄這些改動。",
                        &[("name", name.to_string())],
                    ),
                )
            } else {
                (
                    locale
                        .tr(
                            "Discard unsaved Skill changes?",
                            "放弃未保存的 Skill 修改？",
                            "放棄未儲存的 Skill 修改？",
                        )
                        .to_string(),
                    locale
                        .tr(
                            "The current Skill draft has unsaved edits. Leaving the editor will discard them.",
                            "当前 Skill 草稿仍有未保存的修改，离开编辑页将会丢弃這些改动。",
                            "目前 Skill 草稿仍有未儲存的修改，離開編輯頁將會丟棄這些改動。",
                        )
                        .to_string(),
                )
            };
            (
                title,
                description,
                locale.tr("Discard and return", "放弃并返回", "放棄並返回"),
                locale.tr("Keep editing", "继续编辑", "繼續編輯"),
            )
        }
        ConfirmModalState::DeleteSharedProvider { name, .. } => (
            locale.tr_fmt(
                "Delete {name}?",
                "删除 {name}？",
                "刪除 {name}？",
                &[("name", name.clone())],
            ),
            locale
                .tr(
                    "This removes the shared Provider, its keys, and its model entries. Any Route Groups referencing it will lose those members.",
                    "此操作将删除该共享供应商及其密钥和模型配置。引用它的路由组也将失去对应成员。",
                    "此操作將刪除該共用供應商及其金鑰與模型設定。引用它的路由組也將失去對應成員。",
                )
                .to_string(),
            locale.tr("Delete Provider", "删除供应商", "刪除供應商"),
            locale.tr("Cancel", "取消", "取消"),
        ),
        ConfirmModalState::DeleteRouteGroup { name, .. } => (
            locale.tr_fmt(
                "Delete {name}?",
                "删除 {name}？",
                "刪除 {name}？",
                &[("name", name.clone())],
            ),
            locale
                .tr(
                    "This deletes the route group and unbinds it from Agents. Upstream Providers remain untouched.",
                    "此操作将删除该路由组并取消与 Agent 的绑定，不会删除上游供应商。",
                    "此操作將刪除該路由組並取消與 Agent 的綁定，不會刪除上游供應商。",
                )
                .to_string(),
            locale.tr("Delete route group", "删除路由组", "刪除路由組"),
            locale.tr("Cancel", "取消", "取消"),
        ),
        ConfirmModalState::BatchDeleteWorkspaceRecords {
            provider_ids,
            route_ids,
        } => {
            let total = provider_ids.len() + route_ids.len();
            (
                locale.tr_fmt(
                    "Delete {count} selected records?",
                    "删除选中的 {count} 项记录？",
                    "刪除選取的 {count} 項記錄？",
                    &[("count", total.to_string())],
                ),
                locale
                    .tr(
                        "Selected route groups will be removed first, followed by selected shared Providers. This action cannot be undone.",
                        "系统将先删除选中的路由组，再删除选中的共享供应商。此操作不可撤销。",
                        "系統將先刪除選取的路由組，再刪除選取的共用供應商。此操作不可復原。",
                    )
                    .to_string(),
                locale.tr("Delete selected", "删除选中项", "刪除選取項"),
                locale.tr("Cancel", "取消", "取消"),
            )
        }
        ConfirmModalState::DisableGateway => (
            locale
                .tr("Turn off the gateway?", "关闭网关？", "關閉閘道？")
                .to_string(),
            locale
                .tr(
                    "Agents routed through the local gateway will stop receiving gateway-served models until it is enabled again.",
                    "通过本地网关路由的 Agent 将暂时无法使用网关提供的模型，直到重新启用网关。",
                    "透過本機閘道路由的 Agent 將暫時無法使用閘道提供的模型，直到重新啟用閘道。",
                )
                .to_string(),
            locale.tr("Turn off", "关闭", "關閉"),
            locale.tr("Cancel", "取消", "取消"),
        ),
        ConfirmModalState::ClearGatewayRequests => (
            locale
                .tr("Clear request records?", "清空请求记录？", "清空請求記錄？")
                .to_string(),
            locale
                .tr(
                    "This clears stored local gateway request history from the past 7 days.",
                    "此操作将清除本地保存的最近 7 天网关请求记录。",
                    "此操作將清除本機保存的最近 7 天閘道請求記錄。",
                )
                .to_string(),
            locale.tr("Clear records", "清空记录", "清空記錄"),
            locale.tr("Cancel", "取消", "取消"),
        ),
        ConfirmModalState::RemoveLastProviderKey { .. } => (
            locale
                .tr("Remove the last API key?", "移除最后一把 API 密钥？", "移除最後一把 API 金鑰？")
                .to_string(),
            locale
                .tr(
                    "Removing the last key leaves this Provider without credentials until a new key is added.",
                    "移除最后一把密钥后，该供应商将处于缺少密钥状态，直到添加新密钥。",
                    "移除最後一把金鑰後，該供應商將處於缺少金鑰狀態，直到新增金鑰。",
                )
                .to_string(),
            locale.tr("Remove key", "移除密钥", "移除金鑰"),
            locale.tr("Cancel", "取消", "取消"),
        ),
        ConfirmModalState::ClearGatewayTokenLimit => (
            locale
                .tr("Remove token ceiling?", "移除 Token 上限？", "移除 Token 上限？")
                .to_string(),
            locale
                .tr(
                    "The local gateway will no longer cap requests by token count.",
                    "本地网关将不再按 Token 数量限制请求。",
                    "本機閘道將不再依 Token 數量限制請求。",
                )
                .to_string(),
            locale.tr("Remove ceiling", "移除上限", "移除上限"),
            locale.tr("Cancel", "取消", "取消"),
        ),
        ConfirmModalState::DismissUserPreset { name, .. } => (
            locale.tr_fmt(
                "Remove template {name}?",
                "移除模板 {name}？",
                "移除範本 {name}？",
                &[("name", name.clone())],
            ),
            locale
                .tr(
                    "This hides the saved template from the preset gallery without deleting any configured Provider. You can restore removed templates later.",
                    "此操作仅将模板从预设库中隐藏，不会删除已保存的供应商。之后可随时恢复已移除模板。",
                    "此操作僅將範本從預設庫中隱藏，不會刪除已儲存的供應商。之後可隨時還原已移除範本。",
                )
                .to_string(),
            locale.tr("Remove template", "移除模板", "移除範本"),
            locale.tr("Cancel", "取消", "取消"),
        ),
        ConfirmModalState::UnbindDefaultModelSource { agent_name, .. } => (
            locale.tr_fmt(
                "Unbind {agent}'s default source?",
                "取消 {agent} 的默认模型来源？",
                "取消 {agent} 的預設模型來源？",
                &[("agent", agent_name.clone())],
            ),
            locale
                .tr(
                    "This source is currently the default for this Agent. Unbinding it will move the default to another available source.",
                    "该来源当前是此 Agent 的默认模型来源。取消绑定后，默认项将切换到其他可用来源。",
                    "該來源目前是此 Agent 的預設模型來源。取消綁定後，預設項將切換到其他可用來源。",
                )
                .to_string(),
            locale.tr("Unbind", "取消绑定", "取消綁定"),
            locale.tr("Cancel", "取消", "取消"),
        ),
    };

    let b_cancel = bridge.clone();
    let b_confirm = bridge;
    let state_cancel = state.clone();
    let state_confirm = state;
    let footer = vec![
        secondary_btn(cancel_label, None, false, true, 30.0, theme, move || {
            modal_state.set(None);
            if let ConfirmModalState::DiscardPromptChanges {
                prompt_id,
                editor_was_open: false,
                ..
            } = &state_cancel
            {
                if let Some(id) = prompt_id
                    && prompts_local.draft_selected_id.get_untracked().as_deref()
                        != Some(id.as_str())
                {
                    b_cancel.send(ManagementCommand::SelectPrompt { id: id.clone() });
                }
                prompts_local.editor_open.set(true);
            }
        }),
        danger_btn(confirm_label, None, true, false, 30.0, theme, move || {
            modal_state.set(None);
            match &state_confirm {
                ConfirmModalState::UninstallAgent { id, .. } => {
                    b_confirm.send(ManagementCommand::UninstallManagedAgent {
                        agent_id: id.clone(),
                    });
                }
                ConfirmModalState::DeleteCustomAgent { id, .. } => {
                    b_confirm.send(ManagementCommand::SetAgentAdded {
                        agent_id: id.clone(),
                        added: false,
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
                    prompts_local.discard_draft();
                    b_confirm.send(ManagementCommand::SetPromptDirty { dirty: false });
                    b_confirm.send(ManagementCommand::DeletePrompt { id: id.clone() });
                }
                ConfirmModalState::DiscardPromptChanges { target_section, .. } => {
                    prompts_local.discard_draft();
                    b_confirm.send(ManagementCommand::SetPromptDirty { dirty: false });
                    if *target_section == ManagementSection::Gateway {
                        b_confirm.send(ManagementCommand::SelectSection {
                            section: ManagementSection::Providers,
                            discard_dirty: true,
                        });
                        providers_detail_open.set(true);
                        b_confirm.send(ManagementCommand::SelectWorkspaceGateway);
                    } else {
                        b_confirm.send(ManagementCommand::SelectSection {
                            section: *target_section,
                            discard_dirty: true,
                        });
                    }
                }
                ConfirmModalState::DiscardPromptBackToList { .. } => {
                    prompts_local.discard_draft();
                    b_confirm.send(ManagementCommand::SetPromptDirty { dirty: false });
                }
                ConfirmModalState::DiscardMcpChanges { target_section, .. } => {
                    mcp_local.discard_draft();
                    b_confirm.send(ManagementCommand::SetMcpDirty { dirty: false });
                    b_confirm.send(ManagementCommand::CloseMcpEditor);
                    if *target_section == ManagementSection::Gateway {
                        b_confirm.send(ManagementCommand::SelectSection {
                            section: ManagementSection::Providers,
                            discard_dirty: true,
                        });
                        providers_detail_open.set(true);
                        b_confirm.send(ManagementCommand::SelectWorkspaceGateway);
                    } else {
                        b_confirm.send(ManagementCommand::SelectSection {
                            section: *target_section,
                            discard_dirty: true,
                        });
                    }
                }
                ConfirmModalState::DiscardMcpEditor { .. } => {
                    mcp_local.discard_draft();
                    b_confirm.send(ManagementCommand::SetMcpDirty { dirty: false });
                    b_confirm.send(ManagementCommand::CloseMcpEditor);
                }
                ConfirmModalState::DiscardSkillChanges { target_section, .. } => {
                    skills_local.discard_draft();
                    b_confirm.send(ManagementCommand::SetSkillDirty { dirty: false });
                    b_confirm.send(ManagementCommand::CloseSkillEditor);
                    if *target_section == ManagementSection::Gateway {
                        b_confirm.send(ManagementCommand::SelectSection {
                            section: ManagementSection::Providers,
                            discard_dirty: true,
                        });
                        providers_detail_open.set(true);
                        b_confirm.send(ManagementCommand::SelectWorkspaceGateway);
                    } else {
                        b_confirm.send(ManagementCommand::SelectSection {
                            section: *target_section,
                            discard_dirty: true,
                        });
                    }
                }
                ConfirmModalState::DiscardSkillEditor { .. } => {
                    skills_local.discard_draft();
                    b_confirm.send(ManagementCommand::SetSkillDirty { dirty: false });
                    b_confirm.send(ManagementCommand::CloseSkillEditor);
                }
                ConfirmModalState::DeleteSharedProvider { profile_id, .. } => {
                    b_confirm.send(ManagementCommand::DeleteSharedProvider {
                        profile_id: profile_id.clone(),
                    });
                }
                ConfirmModalState::DeleteRouteGroup { route_id, .. } => {
                    b_confirm.send(ManagementCommand::DeleteRouteGroup {
                        route_id: route_id.clone(),
                    });
                }
                ConfirmModalState::BatchDeleteWorkspaceRecords {
                    provider_ids,
                    route_ids,
                } => {
                    b_confirm.send(ManagementCommand::BatchDeleteWorkspaceRecords {
                        provider_ids: provider_ids.clone(),
                        route_ids: route_ids.clone(),
                    });
                }
                ConfirmModalState::DisableGateway => {
                    b_confirm.send(ManagementCommand::SetGatewayEnabled { enabled: false });
                }
                ConfirmModalState::ClearGatewayRequests => {
                    b_confirm.send(ManagementCommand::ClearGatewayRequests);
                }
                ConfirmModalState::RemoveLastProviderKey {
                    profile_id,
                    credential_id,
                } => {
                    b_confirm.send(ManagementCommand::RemoveProviderKey {
                        profile_id: profile_id.clone(),
                        credential_id: credential_id.clone(),
                    });
                }
                ConfirmModalState::ClearGatewayTokenLimit => {
                    b_confirm.send(ManagementCommand::ClearGatewayTokenLimit);
                }
                ConfirmModalState::DismissUserPreset { preset_id, .. } => {
                    b_confirm.send(ManagementCommand::DismissUserPreset {
                        preset_id: preset_id.clone(),
                    });
                }
                ConfirmModalState::UnbindDefaultModelSource {
                    source_is_route_group,
                    source_id,
                    agent_id,
                    ..
                } => {
                    if *source_is_route_group {
                        b_confirm.send(ManagementCommand::BindRouteGroupAgent {
                            route_id: source_id.clone(),
                            agent_id: agent_id.clone(),
                            bound: false,
                        });
                    } else {
                        b_confirm.send(ManagementCommand::BindSharedProviderAgent {
                            profile_id: source_id.clone(),
                            agent_id: agent_id.clone(),
                            bound: false,
                        });
                    }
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

/// Local reactive state for the NSH Native Provider Import modal.
#[derive(Clone, Copy)]
pub struct NativeImportModalLocalState {
    pub open: Signal<bool>,
    pub modal: Signal<Option<Arc<ProviderNativeImportModalView>>>,
    pub generation: Signal<u64>,
    pub active_source_id: Signal<String>,
    pub picked_ids: Signal<BTreeSet<String>>,
}

impl NativeImportModalLocalState {
    pub fn init() -> Self {
        Self {
            open: signal(false),
            modal: signal(None),
            generation: signal(0),
            active_source_id: signal(String::new()),
            picked_ids: signal(BTreeSet::new()),
        }
    }

    pub fn sync_from_snapshot(&self, snap: &ManagementSnapshot) {
        let is_open = snap.native_import_modal.is_some();
        if self.open.get_untracked() != is_open {
            self.open.set(is_open);
        }
        if self.modal.get_untracked() != snap.native_import_modal {
            self.modal.set(snap.native_import_modal.clone());
        }
        let Some(modal) = snap.native_import_modal.as_ref() else {
            return;
        };
        if self.generation.get_untracked() != modal.generation {
            self.generation.set(modal.generation);
            self.picked_ids.set(BTreeSet::new());
            let first = modal
                .sources
                .first()
                .map(|s| s.source_id.clone())
                .unwrap_or_default();
            self.active_source_id.set(first);
        } else if !modal.sources.is_empty() {
            let current = self.active_source_id.get_untracked();
            if !modal.sources.iter().any(|s| s.source_id == current) {
                self.active_source_id
                    .set(modal.sources[0].source_id.clone());
            }
        }
    }
}

/// Render the borderless NSH Native Provider Import modal in the root overlay layer.
///
/// The outer [`modal_dialog`] frame stays mounted for the entire open session
/// while only the inner source tabs, candidate rows, and import counter update
/// reactively — eliminating open/scan/tab-switch flicker completely.
pub fn render_native_import_modal(
    local: NativeImportModalLocalState,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    if !local.open.get() {
        return view().size(px(0.0)).into_element();
    }
    let scoped_to_agent = local
        .modal
        .get_untracked()
        .is_some_and(|m| m.scoped_to_agent);
    let title = if scoped_to_agent {
        locale.tr(
            "Import configuration for this Agent",
            "为该 Agent 导入配置",
            "為該 Agent 匯入設定",
        )
    } else {
        locale.tr(
            "Import existing configuration",
            "导入已有配置",
            "匯入既有設定",
        )
    };

    let body = dynamic(move || {
        let Some(modal) = local.modal.get() else {
            return view().size(px(0.0)).into_element();
        };
        let picked = local.picked_ids.get();
        let picked_total = picked.len();

        let mut content = view().w_full().flex_col().gap(px(12.0)).child(
            text(locale.tr(
                "Choose what to bring in. Imported records become Providers you can edit or remove later.",
                "选择要导入的内容。导入后会成为供应商记录，之后可以编辑或删除。",
                "選擇要匯入的內容。匯入後會成為供應商記錄，之後可以編輯或刪除。",
            ))
            .text_size(px(12.0))
            .line_height(px(18.0))
            .text_color(theme.fg_muted),
        );

        if modal.scanning {
            content = content.child(
                view()
                    .w_full()
                    .py(px(36.0))
                    .px(px(16.0))
                    .rounded(px(10.0))
                    .bg(theme.nested_tile_bg())
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap(px(8.0))
                    .child(
                        text(locale.tr(
                            "Reading configurations on this machine…",
                            "正在读取这台机器上的配置…",
                            "正在讀取這台機器上的設定…",
                        ))
                        .text_size(px(12.5))
                        .text_color(theme.fg_secondary),
                    ),
            );
        } else if modal.sources.is_empty() {
            let empty_msg = modal.empty_message.clone().unwrap_or_else(|| {
                locale
                    .tr(
                        "Everything already on this machine is imported.",
                        "这台机器上的配置都已导入。",
                        "這台機器上的設定都已匯入。",
                    )
                    .to_string()
            });
            content = content.child(
                view()
                    .w_full()
                    .py(px(32.0))
                    .px(px(16.0))
                    .rounded(px(10.0))
                    .bg(theme.nested_tile_bg())
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .child(
                        text(empty_msg)
                            .text_size(px(12.5))
                            .text_color(theme.fg_muted),
                    ),
            );
        } else {
            let active_id = local.active_source_id.get();
            let active_group = modal
                .sources
                .iter()
                .find(|s| s.source_id == active_id)
                .unwrap_or(&modal.sources[0]);

            // Segmented source tabs with counts
            let mut tabs_row = view()
                .w_full()
                .p(px(3.0))
                .rounded(px(10.0))
                .bg(theme.nested_tile_bg())
                .flex_row()
                .items_center()
                .flex_wrap()
                .gap(px(4.0));
            for group in &modal.sources {
                let is_active = group.source_id == active_group.source_id;
                let sid = group.source_id.clone();
                let tab_bg = if is_active {
                    theme.surface_card
                } else {
                    theme.nested_tile_bg()
                };
                tabs_row = tabs_row.child(
                    button()
                        .on_press(move || local.active_source_id.set(sid.clone()))
                        .flex_1()
                        .h(px(30.0))
                        .px(px(10.0))
                        .rounded(px(7.0))
                        .bg(tab_bg)
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .gap(px(6.0))
                        .child(ws_bare_provider_mark(&group.brand_slug, 15.0, theme))
                        .child(
                            text(group.label.clone())
                                .text_size(px(12.0))
                                .font_weight(if is_active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(if is_active {
                                    theme.fg
                                } else {
                                    theme.fg_secondary
                                })
                                .truncate(),
                        )
                        .child(
                            text(group.items.len().to_string())
                                .text_size(px(11.0))
                                .tabular_nums()
                                .text_color(theme.fg_muted),
                        ),
                );
            }

            let source_ids: Vec<String> = active_group
                .items
                .iter()
                .map(|item| item.item_id.clone())
                .collect();
            let source_picked_count = active_group
                .items
                .iter()
                .filter(|item| picked.contains(&item.item_id))
                .count();
            let all_in_source_picked =
                !active_group.items.is_empty() && source_picked_count == active_group.items.len();

            let source_ids_toggle = source_ids;
            let toolbar = view()
                .w_full()
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(8.0))
                .bg(theme.nested_tile_bg())
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(ghost_btn(
                            if all_in_source_picked {
                                locale.tr("Deselect all", "取消全选", "取消全選")
                            } else {
                                locale.tr("Select all", "全选", "全選")
                            },
                            None,
                            false,
                            false,
                            24.0,
                            theme,
                            move || {
                                let mut next = local.picked_ids.get_untracked();
                                if all_in_source_picked {
                                    for id in &source_ids_toggle {
                                        next.remove(id);
                                    }
                                } else {
                                    for id in &source_ids_toggle {
                                        next.insert(id.clone());
                                    }
                                }
                                local.picked_ids.set(next);
                            },
                        ))
                        .child(
                            text(format!(
                                "{source_picked_count}/{}",
                                active_group.items.len()
                            ))
                            .text_size(px(11.5))
                            .tabular_nums()
                            .text_color(theme.fg_muted),
                        ),
                )
                .child(
                    text(if picked_total == 0 {
                        locale
                            .tr(
                                "Nothing selected yet",
                                "尚未选择任何配置",
                                "尚未選擇任何設定",
                            )
                            .to_string()
                    } else {
                        format!("{} {picked_total}", locale.tr("Selected", "已选", "已選"))
                    })
                    .text_size(px(11.5))
                    .tabular_nums()
                    .text_color(theme.fg_secondary),
                );

            let mut rows = view().w_full().flex_col().gap(px(4.0));
            for item in &active_group.items {
                let is_sel = picked.contains(&item.item_id);
                let item_id = item.item_id.clone();
                let row_bg = if is_sel {
                    with_alpha(theme.primary, if theme.dark { 0.18 } else { 0.11 })
                } else {
                    theme.nested_tile_bg()
                };
                let mut row = button()
                    .on_press(move || {
                        let mut next = local.picked_ids.get_untracked();
                        if !next.remove(&item_id) {
                            next.insert(item_id.clone());
                        }
                        local.picked_ids.set(next);
                    })
                    .w_full()
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(8.0))
                    .bg(row_bg)
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        view()
                            .size(px(16.0))
                            .rounded(px(4.0))
                            .bg(if is_sel {
                                theme.primary
                            } else {
                                with_alpha(theme.fg_muted, 0.22)
                            })
                            .flex_shrink_0()
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .children(is_sel.then(|| {
                                svg(icons::check())
                                    .size(px(11.0))
                                    .text_color(theme.primary_fg)
                            })),
                    )
                    .child(
                        view()
                            .size(px(26.0))
                            .flex_shrink_0()
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .child(ws_bare_provider_mark(&item.brand_slug, 20.0, theme)),
                    )
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                text(item.display_name.clone())
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg)
                                    .truncate(),
                            )
                            .child(
                                text(item.subtitle.clone())
                                    .text_size(px(11.5))
                                    .text_color(theme.fg_muted)
                                    .truncate(),
                            ),
                    );
                if let Some(note) = item.status_note.as_ref() {
                    row = row.child(status_badge(
                        note.clone(),
                        health_tone_color(item.status_tone, theme),
                    ));
                }
                rows = rows.child(row);
            }

            let scroll_list = scroll().w_full().max_h(px(320.0)).child(rows);

            content = content.child(tabs_row).child(toolbar).child(scroll_list);
        }

        content.into_element()
    })
    .into_element();

    let b_cancel = bridge.clone();
    let b_backdrop = bridge.clone();
    let b_confirm = bridge;
    let confirm_btn = dynamic(move || {
        let picked = local.picked_ids.get();
        let picked_total = picked.len();
        let scanning = local.modal.get().is_none_or(|m| m.scanning);
        let confirm_ids: Vec<String> = picked.into_iter().collect();
        let confirm_label = if picked_total > 0 {
            format!("{} ({picked_total})", locale.tr("Import", "导入", "匯入"))
        } else {
            locale.tr("Import", "导入", "匯入").to_string()
        };
        let b_send = b_confirm.clone();
        primary_btn(
            confirm_label,
            None,
            picked_total == 0 || scanning,
            32.0,
            theme,
            move || {
                b_send.send(ManagementCommand::ConfirmNativeImport {
                    item_ids: confirm_ids.clone(),
                });
            },
        )
    })
    .into_element();

    let footer = vec![
        secondary_btn(
            locale.tr("Cancel", "取消", "取消"),
            None,
            false,
            false,
            32.0,
            theme,
            move || b_cancel.send(ManagementCommand::CloseNativeImportModal),
        ),
        confirm_btn,
    ];

    modal_dialog(title.to_string(), 580.0, body, footer, theme, move || {
        b_backdrop.send(ManagementCommand::CloseNativeImportModal)
    })
}
