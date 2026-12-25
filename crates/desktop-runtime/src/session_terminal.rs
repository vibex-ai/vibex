//! The PTY host for terminal-mode Agent sessions.
//!
//! A terminal session runs the Agent's own interactive CLI, so the runtime has
//! to start a process with an explicit argv — not a shell, and not a command
//! string. That is the one thing [`vibex_agent::SessionTerminalLauncher`] needs
//! and the one thing the ACP terminal host cannot provide, because its
//! terminals belong to a tool call rather than to a session the reader returns
//! to.
//!
//! The launcher is intentionally thin: argument validation, process start, and
//! kill escalation stay in `vibex-terminal`, which already owns process groups
//! and the PTY actor.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use vibex_agent::SessionTerminalLauncher;
use vibex_core::{
    AgentId, TerminalCli, TerminalId, TerminalSessionHandle, TerminalSessionLaunchSpec, VibexError,
    VibexResult,
};
use vibex_terminal::{TerminalCommandRequest, TerminalManager};

/// Starts terminal-mode Agents in the runtime's shared terminal manager.
#[derive(Clone)]
pub struct TerminalManagerSessionLauncher {
    manager: TerminalManager,
    /// The observation set the runtime also reads for its periodic sweep.
    ///
    /// Shared rather than created here because the sweep and the byte tap must
    /// agree on which terminals are watched; two sets would publish from one and
    /// sweep the other.
    observations:
        std::sync::Arc<std::sync::Mutex<crate::terminal_observation::TerminalObservations>>,
    /// Resolves an Agent's native CLI inside a Vibex-managed installation.
    ///
    /// `None` is the test and headless-host shape: the recorded command is run
    /// as written, exactly as an externally installed CLI would be.
    managed_clis: Option<Arc<crate::AgentInstallService>>,
}

impl TerminalManagerSessionLauncher {
    /// A launcher that can also start CLIs inside Vibex-managed installs.
    pub fn with_managed_clis(
        manager: TerminalManager,
        observations: std::sync::Arc<
            std::sync::Mutex<crate::terminal_observation::TerminalObservations>,
        >,
        managed_clis: Arc<crate::AgentInstallService>,
    ) -> Arc<Self> {
        Arc::new(Self {
            manager,
            observations,
            managed_clis: Some(managed_clis),
        })
    }

    /// The same launcher behind the trait the Agent manager installs.
    pub fn shared(
        manager: TerminalManager,
        observations: std::sync::Arc<
            std::sync::Mutex<crate::terminal_observation::TerminalObservations>,
        >,
        managed_clis: Arc<crate::AgentInstallService>,
    ) -> Arc<dyn SessionTerminalLauncher> {
        Self::with_managed_clis(manager, observations, managed_clis)
    }

    /// The argv and environment the PTY should actually receive.
    ///
    /// The recorded argv keeps the logical command name (`gemini`, `cline`, …)
    /// so a session created before an installation moved still describes the
    /// same command. Resolution happens here, at every launch, following the
    /// Agent's `AgentProgramPreference` (`PreferUser` tries the user-installed
    /// CLI first and falls back to the managed copy; `PreferManaged` tries the
    /// managed copy first and falls back to the user CLI).
    fn prepare(&self, spec: &TerminalSessionLaunchSpec) -> (Vec<String>, Vec<(String, String)>) {
        let mut normalized_argv = spec.argv.clone();
        vibex_core::native_cli_normalize_arguments(&spec.agent_id, &mut normalized_argv);
        let Some(managed_clis) = self.managed_clis.as_ref() else {
            return (normalized_argv, spec.env.clone());
        };
        let Some(cli) = TerminalCli::for_agent(&spec.agent_id) else {
            return (normalized_argv, spec.env.clone());
        };
        let Some(command) = normalized_argv.first() else {
            return (normalized_argv, spec.env.clone());
        };
        if command != cli.executable() {
            // A caller-supplied argv that does not start with the Agent's own
            // command is already explicit; do not reinterpret it.
            return (normalized_argv, spec.env.clone());
        }

        let preference = managed_clis.agent_program_preference(&spec.agent_id);
        let managed_root = managed_clis.managed_install_root(&spec.agent_id);
        let current_path = spec
            .env
            .iter()
            .find(|(key, _)| key == "PATH")
            .map(|(_, value)| value.as_str());

        type PreparedTerminalLaunch = (Vec<String>, Vec<(String, String)>);

        let resolve_user_launch = || -> Option<PreparedTerminalLaunch> {
            let resolved = resolve_terminal_user_executable(
                &spec.agent_id,
                command,
                user_home_dir().as_deref(),
                current_path,
                managed_root.as_deref(),
            )?;
            let mut path_entries = Vec::new();
            if let Some(parent) = resolved.parent() {
                path_entries.push(parent.to_string_lossy().into_owned());
            }
            let mut argv = Vec::with_capacity(normalized_argv.len());
            argv.push(resolved.to_string_lossy().into_owned());
            argv.extend(normalized_argv.iter().skip(1).cloned());
            let env = prepend_path_entries(spec.env.clone(), &path_entries);
            Some((argv, env))
        };

        let resolve_managed_launch = || -> Option<PreparedTerminalLaunch> {
            let launch = managed_clis.native_cli_launch(&spec.agent_id)?;
            let mut argv = Vec::with_capacity(launch.arguments.len() + normalized_argv.len());
            argv.push(launch.program);
            argv.extend(launch.arguments);
            argv.extend(normalized_argv.iter().skip(1).cloned());
            let env = prepend_path_entries(spec.env.clone(), &launch.path_entries);
            Some((argv, env))
        };

        match preference {
            vibex_core::AgentProgramPreference::PreferUser => {
                if let Some(user_launch) = resolve_user_launch() {
                    return user_launch;
                }
                if let Some(managed_launch) = resolve_managed_launch() {
                    return managed_launch;
                }
            }
            vibex_core::AgentProgramPreference::PreferManaged => {
                if let Some(managed_launch) = resolve_managed_launch() {
                    return managed_launch;
                }
                if let Some(user_launch) = resolve_user_launch() {
                    return user_launch;
                }
            }
            vibex_core::AgentProgramPreference::CustomCommand => {
                if let Some(user_launch) = resolve_user_launch() {
                    return user_launch;
                }
            }
        }
        (normalized_argv, spec.env.clone())
    }

    fn request_for(&self, spec: &TerminalSessionLaunchSpec) -> VibexResult<TerminalCommandRequest> {
        let (argv, env) = self.prepare(spec);
        request_from_argv(spec, &argv, env)
    }
}

/// Builds the PTY request from the argv that will actually run.
fn request_from_argv(
    spec: &TerminalSessionLaunchSpec,
    argv: &[String],
    env: Vec<(String, String)>,
) -> VibexResult<TerminalCommandRequest> {
    let (command, args) = argv.split_first().ok_or_else(|| {
        VibexError::validation(
            "terminal_session_argv_empty",
            "a terminal session needs a command to run",
        )
    })?;
    if command.trim().is_empty() {
        return Err(VibexError::validation(
            "terminal_session_argv_empty",
            "a terminal session needs a command to run",
        ));
    }
    Ok(TerminalCommandRequest {
        workspace_id: spec.workspace_id.clone(),
        title: Some(spec.title.clone()),
        command: command.clone(),
        args: args.to_vec(),
        cwd: Some(spec.workspace_root.clone()),
        env,
        rows: spec.rows.clamp(1, u16::MAX),
        cols: spec.cols.clamp(1, u16::MAX),
    })
}

fn prepend_path_entries(
    mut env: Vec<(String, String)>,
    path_entries: &[String],
) -> Vec<(String, String)> {
    if path_entries.is_empty() {
        return env;
    }
    let separator = if cfg!(windows) { ';' } else { ':' };
    let inherited = env
        .iter()
        .find(|(key, _)| key == "PATH")
        .map(|(_, value)| value.clone())
        .or_else(|| std::env::var("PATH").ok())
        .unwrap_or_default();
    let mut path = path_entries.join(&separator.to_string());
    if !inherited.is_empty() {
        path.push(separator);
        path.push_str(&inherited);
    }
    env.retain(|(key, _)| key != "PATH");
    env.push(("PATH".to_string(), path));
    env
}

fn user_home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

fn executable_names(command: &str) -> Vec<String> {
    #[cfg(windows)]
    {
        let lower = command.to_ascii_lowercase();
        if lower.ends_with(".exe") || lower.ends_with(".cmd") || lower.ends_with(".bat") {
            vec![command.to_string()]
        } else {
            vec![
                format!("{command}.exe"),
                format!("{command}.cmd"),
                format!("{command}.bat"),
                command.to_string(),
            ]
        }
    }
    #[cfg(not(windows))]
    {
        vec![command.to_string()]
    }
}

fn executable_in_path(command: &str, path_override: Option<&str>) -> bool {
    let raw_path = path_override
        .map(std::ffi::OsString::from)
        .or_else(|| std::env::var_os("PATH"));
    let Some(raw_path) = raw_path else {
        return false;
    };
    let names = executable_names(command);
    for dir in std::env::split_paths(&raw_path) {
        for name in &names {
            if dir.join(name).is_file() {
                return true;
            }
        }
    }
    false
}

fn resolve_terminal_user_executable(
    agent_id: &AgentId,
    command: &str,
    home: Option<&Path>,
    path_override: Option<&str>,
    managed_root: Option<&Path>,
) -> Option<PathBuf> {
    if command.is_empty() || command.contains('/') || command.contains('\\') {
        return None;
    }
    let is_acceptable = |candidate: &Path| -> bool {
        if !candidate.is_file() || vibex_config_switch::is_macos_gui_app_binary(candidate) {
            return false;
        }
        if let Some(root) = managed_root
            && candidate.starts_with(root)
        {
            return false;
        }
        vibex_config_switch::classify_cli_install_method(candidate, managed_root)
            != vibex_core::CliInstallMethod::VibexManaged
    };

    if let Some(explicit_path) = path_override {
        let names = executable_names(command);
        for dir in std::env::split_paths(explicit_path) {
            for name in &names {
                let candidate = dir.join(name);
                if is_acceptable(&candidate) {
                    return Some(candidate);
                }
            }
        }
        return None;
    }

    if let Some(resolved) =
        vibex_config_switch::resolve_user_native_cli_path(agent_id, managed_root)
    {
        let path = PathBuf::from(resolved);
        if is_acceptable(&path) {
            return Some(path);
        }
    }

    resolve_user_bin_executable(agent_id, command, home, None).filter(|path| is_acceptable(path))
}

/// Resolves a bare CLI name from common user installation directories when a
/// non-login server environment (such as an SSH-hosted `vibex-server`) does not
/// include user bin directories on `PATH`.
fn resolve_user_bin_executable(
    agent_id: &AgentId,
    command: &str,
    home: Option<&Path>,
    path_override: Option<&str>,
) -> Option<PathBuf> {
    if command.is_empty() || command.contains('/') || command.contains('\\') {
        return None;
    }
    if executable_in_path(command, path_override) {
        return None;
    }
    let mut dirs = Vec::new();
    if let Some(home) = home {
        if agent_id.as_str() == "antigravity" {
            dirs.push(home.join(".gemini/antigravity-cli/bin"));
            dirs.push(home.join(".gemini/antigravity/bin"));
        }
        dirs.push(home.join(".local/bin"));
        dirs.push(home.join(".npm-global/bin"));
        dirs.push(home.join(".bun/bin"));
        dirs.push(home.join(".volta/bin"));
        dirs.push(home.join(".cargo/bin"));
    }
    #[cfg(unix)]
    {
        dirs.push(PathBuf::from("/usr/local/bin"));
        dirs.push(PathBuf::from("/opt/homebrew/bin"));
    }
    let names = executable_names(command);
    for dir in dirs {
        for name in &names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Registers a session's terminal for observation.
///
/// The tap runs on the PTY reader thread and only reads the bytes into the
/// emulator, queueing whatever reading changed; the runtime's sweep is what
/// persists and broadcasts. Kept as one function so the launcher and the
/// runtime's own `watch_session_terminal` cannot drift.
pub fn watch_session_terminal(
    manager: &TerminalManager,
    observations: &std::sync::Arc<
        std::sync::Mutex<crate::terminal_observation::TerminalObservations>,
    >,
    terminal_id: &TerminalId,
    session_id: &str,
    agent_id: &vibex_core::AgentId,
    rows: u16,
    cols: u16,
) {
    {
        let mut observations = observations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        observations.watch(
            terminal_id.clone(),
            session_id,
            agent_id.clone(),
            rows,
            cols,
        );
    }
    let observations = std::sync::Arc::clone(observations);
    let watched = terminal_id.clone();
    manager.set_output_tap(
        terminal_id,
        std::sync::Arc::new(move |_, bytes: &[u8]| {
            observations
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .observe(&watched, bytes, vibex_core::unix_timestamp_ms());
        }),
    );
}

impl SessionTerminalLauncher for TerminalManagerSessionLauncher {
    fn launch(&self, spec: &TerminalSessionLaunchSpec) -> VibexResult<TerminalSessionHandle> {
        let root = PathBuf::from(&spec.workspace_root);
        let session = self
            .manager
            .create_command_persistent(&root, self.request_for(spec)?)?;
        Ok(TerminalSessionHandle {
            terminal_id: session.id,
        })
    }

    fn kill(&self, terminal_id: &TerminalId) -> VibexResult<()> {
        match self.manager.kill_retaining(terminal_id) {
            Ok(_) => Ok(()),
            Err(error) if error.code == "terminal_not_found" => Ok(()),
            Err(error) => Err(error),
        }
    }

    fn watch_session(
        &self,
        terminal_id: &TerminalId,
        session_id: &str,
        agent_id: &vibex_core::AgentId,
        rows: u16,
        cols: u16,
    ) {
        watch_session_terminal(
            &self.manager,
            &self.observations,
            terminal_id,
            session_id,
            agent_id,
            rows,
            cols,
        );
    }

    fn unwatch_session(&self, terminal_id: &TerminalId) {
        self.manager.clear_output_tap(terminal_id);
        self.observations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .unwatch(terminal_id);
    }

    fn is_running(&self, terminal_id: &TerminalId) -> bool {
        self.manager
            .snapshot(terminal_id)
            .map(|snapshot| snapshot.session.status == vibex_core::TerminalStatus::Running)
            .unwrap_or(false)
    }

    /// Rebuilds the PTY from the recorded argv.
    ///
    /// A terminal-mode Agent was started with arguments — a resume id, a model
    /// override — and rebuilding it from the shell name alone would silently
    /// start a different session.
    fn restore(
        &self,
        spec: &TerminalSessionLaunchSpec,
        previous: &TerminalId,
    ) -> VibexResult<Option<TerminalSessionHandle>> {
        if let Ok(previous_session) = self.manager.snapshot(previous) {
            let root = PathBuf::from(&previous_session.session.cwd);
            let (argv, env) = self.prepare(spec);
            let mut session = previous_session.session;
            session.workspace_id = spec.workspace_id.clone();
            let restored = self.manager.restore_command(&root, session, &argv, env)?;
            return Ok(Some(TerminalSessionHandle {
                terminal_id: restored.id,
            }));
        }
        let root = PathBuf::from(&spec.workspace_root);
        let session = self
            .manager
            .create_command_persistent(&root, self.request_for(spec)?)?;
        Ok(Some(TerminalSessionHandle {
            terminal_id: session.id,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_launch_spec_needs_an_executable() {
        let launcher = TerminalManagerSessionLauncher {
            manager: TerminalManager::new(),
            observations: std::sync::Arc::new(std::sync::Mutex::new(
                crate::terminal_observation::TerminalObservations::new(),
            )),
            managed_clis: None,
        };
        let spec = TerminalSessionLaunchSpec {
            agent_id: vibex_core::AgentId::parse("claude").unwrap(),
            workspace_id: vibex_core::WorkspaceId::new(),
            workspace_root: std::env::temp_dir().to_string_lossy().into_owned(),
            argv: Vec::new(),
            env: Vec::new(),
            title: "terminal".to_string(),
            rows: 24,
            cols: 100,
        };
        let error = launcher.launch(&spec).unwrap_err();
        assert_eq!(error.code, "terminal_session_argv_empty");
    }

    /// A managed installation replaces the logical command with the tree's
    /// native CLI, and its `node_modules/.bin` reaches the child's `PATH`.
    #[cfg(unix)]
    #[test]
    fn a_managed_install_is_resolved_before_the_pty_starts() {
        let temp = tempfile::tempdir().unwrap();
        let db_path = temp.path().join("vibex.db");
        let root = temp.path().join("managed-agents");
        let service = crate::AgentInstallService::new(
            &db_path,
            &root,
            vibex_config_switch::ProviderConfigService::new(&db_path),
        )
        .unwrap();
        let node = root
            .join("runtimes")
            .join("node")
            .join("external")
            .join("bin")
            .join("node");
        std::fs::create_dir_all(node.parent().unwrap()).unwrap();
        std::fs::write(&node, b"fixture").unwrap();
        let install_root = root.join("agents").join("gemini").join("1.0.0-fixture");
        let script = install_root.join("node_modules").join("gemini.js");
        std::fs::create_dir_all(script.parent().unwrap()).unwrap();
        std::fs::write(&script, b"// gemini").unwrap();
        let launch_dir = install_root.join("node_modules").join(".bin");
        std::fs::create_dir_all(&launch_dir).unwrap();
        std::fs::write(
            install_root.join("vibex-install.json"),
            serde_json::json!({
                "registryAgentId": "gemini",
                "version": "1.0.0",
                "fingerprint": "fixture",
                "distributionKind": "npm",
                "launch": {
                    "type": "node",
                    "node": node.to_string_lossy(),
                    "script": "node_modules/gemini.js",
                    "args": ["--acp"],
                },
            })
            .to_string(),
        )
        .unwrap();
        {
            let mut conn = vibex_db::open_database(&db_path).unwrap();
            vibex_db::apply_migrations(&mut conn).unwrap();
            vibex_db::AgentManagedInstallationRepository::upsert(
                &conn,
                &vibex_db::AgentManagedInstallationRecord {
                    agent_id: vibex_core::AgentId::parse("gemini").unwrap(),
                    registry_agent_id: "gemini".to_string(),
                    state: vibex_core::AgentManagedInstallState {
                        managed: true,
                        status: vibex_core::AgentManagedInstallStatus::Installed,
                        distribution_kind: Some(vibex_core::AgentManagedDistributionKind::Npm),
                        installed_version: Some("1.0.0".to_string()),
                        available_version: Some("1.0.0".to_string()),
                        last_error_code: None,
                        last_error_message: None,
                        updated_at_ms: Some(vibex_core::unix_timestamp_ms()),
                        progress: None,
                    },
                    command: Some(vibex_core::AgentCommandConfig {
                        command: node.to_string_lossy().into_owned(),
                        args: vec![script.to_string_lossy().into_owned(), "--acp".to_string()],
                    }),
                    install_root: Some(install_root.to_string_lossy().into_owned()),
                    updated_at_ms: vibex_core::unix_timestamp_ms(),
                },
            )
            .unwrap();
        }
        let launcher = TerminalManagerSessionLauncher::with_managed_clis(
            TerminalManager::new(),
            std::sync::Arc::new(std::sync::Mutex::new(
                crate::terminal_observation::TerminalObservations::new(),
            )),
            std::sync::Arc::new(service),
        );
        let spec = TerminalSessionLaunchSpec {
            agent_id: vibex_core::AgentId::parse("gemini").unwrap(),
            workspace_id: vibex_core::WorkspaceId::new(),
            workspace_root: temp.path().to_string_lossy().into_owned(),
            argv: vec!["gemini".to_string(), "--model".to_string(), "m".to_string()],
            env: vec![("PATH".to_string(), "/nonexistent".to_string())],
            title: "gemini".to_string(),
            rows: 24,
            cols: 100,
        };
        let (argv, env) = launcher.prepare(&spec);
        assert_eq!(Path::new(&argv[0]), node.as_path());
        assert_eq!(Path::new(&argv[1]), script.as_path());
        assert_eq!(&argv[2..], ["--model", "m"]);
        let path = env
            .iter()
            .find(|(key, _)| key == "PATH")
            .map(|(_, value)| value.clone())
            .expect("a managed launch prepends its bin directories");
        assert!(path.contains("node_modules/.bin"));
        assert!(path.contains("runtimes/node"));
    }

    #[test]
    fn terminal_launch_respects_prefer_user_and_prefer_managed() {
        let temp = tempfile::tempdir().unwrap();
        let db_path = temp.path().join("vibex.db");
        let root = temp.path().join("managed");
        let user_bin_dir = temp.path().join("user-bin");
        std::fs::create_dir_all(&user_bin_dir).unwrap();
        let user_cli_name = if cfg!(windows) {
            "gemini.cmd"
        } else {
            "gemini"
        };
        let user_cli = user_bin_dir.join(user_cli_name);
        std::fs::write(&user_cli, b"#!/bin/sh\n").unwrap();

        let provider_config = vibex_config_switch::ProviderConfigService::new(&db_path);
        let service = std::sync::Arc::new(
            crate::agent_install::AgentInstallService::new(
                &db_path,
                &root,
                provider_config.clone(),
            )
            .unwrap(),
        );
        let node = root
            .join("runtimes")
            .join("node")
            .join("v22.0.0")
            .join("bin")
            .join("node");
        std::fs::create_dir_all(node.parent().unwrap()).unwrap();
        std::fs::write(&node, b"fixture").unwrap();
        let install_root = root.join("agents").join("gemini").join("1.0.0-fixture");
        let script = install_root.join("node_modules").join("gemini.js");
        std::fs::create_dir_all(script.parent().unwrap()).unwrap();
        std::fs::write(&script, b"// gemini").unwrap();
        std::fs::create_dir_all(install_root.join("node_modules").join(".bin")).unwrap();
        std::fs::write(
            install_root.join("vibex-install.json"),
            serde_json::json!({
                "registryAgentId": "gemini",
                "version": "1.0.0",
                "fingerprint": "fixture",
                "distributionKind": "npm",
                "launch": {
                    "type": "node",
                    "node": node.to_string_lossy(),
                    "script": "node_modules/gemini.js",
                    "args": ["--acp"],
                },
            })
            .to_string(),
        )
        .unwrap();
        {
            let mut conn = vibex_db::open_database(&db_path).unwrap();
            vibex_db::apply_migrations(&mut conn).unwrap();
            vibex_db::AgentManagedInstallationRepository::upsert(
                &conn,
                &vibex_db::AgentManagedInstallationRecord {
                    agent_id: vibex_core::AgentId::parse("gemini").unwrap(),
                    registry_agent_id: "gemini".to_string(),
                    state: vibex_core::AgentManagedInstallState {
                        managed: true,
                        status: vibex_core::AgentManagedInstallStatus::Installed,
                        distribution_kind: Some(vibex_core::AgentManagedDistributionKind::Npm),
                        installed_version: Some("1.0.0".to_string()),
                        available_version: Some("1.0.0".to_string()),
                        last_error_code: None,
                        last_error_message: None,
                        updated_at_ms: Some(vibex_core::unix_timestamp_ms()),
                        progress: None,
                    },
                    command: Some(vibex_core::AgentCommandConfig {
                        command: node.to_string_lossy().into_owned(),
                        args: vec![script.to_string_lossy().into_owned(), "--acp".to_string()],
                    }),
                    install_root: Some(install_root.to_string_lossy().into_owned()),
                    updated_at_ms: vibex_core::unix_timestamp_ms(),
                },
            )
            .unwrap();
        }
        let launcher = TerminalManagerSessionLauncher::with_managed_clis(
            TerminalManager::new(),
            std::sync::Arc::new(std::sync::Mutex::new(
                crate::terminal_observation::TerminalObservations::new(),
            )),
            service,
        );
        let spec = TerminalSessionLaunchSpec {
            agent_id: vibex_core::AgentId::parse("gemini").unwrap(),
            workspace_id: vibex_core::WorkspaceId::new(),
            workspace_root: temp.path().to_string_lossy().into_owned(),
            argv: vec!["gemini".to_string(), "--model".to_string(), "m".to_string()],
            env: vec![(
                "PATH".to_string(),
                user_bin_dir.to_string_lossy().into_owned(),
            )],
            title: "gemini".to_string(),
            rows: 24,
            cols: 100,
        };

        // Default preference is PreferUser -> selects user CLI over managed copy.
        let (prefer_user_argv, _) = launcher.prepare(&spec);
        assert_eq!(Path::new(&prefer_user_argv[0]), user_cli.as_path());
        assert_eq!(&prefer_user_argv[1..], ["--model", "m"]);

        // Switching preference to PreferManaged -> selects managed Node runtime.
        provider_config
            .update_agent_config(vibex_core::AgentUpdateConfigRequest {
                agent_id: vibex_core::AgentId::parse("gemini").unwrap(),
                added: Some(true),
                enabled: Some(true),
                label_override: None,
                description_override: None,
                order_index: None,
                command: None,
                env: None,
                params: None,
                program_preference: Some(vibex_core::AgentProgramPreference::PreferManaged),
            })
            .unwrap();
        let (prefer_managed_argv, _) = launcher.prepare(&spec);
        assert_eq!(Path::new(&prefer_managed_argv[0]), node.as_path());
        assert_eq!(Path::new(&prefer_managed_argv[1]), script.as_path());
        assert_eq!(&prefer_managed_argv[2..], ["--model", "m"]);
    }

    #[test]
    fn an_explicit_argv_is_passed_through_without_a_shell() {
        let spec = TerminalSessionLaunchSpec {
            agent_id: vibex_core::AgentId::parse("claude").unwrap(),
            workspace_id: vibex_core::WorkspaceId::new(),
            workspace_root: "/tmp".to_string(),
            argv: vec![
                "claude".to_string(),
                "--resume".to_string(),
                "abc".to_string(),
            ],
            env: Vec::new(),
            title: "terminal".to_string(),
            rows: 24,
            cols: 100,
        };
        let request = request_from_argv(&spec, &spec.argv, spec.env.clone()).unwrap();
        assert_eq!(request.command, "claude");
        assert_eq!(
            request.args,
            vec!["--resume".to_string(), "abc".to_string()]
        );
    }

    #[test]
    fn antigravity_launch_normalizes_conflicting_model_and_effort_flags() {
        let launcher = TerminalManagerSessionLauncher {
            manager: TerminalManager::new(),
            observations: std::sync::Arc::new(std::sync::Mutex::new(
                crate::terminal_observation::TerminalObservations::new(),
            )),
            managed_clis: None,
        };
        let spec = TerminalSessionLaunchSpec {
            agent_id: vibex_core::AgentId::parse("antigravity").unwrap(),
            workspace_id: vibex_core::WorkspaceId::new(),
            workspace_root: std::env::temp_dir().to_string_lossy().into_owned(),
            argv: vec![
                "agy".to_string(),
                "--model".to_string(),
                "gemini-4-neon-high".to_string(),
                "--effort".to_string(),
                "low".to_string(),
                "-i".to_string(),
                "hello".to_string(),
            ],
            env: Vec::new(),
            title: "antigravity".to_string(),
            rows: 24,
            cols: 100,
        };
        let (argv, _) = launcher.prepare(&spec);
        assert_eq!(
            argv,
            vec![
                "agy".to_string(),
                "--model".to_string(),
                "gemini-4-neon".to_string(),
                "--effort".to_string(),
                "low".to_string(),
                "-i".to_string(),
                "hello".to_string(),
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn user_bin_fallback_resolves_antigravity_cli_outside_path() {
        let temp = tempfile::tempdir().unwrap();
        let agy_bin = temp.path().join(".gemini/antigravity-cli/bin/agy");
        std::fs::create_dir_all(agy_bin.parent().unwrap()).unwrap();
        std::fs::write(&agy_bin, b"#!/bin/sh\n").unwrap();
        let agent = AgentId::parse("antigravity").unwrap();
        let resolved =
            resolve_user_bin_executable(&agent, "agy", Some(temp.path()), Some("/nonexistent"));
        assert_eq!(resolved, Some(agy_bin));
    }

    #[test]
    fn session_terminal_recovers_from_poisoned_observations_mutex() {
        let observations = std::sync::Arc::new(std::sync::Mutex::new(
            crate::terminal_observation::TerminalObservations::new(),
        ));
        let _ = std::thread::spawn({
            let observations = std::sync::Arc::clone(&observations);
            move || {
                let _guard = observations.lock().unwrap();
                panic!("intentional observations poison");
            }
        })
        .join();
        assert!(observations.is_poisoned());

        let manager = TerminalManager::new();
        let launcher = TerminalManagerSessionLauncher {
            manager: manager.clone(),
            observations: std::sync::Arc::clone(&observations),
            managed_clis: None,
        };
        let terminal_id = TerminalId::new();
        let agent_id = AgentId::parse("codex").unwrap();

        launcher.watch_session(&terminal_id, "session_poison_1", &agent_id, 24, 80);
        assert!(
            observations
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .watched_terminals()
                .iter()
                .any(|(id, _)| id == &terminal_id),
            "watch_session must recover from poisoned observations mutex"
        );

        launcher.unwatch_session(&terminal_id);
        assert!(
            !observations
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .watched_terminals()
                .iter()
                .any(|(id, _)| id == &terminal_id),
            "unwatch_session must recover from poisoned observations mutex"
        );
    }
}
