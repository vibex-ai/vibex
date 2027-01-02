use super::*;

impl VibexWorkbench {
    pub(in crate::app) fn provision_wsl_distro(
        &mut self,
        distro: String,
        port: u16,
        cx: &mut Context<Self>,
    ) {
        // A deployment already owns the progress surface. A second click must
        // not start a competing install; reopen the run in flight instead.
        if self
            .wsl_provisioning
            .as_ref()
            .is_some_and(|snapshot| !snapshot.status.is_terminal())
        {
            self.open_wsl_progress_dialog(cx);
            return;
        }
        let Some(config) = self.config.clone() else {
            let error = "the runtime configuration is unavailable".to_string();
            self.wsl_error = Some(error.clone());
            self.queue_settings_operation_notice(SettingsOperationNotice::error(error), cx);
            cx.notify();
            return;
        };
        let app_update = match self.app_update_service(&config) {
            Ok(service) => service,
            Err(error) => {
                self.wsl_error = Some(error.clone());
                self.queue_settings_operation_notice(SettingsOperationNotice::error(error), cx);
                cx.notify();
                return;
            }
        };
        let desktop_home = config.home_dir.clone();
        self.wsl_error = None;
        let attempt_id = self.wsl_provisioning_attempt.wrapping_add(1).max(1);
        self.wsl_provisioning_attempt = attempt_id;
        let stage = Arc::new(std::sync::Mutex::new(WslProvisioningStage::default()));
        self.wsl_provisioning_stage = Some(stage.clone());
        self.wsl_provisioning = Some(WslProvisioningSnapshot::running(
            attempt_id,
            distro.clone(),
            port,
        ));
        self.sync_wsl_provisioning_settings(cx);
        // The dialog appears on the click that started the work, not after the
        // manifest and the artifact download have already spent minutes.
        self.open_wsl_progress_dialog(cx);
        let runner_stage = stage.clone();
        self.wsl_provisioning_poll_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(120))
                        .await;
                    let keep_going = entity
                        .update(cx, |this, cx| this.poll_wsl_provisioning_stage(&stage, cx))
                        .ok()
                        .unwrap_or(false);
                    if !keep_going {
                        break;
                    }
                }
            },
        ));
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            publish_wsl_provisioning_stage(
                &runner_stage,
                WslProvisioningStage::new(
                    WslProvisioningStep::PreparingDistro,
                    locale::text(
                        "Reading the distro's HOME…",
                        "正在读取发行版的 HOME…",
                        "正在讀取發行版的 HOME…",
                    ),
                ),
            );
            let mut command = WslCommand::new("wsl.exe", &distro);
            let output = command
                .run_script("printf '%s' \"$HOME\"", &[])
                .map_err(|error| format!("{}: {}", error.code, error.message))?;
            let remote_home = output.stdout_lossy().trim().to_string();
            if !remote_home.starts_with('/') || remote_home.contains('\n') {
                return Err("the WSL HOME is not an absolute Linux path".to_string());
            }
            let install_root = format!("{remote_home}/.local/share/vibex/server");
            let provisioner = WslProvisioner::new(
                "wsl.exe",
                &distro,
                &remote_home,
                &install_root,
                std::slice::from_ref(&remote_home),
                port,
                &desktop_home,
            )
            .map_err(|error| format!("{}: {}", error.code, error.message))?;
            publish_wsl_provisioning_stage(
                &runner_stage,
                WslProvisioningStage::new(
                    WslProvisioningStep::CheckingEnvironment,
                    locale::text(
                        "Checking the WSL environment…",
                        "正在检查 WSL 环境…",
                        "正在檢查 WSL 環境…",
                    ),
                ),
            );
            let environment = provisioner
                .probe()
                .map_err(|error| format!("{}: {}", error.code, error.message))?;
            let resolved = match development_server_artifact("linux", environment.arch)? {
                Some(resolved) => resolved,
                None => {
                    release_server_artifact(
                        &app_update,
                        "linux",
                        environment.arch,
                        &desktop_home.join("ssh-artifacts"),
                        |stage| match stage {
                            ReleaseArtifactStage::FetchingManifest => {
                                publish_wsl_provisioning_stage(
                                    &runner_stage,
                                    WslProvisioningStage::new(
                                        WslProvisioningStep::FetchingManifest,
                                        locale::text(
                                            "Fetching the signed release manifest…",
                                            "正在获取签名发布清单…",
                                            "正在取得簽章發行清單…",
                                        ),
                                    ),
                                );
                            }
                            ReleaseArtifactStage::Downloading { done, total } => {
                                let detail = if total > 0 {
                                    format!(
                                        "{} {done}/{total}",
                                        locale::text(
                                            "Downloading the runtime…",
                                            "正在下载运行时…",
                                            "正在下載執行階段…",
                                        )
                                    )
                                } else {
                                    locale::text(
                                        "Downloading the runtime…",
                                        "正在下载运行时…",
                                        "正在下載執行階段…",
                                    )
                                    .to_string()
                                };
                                publish_wsl_provisioning_stage(
                                    &runner_stage,
                                    WslProvisioningStage::new(
                                        WslProvisioningStep::DownloadingRuntime,
                                        detail,
                                    ),
                                );
                            }
                        },
                    )
                    .await?
                }
            };
            publish_wsl_provisioning_stage(
                &runner_stage,
                WslProvisioningStage::new(
                    WslProvisioningStep::InstallingRuntime,
                    wsl_provision_stage_detail(WslProvisionStage::InstallingRuntime),
                ),
            );
            let now_ms = unix_timestamp_ms();
            let outcome = provisioner
                .provision_with_progress(&resolved.local, now_ms, |stage| {
                    publish_wsl_provisioning_stage(
                        &runner_stage,
                        WslProvisioningStage::new(
                            WslProvisioningStep::from_stage(stage),
                            wsl_provision_stage_detail(stage),
                        ),
                    );
                })
                .await
                .map_err(|error| format!("{}: {}", error.code, error.message))?;
            let runtime_id = outcome.pairing.runtime_id;
            let profile = WslConnectionProfile {
                id: format!("wsl-{now_ms}"),
                distro: distro.clone(),
                display_name: distro.clone(),
                remote_home: remote_home.clone(),
                install_root: install_root.clone(),
                workspace_roots: vec![remote_home.clone()],
                remote_port: port,
                registered_runtime_id: Some(runtime_id.clone()),
                created_at_ms: now_ms,
                last_connected_at_ms: Some(now_ms),
            };
            let store = WslProfileStore::at_home(&desktop_home);
            let mut profiles = store.load().unwrap_or_default();
            profiles.retain(|existing| {
                existing.registered_runtime_id.as_deref() != Some(runtime_id.as_str())
            });
            profiles.push(profile.clone());
            store
                .save(&profiles)
                .map_err(|error| format!("{}: {}", error.code, error.message))?;
            Ok::<
                (
                    String,
                    String,
                    DesktopRemoteCredential,
                    Arc<WebRemoteBackend>,
                    crate::ssh_connection::wsl::WslKeepalive,
                    WslConnectionProfile,
                ),
                String,
            >((
                runtime_id,
                distro,
                outcome.pairing.credential,
                outcome.backend,
                outcome.keepalive,
                profile,
            ))
        });
        self.wsl_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let result = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.wsl_provisioning_stage = None;
                    this.wsl_provisioning_poll_task = None;
                    let terminal = match &result {
                        Ok(Ok(_)) => ProvisioningStatus::Ready,
                        Ok(Err(error)) => {
                            this.wsl_error = Some(error.clone());
                            ProvisioningStatus::Failed
                        }
                        Err(_) => {
                            let error =
                                "the WSL provisioning task stopped unexpectedly".to_string();
                            this.wsl_error = Some(error);
                            ProvisioningStatus::Failed
                        }
                    };
                    if let Some(snapshot) = this.wsl_provisioning.as_mut() {
                        snapshot.status = terminal;
                        if terminal == ProvisioningStatus::Failed {
                            snapshot.error = this.wsl_error.clone();
                        } else {
                            snapshot.step = WslProvisioningStep::Ready;
                            snapshot.detail = Some(
                                locale::text("Runtime connected", "运行时已连接", "執行階段已連線")
                                    .to_string(),
                            );
                            snapshot.error = None;
                        }
                    }
                    match result {
                        Ok(Ok((runtime_id, distro, credential, backend, keepalive, profile))) => {
                            this.wsl_keepalive = Some(keepalive);
                            this.wsl_keepalive_runtime_id = Some(runtime_id.clone());
                            this.arm_wsl_watchdog(runtime_id.clone(), cx);
                            this.wsl_profiles
                                .retain(|existing| existing.id != profile.id);
                            this.wsl_profiles.push(profile);
                            if let Some(store) = this.runtime_registry_store.as_ref() {
                                this.runtime_registry = store.load_or_migrate();
                            }
                            this.install_remote_client(
                                DesktopRemoteClient {
                                    runtime_id: runtime_id.clone(),
                                    credential,
                                    backend,
                                },
                                cx,
                            );
                            this.mark_runtime_active(&runtime_id, cx);
                            this.wsl_runtime_labels.insert(runtime_id, distro.clone());
                            this.runtime_note = Some(format!(
                                "{} {distro}",
                                locale::text(
                                    "WSL runtime connected",
                                    "WSL 运行时已连接",
                                    "WSL 執行階段已連線"
                                )
                            ));
                            this.settings_view.update(cx, |settings, cx| {
                                settings.reload_connections_profiles();
                                settings.connections_wsl_progress_open = false;
                                settings.connections_wsl_progress_dismissed = None;
                                cx.notify();
                            });
                            this.queue_settings_operation_notice(
                                SettingsOperationNotice::success(format!(
                                    "{} {distro}",
                                    locale::text(
                                        "WSL runtime connected",
                                        "WSL 运行时已连接",
                                        "WSL 執行階段已連線"
                                    )
                                )),
                                cx,
                            );
                        }
                        Ok(Err(error)) => {
                            // A failure in an open dialog is read there; when
                            // the reader already dismissed it, the hint layer
                            // is the only place left to announce it.
                            let dialog_open = this.settings_view.read_with(cx, |settings, _| {
                                settings.connections_wsl_progress_open
                            });
                            if !dialog_open {
                                this.queue_settings_operation_notice(
                                    SettingsOperationNotice::error(error),
                                    cx,
                                );
                            }
                        }
                        Err(_) => {
                            let error =
                                "the WSL provisioning task stopped unexpectedly".to_string();
                            let dialog_open = this.settings_view.read_with(cx, |settings, _| {
                                settings.connections_wsl_progress_open
                            });
                            if !dialog_open {
                                this.queue_settings_operation_notice(
                                    SettingsOperationNotice::error(error),
                                    cx,
                                );
                            }
                        }
                    }
                    this.sync_wsl_provisioning_settings(cx);
                    cx.notify();
                });
            },
        ));
        cx.notify();
    }

    /// Copies the latest deployment stage into the snapshot the page and its
    /// dialog render.
    ///
    /// Returns `false` once the attempt is terminal, which stops the poller.
    pub(in crate::app) fn poll_wsl_provisioning_stage(
        &mut self,
        stage: &Arc<std::sync::Mutex<WslProvisioningStage>>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(snapshot) = self.wsl_provisioning.as_ref() else {
            return false;
        };
        if snapshot.status.is_terminal() {
            return false;
        }
        let Ok(next) = stage.lock().map(|stage| stage.clone()) else {
            return false;
        };
        // `provision_with_progress` re-probes before it installs. That stage is
        // behind the app's own download stage, so a progress bar must never
        // walk backwards for it.
        if next.step.index() < snapshot.step.index() {
            return true;
        }
        let unchanged =
            snapshot.step == next.step && snapshot.detail.as_deref() == Some(next.detail.as_str());
        if unchanged {
            return true;
        }
        if let Some(snapshot) = self.wsl_provisioning.as_mut() {
            snapshot.step = next.step;
            snapshot.detail = Some(next.detail);
        }
        self.sync_wsl_provisioning_settings(cx);
        cx.notify();
        true
    }

    /// Publishes the WSL deployment snapshot and its live status to Settings.
    pub(in crate::app) fn sync_wsl_provisioning_settings(&self, cx: &mut Context<Self>) {
        let snapshot = self.wsl_provisioning.clone();
        self.settings_view.update(cx, |settings, cx| {
            settings.connections_wsl_progress = snapshot;
            cx.notify();
        });
        self.sync_connections_live_status(cx);
    }

    /// Opens the WSL progress dialog for the attempt on screen.
    pub(in crate::app) fn open_wsl_progress_dialog(&mut self, cx: &mut Context<Self>) {
        self.settings_view.update(cx, |settings, cx| {
            settings.connections_wsl_progress_dismissed = None;
            settings.connections_wsl_progress_open = true;
            cx.notify();
        });
    }

    /// Reconnects one saved WSL connection from the Connections page.
    ///
    /// A profile that never paired is provisioned again; a paired one restores
    /// its foreground keepalive and then reconnects the existing credential.
    pub(in crate::app) fn connect_wsl_connection(
        &mut self,
        profile_id: String,
        cx: &mut Context<Self>,
    ) {
        let profile = self
            .wsl_profiles
            .iter()
            .find(|profile| profile.id == profile_id)
            .cloned()
            .or_else(|| {
                self.config.as_ref().and_then(|config| {
                    WslProfileStore::at_home(&config.home_dir)
                        .load()
                        .ok()?
                        .into_iter()
                        .find(|profile| profile.id == profile_id)
                })
            });
        let Some(profile) = profile else {
            return;
        };
        let Some(runtime_id) = profile.registered_runtime_id.clone() else {
            self.provision_wsl_distro(profile.distro, profile.remote_port, cx);
            return;
        };
        let Some(runtime) = self.runtime_registry.remote(&runtime_id).cloned() else {
            self.provision_wsl_distro(profile.distro, profile.remote_port, cx);
            return;
        };
        self.runtime_connect_errors.remove(&runtime_id);
        self.begin_wsl_restore(runtime, profile, RuntimeConnectOrigin::Switch, cx);
    }

    pub(in crate::app) fn set_connections_ssh_operation(
        &self,
        operation: Option<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        self.settings_view.update(cx, |settings, cx| {
            settings.connections_ssh_operation = operation;
            cx.notify();
        });
    }

    pub(in crate::app) fn start_ssh_runtime_upgrade(
        &mut self,
        profile_id: String,
        cx: &mut Context<Self>,
    ) {
        if self.ssh_maintenance.upgrade_running
            || self.ssh_maintenance.uninstall_running
            || self.ssh_provisioning.is_some()
            || self.ssh_provisioning_resolving.is_some()
        {
            return;
        }
        let Some(config) = self.config.clone() else {
            let error = locale::text(
                "The runtime configuration is unavailable.",
                "运行时配置不可用。",
                "執行階段設定無法使用。",
            )
            .to_string();
            self.ssh_maintenance.upgrade_error = Some(error.clone());
            self.runtime_note_error = Some(error.clone());
            self.queue_settings_operation_notice(SettingsOperationNotice::error(error), cx);
            cx.notify();
            return;
        };
        let app_update = match self.app_update_service(&config) {
            Ok(service) => service,
            Err(error) => {
                self.ssh_maintenance.upgrade_error = Some(error.clone());
                self.runtime_note_error = Some(error.clone());
                self.queue_settings_operation_notice(SettingsOperationNotice::error(error), cx);
                cx.notify();
                return;
            }
        };
        self.reload_ssh_profiles();
        let Some(profile) = self
            .ssh_profiles
            .iter()
            .find(|profile| profile.id == profile_id)
            .cloned()
        else {
            let error = locale::text(
                "The SSH profile was not found.",
                "未找到对应的 SSH 连接配置。",
                "找不到對應的 SSH 連線設定。",
            )
            .to_string();
            self.ssh_maintenance.upgrade_error = Some(error.clone());
            self.runtime_note_error = Some(error.clone());
            self.queue_settings_operation_notice(SettingsOperationNotice::error(error), cx);
            cx.notify();
            return;
        };
        let home = config.home_dir.clone();
        self.ssh_maintenance.upgrade_running = true;
        self.ssh_maintenance.upgrade_error = None;
        self.runtime_note = Some(
            locale::text(
                "Upgrading SSH runtime…",
                "正在升级 SSH 运行时…",
                "正在升級 SSH 執行階段…",
            )
            .to_string(),
        );
        self.set_connections_ssh_operation(
            Some((
                profile.id.clone(),
                locale::text("Updating runtime…", "正在更新运行时…", "正在更新執行階段…")
                    .to_string(),
            )),
            cx,
        );
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let destination = profile.ssh_destination();
            let program = profile
                .ssh_client_path
                .clone()
                .unwrap_or_else(|| PathBuf::from("ssh"));
            let command = SshCommand::for_destination(
                program,
                &destination,
                profile.ssh_config_path.as_deref(),
            )
            .map_err(|error| format!("{}: {}", error.code, error.message))?
            .with_managed_control_master();
            let environment = probe(&command, profile.remote_port, MIN_FREE_KB)
                .map_err(|error| format!("{}: {}", error.code(), error.message()))?;
            let artifact_os = normalized_server_os(&environment.os);
            let resolved = match development_server_artifact(artifact_os, environment.arch)? {
                Some(resolved) => resolved,
                None => {
                    release_server_artifact(
                        &app_update,
                        artifact_os,
                        environment.arch,
                        &home.join("ssh-artifacts"),
                        |_| {},
                    )
                    .await?
                }
            };
            let launch = LaunchConfig::new(
                &profile.remote_home,
                &profile.remote_install_root,
                &profile.workspace_roots,
                profile.remote_port,
            )
            .map_err(|error| format!("{}: {}", error.code, error.message))?
            .with_runtime_home(profile.runtime_home_path());
            let launch = if profile.macos_lifecycle == SshMacOsLifecycle::LaunchAgent {
                launch.with_launch_agent(crate::ssh_connection::launchd::label_for_profile(
                    &profile.id,
                ))
            } else {
                launch
            };
            let channel = profile
                .runtime_version
                .as_deref()
                .and_then(crate::ssh_connection::upgrade::channel_for_version_str)
                .unwrap_or(profile.channel);
            let target = resolved.local.version.clone();
            // A development artifact is often the version already installed —
            // the loop is "rebuild the server, upgrade the connection" — so an
            // equal version replaces it instead of being refused as a no-op.
            crate::ssh_connection::upgrade::upgrade_runtime(
                &command,
                &launch,
                &resolved.local,
                channel,
                resolved.development,
                |_, _| {},
            )
            .map_err(|error| format!("{}: {}", error.code, error.message))?;
            Ok::<(String, String), String>((profile.id, target))
        });
        self.ssh_maintenance.upgrade_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let result = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.ssh_maintenance.upgrade_running = false;
                    this.set_connections_ssh_operation(None, cx);
                    match result {
                        Ok(Ok((profile_id, version))) => {
                            this.ssh_maintenance.upgrade_error = None;
                            this.update_profile_runtime_version(&profile_id, &version);
                            this.settings_view.update(cx, |settings, cx| {
                                settings.reload_connections_profiles();
                                cx.notify();
                            });
                            this.sync_connections_live_status(cx);
                            let message = format!(
                                "{} v{version}",
                                locale::text(
                                    "SSH runtime upgraded",
                                    "SSH 运行时已升级",
                                    "SSH 執行階段已升級",
                                )
                            );
                            this.runtime_note = Some(message.clone());
                            this.queue_settings_operation_notice(
                                SettingsOperationNotice::success(message),
                                cx,
                            );
                            this.reconnect_after_ssh_upgrade(&profile_id, cx);
                        }
                        Ok(Err(error)) => {
                            this.ssh_maintenance.upgrade_error = Some(error.clone());
                            this.runtime_note_error = Some(error.clone());
                            this.queue_settings_operation_notice(
                                SettingsOperationNotice::error(error),
                                cx,
                            );
                            this.reconnect_after_ssh_upgrade(&profile_id, cx);
                        }
                        Err(_) => {
                            let error = locale::text(
                                "The SSH upgrade task stopped unexpectedly.",
                                "SSH 升级任务意外中止。",
                                "SSH 升級任務意外中止。",
                            )
                            .to_string();
                            this.ssh_maintenance.upgrade_error = Some(error.clone());
                            this.runtime_note_error = Some(error.clone());
                            this.queue_settings_operation_notice(
                                SettingsOperationNotice::error(error),
                                cx,
                            );
                            this.reconnect_after_ssh_upgrade(&profile_id, cx);
                        }
                    }
                    cx.notify();
                });
            },
        ));
        cx.notify();
    }

    pub(in crate::app) fn update_profile_runtime_version(
        &mut self,
        profile_id: &str,
        version: &str,
    ) {
        let Some(config) = self.config.as_ref() else {
            return;
        };
        let store = SshProfileStore::at_home(&config.home_dir);
        let Ok(mut profiles) = store.load() else {
            return;
        };
        let Some(profile) = profiles.iter_mut().find(|profile| profile.id == profile_id) else {
            return;
        };
        profile.runtime_version = Some(version.to_string());
        if let Some(channel) = crate::ssh_connection::upgrade::channel_for_version_str(version) {
            profile.channel = channel;
        }
        profile.last_connected_at_ms = Some(unix_timestamp_ms());
        if store.save(&profiles).is_ok() {
            self.ssh_profiles = profiles;
        }
    }

    pub(in crate::app) fn reconnect_after_ssh_upgrade(
        &mut self,
        profile_id: &str,
        cx: &mut Context<Self>,
    ) {
        self.reload_ssh_profiles();
        let Some(profile) = self
            .ssh_profiles
            .iter()
            .find(|profile| profile.id == profile_id)
            .cloned()
        else {
            return;
        };
        let Some(runtime_id) = profile.registered_runtime_id.clone() else {
            return;
        };
        if self.runtime_registry.active_runtime_id() != runtime_id {
            return;
        }
        let Some(runtime) = self.runtime_registry.remote(&runtime_id).cloned() else {
            return;
        };
        self.begin_ssh_restore(runtime, profile, RuntimeConnectOrigin::Switch, cx);
    }

    pub(in crate::app) fn uninstall_ssh_runtime(
        &mut self,
        profile_id: String,
        remove_home: bool,
        cx: &mut Context<Self>,
    ) {
        if self.ssh_maintenance.uninstall_running
            || self.ssh_maintenance.upgrade_running
            || self.ssh_provisioning.is_some()
            || self.ssh_provisioning_resolving.is_some()
        {
            return;
        }
        self.reload_ssh_profiles();
        let Some(profile) = self
            .ssh_profiles
            .iter()
            .find(|profile| profile.id == profile_id)
            .cloned()
        else {
            let error = locale::text(
                "The SSH profile was not found.",
                "未找到对应的 SSH 连接配置。",
                "找不到對應的 SSH 連線設定。",
            )
            .to_string();
            self.ssh_maintenance.uninstall_error = Some(error.clone());
            self.runtime_note_error = Some(error.clone());
            self.queue_settings_operation_notice(SettingsOperationNotice::error(error), cx);
            cx.notify();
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
                let message = format!("{}: {}", error.code, error.message);
                self.ssh_maintenance.uninstall_error = Some(message.clone());
                self.runtime_note_error = Some(message.clone());
                self.queue_settings_operation_notice(SettingsOperationNotice::error(message), cx);
                cx.notify();
                return;
            }
        };
        let launch = match LaunchConfig::new(
            &profile.remote_home,
            &profile.remote_install_root,
            &profile.workspace_roots,
            profile.remote_port,
        ) {
            Ok(launch) if profile.macos_lifecycle == SshMacOsLifecycle::LaunchAgent => launch
                .with_launch_agent(crate::ssh_connection::launchd::label_for_profile(
                    &profile.id,
                )),
            Ok(launch) => launch,
            Err(error) => {
                let message = format!("{}: {}", error.code, error.message);
                self.ssh_maintenance.uninstall_error = Some(message.clone());
                self.runtime_note_error = Some(message.clone());
                self.queue_settings_operation_notice(SettingsOperationNotice::error(message), cx);
                cx.notify();
                return;
            }
        };
        // An adopted directory lives outside the install root, so even a
        // remove-everything uninstall cannot reach the reader's own data.
        let launch = launch.with_runtime_home(profile.runtime_home_path());
        let runtime_id = profile.registered_runtime_id.clone();
        let profile_for_teardown = profile.clone();
        let profile_id = profile.id;
        self.ssh_maintenance.uninstall_running = true;
        self.ssh_maintenance.uninstall_error = None;
        self.runtime_note = Some(
            locale::text(
                "Uninstalling SSH runtime…",
                "正在卸载 SSH 运行时…",
                "正在解除安裝 SSH 執行階段…",
            )
            .to_string(),
        );
        self.set_connections_ssh_operation(
            Some((
                profile_id.clone(),
                locale::text(
                    "Uninstalling runtime…",
                    "正在卸载运行时…",
                    "正在解除安裝執行階段…",
                )
                .to_string(),
            )),
            cx,
        );
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            tokio::task::spawn_blocking(move || {
                crate::ssh_connection::uninstall::uninstall_runtime(&command, &launch, remove_home)
                    .map_err(|error| format!("{}: {}", error.code, error.message))
            })
            .await
            .map_err(|error| format!("ssh_uninstall_task_failed: {error}"))?
        });
        self.ssh_maintenance.uninstall_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let result = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.ssh_maintenance.uninstall_running = false;
                    this.set_connections_ssh_operation(None, cx);
                    match result {
                        Ok(Ok(outcome)) => {
                            let message = if outcome.home_preserved {
                                locale::text(
                                    "SSH runtime uninstalled (runtime data preserved)",
                                    "SSH 运行时已卸载（运行时数据已保留）",
                                    "SSH 執行階段已解除安裝（執行階段資料已保留）",
                                )
                            } else {
                                locale::text(
                                    "SSH runtime and data uninstalled",
                                    "SSH 运行时与数据已卸载",
                                    "SSH 執行階段與資料已解除安裝",
                                )
                            }
                            .to_string();
                            this.runtime_note = Some(message.clone());
                            this.ssh_data_dir_reconnects.remove(&profile_id);
                            this.clear_ssh_profile_binding(&profile_id);
                            if this.ssh_tunnel_spec.as_ref().is_some_and(|spec| {
                                ssh_tunnel_spec_matches_profile(spec, &profile_for_teardown)
                            }) {
                                this.ssh_tunnel = None;
                                this.ssh_tunnel_spec = None;
                                this.ssh_tunnel_generation =
                                    this.ssh_tunnel_generation.wrapping_add(1);
                                this.ssh_tunnel_task = None;
                            }
                            if let Some(runtime_id) = runtime_id.as_deref() {
                                let was_active = this.runtime_registry.active_runtime_id()
                                    == runtime_id
                                    || this
                                        .remote_client
                                        .as_ref()
                                        .is_some_and(|client| client.runtime_id == runtime_id);
                                if let Some(pooled_client) =
                                    this.runtime_pool.remove_runtime(runtime_id)
                                {
                                    gpui_tokio::Tokio::handle(cx).spawn(async move {
                                        let _ = pooled_client.backend.disconnect().await;
                                    });
                                }
                                this.runtime_compatibility.remove(runtime_id);
                                if this.runtime_registry.remove(runtime_id) {
                                    this.persist_runtime_registry(cx);
                                }
                                if was_active {
                                    this.activate_local_runtime(cx);
                                }
                            }
                            this.settings_view.update(cx, |settings, cx| {
                                settings.reload_connections_profiles();
                                cx.notify();
                            });
                            this.sync_connections_live_status(cx);
                            this.queue_settings_operation_notice(
                                SettingsOperationNotice::success(message),
                                cx,
                            );
                        }
                        Ok(Err(error)) => {
                            this.ssh_maintenance.uninstall_error = Some(error.clone());
                            this.runtime_note_error = Some(error.clone());
                            this.queue_settings_operation_notice(
                                SettingsOperationNotice::error(error),
                                cx,
                            );
                        }
                        Err(_) => {
                            let error = locale::text(
                                "The SSH uninstall task stopped unexpectedly.",
                                "SSH 卸载任务意外中止。",
                                "SSH 解除安裝任務意外中止。",
                            )
                            .to_string();
                            this.ssh_maintenance.uninstall_error = Some(error.clone());
                            this.runtime_note_error = Some(error.clone());
                            this.queue_settings_operation_notice(
                                SettingsOperationNotice::error(error),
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

    pub(in crate::app) fn clear_ssh_profile_binding(&mut self, profile_id: &str) {
        let Some(config) = self.config.as_ref() else {
            return;
        };
        let store = SshProfileStore::at_home(&config.home_dir);
        let Ok(mut profiles) = store.load() else {
            return;
        };
        let Some(profile) = profiles.iter_mut().find(|profile| profile.id == profile_id) else {
            return;
        };
        profile.registered_runtime_id = None;
        profile.runtime_version = None;
        if store.save(&profiles).is_ok() {
            self.ssh_profiles = profiles;
        }
    }

    pub(in crate::app) fn cancel_ssh_provisioning(&mut self, cx: &mut Context<Self>) {
        // The preparing window has no service to cancel yet. Aborting the start
        // task is what stops it: the download future is owned by that task, and
        // dropping it leaves the `.part` file behind for the next attempt to
        // remove.
        if self.ssh_provisioning.is_none() {
            if self.ssh_provisioning_resolving.is_none() {
                return;
            }
            self.ssh_provisioning_start_task = None;
            self.ssh_provisioning_starting = false;
            self.discard_ssh_provisioning_preparing(cx);
            self.runtime_note = None;
            self.ssh_provisioning_error = Some(
                locale::text(
                    "SSH provisioning was cancelled.",
                    "已取消 SSH 配置。",
                    "已取消 SSH 設定。",
                )
                .to_string(),
            );
            self.sync_ssh_provisioning_settings(cx);
            self.pump_ssh_provisioning_queue(cx);
            cx.notify();
            return;
        }
        let Some(service) = self.ssh_provisioning.as_ref() else {
            return;
        };
        service.cancel();
        self.ssh_provisioning_upload_progress = None;
        self.runtime_note = None;
        self.ssh_provisioning_error = Some(
            locale::text(
                "Cancelling SSH provisioning…",
                "正在取消 SSH 配置…",
                "正在取消 SSH 設定…",
            )
            .to_string(),
        );
        self.sync_ssh_provisioning_settings(cx);
        cx.notify();
    }

    pub(in crate::app) fn bump_boot_generation(&mut self) -> u64 {
        self.boot_generation = self.boot_generation.wrapping_add(1);
        self.boot_generation
    }

    pub(in crate::app) fn clear_pending_runtime_switch_for(&mut self, runtime_id: &str) -> bool {
        if self.runtime_switch_pending.as_deref() != Some(runtime_id) {
            return false;
        }
        self.bump_boot_generation();
        self.boot_task = None;
        self.runtime_switch_pending = None;
        self.ssh_restore_fallback = None;
        self.pending_scoped_session_focus = None;
        self.pending_scoped_session_record_history = false;
        self.pending_scoped_session_locate = false;
        self.pending_scoped_new_session_runtime = None;
        self.pending_scoped_new_session_project = None;
        self.pending_scoped_new_session_folder = None;
        self.pending_scoped_new_session_group = None;
        self.pending_scoped_new_project_menu = false;
        if self
            .bot_shell
            .pending_scoped_target
            .as_ref()
            .is_some_and(|(rt, _)| rt == runtime_id)
        {
            self.bot_shell.pending_scoped_target = None;
        }
        if !self
            .runtime_pool
            .state(runtime_id)
            .is_some_and(RuntimeConnectionState::is_online)
        {
            self.runtime_pool.release_loopback_port(runtime_id);
        }
        self.runtime_note = None;
        if self.runtime.is_some() && matches!(self.runtime_status, RuntimeStatus::Starting) {
            self.runtime_status = RuntimeStatus::Ready;
        }
        true
    }

    pub(in crate::app) fn drop_legacy_transport_for_runtime(&mut self, runtime_id: &str) {
        if let Some(profile) = self.ssh_profile_for_runtime(runtime_id)
            && self
                .ssh_tunnel_spec
                .as_ref()
                .is_some_and(|spec| ssh_tunnel_spec_matches_profile(spec, &profile))
        {
            self.ssh_tunnel = None;
            self.ssh_tunnel_spec = None;
            self.ssh_tunnel_generation = self.ssh_tunnel_generation.wrapping_add(1);
            self.ssh_tunnel_task = None;
        }
        if self.wsl_keepalive_runtime_id.as_deref() == Some(runtime_id) {
            self.wsl_keepalive = None;
            self.wsl_keepalive_runtime_id = None;
            self.wsl_watch_generation = self.wsl_watch_generation.wrapping_add(1);
            self.wsl_watch_task = None;
        }
    }

    /// Cancels an in-flight runtime switch or pooled background connect/reconnect
    /// attempt without disturbing the already-active authority.
    pub(in crate::app) fn cancel_remote_runtime_switch(
        &mut self,
        runtime_id: &str,
        cx: &mut Context<Self>,
    ) {
        let had_pending_switch = self.clear_pending_runtime_switch_for(runtime_id);
        let pooled_in_flight =
            self.runtime_pool
                .state(runtime_id)
                .is_some_and(RuntimeConnectionState::is_connecting_or_reconnecting)
                || self.runtime_pool.slot(runtime_id).is_some_and(|slot| {
                    slot.connect_task.is_some() || slot.reconnect_task.is_some()
                });
        if !had_pending_switch && !pooled_in_flight {
            return;
        }
        if pooled_in_flight {
            self.disconnect_pooled_runtime(runtime_id.to_string(), cx);
            return;
        }
        if self.runtime_registry.active_runtime_id() != runtime_id {
            self.drop_legacy_transport_for_runtime(runtime_id);
        }
        self.sync_connections_live_status(cx);
        cx.notify();
    }

    /// Queues a saved profile for provisioning and starts it when the slot is
    /// free. The add flow calls this after saving a probed profile.
    ///
    /// Provisioning is one run at a time — one service, one snapshot, one
    /// tunnel — but adding several hosts in a row is ordinary. Each request
    /// therefore joins a queue instead of replacing the run in flight: the old
    /// code overwrote `ssh_provisioning_start_task`, and dropping that task
    /// aborted the previous host's download mid-stream. The `.part` file stayed
    /// on disk, no error was raised, and the row sat at "Offline / Not
    /// installed" for good.
    pub(in crate::app) fn start_ssh_profile_provisioning(
        &mut self,
        profile_id: String,
        cx: &mut Context<Self>,
    ) {
        if let Some(state) = self.ssh_data_dir_reconnects.get_mut(&profile_id) {
            state.last_error = None;
            state.pending_home_conflict = None;
        }
        if !self.ssh_provisioning_pending.contains(&profile_id) {
            self.ssh_provisioning_pending.push_back(profile_id);
        }
        self.pump_ssh_provisioning_queue(cx);
    }

    /// Starts the next queued profile when nothing else owns the slot.
    ///
    /// `ssh_provisioning_resolving` counts as owning the slot: a start task is
    /// already spending the download and the tunnel port on one profile, so a
    /// second one must queue behind it rather than run beside it.
    pub(in crate::app) fn pump_ssh_provisioning_queue(&mut self, cx: &mut Context<Self>) {
        if self.ssh_provisioning_starting
            || self.ssh_provisioning.is_some()
            || self.ssh_provisioning_resolving.is_some()
        {
            return;
        }
        let Some(profile_id) = self.ssh_provisioning_pending.pop_front() else {
            return;
        };
        self.ssh_provisioning_starting = true;
        self.resolve_ssh_profile_provisioning(profile_id, cx);
    }

    /// Releases the slot after a failed start and hands it to the next profile.
    ///
    /// A start that never reaches the worker has to leave the queue moving:
    /// otherwise one unreachable host would park every host added after it.
    pub(in crate::app) fn fail_ssh_provisioning_start(
        &mut self,
        error: String,
        cx: &mut Context<Self>,
    ) {
        let failed_profile_id = self.ssh_provisioning_resolving.clone().or_else(|| {
            self.ssh_provisioning_snapshot
                .as_ref()
                .map(|snap| snap.profile_id.clone())
        });
        if let Some(profile_id) = failed_profile_id.as_deref()
            && let Some(state) = self.ssh_data_dir_reconnects.get_mut(profile_id)
        {
            state.last_error = Some(error.clone());
        }
        self.ssh_provisioning_starting = false;
        self.discard_ssh_provisioning_preparing(cx);
        self.runtime_note = None;
        self.ssh_provisioning_error = Some(error.clone());
        self.queue_settings_operation_notice(SettingsOperationNotice::error(error), cx);
        self.sync_ssh_provisioning_settings(cx);
        self.pump_ssh_provisioning_queue(cx);
        cx.notify();
    }

    /// Resolves one profile's artifact and hands it to the provisioning worker.
    ///
    /// This half of a deployment runs before the coordinator exists: the SSH
    /// probe, the signed manifest, and the artifact download. It used to show
    /// nothing, so an add looked inert for minutes. It now publishes a
    /// [`PreparingStage`] the moment it starts and replaces it at each stage,
    /// which the poller in [`Self::begin_ssh_provisioning_preparing`] renders
    /// as the same dialog the worker's snapshots feed later.
    pub(in crate::app) fn resolve_ssh_profile_provisioning(
        &mut self,
        profile_id: String,
        cx: &mut Context<Self>,
    ) {
        let Some(config) = self.config.clone() else {
            self.fail_ssh_provisioning_start(
                "the runtime configuration is unavailable".to_string(),
                cx,
            );
            return;
        };
        let app_update = match self.app_update_service(&config) {
            Ok(service) => service,
            Err(error) => {
                self.fail_ssh_provisioning_start(error, cx);
                return;
            }
        };
        self.reload_ssh_profiles();
        let Some(profile) = self
            .ssh_profiles
            .iter()
            .find(|profile| profile.id == profile_id)
            .cloned()
        else {
            self.fail_ssh_provisioning_start("the SSH profile was not found".to_string(), cx);
            return;
        };
        let conflict_policy = self
            .ssh_conflict_policy_overrides
            .remove(&profile_id)
            .unwrap_or(profile.home_conflict_policy);
        let home = config.home_dir.clone();
        // The dialog reads this before the first real snapshot exists, so the
        // click that started the run has something on screen immediately.
        let stage = Arc::new(std::sync::Mutex::new(PreparingStage::default()));
        self.begin_ssh_provisioning_preparing(profile_id.clone(), stage.clone(), cx);
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let destination = profile.ssh_destination();
            let program = profile
                .ssh_client_path
                .clone()
                .unwrap_or_else(|| PathBuf::from("ssh"));
            let command = SshCommand::for_destination(
                program,
                &destination,
                profile.ssh_config_path.as_deref(),
            )
            .map_err(|error| format!("{}: {}", error.code, error.message))?
            .with_managed_control_master();
            publish_preparing_stage(
                &stage,
                PreparingStage::new(
                    ProvisioningStep::ResolvingHost,
                    locale::text(
                        "Checking the host over SSH…",
                        "正在通过 SSH 检查主机…",
                        "正在透過 SSH 檢查主機…",
                    ),
                ),
            );
            let environment = probe(&command, profile.remote_port, MIN_FREE_KB)
                .map_err(|error| format!("{}: {}", error.code(), error.message()))?;
            let artifact_os = normalized_server_os(&environment.os);
            let resolved = match development_server_artifact(artifact_os, environment.arch)? {
                Some(resolved) => resolved,
                None => {
                    release_server_artifact(
                        &app_update,
                        artifact_os,
                        environment.arch,
                        &home.join("ssh-artifacts"),
                        |progress| match progress {
                            ReleaseArtifactStage::FetchingManifest => {
                                publish_preparing_stage(
                                    &stage,
                                    PreparingStage::new(
                                        ProvisioningStep::CheckingEnvironment,
                                        locale::text(
                                            "Fetching the signed release manifest…",
                                            "正在获取签名发布清单…",
                                            "正在取得簽章發行清單…",
                                        ),
                                    ),
                                );
                            }
                            ReleaseArtifactStage::Downloading { done, total } => {
                                let detail = if total > 0 {
                                    format!(
                                        "{} {}",
                                        locale::text(
                                            "Downloading the runtime for this host…",
                                            "正在下载适用于该主机的运行时…",
                                            "正在下載適用於該主機的執行階段…",
                                        ),
                                        format_transfer_progress(done, total),
                                    )
                                } else {
                                    locale::text(
                                        "Downloading the runtime for this host…",
                                        "正在下载适用于该主机的运行时…",
                                        "正在下載適用於該主機的執行階段…",
                                    )
                                    .to_string()
                                };
                                publish_preparing_stage(
                                    &stage,
                                    PreparingStage::new(ProvisioningStep::UploadingRuntime, detail),
                                );
                            }
                        },
                    )
                    .await?
                }
            };
            let launch = LaunchConfig::new(
                &profile.remote_home,
                &profile.remote_install_root,
                &profile.workspace_roots,
                profile.remote_port,
            )
            .map_err(|error| format!("{}: {}", error.code, error.message))?
            .with_runtime_home(profile.runtime_home_path());
            let launch = if profile.macos_lifecycle == SshMacOsLifecycle::LaunchAgent {
                launch.with_launch_agent(crate::ssh_connection::launchd::label_for_profile(
                    &profile.id,
                ))
            } else {
                launch
            };
            let upload_progress = UploadProgressTracker::new();
            let effects = SshProvisioningEffects::new(
                command,
                destination,
                profile.ssh_config_path.clone(),
                launch,
                resolved.local,
                home,
                profile.local_tunnel_port,
                unix_timestamp_ms(),
            )
            .map_err(|error| format!("{}: {}", error.code, error.message))?
            .with_upload_progress(upload_progress.clone())
            .with_conflict_policy(conflict_policy);
            Ok::<(SshProvisioningEffects, String, UploadProgressTracker), String>((
                effects,
                profile.id,
                upload_progress,
            ))
        });
        self.ssh_provisioning_start_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let result = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    match result {
                        Ok(Ok((effects, profile_id, upload_progress))) => {
                            this.end_ssh_provisioning_preparing();
                            this.ssh_provisioning_upload_progress = Some(upload_progress);
                            this.start_ssh_provisioning(effects, profile_id, cx);
                        }
                        Ok(Err(error)) => {
                            this.fail_ssh_provisioning_start(error, cx);
                        }
                        Err(_) => {
                            this.fail_ssh_provisioning_start(
                                locale::text(
                                    "The SSH provisioning download task stopped unexpectedly.",
                                    "SSH 运行时下载任务意外中止。",
                                    "SSH 執行階段下載任務意外中止。",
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

    /// Makes the preparing window visible: one snapshot the dialog can render,
    /// plus a poller that keeps its detail line current.
    ///
    /// The snapshot carries [`PREPARING_ATTEMPT_ID`], which the coordinator
    /// never issues, so the service's first real snapshot replaces it rather
    /// than opening a second dialog for what the reader sees as one run.
    pub(in crate::app) fn begin_ssh_provisioning_preparing(
        &mut self,
        profile_id: String,
        stage: Arc<std::sync::Mutex<PreparingStage>>,
        cx: &mut Context<Self>,
    ) {
        self.ssh_provisioning_resolving = Some(profile_id.clone());
        self.ssh_provisioning_preparing = Some(stage.clone());
        self.ssh_provisioning_error = None;
        self.ssh_provisioning_snapshot = Some(ProvisioningSnapshot::preparing(
            profile_id,
            PREPARING_ATTEMPT_ID,
            stage
                .lock()
                .map(|stage| stage.detail.clone())
                .unwrap_or_default(),
            unix_timestamp_ms(),
        ));
        self.sync_ssh_provisioning_settings(cx);
        self.ssh_provisioning_preparing_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(120))
                        .await;
                    let Some(next) = entity
                        .update(cx, |this, cx| {
                            this.poll_ssh_provisioning_preparing(&stage, cx)
                        })
                        .ok()
                        .flatten()
                    else {
                        break;
                    };
                    if !next {
                        break;
                    }
                }
            },
        ));
    }

    /// Copies the task's latest stage into the snapshot the dialog renders.
    ///
    /// Returns `None` once this run is no longer preparing (the service took
    /// over, the run failed, or it was cancelled), which stops the poller.
    pub(in crate::app) fn poll_ssh_provisioning_preparing(
        &mut self,
        stage: &Arc<std::sync::Mutex<PreparingStage>>,
        cx: &mut Context<Self>,
    ) -> Option<bool> {
        self.ssh_provisioning_resolving.as_ref()?;
        let current = self.ssh_provisioning_preparing.as_ref()?;
        if !Arc::ptr_eq(current, stage) {
            return None;
        }
        let next = stage.lock().ok()?.clone();
        let snapshot = self.ssh_provisioning_snapshot.as_mut()?;
        if snapshot.attempt_id != PREPARING_ATTEMPT_ID {
            return None;
        }
        let changed =
            snapshot.step != next.step || snapshot.detail.as_deref() != Some(next.detail.as_str());
        if !changed {
            return Some(true);
        }
        snapshot.step = next.step;
        snapshot.detail = Some(next.detail);
        snapshot.updated_at_ms = unix_timestamp_ms();
        self.sync_ssh_provisioning_settings(cx);
        cx.notify();
        Some(true)
    }

    /// Hands the preparing window over to the service without blanking the UI.
    ///
    /// The placeholder stays until the worker's first snapshot replaces it, so
    /// the dialog never shows "no provisioning is running" in the gap between
    /// the download finishing and the coordinator reporting its first step.
    pub(in crate::app) fn end_ssh_provisioning_preparing(&mut self) {
        self.ssh_provisioning_resolving = None;
        self.ssh_provisioning_preparing = None;
        self.ssh_provisioning_preparing_task = None;
    }

    /// Ends the preparing window and removes its placeholder from the UI.
    ///
    /// The success path keeps the placeholder until the service's first
    /// snapshot replaces it, so the dialog never shows "no provisioning is
    /// running" between the download finishing and the worker reporting. A
    /// failed or cancelled start has no successor, so its placeholder is
    /// removed here and the row falls back to its stored state.
    pub(in crate::app) fn discard_ssh_provisioning_preparing(&mut self, cx: &mut Context<Self>) {
        self.end_ssh_provisioning_preparing();
        if self
            .ssh_provisioning_snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.attempt_id == PREPARING_ATTEMPT_ID)
        {
            self.ssh_provisioning_snapshot = None;
            self.sync_ssh_provisioning_settings(cx);
        }
    }

    /// Starts a background SSH provisioning run. The Connections UI calls this
    /// once it has a resolved profile and a verified local artifact.
    pub(in crate::app) fn start_ssh_provisioning(
        &mut self,
        effects: SshProvisioningEffects,
        profile_id: String,
        cx: &mut Context<Self>,
    ) {
        if self.ssh_provisioning.is_some() {
            // The slot is taken; the caller's profile waits its turn and the
            // resolving flag is released so the pump can run again later.
            self.ssh_provisioning_starting = false;
            if !self.ssh_provisioning_pending.contains(&profile_id) {
                self.ssh_provisioning_pending.push_back(profile_id);
            }
            return;
        }
        let service = {
            // The run borrows the workbench's process-lifetime runtime, so the
            // backend it hands back stays connected. A runtime of the worker's
            // own would be dropped with the worker, and the first catalogue RPC
            // on the installed client would fail with "A Tokio 1.x context was
            // found, but it is being shutdown."
            let runtime = gpui_tokio::Tokio::handle(cx);
            match ProvisioningService::start(
                &runtime,
                effects,
                profile_id,
                unix_timestamp_ms(),
                false,
            ) {
                Ok(service) => service,
                Err(error) => {
                    self.fail_ssh_provisioning_start(error.message, cx);
                    return;
                }
            }
        };
        self.ssh_provisioning = Some(service);
        self.ssh_provisioning_starting = false;
        self.ssh_provisioning_error = None;
        // Keep the preparing placeholder on screen until the worker's first
        // snapshot arrives. Blanking it here would make the dialog render its
        // "no provisioning is running" body for the frames between the two,
        // which reads as the run having vanished the moment it really began.
        if self
            .ssh_provisioning_snapshot
            .as_ref()
            .is_none_or(|snapshot| snapshot.attempt_id != PREPARING_ATTEMPT_ID)
        {
            self.ssh_provisioning_snapshot = None;
        }
        self.sync_ssh_provisioning_settings(cx);
        self.ssh_provisioning_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                loop {
                    let event = entity.update(cx, |this, _| {
                        this.ssh_provisioning
                            .as_ref()
                            .map(ProvisioningService::try_recv)
                    });
                    match event {
                        Ok(None)
                        | Ok(Some(Err(std::sync::mpsc::TryRecvError::Disconnected)))
                        | Err(_) => break,
                        Ok(Some(Err(std::sync::mpsc::TryRecvError::Empty))) => {
                            let _ = entity.update(cx, |this, cx| {
                                this.poll_ssh_upload_progress(cx);
                            });
                            cx.background_executor()
                                .timer(Duration::from_millis(80))
                                .await;
                        }
                        Ok(Some(Ok(ProvisioningServiceEvent::Update(snapshot)))) => {
                            let _ = entity.update(cx, |this, cx| {
                                this.ssh_provisioning_snapshot = Some(snapshot);
                                this.poll_ssh_upload_progress(cx);
                                this.sync_ssh_provisioning_settings(cx);
                                cx.notify();
                            });
                        }
                        Ok(Some(Ok(ProvisioningServiceEvent::Finished { outcome, effects }))) => {
                            let _ = entity.update(cx, |this, cx| {
                                this.finish_ssh_provisioning(outcome, effects, cx);
                            });
                            break;
                        }
                    }
                }
            },
        ));
        cx.notify();
    }

    pub(in crate::app) fn poll_ssh_upload_progress(&mut self, cx: &mut Context<Self>) {
        let Some(tracker) = self.ssh_provisioning_upload_progress.as_ref() else {
            return;
        };
        let (sent, total) = tracker.snapshot();
        if total == 0 {
            return;
        }
        let Some(snapshot) = self.ssh_provisioning_snapshot.as_mut() else {
            return;
        };
        if snapshot.status.is_terminal()
            || !matches!(
                snapshot.step,
                ProvisioningStep::UploadingRuntime | ProvisioningStep::InstallingRuntime
            )
        {
            return;
        }
        let detail = if sent >= total {
            locale::text(
                "Upload complete — verifying and extracting runtime on the remote host…",
                "上传完成，正在远端校验并解压运行时…",
                "上傳完成，正在遠端驗證並解壓執行階段…",
            )
            .to_string()
        } else {
            format!(
                "{} {}",
                locale::text(
                    "Uploading runtime to the remote host…",
                    "正在上传运行时到远端主机…",
                    "正在上傳執行階段到遠端主機…",
                ),
                format_transfer_progress(sent, total),
            )
        };
        if snapshot.detail.as_deref() == Some(detail.as_str()) {
            return;
        }
        snapshot.detail = Some(detail);
        snapshot.updated_at_ms = unix_timestamp_ms();
        self.sync_ssh_provisioning_settings(cx);
        cx.notify();
    }

    pub(in crate::app) fn app_update_service(
        &self,
        config: &DesktopRuntimeConfig,
    ) -> Result<vibex_app_update::AppUpdateService, String> {
        if let Some(runtime) = self.runtime.as_ref() {
            return Ok(runtime.app_update());
        }
        let channel = match config.mode {
            DesktopRuntimeMode::Stable | DesktopRuntimeMode::ReleaseStable => {
                effective_update_channel_for_preference(
                    ReleaseChannel::Stable,
                    self.ui_state.desktop_behavior.update_channel,
                    env!("CARGO_PKG_VERSION"),
                )
            }
            other => update_channel_for_mode(other),
        };
        let app_update_config = vibex_app_update::AppUpdateConfig::for_current_build(
            env!("CARGO_PKG_VERSION"),
            channel,
            &config.home_dir,
        )
        .map_err(|error| format!("{}: {}", error.code, error.message))?;
        vibex_app_update::AppUpdateService::new(app_update_config)
            .map_err(|error| format!("{}: {}", error.code, error.message))
    }

    pub(in crate::app) fn reload_ssh_profiles(&mut self) {
        if let Some(config) = self.config.as_ref() {
            self.ssh_profiles = SshProfileStore::at_home(&config.home_dir)
                .load()
                .unwrap_or_default();
        }
    }

    pub(in crate::app) fn cleanup_replaced_ssh_profiles(
        &mut self,
        replaced: Vec<SshConnectionProfile>,
        cx: &mut Context<Self>,
    ) {
        self.reload_ssh_profiles();
        for profile in replaced {
            self.remove_ssh_connection_runtime(profile, cx);
        }
    }

    pub(in crate::app) fn bind_ssh_profile_runtime(
        &mut self,
        profile_id: &str,
        runtime_id: &str,
        version: Option<String>,
    ) {
        let Some(config) = self.config.as_ref() else {
            return;
        };
        let store = SshProfileStore::at_home(&config.home_dir);
        let Ok(mut profiles) = store.load() else {
            return;
        };
        let Some(profile) = profiles.iter_mut().find(|profile| profile.id == profile_id) else {
            return;
        };
        profile.registered_runtime_id = Some(runtime_id.to_string());
        profile.last_connected_at_ms = Some(unix_timestamp_ms());
        if let Some(version) = version {
            if let Some(channel) = crate::ssh_connection::upgrade::channel_for_version_str(&version)
            {
                profile.channel = channel;
            }
            profile.runtime_version = Some(version);
        }
        if store.save(&profiles).is_ok() {
            self.ssh_profiles = profiles;
        }
    }

    /// Copies the operator's SSH connection name onto its runtime row.
    ///
    /// A registered runtime is labelled by the name the remote machine
    /// published, which is often the same "dev" on every host. The SSH
    /// connection is the thing the operator actually named, so its name is
    /// what the row should read. An explicit runtime rename always wins:
    /// `display_name` is only filled while it is still empty.
    pub(in crate::app) fn sync_ssh_profile_display_name(
        &mut self,
        runtime_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(name) = self
            .ssh_profiles
            .iter()
            .find(|profile| profile.registered_runtime_id.as_deref() == Some(runtime_id))
            .map(|profile| profile.display_name.trim().to_string())
            .filter(|name| !name.is_empty())
        else {
            return;
        };
        let changed = match self.runtime_registry.remote_mut(runtime_id) {
            Some(runtime) if runtime.display_name.is_none() => {
                runtime.display_name = Some(name);
                true
            }
            _ => false,
        };
        if changed {
            self.persist_runtime_registry(cx);
        }
    }

    /// Mirrors each saved connection's live reachability into Settings.
    ///
    /// The Connections page renders inside the workbench's own update, so it
    /// cannot read the runtime registry or the live remote client itself.
    /// Recomputing reads the cached profile list and happens only when
    /// the registry, the client or a pending switch changes.
    pub(in crate::app) fn sync_connections_live_status(&self, cx: &mut Context<Self>) {
        let profiles = &self.ssh_profiles;
        let bound_runtime_ids = profiles
            .iter()
            .filter_map(|profile| profile.registered_runtime_id.clone())
            .chain(
                self.wsl_profiles
                    .iter()
                    .filter_map(|profile| profile.registered_runtime_id.clone()),
            )
            .collect::<std::collections::BTreeSet<_>>();
        let client_row_status =
            |client: &DesktopRemoteClient| match client.backend.connection_state().state {
                RemoteConnectionState::Online | RemoteConnectionState::Degraded => {
                    ConnectionRowStatus::Connected
                }
                RemoteConnectionState::Reconnecting => ConnectionRowStatus::Connecting,
                RemoteConnectionState::Offline
                | RemoteConnectionState::Revoked
                | RemoteConnectionState::Incompatible => ConnectionRowStatus::NeedsAttention,
                RemoteConnectionState::Idle
                | RemoteConnectionState::Resolving
                | RemoteConnectionState::Probing
                | RemoteConnectionState::Connecting
                | RemoteConnectionState::Authenticating
                | RemoteConnectionState::Syncing => ConnectionRowStatus::Connecting,
            };
        let status_for_runtime = |runtime_id: &str| -> ConnectionRowStatus {
            if self.runtime_switch_pending.as_deref() == Some(runtime_id) {
                return ConnectionRowStatus::Connecting;
            }
            if let Some(pool_state) = self.runtime_pool.state(runtime_id) {
                return match pool_state {
                    RuntimeConnectionState::Online { .. } => self
                        .runtime_pool
                        .online_client(runtime_id)
                        .map(|client| client_row_status(&client))
                        .unwrap_or(ConnectionRowStatus::Connected),
                    RuntimeConnectionState::Connecting { .. }
                    | RuntimeConnectionState::Reconnecting { .. } => {
                        ConnectionRowStatus::Connecting
                    }
                    RuntimeConnectionState::NeedsAttention { .. } => {
                        ConnectionRowStatus::NeedsAttention
                    }
                    RuntimeConnectionState::Offline { .. } | RuntimeConnectionState::Paused => {
                        ConnectionRowStatus::Offline
                    }
                };
            }
            if self.runtime_registry.active_runtime_id() != runtime_id {
                return ConnectionRowStatus::Offline;
            }
            match self
                .remote_client
                .as_ref()
                .filter(|client| client.runtime_id == runtime_id)
            {
                Some(client) => client_row_status(client),
                None => ConnectionRowStatus::Offline,
            }
        };
        let mut live = BTreeMap::new();
        for profile in profiles {
            let status = profile
                .registered_runtime_id
                .as_deref()
                .map(&status_for_runtime)
                .unwrap_or(ConnectionRowStatus::Offline);
            live.insert(profile.id.clone(), status);
        }
        for profile in &self.wsl_profiles {
            let status = profile
                .registered_runtime_id
                .as_deref()
                .map(&status_for_runtime)
                .unwrap_or(ConnectionRowStatus::Offline);
            live.insert(profile.id.clone(), status);
        }
        // Directly paired runtimes have no profile store of their own, so the
        // registry loop is what gives their Settings row a live status.
        for runtime in &self.runtime_registry.runtimes {
            if bound_runtime_ids.contains(runtime.id.as_str()) {
                continue;
            }
            live.insert(runtime.id.clone(), status_for_runtime(&runtime.id));
        }
        let picker_snapshot = self.build_instance_scope_picker_snapshot();
        // `sync_connections_live_status` can run during runtime switches
        // initiated while `FoundationSettings` is leased on the stack, so
        // defer the settings view update until the outer lease releases.
        let settings_view = self.settings_view.clone();
        cx.defer(move |cx| {
            settings_view.update(cx, |settings, cx| {
                settings.connections_live_status = live;
                settings.instance_scope_picker = picker_snapshot;
                cx.notify();
            });
        });
    }

    pub(in crate::app) fn sync_ssh_provisioning_settings(&self, cx: &mut Context<Self>) {
        let snapshot = self.ssh_provisioning_snapshot.clone();
        let error = self.ssh_provisioning_error.clone();
        let settings_view = self.settings_view.clone();
        let follow = self.settings_view.update(cx, |settings, cx| {
            settings.connections_snapshot = snapshot;
            settings.connections_error = error;
            let follow = settings.connections_snapshot.as_ref().map(|snapshot| {
                (
                    snapshot.profile_id.clone(),
                    snapshot.attempt_id,
                    snapshot.status.is_terminal(),
                )
            });
            cx.notify();
            follow
        });
        // The live mirror and the provisioning snapshot are separate facts; a
        // terminal Ready snapshot falls through to the mirror, so keep it fresh.
        self.sync_connections_live_status(cx);
        let Some((profile_id, attempt_id, terminal)) = follow else {
            return;
        };
        settings_view.update(cx, |settings, cx| {
            settings.connections_progress_target = Some((profile_id.clone(), attempt_id));
            if attempt_id != PREPARING_ATTEMPT_ID
                && settings.connections_progress_dismissed.as_ref()
                    == Some(&(profile_id.clone(), PREPARING_ATTEMPT_ID))
            {
                settings.connections_progress_dismissed = Some((profile_id.clone(), attempt_id));
            }
            if terminal {
                settings.connections_progress_target = None;
                settings.connections_progress_open = false;
                if settings.connections_progress_dismissed.as_ref()
                    == Some(&(profile_id.clone(), attempt_id))
                {
                    settings.connections_progress_dismissed = None;
                }
                cx.notify();
                return;
            }
            if settings.connections_progress_dismissed == Some((profile_id.clone(), attempt_id)) {
                cx.notify();
                return;
            }
            if !settings.connections_progress_open {
                settings.connections_progress_open = true;
            }
            cx.notify();
        });
    }

    pub(in crate::app) fn finish_ssh_provisioning(
        &mut self,
        outcome: Result<ProvisioningRunOutcome, crate::ssh_connection::ProvisioningControlError>,
        effects: SshProvisioningEffects,
        cx: &mut Context<Self>,
    ) {
        self.ssh_provisioning = None;
        self.ssh_provisioning_starting = false;
        self.ssh_provisioning_upload_progress = None;
        self.finish_ssh_provisioning_outcome(outcome, effects, cx);
        // This run no longer owns the slot, so the next queued host starts
        // here rather than waiting for another add to nudge it.
        self.pump_ssh_provisioning_queue(cx);
    }

    pub(in crate::app) fn finish_ssh_provisioning_outcome(
        &mut self,
        outcome: Result<ProvisioningRunOutcome, crate::ssh_connection::ProvisioningControlError>,
        mut effects: SshProvisioningEffects,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(ProvisioningRunOutcome::Ready(snapshot)) => {
                let Some(backend) = effects.backend() else {
                    self.ssh_provisioning_error =
                        Some("the provisioned runtime has no connected backend".to_string());
                    self.sync_ssh_provisioning_settings(cx);
                    cx.notify();
                    return;
                };
                let Some(credential) = effects.credential().cloned() else {
                    self.ssh_provisioning_error =
                        Some("the provisioned runtime has no credential".to_string());
                    self.sync_ssh_provisioning_settings(cx);
                    cx.notify();
                    return;
                };
                let Some(runtime_id) = effects.runtime_id().map(str::to_string) else {
                    self.ssh_provisioning_error =
                        Some("the provisioned runtime has no id".to_string());
                    self.sync_ssh_provisioning_settings(cx);
                    cx.notify();
                    return;
                };
                let version = effects
                    .runtime_status()
                    .map(|status| status.version.clone());
                let profile_id = snapshot.profile_id.clone();
                let tunnel_spec = if effects.attached_to_existing_owner() {
                    Some(effects.tunnel_spec().clone())
                } else {
                    self.ssh_tunnel_spec_for_profile(&profile_id)
                        .or_else(|| Some(effects.tunnel_spec().clone()))
                };
                let tunnel = effects.take_tunnel_process();
                match (tunnel, tunnel_spec) {
                    (Some(tunnel), Some(spec)) => {
                        if self.ssh_tunnel.is_some() {
                            self.adopt_pooled_ssh_tunnel(runtime_id.clone(), tunnel, spec, cx);
                        } else {
                            self.runtime_pool
                                .reserve_external_port(&runtime_id, spec.local_port);
                            self.adopt_ssh_tunnel(tunnel, spec, cx);
                        }
                    }
                    (tunnel, _) => self.ssh_tunnel = tunnel,
                }
                let reconnect_state = self.ssh_data_dir_reconnects.remove(&profile_id);
                self.ssh_provisioning_snapshot = Some(snapshot);
                self.bind_ssh_profile_runtime(&profile_id, &runtime_id, version);
                self.install_remote_client(
                    DesktopRemoteClient {
                        runtime_id: runtime_id.clone(),
                        credential,
                        backend,
                    },
                    cx,
                );
                self.mark_runtime_active(&runtime_id, cx);
                self.sync_ssh_profile_display_name(&runtime_id, cx);
                if let Some(state) = reconnect_state {
                    if let Some(auto_connect) = state.previous_auto_connect
                        && let Some(runtime) = self.runtime_registry.remote_mut(&runtime_id)
                        && runtime.auto_connect != auto_connect
                    {
                        runtime.auto_connect = auto_connect;
                        self.persist_runtime_registry(cx);
                    }
                    let mut sidebar_state_changed = false;
                    if let Some(prev_id) = state.previous_runtime_id.as_deref()
                        && let Some(pos) = self
                            .ui_state
                            .sidebar
                            .runtime_order
                            .iter()
                            .position(|entry| entry == prev_id)
                    {
                        self.ui_state.sidebar.runtime_order[pos] = runtime_id.clone();
                        sidebar_state_changed = true;
                    }
                    if state.restore_single_scope
                        && matches!(
                            self.ui_state.sidebar.runtime_scope,
                            SidebarRuntimeScope::Single { .. }
                        )
                    {
                        self.ui_state.sidebar.runtime_scope =
                            SidebarRuntimeScope::single(&runtime_id);
                        sidebar_state_changed = true;
                    }
                    if sidebar_state_changed {
                        self.queue_ui_state();
                    }
                    if state.restore_selected_tab && self.is_sidebar_instance_tabs_view_active() {
                        self.sidebar_multi_instance_selected_tab_id = Some(runtime_id.clone());
                    }
                    if self.runtime_manager_target.as_deref()
                        == Some(pending_ssh_runtime_id(&profile_id).as_str())
                    {
                        self.runtime_manager_target = Some(runtime_id.clone());
                    }
                    self.queue_settings_operation_notice(
                        SettingsOperationNotice::success(
                            locale::text(
                                "Reconnected with the new data directory",
                                "已按新数据目录重新连接",
                                "已依新資料目錄重新連線",
                            )
                            .to_string(),
                        ),
                        cx,
                    );
                }
                self.settings_view.update(cx, |settings, cx| {
                    settings.reload_connections_profiles();
                    cx.notify();
                });
                self.sync_ssh_provisioning_settings(cx);
                cx.notify();
            }
            Ok(ProvisioningRunOutcome::Failed(snapshot)) => {
                let home_locked = snapshot
                    .failure
                    .as_ref()
                    .is_some_and(|failure| failure.code == "ssh_runtime_home_locked");
                let home_conflict = effects.home_conflict().cloned();
                let home_conflict_upgrade_required = effects.home_conflict_upgrade_required();
                self.ssh_provisioning_snapshot = Some(snapshot.clone());
                let error = snapshot
                    .failure
                    .as_ref()
                    .map(|failure| format!("{}: {}", failure.code, failure.message));
                self.ssh_provisioning_error = error.clone();
                self.runtime_note = None;
                if let Some(state) = self.ssh_data_dir_reconnects.get_mut(&snapshot.profile_id) {
                    if home_locked {
                        state.last_error = None;
                        state.pending_home_conflict =
                            Some((home_conflict.clone(), home_conflict_upgrade_required));
                    } else {
                        state.pending_home_conflict = None;
                        state.last_error = error.clone();
                    }
                }
                self.sync_ssh_provisioning_settings(cx);
                if home_locked
                    && self.open_ssh_home_conflict_dialog(
                        SshHomeConflictTarget::Provisioning {
                            profile_id: snapshot.profile_id.clone(),
                        },
                        home_conflict,
                        home_conflict_upgrade_required,
                        cx,
                    )
                {
                    cx.notify();
                    return;
                }
                // The progress dialog closes itself on a terminal attempt, so a
                // failure that only lived there would vanish with it and leave
                // the row at "Offline / Not installed" with no explanation. It
                // is announced on the hint layer, which outlives the dialog.
                if let Some(error) = error {
                    self.queue_settings_operation_notice(SettingsOperationNotice::error(error), cx);
                }
                cx.notify();
            }
            Ok(ProvisioningRunOutcome::Cancelled(snapshot))
            | Ok(ProvisioningRunOutcome::AlreadyExists(snapshot)) => {
                self.runtime_note = None;
                self.ssh_provisioning_snapshot = Some(snapshot);
                self.sync_ssh_provisioning_settings(cx);
                cx.notify();
            }
            Err(error) => {
                let error = error.to_string();
                self.runtime_note = None;
                if let Some(profile_id) = self
                    .ssh_provisioning_snapshot
                    .as_ref()
                    .map(|snap| snap.profile_id.clone())
                    && let Some(state) = self.ssh_data_dir_reconnects.get_mut(&profile_id)
                {
                    state.last_error = Some(error.clone());
                }
                self.ssh_provisioning_error = Some(error.clone());
                self.queue_settings_operation_notice(SettingsOperationNotice::error(error), cx);
                self.sync_ssh_provisioning_settings(cx);
                cx.notify();
            }
        }
    }

    /// Lazily prepares a dedicated local browser service for self-contained
    /// sandboxed HTML / MCP App UI surfaces while driving a remote runtime.
    /// No Chromium process is launched until a UI surface tab is actually
    /// created, and its profile directory is isolated from any parked local
    /// `DesktopRuntime`.
    pub(in crate::app) fn ensure_remote_ui_browser_transport(
        &mut self,
        tokio_runtime: tokio::runtime::Handle,
    ) -> Option<std::sync::Arc<dyn crate::browser_transport::BrowserTransport>> {
        let service = if let Some(service) = self.remote_ui_browser_service.clone() {
            service
        } else {
            let home_dir = self.config.as_ref()?.home_dir.join("remote-ui-browser");
            let service = {
                let _guard = tokio_runtime.enter();
                vibex_browser::BrowserService::new(vibex_browser::BrowserServiceConfig::new(
                    home_dir,
                ))
            };
            let bg_service = service.clone();
            tokio_runtime.spawn(async move {
                bg_service.start_background_tasks().await;
            });
            self.remote_ui_browser_service = Some(service.clone());
            service
        };
        Some(
            crate::code_workbench::local_browser_surface_transport(service, tokio_runtime)
                .transport(),
        )
    }

    /// Attaches the workbench to a remote runtime, parks the embedded one, and
    /// records the switch. The embedded runtime keeps running, so its
    /// terminals and Agent turns survive the round trip and switching back
    /// needs no boot.
    pub(in crate::app) fn install_remote_client(
        &mut self,
        client: DesktopRemoteClient,
        cx: &mut Context<Self>,
    ) {
        // Supersede any in-flight local boot or attach task so it cannot finish
        // later and overwrite this remote authority's UI state or panic on an
        // already-selected `CodeWorkbench` workspace.
        self.bump_boot_generation();
        self.boot_task = None;
        let outgoing_id = self.runtime_registry.active_runtime_id().to_string();
        if outgoing_id != client.runtime_id {
            self.capture_outgoing_focal_bot_mirror();
        }
        if outgoing_id != client.runtime_id
            && self.sessions_loaded
            && (!self.workspaces.is_empty() || !self.sessions.is_empty())
        {
            let outgoing_snapshot = self.snapshot_focal_sidebar_mirror();
            self.sidebar_mirrors.upsert(outgoing_snapshot);
        }
        self.park_local_runtime(cx);
        self.ensure_local_background_sidebar_pump(cx);
        self.timeline_inline_attachment_detail_failed.clear();
        let runtime_id = client.runtime_id.clone();
        self.runtime_connect_errors.remove(&runtime_id);
        // The registry on disk is the authority for which runtimes exist: the
        // pairing step wrote this one from the provisioning worker, on another
        // thread, while this entity held a copy read at boot. Without a reload
        // the runtime is missing from the panel — no row, so nothing to switch
        // to — and `mark_runtime_active` then names an id the registry does not
        // contain, which `validate` rejects and the whole save fails.
        if let Some(store) = self.runtime_registry_store.clone() {
            self.runtime_registry = store.load_or_migrate();
        }
        // A pairing that never reached the store still has to produce a row:
        // the credential is in hand, and the alternative is a runtime the
        // workbench is driving but the panel cannot list.
        if self.runtime_registry.remote(&runtime_id).is_none() {
            self.runtime_registry
                .upsert(client.credential.clone(), unix_timestamp_ms());
            self.persist_runtime_registry(cx);
        }
        // The handshake repeats what the claim learned, so a runtime that was
        // upgraded or re-hosted since it was paired corrects itself here.
        if let Some(info) = client.backend.transport().server_info() {
            let kind = info.server_kind;
            let display_name = info.server_display_name.clone();
            if let Some(runtime) = self.runtime_registry.remote_mut(&runtime_id) {
                let kind_changed = runtime.observe_server_kind(kind);
                let name_changed = runtime.observe_server_display_name(&display_name);
                if kind_changed || name_changed {
                    self.persist_runtime_registry(cx);
                }
            }
        }
        // The runtime row carries the SSH connection's name, not the remote
        // machine's own, so a switch back to "dev-home" does not relabel it
        // "dev" just because the runtime publishes the same name as the local one.
        self.sync_ssh_profile_display_name(&runtime_id, cx);
        let backend = client.backend.clone();
        let sidebar_authority = remote_authority_key(&client.credential);
        let pool_kind = self.remote_runtime_kind_for(&runtime_id);
        let pool_route = self.runtime_route_badge_for(&runtime_id, &client);
        let displaced = self.runtime_pool.install_online_client(
            &runtime_id,
            pool_kind,
            pool_route,
            client.clone(),
            unix_timestamp_ms(),
        );
        self.disconnect_retired_pooled_client(displaced, cx);
        self.ensure_pooled_sidebar_pump(runtime_id.clone(), client.clone(), cx);
        self.disconnect_remote_client(cx);
        self.plugin_slots.clear_all_for_authority_switch(cx);
        // The Relay pays for every frame against the room's byte budget, so
        // background passes run further apart while it carries the link. The
        // route is read when each pass is scheduled, not here: a pairing with
        // Direct and Relay candidates fails over between them while driven.
        let transport = client.backend.transport().clone();
        self.remote_reads.route = Some(RemoteRoute::new(move || transport.is_relay_route()));
        self.remote_client = Some(client);
        self.refresh_runtime_compatibility(&runtime_id);
        self.activate_sidebar_authority(&sidebar_authority, cx);
        let facade = backend.facade();
        self.shared_workflow = Some(AgentFileGitController::from_facade(&facade));
        self.shared_terminal = Some(TerminalWorkflowController::new(
            facade.terminal().clone(),
            TerminalWorkflowCapabilities::from_backend(&facade.capabilities()),
        ));
        self.shared_management = Some(ManagementWorkflowController::new(
            facade.management().clone(),
            facade.device().clone(),
            ManagementWorkflowCapabilities::from_backend(&facade.capabilities()),
        ));
        self.sync_usage_view_backends(cx);
        self.forge_hub_view
            .update(cx, |hub, cx| hub.set_backend(Arc::new(facade.clone()), cx));
        self.workflow_flowchart_view
            .update(cx, |wf, cx| wf.set_backend(Some(facade.clone()), cx));
        let tokio_runtime = gpui_tokio::Tokio::handle(cx);
        self.computer_tokio = Some(tokio_runtime.clone());
        let remote_terminal_transport = crate::code_workbench::remote_terminal_surface_transport(
            facade.terminal().clone(),
            tokio_runtime.clone(),
        );
        let remote_browser_live = facade
            .capabilities()
            .browser
            .supports(vibex_backend::BackendOperation::BrowserFrameSubscribe);
        let remote_browser_transport = crate::code_workbench::remote_browser_surface_transport(
            facade.browser().clone(),
            tokio_runtime.clone(),
            remote_browser_live,
        );
        // Sandboxed HTML / MCP App UI surfaces are fetched via Remote v2 and
        // served locally on loopback, so they can render locally even when the
        // remote browser panel itself is degraded.
        let remote_ui_browser_transport = self.ensure_remote_ui_browser_transport(tokio_runtime);
        self.new_session_workspace
            .clear(RequestId::new().to_string(), PathBuf::new());
        if !self.restore_authority_new_session_state(&sidebar_authority, &runtime_id) {
            self.new_session_workspace_needs_inferred_target = true;
        }
        self.code_workbench.update(cx, |workbench, cx| {
            workbench.set_authority_key(Some(sidebar_authority.clone()));
            workbench.set_local_authority(false, cx);
            workbench.set_backend(facade.clone(), cx);
            workbench.set_terminal_transport(Some(remote_terminal_transport), cx);
            workbench.set_browser_transport(
                Some(crate::code_workbench::BrowserSurfaceTransport::transport(
                    &remote_browser_transport,
                )),
                cx,
            );
            workbench.set_ui_surface_browser_transport(remote_ui_browser_transport, cx);
        });
        self.management_view.update(cx, |management, cx| {
            management.set_authority_storage_key(Some(sidebar_authority.clone()));
            management.set_backend(facade.clone(), cx);
        });
        // Local microphone speech-to-text stays available while driving a
        // remote authority, even on direct-boot-to-remote sessions.
        let _ = self.ensure_local_speech_service(cx);
        self.backend = Some(facade.clone());
        let restored_workbench = self.restore_authority_workbench_state(&sidebar_authority, cx);
        if !restored_workbench && let Some(mirror) = self.sidebar_mirrors.get(&runtime_id) {
            let (_, _, mirrored_contexts) = mirror.to_projection_inputs();
            self.workspace_contexts = mirrored_contexts
                .into_iter()
                .filter(|(_, context)| context.git_available)
                .collect();
        }
        self.sync_agent_tool_state(cx);
        self.attach_remote_event_stream(backend, cx);
        self.load_agent_overview(cx);
        self.sync_bots_from_backend(cx);
        if restored_workbench {
            // Re-bind the restored session's workspace immediately so parked
            // code tabs, expanded file trees, and editor buffers paint on frame
            // 0 without waiting for the background overview pass.
            if let Some(session_id) = self.selected_session_id.clone() {
                self.select_session(session_id, cx);
            } else if self.new_session_open {
                self.sync_code_workbench_for_new_session(cx);
            }
        }
        // Defer non-critical background governance & plugin housekeeping so it
        // never competes with the immediate session hydration on the link.
        let deferred_generation = self.authority_generation;
        let deferred_facade = facade.clone();
        self.remote_deferred_housekeeping_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                cx.background_executor()
                    .timer(Duration::from_millis(350))
                    .await;
                let _ = entity.update(cx, |this, cx| {
                    if this.authority_generation != deferred_generation {
                        return;
                    }
                    this.refresh_remote_agent_updates(cx);
                    this.refresh_remote_network_proxy(cx);
                    this.sync_remote_plugin_themes(cx);
                    this.remote_relay_server_allows_live_preview = None;
                    if deferred_facade
                        .capabilities()
                        .phone
                        .supports(vibex_backend::BackendOperation::PhoneRead)
                    {
                        let remote_phone = deferred_facade.phone().clone();
                        let authority_generation = this.authority_generation;
                        let runner = gpui_tokio::Tokio::spawn(cx, async move {
                            remote_phone.relay_server_allows_phone_live_preview().await
                        });
                        cx.spawn(async move |entity, cx| {
                            if let Ok(Ok(allowed)) = runner.await {
                                let _ = entity.update(cx, |this, cx| {
                                    if this.authority_generation != authority_generation {
                                        return;
                                    }
                                    this.remote_relay_server_allows_live_preview = Some(allowed);
                                    this.settings_view.update(cx, |_, cx| cx.notify());
                                    cx.notify();
                                });
                            }
                        })
                        .detach();
                    }
                    this.start_remote_multimodal_control_bridges(deferred_facade.clone(), cx);
                    if deferred_facade
                        .capabilities()
                        .computer
                        .supports(vibex_backend::BackendOperation::ComputerRead)
                    {
                        this.detect_computer_driver(cx);
                    }
                    if deferred_facade
                        .capabilities()
                        .agent
                        .supports(vibex_backend::BackendOperation::AgentToolPreferences)
                    {
                        let remote_agent = deferred_facade.agent().clone();
                        let authority_generation = this.authority_generation;
                        let runner = gpui_tokio::Tokio::spawn(cx, async move {
                            remote_agent.agent_tool_preferences().await
                        });
                        cx.spawn(async move |entity, cx| {
                            if let Ok(Ok(preferences)) = runner.await {
                                let _ = entity.update(cx, |this, cx| {
                                    if this.authority_generation != authority_generation {
                                        return;
                                    }
                                    this.ui_state.agent_tools = preferences;
                                    this.sync_agent_tool_state(cx);
                                    cx.notify();
                                });
                            }
                        })
                        .detach();
                    }
                    this.sync_timeline_display_settings_to_runtime(cx);
                    this.refresh_plugin_slots(cx);
                });
            },
        ));
        self.runtime_status = RuntimeStatus::Ready;
        self.runtime_note = Some(
            locale::text(
                "Driving a remote runtime",
                "正在驱动远程运行时",
                "正在驅動遠端執行階段",
            )
            .to_string(),
        );
        self.mark_runtime_active(&runtime_id, cx);
        self.reset_settings_for_authority_switch(cx);
        self.finish_startup_loading(cx);
        cx.notify();
    }

    pub(in crate::app) fn refresh_runtime_compatibility(&mut self, runtime_id: &str) {
        let Some(profile) = self.ssh_profile_for_runtime(runtime_id) else {
            return;
        };
        let Some(info) = self
            .remote_client
            .as_ref()
            .and_then(|client| client.backend.transport().server_info())
        else {
            return;
        };
        let report = crate::ssh_connection::compat::evaluate(
            env!("CARGO_PKG_VERSION"),
            &info.desktop_version,
            &info.protocol_range,
            &info.capabilities,
            &[],
            profile.channel,
        );
        self.runtime_compatibility
            .insert(runtime_id.to_string(), report);
    }

    /// Reconnects to the registry's active remote runtime at boot. A failed
    /// connect falls back to the embedded runtime instead of leaving the shell
    /// without an authority.
    pub(in crate::app) fn begin_active_remote_start(
        &mut self,
        runtime: RegisteredRuntime,
        cx: &mut Context<Self>,
    ) {
        if let Some(profile) = self.wsl_profile_for_runtime(&runtime.id) {
            self.begin_wsl_restore(runtime, profile, RuntimeConnectOrigin::Boot, cx);
        } else if let Some(profile) = self.ssh_profile_for_runtime(&runtime.id) {
            self.begin_ssh_restore(runtime, profile, RuntimeConnectOrigin::Boot, cx);
        } else {
            self.begin_remote_connect(runtime, RuntimeConnectOrigin::Boot, cx);
        }
    }

    pub(in crate::app) fn wsl_profile_for_runtime(
        &self,
        runtime_id: &str,
    ) -> Option<crate::ssh_connection::wsl_profile::WslConnectionProfile> {
        self.wsl_profiles
            .iter()
            .find(|profile| profile.registered_runtime_id.as_deref() == Some(runtime_id))
            .cloned()
    }

    /// Watches the held `wsl.exe` child. A `wsl --shutdown` (or server crash)
    /// exits it; restart the distro and reconnect once.
    pub(in crate::app) fn arm_wsl_watchdog(&mut self, runtime_id: String, cx: &mut Context<Self>) {
        eprintln!("vibex-wsl: watchdog armed for {runtime_id}");
        self.wsl_watch_generation = self.wsl_watch_generation.wrapping_add(1);
        let generation = self.wsl_watch_generation;
        self.wsl_watch_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(500))
                        .await;
                    let action = entity.update(cx, |this, cx| {
                        if this.wsl_watch_generation != generation {
                            return None;
                        }
                        let exited = this
                            .wsl_keepalive
                            .as_mut()
                            .is_some_and(|keepalive| keepalive.try_wait().ok().flatten().is_some());
                        if !exited {
                            return None;
                        }
                        eprintln!("vibex-wsl: keepalive exited");
                        this.wsl_keepalive = None;
                        this.wsl_keepalive_runtime_id = None;
                        let runtime = this
                            .runtime_registry
                            .runtimes
                            .iter()
                            .find(|runtime| runtime.id == runtime_id)
                            .cloned()?;
                        let Some(profile) = this.wsl_profile_for_runtime(&runtime_id) else {
                            eprintln!("vibex-wsl: profile missing for {runtime_id}");
                            return None;
                        };
                        eprintln!("vibex-wsl: restarting {runtime_id}");
                        this.runtime_note = Some(
                            locale::text(
                                "WSL runtime exited; restarting…",
                                "WSL 运行时已退出，正在重启…",
                                "WSL 執行階段已退出，正在重新啟動…",
                            )
                            .to_string(),
                        );
                        this.begin_wsl_restore(runtime, profile, RuntimeConnectOrigin::Switch, cx);
                        Some(())
                    });
                    if matches!(action, Ok(Some(()))) {
                        break;
                    }
                }
            },
        ));
    }

    /// Restores a WSL runtime through the foreground keepalive before the
    /// existing pinned credential is used to connect.
    pub(in crate::app) fn begin_wsl_restore(
        &mut self,
        runtime: RegisteredRuntime,
        profile: crate::ssh_connection::wsl_profile::WslConnectionProfile,
        origin: RuntimeConnectOrigin,
        cx: &mut Context<Self>,
    ) {
        if self.runtime_switch_pending.is_some() {
            return;
        }
        let provisioner = match WslProvisioner::new(
            "wsl.exe",
            &profile.distro,
            &profile.remote_home,
            &profile.install_root,
            &profile.workspace_roots,
            profile.remote_port,
            self.config
                .as_ref()
                .map(|config| config.home_dir.clone())
                .unwrap_or_default(),
        ) {
            Ok(provisioner) => provisioner,
            Err(error) => {
                self.finish_runtime_connect_failure(
                    BackendError::offline("wsl_boot_config_invalid", error.message),
                    origin,
                    cx,
                );
                return;
            }
        };
        self.runtime_switch_pending = Some(runtime.id.clone());
        self.runtime_status = RuntimeStatus::Starting;
        self.runtime_note = Some(
            locale::text(
                "Restoring WSL runtime…",
                "正在恢复 WSL 运行时…",
                "正在恢復 WSL 執行階段…",
            )
            .to_string(),
        );
        let port = profile.remote_port;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let mut last_error = String::new();
            for attempt in 0..3 {
                let mut attempt_error: Option<String> = None;
                match provisioner.start_foreground() {
                    Ok((keepalive, _)) => {
                        let deadline = std::time::Instant::now() + Duration::from_secs(15);
                        while !crate::ssh_connection::wsl::localhost_forwarded(port) {
                            if std::time::Instant::now() >= deadline {
                                attempt_error =
                                    Some("WSL2 localhost forwarding is unavailable".to_string());
                                break;
                            }
                            tokio::time::sleep(Duration::from_millis(300)).await;
                        }
                        if attempt_error.is_none() {
                            return Ok(keepalive);
                        }
                    }
                    Err(error) => {
                        attempt_error = Some(format!("{}: {}", error.code, error.message));
                    }
                }
                if let Some(err) = attempt_error {
                    eprintln!("vibex-wsl: restore attempt {} failed: {err}", attempt + 1);
                    last_error = err;
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
            Err(last_error)
        });
        let boot_generation = self.bump_boot_generation();
        self.boot_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    if this.boot_generation != boot_generation {
                        return;
                    }
                    match outcome {
                        Ok(Ok(keepalive)) => {
                            this.wsl_keepalive = Some(keepalive);
                            this.wsl_keepalive_runtime_id = Some(runtime.id.clone());
                            this.arm_wsl_watchdog(runtime.id.clone(), cx);
                            this.runtime_switch_pending = None;
                            this.begin_remote_connect(runtime, origin, cx);
                        }
                        Ok(Err(error)) => {
                            eprintln!("vibex-wsl: restore failed: {error}");
                            this.finish_runtime_connect_failure(
                                BackendError::offline("wsl_boot_failed", error),
                                origin,
                                cx,
                            );
                            this.runtime_switch_pending = None;
                        }
                        Err(_) => {
                            this.finish_runtime_connect_failure(
                                BackendError::offline(
                                    "wsl_boot_task_failed",
                                    "the WSL boot task stopped unexpectedly",
                                ),
                                origin,
                                cx,
                            );
                            this.runtime_switch_pending = None;
                        }
                    }
                    cx.notify();
                });
            },
        ));
        cx.notify();
    }

    #[allow(dead_code)]
    pub(in crate::app) fn ssh_runtime_compatibility(
        &self,
        profile_id: &str,
    ) -> Option<crate::ssh_connection::compat::CompatibilityReport> {
        let profile = self
            .ssh_profiles
            .iter()
            .find(|profile| profile.id == profile_id)?;
        let runtime_id = profile.registered_runtime_id.as_deref()?;
        if let Some(report) = self.runtime_compatibility.get(runtime_id) {
            return Some(report.clone());
        }
        if self.runtime_registry.active_runtime_id() != runtime_id {
            return None;
        }
        let info = self
            .remote_client
            .as_ref()?
            .backend
            .transport()
            .server_info()?;
        Some(crate::ssh_connection::compat::evaluate(
            env!("CARGO_PKG_VERSION"),
            &info.desktop_version,
            &info.protocol_range,
            &info.capabilities,
            &[],
            profile.channel,
        ))
    }

    pub(in crate::app) fn ssh_profile_for_runtime(
        &self,
        runtime_id: &str,
    ) -> Option<SshConnectionProfile> {
        self.ssh_profiles
            .iter()
            .find(|profile| profile.registered_runtime_id.as_deref() == Some(runtime_id))
            .cloned()
    }

    /// Whether the SSH tunnel this shell already holds still forwards the
    /// profile's ports to the profile's host.
    ///
    /// A parked authority keeps its tunnel running, so switching back needs no
    /// new `ssh -L`. Spawning a second forward on the same loopback port fails
    /// to bind, and adopting it then drops — and kills — the healthy tunnel,
    /// which is how a switch back ended up with no forward at all.
    pub(in crate::app) fn ssh_tunnel_reaches_profile(
        &mut self,
        profile: &SshConnectionProfile,
    ) -> bool {
        if self
            .ssh_tunnel
            .as_mut()
            .is_none_or(|tunnel| tunnel.try_wait().ok().flatten().is_some())
        {
            return false;
        }
        self.ssh_tunnel_spec.as_ref().is_some_and(|spec| {
            spec.local_port == profile.local_tunnel_port
                && spec.remote_port == profile.remote_port
                && spec.destination == profile.ssh_destination()
        })
    }

    pub(in crate::app) fn ssh_tunnel_spec_for_profile(
        &self,
        profile_id: &str,
    ) -> Option<TunnelSpec> {
        let profile = self
            .ssh_profiles
            .iter()
            .find(|profile| profile.id == profile_id)?;
        let program = profile
            .ssh_client_path
            .clone()
            .unwrap_or_else(|| PathBuf::from("ssh"));
        let destination = profile.ssh_destination();
        let command =
            SshCommand::for_destination(program, &destination, profile.ssh_config_path.as_deref())
                .ok()?;
        TunnelSpec::new(
            command.program,
            destination,
            profile.ssh_config_path.clone(),
            profile.local_tunnel_port,
            profile.remote_port,
        )
        .ok()
    }

    /// Adopts a tunnel and watches it for exit. A dead tunnel is rebuilt once
    /// with the same loopback port; if that fails, the error is surfaced for a
    /// manual runtime switch.
    pub(in crate::app) fn adopt_ssh_tunnel(
        &mut self,
        tunnel: TunnelProcess,
        spec: TunnelSpec,
        cx: &mut Context<Self>,
    ) {
        self.ssh_tunnel = Some(tunnel);
        self.ssh_tunnel_spec = Some(spec);
        self.ssh_tunnel_generation = self.ssh_tunnel_generation.wrapping_add(1);
        let generation = self.ssh_tunnel_generation;
        let task = cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                const STABILITY_WINDOW: Duration = Duration::from_secs(30);
                const MAX_RAPID_RESTARTS: u32 = 5;
                let mut backoff = crate::ssh_connection::TunnelBackoff::new(
                    Duration::from_secs(1),
                    Duration::from_secs(30),
                )
                .ok();
                let mut started_at = std::time::Instant::now();
                let mut rapid_exits: u32 = 0;
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(500))
                        .await;
                    let check = entity.update(cx, |this, _| {
                        if this.ssh_tunnel_generation != generation {
                            return None;
                        }
                        match this.ssh_tunnel.as_mut() {
                            Some(tunnel) => {
                                if tunnel.try_wait().ok().flatten().is_some() {
                                    let stderr = tunnel.stderr_tail();
                                    let spec = this.ssh_tunnel_spec.clone();
                                    this.ssh_tunnel = None;
                                    Some(Some((spec, stderr)))
                                } else {
                                    Some(None)
                                }
                            }
                            None => Some(Some((this.ssh_tunnel_spec.clone(), String::new()))),
                        }
                    });
                    let Some((maybe_spec, stderr_tail)) = (match check {
                        Ok(Some(None)) => {
                            if started_at.elapsed() >= STABILITY_WINDOW {
                                rapid_exits = 0;
                                if let Some(backoff) = backoff.as_mut() {
                                    backoff.reset();
                                }
                            }
                            continue;
                        }
                        Ok(Some(Some(exit))) => Some(exit),
                        _ => None,
                    }) else {
                        break;
                    };
                    let Some(spec) = maybe_spec else {
                        break;
                    };
                    rapid_exits = rapid_exits.saturating_add(1);
                    if rapid_exits > MAX_RAPID_RESTARTS {
                        let _ = entity.update(cx, |this, cx| {
                            if this.ssh_tunnel_generation != generation {
                                return;
                            }
                            let message = if stderr_tail.is_empty() {
                                locale::text(
                                    "SSH tunnel exited repeatedly; reconnect manually.",
                                    "SSH 隧道反复断开，请手动重新连接。",
                                    "SSH 通道反覆中斷，請手動重新連線。",
                                )
                                .to_string()
                            } else {
                                format!(
                                    "{}: {stderr_tail}",
                                    locale::text(
                                        "SSH tunnel exited repeatedly",
                                        "SSH 隧道反复断开",
                                        "SSH 通道反覆中斷",
                                    )
                                )
                            };
                            let active = this.runtime_registry.active_runtime_id().to_string();
                            if active != LOCAL_RUNTIME_ID {
                                this.runtime_connect_errors.insert(active, message.clone());
                            }
                            this.runtime_note_error = Some(message);
                            this.sync_connections_live_status(cx);
                            cx.notify();
                        });
                        break;
                    }
                    let delay = backoff
                        .as_mut()
                        .map(|backoff| backoff.next_delay())
                        .unwrap_or_else(|| Duration::from_secs(1));
                    cx.background_executor().timer(delay).await;
                    let still_active = entity
                        .update(cx, |this, _| this.ssh_tunnel_generation == generation)
                        .unwrap_or(false);
                    if !still_active {
                        break;
                    }
                    let spawn_spec = spec.clone();
                    let spawn_result = cx
                        .background_executor()
                        .spawn(async move {
                            let mut tunnel = match TunnelProcess::spawn(&spawn_spec) {
                                Ok(tunnel) => tunnel,
                                Err(error) => return Err(error),
                            };
                            let deadline = std::time::Instant::now() + Duration::from_secs(10);
                            while !crate::ssh_connection::wsl::localhost_forwarded(
                                spawn_spec.local_port,
                            ) {
                                if std::time::Instant::now() >= deadline
                                    || tunnel.try_wait().ok().flatten().is_some()
                                {
                                    break;
                                }
                                std::thread::sleep(Duration::from_millis(100));
                            }
                            Ok(tunnel)
                        })
                        .await;
                    let restarted = entity.update(cx, |this, cx| {
                        if this.ssh_tunnel_generation != generation {
                            return None;
                        }
                        match spawn_result {
                            Ok(tunnel) => {
                                this.ssh_tunnel = Some(tunnel);
                                this.runtime_note = Some(
                                    locale::text(
                                        "SSH tunnel restarted",
                                        "SSH 隧道已重启",
                                        "SSH 通道已重新啟動",
                                    )
                                    .to_string(),
                                );
                                cx.notify();
                                Some(true)
                            }
                            Err(error) => {
                                let message = format!("{}: {}", error.code, error.message);
                                let active = this.runtime_registry.active_runtime_id().to_string();
                                if active != LOCAL_RUNTIME_ID {
                                    this.runtime_connect_errors.insert(active, message.clone());
                                }
                                this.runtime_note_error = Some(message);
                                this.sync_connections_live_status(cx);
                                cx.notify();
                                Some(false)
                            }
                        }
                    });
                    match restarted {
                        Ok(Some(true)) => {
                            started_at = std::time::Instant::now();
                            continue;
                        }
                        _ => break,
                    }
                }
            },
        );
        self.ssh_tunnel_task = Some(task);
    }

    /// Reconnects a saved SSH connection for real.
    ///
    /// A paired profile restores the tunnel it was parked with and re-runs the
    /// client handshake, so the workbench drives that runtime again. A profile
    /// that never paired has nothing to reconnect to, so provisioning is the
    /// only way forward. The Connections row and the runtime detail both land
    /// here.
    pub(in crate::app) fn reconnect_ssh_connection(
        &mut self,
        profile_id: String,
        cx: &mut Context<Self>,
    ) {
        // A run in flight owns the profile; the Settings page already offers to
        // open its progress, and starting a second run would silently queue.
        let in_flight = self
            .ssh_provisioning_snapshot
            .as_ref()
            .is_some_and(|snapshot| {
                snapshot.profile_id == profile_id && !snapshot.status.is_terminal()
            });
        if in_flight {
            return;
        }
        self.reload_ssh_profiles();
        let Some(profile) = self
            .ssh_profiles
            .iter()
            .find(|profile| profile.id == profile_id)
            .cloned()
        else {
            return;
        };
        let Some(runtime_id) = profile.registered_runtime_id.clone() else {
            self.start_ssh_profile_provisioning(profile_id, cx);
            return;
        };
        let Some(runtime) = self.runtime_registry.remote(&runtime_id).cloned() else {
            self.start_ssh_profile_provisioning(profile_id, cx);
            return;
        };
        // A fresh attempt should not keep the previous failure on the row.
        self.runtime_connect_errors.remove(&runtime_id);
        if let Some(profile) = self.ssh_profile_for_runtime(&runtime_id) {
            self.begin_ssh_restore(runtime, profile, RuntimeConnectOrigin::Switch, cx);
        } else {
            self.begin_remote_connect(runtime, RuntimeConnectOrigin::Switch, cx);
        }
    }

    /// Restores the SSH tunnel and remote runtime before booting the client.
    /// The pairing credential points at the loopback tunnel, so a stale or
    /// missing tunnel must be rebuilt first.
    pub(in crate::app) fn begin_ssh_restore(
        &mut self,
        runtime: RegisteredRuntime,
        profile: SshConnectionProfile,
        origin: RuntimeConnectOrigin,
        cx: &mut Context<Self>,
    ) {
        let conflict_policy = profile.home_conflict_policy;
        self.begin_ssh_restore_with_policy(runtime, profile, origin, conflict_policy, true, cx);
    }

    pub(in crate::app) fn begin_ssh_restore_with_policy(
        &mut self,
        runtime: RegisteredRuntime,
        profile: SshConnectionProfile,
        origin: RuntimeConnectOrigin,
        conflict_policy: RemoteHomeConflictPolicy,
        reuse_existing_tunnel: bool,
        cx: &mut Context<Self>,
    ) {
        if self.runtime_switch_pending.is_some() {
            return;
        }
        // A parked switch keeps the tunnel it connected through. Rebuilding it
        // would only fight the running forward for the loopback port, so a live
        // tunnel that already reaches this profile is reused and the restore
        // goes straight to the client handshake.
        if reuse_existing_tunnel && self.ssh_tunnel_reaches_profile(&profile) {
            self.runtime_status = RuntimeStatus::Starting;
            self.runtime_note = Some(
                locale::text(
                    "Restoring SSH runtime…",
                    "正在恢复 SSH 运行时…",
                    "正在恢復 SSH 執行階段…",
                )
                .to_string(),
            );
            self.ssh_restore_fallback = Some((runtime.clone(), profile));
            self.begin_remote_connect(runtime, origin, cx);
            return;
        }
        if reuse_existing_tunnel
            && let Some(pooled_port) = self
                .runtime_pool
                .live_ssh_tunnel_port_for_profile(&runtime.id, &profile)
        {
            self.runtime_status = RuntimeStatus::Starting;
            self.runtime_note = Some(
                locale::text(
                    "Restoring SSH runtime…",
                    "正在恢复 SSH 运行时…",
                    "正在恢復 SSH 執行階段…",
                )
                .to_string(),
            );
            let mut runtime_for_connect = runtime.clone();
            if pooled_port != profile.local_tunnel_port {
                runtime_for_connect.credential =
                    credential_with_local_port(&runtime.credential, pooled_port);
            }
            self.ssh_restore_fallback = Some((runtime, profile));
            self.begin_remote_connect(runtime_for_connect, origin, cx);
            return;
        }
        // A tunnel that is dead or belongs to this profile cannot be reused,
        // and it still holds its loopback port. Close it before the replacement
        // binds, so the new forward does not die on `ExitOnForwardFailure`.
        self.ssh_restore_fallback = None;
        self.runtime_pool.drop_ssh_tunnel(&runtime.id);
        let legacy_matches_or_dead = self
            .ssh_tunnel_spec
            .as_ref()
            .is_some_and(|spec| ssh_tunnel_spec_matches_profile(spec, &profile))
            || self
                .ssh_tunnel
                .as_mut()
                .is_some_and(|tunnel| tunnel.try_wait().ok().flatten().is_some());
        if legacy_matches_or_dead {
            self.ssh_tunnel = None;
            self.ssh_tunnel_spec = None;
            self.ssh_tunnel_generation = self.ssh_tunnel_generation.wrapping_add(1);
            self.ssh_tunnel_task = None;
        }
        let program = profile
            .ssh_client_path
            .clone()
            .unwrap_or_else(|| PathBuf::from("ssh"));
        let destination = profile.ssh_destination();
        let config_path = profile.ssh_config_path.clone();
        let command =
            match SshCommand::for_destination(program, &destination, config_path.as_deref()) {
                Ok(command) => command.with_managed_control_master(),
                Err(error) => {
                    self.finish_runtime_connect_failure(
                        BackendError::offline(
                            "ssh_boot_command_invalid",
                            format!("{}: {}", error.code, error.message),
                        ),
                        origin,
                        cx,
                    );
                    return;
                }
            };
        let launch = match LaunchConfig::new(
            &profile.remote_home,
            &profile.remote_install_root,
            &profile.workspace_roots,
            profile.remote_port,
        ) {
            Ok(launch) if profile.macos_lifecycle == SshMacOsLifecycle::LaunchAgent => launch
                .with_launch_agent(crate::ssh_connection::launchd::label_for_profile(
                    &profile.id,
                )),
            Ok(launch) => launch,
            Err(error) => {
                self.finish_runtime_connect_failure(
                    BackendError::offline(
                        "ssh_boot_launch_invalid",
                        format!("{}: {}", error.code, error.message),
                    ),
                    origin,
                    cx,
                );
                return;
            }
        };
        let launch = launch.with_runtime_home(profile.runtime_home_path());
        let actual_local_port = match self
            .runtime_pool
            .allocate_loopback_port(&runtime.id, profile.local_tunnel_port)
        {
            Ok(port) => port,
            Err(error) => {
                self.finish_runtime_connect_failure(
                    BackendError::offline(
                        "ssh_boot_tunnel_invalid",
                        format!("{}: {}", error.code, error.message),
                    ),
                    origin,
                    cx,
                );
                return;
            }
        };
        let spec = match TunnelSpec::new(
            command.program.clone(),
            destination,
            config_path,
            actual_local_port,
            profile.remote_port,
        ) {
            Ok(spec) => spec,
            Err(error) => {
                self.runtime_pool.release_loopback_port(&runtime.id);
                self.finish_runtime_connect_failure(
                    BackendError::offline(
                        "ssh_boot_tunnel_invalid",
                        format!("{}: {}", error.code, error.message),
                    ),
                    origin,
                    cx,
                );
                return;
            }
        };
        let mut runtime_for_connect = runtime.clone();
        if actual_local_port != profile.local_tunnel_port {
            runtime_for_connect.credential =
                credential_with_local_port(&runtime.credential, actual_local_port);
        }
        self.runtime_switch_pending = Some(runtime.id.clone());
        self.runtime_status = RuntimeStatus::Starting;
        self.runtime_note = Some(
            locale::text(
                "Restoring SSH runtime…",
                "正在恢复 SSH 运行时…",
                "正在恢復 SSH 執行階段…",
            )
            .to_string(),
        );
        self.sync_connections_live_status(cx);
        let mut spawn_spec = spec;
        let profile_for_conflict = profile.clone();
        enum SshRestoreError {
            HomeLocked {
                message: String,
                inspection: Option<RemoteHomeInspection>,
                upgrade_required: bool,
            },
            Other(String),
        }
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let start_once = |command: &SshCommand, launch: &LaunchConfig| {
                if let Some(label) = launch.launch_agent_label.as_deref() {
                    crate::ssh_connection::launchd::ensure_started(command, launch, label)
                        .map_err(|error| (error.code, error.message))
                } else {
                    supervisor::ensure_started(command, launch)
                        .map_err(|error| (error.code, error.message))
                }
            };
            match start_once(&command, &launch) {
                Ok(_) => {}
                Err((code, message)) if code == "ssh_runtime_home_locked" => {
                    match conflict_policy {
                        RemoteHomeConflictPolicy::Ask => {
                            let (inspection, upgrade_required) =
                                match supervisor::inspect_remote_home(&command, &launch) {
                                    Ok(inspection) => (Some(inspection), false),
                                    Err(inspect_error) => {
                                        (None, inspect_error.is_legacy_home_command_unsupported())
                                    }
                                };
                            return Err(SshRestoreError::HomeLocked {
                                message: format!("{code}: {message}"),
                                inspection,
                                upgrade_required,
                            });
                        }
                        RemoteHomeConflictPolicy::Attach => {
                            let gateway =
                                supervisor::ensure_remote_local_gateway(&command, &launch)
                                    .map_err(|error| {
                                        if error.is_legacy_home_command_unsupported() {
                                            SshRestoreError::HomeLocked {
                                                message: format!("{code}: {message}"),
                                                inspection: None,
                                                upgrade_required: true,
                                            }
                                        } else {
                                            SshRestoreError::Other(format!(
                                                "{}: {}",
                                                error.code, error.message
                                            ))
                                        }
                                    })?;
                            spawn_spec.remote_port = gateway.port;
                        }
                        RemoteHomeConflictPolicy::TakeOver => {
                            let outcome = supervisor::takeover_remote_home(
                                &command,
                                &launch,
                                "vibex-ssh-remote",
                                true,
                                15_000,
                            )
                            .map_err(|error| {
                                if error.is_legacy_home_command_unsupported() {
                                    SshRestoreError::HomeLocked {
                                        message: format!("{code}: {message}"),
                                        inspection: None,
                                        upgrade_required: true,
                                    }
                                } else {
                                    SshRestoreError::Other(format!(
                                        "{}: {}",
                                        error.code, error.message
                                    ))
                                }
                            })?;
                            if !matches!(outcome.status.as_str(), "yielded" | "already_free") {
                                return Err(SshRestoreError::Other(outcome.reason.unwrap_or_else(
                                    || {
                                        "the remote home owner declined to hand over ownership"
                                            .to_string()
                                    },
                                )));
                            }
                            start_once(&command, &launch).map_err(|(code, msg)| {
                                SshRestoreError::Other(format!("{code}: {msg}"))
                            })?;
                        }
                    }
                }
                Err((code, message)) => {
                    return Err(SshRestoreError::Other(format!("{code}: {message}")));
                }
            }
            let mut tunnel = TunnelProcess::spawn(&spawn_spec).map_err(|error| {
                SshRestoreError::Other(format!("{}: {}", error.code, error.message))
            })?;
            // Wait until the forward actually accepts connections before the
            // client probes it. A fixed sleep raced a slow SSH handshake, and
            // the direct probe then failed with `remote_candidates_unreachable`
            // before the loopback port was listening.
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while !crate::ssh_connection::wsl::localhost_forwarded(spawn_spec.local_port) {
                if std::time::Instant::now() >= deadline
                    || tunnel.try_wait().ok().flatten().is_some()
                {
                    // The probe that follows reports the failure with its own
                    // code; do not strand the switch here.
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Ok::<(TunnelProcess, TunnelSpec), SshRestoreError>((tunnel, spawn_spec))
        });
        let boot_generation = self.bump_boot_generation();
        self.boot_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    if this.boot_generation != boot_generation {
                        this.runtime_pool.release_loopback_port(&runtime.id);
                        return;
                    }
                    match outcome {
                        Ok(Ok((tunnel, monitor_spec))) => {
                            this.runtime_switch_pending = None;
                            this.adopt_pooled_ssh_tunnel(
                                runtime_for_connect.id.clone(),
                                tunnel,
                                monitor_spec,
                                cx,
                            );
                            this.begin_remote_connect(runtime_for_connect, origin, cx);
                        }
                        Ok(Err(SshRestoreError::HomeLocked {
                            message,
                            inspection,
                            upgrade_required,
                        })) => {
                            this.runtime_pool.release_loopback_port(&runtime.id);
                            this.runtime_switch_pending = None;
                            let opened = this.open_ssh_home_conflict_dialog(
                                SshHomeConflictTarget::Restore {
                                    runtime: Box::new(runtime.clone()),
                                    profile: Box::new(profile_for_conflict),
                                    origin,
                                },
                                inspection,
                                upgrade_required,
                                cx,
                            );
                            if !opened {
                                this.finish_runtime_connect_failure(
                                    BackendError::offline("ssh_runtime_home_locked", message),
                                    origin,
                                    cx,
                                );
                            } else {
                                this.runtime_note = None;
                                if this.runtime.is_some() || this.local_attached.is_some() {
                                    this.runtime_status = RuntimeStatus::Ready;
                                }
                                this.sync_connections_live_status(cx);
                            }
                        }
                        Ok(Err(SshRestoreError::Other(error))) => {
                            this.runtime_pool.release_loopback_port(&runtime.id);
                            this.finish_runtime_connect_failure(
                                BackendError::offline("ssh_boot_failed", error),
                                origin,
                                cx,
                            );
                            this.runtime_switch_pending = None;
                        }
                        Err(_) => {
                            this.runtime_pool.release_loopback_port(&runtime.id);
                            this.finish_runtime_connect_failure(
                                BackendError::offline(
                                    "ssh_boot_task_failed",
                                    "the SSH boot task stopped unexpectedly",
                                ),
                                origin,
                                cx,
                            );
                            this.runtime_switch_pending = None;
                        }
                    }
                    cx.notify();
                });
            },
        ));
        cx.notify();
    }

    /// Opens a borderless Native Shell (`nsh`) confirmation dialog when an SSH
    /// connection targets a remote `VIBEX_HOME` currently held by another Vibex
    /// instance (e.g., remote Desktop or TUI). Choosing a connection mode both
    /// connects immediately and remembers that preference on the SSH profile so
    /// subsequent switches connect without prompting again.
    pub(in crate::app) fn open_ssh_home_conflict_dialog(
        &mut self,
        target: SshHomeConflictTarget,
        inspection: Option<RemoteHomeInspection>,
        upgrade_required: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(window_handle) = self.window_handle else {
            return false;
        };
        let workbench = cx.weak_entity();
        let reduced_motion = self.ui_state.appearance.reduced_motion;
        let profile_id = match &target {
            SshHomeConflictTarget::Provisioning { profile_id } => profile_id.clone(),
            SshHomeConflictTarget::Restore { profile, .. } => profile.id.clone(),
        };
        let owner_kind = inspection.as_ref().and_then(|item| item.owner_kind.clone());
        let version_suffix = inspection
            .as_ref()
            .and_then(|item| item.version.as_deref())
            .filter(|version| !version.trim().is_empty())
            .map(|version| format!(" v{version}"))
            .unwrap_or_default();
        let home_path = inspection
            .as_ref()
            .map(|item| item.home.clone())
            .unwrap_or_default();
        let can_attach = !upgrade_required
            && inspection
                .as_ref()
                .is_some_and(|item| item.can_attach || item.local_gateway.is_some());
        let can_yield = !upgrade_required
            && inspection
                .as_ref()
                .is_some_and(|item| item.can_yield || item.controllable);
        let active_turns = inspection
            .as_ref()
            .map(|item| item.active_agent_turns)
            .unwrap_or(0);
        let active_terminals = inspection
            .as_ref()
            .map(|item| item.active_terminals)
            .unwrap_or(0);
        let connected_clients = inspection
            .as_ref()
            .map(|item| item.connected_clients)
            .unwrap_or(0);
        let controllable = inspection.as_ref().is_some_and(|item| item.controllable);

        let has_home_path = !home_path.is_empty();
        let has_mode_cards = !upgrade_required && (can_attach || can_yield);
        let preferred_height: f32 = if has_mode_cards {
            let mut h: f32 = 448.0;
            if has_home_path {
                h += 48.0;
            }
            if controllable {
                h += 76.0;
            }
            if !can_attach || !can_yield {
                h -= 72.0;
            }
            h
        } else {
            let mut h: f32 = 296.0;
            if has_home_path {
                h += 48.0;
            }
            if controllable {
                h += 76.0;
            }
            h
        };

        let _ = window_handle.update(cx, |_, window, cx| {
            let spec = crate::topbar_nsh::SshHomeConflictDialogSpec {
                owner_label: Arc::new(move || {
                    home_owner_kind_display_label(owner_kind.as_deref()).to_string()
                }),
                version_suffix,
                home_path,
                controllable,
                active_turns,
                active_terminals,
                connected_clients,
                can_attach,
                can_yield,
                upgrade_required,
                reduced_motion,
            };

            let target_for_cmd = target;
            let profile_id_for_cmd = profile_id;
            let wb_for_cmd = workbench;
            let dialog_view = cx.new(|cx| {
                crate::topbar_nsh::SshHomeConflictDialogView::new(
                    spec,
                    move |cmd, window, cx| match cmd {
                        vibex_topbar_ui::SshHomeConflictCommand::Attach => {
                            window.close_dialog(cx);
                            let target = target_for_cmd.clone();
                            let profile_id = profile_id_for_cmd.clone();
                            let _ = wb_for_cmd.update(cx, |this, cx| {
                                this.set_ssh_home_conflict_policy(
                                    &profile_id,
                                    RemoteHomeConflictPolicy::Attach,
                                    cx,
                                );
                                match target {
                                    SshHomeConflictTarget::Provisioning { profile_id } => {
                                        this.ssh_conflict_policy_overrides.insert(
                                            profile_id.clone(),
                                            RemoteHomeConflictPolicy::Attach,
                                        );
                                        this.start_ssh_profile_provisioning(profile_id, cx);
                                    }
                                    SshHomeConflictTarget::Restore {
                                        runtime,
                                        mut profile,
                                        origin,
                                    } => {
                                        profile.home_conflict_policy =
                                            RemoteHomeConflictPolicy::Attach;
                                        this.begin_ssh_restore_with_policy(
                                            *runtime,
                                            *profile,
                                            origin,
                                            RemoteHomeConflictPolicy::Attach,
                                            false,
                                            cx,
                                        );
                                    }
                                }
                            });
                        }
                        vibex_topbar_ui::SshHomeConflictCommand::TakeOver => {
                            window.close_dialog(cx);
                            let target = target_for_cmd.clone();
                            let profile_id = profile_id_for_cmd.clone();
                            let _ = wb_for_cmd.update(cx, |this, cx| {
                                this.set_ssh_home_conflict_policy(
                                    &profile_id,
                                    RemoteHomeConflictPolicy::TakeOver,
                                    cx,
                                );
                                match target {
                                    SshHomeConflictTarget::Provisioning { profile_id } => {
                                        this.ssh_conflict_policy_overrides.insert(
                                            profile_id.clone(),
                                            RemoteHomeConflictPolicy::TakeOver,
                                        );
                                        this.start_ssh_profile_provisioning(profile_id, cx);
                                    }
                                    SshHomeConflictTarget::Restore {
                                        runtime,
                                        mut profile,
                                        origin,
                                    } => {
                                        profile.home_conflict_policy =
                                            RemoteHomeConflictPolicy::TakeOver;
                                        this.begin_ssh_restore_with_policy(
                                            *runtime,
                                            *profile,
                                            origin,
                                            RemoteHomeConflictPolicy::TakeOver,
                                            false,
                                            cx,
                                        );
                                    }
                                }
                            });
                        }
                        vibex_topbar_ui::SshHomeConflictCommand::UpgradeRuntime => {
                            window.close_dialog(cx);
                            let profile_id = profile_id_for_cmd.clone();
                            let _ = wb_for_cmd.update(cx, |this, cx| {
                                this.start_ssh_runtime_upgrade(profile_id, cx);
                            });
                        }
                        vibex_topbar_ui::SshHomeConflictCommand::CopyHomePath(path) => {
                            cx.write_to_clipboard(ClipboardItem::new_string(path));
                        }
                        vibex_topbar_ui::SshHomeConflictCommand::Close => {
                            window.close_dialog(cx);
                        }
                    },
                    cx,
                )
            });

            let dialog_focus_handle = dialog_view.read(cx).focus_handle(cx);
            let initial_focus = std::cell::Cell::new(true);
            let viewport = window.viewport_size();
            let viewport_width = f32::from(viewport.width);
            let viewport_height = f32::from(viewport.height);
            let dialog_width = (viewport_width - 32.0).clamp(340.0, 520.0);
            let max_height = (viewport_height - 48.0).max(260.0);
            let dialog_height = preferred_height.min(max_height);
            let dialog_margin_top = ((viewport_height - dialog_height) / 2.0).max(16.0);

            window.open_dialog(cx, move |dialog, window, cx| {
                if initial_focus.replace(false) {
                    dialog_focus_handle.focus(window, cx);
                }
                let is_dark = cx.theme().is_dark();
                let popover_foreground = theme::semantic_color("popover-foreground", is_dark);
                let view_for_content = dialog_view.clone();
                let close_view = dialog_view.clone();
                dialog
                    .entrance(gpui_component::dialog::DialogEntrance::FadeSlide)
                    .w(px(dialog_width))
                    .max_w(px(dialog_width))
                    .h(px(dialog_height))
                    .margin_top(px(dialog_margin_top))
                    .p_0()
                    .border_0()
                    .rounded(px(16.0))
                    .bg(gpui::transparent_black())
                    .border_color(gpui::transparent_black())
                    .text_color(popover_foreground)
                    .close_button(false)
                    .overlay(true)
                    .overlay_closable(true)
                    .keyboard(true)
                    .on_ok(|_, _, _| false)
                    .on_close(move |_, _, cx| {
                        close_view.update(cx, |view, cx| {
                            view.dismiss(cx);
                        });
                    })
                    .content(move |content, _, _| {
                        content
                            .min_h_0()
                            .size_full()
                            .child(view_for_content.clone())
                    })
            });
        });
        true
    }

    /// Claims a pairing link or code, registers the runtime, and connects it.
    ///
    /// The claim and the registry write run off the foreground executor
    /// because both reach the network or the home directory. The Settings
    /// dialog stays open while this runs: a rejected code or a bad address
    /// belongs next to the field that produced it, and only a registered
    /// runtime is worth closing the dialog for.
    pub(in crate::app) fn begin_pairing_entry_connect(
        &mut self,
        entry: String,
        server_url: String,
        cx: &mut Context<Self>,
    ) {
        if self.remote_pairing_pending {
            self.report_pairing_entry_failure(
                "remote_pairing_busy".to_string(),
                locale::text(
                    "A pairing is already in progress.",
                    "已有配对正在进行中。",
                    "已有配對正在進行中。",
                )
                .to_string(),
                cx,
            );
            return;
        }
        if self.runtime_switch_pending.is_some() {
            self.report_pairing_entry_failure(
                "remote_pairing_busy".to_string(),
                locale::text(
                    "Another runtime is connecting. Try again in a moment.",
                    "另一个运行时正在连接，请稍后再试。",
                    "另一個執行階段正在連線，請稍後再試。",
                )
                .to_string(),
                cx,
            );
            return;
        }
        let Some(home_dir) = self.config.as_ref().map(|config| config.home_dir.clone()) else {
            self.report_pairing_entry_failure(
                "desktop_home_unavailable".to_string(),
                "the desktop home is unavailable".to_string(),
                cx,
            );
            return;
        };
        self.remote_pairing_pending = true;
        let kind = PairingEntryKind::classify(&entry);
        let allow_insecure_local_dev = cfg!(debug_assertions);
        let local_display_name = self
            .local_authority()
            .and_then(|rt| rt.remote().runtime_display_name().ok())
            .filter(|n| !n.trim().is_empty());
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let credential = match kind {
                PairingEntryKind::CodeLink => {
                    claim_server_pairing_link(entry, allow_insecure_local_dev).await
                }
                PairingEntryKind::Offer => {
                    claim_desktop_pairing_offer_as(
                        entry,
                        local_display_name,
                        allow_insecure_local_dev,
                    )
                    .await
                }
                PairingEntryKind::BareCode => {
                    claim_server_pairing_code(server_url, entry, allow_insecure_local_dev).await
                }
            }
            .map_err(|error| (error.code, error.message))?;
            credential
                .validate()
                .map_err(|error| (error.code, error.message))?;
            let store = DesktopRuntimeRegistryStore::new(&home_dir);
            let mut registry = store.load_or_migrate();
            let runtime_id = registry.upsert(credential.clone(), unix_timestamp_ms());
            store
                .save(&registry)
                .map_err(|error| (error.code, error.message))?;
            Ok::<(String, DesktopRemoteCredential), (String, String)>((runtime_id, credential))
        });
        self.remote_pairing_task = Some(cx.spawn(async move |entity: WeakEntity<Self>, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                this.remote_pairing_pending = false;
                match outcome {
                    Ok(Ok((runtime_id, credential))) => {
                        this.finish_pairing_entry_success(runtime_id, credential, cx)
                    }
                    Ok(Err((code, message))) => {
                        this.report_pairing_entry_failure(code, message, cx)
                    }
                    Err(_) => this.report_pairing_entry_failure(
                        "remote_pairing_task_failed".to_string(),
                        "the pairing task stopped unexpectedly".to_string(),
                        cx,
                    ),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Completes a successful pairing claim: the row appears in Settings, the
    /// dialog closes, and the stored credential starts its handshake.
    pub(in crate::app) fn finish_pairing_entry_success(
        &mut self,
        runtime_id: String,
        credential: DesktopRemoteCredential,
        cx: &mut Context<Self>,
    ) {
        // The claim worker wrote the registry on another thread; this entity
        // still holds the copy it read at boot, so reload before looking up
        // the row.
        if let Some(store) = self.runtime_registry_store.clone() {
            self.runtime_registry = store.load_or_migrate();
        }
        if self.runtime_registry.remote(&runtime_id).is_none() {
            self.runtime_registry
                .upsert(credential, unix_timestamp_ms());
            self.persist_runtime_registry(cx);
        }
        self.settings_view.update(cx, |settings, cx| {
            settings.connections_pairing_busy = false;
            settings.connections_pairing_error = None;
            settings.connections_pairing_open = false;
            settings.connections_pairing_dialog_close_seq = settings
                .connections_pairing_dialog_close_seq
                .wrapping_add(1);
            settings.reload_connections_profiles();
            cx.notify();
        });
        let Some(runtime) = self.runtime_registry.remote(&runtime_id).cloned() else {
            return;
        };
        let label = runtime.display_label();
        self.queue_settings_operation_notice(
            SettingsOperationNotice::success(format!(
                "{} {label}",
                locale::text("Paired", "已配对", "已配對")
            )),
            cx,
        );
        self.begin_remote_connect(runtime, RuntimeConnectOrigin::Switch, cx);
    }

    /// Puts a failed pairing into the open dialog, where the reader can fix
    /// the value they typed. The raw transport code stays alongside an
    /// actionable sentence so an unmapped failure is still diagnosable.
    pub(in crate::app) fn report_pairing_entry_failure(
        &mut self,
        code: String,
        message: String,
        cx: &mut Context<Self>,
    ) {
        let display = pairing_entry_error_copy(&code)
            .map(str::to_string)
            .unwrap_or_else(|| format!("{code}: {message}"));
        self.settings_view.update(cx, |settings, cx| {
            settings.connections_pairing_busy = false;
            settings.connections_pairing_error = Some(display);
            cx.notify();
        });
    }

    /// Reconnects a runtime that was paired directly, without a profile to
    /// rebuild a tunnel from.
    pub(in crate::app) fn connect_paired_runtime(
        &mut self,
        runtime_id: String,
        cx: &mut Context<Self>,
    ) {
        if self.runtime_switch_pending.is_some() {
            return;
        }
        let Some(runtime) = self.runtime_registry.remote(&runtime_id).cloned() else {
            return;
        };
        self.runtime_connect_errors.remove(&runtime_id);
        self.begin_remote_connect(runtime, RuntimeConnectOrigin::Switch, cx);
    }

    /// Connects to a registered remote runtime and installs it once the
    /// handshake succeeds. The runtime that is currently authoritative keeps
    /// running until then, so a failed switch leaves the workbench exactly
    /// where it was instead of tearing the authority down first.
    pub(in crate::app) fn begin_remote_connect(
        &mut self,
        runtime: RegisteredRuntime,
        origin: RuntimeConnectOrigin,
        cx: &mut Context<Self>,
    ) {
        if self.runtime_switch_pending.is_some() {
            return;
        }
        if self
            .ssh_restore_fallback
            .as_ref()
            .is_some_and(|(fallback_runtime, _)| fallback_runtime.id != runtime.id)
        {
            self.ssh_restore_fallback = None;
        }
        self.runtime_switch_pending = Some(runtime.id.clone());
        self.runtime_note = Some(locale::text("Connecting…", "正在连接…", "正在連線…").to_string());
        if matches!(origin, RuntimeConnectOrigin::Boot) {
            self.runtime_status = RuntimeStatus::Starting;
        }
        self.sync_connections_live_status(cx);
        let runtime_id = runtime.id.clone();
        let target_runtime_id = runtime.id.clone();
        let credential = runtime.credential.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            DesktopRemoteClient::start(runtime_id, credential).await
        });
        let boot_generation = self.bump_boot_generation();
        self.boot_task = Some(cx.spawn(async move |entity: WeakEntity<Self>, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                if this.boot_generation != boot_generation {
                    if let Ok(Ok(client)) = outcome
                        && !this.runtime_pool.has_online_client(&client.runtime_id)
                    {
                        gpui_tokio::Tokio::handle(cx).spawn(async move {
                            let _ = client.backend.disconnect().await;
                        });
                    }
                    return;
                }
                match outcome {
                    Ok(Ok(client)) => {
                        this.ssh_restore_fallback = None;
                        this.runtime_switch_pending = None;
                        this.install_remote_client(client, cx);
                    }
                    Ok(Err(error)) => {
                        let fallback = this.ssh_restore_fallback.take();
                        let retryable_tunnel_failure = error.code
                            == "remote_candidates_unreachable"
                            || error.code.starts_with("remote_http_")
                            || error.code.starts_with("remote_ws_");
                        if retryable_tunnel_failure
                            && let Some((fallback_runtime, fallback_profile)) = fallback
                            && fallback_runtime.id == target_runtime_id
                        {
                            this.runtime_pool.drop_ssh_tunnel(&fallback_runtime.id);
                            this.ssh_tunnel = None;
                            this.ssh_tunnel_spec = None;
                            this.ssh_tunnel_generation = this.ssh_tunnel_generation.wrapping_add(1);
                            this.ssh_tunnel_task = None;
                            this.runtime_switch_pending = None;
                            this.begin_ssh_restore(fallback_runtime, fallback_profile, origin, cx);
                            cx.notify();
                            return;
                        }
                        this.finish_runtime_connect_failure(error, origin, cx);
                        this.runtime_switch_pending = None;
                    }
                    Err(_) => {
                        this.ssh_restore_fallback = None;
                        this.finish_runtime_connect_failure(
                            BackendError::offline(
                                "desktop_remote_client_boot_task_failed",
                                "the remote client connection task stopped unexpectedly",
                            ),
                            origin,
                            cx,
                        );
                        this.runtime_switch_pending = None;
                    }
                }
                cx.notify();
            });
        }));
    }

    /// Reports a failed connect without moving the workbench. At boot there is
    /// no authority yet, so the embedded runtime takes over; a switch keeps
    /// whatever was already installed.
    pub(in crate::app) fn finish_runtime_connect_failure(
        &mut self,
        error: BackendError,
        origin: RuntimeConnectOrigin,
        cx: &mut Context<Self>,
    ) {
        let message = format!("{} — {}", error.code, error.message);
        self.runtime_note_error = Some(message.clone());
        if let Some(id) = self.runtime_switch_pending.clone() {
            self.runtime_connect_errors.insert(id, message);
        }
        match origin {
            RuntimeConnectOrigin::Boot => {
                // A stale pairing must not strand the shell.
                self.runtime_registry.set_active(LOCAL_RUNTIME_ID);
                self.persist_runtime_registry(cx);
                self.boot_local_runtime(cx);
            }
            RuntimeConnectOrigin::Switch => {
                self.runtime_status = if self.backend.is_some() {
                    RuntimeStatus::Ready
                } else {
                    RuntimeStatus::Starting
                };
                self.finish_startup_loading(cx);
            }
        }
        // The attempt is over: release the switch slot before mirroring the
        // live status, or the row would keep reading "Connecting".
        self.runtime_switch_pending = None;
        self.sync_connections_live_status(cx);
    }

    /// Attaches the workbench to the embedded runtime that is already running.
    /// Shared by the first boot and by switching back from a remote runtime,
    /// which is why it neither starts nor stops the runtime itself.
    pub(in crate::app) fn install_local_runtime(
        &mut self,
        runtime: Arc<DesktopRuntime>,
        cx: &mut Context<Self>,
    ) {
        self.bump_boot_generation();
        self.boot_task = None;
        self.disconnect_local_attached(cx);
        self.plugin_slots.clear_all_for_authority_switch(cx);
        self.timeline_inline_attachment_detail_failed.clear();
        self.runtime_status = RuntimeStatus::Ready;
        self.runtime_note = None;
        self.runtime = Some(runtime.clone());
        runtime
            .vibex_use()
            .attach_plugin_tools(self.plugin_slots.host.tool_bridge.clone());
        self.plugin_slots
            .set_home_dir(Some(runtime.config().home_dir.clone()));
        if let Ok(Some(wh_cfg)) = vibex_desktop_runtime::WebhookServerConfig::from_env_and_args(
            crate::desktop_webhook_bind(),
        ) {
            let wh_runtime = runtime.clone();
            let wh_slot = Arc::clone(&self.webhook_server_handle);
            gpui_tokio::Tokio::spawn(cx, async move {
                match vibex_desktop_runtime::spawn_webhook_server(wh_cfg, wh_runtime).await {
                    Ok(handle) => {
                        tracing::info!(
                            target: "vibex.desktop.webhook",
                            bound_addr = %handle.bound_addr,
                            "desktop opt-in webhook listener started"
                        );
                        let prev = wh_slot
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .replace(handle);
                        if let Some(old) = prev {
                            old.shutdown().await;
                        }
                    }
                    Err(err) => {
                        tracing::warn!(
                            target: "vibex.desktop.webhook",
                            code = %err.code,
                            message = %err.message,
                            "failed to start desktop opt-in webhook listener"
                        );
                    }
                }
            })
            .detach();
        }
        {
            let peer_pool = self.runtime_pool.peer_pool();
            let rt_weak = Arc::downgrade(&runtime);
            peer_pool.set_on_peer_online(Arc::new(move |instance_id| {
                if let Some(rt) = rt_weak.upgrade() {
                    rt.peer_pool().ensure_pump(instance_id);
                    rt.peer_pool().notify_progress();
                }
            }));
            let (recip_tx, mut recip_rx) = tokio::sync::mpsc::unbounded_channel::<(
                crate::remote_client::DesktopRemoteCredential,
                vibex_core::BotPeerLinkPreset,
            )>();
            let rt_weak_recip = Arc::downgrade(&runtime);
            let store_opt = self.runtime_registry_store.clone();
            peer_pool.set_on_reciprocal_peer_claim(Arc::new(
                move |pairing_link, sender_display_name, default_preset| {
                    let rt_weak_inner = rt_weak_recip.clone();
                    let store_inner = store_opt.clone();
                    let tx_inner = recip_tx.clone();
                    Box::pin(async move {
                        let Some(rt) = rt_weak_inner.upgrade() else {
                            return Err(vibex_core::VibexError::process(
                                "runtime_unavailable",
                                "local runtime is unavailable",
                            ));
                        };
                        let allow_insecure = cfg!(debug_assertions);
                        let local_display_name = rt
                            .remote()
                            .runtime_display_name()
                            .ok()
                            .filter(|n| !n.trim().is_empty());
                        let mut credential = crate::remote_client::claim_desktop_pairing_offer_as(
                            pairing_link,
                            local_display_name,
                            allow_insecure,
                        )
                        .await
                        .map_err(|err| {
                            vibex_core::VibexError::new(
                                vibex_core::ErrorCategory::Remote,
                                err.code,
                                err.message,
                            )
                        })?;
                        let server_id = credential.expected_server_id.clone();
                        let instance_id = store_inner
                            .as_ref()
                            .map(|store| store.load_or_migrate().colleague_slot_id(&server_id))
                            .unwrap_or_else(|| server_id.clone());
                        let display_name = sender_display_name
                            .filter(|n| !n.trim().is_empty())
                            .or_else(|| {
                                credential
                                    .display_name
                                    .clone()
                                    .filter(|n| !n.trim().is_empty())
                            })
                            .unwrap_or_else(|| server_id.clone());
                        if credential
                            .display_name
                            .as_deref()
                            .is_none_or(|n| n.trim().is_empty())
                        {
                            credential.display_name = Some(display_name.clone());
                        }
                        let transport_kind = if credential.is_relay_only() {
                            vibex_core::PeerTransportKind::Relay
                        } else {
                            vibex_core::PeerTransportKind::Direct
                        };
                        let record = rt.bots().upsert_peer_instance(
                            vibex_core::UpsertPeerInstanceRequest {
                                instance_id,
                                server_id,
                                display_name,
                                transport_kind,
                                endpoint_json: serde_json::json!({
                                    "serverUrl": credential.record.server_url,
                                    "deviceId": credential.record.auth.device_id.as_str(),
                                }),
                                credential_ref: credential
                                    .record
                                    .auth
                                    .device_id
                                    .as_str()
                                    .to_string(),
                                trust_tier: vibex_core::PeerTrustTier::RestrictedPeer,
                                default_peer_link_preset: default_preset,
                                confirm_before_autonomous_ask: true,
                                enabled: true,
                            },
                        )?;
                        let _ = tx_inner.send((credential, default_preset));
                        Ok(record)
                    })
                },
            ));
            self.bot_shell.reciprocal_peer_rx_task = Some(cx.spawn(async move |this, cx| {
                while let Some((credential, default_preset)) = recip_rx.recv().await {
                    let ok = this.update(cx, |this, cx| {
                        let now_ms = unix_timestamp_ms();
                        let runtime_id = this.runtime_registry.upsert_colleague(
                            credential,
                            default_preset,
                            now_ms,
                        );
                        this.persist_runtime_registry(cx);
                        if let Some(runtime) = this.runtime_registry.colleague(&runtime_id).cloned()
                        {
                            this.connect_pooled_runtime_in_background(runtime, cx);
                        }
                        this.refresh_peer_catalog(cx);
                    });
                    if ok.is_err() {
                        break;
                    }
                }
            }));
            runtime.attach_peer_pool(peer_pool);
        }
        runtime
            .agent()
            .manager()
            .set_intelligent_ui_mode(self.ui_state.session.intelligent_ui_mode);
        self.sync_timeline_display_settings_to_runtime(cx);
        self.sync_all_composer_drafts_to_runtime();
        self.start_sidebar_organization_bridge(&runtime, cx);
        self.start_session_group_presentation_bridge(&runtime, cx);
        let facade = Arc::new(NativeBackend::new(runtime.clone())).facade();
        self.plugin_slots
            .host
            .tool_bridge
            .set_runtime_handles(Some(Arc::new(facade.clone())), self.plugin_tokio_handle(cx));
        self.shared_workflow = Some(AgentFileGitController::from_facade(&facade));
        self.shared_terminal = Some(TerminalWorkflowController::new(
            facade.terminal().clone(),
            TerminalWorkflowCapabilities::from_backend(&facade.capabilities()),
        ));
        self.shared_management = Some(ManagementWorkflowController::new(
            facade.management().clone(),
            facade.device().clone(),
            ManagementWorkflowCapabilities::from_backend(&facade.capabilities()),
        ));
        self.sync_usage_view_backends(cx);
        self.forge_hub_view
            .update(cx, |hub, cx| hub.set_backend(Arc::new(facade.clone()), cx));
        self.workflow_flowchart_view
            .update(cx, |wf, cx| wf.set_backend(Some(facade.clone()), cx));
        let terminal_manager = runtime.terminals().manager();
        self.code_workbench.update(cx, |workbench, cx| {
            workbench.set_authority_key(Some(SidebarUiState::LOCAL_AUTHORITY.to_string()));
            workbench.set_local_authority(true, cx);
            workbench.set_backend(facade.clone(), cx);
            // A local authority renders terminals from its in-process manager;
            // a remote authority serves the same surface from Remote v2.
            workbench.set_terminal_transport(
                Some(crate::code_workbench::local_terminal_surface_transport(
                    terminal_manager,
                )),
                cx,
            );
            // The browser panel renders frames the runtime encodes; the local
            // authority serves them from the in-process service. The panel
            // polls that service from GPUI's executor, so the transport needs
            // the Tokio handle the runtime's process, pipes and deadlines live
            // on — without it the first call panics inside tokio.
            workbench.set_browser_transport(
                Some(
                    std::sync::Arc::new(crate::code_workbench::local_browser_surface_transport(
                        runtime.browser().service().clone(),
                        gpui_tokio::Tokio::handle(cx),
                    ))
                    .transport(),
                ),
                cx,
            );
            workbench.set_ui_surface_browser_transport(None, cx);
        });
        self.management_view.update(cx, |management, cx| {
            management.set_local_authority(facade.clone(), runtime.clone(), cx);
        });
        self.backend = Some(facade);
        let restored_local =
            self.restore_authority_workbench_state(SidebarUiState::LOCAL_AUTHORITY, cx);
        self.sync_bots_from_backend(cx);
        self.attach_update_status(runtime.clone(), cx);
        self.attach_event_stream(runtime.clone(), cx);
        self.refresh_plugin_slots(cx);
        self.load_local_runtime_name(runtime.clone(), cx);
        self.load_agent_overview(cx);
        if restored_local {
            if let Some(session_id) = self.selected_session_id.clone() {
                self.select_session(session_id, cx);
            } else if self.new_session_open {
                self.sync_code_workbench_for_new_session(cx);
            }
        }
        self.finish_startup_loading(cx);
        // The settings own whether computer use runs, so the runtime is told
        // what the user chose rather than the other way round. This is also
        // what starts it without a restart when the switch was already on.
        //
        // `VIBEX_COMPUTER_USE=1` seeds that setting once: an administrator who
        // asked for the feature in the environment should not have to find the
        // switch, and after this the settings are the single source of truth.
        if !self.ui_state.computer.enabled && computer_use_requested_by_environment() {
            self.ui_state.computer.enabled = true;
            self.queue_ui_state();
        }
        self.computer_runtime = Some(runtime.computer());
        self.computer_tokio = Some(gpui_tokio::Tokio::handle(cx));
        self.session_active_controls.clear();
        self.start_computer_attention_bridge(runtime.clone(), cx);
        self.start_speech_event_pump(runtime.clone(), cx);
        self.start_browser_control_bridge(runtime.clone(), cx);
        self.start_phone_control_bridge(runtime.clone(), cx);
        // The persisted per-Agent tool answers belong to this authority: a
        // session created from here on has to see the same list the Config
        // Center is rendering.
        self.apply_agent_tool_preferences(cx);
        self.apply_computer_settings(cx);
        self.install_home_owner_control(runtime, cx);
        self.reset_settings_for_authority_switch(cx);
        cx.notify();
    }

    pub(in crate::app) fn session_accepts_turn_scoped_control(&self, session_id: &str) -> bool {
        let Some(session) = self.registered_session(session_id) else {
            return true;
        };
        session_can_hold_turn_scoped_control(session, self.sidebar_session_row_state(session))
    }

    pub(in crate::app) fn set_session_active_control(
        &mut self,
        session_id: &str,
        tool: AgentBuiltinTool,
        active: bool,
    ) -> bool {
        if active
            && tool != AgentBuiltinTool::Phone
            && !self.session_accepts_turn_scoped_control(session_id)
        {
            return false;
        }
        if active {
            self.session_active_controls
                .entry(session_id.to_string())
                .or_default()
                .set(tool, true)
        } else {
            let Some(entry) = self.session_active_controls.get_mut(session_id) else {
                return false;
            };
            let changed = entry.set(tool, false);
            if entry.is_empty() {
                self.session_active_controls.remove(session_id);
            }
            changed
        }
    }

    pub(in crate::app) fn clear_turn_scoped_active_controls(&mut self, session_id: &str) -> bool {
        let Some(entry) = self.session_active_controls.get_mut(session_id) else {
            return false;
        };
        let changed = entry.clear_turn_scoped();
        if entry.is_empty() {
            self.session_active_controls.remove(session_id);
        }
        changed
    }

    pub(in crate::app) fn sync_session_active_control_set(
        &mut self,
        tool: AgentBuiltinTool,
        active_session_ids: &[String],
    ) -> bool {
        let desired: BTreeSet<String> = active_session_ids
            .iter()
            .filter(|session_id| {
                if tool == AgentBuiltinTool::Phone {
                    self.registered_session(session_id.as_str())
                        .is_none_or(session_belongs_on_sidebar)
                } else {
                    self.session_accepts_turn_scoped_control(session_id.as_str())
                }
            })
            .cloned()
            .collect();
        let mut changed = false;
        self.session_active_controls.retain(|session_id, controls| {
            let should_be_active = desired.contains(session_id);
            if controls.set(tool, should_be_active) {
                changed = true;
            }
            !controls.is_empty()
        });
        for session_id in desired {
            if self
                .session_active_controls
                .entry(session_id)
                .or_default()
                .set(tool, true)
            {
                changed = true;
            }
        }
        changed
    }

    pub(in crate::app) fn session_active_control_tools(
        &self,
        session_id: &str,
    ) -> Vec<AgentBuiltinTool> {
        self.session_active_controls
            .get(session_id)
            .copied()
            .unwrap_or_default()
            .active_tools()
    }

    /// Raises the computer panel the first time an Agent drives the desktop,
    /// and keeps the sidebar's active computer-control indicators in sync.
    ///
    /// The transport is the computer service's own event stream rather than the
    /// desktop event stream: the computer layer already owns the signals that
    /// matter here — an Agent's first tool call and live control transitions —
    /// and routing them through the runtime would mean a second hop and a
    /// second copy of the state.
    ///
    /// A panel that is already on screen is never replaced or re-raised, and a
    /// reader who closes it stays closed: the announcement is sent once per
    /// computer session, so the next thing that can reopen a panel is the next
    /// Agent that starts driving the desktop.
    pub(in crate::app) fn start_computer_attention_bridge(
        &mut self,
        runtime: Arc<DesktopRuntime>,
        cx: &mut Context<Self>,
    ) {
        self.computer_attention_task = None;
        let service = runtime.computer().service().clone();
        let mut events = service.subscribe();
        self.computer_attention_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let initial_ids: Vec<String> = service
                    .active_agent_control_sessions()
                    .await
                    .into_iter()
                    .map(|id| id.as_str().to_string())
                    .collect();
                if !initial_ids.is_empty()
                    && entity
                        .update(cx, |this, cx| {
                            if this.sync_session_active_control_set(
                                AgentBuiltinTool::Computer,
                                &initial_ids,
                            ) {
                                cx.notify();
                            }
                        })
                        .is_err()
                {
                    return;
                }
                loop {
                    let event = match events.recv().await {
                        Ok(event) => event,
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                            // Resync active control indicators from the service
                            // snapshot so a missed transition never leaves a
                            // stale icon in the sidebar.
                            tracing::debug!(
                                target: "vibex_computer",
                                skipped,
                                "the computer-use event stream lagged for the panel bridge"
                            );
                            let active_ids: Vec<String> = service
                                .active_agent_control_sessions()
                                .await
                                .into_iter()
                                .map(|id| id.as_str().to_string())
                                .collect();
                            if entity
                                .update(cx, |this, cx| {
                                    if this.sync_session_active_control_set(
                                        AgentBuiltinTool::Computer,
                                        &active_ids,
                                    ) {
                                        cx.notify();
                                    }
                                })
                                .is_err()
                            {
                                return;
                            }
                            continue;
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                    };
                    let update_result = match event {
                        ComputerServiceEvent::AgentSessionStarted {
                            session_id,
                            agent_session_id,
                        } => entity.update(cx, |this, cx| {
                            this.open_computer_panel_for_agent(
                                Some(session_id),
                                agent_session_id,
                                cx,
                            );
                        }),
                        ComputerServiceEvent::AgentControlChanged {
                            agent_session_id,
                            active,
                        } => entity.update(cx, |this, cx| {
                            if this.set_session_active_control(
                                agent_session_id.as_str(),
                                AgentBuiltinTool::Computer,
                                active,
                            ) {
                                cx.notify();
                            }
                        }),
                        _ => Ok(()),
                    };
                    if update_result.is_err() {
                        return;
                    }
                }
            },
        ));
    }

    /// Tracks which Agent sessions are actively driving the embedded browser.
    pub(in crate::app) fn start_browser_control_bridge(
        &mut self,
        runtime: Arc<DesktopRuntime>,
        cx: &mut Context<Self>,
    ) {
        self.browser_control_task = None;
        let service = runtime.browser().service().clone();
        let mut events = service.subscribe();
        self.browser_control_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let initial_ids: Vec<String> = service
                    .active_agent_control_sessions()
                    .await
                    .into_iter()
                    .map(|id| id.as_str().to_string())
                    .collect();
                if !initial_ids.is_empty()
                    && entity
                        .update(cx, |this, cx| {
                            if this.sync_session_active_control_set(
                                AgentBuiltinTool::Browser,
                                &initial_ids,
                            ) {
                                cx.notify();
                            }
                        })
                        .is_err()
                {
                    return;
                }
                loop {
                    match events.recv().await {
                        Ok(BrowserServiceEvent::AgentControlChanged {
                            agent_session_id,
                            active,
                        }) => {
                            if entity
                                .update(cx, |this, cx| {
                                    if this.set_session_active_control(
                                        agent_session_id.as_str(),
                                        AgentBuiltinTool::Browser,
                                        active,
                                    ) {
                                        cx.notify();
                                    }
                                })
                                .is_err()
                            {
                                return;
                            }
                        }
                        Ok(_) => {}
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            let active_ids: Vec<String> = service
                                .active_agent_control_sessions()
                                .await
                                .into_iter()
                                .map(|id| id.as_str().to_string())
                                .collect();
                            if entity
                                .update(cx, |this, cx| {
                                    if this.sync_session_active_control_set(
                                        AgentBuiltinTool::Browser,
                                        &active_ids,
                                    ) {
                                        cx.notify();
                                    }
                                })
                                .is_err()
                            {
                                return;
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                    }
                }
            },
        ));
    }

    /// Tracks which Agent sessions currently hold an active phone virtual-screen lease.
    pub(in crate::app) fn start_phone_control_bridge(
        &mut self,
        runtime: Arc<DesktopRuntime>,
        cx: &mut Context<Self>,
    ) {
        self.phone_control_task = None;
        let phone = runtime.phone();
        let initial_ids = phone.active_control_session_ids();
        self.sync_session_active_control_set(AgentBuiltinTool::Phone, &initial_ids);
        let mut revisions = phone.subscribe_leases();
        self.phone_control_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                while revisions.changed().await.is_ok() {
                    let active_ids = phone.active_control_session_ids();
                    if entity
                        .update(cx, |this, cx| {
                            if this.sync_session_active_control_set(
                                AgentBuiltinTool::Phone,
                                &active_ids,
                            ) {
                                cx.notify();
                            }
                        })
                        .is_err()
                    {
                        return;
                    }
                }
            },
        ));
    }

    /// Lightweight polling bridge tracking active Browser, Computer, and Phone
    /// Agent-control sessions while connected to a remote runtime.
    pub(in crate::app) fn start_remote_multimodal_control_bridges(
        &mut self,
        facade: BackendFacade,
        cx: &mut Context<Self>,
    ) {
        let caps = facade.capabilities();
        let authority_generation = self.authority_generation;
        if caps
            .browser
            .supports(vibex_backend::BackendOperation::BrowserSessionList)
        {
            let browser = facade.browser().clone();
            let tokio = gpui_tokio::Tokio::handle(cx);
            self.browser_control_task = Some(cx.spawn(
                async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                    loop {
                        let browser_call = browser.clone();
                        let active = tokio
                            .spawn(async move {
                                browser_call.active_browser_agent_control_sessions().await
                            })
                            .await;
                        if let Ok(Ok(ids)) = active {
                            let active_ids: Vec<String> =
                                ids.into_iter().map(|id| id.as_str().to_string()).collect();
                            let keep = entity
                                .update(cx, |this, cx| {
                                    if this.authority_generation != authority_generation {
                                        return false;
                                    }
                                    if this.sync_session_active_control_set(
                                        AgentBuiltinTool::Browser,
                                        &active_ids,
                                    ) {
                                        cx.notify();
                                    }
                                    true
                                })
                                .unwrap_or(false);
                            if !keep {
                                return;
                            }
                        }
                        cx.background_executor().timer(Duration::from_secs(3)).await;
                    }
                },
            ));
        }
        if caps
            .computer
            .supports(vibex_backend::BackendOperation::ComputerRead)
        {
            let computer = facade.computer().clone();
            let tokio = gpui_tokio::Tokio::handle(cx);
            self.computer_attention_task = Some(cx.spawn(
                async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                    loop {
                        let computer_call = computer.clone();
                        let active = tokio
                            .spawn(async move {
                                computer_call.active_computer_agent_control_sessions().await
                            })
                            .await;
                        if let Ok(Ok(ids)) = active {
                            let active_ids: Vec<String> =
                                ids.into_iter().map(|id| id.as_str().to_string()).collect();
                            let keep = entity
                                .update(cx, |this, cx| {
                                    if this.authority_generation != authority_generation {
                                        return false;
                                    }
                                    if this.sync_session_active_control_set(
                                        AgentBuiltinTool::Computer,
                                        &active_ids,
                                    ) {
                                        cx.notify();
                                    }
                                    true
                                })
                                .unwrap_or(false);
                            if !keep {
                                return;
                            }
                        }
                        cx.background_executor().timer(Duration::from_secs(3)).await;
                    }
                },
            ));
        }
        if caps
            .phone
            .supports(vibex_backend::BackendOperation::PhoneRead)
        {
            let phone = facade.phone().clone();
            let tokio = gpui_tokio::Tokio::handle(cx);
            self.phone_control_task = Some(cx.spawn(
                async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                    loop {
                        let phone_call = phone.clone();
                        let leases = tokio
                            .spawn(async move { phone_call.list_phone_active_leases().await })
                            .await;
                        if let Ok(Ok(leases)) = leases {
                            let mut seen = BTreeSet::new();
                            let mut active_ids = Vec::new();
                            for lease in leases {
                                if lease.control_state == vibex_core::PhoneControlState::UserStopped
                                {
                                    continue;
                                }
                                if seen.insert(lease.agent_session_id.clone()) {
                                    active_ids.push(lease.agent_session_id);
                                }
                            }
                            let keep = entity
                                .update(cx, |this, cx| {
                                    if this.authority_generation != authority_generation {
                                        return false;
                                    }
                                    if this.sync_session_active_control_set(
                                        AgentBuiltinTool::Phone,
                                        &active_ids,
                                    ) {
                                        cx.notify();
                                    }
                                    true
                                })
                                .unwrap_or(false);
                            if !keep {
                                return;
                            }
                        }
                        cx.background_executor().timer(Duration::from_secs(3)).await;
                    }
                },
            ));
        }
    }

    /// Reads the embedded runtime's published name off the UI thread.
    ///
    /// The name lives with the authority (a rename is durable), so it is read
    /// once when the runtime is installed rather than assumed from the config.
    pub(in crate::app) fn load_local_runtime_name(
        &mut self,
        runtime: Arc<DesktopRuntime>,
        cx: &mut Context<Self>,
    ) {
        let remote = runtime.management().remote();
        let runner = gpui_tokio::Tokio::spawn(cx, async move { remote.runtime_display_name() });
        self.local_runtime_name_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.local_runtime_name_task = None;
                    if let Ok(Ok(name)) = outcome {
                        let name = name.trim().to_string();
                        if !name.is_empty() && this.local_runtime_name.as_deref() != Some(&name) {
                            this.local_runtime_name = Some(name);
                            cx.notify();
                        }
                    }
                });
            },
        ));
    }

    /// Stops every workbench attachment to the embedded runtime but leaves the
    /// runtime running. Its terminals, database and Agent turns stay alive, so
    /// switching to a remote runtime does not destroy local work and switching
    /// back needs no boot.
    ///
    /// The sidebar bridge deliberately stays attached: the embedded runtime
    /// keeps serving its own paired devices, and the bridge now answers them
    /// from the parked embedded arrangement instead of the displayed one.
    pub(in crate::app) fn park_local_runtime(&mut self, cx: &mut Context<Self>) {
        self.home_owner_parked
            .store(true, std::sync::atomic::Ordering::Release);
        self.local_attached_watch_task = None;
        self.computer_attention_task = None;
        self.browser_control_task = None;
        self.phone_control_task = None;
        self.session_active_controls.clear();
        self.agent_poll_task = None;
        self.runtime_heartbeat_task = None;
        self.agent_load_task = None;
        self.agent_projection_task = None;
        self.update_status_task = None;
        self.agent_update.status_task = None;
        self.agent_update.action_task = None;
        self.agent_update.remote_settings = None;
        self.agent_update.remote_sync_task = None;
        self.remote_network_proxy = None;
        self.remote_network_proxy_task = None;
        self.plugin_advisory_task = None;
        self.agent_update.snapshot = AgentUpdateSummarySnapshot::default();
        self.agent_update.last_handled_notice_seq = 0;
        self.sync_update_panel(cx);
        self.event_task = None;
        // The sidebar bridge stays attached: it answers the embedded runtime's
        // own clients, and that runtime is still running. It reads the parked
        // embedded arrangement rather than the displayed one.
        self.backend = None;
        self.code_workbench
            .update(cx, |workbench, cx| workbench.clear_backend(cx));
        self.shared_workflow = None;
        self.shared_terminal = None;
        self.shared_management = None;
        self.management_view
            .update(cx, |management, cx| management.clear_runtime(cx));
        self.usage_view
            .update(cx, |usage, cx| usage.clear_backend(cx));
        self.forge_hub_view
            .update(cx, |hub, cx| hub.clear_backend(cx));
        self.workflow_flowchart_view
            .update(cx, |wf, cx| wf.set_backend(None, cx));
        self.reset_authority_state(cx);
    }

    pub(in crate::app) fn disconnect_local_attached(&mut self, cx: &mut Context<Self>) -> bool {
        self.local_attached_watch_task = None;
        let Some(attached) = self.local_attached.take() else {
            return false;
        };
        gpui_tokio::Tokio::handle(cx).spawn(async move {
            let _ = attached.backend.disconnect().await;
        });
        true
    }

    pub(in crate::app) fn install_home_owner_control(
        &mut self,
        runtime: Arc<DesktopRuntime>,
        cx: &mut Context<Self>,
    ) {
        self.home_owner_parked
            .store(false, std::sync::atomic::Ordering::Release);
        if self.home_owner_control.is_some() || self.home_owner_install_task.is_some() {
            return;
        }
        let Some(config) = self.config.clone() else {
            return;
        };
        let (yield_tx, yield_rx) = std::sync::mpsc::channel::<DesktopHomeYieldMessage>();
        let tokio_handle = gpui_tokio::Tokio::handle(cx);
        let hooks = Arc::new(DesktopHomeControlHooks {
            runtime: runtime.clone(),
            application_id: config.application_id.clone(),
            tokio_handle: tokio_handle.clone(),
            parked: self.home_owner_parked.clone(),
            yield_tx,
        });
        let control_config = HomeOwnerControlConfig {
            home_dir: config.home_dir.clone(),
            owner_kind: HomeOwnerKind::Desktop,
            application_id: config.application_id.clone(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            local_gateway: runtime.local_gateway_record(),
            supervisor: None,
        };
        // Binding the loopback control listener and flushing the owner metadata
        // file with `sync_all` are blocking OS operations; run them off the UI
        // thread so the startup loading surface stays responsive to input.
        let installer = tokio_handle
            .spawn_blocking(move || HomeOwnerControlHandle::install(control_config, hooks));
        let install_runtime = runtime.clone();
        self.home_owner_install_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = installer.await;
                let _ = entity.update(cx, |this, cx| {
                    this.home_owner_install_task = None;
                    let still_active_runtime = this
                        .runtime
                        .as_ref()
                        .is_some_and(|current| Arc::ptr_eq(current, &install_runtime));
                    match outcome {
                        Ok(Ok(handle)) => {
                            if !still_active_runtime || this.home_owner_control.is_some() {
                                let _ = std::thread::Builder::new()
                                    .name("vibex-home-owner-drop".to_string())
                                    .spawn(move || drop(handle));
                                return;
                            }
                            install_runtime
                                .set_home_owner_gateway_publisher(Some(handle.gateway_publisher()));
                            this.home_owner_control = Some(handle);
                            this.home_yield_task = Some(cx.spawn(
                                async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                                    let received = cx
                                        .background_executor()
                                        .spawn(async move { yield_rx.recv().ok() })
                                        .await;
                                    if let Some((requester, ack_tx)) = received {
                                        let _ = entity.update(cx, |this, cx| {
                                            this.handle_home_yield_request(requester, ack_tx, cx);
                                        });
                                    }
                                },
                            ));
                        }
                        Ok(Err(error)) => {
                            tracing::warn!(
                                target: "vibex_desktop",
                                error_code = %error.code,
                                error_message = %error.message,
                                "Could not start cooperative home-owner control channel"
                            );
                        }
                        Err(error) => {
                            tracing::warn!(
                                target: "vibex_desktop",
                                error = %error,
                                "Cooperative home-owner control setup task failed"
                            );
                        }
                    }
                });
            },
        ));
    }

    pub(in crate::app) fn handle_home_yield_request(
        &mut self,
        requester: String,
        ack_tx: std::sync::mpsc::SyncSender<()>,
        cx: &mut Context<Self>,
    ) {
        let prev_instance_id = self
            .home_owner_control
            .as_ref()
            .map(|handle| handle.instance_id().to_string());
        let control_handle = self.home_owner_control.take();
        self.home_owner_install_task = None;
        self.home_yield_task = None;
        let was_parked = !self.runtime_registry.is_local_active();
        if !was_parked {
            self.runtime_status = RuntimeStatus::Yielded {
                requester: requester.clone(),
                awaiting_successor: true,
                detail: locale::text(
                    "Handed over this Vibex home. Waiting for the new host to start so desktop can re-attach as a local client.",
                    "已让出当前 Vibex 目录控制权，正在等待新实例就绪并自动以本地客户端身份附着。",
                    "已讓出目前 Vibex 目錄控制權，正在等待新實例就緒並自動以本機用戶端身分附著。",
                )
                .to_string(),
                error: None,
            };
            self.park_local_runtime(cx);
        }
        self.retire_local_runtime(cx);
        let pending_shutdown = self.runtime_shutdown_done.take();
        let home_dir = self.config.as_ref().map(|config| config.home_dir.clone());
        let tokio_handle = gpui_tokio::Tokio::handle(cx);
        let waiter = gpui_tokio::Tokio::spawn(cx, async move {
            if let Some(pending) = pending_shutdown {
                let _ = tokio::time::timeout(RUNTIME_RETIRE_WAIT, pending).await;
            }
            // Acknowledge yield only after `.vibex-runtime.lock` is released.
            let _ = ack_tx.send(());
            // Allow the loopback control socket to flush its JSON reply before
            // tearing down the control listener thread.
            tokio::time::sleep(Duration::from_millis(80)).await;
            let _ = tokio_handle
                .spawn_blocking(move || {
                    drop(control_handle);
                })
                .await;
            if was_parked {
                return None;
            }
            let home_dir = home_dir?;
            tokio_handle
                .spawn_blocking(move || {
                    wait_for_successor_owner(
                        &home_dir,
                        prev_instance_id.as_deref(),
                        Duration::from_secs(15),
                    )
                })
                .await
                .ok()
                .flatten()
        });
        if !was_parked {
            let boot_generation = self.bump_boot_generation();
            self.boot_task = Some(cx.spawn(
                async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                    let successor = waiter.await.ok().flatten();
                    let _ = entity.update(cx, |this, cx| {
                        if this.boot_generation != boot_generation
                            || !matches!(this.runtime_status, RuntimeStatus::Yielded { .. })
                        {
                            return;
                        }
                        if let Some(record) = successor {
                            this.attach_to_local_home_owner(
                                Some(record.owner_kind),
                                record.local_gateway,
                                cx,
                            );
                        } else {
                            this.runtime_status = RuntimeStatus::Yielded {
                                requester,
                                awaiting_successor: false,
                                detail: locale::text(
                                    "The new host did not publish a local gateway within 15 seconds. You can try attaching again or reclaim local desktop ownership.",
                                    "新实例未在 15 秒内就绪。你可以稍后重新尝试附着，或直接接回本地桌面控制权。",
                                    "新實例未在 15 秒內就緒。你可以稍後重新嘗試附著，或直接接回本機桌面控制權。",
                                )
                                .to_string(),
                                error: None,
                            };
                            cx.notify();
                        }
                    });
                },
            ));
        } else {
            self.retired_runtime_shutdowns
                .push(cx.spawn(async move |_, _| {
                    let _ = waiter.await;
                }));
        }
        cx.notify();
    }

    pub(in crate::app) fn attach_to_local_home_owner(
        &mut self,
        owner_kind: Option<HomeOwnerKind>,
        local_gateway: Option<HomeLocalGatewayRecord>,
        cx: &mut Context<Self>,
    ) {
        let Some(config) = self.config.clone() else {
            return;
        };
        match &mut self.runtime_status {
            RuntimeStatus::HomeLocked {
                action_pending,
                action_error,
                ..
            } => {
                *action_pending = true;
                *action_error = None;
            }
            RuntimeStatus::Yielded {
                awaiting_successor,
                error,
                ..
            } => {
                *awaiting_successor = true;
                *error = None;
            }
            _ => {
                self.runtime_status = RuntimeStatus::Starting;
            }
        }
        self.runtime_note = Some(
            locale::text(
                "Attaching to the running local Vibex host…",
                "正在以本地客户端身份附着到运行中的 Vibex 实例…",
                "正在以本機用戶端身分附著到執行中的 Vibex 實例…",
            )
            .to_string(),
        );
        cx.notify();
        let home_dir = config.home_dir.clone();
        let database_path = config.database_path.clone();
        let ui_path = ui_state_path(&home_dir);
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let attached = bootstrap_local_desktop_attachment(
                &home_dir,
                &database_path,
                owner_kind,
                local_gateway,
            )
            .await?;
            let loaded_state = UiStateStore::new(ui_path.clone())
                .load_or_default(unix_timestamp_ms())
                .ok()
                .map(|load| load.state);
            Ok::<_, vibex_core::VibexError>((attached, loaded_state, ui_path))
        });
        let boot_generation = self.bump_boot_generation();
        self.boot_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    if this.boot_generation != boot_generation {
                        if let Ok(Ok((attached, _, _))) = outcome {
                            gpui_tokio::Tokio::handle(cx).spawn(async move {
                                let _ = attached.backend.disconnect().await;
                            });
                        }
                        return;
                    }
                    match outcome {
                        Ok(Ok((attached, loaded_state, ui_path))) => {
                            // Detach any active authority/workspace before restoring
                            // persisted UI state so `CodeWorkbench::restore_persisted_state`
                            // always runs with no runtime workspace attached.
                            this.disconnect_remote_client(cx);
                            this.park_local_runtime(cx);
                            if let Some(state) = loaded_state {
                                this.ui_writer = Some(ThrottledUiStateWriter::new(
                                    UiStateStore::new(ui_path),
                                    200,
                                ));
                                this.apply_loaded_ui_state(state, cx);
                                crate::system_tray::update_locale(this.resolved_locale(), cx);
                            }
                            this.install_local_attached_runtime(attached, cx);
                        }
                        Ok(Err(error)) => {
                            this.runtime_note = None;
                            let detail = format!("{}: {}", error.code, error.message);
                            match &mut this.runtime_status {
                                RuntimeStatus::HomeLocked {
                                    action_pending,
                                    action_error,
                                    ..
                                } => {
                                    *action_pending = false;
                                    *action_error = Some(detail);
                                }
                                RuntimeStatus::Yielded {
                                    awaiting_successor,
                                    error,
                                    ..
                                } => {
                                    *awaiting_successor = false;
                                    *error = Some(detail);
                                }
                                _ => {
                                    this.runtime_status = RuntimeStatus::Failed {
                                        code: error.code,
                                        message: error.message,
                                    };
                                }
                            }
                        }
                        Err(error) => {
                            this.runtime_note = None;
                            match &mut this.runtime_status {
                                RuntimeStatus::HomeLocked {
                                    action_pending,
                                    action_error,
                                    ..
                                } => {
                                    *action_pending = false;
                                    *action_error = Some(error.to_string());
                                }
                                RuntimeStatus::Yielded {
                                    awaiting_successor,
                                    error: err_slot,
                                    ..
                                } => {
                                    *awaiting_successor = false;
                                    *err_slot = Some(error.to_string());
                                }
                                _ => {
                                    this.runtime_status = RuntimeStatus::Failed {
                                        code: "local_home_attach_task_failed".to_string(),
                                        message: error.to_string(),
                                    };
                                }
                            }
                        }
                    }
                    cx.notify();
                });
            },
        ));
    }

    pub(in crate::app) fn install_local_attached_runtime(
        &mut self,
        attached: LocalAttachedRuntime,
        cx: &mut Context<Self>,
    ) {
        self.bump_boot_generation();
        self.boot_task = None;
        self.disconnect_remote_client(cx);
        self.disconnect_local_attached(cx);
        self.plugin_slots.clear_all_for_authority_switch(cx);
        self.timeline_inline_attachment_detail_failed.clear();
        let backend = attached.backend.clone();
        let facade = attached.facade.clone();
        let owner_kind = attached.owner_kind;
        self.local_attached = Some(attached);
        self.activate_sidebar_authority(SidebarUiState::LOCAL_AUTHORITY, cx);
        self.shared_workflow = Some(AgentFileGitController::from_facade(&facade));
        self.shared_terminal = Some(TerminalWorkflowController::new(
            facade.terminal().clone(),
            TerminalWorkflowCapabilities::from_backend(&facade.capabilities()),
        ));
        self.shared_management = Some(ManagementWorkflowController::new(
            facade.management().clone(),
            facade.device().clone(),
            ManagementWorkflowCapabilities::from_backend(&facade.capabilities()),
        ));
        self.sync_usage_view_backends(cx);
        self.forge_hub_view
            .update(cx, |hub, cx| hub.set_backend(Arc::new(facade.clone()), cx));
        self.workflow_flowchart_view
            .update(cx, |wf, cx| wf.set_backend(Some(facade.clone()), cx));
        let tokio_runtime = gpui_tokio::Tokio::handle(cx);
        self.computer_tokio = Some(tokio_runtime.clone());
        let remote_terminal_transport = crate::code_workbench::remote_terminal_surface_transport(
            facade.terminal().clone(),
            tokio_runtime.clone(),
        );
        let remote_browser_live = facade
            .capabilities()
            .browser
            .supports(vibex_backend::BackendOperation::BrowserFrameSubscribe);
        let remote_browser_transport = crate::code_workbench::remote_browser_surface_transport(
            facade.browser().clone(),
            tokio_runtime.clone(),
            remote_browser_live,
        );
        let remote_ui_browser_transport = self.ensure_remote_ui_browser_transport(tokio_runtime);
        self.new_session_workspace
            .clear(RequestId::new().to_string(), PathBuf::new());
        self.code_workbench.update(cx, |workbench, cx| {
            workbench.set_authority_key(Some(SidebarUiState::LOCAL_AUTHORITY.to_string()));
            workbench.set_local_authority(false, cx);
            workbench.set_backend(facade.clone(), cx);
            workbench.set_terminal_transport(Some(remote_terminal_transport), cx);
            workbench.set_browser_transport(
                Some(crate::code_workbench::BrowserSurfaceTransport::transport(
                    &remote_browser_transport,
                )),
                cx,
            );
            workbench.set_ui_surface_browser_transport(remote_ui_browser_transport, cx);
        });
        self.management_view.update(cx, |management, cx| {
            management.set_authority_storage_key(None);
            management.set_backend(facade.clone(), cx);
        });
        // Local microphone speech-to-text stays available while attached to a
        // local home owner too.
        let _ = self.ensure_local_speech_service(cx);
        self.sync_agent_tool_state(cx);
        self.backend = Some(facade);
        let restored_local =
            self.restore_authority_workbench_state(SidebarUiState::LOCAL_AUTHORITY, cx);
        self.runtime_status = RuntimeStatus::Ready;
        self.runtime_note = Some(format!(
            "{} · {}",
            locale::text("Attached locally", "已本地附着", "已本機附著"),
            home_owner_kind_display_label(Some(owner_kind.as_str())),
        ));
        self.mark_runtime_active(LOCAL_RUNTIME_ID, cx);
        self.sync_bots_from_backend(cx);
        self.attach_remote_event_stream(backend, cx);
        self.refresh_plugin_slots(cx);
        self.load_agent_overview(cx);
        if restored_local {
            if let Some(session_id) = self.selected_session_id.clone() {
                self.select_session(session_id, cx);
            } else if self.new_session_open {
                self.sync_code_workbench_for_new_session(cx);
            }
        }
        self.reset_settings_for_authority_switch(cx);
        self.finish_startup_loading(cx);

        // Watch for the external local owner exiting cleanly; once it drops the
        // home lock and the loopback connection goes down, automatically
        // reclaim embedded local ownership.
        if let Some(home_dir) = self.config.as_ref().map(|config| config.home_dir.clone()) {
            self.local_attached_watch_task = Some(cx.spawn(
                async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                    loop {
                        cx.background_executor().timer(Duration::from_secs(3)).await;
                        let should_probe = entity
                            .read_with(cx, |this, _| {
                                this.local_attached.as_ref().is_some_and(|attached| {
                                    this.runtime_registry.is_local_active()
                                        && !matches!(
                                            attached.backend.connection_state().state,
                                            RemoteConnectionState::Online
                                                | RemoteConnectionState::Degraded
                                        )
                                })
                            })
                            .unwrap_or(false);
                        if !should_probe {
                            let still_attached = entity
                                .read_with(cx, |this, _| this.local_attached.is_some())
                                .unwrap_or(false);
                            if !still_attached {
                                break;
                            }
                            continue;
                        }
                        let probe_home = home_dir.clone();
                        let lock_free = cx
                            .background_executor()
                            .spawn(async move { home_lock_is_free(&probe_home) })
                            .await;
                        if lock_free {
                            let _ = entity.update(cx, |this, cx| {
                                if this.local_attached.is_some()
                                    && this.runtime_registry.is_local_active()
                                {
                                    this.disconnect_local_attached(cx);
                                    this.boot_local_runtime(cx);
                                }
                            });
                            break;
                        }
                    }
                },
            ));
        }
        cx.notify();
    }

    pub(in crate::app) fn take_over_local_home_from_ui(
        &mut self,
        force: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(home_dir) = self.config.as_ref().map(|config| config.home_dir.clone()) else {
            return;
        };
        let from_runtime_manager = matches!(self.runtime_status, RuntimeStatus::Ready);
        match &mut self.runtime_status {
            RuntimeStatus::HomeLocked {
                action_pending,
                action_error,
                ..
            } => {
                *action_pending = true;
                *action_error = None;
            }
            RuntimeStatus::Yielded {
                awaiting_successor,
                error,
                ..
            } => {
                *awaiting_successor = true;
                *error = None;
            }
            _ => {}
        }
        self.runtime_note = Some(
            locale::text(
                "Requesting local Vibex home handover…",
                "正在请求接管本地 Vibex 目录控制权…",
                "正在請求接管本機 Vibex 目錄控制權…",
            )
            .to_string(),
        );
        cx.notify();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            tokio::task::spawn_blocking(move || {
                take_over_local_home(&home_dir, "vibex-desktop", force, Duration::from_secs(15))
            })
            .await
            .map_err(|error| {
                vibex_core::VibexError::process(
                    "local_home_takeover_task_failed",
                    error.to_string(),
                )
            })?
        });
        let boot_generation = self.bump_boot_generation();
        self.boot_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    if this.boot_generation != boot_generation {
                        return;
                    }
                    match outcome {
                        Ok(Ok(())) => {
                            this.disconnect_local_attached(cx);
                            this.boot_local_runtime(cx);
                        }
                        Ok(Err(error)) => {
                            this.runtime_note = None;
                            let detail = format!("{}: {}", error.code, error.message);
                            if from_runtime_manager {
                                this.queue_settings_operation_notice(
                                    SettingsOperationNotice::error(detail),
                                    cx,
                                );
                            } else {
                                match &mut this.runtime_status {
                                    RuntimeStatus::HomeLocked {
                                        action_pending,
                                        action_error,
                                        ..
                                    } => {
                                        *action_pending = false;
                                        *action_error = Some(detail);
                                    }
                                    RuntimeStatus::Yielded {
                                        awaiting_successor,
                                        error: err_slot,
                                        ..
                                    } => {
                                        *awaiting_successor = false;
                                        *err_slot = Some(detail);
                                    }
                                    _ => {
                                        this.runtime_status = RuntimeStatus::Failed {
                                            code: error.code,
                                            message: error.message,
                                        };
                                    }
                                }
                            }
                        }
                        Err(error) => {
                            this.runtime_note = None;
                            if from_runtime_manager {
                                this.queue_settings_operation_notice(
                                    SettingsOperationNotice::error(error.to_string()),
                                    cx,
                                );
                            } else if let RuntimeStatus::HomeLocked {
                                action_pending,
                                action_error,
                                ..
                            } = &mut this.runtime_status
                            {
                                *action_pending = false;
                                *action_error = Some(error.to_string());
                            }
                        }
                    }
                    cx.notify();
                });
            },
        ));
    }

    /// True when the workbench is driving another runtime over the remote
    /// transport — either a paired remote host (`remote_client`) or a local
    /// same-machine owner (`local_attached`).
    pub(in crate::app) fn has_remote_authority(&self) -> bool {
        self.remote_client.is_some() || self.local_attached.is_some()
    }

    /// The embedded runtime, but only while it is the authority on screen.
    ///
    /// Switching to a remote runtime *parks* the embedded one instead of
    /// shutting it down, so `self.runtime` stays `Some` for the whole remote
    /// session. Every Agent read and write that keys off it therefore has to ask
    /// this instead of the field: the parked runtime never saw a session the
    /// remote authority owns, and answering such a read from it fails with
    /// `session_not_found` while the page still holds that session's timeline.
    /// `None` means "use `self.backend`", which is the installed authority.
    pub(in crate::app) fn local_authority(&self) -> Option<Arc<DesktopRuntime>> {
        if self.remote_client.is_some() {
            return None;
        }
        self.runtime.clone()
    }

    /// Detaches the installed focal remote client. If the runtime is not
    /// retained online in `runtime_pool`, closes its WebSocket transport
    /// cleanly so the remote gateway releases the connection slot immediately.
    pub(in crate::app) fn disconnect_remote_client(&mut self, cx: &mut Context<Self>) -> bool {
        if self.remote_client.is_none() {
            return false;
        }
        self.release_remote_composer_queue_edit_holds(cx);
        let Some(client) = self.remote_client.take() else {
            return false;
        };
        self.remote_reads.route = None;
        if !self.runtime_pool.has_online_client(&client.runtime_id) {
            self.sidebar_store.disconnect_runtime(&client.runtime_id);
            gpui_tokio::Tokio::handle(cx).spawn(async move {
                let _ = client.backend.disconnect().await;
            });
        }
        true
    }

    /// Makes the embedded runtime authoritative again. A parked runtime is
    /// reused as-is; only a shell that never started one pays for a boot.
    pub(in crate::app) fn activate_local_runtime(&mut self, cx: &mut Context<Self>) {
        if self.runtime_registry.active_runtime_id() != LOCAL_RUNTIME_ID {
            self.capture_outgoing_focal_bot_mirror();
        }
        if self.runtime_registry.active_runtime_id() != LOCAL_RUNTIME_ID
            && self.sessions_loaded
            && (!self.workspaces.is_empty() || !self.sessions.is_empty())
        {
            let outgoing_snapshot = self.snapshot_focal_sidebar_mirror();
            self.sidebar_mirrors.upsert(outgoing_snapshot);
        }
        self.local_sidebar_pump_task = None;
        let leaving_remote = self.disconnect_remote_client(cx)
            || self.ui_state.sidebar.active_authority() != SidebarUiState::LOCAL_AUTHORITY;
        if leaving_remote {
            self.event_task = None;
            self.agent_poll_task = None;
            self.runtime_heartbeat_task = None;
            self.agent_load_task = None;
            self.agent_projection_task = None;
            self.code_workbench
                .update(cx, |workbench, cx| workbench.clear_backend(cx));
            self.management_view
                .update(cx, |management, cx| management.clear_runtime(cx));
            self.usage_view
                .update(cx, |usage, cx| usage.clear_backend(cx));
            let repo_hub_default_tab =
                repo_hub_tab_from_default(self.ui_state.workbench.repo_hub_default_tab);
            let repo_hub_workspace_id = self
                .ui_state
                .workbench
                .repo_hub_workspace_id
                .as_deref()
                .and_then(|id| vibex_core::WorkspaceId::parse(id).ok());
            let repo_hub_state = self.ui_state.workbench.repo_hub.clone();
            self.forge_hub_view.update(cx, |hub, cx| {
                hub.clear_backend(cx);
                hub.restore_persisted_state(
                    repo_hub_default_tab,
                    repo_hub_workspace_id,
                    repo_hub_state,
                    true,
                    cx,
                );
            });
            self.workflow_flowchart_view
                .update(cx, |wf, cx| wf.set_backend(None, cx));
            self.reset_authority_state(cx);
        }
        self.activate_sidebar_authority(SidebarUiState::LOCAL_AUTHORITY, cx);
        self.code_workbench.update(cx, |workbench, _| {
            workbench.set_authority_key(Some(SidebarUiState::LOCAL_AUTHORITY.to_string()));
        });
        if leaving_remote
            && !self.restore_authority_new_session_state(
                SidebarUiState::LOCAL_AUTHORITY,
                LOCAL_RUNTIME_ID,
            )
        {
            self.new_session_workspace_needs_inferred_target = true;
        }
        self.mark_runtime_active(LOCAL_RUNTIME_ID, cx);
        match self.runtime.clone() {
            Some(runtime) => self.install_local_runtime(runtime, cx),
            None => {
                if let Some(attached) = self.local_attached.take() {
                    if matches!(
                        attached.backend.connection_state().state,
                        RemoteConnectionState::Revoked | RemoteConnectionState::Incompatible
                    ) {
                        gpui_tokio::Tokio::handle(cx).spawn(async move {
                            let _ = attached.backend.disconnect().await;
                        });
                        self.boot_local_runtime(cx);
                    } else {
                        self.install_local_attached_runtime(attached, cx);
                    }
                } else {
                    self.boot_local_runtime(cx);
                }
            }
        }
    }

    /// Clears authority-scoped UI caches so switching between local and remote
    /// runtimes never mixes sessions, workspaces, catalogs, or local-only
    /// computer state across authorities.
    pub(in crate::app) fn reset_authority_state(&mut self, cx: &mut Context<Self>) {
        let active_authority = self.ui_state.sidebar.active_authority().to_string();
        if let Some(previous_layout_owner) = self.workspace_layout_owner.take() {
            let layout = self.current_workspace_layout();
            if !layout.is_empty() {
                self.ui_state
                    .workspace_layouts
                    .insert(previous_layout_owner, layout);
            }
        }
        self.apply_workspace_layout(WorkspaceLayoutState::default(), cx);
        self.cache_active_authority_new_session_state(&active_authority);
        self.cache_active_authority_workbench_state(&active_authority, cx);
        self.remote_deferred_housekeeping_task = None;
        self.remote_composer_command_cache.clear();
        self.remote_session_search_task = None;
        self.remote_session_search_hits.clear();
        self.remote_session_search_query = None;
        // Invalidate and cancel every in-flight authority-scoped read before
        // switching sidebar arrangements: a slow `workspace_context_task` or
        // `agent_overview_task` from the authority we are leaving must never
        // overwrite `workspaces` and reconcile the destination authority's
        // sidebar order and folders against foreign project ids.
        self.agent_overview_generation = self.agent_overview_generation.wrapping_add(1);
        self.agent_overview_task = None;
        self.remote_reads.reset_authority();
        self.workspace_context_generation = self.workspace_context_generation.wrapping_add(1);
        self.workspace_context_task = None;
        self.agent_catalog_generation = self.agent_catalog_generation.wrapping_add(1);
        self.agent_catalog_task = None;
        self.agent_catalog_retry_pending = false;
        self.agent_catalog_retry_task = None;
        self.agent_action_pending = false;
        self.agent_action_task = None;
        self.pending_initial_turn_interrupts.clear();
        self.pending_initial_turn_interrupt_locks.clear();
        self.native_steering_supported_session_ids.clear();
        self.native_steering_unsupported_session_ids.clear();
        self.native_steering_probed_generations.clear();
        self.in_flight_native_steer_message_ids.clear();
        self.in_flight_interrupt_sessions.clear();
        self.runtime_authentication_generation =
            self.runtime_authentication_generation.wrapping_add(1);
        self.runtime_authentication_task = None;
        self.runtime_authentication_handoff_task = None;
        self.runtime_authentication_callback_bridge = None;
        self.delegated_tree_generation = self.delegated_tree_generation.wrapping_add(1);
        self.delegated_refresh_task = None;
        self.worktree_assistance_task = None;
        self.worktree_assistance_operation_id = None;
        self.session_search_index_task = None;
        self.session_search_index.clear();
        self.session_search_index_loading = false;
        self.session_search_generation = self.session_search_generation.wrapping_add(1);
        self.session_search_scan_generation = self.session_search_scan_generation.wrapping_add(1);
        self.session_search_scan_task = None;
        self.remote_session_search_task = None;
        self.session_search_results = Rc::new(Vec::new());
        self.session_search_results_query = None;
        self.pending_sidebar_locate_selected = false;
        self.new_session_eligibility_task = None;
        self.computer_runtime = None;
        self.computer_tokio = None;
        self.session_active_controls.clear();
        self.computer_panel_open_task = None;
        self.phone_panel.open_task = None;
        self.bot_live_pill_open_task = None;
        if let Some(handle) = self.bot_live_pill_window.take() {
            defer_window_removal(handle, cx);
        }
        self.bot_live_overlay_open_task = None;
        if let Some(handle) = self.bot_live_overlay_window.take() {
            defer_window_removal(handle, cx);
        }
        self.bot_shell.active_live_copilot = None;
        self.bot_shell.returning_live_bot_id = None;
        if let Some(handle) = self.computer_panel_window.take() {
            defer_window_removal(handle, cx);
        }
        self.computer_panel_open_mode = None;
        self.phone_panel.open_mode = None;
        self.computer_panel_embedded = None;
        self.computer_panel_active = false;
        self.drop_embedded_phone_panel(true);
        self.plugin_slots.clear_all_for_authority_switch(cx);
        self.sync_code_workbench_plugin_extensions(cx);
        self.sessions.clear();
        self.delegated_sessions.clear();
        self.side_chat_sessions_by_id.clear();
        self.discovered_side_chat_parents.clear();
        self.remote_side_chat_session_ids.clear();
        self.side_chat_pane_views.clear();
        self.secondary_session_companions.clear();
        self.composer_runtime_menu_open = false;
        self.composer_runtime_menu_session_id = None;
        self.selection_menu.close(true);
        self.selection_menu_settle_task = None;
        self.translation_state = crate::translation::ConversationTranslationState::default();
        self.translation_leave_task = None;
        self.notify_selection_translation_overlay(cx);
        self.workspaces.clear();
        self.sessions_loaded = false;
        self.selected_session_id = None;
        // The ad-hoc split holds the previous authority's sessions. It stays
        // saved under that authority and comes back when its sessions do.
        self.park_ad_hoc_pane_layout();
        self.new_session_pane_target = None;
        self.pending_new_session = None;
        self.pending_remote_new_session_filings.clear();
        self.park_active_optimistic_submissions(&active_authority);
        self.authority_generation = self.authority_generation.wrapping_add(1);
        self.clear_live_theme_authoring(false, cx);
        // Per-runtime sidebar mutation queues and tasks live in `sidebar_store`
        // and survive focal workbench switches so edits on an online runtime
        // finish draining even if the user immediately focuses another machine.
        self.new_session_instance_menu_open = false;
        self.pending_new_session_workspace_setup = None;
        self.pending_new_session_folder_setup = None;
        self.pending_new_session_group_setup = None;
        self.pending_new_session_open_project_menu = false;
        self.new_session_workspace_needs_inferred_target = false;
        if !self.new_session_open
            && self.new_session_attachments.is_empty()
            && self.new_session_input.read(cx).value().trim().is_empty()
        {
            self.new_session_draft_initialized = false;
        }
        self.new_session_agent_id = None;
        self.new_session_runtime_selection = None;
        self.new_session_runtime_selection_provisional = false;
        self.new_session_folder_id = None;
        self.new_session_group_id = None;
        self.new_session_eligibility_error = None;
        self.new_session_workspace.clear(
            RequestId::new().to_string(),
            if self.remote_client.is_some() {
                PathBuf::new()
            } else {
                self.config
                    .as_ref()
                    .map(|config| config.home_dir.clone())
                    .unwrap_or_default()
            },
        );
        self.workspace_contexts.clear();
        self.runtime_catalog = None;
        self.runtime_catalog_is_provisional = false;
        self.runtime_cascade_projection.clear();
        self.runtime_provider_profiles.clear();
        self.optimistic_runtime_selections.clear();
        self.deleted_session_ids.clear();
        self.optimistically_removed_session_ids.clear();
        self.optimistically_archived_session_ids.clear();
        self.pending_session_deletion_ids.clear();
        self.pending_session_archive_ids.clear();
        self.pending_session_restore_ids.clear();
        self.archived_sessions = None;
        self.archived_sessions_total_count = 0;
        self.archived_sessions_has_more = false;
        self.archived_sessions_loading = false;
        self.archived_sessions_loading_more = false;
        self.archived_sessions_error = None;
        self.archive_undo_notice = None;
        self.session_turn_generations.clear();
        self.park_active_unread_state(&active_authority);
        self.pending_user_request_ids.clear();
        self.pending_runtime_mode_notices.clear();
        self.notified_config_degradations.clear();
        self.notified_timeline_sequences.clear();
        self.turn_stall_watches.clear();
        let retired_views: Vec<SessionView> = std::mem::take(&mut self.session_views)
            .into_values()
            .collect();
        for mut view in retired_views {
            self.release_session_view_image_resources(&mut view, Some(cx));
        }
        self.session_view_lru.clear();
        self.view_session_id = None;
        // Never carry a session's textarea across an authority reset without
        // its subscription: each session creates and subscribes its own
        // `TextareaState` on demand in `ensure_composer_input` and restores
        // any unsent text from `self.composer_drafts`.
        let fresh_view = SessionView::new(self.ui_state.session.content_width);
        let mut previous_view = std::mem::replace(&mut self.view, fresh_view);
        self.release_session_view_image_resources(&mut previous_view, Some(cx));
        let child_retired = self.child_agent_thumbnail_cache.clear();
        self.retire_render_images(child_retired);
        self.session_terminal_surfaces.clear();
        self.active_session_terminal_ids.clear();
        self.session_terminal_view = None;
        self.session_terminal_error = None;
        self.session_group_pane_views.clear();
        self.composer_views.clear();
        self.timeline_surface_views.clear();
        self.turn_preview_rail_views.clear();
        self.child_agent_timelines.clear();
        self.child_agent_tabs.clear();
        self.child_agent_active_tab = None;
        self.agent_snapshots.clear();
        self.agent_subscription_quotas.clear();
        self.agent_quota_loading.clear();
        self.agent_auth_contexts.clear();
        self.agent_auth_contexts_loading = false;
        self.invalidate_sidebar_projection_cache();
        self.bot_shell.reset_for_backend_switch();
    }

    /// Snapshots the outgoing authority's loaded sessions, scroll position,
    /// recent `SessionView`s, and search index so returning to this authority
    /// paints immediately on frame 0 without blanking or refetching history.
    pub(in crate::app) fn cache_active_authority_workbench_state(
        &mut self,
        authority: &str,
        cx: &mut Context<Self>,
    ) {
        if !self.sessions_loaded && self.sessions.is_empty() && self.session_views.is_empty() {
            return;
        }
        let mut parked_views = std::mem::take(&mut self.session_views);
        let mut parked_lru = std::mem::take(&mut self.session_view_lru);
        while parked_views.len() > AUTHORITY_PARKED_SESSION_VIEW_LIMIT {
            let evict_key = parked_lru
                .pop_front()
                .or_else(|| parked_views.keys().next().cloned());
            let Some(key) = evict_key else {
                break;
            };
            if let Some(mut evicted) = parked_views.remove(&key) {
                self.release_session_view_image_resources(&mut evicted, Some(cx));
            }
        }
        for view in parked_views.values_mut() {
            view.timeline.mark_lagged();
            view.composer_input = None;
            view.composer_subscription = None;
        }
        self.remember_composer_draft(cx);
        let active_view = if self.view_session_id.is_some() {
            let fresh = SessionView::new(self.ui_state.session.content_width);
            let mut parked_active = std::mem::replace(&mut self.view, fresh);
            parked_active.timeline.mark_lagged();
            parked_active.composer_input = None;
            parked_active.composer_subscription = None;
            Some(parked_active)
        } else {
            None
        };
        let state = CachedAuthorityWorkbenchState {
            sessions: std::mem::take(&mut self.sessions),
            workspaces: std::mem::take(&mut self.workspaces),
            workspace_contexts: std::mem::take(&mut self.workspace_contexts),
            selected_session_id: self.selected_session_id.clone(),
            view_session_id: self.view_session_id.clone(),
            active_view,
            session_views: parked_views,
            session_view_lru: parked_lru,
            session_search_index: std::mem::take(&mut self.session_search_index),
        };
        if let Some(mut old) = self
            .authority_workbench_caches
            .insert(authority.to_string(), state)
        {
            if let Some(mut view) = old.active_view.take() {
                self.release_session_view_image_resources(&mut view, Some(cx));
            }
            for mut view in old.session_views.into_values() {
                self.release_session_view_image_resources(&mut view, Some(cx));
            }
        }
        self.authority_workbench_cache_lru
            .retain(|key| key != authority);
        self.authority_workbench_cache_lru
            .push_back(authority.to_string());
        while self.authority_workbench_caches.len() > AUTHORITY_WORKBENCH_CACHE_LIMIT {
            let Some(evict_authority) = self.authority_workbench_cache_lru.pop_front() else {
                break;
            };
            if let Some(mut old) = self.authority_workbench_caches.remove(&evict_authority) {
                if let Some(mut view) = old.active_view.take() {
                    self.release_session_view_image_resources(&mut view, Some(cx));
                }
                for mut view in old.session_views.into_values() {
                    self.release_session_view_image_resources(&mut view, Some(cx));
                }
            }
        }
    }

    /// Restores the incoming authority's parked workbench state immediately on
    /// switch-back so timelines, scroll positions, and search indices paint
    /// without waiting for the network overview round-trip.
    pub(in crate::app) fn restore_authority_workbench_state(
        &mut self,
        authority: &str,
        _cx: &mut Context<Self>,
    ) -> bool {
        let Some(cached) = self.authority_workbench_caches.remove(authority) else {
            return false;
        };
        self.authority_workbench_cache_lru
            .retain(|key| key != authority);
        self.sessions = cached.sessions;
        self.workspaces = cached.workspaces;
        self.workspace_contexts = cached.workspace_contexts;
        self.session_search_index = cached.session_search_index;
        self.session_views = cached.session_views;
        self.session_view_lru = cached.session_view_lru;
        self.sessions_loaded = !self.sessions.is_empty() || !self.workspaces.is_empty();
        if let Some(mut restored_view) = cached.active_view {
            // Never transplant another authority's textarea or dropped
            // subscription onto the restored view: `ensure_composer_input`
            // creates and subscribes a fresh textarea bound to the restored
            // session id and hydrates its unsent draft from `composer_drafts`.
            restored_view.composer_input = None;
            restored_view.composer_subscription = None;
            self.view = restored_view;
            self.view_session_id = cached.view_session_id;
        }
        let target_session_id = self
            .pending_scoped_session_focus
            .as_ref()
            .map(|(_, sid)| sid.clone())
            .filter(|sid| self.sessions.iter().any(|s| &s.id == sid))
            .or_else(|| {
                cached
                    .selected_session_id
                    .filter(|sid| self.sessions.iter().any(|s| &s.id == sid))
            });
        if let Some(target_sid) = target_session_id {
            self.selected_session_id = Some(target_sid);
            self.new_session_open = false;
        }
        self.invalidate_sidebar_projection_cache();
        true
    }

    /// Snapshots the outgoing authority's new-session agents, runtime catalog,
    /// and workspace draft so returning to it paints immediately without a
    /// blank-agent or temporary-workspace flash while the fresh overview loads.
    pub(in crate::app) fn cache_active_authority_new_session_state(&mut self, authority: &str) {
        if !self.sessions_loaded
            && self.agent_snapshots.is_empty()
            && self.runtime_catalog.is_none()
        {
            return;
        }
        let mut new_session_workspace = self.new_session_workspace.clone();
        new_session_workspace.submission = vibex_desktop_model::NewSessionSubmissionState {
            idempotency_key: new_session_workspace.submission.idempotency_key.clone(),
            ..Default::default()
        };
        self.authority_new_session_caches.insert(
            authority.to_string(),
            CachedAuthorityNewSessionState {
                agent_snapshots: self.agent_snapshots.clone(),
                runtime_provider_profiles: self.runtime_provider_profiles.clone(),
                runtime_catalog: (!self.runtime_catalog_is_provisional)
                    .then(|| self.runtime_catalog.clone())
                    .flatten(),
                agent_auth_contexts: self.agent_auth_contexts.clone(),
                agent_subscription_quotas: self.agent_subscription_quotas.clone(),
                new_session_agent_id: self.new_session_agent_id.clone(),
                new_session_runtime_selection: (!self.new_session_runtime_selection_provisional)
                    .then(|| self.new_session_runtime_selection.clone())
                    .flatten(),
                new_session_workspace,
                new_session_folder_id: self.new_session_folder_id.clone(),
                new_session_group_id: self.new_session_group_id.clone(),
            },
        );
    }

    /// Restores the incoming authority's cached new-session agents, catalog,
    /// and workspace draft if this authority was previously loaded.
    pub(in crate::app) fn restore_authority_new_session_state(
        &mut self,
        authority: &str,
        runtime_id: &str,
    ) -> bool {
        let explicit_project_id = (self.pending_scoped_new_session_runtime.as_deref()
            == Some(runtime_id))
        .then(|| self.pending_scoped_new_session_project.clone())
        .flatten();
        let Some(cached) = self.authority_new_session_caches.get(authority).cloned() else {
            if let Some(project_id) = explicit_project_id.or_else(|| {
                self.sidebar_mirrors.get(runtime_id).and_then(|mirror| {
                    mirror
                        .workspaces
                        .iter()
                        .find(|workspace| !workspace.is_worktree)
                        .map(|workspace| workspace.project_id.clone())
                        .or_else(|| mirror.projects.first().map(|project| project.id.clone()))
                })
            }) {
                self.new_session_workspace.project_id = Some(project_id);
            }
            return false;
        };
        self.agent_snapshots = cached.agent_snapshots;
        self.runtime_provider_profiles = cached.runtime_provider_profiles;
        self.runtime_catalog = cached.runtime_catalog;
        self.runtime_catalog_is_provisional = false;
        self.agent_auth_contexts = cached.agent_auth_contexts;
        self.agent_subscription_quotas = cached.agent_subscription_quotas;
        self.new_session_agent_id = cached.new_session_agent_id;
        self.new_session_runtime_selection = cached.new_session_runtime_selection;
        self.new_session_runtime_selection_provisional = false;
        self.new_session_workspace = cached.new_session_workspace;
        self.new_session_folder_id = cached.new_session_folder_id;
        self.new_session_group_id = cached.new_session_group_id;
        self.new_session_workspace_needs_inferred_target = false;
        if let Some(explicit_project_id) = explicit_project_id
            && self.new_session_workspace.project_id.as_ref() != Some(&explicit_project_id)
        {
            self.new_session_workspace.project_id = Some(explicit_project_id);
            self.new_session_workspace.origin_workspace_id = None;
            self.new_session_workspace.fixed_workspace = None;
            self.new_session_workspace.eligibility = None;
        }
        true
    }

    /// The single entry point for changing the authoritative runtime. Every
    /// manager action funnels through here so the registry, the persistence
    /// and the installed backend cannot drift apart.
    pub(in crate::app) fn switch_to_runtime(&mut self, id: String, cx: &mut Context<Self>) {
        if self.runtime_switch_pending.is_some() {
            return;
        }
        if self
            .bot_shell
            .pending_scoped_target
            .as_ref()
            .is_some_and(|(rt, _)| rt != &id)
        {
            self.bot_shell.pending_scoped_target = None;
        }
        self.close_runtime_manager(cx);
        if self.runtime_registry.active_runtime_id() == id
            && (id == LOCAL_RUNTIME_ID || self.remote_client.is_some())
        {
            // Already driving this runtime: recording it is a no-op, and
            // re-installing would drop live view state for nothing.
            self.mark_runtime_active(&id, cx);
            return;
        }
        if id == LOCAL_RUNTIME_ID {
            self.activate_local_runtime(cx);
            return;
        }
        let Some(runtime) = self.runtime_registry.remote(&id).cloned() else {
            return;
        };
        if let Some(client) = self.runtime_pool.online_client(&id) {
            self.install_remote_client(client, cx);
            return;
        }
        if let Some((inspection, upgrade_required)) = self.runtime_pool.pending_home_conflict(&id)
            && let Some(profile) = self.ssh_profile_for_runtime(&id)
        {
            self.open_ssh_home_conflict_dialog(
                SshHomeConflictTarget::Restore {
                    runtime: Box::new(runtime),
                    profile: Box::new(profile),
                    origin: RuntimeConnectOrigin::Switch,
                },
                inspection,
                upgrade_required,
                cx,
            );
            cx.notify();
            return;
        }
        if let Some(profile) = self.wsl_profile_for_runtime(&id) {
            self.begin_wsl_restore(runtime, profile, RuntimeConnectOrigin::Switch, cx);
        } else if let Some(profile) = self.ssh_profile_for_runtime(&id) {
            self.begin_ssh_restore(runtime, profile, RuntimeConnectOrigin::Switch, cx);
        } else {
            self.begin_remote_connect(runtime, RuntimeConnectOrigin::Switch, cx);
        }
    }

    /// Records which runtime is authoritative and persists the registry.
    pub(in crate::app) fn mark_runtime_active(&mut self, id: &str, cx: &mut Context<Self>) {
        self.sync_sidebar_tab_to_runtime(id);
        if id != LOCAL_RUNTIME_ID {
            self.runtime_registry
                .touch_connected(id, unix_timestamp_ms());
        }
        if self.runtime_registry.active_runtime_id() != id {
            self.runtime_registry.set_active(id);
        }
        self.persist_runtime_registry(cx);
        self.sync_connections_live_status(cx);
        cx.notify();
    }

    pub(in crate::app) fn persist_runtime_registry(&mut self, cx: &mut Context<Self>) {
        let Some(store) = self.runtime_registry_store.clone() else {
            return;
        };
        match store.save(&self.runtime_registry) {
            Ok(()) => {
                if self.runtime_registry_error.take().is_some() {
                    cx.notify();
                }
            }
            Err(error) => {
                tracing::warn!(
                    target: "vibex_desktop",
                    error_code = %error.code,
                    "The runtime registry could not be persisted"
                );
                self.runtime_registry_error = Some(
                    locale::text(
                        "The runtime list could not be saved",
                        "运行时列表保存失败",
                        "執行階段清單儲存失敗",
                    )
                    .to_string(),
                );
                cx.notify();
            }
        }
    }

    /// Removes a runtime and its stored grant. Removing the active runtime
    /// returns the workbench to the embedded authority.
    pub(in crate::app) fn remove_ssh_profile_for_runtime(&mut self, runtime_id: &str) {
        let Some(config) = self.config.as_ref() else {
            return;
        };
        let store = SshProfileStore::at_home(&config.home_dir);
        let Ok(mut profiles) = store.load() else {
            return;
        };
        let before = profiles.len();
        profiles.retain(|profile| profile.registered_runtime_id.as_deref() != Some(runtime_id));
        if profiles.len() != before {
            let _ = store.save(&profiles);
        }
        self.ssh_profiles = profiles;
    }

    /// Removes the WSL store entry bound to a runtime.
    ///
    /// The WSL profile is the only record of which distro produced a runtime,
    /// so deleting the runtime from the manager must delete it too; otherwise
    /// the Connections page keeps a row for a runtime that no longer exists.
    pub(in crate::app) fn remove_wsl_profile_for_runtime(&mut self, runtime_id: &str) {
        let Some(config) = self.config.as_ref() else {
            return;
        };
        let store = WslProfileStore::at_home(&config.home_dir);
        let Ok(mut profiles) = store.load() else {
            return;
        };
        let before = profiles.len();
        profiles.retain(|profile| profile.registered_runtime_id.as_deref() != Some(runtime_id));
        if profiles.len() != before {
            let _ = store.save(&profiles);
        }
        self.wsl_profiles
            .retain(|profile| profile.registered_runtime_id.as_deref() != Some(runtime_id));
    }

    pub(in crate::app) fn remove_runtime(&mut self, id: String, cx: &mut Context<Self>) {
        let removed_authority = self
            .runtime_registry
            .remote(&id)
            .map(|runtime| remote_authority_key(&runtime.credential));
        let matched_ssh_profile = self.ssh_profile_for_runtime(&id);
        let was_wsl = self
            .wsl_profiles
            .iter()
            .any(|profile| profile.registered_runtime_id.as_deref() == Some(id.as_str()));
        let was_active_wsl = was_wsl && self.runtime_registry.active_runtime_id() == id;
        let owns_wsl_keepalive =
            was_active_wsl || self.wsl_keepalive_runtime_id.as_deref() == Some(id.as_str());
        if !self.runtime_registry.remove(&id) {
            return;
        }
        if let Some(pooled_client) = self.runtime_pool.remove_runtime(&id) {
            gpui_tokio::Tokio::handle(cx).spawn(async move {
                let _ = pooled_client.backend.disconnect().await;
            });
        }
        self.sidebar_store.remove_runtime(&id);
        if self.sidebar_mirrors.remove(&id) {
            self.schedule_sidebar_mirror_flush(cx);
        }
        self.bot_shell.runtime_mirrors.remove(&id);
        if self
            .bot_shell
            .pending_scoped_target
            .as_ref()
            .is_some_and(|(rt, _)| rt == &id)
        {
            self.bot_shell.pending_scoped_target = None;
        }
        self.config_scope.prune_removed_runtime(&id);
        if self.config_bound_runtime_id.as_deref() == Some(id.as_str()) {
            self.config_bound_runtime_id = None;
        }
        if self.usage_runtime_filter.instance_id() == Some(id.as_str()) {
            self.usage_runtime_filter = UsageRuntimeFilter::All;
        }
        if self.command_palette_host_filter.as_deref() == Some(id.as_str()) {
            self.command_palette_host_filter = None;
        }
        self.runtime_compatibility.remove(&id);
        self.remove_ssh_profile_for_runtime(&id);
        self.remove_wsl_profile_for_runtime(&id);
        self.wsl_runtime_labels.remove(&id);
        if let Some(profile) = matched_ssh_profile.as_ref()
            && self
                .ssh_tunnel_spec
                .as_ref()
                .is_some_and(|spec| ssh_tunnel_spec_matches_profile(spec, profile))
        {
            self.ssh_tunnel = None;
            self.ssh_tunnel_spec = None;
            self.ssh_tunnel_generation = self.ssh_tunnel_generation.wrapping_add(1);
            self.ssh_tunnel_task = None;
        }
        if owns_wsl_keepalive {
            // The foreground child is the only thing keeping this distro's
            // server alive. Dropping it is this shell's uninstall, including
            // when the user switched back to Local before deleting the WSL row.
            self.wsl_keepalive = None;
            self.wsl_keepalive_runtime_id = None;
            self.wsl_watch_generation = self.wsl_watch_generation.wrapping_add(1);
            self.wsl_watch_task = None;
        }
        let was_active_remote = self
            .remote_client
            .as_ref()
            .map(|client| client.runtime_id.as_str())
            == Some(id.as_str());
        // Settings reads the runtime registry from disk when it reloads. The
        // registry has to be on disk first, or the page re-reads the file that
        // still contains the removed runtime and paints its row back until the
        // page is reopened. This is especially visible for a directly paired
        // runtime, whose row has no profile store to disappear on its own.
        self.persist_runtime_registry(cx);
        if was_active_remote {
            self.activate_local_runtime(cx);
        } else {
            cx.notify();
        }
        if let Some(authority) = removed_authority {
            self.authority_new_session_caches.remove(&authority);
            if self
                .ui_state
                .composer
                .authority_runtime_preferences
                .remove(&authority)
                .is_some()
            {
                self.queue_ui_state();
            }
            self.parked_composer_queues.remove(&authority);
            self.parked_unread_states.remove(&authority);
            if let Some(parked) = self.parked_optimistic_submissions.remove(&authority) {
                for rows in parked.optimistic_user_messages.values() {
                    for row in rows {
                        self.settled_optimistic_item_epochs.remove(&row.item_id);
                    }
                }
            }
        }
        self.settings_view.update(cx, |settings, cx| {
            settings.reload_connections_profiles();
            cx.notify();
        });
    }

    /// Deletes the runtime side of a removed SSH connection.
    ///
    /// The profile is already gone from the store by the time this runs, so
    /// everything else this machine kept for it is torn down from the profile
    /// the settings page passed in: an in-flight provisioning run, the tunnel
    /// that profile owned, and the runtime binding with its saved credential.
    /// A connection that never paired has none of those and is simply a
    /// no-op past the cancel check.
    pub(in crate::app) fn remove_ssh_connection_runtime(
        &mut self,
        profile: SshConnectionProfile,
        cx: &mut Context<Self>,
    ) {
        self.ssh_data_dir_reconnects.remove(&profile.id);
        let provisioning_matches = self
            .ssh_provisioning_snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.profile_id == profile.id);
        // A queued profile that is deleted must not be started later, and it
        // must not keep the single provisioning slot reserved.
        self.ssh_provisioning_pending
            .retain(|pending| *pending != profile.id);
        if provisioning_matches {
            // Dropping the service signals its worker; the snapshot is cleared
            // so the Connections page stops offering progress for a profile
            // that no longer exists.
            self.ssh_provisioning = None;
            self.ssh_provisioning_task = None;
            self.ssh_provisioning_starting = false;
            self.ssh_provisioning_snapshot = None;
            self.ssh_provisioning_error = None;
            self.sync_ssh_provisioning_settings(cx);
        }
        self.reload_ssh_profiles();
        let tunnel_matches = self
            .ssh_tunnel_spec
            .as_ref()
            .is_some_and(|spec| ssh_tunnel_spec_matches_profile(spec, &profile));
        if tunnel_matches {
            // Dropping the process closes the forward; bumping the generation
            // stops the monitor task from rebuilding it for a deleted profile.
            self.ssh_tunnel = None;
            self.ssh_tunnel_spec = None;
            self.ssh_tunnel_generation = self.ssh_tunnel_generation.wrapping_add(1);
            self.ssh_tunnel_task = None;
        }
        if let Some(runtime_id) = profile.registered_runtime_id
            && self.runtime_registry.remote(&runtime_id).is_some()
        {
            self.remove_runtime(runtime_id, cx);
        }
        cx.notify();
    }

    /// Deletes the runtime side of a removed WSL connection.
    ///
    /// The WSL store entry is already gone by the time this runs. An in-flight
    /// deployment for the same distro is dropped so it cannot save a profile
    /// the reader just removed; a paired runtime is removed through the same
    /// path the runtime manager uses.
    pub(in crate::app) fn remove_wsl_connection_runtime(
        &mut self,
        profile: WslConnectionProfile,
        cx: &mut Context<Self>,
    ) {
        if self.wsl_provisioning.as_ref().is_some_and(|snapshot| {
            snapshot.distro == profile.distro && !snapshot.status.is_terminal()
        }) {
            self.wsl_task = None;
            self.wsl_provisioning_poll_task = None;
            self.wsl_provisioning_stage = None;
            self.wsl_provisioning = None;
            self.sync_wsl_provisioning_settings(cx);
        }
        if let Some(runtime_id) = profile.registered_runtime_id
            && self.runtime_registry.remote(&runtime_id).is_some()
        {
            self.remove_runtime(runtime_id, cx);
        }
        self.wsl_profiles.retain(|saved| saved.id != profile.id);
        self.settings_view.update(cx, |settings, cx| {
            settings.reload_connections_profiles();
            cx.notify();
        });
        cx.notify();
    }

    /// Releases the local authority so it can be handed to another runtime.
    ///
    /// Detaching the shell's own references is not enough: the session poll and
    /// runtime heartbeat tasks hold their own `Arc<DesktopRuntime>`, so the
    /// runtime would outlive an authority switch and keep
    /// `<home>/.vibex-runtime.lock` locked, making the next embedded boot fail
    /// with `desktop_runtime_home_locked`.  Cancelling those tasks and shutting
    /// the runtime down explicitly releases the lock even while other clones
    /// are still alive.
    pub(in crate::app) fn retire_local_runtime(&mut self, cx: &mut Context<Self>) {
        self.disconnect_local_attached(cx);
        self.computer_attention_task = None;
        self.browser_control_task = None;
        self.phone_control_task = None;
        self.session_active_controls.clear();
        self.agent_poll_task = None;
        self.runtime_heartbeat_task = None;
        self.agent_load_task = None;
        self.agent_projection_task = None;
        self.home_owner_install_task = None;
        self.home_yield_task = None;
        if let Some(control_handle) = self.home_owner_control.take() {
            let _ = std::thread::Builder::new()
                .name("vibex-home-owner-drop".to_string())
                .spawn(move || drop(control_handle));
        }
        let prev_webhook = self
            .webhook_server_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(wh) = prev_webhook {
            let shutdown_wh = gpui_tokio::Tokio::spawn(cx, async move {
                wh.shutdown().await;
            });
            self.retired_runtime_shutdowns
                .push(cx.spawn(async move |_, _| {
                    let _ = shutdown_wh.await;
                }));
        }
        let Some(runtime) = self.runtime.take() else {
            return;
        };
        runtime.set_home_owner_gateway_publisher(None);
        let (done_tx, done_rx) = oneshot::channel();
        self.runtime_shutdown_done = Some(done_rx);
        let shutdown = gpui_tokio::Tokio::spawn(cx, async move {
            let result = runtime.shutdown().await;
            let _ = done_tx.send(());
            result
        });
        self.retired_runtime_shutdowns
            .push(cx.spawn(async move |_, _| {
                let _ = shutdown.await;
            }));
    }

    /// Drops every local reference and shuts the runtime down. Only the
    /// teardown paths use this; an authority switch parks instead.
    pub(in crate::app) fn detach_local_runtime(&mut self, cx: &mut Context<Self>) {
        self.retire_local_runtime(cx);
        self.park_local_runtime(cx);
    }

    pub(in crate::app) fn runtime_shortcut_action(
        &self,
        digit: usize,
    ) -> Option<RuntimeShortcutAction> {
        resolve_runtime_shortcut(
            digit,
            self.runtime_registry
                .runtimes
                .iter()
                .map(|runtime| runtime.id.as_str()),
        )
    }

    pub(in crate::app) fn local_runtime_os_kind(&self) -> vibex_topbar_ui::RuntimeOsKind {
        #[cfg(target_os = "macos")]
        {
            vibex_topbar_ui::RuntimeOsKind::MacOs
        }
        #[cfg(target_os = "windows")]
        {
            vibex_topbar_ui::RuntimeOsKind::Windows
        }
        #[cfg(target_os = "linux")]
        {
            vibex_topbar_ui::RuntimeOsKind::Linux
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        {
            vibex_topbar_ui::RuntimeOsKind::Unknown
        }
    }

    pub(in crate::app) fn remote_runtime_os_kind(
        &self,
        runtime_id: &str,
    ) -> vibex_topbar_ui::RuntimeOsKind {
        if self.wsl_runtime_labels.contains_key(runtime_id) {
            return vibex_topbar_ui::RuntimeOsKind::Wsl;
        }
        let os_hint = self
            .ssh_profile_for_runtime(runtime_id)
            .and_then(|profile| profile.remote_os);
        vibex_topbar_ui::RuntimeOsKind::from_os_hint(os_hint.as_deref())
    }

    pub(in crate::app) fn active_runtime_session_count(&self) -> usize {
        self.sessions
            .iter()
            .filter(|session| session_belongs_on_sidebar(session))
            .count()
    }

    /// Toggles the unified multi-instance sidebar layout (`Tabs` <-> `Grouped`)
    /// shared by both Projects and Bots views.
    pub(in crate::app) fn toggle_sidebar_multi_instance_layout(&mut self, cx: &mut Context<Self>) {
        let in_bot_mode = self.ui_state.bot_sidebar.enabled && self.bot_shell.bot_mode;
        if self.is_sidebar_instance_tabs_view_active() {
            if !in_bot_mode {
                self.save_current_sidebar_instance_tab_scroll_offset();
            }
            self.sidebar_last_rendered_instance_tab_id = None;
            self.cancel_pending_sidebar_instance_tab_scroll_restore();
        }
        self.ui_state.sidebar.multi_instance_layout =
            self.ui_state.sidebar.multi_instance_layout.toggled();
        if self.is_sidebar_instance_tabs_view_active() {
            let active_id = self.runtime_registry.active_runtime_id().to_string();
            self.sidebar_multi_instance_selected_tab_id = Some(active_id.clone());
            self.sync_sidebar_batch_mode_on_tab_change(&active_id);
            self.pending_sidebar_tab_scroll = true;
            if !in_bot_mode {
                self.sidebar_last_rendered_instance_tab_id = Some(active_id.clone());
                self.restore_sidebar_instance_tab_scroll_offset(&active_id);
            }
        }
        self.queue_ui_state();
        cx.notify();
    }

    /// Trailing toggle button placed beside the top `All instances` switcher to
    /// switch both Projects and Bots between `Tabs` and `Grouped` layouts.
    pub(in crate::app) fn render_sidebar_multi_instance_layout_button(
        &self,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        const MULTI_INSTANCE_LAYOUT_HOVER_KEY: &str = "sidebar-header-icon:multi-instance-layout";
        let (icon_kind, tip) = if self.ui_state.sidebar.multi_instance_layout.is_tabs() {
            (
                crate::animated_icon::AnimatedIconKind::Layers,
                locale::text(
                    "Switch to grouped instances",
                    "切换为实例分组视图",
                    "切換為執行個體分組檢視",
                ),
            )
        } else {
            (
                crate::animated_icon::AnimatedIconKind::Columns2,
                locale::text(
                    "Switch to instance tabs",
                    "切换为实例标签页视图",
                    "切換為執行個體分頁檢視",
                ),
            )
        };
        crate::animated_icon::hover_icon_wrapper(
            MULTI_INSTANCE_LAYOUT_HOVER_KEY,
            cx.entity_id(),
            Button::new("sidebar-multi-instance-layout")
                .small()
                .with_variant(sidebar_ghost_variant(cx))
                .compact()
                .w(px(30.0))
                .h(px(32.0))
                .p(px(0.0))
                .rounded(gpui_component::button::ButtonRounded::Size(px(8.0)))
                .child(
                    crate::animated_icon::AnimatedIcon::for_hover_key(
                        icon_kind,
                        MULTI_INSTANCE_LAYOUT_HOVER_KEY,
                    )
                    .size(px(14.0)),
                )
                .tooltip(tip)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_sidebar_multi_instance_layout(cx);
                })),
        )
    }

    /// Top-of-sidebar instance switcher container.
    ///
    /// Spans the full sidebar width in single-host and single-instance scopes,
    /// and pairs with the unified `Tabs` / `Grouped` multi-instance layout
    /// toggle on the right when an aggregated scope (`All` / `Online`) is
    /// active.
    pub(in crate::app) fn render_sidebar_instance_switcher(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let has_remotes = !self.runtime_registry.runtimes.is_empty()
            || !self.pending_ssh_runtime_profiles().is_empty();
        let aggregated_scope = has_remotes && self.ui_state.sidebar.runtime_scope.is_aggregated();
        h_flex()
            .w_full()
            .items_center()
            .gap_1()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(self.render_runtime_manager_trigger(window, cx)),
            )
            .when(aggregated_scope, |this| {
                this.child(self.render_sidebar_multi_instance_layout_button(cx))
            })
            .into_any_element()
    }

    /// The sidebar top instance switcher trigger and anchored NSH popover.
    ///
    /// Renders a borderless row aligned with the sidebar top navigation links
    /// in normal healthy states, and switches to a tinted alert frame with a
    /// leading status dot when the active host is unhealthy or reconnecting.
    pub(in crate::app) fn render_runtime_manager_trigger(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (state, label) = self.active_runtime_presentation(cx);
        let closing = self.runtime_manager_closing_since;
        let open = self.runtime_manager_open && closing.is_none();
        let popover_mounted = self.runtime_manager_open || closing.is_some();
        let is_dark = cx.theme().is_dark();
        let pending_ssh_profiles = self.pending_ssh_runtime_profiles();
        let reconnecting_single_profile = self.active_reconnecting_single_scope_ssh_profile();
        let has_remotes =
            !self.runtime_registry.runtimes.is_empty() || !pending_ssh_profiles.is_empty();
        let multi_host = has_remotes || self.local_attached.is_some();
        let scope = self.ui_state.sidebar.runtime_scope.clone();
        let aggregated_scope = has_remotes && scope.is_aggregated();
        let total_count = 1 + self.runtime_registry.runtimes.len() + pending_ssh_profiles.len();
        let online_count = 1 + self
            .runtime_registry
            .runtimes
            .iter()
            .filter(|rt| {
                self.runtime_pool.has_online_client(&rt.id)
                    || self
                        .remote_client
                        .as_ref()
                        .is_some_and(|c| c.runtime_id == rt.id)
            })
            .count();
        let any_remote_needs_attention = self
            .runtime_registry
            .runtimes
            .iter()
            .any(|rt| self.runtime_pool.pending_home_conflict(&rt.id).is_some())
            || pending_ssh_profiles.iter().any(|profile| {
                !self.is_ssh_profile_provisioning(&profile.id)
                    && (self.pending_ssh_profile_home_locked(&profile.id)
                        || self.pending_ssh_profile_error(&profile.id).is_some())
            });

        let active_remote_name = self.active_or_pending_remote_label();
        let is_remote = active_remote_name.is_some();
        let display_name = if aggregated_scope {
            match scope {
                SidebarRuntimeScope::Online => {
                    locale::text("Online instances", "在线实例", "線上執行個體").to_string()
                }
                SidebarRuntimeScope::All | SidebarRuntimeScope::Single { .. } => {
                    locale::text("All instances", "全部实例", "全部執行個體").to_string()
                }
            }
        } else {
            active_remote_name.unwrap_or_else(|| self.local_runtime_label())
        };
        let tooltip = format!(
            "{}: {}",
            locale::text("Switch instance", "切换实例", "切換執行個體"),
            if aggregated_scope {
                display_name.as_str()
            } else {
                label.as_str()
            }
        );
        let active_or_pending_id = self
            .runtime_switch_pending
            .as_deref()
            .unwrap_or_else(|| self.runtime_registry.active_runtime_id());
        let is_wsl = is_remote
            && reconnecting_single_profile.is_none()
            && self.wsl_runtime_labels.contains_key(active_or_pending_id);
        let is_ssh = is_remote
            && (reconnecting_single_profile.is_some()
                || self.ssh_profile_for_runtime(active_or_pending_id).is_some());
        let is_abnormal = !aggregated_scope && state != RuntimeStatePresentation::Ready;
        let state_cue = is_abnormal.then(|| runtime_state_label(state));
        let owns_fill = is_abnormal || open;

        let accent = match state {
            RuntimeStatePresentation::Ready => cx.theme().primary,
            RuntimeStatePresentation::Connecting
            | RuntimeStatePresentation::Reconnecting
            | RuntimeStatePresentation::Degraded
            | RuntimeStatePresentation::NeedsAttention => cx.theme().warning,
            RuntimeStatePresentation::Offline
            | RuntimeStatePresentation::Revoked
            | RuntimeStatePresentation::Failed
            | RuntimeStatePresentation::Incompatible => cx.theme().danger,
            RuntimeStatePresentation::Stopped | RuntimeStatePresentation::Paused => {
                cx.theme().muted_foreground
            }
        };

        let trigger_surface = if is_abnormal {
            ButtonCustomVariant::new(cx)
                .color(accent.opacity(0.10))
                .foreground(cx.theme().foreground)
                .hover(accent.opacity(0.16))
                .active(accent.opacity(0.22))
        } else if open {
            let open_bg = if self.ui_state.appearance.sidebar_frosted_glass {
                theme::sidebar_frosted_control_surface(is_dark)
            } else {
                cx.theme().secondary_active
            };
            ButtonCustomVariant::new(cx)
                .color(open_bg)
                .foreground(cx.theme().foreground)
                .hover(open_bg)
                .active(open_bg)
        } else {
            sidebar_nav_ghost_variant(cx)
        };

        let active_os_kind = if let Some(profile) = reconnecting_single_profile.as_ref() {
            vibex_topbar_ui::RuntimeOsKind::from_os_hint(profile.remote_os.as_deref())
        } else if is_remote {
            self.remote_runtime_os_kind(active_or_pending_id)
        } else {
            self.local_runtime_os_kind()
        };
        let host_icon_path = if aggregated_scope {
            "icons/vibex/layers.svg"
        } else {
            runtime_os_icon_path(active_os_kind, !is_remote)
        };

        let quiet_pill_bg = cx
            .theme()
            .foreground
            .opacity(if is_dark { 0.075 } else { 0.06 });
        let trailing_tag: Option<(String, Hsla, Hsla)> = if let Some(cue) = state_cue {
            Some((
                cue.to_string(),
                accent.opacity(if is_dark { 0.18 } else { 0.12 }),
                runtime_state_text_color(state, cx),
            ))
        } else if aggregated_scope {
            Some((
                format!("{online_count}/{total_count}"),
                quiet_pill_bg,
                cx.theme().muted_foreground,
            ))
        } else if multi_host {
            let tag = if is_ssh {
                "SSH".to_string()
            } else if is_wsl {
                "WSL".to_string()
            } else if is_remote {
                locale::text("Remote", "远程", "遠端").to_string()
            } else {
                locale::text("Local", "本机", "本機").to_string()
            };
            Some((tag, quiet_pill_bg, cx.theme().muted_foreground))
        } else {
            None
        };

        // No `on_click`: `Popover` toggles the panel on mouse-down and applies
        // its own selected state, so a second toggle here would close the panel
        // again on mouse-up. `on_open_change` below is what records the state.
        let trigger = Button::new("open-runtime-manager")
            .small()
            .custom(trigger_surface)
            .w_full()
            .h(px(32.0))
            .justify_start()
            .rounded(gpui_component::button::ButtonRounded::Size(px(8.0)))
            .when(is_abnormal, |this| {
                this.border_1().border_color(accent.opacity(0.45))
            })
            .tooltip(tooltip)
            .when(!is_abnormal, |this| {
                this.icon(Icon::default().path(host_icon_path).mr_2())
            })
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap_2()
                    .when(is_abnormal, |this| {
                        this.child(
                            h_flex()
                                .flex_none()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .size(px(7.0))
                                        .rounded_full()
                                        .bg(runtime_state_color(state, cx)),
                                )
                                .child(
                                    Icon::default()
                                        .path(host_icon_path)
                                        .size(px(14.0))
                                        .text_color(runtime_state_text_color(state, cx)),
                                ),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .font_medium()
                            .child(display_name),
                    )
                    .when_some(trailing_tag, |this, (tag, bg, fg)| {
                        this.child(
                            div()
                                .flex_none()
                                .px(px(6.0))
                                .py(px(1.5))
                                .rounded(px(5.0))
                                .bg(bg)
                                .text_size(px(10.5))
                                .font_medium()
                                .text_color(fg)
                                .child(tag),
                        )
                    })
                    .when(any_remote_needs_attention && !open, |this| {
                        this.child(
                            div()
                                .flex_none()
                                .size(px(6.0))
                                .rounded_full()
                                .bg(cx.theme().warning),
                        )
                    })
                    .child(
                        Icon::new(if open {
                            IconName::ChevronUp
                        } else {
                            IconName::ChevronDown
                        })
                        .size(px(13.5))
                        .text_color(cx.theme().muted_foreground),
                    ),
            );
        let panel = self.render_runtime_manager_panel(window, cx);
        let trigger_width_entity = cx.weak_entity();
        div()
            .id("sidebar-top-nav-item-instance-switcher")
            .w_full()
            .on_hover(motion::hover_track_row_listener(
                cx.entity_id(),
                SIDEBAR_TOP_NAV_HOVER_TRACK,
                "sidebar-instance-switcher",
                owns_fill,
            ))
            .on_prepaint(motion::hover_track_row_prepaint(
                SIDEBAR_TOP_NAV_HOVER_TRACK,
                "sidebar-instance-switcher",
                8.0,
                owns_fill,
            ))
            .child(
                div()
                    .w_full()
                    .on_children_prepainted(move |bounds, window, cx| {
                        let Some(measured) = bounds.first().map(|b| f32::from(b.size.width)) else {
                            return;
                        };
                        if measured <= 1.0 {
                            return;
                        }
                        let entity = trigger_width_entity.clone();
                        window.defer(cx, move |_window, cx| {
                            let _ = entity.update(cx, |this, cx| {
                                let changed = this
                                    .runtime_manager_trigger_width
                                    .is_none_or(|prev| (prev - measured).abs() >= 0.5);
                                if changed {
                                    this.runtime_manager_trigger_width = Some(measured);
                                    if this.runtime_manager_open
                                        || this.runtime_manager_closing_since.is_some()
                                    {
                                        cx.notify();
                                    }
                                }
                            });
                        });
                    })
                    .child(
                        Popover::new("runtime-manager-popover")
                            .anchor(Anchor::TopLeft)
                            .appearance(false)
                            .open(popover_mounted)
                            .on_open_change(cx.listener(|this, open: &bool, window, cx| {
                                if *open {
                                    this.begin_sidebar_menu_hover(cx);
                                    // The popover opens the same panel the command
                                    // does, so it takes the same path: one entry point
                                    // keeps the two from disagreeing about what a
                                    // freshly opened manager shows.
                                    if !this.runtime_manager_open
                                        || this.runtime_manager_closing_since.is_some()
                                    {
                                        this.open_runtime_manager(cx);
                                    }
                                    cx.notify();
                                } else {
                                    this.end_sidebar_menu_hover(window, cx);
                                    this.begin_runtime_manager_close(window, cx);
                                }
                            }))
                            .trigger(trigger)
                            .child(panel)
                            .top(px(6.0)),
                    ),
            )
            .into_any_element()
    }

    pub(in crate::app) fn render_runtime_manager_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !self.runtime_manager_open && self.runtime_manager_closing_since.is_none() {
            return div().into_any_element();
        }
        self.ensure_runtime_manager_nsh(window, cx);
        let Some(nsh_view) = self.runtime_manager_nsh.as_ref().map(|h| h.view.clone()) else {
            return div().into_any_element();
        };

        let sidebar_width =
            if self.last_visibility.sidebar_docked && self.ui_state.workbench.sidebar_visible {
                self.sidebar_panel_width(self.last_visibility)
            } else {
                sidebar_floating_width(self.last_visibility.layout.viewport_width)
            };
        let pending_ssh_count = self.pending_ssh_runtime_profiles().len();
        let single_host = self.runtime_registry.runtimes.is_empty()
            && pending_ssh_count == 0
            && self.local_attached.is_none();
        let list_width = runtime_manager_list_panel_width(
            self.runtime_manager_trigger_width,
            sidebar_width,
            single_host,
        );
        let panel_width = match self.runtime_manager_stage {
            RuntimeManagerStage::List => list_width,
            RuntimeManagerStage::Detail => list_width.max(RUNTIME_MANAGER_PANEL_WIDTH),
        };
        let panel_height = match self.runtime_manager_stage {
            RuntimeManagerStage::Detail => {
                let target_id = self
                    .runtime_manager_target
                    .as_deref()
                    .unwrap_or(LOCAL_RUNTIME_ID);
                let is_local = target_id == LOCAL_RUNTIME_ID;
                let has_banner =
                    parse_pending_ssh_runtime_id(target_id).is_some_and(|profile_id| {
                        self.is_ssh_profile_provisioning(profile_id)
                            || self.pending_ssh_profile_home_locked(profile_id)
                            || self.pending_ssh_profile_error(profile_id).is_some()
                    }) || self.runtime_connect_errors.contains_key(target_id)
                        || self.runtime_pool.pending_home_conflict(target_id).is_some();
                if is_local {
                    let mut h = 258.0_f32;
                    if has_banner {
                        h += 48.0;
                    }
                    h.clamp(240.0, RUNTIME_MANAGER_PANEL_MAX_HEIGHT)
                } else {
                    let ssh_profile = self.ssh_profile_for_runtime_or_pending(target_id);
                    let is_ssh = ssh_profile.is_some();
                    let is_macos = ssh_profile.as_ref().is_some_and(|p| {
                        p.remote_os.as_deref().is_some_and(|os| {
                            matches!(
                                os.trim().to_ascii_lowercase().as_str(),
                                "macos" | "mac" | "osx" | "darwin"
                            )
                        })
                    });
                    let mut h = 336.0_f32;
                    if is_ssh {
                        h += 96.0;
                    }
                    if is_macos {
                        h += 68.0;
                    }
                    if has_banner {
                        h += 56.0;
                    }
                    h.clamp(320.0, RUNTIME_MANAGER_PANEL_MAX_HEIGHT)
                }
            }
            RuntimeManagerStage::List => {
                let remotes_count = self.runtime_registry.runtimes.len() + pending_ssh_count;
                let mut h = 152.0_f32;
                if self.local_attached.is_some() {
                    h += 42.0;
                }
                if self.runtime_note.is_some() {
                    h += 44.0;
                }
                if remotes_count == 0 {
                    h += 96.0;
                } else {
                    // Integrated 3-way scope segmented bar + hairline divider.
                    h += 38.0;
                    if remotes_count > 3 {
                        h += 38.0;
                    }
                    h += remotes_count as f32 * 50.0;
                }
                h.clamp(196.0, RUNTIME_MANAGER_PANEL_MAX_HEIGHT)
            }
        };

        let border_color = theme::popover_border_color(cx.theme());
        // `RuntimeManagerRoot` paints `theme.shell_bg()` full-bleed inside the
        // embedded NSH view; keep the outer GPUI frame transparent so frosted
        // glass does not double-composite two translucent popover layers.
        let panel = v_flex()
            .id("runtime-manager-content")
            .role(Role::ListBox)
            .w(px(panel_width))
            .h(px(panel_height))
            .max_h(px(RUNTIME_MANAGER_PANEL_MAX_HEIGHT))
            .min_h_0()
            .overflow_hidden()
            .rounded(px(12.0))
            .border_1()
            .border_color(border_color)
            .bg(gpui::transparent_black())
            .shadow_xl()
            .child(div().size_full().child(nsh_view));
        runtime_menu_motion(
            "runtime-manager-popover".to_string(),
            self.runtime_manager_closing_since,
            panel,
        )
    }

    pub(in crate::app) fn build_runtime_manager_snapshot(
        &self,
        revision: u64,
        cx: &Context<Self>,
    ) -> vibex_topbar_ui::RuntimeManagerSnapshot {
        use vibex_topbar_ui::{
            RuntimeListItem, RuntimeManagerSnapshot, RuntimeManagerStageKind, RuntimeScopeKind,
            RuntimeTone,
        };

        let tone_of = |state: RuntimeStatePresentation| -> RuntimeTone {
            match state {
                RuntimeStatePresentation::Ready => RuntimeTone::Success,
                RuntimeStatePresentation::Connecting
                | RuntimeStatePresentation::Reconnecting
                | RuntimeStatePresentation::Degraded
                | RuntimeStatePresentation::NeedsAttention => RuntimeTone::Warning,
                RuntimeStatePresentation::Offline
                | RuntimeStatePresentation::Revoked
                | RuntimeStatePresentation::Failed
                | RuntimeStatePresentation::Incompatible => RuntimeTone::Danger,
                RuntimeStatePresentation::Stopped | RuntimeStatePresentation::Paused => {
                    RuntimeTone::Muted
                }
            }
        };

        let active_id = self.runtime_registry.active_runtime_id().to_string();
        let switching = self.runtime_switch_pending.as_deref();
        let pending_ssh_profiles = self.pending_ssh_runtime_profiles();
        let has_remotes =
            !self.runtime_registry.runtimes.is_empty() || !pending_ssh_profiles.is_empty();
        let show_shortcuts = has_remotes;
        let shortcut_prefix = if cfg!(target_os = "macos") {
            "⌘"
        } else {
            "Ctrl+"
        };
        let active_sessions = self.active_runtime_session_count();
        let locale = crate::topbar_nsh::current_topbar_locale();
        let now_ms = unix_timestamp_ms();
        let scope = if !has_remotes {
            RuntimeScopeKind::Single
        } else {
            match self.ui_state.sidebar.runtime_scope {
                SidebarRuntimeScope::Single { .. } => RuntimeScopeKind::Single,
                SidebarRuntimeScope::All => RuntimeScopeKind::All,
                SidebarRuntimeScope::Online => RuntimeScopeKind::Online,
            }
        };

        let local_state = self.runtime_state(RuntimeTarget::Local);
        let local_active = active_id == LOCAL_RUNTIME_ID;
        let local_session_count = if local_active {
            Some(active_sessions)
        } else {
            self.sidebar_mirrors.visible_session_count(LOCAL_RUNTIME_ID)
        };
        let local_runtime = RuntimeListItem {
            id: LOCAL_RUNTIME_ID.to_string(),
            name: self.local_runtime_label(),
            meta: self.local_runtime_meta(),
            transport_tag: None,
            is_local: true,
            os_kind: self.local_runtime_os_kind(),
            session_count: local_session_count,
            shortcut_hint: show_shortcuts.then(|| format!("{shortcut_prefix}1")),
            state_label: runtime_state_label(local_state).to_string(),
            state_tone: tone_of(local_state),
            offline_since_label: None,
            active: local_active && scope == RuntimeScopeKind::Single,
            switching: switching == Some(LOCAL_RUNTIME_ID),
            can_reconnect: false,
            detail_available: true,
            issue_note: self.runtime_connect_errors.get(LOCAL_RUNTIME_ID).cloned(),
        };

        let local_attached_owner = self.local_attached.as_ref().map(|attached| {
            home_owner_kind_display_label(Some(attached.owner_kind.as_str())).to_string()
        });

        let mut online_count = 1usize;
        let mut remotes: Vec<RuntimeListItem> = self
            .runtime_registry
            .runtimes
            .iter()
            .enumerate()
            .map(|(index, runtime)| {
                let id = runtime.id.clone();
                let state = self.runtime_state(RuntimeTarget::Remote(id.as_str()));
                let is_remote_online = self.runtime_pool.has_online_client(&id)
                    || self
                        .remote_client
                        .as_ref()
                        .is_some_and(|c| c.runtime_id == id);
                if is_remote_online {
                    online_count += 1;
                }
                let transport_tag = if self.ssh_profile_for_runtime(&id).is_some() {
                    Some("SSH".to_string())
                } else if self.wsl_runtime_labels.contains_key(id.as_str()) {
                    Some("WSL".to_string())
                } else {
                    None
                };
                let is_active = active_id == id;
                let is_switching = switching == Some(id.as_str());
                let session_count = if is_active {
                    Some(active_sessions)
                } else {
                    self.sidebar_mirrors.visible_session_count(&id)
                };
                let can_reconnect = !is_switching
                    && (self
                        .runtime_pool
                        .state(&id)
                        .is_some_and(RuntimeConnectionState::can_reconnect)
                        || matches!(
                            state,
                            RuntimeStatePresentation::Offline
                                | RuntimeStatePresentation::Stopped
                                | RuntimeStatePresentation::Paused
                                | RuntimeStatePresentation::NeedsAttention
                                | RuntimeStatePresentation::Failed
                        ));
                let offline_since_label = if !is_remote_online
                    && !is_switching
                    && !matches!(
                        state,
                        RuntimeStatePresentation::Connecting
                            | RuntimeStatePresentation::Reconnecting
                            | RuntimeStatePresentation::NeedsAttention
                    ) {
                    self.runtime_pool
                        .slot(&id)
                        .and_then(|slot| slot.last_online_at_ms)
                        .or_else(|| self.sidebar_mirrors.get(&id).and_then(|m| m.synced_at_ms))
                        .or(runtime.last_connected_at_ms)
                        .map(|ts| format_offline_relative_age(ts, now_ms))
                } else {
                    None
                };
                let issue_note = if self.runtime_pool.pending_home_conflict(&id).is_some() {
                    Some(
                        locale::text(
                            "Remote home in use · click to choose",
                            "远端目录正在使用 · 点击选择",
                            "遠端目錄正在使用 · 點擊選擇",
                        )
                        .to_string(),
                    )
                } else {
                    self.runtime_connect_errors.get(&id).cloned().or_else(|| {
                        self.runtime_pool
                            .slot(&id)
                            .and_then(|slot| slot.last_error.clone())
                    })
                };
                RuntimeListItem {
                    id: id.clone(),
                    name: runtime.display_label(),
                    meta: self.remote_runtime_meta(runtime),
                    transport_tag,
                    is_local: false,
                    os_kind: self.remote_runtime_os_kind(&id),
                    session_count,
                    shortcut_hint: (show_shortcuts && index < 6)
                        .then(|| format!("{shortcut_prefix}{}", index + 2)),
                    state_label: runtime_state_label(state).to_string(),
                    state_tone: tone_of(state),
                    offline_since_label,
                    active: is_active && scope == RuntimeScopeKind::Single,
                    switching: is_switching,
                    can_reconnect,
                    detail_available: true,
                    issue_note,
                }
            })
            .collect();
        for profile in pending_ssh_profiles {
            let is_provisioning = self.is_ssh_profile_provisioning(&profile.id);
            let home_locked = self.pending_ssh_profile_home_locked(&profile.id);
            let last_error = self.pending_ssh_profile_error(&profile.id);
            let state = if is_provisioning {
                RuntimeStatePresentation::Connecting
            } else if home_locked {
                RuntimeStatePresentation::NeedsAttention
            } else if last_error.is_some() {
                RuntimeStatePresentation::Failed
            } else {
                RuntimeStatePresentation::Offline
            };
            let meta = if is_provisioning {
                self.ssh_provisioning_snapshot
                    .as_ref()
                    .filter(|snap| snap.profile_id == profile.id && !snap.status.is_terminal())
                    .map(|snap| FoundationSettings::connection_step_label(snap.step).to_string())
                    .unwrap_or_else(|| {
                        ssh_profile_endpoint_label(&profile, Some(&profile.display_name))
                    })
            } else {
                ssh_profile_endpoint_label(&profile, Some(&profile.display_name))
            };
            let issue_note = if is_provisioning {
                None
            } else if home_locked {
                Some(
                    locale::text(
                        "Remote home in use · click to choose",
                        "远端目录正在使用 · 点击选择",
                        "遠端目錄正在使用 · 點擊選擇",
                    )
                    .to_string(),
                )
            } else {
                last_error
            };
            let offline_since_label = if !is_provisioning && !home_locked && issue_note.is_none() {
                profile
                    .last_connected_at_ms
                    .map(|ts| format_offline_relative_age(ts, now_ms))
            } else {
                None
            };
            remotes.push(RuntimeListItem {
                id: pending_ssh_runtime_id(&profile.id),
                name: profile.display_name.clone(),
                meta,
                transport_tag: Some("SSH".to_string()),
                is_local: false,
                os_kind: vibex_topbar_ui::RuntimeOsKind::from_os_hint(profile.remote_os.as_deref()),
                session_count: None,
                shortcut_hint: None,
                state_label: runtime_state_label(state).to_string(),
                state_tone: tone_of(state),
                offline_since_label,
                active: false,
                switching: is_provisioning,
                can_reconnect: !is_provisioning,
                detail_available: true,
                issue_note,
            });
        }
        let total_count = 1 + remotes.len();

        let (stage, detail) = match self.runtime_manager_stage {
            RuntimeManagerStage::Detail => match self.build_runtime_detail_snapshot() {
                Some(detail) => (RuntimeManagerStageKind::Detail, Some(detail)),
                None => (RuntimeManagerStageKind::List, None),
            },
            RuntimeManagerStage::List => (RuntimeManagerStageKind::List, None),
        };

        RuntimeManagerSnapshot {
            revision,
            locale,
            dark_mode: cx.theme().is_dark(),
            theme_palette: Some(crate::topbar_nsh::build_runtime_manager_theme_palette(cx)),
            appearance: crate::topbar_nsh::current_topbar_appearance(
                self.ui_state.appearance.reduced_motion,
                cx,
            ),
            stage,
            scope,
            online_count,
            total_count,
            all_shortcut_hint: show_shortcuts.then(|| format!("{shortcut_prefix}9")),
            online_shortcut_hint: show_shortcuts.then(|| format!("{shortcut_prefix}8")),
            switch_pending: self.runtime_switch_pending.is_some(),
            runtime_note: self.runtime_note.clone(),
            local_runtime,
            local_attached_owner,
            remotes: Arc::from(remotes),
            detail,
        }
    }

    pub(in crate::app) fn build_runtime_detail_snapshot(
        &self,
    ) -> Option<vibex_topbar_ui::RuntimeDetailSnapshot> {
        use vibex_topbar_ui::{
            RuntimeDetailSnapshot, RuntimeHomeConflictPolicyKind, RuntimeMacosLifecycleKind,
            RuntimeTechDetailItem, RuntimeTone, RuntimeUpgradePolicyKind,
        };

        let id = self.runtime_manager_target.clone()?;
        if let Some(profile_id) = parse_pending_ssh_runtime_id(&id) {
            let profile = self.ssh_profile_by_id(profile_id)?;
            let name = profile.display_name.clone();
            let is_provisioning = self.is_ssh_profile_provisioning(profile_id);
            let home_locked = self.pending_ssh_profile_home_locked(profile_id);
            let last_error = self.pending_ssh_profile_error(profile_id);
            let state = if is_provisioning {
                RuntimeStatePresentation::Connecting
            } else if home_locked {
                RuntimeStatePresentation::NeedsAttention
            } else if last_error.is_some() {
                RuntimeStatePresentation::Failed
            } else {
                RuntimeStatePresentation::Offline
            };
            let state_tone = match state {
                RuntimeStatePresentation::Ready => RuntimeTone::Success,
                RuntimeStatePresentation::Connecting
                | RuntimeStatePresentation::Reconnecting
                | RuntimeStatePresentation::Degraded
                | RuntimeStatePresentation::NeedsAttention => RuntimeTone::Warning,
                RuntimeStatePresentation::Offline
                | RuntimeStatePresentation::Revoked
                | RuntimeStatePresentation::Failed
                | RuntimeStatePresentation::Incompatible => RuntimeTone::Danger,
                RuntimeStatePresentation::Stopped | RuntimeStatePresentation::Paused => {
                    RuntimeTone::Muted
                }
            };
            let base_kind = locale::text("Remote runtime", "远程运行时", "遠端執行階段");
            let type_label = match profile
                .runtime_version
                .as_deref()
                .map(str::trim)
                .filter(|version| !version.is_empty())
            {
                Some(version) => format!("SSH · {base_kind} · v{version}"),
                None => format!("SSH · {base_kind}"),
            };
            let endpoint_label = Some((
                locale::text("Host", "主机", "主機").to_string(),
                ssh_profile_endpoint_label(&profile, Some(&name)),
            ));
            let last_connected = profile
                .last_connected_at_ms
                .map(relative_time_label)
                .unwrap_or_else(|| locale::text("Never", "从未", "從未").to_string());
            let home_conflict_policy = Some(match profile.home_conflict_policy {
                RemoteHomeConflictPolicy::Ask => RuntimeHomeConflictPolicyKind::Ask,
                RemoteHomeConflictPolicy::Attach => RuntimeHomeConflictPolicyKind::Attach,
                RemoteHomeConflictPolicy::TakeOver => RuntimeHomeConflictPolicyKind::TakeOver,
            });
            let ssh_upgrade_policy = Some(match profile.upgrade_policy {
                SshUpgradePolicy::Notify => RuntimeUpgradePolicyKind::Notify,
                SshUpgradePolicy::WhenIdle => RuntimeUpgradePolicyKind::WhenIdle,
                SshUpgradePolicy::Pinned => RuntimeUpgradePolicyKind::Pin,
            });
            let macos_lifecycle = profile
                .remote_os
                .as_deref()
                .is_some_and(|os| {
                    matches!(
                        os.trim().to_ascii_lowercase().as_str(),
                        "macos" | "mac" | "osx" | "darwin"
                    )
                })
                .then_some(match profile.macos_lifecycle {
                    SshMacOsLifecycle::Nohup => RuntimeMacosLifecycleKind::Nohup,
                    SshMacOsLifecycle::LaunchAgent => RuntimeMacosLifecycleKind::LaunchAgent,
                });
            let tech_details = vec![RuntimeTechDetailItem {
                key: "home".to_string(),
                label: locale::text("Data dir", "数据目录", "資料目錄").to_string(),
                value: profile.runtime_home_path(),
                copyable: true,
            }];
            let auto_connect = self
                .ssh_data_dir_reconnects
                .get(profile_id)
                .and_then(|state| state.previous_auto_connect)
                .unwrap_or(true);
            let reconnect_progress = self.pending_ssh_profile_progress_label(profile_id);
            let data_dir_summary = Some(profile.runtime_home_path());
            let home_conflict_notice = (!is_provisioning && home_locked)
                .then(|| self.pending_ssh_profile_home_conflict_notice(&profile));
            let last_error = if is_provisioning || home_locked {
                None
            } else {
                last_error
            };
            return Some(RuntimeDetailSnapshot {
                runtime_id: id,
                name: name.clone(),
                is_local: false,
                is_active: false,
                is_ssh: true,
                is_wsl: false,
                auto_connect,
                can_reconnect: !is_provisioning,
                can_disconnect: is_provisioning,
                is_connecting: is_provisioning,
                reconnect_progress,
                data_dir_summary,
                home_conflict_notice,
                state_label: runtime_state_label(state).to_string(),
                state_tone,
                type_label,
                endpoint_label,
                session_summary: None,
                compatibility: None,
                missing_capabilities: None,
                last_connected,
                last_error,
                ssh_upgrade_running: false,
                ssh_upgrade_error: None,
                ssh_uninstall_running: false,
                ssh_uninstall_error: None,
                home_conflict_policy,
                ssh_upgrade_policy,
                macos_lifecycle,
                show_update_runtime: false,
                show_update_vibex: false,
                tech_details,
                can_edit_ssh: true,
                can_uninstall_ssh: false,
                can_remove: true,
                remove_title: self.runtime_remove_title(&name),
                rename_pending: false,
            });
        }
        let is_local = id == LOCAL_RUNTIME_ID;
        let runtime = self.runtime_registry.remote(&id).cloned();
        if !is_local && runtime.is_none() {
            return None;
        }
        let name = runtime
            .as_ref()
            .map(RegisteredRuntime::display_label)
            .unwrap_or_else(|| self.local_runtime_label());
        let state = self.runtime_state(if is_local {
            RuntimeTarget::Local
        } else {
            RuntimeTarget::Remote(id.as_str())
        });
        let state_tone = match state {
            RuntimeStatePresentation::Ready => RuntimeTone::Success,
            RuntimeStatePresentation::Connecting
            | RuntimeStatePresentation::Reconnecting
            | RuntimeStatePresentation::Degraded
            | RuntimeStatePresentation::NeedsAttention => RuntimeTone::Warning,
            RuntimeStatePresentation::Offline
            | RuntimeStatePresentation::Revoked
            | RuntimeStatePresentation::Failed
            | RuntimeStatePresentation::Incompatible => RuntimeTone::Danger,
            RuntimeStatePresentation::Stopped | RuntimeStatePresentation::Paused => {
                RuntimeTone::Muted
            }
        };
        let is_active = self.runtime_registry.active_runtime_id() == id;
        let upgrade_profile = if is_local {
            None
        } else {
            self.ssh_profile_for_runtime(&id)
        };
        let is_ssh = upgrade_profile.is_some();
        let is_wsl = !is_local && self.wsl_runtime_labels.contains_key(id.as_str());
        let compatibility_report = self.runtime_compatibility.get(id.as_str()).cloned();

        let base_kind = match (
            is_local,
            runtime.as_ref().map(RegisteredRuntime::server_kind),
        ) {
            (true, _) => locale::text("This device", "本机", "本機"),
            (false, Some(vibex_core::RemoteServerKind::Desktop)) => {
                locale::text("Desktop", "桌面端", "桌面版")
            }
            (false, Some(vibex_core::RemoteServerKind::Headless)) => {
                locale::text("Headless server", "无头服务器", "無頭伺服器")
            }
            (false, _) => locale::text("Remote runtime", "远程运行时", "遠端執行階段"),
        };
        let type_label = if let Some(profile) = upgrade_profile.as_ref() {
            match profile
                .runtime_version
                .as_deref()
                .map(str::trim)
                .filter(|version| !version.is_empty())
            {
                Some(version) => format!("SSH · {base_kind} · v{version}"),
                None => format!("SSH · {base_kind}"),
            }
        } else if let Some(distro) = self.wsl_runtime_labels.get(id.as_str()) {
            format!("WSL · {distro}")
        } else {
            base_kind.to_string()
        };

        let endpoint_label = if let Some(profile) = upgrade_profile.as_ref() {
            Some((
                locale::text("Host", "主机", "主機").to_string(),
                ssh_profile_endpoint_label(profile, Some(&name)),
            ))
        } else if is_local {
            let meta = self.local_runtime_meta();
            (!meta.trim().is_empty())
                .then(|| (locale::text("Device", "设备", "裝置").to_string(), meta))
        } else {
            runtime.as_ref().map(|rt| {
                (
                    locale::text("Address", "地址", "位址").to_string(),
                    runtime_address_label(&rt.credential),
                )
            })
        };

        let compatibility = compatibility_report.as_ref().map(|report| {
            let mut detail = runtime_compatibility_label(report.state).to_string();
            if !report.reasons.is_empty() {
                detail.push_str(&format!(" ({})", report.reasons.join(", ")));
            }
            let tone = match report.state {
                crate::ssh_connection::compat::RuntimeCompatibility::Compatible => {
                    RuntimeTone::Success
                }
                crate::ssh_connection::compat::RuntimeCompatibility::UpdateRecommended => {
                    RuntimeTone::Warning
                }
                crate::ssh_connection::compat::RuntimeCompatibility::UpdateRequired
                | crate::ssh_connection::compat::RuntimeCompatibility::DesktopUpdateRequired
                | crate::ssh_connection::compat::RuntimeCompatibility::Incompatible => {
                    RuntimeTone::Danger
                }
            };
            (detail, tone)
        });

        let missing_capabilities = compatibility_report
            .as_ref()
            .filter(|report| !report.missing_capabilities.is_empty())
            .map(|report| report.missing_capabilities.join(", "));

        let last_connected = runtime
            .as_ref()
            .map(|rt| {
                rt.last_connected_at_ms
                    .map(relative_time_label)
                    .unwrap_or_else(|| locale::text("Never", "从未", "從未").to_string())
            })
            .unwrap_or_else(|| {
                locale::text("Active locally", "本地运行中", "本機執行中").to_string()
            });

        let last_error = self.runtime_connect_errors.get(&id).cloned();

        let home_conflict_policy =
            upgrade_profile
                .as_ref()
                .map(|profile| match profile.home_conflict_policy {
                    RemoteHomeConflictPolicy::Ask => RuntimeHomeConflictPolicyKind::Ask,
                    RemoteHomeConflictPolicy::Attach => RuntimeHomeConflictPolicyKind::Attach,
                    RemoteHomeConflictPolicy::TakeOver => RuntimeHomeConflictPolicyKind::TakeOver,
                });

        let ssh_upgrade_policy =
            upgrade_profile
                .as_ref()
                .map(|profile| match profile.upgrade_policy {
                    SshUpgradePolicy::Notify => RuntimeUpgradePolicyKind::Notify,
                    SshUpgradePolicy::WhenIdle => RuntimeUpgradePolicyKind::WhenIdle,
                    SshUpgradePolicy::Pinned => RuntimeUpgradePolicyKind::Pin,
                });

        let macos_lifecycle = upgrade_profile.as_ref().and_then(|profile| {
            profile
                .remote_os
                .as_deref()
                .is_some_and(|os| {
                    matches!(
                        os.trim().to_ascii_lowercase().as_str(),
                        "macos" | "mac" | "osx" | "darwin"
                    )
                })
                .then_some(match profile.macos_lifecycle {
                    SshMacOsLifecycle::Nohup => RuntimeMacosLifecycleKind::Nohup,
                    SshMacOsLifecycle::LaunchAgent => RuntimeMacosLifecycleKind::LaunchAgent,
                })
        });

        let show_update_runtime = upgrade_profile
            .as_ref()
            .zip(compatibility_report.as_ref())
            .is_some_and(|(profile, report)| {
                profile.upgrade_policy != SshUpgradePolicy::Pinned
                    && matches!(
                        report.state,
                        crate::ssh_connection::compat::RuntimeCompatibility::UpdateRecommended
                            | crate::ssh_connection::compat::RuntimeCompatibility::UpdateRequired
                    )
            });
        let show_update_vibex = compatibility_report.as_ref().is_some_and(|report| {
            report.state
                == crate::ssh_connection::compat::RuntimeCompatibility::DesktopUpdateRequired
        });

        let mut tech_details = Vec::new();
        if let Some(rt) = runtime.as_ref() {
            if upgrade_profile.is_some() {
                let tunnel_url = self
                    .runtime_pool
                    .allocated_port_for(&rt.id)
                    .map(|port| {
                        crate::runtime_pool::rewrite_url_port(
                            &rt.credential.record.server_url,
                            port,
                        )
                    })
                    .unwrap_or_else(|| rt.credential.record.server_url.clone());
                tech_details.push(RuntimeTechDetailItem {
                    key: "tunnel".to_string(),
                    label: locale::text("Tunnel", "本地隧道", "本機通道").to_string(),
                    value: tunnel_url,
                    copyable: true,
                });
            }
            tech_details.push(RuntimeTechDetailItem {
                key: "server-id".to_string(),
                label: locale::text("Server ID", "服务器 ID", "伺服器 ID").to_string(),
                value: rt.id.clone(),
                copyable: true,
            });
            let cert_value = rt
                .credential
                .pinned_tls_certificate_der
                .as_deref()
                .and_then(pinned_certificate_fingerprint)
                .unwrap_or_else(|| {
                    locale::text("System roots", "系统根证书", "系統根憑證").to_string()
                });
            tech_details.push(RuntimeTechDetailItem {
                key: "cert".to_string(),
                label: locale::text("Certificate", "证书指纹", "憑證指紋").to_string(),
                value: cert_value,
                copyable: true,
            });
            if let Some(profile) = upgrade_profile.as_ref() {
                tech_details.push(RuntimeTechDetailItem {
                    key: "home".to_string(),
                    label: locale::text("Data dir", "数据目录", "資料目錄").to_string(),
                    value: profile.runtime_home_path(),
                    copyable: true,
                });
            }
        }

        let auto_connect = runtime.as_ref().is_none_or(|rt| rt.auto_connect);
        let pool_state = self.runtime_pool.state(&id);
        let can_reconnect = !is_local
            && self.runtime_switch_pending.as_deref() != Some(id.as_str())
            && (pool_state.is_some_and(RuntimeConnectionState::can_reconnect)
                || matches!(
                    state,
                    RuntimeStatePresentation::Offline
                        | RuntimeStatePresentation::Stopped
                        | RuntimeStatePresentation::Paused
                        | RuntimeStatePresentation::NeedsAttention
                        | RuntimeStatePresentation::Failed
                ));
        let can_disconnect = !is_local
            && (pool_state.is_some_and(|s| s.is_online() || s.is_connecting_or_reconnecting())
                || (is_active && self.remote_client.is_some()));

        let session_count = if is_active {
            Some(self.active_runtime_session_count())
        } else {
            self.sidebar_mirrors.visible_session_count(&id)
        };
        let session_summary = session_count.map(|count| {
            if count == 1 {
                locale::text("1 session", "1 个会话", "1 個會話").to_string()
            } else {
                locale::text("{} sessions", "{} 个会话", "{} 個會話")
                    .replace("{}", &count.to_string())
            }
        });

        let is_connecting = !is_local
            && matches!(
                state,
                RuntimeStatePresentation::Connecting | RuntimeStatePresentation::Reconnecting
            );
        let has_pending_home_conflict =
            !is_local && self.runtime_pool.pending_home_conflict(&id).is_some();
        let reconnect_progress = is_connecting.then(|| {
            self.runtime_note
                .clone()
                .unwrap_or_else(|| runtime_state_label(state).to_string())
        });
        let home_conflict_notice = has_pending_home_conflict.then(|| {
            upgrade_profile
                .as_ref()
                .map(|profile| self.pending_ssh_profile_home_conflict_notice(profile))
                .unwrap_or_else(|| {
                    locale::text(
                        "This data directory is in use on the remote host.",
                        "所选数据目录正被远端主机上的另一个 Vibex 实例占用。",
                        "所選資料目錄正被遠端主機上的另一個 Vibex 執行個體佔用。",
                    )
                    .to_string()
                })
        });
        let last_error = if has_pending_home_conflict {
            None
        } else {
            last_error
        };

        Some(RuntimeDetailSnapshot {
            runtime_id: id,
            name: name.clone(),
            is_local,
            is_active,
            is_ssh,
            is_wsl,
            auto_connect,
            can_reconnect,
            can_disconnect,
            is_connecting,
            reconnect_progress,
            data_dir_summary: None,
            home_conflict_notice,
            state_label: runtime_state_label(state).to_string(),
            state_tone,
            type_label,
            endpoint_label,
            session_summary,
            compatibility,
            missing_capabilities,
            last_connected,
            last_error,
            ssh_upgrade_running: is_ssh && self.ssh_maintenance.upgrade_running,
            ssh_upgrade_error: is_ssh
                .then(|| self.ssh_maintenance.upgrade_error.clone())
                .flatten(),
            ssh_uninstall_running: is_ssh && self.ssh_maintenance.uninstall_running,
            ssh_uninstall_error: is_ssh
                .then(|| self.ssh_maintenance.uninstall_error.clone())
                .flatten(),
            home_conflict_policy,
            ssh_upgrade_policy,
            macos_lifecycle,
            show_update_runtime,
            show_update_vibex,
            tech_details,
            can_edit_ssh: is_ssh,
            can_uninstall_ssh: is_ssh,
            can_remove: runtime.is_some(),
            remove_title: self.runtime_remove_title(&name),
            rename_pending: self.runtime_rename_task.is_some(),
        })
    }

    pub(in crate::app) fn ensure_runtime_manager_nsh(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let reduced_motion = self.ui_state.appearance.reduced_motion;
        if let Some(host) = self.runtime_manager_nsh.as_ref()
            && host.env.needs_font_table_reset(cx)
            && let Some(old) = self.runtime_manager_nsh.take()
        {
            old.view.read(cx).stop();
        }

        if self.runtime_manager_nsh.is_none() {
            let initial = self.build_runtime_manager_snapshot(1, cx);
            let (bridge, mut cmd_rx) = vibex_topbar_ui::RuntimeManagerBridge::new(initial.clone());
            let (view, env) = crate::topbar_nsh::mount_topbar_nsh_view::<
                vibex_topbar_ui::RuntimeManagerRoot,
                _,
                _,
            >(
                "vibex-runtime-manager",
                bridge.clone(),
                reduced_motion,
                window,
                cx,
            );
            let command_task = cx.spawn_in(window, async move |entity, cx| {
                use futures_util::StreamExt as _;
                while let Some(cmd) = cmd_rx.next().await {
                    let _ = entity.update_in(cx, |this, window, cx| {
                        this.handle_runtime_manager_command(cmd, window, cx);
                    });
                }
            });
            self.runtime_manager_nsh = Some(crate::topbar_nsh::RuntimeManagerNshHost {
                view,
                bridge,
                env,
                last_snapshot: initial,
                _command_task: command_task,
            });
            return;
        }

        let Some(mut host) = self.runtime_manager_nsh.take() else {
            return;
        };
        let env_changed = host.env.sync(&host.view, reduced_motion, cx);
        let mut next = self.build_runtime_manager_snapshot(host.last_snapshot.revision, cx);
        if env_changed || next != host.last_snapshot {
            next.revision = host.env.next_revision();
            host.bridge.push_snapshot(next.clone());
            host.last_snapshot = next;
        }
        self.runtime_manager_nsh = Some(host);
    }

    pub(in crate::app) fn handle_runtime_manager_command(
        &mut self,
        cmd: vibex_topbar_ui::RuntimeManagerCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use vibex_topbar_ui::{
            RuntimeHomeConflictPolicyKind, RuntimeMacosLifecycleKind, RuntimeManagerCommand,
            RuntimeUpgradePolicyKind,
        };

        match cmd {
            RuntimeManagerCommand::OpenDocs => {
                cx.open_url(DOCS_SELF_HOSTED_SERVER_URL);
            }
            RuntimeManagerCommand::SwitchRuntime(id) => {
                if let Some(profile_id) = parse_pending_ssh_runtime_id(&id).map(str::to_string) {
                    if !self.is_ssh_profile_provisioning(&profile_id) {
                        if self.try_open_pending_ssh_home_conflict(&profile_id, cx) {
                            return;
                        }
                        self.close_runtime_manager(cx);
                        if let Some(state) = self.ssh_data_dir_reconnects.get_mut(&profile_id) {
                            state.last_error = None;
                        }
                        self.settings_view.update(cx, |settings, _| {
                            if settings
                                .connections_progress_dismissed
                                .as_ref()
                                .is_some_and(|(pid, _)| pid == &profile_id)
                            {
                                settings.connections_progress_dismissed = None;
                            }
                        });
                        self.reconnect_ssh_connection(profile_id, cx);
                    } else {
                        self.close_runtime_manager(cx);
                    }
                } else {
                    self.select_single_runtime_scope(id, cx);
                }
            }
            RuntimeManagerCommand::SetScopeSingle => {
                let active_id = self.runtime_registry.active_runtime_id().to_string();
                self.set_sidebar_runtime_scope(
                    SidebarRuntimeScope::Single {
                        runtime_id: active_id,
                    },
                    cx,
                );
            }
            RuntimeManagerCommand::SetScopeAll => {
                self.set_sidebar_runtime_scope(SidebarRuntimeScope::All, cx);
            }
            RuntimeManagerCommand::SetScopeOnline => {
                self.set_sidebar_runtime_scope(SidebarRuntimeScope::Online, cx);
            }
            RuntimeManagerCommand::OpenDetail(id) => {
                self.open_runtime_detail(id, cx);
            }
            RuntimeManagerCommand::BackToList => {
                self.runtime_manager_stage = RuntimeManagerStage::List;
                self.runtime_manager_target = None;
                self.clear_runtime_detail_modes();
                cx.notify();
            }
            RuntimeManagerCommand::TakeOverLocalHome => {
                self.close_runtime_manager(cx);
                self.take_over_local_home_from_ui(true, cx);
            }
            RuntimeManagerCommand::OpenAddSettings => {
                self.open_remote_instances_settings(window, cx);
            }
            RuntimeManagerCommand::OpenUpdateVibex => {
                self.close_runtime_manager(cx);
                self.open_settings_section(SettingsSection::About, window, cx);
            }
            RuntimeManagerCommand::RenameRuntime { runtime_id, name } => {
                if let Some(profile_id) =
                    parse_pending_ssh_runtime_id(&runtime_id).map(str::to_string)
                {
                    self.rename_pending_ssh_profile(&profile_id, name, cx);
                } else {
                    self.commit_runtime_rename(runtime_id, name, cx);
                }
            }
            RuntimeManagerCommand::EditSshProfile(runtime_id) => {
                if let Some(profile) = self.ssh_profile_for_runtime_or_pending(&runtime_id) {
                    self.open_ssh_profile_edit_dialog(&profile, None, window, cx);
                }
            }
            RuntimeManagerCommand::SetHomeConflictPolicy { runtime_id, policy } => {
                if let Some(profile) = self.ssh_profile_for_runtime_or_pending(&runtime_id) {
                    let mapped = match policy {
                        RuntimeHomeConflictPolicyKind::Ask => RemoteHomeConflictPolicy::Ask,
                        RuntimeHomeConflictPolicyKind::Attach => RemoteHomeConflictPolicy::Attach,
                        RuntimeHomeConflictPolicyKind::TakeOver => {
                            RemoteHomeConflictPolicy::TakeOver
                        }
                    };
                    self.set_ssh_home_conflict_policy(&profile.id, mapped, cx);
                }
            }
            RuntimeManagerCommand::SetSshUpgradePolicy { runtime_id, policy } => {
                if let Some(profile) = self.ssh_profile_for_runtime_or_pending(&runtime_id) {
                    let mapped = match policy {
                        RuntimeUpgradePolicyKind::Notify => SshUpgradePolicy::Notify,
                        RuntimeUpgradePolicyKind::WhenIdle => SshUpgradePolicy::WhenIdle,
                        RuntimeUpgradePolicyKind::Pin => SshUpgradePolicy::Pinned,
                    };
                    self.set_ssh_upgrade_policy(&profile.id, mapped, cx);
                }
            }
            RuntimeManagerCommand::SetMacosLifecycle { runtime_id, mode } => {
                if let Some(profile) = self.ssh_profile_for_runtime_or_pending(&runtime_id) {
                    let mapped = match mode {
                        RuntimeMacosLifecycleKind::Nohup => SshMacOsLifecycle::Nohup,
                        RuntimeMacosLifecycleKind::LaunchAgent => SshMacOsLifecycle::LaunchAgent,
                    };
                    self.set_macos_lifecycle(&profile.id, mapped, cx);
                }
            }
            RuntimeManagerCommand::ConfirmUpgradeSsh(runtime_id) => {
                if let Some(profile) = self.ssh_profile_for_runtime(&runtime_id) {
                    self.start_ssh_runtime_upgrade(profile.id, cx);
                }
            }
            RuntimeManagerCommand::DismissSshUpgradeError => {
                self.ssh_maintenance.upgrade_error = None;
                cx.notify();
            }
            RuntimeManagerCommand::ConfirmUninstallSsh {
                runtime_id,
                remove_home,
            } => {
                if let Some(profile) = self.ssh_profile_for_runtime(&runtime_id) {
                    self.uninstall_ssh_runtime(profile.id, remove_home, cx);
                }
            }
            RuntimeManagerCommand::DismissSshUninstallError => {
                self.ssh_maintenance.uninstall_error = None;
                cx.notify();
            }
            RuntimeManagerCommand::ReconnectRuntime(runtime_id) => {
                if let Some(profile_id) =
                    parse_pending_ssh_runtime_id(&runtime_id).map(str::to_string)
                {
                    if self.try_open_pending_ssh_home_conflict(&profile_id, cx) {
                        return;
                    }
                    if let Some(state) = self.ssh_data_dir_reconnects.get_mut(&profile_id) {
                        state.last_error = None;
                    }
                    self.settings_view.update(cx, |settings, _| {
                        if settings
                            .connections_progress_dismissed
                            .as_ref()
                            .is_some_and(|(pid, _)| pid == &profile_id)
                        {
                            settings.connections_progress_dismissed = None;
                        }
                    });
                    self.reconnect_ssh_connection(profile_id, cx);
                } else {
                    self.reconnect_pooled_runtime(runtime_id, cx);
                }
            }
            RuntimeManagerCommand::DisconnectRuntime(runtime_id) => {
                if let Some(profile_id) = parse_pending_ssh_runtime_id(&runtime_id) {
                    if self.is_ssh_profile_provisioning(profile_id) {
                        self.cancel_ssh_provisioning(cx);
                    }
                } else {
                    self.disconnect_pooled_runtime(runtime_id, cx);
                }
            }
            RuntimeManagerCommand::SetAutoConnect {
                runtime_id,
                enabled,
            } => {
                if let Some(profile_id) = parse_pending_ssh_runtime_id(&runtime_id) {
                    if let Some(state) = self.ssh_data_dir_reconnects.get_mut(profile_id) {
                        state.previous_auto_connect = Some(enabled);
                    }
                    cx.notify();
                } else {
                    self.set_runtime_auto_connect(runtime_id, enabled, cx);
                }
            }
            RuntimeManagerCommand::ConfirmRemoveRuntime(runtime_id) => {
                if let Some(profile_id) =
                    parse_pending_ssh_runtime_id(&runtime_id).map(str::to_string)
                {
                    self.remove_pending_ssh_profile(&profile_id, cx);
                } else {
                    self.remove_runtime(runtime_id, cx);
                }
            }
            RuntimeManagerCommand::CopyText { value, .. } => {
                cx.write_to_clipboard(ClipboardItem::new_string(value));
            }
            RuntimeManagerCommand::Close => {
                self.close_runtime_manager(cx);
            }
        }
    }

    pub(in crate::app) fn set_ssh_upgrade_policy(
        &mut self,
        profile_id: &str,
        policy: SshUpgradePolicy,
        cx: &mut Context<Self>,
    ) {
        let Some(config) = self.config.as_ref() else {
            return;
        };
        let store = SshProfileStore::at_home(&config.home_dir);
        let Ok(mut profiles) = store.load() else {
            return;
        };
        let Some(profile) = profiles.iter_mut().find(|profile| profile.id == profile_id) else {
            return;
        };
        if profile.upgrade_policy == policy {
            return;
        }
        profile.upgrade_policy = policy;
        if store.save(&profiles).is_ok() {
            self.ssh_profiles = profiles;
            cx.notify();
        }
    }

    pub(in crate::app) fn set_macos_lifecycle(
        &mut self,
        profile_id: &str,
        lifecycle: SshMacOsLifecycle,
        cx: &mut Context<Self>,
    ) {
        let Some(config) = self.config.as_ref() else {
            return;
        };
        let store = SshProfileStore::at_home(&config.home_dir);
        let Ok(mut profiles) = store.load() else {
            return;
        };
        let Some(profile) = profiles.iter_mut().find(|profile| profile.id == profile_id) else {
            return;
        };
        if profile.macos_lifecycle == lifecycle {
            return;
        }
        profile.macos_lifecycle = lifecycle;
        if store.save(&profiles).is_ok() {
            self.ssh_profiles = profiles;
            cx.notify();
        }
    }

    pub(in crate::app) fn set_ssh_home_conflict_policy(
        &mut self,
        profile_id: &str,
        policy: RemoteHomeConflictPolicy,
        cx: &mut Context<Self>,
    ) {
        let Some(config) = self.config.as_ref() else {
            return;
        };
        let store = SshProfileStore::at_home(&config.home_dir);
        let Ok(mut profiles) = store.load() else {
            return;
        };
        let Some(profile) = profiles.iter_mut().find(|profile| profile.id == profile_id) else {
            return;
        };
        if profile.home_conflict_policy == policy {
            return;
        }
        profile.home_conflict_policy = policy;
        let updated_profile = profile.clone();
        if store.save(&profiles).is_ok() {
            self.ssh_profiles = profiles;
            // If this profile has a parked (non-active) tunnel open, close it so
            // the next switch honors the newly chosen connection mode instead of
            // reusing a forward built under the previous strategy.
            let is_active_remote = self.remote_client.as_ref().is_some_and(|client| {
                updated_profile.registered_runtime_id.as_deref() == Some(client.runtime_id.as_str())
            });
            let tunnel_matches_profile = self.ssh_tunnel_spec.as_ref().is_some_and(|spec| {
                spec.local_port == updated_profile.local_tunnel_port
                    && spec.destination == updated_profile.ssh_destination()
            });
            if !is_active_remote && tunnel_matches_profile {
                self.ssh_tunnel = None;
                self.ssh_tunnel_spec = None;
                self.ssh_tunnel_generation = self.ssh_tunnel_generation.wrapping_add(1);
                self.ssh_tunnel_task = None;
            }
            cx.notify();
        }
    }

    /// `locale::text` needs a `'static` string, so a title that interpolates
    /// the runtime's name writes each locale out.
    pub(in crate::app) fn runtime_remove_title(&self, label: &str) -> String {
        match self.resolved_locale() {
            locale::ResolvedLocale::ZhCn => format!("移除“{label}”？"),
            locale::ResolvedLocale::ZhTw => format!("移除「{label}」？"),
            locale::ResolvedLocale::En => format!("Remove \u{201c}{label}\u{201d}?"),
            locale => vibex_ui::locale_copy::fill(
                locale.shared(),
                "Remove \u{201c}{label}\u{201d}?",
                &[("label", label.to_string())],
            ),
        }
    }

    /// The embedded runtime's label: the name it publishes, which defaults to
    /// this machine's device name. The generic phrase is only a last resort for
    /// a runtime that never answered.
    pub(in crate::app) fn local_runtime_label(&self) -> String {
        self.local_runtime_name
            .clone()
            .or_else(|| {
                self.config
                    .as_ref()
                    .map(|config| config.remote_gateway.service.service_name.clone())
            })
            .map(|name| name.trim().to_string())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| locale::text("This device", "本机", "本機").to_string())
    }

    /// A row's second line carries identity only. The live state belongs to the
    /// row's status lane and the last connection to the detail stage, so
    /// repeating either here would say the same thing twice in one row.
    pub(in crate::app) fn local_runtime_meta(&self) -> String {
        let base = self
            .config
            .as_ref()
            .and_then(|config| config.home_dir.file_name())
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default();
        if let Some(attached) = self.local_attached.as_ref() {
            let suffix = match attached.owner_kind {
                HomeOwnerKind::Server => locale::text(
                    "Hosted by background server",
                    "后台服务托管",
                    "背景服務託管",
                ),
                HomeOwnerKind::Tui => locale::text("Hosted by TUI", "TUI 托管", "TUI 託管"),
                HomeOwnerKind::Desktop => locale::text("Attached locally", "本地附着", "本機附著"),
            };
            if base.is_empty() {
                suffix.to_string()
            } else {
                format!("{base} · {suffix}")
            }
        } else {
            base
        }
    }

    pub(in crate::app) fn remote_runtime_meta(&self, runtime: &RegisteredRuntime) -> String {
        let identity = if let Some(distro) = self.wsl_runtime_labels.get(runtime.id.as_str()) {
            format!("WSL · {distro}")
        } else if let Some(profile) = self.ssh_profile_for_runtime(&runtime.id) {
            format!(
                "SSH · {}",
                ssh_profile_endpoint_label(&profile, Some(&runtime.display_label()))
            )
        } else {
            runtime_address_label(&runtime.credential)
        };
        // A failed pairing is the one runtime fact with no other home on the
        // row: the status lane says `Not connected` either way, so the reason
        // has to ride the identity line or be lost until the detail stage.
        if self
            .runtime_connect_errors
            .contains_key(runtime.id.as_str())
        {
            return format!(
                "{identity} · {}",
                locale::text("last attempt failed", "上次连接失败", "上次連線失敗")
            );
        }
        if let Some(report) = self.runtime_compatibility.get(runtime.id.as_str())
            && report.state != crate::ssh_connection::compat::RuntimeCompatibility::Compatible
        {
            return format!("{identity} · {}", runtime_compatibility_label(report.state));
        }
        identity
    }

    /// Returns the display name of the remote instance that is either active
    /// right now or being switched to, so the title bar immediately shifts into
    /// its remote pill when a connection starts.
    pub(in crate::app) fn active_or_pending_remote_label(&self) -> Option<String> {
        if let Some(pending_id) = self.runtime_switch_pending.as_deref()
            && pending_id != LOCAL_RUNTIME_ID
        {
            return self
                .runtime_registry
                .remote(pending_id)
                .map(RegisteredRuntime::display_label)
                .or_else(|| Some(pending_id.to_string()));
        }
        if let Some(profile) = self.active_reconnecting_single_scope_ssh_profile() {
            return Some(profile.display_name);
        }
        if self.runtime_registry.is_local_active() {
            return None;
        }
        let id = self.runtime_registry.active_runtime_id();
        self.runtime_registry
            .remote(id)
            .map(RegisteredRuntime::display_label)
            .or_else(|| Some(id.to_string()))
    }

    /// The active runtime's user-visible state, with a label that never relies
    /// on the dot's color alone.
    pub(in crate::app) fn active_runtime_presentation(
        &self,
        _cx: &App,
    ) -> (RuntimeStatePresentation, String) {
        if let Some(pending_id) = self.runtime_switch_pending.as_deref()
            && pending_id != LOCAL_RUNTIME_ID
        {
            let state = self.runtime_state(RuntimeTarget::Remote(pending_id));
            let label = self
                .runtime_registry
                .remote(pending_id)
                .map(RegisteredRuntime::display_label)
                .unwrap_or_else(|| pending_id.to_string());
            return (state, format!("{label} · {}", runtime_state_label(state)));
        }
        if let Some(profile) = self.active_reconnecting_single_scope_ssh_profile() {
            let state = RuntimeStatePresentation::Connecting;
            return (
                state,
                format!("{} · {}", profile.display_name, runtime_state_label(state)),
            );
        }
        if self.runtime_registry.is_local_active() {
            let state = self.runtime_state(RuntimeTarget::Local);
            return (
                state,
                format!(
                    "{} · {}",
                    self.local_runtime_label(),
                    runtime_state_label(state)
                ),
            );
        }
        let id = self.runtime_registry.active_runtime_id().to_string();
        let state = self.runtime_state(RuntimeTarget::Remote(id.as_str()));
        let label = self
            .runtime_registry
            .remote(&id)
            .map(|runtime| runtime.display_label())
            .unwrap_or_default();
        (state, format!("{label} · {}", runtime_state_label(state)))
    }

    pub(in crate::app) fn runtime_state(
        &self,
        target: RuntimeTarget<'_>,
    ) -> RuntimeStatePresentation {
        match target {
            RuntimeTarget::Local => {
                if let Some(attached) = self.local_attached.as_ref() {
                    return match attached.backend.connection_state().state {
                        RemoteConnectionState::Online => RuntimeStatePresentation::Ready,
                        RemoteConnectionState::Degraded => RuntimeStatePresentation::Degraded,
                        RemoteConnectionState::Reconnecting => {
                            RuntimeStatePresentation::Reconnecting
                        }
                        RemoteConnectionState::Offline => RuntimeStatePresentation::Offline,
                        RemoteConnectionState::Revoked => RuntimeStatePresentation::Revoked,
                        RemoteConnectionState::Incompatible => {
                            RuntimeStatePresentation::Incompatible
                        }
                        RemoteConnectionState::Idle
                        | RemoteConnectionState::Resolving
                        | RemoteConnectionState::Probing
                        | RemoteConnectionState::Connecting
                        | RemoteConnectionState::Authenticating
                        | RemoteConnectionState::Syncing => RuntimeStatePresentation::Connecting,
                    };
                }
                let running = self.runtime.is_some();
                match (&self.runtime_status, running) {
                    (RuntimeStatus::Starting, _) => RuntimeStatePresentation::Connecting,
                    (RuntimeStatus::Failed { .. }, _) => RuntimeStatePresentation::Failed,
                    (RuntimeStatus::HomeLocked { .. }, _) => RuntimeStatePresentation::Degraded,
                    (
                        RuntimeStatus::Yielded {
                            awaiting_successor: true,
                            ..
                        },
                        _,
                    ) => RuntimeStatePresentation::Connecting,
                    (
                        RuntimeStatus::Yielded {
                            awaiting_successor: false,
                            ..
                        },
                        _,
                    ) => RuntimeStatePresentation::Stopped,
                    (RuntimeStatus::Ready, true) => RuntimeStatePresentation::Ready,
                    (RuntimeStatus::Ready, false) => RuntimeStatePresentation::Stopped,
                }
            }
            RuntimeTarget::Remote(id) => {
                if self.runtime_switch_pending.as_deref() == Some(id) {
                    return RuntimeStatePresentation::Connecting;
                }
                if let Some(pool_state) = self.runtime_pool.state(id) {
                    return match pool_state {
                        RuntimeConnectionState::Online { .. } => self
                            .runtime_pool
                            .online_client(id)
                            .map(|client| match client.backend.connection_state().state {
                                RemoteConnectionState::Online => RuntimeStatePresentation::Ready,
                                RemoteConnectionState::Degraded => {
                                    RuntimeStatePresentation::Degraded
                                }
                                RemoteConnectionState::Reconnecting => {
                                    RuntimeStatePresentation::Reconnecting
                                }
                                RemoteConnectionState::Offline => RuntimeStatePresentation::Offline,
                                RemoteConnectionState::Revoked => RuntimeStatePresentation::Revoked,
                                RemoteConnectionState::Incompatible => {
                                    RuntimeStatePresentation::Incompatible
                                }
                                RemoteConnectionState::Idle
                                | RemoteConnectionState::Resolving
                                | RemoteConnectionState::Probing
                                | RemoteConnectionState::Connecting
                                | RemoteConnectionState::Authenticating
                                | RemoteConnectionState::Syncing => {
                                    RuntimeStatePresentation::Connecting
                                }
                            })
                            .unwrap_or(RuntimeStatePresentation::Ready),
                        RuntimeConnectionState::Connecting { .. } => {
                            RuntimeStatePresentation::Connecting
                        }
                        RuntimeConnectionState::Reconnecting { .. } => {
                            RuntimeStatePresentation::Reconnecting
                        }
                        RuntimeConnectionState::NeedsAttention { .. } => {
                            RuntimeStatePresentation::NeedsAttention
                        }
                        RuntimeConnectionState::Offline { .. } => RuntimeStatePresentation::Offline,
                        RuntimeConnectionState::Paused => RuntimeStatePresentation::Paused,
                    };
                }
                let is_active = self.runtime_registry.active_runtime_id() == id;
                if !is_active {
                    return RuntimeStatePresentation::Stopped;
                }
                match self.remote_client.as_ref() {
                    Some(client) => match client.backend.connection_state().state {
                        RemoteConnectionState::Online => RuntimeStatePresentation::Ready,
                        RemoteConnectionState::Degraded => RuntimeStatePresentation::Degraded,
                        RemoteConnectionState::Reconnecting => {
                            RuntimeStatePresentation::Reconnecting
                        }
                        RemoteConnectionState::Offline => RuntimeStatePresentation::Offline,
                        RemoteConnectionState::Revoked => RuntimeStatePresentation::Revoked,
                        RemoteConnectionState::Incompatible => {
                            RuntimeStatePresentation::Incompatible
                        }
                        RemoteConnectionState::Idle
                        | RemoteConnectionState::Resolving
                        | RemoteConnectionState::Probing
                        | RemoteConnectionState::Connecting
                        | RemoteConnectionState::Authenticating
                        | RemoteConnectionState::Syncing => RuntimeStatePresentation::Connecting,
                    },
                    None => RuntimeStatePresentation::Stopped,
                }
            }
        }
    }

    pub(in crate::app) fn remote_runtime_kind_for(&self, runtime_id: &str) -> RemoteRuntimeKind {
        if self.runtime_registry.colleague(runtime_id).is_some() {
            RemoteRuntimeKind::DirectOrRelay
        } else if self.ssh_profile_for_runtime(runtime_id).is_some() {
            RemoteRuntimeKind::Ssh
        } else if self.wsl_profile_for_runtime(runtime_id).is_some()
            || self.wsl_runtime_labels.contains_key(runtime_id)
        {
            RemoteRuntimeKind::Wsl
        } else {
            RemoteRuntimeKind::DirectOrRelay
        }
    }

    pub(in crate::app) fn runtime_route_badge_for(
        &self,
        runtime_id: &str,
        client: &DesktopRemoteClient,
    ) -> RuntimeRouteBadge {
        match self.remote_runtime_kind_for(runtime_id) {
            RemoteRuntimeKind::Ssh => RuntimeRouteBadge::Ssh,
            RemoteRuntimeKind::Wsl => RuntimeRouteBadge::Wsl,
            RemoteRuntimeKind::DirectOrRelay => {
                if client.credential.is_relay_only() || client.backend.transport().is_relay_route()
                {
                    RuntimeRouteBadge::Relay
                } else {
                    RuntimeRouteBadge::LocalNetwork
                }
            }
        }
    }

    /// Starts background connections for registered remotes with `auto_connect`
    /// enabled (capped at [`MAX_AUTO_CONNECT_REMOTES`]), while marking opt-out
    /// remotes as `Paused`. Never pops modal dialogs on background conflicts.
    pub(in crate::app) fn start_background_runtime_pool(&mut self, cx: &mut Context<Self>) {
        if std::env::var_os("VIBEX_DISABLE_REMOTE_CLIENT").is_some() {
            return;
        }
        let active_id = self.runtime_registry.active_runtime_id().to_string();
        let active_remote_id = (active_id != LOCAL_RUNTIME_ID).then_some(active_id.as_str());
        let paused_ids: Vec<(String, RemoteRuntimeKind)> = self
            .runtime_registry
            .runtimes
            .iter()
            .filter(|rt| !rt.auto_connect && active_remote_id != Some(rt.id.as_str()))
            .map(|rt| (rt.id.clone(), self.remote_runtime_kind_for(&rt.id)))
            .collect();
        for (id, kind) in paused_ids {
            self.runtime_pool.mark_paused(&id, kind);
        }
        let candidates = select_auto_connect_candidates(
            &self.runtime_registry.runtimes,
            active_remote_id,
            MAX_AUTO_CONNECT_REMOTES,
        );
        for runtime in candidates {
            self.connect_pooled_runtime_in_background(runtime, cx);
        }
        let colleagues = self.runtime_registry.colleague_links.clone();
        for colleague in colleagues {
            if colleague.auto_connect {
                self.connect_pooled_runtime_in_background(colleague, cx);
            }
        }
        self.sync_connections_live_status(cx);
    }

    /// Adopts an SSH tunnel into `runtime_pool` with a per-runtime watchdog
    /// that triggers exponential backoff reconnect if the forward exits.
    pub(in crate::app) fn adopt_pooled_ssh_tunnel(
        &mut self,
        runtime_id: String,
        tunnel: TunnelProcess,
        spec: TunnelSpec,
        cx: &mut Context<Self>,
    ) {
        let tunnel_gen = self
            .runtime_pool
            .install_ssh_tunnel(&runtime_id, tunnel, spec, None);
        let watched_id = runtime_id.clone();
        let watchdog = cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(600))
                        .await;
                    let exited = entity.update(cx, |this, cx| {
                        let Some(slot) = this.runtime_pool.slot_mut(&watched_id) else {
                            return Some(false);
                        };
                        let Some(managed) = slot.ssh_tunnel.as_mut() else {
                            return Some(false);
                        };
                        if managed.generation != tunnel_gen {
                            return Some(false);
                        }
                        managed.process.try_wait().ok().flatten()?;
                        let stderr = managed.process.stderr_tail();
                        let paused = slot.state.is_paused();
                        this.runtime_pool.drop_ssh_tunnel(&watched_id);
                        this.sidebar_mirrors.mark_offline(&watched_id);
                        if !paused {
                            let auto_connect = this
                                .runtime_registry
                                .remote(&watched_id)
                                .is_some_and(|rt| rt.auto_connect);
                            let reason = (!stderr.is_empty()).then_some(stderr);
                            if auto_connect {
                                this.schedule_pooled_reconnect(watched_id.clone(), reason, cx);
                            } else {
                                let retired = this.runtime_pool.mark_offline(
                                    &watched_id,
                                    RemoteRuntimeKind::Ssh,
                                    reason,
                                );
                                this.disconnect_retired_pooled_client(retired, cx);
                            }
                            this.sync_connections_live_status(cx);
                            cx.notify();
                        }
                        Some(true)
                    });
                    if !matches!(exited, Ok(None)) {
                        break;
                    }
                }
            },
        );
        self.runtime_pool
            .set_ssh_tunnel_watchdog(&runtime_id, Some(watchdog));
    }

    /// Connects a registered remote runtime in the background without stealing
    /// focal workbench authority or popping modal conflict dialogs.
    pub(in crate::app) fn connect_pooled_runtime_in_background(
        &mut self,
        runtime: RegisteredRuntime,
        cx: &mut Context<Self>,
    ) {
        let runtime_id = runtime.id.clone();
        if self.runtime_pool.has_online_client(&runtime_id)
            || self
                .runtime_pool
                .state(&runtime_id)
                .is_some_and(|s| matches!(s, RuntimeConnectionState::Connecting { .. }))
        {
            return;
        }
        let kind = self.remote_runtime_kind_for(&runtime_id);
        let generation = self
            .runtime_pool
            .mark_connecting(&runtime_id, kind, "connecting");
        self.sync_connections_live_status(cx);

        match kind {
            RemoteRuntimeKind::Ssh => {
                let Some(profile) = self.ssh_profile_for_runtime(&runtime_id) else {
                    let retired = self.runtime_pool.mark_offline(
                        &runtime_id,
                        kind,
                        Some("SSH profile missing".to_string()),
                    );
                    self.disconnect_retired_pooled_client(retired, cx);
                    return;
                };
                let reused_port = self
                    .runtime_pool
                    .live_ssh_tunnel_port_for_profile(&runtime_id, &profile);
                let actual_local_port = match reused_port {
                    Some(port) => port,
                    None => match self
                        .runtime_pool
                        .allocate_loopback_port(&runtime_id, profile.local_tunnel_port)
                    {
                        Ok(port) => port,
                        Err(error) => {
                            self.handle_pooled_connect_failure(
                                runtime_id,
                                kind,
                                generation,
                                format!("{}: {}", error.code, error.message),
                                cx,
                            );
                            return;
                        }
                    },
                };
                let credential = if actual_local_port != profile.local_tunnel_port {
                    credential_with_local_port(&runtime.credential, actual_local_port)
                } else {
                    runtime.credential.clone()
                };
                let need_new_tunnel = reused_port.is_none();
                let program = profile
                    .ssh_client_path
                    .clone()
                    .unwrap_or_else(|| PathBuf::from("ssh"));
                let destination = profile.ssh_destination();
                let config_path = profile.ssh_config_path.clone();
                let conflict_policy = profile.home_conflict_policy;
                let connect_id = runtime_id.clone();

                struct BgSshReady {
                    client: DesktopRemoteClient,
                    tunnel: Option<(TunnelProcess, TunnelSpec)>,
                }

                struct BgSshHomeLocked {
                    message: String,
                    inspection: Option<RemoteHomeInspection>,
                    upgrade_required: bool,
                }

                enum BgSshOutcome {
                    Ready(Box<BgSshReady>),
                    HomeLocked(Box<BgSshHomeLocked>),
                    Failed(String),
                }

                let runner = gpui_tokio::Tokio::spawn(cx, async move {
                    let spawned_tunnel = if need_new_tunnel {
                        let command = match SshCommand::for_destination(
                            program,
                            &destination,
                            config_path.as_deref(),
                        ) {
                            Ok(cmd) => cmd.with_managed_control_master(),
                            Err(e) => {
                                return BgSshOutcome::Failed(format!("{}: {}", e.code, e.message));
                            }
                        };
                        let launch = match LaunchConfig::new(
                            &profile.remote_home,
                            &profile.remote_install_root,
                            &profile.workspace_roots,
                            profile.remote_port,
                        ) {
                            Ok(launch)
                                if profile.macos_lifecycle == SshMacOsLifecycle::LaunchAgent =>
                            {
                                launch.with_launch_agent(
                                    crate::ssh_connection::launchd::label_for_profile(&profile.id),
                                )
                            }
                            Ok(launch) => launch,
                            Err(e) => {
                                return BgSshOutcome::Failed(format!("{}: {}", e.code, e.message));
                            }
                        }
                        .with_runtime_home(profile.runtime_home_path());

                        let mut spawn_spec = match TunnelSpec::new(
                            command.program.clone(),
                            destination,
                            config_path,
                            actual_local_port,
                            profile.remote_port,
                        ) {
                            Ok(spec) => spec,
                            Err(e) => {
                                return BgSshOutcome::Failed(format!("{}: {}", e.code, e.message));
                            }
                        };

                        let start_once = |cmd: &SshCommand, cfg: &LaunchConfig| {
                            if let Some(label) = cfg.launch_agent_label.as_deref() {
                                crate::ssh_connection::launchd::ensure_started(cmd, cfg, label)
                                    .map_err(|e| (e.code, e.message))
                            } else {
                                supervisor::ensure_started(cmd, cfg)
                                    .map_err(|e| (e.code, e.message))
                            }
                        };

                        match start_once(&command, &launch) {
                            Ok(_) => {}
                            Err((code, message)) if code == "ssh_runtime_home_locked" => {
                                match conflict_policy {
                                    RemoteHomeConflictPolicy::Ask => {
                                        let (inspection, upgrade_required) =
                                            match supervisor::inspect_remote_home(&command, &launch)
                                            {
                                                Ok(insp) => (Some(insp), false),
                                                Err(err) => {
                                                    (None, err.is_legacy_home_command_unsupported())
                                                }
                                            };
                                        return BgSshOutcome::HomeLocked(Box::new(
                                            BgSshHomeLocked {
                                                message: format!("{code}: {message}"),
                                                inspection,
                                                upgrade_required,
                                            },
                                        ));
                                    }
                                    RemoteHomeConflictPolicy::Attach => {
                                        let gateway = match supervisor::ensure_remote_local_gateway(
                                            &command, &launch,
                                        ) {
                                            Ok(gw) => gw,
                                            Err(err) => {
                                                if err.is_legacy_home_command_unsupported() {
                                                    return BgSshOutcome::HomeLocked(Box::new(
                                                        BgSshHomeLocked {
                                                            message: format!("{code}: {message}"),
                                                            inspection: None,
                                                            upgrade_required: true,
                                                        },
                                                    ));
                                                }
                                                return BgSshOutcome::Failed(format!(
                                                    "{}: {}",
                                                    err.code, err.message
                                                ));
                                            }
                                        };
                                        spawn_spec.remote_port = gateway.port;
                                    }
                                    RemoteHomeConflictPolicy::TakeOver => {
                                        let outcome = match supervisor::takeover_remote_home(
                                            &command,
                                            &launch,
                                            "vibex-ssh-remote",
                                            true,
                                            15_000,
                                        ) {
                                            Ok(out) => out,
                                            Err(err) => {
                                                if err.is_legacy_home_command_unsupported() {
                                                    return BgSshOutcome::HomeLocked(Box::new(
                                                        BgSshHomeLocked {
                                                            message: format!("{code}: {message}"),
                                                            inspection: None,
                                                            upgrade_required: true,
                                                        },
                                                    ));
                                                }
                                                return BgSshOutcome::Failed(format!(
                                                    "{}: {}",
                                                    err.code, err.message
                                                ));
                                            }
                                        };
                                        if !matches!(
                                            outcome.status.as_str(),
                                            "yielded" | "already_free"
                                        ) {
                                            return BgSshOutcome::Failed(
                                                outcome.reason.unwrap_or_else(|| {
                                                    "remote home owner declined takeover"
                                                        .to_string()
                                                }),
                                            );
                                        }
                                        if let Err((c, m)) = start_once(&command, &launch) {
                                            return BgSshOutcome::Failed(format!("{c}: {m}"));
                                        }
                                    }
                                }
                            }
                            Err((code, message)) => {
                                return BgSshOutcome::Failed(format!("{code}: {message}"));
                            }
                        }

                        tokio::task::yield_now().await;
                        let mut tunnel = match TunnelProcess::spawn(&spawn_spec) {
                            Ok(t) => t,
                            Err(e) => {
                                return BgSshOutcome::Failed(format!("{}: {}", e.code, e.message));
                            }
                        };
                        let deadline = std::time::Instant::now() + Duration::from_secs(10);
                        while !crate::ssh_connection::wsl::localhost_forwarded(
                            spawn_spec.local_port,
                        ) {
                            if std::time::Instant::now() >= deadline
                                || tunnel.try_wait().ok().flatten().is_some()
                            {
                                break;
                            }
                            tokio::time::sleep(Duration::from_millis(100)).await;
                        }
                        Some((tunnel, spawn_spec))
                    } else {
                        None
                    };

                    match DesktopRemoteClient::start(connect_id, credential).await {
                        Ok(client) => BgSshOutcome::Ready(Box::new(BgSshReady {
                            client,
                            tunnel: spawned_tunnel,
                        })),
                        Err(err) => BgSshOutcome::Failed(format!("{} — {}", err.code, err.message)),
                    }
                });

                let finish_id = runtime_id.clone();
                let task = cx.spawn(
                    async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                        let outcome = runner.await;
                        let _ = entity.update(cx, |this, cx| {
                            if this.runtime_pool.generation(&finish_id) != generation {
                                return;
                            }
                            match outcome {
                                Ok(BgSshOutcome::Ready(ready)) => {
                                    let BgSshReady { client, tunnel } = *ready;
                                    if let Some((process, spec)) = tunnel {
                                        this.adopt_pooled_ssh_tunnel(
                                            finish_id.clone(),
                                            process,
                                            spec,
                                            cx,
                                        );
                                    }
                                    this.finish_pooled_connect_success(
                                        finish_id,
                                        RemoteRuntimeKind::Ssh,
                                        client,
                                        cx,
                                    );
                                }
                                Ok(BgSshOutcome::HomeLocked(locked)) => {
                                    let BgSshHomeLocked {
                                        message,
                                        inspection,
                                        upgrade_required,
                                    } = *locked;
                                    this.runtime_pool.release_loopback_port(&finish_id);
                                    this.runtime_pool.mark_needs_attention(
                                        &finish_id,
                                        RemoteRuntimeKind::Ssh,
                                        RuntimeAttentionReason::RemoteHomeConflict {
                                            inspection,
                                            upgrade_required,
                                        },
                                        Some(message),
                                    );
                                    this.sync_connections_live_status(cx);
                                    cx.notify();
                                }
                                Ok(BgSshOutcome::Failed(error)) => {
                                    this.runtime_pool.release_loopback_port(&finish_id);
                                    this.handle_pooled_connect_failure(
                                        finish_id,
                                        RemoteRuntimeKind::Ssh,
                                        generation,
                                        error,
                                        cx,
                                    );
                                }
                                Err(_) => {
                                    this.runtime_pool.release_loopback_port(&finish_id);
                                    this.handle_pooled_connect_failure(
                                        finish_id,
                                        RemoteRuntimeKind::Ssh,
                                        generation,
                                        "background SSH connect task stopped".to_string(),
                                        cx,
                                    );
                                }
                            }
                        });
                    },
                );
                self.runtime_pool
                    .set_connect_task(&runtime_id, kind, Some(task));
            }
            RemoteRuntimeKind::Wsl => {
                let Some(profile) = self.wsl_profile_for_runtime(&runtime_id) else {
                    let retired = self.runtime_pool.mark_offline(
                        &runtime_id,
                        kind,
                        Some("WSL profile missing".to_string()),
                    );
                    self.disconnect_retired_pooled_client(retired, cx);
                    return;
                };
                let home_dir = self
                    .config
                    .as_ref()
                    .map(|config| config.home_dir.clone())
                    .unwrap_or_default();
                let provisioner = match WslProvisioner::new(
                    "wsl.exe",
                    &profile.distro,
                    &profile.remote_home,
                    &profile.install_root,
                    &profile.workspace_roots,
                    profile.remote_port,
                    home_dir,
                ) {
                    Ok(p) => p,
                    Err(error) => {
                        self.handle_pooled_connect_failure(
                            runtime_id,
                            kind,
                            generation,
                            error.message,
                            cx,
                        );
                        return;
                    }
                };
                let port = profile.remote_port;
                let connect_id = runtime_id.clone();
                let credential = runtime.credential.clone();
                let runner = gpui_tokio::Tokio::spawn(cx, async move {
                    let (keepalive, _) = provisioner
                        .start_foreground()
                        .map_err(|e| format!("{}: {}", e.code, e.message))?;
                    let deadline = std::time::Instant::now() + Duration::from_secs(15);
                    while !crate::ssh_connection::wsl::localhost_forwarded(port) {
                        if std::time::Instant::now() >= deadline {
                            return Err("WSL2 localhost forwarding is unavailable".to_string());
                        }
                        tokio::time::sleep(Duration::from_millis(250)).await;
                    }
                    let client = DesktopRemoteClient::start(connect_id, credential)
                        .await
                        .map_err(|e| format!("{} — {}", e.code, e.message))?;
                    Ok::<
                        (
                            crate::ssh_connection::wsl::WslKeepalive,
                            DesktopRemoteClient,
                        ),
                        String,
                    >((keepalive, client))
                });
                let finish_id = runtime_id.clone();
                let task = cx.spawn(
                    async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                        let outcome = runner.await;
                        let _ = entity.update(cx, |this, cx| {
                            if this.runtime_pool.generation(&finish_id) != generation {
                                return;
                            }
                            match outcome {
                                Ok(Ok((keepalive, client))) => {
                                    this.runtime_pool
                                        .install_wsl_keepalive(&finish_id, keepalive, None);
                                    this.finish_pooled_connect_success(
                                        finish_id,
                                        RemoteRuntimeKind::Wsl,
                                        client,
                                        cx,
                                    );
                                }
                                Ok(Err(error)) => {
                                    this.handle_pooled_connect_failure(
                                        finish_id,
                                        RemoteRuntimeKind::Wsl,
                                        generation,
                                        error,
                                        cx,
                                    );
                                }
                                Err(_) => {
                                    this.handle_pooled_connect_failure(
                                        finish_id,
                                        RemoteRuntimeKind::Wsl,
                                        generation,
                                        "background WSL connect task stopped".to_string(),
                                        cx,
                                    );
                                }
                            }
                        });
                    },
                );
                self.runtime_pool
                    .set_connect_task(&runtime_id, kind, Some(task));
            }
            RemoteRuntimeKind::DirectOrRelay => {
                let connect_id = runtime_id.clone();
                let credential = runtime.credential.clone();
                let runner = gpui_tokio::Tokio::spawn(cx, async move {
                    DesktopRemoteClient::start(connect_id, credential)
                        .await
                        .map_err(|e| format!("{} — {}", e.code, e.message))
                });
                let finish_id = runtime_id.clone();
                let task = cx.spawn(
                    async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                        let outcome = runner.await;
                        let _ = entity.update(cx, |this, cx| {
                            if this.runtime_pool.generation(&finish_id) != generation {
                                return;
                            }
                            match outcome {
                                Ok(Ok(client)) => {
                                    this.finish_pooled_connect_success(
                                        finish_id,
                                        RemoteRuntimeKind::DirectOrRelay,
                                        client,
                                        cx,
                                    );
                                }
                                Ok(Err(error)) => {
                                    this.handle_pooled_connect_failure(
                                        finish_id,
                                        RemoteRuntimeKind::DirectOrRelay,
                                        generation,
                                        error,
                                        cx,
                                    );
                                }
                                Err(_) => {
                                    this.handle_pooled_connect_failure(
                                        finish_id,
                                        RemoteRuntimeKind::DirectOrRelay,
                                        generation,
                                        "background remote connect task stopped".to_string(),
                                        cx,
                                    );
                                }
                            }
                        });
                    },
                );
                self.runtime_pool
                    .set_connect_task(&runtime_id, kind, Some(task));
            }
        }
    }

    pub(in crate::app) fn finish_pooled_connect_success(
        &mut self,
        runtime_id: String,
        kind: RemoteRuntimeKind,
        client: DesktopRemoteClient,
        cx: &mut Context<Self>,
    ) {
        self.runtime_connect_errors.remove(&runtime_id);
        let mut observed_display_name: Option<String> = None;
        if let Some(info) = client.backend.transport().server_info() {
            let server_kind = info.server_kind;
            let display_name = info.server_display_name.clone();
            if !display_name.trim().is_empty() {
                observed_display_name = Some(display_name.clone());
            }
            if let Some(runtime) = self.runtime_registry.remote_or_colleague_mut(&runtime_id) {
                let kind_changed = runtime.observe_server_kind(server_kind);
                let name_changed = runtime.observe_server_display_name(&display_name);
                if kind_changed || name_changed {
                    self.persist_runtime_registry(cx);
                }
            }
        }
        let (trust_tier, default_peer_link_preset) = self
            .runtime_registry
            .remote_or_colleague(&runtime_id)
            .map(|r| (r.trust_tier, r.default_peer_link_preset))
            .unwrap_or((
                vibex_core::PeerTrustTier::SameOwner,
                vibex_core::BotPeerLinkPreset::ReviewBeforeSend,
            ));
        if let Some(ref name) = observed_display_name
            && let Some(local_rt) = self.local_authority()
        {
            let _ = local_rt
                .bots()
                .sync_peer_instance_display_name(&runtime_id, name);
        }
        let route = self.runtime_route_badge_for(&runtime_id, &client);
        let displaced = self.runtime_pool.install_online_client_with_trust(
            &runtime_id,
            kind,
            route,
            client.clone(),
            trust_tier,
            default_peer_link_preset,
            unix_timestamp_ms(),
        );
        self.disconnect_retired_pooled_client(displaced, cx);
        if trust_tier == vibex_core::PeerTrustTier::RestrictedPeer {
            self.ensure_pooled_colleague_monitor(runtime_id.clone(), client, cx);
            self.refresh_peer_catalog(cx);
        } else {
            self.ensure_pooled_sidebar_pump(runtime_id.clone(), client, cx);
        }
        if self.resolve_config_target_runtime_id() == runtime_id {
            self.config_bound_runtime_id = None;
            self.sync_config_target_views(cx);
        }
        if self.ui_state.workbench.active_tab == "usage" {
            self.sync_usage_view_backends(cx);
        }
        self.sync_connections_live_status(cx);
        cx.notify();
    }

    pub(in crate::app) fn handle_pooled_connect_failure(
        &mut self,
        runtime_id: String,
        kind: RemoteRuntimeKind,
        generation: u64,
        error: String,
        cx: &mut Context<Self>,
    ) {
        if self.runtime_pool.generation(&runtime_id) != generation {
            return;
        }
        let paused = self
            .runtime_pool
            .state(&runtime_id)
            .is_some_and(RuntimeConnectionState::is_paused);
        if paused {
            return;
        }
        self.sidebar_mirrors.mark_offline(&runtime_id);
        let auto_connect = self
            .runtime_registry
            .remote_or_colleague(&runtime_id)
            .is_some_and(|rt| rt.auto_connect);
        if auto_connect {
            self.schedule_pooled_reconnect(runtime_id, Some(error), cx);
        } else {
            let retired = self
                .runtime_pool
                .mark_offline(&runtime_id, kind, Some(error));
            self.disconnect_retired_pooled_client(retired, cx);
            self.sync_connections_live_status(cx);
            cx.notify();
        }
    }

    /// Cleanly disconnects a displaced or offline pooled `DesktopRemoteClient`
    /// unless it is still backing the active focal workbench, preventing leaked
    /// `AutoRemoteTransport` tasks from exhausting the server's connection cap.
    pub(in crate::app) fn disconnect_retired_pooled_client(
        &self,
        retired: Option<DesktopRemoteClient>,
        cx: &App,
    ) {
        let Some(client) = retired else {
            return;
        };
        if self
            .remote_client
            .as_ref()
            .is_some_and(|focal| Arc::ptr_eq(&focal.backend, &client.backend))
        {
            return;
        }
        gpui_tokio::Tokio::handle(cx).spawn(async move {
            let _ = client.backend.disconnect().await;
        });
    }

    pub(in crate::app) fn schedule_pooled_reconnect(
        &mut self,
        runtime_id: String,
        last_error: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let kind = self.remote_runtime_kind_for(&runtime_id);
        let generation = self.runtime_pool.generation(&runtime_id);
        let retired = self.runtime_pool.take_client(&runtime_id);
        self.disconnect_retired_pooled_client(retired, cx);
        let (_attempt, delay) =
            self.runtime_pool
                .mark_reconnecting(&runtime_id, kind, unix_timestamp_ms(), last_error);
        let retry_id = runtime_id.clone();
        let task = cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                cx.background_executor().timer(delay).await;
                let _ = entity.update(cx, |this, cx| {
                    if this.runtime_pool.generation(&retry_id) != generation {
                        return;
                    }
                    if this
                        .runtime_pool
                        .state(&retry_id)
                        .is_some_and(RuntimeConnectionState::is_paused)
                    {
                        return;
                    }
                    let Some(runtime) = this
                        .runtime_registry
                        .remote_or_colleague(&retry_id)
                        .cloned()
                    else {
                        return;
                    };
                    if !runtime.auto_connect {
                        return;
                    }
                    this.connect_pooled_runtime_in_background(runtime, cx);
                });
            },
        );
        self.runtime_pool
            .set_reconnect_task(&runtime_id, Some(task));
        self.sync_connections_live_status(cx);
        cx.notify();
    }

    /// Starts the L1 lightweight sidebar mirror event pump for an online pooled
    /// remote runtime if one is not already active.
    pub(in crate::app) fn ensure_pooled_sidebar_pump(
        &mut self,
        runtime_id: String,
        client: DesktopRemoteClient,
        cx: &mut Context<Self>,
    ) {
        if self
            .runtime_pool
            .slot(&runtime_id)
            .is_some_and(|slot| slot.sidebar_pump_task.is_some())
        {
            return;
        }
        struct AbortOnDrop(tokio::task::JoinHandle<()>);
        impl Drop for AbortOnDrop {
            fn drop(&mut self) {
                self.0.abort();
            }
        }

        enum MirrorSignal {
            Snapshot(Box<crate::sidebar_mirror::RuntimeSidebarMirror>),
            SessionUpdated(Box<AgentSession>),
            BotMirror(Box<BotRuntimeMirror>),
            Renamed(String),
            Disconnected,
        }

        let display_name = self
            .runtime_registry
            .remote(&runtime_id)
            .map(RegisteredRuntime::display_label)
            .unwrap_or_else(|| runtime_id.clone());
        let (tx, mut rx) = mpsc::channel::<MirrorSignal>(16);
        let pump_runtime_id = runtime_id.clone();
        let pump_backend = client.backend.clone();
        let pump_guard = AbortOnDrop(gpui_tokio::Tokio::handle(cx).spawn(async move {
            let facade = pump_backend.facade();
            let mut current_name = display_name;
            let (mirror_res, bot_mirror_res) = tokio::join!(
                fetch_runtime_sidebar_mirror(
                    pump_runtime_id.clone(),
                    current_name.clone(),
                    &facade,
                    unix_timestamp_ms(),
                ),
                fetch_runtime_bot_mirror(&facade),
            );
            if let Ok(mirror) = mirror_res
                && tx
                    .send(MirrorSignal::Snapshot(Box::new(mirror)))
                    .await
                    .is_err()
            {
                return;
            }
            if let Ok(bot_mirror) = bot_mirror_res
                && tx
                    .send(MirrorSignal::BotMirror(Box::new(bot_mirror)))
                    .await
                    .is_err()
            {
                return;
            }
            let Ok(mut subscription) = pump_backend.subscribe() else {
                let _ = tx.send(MirrorSignal::Disconnected).await;
                return;
            };
            let mut bot_subscription = facade.bot().subscribe_bot_events().ok();
            let mut pacer = remote_read_pacing::SidebarMirrorPacer::new(std::time::Instant::now());
            loop {
                let min_interval = remote_read_pacing::RemoteReadPacing::for_route(
                    pump_backend.transport().is_relay_route(),
                )
                .sidebar_mirror_min_interval();
                let due = pacer.take_due(std::time::Instant::now(), min_interval);
                if due.any() {
                    if due.sidebar && due.bots {
                        let (mirror_res, bot_mirror_res) = tokio::join!(
                            fetch_runtime_sidebar_mirror(
                                pump_runtime_id.clone(),
                                current_name.clone(),
                                &facade,
                                unix_timestamp_ms(),
                            ),
                            fetch_runtime_bot_mirror(&facade),
                        );
                        let completed_at = std::time::Instant::now();
                        pacer.record_sidebar_completed(completed_at);
                        pacer.record_bots_completed(completed_at);
                        if let Ok(mirror) = mirror_res
                            && tx
                                .send(MirrorSignal::Snapshot(Box::new(mirror)))
                                .await
                                .is_err()
                        {
                            return;
                        }
                        if let Ok(bot_mirror) = bot_mirror_res
                            && tx
                                .send(MirrorSignal::BotMirror(Box::new(bot_mirror)))
                                .await
                                .is_err()
                        {
                            return;
                        }
                    } else if due.sidebar {
                        let mirror_res = fetch_runtime_sidebar_mirror(
                            pump_runtime_id.clone(),
                            current_name.clone(),
                            &facade,
                            unix_timestamp_ms(),
                        )
                        .await;
                        pacer.record_sidebar_completed(std::time::Instant::now());
                        if let Ok(mirror) = mirror_res
                            && tx
                                .send(MirrorSignal::Snapshot(Box::new(mirror)))
                                .await
                                .is_err()
                        {
                            return;
                        }
                    } else if due.bots {
                        let bot_mirror_res = fetch_runtime_bot_mirror(&facade).await;
                        pacer.record_bots_completed(std::time::Instant::now());
                        if let Ok(bot_mirror) = bot_mirror_res
                            && tx
                                .send(MirrorSignal::BotMirror(Box::new(bot_mirror)))
                                .await
                                .is_err()
                        {
                            return;
                        }
                    }
                    continue;
                }
                let next_deadline = pacer.next_deadline(min_interval);
                enum PumpWake {
                    Backend(vibex_backend::BackendResult<Option<BackendEvent>>),
                    Bot(vibex_backend::BackendResult<Option<vibex_core::BotEvent>>),
                    Flush,
                }
                let wake = tokio::select! {
                    event = subscription.next() => PumpWake::Backend(event),
                    event = async {
                        match bot_subscription.as_mut() {
                            Some(sub) => sub.next().await,
                            None => std::future::pending().await,
                        }
                    } => PumpWake::Bot(event),
                    () = async {
                        match next_deadline {
                            Some(deadline) => {
                                tokio::time::sleep_until(
                                    tokio::time::Instant::from_std(deadline),
                                )
                                .await;
                            }
                            None => std::future::pending().await,
                        }
                    } => PumpWake::Flush,
                };
                match wake {
                    PumpWake::Flush => {}
                    PumpWake::Backend(Ok(Some(BackendEvent::Disconnected))) => {
                        let _ = tx.send(MirrorSignal::Disconnected).await;
                        return;
                    }
                    PumpWake::Backend(Ok(Some(BackendEvent::RuntimeRenamed(renamed)))) => {
                        current_name = renamed.display_name.clone();
                        if tx
                            .send(MirrorSignal::Renamed(renamed.display_name))
                            .await
                            .is_err()
                        {
                            return;
                        }
                        let mirror_res = fetch_runtime_sidebar_mirror(
                            pump_runtime_id.clone(),
                            current_name.clone(),
                            &facade,
                            unix_timestamp_ms(),
                        )
                        .await;
                        pacer.record_sidebar_completed(std::time::Instant::now());
                        if let Ok(mirror) = mirror_res
                            && tx
                                .send(MirrorSignal::Snapshot(Box::new(mirror)))
                                .await
                                .is_err()
                        {
                            return;
                        }
                    }
                    PumpWake::Backend(Ok(Some(BackendEvent::SessionUpdated(session)))) => {
                        if tx
                            .send(MirrorSignal::SessionUpdated(Box::new(session)))
                            .await
                            .is_err()
                        {
                            return;
                        }
                        pacer.request_sidebar();
                    }
                    PumpWake::Backend(Ok(Some(event)))
                        if backend_event_invalidates_sidebar_mirror(&event) =>
                    {
                        pacer.request_sidebar();
                        // When a live `BotEvent` stream is active, Bot updates
                        // arrive directly on that stream; only fall back to a
                        // Bot mirror re-read on stream lag or when the Bot
                        // event subscription is absent.
                        if matches!(event, BackendEvent::Lagged { .. })
                            || (bot_subscription.is_none()
                                && matches!(
                                    event,
                                    BackendEvent::ProjectionInvalidated(BackendProjection::Sidebar)
                                ))
                        {
                            pacer.request_bots();
                        }
                    }
                    PumpWake::Backend(Ok(Some(_))) => {}
                    PumpWake::Backend(Ok(None) | Err(_)) => {
                        let _ = tx.send(MirrorSignal::Disconnected).await;
                        return;
                    }
                    PumpWake::Bot(Ok(Some(
                        vibex_core::BotEvent::ManagedSessionUpdated { .. }
                        | vibex_core::BotEvent::BotUpdated { .. }
                        | vibex_core::BotEvent::BotCreated { .. }
                        | vibex_core::BotEvent::BotDeleted { .. },
                    ))) => {
                        pacer.request_both();
                    }
                    PumpWake::Bot(Ok(Some(
                        vibex_core::BotEvent::BotExpressionChanged { .. }
                        | vibex_core::BotEvent::NeedsYouUpdated { .. }
                        | vibex_core::BotEvent::RoomReplyCompleted { .. },
                    ))) => {
                        pacer.request_bots();
                    }
                    PumpWake::Bot(Ok(Some(_))) => {}
                    PumpWake::Bot(Ok(None) | Err(_)) => {
                        bot_subscription = None;
                    }
                }
            }
        }));

        let drain_id = runtime_id.clone();
        let generation = self.runtime_pool.generation(&runtime_id);
        let drain_task = cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let _guard = pump_guard;
                while let Some(signal) = rx.recv().await {
                    let keep_going = entity.update(cx, |this, cx| {
                        if this.runtime_pool.generation(&drain_id) != generation {
                            return false;
                        }
                        match signal {
                            MirrorSignal::Snapshot(mut mirror) => {
                                let known_side_chats = this.known_side_chat_session_ids();
                                mirror.strip_sessions(&known_side_chats);
                                let preserve_org =
                                    this.sidebar_store.has_in_flight_mutations(&drain_id);
                                let mirror_org = (!preserve_org)
                                    .then(|| mirror.organization.clone())
                                    .flatten();
                                let outcome = this
                                    .sidebar_mirrors
                                    .upsert_with_barrier(*mirror, preserve_org);
                                if let Some(org) = mirror_org.as_ref() {
                                    let authority = this.sidebar_authority_for_runtime(&drain_id);
                                    if authority != this.ui_state.sidebar.active_authority() {
                                        this.apply_parked_remote_sidebar_organization_snapshot(
                                            &drain_id, &authority, org,
                                        );
                                    }
                                }
                                if outcome.cache_changed {
                                    this.schedule_sidebar_mirror_flush(cx);
                                }
                                if outcome.visual_changed {
                                    this.sidebar_store.invalidate_projection(&drain_id);
                                    cx.notify();
                                }
                                true
                            }
                            MirrorSignal::SessionUpdated(session) => {
                                if this.sidebar_mirrors.patch_session_live(&drain_id, &session) {
                                    this.sidebar_store.invalidate_projection(&drain_id);
                                    this.schedule_sidebar_mirror_flush(cx);
                                    cx.notify();
                                }
                                true
                            }
                            MirrorSignal::BotMirror(bot_mirror) => {
                                let changed = this
                                    .bot_shell
                                    .runtime_mirrors
                                    .get(&drain_id)
                                    .is_none_or(|prev| prev != bot_mirror.as_ref());
                                if changed {
                                    this.bot_shell
                                        .runtime_mirrors
                                        .insert(drain_id.clone(), *bot_mirror);
                                    cx.notify();
                                }
                                true
                            }
                            MirrorSignal::Renamed(new_name) => {
                                if let Some(rt) = this.runtime_registry.remote_mut(&drain_id)
                                    && rt.observe_server_display_name(&new_name)
                                {
                                    this.persist_runtime_registry(cx);
                                }
                                cx.notify();
                                true
                            }
                            MirrorSignal::Disconnected => {
                                this.sidebar_mirrors.mark_offline(&drain_id);
                                this.sidebar_store.disconnect_runtime(&drain_id);
                                let paused = this
                                    .runtime_pool
                                    .state(&drain_id)
                                    .is_some_and(RuntimeConnectionState::is_paused);
                                if !paused {
                                    let auto_connect = this
                                        .runtime_registry
                                        .remote(&drain_id)
                                        .is_some_and(|rt| rt.auto_connect);
                                    if auto_connect {
                                        this.schedule_pooled_reconnect(drain_id.clone(), None, cx);
                                    } else {
                                        let kind = this.remote_runtime_kind_for(&drain_id);
                                        let retired =
                                            this.runtime_pool.mark_offline(&drain_id, kind, None);
                                        this.disconnect_retired_pooled_client(retired, cx);
                                        this.sync_connections_live_status(cx);
                                        cx.notify();
                                    }
                                }
                                false
                            }
                        }
                    });
                    if !matches!(keep_going, Ok(true)) {
                        break;
                    }
                }
            },
        );
        self.runtime_pool
            .set_sidebar_pump_task(&runtime_id, Some(drain_task));
    }

    pub(in crate::app) fn schedule_sidebar_mirror_flush(&mut self, cx: &mut Context<Self>) {
        let task = cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                cx.background_executor().timer(CACHE_FLUSH_DEBOUNCE).await;
                let payload = entity
                    .update(cx, |this, _| {
                        this.sidebar_mirrors.take_cache_payload_for_flush()
                    })
                    .ok()
                    .flatten();
                if let Some((path, bytes)) = payload {
                    let _ = cx
                        .background_executor()
                        .spawn(async move {
                            let _ = write_cache_atomic(&path, &bytes);
                        })
                        .await;
                }
            },
        );
        self.sidebar_mirrors.set_flush_task(Some(task));
    }

    /// Monitors an online `RestrictedPeer` Bot Link connection so drops or
    /// remote restarts trigger pooled reconnect and refresh the Bot Link list.
    pub(in crate::app) fn ensure_pooled_colleague_monitor(
        &mut self,
        runtime_id: String,
        client: DesktopRemoteClient,
        cx: &mut Context<Self>,
    ) {
        if self
            .runtime_pool
            .slot(&runtime_id)
            .is_some_and(|slot| slot.sidebar_pump_task.is_some())
        {
            return;
        }
        struct AbortOnDrop(tokio::task::JoinHandle<()>);
        impl Drop for AbortOnDrop {
            fn drop(&mut self) {
                self.0.abort();
            }
        }

        enum ColleagueSignal {
            Disconnected,
            Terminal(String),
        }

        let (tx, mut rx) = mpsc::channel::<ColleagueSignal>(2);
        let monitor_backend = client.backend.clone();
        let monitor_guard = AbortOnDrop(gpui_tokio::Tokio::handle(cx).spawn(async move {
            const POLL_INTERVAL: Duration = Duration::from_secs(5);
            const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(30);
            const HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(5);
            let mut last_heartbeat = std::time::Instant::now();
            loop {
                tokio::time::sleep(POLL_INTERVAL).await;
                let conn_state = monitor_backend.connection_state().state;
                match conn_state {
                    vibex_remote_client::RemoteConnectionState::Revoked => {
                        let _ = tx
                            .send(ColleagueSignal::Terminal(
                                "remote_device_revoked".to_string(),
                            ))
                            .await;
                        return;
                    }
                    vibex_remote_client::RemoteConnectionState::Incompatible => {
                        let _ = tx
                            .send(ColleagueSignal::Terminal(
                                "remote_protocol_incompatible".to_string(),
                            ))
                            .await;
                        return;
                    }
                    vibex_remote_client::RemoteConnectionState::Online
                    | vibex_remote_client::RemoteConnectionState::Degraded
                    | vibex_remote_client::RemoteConnectionState::Syncing => {}
                    _ => {
                        let _ = tx.send(ColleagueSignal::Disconnected).await;
                        return;
                    }
                }
                if last_heartbeat.elapsed() >= HEARTBEAT_INTERVAL {
                    last_heartbeat = std::time::Instant::now();
                    if let Err(err) = monitor_backend
                        .transport()
                        .heartbeat_with_timeout(HEARTBEAT_TIMEOUT)
                        .await
                    {
                        let signal = if matches!(
                            err.code.as_str(),
                            "remote_device_revoked"
                                | "relay_session_revoked"
                                | "remote_protocol_incompatible"
                        ) {
                            ColleagueSignal::Terminal(err.code)
                        } else {
                            ColleagueSignal::Disconnected
                        };
                        let _ = tx.send(signal).await;
                        return;
                    }
                }
            }
        }));

        let watch_id = runtime_id.clone();
        let generation = self.runtime_pool.generation(&runtime_id);
        let task = cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let _guard = monitor_guard;
                let Some(signal) = rx.recv().await else {
                    return;
                };
                let _ = entity.update(cx, |this, cx| {
                    if this.runtime_pool.generation(&watch_id) != generation {
                        return;
                    }
                    let paused = this
                        .runtime_pool
                        .state(&watch_id)
                        .is_some_and(RuntimeConnectionState::is_paused);
                    if paused {
                        return;
                    }
                    match signal {
                        ColleagueSignal::Terminal(code) => {
                            let kind = this.remote_runtime_kind_for(&watch_id);
                            let retired =
                                this.runtime_pool.mark_offline(&watch_id, kind, Some(code));
                            this.disconnect_retired_pooled_client(retired, cx);
                            this.refresh_peer_catalog(cx);
                            this.sync_connections_live_status(cx);
                            cx.notify();
                        }
                        ColleagueSignal::Disconnected => {
                            let auto_connect = this
                                .runtime_registry
                                .colleague(&watch_id)
                                .is_some_and(|rt| rt.auto_connect);
                            if auto_connect {
                                this.schedule_pooled_reconnect(watch_id.clone(), None, cx);
                            } else {
                                let kind = this.remote_runtime_kind_for(&watch_id);
                                let retired = this.runtime_pool.mark_offline(&watch_id, kind, None);
                                this.disconnect_retired_pooled_client(retired, cx);
                                this.sync_connections_live_status(cx);
                                cx.notify();
                            }
                            this.refresh_peer_catalog(cx);
                        }
                    }
                });
            },
        );
        self.runtime_pool
            .set_sidebar_pump_task(&runtime_id, Some(task));
    }

    pub(in crate::app) fn set_runtime_auto_connect(
        &mut self,
        runtime_id: String,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.runtime_registry.set_auto_connect(&runtime_id, enabled) {
            return;
        }
        self.persist_runtime_registry(cx);
        if enabled {
            let should_connect = self.runtime_pool.state(&runtime_id).is_none_or(|state| {
                matches!(
                    state,
                    RuntimeConnectionState::Paused | RuntimeConnectionState::Offline { .. }
                )
            });
            if should_connect
                && let Some(runtime) = self.runtime_registry.remote(&runtime_id).cloned()
            {
                self.connect_pooled_runtime_in_background(runtime, cx);
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn reconnect_pooled_runtime(
        &mut self,
        runtime_id: String,
        cx: &mut Context<Self>,
    ) {
        let Some(runtime) = self
            .runtime_registry
            .remote_or_colleague(&runtime_id)
            .cloned()
        else {
            return;
        };
        if let Some((inspection, upgrade_required)) =
            self.runtime_pool.pending_home_conflict(&runtime_id)
            && let Some(profile) = self.ssh_profile_for_runtime(&runtime_id)
        {
            self.close_runtime_manager(cx);
            self.open_ssh_home_conflict_dialog(
                SshHomeConflictTarget::Restore {
                    runtime: Box::new(runtime),
                    profile: Box::new(profile),
                    origin: RuntimeConnectOrigin::Switch,
                },
                inspection,
                upgrade_required,
                cx,
            );
            cx.notify();
            return;
        }
        self.runtime_connect_errors.remove(&runtime_id);
        let kind = self.remote_runtime_kind_for(&runtime_id);
        self.runtime_pool.bump_generation(&runtime_id, kind);
        self.connect_pooled_runtime_in_background(runtime, cx);
        cx.notify();
    }

    pub(in crate::app) fn disconnect_pooled_runtime(
        &mut self,
        runtime_id: String,
        cx: &mut Context<Self>,
    ) {
        self.clear_pending_runtime_switch_for(&runtime_id);
        if let Some(client) = self.runtime_pool.pause_runtime(&runtime_id) {
            gpui_tokio::Tokio::handle(cx).spawn(async move {
                let _ = client.backend.disconnect().await;
            });
        } else {
            let kind = self.remote_runtime_kind_for(&runtime_id);
            self.runtime_pool.mark_paused(&runtime_id, kind);
        }
        self.drop_legacy_transport_for_runtime(&runtime_id);
        self.sidebar_mirrors.mark_offline(&runtime_id);
        self.sidebar_store.disconnect_runtime(&runtime_id);
        let was_active = self.runtime_registry.active_runtime_id() == runtime_id
            && self
                .remote_client
                .as_ref()
                .is_some_and(|client| client.runtime_id == runtime_id);
        if was_active {
            self.activate_local_runtime(cx);
        } else {
            self.sync_connections_live_status(cx);
            cx.notify();
        }
    }

    /// Cancels an in-flight runtime switch (triggered via `Esc`) without
    /// disturbing the currently active workbench canvas.
    pub(in crate::app) fn cancel_pending_runtime_switch(&mut self, cx: &mut Context<Self>) {
        let Some(pending_id) = self.runtime_switch_pending.clone() else {
            return;
        };
        if self.backend.is_none() {
            // Do not cancel the initial boot before any authority exists.
            return;
        }
        self.clear_pending_runtime_switch_for(&pending_id);
        self.runtime_pool.cancel_in_flight_connect(&pending_id);
        if self.runtime_registry.active_runtime_id() != pending_id {
            self.drop_legacy_transport_for_runtime(&pending_id);
        }
        self.runtime_status = RuntimeStatus::Ready;
        self.sync_connections_live_status(cx);
        cx.notify();
    }

    /// Snapshots the currently authoritative focal runtime into an L1
    /// [`RuntimeSidebarMirror`] so aggregated sidebar projection treats focal
    /// and background runtimes uniformly with zero extra IPC.
    pub(in crate::app) fn snapshot_focal_sidebar_mirror(&self) -> RuntimeSidebarMirror {
        let active_id = self.runtime_registry.active_runtime_id().to_string();
        let display_name = if active_id == LOCAL_RUNTIME_ID {
            self.local_runtime_label()
        } else {
            self.runtime_registry
                .remote(&active_id)
                .map(RegisteredRuntime::display_label)
                .unwrap_or_else(|| active_id.clone())
        };

        let mut project_map: BTreeMap<String, SidebarProjectMirror> = BTreeMap::new();
        let mut workspaces = Vec::new();
        for (project, ws) in &self.workspaces {
            if self.is_bot_home_workspace_record(ws)
                || self.is_bot_home_root_path(&project.root_path)
            {
                continue;
            }
            project_map
                .entry(project.id.as_str().to_string())
                .or_insert_with(|| SidebarProjectMirror {
                    id: project.id.clone(),
                    name: project.name.clone(),
                    root_path: project.root_path.clone(),
                });
            workspaces.push(SidebarWorkspaceMirror {
                id: ws.id.clone(),
                project_id: ws.project_id.clone(),
                root_path: ws.root_path.clone(),
                branch: None,
                is_worktree: ws.mode == WorkspaceMode::VibexWorktree,
            });
        }

        let mut sessions = Vec::new();
        let mut attention_session_ids = BTreeSet::new();
        let mut running_session_count = 0usize;
        for session in &self.sessions {
            if !session_belongs_on_sidebar(session)
                || self.is_side_chat_session_id(session.id.as_str())
                || self.is_bot_session_record(session)
                || !project_map.contains_key(session.project_id.as_str())
            {
                continue;
            }
            let row_state = self.sidebar_session_row_state(session);
            let state_str = match row_state {
                AgentSessionState::NeedsInput => "needs_input",
                AgentSessionState::Running => "running",
                AgentSessionState::Error => "error",
                AgentSessionState::Initializing => "initializing",
                AgentSessionState::Closed => "closed",
                AgentSessionState::Archived => "archived",
                AgentSessionState::Idle => "idle",
            };
            let needs_attention = matches!(
                row_state,
                AgentSessionState::NeedsInput | AgentSessionState::Error
            );
            let is_running = matches!(
                row_state,
                AgentSessionState::Running | AgentSessionState::Initializing
            );
            if needs_attention {
                attention_session_ids.insert(session.id.clone());
            }
            if is_running {
                running_session_count += 1;
            }
            sessions.push(SidebarSessionMirror {
                id: session.id.clone(),
                workspace_id: session.workspace_id.clone(),
                project_id: session.project_id.clone(),
                title: self.display_session_title(session),
                agent_id: session.agent_id.to_string(),
                state: state_str.to_string(),
                created_at_ms: session.created_at_ms,
                updated_at_ms: session.updated_at_ms,
                last_message_at_ms: Some(session.last_message_at_ms),
                archived_at_ms: session.archived_at_ms,
                deleted_at_ms: session.deleted_at_ms,
                needs_attention,
                is_running,
            });
        }

        let session_groups = self
            .ui_state
            .sidebar
            .organization
            .groups
            .iter()
            .map(
                |(id, group)| crate::sidebar_mirror::SidebarSessionGroupMirror {
                    id: id.clone(),
                    name: group.name.clone(),
                    session_ids: group
                        .member_session_ids
                        .iter()
                        .filter_map(|sid| VibexSessionId::parse(sid).ok())
                        .collect(),
                },
            )
            .collect();
        let organization = Some(self.sidebar_organization_view().to_remote());
        let visible_session_ids: BTreeSet<&VibexSessionId> = sessions
            .iter()
            .filter(|session| session.is_visible_on_sidebar())
            .map(|session| &session.id)
            .collect();
        let awaiting_bot_snapshot = self.bot_shell.is_awaiting_backend_snapshot();
        let bot_managed_sessions = if awaiting_bot_snapshot {
            self.sidebar_mirrors
                .get(&active_id)
                .map(|existing| {
                    existing
                        .bot_managed_sessions
                        .iter()
                        .filter(|(session_id, _)| visible_session_ids.contains(session_id))
                        .map(|(session_id, managed)| (session_id.clone(), managed.clone()))
                        .collect()
                })
                .unwrap_or_default()
        } else {
            collect_bot_managed_session_mirrors(
                self.bot_shell
                    .statuses
                    .iter()
                    .flat_map(|status| status.managed_sessions.iter()),
                &visible_session_ids,
            )
        };
        let bot_created_session_ids = if awaiting_bot_snapshot {
            self.sidebar_mirrors
                .get(&active_id)
                .map(|existing| {
                    existing
                        .bot_created_session_ids
                        .iter()
                        .filter(|session_id| visible_session_ids.contains(session_id))
                        .cloned()
                        .collect()
                })
                .unwrap_or_default()
        } else {
            let mut created = collect_bot_created_session_ids(
                self.bot_shell.all_managed_sessions.iter().chain(
                    self.bot_shell
                        .statuses
                        .iter()
                        .flat_map(|status| status.managed_sessions.iter()),
                ),
                &visible_session_ids,
            );
            for session_id in &self.bot_shell.bot_created_session_ids {
                if visible_session_ids.contains(session_id) {
                    created.insert(session_id.clone());
                }
            }
            created
        };

        RuntimeSidebarMirror {
            runtime_id: active_id,
            display_name,
            is_live: true,
            synced_at_ms: Some(unix_timestamp_ms()),
            projects: project_map.into_values().collect(),
            workspaces,
            sessions,
            session_groups,
            attention_session_ids,
            running_session_count,
            organization,
            bot_managed_sessions,
            bot_created_session_ids,
        }
    }

    pub(in crate::app) fn apply_parked_local_unread_completion(
        &mut self,
        session_id: String,
        watermark: i64,
    ) -> bool {
        let slot = self
            .parked_unread_states
            .entry(SidebarUiState::LOCAL_AUTHORITY.to_string())
            .or_default();
        if slot
            .completion_watermarks
            .get(&session_id)
            .is_some_and(|prev| watermark <= *prev)
        {
            return false;
        }
        slot.completion_watermarks
            .insert(session_id.clone(), watermark);
        let inserted = slot.session_ids.insert(session_id.clone());
        let count = slot.message_counts.entry(session_id).or_insert(0);
        *count = count.saturating_add(1);
        if inserted {
            let mut snapshot = self
                .sidebar_organization_view_for(SidebarUiState::LOCAL_AUTHORITY)
                .to_remote();
            snapshot.vibex_bot_enabled = self.ui_state.bot_sidebar.enabled;
            snapshot.repo_hub_enabled = true;
            snapshot.workflows_enabled = self.ui_state.developer.workflows_beta;
            self.sidebar_mirrors
                .update_organization(LOCAL_RUNTIME_ID, snapshot);
            self.sidebar_store.invalidate_projection(LOCAL_RUNTIME_ID);
            self.publish_embedded_sidebar_invalidation();
        }
        true
    }

    pub(in crate::app) fn clear_parked_local_unread(
        &mut self,
        session_ids: &[String],
        prune_watermarks: bool,
    ) -> bool {
        let mut changed = false;
        let mut remove_slot = false;
        if let Some(slot) = self
            .parked_unread_states
            .get_mut(SidebarUiState::LOCAL_AUTHORITY)
        {
            for session_id in session_ids {
                changed |= slot.session_ids.remove(session_id);
                changed |= slot.message_counts.remove(session_id).is_some();
                if prune_watermarks {
                    slot.completion_watermarks.remove(session_id);
                }
            }
            remove_slot = slot.is_empty();
        }
        if remove_slot {
            self.parked_unread_states
                .remove(SidebarUiState::LOCAL_AUTHORITY);
        }
        if changed {
            let mut snapshot = self
                .sidebar_organization_view_for(SidebarUiState::LOCAL_AUTHORITY)
                .to_remote();
            snapshot.vibex_bot_enabled = self.ui_state.bot_sidebar.enabled;
            snapshot.repo_hub_enabled = true;
            snapshot.workflows_enabled = self.ui_state.developer.workflows_beta;
            self.sidebar_mirrors
                .update_organization(LOCAL_RUNTIME_ID, snapshot);
            self.sidebar_store.invalidate_projection(LOCAL_RUNTIME_ID);
            self.publish_embedded_sidebar_invalidation();
        }
        changed
    }

    /// Keeps `"local"` live in [`Self::sidebar_mirrors`] while a remote runtime
    /// holds the focal workbench canvas, so local approvals, unread replies,
    /// and sessions remain real-time in `All` / `Online` aggregated sidebar modes.
    pub(in crate::app) fn ensure_local_background_sidebar_pump(&mut self, cx: &mut Context<Self>) {
        if self.local_sidebar_pump_task.is_some() {
            return;
        }
        enum LocalPumpSource {
            Embedded(Arc<DesktopRuntime>),
            Attached {
                backend: Arc<WebRemoteBackend>,
                facade: Box<BackendFacade>,
            },
        }
        let source = if let Some(local_runtime) = self.runtime.clone() {
            LocalPumpSource::Embedded(local_runtime)
        } else if let Some(attached) = self.local_attached.as_ref() {
            LocalPumpSource::Attached {
                backend: attached.backend.clone(),
                facade: Box::new(attached.facade.clone()),
            }
        } else {
            return;
        };
        struct AbortOnDrop(tokio::task::JoinHandle<()>);
        impl Drop for AbortOnDrop {
            fn drop(&mut self) {
                self.0.abort();
            }
        }

        enum LocalPumpSignal {
            Mirror(Box<RuntimeSidebarMirror>),
            BotMirror(Box<BotRuntimeMirror>),
            UnreadCompleted {
                session_id: String,
                watermark: i64,
            },
            UnreadCleared {
                session_ids: Vec<String>,
                prune_watermarks: bool,
            },
        }

        let display_name = self.local_runtime_label();
        let (tx, mut rx) = mpsc::channel::<LocalPumpSignal>(16);
        let pump_guard = AbortOnDrop(gpui_tokio::Tokio::handle(cx).spawn(async move {
            match source {
                LocalPumpSource::Embedded(local_runtime) => {
                    let facade = Arc::new(NativeBackend::new(local_runtime.clone())).facade();
                    let (mirror_res, bot_mirror_res) = tokio::join!(
                        fetch_runtime_sidebar_mirror(
                            LOCAL_RUNTIME_ID.to_string(),
                            display_name.clone(),
                            &facade,
                            unix_timestamp_ms(),
                        ),
                        fetch_runtime_bot_mirror(&facade),
                    );
                    if let Ok(mirror) = mirror_res
                        && tx
                            .send(LocalPumpSignal::Mirror(Box::new(mirror)))
                            .await
                            .is_err()
                    {
                        return;
                    }
                    if let Ok(bot_mirror) = bot_mirror_res
                        && tx
                            .send(LocalPumpSignal::BotMirror(Box::new(bot_mirror)))
                            .await
                            .is_err()
                    {
                        return;
                    }
                    let mut events = local_runtime.subscribe();
                    let mut bot_subscription = facade.bot().subscribe_bot_events().ok();
                    let mut last_refresh = std::time::Instant::now();
                    loop {
                        enum LocalPumpWake {
                            Desktop(
                                Result<
                                    DesktopEvent,
                                    vibex_desktop_runtime::DesktopEventReceiverClosed,
                                >,
                            ),
                            Bot(vibex_backend::BackendResult<Option<vibex_core::BotEvent>>),
                        }
                        let wake = tokio::select! {
                            event = events.recv() => LocalPumpWake::Desktop(event),
                            event = async {
                                match bot_subscription.as_mut() {
                                    Some(sub) => sub.next().await,
                                    None => std::future::pending().await,
                                }
                            } => LocalPumpWake::Bot(event),
                        };
                        match wake {
                            LocalPumpWake::Desktop(Ok(DesktopEvent::Shutdown)) => return,
                            LocalPumpWake::Desktop(Ok(DesktopEvent::Timeline(e)))
                                if timeline_live_event_is_streaming_only(&e) =>
                            {
                                continue;
                            }
                            LocalPumpWake::Desktop(Ok(DesktopEvent::Timeline(e))) => {
                                if timeline_live_event_is_well_formed(&e)
                                    && matches!(
                                        &e.item.payload,
                                        TimelinePayload::AgentMessage(message) if message.is_final
                                    )
                                    && local_runtime
                                        .bots()
                                        .get_bot_session_link(&e.session_id)
                                        .ok()
                                        .flatten()
                                        .is_none()
                                    && tx
                                        .send(LocalPumpSignal::UnreadCompleted {
                                            session_id: e.session_id.as_str().to_string(),
                                            watermark: e.sequence,
                                        })
                                        .await
                                        .is_err()
                                {
                                    return;
                                }
                            }
                            LocalPumpWake::Desktop(Ok(DesktopEvent::SessionUpdated(session))) => {
                                let display_state = session.display_state();
                                if display_state == AgentSessionState::Running {
                                    if tx
                                        .send(LocalPumpSignal::UnreadCleared {
                                            session_ids: vec![session.id.as_str().to_string()],
                                            prune_watermarks: false,
                                        })
                                        .await
                                        .is_err()
                                    {
                                        return;
                                    }
                                } else if session.is_terminal()
                                    && let Some(completed_at_ms) = session
                                        .terminal
                                        .as_deref()
                                        .and_then(|facts| facts.completed_at_ms)
                                    && completed_at_ms > 0
                                    && !session_display_state_suppresses_unread(display_state)
                                    && local_runtime
                                        .bots()
                                        .get_bot_session_link(&session.id)
                                        .ok()
                                        .flatten()
                                        .is_none()
                                    && tx
                                        .send(LocalPumpSignal::UnreadCompleted {
                                            session_id: session.id.as_str().to_string(),
                                            watermark: completed_at_ms,
                                        })
                                        .await
                                        .is_err()
                                {
                                    return;
                                }
                            }
                            LocalPumpWake::Desktop(Ok(DesktopEvent::SessionsRemoved(
                                session_ids,
                            ))) => {
                                let ids = session_ids
                                    .into_iter()
                                    .map(|id| id.as_str().to_string())
                                    .collect::<Vec<_>>();
                                if !ids.is_empty()
                                    && tx
                                        .send(LocalPumpSignal::UnreadCleared {
                                            session_ids: ids,
                                            prune_watermarks: true,
                                        })
                                        .await
                                        .is_err()
                                {
                                    return;
                                }
                            }
                            LocalPumpWake::Desktop(Ok(_)) => {}
                            LocalPumpWake::Desktop(Err(_)) => return,
                            LocalPumpWake::Bot(Ok(Some(
                                vibex_core::BotEvent::ManagedSessionUpdated { .. }
                                | vibex_core::BotEvent::BotUpdated { .. }
                                | vibex_core::BotEvent::BotCreated { .. }
                                | vibex_core::BotEvent::BotDeleted { .. }
                                | vibex_core::BotEvent::BotExpressionChanged { .. }
                                | vibex_core::BotEvent::NeedsYouUpdated { .. }
                                | vibex_core::BotEvent::RoomReplyCompleted { .. },
                            ))) => {}
                            LocalPumpWake::Bot(Ok(Some(_))) => continue,
                            LocalPumpWake::Bot(Ok(None) | Err(_)) => {
                                bot_subscription = None;
                                continue;
                            }
                        }
                        let elapsed = last_refresh.elapsed();
                        let min_gap = Duration::from_millis(400);
                        if elapsed < min_gap {
                            tokio::time::sleep(min_gap - elapsed).await;
                        }
                        last_refresh = std::time::Instant::now();
                        let (mirror_res, bot_mirror_res) = tokio::join!(
                            fetch_runtime_sidebar_mirror(
                                LOCAL_RUNTIME_ID.to_string(),
                                display_name.clone(),
                                &facade,
                                unix_timestamp_ms(),
                            ),
                            fetch_runtime_bot_mirror(&facade),
                        );
                        if let Ok(mirror) = mirror_res
                            && tx
                                .send(LocalPumpSignal::Mirror(Box::new(mirror)))
                                .await
                                .is_err()
                        {
                            return;
                        }
                        if let Ok(bot_mirror) = bot_mirror_res
                            && tx
                                .send(LocalPumpSignal::BotMirror(Box::new(bot_mirror)))
                                .await
                                .is_err()
                        {
                            return;
                        }
                    }
                }
                LocalPumpSource::Attached { backend, facade } => {
                    let (mirror_res, bot_mirror_res) = tokio::join!(
                        fetch_runtime_sidebar_mirror(
                            LOCAL_RUNTIME_ID.to_string(),
                            display_name.clone(),
                            &facade,
                            unix_timestamp_ms(),
                        ),
                        fetch_runtime_bot_mirror(&facade),
                    );
                    if let Ok(mirror) = mirror_res
                        && tx
                            .send(LocalPumpSignal::Mirror(Box::new(mirror)))
                            .await
                            .is_err()
                    {
                        return;
                    }
                    if let Ok(bot_mirror) = bot_mirror_res
                        && tx
                            .send(LocalPumpSignal::BotMirror(Box::new(bot_mirror)))
                            .await
                            .is_err()
                    {
                        return;
                    }
                    let Ok(mut subscription) = backend.subscribe() else {
                        return;
                    };
                    let mut bot_subscription = facade.bot().subscribe_bot_events().ok();
                    let mut last_refresh = std::time::Instant::now();
                    loop {
                        enum AttachedPumpWake {
                            Backend(vibex_backend::BackendResult<Option<BackendEvent>>),
                            Bot(vibex_backend::BackendResult<Option<vibex_core::BotEvent>>),
                        }
                        let wake = tokio::select! {
                            event = subscription.next() => AttachedPumpWake::Backend(event),
                            event = async {
                                match bot_subscription.as_mut() {
                                    Some(sub) => sub.next().await,
                                    None => std::future::pending().await,
                                }
                            } => AttachedPumpWake::Bot(event),
                        };
                        match wake {
                            AttachedPumpWake::Backend(Ok(Some(BackendEvent::Disconnected))) => {
                                tokio::time::sleep(REMOTE_EVENT_RETRY_DELAY).await;
                                continue;
                            }
                            AttachedPumpWake::Backend(Ok(Some(event))) => {
                                if !backend_event_invalidates_sidebar(&event) {
                                    continue;
                                }
                            }
                            AttachedPumpWake::Backend(Ok(None) | Err(_)) => return,
                            AttachedPumpWake::Bot(Ok(Some(
                                vibex_core::BotEvent::ManagedSessionUpdated { .. }
                                | vibex_core::BotEvent::BotUpdated { .. }
                                | vibex_core::BotEvent::BotCreated { .. }
                                | vibex_core::BotEvent::BotDeleted { .. }
                                | vibex_core::BotEvent::BotExpressionChanged { .. }
                                | vibex_core::BotEvent::NeedsYouUpdated { .. }
                                | vibex_core::BotEvent::RoomReplyCompleted { .. },
                            ))) => {}
                            AttachedPumpWake::Bot(Ok(Some(_))) => continue,
                            AttachedPumpWake::Bot(Ok(None) | Err(_)) => {
                                bot_subscription = None;
                                continue;
                            }
                        }
                        let elapsed = last_refresh.elapsed();
                        let min_gap = Duration::from_millis(400);
                        if elapsed < min_gap {
                            tokio::time::sleep(min_gap - elapsed).await;
                        }
                        last_refresh = std::time::Instant::now();
                        let (mirror_res, bot_mirror_res) = tokio::join!(
                            fetch_runtime_sidebar_mirror(
                                LOCAL_RUNTIME_ID.to_string(),
                                display_name.clone(),
                                &facade,
                                unix_timestamp_ms(),
                            ),
                            fetch_runtime_bot_mirror(&facade),
                        );
                        if let Ok(mirror) = mirror_res
                            && tx
                                .send(LocalPumpSignal::Mirror(Box::new(mirror)))
                                .await
                                .is_err()
                        {
                            return;
                        }
                        if let Ok(bot_mirror) = bot_mirror_res
                            && tx
                                .send(LocalPumpSignal::BotMirror(Box::new(bot_mirror)))
                                .await
                                .is_err()
                        {
                            return;
                        }
                    }
                }
            }
        }));

        self.local_sidebar_pump_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let _guard = pump_guard;
                while let Some(signal) = rx.recv().await {
                    let keep_going = entity.update(cx, |this, cx| {
                        if this.runtime_registry.active_runtime_id() == LOCAL_RUNTIME_ID {
                            return false;
                        }
                        match signal {
                            LocalPumpSignal::Mirror(mut mirror) => {
                                let known_side_chats = this.known_side_chat_session_ids();
                                mirror.strip_sessions(&known_side_chats);
                                let preserve_org =
                                    this.sidebar_store.has_in_flight_mutations(LOCAL_RUNTIME_ID);
                                let outcome = this
                                    .sidebar_mirrors
                                    .upsert_with_barrier(*mirror, preserve_org);
                                if outcome.cache_changed {
                                    this.schedule_sidebar_mirror_flush(cx);
                                }
                                if outcome.visual_changed {
                                    this.sidebar_store.invalidate_projection(LOCAL_RUNTIME_ID);
                                    cx.notify();
                                }
                            }
                            LocalPumpSignal::BotMirror(bot_mirror) => {
                                let changed = this
                                    .bot_shell
                                    .runtime_mirrors
                                    .get(LOCAL_RUNTIME_ID)
                                    .is_none_or(|prev| prev != bot_mirror.as_ref());
                                if changed {
                                    this.bot_shell
                                        .runtime_mirrors
                                        .insert(LOCAL_RUNTIME_ID.to_string(), *bot_mirror);
                                    cx.notify();
                                }
                            }
                            LocalPumpSignal::UnreadCompleted {
                                session_id,
                                watermark,
                            } => {
                                if this.apply_parked_local_unread_completion(session_id, watermark)
                                {
                                    cx.notify();
                                }
                            }
                            LocalPumpSignal::UnreadCleared {
                                session_ids,
                                prune_watermarks,
                            } => {
                                if this.clear_parked_local_unread(&session_ids, prune_watermarks) {
                                    cx.notify();
                                }
                            }
                        }
                        true
                    });
                    if !matches!(keep_going, Ok(true)) {
                        break;
                    }
                }
            },
        ));
    }

    /// Switches the sidebar view scope (`All` / `Online` / `Single`) without
    /// disturbing the currently active focal authority or workbench canvas.
    pub(in crate::app) fn set_sidebar_runtime_scope(
        &mut self,
        scope: SidebarRuntimeScope,
        cx: &mut Context<Self>,
    ) {
        self.close_runtime_manager(cx);
        if self.ui_state.sidebar.runtime_scope != scope {
            if self.is_sidebar_instance_tabs_view_active() && !scope.is_aggregated() {
                self.save_current_sidebar_instance_tab_scroll_offset();
                self.sidebar_last_rendered_instance_tab_id = None;
                self.cancel_pending_sidebar_instance_tab_scroll_restore();
            }
            self.ui_state.sidebar.runtime_scope = scope;
            self.queue_ui_state();
        }
        cx.notify();
    }

    /// Selects a single runtime scope and activates that runtime as the focal
    /// workbench authority.
    pub(in crate::app) fn select_single_runtime_scope(
        &mut self,
        id: String,
        cx: &mut Context<Self>,
    ) {
        let target_scope = SidebarRuntimeScope::single(&id);
        if self.ui_state.sidebar.runtime_scope != target_scope {
            if self.is_sidebar_instance_tabs_view_active() {
                self.save_current_sidebar_instance_tab_scroll_offset();
                self.sidebar_last_rendered_instance_tab_id = None;
                self.cancel_pending_sidebar_instance_tab_scroll_restore();
            }
            self.ui_state.sidebar.runtime_scope = target_scope;
            self.queue_ui_state();
        }
        self.switch_to_runtime(id, cx);
    }

    /// Returns whether the sidebar is currently rendering the multi-instance
    /// `Tabs` view (aggregated scope + `SidebarMultiInstanceLayout::Tabs`).
    pub(in crate::app) fn is_sidebar_instance_tabs_view_active(&self) -> bool {
        self.ui_state.sidebar.runtime_scope.is_aggregated()
            && self.ui_state.sidebar.multi_instance_layout.is_tabs()
    }

    /// Cancels any queued post-layout vertical scroll restore for instance tabs.
    pub(in crate::app) fn cancel_pending_sidebar_instance_tab_scroll_restore(&mut self) {
        self.pending_sidebar_instance_tab_scroll_restore = None;
        self.sidebar_instance_tab_scroll_restore_seq =
            self.sidebar_instance_tab_scroll_restore_seq.wrapping_add(1);
    }

    /// Captures the current sidebar vertical scroll offset under whichever
    /// instance tab is presently rendered in `Tabs` view.
    pub(in crate::app) fn save_current_sidebar_instance_tab_scroll_offset(&mut self) {
        if !self.is_sidebar_instance_tabs_view_active()
            && self.sidebar_last_rendered_instance_tab_id.is_none()
        {
            return;
        }
        let Some(outgoing_id) = self
            .sidebar_last_rendered_instance_tab_id
            .as_deref()
            .or(self.sidebar_multi_instance_selected_tab_id.as_deref())
            .map(str::to_string)
        else {
            return;
        };
        let offset_y = normalize_sidebar_scroll_offset_y(self.sidebar_scroll.offset().y);
        self.sidebar_instance_tab_scroll_offsets
            .insert(outgoing_id, offset_y);
    }

    /// Restores the remembered vertical scroll offset for `runtime_id` (or
    /// `0.0` if never scrolled yet) immediately and again after the incoming
    /// tab finishes layout so GPUI clamps against the incoming list height.
    pub(in crate::app) fn restore_sidebar_instance_tab_scroll_offset(&mut self, runtime_id: &str) {
        let saved_y = self
            .sidebar_instance_tab_scroll_offsets
            .get(runtime_id)
            .copied()
            .map(normalize_sidebar_scroll_offset_y)
            .unwrap_or(px(0.0));
        self.sidebar_scroll.set_offset(point(px(0.0), saved_y));
        self.sidebar_instance_tab_scroll_restore_seq =
            self.sidebar_instance_tab_scroll_restore_seq.wrapping_add(1);
        self.pending_sidebar_instance_tab_scroll_restore = Some((
            runtime_id.to_string(),
            saved_y,
            self.sidebar_instance_tab_scroll_restore_seq,
        ));
    }

    /// Resolves the currently selected instance tab's `runtime_id` when the
    /// sidebar is in multi-instance `Tabs` view (`All` / `Online` + `Tabs`).
    pub(super) fn selected_sidebar_instance_tab_runtime_id(&self) -> Option<String> {
        if self.runtime_registry.runtimes.is_empty() || !self.is_sidebar_instance_tabs_view_active()
        {
            return None;
        }
        let visible = self.visible_aggregated_runtime_ids();
        let active_id = self.runtime_registry.active_runtime_id();
        self.sidebar_multi_instance_selected_tab_id
            .as_ref()
            .filter(|id| visible.iter().any(|v| v == *id))
            .cloned()
            .or_else(|| visible.iter().find(|v| v.as_str() == active_id).cloned())
            .or_else(|| visible.into_iter().next())
    }

    /// Selects an instance tab in `SidebarMultiInstanceLayout::Tabs`, saving
    /// the outgoing tab's scroll offset and optionally restoring the incoming
    /// tab's remembered vertical scroll offset.
    ///
    /// When triggered by an interactive tab click (`restore_scroll == true`),
    /// also switches the focal workbench authority (and clears any stale
    /// in-page config override) to `runtime_id` while preserving the aggregated
    /// `All` / `Online` sidebar scope so the right-hand canvas, New Session,
    /// Config Center, Repo Hub, and Bots stay aligned with the selected tab.
    pub(in crate::app) fn select_sidebar_instance_tab(
        &mut self,
        runtime_id: &str,
        restore_scroll: bool,
        cx: &mut Context<Self>,
    ) {
        let target = runtime_id.trim();
        if target.is_empty() {
            return;
        }
        let in_bot_mode = self.is_bot_sidebar_active();
        let bot_stage_open = self.is_bot_stage_open();
        let in_tabs_view = self.is_sidebar_instance_tabs_view_active();
        if restore_scroll
            && in_tabs_view
            && let Some(pending) = self
                .runtime_switch_pending
                .clone()
                .filter(|pending| pending != target)
        {
            if self.backend.is_some() {
                self.cancel_pending_runtime_switch(cx);
            } else {
                self.clear_pending_runtime_switch_for(&pending);
                self.runtime_pool.cancel_in_flight_connect(&pending);
                if self.runtime_registry.active_runtime_id() != pending {
                    self.drop_legacy_transport_for_runtime(&pending);
                }
            }
        }
        let target_differs_from_focal = target != self.runtime_registry.active_runtime_id()
            || (target != LOCAL_RUNTIME_ID && self.remote_client.is_none());
        let should_sync_bot_canvas = bot_stage_open
            && in_tabs_view
            && target_differs_from_focal
            && self.runtime_switch_pending.is_none()
            && (restore_scroll
                || target == LOCAL_RUNTIME_ID
                || self.runtime_pool.has_online_client(target));
        let should_switch_focal_runtime = restore_scroll
            && in_tabs_view
            && !bot_stage_open
            && target_differs_from_focal
            && self.runtime_switch_pending.is_none();
        let current_tab = self
            .sidebar_multi_instance_selected_tab_id
            .as_deref()
            .or(self.sidebar_last_rendered_instance_tab_id.as_deref());
        if current_tab == Some(target) {
            self.sidebar_multi_instance_selected_tab_id = Some(target.to_string());
            self.pending_sidebar_tab_scroll = true;
            if restore_scroll && in_tabs_view {
                self.config_scope.clear_override();
                self.config_bound_runtime_id = None;
            }
            if should_sync_bot_canvas {
                self.select_scoped_bot_target(
                    target.to_string(),
                    bot_wiring::PendingScopedBotTarget::Default,
                    cx,
                );
                return;
            }
            if should_switch_focal_runtime {
                self.switch_focal_runtime_from_instance_tab(target, cx);
                return;
            }
            if restore_scroll && in_tabs_view {
                self.sync_config_target_views(cx);
            }
            cx.notify();
            return;
        }
        if in_tabs_view && !in_bot_mode {
            self.save_current_sidebar_instance_tab_scroll_offset();
        }
        self.sidebar_multi_instance_selected_tab_id = Some(target.to_string());
        self.sync_sidebar_batch_mode_on_tab_change(target);
        if in_tabs_view {
            if in_bot_mode {
                self.sidebar_last_rendered_instance_tab_id = None;
                self.cancel_pending_sidebar_instance_tab_scroll_restore();
            } else {
                self.sidebar_last_rendered_instance_tab_id = Some(target.to_string());
                if restore_scroll {
                    self.restore_sidebar_instance_tab_scroll_offset(target);
                } else {
                    self.cancel_pending_sidebar_instance_tab_scroll_restore();
                }
            }
        }
        self.pending_sidebar_tab_scroll = true;
        if restore_scroll && in_tabs_view {
            self.config_scope.clear_override();
            self.config_bound_runtime_id = None;
        }
        if should_sync_bot_canvas {
            self.select_scoped_bot_target(
                target.to_string(),
                bot_wiring::PendingScopedBotTarget::Default,
                cx,
            );
            return;
        }
        if should_switch_focal_runtime {
            self.switch_focal_runtime_from_instance_tab(target, cx);
            return;
        }
        if restore_scroll && in_tabs_view {
            self.sync_config_target_views(cx);
        }
        cx.notify();
    }

    /// Switches focal workbench authority when the user clicks an instance tab
    /// in `SidebarMultiInstanceLayout::Tabs`, clearing stale scoped navigation
    /// requests and keeping Management Center / Forge Hub / Settings aligned.
    pub(in crate::app) fn switch_focal_runtime_from_instance_tab(
        &mut self,
        target: &str,
        cx: &mut Context<Self>,
    ) {
        self.pending_scoped_session_focus = None;
        self.pending_scoped_session_record_history = false;
        self.pending_scoped_session_locate = false;
        self.pending_scoped_new_session_runtime = None;
        self.pending_scoped_new_session_project = None;
        self.pending_scoped_new_session_folder = None;
        self.pending_scoped_new_session_group = None;
        self.pending_scoped_new_project_menu = false;
        self.switch_to_runtime(target.to_string(), cx);
        self.sync_config_target_views(cx);
        self.sync_connections_live_status(cx);
    }

    /// Keeps the selected instance tab in `SidebarMultiInstanceLayout::Tabs`
    /// aligned with `runtime_id` and schedules a horizontal scroll so the tab
    /// chip stays visible in the strip.
    pub(in crate::app) fn sync_sidebar_tab_to_runtime(&mut self, runtime_id: &str) -> bool {
        let target = runtime_id.trim();
        if target.is_empty() {
            return false;
        }
        let current_tab = self
            .sidebar_multi_instance_selected_tab_id
            .as_deref()
            .or(self.sidebar_last_rendered_instance_tab_id.as_deref());
        let switching_tab = current_tab != Some(target);
        let changed = self.sidebar_multi_instance_selected_tab_id.as_deref() != Some(target);
        if changed {
            let in_tabs_view = self.is_sidebar_instance_tabs_view_active();
            if switching_tab && in_tabs_view {
                self.save_current_sidebar_instance_tab_scroll_offset();
            }
            self.sidebar_multi_instance_selected_tab_id = Some(target.to_string());
            if in_tabs_view {
                self.sync_sidebar_batch_mode_on_tab_change(target);
                self.sidebar_last_rendered_instance_tab_id = Some(target.to_string());
                self.pending_sidebar_tab_scroll = true;
                if switching_tab && !self.pending_sidebar_locate_selected {
                    self.restore_sidebar_instance_tab_scroll_offset(target);
                }
            }
        }
        changed
    }

    /// Makes `runtime_id`'s section visible in the sidebar: switches to its tab
    /// in `Tabs` view (and scrolls the tab strip), expands its collapsed
    /// section in `Grouped` view, aligns a mismatched `Single` scope, and
    /// optionally widens `Online -> All` when locating an offline runtime.
    pub(in crate::app) fn reveal_runtime_in_sidebar(
        &mut self,
        runtime_id: &str,
        widen_online_scope: bool,
    ) -> bool {
        let target = runtime_id.trim();
        if target.is_empty() {
            return false;
        }
        let mut changed = self.sync_sidebar_tab_to_runtime(target);
        if self.ui_state.sidebar.runtime_scope.is_aggregated()
            && self.ui_state.sidebar.multi_instance_layout.is_tabs()
        {
            self.pending_sidebar_tab_scroll = true;
        }
        let mut ui_state_changed = false;
        if self.ui_state.sidebar.collapsed_runtime_ids.remove(target) {
            ui_state_changed = true;
            changed = true;
        }
        match &self.ui_state.sidebar.runtime_scope {
            SidebarRuntimeScope::Single {
                runtime_id: scoped_id,
            } if scoped_id != target => {
                self.ui_state.sidebar.runtime_scope = SidebarRuntimeScope::single(target);
                ui_state_changed = true;
                changed = true;
            }
            SidebarRuntimeScope::Online
                if widen_online_scope && !self.is_runtime_online(target) =>
            {
                self.ui_state.sidebar.runtime_scope = SidebarRuntimeScope::All;
                ui_state_changed = true;
                changed = true;
            }
            _ => {}
        }
        if ui_state_changed {
            self.queue_ui_state();
        }
        changed
    }

    /// Selects a session owned by `runtime_id` from an aggregated sidebar or
    /// cross-instance "Waiting for you" list. Swaps focal authority on demand
    /// without altering the user's chosen `All` / `Online` sidebar scope.
    pub(in crate::app) fn select_scoped_session(
        &mut self,
        runtime_id: String,
        session_id: VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        self.select_scoped_session_with_options(runtime_id, session_id, true, false, cx);
    }

    /// Selects a session owned by `runtime_id` with explicit control over
    /// browser-style navigation history recording and sidebar reveal/scroll.
    pub(in crate::app) fn select_scoped_session_with_options(
        &mut self,
        runtime_id: String,
        session_id: VibexSessionId,
        record_history: bool,
        locate_in_sidebar: bool,
        cx: &mut Context<Self>,
    ) {
        if self.runtime_switch_pending.is_some() {
            return;
        }
        let already_active = self.runtime_registry.active_runtime_id() == runtime_id.as_str()
            && (runtime_id == LOCAL_RUNTIME_ID || self.remote_client.is_some());
        self.reveal_runtime_in_sidebar(&runtime_id, locate_in_sidebar);
        if already_active {
            self.pending_scoped_session_focus = None;
            self.pending_scoped_session_record_history = false;
            self.pending_scoped_session_locate = false;
            if record_history {
                self.select_session(session_id, cx);
            } else {
                self.select_session_with_history(session_id, false, cx);
            }
            if locate_in_sidebar {
                self.pending_sidebar_locate_selected = true;
                cx.notify();
            }
            return;
        }
        if record_history {
            self.sync_current_navigation_entry();
        }
        self.pending_scoped_new_session_runtime = None;
        self.pending_scoped_new_session_project = None;
        self.pending_scoped_new_session_folder = None;
        self.pending_scoped_new_session_group = None;
        self.pending_scoped_new_project_menu = false;
        self.bot_shell.pending_scoped_target = None;
        self.pending_scoped_session_focus = Some((runtime_id.clone(), session_id));
        self.pending_scoped_session_record_history = record_history;
        self.pending_scoped_session_locate = locate_in_sidebar;
        self.switch_to_runtime(runtime_id, cx);
    }

    /// Opens the new-session composer targeting `runtime_id`. Swaps focal
    /// authority on demand when the requested runtime is not currently focal.
    pub(in crate::app) fn open_new_session_on_runtime(
        &mut self,
        runtime_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.runtime_switch_pending.is_some() {
            return;
        }
        self.reveal_runtime_in_sidebar(&runtime_id, false);
        if self.runtime_registry.active_runtime_id() == runtime_id.as_str()
            && (runtime_id == LOCAL_RUNTIME_ID || self.remote_client.is_some())
        {
            self.pending_scoped_new_session_runtime = None;
            self.pending_scoped_new_session_project = None;
            self.pending_scoped_new_session_folder = None;
            self.pending_scoped_new_session_group = None;
            self.pending_scoped_new_project_menu = false;
            self.open_new_session(None, window, cx);
            return;
        }
        if !self.ui_state.sidebar.runtime_scope.is_aggregated() {
            self.ui_state.sidebar.runtime_scope = SidebarRuntimeScope::Single {
                runtime_id: runtime_id.clone(),
            };
            self.queue_ui_state();
        }
        self.pending_scoped_session_focus = None;
        self.pending_scoped_session_record_history = false;
        self.pending_scoped_session_locate = false;
        self.pending_scoped_new_session_runtime = Some(runtime_id.clone());
        self.pending_scoped_new_session_project = None;
        self.pending_scoped_new_session_folder = None;
        self.pending_scoped_new_session_group = None;
        self.pending_scoped_new_project_menu = false;
        self.exit_new_session_plugin_authoring(window, cx);
        self.switch_to_runtime(runtime_id, cx);
    }

    /// Opens the new-project chooser flow targeting `runtime_id`. Swaps focal
    /// authority on demand when the requested runtime is not currently focal,
    /// then opens the new-session project picker menu upon arrival.
    pub(in crate::app) fn open_new_project_on_runtime(
        &mut self,
        runtime_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.runtime_switch_pending.is_some() {
            return;
        }
        self.reveal_runtime_in_sidebar(&runtime_id, false);
        if self.runtime_registry.active_runtime_id() == runtime_id.as_str()
            && (runtime_id == LOCAL_RUNTIME_ID || self.remote_client.is_some())
        {
            self.pending_scoped_new_session_runtime = None;
            self.pending_scoped_new_session_project = None;
            self.pending_scoped_new_session_folder = None;
            self.pending_scoped_new_session_group = None;
            self.pending_scoped_new_project_menu = false;
            self.open_new_project_session(window, cx);
            return;
        }
        if !self.ui_state.sidebar.runtime_scope.is_aggregated() {
            self.ui_state.sidebar.runtime_scope = SidebarRuntimeScope::Single {
                runtime_id: runtime_id.clone(),
            };
            self.queue_ui_state();
        }
        self.pending_scoped_session_focus = None;
        self.pending_scoped_session_record_history = false;
        self.pending_scoped_session_locate = false;
        self.pending_scoped_new_session_runtime = Some(runtime_id.clone());
        self.pending_scoped_new_session_project = None;
        self.pending_scoped_new_session_folder = None;
        self.pending_scoped_new_session_group = None;
        self.pending_scoped_new_project_menu = true;
        self.switch_to_runtime(runtime_id, cx);
    }

    /// Opens the new-session composer targeting a specific project on
    /// `runtime_id`. Swaps focal authority on demand when needed.
    pub(in crate::app) fn open_new_session_on_runtime_project(
        &mut self,
        runtime_id: String,
        project_id: ProjectId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.runtime_switch_pending.is_some() {
            return;
        }
        self.reveal_runtime_in_sidebar(&runtime_id, false);
        if self.runtime_registry.active_runtime_id() == runtime_id.as_str()
            && (runtime_id == LOCAL_RUNTIME_ID || self.remote_client.is_some())
        {
            self.pending_scoped_new_session_runtime = None;
            self.pending_scoped_new_session_project = None;
            self.pending_scoped_new_session_folder = None;
            self.pending_scoped_new_session_group = None;
            self.pending_scoped_new_project_menu = false;
            self.open_new_session(Some(NewSessionOpenTarget::Project(project_id)), window, cx);
            return;
        }
        if !self.ui_state.sidebar.runtime_scope.is_aggregated() {
            self.ui_state.sidebar.runtime_scope = SidebarRuntimeScope::Single {
                runtime_id: runtime_id.clone(),
            };
            self.queue_ui_state();
        }
        self.pending_scoped_session_focus = None;
        self.pending_scoped_session_record_history = false;
        self.pending_scoped_session_locate = false;
        self.pending_scoped_new_session_runtime = Some(runtime_id.clone());
        self.pending_scoped_new_session_project = Some(project_id);
        self.pending_scoped_new_session_folder = None;
        self.pending_scoped_new_session_group = None;
        self.pending_scoped_new_project_menu = false;
        self.exit_new_session_plugin_authoring(window, cx);
        self.switch_to_runtime(runtime_id, cx);
    }

    /// Opens the new-session composer targeting a specific sidebar folder on
    /// `runtime_id`. Swaps focal authority on demand and preserves the folder
    /// filing destination once the target runtime finishes hydrating.
    pub(in crate::app) fn open_new_session_on_runtime_folder(
        &mut self,
        runtime_id: String,
        project_id: ProjectId,
        folder_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.runtime_switch_pending.is_some() {
            return;
        }
        self.reveal_runtime_in_sidebar(&runtime_id, false);
        if self.runtime_registry.active_runtime_id() == runtime_id.as_str()
            && (runtime_id == LOCAL_RUNTIME_ID || self.remote_client.is_some())
        {
            self.pending_scoped_new_session_runtime = None;
            self.pending_scoped_new_session_project = None;
            self.pending_scoped_new_session_folder = None;
            self.pending_scoped_new_session_group = None;
            self.pending_scoped_new_project_menu = false;
            self.open_new_session_in_folder(folder_id, window, cx);
            return;
        }
        if !self.ui_state.sidebar.runtime_scope.is_aggregated() {
            self.ui_state.sidebar.runtime_scope = SidebarRuntimeScope::Single {
                runtime_id: runtime_id.clone(),
            };
            self.queue_ui_state();
        }
        self.pending_scoped_session_focus = None;
        self.pending_scoped_session_record_history = false;
        self.pending_scoped_session_locate = false;
        self.pending_scoped_new_session_runtime = Some(runtime_id.clone());
        self.pending_scoped_new_session_project = Some(project_id);
        self.pending_scoped_new_session_folder = Some(folder_id);
        self.pending_scoped_new_session_group = None;
        self.pending_scoped_new_project_menu = false;
        self.switch_to_runtime(runtime_id, cx);
    }

    /// Opens the new-session composer targeting a specific session group on
    /// `runtime_id`. Swaps focal authority on demand and preserves the group
    /// filing destination once the target runtime finishes hydrating.
    pub(in crate::app) fn open_new_session_on_runtime_group(
        &mut self,
        runtime_id: String,
        project_id: ProjectId,
        group_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.runtime_switch_pending.is_some() {
            return;
        }
        self.reveal_runtime_in_sidebar(&runtime_id, false);
        if self.runtime_registry.active_runtime_id() == runtime_id.as_str()
            && (runtime_id == LOCAL_RUNTIME_ID || self.remote_client.is_some())
        {
            self.pending_scoped_new_session_runtime = None;
            self.pending_scoped_new_session_project = None;
            self.pending_scoped_new_session_folder = None;
            self.pending_scoped_new_session_group = None;
            self.pending_scoped_new_project_menu = false;
            self.open_new_session_in_group(group_id, window, cx);
            return;
        }
        if !self.ui_state.sidebar.runtime_scope.is_aggregated() {
            self.ui_state.sidebar.runtime_scope = SidebarRuntimeScope::Single {
                runtime_id: runtime_id.clone(),
            };
            self.queue_ui_state();
        }
        self.pending_scoped_session_focus = None;
        self.pending_scoped_session_record_history = false;
        self.pending_scoped_session_locate = false;
        self.pending_scoped_new_session_runtime = Some(runtime_id.clone());
        self.pending_scoped_new_session_project = Some(project_id);
        self.pending_scoped_new_session_folder = None;
        self.pending_scoped_new_session_group = Some(group_id);
        self.pending_scoped_new_project_menu = false;
        self.switch_to_runtime(runtime_id, cx);
    }

    /// Returns whether `runtime_id` currently has an active online backend.
    pub(in crate::app) fn is_runtime_online(&self, runtime_id: &str) -> bool {
        if runtime_id == LOCAL_RUNTIME_ID {
            return self.runtime.is_some() || self.local_attached.is_some();
        }
        self.runtime_pool.has_online_client(runtime_id)
            || self
                .remote_client
                .as_ref()
                .is_some_and(|client| client.runtime_id == runtime_id)
    }

    /// Returns the human-friendly display label for `runtime_id`.
    pub(in crate::app) fn runtime_display_label(&self, runtime_id: &str) -> String {
        if runtime_id == LOCAL_RUNTIME_ID {
            return self.local_runtime_label();
        }
        self.runtime_registry
            .remote(runtime_id)
            .map(RegisteredRuntime::display_label)
            .unwrap_or_else(|| runtime_id.to_string())
    }

    /// Resolves which runtime instance-scoped configuration surfaces
    /// (Management Center, Forge Hub, and Instance-Scoped Settings) target.
    pub(in crate::app) fn resolve_config_target_runtime_id(&self) -> String {
        let active_id = self.runtime_registry.active_runtime_id();
        self.config_scope.resolve_target_runtime_id(
            &self.ui_state.sidebar.runtime_scope,
            active_id,
            |id| self.runtime_registry.remote(id).is_some(),
            |id| self.is_runtime_online(id),
        )
    }

    /// Builds a [`BackendFacade`] together with a stable live-instance key so
    /// cached surfaces like [`UsageView`] can recognize unchanged bindings.
    pub(in crate::app) fn backend_binding_for_runtime(
        &self,
        runtime_id: &str,
    ) -> Option<(crate::usage::UsageBackendKey, BackendFacade)> {
        if runtime_id == LOCAL_RUNTIME_ID {
            if let Some(attached) = self.local_attached.as_ref() {
                return Some((
                    crate::usage::UsageBackendKey::new(
                        LOCAL_RUNTIME_ID,
                        Arc::as_ptr(&attached.backend) as usize,
                    ),
                    attached.backend.facade(),
                ));
            }
            if let Some(runtime) = self.runtime.as_ref() {
                return Some((
                    crate::usage::UsageBackendKey::new(
                        LOCAL_RUNTIME_ID,
                        Arc::as_ptr(runtime) as usize,
                    ),
                    Arc::new(NativeBackend::new(runtime.clone())).facade(),
                ));
            }
            return None;
        }
        if let Some(client) = self.runtime_pool.online_client(runtime_id) {
            return Some((
                crate::usage::UsageBackendKey::new(
                    runtime_id,
                    Arc::as_ptr(&client.backend) as usize,
                ),
                client.backend.facade(),
            ));
        }
        self.remote_client
            .as_ref()
            .filter(|client| client.runtime_id == runtime_id)
            .map(|client| {
                (
                    crate::usage::UsageBackendKey::new(
                        runtime_id,
                        Arc::as_ptr(&client.backend) as usize,
                    ),
                    client.backend.facade(),
                )
            })
    }

    /// Builds a [`BackendFacade`] for any currently online runtime without
    /// changing `active_authority_id` or disturbing the focal session.
    pub(in crate::app) fn backend_facade_for_runtime(
        &self,
        runtime_id: &str,
    ) -> Option<BackendFacade> {
        self.backend_binding_for_runtime(runtime_id)
            .map(|(_, facade)| facade)
    }

    /// Active backend facade for Instance-Scoped Settings subviews
    /// (`OperatorAccessView`, `ImChannelsView`) that follow the in-page
    /// `InstanceScopePicker` rather than the focal sidebar session.
    pub(crate) fn config_target_backend_facade(&self) -> Option<BackendFacade> {
        let target_id = self.resolve_config_target_runtime_id();
        self.backend_facade_for_runtime(&target_id)
            .or_else(|| self.backend.clone())
    }

    /// Builds the immutable picker snapshot shared by Management Center,
    /// Forge Hub, and Instance-Scoped Settings headers.
    pub(in crate::app) fn build_instance_scope_picker_snapshot(
        &self,
    ) -> InstanceScopePickerSnapshot {
        let visible = !self.runtime_registry.runtimes.is_empty();
        let target_runtime_id = self.resolve_config_target_runtime_id();
        let target_is_local = target_runtime_id == LOCAL_RUNTIME_ID;
        let target_is_online = self.is_runtime_online(&target_runtime_id);
        let target_label = self.runtime_display_label(&target_runtime_id);
        let target_os_kind = if target_is_local {
            self.local_runtime_os_kind()
        } else {
            self.remote_runtime_os_kind(&target_runtime_id)
        };

        let mut options = Vec::with_capacity(1 + self.runtime_registry.runtimes.len());
        options.push(InstanceScopeOption {
            runtime_id: LOCAL_RUNTIME_ID.to_string(),
            label: self.local_runtime_label(),
            is_local: true,
            is_online: self.is_runtime_online(LOCAL_RUNTIME_ID),
            os_kind: self.local_runtime_os_kind(),
        });
        for rt in &self.runtime_registry.runtimes {
            options.push(InstanceScopeOption {
                runtime_id: rt.id.clone(),
                label: rt.display_label(),
                is_local: false,
                is_online: self.is_runtime_online(&rt.id),
                os_kind: self.remote_runtime_os_kind(&rt.id),
            });
        }

        InstanceScopePickerSnapshot {
            visible,
            target_runtime_id,
            target_label,
            target_is_local,
            target_is_online,
            target_os_kind,
            options,
        }
    }

    /// Builds the multi-instance switcher snapshot displayed in the Settings
    /// header bar so users can jump between local and any registered remote
    /// runtime directly from Settings.
    pub(in crate::app) fn build_settings_instance_switcher_snapshot(
        &self,
    ) -> SettingsInstanceSwitcherSnapshot {
        let pending_id = self.runtime_switch_pending.as_deref();
        let active_runtime_id = pending_id
            .unwrap_or_else(|| self.runtime_registry.active_runtime_id())
            .to_string();
        let active_is_local = active_runtime_id == LOCAL_RUNTIME_ID;
        let active_label = self.runtime_display_label(&active_runtime_id);
        let active_is_connecting = pending_id.is_some();

        let mut options = Vec::with_capacity(1 + self.runtime_registry.runtimes.len());
        options.push(SettingsInstanceOption {
            runtime_id: LOCAL_RUNTIME_ID.to_string(),
            label: self.local_runtime_label(),
            is_local: true,
            is_online: self.is_runtime_online(LOCAL_RUNTIME_ID),
            is_connecting: pending_id == Some(LOCAL_RUNTIME_ID),
        });
        for rt in &self.runtime_registry.runtimes {
            let is_connecting = pending_id == Some(rt.id.as_str())
                || matches!(
                    self.runtime_pool.state(&rt.id),
                    Some(
                        RuntimeConnectionState::Connecting { .. }
                            | RuntimeConnectionState::Reconnecting { .. }
                    )
                );
            options.push(SettingsInstanceOption {
                runtime_id: rt.id.clone(),
                label: rt.display_label(),
                is_local: false,
                is_online: self.is_runtime_online(&rt.id),
                is_connecting,
            });
        }

        SettingsInstanceSwitcherSnapshot {
            active_runtime_id,
            active_label,
            active_is_local,
            active_is_connecting,
            options,
        }
    }

    /// Switches the active workbench runtime from the Settings header instance
    /// switcher while keeping instance-scoped Settings sections aligned and
    /// preserving any aggregated sidebar scope (`All` / `Online`).
    pub(in crate::app) fn switch_runtime_from_settings(
        &mut self,
        id: String,
        cx: &mut Context<Self>,
    ) {
        self.config_scope.clear_override();
        self.config_bound_runtime_id = None;
        if matches!(
            self.ui_state.sidebar.runtime_scope,
            SidebarRuntimeScope::Single { .. }
        ) {
            self.select_single_runtime_scope(id, cx);
        } else {
            self.switch_to_runtime(id, cx);
        }
        self.sync_config_target_views(cx);
        self.sync_connections_live_status(cx);
    }

    /// Selects an explicit in-page configuration target for Management Center,
    /// Forge Hub, and Instance-Scoped Settings without disturbing
    /// `active_authority_id` or the sidebar's `All` / `Online` scope.
    pub(in crate::app) fn select_config_target_runtime(
        &mut self,
        runtime_id: String,
        cx: &mut Context<Self>,
    ) {
        self.config_scope.set_override(runtime_id);
        self.config_bound_runtime_id = None;
        self.sync_config_target_views(cx);
        self.sync_connections_live_status(cx);
        cx.notify();
    }

    /// Initiates a background pooled connection for an offline configuration
    /// target so Management Center / Forge Hub can bind without stealing focal
    /// workbench authority.
    pub(in crate::app) fn connect_config_target_runtime(
        &mut self,
        runtime_id: String,
        cx: &mut Context<Self>,
    ) {
        if let Some(runtime) = self.runtime_registry.remote(&runtime_id).cloned() {
            self.connect_pooled_runtime_in_background(runtime, cx);
        }
    }

    pub(in crate::app) fn management_matches_active_authority(&self) -> bool {
        let config_target = self
            .config_bound_runtime_id
            .as_deref()
            .unwrap_or(LOCAL_RUNTIME_ID);
        config_target == self.runtime_registry.active_runtime_id()
    }

    pub(in crate::app) fn management_targets_local_runtime(&self) -> bool {
        self.config_bound_runtime_id
            .as_deref()
            .is_none_or(|id| id == LOCAL_RUNTIME_ID)
    }

    /// Rebinds Management Center, Forge Hub, and Instance-Scoped Settings
    /// subviews to the currently resolved configuration target runtime.
    pub(in crate::app) fn sync_config_target_views(&mut self, cx: &mut Context<Self>) {
        let target_id = self.resolve_config_target_runtime_id();
        let is_online = self.is_runtime_online(&target_id);
        if !is_online {
            return;
        }
        let binding_key = Some(target_id.clone());
        let target_changed = self.config_bound_runtime_id != binding_key;
        if !target_changed {
            return;
        }

        if target_id == LOCAL_RUNTIME_ID {
            let returning_from_remote = self
                .config_bound_runtime_id
                .as_deref()
                .is_some_and(|id| id != LOCAL_RUNTIME_ID);
            let repo_hub_default_tab =
                repo_hub_tab_from_default(self.ui_state.workbench.repo_hub_default_tab);
            let repo_hub_workspace_id = self
                .ui_state
                .workbench
                .repo_hub_workspace_id
                .as_deref()
                .and_then(|id| vibex_core::WorkspaceId::parse(id).ok());
            let repo_hub_state = self.ui_state.workbench.repo_hub.clone();
            if let Some(runtime) = self.runtime.clone()
                && self.local_attached.is_none()
            {
                let facade = Arc::new(NativeBackend::new(runtime.clone())).facade();
                self.plugin_slots.host.tool_bridge.set_runtime_handles(
                    Some(Arc::new(facade.clone())),
                    self.plugin_tokio_handle(cx),
                );
                self.config_bound_runtime_id = binding_key;
                self.sync_management_pairing_context_inner(false, cx);
                self.management_view
                    .update(cx, |management, cx| management.set_runtime(runtime, cx));
                self.forge_hub_view.update(cx, |hub, cx| {
                    hub.restore_persisted_state(
                        repo_hub_default_tab,
                        repo_hub_workspace_id,
                        repo_hub_state,
                        returning_from_remote,
                        cx,
                    );
                    hub.set_backend(Arc::new(facade.clone()), cx);
                });
                self.workflow_flowchart_view
                    .update(cx, |wf, cx| wf.set_backend(Some(facade), cx));
            } else if let Some(facade) = self.backend_facade_for_runtime(LOCAL_RUNTIME_ID) {
                self.config_bound_runtime_id = binding_key;
                self.sync_management_pairing_context_inner(false, cx);
                self.management_view.update(cx, |management, cx| {
                    management.set_backend(facade.clone(), cx)
                });
                self.forge_hub_view.update(cx, |hub, cx| {
                    hub.restore_persisted_state(
                        repo_hub_default_tab,
                        repo_hub_workspace_id,
                        repo_hub_state,
                        returning_from_remote,
                        cx,
                    );
                    hub.set_backend(Arc::new(facade.clone()), cx);
                });
                self.workflow_flowchart_view
                    .update(cx, |wf, cx| wf.set_backend(Some(facade), cx));
            }
        } else if let Some(facade) = self.backend_facade_for_runtime(&target_id) {
            self.config_bound_runtime_id = binding_key;
            self.sync_management_pairing_context_inner(false, cx);
            self.management_view.update(cx, |management, cx| {
                management.set_backend(facade.clone(), cx)
            });
            self.forge_hub_view
                .update(cx, |hub, cx| hub.set_backend(Arc::new(facade.clone()), cx));
            self.workflow_flowchart_view
                .update(cx, |wf, cx| wf.set_backend(Some(facade), cx));
        }

        if self.config_bound_runtime_id.as_deref() == Some(target_id.as_str()) {
            self.sync_agent_tool_state(cx);
            self.reset_settings_for_authority_switch(cx);
        }
    }

    pub(in crate::app) fn reset_settings_for_authority_switch(&self, cx: &mut Context<Self>) {
        // Authority changes can run while `FoundationSettings` is already
        // leased on the call stack (e.g. navigating from Settings to
        // Management Center), so defer the settings refresh until the outer
        // entity update releases its lease.
        let settings_view = self.settings_view.clone();
        cx.defer(move |cx| {
            settings_view.update(cx, |settings, cx| {
                settings.reset_for_authority_switch(cx);
            });
        });
    }

    /// Selects a runtime filter for the cross-instance Usage dashboard without
    /// changing `active_authority_id` or the sidebar scope.
    pub(in crate::app) fn select_usage_runtime_filter(
        &mut self,
        filter: UsageRuntimeFilter,
        cx: &mut Context<Self>,
    ) {
        if self.usage_runtime_filter != filter {
            self.usage_runtime_filter = filter;
            self.sync_usage_view_backends(cx);
            cx.notify();
        }
    }

    /// Pushes the active [`UsageRuntimeFilter`]'s online backend set to
    /// [`UsageView`] so `All instances` aggregates usage across every online
    /// machine while a single-instance filter queries only that host.
    pub(in crate::app) fn all_usage_backend_bindings(
        &self,
    ) -> Vec<(crate::usage::UsageBackendKey, BackendFacade)> {
        let mut list = Vec::new();
        if let Some(local) = self.backend_binding_for_runtime(LOCAL_RUNTIME_ID) {
            list.push(local);
        }
        for rt in &self.runtime_registry.runtimes {
            if let Some(remote) = self.backend_binding_for_runtime(&rt.id) {
                list.push(remote);
            }
        }
        if list.is_empty()
            && let Some(remote) = self.remote_client.as_ref()
        {
            list.push((
                crate::usage::UsageBackendKey::new(
                    remote.runtime_id.clone(),
                    Arc::as_ptr(&remote.backend) as usize,
                ),
                remote.backend.facade(),
            ));
        }
        list
    }

    pub(in crate::app) fn sync_usage_view_backends(&mut self, cx: &mut Context<Self>) {
        let resolved = self
            .usage_runtime_filter
            .resolved(|id| self.runtime_registry.remote(id).is_some());
        self.usage_runtime_filter = resolved.clone();

        let all_bindings = self.all_usage_backend_bindings();
        let bindings: Vec<(crate::usage::UsageBackendKey, BackendFacade)> = match resolved {
            UsageRuntimeFilter::All => all_bindings.clone(),
            UsageRuntimeFilter::Instance(ref runtime_id) => self
                .backend_binding_for_runtime(runtime_id)
                .into_iter()
                .collect(),
        };

        self.usage_view.update(cx, |usage, cx| {
            usage.sync_today_backends(all_bindings, cx);
            usage.sync_backends(bindings, cx);
        });
    }

    /// Renders the compact inline `InstanceScopePicker` pill in the top bar
    /// beside Management Center or Repo Hub when remote instances exist.
    pub(in crate::app) fn render_instance_scope_picker_bar(
        &self,
        id: &'static str,
        picker: &InstanceScopePickerSnapshot,
        cx: &Context<Self>,
    ) -> AnyElement {
        let is_dark = cx.theme().is_dark();
        let pill_bg = if !picker.target_is_local {
            cx.theme()
                .primary
                .opacity(if is_dark { 0.18 } else { 0.12 })
        } else {
            cx.theme()
                .secondary
                .opacity(if is_dark { 0.55 } else { 0.72 })
        };
        let pill_fg = if !picker.target_is_local {
            cx.theme().primary
        } else {
            cx.theme().foreground
        };
        let entity = cx.weak_entity();
        let target_id = picker.target_runtime_id.clone();
        let options = picker.options.clone();

        h_flex()
            .id(id)
            .flex_none()
            .items_center()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                Button::new(SharedString::from(format!("{id}-btn")))
                    .xsmall()
                    .ghost()
                    .compact()
                    .bg(pill_bg)
                    .text_color(pill_fg)
                    .rounded(px(7.0))
                    .px_2p5()
                    .tooltip(locale::text("Configuration target", "配置目标", "設定目標"))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1p5()
                            .child(render_runtime_scope_icon(
                                picker.target_os_kind,
                                picker.target_is_local,
                                picker.target_is_online,
                                pill_fg,
                            ))
                            .child(
                                div()
                                    .max_w(px(180.0))
                                    .truncate()
                                    .text_xs()
                                    .font_medium()
                                    .text_color(pill_fg)
                                    .child(picker.target_label.clone()),
                            )
                            .child(
                                Icon::new(IconName::ChevronDown)
                                    .size(px(11.0))
                                    .text_color(pill_fg.opacity(0.75)),
                            ),
                    )
                    .dropdown_menu(move |mut menu, _window, _cx| {
                        for opt in &options {
                            let opt_id = opt.runtime_id.clone();
                            let checked = opt_id == target_id;
                            let ent = entity.clone();
                            let label = if opt.is_online || opt.is_local {
                                opt.label.clone()
                            } else {
                                format!(
                                    "{} · {}",
                                    opt.label,
                                    locale::text("Offline", "离线", "離線")
                                )
                            };
                            menu = menu.item(PopupMenuItem::new(label).checked(checked).on_click(
                                move |_, _, cx| {
                                    let _ = ent.update(cx, |this, cx| {
                                        this.select_config_target_runtime(opt_id.clone(), cx);
                                    });
                                },
                            ));
                        }
                        menu
                    }),
            )
            .into_any_element()
    }

    /// Renders a calm borderless offline state card when an instance-scoped
    /// configuration surface targets a currently disconnected remote runtime.
    pub(in crate::app) fn render_instance_offline_card(
        &self,
        id: &'static str,
        runtime_id: &str,
        runtime_label: &str,
        cx: &Context<Self>,
    ) -> AnyElement {
        let is_dark = cx.theme().is_dark();
        let connect_id = runtime_id.to_string();
        let title = locale::text("{} is currently offline", "{} 当前离线", "{} 目前離線")
            .replace("{}", runtime_label);
        let subtitle = locale::text(
            "Connect to this instance to manage its Agents, Skills, MCP servers, and settings.",
            "连接此实例以管理其 Agents、Skills、MCP 服务器及实例配置。",
            "連線此執行個體以管理其 Agents、Skills、MCP 伺服器及執行個體設定。",
        );

        div()
            .id(id)
            .flex_1()
            .min_w_0()
            .min_h_0()
            .w_full()
            .flex()
            .items_center()
            .justify_center()
            .p_6()
            .child(
                v_flex()
                    .w(px(420.0))
                    .max_w_full()
                    .items_center()
                    .gap_4()
                    .p_6()
                    .rounded(px(14.0))
                    .bg(cx
                        .theme()
                        .secondary
                        .opacity(if is_dark { 0.32 } else { 0.48 }))
                    .child(
                        div()
                            .size(px(40.0))
                            .rounded(px(10.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(cx
                                .theme()
                                .secondary
                                .opacity(if is_dark { 0.7 } else { 0.85 }))
                            .child(
                                Icon::default()
                                    .path("icons/vibex/server.svg")
                                    .size(px(18.0))
                                    .text_color(cx.theme().muted_foreground),
                            ),
                    )
                    .child(
                        v_flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .text_color(cx.theme().foreground)
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_center()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(subtitle),
                            ),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new(SharedString::from(format!("{id}-connect")))
                                    .small()
                                    .primary()
                                    .label(locale::text("Connect now", "立即连接", "立即連線"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.connect_config_target_runtime(connect_id.clone(), cx);
                                    })),
                            )
                            .child(
                                Button::new(SharedString::from(format!("{id}-local")))
                                    .small()
                                    .ghost()
                                    .label(locale::text("Switch to local", "切回本机", "切回本機"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.select_config_target_runtime(
                                            LOCAL_RUNTIME_ID.to_string(),
                                            cx,
                                        );
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// Renders the compact borderless `UsageRuntimeFilter` bar at the top of
    /// Usage Statistics when remote instances exist.
    pub(in crate::app) fn render_usage_runtime_filter_bar(&self, cx: &Context<Self>) -> AnyElement {
        let is_dark = cx.theme().is_dark();
        let active_filter = self.usage_runtime_filter.clone();
        let mut online_count = usize::from(self.is_runtime_online(LOCAL_RUNTIME_ID));
        for rt in &self.runtime_registry.runtimes {
            if self.is_runtime_online(&rt.id) {
                online_count += 1;
            }
        }

        let current_label = match &active_filter {
            UsageRuntimeFilter::All => format!(
                "{} ({online_count})",
                locale::text("All instances", "全部实例", "全部執行個體")
            ),
            UsageRuntimeFilter::Instance(id) => self.runtime_display_label(id),
        };
        let is_filtered_remote = matches!(
            &active_filter,
            UsageRuntimeFilter::Instance(id) if id != LOCAL_RUNTIME_ID
        );
        let pill_bg = if is_filtered_remote {
            cx.theme()
                .primary
                .opacity(if is_dark { 0.18 } else { 0.12 })
        } else {
            cx.theme()
                .secondary
                .opacity(if is_dark { 0.55 } else { 0.72 })
        };
        let pill_fg = if is_filtered_remote {
            cx.theme().primary
        } else {
            cx.theme().foreground
        };

        let entity = cx.weak_entity();
        let mut items: Vec<(UsageRuntimeFilter, String, bool)> =
            Vec::with_capacity(2 + self.runtime_registry.runtimes.len());
        items.push((
            UsageRuntimeFilter::All,
            format!(
                "{} ({online_count})",
                locale::text("All instances", "全部实例", "全部執行個體")
            ),
            true,
        ));
        items.push((
            UsageRuntimeFilter::Instance(LOCAL_RUNTIME_ID.to_string()),
            self.local_runtime_label(),
            self.is_runtime_online(LOCAL_RUNTIME_ID),
        ));
        for rt in &self.runtime_registry.runtimes {
            items.push((
                UsageRuntimeFilter::Instance(rt.id.clone()),
                rt.display_label(),
                self.is_runtime_online(&rt.id),
            ));
        }

        h_flex()
            .id("usage-runtime-filter-bar")
            .flex_none()
            .items_center()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                Button::new("usage-runtime-filter-btn")
                    .xsmall()
                    .ghost()
                    .compact()
                    .bg(pill_bg)
                    .text_color(pill_fg)
                    .rounded(px(7.0))
                    .px_2p5()
                    .tooltip(locale::text("Usage scope", "统计范围", "統計範圍"))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .max_w(px(180.0))
                                    .truncate()
                                    .text_xs()
                                    .font_medium()
                                    .text_color(pill_fg)
                                    .child(current_label),
                            )
                            .child(
                                Icon::new(IconName::ChevronDown)
                                    .size(px(11.0))
                                    .text_color(pill_fg.opacity(0.75)),
                            ),
                    )
                    .dropdown_menu(move |mut menu, _window, _cx| {
                        for (opt_filter, opt_label, is_online) in &items {
                            let checked = *opt_filter == active_filter;
                            let next_filter = opt_filter.clone();
                            let ent = entity.clone();
                            let label = if *is_online {
                                opt_label.clone()
                            } else {
                                format!(
                                    "{} · {}",
                                    opt_label,
                                    locale::text("Offline", "离线", "離線")
                                )
                            };
                            menu = menu.item(
                                PopupMenuItem::new(label)
                                    .checked(checked)
                                    .disabled(!*is_online)
                                    .on_click(move |_, _, cx| {
                                        let _ = ent.update(cx, |this, cx| {
                                            this.select_usage_runtime_filter(
                                                next_filter.clone(),
                                                cx,
                                            );
                                        });
                                    }),
                            );
                        }
                        menu
                    }),
            )
            .into_any_element()
    }

    /// Computes focal sidebar summary counts and attention items directly from
    /// live workbench state without deep-cloning all workspaces, projects, and
    /// sessions into a throwaway [`RuntimeSidebarMirror`].
    pub(in crate::app) fn summarize_focal_sidebar(&self, active_id: &str) -> FocalSidebarSummary {
        let is_local = active_id == LOCAL_RUNTIME_ID;
        let runtime_name = if is_local {
            self.local_runtime_label()
        } else {
            self.runtime_registry
                .remote(active_id)
                .map(RegisteredRuntime::display_label)
                .unwrap_or_else(|| active_id.to_string())
        };
        let mut visible_projects: std::collections::HashSet<&str> =
            std::collections::HashSet::with_capacity(self.workspaces.len());
        for (project, ws) in &self.workspaces {
            if self.is_bot_home_workspace_record(ws)
                || self.is_bot_home_root_path(&project.root_path)
            {
                continue;
            }
            visible_projects.insert(project.id.as_str());
        }
        let mut summary = FocalSidebarSummary::default();
        for session in &self.sessions {
            if !session_belongs_on_sidebar(session)
                || self.is_side_chat_session_id(session.id.as_str())
                || self.is_bot_session_record(session)
                || !visible_projects.contains(session.project_id.as_str())
                || session.archived_at_ms.is_some()
                || session.deleted_at_ms.is_some()
            {
                continue;
            }
            let row_state = self.sidebar_session_row_state(session);
            if row_state == AgentSessionState::Archived {
                continue;
            }
            summary.total_session_count += 1;
            if matches!(
                row_state,
                AgentSessionState::Running | AgentSessionState::Initializing
            ) {
                summary.running_count += 1;
            }
            if matches!(
                row_state,
                AgentSessionState::NeedsInput | AgentSessionState::Error
            ) {
                summary.attention_count += 1;
                summary.attention_items.push(CrossInstanceAttentionItem {
                    scoped_session_id: ScopedId::new(active_id.to_string(), session.id.clone()),
                    workspace_id: session.workspace_id.clone(),
                    project_id: session.project_id.clone(),
                    runtime_name: runtime_name.clone(),
                    is_local,
                    title: self.display_session_title(session),
                    agent_id: session.agent_id.to_string(),
                    is_error: row_state == AgentSessionState::Error,
                    updated_at_ms: session.updated_at_ms,
                    is_selected: self.selected_session_id.as_ref() == Some(&session.id),
                });
            }
        }
        summary
    }

    /// Builds the pure Phase 3 aggregated sidebar projection across local and
    /// all registered remote runtimes.
    pub(in crate::app) fn build_aggregated_sidebar_model_for_render(
        &self,
    ) -> AggregatedSidebarModel {
        let active_id = self.runtime_registry.active_runtime_id();
        let focal_summary = if self.sessions_loaded || self.sidebar_mirrors.get(active_id).is_none()
        {
            Some(self.summarize_focal_sidebar(active_id))
        } else {
            None
        };
        let mut descriptors = Vec::with_capacity(1 + self.runtime_registry.runtimes.len());
        descriptors.push(RuntimeDescriptor {
            runtime_id: LOCAL_RUNTIME_ID.to_string(),
            authority_key: SidebarUiState::LOCAL_AUTHORITY.to_string(),
            display_name: self.local_runtime_label(),
            is_local: true,
            os_kind: self.local_runtime_os_kind(),
            is_online: true,
            is_connecting: self.runtime_switch_pending.as_deref() == Some(LOCAL_RUNTIME_ID),
            needs_attention_home_conflict: false,
            route_badge: None,
            last_online_at_ms: None,
        });
        for runtime in &self.runtime_registry.runtimes {
            let id = runtime.id.as_str();
            let is_online = self.runtime_pool.has_online_client(id)
                || self
                    .remote_client
                    .as_ref()
                    .is_some_and(|client| client.runtime_id == id);
            let is_connecting = self.runtime_switch_pending.as_deref() == Some(id)
                || self
                    .runtime_pool
                    .state(id)
                    .is_some_and(RuntimeConnectionState::is_connecting_or_reconnecting);
            let route_badge = self
                .runtime_pool
                .state(id)
                .and_then(|state| match state {
                    RuntimeConnectionState::Online { route } => Some(*route),
                    _ => None,
                })
                .map(|badge| match badge {
                    RuntimeRouteBadge::Ssh => "SSH".to_string(),
                    RuntimeRouteBadge::Wsl => "WSL".to_string(),
                    RuntimeRouteBadge::LocalNetwork => "LAN".to_string(),
                    RuntimeRouteBadge::Relay => "Relay".to_string(),
                })
                .or_else(|| {
                    if self.ssh_profile_for_runtime(id).is_some() {
                        Some("SSH".to_string())
                    } else if self.wsl_runtime_labels.contains_key(id) {
                        Some("WSL".to_string())
                    } else {
                        None
                    }
                });
            let last_online_at_ms = self
                .runtime_pool
                .slot(id)
                .and_then(|slot| slot.last_online_at_ms)
                .or(runtime.last_connected_at_ms);
            descriptors.push(RuntimeDescriptor {
                runtime_id: runtime.id.clone(),
                authority_key: remote_authority_key(&runtime.credential),
                display_name: runtime.display_label(),
                is_local: false,
                os_kind: self.remote_runtime_os_kind(id),
                is_online,
                is_connecting,
                needs_attention_home_conflict: self
                    .runtime_pool
                    .pending_home_conflict(id)
                    .is_some(),
                route_badge,
                last_online_at_ms,
            });
        }
        build_aggregated_sidebar_summary_model(
            &self.ui_state.sidebar.runtime_scope,
            &descriptors,
            active_id,
            self.selected_session_id.as_ref(),
            focal_summary.as_ref(),
            &self.sidebar_mirrors,
            &self.ui_state.sidebar,
            unix_timestamp_ms(),
        )
    }

    pub(in crate::app) fn render_aggregated_runtime_os_icon(
        os_kind: vibex_topbar_ui::RuntimeOsKind,
        is_local: bool,
        is_online: bool,
        cx: &App,
    ) -> AnyElement {
        let color = if is_online {
            cx.theme().sidebar_foreground.opacity(0.82)
        } else {
            cx.theme().muted_foreground.opacity(0.65)
        };
        Icon::default()
            .path(runtime_os_icon_path(os_kind, is_local))
            .size(px(13.0))
            .text_color(color)
            .into_any_element()
    }

    pub(in crate::app) fn all_registered_runtime_ids(&self) -> Vec<String> {
        std::iter::once(LOCAL_RUNTIME_ID.to_string())
            .chain(
                self.runtime_registry
                    .runtimes
                    .iter()
                    .map(|rt| rt.id.clone()),
            )
            .collect()
    }

    pub(in crate::app) fn visible_aggregated_runtime_ids(&self) -> Vec<String> {
        let available_ids = self.all_registered_runtime_ids();
        let ordered_ids = self.ui_state.sidebar.ordered_runtime_ids(&available_ids);
        let online_only = matches!(
            self.ui_state.sidebar.runtime_scope,
            SidebarRuntimeScope::Online
        );
        ordered_ids
            .into_iter()
            .filter(|rt_id| {
                !online_only || rt_id == LOCAL_RUNTIME_ID || self.is_runtime_online(rt_id)
            })
            .collect()
    }

    pub(in crate::app) fn start_sidebar_runtime_drag(
        &mut self,
        runtime_id: &str,
        cx: &mut Context<Self>,
    ) {
        self.sidebar_runtime_dragging_id = Some(runtime_id.to_string());
        self.sidebar_runtime_drop_target = None;
        cx.notify();
    }

    pub(in crate::app) fn update_sidebar_runtime_drop_target(
        &mut self,
        next: Option<SidebarRuntimeDropTarget>,
        cx: &mut Context<Self>,
    ) {
        if self.sidebar_runtime_drop_target != next {
            self.sidebar_runtime_drop_target = next;
            cx.notify();
        }
    }

    pub(in crate::app) fn finish_sidebar_runtime_drag(
        &mut self,
        dragged_id: &str,
        available_ids: &[String],
        fallback_target: Option<SidebarRuntimeDropTarget>,
        cx: &mut Context<Self>,
    ) {
        let target = self.sidebar_runtime_drop_target.take().or(fallback_target);
        self.sidebar_runtime_dragging_id = None;
        if let Some(target) = target
            && target.runtime_id != dragged_id
            && self.ui_state.sidebar.reorder_runtime_relative(
                dragged_id,
                &target.runtime_id,
                target.after,
                available_ids,
            )
        {
            self.queue_ui_state();
        }
        cx.notify();
    }

    /// Renders the shared multi-instance horizontal tab strip when an
    /// aggregated runtime scope (`All` / `Online`) is in `Tabs` layout.
    ///
    /// Mounted directly above the `[ Projects | Bots ]` switcher in
    /// [`Self::render_agent_sidebar_top_nav`] so selecting an instance updates
    /// both Projects and Bots sidebars together.
    pub(in crate::app) fn render_sidebar_instance_tabs_strip_if_active(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let is_aggregated = !self.runtime_registry.runtimes.is_empty()
            && self.ui_state.sidebar.runtime_scope.is_aggregated();
        if !is_aggregated || !self.ui_state.sidebar.multi_instance_layout.is_tabs() {
            return None;
        }
        let model = self.build_aggregated_sidebar_model_for_render();
        let active_id = self.runtime_registry.active_runtime_id().to_string();
        let available_ids = self.all_registered_runtime_ids();
        let selected_tab_id = self
            .sidebar_multi_instance_selected_tab_id
            .as_ref()
            .filter(|id| model.sections.iter().any(|s| s.runtime_id == **id))
            .cloned()
            .or_else(|| {
                model
                    .sections
                    .iter()
                    .find(|s| s.runtime_id == active_id)
                    .map(|s| s.runtime_id.clone())
            })
            .or_else(|| model.sections.first().map(|s| s.runtime_id.clone()));
        selected_tab_id.as_deref().map(|selected_id| {
            self.render_aggregated_instance_tabs(
                &model.sections,
                selected_id,
                &active_id,
                &available_ids,
                cx,
            )
        })
    }

    /// Renders the aggregated sidebar (`All` / `Online` scopes) in either:
    /// - `Grouped`: collapsible, draggable per-instance sections with clean tonal
    ///   host headers and full single-instance tree parity inside each instance.
    /// - `Tabs`: renders the selected instance's full tree under the shared
    ///   instance tab strip pinned above `[ Projects | Bots ]`.
    ///
    /// Returns `(optional_pinned_tabs_strip, scrollable_list_elements)`.
    pub(in crate::app) fn render_aggregated_sidebar_content(
        &mut self,
        groups: &Rc<Vec<SidebarProjectProjection>>,
        selected_workspace_id: Option<String>,
        reorder_enabled: bool,
        strings: &'static Strings,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Option<AnyElement>, Vec<AnyElement>) {
        let model = self.build_aggregated_sidebar_model_for_render();
        let active_id = self.runtime_registry.active_runtime_id().to_string();
        let available_ids = self.all_registered_runtime_ids();
        let layout = self.ui_state.sidebar.multi_instance_layout;
        let is_dark = cx.theme().is_dark();
        let mut elements: Vec<AnyElement> = Vec::new();

        // Resolve the selected instance tab when Tabs layout is active.
        let selected_tab_id: Option<String> = if layout.is_tabs() && !model.sections.is_empty() {
            self.sidebar_multi_instance_selected_tab_id
                .as_ref()
                .filter(|id| model.sections.iter().any(|s| s.runtime_id == **id))
                .cloned()
                .or_else(|| {
                    model
                        .sections
                        .iter()
                        .find(|s| s.runtime_id == active_id)
                        .map(|s| s.runtime_id.clone())
                })
                .or_else(|| model.sections.first().map(|s| s.runtime_id.clone()))
        } else {
            None
        };

        if let Some(next_tab_id) = selected_tab_id.as_deref() {
            if self.sidebar_last_rendered_instance_tab_id.as_deref() != Some(next_tab_id) {
                if let Some(prev_tab_id) = self.sidebar_last_rendered_instance_tab_id.take() {
                    let offset_y =
                        normalize_sidebar_scroll_offset_y(self.sidebar_scroll.offset().y);
                    self.sidebar_instance_tab_scroll_offsets
                        .insert(prev_tab_id, offset_y);
                }
                self.sidebar_last_rendered_instance_tab_id = Some(next_tab_id.to_string());
                if self.pending_sidebar_instance_tab_scroll_restore.is_none()
                    && !self.pending_sidebar_locate_selected
                {
                    self.restore_sidebar_instance_tab_scroll_offset(next_tab_id);
                }
            }
        } else {
            self.sidebar_last_rendered_instance_tab_id = None;
        }

        // The shared horizontal instance tab strip now mounts above
        // `[ Projects | Bots ]` inside `render_agent_sidebar_top_nav`.
        let instance_tabs_strip: Option<AnyElement> = None;

        // 1. Inline connecting banner (Esc-cancellable)
        if let Some(pending_id) = self.runtime_switch_pending.clone() {
            let target_name = if pending_id == LOCAL_RUNTIME_ID {
                self.local_runtime_label()
            } else {
                self.runtime_registry
                    .remote(&pending_id)
                    .map(RegisteredRuntime::display_label)
                    .unwrap_or(pending_id)
            };
            let connecting_text = locale::text(
                "Connecting to {} · press Esc to cancel",
                "正在连接 {} · 按 Esc 取消",
                "正在連線 {} · 按 Esc 取消",
            )
            .replace("{}", &target_name);
            elements.push(
                h_flex()
                    .id("agg-connecting-banner")
                    .w_full()
                    .items_center()
                    .gap_2()
                    .px_2p5()
                    .py_1p5()
                    .rounded(px(8.0))
                    .bg(cx.theme().warning.opacity(0.12))
                    .child(Spinner::new().xsmall().color(cx.theme().warning))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(cx.theme().foreground)
                            .child(connecting_text),
                    )
                    .child(
                        Button::new("agg-connecting-cancel")
                            .xsmall()
                            .with_variant(sidebar_ghost_variant(cx))
                            .label(locale::text("Cancel", "取消", "取消"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cancel_pending_runtime_switch(cx);
                            })),
                    )
                    .into_any_element(),
            );
        }

        // 2. Cross-instance "Waiting for you" band
        if !model.attention_items.is_empty() {
            let attention_count = model.attention_items.len();
            let mut attention_block = v_flex().id("agg-waiting-for-you").w_full().gap_0p5().child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap_1p5()
                    .px_1p5()
                    .pb_1()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(cx.theme().sidebar_foreground.opacity(0.60))
                            .child(locale::text("Waiting for you", "等你处理", "等你處理")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_features(tabular_numerals())
                            .text_color(cx.theme().sidebar_foreground.opacity(0.45))
                            .child(attention_count.to_string()),
                    ),
            );
            for item in model.attention_items {
                let row_id = scoped_element_id(
                    "agg-attn",
                    &item.scoped_session_id.runtime_id,
                    item.scoped_session_id.id.as_str(),
                );
                let rt_id = item.scoped_session_id.runtime_id.clone();
                let sid = item.scoped_session_id.id.clone();
                let show_pill = item.show_host_pill();
                let host_pill_text = item.runtime_name.clone();
                let dot_color = if item.is_error {
                    cx.theme().danger
                } else {
                    cx.theme().warning
                };
                let attn_hover_key = motion::hover_key(
                    "sidebar-agg-attn",
                    format!(
                        "{}:{}",
                        item.scoped_session_id.runtime_id,
                        item.scoped_session_id.id.as_str()
                    ),
                );
                let attn_owns_fill = item.is_selected;
                attention_block = attention_block.child(
                    h_flex()
                        .id(row_id)
                        .w_full()
                        .h(px(30.0))
                        .items_center()
                        .gap_2()
                        .px_2()
                        .rounded(px(7.0))
                        .cursor_pointer()
                        .bg(if item.is_selected {
                            sidebar_selected_session_background(
                                cx.theme().sidebar_accent,
                                cx.theme().is_dark(),
                            )
                        } else {
                            cx.theme().transparent
                        })
                        .on_hover(motion::hover_track_row_listener(
                            cx.entity_id(),
                            SIDEBAR_SESSION_LIST_HOVER_TRACK,
                            attn_hover_key.clone(),
                            attn_owns_fill,
                        ))
                        .on_prepaint(motion::hover_track_row_prepaint(
                            SIDEBAR_SESSION_LIST_HOVER_TRACK,
                            attn_hover_key,
                            7.0,
                            attn_owns_fill,
                        ))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.select_scoped_session_with_options(
                                rt_id.clone(),
                                sid.clone(),
                                true,
                                true,
                                cx,
                            );
                        }))
                        .child(div().flex_none().child(sidebar_agent_logo(
                            &item.agent_id,
                            item.is_selected,
                            cx,
                        )))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_sm()
                                .text_color(cx.theme().sidebar_foreground)
                                .child(item.title),
                        )
                        .when(show_pill, |this| {
                            this.child(
                                div()
                                    .flex_none()
                                    .max_w(px(96.0))
                                    .truncate()
                                    .px_1p5()
                                    .py(px(1.0))
                                    .rounded(px(4.0))
                                    .bg(cx.theme().secondary.opacity(0.75))
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(host_pill_text),
                            )
                        })
                        .child(div().flex_none().size(px(7.0)).rounded_full().bg(dot_color)),
                );
            }
            elements.push(attention_block.into_any_element());
            elements.push(
                div()
                    .w_full()
                    .h(px(1.0))
                    .my_0p5()
                    .bg(cx.theme().sidebar_border.opacity(0.45))
                    .into_any_element(),
            );
        }

        // 3. Layout-specific instance tree rendering
        if let Some(selected_id) = selected_tab_id {
            if let Some(section) = model
                .sections
                .iter()
                .find(|section| section.runtime_id == selected_id)
            {
                let is_focal = section.runtime_id == active_id;
                let body = self.render_aggregated_instance_body(
                    section,
                    is_focal,
                    groups,
                    selected_workspace_id,
                    reorder_enabled,
                    strings,
                    cx,
                );
                elements.extend(body);
            }
            return (instance_tabs_strip, elements);
        }

        // Grouped layout: draggable & collapsible per-instance sections with
        // clean tonal host bars and symmetric metadata (no floating hairlines).
        let weak_self = cx.entity().downgrade();
        let can_reorder = model.sections.len() > 1;
        let visible_ids: Vec<String> = model
            .sections
            .iter()
            .map(|section| section.runtime_id.clone())
            .collect();
        let mut grouped_sections = v_flex().w_full().min_w_0().gap(px(10.0));
        for (section_idx, section) in model.sections.into_iter().enumerate() {
            let rt_id = section.runtime_id.clone();
            let display_name = section.display_name.clone();
            let is_local = section.is_local;
            let is_online = section.is_online;
            let is_focal = rt_id == active_id;
            let is_conflict = section.needs_attention_home_conflict;
            let hover_group = scoped_element_id("agg-rt-grp", &rt_id, "hdr");
            let is_dragging_self = cx.has_active_drag()
                && self.sidebar_runtime_dragging_id.as_deref() == Some(rt_id.as_str());
            let drop_after = cx
                .has_active_drag()
                .then_some(self.sidebar_runtime_drop_target.as_ref())
                .flatten()
                .filter(|target| target.runtime_id == rt_id)
                .map(|target| target.after);
            let drop_active = drop_after.is_some();

            let drag_payload = SidebarRuntimeSectionDrag {
                runtime_id: rt_id.clone(),
                label: SharedString::from(display_name.clone()),
                os_kind: section.os_kind,
                is_local,
                is_online,
            };

            let status_dot_color = if is_conflict || section.is_connecting {
                cx.theme().warning
            } else if is_online {
                cx.theme().success
            } else {
                cx.theme().muted_foreground.opacity(0.45)
            };

            let route_text: String = if is_local {
                locale::text("Local", "本机", "本機").to_string()
            } else {
                section
                    .route_badge
                    .clone()
                    .unwrap_or_else(|| locale::text("Remote", "远程", "遠端").to_string())
            };

            let trailing_meta: AnyElement = if is_conflict {
                h_flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_medium()
                            .text_color(cx.theme().warning)
                            .child(locale::text("Needs action", "待处理", "待處理")),
                    )
                    .into_any_element()
            } else if section.is_connecting {
                Spinner::new()
                    .xsmall()
                    .color(cx.theme().warning)
                    .into_any_element()
            } else if section.collapsed && section.attention_count > 0 {
                let text = locale::text("{} waiting", "{} 等待", "{} 等待")
                    .replace("{}", &section.attention_count.to_string());
                h_flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .child(div().size(px(6.0)).rounded_full().bg(cx.theme().warning))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_medium()
                            .text_color(cx.theme().warning)
                            .child(text),
                    )
                    .into_any_element()
            } else if section.collapsed && section.running_count > 0 {
                let text = locale::text("{} running", "{} 运行中", "{} 執行中")
                    .replace("{}", &section.running_count.to_string());
                h_flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .child(div().size(px(6.0)).rounded_full().bg(cx.theme().primary))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(cx.theme().muted_foreground)
                            .child(text),
                    )
                    .into_any_element()
            } else if !is_online {
                let label = section
                    .offline_relative_label
                    .clone()
                    .unwrap_or_else(|| locale::text("Offline", "离线", "離線").to_string());
                div()
                    .flex_none()
                    .text_size(px(11.0))
                    .text_color(cx.theme().muted_foreground.opacity(0.68))
                    .child(label)
                    .into_any_element()
            } else {
                h_flex()
                    .flex_none()
                    .items_center()
                    .gap_1p5()
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(cx.theme().muted_foreground.opacity(0.75))
                            .child(route_text),
                    )
                    .when(section.total_session_count > 0, |this| {
                        this.child(
                            div()
                                .min_w(px(18.0))
                                .h(px(18.0))
                                .px_1()
                                .rounded_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .bg(cx.theme().foreground.opacity(if is_dark {
                                    0.07
                                } else {
                                    0.06
                                }))
                                .text_size(px(10.5))
                                .font_medium()
                                .font_features(tabular_numerals())
                                .text_color(cx.theme().muted_foreground)
                                .child(section.total_session_count.to_string()),
                        )
                    })
                    .into_any_element()
            };

            let frosted_glass = self.ui_state.appearance.sidebar_frosted_glass;
            let header_bg = if drop_active {
                cx.theme().sidebar_accent.opacity(0.22)
            } else if frosted_glass {
                theme::sidebar_frosted_section_surface(is_dark, is_focal, false)
            } else if is_focal {
                if is_dark {
                    crate::motion::mix(cx.theme().sidebar, cx.theme().foreground, 0.06)
                } else {
                    cx.theme().foreground.opacity(0.05)
                }
            } else if is_dark {
                crate::motion::mix(cx.theme().sidebar, cx.theme().foreground, 0.032)
            } else {
                cx.theme().foreground.opacity(0.028)
            };
            let header_hover_bg = if frosted_glass {
                theme::sidebar_frosted_section_surface(is_dark, is_focal, true)
            } else if is_dark {
                crate::motion::mix(cx.theme().sidebar, cx.theme().foreground, 0.085)
            } else {
                cx.theme().foreground.opacity(0.068)
            };
            let header_border = if drop_active {
                cx.theme().drag_border.opacity(0.75)
            } else if is_focal {
                cx.theme()
                    .sidebar_border
                    .opacity(if is_dark { 0.70 } else { 0.65 })
            } else {
                cx.theme()
                    .sidebar_border
                    .opacity(if is_dark { 0.38 } else { 0.42 })
            };

            let toggle_rt_id = rt_id.clone();
            let drag_entity = weak_self.clone();
            let move_rt_id = rt_id.clone();
            let move_visible_ids = visible_ids.clone();
            let drop_rt_id = rt_id.clone();
            let drop_visible_ids = visible_ids.clone();
            let drop_available_ids = available_ids.clone();
            let focus_rt_id = rt_id.clone();
            let new_sess_rt_id = rt_id.clone();
            let menu_entity = weak_self.clone();
            let menu_rt_id = rt_id.clone();
            let menu_available_ids = available_ids.clone();
            let ctx_entity = weak_self.clone();
            let ctx_rt_id = rt_id.clone();
            let ctx_available_ids = available_ids.clone();
            let can_move_top = section_idx > 0;

            let header = h_flex()
                .id(scoped_element_id("agg-rt-hdr", &rt_id, "header"))
                .group(hover_group.clone())
                .relative()
                .w_full()
                .h(px(30.0))
                .items_center()
                .gap_1p5()
                .px_2()
                .rounded(px(8.0))
                .border_1()
                .border_color(header_border)
                .cursor_pointer()
                .bg(header_bg)
                .hover(move |s| s.bg(header_hover_bg))
                .when(can_reorder, |this| {
                    this.on_drag(drag_payload, move |drag, _, _, cx| {
                        cx.stop_propagation();
                        let _ = drag_entity.update(cx, |this, cx| {
                            this.start_sidebar_runtime_drag(&drag.runtime_id, cx);
                        });
                        cx.new(|_| drag.clone())
                    })
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.ui_state
                        .sidebar
                        .toggle_runtime_collapsed(&toggle_rt_id);
                    this.queue_ui_state();
                    cx.notify();
                }))
                .context_menu(move |menu, window, cx| {
                    Self::build_aggregated_runtime_menu(
                        menu,
                        ctx_entity.clone(),
                        ctx_rt_id.clone(),
                        is_local,
                        is_online,
                        is_conflict,
                        can_move_top,
                        ctx_available_ids.clone(),
                        window,
                        cx,
                    )
                })
                .child(
                    Icon::new(if section.collapsed {
                        IconName::ChevronRight
                    } else {
                        IconName::ChevronDown
                    })
                    .size(px(12.0))
                    .text_color(cx.theme().muted_foreground.opacity(0.75)),
                )
                .child(
                    div()
                        .flex_none()
                        .size(px(6.5))
                        .rounded_full()
                        .bg(status_dot_color),
                )
                .child(Self::render_aggregated_runtime_os_icon(
                    section.os_kind,
                    is_local,
                    is_online,
                    cx,
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .font_semibold()
                        .text_color(if is_online {
                            cx.theme().sidebar_foreground
                        } else {
                            cx.theme().sidebar_foreground.opacity(0.58)
                        })
                        .child(display_name),
                )
                .child(
                    div()
                        .flex_none()
                        .group_hover(&hover_group, |style| style.invisible())
                        .child(trailing_meta),
                )
                .child(
                    h_flex()
                        .id(scoped_element_id("agg-rt-actions", &rt_id, "pill"))
                        .absolute()
                        .right_1()
                        .top(px(3.0))
                        .h(px(22.0))
                        .px_0p5()
                        .rounded(px(6.0))
                        .bg(header_hover_bg)
                        .items_center()
                        .gap(px(1.0))
                        .invisible()
                        .group_hover(&hover_group, |style| style.visible())
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(
                            Button::new(scoped_element_id("agg-rt-focus", &rt_id, "eye"))
                                .xsmall()
                                .with_variant(sidebar_ghost_variant(cx))
                                .compact()
                                .size(px(22.0))
                                .px_0()
                                .icon(IconName::Eye)
                                .tooltip(locale::text(
                                    "Focus this instance",
                                    "仅看此实例",
                                    "僅看此執行個體",
                                ))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.select_single_runtime_scope(focus_rt_id.clone(), cx);
                                    cx.stop_propagation();
                                })),
                        )
                        .child(
                            Button::new(scoped_element_id("agg-rt-more", &rt_id, "menu"))
                                .xsmall()
                                .with_variant(sidebar_ghost_variant(cx))
                                .compact()
                                .size(px(22.0))
                                .px_0()
                                .icon(IconName::Ellipsis)
                                .tooltip(locale::text("More", "更多", "更多"))
                                .dropdown_menu(move |menu, window, cx| {
                                    Self::build_aggregated_runtime_menu(
                                        menu,
                                        menu_entity.clone(),
                                        menu_rt_id.clone(),
                                        is_local,
                                        is_online,
                                        is_conflict,
                                        can_move_top,
                                        menu_available_ids.clone(),
                                        window,
                                        cx,
                                    )
                                })
                                .anchor(gpui::Anchor::TopRight),
                        )
                        .child(
                            Button::new(scoped_element_id("agg-rt-new", &rt_id, "plus"))
                                .xsmall()
                                .with_variant(sidebar_ghost_variant(cx))
                                .compact()
                                .size(px(22.0))
                                .px_0()
                                .icon(IconName::Plus)
                                .tooltip(locale::text(
                                    "New session on this instance",
                                    "在此实例新建会话",
                                    "在此執行個體新建會話",
                                ))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_new_session_on_runtime(
                                        new_sess_rt_id.clone(),
                                        window,
                                        cx,
                                    );
                                    cx.stop_propagation();
                                })),
                        ),
                );

            let mut section_el = v_flex()
                .id(scoped_element_id("agg-rt-sec", &rt_id, "section"))
                .relative()
                .w_full()
                .min_w_0()
                .gap(px(6.0))
                .when(is_dragging_self, |this| this.opacity(0.45))
                .when(can_reorder, |this| {
                    this.on_drag_move(cx.listener(
                        move |this, event: &DragMoveEvent<SidebarRuntimeSectionDrag>, _, cx| {
                            if !event.bounds.contains(&event.event.position) {
                                return;
                            }
                            cx.stop_propagation();
                            let drag = event.drag(cx);
                            let in_header = event.event.position.y < event.bounds.top() + px(30.0);
                            let prefer_after = if in_header {
                                event.event.position.y >= event.bounds.top() + px(15.0)
                            } else {
                                true
                            };
                            let next = resolve_runtime_drop_target(
                                &move_visible_ids,
                                &drag.runtime_id,
                                &move_rt_id,
                                prefer_after,
                                in_header,
                            );
                            this.update_sidebar_runtime_drop_target(next, cx);
                        },
                    ))
                    .on_drop(cx.listener(
                        move |this, drag: &SidebarRuntimeSectionDrag, _, cx| {
                            let fallback = resolve_runtime_drop_target(
                                &drop_visible_ids,
                                &drag.runtime_id,
                                &drop_rt_id,
                                true,
                                true,
                            );
                            this.finish_sidebar_runtime_drag(
                                &drag.runtime_id,
                                &drop_available_ids,
                                fallback,
                                cx,
                            );
                            cx.stop_propagation();
                        },
                    ))
                })
                .when_some(drop_after, |this, after| {
                    this.child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .h(px(2.0))
                            .rounded_full()
                            .bg(cx.theme().drag_border)
                            .map(|line| if after { line.bottom_0() } else { line.top_0() }),
                    )
                })
                .child(header);

            if !section.collapsed {
                let body = self.render_aggregated_instance_body(
                    &section,
                    is_focal,
                    groups,
                    selected_workspace_id.clone(),
                    reorder_enabled,
                    strings,
                    cx,
                );
                if !body.is_empty() {
                    section_el = section_el.child(
                        v_flex()
                            .w_full()
                            .min_w_0()
                            .gap(px(SIDEBAR_PROJECT_GROUP_GAP))
                            .pt_0p5()
                            .pb_1()
                            .children(body),
                    );
                }
            }

            grouped_sections = grouped_sections.child(section_el);
        }

        elements.push(grouped_sections.into_any_element());
        (None, elements)
    }
}
