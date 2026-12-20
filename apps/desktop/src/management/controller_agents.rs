//! Modular Agents controller handling NSH Config Center commands for the
//! Agents section (`ManagementCommand`).
//!
//! Keeps all backend mutations, authentication operations, custom ACP Agent
//! registration, reorder persistence, and shared GPUI dialogs on the
//! authoritative `ManagementCenter` controller while decoupling forms from
//! legacy GPUI `InputState` entities.

use std::collections::BTreeMap;

use gpui::{ClipboardItem, Context, Window};
use vibex_backend::{AgentModelOwnedCatalogRequest, MutationRequest};
use vibex_core::{
    AgentAuthCallbackForwardRequest, AgentId, ProviderConfiguredModel, ProviderModelCapabilities,
    ProviderModelReasoningEfforts, ProviderModelWireApi, VibexError,
};
use vibex_desktop_model::ManagementSection;
use vibex_management_ui::{
    AgentProfileModalSubmit, AgentProfileModelItem, AgentProviderModalMode, AgentProviderModalTab,
    CustomAgentSubmit, ManagementCommand, RouteGroupFormSubmit,
};

use crate::locale;

use super::{
    ManagementCenter, ManagementEvent, ManagementMutation, PROVIDER_OPTION_HEADER_OVERRIDE,
    PROVIDER_OPTION_WEBSITE_URL, ProfileHeaderOverrideValue, ProjectionCredentialSurface,
    ProviderDetailTab, ProviderSidebarTab, RouteGroupDetailTab, agent_uses_shared_provider,
    configured_models_from_preset, management_error_text, management_locale_text,
    management_locale_text_for, management_model_count, management_off_thread,
    normalized_provider_models, parse_gateway_token_limit, parse_profile_header_override,
    route_group_order_key, serialize_profile_header_override, with_provider_option,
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
            ManagementCommand::SetAgentUpdateModeOverride {
                agent_id,
                mode_override,
            } => {
                self.set_agent_update_mode_override(agent_id, mode_override, cx);
            }
            ManagementCommand::SetAgentUpdatePinned { agent_id, pinned } => {
                self.set_agent_update_pinned(agent_id, pinned, cx);
            }
            ManagementCommand::ClearAgentSkippedVersion { agent_id } => {
                self.clear_agent_skipped_version(agent_id, cx);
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
                self.open_nsh_agent_profile_creator(agent_id, route_groups_tab, cx);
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
                    self.open_nsh_agent_profile_editor(profile, cx);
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
            ManagementCommand::CloseAgentProviderModal => {
                self.nsh.agent_provider_modal.open = false;
                self.nsh.agent_provider_modal.error = None;
                self.profile_secret_task = None;
                cx.notify();
            }
            ManagementCommand::BindAgentExistingProvider {
                agent_id,
                shared_provider_id,
            } => {
                self.bind_nsh_agent_existing_provider(agent_id, shared_provider_id, cx);
            }
            ManagementCommand::BindAgentExistingRouteGroup { agent_id, route_id } => {
                self.bind_nsh_agent_existing_route_group(agent_id, route_id, cx);
            }
            ManagementCommand::OpenAgentNewRouteGroupFromPicker { agent_id } => {
                self.open_nsh_agent_route_group_creator(agent_id, cx);
            }
            ManagementCommand::OpenSharedProviderFromAgentModal { shared_provider_id } => {
                self.nsh.agent_provider_modal.open = false;
                self.nsh.agent_provider_modal.error = None;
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
                }
                cx.notify();
            }
            ManagementCommand::FetchAgentProfileModalModels {
                agent_id,
                editing_profile_id,
                preset_id,
                base_url,
                api_key,
                protocol_base_urls,
                headers,
                configured_models,
            } => {
                self.fetch_nsh_agent_profile_models(
                    agent_id,
                    editing_profile_id,
                    preset_id,
                    base_url,
                    api_key,
                    protocol_base_urls,
                    headers,
                    configured_models,
                    cx,
                );
            }
            ManagementCommand::TestAgentProfileModalConnection(submit) => {
                self.test_nsh_agent_profile_connection(*submit, cx);
            }
            ManagementCommand::DetectAgentProfileModalApis {
                agent_id,
                base_url,
                api_key,
                no_key,
                protocol_base_urls,
                headers,
            } => {
                self.detect_nsh_agent_profile_apis(
                    agent_id,
                    base_url,
                    api_key,
                    no_key,
                    protocol_base_urls,
                    headers,
                    cx,
                );
            }
            ManagementCommand::SaveAgentProfileModal(submit) => {
                self.save_nsh_agent_profile_modal(*submit, cx);
            }
            ManagementCommand::SaveAgentRouteGroupModal { agent_id, submit } => {
                self.save_nsh_agent_route_group_modal(agent_id, *submit, cx);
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

    /// Open the NSH root-layer "New route group" modal directly for an Agent.
    pub(super) fn open_nsh_agent_route_group_creator(
        &mut self,
        agent_id: String,
        cx: &mut Context<Self>,
    ) {
        self.selected_agent_id = Some(agent_id.clone());
        self.selected_provider_profile_id = None;
        self.sync_projection_editor();
        self.profile_secret_task = None;

        let next_nonce = self.nsh.agent_provider_modal.nonce.wrapping_add(1).max(1);
        self.nsh.agent_provider_modal = super::nsh_bridge::AgentProviderModalHostState {
            open: true,
            nonce: next_nonce,
            agent_id,
            initial_mode: AgentProviderModalMode::CreateRouteGroup,
            initial_tab: AgentProviderModalTab::RouteGroups,
            editing_profile_id: None,
            shared_profile_id: None,
            display_name: String::new(),
            note: String::new(),
            website_url: String::new(),
            base_url: String::new(),
            secret_configured: false,
            secret_loaded: None,
            protocol_base_urls: Vec::new(),
            headers: Vec::new(),
            provider_options: vibex_core::ProviderOptions::empty(),
            configured_models: Vec::new(),
            fetched_nonce: 0,
            fetched_models: Vec::new(),
            detected_wire_api: None,
            error: None,
        };
        self.error = None;
        cx.notify();
    }

    fn save_nsh_agent_route_group_modal(
        &mut self,
        agent_id: String,
        submit: RouteGroupFormSubmit,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            self.nsh.agent_provider_modal.error = Some(
                management_error_text(
                    "Management runtime is not connected",
                    "配置中心运行时未连接",
                    "配置中心執行階段未連線",
                )
                .to_string(),
            );
            cx.notify();
            return;
        };
        if self.mutation.is_some() {
            return;
        }
        let Ok(parsed_agent_id) = AgentId::parse(agent_id) else {
            self.nsh.agent_provider_modal.error = Some(
                management_error_text(
                    "Select an Agent before creating a route group",
                    "请先选择 Agent，再创建路由组",
                    "請先選擇 Agent，再建立路由組",
                )
                .to_string(),
            );
            cx.notify();
            return;
        };
        let name = submit.display_name.trim().to_string();
        if name.is_empty() {
            self.nsh.agent_provider_modal.error = Some(
                management_error_text(
                    "Route group name is required",
                    "请填写路由组名称",
                    "請填寫路由組名稱",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }
        let mut members = Vec::new();
        for (idx, m) in submit.members.into_iter().enumerate() {
            let Ok(provider_id) = vibex_core::ModelProviderProfileId::parse(m.provider_id) else {
                continue;
            };
            let mut member = vibex_core::ModelRouteMember::new(provider_id, m.model_id, idx as i64);
            member.weight = m.weight.max(1);
            member.enabled = m.enabled;
            member.reasoning_effort = m
                .reasoning_effort
                .map(|e| vibex_management_ui::reasoning_effort_label(e).to_string());
            members.push(member);
        }
        if !members.iter().any(|m| m.enabled) {
            self.nsh.agent_provider_modal.error = Some(
                management_locale_text(
                    "Add at least one enabled Provider model to this route group",
                    "请至少添加一个已启用的供应商模型到路由组",
                    "請至少新增一個已啟用的供應商模型到路由組",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }

        let parse_positive_u64 = |raw: &str| -> Option<u64> {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                None
            } else {
                trimmed.parse::<u64>().ok().filter(|v| *v > 0)
            }
        };
        let first_token_timeout_ms = parse_positive_u64(&submit.first_token_timeout_ms);
        let patience_ms = parse_positive_u64(&submit.patience_ms);
        let context_tokens =
            parse_positive_u64(&submit.context_tokens).and_then(|v| u32::try_from(v).ok());
        let token_limit = if submit.token_limit_amount.trim().is_empty() {
            None
        } else {
            match parse_gateway_token_limit(&submit.token_limit_amount, submit.token_limit_window) {
                Ok(limit) => Some(limit),
                Err(msg) => {
                    self.nsh.agent_provider_modal.error = Some(msg.to_string());
                    cx.notify();
                    return;
                }
            }
        };

        let mut route = vibex_core::ModelRoute {
            kind: vibex_core::RouteKind::ModelGroup,
            status: vibex_core::RouteStatus::Enabled,
            ..Default::default()
        };
        route.display_name = name.clone();
        route.agent_model_id = Some(name);
        route.strategy = submit.strategy;
        route.pin = if submit.pin_session {
            vibex_core::GatewayPinScope::Conversation
        } else {
            vibex_core::GatewayPinScope::Off
        };
        route.failover = if submit.auto_failover {
            vibex_core::GatewayFailover::Auto
        } else {
            vibex_core::GatewayFailover::Ask
        };
        route.first_token_timeout_ms = first_token_timeout_ms;
        route.patience_ms = patience_ms;
        route.context_tokens = context_tokens;
        route.token_limit = token_limit;
        route.unlists = submit.hidden;
        route.sink = submit.use_as_sink;
        route.members = members;
        if route.strategy == vibex_core::RouteStrategy::Manual {
            route.pick_member_id = route
                .members
                .iter()
                .find(|m| m.enabled)
                .or_else(|| route.members.first())
                .map(|m| m.id.clone());
        } else {
            route.pick_member_id = None;
        }

        let make_default = self
            .resolved_agent_default_source(parsed_agent_id.as_str())
            .is_none();
        let active_locale = locale::current_locale();
        let expected_nonce = self.nsh.agent_provider_modal.nonce;
        self.error = None;
        self.nsh.agent_provider_modal.error = None;
        self.mutation = Some(ManagementMutation::Gateway);
        cx.notify();

        let entity = cx.weak_entity();
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = management_off_thread(cx, async move {
                let saved = backend
                    .management()
                    .create_model_route(MutationRequest::new(route))
                    .await?;
                backend
                    .management()
                    .bind_agent_model_route(MutationRequest::new(
                        vibex_core::AgentModelRouteBindRequest {
                            agent_id: parsed_agent_id,
                            model_route_id: saved.id.clone(),
                            make_default,
                        },
                    ))
                    .await?;
                Ok::<_, vibex_backend::BackendError>(saved)
            })
            .await
            .map_err(crate::app::remote_error_into_vibex);
            let _ = entity.update(cx, |this, cx| {
                this.mutation = None;
                match outcome {
                    Ok(saved) => {
                        let display_name = saved.display_name.clone();
                        this.selected_agent_route_id = Some(saved.id.to_string());
                        this.selected_global_route_id = Some(saved.id.to_string());
                        this.nsh.agent_provider_modal.open = false;
                        this.nsh.agent_provider_modal.error = None;
                        this.notice = Some(format!(
                            "{} · {}",
                            management_locale_text_for(
                                active_locale,
                                "Route group created and enabled",
                                "路由组已创建并已启用",
                                "路由組已建立並已啟用",
                            ),
                            display_name
                        ));
                        cx.notify();
                        this.refresh(cx);
                    }
                    Err(error) => {
                        let msg = format!("{}: {}", error.code, error.message);
                        if this.nsh.agent_provider_modal.open
                            && this.nsh.agent_provider_modal.nonce == expected_nonce
                        {
                            this.nsh.agent_provider_modal.error = Some(msg);
                        } else {
                            this.error = Some(msg);
                        }
                        cx.notify();
                    }
                }
            });
        }));
    }

    /// Open the NSH root-layer "Add Configuration" picker modal for an Agent.
    pub(super) fn open_nsh_agent_profile_creator(
        &mut self,
        agent_id: String,
        route_groups_tab: bool,
        cx: &mut Context<Self>,
    ) {
        self.selected_agent_id = Some(agent_id.clone());
        self.selected_provider_profile_id = None;
        self.sync_projection_editor();
        self.profile_secret_task = None;

        let next_nonce = self.nsh.agent_provider_modal.nonce.wrapping_add(1).max(1);
        self.nsh.agent_provider_modal = super::nsh_bridge::AgentProviderModalHostState {
            open: true,
            nonce: next_nonce,
            agent_id,
            initial_mode: AgentProviderModalMode::Picker,
            initial_tab: if route_groups_tab {
                AgentProviderModalTab::RouteGroups
            } else {
                AgentProviderModalTab::Providers
            },
            editing_profile_id: None,
            shared_profile_id: None,
            display_name: String::new(),
            note: String::new(),
            website_url: String::new(),
            base_url: String::new(),
            secret_configured: false,
            secret_loaded: None,
            protocol_base_urls: Vec::new(),
            headers: Vec::new(),
            provider_options: vibex_core::ProviderOptions::empty(),
            configured_models: Vec::new(),
            fetched_nonce: 0,
            fetched_models: Vec::new(),
            detected_wire_api: None,
            error: None,
        };
        self.error = None;
        cx.notify();
    }

    /// Open the NSH root-layer "Edit Model Provider" form modal for a saved
    /// Agent provider profile.
    pub(super) fn open_nsh_agent_profile_editor(
        &mut self,
        profile: vibex_desktop_model::ProviderProfileProjection,
        cx: &mut Context<Self>,
    ) {
        self.select_provider_profile(profile.id.clone(), cx);
        self.sync_projection_editor();
        self.profile_secret_task = None;

        let full_profile = self
            .provider_profiles
            .iter()
            .find(|candidate| candidate.id.as_str() == profile.id)
            .cloned();
        let provider_options = full_profile
            .as_ref()
            .map(|p| p.provider_options.clone())
            .unwrap_or_else(vibex_core::ProviderOptions::empty);
        let website_url = provider_options
            .entries
            .iter()
            .find(|entry| entry.key == PROVIDER_OPTION_WEBSITE_URL)
            .map(|entry| entry.value.clone())
            .unwrap_or_default();
        let protocol_base_urls: Vec<(ProviderModelWireApi, String)> = ProviderModelWireApi::ALL
            .into_iter()
            .filter_map(|wire| {
                let key = wire.protocol_base_url_option_key();
                provider_options
                    .entries
                    .iter()
                    .find(|entry| entry.key == key)
                    .map(|entry| (wire, entry.value.clone()))
            })
            .collect();
        let headers: Vec<(String, String)> = provider_options
            .entries
            .iter()
            .find(|entry| entry.key == PROVIDER_OPTION_HEADER_OVERRIDE)
            .map(|entry| {
                parse_profile_header_override(&entry.value)
                    .into_iter()
                    .filter_map(|(k, v)| match v {
                        ProfileHeaderOverrideValue::Literal(s) => Some((k, s)),
                        ProfileHeaderOverrideValue::Variable(_) => None,
                    })
                    .collect()
            })
            .unwrap_or_default();

        let accepts_wire = !self.projection_editor.supported_wire_apis().is_empty();
        let configured_models: Vec<AgentProfileModelItem> = full_profile
            .as_ref()
            .map(|p| {
                p.configured_models
                    .iter()
                    .map(|model| {
                        let wire_api = model.wire_api.filter(|w| {
                            !accepts_wire || self.projection_editor.accepts_wire_api(*w)
                        });
                        configured_model_to_item(model, wire_api, true)
                    })
                    .collect()
            })
            .unwrap_or_default();

        let shared_profile_id = self
            .provider_bindings
            .iter()
            .find(|binding| {
                binding
                    .legacy_provider_profile_id
                    .as_ref()
                    .is_some_and(|id| id.as_str() == profile.id)
            })
            .and_then(|binding| binding.model_provider_profile_id.clone())
            .or_else(|| {
                self.providers
                    .iter()
                    .find(|p| {
                        p.legacy_provider_profile_id
                            .as_ref()
                            .is_some_and(|id| id.as_str() == profile.id)
                    })
                    .map(|p| p.id.clone())
            })
            .map(|id| id.as_str().to_string());

        let next_nonce = self.nsh.agent_provider_modal.nonce.wrapping_add(1).max(1);
        let agent_id = profile.agent_id.clone();
        let profile_id = profile.id.clone();
        let secret_configured = profile.secret_configured;

        self.nsh.agent_provider_modal = super::nsh_bridge::AgentProviderModalHostState {
            open: true,
            nonce: next_nonce,
            agent_id: agent_id.clone(),
            initial_mode: AgentProviderModalMode::Form,
            initial_tab: AgentProviderModalTab::Providers,
            editing_profile_id: Some(profile_id.clone()),
            shared_profile_id,
            display_name: profile.display_name,
            note: profile.account_alias.unwrap_or_default(),
            website_url,
            base_url: profile.base_url.unwrap_or_default(),
            secret_configured,
            secret_loaded: None,
            protocol_base_urls,
            headers,
            provider_options,
            configured_models,
            fetched_nonce: 0,
            fetched_models: Vec::new(),
            detected_wire_api: None,
            error: None,
        };
        self.error = None;
        if secret_configured {
            self.load_nsh_profile_secret(agent_id, profile_id, next_nonce, cx);
        }
        cx.notify();
    }

    fn load_nsh_profile_secret(
        &mut self,
        agent_id: String,
        profile_id: String,
        expected_nonce: u64,
        cx: &mut Context<Self>,
    ) {
        let (Ok(provider_profile_id), Ok(agent_id), Some(backend)) = (
            vibex_core::ProviderProfileId::parse(profile_id),
            AgentId::parse(agent_id),
            self.backend.clone(),
        ) else {
            return;
        };
        let entity = cx.weak_entity();
        self.profile_secret_task = Some(cx.spawn(async move |_, cx| {
            let outcome = management_off_thread(cx, async move {
                backend
                    .management()
                    .get_agent_model_provider_profile_secret_value(
                        vibex_core::AgentModelProviderProfileSecretValueRequest {
                            agent_id,
                            provider_profile_id,
                        },
                    )
                    .await
            })
            .await;
            let _ = entity.update(cx, |this, cx| {
                if !this.nsh.agent_provider_modal.open
                    || this.nsh.agent_provider_modal.nonce != expected_nonce
                {
                    return;
                }
                let Ok(response) = outcome else {
                    return;
                };
                if let Some(secret) = response.value.filter(|value| !value.trim().is_empty()) {
                    this.nsh.agent_provider_modal.secret_loaded = Some(secret);
                    cx.notify();
                }
            });
        }));
    }

    fn bind_nsh_agent_existing_provider(
        &mut self,
        agent_id: String,
        shared_provider_id: String,
        cx: &mut Context<Self>,
    ) {
        let (Ok(parsed_agent_id), Ok(provider_id)) = (
            AgentId::parse(agent_id),
            vibex_core::ModelProviderProfileId::parse(shared_provider_id),
        ) else {
            return;
        };
        let already_using = self
            .providers
            .iter()
            .find(|profile| profile.id == provider_id)
            .is_some_and(|profile| {
                agent_uses_shared_provider(&parsed_agent_id, profile, &self.provider_bindings)
            });
        if already_using {
            self.nsh.agent_provider_modal.open = false;
            cx.notify();
            return;
        }
        let profile_id = self
            .providers
            .iter()
            .find(|profile| profile.id == provider_id)
            .and_then(|profile| profile.legacy_provider_profile_id.clone())
            .unwrap_or_else(vibex_core::ProviderProfileId::new);
        self.nsh.agent_provider_modal.open = false;
        self.bind_provider_to_agent(parsed_agent_id, profile_id, Some(provider_id), cx);
    }

    fn bind_nsh_agent_existing_route_group(
        &mut self,
        agent_id: String,
        route_id: String,
        cx: &mut Context<Self>,
    ) {
        let (Ok(parsed_agent_id), Ok(parsed_route_id)) = (
            AgentId::parse(agent_id),
            vibex_core::ModelRouteId::parse(route_id),
        ) else {
            return;
        };
        self.nsh.agent_provider_modal.open = false;
        self.bind_route_group(parsed_agent_id, parsed_route_id, cx);
    }

    #[allow(clippy::too_many_arguments)]
    fn fetch_nsh_agent_profile_models(
        &mut self,
        agent_id: String,
        editing_profile_id: Option<String>,
        preset_id: Option<String>,
        base_url: String,
        api_key: String,
        protocol_base_urls: Vec<(ProviderModelWireApi, String)>,
        headers: Vec<(String, String)>,
        configured_models: Vec<AgentProfileModelItem>,
        cx: &mut Context<Self>,
    ) {
        let Ok(parsed_agent_id) = AgentId::parse(agent_id.clone()) else {
            self.nsh.agent_provider_modal.error = Some(
                management_error_text(
                    "Select an Agent before fetching models",
                    "请先选择 Agent，再拉取模型",
                    "請先選擇 Agent，再擷取模型",
                )
                .to_string(),
            );
            cx.notify();
            return;
        };
        let Some(backend) = self.backend.clone() else {
            self.nsh.agent_provider_modal.error = Some(
                management_error_text(
                    "Management runtime is not connected",
                    "配置中心运行时未连接",
                    "配置中心執行階段未連線",
                )
                .to_string(),
            );
            cx.notify();
            return;
        };
        if self.mutation.is_some() {
            return;
        }
        let agent_owns_catalog = vibex_core::agent_owns_model_catalog(&parsed_agent_id);
        let parsed_profile_id = editing_profile_id
            .as_deref()
            .and_then(|id| vibex_core::ProviderProfileId::parse(id.to_string()).ok());
        let expected_nonce = self.nsh.agent_provider_modal.nonce;
        let preset_for_filter = preset_id
            .as_deref()
            .and_then(|id| self.provider_preset_by_id(id));
        let active_locale = locale::current_locale();

        let use_saved_profile = parsed_profile_id.is_some()
            && (agent_owns_catalog
                || (base_url.trim() == self.nsh.agent_provider_modal.base_url.trim()
                    && (api_key.trim().is_empty()
                        || self.nsh.agent_provider_modal.secret_loaded.as_deref()
                            == Some(api_key.trim()))));

        self.nsh.agent_provider_modal.error = None;
        self.error = None;
        let probe_key = if let Some(pid) = editing_profile_id.as_deref() {
            format!("models:{pid}")
        } else {
            format!("draft-models:{agent_id}")
        };
        self.mutation = Some(ManagementMutation::ProviderProbe(probe_key));

        let mut provider_options = self.nsh.agent_provider_modal.provider_options.clone();
        for (wire_api, url) in &protocol_base_urls {
            let trimmed = url.trim();
            provider_options = with_provider_option(
                provider_options,
                &wire_api.protocol_base_url_option_key(),
                (!trimmed.is_empty()).then(|| trimmed.to_string()),
            );
        }
        let header_entries: Vec<(String, ProfileHeaderOverrideValue)> = headers
            .iter()
            .filter(|(k, _)| !k.trim().is_empty())
            .map(|(k, v)| {
                (
                    k.trim().to_string(),
                    ProfileHeaderOverrideValue::Literal(v.clone()),
                )
            })
            .collect();
        if !header_entries.is_empty() {
            provider_options = with_provider_option(
                provider_options,
                PROVIDER_OPTION_HEADER_OVERRIDE,
                Some(serialize_profile_header_override(&header_entries)),
            );
        }
        let configured_vec = normalized_provider_models(
            &configured_models
                .iter()
                .map(item_to_configured_model)
                .collect::<Vec<_>>(),
        );
        let entity = cx.weak_entity();

        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            if use_saved_profile && let Some(provider_profile_id) = parsed_profile_id {
                if agent_owns_catalog {
                    backend
                        .agent()
                        .discover_agent_owned_model_catalog(AgentModelOwnedCatalogRequest {
                            agent_id: parsed_agent_id,
                            provider_profile_id,
                        })
                        .await
                        .map_err(crate::app::remote_error_into_vibex)
                } else {
                    backend
                        .management()
                        .fetch_agent_model_provider_profile_models(
                            vibex_core::AgentModelProviderProfileFetchModelsRequest {
                                agent_id: parsed_agent_id,
                                provider_profile_id,
                            },
                        )
                        .await
                        .map(|response| response.models)
                        .map_err(crate::app::remote_error_into_vibex)
                }
            } else {
                backend
                    .management()
                    .fetch_agent_model_provider_draft_models(
                        vibex_core::AgentModelProviderDraftFetchModelsRequest {
                            agent_id: parsed_agent_id,
                            base_url: base_url.trim().to_string(),
                            api_key: api_key.trim().to_string(),
                            configured_models: configured_vec,
                            provider_options: Some(provider_options),
                        },
                    )
                    .await
                    .map(|response| response.models)
                    .map_err(crate::app::remote_error_into_vibex)
            }
        });

        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                this.mutation = None;
                if !this.nsh.agent_provider_modal.open
                    || this.nsh.agent_provider_modal.nonce != expected_nonce
                {
                    cx.notify();
                    return;
                }
                match outcome {
                    Ok(Ok(models)) => {
                        let filtered = match preset_for_filter.as_ref() {
                            Some(preset) => configured_models_from_preset(
                                preset,
                                &models.iter().map(|m| m.id.clone()).collect::<Vec<_>>(),
                            ),
                            None => models,
                        };
                        let count = filtered.len();
                        this.nsh.agent_provider_modal.fetched_models = filtered
                            .iter()
                            .map(|m| configured_model_to_item(m, m.wire_api, false))
                            .collect();
                        this.nsh.agent_provider_modal.fetched_nonce = this
                            .nsh
                            .agent_provider_modal
                            .fetched_nonce
                            .wrapping_add(1)
                            .max(1);
                        this.notice = Some(match active_locale {
                            crate::locale::ResolvedLocale::En => {
                                format!("Fetched {count} model(s)")
                            }
                            crate::locale::ResolvedLocale::ZhCn => format!("已拉取 {count} 个模型"),
                            crate::locale::ResolvedLocale::ZhTw => format!("已擷取 {count} 個模型"),
                            _ => format!("Fetched {count} model(s)"),
                        });
                    }
                    Ok(Err(error)) => {
                        this.nsh.agent_provider_modal.error =
                            Some(format!("{}: {}", error.code, error.message));
                    }
                    Err(error) => {
                        this.nsh.agent_provider_modal.error = Some(format!(
                            "{}: {error}",
                            management_error_text(
                                "Model detection failed",
                                "模型探测失败",
                                "模型探測失敗",
                            )
                        ));
                    }
                }
                cx.notify();
            });
        }));
    }

    fn test_nsh_agent_profile_connection(
        &mut self,
        submit: AgentProfileModalSubmit,
        cx: &mut Context<Self>,
    ) {
        if let Some(profile_id) = submit.editing_profile_id.clone()
            && !submit.secret_edited
            && !submit.secret_clear
            && submit.base_url.trim() == self.nsh.agent_provider_modal.base_url.trim()
        {
            self.test_provider_profile(profile_id, submit.agent_id, cx);
            return;
        }
        let Ok(agent_id) = AgentId::parse(submit.agent_id.clone()) else {
            self.nsh.agent_provider_modal.error = Some(
                management_error_text(
                    "Agent identity is invalid",
                    "Agent 标识无效",
                    "Agent 識別碼無效",
                )
                .to_string(),
            );
            cx.notify();
            return;
        };
        let base_url = submit.base_url.trim().to_string();
        let api_key = submit.api_key.trim().to_string();
        if base_url.is_empty() || (!submit.no_key && api_key.is_empty()) {
            self.nsh.agent_provider_modal.error = Some(
                if base_url.is_empty() {
                    management_error_text(
                        "Enter a request URL before testing",
                        "请先填写接口地址再测试",
                        "請先填寫介面位址再測試",
                    )
                } else {
                    management_error_text(
                        "Enter a request URL and a key before testing",
                        "请先填写接口地址和 Key 再测试",
                        "請先填寫介面位址和 Key 再測試",
                    )
                }
                .to_string(),
            );
            cx.notify();
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.mutation.is_some() {
            return;
        }
        let expected_nonce = self.nsh.agent_provider_modal.nonce;
        self.mutation = Some(ManagementMutation::ProviderProbe(format!(
            "draft-test:{}",
            agent_id.as_str()
        )));
        self.nsh.agent_provider_modal.error = None;
        self.error = None;
        self.notice = None;
        let configured_models: Vec<ProviderConfiguredModel> = submit
            .configured_models
            .iter()
            .map(item_to_configured_model)
            .collect();
        let provider_options = Some(self.nsh.agent_provider_modal.provider_options.clone());
        let entity = cx.weak_entity();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .fetch_agent_model_provider_draft_models(
                    vibex_core::AgentModelProviderDraftFetchModelsRequest {
                        agent_id,
                        base_url,
                        api_key,
                        configured_models,
                        provider_options,
                    },
                )
                .await
                .map_err(crate::app::remote_error_into_vibex)
        });
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            let failed =
                management_error_text("Connection test failed", "连接测试失败", "連線測試失敗");
            let _ = entity.update(cx, |this, cx| {
                this.mutation = None;
                match outcome {
                    Ok(Ok(response)) => {
                        let latency = response
                            .diagnostics
                            .iter()
                            .find(|diagnostic| diagnostic.key == "latencyMs")
                            .map(|diagnostic| format!(" · {} ms", diagnostic.value))
                            .unwrap_or_default();
                        this.notice = Some(format!(
                            "{} · {}{latency}",
                            management_locale_text("Connection passed", "连接通过", "連線通過"),
                            management_model_count(response.models.len())
                        ));
                    }
                    Ok(Err(error)) => {
                        let msg = format!("{failed}: {}: {}", error.code, error.message);
                        if this.nsh.agent_provider_modal.open
                            && this.nsh.agent_provider_modal.nonce == expected_nonce
                        {
                            this.nsh.agent_provider_modal.error = Some(msg);
                        } else {
                            this.error = Some(msg);
                        }
                    }
                    Err(error) => {
                        let msg = format!("{failed}: {error}");
                        if this.nsh.agent_provider_modal.open
                            && this.nsh.agent_provider_modal.nonce == expected_nonce
                        {
                            this.nsh.agent_provider_modal.error = Some(msg);
                        } else {
                            this.error = Some(msg);
                        }
                    }
                }
                cx.notify();
            });
        }));
    }

    #[allow(clippy::too_many_arguments)]
    fn detect_nsh_agent_profile_apis(
        &mut self,
        agent_id: String,
        base_url: String,
        api_key: String,
        no_key: bool,
        protocol_base_urls: Vec<(ProviderModelWireApi, String)>,
        headers: Vec<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        let Ok(agent_id) = AgentId::parse(agent_id) else {
            return;
        };
        let base_url = base_url.trim().to_string();
        let api_key = api_key.trim().to_string();
        if base_url.is_empty() || (!no_key && api_key.is_empty()) {
            self.nsh.agent_provider_modal.error = Some(
                if base_url.is_empty() {
                    management_error_text(
                        "Enter a request URL before detecting",
                        "请先填写接口地址再检测",
                        "請先填寫介面位址再偵測",
                    )
                } else {
                    management_error_text(
                        "Enter a request URL and a key before detecting",
                        "请先填写接口地址和 Key 再检测",
                        "請先填寫介面位址和 Key 再偵測",
                    )
                }
                .to_string(),
            );
            cx.notify();
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.mutation.is_some() {
            return;
        }
        let expected_nonce = self.nsh.agent_provider_modal.nonce;
        self.mutation = Some(ManagementMutation::ProviderProbe(format!(
            "detect:{}",
            agent_id.as_str()
        )));
        self.nsh.agent_provider_modal.error = None;
        self.error = None;
        self.notice = None;

        let mut provider_options = self.nsh.agent_provider_modal.provider_options.clone();
        for (wire_api, url) in &protocol_base_urls {
            let trimmed = url.trim();
            provider_options = with_provider_option(
                provider_options,
                &wire_api.protocol_base_url_option_key(),
                (!trimmed.is_empty()).then(|| trimmed.to_string()),
            );
        }
        let header_entries: Vec<(String, ProfileHeaderOverrideValue)> = headers
            .iter()
            .filter(|(k, _)| !k.trim().is_empty())
            .map(|(k, v)| {
                (
                    k.trim().to_string(),
                    ProfileHeaderOverrideValue::Literal(v.clone()),
                )
            })
            .collect();
        if !header_entries.is_empty() {
            provider_options = with_provider_option(
                provider_options,
                PROVIDER_OPTION_HEADER_OVERRIDE,
                Some(serialize_profile_header_override(&header_entries)),
            );
        }

        let mut candidates = Vec::new();
        for wire_api in ProviderModelWireApi::ALL {
            if self.projection_editor.accepts_wire_api(wire_api) {
                candidates.push(wire_api);
            }
        }
        for wire_api in ProviderModelWireApi::ALL {
            if !candidates.contains(&wire_api) {
                candidates.push(wire_api);
            }
        }
        let entity = cx.weak_entity();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            for wire_api in candidates {
                let probe = ProviderConfiguredModel {
                    id: "__vibex_probe__".to_string(),
                    display_name: None,
                    enabled: true,
                    wire_api: Some(wire_api),
                    capabilities: Default::default(),
                };
                let outcome = backend
                    .management()
                    .fetch_agent_model_provider_draft_models(
                        vibex_core::AgentModelProviderDraftFetchModelsRequest {
                            agent_id: agent_id.clone(),
                            base_url: base_url.clone(),
                            api_key: api_key.clone(),
                            configured_models: vec![probe],
                            provider_options: Some(provider_options.clone()),
                        },
                    )
                    .await;
                if let Ok(response) = outcome {
                    return Ok((wire_api, response.models.len()));
                }
            }
            Err(management_error_text(
                "No supported API answered",
                "没有受支持的 API 响应",
                "沒有受支援的 API 回應",
            )
            .to_string())
        });
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                this.mutation = None;
                match outcome {
                    Ok(Ok((wire_api, count))) => {
                        this.nsh.agent_provider_modal.detected_wire_api = Some(wire_api);
                        this.nsh.agent_provider_modal.provider_options = with_provider_option(
                            this.nsh.agent_provider_modal.provider_options.clone(),
                            "wireApi",
                            Some(wire_api.wire_protocol_id().to_string()),
                        );
                        this.notice = Some(format!(
                            "{} · {} · {}",
                            management_locale_text("Detected", "已检测", "已偵測"),
                            wire_api.wire_protocol_id(),
                            management_model_count(count)
                        ));
                    }
                    Ok(Err(message)) => {
                        if this.nsh.agent_provider_modal.open
                            && this.nsh.agent_provider_modal.nonce == expected_nonce
                        {
                            this.nsh.agent_provider_modal.error = Some(message);
                        } else {
                            this.error = Some(message);
                        }
                    }
                    Err(error) => {
                        let msg = format!(
                            "{}: {error}",
                            management_error_text(
                                "API detection failed",
                                "API 检测失败",
                                "API 偵測失敗"
                            )
                        );
                        if this.nsh.agent_provider_modal.open
                            && this.nsh.agent_provider_modal.nonce == expected_nonce
                        {
                            this.nsh.agent_provider_modal.error = Some(msg);
                        } else {
                            this.error = Some(msg);
                        }
                    }
                }
                cx.notify();
            });
        }));
    }

    fn save_nsh_agent_profile_modal(
        &mut self,
        submit: AgentProfileModalSubmit,
        cx: &mut Context<Self>,
    ) {
        if submit.editing_profile_id.is_none() {
            self.save_nsh_new_shared_provider_for_agent(submit, cx);
        } else {
            self.save_nsh_existing_agent_profile(submit, cx);
        }
    }

    fn save_nsh_new_shared_provider_for_agent(
        &mut self,
        submit: AgentProfileModalSubmit,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            self.nsh.agent_provider_modal.error = Some(
                management_error_text(
                    "Management runtime is not connected",
                    "配置中心运行时未连接",
                    "配置中心執行階段未連線",
                )
                .to_string(),
            );
            cx.notify();
            return;
        };
        if self.mutation.is_some() {
            return;
        }
        let name = submit.display_name.trim().to_string();
        if name.is_empty() {
            self.nsh.agent_provider_modal.error = Some(
                management_error_text(
                    "Provider name is required",
                    "请填写供应商名称",
                    "請填寫供應商名稱",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }
        let mut endpoints = Vec::new();
        let base_url = submit.base_url.trim().to_string();
        if !base_url.is_empty() {
            endpoints.push(vibex_core::ModelProviderEndpoint {
                id: "api".to_string(),
                kind: vibex_core::ModelProviderEndpointKind::Api,
                url: base_url,
                wire_protocol_id: submit
                    .detected_wire_api
                    .map(|w| w.wire_protocol_id().to_string()),
            });
        }
        for (wire_api, url) in &submit.protocol_base_urls {
            let trimmed = url.trim();
            if trimmed.is_empty() {
                continue;
            }
            endpoints.push(vibex_core::ModelProviderEndpoint {
                id: format!("api-{}", wire_api.wire_protocol_id().replace('_', "-")),
                kind: vibex_core::ModelProviderEndpointKind::Api,
                url: trimmed.to_string(),
                wire_protocol_id: Some(wire_api.wire_protocol_id().to_string()),
            });
        }
        if endpoints.is_empty() {
            self.nsh.agent_provider_modal.error = Some(
                management_error_text(
                    "Enter at least one address for this Provider",
                    "请至少填写一个接口地址",
                    "請至少填寫一個介面位址",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }
        let configured_models = normalized_provider_models(
            &submit
                .configured_models
                .iter()
                .map(item_to_configured_model)
                .collect::<Vec<_>>(),
        );
        let default_model_id = configured_models
            .iter()
            .find(|model| model.enabled)
            .map(|model| model.id.clone());
        let models: Vec<vibex_core::ModelProviderCatalogEntry> = configured_models
            .iter()
            .map(|model| vibex_core::ModelProviderCatalogEntry {
                id: model.id.clone(),
                display_name: model.display_name.clone(),
                enabled: model.enabled,
                metadata: model
                    .wire_api
                    .map(|wire_api| {
                        vec![vibex_core::ProviderBindingMetadata {
                            key: "wireApi".to_string(),
                            value: wire_api.wire_protocol_id().to_string(),
                        }]
                    })
                    .unwrap_or_default(),
                capabilities: model.capabilities.clone(),
            })
            .collect();
        let preset_draft = submit
            .preset_id
            .as_deref()
            .and_then(|id| self.provider_preset_by_id(id));
        let catalog_id = preset_draft
            .as_ref()
            .and_then(|preset| preset.catalog_id.clone());
        let note = submit.note.trim().to_string();
        let website_url = submit.website_url.trim().to_string();
        let api_key = submit.api_key.trim().to_string();
        let request = vibex_core::ModelProviderProfileCreateRequest {
            display_name: name,
            vendor_hint: None,
            endpoints,
            proxy_policy: vibex_core::ModelProviderProxyPolicy::InheritSystem,
            credentials: Vec::new(),
            configured_models: models,
            default_model_id,
            headers: Vec::new(),
            metadata: vibex_core::ModelProviderMetadata {
                note: (!note.is_empty()).then_some(note),
                website_url: (!website_url.is_empty()).then_some(website_url),
                preset_source_provider_id: preset_draft
                    .as_ref()
                    .filter(|preset| preset.is_user_defined())
                    .and_then(|preset| preset.source_provider_id.clone()),
                ..Default::default()
            },
            status: vibex_core::ModelProviderProfileStatus::Enabled,
        };
        let active_locale = locale::current_locale();
        let bind_agent = AgentId::parse(submit.agent_id).ok();
        let make_default = bind_agent.as_ref().is_some_and(|agent_id| {
            self.resolved_agent_default_source(agent_id.as_str())
                .is_none()
        });
        let expected_nonce = self.nsh.agent_provider_modal.nonce;
        self.mutation = Some(ManagementMutation::ProfileCreate);
        self.nsh.agent_provider_modal.error = None;
        self.error = None;
        let entity = cx.weak_entity();
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let runner = management_off_thread(cx, async move {
                let mut profile = backend
                    .management()
                    .create_model_provider_profile(MutationRequest::new(request))
                    .await?;
                if let Some(catalog_id) = catalog_id {
                    profile.metadata.catalog_id = Some(catalog_id);
                    let expected_revision = profile.revision;
                    profile = backend
                        .management()
                        .update_model_provider_profile(MutationRequest::new(
                            vibex_core::ModelProviderProfileUpdateRequest {
                                profile,
                                expected_revision,
                            },
                        ))
                        .await?;
                }
                if !api_key.is_empty() {
                    backend
                        .management()
                        .add_model_provider_credential(MutationRequest::new(
                            vibex_core::AddModelProviderCredentialRequest {
                                model_provider_profile_id: profile.id.clone(),
                                display_name: None,
                                value: api_key,
                            },
                        ))
                        .await?;
                }
                let verification = match bind_agent.as_ref() {
                    Some(agent_id) => {
                        let bound = backend
                            .management()
                            .bind_agent_model_provider(MutationRequest::new(
                                vibex_core::AgentModelProviderBindRequest {
                                    provider_profile_id: vibex_core::ProviderProfileId::new(),
                                    model_provider_profile_id: Some(profile.id.clone()),
                                    agent_id: agent_id.clone(),
                                    make_default,
                                },
                            ))
                            .await?;
                        Some((bound.id.clone(), agent_id.clone()))
                    }
                    None => None,
                };
                Ok::<_, vibex_backend::BackendError>((profile, verification))
            });
            let outcome = runner.await.map_err(crate::app::remote_error_into_vibex);
            let _ = entity.update(cx, |this, cx| {
                this.mutation = None;
                match outcome {
                    Ok((profile, verification)) => {
                        let display_name = profile.display_name.clone();
                        let profile_id = profile.id.as_str().to_string();
                        let bound = verification.is_some();
                        if let Some((bound_profile_id, _)) = verification.as_ref() {
                            this.selected_provider_profile_id =
                                Some(bound_profile_id.as_str().to_string());
                        }
                        this.apply_shared_provider_success(profile);
                        this.selected_global_provider_id = Some(profile_id);
                        this.nsh.agent_provider_modal.open = false;
                        this.nsh.agent_provider_modal.error = None;
                        this.notice = Some(format!(
                            "{} · {}",
                            if bound {
                                management_locale_text_for(
                                    active_locale,
                                    "Provider created and enabled",
                                    "供应商已创建并已启用",
                                    "供應商已建立並已啟用",
                                )
                            } else {
                                management_locale_text_for(
                                    active_locale,
                                    "Provider created",
                                    "供应商已创建",
                                    "供應商已建立",
                                )
                            },
                            display_name
                        ));
                        cx.notify();
                        this.refresh(cx);
                        if let Some((bound_profile_id, agent_id)) = verification {
                            this.verify_new_provider(
                                bound_profile_id.as_str().to_string(),
                                agent_id,
                                active_locale,
                                cx,
                            );
                        }
                    }
                    Err(error) => {
                        let msg = format!("{}: {}", error.code, error.message);
                        if this.nsh.agent_provider_modal.open
                            && this.nsh.agent_provider_modal.nonce == expected_nonce
                        {
                            this.nsh.agent_provider_modal.error = Some(msg);
                        } else {
                            this.error = Some(msg);
                        }
                        cx.notify();
                    }
                }
            });
        }));
    }

    fn save_nsh_existing_agent_profile(
        &mut self,
        submit: AgentProfileModalSubmit,
        cx: &mut Context<Self>,
    ) {
        let Ok(agent_id) = AgentId::parse(submit.agent_id.clone()) else {
            self.nsh.agent_provider_modal.error = Some(
                management_error_text(
                    "Select an Agent before updating a provider profile",
                    "请先选择 Agent，再更新供应商配置",
                    "請先選擇 Agent，再更新供應商設定",
                )
                .to_string(),
            );
            cx.notify();
            return;
        };
        let Some(provider_profile_id) = submit
            .editing_profile_id
            .as_deref()
            .and_then(|id| vibex_core::ProviderProfileId::parse(id.to_string()).ok())
        else {
            self.nsh.agent_provider_modal.error = Some(
                management_error_text(
                    "Provider profile identity is invalid",
                    "供应商配置标识无效",
                    "供應商配置識別碼無效",
                )
                .to_string(),
            );
            cx.notify();
            return;
        };
        let name = submit.display_name.trim().to_string();
        if name.is_empty() {
            self.nsh.agent_provider_modal.error = Some(
                management_error_text(
                    "Provider name is required",
                    "请填写供应商名称",
                    "請填寫供應商名稱",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }
        let Some(backend) = self.backend.clone() else {
            self.nsh.agent_provider_modal.error = Some(
                management_error_text(
                    "Management runtime is not connected",
                    "配置中心运行时未连接",
                    "配置中心執行階段未連線",
                )
                .to_string(),
            );
            cx.notify();
            return;
        };
        if self.mutation.is_some() {
            return;
        }
        let fixed_endpoint = self.projection_editor.fixed_endpoint().map(str::to_string);
        let base_url = match &fixed_endpoint {
            Some(endpoint) => endpoint.clone(),
            None => submit.base_url.trim().to_string(),
        };
        let note = submit.note.trim().to_string();
        let website_url = submit.website_url.trim().to_string();
        let api_key = submit.api_key.trim().to_string();
        let configured_models = normalized_provider_models(
            &submit
                .configured_models
                .iter()
                .map(item_to_configured_model)
                .collect::<Vec<_>>(),
        );
        let default_model = configured_models
            .iter()
            .find(|model| model.enabled)
            .map(|model| model.id.clone());

        let mut provider_options = with_provider_option(
            self.nsh.agent_provider_modal.provider_options.clone(),
            PROVIDER_OPTION_WEBSITE_URL,
            (!website_url.is_empty()).then_some(website_url),
        );
        for (wire_api, url) in &submit.protocol_base_urls {
            let value = if fixed_endpoint.is_some() {
                String::new()
            } else {
                url.trim().to_string()
            };
            provider_options = with_provider_option(
                provider_options,
                &wire_api.protocol_base_url_option_key(),
                (!value.is_empty()).then_some(value),
            );
        }
        let header_entries: Vec<(String, ProfileHeaderOverrideValue)> = submit
            .headers
            .iter()
            .filter(|(k, _)| !k.trim().is_empty())
            .map(|(k, v)| {
                (
                    k.trim().to_string(),
                    ProfileHeaderOverrideValue::Literal(v.clone()),
                )
            })
            .collect();
        provider_options = with_provider_option(
            provider_options,
            PROVIDER_OPTION_HEADER_OVERRIDE,
            (!header_entries.is_empty())
                .then(|| serialize_profile_header_override(&header_entries)),
        );

        let secret_surface =
            self.projection_editor.credential_surface() == ProjectionCredentialSurface::ApiKey;
        let secret_clear = secret_surface && submit.secret_clear;
        let replaces_secret = !api_key.is_empty() && submit.secret_edited;
        let expected_nonce = self.nsh.agent_provider_modal.nonce;

        self.mutation = Some(ManagementMutation::ProfileUpdate(
            provider_profile_id.as_str().to_string(),
        ));
        self.nsh.agent_provider_modal.error = None;
        self.error = None;
        let active_locale = locale::current_locale();
        let entity = cx.weak_entity();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let profile = backend
                .management()
                .update_agent_model_provider_profile(MutationRequest::new(
                    vibex_core::AgentModelProviderProfileUpdateRequest {
                        agent_id: agent_id.clone(),
                        provider_profile_id,
                        display_name: Some(name),
                        status: None,
                        account_alias: (!note.is_empty()).then_some(note),
                        base_url: (!base_url.is_empty()).then_some(base_url),
                        default_model,
                        small_model: None,
                        large_model: None,
                        configured_models: Some(configured_models),
                        reasoning_effort: None,
                        sandbox_defaults: None,
                        network_defaults: None,
                        permission_defaults: None,
                        provider_options: Some(provider_options),
                    },
                ))
                .await
                .map_err(crate::app::remote_error_into_vibex)?;
            let saved_profile_id = profile.id.as_str().to_string();
            if replaces_secret || secret_clear {
                backend
                    .management()
                    .mutate_agent_model_provider_profile_secret(MutationRequest::new(
                        vibex_core::AgentModelProviderProfileSecretValueUpdateRequest {
                            agent_id,
                            provider_profile_id: profile.id,
                            value: replaces_secret.then_some(api_key),
                            clear: secret_clear,
                        },
                    ))
                    .await
                    .map_err(crate::app::remote_error_into_vibex)?;
            }
            let message = management_locale_text_for(
                active_locale,
                "Provider configuration updated",
                "供应商配置已更新",
                "供應商配置已更新",
            )
            .to_string();
            Ok::<_, VibexError>((message, saved_profile_id))
        });
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                this.mutation = None;
                match outcome {
                    Ok(Ok((message, saved_profile_id))) => {
                        this.selected_provider_profile_id = Some(saved_profile_id);
                        this.nsh.agent_provider_modal.open = false;
                        this.nsh.agent_provider_modal.error = None;
                        this.notice = Some(message);
                        cx.notify();
                        this.refresh(cx);
                    }
                    Ok(Err(error)) => {
                        let msg = format!("{}: {}", error.code, error.message);
                        if this.nsh.agent_provider_modal.open
                            && this.nsh.agent_provider_modal.nonce == expected_nonce
                        {
                            this.nsh.agent_provider_modal.error = Some(msg);
                        } else {
                            this.error = Some(msg);
                        }
                        cx.notify();
                    }
                    Err(error) => {
                        let msg = format!(
                            "{}: {error}",
                            management_error_text(
                                "Provider configuration save failed",
                                "供应商配置保存失败",
                                "供應商配置儲存失敗",
                            )
                        );
                        if this.nsh.agent_provider_modal.open
                            && this.nsh.agent_provider_modal.nonce == expected_nonce
                        {
                            this.nsh.agent_provider_modal.error = Some(msg);
                        } else {
                            this.error = Some(msg);
                        }
                        cx.notify();
                    }
                }
            });
        }));
    }
}

fn configured_model_to_item(
    model: &ProviderConfiguredModel,
    wire_api: Option<ProviderModelWireApi>,
    configured: bool,
) -> AgentProfileModelItem {
    let reasoning_efforts = model
        .capabilities
        .reasoning_efforts
        .as_ref()
        .map(|re| re.declared_levels().map(|(level, _)| level).collect())
        .unwrap_or_default();
    let reasoning_efforts_text = model
        .capabilities
        .reasoning_efforts
        .as_ref()
        .map(ToString::to_string)
        .unwrap_or_default();
    AgentProfileModelItem {
        id: model.id.clone(),
        display_name: model.display_name.clone(),
        configured,
        enabled: model.enabled,
        wire_api,
        reasoning: model.capabilities.reasoning,
        reasoning_efforts,
        reasoning_efforts_text,
        supports_image: model.capabilities.image_input,
        supports_pdf: model.capabilities.pdf_input,
        supports_temperature: model.capabilities.temperature,
        context_tokens: model.capabilities.context_tokens.map(u64::from),
        output_tokens: model.capabilities.output_tokens.map(u64::from),
    }
}

fn item_to_configured_model(item: &AgentProfileModelItem) -> ProviderConfiguredModel {
    let reasoning_efforts = if item.reasoning == Some(false) {
        None
    } else if !item.reasoning_efforts_text.trim().is_empty() {
        ProviderModelReasoningEfforts::parse(&item.reasoning_efforts_text)
            .ok()
            .flatten()
    } else if item.reasoning_efforts.is_empty() {
        None
    } else {
        let joined = item
            .reasoning_efforts
            .iter()
            .map(|lvl| lvl.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        ProviderModelReasoningEfforts::parse(&joined).ok().flatten()
    };
    ProviderConfiguredModel {
        id: item.id.clone(),
        display_name: item.display_name.clone().filter(|s| !s.trim().is_empty()),
        enabled: item.enabled,
        wire_api: item.wire_api,
        capabilities: ProviderModelCapabilities {
            reasoning: item.reasoning,
            image_input: item.supports_image,
            pdf_input: item.supports_pdf,
            temperature: item.supports_temperature,
            context_tokens: item.context_tokens.and_then(|v| u32::try_from(v).ok()),
            output_tokens: item.output_tokens.and_then(|v| u32::try_from(v).ok()),
            reasoning_efforts,
            ..Default::default()
        },
    }
}
