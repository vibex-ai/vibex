//! Native CLI configuration hot-watcher using `notify`.
//!
//! Watches the parent directories of supported native CLI configuration and
//! credential files (`~/.claude`, `$CODEX_HOME`/`~/.codex`, `~/.gemini`,
//! `~/.config/opencode`, `~/.hermes`, `~/.pi/agent`, `~/.cursor`, and
//! `~/.claude.json` directly under `$HOME`) with a 500ms trailing debounce.
//!
//! When an external terminal runs `claude login`, `codex login`, `gemini auth`,
//! or edits a local CLI config file, Vibex reconciles Agent readiness within
//! ~500ms without polling or spawning subprocesses.

use std::path::{Path, PathBuf};
use std::sync::Weak;
use std::sync::atomic::Ordering;
use std::time::Duration;

use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::mpsc;

use crate::DesktopRuntime;

/// Trailing debounce interval coalescing rapid atomic config writes.
pub const NATIVE_CONFIG_DEBOUNCE: Duration = Duration::from_millis(500);

/// Directory + filename allowlist entry watched non-recursively.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WatchTargetDir {
    pub dir: PathBuf,
    pub watched_file_names: Vec<&'static str>,
}

/// Computes the list of existing native CLI config directories to monitor for
/// `home_dir` (and optional `codex_home_override` from `$CODEX_HOME`).
pub(crate) fn native_config_watch_targets(
    home_dir: &Path,
    codex_home_override: Option<&Path>,
) -> Vec<WatchTargetDir> {
    let codex_dir = codex_home_override
        .map(Path::to_path_buf)
        .unwrap_or_else(|| home_dir.join(".codex"));

    vec![
        WatchTargetDir {
            dir: home_dir.to_path_buf(),
            watched_file_names: vec![".claude.json"],
        },
        WatchTargetDir {
            dir: home_dir.join(".claude"),
            watched_file_names: vec!["settings.json", "settings.local.json", ".credentials.json"],
        },
        WatchTargetDir {
            dir: codex_dir,
            watched_file_names: vec!["config.toml", "auth.json"],
        },
        WatchTargetDir {
            dir: home_dir.join(".gemini"),
            watched_file_names: vec!["settings.json", "oauth_creds.json"],
        },
        WatchTargetDir {
            dir: home_dir.join(".config").join("opencode"),
            watched_file_names: vec!["opencode.json"],
        },
        WatchTargetDir {
            dir: home_dir.join(".hermes"),
            watched_file_names: vec!["config.yaml", "settings.json"],
        },
        WatchTargetDir {
            dir: home_dir.join(".pi").join("agent"),
            watched_file_names: vec!["settings.json"],
        },
        WatchTargetDir {
            dir: home_dir.join(".cursor"),
            watched_file_names: vec!["cli-config.json"],
        },
    ]
}

/// Returns `true` when `changed_path` matches one of the watched native CLI
/// config or credential files (ignoring unrelated sibling files and temp files
/// outside our target directories).
pub(crate) fn is_relevant_native_config_path(
    changed_path: &Path,
    targets: &[WatchTargetDir],
) -> bool {
    let Some(parent) = changed_path.parent() else {
        return false;
    };
    let Some(file_name) = changed_path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    targets.iter().any(|target| {
        target.dir == parent
            && target
                .watched_file_names
                .iter()
                .any(|expected| expected.eq_ignore_ascii_case(file_name))
    })
}

/// Spawns the background native-config file watcher task for `weak_runtime`.
///
/// Never fails runtime startup if the OS watcher cannot be initialized or if
/// some CLI directories do not yet exist.
pub(crate) fn user_home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

pub(crate) fn spawn_native_config_watcher(
    weak_runtime: Weak<DesktopRuntime>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let Some(home_dir) = user_home_dir() else {
            return;
        };
        let codex_override = std::env::var_os("CODEX_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from);
        let targets = native_config_watch_targets(&home_dir, codex_override.as_deref());
        let targets_for_cb = targets.clone();

        let (tx, mut rx) = mpsc::channel::<()>(16);
        let watcher_result: notify::Result<RecommendedWatcher> =
            notify::recommended_watcher(move |event_res: notify::Result<Event>| {
                let Ok(event) = event_res else {
                    return;
                };
                if event
                    .paths
                    .iter()
                    .any(|path| is_relevant_native_config_path(path, &targets_for_cb))
                {
                    let _ = tx.try_send(());
                }
            });

        let mut watcher = match watcher_result {
            Ok(watcher) => watcher,
            Err(error) => {
                tracing::debug!(
                    error = %error,
                    "native CLI config watcher unavailable; falling back to periodic readiness checks"
                );
                return;
            }
        };

        let mut watched_any = false;
        for target in &targets {
            if target.dir.is_dir()
                && watcher
                    .watch(&target.dir, RecursiveMode::NonRecursive)
                    .is_ok()
            {
                watched_any = true;
            }
        }
        if !watched_any {
            return;
        }

        // Keep `_watcher` alive until the runtime shuts down or drops.
        let _watcher = watcher;
        while rx.recv().await.is_some() {
            // Trailing debounce: wait 500ms after the last burst event.
            loop {
                match tokio::time::timeout(NATIVE_CONFIG_DEBOUNCE, rx.recv()).await {
                    Ok(Some(())) => continue,
                    Ok(None) => return,
                    Err(_) => break,
                }
            }

            let Some(runtime) = weak_runtime.upgrade() else {
                break;
            };
            if runtime.shutting_down.load(Ordering::Acquire) {
                break;
            }
            if let Err(error) = runtime.reconcile_agent_readiness().await {
                tracing::debug!(
                    error = %error,
                    "native config change readiness reconciliation failed"
                );
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_only_expected_native_config_files() {
        let home = Path::new("/home/alice");
        let codex_custom = Path::new("/opt/codex-home");
        let targets = native_config_watch_targets(home, Some(codex_custom));

        assert!(is_relevant_native_config_path(
            Path::new("/home/alice/.claude.json"),
            &targets
        ));
        assert!(is_relevant_native_config_path(
            Path::new("/home/alice/.claude/settings.json"),
            &targets
        ));
        assert!(is_relevant_native_config_path(
            Path::new("/opt/codex-home/auth.json"),
            &targets
        ));
        assert!(is_relevant_native_config_path(
            Path::new("/home/alice/.gemini/oauth_creds.json"),
            &targets
        ));
        assert!(is_relevant_native_config_path(
            Path::new("/home/alice/.config/opencode/opencode.json"),
            &targets
        ));

        // Unrelated files in $HOME or subdirectories must NOT trigger churn.
        assert!(!is_relevant_native_config_path(
            Path::new("/home/alice/.bashrc"),
            &targets
        ));
        assert!(!is_relevant_native_config_path(
            Path::new("/home/alice/.claude/projects/sess.jsonl"),
            &targets
        ));
        assert!(!is_relevant_native_config_path(
            Path::new("/home/alice/.codex/auth.json"),
            &targets
        ));
    }
}
