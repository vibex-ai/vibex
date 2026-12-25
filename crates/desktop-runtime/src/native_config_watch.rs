//! Native CLI configuration hot-watcher using `notify`.
//!
//! Watches the parent directories of supported native CLI configuration and
//! credential files across all deeply-adapted built-in Agents (Claude Code,
//! Codex, Gemini CLI, OpenCode, Cursor, Kimi CLI, GitHub Copilot, Hermes,
//! Cline, Grok, Devin, CodeBuddy Code, Antigravity, Pi, ZCode, and DeepSeek
//! Harness) non-recursively with a strict filename allowlist and a 500ms
//! trailing debounce.
//!
//! When an external terminal runs `claude login`, `codex login`, `gemini auth`,
//! `pi`, `zcode`, or edits a local CLI config/credential file, Vibex reconciles
//! Agent readiness within ~500ms without polling or spawning subprocesses.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, RwLock, Weak};
use std::time::Duration;

use notify::event::{AccessKind, AccessMode, MetadataKind, ModifyKind};
use notify::{Config, Event, EventKind, EventKindMask, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::mpsc;

use crate::DesktopRuntime;
use crate::bounded_fs;

const MAX_NATIVE_CLI_CONFIG_BYTES: usize = 4 * 1024 * 1024;

/// Trailing debounce interval coalescing rapid atomic config writes.
pub const NATIVE_CONFIG_DEBOUNCE: Duration = Duration::from_millis(500);

/// Directory + filename allowlist entry watched non-recursively.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WatchTargetDir {
    pub dir: PathBuf,
    pub watched_file_names: Vec<String>,
}

fn watch_target(dir: PathBuf, files: &[&str]) -> WatchTargetDir {
    WatchTargetDir {
        dir,
        watched_file_names: files.iter().map(|file| (*file).to_string()).collect(),
    }
}

/// Optional host-environment directory overrides honored by native CLIs.
#[derive(Debug, Clone, Default)]
pub(crate) struct NativeConfigWatchEnvOverrides {
    pub claude_config_dir: Option<PathBuf>,
    pub codex_home: Option<PathBuf>,
    pub copilot_home: Option<PathBuf>,
    pub pi_agent_dir: Option<PathBuf>,
    pub dsh_home: Option<PathBuf>,
    pub hermes_home: Option<PathBuf>,
    pub kimi_home: Option<PathBuf>,
    pub gh_config_dir: Option<PathBuf>,
    pub cline_dir: Option<PathBuf>,
    pub opencode_config: Option<PathBuf>,
    pub opencode_config_dir: Option<PathBuf>,
    pub xdg_config_home: Option<PathBuf>,
    pub xdg_data_home: Option<PathBuf>,
}

impl NativeConfigWatchEnvOverrides {
    fn from_host_env(host_env: &crate::shell_env::HostShellEnvSnapshot) -> Self {
        let env_path = |key: &str| {
            host_env
                .get(key)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
                .or_else(|| {
                    std::env::var_os(key)
                        .filter(|value| !value.is_empty())
                        .map(PathBuf::from)
                })
        };
        Self {
            claude_config_dir: env_path("CLAUDE_CONFIG_DIR"),
            codex_home: env_path("CODEX_HOME"),
            copilot_home: env_path("COPILOT_HOME"),
            pi_agent_dir: env_path("PI_CODING_AGENT_DIR"),
            dsh_home: env_path("DSH_HOME"),
            hermes_home: env_path("HERMES_HOME"),
            kimi_home: env_path("KIMI_CODE_HOME").or_else(|| env_path("KIMI_HOME")),
            gh_config_dir: env_path("GH_CONFIG_DIR"),
            cline_dir: env_path("CLINE_DIR"),
            opencode_config: env_path("OPENCODE_CONFIG"),
            opencode_config_dir: env_path("OPENCODE_CONFIG_DIR"),
            xdg_config_home: env_path("XDG_CONFIG_HOME"),
            xdg_data_home: env_path("XDG_DATA_HOME"),
        }
    }
}

/// Computes the list of native CLI config & credential directories to monitor
/// for `home_dir` (and optional `codex_home_override` from `$CODEX_HOME`).
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn native_config_watch_targets(
    home_dir: &Path,
    codex_home_override: Option<&Path>,
) -> Vec<WatchTargetDir> {
    native_config_watch_targets_with_overrides(
        home_dir,
        &NativeConfigWatchEnvOverrides {
            codex_home: codex_home_override.map(Path::to_path_buf),
            ..Default::default()
        },
    )
}

fn push_watched_file(targets: &mut Vec<WatchTargetDir>, file_path: &Path) {
    let Some(parent) = file_path.parent().filter(|p| !p.as_os_str().is_empty()) else {
        return;
    };
    let Some(file_name) = file_path
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
    else {
        return;
    };
    if let Some(existing) = targets.iter_mut().find(|target| target.dir == parent) {
        if !existing
            .watched_file_names
            .iter()
            .any(|name| name.eq_ignore_ascii_case(file_name))
        {
            existing.watched_file_names.push(file_name.to_string());
        }
    } else {
        targets.push(WatchTargetDir {
            dir: parent.to_path_buf(),
            watched_file_names: vec![file_name.to_string()],
        });
    }
}

fn resolve_codex_model_catalog_path(codex_dir: &Path, home_dir: &Path) -> Option<PathBuf> {
    let raw = bounded_fs::read_regular_file_to_string_bounded(
        &codex_dir.join("config.toml"),
        MAX_NATIVE_CLI_CONFIG_BYTES,
    )
    .ok()?;
    for raw_line in raw.lines() {
        let mut in_double = false;
        let mut in_single = false;
        let mut escaped = false;
        let mut cut = raw_line.len();
        for (idx, ch) in raw_line.char_indices() {
            if escaped {
                escaped = false;
                continue;
            }
            match ch {
                '\\' if in_double => escaped = true,
                '"' if !in_single => in_double = !in_double,
                '\'' if !in_double => in_single = !in_single,
                '#' if !in_double && !in_single => {
                    cut = idx;
                    break;
                }
                _ => {}
            }
        }
        let line = raw_line[..cut].trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            // `model_catalog_json` is a top-level Codex setting.
            break;
        }
        let Some((lhs, rhs)) = line.split_once('=') else {
            continue;
        };
        if lhs.trim() != "model_catalog_json" {
            continue;
        }
        let value = rhs.trim();
        let unquoted = value
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
            .unwrap_or(value)
            .trim();
        if unquoted.is_empty() {
            return None;
        }
        if let Some(rest) = unquoted
            .strip_prefix("~/")
            .or_else(|| unquoted.strip_prefix("~\\"))
        {
            return Some(home_dir.join(rest));
        }
        let path = PathBuf::from(unquoted);
        return Some(if path.is_absolute() {
            path
        } else {
            codex_dir.join(path)
        });
    }
    None
}

pub(crate) fn native_config_watch_targets_with_overrides(
    home_dir: &Path,
    overrides: &NativeConfigWatchEnvOverrides,
) -> Vec<WatchTargetDir> {
    let claude_dir = overrides
        .claude_config_dir
        .clone()
        .unwrap_or_else(|| home_dir.join(".claude"));
    let codex_dir = overrides
        .codex_home
        .clone()
        .unwrap_or_else(|| home_dir.join(".codex"));
    let copilot_dir = overrides
        .copilot_home
        .clone()
        .unwrap_or_else(|| home_dir.join(".copilot"));
    let pi_dir = overrides
        .pi_agent_dir
        .clone()
        .unwrap_or_else(|| home_dir.join(".pi").join("agent"));
    let dsh_dir = overrides
        .dsh_home
        .clone()
        .unwrap_or_else(|| home_dir.join(".dsh"));
    let hermes_dir = overrides
        .hermes_home
        .clone()
        .unwrap_or_else(|| home_dir.join(".hermes"));
    let kimi_dir = overrides
        .kimi_home
        .clone()
        .unwrap_or_else(|| home_dir.join(".kimi"));
    let cline_dir = overrides
        .cline_dir
        .clone()
        .unwrap_or_else(|| home_dir.join(".cline"));
    let xdg_config = overrides
        .xdg_config_home
        .clone()
        .unwrap_or_else(|| home_dir.join(".config"));
    let xdg_data = overrides
        .xdg_data_home
        .clone()
        .unwrap_or_else(|| home_dir.join(".local").join("share"));
    let gh_dir = overrides
        .gh_config_dir
        .clone()
        .unwrap_or_else(|| xdg_config.join("gh"));

    let mut targets = vec![
        // Claude Code
        watch_target(home_dir.to_path_buf(), &[".claude.json"]),
        watch_target(
            claude_dir,
            &["settings.json", "settings.local.json", ".credentials.json"],
        ),
        // Codex
        watch_target(codex_dir.clone(), &["config.toml", "auth.json"]),
        // Gemini CLI & Antigravity shared root
        watch_target(
            home_dir.join(".gemini"),
            &[
                "settings.json",
                "oauth_creds.json",
                "google_accounts.json",
                "antigravity_accounts.json",
            ],
        ),
        // Antigravity ACP server & CLI
        watch_target(
            home_dir.join(".gemini").join("antigravity-cli"),
            &["settings.json"],
        ),
        watch_target(
            home_dir
                .join(".gemini")
                .join("antigravity-cli")
                .join("cache"),
            &["onboarding.json", "acp-auth-state.json"],
        ),
        watch_target(
            home_dir.join(".gemini").join("antigravity-acp"),
            &["acp_token.json", "acp_business_token.json", "settings.json"],
        ),
        watch_target(home_dir.join(".gemini").join("antigravity"), &["auth.json"]),
        watch_target(xdg_config.join("antigravity"), &["credential-user-scope"]),
        // OpenCode
        watch_target(xdg_config.join("opencode"), &["opencode.json"]),
        watch_target(home_dir.join(".opencode"), &["opencode.json"]),
        watch_target(xdg_data.join("opencode"), &["auth.json"]),
        // Hermes
        watch_target(hermes_dir, &["config.yaml", "settings.json", "auth.json"]),
        // Pi
        watch_target(pi_dir, &["settings.json", "models.json", "auth.json"]),
        // Cursor
        watch_target(home_dir.join(".cursor"), &["cli-config.json", "auth.json"]),
        // ZCode
        watch_target(
            home_dir.join(".zcode").join("v2"),
            &["credentials.json", "coding-plan-cache.json", "config.json"],
        ),
        // DeepSeek Harness
        watch_target(
            dsh_dir,
            &[
                ".credentials.yaml",
                "settings.yaml",
                "acp-standalone-model.json",
            ],
        ),
        // Kimi CLI
        watch_target(kimi_dir.clone(), &["credentials.json", "config.toml"]),
        watch_target(kimi_dir.join("credentials"), &["kimi-code.json"]),
        // Cline
        watch_target(
            cline_dir.join("data"),
            &["secrets.json", "globalState.json"],
        ),
        // GitHub Copilot (settings + gh CLI auth)
        watch_target(copilot_dir, &["settings.json", "config.json"]),
        watch_target(gh_dir, &["hosts.yml"]),
        // Grok
        watch_target(
            home_dir.join(".grok"),
            &["user-settings.json", "config.json"],
        ),
        // Devin
        watch_target(home_dir.join(".devin"), &["auth.json", "config.json"]),
        watch_target(xdg_config.join("devin"), &["auth.json", "config.json"]),
        // CodeBuddy Code
        watch_target(
            home_dir.join(".codebuddy"),
            &["user-state.json", "settings.json"],
        ),
        // Qwen Code
        watch_target(
            home_dir.join(".qwen"),
            &["oauth_creds.json", "settings.json"],
        ),
        // Kiro CLI
        watch_target(home_dir.join(".kiro"), &["auth.json", "credentials.json"]),
        // goose
        watch_target(xdg_config.join("goose"), &["config.yaml", "config.json"]),
        // Mistral Vibe
        watch_target(home_dir.join(".vibe"), &["config.toml"]),
        // Augment CLI
        watch_target(home_dir.join(".augment"), &["session.json"]),
        // Factory Droid
        watch_target(home_dir.join(".factory"), &["auth.json", "settings.json"]),
        // Kilo
        watch_target(xdg_config.join("kilo"), &["auth.json", "kilo.json"]),
        // Qoder & Qoder CN
        watch_target(home_dir.join(".qoder"), &["auth.json", "settings.json"]),
        watch_target(home_dir.join(".qoder-cn"), &["auth.json", "settings.json"]),
        // TRAE CLI
        watch_target(
            home_dir.join(".trae"),
            &["auth.json", "credentials.json", "config.toml"],
        ),
        // OMP
        watch_target(
            xdg_config.join("omp"),
            &["auth.json", "settings.json", "models.json"],
        ),
        // Kimchi
        watch_target(
            xdg_config.join("kimchi").join("harness"),
            &["auth.json", "settings.json", "models.json"],
        ),
        // OpenHands
        watch_target(
            home_dir.join(".openhands"),
            &["config.toml", "settings.json"],
        ),
        // OpenClaw
        watch_target(xdg_config.join("openclaw"), &["openclaw.json"]),
        // Crush
        watch_target(xdg_config.join("crush"), &["crush.json"]),
        // GitLab Duo
        watch_target(xdg_config.join("gitlab-duo"), &["auth.json", "config.json"]),
        // Jcode
        watch_target(
            home_dir.join(".jcode"),
            &["config.toml", "mcp.json", "auth.json", "openai-auth.json"],
        ),
        watch_target(
            xdg_config.join("jcode"),
            &[
                "jcode-subscription.env",
                "anthropic.env",
                "openai.env",
                "openrouter.env",
                "openai-compatible.env",
                "gemini.env",
                "deepseek.env",
            ],
        ),
    ];

    if let Some(catalog_path) = resolve_codex_model_catalog_path(&codex_dir, home_dir) {
        push_watched_file(&mut targets, &catalog_path);
    }
    if let Some(opencode_config) = overrides.opencode_config.as_deref() {
        push_watched_file(&mut targets, opencode_config);
    }
    if let Some(opencode_config_dir) = overrides.opencode_config_dir.as_deref() {
        push_watched_file(&mut targets, &opencode_config_dir.join("opencode.json"));
    }

    targets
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

/// Watcher configuration that subscribes only to mutating filesystem events
/// (`CREATE`, `MODIFY`, `REMOVE`, and renames).
///
/// On Linux, `notify::Config::default()` includes `EventKindMask::ACCESS_OPEN`
/// (`IN_OPEN`) and `EventKindMask::ACCESS_CLOSE`, which causes any read of a
/// watched CLI config file — including our own `reconcile_agent_readiness` pass
/// — to re-trigger the watcher in an infinite self-feeding loop.
pub(crate) fn native_config_watcher_config() -> Config {
    Config::default().with_event_kinds(EventKindMask::CORE)
}

/// Returns `true` when `event` represents a content/existence mutation on one
/// of the watched native CLI config or credential files.
///
/// Read-only access events (`Open`, `Read`, `Close(Read)`, `AccessTime`) are
/// explicitly ignored as defense-in-depth against watcher backends that emit
/// access notifications.
pub(crate) fn is_relevant_native_config_event(event: &Event, targets: &[WatchTargetDir]) -> bool {
    let is_mutation = match event.kind {
        EventKind::Create(_) | EventKind::Remove(_) => true,
        EventKind::Modify(ModifyKind::Metadata(MetadataKind::AccessTime)) => false,
        EventKind::Modify(_) => true,
        EventKind::Access(AccessKind::Close(AccessMode::Write)) => true,
        EventKind::Access(_) | EventKind::Any | EventKind::Other => false,
    };
    is_mutation
        && event
            .paths
            .iter()
            .any(|path| is_relevant_native_config_path(path, targets))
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

fn event_matches_shared_targets(event: &Event, targets: &RwLock<Vec<WatchTargetDir>>) -> bool {
    let targets = targets
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    is_relevant_native_config_event(event, &targets)
}

fn replace_shared_targets(
    shared_targets: &RwLock<Vec<WatchTargetDir>>,
    updated_targets: Vec<WatchTargetDir>,
) {
    *shared_targets
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = updated_targets;
}

pub(crate) fn spawn_native_config_watcher(
    weak_runtime: Weak<DesktopRuntime>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let host_env =
            crate::shell_env::wait_for_host_shell_env_snapshot(Duration::from_secs(3)).await;
        let Some(home_dir) =
            crate::agent_local_account::resolve_user_home(&host_env).or_else(user_home_dir)
        else {
            return;
        };
        let overrides = NativeConfigWatchEnvOverrides::from_host_env(&host_env);
        let initial_targets = native_config_watch_targets_with_overrides(&home_dir, &overrides);
        let shared_targets = Arc::new(RwLock::new(initial_targets.clone()));
        let targets_for_cb = Arc::clone(&shared_targets);

        let (tx, mut rx) = mpsc::channel::<()>(16);
        let watcher_result: notify::Result<RecommendedWatcher> = RecommendedWatcher::new(
            move |event_res: notify::Result<Event>| {
                let Ok(event) = event_res else {
                    return;
                };
                if event_matches_shared_targets(&event, &targets_for_cb) {
                    let _ = tx.try_send(());
                }
            },
            native_config_watcher_config(),
        );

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

        let mut watched_dirs = HashSet::new();
        for target in &initial_targets {
            if target.dir.is_dir()
                && !watched_dirs.contains(&target.dir)
                && watcher
                    .watch(&target.dir, RecursiveMode::NonRecursive)
                    .is_ok()
            {
                watched_dirs.insert(target.dir.clone());
            }
        }
        if watched_dirs.is_empty() {
            return;
        }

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

            // Refresh dynamic watch targets (for example if `~/.codex/config.toml`
            // was just edited to reference a new `model_catalog_json` file).
            let updated_targets = native_config_watch_targets_with_overrides(&home_dir, &overrides);
            for target in &updated_targets {
                if target.dir.is_dir()
                    && !watched_dirs.contains(&target.dir)
                    && watcher
                        .watch(&target.dir, RecursiveMode::NonRecursive)
                        .is_ok()
                {
                    watched_dirs.insert(target.dir.clone());
                }
            }
            replace_shared_targets(&shared_targets, updated_targets);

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

    #[test]
    fn watches_all_deeply_adapted_agents_and_respects_overrides() {
        let home = Path::new("/home/alice");
        let targets = native_config_watch_targets_with_overrides(
            home,
            &NativeConfigWatchEnvOverrides {
                pi_agent_dir: Some(PathBuf::from("/opt/pi-agent")),
                dsh_home: Some(PathBuf::from("/opt/dsh-home")),
                copilot_home: Some(PathBuf::from("/opt/copilot-home")),
                cline_dir: Some(PathBuf::from("/opt/cline-dir")),
                opencode_config: Some(PathBuf::from("/opt/opencode/custom.json")),
                opencode_config_dir: Some(PathBuf::from("/opt/opencode-dir")),
                ..Default::default()
            },
        );

        for expected in [
            "/opt/pi-agent/auth.json",
            "/opt/pi-agent/settings.json",
            "/opt/pi-agent/models.json",
            "/opt/dsh-home/.credentials.yaml",
            "/opt/dsh-home/settings.yaml",
            "/opt/dsh-home/acp-standalone-model.json",
            "/opt/copilot-home/settings.json",
            "/opt/copilot-home/config.json",
            "/opt/cline-dir/data/secrets.json",
            "/opt/cline-dir/data/globalState.json",
            "/opt/opencode/custom.json",
            "/opt/opencode-dir/opencode.json",
            "/home/alice/.zcode/v2/credentials.json",
            "/home/alice/.zcode/v2/coding-plan-cache.json",
            "/home/alice/.hermes/auth.json",
            "/home/alice/.kimi/credentials/kimi-code.json",
            "/home/alice/.config/gh/hosts.yml",
            "/home/alice/.cursor/auth.json",
            "/home/alice/.grok/user-settings.json",
            "/home/alice/.devin/auth.json",
            "/home/alice/.codebuddy/user-state.json",
            "/home/alice/.gemini/antigravity-acp/acp_token.json",
            "/home/alice/.local/share/opencode/auth.json",
        ] {
            assert!(
                is_relevant_native_config_path(Path::new(expected), &targets),
                "expected {expected} to be watched"
            );
        }

        // Overridden default locations should not watch stale default paths.
        assert!(!is_relevant_native_config_path(
            Path::new("/home/alice/.pi/agent/auth.json"),
            &targets
        ));
        assert!(!is_relevant_native_config_path(
            Path::new("/home/alice/.dsh/.credentials.yaml"),
            &targets
        ));
        assert!(!is_relevant_native_config_path(
            Path::new("/home/alice/.copilot/settings.json"),
            &targets
        ));
        assert!(!is_relevant_native_config_path(
            Path::new("/home/alice/.cline/data/secrets.json"),
            &targets
        ));

        // Default Copilot path is watched when COPILOT_HOME is unset.
        let default_targets = native_config_watch_targets_with_overrides(
            home,
            &NativeConfigWatchEnvOverrides::default(),
        );
        assert!(is_relevant_native_config_path(
            Path::new("/home/alice/.copilot/settings.json"),
            &default_targets
        ));
        assert!(is_relevant_native_config_path(
            Path::new("/home/alice/.copilot/config.json"),
            &default_targets
        ));
    }

    #[test]
    fn watches_dynamic_codex_model_catalog_json_inside_and_outside_codex_dir() {
        let temp = tempfile::tempdir().expect("tempdir");
        let home = temp.path();
        let codex_dir = home.join(".codex");
        std::fs::create_dir_all(&codex_dir).expect("create .codex");

        // Relative catalog path inside ~/.codex
        std::fs::write(
            codex_dir.join("config.toml"),
            "model_catalog_json = \"magpie-models.json\"\n",
        )
        .expect("write config.toml");

        let targets = native_config_watch_targets_with_overrides(
            home,
            &NativeConfigWatchEnvOverrides::default(),
        );
        assert!(is_relevant_native_config_path(
            &codex_dir.join("magpie-models.json"),
            &targets
        ));
        assert!(!is_relevant_native_config_path(
            &codex_dir.join("unrelated.json"),
            &targets
        ));

        // External ~/catalogs/custom.json path after editing config.toml
        let external_dir = home.join("catalogs");
        std::fs::create_dir_all(&external_dir).expect("create external catalog dir");
        std::fs::write(
            codex_dir.join("config.toml"),
            "model_catalog_json = \"~/catalogs/custom.json\"\n",
        )
        .expect("update config.toml");

        let refreshed_targets = native_config_watch_targets_with_overrides(
            home,
            &NativeConfigWatchEnvOverrides::default(),
        );
        assert!(is_relevant_native_config_path(
            &external_dir.join("custom.json"),
            &refreshed_targets
        ));
        assert!(!is_relevant_native_config_path(
            &external_dir.join("other.json"),
            &refreshed_targets
        ));
        assert!(!is_relevant_native_config_path(
            &codex_dir.join("magpie-models.json"),
            &refreshed_targets
        ));
    }

    #[test]
    fn ignores_read_only_access_events_and_accepts_mutating_events() {
        use notify::event::{CreateKind, DataChange, RemoveKind, RenameMode};

        let home = Path::new("/home/alice");
        let targets = native_config_watch_targets_with_overrides(
            home,
            &NativeConfigWatchEnvOverrides::default(),
        );
        let watched = PathBuf::from("/home/alice/.codex/config.toml");

        let make_event = |kind: EventKind| Event::new(kind).add_path(watched.clone());

        for non_mutating in [
            EventKind::Access(AccessKind::Open(AccessMode::Any)),
            EventKind::Access(AccessKind::Open(AccessMode::Read)),
            EventKind::Access(AccessKind::Read),
            EventKind::Access(AccessKind::Close(AccessMode::Read)),
            EventKind::Access(AccessKind::Close(AccessMode::Any)),
            EventKind::Modify(ModifyKind::Metadata(MetadataKind::AccessTime)),
            EventKind::Any,
            EventKind::Other,
        ] {
            assert!(
                !is_relevant_native_config_event(&make_event(non_mutating), &targets),
                "non-mutating event {non_mutating:?} must not trigger readiness reconciliation"
            );
        }

        for mutating in [
            EventKind::Create(CreateKind::File),
            EventKind::Modify(ModifyKind::Data(DataChange::Content)),
            EventKind::Modify(ModifyKind::Name(RenameMode::To)),
            EventKind::Remove(RemoveKind::File),
            EventKind::Access(AccessKind::Close(AccessMode::Write)),
        ] {
            assert!(
                is_relevant_native_config_event(&make_event(mutating), &targets),
                "mutating event {mutating:?} should trigger readiness reconciliation"
            );
        }
    }

    #[test]
    fn os_watcher_does_not_fire_on_config_reads_but_fires_on_writes() {
        let temp = tempfile::tempdir().expect("tempdir");
        let home = temp.path();
        let codex_dir = home.join(".codex");
        std::fs::create_dir_all(&codex_dir).expect("create .codex");
        let config_path = codex_dir.join("config.toml");
        std::fs::write(&config_path, "model_provider = \"openai\"\n").expect("seed config.toml");

        let targets = native_config_watch_targets_with_overrides(
            home,
            &NativeConfigWatchEnvOverrides::default(),
        );
        let targets_for_cb = targets.clone();
        let (tx, rx) = std::sync::mpsc::channel::<EventKind>();

        let mut watcher = RecommendedWatcher::new(
            move |event_res: notify::Result<Event>| {
                if let Ok(event) = event_res
                    && is_relevant_native_config_event(&event, &targets_for_cb)
                {
                    let _ = tx.send(event.kind);
                }
            },
            native_config_watcher_config(),
        )
        .expect("create watcher");
        watcher
            .watch(&codex_dir, RecursiveMode::NonRecursive)
            .expect("watch .codex");

        // On macOS FSEvents, starting a watch right after creating `config.toml`
        // can replay that setup write 100-300ms later. Drain any initial setup
        // events until quiet (bounded by a 2s cap) before asserting that reads
        // emit no events.
        let drain_deadline = std::time::Instant::now() + Duration::from_secs(2);
        while let Some(remaining) = drain_deadline.checked_duration_since(std::time::Instant::now())
        {
            if rx
                .recv_timeout(remaining.min(Duration::from_millis(300)))
                .is_err()
            {
                break;
            }
        }

        // Repeatedly reading the watched config file must NOT emit any event.
        for _ in 0..5 {
            let _ = std::fs::read_to_string(&config_path).expect("read config.toml");
        }
        assert!(
            rx.recv_timeout(Duration::from_millis(250)).is_err(),
            "reading a watched config file must not trigger the native config watcher"
        );

        // Writing the watched config file MUST still emit a mutating event.
        std::fs::write(&config_path, "model_provider = \"magpie\"\n").expect("write config.toml");
        assert!(
            rx.recv_timeout(Duration::from_secs(5)).is_ok(),
            "modifying a watched config file must still trigger the native config watcher"
        );
    }

    #[test]
    fn resolve_codex_model_catalog_path_allows_symlinks_and_rejects_dir_oversize_and_fifo() {
        let temp = tempfile::tempdir().expect("tempdir");
        let home = temp.path();

        // Directory in place of config.toml is ignored.
        let dir_codex = home.join("codex-dir");
        std::fs::create_dir_all(dir_codex.join("config.toml")).expect("mkdir config.toml");
        assert!(resolve_codex_model_catalog_path(&dir_codex, home).is_none());

        // Oversized (> 4 MiB) config.toml is ignored.
        let huge_codex = home.join("codex-huge");
        std::fs::create_dir_all(&huge_codex).expect("mkdir codex-huge");
        let huge_file =
            std::fs::File::create(huge_codex.join("config.toml")).expect("create config.toml");
        huge_file
            .set_len((MAX_NATIVE_CLI_CONFIG_BYTES as u64) + 1)
            .expect("set_len");
        assert!(resolve_codex_model_catalog_path(&huge_codex, home).is_none());

        #[cfg(unix)]
        {
            use std::ffi::CString;
            use std::os::unix::ffi::OsStrExt as _;
            use std::os::unix::fs::symlink;

            // Dotfile symlink to regular config.toml continues to resolve.
            let link_codex = home.join("codex-link");
            std::fs::create_dir_all(&link_codex).expect("mkdir codex-link");
            let real_config = home.join("dotfiles-codex.toml");
            std::fs::write(
                &real_config,
                "model_catalog_json = \"custom-models.json\"\n",
            )
            .expect("write real config");
            symlink(&real_config, link_codex.join("config.toml")).expect("symlink config.toml");
            assert_eq!(
                resolve_codex_model_catalog_path(&link_codex, home),
                Some(link_codex.join("custom-models.json"))
            );

            // FIFO at config.toml is rejected without blocking via O_NONBLOCK.
            let fifo_codex = home.join("codex-fifo");
            std::fs::create_dir_all(&fifo_codex).expect("mkdir codex-fifo");
            let fifo = fifo_codex.join("config.toml");
            let c_fifo = CString::new(fifo.as_os_str().as_bytes()).unwrap();
            let rc = unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) };
            assert_eq!(rc, 0, "mkfifo should succeed");
            assert!(resolve_codex_model_catalog_path(&fifo_codex, home).is_none());
        }
    }

    #[test]
    fn shared_watch_targets_recover_from_poisoned_rwlock() {
        use notify::event::{DataChange, ModifyKind};

        let home = Path::new("/home/alice");
        let initial = native_config_watch_targets(home, None);
        let shared = Arc::new(RwLock::new(initial));
        let poison = Arc::clone(&shared);
        let _ = std::thread::spawn(move || {
            let _guard = poison.write().unwrap();
            panic!("poison native config watch targets");
        })
        .join();
        assert!(shared.is_poisoned());

        let updated = native_config_watch_targets(home, Some(Path::new("/opt/codex-custom")));
        replace_shared_targets(&shared, updated);

        let event = Event::new(EventKind::Modify(ModifyKind::Data(DataChange::Content)))
            .add_path(PathBuf::from("/opt/codex-custom/auth.json"));
        assert!(event_matches_shared_targets(&event, &shared));
    }
}
