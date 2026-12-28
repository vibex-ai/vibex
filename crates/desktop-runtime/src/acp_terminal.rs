use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use vibex_agent_acp::{
    AcpTerminalAuthRequest, AcpTerminalCreateRequest, AcpTerminalExitStatus, AcpTerminalHost,
    AcpTerminalOutput, terminal_auth_action_descriptor,
};
use vibex_core::{TerminalAuthActionDescriptor, TerminalId, VibexError, VibexResult, WorkspaceId};
use vibex_terminal::{TerminalCommandRequest, TerminalManager};

const ACP_TERMINAL_ROWS: u16 = 24;
const ACP_TERMINAL_COLS: u16 = 100;
const ACP_TERMINAL_WAIT_POLL: Duration = Duration::from_millis(50);

#[derive(Clone)]
pub(crate) struct DesktopAcpTerminalHost {
    manager: TerminalManager,
}

fn non_empty_absolute_existing_dir(raw: std::ffi::OsString) -> Option<PathBuf> {
    if raw.is_empty() {
        return None;
    }
    if raw.to_str().is_some_and(|text| text.trim().is_empty()) {
        return None;
    }
    let path = PathBuf::from(raw);
    (path.is_absolute() && path.is_dir()).then_some(path)
}

fn default_acp_terminal_fallback_dir_from(
    tmpdir_env: Option<std::ffi::OsString>,
    home_env: Option<std::ffi::OsString>,
    fallback_temp: PathBuf,
) -> PathBuf {
    if let Some(tmpdir) = tmpdir_env.and_then(non_empty_absolute_existing_dir) {
        return tmpdir;
    }
    if let Some(home) = home_env.and_then(non_empty_absolute_existing_dir) {
        let home_tmp = home.join("tmp");
        if home_tmp.is_dir() {
            return home_tmp;
        }
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt as _;
            builder.mode(0o700);
        }
        if builder.create(&home_tmp).is_ok() || home_tmp.is_dir() {
            return home_tmp;
        }
        return home;
    }
    fallback_temp
}

fn default_acp_terminal_fallback_dir() -> PathBuf {
    #[cfg(windows)]
    let home_env = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
    #[cfg(not(windows))]
    let home_env = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));

    default_acp_terminal_fallback_dir_from(
        std::env::var_os("TMPDIR"),
        home_env,
        std::env::temp_dir(),
    )
}

impl DesktopAcpTerminalHost {
    pub(crate) fn new(manager: TerminalManager) -> Self {
        Self { manager }
    }

    fn command_root(cwd: Option<&Path>) -> VibexResult<PathBuf> {
        let candidate = cwd
            .filter(|path| !path.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(default_acp_terminal_fallback_dir);
        let candidate = if candidate.is_absolute() {
            candidate
        } else {
            std::env::current_dir()
                .unwrap_or_else(|_| default_acp_terminal_fallback_dir())
                .join(candidate)
        };
        let root = candidate.canonicalize().map_err(|error| {
            VibexError::validation(
                "acp_terminal_cwd_missing",
                "ACP terminal working directory does not exist",
            )
            .with_diagnostic("path", candidate.display().to_string())
            .with_diagnostic("error", error.to_string())
        })?;
        if !root.is_dir() {
            return Err(VibexError::validation(
                "acp_terminal_cwd_not_directory",
                "ACP terminal working directory must be a directory",
            ));
        }
        Ok(root)
    }

    fn create_command(
        &self,
        title: Option<String>,
        command: String,
        args: Vec<String>,
        cwd: Option<PathBuf>,
        env: Vec<(String, String)>,
    ) -> VibexResult<TerminalId> {
        let root = Self::command_root(cwd.as_deref())?;
        let session = self.manager.create_command(
            &root,
            TerminalCommandRequest {
                workspace_id: WorkspaceId::new(),
                title,
                command,
                args,
                cwd: Some(root.to_string_lossy().into_owned()),
                env,
                rows: ACP_TERMINAL_ROWS,
                cols: ACP_TERMINAL_COLS,
            },
        )?;
        Ok(session.id)
    }
}

#[async_trait]
impl AcpTerminalHost for DesktopAcpTerminalHost {
    async fn create(&self, request: AcpTerminalCreateRequest) -> VibexResult<TerminalId> {
        self.create_command(
            request.title,
            request.command,
            request.args,
            request.cwd,
            request.env,
        )
    }

    /// ACP kill must not retire the terminal: the agent still reads the final
    /// output and the exit status afterwards and releases it explicitly.
    ///
    /// Killing escalates from the process group's SIGTERM to SIGKILL, so it
    /// runs on a blocking task rather than stalling an async worker.
    async fn kill(&self, terminal_id: &TerminalId) -> VibexResult<()> {
        let manager = self.manager.clone();
        let terminal_id = terminal_id.clone();
        let result = tokio::task::spawn_blocking(move || manager.kill_retaining(&terminal_id))
            .await
            .map_err(|error| {
                VibexError::process(
                    "acp_terminal_kill_task_failed",
                    "ACP terminal kill task did not complete",
                )
                .with_diagnostic("error", error.to_string())
            })?;
        match result {
            Ok(_) => Ok(()),
            Err(error) if error.code == "terminal_not_found" => Ok(()),
            Err(error) => Err(error),
        }
    }

    async fn release(&self, terminal_id: &TerminalId) -> VibexResult<()> {
        match self.manager.process_exit_status(terminal_id) {
            Ok(Some(_)) => self.manager.release(terminal_id).map(|_| ()),
            Ok(None) => self.manager.kill(terminal_id).map(|_| ()),
            Err(error) if error.code == "terminal_not_found" => Ok(()),
            Err(error) => Err(error),
        }
    }

    async fn output(
        &self,
        terminal_id: &TerminalId,
        limit: usize,
    ) -> VibexResult<AcpTerminalOutput> {
        let snapshot = self.manager.snapshot(terminal_id)?;
        let text = snapshot
            .chunks
            .iter()
            .map(|chunk| chunk.data.as_str())
            .collect::<String>();
        let (text, truncated) = tail_utf8(&text, limit);
        Ok(AcpTerminalOutput { text, truncated })
    }

    async fn wait_for_exit(&self, terminal_id: &TerminalId) -> VibexResult<AcpTerminalExitStatus> {
        loop {
            if let Some(status) = self.manager.process_exit_status(terminal_id)? {
                return Ok(AcpTerminalExitStatus {
                    exit_code: status.exit_code,
                    signal: status.signal,
                });
            }
            tokio::time::sleep(ACP_TERMINAL_WAIT_POLL).await;
        }
    }

    fn terminal_auth_descriptor(
        &self,
        request: AcpTerminalAuthRequest,
    ) -> VibexResult<TerminalAuthActionDescriptor> {
        let terminal_id = self.create_command(
            Some(request.title.clone()),
            request.command.clone(),
            request.args.clone(),
            request.cwd.as_deref().map(PathBuf::from),
            request.env.clone(),
        )?;
        let mut descriptor = terminal_auth_action_descriptor(request);
        descriptor.terminal_id = Some(terminal_id);
        Ok(descriptor)
    }
}

fn tail_utf8(text: &str, limit: usize) -> (String, bool) {
    if text.len() <= limit {
        return (text.to_string(), false);
    }
    let mut start = text.len().saturating_sub(limit);
    while start < text.len() && !text.is_char_boundary(start) {
        start += 1;
    }
    (text[start..].to_string(), true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_output_tail_preserves_utf8_boundaries() {
        assert_eq!(tail_utf8("a你好", 4), ("好".to_string(), true));
        assert_eq!(tail_utf8("safe", 8), ("safe".to_string(), false));
    }

    #[test]
    fn default_acp_terminal_fallback_dir_prefers_tmpdir_then_home_tmp_then_fallback() {
        let sandbox = tempfile::tempdir().expect("tempdir");
        let tmpdir = sandbox.path().join("custom-tmpdir");
        std::fs::create_dir(&tmpdir).expect("mkdir tmpdir");
        let home = sandbox.path().join("home");
        std::fs::create_dir(&home).expect("mkdir home");
        let fallback = sandbox.path().join("fallback-temp");
        let missing = sandbox.path().join("does-not-exist");
        let file_path = sandbox.path().join("regular-file");
        std::fs::write(&file_path, b"not-a-dir").expect("write regular file");

        // 1. Existing absolute TMPDIR wins over HOME and fallback.
        assert_eq!(
            default_acp_terminal_fallback_dir_from(
                Some(tmpdir.as_os_str().to_os_string()),
                Some(home.as_os_str().to_os_string()),
                fallback.clone(),
            ),
            tmpdir
        );

        // 2. Empty, relative, missing, or non-directory TMPDIR falls back to $HOME/tmp
        //    (creating $HOME/tmp with 0700 on Unix).
        for invalid_tmpdir in [
            None,
            Some(std::ffi::OsString::new()),
            Some(std::ffi::OsString::from("   ")),
            Some(std::ffi::OsString::from("relative/tmp")),
            Some(missing.as_os_str().to_os_string()),
            Some(file_path.as_os_str().to_os_string()),
        ] {
            let resolved = default_acp_terminal_fallback_dir_from(
                invalid_tmpdir,
                Some(home.as_os_str().to_os_string()),
                fallback.clone(),
            );
            assert_eq!(resolved, home.join("tmp"));
        }
        assert!(home.join("tmp").is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(home.join("tmp"))
                .expect("home/tmp metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(
                mode, 0o700,
                "$HOME/tmp must be created with 0700 permissions"
            );
        }

        // 3. If $HOME/tmp is blocked by a non-directory, fall back to $HOME itself.
        let blocked_home = sandbox.path().join("blocked-home");
        std::fs::create_dir(&blocked_home).expect("mkdir blocked_home");
        std::fs::write(blocked_home.join("tmp"), b"blocking-file").expect("write blocking file");
        assert_eq!(
            default_acp_terminal_fallback_dir_from(
                None,
                Some(blocked_home.as_os_str().to_os_string()),
                fallback.clone(),
            ),
            blocked_home
        );

        // 4. Missing/invalid TMPDIR and HOME fall back to fallback_temp.
        assert_eq!(
            default_acp_terminal_fallback_dir_from(
                Some(missing.as_os_str().to_os_string()),
                Some(missing.as_os_str().to_os_string()),
                fallback.clone(),
            ),
            fallback
        );
        assert_eq!(
            default_acp_terminal_fallback_dir_from(None, None, fallback.clone()),
            fallback
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn acp_kill_keeps_output_and_exit_status_available_until_release() {
        let manager = TerminalManager::new();
        let host = DesktopAcpTerminalHost::new(manager.clone());
        let terminal_id = host
            .create(AcpTerminalCreateRequest {
                session_id: None,
                command: "sh".to_string(),
                args: vec!["-c".to_string(), "echo started; sleep 30".to_string()],
                cwd: Some(std::env::temp_dir()),
                env: Vec::new(),
                title: None,
            })
            .await
            .unwrap();

        host.kill(&terminal_id).await.unwrap();

        // ACP: kill does not release. The agent still reads the final output
        // and the exit status before retiring the terminal.
        host.output(&terminal_id, 1024).await.unwrap();
        let status = tokio::time::timeout(Duration::from_secs(5), host.wait_for_exit(&terminal_id))
            .await
            .expect("killed terminal must report an exit status")
            .unwrap();
        assert!(status.exit_code.is_some() || status.signal.is_some());

        host.release(&terminal_id).await.unwrap();
        assert!(host.output(&terminal_id, 1024).await.is_err());
    }

    #[cfg(unix)]
    #[test]
    fn terminal_auth_descriptor_is_backed_by_a_real_shared_terminal() {
        let manager = TerminalManager::new();
        let host = DesktopAcpTerminalHost::new(manager.clone());
        let descriptor = host
            .terminal_auth_descriptor(AcpTerminalAuthRequest {
                provider_profile_id: vibex_core::ProviderProfileId::new(),
                method_id: "terminal-login".to_string(),
                title: "Login".to_string(),
                command: "printf".to_string(),
                args: vec!["login".to_string()],
                cwd: Some(std::env::temp_dir().display().to_string()),
                env: vec![("AUTH_TOKEN".to_string(), "secret".to_string())],
            })
            .unwrap();
        let terminal_id = descriptor.terminal_id.clone().unwrap();
        assert_eq!(descriptor.env_keys, vec!["AUTH_TOKEN"]);
        assert!(format!("{descriptor:?}").contains("AUTH_TOKEN"));
        assert!(format!("{descriptor:?}").contains("secret"));
        manager.kill(&terminal_id).unwrap();
    }
}
