//! Remove an installed SSH runtime.
//!
//! This is separate from removing a connection: it stops the remote process,
//! unloads a macOS LaunchAgent, and removes version directories. Runtime data
//! (`<install-root>/home`) is preserved unless the caller explicitly asks to
//! delete it; workspace files outside the install root are never touched.

use std::fmt;

use super::command::SshCommand;
use super::launch::LaunchConfig;
use super::launchd;
use super::supervisor;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UninstallOutcome {
    pub install_root: String,
    pub runtime_home: String,
    pub home_preserved: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UninstallError {
    pub code: &'static str,
    pub message: String,
}

impl UninstallError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for UninstallError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for UninstallError {}

/// Stops the runtime, unloads its LaunchAgent if present, and removes the
/// install root while optionally preserving `install-root/home`.
pub fn uninstall_runtime(
    command: &SshCommand,
    config: &LaunchConfig,
    remove_home: bool,
) -> Result<UninstallOutcome, UninstallError> {
    validate_root(&config.remote_install_root, &config.remote_home)?;
    if let Some(label) = config.launch_agent_label.as_deref() {
        let _ = launchd::remove(command, config, label);
    }
    let managed_home = format!("{}/home", config.remote_install_root.trim_end_matches('/'));
    let removes_locked_home =
        remove_home && supervisor::homes_equal(&config.runtime_home, &managed_home);
    let locked_by_external_owner = supervisor::status(command, config)
        .ok()
        .is_some_and(|status| status.is_home_locked());
    if locked_by_external_owner {
        if removes_locked_home {
            return Err(UninstallError::new(
                "ssh_uninstall_runtime_running",
                "the remote runtime data directory is currently in use by another Vibex process; stop it before deleting runtime data",
            ));
        }
    } else if let Err(stop_error) = supervisor::ensure_stopped(command, config) {
        if stop_error.code == "ssh_runtime_stop_timeout" {
            return Err(UninstallError::new(
                "ssh_uninstall_runtime_running",
                format!("{}: {}", stop_error.code, stop_error.message),
            ));
        }
        if let Ok(status) = supervisor::status(command, config)
            && status.running
            && (!status.is_home_locked() || removes_locked_home)
        {
            return Err(UninstallError::new(
                "ssh_uninstall_runtime_running",
                format!(
                    "the remote runtime is still running ({}: {})",
                    stop_error.code, stop_error.message
                ),
            ));
        }
    }

    let mut remove = command.clone();
    remove
        .remote_script(UNINSTALL_SCRIPT)
        .map_err(|error| UninstallError::new("ssh_uninstall_script_invalid", error.to_string()))?;
    remove.args.extend([
        config.remote_install_root.clone().into(),
        if remove_home { "no" } else { "yes" }.into(),
        config.env_file.clone().into(),
        config.pid_file.clone().into(),
        config.log_file.clone().into(),
    ]);
    let output = remove
        .run_with_timeout(std::time::Duration::from_secs(60))
        .map_err(|error| {
            let detail = if error.stderr_tail.trim().is_empty() {
                format!("{}: {}", error.code(), error.message)
            } else {
                format!(
                    "{}: {} ({})",
                    error.code(),
                    error.message,
                    error.stderr_tail.trim()
                )
            };
            UninstallError::new("ssh_uninstall_failed", detail)
        })?;
    let stdout = output.stdout_lossy();
    if !stdout.contains("uninstall=ok") {
        let stderr = output.stderr_lossy();
        let detail = if stderr.trim().is_empty() {
            "the remote uninstall did not confirm".to_string()
        } else {
            format!("the remote uninstall did not confirm: {}", stderr.trim())
        };
        return Err(UninstallError::new("ssh_uninstall_unconfirmed", detail));
    }
    Ok(UninstallOutcome {
        install_root: config.remote_install_root.clone(),
        runtime_home: config.runtime_home.clone(),
        home_preserved: stdout.contains("home_preserved=yes")
            || !supervisor::homes_equal(&config.runtime_home, &managed_home),
    })
}

fn validate_root(root: &str, remote_home: &str) -> Result<(), UninstallError> {
    let home = remote_home.trim_end_matches('/');
    if root.is_empty()
        || root == "/"
        || root == home
        || !root.starts_with('/')
        || !root.starts_with(&format!("{home}/"))
        || root.contains('\0')
        || root.contains('\n')
        || root.split('/').any(|part| part == "..")
    {
        return Err(UninstallError::new(
            "ssh_uninstall_root_invalid",
            "the install root is not a safe uninstall target",
        ));
    }
    Ok(())
}

pub const UNINSTALL_SCRIPT: &str = r#"set -eu
root=$1
keep_home=$2
env_file=${3:-}
pid_file=${4:-}
log_file=${5:-}
if [ "$keep_home" = yes ]; then
  for entry in "$root"/* "$root"/.[!.]*; do
    if [ ! -e "$entry" ] && [ ! -L "$entry" ]; then
      continue
    fi
    if [ "$entry" = "$root/home" ]; then
      continue
    fi
    rm -rf "$entry"
  done
  echo "home_preserved=yes"
else
  rm -rf "$root"
fi
for state_file in "$env_file" "$pid_file" "$log_file"; do
  if [ -n "$state_file" ] && [ -e "$state_file" ]; then
    rm -f "$state_file"
  fi
done
echo "uninstall=ok"
"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> LaunchConfig {
        LaunchConfig::new(
            "/home/dev",
            "/home/dev/.local/share/vibex/server",
            &["/home/dev".to_string()],
            8765,
        )
        .unwrap()
    }

    #[test]
    fn rejects_root_and_parent_targets() {
        assert!(validate_root("/", "/home/dev").is_err());
        assert!(validate_root("/home/dev/../etc", "/home/dev").is_err());
        assert!(validate_root("relative", "/home/dev").is_err());
        assert!(validate_root("/home/dev", "/home/dev").is_err());
        assert!(validate_root("/etc", "/home/dev").is_err());
        assert!(validate_root("/home/dev/.local/share/vibex/server", "/home/dev").is_ok());
    }

    #[test]
    fn script_preserves_home_by_default_and_never_touches_workspaces() {
        assert!(UNINSTALL_SCRIPT.contains("$root/home"));
        assert!(UNINSTALL_SCRIPT.contains("uninstall=ok"));
        assert!(UNINSTALL_SCRIPT.contains("home_preserved=yes"));
        assert!(UNINSTALL_SCRIPT.contains("state_file"));
        assert!(!UNINSTALL_SCRIPT.contains("/home/dev/src"));
        let config = config();
        assert!(validate_root(&config.remote_install_root, &config.remote_home).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn uninstall_skips_stop_when_external_host_locks_adopted_or_preserved_home() {
        let dir = tempfile::tempdir().unwrap();
        let stop_called = dir.path().join("stop-called");
        let ssh = crate::ssh_connection::test_support::unique_path(dir.path(), "fake-ssh");
        crate::ssh_connection::test_support::write_executable(
            &ssh,
            &format!(
                "#!/bin/sh\n\
                 script=$(cat)\n\
                 case \"$script\" in\n\
                   *'status --json'*)\n\
                     echo '{{\"schemaVersion\":\"vibex-server-status.v1\",\"running\":true,\"pid\":null,\"port\":0,\"version\":\"0.1.14\",\"home\":\"/home/dev/.vibex/desktop-stable\",\"health\":\"locked\"}}'\n\
                     ;;\n\
                   *' stop'*)\n\
                     echo 1 > {stop_called}\n\
                     exit 1\n\
                     ;;\n\
                   *'uninstall=ok'*)\n\
                     echo 'home_preserved=yes'\n\
                     echo 'uninstall=ok'\n\
                     ;;\n\
                   *) echo 'ok' ;;\n\
                 esac\n",
                stop_called = stop_called.display()
            ),
        );
        let command = SshCommand::new(&ssh);
        let adopted = config().with_runtime_home("/home/dev/.vibex/desktop-stable");
        let outcome = uninstall_runtime(&command, &adopted, true).expect(
            "uninstalling server binaries must succeed when another host locks an adopted home",
        );
        assert_eq!(outcome.runtime_home, "/home/dev/.vibex/desktop-stable");
        assert!(outcome.home_preserved);
        assert!(
            !stop_called.exists(),
            "must not run vibex-server stop on an external owner"
        );

        // Managed home locked by an external process: preserving home succeeds,
        // while removing home refuses so a live database is not deleted.
        let managed = config();
        let preserved = uninstall_runtime(&command, &managed, false)
            .expect("preserving a locked managed home should still uninstall server binaries");
        assert!(preserved.home_preserved);
        let rejected = uninstall_runtime(&command, &managed, true)
            .expect_err("deleting a locked managed home must be refused");
        assert_eq!(rejected.code, "ssh_uninstall_runtime_running");
    }
}
