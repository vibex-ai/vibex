//! Modular Agents controller handling NSH Config Center commands for the
//! Agents section (`ManagementCommand`).
//!
//! Keeps all backend mutations, authentication operations, custom ACP Agent
//! registration, reorder persistence, and shared GPUI dialogs on the
//! authoritative `ManagementCenter` controller while decoupling forms from
//! legacy GPUI `InputState` entities.

use std::collections::BTreeMap;

use gpui::{ClipboardItem, Context, Window};
use vibex_backend::MutationRequest;
use vibex_core::{AgentAuthCallbackForwardRequest, AgentId};
use vibex_desktop_model::ManagementSection;
use vibex_management_ui::{CustomAgentSubmit, ManagementCommand};

use crate::locale;

use super::{
    ManagementCenter, ManagementEvent, ManagementMutation, ProviderDetailTab, ProviderPickerOrigin,
    ProviderPickerTab, ProviderSidebarTab, RouteGroupDetailTab, management_error_text,
    management_locale_text, management_locale_text_for, route_group_order_key,
};

impl ManagementCenter {
    /// Handle one Agents-scoped command emitted from NSH `ManagementRoot`.
    /// Returns `None` if `cmd` was handled, or `Some(cmd)` to continue routing.
    pub(super) fn handle_nsh_agent_command(
        &mut self,
        cmd: ManagementCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<ManagementCommand> {
        match cmd {
            ManagementCommand::CopyToClipboard { text, notice } => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                self.notice = Some(notice);
                cx.notify();
            }
            ManagementCommand::SelectAgent { agent_id } => {
                self.custom_agent_editor_open = false;
                self.nsh.agent_detail_open = true;
                self.nsh.inline_agent_auth_error = None;
                self.select_management_agent(agent_id, cx);
                cx.notify();
            }
            ManagementCommand::CloseAgentDetail => {
                self.custom_agent_editor_open = false;
                self.nsh.agent_detail_open = false;
                cx.notify();
            }
            ManagementCommand::ToggleAgentEnabled { agent_id, enabled } => {
                self.toggle_agent(agent_id, enabled, cx);
            }
            ManagementCommand::SetAgentAdded { agent_id, added } => {
                self.set_agent_added(agent_id, added, cx);
            }
            ManagementCommand::ProbeAgent { agent_id } => {
                self.probe_agent(agent_id, cx);
            }
            ManagementCommand::ToggleAgentBuiltinTool {
                agent_id,
                tool,
                enabled,
            } => {
                self.toggle_agent_tool(agent_id, tool, enabled, cx);
            }
            ManagementCommand::OpenComputerSettings => {
                cx.emit(ManagementEvent::OpenComputerSettings);
            }
            ManagementCommand::OpenCustomAgentEditor => {
                self.custom_agent_editor_open = true;
                self.nsh.agent_detail_open = false;
                self.selected_agent_id = None;
                self.nsh.bump_custom_agent_editor();
                cx.notify();
            }
            ManagementCommand::CloseCustomAgentEditor => {
                self.custom_agent_editor_open = false;
                self.nsh.agent_detail_open = false;
                cx.notify();
            }
            ManagementCommand::CreateCustomAgent(submit) => {
                self.create_custom_agent_submit(submit, cx);
            }
            ManagementCommand::InstallManagedAgent {
                agent_id,
                upgrading,
            } => {
                self.install_managed_agent(agent_id, upgrading, cx);
            }
            ManagementCommand::CheckManagedAgentUpdate { agent_id } => {
                self.check_managed_agent_update(agent_id, cx);
            }
            ManagementCommand::RollbackManagedAgent { agent_id } => {
                self.rollback_managed_agent(agent_id, cx);
            }
            ManagementCommand::UninstallManagedAgent { agent_id } => {
                self.uninstall_managed_agent(agent_id, cx);
            }
            ManagementCommand::SetAgentProgramPreference {
                agent_id,
                preference,
            } => {
                self.set_agent_program_preference(agent_id, preference, cx);
            }
            ManagementCommand::RefreshAgentAuth => {
                self.load_agent_auth(true, cx);
            }
            ManagementCommand::VerifyAgentAuth => {
                self.verify_agent_auth_context(cx);
            }
            ManagementCommand::RefreshAgentAuthModels => {
                self.refresh_agent_auth_models(cx);
            }
            ManagementCommand::BeginAgentReauthentication => {
                self.begin_agent_reauthentication(cx);
            }
            ManagementCommand::CancelAgentReauthentication => {
                self.cancel_agent_reauthentication(cx);
            }
            ManagementCommand::RequestAgentLogout => {
                self.logout_agent(cx);
            }
            ManagementCommand::CancelAgentLogout => {
                self.cancel_agent_auth_context_logout(cx);
            }
            ManagementCommand::ConfirmAgentLogout => {
                self.confirm_agent_auth_context_logout(cx);
            }
            ManagementCommand::ToggleAgentAuthClearEnv { key } => {
                self.toggle_agent_auth_clear(key, cx);
            }
            ManagementCommand::AuthenticateAgent {
                method_id,
                env_values,
            } => {
                self.authenticate_agent_from_nsh(method_id, env_values, window, cx);
            }
            ManagementCommand::CancelAgentAuthentication {
                agent_id,
                operation_id,
            } => {
                if let Ok(parsed_op_id) =
                    vibex_core::AgentAuthenticationOperationId::parse(operation_id)
                {
                    self.cancel_agent_authentication(agent_id, parsed_op_id, cx);
                }
            }
            ManagementCommand::SubmitAgentAuthManualCallback { callback_url } => {
                self.submit_agent_auth_manual_callback_direct(callback_url, cx);
            }
            ManagementCommand::FocusAgentAuthTerminal => {
                if self.agent_auth_terminal.is_some() {
                    self.nsh.auth_terminal_modal_open = true;
                    self.ensure_agent_auth_terminal_surface(window, cx);
                    cx.notify();
                }
            }
            ManagementCommand::CloseAgentAuthTerminal => {
                self.nsh.auth_terminal_modal_open = false;
                self.close_agent_auth_terminal(cx);
                self.focus_nsh_surface(window, cx);
            }
            ManagementCommand::ClearAgentDefaultModelSource { agent_id } => {
                self.clear_agent_default_model_source(agent_id, cx);
            }
            ManagementCommand::OpenAgentProfileCreator {
                agent_id,
                route_groups_tab,
            } => {
                if self.selected_agent_id.as_deref() != Some(agent_id.as_str()) {
                    self.selected_agent_id = Some(agent_id);
                }
                let tab = if route_groups_tab {
                    ProviderPickerTab::RouteGroups
                } else {
                    ProviderPickerTab::Providers
                };
                self.open_profile_creator_from(window, ProviderPickerOrigin::AgentCard, tab, cx);
            }
            ManagementCommand::OpenAgentNativeImport { agent_id } => {
                if self.selected_agent_id.as_deref() != Some(agent_id.as_str()) {
                    self.selected_agent_id = Some(agent_id.clone());
                }
                let parsed_agent_id = AgentId::parse(agent_id).ok();
                self.import_shared_providers(Vec::new(), parsed_agent_id, cx);
                self.open_native_import_modal(cx);
            }
            ManagementCommand::SelectAgentRouteGroup { route_id } => {
                self.select_agent_route_group(route_id, cx);
            }
            ManagementCommand::SetAgentDefaultRouteGroup { agent_id, route_id } => {
                if self.selected_agent_id.as_deref() != Some(agent_id.as_str()) {
                    self.selected_agent_id = Some(agent_id);
                }
                if let Ok(parsed_route_id) = vibex_core::ModelRouteId::parse(route_id) {
                    self.set_default_agent_route_group(parsed_route_id, cx);
                }
            }
            ManagementCommand::EditAgentRouteGroup { route_id } => {
                if self
                    .model_routes
                    .iter()
                    .any(|route| route.id.as_str() == route_id)
                {
                    self.navigation.active = ManagementSection::Providers;
                    self.providers_sidebar_tab = ProviderSidebarTab::RouteGroups;
                    self.selected_global_route_id = Some(route_id);
                    self.selected_global_provider_id = None;
                    self.route_group_detail_tab = RouteGroupDetailTab::Members;
                    self.provider_create_page_open = false;
                    self.route_group_page_open = false;
                    self.nsh.bump_route_group_form();
                    cx.notify();
                }
            }
            ManagementCommand::UnbindAgentRouteGroup { route_id } => {
                if let (Some(agent_id), Ok(parsed_route_id)) = (
                    self.selected_agent_id
                        .clone()
                        .and_then(|id| vibex_core::AgentId::parse(id).ok()),
                    vibex_core::ModelRouteId::parse(route_id),
                ) {
                    self.try_unbind_model_source(
                        agent_id,
                        super::UnbindModelSource::Route(parsed_route_id),
                        cx,
                    );
                }
            }
            ManagementCommand::ReorderAgentRouteGroups {
                agent_id,
                ordered_route_ids,
            } => {
                self.apply_agent_route_group_order(agent_id, ordered_route_ids, cx);
            }
            ManagementCommand::SelectAgentProviderProfile { profile_id } => {
                self.select_provider_profile(profile_id, cx);
            }
            ManagementCommand::SetAgentDefaultProviderProfile {
                agent_id,
                profile_id,
            } => {
                self.set_default_provider_profile(profile_id, agent_id, cx);
            }
            ManagementCommand::EditAgentSharedProvider { shared_provider_id } => {
                if self
                    .providers
                    .iter()
                    .any(|profile| profile.id.as_str() == shared_provider_id)
                {
                    self.navigation.active = ManagementSection::Providers;
                    self.providers_sidebar_tab = ProviderSidebarTab::Providers;
                    self.selected_global_provider_id = Some(shared_provider_id);
                    self.selected_global_route_id = None;
                    self.provider_detail_tab = ProviderDetailTab::Advanced;
                    self.provider_create_page_open = false;
                    self.route_group_page_open = false;
                    self.nsh.bump_provider_form();
                    cx.notify();
                }
            }
            ManagementCommand::EditAgentProviderProfile { profile_id } => {
                if let Some(profile) = self
                    .snapshot
                    .profiles
                    .iter()
                    .find(|profile| profile.id == profile_id)
                    .cloned()
                {
                    self.open_profile_editor(profile, window, cx);
                }
            }
            ManagementCommand::DuplicateAgentProviderProfile { profile_id } => {
                self.duplicate_provider_profile(profile_id, cx);
            }
            ManagementCommand::TestAgentProviderProfile { profile_id } => {
                if let Some(agent_id) = self
                    .snapshot
                    .profiles
                    .iter()
                    .find(|profile| profile.id == profile_id)
                    .map(|profile| profile.agent_id.clone())
                    .or_else(|| self.selected_agent_id.clone())
                {
                    self.test_provider_profile(profile_id, agent_id, cx);
                }
            }
            ManagementCommand::DeleteAgentProviderProfile { profile_id } => {
                self.delete_agent_provider_profile_direct(profile_id, cx);
            }
            ManagementCommand::ReorderAgentProviderProfiles {
                agent_id,
                ordered_profile_ids,
            } => {
                self.apply_agent_provider_profile_order(&agent_id, ordered_profile_ids, cx);
            }
            other => return Some(other),
        }
        None
    }

    /// Create a custom ACP Agent directly from an NSH `CustomAgentSubmit` payload.
    fn create_custom_agent_submit(&mut self, submit: CustomAgentSubmit, cx: &mut Context<Self>) {
        let id = submit.id.trim().to_string();
        let label = submit.label.trim().to_string();
        let description = submit.description.trim().to_string();
        let command = submit.command.trim().to_string();
        let args = submit
            .args
            .split_whitespace()
            .map(ToString::to_string)
            .collect();
        let mut env = BTreeMap::new();
        for line in submit.env_text.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                self.error = Some(
                    management_locale_text(
                        "Environment variables must use KEY=value, one per line",
                        "环境变量必须使用 KEY=value 格式，每行一个",
                        "環境變數必須使用 KEY=value 格式，每行一個",
                    )
                    .into(),
                );
                cx.notify();
                return;
            };
            let key = key.trim();
            if key.is_empty()
                || !key.bytes().enumerate().all(|(index, byte)| {
                    byte == b'_'
                        || byte.is_ascii_alphabetic()
                        || (index > 0 && byte.is_ascii_digit())
                })
            {
                self.error = Some(
                    management_locale_text(
                        "Environment variable names may contain letters, digits, and underscores",
                        "环境变量名只能包含字母、数字和下划线",
                        "環境變數名稱只能包含字母、數字和底線",
                    )
                    .into(),
                );
                cx.notify();
                return;
            }
            env.insert(key.to_string(), value.trim().to_string());
        }
        let Ok(agent_id) = AgentId::parse(id) else {
            self.error = Some(
                management_locale_text(
                    "Use a lowercase kebab-case Agent id",
                    "Agent ID 必须使用小写短横线格式",
                    "Agent ID 必須使用小寫連字號格式",
                )
                .into(),
            );
            cx.notify();
            return;
        };
        if label.is_empty() || command.is_empty() {
            self.error = Some(
                management_locale_text(
                    "Display name and command are required",
                    "显示名称和命令不能为空",
                    "顯示名稱和命令不能為空",
                )
                .into(),
            );
            cx.notify();
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let active_locale = locale::current_locale();
        let selected_id = agent_id.as_str().to_string();
        self.custom_agent_editor_open = false;
        self.nsh.agent_detail_open = true;
        self.selected_agent_id = Some(selected_id.clone());
        self.begin_simple_task(
            ManagementMutation::AgentToggle(format!("custom:{selected_id}")),
            cx,
            async move {
                backend
                    .management()
                    .create_custom_agent(MutationRequest::new(
                        vibex_core::CustomAgentCreateRequest {
                            agent_id,
                            label,
                            description: (!description.is_empty()).then_some(description),
                            command: vibex_core::AgentCommandConfig { command, args },
                            env,
                        },
                    ))
                    .await
                    .map_err(crate::app::remote_error_into_vibex)?;
                Ok(management_locale_text_for(
                    active_locale,
                    "Custom ACP Agent added",
                    "已添加自定义 ACP Agent",
                    "已新增自訂 ACP Agent",
                )
                .to_string())
            },
        );
    }

    /// Synchronize NSH environment credential draft values into
    /// `agent_auth_inputs` before invoking `authenticate_agent`.
    fn authenticate_agent_from_nsh(
        &mut self,
        method_id: String,
        env_values: BTreeMap<String, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ensure_agent_auth_inputs(window, cx);
        for (key, value) in env_values {
            if let Some(input) = self.agent_auth_inputs.get(&key).cloned() {
                input.update(cx, |state, cx| state.set_value(value, window, cx));
            }
        }
        self.authenticate_agent(method_id, cx);
    }

    /// Forward a manually pasted OAuth callback URL to the remote instance.
    fn submit_agent_auth_manual_callback_direct(
        &mut self,
        callback_url: String,
        cx: &mut Context<Self>,
    ) {
        if self.agent_auth_callback_submitting {
            return;
        }
        let raw_callback = callback_url.trim().to_string();
        if raw_callback.is_empty() {
            return;
        }
        let (Some(backend), Some(operation_id)) = (
            self.backend.clone(),
            self.agent_auth_browser_handoff_operation_id.clone(),
        ) else {
            return;
        };
        let active_locale = locale::current_locale();
        self.agent_auth_callback_submitting = true;
        self.agent_auth_callback_submit_error = None;
        let operation_id_for_check = operation_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .forward_agent_auth_callback(MutationRequest::new(
                    AgentAuthCallbackForwardRequest {
                        operation_id,
                        method: "GET".to_string(),
                        path_and_query: raw_callback,
                        headers: Vec::new(),
                        body_base64: None,
                    },
                ))
                .await
                .map_err(crate::app::remote_error_into_vibex)
        });
        let entity = cx.weak_entity();
        self.agent_auth_callback_submit_task = Some(cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                if this.agent_auth_browser_handoff_operation_id.as_ref()
                    != Some(&operation_id_for_check)
                {
                    return;
                }
                this.agent_auth_callback_submitting = false;
                match outcome {
                    Ok(Ok(response)) if (200..400).contains(&response.status) => {
                        this.agent_auth_callback_submit_error = None;
                        this.nsh.bump_auth_callback_handoff();
                        this.notice = Some(
                            management_locale_text_for(
                                active_locale,
                                "Sign-in callback forwarded to remote instance",
                                "登录回调已转发到远程实例，等待验证完成",
                                "登入回呼已轉發至遠端實例，等待驗證完成",
                            )
                            .to_string(),
                        );
                    }
                    Ok(Ok(response)) => {
                        this.agent_auth_callback_submit_error = Some(format!(
                            "{}: HTTP {}",
                            management_locale_text_for(
                                active_locale,
                                "Remote callback returned an unexpected status",
                                "远程回调返回了异常状态",
                                "遠端回呼傳回了異常狀態",
                            ),
                            response.status
                        ));
                    }
                    Ok(Err(error)) => {
                        this.agent_auth_callback_submit_error =
                            Some(format!("{}: {}", error.code, error.message));
                    }
                    Err(error) => {
                        this.agent_auth_callback_submit_error = Some(format!(
                            "{}: {error}",
                            management_locale_text_for(
                                active_locale,
                                "Callback forwarding failed",
                                "回调转发失败",
                                "回呼轉發失敗",
                            )
                        ));
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Persist a new Route Group display order for `agent_id` and emit
    /// `ManagementEvent::RouteGroupOrderChanged`.
    fn apply_agent_route_group_order(
        &mut self,
        agent_id: String,
        ordered_route_ids: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        for (index, route_id) in ordered_route_ids.iter().enumerate() {
            self.route_group_display_order.insert(
                route_group_order_key(&agent_id, route_id),
                i64::try_from(index).expect("route group order index fits in i64"),
            );
        }
        cx.emit(ManagementEvent::RouteGroupOrderChanged {
            agent_id,
            ordered_route_ids,
        });
        cx.notify();
    }

    /// Persist a new Provider Profile display order for `agent_id`, appending
    /// any hidden profiles recorded on that Agent so the backend receives the
    /// complete set required by `set_agent_model_provider_display_order`.
    fn apply_agent_provider_profile_order(
        &mut self,
        agent_id: &str,
        mut ordered_profile_ids: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        let all_rows = self.provider_rows_for_agent(agent_id);
        for row in all_rows {
            if !ordered_profile_ids.iter().any(|id| id == &row.id) {
                ordered_profile_ids.push(row.id);
            }
        }
        self.persist_provider_profile_order(agent_id, ordered_profile_ids, cx);
    }

    /// Delete one Agent provider profile directly (after NSH confirmation modal).
    fn delete_agent_provider_profile_direct(&mut self, profile_id: String, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let agent_id = self
            .provider_profiles
            .iter()
            .find(|profile| profile.id.as_str() == profile_id)
            .map(|profile| profile.agent_id.clone());
        let Ok(provider_profile_id) = vibex_core::ProviderProfileId::parse(profile_id.clone())
        else {
            return;
        };
        let Some(agent_id) = agent_id else {
            self.error = Some(
                management_error_text(
                    "Provider configuration is no longer listed",
                    "供应商配置已不在列表中",
                    "供應商配置已不在清單中",
                )
                .into(),
            );
            cx.notify();
            return;
        };
        let active_locale = locale::current_locale();
        self.begin_simple_task(
            ManagementMutation::ProfileDelete(profile_id),
            cx,
            async move {
                backend
                    .management()
                    .delete_agent_model_provider_profile(MutationRequest::new(
                        vibex_core::AgentModelProviderProfileDeleteRequest {
                            agent_id,
                            provider_profile_id,
                        },
                    ))
                    .await
                    .map_err(crate::app::remote_error_into_vibex)?;
                Ok(management_locale_text_for(
                    active_locale,
                    "Provider configuration deleted",
                    "供应商配置已删除",
                    "供應商配置已刪除",
                )
                .into())
            },
        );
    }
}
