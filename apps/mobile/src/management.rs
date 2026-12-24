//! Mobile Config Center controller bridging `ManagementBackend` (over
//! `WebRemoteBackend`) to the native mobile UI (`vibex_mobile_ui::screens::management`).

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet, HashMap},
    rc::Rc,
    sync::Arc,
};

use base64::Engine as _;
use nsh_core::prelude::*;
use vibex_backend::{ManagementBackend, MutationRequest};
use vibex_core::{
    AgentCredentialStatus, AgentId, AgentInstallStatus, AgentListRequest,
    AgentManagedInstallStatus, AgentModelProviderTestStatus, AgentRefreshSnapshotRequest,
    AgentSnapshotEntry, AgentSourceKind, AgentUpdateConfigRequest, GatewaySnapshot, McpServer,
    McpServerAgentMatrix, McpServerDeleteRequest, McpServerId, McpServerScopeKind,
    McpServerSetAgentMatrixRequest, McpServerStatus, McpServerTransportKind,
    McpServerUpdateRequest, McpServerValidateRequest, McpServerValidationStatus,
    ModelGatewayStatus, ModelProviderProfile, ModelProviderProfileId, ModelProviderProfileStatus,
    ModelProviderProfileUpdateRequest, ModelProviderTestRequest, ModelRoute, Prompt,
    PromptCreateRequest, PromptDeleteRequest, PromptId, PromptKind, PromptScopeKind, PromptStatus,
    PromptUpdateRequest, ResolvedAgentProgramOrigin, ResourceAgentMatrixSourceKind, Skill,
    SkillAgentMatrix, SkillDeleteRequest, SkillId, SkillScopeKind, SkillSetAgentMatrixRequest,
    SkillSourceKind, SkillStatus, SkillUpdateRequest, SkillValidateRequest, SkillValidationStatus,
    unix_timestamp_ms,
};
use vibex_mobile_ui::{
    copy,
    screens::management::{
        AgentItemView, AgentMatrixRowView, GatewaySummaryView, ItemFeedbackView, ManagementHost,
        ManagementTabView, ManagementTone, McpServerItemView, PromptItemView,
        ProviderCredentialView, ProviderEndpointView, ProviderItemView, RouteGroupItemView,
        RouteGroupMemberView, SkillItemView,
    },
};

use crate::session::detach;

#[derive(Clone, Debug, PartialEq, Eq)]
struct CachedResourceIcon {
    data_uri: Option<String>,
    svg_markup: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ResourceIconFetchKind {
    McpMarketEntry,
    MarketAssetUrl,
}

#[derive(Default)]
struct ManagementCache {
    agents: Vec<AgentSnapshotEntry>,
    agents_loaded: bool,
    gateway: Option<GatewaySnapshot>,
    providers: Vec<ModelProviderProfile>,
    routes: Vec<ModelRoute>,
    providers_loaded: bool,
    mcp_servers: Vec<McpServer>,
    mcp_loaded: bool,
    skills: Vec<Skill>,
    skills_loaded: bool,
    prompts: Vec<Prompt>,
    prompts_loaded: bool,
    market_icons: HashMap<String, Option<CachedResourceIcon>>,
    pending_icons: BTreeSet<String>,
    generation: u64,
}

/// Reactive state + `ManagementBackend` RPC controller for mobile Config Center.
#[derive(Clone)]
pub(crate) struct ManagementController {
    backend: Arc<dyn ManagementBackend>,
    alive: Rc<Cell<bool>>,
    open: Signal<bool>,
    active_tab: Signal<ManagementTabView>,
    loading: Signal<bool>,
    busy: Signal<bool>,
    runtime_label: Signal<Option<SharedString>>,
    error: Signal<Option<SharedString>>,
    notice: Signal<Option<SharedString>>,
    actionable_update_count: Signal<usize>,
    agents: Signal<Vec<AgentItemView>>,
    gateway: Signal<GatewaySummaryView>,
    providers: Signal<Vec<ProviderItemView>>,
    routes: Signal<Vec<RouteGroupItemView>>,
    mcp_servers: Signal<Vec<McpServerItemView>>,
    skills: Signal<Vec<SkillItemView>>,
    prompts: Signal<Vec<PromptItemView>>,
    item_feedback: Signal<Option<ItemFeedbackView>>,
    cache: Rc<RefCell<ManagementCache>>,
}

impl ManagementController {
    pub(crate) fn new(
        backend: Arc<dyn ManagementBackend>,
        runtime_label: Signal<Option<SharedString>>,
        alive: Rc<Cell<bool>>,
    ) -> Self {
        Self {
            backend,
            alive,
            open: signal(false),
            active_tab: signal(ManagementTabView::Agents),
            loading: signal(false),
            busy: signal(false),
            runtime_label,
            error: signal(None),
            notice: signal(None),
            actionable_update_count: signal(0),
            agents: signal(Vec::new()),
            gateway: signal(GatewaySummaryView::default()),
            providers: signal(Vec::new()),
            routes: signal(Vec::new()),
            mcp_servers: signal(Vec::new()),
            skills: signal(Vec::new()),
            prompts: signal(Vec::new()),
            item_feedback: signal(None),
            cache: Rc::new(RefCell::new(ManagementCache::default())),
        }
    }

    pub(crate) fn open_page(&self) {
        self.error.set(None);
        self.notice.set(None);
        self.item_feedback.set(None);
        self.open.set(true);
        self.ensure_tab_loaded(self.active_tab.get_untracked(), false);
    }

    pub(crate) fn close_page(&self) {
        self.open.set(false);
    }

    pub(crate) fn mark_stale(&self) {
        {
            let mut cache = self.cache.borrow_mut();
            cache.agents_loaded = false;
            cache.providers_loaded = false;
            cache.mcp_loaded = false;
            cache.skills_loaded = false;
            cache.prompts_loaded = false;
        }
        if self.open.get_untracked() {
            self.ensure_tab_loaded(self.active_tab.get_untracked(), true);
        }
    }

    pub(crate) fn reset(&self) {
        self.open.set(false);
        self.active_tab.set(ManagementTabView::Agents);
        self.loading.set(false);
        self.busy.set(false);
        self.error.set(None);
        self.notice.set(None);
        self.actionable_update_count.set(0);
        self.agents.set(Vec::new());
        self.gateway.set(GatewaySummaryView::default());
        self.providers.set(Vec::new());
        self.routes.set(Vec::new());
        self.mcp_servers.set(Vec::new());
        self.skills.set(Vec::new());
        self.prompts.set(Vec::new());
        self.item_feedback.set(None);
        *self.cache.borrow_mut() = ManagementCache::default();
    }

    pub(crate) fn select_tab(&self, tab: ManagementTabView) {
        self.active_tab.set(tab);
        self.error.set(None);
        self.item_feedback.set(None);
        self.ensure_tab_loaded(tab, false);
    }

    pub(crate) fn refresh_active_tab(&self) {
        self.error.set(None);
        self.notice.set(None);
        self.item_feedback.set(None);
        self.ensure_tab_loaded(self.active_tab.get_untracked(), true);
    }

    fn ensure_tab_loaded(&self, tab: ManagementTabView, force: bool) {
        let (already_loaded, need_agents_for_matrix, req_gen) = {
            let mut cache = self.cache.borrow_mut();
            let loaded = match tab {
                ManagementTabView::Agents => cache.agents_loaded,
                ManagementTabView::Providers => cache.providers_loaded,
                ManagementTabView::Mcp => cache.mcp_loaded,
                ManagementTabView::Skills => cache.skills_loaded,
                ManagementTabView::Prompts => cache.prompts_loaded,
            };
            let need_agents = matches!(tab, ManagementTabView::Mcp | ManagementTabView::Skills)
                && !cache.agents_loaded;
            if loaded && !force && !need_agents {
                return;
            }
            if force && matches!(tab, ManagementTabView::Mcp | ManagementTabView::Skills) {
                cache.market_icons.retain(|_, v| v.is_some());
            }
            cache.generation = cache.generation.wrapping_add(1);
            (loaded, need_agents, cache.generation)
        };
        let _ = already_loaded;
        self.loading.set(true);

        let ctrl = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            match tab {
                ManagementTabView::Agents => {
                    let res = crate::runtime::handle()
                        .spawn(async move {
                            let agents_fut = backend.list_agents(AgentListRequest {
                                include_disabled: true,
                            });
                            let gw_fut = backend.model_gateway_snapshot();
                            tokio::join!(agents_fut, gw_fut)
                        })
                        .await;
                    if !ctrl.alive.get() || ctrl.cache.borrow().generation != req_gen {
                        return;
                    }
                    ctrl.loading.set(false);
                    match res {
                        Ok((Ok(agents_resp), gw_res)) => {
                            {
                                let mut cache = ctrl.cache.borrow_mut();
                                cache.agents = agents_resp.agents;
                                cache.agents_loaded = true;
                                if let Ok(gw) = gw_res {
                                    cache.gateway = Some(gw);
                                }
                            }
                            ctrl.project_agents();
                            ctrl.project_gateway();
                        }
                        Ok((Err(err), _)) => ctrl.error.set(Some(err.message.into())),
                        Err(err) => ctrl.error.set(Some(err.to_string().into())),
                    }
                }
                ManagementTabView::Providers => {
                    let res = crate::runtime::handle()
                        .spawn(async move {
                            let gw_fut = backend.model_gateway_snapshot();
                            let prov_fut = backend.list_model_provider_profiles();
                            let routes_fut = backend.list_model_routes();
                            tokio::join!(gw_fut, prov_fut, routes_fut)
                        })
                        .await;
                    if !ctrl.alive.get() || ctrl.cache.borrow().generation != req_gen {
                        return;
                    }
                    ctrl.loading.set(false);
                    match res {
                        Ok((gw_res, prov_res, routes_res)) => {
                            let mut first_err: Option<String> = None;
                            {
                                let mut cache = ctrl.cache.borrow_mut();
                                match gw_res {
                                    Ok(gw) => cache.gateway = Some(gw),
                                    Err(err) => {
                                        if first_err.is_none() {
                                            first_err = Some(err.message);
                                        }
                                    }
                                }
                                match prov_res {
                                    Ok(provs) => cache.providers = provs,
                                    Err(err) => {
                                        if first_err.is_none() {
                                            first_err = Some(err.message);
                                        }
                                    }
                                }
                                match routes_res {
                                    Ok(routes) => cache.routes = routes,
                                    Err(err) => {
                                        if first_err.is_none() {
                                            first_err = Some(err.message);
                                        }
                                    }
                                }
                                cache.providers_loaded = true;
                            }
                            ctrl.project_gateway();
                            ctrl.project_providers_and_routes();
                            if let Some(err) = first_err {
                                ctrl.error.set(Some(err.into()));
                            }
                        }
                        Err(err) => ctrl.error.set(Some(err.to_string().into())),
                    }
                }
                ManagementTabView::Mcp => {
                    let res = crate::runtime::handle()
                        .spawn(async move {
                            let mcp_fut = backend.mcp_servers();
                            let agents_fut = async {
                                if need_agents_for_matrix {
                                    Some(
                                        backend
                                            .list_agents(AgentListRequest {
                                                include_disabled: true,
                                            })
                                            .await,
                                    )
                                } else {
                                    None
                                }
                            };
                            tokio::join!(mcp_fut, agents_fut)
                        })
                        .await;
                    if !ctrl.alive.get() || ctrl.cache.borrow().generation != req_gen {
                        return;
                    }
                    ctrl.loading.set(false);
                    match res {
                        Ok((Ok(servers), agents_opt)) => {
                            {
                                let mut cache = ctrl.cache.borrow_mut();
                                cache.mcp_servers = servers;
                                cache.mcp_loaded = true;
                                if let Some(Ok(a)) = agents_opt {
                                    cache.agents = a.agents;
                                    cache.agents_loaded = true;
                                }
                            }
                            ctrl.project_agents();
                            ctrl.project_mcp();
                            ctrl.ensure_mcp_icons();
                        }
                        Ok((Err(err), _)) => ctrl.error.set(Some(err.message.into())),
                        Err(err) => ctrl.error.set(Some(err.to_string().into())),
                    }
                }
                ManagementTabView::Skills => {
                    let res = crate::runtime::handle()
                        .spawn(async move {
                            let skills_fut = backend.skills();
                            let agents_fut = async {
                                if need_agents_for_matrix {
                                    Some(
                                        backend
                                            .list_agents(AgentListRequest {
                                                include_disabled: true,
                                            })
                                            .await,
                                    )
                                } else {
                                    None
                                }
                            };
                            tokio::join!(skills_fut, agents_fut)
                        })
                        .await;
                    if !ctrl.alive.get() || ctrl.cache.borrow().generation != req_gen {
                        return;
                    }
                    ctrl.loading.set(false);
                    match res {
                        Ok((Ok(skills), agents_opt)) => {
                            {
                                let mut cache = ctrl.cache.borrow_mut();
                                cache.skills = skills;
                                cache.skills_loaded = true;
                                if let Some(Ok(a)) = agents_opt {
                                    cache.agents = a.agents;
                                    cache.agents_loaded = true;
                                }
                            }
                            ctrl.project_agents();
                            ctrl.project_skills();
                            ctrl.ensure_skill_icons();
                        }
                        Ok((Err(err), _)) => ctrl.error.set(Some(err.message.into())),
                        Err(err) => ctrl.error.set(Some(err.to_string().into())),
                    }
                }
                ManagementTabView::Prompts => {
                    let res = crate::runtime::handle()
                        .spawn(async move { backend.prompts().await })
                        .await;
                    if !ctrl.alive.get() || ctrl.cache.borrow().generation != req_gen {
                        return;
                    }
                    ctrl.loading.set(false);
                    match res {
                        Ok(Ok(prompts)) => {
                            {
                                let mut cache = ctrl.cache.borrow_mut();
                                cache.prompts = prompts;
                                cache.prompts_loaded = true;
                            }
                            ctrl.project_prompts();
                        }
                        Ok(Err(err)) => ctrl.error.set(Some(err.message.into())),
                        Err(err) => ctrl.error.set(Some(err.to_string().into())),
                    }
                }
            }
        });
    }

    // -----------------------------------------------------------------------
    // Mutations: Agents
    // -----------------------------------------------------------------------

    fn toggle_agent(&self, id: String, enabled: bool) {
        let Ok(agent_id) = AgentId::parse(&id) else {
            return;
        };
        let was_added = self
            .cache
            .borrow()
            .agents
            .iter()
            .find(|a| a.id == agent_id)
            .is_some_and(|a| a.added);
        self.busy.set(true);
        self.error.set(None);

        let ctrl = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            let req = MutationRequest::new(AgentUpdateConfigRequest {
                agent_id,
                added: if enabled && !was_added {
                    Some(true)
                } else {
                    None
                },
                enabled: Some(enabled),
                label_override: None,
                description_override: None,
                order_index: None,
                command: None,
                env: None,
                params: None,
                program_preference: None,
            });
            let res = crate::runtime::handle()
                .spawn(async move { backend.update_agent_config(req).await })
                .await;
            if !ctrl.alive.get() {
                return;
            }
            ctrl.busy.set(false);
            match res {
                Ok(Ok(updated)) => {
                    ctrl.upsert_agent(updated);
                }
                Ok(Err(err)) => ctrl.error.set(Some(err.message.into())),
                Err(err) => ctrl.error.set(Some(err.to_string().into())),
            }
        });
    }

    fn refresh_agent(&self, id: String) {
        let Ok(agent_id) = AgentId::parse(&id) else {
            return;
        };
        self.busy.set(true);
        self.error.set(None);
        let ctrl = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            let res = crate::runtime::handle()
                .spawn(async move {
                    backend
                        .refresh_agent_snapshot(AgentRefreshSnapshotRequest {
                            agent_id,
                            cwd_scope: None,
                        })
                        .await
                })
                .await;
            if !ctrl.alive.get() {
                return;
            }
            ctrl.busy.set(false);
            match res {
                Ok(Ok(resp)) => {
                    ctrl.upsert_agent(resp.agent);
                    ctrl.notice.set(Some(
                        copy::text(
                            "Agent status refreshed",
                            "已刷新 Agent 状态",
                            "已更新 Agent 狀態",
                        )
                        .into(),
                    ));
                }
                Ok(Err(err)) => ctrl.error.set(Some(err.message.into())),
                Err(err) => ctrl.error.set(Some(err.to_string().into())),
            }
        });
    }

    fn check_agent_update(&self, id: String) {
        let Ok(agent_id) = AgentId::parse(&id) else {
            return;
        };
        self.busy.set(true);
        self.error.set(None);
        let ctrl = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            let res = crate::runtime::handle()
                .spawn(async move {
                    backend
                        .check_managed_agent_update(MutationRequest::new(agent_id.clone()))
                        .await
                        .map(|state| (agent_id, state))
                })
                .await;
            if !ctrl.alive.get() {
                return;
            }
            ctrl.busy.set(false);
            match res {
                Ok(Ok((agent_id, state))) => {
                    let has_update = state.status == AgentManagedInstallStatus::UpdateAvailable;
                    {
                        let mut cache = ctrl.cache.borrow_mut();
                        if let Some(entry) = cache.agents.iter_mut().find(|a| a.id == agent_id) {
                            entry.managed_install = state;
                        }
                    }
                    ctrl.project_agents();
                    ctrl.notice.set(Some(
                        if has_update {
                            copy::text("Update available", "发现新版本可更新", "發現新版本可更新")
                        } else {
                            copy::text("Already up to date", "当前已是最新版本", "目前已是最新版本")
                        }
                        .into(),
                    ));
                }
                Ok(Err(err)) => ctrl.error.set(Some(err.message.into())),
                Err(err) => ctrl.error.set(Some(err.to_string().into())),
            }
        });
    }

    fn install_agent(&self, id: String) {
        let Ok(agent_id) = AgentId::parse(&id) else {
            return;
        };
        self.busy.set(true);
        self.error.set(None);
        let ctrl = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            let res = crate::runtime::handle()
                .spawn(async move {
                    let state = backend
                        .install_managed_agent(MutationRequest::new(agent_id.clone()))
                        .await?;
                    let refreshed = backend
                        .refresh_agent_snapshot(AgentRefreshSnapshotRequest {
                            agent_id: agent_id.clone(),
                            cwd_scope: None,
                        })
                        .await
                        .ok();
                    Ok::<_, vibex_backend::BackendError>((agent_id, state, refreshed))
                })
                .await;
            if !ctrl.alive.get() {
                return;
            }
            ctrl.busy.set(false);
            match res {
                Ok(Ok((agent_id, state, refreshed))) => {
                    if let Some(resp) = refreshed {
                        ctrl.upsert_agent(resp.agent);
                    } else {
                        let mut cache = ctrl.cache.borrow_mut();
                        if let Some(entry) = cache.agents.iter_mut().find(|a| a.id == agent_id) {
                            entry.managed_install = state;
                        }
                        drop(cache);
                        ctrl.project_agents();
                    }
                    ctrl.notice.set(Some(
                        copy::text(
                            "Managed Agent updated",
                            "托管 Agent 安装/更新完成",
                            "託管 Agent 安裝/更新完成",
                        )
                        .into(),
                    ));
                }
                Ok(Err(err)) => ctrl.error.set(Some(err.message.into())),
                Err(err) => ctrl.error.set(Some(err.to_string().into())),
            }
        });
    }

    fn upsert_agent(&self, updated: AgentSnapshotEntry) {
        {
            let mut cache = self.cache.borrow_mut();
            if let Some(slot) = cache.agents.iter_mut().find(|a| a.id == updated.id) {
                *slot = updated;
            } else {
                cache.agents.push(updated);
            }
        }
        self.project_agents();
    }

    // -----------------------------------------------------------------------
    // Mutations: Gateway & Providers
    // -----------------------------------------------------------------------

    fn toggle_gateway(&self, enabled: bool) {
        self.busy.set(true);
        self.error.set(None);
        let ctrl = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            let res = crate::runtime::handle()
                .spawn(async move { backend.set_model_gateway_enabled(enabled).await })
                .await;
            if !ctrl.alive.get() {
                return;
            }
            ctrl.busy.set(false);
            match res {
                Ok(Ok(gw)) => {
                    ctrl.cache.borrow_mut().gateway = Some(gw);
                    ctrl.project_gateway();
                }
                Ok(Err(err)) => ctrl.error.set(Some(err.message.into())),
                Err(err) => ctrl.error.set(Some(err.to_string().into())),
            }
        });
    }

    fn toggle_provider(&self, id: String, enabled: bool) {
        let Ok(profile_id) = ModelProviderProfileId::parse(&id) else {
            return;
        };
        let Some(mut profile) = self
            .cache
            .borrow()
            .providers
            .iter()
            .find(|p| p.id == profile_id)
            .cloned()
        else {
            return;
        };
        let expected_revision = profile.revision;
        profile.status = if enabled {
            ModelProviderProfileStatus::Enabled
        } else {
            ModelProviderProfileStatus::Disabled
        };

        self.busy.set(true);
        self.error.set(None);
        let ctrl = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            let res = crate::runtime::handle()
                .spawn(async move {
                    backend
                        .update_model_provider_profile(MutationRequest::new(
                            ModelProviderProfileUpdateRequest {
                                profile,
                                expected_revision,
                            },
                        ))
                        .await
                })
                .await;
            if !ctrl.alive.get() {
                return;
            }
            ctrl.busy.set(false);
            match res {
                Ok(Ok(updated)) => {
                    {
                        let mut cache = ctrl.cache.borrow_mut();
                        if let Some(slot) = cache.providers.iter_mut().find(|p| p.id == updated.id)
                        {
                            *slot = updated;
                        }
                    }
                    ctrl.project_providers_and_routes();
                }
                Ok(Err(err)) => ctrl.error.set(Some(err.message.into())),
                Err(err) => ctrl.error.set(Some(err.to_string().into())),
            }
        });
    }

    fn test_provider(&self, id: String) {
        let Ok(profile_id) = ModelProviderProfileId::parse(&id) else {
            return;
        };
        self.busy.set(true);
        self.item_feedback.set(Some(ItemFeedbackView {
            item_id: id.clone(),
            message: copy::text("Testing connection…", "正在测试连接…", "正在測試連線…")
                .to_string(),
            tone: ManagementTone::Accent,
        }));
        let ctrl = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            let res = crate::runtime::handle()
                .spawn(async move {
                    backend
                        .test_model_provider_profile(ModelProviderTestRequest {
                            model_provider_profile_id: profile_id,
                        })
                        .await
                })
                .await;
            if !ctrl.alive.get() {
                return;
            }
            ctrl.busy.set(false);
            match res {
                Ok(Ok(result)) => {
                    let tone = match result.status {
                        AgentModelProviderTestStatus::Pass => ManagementTone::Success,
                        AgentModelProviderTestStatus::Warn => ManagementTone::Warning,
                        AgentModelProviderTestStatus::Fail
                        | AgentModelProviderTestStatus::Unsupported => ManagementTone::Danger,
                    };
                    let msg = if result.message.trim().is_empty() {
                        result.code
                    } else {
                        result.message
                    };
                    ctrl.item_feedback.set(Some(ItemFeedbackView {
                        item_id: id,
                        message: msg,
                        tone,
                    }));
                }
                Ok(Err(err)) => {
                    ctrl.item_feedback.set(Some(ItemFeedbackView {
                        item_id: id,
                        message: err.message,
                        tone: ManagementTone::Danger,
                    }));
                }
                Err(err) => {
                    ctrl.item_feedback.set(Some(ItemFeedbackView {
                        item_id: id,
                        message: err.to_string(),
                        tone: ManagementTone::Danger,
                    }));
                }
            }
        });
    }

    // -----------------------------------------------------------------------
    // Mutations: MCP
    // -----------------------------------------------------------------------

    fn toggle_mcp(&self, id: String, enabled: bool) {
        let Ok(mcp_server_id) = McpServerId::parse(&id) else {
            return;
        };
        self.busy.set(true);
        self.error.set(None);
        let ctrl = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            let res = crate::runtime::handle()
                .spawn(async move {
                    backend
                        .update_mcp_server(MutationRequest::new(McpServerUpdateRequest {
                            mcp_server_id,
                            display_name: None,
                            transport_kind: None,
                            status: Some(if enabled {
                                McpServerStatus::Enabled
                            } else {
                                McpServerStatus::Disabled
                            }),
                            scope_kind: None,
                            project_id: None,
                            workspace_id: None,
                            command: None,
                            args: None,
                            env: None,
                            url: None,
                            headers: None,
                            description: None,
                            tags: None,
                        }))
                        .await
                })
                .await;
            if !ctrl.alive.get() {
                return;
            }
            ctrl.busy.set(false);
            match res {
                Ok(Ok(updated)) => {
                    {
                        let mut cache = ctrl.cache.borrow_mut();
                        if let Some(slot) =
                            cache.mcp_servers.iter_mut().find(|m| m.id == updated.id)
                        {
                            *slot = updated;
                        }
                    }
                    ctrl.project_mcp();
                }
                Ok(Err(err)) => ctrl.error.set(Some(err.message.into())),
                Err(err) => ctrl.error.set(Some(err.to_string().into())),
            }
        });
    }

    fn toggle_mcp_agent(&self, id: String, agent_id_str: String, enabled: bool) {
        let (Ok(mcp_server_id), Ok(agent_id)) =
            (McpServerId::parse(&id), AgentId::parse(&agent_id_str))
        else {
            return;
        };
        let mut matrix = self
            .cache
            .borrow()
            .mcp_servers
            .iter()
            .find(|m| m.id == mcp_server_id)
            .map(|m| m.agent_matrix.clone())
            .unwrap_or_default();
        let now = unix_timestamp_ms();
        if let Some(row) = matrix.iter_mut().find(|r| r.agent_id == agent_id) {
            row.enabled = enabled;
            row.source_kind = ResourceAgentMatrixSourceKind::Manual;
            row.updated_at_ms = now;
        } else {
            matrix.push(McpServerAgentMatrix {
                agent_id,
                enabled,
                source_kind: ResourceAgentMatrixSourceKind::Manual,
                updated_at_ms: now,
            });
        }

        self.busy.set(true);
        self.error.set(None);
        let ctrl = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            let res = crate::runtime::handle()
                .spawn(async move {
                    backend
                        .set_mcp_server_agent_matrix(MutationRequest::new(
                            McpServerSetAgentMatrixRequest {
                                mcp_server_id,
                                agent_matrix: matrix,
                            },
                        ))
                        .await
                })
                .await;
            if !ctrl.alive.get() {
                return;
            }
            ctrl.busy.set(false);
            match res {
                Ok(Ok(updated)) => {
                    {
                        let mut cache = ctrl.cache.borrow_mut();
                        if let Some(slot) =
                            cache.mcp_servers.iter_mut().find(|m| m.id == updated.id)
                        {
                            *slot = updated;
                        }
                    }
                    ctrl.project_mcp();
                }
                Ok(Err(err)) => ctrl.error.set(Some(err.message.into())),
                Err(err) => ctrl.error.set(Some(err.to_string().into())),
            }
        });
    }

    fn validate_mcp(&self, id: String) {
        let Ok(mcp_server_id) = McpServerId::parse(&id) else {
            return;
        };
        self.busy.set(true);
        self.item_feedback.set(Some(ItemFeedbackView {
            item_id: id.clone(),
            message: copy::text("Validating…", "正在验证…", "正在驗證…").to_string(),
            tone: ManagementTone::Accent,
        }));
        let ctrl = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            let res = crate::runtime::handle()
                .spawn(async move {
                    backend
                        .validate_mcp_server(McpServerValidateRequest {
                            mcp_server_id: Some(mcp_server_id),
                            candidate: None,
                        })
                        .await
                })
                .await;
            if !ctrl.alive.get() {
                return;
            }
            ctrl.busy.set(false);
            match res {
                Ok(Ok(result)) => {
                    let tone = match result.status {
                        McpServerValidationStatus::Pass => ManagementTone::Success,
                        McpServerValidationStatus::Warn => ManagementTone::Warning,
                        McpServerValidationStatus::Fail => ManagementTone::Danger,
                    };
                    ctrl.item_feedback.set(Some(ItemFeedbackView {
                        item_id: id,
                        message: result.message,
                        tone,
                    }));
                }
                Ok(Err(err)) => ctrl.item_feedback.set(Some(ItemFeedbackView {
                    item_id: id,
                    message: err.message,
                    tone: ManagementTone::Danger,
                })),
                Err(err) => ctrl.item_feedback.set(Some(ItemFeedbackView {
                    item_id: id,
                    message: err.to_string(),
                    tone: ManagementTone::Danger,
                })),
            }
        });
    }

    fn delete_mcp(&self, id: String) {
        let Ok(mcp_server_id) = McpServerId::parse(&id) else {
            return;
        };
        self.busy.set(true);
        self.error.set(None);
        let ctrl = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            let res = crate::runtime::handle()
                .spawn(async move {
                    backend
                        .delete_mcp_server(MutationRequest::new(McpServerDeleteRequest {
                            mcp_server_id: mcp_server_id.clone(),
                        }))
                        .await
                        .map(|()| mcp_server_id)
                })
                .await;
            if !ctrl.alive.get() {
                return;
            }
            ctrl.busy.set(false);
            match res {
                Ok(Ok(deleted_id)) => {
                    ctrl.cache
                        .borrow_mut()
                        .mcp_servers
                        .retain(|m| m.id != deleted_id);
                    ctrl.project_mcp();
                    ctrl.notice.set(Some(
                        copy::text("MCP server deleted", "已删除 MCP 服务", "已刪除 MCP 服務")
                            .into(),
                    ));
                }
                Ok(Err(err)) => ctrl.error.set(Some(err.message.into())),
                Err(err) => ctrl.error.set(Some(err.to_string().into())),
            }
        });
    }

    // -----------------------------------------------------------------------
    // Mutations: Skills
    // -----------------------------------------------------------------------

    fn toggle_skill(&self, id: String, enabled: bool) {
        let Ok(skill_id) = SkillId::parse(&id) else {
            return;
        };
        self.busy.set(true);
        self.error.set(None);
        let ctrl = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            let res = crate::runtime::handle()
                .spawn(async move {
                    backend
                        .update_skill(MutationRequest::new(SkillUpdateRequest {
                            skill_id,
                            display_name: None,
                            source_kind: None,
                            status: Some(if enabled {
                                SkillStatus::Enabled
                            } else {
                                SkillStatus::Disabled
                            }),
                            scope_kind: None,
                            project_id: None,
                            workspace_id: None,
                            source_uri: None,
                            description: None,
                            tags: None,
                            content_preview: None,
                            body: None,
                        }))
                        .await
                })
                .await;
            if !ctrl.alive.get() {
                return;
            }
            ctrl.busy.set(false);
            match res {
                Ok(Ok(updated)) => {
                    {
                        let mut cache = ctrl.cache.borrow_mut();
                        if let Some(slot) = cache.skills.iter_mut().find(|s| s.id == updated.id) {
                            *slot = updated;
                        }
                    }
                    ctrl.project_skills();
                }
                Ok(Err(err)) => ctrl.error.set(Some(err.message.into())),
                Err(err) => ctrl.error.set(Some(err.to_string().into())),
            }
        });
    }

    fn toggle_skill_agent(&self, id: String, agent_id_str: String, enabled: bool) {
        let (Ok(skill_id), Ok(agent_id)) = (SkillId::parse(&id), AgentId::parse(&agent_id_str))
        else {
            return;
        };
        let mut matrix = self
            .cache
            .borrow()
            .skills
            .iter()
            .find(|s| s.id == skill_id)
            .map(|s| s.agent_matrix.clone())
            .unwrap_or_default();
        let now = unix_timestamp_ms();
        if let Some(row) = matrix.iter_mut().find(|r| r.agent_id == agent_id) {
            row.enabled = enabled;
            row.source_kind = ResourceAgentMatrixSourceKind::Manual;
            row.updated_at_ms = now;
        } else {
            matrix.push(SkillAgentMatrix {
                agent_id,
                enabled,
                source_kind: ResourceAgentMatrixSourceKind::Manual,
                updated_at_ms: now,
            });
        }

        self.busy.set(true);
        self.error.set(None);
        let ctrl = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            let res = crate::runtime::handle()
                .spawn(async move {
                    backend
                        .set_skill_agent_matrix(MutationRequest::new(SkillSetAgentMatrixRequest {
                            skill_id,
                            agent_matrix: matrix,
                        }))
                        .await
                })
                .await;
            if !ctrl.alive.get() {
                return;
            }
            ctrl.busy.set(false);
            match res {
                Ok(Ok(updated)) => {
                    {
                        let mut cache = ctrl.cache.borrow_mut();
                        if let Some(slot) = cache.skills.iter_mut().find(|s| s.id == updated.id) {
                            *slot = updated;
                        }
                    }
                    ctrl.project_skills();
                }
                Ok(Err(err)) => ctrl.error.set(Some(err.message.into())),
                Err(err) => ctrl.error.set(Some(err.to_string().into())),
            }
        });
    }

    fn validate_skill(&self, id: String) {
        let Ok(skill_id) = SkillId::parse(&id) else {
            return;
        };
        self.busy.set(true);
        self.item_feedback.set(Some(ItemFeedbackView {
            item_id: id.clone(),
            message: copy::text("Validating…", "正在验证…", "正在驗證…").to_string(),
            tone: ManagementTone::Accent,
        }));
        let ctrl = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            let res = crate::runtime::handle()
                .spawn(async move {
                    backend
                        .validate_skill(SkillValidateRequest {
                            skill_id: Some(skill_id),
                            candidate: None,
                        })
                        .await
                })
                .await;
            if !ctrl.alive.get() {
                return;
            }
            ctrl.busy.set(false);
            match res {
                Ok(Ok(result)) => {
                    let tone = match result.status {
                        SkillValidationStatus::Pass => ManagementTone::Success,
                        SkillValidationStatus::Warn => ManagementTone::Warning,
                        SkillValidationStatus::Fail => ManagementTone::Danger,
                    };
                    ctrl.item_feedback.set(Some(ItemFeedbackView {
                        item_id: id,
                        message: result.message,
                        tone,
                    }));
                }
                Ok(Err(err)) => ctrl.item_feedback.set(Some(ItemFeedbackView {
                    item_id: id,
                    message: err.message,
                    tone: ManagementTone::Danger,
                })),
                Err(err) => ctrl.item_feedback.set(Some(ItemFeedbackView {
                    item_id: id,
                    message: err.to_string(),
                    tone: ManagementTone::Danger,
                })),
            }
        });
    }

    fn delete_skill(&self, id: String) {
        let Ok(skill_id) = SkillId::parse(&id) else {
            return;
        };
        self.busy.set(true);
        self.error.set(None);
        let ctrl = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            let res = crate::runtime::handle()
                .spawn(async move {
                    backend
                        .delete_skill(MutationRequest::new(SkillDeleteRequest {
                            skill_id: skill_id.clone(),
                        }))
                        .await
                        .map(|()| skill_id)
                })
                .await;
            if !ctrl.alive.get() {
                return;
            }
            ctrl.busy.set(false);
            match res {
                Ok(Ok(deleted_id)) => {
                    ctrl.cache
                        .borrow_mut()
                        .skills
                        .retain(|s| s.id != deleted_id);
                    ctrl.project_skills();
                    ctrl.notice.set(Some(
                        copy::text("Skill deleted", "已删除 Skill", "已刪除 Skill").into(),
                    ));
                }
                Ok(Err(err)) => ctrl.error.set(Some(err.message.into())),
                Err(err) => ctrl.error.set(Some(err.to_string().into())),
            }
        });
    }

    // -----------------------------------------------------------------------
    // Mutations: Prompts
    // -----------------------------------------------------------------------

    fn save_prompt(&self, id: Option<String>, title: String, body: String, enabled: bool) {
        let parsed_id = match id {
            Some(id_str) => match PromptId::parse(&id_str) {
                Ok(parsed) => Some(parsed),
                Err(err) => {
                    self.error.set(Some(err.to_string().into()));
                    return;
                }
            },
            None => None,
        };
        self.busy.set(true);
        self.error.set(None);
        let status = if enabled {
            PromptStatus::Enabled
        } else {
            PromptStatus::Disabled
        };
        let ctrl = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            let res = crate::runtime::handle()
                .spawn(async move {
                    if let Some(prompt_id) = parsed_id {
                        backend
                            .update_prompt(MutationRequest::new(PromptUpdateRequest {
                                prompt_id,
                                display_name: Some(title),
                                kind: None,
                                status: Some(status),
                                scope_kind: None,
                                project_id: None,
                                workspace_id: None,
                                body: Some(body),
                                description: None,
                                tags: None,
                            }))
                            .await
                    } else {
                        backend
                            .create_prompt(MutationRequest::new(PromptCreateRequest {
                                display_name: title,
                                kind: PromptKind::ReusablePrompt,
                                status,
                                scope_kind: PromptScopeKind::User,
                                project_id: None,
                                workspace_id: None,
                                body,
                                description: None,
                                tags: Vec::new(),
                            }))
                            .await
                    }
                })
                .await;
            if !ctrl.alive.get() {
                return;
            }
            ctrl.busy.set(false);
            match res {
                Ok(Ok(saved)) => {
                    {
                        let mut cache = ctrl.cache.borrow_mut();
                        if let Some(slot) = cache.prompts.iter_mut().find(|p| p.id == saved.id) {
                            *slot = saved;
                        } else {
                            cache.prompts.insert(0, saved);
                        }
                    }
                    ctrl.project_prompts();
                    ctrl.notice.set(Some(
                        copy::text("Prompt saved", "已保存提示词", "已儲存提示詞").into(),
                    ));
                }
                Ok(Err(err)) => ctrl.error.set(Some(err.message.into())),
                Err(err) => ctrl.error.set(Some(err.to_string().into())),
            }
        });
    }

    fn toggle_prompt(&self, id: String, enabled: bool) {
        let Ok(prompt_id) = PromptId::parse(&id) else {
            return;
        };
        self.busy.set(true);
        self.error.set(None);
        let ctrl = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            let res = crate::runtime::handle()
                .spawn(async move {
                    backend
                        .update_prompt(MutationRequest::new(PromptUpdateRequest {
                            prompt_id,
                            display_name: None,
                            kind: None,
                            status: Some(if enabled {
                                PromptStatus::Enabled
                            } else {
                                PromptStatus::Disabled
                            }),
                            scope_kind: None,
                            project_id: None,
                            workspace_id: None,
                            body: None,
                            description: None,
                            tags: None,
                        }))
                        .await
                })
                .await;
            if !ctrl.alive.get() {
                return;
            }
            ctrl.busy.set(false);
            match res {
                Ok(Ok(updated)) => {
                    {
                        let mut cache = ctrl.cache.borrow_mut();
                        if let Some(slot) = cache.prompts.iter_mut().find(|p| p.id == updated.id) {
                            *slot = updated;
                        }
                    }
                    ctrl.project_prompts();
                }
                Ok(Err(err)) => ctrl.error.set(Some(err.message.into())),
                Err(err) => ctrl.error.set(Some(err.to_string().into())),
            }
        });
    }

    fn delete_prompt(&self, id: String) {
        let Ok(prompt_id) = PromptId::parse(&id) else {
            return;
        };
        self.busy.set(true);
        self.error.set(None);
        let ctrl = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            let res = crate::runtime::handle()
                .spawn(async move {
                    backend
                        .delete_prompt(MutationRequest::new(PromptDeleteRequest {
                            prompt_id: prompt_id.clone(),
                        }))
                        .await
                        .map(|()| prompt_id)
                })
                .await;
            if !ctrl.alive.get() {
                return;
            }
            ctrl.busy.set(false);
            match res {
                Ok(Ok(deleted_id)) => {
                    ctrl.cache
                        .borrow_mut()
                        .prompts
                        .retain(|p| p.id != deleted_id);
                    ctrl.project_prompts();
                    ctrl.notice.set(Some(
                        copy::text("Prompt deleted", "已删除提示词", "已刪除提示詞").into(),
                    ));
                }
                Ok(Err(err)) => ctrl.error.set(Some(err.message.into())),
                Err(err) => ctrl.error.set(Some(err.to_string().into())),
            }
        });
    }

    // -----------------------------------------------------------------------
    // Projections
    // -----------------------------------------------------------------------

    fn project_agents(&self) {
        let cache = self.cache.borrow();
        let mut updates = 0_usize;
        let mut projected: Vec<AgentItemView> = cache
            .agents
            .iter()
            .filter(|a| a.deleted_at_ms.is_none())
            .map(|a| {
                let has_update = a.managed_install.managed
                    && a.managed_install.status == AgentManagedInstallStatus::UpdateAvailable;
                if has_update && a.added && a.enabled {
                    updates += 1;
                }
                let install_busy = matches!(
                    a.managed_install.status,
                    AgentManagedInstallStatus::Installing
                        | AgentManagedInstallStatus::Upgrading
                        | AgentManagedInstallStatus::Uninstalling
                );
                let (status_label, status_tone) = if install_busy {
                    (
                        copy::text("Working…", "处理中…", "處理中…"),
                        ManagementTone::Accent,
                    )
                } else if has_update {
                    (
                        copy::text("Update", "可更新", "可更新"),
                        ManagementTone::Success,
                    )
                } else if a.added && a.enabled && a.installed {
                    (
                        copy::text("Enabled", "已启用", "已啟用"),
                        ManagementTone::Success,
                    )
                } else if a.added && a.enabled && !a.installed {
                    (
                        copy::text("Missing", "未安装", "未安裝"),
                        ManagementTone::Warning,
                    )
                } else if a.install_status == AgentInstallStatus::Installed || a.installed {
                    (
                        copy::text("Disabled", "已停用", "已停用"),
                        ManagementTone::Neutral,
                    )
                } else {
                    (
                        copy::text("Not installed", "未安装", "未安裝"),
                        ManagementTone::Neutral,
                    )
                };

                let origin_summary = match a.resolved_origin.as_ref() {
                    Some(ResolvedAgentProgramOrigin::UserCli { .. }) => {
                        copy::text("Local CLI", "本地 CLI", "本機 CLI").to_string()
                    }
                    Some(ResolvedAgentProgramOrigin::UserCliWithManagedAdapter { .. }) => {
                        copy::text(
                            "Local CLI + Managed Adapter",
                            "本地 CLI + 托管适配器",
                            "本機 CLI + 託管配接器",
                        )
                        .to_string()
                    }
                    Some(ResolvedAgentProgramOrigin::ManagedCopy { .. }) => {
                        copy::text("Vibex Managed", "Vibex 托管", "Vibex 託管").to_string()
                    }
                    Some(ResolvedAgentProgramOrigin::Custom { command }) => command.clone(),
                    Some(ResolvedAgentProgramOrigin::Unavailable { reason }) => reason.clone(),
                    None if a.managed_install.managed => {
                        copy::text("Vibex Managed", "Vibex 托管", "Vibex 託管").to_string()
                    }
                    None if a.source_kind == AgentSourceKind::Custom => {
                        copy::text("Custom ACP", "自定义 ACP", "自訂 ACP").to_string()
                    }
                    None => String::new(),
                };

                let installed_version = a.managed_install.installed_version.clone().or_else(|| {
                    match a.resolved_origin.as_ref() {
                        Some(ResolvedAgentProgramOrigin::UserCli { version, .. })
                        | Some(ResolvedAgentProgramOrigin::ManagedCopy { version, .. }) => {
                            version.clone()
                        }
                        Some(ResolvedAgentProgramOrigin::UserCliWithManagedAdapter {
                            cli_version,
                            adapter_version,
                            ..
                        }) => cli_version.clone().or_else(|| adapter_version.clone()),
                        _ => None,
                    }
                });

                AgentItemView {
                    id: a.id.as_str().to_string(),
                    label: a.label.clone(),
                    description: a.description.clone(),
                    added: a.added,
                    enabled: a.enabled,
                    installed: a.installed,
                    managed: a.managed_install.managed,
                    is_custom: a.source_kind == AgentSourceKind::Custom,
                    status_label: status_label.to_string(),
                    status_tone,
                    origin_summary,
                    installed_version,
                    available_version: a.managed_install.available_version.clone(),
                    has_update,
                    install_busy,
                    can_install_managed: a.managed_install.managed,
                    last_error: a.managed_install.last_error_message.clone(),
                    models: a.models.clone(),
                    modes: a.modes.clone(),
                }
            })
            .collect();

        projected.sort_by_key(|a| {
            cache
                .agents
                .iter()
                .find(|raw| raw.id.as_str() == a.id)
                .map_or(i64::MAX, |raw| raw.order_index)
        });
        drop(cache);
        self.actionable_update_count.set(updates);
        self.agents.set(projected);
    }

    fn project_gateway(&self) {
        let Some(gw) = self.cache.borrow().gateway.clone() else {
            self.gateway.set(GatewaySummaryView::default());
            return;
        };
        let (status_label, status_tone) = match gw.runtime.status {
            ModelGatewayStatus::Running => (
                copy::text("Running", "运行中", "執行中"),
                ManagementTone::Success,
            ),
            ModelGatewayStatus::Degraded => (
                copy::text("Degraded", "部分降级", "部分降級"),
                ManagementTone::Warning,
            ),
            ModelGatewayStatus::Starting => (
                copy::text("Starting", "启动中", "啟動中"),
                ManagementTone::Accent,
            ),
            ModelGatewayStatus::Disabled => (
                copy::text("Off", "已关闭", "已關閉"),
                ManagementTone::Neutral,
            ),
            ModelGatewayStatus::Unavailable => (
                copy::text("Unavailable", "不可用", "不可用"),
                ManagementTone::Danger,
            ),
        };
        self.gateway.set(GatewaySummaryView {
            available: true,
            enabled: gw.settings.policy.enabled,
            running: gw.runtime.status.is_listening(),
            status_label: status_label.to_string(),
            status_tone,
            port: gw.runtime.port,
            route_count: gw.runtime.route_count.unwrap_or(0),
            degraded_routes: gw.runtime.degraded_routes,
            ready_keys: gw.ready_key_count(),
            cooling_keys: gw.cooling_key_count(),
            invalid_keys: gw.invalid_key_count(),
            model_count: gw.models.len(),
            notice: gw.runtime.notice,
        });
    }

    fn project_providers_and_routes(&self) {
        let cache = self.cache.borrow();
        let provider_names: HashMap<String, String> = cache
            .providers
            .iter()
            .map(|p| (p.id.as_str().to_string(), p.display_name.clone()))
            .collect();

        let providers: Vec<ProviderItemView> = cache
            .providers
            .iter()
            .filter(|p| p.deleted_at_ms.is_none())
            .map(|p| {
                let enabled = p.status == ModelProviderProfileStatus::Enabled;
                let endpoints = p
                    .endpoints
                    .iter()
                    .map(|ep| ProviderEndpointView {
                        url: ep.url.clone(),
                        protocol: ep.wire_protocol_id.clone(),
                    })
                    .collect();
                let credentials = p
                    .credentials
                    .iter()
                    .map(|c| {
                        let (label, tone) = match c.status {
                            AgentCredentialStatus::Ready => {
                                (copy::text("Ready", "就绪", "就緒"), ManagementTone::Success)
                            }
                            AgentCredentialStatus::AgentManaged => (
                                copy::text("Managed", "托管", "託管"),
                                ManagementTone::Accent,
                            ),
                            AgentCredentialStatus::Referenced => (
                                copy::text("Referenced", "已引用", "已參照"),
                                ManagementTone::Accent,
                            ),
                            AgentCredentialStatus::Expired => (
                                copy::text("Expired", "已过期", "已過期"),
                                ManagementTone::Danger,
                            ),
                            AgentCredentialStatus::Missing => (
                                copy::text("Missing", "缺失", "缺失"),
                                ManagementTone::Warning,
                            ),
                            AgentCredentialStatus::Unsupported => (
                                copy::text("Unsupported", "不支持", "不支援"),
                                ManagementTone::Neutral,
                            ),
                        };
                        ProviderCredentialView {
                            display_name: c.display_name.clone(),
                            masked_hint: c.masked_hint.clone(),
                            status_label: label.to_string(),
                            status_tone: tone,
                        }
                    })
                    .collect();
                let models: Vec<String> = p
                    .configured_models
                    .iter()
                    .filter(|m| m.enabled)
                    .map(|m| m.display_name.clone().unwrap_or_else(|| m.id.clone()))
                    .collect();
                ProviderItemView {
                    id: p.id.as_str().to_string(),
                    display_name: p.display_name.clone(),
                    vendor_hint: p.vendor_hint.clone(),
                    enabled,
                    status_label: if enabled {
                        copy::text("Enabled", "已启用", "已啟用").to_string()
                    } else {
                        copy::text("Disabled", "已停用", "已停用").to_string()
                    },
                    status_tone: if enabled {
                        ManagementTone::Success
                    } else {
                        ManagementTone::Neutral
                    },
                    default_model_id: p.default_model_id.clone(),
                    model_count: p.configured_models.len(),
                    credential_count: p.credentials.len(),
                    endpoints,
                    credentials,
                    models,
                }
            })
            .collect();

        let routes: Vec<RouteGroupItemView> = cache
            .routes
            .iter()
            .map(|r| {
                let mut members = r.members.clone();
                members.sort_by_key(|m| m.order_index);
                let member_views = members
                    .into_iter()
                    .map(|m| {
                        let pid = m.model_provider_profile_id.as_str();
                        let provider_name = provider_names
                            .get(pid)
                            .cloned()
                            .unwrap_or_else(|| pid.to_string());
                        RouteGroupMemberView {
                            provider_name,
                            model_id: m.model_id,
                            enabled: m.enabled,
                            weight: m.weight,
                        }
                    })
                    .collect();
                RouteGroupItemView {
                    id: r.id.as_str().to_string(),
                    display_name: r.display_name.clone(),
                    description: r.description.clone(),
                    strategy_label: route_strategy_label(r.strategy).to_string(),
                    strategy_guidance: r.strategy.guidance().to_string(),
                    agent_model_id: r.agent_model_id.clone(),
                    members: member_views,
                }
            })
            .collect();

        drop(cache);
        self.providers.set(providers);
        self.routes.set(routes);
    }

    fn ensure_mcp_icons(&self) {
        let requests: Vec<(String, ResourceIconFetchKind)> = {
            let mut cache = self.cache.borrow_mut();
            let mut out = Vec::new();
            let servers = cache.mcp_servers.clone();
            for server in &servers {
                if server.deleted_at_ms.is_some() {
                    continue;
                }
                if let Some(entry_id) = mcp_market_entry_id(&server.tags)
                    && !cache.market_icons.contains_key(entry_id)
                    && cache.pending_icons.insert(entry_id.to_string())
                {
                    out.push((entry_id.to_string(), ResourceIconFetchKind::McpMarketEntry));
                }
                if let Some(url) = resource_market_icon_url(&server.tags)
                    && !cache.market_icons.contains_key(url)
                    && cache.pending_icons.insert(url.to_string())
                {
                    out.push((url.to_string(), ResourceIconFetchKind::MarketAssetUrl));
                }
            }
            out
        };
        if !requests.is_empty() {
            self.fetch_resource_icons(requests, true);
        }
    }

    fn ensure_skill_icons(&self) {
        let requests: Vec<(String, ResourceIconFetchKind)> = {
            let mut cache = self.cache.borrow_mut();
            let mut out = Vec::new();
            let skills = cache.skills.clone();
            for skill in &skills {
                if skill.deleted_at_ms.is_some() {
                    continue;
                }
                if let Some(url) = resource_market_icon_url(&skill.tags)
                    && !cache.market_icons.contains_key(url)
                    && cache.pending_icons.insert(url.to_string())
                {
                    out.push((url.to_string(), ResourceIconFetchKind::MarketAssetUrl));
                }
                if let Some(url) = skill
                    .source_uri
                    .as_deref()
                    .and_then(skill_market_icon_url_for_source_uri)
                    && !cache.market_icons.contains_key(&url)
                    && cache.pending_icons.insert(url.clone())
                {
                    out.push((url, ResourceIconFetchKind::MarketAssetUrl));
                }
            }
            out
        };
        if !requests.is_empty() {
            self.fetch_resource_icons(requests, false);
        }
    }

    fn fetch_resource_icons(&self, requests: Vec<(String, ResourceIconFetchKind)>, is_mcp: bool) {
        let ctrl = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            for chunk in requests.chunks(4) {
                let batch = chunk.to_vec();
                let backend = backend.clone();
                let fetched = crate::runtime::handle()
                    .spawn(async move {
                        let mut join_set = tokio::task::JoinSet::new();
                        for (key, kind) in batch {
                            let backend = backend.clone();
                            join_set.spawn(async move {
                                let res = match kind {
                                    ResourceIconFetchKind::McpMarketEntry => {
                                        backend.mcp_market_icon(key.clone()).await
                                    }
                                    ResourceIconFetchKind::MarketAssetUrl => {
                                        backend.market_asset(key.clone()).await
                                    }
                                };
                                let decoded = res.ok().and_then(|icon| {
                                    decode_resource_icon(icon.mime.as_deref(), &icon.bytes)
                                });
                                (key, decoded)
                            });
                        }
                        let mut results = Vec::new();
                        while let Some(res) = join_set.join_next().await {
                            if let Ok(pair) = res {
                                results.push(pair);
                            }
                        }
                        results
                    })
                    .await;
                if !ctrl.alive.get() {
                    return;
                }
                let Ok(results) = fetched else {
                    continue;
                };
                let mut any_icon = false;
                {
                    let mut cache = ctrl.cache.borrow_mut();
                    for (key, icon) in results {
                        cache.pending_icons.remove(&key);
                        if icon.is_some() {
                            any_icon = true;
                        }
                        cache.market_icons.insert(key, icon);
                    }
                }
                if any_icon {
                    if is_mcp {
                        ctrl.project_mcp();
                    } else {
                        ctrl.project_skills();
                    }
                }
            }
        });
    }

    fn project_mcp(&self) {
        let cache = self.cache.borrow();
        let added_agents = added_agent_targets(&cache.agents);
        let servers: Vec<McpServerItemView> = cache
            .mcp_servers
            .iter()
            .filter(|m| m.deleted_at_ms.is_none())
            .map(|m| {
                let enabled = m.status == McpServerStatus::Enabled;
                let matrix_map: BTreeMap<&str, bool> = m
                    .agent_matrix
                    .iter()
                    .map(|e| (e.agent_id.as_str(), e.enabled))
                    .collect();
                let mut agent_matrix: Vec<AgentMatrixRowView> = added_agents
                    .iter()
                    .map(|(aid, label)| AgentMatrixRowView {
                        agent_id: aid.clone(),
                        agent_label: label.clone(),
                        enabled: matrix_map.get(aid.as_str()).copied().unwrap_or(false),
                    })
                    .collect();
                sort_agent_matrix_enabled_first(&mut agent_matrix);
                let enabled_agent_count = agent_matrix.iter().filter(|r| r.enabled).count();
                let icon = mcp_market_entry_id(&m.tags)
                    .and_then(|entry_id| cache.market_icons.get(entry_id).and_then(Option::as_ref))
                    .or_else(|| {
                        resource_market_icon_url(&m.tags)
                            .and_then(|url| cache.market_icons.get(url).and_then(Option::as_ref))
                    });
                let endpoint_summary = match m.transport_kind {
                    McpServerTransportKind::Stdio => {
                        let cmd = m.command.as_deref().unwrap_or_default();
                        if m.args.is_empty() {
                            cmd.to_string()
                        } else {
                            format!("{cmd} {}", m.args.join(" "))
                        }
                    }
                    McpServerTransportKind::Http | McpServerTransportKind::Sse => {
                        m.url.clone().unwrap_or_default()
                    }
                };
                McpServerItemView {
                    id: m.id.as_str().to_string(),
                    display_name: m.display_name.clone(),
                    icon_uri: icon.and_then(|i| i.data_uri.clone()),
                    icon_svg: icon.and_then(|i| i.svg_markup.clone()),
                    transport_label: match m.transport_kind {
                        McpServerTransportKind::Stdio => "stdio",
                        McpServerTransportKind::Http => "HTTP",
                        McpServerTransportKind::Sse => "SSE",
                    }
                    .to_string(),
                    scope_label: mcp_scope_label(m.scope_kind).to_string(),
                    endpoint_summary,
                    description: m.description.clone(),
                    enabled,
                    enabled_agent_count,
                    agent_matrix,
                }
            })
            .collect();
        drop(cache);
        self.mcp_servers.set(servers);
    }

    fn project_skills(&self) {
        let cache = self.cache.borrow();
        let added_agents = added_agent_targets(&cache.agents);
        let skills: Vec<SkillItemView> = cache
            .skills
            .iter()
            .filter(|s| s.deleted_at_ms.is_none())
            .map(|s| {
                let enabled = s.status == SkillStatus::Enabled;
                let matrix_map: BTreeMap<&str, bool> = s
                    .agent_matrix
                    .iter()
                    .map(|e| (e.agent_id.as_str(), e.enabled))
                    .collect();
                let mut agent_matrix: Vec<AgentMatrixRowView> = added_agents
                    .iter()
                    .map(|(aid, label)| AgentMatrixRowView {
                        agent_id: aid.clone(),
                        agent_label: label.clone(),
                        enabled: matrix_map.get(aid.as_str()).copied().unwrap_or(false),
                    })
                    .collect();
                sort_agent_matrix_enabled_first(&mut agent_matrix);
                let enabled_agent_count = agent_matrix.iter().filter(|r| r.enabled).count();
                let icon = resource_market_icon_url(&s.tags)
                    .and_then(|url| cache.market_icons.get(url).and_then(Option::as_ref))
                    .or_else(|| {
                        s.source_uri
                            .as_deref()
                            .and_then(skill_market_icon_url_for_source_uri)
                            .and_then(|url| cache.market_icons.get(&url).and_then(Option::as_ref))
                    });
                let content_preview =
                    resolve_skill_markdown_content(s.body.as_deref(), s.content_preview.as_deref());
                SkillItemView {
                    id: s.id.as_str().to_string(),
                    display_name: s.display_name.clone(),
                    icon_uri: icon.and_then(|i| i.data_uri.clone()),
                    icon_svg: icon.and_then(|i| i.svg_markup.clone()),
                    source_label: skill_source_label(s.source_kind).to_string(),
                    scope_label: skill_scope_label(s.scope_kind).to_string(),
                    description: s.description.clone(),
                    content_preview,
                    enabled,
                    enabled_agent_count,
                    agent_matrix,
                }
            })
            .collect();
        drop(cache);
        self.skills.set(skills);
    }

    fn project_prompts(&self) {
        let cache = self.cache.borrow();
        let prompts: Vec<PromptItemView> = cache
            .prompts
            .iter()
            .filter(|p| p.deleted_at_ms.is_none() && p.status != PromptStatus::Archived)
            .map(|p| {
                let preview = p
                    .body
                    .lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .take(2)
                    .collect::<Vec<_>>()
                    .join(" ");
                PromptItemView {
                    id: p.id.as_str().to_string(),
                    display_name: p.display_name.clone(),
                    body: p.body.clone(),
                    preview: truncate_chars(&preview, 120),
                    enabled: p.status == PromptStatus::Enabled,
                    scope_label: prompt_scope_label(p.scope_kind).to_string(),
                }
            })
            .collect();
        drop(cache);
        self.prompts.set(prompts);
    }

    pub(crate) fn host(&self) -> ManagementHost {
        let c_open = self.clone();
        let c_close = self.clone();
        let c_tab = self.clone();
        let c_refresh = self.clone();
        let err_sig = self.error;
        let notice_sig = self.notice;

        let c_toggle_agent = self.clone();
        let c_refresh_agent = self.clone();
        let c_check_agent = self.clone();
        let c_install_agent = self.clone();

        let c_toggle_gw = self.clone();
        let c_toggle_prov = self.clone();
        let c_test_prov = self.clone();

        let c_toggle_mcp = self.clone();
        let c_toggle_mcp_agent = self.clone();
        let c_validate_mcp = self.clone();
        let c_delete_mcp = self.clone();

        let c_toggle_skill = self.clone();
        let c_toggle_skill_agent = self.clone();
        let c_validate_skill = self.clone();
        let c_delete_skill = self.clone();

        let c_save_prompt = self.clone();
        let c_toggle_prompt = self.clone();
        let c_delete_prompt = self.clone();

        ManagementHost {
            open: self.open,
            active_tab: self.active_tab,
            loading: self.loading,
            busy: self.busy,
            runtime_label: self.runtime_label,
            error: self.error,
            notice: self.notice,
            actionable_update_count: self.actionable_update_count,
            agents: self.agents,
            gateway: self.gateway,
            providers: self.providers,
            routes: self.routes,
            mcp_servers: self.mcp_servers,
            skills: self.skills,
            prompts: self.prompts,
            item_feedback: self.item_feedback,
            on_open: Rc::new(move || c_open.open_page()),
            on_close: Rc::new(move || c_close.close_page()),
            on_select_tab: Rc::new(move |tab| c_tab.select_tab(tab)),
            on_refresh: Rc::new(move || c_refresh.refresh_active_tab()),
            on_clear_error: Rc::new(move || err_sig.set(None)),
            on_clear_notice: Rc::new(move || notice_sig.set(None)),
            on_toggle_agent: Rc::new(move |id, en| c_toggle_agent.toggle_agent(id, en)),
            on_refresh_agent: Rc::new(move |id| c_refresh_agent.refresh_agent(id)),
            on_check_agent_update: Rc::new(move |id| c_check_agent.check_agent_update(id)),
            on_install_agent: Rc::new(move |id| c_install_agent.install_agent(id)),
            on_toggle_gateway: Rc::new(move |en| c_toggle_gw.toggle_gateway(en)),
            on_toggle_provider: Rc::new(move |id, en| c_toggle_prov.toggle_provider(id, en)),
            on_test_provider: Rc::new(move |id| c_test_prov.test_provider(id)),
            on_toggle_mcp: Rc::new(move |id, en| c_toggle_mcp.toggle_mcp(id, en)),
            on_toggle_mcp_agent: Rc::new(move |id, aid, en| {
                c_toggle_mcp_agent.toggle_mcp_agent(id, aid, en)
            }),
            on_validate_mcp: Rc::new(move |id| c_validate_mcp.validate_mcp(id)),
            on_delete_mcp: Rc::new(move |id| c_delete_mcp.delete_mcp(id)),
            on_toggle_skill: Rc::new(move |id, en| c_toggle_skill.toggle_skill(id, en)),
            on_toggle_skill_agent: Rc::new(move |id, aid, en| {
                c_toggle_skill_agent.toggle_skill_agent(id, aid, en)
            }),
            on_validate_skill: Rc::new(move |id| c_validate_skill.validate_skill(id)),
            on_delete_skill: Rc::new(move |id| c_delete_skill.delete_skill(id)),
            on_save_prompt: Rc::new(move |id, title, body, en| {
                c_save_prompt.save_prompt(id, title, body, en)
            }),
            on_toggle_prompt: Rc::new(move |id, en| c_toggle_prompt.toggle_prompt(id, en)),
            on_delete_prompt: Rc::new(move |id| c_delete_prompt.delete_prompt(id)),
        }
    }
}

fn added_agent_targets(agents: &[AgentSnapshotEntry]) -> Vec<(String, String)> {
    let mut rows: Vec<(i64, String, String)> = agents
        .iter()
        .filter(|a| a.deleted_at_ms.is_none() && a.added)
        .map(|a| (a.order_index, a.id.as_str().to_string(), a.label.clone()))
        .collect();
    rows.sort_by_key(|(ord, _, _)| *ord);
    rows.into_iter().map(|(_, id, label)| (id, label)).collect()
}

fn route_strategy_label(strategy: vibex_core::RouteStrategy) -> &'static str {
    use vibex_core::RouteStrategy;
    match strategy {
        RouteStrategy::Ordered => copy::text("In order", "按顺序", "按順序"),
        RouteStrategy::RoundRobin => copy::text("Rotate", "轮询", "輪詢"),
        RouteStrategy::LeastUsed => copy::text("Least used", "最少使用", "最少使用"),
        RouteStrategy::Smart => copy::text("Smart", "智能调度", "智慧排程"),
        RouteStrategy::LowestLatency => copy::text("Lowest latency", "最低延迟", "最低延遲"),
        RouteStrategy::Weighted => copy::text("Weighted", "按权重", "依權重"),
        RouteStrategy::Manual => copy::text("Manual", "手动指定", "手動指定"),
    }
}

fn mcp_scope_label(scope: McpServerScopeKind) -> &'static str {
    match scope {
        McpServerScopeKind::Global => copy::text("Global", "全局", "全域"),
        McpServerScopeKind::User => copy::text("User", "用户", "使用者"),
        McpServerScopeKind::Project => copy::text("Project", "项目", "專案"),
        McpServerScopeKind::Workspace => copy::text("Workspace", "工作区", "工作區"),
    }
}

fn skill_source_label(source: SkillSourceKind) -> &'static str {
    match source {
        SkillSourceKind::Manual => copy::text("Manual", "手动", "手動"),
        SkillSourceKind::GitRepo => copy::text("Git", "Git", "Git"),
        SkillSourceKind::LocalFolder => copy::text("Local", "本地目录", "本機目錄"),
        SkillSourceKind::Marketplace => copy::text("Market", "市场", "市集"),
    }
}

fn skill_scope_label(scope: SkillScopeKind) -> &'static str {
    match scope {
        SkillScopeKind::Global => copy::text("Global", "全局", "全域"),
        SkillScopeKind::User => copy::text("User", "用户", "使用者"),
        SkillScopeKind::Project => copy::text("Project", "项目", "專案"),
        SkillScopeKind::Workspace => copy::text("Workspace", "工作区", "工作區"),
    }
}

fn prompt_scope_label(scope: PromptScopeKind) -> &'static str {
    match scope {
        PromptScopeKind::Global => copy::text("Global", "全局", "全域"),
        PromptScopeKind::User => copy::text("User", "用户", "使用者"),
        PromptScopeKind::Project => copy::text("Project", "项目", "專案"),
        PromptScopeKind::Workspace => copy::text("Workspace", "工作区", "工作區"),
    }
}

fn sort_agent_matrix_enabled_first(rows: &mut [AgentMatrixRowView]) {
    rows.sort_by_key(|row| !row.enabled);
}

fn mcp_market_entry_id(tags: &[String]) -> Option<&str> {
    tags.iter()
        .find_map(|tag| tag.strip_prefix("market:"))
        .map(str::trim)
        .filter(|entry_id| !entry_id.is_empty())
}

fn resource_market_icon_url(tags: &[String]) -> Option<&str> {
    tags.iter()
        .find_map(|tag| tag.strip_prefix("market-icon:"))
        .map(str::trim)
        .filter(|url| !url.is_empty())
}

fn skill_market_icon_url_for_source_uri(source_uri: &str) -> Option<String> {
    let entry_id = source_uri.strip_prefix("market:")?;
    let owner = entry_id.split('/').next()?.trim();
    (!owner.is_empty()).then(|| format!("https://github.com/{owner}.png?size=96"))
}

fn decode_resource_icon(mime: Option<&str>, bytes: &[u8]) -> Option<CachedResourceIcon> {
    if bytes.is_empty() {
        return None;
    }
    let normalized_mime = mime
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(|m| m.split(';').next().unwrap_or(m).trim().to_ascii_lowercase());
    let looks_svg = normalized_mime
        .as_deref()
        .is_some_and(|m| m == "image/svg+xml" || m.ends_with("+xml"))
        || std::str::from_utf8(bytes).ok().is_some_and(|s| {
            let t = s.trim_start();
            t.starts_with("<svg") || (t.starts_with("<?xml") && t.contains("<svg"))
        });
    if looks_svg {
        let markup = std::str::from_utf8(bytes).ok()?.trim();
        if markup.is_empty() {
            return None;
        }
        return Some(CachedResourceIcon {
            data_uri: None,
            svg_markup: Some(markup.to_string()),
        });
    }
    let mime_str = normalized_mime
        .filter(|m| m.starts_with("image/"))
        .unwrap_or_else(|| sniff_raster_mime(bytes).to_string());
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    Some(CachedResourceIcon {
        data_uri: Some(format!("data:{mime_str};base64,{encoded}")),
        svg_markup: None,
    })
}

fn sniff_raster_mime(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        "image/png"
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        "image/jpeg"
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        "image/gif"
    } else if bytes.starts_with(&[0x00, 0x00, 0x01, 0x00]) {
        "image/x-icon"
    } else {
        "image/png"
    }
}

fn resolve_skill_markdown_content(
    body: Option<&str>,
    content_preview: Option<&str>,
) -> Option<String> {
    body.map(str::trim)
        .filter(|raw| !raw.is_empty())
        .or_else(|| content_preview.map(str::trim).filter(|raw| !raw.is_empty()))
        .map(ToOwned::to_owned)
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_matrix_sorts_enabled_agents_first_preserving_relative_order() {
        let mut rows = vec![
            AgentMatrixRowView {
                agent_id: "codex".into(),
                agent_label: "Codex".into(),
                enabled: false,
            },
            AgentMatrixRowView {
                agent_id: "claude".into(),
                agent_label: "Claude".into(),
                enabled: true,
            },
            AgentMatrixRowView {
                agent_id: "gemini".into(),
                agent_label: "Gemini".into(),
                enabled: false,
            },
            AgentMatrixRowView {
                agent_id: "opencode".into(),
                agent_label: "OpenCode".into(),
                enabled: true,
            },
        ];

        sort_agent_matrix_enabled_first(&mut rows);

        let ids: Vec<&str> = rows.iter().map(|r| r.agent_id.as_str()).collect();
        assert_eq!(ids, vec!["claude", "opencode", "codex", "gemini"]);
    }

    #[test]
    fn resource_icon_resolvers_and_decoder_handle_svg_and_raster() {
        let tags = vec![
            "market:github/mcp-server".to_string(),
            "market-icon:https://cdn.example/icon.png".to_string(),
        ];
        assert_eq!(mcp_market_entry_id(&tags), Some("github/mcp-server"));
        assert_eq!(
            resource_market_icon_url(&tags),
            Some("https://cdn.example/icon.png")
        );
        assert_eq!(
            skill_market_icon_url_for_source_uri("market:anthropics/skills/pdf").as_deref(),
            Some("https://github.com/anthropics.png?size=96")
        );

        let svg = decode_resource_icon(Some("image/svg+xml"), b"<svg><circle r=\"4\"/></svg>")
            .expect("svg icon");
        assert!(svg.svg_markup.is_some());
        assert!(svg.data_uri.is_none());

        let png = decode_resource_icon(None, &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0])
            .expect("png icon");
        assert!(
            png.data_uri
                .as_deref()
                .is_some_and(|u| u.starts_with("data:image/png;base64,"))
        );
        assert!(png.svg_markup.is_none());
    }

    #[test]
    fn skill_markdown_content_preserves_full_body_and_falls_back_when_blank() {
        let long_body = format!("# Full Skill\n\n{}", "- Step line\n".repeat(300));
        let resolved = resolve_skill_markdown_content(Some(&long_body), Some("short preview"))
            .expect("full skill body");
        assert_eq!(resolved, long_body.trim());
        assert!(resolved.chars().count() > 2_000);

        let fallback = resolve_skill_markdown_content(Some("   \n  "), Some("  ## Fallback  "))
            .expect("content preview fallback");
        assert_eq!(fallback, "## Fallback");

        assert_eq!(resolve_skill_markdown_content(Some("  "), Some("")), None);
    }
}
