use super::*;

pub(in crate::app) struct FoundationSettings {
    pub(in crate::app) workbench: WeakEntity<VibexWorkbench>,
    pub(in crate::app) focus_handle: FocusHandle,
    /// The runtime home a stored background image resolves against, for the
    /// appearance page's preview. Held here rather than read back from the
    /// workbench because the page renders inside the workbench's own update.
    pub(in crate::app) home_dir: Option<PathBuf>,
    pub(in crate::app) font_families: Arc<[String]>,
    pub(in crate::app) available_shells: Arc<[(String, String)]>,
    pub(in crate::app) host_catalogs_loaded: bool,
    pub(in crate::app) theme_palette_cards: Arc<[ThemePaletteCardSnapshot]>,
    pub(in crate::app) nsh_host: Option<SettingsNshHostState>,
    pub(in crate::app) closing_dialog: bool,
    pub(in crate::app) open_seq: u64,
    pub(in crate::app) focus_search_seq: u64,
    pub(in crate::app) scroll_to_target: Option<(u64, String)>,
    pub(in crate::app) scroll_target_seq: u64,
    pub(in crate::app) browser_import_close_seq: u64,
    pub(in crate::app) shortcuts_modal_close_seq: u64,
    pub(in crate::app) connections_wsl_dialog_close_seq: u64,
    pub(in crate::app) connections_pairing_dialog_close_seq: u64,
    /// The in-flight custom-proxy connection test, if any. Holding it keeps the
    /// button in its loading state and blocks a second attempt.
    pub(in crate::app) proxy_test_task: Option<Task<()>>,
    pub(in crate::app) storage_usage_state: SettingsStorageUsageState,
    pub(in crate::app) storage_usage_task: Option<Task<()>>,
    /// Where same-machine client access stands, for the General page.
    pub(in crate::app) local_clients_status: LocalClientsSettingsState,
    /// The read or the write of that listener in flight.
    pub(in crate::app) local_clients_task: Option<Task<()>>,
    /// Global Model Gateway `User-Agent` mode loaded for the General page.
    pub(in crate::app) gateway_user_agent_mode: Option<vibex_core::GatewayUserAgentMode>,
    /// In-flight read or update of the Model Gateway `User-Agent` mode.
    pub(in crate::app) gateway_user_agent_task: Option<Task<()>>,
    /// The Compute workers page: workers, jobs, receipts, and its tasks.
    pub(in crate::app) compute_workers: app_compute_workers::ComputeWorkersHost,
    /// The Phone control page: paired phones, live presence, and allowlist tasks.
    pub(in crate::app) phone_devices: app_phone_devices::PhoneDevicesHost,
    pub(in crate::app) storage_cleanup_task: Option<Task<()>>,
    /// Where the host's browser profiles stand for the import dialog.
    pub(in crate::app) browser_profile_sources: SettingsBrowserProfileSources,
    pub(in crate::app) browser_profile_scan_task: Option<Task<()>>,
    pub(in crate::app) browser_import_task: Option<Task<()>>,
    pub(in crate::app) browser_clear_task: Option<Task<()>>,
    /// Why the shortcut dialog rejected the chord the user typed.
    pub(in crate::app) shortcut_note: Option<String>,
    /// Profiles loaded when Connections is activated.
    pub(in crate::app) connections_profiles: Vec<SshConnectionProfile>,
    /// Saved WSL connections, loaded from their own store beside the SSH list.
    pub(in crate::app) connections_wsl_profiles: Vec<WslConnectionProfile>,
    /// Registry runtimes paired directly from a link or code.
    pub(in crate::app) connections_direct_runtimes: Vec<RegisteredRuntime>,
    /// The active provisioning snapshot/error mirrored from the workbench.
    pub(in crate::app) connections_snapshot: Option<ProvisioningSnapshot>,
    pub(in crate::app) connections_error: Option<String>,
    /// Live reachability per saved connection, mirrored from the workbench.
    pub(in crate::app) connections_live_status: BTreeMap<String, ConnectionRowStatus>,
    /// Mirrored in-page instance target picker state for InstanceScoped Settings pages.
    #[allow(dead_code)]
    pub(in crate::app) instance_scope_picker: InstanceScopePickerSnapshot,
    /// Active SSH runtime upgrade or uninstall status `(profile_id, label)`
    /// mirrored from the workbench so the row shows live progress and guards
    /// maintenance actions while running.
    pub(in crate::app) connections_ssh_operation: Option<(String, String)>,
    /// The provisioning attempt whose dialog is open, as `(profile id, attempt id)`.
    pub(in crate::app) connections_progress_target: Option<(String, u64)>,
    /// The attempt the reader closed while it was still running.
    pub(in crate::app) connections_progress_dismissed: Option<(String, u64)>,
    /// Whether the provisioning dialog is currently shown inside NSH.
    pub(in crate::app) connections_progress_open: bool,
    /// The WSL deployment mirrored from the workbench.
    pub(in crate::app) connections_wsl_progress: Option<WslProvisioningSnapshot>,
    /// The attempt the reader closed while it was still running.
    pub(in crate::app) connections_wsl_progress_dismissed: Option<u64>,
    /// Whether the WSL progress dialog is currently shown inside NSH.
    pub(in crate::app) connections_wsl_progress_open: bool,
    /// Hosts discovered from the user's OpenSSH config for the add panel.
    pub(in crate::app) connections_hosts: Vec<SshHostEntry>,
    pub(in crate::app) connections_host_warnings: Vec<String>,
    pub(in crate::app) connections_probe_state: ConnectionsProbeState,
    pub(in crate::app) connections_probe_task: Option<Task<()>>,
    pub(in crate::app) connections_log_view: Option<SshLogView>,
    pub(in crate::app) connections_log_task: Option<Task<()>>,
    pub(in crate::app) connections_wsl_open: bool,
    pub(in crate::app) connections_wsl_distros: Vec<String>,
    pub(in crate::app) connections_wsl_task: Option<Task<()>>,
    pub(in crate::app) connections_wsl_generation: u64,
    pub(in crate::app) connections_wsl_loading: bool,
    pub(in crate::app) connections_wsl_error: Option<String>,
    pub(in crate::app) connections_wsl_checking: bool,
    pub(in crate::app) connections_wsl_check_error: Option<String>,
    pub(in crate::app) connections_wsl_check_generation: u64,
    pub(in crate::app) connections_pairing_open: bool,
    pub(in crate::app) connections_pairing_busy: bool,
    pub(in crate::app) connections_pairing_error: Option<String>,
    pub(in crate::app) bootstrap_command:
        Option<crate::ssh_connection::bootstrap::BootstrapCommand>,
    pub(in crate::app) bootstrap_error: Option<String>,
    pub(in crate::app) active_section: SettingsSection,
    pub(in crate::app) operator_access: OperatorAccessController,
    pub(in crate::app) im_channels: ImChannelsController,
    /// Release notes selected for the About page, kept across frames.
    pub(in crate::app) about_notes: Option<AboutReleaseNotes>,
    pub(in crate::app) archived_preview: Option<ArchivedSessionPreviewState>,
    /// What the Helper AI page offers in its dropdowns, read from the runtime.
    pub(in crate::app) helper_ai_catalog: HelperAiCatalog,
    pub(in crate::app) helper_ai_catalog_task: Option<Task<()>>,
    /// The last Test button result.
    pub(in crate::app) helper_ai_test: HelperAiTestState,
    pub(in crate::app) helper_ai_test_task: Option<Task<()>>,
}

/// The Helper AI page's choices: the gateway's routable models and the saved
/// Providers with their models.
#[derive(Debug, Clone, Default)]
pub(in crate::app) struct HelperAiCatalog {
    pub(in crate::app) loaded: bool,
    /// Whether the saved Providers were read; `providers` is only
    /// authoritative when they were.
    pub(in crate::app) providers_loaded: bool,
    /// Whether local Agent snapshots were read; `agents` is only
    /// authoritative when they were.
    pub(in crate::app) agents_loaded: bool,
    pub(in crate::app) gateway_running: bool,
    pub(in crate::app) gateway_models: Vec<HelperAiGatewayModel>,
    pub(in crate::app) providers: Vec<HelperAiProviderChoice>,
    pub(in crate::app) agents: Vec<HelperAiAgentChoice>,
    pub(in crate::app) error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct HelperAiGatewayModel {
    /// The routable `group/<route>/<model>` id.
    pub(in crate::app) id: String,
    pub(in crate::app) label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct HelperAiProviderChoice {
    pub(in crate::app) id: String,
    pub(in crate::app) name: String,
    pub(in crate::app) models: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct HelperAiAgentChoice {
    pub(in crate::app) id: String,
    pub(in crate::app) label: String,
    pub(in crate::app) models: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) enum HelperAiTestState {
    Idle,
    Running,
    Passed(String),
    Failed(String),
}

/// Localized release-notes source currently shown on the About page.
pub(in crate::app) struct AboutReleaseNotes {
    pub(in crate::app) tag: String,
    pub(in crate::app) locale: locale::ResolvedLocale,
    pub(in crate::app) source: Arc<str>,
}

impl SettingsHostAccess for FoundationSettings {
    fn backend(&self, cx: &App) -> Option<BackendFacade> {
        self.workbench
            .read_with(cx, |workbench, _| workbench.config_target_backend_facade())
            .ok()
            .flatten()
    }

    fn notify_hint(
        &mut self,
        tone: NotificationType,
        message: String,
        copy_text: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if let Some(text) = copy_text {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
        let notice = match tone {
            NotificationType::Success => SettingsOperationNotice::success(message),
            NotificationType::Error => SettingsOperationNotice::error(message),
            NotificationType::Warning | NotificationType::Info => {
                SettingsOperationNotice::info(message)
            }
        };
        self.notify_settings_operation(notice, cx);
    }

    fn operator_access_mut(&mut self) -> &mut OperatorAccessController {
        &mut self.operator_access
    }

    fn im_channels_mut(&mut self) -> &mut ImChannelsController {
        &mut self.im_channels
    }
}

impl FoundationSettings {
    pub(in crate::app) fn new(
        workbench: WeakEntity<VibexWorkbench>,
        home_dir: Option<PathBuf>,
        _ui_state: &DesktopUiStateV1,
        _window: &mut Window,
        cx: &mut Context<VibexWorkbench>,
    ) -> Entity<Self> {
        let theme_palette_cards = build_theme_palette_cards();
        cx.new(|cx| Self {
            workbench,
            focus_handle: cx.focus_handle(),
            home_dir,
            font_families: Arc::from([]),
            available_shells: Arc::from([]),
            host_catalogs_loaded: false,
            theme_palette_cards,
            nsh_host: None,
            closing_dialog: false,
            open_seq: 0,
            focus_search_seq: 0,
            scroll_to_target: None,
            scroll_target_seq: 0,
            browser_import_close_seq: 0,
            shortcuts_modal_close_seq: 0,
            connections_wsl_dialog_close_seq: 0,
            connections_pairing_dialog_close_seq: 0,
            proxy_test_task: None,
            storage_usage_state: SettingsStorageUsageState::Unloaded,
            storage_usage_task: None,
            local_clients_status: LocalClientsSettingsState::Unloaded,
            local_clients_task: None,
            gateway_user_agent_mode: None,
            gateway_user_agent_task: None,
            compute_workers: Default::default(),
            phone_devices: Default::default(),
            storage_cleanup_task: None,
            browser_profile_sources: SettingsBrowserProfileSources::Unloaded,
            browser_profile_scan_task: None,
            browser_import_task: None,
            browser_clear_task: None,
            shortcut_note: None,
            connections_profiles: Vec::new(),
            connections_wsl_profiles: Vec::new(),
            connections_direct_runtimes: Vec::new(),
            connections_snapshot: None,
            connections_error: None,
            connections_live_status: BTreeMap::new(),
            instance_scope_picker: InstanceScopePickerSnapshot::default(),
            connections_ssh_operation: None,
            connections_progress_target: None,
            connections_progress_dismissed: None,
            connections_progress_open: false,
            connections_wsl_progress: None,
            connections_wsl_progress_dismissed: None,
            connections_wsl_progress_open: false,
            connections_hosts: Vec::new(),
            connections_host_warnings: Vec::new(),
            connections_probe_state: ConnectionsProbeState::Idle,
            connections_probe_task: None,
            connections_log_view: None,
            connections_log_task: None,
            connections_wsl_open: false,
            connections_wsl_distros: Vec::new(),
            connections_wsl_task: None,
            connections_wsl_generation: 0,
            connections_wsl_loading: false,
            connections_wsl_error: None,
            connections_wsl_checking: false,
            connections_wsl_check_error: None,
            connections_wsl_check_generation: 0,
            connections_pairing_open: false,
            connections_pairing_busy: false,
            connections_pairing_error: None,
            bootstrap_command: None,
            bootstrap_error: None,
            active_section: SettingsSection::General,
            operator_access: OperatorAccessController::default(),
            im_channels: ImChannelsController::default(),
            about_notes: None,
            archived_preview: None,
            helper_ai_catalog: HelperAiCatalog::default(),
            helper_ai_catalog_task: None,
            helper_ai_test: HelperAiTestState::Idle,
            helper_ai_test_task: None,
        })
    }

    pub(in crate::app) fn ensure_host_catalogs_loaded(&mut self, cx: &App) {
        if self.host_catalogs_loaded {
            return;
        }
        self.host_catalogs_loaded = true;
        self.font_families = Arc::from(crate::platform::system_font_families(cx));
        self.available_shells = Arc::from(available_shells());
    }

    pub(in crate::app) fn prepare_for_open(&mut self, cx: &mut Context<Self>) {
        self.closing_dialog = false;
        self.ensure_host_catalogs_loaded(cx);
        self.open_seq = self.open_seq.wrapping_add(1);
        self.shortcut_note = None;
        self.scroll_to_target = None;
        self.theme_palette_cards = build_theme_palette_cards();
        self.operator_access.reset_loaded();
        self.im_channels.reset_loaded();
        self.phone_devices.stop_polling();
        self.activate_settings_section(SettingsSection::General, cx);
        cx.notify();
    }

    pub(in crate::app) fn reset_for_authority_switch(&mut self, cx: &mut Context<Self>) {
        self.operator_access.reset_loaded();
        self.im_channels.reset_loaded();
        self.helper_ai_catalog = HelperAiCatalog::default();
        self.helper_ai_catalog_task = None;
        self.helper_ai_test = HelperAiTestState::Idle;
        self.helper_ai_test_task = None;
        self.compute_workers.reset();
        self.local_clients_status = LocalClientsSettingsState::Unloaded;
        self.local_clients_task = None;
        self.gateway_user_agent_mode = None;
        self.gateway_user_agent_task = None;
        self.storage_usage_state = SettingsStorageUsageState::Unloaded;
        self.storage_usage_task = None;
        self.browser_profile_sources = SettingsBrowserProfileSources::Unloaded;
        self.browser_profile_scan_task = None;
        self.phone_devices.reset();
        match self.active_section {
            SettingsSection::OperatorAccess => OperatorAccessController::reload(self, cx),
            SettingsSection::Channels => ImChannelsController::reload(self, cx),
            SettingsSection::Archived => self.request_archived_sessions_load(cx),
            SettingsSection::HelperAi => self.request_helper_ai_catalog_load(cx),
            SettingsSection::ComputeWorkers => self.refresh_compute_workers(cx),
            SettingsSection::General => {
                self.request_local_clients_refresh(cx);
                self.request_gateway_user_agent_refresh(cx);
            }
            SettingsSection::Data => self.request_storage_usage_probe(cx),
            SettingsSection::Phone => self.refresh_phone_devices(cx),
            _ => {}
        }
        cx.notify();
    }

    pub(crate) fn reload_theme_palette_cards(&mut self, cx: &mut Context<Self>) {
        self.theme_palette_cards = build_theme_palette_cards();
        cx.notify();
    }

    pub(in crate::app) fn set_scroll_to_target(&mut self, title: String, cx: &mut Context<Self>) {
        self.scroll_target_seq = self.scroll_target_seq.wrapping_add(1);
        self.scroll_to_target = Some((self.scroll_target_seq, title));
        cx.notify();
    }

    pub(in crate::app) fn focus_settings_search(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_search_seq = self.focus_search_seq.wrapping_add(1);
        cx.notify();
    }

    /// Triggers a dirty re-render so the NSH snapshot picks up external
    /// workbench mutations (locale, appearance, undo, etc.).
    pub(in crate::app) fn notify_settings_changed(&mut self, cx: &mut Context<Self>) {
        cx.notify();
    }

    pub(in crate::app) fn activate_settings_section(
        &mut self,
        section: SettingsSection,
        cx: &mut Context<Self>,
    ) {
        self.active_section = section;
        self.scroll_to_target = None;
        if section == SettingsSection::Data {
            self.request_storage_usage_probe(cx);
        }
        if section == SettingsSection::About {
            self.request_about_update_check(cx);
        }
        if section == SettingsSection::Archived {
            self.request_archived_sessions_load(cx);
        }
        if section == SettingsSection::HelperAi {
            self.request_helper_ai_catalog_load(cx);
        }
        if section == SettingsSection::General {
            self.request_local_clients_refresh(cx);
            self.request_gateway_user_agent_refresh(cx);
        }
        if section == SettingsSection::Connections {
            self.reload_connections_profiles();
        }
        if section == SettingsSection::Phone {
            let settings = cx.entity();
            cx.defer(move |cx| {
                settings.update(cx, |settings, cx| settings.refresh_phone_devices(cx));
            });
        } else {
            self.phone_devices.stop_polling();
        }
        if section == SettingsSection::ComputeWorkers {
            let settings = cx.entity();
            cx.defer(move |cx| {
                settings.update(cx, |settings, cx| settings.refresh_compute_workers(cx));
            });
        }
        if section == SettingsSection::OperatorAccess {
            let settings = cx.entity();
            cx.defer(move |cx| {
                settings.update(cx, |this, cx| {
                    OperatorAccessController::ensure_loaded(this, cx)
                });
            });
        }
        if section == SettingsSection::Channels {
            let settings = cx.entity();
            cx.defer(move |cx| {
                settings.update(cx, ImChannelsController::ensure_loaded);
            });
        }
        if section == SettingsSection::Speech {
            let workbench = self.workbench.clone();
            cx.defer(move |cx| {
                let _ = workbench.update(cx, |wb, cx| wb.refresh_speech_status(cx));
            });
        }
        cx.notify();
    }

    /// Starts the storage-usage probe once the workbench is off the stack.
    pub(in crate::app) fn request_storage_usage_probe(&mut self, cx: &mut Context<Self>) {
        let settings = cx.entity();
        cx.defer(move |cx| {
            settings.update(cx, |settings, cx| settings.start_storage_usage_probe(cx));
        });
    }

    /// Reloads the archived page once the workbench is off the stack.
    pub(in crate::app) fn request_archived_sessions_load(&mut self, cx: &mut Context<Self>) {
        let workbench = self.workbench.clone();
        cx.defer(move |cx| {
            let _ = workbench.update(cx, |workbench, cx| workbench.load_archived_sessions(cx));
        });
    }

    /// About checks for a newer release as soon as it is opened.
    pub(in crate::app) fn request_about_update_check(&mut self, cx: &mut Context<Self>) {
        cx.spawn(
            async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let _ = this.update(cx, |this, cx| this.run_about_update_check(cx));
            },
        )
        .detach();
    }

    pub(in crate::app) fn run_about_update_check(&mut self, cx: &mut Context<Self>) {
        const ABOUT_CHECK_THROTTLE_MS: i64 = 60_000;
        let _ = self
            .workbench
            .update(cx, |workbench, _| workbench.reconcile_external_upgrade());
        let Some((state, last_successful_check_ms)) = self
            .workbench
            .read_with(cx, |workbench, _| {
                (
                    workbench.update_snapshot.state.clone(),
                    workbench.update_snapshot.last_successful_check_ms,
                )
            })
            .ok()
        else {
            return;
        };
        if !matches!(state, UpdateState::Idle | UpdateState::Error { .. }) {
            return;
        }
        if let UpdateState::Error { failure, .. } = &state
            && failure.code == "app_update_verification_key_unavailable"
        {
            return;
        }
        if last_successful_check_ms
            .is_some_and(|last| unix_timestamp_ms().saturating_sub(last) < ABOUT_CHECK_THROTTLE_MS)
        {
            return;
        }
        let _ = self
            .workbench
            .update(cx, |workbench, cx| workbench.request_update_check(cx));
    }

    pub(in crate::app) fn request_local_clients_refresh(&mut self, cx: &mut Context<Self>) {
        let settings = cx.entity();
        cx.defer(move |cx| {
            settings.update(cx, |settings, cx| settings.read_local_clients(cx));
        });
    }

    pub(in crate::app) fn request_gateway_user_agent_refresh(&mut self, cx: &mut Context<Self>) {
        let settings = cx.entity();
        cx.defer(move |cx| {
            settings.update(cx, |settings, cx| settings.read_gateway_user_agent_mode(cx));
        });
    }

    pub(in crate::app) fn read_gateway_user_agent_mode(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.helper_ai_backend(cx) else {
            self.gateway_user_agent_mode = None;
            cx.notify();
            return;
        };
        let management = backend.management().clone();
        let runner =
            gpui_tokio::Tokio::spawn(cx, async move { management.model_gateway_snapshot().await });
        self.gateway_user_agent_task = Some(cx.spawn(async move |entity, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                this.gateway_user_agent_task = None;
                if let Ok(Ok(snapshot)) = outcome {
                    this.gateway_user_agent_mode = Some(snapshot.settings.policy.user_agent_mode);
                }
                cx.notify();
            });
        }));
    }

    pub(in crate::app) fn set_gateway_user_agent_mode(
        &mut self,
        mode: vibex_core::GatewayUserAgentMode,
        cx: &mut Context<Self>,
    ) {
        if self.gateway_user_agent_task.is_some() {
            return;
        }
        let Some(backend) = self.helper_ai_backend(cx) else {
            return;
        };
        let previous = self.gateway_user_agent_mode;
        self.gateway_user_agent_mode = Some(mode);
        let management = backend.management().clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let snapshot = management.model_gateway_snapshot().await?;
            let settings = &snapshot.settings;
            let request = vibex_core::GatewaySettingsUpdateRequest {
                display_name: settings.display_name.clone(),
                token_limit: settings.policy.token_limit,
                account_limits: settings.policy.account_limits.clone(),
                translate: settings.policy.translate,
                user_agent_mode: Some(mode),
                account_updates: Vec::new(),
                error_rate_warn_percent: settings.policy.error_rate_warn_percent,
                latency_warn_ms: settings.policy.latency_warn_ms,
                default_connect_timeout_ms: settings.policy.default_connect_timeout_ms,
                default_request_timeout_ms: settings.policy.default_request_timeout_ms,
                default_stream_idle_timeout_ms: settings.policy.default_stream_idle_timeout_ms,
                cooldown_overrides_ms: settings.policy.cooldown_overrides_ms.clone(),
                expected_revision: settings.revision,
            };
            management
                .update_model_gateway_settings(vibex_backend::MutationRequest::new(request))
                .await
        });
        self.gateway_user_agent_task = Some(cx.spawn(async move |entity, cx| {
            let outcome = match runner.await {
                Ok(Ok(snapshot)) => Ok(snapshot),
                Ok(Err(error)) => Err(error.to_string()),
                Err(error) => Err(error.to_string()),
            };
            let _ = entity.update(cx, |this, cx| {
                this.gateway_user_agent_task = None;
                match outcome {
                    Ok(snapshot) => {
                        this.gateway_user_agent_mode =
                            Some(snapshot.settings.policy.user_agent_mode);
                    }
                    Err(message) => {
                        this.gateway_user_agent_mode = previous;
                        <Self as crate::settings_nsh_host::SettingsHostAccess>::notify_hint(
                            this,
                            NotificationType::Error,
                            message,
                            None,
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(in crate::app) fn request_helper_ai_catalog_load(&mut self, cx: &mut Context<Self>) {
        let settings = cx.entity();
        cx.defer(move |cx| {
            settings.update(cx, |settings, cx| settings.load_helper_ai_catalog(cx));
        });
    }

    pub(in crate::app) fn helper_ai_backend(
        &self,
        cx: &App,
    ) -> Option<vibex_backend::BackendFacade> {
        self.workbench
            .read_with(cx, |workbench, _| workbench.backend_facade())
            .ok()
            .flatten()
    }

    pub(in crate::app) fn load_helper_ai_catalog(&mut self, cx: &mut Context<Self>) {
        if self.helper_ai_catalog_task.is_some() {
            return;
        }
        let Some(backend) = self.helper_ai_backend(cx) else {
            self.helper_ai_catalog = HelperAiCatalog {
                loaded: true,
                error: Some(
                    locale::text(
                        "The runtime has no active backend.",
                        "当前运行时没有活动后端。",
                        "目前執行階段沒有作用中的後端。",
                    )
                    .to_string(),
                ),
                ..HelperAiCatalog::default()
            };
            cx.notify();
            return;
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let management = backend.management();
            let gateway = management.model_gateway_snapshot().await;
            let providers = management.list_model_provider_profiles().await;
            let agents = management
                .list_agents(vibex_core::AgentListRequest {
                    include_disabled: true,
                })
                .await;
            (gateway, providers, agents)
        });
        self.helper_ai_catalog_task = Some(cx.spawn(async move |entity, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                this.helper_ai_catalog_task = None;
                this.helper_ai_catalog = match outcome {
                    Ok((gateway, providers, agents)) => {
                        helper_ai_catalog(gateway, providers, agents)
                    }
                    Err(error) => HelperAiCatalog {
                        loaded: true,
                        error: Some(error.to_string()),
                        ..HelperAiCatalog::default()
                    },
                };
                if this.helper_ai(cx).source == HelperAiSource::AgentAccount
                    && this.helper_ai(cx).agent_id.is_none()
                    && let Some(first_agent) = this.helper_ai_catalog.agents.first()
                {
                    let agent_id = first_agent.id.clone();
                    this.update_helper_ai(|state| state.agent_id = Some(agent_id), cx);
                }
                cx.notify();
            });
        }));
    }

    pub(in crate::app) fn helper_ai(&self, cx: &App) -> HelperAiUiState {
        self.workbench
            .read_with(cx, |this, _| this.helper_ai_preferences().clone())
            .unwrap_or_default()
    }

    pub(in crate::app) fn update_helper_ai(
        &mut self,
        change: impl FnOnce(&mut HelperAiUiState),
        cx: &mut Context<Self>,
    ) {
        let mut next = self.helper_ai(cx);
        change(&mut next);
        let _ = self
            .workbench
            .update(cx, |this, cx| this.set_helper_ai(next, cx));
        self.helper_ai_test_task = None;
        self.helper_ai_test = HelperAiTestState::Idle;
        cx.notify();
    }

    pub(in crate::app) fn set_helper_ai_source(
        &mut self,
        source: HelperAiSource,
        cx: &mut Context<Self>,
    ) {
        let auto_agent_id = (source == HelperAiSource::AgentAccount)
            .then(|| {
                self.helper_ai_catalog
                    .agents
                    .first()
                    .map(|agent| agent.id.clone())
            })
            .flatten();
        self.update_helper_ai(
            move |state| {
                state.source = source;
                if source == HelperAiSource::AgentAccount
                    && state.agent_id.is_none()
                    && auto_agent_id.is_some()
                {
                    state.agent_id = auto_agent_id;
                }
            },
            cx,
        );
    }

    pub(in crate::app) fn set_helper_ai_agent(
        &mut self,
        agent_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(agent_id) = agent_id else {
            self.update_helper_ai(
                |state| {
                    state.agent_id = None;
                    state.agent_model = None;
                },
                cx,
            );
            return;
        };
        let models = self
            .helper_ai_catalog
            .agents
            .iter()
            .find(|agent| agent.id == agent_id)
            .map(|agent| agent.models.clone())
            .unwrap_or_default();
        self.update_helper_ai(
            move |state| {
                let keep = state
                    .agent_model
                    .as_ref()
                    .is_some_and(|model| models.contains(model));
                state.agent_id = Some(agent_id);
                if !keep {
                    state.agent_model = None;
                }
            },
            cx,
        );
    }

    pub(in crate::app) fn set_helper_ai_provider(
        &mut self,
        profile_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(profile_id) = profile_id else {
            self.update_helper_ai(
                |state| {
                    state.provider_profile_id = None;
                    state.provider_model = None;
                },
                cx,
            );
            return;
        };
        let models = self
            .helper_ai_catalog
            .providers
            .iter()
            .find(|provider| provider.id == profile_id)
            .map(|provider| provider.models.clone())
            .unwrap_or_default();
        self.update_helper_ai(
            move |state| {
                let keep = state
                    .provider_model
                    .as_ref()
                    .is_some_and(|model| models.contains(model));
                state.provider_profile_id = Some(profile_id);
                if !keep {
                    state.provider_model = models.first().cloned();
                }
            },
            cx,
        );
    }

    pub(in crate::app) fn run_helper_ai_test(&mut self, cx: &mut Context<Self>) {
        if self.helper_ai_test_task.is_some() {
            return;
        }
        let Some(request) = helper_ai_test_request(&self.helper_ai(cx)) else {
            self.helper_ai_test = HelperAiTestState::Failed(
                locale::text(
                    "Choose a source and a model first.",
                    "请先选择来源和模型。",
                    "請先選擇來源與模型。",
                )
                .to_string(),
            );
            cx.notify();
            return;
        };
        let Some(backend) = self.helper_ai_backend(cx) else {
            self.helper_ai_test = HelperAiTestState::Failed(
                locale::text(
                    "The runtime has no active backend.",
                    "当前运行时没有活动后端。",
                    "目前執行階段沒有作用中的後端。",
                )
                .to_string(),
            );
            cx.notify();
            return;
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.management().helper_complete(request).await
        });
        self.helper_ai_test = HelperAiTestState::Running;
        self.helper_ai_test_task = Some(cx.spawn(async move |entity, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                this.helper_ai_test_task = None;
                this.helper_ai_test = match outcome {
                    Ok(Ok(completion)) => {
                        HelperAiTestState::Passed(helper_ai_test_summary(&completion))
                    }
                    Ok(Err(error)) => {
                        HelperAiTestState::Failed(format!("{}: {}", error.code, error.message))
                    }
                    Err(error) => HelperAiTestState::Failed(error.to_string()),
                };
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(in crate::app) fn read_local_clients(&mut self, cx: &mut Context<Self>) {
        if matches!(
            self.local_clients_status,
            LocalClientsSettingsState::Unloaded
        ) && self.local_clients_task.is_some()
        {
            return;
        }
        let backend = self
            .workbench
            .read_with(cx, |workbench, _| workbench.backend_facade())
            .ok()
            .flatten();
        let Some(backend) = backend.filter(|facade| {
            facade
                .capabilities()
                .device
                .supports(vibex_backend::BackendOperation::DeviceConnectivity)
        }) else {
            self.local_clients_status = LocalClientsSettingsState::Unavailable;
            cx.notify();
            return;
        };
        let is_headless_remote = self
            .workbench
            .read_with(cx, |workbench, _| {
                workbench
                    .remote_client
                    .as_ref()
                    .and_then(|client| client.backend.transport().server_info())
                    .is_some_and(|info| info.server_kind == vibex_core::RemoteServerKind::Headless)
            })
            .unwrap_or(false);
        if is_headless_remote {
            self.local_clients_status = LocalClientsSettingsState::Unavailable;
            cx.notify();
            return;
        }
        let device = backend.device().clone();
        let runner =
            gpui_tokio::Tokio::spawn(
                cx,
                async move { device.remote_connectivity_snapshot().await },
            );
        self.local_clients_status = LocalClientsSettingsState::Unloaded;
        self.local_clients_task = Some(cx.spawn(async move |entity, cx| {
            let Ok(Ok(snapshot)) = runner.await else {
                let _ = entity.update(cx, |this, cx| {
                    this.local_clients_task = None;
                    this.local_clients_status = LocalClientsSettingsState::Unavailable;
                    cx.notify();
                });
                return;
            };
            let _ = entity.update(cx, |this, cx| {
                this.local_clients_task = None;
                this.local_clients_status =
                    LocalClientsSettingsState::Ready(snapshot.local_clients);
                cx.notify();
            });
        }));
    }

    pub(in crate::app) fn set_local_clients_enabled(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self
            .workbench
            .read_with(cx, |workbench, _| workbench.backend_facade())
            .ok()
            .flatten()
            .filter(|facade| {
                facade
                    .capabilities()
                    .device
                    .supports(vibex_backend::BackendOperation::DeviceConnectivity)
            })
        else {
            return;
        };
        let device = backend.device().clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            device
                .set_local_clients_enabled(vibex_backend::MutationRequest::new(enabled))
                .await
        });
        self.local_clients_task = Some(cx.spawn(async move |entity, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                this.local_clients_task = None;
                match outcome {
                    Ok(Ok(snapshot)) => {
                        this.local_clients_status =
                            LocalClientsSettingsState::Ready(snapshot.local_clients);
                    }
                    Ok(Err(_)) | Err(_) => {
                        this.local_clients_status = LocalClientsSettingsState::Unavailable;
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(in crate::app) fn start_storage_usage_probe(&mut self, cx: &mut Context<Self>) {
        if matches!(
            self.storage_usage_state,
            SettingsStorageUsageState::Loading | SettingsStorageUsageState::Ready(_)
        ) {
            return;
        }
        let target = self
            .workbench
            .read_with(cx, |this, _| {
                if let Some(runtime) = this.local_authority() {
                    Some(Ok(runtime.config().home_dir.clone()))
                } else if let Some(backend) = this.backend.clone()
                    && backend
                        .capabilities()
                        .management
                        .supports(vibex_backend::BackendOperation::ManagementStorage)
                {
                    Some(Err(backend.management().clone()))
                } else {
                    None
                }
            })
            .ok()
            .flatten();
        let Some(target) = target else {
            self.storage_usage_state = SettingsStorageUsageState::Unavailable;
            cx.notify();
            return;
        };

        self.storage_usage_state = SettingsStorageUsageState::Loading;
        match target {
            Ok(home) => {
                let probe = cx.background_spawn(async move { storage_usage(&home).ok() });
                self.storage_usage_task = Some(cx.spawn(async move |entity, cx| {
                    let usage = probe.await;
                    let _ = entity.update(cx, |this, cx| {
                        this.storage_usage_task = None;
                        this.storage_usage_state = usage
                            .map(SettingsStorageUsageState::Ready)
                            .unwrap_or(SettingsStorageUsageState::Unavailable);
                        cx.notify();
                    });
                }));
            }
            Err(management) => {
                let probe =
                    gpui_tokio::Tokio::spawn(
                        cx,
                        async move { management.storage_usage().await.ok() },
                    );
                self.storage_usage_task = Some(cx.spawn(async move |entity, cx| {
                    let usage = probe.await.ok().flatten();
                    let _ = entity.update(cx, |this, cx| {
                        this.storage_usage_task = None;
                        this.storage_usage_state = usage
                            .map(SettingsStorageUsageState::Ready)
                            .unwrap_or(SettingsStorageUsageState::Unavailable);
                        cx.notify();
                    });
                }));
            }
        }
    }

    pub(in crate::app) fn notify_settings_operation(
        &mut self,
        notice: SettingsOperationNotice,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |workbench, cx| {
            workbench.queue_settings_operation_notice(notice, cx)
        });
    }

    pub(in crate::app) fn browser_settings_transport(
        &self,
        cx: &App,
    ) -> Option<std::sync::Arc<dyn crate::browser_transport::BrowserTransport>> {
        self.workbench
            .read_with(cx, |workbench, cx| {
                workbench
                    .code_workbench
                    .read(cx)
                    .browser_settings_transport()
            })
            .ok()
            .flatten()
    }

    pub(in crate::app) fn start_browser_profile_scan(&mut self, cx: &mut Context<Self>) {
        if self.browser_profile_scan_task.is_some() {
            return;
        }
        let Some(transport) = self.browser_settings_transport(cx) else {
            self.browser_profile_sources = SettingsBrowserProfileSources::Unavailable(
                locale::text(
                    "This client does not run the browser itself, so it cannot read a profile from \
                     this machine.",
                    "此客户端不负责运行浏览器，因此无法读取本机的浏览器配置。",
                    "此客戶端不負責執行瀏覽器，因此無法讀取本機的瀏覽器設定檔。",
                )
                .to_string(),
            );
            cx.notify();
            return;
        };
        self.browser_profile_sources = SettingsBrowserProfileSources::Loading;
        self.browser_profile_scan_task = Some(cx.spawn(async move |entity, cx| {
            let outcome = transport.browser_profile_sources().await;
            let _ = entity.update(cx, |this, cx| {
                this.browser_profile_scan_task = None;
                this.browser_profile_sources = match outcome {
                    Ok(sources) => SettingsBrowserProfileSources::Ready(sources),
                    Err(error) => SettingsBrowserProfileSources::Unavailable(error.message),
                };
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(in crate::app) fn start_browser_login_import(
        &mut self,
        browser_id: String,
        profile_dir: String,
        cx: &mut Context<Self>,
    ) {
        if self.browser_import_task.is_some() {
            return;
        }
        let Some(transport) = self.browser_settings_transport(cx) else {
            self.notify_settings_operation(
                SettingsOperationNotice::error(locale::text(
                    "The local runtime is not ready.",
                    "本地运行时尚未就绪。",
                    "本機執行階段尚未就緒。",
                )),
                cx,
            );
            return;
        };
        let request = BrowserLoginImportRequest {
            browser_id,
            profile_dir,
            include_cookies: true,
            include_local_storage: true,
        };
        self.browser_import_task = Some(cx.spawn(async move |entity, cx| {
            let outcome = transport.import_browser_login_state(request).await;
            let _ = entity.update(cx, |this, cx| {
                this.browser_import_task = None;
                match outcome {
                    Ok(report) => {
                        this.browser_import_close_seq =
                            this.browser_import_close_seq.wrapping_add(1);
                        this.notify_settings_operation(
                            SettingsOperationNotice::success(browser_import_success(&report)),
                            cx,
                        );
                    }
                    Err(error) => this.notify_settings_operation(
                        SettingsOperationNotice::error(format!(
                            "{} {}",
                            locale::text(
                                "Login state could not be imported.",
                                "登录状态导入失败。",
                                "登入狀態匯入失敗。",
                            ),
                            error.message,
                        )),
                        cx,
                    ),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(in crate::app) fn start_browser_data_clear(&mut self, cx: &mut Context<Self>) {
        if self.browser_clear_task.is_some() {
            return;
        }
        let Some(transport) = self.browser_settings_transport(cx) else {
            self.notify_settings_operation(
                SettingsOperationNotice::error(locale::text(
                    "The local runtime is not ready.",
                    "本地运行时尚未就绪。",
                    "本機執行階段尚未就緒。",
                )),
                cx,
            );
            return;
        };
        self.browser_clear_task = Some(cx.spawn(async move |entity, cx| {
            let outcome = transport.clear_browser_data().await;
            let _ = entity.update(cx, |this, cx| {
                this.browser_clear_task = None;
                match outcome {
                    Ok(report) => this.notify_settings_operation(
                        SettingsOperationNotice::success(browser_clear_success(&report)),
                        cx,
                    ),
                    Err(error) => this.notify_settings_operation(
                        SettingsOperationNotice::error(format!(
                            "{} {}",
                            locale::text(
                                "Browser data could not be cleared.",
                                "浏览器数据清除失败。",
                                "瀏覽器資料清除失敗。",
                            ),
                            error.message,
                        )),
                        cx,
                    ),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(in crate::app) fn clear_storage_data(
        &mut self,
        kind: StorageCleanupKind,
        cx: &mut Context<Self>,
    ) {
        if self.storage_cleanup_task.is_some() {
            return;
        }
        let target = self
            .workbench
            .read_with(cx, |this, _| {
                if let Some(runtime) = this.local_authority() {
                    Some(Ok(runtime))
                } else if let Some(backend) = this.backend.clone()
                    && backend
                        .capabilities()
                        .management
                        .supports(vibex_backend::BackendOperation::ManagementStorage)
                {
                    Some(Err(backend.management().clone()))
                } else {
                    None
                }
            })
            .ok()
            .flatten();
        let Some(target) = target else {
            self.notify_settings_operation(
                SettingsOperationNotice::error(locale::text(
                    "Storage cleanup is unavailable on this runtime.",
                    "当前运行时暂不支持清理存储空间。",
                    "目前執行階段暫不支援清理儲存空間。",
                )),
                cx,
            );
            return;
        };

        self.storage_usage_state = SettingsStorageUsageState::Loading;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            match target {
                Ok(runtime) => runtime.clear_storage(kind).await,
                Err(management) => management
                    .clear_storage(MutationRequest::new(kind))
                    .await
                    .map_err(|err| vibex_core::VibexError::process(err.code, err.message)),
            }
        });
        self.storage_cleanup_task = Some(cx.spawn(async move |entity, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                this.storage_cleanup_task = None;
                match outcome {
                    Ok(Ok(report)) => {
                        this.notify_settings_operation(
                            SettingsOperationNotice::success(storage_cleanup_success(kind, report)),
                            cx,
                        );
                        this.storage_usage_state = SettingsStorageUsageState::Unloaded;
                        this.start_storage_usage_probe(cx);
                        let _ = this.workbench.update(cx, |workbench, cx| match kind {
                            StorageCleanupKind::SessionsAndAttachments => {
                                workbench.load_agent_overview(cx);
                            }
                            StorageCleanupKind::Terminals => {
                                if let (Some(backend), Some(session_id)) = (
                                    workbench.backend.clone(),
                                    workbench.selected_session_id.clone(),
                                ) {
                                    let workspace_id = workbench
                                        .registered_session(session_id.as_str())
                                        .map(|session| session.workspace_id.clone());
                                    let generation = workbench.session_generation;
                                    workbench.load_agent_session_terminals(
                                        backend,
                                        session_id,
                                        workspace_id,
                                        generation,
                                        cx,
                                    );
                                }
                            }
                            StorageCleanupKind::Diagnostics => {}
                        });
                    }
                    Ok(Err(error)) => {
                        this.storage_usage_state = SettingsStorageUsageState::Unloaded;
                        this.notify_settings_operation(
                            SettingsOperationNotice::error(format!(
                                "{}: {}",
                                error.code, error.message
                            )),
                            cx,
                        );
                        this.start_storage_usage_probe(cx);
                    }
                    Err(error) => {
                        this.storage_usage_state = SettingsStorageUsageState::Unloaded;
                        this.notify_settings_operation(
                            SettingsOperationNotice::error(format!(
                                "storage cleanup task failed: {error}"
                            )),
                            cx,
                        );
                        this.start_storage_usage_probe(cx);
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(in crate::app) fn network_proxy(&self, cx: &App) -> NetworkProxyUiState {
        self.workbench
            .read_with(cx, |this, _| this.effective_network_proxy())
            .unwrap_or_default()
    }

    pub(in crate::app) fn has_changes(&self, cx: &App) -> bool {
        self.workbench
            .read_with(cx, |this, _| {
                this.settings_snapshot
                    .as_ref()
                    .is_some_and(|snapshot| snapshot != &this.ui_state)
            })
            .unwrap_or(false)
    }

    pub(in crate::app) fn set_browser_link_open_mode(
        &mut self,
        link_open_mode: BrowserLinkOpenMode,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            this.set_browser_link_open_mode(link_open_mode, cx)
        });
        cx.notify();
    }

    pub(in crate::app) fn set_browser_start_page(
        &mut self,
        start_page: BrowserStartPage,
        cx: &mut Context<Self>,
    ) {
        let _ = self
            .workbench
            .update(cx, |this, cx| this.set_browser_start_page(start_page, cx));
        cx.notify();
    }

    pub(in crate::app) fn set_browser_start_page_url(
        &mut self,
        value: String,
        cx: &mut Context<Self>,
    ) {
        let _ = self
            .workbench
            .update(cx, |this, cx| this.set_browser_start_page_url(value, cx));
        cx.notify();
    }

    pub(in crate::app) fn set_browser_search_engine(
        &mut self,
        search_engine: BrowserSearchEngine,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            this.set_browser_search_engine(search_engine, cx)
        });
        cx.notify();
    }

    pub(in crate::app) fn set_browser_search_engine_url(
        &mut self,
        value: String,
        cx: &mut Context<Self>,
    ) {
        let _ = self
            .workbench
            .update(cx, |this, cx| this.set_browser_search_engine_url(value, cx));
        cx.notify();
    }

    pub(in crate::app) fn set_browser_capture_quality(
        &mut self,
        quality: BrowserCaptureQuality,
        cx: &mut Context<Self>,
    ) {
        let _ = self
            .workbench
            .update(cx, |this, cx| this.set_browser_capture_quality(quality, cx));
        cx.notify();
    }

    pub(in crate::app) fn set_browser_downloads_enabled(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            this.set_browser_downloads_enabled(enabled, cx)
        });
        cx.notify();
    }

    pub(in crate::app) fn set_theme(
        &mut self,
        mode: ModelThemeMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let _ = self
            .workbench
            .update(cx, |this, cx| this.set_theme(mode, window, cx));
        cx.notify();
    }

    pub(in crate::app) fn set_theme_variant(
        &mut self,
        mode: GpuiThemeMode,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let _ = self
            .workbench
            .update(cx, |this, cx| this.set_theme_variant(mode, id, window, cx));
        cx.notify();
    }

    pub(in crate::app) fn set_theme_pair(
        &mut self,
        light_id: &str,
        dark_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            this.set_theme_pair(light_id, dark_id, window, cx)
        });
        cx.notify();
    }

    pub(in crate::app) fn set_locale(
        &mut self,
        mode: LocaleMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let _ = self
            .workbench
            .update(cx, |this, cx| this.set_locale(mode, window, cx));
        cx.notify();
    }

    pub(in crate::app) fn adjust_interface_font(
        &mut self,
        size_delta: i16,
        weight_delta: i16,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            this.adjust_interface_font(size_delta, weight_delta, cx)
        });
        cx.notify();
    }

    pub(in crate::app) fn adjust_code_font(
        &mut self,
        size_delta: i16,
        weight_delta: i16,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            this.adjust_code_font(size_delta, weight_delta, cx)
        });
        cx.notify();
    }

    pub(in crate::app) fn set_terminal_ligatures(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let _ = self
            .workbench
            .update(cx, |this, cx| this.set_terminal_ligatures(enabled, cx));
        cx.notify();
    }

    pub(in crate::app) fn set_session_turn_preview_rail(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            this.set_session_turn_preview_rail(enabled, cx)
        });
        cx.notify();
    }

    pub(in crate::app) fn set_reasoning_display_mode(
        &mut self,
        mode: ReasoningDisplayMode,
        cx: &mut Context<Self>,
    ) {
        let _ = self
            .workbench
            .update(cx, |this, cx| this.set_reasoning_display_mode(mode, cx));
        cx.notify();
    }

    pub(in crate::app) fn set_intelligent_ui_mode(
        &mut self,
        mode: vibex_core::IntelligentUiMode,
        cx: &mut Context<Self>,
    ) {
        let _ = self
            .workbench
            .update(cx, |this, cx| this.set_intelligent_ui_mode(mode, cx));
        cx.notify();
    }

    pub(in crate::app) fn set_reasoning_expanded_by_default(
        &mut self,
        expanded: bool,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            this.set_reasoning_expanded_by_default(expanded, cx)
        });
        cx.notify();
    }

    pub(in crate::app) fn set_enhanced_command_execution_display(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            this.set_enhanced_command_execution_display(enabled, cx)
        });
        cx.notify();
    }

    pub(in crate::app) fn set_enhanced_file_operation_display(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            this.set_enhanced_file_operation_display(enabled, cx)
        });
        cx.notify();
    }

    pub(in crate::app) fn set_auto_collapse_tool_calls(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            this.set_auto_collapse_tool_calls(enabled, cx)
        });
        cx.notify();
    }

    pub(in crate::app) fn set_show_agent_generation_status(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            this.set_show_agent_generation_status(enabled, cx)
        });
        cx.notify();
    }

    pub(in crate::app) fn set_close_behavior(
        &mut self,
        behavior: CloseBehavior,
        cx: &mut Context<Self>,
    ) {
        let _ = self
            .workbench
            .update(cx, |this, cx| this.set_close_behavior(behavior, cx));
        cx.notify();
    }

    pub(in crate::app) fn set_network_proxy_mode(
        &mut self,
        mode: NetworkProxyMode,
        cx: &mut Context<Self>,
    ) {
        let _ = self
            .workbench
            .update(cx, |this, cx| this.set_network_proxy_mode(mode, cx));
        cx.notify();
    }

    pub(in crate::app) fn test_network_proxy(&mut self, cx: &mut Context<Self>) {
        if self.proxy_test_task.is_some() {
            return;
        }
        let current = self.network_proxy(cx);
        let draft = NetworkProxyUiState {
            mode: NetworkProxyMode::Custom,
            proxy_url: current.proxy_url,
            bypass: current.bypass,
        };
        let remote_management = self
            .workbench
            .read_with(cx, |this, _| {
                this.remote_supports_management_op(
                    vibex_backend::BackendOperation::ManagementNetworkProxy,
                )
                .then(|| this.backend.as_ref().map(|b| b.management().clone()))
                .flatten()
            })
            .ok()
            .flatten();
        let probe = gpui_tokio::Tokio::spawn(cx, async move {
            if let Some(management) = remote_management {
                let wire = vibex_desktop_runtime::network_proxy::to_wire(&draft);
                management
                    .test_network_proxy(wire)
                    .await
                    .map(|result| Duration::from_millis(result.latency_ms))
                    .map_err(|err| err.message)
            } else {
                vibex_desktop_runtime::network_proxy::test_connection(&draft).await
            }
        });
        let workbench = self.workbench.clone();
        self.proxy_test_task = Some(cx.spawn(async move |entity, cx| {
            let notice = match probe.await {
                Ok(Ok(latency)) => SettingsOperationNotice::success(format!(
                    "{} ({} ms)",
                    locale::text(
                        "Proxy connection succeeded.",
                        "代理连接成功。",
                        "代理連線成功。",
                    ),
                    latency.as_millis()
                )),
                Ok(Err(error)) => {
                    SettingsOperationNotice::error(localize_network_proxy_test_error(&error))
                }
                Err(error) => {
                    eprintln!("network proxy connection test task failed: {error}");
                    SettingsOperationNotice::error(localize_network_proxy_test_error(
                        "the connection test failed",
                    ))
                }
            };
            let _ = workbench.update(cx, |workbench, cx| {
                workbench.queue_settings_operation_notice(notice, cx);
            });
            let _ = entity.update(cx, |this, cx| {
                this.proxy_test_task = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(in crate::app) fn set_reduced_motion(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let _ = self
            .workbench
            .update(cx, |this, cx| this.set_reduced_motion(enabled, cx));
        cx.notify();
    }

    pub(in crate::app) fn set_show_home_arena(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let _ = self
            .workbench
            .update(cx, |this, cx| this.set_show_home_arena(enabled, cx));
        cx.notify();
    }

    pub(in crate::app) fn choose_background_image(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let _ = self
            .workbench
            .update(cx, |this, cx| this.choose_background_image(window, cx));
        cx.notify();
    }

    pub(in crate::app) fn clear_background_image(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let _ = self
            .workbench
            .update(cx, |this, cx| this.clear_background_image(window, cx));
        cx.notify();
    }

    pub(in crate::app) fn set_background_image_fit(
        &mut self,
        fit: BackgroundImageFit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            this.set_background_image_fit(fit, window, cx)
        });
        cx.notify();
    }

    pub(in crate::app) fn set_pause_inactive_animation(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            this.set_pause_inactive_animation(enabled, cx)
        });
        cx.notify();
    }

    pub(in crate::app) fn set_high_contrast(
        &mut self,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let _ = self
            .workbench
            .update(cx, |this, cx| this.set_high_contrast(enabled, window, cx));
        cx.notify();
    }

    pub(in crate::app) fn set_sidebar_hierarchy(
        &mut self,
        mode: SidebarHierarchyMode,
        cx: &mut Context<Self>,
    ) {
        let _ = self
            .workbench
            .update(cx, |this, cx| this.set_sidebar_hierarchy_mode(mode, cx));
        cx.notify();
    }

    pub(in crate::app) fn set_editor_autosave_mode(
        &mut self,
        mode: EditorAutosaveMode,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            let delay_ms = this.ui_state.preview.editor_autosave_delay_ms;
            this.ui_state.preview.editor_autosave = mode;
            this.code_workbench.update(cx, |workbench, cx| {
                workbench.set_editor_autosave(mode, delay_ms, cx);
            });
            this.queue_ui_state();
            cx.notify();
        });
        cx.notify();
    }

    pub(in crate::app) fn set_editor_autosave_delay_ms(
        &mut self,
        delay_ms: u64,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            let next = clamp_editor_autosave_delay_ms(delay_ms);
            this.ui_state.preview.editor_autosave_delay_ms = next;
            let mode = this.ui_state.preview.editor_autosave;
            this.code_workbench.update(cx, |workbench, cx| {
                workbench.set_editor_autosave(mode, next, cx);
            });
            this.queue_ui_state();
            cx.notify();
        });
        cx.notify();
    }

    pub(in crate::app) fn set_editor_tab_display_mode(
        &mut self,
        mode: EditorTabDisplayMode,
        cx: &mut Context<Self>,
    ) {
        let _ = self
            .workbench
            .update(cx, |this, cx| this.set_editor_tab_display_mode(mode, cx));
        cx.notify();
    }

    pub(in crate::app) fn undo_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let _ = self
            .workbench
            .update(cx, |this, cx| this.restore_settings_changes(window, cx));
        cx.notify();
    }

    pub(in crate::app) fn set_workbench_remember_layout(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            if !enabled {
                this.ui_state.workbench.remember_layout = false;
                clear_remembered_workbench_layout(&mut this.ui_state);
                this.code_preview_visible = false;
                this.preview_fullscreen_active = false;
                this.code_workbench.update(cx, |workbench, cx| {
                    workbench.set_preview_visible(false, cx);
                });
            } else {
                this.ui_state.workbench.remember_layout = true;
            }
            this.queue_ui_state();
            cx.notify();
        });
        cx.notify();
    }

    pub(in crate::app) fn set_show_git_change_count(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            this.ui_state.workbench.show_git_change_count = enabled;
            this.queue_ui_state();
            cx.notify();
        });
        cx.notify();
    }

    pub(in crate::app) fn set_sidebar_mode_tab_order(
        &mut self,
        order: SidebarModeTabOrder,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            if this.ui_state.workbench.sidebar_mode_tab_order == order {
                return;
            }
            this.ui_state.workbench.sidebar_mode_tab_order = order;
            this.queue_ui_state();
            cx.notify();
        });
        cx.notify();
    }

    pub(in crate::app) fn set_preview_window_mode(
        &mut self,
        mode: PreviewWindowMode,
        cx: &mut Context<Self>,
    ) {
        let _ = self
            .workbench
            .update(cx, |this, cx| this.set_preview_window_mode(mode, cx));
        cx.notify();
    }

    pub(in crate::app) fn set_workspace_state_scope(
        &mut self,
        scope: WorkspaceStateScope,
        cx: &mut Context<Self>,
    ) {
        let _ = self
            .workbench
            .update(cx, |this, cx| this.set_workspace_state_scope(scope, cx));
        cx.notify();
    }

    pub(in crate::app) fn set_default_new_session_location(
        &mut self,
        location: NewSessionLocation,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            this.ui_state.workbench.default_new_session_location = location;
            this.queue_ui_state();
            cx.notify();
        });
        cx.notify();
    }

    pub(in crate::app) fn set_startup_destination(
        &mut self,
        destination: StartupDestination,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            this.ui_state.desktop_behavior.startup_destination = destination;
            this.queue_ui_state();
            cx.notify();
        });
        cx.notify();
    }

    pub(in crate::app) fn set_launch_at_login(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let error = self
            .workbench
            .update(cx, |this, cx| {
                let application_id = this
                    .config
                    .as_ref()
                    .map(|config| config.application_id.as_str())
                    .unwrap_or("com.vibex.desktop");
                let error = match set_launch_at_login(enabled, application_id) {
                    Ok(()) => {
                        this.ui_state.desktop_behavior.launch_at_login = enabled;
                        this.queue_ui_state();
                        None
                    }
                    Err(error) => Some(format!("{}: {}", error.code, error.message)),
                };
                cx.notify();
                error
            })
            .ok()
            .flatten();
        if let Some(error) = error {
            self.notify_settings_operation(SettingsOperationNotice::error(error), cx);
        }
        cx.notify();
    }

    pub(in crate::app) fn set_message_reactions_enabled(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            this.ui_state.message_reactions.enabled = enabled;
            if let Some(runtime) = this.runtime.as_ref() {
                runtime
                    .agent()
                    .manager()
                    .set_message_reactions_enabled(enabled);
            }
            this.queue_ui_state();
            cx.notify();
        });
        cx.notify();
    }

    pub(in crate::app) fn set_auto_update_session_title(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            this.ui_state.session.auto_update_session_title = enabled;
            if let Some(runtime) = this.runtime.as_ref() {
                runtime
                    .agent()
                    .manager()
                    .set_auto_session_title_enabled(enabled);
            }
            this.queue_ui_state();
            cx.notify();
        });
        cx.notify();
    }

    pub(in crate::app) fn set_predict_session_input(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            this.ui_state.session.predict_session_input = enabled;
            if let Some(runtime) = this.runtime.as_ref() {
                runtime
                    .agent()
                    .manager()
                    .set_predicted_input_enabled(enabled);
            }
            this.queue_ui_state();
            cx.notify();
        });
        cx.notify();
    }

    pub(in crate::app) fn set_inline_code_highlight_enabled(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            this.ui_state.session.inline_code_highlight_enabled = enabled;
            crate::markdown::set_inline_code_highlight_enabled(enabled);
            this.queue_ui_state();
            cx.notify();
        });
        cx.notify();
    }

    pub(in crate::app) fn set_file_hover_preview_enabled(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            this.ui_state.session.file_hover_preview_enabled = enabled;
            this.queue_ui_state();
            cx.notify();
        });
        cx.notify();
    }

    pub(in crate::app) fn set_notifications_enabled(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            this.ui_state.desktop_behavior.notifications_enabled = enabled;
            this.queue_ui_state();
            cx.notify();
        });
        cx.notify();
    }

    pub(in crate::app) fn set_show_update_prompts(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            this.ui_state.desktop_behavior.show_update_prompts = enabled;
            this.sync_update_panel(cx);
            this.queue_ui_state();
            cx.notify();
        });
        cx.notify();
    }

    pub(in crate::app) fn set_show_whats_new_after_update(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            this.ui_state.whats_new.show_after_update = enabled;
            this.queue_ui_state();
            cx.notify();
        });
        cx.notify();
    }

    pub(in crate::app) fn set_auto_update(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let _ = self.workbench.update(cx, |this, cx| {
            this.ui_state.desktop_behavior.auto_update = enabled;
            this.sync_update_panel(cx);
            this.maybe_auto_download(cx);
            this.queue_ui_state();
            cx.notify();
        });
        cx.notify();
    }

    pub(in crate::app) fn set_agent_updates_auto_check(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            if this.remote_supports_management_op(
                vibex_backend::BackendOperation::ManagementAgentUpdates,
            ) {
                let mut next = this.effective_agent_update_settings();
                next.auto_check_enabled = enabled;
                this.agent_update.remote_settings = Some(next);
            } else {
                this.ui_state
                    .desktop_behavior
                    .agent_updates
                    .auto_check_enabled = enabled;
                this.queue_ui_state();
            }
            this.sync_agent_update_settings(cx);
            cx.notify();
        });
        cx.notify();
    }

    pub(in crate::app) fn set_agent_updates_check_interval(
        &mut self,
        interval: AgentUpdateCheckInterval,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            if this.remote_supports_management_op(
                vibex_backend::BackendOperation::ManagementAgentUpdates,
            ) {
                let mut next = this.effective_agent_update_settings();
                next.check_interval = interval;
                this.agent_update.remote_settings = Some(next);
            } else {
                this.ui_state.desktop_behavior.agent_updates.check_interval = interval;
                this.queue_ui_state();
            }
            this.sync_agent_update_settings(cx);
            cx.notify();
        });
        cx.notify();
    }

    pub(in crate::app) fn set_agent_updates_show_prompts(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            if this.remote_supports_management_op(
                vibex_backend::BackendOperation::ManagementAgentUpdates,
            ) {
                let mut next = this.effective_agent_update_settings();
                next.show_update_prompts = enabled;
                this.agent_update.remote_settings = Some(next);
            } else {
                this.ui_state
                    .desktop_behavior
                    .agent_updates
                    .show_update_prompts = enabled;
                this.queue_ui_state();
            }
            this.sync_agent_update_settings(cx);
            this.sync_update_panel(cx);
            cx.notify();
        });
        cx.notify();
    }

    pub(in crate::app) fn set_agent_updates_notify_os(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            if this.remote_supports_management_op(
                vibex_backend::BackendOperation::ManagementAgentUpdates,
            ) {
                let mut next = this.effective_agent_update_settings();
                next.notify_os_enabled = enabled;
                this.agent_update.remote_settings = Some(next);
            } else {
                this.ui_state
                    .desktop_behavior
                    .agent_updates
                    .notify_os_enabled = enabled;
                this.queue_ui_state();
            }
            this.sync_agent_update_settings(cx);
            cx.notify();
        });
        cx.notify();
    }

    pub(in crate::app) fn set_agent_updates_auto_mode(
        &mut self,
        mode: AgentAutoUpdateMode,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            if this.remote_supports_management_op(
                vibex_backend::BackendOperation::ManagementAgentUpdates,
            ) {
                let mut next = this.effective_agent_update_settings();
                next.auto_update_mode = mode;
                this.agent_update.remote_settings = Some(next);
            } else {
                this.ui_state
                    .desktop_behavior
                    .agent_updates
                    .auto_update_mode = mode;
                this.queue_ui_state();
            }
            this.sync_agent_update_settings(cx);
            cx.notify();
        });
        cx.notify();
    }

    pub(in crate::app) fn check_agent_updates_now(&mut self, cx: &mut Context<Self>) {
        let _ = self
            .workbench
            .update(cx, |this, cx| this.request_agent_update_check(cx));
        cx.notify();
    }

    pub(in crate::app) fn set_update_channel(
        &mut self,
        preference: UpdateChannelPreference,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            this.ui_state.desktop_behavior.update_channel = Some(preference);
            this.queue_ui_state();
            let target_channel = match preference {
                UpdateChannelPreference::Stable => UpdateChannel::Stable,
                UpdateChannelPreference::Nightly => UpdateChannel::Nightly,
            };
            if let Some(runtime) = this.runtime.clone() {
                if preference == UpdateChannelPreference::Nightly {
                    let backup_runtime = runtime.clone();
                    let backup_task = gpui_tokio::Tokio::spawn(cx, async move {
                        tokio::task::spawn_blocking(move || {
                            backup_runtime.create_pre_nightly_backup()
                        })
                        .await
                    });
                    let workbench = cx.entity().downgrade();
                    cx.spawn(
                        async move |_, cx: &mut gpui::AsyncApp| match backup_task.await {
                            Err(error) => {
                                tracing::warn!(
                                    target: "vibex_desktop",
                                    error = %error,
                                    "Pre-nightly backup task failed to join"
                                );
                            }
                            Ok(Err(error)) => {
                                tracing::warn!(
                                    target: "vibex_desktop",
                                    error = %error,
                                    "Pre-nightly backup blocking task failed"
                                );
                            }
                            Ok(Ok(Err(error))) => {
                                let _ = workbench.update(cx, |this, cx| {
                                    this.queue_settings_operation_notice(
                                        SettingsOperationNotice::error(format!(
                                            "Pre-nightly backup warning ({}): {}",
                                            error.code, error.message
                                        )),
                                        cx,
                                    );
                                });
                            }
                            Ok(Ok(Ok(backup_dir))) => {
                                tracing::info!(
                                    target: "vibex_desktop",
                                    backup_dir = %backup_dir.display(),
                                    "Created pre-nightly database backup"
                                );
                            }
                        },
                    )
                    .detach();
                }
                runtime.app_update().set_channel(target_channel);
                this.request_update_check(cx);
            }
            cx.notify();
        });
        cx.notify();
    }

    pub(in crate::app) fn set_notification_kind(
        &mut self,
        kind: NotificationKind,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            match kind {
                NotificationKind::Completed => {
                    this.ui_state.desktop_behavior.notify_agent_completed = enabled
                }
                NotificationKind::NeedsInput => {
                    this.ui_state.desktop_behavior.notify_agent_needs_input = enabled
                }
                NotificationKind::Failed => {
                    this.ui_state.desktop_behavior.notify_agent_failed = enabled
                }
            }
            this.queue_ui_state();
            cx.notify();
        });
        cx.notify();
    }

    pub(in crate::app) fn set_show_fps_monitor(
        &mut self,
        enabled: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            this.set_fps_monitor_enabled(enabled, window, cx)
        });
        cx.notify();
    }

    pub(in crate::app) fn set_workflows_beta(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let _ = self.workbench.update(cx, |this, cx| {
            this.ui_state.developer.workflows_beta = enabled;
            if !enabled {
                if this.ui_state.workbench.active_tab == "workflows" {
                    this.ui_state.workbench.active_tab = "agent".to_string();
                    this.sync_agent_streaming_surface_visibility();
                }
                this.workflow_running_count = 0;
                this.workflow_refresh_in_flight = false;
                this.workflow_flowchart_view
                    .update(cx, |wf, cx| wf.deactivate(cx));
            }
            this.queue_ui_state();
            this.publish_sidebar_invalidation();
            cx.notify();
        });
        cx.notify();
    }

    pub(in crate::app) fn set_im_channels_beta(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let _ = self.workbench.update(cx, |this, cx| {
            this.ui_state.developer.im_channels_beta = enabled;
            this.queue_ui_state();
            cx.notify();
        });
        cx.notify();
    }

    pub(in crate::app) fn set_queue_send_mode(
        &mut self,
        mode: ComposerQueueSendMode,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            this.ui_state.composer.queue_send_mode = mode;
            if mode == ComposerQueueSendMode::Manual {
                this.composer_queue_manual_session_ids = this
                    .sessions
                    .iter()
                    .map(|session| session.id.as_str().to_string())
                    .collect();
            } else {
                this.composer_queue_manual_session_ids.clear();
            }
            this.queue_ui_state();
            cx.notify();
        });
        cx.notify();
    }

    pub(in crate::app) fn set_message_send_key(
        &mut self,
        key: MessageSendKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            this.ui_state.composer.message_send_key = key;
            if let Some(input) = this.composer_input_entity() {
                let placeholder = this.strings().message_agent;
                input.update(cx, |input, cx| {
                    input.set_placeholder(placeholder, window, cx);
                });
                this.composer_applied_placeholder = SharedString::from(placeholder);
            }
            this.queue_ui_state();
            cx.notify();
        });
        cx.notify();
    }

    pub(in crate::app) fn set_terminal_shell(
        &mut self,
        shell: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let trimmed = shell.unwrap_or_default().trim().to_string();
        if !trimmed.is_empty() && !Path::new(&trimmed).is_file() {
            return;
        }
        let _ = self.workbench.update(cx, |this, cx| {
            this.set_terminal_shell(trimmed, cx);
        });
        cx.notify();
    }

    pub(in crate::app) fn set_terminal_working_directory(
        &mut self,
        directory: TerminalWorkingDirectory,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            this.ui_state.terminal_preferences.working_directory = directory;
            this.queue_ui_state();
            cx.notify();
        });
        cx.notify();
    }

    pub(in crate::app) fn set_terminal_open_mode(
        &mut self,
        mode: TerminalOpenMode,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            if this.ui_state.terminal_preferences.open_mode == mode {
                return;
            }
            this.ui_state.terminal_preferences.open_mode = mode;
            if mode.replaces_composer() {
                this.composer_terminal_panel_open = false;
                this.composer_terminal_panel_mounted = false;
                this.composer_terminal_panel_close_task = None;
            } else {
                this.composer_terminal_mode = false;
                this.composer_terminal_expanded = false;
            }
            this.sync_composer_terminal_surface_activity(cx);
            this.queue_ui_state();
            cx.notify();
        });
        cx.notify();
    }

    pub(in crate::app) fn set_shortcut(
        &mut self,
        action: String,
        keystroke: String,
        cx: &mut Context<Self>,
    ) -> bool {
        let applied = self
            .workbench
            .update(cx, |this, cx| {
                let keystroke = keystroke.trim().to_ascii_lowercase();
                let old_effective = effective_shortcut(&this.ui_state.keyboard.shortcuts, &action)
                    .map(str::to_string);
                let default = FOUNDATION_SHORTCUTS
                    .iter()
                    .find(|(known_action, _)| *known_action == action)
                    .map(|(_, default)| *default);
                let desired = if keystroke.is_empty() {
                    default
                } else {
                    Some(keystroke.as_str())
                };
                let conflicts = desired.is_some_and(|desired| {
                    FOUNDATION_SHORTCUTS
                        .iter()
                        .filter(|(other_action, _)| *other_action != action)
                        .any(|(other_action, _)| {
                            effective_shortcut(&this.ui_state.keyboard.shortcuts, other_action)
                                == Some(desired)
                        })
                });
                let valid = default.is_some()
                    && (keystroke.is_empty()
                        || shortcut_is_valid(&keystroke, cx.platform_info().os))
                    && !conflicts;
                if valid {
                    if keystroke.is_empty() {
                        this.ui_state.keyboard.shortcuts.remove(&action);
                    } else {
                        this.ui_state
                            .keyboard
                            .shortcuts
                            .insert(action.clone(), keystroke);
                    }
                    let new_effective =
                        effective_shortcut(&this.ui_state.keyboard.shortcuts, &action);
                    rebind_foundation_action(cx, &action, old_effective.as_deref(), new_effective);
                    this.queue_ui_state();
                }
                cx.notify();
                valid
            })
            .unwrap_or(false);
        self.shortcut_note = (!applied).then(|| {
            locale::text(
                "Shortcut is invalid or already in use",
                "快捷键无效或已被占用",
                "快速鍵無效或已被占用",
            )
            .to_string()
        });
        if applied {
            self.shortcuts_modal_close_seq = self.shortcuts_modal_close_seq.wrapping_add(1);
        }
        cx.notify();
        applied
    }

    pub(in crate::app) fn reset_layout(&mut self, cx: &mut Context<Self>) {
        let _ = self.workbench.update(cx, |this, cx| {
            clear_remembered_workbench_layout(&mut this.ui_state);
            this.ui_state.sidebar.hierarchy_mode = SidebarHierarchyMode::Compact;
            this.sidebar_overlay_open = false;
            this.preview_overlay_open = false;
            this.right_rail_overlay_open = false;
            this.close_sidebar_hover_preview();
            this.code_preview_visible = false;
            this.code_files_surface_visible = false;
            this.code_git_surface_visible = false;
            this.code_workbench.update(cx, |workbench, cx| {
                workbench.set_preview_visible(false, cx);
                workbench.set_workspace_surface_visibility(false, false, cx);
            });
            this.queue_ui_state();
            cx.notify();
        });
        cx.notify();
    }

    pub(in crate::app) fn clear_runtime_preferences(&mut self, cx: &mut Context<Self>) {
        let _ = self.workbench.update(cx, |this, cx| {
            this.clear_runtime_selection_preferences(cx);
            this.queue_ui_state();
            cx.notify();
        });
        cx.notify();
    }

    pub(in crate::app) fn clear_auto_continue_preferences(&mut self, cx: &mut Context<Self>) {
        let _ = self.workbench.update(cx, |this, cx| {
            this.clear_auto_continue_preference_state();
            this.queue_ui_state();
            cx.notify();
        });
        cx.notify();
    }

    pub(in crate::app) fn set_auto_continue_default_for_all(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            this.set_auto_continue_default_enabled(enabled, cx);
        });
        cx.notify();
    }

    // -----------------------------------------------------------------------
    // Connections domain helpers
    // -----------------------------------------------------------------------

    pub(in crate::app) fn reload_connections_profiles(&mut self) {
        self.connections_profiles = self
            .home_dir
            .as_deref()
            .map(SshProfileStore::at_home)
            .and_then(|store| store.load().ok())
            .unwrap_or_default();
        self.connections_wsl_profiles = self
            .home_dir
            .as_deref()
            .map(WslProfileStore::at_home)
            .and_then(|store| store.load().ok())
            .unwrap_or_default();
        self.connections_direct_runtimes = self
            .home_dir
            .as_deref()
            .map(|home| {
                DesktopRuntimeRegistryStore::new(home)
                    .load_or_migrate()
                    .runtimes
            })
            .unwrap_or_default();
    }

    pub(in crate::app) fn load_connections_discovery(&mut self, cx: &mut Context<Self>) {
        let discovery = discover_default_hosts();
        self.connections_hosts = discovery.hosts;
        self.connections_host_warnings = discovery.warnings;
        self.connections_probe_state = ConnectionsProbeState::Idle;
        cx.notify();
    }

    pub(in crate::app) fn report_connections_failure(
        &mut self,
        error: String,
        cx: &mut Context<Self>,
    ) {
        self.notify_settings_operation(SettingsOperationNotice::error(error), cx);
        cx.notify();
    }

    pub(in crate::app) fn remove_ssh_connection(
        &mut self,
        profile_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(home_dir) = self.home_dir.clone() else {
            self.report_connections_failure(
                locale::text(
                    "The desktop home is unavailable, so the connection was not removed.",
                    "无法访问桌面数据目录，连接未移除。",
                    "無法存取桌面資料目錄，連線未移除。",
                )
                .to_string(),
                cx,
            );
            return;
        };
        let store = SshProfileStore::at_home(&home_dir);
        let mut profiles = match store.load() {
            Ok(profiles) => profiles,
            Err(error) => {
                self.report_connections_failure(format!("{}: {}", error.code, error.message), cx);
                return;
            }
        };
        let Some(index) = profiles.iter().position(|profile| profile.id == profile_id) else {
            self.reload_connections_profiles();
            cx.notify();
            return;
        };
        let profile = profiles.remove(index);
        if let Err(error) = store.save(&profiles) {
            self.report_connections_failure(format!("{}: {}", error.code, error.message), cx);
            return;
        }
        self.connections_log_view = None;
        if self
            .connections_progress_target
            .as_ref()
            .is_some_and(|(pending, _)| pending == profile_id)
        {
            self.connections_progress_target = None;
            self.connections_progress_open = false;
        }
        self.reload_connections_profiles();
        let workbench = self.workbench.clone();
        cx.defer(move |cx| {
            let _ = workbench.update(cx, |workbench, cx| {
                workbench.remove_ssh_connection_runtime(profile, cx)
            });
        });
        cx.notify();
    }

    pub(in crate::app) fn remove_wsl_connection(
        &mut self,
        profile_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(home_dir) = self.home_dir.clone() else {
            self.report_connections_failure(
                locale::text(
                    "The desktop home is unavailable, so the WSL connection was not removed.",
                    "无法访问桌面数据目录，WSL 连接未移除。",
                    "無法存取桌面資料目錄，WSL 連線未移除。",
                )
                .to_string(),
                cx,
            );
            return;
        };
        let store = WslProfileStore::at_home(&home_dir);
        let mut profiles = match store.load() {
            Ok(profiles) => profiles,
            Err(error) => {
                self.report_connections_failure(format!("{}: {}", error.code, error.message), cx);
                return;
            }
        };
        let Some(index) = profiles.iter().position(|profile| profile.id == profile_id) else {
            self.reload_connections_profiles();
            cx.notify();
            return;
        };
        let profile = profiles.remove(index);
        if let Err(error) = store.save(&profiles) {
            self.report_connections_failure(format!("{}: {}", error.code, error.message), cx);
            return;
        }
        if self
            .connections_wsl_progress
            .as_ref()
            .is_some_and(|snapshot| {
                snapshot.distro == profile.distro && !snapshot.status.is_terminal()
            })
        {
            self.connections_wsl_progress = None;
            self.connections_wsl_progress_dismissed = None;
            self.connections_wsl_progress_open = false;
        }
        self.reload_connections_profiles();
        let workbench = self.workbench.clone();
        cx.defer(move |cx| {
            let _ = workbench.update(cx, |workbench, cx| {
                workbench.remove_wsl_connection_runtime(profile, cx)
            });
        });
        cx.notify();
    }

    pub(in crate::app) fn probe_connections_host(&mut self, alias: String, cx: &mut Context<Self>) {
        if matches!(
            self.connections_probe_state,
            ConnectionsProbeState::Probing(_)
        ) {
            return;
        }
        let target = alias.trim().to_string();
        if target.is_empty() {
            return;
        }
        let Some(home_dir) = self.home_dir.clone() else {
            self.connections_probe_state = ConnectionsProbeState::Idle;
            self.report_connections_failure(
                locale::text(
                    "The desktop home directory is unavailable.",
                    "桌面端数据目录不可用。",
                    "桌面端資料目錄無法使用。",
                )
                .to_string(),
                cx,
            );
            return;
        };
        let is_config_alias = self
            .connections_hosts
            .iter()
            .any(|entry| entry.alias == target);
        self.connections_probe_state = ConnectionsProbeState::Probing(target.clone());
        let config_path = default_ssh_config_path();
        let now = unix_timestamp_ms();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let (destination, ssh_alias, resolved_host, identity_file, proxy_jump) =
                if !is_config_alias && (target.contains('@') || target.contains(':')) {
                    let parsed = parse_manual_ssh_target(&target)
                        .map_err(|error| format!("ssh_target_invalid: {error}"))?;
                    let effective =
                        resolve_effective_default(config_path.as_deref(), &parsed.host).ok();
                    let resolved_host = effective
                        .as_ref()
                        .and_then(|e| e.hostname.clone())
                        .unwrap_or_else(|| parsed.host.clone());
                    let user = parsed
                        .user
                        .or_else(|| effective.as_ref().and_then(|e| e.user.clone()));
                    let port = parsed
                        .port
                        .or_else(|| effective.as_ref().and_then(|e| e.port))
                        .unwrap_or(22);
                    let destination = SshDestination {
                        host: resolved_host.clone(),
                        user,
                        port,
                    };
                    (
                        destination,
                        String::new(),
                        resolved_host,
                        effective.as_ref().and_then(|e| e.identity_file.clone()),
                        effective.as_ref().and_then(|e| e.proxy_jump.clone()),
                    )
                } else {
                    let effective = resolve_effective_default(config_path.as_deref(), &target)
                        .map_err(|error| format!("{}: {}", error.code, error.message))?;
                    let resolved_host =
                        effective.hostname.clone().unwrap_or_else(|| target.clone());
                    let target_host = if crate::ssh_connection::command::host_is_valid(&target) {
                        target.clone()
                    } else {
                        resolved_host.clone()
                    };
                    let destination = SshDestination {
                        host: target_host,
                        user: effective.user.clone(),
                        port: effective.port.unwrap_or(22),
                    };
                    let stored_alias = if is_config_alias {
                        target.clone()
                    } else {
                        String::new()
                    };
                    (
                        destination,
                        stored_alias,
                        resolved_host,
                        effective.identity_file,
                        effective.proxy_jump,
                    )
                };
            let command = SshCommand::for_destination("ssh", &destination, config_path.as_deref())
                .map_err(|error| format!("{}: {}", error.code, error.message))?
                .with_managed_control_master();
            let mut remote_port = supervisor::DEFAULT_REMOTE_PORT;
            let mut last_port_error = None;
            let mut probed_environment = None;
            for candidate_port in supervisor::candidate_remote_ports(
                supervisor::DEFAULT_REMOTE_PORT,
                supervisor::MAX_PORT_ATTEMPTS,
            ) {
                match probe(&command, candidate_port, MIN_FREE_KB) {
                    Ok(environment) => {
                        remote_port = candidate_port;
                        probed_environment = Some(environment);
                        break;
                    }
                    Err(error) if error.code() == "ssh_environment_port_busy" => {
                        last_port_error = Some(error);
                    }
                    Err(error) => {
                        return Err(format!("{}: {}", error.code(), error.message()));
                    }
                }
            }
            let environment = match probed_environment {
                Some(environment) => environment,
                None => {
                    let error = last_port_error.expect("candidate_remote_ports is non-empty");
                    return Err(format!("{}: {}", error.code(), error.message()));
                }
            };
            let local_tunnel_port = select_local_port(0, 1)
                .map_err(|error| format!("{}: {}", error.code, error.message))?;
            let remote_install_root = format!("{}/.local/share/vibex/server", environment.home);
            let profile = SshConnectionProfile {
                id: connections_profile_id(&target, now),
                display_name: target.clone(),
                ssh_alias,
                host: resolved_host,
                user: destination.user.clone(),
                port: destination.port,
                ssh_client_path: None,
                ssh_config_path: config_path.clone(),
                identity_file,
                proxy_jump,
                remote_install_root,
                remote_home: environment.home.clone(),
                runtime_home: None,
                remote_os: Some(environment.os.clone()),
                workspace_roots: vec![environment.home.clone()],
                remote_port,
                local_tunnel_port,
                channel: SshRuntimeChannel::Stable,
                runtime_version: None,
                upgrade_policy: crate::ssh_connection::profile::SshUpgradePolicy::Notify,
                macos_lifecycle: crate::ssh_connection::profile::SshMacOsLifecycle::Nohup,
                home_conflict_policy: RemoteHomeConflictPolicy::Ask,
                registered_runtime_id: None,
                created_at_ms: now,
                last_connected_at_ms: None,
            };
            profile
                .validate()
                .map_err(|error| format!("{}: {}", error.code, error.message))?;
            let store = SshProfileStore::at_home(&home_dir);
            let mut profiles = store
                .load()
                .map_err(|error| format!("{}: {}", error.code, error.message))?;
            let matches_existing = |existing: &SshConnectionProfile| -> bool {
                if existing.id == profile.id {
                    return true;
                }
                if !profile.ssh_alias.is_empty() {
                    existing.ssh_alias == profile.ssh_alias
                } else {
                    existing.ssh_alias.is_empty()
                        && existing.host == profile.host
                        && existing.port == profile.port
                        && existing.user == profile.user
                }
            };
            let replaced: Vec<SshConnectionProfile> = profiles
                .iter()
                .filter(|existing| matches_existing(existing))
                .cloned()
                .collect();
            profiles.retain(|existing| !matches_existing(existing));
            let profile_id = profile.id.clone();
            profiles.push(profile);
            store
                .save(&profiles)
                .map_err(|error| format!("{}: {}", error.code, error.message))?;
            Ok::<(String, String, Vec<SshConnectionProfile>), String>((
                target, profile_id, replaced,
            ))
        });
        self.connections_probe_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let result = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    match result {
                        Ok(Ok((alias, profile_id, replaced))) => {
                            this.reload_connections_profiles();
                            this.connections_probe_state = ConnectionsProbeState::Added(alias);
                            let workbench = this.workbench.clone();
                            cx.defer(move |cx| {
                                let _ = workbench.update(cx, |workbench, cx| {
                                    workbench.cleanup_replaced_ssh_profiles(replaced, cx);
                                    workbench.start_ssh_profile_provisioning(profile_id, cx)
                                });
                            });
                        }
                        Ok(Err(error)) => {
                            this.connections_probe_state = ConnectionsProbeState::Idle;
                            this.report_connections_failure(error, cx);
                        }
                        Err(_) => {
                            this.connections_probe_state = ConnectionsProbeState::Idle;
                            this.report_connections_failure(
                                locale::text(
                                    "The SSH probe task stopped unexpectedly.",
                                    "SSH 主机探测任务意外中止。",
                                    "SSH 主機探測任務意外中止。",
                                )
                                .to_string(),
                                cx,
                            );
                        }
                    }
                    cx.notify();
                });
            },
        ));
        cx.notify();
    }

    pub(in crate::app) fn generate_bootstrap_command(
        &mut self,
        user: String,
        cx: &mut Context<Self>,
    ) {
        self.bootstrap_error = None;
        self.bootstrap_command = None;
        let user = user.trim().to_string();
        if user.is_empty() {
            self.bootstrap_error = Some(
                locale::text(
                    "Enter the existing Linux account Vibex will connect as.",
                    "请输入 Vibex 将以其身份连接的现有 Linux 账户。",
                    "請輸入 Vibex 將以其身分連線的現有 Linux 帳戶。",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(std::path::PathBuf::from);
        let Some(home) = home else {
            self.bootstrap_error = Some("the local home directory is unavailable".to_string());
            cx.notify();
            return;
        };
        let key = ["id_ed25519.pub", "id_rsa.pub", "id_ecdsa.pub"]
            .iter()
            .find_map(|name| std::fs::read_to_string(home.join(".ssh").join(name)).ok())
            .map(|value| value.trim().to_string());
        let Some(key) = key.filter(|value| !value.is_empty()) else {
            self.bootstrap_error = Some(
                "no ~/.ssh/id_ed25519.pub (or RSA/ECDSA) was found; create a key first".to_string(),
            );
            cx.notify();
            return;
        };
        match crate::ssh_connection::bootstrap::generate(&user, &key, 22, unix_timestamp_ms()) {
            Ok(command) => self.bootstrap_command = Some(command),
            Err(error) => self.bootstrap_error = Some(format!("{}: {}", error.code, error.message)),
        }
        cx.notify();
    }

    pub(in crate::app) fn load_wsl_distros(&mut self, cx: &mut Context<Self>) {
        self.connections_wsl_open = true;
        self.connections_wsl_loading = true;
        self.connections_wsl_check_error = None;
        if self.connections_wsl_task.take().is_some() {
            self.connections_wsl_generation = self.connections_wsl_generation.wrapping_add(1);
        }
        let generation = self.connections_wsl_generation;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            tokio::task::spawn_blocking(|| {
                crate::ssh_connection::wsl::list_distros(Path::new("wsl.exe"))
            })
            .await
            .unwrap_or_else(|error| {
                Err(crate::ssh_connection::wsl::WslError {
                    code: "wsl_list_task_failed",
                    message: format!("the WSL distro read stopped unexpectedly: {error}"),
                    retryable: true,
                })
            })
        });
        self.connections_wsl_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let result = runner.await.ok();
                let _ = entity.update(cx, |this, cx| {
                    if this.connections_wsl_generation != generation {
                        return;
                    }
                    this.connections_wsl_loading = false;
                    match result {
                        Some(Ok(distros)) => {
                            this.connections_wsl_distros = distros;
                            this.connections_wsl_error = None;
                        }
                        Some(Err(error)) => {
                            this.connections_wsl_distros.clear();
                            let message = format!("{}: {}", error.code, error.message);
                            this.connections_wsl_error = Some(message.clone());
                            this.report_connections_failure(message, cx);
                        }
                        None => {
                            this.connections_wsl_distros.clear();
                            let message =
                                "wsl_list_task_failed: the WSL distro read stopped unexpectedly"
                                    .to_string();
                            this.connections_wsl_error = Some(message.clone());
                            this.report_connections_failure(message, cx);
                        }
                    }
                    cx.notify();
                });
            },
        ));
        cx.notify();
    }

    pub(in crate::app) fn start_wsl_connection(
        &mut self,
        distro: String,
        port_raw: String,
        cx: &mut Context<Self>,
    ) {
        if self.connections_wsl_checking {
            return;
        }
        let distro = distro.trim().to_string();
        if distro.is_empty() {
            return;
        }
        let port = match parse_wsl_runtime_port(port_raw.trim()) {
            Ok(port) => port,
            Err(error) => {
                self.connections_wsl_check_error = Some(error);
                cx.notify();
                return;
            }
        };
        self.connections_wsl_open = true;
        self.connections_wsl_checking = true;
        self.connections_wsl_check_error = None;
        self.connections_wsl_check_generation =
            self.connections_wsl_check_generation.wrapping_add(1);
        let generation = self.connections_wsl_check_generation;
        let workbench = self.workbench.clone();
        cx.defer(move |cx| {
            let _ = workbench.update(cx, |workbench, cx| {
                workbench.check_wsl_runtime_port(distro, port, generation, cx)
            });
        });
        cx.notify();
    }

    pub(in crate::app) fn submit_pairing_entry(
        &mut self,
        entry: String,
        server_url: String,
        cx: &mut Context<Self>,
    ) {
        if self.connections_pairing_busy {
            return;
        }
        self.connections_pairing_open = true;
        let entry = entry.trim().to_string();
        if entry.is_empty() {
            self.connections_pairing_error = Some(
                locale::text(
                    "Paste the pairing link or code from the runtime.",
                    "请粘贴运行时给出的配对链接或配对码。",
                    "請貼上執行階段提供的配對連結或配對碼。",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }
        let server_url = server_url.trim().to_string();
        if !PairingEntryKind::classify(&entry).carries_address() {
            if server_url.is_empty() {
                self.connections_pairing_error = Some(
                    locale::text(
                        "Enter the server address as well as the pairing code.",
                        "请同时填写服务器地址和配对码。",
                        "請同時填寫伺服器位址和配對碼。",
                    )
                    .to_string(),
                );
                cx.notify();
                return;
            }
            if !(server_url.starts_with("http://") || server_url.starts_with("https://")) {
                self.connections_pairing_error = Some(
                    locale::text(
                        "The server address must start with http:// or https://.",
                        "服务器地址必须以 http:// 或 https:// 开头。",
                        "伺服器位址必須以 http:// 或 https:// 開頭。",
                    )
                    .to_string(),
                );
                cx.notify();
                return;
            }
        }
        self.connections_pairing_busy = true;
        self.connections_pairing_error = None;
        let workbench = self.workbench.clone();
        cx.defer(move |cx| {
            let _ = workbench.update(cx, |workbench, cx| {
                workbench.begin_pairing_entry_connect(entry, server_url, cx)
            });
        });
        cx.notify();
    }

    pub(in crate::app) fn open_connections_edit_dialog(
        &mut self,
        profile_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(profile) = self
            .connections_profiles
            .iter()
            .find(|profile| profile.id == profile_id)
            .cloned()
        else {
            return;
        };
        let workbench = self.workbench.clone();
        let settings = cx.weak_entity();
        let _ = workbench.update(cx, |workbench, cx| {
            workbench.open_ssh_profile_edit_dialog(&profile, Some(settings), window, cx)
        });
    }

    pub(in crate::app) fn close_connections_progress_dialog(&mut self) {
        self.connections_progress_open = false;
        self.connections_log_view = None;
        if let Some(snapshot) = self.connections_snapshot.as_ref()
            && !snapshot.status.is_terminal()
        {
            self.connections_progress_dismissed =
                Some((snapshot.profile_id.clone(), snapshot.attempt_id));
        }
    }

    pub(in crate::app) fn close_connections_wsl_progress_dialog(&mut self) {
        self.connections_wsl_progress_open = false;
        if let Some(snapshot) = self.connections_wsl_progress.as_ref()
            && !snapshot.status.is_terminal()
        {
            self.connections_wsl_progress_dismissed = Some(snapshot.attempt_id);
        }
    }

    pub(in crate::app) fn connection_row_status(
        &self,
        profile: &SshConnectionProfile,
    ) -> ConnectionRowStatus {
        if let Some(snapshot) = self
            .connections_snapshot
            .as_ref()
            .filter(|snapshot| snapshot.profile_id == profile.id)
        {
            match snapshot.status {
                ProvisioningStatus::Running | ProvisioningStatus::Cancelling => {
                    return ConnectionRowStatus::Connecting;
                }
                ProvisioningStatus::Failed => return ConnectionRowStatus::NeedsAttention,
                ProvisioningStatus::Pending | ProvisioningStatus::Cancelled => {
                    return ConnectionRowStatus::Offline;
                }
                ProvisioningStatus::Ready => {}
            }
        }
        self.connections_live_status
            .get(profile.id.as_str())
            .copied()
            .unwrap_or(ConnectionRowStatus::Offline)
    }

    pub(in crate::app) fn connection_wsl_row_status(
        &self,
        profile: &WslConnectionProfile,
    ) -> ConnectionRowStatus {
        if let Some(snapshot) = self
            .connections_wsl_progress
            .as_ref()
            .filter(|snapshot| snapshot.distro == profile.distro)
        {
            match snapshot.status {
                ProvisioningStatus::Running | ProvisioningStatus::Cancelling => {
                    return ConnectionRowStatus::Connecting;
                }
                ProvisioningStatus::Failed => return ConnectionRowStatus::NeedsAttention,
                ProvisioningStatus::Pending | ProvisioningStatus::Cancelled => {
                    return ConnectionRowStatus::Offline;
                }
                ProvisioningStatus::Ready => {}
            }
        }
        self.connections_live_status
            .get(profile.id.as_str())
            .copied()
            .unwrap_or(ConnectionRowStatus::Offline)
    }

    pub(in crate::app) fn request_ssh_log(&mut self, profile_id: String, cx: &mut Context<Self>) {
        if self
            .connections_log_view
            .as_ref()
            .is_some_and(|view| view.profile_id == profile_id && view.loading)
        {
            return;
        }
        let Some(home_dir) = self.home_dir.clone() else {
            return;
        };
        let profiles = SshProfileStore::at_home(&home_dir)
            .load()
            .unwrap_or_default();
        let Some(profile) = profiles
            .into_iter()
            .find(|profile| profile.id == profile_id)
        else {
            return;
        };
        let program = profile
            .ssh_client_path
            .clone()
            .unwrap_or_else(|| PathBuf::from("ssh"));
        let destination = profile.ssh_destination();
        let command = match SshCommand::for_destination(
            program,
            &destination,
            profile.ssh_config_path.as_deref(),
        ) {
            Ok(command) => command.with_managed_control_master(),
            Err(error) => {
                self.connections_log_view = Some(SshLogView {
                    profile_id,
                    text: String::new(),
                    error: Some(format!("{}: {}", error.code, error.message)),
                    loading: false,
                });
                cx.notify();
                return;
            }
        };
        let log_path = format!(
            "{}/.local/state/vibex/server/server.log",
            profile.remote_home
        );
        self.connections_log_view = Some(SshLogView {
            profile_id: profile.id.clone(),
            text: String::new(),
            error: None,
            loading: true,
        });
        let profile_id = profile.id;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let mut read = command;
            read.remote_script("tail -n 200 \"$1\" 2>&1")
                .map_err(|error| format!("{}: {}", error.code, error.message))?;
            read.args.push(log_path.into());
            let output = read
                .run_with_timeout(Duration::from_secs(20))
                .map_err(|error| format!("{}: {}", error.code(), error.message))?;
            Ok::<String, String>(output.stdout_lossy())
        });
        self.connections_log_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let result = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    let Some(view) = this.connections_log_view.as_mut() else {
                        return;
                    };
                    if view.profile_id != profile_id {
                        return;
                    }
                    view.loading = false;
                    match result {
                        Ok(Ok(text)) => {
                            view.text = text;
                            view.error = None;
                        }
                        Ok(Err(error)) => {
                            view.error = Some(error);
                        }
                        Err(_) => {
                            view.error = Some("the log request stopped unexpectedly".to_string());
                        }
                    }
                    cx.notify();
                });
            },
        ));
        cx.notify();
    }

    pub(in crate::app) fn connection_step_label(step: ProvisioningStep) -> &'static str {
        match step {
            ProvisioningStep::ResolvingHost => locale::text("Resolve host", "解析主机", "解析主機"),
            ProvisioningStep::CheckingEnvironment => {
                locale::text("Check environment", "检查环境", "檢查環境")
            }
            ProvisioningStep::UploadingRuntime => {
                locale::text("Upload runtime", "上传运行时", "上傳執行階段")
            }
            ProvisioningStep::InstallingRuntime => {
                locale::text("Install runtime", "安装运行时", "安裝執行階段")
            }
            ProvisioningStep::StartingRuntime => {
                locale::text("Start runtime", "启动运行时", "啟動執行階段")
            }
            ProvisioningStep::OpeningTunnel => locale::text("Open tunnel", "建立隧道", "建立通道"),
            ProvisioningStep::Pairing => locale::text("Pair", "配对", "配對"),
            ProvisioningStep::Connecting => locale::text("Connect", "连接", "連線"),
            ProvisioningStep::Ready => locale::text("Ready", "就绪", "就緒"),
        }
    }

    pub(in crate::app) fn reconnect_connection_row(
        &mut self,
        id: String,
        transport: ConnectionTransport,
        cx: &mut Context<Self>,
    ) {
        let workbench = self.workbench.clone();
        match transport {
            ConnectionTransport::Ssh => {
                let is_unprovisioned = self
                    .connections_profiles
                    .iter()
                    .find(|profile| profile.id == id)
                    .is_some_and(|profile| profile.registered_runtime_id.is_none());
                if is_unprovisioned {
                    self.connections_progress_dismissed = None;
                    cx.defer(move |cx| {
                        let _ = workbench.update(cx, |workbench, cx| {
                            workbench.start_ssh_profile_provisioning(id, cx)
                        });
                    });
                } else {
                    cx.defer(move |cx| {
                        let _ = workbench.update(cx, |workbench, cx| {
                            workbench.reconnect_ssh_connection(id, cx)
                        });
                    });
                }
            }
            ConnectionTransport::Wsl => {
                self.connections_wsl_progress_dismissed = None;
                cx.defer(move |cx| {
                    let _ = workbench
                        .update(cx, |workbench, cx| workbench.connect_wsl_connection(id, cx));
                });
            }
            ConnectionTransport::Direct => {
                cx.defer(move |cx| {
                    let _ = workbench
                        .update(cx, |workbench, cx| workbench.connect_paired_runtime(id, cx));
                });
            }
        }
    }

    pub(in crate::app) fn disconnect_connection_row(
        &mut self,
        id: String,
        transport: ConnectionTransport,
        cx: &mut Context<Self>,
    ) {
        let runtime_id = match transport {
            ConnectionTransport::Ssh => self
                .connections_profiles
                .iter()
                .find(|profile| profile.id == id)
                .and_then(|profile| profile.registered_runtime_id.clone()),
            ConnectionTransport::Wsl => self
                .connections_wsl_profiles
                .iter()
                .find(|profile| profile.id == id)
                .and_then(|profile| profile.registered_runtime_id.clone()),
            ConnectionTransport::Direct => Some(id.clone()),
        };
        let is_connecting = match transport {
            ConnectionTransport::Ssh => self
                .connections_profiles
                .iter()
                .find(|profile| profile.id == id)
                .is_some_and(|profile| {
                    self.connection_row_status(profile) == ConnectionRowStatus::Connecting
                }),
            ConnectionTransport::Wsl => self
                .connections_wsl_profiles
                .iter()
                .find(|profile| profile.id == id)
                .is_some_and(|profile| {
                    self.connection_wsl_row_status(profile) == ConnectionRowStatus::Connecting
                }),
            ConnectionTransport::Direct => {
                self.connections_live_status.get(&id).copied()
                    == Some(ConnectionRowStatus::Connecting)
            }
        };
        let is_ssh_provisioning_active = transport == ConnectionTransport::Ssh
            && self
                .connections_snapshot
                .as_ref()
                .is_some_and(|snap| snap.profile_id == id && !snap.status.is_terminal());

        let workbench = self.workbench.clone();
        if is_ssh_provisioning_active {
            cx.defer(move |cx| {
                let _ = workbench.update(cx, |workbench, cx| {
                    workbench.cancel_ssh_provisioning(cx);
                });
            });
        } else if is_connecting {
            cx.defer(move |cx| {
                let _ = workbench.update(cx, |workbench, cx| {
                    let resolved_runtime_id = runtime_id.or_else(|| match transport {
                        ConnectionTransport::Ssh => workbench
                            .ssh_profiles
                            .iter()
                            .find(|profile| profile.id == id)
                            .and_then(|profile| profile.registered_runtime_id.clone()),
                        ConnectionTransport::Wsl => workbench
                            .wsl_profiles
                            .iter()
                            .find(|profile| profile.id == id)
                            .and_then(|profile| profile.registered_runtime_id.clone()),
                        ConnectionTransport::Direct => Some(id.clone()),
                    });
                    if let Some(runtime_id) = resolved_runtime_id {
                        workbench.cancel_remote_runtime_switch(&runtime_id, cx);
                    }
                });
            });
        } else {
            cx.defer(move |cx| {
                let _ = workbench.update(cx, |workbench, cx| {
                    let resolved_runtime_id = runtime_id.or_else(|| match transport {
                        ConnectionTransport::Ssh => workbench
                            .ssh_profiles
                            .iter()
                            .find(|profile| profile.id == id)
                            .and_then(|profile| profile.registered_runtime_id.clone()),
                        ConnectionTransport::Wsl => workbench
                            .wsl_profiles
                            .iter()
                            .find(|profile| profile.id == id)
                            .and_then(|profile| profile.registered_runtime_id.clone()),
                        ConnectionTransport::Direct => Some(id.clone()),
                    });
                    if let Some(runtime_id) = resolved_runtime_id {
                        workbench.disconnect_pooled_runtime(runtime_id, cx);
                    } else {
                        workbench.switch_to_runtime(LOCAL_RUNTIME_ID.to_string(), cx);
                    }
                });
            });
        }
    }

    // -----------------------------------------------------------------------
    // Archived domain helpers
    // -----------------------------------------------------------------------

    pub(in crate::app) fn set_auto_archive_after_days(
        &mut self,
        days: Option<u8>,
        cx: &mut Context<Self>,
    ) {
        let _ = self
            .workbench
            .update(cx, |this, cx| this.set_auto_archive_after_days(days, cx));
        cx.notify();
    }

    pub(in crate::app) fn close_settings_and_dialogs(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.closing_dialog = true;
        self.archived_preview = None;
        self.phone_devices.stop_polling();
        let _ = self.workbench.update(cx, |wb, cx| {
            wb.settings_open = false;
            wb.settings_snapshot = None;
            cx.notify();
        });
        window.close_all_dialogs(cx);
    }

    pub(in crate::app) fn restore_archived_session(
        &mut self,
        session_id: VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        if self
            .archived_preview
            .as_ref()
            .is_some_and(|preview| preview.session.id == session_id)
        {
            self.archived_preview = None;
        }
        let _ = self
            .workbench
            .update(cx, |this, cx| this.unarchive_session(session_id, cx));
        cx.notify();
    }

    pub(in crate::app) fn restore_archived_session_and_open(
        &mut self,
        session_id: VibexSessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            this.unarchive_session_and_open(session_id, cx)
        });
        self.close_settings_and_dialogs(window, cx);
        cx.notify();
    }

    pub(in crate::app) fn restore_archived_folder(
        &mut self,
        folder_id: String,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            this.restore_archived_folder(&folder_id, cx);
        });
        cx.notify();
    }

    pub(in crate::app) fn restore_archived_group(
        &mut self,
        group_id: String,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workbench.update(cx, |this, cx| {
            this.restore_archived_group(&group_id, false, cx);
        });
        cx.notify();
    }

    pub(in crate::app) fn open_archived_session_preview(
        &mut self,
        session_id: String,
        cx: &mut Context<Self>,
    ) {
        let session = self
            .workbench
            .read_with(cx, |wb, _| {
                wb.archived_sessions
                    .as_ref()
                    .and_then(|list| list.iter().find(|s| s.id.as_str() == session_id).cloned())
            })
            .ok()
            .flatten();
        let Some(session) = session else {
            return;
        };
        let next_generation = self
            .archived_preview
            .as_ref()
            .map_or(1, |preview| preview.generation.saturating_add(1));
        let backend = self
            .workbench
            .read_with(cx, |wb, _| wb.backend.clone())
            .ok()
            .flatten();
        let mut preview_state = ArchivedSessionPreviewState {
            session: session.clone(),
            loading: backend.is_some(),
            loading_older: false,
            has_older: false,
            oldest_sequence: None,
            error: backend.is_none().then(|| {
                locale::text(
                    "Backend is not connected.",
                    "后端尚未连接。",
                    "後端尚未連線。",
                )
                .to_string()
            }),
            items: Vec::new(),
            generation: next_generation,
            task: None,
        };
        if let Some(backend) = backend {
            let sid = session.id.clone();
            let runner = gpui_tokio::Tokio::spawn(cx, async move {
                backend
                    .agent()
                    .fetch_timeline(FetchTimelineRequest {
                        session_id: sid,
                        after_sequence: None,
                        before_sequence: None,
                        limit: 120,
                        max_turns: None,
                        max_bytes: Some(AGENT_TIMELINE_WINDOW_BYTES),
                    })
                    .await
                    .map_err(|err| remote_error_into_vibex(err).message)
            });
            preview_state.task = Some(cx.spawn(async move |entity, cx| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    let Some(preview) = this.archived_preview.as_mut() else {
                        return;
                    };
                    if preview.generation != next_generation {
                        return;
                    }
                    preview.loading = false;
                    preview.task = None;
                    match outcome {
                        Ok(Ok(page)) => {
                            preview.has_older = page.has_older;
                            preview.oldest_sequence = page
                                .start_sequence
                                .or_else(|| page.items.first().map(|item| item.sequence));
                            preview.items = page.items;
                            preview.error = None;
                        }
                        Ok(Err(message)) => {
                            preview.error = Some(message);
                        }
                        Err(err) => {
                            preview.error = Some(err.to_string());
                        }
                    }
                    cx.notify();
                });
            }));
        }
        self.archived_preview = Some(preview_state);
        cx.notify();
    }

    pub(in crate::app) fn load_older_archived_preview_items(&mut self, cx: &mut Context<Self>) {
        let Some(preview) = self.archived_preview.as_mut() else {
            return;
        };
        if preview.loading || preview.loading_older || !preview.has_older {
            return;
        }
        let Some(before_sequence) = preview.oldest_sequence else {
            return;
        };
        let Some(backend) = self
            .workbench
            .read_with(cx, |wb, _| wb.backend.clone())
            .ok()
            .flatten()
        else {
            return;
        };
        preview.loading_older = true;
        let generation = preview.generation;
        let session_id = preview.session.id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .fetch_timeline(FetchTimelineRequest {
                    session_id,
                    after_sequence: None,
                    before_sequence: Some(before_sequence),
                    limit: 120,
                    max_turns: None,
                    max_bytes: Some(AGENT_TIMELINE_WINDOW_BYTES),
                })
                .await
                .map_err(|err| remote_error_into_vibex(err).message)
        });
        preview.task = Some(cx.spawn(async move |entity, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                let Some(preview) = this.archived_preview.as_mut() else {
                    return;
                };
                if preview.generation != generation {
                    return;
                }
                preview.loading_older = false;
                preview.task = None;
                match outcome {
                    Ok(Ok(page)) => {
                        preview.has_older = page.has_older;
                        if let Some(start_seq) = page
                            .start_sequence
                            .or_else(|| page.items.first().map(|item| item.sequence))
                        {
                            preview.oldest_sequence = Some(match preview.oldest_sequence {
                                Some(current) => current.min(start_seq),
                                None => start_seq,
                            });
                        }
                        let mut existing_seqs = preview
                            .items
                            .iter()
                            .map(|item| item.sequence)
                            .collect::<BTreeSet<_>>();
                        let mut combined = page
                            .items
                            .into_iter()
                            .filter(|item| existing_seqs.insert(item.sequence))
                            .collect::<Vec<_>>();
                        combined.append(&mut preview.items);
                        combined.sort_by_key(|item| item.sequence);
                        preview.items = combined;
                    }
                    Ok(Err(message)) => {
                        preview.error = Some(message);
                    }
                    Err(err) => {
                        preview.error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(in crate::app) fn about_notes_source(
        &mut self,
        tag: &str,
        document: Option<&str>,
        resolved_locale: locale::ResolvedLocale,
    ) -> Option<Arc<str>> {
        if let Some(cached) = self.about_notes.as_ref()
            && cached.tag == tag
            && cached.locale == resolved_locale
        {
            return Some(cached.source.clone());
        }
        let source = document
            .and_then(|document| select_notes_section(document, resolved_locale.tag()))
            .map(Arc::<str>::from);
        self.about_notes = source.as_ref().map(|source| AboutReleaseNotes {
            tag: tag.to_string(),
            locale: resolved_locale,
            source: source.clone(),
        });
        source
    }

    // -----------------------------------------------------------------------
    // NSH Snapshot Projection
    // -----------------------------------------------------------------------

    pub(in crate::app) fn build_connections_snapshot(&self) -> ConnectionsSnapshot {
        let ssh_maintenance_busy = self.connections_ssh_operation.is_some();
        let mut rows: Vec<ConnectionRowSnapshot> = self
            .connections_profiles
            .iter()
            .map(|profile| {
                let ssh_operation = self
                    .connections_ssh_operation
                    .as_ref()
                    .filter(|(id, _)| id == &profile.id)
                    .map(|(_, label)| label.clone());
                let managed = format!("{}/home", profile.remote_install_root.trim_end_matches('/'));
                let uses_adopted_home = !crate::ssh_connection::supervisor::homes_equal(
                    &profile.runtime_home_path(),
                    &managed,
                );
                ConnectionRowSnapshot {
                    id: profile.id.clone(),
                    name: profile.display_name.clone(),
                    alias: profile.ssh_alias.clone(),
                    user: profile.user.clone().unwrap_or_default(),
                    host: profile.host.clone(),
                    port: profile.port,
                    version: profile.runtime_version.clone(),
                    status: self.connection_row_status(profile),
                    transport: ConnectionTransport::Ssh,
                    wsl_provisioning: false,
                    registered_runtime_id: profile.registered_runtime_id.clone(),
                    ssh_operation,
                    ssh_maintenance_busy,
                    uses_adopted_home,
                }
            })
            .collect();

        rows.extend(self.connections_wsl_profiles.iter().map(|profile| {
            ConnectionRowSnapshot {
                id: profile.id.clone(),
                name: profile.display_name.clone(),
                alias: String::new(),
                user: String::new(),
                host: "WSL2".to_string(),
                port: profile.remote_port,
                version: None,
                status: self.connection_wsl_row_status(profile),
                transport: ConnectionTransport::Wsl,
                wsl_provisioning: self
                    .connections_wsl_progress
                    .as_ref()
                    .is_some_and(|snapshot| {
                        snapshot.distro == profile.distro && !snapshot.status.is_terminal()
                    }),
                registered_runtime_id: profile.registered_runtime_id.clone(),
                ssh_operation: None,
                ssh_maintenance_busy: false,
                uses_adopted_home: false,
            }
        }));

        let bound_runtime_ids: BTreeSet<&str> = self
            .connections_profiles
            .iter()
            .filter_map(|profile| profile.registered_runtime_id.as_deref())
            .chain(
                self.connections_wsl_profiles
                    .iter()
                    .filter_map(|profile| profile.registered_runtime_id.as_deref()),
            )
            .collect();

        rows.extend(
            self.connections_direct_runtimes
                .iter()
                .filter(|runtime| !bound_runtime_ids.contains(runtime.id.as_str()))
                .map(|runtime| ConnectionRowSnapshot {
                    id: runtime.id.clone(),
                    name: runtime.display_label(),
                    alias: String::new(),
                    user: String::new(),
                    host: runtime_address_label(&runtime.credential),
                    port: 0,
                    version: None,
                    status: self
                        .connections_live_status
                        .get(runtime.id.as_str())
                        .copied()
                        .unwrap_or(ConnectionRowStatus::Offline),
                    transport: ConnectionTransport::Direct,
                    wsl_provisioning: false,
                    registered_runtime_id: Some(runtime.id.clone()),
                    ssh_operation: None,
                    ssh_maintenance_busy: false,
                    uses_adopted_home: false,
                }),
        );

        let pending_ssh_setups: Vec<PendingSshSetupItem> = self
            .connections_profiles
            .iter()
            .filter(|profile| {
                profile.registered_runtime_id.is_none()
                    && self.connections_snapshot.as_ref().is_none_or(|snap| {
                        snap.profile_id != profile.id || snap.status.is_terminal()
                    })
            })
            .map(|profile| {
                let detail = if !profile.ssh_alias.is_empty() {
                    profile.ssh_alias.clone()
                } else if let Some(user) = profile.user.as_deref().filter(|u| !u.is_empty()) {
                    format!("{user}@{}:{}", profile.host, profile.port)
                } else {
                    format!("{}:{}", profile.host, profile.port)
                };
                PendingSshSetupItem {
                    profile_id: profile.id.clone(),
                    display_name: profile.display_name.clone(),
                    detail,
                }
            })
            .collect();

        let active_ssh_provisioning = self.connections_snapshot.as_ref().map(|snap| {
            let matched_profile = self
                .connections_profiles
                .iter()
                .find(|profile| profile.id == snap.profile_id);
            let profile_name = matched_profile
                .map(|p| p.display_name.clone())
                .unwrap_or_else(|| snap.profile_id.clone());
            let (diagnostic_summary, diagnostic_log_command, log_copy_text) =
                if let Some(failure) = snap.failure.as_ref() {
                    let host_alias = matched_profile
                        .map(|p| {
                            if !p.ssh_alias.is_empty() {
                                p.ssh_alias.as_str()
                            } else {
                                p.host.as_str()
                            }
                        })
                        .or(Some(snap.profile_id.as_str()));
                    let log_path = matched_profile.map(|p| {
                        format!(
                            "{}/.local/state/vibex/server/server.log",
                            p.remote_home.trim_end_matches('/')
                        )
                    });
                    let remote_os = matched_profile.and_then(|p| p.remote_os.as_deref());
                    let diagnostic = crate::ssh_connection::diagnostics::diagnose_with_platform(
                        &failure.code,
                        &failure.message,
                        &failure.log_tail,
                        host_alias,
                        log_path.as_deref(),
                        remote_os,
                    );
                    let title = connection_diagnostic_title(diagnostic.kind);
                    let summary = format!("{title}: {}", diagnostic.message);
                    let log_copy = format!("{}\n{}", failure.message, failure.log_tail);
                    (Some(summary), diagnostic.log_command, Some(log_copy))
                } else {
                    (None, None, None)
                };

            SshProvisioningDialogSnapshot {
                profile_id: snap.profile_id.clone(),
                attempt_id: snap.attempt_id,
                profile_name,
                step_index: snap.step.index() + 1,
                total_steps: ProvisioningStep::ALL.len(),
                step_label: Self::connection_step_label(snap.step).to_string(),
                status: provisioning_status_to_phase(snap.status),
                detail: snap.detail.clone(),
                error: self.connections_error.clone(),
                diagnostic_summary,
                diagnostic_log_command,
                log_copy_text,
            }
        });

        let active_wsl_provisioning =
            self.connections_wsl_progress
                .as_ref()
                .map(|snap| WslProvisioningDialogSnapshot {
                    attempt_id: snap.attempt_id,
                    distro: snap.distro.clone(),
                    port: snap.port,
                    step_index: snap.step.index() + 1,
                    total_steps: WslProvisioningStep::ALL.len(),
                    step_label: snap.step.label().to_string(),
                    status: provisioning_status_to_phase(snap.status),
                    detail: snap.detail.clone(),
                    error: snap.error.clone(),
                });

        let ssh_log = self
            .connections_log_view
            .as_ref()
            .map(|view| SshLogSnapshot {
                profile_id: view.profile_id.clone(),
                text: view.text.clone(),
                error: view.error.clone(),
                loading: view.loading,
            });

        let discovered_hosts = self
            .connections_hosts
            .iter()
            .map(|entry| SshDiscoveredHost {
                alias: entry.alias.clone(),
                summary: format!("{}:{}", entry.source.display(), entry.line),
            })
            .collect();

        let probe_state = match &self.connections_probe_state {
            ConnectionsProbeState::Idle => ConnectionsProbeSnapshot::Idle,
            ConnectionsProbeState::Probing(alias) => {
                ConnectionsProbeSnapshot::Probing(alias.clone())
            }
            ConnectionsProbeState::Added(alias) => ConnectionsProbeSnapshot::Added(alias.clone()),
        };

        ConnectionsSnapshot {
            wsl_supported: cfg!(target_os = "windows"),
            rows,
            pending_ssh_setups,
            active_ssh_provisioning,
            ssh_progress_dialog_open: self.connections_progress_open,
            active_wsl_provisioning,
            wsl_progress_dialog_open: self.connections_wsl_progress_open,
            ssh_log,
            discovered_hosts,
            host_warnings: self.connections_host_warnings.clone(),
            probe_state,
            wsl_distros: self.connections_wsl_distros.clone(),
            wsl_loading: self.connections_wsl_loading,
            wsl_error: self.connections_wsl_error.clone(),
            wsl_checking: self.connections_wsl_checking,
            wsl_check_error: self.connections_wsl_check_error.clone(),
            wsl_dialog_close_seq: self.connections_wsl_dialog_close_seq,
            pairing_busy: self.connections_pairing_busy,
            pairing_error: self.connections_pairing_error.clone(),
            pairing_dialog_close_seq: self.connections_pairing_dialog_close_seq,
            bootstrap_command: self.bootstrap_command.as_ref().map(|c| c.command.clone()),
            bootstrap_error: self.bootstrap_error.clone(),
        }
    }

    pub(in crate::app) fn build_archived_preview_snapshot(
        &self,
        workspaces: &[(ProjectRecord, WorkspaceRecord)],
    ) -> Option<ArchivedSessionPreviewSnapshot> {
        let preview = self.archived_preview.as_ref()?;
        let project_label = workspaces
            .iter()
            .find(|(project, _)| project.id == preview.session.project_id)
            .map(|(project, _)| project.name.clone())
            .unwrap_or_else(|| preview.session.workspace_root.clone());
        let resolved_title =
            if vibex_core::is_bot_home_root_path(&preview.session.workspace_root, None) {
                vibex_core::resolve_bot_session_display_title(&preview.session.title, "", true)
            } else {
                preview.session.title.clone()
            };
        let title = if resolved_title.trim().is_empty() {
            locale::text("Untitled session", "未命名会话", "未命名會話").to_string()
        } else {
            resolved_title
        };
        let archived_time = relative_time_label(
            preview
                .session
                .archived_at_ms
                .unwrap_or(preview.session.updated_at_ms),
        );
        let active_time = relative_time_label(
            preview
                .session
                .last_message_at_ms
                .max(preview.session.created_at_ms),
        );
        let meta_line = format!(
            "{project_label} · {} {archived_time} · {} {active_time}",
            locale::text("Archived", "归档于", "封存於"),
            locale::text("Active", "活跃于", "活躍於"),
        );
        let badge = if preview.session.is_terminal() {
            locale::text("Terminal", "终端", "終端機").to_string()
        } else {
            preview.session.agent_id.as_str().to_string()
        };

        let mut turns = Vec::new();
        if !preview.loading && preview.error.is_none() {
            let grouped =
                timeline_conversation_turns(&preview.items, Some(AgentSessionState::Idle), false);
            for turn in grouped {
                let mut turn_rows: Vec<&vibex_desktop_model::TimelineRow> = Vec::new();
                if let Some(user_row) = turn.user_row.as_ref() {
                    turn_rows.push(user_row);
                }
                for process_row in &turn.process_rows {
                    turn_rows.push(process_row);
                }
                if let Some(conclusion_row) = turn.conclusion_row.as_ref() {
                    turn_rows.push(conclusion_row);
                }
                for row in turn_rows {
                    let is_user = row.kind == TimelineRowKind::UserMessage;
                    let is_error = row.failed || row.kind == TimelineRowKind::Error;
                    let role = if is_error {
                        ArchivedPreviewRole::Error
                    } else if is_user {
                        ArchivedPreviewRole::User
                    } else if row.kind == TimelineRowKind::AgentMessage {
                        ArchivedPreviewRole::Agent
                    } else {
                        ArchivedPreviewRole::Process
                    };
                    let author = archived_timeline_row_role_label(row.kind).to_string();
                    let content = if !row.body.trim().is_empty() {
                        if !row.title.trim().is_empty() && row.title.trim() != row.body.trim() {
                            format!("{}\n{}", row.title.trim(), row.body.trim())
                        } else {
                            row.body.clone()
                        }
                    } else {
                        row.title.clone()
                    };
                    if !content.trim().is_empty() {
                        turns.push(ArchivedPreviewTurn {
                            role,
                            author,
                            content,
                        });
                    }
                }
            }
        }

        Some(ArchivedSessionPreviewSnapshot {
            session_id: preview.session.id.as_str().to_string(),
            title,
            badge,
            meta_line,
            loading: preview.loading,
            loading_older: preview.loading_older,
            has_older: preview.has_older,
            error: preview.error.clone(),
            turns,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn build_about_snapshot(
        &mut self,
        desktop_behavior: &DesktopBehaviorUiState,
        show_whats_new_after_update: bool,
        installation: Option<vibex_app_update::Installation>,
        update_snapshot: &vibex_app_update::UpdateSnapshot,
        agent_updates_local_available: bool,
        agent_update_snapshot: &AgentUpdateSummarySnapshot,
        resolved_locale: locale::ResolvedLocale,
    ) -> AboutSettingsSnapshot {
        let build_channel = release_channel().unwrap_or(ReleaseChannel::Preview);
        let running_nightly = is_nightly_version_str(env!("CARGO_PKG_VERSION"));
        let active_update_channel = effective_update_channel_for_preference(
            build_channel,
            desktop_behavior.update_channel,
            env!("CARGO_PKG_VERSION"),
        );
        let channel = match (build_channel, active_update_channel) {
            (ReleaseChannel::Stable, UpdateChannel::Nightly) => {
                locale::text_for(resolved_locale, "Nightly", "每夜版", "每夜版").to_string()
            }
            (ReleaseChannel::Stable, UpdateChannel::Stable) if running_nightly => locale::text_for(
                resolved_locale,
                "Nightly (returning to Stable)",
                "每夜版（即将切回稳定版）",
                "每夜版（即將切回穩定版）",
            )
            .to_string(),
            (ReleaseChannel::Stable, _) => {
                locale::text_for(resolved_locale, "Stable", "稳定版", "穩定版").to_string()
            }
            (ReleaseChannel::Preview, _) => {
                locale::text_for(resolved_locale, "Preview", "预览版", "預覽版").to_string()
            }
            (ReleaseChannel::ReleaseCandidate, _) => locale::text_for(
                resolved_locale,
                "Release Candidate",
                "候选发布版",
                "候選發布版",
            )
            .to_string(),
        };
        let release = update_snapshot.state.release().cloned();
        let current_tag = format!("v{}", env!("CARGO_PKG_VERSION"));
        let (notes_tag, notes_document) = match release.as_ref() {
            Some(release) => (release.tag.as_str(), release.notes.as_deref()),
            None => (
                current_tag.as_str(),
                update_snapshot.current_notes.as_deref(),
            ),
        };
        let release_notes_md = self.about_notes_source(notes_tag, notes_document, resolved_locale);

        let is_external_package = build_channel == ReleaseChannel::Stable
            && installation
                .as_ref()
                .is_some_and(|install| install.kind == InstallationKind::ExternalPackage);
        let external_package_note = is_external_package.then(|| {
            let package_name = installation
                .as_ref()
                .map(|install| install.package.as_str())
                .unwrap_or("");
            match package_name {
                "pacman" => locale::text(
                    "Managed by pacman/AUR. Switch between vibex-bin (Stable) and vibex-nightly-bin (Nightly) via your AUR helper.",
                    "当前由 pacman/AUR 管理。请通过 AUR 助手在 vibex-bin（稳定版）与 vibex-nightly-bin（每日构建）之间切换。",
                    "目前由 pacman/AUR 管理。請透過 AUR 助手在 vibex-bin（穩定版）與 vibex-nightly-bin（每日建置）之間切換。",
                ),
                "nix" => locale::text(
                    "Managed by Nix. Switch channels with github:vibex-ai/vibex (Stable) or github:vibex-ai/vibex-nightly (Nightly).",
                    "当前由 Nix 管理。可通过 github:vibex-ai/vibex（稳定版）或 github:vibex-ai/vibex-nightly（每日构建）切换通道。",
                    "目前由 Nix 管理。可透過 github:vibex-ai/vibex（穩定版）或 github:vibex-ai/vibex-nightly（每日建置）切換通道。",
                ),
                _ => locale::text(
                    "Managed by an external package manager. Use your package source to switch between Stable and Nightly.",
                    "当前由外部包管理器管理，请通过对应的包源在 Stable 与 Nightly 之间切换。",
                    "目前由外部套件管理器管理，請透過對應的套件來源在 Stable 與 Nightly 之間切換。",
                ),
            }
            .to_string()
        });

        let (
            update_phase,
            update_badge,
            update_description,
            update_action_label,
            update_action_busy,
            update_progress_pct,
        ) = match &update_snapshot.state {
            UpdateState::Idle => (
                AboutUpdatePhase::UpToDate,
                locale::text("Up to date", "已是最新", "已是最新").to_string(),
                locale::text(
                    "No newer signed release is available.",
                    "当前没有更高版本的已签名发行版。",
                    "目前沒有更高版本的已簽署發行版。",
                )
                .to_string(),
                Some(locale::text("Check now", "立即检查", "立即檢查").to_string()),
                false,
                None,
            ),
            UpdateState::Checking => (
                AboutUpdatePhase::Checking,
                locale::text("Checking", "检查中", "檢查中").to_string(),
                locale::text(
                    "Checking GitHub Releases and verifying the signed manifest.",
                    "正在检查 GitHub Releases 并验证签名清单。",
                    "正在檢查 GitHub Releases 並驗證簽署清單。",
                )
                .to_string(),
                Some(locale::text("Checking", "检查中", "檢查中").to_string()),
                true,
                None,
            ),
            UpdateState::Available { release } => {
                let size = release
                    .artifact
                    .as_ref()
                    .map(|artifact| format_bytes(artifact.size))
                    .unwrap_or_default();
                (
                    AboutUpdatePhase::Available,
                    locale::text("Update available", "有可用更新", "有可用更新").to_string(),
                    format!("Vibex {} · {size}", release.version),
                    Some(locale::text("Download", "下载更新", "下載更新").to_string()),
                    false,
                    None,
                )
            }
            UpdateState::Downloading {
                downloaded_bytes,
                total_bytes,
                ..
            } => {
                let percent = downloaded_bytes
                    .saturating_mul(100)
                    .checked_div(*total_bytes)
                    .unwrap_or(0)
                    .min(100) as u8;
                (
                    AboutUpdatePhase::Downloading,
                    locale::text("Downloading", "下载中", "下載中").to_string(),
                    format!(
                        "{} / {} ({percent}%)",
                        format_bytes(*downloaded_bytes),
                        format_bytes(*total_bytes)
                    ),
                    Some(locale::text("Downloading", "下载中", "下載中").to_string()),
                    true,
                    Some(percent),
                )
            }
            UpdateState::Verifying { .. } => (
                AboutUpdatePhase::Verifying,
                locale::text("Verifying", "验证中", "驗證中").to_string(),
                locale::text(
                    "Verifying the signed size and cryptographic hashes.",
                    "正在验证签名大小和加密哈希。",
                    "正在驗證簽署大小與加密雜湊。",
                )
                .to_string(),
                Some(locale::text("Verifying", "验证中", "驗證中").to_string()),
                true,
                None,
            ),
            UpdateState::Staged { release, .. } => (
                AboutUpdatePhase::ReadyToInstall,
                locale::text("Ready to install", "可以安装", "可以安裝").to_string(),
                format!(
                    "{} {}",
                    locale::text(
                        "Verified and ready to install Vibex",
                        "已验证并可安装 Vibex",
                        "已驗證並可安裝 Vibex"
                    ),
                    release.version
                ),
                Some(locale::text("Install update", "安装更新", "安裝更新").to_string()),
                false,
                None,
            ),
            UpdateState::Installing { .. } => (
                AboutUpdatePhase::Installing,
                locale::text("Installing", "安装中", "安裝中").to_string(),
                locale::text(
                    "The verified system installer has been opened. Complete its confirmation steps.",
                    "已打开验证通过的系统安装器，请完成其中的确认步骤。",
                    "已開啟驗證通過的系統安裝器，請完成其中的確認步驟。",
                )
                .to_string(),
                Some(locale::text("Installer opened", "安装器已打开", "安裝器已開啟").to_string()),
                true,
                None,
            ),
            UpdateState::RestartRequired { release } => (
                AboutUpdatePhase::ReadyToInstall,
                locale::text("Restart required", "需要重启", "需要重新啟動").to_string(),
                format!(
                    "{} {}",
                    locale::text(
                        "Restart to run Vibex",
                        "重启以运行 Vibex",
                        "重新啟動以執行 Vibex"
                    ),
                    release.version
                ),
                Some(locale::text("Restart now", "立即重启", "立即重新啟動").to_string()),
                false,
                None,
            ),
            UpdateState::Unsupported { reason, .. } => (
                AboutUpdatePhase::ExternalManaged,
                locale::text("Manual update", "手动更新", "手動更新").to_string(),
                reason.clone(),
                Some(locale::text("Open release", "打开发行版", "開啟發行版").to_string()),
                false,
                None,
            ),
            UpdateState::Error { failure, .. } => {
                let verification_unavailable =
                    failure.code == "app_update_verification_key_unavailable";
                (
                    AboutUpdatePhase::Error,
                    if verification_unavailable {
                        locale::text("Unavailable", "不可用", "不可用").to_string()
                    } else {
                        locale::text("Check failed", "检查失败", "檢查失敗").to_string()
                    },
                    if verification_unavailable {
                        locale::text(
                            "This build does not include the release verification key, so update checks are unavailable.",
                            "当前构建未包含发行验签密钥，因此无法检查更新。",
                            "目前建置未包含發行驗簽金鑰，因此無法檢查更新。",
                        )
                        .to_string()
                    } else {
                        format!("{}: {}", failure.code, failure.message)
                    },
                    if verification_unavailable {
                        None
                    } else {
                        Some(locale::text("Retry", "重试", "重試").to_string())
                    },
                    false,
                    None,
                )
            }
        };

        let environment_summary = format!(
            "Vibex {}\nChannel: {}\nPlatform: {} {}\nRust: {}",
            env!("CARGO_PKG_VERSION"),
            channel,
            std::env::consts::OS,
            std::env::consts::ARCH,
            option_env!("RUSTC_VERSION").unwrap_or("1.100.0")
        );

        AboutSettingsSnapshot {
            app_name: "Vibex".to_string(),
            raw_version: env!("CARGO_PKG_VERSION").to_string(),
            channel_label: channel.clone(),
            running_nightly,
            app_version: format!("{} · {channel}", env!("CARGO_PKG_VERSION")),
            platform_summary: format!("{} · {}", std::env::consts::OS, std::env::consts::ARCH),
            environment_summary,
            is_stable_build: build_channel == ReleaseChannel::Stable,
            external_package_note,
            update_phase,
            update_badge,
            update_description,
            update_action_label,
            update_action_busy,
            update_tag: release.as_ref().map(|r| r.version.to_string()),
            update_published_at: release
                .as_ref()
                .and_then(|r| format_release_published_at(&r.published_at)),
            update_size_label: release
                .as_ref()
                .and_then(|r| r.artifact.as_ref())
                .map(|a| format!("{} · {}", format_bytes(a.size), a.package)),
            update_progress_pct,
            update_release_url: release.as_ref().map(|r| r.notes_url.to_string()),
            release_notes_md,
            release_notes_url: active_update_channel.releases_page_url().to_string(),
            has_whats_new_entries: !vibex_ui::bundled_entries_up_to(
                vibex_ui::WhatsNewSurface::Desktop,
                env!("CARGO_PKG_VERSION"),
            )
            .is_empty(),
            show_whats_new_after_update,
            issues_url: "https://github.com/vibex-ai/vibex/issues/new".to_string(),
            feature_request_url: "https://github.com/vibex-ai/vibex/discussions/new/choose"
                .to_string(),
            discussions_url: "https://github.com/vibex-ai/vibex/discussions".to_string(),
            website_url: "https://vibex-ai.dev/".to_string(),
            docs_url: "https://vibex-ai.dev/docs".to_string(),
            license_url: "https://www.gnu.org/licenses/agpl-3.0.html".to_string(),
            source_url: "https://github.com/vibex-ai/vibex".to_string(),
            agent_updates_local_available,
            agent_updates_checking: agent_update_snapshot.checking,
            agent_updates_last_checked_at_ms: agent_update_snapshot.last_checked_at_ms,
            agent_updates_managed_count: agent_update_snapshot.managed_installed_count,
            agent_updates_actionable_count: agent_update_snapshot.actionable_count(),
        }
    }

    pub(in crate::app) fn build_settings_snapshot(
        &mut self,
        cx: &mut Context<Self>,
    ) -> SettingsSnapshot {
        let is_dark = cx.theme().is_dark();
        let reduced_motion = crate::motion::reduced_motion(cx);
        let resolved_locale = locale::current_locale();
        let settings_locale = SettingsLocale::from_shared(resolved_locale.shared());
        let strings = locale::strings(resolved_locale);

        let wb_data = self
            .workbench
            .read_with(cx, |wb, cx| {
                let appearance = wb.ui_state.appearance.clone();
                let layout_snap = wb.build_layout_settings_snapshot();
                let mut desktop_behavior = wb.ui_state.desktop_behavior.clone();
                desktop_behavior.agent_updates = wb.effective_agent_update_settings();
                let network_proxy = wb.effective_network_proxy();
                let workbench_state = wb.ui_state.workbench.clone();
                let sidebar_hierarchy = wb.ui_state.sidebar.hierarchy_mode;
                let sidebar_top_nav_customized = !wb.ui_state.sidebar.is_top_nav_default();
                let repo_hub_sidebar_disabled = wb.ui_state.sidebar.repo_hub_sidebar_disabled;
                let bot_workspace_enabled = wb.ui_state.bot_sidebar.enabled;
                let show_bot_created_worktrees =
                    wb.ui_state.sidebar.organization.show_bot_created_worktrees;
                let bot_show_unread_badge = wb.ui_state.bot_sidebar.show_unread_badge;
                let bot_inspector_width = wb.ui_state.bot_sidebar.inspector_width.unwrap_or(360);
                let active_bot_sidebar = wb
                    .ui_state
                    .bot_sidebar
                    .state_for(wb.ui_state.sidebar.active_authority());
                let bot_sidebar_pinned_count = active_bot_sidebar.pinned_keys.len();
                let bot_sidebar_group_count = active_bot_sidebar.groups.len();
                let bot_sidebar_has_organization = bot_sidebar_pinned_count > 0
                    || bot_sidebar_group_count > 0
                    || !active_bot_sidebar.bot_group_assignments.is_empty()
                    || !active_bot_sidebar.bot_tags.is_empty()
                    || !active_bot_sidebar.bot_order.is_empty()
                    || wb.ui_state.bot_sidebar.sort_mode
                        != vibex_desktop_model::BotSidebarSortMode::Created
                    || wb.ui_state.bot_sidebar.topic_sort_mode
                        != vibex_desktop_model::BotTopicSortMode::Created
                    || wb.ui_state.bot_sidebar.inspector_width.is_some();
                let editor_autosave = wb.ui_state.preview.editor_autosave;
                let editor_autosave_delay_ms = wb.ui_state.preview.editor_autosave_delay_ms;
                let project_location_override_count =
                    wb.ui_state.sidebar.project_location_preferences.len();
                let mut session = wb.ui_state.session.clone();
                session.auto_continue_enabled_by_default = wb.auto_continue_default_enabled();
                let message_reactions_enabled = wb.ui_state.message_reactions.enabled;
                let composer_queue_mode = wb.ui_state.composer.queue_send_mode;
                let composer_send_key = wb.ui_state.composer.message_send_key;
                let auto_continue_override_count =
                    wb.ui_state.session.auto_continue_session_overrides.len()
                        + wb.ui_state.session.auto_continue_project_ids.len()
                        + wb.ui_state.session.auto_continue_disabled_project_ids.len();
                let has_remembered_runtime =
                    wb.ui_state.composer.default_runtime_selection.is_some()
                        || !wb.ui_state.composer.runtime_selections_by_agent.is_empty()
                        || !wb.ui_state.composer.runtime_selections_by_model.is_empty();
                let terminal = wb.ui_state.terminal_preferences.clone();
                let browser = wb.ui_state.browser.clone();
                let computer = wb.computer_settings();
                let computer_status = wb.computer_status();
                let computer_local = wb.computer_runtime.is_some()
                    || wb.backend.as_ref().is_some_and(|b| {
                        b.capabilities()
                            .computer
                            .supports(vibex_backend::BackendOperation::ComputerRead)
                    });
                let phone = wb.ui_state.phone.clone();
                let speech = wb.ui_state.speech.clone();
                let speech_meta = Arc::new(wb.build_speech_runtime_meta_snapshot());
                let speech_provider_profiles: Arc<[(String, String)]> = Arc::from(
                    wb.runtime_provider_profiles
                        .iter()
                        .map(|p| (p.id.as_str().to_string(), p.display_name.clone()))
                        .collect::<Vec<_>>(),
                );
                let relay_server_allows_live_preview = wb
                    .local_authority()
                    .map(|runtime| runtime.relay_server_allows_live_preview())
                    .unwrap_or_else(|| wb.remote_relay_server_allows_live_preview.unwrap_or(true));
                let is_local_authority = wb.local_authority().is_some();
                let has_data_dir = is_local_authority && wb.config.is_some();
                let rc_import_available = is_local_authority
                    && wb.config.as_ref().is_some_and(|config| {
                        config.mode == DesktopRuntimeMode::ReleaseStable
                            && config
                                .home_dir
                                .parent()
                                .and_then(vibex_desktop_runtime::rc_import_source)
                                .is_some()
                    });
                let helper_ai = wb.helper_ai_preferences().clone();
                let developer = wb.ui_state.developer.clone();
                let shortcuts_overrides = wb.ui_state.keyboard.shortcuts.clone();
                let background_image_resolved_path = wb
                    .background_image_path()
                    .map(|p| p.to_string_lossy().into_owned());
                let remote_runtime_degraded = wb.browser_panel_is_degraded(cx);
                let has_backend = wb.backend.is_some();
                let archived_loading = wb.archived_sessions_loading;
                let archived_loading_more = wb.archived_sessions_loading_more;
                let archived_error = wb.archived_sessions_error.clone();
                let pending_restore_ids: BTreeSet<String> = wb
                    .pending_session_restore_ids
                    .iter()
                    .map(|id| id.as_str().to_string())
                    .collect();
                let archived_has_more = wb.archived_sessions_has_more;
                let archived_total_count = wb.archived_sessions_total_count;
                let auto_archive_status_text = wb
                    .auto_archive_status(unix_timestamp_ms())
                    .map(|status| auto_archive_status_label(&status));
                let archived_sessions = wb.archived_sessions.clone().unwrap_or_default();
                let sidebar_org = wb.ui_state.sidebar.organization.clone();
                let workspaces = wb.workspaces.clone();
                let agent_brands: BTreeMap<String, (String, String)> = wb
                    .agent_snapshots
                    .iter()
                    .map(|agent| {
                        (
                            agent.id.as_str().to_string(),
                            (agent.label.clone(), agent_brand_identity(agent)),
                        )
                    })
                    .collect();
                let installation = wb
                    .runtime
                    .as_ref()
                    .map(|runtime| runtime.app_update().installation().clone());
                let update_snapshot = wb.update_snapshot.clone();
                let agent_update_snapshot = (
                    wb.agent_updates_available(),
                    wb.agent_update.snapshot.clone(),
                    wb.active_remote_authority_label(),
                    wb.build_settings_instance_switcher_snapshot(),
                    wb.ui_state.whats_new.show_after_update,
                );
                (
                    (appearance, layout_snap),
                    desktop_behavior,
                    network_proxy,
                    workbench_state,
                    sidebar_hierarchy,
                    sidebar_top_nav_customized,
                    repo_hub_sidebar_disabled,
                    bot_workspace_enabled,
                    show_bot_created_worktrees,
                    bot_show_unread_badge,
                    bot_inspector_width,
                    bot_sidebar_has_organization,
                    bot_sidebar_pinned_count,
                    bot_sidebar_group_count,
                    editor_autosave,
                    editor_autosave_delay_ms,
                    project_location_override_count,
                    session,
                    message_reactions_enabled,
                    composer_queue_mode,
                    composer_send_key,
                    auto_continue_override_count,
                    has_remembered_runtime,
                    terminal,
                    browser,
                    computer,
                    computer_status,
                    computer_local,
                    (phone, speech, speech_meta, speech_provider_profiles),
                    relay_server_allows_live_preview,
                    has_data_dir,
                    rc_import_available,
                    helper_ai,
                    developer,
                    shortcuts_overrides,
                    background_image_resolved_path,
                    remote_runtime_degraded,
                    has_backend,
                    archived_loading,
                    archived_loading_more,
                    archived_error,
                    pending_restore_ids,
                    archived_has_more,
                    archived_total_count,
                    auto_archive_status_text,
                    archived_sessions,
                    sidebar_org,
                    workspaces,
                    agent_brands,
                    installation,
                    update_snapshot,
                    agent_update_snapshot,
                )
            })
            .ok();

        let Some((
            (appearance, layout_snap),
            desktop_behavior,
            network_proxy,
            workbench_state,
            sidebar_hierarchy,
            sidebar_top_nav_customized,
            repo_hub_sidebar_disabled,
            bot_workspace_enabled,
            show_bot_created_worktrees,
            bot_show_unread_badge,
            bot_inspector_width,
            bot_sidebar_has_organization,
            bot_sidebar_pinned_count,
            bot_sidebar_group_count,
            editor_autosave,
            editor_autosave_delay_ms,
            project_location_override_count,
            session,
            message_reactions_enabled,
            composer_queue_mode,
            composer_send_key,
            auto_continue_override_count,
            has_remembered_runtime,
            terminal,
            browser,
            computer,
            computer_status,
            computer_local,
            (phone, speech, speech_meta, speech_provider_profiles),
            relay_server_allows_live_preview,
            has_data_dir,
            rc_import_available,
            helper_ai,
            developer,
            shortcuts_overrides,
            background_image_resolved_path,
            remote_runtime_degraded,
            has_backend,
            archived_loading,
            archived_loading_more,
            archived_error,
            pending_restore_ids,
            archived_has_more,
            archived_total_count,
            auto_archive_status_text,
            archived_sessions,
            sidebar_org,
            workspaces,
            agent_brands,
            installation,
            update_snapshot,
            agent_update_snapshot,
        )) = wb_data
        else {
            return SettingsSnapshot::default();
        };

        // Guard active section if a beta feature was toggled off
        let active_section =
            if self.active_section == SettingsSection::Channels && !developer.im_channels_beta {
                SettingsSection::General
            } else {
                self.active_section
            };

        let ui_appearance = SettingsUiAppearance {
            interface_font_size_px: appearance.interface_font.size,
            code_font_size_px: appearance.code_font.size,
            window_scale_percent: appearance.window_scale_percent,
            ui_font_family: appearance.interface_font.family.clone(),
            code_font_family: appearance.code_font.family.clone(),
            reduced_motion,
        };

        let active_light_def = theme::active_theme(GpuiThemeMode::Light);
        let active_dark_def = theme::active_theme(GpuiThemeMode::Dark);
        let active_light_swatch = swatch_for_definition(&active_light_def);
        let active_dark_swatch = swatch_for_definition(&active_dark_def);

        let local_clients_busy = self.local_clients_task.is_some();
        let local_clients = match &self.local_clients_status {
            LocalClientsSettingsState::Unloaded => LocalClientsStatusSnapshot::Loading,
            LocalClientsSettingsState::Unavailable => LocalClientsStatusSnapshot::Unavailable,
            LocalClientsSettingsState::Ready(status) => LocalClientsStatusSnapshot::Ready {
                enabled: status.enabled,
                running: status.listening,
                busy: local_clients_busy,
                address: status.bound_addr.map(|addr| addr.to_string()),
                port_conflict: (status.enabled && !status.listening && !local_clients_busy).then(
                    || {
                        locale::text(
                            "The port may be in use.",
                            "端口可能已被占用。",
                            "連接埠可能已被占用。",
                        )
                        .to_string()
                    },
                ),
                error: None,
            },
        };

        let storage_usage = match self.storage_usage_state {
            SettingsStorageUsageState::Unloaded => StorageUsageSnapshot::Unloaded,
            SettingsStorageUsageState::Loading => StorageUsageSnapshot::Loading,
            SettingsStorageUsageState::Unavailable => StorageUsageSnapshot::Unavailable,
            SettingsStorageUsageState::Ready(usage) => {
                StorageUsageSnapshot::Ready(StorageUsageBreakdown {
                    total_bytes: usage.total_bytes(),
                    database_bytes: usage.database_bytes,
                    sessions_bytes: usage.session_bytes,
                    terminals_bytes: usage.terminal_bytes,
                    attachments_bytes: usage.attachment_bytes,
                    diagnostics_bytes: usage.diagnostic_bytes,
                    agent_installations_bytes: usage.agent_installation_bytes,
                })
            }
        };

        let helper_ai_catalog = Arc::new(HelperAiCatalogSnapshot {
            loaded: self.helper_ai_catalog.loaded,
            providers_loaded: self.helper_ai_catalog.providers_loaded,
            agents_loaded: self.helper_ai_catalog.agents_loaded,
            gateway_running: self.helper_ai_catalog.gateway_running,
            gateway_models: self
                .helper_ai_catalog
                .gateway_models
                .iter()
                .map(|m| HelperAiGatewayModelItem {
                    id: m.id.clone(),
                    label: m.label.clone(),
                })
                .collect(),
            providers: self
                .helper_ai_catalog
                .providers
                .iter()
                .map(|p| HelperAiProviderItem {
                    id: p.id.clone(),
                    name: p.name.clone(),
                    models: p.models.clone(),
                })
                .collect(),
            agents: self
                .helper_ai_catalog
                .agents
                .iter()
                .map(|a| HelperAiAgentItem {
                    id: a.id.clone(),
                    label: a.label.clone(),
                    models: a.models.clone(),
                })
                .collect(),
            error: self.helper_ai_catalog.error.clone(),
        });

        let helper_ai_test = match &self.helper_ai_test {
            HelperAiTestState::Idle => HelperAiTestSnapshot::Idle,
            HelperAiTestState::Running => HelperAiTestSnapshot::Running,
            HelperAiTestState::Passed(s) => HelperAiTestSnapshot::Passed(s.clone()),
            HelperAiTestState::Failed(s) => HelperAiTestSnapshot::Failed(s.clone()),
        };

        let browser_profile_sources = match &self.browser_profile_sources {
            SettingsBrowserProfileSources::Unloaded => BrowserProfileSourcesSnapshot::Unloaded,
            SettingsBrowserProfileSources::Loading => BrowserProfileSourcesSnapshot::Loading,
            SettingsBrowserProfileSources::Unavailable(msg) => {
                BrowserProfileSourcesSnapshot::Unavailable(msg.clone())
            }
            SettingsBrowserProfileSources::Ready(list) => BrowserProfileSourcesSnapshot::Ready(
                list.iter()
                    .map(|src| BrowserProfileSourceItem {
                        browser_id: src.browser_id.clone(),
                        browser_name: src.browser_label.clone(),
                        profile_dir: src.profile_dir.clone(),
                        profile_name: src.display_name.clone(),
                        cookie_count: src.cookie_count as usize,
                        origin_count: src.site_count as usize,
                        size_bytes: src.local_storage_bytes,
                    })
                    .collect(),
            ),
        };

        let browser_meta = Arc::new(BrowserSettingsSnapshot {
            remote_runtime_degraded,
            clearing: self.browser_clear_task.is_some(),
            importing: self.browser_import_task.is_some(),
            import_close_seq: self.browser_import_close_seq,
            profile_sources: browser_profile_sources,
        });

        let readiness = computer_readiness(
            computer_local,
            &computer_status.driver,
            computer_status.availability.as_ref(),
            computer.enabled,
        );
        let (readiness_kind, readiness_badge) = match &readiness {
            ComputerReadiness::RemoteRuntime => (
                ComputerReadinessKind::RemoteRuntime,
                locale::text("Remote runtime", "远端运行时", "遠端執行階段").to_string(),
            ),
            ComputerReadiness::DriverMissing => (
                ComputerReadinessKind::DriverMissing,
                locale::text("Driver missing", "缺少驱动", "缺少驅動").to_string(),
            ),
            ComputerReadiness::DriverUnresponsive { .. } => (
                ComputerReadinessKind::DriverUnresponsive,
                locale::text("Driver unresponsive", "驱动无响应", "驅動無回應").to_string(),
            ),
            ComputerReadiness::Blocked { .. } => (
                ComputerReadinessKind::Blocked,
                locale::text("Blocked", "受阻", "受阻").to_string(),
            ),
            ComputerReadiness::PermissionPending { .. } => (
                ComputerReadinessKind::PermissionPending,
                locale::text("Permission needed", "需要权限", "需要權限").to_string(),
            ),
            ComputerReadiness::Off { .. } => (
                ComputerReadinessKind::Off,
                locale::text("Off", "已关闭", "已關閉").to_string(),
            ),
            ComputerReadiness::Ready { .. } => (
                ComputerReadinessKind::Ready,
                locale::text("Ready", "就绪", "就緒").to_string(),
            ),
        };
        let runtime_platform = computer_status
            .availability
            .as_ref()
            .map(|a| a.platform)
            .unwrap_or_else(vibex_computer::driver::detect_platform);
        let show_wayland_setting =
            computer_local && runtime_platform == vibex_core::ComputerPlatform::LinuxWayland;
        let wayland_from_env =
            std::env::var_os(vibex_core::ComputerPlatform::wayland_opt_in_variable()).is_some();
        let driver_installed_version = match &computer_status.driver {
            DriverState::Installed {
                version: Some(raw),
                responsive: true,
                ..
            } => vibex_computer::parse_version_triple(raw)
                .map(|(major, minor, patch)| format!("{major}.{minor}.{patch}")),
            _ => None,
        };
        let computer_meta = Arc::new(ComputerSettingsSnapshot {
            readiness: readiness_kind,
            readiness_badge,
            readiness_note: computer_readiness_note(&readiness, &computer_status),
            driver_busy: computer_status.busy,
            driver_installed: readiness.driver_present(),
            driver_installed_version,
            driver_pinned_version: vibex_computer::PINNED_CUA_DRIVER_VERSION.to_string(),
            driver_rollback_version: computer_status.driver_rollback.clone(),
            driver_update_available: !computer.driver_pinned
                && computer_status
                    .driver_update
                    .as_ref()
                    .is_some_and(|u| u.update_available),
            driver_latest_version: (!computer.driver_pinned)
                .then(|| {
                    computer_status
                        .driver_update
                        .as_ref()
                        .filter(|u| u.update_available)
                        .and_then(|u| u.latest_version.clone())
                })
                .flatten(),
            permissions_summary: Some(computer_permission_summary(
                computer_status.availability.as_ref(),
                computer.enabled,
            )),
            platform_note: computer_platform_note_text(computer_status.availability.as_ref()),
            show_wayland_setting,
            wayland_detail: show_wayland_setting.then(|| {
                if wayland_from_env {
                    locale::text(
                        "Set by the environment (CUA_DRIVER_RS_ENABLE_WAYLAND), which outranks this row: the driver's experimental Wayland backend is on.",
                        "由环境变量 CUA_DRIVER_RS_ENABLE_WAYLAND 指定，优先级高于本行设置：驱动的实验性 Wayland 后端处于开启状态。",
                        "由環境變數 CUA_DRIVER_RS_ENABLE_WAYLAND 指定，優先級高於本列設定：驅動的實驗性 Wayland 後端處於開啟狀態。",
                    )
                    .to_string()
                } else {
                    computer_wayland_detail(computer.wayland_opt_in, computer_status.wayland)
                }
            }),
            capabilities: computer_capability_rows(computer_status.availability.as_ref())
                .into_iter()
                .map(|row| vibex_settings_ui::bridge::ComputerCapabilityRow {
                    name: row.label.to_string(),
                    detail: row.detail.to_string(),
                    available: row.supported,
                })
                .collect(),
        });

        let shortcut_items: Vec<ShortcutRowSnapshot> = FOUNDATION_SHORTCUTS
            .iter()
            .map(|(action, default)| {
                let current = shortcuts_overrides
                    .get(*action)
                    .cloned()
                    .unwrap_or_else(|| (*default).to_string());
                ShortcutRowSnapshot {
                    action: (*action).to_string(),
                    category: shortcut_action_category(action),
                    label: shortcut_action_label(action, strings).to_string(),
                    default_binding: (*default).to_string(),
                    current_binding: current,
                    is_overridden: shortcuts_overrides.contains_key(*action),
                }
            })
            .collect();
        let shortcuts = Arc::new(ShortcutsSnapshot {
            items: shortcut_items,
            has_any_override: !shortcuts_overrides.is_empty(),
            validation_error: self
                .shortcut_note
                .as_deref()
                .map(locale::localize_ui_message),
            modal_close_seq: self.shortcuts_modal_close_seq,
        });

        let archived_preview_snap = self.build_archived_preview_snapshot(&workspaces);
        let project_names: BTreeMap<String, String> = workspaces
            .iter()
            .map(|(project, _)| (project.id.as_str().to_string(), project.name.clone()))
            .collect();
        let archived = Arc::new(build_archived_snapshot(
            archived_loading,
            archived_loading_more,
            archived_error,
            pending_restore_ids,
            archived_total_count,
            archived_has_more,
            auto_archive_status_text,
            &archived_sessions,
            &sidebar_org,
            &project_names,
            &agent_brands,
            relative_time_label,
            archived_preview_snap,
        ));

        let connections = Arc::new(self.build_connections_snapshot());
        let operator_access = Arc::new(self.operator_access.to_snapshot(has_backend));
        let im_channels = Arc::new(self.im_channels.to_snapshot(has_backend, &project_names));
        let about = Arc::new(self.build_about_snapshot(
            &desktop_behavior,
            agent_update_snapshot.4,
            installation,
            &update_snapshot,
            agent_update_snapshot.0,
            &agent_update_snapshot.1,
            resolved_locale,
        ));

        SettingsSnapshot {
            revision: 0,
            locale: settings_locale,
            dark_mode: is_dark,
            theme_palette: Some(build_settings_theme_palette(cx)),
            ui_appearance,
            active_section,
            can_undo: self.has_changes(cx),
            remote_authority_label: agent_update_snapshot.2,
            instance_switcher: Arc::new(agent_update_snapshot.3),
            focus_search_seq: self.focus_search_seq,
            open_seq: self.open_seq,
            scroll_to_target: self.scroll_to_target.clone(),
            now_ms: 0,
            appearance,
            layout: layout_snap,
            desktop_behavior,
            network_proxy,
            workbench: workbench_state,
            sidebar_hierarchy,
            sidebar_top_nav_customized,
            repo_hub_sidebar_disabled,
            bot_workspace_enabled,
            show_bot_created_worktrees,
            bot_show_unread_badge,
            bot_inspector_width,
            bot_sidebar_has_organization,
            bot_sidebar_pinned_count,
            bot_sidebar_group_count,
            editor_autosave,
            editor_autosave_delay_ms,
            project_location_override_count,
            session,
            message_reactions_enabled,
            composer_queue_mode,
            composer_send_key,
            auto_continue_override_count,
            has_remembered_runtime,
            terminal,
            browser,
            computer,
            phone,
            speech,
            speech_provider_profiles,
            helper_ai,
            developer,
            available_font_families: self.font_families.clone(),
            available_shells: self.available_shells.clone(),
            background_image_resolved_path,
            active_light_theme_id: active_light_def.id.to_string(),
            active_dark_theme_id: active_dark_def.id.to_string(),
            active_light_swatch,
            active_dark_swatch,
            theme_palette_cards: self.theme_palette_cards.clone(),
            proxy_testing: self.proxy_test_task.is_some(),
            gateway_user_agent_mode: self.gateway_user_agent_mode.unwrap_or_default(),
            gateway_user_agent_busy: self.gateway_user_agent_task.is_some(),
            gateway_user_agent_available: has_backend,
            local_clients,
            phone_devices: Arc::new(self.phone_devices.snapshot()),
            compute_workers: Arc::new(self.compute_workers.snapshot()),
            connections,
            operator_access,
            im_channels,
            archived,
            helper_ai_catalog,
            helper_ai_test,
            browser_meta,
            computer_meta,
            speech_meta,
            relay_server_allows_live_preview,
            shortcuts,
            storage_usage,
            storage_pending: self.storage_cleanup_task.is_some(),
            has_data_dir,
            rc_import_available,
            about,
        }
    }

    // -----------------------------------------------------------------------
    // NSH Host Mounting & Dirty-Gated Snapshot Sync
    // -----------------------------------------------------------------------

    pub(in crate::app) fn stop_nsh_host(&mut self, cx: &mut Context<Self>) {
        if let Some(old_host) = self.nsh_host.take() {
            old_host.nsh_view.read(cx).stop();
        }
    }

    pub(in crate::app) fn ensure_nsh_host(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Keep the exiting dialog visually frozen while Dialog's fade-out animation plays.
        if self.closing_dialog && self.nsh_host.is_some() {
            return;
        }
        self.ensure_host_catalogs_loaded(cx);

        // Recreate the embedded NSH host if it was mounted on a different GPUI
        // window (e.g. after closing to the system tray and restoring a fresh
        // window), so its command dispatcher and `AppView` window observers
        // never stay bound to a closed window handle.
        let current_window_id = window.window_handle().window_id();
        if self
            .nsh_host
            .as_ref()
            .is_some_and(|host| host.window_id != current_window_id)
        {
            self.stop_nsh_host(cx);
        }

        // Guard the `all_font_names()` allocation behind the monotonic font
        // table generation and active theme font family names so steady-state
        // render frames avoid cloning hundreds of OS font family strings.
        let font_table_generation = crate::platform::font_table_generation();
        let theme_font_family = cx.theme().font_family.clone();
        let theme_mono_font_family = cx.theme().mono_font_family.clone();
        let should_probe_font_count = self.nsh_host.as_ref().is_some_and(|host| {
            host.last_font_table_generation != font_table_generation
                || host.last_theme_font_family != theme_font_family
                || host.last_theme_mono_font_family != theme_mono_font_family
        });
        let mut probed_font_count = None;
        if should_probe_font_count {
            let text_system_font_count = cx.text_system().all_font_names().len();
            probed_font_count = Some(text_system_font_count);
            if self
                .nsh_host
                .as_ref()
                .is_some_and(|host| host.text_system_font_count != text_system_font_count)
                && let Some(old_host) = self.nsh_host.take()
            {
                old_host.nsh_view.read(cx).stop();
            } else if let Some(host) = self.nsh_host.as_mut() {
                host.last_font_table_generation = font_table_generation;
                host.last_theme_font_family = theme_font_family.clone();
                host.last_theme_mono_font_family = theme_mono_font_family.clone();
            }
        }

        let normalized = self.build_settings_snapshot(cx);
        let is_dark = normalized.dark_mode;
        let reduced_motion = normalized.ui_appearance.reduced_motion;
        let ui_scale = normalized.ui_appearance.ui_scale();
        let font_scale = normalized.ui_appearance.font_scale();
        let nsh_locale = settings_locale_to_nsh_locale(normalized.locale);
        let (override_colors, font_sans, font_mono) =
            resolve_settings_nsh_theme_override_parts(&normalized.ui_appearance, cx);

        if self.nsh_host.is_none() {
            let text_system_font_count =
                probed_font_count.unwrap_or_else(|| cx.text_system().all_font_names().len());
            let theme_overrides_json = build_settings_nsh_theme_overrides_json_from_parts(
                &override_colors,
                font_sans,
                font_mono,
            );
            let theme_overrides_key = crate::nsh_host::NshThemeOverridesKey::from_parts(
                is_dark,
                true,
                override_colors,
                font_sans,
                font_mono,
            );
            let normalized = Arc::new(normalized);
            let mut initial = (*normalized).clone();
            initial.revision = 1;
            initial.now_ms = unix_timestamp_ms();
            let (bridge, mut command_rx) = SettingsBridge::new(Arc::new(initial));
            bridge.set_reduced_motion(reduced_motion);

            let nsh_appearance = if is_dark {
                nsh_platform_gpui::Appearance::Dark
            } else {
                nsh_platform_gpui::Appearance::Light
            };

            let options = nsh_platform_gpui::AppOptions {
                inline_root: true,
                transparent: true,
                app_id: "ai.vibex.settings".to_owned(),
                appearance: nsh_platform_gpui::Appearance::System,
                context: nsh_core::element::EngineContext::default().with(bridge.clone()),
                ..Default::default()
            };
            let overrides_init = theme_overrides_json.clone();
            let locale_init = nsh_locale;
            let nsh_view = cx.new(|cx| {
                let view = nsh_platform_gpui::AppView::new(options, window, cx);
                view.on_app_error(|err| {
                    tracing::error!(
                        app_id = "ai.vibex.settings",
                        kind = ?err.kind,
                        fatal = err.is_fatal(),
                        message = %err.message,
                        stack = ?err.stack,
                        "embedded NSH settings surface reported runtime error"
                    );
                });
                view.set_appearance(nsh_appearance, cx);
                let _ = view.set_theme_overrides(Some(&overrides_init), cx);
                view.set_ui_scale(ui_scale, cx);
                view.set_font_scale(Some(font_scale), cx);
                view.set_locale(locale_init, cx);
                let mut root =
                    nsh_platform_gpui::Root::of::<SettingsRoot>().app_id("ai.vibex.settings");
                if let Ok(tokens) = nsh_base::tokens_of(None) {
                    root = root.tokens(tokens);
                }
                view.load(nsh_platform_gpui::App::Rust(root));
                view
            });

            let window_handle = window.window_handle();
            let command_task = cx.spawn(async move |this, cx| {
                use futures_util::StreamExt as _;
                while let Some(cmd) = command_rx.next().await {
                    let updated = window_handle.update(cx, |_, window, cx| {
                        this.update(cx, |this, cx| {
                            this.handle_nsh_command(cmd, window, cx);
                        })
                    });
                    if updated.is_err() || matches!(updated, Ok(Err(_))) {
                        if this.upgrade().is_none() {
                            break;
                        }
                        tracing::warn!(
                            ?updated,
                            "settings NSH command failed to dispatch onto its bound window"
                        );
                    }
                }
            });

            self.nsh_host = Some(SettingsNshHostState {
                nsh_view,
                bridge,
                _command_task: command_task,
                window_id: current_window_id,
                last_dark: is_dark,
                last_theme_overrides: Some(theme_overrides_json),
                last_theme_overrides_key: Some(theme_overrides_key),
                last_ui_scale: ui_scale,
                last_font_scale: font_scale,
                last_nsh_locale: nsh_locale,
                last_font_table_generation: font_table_generation,
                last_theme_font_family: theme_font_family,
                last_theme_mono_font_family: theme_mono_font_family,
                text_system_font_count,
                last_pushed_normalized: Some(normalized),
                snapshot_revision: 1,
            });
            return;
        }

        if let Some(host) = self.nsh_host.as_mut() {
            host.bridge.set_reduced_motion(reduced_motion);

            if host.last_dark != is_dark {
                host.last_dark = is_dark;
                let nsh_appearance = if is_dark {
                    nsh_platform_gpui::Appearance::Dark
                } else {
                    nsh_platform_gpui::Appearance::Light
                };
                host.nsh_view.update(cx, |v, cx| {
                    v.set_appearance(nsh_appearance, cx);
                });
            }

            if let Some(theme_overrides_json) = crate::nsh_host::sync_cached_theme_overrides(
                &mut host.last_theme_overrides_key,
                &mut host.last_theme_overrides,
                is_dark,
                true,
                override_colors,
                font_sans,
                font_mono,
                || {
                    build_settings_nsh_theme_overrides_json_from_parts(
                        &override_colors,
                        font_sans,
                        font_mono,
                    )
                },
            ) {
                host.nsh_view.update(cx, |v, cx| {
                    let _ = v.set_theme_overrides(Some(theme_overrides_json), cx);
                });
            }

            if (host.last_ui_scale - ui_scale).abs() > 1e-4 {
                host.last_ui_scale = ui_scale;
                host.nsh_view.update(cx, |v, cx| {
                    v.set_ui_scale(ui_scale, cx);
                });
            }

            if (host.last_font_scale - font_scale).abs() > 1e-4 {
                host.last_font_scale = font_scale;
                host.nsh_view.update(cx, |v, cx| {
                    v.set_font_scale(Some(font_scale), cx);
                });
            }

            if host.last_nsh_locale != nsh_locale {
                host.last_nsh_locale = nsh_locale;
                host.nsh_view.update(cx, |v, cx| {
                    v.set_locale(nsh_locale, cx);
                });
            }

            if host.last_pushed_normalized.as_deref() != Some(&normalized) {
                host.snapshot_revision = host.snapshot_revision.wrapping_add(1);
                let mut outgoing = normalized.clone();
                outgoing.revision = host.snapshot_revision;
                outgoing.now_ms = unix_timestamp_ms();
                host.last_pushed_normalized = Some(Arc::new(normalized));
                host.bridge.push_snapshot(Arc::new(outgoing));
            }
        }
    }

    // -----------------------------------------------------------------------
    // NSH Command Dispatcher
    // -----------------------------------------------------------------------

    pub(in crate::app) fn handle_nsh_command(
        &mut self,
        cmd: SettingsCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match cmd {
            // Shell & Dialog lifecycle
            SettingsCommand::SelectSection(section) => {
                self.activate_settings_section(section, cx);
                cx.notify();
            }
            SettingsCommand::UndoChanges => {
                self.undo_changes(window, cx);
            }
            SettingsCommand::CloseDialog => {
                self.close_settings_and_dialogs(window, cx);
            }
            SettingsCommand::SwitchRuntimeInstance(runtime_id) => {
                // Defer the runtime switch until `FoundationSettings::update`
                // releases its GPUI entity lease so workbench sync hooks cannot
                // double-lease `FoundationSettings`.
                let workbench = self.workbench.clone();
                cx.defer(move |cx| {
                    let _ = workbench.update(cx, |wb, cx| {
                        wb.switch_runtime_from_settings(runtime_id, cx);
                    });
                });
            }
            SettingsCommand::OpenExternalUrl(url) => {
                let _ = open_external_url(&url);
            }
            SettingsCommand::CopyToClipboard { text, notice } => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                if let Some(msg) = notice {
                    self.notify_settings_operation(SettingsOperationNotice::success(msg), cx);
                }
            }

            // General
            SettingsCommand::SetLocale(mode) => {
                self.set_locale(mode, window, cx);
            }
            SettingsCommand::SetCloseBehavior(behavior) => {
                self.set_close_behavior(behavior, cx);
            }
            SettingsCommand::SetStartupDestination(dest) => {
                self.set_startup_destination(dest, cx);
            }
            SettingsCommand::SetLaunchAtLogin(enabled) => {
                self.set_launch_at_login(enabled, cx);
            }
            SettingsCommand::OpenOnboarding => {
                self.close_settings_and_dialogs(window, cx);
                let workbench = self.workbench.clone();
                window.defer(cx, move |window, cx| {
                    let _ = workbench.update(cx, |wb, cx| {
                        wb.open_onboarding_reentry_with_renderer(
                            crate::onboarding_nsh::OnboardingRenderer::Gpui,
                            window,
                            cx,
                        );
                    });
                });
            }
            SettingsCommand::OpenOnboardingNsh => {
                self.close_settings_and_dialogs(window, cx);
                let workbench = self.workbench.clone();
                window.defer(cx, move |window, cx| {
                    let _ = workbench.update(cx, |wb, cx| {
                        wb.open_onboarding_reentry_with_renderer(
                            crate::onboarding_nsh::OnboardingRenderer::Nsh,
                            window,
                            cx,
                        );
                    });
                });
            }
            SettingsCommand::SetNetworkProxyMode(mode) => {
                self.set_network_proxy_mode(mode, cx);
            }
            SettingsCommand::SetNetworkProxyUrl(url) => {
                let _ = self
                    .workbench
                    .update(cx, |wb, cx| wb.set_network_proxy_url(url, cx));
                cx.notify();
            }
            SettingsCommand::SetNetworkProxyBypass(bypass) => {
                let _ = self
                    .workbench
                    .update(cx, |wb, cx| wb.set_network_proxy_bypass(bypass, cx));
                cx.notify();
            }
            SettingsCommand::TestNetworkProxy => {
                self.test_network_proxy(cx);
            }
            SettingsCommand::SetGatewayUserAgentMode(mode) => {
                self.set_gateway_user_agent_mode(mode, cx);
            }
            SettingsCommand::SetNotificationsEnabled(enabled) => {
                self.set_notifications_enabled(enabled, cx);
            }
            SettingsCommand::SetLocalClientsEnabled(enabled) => {
                self.set_local_clients_enabled(enabled, cx);
            }
            SettingsCommand::RefreshLocalClients => {
                self.read_local_clients(cx);
            }

            // Compute workers
            SettingsCommand::RefreshComputeWorkers => {
                self.refresh_compute_workers(cx);
            }
            SettingsCommand::SetComputeWorkerEnabled { device_id, enabled } => {
                self.set_compute_worker_enabled(device_id, enabled, cx);
            }
            SettingsCommand::CancelComputeJob { job_id } => {
                self.cancel_compute_job(job_id, cx);
            }
            SettingsCommand::CreateComputeWorkerPairing => {
                self.create_compute_worker_pairing(cx);
            }

            // Appearance
            SettingsCommand::SetThemeMode(mode) => {
                self.set_theme(mode, window, cx);
            }
            SettingsCommand::SetThemePair { light_id, dark_id } => match (light_id, dark_id) {
                (Some(light), Some(dark)) => {
                    self.set_theme_pair(&light, &dark, window, cx);
                }
                (Some(light), None) => {
                    self.set_theme_variant(GpuiThemeMode::Light, &light, window, cx);
                }
                (None, Some(dark)) => {
                    self.set_theme_variant(GpuiThemeMode::Dark, &dark, window, cx);
                }
                (None, None) => {}
            },
            SettingsCommand::SetThemeVariant { is_dark, theme_id } => {
                let mode = if is_dark {
                    GpuiThemeMode::Dark
                } else {
                    GpuiThemeMode::Light
                };
                self.set_theme_variant(mode, &theme_id, window, cx);
            }
            SettingsCommand::PickBackgroundImage => {
                self.choose_background_image(window, cx);
            }
            SettingsCommand::ClearBackgroundImage => {
                self.clear_background_image(window, cx);
            }
            SettingsCommand::SetBackgroundImageFit(fit) => {
                self.set_background_image_fit(fit, window, cx);
            }
            SettingsCommand::SetBackgroundImageDimPercent(percent) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    wb.set_background_image_dim(u16::from(percent), window, cx);
                });
                cx.notify();
            }
            SettingsCommand::SetBackgroundImageBlurPercent(percent) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    wb.set_background_image_blur(u16::from(percent), window, cx);
                });
                cx.notify();
            }
            SettingsCommand::SetSidebarFrostedGlass(enabled) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    wb.set_sidebar_frosted_glass(enabled, window, cx);
                });
                cx.notify();
            }
            SettingsCommand::SetSidebarFrostedGlassOpacityPercent(percent) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    wb.set_sidebar_frosted_glass_opacity_percent(percent, cx);
                });
                cx.notify();
            }
            SettingsCommand::SetWindowScalePercent(percent) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    wb.set_window_scale_percent(percent, window, cx);
                });
                cx.notify();
            }
            SettingsCommand::SetReducedMotion(enabled) => {
                self.set_reduced_motion(enabled, cx);
            }
            SettingsCommand::SetShowHomeArena(enabled) => {
                self.set_show_home_arena(enabled, cx);
            }
            SettingsCommand::SetPauseInactiveAnimation(enabled) => {
                self.set_pause_inactive_animation(enabled, cx);
            }
            SettingsCommand::SetHighContrast(enabled) => {
                self.set_high_contrast(enabled, window, cx);
            }
            SettingsCommand::SetInterfaceFontFamily(family) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    wb.set_interface_font_family(family, window, cx);
                });
                cx.notify();
            }
            SettingsCommand::SetInterfaceFontSize(size_px) => {
                let current = self
                    .workbench
                    .read_with(cx, |wb, _| wb.ui_state.appearance.interface_font.size)
                    .unwrap_or(size_px);
                let delta =
                    i16::try_from(size_px).unwrap_or(14) - i16::try_from(current).unwrap_or(14);
                if delta != 0 {
                    self.adjust_interface_font(delta, 0, cx);
                }
            }
            SettingsCommand::SetInterfaceFontWeight(weight) => {
                let current = self
                    .workbench
                    .read_with(cx, |wb, _| wb.ui_state.appearance.interface_font.weight)
                    .unwrap_or(weight);
                let delta =
                    i16::try_from(weight).unwrap_or(400) - i16::try_from(current).unwrap_or(400);
                if delta != 0 {
                    self.adjust_interface_font(0, delta, cx);
                }
            }
            SettingsCommand::SetCodeFontFamily(family) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    wb.set_code_font_family(family, window, cx);
                });
                cx.notify();
            }
            SettingsCommand::SetCodeFontSize(size_px) => {
                let current = self
                    .workbench
                    .read_with(cx, |wb, _| wb.ui_state.appearance.code_font.size)
                    .unwrap_or(size_px);
                let delta =
                    i16::try_from(size_px).unwrap_or(13) - i16::try_from(current).unwrap_or(13);
                if delta != 0 {
                    self.adjust_code_font(delta, 0, cx);
                }
            }
            SettingsCommand::SetCodeFontWeight(weight) => {
                let current = self
                    .workbench
                    .read_with(cx, |wb, _| wb.ui_state.appearance.code_font.weight)
                    .unwrap_or(weight);
                let delta =
                    i16::try_from(weight).unwrap_or(400) - i16::try_from(current).unwrap_or(400);
                if delta != 0 {
                    self.adjust_code_font(0, delta, cx);
                }
            }
            SettingsCommand::SetTerminalLigatures(enabled) => {
                self.set_terminal_ligatures(enabled, cx);
            }
            SettingsCommand::SetTerminalOpacityPercent(percent) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    wb.set_terminal_opacity_percent(percent, cx);
                });
                cx.notify();
            }

            // Layout
            SettingsCommand::SetWorkspaceSurfaceStyle(style) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    if wb.ui_state.appearance.surface_style != style {
                        wb.ui_state.appearance.surface_style = style;
                        wb.appearance_reload_pending = true;
                        wb.queue_ui_state();
                        wb.publish_sidebar_invalidation();
                        cx.notify();
                    }
                });
                cx.notify();
            }
            SettingsCommand::SetSidebarLayoutStyle(style) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    if wb.ui_state.sidebar.layout_style != style {
                        wb.ui_state.sidebar.layout_style = style;
                        if !style.is_activity_rail() && wb.sidebar_auto_collapsed_for_stage {
                            wb.sidebar_auto_collapsed_for_stage = false;
                            wb.ui_state.workbench.sidebar_visible = true;
                        }
                        wb.queue_ui_state();
                        wb.publish_sidebar_invalidation();
                        cx.notify();
                    }
                });
                cx.notify();
            }
            SettingsCommand::SetSidebarMultiInstanceLayout(layout) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    if wb.ui_state.sidebar.multi_instance_layout != layout {
                        wb.ui_state.sidebar.multi_instance_layout = layout;
                        wb.queue_ui_state();
                        wb.publish_sidebar_invalidation();
                        cx.notify();
                    }
                });
                cx.notify();
            }
            SettingsCommand::MoveSidebarTopNavItem { item, move_up } => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    wb.move_sidebar_top_nav_item_in_full_order(item, move_up, cx);
                });
                cx.notify();
            }
            SettingsCommand::SetSidebarTopNavItemVisible { item, visible } => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    wb.set_sidebar_top_nav_item_hidden(item, !visible, cx);
                });
                cx.notify();
            }
            SettingsCommand::SetSidebarHoverPeekEnabled(enabled) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    if wb.ui_state.sidebar.hover_peek_enabled != enabled {
                        wb.ui_state.sidebar.hover_peek_enabled = enabled;
                        if !enabled {
                            wb.close_sidebar_hover_preview();
                        }
                        wb.queue_ui_state();
                        cx.notify();
                    }
                });
                cx.notify();
            }
            SettingsCommand::SetSidebarAutoFollowSession(enabled) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    if wb.ui_state.sidebar.auto_follow_active_session != enabled {
                        wb.ui_state.sidebar.auto_follow_active_session = enabled;
                        wb.queue_ui_state();
                        cx.notify();
                    }
                });
                cx.notify();
            }
            SettingsCommand::SetSidebarShowActivityTime(enabled) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    if wb.ui_state.sidebar.show_session_activity_time != enabled {
                        wb.ui_state.sidebar.show_session_activity_time = enabled;
                        wb.queue_ui_state();
                        wb.publish_sidebar_invalidation();
                        cx.notify();
                    }
                });
                cx.notify();
            }
            SettingsCommand::SetSidebarAutoCollapseOnStage(enabled) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    if wb.ui_state.sidebar.auto_collapse_on_stage_page != enabled {
                        wb.ui_state.sidebar.auto_collapse_on_stage_page = enabled;
                        if !enabled && wb.sidebar_auto_collapsed_for_stage {
                            wb.sidebar_auto_collapsed_for_stage = false;
                            wb.ui_state.workbench.sidebar_visible = true;
                        }
                        wb.queue_ui_state();
                        cx.notify();
                    }
                });
                cx.notify();
            }
            SettingsCommand::SetRightWorkbenchStyle(style) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    if wb.ui_state.right_rail.style != style {
                        wb.ui_state.right_rail.style = style;
                        if style.is_unified_panel() && wb.right_rail_panel_open() {
                            let _ = wb.set_preview_visible_flag(true);
                            wb.close_right_rail(cx);
                        }
                        wb.sync_unified_right_workbench_snapshot(cx);
                        wb.queue_ui_state();
                        cx.notify();
                    }
                });
                cx.notify();
            }
            SettingsCommand::SetRightPanelSplitPolicy(policy) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    if wb.ui_state.right_rail.split_policy != policy {
                        wb.ui_state.right_rail.split_policy = policy;
                        if policy.is_single_column()
                            && wb.preview_panel_open()
                            && wb.right_rail_panel_open()
                        {
                            wb.close_right_rail(cx);
                        }
                        wb.queue_ui_state();
                        cx.notify();
                    }
                });
                cx.notify();
            }
            SettingsCommand::SetRightUnifiedPinFileTree(pinned) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    if wb.ui_state.right_rail.unified_pin_file_tree != pinned {
                        wb.toggle_unified_pinned_file_tree(cx);
                    }
                });
                cx.notify();
            }
            SettingsCommand::MoveRightWorkbenchTool { id, move_up } => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    wb.move_right_workbench_tool(&id, move_up, cx);
                });
                cx.notify();
            }
            SettingsCommand::SetRightWorkbenchToolVisible { id, visible } => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    wb.set_right_workbench_tool_visible(id, visible, cx);
                });
                cx.notify();
            }
            SettingsCommand::ResetRightWorkbenchTools => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    wb.reset_right_workbench_tools(cx);
                });
                cx.notify();
            }
            SettingsCommand::SetBottomTerminalSpan(span) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    if wb.ui_state.workbench.bottom_terminal_span != span {
                        wb.ui_state.workbench.bottom_terminal_span = span;
                        wb.queue_ui_state();
                        cx.notify();
                    }
                });
                cx.notify();
            }
            SettingsCommand::SetTopbarShowHistoryButtons(show) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    if wb.ui_state.workbench.topbar_show_history_buttons != show {
                        wb.ui_state.workbench.topbar_show_history_buttons = show;
                        wb.queue_ui_state();
                        cx.notify();
                    }
                });
                cx.notify();
            }
            SettingsCommand::SetTopbarShowCapabilityPills(show) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    if wb.ui_state.workbench.topbar_show_capability_pills != show {
                        wb.ui_state.workbench.topbar_show_capability_pills = show;
                        wb.queue_ui_state();
                        cx.notify();
                    }
                });
                cx.notify();
            }

            // Workbench
            SettingsCommand::SetSidebarHierarchy(mode) => {
                self.set_sidebar_hierarchy(mode, cx);
            }
            SettingsCommand::ResetSidebarTopNavOrder => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    wb.reset_sidebar_top_nav_order(cx);
                });
                cx.notify();
            }
            SettingsCommand::SetSidebarModeTabOrder(order) => {
                self.set_sidebar_mode_tab_order(order, cx);
            }
            SettingsCommand::SetShowGitChangeCount(enabled) => {
                self.set_show_git_change_count(enabled, cx);
            }
            SettingsCommand::SetDefaultNewSessionLocation(loc) => {
                self.set_default_new_session_location(loc, cx);
            }
            SettingsCommand::ClearProjectLocationOverrides => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    wb.ui_state.sidebar.project_location_preferences.clear();
                    wb.queue_ui_state();
                    cx.notify();
                });
                cx.notify();
            }
            SettingsCommand::SetPreviewWindowMode(mode) => {
                self.set_preview_window_mode(mode, cx);
            }
            SettingsCommand::SetWorkspaceStateScope(scope) => {
                self.set_workspace_state_scope(scope, cx);
            }
            SettingsCommand::SetRememberLayout(enabled) => {
                self.set_workbench_remember_layout(enabled, cx);
            }
            SettingsCommand::ResetWorkbenchLayout => {
                self.reset_layout(cx);
            }
            SettingsCommand::SetEditorAutosaveMode(mode) => {
                self.set_editor_autosave_mode(mode, cx);
            }
            SettingsCommand::SetEditorAutosaveDelayMs(delay_ms) => {
                self.set_editor_autosave_delay_ms(delay_ms, cx);
            }
            SettingsCommand::SetEditorTabDisplayMode(mode) => {
                self.set_editor_tab_display_mode(mode, cx);
            }
            SettingsCommand::SetBotWorkspaceEnabled(enabled) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    wb.set_bot_workspace_enabled(enabled, cx);
                });
                cx.notify();
            }
            SettingsCommand::SetShowBotCreatedWorktrees(show) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    wb.set_show_bot_created_worktrees(show, cx);
                });
                cx.notify();
            }
            SettingsCommand::SetBotShowUnreadBadge(show) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    wb.set_bot_show_unread_badge(show, cx);
                });
                cx.notify();
            }
            SettingsCommand::SetBotInspectorWidth(width) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    wb.set_bot_inspector_width(width as f32, cx);
                });
                cx.notify();
            }
            SettingsCommand::ResetBotSidebarOrganization => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    wb.reset_bot_sidebar_organization(cx);
                });
                cx.notify();
            }
            SettingsCommand::SetRepoHubSidebarDisabled(disabled) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    wb.set_repo_hub_sidebar_disabled(disabled, cx);
                });
                cx.notify();
            }
            SettingsCommand::SetRepoHubDefaultTab(tab) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    wb.set_repo_hub_default_tab(tab, cx);
                });
                cx.notify();
            }
            SettingsCommand::SetRepoHubComposerReferences(enabled) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    wb.set_repo_hub_composer_references(enabled, cx);
                });
                cx.notify();
            }
            SettingsCommand::SetRepoHubGitBranchCard(enabled) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    wb.set_repo_hub_git_branch_card(enabled, cx);
                });
                cx.notify();
            }

            // Session
            SettingsCommand::SetTurnPreviewRail(enabled) => {
                self.set_session_turn_preview_rail(enabled, cx);
            }
            SettingsCommand::SetShowAgentGenerationStatus(enabled) => {
                self.set_show_agent_generation_status(enabled, cx);
            }
            SettingsCommand::SetSessionContentWidth(mode) => {
                let _ = self
                    .workbench
                    .update(cx, |wb, cx| wb.set_session_content_width(mode, cx));
                cx.notify();
            }
            SettingsCommand::SetReasoningDisplayMode(mode) => {
                self.set_reasoning_display_mode(mode, cx);
            }
            SettingsCommand::SetReasoningExpandedByDefault(expanded) => {
                self.set_reasoning_expanded_by_default(expanded, cx);
            }
            SettingsCommand::SetReasoningExpansionMode(mode) => {
                let _ = self
                    .workbench
                    .update(cx, |wb, cx| wb.set_reasoning_expansion_mode(mode, cx));
                cx.notify();
            }
            SettingsCommand::SetEnhancedCommandExecutionDisplay(enabled) => {
                self.set_enhanced_command_execution_display(enabled, cx);
            }
            SettingsCommand::SetEnhancedFileOperationDisplay(enabled) => {
                self.set_enhanced_file_operation_display(enabled, cx);
            }
            SettingsCommand::SetAutoCollapseToolCalls(enabled) => {
                self.set_auto_collapse_tool_calls(enabled, cx);
            }
            SettingsCommand::SetMessageReactionsEnabled(enabled) => {
                self.set_message_reactions_enabled(enabled, cx);
            }
            SettingsCommand::SetAutoUpdateSessionTitle(enabled) => {
                self.set_auto_update_session_title(enabled, cx);
            }
            SettingsCommand::SetPredictSessionInput(enabled) => {
                self.set_predict_session_input(enabled, cx);
            }
            SettingsCommand::SetIntelligentUiMode(mode) => {
                self.set_intelligent_ui_mode(mode, cx);
            }
            SettingsCommand::SetInlineCodeHighlightEnabled(enabled) => {
                self.set_inline_code_highlight_enabled(enabled, cx);
            }
            SettingsCommand::SetFileHoverPreviewEnabled(enabled) => {
                self.set_file_hover_preview_enabled(enabled, cx);
            }
            SettingsCommand::SetComposerQueueMode(mode) => {
                self.set_queue_send_mode(mode, cx);
            }
            SettingsCommand::SetComposerSendKey(key) => {
                self.set_message_send_key(key, window, cx);
            }
            SettingsCommand::SetAutoContinueEnabledByDefault(enabled) => {
                self.set_auto_continue_default_for_all(enabled, cx);
            }
            SettingsCommand::ClearAutoContinueOverrides => {
                self.clear_auto_continue_preferences(cx);
            }
            SettingsCommand::SetNotifyAgentCompleted(enabled) => {
                self.set_notification_kind(NotificationKind::Completed, enabled, cx);
            }
            SettingsCommand::SetNotifyAgentNeedsInput(enabled) => {
                self.set_notification_kind(NotificationKind::NeedsInput, enabled, cx);
            }
            SettingsCommand::SetNotifyAgentFailed(enabled) => {
                self.set_notification_kind(NotificationKind::Failed, enabled, cx);
            }
            SettingsCommand::ClearRememberedRuntime => {
                self.clear_runtime_preferences(cx);
            }
            SettingsCommand::OpenAgentManagement => {
                self.close_settings_and_dialogs(window, cx);
                let workbench = self.workbench.clone();
                cx.defer(move |cx| {
                    let _ = workbench.update(cx, |wb, cx| wb.open_management(cx));
                });
            }

            // Archived
            SettingsCommand::SetAutoArchiveAfterDays(days) => {
                self.set_auto_archive_after_days(days, cx);
            }
            SettingsCommand::RefreshArchived => {
                self.request_archived_sessions_load(cx);
            }
            SettingsCommand::LoadMoreArchived => {
                let _ = self
                    .workbench
                    .update(cx, |wb, cx| wb.load_more_archived_sessions(cx));
                cx.notify();
            }
            SettingsCommand::RestoreArchivedSession(id) => {
                if let Some(sid) = archived_session_id(id) {
                    self.restore_archived_session(sid, cx);
                }
            }
            SettingsCommand::RestoreArchivedSessionAndOpen(id) => {
                if let Some(sid) = archived_session_id(id) {
                    self.restore_archived_session_and_open(sid, window, cx);
                }
            }
            SettingsCommand::RestoreArchivedFolder(id) => {
                self.restore_archived_folder(id, cx);
            }
            SettingsCommand::RestoreArchivedGroup(id) => {
                self.restore_archived_group(id, cx);
            }
            SettingsCommand::DeleteArchivedSession(id) => {
                self.handle_nsh_delete_archived_session(id, cx);
            }
            SettingsCommand::DeleteArchivedFolder(id) => {
                let _ = self
                    .workbench
                    .update(cx, |wb, cx| wb.delete_archived_folder(&id, cx));
                cx.notify();
            }
            SettingsCommand::DeleteArchivedGroup(id) => {
                let _ = self
                    .workbench
                    .update(cx, |wb, cx| wb.delete_archived_group(&id, cx));
                cx.notify();
            }
            SettingsCommand::RestoreSelectedArchived(keys) => {
                let _ = self
                    .workbench
                    .update(cx, |wb, cx| wb.restore_archived_selection(keys, cx));
                cx.notify();
            }
            SettingsCommand::DeleteSelectedArchived(keys) => {
                let _ = self
                    .workbench
                    .update(cx, |wb, cx| wb.delete_archived_selection(keys, cx));
                cx.notify();
            }
            SettingsCommand::DeleteAllArchived => {
                self.archived_preview = None;
                let _ = self
                    .workbench
                    .update(cx, |wb, cx| wb.delete_all_archived_sessions(cx));
                cx.notify();
            }
            SettingsCommand::OpenArchivedSessionPreview(id) => {
                self.open_archived_session_preview(id, cx);
            }
            SettingsCommand::LoadOlderArchivedPreview(id) => {
                if self
                    .archived_preview
                    .as_ref()
                    .is_some_and(|preview| preview.session.id.as_str() == id)
                {
                    self.load_older_archived_preview_items(cx);
                }
            }
            SettingsCommand::CloseArchivedSessionPreview => {
                self.archived_preview = None;
                cx.notify();
            }

            // Helper AI
            SettingsCommand::SetHelperAiSource(source) => {
                self.set_helper_ai_source(source, cx);
            }
            SettingsCommand::SetHelperAiGatewayModel(model) => {
                self.update_helper_ai(|state| state.gateway_model = model, cx);
            }
            SettingsCommand::SetHelperAiProviderProfile(profile_id) => {
                self.set_helper_ai_provider(profile_id, cx);
            }
            SettingsCommand::SetHelperAiProviderModel(model) => {
                self.update_helper_ai(|state| state.provider_model = model, cx);
            }
            SettingsCommand::SetHelperAiAgentId(agent_id) => {
                self.set_helper_ai_agent(agent_id, cx);
            }
            SettingsCommand::SetHelperAiAgentModel(model) => {
                self.update_helper_ai(|state| state.agent_model = model, cx);
            }
            SettingsCommand::SetHelperAiTemperatureTenths(tenths) => {
                let clamped = tenths.min(20);
                self.update_helper_ai(|state| state.temperature_tenths = clamped, cx);
            }
            SettingsCommand::SetHelperAiMaxOutputTokens(tokens) => {
                self.update_helper_ai(|state| state.max_output_tokens = tokens, cx);
            }
            SettingsCommand::SetHelperAiTimeoutSecs(secs) => {
                let clamped = secs.clamp(5, 120);
                self.update_helper_ai(|state| state.timeout_secs = clamped, cx);
            }
            SettingsCommand::SetHelperAiIncludeProjectContext(include) => {
                self.update_helper_ai(|state| state.include_project_context = include, cx);
            }
            SettingsCommand::RefreshHelperAiCatalog => {
                self.load_helper_ai_catalog(cx);
            }
            SettingsCommand::TestHelperAi => {
                self.run_helper_ai_test(cx);
            }

            // Terminal
            SettingsCommand::SetTerminalOpenMode(mode) => {
                self.set_terminal_open_mode(mode, cx);
            }
            SettingsCommand::SetTerminalShell(shell) => {
                self.set_terminal_shell(shell, cx);
            }
            SettingsCommand::SetTerminalWorkingDirectory(dir) => {
                self.set_terminal_working_directory(dir, cx);
            }

            // Browser
            SettingsCommand::SetBrowserLinkOpenMode(mode) => {
                self.set_browser_link_open_mode(mode, cx);
            }
            SettingsCommand::SetBrowserStartPage(page) => {
                self.set_browser_start_page(page, cx);
            }
            SettingsCommand::SetBrowserStartPageUrl(url) => {
                self.set_browser_start_page_url(url, cx);
            }
            SettingsCommand::SetBrowserSearchEngine(engine) => {
                self.set_browser_search_engine(engine, cx);
            }
            SettingsCommand::SetBrowserSearchEngineUrl(url) => {
                self.set_browser_search_engine_url(url, cx);
            }
            SettingsCommand::SetBrowserCaptureQuality(quality) => {
                self.set_browser_capture_quality(quality, cx);
            }
            SettingsCommand::SetBrowserDownloadsEnabled(enabled) => {
                self.set_browser_downloads_enabled(enabled, cx);
            }
            SettingsCommand::ScanBrowserProfiles => {
                self.start_browser_profile_scan(cx);
            }
            SettingsCommand::ImportBrowserProfile {
                browser_id,
                profile_dir,
            } => {
                self.start_browser_login_import(browser_id, profile_dir, cx);
            }
            SettingsCommand::ClearBrowserData => {
                self.start_browser_data_clear(cx);
            }

            // Computer
            SettingsCommand::SetComputerEnabled(enabled) => {
                self.handle_nsh_set_computer_enabled(enabled, cx);
            }
            SettingsCommand::SetComputerVirtualDesktop(enabled) => {
                let _ = self
                    .workbench
                    .update(cx, |wb, cx| wb.set_computer_virtual_desktop(enabled, cx));
                cx.notify();
            }
            SettingsCommand::InstallComputerDriver => {
                let _ = self
                    .workbench
                    .update(cx, |wb, cx| wb.install_computer_driver(cx));
                cx.notify();
            }
            SettingsCommand::InstallPinnedComputerDriver => {
                let _ = self
                    .workbench
                    .update(cx, |wb, cx| wb.install_pinned_computer_driver(cx));
                cx.notify();
            }
            SettingsCommand::UpgradeComputerDriver => {
                let _ = self
                    .workbench
                    .update(cx, |wb, cx| wb.upgrade_computer_driver(cx));
                cx.notify();
            }
            SettingsCommand::RollbackComputerDriver => {
                let _ = self
                    .workbench
                    .update(cx, |wb, cx| wb.rollback_computer_driver(cx));
                cx.notify();
            }
            SettingsCommand::SetComputerDriverPinned(pinned) => {
                let _ = self
                    .workbench
                    .update(cx, |wb, cx| wb.set_computer_driver_pinned(pinned, cx));
                cx.notify();
            }
            SettingsCommand::RecheckComputerDriver => {
                let _ = self
                    .workbench
                    .update(cx, |wb, cx| wb.detect_computer_driver(cx));
                cx.notify();
            }
            SettingsCommand::OpenComputerPanel => {
                let _ = self
                    .workbench
                    .update(cx, |wb, cx| wb.open_computer_panel(cx));
                cx.notify();
            }
            SettingsCommand::SetComputerPanelMode(mode) => {
                let _ = self
                    .workbench
                    .update(cx, |wb, cx| wb.set_computer_panel_mode(mode, cx));
                cx.notify();
            }
            SettingsCommand::SetComputerAutoOpenPanel(enabled) => {
                let _ = self
                    .workbench
                    .update(cx, |wb, cx| wb.set_computer_auto_open_panel(enabled, cx));
                cx.notify();
            }
            SettingsCommand::SetComputerAutoOpenPanelInSayGo(enabled) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    wb.set_computer_auto_open_panel_in_saygo(enabled, cx)
                });
                cx.notify();
            }
            SettingsCommand::SetComputerApprovalPolicy(policy) => {
                let _ = self
                    .workbench
                    .update(cx, |wb, cx| wb.set_computer_approval_policy(policy, cx));
                cx.notify();
            }
            SettingsCommand::SetComputerAllowSelfTarget(allowed) => {
                let _ = self
                    .workbench
                    .update(cx, |wb, cx| wb.set_computer_allow_self_target(allowed, cx));
                cx.notify();
            }
            SettingsCommand::SetComputerCallTimeoutMs(ms) => {
                let _ = self
                    .workbench
                    .update(cx, |wb, cx| wb.set_computer_call_timeout(ms, cx));
                cx.notify();
            }
            SettingsCommand::SetComputerWaylandOptIn(opt) => {
                let _ = self
                    .workbench
                    .update(cx, |wb, cx| wb.set_computer_wayland_opt_in(opt, cx));
                cx.notify();
            }

            // Phone
            SettingsCommand::RefreshPhoneDevices => {
                self.refresh_phone_devices(cx);
            }
            SettingsCommand::SetPhoneDeviceAllowed { device_id, allowed } => {
                self.set_phone_device_allowed(device_id, allowed, cx);
            }
            SettingsCommand::RenamePhoneDevice { device_id, name } => {
                self.rename_phone_device(device_id, name, cx);
            }
            SettingsCommand::RevokePhoneDevice(device_id) => {
                self.revoke_phone_device(device_id, cx);
            }
            SettingsCommand::RestorePhoneDevice(device_id) => {
                self.restore_phone_device(device_id, cx);
            }
            SettingsCommand::DeletePhoneDevice(device_id) => {
                self.delete_phone_device(device_id, cx);
            }
            SettingsCommand::OpenPhonePairing => {
                self.close_settings_and_dialogs(window, cx);
                let workbench = self.workbench.clone();
                window.defer(cx, move |window, cx| {
                    let _ = workbench.update(cx, |wb, cx| {
                        wb.open_pairing(window, cx);
                    });
                });
            }
            SettingsCommand::SetPhoneLivePreviewEnabled(enabled) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    let mut next = wb.ui_state.phone.clone();
                    next.live_preview_enabled = enabled;
                    wb.set_phone_preferences(next, cx);
                });
                cx.notify();
            }
            SettingsCommand::SetPhoneLivePreviewRoute(route) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    let mut next = wb.ui_state.phone.clone();
                    next.live_preview_route = route;
                    wb.set_phone_preferences(next, cx);
                });
                cx.notify();
            }
            SettingsCommand::SetPhoneLivePreviewMaxWidth(width) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    let mut next = wb.ui_state.phone.clone();
                    next.live_preview_max_width = width;
                    wb.set_phone_preferences(next, cx);
                });
                cx.notify();
            }

            // Speech
            SettingsCommand::SetSpeechEnabled(enabled) => {
                self.handle_nsh_set_speech_enabled(enabled, cx);
            }
            SettingsCommand::SetSpeechSttSource(source) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    wb.ui_state.speech.stt_source = source;
                    wb.ui_state.speech.normalize();
                    wb.queue_ui_state();
                    cx.notify();
                });
                cx.notify();
            }
            SettingsCommand::SetSpeechBuiltinModel(model_id) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    wb.ui_state.speech.builtin_model_id = model_id;
                    wb.ui_state.speech.normalize();
                    wb.queue_ui_state();
                    cx.notify();
                });
                cx.notify();
            }
            SettingsCommand::SetSpeechAcceleration(acceleration) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    wb.set_speech_acceleration(acceleration, cx);
                });
                cx.notify();
            }
            SettingsCommand::SetSpeechIdleUnloadSecs(secs) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    wb.ui_state.speech.idle_unload_secs = secs;
                    wb.ui_state.speech.normalize();
                    wb.queue_ui_state();
                    cx.notify();
                });
                cx.notify();
            }
            SettingsCommand::SetSpeechLocalBaseUrl(url) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    wb.ui_state.speech.local_base_url = url;
                    wb.ui_state.speech.normalize();
                    wb.queue_ui_state();
                    cx.notify();
                });
                cx.notify();
            }
            SettingsCommand::SetSpeechProvider { profile_id, model } => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    wb.ui_state.speech.provider_profile_id = profile_id;
                    wb.ui_state.speech.provider_model = model;
                    wb.ui_state.speech.normalize();
                    wb.queue_ui_state();
                    cx.notify();
                });
                cx.notify();
            }
            SettingsCommand::SetSpeechLanguage(language) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    wb.ui_state.speech.language = language;
                    wb.ui_state.speech.normalize();
                    wb.queue_ui_state();
                    cx.notify();
                });
                cx.notify();
            }
            SettingsCommand::DownloadSpeechModel(model_id) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    wb.download_speech_model(model_id, cx);
                });
                cx.notify();
            }
            SettingsCommand::CancelSpeechDownload => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    wb.cancel_speech_download(cx);
                });
                cx.notify();
            }
            SettingsCommand::LinkSpeechLocalModel(model_id) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    wb.link_speech_local_model(model_id, cx);
                });
                cx.notify();
            }
            SettingsCommand::DeleteSpeechModel(model_id) => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    wb.delete_speech_model(model_id, cx);
                });
                cx.notify();
            }
            SettingsCommand::UnloadSpeechWorker => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    wb.unload_speech_worker(cx);
                });
                cx.notify();
            }
            SettingsCommand::RefreshSpeechStatus => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    wb.refresh_speech_status(cx);
                });
                cx.notify();
            }

            // Shortcuts
            SettingsCommand::SaveShortcut { action, binding } => {
                let _ = self.set_shortcut(action, binding, cx);
            }
            SettingsCommand::ResetShortcut(action) => {
                let _ = self.set_shortcut(action, String::new(), cx);
            }
            SettingsCommand::ResetAllShortcuts => {
                let _ = self.workbench.update(cx, |wb, cx| {
                    clear_shortcut_overrides(&mut wb.ui_state.keyboard.shortcuts, cx);
                    wb.queue_ui_state();
                    cx.notify();
                });
                self.shortcut_note = None;
                cx.notify();
            }
            SettingsCommand::ClearShortcutValidationError => {
                self.shortcut_note = None;
                cx.notify();
            }

            // Connections
            SettingsCommand::ConnectionsRefreshDiscovery => {
                self.load_connections_discovery(cx);
            }
            SettingsCommand::ConnectionsProbeAndAddSsh(alias) => {
                self.probe_connections_host(alias, cx);
            }
            SettingsCommand::ConnectionsLoadWslDistros => {
                self.load_wsl_distros(cx);
            }
            SettingsCommand::ConnectionsConnectWsl { distro, port_raw } => {
                self.start_wsl_connection(distro, port_raw, cx);
            }
            SettingsCommand::ConnectionsCloseWslDialog => {
                self.connections_wsl_open = false;
                self.connections_wsl_checking = false;
                self.connections_wsl_check_error = None;
                self.connections_wsl_check_generation =
                    self.connections_wsl_check_generation.wrapping_add(1);
                cx.notify();
            }
            SettingsCommand::ConnectionsSubmitPairing { entry, server_url } => {
                self.submit_pairing_entry(entry, server_url, cx);
            }
            SettingsCommand::ConnectionsClosePairingDialog => {
                self.connections_pairing_open = false;
                self.connections_pairing_busy = false;
                self.connections_pairing_error = None;
                cx.notify();
            }
            SettingsCommand::ConnectionsGenerateBootstrap(user) => {
                self.generate_bootstrap_command(user, cx);
            }
            SettingsCommand::ConnectionsClearBootstrap => {
                self.bootstrap_command = None;
                self.bootstrap_error = None;
                cx.notify();
            }
            SettingsCommand::ConnectionsOpenEditSsh(profile_id) => {
                self.open_connections_edit_dialog(profile_id, window, cx);
            }
            SettingsCommand::ConnectionsConnectOrReconnect { id, transport } => {
                self.reconnect_connection_row(id, transport, cx);
            }
            SettingsCommand::ConnectionsDisconnect { id, transport } => {
                self.disconnect_connection_row(id, transport, cx);
            }
            SettingsCommand::ConnectionsUpdateSshRuntime(profile_id) => {
                let workbench = self.workbench.clone();
                cx.defer(move |cx| {
                    let _ = workbench.update(cx, |wb, cx| {
                        wb.start_ssh_runtime_upgrade(profile_id, cx);
                    });
                });
            }
            SettingsCommand::ConnectionsUninstallSshRuntime {
                profile_id,
                remove_home,
            } => {
                let workbench = self.workbench.clone();
                cx.defer(move |cx| {
                    let _ = workbench.update(cx, |wb, cx| {
                        wb.uninstall_ssh_runtime(profile_id, remove_home, cx);
                    });
                });
            }
            SettingsCommand::ConnectionsRemove { id, transport } => match transport {
                ConnectionTransport::Ssh => self.remove_ssh_connection(&id, cx),
                ConnectionTransport::Wsl => self.remove_wsl_connection(&id, cx),
                ConnectionTransport::Direct => {
                    let workbench = self.workbench.clone();
                    cx.defer(move |cx| {
                        let _ = workbench.update(cx, |wb, cx| wb.remove_runtime(id, cx));
                    });
                }
            },
            SettingsCommand::ConnectionsResumeSshProvisioning(profile_id)
            | SettingsCommand::ConnectionsRetrySshProvisioning(profile_id) => {
                self.connections_progress_dismissed = None;
                self.connections_progress_open = true;
                let workbench = self.workbench.clone();
                cx.defer(move |cx| {
                    let _ = workbench.update(cx, |wb, cx| {
                        wb.start_ssh_profile_provisioning(profile_id, cx);
                    });
                });
                cx.notify();
            }
            SettingsCommand::ConnectionsCancelSshProvisioning => {
                let workbench = self.workbench.clone();
                cx.defer(move |cx| {
                    let _ = workbench.update(cx, |wb, cx| wb.cancel_ssh_provisioning(cx));
                });
            }
            SettingsCommand::ConnectionsOpenSshProgress(profile_id) => {
                if self
                    .connections_snapshot
                    .as_ref()
                    .is_some_and(|snapshot| snapshot.profile_id == profile_id)
                {
                    self.connections_progress_dismissed = None;
                    self.connections_progress_open = true;
                    cx.notify();
                }
            }
            SettingsCommand::ConnectionsCloseSshProgress => {
                self.close_connections_progress_dialog();
                cx.notify();
            }
            SettingsCommand::ConnectionsRequestSshLog(profile_id) => {
                self.request_ssh_log(profile_id, cx);
            }
            SettingsCommand::ConnectionsCloseSshLog => {
                self.connections_log_view = None;
                cx.notify();
            }
            SettingsCommand::ConnectionsOpenWslProgress => {
                self.connections_wsl_progress_dismissed = None;
                self.connections_wsl_progress_open = true;
                cx.notify();
            }
            SettingsCommand::ConnectionsCloseWslProgress => {
                self.close_connections_wsl_progress_dialog();
                cx.notify();
            }
            SettingsCommand::ConnectionsRetryWslProvisioning { distro, port } => {
                self.connections_wsl_progress_dismissed = None;
                self.connections_wsl_progress_open = true;
                let workbench = self.workbench.clone();
                cx.defer(move |cx| {
                    let _ = workbench.update(cx, |wb, cx| {
                        wb.provision_wsl_distro(distro, port, cx);
                    });
                });
                cx.notify();
            }

            // Operator Access
            SettingsCommand::OperatorRefresh => {
                OperatorAccessController::reload(self, cx);
            }
            SettingsCommand::OperatorSaveConfig {
                enabled,
                bind_address,
                port,
                public_mode,
                allowed_hosts_csv,
                allowed_origins_csv,
                default_rate_limit_per_minute,
            } => {
                OperatorAccessController::save_config(
                    self,
                    enabled,
                    bind_address,
                    port,
                    public_mode,
                    allowed_hosts_csv,
                    allowed_origins_csv,
                    default_rate_limit_per_minute,
                    cx,
                );
            }
            SettingsCommand::OperatorIssueToken {
                name,
                scopes,
                ttl_days,
                default_approval_policy,
                allowed_workspaces_csv,
                allowed_agents_csv,
                rate_limit_per_minute,
            } => {
                OperatorAccessController::issue_token(
                    self,
                    name,
                    scopes,
                    ttl_days,
                    default_approval_policy,
                    allowed_workspaces_csv,
                    allowed_agents_csv,
                    rate_limit_per_minute,
                    cx,
                );
            }
            SettingsCommand::OperatorUpdatePrincipal {
                principal_id,
                name,
                scopes,
                default_approval_policy,
                allowed_workspaces_csv,
                allowed_agents_csv,
                rate_limit_per_minute,
            } => {
                OperatorAccessController::update_principal(
                    self,
                    principal_id,
                    name,
                    scopes,
                    default_approval_policy,
                    allowed_workspaces_csv,
                    allowed_agents_csv,
                    rate_limit_per_minute,
                    cx,
                );
            }
            SettingsCommand::OperatorRevealSecret(principal_id) => {
                OperatorAccessController::reveal_secret(self, principal_id, cx);
            }
            SettingsCommand::OperatorCopySecret(principal_id) => {
                OperatorAccessController::copy_secret(self, principal_id, cx);
            }
            SettingsCommand::OperatorHideSecret(principal_id) => {
                self.operator_access.hide_secret(&principal_id);
                cx.notify();
            }
            SettingsCommand::OperatorRotateToken(principal_id) => {
                OperatorAccessController::rotate_token(self, principal_id, cx);
            }
            SettingsCommand::OperatorRevokePrincipal(principal_id) => {
                OperatorAccessController::revoke_principal(self, principal_id, cx);
            }
            SettingsCommand::OperatorDeletePrincipal(principal_id) => {
                OperatorAccessController::delete_principal(self, principal_id, cx);
            }
            SettingsCommand::OperatorDismissIssuedBanner => {
                self.operator_access.dismiss_issued_banner();
                cx.notify();
            }

            // IM Channels
            SettingsCommand::ImChannelsRefresh => {
                ImChannelsController::reload(self, cx);
            }
            SettingsCommand::ImChannelsCreateTelegram {
                name,
                bot_token,
                chat_id,
                topic_mode,
            } => {
                ImChannelsController::create_telegram(
                    self, name, bot_token, chat_id, topic_mode, cx,
                );
            }
            SettingsCommand::ImChannelsCreatePlugin {
                name,
                plugin_id,
                channel_id,
                chat_id,
                require_mention_in_groups,
            } => {
                ImChannelsController::create_plugin(
                    self,
                    name,
                    plugin_id,
                    channel_id,
                    chat_id,
                    require_mention_in_groups,
                    cx,
                );
            }
            SettingsCommand::ImChannelsSetEnabled {
                channel_id,
                enabled,
            } => {
                ImChannelsController::set_enabled(self, channel_id, enabled, cx);
            }
            SettingsCommand::ImChannelsTest(channel_id) => {
                ImChannelsController::test_channel(self, channel_id, cx);
            }
            SettingsCommand::ImChannelsDelete(channel_id) => {
                ImChannelsController::delete_channel(self, channel_id, cx);
            }
            SettingsCommand::ImChannelsGeneratePairingCode(channel_id) => {
                ImChannelsController::generate_pairing_code(self, channel_id, cx);
            }
            SettingsCommand::ImChannelsRevokeIdentity {
                channel_id,
                identity_id,
            } => {
                ImChannelsController::revoke_identity(self, channel_id, identity_id, cx);
            }
            SettingsCommand::ImChannelsUnbindSession {
                channel_id,
                binding_id,
            } => {
                ImChannelsController::unbind_session(self, channel_id, binding_id, cx);
            }
            SettingsCommand::ImChannelsSetDefaultSession {
                channel_id,
                session_id,
            } => {
                ImChannelsController::set_default_session(self, channel_id, session_id, cx);
            }
            SettingsCommand::ImChannelsSetReplyLanguage {
                channel_id,
                language,
            } => {
                ImChannelsController::set_reply_language(self, channel_id, language, cx);
            }

            // Data & Diagnostics
            SettingsCommand::RefreshStorageUsage => {
                self.storage_usage_state = SettingsStorageUsageState::Unloaded;
                self.start_storage_usage_probe(cx);
                cx.notify();
            }
            SettingsCommand::ClearSessionsAndAttachments => {
                self.clear_storage_data(StorageCleanupKind::SessionsAndAttachments, cx);
            }
            SettingsCommand::ClearTerminalData => {
                self.clear_storage_data(StorageCleanupKind::Terminals, cx);
            }
            SettingsCommand::OpenDataDirectory => {
                self.handle_nsh_open_data_directory(cx);
            }
            SettingsCommand::ImportRcData => {
                let _ = self.workbench.update(cx, |wb, cx| wb.begin_rc_import(cx));
            }
            SettingsCommand::ClearDiagnosticData => {
                self.clear_storage_data(StorageCleanupKind::Diagnostics, cx);
            }
            SettingsCommand::OpenUsageStatistics => {
                self.close_settings_and_dialogs(window, cx);
                let workbench = self.workbench.clone();
                cx.defer(move |cx| {
                    let _ = workbench.update(cx, |wb, cx| wb.open_usage(None, cx));
                });
            }
            SettingsCommand::OpenDiagnosticsManagement => {
                self.close_settings_and_dialogs(window, cx);
                let workbench = self.workbench.clone();
                cx.defer(move |cx| {
                    let _ = workbench.update(cx, |wb, cx| wb.open_management(cx));
                });
            }

            // Developer
            SettingsCommand::SetShowFpsMonitor(enabled) => {
                self.set_show_fps_monitor(enabled, window, cx);
            }
            SettingsCommand::SetImChannelsBeta(enabled) => {
                self.set_im_channels_beta(enabled, cx);
            }
            SettingsCommand::SetWorkflowsBeta(enabled) => {
                self.set_workflows_beta(enabled, cx);
            }

            // About
            SettingsCommand::AboutTriggerUpdateAction => {
                self.handle_nsh_about_update_action(cx);
            }
            SettingsCommand::SetUpdateChannel(pref) => {
                self.set_update_channel(pref, cx);
            }
            SettingsCommand::SetAutoUpdate(enabled) => {
                self.set_auto_update(enabled, cx);
            }
            SettingsCommand::SetShowUpdatePrompts(enabled) => {
                self.set_show_update_prompts(enabled, cx);
            }
            SettingsCommand::OpenWhatsNew => {
                self.close_settings_and_dialogs(window, cx);
                let workbench = self.workbench.clone();
                window.defer(cx, move |window, cx| {
                    let _ = workbench.update(cx, |wb, cx| {
                        wb.open_whats_new_manual(window, cx);
                    });
                });
            }
            SettingsCommand::SetShowWhatsNewAfterUpdate(enabled) => {
                self.set_show_whats_new_after_update(enabled, cx);
            }
            SettingsCommand::SetAgentUpdatesAutoCheck(enabled) => {
                self.set_agent_updates_auto_check(enabled, cx);
            }
            SettingsCommand::SetAgentUpdatesCheckInterval(interval) => {
                self.set_agent_updates_check_interval(interval, cx);
            }
            SettingsCommand::SetAgentUpdatesShowPrompts(enabled) => {
                self.set_agent_updates_show_prompts(enabled, cx);
            }
            SettingsCommand::SetAgentUpdatesNotifyOs(enabled) => {
                self.set_agent_updates_notify_os(enabled, cx);
            }
            SettingsCommand::SetAgentUpdatesAutoMode(mode) => {
                self.set_agent_updates_auto_mode(mode, cx);
            }
            SettingsCommand::CheckAgentUpdatesNow => {
                self.check_agent_updates_now(cx);
            }
        }
    }

    fn handle_nsh_delete_archived_session(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(sid) = archived_session_id(id) else {
            return;
        };
        if self
            .archived_preview
            .as_ref()
            .is_some_and(|p| p.session.id == sid)
        {
            self.archived_preview = None;
        }
        let _ = self
            .workbench
            .update(cx, |wb, cx| wb.delete_session(sid, cx));
        cx.notify();
    }

    fn handle_nsh_set_computer_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let driver_gate = self
            .workbench
            .read_with(cx, |wb, _| {
                let status = wb.computer_status();
                let computer = wb.computer_settings();
                computer_readiness(
                    wb.computer_runtime.is_some(),
                    &status.driver,
                    status.availability.as_ref(),
                    computer.enabled,
                )
                .installs_driver()
            })
            .unwrap_or(false);
        if enabled && driver_gate {
            self.notify_settings_operation(
                SettingsOperationNotice::info(computer_driver_gate_tip()),
                cx,
            );
        } else {
            let _ = self
                .workbench
                .update(cx, |wb, cx| wb.set_computer_enabled(enabled, cx));
        }
        cx.notify();
    }

    fn handle_nsh_set_speech_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let _ = self.workbench.update(cx, |wb, cx| {
            wb.ui_state.speech.enabled = enabled;
            if enabled && wb.ui_state.speech.stt_source == vibex_desktop_model::SpeechSttSource::Off
            {
                wb.ui_state.speech.stt_source = vibex_desktop_model::SpeechSttSource::Builtin;
            }
            wb.ui_state.speech.normalize();
            wb.queue_ui_state();
            cx.notify();
        });
        cx.notify();
    }

    fn handle_nsh_open_data_directory(&mut self, cx: &mut Context<Self>) {
        let home = self
            .workbench
            .read_with(cx, |wb, _| {
                wb.local_authority()
                    .map(|runtime| runtime.config().home_dir.clone())
            })
            .ok()
            .flatten();
        if let Some(path) = home {
            let _ = reveal_path_in_file_manager(&path);
        } else {
            self.notify_settings_operation(
                SettingsOperationNotice::info(locale::text(
                    "The data directory lives on the remote host.",
                    "当前连接的是远程实例，数据目录位于远端主机上。",
                    "目前連線的是遠端執行階段，資料目錄位於遠端主機上。",
                )),
                cx,
            );
        }
    }

    fn handle_nsh_about_update_action(&mut self, cx: &mut Context<Self>) {
        let state = self
            .workbench
            .read_with(cx, |wb, _| wb.update_snapshot.state.clone())
            .ok();
        if let Some(state) = state {
            match state {
                UpdateState::Idle => {
                    let _ = self
                        .workbench
                        .update(cx, |wb, cx| wb.request_update_check(cx));
                }
                UpdateState::Available { .. } => {
                    let _ = self
                        .workbench
                        .update(cx, |wb, cx| wb.request_update_download(cx));
                }
                UpdateState::Staged { .. } => {
                    let _ = self
                        .workbench
                        .update(cx, |wb, cx| wb.request_update_install(cx));
                }
                UpdateState::RestartRequired { .. } => {
                    let _ = self
                        .workbench
                        .update(cx, |wb, cx| wb.restart_after_update(cx));
                }
                UpdateState::Unsupported { release, .. } => {
                    let _ = open_external_url(release.notes_url.as_str());
                }
                UpdateState::Error { failure, release }
                    if failure.code != "app_update_verification_key_unavailable" =>
                {
                    let retry_download = release.is_some();
                    let _ = self.workbench.update(cx, |wb, cx| {
                        if retry_download {
                            wb.request_update_download(cx);
                        } else {
                            wb.request_update_check(cx);
                        }
                    });
                }
                _ => {}
            }
        }
    }
}

impl Render for FoundationSettings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_nsh_host(window, cx);
        let Some(host) = self.nsh_host.as_ref() else {
            return div().size_full().into_any_element();
        };

        div()
            .id("foundation-settings")
            .key_context("SettingsDialog")
            .track_focus(&self.focus_handle)
            .size_full()
            .min_w_0()
            .min_h_0()
            .rounded(px(SETTINGS_DIALOG_RADIUS))
            .overflow_hidden()
            .on_action(cx.listener(|this, _: &FocusSettingsSearch, window, cx| {
                this.focus_settings_search(window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenConversationFind, window, cx| {
                this.focus_settings_search(window, cx);
            }))
            .child(
                host.nsh_view
                    .clone()
                    .cached(gpui::StyleRefinement::default().size_full()),
            )
            .into_any_element()
    }
}

pub(in crate::app) fn resolve_initial_new_session_open(
    currently_open: bool,
    sessions_empty: bool,
    startup_destination: StartupDestination,
) -> bool {
    currently_open || sessions_empty || startup_destination == StartupDestination::NewSession
}

/// Whether removing the open session sends the workbench to the New Session
/// home.
///
/// Only the Agent tab draws that session — and the "create or select a session"
/// placeholder that would take its place — so only a removal made from there
/// navigates. An archive the background pass runs while the reader is in
/// settings leaves them on the page they are reading.
pub(in crate::app) fn session_removal_opens_new_session_home(active_tab: &str) -> bool {
    active_tab == "agent"
}

/// Whether `value` is a single chord gpui can bind on `os`, which is what
/// resolves a `secondary-` modifier to Command or Control.
pub(in crate::app) fn shortcut_is_valid(value: &str, os: gpui::OperatingSystem) -> bool {
    !value.is_empty()
        && value.len() <= 80
        && !value.chars().any(char::is_whitespace)
        && !value.chars().any(char::is_control)
        && Keystroke::parse_with_os(value, os).is_ok()
}

/// The new-session page's sentence, with the Agent that will answer it inside
/// the line.
///
/// The page's chips name the model and the mode it will run with, and neither
/// names the Agent — the Agent is the choice the page exists to make, so the
/// sentence carries its mark, in the place the reader's language leaves for it.
/// The split itself is [`SharedLocale::new_session_slogan`], shared with the
/// phone and the terminal so the mark lands in the same place in every client.
///
/// The line is one voice: the words and the connector are drawn at the title's
/// own size, weight and ink, and only the Agent's mark stands out of it. The
/// mark is the shortest way into the Agent's own settings, so it is a control
/// with a tooltip that says where it leads.
///
/// A page with no Agent chosen yet says only the sentence: naming one before
/// the reader has picked it would answer a question the page is still asking.
pub(in crate::app) fn new_session_slogan_line(
    this: &mut VibexWorkbench,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let locale = locale::shared_locale();
    let (lead, connector, trail) = locale.new_session_slogan();
    let agent = this
        .new_session_agent_id
        .as_ref()
        .and_then(|id| this.agent_snapshot(id));
    let spoken = locale.new_session_slogan_spoken(agent.as_ref().map(|agent| agent.label.as_str()));
    // The cut *clones* while it runs rather than being taken, because the pair
    // has to stay in the tree for the whole timeline: `with_animation` schedules
    // its own frames only for as long as its element is mounted, so a swap that
    // was consumed by the first frame would unmount the animation and leave the
    // page on the new mark with a single frame of the cut played. It is cleared
    // here instead, once the timeline has run, which is also what lets a later
    // repaint draw the resting mark.
    let swap = if agent.is_some() {
        if this
            .new_session_logo_swap
            .as_ref()
            .is_some_and(|swap| swap.settled())
        {
            this.new_session_logo_swap = None;
        }
        this.new_session_logo_swap.clone()
    } else {
        this.new_session_logo_swap = None;
        None
    };
    let words = |text: &'static str| {
        div()
            .flex_none()
            .text_size(px(NEW_SESSION_SLOGAN_SIZE))
            .font_semibold()
            .child(text)
    };
    let mut children: Vec<AnyElement> = Vec::with_capacity(4);
    if !lead.is_empty() {
        children.push(words(lead).into_any_element());
    }
    if !connector.is_empty() {
        children.push(words(connector).into_any_element());
    }
    if let Some(agent) = agent {
        let identity = agent_brand_identity(&agent);
        children.push(new_session_agent_mark(identity, swap, cx));
    }
    if !trail.is_empty() {
        children.push(words(trail).into_any_element());
    }
    div()
        .id("new-session-slogan")
        .debug_selector(|| "new-session-slogan".to_string())
        .flex()
        .flex_wrap()
        .items_center()
        .justify_center()
        .gap_2()
        .aria_label(spoken)
        .children(children)
        .into_any_element()
}

/// The Agent's mark inside the new-session sentence, at rest or mid-switch.
///
/// The box is one mark wide and one mark tall, and a switch draws two marks in
/// it: the outgoing face leaves downward as the incoming one arrives from above,
/// both fading as they go. Because both live in the one fixed box, the words on
/// either side of the mark are in exactly the same place before, during and
/// after the cut.
///
/// The mark opens the page's Agent menu rather than a settings page: the reader
/// is already choosing the Agent the session will run, and the menu is where
/// that choice and the model that goes with it live.
pub(in crate::app) fn new_session_agent_mark(
    identity: String,
    swap: Option<NewSessionLogoSwap>,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let size = px(NEW_SESSION_AGENT_MARK_SIZE);
    let label = locale::text("Agent settings", "Agent 设置", "Agent 設定");
    let mark = div()
        .id("new-session-agent-mark")
        .debug_selector(|| "new-session-agent-mark".to_string())
        .flex_none()
        .size(size)
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.0))
        .cursor_pointer()
        .hover(|style| style.bg(cx.theme().muted.opacity(0.5)))
        .aria_label(label.to_string())
        .tooltip({
            let label = label.to_string();
            move |window, cx| Tooltip::new(label.clone()).build(window, cx)
        })
        .on_click(cx.listener(move |this, _, window, cx| {
            if this.agent_action_pending {
                return;
            }
            this.set_new_session_runtime_menu_open(true, window, cx);
        }));
    let Some(swap) = swap else {
        return mark
            .child(runtime_agent_icon_sized(&identity, size))
            .into_any_element();
    };
    // The cross-cut, driven by the element's own animation clock: gpui asks the
    // view for a frame for as long as the timeline runs, so the page needs no
    // other tick, and reduced motion snaps the element to its end state — the
    // new mark, in place — without any work here.
    let NewSessionLogoSwap { from, to, .. } = swap;
    let travel = px(NEW_SESSION_LOGO_SWAP_TRAVEL);
    // `size` is captured by value: the animator runs after this function has
    // returned, so a borrowed pixel value would not outlive it.
    let layer = move |identity: &str, top: Pixels, opacity: f32| {
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .top(top)
            .opacity(opacity)
            .child(runtime_agent_icon_sized(identity, size))
            .into_any_element()
    };
    mark.overflow_hidden()
        .relative()
        .with_animation(
            ElementId::Name("new-session-agent-mark-swap".into()),
            NEW_SESSION_LOGO_SWAP.animation(),
            move |this, progress| {
                this.child(layer(&from, travel * progress, 1.0 - progress))
                    .child(layer(&to, travel * (progress - 1.0), progress))
            },
        )
        .into_any_element()
}

pub(in crate::app) fn startup_loading_wordmark(show_shimmer: bool, cx: &App) -> AnyElement {
    let base = cx.theme().muted_foreground.opacity(0.75);
    let glow = cx.theme().foreground;
    let brand_mark_path =
        crate::plugin_theme_visuals::themed_icon_path("brand_mark", cx.theme().is_dark())
            .unwrap_or_else(|| "icons/vibex/vibex-mark.svg".to_owned());
    let wordmark = move |scan_position: Option<f32>| {
        let color_at = |position| {
            scan_position.map_or(glow, |scan_position| {
                shimmer_color(base, glow, position, scan_position, 0.42)
            })
        };
        h_flex()
            .items_center()
            .gap(px(1.0))
            .child(
                Icon::default()
                    .path(brand_mark_path.clone())
                    .w(px(46.0))
                    .h(px(45.0))
                    .mt(px(2.0))
                    .relative()
                    .top(px(-6.0))
                    .text_color(color_at(0.0)),
            )
            .child(
                h_flex().children("ibex".chars().enumerate().map(|(index, character)| {
                    div()
                        .flex_none()
                        .text_color(color_at((index + 1) as f32 / 4.0))
                        .child(character.to_string())
                })),
            )
    };

    let container = div().relative().text_size(px(42.0)).font_semibold();
    if !show_shimmer {
        return container.child(wordmark(None)).into_any_element();
    }
    container
        .with_animation(
            "startup-wordmark-shimmer",
            motion::synced_repeating_animation(
                STARTUP_WORDMARK_SHIMMER_DURATION,
                crate::shimmer::SHIMMER_MAX_FPS,
            ),
            move |this, delta| this.child(wordmark(Some(shimmer_scan_position(delta, 0.0, 1.0)))),
        )
        .into_any_element()
}

pub(in crate::app) fn startup_loading_overlay(
    show_loading_indicator: bool,
    window: &Window,
    cx: &App,
) -> AnyElement {
    // The loading page is the window's first full cover, not a container that
    // sits on the page: while a wallpaper is behind the workbench the theme
    // fades `background` so the image shows through, and the very first screen
    // would fade with it. It paints the authored page color instead, the same
    // plate the window itself is painted from, so startup reads as a solid
    // page until the workbench is ready to draw.
    let plate = theme::page_plate(cx.theme().is_dark());
    let chrome = crate::onboarding::render_cover_window_chrome_strip(
        "startup-loading-title-bar",
        "startup-loading-drag-region",
        window,
        cx,
    );
    div()
        .id("startup-loading-overlay")
        .absolute()
        .inset_0()
        .occlude()
        .flex()
        .items_center()
        .justify_center()
        .bg(plate)
        .text_color(cx.theme().foreground)
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .h(px(TITLE_BAR_HEIGHT))
                .child(chrome),
        )
        .child(startup_loading_wordmark(show_loading_indicator, cx))
        .into_any_element()
}

impl Render for VibexWorkbench {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.bot_shell.nsh_render_frame_id =
            self.bot_shell.nsh_render_frame_id.wrapping_add(1).max(1);
        // Manual hover fades tick exactly once per frame here; every view that
        // still has a blend mid-flight is asked for its next frame directly, so
        // a fade inside a cached subtree advances without rebuilding the window.
        motion::schedule_hover_frames(window);
        // The composer's height glide rides the same per-frame drive.
        motion::schedule_height_morph_frames(window);
        // Release retired browser textures even while the right preview panel
        // is closed; inline timeline canvases park their textures here too.
        // Drain through the shared queue handle instead of `code_workbench.read(cx)`
        // so unrelated `CodeWorkbench` notifications never dirty `VibexWorkbench`.
        crate::code_workbench::drain_browser_texture_orphans_queue(
            &self.browser_texture_orphans,
            window,
        );
        // Drain retired thumbnail and preview textures on every frame, even
        // when an opaque cover hides `render_attachment_image_preview`.
        self.release_preview_textures(window);
        self.present_persistence_note(window, cx);
        self.present_settings_operation_notice(window, cx);
        self.present_archive_undo_notice(window, cx);
        self.present_runtime_registry_error(window, cx);
        self.present_runtime_note_error(window, cx);
        self.present_live_stream_lagged(window, cx);
        self.present_agent_failure_hints(window, cx);
        self.present_runtime_mode_notices(window, cx);
        self.present_new_session_error(window, cx);
        self.sync_plugin_shared_runtime_state(cx);
        if self.initial_new_session_setup_pending {
            self.initial_new_session_setup_pending = false;
            let workbench = cx.weak_entity();
            window.defer(cx, move |window, cx| {
                let _ = workbench.update(cx, |this, cx| {
                    if this.new_session_open
                        && !this.new_session_draft_initialized
                        && !this.bot_shell.bot_mode
                    {
                        this.open_new_session(None, window, cx);
                    }
                });
            });
        }
        if let Some(target) = self.pending_new_session_workspace_setup.take() {
            let folder_setup = self.pending_new_session_folder_setup.take();
            let group_setup = self.pending_new_session_group_setup.take();
            let open_project_menu = std::mem::take(&mut self.pending_new_session_open_project_menu);
            let workbench = cx.weak_entity();
            window.defer(cx, move |window, cx| {
                let _ = workbench.update(cx, |this, cx| {
                    if this.new_session_open {
                        this.select_new_session_target(target, window, cx);
                        if let Some(folder_id) = folder_setup {
                            this.set_new_session_folder(Some(folder_id.clone()), cx);
                            this.reveal_sidebar_folder(&folder_id);
                        } else if let Some(group_id) = group_setup {
                            this.set_new_session_group(Some(group_id.clone()), cx);
                            this.reveal_sidebar_group(&group_id);
                        }
                        if open_project_menu {
                            this.set_new_session_project_menu_open(true, window, cx);
                        }
                    }
                });
            });
        } else if std::mem::take(&mut self.pending_new_session_open_project_menu) {
            let workbench = cx.weak_entity();
            window.defer(cx, move |window, cx| {
                let _ = workbench.update(cx, |this, cx| {
                    if this.new_session_open {
                        this.set_new_session_project_menu_open(true, window, cx);
                    }
                });
            });
        }
        if self.pending_sidebar_locate_selected {
            self.pending_sidebar_locate_selected = false;
            if self.ui_state.sidebar.auto_follow_active_session {
                let workbench = cx.weak_entity();
                window.defer(cx, move |window, cx| {
                    let _ = workbench.update(cx, |this, cx| {
                        this.locate_selected_session(window, cx);
                    });
                });
            }
        }
        if self.pending_sidebar_tab_scroll {
            self.pending_sidebar_tab_scroll = false;
            let tab_anchor = self.sidebar_selected_instance_tab_anchor.clone();
            let tabs_scroll = self.sidebar_instance_tabs_scroll.clone();
            window.on_next_frame(move |window, cx| {
                tab_anchor.scroll_to(window, cx);
                window.on_next_frame(move |_, _| {
                    let offset = tabs_scroll.offset();
                    tabs_scroll.set_offset(point(offset.x, px(0.0)));
                });
            });
        }
        if let Some((target_rt_id, saved_y, seq)) =
            self.pending_sidebar_instance_tab_scroll_restore.take()
        {
            let workbench = cx.weak_entity();
            window.on_next_frame(move |_, cx| {
                let _ = workbench.update(cx, |this, cx| {
                    if this.sidebar_instance_tab_scroll_restore_seq != seq
                        || !this.is_sidebar_instance_tabs_view_active()
                        || this.sidebar_last_rendered_instance_tab_id.as_deref()
                            != Some(target_rt_id.as_str())
                    {
                        return;
                    }
                    let clamped_y =
                        clamp_sidebar_scroll_offset_y(saved_y, this.sidebar_scroll.max_offset().y);
                    if (this.sidebar_scroll.offset().y - clamped_y).abs() > px(0.5) {
                        this.sidebar_scroll.set_offset(point(px(0.0), clamped_y));
                        cx.notify();
                    }
                });
            });
        }
        if self.session_removal_new_session_pending {
            self.session_removal_new_session_pending = false;
            let workbench = cx.weak_entity();
            window.defer(cx, move |window, cx| {
                let _ = workbench.update(cx, |this, cx| {
                    // A session selected between the removal and this frame is
                    // the page the reader asked for: selecting one closes the
                    // home, and a closed home is left closed.
                    if this.new_session_open
                        && this.selected_session_id.is_none()
                        && !this.bot_shell.bot_mode
                    {
                        this.reset_new_session_right_panels(cx);
                        this.open_new_session(None, window, cx);
                    }
                });
            });
        }
        if self.appearance_reload_pending {
            self.appearance_reload_pending = false;
            let appearance = self.ui_state.appearance.clone();
            let backdrop = self.backdrop();
            theme::apply_appearance(&appearance, backdrop, Some(window), cx);
            self.sync_workbench_window_backdrop(window, cx);
            locale::apply_locale(appearance.locale);
            self.sync_locale_dependents(window, cx);
            self.settings_view.update(cx, |settings, cx| {
                settings.notify_settings_changed(cx);
            });
        }
        if self.open_settings_on_start {
            self.open_settings_on_start = false;
            let workbench = cx.weak_entity();
            window.defer(cx, move |window, cx| {
                let _ = workbench.update(cx, |this, cx| this.open_settings(window, cx));
            });
        }
        // A restored queue waits for the authoritative session list, which the
        // first overview refresh delivers; the frame after that is the earliest
        // one that can tell a deleted session from an unloaded one.
        self.adopt_restored_composer_queue_if_ready(window, cx);
        self.start_message_schedule_timer(window, cx);
        self.flush_composer_queue_dispatches_after_continuation(window, cx);
        let viewport = window.viewport_size();
        let mut visibility = WorkbenchVisibility::resolve(
            f32::from(viewport.width).round() as u32,
            f32::from(viewport.height).round() as u32,
        );
        let auto_collapse = self.workbench_auto_collapse(visibility, cx);
        visibility.sidebar_docked &= !auto_collapse.sidebar;
        let agent_open = !(self.ui_state.bot_sidebar.enabled && self.bot_shell.bot_mode)
            && self.ui_state.workbench.active_tab == "agent";
        let right_rail_suppressed = !agent_open;
        self.right_rail_overlay_open = resolved_right_rail_overlay_open(
            visibility.right_rail_docked,
            self.right_rail_visible_flag(),
            right_rail_suppressed,
            self.preview_overlay_open,
        );
        if visibility.sidebar_docked && self.sidebar_overlay_open {
            self.sidebar_overlay_open = false;
        }
        if (visibility.sidebar_docked && self.ui_state.workbench.sidebar_visible)
            || self.sidebar_overlay_open
        {
            self.close_sidebar_hover_preview();
        }
        self.last_visibility = visibility;
        let unified_right_style = self.is_unified_right_panel_style();
        self.sync_unified_right_workbench_snapshot(cx);
        let unified_open = agent_open && unified_right_style && self.unified_right_panel_open();
        let preview_visible = agent_open
            && if unified_right_style {
                unified_open
            } else {
                self.preview_fullscreen_active
                    || (visibility.preview_docked && self.preview_visible_flag())
                    || (!visibility.preview_docked && self.preview_overlay_open)
            };
        self.set_code_preview_visible(preview_visible, cx);
        let right_rail_visible =
            !right_rail_suppressed && !unified_right_style && self.right_rail_panel_open();
        let unified_pinned_files = unified_open && self.ui_state.right_rail.unified_pin_file_tree;
        let unified_files_tab = unified_open
            && self
                .code_active_right_rail_tool_ids
                .borrow()
                .contains("files");
        let unified_git_tab = unified_open
            && self
                .code_active_right_rail_tool_ids
                .borrow()
                .contains("git");
        self.set_code_workspace_surface_visibility(
            unified_pinned_files
                || unified_files_tab
                || (right_rail_visible && self.right_rail_mode == RightRailMode::Files),
            unified_git_tab || (right_rail_visible && self.right_rail_mode == RightRailMode::Git),
            cx,
        );
        self.set_code_side_chat_supported(
            !self.new_session_open && self.selected_session_id.is_some(),
            cx,
        );
        self.sync_composer_terminal_surface_activity(cx);
        let strings = self.strings();
        let startup_loading = self
            .startup_loading
            .then(|| startup_loading_overlay(self.startup_loading_indicator_visible, window, cx));
        if !self.onboarding.open {
            self.onboarding.stop_nsh_host(cx);
        }
        let onboarding_overlay = (!self.startup_loading && self.onboarding.open)
            .then(|| self.render_active_onboarding_overlay(window, cx));
        // Full-screen opaque covers (`startup_loading_overlay` and
        // `onboarding_overlay`) hide the entire workbench. Skip mounting the
        // hidden shell and chrome underneath so startup avoids off-screen
        // layout/paint work and Windows `gpui-fast-windows` cannot leak a
        // rounded-clip border quad over the cover.
        let opaque_cover_active = startup_loading.is_some() || onboarding_overlay.is_some();
        let content = (!opaque_cover_active).then(|| match self.runtime_status.clone() {
            RuntimeStatus::Failed { code, message } => {
                self.render_runtime_failure(code, message, strings, cx)
            }
            RuntimeStatus::HomeLocked {
                code,
                message,
                owner,
                action_pending,
                action_error,
            } => self.render_runtime_home_locked(
                code,
                message,
                owner,
                action_pending,
                action_error,
                strings,
                cx,
            ),
            RuntimeStatus::Yielded {
                requester,
                awaiting_successor,
                detail,
                error,
            } => self.render_runtime_yielded(requester, awaiting_successor, detail, error, cx),
            RuntimeStatus::Starting | RuntimeStatus::Ready => {
                self.render_shell(visibility, strings, window, cx)
            }
        });
        let title_bar = (!opaque_cover_active).then(|| {
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .h(px(TITLE_BAR_HEIGHT))
                .child(
                    self.ensure_title_bar_view(cx)
                        .cached(StyleRefinement::default().size_full()),
                )
        });
        let floating_sidebar = (!opaque_cover_active)
            .then(|| self.render_floating_sidebar(visibility, window, cx))
            .flatten();
        let command_palette_overlay = (!opaque_cover_active)
            .then(|| self.render_command_palette_overlay(window, cx))
            .flatten();
        let inline_composer_attachments = if opaque_cover_active {
            Vec::new()
        } else {
            self.render_inline_composer_attachments(cx)
        };
        let suggestion_target = (!opaque_cover_active)
            .then(|| {
                self.composer_suggestions
                    .context
                    .as_ref()
                    .map(|context| (None, context.target))
                    .or_else(|| {
                        self.preview_panel_open().then(|| {
                            self.pinned_side_chat_session_ids()
                                .into_iter()
                                .find_map(|sid| {
                                    let context = self
                                        .session_views
                                        .get(&sid)?
                                        .composer_suggestions
                                        .context
                                        .as_ref()?;
                                    let parsed = VibexSessionId::parse(sid).ok()?;
                                    Some((Some(parsed), context.target))
                                })
                        })?
                    })
            })
            .flatten();
        let composer_suggestion_overlay = suggestion_target.map(|(session_id, target)| {
            if let Some(session_id) = session_id {
                self.with_session_view_for_render(Some(&session_id), |this| {
                    this.render_composer_suggestions(target, window, cx)
                })
            } else {
                self.render_composer_suggestions(target, window, cx)
            }
        });
        let selection_translation_overlay =
            (!opaque_cover_active).then(|| self.ensure_selection_translation_overlay_view(cx));
        let attachment_image_preview = (!opaque_cover_active)
            .then(|| self.render_attachment_image_preview(window, cx))
            .flatten();
        let pasted_text_preview = (!opaque_cover_active)
            .then(|| {
                crate::pasted_text_preview::render_pasted_text_preview_overlay(self, window, cx)
            })
            .flatten();
        let whats_new_overlay = (!opaque_cover_active)
            .then(|| crate::whats_new_dialog::render_whats_new_overlay(self, window, cx))
            .flatten();
        // The developer HUD floats over the middle of the workbench: a
        // full-window layer centres it there, so the HUD needs no measuring and
        // a collapsed HUD stays as centred as an expanded one. The drag offset
        // moves it from that home. The layer paints before the modal layers
        // further down, so an open dialog stays readable.
        let fps_hud = self.ui_state.developer.show_fps_monitor.then(|| {
            let monitor = self
                .fps_monitor
                .get_or_insert_with(|| cx.new(|cx| FpsMonitor::new(window, cx)))
                .clone();
            let offset = fps_hud_offset_within_window(self.fps_hud_offset, window.viewport_size());
            let drag_target = cx.weak_entity();
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .id("developer-fps-hud")
                        .relative()
                        .left(px(offset.x))
                        .top(px(offset.y))
                        .cursor_move()
                        .on_drag(FpsHudDrag, move |_, _, window, cx| {
                            let start_cursor = window.mouse_position();
                            let _ = drag_target.update(cx, |this, cx| {
                                this.fps_hud_drag = Some(FpsHudDragState {
                                    start_cursor,
                                    // Start from where the HUD is drawn, so a
                                    // window that shrank after the drag still
                                    // moves it smoothly.
                                    offset: fps_hud_offset_within_window(
                                        this.fps_hud_offset,
                                        window.viewport_size(),
                                    ),
                                });
                                cx.notify();
                            });
                            cx.new(|_| FpsHudDrag)
                        })
                        // The HUD's size comes from its current expanded or
                        // compact contents. A cached view has no intrinsic
                        // measurement, so using one here would collapse this
                        // flex item to zero and leave no drag hitbox.
                        .child(monitor),
                )
                .into_any_element()
        });
        let fps_hud = if opaque_cover_active { None } else { fps_hud };
        // A user wallpaper is the bottom layer of the window: the image, the
        // veil that keeps text legible over it, and — underneath — an opaque
        // plate of the theme's own page color, so the window is never
        // translucent to whatever sits behind it. A `Contain` fit's letterbox
        // lands on that plate, which is the same color the veil is mixed from.
        let is_dark = cx.theme().is_dark();
        let floating_sheets = self.is_floating_sheets_style();
        let wallpaper_layer = (!opaque_cover_active)
            .then(|| self.effective_wallpaper(is_dark))
            .flatten()
            .map(|(original_path, wp_state)| {
                let effective_blur = if floating_sheets {
                    appearance_background::effective_sidebar_blur_percent(
                        &wp_state,
                        self.ui_state.appearance.sidebar_frosted_glass,
                    )
                } else {
                    wp_state.blur_percent
                };
                let render_path = if wp_state.file.is_some() && effective_blur > 0 {
                    self.resolve_blurred_wallpaper_path(effective_blur, is_dark, cx)
                        .unwrap_or(original_path)
                } else {
                    original_path
                };
                appearance_background::wallpaper_layer(&wp_state, &render_path, is_dark)
            });
        let ambient_effect_layer = (!opaque_cover_active)
            .then(|| {
                crate::plugin_theme_visuals::render_ambient_effect_layer(
                    is_dark,
                    self.plugin_reduced_motion(),
                    window,
                    cx,
                )
            })
            .flatten();
        let has_wallpaper_layer = wallpaper_layer.is_some();
        let frosted_window_shell =
            theme::sidebar_window_blur_active(&self.ui_state.appearance, has_wallpaper_layer)
                && !opaque_cover_active
                && matches!(
                    self.runtime_status,
                    RuntimeStatus::Starting | RuntimeStatus::Ready
                );
        let window_radii = gpui_component::window_corner_radii(window, cx);
        let desk_backdrop_layer = (floating_sheets
            && !opaque_cover_active
            && (frosted_window_shell || has_wallpaper_layer)
            && matches!(
                self.runtime_status,
                RuntimeStatus::Starting | RuntimeStatus::Ready
            ))
        .then(|| {
            div()
                .id("vibex-desk-backdrop")
                .absolute()
                .inset_0()
                .rounded_tl(window_radii.top_left)
                .rounded_tr(window_radii.top_right)
                .rounded_bl(window_radii.bottom_left)
                .rounded_br(window_radii.bottom_right)
                .bg(theme::desk_surface(
                    &self.ui_state.appearance,
                    has_wallpaper_layer,
                    is_dark,
                ))
                .into_any_element()
        });
        let page_background = if frosted_window_shell {
            gpui::transparent_black()
        } else if has_wallpaper_layer || opaque_cover_active {
            theme::page_plate(is_dark)
        } else if floating_sheets {
            theme::desk_surface(&self.ui_state.appearance, false, is_dark)
        } else {
            cx.theme().background
        };
        v_flex()
            .id("vibex-foundation")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::on_toggle_sidebar))
            .on_action(cx.listener(Self::on_toggle_preview))
            .on_action(cx.listener(Self::on_toggle_right_rail))
            .on_action(cx.listener(Self::on_toggle_bot_live_copilot))
            .on_action(cx.listener(Self::on_toggle_bot_live_mute))
            .on_action(cx.listener(Self::on_toggle_composer_mode))
            .on_action(cx.listener(Self::on_open_settings))
            .on_action(cx.listener(Self::on_open_runtime_manager))
            .on_action(cx.listener(Self::on_open_conversation_find))
            .on_action(cx.listener(Self::on_open_command_palette))
            .on_action(cx.listener(Self::on_new_session))
            .on_action(cx.listener(Self::on_pair_mobile_device))
            .on_action(cx.listener(Self::on_retry_runtime))
            .on_action(cx.listener(Self::on_save_active_file))
            .on_action(cx.listener(Self::on_goto_line_in_editor))
            .on_action(cx.listener(Self::on_open_quick_open))
            .on_action(cx.listener(Self::on_focus_workspace_search))
            .on_action(cx.listener(Self::on_open_document_outline))
            .on_action(cx.listener(Self::on_toggle_line_comment))
            .on_action(cx.listener(Self::on_format_active_file))
            .on_action(cx.listener(Self::on_zoom_editor_in))
            .on_action(cx.listener(Self::on_zoom_editor_out))
            .on_action(cx.listener(Self::on_zoom_editor_reset))
            .on_action(cx.listener(Self::on_send_selection_to_chat))
            .on_action(cx.listener(Self::on_rephrase_composer_draft))
            .on_action(cx.listener(Self::on_save_or_open_composer_draft))
            .on_action(cx.listener(Self::on_navigate_back))
            .on_action(cx.listener(Self::on_close_session_pane))
            .on_action(cx.listener(Self::on_split_session_right))
            .on_action(cx.listener(Self::on_split_session_down))
            .on_action(cx.listener(Self::on_focus_next_session_pane))
            .on_action(cx.listener(Self::on_focus_prev_session_pane))
            .on_action(cx.listener(Self::on_navigate_forward))
            .on_action(cx.listener(Self::on_undo_image_edit))
            .on_action(cx.listener(Self::on_redo_image_edit))
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if this.onboarding.open {
                    return;
                }
                if this.whats_new.is_modal_open() {
                    if event.keystroke.key.eq_ignore_ascii_case("escape") {
                        if this.whats_new.nsh_view_is_focused(window, cx) {
                            return;
                        }
                        this.dismiss_whats_new_modal(window, cx);
                        cx.stop_propagation();
                    }
                    return;
                }
                if this.pasted_text_preview.is_some() {
                    return;
                }
                let modifiers = event.keystroke.modifiers;
                let is_copy_shortcut = event.keystroke.key.eq_ignore_ascii_case("c")
                    && !modifiers.alt
                    && !modifiers.shift
                    && if cfg!(target_os = "macos") {
                        modifiers.platform && !modifiers.control
                    } else {
                        modifiers.control && !modifiers.platform
                    };
                if is_copy_shortcut
                    && this.is_bot_stage_open()
                    && this.copy_active_bot_bubble_selection(window, cx)
                {
                    cx.stop_propagation();
                    return;
                }
                if event.keystroke.key.eq_ignore_ascii_case("f")
                    && (modifiers.control || modifiers.platform)
                    && !modifiers.alt
                    && !modifiers.shift
                    && this.ui_state.workbench.active_tab == "agent"
                    && !this.new_session_open
                    && this.selected_session_id.is_some()
                {
                    this.open_conversation_find(window, cx);
                    cx.stop_propagation();
                    return;
                }
                if event.keystroke.key == "escape"
                    && !modifiers.control
                    && !modifiers.platform
                    && !modifiers.alt
                    && !modifiers.shift
                    && !this.runtime_manager_open
                    && !this.settings_open
                    && !this.command_palette_open
                    && !window.has_active_dialog(cx)
                    && !window.has_active_sheet(cx)
                    && this
                        .selection_menu
                        .dismiss_current(motion::reduced_motion(cx))
                {
                    this.notify_selection_translation_overlay(cx);
                    cx.stop_propagation();
                    return;
                }
                if event.keystroke.key == "escape"
                    && !modifiers.control
                    && !modifiers.platform
                    && !modifiers.alt
                    && !modifiers.shift
                    && this.runtime_switch_pending.is_some()
                    && !this.runtime_manager_open
                    && !this.settings_open
                    && !this.command_palette_open
                    && !window.has_active_dialog(cx)
                    && !window.has_active_sheet(cx)
                {
                    this.cancel_pending_runtime_switch(cx);
                    cx.stop_propagation();
                    return;
                }
                let primary_only = if cfg!(target_os = "macos") {
                    modifiers.platform && !modifiers.control && !modifiers.alt && !modifiers.shift
                } else {
                    modifiers.control && !modifiers.platform && !modifiers.alt && !modifiers.shift
                };
                if primary_only
                    && !this.settings_open
                    && !this.command_palette_open
                    && !window.has_active_dialog(cx)
                    && !window.has_active_sheet(cx)
                    && !this.runtime_registry.runtimes.is_empty()
                    && let Some(digit) = match event.keystroke.key.as_bytes() {
                        [b @ b'1'..=b'9'] => Some(usize::from(*b - b'0')),
                        _ => None,
                    }
                    && let Some(action) = this.runtime_shortcut_action(digit)
                {
                    match action {
                        RuntimeShortcutAction::Single(target_id) => {
                            this.select_single_runtime_scope(target_id, cx);
                        }
                        RuntimeShortcutAction::Online => {
                            this.set_sidebar_runtime_scope(SidebarRuntimeScope::Online, cx);
                        }
                        RuntimeShortcutAction::All => {
                            this.set_sidebar_runtime_scope(SidebarRuntimeScope::All, cx);
                        }
                    }
                    cx.stop_propagation();
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if this.runtime_manager_open && event.keystroke.key == "escape" {
                    this.runtime_manager_dismiss_one_level(window, cx);
                    cx.stop_propagation();
                } else if this.update_panel_open && event.keystroke.key == "escape" {
                    this.set_update_panel_open(false, cx);
                    cx.stop_propagation();
                } else if this.conversation_find_open && event.keystroke.key == "escape" {
                    this.close_conversation_find(window, cx);
                    cx.stop_propagation();
                } else if this.pasted_text_preview.is_some() && event.keystroke.key == "escape" {
                    this.close_pasted_text_preview(Some(window), cx);
                    cx.stop_propagation();
                } else if this.attachment_image_preview.is_some() && event.keystroke.key == "escape"
                {
                    this.close_attachment_preview(cx);
                    cx.stop_propagation();
                } else if this.bot_shell.nsh_file_preview.is_some()
                    && event.keystroke.key == "escape"
                {
                    this.bot_shell.nsh_file_preview = None;
                    cx.notify();
                    cx.stop_propagation();
                } else if this.bot_shell.nsh_subview.is_some() && event.keystroke.key == "escape" {
                    this.bot_shell.nsh_subview = None;
                    cx.notify();
                    cx.stop_propagation();
                } else if this.bot_shell.nsh_idle_review_open && event.keystroke.key == "escape" {
                    this.bot_shell.nsh_idle_review_open = false;
                    cx.notify();
                    cx.stop_propagation();
                } else if this.bot_shell.space_target == Some(bot_wiring::BotSpaceTarget::NewGroup)
                    && event.keystroke.key == "escape"
                {
                    this.bot_shell.space_target = this
                        .bot_shell
                        .statuses
                        .first()
                        .map(|s| bot_wiring::BotSpaceTarget::Bot(s.bot.id.clone()));
                    cx.notify();
                    cx.stop_propagation();
                } else {
                    let modifiers = event.keystroke.modifiers;
                    let bare_permission_response = if !modifiers.control
                        && !modifiers.platform
                        && !modifiers.alt
                        && !modifiers.shift
                        && !this.onboarding.open
                        && !this.settings_open
                        && !this.command_palette_open
                        && !this.conversation_find_open
                        && !this.runtime_manager_open
                        && !window.has_active_dialog(cx)
                        && !window.has_active_sheet(cx)
                        && !this.agent_action_pending
                        && this.conversation_context_active()
                        && window
                            .focused(cx)
                            .as_ref()
                            .is_none_or(|focused| *focused == this.focus_handle)
                    {
                        if event.keystroke.key.eq_ignore_ascii_case("y") {
                            Some(PermissionResponseKind::Approve)
                        } else if event.keystroke.key.eq_ignore_ascii_case("n") {
                            Some(PermissionResponseKind::Deny)
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    if let Some(response_kind) = bare_permission_response
                        && let Some((session_id, request)) =
                            this.active_pending_permission_request()
                    {
                        // A key that names no single option does nothing;
                        // the card's buttons are still there to choose from.
                        if let Some(option_id) =
                            bare_key_permission_option(&request.response_options, response_kind)
                        {
                            this.resolve_permission(
                                session_id,
                                request.id.to_string(),
                                response_kind,
                                option_id,
                                cx,
                            );
                            cx.stop_propagation();
                        }
                    }
                }
            }))
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<SidebarResizeDrag>, _, cx| {
                    cx.stop_propagation();
                    this.update_sidebar_resize(f32::from(event.event.position.x), cx);
                }),
            )
            .on_drag_move(cx.listener(
                |this, event: &DragMoveEvent<RightPanelResizeDrag>, _, cx| {
                    cx.stop_propagation();
                    this.update_right_panel_resize(f32::from(event.event.position.x), cx);
                },
            ))
            .on_drag_move(cx.listener(
                |this, event: &DragMoveEvent<ComposerTerminalResizeDrag>, _, cx| {
                    cx.stop_propagation();
                    this.update_composer_terminal_resize(f32::from(event.event.position.y), cx);
                },
            ))
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<FpsHudDrag>, window, cx| {
                    cx.stop_propagation();
                    this.drag_fps_hud(event.event.position, window.viewport_size(), cx);
                }),
            )
            .capture_any_mouse_down(
                cx.listener(|this, _, _, cx| this.clear_session_search_highlight(cx)),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    let was_open = this.selection_menu.is_open();
                    this.selection_menu.begin_drag(motion::reduced_motion(cx));
                    if was_open {
                        this.notify_selection_translation_overlay(cx);
                    }
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                this.handle_translation_pointer_move(event.position, window, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.finish_sidebar_resize(cx);
                    this.finish_right_panel_resize(cx);
                    this.finish_composer_terminal_resize(cx);
                    this.finish_fps_hud_drag(cx);
                    this.selection_menu.end_drag();
                    this.schedule_selection_menu_settle(window, cx);
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.finish_sidebar_resize(cx);
                    this.finish_right_panel_resize(cx);
                    this.finish_composer_terminal_resize(cx);
                    this.finish_fps_hud_drag(cx);
                    this.selection_menu.end_drag();
                    this.schedule_selection_menu_settle(window, cx);
                }),
            )
            .size_full()
            .when(
                self.sidebar_resize_drag.is_some() || self.right_panel_resize_drag.is_some(),
                |this| this.cursor_col_resize(),
            )
            .when(self.composer_terminal_resize_drag.is_some(), |this| {
                this.cursor_row_resize()
            })
            .relative()
            .min_w_0()
            .min_h_0()
            .when(!frosted_window_shell, |this| {
                this.rounded_tl(window_radii.top_left)
                    .rounded_tr(window_radii.top_right)
                    .rounded_bl(window_radii.bottom_left)
                    .rounded_br(window_radii.bottom_right)
            })
            .bg(page_background)
            .text_color(cx.theme().foreground)
            .font_weight(FontWeight(
                self.ui_state.appearance.interface_font.weight as f32,
            ))
            .when_some(wallpaper_layer, |this, layer| this.child(layer))
            .when_some(desk_backdrop_layer, |this, layer| this.child(layer))
            .when_some(ambient_effect_layer, |this, layer| this.child(layer))
            .when(!opaque_cover_active, |this| {
                this.children(
                    crate::plugin_theme_visuals::render_window_top_right_decorations(is_dark),
                )
            })
            .when_some(content, |this, content| this.child(content))
            // The chrome floats over the shell, so it paints after it — and
            // before the overlay layers, which still cover the bar.
            .when_some(title_bar, |this, bar| this.child(bar))
            .when_some(fps_hud, |this, hud| this.child(hud))
            .children(inline_composer_attachments)
            .when_some(floating_sidebar, |this, sidebar| this.child(sidebar))
            .when_some(composer_suggestion_overlay, |this, overlay| {
                this.child(overlay)
            })
            // Window-level capture mouse-up listener so text selections ending
            // over any nested surface that stops propagation still settle the
            // floating selection menu reliably.
            .child({
                let mouse_up_entity = cx.weak_entity();
                gpui::canvas(
                    |bounds, _, _| bounds,
                    move |_, _, window, _| {
                        let entity = mouse_up_entity.clone();
                        window.on_mouse_event(
                            move |event: &gpui::MouseUpEvent, phase, window, cx| {
                                if phase == gpui::DispatchPhase::Capture
                                    && event.button == MouseButton::Left
                                {
                                    let _ = entity.update(cx, |this, cx| {
                                        this.selection_menu.end_drag();
                                        this.schedule_selection_menu_settle(window, cx);
                                    });
                                }
                            },
                        );
                    },
                )
                .absolute()
                .size_0()
            })
            .when_some(selection_translation_overlay, |this, overlay| {
                this.child(div().absolute().inset_0().child(overlay))
            })
            .when_some(attachment_image_preview, |this, preview| {
                this.child(preview)
            })
            .when_some(pasted_text_preview, |this, preview| this.child(preview))
            .when_some(command_palette_overlay, |this, overlay| this.child(overlay))
            .when_some(whats_new_overlay, |this, overlay| this.child(overlay))
            .when_some(onboarding_overlay, |this, overlay| this.child(overlay))
            .when_some(startup_loading, |this, overlay| this.child(overlay))
    }
}

impl VibexWorkbench {
    pub(crate) fn is_first_run_onboarding_open(&self) -> bool {
        self.onboarding.is_first_run_open()
    }

    pub(crate) fn onboarding_agent_snapshots(&self) -> &[AgentSnapshotEntry] {
        &self.agent_snapshots
    }

    pub(crate) fn onboarding_is_local_authority(&self) -> bool {
        self.remote_client.is_none() && self.local_authority().is_some()
    }

    pub(crate) fn sync_onboarding_welcome_carousel(&mut self, cx: &mut Context<Self>) {
        let on_welcome = match self.onboarding.renderer {
            crate::onboarding_nsh::OnboardingRenderer::Nsh => {
                self.onboarding.nsh_step == crate::onboarding_nsh::OnboardingNshStep::Welcome
                    && self.onboarding.nsh_welcome_hovered.is_none()
            }
            crate::onboarding_nsh::OnboardingRenderer::Gpui => {
                self.onboarding.step == onboarding::OnboardingStep::Welcome
                    && self.onboarding.welcome_showcase_hovered.is_none()
            }
        };
        let should_run = self.onboarding.open
            && on_welcome
            && !cx.reduce_motion()
            && self.onboarding.renderer == crate::onboarding_nsh::OnboardingRenderer::Gpui;
        if !should_run {
            self.onboarding.welcome_carousel_task = None;
            return;
        }
        if self.onboarding.welcome_carousel_task.is_some() {
            return;
        }
        self.onboarding.welcome_carousel_task = Some(cx.spawn(async move |workbench, cx| {
            loop {
                cx.background_executor()
                    .timer(onboarding::WELCOME_CAROUSEL_INTERVAL)
                    .await;
                let keep_running = workbench.update(cx, |this, cx| {
                    let active = this.onboarding.open
                        && !cx.reduce_motion()
                        && match this.onboarding.renderer {
                            crate::onboarding_nsh::OnboardingRenderer::Nsh => {
                                this.onboarding.nsh_step
                                    == crate::onboarding_nsh::OnboardingNshStep::Welcome
                            }
                            crate::onboarding_nsh::OnboardingRenderer::Gpui => {
                                this.onboarding.step == onboarding::OnboardingStep::Welcome
                            }
                        };
                    if !active {
                        this.onboarding.welcome_carousel_task = None;
                        return false;
                    }
                    match this.onboarding.renderer {
                        crate::onboarding_nsh::OnboardingRenderer::Nsh => {
                            if this.onboarding.nsh_welcome_hovered.is_none() {
                                this.onboarding.nsh_welcome_tab =
                                    this.onboarding.nsh_welcome_tab.next();
                                this.onboarding.welcome_showcase_surface =
                                    this.onboarding.nsh_welcome_tab.to_legacy();
                                cx.notify();
                            }
                        }
                        crate::onboarding_nsh::OnboardingRenderer::Gpui => {
                            if this.onboarding.welcome_showcase_hovered.is_none() {
                                this.onboarding.welcome_showcase_surface =
                                    this.onboarding.welcome_showcase_surface.next();
                                cx.notify();
                            }
                        }
                    }
                    true
                });
                if !matches!(keep_running, Ok(true)) {
                    break;
                }
            }
        }));
    }

    pub(crate) fn onboarding_hover_welcome_surface(
        &mut self,
        surface: onboarding::WelcomeShowcaseSurface,
        hovered: bool,
        cx: &mut Context<Self>,
    ) {
        if hovered {
            self.onboarding.welcome_showcase_hovered = Some(surface);
            self.onboarding.welcome_showcase_surface = surface;
            self.onboarding.welcome_carousel_task = None;
            cx.notify();
        } else if self.onboarding.welcome_showcase_hovered == Some(surface) {
            self.onboarding.welcome_showcase_hovered = None;
            self.sync_onboarding_welcome_carousel(cx);
            cx.notify();
        }
    }

    pub(crate) fn onboarding_select_welcome_surface(
        &mut self,
        surface: onboarding::WelcomeShowcaseSurface,
        cx: &mut Context<Self>,
    ) {
        self.onboarding.welcome_showcase_surface = surface;
        self.onboarding.welcome_carousel_task = None;
        self.sync_onboarding_welcome_carousel(cx);
        cx.notify();
    }

    pub(crate) fn open_onboarding_reentry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.onboarding.open = true;
        self.onboarding.reentry = true;
        self.onboarding.step = onboarding::OnboardingStep::Welcome;
        self.onboarding.welcome_showcase_surface = onboarding::WelcomeShowcaseSurface::Desktop;
        self.onboarding.welcome_showcase_hovered = None;
        self.onboarding.welcome_carousel_task = None;
        self.onboarding
            .scroll_handle
            .set_offset(point(px(0.0), px(0.0)));
        self.onboarding.focus_handle.focus(window, cx);
        if matches!(
            self.onboarding.history_scan,
            onboarding::OnboardingHistoryScanState::Idle
        ) {
            self.start_onboarding_history_scan(cx);
        }
        self.sync_onboarding_welcome_carousel(cx);
        cx.notify();
    }

    pub(crate) fn set_onboarding_step(
        &mut self,
        step: onboarding::OnboardingStep,
        cx: &mut Context<Self>,
    ) {
        self.onboarding.step = step;
        self.onboarding.nsh_step = crate::onboarding_nsh::OnboardingNshStep::from_legacy_step(step);
        if step != onboarding::OnboardingStep::Welcome {
            self.onboarding.welcome_showcase_hovered = None;
            self.onboarding.nsh_welcome_hovered = None;
        }
        self.onboarding
            .scroll_handle
            .set_offset(point(px(0.0), px(0.0)));
        if !self.onboarding.reentry {
            self.ui_state.onboarding.set_last_step(step.index());
            self.queue_ui_state();
        }
        if step == onboarding::OnboardingStep::Workspace
            && matches!(
                self.onboarding.history_scan,
                onboarding::OnboardingHistoryScanState::Idle
            )
        {
            self.start_onboarding_history_scan(cx);
        }
        self.sync_onboarding_welcome_carousel(cx);
        cx.notify();
    }

    pub(crate) fn dismiss_onboarding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.onboarding.reentry {
            self.ui_state.onboarding.mark_dismissed(unix_timestamp_ms());
            self.stamp_whats_new_seen(env!("CARGO_PKG_VERSION"));
            self.whats_new.launch_evaluated = true;
            self.queue_ui_state();
        }
        self.onboarding.open = false;
        self.onboarding.reentry = false;
        self.onboarding.suspended_for_config = false;
        self.onboarding.welcome_showcase_hovered = None;
        self.onboarding.nsh_welcome_hovered = None;
        self.onboarding.welcome_carousel_task = None;
        self.onboarding.stop_nsh_host(cx);
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    pub(crate) fn complete_onboarding_with_action(
        &mut self,
        post_action: Option<onboarding::OnboardingPostAction>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let was_reentry = self.onboarding.reentry;
        if !was_reentry || self.ui_state.onboarding.should_show_on_launch() {
            self.ui_state.onboarding.mark_completed(unix_timestamp_ms());
            if !was_reentry {
                self.stamp_whats_new_seen(env!("CARGO_PKG_VERSION"));
                self.whats_new.launch_evaluated = true;
            }
            self.queue_ui_state();
        }
        self.onboarding.open = false;
        self.onboarding.reentry = false;
        self.onboarding.suspended_for_config = false;
        self.onboarding.welcome_showcase_hovered = None;
        self.onboarding.nsh_welcome_hovered = None;
        self.onboarding.welcome_carousel_task = None;
        self.onboarding.stop_nsh_host(cx);
        let selected_workspace_path = self.onboarding.selected_workspace_path.take();
        let open_pairing_after_finish =
            std::mem::take(&mut self.onboarding.open_pairing_after_finish);
        let history_selections = match &self.onboarding.history_scan {
            onboarding::OnboardingHistoryScanState::Ready(scan) => {
                onboarding::selected_history_import_items(
                    scan,
                    &self.onboarding.selected_history_folders,
                )
            }
            _ => Vec::new(),
        };
        self.onboarding.selected_history_folders.clear();
        self.focus_handle.focus(window, cx);

        if let Some(root_path) = selected_workspace_path {
            self.open_picked_project_workspace(root_path, window, cx);
        }
        if !history_selections.is_empty() {
            self.run_onboarding_history_import(history_selections, window, cx);
        }

        let effective_action = post_action.or_else(|| {
            open_pairing_after_finish.then_some(onboarding::OnboardingPostAction::OpenPairing)
        });
        let secondary_pairing = open_pairing_after_finish
            && !matches!(
                effective_action,
                Some(onboarding::OnboardingPostAction::OpenPairing)
            );
        if let Some(action) = effective_action {
            let workbench = cx.weak_entity();
            window.defer(cx, move |window, cx| {
                let _ = workbench.update(cx, |this, cx| {
                    match action {
                        onboarding::OnboardingPostAction::OpenPairing => {
                            this.open_pairing(window, cx);
                        }
                        onboarding::OnboardingPostAction::OpenAgentAuth(agent_id) => {
                            this.open_agent_auth_management(agent_id, cx);
                        }
                        onboarding::OnboardingPostAction::OpenBotSpace => {
                            if !this.ui_state.bot_sidebar.enabled {
                                this.ui_state.bot_sidebar.enabled = true;
                                this.queue_ui_state();
                            }
                            this.enter_bot_mode(cx);
                        }
                        onboarding::OnboardingPostAction::OpenConfigCenter => {
                            this.open_management(cx);
                            this.management_view.update(cx, |management, cx| {
                                management.select_section(
                                    vibex_desktop_model::ManagementSection::Providers,
                                    false,
                                    cx,
                                );
                            });
                        }
                    }
                    if secondary_pairing {
                        this.open_pairing(window, cx);
                    }
                });
            });
        }
        cx.notify();
    }

    pub(crate) fn suspend_onboarding_for_agent_config(
        &mut self,
        agent_id: AgentId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.onboarding.open = false;
        self.onboarding.suspended_for_config = true;
        self.onboarding.welcome_showcase_hovered = None;
        self.onboarding.nsh_welcome_hovered = None;
        self.onboarding.welcome_carousel_task = None;
        self.onboarding.stop_nsh_host(cx);
        self.focus_handle.focus(window, cx);
        self.open_agent_auth_management(agent_id, cx);
        cx.notify();
    }

    pub(crate) fn resume_onboarding_from_config(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.onboarding.suspended_for_config = false;
        self.onboarding.open = true;
        self.onboarding.step = onboarding::OnboardingStep::Agents;
        self.onboarding.nsh_step = crate::onboarding_nsh::OnboardingNshStep::Agents;
        self.onboarding
            .scroll_handle
            .set_offset(point(px(0.0), px(0.0)));
        self.ui_state.workbench.active_tab = "agent".to_string();
        self.load_agent_overview(cx);
        if self.onboarding.renderer == crate::onboarding_nsh::OnboardingRenderer::Nsh {
            self.ensure_onboarding_nsh_host(window, cx);
        } else {
            self.onboarding.focus_handle.focus(window, cx);
        }
        cx.notify();
    }

    pub(in crate::app) fn reconcile_onboarding_on_runtime_ready(&mut self, cx: &mut Context<Self>) {
        if !self.onboarding.open || self.onboarding.reentry {
            return;
        }
        if onboarding::should_auto_skip_onboarding(
            self.workspaces.len(),
            self.sessions.len(),
            self.runtime_registry.runtimes.len(),
        ) {
            self.ui_state
                .onboarding
                .mark_auto_skipped(Some(unix_timestamp_ms()));
            self.onboarding.open = false;
            self.onboarding.welcome_showcase_hovered = None;
            self.onboarding.nsh_welcome_hovered = None;
            self.onboarding.welcome_carousel_task = None;
            self.onboarding.stop_nsh_host(cx);
            self.queue_ui_state();
            return;
        }
        if matches!(
            self.onboarding.history_scan,
            onboarding::OnboardingHistoryScanState::Idle
        ) {
            self.start_onboarding_history_scan(cx);
        }
    }

    pub(crate) fn start_onboarding_history_scan(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.remote_client.is_some()
            && !backend
                .capabilities()
                .agent
                .supports(vibex_backend::BackendOperation::AgentLocalHistory)
        {
            return;
        }
        self.onboarding.history_scan = onboarding::OnboardingHistoryScanState::Scanning;
        let scan =
            gpui_tokio::Tokio::spawn(
                cx,
                async move { backend.agent().scan_local_history().await },
            );
        let entity = cx.weak_entity();
        self.onboarding.history_scan_task =
            Some(cx.spawn(async move |_, cx: &mut gpui::AsyncApp| {
                let outcome = scan.await;
                let _ = entity.update(cx, |this, cx| {
                    this.onboarding.history_scan_task = None;
                    match outcome {
                        Ok(Ok(result)) => {
                            this.onboarding.history_scan =
                                onboarding::OnboardingHistoryScanState::Ready(result);
                        }
                        Ok(Err(error)) => {
                            this.onboarding.history_scan =
                                onboarding::OnboardingHistoryScanState::Failed(error.to_string());
                        }
                        Err(error) => {
                            this.onboarding.history_scan =
                                onboarding::OnboardingHistoryScanState::Failed(error.to_string());
                        }
                    }
                    cx.notify();
                });
            }));
        cx.notify();
    }

    pub(crate) fn onboarding_set_locale(
        &mut self,
        mode: LocaleMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_locale(mode, window, cx);
        self.settings_view.update(cx, |settings, cx| {
            settings.notify_settings_changed(cx);
        });
    }

    pub(crate) fn onboarding_set_theme(
        &mut self,
        mode: ModelThemeMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_theme(mode, window, cx);
    }

    pub(crate) fn onboarding_set_theme_variant(
        &mut self,
        mode: GpuiThemeMode,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_theme_variant(mode, id, window, cx);
    }

    pub(crate) fn onboarding_set_close_behavior(
        &mut self,
        behavior: CloseBehavior,
        cx: &mut Context<Self>,
    ) {
        self.set_close_behavior(behavior, cx);
    }

    pub(crate) fn set_onboarding_nsh_step(
        &mut self,
        step: crate::onboarding_nsh::OnboardingNshStep,
        cx: &mut Context<Self>,
    ) {
        self.onboarding.nsh_step = step;
        self.onboarding.step = step.to_legacy_step();
        if step != crate::onboarding_nsh::OnboardingNshStep::Welcome {
            self.onboarding.nsh_welcome_hovered = None;
            self.onboarding.welcome_showcase_hovered = None;
        }
        if !self.onboarding.reentry {
            self.ui_state
                .onboarding
                .set_last_step(step.to_legacy_step().index());
            self.queue_ui_state();
        }
        if step == crate::onboarding_nsh::OnboardingNshStep::Launchpad
            && matches!(
                self.onboarding.history_scan,
                onboarding::OnboardingHistoryScanState::Idle
            )
        {
            self.start_onboarding_history_scan(cx);
        }
        self.sync_onboarding_welcome_carousel(cx);
        cx.notify();
    }

    pub(crate) fn onboarding_set_sidebar_frosted_glass(
        &mut self,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_sidebar_frosted_glass(enabled, window, cx);
        self.settings_view.update(cx, |settings, cx| {
            settings.notify_settings_changed(cx);
        });
    }

    pub(crate) fn onboarding_set_workspace_surface_style(
        &mut self,
        style: vibex_desktop_model::WorkspaceSurfaceStyle,
        cx: &mut Context<Self>,
    ) {
        if self.ui_state.appearance.surface_style != style {
            self.ui_state.appearance.surface_style = style;
            self.appearance_reload_pending = true;
            self.queue_ui_state();
            self.publish_sidebar_invalidation();
            self.settings_view.update(cx, |settings, cx| {
                settings.notify_settings_changed(cx);
            });
            cx.notify();
        }
    }

    pub(crate) fn onboarding_set_sidebar_layout_style(
        &mut self,
        style: vibex_desktop_model::SidebarLayoutStyle,
        cx: &mut Context<Self>,
    ) {
        if self.ui_state.sidebar.layout_style != style {
            self.ui_state.sidebar.layout_style = style;
            if !style.is_activity_rail() && self.sidebar_auto_collapsed_for_stage {
                self.sidebar_auto_collapsed_for_stage = false;
                self.ui_state.workbench.sidebar_visible = true;
            }
            self.queue_ui_state();
            self.publish_sidebar_invalidation();
            self.settings_view.update(cx, |settings, cx| {
                settings.notify_settings_changed(cx);
            });
            cx.notify();
        }
    }

    pub(crate) fn onboarding_set_right_workbench_style(
        &mut self,
        style: vibex_desktop_model::RightWorkbenchStyle,
        cx: &mut Context<Self>,
    ) {
        if self.ui_state.right_rail.style != style {
            self.ui_state.right_rail.style = style;
            if style.is_unified_panel() && self.right_rail_panel_open() {
                let _ = self.set_preview_visible_flag(true);
                self.close_right_rail(cx);
            }
            self.sync_unified_right_workbench_snapshot(cx);
            self.queue_ui_state();
            self.settings_view.update(cx, |settings, cx| {
                settings.notify_settings_changed(cx);
            });
            cx.notify();
        }
    }

    pub(crate) fn onboarding_set_bot_space_enabled(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        self.ui_state.bot_sidebar.enabled = enabled;
        self.queue_ui_state();
        self.settings_view.update(cx, |settings, cx| {
            settings.notify_settings_changed(cx);
        });
        cx.notify();
    }

    pub(crate) fn onboarding_set_computer_use_enabled(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        self.set_computer_enabled(enabled, cx);
        self.settings_view.update(cx, |settings, cx| {
            settings.notify_settings_changed(cx);
        });
    }

    pub(crate) fn onboarding_set_speech_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.ui_state.speech.enabled = enabled;
        if enabled && self.ui_state.speech.stt_source == vibex_desktop_model::SpeechSttSource::Off {
            self.ui_state.speech.stt_source = vibex_desktop_model::SpeechSttSource::Builtin;
        }
        self.ui_state.speech.normalize();
        self.queue_ui_state();
        self.settings_view.update(cx, |settings, cx| {
            settings.notify_settings_changed(cx);
        });
        cx.notify();
    }

    pub(crate) fn onboarding_set_worktree_default(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        self.ui_state.workbench.default_new_session_location = if enabled {
            vibex_desktop_model::NewSessionLocation::NewWorktree
        } else {
            vibex_desktop_model::NewSessionLocation::CurrentCheckout
        };
        self.queue_ui_state();
        self.settings_view.update(cx, |settings, cx| {
            settings.notify_settings_changed(cx);
        });
        cx.notify();
    }

    pub(crate) fn onboarding_apply_network_proxy(
        &mut self,
        next: NetworkProxyUiState,
        cx: &mut Context<Self>,
    ) -> bool {
        let applied = self.apply_network_proxy(next, cx);
        cx.notify();
        applied
    }

    pub(crate) fn onboarding_refresh_agents(&mut self, cx: &mut Context<Self>) {
        self.onboarding.refreshing_agents = true;
        self.load_agent_overview(cx);
        let entity = cx.weak_entity();
        cx.spawn(async move |_, cx: &mut gpui::AsyncApp| {
            cx.background_executor()
                .timer(Duration::from_millis(600))
                .await;
            let _ = entity.update(cx, |this, cx| {
                this.onboarding.refreshing_agents = false;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn onboarding_install_managed_agent(
        &mut self,
        agent_id: String,
        cx: &mut Context<Self>,
    ) {
        let Ok(parsed_agent_id) = AgentId::parse(agent_id.clone()) else {
            return;
        };
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if !self
            .onboarding
            .installing_agent_ids
            .insert(agent_id.clone())
        {
            return;
        }
        self.onboarding.agent_install_errors.remove(&agent_id);
        let install_key = agent_id.clone();
        let job = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .install_managed_agent(MutationRequest::new(parsed_agent_id.clone()))
                .await
                .map_err(remote_error_into_vibex)?;
            backend
                .management()
                .update_agent_config(MutationRequest::new(vibex_core::AgentUpdateConfigRequest {
                    agent_id: parsed_agent_id.clone(),
                    added: Some(true),
                    enabled: Some(true),
                    label_override: None,
                    description_override: None,
                    order_index: None,
                    command: None,
                    env: None,
                    params: None,
                    program_preference: None,
                }))
                .await
                .map_err(remote_error_into_vibex)?;
            backend
                .management()
                .refresh_agent_snapshot(vibex_core::AgentRefreshSnapshotRequest {
                    agent_id: parsed_agent_id,
                    cwd_scope: None,
                })
                .await
                .map_err(remote_error_into_vibex)?;
            Ok::<(), vibex_core::VibexError>(())
        });
        let entity = cx.weak_entity();
        let task = cx.spawn(async move |_, cx: &mut gpui::AsyncApp| {
            let outcome = job.await;
            let _ = entity.update(cx, |this, cx| {
                this.onboarding.installing_agent_ids.remove(&agent_id);
                this.onboarding.agent_install_tasks.remove(&agent_id);
                match outcome {
                    Ok(Ok(())) => {
                        this.onboarding.agent_install_errors.remove(&agent_id);
                    }
                    Ok(Err(error)) => {
                        this.onboarding
                            .agent_install_errors
                            .insert(agent_id.clone(), error.to_string());
                    }
                    Err(error) => {
                        this.onboarding
                            .agent_install_errors
                            .insert(agent_id.clone(), error.to_string());
                    }
                }
                this.load_agent_overview(cx);
                cx.notify();
            });
        });
        self.onboarding
            .agent_install_tasks
            .insert(install_key, task);
        cx.notify();
    }

    pub(crate) fn onboarding_open_directory_picker(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.has_active_dialog(cx) {
            return;
        }
        let locale_mode = self.ui_state.appearance.locale;
        let workbench = cx.weak_entity();
        let source = match &self.backend {
            Some(backend)
                if self.remote_client.is_some()
                    && backend
                        .capabilities()
                        .workspace
                        .supports(BackendOperation::WorkspaceBrowseDirectories) =>
            {
                DirectoryBrowseTarget::Authority(backend.clone())
            }
            _ => DirectoryBrowseTarget::Local,
        };
        let remote = source.is_authority();
        let initial_dir = self
            .onboarding
            .selected_workspace_path
            .as_deref()
            .map(str::trim)
            .filter(|root| !root.is_empty() && (remote || Path::new(root).is_dir()))
            .map(PathBuf::from);
        let on_pick: DirectoryPickHandler = Arc::new(move |root_path, _, cx| {
            workbench
                .update(cx, |workbench, cx| {
                    workbench.onboarding.selected_workspace_path = Some(root_path);
                    cx.notify();
                })
                .is_ok()
        });
        let favorites = self.ui_state.workbench.favorite_project_directories.clone();
        let favorites_workbench = cx.weak_entity();
        let on_favorites_change: DirectoryFavoritesHandler = Arc::new(move |favorites, cx| {
            let _ = favorites_workbench.update(cx, |workbench, cx| {
                workbench.set_favorite_project_directories(favorites, cx);
            });
        });
        let dialog_view: Entity<DirectoryPickerDialog> = cx.new(|cx| {
            DirectoryPickerDialog::new(
                locale_mode,
                initial_dir,
                favorites,
                source,
                on_pick,
                on_favorites_change,
                window,
                cx,
            )
        });
        let title = locale::text("Choose project directory", "选择项目目录", "選擇專案目錄");
        let viewport = window.viewport_size();
        let dialog_width = (f32::from(viewport.width) - 48.0).clamp(420.0, 640.0);
        let dialog_height = (f32::from(viewport.height) - 48.0).clamp(1.0, 520.0);
        let dialog_entity = dialog_view.downgrade();
        window.open_dialog(cx, move |dialog, _, cx| {
            let is_dark = cx.theme().is_dark();
            let popover = theme::semantic_color("popover", is_dark);
            let popover_foreground = theme::semantic_color("popover-foreground", is_dark);
            let footer = dialog_entity
                .update(cx, |picker, cx| picker.render_footer(cx).into_any_element())
                .unwrap_or_else(|_| div().into_any_element());
            let content_view = dialog_view.clone();
            dialog
                .entrance(gpui_component::dialog::DialogEntrance::FadeSlide)
                .title(title)
                .w(px(dialog_width))
                .max_w(px(dialog_width))
                .h(px(dialog_height))
                .rounded(px(14.0))
                .bg(popover)
                .text_color(popover_foreground)
                .border_color(popover_foreground.opacity(0.10))
                .keyboard(false)
                .on_ok(|_, _, _| false)
                .overlay(true)
                .overlay_closable(true)
                .content(move |content, _, _| {
                    content
                        .min_h_0()
                        .overflow_hidden()
                        .pt(px(4.0))
                        .child(content_view.clone())
                })
                .footer(footer)
        });
        cx.notify();
    }

    pub(crate) fn onboarding_open_history_import_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_local_history_import_dialog(None, None, window, cx);
    }

    pub(in crate::app) fn run_onboarding_history_import(
        &mut self,
        selections: Vec<vibex_core::LocalHistorySelection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let import_job = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .import_local_history(vibex_backend::MutationRequest::new(selections))
                .await
        });
        let entity = cx.weak_entity();
        cx.spawn_in(window, async move |_, cx| {
            let outcome = import_job.await;
            let _ = entity.update_in(cx, |this, window, cx| match outcome {
                Ok(Ok(result)) => {
                    let imported = result.sessions.len();
                    let first_session = result.sessions.first().map(|session| session.id.clone());
                    this.complete_local_history_import(first_session, cx);
                    if imported > 0 {
                        let message = match locale::current_locale() {
                            locale::ResolvedLocale::ZhCn => {
                                format!("已导入 {imported} 个本地历史会话")
                            }
                            locale::ResolvedLocale::ZhTw => {
                                format!("已匯入 {imported} 個本機歷史工作階段")
                            }
                            _ => {
                                if imported == 1 {
                                    "Imported 1 local session".to_string()
                                } else {
                                    format!("Imported {imported} local sessions")
                                }
                            }
                        };
                        hint_layer::push(
                            window,
                            hint_notification(NotificationType::Success, message),
                            cx,
                        );
                    }
                }
                Ok(Err(error)) => {
                    hint_layer::push(
                        window,
                        hint_notification(NotificationType::Error, error.to_string()),
                        cx,
                    );
                }
                Err(error) => {
                    hint_layer::push(
                        window,
                        hint_notification(NotificationType::Error, error.to_string()),
                        cx,
                    );
                }
            });
        })
        .detach();
    }
}

pub fn bind_foundation_keys(cx: &mut App) {
    let overrides = release_runtime_config()
        .ok()
        .and_then(|config| {
            UiStateStore::new(ui_state_path(&config.home_dir))
                .load_read_only()
                .ok()
        })
        .map(|load| load.state.keyboard.shortcuts)
        .unwrap_or_default();
    let mut bindings: Vec<KeyBinding> = Vec::new();
    for (action, default) in FOUNDATION_SHORTCUTS {
        let effective = overrides
            .get(*action)
            .map(String::as_str)
            .unwrap_or(*default);
        if overrides.contains_key(*action) {
            bind_action(&mut bindings, default, action_name(action), true, cx);
        }
        bind_action(&mut bindings, effective, action, false, cx);
    }
    // Keep Cmd/Ctrl+Shift+P as a secondary command-palette alias (standard
    // desktop editor muscle memory) unless the user reassigned that chord.
    if !overrides
        .values()
        .any(|value| value.eq_ignore_ascii_case("cmd-shift-p"))
    {
        bind_action(
            &mut bindings,
            "cmd-shift-p",
            "open_command_palette",
            false,
            cx,
        );
    }
    bindings.push(KeyBinding::new(
        "/",
        FocusSettingsSearch,
        Some("SettingsDialog && !Input"),
    ));
    let settings_dialog_context = gpui::KeyBindingContextPredicate::parse("SettingsDialog")
        .expect("SettingsDialog key context should parse")
        .into();
    bindings.push(
        KeyBinding::load(
            "secondary-f",
            Box::new(FocusSettingsSearch),
            Some(settings_dialog_context),
            false,
            None,
            cx,
        )
        .expect("secondary-f keybinding should resolve for the host OS"),
    );
    cx.bind_keys(bindings);
}

/// Shortcut text is user data — the overrides the settings page persists, which
/// a hand-edited state file can still corrupt — so it is parsed against the
/// running platform, and a chord that does not parse is left unbound instead of
/// panicking the keymap the way a static `KeyBinding::new` would.
pub(in crate::app) fn push_shortcut_binding(
    bindings: &mut Vec<KeyBinding>,
    keystroke: &str,
    action: Box<dyn gpui::Action>,
    cx: &App,
) {
    match KeyBinding::load(keystroke, action, None, false, None, cx) {
        Ok(binding) => bindings.push(binding),
        Err(error) => tracing::warn!(keystroke, "shortcut left unbound: {error}"),
    }
}

pub(in crate::app) fn bind_action(
    bindings: &mut Vec<KeyBinding>,
    keystroke: &str,
    action: &str,
    unbind: bool,
    cx: &App,
) {
    macro_rules! push {
        ($value:expr, $name:expr) => {
            if unbind {
                push_shortcut_binding(bindings, keystroke, Box::new(Unbind($name.into())), cx);
            } else {
                push_shortcut_binding(bindings, keystroke, Box::new($value), cx);
            }
        };
    }
    match action {
        "new_session" | "vibex::NewSession" => push!(NewSession, "vibex::NewSession"),
        "toggle_sidebar" | "vibex::ToggleSidebar" => push!(ToggleSidebar, "vibex::ToggleSidebar"),
        "toggle_preview" | "vibex::TogglePreview" => push!(TogglePreview, "vibex::TogglePreview"),
        "toggle_right_rail" | "vibex::ToggleRightRail" => {
            push!(ToggleRightRail, "vibex::ToggleRightRail")
        }
        "toggle_composer_mode" | "vibex::ToggleComposerMode" => {
            push!(ToggleComposerMode, "vibex::ToggleComposerMode")
        }
        "rephrase_composer_draft" | "vibex::RephraseComposerDraft" => {
            push!(RephraseComposerDraft, "vibex::RephraseComposerDraft")
        }
        "save_or_open_composer_draft" | "vibex::SaveOrOpenComposerDraft" => {
            push!(SaveOrOpenComposerDraft, "vibex::SaveOrOpenComposerDraft")
        }
        "open_settings" | "vibex::OpenSettings" => push!(OpenSettings, "vibex::OpenSettings"),
        "open_runtime_manager" | "vibex::OpenRuntimeManager" => {
            push!(OpenRuntimeManager, "vibex::OpenRuntimeManager")
        }
        "open_conversation_find" | "vibex::OpenConversationFind" => {
            push!(OpenConversationFind, "vibex::OpenConversationFind")
        }
        "open_command_palette" | "vibex::OpenCommandPalette" => {
            push!(OpenCommandPalette, "vibex::OpenCommandPalette")
        }
        "retry_runtime" | "vibex::RetryRuntime" => push!(RetryRuntime, "vibex::RetryRuntime"),
        "save_active_file" | "vibex::SaveActiveFile" => {
            push!(SaveActiveFile, "vibex::SaveActiveFile")
        }
        "goto_line_in_editor" | "vibex::GoToLineInEditor" => {
            push!(GoToLineInEditor, "vibex::GoToLineInEditor")
        }
        "navigate_back" | "vibex::NavigateBack" => push!(NavigateBack, "vibex::NavigateBack"),
        "navigate_forward" | "vibex::NavigateForward" => {
            push!(NavigateForward, "vibex::NavigateForward")
        }
        "undo_image_edit" | "vibex::UndoImageEdit" => push!(UndoImageEdit, "vibex::UndoImageEdit"),
        "redo_image_edit" | "vibex::RedoImageEdit" => push!(RedoImageEdit, "vibex::RedoImageEdit"),
        "open_quick_open" | "vibex::OpenQuickOpen" => {
            push!(OpenQuickOpen, "vibex::OpenQuickOpen")
        }
        "focus_workspace_search" | "vibex::FocusWorkspaceSearch" => {
            push!(FocusWorkspaceSearch, "vibex::FocusWorkspaceSearch")
        }
        "open_document_outline" | "vibex::OpenDocumentOutline" => {
            push!(OpenDocumentOutline, "vibex::OpenDocumentOutline")
        }
        "toggle_line_comment" | "vibex::ToggleLineComment" => {
            push!(ToggleLineComment, "vibex::ToggleLineComment")
        }
        "format_active_file" | "vibex::FormatActiveFile" => {
            push!(FormatActiveFile, "vibex::FormatActiveFile")
        }
        "zoom_editor_in" | "vibex::ZoomEditorIn" => push!(ZoomEditorIn, "vibex::ZoomEditorIn"),
        "zoom_editor_out" | "vibex::ZoomEditorOut" => {
            push!(ZoomEditorOut, "vibex::ZoomEditorOut")
        }
        "zoom_editor_reset" | "vibex::ZoomEditorReset" => {
            push!(ZoomEditorReset, "vibex::ZoomEditorReset")
        }
        "send_selection_to_chat" | "vibex::SendSelectionToChat" => {
            push!(SendSelectionToChat, "vibex::SendSelectionToChat")
        }
        "split_session_right" | "vibex::SplitSessionRight" => {
            push!(SplitSessionRight, "vibex::SplitSessionRight")
        }
        "split_session_down" | "vibex::SplitSessionDown" => {
            push!(SplitSessionDown, "vibex::SplitSessionDown")
        }
        "focus_next_session_pane" | "vibex::FocusNextSessionPane" => {
            push!(FocusNextSessionPane, "vibex::FocusNextSessionPane")
        }
        "focus_prev_session_pane" | "vibex::FocusPrevSessionPane" => {
            push!(FocusPrevSessionPane, "vibex::FocusPrevSessionPane")
        }
        "close_session_pane" | "vibex::CloseSessionPane" => {
            push!(CloseSessionPane, "vibex::CloseSessionPane")
        }
        "toggle_bot_live_copilot" | "vibex::ToggleBotLiveCoPilot" => {
            push!(ToggleBotLiveCoPilot, "vibex::ToggleBotLiveCoPilot")
        }
        "toggle_bot_live_mute" | "vibex::ToggleBotLiveMute" => {
            push!(ToggleBotLiveMute, "vibex::ToggleBotLiveMute")
        }
        _ => {}
    }
}

pub(in crate::app) fn action_name(action: &str) -> &'static str {
    match action {
        "new_session" => "vibex::NewSession",
        "toggle_sidebar" => "vibex::ToggleSidebar",
        "toggle_preview" => "vibex::TogglePreview",
        "toggle_right_rail" => "vibex::ToggleRightRail",
        "toggle_composer_mode" => "vibex::ToggleComposerMode",
        "rephrase_composer_draft" => "vibex::RephraseComposerDraft",
        "save_or_open_composer_draft" => "vibex::SaveOrOpenComposerDraft",
        "open_settings" => "vibex::OpenSettings",
        "open_runtime_manager" => "vibex::OpenRuntimeManager",
        "open_conversation_find" => "vibex::OpenConversationFind",
        "open_command_palette" => "vibex::OpenCommandPalette",
        "retry_runtime" => "vibex::RetryRuntime",
        "save_active_file" => "vibex::SaveActiveFile",
        "goto_line_in_editor" => "vibex::GoToLineInEditor",
        "navigate_back" => "vibex::NavigateBack",
        "navigate_forward" => "vibex::NavigateForward",
        "undo_image_edit" => "vibex::UndoImageEdit",
        "redo_image_edit" => "vibex::RedoImageEdit",
        "open_quick_open" => "vibex::OpenQuickOpen",
        "focus_workspace_search" => "vibex::FocusWorkspaceSearch",
        "open_document_outline" => "vibex::OpenDocumentOutline",
        "toggle_line_comment" => "vibex::ToggleLineComment",
        "format_active_file" => "vibex::FormatActiveFile",
        "zoom_editor_in" => "vibex::ZoomEditorIn",
        "zoom_editor_out" => "vibex::ZoomEditorOut",
        "zoom_editor_reset" => "vibex::ZoomEditorReset",
        "send_selection_to_chat" => "vibex::SendSelectionToChat",
        "split_session_right" => "vibex::SplitSessionRight",
        "split_session_down" => "vibex::SplitSessionDown",
        "focus_next_session_pane" => "vibex::FocusNextSessionPane",
        "focus_prev_session_pane" => "vibex::FocusPrevSessionPane",
        "close_session_pane" => "vibex::CloseSessionPane",
        "toggle_bot_live_copilot" => "vibex::ToggleBotLiveCoPilot",
        "toggle_bot_live_mute" => "vibex::ToggleBotLiveMute",
        _ => "vibex::NoAction",
    }
}

/// Decides whether this process is the workbench or a second launch that must
/// hand the request to the window that is already open.
///
/// It runs before [`open_workbench_window`] so a second launch never builds a
/// workbench it cannot drive: without this check the shell window opens, the
/// runtime home lock refuses it, and the reader is left looking at
/// `desktop_runtime_home_locked` instead of the Vibex they already had open.
pub fn claim_workbench_launch() -> LaunchClaim {
    match release_runtime_config() {
        Ok(config) => crate::single_instance::claim_launch(&config),
        Err(error) => {
            // A channel that cannot resolve its home also cannot be owned by
            // another launch of it; the window opens and reports the error.
            eprintln!(
                "vibex-desktop: single-instance check skipped ({}): {}",
                error.code, error.message
            );
            LaunchClaim::Unguarded
        }
    }
}

pub fn open_workbench_window(cx: &mut App) -> Result<Task<Result<(), String>>, String> {
    bind_foundation_keys(cx);
    bind_terminal_keys(cx);
    let application_id = release_application_id()
        .map_err(|error| format!("release channel configuration failed ({})", error.code))?;
    // Register the process identity the OS notification centers key on: the
    // Windows AppUserModelID and the Linux application name. Windows needs this
    // before the first toast from an unpackaged build.
    cx.set_app_identity(
        application_id,
        crate::application_display_name(application_id),
    );
    let (initial_w, initial_h) =
        super::ui_driver::initial_window_size().unwrap_or((DEFAULT_WIDTH, DEFAULT_HEIGHT));
    let bounds = Bounds::centered(None, size(px(initial_w as f32), px(initial_h as f32)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        // The window title is what Windows prints beside the taskbar icon, so a
        // client-drawn bar still has to name the application.
        titlebar: Some(crate::workbench_titlebar(application_id)),
        app_id: Some(application_id.to_string()),
        icon: Some(window_icon()?),
        window_min_size: Some(size(px(MIN_WIDTH as f32), px(MIN_HEIGHT as f32))),
        window_decorations: Some(WindowDecorations::Client),
        #[cfg(target_os = "linux")]
        window_background: gpui::WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    let application_id = application_id.to_string();
    let open_task = cx.open_window(options, move |window, cx| {
        let workbench = cx.new(|cx| VibexWorkbench::new(window, cx));
        super::ui_driver::attach_if_configured(workbench.downgrade(), window.window_handle(), cx);
        if let Err(error) =
            crate::system_tray::initialize(workbench.clone(), application_id, window, cx)
        {
            eprintln!("{error}");
            cx.set_quit_mode(gpui::QuitMode::LastWindowClosed);
        }
        window.on_window_should_close(cx, crate::system_tray::handle_window_close);
        cx.new(|cx| Root::new(workbench, window, cx).bg(gpui::transparent_black()))
    });
    Ok(cx.spawn(async move |_| {
        open_task
            .await
            .map(|_| ())
            .map_err(|error| format!("failed to open Vibex workbench: {error}"))
    }))
}

pub(in crate::app) fn release_runtime_config() -> vibex_core::VibexResult<DesktopRuntimeConfig> {
    let mut config = match release_channel()? {
        ReleaseChannel::Stable => DesktopRuntimeConfig::release_stable_default(),
        ReleaseChannel::ReleaseCandidate => DesktopRuntimeConfig::release_candidate_default(),
        ReleaseChannel::Preview => DesktopRuntimeConfig::preview_default(),
    }?;
    config.delegation_sidecar_command = std::env::current_exe().ok();
    // The desktop application is the process that owns the user's desktop
    // session, so it is the only process that may spawn the engine helper on
    // macOS. The feature still starts only when the user turns it on; this
    // makes the desktop build the one that *can*.
    config.computer_use_enabled = vibex_computer_use_requested();
    Ok(config)
}

/// Whether the user turned computer use on.
///
/// The desktop app is the only client that can start the engine, but starting
/// it is still a user decision: an Agent driving the real desktop with real
/// accounts is exactly the capability that must never be enabled by an upgrade.
pub(in crate::app) fn vibex_computer_use_requested() -> bool {
    matches!(
        std::env::var("VIBEX_COMPUTER_USE").as_deref(),
        Ok("1") | Ok("true") | Ok("on") | Ok("yes")
    )
}

pub(in crate::app) fn release_application_id() -> vibex_core::VibexResult<&'static str> {
    match release_channel()? {
        ReleaseChannel::Stable => Ok(STABLE_DESKTOP_APP_ID),
        ReleaseChannel::ReleaseCandidate => Ok(RC_APP_ID),
        ReleaseChannel::Preview => Ok(PREVIEW_APP_ID),
    }
}

pub(in crate::app) fn release_channel() -> vibex_core::VibexResult<ReleaseChannel> {
    resolve_release_channel(
        option_env!("VIBEX_CHANNEL"),
        std::env::var("VIBEX_CHANNEL").ok().as_deref(),
    )
}

pub(in crate::app) fn resolve_release_channel(
    packaged: Option<&str>,
    runtime: Option<&str>,
) -> vibex_core::VibexResult<ReleaseChannel> {
    let packaged = packaged
        .map(|value| ReleaseChannel::parse(value, "packaged"))
        .transpose()?;
    let runtime = runtime
        .map(|value| ReleaseChannel::parse(value, "runtime"))
        .transpose()?;
    if let (Some(packaged), Some(runtime)) = (packaged, runtime)
        && packaged != runtime
    {
        return Err(vibex_core::VibexError::conflict(
            "release_channel_override_rejected",
            "a packaged GPUI channel cannot be changed at runtime",
        ));
    }
    if packaged.is_none() && runtime == Some(ReleaseChannel::Stable) {
        return Err(vibex_core::VibexError::conflict(
            "stable_channel_requires_release_build",
            "stable identity requires an explicitly built stable release artifact",
        ));
    }
    Ok(packaged.or(runtime).unwrap_or(ReleaseChannel::Preview))
}

/// Whether the environment asked for computer use, once.
///
/// Read only to seed the persisted setting: the switch is what decides after
/// the first launch.
pub(in crate::app) fn computer_use_requested_by_environment() -> bool {
    matches!(
        std::env::var("VIBEX_COMPUTER_USE").as_deref(),
        Ok("1") | Ok("true") | Ok("on") | Ok("yes")
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum ComputerDriverAction {
    InstallPinned,
    UpgradeLatest,
    Rollback,
}

/// What the settings page knows about the driver and the desktop.
#[derive(Clone, PartialEq)]
pub(in crate::app) struct ComputerSettingsStatus {
    pub(in crate::app) driver: DriverState,
    /// Optional update metadata returned by `cua-driver check-update --json`.
    pub(in crate::app) driver_update: Option<vibex_computer::driver::DriverUpdateInfo>,
    /// Target version for one-click rollback, when available.
    pub(in crate::app) driver_rollback: Option<String>,
    pub(in crate::app) availability: Option<ComputerAvailability>,
    /// The last message from an install or a check, shown inline.
    pub(in crate::app) note: Option<String>,
    /// What this session's Wayland backend shows, when it is a Wayland session.
    ///
    /// The measurement is what the automatic opt-in acts on, so the page shows
    /// the same number the runtime decided from instead of a bare switch.
    pub(in crate::app) wayland: Option<vibex_computer::driver::WaylandWindowDetection>,
    pub(in crate::app) busy: bool,
}

impl Default for ComputerSettingsStatus {
    fn default() -> Self {
        Self {
            driver: DriverState::Unknown,
            driver_update: None,
            driver_rollback: None,
            availability: None,
            note: None,
            wayland: None,
            busy: false,
        }
    }
}

/// What this machine actually needs before an Agent can act, and why.
///
/// Derived from the machine on every render rather than remembered, so a
/// reinstall, a revoked permission or a restart moves it. The variants are kept
/// apart on purpose: "no driver" and "a driver this configuration refuses to
/// use" look the same to a reader only if the page makes them look the same,
/// and the second one is not fixed by pressing Install again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) enum ComputerReadiness {
    /// The runtime this window talks to is on another machine. Nothing here can
    /// install or drive it.
    RemoteRuntime,
    /// No driver executable was found on this machine.
    DriverMissing,
    /// A driver executable was found but did not answer as a driver: a stale
    /// file, the wrong build, or a wrapper that is not the engine.
    DriverUnresponsive { path: std::path::PathBuf },
    /// A driver is present and the runtime still refuses, for a reason no
    /// amount of installing will change.
    Blocked {
        path: std::path::PathBuf,
        reason: ComputerUnavailableReason,
        detail: Option<String>,
    },
    /// The operating system has not granted what the driver needs.
    PermissionPending {
        path: std::path::PathBuf,
        restart_required: bool,
    },
    /// Everything is in place; the switch is off.
    Off {
        path: std::path::PathBuf,
        version: Option<String>,
    },
    /// Running.
    Ready {
        path: std::path::PathBuf,
        version: Option<String>,
    },
}

impl ComputerReadiness {
    /// Whether pressing Install is the action that changes this state.
    ///
    /// A driver that does not answer is reinstalled: the file is already there,
    /// so "install it" is still the right instruction, while the sentence says
    /// what was actually found.
    pub(in crate::app) fn installs_driver(&self) -> bool {
        matches!(self, Self::DriverMissing | Self::DriverUnresponsive { .. })
    }

    /// Whether the driver is present, whatever else is wrong.
    pub(in crate::app) fn driver_present(&self) -> bool {
        !matches!(
            self,
            Self::DriverMissing | Self::DriverUnresponsive { .. } | Self::RemoteRuntime
        )
    }
}

/// Reads the readiness out of the three facts the runtime reported.
pub(in crate::app) fn computer_readiness(
    local: bool,
    driver: &DriverState,
    availability: Option<&ComputerAvailability>,
    enabled: bool,
) -> ComputerReadiness {
    if !local {
        return ComputerReadiness::RemoteRuntime;
    }
    let (path, version) = match driver {
        DriverState::Installed {
            path,
            version,
            responsive: true,
        } => (path.clone(), version.clone()),
        // A file with the right name that does not answer is its own state:
        // telling the reader to install a driver they already have, or that
        // everything is fine, would both be wrong.
        DriverState::Installed {
            path,
            responsive: false,
            ..
        } => {
            return ComputerReadiness::DriverUnresponsive { path: path.clone() };
        }
        DriverState::InstallFailed { .. } | DriverState::Unknown | DriverState::Installing => {
            return ComputerReadiness::DriverMissing;
        }
        DriverState::Missing => return ComputerReadiness::DriverMissing,
    };
    let Some(availability) = availability else {
        // The driver is there and nothing has been probed yet: the switch is
        // the next thing that matters.
        return if enabled {
            ComputerReadiness::Ready { path, version }
        } else {
            ComputerReadiness::Off { path, version }
        };
    };
    match availability.unavailable_reason {
        None => {
            if enabled {
                ComputerReadiness::Ready { path, version }
            } else {
                ComputerReadiness::Off { path, version }
            }
        }
        // The switch is off, so the runtime reports the feature as disabled
        // rather than probing permissions. That is a state, not a failure.
        Some(ComputerUnavailableReason::FeatureDisabled) => {
            ComputerReadiness::Off { path, version }
        }
        Some(ComputerUnavailableReason::PermissionPending) => {
            ComputerReadiness::PermissionPending {
                path,
                restart_required: false,
            }
        }
        Some(ComputerUnavailableReason::PermissionRestartRequired) => {
            ComputerReadiness::PermissionPending {
                path,
                restart_required: true,
            }
        }
        Some(reason) => ComputerReadiness::Blocked {
            path,
            reason,
            detail: availability.detail.clone(),
        },
    }
}

/// The one-line readiness sentence under the driver buttons.
///
/// It names the one thing that is missing, or the driver in use. It never
/// claims a missing driver when one was found: that is the sentence a reader
/// acts on, and acting on the wrong one costs them an install they did not
/// need.
pub(in crate::app) fn computer_readiness_note(
    readiness: &ComputerReadiness,
    status: &ComputerSettingsStatus,
) -> String {
    if status.busy
        && let Some(note) = status.note.as_deref()
    {
        return note.to_string();
    }
    match readiness {
        ComputerReadiness::RemoteRuntime => locale::text(
            "This window is paired with a runtime on another machine. Install and manage computer \
             use there.",
            "当前窗口连接的是另一台机器上的 runtime，请在那边安装和管理电脑操作。",
            "目前視窗連接的是另一台機器上的 runtime，請在那邊安裝和管理電腦操作。",
        )
        .to_string(),
        ComputerReadiness::DriverMissing => match &status.driver {
            DriverState::InstallFailed { detail } => format!(
                "{} {detail}",
                locale::text(
                    "The last install failed:",
                    "上次安装失败：",
                    "上次安裝失敗："
                )
            ),
            DriverState::Installing => locale::text(
                "Installing. This can take a few minutes.",
                "正在安装，可能需要几分钟。",
                "正在安裝，可能需要幾分鐘。",
            )
            .to_string(),
            DriverState::Unknown => locale::text(
                "Not checked on this machine yet.",
                "尚未在本机检测。",
                "尚未在本機偵測。",
            )
            .to_string(),
            _ => locale::text(
                "No driver on this machine yet.",
                "本机还没有驱动。",
                "本機還沒有驅動。",
            )
            .to_string(),
        },
        ComputerReadiness::DriverUnresponsive { path } => format!(
            "{} {}",
            locale::text(
                "A driver file was found but did not answer as a driver:",
                "找到了驱动文件，但它没有作为驱动响应：",
                "找到了驅動檔案，但它沒有作為驅動回應：",
            ),
            path.display()
        ),
        ComputerReadiness::Blocked {
            path,
            reason,
            detail,
        } => {
            let reason = match reason {
                ComputerUnavailableReason::NoDesktopSession => locale::text(
                    "this machine has no desktop session to act on",
                    "本机没有可操作的桌面会话",
                    "本機沒有可操作的桌面工作階段",
                ),
                ComputerUnavailableReason::AccessibilityBridgeMissing => locale::text(
                    "the accessibility bridge is not running",
                    "无障碍总线没有运行",
                    "無障礙匯流排沒有執行",
                ),
                ComputerUnavailableReason::PlatformUnsupported => locale::text(
                    "this platform cannot be driven",
                    "本平台不支持被操作",
                    "本平台不支援被操作",
                ),
                ComputerUnavailableReason::RunningAsRoot => locale::text(
                    "the runtime is running as root, which is refused",
                    "runtime 以 root 身份运行，已被拒绝",
                    "runtime 以 root 身分執行，已被拒絕",
                ),
                ComputerUnavailableReason::EngineMissing => locale::text(
                    "the engine did not start",
                    "引擎没有启动起来",
                    "引擎沒有啟動起來",
                ),
                ComputerUnavailableReason::RemoteRuntimeUnsupported => locale::text(
                    "the paired runtime is remote",
                    "配对的 runtime 在远端",
                    "配對的 runtime 在遠端",
                ),
                ComputerUnavailableReason::FeatureDisabled => locale::text(
                    "the feature is switched off for this runtime",
                    "该功能在这个 runtime 上被关闭",
                    "該功能在這個 runtime 上被關閉",
                ),
                ComputerUnavailableReason::PermissionPending
                | ComputerUnavailableReason::PermissionRestartRequired => locale::text(
                    "the system permission is not usable yet",
                    "系统权限还不可用",
                    "系統權限還不可用",
                ),
            };
            let mut note = format!(
                "{} — {} ({})",
                locale::text("Driver found, but", "已找到驱动，但", "已找到驅動，但"),
                reason,
                path.display()
            );
            if let Some(detail) = detail {
                note.push_str(&format!(" · {detail}"));
            }
            note
        }
        ComputerReadiness::PermissionPending {
            path,
            restart_required,
        } => {
            let what = if *restart_required {
                locale::text(
                    "The permission is granted but needs a restart of Vibex before it applies.",
                    "权限已授予，但需要重启 Vibex 才生效。",
                    "權限已授予，但需要重新啟動 Vibex 才生效。",
                )
            } else {
                locale::text(
                    "The driver is in place; the operating system still has to allow it.",
                    "驱动已就位，还需要操作系统的授权。",
                    "驅動已就位，還需要作業系統的授權。",
                )
            };
            format!("{what} ({})", path.display())
        }
        ComputerReadiness::Off { path, version } => {
            let mut note = match version {
                Some(version) => format!(
                    "{version} {} — {}",
                    locale::text("ready at", "已就绪：", "已就緒："),
                    path.display()
                ),
                None => format!(
                    "{} — {}",
                    locale::text("Ready at", "已就绪：", "已就緒："),
                    path.display()
                ),
            };
            if let Some(latest) = status
                .driver_update
                .as_ref()
                .filter(|u| u.update_available)
                .and_then(|u| u.latest_version.as_deref())
            {
                note.push_str(&format!(
                    " · {} {latest}",
                    locale::text("Update available:", "有新版本：", "有新版本：")
                ));
            }
            note
        }
        ComputerReadiness::Ready { path, version } => {
            let mut note = match version {
                Some(version) => format!(
                    "{} {version} — {}",
                    locale::text("Running with", "正在使用", "正在使用"),
                    path.display()
                ),
                None => format!(
                    "{} — {}",
                    locale::text("Running with", "正在使用", "正在使用"),
                    path.display()
                ),
            };
            if let Some(latest) = status
                .driver_update
                .as_ref()
                .filter(|u| u.update_available)
                .and_then(|u| u.latest_version.as_deref())
            {
                note.push_str(&format!(
                    " · {} {latest}",
                    locale::text("Update available:", "有新版本：", "有新版本：")
                ));
            }
            note
        }
    }
}

/// What a press on the gated computer-use switch answers with.
///
/// It names the row that lifts the gate rather than leaving the reader to find
/// it: the driver row sits directly below, and "no driver", "a file that does
/// not answer" and "not checked yet" are all answered by the buttons there.
pub(in crate::app) fn computer_driver_gate_tip() -> &'static str {
    locale::text(
        "Install the desktop driver first. The Desktop driver row below has Install and Check \
         again.",
        "请先安装桌面驱动。下方“桌面驱动”一行提供安装和重新检测。",
        "請先安裝桌面驅動。下方「桌面驅動」一列提供安裝和重新偵測。",
    )
}

/// The three permission states, on one line, without inventing a fourth.
///
/// Nothing is probed while the feature is off, and a platform that gates none
/// of the three says so once instead of three times.
pub(in crate::app) fn computer_permission_summary(
    availability: Option<&ComputerAvailability>,
    enabled: bool,
) -> String {
    if !enabled {
        return locale::text(
            "Checked once computer use is on.",
            "打开电脑操作后才会探测。",
            "開啟電腦操作後才會偵測。",
        )
        .to_string();
    }
    let Some(availability) = availability else {
        return locale::text("Not checked yet.", "尚未检测。", "尚未偵測。").to_string();
    };
    let permissions = availability.permissions;
    if permissions.accessibility == vibex_core::ComputerPermissionState::NotRequired
        && permissions.screen_recording == vibex_core::ComputerPermissionState::NotRequired
        && permissions.input_injection == vibex_core::ComputerPermissionState::NotRequired
    {
        return locale::text(
            "This platform does not gate these through a system permission.",
            "本平台不通过系统授权控制这些能力。",
            "本平台不透過系統授權控制這些能力。",
        )
        .to_string();
    }
    let name = |state: vibex_core::ComputerPermissionState| -> &'static str {
        match state {
            vibex_core::ComputerPermissionState::Granted => {
                locale::text("granted", "已授权", "已授權")
            }
            vibex_core::ComputerPermissionState::Denied => {
                locale::text("denied", "已拒绝", "已拒絕")
            }
            vibex_core::ComputerPermissionState::NotDetermined => {
                locale::text("not asked yet", "尚未申请", "尚未申請")
            }
            vibex_core::ComputerPermissionState::RestartRequired => locale::text(
                "granted, restart needed",
                "已授权，需重启",
                "已授權，需重新啟動",
            ),
            vibex_core::ComputerPermissionState::NotRequired => {
                locale::text("not required", "无需授权", "無需授權")
            }
            vibex_core::ComputerPermissionState::Unknown => locale::text("unknown", "未知", "未知"),
        }
    };
    format!(
        "{} {} · {} {} · {} {}",
        locale::text("Accessibility", "无障碍", "無障礙"),
        name(permissions.accessibility),
        locale::text("Screen recording", "屏幕录制", "螢幕錄製"),
        name(permissions.screen_recording),
        locale::text("Input", "输入", "輸入"),
        name(permissions.input_injection),
    )
}

/// The platform's own statement, as the capability group's leading line.
pub(in crate::app) fn computer_platform_note_text(
    availability: Option<&ComputerAvailability>,
) -> String {
    availability
        .map(|availability| availability.support.note.clone())
        .unwrap_or_else(|| {
            locale::text(
                "The platform's capabilities appear here once the driver has been checked.",
                "检测驱动后，这里会显示本平台的能力范围。",
                "偵測驅動後，這裡會顯示本平台的能力範圍。",
            )
            .to_string()
        })
}

/// One capability line: what it is, and whether this platform does it.
pub(in crate::app) struct ComputerCapabilityRow {
    pub(in crate::app) label: &'static str,
    pub(in crate::app) detail: &'static str,
    pub(in crate::app) supported: bool,
}

/// The capability rows, grouped the way a reader would ask about them.
///
/// A platform that cannot do something says so here, next to the switch that
/// would have used it, instead of leaving a user to discover it from a failing
/// action.
pub(in crate::app) fn computer_capability_rows(
    availability: Option<&ComputerAvailability>,
) -> Vec<ComputerCapabilityRow> {
    let support = availability.map(|availability| availability.support.clone());
    let background = support
        .as_ref()
        .map(|support| support.background_input)
        .unwrap_or(true);
    let foreground = support
        .as_ref()
        .map(|support| support.foreground_escalation_available)
        .unwrap_or(true);
    let capture = support
        .as_ref()
        .map(|support| support.window_capture)
        .unwrap_or(true);
    vec![
        ComputerCapabilityRow {
            label: locale::text(
                "Read and drive controls",
                "读取并操作控件",
                "讀取並操作控件",
            ),
            detail: locale::text(
                "The accessibility tree gives the Agent names to act on instead of pixels to guess at.",
                "通过无障碍树按名称操作，而不是靠猜坐标。",
                "透過無障礙樹按名稱操作，而不是靠猜座標。",
            ),
            supported: true,
        },
        ComputerCapabilityRow {
            label: locale::text("Pointer and keyboard", "指针与键盘", "指標與鍵盤"),
            detail: locale::text(
                "Moving, clicking, dragging, typing and key chords.",
                "移动、点击、拖拽、输入文本与组合键。",
                "移動、點擊、拖曳、輸入文字與組合鍵。",
            ),
            supported: true,
        },
        ComputerCapabilityRow {
            label: locale::text("Screen capture", "屏幕截取", "螢幕擷取"),
            detail: locale::text(
                "Frames for the panel, and screenshots for Agents whose adapter forwards images.",
                "为面板提供画面，为具备图片能力的 Agent 提供截图。",
                "為面板提供畫面，為具備圖片能力的 Agent 提供截圖。",
            ),
            supported: capture,
        },
        ComputerCapabilityRow {
            label: locale::text(
                "Acting without taking focus",
                "不抢焦点地操作",
                "不搶焦點地操作",
            ),
            detail: locale::text(
                "Whether the Agent can work in a window you are not looking at, or has to bring \
                 it forward and ask first.",
                "决定 Agent 能否在你没看的窗口里操作，还是必须把它切到前台并先征求同意。",
                "決定 Agent 能否在你沒看的視窗裡操作，還是必須把它切到前景並先徵求同意。",
            ),
            supported: background || foreground,
        },
    ]
}

/// What the Wayland row says about the current decision and measurement.
pub(in crate::app) fn computer_wayland_detail(
    choice: Option<bool>,
    measurement: Option<vibex_computer::driver::WaylandWindowDetection>,
) -> String {
    match (choice, measurement) {
        (Some(false), _) => locale::text(
            "Off for this machine: the driver will not see native Wayland windows.",
            "已为本机关闭：驱动将看不到原生 Wayland 窗口。",
            "已為本機關閉：驅動將看不到原生 Wayland 視窗。",
        )
        .to_string(),
        (Some(true), _) => locale::text(
            "On for this machine: the driver uses its experimental Wayland backend, whether or \
             not a native Wayland window has been detected.",
            "已为本机开启：无论是否检测到原生 Wayland 窗口，驱动都会使用实验性 Wayland 后端。",
            "已為本機開啟：無論是否偵測到原生 Wayland 視窗，驅動都會使用實驗性 Wayland 後端。",
        )
        .to_string(),
        (None, Some(measured)) if measured.wants_opt_in() => format!(
            "{}{}{}",
            locale::text(
                "Native Wayland windows were detected: ",
                "检测到原生 Wayland 窗口：",
                "偵測到原生 Wayland 視窗：",
            ),
            measured.wayland_windows,
            locale::text(
                ". The driver only sees them with its experimental backend, so it was turned on \
                 automatically.",
                " 个。驱动只有通过实验性后端才能看到它们，因此已自动开启。",
                " 個。驅動只有透過實驗性後端才能看到它們，因此已自動開啟。",
            ),
        ),
        (None, Some(measured)) if !measured.backend_available => locale::text(
            "This compositor does not advertise the native Wayland window protocol the driver \
             needs; the driver reads X11 windows instead.",
            "当前合成器没有提供驱动所需的原生 Wayland 窗口协议，驱动只能读取 X11 窗口。",
            "目前合成器沒有提供驅動所需的原生 Wayland 視窗協定，驅動只能讀取 X11 視窗。",
        )
        .to_string(),
        (None, Some(_)) => locale::text(
            "No native Wayland windows were detected; the driver reads X11 windows. Automatic \
             turns the backend on if that changes.",
            "没有检测到原生 Wayland 窗口，驱动读取的是 X11 窗口。之后如果出现，自动模式会开启该后端。",
            "沒有偵測到原生 Wayland 視窗，驅動讀取的是 X11 視窗。之後如果出現，自動模式會開啟該後端。",
        )
        .to_string(),
        (None, None) => locale::text(
            "Check the driver to measure this session. Automatic turns the backend on when it \
             reveals native Wayland windows the driver cannot otherwise see.",
            "检测驱动后会测量本会话。自动模式会在原生 Wayland 窗口只能靠该后端看到时开启它。",
            "偵測驅動後會測量本工作階段。自動模式會在原生 Wayland 視窗只能靠該後端看到時開啟它。",
        )
        .to_string(),
    }
}

pub(in crate::app) fn adjust_u16(value: u16, delta: i16, minimum: u16, maximum: u16) -> u16 {
    (value as i32 + delta as i32).clamp(minimum as i32, maximum as i32) as u16
}

/// The Helper AI page's choices from what the runtime answered.
///
/// Each read may fail on its own — a runtime without the gateway still has
/// Providers or local Agent CLIs — so each slice degrades separately and only
/// its error is shown.
pub(in crate::app) fn helper_ai_catalog(
    gateway: vibex_backend::BackendResult<vibex_core::GatewaySnapshot>,
    providers: vibex_backend::BackendResult<Vec<vibex_core::ModelProviderProfile>>,
    agents: vibex_backend::BackendResult<vibex_core::AgentListResponse>,
) -> HelperAiCatalog {
    let mut errors = Vec::new();
    let (gateway_running, gateway_models) = match gateway {
        Ok(snapshot) => {
            let mut models: Vec<HelperAiGatewayModel> = Vec::new();
            for model in snapshot.models {
                if model.display_id.trim().is_empty()
                    || models.iter().any(|known| known.id == model.display_id)
                {
                    continue;
                }
                let label = if model.provider_name.trim().is_empty() {
                    model.model_id.clone()
                } else {
                    format!("{} · {}", model.provider_name, model.model_id)
                };
                models.push(HelperAiGatewayModel {
                    id: model.display_id,
                    label,
                });
            }
            (snapshot.runtime.base_url().is_some(), models)
        }
        Err(error) => {
            errors.push(format!("{}: {}", error.code, error.message));
            (false, Vec::new())
        }
    };
    let providers_loaded = providers.is_ok();
    let providers = match providers {
        Ok(profiles) => profiles
            .into_iter()
            .filter(|profile| profile.status == vibex_core::ModelProviderProfileStatus::Enabled)
            .map(|profile| {
                let mut models = profile
                    .configured_models
                    .iter()
                    .filter(|model| model.enabled)
                    .map(|model| model.id.clone())
                    .collect::<Vec<_>>();
                if let Some(default) = profile.default_model_id.as_ref()
                    && !default.trim().is_empty()
                    && !models.contains(default)
                {
                    models.insert(0, default.clone());
                }
                HelperAiProviderChoice {
                    id: profile.id.as_str().to_string(),
                    name: profile.display_name.clone(),
                    models,
                }
            })
            .collect(),
        Err(error) => {
            errors.push(format!("{}: {}", error.code, error.message));
            Vec::new()
        }
    };
    let agents_loaded = agents.is_ok();
    let agents = match agents {
        Ok(response) => response
            .agents
            .into_iter()
            .filter(|agent| {
                let has_user_cli = match agent.resolved_origin.as_ref() {
                    Some(origin) => origin.is_user_backed(),
                    None => agent.installed,
                };
                has_user_cli && vibex_core::supports_helper_agent_account(&agent.id)
            })
            .map(|agent| {
                let mut models = Vec::new();
                for model in agent.models {
                    let trimmed = model.trim();
                    if !trimmed.is_empty() && !models.iter().any(|known| known == trimmed) {
                        models.push(trimmed.to_string());
                    }
                }
                let label = if agent.label.trim().is_empty() {
                    agent.id.as_str().to_string()
                } else {
                    agent.label
                };
                HelperAiAgentChoice {
                    id: agent.id.as_str().to_string(),
                    label,
                    models,
                }
            })
            .collect(),
        Err(error) => {
            errors.push(format!("{}: {}", error.code, error.message));
            Vec::new()
        }
    };
    HelperAiCatalog {
        loaded: true,
        providers_loaded,
        agents_loaded,
        gateway_running,
        gateway_models,
        providers,
        agents,
        error: (!errors.is_empty()).then(|| errors.join("\n")),
    }
}

/// Whether the Provider the Helper AI is set to call is gone from the saved,
/// enabled Providers — deleted or disabled since it was chosen.
#[cfg(test)]
pub(in crate::app) fn helper_ai_saved_provider_missing(
    state: &HelperAiUiState,
    catalog: &HelperAiCatalog,
) -> bool {
    state.source == HelperAiSource::Provider
        && catalog.providers_loaded
        && state
            .provider_profile_id
            .as_ref()
            .is_some_and(|id| !catalog.providers.iter().any(|provider| &provider.id == id))
}

/// Where the Helper AI preferences send a call, or `None` when the source is
/// off or incomplete. Delegates to `HelperAiUiState::target`.
pub(in crate::app) fn helper_ai_target(
    state: &HelperAiUiState,
) -> Option<vibex_core::HelperTarget> {
    state.target()
}

/// The Test button's request, or `None` when the source is off or incomplete.
pub(in crate::app) fn helper_ai_test_request(
    state: &HelperAiUiState,
) -> Option<vibex_core::HelperCompletionRequest> {
    Some(vibex_core::HelperCompletionRequest {
        target: state.target()?,
        system: "You are a connectivity check. Reply with exactly: OK".to_string(),
        user: "Reply with OK".to_string(),
        temperature: Some(state.temperature()),
        max_tokens: state.max_output_tokens,
        timeout: std::time::Duration::from_secs(u64::from(state.timeout_secs)),
    })
}

/// A Helper AI failure in the reader's terms, for every helper that shows one,
/// or `None` for a code that is not the Helper AI's own. `helper_unavailable`
/// is left to each helper: what is unavailable on a remote runtime is the
/// feature, and only the feature can name itself.
pub(in crate::app) fn helper_ai_error_copy(code: &str) -> Option<&'static str> {
    Some(match code {
        vibex_core::HELPER_NOT_CONFIGURED => locale::text(
            "Choose a Helper AI model in Settings → Helper AI first.",
            "请先在“设置 → 辅助 AI”中选择模型。",
            "請先在「設定 → 輔助 AI」中選擇模型。",
        ),
        vibex_core::HELPER_GATEWAY_UNAVAILABLE => locale::text(
            "The Model Gateway isn't running. Start it, or point the Helper AI at a Provider.",
            "模型网关未运行。请启动它，或让辅助 AI 改用供应商。",
            "模型閘道未執行。請啟動它，或讓輔助 AI 改用供應商。",
        ),
        vibex_core::HELPER_TIMEOUT => locale::text(
            "The Helper AI took too long to answer. Try again.",
            "辅助 AI 响应超时，请重试。",
            "輔助 AI 回應逾時，請再試一次。",
        ),
        vibex_core::HELPER_UPSTREAM => locale::text(
            "The model refused the request or couldn't be reached.",
            "模型拒绝了请求或无法连接。",
            "模型拒絕了請求或無法連線。",
        ),
        vibex_core::HELPER_EMPTY_REPLY => locale::text(
            "The model returned an empty answer. Try again.",
            "模型返回了空结果，请重试。",
            "模型回傳了空白結果，請再試一次。",
        ),
        _ => return None,
    })
}

/// One line describing a successful test: the model and a bounded reply.
pub(in crate::app) fn helper_ai_test_summary(completion: &vibex_core::HelperCompletion) -> String {
    const MAX_CHARS: usize = 80;
    let reply = completion
        .text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let reply = if reply.chars().count() > MAX_CHARS {
        let mut bounded = reply.chars().take(MAX_CHARS).collect::<String>();
        bounded.push('…');
        bounded
    } else {
        reply
    };
    format!("{} — \"{reply}\"", completion.model)
}

/// Which runtime a status question is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum RuntimeTarget<'a> {
    Local,
    Remote(&'a str),
}

/// The states the runtime manager shows. The transport's twelve states and the
/// embedded runtime's four collapse into these so both sources read the same
/// way in one list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum RuntimeStatePresentation {
    Ready,
    Connecting,
    Degraded,
    Reconnecting,
    NeedsAttention,
    Offline,
    Paused,
    Revoked,
    Incompatible,
    Failed,
    Stopped,
}

/// Status is never carried by color alone: every dot is paired with this.
pub(in crate::app) fn runtime_compatibility_label(
    state: crate::ssh_connection::compat::RuntimeCompatibility,
) -> &'static str {
    use crate::ssh_connection::compat::RuntimeCompatibility;
    match state {
        RuntimeCompatibility::Compatible => locale::text("Compatible", "兼容", "相容"),
        RuntimeCompatibility::UpdateRecommended => {
            locale::text("Update available", "可更新", "可更新")
        }
        RuntimeCompatibility::UpdateRequired => locale::text(
            "Runtime update required",
            "需要更新运行时",
            "需要更新執行階段",
        ),
        RuntimeCompatibility::DesktopUpdateRequired => {
            locale::text("Update Vibex", "需要更新 Vibex", "需要更新 Vibex")
        }
        RuntimeCompatibility::Incompatible => locale::text("Incompatible", "不兼容", "不相容"),
    }
}

pub(in crate::app) fn runtime_state_label(state: RuntimeStatePresentation) -> &'static str {
    match state {
        RuntimeStatePresentation::Ready => locale::text("Ready", "已就绪", "已就緒"),
        RuntimeStatePresentation::Connecting => locale::text("Connecting", "正在连接", "正在連線"),
        RuntimeStatePresentation::Degraded => locale::text("Unstable", "连接不稳定", "連線不穩定"),
        RuntimeStatePresentation::Reconnecting => {
            locale::text("Reconnecting", "正在重连", "正在重新連線")
        }
        RuntimeStatePresentation::NeedsAttention => {
            locale::text("Needs attention", "需要处理", "需要處理")
        }
        RuntimeStatePresentation::Offline => locale::text("Offline", "离线", "離線"),
        RuntimeStatePresentation::Paused => locale::text("Paused", "已暂停", "已暫停"),
        RuntimeStatePresentation::Revoked => {
            locale::text("Access revoked", "授权已失效", "授權已失效")
        }
        RuntimeStatePresentation::Incompatible => {
            locale::text("Incompatible", "版本不兼容", "版本不相容")
        }
        RuntimeStatePresentation::Failed => locale::text("Failed", "启动失败", "啟動失敗"),
        RuntimeStatePresentation::Stopped => locale::text("Not connected", "未连接", "未連線"),
    }
}

pub(in crate::app) fn runtime_state_color(state: RuntimeStatePresentation, cx: &App) -> Hsla {
    let theme = cx.theme();
    match state {
        RuntimeStatePresentation::Ready => theme.success,
        RuntimeStatePresentation::Connecting
        | RuntimeStatePresentation::Degraded
        | RuntimeStatePresentation::Reconnecting
        | RuntimeStatePresentation::NeedsAttention
        | RuntimeStatePresentation::Incompatible => theme.warning,
        RuntimeStatePresentation::Offline
        | RuntimeStatePresentation::Revoked
        | RuntimeStatePresentation::Failed => theme.danger,
        RuntimeStatePresentation::Stopped | RuntimeStatePresentation::Paused => {
            theme.muted_foreground.opacity(0.5)
        }
    }
}

pub(in crate::app) fn runtime_state_text_color(state: RuntimeStatePresentation, cx: &App) -> Hsla {
    match state {
        RuntimeStatePresentation::Stopped | RuntimeStatePresentation::Paused => {
            cx.theme().muted_foreground
        }
        other => runtime_state_color(other, cx),
    }
}

/// Returns the abnormal runtime state that warrants a leading status dot on a
/// sidebar instance tab. Healthy online runtimes return `None` so tabs stay
/// quiet without a green dot.
pub(in crate::app) fn aggregated_instance_tab_abnormal_state(
    state: RuntimeStatePresentation,
    is_online: bool,
    is_connecting: bool,
    is_conflict: bool,
) -> Option<RuntimeStatePresentation> {
    if state != RuntimeStatePresentation::Ready {
        Some(state)
    } else if is_conflict {
        Some(RuntimeStatePresentation::NeedsAttention)
    } else if is_connecting {
        Some(RuntimeStatePresentation::Connecting)
    } else if !is_online {
        Some(RuntimeStatePresentation::Offline)
    } else {
        None
    }
}

pub(in crate::app) fn parse_remote_localhost_port(raw: &str) -> Option<u16> {
    let parsed = url::Url::parse(raw.trim()).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    let host = parsed.host_str()?.to_ascii_lowercase();
    if !matches!(
        host.as_str(),
        "localhost" | "127.0.0.1" | "::1" | "[::1]" | "0.0.0.0"
    ) {
        return None;
    }
    parsed.port_or_known_default()
}

pub(in crate::app) fn rewrite_url_port(raw: &str, local_port: u16) -> Option<String> {
    let mut parsed = url::Url::parse(raw.trim()).ok()?;
    let _ = parsed.set_host(Some("127.0.0.1"));
    let _ = parsed.set_port(Some(local_port));
    Some(parsed.into())
}

/// Formats an SSH profile's human-readable host endpoint (`user@host[:port]`,
/// prefixed with its `~/.ssh/config` alias when distinct from the row title and
/// hostname) so the switcher and dialogs never leak opaque loopback tunnel URLs
/// as a host's primary identity.
pub(in crate::app) fn ssh_profile_endpoint_label(
    profile: &SshConnectionProfile,
    display_label: Option<&str>,
) -> String {
    let host = profile.host.trim();
    let mut endpoint = match profile
        .user
        .as_deref()
        .map(str::trim)
        .filter(|user| !user.is_empty())
    {
        Some(user) => format!("{user}@{host}"),
        None => host.to_string(),
    };
    if profile.port != 0 && profile.port != 22 {
        endpoint.push_str(&format!(":{}", profile.port));
    }
    let alias = profile.ssh_alias.trim();
    let alias_redundant = alias.is_empty()
        || alias.eq_ignore_ascii_case(host)
        || display_label.is_some_and(|label| alias.eq_ignore_ascii_case(label.trim()));
    if alias_redundant {
        endpoint
    } else {
        format!("{alias} · {endpoint}")
    }
}

/// "3 minutes ago" without a formatting dependency: the panel only needs
/// enough resolution to separate "just now" from a stale pairing.
pub(crate) fn relative_time_label(at_ms: i64) -> String {
    let now = unix_timestamp_ms();
    let elapsed_seconds = ((now - at_ms) / 1_000).max(0);
    if elapsed_seconds < 60 {
        return locale::text("just now", "刚刚", "剛剛").to_string();
    }
    let minutes = elapsed_seconds / 60;
    if minutes < 60 {
        return format!("{minutes} {}", locale::text("min ago", "分钟前", "分鐘前"));
    }
    let hours = minutes / 60;
    if hours < 24 {
        return format!("{hours} {}", locale::text("h ago", "小时前", "小時前"));
    }
    let days = hours / 24;
    format!("{days} {}", locale::text("d ago", "天前", "天前"))
}

pub(in crate::app) fn settings_value_chip(text: impl Into<SharedString>) -> Tag {
    Tag::color(ColorName::Neutral)
        .whitespace_normal()
        .max_w_full()
        .font_medium()
        // The chip is itself a flex row, and GPUI measures a text child of one
        // as a single unbreakable line however narrow the row is: the text only
        // wraps inside a box the flex algorithm hands a definite width to, and
        // a `flex_1` box is that box. Without it the value kept its one-line
        // width and painted outside the column it was given.
        .child(div().min_w_0().flex_1().child(text.into()))
}

/// `sha256:…` fingerprint of a base64url DER certificate, so the operator can
/// compare it with the value `vibex-server` printed. `None` when the stored
/// value is not decodable.
pub(in crate::app) fn pinned_certificate_fingerprint(encoded: &str) -> Option<String> {
    use base64::Engine as _;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(encoded)
        .ok()?;
    Some(vibex_core::certificate_fingerprint(&bytes))
}

/// A `data:image/…;base64,…` URL decoded into the format GPUI draws and the
/// bytes it draws.
///
/// The URL is found rather than required to start the string, and its payload
/// ends at the first character that cannot be part of a URL: the caller may
/// hand over an HTML fragment with the URL in an attribute, or the bare URI a
/// message attachment carries. `None` for anything that is not a base64 image
/// in a format GPUI can draw.
pub(in crate::app) fn decode_data_image(data: &str) -> Option<(gpui::ImageFormat, Vec<u8>)> {
    // 32 MiB binary ceiling matches `persist_clipboard_image`; base64 expands
    // by 4/3, plus optional whitespace/header bytes.
    const MAX_ENCODED_DATA_IMAGE_BYTES: usize = 45 * 1024 * 1024;
    const PREFIX: &[u8] = b"data:image/";

    let trimmed = data.trim();
    let data = if vibex_core::is_data_image_uri(trimmed) {
        trimmed
    } else {
        let data_start = data
            .as_bytes()
            .windows(PREFIX.len())
            .position(|window| window.eq_ignore_ascii_case(PREFIX))?;
        &data[data_start..]
    };
    let (header, encoded) = data.split_once(',')?;
    let mut header_parts = header.split(';');
    let mime = header_parts
        .next()?
        .trim()
        .get(5..)?
        .trim()
        .to_ascii_lowercase();
    if !header_parts.any(|part| part.trim().eq_ignore_ascii_case("base64")) {
        return None;
    }
    let format = gpui::ImageFormat::from_mime_type(&mime)?;
    let encoded = encoded
        .split(['"', '\'', '>'])
        .next()
        .unwrap_or_default()
        .trim();
    if encoded.is_empty() || encoded.len() > MAX_ENCODED_DATA_IMAGE_BYTES {
        return None;
    }
    let bytes = BASE64_STANDARD.decode(encoded).ok()?;
    if bytes.is_empty() {
        return None;
    }
    Some((format, bytes))
}

pub(in crate::app) fn decode_html_data_image(html: &str) -> Option<(gpui::ImageFormat, Vec<u8>)> {
    decode_data_image(html)
}

/// The plain text and the workspace paths an agent answer projects to.
///
/// Turn previews, labels and search excerpts read the text; the paths feed the
/// file previews a message links to.
pub(in crate::app) fn agent_markdown_summary(source: &str) -> (String, Vec<String>) {
    let source = utf8_prefix(source, AGENT_TURN_PREVIEW_MARKDOWN_MAX_BYTES);
    let mut seen = BTreeSet::new();
    let paths = markdown_resources(source)
        .into_iter()
        .filter_map(|resource| {
            let path = resolve_workspace_path("", &resource.url)?;
            seen.insert(path.clone()).then_some(path)
        })
        .take(AGENT_TURN_PREVIEW_MARKDOWN_MAX_RESOURCES)
        .collect();
    (markdown_plain_text(source), paths)
}

/// The workspace-relative path a link destination opens.
///
/// A destination written from the filesystem root (`/ws/docs/a.md`) is made
/// relative to the workspace root when it names a path inside it.
pub(in crate::app) fn agent_markdown_preview_path(
    source: &str,
    resolved: &str,
    workspace_root: Option<&str>,
) -> Option<String> {
    let target = resolved.trim_matches('/');
    if target.is_empty() {
        return None;
    }
    let source = source.trim().replace('\\', "/");
    if !source.starts_with('/') {
        return Some(target.to_string());
    }
    let workspace_root = workspace_root.unwrap_or_default().replace('\\', "/");
    let workspace_root = workspace_root.trim_matches('/');
    let relative = (!workspace_root.is_empty())
        .then(|| format!("{workspace_root}/"))
        .and_then(|prefix| target.strip_prefix(&prefix))
        .unwrap_or(target);
    (!relative.is_empty()).then(|| relative.to_string())
}

/// A configured gpui-component text view for one Markdown surface.
///
/// Vibex adds no rendering of its own here: the view owns layout, selection,
/// code highlighting, tables and images, and the only decisions left are the
/// presentation's style and what a link click does.
pub(in crate::app) fn markdown_text_view(
    state: &Entity<TextViewState>,
    presentation: MarkdownPresentation,
    cx: &App,
    on_link_click: impl Fn(&SharedString, &ClickEvent, &mut Window, &mut App) + Send + Sync + 'static,
) -> TextView {
    let mut view = TextView::new(state)
        .selectable(true)
        .text_sm()
        .line_height(px(22.0));
    if let Some(style) = text_view_style(presentation, cx) {
        view = view.style(style);
    }
    view.on_link_click(move |url, event, window, cx| {
        if matches!(
            event,
            ClickEvent::Mouse(mouse) if mouse.up.button == MouseButton::Right
        ) {
            return;
        }
        on_link_click(url, event, window, cx);
    })
}

/// A session Markdown view that claims workspace image embeds, inline
/// reference tokens, inline reply cards, GitHub alerts, LaTeX math, and
/// Mermaid/PlantUML diagrams.
pub(in crate::app) fn session_markdown_text_view(
    state: &Entity<TextViewState>,
    presentation: MarkdownPresentation,
    cx: &App,
    image_plugin: Option<session_images::SessionImagePlugin>,
    token_plugin: Option<inline_tokens::InlineTokenMarkdownPlugin>,
    reply_card_plugin: Option<crate::reply_cards::ReplyCardMarkdownPlugin>,
    on_link_click: impl Fn(&SharedString, &ClickEvent, &mut Window, &mut App) + Send + Sync + 'static,
) -> TextView {
    // A reader who only sees the label cannot tell where a destination goes, so
    // every session Markdown surface names it beside the pointer. A user
    // message's links are attachment keys rather than destinations and keep
    // their own view, which is built by `markdown_text_view`.
    let view = markdown_text_view(state, presentation, cx, on_link_click)
        .link_tooltip(crate::markdown::link_tooltip)
        .code_block_actions(crate::markdown::code_block_actions)
        .table_actions(crate::markdown::table_actions);
    let mut extensions =
        crate::markdown::apply_rich_markdown_extensions(MarkdownExtensions::default());
    let mut parser_revision: u64 = crate::markdown::RICH_MARKDOWN_BASE_PARSER_REVISION;
    if let Some(plugin) = image_plugin {
        parser_revision ^= plugin.parser_revision().rotate_left(17);
        extensions = extensions.plugin(plugin);
    }
    if let Some(plugin) = token_plugin {
        parser_revision ^= plugin.parser_revision();
        extensions = extensions.plugin(plugin);
    }
    if let Some(plugin) = reply_card_plugin {
        parser_revision ^= plugin.parser_revision().rotate_left(31);
        extensions = extensions.plugin(plugin);
    }
    view.markdown_extensions(extensions.parser_revision(parser_revision))
}

/// The platform path a local file destination names.
///
/// A `file:` URL is decoded, an absolute path is taken as-is, and a relative
/// path is returned unchanged. `None` when the destination names no local file
/// at all (a non-file URL scheme).
pub(super) fn file_url_to_path(url: &url::Url) -> Option<std::path::PathBuf> {
    if let Ok(path) = url.to_file_path() {
        return Some(path);
    }
    // On Windows, `url::Url::to_file_path` rejects POSIX `file:///work/...`
    // URIs that omit a drive letter (such as remote/SSH Linux workspaces).
    let local_host = url
        .host_str()
        .is_none_or(|host| host.is_empty() || host.eq_ignore_ascii_case("localhost"));
    if local_host && url.path().starts_with('/') {
        let decoded = percent_encoding::percent_decode_str(url.path())
            .decode_utf8()
            .ok()?;
        return Some(std::path::PathBuf::from(decoded.as_ref()));
    }
    None
}

pub(in crate::app) fn agent_file_operation_platform_path(path: &str) -> Option<std::path::PathBuf> {
    let path = path.trim();
    if path.is_empty() || vibex_core::is_data_uri(path) {
        return None;
    }
    match url::Url::parse(path) {
        Ok(url) if url.scheme() == "file" => file_url_to_path(&url),
        Ok(_) if std::path::Path::new(path).is_absolute() => Some(std::path::PathBuf::from(path)),
        Ok(_) => None,
        Err(_) => Some(std::path::PathBuf::from(path)),
    }
}

pub(in crate::app) fn agent_file_operation_preview_path(
    path: &str,
    workspace_root: Option<&str>,
) -> Option<String> {
    let path = agent_file_operation_platform_path(path)?;
    let path = if path.is_absolute() || path.has_root() {
        // The root may itself have been written from a POSIX shell with a
        // leading `/` before the drive; normalizing both sides keeps the
        // prefix comparison working for either spelling.
        let root = local_file_path(workspace_root?);
        path.strip_prefix(std::path::Path::new(&root))
            .ok()?
            .to_path_buf()
    } else {
        path
    };
    let mut relative = std::path::PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::Normal(segment) => relative.push(segment),
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                relative.pop().then_some(())?;
            }
            std::path::Component::RootDir | std::path::Component::Prefix(_) => return None,
        }
    }
    let relative = relative.to_string_lossy().replace('\\', "/");
    (!relative.is_empty()).then_some(relative)
}

/// The layout a user message body wears inside the pill.
///
/// `body_max_width` is the definite width the pill will give the text (see
/// [`user_message_body_max_width`]). Capping the body there keeps the wrap width
/// identical in the intrinsic pass that sizes the pill and in the final layout
/// that paints it, so the pill can never end up a wrapped line short.
pub(in crate::app) fn user_message_text_body(
    state: &Entity<TextViewState>,
    body_max_width: Option<f32>,
    cx: &App,
) -> AnyElement {
    markdown_text_view(state, MarkdownPresentation::Agent, cx, |_, _, _, _| {})
        .w_auto()
        .min_w_0()
        .max_w_full()
        .when_some(body_max_width, |this, width| this.max_w(px(width)))
        .flex_shrink(1.0)
        .whitespace_normal()
        .into_any_element()
}

/// A user message body for a view that owns no retained state map.
///
/// The layout probes under test render the same body as the timeline, but they
/// are not the workbench: their text view is keyed on the window and carries no
/// find-bar highlight.
#[cfg(test)]
pub(in crate::app) fn probe_user_message_text(
    id: impl Into<ElementId>,
    value: String,
    body_max_width: Option<f32>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let id: ElementId = id.into();
    let source: SharedString = escape_markdown_literal(&value).into();
    let state = window.use_keyed_state(
        SharedString::from(format!("{id}/probe-state")),
        cx,
        |_, cx| TextViewState::markdown(&source, cx),
    );
    state.update(cx, |state, cx| state.set_text(&source, cx));
    user_message_text_body(&state, body_max_width, cx)
}

/// A keyed Markdown view for a probe that owns no retained state map.
#[cfg(test)]
pub(in crate::app) fn probe_markdown_view(
    id: impl Into<ElementId>,
    source: impl Into<SharedString>,
    presentation: MarkdownPresentation,
    cx: &App,
) -> TextView {
    let mut view = TextView::markdown(id, source);
    if let Some(style) = text_view_style(presentation, cx) {
        view = view.style(style);
    }
    view
}

/// The Markdown source and attachment actions of a user message that carries
/// attachments.
///
/// The body is user-authored text, so it is escaped and read literally; every
/// attachment becomes a Markdown link whose destination is a
/// `vibex-attachment:<index>` key the link handler resolves back to its action.
#[cfg(test)]
pub(in crate::app) fn user_message_inline_document(
    text: &str,
    attachments: &[MessageAttachment],
    locale: locale::ResolvedLocale,
    workspace_root: Option<&str>,
) -> (String, Arc<BTreeMap<String, UserMessageAttachmentAction>>) {
    let (source, attachment_actions, _) = user_message_inline_document_with_mentions(
        text,
        attachments,
        &[],
        &[],
        locale,
        workspace_root,
    );
    (source, attachment_actions)
}

pub(in crate::app) type UserMessageInlineDocumentWithMentions = (
    String,
    Arc<BTreeMap<String, UserMessageAttachmentAction>>,
    Arc<BTreeMap<String, vibex_ui::inline_token::InlineTokenKind>>,
);

pub(in crate::app) fn user_message_inline_document_with_mentions(
    text: &str,
    attachments: &[MessageAttachment],
    mentions: &[VibexUseMention],
    known: &[vibex_ui::inline_token::KnownInlineEntity],
    locale: locale::ResolvedLocale,
    workspace_root: Option<&str>,
) -> UserMessageInlineDocumentWithMentions {
    let mut source = String::with_capacity(text.len());
    let mut attachment_actions = BTreeMap::new();
    let mut attachment_kinds = BTreeMap::new();

    let segments = user_message_inline_segment_refs(text, attachments);
    for (segment_index, segment) in segments.iter().enumerate() {
        match segment {
            UserMessageInlineSegmentRef::Text(value) => {
                if value.is_empty() {
                    continue;
                }
                let rendered = vibex_ui::inline_token::render_escaped_markdown_with_tokens(
                    value, mentions, known,
                );
                source.push_str(&rendered);
            }
            UserMessageInlineSegmentRef::Attachment {
                index: attachment_index,
                attachment,
            } => {
                let parsed_ui_quote = vibex_core::parse_ui_surface_quote_attachment(attachment);
                if parsed_ui_quote.is_some() && !text.trim().is_empty() {
                    continue;
                }
                if source
                    .chars()
                    .next_back()
                    .is_some_and(|character| !character.is_whitespace())
                {
                    source.push(' ');
                }
                let kind = if parsed_ui_quote.is_some() {
                    vibex_ui::inline_token::InlineTokenKind::UiSurface
                } else {
                    vibex_ui::inline_token::classify_attachment(attachment)
                };
                let label = if let Some(quote) = parsed_ui_quote {
                    if quote.title.trim().is_empty() {
                        locale::text_for(locale, "UI Card", "智能卡片", "智能卡片").to_string()
                    } else {
                        quote.title
                    }
                } else if attachment.label.trim().is_empty() {
                    locale::text_for(locale, "Image", "图片", "圖片").to_string()
                } else {
                    attachment.label.clone()
                };
                if label.is_empty() {
                    continue;
                }
                if let Some(action) = user_message_attachment_action_at(
                    attachment,
                    Some(*attachment_index),
                    workspace_root,
                ) {
                    let key = format!("vibex-attachment:{segment_index}");
                    attachment_actions.insert(key.clone(), action);
                    attachment_kinds.insert(key.clone(), kind);
                    source.push('[');
                    source.push_str(&escape_markdown_literal(&label));
                    source.push_str("](");
                    source.push_str(&key);
                    source.push(')');
                } else {
                    // Never copy a multi-megabyte inline `data:` URI into a
                    // Markdown link target when no action can resolve it.
                    let target = attachment
                        .uri
                        .as_deref()
                        .filter(|uri| !vibex_core::is_data_uri(uri))
                        .unwrap_or_default()
                        .to_string();
                    let token = vibex_ui::inline_token::InlineToken {
                        kind,
                        label: label.clone(),
                        raw: label.clone(),
                        target,
                        agent_identity: None,
                    };
                    let url = vibex_ui::inline_token::encode_inline_token_url(&token);
                    source.push('[');
                    source.push_str(&escape_markdown_literal(&label));
                    source.push_str("](");
                    source.push_str(&url);
                    source.push(')');
                }
                let next_starts_with_text =
                    segments
                        .get(segment_index + 1)
                        .is_some_and(|segment| match segment {
                            UserMessageInlineSegmentRef::Text(value) => value
                                .chars()
                                .next()
                                .is_some_and(|character| !character.is_whitespace()),
                            UserMessageInlineSegmentRef::Attachment { .. } => true,
                        });
                if next_starts_with_text {
                    source.push(' ');
                }
            }
        }
    }

    (
        source,
        Arc::new(attachment_actions),
        Arc::new(attachment_kinds),
    )
}

#[derive(Clone, PartialEq, Eq)]
pub(in crate::app) enum UserMessageThumbnailCacheTarget {
    Session(Option<VibexSessionId>),
    ChildAgent,
}

/// Compact off-UI-thread thumbnail state for one 64x64 user message tile.
pub(in crate::app) enum UserMessageThumbnailSource {
    /// Compact BGRA `RenderImage` ready to paint directly without touching
    /// GPUI's unbounded `loading_assets` cache.
    Ready(Arc<RenderImage>),
    /// Background decode/downscale is currently in flight; draw a static
    /// placeholder square until completion notifies the timeline surface once.
    Loading,
}

pub(in crate::app) fn user_message_attachment_thumbnail_key(
    attachment: &MessageAttachment,
) -> Option<user_message_thumbnails::UserMessageThumbnailKey> {
    let uri = attachment.uri.as_deref()?.trim();
    if let Some(path) = attachment_local_path(uri) {
        return Some(user_message_thumbnails::UserMessageThumbnailKey::Path(
            PathBuf::from(path),
        ));
    }
    if vibex_core::is_data_image_uri(uri) {
        return Some(user_message_thumbnails::UserMessageThumbnailKey::DataUri(
            user_message_data_uri_key(uri),
        ));
    }
    None
}

/// What activating one of a message's attachments does.
///
/// The strip above the bubble and the inline label in its text resolve through
/// this one function, so a picture and its thumbnail cannot open different
/// things.
#[cfg(test)]
pub(in crate::app) fn user_message_attachment_action(
    attachment: &MessageAttachment,
    workspace_root: Option<&str>,
) -> Option<UserMessageAttachmentAction> {
    user_message_attachment_action_at(attachment, None, workspace_root)
}

pub(in crate::app) fn user_message_attachment_action_at(
    attachment: &MessageAttachment,
    attachment_index: Option<usize>,
    workspace_root: Option<&str>,
) -> Option<UserMessageAttachmentAction> {
    if let Some(quote) = vibex_core::parse_ui_surface_quote_attachment(attachment) {
        return Some(UserMessageAttachmentAction::RevealUiSurface(
            quote.surface_id.to_string(),
        ));
    }
    if vibex_core::is_pasted_text_attachment(attachment) {
        let target = match attachment_index {
            Some(index) => UserMessageImagePreviewTarget::AttachmentIndex(index),
            None => UserMessageImagePreviewTarget::Owned(attachment.clone()),
        };
        return Some(UserMessageAttachmentAction::PreviewPastedText(target));
    }
    if message_attachment_is_image(attachment) {
        let target = match attachment_index {
            Some(index) => UserMessageImagePreviewTarget::AttachmentIndex(index),
            None => UserMessageImagePreviewTarget::Owned(attachment.clone()),
        };
        return Some(UserMessageAttachmentAction::PreviewImage(target));
    }
    let path = attachment.uri.as_deref().and_then(attachment_local_path)?;
    // A file under the session's workspace travels as a workspace-relative
    // path, which is what the code preview's tab identity expects. A file the
    // reader attached from elsewhere (a packaged plugin beside the project, a
    // download, a sibling checkout) must still get a card: the preview accepts
    // absolute external paths unchanged, so falling back to one keeps the card
    // and its click promise instead of silently dropping the attachment.
    let destination = agent_file_operation_preview_path(&path, workspace_root).or_else(|| {
        let path = path.trim();
        (Path::new(path).is_absolute() || path.starts_with('/') || is_windows_drive_path(path))
            .then(|| path.to_string())
    })?;
    Some(UserMessageAttachmentAction::OpenFile(destination))
}

/// The attachments a message carries, in the order its body mentions them,
/// paired with their original index in `attachments` and without cloning.
///
/// A message with text around its pictures is read in that order; attachments
/// the sending client wrote without an inline offset follow it, exactly as
/// [`user_message_inline_document`] lays them out.
pub(in crate::app) fn user_message_attachments_in_display_order<'a>(
    text: &str,
    attachments: &'a [MessageAttachment],
) -> Vec<(usize, &'a MessageAttachment)> {
    user_message_inline_segment_refs(text, attachments)
        .into_iter()
        .filter_map(|segment| match segment {
            UserMessageInlineSegmentRef::Attachment { index, attachment } => {
                Some((index, attachment))
            }
            UserMessageInlineSegmentRef::Text(_) => None,
        })
        .collect()
}

/// The short type word a file card's second line carries (`PDF`, `DOCX`, …).
pub(in crate::app) fn user_message_attachment_type_label(
    attachment: &MessageAttachment,
    locale: locale::ResolvedLocale,
) -> SharedString {
    let extension = attachment
        .display_label()
        .rsplit_once('.')
        .map(|(_, extension)| extension.trim())
        .filter(|extension| {
            !extension.is_empty()
                && extension.len() <= 8
                && extension
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric())
        })
        .map(str::to_ascii_uppercase);
    if let Some(extension) = extension {
        return extension.into();
    }
    if let Some(subtype) = attachment
        .mime_type
        .as_deref()
        .and_then(|mime_type| mime_type.split_once('/'))
        .map(|(_, subtype)| subtype.trim())
        .filter(|subtype| {
            !subtype.is_empty()
                && subtype.len() <= 8
                && subtype
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric())
        })
    {
        return subtype.to_ascii_uppercase().into();
    }
    locale::text_for(locale, "File", "文件", "檔案").into()
}

/// A cheap fingerprint for a `data:` URI used as a thumbnail cache key.
///
/// The payload can be megabytes, so hashing all of it every frame would trade
/// one expensive decode for another. Length plus both ends changes whenever a
/// picture changes in practice, and costs the same regardless of size.
pub(in crate::app) fn user_message_data_uri_key(uri: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let bytes = uri.as_bytes();
    bytes.len().hash(&mut hasher);
    bytes[..bytes.len().min(256)].hash(&mut hasher);
    bytes[bytes.len().saturating_sub(256)..].hash(&mut hasher);
    hasher.finish()
}

/// How many rows `count` attachments of one kind need in a column.
///
/// The strip's rows wrap at the lane width, so the first-layout estimate has to
/// count them the same way before the row is measured. A lane never reports
/// zero rows for a non-empty count, even in a degenerate pane.
pub(in crate::app) fn user_message_attachment_rows(
    count: usize,
    item_width: f32,
    column_width: f32,
) -> usize {
    if count == 0 {
        return 0;
    }
    let per_row = (((column_width + USER_MESSAGE_ATTACHMENT_GAP_PX)
        / (item_width + USER_MESSAGE_ATTACHMENT_GAP_PX))
        .floor() as usize)
        .max(1);
    count.div_ceil(per_row)
}

/// One picture in the strip above a user message.
///
/// The library's `Attachment` would draw the square, but its click layer is a
/// pointer-only overlay with no focus or keyboard activation. A picture is the
/// whole control here, so it is a `Button` whose child is the image; focus,
/// Enter/Space, hover, the tooltip and the accessible name all come from the
/// component.
#[allow(clippy::too_many_arguments)]
pub(in crate::app) fn render_user_message_image_tile(
    row_id: &str,
    index: usize,
    label: SharedString,
    source: UserMessageThumbnailSource,
    action: UserMessageAttachmentAction,
    locator: UserMessageRowAttachmentLocator,
    entity: WeakEntity<VibexWorkbench>,
    cx: &App,
) -> Button {
    let action_label: SharedString = format!(
        "{}: {label}",
        locale::text("Preview image", "预览图片", "預覽圖片")
    )
    .into();
    let fallback_color = cx.theme().muted_foreground;
    let content = match source {
        UserMessageThumbnailSource::Ready(image) => img(image)
            .size_full()
            .rounded(cx.theme().radius)
            .object_fit(ObjectFit::Cover)
            .into_any_element(),
        UserMessageThumbnailSource::Loading => div()
            .size_full()
            .rounded(cx.theme().radius)
            .flex()
            .items_center()
            .justify_center()
            .child(
                Icon::default()
                    .path("icons/vibex/image.svg")
                    .size(px(18.0))
                    .text_color(fallback_color),
            )
            .into_any_element(),
    };
    Button::new(SharedString::from(format!(
        "user-message-attachment:{row_id}:{index}"
    )))
    .ghost()
    .compact()
    .p(px(2.0))
    .size(px(USER_MESSAGE_ATTACHMENT_TILE_PX))
    .rounded(cx.theme().radius_lg)
    .overflow_hidden()
    .bg(cx.theme().muted)
    .tooltip(action_label.clone())
    .accessibility_label(action_label)
    .on_click(move |_, window, cx| {
        let action = action.clone();
        let locator = locator.clone();
        let _ = entity.update(cx, |this, cx| {
            this.open_user_message_attachment_for_row(Some(&locator), action, window, cx);
        });
    })
    .child(content)
}

/// One file in the strip under a user message's pictures.
///
/// This is the library's `Attachment` card: media, title, description and an
/// actions slot. The visible `Open` button in that slot is the keyboard path;
/// the card's own click layer is the pointer shortcut, so an accessible user
/// never depends on the part that cannot take focus.
#[allow(clippy::too_many_arguments)]
pub(in crate::app) fn render_user_message_file_card(
    row_id: &str,
    index: usize,
    label: SharedString,
    type_label: SharedString,
    action: UserMessageAttachmentAction,
    entity: WeakEntity<VibexWorkbench>,
    locale: locale::ResolvedLocale,
    cx: &App,
) -> Attachment {
    let open_label: SharedString = locale::text_for(locale, "Open", "打开", "開啟").into();
    let action_label: SharedString = format!(
        "{}: {label}",
        locale::text_for(locale, "Open attachment", "打开附件", "開啟附件")
    )
    .into();
    let card_id = SharedString::from(format!("user-message-attachment:{row_id}:{index}"));
    let click_entity = entity.clone();
    let click_action = action.clone();
    Attachment::new()
        .id(card_id.clone())
        .tooltip(label.clone())
        .media(
            AttachmentMedia::new().child(
                Icon::new(IconName::File)
                    .size(px(20.0))
                    .text_color(cx.theme().muted_foreground),
            ),
        )
        .content(
            AttachmentContent::new()
                .title(AttachmentTitle::new(label))
                .description(AttachmentDescription::new(type_label)),
        )
        .actions(
            AttachmentActions::new().child(
                Button::new(SharedString::from(format!("{card_id}:open")))
                    .small()
                    .ghost()
                    .compact()
                    .label(open_label)
                    .tooltip(action_label.clone())
                    .accessibility_label(action_label)
                    .on_click(move |_, window, cx| {
                        let action = action.clone();
                        let _ = entity.update(cx, |this, cx| {
                            this.open_user_message_attachment(action, window, cx);
                        });
                    }),
            ),
        )
        .on_click(move |_, window, cx| {
            let action = click_action.clone();
            let _ = click_entity.update(cx, |this, cx| {
                this.open_user_message_attachment(action, window, cx);
            });
        })
}

/// One collapsed pasted-text block rendered as a compact placeholder card above
/// a user message bubble, with hover preview popover and click / View modal.
#[allow(clippy::too_many_arguments)]
pub(in crate::app) fn render_user_message_pasted_text_card(
    row_id: &str,
    index: usize,
    attachment_index: usize,
    label: SharedString,
    summary_line: SharedString,
    action: UserMessageAttachmentAction,
    locator: UserMessageRowAttachmentLocator,
    entity: WeakEntity<VibexWorkbench>,
    locale: locale::ResolvedLocale,
    cx: &App,
) -> AnyElement {
    let view_label: SharedString = locale::text_for(locale, "View", "查看", "查看").into();
    let action_label: SharedString = format!(
        "{}: {label}",
        locale::text_for(
            locale,
            "Preview pasted text",
            "预览粘贴内容",
            "預覽貼上內容"
        )
    )
    .into();
    let card_id = SharedString::from(format!("user-message-pasted-text:{row_id}:{index}"));
    let accent =
        inline_tokens::inline_token_color(vibex_ui::inline_token::InlineTokenKind::Paste, cx);
    let click_entity = entity.clone();
    let click_action = action.clone();
    let click_locator = locator.clone();
    let button_entity = entity.clone();
    let button_action = action.clone();
    let button_locator = locator.clone();
    let card = Attachment::new()
        .id(card_id.clone())
        .media(
            AttachmentMedia::new()
                .child(Icon::new(IconName::Copy).size(px(18.0)).text_color(accent)),
        )
        .content(
            AttachmentContent::new()
                .title(AttachmentTitle::new(label.clone()))
                .description(AttachmentDescription::new(summary_line)),
        )
        .actions(
            AttachmentActions::new().child(
                Button::new(SharedString::from(format!("{card_id}:view")))
                    .small()
                    .ghost()
                    .compact()
                    .label(view_label)
                    .accessibility_label(action_label)
                    .on_click(move |_, window, cx| {
                        let action = button_action.clone();
                        let locator = button_locator.clone();
                        let _ = button_entity.update(cx, |this, cx| {
                            this.open_user_message_attachment_for_row(
                                Some(&locator),
                                action,
                                window,
                                cx,
                            );
                        });
                    }),
            ),
        )
        .on_click(move |_, window, cx| {
            let action = click_action.clone();
            let locator = click_locator.clone();
            let _ = click_entity.update(cx, |this, cx| {
                this.open_user_message_attachment_for_row(Some(&locator), action, window, cx);
            });
        });

    let hover_entity = entity;
    let hover_locator = locator;
    let hover_label = label;
    let hover_card_id = SharedString::from(format!("user-message-pasted-hover:{row_id}:{index}"));
    gpui_component::hover_card::HoverCard::new(hover_card_id.clone())
        .anchor(gpui::Anchor::TopRight)
        .open_delay(crate::pasted_text_preview::PASTE_HOVER_OPEN_DELAY)
        .close_delay(crate::pasted_text_preview::PASTE_HOVER_CLOSE_DELAY)
        .p_0()
        .trigger(card)
        .content(move |_, _, cx| {
            let hover_state = cx.entity().downgrade();
            let snippet = hover_entity
                .update(cx, |this, _| {
                    let attachment =
                        this.resolve_user_message_attachment_at(&hover_locator, attachment_index)?;
                    this.pasted_text_preview_cache
                        .get_or_load_attachment(&attachment)
                })
                .ok()
                .flatten();
            let copy_entity = hover_entity.clone();
            let copy_locator = hover_locator.clone();
            let open_entity = hover_entity.clone();
            let open_locator = hover_locator.clone();
            let open_action = action.clone();
            crate::pasted_text_preview::render_pasted_text_hover_card_content(
                hover_card_id.as_ref(),
                hover_label.as_ref(),
                snippet.as_ref(),
                hover_state,
                locale,
                Arc::new(move |_, cx| {
                    let _ = copy_entity.update(cx, |this, cx| {
                        if let Some(attachment) =
                            this.resolve_user_message_attachment_at(&copy_locator, attachment_index)
                        {
                            crate::pasted_text_preview::copy_pasted_text_attachment_to_clipboard(
                                &attachment,
                                cx,
                            );
                        }
                    });
                }),
                Arc::new(move |window, cx| {
                    let action = open_action.clone();
                    let locator = open_locator.clone();
                    let _ = open_entity.update(cx, |this, cx| {
                        this.open_user_message_attachment_for_row(
                            Some(&locator),
                            action,
                            window,
                            cx,
                        );
                    });
                }),
                cx,
            )
        })
        .into_any_element()
}

/// One quoted UI surface reference rendered as a structured placeholder block
/// above the user message bubble.
pub(in crate::app) fn render_user_message_ui_quote_card(
    row_id: &str,
    index: usize,
    quote: &vibex_core::UiSurfaceQuoteReference,
    action: UserMessageAttachmentAction,
    entity: WeakEntity<VibexWorkbench>,
    locale: locale::ResolvedLocale,
    cx: &App,
) -> Attachment {
    let title_text = if quote.title.trim().is_empty() {
        locale::text_for(locale, "UI Card", "智能卡片", "智能卡片").to_string()
    } else {
        quote.title.trim().to_string()
    };
    let description_text = quote
        .selected_summary
        .as_deref()
        .map(str::trim)
        .filter(|summary| !summary.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            let origin = quote.origin_label.trim();
            if origin.is_empty() {
                locale::text_for(locale, "Quoted UI Card", "引用卡片", "引用卡片").to_string()
            } else {
                format!(
                    "{origin} · {}",
                    locale::text_for(locale, "Quoted Card", "引用卡片", "引用卡片")
                )
            }
        });
    let tooltip_text: SharedString = format!("{title_text} — {description_text}").into();
    let title: SharedString = title_text.into();
    let description: SharedString = description_text.into();
    let view_label: SharedString = locale::text_for(locale, "View", "查看", "查看").into();
    let action_label: SharedString = format!(
        "{}: {title}",
        locale::text_for(locale, "Jump to UI card", "定位到卡片", "定位到卡片")
    )
    .into();
    let card_id = SharedString::from(format!("user-message-ui-quote:{row_id}:{index}"));
    let click_entity = entity.clone();
    let click_action = action.clone();
    Attachment::new()
        .id(card_id.clone())
        .tooltip(tooltip_text)
        .media(
            AttachmentMedia::new().child(
                Icon::new(IconName::LayoutDashboard)
                    .size(px(18.0))
                    .text_color(cx.theme().info),
            ),
        )
        .content(
            AttachmentContent::new()
                .title(AttachmentTitle::new(title))
                .description(AttachmentDescription::new(description)),
        )
        .actions(
            AttachmentActions::new().child(
                Button::new(SharedString::from(format!("{card_id}:view")))
                    .small()
                    .ghost()
                    .compact()
                    .label(view_label)
                    .tooltip(action_label.clone())
                    .accessibility_label(action_label)
                    .on_click(move |_, window, cx| {
                        let action = action.clone();
                        let _ = entity.update(cx, |this, cx| {
                            this.open_user_message_attachment(action, window, cx);
                        });
                    }),
            ),
        )
        .on_click(move |_, window, cx| {
            let action = click_action.clone();
            let _ = click_entity.update(cx, |this, cx| {
                this.open_user_message_attachment(action, window, cx);
            });
        })
}

pub(in crate::app) fn render_user_message_delivery_button(
    row_id: &str,
    delivery: UserMessageDelivery,
    cx: &App,
) -> Option<Button> {
    let (icon_path, label, accent) = match delivery {
        UserMessageDelivery::Steer => (
            "icons/vibex/corner-down-right.svg",
            locale::text(
                "Steered into the running turn",
                "已引导运行中的回合",
                "已引導執行中的回合",
            ),
            cx.theme().success,
        ),
        UserMessageDelivery::Resend => (
            "icons/vibex/rotate-ccw.svg",
            locale::text(
                "Interrupted the turn and resent",
                "已打断上一轮并重新发送",
                "已打斷上一輪並重新傳送",
            ),
            cx.theme().warning,
        ),
        UserMessageDelivery::Prompt => return None,
    };
    let label = SharedString::from(label);
    Some(
        Button::new(SharedString::from(format!(
            "user-message-delivery:{row_id}"
        )))
        .ghost()
        .xsmall()
        // The accent belongs to the glyph, not to the button's text style, so
        // hovering the pill cannot wash the delivery hue out.
        .icon(Icon::default().path(icon_path).text_color(accent))
        .accessibility_label(label.clone())
        .tooltip(label),
    )
}

/// The mark a `/goal` user message wears on the same edge as a delivery.
///
/// A goal prompt is an ordinary message, so it is marked the way deliveries
/// are: an icon-only ghost button in the bubble's lower-edge reaction region
/// whose library tooltip says what the message did, never a glyph wedged into
/// the first line of the bubble body.
pub(in crate::app) fn render_user_message_goal_button(row_id: &str, cx: &App) -> Button {
    let label = SharedString::from(locale::text("Goal message", "目标消息", "目標訊息"));
    Button::new(SharedString::from(format!("goal-message-badge:{row_id}")))
        .ghost()
        .xsmall()
        .icon(Icon::new(IconName::Map).text_color(cx.theme().primary))
        .accessibility_label(label.clone())
        .tooltip(label)
}

/// The emoji the Agent attached to a user message.
///
/// The runtime records a reaction as a hidden system notice whose provider
/// correlation names the target item; the conversation projection drops the
/// notice from the rows, so this is the only place it is read. When the Agent
/// changes its reaction, the newest notice for that item wins.
pub(in crate::app) fn user_message_reaction_from_items(
    item_ids: &[String],
    items: &[TimelineItem],
) -> Option<SharedString> {
    items
        .iter()
        .filter_map(|item| {
            let TimelinePayload::SystemNotice(notice) = &item.payload else {
                return None;
            };
            let target = item
                .provider_correlation_id
                .as_deref()?
                .strip_prefix(VIBEX_USE_REACTION_CORRELATION_PREFIX)?;
            item_ids
                .iter()
                .any(|item_id| item_id == target)
                .then(|| (item.sequence, notice.message.clone()))
        })
        .max_by_key(|(sequence, _)| *sequence)
        .map(|(_, emoji)| SharedString::from(emoji))
}

/// The bubble's lower-edge reaction region, holding every mark the row earned.
///
/// The Agent's emoji leads; the goal badge and delivery accent keep the trailing
/// corner. All share one pill so the row does not grow a second floating
/// surface.
pub(in crate::app) fn render_user_message_edge_reactions(
    row_id: &str,
    delivery: UserMessageDelivery,
    is_goal_message: bool,
    reaction: Option<SharedString>,
    cx: &App,
) -> Option<BubbleReactions> {
    let has_action = is_goal_message || delivery != UserMessageDelivery::Prompt;
    let mut reactions = BubbleReactions::new();
    // A reaction that stands alone is the common case. Trim the library's
    // decorative inset a little so it reads as a quiet mark, not a badge.
    if reaction.is_some() && !has_action {
        reactions = reactions.px(px(4.0)).py(px(1.0));
    }
    let mut has_mark = false;
    if let Some(emoji) = reaction {
        reactions = reactions.child(
            div()
                .id(SharedString::from(format!(
                    "user-message-reaction:{row_id}"
                )))
                .flex()
                .items_center()
                // A reaction that shares the pill with an action loses the
                // library's decorative padding, so it pays for its own inset.
                .when(has_action, |this| this.px(px(4.0)))
                .text_sm()
                .aria_label(locale::text(
                    "AI reacted to this message",
                    "AI 回应了这条消息",
                    "AI 回應了這則訊息",
                ))
                .child(emoji),
        );
        has_mark = true;
    }
    if is_goal_message {
        reactions = reactions.action(render_user_message_goal_button(row_id, cx));
        has_mark = true;
    }
    if let Some(delivery) = render_user_message_delivery_button(row_id, delivery, cx) {
        reactions = reactions.action(delivery);
        has_mark = true;
    }
    has_mark.then_some(reactions)
}

/// The strip an edge-anchored reaction hangs into below the bubble.
///
/// `BubbleReactions` anchors itself a fixed `1.25rem` below the bubble's bottom
/// edge. Reserving the same strip under the bubble keeps the pill clear of the
/// row's hover action line instead of overlapping it.
pub(in crate::app) const USER_MESSAGE_EDGE_REACTION_HANG: f32 = 20.0;

pub(in crate::app) fn render_user_message_bubble(
    body: AnyElement,
    edge_reactions: Option<BubbleReactions>,
    background: gpui::Hsla,
    foreground: gpui::Hsla,
    fill_width: bool,
) -> gpui_component::bubble::Bubble {
    // Codex-parity: compact rounded-xl pill rendered by the library Bubble.
    // The 78% width contract stays on the definite-width row wrapper; the
    // bubble hugs its content and shrinks when the wrapper is the constraint.
    // The inline editor subtree is percentage-width all the way down and has
    // no intrinsic width, so edit mode must fill the wrapper on both the
    // Bubble and its visible BubbleContent surface or the hug collapses the
    // pill.
    //
    // A queued delivery rides the library's edge reaction region, so the body
    // keeps the full content width and wrapped lines align to the text.
    Bubble::new()
        .alignment(MessageAlignment::End)
        .flex_shrink(1.0)
        .max_w_full()
        .when(fill_width, |this| this.w_full())
        .when_some(edge_reactions, |this, reactions| {
            this.mb(px(USER_MESSAGE_EDGE_REACTION_HANG))
                .reactions(reactions)
        })
        .content(
            BubbleContent::new()
                .bg(background)
                .text_color(foreground)
                .rounded(px(12.0))
                .px(px(14.0))
                .py(px(10.0))
                .text_sm()
                .line_height(relative(1.5))
                .shadow_sm()
                .when(fill_width, |this| this.w_full())
                .child(body),
        )
}

/// Whether a retained Markdown surface belongs to the row a menu was opened on.
pub(in crate::app) fn markdown_surface_matches(id: &str, prefixes: &[String]) -> bool {
    prefixes
        .iter()
        .any(|prefix| id == prefix || id.starts_with(&format!("{prefix}:")))
}

/// Turn arbitrary selected text into a Markdown blockquote.
pub(in crate::app) fn context_menu_blockquote(text: &str) -> String {
    let trimmed = text.trim_end();
    if trimmed.trim().is_empty() {
        return String::new();
    }
    trimmed
        .lines()
        .map(|line| {
            if line.trim().is_empty() {
                ">".to_string()
            } else {
                format!("> {line}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(in crate::app) fn selection_menu_header(count: usize) -> String {
    match locale::current_locale() {
        locale::ResolvedLocale::ZhCn => format!("已选 {count} 个字符"),
        locale::ResolvedLocale::ZhTw => format!("已選 {count} 個字元"),
        _ => format!("{count} characters selected"),
    }
}

/// The first useful line of a selection, bounded for the find field.
pub(in crate::app) fn selection_find_query(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| line.chars().take(120).collect())
        .unwrap_or_default()
}

/// The URL a selection names, when it names exactly one external destination.
pub(in crate::app) fn single_external_url(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
        return None;
    }
    validate_external_open_url(trimmed).ok().map(|url| url.url)
}

pub(in crate::app) fn activity_row_kind_label(kind: TimelineRowKind) -> &'static str {
    match kind {
        TimelineRowKind::UserMessage => locale::text("You", "你", "你"),
        TimelineRowKind::AgentMessage => locale::text("Agent", "Agent", "Agent"),
        TimelineRowKind::Reasoning => locale::text("Thought", "思考", "思考"),
        TimelineRowKind::Plan | TimelineRowKind::TodoUpdate => locale::text("Plan", "计划", "計畫"),
        TimelineRowKind::ToolCall => locale::text("Tool", "工具", "工具"),
        TimelineRowKind::Command => locale::text("Command", "命令", "命令"),
        TimelineRowKind::FileOperation => locale::text("File Change", "文件变更", "檔案變更"),
        TimelineRowKind::WebSearch => locale::text("Web Search", "网页搜索", "網頁搜尋"),
        TimelineRowKind::Collaboration => locale::text("Collaboration", "协作", "協作"),
        TimelineRowKind::ImageGeneration => locale::text("Image", "图片", "圖片"),
        TimelineRowKind::GitNotice | TimelineRowKind::SystemNotice => {
            locale::text("Notice", "通知", "通知")
        }
        TimelineRowKind::PermissionRequest => {
            locale::text("Permission Request", "权限请求", "權限請求")
        }
        TimelineRowKind::PermissionResolution => locale::text("Permission", "权限", "權限"),
        TimelineRowKind::ElicitationRequest => locale::text("Question", "提问", "提問"),
        TimelineRowKind::ElicitationResolution => locale::text("Answer", "回答", "回答"),
        TimelineRowKind::UiSurface => locale::text("Agent UI", "Agent 卡片", "Agent 卡片"),
        TimelineRowKind::UiSurfaceAction => locale::text("UI Action", "卡片响应", "卡片回應"),
        TimelineRowKind::Retry => locale::text("Retry", "重试", "重試"),
        TimelineRowKind::Error => locale::text("Error", "错误", "錯誤"),
    }
}

pub(in crate::app) fn push_conversation_row(out: &mut String, speaker: &str, body: &str) {
    let body = body.trim();
    if body.is_empty() {
        return;
    }
    out.push_str("## ");
    out.push_str(speaker);
    out.push_str("\n\n");
    out.push_str(body);
    out.push_str("\n\n");
}

pub(in crate::app) fn should_suppress_auto_computer_panel_for_saygo(
    auto_open_panel_in_saygo: bool,
    global_virtual_desktop: bool,
    active_live: Option<&vibex_core::BotLiveCoPilotSnapshot>,
    computer_session_id: Option<&vibex_core::ComputerSessionId>,
    agent_session_id: &VibexSessionId,
) -> bool {
    if auto_open_panel_in_saygo || global_virtual_desktop {
        return false;
    }
    let Some(live) = active_live else {
        return false;
    };
    if live.phase == vibex_core::BotLiveCoPilotPhase::Stopped
        || live.capture_scope == vibex_core::BotLiveCaptureScope::VirtualDesktop
    {
        return false;
    }
    let matches_computer_session =
        computer_session_id.is_some_and(|csid| live.computer_session_id.as_ref() == Some(csid));
    let matches_ephemeral_session =
        live.ephemeral_agent_session_id.as_ref() == Some(agent_session_id);
    matches_computer_session || matches_ephemeral_session
}
