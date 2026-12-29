//! Modular resource controller handling NSH Config Center commands for
//! MCP Servers, Skills, and Prompts (`ManagementCommand`).
//!
//! Keeps all backend mutations, validations, and error/notice feedback on the
//! authoritative `ManagementCenter` controller while decoupling form payloads
//! from legacy GPUI `InputState` / `TextareaState` entities.

use std::collections::BTreeMap;

use gpui::{Context, Window};
use vibex_backend::MutationRequest;
use vibex_core::{AgentId, McpMarketTransportFilter};
use vibex_desktop_model::ManagementSection;
use vibex_desktop_runtime::validate_external_open_url;
use vibex_management_ui::{ManagementCommand, McpEditorSubmit, SkillEditorSubmit};

use crate::locale::{self, ResolvedLocale};

use super::{
    ManagementCenter, ManagementMutation, ManagementTaskSuccess, MarketTransportFilter,
    McpMarketRequest, management_error_text, management_header_lines, management_key_value_lines,
    management_lines, management_locale_text_for, management_market_error_text,
    market_entry_to_candidate,
};

impl ManagementCenter {
    /// Handle one typed command emitted from the NSH `ManagementRoot` view.
    pub(super) fn handle_nsh_management_command(
        &mut self,
        cmd: ManagementCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(cmd) = self.handle_nsh_agent_command(cmd, window, cx) else {
            return;
        };
        let Some(cmd) = self.handle_nsh_provider_command(cmd, window, cx) else {
            return;
        };
        let Some(cmd) = self.handle_nsh_plugin_command(cmd, window, cx) else {
            return;
        };
        match cmd {
            // ── Global / Navigation ──────────────────────────────────────
            ManagementCommand::SelectSection {
                section,
                discard_dirty,
            } => {
                self.nsh.clear_inline_feedback();
                if section == vibex_desktop_model::ManagementSection::Agents {
                    self.nsh.agent_detail_open = false;
                    self.custom_agent_editor_open = false;
                }
                self.select_section(section, discard_dirty, cx);
            }
            ManagementCommand::RefreshAll => {
                self.nsh.clear_inline_feedback();
                self.refresh(cx);
            }
            ManagementCommand::OpenExternalUrl { url } => {
                match validate_external_open_url(&url)
                    .and_then(|validated| crate::platform::open_external_url(&validated.url))
                {
                    Ok(()) => {}
                    Err(error) => {
                        self.error =
                            Some(management_market_error_text(&error.code, &error.message));
                        cx.notify();
                    }
                }
            }

            // ── MCP ──────────────────────────────────────────────────────
            ManagementCommand::SelectMcpServer { id } => {
                self.cancel_mcp_market_auto_search();
                self.selected_mcp_id = Some(id);
                self.mcp_market_open = false;
                self.mcp_import_open = false;
                self.mcp_editor_open = false;
                self.navigation.mark_dirty(ManagementSection::Mcp, false);
                self.nsh.mcp_pending_discard_section = None;
                self.mcp_market_install_target = None;
                cx.notify();
            }
            ManagementCommand::OpenMcpEditor { server_id } => {
                self.open_mcp_editor(server_id, window, cx);
                self.nsh.bump_mcp_editor();
                cx.notify();
            }
            ManagementCommand::CloseMcpEditor => {
                self.close_mcp_editor(cx);
            }
            ManagementCommand::SaveMcpEditor(submit) => {
                self.save_mcp_editor_submit(submit, cx);
            }
            ManagementCommand::SetMcpDirty { dirty } => {
                let effective = dirty && self.mcp_editor_open;
                self.navigation
                    .mark_dirty(ManagementSection::Mcp, effective);
                if !effective {
                    self.nsh.mcp_pending_discard_section = None;
                }
                cx.notify();
            }
            ManagementCommand::DeleteMcpServer { id } => {
                self.delete_mcp_server_direct(id, cx);
            }
            ManagementCommand::ValidateMcpServer { id } => {
                self.validate_mcp_server(id, cx);
            }
            ManagementCommand::SetMcpAgentEnabled {
                id,
                agent_id,
                enabled,
            } => {
                if let Ok(parsed) = AgentId::parse(&agent_id) {
                    self.set_mcp_agent_matrix(id, parsed, enabled, cx);
                }
            }
            ManagementCommand::SetMcpAllAgentsEnabled { id, enabled } => {
                self.set_mcp_agent_matrix_all(id, enabled, cx);
            }
            ManagementCommand::OpenMcpImport => {
                self.open_mcp_import(window, cx);
            }
            ManagementCommand::CloseMcpImport => {
                self.mcp_import_open = false;
                cx.notify();
            }
            ManagementCommand::DiscoverMcpServers => {
                self.discover_mcp_servers(cx);
            }
            ManagementCommand::ImportMcpDiscovery { discovery_id } => {
                self.import_mcp_discovery(discovery_id, cx);
            }
            ManagementCommand::OpenMcpMarket => {
                self.open_mcp_market(cx);
                self.nsh.bump_mcp_market_query();
                cx.notify();
            }
            ManagementCommand::CloseMcpMarket => {
                self.cancel_mcp_market_auto_search();
                self.mcp_market_open = false;
                self.mcp_market_install_target = None;
                cx.notify();
            }
            ManagementCommand::McpMarketQueryChanged { query, immediate } => {
                if self.mcp_market_query.read(cx).value().as_ref() != query.as_str() {
                    let next_query = query.clone();
                    self.mcp_market_query
                        .update(cx, |state, cx| state.set_value(next_query, window, cx));
                }
                if immediate {
                    self.search_mcp_market(window, cx);
                } else {
                    self.schedule_mcp_market_auto_search(cx);
                }
            }
            ManagementCommand::SetMcpMarketTransport { transport } => {
                self.mcp_market_transport = transport.map(|filter| match filter {
                    McpMarketTransportFilter::Local => MarketTransportFilter::Local,
                    McpMarketTransportFilter::Remote => MarketTransportFilter::Remote,
                });
                self.cancel_mcp_market_auto_search();
                self.request_mcp_market(McpMarketRequest::Search, cx);
                cx.notify();
            }
            ManagementCommand::SetMcpMarketPage { page } => {
                self.mcp_market_page = page.max(1);
                self.cancel_mcp_market_auto_search();
                self.request_mcp_market(McpMarketRequest::Page, cx);
                cx.notify();
            }
            ManagementCommand::BeginMcpMarketInstall { entry_id } => {
                if let Some(entry) = self
                    .mcp_market_entries
                    .iter()
                    .find(|entry| entry.id == entry_id)
                    .cloned()
                {
                    self.begin_mcp_market_install(entry, cx);
                    self.nsh.bump_mcp_install();
                    cx.notify();
                }
            }
            ManagementCommand::CancelMcpMarketInstall => {
                self.mcp_market_install_target = None;
                cx.notify();
            }
            ManagementCommand::ConfirmMcpMarketInstall {
                env_values,
                enable_agent_ids,
            } => {
                self.confirm_mcp_market_install_payload(env_values, enable_agent_ids, cx);
            }

            // ── Skills ───────────────────────────────────────────────────
            ManagementCommand::SelectSkill { id } => {
                self.cancel_skill_market_auto_search();
                self.selected_skill_id = Some(id);
                self.skill_market_open = false;
                self.skill_import_open = false;
                self.skill_editor_open = false;
                self.navigation.mark_dirty(ManagementSection::Skills, false);
                self.nsh.skill_pending_discard_section = None;
                self.skill_market_install_target = None;
                self.skill_market_document = None;
                self.skill_market_install_armed = false;
                cx.notify();
            }
            ManagementCommand::OpenSkillEditor { skill_id } => {
                self.open_skill_editor(skill_id, window, cx);
                self.nsh.bump_skill_editor();
                cx.notify();
            }
            ManagementCommand::CloseSkillEditor => {
                self.close_skill_editor(cx);
            }
            ManagementCommand::SaveSkillEditor(submit) => {
                self.save_skill_editor_submit(submit, cx);
            }
            ManagementCommand::SetSkillDirty { dirty } => {
                let effective = dirty && self.skill_editor_open;
                self.navigation
                    .mark_dirty(ManagementSection::Skills, effective);
                if !effective {
                    self.nsh.skill_pending_discard_section = None;
                }
                cx.notify();
            }
            ManagementCommand::DeleteSkill { id } => {
                self.delete_skill_direct(id, cx);
            }
            ManagementCommand::ValidateSkill { id } => {
                self.validate_skill(id, cx);
            }
            ManagementCommand::SetSkillAgentEnabled {
                id,
                agent_id,
                enabled,
            } => {
                if let Ok(parsed) = AgentId::parse(&agent_id) {
                    self.set_skill_agent_matrix(id, parsed, enabled, cx);
                }
            }
            ManagementCommand::SetSkillAllAgentsEnabled { id, enabled } => {
                self.set_skill_agent_matrix_all(id, enabled, cx);
            }
            ManagementCommand::OpenSkillImport => {
                self.open_skill_import(window, cx);
            }
            ManagementCommand::CloseSkillImport => {
                self.skill_import_open = false;
                cx.notify();
            }
            ManagementCommand::DiscoverSkills => {
                self.discover_skills(cx);
            }
            ManagementCommand::ImportSkillDiscovery { discovery_id } => {
                self.import_skill_discovery(discovery_id, cx);
            }
            ManagementCommand::OpenSkillMarket => {
                self.open_skill_market(cx);
                self.nsh.bump_skill_market_query();
                cx.notify();
            }
            ManagementCommand::CloseSkillMarket => {
                self.cancel_skill_market_auto_search();
                self.skill_market_open = false;
                self.skill_market_install_target = None;
                self.skill_market_document = None;
                self.skill_market_install_armed = false;
                cx.notify();
            }
            ManagementCommand::SkillMarketQueryChanged { query, immediate } => {
                if self.skill_market_query.read(cx).value().as_ref() != query.as_str() {
                    let next_query = query.clone();
                    self.skill_market_query
                        .update(cx, |state, cx| state.set_value(next_query, window, cx));
                }
                if immediate {
                    self.search_skill_market(cx);
                } else {
                    self.schedule_skill_market_auto_search(cx);
                }
            }
            ManagementCommand::SetSkillMarketSort { sort } => {
                self.skill_market_sort = sort;
                self.search_skill_market(cx);
                cx.notify();
            }
            ManagementCommand::SetSkillMarketPage { page } => {
                self.skill_market_page = page.max(1);
                self.load_skill_market_summaries(cx);
                cx.notify();
            }
            ManagementCommand::LoadMoreSkillMarket => {
                self.load_more_skill_market(cx);
            }
            ManagementCommand::BeginSkillMarketInstall { entry_id } => {
                if let Some(entry) = self
                    .skill_market_entries
                    .iter()
                    .find(|entry| entry.id == entry_id)
                    .cloned()
                {
                    self.skill_market_install_agents = self.market_default_agents();
                    self.begin_skill_market_install(entry, cx);
                    self.nsh.bump_skill_install();
                    cx.notify();
                }
            }
            ManagementCommand::CancelSkillMarketInstall => {
                self.skill_market_install_target = None;
                self.skill_market_document = None;
                self.skill_market_install_armed = false;
                self.skill_market_preview_loading = false;
                cx.notify();
            }
            ManagementCommand::ConfirmSkillMarketInstall { enable_agent_ids } => {
                self.skill_market_install_agents = enable_agent_ids.into_iter().collect();
                self.confirm_skill_market_install(cx);
            }

            // ── Prompts ──────────────────────────────────────────────────
            ManagementCommand::SelectPrompt { id } => {
                if let Some(prompt) = self
                    .snapshot
                    .prompts
                    .iter()
                    .find(|p| p.id.as_str() == id)
                    .cloned()
                {
                    self.nsh.pending_discard_section = None;
                    self.begin_prompt_edit(&prompt, window, cx);
                    self.nsh.bump_prompt_editor();
                    cx.notify();
                }
            }
            ManagementCommand::NewPrompt => {
                self.nsh.pending_discard_section = None;
                self.begin_new_prompt(window, cx);
                self.nsh.bump_prompt_editor();
                cx.notify();
            }
            ManagementCommand::SavePrompt {
                selected_id,
                name,
                body,
            } => {
                self.save_prompt_payload(selected_id, name, body, cx);
            }
            ManagementCommand::SetPromptStatus { id, status } => {
                if let Some(prompt) = self
                    .snapshot
                    .prompts
                    .iter()
                    .find(|p| p.id.as_str() == id)
                    .cloned()
                {
                    self.set_prompt_status(&prompt, status, cx);
                }
            }
            ManagementCommand::DeletePrompt { id } => {
                self.delete_prompt_direct(id, window, cx);
            }
            ManagementCommand::SetPromptDirty { dirty } => {
                self.navigation
                    .mark_dirty(ManagementSection::PromptsHooks, dirty);
                if !dirty {
                    self.nsh.pending_discard_section = None;
                }
                cx.notify();
            }
            // Agents & CopyToClipboard commands are dispatched by `handle_nsh_agent_command` above.
            _ => {}
        }
    }

    fn save_mcp_editor_submit(&mut self, submit: McpEditorSubmit, cx: &mut Context<Self>) {
        let display_name = submit.name.trim().to_string();
        if display_name.is_empty() {
            self.error = Some(
                management_error_text(
                    "An MCP server needs a name",
                    "MCP 服务需要名称",
                    "MCP 服務需要名稱",
                )
                .into(),
            );
            cx.notify();
            return;
        }
        let transport_kind = submit.transport;
        let command = submit.command.trim().to_string();
        let url = submit.url.trim().to_string();
        let args = management_lines(&submit.args_text);
        let env = management_key_value_lines(&submit.env_text);
        let headers = if transport_kind == vibex_core::McpServerTransportKind::Stdio {
            Vec::new()
        } else {
            match management_header_lines(&submit.headers_text) {
                Ok(headers) => headers,
                Err(_) => {
                    self.error = Some(
                        management_error_text(
                            "Each header line must use Name: value format",
                            "每行请求头需使用 Name: value 格式",
                            "每行請求標頭需使用 Name: value 格式",
                        )
                        .into(),
                    );
                    cx.notify();
                    return;
                }
            }
        };
        let description = submit.description.trim().to_string();
        if transport_kind == vibex_core::McpServerTransportKind::Stdio && command.is_empty() {
            self.error = Some(
                management_error_text(
                    "A stdio MCP server needs a command",
                    "stdio MCP 服务需要命令",
                    "stdio MCP 服務需要命令",
                )
                .into(),
            );
            cx.notify();
            return;
        }
        if transport_kind != vibex_core::McpServerTransportKind::Stdio && url.is_empty() {
            self.error = Some(
                management_error_text(
                    "An HTTP or SSE MCP server needs a URL",
                    "HTTP 或 SSE MCP 服务需要 URL",
                    "HTTP 或 SSE MCP 服務需要 URL",
                )
                .into(),
            );
            cx.notify();
            return;
        }

        let Some(backend) = self.backend.clone() else {
            return;
        };
        let scope_kind = submit.scope;
        let editing_id = submit
            .editing_id
            .or_else(|| self.editing_mcp_server_id.clone());
        let command_option =
            (transport_kind == vibex_core::McpServerTransportKind::Stdio).then(|| command.clone());
        let url_option =
            (transport_kind != vibex_core::McpServerTransportKind::Stdio).then(|| url.clone());
        let description = (!description.is_empty()).then_some(description);
        let enabled_agents = self
            .snapshot
            .agents
            .iter()
            .filter(|agent| {
                agent.added && agent.id.as_str() == self.selected_mcp_source_agent().as_str()
            })
            .map(|agent| vibex_core::McpServerAgentMatrix {
                agent_id: agent.id.clone(),
                enabled: true,
                source_kind: vibex_core::ResourceAgentMatrixSourceKind::Manual,
                updated_at_ms: vibex_core::unix_timestamp_ms(),
            })
            .collect::<Vec<_>>();
        let action = match &editing_id {
            Some(id) => format!("edit:{id}"),
            None => "create".to_string(),
        };
        let active_locale = locale::current_locale();
        self.begin_simple_task(ManagementMutation::McpAction(action), cx, async move {
            let request = match editing_id {
                Some(id) => {
                    let mcp_server_id = vibex_core::McpServerId::parse(id)?;
                    backend
                        .management()
                        .update_mcp_server(MutationRequest::new(
                            vibex_core::McpServerUpdateRequest {
                                mcp_server_id,
                                display_name: Some(display_name),
                                transport_kind: Some(transport_kind),
                                status: None,
                                scope_kind: Some(scope_kind),
                                project_id: None,
                                workspace_id: None,
                                command: command_option,
                                args: Some(args),
                                env: Some(
                                    env.iter()
                                        .map(|(name, value)| vibex_core::McpServerEnvEntry {
                                            name: name.clone(),
                                            value: value.clone(),
                                        })
                                        .collect(),
                                ),
                                url: url_option,
                                headers: Some(
                                    headers
                                        .iter()
                                        .map(|(name, value)| vibex_core::McpServerHeaderEntry {
                                            name: name.clone(),
                                            value: value.clone(),
                                        })
                                        .collect(),
                                ),
                                description,
                                tags: None,
                            },
                        ))
                        .await
                        .map_err(crate::app::remote_error_into_vibex)?;
                    None
                }
                None => Some(
                    backend
                        .management()
                        .create_mcp_server(MutationRequest::new(
                            vibex_core::McpServerCreateRequest {
                                display_name,
                                transport_kind,
                                status: vibex_core::McpServerStatus::Enabled,
                                scope_kind,
                                project_id: None,
                                workspace_id: None,
                                command: command_option,
                                args,
                                env: env
                                    .iter()
                                    .map(|(name, value)| vibex_core::McpServerEnvEntry {
                                        name: name.clone(),
                                        value: value.clone(),
                                    })
                                    .collect(),
                                url: url_option,
                                headers: headers
                                    .iter()
                                    .map(|(name, value)| vibex_core::McpServerHeaderEntry {
                                        name: name.clone(),
                                        value: value.clone(),
                                    })
                                    .collect(),
                                description,
                                tags: Vec::new(),
                                secret_references: Vec::new(),
                                provider_matrix: Vec::new(),
                            },
                        ))
                        .await
                        .map_err(crate::app::remote_error_into_vibex)?,
                ),
            };
            if let (Some(server), enabled_agents) = (request, enabled_agents)
                && !enabled_agents.is_empty()
            {
                backend
                    .management()
                    .set_mcp_server_agent_matrix(MutationRequest::new(
                        vibex_core::McpServerSetAgentMatrixRequest {
                            mcp_server_id: server.id.clone(),
                            agent_matrix: enabled_agents,
                        },
                    ))
                    .await
                    .map_err(crate::app::remote_error_into_vibex)?;
            }
            Ok(management_locale_text_for(
                active_locale,
                "MCP server saved",
                "MCP 服务已保存",
                "MCP 服務已儲存",
            )
            .to_string())
        });
        self.mcp_editor_open = false;
        self.editing_mcp_server_id = None;
        self.navigation.mark_dirty(ManagementSection::Mcp, false);
        self.nsh.mcp_pending_discard_section = None;
    }

    fn delete_mcp_server_direct(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Ok(mcp_server_id) = vibex_core::McpServerId::parse(id.clone()) else {
            return;
        };
        if self.selected_mcp_id.as_deref() == Some(id.as_str()) {
            self.selected_mcp_id = None;
        }
        let active_locale = locale::current_locale();
        self.begin_simple_task(
            ManagementMutation::McpAction(format!("delete:{id}")),
            cx,
            async move {
                backend
                    .management()
                    .delete_mcp_server(MutationRequest::new(vibex_core::McpServerDeleteRequest {
                        mcp_server_id,
                    }))
                    .await
                    .map_err(crate::app::remote_error_into_vibex)?;
                Ok(management_locale_text_for(
                    active_locale,
                    "MCP server deleted",
                    "MCP 服务已删除",
                    "MCP 服務已刪除",
                )
                .into())
            },
        );
    }

    fn confirm_mcp_market_install_payload(
        &mut self,
        env_values_map: BTreeMap<String, String>,
        enable_agent_ids: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.mcp_market_install_target.clone() else {
            return;
        };
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let mut agent_ids = Vec::new();
        for agent_id in &enable_agent_ids {
            if let Ok(parsed) = AgentId::parse(agent_id) {
                agent_ids.push(parsed);
            }
        }
        if agent_ids.is_empty() {
            self.error = Some(
                management_error_text(
                    "Select at least one Agent",
                    "请至少选择一个 Agent",
                    "請至少選擇一個 Agent",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }
        let mut submitted_values = Vec::new();
        for (name, raw_value) in env_values_map {
            let value = raw_value.trim().to_string();
            if !value.is_empty() {
                submitted_values.push(vibex_core::McpServerEnvEntry { name, value });
            }
        }
        let entry_id = entry.id.clone();
        let display_name = entry.name.clone();
        let candidate = market_entry_to_candidate(&entry, &submitted_values);
        let env_values = candidate.env.clone();
        let active_locale = locale::current_locale();
        self.mutation = Some(ManagementMutation::McpAction(format!(
            "marketInstall:{entry_id}"
        )));
        self.error = None;
        let entity = cx.weak_entity();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .install_mcp_market_entry(MutationRequest::new(
                    vibex_core::McpMarketInstallRequest {
                        entry_id,
                        agent_ids,
                        env_values,
                        candidate,
                    },
                ))
                .await
                .map_err(crate::app::remote_error_into_vibex)
        });
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                this.mutation = None;
                match outcome {
                    Ok(Ok(result)) => {
                        this.selected_mcp_id = Some(result.server.id.as_str().to_string());
                        this.mcp_market_install_target = None;
                        this.mcp_market_open = false;
                        let skipped = result.skipped_agent_ids.len();
                        this.notice = Some(match active_locale {
                            ResolvedLocale::En => format!(
                                "Installed {display_name} for {} Agent(s){}",
                                result.enabled_agent_ids.len(),
                                if skipped == 0 {
                                    String::new()
                                } else {
                                    format!(", skipped {skipped} that cannot receive MCP")
                                }
                            ),
                            ResolvedLocale::ZhCn => format!(
                                "已为 {} 个 Agent 安装 {display_name}{}",
                                result.enabled_agent_ids.len(),
                                if skipped == 0 {
                                    String::new()
                                } else {
                                    format!("，跳过 {skipped} 个无法接收 MCP 的 Agent")
                                }
                            ),
                            ResolvedLocale::ZhTw => format!(
                                "已為 {} 個 Agent 安裝 {display_name}{}",
                                result.enabled_agent_ids.len(),
                                if skipped == 0 {
                                    String::new()
                                } else {
                                    format!("，跳過 {skipped} 個無法接收 MCP 的 Agent")
                                }
                            ),
                            _ => format!(
                                "Installed {display_name} for {} Agent(s){}",
                                result.enabled_agent_ids.len(),
                                if skipped == 0 {
                                    String::new()
                                } else {
                                    format!(", skipped {skipped} that cannot receive MCP")
                                }
                            ),
                        });
                        this.refresh(cx);
                    }
                    Ok(Err(error)) => {
                        this.error = Some(format!("{}: {}", error.code, error.message));
                    }
                    Err(error) => {
                        this.error = Some(format!(
                            "{}: {error}",
                            management_error_text(
                                "MCP market install failed",
                                "MCP 市场安装失败",
                                "MCP 市場安裝失敗",
                            )
                        ));
                    }
                }
                cx.notify();
            });
        }));
    }

    fn save_skill_editor_submit(&mut self, submit: SkillEditorSubmit, cx: &mut Context<Self>) {
        let display_name = submit.name.trim().to_string();
        if display_name.is_empty() {
            self.error = Some(
                management_error_text("A Skill needs a name", "Skill 需要名称", "Skill 需要名稱")
                    .into(),
            );
            cx.notify();
            return;
        }
        let description = submit.description.trim().to_string();
        let body = submit.body;
        if body.trim().is_empty() {
            self.error = Some(
                management_error_text(
                    "A Skill needs instructions",
                    "Skill 需要说明内容",
                    "Skill 需要說明內容",
                )
                .into(),
            );
            cx.notify();
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let description = (!description.is_empty()).then_some(description);
        let editing_id = submit.editing_id.or_else(|| self.editing_skill_id.clone());
        let preview: String = body.chars().take(2048).collect();
        let active_locale = locale::current_locale();
        self.begin_simple_task(
            ManagementMutation::SkillAction(match &editing_id {
                Some(id) => format!("edit:{id}"),
                None => "create".to_string(),
            }),
            cx,
            async move {
                match editing_id {
                    Some(id) => {
                        let skill_id = vibex_core::SkillId::parse(id)?;
                        backend
                            .management()
                            .update_skill(MutationRequest::new(vibex_core::SkillUpdateRequest {
                                skill_id,
                                display_name: Some(display_name),
                                source_kind: None,
                                status: None,
                                scope_kind: None,
                                project_id: None,
                                workspace_id: None,
                                source_uri: None,
                                description,
                                tags: None,
                                content_preview: Some(preview),
                                body: Some(body),
                            }))
                            .await
                            .map_err(crate::app::remote_error_into_vibex)?;
                    }
                    None => {
                        backend
                            .management()
                            .create_skill(MutationRequest::new(vibex_core::SkillCreateRequest {
                                display_name,
                                source_kind: vibex_core::SkillSourceKind::Manual,
                                status: vibex_core::SkillStatus::Enabled,
                                scope_kind: vibex_core::SkillScopeKind::User,
                                project_id: None,
                                workspace_id: None,
                                source_uri: None,
                                description,
                                tags: Vec::new(),
                                content_preview: Some(preview),
                                body: Some(body),
                                provider_matrix: Vec::new(),
                            }))
                            .await
                            .map_err(crate::app::remote_error_into_vibex)?;
                    }
                }
                Ok(management_locale_text_for(
                    active_locale,
                    "Skill saved",
                    "Skill 已保存",
                    "Skill 已儲存",
                )
                .to_string())
            },
        );
        self.skill_editor_open = false;
        self.editing_skill_id = None;
        self.navigation.mark_dirty(ManagementSection::Skills, false);
        self.nsh.skill_pending_discard_section = None;
    }

    fn delete_skill_direct(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Ok(skill_id) = vibex_core::SkillId::parse(id.clone()) else {
            return;
        };
        if self.selected_skill_id.as_deref() == Some(id.as_str()) {
            self.selected_skill_id = None;
        }
        let active_locale = locale::current_locale();
        self.begin_simple_task(
            ManagementMutation::SkillAction(format!("delete:{id}")),
            cx,
            async move {
                backend
                    .management()
                    .delete_skill(MutationRequest::new(vibex_core::SkillDeleteRequest {
                        skill_id,
                    }))
                    .await
                    .map_err(crate::app::remote_error_into_vibex)?;
                Ok(management_locale_text_for(
                    active_locale,
                    "Skill deleted",
                    "Skill 已删除",
                    "Skill 已刪除",
                )
                .into())
            },
        );
    }

    fn save_prompt_payload(
        &mut self,
        selected_id: Option<String>,
        name: String,
        body: String,
        cx: &mut Context<Self>,
    ) {
        let active_locale = locale::current_locale();
        let trimmed_name = name.trim();
        let display_name = if trimmed_name.is_empty() {
            management_locale_text_for(
                active_locale,
                "Reusable prompt",
                "可复用提示词",
                "可重用提示詞",
            )
            .to_string()
        } else {
            trimmed_name.to_string()
        };
        let trimmed_body = body.trim();
        let body_value = if trimmed_body.is_empty() {
            management_locale_text_for(
                active_locale,
                "Review this workspace.",
                "检查此工作区。",
                "檢查此工作區。",
            )
            .to_string()
        } else {
            body
        };
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let editing_prompt_id = selected_id
            .or_else(|| self.selected_prompt_id.clone())
            .and_then(|id| vibex_core::PromptId::parse(id).ok());
        match editing_prompt_id {
            Some(prompt_id) => self.begin_task_with_success(
                ManagementMutation::PromptAction(format!("update:{}", prompt_id.as_str())),
                cx,
                async move {
                    backend
                        .management()
                        .update_prompt(MutationRequest::new(vibex_core::PromptUpdateRequest {
                            prompt_id,
                            display_name: Some(display_name),
                            kind: None,
                            status: None,
                            scope_kind: None,
                            project_id: None,
                            workspace_id: None,
                            body: Some(body_value),
                            description: None,
                            tags: None,
                        }))
                        .await
                        .map_err(crate::app::remote_error_into_vibex)
                        .map(|prompt| {
                            let message = match active_locale {
                                ResolvedLocale::En => {
                                    format!("Saved Prompt {}", prompt.display_name)
                                }
                                ResolvedLocale::ZhCn => {
                                    format!("已保存提示词 {}", prompt.display_name)
                                }
                                ResolvedLocale::ZhTw => {
                                    format!("已儲存提示詞 {}", prompt.display_name)
                                }
                                _ => format!("Saved Prompt {}", prompt.display_name),
                            };
                            ManagementTaskSuccess::with_prompt(message, prompt)
                        })
                },
            ),
            None => self.begin_task_with_success(
                ManagementMutation::PromptAction("create".into()),
                cx,
                async move {
                    backend
                        .management()
                        .create_prompt(MutationRequest::new(vibex_core::PromptCreateRequest {
                            display_name,
                            kind: vibex_core::PromptKind::ReusablePrompt,
                            status: vibex_core::PromptStatus::Enabled,
                            scope_kind: vibex_core::PromptScopeKind::User,
                            project_id: None,
                            workspace_id: None,
                            body: body_value,
                            description: None,
                            tags: Vec::new(),
                        }))
                        .await
                        .map_err(crate::app::remote_error_into_vibex)
                        .map(|prompt| {
                            let message = match active_locale {
                                ResolvedLocale::En => {
                                    format!("Created Prompt {}", prompt.display_name)
                                }
                                ResolvedLocale::ZhCn => {
                                    format!("已创建提示词 {}", prompt.display_name)
                                }
                                ResolvedLocale::ZhTw => {
                                    format!("已建立提示詞 {}", prompt.display_name)
                                }
                                _ => format!("Created Prompt {}", prompt.display_name),
                            };
                            ManagementTaskSuccess::with_prompt(message, prompt)
                        })
                },
            ),
        }
    }

    fn delete_prompt_direct(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Ok(prompt_id) = vibex_core::PromptId::parse(id.clone()) else {
            return;
        };
        if self.selected_prompt_id.as_deref() == Some(id.as_str()) {
            self.begin_new_prompt(window, cx);
            self.nsh.bump_prompt_editor();
        }
        let active_locale = locale::current_locale();
        self.begin_simple_task(
            ManagementMutation::PromptAction(format!("delete:{id}")),
            cx,
            async move {
                backend
                    .management()
                    .delete_prompt(MutationRequest::new(vibex_core::PromptDeleteRequest {
                        prompt_id,
                    }))
                    .await
                    .map_err(crate::app::remote_error_into_vibex)?;
                Ok(management_locale_text_for(
                    active_locale,
                    "Prompt deleted",
                    "提示词已删除",
                    "提示詞已刪除",
                )
                .into())
            },
        );
    }
}
