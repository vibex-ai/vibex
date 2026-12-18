//! Desktop GPUI ↔ NSH bridge for the Config Center (`vibex-management-ui`).
//!
//! Owns the embedded `nsh_platform_gpui::AppView` lifecycle via
//! [`crate::nsh_host::NshSurfaceHost`], Arc-sharded [`ManagementSnapshot`]
//! projection, runtime-fetched market icon base64 data URI cache, and
//! command-channel dispatch into `controller_resources.rs`.

use std::collections::BTreeMap;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use futures_util::StreamExt as _;
use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Styled as _, Window, div,
};
use gpui_component::ActiveTheme as _;
use vibex_desktop_model::{AgentOrderEntry, ManagementSection, ordered_agent_ids};
use vibex_management_ui::{
    AgentTargetInfo, ManagementBridge, ManagementCommand, ManagementRoot, ManagementSnapshot,
    McpEditorDraftInit, McpSlice, NavSummarySlice, PromptEditorDraftInit, PromptsSlice,
    SkillEditorDraftInit, SkillsSlice,
};

use crate::nsh_host::{
    NshSurfaceHost, build_nsh_theme_palette, current_nsh_appearance, current_nsh_locale,
    mount_nsh_view,
};

use super::{
    ManagementCenter, ManagementMutation, MarketTransportFilter, management_primary_section,
};

/// Per-`ManagementCenter` state backing the embedded NSH Config Center surface.
#[derive(Default)]
pub(super) struct ManagementNshState {
    pub host: Option<NshSurfaceHost<ManagementSnapshot, ManagementCommand>>,
    pub mcp_editor_nonce: u64,
    pub mcp_market_query_nonce: u64,
    pub mcp_install_nonce: u64,
    pub skill_editor_nonce: u64,
    pub skill_market_query_nonce: u64,
    pub skill_install_nonce: u64,
    pub prompt_editor_nonce: u64,
    pub market_icon_data_uris: BTreeMap<String, String>,
    cached_nav: Option<Arc<NavSummarySlice>>,
    cached_agents: Option<Arc<Vec<AgentTargetInfo>>>,
    cached_icons: Option<Arc<BTreeMap<String, String>>>,
    cached_mcp: Option<Arc<McpSlice>>,
    cached_skills: Option<Arc<SkillsSlice>>,
    cached_prompts: Option<Arc<PromptsSlice>>,
}

impl ManagementNshState {
    pub fn bump_mcp_editor(&mut self) {
        self.mcp_editor_nonce = self.mcp_editor_nonce.wrapping_add(1);
    }

    pub fn bump_mcp_market_query(&mut self) {
        self.mcp_market_query_nonce = self.mcp_market_query_nonce.wrapping_add(1);
    }

    pub fn bump_mcp_install(&mut self) {
        self.mcp_install_nonce = self.mcp_install_nonce.wrapping_add(1);
    }

    pub fn bump_skill_editor(&mut self) {
        self.skill_editor_nonce = self.skill_editor_nonce.wrapping_add(1);
    }

    pub fn bump_skill_market_query(&mut self) {
        self.skill_market_query_nonce = self.skill_market_query_nonce.wrapping_add(1);
    }

    pub fn bump_skill_install(&mut self) {
        self.skill_install_nonce = self.skill_install_nonce.wrapping_add(1);
    }

    pub fn bump_prompt_editor(&mut self) {
        self.prompt_editor_nonce = self.prompt_editor_nonce.wrapping_add(1);
    }

    /// Encode fetched raw icon bytes as a `data:<mime>;base64,...` URI and store
    /// it in the NSH icon cache under `key`.
    pub fn store_market_icon(&mut self, key: String, mime: Option<&str>, bytes: &[u8]) {
        if let Some(uri) = encode_market_icon_data_uri(bytes, mime) {
            self.market_icon_data_uris.insert(key, uri);
        }
    }

    pub fn stop<T>(&mut self, cx: &Context<T>) {
        if let Some(host) = self.host.take() {
            host.stop(cx);
        }
    }

    fn reuse_or_update_arc<V: PartialEq>(slot: &mut Option<Arc<V>>, next: V) -> Arc<V> {
        if let Some(existing) = slot.as_ref()
            && existing.as_ref() == &next
        {
            return existing.clone();
        }
        let arc = Arc::new(next);
        *slot = Some(arc.clone());
        arc
    }
}

/// Encode raw image bytes into a `data:<mime>;base64,...` URI for NSH `ImageSrc`.
pub(super) fn encode_market_icon_data_uri(bytes: &[u8], mime: Option<&str>) -> Option<String> {
    if bytes.is_empty() {
        return None;
    }
    let normalized = mime
        .map(str::trim)
        .filter(|m| m.starts_with("image/"))
        .and_then(|m| m.split(';').next())
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .unwrap_or("image/png");
    let encoded = BASE64_STANDARD.encode(bytes);
    Some(format!("data:{normalized};base64,{encoded}"))
}

/// Returns `true` when `section` is rendered by the NSH `ManagementRoot`
/// surface (Phase 1: MCP, Skills, Prompts). Agents and Providers/Gateway
/// remain in GPUI until Phase 2–3.
pub(super) fn section_uses_nsh(section: ManagementSection) -> bool {
    matches!(
        management_primary_section(section),
        ManagementSection::Mcp | ManagementSection::Skills | ManagementSection::PromptsHooks
    )
}

impl ManagementCenter {
    /// Returns `true` when the currently active Config Center section is
    /// rendered by the NSH `ManagementRoot` surface.
    pub(super) fn active_section_uses_nsh(&self) -> bool {
        section_uses_nsh(self.navigation.active)
    }

    /// Mount (lazily) and synchronize the embedded NSH Config Center `AppView`.
    pub(super) fn render_nsh_surface(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Linux font-table reload: recreate the NSH view when GPUI's TextSystem
        // loads new fonts so the embedded engine picks up the updated font table.
        if self
            .nsh
            .host
            .as_ref()
            .is_some_and(|host| host.env.needs_font_table_reset(cx))
        {
            self.nsh.stop(cx);
        }

        let reduced_motion = crate::motion::reduced_motion(cx);

        if self.nsh.host.is_none() {
            let initial = self.build_management_nsh_snapshot(1, reduced_motion, cx);
            let (bridge, mut command_rx) = ManagementBridge::new(initial.clone());
            bridge.set_reduced_motion(reduced_motion);

            let (view, env) = mount_nsh_view::<ManagementRoot, ManagementBridge, Self>(
                "ai.vibex.management",
                bridge.clone(),
                reduced_motion,
                true,
                window,
                cx,
            );

            let window_handle = window.window_handle();
            let command_task = cx.spawn(async move |this, cx| {
                while let Some(cmd) = command_rx.next().await {
                    let updated = window_handle.update(cx, |_, window, cx| {
                        this.update(cx, |this, cx| {
                            this.handle_nsh_management_command(cmd, window, cx);
                        })
                    });
                    if updated.is_err() || matches!(updated, Ok(Err(_))) {
                        break;
                    }
                }
            });

            self.nsh.host = Some(NshSurfaceHost {
                view,
                bridge,
                env,
                last_snapshot: initial,
                _command_task: command_task,
            });
        } else {
            let env_changed = if let Some(host) = self.nsh.host.as_mut() {
                host.sync_env(reduced_motion, cx)
            } else {
                false
            };

            let current_revision = self
                .nsh
                .host
                .as_ref()
                .map(|host| host.last_snapshot.revision)
                .unwrap_or(1);
            let mut next_snapshot =
                self.build_management_nsh_snapshot(current_revision, reduced_motion, cx);

            if let Some(host) = self.nsh.host.as_mut() {
                let snapshot_changed = env_changed || next_snapshot != host.last_snapshot;
                if snapshot_changed {
                    next_snapshot.revision = host.env.next_revision();
                    host.push_if_changed(next_snapshot, true);
                }
            }
        }

        let Some(view) = self.nsh.host.as_ref().map(|host| host.view.clone()) else {
            return div().size_full().into_any_element();
        };

        div()
            .id("management-center-nsh")
            .size_full()
            .min_w_0()
            .min_h_0()
            .bg(cx.theme().background)
            .child(view)
            .into_any_element()
    }

    /// Project current `ManagementCenter` state into an Arc-sharded
    /// [`ManagementSnapshot`] for NSH `ManagementRoot`.
    pub(super) fn build_management_nsh_snapshot(
        &mut self,
        revision: u64,
        reduced_motion: bool,
        cx: &Context<Self>,
    ) -> ManagementSnapshot {
        let active_section = management_primary_section(self.navigation.active);
        let locale = current_nsh_locale();
        let appearance = current_nsh_appearance(reduced_motion, cx);
        let theme = build_nsh_theme_palette(cx);
        let dark_mode = cx.theme().is_dark();

        // Ordered agent targets for logos & enablement matrices.
        let visible_agents: Vec<_> = self
            .snapshot
            .agents
            .iter()
            .filter(|agent| agent.is_user_visible())
            .collect();
        let order_entries: Vec<AgentOrderEntry> = visible_agents
            .iter()
            .map(|agent| AgentOrderEntry {
                id: agent.id.as_str().to_string(),
                label: agent.label.clone(),
            })
            .collect();
        let ordered_ids = ordered_agent_ids(&order_entries, &self.agent_ordering);
        let mut agents: Vec<AgentTargetInfo> = visible_agents
            .iter()
            .map(|agent| {
                let id = agent.id.as_str().to_string();
                AgentTargetInfo {
                    brand_identity: id.clone(),
                    display_name: agent.label.clone(),
                    id,
                    added: agent.added,
                }
            })
            .collect();
        agents.sort_by_key(|info| {
            ordered_ids
                .iter()
                .position(|id| id == &info.id)
                .unwrap_or(usize::MAX)
        });

        let gateway_running =
            self.gateway.runtime.status == vibex_core::ModelGatewayStatus::Running;
        let gateway_port = self.gateway.runtime.port;
        let remote_label = if self.runtime.is_none() && self.backend.is_some() {
            Some(
                locale
                    .tr("Remote authority", "远程运行时", "遠端執行階段")
                    .to_string(),
            )
        } else {
            None
        };

        let nav_slice = NavSummarySlice {
            agents_count: visible_agents.iter().filter(|a| a.added).count(),
            providers_count: self.providers.len(),
            mcp_count: self.snapshot.mcp_servers.len(),
            skills_count: self.snapshot.skills.len(),
            prompts_count: self.snapshot.prompts.len(),
            gateway_running,
            gateway_port,
            remote_label,
        };

        let mcp_busy = match &self.mutation {
            Some(ManagementMutation::McpAction(action)) => Some(action.clone()),
            _ => None,
        };
        let skill_busy = match &self.mutation {
            Some(ManagementMutation::SkillAction(action)) => Some(action.clone()),
            _ => None,
        };
        let prompt_busy = match &self.mutation {
            Some(ManagementMutation::PromptAction(action)) => Some(action.clone()),
            _ => None,
        };

        let mcp_editor_init = self.build_mcp_editor_draft_init(cx);
        let mcp_slice = McpSlice {
            loading: self.loading,
            busy_action: mcp_busy,
            servers: self.snapshot.mcp_servers.clone(),
            selected_id: self.selected_mcp_id.clone(),
            validation: self.mcp_validation.clone(),
            editor_open: self.mcp_editor_open,
            editor_nonce: self.nsh.mcp_editor_nonce,
            editor_init: mcp_editor_init,
            import_open: self.mcp_import_open,
            discovery: self.mcp_discovery.clone(),
            market_open: self.mcp_market_open,
            market_query_nonce: self.nsh.mcp_market_query_nonce,
            market_query_seed: self.mcp_market_query.read(cx).value().to_string(),
            market_transport: self
                .mcp_market_transport
                .map(MarketTransportFilter::request_filter),
            market_entries: self.mcp_market_entries.clone(),
            market_page: self.mcp_market_page,
            market_has_more: self.mcp_market_has_more,
            market_total: self.mcp_market_total,
            market_loading: self.mcp_market_loading,
            market_error: self.mcp_market_error.clone(),
            market_install_target: self.mcp_market_install_target.clone(),
            market_install_nonce: self.nsh.mcp_install_nonce,
            market_install_agents: self.mcp_market_install_agents.clone(),
        };

        let skill_editor_init = self.build_skill_editor_draft_init(cx);
        let skills_slice = SkillsSlice {
            loading: self.loading,
            busy_action: skill_busy,
            skills: self.snapshot.skills.clone(),
            selected_id: self.selected_skill_id.clone(),
            validation: self.skill_validation.clone(),
            editor_open: self.skill_editor_open,
            editor_nonce: self.nsh.skill_editor_nonce,
            editor_init: skill_editor_init,
            import_open: self.skill_import_open,
            discovery: self.skill_discovery.clone(),
            market_open: self.skill_market_open,
            market_query_nonce: self.nsh.skill_market_query_nonce,
            market_query_seed: self.skill_market_query.read(cx).value().to_string(),
            market_sort: self.skill_market_sort,
            market_entries: self.skill_market_entries.clone(),
            market_summaries: self.skill_market_summaries.clone(),
            market_page: self.skill_market_page,
            market_next_cursor: self.skill_market_next_cursor.clone(),
            market_loading: self.skill_market_loading,
            market_loading_more: self.skill_market_loading_more,
            market_error: self.skill_market_error.clone(),
            market_install_target: self.skill_market_install_target.clone(),
            market_install_nonce: self.nsh.skill_install_nonce,
            market_install_agents: self.skill_market_install_agents.clone(),
            market_document: self.skill_market_document.clone(),
            market_preview_loading: self.skill_market_preview_loading,
            market_install_armed: self.skill_market_install_armed,
        };

        let prompt_editor_init = self.build_prompt_editor_draft_init();
        let prompts_slice = PromptsSlice {
            loading: self.loading,
            busy_action: prompt_busy,
            prompts: self.snapshot.prompts.clone(),
            selected_id: self.selected_prompt_id.clone(),
            editor_nonce: self.nsh.prompt_editor_nonce,
            editor_init: prompt_editor_init,
        };

        let nav = ManagementNshState::reuse_or_update_arc(&mut self.nsh.cached_nav, nav_slice);
        let agents_arc =
            ManagementNshState::reuse_or_update_arc(&mut self.nsh.cached_agents, agents);
        let market_icons = ManagementNshState::reuse_or_update_arc(
            &mut self.nsh.cached_icons,
            self.nsh.market_icon_data_uris.clone(),
        );
        let mcp = ManagementNshState::reuse_or_update_arc(&mut self.nsh.cached_mcp, mcp_slice);
        let skills =
            ManagementNshState::reuse_or_update_arc(&mut self.nsh.cached_skills, skills_slice);
        let prompts =
            ManagementNshState::reuse_or_update_arc(&mut self.nsh.cached_prompts, prompts_slice);

        ManagementSnapshot {
            revision,
            theme,
            appearance,
            locale,
            dark_mode,
            active_section,
            refreshing: self.loading,
            nav,
            agents: agents_arc,
            market_icons,
            mcp,
            skills,
            prompts,
        }
    }

    fn build_mcp_editor_draft_init(&self, cx: &Context<Self>) -> McpEditorDraftInit {
        if let Some(editing_id) = self.editing_mcp_server_id.as_deref()
            && let Some(existing) = self
                .snapshot
                .mcp_servers
                .iter()
                .find(|server| server.id.as_str() == editing_id)
        {
            return McpEditorDraftInit {
                editing_id: Some(existing.id.as_str().to_string()),
                transport: existing.transport_kind,
                scope: existing.scope_kind,
                name: existing.display_name.clone(),
                command: existing.command.clone().unwrap_or_default(),
                args_text: existing.args.join("\n"),
                url: existing.url.clone().unwrap_or_default(),
                env_text: existing
                    .env
                    .iter()
                    .map(|e| format!("{}={}", e.name, e.value))
                    .collect::<Vec<_>>()
                    .join("\n"),
                headers_text: existing
                    .headers
                    .iter()
                    .map(|h| format!("{}: {}", h.name, h.value))
                    .collect::<Vec<_>>()
                    .join("\n"),
                description: existing.description.clone().unwrap_or_default(),
            };
        }

        McpEditorDraftInit {
            editing_id: self.editing_mcp_server_id.clone(),
            transport: self.mcp_transport_draft,
            scope: self.mcp_scope_draft,
            name: self.mcp_name_draft.read(cx).value().to_string(),
            command: self.mcp_command_draft.read(cx).value().to_string(),
            args_text: self.mcp_args_draft.read(cx).value().to_string(),
            url: self.mcp_url_draft.read(cx).value().to_string(),
            env_text: self.mcp_env_draft.read(cx).value().to_string(),
            headers_text: self.mcp_headers_draft.read(cx).value().to_string(),
            description: self.mcp_description_draft.read(cx).value().to_string(),
        }
    }

    fn build_skill_editor_draft_init(&self, cx: &Context<Self>) -> SkillEditorDraftInit {
        if let Some(editing_id) = self.editing_skill_id.as_deref()
            && let Some(existing) = self
                .snapshot
                .skills
                .iter()
                .find(|skill| skill.id.as_str() == editing_id)
        {
            return SkillEditorDraftInit {
                editing_id: Some(existing.id.as_str().to_string()),
                name: existing.display_name.clone(),
                description: existing.description.clone().unwrap_or_default(),
                body: existing.body.clone().unwrap_or_default(),
            };
        }

        SkillEditorDraftInit {
            editing_id: self.editing_skill_id.clone(),
            name: self.skill_name_draft.read(cx).value().to_string(),
            description: self.skill_description_draft.read(cx).value().to_string(),
            body: self.skill_body_draft.read(cx).value().to_string(),
        }
    }

    fn build_prompt_editor_draft_init(&self) -> PromptEditorDraftInit {
        if let Some(prompt) = self.selected_prompt() {
            PromptEditorDraftInit {
                selected_id: Some(prompt.id.as_str().to_string()),
                name: prompt.display_name.clone(),
                body: prompt.body.clone(),
            }
        } else {
            PromptEditorDraftInit {
                selected_id: None,
                name: String::new(),
                body: String::new(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phase_one_routes_mcp_skills_and_prompts_to_nsh() {
        assert!(section_uses_nsh(ManagementSection::Mcp));
        assert!(section_uses_nsh(ManagementSection::Skills));
        assert!(section_uses_nsh(ManagementSection::PromptsHooks));

        assert!(!section_uses_nsh(ManagementSection::Agents));
        assert!(!section_uses_nsh(ManagementSection::Providers));
        assert!(!section_uses_nsh(ManagementSection::Advanced));
    }

    #[test]
    fn encode_market_icon_data_uri_normalizes_mime_and_rejects_empty() {
        assert_eq!(encode_market_icon_data_uri(&[], Some("image/png")), None);
        assert_eq!(
            encode_market_icon_data_uri(b"hi", None).as_deref(),
            Some("data:image/png;base64,aGk=")
        );
        assert_eq!(
            encode_market_icon_data_uri(b"hi", Some(" image/svg+xml ; charset=utf-8 ")).as_deref(),
            Some("data:image/svg+xml;base64,aGk=")
        );
        assert_eq!(
            encode_market_icon_data_uri(b"hi", Some("text/plain")).as_deref(),
            Some("data:image/png;base64,aGk=")
        );
    }

    #[test]
    fn nsh_state_caches_icons_and_reuses_unchanged_arc_slices() {
        let mut state = ManagementNshState::default();
        state.store_market_icon("empty".into(), Some("image/png"), &[]);
        assert!(state.market_icon_data_uris.is_empty());

        state.store_market_icon("mcp/demo".into(), Some("image/webp"), b"abc");
        assert_eq!(
            state
                .market_icon_data_uris
                .get("mcp/demo")
                .map(String::as_str),
            Some("data:image/webp;base64,YWJj")
        );

        let first = ManagementNshState::reuse_or_update_arc(
            &mut state.cached_icons,
            state.market_icon_data_uris.clone(),
        );
        let second = ManagementNshState::reuse_or_update_arc(
            &mut state.cached_icons,
            state.market_icon_data_uris.clone(),
        );
        assert!(
            Arc::ptr_eq(&first, &second),
            "unchanged snapshot slices should reuse the same Arc pointer"
        );

        state.store_market_icon("mcp/other".into(), Some("image/png"), b"xyz");
        let third = ManagementNshState::reuse_or_update_arc(
            &mut state.cached_icons,
            state.market_icon_data_uris.clone(),
        );
        assert!(
            !Arc::ptr_eq(&second, &third),
            "mutated snapshot slices should allocate a new Arc pointer"
        );
    }
}
