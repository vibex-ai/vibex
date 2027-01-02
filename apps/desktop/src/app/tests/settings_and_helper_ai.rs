use super::*;

#[test]
fn developer_settings_gate_the_fps_monitor_overlay() {
    let source = crate::app::app_source();
    let developer_page =
        include_str!("../../../../../crates/vibex-settings-ui/src/sections_system.rs")
            .split_once("pub fn render_developer_section(")
            .and_then(|(_, tail)| tail.split_once("pub fn render_about_section("))
            .map(|(body, _)| body)
            .expect("NSH developer settings page should remain inspectable");
    assert!(developer_page.contains("dev.show_fps_monitor"));
    assert!(developer_page.contains("SettingsCommand::SetShowFpsMonitor("));

    let switch = source
        .split_once("    fn set_fps_monitor_enabled(")
        .and_then(|(_, tail)| tail.split_once("\n    fn start_fps_monitor_recording("))
        .map(|(body, _)| body)
        .expect("developer switch should remain inspectable");
    assert!(switch.contains("self.ui_state.developer.show_fps_monitor = enabled"));
    // Opening the monitor puts the HUD back in the middle of the window;
    // where a drag left it is not carried into the next open, let alone
    // into the stored state.
    assert!(switch.contains("self.fps_hud_offset = FpsHudOffset::default()"));
    assert!(!switch.contains("fps_monitor_placement"));
    assert!(switch.contains("self.fps_monitor = None"));
    assert!(switch.contains("self.fps_monitor_recorder = None"));
    assert!(
        switch.contains("self.start_fps_monitor_recording(window.window_handle().window_id(), cx)")
    );
    assert!(switch.contains("self.queue_ui_state()"));

    let recording = source
        .split_once("    fn start_fps_monitor_recording(")
        .and_then(|(_, tail)| tail.split_once("\n    fn adjust_right_panel_width("))
        .map(|(body, _)| body)
        .expect("performance recording should remain inspectable");
    assert!(recording.contains("performance_log::fps_monitor_log_path(&config.home_dir)"));
    assert!(recording.contains("performance_log::FpsMonitorRecorder::new(window_id, path)"));
    assert!(recording.contains(".timer(performance_log::SAMPLE_INTERVAL)"));
    assert!(recording.contains("performance_log::append_sample_line(&path, &line)"));
    assert!(recording.contains("this.persistence_note = Some(format!("));

    // A workbench that starts with the HUD on records from its first frame.
    let workbench_setup = source
        .split_once("    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {")
        .and_then(|(_, tail)| tail.split_once("\n    fn begin_runtime_start("))
        .map(|(body, _)| body)
        .expect("workbench setup should remain inspectable");
    assert!(workbench_setup.contains("if this.ui_state.developer.show_fps_monitor {"));
    assert!(
        workbench_setup
            .contains("this.start_fps_monitor_recording(window.window_handle().window_id(), cx);")
    );

    let nsh_lib = include_str!("../../../../../crates/vibex-settings-ui/src/lib.rs");
    assert!(nsh_lib.contains("SettingsSection::Developer"));

    let render = source
        .split_once("impl Render for VibexWorkbench")
        .and_then(|(_, tail)| tail.split_once("\n}\n\npub fn bind_foundation_keys"))
        .map(|(body, _)| body)
        .expect("workbench renderer should remain inspectable");
    assert!(render.contains("self.ui_state.developer.show_fps_monitor.then("));
    assert!(render.contains("FpsMonitor::new(window, cx)"));
    // The HUD is centred by a full-window layer and moved from that middle
    // by its drag offset, so nothing has to measure it.
    assert!(render.contains(".inset_0()"));
    assert!(render.contains(".items_center()"));
    assert!(render.contains(".justify_center()"));
    assert!(render.contains("fps_hud_offset_within_window("));
    assert!(render.contains(".left(px(offset.x))"));
    assert!(render.contains(".top(px(offset.y))"));
    assert!(render.contains(".child(monitor)"));
    assert!(!render.contains("monitor.cached"));
    assert!(render.contains(".on_drag(FpsHudDrag, move |_, _, window, cx|"));
    assert!(render.contains("this.drag_fps_hud(event.event.position, window.viewport_size(), cx)"));
    assert!(render.contains("this.finish_fps_hud_drag(cx)"));
    assert!(render.contains(".when_some(fps_hud, |this, hud| this.child(hud))"));

    // The switch is discoverable from settings search and owns its query.
    let english = locale::strings(locale::ResolvedLocale::En);
    assert!(
        settings_search_candidates_for_query("fps", english)
            .iter()
            .any(|candidate| candidate.section == SettingsSection::Developer)
    );
    assert_eq!(
        settings_section_for_query("fps"),
        Some(SettingsSection::Developer)
    );
}

/// The Helper AI page is localized through `locale.tr`, sits in the
/// workspace group, and is reachable from settings search.
#[test]
fn helper_ai_page_is_localized_and_discoverable() {
    let page = include_str!("../../../../../crates/vibex-settings-ui/src/sections_workspace.rs")
        .split_once("pub fn render_helper_ai_page(")
        .map(|(_, body)| body)
        .expect("the NSH Helper AI page should remain inspectable");
    assert!(page.contains(r#"locale.tr("Model source", "模型来源", "模型來源")"#));
    assert!(page.contains("TestHelperAi"));
    assert!(page.matches("locale.tr(").count() >= 15);
    assert_eq!(
        settings_section_label(SettingsSection::HelperAi),
        locale::text("Helper AI", "辅助 AI", "輔助 AI")
    );

    let bridge_src = include_str!("../../../../../crates/vibex-settings-ui/src/bridge.rs");
    let workspace = bridge_src
        .split_once(r#"("WORKSPACE", "工作区", "工作區")"#)
        .and_then(|(_, tail)| tail.split_once(r#"("TOOLS & CONTROL""#))
        .map(|(body, _)| body)
        .expect("the workspace group should remain inspectable");
    assert!(workspace.contains("SettingsSection::HelperAi"));

    let english = locale::strings(locale::ResolvedLocale::En);
    assert!(
        settings_search_candidates_for_query("helper", english)
            .iter()
            .any(|candidate| candidate.section == SettingsSection::HelperAi)
    );
    assert_eq!(
        settings_section_for_query("helper"),
        Some(SettingsSection::HelperAi)
    );
}

#[test]
fn helper_ai_test_request_follows_the_chosen_source() {
    let mut state = HelperAiUiState::default();
    assert!(
        helper_ai_test_request(&state).is_none(),
        "Off sends nothing"
    );

    state.source = HelperAiSource::Gateway;
    assert!(helper_ai_test_request(&state).is_none(), "no model yet");
    state.gateway_model = Some("group/r1/deepseek-chat".to_string());
    state.temperature_tenths = 5;
    state.timeout_secs = 45;
    let request = helper_ai_test_request(&state).expect("a gateway test");
    assert_eq!(
        request.target,
        vibex_core::HelperTarget::Gateway {
            model: "group/r1/deepseek-chat".to_string()
        }
    );
    assert_eq!(request.user, "Reply with OK");
    assert_eq!(request.temperature, Some(0.5));
    assert_eq!(request.timeout, std::time::Duration::from_secs(45));
    request.validate().expect("the test request is valid");

    let profile_id = vibex_core::ModelProviderProfileId::new();
    state.source = HelperAiSource::Provider;
    state.provider_profile_id = Some(profile_id.as_str().to_string());
    assert!(helper_ai_test_request(&state).is_none(), "no model yet");
    state.provider_model = Some("deepseek-chat".to_string());
    let request = helper_ai_test_request(&state).expect("a provider test");
    assert_eq!(
        request.target,
        vibex_core::HelperTarget::Provider {
            profile_id,
            model: "deepseek-chat".to_string()
        }
    );
}

#[test]
fn a_saved_provider_that_is_gone_is_reported_missing() {
    let profile = vibex_core::ModelProviderProfile {
        display_name: "DeepSeek".to_string(),
        status: vibex_core::ModelProviderProfileStatus::Enabled,
        ..vibex_core::ModelProviderProfile::default()
    };
    let disabled = vibex_core::ModelProviderProfile {
        display_name: "Off".to_string(),
        ..vibex_core::ModelProviderProfile::default()
    };
    let catalog = helper_ai_catalog(
        Ok(vibex_core::GatewaySnapshot::default()),
        Ok(vec![profile.clone(), disabled.clone()]),
        Ok(vibex_core::AgentListResponse { agents: Vec::new() }),
    );
    let mut state = HelperAiUiState {
        source: HelperAiSource::Provider,
        provider_profile_id: Some(profile.id.as_str().to_string()),
        ..HelperAiUiState::default()
    };
    assert!(!helper_ai_saved_provider_missing(&state, &catalog));

    // Disabled since it was chosen, or deleted outright.
    state.provider_profile_id = Some(disabled.id.as_str().to_string());
    assert!(helper_ai_saved_provider_missing(&state, &catalog));
    state.provider_profile_id = Some(
        vibex_core::ModelProviderProfileId::new()
            .as_str()
            .to_string(),
    );
    assert!(helper_ai_saved_provider_missing(&state, &catalog));

    // Nothing chosen yet, another source, or a list that never loaded: no warning.
    let mut unchosen = state.clone();
    unchosen.provider_profile_id = None;
    assert!(!helper_ai_saved_provider_missing(&unchosen, &catalog));
    let mut gateway = state.clone();
    gateway.source = HelperAiSource::Gateway;
    assert!(!helper_ai_saved_provider_missing(&gateway, &catalog));
    let failed = helper_ai_catalog(
        Ok(vibex_core::GatewaySnapshot::default()),
        Err(vibex_backend::BackendError::failed(
            "unavailable",
            "no runtime",
        )),
        Ok(vibex_core::AgentListResponse { agents: Vec::new() }),
    );
    assert!(!helper_ai_saved_provider_missing(&state, &failed));
    assert!(!helper_ai_saved_provider_missing(
        &state,
        &HelperAiCatalog::default()
    ));
}

/// A Test started for one configuration must not report on the next: a
/// settings change cancels it, so its late result never lands.
#[gpui::test]
fn changing_helper_ai_settings_cancels_a_running_test(cx: &mut TestAppContext) {
    struct HelperProbe {
        _workbench: Entity<VibexWorkbench>,
        settings: Entity<FoundationSettings>,
    }
    impl Render for HelperProbe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    cx.update(gpui_component::init);
    let (probe, cx) = cx.add_window_view(|window, cx| {
        let mut ui_state = DesktopUiStateV1::default();
        ui_state.appearance.locale = LocaleMode::En;
        let workbench =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        let settings = workbench.read(cx).settings_view.clone();
        HelperProbe {
            _workbench: workbench,
            settings,
        }
    });
    cx.run_until_parked();
    let settings = probe.read_with(cx, |probe, _| probe.settings.clone());

    // A Test in flight for the current settings, finishing on `release`.
    let (release, released) = futures_channel::oneshot::channel::<()>();
    settings.update(cx, |this, cx| {
        this.helper_ai_test = HelperAiTestState::Running;
        this.helper_ai_test_task = Some(cx.spawn(async move |entity, cx| {
            let _ = released.await;
            let _ = entity.update(cx, |this, cx| {
                this.helper_ai_test_task = None;
                this.helper_ai_test = HelperAiTestState::Passed("stale".to_string());
                cx.notify();
            });
        }));
    });
    cx.run_until_parked();

    settings.update(cx, |this, cx| {
        this.update_helper_ai(|state| state.source = HelperAiSource::Gateway, cx)
    });
    settings.read_with(cx, |this, _| {
        assert!(
            this.helper_ai_test_task.is_none(),
            "the old Test is cancelled"
        );
        assert_eq!(this.helper_ai_test, HelperAiTestState::Idle);
    });

    // The old request answering now changes nothing.
    let _ = release.send(());
    cx.run_until_parked();
    settings.read_with(cx, |this, _| {
        assert_eq!(this.helper_ai_test, HelperAiTestState::Idle);
    });
}

#[test]
fn helper_ai_catalog_keeps_each_half_when_the_other_fails() {
    let profile = vibex_core::ModelProviderProfile {
        display_name: "DeepSeek".to_string(),
        status: vibex_core::ModelProviderProfileStatus::Enabled,
        default_model_id: Some("deepseek-chat".to_string()),
        configured_models: vec![vibex_core::ModelProviderCatalogEntry {
            id: "deepseek-reasoner".to_string(),
            display_name: None,
            enabled: true,
            metadata: Vec::new(),
            capabilities: Default::default(),
        }],
        ..vibex_core::ModelProviderProfile::default()
    };
    let disabled = vibex_core::ModelProviderProfile {
        display_name: "Off".to_string(),
        ..vibex_core::ModelProviderProfile::default()
    };
    let catalog = helper_ai_catalog(
        Err(vibex_backend::BackendError::failed(
            "model_gateway_unavailable",
            "no gateway",
        )),
        Ok(vec![profile.clone(), disabled]),
        Ok(vibex_core::AgentListResponse { agents: Vec::new() }),
    );
    assert!(catalog.loaded);
    assert!(!catalog.gateway_running);
    assert!(catalog.gateway_models.is_empty());
    assert_eq!(
        catalog.providers.len(),
        1,
        "a disabled Provider is not offered"
    );
    assert_eq!(catalog.providers[0].id, profile.id.as_str());
    assert_eq!(
        catalog.providers[0].models,
        vec!["deepseek-chat".to_string(), "deepseek-reasoner".to_string()]
    );
    assert!(
        catalog
            .error
            .as_deref()
            .is_some_and(|error| error.contains("model_gateway_unavailable"))
    );
}

#[test]
fn helper_ai_catalog_filters_supported_user_backed_local_agents() {
    let make_agent = |id: &str,
                      label: &str,
                      installed: bool,
                      resolved_origin: Option<vibex_core::ResolvedAgentProgramOrigin>,
                      models: &[&str]|
     -> vibex_core::AgentSnapshotEntry {
        let mut entry: vibex_core::AgentSnapshotEntry = serde_json::from_value(serde_json::json!({
            "id": id,
            "label": label,
            "runtimeKind": "acp",
            "sourceKind": "builtin",
            "added": true,
            "enabled": true,
            "orderIndex": 0,
            "installed": installed,
            "configured": true,
            "installStatus": if installed { "installed" } else { "missing" },
            "managedInstall": {"managed": true, "status": "installed"},
            "configStatus": "configured",
            "runtimeStatus": "ready",
            "models": models,
            "modes": [],
            "capabilityHints": [],
            "env": {},
            "params": {},
            "diagnostics": [],
            "nativeConfigPaths": []
        }))
        .expect("agent fixture");
        entry.resolved_origin = resolved_origin;
        entry
    };

    let catalog = helper_ai_catalog(
        Ok(vibex_core::GatewaySnapshot::default()),
        Ok(Vec::new()),
        Ok(vibex_core::AgentListResponse {
            agents: vec![
                make_agent(
                    "claude",
                    "Claude Code",
                    true,
                    Some(
                        vibex_core::ResolvedAgentProgramOrigin::UserCliWithManagedAdapter {
                            cli_path: "/opt/homebrew/bin/claude".to_string(),
                            cli_version: None,
                            cli_install_method: vibex_core::CliInstallMethod::Homebrew,
                            adapter_path: "/vibex/adapters/claude".to_string(),
                            adapter_version: None,
                        },
                    ),
                    &["claude-sonnet-4-6", "claude-sonnet-4-6", ""],
                ),
                make_agent(
                    "codex",
                    "Codex",
                    true,
                    Some(vibex_core::ResolvedAgentProgramOrigin::ManagedCopy {
                        binary_path: "/vibex/managed/codex".to_string(),
                        version: None,
                    }),
                    &["gpt-5.4"],
                ),
                make_agent(
                    "gemini",
                    "Gemini CLI",
                    true,
                    Some(vibex_core::ResolvedAgentProgramOrigin::UserCli {
                        binary_path: "/usr/local/bin/gemini".to_string(),
                        version: None,
                        install_method: vibex_core::CliInstallMethod::NpmGlobal,
                    }),
                    &[],
                ),
                make_agent(
                    "cursor",
                    "Cursor",
                    true,
                    Some(vibex_core::ResolvedAgentProgramOrigin::UserCli {
                        binary_path: "/usr/local/bin/cursor".to_string(),
                        version: None,
                        install_method: vibex_core::CliInstallMethod::Unknown,
                    }),
                    &[],
                ),
                make_agent("opencode", "OpenCode", false, None, &[]),
            ],
        }),
    );

    assert!(catalog.agents_loaded);
    assert_eq!(catalog.agents.len(), 2);
    assert_eq!(catalog.agents[0].id, "claude");
    assert_eq!(catalog.agents[0].label, "Claude Code");
    assert_eq!(
        catalog.agents[0].models,
        vec!["claude-sonnet-4-6".to_string()]
    );
    assert_eq!(catalog.agents[1].id, "gemini");
    assert_eq!(catalog.agents[1].label, "Gemini CLI");
    assert!(catalog.agents[1].models.is_empty());
}

/// The IM channel surface is a beta, so its navigation entry, its search
/// rows and its palette row only exist once the Developer page's switch is
/// on. Temporary: the gate comes out when the feature ships.
#[test]
fn developer_page_gates_the_im_channels_beta_entry() {
    let source = crate::app::app_source();
    let developer_page =
        include_str!("../../../../../crates/vibex-settings-ui/src/sections_system.rs")
            .split_once("pub fn render_developer_section(")
            .and_then(|(_, tail)| tail.split_once("pub fn render_about_section("))
            .map(|(body, _)| body)
            .expect("NSH developer settings page should remain inspectable");
    assert!(developer_page.contains("dev.im_channels_beta"));
    assert!(developer_page.contains("SettingsCommand::SetImChannelsBeta("));

    let switch = source
        .split_once("    fn set_im_channels_beta(")
        .and_then(|(_, tail)| tail.split_once("\n    fn set_queue_send_mode("))
        .map(|(body, _)| body)
        .expect("the beta switch should remain inspectable");
    assert!(switch.contains("this.ui_state.developer.im_channels_beta = enabled"));
    assert!(switch.contains("this.queue_ui_state()"));

    // The navigation and search drop the entry rather than disabling it.
    let nsh_lib = include_str!("../../../../../crates/vibex-settings-ui/src/lib.rs");
    assert!(nsh_lib.contains("snap.developer.im_channels_beta"));
    let search_src = include_str!("../../../../../crates/vibex-settings-ui/src/search.rs");
    assert!(search_src.contains("im_channels_visible"));

    let gate = source
        .split_once("fn settings_candidates_without_disabled_betas(")
        .and_then(|(_, tail)| tail.split_once("\n}\n"))
        .map(|(body, _)| body)
        .expect("the beta candidate gate should remain inspectable");
    assert!(gate.contains("candidate.section != SettingsSection::Channels"));

    // A page left open when the switch went off falls back to General.
    let snapshot_builder = source
        .split_once("    fn build_settings_snapshot(")
        .and_then(|(_, tail)| tail.split_once("\n    fn ensure_nsh_host("))
        .map(|(body, _)| body)
        .expect("build_settings_snapshot should remain inspectable");
    assert!(snapshot_builder.contains("self.active_section == SettingsSection::Channels"));
    assert!(snapshot_builder.contains("SettingsSection::General"));
}

/// Vibex Bot graduated from Developer -> Experimental features: it is
/// enabled by default and governed by the Settings -> Bot workspace toggle.
#[test]
fn vibex_bot_is_graduated_from_developer_beta_and_enabled_by_default() {
    let source = crate::app::app_source();
    let developer_page =
        include_str!("../../../../../crates/vibex-settings-ui/src/sections_system.rs")
            .split_once("pub fn render_developer_section(")
            .and_then(|(_, tail)| tail.split_once("pub fn render_about_section("))
            .map(|(body, _)| body)
            .expect("NSH developer settings page should remain inspectable");
    assert!(!developer_page.contains("Vibex Bot (Beta)"));
    assert!(!developer_page.contains("SetVibexBotBeta"));
    assert!(DesktopUiStateV1::default().bot_sidebar.enabled);

    let sidebar = source
        .split_once("    fn render_agent_sidebar(")
        .and_then(|(_, tail)| {
            tail.split_once("\n        self.sidebar_visible_session_ids.clear();")
        })
        .map(|(body, _)| body)
        .expect("agent sidebar should remain inspectable");
    assert!(sidebar.contains("let bot_tabs_visible = self.ui_state.bot_sidebar.enabled;"));
    assert!(sidebar.contains("(has_instance_tabs || bot_tabs_visible).then(||"));
    assert!(sidebar.contains(".when(bot_tabs_visible, |this|"));
    assert!(sidebar.contains("self.render_sidebar_mode_tabs(cx)"));
    assert!(sidebar.contains(".children(mode_tabs)"));

    let shell = source
        .split_once("    fn render_shell(")
        .and_then(|(_, tail)| tail.split_once("\n        let management_open ="))
        .map(|(body, _)| body)
        .expect("workbench shell should remain inspectable");
    assert!(shell.contains("let bot_enabled = self.ui_state.bot_sidebar.enabled;"));
    assert!(shell.contains("if !bot_enabled && self.bot_shell.bot_mode"));
    assert!(shell.contains("self.exit_bot_mode(cx)"));

    let bot_wiring = include_str!("../../bot_wiring.rs");
    for fn_sig in [
        "    pub(super) fn select_bot_by_id(",
        "    pub(super) fn enter_bot_mode(",
    ] {
        let body = bot_wiring
            .split_once(fn_sig)
            .and_then(|(_, tail)| tail.split_once("\n    }"))
            .map(|(body, _)| body)
            .expect("bot wiring entry should remain inspectable");
        assert!(
            body.contains("if !self.ui_state.bot_sidebar.enabled"),
            "{fn_sig} should guard against entering Bot mode while Bot workspace is disabled"
        );
    }

    let bot_nsh_host = include_str!("../../bot_nsh_host.rs");
    let open_create = bot_nsh_host
        .split_once("    pub(super) fn open_create_bot_home(")
        .and_then(|(_, tail)| tail.split_once("\n    }"))
        .map(|(body, _)| body)
        .expect("open_create_bot_home should remain inspectable");
    assert!(open_create.contains("if !self.ui_state.bot_sidebar.enabled"));
}

/// Repo Hub graduated from Developer -> Experimental features: it is
/// enabled by default across desktop and mobile, while individual sidebar,
/// composer, and git panel entries remain configurable under Settings -> Repo Hub.
#[test]
fn repo_hub_is_graduated_from_developer_beta_and_enabled_by_default() {
    let source = crate::app::app_source();
    let developer_page =
        include_str!("../../../../../crates/vibex-settings-ui/src/sections_system.rs")
            .split_once("pub fn render_developer_section(")
            .and_then(|(_, tail)| tail.split_once("pub fn render_about_section("))
            .map(|(body, _)| body)
            .expect("NSH developer settings page should remain inspectable");
    assert!(!developer_page.contains("Repo Hub (Beta)"));
    assert!(!developer_page.contains("SetRepoHubBeta"));

    let defaults = DesktopUiStateV1::default();
    assert!(!defaults.sidebar.repo_hub_sidebar_disabled);
    assert!(
        !defaults
            .sidebar
            .is_top_nav_item_hidden(SidebarTopNavItem::RepoHub)
    );
    assert!(defaults.workbench.repo_hub_composer_references);
    assert!(defaults.workbench.repo_hub_git_branch_card);

    let sidebar = source
        .split_once("    fn render_agent_sidebar(")
        .and_then(|(_, tail)| {
            tail.split_once("\n        self.sidebar_visible_session_ids.clear();")
        })
        .map(|(body, _)| body)
        .expect("agent sidebar should remain inspectable");
    assert!(sidebar.contains(".is_top_nav_item_hidden(SidebarTopNavItem::RepoHub)"));
    assert!(sidebar.contains("visible_sidebar_top_nav_items"));

    let code_workbench = include_str!("../../code_workbench.rs");
    assert!(code_workbench.contains("pub(crate) fn set_repo_hub_enabled("));
    assert!(code_workbench.contains("if !self.repo_hub_enabled"));
}

#[gpui::test]
fn workflows_beta_defaults_off_and_gates_sidebar_and_routing(cx: &mut TestAppContext) {
    struct WorkflowsProbe {
        workbench: Entity<VibexWorkbench>,
        settings: Entity<FoundationSettings>,
    }

    impl Render for WorkflowsProbe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    assert!(!DesktopUiStateV1::default().developer.workflows_beta);

    cx.update(gpui_component::init);
    let (probe, cx) = cx.add_window_view(|window, cx| {
        let mut ui_state = DesktopUiStateV1::default();
        ui_state.appearance.locale = LocaleMode::En;
        // Even if a stored state file had active_tab == "workflows", startup
        // falls back to "agent" while Developer -> Experimental features ->
        // Workflows is off.
        ui_state.workbench.active_tab = "workflows".to_string();
        let workbench =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        let settings = workbench.read(cx).settings_view.clone();
        WorkflowsProbe {
            workbench,
            settings,
        }
    });
    cx.run_until_parked();
    let (workbench, settings) =
        probe.read_with(cx, |p, _| (p.workbench.clone(), p.settings.clone()));

    workbench.update(cx, |wb, cx| {
        assert!(!wb.ui_state.developer.workflows_beta);
        assert_eq!(wb.ui_state.workbench.active_tab, "agent");
        assert!(
            !wb.visible_sidebar_top_nav_items()
                .contains(&SidebarTopNavItem::Workflows),
            "Workflows nav item must stay hidden while experimental toggle is off"
        );
        wb.open_workflows(cx);
        assert_eq!(
            wb.ui_state.workbench.active_tab, "agent",
            "open_workflows must be a no-op while experimental toggle is off"
        );
    });

    // Turning the experimental toggle on exposes the sidebar entry and allows
    // opening the Workflows surface.
    settings.update(cx, |settings, cx| {
        settings.set_workflows_beta(true, cx);
    });
    cx.run_until_parked();

    workbench.update(cx, |wb, cx| {
        assert!(wb.ui_state.developer.workflows_beta);
        assert!(
            wb.visible_sidebar_top_nav_items()
                .contains(&SidebarTopNavItem::Workflows),
            "Workflows nav item must appear once experimental toggle is on"
        );
        wb.open_workflows(cx);
        assert_eq!(wb.ui_state.workbench.active_tab, "workflows");
    });

    // Turning the experimental toggle back off exits the Workflows view and
    // hides the sidebar entry again.
    settings.update(cx, |settings, cx| {
        settings.set_workflows_beta(false, cx);
    });
    cx.run_until_parked();

    workbench.update(cx, |wb, _| {
        assert!(!wb.ui_state.developer.workflows_beta);
        assert_eq!(wb.ui_state.workbench.active_tab, "agent");
        assert!(
            !wb.visible_sidebar_top_nav_items()
                .contains(&SidebarTopNavItem::Workflows)
        );
    });
}

#[test]
fn dragging_the_fps_hud_moves_it_from_the_middle_and_stops_at_the_window_edge() {
    let viewport = size(px(1200.0), px(800.0));
    // Every open starts here: zero offset is the middle of the window.
    let start = FpsHudOffset::default();
    let press = point(px(600.0), px(400.0));

    // The HUD moves by the delta the pointer moved, so it keeps the point
    // it was grabbed by under the cursor.
    assert_eq!(
        dragged_fps_hud_offset(start, press, point(px(500.0), px(440.0)), viewport),
        FpsHudOffset { x: -100.0, y: 40.0 }
    );

    // Past an edge it parks against it with the HUD's own centre still
    // inside the window, where it can always be grabbed again.
    let clamped = dragged_fps_hud_offset(start, press, point(px(4000.0), px(4000.0)), viewport);
    assert_eq!(clamped, FpsHudOffset { x: 600.0, y: 400.0 });

    // Upwards the travel ends at the title bar, so a dragged HUD cannot
    // come to rest over the window controls.
    let clamped = dragged_fps_hud_offset(start, press, point(px(-4000.0), px(-4000.0)), viewport);
    assert_eq!(clamped.x, -600.0);
    assert_eq!(clamped.y, TITLE_BAR_HEIGHT - 400.0);

    // A window shrunk after the HUD was dragged aside pulls it back to a
    // place it can be grabbed from instead of leaving it off-screen.
    let parked = FpsHudOffset { x: 550.0, y: 380.0 };
    assert_eq!(
        fps_hud_offset_within_window(parked, size(px(600.0), px(400.0))),
        FpsHudOffset { x: 300.0, y: 200.0 }
    );
    // Growing the window again returns it to where it was left.
    assert_eq!(fps_hud_offset_within_window(parked, viewport), parked);
}

#[gpui::test]
fn dragging_the_fps_hud_moves_it_without_toggling_the_monitor(cx: &mut TestAppContext) {
    let toggles = Rc::new(Cell::new(0));
    let moves = Rc::new(Cell::new(0));
    let (probe, cx) = cx.add_window_view(|_, _| FpsHudDragProbe {
        offset: FpsHudOffset::default(),
        drag: None,
        toggles: toggles.clone(),
        moves: moves.clone(),
    });
    let viewport = cx.update(|window, _| window.viewport_size());
    let middle = point(viewport.width / 2.0, viewport.height / 2.0);

    // A plain click reaches the monitor, which is what collapses the HUD —
    // and it reaches it in the middle of the window, which is where the
    // layer has to have put a HUD that has not been dragged.
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.simulate_click(middle, Modifiers::none());
    assert_eq!(toggles.get(), 1);
    assert_eq!(moves.get(), 0);

    // A drag moves the HUD by the pointer delta and must not also reach the
    // monitor's click handler, or every drag would collapse it. The first
    // move arms the drag, so it is the second one that moves anything.
    let armed = point(middle.x, middle.y + px(20.0));
    let drop = point(middle.x - px(40.0), middle.y + px(40.0));
    cx.simulate_mouse_down(middle, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(armed, MouseButton::Left, Modifiers::none());
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.simulate_mouse_move(drop, MouseButton::Left, Modifiers::none());
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.simulate_mouse_up(drop, MouseButton::Left, Modifiers::none());
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });

    assert_eq!(moves.get(), 1);
    assert!(
        cx.update(|_, cx| probe.read(cx).drag.is_none()),
        "the mouse up has to finish the drag"
    );
    assert_eq!(
        cx.update(|_, cx| probe.read(cx).offset),
        FpsHudOffset { x: -40.0, y: 20.0 }
    );
    assert_eq!(toggles.get(), 1, "a drag must not also toggle the monitor");

    // Clicking the HUD where it landed still reaches the monitor, so the
    // suppression above is about the drag gesture and not about a broken
    // hitbox after the HUD moves.
    cx.simulate_click(drop, Modifiers::none());
    assert_eq!(toggles.get(), 2);
}

#[gpui::test]
fn actual_fps_hud_can_be_dragged(cx: &mut TestAppContext) {
    let moves = Rc::new(Cell::new(0));
    let (probe, cx) = cx.add_window_view(|_, _| ActualFpsHudDragProbe {
        offset: FpsHudOffset::default(),
        drag: None,
        monitor: None,
        moves: moves.clone(),
    });
    let viewport = cx.update(|window, _| window.viewport_size());
    let middle = point(viewport.width / 2.0, viewport.height / 2.0);

    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.simulate_mouse_down(middle, MouseButton::Left, Modifiers::none());
    let armed = point(middle.x, middle.y + px(20.0));
    cx.simulate_mouse_move(armed, MouseButton::Left, Modifiers::none());
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    let drop = point(middle.x - px(40.0), middle.y + px(40.0));
    cx.simulate_mouse_move(drop, MouseButton::Left, Modifiers::none());
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.simulate_mouse_up(drop, MouseButton::Left, Modifiers::none());

    assert!(moves.get() > 0, "the real FPS monitor must start its drag");
    // A drag is recognised on the first move past the threshold, not on
    // mouse-down, so the recorded start cursor is `armed`. The offset is
    // the pointer delta since then: `armed -> drop` is -40 across and +20
    // down, which is exactly how far the pointer was moved.
    assert_eq!(
        cx.update(|_, cx| probe.read(cx).offset),
        FpsHudOffset { x: -40.0, y: 20.0 }
    );
}

#[test]
fn general_settings_offer_the_close_behavior_as_two_named_outcomes() {
    let source = crate::app::app_source();
    let general = include_str!("../../../../../crates/vibex-settings-ui/src/sections_general.rs")
        .split_once("pub fn render_general_page(")
        .and_then(|(_, tail)| tail.split_once("pub fn render_appearance_page("))
        .map(|(body, _)| body)
        .expect("NSH general settings should remain inspectable");

    // Closing the window is a choice between two named outcomes, not a
    // switch whose polarity the reader has to infer; the old boolean
    // control is gone.
    assert!(general.contains("CloseBehavior::RunInBackground"));
    assert!(general.contains("CloseBehavior::Quit"));
    assert!(general.contains("SettingsCommand::SetCloseBehavior("));
    assert!(!general.contains("close-to-tray"));

    let prod = source
        .split_once("#[cfg(test)]\nmod tests")
        .map(|(head, _)| head)
        .unwrap_or(source);
    let setter = prod
        .rsplit_once("    fn set_close_behavior(")
        .and_then(|(_, tail)| tail.split_once("\n    fn set_network_proxy_mode("))
        .map(|(body, _)| body)
        .expect("the close behaviour setter should remain inspectable");
    assert!(setter.contains(".workbench"));
    assert!(setter.contains("set_close_behavior(behavior, cx)"));

    // The choice is discoverable from settings search and the palette.
    let english = locale::strings(locale::ResolvedLocale::En);
    assert!(
        settings_search_candidates_for_query("tray", english)
            .iter()
            .any(|candidate| {
                candidate.section == SettingsSection::General
                    && candidate.title == "When closing the window"
            })
    );
    assert_eq!(
        settings_section_for_query("background"),
        None,
        "the background image keeps that query on the appearance page"
    );
    assert_eq!(
        settings_section_for_query("托盘"),
        Some(SettingsSection::General)
    );
}

#[test]
fn network_proxy_settings_offer_system_direct_and_custom_modes() {
    let source = crate::app::app_source();
    let general = include_str!("../../../../../crates/vibex-settings-ui/src/sections_general.rs")
        .split_once("pub fn render_general_page(")
        .and_then(|(_, tail)| tail.split_once("pub fn render_appearance_page("))
        .map(|(body, _)| body)
        .expect("NSH general settings should remain inspectable");

    // The mode picker replaces the old on/off switch, and every mode is
    // reachable from it.
    assert!(general.contains("NetworkProxyMode::System"));
    assert!(general.contains("NetworkProxyMode::Direct"));
    assert!(general.contains("NetworkProxyMode::Custom"));
    assert!(general.contains("SettingsCommand::SetNetworkProxyMode("));
    assert!(!general.contains("network-proxy-enabled"));

    // The address, bypass list, and test belong to Custom only.
    assert!(
        general.contains("network_proxy.mode == NetworkProxyMode::Custom")
            && general.contains("if !proxy_is_custom.get() {")
    );
    assert!(general.contains("SettingsCommand::TestNetworkProxy"));

    let test = source
        .split_once("    fn test_network_proxy(&mut self, cx: &mut Context<Self>) {")
        .and_then(|(_, tail)| tail.split_once("\n    fn set_reduced_motion("))
        .map(|(body, _)| body)
        .expect("the connection test should remain inspectable");
    // A test must probe the typed draft without applying it, and must not
    // start a second run while one is in flight.
    assert!(test.contains("self.proxy_test_task.is_some()"));
    assert!(test.contains("test_connection(&draft)"));
    assert!(!test.contains("configure("));
    // The probe awaits the async HTTP client, which needs the Tokio
    // reactor. A GPUI background task has none and panics with "there is
    // no reactor running", so the probe must stay on the Tokio runtime.
    assert!(test.contains("gpui_tokio::Tokio::spawn(cx"));
    assert!(!test.contains("background_spawn"));
}

#[test]
fn settings_page_keeps_undo_for_changes_from_this_open() {
    let source = crate::app::app_source();
    let nsh_root = include_str!("../../../../../crates/vibex-settings-ui/src/lib.rs");
    assert!(source.contains("can_undo: self.has_changes(cx)"));
    let undo_pos = nsh_root
        .find("SettingsCommand::UndoChanges")
        .expect("the undo action should live in the fixed header");
    let close_pos = nsh_root
        .find("SettingsCommand::CloseDialog")
        .expect("the close action should live in the fixed header");
    assert!(undo_pos < close_pos);

    let finish_settings_close = source
        .split_once("    fn finish_settings_close(")
        .and_then(|(_, tail)| tail.split_once("\n    fn toggle_settings("))
        .map(|(body, _)| body)
        .expect("settings close flow should remain inspectable");
    let open_settings = source
        .split_once("    fn open_settings(")
        .and_then(|(_, tail)| tail.split_once("\n    fn strings("))
        .map(|(body, _)| body)
        .expect("settings open flow should remain inspectable");
    assert!(open_settings.contains("settings_snapshot = Some(self.ui_state.clone())"));
    assert!(open_settings.contains("this.finish_settings_close(cx)"));
    assert!(finish_settings_close.contains("self.settings_snapshot = None"));
}

#[test]
fn session_settings_own_session_layout_and_card_display_controls() {
    let source = crate::app::app_source();
    let nsh_lib = include_str!("../../../../../crates/vibex-settings-ui/src/lib.rs");
    assert!(nsh_lib.contains("SettingsSection::Session"));

    let appearance =
        include_str!("../../../../../crates/vibex-settings-ui/src/sections_general.rs")
            .split_once("pub fn render_appearance_page(")
            .and_then(|(_, tail)| tail.split_once("pub fn render_workbench_page("))
            .map(|(body, _)| body)
            .expect("NSH appearance settings should remain inspectable");
    assert!(!appearance.contains("turn_preview_rail"));
    assert!(!appearance.contains("content_width"));

    let layout_ui = include_str!("../../../../../crates/vibex-settings-ui/src/sections_layout.rs");
    assert!(layout_ui.contains("sess.turn_preview_rail"));
    assert!(layout_ui.contains("sess.content_width"));

    let session = include_str!("../../../../../crates/vibex-settings-ui/src/sections_workspace.rs")
        .split_once("pub fn render_session_page(")
        .and_then(|(_, tail)| tail.split_once("fn render_archived_session_row("))
        .map(|(body, _)| body)
        .expect("NSH session settings should remain inspectable");
    assert!(!session.contains("sess.turn_preview_rail"));
    assert!(session.contains("sess.show_agent_generation_status"));
    assert!(!session.contains("sess.content_width"));
    assert!(session.contains("sess.enhanced_command_execution_display"));
    assert!(session.contains("sess.enhanced_file_operation_display"));
    assert!(session.contains("sess.auto_collapse_tool_calls"));
    assert!(session.contains("behavior.notify_agent_completed"));
    assert!(session.contains("behavior.notify_agent_needs_input"));
    assert!(session.contains("behavior.notify_agent_failed"));

    let general = include_str!("../../../../../crates/vibex-settings-ui/src/sections_general.rs")
        .split_once("pub fn render_general_page(")
        .and_then(|(_, tail)| tail.split_once("pub fn render_appearance_page("))
        .map(|(body, _)| body)
        .expect("NSH general settings should remain inspectable");
    assert!(!general.contains("notify_agent_completed"));
    assert!(!general.contains("notify_agent_needs_input"));
    assert!(!general.contains("notify_agent_failed"));

    let generation_status = source
        .split_once("    fn render_agent_generation_status(")
        .and_then(|(_, tail)| tail.split_once("\n    fn selected_runtime_selection("))
        .map(|(body, _)| body)
        .expect("agent generation status renderer should remain inspectable");
    assert!(generation_status.contains("show_agent_generation_status"));
    assert!(generation_status.contains("self.agent_generation_stats = None"));
    assert!(generation_status.contains("if !session_running"));
    assert!(generation_status.contains("agent_token_usage_metrics"));
    assert!(!generation_status.contains("agent_idle_token_usage_items"));
    assert!(generation_status.contains("Icon::new(IconName::ArrowUp)"));
    assert!(generation_status.contains("Icon::new(IconName::ArrowDown)"));
    assert!(generation_status.contains("format_compact_tokens"));
    assert!(generation_status.contains("cache_hit_fraction"));
}

#[test]
fn about_checks_for_updates_when_the_section_opens() {
    let source = crate::app::app_source();
    let activation = source
        .split_once("    fn activate_settings_section(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Starts the storage-usage probe"))
        .map(|(body, _)| body)
        .expect("section activation should remain inspectable");
    assert!(activation.contains("SettingsSection::About"));
    assert!(activation.contains("request_about_update_check"));

    let check = source
        .split_once("    fn run_about_update_check(")
        .and_then(|(_, tail)| tail.split_once("\n    fn request_local_clients_refresh("))
        .map(|(body, _)| body)
        .expect("about update check should remain inspectable");
    assert!(check.contains("reconcile_external_upgrade"));
    assert!(check.contains("ABOUT_CHECK_THROTTLE_MS"));
    assert!(check.contains("UpdateState::Idle | UpdateState::Error"));
    assert!(check.contains("app_update_verification_key_unavailable"));
    assert!(check.contains("last_successful_check_ms"));
    assert!(check.contains("request_update_check"));

    let panel_open = source
        .split_once("    fn set_update_panel_open(")
        .and_then(|(_, tail)| tail.split_once("\n    fn request_update_check("))
        .map(|(body, _)| body)
        .expect("update panel open handler should remain inspectable");
    assert!(panel_open.contains("reconcile_external_upgrade"));

    let open_update_settings = source
        .split_once("    fn open_update_settings(")
        .and_then(|(_, tail)| tail.split_once("\n    /// The title-bar update entry"))
        .map(|(body, _)| body)
        .expect("update settings entry should remain inspectable");
    assert!(open_update_settings.contains("activate_settings_section(SettingsSection::About"));
    assert!(open_update_settings.contains("scroll_to_target"));
}

/// The columns the sidebar leaves fill the window, terminal panel and all.
///
/// `h_flex` centers a child that does not stretch, so the wrapper column
/// that hosts the workbench and the Composer's terminal panel has to say
/// `self_stretch`. Without it the wrapper shrink-wrapped to the center
/// column's content height and floated mid-window: every page body and the
/// timeline hid behind a zero-height column while the Composer and the
/// right rail painted from the collapsed box's own bottom edge.
#[gpui::test]
fn the_workbench_columns_fill_the_window_height(cx: &mut TestAppContext) {
    struct ColumnsProbe {
        workbench: Entity<VibexWorkbench>,
    }

    impl Render for ColumnsProbe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.workbench.clone()
        }
    }

    cx.update(gpui_component::init);
    let window = cx.open_window(gpui::size(px(1_600.0), px(1_000.0)), |window, cx| {
        let mut ui_state = DesktopUiStateV1::default();
        ui_state.appearance.locale = LocaleMode::En;
        let workbench =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        ColumnsProbe { workbench }
    });
    cx.run_until_parked();
    let probe = window.root(cx).expect("probe root");
    let workbench = probe.read_with(cx, |probe, _| probe.workbench.clone());
    // The runtime never comes up in a test, and opaque full-screen covers
    // (startup loading, first-launch onboarding, or the failure page) skip
    // mounting the shell underneath; the columns are only measurable on the
    // live shell.
    workbench.update(cx, |workbench, cx| {
        workbench.runtime_status = RuntimeStatus::Ready;
        workbench.startup_loading = false;
        workbench.onboarding.open = false;
        cx.notify();
    });
    cx.run_until_parked();
    use std::ops::Deref as _;
    let mut cx = VisualTestContext::from_window(*window.deref(), cx);
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    let columns = cx
        .debug_bounds("foundation-workbench-columns")
        .expect("the columns should be laid out");
    assert_eq!(columns.size.height, px(1_000.0));
    assert_eq!(columns.origin.y, px(0.0));
}

/// Activating a section must not reach back into the workbench from inside
/// its own update.
///
/// The sidebar's More menu, the General page's own Manage button and the
/// command palette all activate a section while the workbench entity is
/// leased. The archived page loads its list through that entity and the
/// Data page reads it for the home directory it measures, so both hand the
/// work off to the next effect cycle; reaching back synchronously panics
/// with "cannot update `vibex_desktop::app::VibexWorkbench` while it is
/// already being updated".
#[gpui::test]
fn settings_sections_activate_while_the_workbench_is_leased(cx: &mut TestAppContext) {
    struct LeasedWorkbenchProbe {
        workbench: Entity<VibexWorkbench>,
    }

    impl Render for LeasedWorkbenchProbe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    cx.update(gpui_component::init);
    let (probe, cx) = cx.add_window_view(|window, cx| {
        let workbench = cx.new(|cx| {
            let mut ui_state = DesktopUiStateV1::default();
            ui_state.appearance.locale = LocaleMode::En;
            VibexWorkbench::with_initial_state(None, ui_state, None, window, cx)
        });
        LeasedWorkbenchProbe { workbench }
    });
    let workbench = probe.read_with(cx, |probe, _| probe.workbench.clone());

    for section in [
        SettingsSection::Archived,
        SettingsSection::Data,
        SettingsSection::Connections,
    ] {
        workbench.update(cx, |workbench, cx| {
            workbench.settings_view.update(cx, |settings, cx| {
                settings.activate_settings_section(section, cx);
            });
        });
        let active = workbench.read_with(cx, |workbench, cx| {
            workbench.settings_view.read(cx).active_section
        });
        assert_eq!(active, section, "the section still has to become active");
    }
}

/// Synchronizing the OS window backdrop from a background/runtime event
/// must not re-enter `VibexWorkbench` while it is already leased.
///
/// Plugin governance patrol, `PluginsChanged::CatalogChanged`, and local
/// plugin theme hot-reload all call
/// `sync_workbench_window_backdrop_from_handle` inside an active
/// `VibexWorkbench` update. Synchronously opening the window handle and
/// updating the workbench there double-leases `VibexWorkbench` and panics
/// with "cannot update `vibex_desktop::app::VibexWorkbench` while it is
/// already being updated". Deferring the window sync lets the outer lease
/// return first.
#[gpui::test]
fn sync_workbench_window_backdrop_from_handle_does_not_reenter_workbench(cx: &mut TestAppContext) {
    struct LeasedWorkbenchProbe {
        workbench: Entity<VibexWorkbench>,
    }

    impl Render for LeasedWorkbenchProbe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    cx.update(gpui_component::init);
    let (probe, cx) = cx.add_window_view(|window, cx| {
        let workbench = cx.new(|cx| {
            let mut ui_state = DesktopUiStateV1::default();
            ui_state.appearance.locale = LocaleMode::En;
            VibexWorkbench::with_initial_state(None, ui_state, None, window, cx)
        });
        LeasedWorkbenchProbe { workbench }
    });
    let workbench = probe.read_with(cx, |probe, _| probe.workbench.clone());

    assert!(
        workbench.read_with(cx, |wb, _| wb.window_handle.is_some()),
        "workbench must hold its window handle so backdrop sync exercises it"
    );
    workbench.update(cx, |workbench, cx| {
        workbench.sync_workbench_window_backdrop_from_handle(cx);
    });
    cx.run_until_parked();
}

/// A provisioning event that opens the progress dialog must not re-lease
/// the settings view.
///
/// Adding an SSH connection probes the host and immediately starts
/// provisioning, so the first event lands while the settings dialog is
/// already on the stack. The sync used to open the progress dialog from
/// inside `settings_view.update`, which leases `FoundationSettings` twice
/// and aborts the process with "cannot update
/// `vibex_desktop::app::FoundationSettings` while it is already being
/// updated". The follow-up state is decided and returned from the first
/// update, and the dialog opens from a second, later one.
#[gpui::test]
fn a_provisioning_event_opens_the_progress_dialog_without_releasing_settings(
    cx: &mut TestAppContext,
) {
    struct ProvisioningProbe {
        workbench: Entity<VibexWorkbench>,
    }

    impl Render for ProvisioningProbe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.workbench.clone()
        }
    }

    cx.update(gpui_component::init);
    // `Root` keeps the view it was built from private, so the test parks
    // the workbench it needs in a slot the closure fills. The probe itself
    // only has to be an entity because `Root::new` takes a view, not a
    // closure.
    let workbench_slot: std::rc::Rc<RefCell<Option<Entity<VibexWorkbench>>>> =
        std::rc::Rc::new(RefCell::new(None));
    let slot = workbench_slot.clone();
    let (_probe, cx) = cx.add_window_view(|window, cx| {
        let workbench = cx.new(|cx| {
            let mut ui_state = DesktopUiStateV1::default();
            ui_state.appearance.locale = LocaleMode::En;
            VibexWorkbench::with_initial_state(None, ui_state, None, window, cx)
        });
        *slot.borrow_mut() = Some(workbench.clone());
        let probe = cx.new(|_| ProvisioningProbe {
            workbench: workbench.clone(),
        });
        Root::new(probe, window, cx)
    });
    let workbench = workbench_slot
        .borrow()
        .clone()
        .expect("the probe window should hold the workbench");

    workbench.update(cx, |workbench, _| {
        workbench.ssh_provisioning_snapshot = Some(ProvisioningSnapshot {
            profile_id: "ssh-dev-home".to_string(),
            attempt_id: 7,
            step: ProvisioningStep::CheckingEnvironment,
            status: ProvisioningStatus::Running,
            failure: None,
            detail: None,
            progress: None,
            cancel_requested: false,
            active_runtime_id: None,
            started_at_ms: 0,
            updated_at_ms: 0,
        });
    });
    // The panic this guards against is a double lease, so reaching the
    // assertions at all is most of the test: the sync must return normally
    // and still leave the dialog claimed.
    workbench.update(cx, |workbench, cx| {
        workbench.sync_ssh_provisioning_settings(cx);
    });
    let (open, target) = workbench.read_with(cx, |workbench, cx| {
        let settings = workbench.settings_view.read(cx);
        (
            settings.connections_progress_open,
            settings.connections_progress_target.clone(),
        )
    });
    assert!(
        open,
        "the running attempt should ask for its progress dialog"
    );
    assert_eq!(target, Some(("ssh-dev-home".to_string(), 7)));

    // The same attempt reports again on every step; it must not stack a
    // second dialog on top of the one already open.
    workbench.update(cx, |workbench, cx| {
        workbench.sync_ssh_provisioning_settings(cx);
    });
    let open = workbench.read_with(cx, |workbench, cx| {
        workbench.settings_view.read(cx).connections_progress_open
    });
    assert!(open, "the dialog stays open across a repeat event");
}

/// Switching the UI language or undoing changes from Settings runs inside
/// `FoundationSettings::update` (dispatched by the NSH command task).
/// `VibexWorkbench::sync_locale_dependents` must defer its
/// `settings_view.update(...)` notification rather than updating
/// `FoundationSettings` synchronously, which otherwise double-leases it
/// and panics with "cannot update `vibex_desktop::app::FoundationSettings`
/// while it is already being updated".
#[gpui::test]
fn changing_locale_and_undoing_from_settings_does_not_reenter_settings_view(
    cx: &mut TestAppContext,
) {
    struct LocaleRestore(LocaleMode);
    impl Drop for LocaleRestore {
        fn drop(&mut self) {
            locale::apply_locale(self.0);
        }
    }
    let _restore_locale = LocaleRestore(locale::current_locale_mode());

    struct SettingsProbe {
        workbench: Entity<VibexWorkbench>,
    }

    impl Render for SettingsProbe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.workbench.clone()
        }
    }

    cx.update(gpui_component::init);
    let workbench_slot: std::rc::Rc<RefCell<Option<Entity<VibexWorkbench>>>> =
        std::rc::Rc::new(RefCell::new(None));
    let slot = workbench_slot.clone();
    let (_probe, cx) = cx.add_window_view(|window, cx| {
        let workbench = cx.new(|cx| {
            let mut ui_state = DesktopUiStateV1::default();
            ui_state.appearance.locale = LocaleMode::En;
            VibexWorkbench::with_initial_state(None, ui_state, None, window, cx)
        });
        *slot.borrow_mut() = Some(workbench.clone());
        let probe = cx.new(|_| SettingsProbe {
            workbench: workbench.clone(),
        });
        Root::new(probe, window, cx)
    });
    let workbench = workbench_slot
        .borrow()
        .clone()
        .expect("the probe window should hold the workbench");
    let settings = workbench.read_with(cx, |workbench, _| workbench.settings_view.clone());

    workbench.update(cx, |workbench, _| {
        workbench.settings_snapshot = Some(workbench.ui_state.clone());
    });

    cx.update(|window, cx| {
        settings.update(cx, |settings, cx| {
            settings.handle_nsh_command(SettingsCommand::SetLocale(LocaleMode::ZhCn), window, cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(
        workbench.read_with(cx, |wb, _| wb.ui_state.appearance.locale),
        LocaleMode::ZhCn,
        "switching locale from inside FoundationSettings should apply without panicking"
    );

    cx.update(|window, cx| {
        settings.update(cx, |settings, cx| {
            settings.handle_nsh_command(SettingsCommand::UndoChanges, window, cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(
        workbench.read_with(cx, |wb, _| wb.ui_state.appearance.locale),
        LocaleMode::En,
        "undoing settings changes from inside FoundationSettings should restore locale without panicking"
    );
}

/// Switching runtime instances from the Settings header dropdown runs
/// inside `FoundationSettings::update`. Both the command dispatch and
/// `VibexWorkbench::sync_connections_live_status` must defer so switching
/// back to local or to another instance never double-leases
/// `FoundationSettings` ("cannot update FoundationSettings while it is
/// already being updated").
#[gpui::test]
fn switching_runtime_instance_from_settings_does_not_reenter_settings_view(
    cx: &mut TestAppContext,
) {
    struct SettingsSwitchProbe {
        workbench: Entity<VibexWorkbench>,
    }

    impl Render for SettingsSwitchProbe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.workbench.clone()
        }
    }

    cx.update(gpui_component::init);
    let workbench_slot: std::rc::Rc<RefCell<Option<Entity<VibexWorkbench>>>> =
        std::rc::Rc::new(RefCell::new(None));
    let slot = workbench_slot.clone();
    let (_probe, cx) = cx.add_window_view(|window, cx| {
        let workbench = cx.new(|cx| {
            let mut ui_state = DesktopUiStateV1::default();
            ui_state.appearance.locale = LocaleMode::En;
            ui_state.sidebar.runtime_scope = SidebarRuntimeScope::single("rt-dev");
            VibexWorkbench::with_initial_state(None, ui_state, None, window, cx)
        });
        *slot.borrow_mut() = Some(workbench.clone());
        let probe = cx.new(|_| SettingsSwitchProbe {
            workbench: workbench.clone(),
        });
        Root::new(probe, window, cx)
    });
    let workbench = workbench_slot
        .borrow()
        .clone()
        .expect("the probe window should hold the workbench");
    let settings = workbench.read_with(cx, |workbench, _| workbench.settings_view.clone());

    workbench.update(cx, |workbench, _| {
        workbench.config_scope.set_override("rt-dev");
    });

    cx.update(|window, cx| {
        settings.update(cx, |settings, cx| {
            settings.handle_nsh_command(
                SettingsCommand::SwitchRuntimeInstance(LOCAL_RUNTIME_ID.to_string()),
                window,
                cx,
            );
        });
    });
    cx.run_until_parked();

    let (active_id, scope, override_id) = workbench.read_with(cx, |wb, _| {
        (
            wb.runtime_registry.active_runtime_id().to_string(),
            wb.ui_state.sidebar.runtime_scope.clone(),
            wb.config_scope.explicit_override.clone(),
        )
    });
    assert_eq!(active_id, LOCAL_RUNTIME_ID);
    assert_eq!(scope, SidebarRuntimeScope::single(LOCAL_RUNTIME_ID));
    assert_eq!(override_id, None);
}

#[test]
fn update_panel_reports_progress_and_keeps_notes_on_about() {
    let source = crate::app::app_source();
    let entry = source
        .split_once("    fn render_update_entry(")
        .and_then(|(_, tail)| tail.split_once("\n    fn open_pairing("))
        .map(|(body, _)| body)
        .expect("the title-bar update entry should remain inspectable");
    // The panel is a deferred layer, not a `Popover`: a popover paints at
    // `POPUP_PRIORITY`, after the dialog layer, and would cover an open
    // modal. Deferred is also what keeps it out of the strip's horizontal
    // clip, which otherwise eats both the panel's paint and its clicks.
    assert!(!entry.contains("Popover::new"));
    assert!(entry.contains("self.update_panel_open"));
    assert!(entry.contains(".on_click("));
    assert!(entry.contains("deferred("));
    assert!(entry.contains(".with_priority(UPDATE_PANEL_PRIORITY)"));
    // The slot's own bound lives beside the constant, as a compile-time
    // assert; this only pins the call site to it.
    assert!(entry.contains(".absolute()"));
    assert!(entry.contains(".top(px(TITLE_BAR_HEIGHT))"));
    assert!(entry.contains(".right_0()"));

    // A background check updates only the title-bar entry. The panel may
    // close itself when its release disappears, but it must never open
    // without a click.
    let sync = source
        .split_once("    fn sync_update_panel(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Start the download"))
        .map(|(body, _)| body)
        .expect("update panel synchronization should remain inspectable");
    assert!(sync.contains("update_panel_open = false"));
    assert!(!sync.contains("update_panel_open = true"));

    let panel = source
        .split_once("    fn render_update_panel(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_title_bar("))
        .map(|(body, _)| body)
        .expect("the update panel should remain inspectable");
    assert!(panel.contains("Progress::new(\"update-panel-progress\")"));
    assert!(panel.contains("UpdateState::Downloading"));
    assert!(panel.contains("update-panel-download"));
    assert!(panel.contains("update-panel-install"));
    assert!(panel.contains("install_update_and_restart"));
    assert!(panel.contains("update-panel-restart"));
    assert!(panel.contains("close-update-panel"));
    assert!(panel.contains("open-update-notes"));
    assert!(panel.contains("open_update_settings"));
    assert!(panel.contains(".occlude()"));
    assert!(panel.contains(".on_scroll("));

    let auto = source
        .split_once("    fn maybe_auto_download(")
        .and_then(|(_, tail)| tail.split_once("\n    fn set_update_panel_open("))
        .map(|(body, _)| body)
        .expect("automatic download should remain inspectable");
    assert!(auto.contains("desktop_behavior.auto_update"));
    assert!(auto.contains("UpdateState::Available"));
    assert!(auto.contains("request_update_download"));

    let surfaces = source
        .split_once("    fn update_surfaces_enabled(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Close the title-bar panel"))
        .map(|(body, _)| body)
        .expect("update surface policy should remain inspectable");
    assert!(surfaces.contains("auto_update"));
    assert!(surfaces.contains("show_update_prompts"));

    let quit = source
        .split_once("            let install_on_exit =")
        .map(|(_, tail)| tail)
        .expect("install on exit should remain inspectable");
    assert!(quit.contains("desktop_behavior.auto_update"));
    assert!(quit.contains("UpdateState::Staged"));
    assert!(quit.contains("app_update().install()"));

    let about_ui = include_str!("../../../../../crates/vibex-settings-ui/src/sections_system.rs");
    assert!(about_ui.contains("SettingsCommand::SetAutoUpdate("));
    assert!(source.contains("fn set_auto_update("));
}

/// The update arrow opens a panel that hangs below the chrome band.
///
/// The strip hides its horizontal overflow so long titles stay inside it,
/// and a content mask also clips hit testing: the panel used to be a plain
/// absolute child, so its paint and every click on it landed outside the
/// mask and the arrow looked dead. The panel is deferred now; this proves
/// the click opens it, that the panel is laid out below the bar rather than
/// collapsed into the clipped band, and that its controls are reachable.
#[gpui::test]
fn the_title_bar_update_entry_opens_a_panel_below_the_band(cx: &mut TestAppContext) {
    struct UpdateProbe {
        workbench: Entity<VibexWorkbench>,
    }

    impl Render for UpdateProbe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.workbench.clone()
        }
    }

    cx.update(gpui_component::init);
    let window = cx.open_window(gpui::size(px(1_600.0), px(1_000.0)), |window, cx| {
        let mut ui_state = DesktopUiStateV1::default();
        ui_state.appearance.locale = LocaleMode::En;
        // The panel offers the download itself only when the update is
        // not automatic: the automatic branch starts a download against a
        // runtime this test never brings up.
        ui_state.desktop_behavior.auto_update = false;
        let workbench =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        UpdateProbe { workbench }
    });
    cx.run_until_parked();
    let probe = window.root(cx).expect("probe root");
    let workbench = probe.read_with(cx, |probe, _| probe.workbench.clone());
    // A discovered release is what puts the arrow in the band at all.
    workbench.update(cx, |workbench, cx| {
        workbench.runtime_status = RuntimeStatus::Ready;
        workbench.startup_loading = false;
        workbench.update_snapshot.state = UpdateState::Available {
            release: test_update_release("9.9.9"),
        };
        cx.notify();
    });
    cx.run_until_parked();
    use std::ops::Deref as _;
    let mut cx = VisualTestContext::from_window(*window.deref(), cx);
    cx.run_until_parked();
    // The arrow toggles the panel from its own render, which only happens
    // once the strip has drawn the entry.
    for _ in 0..2 {
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.run_until_parked();
    }
    assert!(
        !workbench.read_with(&cx, |workbench, _| workbench.update_panel_open),
        "the panel starts closed"
    );

    let arrow = cx
        .debug_bounds("title-bar-update-entry")
        .expect("the update arrow should be laid out in the band");
    assert!(
        arrow.bottom() <= px(TITLE_BAR_HEIGHT),
        "the trigger stays inside the band: {arrow:?}"
    );
    cx.simulate_click(arrow.center(), Modifiers::none());
    cx.run_until_parked();
    assert!(
        workbench.read_with(&cx, |workbench, _| workbench.update_panel_open),
        "clicking the arrow should open the update panel"
    );

    for _ in 0..2 {
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.run_until_parked();
    }
    let panel = cx
        .debug_bounds("update-panel")
        .expect("the open panel should be laid out");
    assert!(
        panel.origin.y >= px(TITLE_BAR_HEIGHT),
        "the panel hangs below the band: {panel:?}"
    );
    // Painting outside the band is what the old in-tree child could not do:
    // the strip's content mask culled the panel's own surface at paint
    // time, so no quad for it ever reached the scene. Matching the panel's
    // laid-out bounds keeps page content behind the chrome from standing in
    // for it.
    let scale = cx.update(|window, _| window.scale_factor());
    let painted = cx.update(|window, _| window.painted_quads());
    let panel_plate = painted.iter().any(|quad| {
        let x = quad.bounds.origin.x.as_f32() / scale;
        let y = quad.bounds.origin.y.as_f32() / scale;
        let width = quad.bounds.size.width.as_f32() / scale;
        let height = quad.bounds.size.height.as_f32() / scale;
        (x - panel.origin.x.as_f32()).abs() <= 1.0
            && (y - panel.origin.y.as_f32()).abs() <= 1.0
            && (width - panel.size.width.as_f32()).abs() <= 1.0
            && (height - panel.size.height.as_f32()).abs() <= 1.0
    });
    assert!(
        panel_plate,
        "the panel should paint its own surface below the band: {panel:?}"
    );

    // The panel's own controls are what a clipped panel could not reach.
    let close = cx
        .debug_bounds("update-panel-close")
        .expect("the panel close button should be laid out");
    cx.simulate_click(close.center(), Modifiers::none());
    cx.run_until_parked();
    assert!(
        !workbench.read_with(&cx, |workbench, _| workbench.update_panel_open),
        "the panel close button should close it"
    );
}

#[test]
fn about_shows_the_release_facts_and_localized_notes() {
    let source = crate::app::app_source();
    let build_about = source
        .split_once("    fn build_about_snapshot(")
        .and_then(|(_, tail)| tail.split_once("\n    fn build_settings_snapshot("))
        .map(|(body, _)| body)
        .expect("build_about_snapshot should remain inspectable");
    assert!(build_about.contains("about_notes_source"));
    assert!(build_about.contains("UpdateState::Available"));
    assert!(build_about.contains("update_snapshot.current_notes.as_deref()"));
    assert!(build_about.contains("env!(\"CARGO_PKG_VERSION\")"));
    assert!(build_about.contains("format_release_published_at"));

    let notes = source
        .split_once("    fn about_notes_source(")
        .and_then(|(_, tail)| tail.split_once("\n    fn build_about_snapshot("))
        .map(|(body, _)| body)
        .expect("about notes selection should remain inspectable");
    assert!(notes.contains("select_notes_section(document, resolved_locale.tag())"));
    assert!(notes.contains("cached.tag == tag"));
    assert!(notes.contains("cached.locale == resolved_locale"));

    let about_ui = include_str!("../../../../../crates/vibex-settings-ui/src/sections_system.rs")
        .split_once("pub fn render_about_section(")
        .map(|(_, body)| body)
        .expect("NSH render_about_section should remain inspectable");
    assert!(about_ui.contains("about.release_notes_md"));
    assert!(about_ui.contains("about.release_notes_url"));
    assert!(about_ui.contains("about.app_version"));
    assert!(about_ui.contains("AboutTriggerUpdateAction"));
}

#[test]
fn about_owns_update_toggles_and_contact_feedback_links() {
    let general_ui =
        include_str!("../../../../../crates/vibex-settings-ui/src/sections_general.rs")
            .split_once("pub fn render_general_page(")
            .and_then(|(_, tail)| tail.split_once("pub fn render_appearance_page("))
            .map(|(body, _)| body)
            .expect("NSH general settings should remain inspectable");
    assert!(!general_ui.contains("SetAutoUpdate"));
    assert!(!general_ui.contains("SetShowUpdatePrompts"));

    let about_ui = include_str!("../../../../../crates/vibex-settings-ui/src/sections_system.rs")
        .split_once("pub fn render_about_section(")
        .map(|(_, body)| body)
        .expect("NSH about settings should remain inspectable");
    assert!(about_ui.contains("SettingsCommand::SetAutoUpdate("));
    assert!(about_ui.contains("SettingsCommand::SetShowUpdatePrompts("));
    assert!(about_ui.contains("about.issues_url"));
    assert!(about_ui.contains("about.feature_request_url"));
    assert!(about_ui.contains("about.discussions_url"));
    assert!(about_ui.contains("about.website_url"));
    assert!(about_ui.contains("about.docs_url"));

    let source = crate::app::app_source();
    assert!(source.contains("https://github.com/vibex-ai/vibex/issues/new"));
    assert!(source.contains("https://github.com/vibex-ai/vibex/discussions/new/choose"));

    let strings = locale::strings(locale::ResolvedLocale::En);
    let candidates = settings_search_candidates(strings);
    for title in [
        locale::text("Automatic updates", "自动更新", "自動更新"),
        locale::text("Update prompts", "更新提示", "更新提示"),
        locale::text("Issues & feedback", "问题与反馈", "問題與意見回饋"),
        locale::text("Contact us", "联系我们", "聯絡我們"),
    ] {
        let candidate = candidates
            .iter()
            .find(|candidate| candidate.title == title)
            .unwrap_or_else(|| panic!("expected settings search candidate {title:?}"));
        assert_eq!(candidate.section, SettingsSection::About);
    }
}

#[test]
fn settings_search_highlight_spans_full_row_inside_clipped_card() {
    let controls = include_str!("../../../../../crates/vibex-settings-ui/src/controls.rs");
    let card = controls
        .split_once("pub fn settings_card(")
        .and_then(|(_, tail)| tail.split_once("\npub fn setting_row("))
        .map(|(body, _)| body)
        .expect("NSH settings_card should remain inspectable");
    assert!(card.contains(".bg(theme.surface_card)"));
    assert!(card.contains(".rounded(px(12.0))"));
    assert!(!card.contains(".border"));

    let row = controls
        .split_once("pub fn setting_row(")
        .and_then(|(_, tail)| tail.split_once("\npub fn card_block("))
        .map(|(body, _)| body)
        .expect("NSH setting_row should remain inspectable");
    assert!(row.contains("highlighted"));
    assert!(row.contains("theme.search_highlight_bg()"));
    assert!(!row.contains(".border"));
}

#[test]
fn appearance_theme_palette_grid_replaces_separate_light_and_dark_dropdowns() {
    let appearance_ui =
        include_str!("../../../../../crates/vibex-settings-ui/src/sections_general.rs")
            .split_once("pub fn render_appearance_page(")
            .and_then(|(_, tail)| tail.split_once("pub fn render_workbench_page("))
            .map(|(body, _)| body)
            .expect("NSH appearance settings should remain inspectable");
    assert!(appearance_ui.contains("theme_palette_cards"));
    assert!(appearance_ui.contains("themes_expanded"));
    assert!(appearance_ui.contains("SettingsCommand::SetThemePair"));
    assert!(appearance_ui.contains("SettingsCommand::SetThemeVariant"));
    assert!(!appearance_ui.contains("settings-light-theme-dropdown"));
    assert!(!appearance_ui.contains("settings-dark-theme-dropdown"));
}

#[test]
fn release_published_at_formats_rfc3339_and_rejects_other_values() {
    assert!(format_release_published_at("2026-08-16T00:00:00Z").is_some());
    assert!(format_release_published_at(" 2026-08-16T00:00:00+08:00 ").is_some());
    assert_eq!(format_release_published_at(""), None);
    assert_eq!(format_release_published_at("2026-08-16"), None);
    assert_eq!(format_release_published_at("not a timestamp"), None);
}

#[test]
fn command_display_preference_switches_between_cards_and_tool_activity_groups() {
    let source = crate::app::app_source();
    let process_rows = source
        .split_once("    fn timeline_process_units(")
        .and_then(|(_, tail)| tail.split_once("\n    fn timeline_process_run_layout("))
        .map(|(body, _)| body)
        .expect("timeline process unit walk should remain inspectable");
    assert!(process_rows.contains("enhanced_command_execution_display"));
    assert!(process_rows.contains("timeline_process_activity_groups_for_display"));

    let row_renderer = source
        .split_once("    fn render_timeline_row(")
        .and_then(|(_, tail)| tail.split_once("\n    fn highlight_session_search_rows("))
        .map(|(body, _)| body)
        .expect("timeline row rendering should remain inspectable");
    assert!(
        row_renderer.contains("render_command_execution_card(row, None, turn_live, window, cx)")
    );
    assert!(row_renderer.contains(
        "TimelineRowKind::Command => {\n                self.render_process_activity_line"
    ));
}

#[test]
fn session_layout_changes_invalidate_timeline_measurements() {
    let source = crate::app::app_source();
    let content_width = source
        .split_once("    fn set_session_content_width(")
        .and_then(|(_, tail)| tail.split_once("\n    fn set_enhanced_command_execution_display("))
        .map(|(body, _)| body)
        .expect("content width setter should remain inspectable");
    let command_display = source
        .split_once("    fn set_enhanced_command_execution_display(")
        .and_then(|(_, tail)| tail.split_once("\n    fn set_enhanced_file_operation_display("))
        .map(|(body, _)| body)
        .expect("command display setter should remain inspectable");
    let file_operation_display = source
        .split_once("    fn set_enhanced_file_operation_display(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Keeps runs of tool calls folded while the Agent works.")
        })
        .map(|(body, _)| body)
        .expect("file operation display setter should remain inspectable");
    let auto_collapse = source
        .split_once("    fn set_auto_collapse_tool_calls(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    fn sync_timeline_display_settings_to_runtime(")
        })
        .map(|(body, _)| body)
        .expect("auto-collapse setter should remain inspectable");
    let invalidation = source
        .split_once("    fn invalidate_timeline_layout_measurements(")
        .and_then(|(_, tail)| tail.split_once("\n    fn refresh_last_timeline_size("))
        .map(|(body, _)| body)
        .expect("timeline layout invalidation should remain inspectable");

    assert!(content_width.contains("self.invalidate_timeline_layout_measurements();"));
    assert!(command_display.contains("self.invalidate_timeline_layout_measurements();"));
    assert!(file_operation_display.contains("self.invalidate_timeline_layout_measurements();"));
    assert!(auto_collapse.contains("self.invalidate_timeline_layout_measurements();"));
    assert!(auto_collapse.contains("self.queue_ui_state();"));
    assert!(invalidation.contains("self.timeline_measured_turn_heights.clear();"));
    assert!(invalidation.contains("self.timeline_measured_turn_layout_signatures.clear();"));
    assert!(invalidation.contains("self.timeline_pending_turn_heights.clear();"));
    assert!(invalidation.contains("self.timeline_estimated_turn_heights.clear();"));
}

#[test]
fn timeline_height_signature_tracks_card_layout_preferences() {
    let source = crate::app::app_source();
    let signature = source
        .split_once("    fn timeline_turn_estimate_signature(")
        .and_then(|(_, tail)| tail.split_once("\n    fn record_timeline_turn_height("))
        .map(|(body, _)| body)
        .expect("timeline estimate signature should remain inspectable");

    assert!(signature.contains("enhanced_command_execution_display"));
    assert!(signature.contains("enhanced_file_operation_display"));
    assert!(signature.contains("auto_collapse_tool_calls"));
    assert!(signature.contains("process_activity_groups_with_commands"));
    assert!(signature.contains("process_activity_groups_with_file_operations"));

    let layout_signature = source
        .split_once("    fn timeline_turn_layout_signature(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Cheap fingerprint of every input"))
        .map(|(body, _)| body)
        .expect("timeline layout signature should remain inspectable");
    assert!(layout_signature.contains("process_expanded"));
    assert!(layout_signature.contains("row.body.is_empty()"));
    assert!(layout_signature.contains("row.body.contains(\"](\")"));
    assert!(!layout_signature.contains("row.body.len()"));
}

/// The process-unit walk is asked for on every frame the turn paints, so its
/// memo key has to be O(1). Keying it on the turn estimate signature looked
/// equivalent and was not: that signature hashes every row's `last_sequence`
/// and body length, which move with each streamed chunk. The memo then
/// missed on every frame of a streaming turn and rebuilt exactly the rows it
/// was holding — the cost the memo exists to remove, on the turns that most
/// need it.
#[test]
fn timeline_process_unit_memo_keys_on_the_cheap_turn_shape() {
    let source = crate::app::app_source();
    let signature = source
        .split_once("    fn timeline_process_units_signature(")
        .and_then(|(_, tail)| tail.split_once("\n    /// The units a turn's process section"))
        .map(|(body, _)| body)
        .expect("the process unit signature should remain inspectable");

    assert!(
        signature.contains("self.timeline_turn_shape_key(turn, process_expansion)"),
        "the key must be the O(1) turn shape digest"
    );
    assert!(
        !signature.contains("timeline_turn_estimate_signature"),
        "the O(process rows) estimate signature moves with every streamed \
         chunk, so the memo would miss on every frame of a streaming turn"
    );
    assert!(
        !signature.contains("row.last_sequence") && !signature.contains("row.body.len()"),
        "no per-row field belongs in a key that is recomputed every frame"
    );
    // The two inputs the shape digest does not carry.
    assert!(signature.contains("rendering_child_agent_timeline()"));
    assert!(signature.contains("child_agent_render_session"));
    assert!(signature.contains("estimated_timeline_chars_per_line()"));

    // A re-projection can advance row sequences without changing any count
    // the shape key sees, and each unit carries its row's sequence as the
    // revision the run measures by, so the table is dropped with the
    // projection.
    let projection = source
        .split_once("    fn conversation_turns_cached(")
        .and_then(|(_, tail)| tail.split_once("\n    fn select_session("))
        .map(|(body, _)| body)
        .expect("the turn projection cache should remain inspectable");
    assert!(
        projection.contains("self.timeline_turn_layout_signature_cache.clear();")
            && projection.contains("self.timeline_process_units_cache.clear();"),
        "the unit walk is dropped with the projection that produced it"
    );
}

#[test]
fn session_content_width_modes_match_tauri_max_widths() {
    assert_eq!(
        session_content_max_width(SessionContentWidthMode::Narrow),
        Some(768.0)
    );
    assert_eq!(
        session_content_max_width(SessionContentWidthMode::Standard),
        Some(820.0)
    );
    assert_eq!(
        session_content_max_width(SessionContentWidthMode::Full),
        None
    );
}

#[test]
fn markdown_toc_extracts_headings_outside_fenced_code_blocks() {
    let sample = "\
# Overview
Intro paragraph.
```bash
# Not a heading inside backtick fence
## Also ignored
```
## Architecture ##
~~~python
# Not a heading inside tilde fence
~~~
### Details
#### Depth four ignored
#NoSpaceIgnored
";
    let headings = extract_markdown_toc_headings(sample);
    assert_eq!(
        headings,
        vec![
            MarkdownTocHeading {
                level: 1,
                title: "Overview".to_string(),
                byte_offset: 0,
            },
            MarkdownTocHeading {
                level: 2,
                title: "Architecture".to_string(),
                byte_offset: sample.find("## Architecture").unwrap(),
            },
            MarkdownTocHeading {
                level: 3,
                title: "Details".to_string(),
                byte_offset: sample.find("### Details").unwrap(),
            },
        ]
    );
}

#[test]
fn turn_preview_text_normalizes_whitespace_and_keeps_a_bounded_summary() {
    assert_eq!(
        compact_agent_turn_preview_message("  first line\n second\tline  "),
        "first line second line"
    );

    let truncated = compact_agent_turn_preview_message(&"界".repeat(181));
    assert_eq!(
        truncated.chars().count(),
        AGENT_TURN_PREVIEW_MESSAGE_MAX_CHARS
    );
    assert!(truncated.ends_with("..."));
}

#[test]
fn turn_preview_content_uses_the_prompt_result_and_unique_changed_files() {
    let row = |id: &str, kind: TimelineRowKind, body: &str, file_path: Option<&str>| TimelineRow {
        id: id.into(),
        kind,
        item_ids: vec![id.into()],
        turn_id: Some("turn:preview".into()),
        turn_item_count: 6,
        turn_failed: false,
        turn_pending_permission: false,
        conclusion: kind == TimelineRowKind::AgentMessage,
        first_sequence: 1,
        last_sequence: 1,
        timestamp_ms: 1_700_000_000_000,
        title: id.into(),
        body: body.into(),
        streaming: false,
        collapsible: false,
        pending_permission: false,
        failed: false,
        runtime_attribution: None,
        file_path: file_path.map(str::to_string),
        subagent_parent_ref: None,
        subagent_ref: None,
    };
    let turn = TimelineConversationTurn {
        id: "turn:preview".into(),
        user_row: Some(row(
            "user",
            TimelineRowKind::UserMessage,
            "  Continue\nnow  ",
            None,
        )),
        subagent_rows: Default::default(),
        process_rows: vec![
            row(
                "file-a",
                TimelineRowKind::FileOperation,
                "updated",
                Some("crates/relay_smoke.rs"),
            ),
            row(
                "file-b",
                TimelineRowKind::FileOperation,
                "updated",
                Some("src/lib.rs"),
            ),
            row(
                "file-a-again",
                TimelineRowKind::FileOperation,
                "updated",
                Some("crates/relay_smoke.rs"),
            ),
            row(
                "file-c",
                TimelineRowKind::FileOperation,
                "updated",
                Some("src/runtime.rs"),
            ),
        ],
        process_activity_groups: Vec::new(),
        process_activity_groups_with_commands: Vec::new(),
        process_activity_groups_with_file_operations: Vec::new(),
        process_activity_groups_with_commands_and_file_operations: Vec::new(),
        live_status: None,
        conclusion_row: Some(row(
            "conclusion",
            TimelineRowKind::AgentMessage,
            "[Relay smoke passed. The rollback regression is fixed.](src/lib.rs)",
            None,
        )),
        runtime_attribution: None,
        complete: true,
        failed: false,
        pending_permission: false,
        item_count: 6,
        started_at_ms: 1,
        ended_at_ms: Some(2),
        superseded: false,
    };

    let preview = agent_turn_preview_content(&turn, "#1", "Empty message");

    assert_eq!(preview.title, "Continue now");
    assert_eq!(
        preview.message,
        "Relay smoke passed. The rollback regression is fixed."
    );
    assert_eq!(
        preview.file_paths,
        ["crates/relay_smoke.rs", "src/lib.rs", "src/runtime.rs"]
    );
    assert_eq!(
        agent_file_display_name(&preview.file_paths[0]),
        "relay_smoke.rs"
    );
}

#[test]
fn turn_preview_card_matches_the_compact_result_summary_contract() {
    let source = crate::app::app_source();
    let renderer = source
        .split_once("    fn render_agent_turn_preview_rail(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_agent_workbench("))
        .map(|(body, _)| body)
        .expect("turn preview renderer should remain inspectable");

    assert!(renderer.contains("AGENT_TURN_PREVIEW_CARD_MAX_WIDTH"));
    assert!(renderer.contains(".rounded(px(14.0))"));
    assert!(renderer.contains("let card_background = if is_dark { muted } else { popover };"));
    assert!(!renderer.contains("muted.opacity(0.68)"));
    assert!(!renderer.contains("popover.opacity(0.98)"));
    assert!(renderer.contains("agent_turn_preview_content("));
    assert!(renderer.contains("icons/vibex/file-code.svg"));
    assert!(renderer.contains("AGENT_TURN_PREVIEW_VISIBLE_FILE_COUNT"));
    assert!(renderer.contains("format!(\"+{remaining_file_count}\")"));
    assert!(renderer.contains("let rail_revealed = pinned || self.turn_preview_rail_visible;"));
    assert!(renderer.contains("let items = {"));
    assert!(renderer.contains(".max_h(px(AGENT_TURN_PREVIEW_ITEM_MAX_HEIGHT))"));
    assert!(renderer.contains(".justify_center()"));
    assert!(renderer.contains(".gap_0()"));
    assert!(!renderer.contains("AGENT_TURN_PREVIEW_COMPACT_MAX_TURNS"));
    assert!(!renderer.contains("format_timeline_hover_time(turn.started_at_ms"));
}

#[test]
fn turn_preview_rail_numbers_only_user_turns() {
    let turns = vec![
        rail_preview_turn("turn:user-1", true),
        rail_preview_turn("turn:continuation:1", false),
        rail_preview_turn("turn:continuation:2", false),
        rail_preview_turn("turn:user-2", true),
        rail_preview_turn("turn:continuation:3", false),
    ];

    assert_eq!(
        agent_turn_preview_rail_entries(&turns),
        vec![
            AgentTurnPreviewRailEntry {
                turn_index: 0,
                turn_number: 1,
                sequence: 1,
            },
            AgentTurnPreviewRailEntry {
                turn_index: 3,
                turn_number: 2,
                sequence: 1,
            },
        ]
    );
    assert!(agent_turn_preview_rail_numbers_turn(&turns[0]));
    assert!(!agent_turn_preview_rail_numbers_turn(&turns[1]));
    // A conversation of continuation turns only — the pending auto-continue
    // turn, or a session continued from an empty transcript — has nothing to
    // number, so the workbench must not mount the rail.
    assert!(
        agent_turn_preview_rail_entries(&[rail_preview_turn("turn:continuation:only", false)])
            .is_empty()
    );
}

#[test]
fn timeline_visible_rows_cover_every_turn_the_viewport_shows() {
    let rows = [100.0, 120.0, 80.0, 200.0];
    // Parked at the top, the viewport's leading padding is admitted exactly
    // like the virtual list admits it: the first row counts even though its
    // top sits under the padding.
    assert_eq!(timeline_visible_row_range(rows, 0.0, 16.0, 150.0), 0..2);
    // Scrolled into the middle: the turn under the top edge and the one
    // under the bottom edge are both in view.
    assert_eq!(timeline_visible_row_range(rows, -110.0, 16.0, 240.0), 0..4);
    // A turn that only starts at the bottom edge is not on screen: the
    // viewport ends exactly on its first row, so it stays dark while the
    // turn above it stays lit.
    assert_eq!(timeline_visible_row_range(rows, -116.0, 16.0, 120.0), 1..2);
    // Every edge case the pane can actually report before it has laid out,
    // or with no conversation to show, lights nothing rather than guessing.
    assert_eq!(timeline_visible_row_range(rows, 0.0, 16.0, 0.0), 0..0);
    assert_eq!(timeline_visible_row_range([], 0.0, 16.0, 400.0), 0..0);
    assert_eq!(timeline_visible_row_range(rows, 0.0, 16.0, f32::NAN), 0..0);
}

#[test]
fn turn_preview_rail_lights_every_slot_in_the_viewport() {
    let entries = |rows: &[usize]| {
        rows.iter()
            .enumerate()
            .map(|(number_index, turn_index)| AgentTurnPreviewRailEntry {
                turn_index: *turn_index,
                turn_number: number_index + 1,
                sequence: (*turn_index + 1) as i64,
            })
            .collect::<Vec<_>>()
    };
    let rail = entries(&[0, 3]);
    // A viewport inside one turn lights one slot...
    assert_eq!(agent_turn_preview_rail_visible_slots(&rail, 0..1), 0..1);
    assert_eq!(agent_turn_preview_rail_visible_slots(&rail, 3..5), 1..2);
    // ... and one that straddles a boundary lights both, which is the whole
    // point of tracking the viewport instead of the pointer.
    assert_eq!(agent_turn_preview_rail_visible_slots(&rail, 2..4), 0..2);
    assert_eq!(agent_turn_preview_rail_visible_slots(&rail, 0..9), 0..2);
    // A continuation turn owns no slot, so its rows light the user turn
    // that triggered it while they are the only thing on screen.
    assert_eq!(agent_turn_preview_rail_visible_slots(&rail, 1..3), 0..1);
    // Nothing numbered is on screen: a viewport parked above the first user
    // turn, an empty conversation, and a layout that has not reported a
    // viewport yet all stay dark.
    assert_eq!(agent_turn_preview_rail_visible_slots(&rail, 0..0), 0..0);
    assert_eq!(agent_turn_preview_rail_visible_slots(&[], 0..4), 0..0);
    assert_eq!(
        agent_turn_preview_rail_visible_slots(&entries(&[5]), 0..3),
        0..0
    );
}

/// The rail numbers the conversation, not the window.
///
/// A window is bounded, so numbering from it renamed every turn whenever
/// the reader scrolled. The index says where the loaded turns sit in the
/// whole session, and a turn the window does not hold still gets a slot
/// with its label — which is what the rail is for.
#[test]
fn turn_preview_rail_numbers_the_whole_session_not_the_window() {
    let turns = vec![
        rail_preview_turn_at("turn:4", 40, true),
        rail_preview_turn_at("turn:5", 50, true),
    ];
    let index = RailTurnIndex {
        session_id: VibexSessionId::new(),
        entries: (1..=5)
            .map(|number| vibex_core::TimelineTurnIndexEntry {
                turn_id: format!("turn:{number}"),
                sequence: number * 10,
                timestamp_ms: number,
                title: format!("prompt {number}"),
            })
            .collect(),
        total_turns: 5,
    };

    let slots = agent_turn_preview_rail_slots(Some(&index), &turns);
    assert_eq!(
        slots
            .iter()
            .map(|slot| slot.turn_number)
            .collect::<Vec<_>>(),
        vec![1, 2, 3, 4, 5]
    );
    assert_eq!(slots[0].index_position, Some(0));
    assert_eq!(index.entries[0].title, "prompt 1");
    assert_eq!(slots[0].loaded_turn_index, None);
    assert_eq!(slots[3].loaded_turn_index, Some(0));
    assert_eq!(slots[4].loaded_turn_index, Some(1));

    // The viewport shows the loaded turns 4 and 5, so the rail lights
    // exactly those two slots — the ones it numbered from the index.
    let loaded = agent_turn_preview_rail_entries(&turns);
    let visible = agent_turn_preview_rail_visible_slots(&loaded, 0..2);
    assert_eq!(
        agent_turn_preview_rail_slot_range(&loaded, &slots, visible),
        3..5
    );

    // A turn that arrived after the index was read — an optimistic prompt —
    // still gets a slot, numbered after what the index covers.
    let turns = vec![
        rail_preview_turn_at("turn:5", 50, true),
        rail_preview_turn_at("turn:optimistic", 60, true),
    ];
    let slots = agent_turn_preview_rail_slots(Some(&index), &turns);
    assert_eq!(slots.len(), 6);
    assert_eq!(slots[5].turn_number, 6);
    assert_eq!(slots[5].loaded_turn_index, Some(1));
}

/// A conversation too long to draw is sampled, never truncated.
///
/// The rail is rebuilt every frame, so a five-thousand-turn strip has to
/// stop being five thousand element trees. What it must not do is drop the
/// older half: every remaining tick keeps its own number and turn, and the
/// first and last turns are both still on the strip.
#[test]
fn turn_preview_rail_samples_a_long_history_instead_of_dropping_it() {
    let index = RailTurnIndex {
        session_id: VibexSessionId::new(),
        entries: (1..=5_000)
            .map(|number| vibex_core::TimelineTurnIndexEntry {
                turn_id: format!("turn:{number}"),
                sequence: number,
                timestamp_ms: number,
                title: format!("prompt {number}"),
            })
            .collect(),
        total_turns: 5_000,
    };

    let slots = agent_turn_preview_rail_slots(Some(&index), &[]);
    assert!(slots.len() <= AGENT_TURN_PREVIEW_MAX_SLOTS + 1);
    assert_eq!(slots.first().map(|slot| slot.turn_number), Some(1));
    assert_eq!(slots.last().map(|slot| slot.turn_number), Some(5_000));
    assert!(
        slots
            .windows(2)
            .all(|pair| pair[0].sequence < pair[1].sequence),
        "sampling preserves conversation order"
    );
    assert!(
        slots
            .windows(2)
            .all(|pair| pair[1].turn_number > pair[0].turn_number),
        "every slot keeps the number of the turn it stands for"
    );
}

#[test]
fn turn_preview_rail_reading_emphasis_follows_the_viewport() {
    let source = crate::app::app_source();
    let renderer = source
        .split_once("    fn render_agent_turn_preview_rail(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_agent_workbench("))
        .map(|(body, _)| body)
        .expect("turn preview renderer should remain inspectable");

    assert!(renderer.contains("agent_turn_preview_rail_visible_slots("));
    assert!(renderer.contains("timeline_visible_row_range("));
    assert!(
        renderer.contains("f32::from(self.timeline_scroll.scroll_px_offset_for_scrollbar().y)")
    );
    assert!(renderer.contains("f32::from(self.timeline_scroll.viewport_bounds().size.height)"));
    // The pointer still outranks the reading position for its own slot, and
    // the reading position outranks the pointer's neighbourhood fade. The
    // reading bar is a position marker, not a second selection, so it stays
    // at half the foreground: above the resting bars, below the pointer.
    assert!(renderer.contains("let (line_width, line_height, line_color) = if hovered {"));
    assert!(renderer.contains("} else if visible_slots.contains(&preview_index) {"));
    assert!(renderer.contains("(23.2, 2.88, foreground.opacity(0.5))"));
    assert!(renderer.contains("let preview_card = hovered.then(|| {"));
}

/// Moving the pointer from one rail tick to the next must read as the
/// preview card changing its content, not as one card leaving and another
/// arriving.
///
/// The card is mounted inside the hovered slot, so every switch remounts it
/// under a different slot id. An id-keyed entrance transition therefore
/// restarts from fully transparent on each switch and the card blinks. The
/// swap has to be plain: the rail's own reveal is the only entrance the card
/// takes part in.
#[test]
fn turn_preview_card_swaps_content_instead_of_replaying_an_entrance() {
    let source = crate::app::app_source();
    let renderer = source
        .split_once("    fn render_agent_turn_preview_rail(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_agent_workbench("))
        .map(|(body, _)| body)
        .expect("turn preview renderer should remain inspectable");

    assert!(!renderer.contains("turn-preview-card-open"));
    assert!(
        !renderer.contains("AGENT_TURN_PREVIEW_CARD_TRANSITION_DURATION"),
        "the card must not replay a per-slot entrance on every hover switch"
    );
    assert_eq!(renderer.matches("Transition::new(").count(), 1);
    assert!(
        renderer.contains("agent-turn-preview-rail-open"),
        "the rail reveal stays the card's only entrance"
    );
}

#[test]
fn turn_preview_rail_state_is_isolated_per_session_view() {
    let source = crate::app::app_source();
    let session_view = source
        .split_once("pub struct SessionView {")
        .and_then(|(_, tail)| tail.split_once("\nimpl SessionView {"))
        .map(|(body, _)| body)
        .expect("SessionView struct should remain inspectable");
    assert!(session_view.contains("rail_turn_index: Option<Rc<RailTurnIndex>>"));
    assert!(session_view.contains("rail_turn_index_loading: bool"));
    assert!(session_view.contains("rail_turn_preview_text: HashMap<i64, String>"));
    assert!(session_view.contains("pending_rail_turn_jump: Option<RailTurnJump>"));

    let workbench_struct = source
        .split_once("pub struct VibexWorkbench {")
        .and_then(|(_, tail)| tail.split_once("\nimpl std::ops::Deref for VibexWorkbench {"))
        .map(|(body, _)| body)
        .expect("VibexWorkbench struct should remain inspectable");
    assert!(!workbench_struct.contains("rail_turn_index:"));
    assert!(!workbench_struct.contains("rail_turn_index_loading:"));

    let renderer = source
        .split_once("    fn render_agent_turn_preview_rail(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_agent_workbench("))
        .map(|(body, _)| body)
        .expect("turn preview renderer should remain inspectable");
    assert!(renderer.contains("let rail_session_id = self.timeline.session_id.clone();"));
    assert!(
        renderer.matches("with_session_view_for_render(").count() >= 4,
        "all rail hover/click listeners must route to the rail's owning session view"
    );

    let loader = source
        .split_once("    fn load_rail_turn_index(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Reads the prompt behind a rail card"))
        .map(|(body, _)| body)
        .expect("rail turn index loader should remain inspectable");
    assert!(loader.contains("with_session_view_for_render(Some(&session_id)"));
    assert!(loader.contains("notify_turn_preview_rail_view_for(Some(&session_id), cx)"));
}

#[test]
fn agent_answer_actions_keep_copy_scroll_fork_timestamp_order() {
    assert_eq!(
        agent_answer_actions(true).collect::<Vec<_>>(),
        vec![
            AgentAnswerAction::Copy,
            AgentAnswerAction::ScrollToUserMessage,
            AgentAnswerAction::Fork,
            AgentAnswerAction::Timestamp,
        ]
    );
    assert_eq!(
        agent_answer_actions(false).collect::<Vec<_>>(),
        vec![
            AgentAnswerAction::Copy,
            AgentAnswerAction::ScrollToUserMessage,
            AgentAnswerAction::Fork,
        ]
    );
}

#[test]
fn user_message_edit_action_is_only_enabled_for_the_latest_completed_turn() {
    assert_eq!(
        user_message_edit_action_state(false, true, false, Some(AgentSessionState::Idle), false,),
        UserMessageEditActionState::Hidden
    );
    assert_eq!(
        user_message_edit_action_state(true, true, false, Some(AgentSessionState::Idle), false),
        UserMessageEditActionState::Enabled
    );
    for disabled in [
        user_message_edit_action_state(true, false, false, Some(AgentSessionState::Idle), false),
        user_message_edit_action_state(true, true, true, Some(AgentSessionState::Idle), false),
        user_message_edit_action_state(true, true, false, Some(AgentSessionState::Running), false),
        user_message_edit_action_state(true, true, false, Some(AgentSessionState::Error), true),
    ] {
        assert_eq!(disabled, UserMessageEditActionState::Disabled);
    }
}

#[test]
fn user_message_edit_is_inline_and_scoped_to_its_session_row() {
    let source_session_id = VibexSessionId::parse("session_inline_edit").unwrap();
    let other_session_id = VibexSessionId::parse("session_inline_edit_other").unwrap();
    let edit = InlineUserMessageEdit {
        turn_id: "turn-7".into(),
        row_id: "timeline-row-7".into(),
        source_session_id: source_session_id.clone(),
        user_sequence: 7,
        expected_source_end_sequence: 9,
        attachments: Vec::new(),
        geometry: ComposerGeometry::default(),
    };
    assert!(edit.matches("timeline-row-7", Some(&source_session_id)));
    assert!(!edit.matches("timeline-row-8", Some(&source_session_id)));
    assert!(!edit.matches("timeline-row-7", Some(&other_session_id)));

    let source = crate::app::app_source();
    let input_setup = source
        .split_once("        let user_message_edit_input =")
        .and_then(|(_, tail)| tail.split_once("\n        let composer_input ="))
        .map(|(body, _)| body)
        .expect("inline message edit input setup should remain inspectable");
    assert!(input_setup.contains(".submit_on_enter(true)"));
    let subscriptions = source
        .split_once("    fn register_workbench_input_subscriptions(")
        .and_then(|(_, tail)| tail.split_once("\n    fn register_workbench_panel_subscriptions("))
        .map(|(body, _)| body)
        .expect("input subscriptions should remain inspectable");
    assert!(subscriptions.contains("InputEvent::PressEnter { shift: false, .. }"));
    assert!(subscriptions.contains("submit_inline_user_message_edit(window, cx)"));
    let begin = source
        .split_once("    fn begin_inline_user_message_edit(")
        .and_then(|(_, tail)| tail.split_once("\n    fn cancel_inline_user_message_edit("))
        .map(|(body, _)| body)
        .expect("inline message edit initializer should remain inspectable");
    assert!(!begin.contains("open_dialog"));
    assert!(begin.contains("composer_content_with_mentions(&initial, &mentions)"));
    assert!(begin.contains("input.focus(window, cx)"));
    assert!(begin.contains("invalidate_timeline_turn_measurement(&measured_turn_id)"));
    assert!(begin.contains("self.session_turn_pending(&source_session_id)"));

    let replacement = source
        .split_once("    fn replace_latest_user_message(")
        .and_then(|(_, tail)| tail.split_once("\n    fn open_new_session("))
        .map(|(body, _)| body)
        .expect("inline message replacement should remain inspectable");
    assert!(replacement.contains(".replace_user_message("));
    assert!(!replacement.contains(".fork_session("));
    assert!(!replacement.contains("archive_session_if_timeline_unchanged"));
    assert!(!replacement.contains("self.agent_action_pending = true"));
    assert!(replacement.contains("this.refresh_selected_agent_timeline(cx)"));

    let renderer = source
        .split_once("    fn render_user_message_row(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_agent_message_row("))
        .map(|(body, _)| body)
        .expect("user message renderer should remain inspectable");
    assert!(renderer.contains("render_inline_user_message_editor"));
    assert!(source.contains("fn render_user_message_text("));
    let timestamp_index = renderer
        .find(".when_some(timestamp")
        .expect("timestamp should be rendered for the user message actions");
    let copy_index = renderer
        .find("Button::new(format!(\"copy-user-message:")
        .expect("copy action should remain available");
    let edit_index = renderer
        .find("Button::new(format!(\"edit-user-message:")
        .expect("edit action should remain available");
    assert!(timestamp_index < copy_index && copy_index < edit_index);
    assert!(!renderer.contains(".label(locale::text(\"Copy\""));
    assert!(!renderer.contains(".label(locale::text(\"Edit\""));
    assert!(renderer.contains(".tooltip(locale::text(\"Copy\""));
    assert!(renderer.contains(".tooltip(locale::text(\"Edit\""));
    let editor = source
        .split_once("    fn render_inline_user_message_editor(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_user_message_row("))
        .map(|(body, _)| body)
        .expect("inline user message editor should remain inspectable");
    assert!(editor.contains("Textarea::new(&self.user_message_edit_input)"));
    assert!(editor.contains("cancel-inline-message-edit"));
    assert!(editor.contains("submit-inline-message-edit"));
    assert!(!editor.contains(".border_1()"));
    assert!(!editor.contains(".border_color("));
    let legacy_prompt = ["prompt_edit_latest", "_user_message"].concat();
    assert!(!source.contains(&legacy_prompt));
}

#[test]
fn pending_user_message_edit_replaces_the_user_row_and_hides_the_old_response() {
    let session_id = VibexSessionId::parse("session_pending_edit").unwrap();
    let timeline_item =
        |sequence: i64, timestamp_ms: i64, source: TimelineSource, payload: TimelinePayload| {
            let kind = payload.kind();
            TimelineItem {
                id: TimelineItemId::new(),
                session_id: session_id.clone(),
                sequence,
                timestamp_ms,
                source,
                kind,
                correlation_id: None,
                provider_correlation_id: None,
                redaction_state: TimelineRedactionState::None,
                execution_attribution: None,
                payload_depth: vibex_core::TimelinePayloadDepth::Detail,
                payload,
            }
        };
    let mut timeline = TimelineModel::default();
    timeline.replace_authoritative(
        session_id.clone(),
        [
            timeline_item(
                7,
                10,
                TimelineSource::User,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "old prompt".into(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
            ),
            timeline_item(
                8,
                11,
                TimelineSource::Agent,
                TimelinePayload::AgentMessage(AgentMessagePayload {
                    text: "old response".into(),
                    is_final: true,
                }),
            ),
        ],
    );
    let attachment = MessageAttachment {
        label: "notes.txt".into(),
        mime_type: Some("text/plain".into()),
        uri: None,
        inline_text_offset: None,
    };
    let pending = PendingUserMessageEdit {
        mentions: Vec::new(),
        source_session_id: session_id,
        user_sequence: 7,
        replaced_item_id: Some(timeline.items[0].id.clone()),
        submitted_at_ms: 20,
        text: "edited prompt".into(),
        attachments: vec![attachment.clone()],
    };

    let projected = pending.projected_items(&timeline).unwrap();

    assert_eq!(projected.len(), 1);
    assert_eq!(
        timeline.items.len(),
        2,
        "authoritative timeline stays intact"
    );
    assert_eq!(projected[0].timestamp_ms, 20);
    let TimelinePayload::UserMessage(message) = &projected[0].payload else {
        panic!("projected item should remain a user message");
    };
    assert_eq!(message.text, "edited prompt");
    assert_eq!(message.attachments, vec![attachment]);
    let turns = timeline_conversation_turns(&projected, Some(AgentSessionState::Running), true);
    assert_eq!(turns.len(), 1);
    assert!(!turns[0].complete);
    assert!(turns[0].conclusion_row.is_none());
}

#[test]
fn pending_user_message_edit_reconciles_when_live_replacement_truncates_old_tail() {
    let session_id = VibexSessionId::parse("session_pending_edit_live").unwrap();
    let timeline_item =
        |sequence: i64, timestamp_ms: i64, source: TimelineSource, payload: TimelinePayload| {
            let kind = payload.kind();
            TimelineItem {
                id: TimelineItemId::new(),
                session_id: session_id.clone(),
                sequence,
                timestamp_ms,
                source,
                kind,
                correlation_id: None,
                provider_correlation_id: None,
                redaction_state: TimelineRedactionState::None,
                execution_attribution: None,
                payload_depth: vibex_core::TimelinePayloadDepth::Detail,
                payload,
            }
        };
    let mut timeline = TimelineModel::default();
    let original_user = timeline_item(
        7,
        10,
        TimelineSource::User,
        TimelinePayload::UserMessage(UserMessagePayload {
            text: "old prompt".into(),
            attachments: Vec::new(),
            ..Default::default()
        }),
    );
    let original_user_id = original_user.id.clone();
    timeline.replace_authoritative(
        session_id.clone(),
        [
            original_user,
            timeline_item(
                8,
                11,
                TimelineSource::Agent,
                TimelinePayload::AgentMessage(AgentMessagePayload {
                    text: "old response".into(),
                    is_final: true,
                }),
            ),
            timeline_item(
                9,
                12,
                TimelineSource::Agent,
                TimelinePayload::AgentMessage(AgentMessagePayload {
                    text: "old follow-up".into(),
                    is_final: true,
                }),
            ),
        ],
    );
    let pending = PendingUserMessageEdit {
        mentions: Vec::new(),
        source_session_id: session_id.clone(),
        user_sequence: 7,
        replaced_item_id: Some(original_user_id),
        submitted_at_ms: 20,
        text: "edited prompt".into(),
        attachments: Vec::new(),
    };

    assert!(!pending.is_superseded_by(&timeline));

    let replacement_user = timeline_item(
        7,
        21,
        TimelineSource::User,
        TimelinePayload::UserMessage(UserMessagePayload {
            text: "edited prompt".into(),
            attachments: Vec::new(),
            ..Default::default()
        }),
    );
    let new_delta = timeline_item(
        8,
        22,
        TimelineSource::Agent,
        TimelinePayload::AgentMessage(AgentMessagePayload {
            text: "streaming new answer".into(),
            is_final: false,
        }),
    );
    let changed = timeline.apply_live_batch([
        TimelineLiveEvent {
            session_id: session_id.clone(),
            sequence: replacement_user.sequence,
            item: replacement_user,
        },
        TimelineLiveEvent {
            session_id: session_id.clone(),
            sequence: new_delta.sequence,
            item: new_delta,
        },
    ]);
    assert_eq!(changed, 2);
    assert!(
        pending.is_superseded_by(&timeline),
        "pending edit must clear once the authoritative replacement user row lands so live streaming deltas render immediately"
    );
    assert_eq!(
        timeline
            .items
            .iter()
            .map(|item| item.sequence)
            .collect::<Vec<_>>(),
        vec![7, 8],
        "stale tail rows after the replaced user sequence must be truncated"
    );
    assert!(matches!(
        &timeline.items[1].payload,
        TimelinePayload::AgentMessage(AgentMessagePayload {
            text,
            is_final: false,
        }) if text == "streaming new answer"
    ));
}

#[test]
fn optimistic_user_message_projects_until_matching_authoritative_row_arrives() {
    let session_id = VibexSessionId::parse("session_optimistic_message").unwrap();
    let attachment = MessageAttachment {
        label: "notes.txt".into(),
        mime_type: Some("text/plain".into()),
        uri: None,
        inline_text_offset: None,
    };
    let optimistic = OptimisticUserMessage {
        mentions: Vec::new(),
        session_id: session_id.clone(),
        message_idempotency_key: Some("gpui:queued:first".into()),
        item_id: TimelineItemId::new(),
        after_sequence: 1,
        submitted_at_ms: 20,
        text: "  first prompt  ".into(),
        attachments: vec![attachment.clone()],
        provenance: vibex_core::MessageProvenance::HumanInput,
    };
    let timeline = TimelineModel::default();
    let projected = optimistic.projected_items(&timeline).unwrap();
    assert_eq!(projected.len(), 1);
    assert_eq!(timeline.items.len(), 0);
    assert_eq!(projected[0].sequence, 1);
    let pending_turns =
        timeline_conversation_turns(&projected, Some(AgentSessionState::Running), true);
    assert_eq!(pending_turns.len(), 1);
    assert_eq!(
        pending_turns[0]
            .user_row
            .as_ref()
            .map(|row| row.body.trim()),
        Some("first prompt")
    );
    assert!(!pending_turns[0].complete);
    assert!(pending_turns[0].conclusion_row.is_none());

    let failed_turns =
        timeline_conversation_turns(&projected, Some(AgentSessionState::Error), false);
    assert_eq!(failed_turns.len(), 1);
    assert_eq!(
        failed_turns[0].user_row.as_ref().map(|row| row.body.trim()),
        Some("first prompt"),
        "a terminal send failure must keep the captured user message visible"
    );

    let mut timeline = TimelineModel::default();
    timeline.replace_authoritative(
        session_id.clone(),
        [timeline_item_with_payload(
            &session_id,
            2,
            TimelineSource::User,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "first prompt".into(),
                attachments: vec![attachment.clone()],
                ..Default::default()
            }),
        )],
    );
    assert!(optimistic.projected_items(&timeline).is_none());
    let authoritative_turns = timeline.conversation_turns(Some(AgentSessionState::Idle), false);
    assert_eq!(authoritative_turns.len(), 1);
    assert_eq!(
        authoritative_turns[0]
            .user_row
            .as_ref()
            .map(|row| row.body.as_str()),
        Some("first prompt")
    );
}

#[test]
fn a_pending_new_session_projects_its_message_before_the_timeline_binds_the_session() {
    let session_id = VibexSessionId::parse("session_pending_creation").unwrap();
    let submitted_at_ms = 1_789_981_200_000;
    let messages = BTreeMap::from([(
        session_id.as_str().to_string(),
        vec![OptimisticUserMessage {
            mentions: Vec::new(),
            session_id: session_id.clone(),
            message_idempotency_key: Some("gpui:new-session:first".into()),
            item_id: TimelineItemId::new(),
            after_sequence: 0,
            submitted_at_ms,
            text: "hi".into(),
            attachments: Vec::new(),
            provenance: vibex_core::MessageProvenance::HumanInput,
        }],
    )]);
    // The borrowed view has no authoritative timeline yet: this is the
    // window a brand-new session renders in.
    let timeline = TimelineModel::default();
    assert!(timeline.session_id.is_none());

    let projected = timeline_with_optimistic_user_messages(&timeline, &messages, Some(&session_id))
        .expect("a pending new session must project its first message");
    let turns = timeline_conversation_turns(&projected, Some(AgentSessionState::Running), true);
    assert_eq!(turns.len(), 1);
    assert_eq!(
        turns[0].user_row.as_ref().map(|row| row.body.trim()),
        Some("hi")
    );
    assert!(!turns[0].complete);
    assert_eq!(turns[0].started_at_ms, submitted_at_ms);

    // Without the view's session there is no key to look the message up.
    assert!(timeline_with_optimistic_user_messages(&timeline, &messages, None).is_none());

    // A timeline already bound to another session wins the lookup and never
    // receives this session's optimistic row.
    let mut bound_elsewhere = TimelineModel::default();
    bound_elsewhere
        .replace_authoritative(VibexSessionId::parse("session_other").unwrap(), Vec::new());
    assert!(
        timeline_with_optimistic_user_messages(&bound_elsewhere, &messages, Some(&session_id))
            .is_none()
    );
}

/// A refused send keeps its row when the reader sends again.
///
/// The store used to hold one row per session and the next send replaced
/// it, so a message the runtime never accepted vanished from the screen.
/// Nothing authoritative had ever recorded it: the failed submission wrote
/// no `user_message` item and the text lived only in that projection.
#[test]
fn a_refused_message_survives_the_next_send_in_its_session() {
    let session_id = VibexSessionId::parse("session_refused_send").unwrap();
    let row = |key: &str, text: &str, submitted_at_ms: i64| OptimisticUserMessage {
        mentions: Vec::new(),
        session_id: session_id.clone(),
        message_idempotency_key: Some(key.to_string()),
        item_id: TimelineItemId::new(),
        after_sequence: 0,
        submitted_at_ms,
        text: text.to_string(),
        attachments: Vec::new(),
        provenance: vibex_core::MessageProvenance::HumanInput,
    };
    let mut messages = BTreeMap::<String, Vec<OptimisticUserMessage>>::new();
    let install = |messages: &mut BTreeMap<String, Vec<OptimisticUserMessage>>,
                   message: OptimisticUserMessage| {
        messages
            .entry(session_id.as_str().to_string())
            .or_default()
            .push(message);
    };
    install(
        &mut messages,
        row("submission-refused", "the long draft", 10),
    );
    install(
        &mut messages,
        row("submission-second", "a second thought", 20),
    );

    let timeline = TimelineModel::default();
    let projected = timeline_with_optimistic_user_messages(&timeline, &messages, Some(&session_id))
        .expect("both unsent rows project");
    assert_eq!(projected.len(), 2);
    let texts = projected
        .iter()
        .filter_map(|item| match &item.payload {
            TimelinePayload::UserMessage(message) => Some(message.text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        texts,
        ["the long draft", "a second thought"],
        "the earlier refused message stays above the newer one"
    );
    assert!(
        projected[0].sequence < projected[1].sequence,
        "the projection orders them the way they were sent"
    );

    // The authority answers only the second send: that row retires and the
    // refused one keeps standing in the transcript.
    let mut delivered = TimelineModel::default();
    delivered.replace_authoritative(
        session_id.clone(),
        [timeline_item_with_payload(
            &session_id,
            1,
            TimelineSource::User,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "a second thought".into(),
                ..Default::default()
            }),
        )],
    );
    let rows = messages.get(session_id.as_str()).unwrap();
    let confirmed = confirmed_optimistic_rows(&rows.iter().collect::<Vec<_>>(), &delivered);
    assert_eq!(
        confirmed,
        BTreeSet::from([1]),
        "the newest send is the one the authority answered"
    );
    let projected =
        timeline_with_optimistic_user_messages(&delivered, &messages, Some(&session_id))
            .expect("the refused row is still unsent");
    assert_eq!(projected.len(), 2);
    assert_eq!(projected.last().map(|item| item.sequence), Some(2));

    // Two sends of the same words are still two messages: the one
    // authoritative row retires only the send it answered, so the refused
    // copy does not disappear behind its twin.
    let mut twins = BTreeMap::<String, Vec<OptimisticUserMessage>>::new();
    twins.insert(
        session_id.as_str().to_string(),
        vec![
            row("submission-refused", "same words", 10),
            row("submission-retried", "same words", 20),
        ],
    );
    let mut one_answer = TimelineModel::default();
    one_answer.replace_authoritative(
        session_id.clone(),
        [timeline_item_with_payload(
            &session_id,
            1,
            TimelineSource::User,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "same words".into(),
                ..Default::default()
            }),
        )],
    );
    let projected = timeline_with_optimistic_user_messages(&one_answer, &twins, Some(&session_id))
        .expect("one of the two sends is still unsent");
    assert_eq!(
        projected
            .iter()
            .filter(|item| matches!(item.payload, TimelinePayload::UserMessage(_)))
            .count(),
        2,
        "one delivered row must not retire two sends"
    );
}

#[test]
fn title_bar_uses_the_workspace_leaf_name() {
    assert_eq!(workspace_display_name("/home/user/code/vibex"), "vibex");
    assert_eq!(workspace_display_name("/home/user/code/vibex/"), "vibex");
}

/// The project the authority creates for a session that belongs to no
/// project is named after its directory, which is `sessions`. The sidebar
/// says what that row is instead, in the reader's language, and gives it the
/// green sparkle rather than the neutral mark a checkout starts on.
#[test]
fn the_temporary_session_project_is_named_and_drawn_as_what_it_is() {
    let temporary = ProjectRecord {
        id: ProjectId::new(),
        name: "sessions".into(),
        root_path: "/tmp/vibex/sessions".into(),
        created_at_ms: 1,
        updated_at_ms: 1,
    };
    let checkout = ProjectRecord {
        id: ProjectId::new(),
        name: "vibex".into(),
        root_path: "/home/reader/code/vibex".into(),
        created_at_ms: 2,
        updated_at_ms: 2,
    };

    for (locale, expected) in [
        (locale::ResolvedLocale::En, "Temporary session"),
        (locale::ResolvedLocale::ZhCn, "临时会话"),
        (locale::ResolvedLocale::ZhTw, "臨時會話"),
    ] {
        assert_eq!(project_display_name(locale, &temporary), expected);
        assert_eq!(project_display_name(locale, &checkout), "vibex");
    }

    assert_eq!(
        sidebar_project_default_appearance(&temporary),
        SidebarProjectAppearance {
            logo: SidebarProjectLogo::Sparkles,
            color: SidebarProjectLogoColor::Green,
            custom_logo_file: None,
        }
    );
    // An ordinary project keeps the default every checkout has always had,
    // and a directory the reader happens to call `sessions` is ordinary.
    assert_eq!(
        sidebar_project_default_appearance(&checkout),
        SidebarProjectAppearance::default()
    );
    let coincidental = ProjectRecord {
        root_path: "/home/reader/sessions".into(),
        ..temporary.clone()
    };
    assert_eq!(
        sidebar_project_default_appearance(&coincidental),
        SidebarProjectAppearance::default()
    );
}

#[test]
fn title_bar_keeps_windows_controls_outside_the_drag_region() {
    let source = crate::app::app_source();
    let title_bar = source
        .split_once("    fn render_title_bar(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_agent_sidebar("))
        .map(|(body, _)| body)
        .expect("title bar should remain inspectable");
    let content = title_bar
        .find(".child(\n                h_flex()")
        .expect("title-bar content region should exist");
    let drag = title_bar
        .find(".window_control_area(WindowControlArea::Drag)")
        .expect("title-bar drag region should exist");
    let left_controls = title_bar
        .find("WindowControlSide::Left")
        .expect("the left caption cluster should exist");
    let right_controls = title_bar
        .find("WindowControlSide::Right")
        .expect("the right caption cluster should exist");

    // A caption button must never sit inside the drag region, or pressing it
    // would start a window move instead of the caption command.
    assert!(left_controls < content);
    assert!(content < drag);
    assert!(drag < right_controls);
}

#[test]
fn columns_that_must_not_underlap_the_chrome_reserve_its_height() {
    let source = crate::app::app_source();
    let sidebar = source
        .split_once("    fn render_inline_sidebar(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_floating_sidebar("))
        .map(|(body, _)| body)
        .expect("inline sidebar should remain inspectable");
    assert!(sidebar.contains(".pt(px(TITLE_BAR_HEIGHT))"));

    let shell = source
        .split_once("    fn render_shell(")
        .and_then(|(_, tail)| tail.split_once("\nfn localize_network_proxy_error("))
        .map(|(body, _)| body)
        .expect("shell should remain inspectable");
    // Workbench column, editor panel, and right-rail panel each start
    // below the bar; the floating panels anchor below it as well.
    assert!(shell.matches(".pt(px(TITLE_BAR_HEIGHT))").count() >= 3);
    assert!(shell.matches(".top(px(TITLE_BAR_HEIGHT))").count() >= 2);

    let activity_bar = source
        .split_once("    fn render_right_rail_activity_bar(")
        .and_then(|(_, tail)| tail.split_once("\n    fn open_management("))
        .map(|(body, _)| body)
        .expect("activity bar should remain inspectable");
    // The bar clears the floating chrome: its frame starts below it and the
    // strip pads its own first row.
    assert!(activity_bar.contains(".id(\"right-rail-activity-bar-frame\")"));
    assert!(activity_bar.contains(".pt(px(TITLE_BAR_HEIGHT))"));
    assert!(activity_bar.contains(".pt(px(RIGHT_ACTIVITY_BAR_VERTICAL_PADDING))"));
    // Inset right panels float as borderless rounded cards, so the
    // activity bar never draws a vertical divider seam beside them.
    assert!(!activity_bar.contains(".border_l_1()"));
}

#[test]
fn right_panels_render_as_rounded_inset_cards_with_surface_border() {
    let source = crate::app::app_source();
    let frame = source
        .split_once("    fn inset_right_panel_frame(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_right_panel_resize_handle("))
        .map(|(body, _)| body)
        .expect("inset right panel frame should remain inspectable");
    assert!(frame.contains(".rounded(px(RIGHT_PANEL_INSET_RADIUS))"));
    assert!(frame.contains(".overflow_hidden()"));
    assert!(frame.contains("\"right-rail-surface\""));
    assert!(frame.contains(".border_1()"));
    assert!(frame.contains(".border_color(surface)"));
    assert!(frame.contains(".bg(surface)"));

    let shell = source
        .split_once("        let preview_panel =")
        .and_then(|(_, tail)| {
            tail.split_once("\n        h_flex()\n            .id(\"foundation-shell\")")
        })
        .map(|(body, _)| body)
        .expect("right panel shell section should remain inspectable");
    assert!(shell.contains("Self::inset_right_panel_frame("));
    assert!(!shell.contains(".border_l_1()"));
}

#[test]
fn a_server_decorated_window_draws_no_caption_buttons() {
    // Hyprland answers the xdg-decoration negotiation with SERVER_SIDE, so
    // the compositor owns the caption and Vibex must not paint a second one.
    let layout = resolve_window_controls(
        WindowControlPlatform::Linux,
        false,
        Some("appmenu:close"),
        WindowControls::default(),
    );

    assert_eq!(layout, WindowControlLayout::default());
}

#[test]
fn a_client_decorated_window_follows_the_desktop_caption_layout() {
    let layout = resolve_window_controls(
        WindowControlPlatform::Linux,
        true,
        Some("close:minimize,maximize"),
        WindowControls::default(),
    );

    assert_eq!(layout.left, vec![WindowControl::Close]);
    assert_eq!(
        layout.right,
        vec![WindowControl::Minimize, WindowControl::Maximize]
    );
}

#[test]
fn a_client_decorated_window_falls_back_to_the_default_trio() {
    for desktop_layout in [
        None,
        // GTK always publishes `left:right`; anything else is not a layout
        // Vibex can honor.
        Some("minimize,maximize,close"),
    ] {
        let layout = resolve_window_controls(
            WindowControlPlatform::Linux,
            true,
            desktop_layout,
            WindowControls::default(),
        );

        assert_eq!(layout, WindowControlLayout::right_trio());
    }
}

#[test]
fn a_desktop_layout_can_ask_for_no_caption_buttons() {
    // `appmenu:` keeps the desktop's own menu slot and no caption button;
    // drawing a default trio there would second-guess the desktop.
    let layout = resolve_window_controls(
        WindowControlPlatform::Linux,
        true,
        Some("appmenu:"),
        WindowControls::default(),
    );

    assert_eq!(layout, WindowControlLayout::default());
}

#[test]
fn caption_buttons_the_window_cannot_perform_are_dropped() {
    let capabilities = WindowControls {
        minimize: false,
        maximize: false,
        ..WindowControls::default()
    };
    let layout = resolve_window_controls(
        WindowControlPlatform::Linux,
        true,
        Some("close:minimize,maximize,close"),
        capabilities,
    );

    assert_eq!(layout.left, vec![WindowControl::Close]);
    assert_eq!(layout.right, vec![WindowControl::Close]);
}

#[test]
fn macos_and_web_never_draw_caption_buttons() {
    for platform in [WindowControlPlatform::Macos, WindowControlPlatform::Web] {
        let layout = resolve_window_controls(
            platform,
            true,
            Some(":minimize,maximize,close"),
            WindowControls::default(),
        );

        assert_eq!(layout, WindowControlLayout::default());
    }
}

#[test]
fn windows_keeps_its_system_backed_trio_on_the_right() {
    // Windows caption buttons are system hit areas, not decoration to
    // negotiate, so a desktop layout must not move them.
    let layout = resolve_window_controls(
        WindowControlPlatform::Windows,
        false,
        Some("close:"),
        WindowControls::default(),
    );

    assert_eq!(layout, WindowControlLayout::right_trio());
}

#[test]
fn window_controls_surface_matches_floating_sheets_and_frosted_glass() {
    // Windows right caption buttons in FloatingSheets + frosted glass must sit
    // directly on the continuous frosted backdrop without an opaque slab.
    assert_eq!(
        resolve_window_controls_surface(WindowControlSide::Right, true, true, false, true),
        WindowControlsSurface {
            transparent_bg: true,
            frosted: true,
            soft_divider: true,
        }
    );

    // FloatingSheets without frosted glass still exposes the recessed Desk
    // baseplate, so caption buttons stay transparent with standard hover fills.
    assert_eq!(
        resolve_window_controls_surface(WindowControlSide::Right, true, true, false, false),
        WindowControlsSurface {
            transparent_bg: true,
            frosted: false,
            soft_divider: true,
        }
    );

    // Tiled mode keeps the right-hand title bar on the opaque page surface,
    // even when the left sidebar uses frosted glass.
    assert_eq!(
        resolve_window_controls_surface(WindowControlSide::Right, false, true, false, true),
        WindowControlsSurface {
            transparent_bg: false,
            frosted: false,
            soft_divider: false,
        }
    );

    // Left caption buttons over an open frosted sidebar in Tiled mode share
    // the frosted glass surface, while a collapsed sidebar falls back to the
    // opaque title-bar plate.
    assert_eq!(
        resolve_window_controls_surface(WindowControlSide::Left, false, true, false, true),
        WindowControlsSurface {
            transparent_bg: true,
            frosted: true,
            soft_divider: true,
        }
    );
    assert_eq!(
        resolve_window_controls_surface(WindowControlSide::Left, false, false, false, true),
        WindowControlsSurface {
            transparent_bg: false,
            frosted: false,
            soft_divider: false,
        }
    );
}

/// An icon path that is not in the asset bundle resolves to nothing, with no
/// error and no placeholder, so a missing registration would silently drop a
/// caption glyph at runtime.
#[test]
fn every_caption_button_icon_is_bundled() {
    use gpui::AssetSource as _;
    use gpui_kit_assets::IconNamed as _;

    let assets = crate::assets::VibexAssets;
    for control in [
        WindowControl::Minimize,
        WindowControl::Maximize,
        WindowControl::Close,
    ] {
        for maximized in [false, true] {
            let path = window_control_icon(control, maximized).path();
            assert!(
                assets
                    .load(path.as_ref())
                    .expect("asset lookup should not fail")
                    .is_some(),
                "caption button {control:?} asks for {path}, which is not in the asset bundle"
            );
        }
    }
}

/// The IM channels row draws its icon by asset path, and an unregistered
/// path resolves to nothing without an error, so the registration is what
/// the row depends on.
#[test]
fn the_im_channels_settings_row_icon_is_bundled() {
    use gpui::AssetSource as _;

    const ICON_PATH: &str = "icons/vibex/chat-circle.svg";
    let assets = crate::assets::VibexAssets;
    assert!(
        assets
            .load(ICON_PATH)
            .expect("asset lookup should not fail")
            .is_some(),
        "{ICON_PATH} is not in the asset bundle"
    );
}

/// Every settings navigation icon — both bundled desktop SVG paths and
/// inline NSH SVG icons in `vibex-settings-ui` — must resolve cleanly.
#[test]
fn every_settings_navigation_icon_is_bundled() {
    use gpui::AssetSource as _;
    use gpui_component::IconNamed as _;

    let assets = crate::assets::VibexAssets;
    let search_icon = IconName::Search.path();
    assert!(
        assets
            .load(search_icon.as_ref())
            .expect("asset lookup should not fail")
            .is_some(),
        "settings search icon {search_icon} is not in the asset bundle"
    );

    let settings_nsh_icons = include_str!("../../../../../crates/vibex-settings-ui/src/icons.rs");
    let shared_nsh_icons = include_str!("../../../../../crates/vibex-nsh-ui/src/icons.rs");
    let nsh_lib = include_str!("../../../../../crates/vibex-settings-ui/src/lib.rs");
    let sections = [
        (SettingsSection::General, IconName::Settings2.path()),
        (SettingsSection::Appearance, IconName::Palette.path()),
        (
            SettingsSection::Layout,
            "icons/vibex/sidebar-left.svg".into(),
        ),
        (
            SettingsSection::Shortcuts,
            "icons/vibex/keyboard.svg".into(),
        ),
        (SettingsSection::Workbench, IconName::LayoutDashboard.path()),
        (SettingsSection::Session, IconName::Bot.path()),
        (SettingsSection::Archived, "icons/vibex/archive.svg".into()),
        (SettingsSection::HelperAi, "icons/vibex/sparkles.svg".into()),
        (SettingsSection::Bot, IconName::Bot.path()),
        (
            SettingsSection::RepoHub,
            "icons/vibex/git-branch.svg".into(),
        ),
        (SettingsSection::Terminal, IconName::SquareTerminal.path()),
        (SettingsSection::Browser, IconName::Globe.path()),
        (SettingsSection::Computer, "icons/vibex/monitor.svg".into()),
        (SettingsSection::Phone, "icons/vibex/smartphone.svg".into()),
        (
            SettingsSection::ComputeWorkers,
            "icons/vibex/layers.svg".into(),
        ),
        (SettingsSection::Connections, IconName::Network.path()),
        (
            SettingsSection::OperatorAccess,
            IconName::ExternalLink.path(),
        ),
        (
            SettingsSection::Channels,
            "icons/vibex/chat-circle.svg".into(),
        ),
        (SettingsSection::Data, IconName::HardDrive.path()),
        (SettingsSection::Developer, IconName::Cpu.path()),
        (SettingsSection::About, IconName::Info.path()),
    ];
    for (section, path) in sections {
        let bytes = assets
            .load(path.as_ref())
            .expect("asset lookup should not fail")
            .unwrap_or_else(|| {
                panic!(
                    "settings navigation section {section:?} asks for {path}, which is not in the asset bundle"
                )
            });
        assert!(
            !bytes.is_empty(),
            "settings navigation section {section:?} icon {path} should not be empty"
        );
        assert!(
            nsh_lib.contains(&format!("SettingsSection::{section:?}")),
            "NSH settings navigation must include SettingsSection::{section:?}"
        );
    }
    assert!(settings_nsh_icons.contains("pub use vibex_nsh_ui::icons::*;"));
    assert!(shared_nsh_icons.contains("ImageSrc::svg_markup("));
}

/// `Popover` toggles its panel from a mouse-down handler that also stops
/// propagation, and it applies the trigger's selected state itself. A
/// `click` handler on the trigger fires on mouse-up and toggled the panel
/// straight back closed, which looked like a panel that flashed open and
/// vanished.
#[test]
fn the_runtime_manager_trigger_leaves_toggling_to_the_popover() {
    let source = crate::app::app_source();
    let trigger = source
        .split_once("    fn render_runtime_manager_trigger(")
        .and_then(|(_, tail)| tail.split_once("\n    fn "))
        .map(|(body, _)| body)
        .expect("the runtime manager trigger should remain inspectable");
    assert!(
        !trigger.contains(".on_click("),
        "the popover owns the toggle; a click handler here closes the panel on mouse-up"
    );
    assert!(
        trigger.contains(".on_open_change("),
        "the panel's open state must be recorded from the popover callback"
    );
}

/// The NSH Runtime Manager renders its own scroll containers inside an
/// animated floating popover shell, and all legacy GPUI-kit list/detail
/// renderers have been completely removed.
#[test]
fn the_runtime_manager_scrolls_without_the_size_full_wrapper() {
    let source = crate::app::app_source();
    let panel = source
        .split_once("    fn render_runtime_manager_panel(")
        .and_then(|(_, tail)| tail.split_once("\n    fn build_runtime_manager_snapshot("))
        .map(|(body, _)| body)
        .expect("the runtime manager panel should remain inspectable");
    assert!(panel.contains("self.ensure_runtime_manager_nsh(window, cx)"));
    assert!(!panel.contains(".overflow_y_scrollbar()"));
    assert!(
        panel.contains("runtime_menu_motion("),
        "runtime manager popover should animate open/close transitions"
    );
    for legacy in [
        concat!("fn render_runtime_manager_", "list("),
        concat!("fn render_runtime_", "row("),
        concat!("fn render_runtime_manager_", "detail("),
        concat!("fn render_macos_", "lifecycle("),
        concat!("fn render_runtime_upgrade_", "policy("),
        concat!("fn render_runtime_upgrade_", "confirmation("),
        concat!("fn render_runtime_uninstall_", "confirmation("),
        concat!("fn render_runtime_remove_", "confirmation("),
        concat!("fn divider_", "lane("),
        concat!("fn runtime_detail_", "row("),
        concat!("fn runtime_tech_detail_", "row("),
    ] {
        assert!(
            !source.contains(legacy),
            "legacy GPUI-kit runtime manager implementation must be removed ({legacy})"
        );
    }
}

/// The panel's header carries one help action that opens the self-hosted
/// runtime documentation, where the runtimes this panel manages are set up.
#[test]
fn the_runtime_manager_header_links_to_the_self_hosted_docs() {
    let source = crate::app::app_source();
    let handler = source
        .split_once("    fn handle_runtime_manager_command(")
        .and_then(|(_, tail)| tail.split_once("\n    fn set_ssh_upgrade_policy("))
        .map(|(body, _)| body)
        .expect("the runtime manager command handler should remain inspectable");
    assert!(handler.contains("RuntimeManagerCommand::OpenDocs"));
    assert!(
        handler.contains("DOCS_SELF_HOSTED_SERVER_URL"),
        "the help glyph must open the self-hosted runtime page"
    );
}

/// Remote instances are paired in Settings now. The panel is a switcher: it
/// lists what the settings page already paired, and its one add action
/// hands the operator to that page instead of keeping a second pairing form
/// behind the title bar.
#[test]
fn the_runtime_manager_switches_paired_instances_and_defers_adding_to_settings() {
    let source = crate::app::app_source();
    let snapshot = source
        .split_once("    fn build_runtime_manager_snapshot(")
        .and_then(|(_, tail)| tail.split_once("\n    fn build_runtime_detail_snapshot("))
        .map(|(body, _)| body)
        .expect("the runtime manager snapshot builder should remain inspectable");
    let handler = source
        .split_once("    fn handle_runtime_manager_command(")
        .and_then(|(_, tail)| tail.split_once("\n    fn set_ssh_upgrade_policy("))
        .map(|(body, _)| body)
        .expect("the runtime manager command handler should remain inspectable");
    for stale in [
        "Pairing code",
        "Connection string",
        concat!("runtime-add-", "submit"),
        "Add runtime service",
    ] {
        assert!(
            !snapshot.contains(stale),
            "the switcher must not carry the retired pairing form ({stale})"
        );
    }
    assert!(
        snapshot.contains(".runtime_registry") && snapshot.contains(".runtimes"),
        "the switcher lists the paired instances"
    );
    assert!(handler.contains("RuntimeManagerCommand::OpenAddSettings"));
    assert!(handler.contains("open_remote_instances_settings"));

    let opener = source
        .split_once("    fn open_remote_instances_settings(")
        .and_then(|(_, tail)| tail.split_once("\n    }\n"))
        .map(|(body, _)| body)
        .expect("the settings hand-off should remain inspectable");
    assert!(opener.contains("close_runtime_manager(cx)"));
    assert!(
        opener.contains("SettingsSection::Connections"),
        "the add action must open Settings -> Remote instances"
    );
    // The retired pieces are spelled in halves so these assertions cannot
    // match their own literals.
    assert!(!source.contains(concat!("fn render_runtime_manager", "_add(")));
    assert!(!source.contains(concat!("RuntimeManagerStage::", "Add")));
    assert!(!source.contains(concat!("claim_remote_", "pairing_")));
    assert!(!source.contains(concat!("runtime_add_", "tab")));
    assert!(!source.contains(concat!("runtime-add-", "submit")));
}

/// The instance switcher lives at the top of the left sidebar and opens a
/// compact NSH popover anchored `TopLeft`, leaving the top title bar free
/// of duplicate runtime buttons. Opening via keyboard shortcut reveals a
/// collapsed sidebar so the anchored popover is always visible.
#[test]
fn instance_switcher_lives_in_sidebar_and_leaves_title_bar_clear() {
    let source = crate::app::app_source();
    let title_bar = source
        .split_once("    fn render_title_bar(")
        .and_then(|(_, tail)| tail.split_once("\n    fn build_title_session_menu("))
        .map(|(body, _)| body)
        .expect("title bar should remain inspectable");
    assert!(
        !title_bar.contains("runtime-manager-hover"),
        "the title bar must not keep a duplicate runtime manager button"
    );
    assert!(
        !title_bar.contains("render_runtime_manager_trigger"),
        "the title bar must not render the runtime manager trigger"
    );

    let sidebar = source
        .split_once("    fn render_agent_sidebar(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_project("))
        .map(|(body, _)| body)
        .expect("sidebar renderer should remain inspectable");
    let switcher_pos = sidebar
        .find("self.render_sidebar_instance_switcher(window, cx)")
        .expect("the sidebar must mount the instance switcher at top_nav");
    let new_session_pos = sidebar
        .find("Button::new(\"sidebar-new-session\")")
        .expect("the sidebar must still render the new-session button");
    assert!(
        switcher_pos < new_session_pos,
        "the instance switcher belongs above New Session at the top of the sidebar"
    );
    assert!(
        !sidebar.contains("sidebar-new-session-target-menu"),
        "the sidebar New Session row must not keep a duplicate target-instance dropdown"
    );

    let switcher = source
        .split_once("    fn render_sidebar_instance_switcher(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_manager_trigger("))
        .map(|(body, _)| body)
        .expect("sidebar instance switcher should remain inspectable");
    assert!(
        !switcher.contains("sidebar-add-instance"),
        "the sidebar instance switcher must span full width without a trailing + button"
    );

    let trigger = source
        .split_once("    fn render_runtime_manager_trigger(")
        .and_then(|(_, tail)| tail.split_once("\n    fn "))
        .map(|(body, _)| body)
        .expect("the runtime manager trigger should remain inspectable");
    assert!(
        trigger.contains(".anchor(Anchor::TopLeft)"),
        "the sidebar instance switcher popover must anchor TopLeft"
    );
    assert!(
        trigger.contains(".when(is_abnormal, |this| {\n                this.border_1()")
            && trigger.contains(".when(!is_abnormal, |this| {\n                this.icon(")
            && trigger.contains("SIDEBAR_TOP_NAV_HOVER_TRACK"),
        "normal state must render borderless without a leading status dot and align with sidebar top-nav links"
    );

    let open = source
        .split_once("    fn open_runtime_manager(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Opens the capability panel"))
        .map(|(body, _)| body)
        .expect("open_runtime_manager should remain inspectable");
    assert!(
        open.contains("self.ui_state.workbench.sidebar_visible = true;"),
        "opening the switcher via shortcut must reveal a collapsed sidebar"
    );
}

#[test]
fn runtime_shortcut_digit_maps_local_and_remotes_cleanly() {
    let remotes = ["ssh-prod", "ssh-gpu", "wsl-ubuntu"];
    assert_eq!(
        runtime_shortcut_target_id_for_ids(1, remotes.iter().copied()),
        Some(LOCAL_RUNTIME_ID.to_string())
    );
    assert_eq!(
        runtime_shortcut_target_id_for_ids(2, remotes.iter().copied()),
        Some("ssh-prod".to_string())
    );
    assert_eq!(
        runtime_shortcut_target_id_for_ids(3, remotes.iter().copied()),
        Some("ssh-gpu".to_string())
    );
    assert_eq!(
        runtime_shortcut_target_id_for_ids(4, remotes.iter().copied()),
        Some("wsl-ubuntu".to_string())
    );
    assert_eq!(
        runtime_shortcut_target_id_for_ids(5, remotes.iter().copied()),
        None
    );
    assert_eq!(
        runtime_shortcut_target_id_for_ids(0, remotes.iter().copied()),
        None
    );
}

#[test]
fn phase2_runtime_pool_enables_instant_swap_silent_bg_conflict_and_esc_cancel() {
    let source = crate::app::app_source();

    let switch_fn = source
        .split_once("    fn switch_to_runtime(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Records which runtime"))
        .map(|(body, _)| body)
        .expect("switch_to_runtime should remain inspectable");
    assert!(
        switch_fn.contains("self.runtime_pool.online_client(&id)"),
        "switching to an online pooled remote must swap immediately without reconnecting"
    );
    assert!(
        switch_fn.contains("self.runtime_pool.pending_home_conflict(&id)"),
        "clicking a NeedsAttention remote must open the SSH home-conflict dialog on demand"
    );

    let disconnect_fn = source
        .split_once("    fn disconnect_remote_client(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Makes the embedded runtime"))
        .map(|(body, _)| body)
        .expect("disconnect_remote_client should remain inspectable");
    assert!(
        disconnect_fn.contains("!self.runtime_pool.has_online_client(&client.runtime_id)"),
        "detaching focal remote_client must keep pooled background connections alive"
    );

    let bg_connect_fn = source
        .split_once("    fn connect_pooled_runtime_in_background(")
        .and_then(|(_, tail)| tail.split_once("\n    fn finish_pooled_connect_success("))
        .map(|(body, _)| body)
        .expect("connect_pooled_runtime_in_background should remain inspectable");
    assert!(
        bg_connect_fn.contains("mark_needs_attention")
            && !bg_connect_fn.contains("open_ssh_home_conflict_dialog"),
        "background startup auto-connect must mark SSH home conflicts silently without popping modals"
    );

    let cmd_fn = source
        .split_once("    fn handle_runtime_manager_command(")
        .and_then(|(_, tail)| tail.split_once("\n    fn set_ssh_upgrade_policy("))
        .map(|(body, _)| body)
        .expect("handle_runtime_manager_command should remain inspectable");
    assert!(cmd_fn.contains("RuntimeManagerCommand::ReconnectRuntime"));
    assert!(cmd_fn.contains("RuntimeManagerCommand::DisconnectRuntime"));
    assert!(cmd_fn.contains("RuntimeManagerCommand::SetAutoConnect"));

    assert!(
        source.contains("this.cancel_pending_runtime_switch(cx);"),
        "pressing Esc during an in-flight switch must cancel the pending switch cleanly"
    );
}

#[test]
fn settings_connection_cancel_and_disconnect_stop_pooled_runtime_attempts() {
    let source = crate::app::app_source();

    let cancel_fn = source
        .split_once("    fn cancel_remote_runtime_switch(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Queues a saved profile"))
        .map(|(body, _)| body)
        .expect("cancel_remote_runtime_switch should remain inspectable");
    assert!(
        cancel_fn.contains("self.disconnect_pooled_runtime("),
        "cancelling a connecting remote must also pause and stop pooled background connect/reconnect loops"
    );
    assert!(
        cancel_fn.contains("is_connecting_or_reconnecting"),
        "cancelling must detect Connecting and Reconnecting states in runtime_pool"
    );

    let disconnect_row_fn = source
        .split_once("    fn disconnect_connection_row(")
        .and_then(|(_, tail)| tail.split_once("\n    // -----------------------------------------------------------------------\n    // Archived domain helpers"))
        .map(|(body, _)| body)
        .expect("disconnect_connection_row should remain inspectable");
    assert!(
        disconnect_row_fn.contains("workbench.cancel_remote_runtime_switch(&runtime_id, cx)"),
        "clicking Cancel on a connecting row must cancel both foreground switches and pooled background attempts"
    );
    assert!(
        disconnect_row_fn.contains("workbench.disconnect_pooled_runtime(runtime_id, cx)"),
        "clicking Disconnect on a connected row must pause/disconnect that pooled runtime"
    );
}

#[test]
fn phase3_aggregated_sidebar_wires_scopes_cross_machine_attention_and_scoped_sections() {
    let source = crate::app::app_source();

    let cmd_fn = source
        .split_once("    fn handle_runtime_manager_command(")
        .and_then(|(_, tail)| tail.split_once("\n    fn set_ssh_upgrade_policy("))
        .map(|(body, _)| body)
        .expect("handle_runtime_manager_command should remain inspectable");
    assert!(cmd_fn.contains("RuntimeManagerCommand::SetScopeAll"));
    assert!(cmd_fn.contains("RuntimeManagerCommand::SetScopeOnline"));
    assert!(cmd_fn.contains("self.select_single_runtime_scope(id, cx);"));

    let scope_fn = source
        .split_once("    fn set_sidebar_runtime_scope(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Selects a single runtime scope"))
        .map(|(body, _)| body)
        .expect("set_sidebar_runtime_scope should remain inspectable");
    assert!(
        !scope_fn.contains("switch_to_runtime"),
        "switching sidebar scope to All/Online must not disturb the active focal authority"
    );

    assert!(source.contains("fn render_aggregated_sidebar_content("));
    assert!(source.contains("struct SidebarRuntimeSectionDrag"));
    assert!(source.contains("fn select_scoped_session("));
    assert!(source.contains("fn open_new_session_on_runtime("));
    assert!(source.contains("pending_scoped_session_focus"));
    assert!(source.contains("pending_scoped_new_session_runtime"));
    assert!(source.contains("local_sidebar_pump_task"));
    assert!(source.contains("resolve_runtime_shortcut("));
    assert!(source.contains("item.show_host_pill()"));
}

#[test]
fn phase4_three_tier_config_scope_picker_and_cross_instance_search() {
    // Exhaustive check of all 20 SettingsSection variants: 9 ClientLocal + 11 InstanceScoped.
    let client_local = [
        SettingsSection::General,
        SettingsSection::Appearance,
        SettingsSection::Layout,
        SettingsSection::Workbench,
        SettingsSection::Bot,
        SettingsSection::RepoHub,
        SettingsSection::Connections,
        SettingsSection::Speech,
        SettingsSection::Shortcuts,
        SettingsSection::Developer,
        SettingsSection::About,
    ];
    let instance_scoped = [
        SettingsSection::OperatorAccess,
        SettingsSection::Channels,
        SettingsSection::Session,
        SettingsSection::Archived,
        SettingsSection::HelperAi,
        SettingsSection::Terminal,
        SettingsSection::Browser,
        SettingsSection::Computer,
        SettingsSection::Phone,
        SettingsSection::ComputeWorkers,
        SettingsSection::Data,
    ];
    for section in client_local {
        assert_eq!(section.scope_tier(), ConfigScopeTier::ClientLocal);
    }
    for section in instance_scoped {
        assert_eq!(section.scope_tier(), ConfigScopeTier::InstanceScoped);
    }

    let source = crate::app::app_source();
    assert!(source.contains("fn select_config_target_runtime("));
    assert!(source.contains("fn sync_config_target_views("));
    assert!(source.contains("fn sync_usage_view_backends("));
    assert!(source.contains("fn render_instance_scope_picker_bar("));
    assert!(source.contains("fn render_instance_offline_card("));
    assert!(source.contains("fn render_usage_runtime_filter_bar("));
    assert!(source.contains("GlobalSearchCommand::SelectHostFilter"));
    assert!(source.contains("parse_global_search_host_filter("));

    // Selecting a config target must NEVER steal focal authority via switch_to_runtime.
    let select_fn = source
        .split_once("    fn select_config_target_runtime(")
        .and_then(|(_, tail)| tail.split_once("\n    fn connect_config_target_runtime("))
        .map(|(body, _)| body)
        .expect("select_config_target_runtime should remain inspectable");
    assert!(
        !select_fn.contains("switch_to_runtime"),
        "switching in-page configuration target must not disturb active_authority_id"
    );
}

#[test]
fn multi_instance_sidebar_tabs_locate_search_and_history_stay_in_sync() {
    let source = crate::app::app_source();

    let locator = source
        .split_once("    fn locate_selected_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn toggle_sidebar_hierarchy_mode("))
        .map(|(body, _)| body)
        .expect("locate_selected_session should remain inspectable");
    assert!(
        locator.contains("self.reveal_runtime_in_sidebar("),
        "locate button must switch instance tab, expand collapsed runtime section, and align scope"
    );

    let palette_activate = source
        .split_once("    fn activate_command_palette_session(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Opens Settings on a matched entry"))
        .map(|(body, _)| body)
        .expect("activate_command_palette_session should remain inspectable");
    assert!(
        palette_activate.contains("self.select_scoped_session_with_options("),
        "cross-instance global search must switch runtime and reveal the session in the sidebar"
    );
    assert!(
        palette_activate.contains("self.locate_selected_session(window, cx);"),
        "same-instance global search must also switch back from another instance tab and reveal the session"
    );

    let tabs_fn = source
        .split_once("    fn render_aggregated_instance_tabs(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Renders the body of one instance"))
        .map(|(body, _)| body)
        .expect("render_aggregated_instance_tabs should remain inspectable");
    assert!(
        tabs_fn.contains("self.sidebar_selected_instance_tab_anchor.clone()"),
        "instance tab strip must attach a scroll anchor to the selected tab"
    );

    let route_fn = source
        .split_once("    fn apply_workbench_route(")
        .and_then(|(_, tail)| tail.split_once("\n    fn navigate_back("))
        .map(|(body, _)| body)
        .expect("apply_workbench_route should remain inspectable");
    assert!(
        route_fn.contains("route.runtime_id"),
        "back/forward navigation must follow cross-instance routes"
    );

    let notif_fn = source
        .split_once("    pub(crate) fn focus_session_from_notification(")
        .and_then(|(_, tail)| tail.split_once("\n    fn clear_child_agent_context("))
        .map(|(body, _)| body)
        .expect("focus_session_from_notification should remain inspectable");
    assert!(
        notif_fn.contains("self.select_scoped_session_with_options("),
        "clicking a notification for another instance's session must switch instances and reveal it"
    );
}

#[test]
fn mirrored_sessions_honor_auto_continue_live_state_and_refresh_on_session_events() {
    let source = crate::app::app_source();
    let sidebar_store_source = include_str!("../../sidebar_store.rs");

    let prod_source = source
        .split_once("\n#[cfg(test)]")
        .map(|(head, _)| head)
        .unwrap_or(source);
    assert!(
        !prod_source.contains("fn render_mirrored_session("),
        "mirrored sessions now render through the unified render_sidebar_session pipeline"
    );
    let session_fn = source
        .split_once("    fn render_sidebar_session(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Remote twin of [`Self::attach_event_stream`]")
                .or_else(|| tail.split_once("\n    fn render_"))
        })
        .map(|(body, _)| body)
        .expect("render_sidebar_session should remain inspectable");
    assert!(
        session_fn.contains("rt.session_auto_continue_enabled("),
        "unified session rows must read auto_continue_enabled from SidebarRuntimeRenderContext so non-focal runtimes match focal status color"
    );
    assert!(
        session_fn.contains("rt.session_auto_continue_paused("),
        "unified session rows must read auto_continue_paused from SidebarRuntimeRenderContext"
    );
    assert!(
        sidebar_store_source.contains("self.org_view.auto_continue_session_ids")
            && sidebar_store_source.contains(".auto_continue_session_overrides"),
        "SidebarRuntimeRenderContext must delegate non-focal auto_continue_enabled to org_view"
    );
    assert!(
        sidebar_store_source.contains(".auto_continue_paused_session_ids"),
        "SidebarRuntimeRenderContext must delegate non-focal auto_continue_paused to org_view"
    );

    let mirror_pump = source
        .split_once("    fn ensure_pooled_sidebar_pump(")
        .and_then(|(_, tail)| tail.split_once("\n    fn schedule_sidebar_mirror_flush("))
        .map(|(body, _)| body)
        .expect("ensure_pooled_sidebar_pump should remain inspectable");
    assert!(
        mirror_pump.contains("backend_event_invalidates_sidebar_mirror(&event)"),
        "remote sidebar mirror pump must refresh on session state updates, not only ProjectionInvalidated(Sidebar)"
    );

    let sid = VibexSessionId::parse("session_1").expect("session id");
    assert!(backend_event_invalidates_sidebar_mirror(
        &BackendEvent::ProjectionInvalidated(BackendProjection::Sidebar)
    ));
    assert!(backend_event_invalidates_sidebar_mirror(
        &BackendEvent::SessionInterrupted(sid.clone())
    ));
    assert!(backend_event_invalidates_sidebar_mirror(
        &BackendEvent::SessionsRemoved(vec![sid])
    ));
    assert!(!backend_event_invalidates_sidebar_mirror(
        &BackendEvent::ProjectionInvalidated(BackendProjection::Git)
    ));

    let mirror_invalidator = source
        .split_once("fn backend_event_invalidates_sidebar_mirror(")
        .and_then(|(_, tail)| tail.split_once("\n/// Whether a backend event says"))
        .map(|(body, _)| body)
        .expect("backend_event_invalidates_sidebar_mirror should remain inspectable");
    assert!(mirror_invalidator.contains("BackendEvent::SessionUpdated(_)"));
    assert!(mirror_invalidator.contains("BackendEvent::SessionsRemoved(_)"));
    assert!(mirror_invalidator.contains("BackendEvent::SessionInterrupted(_)"));
    assert!(mirror_invalidator.contains("BackendEvent::Lagged"));

    let status_column = source
        .split_once("    fn render_sidebar_status_column(")
        .and_then(|(_, tail)| tail.split_once("\n    #[allow(clippy::too_many_arguments)]"))
        .map(|(body, _)| body)
        .expect("render_sidebar_status_column should remain inspectable");
    assert!(
        status_column.contains("let has_unread_completion = has_unread_completion"),
        "live running/initializing/needs-input/error states must take precedence over stale unread completion dots"
    );
}

#[test]
fn instance_list_popover_width_tracks_trigger_box_and_unread_counts_sync_with_live_state() {
    assert_eq!(
        runtime_manager_list_panel_width(Some(368.0), 400.0, false),
        368.0
    );
    assert_eq!(
        runtime_manager_list_panel_width(Some(248.0), 280.0, false),
        248.0
    );
    assert_eq!(
        runtime_manager_list_panel_width(Some(180.0), 256.0, true),
        RUNTIME_MANAGER_SWITCHER_MIN_WIDTH
    );
    assert_eq!(runtime_manager_list_panel_width(None, 360.0, false), 327.0);
    assert_eq!(runtime_manager_list_panel_width(None, 360.0, true), 285.0);

    let source = crate::app::app_source();
    let trigger = source
        .split_once("    fn render_runtime_manager_trigger(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_manager_panel("))
        .map(|(body, _)| body)
        .expect("render_runtime_manager_trigger should remain inspectable");
    assert!(
        trigger.contains(".on_children_prepainted("),
        "trigger wrapper must measure the trigger box width so the instance list popover stays aligned"
    );
    assert!(
        trigger.contains("runtime_manager_trigger_width"),
        "trigger prepaint must store the measured trigger width"
    );

    let panel = source
        .split_once("    fn render_runtime_manager_panel(")
        .and_then(|(_, tail)| tail.split_once("\n    fn build_runtime_manager_snapshot("))
        .map(|(body, _)| body)
        .expect("render_runtime_manager_panel should remain inspectable");
    assert!(
        panel.contains("runtime_manager_list_panel_width("),
        "runtime manager panel width must follow the sidebar trigger box width"
    );

    let unread_count = source
        .split_once("    pub(super) fn projects_unread_count(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Raises the unread mark"))
        .map(|(body, _)| body)
        .expect("projects_unread_count should remain inspectable");
    assert!(
        unread_count.contains("session_display_state_suppresses_unread("),
        "projects_unread_count must exclude sessions that are actively running, waiting, or failed"
    );
    assert!(
        unread_count.contains("self.sidebar_mirrors.get("),
        "projects_unread_count must include visible mirrored runtimes in multi-instance scopes"
    );

    assert!(session_display_state_suppresses_unread(
        AgentSessionState::Running
    ));
    assert!(session_display_state_suppresses_unread(
        AgentSessionState::Initializing
    ));
    assert!(session_display_state_suppresses_unread(
        AgentSessionState::NeedsInput
    ));
    assert!(session_display_state_suppresses_unread(
        AgentSessionState::Error
    ));
    assert!(!session_display_state_suppresses_unread(
        AgentSessionState::Idle
    ));
}

#[test]
fn instance_tabs_and_grouped_sections_support_drag_reordering() {
    let ordered = vec![
        "local".to_string(),
        "dev-home".to_string(),
        "txy".to_string(),
    ];

    // Self-drop is always ignored.
    assert_eq!(
        resolve_runtime_drop_target(&ordered, "local", "local", false, true),
        None
    );
    // Adjacent neighbor: dragging `local` onto the left/top half of `dev-home`
    // flips to `after = true` when flip is allowed (header / tab), and is a no-op
    // when flip is disabled (expanded body / trailing spacer).
    assert_eq!(
        resolve_runtime_drop_target(&ordered, "local", "dev-home", false, true),
        Some(SidebarRuntimeDropTarget {
            runtime_id: "dev-home".to_string(),
            after: true,
        })
    );
    assert_eq!(
        resolve_runtime_drop_target(&ordered, "local", "dev-home", false, false),
        None
    );
    // Non-adjacent target preserves explicit before vs after insertion slots.
    assert_eq!(
        resolve_runtime_drop_target(&ordered, "local", "txy", false, true),
        Some(SidebarRuntimeDropTarget {
            runtime_id: "txy".to_string(),
            after: false,
        })
    );
    assert_eq!(
        resolve_runtime_drop_target(&ordered, "local", "txy", true, true),
        Some(SidebarRuntimeDropTarget {
            runtime_id: "txy".to_string(),
            after: true,
        })
    );
    assert_eq!(
        resolve_runtime_drop_target(&ordered, "txy", "local", false, true),
        Some(SidebarRuntimeDropTarget {
            runtime_id: "local".to_string(),
            after: false,
        })
    );
    assert_eq!(
        resolve_runtime_drop_target(&ordered, "txy", "local", true, true),
        Some(SidebarRuntimeDropTarget {
            runtime_id: "local".to_string(),
            after: true,
        })
    );
    // Trailing drop zone after last item only activates for non-last dragged items.
    assert_eq!(
        resolve_runtime_drop_target(&ordered, "txy", "txy", true, false),
        None
    );
    assert_eq!(
        resolve_runtime_drop_target(&ordered, "dev-home", "txy", true, false),
        Some(SidebarRuntimeDropTarget {
            runtime_id: "txy".to_string(),
            after: true,
        })
    );

    let source = crate::app::app_source();
    let tabs_fn = source
        .split_once("    fn render_aggregated_instance_tabs(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Renders the body of one instance"))
        .map(|(body, _)| body)
        .expect("render_aggregated_instance_tabs should remain inspectable");
    assert!(tabs_fn.contains(".on_drag("));
    assert!(tabs_fn.contains(".on_drag_move("));
    assert!(tabs_fn.contains(".on_drop("));
    assert!(tabs_fn.contains("resolve_runtime_drop_target("));
    assert!(tabs_fn.contains("finish_sidebar_runtime_drag("));
    assert!(tabs_fn.contains("agg-tab-trailing-drop"));
    assert!(
        tabs_fn.contains("aggregated_instance_tab_abnormal_state("),
        "instance tabs must only render a leading status dot when the runtime state is abnormal"
    );
    assert!(
        !tabs_fn.contains("section.total_session_count"),
        "instance tabs must omit the trailing total session count"
    );
    assert_eq!(
        aggregated_instance_tab_abnormal_state(RuntimeStatePresentation::Ready, true, false, false,),
        None
    );
    assert_eq!(
        aggregated_instance_tab_abnormal_state(
            RuntimeStatePresentation::Offline,
            false,
            false,
            false,
        ),
        Some(RuntimeStatePresentation::Offline)
    );
    assert_eq!(
        aggregated_instance_tab_abnormal_state(
            RuntimeStatePresentation::Reconnecting,
            false,
            true,
            false,
        ),
        Some(RuntimeStatePresentation::Reconnecting)
    );
    assert_eq!(
        aggregated_instance_tab_abnormal_state(RuntimeStatePresentation::Ready, true, false, true,),
        Some(RuntimeStatePresentation::NeedsAttention)
    );

    let grouped_fn = source
        .split_once("    fn render_aggregated_sidebar_content(")
        .and_then(|(_, tail)| {
            tail.split_once(
                "\n    #[allow(clippy::too_many_arguments)]\n    fn build_aggregated_runtime_menu(",
            )
        })
        .map(|(body, _)| body)
        .expect("render_aggregated_sidebar_content should remain inspectable");
    assert!(grouped_fn.contains(".on_drag("));
    assert!(grouped_fn.contains("resolve_runtime_drop_target("));
    assert!(grouped_fn.contains("finish_sidebar_runtime_drag("));
    assert!(grouped_fn.contains("cx.has_active_drag()"));
    assert!(
        grouped_fn.contains("section.total_session_count"),
        "grouped layout must retain its existing session count pill"
    );
}

#[test]
fn instance_tabs_remember_and_restore_scroll_offset_per_runtime() {
    assert_eq!(normalize_sidebar_scroll_offset_y(px(-320.0)), px(-320.0));
    assert_eq!(normalize_sidebar_scroll_offset_y(px(0.0)), px(0.0));
    assert_eq!(normalize_sidebar_scroll_offset_y(px(28.0)), px(0.0));
    assert_eq!(normalize_sidebar_scroll_offset_y(px(f32::NAN)), px(0.0));

    assert_eq!(
        clamp_sidebar_scroll_offset_y(px(-600.0), px(1200.0)),
        px(-600.0)
    );
    assert_eq!(
        clamp_sidebar_scroll_offset_y(px(-600.0), px(240.0)),
        px(-240.0)
    );
    assert_eq!(clamp_sidebar_scroll_offset_y(px(-600.0), px(0.0)), px(0.0));
    assert_eq!(
        clamp_sidebar_scroll_offset_y(px(-600.0), px(-40.0)),
        px(0.0)
    );
    assert_eq!(clamp_sidebar_scroll_offset_y(px(40.0), px(800.0)), px(0.0));

    let source = crate::app::app_source();

    let tabs_fn = source
        .split_once("    fn render_aggregated_instance_tabs(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Renders the body of one instance"))
        .map(|(body, _)| body)
        .expect("render_aggregated_instance_tabs should remain inspectable");
    assert!(
        tabs_fn.contains("this.select_sidebar_instance_tab(&click_rt_id, true, cx);"),
        "clicking an instance tab must route through select_sidebar_instance_tab to save/restore scroll offsets"
    );

    let sync_fn = source
        .split_once("    fn sync_sidebar_tab_to_runtime(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Makes `runtime_id`'s section visible"))
        .map(|(body, _)| body)
        .expect("sync_sidebar_tab_to_runtime should remain inspectable");
    assert!(sync_fn.contains("self.save_current_sidebar_instance_tab_scroll_offset();"));
    assert!(sync_fn.contains("self.restore_sidebar_instance_tab_scroll_offset(target);"));

    let locator = source
        .split_once("    fn locate_selected_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn toggle_sidebar_hierarchy_mode("))
        .map(|(body, _)| body)
        .expect("locate_selected_session should remain inspectable");
    assert!(
        locator.contains("self.cancel_pending_sidebar_instance_tab_scroll_restore();"),
        "explicit locate-to-session must cancel any pending tab scroll restore"
    );

    let aggregated_fn = source
        .split_once("    fn render_aggregated_sidebar_content(")
        .and_then(|(_, tail)| {
            tail.split_once(
                "\n    #[allow(clippy::too_many_arguments)]\n    fn build_aggregated_runtime_menu(",
            )
        })
        .map(|(body, _)| body)
        .expect("render_aggregated_sidebar_content should remain inspectable");
    assert!(aggregated_fn.contains("self.sidebar_last_rendered_instance_tab_id"));
    assert!(aggregated_fn.contains("self.restore_sidebar_instance_tab_scroll_offset("));

    assert!(source.contains("self.pending_sidebar_instance_tab_scroll_restore.take()"));
    assert!(source.contains("clamp_sidebar_scroll_offset_y("));
}

#[test]
fn sidebar_runtime_icons_match_instance_list_os_mapping() {
    use vibex_topbar_ui::RuntimeOsKind;

    assert_eq!(
        runtime_os_icon_path(RuntimeOsKind::Wsl, false),
        "icons/vibex/terminal.svg"
    );
    assert_eq!(
        runtime_os_icon_path(RuntimeOsKind::Windows, true),
        "icons/vibex/os-windows.svg"
    );
    assert_eq!(
        runtime_os_icon_path(RuntimeOsKind::Windows, false),
        "icons/vibex/os-windows.svg"
    );
    assert_eq!(
        runtime_os_icon_path(RuntimeOsKind::MacOs, true),
        "icons/vibex/laptop.svg"
    );
    assert_eq!(
        runtime_os_icon_path(RuntimeOsKind::MacOs, false),
        "icons/vibex/laptop.svg"
    );
    assert_eq!(
        runtime_os_icon_path(RuntimeOsKind::Linux, true),
        "icons/vibex/monitor.svg"
    );
    assert_eq!(
        runtime_os_icon_path(RuntimeOsKind::Linux, false),
        "icons/vibex/server.svg"
    );
    assert_eq!(
        runtime_os_icon_path(RuntimeOsKind::Unknown, true),
        "icons/vibex/monitor.svg"
    );
    assert_eq!(
        runtime_os_icon_path(RuntimeOsKind::Unknown, false),
        "icons/vibex/server.svg"
    );

    let source = crate::app::app_source();
    let aggregated_icon = source
        .split_once("    fn render_aggregated_runtime_os_icon(")
        .and_then(|(_, tail)| tail.split_once("\n    fn all_registered_runtime_ids("))
        .map(|(body, _)| body)
        .expect("render_aggregated_runtime_os_icon should remain inspectable");
    assert!(aggregated_icon.contains("runtime_os_icon_path(os_kind, is_local)"));

    let trigger = source
        .split_once("    fn render_runtime_manager_trigger(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_manager_panel("))
        .map(|(body, _)| body)
        .expect("render_runtime_manager_trigger should remain inspectable");
    assert!(trigger.contains("runtime_os_icon_path("));
}

/// The SSH remote home-in-use dialog rides borderless NSH, remembers the
/// user's chosen connection mode on the SSH profile for subsequent
/// connections, and lets the user change that mode anytime in Remote
/// Instances detail.
#[test]
fn ssh_home_conflict_dialog_uses_nsh_and_remembers_connection_mode() {
    let source = crate::app::app_source();
    let dialog_fn = source
        .split_once("    fn open_ssh_home_conflict_dialog(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Claims a pairing link"))
        .map(|(body, _)| body)
        .expect("open_ssh_home_conflict_dialog should remain inspectable");
    assert!(dialog_fn.contains("SshHomeConflictDialogView::new("));
    assert!(dialog_fn.contains(".p_0()"));
    assert!(dialog_fn.contains(".border_0()"));
    assert!(dialog_fn.contains(".close_button(false)"));
    assert!(dialog_fn.contains("set_ssh_home_conflict_policy("));
    for legacy in [
        concat!("ssh-home-conflict-", "cancel"),
        concat!("ssh-home-conflict-", "takeover"),
        concat!("ssh-home-conflict-", "attach"),
        concat!("ssh-home-conflict-", "upgrade"),
    ] {
        assert!(
            !dialog_fn.contains(legacy),
            "legacy GPUI-kit conflict button must be removed ({legacy})"
        );
    }

    let restore_fn = source
        .split_once("    fn begin_ssh_restore(")
        .and_then(|(_, tail)| tail.split_once("\n    fn begin_ssh_restore_with_policy("))
        .map(|(body, _)| body)
        .expect("begin_ssh_restore should remain inspectable");
    assert!(restore_fn.contains("profile.home_conflict_policy"));

    let detail_fn = source
        .split_once("    fn build_runtime_detail_snapshot(")
        .and_then(|(_, tail)| tail.split_once("\n    fn ensure_runtime_manager_nsh("))
        .map(|(body, _)| body)
        .expect("build_runtime_detail_snapshot should remain inspectable");
    assert!(detail_fn.contains("home_conflict_policy"));

    let handler_fn = source
        .split_once("    fn handle_runtime_manager_command(")
        .and_then(|(_, tail)| tail.split_once("\n    fn set_ssh_upgrade_policy("))
        .map(|(body, _)| body)
        .expect("handle_runtime_manager_command should remain inspectable");
    assert!(handler_fn.contains("RuntimeManagerCommand::SetHomeConflictPolicy"));
    assert!(handler_fn.contains("set_ssh_home_conflict_policy("));
}

/// Changing an SSH instance's runtime data directory disconnects its
/// previous runtime cleanly (including pooled tunnels/clients), keeps the
/// instance visible in the switcher while reconnecting, and immediately
/// triggers re-provisioning against the chosen data directory instead of
/// disappearing and telling the user to manually reconnect in Settings.
#[test]
fn switching_ssh_data_directory_auto_reconnects_and_stays_in_instance_list() {
    assert_eq!(
        parse_pending_ssh_runtime_id(&pending_ssh_runtime_id("ssh-dev")),
        Some("ssh-dev")
    );
    assert_eq!(parse_pending_ssh_runtime_id("server-123"), None);

    let source = crate::app::app_source();
    let save_fn = source
        .split_once("    fn save_ssh_profile_edit(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Tears down the previous paired runtime"))
        .map(|(body, _)| body)
        .expect("save_ssh_profile_edit should remain inspectable");
    assert!(
        save_fn.contains("homes_equal("),
        "effective runtime_home comparison must normalize managed default vs explicit path"
    );
    assert!(
        save_fn.contains("teardown_runtime_for_ssh_data_dir_switch("),
        "switching data directory must tear down the previous runtime and its tunnels"
    );
    assert!(
        save_fn.contains("self.start_ssh_profile_provisioning("),
        "switching data directory must immediately start automatic reconnect/re-provisioning"
    );
    assert!(
        save_fn.contains("self.ssh_data_dir_reconnects"),
        "switching data directory must track the unbound profile so it stays in the instance list"
    );
    assert!(
        !save_fn.contains("Connect in Settings"),
        "saving a changed data directory must not send the user to Settings to reconnect manually"
    );

    let teardown_fn = source
        .split_once("    fn teardown_runtime_for_ssh_data_dir_switch(")
        .and_then(|(_, tail)| tail.split_once("\n    fn ssh_profile_by_id("))
        .map(|(body, _)| body)
        .expect("teardown_runtime_for_ssh_data_dir_switch should remain inspectable");
    assert!(
        teardown_fn.contains("self.runtime_pool.remove_runtime("),
        "teardown must drop any pooled SSH tunnel and loopback port before re-provisioning"
    );

    let snapshot_fn = source
        .split_once("    fn build_runtime_manager_snapshot(")
        .and_then(|(_, tail)| tail.split_once("\n    fn build_runtime_detail_snapshot("))
        .map(|(body, _)| body)
        .expect("build_runtime_manager_snapshot should remain inspectable");
    assert!(
        snapshot_fn.contains("pending_ssh_runtime_profiles()"),
        "instance list snapshot must include reconnecting/pending SSH profiles"
    );

    let trigger_fn = source
        .split_once("    fn render_runtime_manager_trigger(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_manager_panel("))
        .map(|(body, _)| body)
        .expect("render_runtime_manager_trigger should remain inspectable");
    assert!(
        trigger_fn.contains("pending_ssh_runtime_profiles()"),
        "sidebar switcher trigger must keep multi-instance counts while an SSH profile reconnects"
    );

    let detail_fn = source
        .split_once("    fn build_runtime_detail_snapshot(")
        .and_then(|(_, tail)| tail.split_once("\n    fn ensure_runtime_manager_nsh("))
        .map(|(body, _)| body)
        .expect("build_runtime_detail_snapshot should remain inspectable");
    assert!(
        detail_fn.contains("parse_pending_ssh_runtime_id("),
        "instance detail view must remain accessible for reconnecting/failed SSH profiles"
    );
    assert!(
        detail_fn.contains("pending_ssh_profile_progress_label("),
        "instance detail view must show live reconnect/provisioning progress"
    );
    assert!(
        detail_fn.contains("pending_ssh_profile_home_conflict_notice("),
        "instance detail view must show localized guidance instead of raw error codes on home conflicts"
    );

    let handler_fn = source
        .split_once("    fn handle_runtime_manager_command(")
        .and_then(|(_, tail)| tail.split_once("\n    fn set_ssh_upgrade_policy("))
        .map(|(body, _)| body)
        .expect("handle_runtime_manager_command should remain inspectable");
    assert!(
        handler_fn.contains("try_open_pending_ssh_home_conflict("),
        "clicking or reconnecting a conflicted pending SSH profile must reopen the cached conflict dialog immediately"
    );
}

/// A runtime's state belongs to its row's status lane. The identity line
/// used to append it as well, so every row said "Ready" twice: once beside
/// the name and once in the trailing lane, with the dot saying it a third
/// time. Identity is the host or the address, and nothing else.
#[test]
fn a_runtime_row_states_its_status_once() {
    let source = crate::app::app_source();
    for (open, close) in [
        (
            "    fn local_runtime_meta(",
            "\n    fn remote_runtime_meta(",
        ),
        (
            "    fn remote_runtime_meta(",
            "\n    /// The active runtime's user-visible state",
        ),
    ] {
        let meta = source
            .split_once(open)
            .and_then(|(_, tail)| tail.split_once(close))
            .map(|(body, _)| body)
            .unwrap_or_else(|| panic!("{open} should remain inspectable"));
        assert!(
            !meta.contains("runtime_state_label"),
            "{open} must leave the status to the row's status lane"
        );
    }
}

#[test]
fn title_bar_presents_session_context_and_actions() {
    let source = crate::app::app_source();
    let title_bar = source
        .split_once("    fn render_title_bar(")
        .and_then(|(_, tail)| tail.split_once("\n    fn build_title_session_menu("))
        .map(|(body, _)| body)
        .expect("title bar should remain inspectable");
    assert!(title_bar.contains("show_session_context"));
    assert!(title_bar.contains("title_bar_session_context_visible"));
    assert!(
        title_bar.contains(
            "let active_pane_host = show_session_context\n            .then(|| self.active_pane_host())\n            .flatten();"
        ),
        "a session group heading must only appear while session context is visible"
    );
    assert!(
        title_bar.contains("show_session_context && active_session_group.is_none()"),
        "a group replaces the single session's heading"
    );
    // An ad-hoc split keeps the focused session's heading and adds its own
    // merge and close-pane controls beside it.
    assert!(
        title_bar
            .contains("let ad_hoc_split_active = active_pane_host == Some(PaneHostKey::AdHoc);")
    );
    assert!(title_bar.contains("title-ad-hoc-split-merge"));
    assert!(title_bar.contains("title-ad-hoc-split-close-pane"));
    assert!(title_bar.contains("this.close_focused_ad_hoc_pane(cx);"));
    // A group's heading, live count and merge action live in the band, and
    // the workspace no longer repeats them under the chrome.
    assert!(title_bar.contains("title-session-group-heading"));
    assert!(title_bar.contains("title-session-group-merge"));
    assert!(title_bar.contains("render_session_group_team_status"));
    let sidebar_start = title_bar
        .find(".id(\"title-bar-sidebar\")")
        .expect("sidebar title-bar segment should exist");
    let main_start = title_bar
        .find(".id(\"title-bar-main\")")
        .expect("main title-bar segment should exist");
    let session_title = title_bar
        .find(".id(\"title-session-title\")")
        .expect("session title should exist");
    let session_menu = title_bar[main_start..]
        .find(".when_some(title_session_menu")
        .map(|offset| main_start + offset)
        .expect("session actions menu should be mounted in the main segment");
    assert!(sidebar_start < main_start);
    assert!(main_start < session_title);
    assert!(session_title < session_menu);

    // The chrome floats over the shell: it is positioned against the
    // window and carries no surface or bottom divider hairline of its own,
    // so the rail's tone reaches the window edge where the sidebar is open
    // and the timeline's translucent top fade veil meets the chrome
    // seamlessly. Columns that must not underlap the chrome reserve
    // `TITLE_BAR_HEIGHT` at their top.
    let root = &title_bar[title_bar
        .find(".id(\"title-bar\")")
        .expect("title bar root should exist")..sidebar_start];
    assert!(root.contains(".absolute()"));
    assert!(root.contains(".top_0()"));
    assert!(root.contains(".left_0()"));
    assert!(root.contains(".right_0()"));
    assert!(root.contains("h(px(TITLE_BAR_HEIGHT))"));
    assert!(!root.contains(".bg("));
    assert!(!title_bar.contains(".border_b_1()"));
    assert!(!title_bar.contains(".bottom_0()"));
    assert!(!title_bar.contains("cx.theme().border"));

    let sidebar = &title_bar[sidebar_start..main_start];
    // The control cluster owns no surface of its own while the rail is open,
    // an activity rail is docked, or FloatingSheets exposes the continuous Desk
    // backdrop. In Tiled Classic mode with a collapsed rail, it takes the page
    // surface the rest of the strip paints.
    assert!(sidebar.contains("!sidebar_inline_open && !activity_rail_docked && !floating_sheets"));
    assert!(sidebar.contains(".bg(cx.theme().background)"));
    assert!(!sidebar.contains(".border_r_1()"));
    assert!(sidebar.contains(".px(px(TITLE_BAR_CLUSTER_PAD))"));
    assert!(sidebar.contains("size(px(TITLE_BAR_CONTROL_SIZE))"));
    assert!(sidebar.contains("gap(px(TITLE_BAR_CONTROL_GAP))"));
    assert!(sidebar.contains(".ml(px(TITLE_BAR_GROUP_GAP))"));
    assert!(!sidebar.contains("title-session-title"));
    assert!(!sidebar.contains("title-workspace-context"));

    let main = &title_bar[main_start..];
    // The workbench end of the strip paints the page surface in Tiled mode so
    // scrolled content dissolves smoothly beneath it via the top fade veil,
    // while FloatingSheets lets the Desk backdrop show through.
    assert!(main.contains(".when(!floating_sheets, |this| {"));
    assert!(main.contains(".bg(cx.theme().background)"));
    assert!(main.contains(".text_color(cx.theme().foreground)"));
    assert!(main.contains("title-session-title"));
    assert!(main.contains("title_session_menu"));
    assert!(main.contains("TITLE_BAR_SESSION_TITLE_MAX_WIDTH"));
    assert!(main.contains(".gap_0()"));
    assert!(main.contains(".py_1()"));
    assert!(!title_bar.contains("title-workspace-context"));
    assert!(!title_bar.contains("TITLE_BAR_SESSION_CONTEXT_MAX_WIDTH"));
    assert!(title_bar.contains("title-session-menu"));
    assert!(title_bar.contains("truncate_title_bar_session_menu_title"));

    let menu = source
        .split_once("    fn build_title_session_menu(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_agent_sidebar("))
        .map(|(body, _)| body)
        .expect("title session menu should remain inspectable");
    assert!(menu.contains("TITLE_BAR_SESSION_MENU_WIDTH"));
    assert!(!menu.contains("Copy Session ID"));
    // The menu retires a session without destroying it: archiving is the
    // reversible action, and deletion stays the confirmed one.
    assert!(menu.contains("this.archive_session"));
    assert!(menu.contains("Archive"));
    assert!(menu.contains("this.confirm_delete_session"));
}

#[test]
fn title_bar_menu_title_is_bounded_for_fixed_width_menu() {
    let short = truncate_title_bar_session_menu_title("short title");
    assert_eq!(short, "short title");

    let long = truncate_title_bar_session_menu_title(&"会话标题".repeat(8));
    assert_eq!(long.chars().count(), TITLE_BAR_SESSION_MENU_TITLE_MAX_CHARS);
    assert!(long.ends_with("..."));
}

#[test]
fn title_bar_session_context_only_shows_for_an_active_session() {
    assert!(title_bar_session_context_visible(
        "agent", false, false, true
    ));
    assert!(!title_bar_session_context_visible(
        "agent", true, false, true
    ));
    assert!(!title_bar_session_context_visible(
        "management",
        false,
        false,
        true
    ));
    assert!(!title_bar_session_context_visible(
        "usage", false, false, true
    ));
    assert!(!title_bar_session_context_visible(
        "agent", false, true, true
    ));
    assert!(!title_bar_session_context_visible(
        "agent", false, false, false
    ));
}

#[test]
fn worktree_new_session_flow_preserves_authoritative_stage_order() {
    let source = crate::app::app_source();
    let submit = source
        .split_once("    fn submit_new_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn choose_runtime_selection("))
        .map(|(body, _)| body)
        .expect("new-session submission should remain inspectable");
    let runner = source
        .split_once("    fn spawn_new_session_creation_runner(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    fn clear_runtime_provider_keyboard_selection(")
        })
        .map(|(body, _)| body)
        .expect("new-session creation runner should remain inspectable");
    let worktree_create = runner
        .find("git_worktree_create(request).await")
        .expect("Worktree mutation should use the Backend facade");
    let workspace_ready = runner
        .find("NewSessionCreateSignal::WorkspaceReady")
        .expect("authoritative Workspace should be announced immediately");
    let session_create = runner
        .find(".create_session(")
        .expect("Session creation should follow the Workspace announcement");
    assert!(worktree_create < workspace_ready);
    assert!(workspace_ready < session_create);
    assert!(runner.contains(".create_session("));
    assert!(submit.contains(".with_idempotency_key("));
    assert!(submit.contains(".with_expected_revision("));
    assert!(submit.contains("mark_workspace_ready(workspace.clone())"));
    let failure = source
        .split_once("    fn fail_pending_new_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn current_checkout_for_project("))
        .map(|(body, _)| body)
        .expect("new-session failure handling should remain inspectable");
    assert!(failure.contains("self.new_session_workspace.mark_failed(failure.code);"));
    assert!(submit.contains("this.fail_pending_new_session("));
    assert!(!submit.contains("this.composer_attachments = draft_attachments.clone()"));
}

#[test]
fn worktree_session_ui_keeps_project_location_and_hierarchy_controls_separate() {
    let source = crate::app::app_source();
    let panel = source
        .split_once("    fn render_new_session_panel(")
        .and_then(|(_, tail)| tail.split_once("\n    fn show_turn_preview_rail("))
        .map(|(body, _)| body)
        .expect("new-session panel should remain inspectable");
    assert!(panel.contains("new-session-project-menu"));
    assert!(panel.contains("new-session-workspace-{workspace_id}"));
    assert!(panel.contains("new-session-location-worktree"));
    assert!(panel.contains("git_worktree_options_visible"));
    assert!(panel.contains("show_location_control"));
    assert!(!panel.contains("Checking Git status"));
    assert!(!panel.contains("项目不是 Git 工作目录"));
    assert!(panel.contains("new-session-base-ref"));
    // The base-ref picker is a gpui-kit `Select`, which owns its own search
    // field and keyboard navigation, so it must not go back to hand-rolling a
    // popover plus an `InputState` search box.
    assert!(panel.contains("Select::new(&self.new_session_base_ref_select)"));
    assert!(!panel.contains("new_session_base_ref_search"));
    assert!(!panel.contains("new-session-base-ref-popover"));
    assert!(panel.contains("new-session-workspace-mode-menu"));
    assert!(!panel.contains("new-session-worktree-settings-popover"));
    assert!(panel.contains("new-session-default-worktree"));
    let mode_panel = panel
        .split_once("        let mode_panel =")
        .and_then(|(_, tail)| tail.split_once("        let mode_trigger_icon ="))
        .map(|(body, _)| body)
        .expect("workspace mode menu should remain inspectable");
    let workspace_rows = mode_panel
        .find(".children(workspace_rows)")
        .expect("existing workspaces should populate the menu");
    let new_worktree = mode_panel
        .find(".child(new_worktree_button)")
        .expect("new Worktree should remain a menu item");
    assert!(workspace_rows < new_worktree);
    assert!(mode_panel.contains(".child(settings_panel)"));

    assert!(panel.contains("new-session-instance-menu"));
    assert!(panel.contains("new-session-instance-popover"));
    let workspace_toolbar = panel
        .split_once("        let workspace_controls =")
        .and_then(|(_, tail)| tail.split_once("        let worktree_form_valid ="))
        .map(|(body, _)| body)
        .expect("workspace toolbar should remain inspectable");
    let instance_control = workspace_toolbar
        .find("instance_control")
        .expect("target instance control should remain in the workspace toolbar");
    let project_control = workspace_toolbar
        .find("workspace_button")
        .expect("project control should remain in the workspace toolbar");
    let location_control = workspace_toolbar
        .find("location_control")
        .expect("workspace mode should remain in the workspace toolbar");
    let branch_control = workspace_toolbar
        .find("base_ref_button")
        .expect("base branch should remain in the workspace toolbar");
    assert!(instance_control < project_control);
    assert!(project_control < location_control);
    assert!(location_control < branch_control);

    let context_row = panel
        .rfind(".child(workspace_controls)")
        .expect("workspace context row should be mounted");
    let runtime_row = panel
        .find(".when(has_agent_choices")
        .expect("runtime controls should be mounted");
    assert!(runtime_row < context_row);

    let sidebar = source
        .split_once("    fn render_agent_sidebar(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_choice_popover("))
        .map(|(body, _)| body)
        .expect("sidebar hierarchy should remain inspectable");
    assert!(sidebar.contains("sidebar-toolbar-more"));
    let toolbar_menu = source
        .split_once("    fn build_sidebar_toolbar_more_menu(")
        .and_then(|(_, tail)| tail.split_once("\n    fn build_sidebar_project_menu("))
        .map(|(body, _)| body)
        .expect("sidebar toolbar menu should remain inspectable");
    assert!(toolbar_menu.contains("Switch to workspace view"));
    assert!(toolbar_menu.contains("Switch to session view"));
    assert!(sidebar.contains("toggle_sidebar_hierarchy_mode"));
    assert!(source.contains("SidebarHierarchyMode::Compact"));
    assert!(sidebar.contains("SidebarHierarchyMode::Detailed"));
    assert!(sidebar.contains("NewSessionOpenTarget::Workspace"));
    assert!(sidebar.contains("icons/vibex/git-branch.svg"));
    let layout_ui = include_str!("../../../../../crates/vibex-settings-ui/src/sections_layout.rs");
    assert!(layout_ui.contains("SidebarHierarchyMode::Compact"));
    assert!(layout_ui.contains("SidebarHierarchyMode::Detailed"));
    assert!(layout_ui.contains("SettingsCommand::SetSidebarHierarchy(mode)"));
    assert!(layout_ui.contains(r#"locale.tr("Session view", "会话视图", "會話視圖")"#));
    assert!(layout_ui.contains(r#"locale.tr("Workspace view", "工作区视图", "工作區視圖")"#));
}

#[test]
fn detailed_worktree_cards_only_wrap_expanded_workspace_rows() {
    let source = crate::app::app_source();
    let workspace = source
        .split_once("    fn render_sidebar_workspace(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_session("))
        .map(|(body, _)| body)
        .expect("sidebar workspace renderer should remain inspectable");
    let collapsed_guard = workspace
        .find("if collapsed {")
        .expect("collapsed worktree rows should bypass the card wrapper");
    let session_render = workspace
        .find("let mut sessions = self.render_sidebar_workspace_children(")
        .expect("expanded worktrees should render their sessions");

    assert!(collapsed_guard < session_render);
    assert!(workspace.contains("return row.left(px(workspace_offset)).into_any_element();"));
    assert!(workspace.contains("let card_focused = !collapsed && selected"));
    assert!(workspace.contains("sidebar_workspace_focus_border("));
    assert!(workspace.contains("let card_border_color = if card_focused"));
    assert!(workspace.contains(".border_1()"));
    assert!(workspace.contains(".border_color(card_border_color)"));
    assert!(!workspace.contains("card_background"));
    assert!(!workspace.contains(".bg(row_background)"));
    assert!(
        !workspace.contains(".hover(|style| style.bg(cx.theme().sidebar_accent.opacity(0.20)))")
    );
    assert!(workspace.contains(".left(px(workspace_offset))"));
    assert!(source.contains("const SIDEBAR_WORKSPACE_SESSION_CARD_OVERHANG: f32 = 8.0;"));
    assert!(
        workspace
            .contains("SIDEBAR_WORKSPACE_SESSION_INDENT - SIDEBAR_WORKSPACE_SESSION_CARD_OVERHANG")
    );
    assert!(workspace.contains(".gap(px(0.0))"));
    assert!(workspace.contains("sidebar_aggregate_status_indicator(workspace_status, false, cx)"));
    let aggregate = source
        .split_once("fn sidebar_aggregate_status_indicator(")
        .and_then(|(_, tail)| {
            tail.split_once("\n/// The compact state mark for one listed session")
        })
        .map(|(body, _)| body)
        .expect("aggregate status renderer should remain inspectable");
    assert!(aggregate.contains("cx.theme().sidebar_foreground.opacity(0.28)"));
    assert!(workspace.contains(".w(px(SIDEBAR_PROJECT_ICON_SLOT_SIZE))"));
    assert!(workspace.contains(".h(px(SIDEBAR_PROJECT_ICON_SLOT_SIZE))"));
    assert!(workspace.contains(".pl_0()"));
    assert!(workspace.contains(".when(collapsed, |this|"));
    assert!(workspace.contains("this.border_1().border_color(cx.theme().transparent)"));
    assert!(!workspace.contains(".pt(px(4.0))"));
    assert!(!workspace.contains(".ml(px(18.0))"));
    assert!(!workspace.contains(".border_l_1()"));

    let folder = source
        .split_once("    fn render_sidebar_folder(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_project("))
        .map(|(body, _)| body)
        .expect("sidebar folder renderer should remain inspectable");
    assert!(
        folder.contains("let root_level_folder = folder_scope == SidebarOrganizationScope::Root;")
    );
    assert!(folder.contains(
        ".when(root_level_folder, |this| {\n                this.left(px(SIDEBAR_ROW_ICON_SLOT_OVERHANG))"
    ));
    assert!(folder.contains(
        ".gap(px(if root_level_folder {\n                        SIDEBAR_ICON_TITLE_GAP\n                    } else {\n                        0.0\n                    }))"
    ));
    assert!(!folder.contains(".pl(px(16.0))"));
    assert!(folder.contains(
        ".size(px(SIDEBAR_PROJECT_ICON_SLOT_SIZE))\n                            .flex_none()\n                            .items_center()\n                            .justify_center()"
    ));
    assert!(folder.contains(".size(px(12.0))"));
    assert!(folder.contains(".size(px(14.0))"));
    assert!(folder.contains(".size(px(SIDEBAR_LOGO_DISPLAY_SIZE))"));
    assert!(!folder.contains(".size(px(SIDEBAR_PROJECT_LOGO_DISPLAY_SIZE))"));
    assert!(folder.contains(".pl(px(SIDEBAR_FOLDER_CHILD_INDENT))"));
    assert!(folder.contains(".child(\n                        h_flex()"));
}

#[test]
fn worktree_status_and_title_emphasis_follow_the_workspace_row() {
    let source = crate::app::app_source();
    let workspace = source
        .split_once("    fn render_sidebar_workspace(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_session("))
        .map(|(body, _)| body)
        .expect("sidebar workspace renderer should remain inspectable");
    let workspace_trimmed = workspace
        .lines()
        .map(str::trim)
        .collect::<Vec<_>>()
        .join("\n");

    assert!(source.contains("const SIDEBAR_WORKSPACE_STATUS_TOP_OFFSET: f32 = 4.0;"));
    assert!(source.contains("const SIDEBAR_ICON_TITLE_GAP: f32 = 4.0;"));
    assert!(workspace_trimmed.contains(
        ".items_start()\n.justify_center()\n.pt(px(SIDEBAR_WORKSPACE_STATUS_TOP_OFFSET))"
    ));
    assert!(workspace.contains("let workspace_title_color = if selected"));
    assert!(workspace.contains(".text_color(workspace_title_color)"));
    assert!(workspace.contains(".text_base()"));
    assert!(workspace_trimmed.contains(
        ".group_hover(&hover_group, |style| {\nstyle.text_color(cx.theme().sidebar_foreground)"
    ));

    let project = source
        .split_once("    fn render_sidebar_project(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_workspace("))
        .map(|(body, _)| body)
        .expect("sidebar project renderer should remain inspectable");
    assert!(project.contains(".gap(px(SIDEBAR_ICON_TITLE_GAP))"));
    assert!(workspace.contains(".gap(px(SIDEBAR_ICON_TITLE_GAP))"));
}

#[test]
fn worktree_actions_are_horizontal_and_rename_input_keeps_focus() {
    let source = crate::app::app_source();
    let workspace = source
        .split_once("    fn render_sidebar_workspace(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_session("))
        .map(|(body, _)| body)
        .expect("sidebar workspace renderer should remain inspectable");
    let workspace_compact = workspace
        .lines()
        .map(str::trim)
        .collect::<Vec<_>>()
        .join("");
    assert!(workspace_compact.contains(
        "h_flex().id(rt.scoped_raw_id(format!(\"sidebar-workspace-actions-{workspace_id}\")))"
    ));

    let rename = source
        .split_once("    fn confirm_rename_sidebar_worktree(")
        .and_then(|(_, tail)| tail.split_once("\n    fn rename_sidebar_worktree("))
        .map(|(body, _)| body)
        .expect("worktree rename dialog should remain inspectable");
    let input_creation = rename
        .find("let input = cx.new(")
        .expect("rename input should be created once before opening the dialog");
    let dialog_open = rename
        .find("window.open_dialog(cx")
        .expect("rename dialog should open after input creation");
    assert!(input_creation < dialog_open);
    assert!(rename.contains("window.on_next_frame(move |window, cx|"));
    assert!(rename.contains("input_for_focus.update(cx"));
}

#[test]
fn sidebar_workspace_branch_name_uses_the_final_path_component() {
    assert_eq!(sidebar_workspace_branch_name("feature/aaa"), "aaa");
    assert_eq!(sidebar_workspace_branch_name("aaa"), "aaa");
    assert_eq!(sidebar_workspace_branch_name("No branch"), "No branch");
}

#[test]
fn worktree_title_branch_mapping_preserves_branch_prefix() {
    assert_eq!(
        sidebar_worktree_branch_for_title("feature/old-name", "New title"),
        "feature/New-title"
    );
    assert_eq!(
        sidebar_worktree_branch_for_title("worktree", "中文 task"),
        "task"
    );
}

#[test]
fn collapsed_worktree_rows_show_branch_path_without_checkout_identity() {
    let source = crate::app::app_source();
    let workspace = source
        .split_once("    fn render_sidebar_workspace(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_session("))
        .map(|(body, _)| body)
        .expect("sidebar workspace renderer should remain inspectable");
    let row = workspace
        .split_once("        let row =")
        .and_then(|(_, tail)| tail.split_once("\n        if collapsed {"))
        .map(|(body, _)| body)
        .expect("worktree row should remain inspectable");

    assert!(workspace.contains("let branch_name = sidebar_workspace_branch_name(&branch)"));
    assert!(workspace.contains(".child(workspace_title)"));
    assert!(workspace.contains(".child(branch)"));
    assert!(workspace.contains(".w(px(SIDEBAR_PROJECT_ICON_SLOT_SIZE))"));
    assert!(!row.contains("icons/vibex/git-branch.svg"));
    assert!(!row.contains(".border_l_1()"));
    assert!(!workspace.contains("workspace_kind"));
    assert!(!workspace.contains("Current Checkout"));
    // The unread-completion identity match legitimately reads
    // `workspace.root_path`, so only the visual row is checked here.
    assert!(!row.contains("workspace.root_path"));

    let project = source
        .split_once("    fn render_sidebar_project(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_workspace("))
        .map(|(body, _)| body)
        .expect("sidebar project renderer should remain inspectable");
    assert!(!project.contains(".when(detailed_hierarchy, |this| this.pl_3())"));
}

/// A group row must be laid out in the same column as the sessions it
/// holds, or its avatars drift away from the Agent logos beside them.
#[test]
fn session_group_rows_share_the_session_column() {
    let source = crate::app::app_source();
    let project_children = source
        .split_once("    fn render_sidebar_project_children(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    #[allow(clippy::too_many_arguments)]\n    fn render_sidebar_workspace_children(")
        })
        .map(|(body, _)| body)
        .expect("sidebar project children should remain inspectable");
    // In the workspace hierarchy a group belongs inside its workspace card,
    // next to its sessions, exactly like a session row does.
    assert!(project_children.contains(
        "SidebarOrganizationItem::Group(group_id)\n                    if parent_folder_id.is_some() || include_root_sessions =>"
    ));
    assert!(project_children.contains("| SidebarOrganizationItem::Group(_) => {}"));

    let group_row = source
        .split_once("    fn render_sidebar_group(")
        .and_then(|(_, tail)| tail.split_once("\n    fn build_sidebar_group_menu("))
        .map(|(body, _)| body)
        .expect("sidebar group renderer should remain inspectable");
    // The row starts on the session row's content column and the chevron is
    // its first laid-out child, so the chevron lands on the column a session
    // row puts its Agent logo in. The avatars follow it.
    assert!(group_row.contains(".pl(px(SIDEBAR_WORKSPACE_SESSION_CARD_OVERHANG))"));
    assert!(!group_row.contains(".left(px(SIDEBAR_ROW_ICON_SLOT_OVERHANG))"));
    let chevron = group_row
        .find("sidebar_icon(if collapsed {")
        .expect("the group row should start with its disclosure chevron");
    let avatars = group_row
        .find(".child(div().flex_none().child(avatars))")
        .expect("the avatar stack should follow the chevron");
    assert!(chevron < avatars);
    assert!(!group_row.contains(".px_2()\n                    .child(\n                        div().flex_none().size(px(14.0))"));
}

/// The sidebar footer is not an ownership pager.
///
/// The root page describes sessions the sidebar already lists, and the
/// background pass advances it one page at a time, so the root column has
/// nothing to page: a full-width "Load more sessions" button under the
/// project list read as a paged session list and did nothing visible when
/// clicked. Branch pages keep their row, drawn inside the branch.
#[test]
fn sidebar_root_column_carries_no_delegated_pager() {
    let source = crate::app::app_source();
    let sidebar = source
        .split_once("    fn render_agent_sidebar(")
        .and_then(|(_, tail)| tail.split_once("\n    fn build_sidebar_toolbar_more_menu("))
        .map(|(body, _)| body)
        .expect("sidebar renderer should remain inspectable");
    assert!(!sidebar.contains("render_delegated_page_action"));
    assert!(sidebar.contains("let single_elements = self.render_sidebar_root_children("));

    let refresh = source
        .split_once("    fn refresh_delegated_sessions(")
        .and_then(|(_, tail)| tail.split_once("\n    fn delegated_branch_hidden("))
        .map(|(body, _)| body)
        .expect("delegated refresh should remain inspectable");
    assert!(refresh.contains(
        "self.load_delegated_page(None, root_page_has_more, DelegatedPageLoad::Background, cx);"
    ));
}

/// Another client's creation does not wait out the ownership poll.
///
/// A session the workbench cannot place marks the root page stale, and the
/// pass that reloads it is asleep on its interval. Without a wake, a row the
/// TUI just created appeared one poll later — the sidebars of two windows on
/// one runtime are supposed to agree when the row exists, not eventually.
/// The flag alone is only as prompt as the timer, so the announcement and the
/// wake have to stay wired together.
#[test]
fn an_unplaceable_session_wakes_the_ownership_pass() {
    let source = crate::app::app_source();
    let refresh = source
        .split_once("    fn refresh_delegated_sessions(")
        .and_then(|(_, tail)| tail.split_once("\n    fn delegated_branch_hidden("))
        .map(|(body, _)| body)
        .expect("delegated refresh should remain inspectable");
    assert!(
        refresh.contains("this.delegated_refresh_interval()")
            && refresh.contains("timer(interval) => false"),
        "the interval stays the passive cadence of the pass"
    );
    assert!(
        refresh.contains("_ = wake.notified() => true"),
        "the pass has to be woken out of its interval"
    );

    let snapshot = source
        .split_once("            DesktopEvent::SessionUpdated(session) => {")
        .and_then(|(_, tail)| {
            tail.split_once("            DesktopEvent::SessionsRemoved(session_ids) => {")
        })
        .map(|(body, _)| body)
        .expect("the session snapshot arm should remain inspectable");
    assert!(
        snapshot.contains("self.delegated_roots_dirty = true;"),
        "the pass only reloads the root page it is told is stale"
    );
    assert!(
        snapshot.contains("self.delegated_refresh_wake.notify_one();"),
        "an unplaceable session has to wake the pass that can place it"
    );
}

/// A timed ownership pass that has nothing new to say costs nothing.
///
/// The pass runs on an interval, and it used to invalidate the sidebar
/// projection and repaint on every tick whether or not its page described
/// anything new. At the poll's cadence that rebuilt every painted row — the
/// conversation included — a few seconds apart, which is what made the
/// sidebar and the timeline appear to flicker while the reader did nothing.
#[test]
fn an_idle_ownership_pass_does_not_rebuild_the_sidebar() {
    let source = crate::app::app_source();
    let page = source
        .split_once("    fn apply_delegated_page(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Whether a session is known to own delegated children.")
        })
        .map(|(body, _)| body)
        .expect("the delegated page applier should remain inspectable");

    assert!(
        page.contains("let mut sidebar_changed = false;"),
        "the pass has to track what it actually changed"
    );
    assert!(
        page.contains("if sidebar_changed {\n            self.invalidate_sidebar_projection_cache();\n        }"),
        "an unchanged page must not invalidate the projection"
    );
    assert!(
        !page.contains(
            "        }\n        self.invalidate_sidebar_projection_cache();\n        if self\n            .delegated_reveal_target"
        ),
        "the invalidation has to stay behind the change flag"
    );
    // A row the tree describes differently is a change; the same row twice
    // is not.
    assert!(
        page.contains(".is_none_or(|existing| *existing != node)"),
        "a node only counts as a change when it differs from the one on hand"
    );

    let loader = source
        .split_once("    fn load_delegated_page(")
        .and_then(|(_, tail)| tail.split_once("\n    fn record_delegated_page_failure("))
        .map(|(body, _)| body)
        .expect("the delegated page loader should remain inspectable");
    assert!(
        loader.contains("if was_loading || changed {\n                        cx.notify();\n                    }"),
        "an idle background poll that changed nothing must not notify the workbench and bust window caches"
    );
}

/// The child Agent rail owns its element tree.
///
/// The rail paints whole child timelines with the timeline's own builders,
/// so it mounts their animations: the running label's shimmer, the thinking
/// indicator, disclosure springs. Built inline in the workbench's render,
/// every one of those pumps resolved to the workbench — whose notify
/// refreshes the sidebar, the primary timeline and every pane — so a child
/// Agent behind an open rail repainted the whole window, main timeline
/// included, on every display refresh.
#[test]
fn the_child_agent_rail_is_its_own_render_boundary() {
    let source = crate::app::app_source();
    let view = source
        .split_once("struct ChildAgentRailView {")
        .and_then(|(_, tail)| {
            tail.split_once("\n/// Where a session tab would land inside a group workspace.")
        })
        .map(|(body, _)| body)
        .expect("the child Agent rail's view should remain inspectable");
    assert!(
        view.contains("cx.observe(workbench, |_, _, cx| cx.notify()).detach();"),
        "the rail renders workbench state, so it has to observe the workbench"
    );
    assert!(view.contains("this.render_child_agent_timeline_panel(window, cx)"));

    let panel = source
        .split_once(
            "    fn render_right_rail_panel(&mut self, cx: &mut Context<Self>) -> AnyElement {",
        )
        .and_then(|(_, tail)| tail.split_once("\n    fn right_rail_activity_order("))
        .map(|(body, _)| body)
        .expect("the right rail panel should remain inspectable");
    assert!(panel.contains("self.ensure_child_agent_rail_view(cx)"));
    assert!(panel.contains(".cached(StyleRefinement::default().size_full())"));
    // The rail may not be built inside the workbench's own render pass.
    assert!(!panel.contains("self.render_child_agent_timeline_panel(window, cx)"));
    let ensure = source
        .split_once("    fn ensure_child_agent_rail_view(")
        .and_then(|(_, tail)| tail.split_once("\n    fn ensure_timeline_view("))
        .map(|(body, _)| body)
        .expect("the rail's view boundary should remain inspectable");
    assert!(ensure.contains("self.child_agent_rail_view = Some(view.clone());"));
}

/// A borrowed view keeps its own Markdown surfaces, and evicts the coldest.
///
/// The child Agent rail paints another session's timeline through the same
/// builders, so its surfaces used to share — and evict from — the parent's
/// table. A surface dropped while it is on screen is rebuilt the next frame,
/// and rebuilding a text view repaints it from scratch, so the row blinked
/// for as long as the rail was open.
#[test]
fn markdown_surface_owners_and_eviction_are_recency_ordered() {
    let source = crate::app::app_source();
    let state = source
        .split_once("    fn markdown_text_state(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// The session whose timeline owns the Markdown surfaces")
        })
        .map(|(body, _)| body)
        .expect("the Markdown surface store should remain inspectable");
    assert!(state.contains("let owner = self.markdown_surface_owner();"));
    assert!(state.contains("markdown_surface_entry(self, &owner, id)"));
    assert!(state.contains("self.markdown_surface_table(&owner)"));
    assert!(state.contains(".min_by_key(|(_, entry)| entry.last_painted)"));
    // Key order is not a recency order: it dropped whatever sorted first.
    assert!(!state.contains("find(|candidate| candidate.as_str() != id)"));

    let owner = source
        .split_once("    fn markdown_surface_owner(&self) -> MarkdownSurfaceOwner {")
        .and_then(|(_, tail)| tail.split_once("\n    /// The table a session's Markdown surfaces"))
        .map(|(body, _)| body)
        .expect("the surface owner should remain inspectable");
    assert!(owner.contains("MarkdownSurfaceOwner::ChildAgent(session_id.as_str().to_string())"));
    assert!(owner.contains("MarkdownSurfaceOwner::BorrowedView"));
}

/// Every pane's timeline owns its own scroll state.
///
/// The list caches its measured row layout in its `ListState`, so a shared
/// state made the panes share one cache: a pane drew the other pane's row
/// heights (a shrunken timeline with a blank band) and picked up its scroll
/// offset when focus moved. The state is a field of `SessionView`, so the
/// isolation is now structural rather than an element id that has to be
/// kept unique by hand.
#[test]
fn every_pane_timeline_is_its_own_list() {
    let source = crate::app::app_source();
    let view = source
        .split_once("pub struct SessionView {")
        .and_then(|(_, tail)| tail.split_once("\n}"))
        .map(|(body, _)| body)
        .expect("the session view should remain inspectable");
    assert!(
        view.contains("timeline_scroll: gpui::ListState"),
        "the scroll state belongs to the view, so two panes cannot share it"
    );
    let surface = source
        .split_once("    fn render_timeline_surface(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_agent_workbench_for("))
        .map(|(body, _)| body)
        .expect("the transcript surface should remain inspectable");
    assert!(surface.contains("gpui::list("));
    assert!(
        !surface.contains("let timeline_list_id"),
        "the per-session element id is no longer what keeps the panes apart"
    );
    // The surface owns its element tree, so a scroll rebuilds it alone.
    let view = source
        .split_once("struct TimelineSurfaceView {")
        .and_then(|(_, tail)| tail.split_once("\n/// The child Agent rail's own render boundary."))
        .map(|(body, _)| body)
        .expect("the transcript surface's view should remain inspectable");
    assert!(view.contains("cx.observe(workbench, |_, _, cx| cx.notify()).detach();"));
    // The surface renders the transcript of its own session, not of whatever
    // view happens to be borrowed when it paints: one shared surface painted
    // the focused pane's conversation into every pane, at that pane's scroll
    // offset. See `a_pane_gets_its_own_transcript_surface`.
    assert!(
        view.contains("session_id: Option<VibexSessionId>"),
        "the surface has to know which session it draws"
    );
    assert!(view.contains("this.with_session_view_for_render(session_id.as_ref(),"));
    assert!(view.contains("this.render_timeline_surface(cx)"));
}

/// A drag that never leaves the pane it started in splits that pane, and a
/// pane that does not hold the keyboard can still start the drag.
#[test]
fn dragging_a_tab_within_its_own_pane_splits_it() {
    let source = crate::app::app_source();

    let track = source
        .split_once("    fn track_session_group_pane_drop(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Drops a sidebar session on a pane"))
        .map(|(body, _)| body)
        .expect("pane drop tracking should remain inspectable");
    assert!(track.contains("dragged_session_id: Option<&str>"));
    assert!(track.contains("self.session_group_session_pane(host, session_id).as_deref()"));
    // The region and the ownership check live in one helper, which the
    // tracker must delegate to; resolving a region for a pane the pointer is
    // not inside is the bug this file's region test pins down.
    assert!(track.contains("session_group_pane_drop_region(bounds, position, same_pane)"));

    // The tab drag hands its session to the tracker, so the tracker can tell
    // a same-pane drag from a cross-pane one.
    assert!(source.contains("let session_id = event.drag(cx).session_id.clone();"));
    assert!(source.contains("this.track_session_group_pane_drop(\n                        &host,\n                        &pane_id,\n                        Some(session_id.as_str()),"));

    // A tab in a pane that does not hold the keyboard must still be able to
    // start a drag: the capture handler focuses the pane without consuming
    // the press.
    let pane = source
        .split_once("    fn render_session_group_pane(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_session_group_pane_content("))
        .map(|(body, _)| body)
        .expect("group pane renderer should remain inspectable");
    let focus_on_down = pane
        .find("this.focus_session_group_pane(&host, &pane_id, cx);")
        .expect("a non-focused pane should focus on mouse down");
    let after = &pane[focus_on_down..];
    let handler_end = after.find("}))").expect("the capture handler should close");
    assert!(!after[..handler_end].contains("cx.stop_propagation()"));
}

/// A pane answers for a drag move only when the pointer is inside it.
///
/// GPUI calls every pane's drag-move listener on every move in the window,
/// so each pane resolves the same pointer against its own bounds and writes
/// one shared drop target. When a pane the pointer was never in could claim
/// that target, the pane painted last won every move: a tab dragged inside
/// its own pane landed on the no-op "merge into this pane" region — so
/// nothing happened — while a drag onto the pane that happened to paint last
/// still split. Both halves of that report come from this resolution.
#[test]
fn only_the_pane_under_the_pointer_resolves_a_drop_region() {
    // A 400x600 pane at (400, 100): the left half is x < 600, the tab strip
    // is y < 268, and the bottom band starts at y = 532.
    let pane = Bounds {
        origin: gpui::Point {
            x: px(400.0),
            y: px(100.0),
        },
        size: Size {
            width: px(400.0),
            height: px(600.0),
        },
    };
    let at = |x: f32, y: f32| point(px(x), px(y));

    // A pane the pointer is not inside resolves nothing, whichever region of
    // its own box the pointer would have landed in. This is what kept a drag
    // onto the pane under the cursor from being answered by another pane.
    assert_eq!(
        session_group_pane_drop_region(pane, at(900.0, 400.0), true),
        None
    );
    assert_eq!(
        session_group_pane_drop_region(pane, at(900.0, 400.0), false),
        None
    );
    assert_eq!(
        session_group_pane_drop_region(pane, at(500.0, 40.0), true),
        None
    );
    assert_eq!(
        session_group_pane_drop_region(pane, at(399.0, 400.0), false),
        None
    );

    // Inside the pane the edges keep their meaning: the bottom band wins over
    // the right half, the right half splits sideways, and the tab strip is
    // still a merge rather than a split, even for the pane's own tab.
    assert_eq!(
        session_group_pane_drop_region(pane, at(700.0, 600.0), true),
        Some(SessionGroupPaneDropRegion::Bottom)
    );
    assert_eq!(
        session_group_pane_drop_region(pane, at(700.0, 400.0), true),
        Some(SessionGroupPaneDropRegion::Right)
    );
    assert_eq!(
        session_group_pane_drop_region(pane, at(500.0, 150.0), true),
        Some(SessionGroupPaneDropRegion::TabGroup)
    );

    // The middle of the pane a tab already lives in is a request to split,
    // along whichever axis the pointer left the center on.
    assert_eq!(
        session_group_pane_drop_region(pane, at(500.0, 400.0), true),
        Some(SessionGroupPaneDropRegion::Right)
    );
    assert_eq!(
        session_group_pane_drop_region(pane, at(580.0, 330.0), true),
        Some(SessionGroupPaneDropRegion::Bottom)
    );
    // The same middle of a pane the tab does not live in just merges it.
    assert_eq!(
        session_group_pane_drop_region(pane, at(500.0, 400.0), false),
        Some(SessionGroupPaneDropRegion::Content)
    );
}

/// A row and a pane tab show the Agent the session's view runs, borrowed or
/// stored, so a focus change cannot fall back to the session's original one.
#[test]
fn session_rows_show_the_agent_their_view_runs() {
    let source = crate::app::app_source();
    let helper = source
        .split_once("    fn session_desired_agent_id(")
        .and_then(|(_, tail)| tail.split_once("\n    /// The borrowed view's composer textarea"))
        .map(|(body, _)| body)
        .expect("desired agent lookup should remain inspectable");
    assert!(helper.contains("self.view_session_id.as_ref().map(VibexSessionId::as_str)"));
    assert!(helper.contains(".runtime_selection"));
    assert!(helper.contains("self.session_views"));

    assert!(
        source.matches(".session_desired_agent_id(").count() >= 3,
        "the helper should serve the sidebar row, the search scan and the pane tab"
    );
}

/// A collapsed group reports its members' status in the same trailing
/// column a session row keeps for its own. With no status to report the
/// column carries the hover action cluster instead of a member count: the
/// avatars already say who is inside, so a number would repeat them.
#[test]
fn a_collapsed_group_reports_member_status_in_the_session_status_column() {
    let source = crate::app::app_source();

    let status = source
        .split_once("    fn session_group_status(")
        .and_then(|(_, tail)| tail.split_once("\n    fn session_group_avatars("))
        .map(|(body, _)| body)
        .expect("group status aggregation should remain inspectable");
    // The aggregate reuses the priority a workspace row already encodes.
    assert!(status.contains("sidebar_workspace_status("));
    assert!(status.contains("pending_user_request_ids"));
    assert!(status.contains("unread_agent_completion_session_ids"));
    assert!(status.contains("session_turn_pending(&session.id)"));
    assert!(status.contains("(status != SidebarWorkspaceStatus::Complete).then_some(status)"));

    let group_row = source
        .split_once("    fn render_sidebar_group(")
        .and_then(|(_, tail)| tail.split_once("\n    fn build_sidebar_group_menu("))
        .map(|(body, _)| body)
        .expect("sidebar group renderer should remain inspectable");
    // Collapsed is what decides whether the row speaks for its members.
    assert!(group_row.contains("let collapsed_status = collapsed"));
    assert!(group_row.contains("self.session_group_status(&group)"));
    // The status and the action cluster share one fixed-width trailing
    // column, the same one a session row uses.
    assert!(group_row.contains(".w(px(SIDEBAR_STATUS_COLUMN_WIDTH))"));
    let status_slot = group_row
        .find("sidebar_aggregate_status_indicator(")
        .expect("the group row should render the aggregate status");
    let actions_slot = group_row
        .find("sidebar-group-actions-{group_id}")
        .expect("the group row should carry the hover action cluster");
    assert!(status_slot < actions_slot);
    assert!(group_row.contains(".when_some(collapsed_status, |this, status| {"));
    assert!(group_row.contains("collapsed_status.is_none() && !renaming && reorder_enabled,"));
    // The member count is no longer painted; the cluster takes its slot.
    assert!(!group_row.contains("format!(\"{member_count}\")"));
    // The cluster is hover-only and shaped like the project row's:
    // collapse, more, new session — and the new-chat action aims the
    // new-session page at this group.
    assert!(group_row.contains(".invisible()"));
    assert!(group_row.contains(".group_hover(&hover_group, |style| style.visible())"));
    assert!(group_row.contains("sidebar-group-toggle-{group_id}"));
    assert!(group_row.contains("this.toggle_sidebar_group("));
    assert!(group_row.contains("sidebar-group-menu-{group_id}"));
    assert!(group_row.contains("sidebar-group-new-{group_id}"));
    assert!(group_row.contains("this.open_new_session_in_group("));
    assert!(group_row.contains("sidebar_new_session_for_group_label("));
    // While the row's own context menu is open the row keeps the hover
    // wash, the way a session row does.
    assert!(group_row.contains("SidebarContextMenuTarget::Group(group_id.clone())"));
    assert!(group_row.contains("theme::hover_wash(cx.theme().is_dark())"));
    // The group's auto-continue rides the ring's color instead of a second
    // glyph in the trailing column, which keeps the column holding one mark
    // at a time. A group that never chose follows its project default, so
    // the row resolves the effective answer once and both the ring and the
    // menu read it.
    assert!(
        group_row
            .contains(".unwrap_or_else(|| rt.project_auto_continue_enabled(&group.project_id))")
    );
    assert!(group_row.contains("auto_continue,"));
    assert!(!group_row.contains("rotate-ccw.svg"));

    assert_eq!(
        source
            .matches("\nconst SIDEBAR_STATUS_COLUMN_WIDTH: f32 = 76.0;")
            .count(),
        1
    );
    assert!(
        source
            .matches(".w(px(SIDEBAR_STATUS_COLUMN_WIDTH))")
            .count()
            >= 2,
        "the session row and the group row should share the status column"
    );
}

/// The group's own name titles its context menu, and a session joins a group
/// through a submenu instead of a flat list of every group.
#[test]
fn session_group_menus_title_the_group_and_nest_the_choices() {
    let source = crate::app::app_source();

    let group_menu = source
        .split_once("    fn build_sidebar_group_menu(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_folder("))
        .map(|(body, _)| body)
        .expect("group menu should remain inspectable");
    let title = group_menu
        .find("PopupMenuItem::label(group_name)")
        .expect("the group name should title the menu");
    let first_action = group_menu
        .find("Auto continue (all sessions)")
        .expect("the menu should still offer auto continue");
    assert!(title < first_action);
    assert!(
        !group_menu
            .trim_end()
            .ends_with("PopupMenuItem::label(group_name));\n        menu\n    }")
    );

    let session_menu = source
        .split_once("    fn render_sidebar_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_choice_popover("))
        .map(|(body, _)| body)
        .expect("session row should remain inspectable");
    assert!(session_menu.contains("submenu_with_icon("));
    assert!(session_menu.contains("\"Add to session group\""));
    assert!(session_menu.contains("move |mut submenu, _window, _cx|"));
}

/// Each painted pane owns a complete view and resolves its own requests.
///
/// The set is the painted panes, never the presentation's live budget or
/// whichever pane holds the keyboard: a pane that loses focus must keep
/// the conversation it is showing.
#[test]
fn group_panes_materialize_views_and_resolve_requests_for_their_own_session() {
    let source = crate::app::app_source();

    let ensure = source
        .split_once("    fn ensure_session_group_views(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Points the group workspace at the session")
        })
        .map(|(body, _)| body)
        .expect("group view materialization should remain inspectable");
    // Every painted pane materializes its view and history, and only the
    // painted panes do: a hidden tab still loads when it is selected.
    assert!(ensure.contains("layout.painted_session_ids()"));
    assert!(!ensure.contains("live_session_ids()"));
    assert!(ensure.contains("self.ensure_session_view(&session_id);"));
    assert!(ensure.contains("self.ensure_session_group_view_loaded(&session_id, cx);"));

    let pane = source
        .split_once("    fn render_session_group_pane(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_session_group_pane_content("))
        .map(|(body, _)| body)
        .expect("group pane rendering should remain inspectable");
    // Content is decided by the active session alone. Focus may gate the
    // composer, the find bar and the terminal hand-off, but never whether
    // the transcript is painted.
    assert!(pane.contains("match active_session_id.as_deref()"));
    assert!(!pane.contains("live_session_ids()"));
    assert!(!pane.contains("painted_session_ids()"));
    assert!(!pane.contains("Select this pane to load its conversation"));

    let load = source
        .split_once("    fn load_session_group_view(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Releases the views of sessions that just left a group.")
        })
        .map(|(body, _)| body)
        .expect("group view loading should remain inspectable");
    assert!(load.contains("fetch_authoritative_timeline_via_backend("));
    assert!(load.contains("session_group_view_loads"));
    assert!(load.contains("this.adopt_session_view_timeline(session_id, items)"));
    // The load is keyed by session id, so it cannot land in another view.
    assert!(!load.contains("session_generation"));

    let adopt = source
        .split_once("    fn adopt_session_view_timeline(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Re-derives the geometry of the borrowed view")
        })
        .map(|(body, _)| body)
        .expect("adopting a loaded timeline should remain inspectable");
    assert!(adopt.contains("replace_authoritative(session_id.clone(), items)"));
    assert!(adopt.contains("self.ensure_session_view(&session_id);"));
    assert!(adopt.contains("self.with_session_view(&session_id"));

    // The workspace materializes the member views before it lays out panes.
    let workspace = source
        .split_once("    fn render_session_group_workspace(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_session_group_node("))
        .map(|(body, _)| body)
        .expect("group workspace should remain inspectable");
    assert!(workspace.contains("self.ensure_session_group_views(host, cx);"));

    // The approval card captures its own session at paint time.
    let actions = source
        .split_once("    fn render_permission_response_actions(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_user_message_inline_content("))
        .map(|(body, _)| body)
        .expect("permission actions should remain inspectable");
    assert!(actions.contains("let resolve_session_id = self.timeline.session_id.clone();"));
    assert!(actions.contains("let Some(session_id) = resolve_session_id.clone() else {"));
    let compact_actions: String = actions.chars().filter(|ch| !ch.is_whitespace()).collect();
    assert!(compact_actions.contains("this.resolve_permission(session_id,"));
}

/// A terminal session in a group pane draws its PTY page.
///
/// A group pane used to render every member through the conversation
/// builder, so a native terminal tab showed the empty "start a
/// conversation" page: the terminal branch belonged to the single-session
/// column only. The pane now owns the same terminal page, before the
/// timeline borrow and before the empty-conversation fallback.
#[test]
fn a_terminal_group_pane_draws_its_terminal_page() {
    let source = crate::app::app_source();
    let content = source
        .split_once("    fn render_session_group_pane_content(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Puts a pane's own composer under its conversation.")
        })
        .map(|(body, _)| body)
        .expect("group pane content should remain inspectable");
    let terminal = content
        .find("if pane_session.is_terminal()")
        .expect("a terminal pane must be recognized");
    let borrow = content
        .find("self.borrow_session_view_unweighed(&pane_session_id)")
        .expect("an ACP pane still borrows its view");
    assert!(terminal < borrow);
    assert!(content.contains("self.render_session_terminal_page_for_session("));
    // The terminal page takes the pane whole: it must not be put under the
    // conversation composer wrapper.
    let terminal_branch = &content[terminal..borrow];
    assert!(terminal_branch.contains(".flex_1()"));
    assert!(!terminal_branch.contains("session_group_pane_with_composer("));
    // The page and the body take the session the pane names, not whatever
    // the sidebar selected.
    let page = source
        .split_once("    fn render_session_terminal_page_for_session(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// The surface the page frames, or the stand-in")
        })
        .map(|(body, _)| body)
        .expect("the per-session terminal page should remain inspectable");
    assert!(page.contains("session: AgentSession"));
    assert!(page.contains("self.render_session_terminal_body(session, focused, window, cx)"));
    let body = source
        .split_once("    fn render_session_terminal_body(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// What the page shows when the session has no running PTY.")
        })
        .map(|(body, _)| body)
        .expect("the terminal body should remain inspectable");
    assert!(body.contains("session: AgentSession"));
    assert!(!body.contains("self.selected_session()"));
}

/// Adopting a composer's parked geometry must not leave the prepaint
/// measurement looking changed forever: the hook notifies the workbench
/// only when the bounds actually moved.
#[gpui::test]
fn an_adopted_composer_geometry_reports_no_change(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let slot: Rc<RefCell<Option<Entity<VibexWorkbench>>>> = Rc::new(RefCell::new(None));
    let stored = slot.clone();
    let session_id = VibexSessionId::parse("session_geometry").unwrap();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let workbench = cx.new(|cx| {
            let ui_state = DesktopUiStateV1::default();
            let mut workbench =
                VibexWorkbench::with_initial_state(None, ui_state, None, window, cx);
            workbench.view_session_id = Some(session_id.clone());
            workbench
        });
        *stored.borrow_mut() = Some(workbench.clone());
        gpui_component::Root::new(workbench, window, cx)
    });
    let workbench = slot
        .borrow()
        .clone()
        .expect("the window built the workbench");
    workbench.update(cx, |this, _cx| {
        let bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(100.0), px(40.0)));
        assert!(
            this.record_composer_geometry(Some("session_geometry"), |geometry| {
                geometry.surface_bounds = Some(bounds)
            })
        );
        this.adopt_composer_geometry();
        assert!(
            !this.record_composer_geometry(Some("session_geometry"), |geometry| {
                geometry.surface_bounds = Some(bounds)
            }),
            "an unchanged measurement must not notify the workbench"
        );
    });
}

/// Every pane renders the same composer as the main workbench, reading its
/// own session's view, so several sessions can be driven at once.
#[test]
fn every_group_pane_renders_the_real_composer_for_its_own_session() {
    let source = crate::app::app_source();

    // The pane reuses the workbench composer instead of a second, simpler
    // one: there is exactly one composer implementation.
    let wrapper = source
        .split_once("\n    fn session_group_pane_with_composer(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Gives every painted pane a complete view"))
        .map(|(body, _)| body)
        .expect("pane composer wrapper should remain inspectable");
    assert!(wrapper.contains("composer: AnyElement"));
    assert!(!source.contains("\n    fn render_session_group_pane_composer("));
    assert!(!source.contains("\n    fn composer_input_for("));

    // Composing targets the pane's own session: the send path reads the
    // borrowed view's session, not the sidebar selection.
    let submit = source
        .split_once("\n    fn submit_composer(")
        .and_then(|(_, tail)| tail.split_once("\n    fn take_composer_message("))
        .map(|(body, _)| body)
        .expect("composer submission should remain inspectable");
    assert!(submit.contains(".view_session_id"));
    assert!(!submit.contains("selected_session_id"));

    let take = source
        .split_once("\n    fn take_composer_message(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Remote twin of"))
        .map(|(body, _)| body)
        .expect("composer message assembly should remain inspectable");
    assert!(take.contains("self.view_session_id.clone()?"));

    // Stopping acts on the borrowed view's session too.
    let interrupt = source
        .split_once("\n    fn interrupt_session_with_queue_behavior(")
        .and_then(|(_, tail)| tail.split_once("\n    fn continue_session("))
        .map(|(body, _)| body)
        .expect("interrupt should remain inspectable");
    assert!(interrupt.contains(".view_session_id.clone()"));

    // Every pane, focused or not, renders its own view and its own
    // composer. Focus decides the keyboard, never the content.
    let content = source
        .split_once("\n    fn render_session_group_pane_content(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Puts a pane's own composer under its conversation.")
        })
        .map(|(body, _)| body)
        .expect("group pane content should remain inspectable");
    // A pane borrows its own view for the render pass without re-weighing
    // it: the workspace hands every pane back through one weighed release
    // once the tree is built, and weighing per pane walked the previously
    // borrowed view's whole timeline once per pane, per frame.
    assert!(content.contains("self.borrow_session_view_unweighed(&pane_session_id)"));
    assert!(!content.contains("self.borrow_session_view(&pane_session_id)"));
    assert!(content.contains("self.render_agent_workbench_for(false, window, cx)"));
    // The composer is built while the pane's own view is borrowed.
    // Re-borrowing the primary between panes made a split store and reload a
    // view twice for every pane, every frame.
    assert!(
        content.contains(".ensure_composer_view(Some(&pane_session_id), focused, focused, cx)")
    );
    // The find bar is built in the same borrow, and only for the focused
    // pane: it searches that pane's conversation, so a bar in every pane
    // would put two live inputs on one query.
    assert!(content.contains("let conversation_find = focused"));
    assert!(content.contains(".then(|| self.render_conversation_find(cx))"));
    assert!(!content.contains("self.release_session_view();"));
    assert!(content.split_whitespace().collect::<String>().contains(
        "self.session_group_pane_with_composer(conversation,conversation_find,composer,window,cx"
    ));
    // The pane owns its element tree behind a cached view boundary, so it
    // also hands its own borrow back; the workspace only drops the views of
    // panes the layout no longer has.
    let pane_view = source
        .split_once("impl Render for SessionGroupPaneView {")
        .and_then(|(_, tail)| tail.split_once("\n/// Where a session tab would land"))
        .map(|(body, _)| body)
        .expect("the pane view should remain inspectable");
    assert!(pane_view.contains("this.render_session_group_pane(&host, pane, window, cx)"));
    assert!(pane_view.contains("this.release_session_view_unweighed();"));
    let workspace = source
        .split_once("    fn render_session_group_workspace(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_session_group_node("))
        .map(|(body, _)| body)
        .expect("group workspace should remain inspectable");
    assert!(workspace.contains(".retain(|(view_host, pane_id), _|"));
    // The group's name and merge action live in the title bar now, so the
    // workspace must not draw a second header of its own.
    assert!(!workspace.contains("session-group-merge-panes"));
    assert!(!workspace.contains("min_h_8()"));
    assert!(workspace.contains("view_host == host"));
    // Pane ids repeat across hosts, so a pane's view is found by its host
    // too: a pane id alone handed one group's view to the next group.
    let pane_view_lookup = source
        .split_once("    fn session_group_pane_view(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_session_group_node("))
        .map(|(body, _)| body)
        .expect("the pane view lookup should remain inspectable");
    assert!(pane_view_lookup.contains("let key = (host.clone(), pane_id.to_string());"));
    assert!(pane_view_lookup.contains("self.session_group_pane_views.get(&key)"));
    assert!(pane_view_lookup.contains("self.session_group_pane_views.insert(key, view.clone());"));
    assert!(workspace.contains("self.render_session_group_node(host, node, cx)"));
    assert!(!workspace.contains("self.release_session_view();"));
    // The rendered conversation is the pane's own session, never whatever
    // view happens to be borrowed.
    assert!(!content.contains("selected_session_id"));
    assert!(!content.contains("agent_session_view_cache"));
}

/// A pane lays out and paints its rows after the render pass handed its
/// view back, so the row renderer borrows that view again.
///
/// Without it every row a non-focused pane painted resolved its payloads,
/// its expansion state and its measured heights against the focused
/// session's view: the process run kept the first estimates, the slack it
/// left painted as a blank band, and switching focus rewrote the layout
/// because the measurements landed in whichever view was borrowed.
#[test]
fn group_pane_rows_render_against_the_panes_own_view() {
    let source = crate::app::app_source();

    // The virtual list closure carries the pane's session and borrows it
    // for the whole row build, which is where the payload lookups and the
    // height estimates happen.
    let timeline = source
        .split_once("        let timeline_render_session_id = self.timeline.session_id.clone();")
        .and_then(|(_, tail)| {
            tail.split_once("\n        let runtime_controls = self.render_runtime_controls(")
        })
        .map(|(body, _)| body)
        .expect("the timeline surface should remain inspectable");
    assert!(timeline.contains("this.with_session_view_for_render("));
    assert!(timeline.contains("timeline_render_session_id.as_ref(),"));
    let borrows = timeline
        .find("this.with_session_view_for_render(")
        .expect("the row build should borrow the pane's view");
    let renders = timeline
        .find("this.render_timeline_turn(")
        .expect("the row build should render the pane's turn");
    assert!(borrows < renders);

    // The windowed process run builds its units and records what they
    // measured during prepaint too, so it carries the session as well.
    let run = source
        .split_once("struct TimelineProcessRun {")
        .and_then(|(_, tail)| tail.split_once("\nimpl TimelineProcessRun {"))
        .map(|(body, _)| body)
        .expect("the process run should remain inspectable");
    assert!(run.contains("session_id: Option<VibexSessionId>,"));

    let build = source
        .split_once("                build_unit: Box::new(move |index, window, cx| {")
        .and_then(|(_, tail)| tail.split_once("\n    fn command_permission_rows_are_linked("))
        .map(|(body, _)| body)
        .expect("the process unit builder should remain inspectable");
    assert!(build.contains("this.with_session_view_for_render(build_session_id.as_ref(),"));

    let prepaint = source
        .split_once("        if !measurements.is_empty() {")
        .and_then(|(_, tail)| tail.split_once("\n    fn paint(\n        &mut self,"))
        .map(|(body, _)| body)
        .expect("the process run prepaint should remain inspectable");
    assert!(prepaint.contains("this.with_session_view_for_render(session_id.as_ref(),"));
    assert!(
        prepaint.contains("this.record_timeline_process_unit_heights(&units, &measurements, cx)")
    );

    // The swap is unweighed: it happens once per rendered row, and the
    // render pass already weighs every view it hands back.
    let swap = source
        .split_once("    fn with_session_view_for_render<R>(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Hands the borrowed view back to the store")
        })
        .map(|(body, _)| body)
        .expect("the render borrow should remain inspectable");
    assert!(swap.contains("self.borrow_session_view_unweighed(session_id)"));
    assert!(swap.contains("self.release_session_view_unweighed();"));

    let insert = source
        .split_once("    fn insert_session_view(&mut self, key: String, mut entry: SessionView) {")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Sessions whose view must survive eviction")
        })
        .map(|(body, _)| body)
        .expect("the transient insert should remain inspectable");
    assert!(insert.contains("self.session_views.insert(key.clone(), entry);"));
    assert!(!insert.contains("calculate_estimated_resident_bytes"));
    assert!(!insert.contains("pinned_session_view_ids"));
    assert!(!insert.contains("insert_bounded_session_view_with_pins"));

    // The timeline resolves its workspace from the view it renders, so a
    // pane never shows the focused pane's checkout or Agent.
    let file_changes = source
        .split_once("    fn agent_turn_file_changes_cached(")
        .and_then(|(_, tail)| tail.split_once("\n    /// File snapshots can be large,"))
        .map(|(body, _)| body)
        .expect("the turn file changes projection should remain inspectable");
    assert!(file_changes.contains("self\n            .view_session()"));
    assert!(!file_changes.contains("selected_session()"));

    let status = source
        .split_once("    fn render_agent_generation_status(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_controls("))
        .map(|(body, _)| body)
        .expect("the generation status renderer should remain inspectable");
    assert!(status.contains("self\n            .view_runtime_selection()"));

    // The composer renders for the borrowed view too: its cascade, its send
    // gate and its auto-continue countdown belong to the pane's own session,
    // not to whichever pane the sidebar selected.
    let composer = source
        .split_once("    fn render_composer(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_failure("))
        .map(|(body, _)| body)
        .expect("the composer renderer should remain inspectable");
    assert!(composer.contains("let selected_runtime = self.view_runtime_selection();"));
    assert!(!composer.contains("self.selected_runtime_selection()"));
    assert!(composer.contains("self.auto_continue_enabled(session_id)"));
    assert!(composer.contains("self.auto_continue_remaining_seconds(session_id)"));
}

/// There is exactly one copy of a session's view, and a fetch may only fill
/// a view that has no timeline yet: a stale fetched copy must never replace
/// the live view a pane is showing.
#[test]
fn a_session_view_is_filled_once_and_never_overwritten_by_a_stale_fetch() {
    let source = crate::app::app_source();

    let load = source
        .split_once("    fn load_session_group_view(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Releases the views of sessions that just left a group.")
        })
        .map(|(body, _)| body)
        .expect("group view loading should remain inspectable");
    // A view that already has a timeline is only reloaded when the caller
    // asks for a forced catch-up. The guard runs for every group member on
    // every frame, so it looks the session up borrowed and only allocates an
    // owned key when a fetch is really queued.
    assert!(load.contains("if loaded && !force {"));
    assert!(load.contains("self.session_group_view_loads.contains(session_id.as_str())"));
    assert!(load.contains(
        "self.session_group_view_loads\n            .insert(session_id.as_str().to_string());"
    ));

    // The store keeps one entry per session; borrowing removes it and
    // releasing puts the very same entry back, so the path is scoped to the
    // three borrow functions: a view is never copied on its way in or out.
    let borrow = source
        .split_once("    fn borrow_session_view(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// The session whose view is currently borrowed.")
        })
        .map(|(body, _)| body)
        .expect("view borrowing should remain inspectable");
    assert!(borrow.contains("self.session_views.remove(&key)"));
    assert!(borrow.contains("self.store_session_view(previous_key, previous)"));
    assert!(!borrow.contains(".cloned()"));
    assert!(!borrow.contains("contains_key"));
}

/// Selecting a member row has to move the group workspace with it, or the
/// pane keeps painting another session's live view under its tab strip.
#[test]
fn selecting_a_group_member_focuses_its_pane_and_tab() {
    let source = crate::app::app_source();
    let selection = source
        .split_once("    fn select_session_with_history(")
        .and_then(|(_, tail)| tail.split_once("\n    fn load_agent_session_timeline_remote("))
        .map(|(body, _)| body)
        .expect("session selection should remain inspectable");
    assert!(selection.contains("self.sync_session_group_focus(&session_id);"));

    let sync = source
        .split_once("    fn sync_session_group_focus(")
        .and_then(|(_, tail)| tail.split_once("\n    fn focus_session_group_pane("))
        .map(|(body, _)| body)
        .expect("group focus sync should remain inspectable");
    assert!(sync.contains("pane_containing_session(session_id.as_str())"));
    assert!(sync.contains("layout.focused_pane_id = pane_id.clone();"));
    assert!(sync.contains("layout.tree.focus_session(&pane_id, session_id.as_str());"));
    // A maximized workspace paints one pane, so the maximization has to
    // follow the selection.
    assert!(sync.contains("layout.maximized_pane_id = Some(pane_id);"));

    // Selecting a session borrows that session's own view, so the
    // selection and the rendered conversation cannot disagree.
    let selection = source
        .split_once("    fn select_session_with_history(")
        .and_then(|(_, tail)| tail.split_once("\n    fn load_agent_session_timeline_remote("))
        .map(|(body, _)| body)
        .expect("session selection should remain inspectable");
    assert!(selection.contains("let had_view = self.borrow_session_view(&session_id);"));
    assert!(!selection.contains("stash_current_agent_session_view"));

    // A pane is focused only when its *active* tab is the selected session,
    // so the highlighted tab and the conversation always agree.
    let pane = source
        .split_once("    fn render_session_group_pane(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_session_group_pane_content("))
        .map(|(body, _)| body)
        .expect("group pane renderer should remain inspectable");
    assert!(pane.contains("active_session_id.as_deref() == Some(selected.as_str())"));
    assert!(!pane.contains("pane.session_ids\n                .iter()\n                .any"));
}

/// A group pane's frame is a card edge, not a second divider.
///
/// A split stacks hairlines on its seam, so the resting frame stays well
/// under the authored `border` and hover clears it by a margin the eye reads
/// at a glance without changing the token.
#[test]
fn the_group_pane_frame_rests_quiet_and_answers_hover() {
    let border = gpui::hsla(0.58, 0.24, 0.62, 0.15);
    let rest = session_group_pane_frame(border, SESSION_GROUP_PANE_FRAME_REST_WEIGHT);
    let hovered = session_group_pane_frame(border, SESSION_GROUP_PANE_FRAME_HOVER_WEIGHT);

    // Hover has to be a highlight rather than a step of a hair, and it
    // brightens the resting hairline instead of recolouring it.
    assert!(hovered.a >= rest.a * 4.0);
    assert!((rest.a - border.a * SESSION_GROUP_PANE_FRAME_REST_WEIGHT).abs() < 1e-6);
    assert!((hovered.a - border.a * SESSION_GROUP_PANE_FRAME_HOVER_WEIGHT).abs() < 1e-6);
    for frame in [rest, hovered] {
        assert_eq!((frame.h, frame.s, frame.l), (border.h, border.s, border.l));
    }

    // A high-contrast border is already near the ceiling, so the weight has
    // to clamp to a valid alpha instead of asking for more than opaque.
    let strong = session_group_pane_frame(
        gpui::hsla(0.0, 0.0, 1.0, 0.9),
        SESSION_GROUP_PANE_FRAME_HOVER_WEIGHT,
    );
    assert_eq!(strong.a, 1.0);
}

/// A selected pane is marked inside its content, not by its frame.
///
/// The frame stays a quiet card edge and the strip carries no accent bar:
/// the composer the pane owns wears the focus ring, and a terminal pane
/// lights its own rounded window, the way an active pane is drawn in a
/// terminal multiplexer. The single-session column has no pane to mark, so
/// neither surface rings there.
#[test]
fn a_selected_group_pane_is_marked_by_its_content() {
    let source = crate::app::app_source();
    let pane = source
        .split_once("    fn render_session_group_pane(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_session_group_pane_content("))
        .map(|(body, _)| body)
        .expect("group pane renderer should remain inspectable");
    // The frame answers the pointer only; the tab strip keeps no accent bar.
    assert!(!pane.contains(".ring"));
    assert!(!pane.contains("SESSION_GROUP_PANE_FRAME_FOCUS_RING_ALPHA"));
    assert!(!pane.contains("primary.opacity(0.75)"));

    // A pane hands its focus to the composer it builds, which rings its box.
    let content = source
        .split_once("    fn render_session_group_pane_content(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Puts a pane's own composer under its conversation.")
        })
        .map(|(body, _)| body)
        .expect("group pane content should remain inspectable");
    assert!(
        content.contains(".ensure_composer_view(Some(&pane_session_id), focused, focused, cx)")
    );
    let composer = source
        .split_once("    fn render_composer(\n        &mut self,\n        window: &mut Window,\n        cx: &mut Context<Self>,\n        enabled: bool,\n        pane_focused: bool,\n    ) -> AnyElement {")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_failure("))
        .map(|(body, _)| body)
        .expect("composer renderer should keep the pane-focus argument");
    let composer_ring = composer
        .find("if pane_focused {")
        .expect("the composer must ask whether its pane holds the keyboard");
    assert!(composer[composer_ring..].contains("cx.theme().ring"));

    // A terminal pane lights its own window frame instead.
    let terminal = source
        .split_once("    fn render_session_terminal_page_for_session(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// The surface the page frames, or the stand-in")
        })
        .map(|(body, _)| body)
        .expect("the per-session terminal page should remain inspectable");
    let terminal_ring = terminal
        .find("if pane_focused {")
        .expect("the terminal page must ask whether its pane holds the keyboard");
    assert!(terminal[terminal_ring..].contains("cx.theme().ring"));
    // The single-session page has no pane to mark.
    assert!(source.contains(
        "self.render_session_terminal_page_for_session(session, true, false, window, cx)"
    ));
}

/// Selecting a pane hands the keyboard to the conversation inside it.
///
/// A click on an unselected pane focuses that pane, and the composer it
/// shows is where the caret then has to land. The request is stored by the
/// click and consumed by the pane's composer on the frame that builds its
/// textarea, because that textarea does not exist before the render.
#[test]
fn a_selected_group_pane_puts_the_caret_back_in_its_composer() {
    let source = crate::app::app_source();

    // Selecting a pane asks for the keyboard, naming the session the pane
    // shows rather than the pane itself: the composer is built per session.
    let focus_pane = source
        .split_once("    fn focus_session_group_pane(")
        .and_then(|(_, tail)| tail.split_once("\n    fn focus_session_group_tab("))
        .map(|(body, _)| body)
        .expect("pane focus should remain inspectable");
    assert!(focus_pane.contains("self.request_session_group_pane_keyboard(session_id)"));

    // A terminal pane takes the keyboard into its grid; a conversation
    // pane puts the caret back into its composer.
    let request = source
        .split_once("    fn request_session_group_pane_keyboard(")
        .and_then(|(_, tail)| tail.split_once("\n    fn focus_session_group_pane("))
        .map(|(body, _)| body)
        .expect("the keyboard hand-off should remain inspectable");
    assert!(request.contains("self.session_terminal_focus_request = Some"));
    assert!(request.contains("self.session_group_composer_focus_request = Some"));

    // The composer adopts the request and clears it, so a pane that stays
    // selected keeps the caret where the reader put it afterwards.
    let composer = source
        .split_once("    fn render_composer(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_failure("))
        .map(|(body, _)| body)
        .expect("composer renderer should remain inspectable");
    assert!(composer.contains("self.session_group_composer_focus_request.as_deref()"));
    assert!(composer.contains("self.session_group_composer_focus_request = None;"));
    assert!(composer.contains("input.update(cx, |input, cx| input.focus(window, cx));"));
}

/// A group pane's strip is the preview strip's sibling: the same metrics,
/// the same horizontal scroll and the same drag-to-reorder. A pane can hold
/// more tabs than fit, and the tabs are the only way to reach the ones it is
/// not showing.
#[test]
fn group_pane_tab_strip_scrolls_and_reorders_like_the_preview_strip() {
    let source = crate::app::app_source();
    let strip = source
        .split_once("    fn render_session_group_pane(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_session_group_pane_content("))
        .map(|(body, _)| body)
        .expect("group pane renderer should remain inspectable");

    // The folder bar owns the horizontal scroller and the wheel mapping, so
    // the strip only hands it the tracked handle.
    assert!(strip.contains("TabBar::new(format!(\"session-group-tab-bar-{pane_id}\"))"));
    assert!(strip.contains(".folder()"));
    assert!(strip.contains(".track_scroll(&tab_scroll)"));
    assert!(strip.contains(".selected_index(index)"));
    // The active tab has to be reachable without the user scrolling for it.
    assert!(strip.contains("tab_scroll.scroll_to_item(index)"));
    // A tab dropped on a sibling tab names its landing slot.
    assert!(strip.contains("SessionGroupTabDropTarget"));
    assert!(strip.contains("this.reorder_session_group_tab("));

    let reorder = source
        .split_once("    fn reorder_session_group_tab(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Records which edge of which pane a drag is hovering")
        })
        .map(|(body, _)| body)
        .expect("group tab reorder should remain inspectable");
    // One gesture covers both a reorder inside a pane and a move into
    // another pane's strip.
    assert!(reorder.contains("move_session_to_pane(session_id, pane_id)"));
    assert!(reorder.contains("reorder_pane_session("));
    assert!(reorder.contains("self.commit_pane_layout_change(host);"));
    let commit = source
        .split_once("    fn commit_pane_layout_change(")
        .and_then(|(_, tail)| tail.split_once("\n    fn "))
        .map(|(body, _)| body)
        .expect("the layout commit should remain inspectable");
    assert!(commit.contains("self.queue_ui_state();"));
}

/// The group pane's tab menu is the preview tab's menu minus the pane-only
/// maximize, so the two split entries read the same in both surfaces.
#[test]
fn group_pane_tab_menu_matches_the_preview_tab_menu() {
    let source = crate::app::app_source();
    let strip = source
        .split_once("    fn render_session_group_pane(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_session_group_pane_content("))
        .map(|(body, _)| body)
        .expect("group pane renderer should remain inspectable");

    assert!(strip.contains("icons/vibex/chevrons-right.svg"));
    assert!(strip.contains("icons/vibex/chevrons-down-up.svg"));
    assert!(!strip.contains("Maximize this pane"));
    assert!(!strip.contains("toggle_session_group_pane_maximized("));
}

/// A tab dragged out of the workspace and dropped on the sidebar takes its
/// session out of the group, which is the gesture the sidebar advertises
/// while the drag is over it.
#[test]
fn dragging_a_group_tab_to_the_sidebar_removes_it_from_the_group() {
    let source = crate::app::app_source();
    let sidebar = source
        .split_once("    fn render_agent_sidebar(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_root_children("))
        .map(|(body, _)| body)
        .expect("sidebar renderer should remain inspectable");

    assert!(sidebar.contains("session_group_tab_removal_active"));
    assert!(sidebar.contains("DragMoveEvent<SessionGroupTabDrag>"));
    assert!(sidebar.contains("this.remove_session_from_group_from_menu("));
    assert!(source.contains("session_group_tab_removal_active: bool"));
}

/// A shift/ctrl selection offers the group in the session menu, and the
/// sessions it holds are the ones the group is created from.
#[test]
fn multi_selected_sessions_offer_group_creation_in_the_menu() {
    let source = crate::app::app_source();
    let session = source
        .split_once("    fn render_sidebar_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_choice_popover("))
        .map(|(body, _)| body)
        .expect("session row renderer should remain inspectable");

    assert!(session.contains("self.sidebar_move_group_creation_candidates()"));
    assert!(session.contains("this.create_session_group_from_move_selection(window, cx)"));
    assert!(session.contains("sidebar_group_creation_menu_label("));

    let candidates = source
        .split_once("    fn sidebar_move_group_creation_candidates(")
        .and_then(|(_, tail)| tail.split_once("\n    fn sidebar_group_creation_candidates_for("))
        .map(|(body, _)| body)
        .expect("selection candidates should remain inspectable");
    // The click path and the batch path have to agree on what can become a
    // group, so both read the same scope check.
    assert!(candidates.contains("sidebar_group_creation_candidates_for(&selected)"));
}

/// Dropping a dragged session anywhere but inside the group it came from is
/// how the drag gesture removes it from that group.
#[test]
fn dragging_members_out_of_a_group_releases_them() {
    let source = crate::app::app_source();
    let finish = source
        .split_once("    fn finish_sidebar_session_drag(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Applies the group half"))
        .map(|(body, _)| body)
        .expect("session drag finish should remain inspectable");

    // The row the pointer released on decides which group keeps the
    // sessions. Reading the hover target instead kept a member of the group
    // the drag was leaving whenever the drop landed on one of the dragged
    // rows, which never updates that target — "leave the group" turned into
    // a no-op join.
    assert!(finish.contains("landed_on: Option<&str>"));
    assert!(finish.contains("let keep_group = landed_on.and_then(|session_id|"));
    assert!(finish.contains("apply_sidebar_session_group_drop("));
    assert!(!finish.contains("sidebar_session_drop_keep_group"));

    let session_row = source
        .split_once("    fn render_sidebar_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_choice_popover("))
        .map(|(body, _)| body)
        .expect("session row renderer should remain inspectable");
    assert!(session_row.contains("Some(drop_landed_on.as_str())"));
    assert!(session_row.contains("Some(release_landed_on.as_str())"));

    let release = source
        .split_once("    fn release_dragged_sessions_from_groups(")
        .and_then(|(_, tail)| tail.split_once("\n    fn start_sidebar_folder_drag("))
        .map(|(body, _)| body)
        .expect("group release should remain inspectable");
    assert!(release.contains("remove_sessions_from_group("));
    assert!(release.contains("release_group_session_views("));
    assert!(release.contains("group_of_session(session_id)"));
}

/// A child session's row is not a drag source.
///
/// Its place in the sidebar is its parent's branch, so there is nothing for
/// a drag to say about it. A row with no drag source of its own used to let
/// the press fall through to the project container behind it, which dragged
/// the whole project; the row claims the press instead, and the drag never
/// carries a child session even when a shift range puts one in the
/// selection.
#[test]
fn child_session_rows_are_not_drag_sources() {
    let source = crate::app::app_source();

    let child_row = source
        .split_once("    fn render_delegated_session_row(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// The ownership tree in the order the sidebar draws it.")
        })
        .map(|(body, _)| body)
        .expect("the child session row should remain inspectable");
    assert!(
        child_row.contains(".on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())")
    );
    assert!(!child_row.contains(".on_drag("));
    assert!(!child_row.contains("SidebarSessionDrag"));

    // The branch's page row is part of the same band.
    let page_action = source
        .split_once("    fn render_delegated_page_action(")
        .and_then(|(_, tail)| tail.split_once("\n    fn delegated_child_visible_in_branch("))
        .map(|(body, _)| body)
        .expect("the page action should remain inspectable");
    assert!(
        page_action.contains(".on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())")
    );

    let helper = source
        .split_once("    fn sidebar_session_is_delegated_child(")
        .and_then(|(_, tail)| tail.split_once("\n    /// The member rows of one group."))
        .map(|(body, _)| body)
        .expect("the child row rule should remain inspectable");
    assert!(helper.contains(".is_some_and(|node| node.parent_session_ref.is_some())"));

    let drag_ids = source
        .split_once("    fn sidebar_group_drag_session_ids(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Reorders the members of one group,"))
        .map(|(body, _)| body)
        .expect("the group drag payload should remain inspectable");
    assert!(drag_ids.contains(".filter(|id| !self.sidebar_session_is_delegated_child(id))"));

    let resolver = source
        .split_once("    fn dragged_group_session_ids(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Takes dragged sessions out of whatever group holds them.")
        })
        .map(|(body, _)| body)
        .expect("group drop resolution should remain inspectable");
    assert!(resolver.contains("&& !self.sidebar_session_is_delegated_child(session_id)"));
}

/// A delegated row is a session row, so it paints a session's status.
///
/// The child has no column of its own: it hands the shared builder the same
/// description a navigation row hands it — the session's resolved state,
/// its last message, the queued send it may be waiting for — read from the
/// live snapshot the runtime streams for the child. Nothing the ownership
/// node carries stands in for the session: its task phase moves when the
/// delegation record does, not when the session does. Unread is the one mark
/// a child leaves to the row above it.
#[test]
fn delegated_rows_paint_the_session_status_column_they_share_with_every_row() {
    let source = crate::app::app_source();

    let child_row = source
        .split_once("    fn render_delegated_session_row(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// The ownership tree in the order the sidebar draws it.")
        })
        .map(|(body, _)| body)
        .expect("the child session row should remain inspectable");
    assert!(child_row.contains("self.registered_session(&session_id)"));
    assert!(child_row.contains("self.sidebar_session_row_state(session)"));
    assert!(child_row.contains("self.render_sidebar_status_column("));
    assert!(child_row.contains("prefix: \"sidebar-delegated\","));
    assert!(child_row.contains("auto_continue_enabled: self.auto_continue_enabled_for"));
    assert!(child_row.contains("last_message_at_ms: session.last_message_at_ms"));
    assert!(child_row.contains("scheduled_at_ms: self.scheduled_message_at_for_row("));
    assert!(child_row.contains("has_unread_completion: false"));
    assert!(child_row.contains(".when_some(status_column, |row, column| row.child(column))"));
    // The row paints no part of the column itself: a mark, a label or a dot
    // built here would be the second scheme this row must not have.
    assert!(!child_row.contains("session_status_mark_for("));
    assert!(!child_row.contains("sidebar_attention_icon("));
    assert!(!child_row.contains("sidebar_status_dot("));
    assert!(!child_row.contains("sidebar_session_state_label("));
    assert!(!child_row.contains("SIDEBAR_STATUS_COLUMN_WIDTH"));
    assert!(!child_row.contains("delegation_node_status("));
    // Nothing in the tree describes a session's status twice: the row hands
    // the shared builder the same description every other row hands it.
    assert!(!child_row.contains("let status_mark"));
    assert!(!child_row.contains("let time_label"));
}

/// A session group is a row the user can file like any other.
///
/// The group row is a drag source of its own, but a drag source without a
/// target resolves to nothing: every surface a session or a folder can be
/// dropped on has to accept a group too, or the gesture silently ends.
#[test]
fn a_group_drag_is_accepted_by_the_surfaces_that_hold_it() {
    let source = crate::app::app_source();

    let folder = source
        .split_once("    fn render_sidebar_folder(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    fn render_sidebar_project_appearance_popover(")
        })
        .map(|(body, _)| body)
        .expect("folder renderer should remain inspectable");
    assert!(folder.contains("DragMoveEvent<SidebarGroupDrag>"));
    assert!(folder.contains("SidebarOrganizationItem::Group(drag_group_id)"));
    assert!(folder.contains(".on_drop(cx.listener(|this, drag: &SidebarGroupDrag"));

    // The group row orders itself against other groups, the session row
    // places it among the sessions of a band, and the project row is the
    // project's own root.
    let group_row = source
        .split_once("    fn render_sidebar_group(")
        .and_then(|(_, tail)| tail.split_once("\n    fn build_sidebar_group_menu("))
        .map(|(body, _)| body)
        .expect("sidebar group renderer should remain inspectable");
    assert!(group_row.contains("DragMoveEvent<SidebarGroupDrag>"));

    let project = source
        .split_once("    fn render_sidebar_project(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_workspace("))
        .map(|(body, _)| body)
        .expect("project renderer should remain inspectable");
    assert!(project.contains("DragMoveEvent<SidebarGroupDrag>"));
    assert!(project.contains("SidebarOrganizationScope::Project("));
    assert!(project.contains("project_root_target_project_id.clone()"));

    let sidebar = source
        .split_once("    fn render_agent_sidebar(")
        .and_then(|(_, tail)| tail.split_once("\n    fn build_sidebar_toolbar_more_menu("))
        .map(|(body, _)| body)
        .expect("sidebar renderer should remain inspectable");
    assert!(sidebar.contains(".on_drop(cx.listener(|this, drag: &SidebarGroupDrag"));
}

/// A session dragged onto a group member has to join that member's group.
///
/// The source row's release handler runs in the capture phase, which GPUI
/// dispatches before the row under the pointer sees the release in the
/// bubble phase. Resolving the drop there always won, so the row the user
/// dropped on found the drag state already taken and dropped the gesture —
/// the session visibly joined the group while the pointer moved, then
/// snapped back when the button came up. The release therefore defers, which
/// is what lets the target's own drop handler commit the move first.
#[test]
fn a_session_released_over_a_group_joins_it_instead_of_bouncing_back() {
    let source = crate::app::app_source();

    let row = source
        .split_once("    fn render_sidebar_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_choice_popover("))
        .map(|(body, _)| body)
        .expect("session row renderer should remain inspectable");
    let release_out = row
        .split_once(".on_mouse_up_out(")
        .and_then(|(_, tail)| tail.split_once(".on_drag(drag_payload"))
        .map(|(body, _)| body)
        .expect("the release-away handler should remain inspectable");
    // The away-from-row release must not resolve the drop itself: it hands
    // the gesture to the target first and only then finishes what nothing
    // claimed.
    assert!(release_out.contains("cx.defer_in(window, move |this, _, cx| {"));
    assert!(release_out.contains("this.finish_sidebar_session_drag("));
    assert!(!release_out.contains("landed_on: Some("));
    // The deferred call is what finishes a drop that landed on nothing, so
    // it must still name the row it came from and no landing row.
    assert!(release_out.contains("None,"));

    // The group row still owns the drop that commits the join.
    let group = source
        .split_once("    fn render_sidebar_group(")
        .and_then(|(_, tail)| tail.split_once("\n    fn build_sidebar_group_menu("))
        .map(|(body, _)| body)
        .expect("group renderer should remain inspectable");
    assert!(group.contains("this.finish_sidebar_session_drag_into_group("));
    assert!(group.contains(".on_drop("));
}

/// The new-session page offers the draft's folder, and only when the
/// project has one.
///
/// The control is the page's only writer of the filing target, so a folder
/// row's new-chat action pre-selects through it and the reader can change
/// the answer before sending. A project with no folders offers nothing,
/// because a control with no choice cannot answer the question it asks.
#[test]
fn the_new_session_page_offers_the_projects_folders() {
    let source = crate::app::app_source();

    let choices = source
        .split_once("    fn new_session_folder_choices(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Opens the new-session page on the project or Worktree")
        })
        .map(|(body, _)| body)
        .expect("folder choices should remain inspectable");
    // The list comes from the draft's project, not from every folder the
    // organization holds.
    assert!(choices.contains("folders_for_project(&project_id)"));
    // A folder scoped to another Worktree would never show the session, so
    // it is not offered.
    assert!(
        choices.contains(
            "folder.workspace_id.is_none() || folder.workspace_id == session_workspace_id"
        )
    );

    let setter = source
        .split_once("    fn set_new_session_folder(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Aims the draft at `group_id`"))
        .map(|(body, _)| body)
        .expect("the folder setter should remain inspectable");
    // A stale or foreign folder is refused rather than written. The guard
    // is formatted over several lines, so compare it without whitespace.
    assert!(setter.contains(".folder(folder_id)"));
    let guard = setter.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(guard.contains("folder.project_id == self .new_session_workspace .project_id"));

    // The page draws the control from the choices, so an empty list hides
    // it, and the control writes through the same setter the folder row
    // uses.
    let page = source
        .split_once("    fn render_new_session_panel(")
        .and_then(|(_, tail)| tail.split_once("\n    fn show_turn_preview_rail("))
        .map(|(body, _)| body)
        .expect("new-session panel should remain inspectable");
    assert!(page.contains("self.new_session_folder_choices()"));
    // The trigger is a ghost popover button, the same shape the project and
    // location triggers beside it use: the row answers one question three
    // times, so it must not read as three different kinds of control.
    assert!(page.contains("Button::new(\"new-session-folder-menu\")"));
    assert!(page.contains("Popover::new(\"new-session-folder-menu\")"));
    assert!(page.contains(".ghost()"));
    assert!(page.contains("Icon::new(IconName::ChevronDown)"));
    // The menu offers the project root as a real answer, so a draft can be
    // filed at the root without clearing a selection.
    assert!(page.contains("Button::new(\"new-session-folder-root\")"));
    assert!(page.contains("folder_has_choices.then(|| {"));
    // The control sits on the left, beside the project and location
    // triggers, rather than trailing the row.
    let control_row = page
        .split_once(".child(div().flex_none().child(workspace_button))")
        .and_then(|(_, tail)| tail.split_once(".when(has_agent_choices, |this| {"))
        .map(|(body, _)| body)
        .expect("the workspace control row should remain inspectable");
    assert!(control_row.contains(".when_some(folder_control, |this, folder_control| {"));
    assert!(control_row.contains("child(location_control)"));
    assert!(source.contains("this.set_new_session_folder(Some(folder_id), cx);"));
    assert!(source.contains("this.set_new_session_folder(None, cx);"));
    assert!(source.contains("self.set_new_session_folder(Some(folder_id.clone()), cx);"));
    // A session group is a filing destination like a folder: offered in
    // the same control with the layers glyph the sidebar's group rows
    // use, written through its own setter, and joined by the session the
    // draft creates.
    assert!(choices.contains("groups_for_project(&project_id)"));
    assert!(choices.contains("NewSessionFilingTarget::Group(group_id)"));
    assert!(page.contains("this.set_new_session_group(Some(group_id), cx);"));
    assert!(page.contains("this.set_new_session_group(None, cx);"));
    assert!(page.contains("sidebar_icon(\"icons/vibex/layers.svg\").size(px(14.0))"));
    let group_setter = source
        .split_once("    fn set_new_session_group(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// The folders and session groups the draft's project offers")
        })
        .map(|(body, _)| body)
        .expect("the group setter should remain inspectable");
    assert!(group_setter.contains(".group(group_id)"));
    assert!(group_setter.contains("Some(group.project_id.clone()) == draft_project_id"));
    // A draft is filed under a folder or a group, never both.
    assert!(setter.contains("self.new_session_group_id.take().is_some()"));
    assert!(group_setter.contains("self.new_session_folder_id.take().is_some()"));
    let group_filing = source
        .split_once("    fn file_new_session_in_group(")
        .and_then(|(_, tail)| tail.split_once("\n    fn probe_new_session_eligibility("))
        .map(|(body, _)| body)
        .expect("group filing should remain inspectable");
    assert!(group_filing.contains("self.add_sessions_to_group_from_menu("));
    let registration = source
        .split_once("    fn open_pending_new_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn update_pending_new_session_workspace("))
        .map(|(body, _)| body)
        .expect("pending new-session registration should remain inspectable");
    let file_group = registration
        .find("self.file_new_session_in_group(&session_id, cx);")
        .expect("a group-aimed draft should join its session");
    let reconcile = registration
        .find("self.reconcile_sidebar_state();")
        .expect("the sidebar should reconcile after the row exists");
    assert!(file_group < reconcile);
}

/// An expanded group draws a tree connector beside each member row.
///
/// The indent alone said "these rows belong to that group" only by
/// position. The connector says it in the tree language the rest of the
/// sidebar already uses, and it is painted over the indent rather than laid
/// out beside the row, so a member keeps the geometry of every other
/// session row.
#[test]
fn an_expanded_group_draws_a_tree_connector_beside_its_members() {
    let source = crate::app::app_source();

    let navigation = source
        .split_once("    fn render_group_navigation(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// The slot a session row keeps for its branch toggle")
        })
        .map(|(body, _)| body)
        .expect("group navigation should remain inspectable");
    assert!(navigation.contains("sidebar_group_tree_guide("));
    // The guide is an overlay on the row's own block, so the row is not
    // narrowed or shifted to make room for it.
    assert!(navigation.contains(".relative()"));
    assert!(navigation.contains(".child(sidebar_group_tree_guide("));
    assert!(!navigation.contains(".items_stretch()"));

    let guide = source
        .split_once("fn sidebar_group_tree_guide(")
        .and_then(|(_, tail)| {
            tail.split_once("\n/// The tint an unselected session row's title reads in.")
        })
        .map(|(body, _)| body)
        .expect("the group connector should remain inspectable");
    // The trunk stops at the last member's elbow instead of running into the
    // rows below the group.
    assert!(guide.contains("let trunk_height = if last {"));
    assert!(guide.contains("SIDEBAR_SESSION_ROW_HEIGHT / 2.0"));
    // Both segments share one trunk column and one theme tone.
    assert!(guide.contains("let trunk = cx.theme().border.opacity(0.70);"));
    assert!(guide.contains("SIDEBAR_GROUP_GUIDE_TRUNK_OFFSET"));
}

/// A group paints its member rows from its own order, so a drag that starts
/// on one of them reorders the group — it must not fall through to the
/// project row the group sits inside.
#[test]
fn dragging_a_group_member_reorders_the_group_it_is_painted_in() {
    let source = crate::app::app_source();

    let navigation = source
        .split_once("    fn render_group_navigation(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// The slot a session row keeps for its branch toggle")
        })
        .map(|(body, _)| body)
        .expect("group navigation should remain inspectable");
    // The rows are draggable and know the group they belong to.
    assert!(navigation.contains("reorder_enabled: bool"));
    assert!(navigation.contains("reorder_enabled,"));
    assert!(navigation.contains("Some(group_id),"));

    let drag = source
        .split_once("struct SidebarSessionDrag {")
        .and_then(|(_, tail)| tail.split_once("\nimpl Render for SidebarSessionDrag"))
        .map(|(body, _)| body)
        .expect("session drag payload should remain inspectable");
    assert!(drag.contains("group_id: Option<String>"));

    let drag_start = source
        .split_once("    fn start_sidebar_session_drag(")
        .and_then(|(_, tail)| tail.split_once("\n    fn preview_sidebar_session_reorder("))
        .map(|(body, _)| body)
        .expect("session drag setup should remain inspectable");
    // The band it previews is the group's own member list.
    assert!(drag_start.contains("let group_band = drag.group_id.as_deref()"));
    assert!(drag_start.contains("group.member_session_ids.clone()"));
    assert!(drag_start.contains("group_id: drag.group_id.clone(),"));

    let finish = source
        .split_once("    fn finish_sidebar_session_drag(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Applies the group half"))
        .map(|(body, _)| body)
        .expect("session drag finish should remain inspectable");
    // A drop inside the group it came from is an order change; a drop
    // anywhere else is the leave path the group half already owns.
    assert!(finish.contains("if state.group_id.is_some() && keep_group == state.group_id {"));
    assert!(finish.contains(
        "self.reorder_group_members(group_id, &state.session_ids, &target_id, after, cx);"
    ));

    let reorder = source
        .split_once("    fn reorder_group_members(")
        .and_then(|(_, tail)| tail.split_once("\n    fn start_sidebar_folder_drag("))
        .map(|(body, _)| body)
        .expect("group reorder should remain inspectable");
    assert!(reorder.contains(".reorder_group_members(group_id, moving_ids, target_id, after)"));
    assert!(reorder.contains("self.sync_user_session_group(group_id);"));
}

/// The rows the sidebar paints as selected are the rows a move acts on: the
/// current session's row wears the same wash as a move-selected row, so a
/// drag from any highlighted row has to carry all of them.
#[test]
fn the_rows_that_look_selected_are_the_rows_a_move_carries() {
    let source = crate::app::app_source();
    let helper = source
        .split_once("    fn sidebar_row_is_move_selected(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// The rows a move acts on, in a stable order.")
        })
        .map(|(body, _)| body)
        .expect("the row/selection rule should remain inspectable");
    assert!(helper.contains("if self.sidebar_move_selected_items.contains(item) {"));
    assert!(helper.contains("self.sidebar_move_selection_is_active()"));
    assert!(helper.contains(".selected_session_id"));

    let effective = source
        .split_once("    fn sidebar_move_selection_items(")
        .and_then(|(_, tail)| {
            tail.split_once(
                "\n    /// The items a drag carries: the whole selection, in sidebar order.",
            )
        })
        .map(|(body, _)| body)
        .expect("the effective selection should remain inspectable");
    assert!(effective.contains(".sidebar_move_selected_items"));
    assert!(effective.contains("items.push(item);"));

    let drag_items = source
        .split_once("    fn sidebar_drag_items(")
        .and_then(|(_, tail)| tail.split_once("\n    fn update_sidebar_move_selection("))
        .map(|(body, _)| body)
        .expect("drag payload builder should remain inspectable");
    assert!(drag_items.contains("if !self.sidebar_row_is_move_selected(primary) {"));
    assert!(drag_items.contains("let selected = self.sidebar_move_selection_items();"));
    assert!(!drag_items.contains("for selected in &self.sidebar_move_selected_items {"));

    let drag_start = source
        .split_once("    fn start_sidebar_session_drag(")
        .and_then(|(_, tail)| tail.split_once("\n    fn finish_sidebar_session_drag("))
        .map(|(body, _)| body)
        .expect("session drag setup should remain inspectable");
    assert!(drag_start.contains("&& self.sidebar_row_is_move_selected(&primary)"));
    assert!(drag_start.contains("self.sidebar_move_selected_items.insert(primary.clone());"));
    // A drag that starts on a row outside the selection carries that row
    // alone, so it must not write a selection of its own: the pointer only
    // has to slip past the drag threshold for the click the user meant to
    // become a drag, and the row it started on would then wear a second
    // selected wash next to the session that is still open.
    assert!(!drag_start.contains("update_sidebar_move_selection("));

    let session_row = source
        .split_once("    fn render_sidebar_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_choice_popover("))
        .map(|(body, _)| body)
        .expect("session row renderer should remain inspectable");
    assert!(session_row.contains(
        "let move_selected = is_focal && self.sidebar_row_is_move_selected(&session_item);"
    ));

    let group_drop = source
        .split_once("    fn dragged_group_session_ids(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Takes dragged sessions out of whatever group holds them.")
        })
        .map(|(body, _)| body)
        .expect("group drop resolution should remain inspectable");
    assert!(group_drop.contains("for selected in self.sidebar_move_selection_items() {"));
    // Only a drag that started on a painted row may widen to the selection:
    // a drag on any other row carries that row alone.
    assert!(group_drop.contains("if !self.sidebar_row_is_move_selected(&primary_item) {"));
    assert!(group_drop.contains("return payload_ids.to_vec();"));
}

/// A pointer that slips past the drag threshold while the user is clicking
/// used to leave a one-row selection behind that no longer matched the open
/// session, so two rows wore the same selected wash. The slip is the click
/// it replaced now, and it never writes a selection of its own.
#[test]
fn a_slipped_press_finishes_as_the_click_it_replaced() {
    let source = crate::app::app_source();
    let drag_start = source
        .split_once("    fn start_sidebar_session_drag(")
        .and_then(|(_, tail)| tail.split_once("\n    fn finish_sidebar_session_drag("))
        .map(|(body, _)| body)
        .expect("session drag setup should remain inspectable");
    assert!(!drag_start.contains("update_sidebar_move_selection("));

    let finish = source
        .split_once("    fn finish_sidebar_session_drag(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Applies the group half"))
        .map(|(body, _)| body)
        .expect("session drag finish should remain inspectable");
    assert!(finish.contains("let incidental_click = state.session_ids.len() == 1"));
    assert!(finish.contains("&& landed_on == Some(state.session_id.as_str())"));
    assert!(finish.contains("&& state.preview_ids == state.original_ids"));
    assert!(finish.contains("&& self.sidebar_organization_drop_target.is_none()"));
    assert!(finish.contains("&& self.sidebar_organization_root_drop_target.is_none()"));
    assert!(finish.contains("self.select_session(state.session_id.clone(), cx);"));
    // The click is finished before the drop, so a slip never reaches the
    // reorder or the group half of a drop.
    let click = finish
        .find("self.select_session(state.session_id.clone(), cx);")
        .expect("the slip branch should finish the click");
    let moving = finish
        .find("let moving = state")
        .expect("the drop should still resolve the rows it moves");
    assert!(click < moving);
}

/// A drop changes the group for every session the user selected, not just
/// the one the payload the row happened to carry.
#[test]
fn a_group_drop_covers_the_whole_selection() {
    let source = crate::app::app_source();
    let resolver = source
        .split_once("    fn dragged_group_session_ids(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Takes dragged sessions out of whatever group holds them.")
        })
        .map(|(body, _)| body)
        .expect("group drop resolution should remain inspectable");
    assert!(resolver.contains("for selected in self.sidebar_move_selection_items() {"));
    assert!(resolver.contains("let project_scopes = self.sidebar_row_scopes(&groups);"));
    assert!(resolver.contains("self.sidebar_move_selection_scope_matches("));
    assert!(resolver.contains("&primary_item,"));
    assert!(resolver.contains("&selected,"));

    let finish = source
        .split_once("    fn finish_sidebar_session_drag(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Applies the group half"))
        .map(|(body, _)| body)
        .expect("session drag finish should remain inspectable");
    assert!(finish.contains("let group_ids = if is_focal {"));
    assert!(finish.contains("self.dragged_group_session_ids(&state.session_ids)"));
    assert!(finish.contains("self.apply_sidebar_session_group_drop(&group_ids,"));
    assert!(!finish.contains("apply_sidebar_session_group_drop(&state.session_ids"));

    let into_group = source
        .split_once("    fn finish_sidebar_session_drag_into_group(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Adds one session to a group from the session's own menu.")
        })
        .map(|(body, _)| body)
        .expect("group row drop should remain inspectable");
    assert!(into_group.contains("let session_ids = self.dragged_group_session_ids(session_ids);"));
    assert!(
        into_group.contains("self.add_sessions_to_group_from_menu(group_id, &session_ids, cx)")
    );
}

#[test]
fn detailed_sidebar_falls_back_to_compact_for_non_git_projects() {
    let source = crate::app::app_source();
    let project = source
        .split_once("    fn render_sidebar_project(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_workspace("))
        .map(|(body, _)| body)
        .expect("project renderer should remain inspectable");

    assert!(project.contains("sidebar_project_uses_detailed_hierarchy("));
    assert!(source.contains("workspace.context.git_available"));
    assert!(source.contains("workspace.workspace.mode == WorkspaceMode::VibexWorktree"));
    assert!(project.contains("if detailed_hierarchy {"));
    assert!(project.contains("!detailed_hierarchy"));
    assert!(project.contains("self.render_sidebar_project_children("));
    assert!(!project.contains("match self.ui_state.sidebar.hierarchy_mode"));
    assert!(!project.contains("SIDEBAR_WORKSPACE_INDENT"));
}

#[test]
fn detailed_sidebar_shows_authoritative_worktrees_before_git_context_loads() {
    let project = ProjectRecord {
        id: ProjectId::new(),
        name: "Vibex".into(),
        root_path: "/repo".into(),
        created_at_ms: 1,
        updated_at_ms: 1,
    };
    let worktree = WorkspaceRecord {
        id: WorkspaceId::new(),
        project_id: project.id.clone(),
        root_path: "/repo/.worktrees/feature".into(),
        mode: WorkspaceMode::VibexWorktree,
        created_at_ms: 1,
        updated_at_ms: 1,
    };
    let projects = vibex_desktop_model::sidebar_project_projections(
        &[(project, worktree)],
        &[],
        &BTreeMap::new(),
        &[],
        &[],
        0,
        &BTreeSet::new(),
        "",
    );
    let workspaces = &projects[0].workspaces;

    assert!(!workspaces[0].context.git_available);
    assert!(sidebar_project_uses_detailed_hierarchy(
        SidebarHierarchyMode::Detailed,
        workspaces,
    ));
    assert!(!sidebar_project_uses_detailed_hierarchy(
        SidebarHierarchyMode::Compact,
        workspaces,
    ));
}

#[test]
fn worktree_unavailable_reason_is_localized_and_capability_aware() {
    let state = NewSessionWorkspaceState::default();
    assert_eq!(
        new_session_worktree_unavailable_reason(locale::ResolvedLocale::En, &state, None, true,)
            .as_deref(),
        Some("Choose a Project first")
    );
    assert_eq!(
        new_session_worktree_unavailable_reason(locale::ResolvedLocale::ZhCn, &state, None, false,)
            .as_deref(),
        Some("此客户端不支持创建 Worktree")
    );
    let mut probing_state = state.clone();
    probing_state.project_id = Some(ProjectId::new());
    assert_eq!(
        new_session_worktree_unavailable_reason(
            locale::ResolvedLocale::En,
            &probing_state,
            None,
            true,
        ),
        None
    );
}

#[test]
fn new_session_project_search_matches_tauri_fields_case_insensitively() {
    let project_id = ProjectId::parse("project_search").unwrap();
    let project = ProjectRecord {
        id: project_id.clone(),
        name: "Vibex Desktop".into(),
        root_path: "/home/user/code/vibex".into(),
        created_at_ms: 1,
        updated_at_ms: 1,
    };
    let workspace = WorkspaceRecord {
        id: WorkspaceId::parse("workspace_search").unwrap(),
        project_id,
        root_path: "/home/user/code/vibex/.worktrees/feature-menu".into(),
        mode: WorkspaceMode::VibexWorktree,
        created_at_ms: 1,
        updated_at_ms: 1,
    };

    assert!(project_workspace_matches_search(&project, &workspace, ""));
    assert!(project_workspace_matches_search(
        &project, &workspace, "desktop"
    ));
    assert!(project_workspace_matches_search(
        &project,
        &workspace,
        "home/user"
    ));
    assert!(project_workspace_matches_search(
        &project,
        &workspace,
        "feature-menu"
    ));
    assert!(!project_workspace_matches_search(
        &project, &workspace, "missing"
    ));
}

#[test]
fn title_bar_navigation_route_tracks_restorable_workbench_state() {
    let mut ui_state = DesktopUiStateV1::default();
    ui_state.workbench.active_tab = "management".to_string();
    ui_state.workbench.selected_workspace_id = Some("workspace_title_bar".to_string());
    ui_state.workbench.selected_file_path = Some("src/app.rs".to_string());
    ui_state.workbench.selected_git_path = Some("src/lib.rs".to_string());
    ui_state.terminal.selected_terminal_id = Some("terminal_title_bar".to_string());
    ui_state.workbench.right_rail_visible = false;
    let session_id = VibexSessionId::parse("session_title_bar").unwrap();

    let route = workbench_route(&ui_state, Some(&session_id));

    assert_eq!(route.workspace_id.as_deref(), Some("workspace_title_bar"));
    assert_eq!(route.session_id.as_deref(), Some("session_title_bar"));
    assert_eq!(route.primary_tab, "management");
    assert!(route.right_rail.is_empty());
    assert_eq!(route.selected_file_path.as_deref(), Some("src/app.rs"));
    assert_eq!(route.selected_git_path.as_deref(), Some("src/lib.rs"));
    assert_eq!(
        route.selected_terminal_id.as_deref(),
        Some("terminal_title_bar")
    );

    ui_state.workbench.right_rail_visible = true;
    ui_state.right_rail.selected_activity_id = Some("rail_plugin_custom_web".into());
    assert_eq!(
        workbench_route(&ui_state, Some(&session_id)).right_rail,
        "rail_plugin_custom_web"
    );
}

#[test]
fn html_data_image_capture_is_bounded_to_base64_images() {
    let encoded = BASE64_STANDARD.encode([137_u8, 80, 78, 71]);
    let html = format!(r#"<p><img src="data:image/png;base64,{encoded}"></p>"#);
    let (format, bytes) = decode_html_data_image(&html).expect("image data should decode");
    assert_eq!(format, gpui::ImageFormat::Png);
    assert_eq!(bytes, [137_u8, 80, 78, 71]);
    assert!(decode_html_data_image("<p>plain text</p>").is_none());
    assert!(decode_html_data_image("data:image/png;base64,not-base64!").is_none());
    // A bare URI — the form a message attachment carries — reads the same
    // way as the attribute it was originally extracted from.
    let bare = format!("data:image/png;base64,{encoded}");
    assert_eq!(
        decode_data_image(&bare),
        Some((gpui::ImageFormat::Png, [137, 80, 78, 71].to_vec()))
    );
}

#[test]
fn a_message_pictures_data_url_is_written_where_the_preview_can_read_it() {
    let home = tempfile::tempdir().unwrap();
    let bucket = home.path().join("clipboard-attachments");
    let encoded = BASE64_STANDARD.encode([137_u8, 80, 78, 71]);
    let attachment = MessageAttachment {
        label: "shot.png".into(),
        mime_type: Some("image/png".into()),
        uri: Some(format!("data:image/png;base64,{encoded}")),
        inline_text_offset: Some(0),
    };

    let path = message_attachment_image_file(&attachment, Some(&bucket))
        .expect("a data URL picture is materialised");
    assert_eq!(std::fs::read(&path).unwrap(), [137_u8, 80, 78, 71]);
    assert!(path.starts_with(&bucket));
    assert_eq!(
        path.extension().and_then(|extension| extension.to_str()),
        Some("png")
    );
    // The file is named by content, so asking twice writes once.
    assert_eq!(
        message_attachment_image_file(&attachment, Some(&bucket)),
        Some(path)
    );
}

#[test]
fn a_message_pictures_file_uri_is_already_a_path() {
    let attachment = MessageAttachment {
        label: "shot.png".into(),
        mime_type: Some("image/png".into()),
        uri: Some("file:///tmp/shot.png".into()),
        inline_text_offset: None,
    };
    // No clipboard bucket is passed: a URI that is already a path must not
    // need one, and a URI this client cannot read resolves to nothing
    // rather than pretending it has bytes.
    assert_eq!(
        message_attachment_image_file(&attachment, None),
        Some(std::path::PathBuf::from("/tmp/shot.png"))
    );
    let unreadable = MessageAttachment {
        uri: Some("remote-object://opaque".into()),
        ..attachment
    };
    assert_eq!(message_attachment_image_file(&unreadable, None), None);
}

#[test]
fn timeline_item_needs_inline_attachment_detail_tracks_remote_summary_markers() {
    let item = vibex_core::TimelineItem {
        id: vibex_core::TimelineItemId::new(),
        session_id: VibexSessionId::new(),
        sequence: 1,
        timestamp_ms: 1,
        source: vibex_core::TimelineSource::User,
        kind: vibex_core::TimelineItemKind::UserMessage,
        correlation_id: None,
        provider_correlation_id: None,
        redaction_state: vibex_core::TimelineRedactionState::None,
        execution_attribution: None,
        payload_depth: vibex_core::TimelinePayloadDepth::Detail,
        payload: vibex_core::TimelinePayload::UserMessage(UserMessagePayload {
            text: "check screenshot".into(),
            attachments: vec![MessageAttachment {
                label: "粘贴的图片.png".into(),
                mime_type: Some("image/png".into()),
                uri: Some("data:image/png;base64,iVBORw0KGgo=".into()),
                inline_text_offset: Some(0),
            }],
            ..Default::default()
        }),
    };
    assert!(
        !timeline_item_needs_inline_attachment_detail(&item),
        "a full detail item already carries inline image bytes"
    );
    let remote_summary = item.into_remote_summary();
    assert!(
        timeline_item_needs_inline_attachment_detail(&remote_summary),
        "a remote summary item with vibex-inline-attachment:// must be hydrated"
    );
}

#[test]
fn attachment_local_path_fast_rejects_data_and_remote_uris_and_parses_file_uris() {
    assert_eq!(
        attachment_local_path("file:///tmp/vibex%20shot.png"),
        Some("/tmp/vibex shot.png".to_string())
    );
    assert_eq!(
        attachment_local_path("FILE:///tmp/upper.png"),
        Some("/tmp/upper.png".to_string())
    );
    assert_eq!(
        attachment_local_path("/tmp/direct.png"),
        Some("/tmp/direct.png".to_string())
    );
    assert_eq!(
        attachment_local_path("C:\\Users\\demo\\shot.png"),
        Some("C:\\Users\\demo\\shot.png".to_string())
    );
    assert_eq!(attachment_local_path("https://example.com/shot.png"), None);
    assert_eq!(attachment_local_path("vibex-inline-attachment://0"), None);
    let large_data_uri = format!("data:image/png;base64,{}", "A".repeat(4 * 1024 * 1024));
    assert_eq!(attachment_local_path(&large_data_uri), None);
    assert_eq!(agent_file_operation_platform_path(&large_data_uri), None);
    assert_eq!(
        generated_image_preview_source(&large_data_uri, Some("/work")),
        None
    );
}

#[test]
fn materialize_remote_timeline_item_images_writes_cache_file_and_rewrites_uri() {
    let home = tempfile::tempdir().unwrap();
    let bucket = home.path().join("clipboard-attachments");
    let encoded = BASE64_STANDARD.encode([137_u8, 80, 78, 71, 13, 10, 26, 10]);
    let data_uri = format!("data:image/png;base64,{encoded}");
    let make_item = || vibex_core::TimelineItem {
        id: vibex_core::TimelineItemId::new(),
        session_id: VibexSessionId::new(),
        sequence: 7,
        timestamp_ms: 100,
        source: vibex_core::TimelineSource::User,
        kind: vibex_core::TimelineItemKind::UserMessage,
        correlation_id: None,
        provider_correlation_id: None,
        redaction_state: vibex_core::TimelineRedactionState::None,
        execution_attribution: None,
        payload_depth: vibex_core::TimelinePayloadDepth::Detail,
        payload: vibex_core::TimelinePayload::UserMessage(UserMessagePayload {
            text: "看截图".into(),
            attachments: vec![
                MessageAttachment {
                    label: "shot.png".into(),
                    mime_type: Some("image/png".into()),
                    uri: Some(data_uri.clone()),
                    inline_text_offset: Some(0),
                },
                MessageAttachment {
                    label: "notes.md".into(),
                    mime_type: Some("text/markdown".into()),
                    uri: Some("/work/notes.md".into()),
                    inline_text_offset: None,
                },
            ],
            ..Default::default()
        }),
    };

    // Without a cache bucket, the inline data URI stays intact as a fallback.
    let mut fallback_item = make_item();
    materialize_remote_timeline_item_images(&mut fallback_item, None);
    assert!(timeline_item_has_data_image_attachment(&fallback_item));

    // With a cache bucket, the base64 payload is written once to disk and
    // replaced with a lightweight `file://` URI.
    let mut hydrated_item = make_item();
    materialize_remote_timeline_item_images(&mut hydrated_item, Some(&bucket));
    assert!(!timeline_item_has_data_image_attachment(&hydrated_item));
    assert!(!timeline_item_needs_inline_attachment_detail(
        &hydrated_item
    ));

    let vibex_core::TimelinePayload::UserMessage(message) = &hydrated_item.payload else {
        panic!("expected UserMessage");
    };
    let rewritten_uri = message.attachments[0]
        .uri
        .as_deref()
        .expect("rewritten file URI");
    assert!(
        rewritten_uri.starts_with("file://"),
        "expected file:// URI, got {rewritten_uri}"
    );
    let local_path = attachment_local_path(rewritten_uri).expect("local path");
    assert!(Path::new(&local_path).starts_with(&bucket));
    assert_eq!(
        std::fs::read(&local_path).unwrap(),
        [137_u8, 80, 78, 71, 13, 10, 26, 10]
    );
    // Non-image attachments stay untouched.
    assert_eq!(
        message.attachments[1].uri.as_deref(),
        Some("/work/notes.md")
    );
}

#[test]
fn remote_data_uri_render_hotspots_avoid_eager_clipboard_and_full_uri_scans() {
    let source = crate::app::app_source();

    let attachment_local = source
        .split_once("fn attachment_local_path(")
        .and_then(|(_, tail)| tail.split_once("\nfn composer_attachment_from_message("))
        .map(|(body, _)| body)
        .expect("attachment_local_path should remain inspectable");
    let file_prefix_pos = attachment_local
        .find("eq_ignore_ascii_case(b\"file:\")")
        .expect("attachment_local_path must gate Url::parse on the file: prefix");
    let url_parse_pos = attachment_local
        .find("url::Url::parse(")
        .expect("attachment_local_path should still parse file: URLs");
    assert!(
        file_prefix_pos < url_parse_pos,
        "file: prefix guard must run before url::Url::parse"
    );

    let thumbnail = source
        .split_once("    fn user_message_attachment_thumbnail(")
        .and_then(|(_, tail)| tail.split_once("\n    fn user_message_body_max_width("))
        .map(|(body, _)| body)
        .expect("user_message_attachment_thumbnail should remain inspectable");
    assert!(
        !thumbnail.contains("to_ascii_lowercase"),
        "user_message_attachment_thumbnail must not lowercase full data URIs"
    );
    assert!(thumbnail.contains("vibex_core::is_data_image_uri"));

    let user_row = source
        .split_once("    fn render_user_message_row(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_child_agent_user_message_row("))
        .map(|(body, _)| body)
        .expect("render_user_message_row should remain inspectable");
    let on_click_pos = user_row
        .find(".on_click(move |_, _, cx| {\n                                    let copy_item = user_message_clipboard_item_with_mentions(")
        .expect("copy button should build clipboard item lazily inside on_click");
    assert_eq!(
        user_row
            .matches("user_message_clipboard_item_with_mentions(")
            .count(),
        1,
        "render_user_message_row must not eagerly serialize clipboard metadata during render"
    );
    assert!(on_click_pos > 0);

    let child_user_row = source
        .split_once("    fn render_child_agent_user_message_row(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_user_message_attachment_strip("))
        .map(|(body, _)| body)
        .expect("render_child_agent_user_message_row should remain inspectable");
    assert!(
        !child_user_row.contains("user_message_clipboard_item_with_mentions("),
        "render_child_agent_user_message_row must defer clipboard construction to the context menu"
    );
}

#[test]
fn local_timeline_load_and_live_paths_materialize_inline_data_images_off_ui_thread() {
    let home = tempfile::tempdir().expect("temp home");
    let bucket = home.path().join("clipboard-attachments");
    let mut jpeg_bytes = Vec::new();
    image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(4, 2, image::Rgb([10, 20, 30])))
        .write_to(&mut Cursor::new(&mut jpeg_bytes), image::ImageFormat::Jpeg)
        .expect("encode jpeg");
    // Verify case-insensitive DATA:Image/JPEG;BASE64,... handling too.
    let data_uri = format!(
        "  DATA:Image/JPEG;BASE64,{} ",
        BASE64_STANDARD.encode(&jpeg_bytes)
    );
    let make_item = || vibex_core::TimelineItem {
        id: vibex_core::TimelineItemId::new(),
        session_id: VibexSessionId::new(),
        sequence: 1,
        timestamp_ms: 100,
        source: vibex_core::TimelineSource::User,
        kind: vibex_core::TimelineItemKind::UserMessage,
        correlation_id: None,
        provider_correlation_id: None,
        redaction_state: vibex_core::TimelineRedactionState::None,
        execution_attribution: None,
        payload_depth: vibex_core::TimelinePayloadDepth::Detail,
        payload: vibex_core::TimelinePayload::UserMessage(UserMessagePayload {
            text: "local photo".into(),
            attachments: vec![MessageAttachment {
                label: "photo.jpg".into(),
                mime_type: Some("image/jpeg".into()),
                uri: Some(data_uri.clone()),
                inline_text_offset: Some(0),
            }],
            ..Default::default()
        }),
    };

    let mut fallback_items = vec![make_item()];
    materialize_timeline_items_images(&mut fallback_items, None);
    assert!(timeline_items_have_data_image_attachment(&fallback_items));

    let mut materialized_items = vec![make_item()];
    materialize_timeline_items_images(&mut materialized_items, Some(&bucket));
    assert!(!timeline_items_have_data_image_attachment(
        &materialized_items
    ));
    let vibex_core::TimelinePayload::UserMessage(msg) = &materialized_items[0].payload else {
        panic!("expected UserMessage");
    };
    let uri = msg.attachments[0].uri.as_deref().expect("rewritten uri");
    assert!(uri.starts_with("file://"));
    let local = attachment_local_path(uri).expect("local path");
    assert_eq!(std::fs::read(&local).expect("cached bytes"), jpeg_bytes);

    // Verify all local, remote, older-page, group, child, and live paths
    // wire clipboard-attachment materialization off the UI thread.
    let source = crate::app::app_source();
    for (name, opener, closer, needle) in [
        (
            "local timeline load",
            "    fn load_agent_session_timeline(",
            "\n    /// What the rail and a delegation preview read",
            "prepare_with_older_in(",
        ),
        (
            "remote timeline load",
            "    fn load_agent_session_timeline_remote(",
            "\n    /// `window` says how the read may answer",
            "prepare_with_older_in(",
        ),
        (
            "older timeline load",
            "    fn load_older_agent_timeline(",
            "\n    /// Merges an older page into the borrowed view.",
            "materialize_timeline_items_images(",
        ),
        (
            "group timeline load",
            "    fn load_session_group_view(",
            "\n    /// Releases the views of sessions that just left a group.",
            "materialize_timeline_items_images(",
        ),
        (
            "child agent timeline load",
            "    fn ensure_child_agent_timeline(",
            "\n    fn apply_child_agent_timeline_events(",
            "materialize_timeline_items_images(",
        ),
        (
            "local event stream",
            "    fn attach_event_stream(",
            "\n    fn toggle_runtime_manager(",
            "materialize_timeline_item_images(",
        ),
        (
            "poll fallback",
            "    fn start_agent_poll(",
            "\n    fn apply_live_timeline_batch(",
            "materialize_timeline_items_images(",
        ),
    ] {
        let body = source
            .split_once(opener)
            .and_then(|(_, tail)| tail.split_once(closer))
            .map(|(body, _)| body)
            .unwrap_or_else(|| panic!("{name} should remain inspectable"));
        assert!(
            body.contains(needle),
            "{name} must materialize inline data:image attachments off the UI thread ({needle})"
        );
    }
}

#[test]
fn render_user_message_row_avoids_per_frame_attachment_cloning_and_sync_decode() {
    let large_data_uri = format!("data:image/jpeg;base64,{}", "A".repeat(256 * 1024));
    let large_blob_uri = format!(
        "data:application/octet-stream;base64,{}",
        "B".repeat(64 * 1024)
    );
    let attachments = vec![
        MessageAttachment {
            label: "shot.jpg".into(),
            mime_type: Some("image/jpeg".into()),
            uri: Some(large_data_uri),
            inline_text_offset: Some(0),
        },
        MessageAttachment {
            label: "blob.bin".into(),
            mime_type: Some("application/octet-stream".into()),
            uri: Some(large_blob_uri),
            inline_text_offset: None,
        },
    ];

    // Display-order ordering returns borrowed references and original slot indexes.
    let ordered = user_message_attachments_in_display_order("check this", &attachments);
    assert_eq!(ordered.len(), 2);
    assert_eq!(ordered[0].0, 0);
    assert!(std::ptr::eq(ordered[0].1, &attachments[0]));
    assert_eq!(ordered[1].0, 1);
    assert!(std::ptr::eq(ordered[1].1, &attachments[1]));

    // Inline document actions store lightweight AttachmentIndex(0) instead of cloning
    // the large data URI, and unresolvable data: blobs never copy base64 into Markdown.
    let (doc, actions, _) = user_message_inline_document_with_mentions(
        "check this",
        &attachments,
        &[],
        &[],
        locale::ResolvedLocale::En,
        Some("/work/vibex"),
    );
    assert_eq!(
        actions.get("vibex-attachment:0"),
        Some(&UserMessageAttachmentAction::PreviewImage(
            UserMessageImagePreviewTarget::AttachmentIndex(0),
        ))
    );
    assert!(
        doc.len() < 1024,
        "inline user message markdown must not embed raw data: payloads (got {} bytes)",
        doc.len()
    );

    let source = crate::app::app_source();
    let resolve = source
        .split_once("    fn resolve_user_message_row_metadata<'a>(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_user_message_row("))
        .map(|(body, _)| body)
        .expect("resolve_user_message_row_metadata should remain inspectable");
    assert!(resolve.contains("&'a [MessageAttachment]"));
    assert!(!resolve.contains("message.attachments.clone()"));

    let menu_ctx = source
        .split_once("struct UserMessageMenuContext {")
        .and_then(|(_, tail)| tail.split_once("\nstruct AgentMessageMenuContext {"))
        .map(|(body, _)| body)
        .expect("UserMessageMenuContext should remain inspectable");
    assert!(!menu_ctx.contains("MessageAttachment"));

    let thumbnail = source
        .split_once("    fn user_message_attachment_thumbnail(")
        .and_then(|(_, tail)| tail.split_once("\n    fn user_message_body_max_width("))
        .map(|(body, _)| body)
        .expect("user_message_attachment_thumbnail should remain inspectable");
    assert!(
        !thumbnail.contains("data_url_image("),
        "thumbnail path must not synchronously decode data URIs on the UI thread"
    );
}

#[gpui::test]
fn user_message_4k_jpeg_thumbnails_downscale_off_thread_keep_full_res_preview_and_release_on_session_switch(
    cx: &mut gpui::TestAppContext,
) {
    struct ThumbnailRenderProbe {
        workbench: Entity<VibexWorkbench>,
        row: Option<TimelineRow>,
    }

    impl Render for ThumbnailRenderProbe {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let row = self.row.clone();
            self.workbench.update(cx, |this, cx| {
                this.release_preview_textures(window);
                if let Some(row) = row.as_ref() {
                    this.render_user_message_row(
                        row,
                        Some("turn-1"),
                        UserMessageTurnState {
                            latest: true,
                            complete: true,
                        },
                        window,
                        cx,
                    )
                } else {
                    div().into_any_element()
                }
            })
        }
    }

    cx.update(gpui_component::init);
    cx.update(gpui_tokio::init);
    let home = tempfile::tempdir().expect("temp home");
    let jpeg_path = home.path().join("4k-photo.jpg");
    let mut jpeg_bytes = Vec::new();
    image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
        3840,
        2160,
        image::Rgb([210, 60, 30]),
    ))
    .write_to(&mut Cursor::new(&mut jpeg_bytes), image::ImageFormat::Jpeg)
    .expect("encode 4k jpeg");
    std::fs::write(&jpeg_path, &jpeg_bytes).expect("write 4k jpeg");

    let mut png_2k_bytes = Vec::new();
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        2048,
        1024,
        image::Rgba([30, 120, 220, 255]),
    ))
    .write_to(&mut Cursor::new(&mut png_2k_bytes), image::ImageFormat::Png)
    .expect("encode 2k png");
    let inline_data_uri = format!(
        "data:image/png;base64,{}",
        BASE64_STANDARD.encode(&png_2k_bytes)
    );

    let session_a = VibexSessionId::parse("session_img_heavy").unwrap();
    let session_b = VibexSessionId::parse("session_regular").unwrap();
    let item_id = vibex_core::TimelineItemId::new();
    let file_uri = url::Url::from_file_path(&jpeg_path)
        .expect("file url")
        .to_string();
    let item = vibex_core::TimelineItem {
        id: item_id.clone(),
        session_id: session_a.clone(),
        sequence: 1,
        timestamp_ms: 1_000,
        source: vibex_core::TimelineSource::User,
        kind: vibex_core::TimelineItemKind::UserMessage,
        correlation_id: None,
        provider_correlation_id: None,
        redaction_state: vibex_core::TimelineRedactionState::None,
        execution_attribution: None,
        payload_depth: vibex_core::TimelinePayloadDepth::Detail,
        payload: vibex_core::TimelinePayload::UserMessage(UserMessagePayload {
            text: "inspect both images".into(),
            attachments: vec![
                MessageAttachment {
                    label: "4k-photo.jpg".into(),
                    mime_type: Some("image/jpeg".into()),
                    uri: Some(file_uri),
                    inline_text_offset: Some(0),
                },
                MessageAttachment {
                    label: "2k-inline.png".into(),
                    mime_type: Some("image/png".into()),
                    uri: Some(inline_data_uri),
                    inline_text_offset: None,
                },
            ],
            ..Default::default()
        }),
    };
    let (probe, cx) = cx.add_window_view(|window, cx| {
        let mut ui_state = DesktopUiStateV1::default();
        ui_state.appearance.locale = LocaleMode::En;
        let workbench =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        cx.observe(&workbench, |_, _, cx| cx.notify()).detach();
        ThumbnailRenderProbe {
            workbench,
            row: None,
        }
    });
    let workbench = probe.read_with(cx, |probe, _| probe.workbench.clone());

    // Drain the deferred startup hook from `with_initial_state` and cancel
    // its background runtime boot so it does not wipe our synthetic session.
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    let row = workbench.update(cx, |this, _| {
        this.boot_task = None;
        this.config = Some(vibex_desktop_runtime::DesktopRuntimeConfig::isolated_test(
            home.path(),
        ));
        this.selected_session_id = Some(session_a.clone());
        this.view_session_id = Some(session_a.clone());
        this.timeline
            .replace_authoritative(session_a.clone(), vec![item]);
        this.conversation_turns_cached()[0]
            .user_row
            .clone()
            .expect("projected user row")
    });
    probe.update(cx, |probe, cx| {
        probe.row = Some(row.clone());
        cx.notify();
    });

    // Frame 1: triggers off-UI-thread thumbnail decode without entering GPUI's
    // unbounded `loading_assets` cache.
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    let file_resource = gpui::ImageSource::Resource(gpui::Resource::Path(Arc::<Path>::from(
        jpeg_path.clone().into_boxed_path(),
    )));
    cx.update(|_, cx| {
        assert!(
            !file_resource.is_asset_cached(cx),
            "64x64 thumbnails must not decode full 4K files through GPUI loading_assets"
        );
    });

    // Finish off-UI-thread decodes and paint the compact thumbnails.
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });

    let (jpeg_thumb_weak, png_thumb_weak, jpeg_thumb_id, rev_after_ready) =
        workbench.update(cx, |this, cx| {
            let (attachments, _, _, _) = this.resolve_user_message_row_metadata(&row);
            let att0 = attachments[0].clone();
            let att1 = attachments[1].clone();
            let Some(UserMessageThumbnailSource::Ready(jpeg_thumb)) =
                this.user_message_attachment_thumbnail(&att0, cx)
            else {
                panic!("4K JPEG thumbnail should be Ready after background decode");
            };
            let Some(UserMessageThumbnailSource::Ready(png_thumb)) =
                this.user_message_attachment_thumbnail(&att1, cx)
            else {
                panic!("2K inline PNG thumbnail should be Ready after background decode");
            };
            assert_eq!(jpeg_thumb.size(0).width.0, 256);
            assert_eq!(jpeg_thumb.size(0).height.0, 144);
            assert_eq!(png_thumb.size(0).width.0, 256);
            assert_eq!(png_thumb.size(0).height.0, 128);
            assert!(
                !file_resource.is_asset_cached(cx),
                "4K file must still stay out of GPUI loading_assets when only thumbnails paint"
            );
            (
                Arc::downgrade(&jpeg_thumb),
                Arc::downgrade(&png_thumb),
                jpeg_thumb.id,
                this.view.user_message_thumbnail_cache.revision(),
            )
        });

    // Verify the compact thumbnail texture is uploaded in the window's atlas,
    // and re-rendering the row does not churn thumbnail cache revision.
    cx.update(|window, cx| {
        assert!(window.has_image_frame_atlas_entry(jpeg_thumb_id, 0));
        window.draw(cx).clear(cx);
    });
    workbench.read_with(cx, |this, _| {
        assert_eq!(
            this.view.user_message_thumbnail_cache.revision(),
            rev_after_ready,
            "steady-state re-renders must hit thumbnail cache without invalidation churn"
        );
    });

    // Clicking the thumbnail still opens the full-resolution 3840x2160 preview,
    // and closing it removes the full-res asset from GPUI's cache.
    workbench.update_in(cx, |this, window, cx| {
        let locator = this.user_message_row_attachment_locator(&row);
        this.open_user_message_attachment_for_row(
            Some(&locator),
            UserMessageAttachmentAction::PreviewImage(
                UserMessageImagePreviewTarget::AttachmentIndex(0),
            ),
            window,
            cx,
        );
        let preview = this
            .attachment_image_preview
            .as_ref()
            .expect("clicking thumbnail must open full-res preview");
        assert_eq!(preview.intrinsic_size, Some((3840, 2160)));
        assert_eq!(preview.image_source.as_ref(), jpeg_path.as_path());
        this.close_attachment_preview(cx);
        assert!(this.attachment_image_preview.is_none());
        assert!(!file_resource.is_asset_cached(cx));
    });

    // Switching away from the image-heavy session to a regular session releases
    // Session A's cached thumbnails and drops their GPU sprite-atlas tiles.
    workbench.update(cx, |this, cx| {
        this.selected_session_id = Some(session_b.clone());
        let _ = this.borrow_session_view(&session_b);
        this.release_inactive_session_view_image_resources(cx);
        let parked_a = this
            .session_views
            .get(session_a.as_str())
            .expect("session A parked");
        assert!(parked_a.user_message_thumbnail_cache.is_empty());
        assert!(parked_a.timeline_turn_views.is_empty());
        cx.notify();
    });
    probe.update(cx, |probe, cx| {
        probe.row = None;
        cx.notify();
    });

    // Draw one clean frame for Session B so GPUI's `finish_frame` evicts
    // the inactive sprite-atlas tiles dropped by `cx.drop_image`.
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            !window.has_image_frame_atlas_entry(jpeg_thumb_id, 0),
            "GPU atlas tile must be released after switching away from image-heavy session"
        );
    });
    workbench.read_with(cx, |this, _| {
        assert!(this.preview_texture_graveyard.is_empty());
    });
    assert_eq!(
        jpeg_thumb_weak.strong_count(),
        0,
        "retired JPEG thumbnail RenderImage must be deallocated"
    );
    assert_eq!(
        png_thumb_weak.strong_count(),
        0,
        "retired PNG thumbnail RenderImage must be deallocated"
    );

    // LRU eviction in the active session also retires evicted RenderImages to the graveyard
    // and drops them on the next frame.
    let first_weak = workbench.update(cx, |this, _| {
        let mut first_weak = None;
        for idx in 0..=USER_MESSAGE_THUMBNAIL_CACHE_LIMIT {
            let image = Arc::new(RenderImage::new(vec![image::Frame::new(
                image::RgbaImage::new(16, 16),
            )]));
            if idx == 0 {
                first_weak = Some(Arc::downgrade(&image));
            }
            let retired = this
                .view
                .user_message_thumbnail_cache
                .insert_ready_for_test(
                    user_message_thumbnails::UserMessageThumbnailKey::DataUri(idx as u64 + 100),
                    image,
                );
            this.retire_render_images(retired);
        }
        assert_eq!(this.preview_texture_graveyard.len(), 1);
        let first_weak = first_weak.expect("first weak");
        assert_eq!(first_weak.strong_count(), 1);
        first_weak
    });
    probe.update(cx, |_, cx| cx.notify());
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    workbench.read_with(cx, |this, _| {
        assert!(this.preview_texture_graveyard.is_empty());
    });
    assert_eq!(
        first_weak.strong_count(),
        0,
        "LRU-evicted thumbnail RenderImage must be deallocated after draw"
    );
}

#[test]
fn timeline_body_height_estimate_expands_for_long_markdown() {
    assert_eq!(estimated_wrapped_lines("", 72), 1);
    assert_eq!(estimated_wrapped_lines("short", 72), 1);
    assert_eq!(estimated_wrapped_lines(&"x".repeat(73), 72), 2);
    assert_eq!(estimated_wrapped_lines(&"line\n".repeat(40), 72), 40);
    assert!(estimated_markdown_body_height(&"line\n".repeat(40), 72) > 288.0);
    // Detail pre blocks stay bounded by their 160px max height.
    assert_eq!(estimated_pre_block_height(&"line\n".repeat(40)), 160.0);
    assert_eq!(estimated_pre_block_height("one line"), 36.0);
}

#[gpui::test]
fn reasoning_first_line_keeps_intrinsic_width_for_disclosure_control(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let measured_width = Rc::new(Cell::new(0.0));
    let observed_width = measured_width.clone();
    let (_, cx) = cx.add_window_view(|_, _| ReasoningFirstLineLayoutProbe { measured_width });

    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });

    assert!(
        observed_width.get() < 640.0,
        "intrinsic reasoning line width: {}",
        observed_width.get()
    );
}

#[gpui::test]
fn reasoning_connector_reaches_the_expanded_row_bottom(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let connector_top = Rc::new(Cell::new(0.0));
    let connector_bottom = Rc::new(Cell::new(0.0));
    let content_bottom = Rc::new(Cell::new(0.0));
    let observed_connector_top = connector_top.clone();
    let observed_connector_bottom = connector_bottom.clone();
    let observed_content_bottom = content_bottom.clone();
    let (_, cx) = cx.add_window_view(|_, _| ReasoningConnectorLayoutProbe {
        connector_top,
        connector_bottom,
        content_bottom,
    });

    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });

    assert!(
        observed_connector_bottom.get() - observed_connector_top.get() > 80.0,
        "reasoning connector height: {}",
        observed_connector_bottom.get() - observed_connector_top.get()
    );
    assert!(
        (observed_connector_bottom.get() - observed_content_bottom.get()).abs() <= 1.0,
        "connector bottom: {}, content bottom: {}",
        observed_connector_bottom.get(),
        observed_content_bottom.get()
    );
}

/// The window is the whole feature: the body has to be laid out at its
/// natural height, pushed up out of the box's top edge, and clipped there,
/// so what stays in view is the newest rows rather than the oldest.
#[gpui::test]
fn a_reasoning_window_keeps_the_newest_rows_and_clips_the_oldest(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let window_top = Rc::new(Cell::new(0.0));
    let window_bottom = Rc::new(Cell::new(0.0));
    let body_top = Rc::new(Cell::new(0.0));
    let body_bottom = Rc::new(Cell::new(0.0));
    let observed_window_top = window_top.clone();
    let observed_window_bottom = window_bottom.clone();
    let observed_body_top = body_top.clone();
    let observed_body_bottom = body_bottom.clone();
    let (_, cx) = cx.add_window_view(|_, _| ReasoningWindowLayoutProbe {
        window_top,
        window_bottom,
        body_top,
        body_bottom,
    });

    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });

    let window_height = observed_window_bottom.get() - observed_window_top.get();
    assert!(
        (window_height - REASONING_WINDOW_HEIGHT).abs() <= 1.0,
        "the window should be exactly as tall as its cap, got {window_height}"
    );
    let body_height = observed_body_bottom.get() - observed_body_top.get();
    assert!(
        body_height > REASONING_WINDOW_HEIGHT * 2.0,
        "the probe body should outgrow the window, got {body_height}"
    );
    assert!(
        observed_body_top.get() < observed_window_top.get(),
        "the oldest rows should sit above the window's top edge: body top {}, window top {}",
        observed_body_top.get(),
        observed_window_top.get()
    );
    assert!(
        (observed_body_bottom.get() - observed_window_bottom.get()).abs() <= 1.0,
        "the newest row should end where the window ends: body bottom {}, window bottom {}",
        observed_body_bottom.get(),
        observed_window_bottom.get()
    );
}

#[test]
fn streaming_timeline_height_waits_for_rendered_markdown_measurement() {
    let source = crate::app::app_source();
    let refresh = source
        .split_once("    fn refresh_last_timeline_size_incrementally(")
        .and_then(|(_, tail)| tail.split_once("\n    fn invalidate_timeline_render_caches("))
        .map(|(body, _)| body)
        .expect("streaming height refresh should remain inspectable");

    assert!(!refresh.contains("timeline_pending_turn_heights.clear"));
    assert!(!refresh.contains("timeline_measured_turn_heights.remove"));
    assert!(!refresh.contains("Rc::make_mut"));
    assert!(refresh.contains("(signature, current_height)"));
    assert!(refresh.trim_end().ends_with("false\n    }"));
}

#[test]
fn agent_timeline_polling_backs_off_and_recovers_after_content() {
    assert_eq!(
        agent_timeline_poll_interval(300, 0),
        Duration::from_millis(300)
    );
    assert_eq!(
        agent_timeline_poll_interval(300, 4),
        Duration::from_millis(300)
    );
    assert_eq!(
        agent_timeline_poll_interval(300, 5),
        Duration::from_millis(600)
    );
    assert_eq!(
        agent_timeline_poll_interval(300, 20),
        Duration::from_secs(2)
    );
    assert_eq!(
        agent_timeline_poll_interval(300, 0),
        Duration::from_millis(300)
    );
}

#[test]
fn agent_message_markdown_uses_the_timeline_scroll_without_an_inner_height_cap() {
    let source = crate::app::app_source();
    let renderer = source
        .split_once("    fn render_agent_message_row(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_thought_process_row("))
        .map(|(body, _)| body)
        .expect("agent message renderer should remain inspectable");

    assert!(!renderer.contains(".max_h(px(288.0))"));
    assert!(!renderer.contains(".overflow_y_scrollbar()"));
}

#[test]
fn timeline_runtime_attribution_only_appears_on_agent_response_hover() {
    let source = crate::app::app_source();
    let renderer = source
        .split_once("    fn render_timeline_turn(")
        .and_then(|(_, tail)| tail.split_once("\n    fn timeline_turn_execution_attribution("))
        .map(|(body, _)| body)
        .expect("timeline turn renderer should remain inspectable");

    assert!(renderer.contains(".group(runtime_hover_group.clone())"));
    assert!(renderer.contains(".opacity(0.0)"));
    assert!(renderer.contains(".group_hover(runtime_hover_group, |style|"));
    assert!(renderer.contains("style.opacity(1.0)"));
}

/// A turn whose own first row has not arrived must not show a duration.
///
/// The rows a later read adds to it are older than the ones on screen, so
/// the number would move under the reader every time a page landed — the
/// loading label holds the header still until the turn's start is here,
/// which is a window cut on a turn boundary, or a window whose read reported
/// the start it was cut above.
#[test]
fn a_turn_that_is_still_arriving_shows_its_loading_label() {
    let source = crate::app::app_source();
    let renderer = source
        .split_once("    fn render_timeline_turn(")
        .and_then(|(_, tail)| tail.split_once("\n    fn timeline_turn_execution_attribution("))
        .map(|(body, _)| body)
        .expect("timeline turn renderer should remain inspectable");

    assert!(renderer.contains("let leading_turn_incomplete ="));
    assert!(renderer.contains("is_first && self.timeline_starts_mid_turn"));
    assert!(renderer.contains("&& self.timeline.leading_turn_start.is_none();"));
    assert!(renderer.contains("strings.agent_turn_loading.to_string()"));
    // A turn whose start is loaded still reports what it worked for.
    assert!(renderer.contains("format!(\"{} {duration}\", strings.agent_worked_for)"));
}

/// A label-only attribution still resolves to the Agent's own mark.
///
/// The default display mode drops a streaming reasoning row from
/// `process_rows`, and that row is often the first attributed thing a turn
/// produces. The header then has no item to read an attribution from and
/// falls back to the turn's `Agent · account · model` string, whose first
/// segment is the Agent's *display label*. A brand mark is matched against
/// the id/label/command/preset identity, so passing the bare label through
/// misses whenever the label is not the slug — "DeepSeek Harness" does not
/// contain the `deepseek-harness` needle — and the header drew the default
/// robot until the thought settled. Both clients must route the fallback
/// label back through the catalogue, exactly as the row path already does.
#[test]
fn an_attribution_label_fallback_resolves_the_agent_mark() {
    let source = crate::app::app_source();
    let renderer = source
        .split_once("    fn render_timeline_turn(")
        .and_then(|(_, tail)| tail.split_once("\n    fn timeline_turn_execution_attribution("))
        .map(|(body, _)| body)
        .expect("timeline turn renderer should remain inspectable");

    assert!(renderer.contains("turn.runtime_attribution"));
    assert!(
        renderer.contains("self.agent_identity_for_label(label)"),
        "the label-only fallback must resolve through the catalogue"
    );
    assert!(
        !renderer.contains(".map(str::to_owned)"),
        "a raw attribution label must not be matched against a brand mark"
    );

    // The trap itself: the bare display label has no mark, while the
    // identity the catalogue builds for the same Agent does. An Agent whose
    // id is its slug and whose label is prose is the ordinary case.
    let deepseek = vibex_core::builtin_agent_definitions()
        .into_iter()
        .find(|definition| definition.id.as_str() == "deepseek-harness")
        .expect("the DeepSeek Harness catalog Agent should be defined");
    let agent = AgentSnapshotEntry::from_definition(&deepseek, None, None);
    assert!(agent_brand_asset(&agent.label).is_none());
    assert!(agent_brand_asset(&agent_brand_identity(&agent)).is_some());
}

#[test]
fn completed_agent_answers_keep_metadata_visible_and_actions_hover_only() {
    let source = crate::app::app_source();
    let turn_renderer = source
        .split_once("    fn render_timeline_turn(")
        .and_then(|(_, tail)| tail.split_once("\n    fn timeline_turn_execution_attribution("))
        .map(|(body, _)| body)
        .expect("timeline turn renderer should remain inspectable");
    assert!(turn_renderer.contains("render_agent_answer_metadata("));
    assert!(turn_renderer.contains("self.agent_identity_for_label"));
    assert!(turn_renderer.contains("runtime_agent_icon(identity)"));
    assert!(turn_renderer.contains("format!(\"{} {duration}\", strings.agent_worked_for)"));
    assert!(turn_renderer.contains("strings.agent_expand_process"));
    assert!(turn_renderer.contains("strings.agent_collapse_process"));

    let answer_renderer = source
        .split_once("    fn render_agent_message_row(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_thought_process_row("))
        .map(|(body, _)| body)
        .expect("agent answer renderer should remain inspectable");
    assert!(answer_renderer.contains("content_before_actions"));
    assert!(answer_renderer.contains("answer_metadata"));
    assert!(answer_renderer.contains(".justify_between()"));
    assert!(answer_renderer.contains(".when_some(answer_metadata"));
    assert!(answer_renderer.contains(".mt_2()"));
    assert!(answer_renderer.contains(".opacity(0.0)"));
    assert!(answer_renderer.contains(".group_hover(hover_group.clone()"));

    let metadata_renderer = source
        .split_once("    fn render_agent_answer_metadata(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_timeline_process_rows("))
        .map(|(body, _)| body)
        .expect("answer metadata renderer should remain inspectable");
    assert!(metadata_renderer.contains("runtime_agent_icon"));
    // The account is named through the helper, so it reads in the reader's
    // language rather than in the runtime's English; the model the row
    // prints beside it is a name the runtime already writes for the reader.
    assert!(metadata_renderer.contains("runtime_attribution_auth_label"));
    assert!(metadata_renderer.contains("model_label"));
    assert!(metadata_renderer.contains("format_compact_duration"));
    assert!(metadata_renderer.contains("icons/vibex/clock.svg"));
}

#[gpui::test]
fn long_agent_markdown_layout_exceeds_the_old_height_cap(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let measured_height = Rc::new(Cell::new(0.0));
    let observed_height = measured_height.clone();
    let body = (0..24)
        .map(|index| {
            format!(
                "## Section {index}\n\nThis paragraph contains enough generated content to wrap across the fixed-width Agent timeline surface."
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    let (_, cx) = cx.add_window_view(|_, _| LongMarkdownLayoutProbe {
        body,
        measured_height,
    });

    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });

    assert!(observed_height.get() > 288.0);
}

#[gpui::test]
fn user_message_bubble_wraps_long_raw_text_inside_the_timeline(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let measured_width = Rc::new(Cell::new(0.0));
    let measured_height = Rc::new(Cell::new(0.0));
    let observed_width = measured_width.clone();
    let observed_height = measured_height.clone();
    let (_, cx) = cx.add_window_view(|_, _| UserMessageBubbleLayoutProbe {
        body: format!(
            "first line\n\n  indented text\n{}",
            "unbroken-content-".repeat(24)
        ),
        timeline_width: 320.0,
        measured_width,
        measured_height,
    });

    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });

    assert!(
        observed_width.get() <= 320.0 * 0.78 + 0.5,
        "bubble width: {}",
        observed_width.get()
    );
    assert!(
        observed_height.get() > 72.0,
        "bubble height: {}",
        observed_height.get()
    );
}

/// The pill must never be shorter than the text it wraps.
///
/// The pill hugs its content, so its height comes from an intrinsic pass
/// that can wrap the body at a different width than the content box the
/// text finally paints in; the library's content surface then clips the
/// difference, which is exactly the reported "last line is cut" bubble.
/// [`user_message_body_max_width`] pins both passes to one width, and this
/// test holds the invariant against a plain text element measured at the
/// pill's own content width.
#[gpui::test]
fn user_message_bubble_covers_its_wrapped_text(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let json_line = format!(
        "{{\"code\":\"fail_to_fetch_task\",\"message\":\"{}\"}}",
        "0123456789abcdef".repeat(6)
    );
    let bodies = [
        "那就试下吧".to_string(),
        format!(
            "渠道 1\n就绪\n提供商:\nsinon\n上游引用:\n{json_line}\n最后同步:2026-09-23 10:29:37\n那就试下吧"
        ),
        format!(
            "我在 ssh cc_hyper_api host 里部署的 new-api，素材管理里上传了 asset_MJa3FlR1l1P10FxK1mP3b4OqenCqOgwq 这个素材，其显示的渠道为：\n{}\n然后我用：\ncurl -sS \"https://www.ccshort.cn/v1/videos\" \\\n -H \"Content-Type: application/json\" \\\n测试了三个渠道，其中 mints 报错：\n{json_line}\n那就试下吧",
            (1..=3)
                .map(|index| format!(
                    "渠道 {index}\n就绪\n提供商:\n{}\n上游引用:\n{json_line}\n最后同步:2026-09-23 10:2{index}:37",
                    ["sinon", "url", "mint"][index - 1]
                ))
                .collect::<Vec<_>>()
                .join("\n")
        ),
    ];
    for body in bodies {
        for list_width in [1013.0_f32, 1400.0] {
            for content_max_width in [None, Some(AGENT_CONTENT_NARROW_MAX_WIDTH)] {
                let body_max_width = user_message_body_max_width(
                    list_width,
                    content_max_width,
                    AGENT_TIMELINE_LIST_PADDING_X_PX,
                );
                let measured_column = Rc::new(Cell::new((0.0, 0.0, 0.0)));
                let measured_reference = Rc::new(Cell::new(0.0));
                let column_slot = measured_column.clone();
                let reference_slot = measured_reference.clone();
                let (_, cx) = cx.add_window_view(|_, _| UserMessageBubbleTextFitProbe {
                    body: body.clone(),
                    list_width,
                    row_height: 400.0,
                    content_max_width,
                    body_max_width,
                    measured_column: column_slot,
                    measured_reference: reference_slot,
                });
                cx.run_until_parked();
                for _ in 0..3 {
                    cx.update(|window, cx| {
                        let _ = window.draw(cx);
                    });
                }
                let (column_top, column_bottom, column_width) = measured_column.get();
                let reference = measured_reference.get();
                let pill_height = column_bottom
                    - column_top
                    - USER_MESSAGE_FIT_PROBE_ACTIONS_HEIGHT
                    - USER_MESSAGE_FIT_PROBE_COLUMN_GAP;
                assert!(
                    pill_height >= reference + 20.0 - 0.5,
                    "pill {pill_height} is shorter than its text {reference} at list {list_width}, max width {content_max_width:?}"
                );
                if let Some(body_max_width) = body_max_width {
                    assert!(
                        body_max_width
                            <= column_width - USER_MESSAGE_PILL_HORIZONTAL_INSET_PX + 0.5,
                        "body cap {body_max_width} exceeds the pill's content box {column_width}"
                    );
                }
            }
        }
    }
}

#[gpui::test]
fn user_message_body_cap_is_unknown_until_the_timeline_measures_itself() {
    // The cap must stay inside the pill's content box: the pill is the 78%
    // column, and its text sits inside the pill's px(14) padding and 1px
    // border.
    let list_width = 1013.0;
    let column =
        (list_width - AGENT_TIMELINE_LIST_PADDING_X_PX * 2.0) * USER_MESSAGE_COLUMN_WIDTH_RATIO;
    let cap = user_message_body_max_width(list_width, None, AGENT_TIMELINE_LIST_PADDING_X_PX)
        .expect("timeline width is known");
    assert!(
        cap <= column - USER_MESSAGE_PILL_HORIZONTAL_INSET_PX,
        "cap {cap} must stay inside the pill's content box"
    );
    assert!(cap > 0.0);

    // A bounded content width caps the row before the column does.
    let narrow = user_message_body_max_width(
        list_width,
        Some(AGENT_CONTENT_NARROW_MAX_WIDTH),
        AGENT_TIMELINE_LIST_PADDING_X_PX,
    )
    .expect("narrow content width still yields a cap");
    assert!(narrow < cap);

    // No timeline width means no cap: the first frame and the child-agent
    // panel keep the body unconstrained rather than guessing a width.
    assert_eq!(
        user_message_body_max_width(0.0, None, AGENT_TIMELINE_LIST_PADDING_X_PX),
        None
    );
    assert_eq!(
        user_message_body_max_width(f32::NAN, None, AGENT_TIMELINE_LIST_PADDING_X_PX),
        None
    );
    assert_eq!(
        user_message_body_max_width(
            USER_MESSAGE_BODY_MIN_MAX_WIDTH_PX,
            None,
            AGENT_TIMELINE_LIST_PADDING_X_PX
        ),
        None
    );
}

#[test]
fn bot_delegated_user_message_body_cap_reserves_accent_bar_inset() {
    let regular = user_message_body_max_width(1013.0, None, AGENT_TIMELINE_LIST_PADDING_X_PX)
        .expect("regular cap");
    let delegated =
        bot_delegated_user_message_body_max_width(1013.0, None, AGENT_TIMELINE_LIST_PADDING_X_PX)
            .expect("delegated cap");
    let expected_delta =
        BOT_DELEGATED_USER_MESSAGE_PILL_HORIZONTAL_INSET_PX - USER_MESSAGE_PILL_HORIZONTAL_INSET_PX;
    assert!(
        ((regular - delegated) - expected_delta).abs() < 0.01,
        "delegated cap {delegated} should be {expected_delta}px narrower than regular cap {regular}"
    );
    let column =
        (1013.0 - AGENT_TIMELINE_LIST_PADDING_X_PX * 2.0) * USER_MESSAGE_COLUMN_WIDTH_RATIO;
    assert!(delegated <= column - BOT_DELEGATED_USER_MESSAGE_PILL_HORIZONTAL_INSET_PX);
    assert_eq!(
        bot_delegated_user_message_body_max_width(0.0, None, AGENT_TIMELINE_LIST_PADDING_X_PX),
        None
    );
    assert_eq!(
        bot_delegated_user_message_body_max_width(f32::NAN, None, AGENT_TIMELINE_LIST_PADDING_X_PX),
        None
    );
}

#[test]
fn folded_user_message_body_folds_only_long_messages() {
    // Short messages and messages right at the line threshold stay unfolded.
    assert!(folded_user_message_body("Fix the user bubble clipping.").is_none());
    let twelve_lines = (1..=USER_MESSAGE_FOLD_TRIGGER_LINES)
        .map(|idx| format!("line {idx}"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(folded_user_message_body(&twelve_lines).is_none());

    // Multi-line messages past the threshold fold to the preview line count
    // and report the hidden line count accurately.
    let sixteen_lines = (1..=16)
        .map(|idx| format!("line {idx}: payload"))
        .collect::<Vec<_>>()
        .join("\n");
    let folded_lines =
        folded_user_message_body(&sixteen_lines).expect("16-line message should fold");
    assert_eq!(
        folded_lines.preview.lines().count(),
        USER_MESSAGE_FOLD_PREVIEW_LINES
    );
    assert_eq!(
        folded_lines.hidden_lines,
        16 - USER_MESSAGE_FOLD_PREVIEW_LINES
    );
    assert!(folded_lines.hidden_chars > 0);

    // Long single-paragraph prose (> trigger chars) folds cleanly near the
    // char budget without splitting mid-word when whitespace is available.
    let long_prose = "word ".repeat(200);
    let folded_prose = folded_user_message_body(&long_prose).expect("1000-char prose should fold");
    assert!(folded_prose.preview.chars().count() <= USER_MESSAGE_FOLD_PREVIEW_CHARS);
    assert!(!folded_prose.preview.ends_with("wo"));
    assert!(folded_prose.hidden_chars >= USER_MESSAGE_FOLD_MIN_HIDDEN_CHARS);

    // Long CJK text without ASCII spaces folds safely on a UTF-8 char boundary.
    let long_cjk = "测试用户气泡长文本折叠边界是否安全不会切坏字符。".repeat(40);
    let folded_cjk = folded_user_message_body(&long_cjk).expect("long CJK message should fold");
    assert!(folded_cjk.preview.chars().count() <= USER_MESSAGE_FOLD_PREVIEW_CHARS);
    assert!(folded_cjk.hidden_chars >= USER_MESSAGE_FOLD_MIN_HIDDEN_CHARS);

    // A message whose tail after the preview cut is tiny does not waste
    // vertical space on a fold toggle.
    let tiny_tail = format!(
        "{}\nshort tail",
        "x".repeat(USER_MESSAGE_FOLD_PREVIEW_CHARS + 20)
    );
    assert!(folded_user_message_body(&tiny_tail).is_none());
}

#[gpui::test]
fn bot_delegated_user_message_bubble_covers_its_wrapped_text(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let body = "先帮我检查一下今天在飞书群里同步的排查日志，特别是 bot 代发长消息在气泡里右侧和底部是否会出现文字裁切的问题，如果出现换行高度不足，请一并确认折叠展开逻辑以及虚拟列表估算高度。".repeat(3);

    for (list_width, content_max_width) in [
        (1013.0, None),
        (1013.0, Some(AGENT_CONTENT_NARROW_MAX_WIDTH)),
        (1400.0, None),
    ] {
        let measured_bubble = Rc::new(Cell::new((0.0, 0.0, 0.0)));
        let measured_column_width = Rc::new(Cell::new(0.0));
        let measured_reference = Rc::new(Cell::new(0.0));
        let observed_bubble = measured_bubble.clone();
        let observed_column = measured_column_width.clone();
        let observed_reference = measured_reference.clone();
        let body_max_width = bot_delegated_user_message_body_max_width(
            list_width,
            content_max_width,
            AGENT_TIMELINE_LIST_PADDING_X_PX,
        );
        let (_, window_cx) = cx.add_window_view(|_, _| BotDelegatedUserMessageBubbleTextFitProbe {
            body: body.clone(),
            list_width,
            row_height: 800.0,
            content_max_width,
            body_max_width,
            measured_bubble,
            measured_column_width,
            measured_reference,
        });
        window_cx.run_until_parked();
        for _ in 0..3 {
            window_cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
        }
        let (top, bottom, bubble_width) = observed_bubble.get();
        let column_width = observed_column.get();
        let reference = observed_reference.get();
        let pill_height = bottom - top;
        let body_max_width = body_max_width.expect("delegated body cap");
        assert!(
            body_max_width
                <= column_width - BOT_DELEGATED_USER_MESSAGE_PILL_HORIZONTAL_INSET_PX + 0.5,
            "delegated body cap {body_max_width} exceeded available content width in column {column_width}"
        );
        assert!(
            bubble_width <= column_width + 0.5,
            "delegated bubble width {bubble_width} overflowed column {column_width}"
        );
        assert!(
            pill_height >= reference + 20.0 - 0.5,
            "delegated pill height {pill_height} at list_width={list_width} clipped wrapped text height {reference}"
        );
    }
}

/// The session gutters answer to the pane, not to the content cap: every
/// width mode keeps them, and only a pane too narrow for the minimum column
/// gives them back. A rail-enabled pane pins the preview rail inside the
/// left gutter whenever that lane fits, and falls back to the hover reveal
/// when it does not.
#[test]
fn session_content_insets_keep_the_gutters_and_pin_the_rail_only_when_it_fits() {
    let inset = AGENT_TIMELINE_LIST_PADDING_X_PX;
    let rail_inset = AGENT_TURN_PREVIEW_RAIL_WIDTH + AGENT_TURN_PREVIEW_RAIL_CONTENT_GAP_PX;
    let rail_floor = rail_inset * 2.0 + AGENT_SESSION_CONTENT_MIN_WIDTH_PX;

    // A pane wide enough for the rail lane pins the rail inside the left
    // gutter, and mirrors that gutter on the right so the column stays
    // centered.
    let wide = session_content_insets(Some(rail_floor), inset, true);
    assert_eq!(wide.horizontal, rail_inset);
    assert!(wide.rail_pinned);

    // One pixel under the rail lane the gutter narrows to the list's own
    // padding and the rail reveals itself on hover instead.
    let narrow = session_content_insets(Some(rail_floor - 1.0), inset, true);
    assert_eq!(narrow.horizontal, inset);
    assert!(!narrow.rail_pinned);

    // Without the rail the gutter is always the list's own padding.
    let plain = session_content_insets(Some(rail_floor), inset, false);
    assert_eq!(plain.horizontal, inset);
    assert!(!plain.rail_pinned);

    // Under the minimum column the gutter is given back entirely.
    let tight = session_content_insets(
        Some(inset * 2.0 + AGENT_SESSION_CONTENT_MIN_WIDTH_PX - 1.0),
        inset,
        false,
    );
    assert_eq!(tight.horizontal, 0.0);
    assert!(!tight.rail_pinned);

    // Before the pane reports a width, the first paint assumes the
    // comfortable case rather than flashing an edge-to-edge column.
    let unmeasured = session_content_insets(None, inset, true);
    assert_eq!(unmeasured.horizontal, rail_inset);
    assert!(unmeasured.rail_pinned);

    // A degenerate inset falls back to the list's own padding.
    assert_eq!(
        session_content_insets(Some(rail_floor), f32::NAN, false).horizontal,
        inset
    );
}

#[gpui::test]
fn user_message_bubble_preserves_a_single_input_line_when_width_is_available(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_component::init);
    let measured_width = Rc::new(Cell::new(0.0));
    let measured_height = Rc::new(Cell::new(0.0));
    let observed_width = measured_width.clone();
    let observed_height = measured_height.clone();
    let timeline_width = 720.0;
    let (_, cx) = cx.add_window_view(|_, _| UserMessageBubbleLayoutProbe {
        body: "现在触发继续按钮栏的时机是什么？不用建任务，直接回答我".into(),
        timeline_width,
        measured_width,
        measured_height,
    });

    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });

    assert!(
        observed_width.get() <= timeline_width * 0.78 + 0.5,
        "bubble width: {}",
        observed_width.get()
    );
    assert!(
        observed_width.get() >= 220.0,
        "single-line bubble should expand to its content width: {}",
        observed_width.get()
    );
    assert!(
        observed_height.get() <= 44.5,
        "single-line bubble height: {}",
        observed_height.get()
    );
}

#[gpui::test]
fn goal_badge_rides_the_bubble_edge_instead_of_the_first_line(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let is_goal_message = Rc::new(Cell::new(false));
    let mark_center = Rc::new(Cell::new(0.0));
    let mark_span = Rc::new(Cell::new((0.0, 0.0)));
    let body = Rc::new(Cell::new((0.0, 0.0, 0.0)));
    let surface_span = Rc::new(Cell::new((0.0, 0.0)));
    let (probe, cx) = cx.add_window_view(|_, _| UserMessageGoalBadgeProbe {
        is_goal_message: is_goal_message.clone(),
        measured_mark_center: mark_center.clone(),
        measured_mark_span: mark_span.clone(),
        measured_body: body.clone(),
        measured_surface_span: surface_span.clone(),
    });

    let mut ordinary_left = 0.0;
    for (case, is_goal) in [("ordinary", false), ("goal", true)] {
        is_goal_message.set(is_goal);
        mark_center.set(0.0);
        // The probe's state lives in untracked cells, so a retained frame
        // only sees the new case when the owner is told it changed.
        probe.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        let (body_left, body_top, body_height) = body.get();
        if !is_goal {
            assert_eq!(
                mark_center.get(),
                0.0,
                "an ordinary prompt should not paint a goal badge"
            );
            ordinary_left = body_left;
            continue;
        }
        // The badge rides the bubble's lower edge like a delivery mark: the
        // kit anchors the pill 1.25rem below the bubble's bottom edge, and
        // the 20px icon-only button plus the pill's 3px borders make the
        // pill 26px tall, so its center lands 18px below the message text.
        let body_bottom = body_top + body_height;
        let expected_center = body_bottom + 18.0;
        assert!(
            (mark_center.get() - expected_center).abs() <= 1.0,
            "{case} badge should ride the bubble's lower edge: {} vs {expected_center}",
            mark_center.get()
        );
        // A badge wedged into the body would indent the text; riding the
        // edge leaves the wrapped line starting exactly where an ordinary
        // message's does.
        assert!(
            (body_left - ordinary_left).abs() <= 0.5,
            "{case} body should keep the full content width: {body_left} vs {ordinary_left}"
        );
        // It is the bottom-RIGHT corner, like a delivery mark: the pill
        // hugs the bubble's trailing edge rather than its leading one.
        let (mark_left, mark_right) = mark_span.get();
        let (surface_left, surface_right) = surface_span.get();
        let midpoint = (surface_left + surface_right) / 2.0;
        assert!(
            mark_left > midpoint,
            "{case} badge should ride the trailing edge: {mark_left} vs midpoint {midpoint}"
        );
        assert!(
            mark_right <= surface_right && mark_right > surface_right - 40.0,
            "{case} badge should hug the bubble's right edge: {mark_right} vs {surface_right}"
        );
    }
}

#[gpui::test]
fn user_message_delivery_marker_rides_the_bubble_edge_for_queued_deliveries(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_component::init);
    let delivery = Rc::new(Cell::new(UserMessageDelivery::Prompt));
    let measured_marker_center = Rc::new(Cell::new(0.0));
    let measured_body = Rc::new(Cell::new((0.0, 0.0, 0.0)));
    let measured_next_row_top = Rc::new(Cell::new(0.0));
    let (probe, cx) = cx.add_window_view(|_, _| UserMessageDeliveryMarkerProbe {
        delivery: delivery.clone(),
        measured_marker_center: measured_marker_center.clone(),
        measured_body: measured_body.clone(),
        measured_next_row_top: measured_next_row_top.clone(),
    });

    for (case, paints_marker) in [
        (UserMessageDelivery::Prompt, false),
        (UserMessageDelivery::Steer, true),
        (UserMessageDelivery::Resend, true),
    ] {
        delivery.set(case);
        measured_marker_center.set(0.0);
        // The probe's state lives in untracked cells, so a retained frame
        // only sees the new case when the owner is told it changed.
        probe.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        let marker_center = measured_marker_center.get();
        let (_, body_top, body_height) = measured_body.get();
        let body_bottom = body_top + body_height;
        let strip_below_body = measured_next_row_top.get() - body_bottom;
        if !paints_marker {
            assert_eq!(
                marker_center, 0.0,
                "an ordinary prompt should not paint a delivery mark"
            );
            assert!(
                strip_below_body < USER_MESSAGE_EDGE_REACTION_HANG,
                "an ordinary prompt should not reserve the reaction strip: {strip_below_body}"
            );
            continue;
        }
        // The mark rides the bubble's lower edge, not its first line: the
        // kit anchors the pill 1.25rem below the bubble's bottom edge, and
        // the 20px icon-only button plus the pill's 3px borders make the
        // pill 26px tall, so its center lands 18px below the message text
        // (the bubble's 10px bottom padding and 1px border included).
        let expected_center = body_bottom + 18.0;
        assert!(
            (marker_center - expected_center).abs() <= 1.0,
            "{case:?} mark should ride the bubble's lower edge: {marker_center} vs {expected_center}"
        );
        // The reserved strip is exactly the pill's hang: the bubble's own
        // bottom padding and border (11px), the row gap (4px), and the
        // hang. Padding it further would push every delivered message's
        // hover action line away from its bubble.
        let expected_strip = USER_MESSAGE_EDGE_REACTION_HANG + 15.0;
        assert!(
            (strip_below_body - expected_strip).abs() <= 1.0,
            "{case:?} bubble should reserve exactly the strip the mark hangs into: {strip_below_body} vs {expected_strip}"
        );
    }
}

#[gpui::test]
fn user_message_edit_bubble_keeps_the_timeline_width_contract(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let measured_editor_width = Rc::new(Cell::new(0.0));
    let observed_editor_width = measured_editor_width.clone();
    let timeline_width = 720.0;
    let (_, cx) = cx.add_window_view(|_, _| UserMessageEditBubbleLayoutProbe {
        timeline_width,
        measured_editor_width,
    });

    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });

    // The editing surface fills the same 78% wrapper the rendered bubble
    // obeys (minus the pill's px(14) padding and 1px library border); a
    // hug collapse would measure near the button row's intrinsic width.
    let pill_width = timeline_width * 0.78;
    assert!(
        observed_editor_width.get() >= pill_width - 40.0,
        "editing bubble content width: {}",
        observed_editor_width.get()
    );
    assert!(
        observed_editor_width.get() <= pill_width - 28.0 + 0.5,
        "editing bubble content width: {}",
        observed_editor_width.get()
    );
}

#[test]
fn user_message_bubble_shrinks_inside_the_timeline_width_contract() {
    let source = crate::app::app_source();
    let row = source
        .split_once("    fn render_user_message_row(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_agent_message_row("))
        .map(|(body, _)| body)
        .expect("user-message row should remain inspectable");
    let helper = source
        .split_once("fn render_user_message_bubble(")
        .and_then(|(_, tail)| tail.split_once("\n}\n\n#[cfg(test)]"))
        .map(|(body, _)| body)
        .expect("user-message bubble helper should remain inspectable");

    // The 78% width contract stays on the definite-width row wrapper;
    // the bubble hugs its content and shrinks under that constraint.
    assert!(row.contains(".w(relative(USER_MESSAGE_COLUMN_WIDTH_RATIO))"));
    assert!(!row.contains(".max_w(relative(USER_MESSAGE_COLUMN_WIDTH_RATIO))"));
    assert!(helper.contains("Bubble::new()"));
    assert!(helper.contains("MessageAlignment::End"));
    assert!(helper.contains("BubbleContent::new()"));
    assert!(helper.contains(".flex_shrink(1.0)"));
    assert!(helper.contains(".max_w_full()"));
    assert!(helper.contains(".rounded(px(12.0))"));
    assert!(!helper.contains(".overflow_y_scrollbar()"));
    // A queued delivery rides the library reaction region on the bubble's
    // lower edge, never a chip above it or a tinted bubble edge.
    // Every edge mark — the queued delivery and the goal badge — rides the
    // library reaction region on the bubble's lower edge, never a chip
    // above it, a glyph in the body, or a tinted bubble edge.
    assert!(row.contains("render_user_message_edge_reactions"));
    assert!(!row.contains("render_user_message_delivery_hint"));
    assert!(!row.contains(".border_color("));
    assert!(helper.contains("edge_reactions"));
    assert!(helper.contains(".reactions("));
    assert!(helper.contains("USER_MESSAGE_EDGE_REACTION_HANG"));
    assert!(!helper.contains("border_1"));
    assert!(!helper.contains("border_color"));
}

#[test]
fn user_message_delivery_marker_colors_the_edge_reaction_by_delivery() {
    let source = crate::app::app_source();
    let marker = source
        .split_once("fn render_user_message_delivery_button(")
        .and_then(|(_, tail)| tail.split_once("\nfn render_user_message_bubble("))
        .map(|(body, _)| body)
        .expect("delivery marker helper should remain inspectable");

    // The two deliveries stay distinguishable by glyph, by hue on the
    // glyph, and by the library tooltip that carries the label the old chip
    // printed. The mark is an icon-only ghost button inside the bubble's
    // reaction region, not a hand-rolled tooltip host.
    assert!(marker.contains("BubbleReactions::new()"));
    assert!(marker.contains("Button::new("));
    assert!(marker.contains(".ghost()"));
    assert!(marker.contains(".xsmall()"));
    assert!(marker.contains("icons/vibex/corner-down-right.svg"));
    assert!(marker.contains("icons/vibex/rotate-ccw.svg"));
    assert!(marker.contains("cx.theme().success"));
    assert!(marker.contains("cx.theme().warning"));
    assert!(marker.contains(".tooltip("));
    assert!(marker.contains(".accessibility_label("));
    assert!(marker.contains(".text_color(accent)"));
    assert!(!marker.contains("Tooltip::new"));
}

/// Older history has to start travelling before the reader arrives, but a
/// reader parked at the bottom must not pay for pages they never reach.
#[test]
fn older_history_prefetches_before_the_top_and_only_near_it() {
    let base = TimelineOlderPrefetch {
        distance_to_top: 0.0,
        viewport_height: 800.0,
        has_older: true,
        in_flight: 0,
        following_bottom: false,
        scrollable: true,
        loading: false,
    };
    // At the top, and a screen and a half short of it, both ask.
    assert!(timeline_should_prefetch_older(base));
    assert!(timeline_should_prefetch_older(TimelineOlderPrefetch {
        distance_to_top: 800.0 * AGENT_TIMELINE_OLDER_PREFETCH_SCREENS - 1.0,
        ..base
    }));
    // Past the trigger, or with two pages already on the way, nothing new
    // is queued.
    assert!(!timeline_should_prefetch_older(TimelineOlderPrefetch {
        distance_to_top: 800.0 * AGENT_TIMELINE_OLDER_PREFETCH_SCREENS + 1.0,
        ..base
    }));
    assert!(!timeline_should_prefetch_older(TimelineOlderPrefetch {
        in_flight: AGENT_TIMELINE_OLDER_MAX_IN_FLIGHT,
        ..base
    }));
    assert!(!timeline_should_prefetch_older(TimelineOlderPrefetch {
        has_older: false,
        ..base
    }));
    assert!(!timeline_should_prefetch_older(TimelineOlderPrefetch {
        following_bottom: true,
        ..base
    }));
    // Unless there is nothing to scroll: a transcript shorter than its
    // viewport has to extend itself, or a folded turn would leave the
    // reader with a few rows and no gesture to ask for the rest.
    assert!(timeline_should_prefetch_older(TimelineOlderPrefetch {
        following_bottom: true,
        scrollable: false,
        ..base
    }));
    assert!(!timeline_should_prefetch_older(TimelineOlderPrefetch {
        following_bottom: true,
        scrollable: false,
        has_older: false,
        ..base
    }));
    assert!(!timeline_should_prefetch_older(TimelineOlderPrefetch {
        loading: true,
        ..base
    }));
    // An unlaid-out list has no viewport to measure against.
    assert!(!timeline_should_prefetch_older(TimelineOlderPrefetch {
        viewport_height: 0.0,
        ..base
    }));
}

#[test]
fn opened_session_view_cache_is_bounded_and_refreshes_recency() {
    assert_eq!(AGENT_SESSION_VIEW_CACHE_LIMIT, 20);
    assert_eq!(AGENT_SESSION_VIEW_CACHE_BYTES, 128 * 1024 * 1024);
    const { assert!(AGENT_SESSION_VIEW_CACHE_MIN_VIEWS < AGENT_SESSION_VIEW_CACHE_LIMIT) };
    let pinned = BTreeSet::new();
    let mut cache = BTreeMap::new();
    let mut lru = VecDeque::new();
    insert_bounded_session_view_with_pins(
        &mut cache,
        &mut lru,
        "session_a".into(),
        1,
        SessionViewBudget {
            limit: 2,
            max_bytes: usize::MAX,
        },
        |_| 1,
        &pinned,
    );
    insert_bounded_session_view_with_pins(
        &mut cache,
        &mut lru,
        "session_b".into(),
        2,
        SessionViewBudget {
            limit: 2,
            max_bytes: usize::MAX,
        },
        |_| 1,
        &pinned,
    );
    touch_session_view_lru(&mut lru, "session_a");
    insert_bounded_session_view_with_pins(
        &mut cache,
        &mut lru,
        "session_c".into(),
        3,
        SessionViewBudget {
            limit: 2,
            max_bytes: usize::MAX,
        },
        |_| 1,
        &pinned,
    );

    assert_eq!(
        lru.into_iter().collect::<Vec<_>>(),
        ["session_a", "session_c"]
    );
    assert_eq!(cache.get("session_a"), Some(&1));
    assert_eq!(cache.get("session_b"), None);
    assert_eq!(cache.get("session_c"), Some(&3));
}

/// A pinned view belongs to a session a pane is showing, so eviction has to
/// skip it even when it is the least recently used entry.
#[test]
fn pinned_session_views_survive_eviction() {
    let pinned = ["session_a".to_string()]
        .into_iter()
        .collect::<BTreeSet<_>>();
    let mut cache = BTreeMap::new();
    let mut lru = VecDeque::new();
    for key in ["session_a", "session_b", "session_c"] {
        insert_bounded_session_view_with_pins(
            &mut cache,
            &mut lru,
            key.into(),
            key,
            SessionViewBudget {
                limit: 2,
                max_bytes: usize::MAX,
            },
            |_| 1,
            &pinned,
        );
    }
    assert_eq!(cache.get("session_a"), Some(&"session_a"));
    assert_eq!(cache.get("session_b"), None);
    assert_eq!(cache.get("session_c"), Some(&"session_c"));
}

#[test]
fn opened_session_view_cache_enforces_a_total_byte_budget() {
    let pinned = BTreeSet::new();
    let mut cache = BTreeMap::new();
    let mut lru = VecDeque::new();
    for (key, bytes) in [("session_a", 4_usize), ("session_b", 4), ("session_c", 7)] {
        insert_bounded_session_view_with_pins(
            &mut cache,
            &mut lru,
            key.into(),
            bytes,
            SessionViewBudget {
                limit: 6,
                max_bytes: 10,
            },
            |bytes| *bytes,
            &pinned,
        );
    }
    // The budget evicts towards the floor but never below it: a reader
    // alternating between a few conversations must not lose all of them to
    // one long session.
    assert_eq!(
        lru.iter().map(String::as_str).collect::<Vec<_>>(),
        ["session_a", "session_b", "session_c"]
    );
    assert_eq!(cache.get("session_c"), Some(&7));

    insert_bounded_session_view_with_pins(
        &mut cache,
        &mut lru,
        "session_oversized".into(),
        11,
        SessionViewBudget {
            limit: 6,
            max_bytes: 10,
        },
        |bytes| *bytes,
        &pinned,
    );
    // An entry larger than the whole budget is never stored at all.
    assert!(!cache.contains_key("session_oversized"));
    assert_eq!(cache.get("session_c"), Some(&7));
}

/// The store is on the borrow/release path a split walks twice per pane per
/// frame, so it must not re-walk every cached view's timeline to weigh them.
/// A stored view is frozen, so its footprint is refreshed once on the way in
/// and the eviction pass only sums cached numbers.
#[test]
fn storing_a_session_view_weighs_cached_views_without_rescanning_them() {
    let source = crate::app::app_source();
    let store = source
        .split_once("    fn store_session_view(&mut self, key: String, mut entry: SessionView) {")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Sessions whose view must survive eviction")
        })
        .map(|(body, _)| body)
        .expect("the session view store should remain inspectable");
    // The footprint is measured exactly once, for the incoming view.
    assert_eq!(
        store
            .matches("calculate_estimated_resident_bytes()")
            .count(),
        1
    );
    assert!(store.contains("entry.resident_bytes = "));
    // The eviction pass weighs cached entries from their stored number.
    assert!(store.contains("|entry| entry.resident_bytes,"));
    // The pinned set is only built when the store can actually evict.
    assert!(store.contains("let may_evict ="));
    assert!(store.contains("BTreeSet::new()"));

    let insert = source
        .split_once("fn insert_bounded_session_view_with_pins<T>(")
        .and_then(|(_, tail)| tail.split_once("\nfn insert_bounded_timeline_projection<T>("))
        .map(|(body, _)| body)
        .expect("the bounded session view store should remain inspectable");
    assert!(insert.contains(".map(&weight)"));
    assert!(!insert.contains("calculate_estimated_resident_bytes"));
}

#[test]
fn timeline_projection_cache_enforces_entry_and_byte_limits() {
    let mut cache = BTreeMap::new();
    insert_bounded_timeline_projection(
        &mut cache,
        "near".into(),
        10,
        "aaaa".to_string(),
        2,
        6,
        String::len,
    );
    insert_bounded_timeline_projection(
        &mut cache,
        "far".into(),
        1,
        "bb".to_string(),
        2,
        6,
        String::len,
    );
    insert_bounded_timeline_projection(
        &mut cache,
        "current".into(),
        11,
        "ccc".to_string(),
        2,
        6,
        String::len,
    );

    assert_eq!(cache.len(), 1);
    assert!(cache.contains_key("current"));
    assert!(cache.values().map(|(_, value)| value.len()).sum::<usize>() <= 6);
}

#[test]
fn conversation_timeline_matches_tauri_system_notice_filter() {
    let row = |id: &str, kind: TimelineRowKind| TimelineRow {
        id: id.into(),
        kind,
        item_ids: Vec::new(),
        turn_id: None,
        turn_item_count: 0,
        turn_failed: false,
        turn_pending_permission: false,
        conclusion: false,
        first_sequence: 1,
        last_sequence: 1,
        timestamp_ms: 1_700_000_000_000,
        title: id.into(),
        body: id.into(),
        streaming: false,
        collapsible: false,
        pending_permission: false,
        failed: false,
        runtime_attribution: None,
        file_path: None,
        subagent_parent_ref: None,
        subagent_ref: None,
    };
    let rows = visible_agent_timeline_rows(vec![
        row("notice", TimelineRowKind::SystemNotice),
        row("user", TimelineRowKind::UserMessage),
    ]);

    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, "user");
}

#[test]
fn authoritative_timeline_pagination_requires_a_complete_advancing_prefix() {
    let session_id = VibexSessionId::parse("session_timeline").unwrap();
    let mut page = TimelinePage {
        session_id: session_id.clone(),
        items: Vec::new(),
        start_sequence: Some(1),
        end_sequence: Some(500),
        has_older: false,
        has_newer: true,
        starts_at_turn_start: true,
        leading_turn_start: None,
        omitted: None,
    };

    assert_eq!(
        next_authoritative_timeline_cursor(&session_id, 0, &page).unwrap(),
        Some(500)
    );
    page.has_newer = false;
    assert_eq!(
        next_authoritative_timeline_cursor(&session_id, 500, &page).unwrap(),
        None
    );

    page.has_newer = true;
    let error = next_authoritative_timeline_cursor(&session_id, 500, &page).unwrap_err();
    assert_eq!(error, TimelineRestoreError::PaginationStalled);

    page.has_newer = false;
    page.has_older = true;
    page.start_sequence = Some(2);
    let error = next_authoritative_timeline_cursor(&session_id, 0, &page).unwrap_err();
    assert_eq!(error, TimelineRestoreError::PrefixIncomplete);

    page.session_id = VibexSessionId::parse("session_other").unwrap();
    let error = next_authoritative_timeline_cursor(&session_id, 0, &page).unwrap_err();
    assert_eq!(error, TimelineRestoreError::PageSessionMismatch);
}

#[tokio::test]
async fn a_window_covers_the_live_turn_and_the_one_before_it() {
    let session_id = VibexSessionId::parse("session_turn_align").unwrap();
    let page = |start: i64, end: i64, has_older: bool, at_turn_start: bool| TimelinePage {
        session_id: session_id.clone(),
        items: (start..=end)
            .map(|sequence| indexed_timeline_item(&session_id, sequence, "row"))
            .collect(),
        start_sequence: Some(start),
        end_sequence: Some(end),
        has_older,
        has_newer: false,
        starts_at_turn_start: at_turn_start,
        leading_turn_start: None,
        omitted: None,
    };

    // The page taken from the top is the live turn on its own: it already
    // starts at a turn boundary, so a walk that stopped at the first
    // boundary would install one turn of a long conversation. The walk
    // reaches the *second* boundary — the turn before it — and the window is
    // a transcript again.
    let reads = Rc::new(std::cell::Cell::new(0_usize));
    let counter = reads.clone();
    let window = align_timeline_window_to_turn_start(page(1000, 1999, true, true), move |before| {
        let counter = counter.clone();
        async move {
            counter.set(counter.get() + 1);
            match before {
                1000 => Ok(page(500, 999, true, false)),
                _ => Ok(page(0, 499, false, true)),
            }
        }
    })
    .await;
    assert_eq!(reads.get(), 2);
    assert_eq!(window.start_sequence, Some(0));
    assert!(window.starts_at_turn_start);
    assert_eq!(window.items.len(), 2000);

    // A walk that never reaches a second boundary stops at the page budget
    // instead of reading the session: the window is still usable, it just
    // opens inside the live turn until history is paged in under it.
    let reads = Rc::new(std::cell::Cell::new(0_usize));
    let counter = reads.clone();
    let window =
        align_timeline_window_to_turn_start(page(100_000, 100_999, true, true), move |before| {
            let counter = counter.clone();
            async move {
                counter.set(counter.get() + 1);
                Ok(page(before - 1000, before - 1, true, false))
            }
        })
        .await;
    assert!(reads.get() >= 2);
    assert!(reads.get() <= AGENT_TIMELINE_WINDOW_TURN_ALIGN_PAGES);
    assert!(window.items.len() <= AGENT_TIMELINE_WINDOW_TURN_ALIGN_MAX_ITEMS + 1000);

    // A session with nothing older needs no walk at all.
    let reads = Rc::new(std::cell::Cell::new(0_usize));
    let counter = reads.clone();
    let window = align_timeline_window_to_turn_start(page(0, 9, false, true), move |before| {
        let counter = counter.clone();
        async move {
            counter.set(counter.get() + 1);
            Ok(page(before - 10, before - 1, false, true))
        }
    })
    .await;
    assert_eq!(reads.get(), 0);
    assert_eq!(window.start_sequence, Some(0));
}

#[gpui::test]
async fn anchor_recovery_walk_retries_a_failed_page_once() {
    let session_id = VibexSessionId::parse("session_recovery").unwrap();
    let page = |start_sequence: i64, end_sequence: i64, has_older: bool| TimelinePage {
        session_id: session_id.clone(),
        items: (start_sequence..=end_sequence)
            .map(|sequence| indexed_timeline_item(&session_id, sequence, "row"))
            .collect(),
        start_sequence: Some(start_sequence),
        end_sequence: Some(end_sequence),
        has_older,
        has_newer: false,
        starts_at_turn_start: true,
        leading_turn_start: None,
        omitted: None,
    };

    // The first read of the page below the window fails — a saturated
    // machine, a busy store — and the walk survives it: the retry lands
    // the page, so the window still covers the turn the reader holds.
    let attempts = Rc::new(std::cell::Cell::new(0_usize));
    let retry_attempts = attempts.clone();
    let window =
        extend_timeline_window_back_to(page(40, 60, true), Some(10), move |before_sequence| {
            let attempts = retry_attempts.clone();
            async move {
                let attempt = attempts.get();
                attempts.set(attempt + 1);
                if attempt == 0 {
                    Err(vibex_core::VibexError::storage(
                        "timeline_page_read_failed",
                        "the page read failed once",
                    ))
                } else if before_sequence == 40 {
                    Ok(page(10, 39, false))
                } else {
                    Ok(page(0, 0, false))
                }
            }
        })
        .await;
    assert_eq!(attempts.get(), 2);
    assert_eq!(window.start_sequence, Some(10));

    // A read that fails twice is still the end of the walk: the window is
    // left exactly as it arrived, which is the best-effort contract.
    let attempts = Rc::new(std::cell::Cell::new(0_usize));
    let failed_attempts = attempts.clone();
    let window = extend_timeline_window_back_to(page(40, 60, true), Some(10), move |_| {
        let attempts = failed_attempts.clone();
        async move {
            attempts.set(attempts.get() + 1);
            Err(vibex_core::VibexError::storage(
                "timeline_page_read_failed",
                "the page read keeps failing",
            ))
        }
    })
    .await;
    assert_eq!(attempts.get(), 2);
    assert_eq!(window.start_sequence, Some(40));
}

#[test]
fn agent_markdown_workspace_links_resolve_to_preview_paths() {
    let paths = agent_markdown_summary(
        "Open [the editor](src/editor.rs:42) and [docs](https://example.com).",
    )
    .1;
    assert_eq!(paths, ["src/editor.rs"]);
}

#[test]
fn reasoning_summary_cache_reuses_the_same_source_revision() {
    let mut cache = BTreeMap::new();
    let first = timeline_reasoning_summary_cached(
        &mut cache,
        "reasoning:one".into(),
        1,
        "Inspecting **the workspace**",
    );
    let second = timeline_reasoning_summary_cached(
        &mut cache,
        "reasoning:one".into(),
        1,
        "Inspecting **the workspace**",
    );

    assert!(Arc::ptr_eq(&first.plain, &second.plain));
    assert!(Arc::ptr_eq(&first.preview, &second.preview));
    assert_eq!(first.preview.as_ref(), "Inspecting the workspace");
}

#[test]
fn reasoning_summary_cache_recomputes_when_revision_or_body_changes() {
    let mut cache = BTreeMap::new();
    let first = timeline_reasoning_summary_cached(
        &mut cache,
        "reasoning:one".into(),
        1,
        "first reasoning update",
    );
    let changed_revision = timeline_reasoning_summary_cached(
        &mut cache,
        "reasoning:one".into(),
        2,
        "second reasoning update",
    );
    let changed_body = timeline_reasoning_summary_cached(
        &mut cache,
        "reasoning:one".into(),
        2,
        "second reasoning update with more context",
    );

    assert!(!Arc::ptr_eq(&first.plain, &changed_revision.plain));
    assert!(!Arc::ptr_eq(&changed_revision.plain, &changed_body.plain));
    assert_eq!(
        changed_body.preview.as_ref(),
        "second reasoning update with more context"
    );
}

#[test]
fn streaming_reasoning_summary_cache_throttles_small_appends() {
    let mut cache = BTreeMap::new();
    let started_at = Instant::now();
    let mut source = String::with_capacity(256);
    source.push_str("first reasoning update");
    let first = timeline_reasoning_summary_cached_at(
        &mut cache,
        "reasoning:one".into(),
        1,
        &source,
        true,
        started_at,
    );
    source.push_str(" with more context");
    let throttled = timeline_reasoning_summary_cached_at(
        &mut cache,
        "reasoning:one".into(),
        2,
        &source,
        true,
        started_at + TIMELINE_STREAMING_MARKDOWN_REFRESH_INTERVAL / 2,
    );
    assert!(Arc::ptr_eq(&first.plain, &throttled.plain));
    assert_eq!(throttled.preview.as_ref(), "first reasoning update");

    let refreshed = timeline_reasoning_summary_cached_at(
        &mut cache,
        "reasoning:one".into(),
        2,
        &source,
        true,
        started_at + TIMELINE_STREAMING_MARKDOWN_REFRESH_INTERVAL,
    );
    assert!(!Arc::ptr_eq(&first.plain, &refreshed.plain));
    assert_eq!(
        refreshed.preview.as_ref(),
        "first reasoning update with more context"
    );
}

#[test]
fn reasoning_summary_cache_keeps_rows_with_same_revision_isolated() {
    let mut cache = BTreeMap::new();
    let first =
        timeline_reasoning_summary_cached(&mut cache, "reasoning:one".into(), 1, "first row");
    let second =
        timeline_reasoning_summary_cached(&mut cache, "reasoning:two".into(), 1, "second row");

    assert_eq!(first.preview.as_ref(), "first row");
    assert_eq!(second.preview.as_ref(), "second row");
    assert!(!Arc::ptr_eq(&first.plain, &second.plain));
}

#[test]
fn agent_markdown_absolute_links_resolve_relative_to_the_session_workspace() {
    let workspace_root = "/work/vibex";
    let url = "/work/vibex/apps/desktop/src/app.rs:9755:8";
    let resolved = resolve_workspace_path("", url).expect("workspace link");

    assert_eq!(
        agent_markdown_preview_path(url, &resolved, Some(workspace_root)).as_deref(),
        Some("apps/desktop/src/app.rs")
    );
}

#[test]
fn agent_markdown_workspace_root_links_keep_their_relative_target() {
    let url = "/README.md";
    let resolved = resolve_workspace_path("", url).expect("workspace link");

    assert_eq!(
        agent_markdown_preview_path(url, &resolved, Some("/work/vibex")).as_deref(),
        Some("README.md")
    );
}

#[test]
fn turn_file_changes_keep_first_seen_files_and_net_snapshot_counts() {
    let (items, turn) = completed_turn_with_file_operations(vec![
        FileOperationPayload {
            operation: FileOperationKind::Read,
            path: "src/read_only.rs".into(),
            summary: "Read".into(),
            old_text: None,
            new_text: None,
            patch: None,
            raw_extension: None,
        },
        FileOperationPayload {
            operation: FileOperationKind::Edit,
            path: "src/app.rs".into(),
            summary: "First edit".into(),
            old_text: Some("same\nold\ntail".into()),
            new_text: Some("same\nintermediate\ntail".into()),
            patch: None,
            raw_extension: None,
        },
        FileOperationPayload {
            operation: FileOperationKind::Write,
            path: "/work/vibex/src/new.rs".into(),
            summary: "Create file".into(),
            old_text: None,
            new_text: Some("first\nsecond".into()),
            patch: None,
            raw_extension: None,
        },
        FileOperationPayload {
            operation: FileOperationKind::Edit,
            path: "./src/app.rs".into(),
            summary: "Second edit".into(),
            old_text: Some("same\nintermediate\ntail".into()),
            new_text: Some("same\nnew\nextra\ntail".into()),
            patch: None,
            raw_extension: None,
        },
    ]);

    let summary = agent_turn_file_changes(&turn, &items, Some("/work/vibex"));
    assert_eq!(
        summary
            .files
            .iter()
            .map(|file| file.display_path.as_str())
            .collect::<Vec<_>>(),
        ["src/app.rs", "src/new.rs"]
    );
    let expected = agent_file_diff_preview(Some("same\nold\ntail"), Some("same\nnew\nextra\ntail"));
    assert_eq!(summary.files[0].added_lines, expected.added_lines);
    assert_eq!(summary.files[0].removed_lines, expected.removed_lines);
    assert_eq!(summary.files[1].added_lines, 2);
    assert_eq!(summary.files[1].removed_lines, 0);
}

#[test]
fn turn_file_changes_preserve_created_file_baselines() {
    let initial = (0..183)
        .map(|index| format!("line {index}\n"))
        .collect::<String>();
    let edited = initial
        .lines()
        .skip(1)
        .map(|line| format!("{line}\n"))
        .chain((0..7).map(|index| format!("replacement {index}\n")))
        .collect::<String>();
    let create = FileOperationPayload {
        operation: FileOperationKind::Write,
        path: "src/new.rs".into(),
        summary: "Create file".into(),
        old_text: None,
        new_text: Some(initial.clone()),
        patch: None,
        raw_extension: None,
    };
    let edit = FileOperationPayload {
        operation: FileOperationKind::Edit,
        summary: "Edit new file".into(),
        old_text: Some(initial),
        new_text: Some(edited),
        ..create.clone()
    };
    let preview = agent_file_operation_diff_preview(&edit);
    assert_eq!((preview.added_lines, preview.removed_lines), (7, 1));

    for creation_format in 0..3 {
        for patch_edit in [false, true] {
            let mut create = create.clone();
            if creation_format > 0 {
                create.old_text = Some(String::new());
            }
            if creation_format == 2 {
                create.patch = Some(create.generated_patch().expect("creation patch"));
                create.old_text = None;
                create.new_text = None;
            }
            let mut edit = edit.clone();
            if patch_edit {
                edit.patch = Some(edit.generated_patch().expect("edit patch"));
                edit.old_text = None;
                edit.new_text = None;
            }
            let (items, turn) = completed_turn_with_file_operations(vec![create, edit]);
            let summary = agent_turn_file_changes(&turn, &items, Some("/work/vibex"));

            assert_eq!(summary.files.len(), 1);
            assert_eq!(
                turn_file_changes_line_counts(&summary),
                Some((189, 0)),
                "creation format {creation_format}, patch edit {patch_edit}"
            );
        }
    }
}

#[test]
fn turn_file_changes_keep_empty_baselines_through_mixed_edits() {
    let create = FileOperationPayload {
        operation: FileOperationKind::Write,
        path: "src/new.rs".into(),
        summary: "Create file".into(),
        old_text: None,
        new_text: Some("first\nsecond\nthird\n".into()),
        patch: None,
        raw_extension: None,
    };
    let first_edit = FileOperationPayload {
        operation: FileOperationKind::Edit,
        old_text: create.new_text.clone(),
        new_text: Some("first\nchanged\nthird\nfourth\n".into()),
        ..create.clone()
    };
    let second_edit = FileOperationPayload {
        old_text: first_edit.new_text.clone(),
        new_text: Some("first\nchanged\nthird\nfourth\nfifth\n".into()),
        ..first_edit.clone()
    };

    for patch_mask in 0..4 {
        let mut operations = vec![create.clone(), first_edit.clone(), second_edit.clone()];
        for (index, operation) in operations.iter_mut().skip(1).enumerate() {
            if patch_mask & (1 << index) != 0 {
                operation.patch = Some(operation.generated_patch().expect("edit patch"));
                operation.old_text = None;
                operation.new_text = None;
            }
        }
        let (items, turn) = completed_turn_with_file_operations(operations);
        let summary = agent_turn_file_changes(&turn, &items, Some("/work/vibex"));

        assert_eq!(
            turn_file_changes_line_counts(&summary),
            Some((5, 0)),
            "patch mask {patch_mask}"
        );
    }
}

#[test]
fn turn_file_changes_cancel_created_files_when_deleted() {
    let create = FileOperationPayload {
        operation: FileOperationKind::Write,
        path: "src/new.rs".into(),
        summary: "Create file".into(),
        old_text: None,
        new_text: Some("temporary\n".into()),
        patch: None,
        raw_extension: None,
    };
    let delete = FileOperationPayload {
        operation: FileOperationKind::Delete,
        old_text: create.new_text.clone(),
        new_text: Some(String::new()),
        ..create.clone()
    };

    for deletion_format in 0..3 {
        let mut delete = delete.clone();
        if deletion_format == 1 {
            delete.patch = Some(delete.generated_patch().expect("deletion patch"));
        }
        if deletion_format > 0 {
            delete.old_text = None;
            delete.new_text = None;
        }
        let (items, turn) = completed_turn_with_file_operations(vec![create.clone(), delete]);
        let summary = agent_turn_file_changes(&turn, &items, Some("/work/vibex"));

        assert_eq!(
            turn_file_changes_line_counts(&summary),
            Some((0, 0)),
            "deletion format {deletion_format}"
        );
    }
}

#[test]
fn turn_file_changes_keep_external_paths_non_reviewable() {
    let (items, turn) = completed_turn_with_file_operations(vec![
        FileOperationPayload {
            operation: FileOperationKind::Edit,
            path: "src/app.rs".into(),
            summary: "Edit".into(),
            old_text: None,
            new_text: None,
            patch: None,
            raw_extension: None,
        },
        FileOperationPayload {
            operation: FileOperationKind::Write,
            path: "/work/other/private.rs".into(),
            summary: "Outside workspace".into(),
            old_text: None,
            new_text: None,
            patch: None,
            raw_extension: None,
        },
    ]);

    let summary = agent_turn_file_changes(&turn, &items, Some("/work/vibex"));
    assert_eq!(summary.files.len(), 2);
    assert_eq!(
        summary.files[0].actionable_path.as_deref(),
        Some("src/app.rs")
    );
    assert_eq!(summary.files[1].actionable_path, None);
    assert_eq!(summary.files[1].review_path, None);
}

#[test]
fn turn_file_changes_use_git_counts_only_when_snapshots_are_missing() {
    let (items, turn) = completed_turn_with_file_operations(vec![FileOperationPayload {
        operation: FileOperationKind::Edit,
        path: "src/app.rs".into(),
        summary: "Edit".into(),
        old_text: None,
        new_text: None,
        patch: None,
        raw_extension: None,
    }]);
    let mut summary = agent_turn_file_changes(&turn, &items, Some("/work/vibex"));
    apply_git_status_to_turn_file_changes(
        &mut summary,
        &GitStatusSummary {
            workspace_id: WorkspaceId::new(),
            repo_path: "/work/vibex".into(),
            branch: Some("main".into()),
            short_commit: Some("abc1234".into()),
            detached: false,
            dirty: true,
            staged_count: 1,
            unstaged_count: 0,
            untracked_count: 0,
            changes: vec![GitChange {
                path: "src/app.rs".into(),
                original_path: None,
                kind: GitChangeKind::Modified,
                staged: true,
                unstaged: false,
                additions: 7,
                deletions: 3,
            }],
            active_operation: None,
            captured_at_ms: 1,
        },
    );

    assert_eq!(summary.files[0].added_lines, 7);
    assert_eq!(summary.files[0].removed_lines, 3);
    assert!(summary.files[0].review_staged);
}

#[test]
fn turn_file_changes_card_precedes_conclusion_actions_and_affects_height_signature() {
    let source = crate::app::app_source();
    let renderer = source
        .split_once("    fn render_timeline_turn(")
        .and_then(|(_, tail)| tail.split_once("\n    fn timeline_turn_execution_attribution("))
        .map(|(body, _)| body)
        .expect("turn renderer should remain inspectable");
    let changes = renderer
        .find("render_turn_file_changes_card(turn, is_last, cx)")
        .expect("file changes card");
    let conclusion = renderer
        .find("file_changes.take()")
        .expect("file changes card should be inserted into the conclusion");
    assert!(changes < conclusion);
    assert!(renderer.contains("review-turn-file-changes:"));
    assert!(!renderer.contains("undo-turn-file-changes:"));
    assert!(renderer.contains("toggle-turn-file-changes:"));
    assert!(renderer.contains("workspace_is_active"));
    assert!(renderer.contains(".role(Role::Button)"));

    let signature = source
        .split_once("    fn timeline_turn_estimate_signature(")
        .and_then(|(_, tail)| tail.split_once("\n    fn record_timeline_turn_height("))
        .map(|(body, _)| body)
        .expect("height signature should remain inspectable");
    assert!(signature.contains("timeline_file_changes_expansion"));

    let agent_message = source
        .split_once("    fn render_agent_message_row(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_thought_process_row("))
        .map(|(body, _)| body)
        .expect("agent message renderer should remain inspectable");
    let changes = agent_message
        .find(".when_some(content_before_actions")
        .expect("file changes slot");
    let actions = agent_message
        .find(".when(show_answer_actions")
        .expect("conclusion actions");
    assert!(changes < actions);
}

#[test]
fn review_turn_file_changes_opens_editor_without_opening_right_rail() {
    let source = crate::app::app_source();
    let review = source
        .split_once("    fn review_turn_file_changes(")
        .and_then(|(_, tail)| tail.split_once("\n    fn timeline_turn_execution_attribution("))
        .map(|(body, _)| body)
        .expect("review_turn_file_changes should remain inspectable");
    assert!(
        !review.contains("open_right_rail_mode("),
        "opening a changed file from the turn summary must not force-open the right rail"
    );
    assert!(
        !review.contains("set_git_mode("),
        "opening a changed file from the turn summary must not mutate the right rail mode"
    );
    assert!(review.contains("workbench.open_diff("));
    assert!(review.contains("workbench.open_file("));
    assert!(review.contains("self.reveal_code_preview(cx);"));
}
