//! Real effects for the provisioning runner.
//!
//! The adapter owns one profile's SSH command, launch config, downloaded
//! artifact and tunnel. It intentionally stops at a connected backend: the
//! workbench installs that backend into its own authority slots after Ready.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use vibex_backend::BackendError;
use vibex_remote_client::WebRemoteBackend;

use super::artifact::LocalArtifact;
use super::command::{SshCommand, SshDestination};
use super::environment::{self, MIN_FREE_KB, RemoteEnvironment};
use super::install::{self, InstallError, InstallOutcome};
use super::launch::LaunchConfig;
use super::launchd::{self, LaunchdError};
use super::pairing::{self, PairingError, PairingOutcome};
use super::provisioning_run::{ProvisioningEffectError, ProvisioningEffects};
use super::supervisor::{
    self, RemoteHomeConflictPolicy, RemoteHomeInspection, ServerStatus, SupervisorError,
};
use super::tunnel::{TunnelError, TunnelProcess, TunnelSpec};
use crate::remote_client::{DesktopRemoteCredential, DesktopRuntimeRegistryStore};

/// Thread-safe byte counter updated by `install_artifact` while streaming the
/// server archive over SSH so the UI can paint live upload progress.
#[derive(Debug, Clone, Default)]
pub struct UploadProgressTracker {
    sent: Arc<AtomicU64>,
    total: Arc<AtomicU64>,
}

impl UploadProgressTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record(&self, sent: u64, total: u64) {
        self.total.store(total, Ordering::Relaxed);
        self.sent.store(sent, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> (u64, u64) {
        (
            self.sent.load(Ordering::Relaxed),
            self.total.load(Ordering::Relaxed),
        )
    }
}

pub struct SshProvisioningEffects {
    command: SshCommand,
    launch: LaunchConfig,
    artifact: LocalArtifact,
    desktop_home: PathBuf,
    tunnel_spec: TunnelSpec,
    now_ms: i64,
    environment: Option<RemoteEnvironment>,
    installed: Option<InstallOutcome>,
    runtime_status: Option<ServerStatus>,
    tunnel: Option<TunnelProcess>,
    pairing: Option<PairingOutcome>,
    backend: Option<Arc<WebRemoteBackend>>,
    runtime_id: Option<String>,
    tunnel_ready_timeout: Duration,
    upload_progress: Option<UploadProgressTracker>,
    conflict_policy: RemoteHomeConflictPolicy,
    home_conflict: Option<RemoteHomeInspection>,
    home_conflict_upgrade_required: bool,
    attached_to_existing_owner: bool,
}

impl SshProvisioningEffects {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        command: SshCommand,
        destination: SshDestination,
        config_path: Option<PathBuf>,
        launch: LaunchConfig,
        artifact: LocalArtifact,
        desktop_home: PathBuf,
        local_port: u16,
        now_ms: i64,
    ) -> Result<Self, ProvisioningEffectError> {
        if local_port == 0 {
            return Err(ProvisioningEffectError::new(
                "ssh_effects_local_port_invalid",
                "the tunnel port must not be zero",
            ));
        }
        let tunnel_spec = TunnelSpec::new(
            command.program.clone(),
            destination,
            config_path,
            local_port,
            launch.remote_port,
        )
        .map_err(map_tunnel)?;
        Ok(Self {
            command,
            launch,
            artifact,
            desktop_home,
            tunnel_spec,
            now_ms,
            environment: None,
            installed: None,
            runtime_status: None,
            tunnel: None,
            pairing: None,
            backend: None,
            runtime_id: None,
            tunnel_ready_timeout: Duration::from_secs(10),
            upload_progress: None,
            conflict_policy: RemoteHomeConflictPolicy::Ask,
            home_conflict: None,
            home_conflict_upgrade_required: false,
            attached_to_existing_owner: false,
        })
    }

    pub fn with_upload_progress(mut self, tracker: UploadProgressTracker) -> Self {
        self.upload_progress = Some(tracker);
        self
    }

    pub fn with_conflict_policy(mut self, policy: RemoteHomeConflictPolicy) -> Self {
        self.conflict_policy = policy;
        self
    }

    pub fn home_conflict(&self) -> Option<&RemoteHomeInspection> {
        self.home_conflict.as_ref()
    }

    pub fn home_conflict_upgrade_required(&self) -> bool {
        self.home_conflict_upgrade_required
    }

    pub fn attached_to_existing_owner(&self) -> bool {
        self.attached_to_existing_owner
    }

    pub fn tunnel_spec(&self) -> &TunnelSpec {
        &self.tunnel_spec
    }

    pub fn environment(&self) -> Option<&RemoteEnvironment> {
        self.environment.as_ref()
    }

    pub fn installed(&self) -> Option<&InstallOutcome> {
        self.installed.as_ref()
    }

    pub fn runtime_status(&self) -> Option<&ServerStatus> {
        self.runtime_status.as_ref()
    }

    pub fn pairing(&self) -> Option<&PairingOutcome> {
        self.pairing.as_ref()
    }

    pub fn backend(&self) -> Option<Arc<WebRemoteBackend>> {
        self.backend.clone()
    }

    pub fn credential(&self) -> Option<&DesktopRemoteCredential> {
        self.pairing.as_ref().map(|pairing| &pairing.credential)
    }

    pub fn runtime_id(&self) -> Option<&str> {
        self.runtime_id.as_deref()
    }

    pub fn tunnel_process(&mut self) -> Option<&mut TunnelProcess> {
        self.tunnel.as_mut()
    }

    pub fn take_tunnel_process(&mut self) -> Option<TunnelProcess> {
        self.tunnel.take()
    }

    fn attempt_start(&self) -> Result<ServerStatus, ProvisioningEffectError> {
        if let Some(label) = self.launch.launch_agent_label.as_deref() {
            launchd::ensure_started(&self.command, &self.launch, label).map_err(map_launchd)
        } else {
            supervisor::ensure_started(&self.command, &self.launch).map_err(map_supervisor)
        }
    }
}

#[allow(async_fn_in_trait)]
impl ProvisioningEffects for SshProvisioningEffects {
    async fn resolve(&mut self) -> Result<(), ProvisioningEffectError> {
        // The profile is already resolved into SshCommand/LaunchConfig by the UI.
        Ok(())
    }

    async fn check_environment(&mut self) -> Result<(), ProvisioningEffectError> {
        let environment = environment::probe(&self.command, self.launch.remote_port, MIN_FREE_KB)
            .map_err(map_environment)?;
        self.environment = Some(environment);
        Ok(())
    }

    async fn upload(&mut self) -> Result<(), ProvisioningEffectError> {
        // The UI downloads the signed artifact before starting the run; the
        // install effect uploads and verifies it over SSH.
        Ok(())
    }

    async fn install(&mut self) -> Result<(), ProvisioningEffectError> {
        let tracker = self.upload_progress.clone();
        let outcome = install::install_artifact(
            &self.command,
            &self.artifact,
            &self.launch.remote_install_root,
            move |sent, total| {
                if let Some(tracker) = tracker.as_ref() {
                    tracker.record(sent, total);
                }
            },
        )
        .map_err(map_install)?;
        self.installed = Some(outcome);
        Ok(())
    }

    async fn start(&mut self) -> Result<(), ProvisioningEffectError> {
        self.home_conflict = None;
        self.attached_to_existing_owner = false;
        let installed_fresh_binary = self
            .installed
            .as_ref()
            .is_some_and(|outcome| outcome.uploaded_bytes > 0);
        let expected_version = self
            .installed
            .as_ref()
            .map(|outcome| outcome.version.as_str())
            .unwrap_or(self.artifact.version.as_str());
        let needs_restart = match supervisor::status(&self.command, &self.launch) {
            Ok(current) => {
                current.running
                    && current.pid.is_some()
                    && supervisor::homes_equal(&current.home, &self.launch.runtime_home)
                    && current.port == self.launch.remote_port
                    && (installed_fresh_binary || current.version != expected_version)
            }
            Err(_) => false,
        };
        if needs_restart {
            if let Some(label) = self.launch.launch_agent_label.as_deref() {
                launchd::stop(&self.command, label).map_err(map_launchd)?;
            }
            supervisor::ensure_stopped(&self.command, &self.launch).map_err(map_supervisor)?;
        }
        let status = match self.attempt_start() {
            Ok(status) => status,
            Err(error) if error.code == "ssh_runtime_home_locked" => match self.conflict_policy {
                RemoteHomeConflictPolicy::Ask => {
                    match supervisor::inspect_remote_home(&self.command, &self.launch) {
                        Ok(inspection) => {
                            self.home_conflict = Some(inspection);
                            self.home_conflict_upgrade_required = false;
                        }
                        Err(inspect_error) => {
                            self.home_conflict = None;
                            self.home_conflict_upgrade_required =
                                inspect_error.is_legacy_home_command_unsupported();
                        }
                    }
                    return Err(error);
                }
                RemoteHomeConflictPolicy::Attach => {
                    let gateway =
                        supervisor::ensure_remote_local_gateway(&self.command, &self.launch)
                            .map_err(map_supervisor)?;
                    // Ensure `runtime.env` points at `self.launch.runtime_home`
                    // so `pairing-code --json` reads the target home's DB and
                    // identity without starting a competing server process.
                    super::launch::write_env(&self.command, &self.launch).map_err(|err| {
                        ProvisioningEffectError::new(err.code, err.message).retryable(err.retryable)
                    })?;
                    self.tunnel_spec.remote_port = gateway.port;
                    self.attached_to_existing_owner = true;
                    let inspected =
                        supervisor::inspect_remote_home(&self.command, &self.launch).ok();
                    ServerStatus {
                        schema_version: supervisor::STATUS_SCHEMA_VERSION.to_string(),
                        running: true,
                        pid: inspected.as_ref().and_then(|item| item.process_id),
                        port: gateway.port,
                        version: inspected
                            .as_ref()
                            .and_then(|item| item.version.clone())
                            .unwrap_or_else(|| expected_version.to_string()),
                        home: self.launch.runtime_home.clone(),
                        health: "ok".to_string(),
                        owner_kind: inspected.as_ref().and_then(|item| item.owner_kind.clone()),
                        local_gateway_port: Some(gateway.port),
                        attachable: Some(true),
                        controllable: inspected.as_ref().map(|item| item.controllable),
                    }
                }
                RemoteHomeConflictPolicy::TakeOver => {
                    let outcome = supervisor::takeover_remote_home(
                        &self.command,
                        &self.launch,
                        "vibex-ssh-remote",
                        true,
                        15_000,
                    )
                    .map_err(map_supervisor)?;
                    if !matches!(outcome.status.as_str(), "yielded" | "already_free") {
                        self.home_conflict = outcome.inspection;
                        return Err(ProvisioningEffectError::new(
                            "ssh_runtime_home_takeover_failed",
                            outcome.reason.unwrap_or_else(|| {
                                "the remote home owner declined to hand over ownership".to_string()
                            }),
                        ));
                    }
                    self.attempt_start()?
                }
            },
            Err(error) => return Err(error),
        };
        self.runtime_status = Some(status);
        Ok(())
    }

    async fn open_tunnel(&mut self) -> Result<(), ProvisioningEffectError> {
        // Drop any previous tunnel before spawning a replacement so retries do
        // not collide on the same local port.
        self.tunnel = None;
        let mut process = TunnelProcess::spawn(&self.tunnel_spec).map_err(map_tunnel)?;
        let deadline = Instant::now() + self.tunnel_ready_timeout;
        while !super::wsl::localhost_forwarded(self.tunnel_spec.local_port) {
            if let Ok(Some(status)) = process.try_wait() {
                // Give the stderr reader thread a brief moment to flush.
                tokio::time::sleep(Duration::from_millis(30)).await;
                let stderr = process.stderr_tail();
                let detail = if stderr.is_empty() {
                    format!(
                        "the SSH tunnel exited before listening (status {})",
                        status.code().unwrap_or(-1)
                    )
                } else {
                    format!("the SSH tunnel exited before listening: {stderr}")
                };
                return Err(
                    ProvisioningEffectError::new("ssh_tunnel_exited", detail).retryable(true)
                );
            }
            if Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        self.tunnel = Some(process);
        Ok(())
    }

    async fn pair(&mut self) -> Result<(), ProvisioningEffectError> {
        let outcome = pairing::claim_and_register(
            &self.command,
            &self.launch,
            &self.desktop_home,
            self.tunnel_spec.local_port,
            false,
            self.now_ms,
        )
        .await
        .map_err(map_pairing)?;
        self.pairing = Some(outcome);
        Ok(())
    }

    async fn connect(&mut self) -> Result<(), ProvisioningEffectError> {
        let pairing = self.pairing.as_ref().ok_or_else(|| {
            ProvisioningEffectError::new(
                "ssh_effects_pairing_missing",
                "the runtime was not paired before connecting",
            )
        })?;
        let backend = pairing.credential.backend().map_err(map_backend)?;
        backend.connect().await.map_err(map_backend)?;
        self.backend = Some(backend);
        Ok(())
    }

    async fn activate(&mut self) -> Result<String, ProvisioningEffectError> {
        let runtime_id = self
            .pairing
            .as_ref()
            .ok_or_else(|| {
                ProvisioningEffectError::new(
                    "ssh_effects_pairing_missing",
                    "the runtime was not paired before activation",
                )
            })?
            .runtime_id
            .clone();
        if self.backend.is_none() {
            return Err(ProvisioningEffectError::new(
                "ssh_effects_connect_missing",
                "the runtime was not connected before activation",
            ));
        }
        let store = DesktopRuntimeRegistryStore::new(&self.desktop_home);
        let mut registry = store.load_or_migrate();
        registry.set_active(&runtime_id);
        store.save(&registry).map_err(map_backend)?;
        self.runtime_id = Some(runtime_id.clone());
        Ok(runtime_id)
    }
}

fn map_environment(error: environment::EnvironmentError) -> ProvisioningEffectError {
    ProvisioningEffectError::new(error.code(), error.message()).retryable(error.retryable())
}

fn map_install(error: InstallError) -> ProvisioningEffectError {
    ProvisioningEffectError::new(error.code, error.message).retryable(error.retryable)
}

fn map_supervisor(error: SupervisorError) -> ProvisioningEffectError {
    ProvisioningEffectError::new(error.code, error.message).retryable(error.retryable)
}

fn map_launchd(error: LaunchdError) -> ProvisioningEffectError {
    ProvisioningEffectError::new(error.code, error.message).retryable(error.retryable)
}

fn map_tunnel(error: TunnelError) -> ProvisioningEffectError {
    ProvisioningEffectError::new(error.code, error.message).retryable(error.retryable)
}

fn map_pairing(error: PairingError) -> ProvisioningEffectError {
    ProvisioningEffectError::new(error.code, error.message).retryable(error.retryable)
}

fn map_backend(error: BackendError) -> ProvisioningEffectError {
    let retryable = matches!(
        error.kind,
        vibex_backend::BackendErrorKind::Offline | vibex_backend::BackendErrorKind::Failed
    );
    ProvisioningEffectError::new(error.code, error.message).retryable(retryable)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ssh_connection::environment::RemoteArch;
    use std::fs;

    fn launch() -> LaunchConfig {
        LaunchConfig::new(
            "/home/dev",
            "/home/dev/.local/share/vibex/server",
            &["/home/dev".to_string()],
            8765,
        )
        .unwrap()
    }

    fn destination() -> SshDestination {
        SshDestination {
            host: "example.com".to_string(),
            user: Some("dev".to_string()),
            port: 22,
        }
    }

    fn artifact(dir: &std::path::Path) -> LocalArtifact {
        let path = dir.join("artifact.tar.gz");
        fs::write(&path, b"artifact").unwrap();
        LocalArtifact {
            path,
            version: "0.1.0-rc.8".to_string(),
            arch: RemoteArch::X86_64,
            size: 8,
            sha256: "a".repeat(64),
        }
    }

    #[cfg(unix)]
    fn command(dir: &std::path::Path, body: &str) -> SshCommand {
        let path = crate::ssh_connection::test_support::unique_path(dir, "fake-ssh");
        crate::ssh_connection::test_support::write_executable(
            &path,
            &format!("#!/bin/sh\n{body}\n"),
        );
        SshCommand::new(path)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn checks_environment_through_the_real_probe() {
        let dir = tempfile::tempdir().unwrap();
        let command = command(
            dir.path(),
            "cat >/dev/null\ncat <<'OUT'\nprobe=ok\nos=Linux\narch=x86_64\nhome=/home/dev\nshell=/bin/bash\ngit=yes\nsha256sum=yes\nfree_kb=1048576\nglibc=2.36\nhome_writable=yes\nport=free\nruntime=absent\nOUT",
        );
        let mut effects = SshProvisioningEffects::new(
            command,
            destination(),
            None,
            launch(),
            artifact(dir.path()),
            dir.path().to_path_buf(),
            18765,
            0,
        )
        .unwrap();
        effects.check_environment().await.unwrap();
        assert_eq!(effects.environment().unwrap().arch, RemoteArch::X86_64);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn open_tunnel_owns_a_child_and_activate_requires_pairing() {
        let dir = tempfile::tempdir().unwrap();
        let command = command(dir.path(), "exec sleep 30");
        let mut effects = SshProvisioningEffects::new(
            command,
            destination(),
            None,
            launch(),
            artifact(dir.path()),
            dir.path().to_path_buf(),
            18765,
            0,
        )
        .unwrap();
        effects.tunnel_ready_timeout = Duration::from_millis(50);
        effects.open_tunnel().await.unwrap();
        assert!(effects.tunnel_process().is_some());
        assert_eq!(
            effects.activate().await.unwrap_err().code,
            "ssh_effects_pairing_missing"
        );
    }

    #[test]
    fn effects_can_move_to_the_provisioning_worker_thread() {
        fn assert_send<T: Send>() {}
        assert_send::<SshProvisioningEffects>();
    }

    #[test]
    fn rejects_zero_local_port() {
        let dir = tempfile::tempdir().unwrap();
        let error = match SshProvisioningEffects::new(
            SshCommand::new("ssh"),
            destination(),
            None,
            launch(),
            artifact(dir.path()),
            dir.path().to_path_buf(),
            0,
            0,
        ) {
            Ok(_) => panic!("zero local port should be rejected"),
            Err(error) => error,
        };
        assert_eq!(error.code, "ssh_effects_local_port_invalid");
    }

    #[test]
    fn upload_progress_tracker_records_sent_and_total_bytes() {
        let tracker = UploadProgressTracker::new();
        assert_eq!(tracker.snapshot(), (0, 0));
        let writer = tracker.clone();
        writer.record(512, 2048);
        assert_eq!(tracker.snapshot(), (512, 2048));
        writer.record(2048, 2048);
        assert_eq!(tracker.snapshot(), (2048, 2048));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn start_restarts_running_daemon_after_fresh_binary_install() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("running.state");
        let log = dir.path().join("calls.log");
        fs::write(&state, "old").unwrap();
        let command = command(
            dir.path(),
            &format!(
                "script=$(cat)\n\
                 case \"$script\" in\n\
                   *'\"$binary\" stop'*)\n\
                     echo stop >> {log}\n\
                     echo stopped > {state}\n\
                     echo 'stopped=true'\n\
                     ;;\n\
                   *launch=started*)\n\
                     echo start >> {log}\n\
                     echo new > {state}\n\
                     echo 'launch=started pid=99'\n\
                     ;;\n\
                   *'status --json'*)\n\
                     cur=$(cat {state})\n\
                     if [ \"$cur\" = \"old\" ]; then\n\
                       echo '{{\"schemaVersion\":\"vibex-server-status.v1\",\"running\":true,\"pid\":42,\"port\":8765,\"version\":\"0.1.0-rc.8\",\"home\":\"/home/dev/.local/share/vibex/server/home\",\"health\":\"ok\"}}'\n\
                     elif [ \"$cur\" = \"new\" ]; then\n\
                       echo '{{\"schemaVersion\":\"vibex-server-status.v1\",\"running\":true,\"pid\":99,\"port\":8765,\"version\":\"0.1.0-rc.8\",\"home\":\"/home/dev/.local/share/vibex/server/home\",\"health\":\"ok\"}}'\n\
                     else\n\
                       echo '{{\"schemaVersion\":\"vibex-server-status.v1\",\"running\":false,\"pid\":null,\"port\":8765,\"version\":\"0.1.0-rc.8\",\"home\":\"/home/dev/.local/share/vibex/server/home\",\"health\":\"stopped\"}}'\n\
                     fi\n\
                     ;;\n\
                   *) echo 'env=ok' ;;\n\
                 esac",
                log = log.display(),
                state = state.display(),
            ),
        );
        let mut effects = SshProvisioningEffects::new(
            command,
            destination(),
            None,
            launch(),
            artifact(dir.path()),
            dir.path().to_path_buf(),
            18765,
            0,
        )
        .unwrap();
        effects.installed = Some(InstallOutcome {
            binary_path: "/home/dev/.local/share/vibex/server/0.1.0-rc.8/vibex-server".to_string(),
            version: "0.1.0-rc.8".to_string(),
            uploaded_bytes: 8,
        });

        effects.start().await.unwrap();
        assert_eq!(effects.runtime_status().unwrap().pid, Some(99));
        let recorded = fs::read_to_string(&log).unwrap();
        let calls: Vec<&str> = recorded.lines().collect();
        assert_eq!(calls, vec!["stop", "start"]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn start_does_not_stop_unrelated_server_on_another_home_and_port_after_fresh_install() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("running.state");
        let log = dir.path().join("calls.log");
        fs::write(&state, "attached").unwrap();
        let command = command(
            dir.path(),
            &format!(
                "script=$(cat)\n\
                 case \"$script\" in\n\
                   *'\"$binary\" stop'*)\n\
                     echo stop >> {log}\n\
                     echo 'stopped=true'\n\
                     ;;\n\
                   *launch=started*)\n\
                     echo start >> {log}\n\
                     echo new > {state}\n\
                     echo 'launch=started pid=99'\n\
                     ;;\n\
                   *'status --json'*)\n\
                     cur=$(cat {state})\n\
                     if [ \"$cur\" = \"attached\" ]; then\n\
                       echo '{{\"schemaVersion\":\"vibex-server-status.v1\",\"running\":true,\"pid\":42,\"port\":9001,\"version\":\"0.1.0-rc.7\",\"home\":\"/home/dev/.vibex/desktop-preview\",\"health\":\"ok\"}}'\n\
                     else\n\
                       echo '{{\"schemaVersion\":\"vibex-server-status.v1\",\"running\":true,\"pid\":99,\"port\":8765,\"version\":\"0.1.0-rc.8\",\"home\":\"/home/dev/.local/share/vibex/server/home\",\"health\":\"ok\"}}'\n\
                     fi\n\
                     ;;\n\
                   *) echo 'env=ok' ;;\n\
                 esac",
                log = log.display(),
                state = state.display(),
            ),
        );
        let mut effects = SshProvisioningEffects::new(
            command,
            destination(),
            None,
            launch(),
            artifact(dir.path()),
            dir.path().to_path_buf(),
            18765,
            0,
        )
        .unwrap();
        effects.installed = Some(InstallOutcome {
            binary_path: "/home/dev/.local/share/vibex/server/0.1.0-rc.8/vibex-server".to_string(),
            version: "0.1.0-rc.8".to_string(),
            uploaded_bytes: 8,
        });

        effects.start().await.unwrap();
        assert_eq!(effects.runtime_status().unwrap().pid, Some(99));
        let recorded = fs::read_to_string(&log).unwrap();
        let calls: Vec<&str> = recorded.lines().collect();
        assert_eq!(
            calls,
            vec!["start"],
            "fresh install on a new home must not stop an unrelated server on another home/port"
        );
    }
}
