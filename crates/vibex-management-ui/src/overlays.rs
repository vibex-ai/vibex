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
    UninstallAgent {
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
