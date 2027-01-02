use super::*;

impl VibexWorkbench {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let config = release_runtime_config().map(|mut config| {
            // Foundation evidence exercises the real shared runtime lifecycle and
            // home lock, but must remain provider-free. Managed adapter installation
            // is an external side effect that belongs to ACP/Agent smoke, not the
            // provider-neutral shell capture.
            if std::env::var_os("VIBEX_FOUNDATION_SKIP_ADAPTER_INSTALL").is_some() {
                config.install_managed_adapters = false;
            }
            config
        });
        let (config, ui_state, persistence_note, ui_state_existed_on_disk) = match config {
            Ok(config) => {
                // Load file-based user themes immediately so custom theme files
                // resolve on frame 1 without opening `vibex.db` on the UI
                // thread; enabled plugin themes reload off-thread during boot.
                theme::install_user_theme_files(&config.home_dir);
                let store = UiStateStore::new(ui_state_path(&config.home_dir));
                match store.load_read_only() {
                    Ok(load) => {
                        let mut state = load.state;
                        if load.recovered_corrupt_state {
                            state.onboarding.mark_auto_skipped(None);
                        }
                        let note = load.recovered_corrupt_state.then(|| {
                            "Corrupt UI state was detected; recovery is waiting for the runtime lock"
                                .to_string()
                        });
                        (Some(config), state, note, load.existed_on_disk)
                    }
                    Err(error) => (
                        Some(config),
                        DesktopUiStateV1::default(),
                        Some(format!("UI state load failed: {}", error.stable_code())),
                        false,
                    ),
                }
            }
            Err(error) => (
                None,
                DesktopUiStateV1::default(),
                Some(format!("Preview configuration failed: {}", error.code)),
                false,
            ),
        };
        Self::with_initial_state_and_disk_flag(
            config,
            ui_state,
            persistence_note,
            ui_state_existed_on_disk,
            window,
            cx,
        )
    }

    #[cfg(test)]
    pub(in crate::app) fn with_initial_state(
        config: Option<DesktopRuntimeConfig>,
        ui_state: DesktopUiStateV1,
        persistence_note: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let existed_on_disk = !ui_state.onboarding.should_show_on_launch();
        Self::with_initial_state_and_disk_flag(
            config,
            ui_state,
            persistence_note,
            existed_on_disk,
            window,
            cx,
        )
    }

    pub(in crate::app) fn with_initial_state_and_disk_flag(
        config: Option<DesktopRuntimeConfig>,
        mut ui_state: DesktopUiStateV1,
        persistence_note: Option<String>,
        ui_state_existed_on_disk: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        apply_layout_memory_preference(&mut ui_state);
        normalize_empty_preview_visibility(&mut ui_state);
        if let Some(config) = config.as_ref() {
            ui_state.desktop_behavior.launch_at_login =
                launch_at_login_enabled(&config.application_id);
        }
        let restored_collapsed_delegated_ids =
            ui_state.sidebar.collapsed_delegated_session_ids.clone();
        let auto_continue_enabled_by_default = ui_state.session.auto_continue_enabled_by_default;
        let auto_continue_default_project_ids = ui_state.session.auto_continue_project_ids.clone();
        let auto_continue_disabled_project_ids =
            ui_state.session.auto_continue_disabled_project_ids.clone();
        let auto_continue_session_ids = restored_auto_continue_session_ids(&ui_state.session);
        let auto_continue_paused_session_ids =
            ui_state.session.auto_continue_paused_session_ids.clone();
        let auto_continue_stopped_session_ids =
            ui_state.session.auto_continue_stopped_session_ids.clone();
        if ui_state.sidebar.repo_hub_sidebar_disabled && ui_state.workbench.active_tab == "forge" {
            ui_state.workbench.active_tab = "agent".to_string();
        }
        if !ui_state.developer.workflows_beta && ui_state.workbench.active_tab == "workflows" {
            ui_state.workbench.active_tab = "agent".to_string();
        }
        let initial_locale = locale::apply_locale(ui_state.appearance.locale);
        match vibex_desktop_runtime::network_proxy::initialize(&ui_state.network_proxy) {
            Ok(normalized) => ui_state.network_proxy = normalized,
            Err(error) => {
                eprintln!(
                    "vibex-network-proxy: ignored invalid saved proxy configuration: {error}"
                );
                ui_state.network_proxy = NetworkProxyUiState::default();
            }
        }
        let selected_font_families = [
            ui_state.appearance.interface_font.family.as_deref(),
            ui_state.appearance.code_font.family.as_deref(),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
        if let Err(error) =
            crate::platform::load_selected_font_families(cx, &selected_font_families)
        {
            eprintln!("vibex-fonts: {error}");
        }
        let backdrop = theme::Backdrop::for_wallpaper(
            appearance_background::resolve(
                config.as_ref().map(|config| config.home_dir.as_path()),
                &ui_state.appearance.background_image,
            )
            .is_some(),
        );
        theme::apply_appearance(&ui_state.appearance, backdrop, Some(window), cx);
        crate::markdown::set_inline_code_highlight_enabled(
            ui_state.session.inline_code_highlight_enabled,
        );
        let effective_has_wallpaper = backdrop.is_wallpaper()
            || crate::plugin_theme_visuals::active_wallpaper(cx.theme().is_dark()).is_some();
        theme::apply_workbench_window_backdrop(
            &ui_state.appearance,
            effective_has_wallpaper,
            window,
        );
        Theme::global_mut(cx).notification.placement = Anchor::TopCenter;
        let focus_handle = cx.focus_handle();
        let new_session_project_menu_focus = cx.focus_handle();
        let onboarding_open = config.is_some()
            && ui_state.onboarding.should_show_on_launch()
            && !onboarding::onboarding_env_disabled();
        let onboarding = onboarding::OnboardingState::new(
            onboarding_open,
            ui_state.onboarding.last_step,
            cx.focus_handle(),
        );
        let whats_new =
            crate::whats_new_dialog::WhatsNewDesktopState::new(ui_state_existed_on_disk);
        let settings_open_on_start = std::env::var_os("VIBEX_FOUNDATION_OPEN_SETTINGS").is_some();
        let settings_view = FoundationSettings::new(
            cx.weak_entity(),
            config.as_ref().map(|config| config.home_dir.clone()),
            &ui_state,
            window,
            cx,
        );
        let initial_strings = locale::strings(initial_locale);
        let conversation_find = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(locale::text(
                    "Find in conversation",
                    "在当前会话中查找",
                    "在目前會話中尋找",
                ))
                .submit_on_enter(true)
        });
        let sidebar_rename_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(initial_strings.sidebar_rename_placeholder)
        });
        let runtime_edit = Self::init_runtime_edit_state(window, cx);
        // The registry is read once at boot: it names every runtime the manager
        // renders and decides whether the first connection is local or remote.
        let runtime_registry_store = config
            .as_ref()
            .map(|config| Arc::new(DesktopRuntimeRegistryStore::new(&config.home_dir)));
        let runtime_registry = runtime_registry_store
            .as_ref()
            .map(|store| store.load_or_migrate())
            .unwrap_or_default();
        let user_message_edit_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(locale::text("Edit message", "编辑消息", "編輯訊息"))
                .auto_grow(2, 10)
                .submit_on_enter(true)
        });
        let composer_queue_edit_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(locale::text(
                    "Edit queued message",
                    "编辑排队消息",
                    "編輯排隊訊息",
                ))
                .auto_grow(2, 6)
                .submit_on_enter(true)
        });
        let composer_goal_edit_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(locale::text("Goal objective", "目标内容", "目標內容"))
                .auto_grow(1, 4)
                .submit_on_enter(true)
        });
        // One row to start: the composer itself decides how much surface to
        // reserve (see `composer_density`), and the input only asks for the rows
        // its draft actually needs. Reserving two rows here made an empty draft
        // pay for a line it never used.
        let composer_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 8)
                .submit_on_enter(true)
                .placeholder(initial_strings.message_agent)
        });
        let image_editor_text_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 2)
                .placeholder(locale::text("Text", "文字", "文字"))
        });
        let new_session_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 8)
                .submit_on_enter(true)
                .placeholder(initial_strings.new_session_prompt_placeholder)
        });
        let home_arena =
            cx.new(|cx| crate::arena::HomeArena::new(new_session_input.read(cx).focus_handle(cx)));
        let session_companion = cx.new(|_| crate::arena::Companion::new());
        let session_companion_battle_active = session_companion.read(cx).battle_active_flag();
        let session_companion_lane_mirror = session_companion.read(cx).lane_mirror();
        let new_session_worktree_name_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(locale::text(
                "Worktree name",
                "Worktree 名称",
                "Worktree 名稱",
            ))
        });
        let new_session_worktree_path_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(locale::text(
                "Managed path",
                "托管路径",
                "受管路徑",
            ))
        });
        let new_session_project_search = cx.new(|cx| {
            InputState::new(window, cx).placeholder(initial_strings.new_session_search_project)
        });
        let new_session_base_ref_select =
            cx.new(|cx| SelectState::new(Vec::new(), None, window, cx).searchable(true));
        let new_session_runtime_search = cx.new(|cx| {
            InputState::new(window, cx).placeholder(locale::text(
                "Search providers and models",
                "搜索模型供应商与模型",
                "搜尋模型供應商與模型",
            ))
        });
        let composer_runtime_search = cx.new(|cx| {
            InputState::new(window, cx).placeholder(locale::text(
                "Search providers and models",
                "搜索模型供应商与模型",
                "搜尋模型供應商與模型",
            ))
        });
        let selected_session_id = ui_state
            .workbench
            .selected_session_id
            .as_deref()
            .and_then(|id| VibexSessionId::parse(id).ok());
        let parent = cx.weak_entity();
        let restored_workspace_id = ui_state.workbench.selected_workspace_id.clone();
        let restored_preview = ui_state.preview.layout.clone();
        let restored_recovery = ui_state.preview.editor_recovery.clone();
        let restored_selected_file_path = ui_state.workbench.selected_file_path.clone();
        let restored_selected_git_path = ui_state.workbench.selected_git_path.clone();
        let restored_selected_terminal_id = ui_state.terminal.selected_terminal_id.clone();
        let restored_editor_soft_wrap = ui_state.preview.editor_soft_wrap;
        let restored_editor_show_whitespaces = ui_state.preview.editor_show_whitespaces;
        let restored_editor_autosave = ui_state.preview.editor_autosave;
        let restored_editor_autosave_delay_ms = ui_state.preview.editor_autosave_delay_ms;
        let restored_right_rail_mode =
            right_rail_mode_from_activity_id(ui_state.right_rail.selected_activity_id.as_deref());
        let code_font_family = ui_state
            .appearance
            .code_font
            .family
            .clone()
            .unwrap_or_else(|| crate::theme::default_mono_font_family().to_string());
        let code_font_size = ui_state.appearance.code_font.size;
        let initial_browser_preferences = ui_state.browser.clone();
        let initial_editor_tab_display_mode = ui_state.workbench.editor_tab_display_mode;
        let initial_repo_hub_git_card = ui_state.workbench.repo_hub_git_branch_card;
        let initial_repo_hub_default_tab =
            repo_hub_tab_from_default(ui_state.workbench.repo_hub_default_tab);
        let initial_repo_hub_workspace_id = ui_state
            .workbench
            .repo_hub_workspace_id
            .as_deref()
            .and_then(|id| vibex_core::WorkspaceId::parse(id).ok());
        let initial_repo_hub_state = ui_state.workbench.repo_hub.clone();
        let code_workbench = cx.new(|cx| {
            let mut workbench = CodeWorkbench::new(
                parent,
                restored_workspace_id,
                restored_preview,
                restored_recovery,
                restored_selected_file_path,
                restored_selected_git_path,
                restored_selected_terminal_id,
                code_font_family,
                code_font_size,
                restored_editor_soft_wrap,
                restored_editor_show_whitespaces,
                restored_editor_autosave,
                restored_editor_autosave_delay_ms,
                window,
                cx,
            );
            workbench.right_rail_mode = restored_right_rail_mode;
            workbench.set_browser_preferences(initial_browser_preferences, cx);
            workbench.set_editor_tab_display_mode(initial_editor_tab_display_mode, cx);
            workbench.set_repo_hub_enabled(initial_repo_hub_git_card, cx);
            workbench
        });
        let browser_texture_orphans = code_workbench.read(cx).browser_texture_orphans();
        let code_git_status_snapshot = code_workbench.read(cx).git_status_snapshot();
        let code_workspace_file_index_snapshot =
            code_workbench.read(cx).workspace_file_index_snapshot();
        let workspace_file_index_fingerprint = code_workspace_file_index_snapshot
            .borrow()
            .index
            .fingerprint();
        let code_active_side_chat_session_ids =
            code_workbench.read(cx).active_side_chat_session_ids();
        let code_active_right_rail_tool_ids = code_workbench.read(cx).active_right_rail_tool_ids();
        let unified_right_workbench_snapshot =
            code_workbench.read(cx).unified_right_workbench_snapshot();
        let code_right_rail = cx.new(|cx| CodeRightRail::new(code_workbench.clone(), window, cx));
        let management_view = cx.new(|cx| {
            let mut center = ManagementCenter::new(window, cx);
            if let Some(cfg) = config.as_ref() {
                center.set_local_home_dir(cfg.home_dir.clone());
            }
            center
        });
        let usage_view = cx.new(|_| UsageView::new());
        let forge_hub_view = cx.new(|cx| {
            let mut hub = crate::forge_hub::ForgeHubView::new(window, cx);
            hub.restore_persisted_state(
                initial_repo_hub_default_tab,
                initial_repo_hub_workspace_id,
                initial_repo_hub_state,
                true,
                cx,
            );
            hub
        });
        let workflow_flowchart_view =
            cx.new(|cx| crate::workflow_flowchart::WorkflowFlowchartView::new(window, cx));
        let artifact_pin_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(locale::text(
                    "Describe what to change at this pin",
                    "填写此处需要修改的批注内容",
                    "填寫此處需要修改的批註內容",
                ))
                .submit_on_enter(true)
        });
        let (plugin_slots, mut plugin_ui_rx, mut plugin_watch_rx) =
            crate::plugin_slots::PluginSlotManager::new(None);
        let plugin_diagnostics_registry = plugin_slots.diagnostics();
        management_view.update(cx, |management, _| {
            management.set_plugin_diagnostics(plugin_diagnostics_registry);
        });
        let plugin_ui_action_task = cx.spawn_in(window, async move |this, cx| {
            use futures_util::StreamExt as _;
            while let Some(action) = plugin_ui_rx.next().await {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.handle_plugin_ui_action(action, window, cx);
                });
            }
        });
        let plugin_dev_watch_task = cx.spawn(async move |this, cx| {
            use futures_util::StreamExt as _;
            while let Some(event) = plugin_watch_rx.next().await {
                let _ = this.update(cx, |this, cx| {
                    this.handle_plugin_dev_watch_event(event, cx);
                });
            }
        });
        // The cards render the persisted answers from the first frame; the
        // runtime learns them when the local authority is installed, and a
        // remote seat simply has no authority to tell.
        management_view.update(cx, |management, cx| {
            management.set_agent_tools(ui_state.agent_tools.clone(), false, cx);
            management
                .set_agent_update_settings(ui_state.desktop_behavior.agent_updates.clone(), cx);
            management.set_route_group_order(ui_state.composer.route_group_order.clone(), cx);
            management.set_route_group_recommendations_dismissed(
                ui_state.route_group_recommendations_dismissed,
                cx,
            );
        });
        let sidebar_state = SidebarState {
            row_order: ui_state.sidebar.session_order.clone(),
            pinned_ids: ui_state.sidebar.pinned_session_ids.clone(),
            collapsed_ids: ui_state.sidebar.collapsed_project_ids.clone(),
            selected_ids: Default::default(),
        };
        let sidebar_scroll = gpui::ScrollHandle::new();
        let selected_session_scroll_anchor = gpui::ScrollAnchor::for_handle(sidebar_scroll.clone());
        let sidebar_instance_tabs_scroll = ScrollHandle::new();
        let sidebar_selected_instance_tab_anchor =
            gpui::ScrollAnchor::for_handle(sidebar_instance_tabs_scroll.clone());
        let mut initial_route = workbench_route(&ui_state, selected_session_id.as_ref());
        initial_route.runtime_id = Some(runtime_registry.active_runtime_id().to_string());
        let navigation_history = NavigationHistory::new(initial_route, WORKBENCH_NAVIGATION_LIMIT);
        let initial_bot_mode = ui_state
            .workbench
            .sidebar_mode_tab_order
            .default_bot_mode(ui_state.bot_sidebar.enabled);
        let mut initial_bot_shell = bot_wiring::BotShellState::default();
        if initial_bot_mode {
            initial_bot_shell.bot_mode = true;
            initial_bot_shell.last_non_bot_session_id = selected_session_id.clone();
        }
        let agent_streaming_surface_visible =
            Arc::new(AtomicBool::new(ui_state.workbench.active_tab == "agent"));
        // The view store is built from the persisted content width before
        // `ui_state` moves into the workbench.
        let initial_content_width = ui_state.session.content_width;
        let mut initial_view = SessionView::new(initial_content_width);
        initial_view.composer_input = Some(composer_input.clone());
        initial_view.composer_subscription = Some(subscribe_composer_input(
            &composer_input,
            selected_session_id.clone(),
            window,
            cx,
        ));
        let mut new_session_workspace = NewSessionWorkspaceState::default();
        new_session_workspace.clear(
            RequestId::new().to_string(),
            config
                .as_ref()
                .map(|config| config.home_dir.clone())
                .unwrap_or_default(),
        );
        // Closing the detached preview window is a request to dock the panel
        // back, not a request to drop it, so the workbench watches window
        // teardown instead of relying on its own close path.
        let preview_window_closing = Rc::new(Cell::new(None));
        let preview_window_closed_subscription = observe_preview_window_close(
            cx.weak_entity(),
            preview_window_closing.clone(),
            VibexWorkbench::handle_window_closed,
            cx,
        );
        // The panel window can be closed from its own titlebar, so the
        // workbench has to forget the handle when that happens rather than
        // holding a stale one that would swallow the next open.
        let computer_panel_closed_subscription = observe_computer_panel_close(cx.weak_entity(), cx);
        let window_handle = Some(window.window_handle());
        let ssh_profiles = config
            .as_ref()
            .map(|config| {
                SshProfileStore::at_home(&config.home_dir)
                    .load()
                    .unwrap_or_default()
            })
            .unwrap_or_default();
        let wsl_profiles = config
            .as_ref()
            .map(|config| {
                crate::ssh_connection::wsl_profile::WslProfileStore::at_home(&config.home_dir)
                    .load()
                    .unwrap_or_default()
            })
            .unwrap_or_default();
        let wsl_runtime_labels = wsl_profiles
            .iter()
            .filter_map(|profile| {
                profile
                    .registered_runtime_id
                    .clone()
                    .map(|id| (id, profile.distro.clone()))
            })
            .collect();
        let mut sidebar_mirrors =
            SidebarMirrorRegistry::new(config.as_ref().map(|config| config.home_dir.as_path()));
        let initial_side_chat_ids: BTreeSet<String> = ui_state
            .session
            .side_chat_sessions
            .values()
            .cloned()
            .collect();
        sidebar_mirrors.strip_sessions_all(&initial_side_chat_ids);
        let (remote_image_fetch_tx, remote_image_fetch_rx) =
            mpsc::unbounded_channel::<(vibex_core::WorkspaceId, String)>();
        let mut this = Self {
            focus_handle,
            session_terminal_surfaces: BTreeMap::new(),
            active_session_terminal_ids: BTreeSet::new(),
            session_terminal_focus_request: None,
            session_group_composer_focus_request: None,
            session_terminal_view: None,
            terminal_session_restart_pending: None,
            session_terminal_error: None,
            config,
            runtime: None,
            local_attached: None,
            home_owner_control: None,
            home_owner_install_task: None,
            webhook_server_handle: Arc::new(std::sync::Mutex::new(None)),
            home_owner_parked: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            home_yield_task: None,
            local_attached_watch_task: None,
            ssh_conflict_policy_overrides: HashMap::new(),
            computer_runtime: None,
            computer_tokio: None,
            computer_attention_task: None,
            session_active_controls: HashMap::new(),
            browser_control_task: None,
            phone_control_task: None,
            computer_status: None,
            computer_driver_task: None,
            computer_panel_window: None,
            computer_panel_open_task: None,
            computer_panel_embedded: None,
            computer_panel_active: false,
            phone_panel: PhonePanelState::default(),
            remote_relay_server_allows_live_preview: None,
            bot_live_pill_window: None,
            bot_live_pill_open_task: None,
            bot_live_overlay_window: None,
            bot_live_overlay_open_task: None,
            speech_state: speech_host::DesktopSpeechState::default(),
            computer_panel_open_mode: None,
            _computer_panel_closed_subscription: Some(computer_panel_closed_subscription),
            backend: None,
            shared_workflow: None,
            shared_terminal: None,
            shared_management: None,
            runtime_status: RuntimeStatus::Starting,
            runtime_note: None,
            live_stream_lagged: None,
            runtime_note_error: None,
            runtime_registry_error: None,
            ui_state,
            ui_writer: None,
            persistence_note,
            settings_operation_notice: None,
            appearance_reload_pending: false,
            sidebar_overlay_open: false,
            sidebar_hover_preview_open: false,
            sidebar_hover_sources: 0,
            sidebar_hover_preview_suppressed_until: None,
            sidebar_hover_preview_close_task: None,
            sidebar_menu_hover_latch: false,
            sidebar_context_menu_target: None,
            sidebar_context_menu_runtime_id: None,
            sidebar_context_menu_id: None,
            sidebar_project_appearance_popover: None,
            sidebar_project_appearance_popover_runtime_id: None,
            sidebar_project_logo_upload_task: None,
            background_image_upload_task: None,
            sidebar_resize_drag: None,
            right_panel_resize_drag: None,
            fps_monitor: None,
            fps_hud_offset: FpsHudOffset::default(),
            fps_hud_drag: None,
            fps_monitor_recorder: None,
            pair_button_hovered: false,
            update_snapshot: UpdateSnapshot::default(),
            update_panel_open: false,
            update_auto_download_version: None,
            update_status_task: None,
            update_action_task: None,
            agent_update: AgentUpdateUiState::default(),
            remote_network_proxy: None,
            remote_network_proxy_task: None,
            plugin_advisory_task: None,
            update_panel_dismissed_by_mouse_down_out_at: None,
            rc_import_task: None,
            elicitation: ElicitationFormState::default(),
            ui_surface_inputs: BTreeMap::new(),
            ui_surface_forms: BTreeMap::new(),
            ui_surface_selection_handles: BTreeMap::new(),
            ui_surface_snapshots: BTreeMap::new(),
            artifact_pin_store: crate::artifact_pins::ArtifactPinStore::default(),
            artifact_selected_revision: BTreeMap::new(),
            artifact_pin_mode: BTreeSet::new(),
            artifact_active_pin_id: None,
            artifact_pin_input,
            artifact_show_delta: BTreeSet::new(),
            file_hover_preview: crate::file_hover_preview::FileHoverPreviewStore::default(),
            pasted_text_preview: None,
            pasted_text_preview_cache: crate::pasted_text_preview::PastedTextPreviewCache::default(
            ),
            reply_cards: crate::reply_cards::ReplyCardStore::default(),
            reply_card_selection_store: cx
                .new(|_| crate::reply_cards::ReplyCardSelectionStore::default()),
            ui_surface_html_cache: BTreeMap::new(),
            ui_surface_measured_heights: BTreeMap::new(),
            ui_surface_inline_loading: BTreeSet::new(),
            ui_surface_inline_activated: BTreeSet::new(),
            ui_surface_auto_activated: BTreeSet::new(),
            app_started_at_ms: vibex_core::unix_timestamp_ms(),
            composer_submission_locators: Vec::new(),
            composer_submission_states: Vec::new(),
            submission_poll_task: None,
            preview_overlay_open: false,
            right_rail_overlay_open: false,
            settings_open: false,
            settings_snapshot: None,
            open_settings_on_start: settings_open_on_start,
            settings_view,
            whats_new,
            remote_client: None,
            remote_ui_browser_service: None,
            timeline_inline_attachment_detail_failed: BTreeSet::new(),
            sidebar_store: RuntimeSidebarStore::default(),
            authority_generation: 0,
            ssh_provisioning: None,
            ssh_provisioning_start_task: None,
            ssh_provisioning_resolving: None,
            ssh_provisioning_preparing: None,
            ssh_provisioning_upload_progress: None,
            ssh_provisioning_preparing_task: None,
            ssh_provisioning_starting: false,
            ssh_provisioning_pending: VecDeque::new(),
            ssh_maintenance: SshMaintenanceState::default(),
            wsl_task: None,
            wsl_port_check_task: None,
            wsl_error: None,
            wsl_provisioning: None,
            wsl_provisioning_stage: None,
            wsl_provisioning_attempt: 0,
            wsl_provisioning_poll_task: None,
            wsl_keepalive: None,
            wsl_keepalive_runtime_id: None,
            wsl_watch_generation: 0,
            wsl_watch_task: None,
            ssh_provisioning_task: None,
            ssh_provisioning_snapshot: None,
            ssh_provisioning_error: None,
            ssh_tunnel: None,
            ssh_tunnel_spec: None,
            ssh_tunnel_generation: 0,
            ssh_tunnel_task: None,
            runtime_registry,
            runtime_registry_store,
            runtime_pool: RuntimeConnectionPool::new(),
            sidebar_mirrors,
            config_scope: ConfigScopeState::default(),
            config_bound_runtime_id: None,
            usage_runtime_filter: UsageRuntimeFilter::All,
            command_palette_host_filter: None,
            pending_scoped_session_focus: None,
            pending_scoped_session_record_history: false,
            pending_scoped_session_locate: false,
            pending_scoped_new_session_runtime: None,
            pending_scoped_new_session_project: None,
            pending_scoped_new_session_folder: None,
            pending_scoped_new_session_group: None,
            pending_scoped_new_project_menu: false,
            local_sidebar_pump_task: None,
            sidebar_runtime_drop_target: None,
            sidebar_runtime_dragging_id: None,
            sidebar_top_nav_drop_target: None,
            sidebar_top_nav_dragging_item: None,
            sidebar_multi_instance_selected_tab_id: None,
            sidebar_instance_tab_scroll_offsets: HashMap::new(),
            sidebar_last_rendered_instance_tab_id: None,
            pending_sidebar_instance_tab_scroll_restore: None,
            sidebar_instance_tab_scroll_restore_seq: 0,
            sidebar_instance_tabs_scroll,
            sidebar_selected_instance_tab_anchor,
            pending_sidebar_tab_scroll: false,
            pending_sidebar_locate_selected: false,
            runtime_compatibility: BTreeMap::new(),
            ssh_profiles,
            ssh_data_dir_reconnects: BTreeMap::new(),
            wsl_profiles,
            wsl_runtime_labels,
            runtime_manager_open: false,
            runtime_manager_closing_since: None,
            runtime_manager_trigger_width: None,
            session_capabilities_open: false,
            session_capabilities_session: None,
            runtime_manager_stage: RuntimeManagerStage::List,
            runtime_manager_target: None,
            runtime_manager_nsh: None,
            runtime_edit,
            runtime_switch_pending: None,
            ssh_restore_fallback: None,
            remote_pairing_pending: false,
            remote_pairing_task: None,
            runtime_connect_errors: BTreeMap::new(),
            local_runtime_name: None,
            local_runtime_name_task: None,
            runtime_rename_task: None,
            code_workbench,
            preview_fullscreen_active: false,
            preview_fullscreen_sweep: false,
            last_inline_sidebar_animation: SidebarAnimationState::new(0.0, 0.0, false),
            timeline_dock_locked_width: None,
            preview_window: None,
            preview_window_open_task: None,
            preview_window_closing,
            _preview_window_closed_subscription: Some(preview_window_closed_subscription),
            window_handle,
            code_preview_visible: false,
            code_files_surface_visible: false,
            code_git_surface_visible: false,
            code_side_chat_supported: true,
            right_rail_mode: restored_right_rail_mode,
            workspace_layout_owner: None,
            git_pending_commit_count: 0,
            code_right_rail,
            management_view,
            management_refresh_in_flight: false,
            usage_view,
            usage_session_filter: None,
            usage_refresh_in_flight: false,
            forge_hub_view,
            forge_refresh_in_flight: false,
            workflow_flowchart_view,
            workflow_refresh_in_flight: false,
            workflow_running_count: 0,
            last_nsh_stage_visibility: (false, false, false),
            agent_subscription_quotas: BTreeMap::new(),
            agent_quota_loading: BTreeSet::new(),
            agent_auth_contexts: BTreeMap::new(),
            agent_auth_contexts_loading: false,
            composer_usage_hover_tab: ComposerUsageHoverTab::Session,
            global_search_nsh: None,
            command_palette_open: false,
            command_palette_query: String::new(),
            conversation_find,
            conversation_find_open: false,
            conversation_find_active_index: 0,
            conversation_find_query: String::new(),
            conversation_find_active_item_id: None,
            session_search_index: BTreeMap::new(),
            session_search_index_loading: false,
            session_search_generation: 0,
            authority_workbench_caches: HashMap::new(),
            authority_workbench_cache_lru: VecDeque::new(),
            remote_port_forwards: BTreeMap::new(),
            remote_image_cache: Arc::new(std::sync::Mutex::new(HashMap::new())),
            remote_image_cache_revision: 0,
            remote_image_fetch_tx,
            remote_image_fetch_task: None,
            remote_draft_sync_seq: Arc::new(std::sync::Mutex::new(HashMap::new())),
            remote_composer_command_cache: HashMap::new(),
            remote_session_search_hits: Vec::new(),
            remote_session_search_query: None,
            remote_session_search_task: None,
            remote_session_search_generation: 0,
            remote_wake_watchdog_task: None,
            last_window_inactive_at: None,
            ssh_askpass_task: None,
            remote_deferred_housekeeping_task: None,
            session_search_results: Rc::new(Vec::new()),
            session_search_results_query: None,
            session_search_scan_generation: 0,
            session_search_scan_task: None,
            pending_session_search_jump: None,
            session_search_highlight_item_id: None,
            session_search_highlight_query: None,
            conversation_find_active_match_ordinal: 0,
            pending_session_search_reveal_item_id: None,
            pending_permission_reveal_item_id: None,
            sidebar_rename_input,
            user_message_edit_input,
            composer_queue_edit_input,
            composer_goal_edit_input,
            image_editor_text_input,
            new_session_input,
            new_session_plugin_authoring: None,
            home_arena,
            session_companion,
            session_companion_battle_active,
            session_companion_lane_mirror,
            secondary_session_companions: BTreeMap::new(),
            browser_texture_orphans,
            preview_texture_graveyard: Vec::new(),
            child_agent_thumbnail_cache: user_message_thumbnails::UserMessageThumbnailCache::new(
                USER_MESSAGE_THUMBNAIL_CACHE_LIMIT,
            ),
            code_git_status_snapshot,
            code_workspace_file_index_snapshot,
            workspace_file_index_fingerprint,
            code_active_side_chat_session_ids,
            code_active_right_rail_tool_ids,
            unified_right_workbench_snapshot,
            code_git_rail: None,
            sidebar_auto_collapsed_for_stage: false,
            title_bar_drag_move: Rc::new(Cell::new(false)),
            new_session_worktree_name_input,
            new_session_worktree_path_input,
            new_session_project_search,
            new_session_base_ref_select,
            new_session_base_ref_choices: Vec::new(),
            new_session_folder_menu_open: false,
            new_session_project_menu_focus,
            new_session_project_trigger_bounds: None,
            workspaces: Vec::new(),
            sessions: Vec::new(),
            delegated_sessions: BTreeMap::new(),
            delegated_tree: BTreeMap::new(),
            delegated_pages: BTreeMap::new(),
            delegated_tree_generation: 0,
            delegated_refresh_task: None,
            delegated_refresh_wake: Arc::new(tokio::sync::Notify::new()),
            delegated_refresh_offset: 0,
            delegated_roots_dirty: false,
            delegated_reveal_target: None,
            delegated_deferred_parent: None,
            composer_delegations: BTreeMap::new(),
            sidebar_visible_session_ids: Vec::new(),
            delegated_collapsed_ids: restored_collapsed_delegated_ids,
            delegated_row_focus: RefCell::new(BTreeMap::new()),
            optimistically_removed_session_ids: BTreeSet::new(),
            deleted_session_ids: BTreeSet::new(),
            optimistically_archived_session_ids: BTreeSet::new(),
            pending_session_deletion_ids: BTreeSet::new(),
            pending_session_archive_ids: BTreeSet::new(),
            pending_session_restore_ids: BTreeSet::new(),
            archived_sessions: None,
            archived_sessions_total_count: 0,
            archived_sessions_has_more: false,
            archived_sessions_loading: false,
            archived_sessions_loading_more: false,
            archived_sessions_error: None,
            archived_sessions_generation: 0,
            archive_undo_notice: None,
            auto_archive_pass_pending: true,
            auto_archive_last_pass: None,
            optimistically_removed_project_ids: BTreeSet::new(),
            pending_project_deletion_ids: BTreeSet::new(),
            pending_worktree_rename_ids: BTreeSet::new(),
            pending_worktree_deletion_ids: BTreeSet::new(),
            optimistic_session_deletion_reconciliation_pending: false,
            optimistic_project_deletion_reconciliation_pending: false,
            sidebar_state,
            legacy_folder_reconcile_inputs: None,
            sidebar_scroll,
            selected_session_scroll_anchor,
            sidebar_batch_mode: false,
            sidebar_batch_runtime_id: None,
            sidebar_session_filter: SidebarSessionFilters::default(),
            sidebar_move_selected_items: BTreeSet::new(),
            sidebar_move_selection_anchor: None,
            sidebar_selection_index: SidebarSelectionIndex::default(),
            sidebar_folder_batch_ids: BTreeMap::new(),
            sidebar_folder_batch_ids_by_runtime: BTreeMap::new(),
            sidebar_rename_target: None,
            sidebar_rename_runtime_id: None,
            sidebar_rename_error: None,
            project_rename_pending: false,
            project_rename_task: None,
            sidebar_project_drag_state: None,
            sidebar_session_drag_state: None,
            sidebar_workspace_drag_state: None,
            sidebar_project_drop_target: None,
            sidebar_session_drop_target: None,
            sidebar_workspace_drop_target: None,
            sidebar_folder_drag_state: None,
            sidebar_group_drag_state: None,
            session_group_pane_drop_target: None,
            session_group_tab_scrolls: BTreeMap::new(),
            session_group_revealed_tab_ids: BTreeMap::new(),
            session_group_tab_drop_target: None,
            session_group_tab_removal_active: false,
            right_rail_activity_drop_target: None,
            session_group_view_loads: BTreeSet::new(),
            session_group_view_errors: BTreeMap::new(),
            session_group_available_width_rem: 72.0,
            session_group_pane_views: BTreeMap::new(),
            ad_hoc_pane_layout: None,
            composer_views: BTreeMap::new(),
            sidebar_organization_drop_target: None,
            sidebar_organization_root_drop_target: None,
            sidebar_auto_archive_task: None,
            sidebar_organization_task: None,
            session_group_presentation_task: None,
            session_group_presentation_recovery_pending: false,
            new_session_agent_drop_target: None,
            collapsed_project_restore: None,
            collapsed_project_restore_by_runtime: BTreeMap::new(),
            selected_session_id: selected_session_id.clone(),
            pending_new_session: None,
            pending_remote_new_session_filings: Vec::new(),
            pending_new_session_titles: HashMap::new(),
            pending_initial_turn_interrupts: BTreeMap::new(),
            pending_initial_turn_interrupt_locks: BTreeSet::new(),
            new_session_folder_id: None,
            new_session_group_id: None,
            new_session_pane_target: None,
            new_session_open: false,
            new_session_right_rail_open: false,
            new_session_preview_open: false,
            new_session_draft_initialized: false,
            new_session_project_menu_open: false,
            new_session_project_menu_mounted: false,
            new_session_project_menu_close_task: None,
            initial_new_session_panel_handled: false,
            initial_new_session_setup_pending: false,
            session_removal_new_session_pending: false,
            onboarding,
            agent_snapshots: Vec::new(),
            authority_new_session_caches: HashMap::new(),
            new_session_agent_id: None,
            new_session_logo_swap: None,
            new_session_runtime_selection: None,
            new_session_runtime_selection_provisional: false,
            pending_new_session_chip_selection: None,
            new_session_tools: SessionToolSettings::default(),
            new_session_runtime_menu_open: false,
            new_session_runtime_menu_view: ComposerRuntimeMenuView::AuthSource,
            new_session_runtime_menu_auth_source: None,
            new_session_runtime_search,
            new_session_composer_geometry: ComposerGeometry::default(),
            new_session_expanded: false,
            new_session_workspace,
            new_session_instance_menu_open: false,
            pending_new_session_workspace_setup: None,
            pending_new_session_folder_setup: None,
            pending_new_session_group_setup: None,
            pending_new_session_open_project_menu: false,
            new_session_workspace_needs_inferred_target: false,
            new_session_workspace_mode_menu_open: false,
            new_session_worktree_input_syncing: false,
            new_session_eligibility_error: None,
            workspace_contexts: BTreeMap::new(),
            workspace_context_generation: 0,
            new_session_attachments: Vec::new(),
            new_session_error: None,
            navigation_history,
            runtime_client_id: RuntimeClientId::new(),
            session_generation: 0,
            view: initial_view,
            view_session_id: selected_session_id,
            session_views: BTreeMap::new(),
            session_view_lru: VecDeque::new(),
            title_bar_view: None,
            sidebar_view: None,
            sidebar_header_view: None,
            sidebar_list_view: None,
            sidebar_hover_backdrop_view: None,
            sidebar_last_timestamp_repaint_ms: BTreeMap::new(),
            composer_skip_floating_companion: false,
            timeline_view: None,
            timeline_surface_views: BTreeMap::new(),
            turn_preview_rail_views: BTreeMap::new(),
            child_agent_rail_view: None,
            side_chat_sessions_by_id: BTreeMap::new(),
            discovered_side_chat_parents: BTreeMap::new(),
            remote_side_chat_session_ids: BTreeSet::new(),
            side_chat_pane_views: BTreeMap::new(),
            selection_menu: crate::selection_menu::SelectionMenuController::default(),
            selection_menu_settle_task: None,
            translation_state: crate::translation::ConversationTranslationState::default(),
            translation_leave_task: None,
            selection_translation_overlay_view: None,
            selection_translation_overlay_active: Rc::new(Cell::new(false)),
            timeline_painted_markdown_surfaces: BTreeSet::new(),
            #[cfg(test)]
            markdown_surfaces_built: 0,
            composer_drafts: ComposerDraftStore::default(),
            pending_timeline_turn_measurements: BTreeMap::new(),
            pending_timeline_surface_flush_sessions: BTreeMap::new(),
            timeline_surface_flush_scheduled: false,
            suppress_timeline_height_workbench_notify: false,
            pending_composer_geometries: BTreeMap::new(),
            child_agent_timelines: BTreeMap::new(),
            child_agent_markdown_states: BTreeMap::new(),
            markdown_surface_clock: 0,
            child_agent_expanded_delegations: BTreeSet::new(),
            child_agent_tabs: Vec::new(),
            child_agent_active_tab: None,
            child_agent_panel_active: false,
            plugin_slots,
            _plugin_ui_action_task: plugin_ui_action_task,
            _plugin_dev_watch_task: plugin_dev_watch_task,
            child_agent_timeline_scrollers: BTreeMap::new(),
            child_agent_timeline_scroller_revisions: BTreeMap::new(),
            child_agent_render_session: None,
            agent_streaming_surface_visible,
            runtime_catalog: None,
            runtime_catalog_is_provisional: false,
            runtime_cascade_projection: Vec::new(),
            runtime_provider_profiles: Vec::new(),
            optimistic_runtime_selections: BTreeMap::new(),
            runtime_selection_requests_in_flight: BTreeSet::new(),
            runtime_selection_initializations_in_flight: BTreeSet::new(),
            runtime_selection_uninitialized_sessions: BTreeSet::new(),
            cloned_preferred_runtime_selections: BTreeMap::new(),
            pending_clone_reveal_session: None,
            enabling_cloned_agents: BTreeSet::new(),
            runtime_selection_cancellations_in_flight: BTreeSet::new(),
            runtime_preference_write_fence: RuntimePreferenceWriteFence::default(),
            remote_token_usage_in_flight: None,
            token_usage_reads_in_flight: BTreeSet::new(),
            token_usage_reads_dirty: BTreeSet::new(),
            session_turn_usage_reads_in_flight: BTreeSet::new(),
            session_turn_usage_reads_dirty: BTreeSet::new(),
            remote_token_usage_task: None,
            composer_runtime_menu_open: false,
            composer_runtime_menu_session_id: None,
            composer_runtime_menu_view: ComposerRuntimeMenuView::AuthSource,
            composer_runtime_menu_agent_id: None,
            composer_runtime_menu_auth_source: None,
            composer_runtime_search,
            runtime_provider_scroll: ScrollHandle::new(),
            runtime_agent_row_scroll: ScrollHandle::new(),
            runtime_agent_row_reveal_pending: false,
            new_session_agent_tabs_scroll: ScrollHandle::new(),
            new_session_agent_tabs_revealed: None,
            runtime_provider_scroll_to_selection: false,
            runtime_provider_reveal_selection: None,
            runtime_provider_keyboard_selection: None,
            runtime_provider_search_focus_pending: false,
            runtime_provider_favorites_view: false,
            runtime_provider_collapsed_groups: BTreeSet::new(),
            runtime_menu_closing_since: None,
            runtime_menu_trigger_press_was_open: false,
            runtime_authentication_menu: None,
            runtime_choice_menu_open: None,
            new_session_command_entry: None,
            new_session_schedule: None,
            new_session_rephrase: None,
            message_schedule_editor: None,
            message_schedule_open: None,
            message_schedule_task: None,
            prompt_drafts_open: None,
            prompt_drafts_popover: None,
            prompt_draft_preview: None,
            prompt_draft_undo: None,
            composer_queue: Vec::new(),
            composer_queue_serial: 0,
            composer_queue_restore_pending: false,
            composer_queue_synced_remote_message_ids: BTreeSet::new(),
            parked_composer_queues: BTreeMap::new(),
            composer_queue_session_loads: BTreeSet::new(),
            sessions_loaded: false,
            composer_queue_manual_session_ids: BTreeSet::new(),
            composer_queue_paused_session_ids: BTreeSet::new(),
            composer_queue_edit_paused_session_ids: BTreeSet::new(),
            composer_queue_ready_after_continuation_session_ids: BTreeSet::new(),
            composer_queue_flush_scheduled: false,
            composer_queue_interrupted_session_ids: BTreeSet::new(),
            composer_queue_steering_dispatches: BTreeMap::new(),
            composer_queue_dispatch_fences: BTreeMap::new(),
            native_steering_supported_session_ids: BTreeSet::new(),
            native_steering_unsupported_session_ids: BTreeSet::new(),
            native_steering_probed_generations: BTreeMap::new(),
            in_flight_native_steer_message_ids: BTreeMap::new(),
            in_flight_interrupt_sessions: BTreeSet::new(),
            optimistic_user_messages: BTreeMap::new(),
            optimistic_settle_epoch: 0,
            settled_optimistic_item_epochs: BTreeMap::new(),
            remote_pending_submission_keys: BTreeMap::new(),
            parked_optimistic_submissions: BTreeMap::new(),
            startup_loading: true,
            startup_loading_indicator_visible: false,
            startup_loading_started_at: Instant::now(),
            agent_action_pending: false,
            fork_session_pending: false,
            pending_agent_turn_session_ids: BTreeSet::new(),
            pending_agent_turn_revisions: BTreeMap::new(),
            session_turn_generations: BTreeMap::new(),
            turn_stall_watches: BTreeMap::new(),
            unread_agent_completion_session_ids: BTreeSet::new(),
            unread_agent_message_counts: BTreeMap::new(),
            unread_completion_watermarks: BTreeMap::new(),
            parked_unread_states: BTreeMap::new(),
            pending_user_request_ids: BTreeMap::new(),
            notification_suppressed_session_ids: BTreeSet::new(),
            pending_agent_failure_hints: Vec::new(),
            pending_runtime_mode_notices: Vec::new(),
            notified_config_degradations: BTreeSet::new(),
            notified_timeline_sequences: BTreeMap::new(),
            auto_continue_enabled_by_default,
            auto_continue_default_project_ids,
            auto_continue_disabled_project_ids,
            auto_continue_session_ids,
            auto_continue_paused_session_ids,
            auto_continue_stopped_session_ids: auto_continue_stopped_session_ids.clone(),
            // A stop is a decision about one turn, and the relaunch is looking
            // at that same unfinished turn: restoring it as the turn pause is
            // what keeps the continuation from firing before the reader has
            // seen the transcript they stopped. A new turn lifts it again.
            auto_continue_paused_turn_session_ids: auto_continue_stopped_session_ids,
            auto_continue_handled_turns: BTreeMap::new(),
            auto_continue_turn_statuses: BTreeMap::new(),
            auto_continue_failure_states: BTreeMap::new(),
            auto_continue_probe_attempts: BTreeMap::new(),
            auto_continue_probe_tasks: BTreeMap::new(),
            auto_continue_countdowns: BTreeMap::new(),
            failover_countdown: None,
            failover_countdown_task: None,
            failover_notices: Vec::new(),
            auto_continue_countdown_tasks: BTreeMap::new(),
            last_visibility: WorkbenchVisibility::resolve(DEFAULT_WIDTH, DEFAULT_HEIGHT),
            boot_task: None,
            boot_generation: 0,
            event_task: None,
            agent_overview_task: None,
            remote_reads: RemoteReadState::default(),
            agent_catalog_task: None,
            agent_catalog_retry_task: None,
            new_session_agent_download_task: None,
            agent_catalog_retry_pending: false,
            runtime_authentication_task: None,
            runtime_authentication_handoff_task: None,
            runtime_authentication_callback_bridge: None,
            agent_overview_generation: 0,
            agent_catalog_generation: 0,
            runtime_authentication_generation: 0,
            agent_load_task: None,
            agent_projection_task: None,
            agent_terminal_task: None,
            agent_action_task: None,
            fork_session_task: None,
            queued_fork_session_ids: VecDeque::new(),
            session_search_index_task: None,
            sidebar_picker_task: None,
            new_session_eligibility_task: None,
            workspace_context_task: None,
            worktree_assistance_task: None,
            worktree_assistance_operation_id: None,
            runtime_heartbeat_task: None,
            agent_poll_task: None,
            retired_runtime_shutdowns: Vec::new(),
            runtime_shutdown_done: None,
            composer_attachment_task: None,
            startup_loading_indicator_task: None,
            startup_loading_release_task: None,
            appearance_subscription: None,
            window_activation_subscription: None,
            quit_subscription: None,
            _agent_subscriptions: Vec::new(),
            bot_shell: initial_bot_shell,
            session_popouts: session_popout::SessionPopoutManager::new(),
        };
        this.register_workbench_input_subscriptions(window, cx);
        this.register_workbench_panel_subscriptions(window, cx);
        this.start_workbench_background_tasks(remote_image_fetch_rx, window, cx);
        this
    }

    fn init_runtime_edit_state(window: &mut Window, cx: &mut Context<Self>) -> RuntimeEditState {
        let runtime_edit_name_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(locale::text(
                "Display name",
                "显示名称",
                "顯示名稱",
            ))
        });
        let runtime_edit_client_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(locale::text(
                "ssh client path (optional)",
                "ssh 客户端路径（可选）",
                "ssh 用戶端路徑（可選）",
            ))
        });
        let runtime_edit_config_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(locale::text(
                "ssh config path (optional)",
                "ssh 配置路径（可选）",
                "ssh 設定路徑（可選）",
            ))
        });
        let runtime_edit_workspaces_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 4)
                .placeholder(locale::text(
                    "Workspace roots, one per line",
                    "工作区根目录，每行一个",
                    "工作區根目錄，每行一個",
                ))
        });
        let runtime_edit_local_port_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(locale::text(
                "Local tunnel port",
                "本地隧道端口",
                "本機通道連接埠",
            ))
        });
        let runtime_edit_home_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(locale::text(
                "Runtime data directory (empty = independent)",
                "运行时数据目录（留空为独立数据）",
                "執行階段資料目錄（留空為獨立資料）",
            ))
        });
        RuntimeEditState {
            pending: None,
            advanced_expanded: false,
            name_input: runtime_edit_name_input,
            client_input: runtime_edit_client_input,
            config_input: runtime_edit_config_input,
            workspaces_input: runtime_edit_workspaces_input,
            local_port_input: runtime_edit_local_port_input,
            error: None,
            home_input: runtime_edit_home_input,
            homes: Vec::new(),
            homes_scanning: false,
            homes_error: None,
            homes_task: None,
        }
    }

    fn register_workbench_input_subscriptions(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let new_session_input = self.new_session_input.clone();
        let agent_subscriptions = vec![
            cx.observe(&self.home_arena, |_, _, cx| cx.notify()),
            // The composer's lane draws itself: every pose it takes repaints the
            // lane's own view, which is what keeps a running turn from
            // rebuilding this page thirty times a second. Only the surface the
            // page mounts — the strip, or the veil a duel draws over the page —
            // makes the page rebuild.
            cx.subscribe(
                &self.session_companion,
                |_, _, _: &crate::arena::SurfaceChanged, cx| cx.notify(),
            ),
            // A won encounter unlocks its guardian's companion effect for good:
            // the victory is recorded the moment the duel ends, whether it was
            // fought on the home page or over a session.
            cx.subscribe(
                &self.home_arena,
                |this, _, event: &crate::arena::Awakened, cx| {
                    this.unlock_companion(event.key, event.clear_ms, cx)
                },
            ),
            cx.subscribe(
                &self.session_companion,
                |this, _, event: &crate::arena::Awakened, cx| {
                    this.unlock_companion(event.key, event.clear_ms, cx)
                },
            ),
            cx.subscribe_in(
                &self.conversation_find,
                window,
                |this, _, event, _, cx| match event {
                    InputEvent::Change => {
                        this.conversation_find_active_index = 0;
                        this.conversation_find_query = normalized_session_search_query(
                            this.conversation_find.read(cx).value().as_ref(),
                        );
                        this.reveal_active_conversation_find_match(cx);
                    }
                    InputEvent::PressEnter { shift: false, .. } => {
                        this.select_next_conversation_find_match(1, cx)
                    }
                    InputEvent::PressEnter { shift: true, .. } => {
                        this.select_next_conversation_find_match(-1, cx)
                    }
                    InputEvent::Focus | InputEvent::Blur => {}
                },
            ),
            cx.subscribe_in(
                &self.user_message_edit_input,
                window,
                |this, _, event, window, cx| match event {
                    InputEvent::PressEnter { shift: false, .. } => {
                        this.submit_inline_user_message_edit(window, cx)
                    }
                    InputEvent::Change
                    | InputEvent::Focus
                    | InputEvent::Blur
                    | InputEvent::PressEnter { shift: true, .. } => cx.notify(),
                },
            ),
            cx.subscribe_in(
                &self.composer_queue_edit_input,
                window,
                |this, _, event, _, cx| match event {
                    InputEvent::PressEnter { shift: false, .. } => {
                        this.save_composer_queue_edit(cx)
                    }
                    InputEvent::Change
                    | InputEvent::Focus
                    | InputEvent::Blur
                    | InputEvent::PressEnter { shift: true, .. } => cx.notify(),
                },
            ),
            cx.subscribe_in(
                &self.composer_goal_edit_input,
                window,
                |this, _, event, _, cx| match event {
                    InputEvent::PressEnter { shift: false, .. } => this.save_composer_goal_edit(cx),
                    InputEvent::Change
                    | InputEvent::Focus
                    | InputEvent::Blur
                    | InputEvent::PressEnter { shift: true, .. } => cx.notify(),
                },
            ),
            cx.subscribe(
                &self.new_session_project_search,
                |_, _, _: &InputEvent, cx| cx.notify(),
            ),
            cx.subscribe(
                &self.new_session_base_ref_select,
                |this, _, event: &SelectEvent<Vec<NewSessionBaseRefChoice>>, cx| {
                    let SelectEvent::Confirm(base_ref) = event;
                    if let Some(base_ref) = base_ref {
                        this.set_new_session_base_ref(base_ref.clone(), cx);
                    }
                },
            ),
            cx.subscribe(
                &self.new_session_runtime_search,
                |this, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.clear_runtime_provider_keyboard_selection();
                    }
                    cx.notify()
                },
            ),
            cx.subscribe(
                &self.composer_runtime_search,
                |this, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.clear_runtime_provider_keyboard_selection();
                    }
                    cx.notify()
                },
            ),
            cx.subscribe_in(
                &self.sidebar_rename_input,
                window,
                |this, _, event, _, cx| match event {
                    InputEvent::PressEnter { shift: false, .. } => this.commit_sidebar_rename(cx),
                    InputEvent::Blur => this.finish_sidebar_rename_on_blur(cx),
                    InputEvent::Change
                    | InputEvent::Focus
                    | InputEvent::PressEnter { shift: true, .. } => {}
                },
            ),
            cx.subscribe(&self.image_editor_text_input, |_, _, _: &InputEvent, cx| {
                cx.notify()
            }),
            cx.subscribe_in(
                &new_session_input,
                window,
                |this, _, event, window, cx| match event {
                    InputEvent::PressEnter { secondary, shift } if !shift => {
                        let command_enter =
                            this.ui_state.composer.message_send_key == MessageSendKey::CommandEnter;
                        if command_enter && !*secondary {
                            this.new_session_input
                                .update(cx, |input, cx| input.replace("\n", window, cx));
                            this.sync_inline_composer_attachments(true, cx);
                        } else if !command_enter || *secondary {
                            this.handle_new_session_enter(window, cx)
                        }
                    }
                    InputEvent::Change => {
                        this.sync_inline_composer_attachments(true, cx);
                        this.new_session_rephrase_draft_edited(cx);
                        this.sync_composer_command_entry(ComposerTarget::NewSession, cx);
                        this.refresh_new_session_worktree_suggestions(window, cx);
                        this.refresh_suggestions(ComposerTarget::NewSession, window, cx);
                    }
                    InputEvent::Focus => {
                        this.refresh_active_suggestions(ComposerTarget::NewSession, cx)
                    }
                    InputEvent::PressEnter { shift: true, .. } | InputEvent::Blur => cx.notify(),
                    InputEvent::PressEnter { shift: false, .. } => {}
                },
            ),
            cx.subscribe(
                &self.new_session_worktree_name_input,
                |this, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change)
                        && !this.new_session_worktree_input_syncing
                    {
                        let value = this
                            .new_session_worktree_name_input
                            .read(cx)
                            .value()
                            .to_string();
                        if value != this.new_session_workspace.worktree_name {
                            this.new_session_workspace.set_worktree_name(value);
                        }
                    }
                    cx.notify();
                },
            ),
            cx.subscribe(
                &self.new_session_worktree_path_input,
                |this, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change)
                        && !this.new_session_worktree_input_syncing
                    {
                        let value = this
                            .new_session_worktree_path_input
                            .read(cx)
                            .value()
                            .to_string();
                        if value != this.new_session_workspace.worktree_path {
                            this.new_session_workspace.set_worktree_path(value);
                        }
                    }
                    cx.notify();
                },
            ),
        ];
        self._agent_subscriptions.extend(agent_subscriptions);
    }

    fn register_workbench_panel_subscriptions(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self._agent_subscriptions.push(cx.observe_in(
            &self.code_workbench,
            window,
            |this, workbench, _, cx| {
                let next_count = workbench.read(cx).git_pending_commit_count();
                let next_index_fp = this
                    .code_workspace_file_index_snapshot
                    .borrow()
                    .index
                    .fingerprint();
                let count_changed = this.git_pending_commit_count != next_count;
                let index_changed = this.workspace_file_index_fingerprint != next_index_fp;
                if !count_changed && !index_changed {
                    return;
                }
                this.git_pending_commit_count = next_count;
                if index_changed {
                    this.workspace_file_index_fingerprint = next_index_fp;
                    this.timeline_turn_views.clear();
                    this.notify_timeline_surface_views_only(cx);
                }
                if count_changed {
                    cx.notify();
                }
            },
        ));
        self._agent_subscriptions.push(cx.subscribe_in(
            &self.code_workbench,
            window,
            |this, _, event: &CodeWorkbenchEvent, window, cx| match event {
                CodeWorkbenchEvent::LayoutChanged { fullscreen } => {
                    if *fullscreen
                        && this
                            .right_panel_resize_drag
                            .is_some_and(|drag| drag.panel == RightPanelKind::Preview)
                    {
                        this.right_panel_resize_drag = None;
                    }
                    if this.preview_fullscreen_active != *fullscreen {
                        this.preview_fullscreen_active = *fullscreen;
                        // The panel is docked on both sides of the flip: full
                        // screen widens its slot over the workbench column, so
                        // the seam travels right-to-left on the way out and
                        // left-to-right on the way back in.
                        this.preview_fullscreen_sweep = true;
                        cx.notify();
                    }
                }
                // The HD toggle lives in the panel, but the preference is the
                // settings': the write is queued here so a restart keeps it.
                CodeWorkbenchEvent::BrowserCaptureQualityChanged(quality) => {
                    this.set_browser_capture_quality(*quality, cx);
                }
                CodeWorkbenchEvent::EditorTabDisplayModeChanged(mode) => {
                    this.set_editor_tab_display_mode(*mode, cx);
                }
                CodeWorkbenchEvent::InlineUiSurfaceReady => {
                    cx.notify();
                }
                CodeWorkbenchEvent::InlineUiSurfaceResized {
                    surface_id,
                    height_px,
                } => {
                    let prev = this
                        .ui_surface_measured_heights
                        .insert(surface_id.clone(), *height_px);
                    if prev != Some(*height_px) {
                        this.invalidate_ui_surface_turn_measurement(surface_id);
                        cx.notify();
                    }
                }
                CodeWorkbenchEvent::InlineUiSurfacesReclaimed(surface_ids) => {
                    let mut changed = false;
                    for surface_id in surface_ids {
                        if this.ui_surface_inline_activated.remove(surface_id) {
                            this.invalidate_ui_surface_turn_measurement(surface_id);
                            changed = true;
                        }
                    }
                    if changed {
                        this.rebuild_timeline_sizes();
                    }
                    cx.notify();
                }
                CodeWorkbenchEvent::InsertComposerReference { text, focus } => {
                    this.insert_composer_text_reference(text.clone(), *focus, window, cx);
                }
                CodeWorkbenchEvent::SendDiffReviewToAgent {
                    workspace_id,
                    prompt,
                    auto_send,
                } => {
                    this.send_diff_review_to_agent(
                        workspace_id.clone(),
                        prompt.clone(),
                        *auto_send,
                        window,
                        cx,
                    );
                }
                CodeWorkbenchEvent::FocusWorkspaceSearchRequested => {
                    this.open_right_rail_mode(RightRailMode::Files, cx);
                }
                CodeWorkbenchEvent::OpenRightRailRequested(mode) => {
                    this.open_right_rail_mode(*mode, cx);
                }
                CodeWorkbenchEvent::OpenCommandPaletteRequested => {
                    this.open_command_palette(window, cx);
                }
                CodeWorkbenchEvent::OpenNewSessionWithPrompt {
                    workspace_id,
                    prompt,
                } => {
                    this.open_new_session_with_prompt(
                        workspace_id.clone(),
                        prompt.clone(),
                        window,
                        cx,
                    );
                }
                CodeWorkbenchEvent::OpenForgeHub {
                    workspace_id,
                    pr_number,
                    open_create_pr,
                    target_tab,
                } => {
                    this.open_forge_hub(workspace_id.clone(), *pr_number, *open_create_pr, cx);
                    if let Some(tab) = *target_tab {
                        let resolved = workspace_id
                            .clone()
                            .or_else(|| this.resolve_session_forge_workspace_id());
                        this.forge_hub_view.update(cx, |hub, cx| {
                            hub.activate_tab(resolved, tab, cx);
                        });
                    }
                }
                CodeWorkbenchEvent::OpenSideChatRequested { pane_id } => {
                    if !this.new_session_open {
                        this.open_side_chat_for_selected(None, pane_id.clone(), window, cx);
                    }
                }
                CodeWorkbenchEvent::DeleteSideChatRequested { session_id } => {
                    this.confirm_or_delete_side_chat(session_id, window, cx);
                }
                CodeWorkbenchEvent::FileSaved { workspace_id, path } => {
                    this.dispatch_plugin_hook_event(
                        "file.saved",
                        serde_json::json!({
                            "workspaceId": workspace_id.as_str(),
                            "path": path,
                        }),
                        window,
                        cx,
                    );
                }
                CodeWorkbenchEvent::OpenPluginCustomEditor {
                    workspace_id,
                    plugin_id,
                    editor_id,
                    path,
                } => {
                    this.open_custom_editor_for_file(
                        plugin_id.clone(),
                        editor_id.clone(),
                        workspace_id.clone(),
                        path.clone(),
                        window,
                        cx,
                    );
                }
                CodeWorkbenchEvent::RunPluginFileMenuCommand {
                    workspace_id,
                    plugin_id,
                    command_id,
                    path,
                    is_directory,
                } => {
                    this.dispatch_plugin_command(
                        plugin_id,
                        command_id,
                        serde_json::json!({
                            "workspaceId": workspace_id.as_str(),
                            "path": path,
                            "isDirectory": is_directory,
                        }),
                        window,
                        cx,
                    );
                }
                CodeWorkbenchEvent::OpenRemoteInExternalTool {
                    tool_id,
                    relative_path,
                } => {
                    this.handle_open_remote_in_external_tool(
                        tool_id.clone(),
                        relative_path.clone(),
                        cx,
                    );
                }
                CodeWorkbenchEvent::OpenRemoteLocalhostUrl { url } => {
                    this.open_remote_localhost_forwarded_url(url.clone(), window, cx);
                }
                CodeWorkbenchEvent::OpenUnifiedRightRailToolRequested {
                    tool_id,
                    label,
                    pane_id,
                } => {
                    this.activate_unified_right_rail_tool_from_menu(
                        tool_id.clone(),
                        label.clone(),
                        pane_id.clone(),
                        window,
                        cx,
                    );
                }
                CodeWorkbenchEvent::ToggleUnifiedPinnedFileTreeRequested => {
                    this.toggle_unified_pinned_file_tree(cx);
                }
                CodeWorkbenchEvent::GitStatusLoaded {
                    workspace_id,
                    branch,
                    dirty,
                } => {
                    this.record_active_workspace_git_status(
                        workspace_id,
                        branch.as_deref(),
                        *dirty,
                        cx,
                    );
                }
                CodeWorkbenchEvent::GitRepositoryUnavailable { workspace_id } => {
                    this.record_active_workspace_git_unavailable(workspace_id, cx);
                }
            },
        ));
        self._agent_subscriptions.push(cx.subscribe(
            &self.management_view,
            |this, _, event: &ManagementEvent, cx| match event {
                ManagementEvent::AgentRegistryChanged => this.load_agent_overview(cx),
                ManagementEvent::AgentToolToggled {
                    agent_id,
                    tool,
                    enabled,
                } => this.set_agent_tool_enabled(agent_id.clone(), *tool, *enabled, cx),
                ManagementEvent::OpenComputerSettings => {}
                ManagementEvent::OpenPluginView { .. }
                | ManagementEvent::OpenConnectCloudAssistant { .. } => {}
                ManagementEvent::PluginsCatalogChanged => {
                    if this.management_matches_active_authority() {
                        this.refresh_plugin_slots(cx);
                    }
                    this.refresh_cloud_assistant_catalog(cx);
                }
                ManagementEvent::PluginSettingsChanged { plugin_id } => {
                    if this.management_matches_active_authority() {
                        this.plugin_slots
                            .notify_plugin_settings_changed(plugin_id, cx);
                    }
                    this.refresh_cloud_assistant_catalog(cx);
                }
                ManagementEvent::ThemeAppearanceChanged
                | ManagementEvent::ApplyPluginTheme { .. }
                | ManagementEvent::StartPluginAuthoringMode(_) => {}
                ManagementEvent::RouteGroupOrderChanged {
                    agent_id,
                    ordered_route_ids,
                } => {
                    for (index, route_id) in ordered_route_ids.iter().enumerate() {
                        this.ui_state.composer.route_group_order.insert(
                            format!("{agent_id}:{route_id}"),
                            i64::try_from(index).expect("route group order index fits in i64"),
                        );
                    }
                    this.queue_ui_state();
                    cx.notify();
                }
                ManagementEvent::RouteGroupRecommendationsDismissed => {
                    if !this.ui_state.route_group_recommendations_dismissed {
                        this.ui_state.route_group_recommendations_dismissed = true;
                        this.flush_ui_state_now();
                    }
                }
                ManagementEvent::AgentUpdatePolicyChanged { agent_id, policy } => {
                    match policy.clone() {
                        Some(policy) => {
                            this.ui_state
                                .desktop_behavior
                                .agent_updates
                                .agent_overrides
                                .insert(agent_id.clone(), policy);
                        }
                        None => {
                            this.ui_state
                                .desktop_behavior
                                .agent_updates
                                .agent_overrides
                                .remove(agent_id);
                        }
                    }
                    this.sync_agent_update_settings(cx);
                    if let Some(runtime) = this.runtime.as_ref()
                        && let Ok(parsed_id) = AgentId::parse(agent_id)
                    {
                        let agent_monitor = runtime.agent_updates();
                        gpui_tokio::Tokio::handle(cx).spawn_blocking(move || {
                            agent_monitor.reconcile_agent(&parsed_id);
                        });
                    }
                    this.sync_update_panel(cx);
                    this.queue_ui_state();
                    cx.notify();
                }
            },
        ));
        self._agent_subscriptions.push(cx.subscribe_in(
            &self.management_view,
            window,
            |this, _, event: &ManagementEvent, window, cx| match event {
                ManagementEvent::OpenComputerSettings => {
                    this.open_computer_settings(window, cx);
                }
                ManagementEvent::OpenPluginView { plugin_id, view_id } => {
                    this.open_plugin_view_by_id(plugin_id, view_id, window, cx);
                }
                ManagementEvent::OpenConnectCloudAssistant { connector_id } => {
                    this.enter_bot_mode(cx);
                    this.bot_shell.cloud_assistant_dialog.open = true;
                    this.bot_shell.cloud_assistant_dialog.reconnect_account_id = None;
                    this.bot_shell.cloud_assistant_dialog.selected_connector_id =
                        Some(connector_id.clone());
                    this.bot_shell.cloud_assistant_dialog.busy = false;
                    this.bot_shell.cloud_assistant_dialog.error = None;
                    this.refresh_cloud_assistant_catalog(cx);
                    cx.notify();
                }
                ManagementEvent::PluginSettingsChanged { .. } => {}
                ManagementEvent::PluginsCatalogChanged
                | ManagementEvent::ThemeAppearanceChanged => {
                    if matches!(event, ManagementEvent::ThemeAppearanceChanged)
                        && this.management_view.read(cx).has_active_theme_preview()
                    {
                        this.mark_live_theme_authoring_user_override();
                    }
                    this.sync_workbench_window_backdrop(window, cx);
                    this.settings_view.update(cx, |settings, cx| {
                        settings.reload_theme_palette_cards(cx);
                    });
                    cx.notify();
                }
                ManagementEvent::ApplyPluginTheme { light_id, dark_id } => {
                    this.settings_view.update(cx, |settings, cx| {
                        settings.reload_theme_palette_cards(cx);
                    });
                    match (light_id.as_deref(), dark_id.as_deref()) {
                        (Some(light), Some(dark)) => {
                            this.set_theme_pair(light, dark, window, cx);
                        }
                        (Some(light), None) => {
                            this.set_theme_variant(GpuiThemeMode::Light, light, window, cx);
                        }
                        (None, Some(dark)) => {
                            this.set_theme_variant(GpuiThemeMode::Dark, dark, window, cx);
                        }
                        (None, None) => {
                            this.sync_workbench_window_backdrop(window, cx);
                            cx.notify();
                        }
                    }
                    this.settings_view.update(cx, |settings, cx| {
                        settings.notify_settings_changed(cx);
                    });
                }
                ManagementEvent::StartPluginAuthoringMode(draft) => {
                    this.open_new_session_for_plugin_authoring(draft.clone(), window, cx);
                }
                _ => {}
            },
        ));
        self._agent_subscriptions.push(cx.observe_in(
            &self.management_view,
            window,
            |this, management, _, cx| {
                let next_in_flight = management.read(cx).is_loading();
                if this.management_refresh_in_flight == next_in_flight {
                    return;
                }
                this.management_refresh_in_flight = next_in_flight;
                cx.notify();
            },
        ));
        self._agent_subscriptions.push(cx.observe_in(
            &self.usage_view,
            window,
            |this, usage, _, cx| {
                let next_in_flight = usage.read(cx).is_loading();
                if this.usage_refresh_in_flight == next_in_flight {
                    return;
                }
                this.usage_refresh_in_flight = next_in_flight;
                cx.notify();
            },
        ));
        self._agent_subscriptions.push(cx.observe_in(
            &self.forge_hub_view,
            window,
            |this, hub, _, cx| {
                let next_in_flight = hub.read(cx).is_loading();
                if this.forge_refresh_in_flight == next_in_flight {
                    return;
                }
                this.forge_refresh_in_flight = next_in_flight;
                cx.notify();
            },
        ));
        self._agent_subscriptions.push(cx.subscribe_in(
            &self.forge_hub_view,
            window,
            |this, _, event: &crate::forge_hub::ForgeHubEvent, window, cx| match event {
                crate::forge_hub::ForgeHubEvent::StartSessionWithPrompt {
                    workspace_id,
                    prompt,
                } => {
                    this.open_new_session_with_prompt(
                        Some(workspace_id.clone()),
                        prompt.clone(),
                        window,
                        cx,
                    );
                }
                crate::forge_hub::ForgeHubEvent::OpenSession { session_id } => {
                    this.focus_session_from_notification(session_id.as_str(), cx);
                }
                crate::forge_hub::ForgeHubEvent::InsertComposerSnippet { text } => {
                    this.insert_composer_text_reference(text.clone(), true, window, cx);
                }
                crate::forge_hub::ForgeHubEvent::OpenExternalUrl { url } => {
                    cx.open_url(url);
                }
                crate::forge_hub::ForgeHubEvent::StatusToast { message, is_error } => {
                    let msg = message.clone();
                    let kind = if *is_error {
                        NotificationType::Error
                    } else {
                        NotificationType::Success
                    };
                    window.defer(cx, move |window, cx| {
                        if Theme::global(cx).notification.placement != Anchor::TopCenter {
                            Theme::global_mut(cx).notification.placement = Anchor::TopCenter;
                        }
                        hint_layer::push(window, hint_notification(kind, msg).autohide(true), cx);
                    });
                }
                crate::forge_hub::ForgeHubEvent::StateChanged {
                    workspace_id,
                    state,
                } => {
                    if this.config_bound_runtime_id.as_deref().is_none()
                        || this.config_bound_runtime_id.as_deref() == Some(LOCAL_RUNTIME_ID)
                        || workspace_id.as_ref().is_some_and(|ws_id| {
                            this.workspaces.iter().any(|(_, ws)| ws.id == *ws_id)
                        })
                    {
                        if let Some(workspace_id) = workspace_id {
                            this.ui_state.workbench.repo_hub_workspace_id =
                                Some(workspace_id.as_str().to_string());
                        }
                        this.ui_state.workbench.repo_hub = state.clone();
                        this.queue_ui_state();
                    }
                }
                crate::forge_hub::ForgeHubEvent::RequestOpenProjectFolder => {
                    this.open_project_directory_picker_for_forge_hub(window, cx);
                }
            },
        ));
        self._agent_subscriptions.push(cx.observe_in(
            &self.workflow_flowchart_view,
            window,
            |this, wf, _, cx| {
                let next_in_flight = wf.read(cx).is_loading();
                if this.workflow_refresh_in_flight == next_in_flight {
                    return;
                }
                this.workflow_refresh_in_flight = next_in_flight;
                cx.notify();
            },
        ));
        self._agent_subscriptions.push(cx.subscribe_in(
            &self.workflow_flowchart_view,
            window,
            |this, _, event: &crate::workflow_flowchart::WorkflowFlowchartEvent, window, cx| {
                match event {
                    crate::workflow_flowchart::WorkflowFlowchartEvent::OpenStepSession(sid) => {
                        this.focus_session_from_notification(sid.as_str(), cx);
                    }
                    crate::workflow_flowchart::WorkflowFlowchartEvent::InjectStepFollowup {
                        session_id,
                        note,
                    } => {
                        this.focus_session_from_notification(session_id.as_str(), cx);
                        this.insert_composer_text_reference(note.clone(), true, window, cx);
                    }
                    crate::workflow_flowchart::WorkflowFlowchartEvent::RunningSummaryChanged {
                        running_count,
                        ..
                    } => {
                        if this.workflow_running_count != *running_count {
                            this.workflow_running_count = *running_count;
                            cx.notify();
                        }
                    }
                }
            },
        ));
        let selection_workbench = cx.weak_entity();
        let selection_window = window.window_handle();
        self._agent_subscriptions
            .push(TextSelection::observe_touch_selection(
                window,
                cx,
                move |cx| {
                    let weak = selection_workbench.clone();
                    let _ = cx.update_window(selection_window, |_, window, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            this.on_window_text_selection_changed(window, cx);
                        });
                    });
                },
            ));
    }

    fn start_workbench_background_tasks(
        &mut self,
        remote_image_fetch_rx: mpsc::UnboundedReceiver<(vibex_core::WorkspaceId, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = self;
        this.schedule_startup_loading_indicator(cx);
        this.start_sidebar_auto_archive_schedule(cx);
        this.start_remote_image_fetcher(remote_image_fetch_rx, cx);
        this.start_ssh_askpass_listener(cx);
        this.start_remote_wake_watchdog(cx);
        // The stable shell asks once about RC data sitting next to its own
        // home. The answer decides the first runtime start, so it is deferred
        // to the first frame where the window it renders in exists.
        let workbench = cx.weak_entity();
        window.defer(cx, move |window, cx| {
            let _ = workbench.update(cx, |this, cx| {
                if !this.begin_rc_import_prompt(window, cx) {
                    this.begin_runtime_start(cx);
                }
            });
        });
        this.bind_to_window(window, cx);
        this.quit_subscription = Some(cx.on_app_quit(|this, cx| {
            let code_workbench_state = this.code_workbench.read(cx).persisted_state_for_exit();
            this.apply_code_workbench_state(code_workbench_state);
            if let Some(writer) = this.ui_writer.as_mut() {
                writer.queue(this.ui_state.clone(), unix_timestamp_ms());
                match writer.flush() {
                    Ok(()) => eprintln!("vibex-foundation: ui-state-flushed"),
                    Err(error) => eprintln!("GPUI UI-state exit flush failed: {error}"),
                }
            }
            // A user who turned on automatic updates and then quit without
            // pressing Install still gets the verified update: install it
            // before the runtime stops, so the next launch runs it. The
            // self-replacing AppImage path is already complete at that point;
            // system installers finish in their own window.
            let install_on_exit = this.ui_state.desktop_behavior.auto_update
                && matches!(this.update_snapshot.state, UpdateState::Staged { .. });
            this.sidebar_mirrors.flush_on_exit();
            let pooled_clients = this.runtime_pool.shutdown_all();
            let pooled_disconnect = (!pooled_clients.is_empty()).then(|| {
                gpui_tokio::Tokio::spawn(cx, async move {
                    for client in pooled_clients {
                        let _ = client.backend.disconnect().await;
                    }
                })
            });
            let remote_ui_browser_shutdown = this.remote_ui_browser_service.take().map(|service| {
                gpui_tokio::Tokio::spawn(cx, async move {
                    service.shutdown().await;
                })
            });
            let shutdown = this.runtime.clone().map(|runtime| {
                gpui_tokio::Tokio::spawn(cx, async move {
                    if install_on_exit {
                        maybe_backup_before_nightly_install(&runtime);
                        match runtime.app_update().install().await {
                            Ok(_) => eprintln!("vibex-foundation: update-installed-on-exit"),
                            Err(error) => eprintln!(
                                "vibex-foundation: update-install-on-exit-failed code={}",
                                error.code
                            ),
                        }
                    }
                    runtime.shutdown().await
                })
            });
            async move {
                if let Some(pooled_disconnect) = pooled_disconnect {
                    let _ = pooled_disconnect.await;
                }
                if let Some(remote_ui_browser_shutdown) = remote_ui_browser_shutdown {
                    let _ = remote_ui_browser_shutdown.await;
                }
                if let Some(shutdown) = shutdown {
                    match shutdown.await {
                        Ok(Ok(())) => {
                            eprintln!("vibex-foundation: runtime-stopped");
                        }
                        Ok(Err(error)) => {
                            eprintln!("GPUI shared runtime shutdown failed: {}", error.code);
                        }
                        Err(error) => {
                            eprintln!("GPUI shared runtime shutdown task failed: {error}");
                        }
                    }
                }
            }
        }));
        if this.ui_state.developer.show_fps_monitor {
            this.start_fps_monitor_recording(window.window_handle().window_id(), cx);
        }
        this.sync_onboarding_welcome_carousel(cx);
        this.refresh_plugin_slots(cx);
    }

    pub(crate) fn ui_state(&self) -> &DesktopUiStateV1 {
        &self.ui_state
    }

    pub(crate) fn resolved_locale_for_tray(&self) -> locale::ResolvedLocale {
        self.resolved_locale()
    }

    pub(crate) fn bind_to_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.window_handle = Some(window.window_handle());
        if self.ui_state.appearance.theme == ModelThemeMode::System {
            let backdrop = self.backdrop();
            theme::apply_appearance(&self.ui_state.appearance, backdrop, Some(window), cx);
        }
        self.sync_workbench_window_backdrop(window, cx);
        self.appearance_subscription =
            Some(cx.observe_window_appearance(window, |this, window, cx| {
                if this.ui_state.appearance.theme == ModelThemeMode::System {
                    let backdrop = this.backdrop();
                    if theme::has_live_plugin_theme_preview() {
                        theme::resync_live_plugin_theme_preview_system_appearance(
                            &this.ui_state.appearance,
                            backdrop,
                            window,
                            cx,
                        );
                    } else {
                        theme::apply_appearance(
                            &this.ui_state.appearance,
                            backdrop,
                            Some(window),
                            cx,
                        );
                    }
                    this.sync_workbench_window_backdrop(window, cx);
                    cx.notify();
                }
            }));
        // A window nobody is looking at does not need to animate, but pausing
        // it is visible — a backgrounded workbench freezes until it is focused
        // again — so the motion gate only applies the pause when the appearance
        // setting asks for it. Recording the activation state here keeps that
        // decision in the motion layer.
        self.window_activation_subscription =
            Some(cx.observe_window_activation(window, |this, window, cx| {
                let active = window.is_window_active();
                motion::set_window_active(active, cx);
                if active {
                    let inactive_long_enough = this
                        .last_window_inactive_at
                        .take()
                        .is_some_and(|at| at.elapsed() >= Duration::from_secs(4));
                    if inactive_long_enough {
                        this.probe_remote_connections_on_resume(false, cx);
                    }
                } else {
                    this.last_window_inactive_at = Some(std::time::Instant::now());
                }
            }));
        let focus = if self.onboarding.open {
            self.onboarding.focus_handle.clone()
        } else {
            self.focus_handle.clone()
        };
        window.defer(cx, move |window, cx| {
            if window.focused(cx).is_none() {
                focus.focus(window, cx);
            }
        });
        // The schedule clock dispatches inside a window, so closing the window
        // leaves its tick with nowhere to run and the task stops. A window that
        // comes back has to take the clock over and catch up on anything that
        // fell due while there was none: drop the handle (it may name the task
        // that already stopped), arm the clock again, and run the due check
        // from this window's own deferred pass. `defer_in` also records this
        // window as the entity's window, so the first tick can update the
        // workbench even before the frame is drawn.
        self.message_schedule_task = None;
        self.start_message_schedule_timer(window, cx);
        cx.defer_in(window, |this, window, cx| {
            this.dispatch_due_messages(unix_timestamp_ms(), window, cx);
        });
    }

    pub(crate) fn prepare_for_window_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) {
            window.close_all_dialogs(cx);
        }
        if window.has_active_sheet(cx) {
            window.close_sheet(cx);
        }
        if let Some(writer) = self.ui_writer.as_mut()
            && writer.has_pending_write()
            && let Err(error) = writer.flush()
        {
            self.persistence_note = Some(format!("UI state flush failed: {error}"));
        }
        self.settings_open = false;
        self.settings_snapshot = None;
        self.plugin_slots.active_settings_page = None;
        // Tear down window-bound embedded NSH hosts before the GPUI window is
        // destroyed (close-to-tray), so restoring a new window never leaves
        // command dispatchers or `AppView` window observers bound to the old
        // window handle.
        self.settings_view.update(cx, |settings, cx| {
            settings.closing_dialog = false;
            settings.shortcut_note = None;
            settings.phone_devices.stop_polling();
            settings.stop_nsh_host(cx);
        });
        self.management_view.update(cx, |management, cx| {
            management.stop_nsh_host(cx);
        });
        self.workflow_flowchart_view.update(cx, |workflows, cx| {
            workflows.stop_nsh_host(cx);
        });
        self.usage_view.update(cx, |usage, cx| {
            usage.stop_nsh_host(cx);
        });
        self.onboarding.stop_nsh_host(cx);
        self.whats_new.stop_nsh_host(cx);
        self.appearance_subscription = None;
        self.window_activation_subscription = None;
        cx.notify();
    }

    pub(crate) fn open_new_session_from_tray(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_new_session(None, window, cx);
    }

    pub(crate) fn open_management_from_tray(&mut self, cx: &mut Context<Self>) {
        self.open_management(cx);
    }

    pub(crate) fn open_workflows_from_tray(&mut self, cx: &mut Context<Self>) {
        if !self.ui_state.developer.workflows_beta {
            return;
        }
        self.open_workflows(cx);
    }

    pub(crate) fn open_repo_hub_from_tray(&mut self, cx: &mut Context<Self>) {
        self.open_forge_hub(None, None, false, cx);
    }

    pub(crate) fn open_bot_from_tray(&mut self, bot_id: vibex_core::BotId, cx: &mut Context<Self>) {
        self.select_bot_space_bot(bot_id, cx);
    }

    pub(crate) fn open_bots_from_tray(&mut self, cx: &mut Context<Self>) {
        self.enter_bot_mode(cx);
    }

    pub(crate) fn open_session_from_tray(
        &mut self,
        session_id: VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        if let Some(bot_id) = self.bot_for_session(&session_id).map(|b| b.id.clone()) {
            self.select_bot_space_topic(bot_id, session_id, cx);
            return;
        }
        self.focus_session_from_notification(session_id.as_str(), cx);
    }

    pub(crate) fn ensure_tray_today_usage_fresh(&mut self, cx: &mut Context<Self>) {
        let bindings = self.all_usage_backend_bindings();
        self.usage_view.update(cx, |usage, cx| {
            usage.sync_today_backends(bindings, cx);
            usage.ensure_today_statistics_fresh(cx);
        });
    }

    pub(crate) fn set_tray_widgets(
        &mut self,
        widgets: Vec<vibex_desktop_model::TrayWidgetItem>,
        cx: &mut Context<Self>,
    ) {
        self.ui_state.desktop_behavior.tray_widgets = widgets;
        self.queue_ui_state();
        cx.notify();
    }

    pub(crate) fn build_tray_panel_snapshot(
        &self,
        cx: &gpui::App,
    ) -> crate::tray_panel::TrayPanelSnapshot {
        use chrono::Timelike as _;
        use vibex_core::{BotExpressionState, ChangeRequestState, CheckRollupState};

        let mut sessions: Vec<&AgentSession> = self
            .sessions
            .iter()
            .filter(|s| {
                !matches!(
                    s.state,
                    AgentSessionState::Archived | AgentSessionState::Closed
                )
            })
            .collect();
        sessions.sort_by(|a, b| {
            let a_active = matches!(
                a.state,
                AgentSessionState::Running
                    | AgentSessionState::Initializing
                    | AgentSessionState::NeedsInput
            );
            let b_active = matches!(
                b.state,
                AgentSessionState::Running
                    | AgentSessionState::Initializing
                    | AgentSessionState::NeedsInput
            );
            b_active
                .cmp(&a_active)
                .then_with(|| b.updated_at_ms.cmp(&a.updated_at_ms))
        });

        let running_session_count = sessions
            .iter()
            .filter(|s| {
                matches!(
                    s.state,
                    AgentSessionState::Running | AgentSessionState::Initializing
                )
            })
            .count();

        let active_sessions = sessions
            .iter()
            .take(6)
            .map(|s| {
                let bot_avatar = self.bot_for_session(&s.id).map(|bot| {
                    let expression =
                        self.bot_shell
                            .statuses
                            .iter()
                            .find(|st| st.bot.id == bot.id)
                            .map(|st| st.expression)
                            .unwrap_or_else(|| {
                                if bot.paused {
                                    BotExpressionState::Paused
                                } else {
                                    match s.state {
                                        AgentSessionState::Running
                                        | AgentSessionState::Initializing => {
                                            BotExpressionState::Working
                                        }
                                        AgentSessionState::NeedsInput
                                        | AgentSessionState::Error => BotExpressionState::NeedsYou,
                                        _ => BotExpressionState::Idle,
                                    }
                                }
                            });
                    crate::tray_panel::TrayBotAvatarInfo {
                        bot_id: bot.id.clone(),
                        bot_name: bot.name.clone(),
                        avatar: bot.avatar.clone(),
                        expression,
                    }
                });
                crate::tray_panel::TraySessionSummary {
                    id: s.id.clone(),
                    title: self.display_session_title(s),
                    agent_id: s.agent_id.as_str().to_string(),
                    agent_label: runtime_agent_label(&self.agent_snapshots, &s.agent_id),
                    state: s.state,
                    bot_avatar,
                }
            })
            .collect();

        let mut pending_approvals: Vec<crate::tray_panel::TrayApprovalSummary> = sessions
            .iter()
            .filter(|s| s.state == AgentSessionState::NeedsInput)
            .map(|s| crate::tray_panel::TrayApprovalSummary {
                session_id: s.id.clone(),
                session_title: self.display_session_title(s),
            })
            .collect();
        if let Some(sid) = self.timeline.session_id.clone()
            && !self.timeline.pending_permission_ids().is_empty()
            && !pending_approvals.iter().any(|p| p.session_id == sid)
        {
            let title = self
                .sessions
                .iter()
                .find(|s| s.id == sid)
                .map(|s| self.display_session_title(s))
                .unwrap_or_else(|| sid.as_str().to_string());
            pending_approvals.insert(
                0,
                crate::tray_panel::TrayApprovalSummary {
                    session_id: sid,
                    session_title: title,
                },
            );
        }

        let today_stats = self.usage_view.read(cx).cached_today_statistics();
        let current_hour = chrono::Local::now().hour() as usize;
        let (today_tokens, total_requests, usage_buckets) = if let Some(stats) = today_stats {
            let total_tokens = stats.totals.total_tokens.value.unwrap_or(0);
            let buckets = crate::tray_panel::aggregate_today_usage_buckets(
                &stats.trend_buckets,
                current_hour,
            );
            (total_tokens, stats.totals.requests, buckets)
        } else {
            (0, 0, Vec::new())
        };

        let cached_quotas = self.usage_view.read(cx).cached_subscription_quotas();
        let mut quotas: Vec<crate::tray_panel::TrayQuotaSummary> = cached_quotas
            .iter()
            .filter_map(|q| {
                let remaining =
                    q.primary_window()
                        .and_then(|w| w.effective_remaining_percent())? as f32;
                Some(crate::tray_panel::TrayQuotaSummary {
                    agent_label: q.agent_label.clone(),
                    plan_label: q.plan_label.clone(),
                    remaining_percent: remaining,
                })
            })
            .collect();
        if quotas.is_empty() {
            for q in self.agent_subscription_quotas.values() {
                if let Some(remaining) = q
                    .primary_window()
                    .and_then(|w| w.effective_remaining_percent())
                {
                    quotas.push(crate::tray_panel::TrayQuotaSummary {
                        agent_label: q.agent_label.clone(),
                        plan_label: q.plan_label.clone(),
                        remaining_percent: remaining as f32,
                    });
                }
            }
        }

        let mut bots: Vec<crate::tray_panel::TrayBotSummary> = self
            .bot_shell
            .bots
            .iter()
            .filter(|bot| bot.archived_at_ms.is_none())
            .map(|bot| {
                let status = self.bot_shell.statuses.iter().find(|s| s.bot.id == bot.id);
                let expression = status.map(|s| s.expression).unwrap_or_else(|| {
                    if bot.paused {
                        BotExpressionState::Paused
                    } else {
                        BotExpressionState::Idle
                    }
                });
                let active_workers = status.map(|s| s.active_workers.len()).unwrap_or(0);
                let needs_you_count = status.map(|s| s.needs_you.len()).unwrap_or_else(|| {
                    self.bot_shell
                        .needs_you
                        .iter()
                        .filter(|entry| entry.bot_id == bot.id)
                        .count()
                });
                let unread_count = status.map(|s| s.unread_count).unwrap_or_else(|| {
                    self.bot_shell
                        .unread_bot_counts
                        .get(&bot.id)
                        .copied()
                        .unwrap_or(0)
                });
                crate::tray_panel::TrayBotSummary {
                    bot_id: bot.id.clone(),
                    name: bot.name.clone(),
                    avatar: bot.avatar.clone(),
                    expression,
                    paused: bot.paused,
                    active_workers,
                    needs_you_count,
                    unread_count,
                }
            })
            .collect();
        bots.sort_by(|a, b| {
            let rank = |bot: &crate::tray_panel::TrayBotSummary| -> u8 {
                if bot.needs_you_count > 0 || bot.expression == BotExpressionState::NeedsYou {
                    0
                } else if !bot.paused && bot.expression == BotExpressionState::Working {
                    1
                } else if bot.unread_count > 0 {
                    2
                } else if !bot.paused {
                    3
                } else {
                    4
                }
            };
            rank(a).cmp(&rank(b)).then_with(|| a.name.cmp(&b.name))
        });

        let active_rt_id = self.runtime_registry.active_runtime_id();
        let mut runtimes = Vec::with_capacity(1 + self.runtime_registry.runtimes.len());
        runtimes.push(crate::tray_panel::TrayRuntimeEntry {
            id: LOCAL_RUNTIME_ID.to_string(),
            name: self
                .local_runtime_name
                .clone()
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| locale::text("Local", "本机", "本機").to_string()),
            route_label: locale::text("Local", "本地", "本機").to_string(),
            state: if self.backend_binding_for_runtime(LOCAL_RUNTIME_ID).is_some()
                || (active_rt_id == LOCAL_RUNTIME_ID && self.backend.is_some())
            {
                crate::tray_panel::TrayRuntimeHealthState::Online
            } else {
                crate::tray_panel::TrayRuntimeHealthState::Offline
            },
            is_active: active_rt_id == LOCAL_RUNTIME_ID,
        });
        for rt in &self.runtime_registry.runtimes {
            let (state, route_label) = match self.runtime_pool.state(&rt.id) {
                Some(crate::runtime_pool::RuntimeConnectionState::Online { route }) => (
                    crate::tray_panel::TrayRuntimeHealthState::Online,
                    match route {
                        crate::runtime_pool::RuntimeRouteBadge::Ssh => "SSH",
                        crate::runtime_pool::RuntimeRouteBadge::Wsl => "WSL",
                        crate::runtime_pool::RuntimeRouteBadge::LocalNetwork => "LAN",
                        crate::runtime_pool::RuntimeRouteBadge::Relay => "Relay",
                    }
                    .to_string(),
                ),
                Some(
                    crate::runtime_pool::RuntimeConnectionState::Connecting { .. }
                    | crate::runtime_pool::RuntimeConnectionState::Reconnecting { .. },
                ) => (
                    crate::tray_panel::TrayRuntimeHealthState::Connecting,
                    locale::text("Connecting", "连接中", "連線中").to_string(),
                ),
                Some(crate::runtime_pool::RuntimeConnectionState::NeedsAttention { .. }) => (
                    crate::tray_panel::TrayRuntimeHealthState::Attention,
                    locale::text("Attention", "需处理", "需處理").to_string(),
                ),
                Some(crate::runtime_pool::RuntimeConnectionState::Paused) => (
                    crate::tray_panel::TrayRuntimeHealthState::Paused,
                    locale::text("Paused", "已暂停", "已暫停").to_string(),
                ),
                Some(crate::runtime_pool::RuntimeConnectionState::Offline { .. }) | None => {
                    let is_active_connected = self
                        .remote_client
                        .as_ref()
                        .is_some_and(|c| c.runtime_id == rt.id);
                    if is_active_connected {
                        (
                            crate::tray_panel::TrayRuntimeHealthState::Online,
                            if rt.credential.is_relay_only() {
                                "Relay"
                            } else {
                                "Remote"
                            }
                            .to_string(),
                        )
                    } else {
                        (
                            crate::tray_panel::TrayRuntimeHealthState::Offline,
                            locale::text("Offline", "离线", "離線").to_string(),
                        )
                    }
                }
            };
            runtimes.push(crate::tray_panel::TrayRuntimeEntry {
                id: rt.id.clone(),
                name: rt.display_label(),
                route_label,
                state,
                is_active: active_rt_id == rt.id,
            });
        }

        let forge_view = self.forge_hub_view.read(cx);
        let open_prs = forge_view
            .cached_prs()
            .iter()
            .filter(|pr| {
                matches!(
                    pr.state,
                    ChangeRequestState::Open | ChangeRequestState::Draft
                )
            })
            .count();
        let mut ci_running = 0usize;
        let mut ci_failing = 0usize;
        let mut ci_passing = 0usize;
        for run in forge_view.cached_ci_runs() {
            match run.status {
                CheckRollupState::Pending => ci_running += 1,
                CheckRollupState::Failing => ci_failing += 1,
                CheckRollupState::Passing => ci_passing += 1,
                CheckRollupState::None | CheckRollupState::Cancelled => {}
            }
        }
        let repo_hub = crate::tray_panel::TrayRepoHubSummary {
            repo_name: forge_view.cached_repo_name(),
            open_prs,
            ci_running,
            ci_failing,
            ci_passing,
            git_pending_commits: self.git_pending_commit_count,
        };

        let workflows_enabled = self.ui_state.developer.workflows_beta;
        let workflows = if workflows_enabled {
            self.workflow_flowchart_view.read(cx).live_summary()
        } else {
            crate::workflow_flowchart::WorkflowLiveSummary::default()
        };
        let widgets = self.ui_state.desktop_behavior.tray_widgets.clone();

        crate::tray_panel::TrayPanelSnapshot {
            active_sessions,
            running_session_count,
            pending_approvals,
            today_tokens,
            total_requests,
            usage_buckets,
            quotas,
            workflows_enabled,
            workflows,
            bots,
            runtimes,
            repo_hub,
            widgets,
        }
    }

    pub(crate) fn plugin_backend(&self) -> Option<Arc<BackendFacade>> {
        self.backend.clone().map(Arc::new)
    }

    /// Submits a rate-limited, attributed message from an enabled plugin into
    /// the active (or targeted) Agent/Bot session via `vibex.agent.sendMessage`.
    pub(crate) fn submit_plugin_agent_message(
        &mut self,
        plugin_name: &str,
        text: String,
        target_session_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let session_id = target_session_id
            .as_deref()
            .and_then(|id| self.registered_session(id).map(|s| s.id.clone()))
            .or_else(|| self.view_session_id.clone());
        let Some(session_id) = session_id else {
            window.push_notification(
                (
                    NotificationType::Warning,
                    locale::text(
                        "Open an Agent session before sending a message from a plugin",
                        "请先打开一个 Agent 会话，再由插件发送消息",
                        "請先開啟一個 Agent 會話，再由外掛傳送訊息",
                    )
                    .to_string(),
                ),
                cx,
            );
            return;
        };
        let Some(selection) = self.view_runtime_selection() else {
            window.push_notification(
                (
                    NotificationType::Warning,
                    locale::text(
                        "Agent runtime selection is not ready yet",
                        "Agent 运行时配置尚未就绪",
                        "Agent 執行環境設定尚未就緒",
                    )
                    .to_string(),
                ),
                cx,
            );
            return;
        };
        let attributed_text = format!("[Plugin: {plugin_name}]\n\n{}", text.trim());
        self.composer_queue_serial = self.composer_queue_serial.saturating_add(1).max(1);
        let message = ComposerQueueMessage {
            id: self.composer_queue_serial,
            session_id,
            desired_runtime: selection,
            text: attributed_text,
            attachments: Vec::new(),
            command_invocation: None,
            scheduled_at_ms: None,
            mentions: Vec::new(),
            dispatch_key: mint_composer_queue_dispatch_key(),
        };
        self.dispatch_composer_message(
            message,
            ComposerQueueDispatchBehavior::ExplicitSend,
            window,
            cx,
        );
        self.composer_queue_changed();
    }

    pub(crate) fn plugin_tokio_handle(&self, cx: &App) -> Option<tokio::runtime::Handle> {
        gpui_tokio::Tokio::initialized(cx)
            .then(|| gpui_tokio::Tokio::handle(cx))
            .or_else(|| tokio::runtime::Handle::try_current().ok())
    }

    pub(crate) fn plugin_runtime(&self) -> Option<&Arc<DesktopRuntime>> {
        if self.remote_client.is_some() || self.local_attached.is_some() {
            return None;
        }
        self.runtime.as_ref()
    }

    pub(crate) fn plugin_authority_generation(&self) -> u64 {
        self.authority_generation
    }

    pub(crate) fn plugin_local_home_dir(&self) -> Option<PathBuf> {
        self.config.as_ref().map(|config| config.home_dir.clone())
    }

    pub(crate) fn sync_remote_plugin_themes_for_authoring(&mut self, cx: &mut Context<Self>) {
        self.sync_remote_plugin_themes(cx);
    }

    /// Persists and applies an AI-authored theme plugin's Light/Dark palette
    /// pair into `ui_state.appearance.theme_selection` without tripping the
    /// user-override guard.
    pub(crate) fn commit_authored_plugin_theme_pair(
        &mut self,
        light_id: Option<&str>,
        dark_id: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        if light_id.is_none() && dark_id.is_none() {
            return;
        }
        let selection = &mut self.ui_state.appearance.theme_selection;
        if let Some(light) = light_id {
            selection.select_light(light);
        }
        if let Some(dark) = dark_id {
            selection.select_dark(dark);
        }
        let backdrop = self.backdrop();
        theme::apply_appearance(&self.ui_state.appearance, backdrop, None, cx);
        self.sync_workbench_window_backdrop_from_handle(cx);
        self.queue_ui_state();
        self.settings_view.update(cx, |settings, cx| {
            settings.reload_theme_palette_cards(cx);
            settings.notify_settings_changed(cx);
        });
        if self.management_matches_active_authority() {
            self.management_view.update(cx, |management, cx| {
                management.refresh_plugins_from_runtime_event(true, cx);
            });
        }
        cx.notify();
    }

    pub(crate) fn plugin_reduced_motion(&self) -> bool {
        self.ui_state.appearance.reduced_motion
    }

    pub(crate) fn plugin_right_rail_open(&self) -> bool {
        self.right_rail_panel_open()
    }

    pub(crate) fn plugin_settings_open(&self) -> bool {
        self.settings_open
    }

    pub(crate) fn sync_code_workbench_plugin_extensions(&mut self, cx: &mut Context<Self>) {
        let snapshot = self.plugin_slots.workbench_extensions_snapshot();
        self.code_workbench.update(cx, |workbench, cx| {
            workbench.set_plugin_extensions(snapshot, cx);
        });
    }

    /// Synchronizes live workspace, session, and theme snapshots into
    /// `PluginSlotManager` so `@vibex/api` HostChannel RPCs and change events
    /// always reflect the active workbench context.
    pub(crate) fn sync_plugin_shared_runtime_state(&self, cx: &App) {
        let bot_active_session = if self.bot_shell.bot_mode
            && let Some(bot_wiring::BotSpaceTarget::Bot(bot_id)) =
                self.bot_shell.space_target.as_ref()
            && let Some(active_sid) = self.bot_shell.active_session_id_for_bot(bot_id)
        {
            Some((
                active_sid.clone(),
                self.registered_session(active_sid.as_str()),
            ))
        } else {
            None
        };

        let on_new_session_home = !self.bot_shell.bot_mode && self.new_session_open;

        let active_session = if let Some((active_sid, reg)) = &bot_active_session {
            Some(crate::plugin_host::PluginSessionSnapshot {
                session_id: active_sid.as_str().to_owned(),
                mode: "bot".to_owned(),
                title: reg.map(|s| s.title.clone()).unwrap_or_default(),
                workspace_id: reg.map(|s| s.workspace_id.as_str().to_owned()),
            })
        } else if on_new_session_home {
            None
        } else {
            self.selected_session()
                .map(|s| crate::plugin_host::PluginSessionSnapshot {
                    session_id: s.id.as_str().to_owned(),
                    mode: "agent".to_owned(),
                    title: s.title.clone(),
                    workspace_id: Some(s.workspace_id.as_str().to_owned()),
                })
        };

        let workspace_source_session = bot_active_session
            .as_ref()
            .and_then(|(_, reg)| *reg)
            .or_else(|| {
                (!on_new_session_home)
                    .then(|| self.selected_session())
                    .flatten()
            });

        let active_workspace = if on_new_session_home {
            self.new_session_target_workspace().map(|ws| {
                let project_name = self
                    .workspaces
                    .iter()
                    .find(|(_, candidate)| candidate.id == ws.id)
                    .map(|(proj, _)| proj.name.clone())
                    .unwrap_or_else(|| {
                        std::path::Path::new(&ws.root_path)
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or_default()
                            .to_owned()
                    });
                crate::plugin_host::PluginWorkspaceSnapshot {
                    workspace_id: ws.id,
                    project_name,
                    root_path: std::path::PathBuf::from(ws.root_path),
                }
            })
        } else {
            workspace_source_session
                .map(|session| {
                    let project_name = self
                        .workspaces
                        .iter()
                        .find(|(_, ws)| ws.id == session.workspace_id)
                        .map(|(proj, _)| proj.name.clone())
                        .unwrap_or_else(|| {
                            std::path::Path::new(&session.workspace_root)
                                .file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or_default()
                                .to_owned()
                        });
                    crate::plugin_host::PluginWorkspaceSnapshot {
                        workspace_id: session.workspace_id.clone(),
                        project_name,
                        root_path: std::path::PathBuf::from(&session.workspace_root),
                    }
                })
                .or_else(|| {
                    let selected_id = self.ui_state.workbench.selected_workspace_id.as_deref()?;
                    self.workspaces
                        .iter()
                        .find(|(_, ws)| ws.id.as_str() == selected_id)
                        .map(|(proj, ws)| crate::plugin_host::PluginWorkspaceSnapshot {
                            workspace_id: ws.id.clone(),
                            project_name: proj.name.clone(),
                            root_path: std::path::PathBuf::from(&ws.root_path),
                        })
                })
        };

        let is_dark = cx.theme().is_dark();
        let mode = if is_dark {
            GpuiThemeMode::Dark
        } else {
            GpuiThemeMode::Light
        };
        let active_theme = theme::active_theme(mode);
        let theme_snapshot = crate::plugin_host::PluginThemeSnapshot {
            theme_id: active_theme.id.to_string(),
            mode: if is_dark { "dark" } else { "light" }.to_owned(),
            is_dark,
            catalog_generation: vibex_ui::catalog_generation(),
            reduced_motion: self.ui_state.appearance.reduced_motion,
        };

        self.plugin_slots.set_active_workspace(active_workspace, cx);
        self.plugin_slots.set_active_session(active_session, cx);
        self.plugin_slots
            .set_current_theme(Some(theme_snapshot), cx);

        // Keep actively selected Light/Dark theme plugins out of the 30-day
        // idle cleanup bucket (throttled to at most one write per 30m).
        for slot_mode in GpuiThemeMode::ALL {
            let slot_theme = theme::active_theme(slot_mode);
            if let Some(vibex_ui::ThemeOrigin::Plugin { plugin_id, .. }) =
                vibex_ui::theme_origin(&slot_theme.id)
                && let Ok(parsed_id) = vibex_core::PluginId::parse(&plugin_id)
            {
                self.touch_plugin_last_used_async(parsed_id, cx);
            }
        }
    }

    pub(crate) fn open_right_rail_for_plugin(&mut self, cx: &mut Context<Self>) {
        self.child_agent_panel_active = false;
        self.computer_panel_active = false;
        self.drop_embedded_phone_panel(true);
        self.set_right_rail_panel_visible(true, cx);
    }

    pub(crate) fn set_right_rail_panel_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        let changed = self.set_right_rail_visible_flag(visible);
        if visible {
            if !self.right_rail_docks_when_open(cx) {
                self.right_rail_overlay_open = true;
                self.preview_overlay_open = false;
            } else {
                self.right_rail_overlay_open = false;
            }
        } else {
            self.right_rail_overlay_open = false;
        }
        if changed {
            self.queue_ui_state();
        }
        cx.notify();
    }

    pub(crate) fn leave_management_for_plugin_slot(&mut self, cx: &mut Context<Self>) {
        if self.ui_state.workbench.active_tab == "management" {
            self.ui_state.workbench.active_tab = "agent".to_owned();
            self.queue_ui_state();
            cx.notify();
        }
    }

    pub(crate) fn open_plugin_diagnostics_in_management(
        &mut self,
        plugin_id: &vibex_core::PluginId,
        cx: &mut Context<Self>,
    ) {
        self.open_management(cx);
        let pid = plugin_id.clone();
        self.management_view.update(cx, |mgmt, cx| {
            mgmt.open_plugin_diagnostics(&pid, cx);
        });
    }

    pub(crate) fn open_settings_from_tray(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_settings(window, cx);
    }

    /// Opens the computer-use panel, reusing or replacing the open one.
    ///
    /// Its own window rather than a tab on purpose: the panel is what a reader
    /// keeps an eye on *while* working somewhere else, and the emergency stop
    /// has to be reachable without hunting for a tab. A panel that is already
    /// open is raised instead of duplicated, and a shell change replaces the
    /// window rather than leaving two panels showing the same session.
    pub(crate) fn open_computer_panel(&mut self, cx: &mut Context<Self>) {
        self.open_computer_panel_in(self.computer_panel_mode(), false, None, cx);
    }

    /// Opens the panel because an Agent started driving the desktop.
    ///
    /// Two differences from the reader's own "Open panel" action, both of them
    /// the point of the feature:
    ///
    /// * the panel is opened in the **floating** shell whatever the saved shell
    ///   is, because the Agent is working in the applications behind it and a
    ///   full window would hide the thing the reader came to watch;
    /// * it asks not to take the keyboard. The window is created without
    ///   focus, so an Agent that starts acting while the reader is typing does
    ///   not move their cursor or steal their keystrokes where the platform
    ///   honors the request (macOS and Windows do; the Linux backends open the
    ///   window and let the compositor decide). Clicking it focuses it, and the
    ///   shell toggle still switches to the full window.
    ///
    /// Opening is skipped when the reader has turned the automatic panel off,
    /// and when a panel is already on screen — the reader's own panel is never
    /// replaced under them. The bridge only attached here, so a shell driving a
    /// paired remote runtime never opens a panel for the machine underneath.
    /// Returns `true` when an automatic computer-use panel open belongs to the
    /// active Bot SayGo session driving the host's real screen and the user has
    /// not opted into auto-opening the monitor panel during SayGo.
    pub(crate) fn should_suppress_computer_panel_for_saygo(
        &self,
        computer_session_id: Option<&vibex_core::ComputerSessionId>,
        agent_session_id: &VibexSessionId,
    ) -> bool {
        should_suppress_auto_computer_panel_for_saygo(
            self.ui_state.computer.auto_open_panel_in_saygo,
            self.ui_state.computer.virtual_desktop,
            self.bot_shell.active_live_copilot.as_ref(),
            computer_session_id,
            agent_session_id,
        )
    }

    pub(crate) fn open_computer_panel_for_agent(
        &mut self,
        computer_session_id: Option<vibex_core::ComputerSessionId>,
        agent_session_id: VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        self.record_computer_session(&agent_session_id);
        if !self.ui_state.computer.auto_open_panel {
            return;
        }
        if self.should_suppress_computer_panel_for_saygo(
            computer_session_id.as_ref(),
            &agent_session_id,
        ) {
            return;
        }
        if self.computer_panel_window.is_some() || self.computer_panel_embedded.is_some() {
            return;
        }
        // The announcement carries the Agent, so the panel can show that
        // Agent's ledger and target from its first frame.
        self.open_computer_panel_in(
            ComputerPanelMode::Floating,
            false,
            Some(agent_session_id),
            cx,
        );
    }

    pub(in crate::app) fn record_computer_session(&mut self, agent_session_id: &VibexSessionId) {
        let id = agent_session_id.as_str().to_string();
        if !self
            .ui_state
            .computer_panel_session_ids
            .iter()
            .any(|existing| existing == &id)
        {
            self.ui_state.computer_panel_session_ids.push(id);
            if self.ui_state.computer_panel_session_ids.len() > 200 {
                let excess = self.ui_state.computer_panel_session_ids.len() - 200;
                self.ui_state.computer_panel_session_ids.drain(0..excess);
            }
            self.queue_ui_state();
        }
    }

    pub(in crate::app) fn selected_session_has_computer(&self) -> bool {
        let Some(selected) = self.selected_session_id.as_ref() else {
            return false;
        };
        let sid = selected.as_str();
        self.ui_state
            .computer_panel_session_ids
            .iter()
            .any(|id| id == sid)
    }

    pub(in crate::app) fn computer_backend_for_panel(
        &self,
        cx: &App,
    ) -> Option<(
        Arc<dyn vibex_backend::ComputerBackend>,
        tokio::runtime::Handle,
    )> {
        let facade = self.backend.as_ref()?;
        if !facade
            .capabilities()
            .computer
            .supports(vibex_backend::BackendOperation::ComputerStream)
        {
            return None;
        }
        let tokio = self
            .computer_tokio
            .clone()
            .unwrap_or_else(|| gpui_tokio::Tokio::handle(cx));
        Some((facade.computer().clone(), tokio))
    }

    pub(in crate::app) fn dock_computer_panel(
        &mut self,
        agent_session_id: Option<VibexSessionId>,
        cx: &mut Context<Self>,
    ) {
        let Some((computer, tokio)) = self.computer_backend_for_panel(cx) else {
            return;
        };
        let target_session = agent_session_id.or_else(|| self.selected_session_id.clone());
        if let Some(ref sid) = target_session {
            self.record_computer_session(sid);
        }
        self.computer_panel_open_task = None;
        if let Some(handle) = self.computer_panel_window.take() {
            defer_window_removal(handle, cx);
        }
        self.computer_panel_open_mode = None;

        let reuse = self
            .computer_panel_embedded
            .as_ref()
            .is_some_and(|surface| {
                let existing = surface.read(cx).agent_session_id();
                existing == target_session.as_ref()
            });
        if !reuse {
            let backend = self.backend.clone();
            let surface = cx.new(|cx| {
                let mut s = crate::computer_surface::ComputerSurface::new_in(
                    computer,
                    tokio,
                    ComputerPanelMode::Window,
                    target_session.clone(),
                    backend,
                    cx,
                );
                s.set_docked(true, cx);
                s
            });
            cx.subscribe(
                &surface,
                |workbench, _, event: &crate::computer_surface::ComputerSurfaceEvent, cx| {
                    match event {
                        crate::computer_surface::ComputerSurfaceEvent::DockRequested(false) => {
                            workbench.detach_computer_panel(cx);
                        }
                        crate::computer_surface::ComputerSurfaceEvent::DockRequested(true) => {}
                        crate::computer_surface::ComputerSurfaceEvent::ModeRequested(mode) => {
                            workbench.detach_computer_panel_to(*mode, cx);
                        }
                        crate::computer_surface::ComputerSurfaceEvent::Closed => {
                            workbench.computer_panel_embedded = None;
                            if workbench.computer_panel_active {
                                workbench.computer_panel_active = false;
                                workbench.close_right_rail(cx);
                            } else {
                                cx.notify();
                            }
                        }
                    }
                },
            )
            .detach();
            self.computer_panel_embedded = Some(surface);
        }

        if self.is_unified_right_panel_style() {
            self.computer_panel_active = true;
            self.open_unified_right_rail_tool_tab("computer".to_string(), None, None, cx);
            return;
        }
        self.child_agent_panel_active = false;
        self.plugin_slots.deactivate_right_rail(cx);
        self.drop_embedded_phone_panel(true);
        self.computer_panel_active = true;
        let visibility_changed = !self.ui_state.workbench.right_rail_visible;
        self.ui_state.workbench.right_rail_visible = true;
        if !self.right_rail_docks_when_open(cx) {
            self.right_rail_overlay_open = true;
            self.preview_overlay_open = false;
        } else {
            self.right_rail_overlay_open = false;
        }
        if visibility_changed {
            self.queue_ui_state();
        }
        cx.notify();
    }

    pub(in crate::app) fn detach_computer_panel(&mut self, cx: &mut Context<Self>) {
        self.detach_computer_panel_to(ComputerPanelMode::Floating, cx);
    }

    pub(in crate::app) fn detach_computer_panel_to(
        &mut self,
        mode: ComputerPanelMode,
        cx: &mut Context<Self>,
    ) {
        let agent_session_id = self
            .computer_panel_embedded
            .take()
            .and_then(|surface| surface.read(cx).agent_session_id().cloned());
        if self.computer_panel_active {
            self.computer_panel_active = false;
            self.close_right_rail(cx);
        }
        self.open_computer_panel_in(mode, true, agent_session_id, cx);
    }

    pub(in crate::app) fn toggle_computer_rail_panel(&mut self, cx: &mut Context<Self>) {
        if self.right_rail_panel_open() && self.computer_panel_active {
            self.close_right_rail(cx);
        } else {
            let target = self.selected_session_id.clone();
            self.dock_computer_panel(target, cx);
        }
    }

    /// The shell the panel should open in.
    pub(in crate::app) fn computer_panel_mode(&self) -> ComputerPanelMode {
        self.ui_state.computer.panel_mode
    }

    /// Switches the open panel's shell and remembers it as the reader's choice.
    ///
    /// The two are separate decisions: the saved choice is where the reader
    /// wants *their* panel, while an automatic panel always opens floating.
    /// The panel is reopened when its actual shell differs from the requested
    /// one, so the toggle keeps working even while the two disagree. The panel
    /// itself calls this, which is why a shell request is also a preference:
    /// dragging the floating strip into a full window is the reader saying
    /// where the panel belongs.
    pub(in crate::app) fn set_computer_panel_mode(
        &mut self,
        mode: ComputerPanelMode,
        cx: &mut Context<Self>,
    ) {
        let preference_changed = self.ui_state.computer.panel_mode != mode;
        if preference_changed {
            self.ui_state.computer.panel_mode = mode;
            self.queue_ui_state();
        }
        if self.computer_panel_window.is_some() && self.computer_panel_open_mode != Some(mode) {
            self.open_computer_panel_in(mode, true, None, cx);
        }
        if preference_changed {
            cx.notify();
        }
    }

    /// Opens the panel, optionally replacing a window that is already open.
    pub(in crate::app) fn open_computer_panel_in(
        &mut self,
        mode: ComputerPanelMode,
        replace_open: bool,
        agent_session_id: Option<VibexSessionId>,
        cx: &mut Context<Self>,
    ) {
        let Some((computer, tokio)) = self.computer_backend_for_panel(cx) else {
            if self.remote_client.is_some()
                && let Some(handle) = self.window_handle
            {
                let message = locale::text(
                    "Computer use streaming is not advertised by this remote runtime.",
                    "当前远程运行时未开启电脑操作实时画面能力。",
                    "目前遠端執行階段未開啟電腦操作即時畫面能力。",
                )
                .to_string();
                let _ = handle.update(cx, |_, window, cx| {
                    hint_layer::push(
                        window,
                        hint_notification(NotificationType::Info, message.clone()),
                        cx,
                    );
                });
            }
            return;
        };
        let existing = self.computer_panel_window.take();
        if let Some(handle) = existing {
            if !replace_open {
                // Already open: raise it rather than stacking a second panel.
                // An automatic raise leaves the keyboard where it was, so an
                // Agent beginning work never interrupts typing.
                self.computer_panel_window = Some(handle);
                if agent_session_id.is_some() {
                    let _ = handle.update(cx, |_, window, _| window.refresh());
                } else {
                    defer_window_activation(handle, cx, true, |window, _| window.refresh());
                }
                return;
            }
            // A shell change is a replacement, so the old window is dropped
            // before the new one opens.
            defer_window_removal(handle, cx);
        } else if !replace_open && self.computer_panel_open_task.is_some() {
            return;
        }
        self.computer_panel_open_task = None;
        // The floating shell is a minimalist, frameless Picture-in-Picture
        // window showing only the live desktop; the window shell is a full
        // interactive virtual-desktop window.
        let full_title = if self.ui_state.computer.virtual_desktop {
            locale::text("Vibex Virtual Desktop", "Vibex 虚拟桌面", "Vibex 虛擬桌面")
        } else {
            locale::text("Computer use", "电脑操作", "電腦操作")
        };
        let options = if mode.is_floating() {
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(420.0), px(262.0)),
                    cx,
                ))),
                kind: WindowKind::Floating,
                titlebar: None,
                window_decorations: Some(WindowDecorations::Client),
                #[cfg(target_os = "linux")]
                window_background: gpui::WindowBackgroundAppearance::Transparent,
                window_min_size: Some(size(px(240.0), px(150.0))),
                app_id: release_application_id().ok().map(str::to_string),
                icon: window_icon().ok(),
                ..Default::default()
            }
        } else {
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(960.0), px(640.0)),
                    cx,
                ))),
                titlebar: Some(crate::titled_titlebar(full_title)),
                window_min_size: Some(size(px(560.0), px(400.0))),
                app_id: release_application_id().ok().map(str::to_string),
                icon: window_icon().ok(),
                ..Default::default()
            }
        };
        // An automatic open must not take the keyboard: the reader may be
        // typing into the Agent's session when the Agent starts acting.
        let options = if agent_session_id.is_some() {
            WindowOptions {
                focus: false,
                ..options
            }
        } else {
            options
        };
        let appearance = self.ui_state.appearance.clone();
        let backdrop = self.backdrop();
        let backend = self.backend.clone();
        let workbench = cx.weak_entity();
        let dock_session_id = agent_session_id
            .clone()
            .or_else(|| self.selected_session_id.clone());
        if let Some(ref sid) = dock_session_id {
            self.record_computer_session(sid);
        }
        let open_window = cx.open_window(options, move |window, cx| {
            // A second window has to carry the same appearance the workbench
            // last applied, or it would repaint every other window's palette.
            theme::apply_appearance(&appearance, backdrop, Some(window), cx);
            let surface = cx.new(|cx| {
                crate::computer_surface::ComputerSurface::new_in(
                    computer,
                    tokio,
                    mode,
                    // A panel the reader opened watches its own session; one
                    // raised for an Agent attaches to that Agent's session.
                    agent_session_id.clone(),
                    backend.clone(),
                    cx,
                )
            });
            // The shell toggle and frameless close button live in the panel,
            // while the workbench owns the window handle.
            let surface_for_events = surface.clone();
            cx.subscribe(
                &surface_for_events,
                move |_, event: &crate::computer_surface::ComputerSurfaceEvent, cx| {
                    let workbench = workbench.clone();
                    match event {
                        crate::computer_surface::ComputerSurfaceEvent::ModeRequested(mode) => {
                            let mode = *mode;
                            let _ = workbench.update(cx, |workbench, cx| {
                                workbench.set_computer_panel_mode(mode, cx)
                            });
                        }
                        crate::computer_surface::ComputerSurfaceEvent::DockRequested(true) => {
                            let dock_session_id = dock_session_id.clone();
                            let _ = workbench.update(cx, |workbench, cx| {
                                workbench.dock_computer_panel(dock_session_id, cx);
                            });
                        }
                        crate::computer_surface::ComputerSurfaceEvent::DockRequested(false) => {}
                        crate::computer_surface::ComputerSurfaceEvent::Closed => {
                            let _ = workbench.update(cx, |workbench, cx| {
                                workbench.computer_panel_open_task = None;
                                if let Some(handle) = workbench.computer_panel_window.take() {
                                    defer_window_removal(handle, cx);
                                }
                                workbench.computer_panel_open_mode = None;
                                cx.notify();
                            });
                        }
                    }
                },
            )
            .detach();
            cx.new(|cx| gpui_component::Root::new(surface, window, cx))
        });
        self.computer_panel_open_task = Some(cx.spawn(async move |this, cx| {
            let opened = open_window.await;
            let _ = this.update(cx, |this, cx| {
                this.computer_panel_open_task = None;
                match opened {
                    Ok(handle) => {
                        this.computer_panel_window = Some(handle.into());
                        this.computer_panel_open_mode = Some(mode);
                        cx.notify();
                    }
                    Err(error) => {
                        // The old window is gone and no new one replaced it, so the
                        // recorded shell must not claim a panel is on screen.
                        this.computer_panel_open_mode = None;
                        let message = format!("failed to open the computer-use panel: {error}");
                        eprintln!("{message}");
                        if let Some(handle) = this.window_handle {
                            let _ = handle.update(cx, |_, window, cx| {
                                hint_layer::push(
                                    window,
                                    hint_notification(NotificationType::Error, message.clone()),
                                    cx,
                                );
                            });
                        }
                        cx.notify();
                    }
                }
            });
        }));
    }

    /// A panel window this workbench owns was closed by its titlebar button.
    pub(in crate::app) fn handle_computer_panel_closed(
        &mut self,
        window_id: WindowId,
        cx: &mut Context<Self>,
    ) {
        if self.computer_panel_window.map(|handle| handle.window_id()) == Some(window_id) {
            self.computer_panel_window = None;
            self.computer_panel_open_mode = None;
            cx.notify();
        }
        if self.bot_live_pill_window.map(|handle| handle.window_id()) == Some(window_id) {
            self.bot_live_pill_window = None;
            self.bot_shell.returning_live_bot_id = None;
            cx.notify();
        }
        if self
            .bot_live_overlay_window
            .map(|handle| handle.window_id())
            == Some(window_id)
        {
            self.bot_live_overlay_window = None;
            cx.notify();
        }
        if self.phone_panel.window.map(|handle| handle.window_id()) == Some(window_id) {
            // Closing the panel is what stops the stream: the device must not
            // keep encoding frames for a picture nobody is looking at.
            self.phone_panel.window = None;
            self.phone_panel.open_mode = None;
            if let Some(device_id) = self.phone_panel.device_id.take()
                && let Some(runtime) = self.local_authority()
            {
                let phone = runtime.phone();
                if let Some(tokio) = self.computer_tokio.clone() {
                    tokio.spawn(async move {
                        let _ = phone.stream_stop(&device_id).await;
                    });
                }
            }
            cx.notify();
        }
    }

    /// Opens the live phone preview panel for one device in minimalist PiP mode.
    ///
    /// A panel is the only thing that asks the phone to stream, so this is also
    /// where the stream begins. Re-opening an existing panel for the same device
    /// raises it instead of starting a second stream.
    pub(crate) fn open_phone_panel(&mut self, device_id: String, cx: &mut Context<Self>) {
        self.open_phone_panel_in(device_id, ComputerPanelMode::Floating, false, cx);
    }

    pub(in crate::app) fn record_phone_session_device(&mut self, device_id: &str) {
        let Some(selected) = self.selected_session_id.as_ref() else {
            return;
        };
        let sid = selected.as_str().to_string();
        let trimmed = device_id.trim();
        if trimmed.is_empty() {
            return;
        }
        let changed = self
            .ui_state
            .phone_panel_session_devices
            .get(&sid)
            .map(String::as_str)
            != Some(trimmed);
        if changed {
            self.ui_state
                .phone_panel_session_devices
                .insert(sid, trimmed.to_string());
            while self.ui_state.phone_panel_session_devices.len() > 200 {
                if let Some(first_key) = self
                    .ui_state
                    .phone_panel_session_devices
                    .keys()
                    .next()
                    .cloned()
                {
                    self.ui_state.phone_panel_session_devices.remove(&first_key);
                } else {
                    break;
                }
            }
            self.queue_ui_state();
        }
    }

    pub(in crate::app) fn selected_session_phone_device_id(&self) -> Option<String> {
        let selected = self.selected_session_id.as_ref()?;
        self.ui_state
            .phone_panel_session_devices
            .get(selected.as_str())
            .cloned()
    }

    pub(in crate::app) fn stop_phone_stream_background(&self, device_id: String) {
        if let Some(backend) = self.backend.clone()
            && backend
                .capabilities()
                .phone
                .supports(vibex_backend::BackendOperation::PhoneControl)
            && let Some(tokio) = self.computer_tokio.clone()
        {
            let phone = backend.phone().clone();
            tokio.spawn(async move {
                let _ = phone
                    .phone_stream_stop(vibex_backend::MutationRequest::new(device_id))
                    .await;
            });
        }
    }

    pub(in crate::app) fn drop_embedded_phone_panel(&mut self, stop_stream: bool) {
        self.phone_panel.active = false;
        self.phone_panel.embedded = None;
        if let Some(device_id) = self.phone_panel.embedded_device_id.take()
            && stop_stream
        {
            self.stop_phone_stream_background(device_id);
        }
    }

    pub(in crate::app) fn dock_phone_panel(&mut self, device_id: String, cx: &mut Context<Self>) {
        if !self.ui_state.phone.live_preview_enabled {
            if let Some(handle) = self.window_handle {
                let message = locale::text(
                    "Live phone preview is off. Turn it on in Settings › Phone control.",
                    "手机实时画面已关闭。可在 设置 › 手机控制 中开启。",
                    "手機即時畫面已關閉。可在 設定 › 手機控制 中開啟。",
                );
                let _ = handle.update(cx, |_, window, cx| {
                    hint_layer::push(
                        window,
                        hint_notification(NotificationType::Info, message),
                        cx,
                    );
                });
            }
            return;
        }
        let Some(backend) = self.backend.clone().filter(|facade| {
            facade
                .capabilities()
                .phone
                .supports(vibex_backend::BackendOperation::PhoneStream)
        }) else {
            return;
        };
        let tokio = self
            .computer_tokio
            .clone()
            .unwrap_or_else(|| gpui_tokio::Tokio::handle(cx));
        self.record_phone_session_device(&device_id);

        // Drop any standalone floating/full phone window. Clear
        // `phone_panel_device_id` before removing the window when keeping the
        // same device so `on_window_closed` does not stop the stream we hand
        // over to the embedded surface.
        self.phone_panel.open_task = None;
        let previous_window = self.phone_panel.window.take();
        let previous_device = self.phone_panel.device_id.take();
        self.phone_panel.open_mode = None;
        if let Some(prev_id) = previous_device
            && prev_id != device_id
        {
            self.stop_phone_stream_background(prev_id);
        }
        if let Some(prev_handle) = previous_window {
            defer_window_removal(prev_handle, cx);
        }

        let reuse = self
            .phone_panel
            .embedded
            .as_ref()
            .is_some_and(|surface| surface.read(cx).device_id() == device_id);
        if !reuse {
            let stop_old = self
                .phone_panel
                .embedded_device_id
                .as_deref()
                .is_some_and(|existing| existing != device_id);
            self.drop_embedded_phone_panel(stop_old);

            let phone = backend.phone().clone();
            let preview_max_width = self.ui_state.phone.live_preview_max_width;
            let relay_allowed = self.ui_state.phone.live_preview_route.allows_relay();
            if let Some(runtime) = self.local_authority() {
                runtime.set_relay_live_preview(relay_allowed);
            } else {
                let phone_for_pref = phone.clone();
                tokio.spawn(async move {
                    let _ = phone_for_pref
                        .set_phone_relay_live_preview(vibex_backend::MutationRequest::new(
                            relay_allowed,
                        ))
                        .await;
                });
            }

            let device_for_panel = device_id.clone();
            let surface = cx.new(|cx| {
                let mut s = crate::phone_surface::PhoneSurface::new_in(
                    phone,
                    tokio,
                    ComputerPanelMode::Window,
                    device_for_panel,
                    None,
                    preview_max_width,
                    cx,
                );
                s.set_docked(true, cx);
                s
            });
            cx.subscribe(
                &surface,
                |workbench, _, event: &crate::phone_surface::PhoneSurfaceEvent, cx| match event {
                    crate::phone_surface::PhoneSurfaceEvent::DockRequested(false) => {
                        workbench.detach_phone_panel(cx);
                    }
                    crate::phone_surface::PhoneSurfaceEvent::DockRequested(true) => {}
                    crate::phone_surface::PhoneSurfaceEvent::ModeRequested(next_mode) => {
                        workbench.detach_phone_panel_to(*next_mode, cx);
                    }
                    crate::phone_surface::PhoneSurfaceEvent::Closed => {
                        workbench.phone_panel.embedded = None;
                        workbench.phone_panel.embedded_device_id = None;
                        if workbench.phone_panel.active {
                            workbench.phone_panel.active = false;
                            workbench.close_right_rail(cx);
                        } else {
                            cx.notify();
                        }
                    }
                },
            )
            .detach();
            self.phone_panel.embedded = Some(surface);
            self.phone_panel.embedded_device_id = Some(device_id);
        }

        if self.is_unified_right_panel_style() {
            self.phone_panel.active = true;
            self.open_unified_right_rail_tool_tab("phone".to_string(), None, None, cx);
            return;
        }
        self.child_agent_panel_active = false;
        self.computer_panel_active = false;
        self.plugin_slots.deactivate_right_rail(cx);
        self.phone_panel.active = true;
        let visibility_changed = !self.ui_state.workbench.right_rail_visible;
        self.ui_state.workbench.right_rail_visible = true;
        if !self.right_rail_docks_when_open(cx) {
            self.right_rail_overlay_open = true;
            self.preview_overlay_open = false;
        } else {
            self.right_rail_overlay_open = false;
        }
        if visibility_changed {
            self.queue_ui_state();
        }
        cx.notify();
    }

    pub(in crate::app) fn detach_phone_panel(&mut self, cx: &mut Context<Self>) {
        self.detach_phone_panel_to(ComputerPanelMode::Floating, cx);
    }

    pub(in crate::app) fn detach_phone_panel_to(
        &mut self,
        mode: ComputerPanelMode,
        cx: &mut Context<Self>,
    ) {
        let device_id = self
            .phone_panel
            .embedded
            .take()
            .map(|surface| surface.read(cx).device_id().to_string())
            .or_else(|| self.phone_panel.embedded_device_id.take());
        self.phone_panel.embedded_device_id = None;
        if self.phone_panel.active {
            self.phone_panel.active = false;
            self.close_right_rail(cx);
        }
        if let Some(device_id) = device_id {
            self.open_phone_panel_in(device_id, mode, true, cx);
        }
    }

    pub(in crate::app) fn toggle_phone_rail_panel(&mut self, cx: &mut Context<Self>) {
        if self.right_rail_panel_open() && self.phone_panel.active {
            self.close_right_rail(cx);
        } else if let Some(device_id) = self.selected_session_phone_device_id() {
            self.dock_phone_panel(device_id, cx);
        }
    }

    pub(in crate::app) fn open_phone_panel_in(
        &mut self,
        device_id: String,
        mode: ComputerPanelMode,
        replace_open: bool,
        cx: &mut Context<Self>,
    ) {
        self.record_phone_session_device(&device_id);
        // The reader's own switch decides whether live frames may be spent at
        // all; a panel that opened anyway would be a stream they did not ask
        // for.
        if !self.ui_state.phone.live_preview_enabled {
            if let Some(handle) = self.window_handle {
                let message = locale::text(
                    "Live phone preview is off. Turn it on in Settings › Phone control.",
                    "手机实时画面已关闭。可在 设置 › 手机控制 中开启。",
                    "手機即時畫面已關閉。可在 設定 › 手機控制 中開啟。",
                );
                let _ = handle.update(cx, |_, window, cx| {
                    hint_layer::push(
                        window,
                        hint_notification(NotificationType::Info, message),
                        cx,
                    );
                });
            }
            return;
        }
        if self.phone_panel.embedded.is_some() {
            let stop_old = self
                .phone_panel
                .embedded_device_id
                .as_deref()
                .is_some_and(|existing| existing != device_id);
            let was_active = self.phone_panel.active;
            self.drop_embedded_phone_panel(stop_old);
            if was_active {
                self.close_right_rail(cx);
            }
        }
        if let Some(handle) = self.phone_panel.window {
            let same_device = self.phone_panel.device_id.as_deref() == Some(device_id.as_str());
            if same_device && !replace_open {
                if !cx.windows().contains(&handle) {
                    // Stale handle (window already closed): clear it and open fresh.
                    self.phone_panel.window = None;
                    self.phone_panel.device_id = None;
                    self.phone_panel.open_mode = None;
                } else {
                    let workbench = cx.weak_entity();
                    let reopen_device_id = device_id.clone();
                    cx.defer(move |cx| {
                        if handle
                            .update(cx, |_, window, _| window.activate_window())
                            .is_err()
                            && let Some(workbench) = workbench.upgrade()
                        {
                            workbench.update(cx, |workbench, cx| {
                                if workbench.phone_panel.window.is_some_and(|current| {
                                    current.window_id() == handle.window_id()
                                }) && workbench.phone_panel.device_id.as_deref()
                                    == Some(reopen_device_id.as_str())
                                {
                                    workbench.phone_panel.window = None;
                                    workbench.phone_panel.device_id = None;
                                    workbench.phone_panel.open_mode = None;
                                    workbench.open_phone_panel_in(
                                        reopen_device_id,
                                        mode,
                                        replace_open,
                                        cx,
                                    );
                                }
                            });
                        }
                    });
                    return;
                }
            } else {
                // Switching shell or switching to a different phone: drop the
                // old window first. Only stop the remote stream when changing
                // devices so toggling between PiP and full window stays fluid.
                let previous_handle = self.phone_panel.window.take();
                let previous_device = self.phone_panel.device_id.take();
                self.phone_panel.open_mode = None;
                if !same_device && let Some(prev_id) = previous_device {
                    self.stop_phone_stream_background(prev_id);
                }
                if let Some(prev_handle) = previous_handle {
                    defer_window_removal(prev_handle, cx);
                }
            }
        }
        let Some(backend) = self.backend.clone().filter(|facade| {
            facade
                .capabilities()
                .phone
                .supports(vibex_backend::BackendOperation::PhoneStream)
        }) else {
            return;
        };
        let tokio = self
            .computer_tokio
            .clone()
            .unwrap_or_else(|| gpui_tokio::Tokio::handle(cx));
        let phone = backend.phone().clone();
        let preview_max_width = self.ui_state.phone.live_preview_max_width;
        let relay_allowed = self.ui_state.phone.live_preview_route.allows_relay();
        // The Relay switch is a runtime decision, so the panel's preference is
        // pushed into the gateway before any frame can cross it.
        if let Some(runtime) = self.local_authority() {
            runtime.set_relay_live_preview(relay_allowed);
        } else {
            let phone_for_pref = phone.clone();
            tokio.spawn(async move {
                let _ = phone_for_pref
                    .set_phone_relay_live_preview(vibex_backend::MutationRequest::new(
                        relay_allowed,
                    ))
                    .await;
            });
        }
        let options = if mode.is_floating() {
            gpui::WindowOptions {
                window_bounds: Some(gpui::WindowBounds::Windowed(gpui::Bounds::centered(
                    None,
                    gpui::size(px(252.0), px(540.0)),
                    cx,
                ))),
                kind: WindowKind::Floating,
                titlebar: None,
                window_decorations: Some(WindowDecorations::Client),
                #[cfg(target_os = "linux")]
                window_background: gpui::WindowBackgroundAppearance::Transparent,
                window_min_size: Some(gpui::size(px(180.0), px(380.0))),
                app_id: release_application_id().ok().map(str::to_string),
                icon: window_icon().ok(),
                ..Default::default()
            }
        } else {
            gpui::WindowOptions {
                window_bounds: Some(gpui::WindowBounds::Windowed(gpui::Bounds::centered(
                    None,
                    gpui::size(px(400.0), px(800.0)),
                    cx,
                ))),
                titlebar: Some(crate::titled_titlebar(locale::text(
                    "Phone preview",
                    "手机实时画面",
                    "手機即時畫面",
                ))),
                window_min_size: Some(gpui::size(px(300.0), px(580.0))),
                app_id: release_application_id().ok().map(str::to_string),
                icon: window_icon().ok(),
                ..Default::default()
            }
        };
        let appearance = self.ui_state.appearance.clone();
        let backdrop = self.backdrop();
        let workbench = cx.weak_entity();
        let device_for_panel = device_id.clone();
        let device_for_events = device_id.clone();
        self.phone_panel.open_task = None;
        let open_window = cx.open_window(options, move |window, cx| {
            theme::apply_appearance(&appearance, backdrop, Some(window), cx);
            let surface = cx.new(|cx| {
                crate::phone_surface::PhoneSurface::new_in(
                    phone,
                    tokio,
                    mode,
                    device_for_panel,
                    None,
                    preview_max_width,
                    cx,
                )
            });
            let surface_for_events = surface.clone();
            cx.subscribe(
                &surface_for_events,
                move |_, event: &crate::phone_surface::PhoneSurfaceEvent, cx| {
                    let workbench = workbench.clone();
                    match event {
                        crate::phone_surface::PhoneSurfaceEvent::Closed => {
                            let _ = workbench.update(cx, |workbench, cx| {
                                workbench.phone_panel.open_task = None;
                                if let Some(handle) = workbench.phone_panel.window.take() {
                                    defer_window_removal(handle, cx);
                                }
                                workbench.phone_panel.device_id = None;
                                workbench.phone_panel.open_mode = None;
                                cx.notify();
                            });
                        }
                        crate::phone_surface::PhoneSurfaceEvent::ModeRequested(next_mode) => {
                            let next_mode = *next_mode;
                            let device_id = device_for_events.clone();
                            let _ = workbench.update(cx, |workbench, cx| {
                                if workbench.phone_panel.open_mode != Some(next_mode) {
                                    workbench.open_phone_panel_in(device_id, next_mode, true, cx);
                                }
                            });
                        }
                        crate::phone_surface::PhoneSurfaceEvent::DockRequested(true) => {
                            let device_id = device_for_events.clone();
                            let _ = workbench.update(cx, |workbench, cx| {
                                workbench.dock_phone_panel(device_id, cx);
                            });
                        }
                        crate::phone_surface::PhoneSurfaceEvent::DockRequested(false) => {}
                    }
                },
            )
            .detach();
            cx.new(|cx| gpui_component::Root::new(surface, window, cx))
        });
        self.phone_panel.open_task = Some(cx.spawn(async move |this, cx| {
            let opened = open_window.await;
            let _ = this.update(cx, |this, cx| {
                this.phone_panel.open_task = None;
                match opened {
                    Ok(handle) => {
                        this.phone_panel.window = Some(handle.into());
                        this.phone_panel.device_id = Some(device_id);
                        this.phone_panel.open_mode = Some(mode);
                        cx.notify();
                    }
                    Err(error) => {
                        this.phone_panel.open_mode = None;
                        let _ = error;
                    }
                }
            });
        }));
    }

    pub(in crate::app) fn begin_runtime_start(&mut self, cx: &mut Context<Self>) {
        // The runtime registry decides which authority this shell boots into.
        // The embedded runtime stays the fallback whenever the active remote
        // cannot be reached, so a stale pairing never strands the workbench.
        if let Some(runtime) = self.boot_remote_runtime() {
            if let Some(home_dir) = self.config.as_ref().map(|config| config.home_dir.clone()) {
                let runner = gpui_tokio::Tokio::handle(cx).spawn_blocking(move || {
                    theme::reload_installed_themes(&home_dir).plugin_theme_count > 0
                });
                cx.spawn(
                    async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                        if matches!(runner.await, Ok(true)) {
                            let _ = entity.update(cx, |this, cx| {
                                this.appearance_reload_pending = true;
                                cx.notify();
                            });
                        }
                    },
                )
                .detach();
            }
            self.begin_active_remote_start(runtime, cx);
            self.start_background_runtime_pool(cx);
            return;
        }
        self.boot_local_runtime(cx);
        self.start_background_runtime_pool(cx);
    }

    /// Offers the one-time RC data import on a stable install's first launch.
    ///
    /// Returns true when the runtime boot waits for the user's answer. The
    /// prompt is raised only when this shell is about to become the local
    /// stable authority, RC data still sits next to the active home, and the
    /// user never answered before. The dialog cannot be dismissed by the
    /// overlay or Esc, so the boot always has an answer to act on.
    pub(in crate::app) fn begin_rc_import_prompt(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(config) = self.config.clone() else {
            return false;
        };
        if config.mode != DesktopRuntimeMode::ReleaseStable {
            return false;
        }
        if self.boot_remote_runtime().is_some() {
            return false;
        }
        // Only a first launch: once this home owns a database the user has
        // already worked here, and RC data installed afterwards must not be
        // offered as a replacement for it.
        if config.database_path.is_file() {
            return false;
        }
        if vibex_desktop_runtime::rc_import_prompt_answered(&config.home_dir) {
            return false;
        }
        let Some(base_home) = config.home_dir.parent().map(Path::to_path_buf) else {
            return false;
        };
        let Some(source) = vibex_desktop_runtime::rc_import_source(&base_home) else {
            return false;
        };

        let entity = cx.weak_entity();
        let source_home = source.home;
        let target_home = config.home_dir;
        window.open_dialog(cx, move |dialog, _, _| {
            let accept_entity = entity.clone();
            let decline_entity = entity.clone();
            let source_home = source_home.clone();
            let target_home = target_home.clone();
            let import_source = source_home.clone();
            let import_target = target_home.clone();
            dialog
                .entrance(gpui_component::dialog::DialogEntrance::FadeSlide)
                .title(locale::text(
                    "RC data detected",
                    "检测到 RC 版本数据",
                    "偵測到 RC 版本資料",
                ))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(locale::text(
                            "Data from the RC version was found next to this install. Importing brings its workspaces, sessions and Provider configuration into the official version. RC and the official release can use different database schemas, so the import can fail; when it does, the current data is restored and nothing is imported.",
                            "在本版本旁边检测到 RC 版本的数据。导入后，RC 版本的工作区、会话与 Provider 配置会出现在正式版本中。RC 与正式版本的数据库结构可能不一致，导入存在失败风险；导入失败时会恢复当前数据，不会导入任何内容。",
                            "在本版本旁邊偵測到 RC 版本的資料。匯入後，RC 版本的工作區、會話與 Provider 設定會出現在正式版本中。RC 與正式版本的資料庫結構可能不一致，匯入存在失敗風險；匯入失敗時會還原目前資料，不會匯入任何內容。",
                        ))
                        .child(settings_value_chip(source_home.display().to_string())),
                )
                .overlay_closable(false)
                .keyboard(false)
                .close_button(false)
                .footer(
                    DialogFooter::new()
                        .child(DialogClose::new().child(
                            Button::new("decline-rc-import")
                                .secondary()
                                .label(locale::text("Not now", "暂不导入", "暫不匯入")),
                        ))
                        .child(DialogAction::new().child(
                            Button::new("accept-rc-import")
                                .primary()
                                .label(locale::text("Import data", "导入数据", "匯入資料")),
                        )),
                )
                .on_ok(move |_, _, cx| {
                    let _ = accept_entity.update(cx, |this, cx| {
                        this.import_rc_data_from_prompt(&import_source, &import_target, cx)
                    });
                    true
                })
                .on_cancel(move |_, _, cx| {
                    let _ = decline_entity.update(cx, |this, cx| {
                        this.decline_rc_import_prompt(&source_home, &target_home, cx)
                    });
                    true
                })
        });
        true
    }

    /// Imports the detected RC data and then boots the runtime.
    ///
    /// The import runs here, before the runtime exists, so the staged database
    /// can be applied in the same launch instead of costing a restart. It stays
    /// on a background task because snapshotting a large database would
    /// otherwise freeze the window the dialog just closed.
    pub(in crate::app) fn import_rc_data_from_prompt(
        &mut self,
        source_home: &Path,
        target_home: &Path,
        cx: &mut Context<Self>,
    ) {
        if self.rc_import_task.is_some() {
            return;
        }
        let source_home = source_home.to_path_buf();
        let target_home = target_home.to_path_buf();
        let runner = gpui_tokio::Tokio::spawn(cx, {
            let source_home = source_home.clone();
            let target_home = target_home.clone();
            async move {
                vibex_desktop_runtime::stage_rc_import(&source_home, &target_home).and_then(|_| {
                    vibex_desktop_runtime::apply_pending_rc_import(&target_home).map(|_| ())
                })
            }
        });
        self.rc_import_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.rc_import_task = None;
                    match outcome {
                        Ok(Ok(())) => this.queue_settings_operation_notice(
                            SettingsOperationNotice::success(
                                locale::text(
                                    "RC data imported",
                                    "RC 版本数据已导入",
                                    "RC 版本資料已匯入",
                                )
                                .to_string(),
                            ),
                            cx,
                        ),
                        Ok(Err(error)) => this.queue_settings_operation_notice(
                            SettingsOperationNotice::error(format!(
                                "{}: {}",
                                error.code, error.message
                            )),
                            cx,
                        ),
                        Err(error) => this.queue_settings_operation_notice(
                            SettingsOperationNotice::error(format!(
                                "RC import task stopped unexpectedly: {error}"
                            )),
                            cx,
                        ),
                    }
                    this.begin_runtime_start(cx);
                    cx.notify();
                });
            },
        ));
    }

    /// Remembers that the user declined, then boots the runtime.
    pub(in crate::app) fn decline_rc_import_prompt(
        &mut self,
        source_home: &Path,
        target_home: &Path,
        cx: &mut Context<Self>,
    ) {
        if let Err(error) = vibex_desktop_runtime::record_rc_import_prompt_decision(
            target_home,
            vibex_desktop_runtime::RcImportPromptDecision::Declined,
            source_home,
        ) {
            eprintln!(
                "vibex-rc-import: prompt-decision-failed code={}",
                error.code
            );
        }
        self.begin_runtime_start(cx);
    }

    /// Stages an RC data import from the settings page and restarts the
    /// embedded runtime so the staged database is applied.
    pub(in crate::app) fn begin_rc_import(&mut self, cx: &mut Context<Self>) {
        if self.rc_import_task.is_some() {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            self.queue_settings_operation_notice(
                SettingsOperationNotice::error(
                    locale::text(
                        "The local runtime must be running to import RC data",
                        "需要本地运行时正在运行才能导入 RC 版本数据",
                        "需要本機執行階段正在執行才能匯入 RC 版本資料",
                    )
                    .to_string(),
                ),
                cx,
            );
            return;
        };
        let active_locale = locale::current_locale();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .rc_import(MutationRequest::new(RcImportPayload::default()))
                .await
                .map_err(crate::app::remote_error_into_vibex)
        });
        self.rc_import_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.rc_import_task = None;
                    match outcome {
                        Ok(Ok(outcome)) => {
                            let message = match active_locale {
                                locale::ResolvedLocale::En => format!(
                                    "RC data staged from {}; restarting the runtime",
                                    outcome.source_home
                                ),
                                locale::ResolvedLocale::ZhCn => {
                                    format!(
                                        "已从 {} 暂存 RC 数据，正在重启运行时",
                                        outcome.source_home
                                    )
                                }
                                locale::ResolvedLocale::ZhTw => {
                                    format!(
                                        "已從 {} 暫存 RC 資料，正在重新啟動執行階段",
                                        outcome.source_home
                                    )
                                }
                                _ => format!(
                                    "RC data staged from {}; restarting the runtime",
                                    outcome.source_home
                                ),
                            };
                            this.queue_settings_operation_notice(
                                SettingsOperationNotice::success(message),
                                cx,
                            );
                            if outcome.restart_required {
                                this.restart_local_runtime_for_rc_import(cx);
                            }
                        }
                        // A staged import that is still waiting needs no second
                        // snapshot: restarting is exactly what applies it.
                        Ok(Err(error)) if error.code == "rc_import_already_pending" => {
                            this.queue_settings_operation_notice(
                                SettingsOperationNotice::success(
                                    locale::text(
                                        "An RC import is already staged; restarting the runtime",
                                        "RC 数据已暂存，正在重启运行时",
                                        "RC 資料已暫存，正在重新啟動執行階段",
                                    )
                                    .to_string(),
                                ),
                                cx,
                            );
                            this.restart_local_runtime_for_rc_import(cx);
                        }
                        Ok(Err(error)) => this.queue_settings_operation_notice(
                            SettingsOperationNotice::error(format!(
                                "{}: {}",
                                error.code, error.message
                            )),
                            cx,
                        ),
                        Err(error) => this.queue_settings_operation_notice(
                            SettingsOperationNotice::error(format!(
                                "RC import task stopped unexpectedly: {error}"
                            )),
                            cx,
                        ),
                    }
                    cx.notify();
                });
            },
        ));
    }

    /// Restarts the embedded runtime so the staged RC import is applied.
    ///
    /// `apply_pending_rc_import` runs inside the next runtime start, after the
    /// home lock is held and before any database is opened, so the shell only
    /// retires the current runtime and boots again.
    pub(in crate::app) fn restart_local_runtime_for_rc_import(&mut self, cx: &mut Context<Self>) {
        if self.runtime.is_none() {
            self.queue_settings_operation_notice(
                SettingsOperationNotice::error(
                    locale::text(
                        "Restart the machine that holds this data to finish the import",
                        "请在保存这份数据的机器上重启 Vibex 以完成导入",
                        "請在保存這份資料的機器上重新啟動 Vibex 以完成匯入",
                    )
                    .to_string(),
                ),
                cx,
            );
            return;
        }
        self.retire_local_runtime(cx);
        self.boot_local_runtime(cx);
    }

    /// The remote runtime a fresh shell should connect to, if any. The escape
    /// hatch keeps the embedded authority reachable while a paired server is
    /// being migrated.
    pub(in crate::app) fn boot_remote_runtime(&self) -> Option<RegisteredRuntime> {
        if std::env::var_os("VIBEX_DISABLE_REMOTE_CLIENT").is_some() {
            return None;
        }
        let runtime = self.runtime_registry.active_remote().cloned()?;
        Some(runtime)
    }

    pub(in crate::app) fn boot_local_runtime(&mut self, cx: &mut Context<Self>) {
        let Some(config) = self.config.clone() else {
            self.finish_startup_loading(cx);
            self.runtime_status = RuntimeStatus::Failed {
                code: "desktop_runtime_config_unavailable".to_string(),
                message: "The isolated GPUI runtime could not be configured.".to_string(),
            };
            return;
        };
        let boot_generation = self.bump_boot_generation();
        self.runtime_status = RuntimeStatus::Starting;
        self.runtime_note = None;
        self.runtime_note_error = None;
        self.disconnect_remote_client(cx);
        self.detach_local_runtime(cx);
        let pending_shutdown = self.runtime_shutdown_done.take();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let boot_started = Instant::now();
            eprintln!("vibex-startup: stage-begin stage=desktop_boot");
            // A retired runtime releases `<home>/.vibex-runtime.lock` while it
            // shuts down; wait for it (bounded) instead of racing it.
            if let Some(pending) = pending_shutdown {
                let _ = tokio::time::timeout(RUNTIME_RETIRE_WAIT, pending).await;
            }
            let home_dir = config.home_dir.clone();
            let runtime = match DesktopRuntime::start_with_home_lock_retry(config).await {
                Ok(runtime) => runtime,
                Err(error) => {
                    Self::log_desktop_startup_stage_end("desktop_boot", boot_started, Some(&error));
                    let locked_owner = (error.code == "desktop_runtime_home_locked")
                        .then(|| probe_local_home_owner(&home_dir));
                    return Err((error, locked_owner));
                }
            };
            // The runtime owns the home lock at this point.  Keep all UI-state
            // reads/writes behind that lock so two runtimes cannot race on
            // SQLite references or the versioned UI-state file.
            let ui_state_started = Instant::now();
            eprintln!("vibex-startup: stage-begin stage=ui_state_load");
            let (loaded_state, persistence_note) = match UiStateStore::new(runtime.ui_state_path())
                .load_or_default(unix_timestamp_ms())
            {
                Ok(load) => {
                    let note = load.recovered_corrupt_state.then(|| {
                        "Corrupt UI state was quarantined and defaults were restored".to_string()
                    });
                    (Some(load.state), note)
                }
                Err(error) => (
                    None,
                    Some(format!("UI state load failed: {}", error.stable_code())),
                ),
            };
            // Reload enabled plugin themes from `vibex.db` on a blocking worker
            // now that the runtime holds the home lock and has completed schema
            // migrations, avoiding SQLite I/O on the UI thread at startup.
            let plugin_theme_home = home_dir.clone();
            let plugin_themes_loaded = tokio::task::spawn_blocking(move || {
                theme::reload_installed_themes(&plugin_theme_home).plugin_theme_count > 0
            })
            .await
            .unwrap_or(false);
            Self::log_desktop_startup_stage_end("ui_state_load", ui_state_started, None);
            Self::log_desktop_startup_stage_end("desktop_boot", boot_started, None);
            Ok::<_, (vibex_core::VibexError, Option<LocalHomeLockOwner>)>((
                runtime,
                loaded_state,
                persistence_note,
                plugin_themes_loaded,
            ))
        });
        self.boot_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    if this.boot_generation != boot_generation {
                        // A newer runtime switch superseded this local boot while it was
                        // starting in the background. Shut the orphaned runtime down
                        // instead of overwriting the active authority's UI state/workspace.
                        if let Ok(Ok((runtime, _, _, _))) = outcome {
                            let shutdown =
                                gpui_tokio::Tokio::spawn(
                                    cx,
                                    async move { runtime.shutdown().await },
                                );
                            this.retired_runtime_shutdowns
                                .push(cx.spawn(async move |_, _| {
                                    let _ = shutdown.await;
                                }));
                        }
                        return;
                    }
                    match outcome {
                        Ok(Ok((runtime, loaded_state, persistence_note, plugin_themes_loaded))) => {
                            eprintln!("vibex-foundation: runtime-ready");
                            this.runtime_status = RuntimeStatus::Ready;
                            this.runtime_note =
                                Some("Authoritative event stream connected".to_string());
                            if let Some(state) = loaded_state {
                                this.ui_writer = Some(ThrottledUiStateWriter::new(
                                    UiStateStore::new(runtime.ui_state_path()),
                                    200,
                                ));
                                this.apply_loaded_ui_state(state, cx);
                                runtime.agent().manager().set_message_reactions_enabled(
                                    this.ui_state.message_reactions.enabled,
                                );
                                runtime.agent().manager().set_auto_session_title_enabled(
                                    this.ui_state.session.auto_update_session_title,
                                );
                                runtime.agent().manager().set_predicted_input_enabled(
                                    this.ui_state.session.predict_session_input,
                                );
                                crate::system_tray::update_locale(this.resolved_locale(), cx);
                            } else {
                                this.ui_writer = None;
                                if plugin_themes_loaded {
                                    this.appearance_reload_pending = true;
                                }
                            }
                            // Sidebar order and folder ids are authority-scoped:
                            // restore the embedded runtime's arrangement before
                            // any project list can be reconciled against it.
                            this.activate_sidebar_authority(SidebarUiState::LOCAL_AUTHORITY, cx);
                            if let Some(note) = persistence_note {
                                this.persistence_note = Some(note);
                            }
                            this.install_local_runtime(runtime, cx);
                        }
                        Ok(Err((error, Some(owner)))) => {
                            eprintln!("vibex-foundation: runtime-home-locked code={}", error.code);
                            this.finish_startup_loading(cx);
                            this.runtime_status = RuntimeStatus::HomeLocked {
                                code: error.code,
                                message: error.message,
                                owner,
                                action_pending: false,
                                action_error: None,
                            };
                        }
                        Ok(Err((error, None))) => {
                            eprintln!("vibex-foundation: runtime-failed code={}", error.code);
                            this.finish_startup_loading(cx);
                            this.runtime_status = RuntimeStatus::Failed {
                                code: error.code,
                                message: error.message,
                            };
                        }
                        Err(error) => {
                            this.finish_startup_loading(cx);
                            this.runtime_status = RuntimeStatus::Failed {
                                code: "desktop_runtime_boot_task_failed".to_string(),
                                message: error.to_string(),
                            };
                        }
                    }
                    cx.notify();
                });
            },
        ));
    }

    pub(in crate::app) fn log_desktop_startup_stage_end(
        stage: &str,
        started: Instant,
        error: Option<&vibex_core::VibexError>,
    ) {
        let duration_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
        match error {
            Some(error) => eprintln!(
                "vibex-startup: stage-end stage={stage} result=failed error_code={} duration_ms={duration_ms}",
                error.code
            ),
            None => eprintln!(
                "vibex-startup: stage-end stage={stage} result=success duration_ms={duration_ms}"
            ),
        }
    }

    pub(in crate::app) fn finish_startup_loading(&mut self, cx: &mut Context<Self>) {
        if !self.startup_loading {
            return;
        }
        let elapsed = self.startup_loading_started_at.elapsed();
        if elapsed < STARTUP_LOADING_MIN_DURATION {
            let remaining = STARTUP_LOADING_MIN_DURATION - elapsed;
            if self.startup_loading_release_task.is_none() {
                self.startup_loading_release_task = Some(cx.spawn(
                    async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                        cx.background_executor().timer(remaining).await;
                        let _ = entity.update(cx, |this, cx| {
                            this.startup_loading_release_task = None;
                            this.finish_startup_loading(cx);
                            cx.notify();
                        });
                    },
                ));
            }
            return;
        }
        self.reconcile_onboarding_on_runtime_ready(cx);
        self.startup_loading = false;
        self.startup_loading_indicator_visible = false;
        self.startup_loading_indicator_task = None;
        self.startup_loading_release_task = None;
        self.evaluate_whats_new_on_launch(cx);
        // Deferred: this can run from the update that constructs the workbench,
        // and a window may only be opened once that update has finished.
        let workbench = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = workbench.update(cx, |this, cx| this.restore_preview_window_mode(cx));
        });
    }

    /// Reopens a preview the restored layout left open in the host the user
    /// configured. Runs once, after the runtime is ready, because opening a
    /// window needs a settled workbench to hand it a panel.
    pub(in crate::app) fn restore_preview_window_mode(&mut self, cx: &mut Context<Self>) {
        if !self.ui_state.workbench.preview_window_mode.is_window()
            || !self.ui_state.workbench.preview_visible
            || self.code_workbench.read(cx).preview.tabs.is_empty()
        {
            return;
        }
        let Some(window_handle) = self.window_handle else {
            return;
        };
        self.detach_preview_window(window_handle, cx);
    }

    pub(in crate::app) fn schedule_startup_loading_indicator(&mut self, cx: &mut Context<Self>) {
        if !self.startup_loading {
            return;
        }
        self.startup_loading_indicator_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                cx.background_executor()
                    .timer(STARTUP_LOADING_INDICATOR_DELAY)
                    .await;
                let _ = entity.update(cx, |this, cx| {
                    this.startup_loading_indicator_task = None;
                    if this.startup_loading {
                        this.startup_loading_indicator_visible = true;
                        cx.notify();
                    }
                });
            },
        ));
    }

    /// Serves compact clients the sidebar tree from the state this shell is
    /// rendering. Reading the persisted UI-state file instead would race the
    /// shell's own throttled writer and lose whichever change landed second.
    pub(in crate::app) fn start_sidebar_organization_bridge(
        &mut self,
        runtime: &DesktopRuntime,
        cx: &mut Context<Self>,
    ) {
        let mut requests = runtime.sidebar_organization_bridge().attach();
        self.sidebar_organization_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                while let Some(request) = requests.recv().await {
                    if entity
                        .update(cx, |this, cx| this.serve_sidebar_organization(request, cx))
                        .is_err()
                    {
                        break;
                    }
                }
            },
        ));
    }

    /// Claims the session-group presentation bridge for this shell.
    ///
    /// The shell is the single writer of the live layout, so an Agent asks here
    /// and the answer reports what this window actually rendered — never what
    /// the request hoped for. The capability is published first so
    /// `vibex_discover` can answer without waiting for a frame.
    pub(in crate::app) fn start_session_group_presentation_bridge(
        &mut self,
        runtime: &DesktopRuntime,
        cx: &mut Context<Self>,
    ) {
        let bridge = runtime.session_group_presentation_bridge();
        bridge.publish_capability(self.presentation_capability());
        let mut requests = runtime.start_vibex_use_presentation();
        // Recovery needs both this receiver and the current workspace list.
        // The first overview triggers it after installing authoritative roots.
        self.session_group_presentation_recovery_pending = true;
        let bridge_for_task = bridge.clone();
        self.session_group_presentation_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                while let Some(request) = requests.recv().await {
                    match request {
                        SessionGroupPresentationRequest::PublishCapability { capability } => {
                            bridge_for_task.publish_capability(*capability);
                        }
                        SessionGroupPresentationRequest::Apply { command, reply } => {
                            // A dropped reply channel means the caller went
                            // away; the work already happened either way.
                            if let Ok(outcome) = entity
                                .update(cx, |this, cx| this.apply_group_presentation(&command, cx))
                            {
                                let _ = reply.send(outcome);
                            }
                        }
                        SessionGroupPresentationRequest::Dissolve { group_id, reply } => {
                            if let Ok(outcome) = entity.update(cx, |this, cx| {
                                this.dissolve_presented_group(group_id.as_str(), cx)
                            }) {
                                let _ = reply.send(outcome);
                            }
                        }
                    }
                }
            },
        ));
    }

    pub(in crate::app) fn recover_session_group_presentations(&mut self, cx: &mut Context<Self>) {
        if !self.session_group_presentation_recovery_pending
            || !self.sessions_loaded
            || self.ui_state.sidebar.active_authority() != SidebarUiState::LOCAL_AUTHORITY
        {
            return;
        }
        let Some(runtime) = self.runtime.as_ref() else {
            return;
        };
        self.session_group_presentation_recovery_pending = false;
        let recovery = runtime.vibex_use();
        gpui_tokio::Tokio::spawn(cx, async move {
            if let Err(error) = recovery.recover_presentations().await {
                tracing::warn!(target: "vibex_desktop", error_code = %error.code, "Session group presentation recovery failed");
            }
        }).detach();
    }

    /// What this window can actually do with a group right now.
    pub(in crate::app) fn presentation_capability(&self) -> VibexUsePresentationCapability {
        VibexUsePresentationCapability {
            available: true,
            reason: None,
            supports_layout: true,
            supports_focus: true,
            // Cross-Worktree groups need the right-hand column to follow the
            // active pane's workspace, which the first version does not do.
            supports_cross_workspace: false,
            max_live_panes: vibex_core::VIBEX_USE_MAX_LIVE_PANES,
            max_members: vibex_core::VIBEX_USE_MAX_GROUP_MEMBERS,
        }
    }

    /// Registers the sessions a group command names, then creates or updates
    /// the group and applies the requested layout.
    ///
    /// Registering first is what lets a delegated child — which is deliberately
    /// absent from the root sidebar list — take a real pane instead of being
    /// filtered out as an unknown session.
    pub(in crate::app) fn apply_group_presentation(
        &mut self,
        command: &GroupPresentationCommand,
        cx: &mut Context<Self>,
    ) -> Result<GroupPresentationReply, vibex_core::VibexError> {
        if self.ui_state.sidebar.active_authority() != SidebarUiState::LOCAL_AUTHORITY {
            return Ok(GroupPresentationReply::unavailable(
                VibexUseUnavailableReason::ForeignAuthority,
            ));
        }
        let member_ids: Vec<String> = command
            .member_session_refs
            .iter()
            .map(|reference| reference.id.clone())
            .collect();
        self.register_group_member_sessions(&member_ids);
        let Some(workspace_id) = self.workspace_id_for_group_command(command) else {
            return Err(vibex_core::VibexError::validation(
                "presentation_workspace_unknown",
                "the group names a workspace this window does not know",
            ));
        };
        let project_id = self
            .workspaces
            .iter()
            .find(|(_, workspace)| workspace.id.as_str() == workspace_id)
            .map(|(project, _)| project.id.as_str().to_string())
            .ok_or_else(|| {
                vibex_core::VibexError::validation(
                    "presentation_workspace_unknown",
                    "the group names a workspace this window does not know",
                )
            })?;
        let session_workspaces = self.sidebar_session_workspaces();
        let group_id = command.group_id.as_str().to_string();
        let members: Vec<String> = member_ids
            .iter()
            .filter(|session_id| {
                session_workspaces
                    .get(session_id.as_str())
                    .is_some_and(|workspace| workspace == &workspace_id)
            })
            .cloned()
            .collect();
        if members.is_empty() || members.len() != member_ids.len() {
            // Reporting the mismatch is better than creating an empty group
            // that silently lost every member.
            return Err(vibex_core::VibexError::validation(
                "presentation_members_unavailable",
                "the named sessions must all belong to that workspace",
            ));
        }
        let exists = self
            .ui_state
            .sidebar
            .organization
            .group(&group_id)
            .is_some();
        // The revision the caller quoted has to be the revision of the layout
        // this window is actually showing. A request written before the user
        // dragged a pane apart is deferred, not applied over the new
        // arrangement.
        if exists && !command.presentation_only {
            let mut revision_view = self.sidebar_organization_view();
            sidebar_organization_revision(&mut revision_view);
            let current = revision_view.revision;
            if let Some(expected) = command.expected_revision
                && expected != current
            {
                return Ok(GroupPresentationReply {
                    state: PresentationState::Deferred,
                    revision: current,
                    reason: Some(VibexUseUnavailableReason::ForeignAuthority),
                    message: Some(
                        "the layout changed since the request was written; the current \
                         arrangement was kept"
                            .to_string(),
                    ),
                    applied_layout: None,
                });
            }
        }
        let width_rem = self.session_group_available_width_rem;
        let applied = if command.presentation_only && exists {
            // Showing a group must not restate its definition. The panes keep
            // whatever the user arranged, and the members keep whatever the
            // user moved.
            self.ui_state
                .sidebar
                .organization
                .group_mut(&group_id)
                .map(|group| group.observed_layout())
        } else if exists {
            // The group may not steal a session another group already shows.
            // Moving a member out of a user's group is a layout edit, not
            // something a presentation request gets to do implicitly.
            let foreign: Vec<String> = members
                .iter()
                .filter(|session_id| {
                    self.ui_state
                        .sidebar
                        .organization
                        .group_of_session(session_id)
                        .is_some_and(|owner| owner != group_id)
                })
                .cloned()
                .collect();
            if !foreign.is_empty() {
                return Ok(GroupPresentationReply {
                    state: PresentationState::Deferred,
                    revision: command.expected_revision.unwrap_or_default(),
                    reason: Some(VibexUseUnavailableReason::ForeignAuthority),
                    message: Some(
                        "some of those sessions already belong to another group; \
                         the existing arrangement was kept"
                            .to_string(),
                    ),
                    applied_layout: None,
                });
            }
            self.ui_state
                .sidebar
                .organization
                .rename_group(&group_id, &command.name);
            self.ui_state.sidebar.organization.set_group_members(
                &group_id,
                members.clone(),
                &session_workspaces,
            );
            self.ui_state
                .sidebar
                .organization
                .group_mut(&group_id)
                .map(|group| group.set_automatic_layout(command.layout.clone(), width_rem))
        } else {
            let foreign: Vec<String> = members
                .iter()
                .filter(|session_id| {
                    self.ui_state
                        .sidebar
                        .organization
                        .group_of_session(session_id)
                        .is_some()
                })
                .cloned()
                .collect();
            if !foreign.is_empty() {
                return Ok(GroupPresentationReply {
                    state: PresentationState::Deferred,
                    revision: 0,
                    reason: Some(VibexUseUnavailableReason::ForeignAuthority),
                    message: Some(
                        "some of those sessions already belong to another group".to_string(),
                    ),
                    applied_layout: None,
                });
            }
            let created = self.ui_state.sidebar.organization.create_group(
                group_id.clone(),
                command.name.clone(),
                &project_id,
                &workspace_id,
                &members,
                &session_workspaces,
                None,
            );
            if created {
                self.ui_state
                    .sidebar
                    .organization
                    .group_mut(&group_id)
                    .map(|group| group.set_automatic_layout(command.layout.clone(), width_rem))
            } else {
                None
            }
        };
        let Some(applied) = applied else {
            return Err(vibex_core::VibexError::validation(
                "presentation_group_rejected",
                "this window cannot build that group from the named sessions",
            ));
        };
        // Presenting is what actually switches the central column. It only
        // happens when the user is already working in this team's workspace:
        // an Agent must not move somebody else's window out from under them.
        let mut state = PresentationState::Applied;
        let mut reason = None;
        let mut message = None;
        if command.present {
            let viewing_team = self.selected_session_id.as_ref().is_some_and(|session_id| {
                self.ui_state
                    .sidebar
                    .organization
                    .group(&group_id)
                    .is_some_and(|group| group.contains(session_id.as_str()))
            });
            let may_present = viewing_team
                || command.activation_policy == PresentationActivationPolicy::WhenUserReturns;
            if viewing_team {
                if let Some(focus) = command
                    .focus_session_ref
                    .as_ref()
                    .filter(|reference| members.contains(&reference.id))
                    .or_else(|| applied.visible_session_refs.first())
                    && let Ok(session_id) = VibexSessionId::parse(focus.id.clone())
                {
                    self.select_session(session_id, cx);
                }
                state = PresentationState::Presented;
            } else if may_present {
                state = PresentationState::Prepared;
                message = Some(
                    "the layout is ready; it will open the next time the user returns to this team"
                        .to_string(),
                );
            } else {
                state = PresentationState::Deferred;
                reason = Some(VibexUseUnavailableReason::ForeignAuthority);
                message = Some(
                    "the user is working elsewhere; the group is laid out and can be opened on demand"
                        .to_string(),
                );
            }
        }
        let applied = self
            .ui_state
            .sidebar
            .organization
            .group(&group_id)
            .map(SessionGroupUiState::observed_layout)
            .unwrap_or(applied);
        let revision = self.sidebar_organization_view().revision;
        self.invalidate_sidebar_projection_cache();
        self.queue_ui_state();
        self.publish_sidebar_invalidation();
        cx.notify();
        Ok(GroupPresentationReply {
            state,
            revision,
            reason,
            message,
            applied_layout: Some(applied),
        })
    }

    /// Removes a group the runtime created, leaving its sessions alone.
    pub(in crate::app) fn dissolve_presented_group(
        &mut self,
        group_id: &str,
        cx: &mut Context<Self>,
    ) -> Result<bool, vibex_core::VibexError> {
        if self.ui_state.sidebar.active_authority() != SidebarUiState::LOCAL_AUTHORITY {
            return Err(vibex_core::VibexError::capability(
                "presentation_authority_not_displayed",
                "the desktop is displaying another runtime",
            ));
        }
        if self.ui_state.sidebar.organization.group(group_id).is_none() {
            return Ok(false);
        }
        let members = self
            .ui_state
            .sidebar
            .organization
            .group(group_id)
            .map(|group| group.member_session_ids.clone())
            .unwrap_or_default();
        let removed = self.ui_state.sidebar.organization.delete_group(group_id);
        self.release_group_session_views(&members);
        self.invalidate_sidebar_projection_cache();
        self.queue_ui_state();
        self.publish_sidebar_invalidation();
        cx.notify();
        Ok(removed)
    }

    /// Makes sure the shell's own registry knows the sessions a group names.
    pub(in crate::app) fn register_group_member_sessions(&mut self, session_ids: &[String]) {
        let missing: Vec<VibexSessionId> = session_ids
            .iter()
            .filter(|session_id| {
                !self.session_hidden_from_sidebar(session_id.as_str())
                    && !self.delegated_sessions.contains_key(session_id.as_str())
                    && !self
                        .sessions
                        .iter()
                        .any(|session| session.id.as_str() == session_id.as_str())
            })
            .filter_map(|session_id| VibexSessionId::parse(session_id.clone()).ok())
            .collect();
        if missing.is_empty() {
            return;
        }
        let Some(runtime) = self.local_authority() else {
            return;
        };
        if let Ok(sessions) = runtime.vibex_use().group_member_registry(&missing) {
            for session in sessions {
                self.delegated_sessions
                    .insert(session.id.as_str().to_string(), session);
            }
        }
    }

    /// The Worktree a group command targets.
    pub(in crate::app) fn workspace_id_for_group_command(
        &self,
        command: &GroupPresentationCommand,
    ) -> Option<String> {
        let workspace_id = command.workspace_ref.id.clone();
        self.workspaces
            .iter()
            .any(|(_, workspace)| workspace.id.as_str() == workspace_id)
            .then_some(workspace_id)
    }

    /// The sidebar arrangement the embedded runtime's remote clients see.
    ///
    /// The bridge only exists on the embedded runtime, so every caller is
    /// paired to this machine and must be answered with the embedded
    /// authority's arrangement — never with whichever authority this shell
    /// happens to be displaying. While a remote runtime is installed the
    /// embedded arrangement is parked, so the live fields are the wrong answer.
    pub(in crate::app) fn sidebar_organization_view_for(
        &self,
        authority: &str,
    ) -> SidebarOrganizationView {
        let mut view = self.sidebar_organization_view();
        if self.ui_state.sidebar.active_authority() == authority {
            return view;
        }
        let parked = self.ui_state.sidebar.arrangement_for(authority);
        view.organization = parked.organization;
        view.collapsed_project_ids = parked.collapsed_project_ids;
        view.collapsed_workspace_ids = parked.collapsed_workspace_ids;
        view.pinned_session_ids = parked.pinned_session_ids;
        view.session_order = parked.session_order;
        view.session_order_anchored_at_ms = parked.session_order_anchored_at_ms;
        view.project_order = parked.project_order;
        view.workspace_order = parked.workspace_order;
        view.project_appearances = parked.project_appearances;
        view.worktree_titles = parked.worktree_titles;
        view.project_location_preferences = parked.project_location_preferences;
        if let Some(parked_queue) = self.parked_composer_queues.get(authority) {
            view.queued_sends = message_schedule::published_queued_sends_from(&parked_queue.queue);
            view.scheduled_sends =
                message_schedule::published_scheduled_sends_from(&parked_queue.queue);
            view.paused_queue_session_ids = parked_queue.paused_session_ids.clone();
            view.manual_queue_session_ids = parked_queue.manual_session_ids.clone();
        } else {
            view.queued_sends.clear();
            view.scheduled_sends.clear();
            view.paused_queue_session_ids.clear();
            view.manual_queue_session_ids.clear();
        }
        view.unread_session_ids = self
            .parked_unread_states
            .get(authority)
            .map(|parked_unread| parked_unread.session_ids.clone())
            .unwrap_or_default();
        view.side_chat_session_ids = self
            .ui_state
            .session
            .side_chat_sessions
            .values()
            .cloned()
            .collect();
        view.side_chat_parents = self
            .ui_state
            .session
            .side_chat_sessions
            .iter()
            .filter(|(parent, side)| parent != side)
            .map(|(parent, side)| (side.clone(), parent.clone()))
            .collect();
        let parked_bot_sidebar = self.ui_state.bot_sidebar.state_for(authority);
        view.bot_pinned_keys = parked_bot_sidebar.pinned_keys;
        view.bot_custom_groups = parked_bot_sidebar.groups;
        view.bot_group_assignments = parked_bot_sidebar.bot_group_assignments;
        view.bot_tags = parked_bot_sidebar.bot_tags;
        sidebar_organization_revision(&mut view);
        view
    }

    pub(in crate::app) fn sidebar_organization_view(&self) -> SidebarOrganizationView {
        let active_bot_sidebar = self
            .ui_state
            .bot_sidebar
            .state_for(self.ui_state.sidebar.active_authority());
        let mut view = SidebarOrganizationView {
            revision: 0,
            organization: self.ui_state.sidebar.organization.clone(),
            collapsed_project_ids: self.sidebar_state.collapsed_ids.clone(),
            collapsed_workspace_ids: self.ui_state.sidebar.collapsed_workspace_ids.clone(),
            pinned_session_ids: self.sidebar_state.pinned_ids.clone(),
            session_order: self.sidebar_state.row_order.clone(),
            session_order_anchored_at_ms: self.ui_state.sidebar.session_order_anchored_at_ms,
            hierarchy_mode: self.ui_state.sidebar.hierarchy_mode,
            project_order: self.ui_state.sidebar.project_order.clone(),
            workspace_order: self.ui_state.sidebar.workspace_order.clone(),
            project_appearances: self.ui_state.sidebar.project_appearances.clone(),
            worktree_titles: self.ui_state.sidebar.worktree_titles.clone(),
            // The git layer's own answer, per Worktree, so a client that cannot
            // see git still says that a Worktree is merging, ready, or stuck.
            worktree_lifecycle: self
                .workspace_contexts
                .iter()
                .filter_map(|(workspace_id, context)| {
                    context
                        .worktree_lifecycle_state
                        .map(|state| (workspace_id.clone(), state))
                })
                .collect(),
            project_location_preferences: self
                .ui_state
                .sidebar
                .project_location_preferences
                .clone(),
            auto_continue_enabled_by_default: self.auto_continue_enabled_by_default,
            auto_continue_disabled_project_ids: self.auto_continue_disabled_project_ids.clone(),
            auto_continue_project_ids: self.auto_continue_default_project_ids.clone(),
            auto_continue_session_overrides: self
                .ui_state
                .session
                .auto_continue_session_overrides
                .clone(),
            auto_continue_session_ids: self.auto_continue_session_ids.clone(),
            auto_continue_paused_session_ids: self.auto_continue_paused_session_ids.clone(),
            unread_session_ids: self
                .unread_agent_completion_session_ids
                .iter()
                .filter(|session_id| {
                    self.registered_session(session_id.as_str())
                        .is_none_or(|session| {
                            !session_display_state_suppresses_unread(
                                self.sidebar_session_row_state(session),
                            )
                        })
                })
                .cloned()
                .collect(),
            queued_sends: self.published_queued_sends(),
            paused_queue_session_ids: self.composer_queue_paused_session_ids.clone(),
            manual_queue_session_ids: self.composer_queue_manual_session_ids.clone(),
            scheduled_sends: self.published_scheduled_sends(),
            side_chat_session_ids: self.known_side_chat_session_ids(),
            side_chat_parents: self.known_side_chat_parents(),
            active_control_tools: self
                .session_active_controls
                .iter()
                .filter_map(|(session_id, controls)| {
                    let tools = controls.active_tools();
                    (!tools.is_empty()).then(|| (session_id.clone(), tools))
                })
                .collect(),
            bot_pinned_keys: active_bot_sidebar.pinned_keys,
            bot_custom_groups: active_bot_sidebar.groups,
            bot_group_assignments: active_bot_sidebar.bot_group_assignments,
            bot_tags: active_bot_sidebar.bot_tags,
        };
        // Keep the remote order complete even when a newly-created Worktree has
        // not been written to the persisted preference list yet. This lets a
        // mobile long-press reorder any visible sibling without falling back to
        // an id-sorted position after the next snapshot.
        for (project, workspace) in &self.workspaces {
            if self.is_bot_home_workspace_record(workspace) {
                continue;
            }
            let order = view
                .workspace_order
                .entry(project.id.as_str().to_string())
                .or_default();
            if !order.iter().any(|id| id == workspace.id.as_str()) {
                order.push(workspace.id.as_str().to_string());
            }
        }
        // The revision is a content fingerprint rather than a counter so that
        // Desktop-side edits invalidate a client's pending drag too, without
        // instrumenting every local mutation site.
        sidebar_organization_revision(&mut view);
        view
    }

    pub(in crate::app) fn sync_user_session_groups(&mut self, group_ids: &BTreeSet<String>) {
        if self.ui_state.sidebar.active_authority() != SidebarUiState::LOCAL_AUTHORITY {
            return;
        }
        // Finish every ownership change before taking the shared sidebar
        // revision, so each saved group describes the same completed gesture.
        for group_id in group_ids {
            if let Some(group) = self.ui_state.sidebar.organization.group_mut(group_id) {
                group.disable_automatic_layout();
            }
        }
        for group_id in group_ids {
            self.sync_user_session_group(group_id);
        }
    }

    pub(in crate::app) fn sync_user_session_group(&mut self, group_id: &str) {
        if self.ui_state.sidebar.active_authority() != SidebarUiState::LOCAL_AUTHORITY {
            return;
        }
        let Some(group) = self.ui_state.sidebar.organization.group_mut(group_id) else {
            self.remove_user_session_group(group_id);
            return;
        };
        group.disable_automatic_layout();
        let name = group.name.clone();
        let members = group
            .member_session_ids
            .iter()
            .filter_map(|id| VibexSessionId::parse(id).ok())
            .collect::<Vec<_>>();
        let applied = group.observed_layout();
        let layout = vibex_core::SessionGroupLayoutIntent {
            preset: applied.preset,
            lead_session_ref: applied.visible_session_refs.first().cloned(),
            preferred_live_panes: Some(applied.live_panes.max(1)),
        };
        let revision = self.sidebar_organization_view().revision;
        if let Some(runtime) = self.runtime.as_ref()
            && let Err(error) = runtime
                .vibex_use()
                .sync_user_group(group_id, &name, &members, &layout, revision)
        {
            self.persistence_note = Some(locale::localize_error_message(&error.message));
        }
    }

    pub(in crate::app) fn remove_user_session_group(&mut self, group_id: &str) {
        if self.ui_state.sidebar.active_authority() != SidebarUiState::LOCAL_AUTHORITY {
            return;
        }
        if let Some(runtime) = self.runtime.as_ref()
            && let Err(error) = runtime.vibex_use().remove_user_group(group_id)
        {
            self.persistence_note = Some(locale::localize_error_message(&error.message));
        }
    }

    pub(in crate::app) fn publish_sidebar_invalidation(&self) {
        // While a paired runtime is driven the embedded one is only parked:
        // its gateway serves its own catalogue to its own devices, and nothing
        // this shell reads from or changes on the paired runtime is in it.
        // Publishing there made every phone paired with this desktop re-read
        // an unchanged catalogue once per remote overview pass.
        let Some(runtime) = self.local_authority() else {
            return;
        };
        if let Err(error) = runtime.remote().gateway().publish_sidebar_invalidation() {
            tracing::warn!(
                target: "vibex_desktop",
                error_code = %error.code,
                "Remote sidebar projection invalidation failed"
            );
        }
    }

    pub(in crate::app) fn publish_embedded_sidebar_invalidation(&self) {
        let Some(runtime) = self.runtime.as_ref() else {
            return;
        };
        if let Err(error) = runtime.remote().gateway().publish_sidebar_invalidation() {
            tracing::warn!(
                target: "vibex_desktop",
                error_code = %error.code,
                "Embedded sidebar projection invalidation failed"
            );
        }
    }

    pub(in crate::app) fn remote_server_kind(&self) -> Option<vibex_core::RemoteServerKind> {
        let client = self.remote_client.as_ref()?;
        client
            .backend
            .transport()
            .server_info()
            .map(|info| info.server_kind)
            .or_else(|| {
                self.runtime_registry
                    .remote(&client.runtime_id)
                    .map(RegisteredRuntime::server_kind)
            })
    }

    /// Whether the connected remote authority already runs its own queue
    /// dispatcher and schedule clock (`RemoteServerKind::Desktop` or
    /// `RemoteServerKind::Headless`).
    ///
    /// Legacy or unknown remote runtimes that do not advertise either kind
    /// still rely on the Desktop client to dispatch queued messages locally.
    pub(super) fn remote_authority_dispatches_composer_queue(&self) -> bool {
        let Some(runtime_id) = self.active_remote_runtime_id() else {
            return false;
        };
        !self.sidebar_store.queue_sync_disabled(&runtime_id)
            && matches!(
                self.remote_server_kind(),
                Some(
                    vibex_core::RemoteServerKind::Desktop | vibex_core::RemoteServerKind::Headless
                )
            )
    }

    pub(in crate::app) fn park_active_composer_queue(&mut self, authority: &str) {
        if authority == SidebarUiState::LOCAL_AUTHORITY {
            self.persist_composer_queue();
        }
        let parked = ParkedComposerQueueState {
            queue: std::mem::take(&mut self.composer_queue),
            serial: std::mem::take(&mut self.composer_queue_serial),
            restore_pending: std::mem::take(&mut self.composer_queue_restore_pending),
            synced_remote_message_ids: std::mem::take(
                &mut self.composer_queue_synced_remote_message_ids,
            ),
            manual_session_ids: std::mem::take(&mut self.composer_queue_manual_session_ids),
            paused_session_ids: std::mem::take(&mut self.composer_queue_paused_session_ids),
            ready_after_continuation_session_ids: std::mem::take(
                &mut self.composer_queue_ready_after_continuation_session_ids,
            ),
            interrupted_session_ids: std::mem::take(
                &mut self.composer_queue_interrupted_session_ids,
            ),
            steering_dispatches: std::mem::take(&mut self.composer_queue_steering_dispatches),
            dispatch_fences: std::mem::take(&mut self.composer_queue_dispatch_fences),
        };
        self.parked_composer_queues
            .insert(authority.to_string(), parked);
        self.message_schedule_task = None;
        self.composer_queue_editing_id = None;
        self.composer_queue_edit_attachments.clear();
        self.composer_queue_edit_geometry.input_bounds = None;
        self.composer_queue_edit_in_composer = None;
        self.composer_queue_edit_paused_session_ids.clear();
        self.composer_queue_drop_target = None;
        self.composer_queue_session_loads.clear();
        if matches!(
            self.message_schedule_open,
            Some(MessageScheduleTarget::Queued(_))
        ) {
            self.message_schedule_open = None;
            self.message_schedule_editor = None;
        }
        self.clear_prompt_drafts_popover_without_window();
    }

    pub(in crate::app) fn restore_parked_composer_queue(&mut self, authority: &str) {
        let parked = self
            .parked_composer_queues
            .remove(authority)
            .unwrap_or_default();
        self.composer_queue = parked.queue;
        self.composer_queue_serial = parked.serial;
        self.composer_queue_restore_pending = parked.restore_pending;
        self.composer_queue_synced_remote_message_ids = parked.synced_remote_message_ids;
        self.composer_queue_manual_session_ids = parked.manual_session_ids;
        self.composer_queue_paused_session_ids = parked.paused_session_ids;
        self.composer_queue_ready_after_continuation_session_ids =
            parked.ready_after_continuation_session_ids;
        self.composer_queue_interrupted_session_ids = parked.interrupted_session_ids;
        self.composer_queue_steering_dispatches = parked.steering_dispatches;
        self.composer_queue_dispatch_fences = parked.dispatch_fences;
    }

    pub(in crate::app) fn park_active_optimistic_submissions(&mut self, authority: &str) {
        let parked = ParkedOptimisticSubmissionState {
            optimistic_user_messages: std::mem::take(&mut self.optimistic_user_messages),
            remote_pending_submission_keys: std::mem::take(
                &mut self.remote_pending_submission_keys,
            ),
            pending_agent_turn_session_ids: std::mem::take(
                &mut self.pending_agent_turn_session_ids,
            ),
            pending_agent_turn_revisions: std::mem::take(&mut self.pending_agent_turn_revisions),
            pending_new_session_titles: std::mem::take(&mut self.pending_new_session_titles),
        };
        if parked.is_empty() {
            return;
        }
        let slot = self
            .parked_optimistic_submissions
            .entry(authority.to_string())
            .or_default();
        for (session_id, rows) in parked.optimistic_user_messages {
            let entry = slot.optimistic_user_messages.entry(session_id).or_default();
            for row in rows {
                let duplicate = entry.iter().any(|existing| {
                    existing.item_id == row.item_id
                        || row.message_idempotency_key.as_ref().is_some_and(|key| {
                            existing.message_idempotency_key.as_ref() == Some(key)
                        })
                });
                if !duplicate {
                    entry.push(row);
                }
            }
        }
        slot.remote_pending_submission_keys
            .extend(parked.remote_pending_submission_keys);
        slot.pending_agent_turn_session_ids
            .extend(parked.pending_agent_turn_session_ids);
        slot.pending_agent_turn_revisions
            .extend(parked.pending_agent_turn_revisions);
        slot.pending_new_session_titles
            .extend(parked.pending_new_session_titles);
    }

    pub(in crate::app) fn restore_parked_optimistic_submissions(&mut self, authority: &str) {
        let Some(parked) = self.parked_optimistic_submissions.remove(authority) else {
            return;
        };
        for (session_id, rows) in parked.optimistic_user_messages {
            let entry = self.optimistic_user_messages.entry(session_id).or_default();
            for row in rows {
                let duplicate = entry.iter().any(|existing| {
                    existing.item_id == row.item_id
                        || row.message_idempotency_key.as_ref().is_some_and(|key| {
                            existing.message_idempotency_key.as_ref() == Some(key)
                        })
                });
                if !duplicate {
                    entry.push(row);
                }
            }
        }
        self.remote_pending_submission_keys
            .extend(parked.remote_pending_submission_keys);
        self.pending_agent_turn_session_ids
            .extend(parked.pending_agent_turn_session_ids);
        self.pending_agent_turn_revisions
            .extend(parked.pending_agent_turn_revisions);
        self.pending_new_session_titles
            .extend(parked.pending_new_session_titles);
    }

    pub(in crate::app) fn park_active_unread_state(&mut self, authority: &str) {
        let parked = ParkedUnreadState {
            session_ids: std::mem::take(&mut self.unread_agent_completion_session_ids),
            message_counts: std::mem::take(&mut self.unread_agent_message_counts),
            completion_watermarks: std::mem::take(&mut self.unread_completion_watermarks),
        };
        if parked.is_empty() {
            return;
        }
        let slot = self
            .parked_unread_states
            .entry(authority.to_string())
            .or_default();
        slot.session_ids.extend(parked.session_ids);
        for (session_id, count) in parked.message_counts {
            let entry = slot.message_counts.entry(session_id).or_insert(0);
            *entry = (*entry).max(count);
        }
        for (session_id, watermark) in parked.completion_watermarks {
            let entry = slot.completion_watermarks.entry(session_id).or_insert(0);
            *entry = (*entry).max(watermark);
        }
    }

    pub(in crate::app) fn restore_parked_unread_state(&mut self, authority: &str) {
        let Some(parked) = self.parked_unread_states.remove(authority) else {
            return;
        };
        self.unread_agent_completion_session_ids
            .extend(parked.session_ids);
        for (session_id, count) in parked.message_counts {
            let entry = self
                .unread_agent_message_counts
                .entry(session_id)
                .or_insert(0);
            *entry = (*entry).max(count);
        }
        for (session_id, watermark) in parked.completion_watermarks {
            let entry = self
                .unread_completion_watermarks
                .entry(session_id)
                .or_insert(0);
            *entry = (*entry).max(watermark);
        }
    }

    pub(in crate::app) fn settle_parked_optimistic_submission(
        &mut self,
        authority: &str,
        session_id: &VibexSessionId,
        message_idempotency_key: &str,
    ) {
        let mut removed_item_ids = Vec::new();
        let Some(parked) = self.parked_optimistic_submissions.get_mut(authority) else {
            return;
        };
        if let Some(rows) = parked.optimistic_user_messages.get_mut(session_id.as_str()) {
            rows.retain(|row| {
                let keep = row.message_idempotency_key.as_deref() != Some(message_idempotency_key);
                if !keep {
                    removed_item_ids.push(row.item_id.clone());
                }
                keep
            });
            if rows.is_empty() {
                parked.optimistic_user_messages.remove(session_id.as_str());
            }
        }
        parked
            .remote_pending_submission_keys
            .remove(message_idempotency_key);
        if !parked
            .optimistic_user_messages
            .contains_key(session_id.as_str())
        {
            parked
                .pending_agent_turn_session_ids
                .remove(session_id.as_str());
            parked
                .pending_agent_turn_revisions
                .remove(session_id.as_str());
        }
        if parked.is_empty() {
            self.parked_optimistic_submissions.remove(authority);
        }
        for item_id in removed_item_ids {
            self.settled_optimistic_item_epochs.remove(&item_id);
        }
    }

    pub(in crate::app) fn discard_parked_optimistic_session(
        &mut self,
        authority: &str,
        session_id: &VibexSessionId,
    ) {
        let Some(parked) = self.parked_optimistic_submissions.get_mut(authority) else {
            return;
        };
        let removed_item_ids = parked
            .optimistic_user_messages
            .remove(session_id.as_str())
            .map(|rows| rows.into_iter().map(|row| row.item_id).collect::<Vec<_>>())
            .unwrap_or_default();
        parked
            .remote_pending_submission_keys
            .retain(|_, sid| sid != session_id);
        parked
            .pending_agent_turn_session_ids
            .remove(session_id.as_str());
        parked
            .pending_agent_turn_revisions
            .remove(session_id.as_str());
        parked
            .pending_new_session_titles
            .remove(session_id.as_str());
        if parked.is_empty() {
            self.parked_optimistic_submissions.remove(authority);
        }
        for item_id in removed_item_ids {
            self.settled_optimistic_item_epochs.remove(&item_id);
        }
    }

    pub(in crate::app) fn remap_local_composer_queue_message_id(&mut self, from: u64, to: u64) {
        if from == to {
            return;
        }
        if let Some(message) = self
            .composer_queue
            .iter_mut()
            .find(|message| message.id == from)
        {
            message.id = to;
        }
        self.composer_queue_serial = self.composer_queue_serial.max(to);
        if self.composer_queue_editing_id == Some(from) {
            self.composer_queue_editing_id = Some(to);
        }
        if let Some(edit) = self.composer_queue_edit_in_composer.as_mut()
            && edit.message_id == from
        {
            edit.message_id = to;
        }
        for view in self.session_views.values_mut() {
            if view.composer_queue_editing_id == Some(from) {
                view.composer_queue_editing_id = Some(to);
            }
            if let Some(edit) = view.composer_queue_edit_in_composer.as_mut()
                && edit.message_id == from
            {
                edit.message_id = to;
            }
        }
        if self.message_schedule_open == Some(MessageScheduleTarget::Queued(from)) {
            self.message_schedule_open = Some(MessageScheduleTarget::Queued(to));
        }
        if let Some(editor) = self.message_schedule_editor.as_mut() {
            editor.remap_queued_message_id(from, to);
        }
        for message_id in self.composer_queue_steering_dispatches.values_mut() {
            if *message_id == from {
                *message_id = to;
            }
        }
        if let Some(session_id) = self.in_flight_native_steer_message_ids.remove(&from) {
            self.in_flight_native_steer_message_ids
                .insert(to, session_id);
        }
        if let Some(runtime_id) = self.active_remote_runtime_id() {
            self.sidebar_store
                .for_each_pending_mutation_mut(&runtime_id, |queued| {
                    if queued.local_enqueued_message_id == Some(from) {
                        queued.local_enqueued_message_id = Some(to);
                    }
                    remap_remote_sidebar_queued_message_id(&mut queued.mutation, from, to);
                });
        }
    }

    pub(in crate::app) fn apply_remote_composer_queue_snapshot(
        &mut self,
        view: &SidebarOrganizationView,
    ) {
        if self
            .active_remote_runtime_id()
            .is_some_and(|runtime_id| self.sidebar_store.queue_sync_disabled(&runtime_id))
        {
            return;
        }
        let mut remaining_old = std::mem::take(&mut self.composer_queue);
        let old_synced = std::mem::take(&mut self.composer_queue_synced_remote_message_ids);
        let mut new_queue = Vec::with_capacity(view.queued_sends.len());
        let mut new_synced = BTreeSet::new();
        let mut pending_remaps: Vec<(u64, u64)> = Vec::new();
        let mut max_id = self.composer_queue_serial;

        for remote_entry in &view.queued_sends {
            let Ok(session_id) = VibexSessionId::parse(&remote_entry.session_id) else {
                continue;
            };
            max_id = max_id.max(remote_entry.message_id);
            let matched_pos = remaining_old
                .iter()
                .position(|msg| old_synced.contains(&msg.id) && msg.id == remote_entry.message_id)
                .or_else(|| {
                    remaining_old.iter().position(|msg| {
                        !old_synced.contains(&msg.id)
                            && msg.session_id == session_id
                            && msg.text == remote_entry.text
                            && attachments_match_remote_authoritative(
                                &msg.attachments,
                                &remote_entry.attachments,
                            )
                            && msg.mentions == remote_entry.mentions
                            && msg.scheduled_at_ms == remote_entry.scheduled_at_ms
                    })
                });
            if let Some(pos) = matched_pos {
                let mut existing = remaining_old.remove(pos);
                let old_id = existing.id;
                existing.id = remote_entry.message_id;
                existing.session_id = session_id;
                existing.text = remote_entry.text.clone();
                existing.attachments = merge_remote_queued_attachments(
                    &existing.attachments,
                    &remote_entry.attachments,
                );
                existing.mentions = remote_entry.mentions.clone();
                existing.scheduled_at_ms = remote_entry.scheduled_at_ms;
                if let Some(runtime) = &remote_entry.desired_runtime {
                    existing.desired_runtime = runtime.clone();
                }
                if old_id != remote_entry.message_id {
                    pending_remaps.push((old_id, remote_entry.message_id));
                }
                new_queue.push(existing);
            } else {
                let desired_runtime = remote_entry
                    .desired_runtime
                    .clone()
                    .or_else(|| self.runtime_selection_for_queued_session(&session_id))
                    .or_else(|| self.ui_state.composer.default_runtime_selection.clone())
                    .unwrap_or_else(|| {
                        let agent_id = self
                            .registered_session(session_id.as_str())
                            .map(|session| session.agent_id.clone())
                            .unwrap_or_else(|| {
                                AgentId::parse("codex").expect("valid fallback agent id")
                            });
                        SessionRuntimeSelection::agent_default(
                            agent_id,
                            vibex_core::AgentAuthContextId::new(),
                        )
                    });
                new_queue.push(ComposerQueueMessage {
                    id: remote_entry.message_id,
                    session_id,
                    desired_runtime,
                    text: remote_entry.text.clone(),
                    attachments: remote_entry.attachments.clone(),
                    command_invocation: None,
                    scheduled_at_ms: remote_entry.scheduled_at_ms,
                    mentions: remote_entry.mentions.clone(),
                    dispatch_key: mint_composer_queue_dispatch_key(),
                });
            }
            new_synced.insert(remote_entry.message_id);
        }

        // Preserve any unsynced optimistic local entries (e.g. queued right
        // before switching authorities before the RPC landed), renumbering if
        // an optimistic local id collided with a server-confirmed id.
        for mut unsynced in remaining_old {
            if old_synced.contains(&unsynced.id) {
                continue;
            }
            if new_synced.contains(&unsynced.id)
                || new_queue.iter().any(|msg| msg.id == unsynced.id)
            {
                max_id = max_id.saturating_add(1).max(1);
                let old_id = unsynced.id;
                unsynced.id = max_id;
                pending_remaps.push((old_id, max_id));
            } else {
                max_id = max_id.max(unsynced.id);
            }
            new_queue.push(unsynced);
        }

        self.composer_queue = new_queue;
        self.composer_queue_synced_remote_message_ids = new_synced;
        self.composer_queue_serial = max_id;
        for (from, to) in pending_remaps {
            self.remap_local_composer_queue_message_id(from, to);
        }
        if self.composer_queue_editing_id.is_some_and(|editing_id| {
            !self
                .composer_queue
                .iter()
                .any(|message| message.id == editing_id)
        }) {
            self.composer_queue_editing_id = None;
            self.composer_queue_edit_attachments.clear();
            self.composer_queue_edit_geometry.input_bounds = None;
        }
        if self.composer_queue_edit_in_composer.is_some_and(|edit| {
            !self
                .composer_queue
                .iter()
                .any(|message| message.id == edit.message_id)
        }) {
            self.composer_queue_edit_in_composer = None;
        }
        self.composer_queue_manual_session_ids = view.manual_queue_session_ids.clone();
        if self.remote_authority_dispatches_composer_queue()
            || !view.paused_queue_session_ids.is_empty()
        {
            self.composer_queue_paused_session_ids = view.paused_queue_session_ids.clone();
        } else {
            let queued_sessions: BTreeSet<&str> = self
                .composer_queue
                .iter()
                .map(|message| message.session_id.as_str())
                .collect();
            self.composer_queue_paused_session_ids
                .retain(|session_id| queued_sessions.contains(session_id.as_str()));
        }
        self.apply_pending_scheduled_titles();
        if !self.remote_authority_dispatches_composer_queue() {
            let queued_sessions: Vec<VibexSessionId> = self
                .composer_queue
                .iter()
                .map(|message| message.session_id.clone())
                .collect();
            for session_id in queued_sessions {
                self.mark_composer_queue_for_recheck(&session_id);
            }
        }
    }

    pub(super) fn enqueue_remote_queue_mutation(
        &mut self,
        mutation: vibex_core::RemoteSidebarOrganizationMutation,
        cx: &mut Context<Self>,
    ) {
        let Some(runtime_id) = self.active_remote_runtime_id() else {
            return;
        };
        if self.sidebar_store.queue_sync_disabled(&runtime_id) {
            return;
        }
        self.enqueue_remote_sidebar_mutation(mutation, cx);
    }

    pub(in crate::app) fn active_composer_queue_edit_session_ids(&self) -> BTreeSet<String> {
        let mut editing_message_ids = BTreeSet::new();
        if let Some(id) = self.composer_queue_editing_id {
            editing_message_ids.insert(id);
        }
        if let Some(edit) = self.composer_queue_edit_in_composer {
            editing_message_ids.insert(edit.message_id);
        }
        for view in self.session_views.values() {
            if let Some(id) = view.composer_queue_editing_id {
                editing_message_ids.insert(id);
            }
            if let Some(edit) = view.composer_queue_edit_in_composer {
                editing_message_ids.insert(edit.message_id);
            }
        }
        if let Some(MessageScheduleTarget::Queued(id)) = self
            .message_schedule_editor
            .as_ref()
            .map(MessageScheduleEditor::target)
        {
            editing_message_ids.insert(*id);
        }
        self.composer_queue
            .iter()
            .filter(|message| editing_message_ids.contains(&message.id))
            .map(|message| message.session_id.as_str().to_string())
            .collect()
    }

    /// Synchronizes transient remote queue pauses for sessions that have a
    /// queued message open in an editor on this client.
    ///
    /// Remote authorities dispatch queued messages independently when a turn
    /// finishes. Pausing the session while an editor is open holds dispatch
    /// until the user finishes editing, and releasing after `SetQueuedSend` /
    /// `SetScheduledSend` lets the server dispatch the saved revision in order.
    pub(super) fn sync_remote_composer_queue_edit_holds(&mut self, cx: &mut Context<Self>) {
        if !self.remote_authority_dispatches_composer_queue() {
            self.composer_queue_edit_paused_session_ids.clear();
            return;
        }
        let desired = self.active_composer_queue_edit_session_ids();
        let to_acquire: Vec<String> = desired
            .iter()
            .filter(|session_id| {
                !self
                    .composer_queue_edit_paused_session_ids
                    .contains(*session_id)
                    && !self.composer_queue_paused_session_ids.contains(*session_id)
            })
            .cloned()
            .collect();
        for session_id in to_acquire {
            self.composer_queue_edit_paused_session_ids
                .insert(session_id.clone());
            self.composer_queue_paused_session_ids
                .insert(session_id.clone());
            self.enqueue_remote_queue_mutation(
                vibex_core::RemoteSidebarOrganizationMutation::SetQueuePaused {
                    session_id,
                    paused: true,
                },
                cx,
            );
        }
        let to_release: Vec<String> = self
            .composer_queue_edit_paused_session_ids
            .iter()
            .filter(|session_id| !desired.contains(*session_id))
            .cloned()
            .collect();
        for session_id in to_release {
            self.composer_queue_edit_paused_session_ids
                .remove(session_id.as_str());
            self.composer_queue_paused_session_ids
                .remove(session_id.as_str());
            self.enqueue_remote_queue_mutation(
                vibex_core::RemoteSidebarOrganizationMutation::SetQueuePaused {
                    session_id,
                    paused: false,
                },
                cx,
            );
        }
    }

    /// Releases every edit-induced remote queue pause before detaching from
    /// the current remote authority so switching instances never leaves a
    /// remote session paused with no open editor.
    pub(in crate::app) fn release_remote_composer_queue_edit_holds(
        &mut self,
        cx: &mut Context<Self>,
    ) {
        let to_release: Vec<String> =
            std::mem::take(&mut self.composer_queue_edit_paused_session_ids)
                .into_iter()
                .collect();
        if to_release.is_empty() || !self.remote_authority_dispatches_composer_queue() {
            return;
        }
        for session_id in to_release {
            self.composer_queue_paused_session_ids
                .remove(session_id.as_str());
            self.enqueue_remote_queue_mutation(
                vibex_core::RemoteSidebarOrganizationMutation::SetQueuePaused {
                    session_id,
                    paused: false,
                },
                cx,
            );
        }
    }

    pub(in crate::app) fn enqueue_remote_composer_queue_message(
        &mut self,
        message: &ComposerQueueMessage,
        cx: &mut Context<Self>,
    ) {
        let Some(runtime_id) = self.active_remote_runtime_id() else {
            return;
        };
        if self.sidebar_store.queue_sync_disabled(&runtime_id) {
            return;
        }
        let authority_key = self.sidebar_authority_for_runtime(&runtime_id);
        let mutation = if let Some(scheduled_at_ms) = message.scheduled_at_ms {
            vibex_core::RemoteSidebarOrganizationMutation::EnqueueScheduledSend {
                session_id: message.session_id.as_str().to_string(),
                text: message.text.clone(),
                attachments: message.attachments.clone(),
                mentions: message.mentions.clone(),
                scheduled_at_ms,
                desired_runtime: Some(message.desired_runtime.clone()),
            }
        } else {
            vibex_core::RemoteSidebarOrganizationMutation::EnqueueQueuedSend {
                session_id: message.session_id.as_str().to_string(),
                text: message.text.clone(),
                attachments: message.attachments.clone(),
                mentions: message.mentions.clone(),
                desired_runtime: Some(message.desired_runtime.clone()),
            }
        };
        self.sidebar_store.enqueue_mutation(
            &runtime_id,
            PendingRemoteSidebarMutation {
                mutation,
                authority_key,
                local_created_folder_id: None,
                local_created_group_id: None,
                local_enqueued_message_id: Some(message.id),
            },
        );
        self.drain_runtime_sidebar_mutations(runtime_id, cx);
    }

    pub(in crate::app) fn sync_unsynced_remote_composer_queue_messages(
        &mut self,
        cx: &mut Context<Self>,
    ) {
        let Some(runtime_id) = self.active_remote_runtime_id() else {
            return;
        };
        if self.sidebar_store.queue_sync_disabled(&runtime_id) {
            return;
        }
        let pending_new_session_id = self
            .pending_new_session
            .as_ref()
            .map(|pending| &pending.session_id);
        let already_pending = self.sidebar_store.pending_enqueued_message_ids(&runtime_id);
        let unsynced: Vec<ComposerQueueMessage> = self
            .composer_queue
            .iter()
            .filter(|message| {
                pending_new_session_id != Some(&message.session_id)
                    && !self
                        .composer_queue_synced_remote_message_ids
                        .contains(&message.id)
                    && !already_pending.contains(&message.id)
            })
            .cloned()
            .collect();
        for message in unsynced {
            self.enqueue_remote_composer_queue_message(&message, cx);
        }
    }

    pub(in crate::app) fn apply_remote_sidebar_organization_snapshot(
        &mut self,
        snapshot: &vibex_core::RemoteSidebarOrganizationSnapshot,
    ) {
        let view = SidebarOrganizationView::from_remote(snapshot);
        self.ingest_remote_side_chat_metadata(&view.side_chat_session_ids, &view.side_chat_parents);
        // Hydrate the remote pre-send queue even when the remote sidebar has no
        // custom folders or ordering yet, so switching away and back always
        // restores queued messages from the remote authority.
        self.apply_remote_composer_queue_snapshot(&view);
        let runtime_id = self.active_sidebar_runtime_id();
        self.sidebar_store
            .set_organization_revision(&runtime_id, Some(snapshot.revision));
        self.ui_state.sidebar.organization = merge_remote_sidebar_organization_state(
            &self.ui_state.sidebar.organization,
            &view.organization,
        );
        let reapplied_pending_filing = self.reapply_pending_remote_new_session_filings(&runtime_id);
        self.ui_state.sidebar.project_order = view.project_order;
        self.ui_state.sidebar.workspace_order = view.workspace_order;
        self.ui_state.sidebar.collapsed_project_ids = view.collapsed_project_ids.clone();
        self.sidebar_state.collapsed_ids = view.collapsed_project_ids;
        self.ui_state.sidebar.collapsed_workspace_ids = view.collapsed_workspace_ids;
        self.ui_state.sidebar.pinned_session_ids = view.pinned_session_ids.clone();
        self.sidebar_state.pinned_ids = view.pinned_session_ids;
        self.ui_state.sidebar.session_order = view.session_order.clone();
        self.sidebar_state.row_order = view.session_order;
        self.ui_state.sidebar.session_order_anchored_at_ms = view.session_order_anchored_at_ms;
        self.ui_state.sidebar.project_appearances = view.project_appearances;
        self.ui_state.sidebar.worktree_titles = view.worktree_titles;
        self.ui_state.sidebar.project_location_preferences = view.project_location_preferences;
        if snapshot.bot_sidebar_synced {
            let active_authority = self.ui_state.sidebar.active_authority().to_string();
            let bot_pinned_keys = view.bot_pinned_keys.clone();
            let bot_custom_groups = view.bot_custom_groups.clone();
            let bot_group_assignments = view.bot_group_assignments.clone();
            let bot_tags = view.bot_tags.clone();
            self.ui_state
                .bot_sidebar
                .mutate_state_for(&active_authority, |bot_state| {
                    bot_state.pinned_keys = bot_pinned_keys;
                    bot_state.groups = bot_custom_groups;
                    bot_state.bot_group_assignments = bot_group_assignments;
                    bot_state.bot_tags = bot_tags;
                });
        }
        let actively_viewed = self
            .actively_viewed_project_session_id()
            .map(|id| id.as_str().to_string());
        self.unread_agent_completion_session_ids = view
            .unread_session_ids
            .into_iter()
            .filter(|session_id| {
                if actively_viewed.as_deref() == Some(session_id.as_str()) {
                    return false;
                }
                if let Ok(parsed) = VibexSessionId::parse(session_id.as_str())
                    && self.is_bot_session(&parsed)
                {
                    return false;
                }
                self.registered_session(session_id.as_str())
                    .is_none_or(|session| {
                        !session_display_state_suppresses_unread(
                            self.sidebar_session_row_state(session),
                        )
                    })
            })
            .collect();
        self.unread_agent_message_counts.retain(|session_id, _| {
            self.unread_agent_completion_session_ids
                .contains(session_id)
        });
        for session_id in &self.unread_agent_completion_session_ids {
            self.unread_agent_message_counts
                .entry(session_id.clone())
                .or_insert(1);
        }
        // `hierarchy_mode` and `session_sort` are global shell preferences and
        // stay controlled by this Desktop shell.
        let mut mirror_snapshot = if reapplied_pending_filing {
            let active_authority = self.ui_state.sidebar.active_authority().to_string();
            self.sidebar_organization_view_for(&active_authority)
                .to_remote()
        } else {
            snapshot.clone()
        };
        if let Some(active) = actively_viewed.as_deref() {
            mirror_snapshot
                .unread_session_ids
                .retain(|session_id| session_id != active);
        }
        self.sidebar_mirrors
            .update_organization(&runtime_id, mirror_snapshot);
        self.invalidate_sidebar_projection_cache();
        self.queue_agent_ui_state();
    }

    pub(in crate::app) fn sync_remote_sessions_unread(
        &mut self,
        session_ids: Vec<String>,
        unread: bool,
        cx: &mut Context<Self>,
    ) {
        if self.remote_client.is_none() || session_ids.is_empty() {
            return;
        }
        self.enqueue_remote_sidebar_mutation(
            vibex_core::RemoteSidebarOrganizationMutation::SetSessionsUnread {
                session_ids,
                unread,
            },
            cx,
        );
    }

    pub(in crate::app) fn acknowledge_remote_actively_viewed_unread(
        &mut self,
        snapshot: &vibex_core::RemoteSidebarOrganizationSnapshot,
        cx: &mut Context<Self>,
    ) {
        if self.remote_client.is_none() {
            return;
        }
        let Some(active) = self
            .actively_viewed_project_session_id()
            .map(|id| id.as_str().to_string())
        else {
            return;
        };
        if snapshot
            .unread_session_ids
            .iter()
            .any(|session_id| session_id == &active)
        {
            self.sync_remote_sessions_unread(vec![active], false, cx);
        }
    }

    pub(in crate::app) fn apply_parked_remote_sidebar_organization_snapshot(
        &mut self,
        runtime_id: &str,
        authority: &str,
        snapshot: &vibex_core::RemoteSidebarOrganizationSnapshot,
    ) {
        let view = SidebarOrganizationView::from_remote(snapshot);
        self.sidebar_store
            .set_organization_revision(runtime_id, Some(snapshot.revision));
        self.ui_state
            .sidebar
            .mutate_arrangement_for(authority, |arrangement| {
                arrangement.organization = merge_remote_sidebar_organization_state(
                    &arrangement.organization,
                    &view.organization,
                );
                arrangement.project_order = view.project_order.clone();
                arrangement.workspace_order = view.workspace_order.clone();
                arrangement.collapsed_project_ids = view.collapsed_project_ids.clone();
                arrangement.collapsed_workspace_ids = view.collapsed_workspace_ids.clone();
                arrangement.pinned_session_ids = view.pinned_session_ids.clone();
                arrangement.session_order = view.session_order.clone();
                arrangement.session_order_anchored_at_ms = view.session_order_anchored_at_ms;
                arrangement.project_appearances = view.project_appearances.clone();
                arrangement.worktree_titles = view.worktree_titles.clone();
                arrangement.project_location_preferences =
                    view.project_location_preferences.clone();
            });
        if snapshot.bot_sidebar_synced {
            let bot_pinned_keys = view.bot_pinned_keys.clone();
            let bot_custom_groups = view.bot_custom_groups.clone();
            let bot_group_assignments = view.bot_group_assignments.clone();
            let bot_tags = view.bot_tags.clone();
            self.ui_state
                .bot_sidebar
                .mutate_state_for(authority, |bot_state| {
                    bot_state.pinned_keys = bot_pinned_keys;
                    bot_state.groups = bot_custom_groups;
                    bot_state.bot_group_assignments = bot_group_assignments;
                    bot_state.bot_tags = bot_tags;
                });
        }
        self.sidebar_mirrors
            .update_organization(runtime_id, snapshot.clone());
        self.sidebar_store.invalidate_projection(runtime_id);
        self.queue_agent_ui_state();
    }

    pub(in crate::app) fn active_remote_runtime_id(&self) -> Option<String> {
        self.remote_client
            .as_ref()
            .map(|client| client.runtime_id.clone())
    }

    pub(in crate::app) fn active_sidebar_runtime_id(&self) -> String {
        self.active_remote_runtime_id()
            .unwrap_or_else(|| self.runtime_registry.active_runtime_id().to_string())
    }

    pub(in crate::app) fn sidebar_authority_for_runtime(&self, runtime_id: &str) -> String {
        if runtime_id == LOCAL_RUNTIME_ID {
            return SidebarUiState::LOCAL_AUTHORITY.to_string();
        }
        if let Some(client) = self.runtime_pool.online_client(runtime_id) {
            return remote_authority_key(&client.credential);
        }
        if let Some(client) = self
            .remote_client
            .as_ref()
            .filter(|client| client.runtime_id == runtime_id)
        {
            return remote_authority_key(&client.credential);
        }
        if let Some(runtime) = self.runtime_registry.remote(runtime_id) {
            return remote_authority_key(&runtime.credential);
        }
        format!("server:{runtime_id}")
    }

    pub(in crate::app) fn sidebar_mutation_backend_for_runtime(
        &self,
        runtime_id: &str,
    ) -> Option<BackendFacade> {
        self.backend_facade_for_runtime(runtime_id).or_else(|| {
            self.remote_client
                .as_ref()
                .filter(|client| client.runtime_id == runtime_id)
                .and_then(|_| self.backend.clone())
        })
    }

    pub(in crate::app) fn sidebar_organization_view_for_runtime(
        &self,
        runtime_id: &str,
    ) -> SidebarOrganizationView {
        let authority = self.sidebar_authority_for_runtime(runtime_id);
        if self.ui_state.sidebar.active_authority() == authority {
            let mut live = self.sidebar_organization_view();
            if !self.sessions_loaded
                && let Some(remote_org) = self
                    .sidebar_mirrors
                    .get(runtime_id)
                    .and_then(|mirror| mirror.organization.as_ref())
            {
                let live_unseeded = live.organization == SidebarOrganizationState::default()
                    && live.collapsed_project_ids.is_empty()
                    && live.collapsed_workspace_ids.is_empty()
                    && live.pinned_session_ids.is_empty()
                    && live.session_order.is_empty()
                    && live.project_order.is_empty()
                    && live.workspace_order.is_empty()
                    && live.project_appearances.is_empty()
                    && live.worktree_titles.is_empty()
                    && live.project_location_preferences.is_empty();
                let mut mirrored = SidebarOrganizationView::from_remote(remote_org);
                if live_unseeded {
                    mirrored.hierarchy_mode = self.ui_state.sidebar.hierarchy_mode;
                    return mirrored;
                }
                if live.unread_session_ids.is_empty() {
                    live.unread_session_ids = mirrored.unread_session_ids;
                }
            }
            return live;
        }
        let mirror = self.sidebar_mirrors.get(runtime_id);
        let mirror_has_live_org =
            mirror.is_some_and(|entry| entry.is_live && entry.organization.is_some());
        let mut view = mirror
            .and_then(|entry| entry.organization.as_ref())
            .map(SidebarOrganizationView::from_remote)
            .unwrap_or_default();
        if let Some(parked) = self.ui_state.sidebar.authority_arrangements.get(&authority) {
            view.organization = parked.organization.clone();
            view.collapsed_project_ids = parked.collapsed_project_ids.clone();
            view.collapsed_workspace_ids = parked.collapsed_workspace_ids.clone();
            view.pinned_session_ids = parked.pinned_session_ids.clone();
            view.session_order = parked.session_order.clone();
            view.session_order_anchored_at_ms = parked.session_order_anchored_at_ms;
            view.project_order = parked.project_order.clone();
            view.workspace_order = parked.workspace_order.clone();
            view.project_appearances = parked.project_appearances.clone();
            view.worktree_titles = parked.worktree_titles.clone();
            view.project_location_preferences = parked.project_location_preferences.clone();
        }
        if let Some(parked_unread) = self.parked_unread_states.get(&authority)
            && (authority == SidebarUiState::LOCAL_AUTHORITY
                || (!mirror_has_live_org && view.unread_session_ids.is_empty()))
        {
            view.unread_session_ids = parked_unread.session_ids.clone();
        }
        view.hierarchy_mode = self.ui_state.sidebar.hierarchy_mode;
        view
    }

    /// Borrows the runtime's `SidebarOrganizationState` without deep-cloning
    /// or re-hashing the full `SidebarOrganizationView`. Used by drag-move
    /// target validation so hovering rows never allocates or hashes the entire
    /// sidebar snapshot.
    pub(in crate::app) fn sidebar_organization_state_for_runtime(
        &self,
        runtime_id: &str,
    ) -> std::borrow::Cow<'_, SidebarOrganizationState> {
        let authority = self.sidebar_authority_for_runtime(runtime_id);
        if self.ui_state.sidebar.active_authority() == authority {
            if !self.sessions_loaded
                && let Some(remote_org) = self
                    .sidebar_mirrors
                    .get(runtime_id)
                    .and_then(|mirror| mirror.organization.as_ref())
            {
                let live_unseeded = self.ui_state.sidebar.organization
                    == SidebarOrganizationState::default()
                    && self.sidebar_state.collapsed_ids.is_empty()
                    && self.ui_state.sidebar.collapsed_workspace_ids.is_empty()
                    && self.sidebar_state.pinned_ids.is_empty()
                    && self.sidebar_state.row_order.is_empty()
                    && self.ui_state.sidebar.project_order.is_empty()
                    && self.ui_state.sidebar.workspace_order.is_empty()
                    && self.ui_state.sidebar.project_appearances.is_empty()
                    && self.ui_state.sidebar.worktree_titles.is_empty()
                    && self
                        .ui_state
                        .sidebar
                        .project_location_preferences
                        .is_empty();
                if live_unseeded {
                    return std::borrow::Cow::Owned(
                        SidebarOrganizationView::from_remote(remote_org).organization,
                    );
                }
            }
            return std::borrow::Cow::Borrowed(&self.ui_state.sidebar.organization);
        }
        if let Some(parked) = self.ui_state.sidebar.authority_arrangements.get(&authority) {
            return std::borrow::Cow::Borrowed(&parked.organization);
        }
        if let Some(remote_org) = self
            .sidebar_mirrors
            .get(runtime_id)
            .and_then(|mirror| mirror.organization.as_ref())
        {
            return std::borrow::Cow::Owned(
                SidebarOrganizationView::from_remote(remote_org).organization,
            );
        }
        std::borrow::Cow::Owned(SidebarOrganizationState::default())
    }

    pub(in crate::app) fn sidebar_runtime_render_context(
        &self,
        runtime_id: &str,
        is_focal: bool,
        editable: bool,
    ) -> Rc<SidebarRuntimeRenderContext> {
        let authority_key = self.sidebar_authority_for_runtime(runtime_id);
        let org_view = self.sidebar_organization_view_for_runtime(runtime_id);
        Rc::new(SidebarRuntimeRenderContext {
            runtime_id: runtime_id.to_string(),
            authority_key,
            is_focal,
            editable,
            org_view,
        })
    }

    pub(in crate::app) fn sidebar_rename_runtime_id(&self) -> String {
        self.sidebar_rename_runtime_id
            .clone()
            .unwrap_or_else(|| self.active_sidebar_runtime_id())
    }

    pub(in crate::app) fn sidebar_rename_runtime_matches(&self, runtime_id: &str) -> bool {
        match self.sidebar_rename_runtime_id.as_deref() {
            Some(target_rt) => target_rt == runtime_id,
            None => self.active_sidebar_runtime_id() == runtime_id,
        }
    }

    pub(in crate::app) fn sidebar_context_menu_runtime_matches(&self, runtime_id: &str) -> bool {
        match self.sidebar_context_menu_runtime_id.as_deref() {
            Some(target_rt) => target_rt == runtime_id,
            None => self.active_sidebar_runtime_id() == runtime_id,
        }
    }

    pub(in crate::app) fn sidebar_project_appearance_popover_matches(
        &self,
        runtime_id: &str,
        project_id: &str,
    ) -> bool {
        self.sidebar_project_appearance_popover.as_deref() == Some(project_id)
            && match self
                .sidebar_project_appearance_popover_runtime_id
                .as_deref()
            {
                Some(target_rt) => target_rt == runtime_id,
                None => self.active_sidebar_runtime_id() == runtime_id,
            }
    }

    pub(in crate::app) fn is_focal_sidebar_runtime(&self, runtime_id: &str) -> bool {
        runtime_id == self.active_sidebar_runtime_id()
            && self.ui_state.sidebar.active_authority()
                == self.sidebar_authority_for_runtime(runtime_id)
    }

    pub(in crate::app) fn sidebar_session_projects_for_runtime(
        &self,
        runtime_id: &str,
    ) -> BTreeMap<String, String> {
        if self.is_focal_sidebar_runtime(runtime_id) {
            return self.sidebar_session_projects();
        }
        self.sidebar_mirrors
            .get(runtime_id)
            .map(|mirror| {
                mirror
                    .sessions
                    .iter()
                    .map(|session| {
                        (
                            session.id.as_str().to_string(),
                            session.project_id.as_str().to_string(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    pub(in crate::app) fn sidebar_session_workspaces_for_runtime(
        &self,
        runtime_id: &str,
    ) -> BTreeMap<String, String> {
        if self.is_focal_sidebar_runtime(runtime_id) {
            return self.sidebar_session_workspaces();
        }
        self.sidebar_mirrors
            .get(runtime_id)
            .map(|mirror| {
                mirror
                    .sessions
                    .iter()
                    .map(|session| {
                        (
                            session.id.as_str().to_string(),
                            session.workspace_id.as_str().to_string(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    pub(in crate::app) fn apply_local_collapse_mutation_if_offline(
        &mut self,
        runtime_id: &str,
        mutation: vibex_core::RemoteSidebarOrganizationMutation,
        cx: &mut Context<Self>,
    ) {
        if self
            .enqueue_sidebar_mutation_for_runtime(runtime_id, mutation.clone(), cx)
            .is_err()
        {
            let authority = self.sidebar_authority_for_runtime(runtime_id);
            let _ = self.apply_sidebar_organization_mutation_to_authority(
                runtime_id, &authority, &mutation, "", "", cx,
            );
            cx.notify();
        }
    }

    pub(in crate::app) fn sidebar_selected_tab_runtime_id(&self) -> Option<String> {
        let visible_ids = self.visible_aggregated_runtime_ids();
        if visible_ids.is_empty() {
            return None;
        }
        let active_id = self.active_sidebar_runtime_id();
        self.sidebar_multi_instance_selected_tab_id
            .as_ref()
            .filter(|id| visible_ids.iter().any(|candidate| candidate == *id))
            .cloned()
            .or_else(|| {
                visible_ids
                    .iter()
                    .find(|candidate| **candidate == active_id)
                    .cloned()
            })
            .or_else(|| visible_ids.first().cloned())
    }

    pub(in crate::app) fn sidebar_toolbar_target_runtime_id(&self) -> Option<String> {
        if !self.ui_state.sidebar.runtime_scope.is_aggregated() {
            Some(self.active_sidebar_runtime_id())
        } else if self.ui_state.sidebar.multi_instance_layout.is_tabs() {
            self.sidebar_selected_tab_runtime_id()
        } else {
            None
        }
    }

    pub(in crate::app) fn sidebar_runtime_uses_focal_live(&self, runtime_id: &str) -> bool {
        self.is_focal_sidebar_runtime(runtime_id)
            && (self.sessions_loaded || self.sidebar_mirrors.get(runtime_id).is_none())
    }

    pub(in crate::app) fn sidebar_runtime_is_editable(&self, runtime_id: &str) -> bool {
        runtime_id == LOCAL_RUNTIME_ID
            || self.sidebar_runtime_uses_focal_live(runtime_id)
            || self.is_runtime_online(runtime_id)
    }

    pub(super) fn sidebar_runtime_display_label(&self, runtime_id: &str) -> String {
        if runtime_id == LOCAL_RUNTIME_ID {
            self.local_runtime_label()
        } else {
            self.runtime_registry
                .remote(runtime_id)
                .map(RegisteredRuntime::display_label)
                .unwrap_or_else(|| runtime_id.to_string())
        }
    }

    pub(in crate::app) fn sidebar_runtime_project_ids(&self, runtime_id: &str) -> BTreeSet<String> {
        if self.sidebar_runtime_uses_focal_live(runtime_id) {
            self.workspaces
                .iter()
                .filter(|(_, ws)| !self.is_bot_home_workspace_record(ws))
                .map(|(project, _)| project.id.as_str().to_string())
                .collect()
        } else {
            self.sidebar_mirrors
                .get(runtime_id)
                .map(|mirror| {
                    mirror
                        .projects
                        .iter()
                        .map(|project| project.id.as_str().to_string())
                        .collect()
                })
                .unwrap_or_default()
        }
    }

    pub(in crate::app) fn sidebar_runtime_has_projects(&self, runtime_id: &str) -> bool {
        !self.sidebar_runtime_project_ids(runtime_id).is_empty()
    }

    pub(in crate::app) fn sidebar_runtime_has_sessions(&self, runtime_id: &str) -> bool {
        if self.sidebar_runtime_uses_focal_live(runtime_id) {
            !self.sessions.is_empty()
        } else {
            self.sidebar_mirrors
                .get(runtime_id)
                .is_some_and(|mirror| !mirror.sessions.is_empty())
        }
    }

    pub(in crate::app) fn sidebar_collapse_restore_active_for_runtime(
        &self,
        runtime_id: &str,
    ) -> bool {
        if self.is_focal_sidebar_runtime(runtime_id) {
            self.collapsed_project_restore.is_some()
        } else {
            self.collapsed_project_restore_by_runtime
                .contains_key(runtime_id)
        }
    }

    pub(in crate::app) fn sidebar_toolbar_collapse_is_restore(&self) -> bool {
        match self.sidebar_toolbar_target_runtime_id() {
            Some(runtime_id) => self.sidebar_collapse_restore_active_for_runtime(&runtime_id),
            None => self
                .visible_aggregated_runtime_ids()
                .iter()
                .any(|runtime_id| self.sidebar_collapse_restore_active_for_runtime(runtime_id)),
        }
    }

    pub(in crate::app) fn sidebar_toolbar_has_collapsible_projects(&self) -> bool {
        match self.sidebar_toolbar_target_runtime_id() {
            Some(runtime_id) => self.sidebar_runtime_has_projects(&runtime_id),
            None => self
                .visible_aggregated_runtime_ids()
                .iter()
                .any(|runtime_id| self.sidebar_runtime_has_projects(runtime_id)),
        }
    }

    pub(in crate::app) fn sidebar_batch_runtime_id(&self) -> String {
        self.sidebar_batch_runtime_id
            .clone()
            .or_else(|| self.sidebar_toolbar_target_runtime_id())
            .unwrap_or_else(|| self.active_sidebar_runtime_id())
    }

    pub(in crate::app) fn sidebar_batch_runtime_matches(&self, runtime_id: &str) -> bool {
        self.sidebar_batch_mode
            && self
                .sidebar_batch_runtime_id
                .as_deref()
                .is_some_and(|batch_rt| batch_rt == runtime_id)
    }

    pub(in crate::app) fn sidebar_row_shows_batch_checkbox(
        &self,
        runtime_id: &str,
        editable: bool,
    ) -> bool {
        if !self.sidebar_batch_mode || !editable {
            return false;
        }
        if self.ui_state.sidebar.runtime_scope.is_aggregated()
            && !self.ui_state.sidebar.multi_instance_layout.is_tabs()
        {
            true
        } else {
            self.sidebar_toolbar_target_runtime_id().as_deref() == Some(runtime_id)
        }
    }

    pub(in crate::app) fn exit_sidebar_batch_mode(&mut self) {
        self.sidebar_batch_mode = false;
        self.sidebar_batch_runtime_id = None;
        self.sidebar_state.clear_selection();
    }

    pub(in crate::app) fn sync_sidebar_batch_mode_on_tab_change(
        &mut self,
        target_runtime_id: &str,
    ) {
        if !self.sidebar_batch_mode {
            return;
        }
        if self.sidebar_batch_runtime_id.as_deref() == Some(target_runtime_id) {
            return;
        }
        self.sidebar_state.clear_selection();
        if self.sidebar_runtime_is_editable(target_runtime_id) {
            self.sidebar_batch_runtime_id = Some(target_runtime_id.to_string());
        } else {
            self.sidebar_batch_mode = false;
            self.sidebar_batch_runtime_id = None;
        }
    }

    pub(in crate::app) fn toggle_sidebar_project_for_runtime(
        &mut self,
        runtime_id: &str,
        project_id: &str,
        cx: &mut Context<Self>,
    ) {
        if runtime_id == self.active_sidebar_runtime_id() {
            self.toggle_sidebar_project(project_id, cx);
            return;
        }
        let view = self.sidebar_organization_view_for_runtime(runtime_id);
        let collapsed = !view.collapsed_project_ids.contains(project_id);
        self.collapsed_project_restore_by_runtime.remove(runtime_id);
        self.apply_local_collapse_mutation_if_offline(
            runtime_id,
            vibex_core::RemoteSidebarOrganizationMutation::SetProjectCollapsed {
                project_id: project_id.to_string(),
                collapsed,
            },
            cx,
        );
    }

    pub(in crate::app) fn activate_and_toggle_sidebar_workspace_for_runtime(
        &mut self,
        runtime_id: &str,
        workspace: WorkspaceRecord,
        cx: &mut Context<Self>,
    ) {
        if runtime_id == self.active_sidebar_runtime_id() {
            self.activate_and_toggle_sidebar_workspace(workspace, cx);
            return;
        }
        let workspace_id = workspace.id.as_str().to_string();
        let project_id = workspace.project_id.as_str().to_string();
        let view = self.sidebar_organization_view_for_runtime(runtime_id);
        let was_collapsed = view.collapsed_workspace_ids.contains(&workspace_id);
        if was_collapsed {
            let sibling_ids = self
                .sidebar_mirrors
                .get(runtime_id)
                .map(|mirror| {
                    mirror
                        .workspaces
                        .iter()
                        .filter(|ws| {
                            ws.project_id.as_str() == project_id && ws.id.as_str() != workspace_id
                        })
                        .map(|ws| ws.id.as_str().to_string())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            for sibling_id in sibling_ids {
                if !view.collapsed_workspace_ids.contains(&sibling_id) {
                    self.apply_local_collapse_mutation_if_offline(
                        runtime_id,
                        vibex_core::RemoteSidebarOrganizationMutation::SetWorkspaceCollapsed {
                            workspace_id: sibling_id,
                            collapsed: true,
                        },
                        cx,
                    );
                }
            }
            self.apply_local_collapse_mutation_if_offline(
                runtime_id,
                vibex_core::RemoteSidebarOrganizationMutation::SetWorkspaceCollapsed {
                    workspace_id,
                    collapsed: false,
                },
                cx,
            );
        } else {
            self.apply_local_collapse_mutation_if_offline(
                runtime_id,
                vibex_core::RemoteSidebarOrganizationMutation::SetWorkspaceCollapsed {
                    workspace_id,
                    collapsed: true,
                },
                cx,
            );
        }
    }

    pub(in crate::app) fn toggle_sidebar_folder_for_runtime(
        &mut self,
        runtime_id: &str,
        folder_id: &str,
        cx: &mut Context<Self>,
    ) {
        if runtime_id == self.active_sidebar_runtime_id() {
            self.toggle_sidebar_folder(folder_id, cx);
            return;
        }
        let view = self.sidebar_organization_view_for_runtime(runtime_id);
        let collapsed = !view.organization.collapsed_folder_ids.contains(folder_id);
        self.apply_local_collapse_mutation_if_offline(
            runtime_id,
            vibex_core::RemoteSidebarOrganizationMutation::SetFolderCollapsed {
                folder_id: folder_id.to_string(),
                collapsed,
            },
            cx,
        );
    }

    pub(in crate::app) fn toggle_sidebar_group_for_runtime(
        &mut self,
        runtime_id: &str,
        group_id: &str,
        cx: &mut Context<Self>,
    ) {
        if runtime_id == self.active_sidebar_runtime_id() {
            self.toggle_sidebar_group(group_id, cx);
            return;
        }
        let view = self.sidebar_organization_view_for_runtime(runtime_id);
        let collapsed = !view.organization.group_is_collapsed(group_id);
        self.apply_local_collapse_mutation_if_offline(
            runtime_id,
            vibex_core::RemoteSidebarOrganizationMutation::SetGroupCollapsed {
                group_id: group_id.to_string(),
                collapsed,
            },
            cx,
        );
    }

    pub(in crate::app) fn begin_sidebar_rename_for_runtime(
        &mut self,
        runtime_id: String,
        session_id: VibexSessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if runtime_id == self.active_sidebar_runtime_id() {
            self.begin_sidebar_rename(session_id, window, cx);
            return;
        }
        let Some(title) = self.sidebar_mirrors.get(&runtime_id).and_then(|mirror| {
            mirror
                .sessions
                .iter()
                .find(|session| session.id == session_id)
                .map(|session| session.title.clone())
        }) else {
            return;
        };
        self.retain_sidebar_hover_preview();
        self.sidebar_rename_runtime_id = Some(runtime_id);
        self.sidebar_rename_target = Some(SidebarRenameTarget::Session(session_id));
        self.sidebar_rename_error = None;
        self.sidebar_rename_input.update(cx, |input, cx| {
            input.set_value(title.clone(), window, cx);
            input.set_selected_range(0..title.len(), cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    pub(in crate::app) fn begin_sidebar_folder_rename_for_runtime(
        &mut self,
        runtime_id: String,
        folder_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if runtime_id == self.active_sidebar_runtime_id() {
            self.begin_sidebar_folder_rename(folder_id, window, cx);
            return;
        }
        let view = self.sidebar_organization_view_for_runtime(&runtime_id);
        let Some(name) = view
            .organization
            .folder(&folder_id)
            .map(|folder| folder.name.clone())
        else {
            return;
        };
        self.retain_sidebar_hover_preview();
        self.sidebar_rename_runtime_id = Some(runtime_id);
        self.sidebar_rename_target = Some(SidebarRenameTarget::Folder(folder_id));
        self.sidebar_rename_error = None;
        self.sidebar_rename_input.update(cx, |input, cx| {
            input.set_value(name.clone(), window, cx);
            input.set_selected_range(0..name.len(), cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    pub(in crate::app) fn begin_sidebar_project_rename_for_runtime(
        &mut self,
        runtime_id: String,
        project_id: ProjectId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if runtime_id == self.active_sidebar_runtime_id() {
            self.begin_sidebar_project_rename(project_id, window, cx);
            return;
        }
        let Some(name) = self.sidebar_mirrors.get(&runtime_id).and_then(|mirror| {
            mirror
                .projects
                .iter()
                .find(|project| project.id == project_id)
                .map(|project| project.name.clone())
        }) else {
            return;
        };
        self.retain_sidebar_hover_preview();
        self.sidebar_rename_runtime_id = Some(runtime_id);
        self.sidebar_rename_target = Some(SidebarRenameTarget::Project(project_id));
        self.sidebar_rename_error = None;
        self.sidebar_rename_input.update(cx, |input, cx| {
            input.set_value(name.clone(), window, cx);
            input.set_selected_range(0..name.len(), cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    pub(in crate::app) fn begin_sidebar_group_rename_for_runtime(
        &mut self,
        runtime_id: String,
        group_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if runtime_id == self.active_sidebar_runtime_id() {
            self.begin_sidebar_group_rename(group_id, window, cx);
            return;
        }
        let view = self.sidebar_organization_view_for_runtime(&runtime_id);
        let Some(name) = view
            .organization
            .group(&group_id)
            .map(|group| group.name.clone())
        else {
            return;
        };
        self.retain_sidebar_hover_preview();
        self.sidebar_rename_runtime_id = Some(runtime_id);
        self.sidebar_rename_target = Some(SidebarRenameTarget::Group(group_id));
        self.sidebar_rename_error = None;
        self.sidebar_rename_input.update(cx, |input, cx| {
            input.set_value(name.clone(), window, cx);
            input.set_selected_range(0..name.len(), cx);
            input.focus(window, cx);
        });
        cx.notify();
    }
}
