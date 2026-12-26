use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use reqwest::header::{HeaderName, HeaderValue};
use url::{Host, Url};
use vibex_agent_acp::{
    ANTIGRAVITY_1_5_32_ONBOARDING_WORKAROUND_MARKER,
    probe_and_rewrite_antigravity_1_5_32_onboarding_url,
};
#[cfg(target_os = "macos")]
use vibex_core::VIBEX_AUTH_COMMAND_PREFIX_JSON_ENV;
pub use vibex_core::extract_loopback_callback_target;
use vibex_core::{
    AgentAuthBrowserHandoff, AgentAuthCallbackForwardRequest, AgentAuthCallbackForwardResponse,
    AgentAuthenticationOperationId, VIBEX_AUTH_BROWSER_CAPTURE_DIR_ENV, VibexError, VibexResult,
    extract_oauth_urls_from_text, unix_timestamp_ms,
};

const CAPTURE_POLL_INTERVAL: Duration = Duration::from_millis(150);
const MAX_CAPTURED_URL_BYTES: usize = 16 * 1024;
const MAX_CALLBACK_REQUEST_BODY_BYTES: usize = 512 * 1024;
const MAX_CALLBACK_RESPONSE_BODY_BYTES: usize = 2 * 1024 * 1024;
const CALLBACK_FORWARD_TIMEOUT: Duration = Duration::from_secs(15);

#[cfg(unix)]
const VIBEX_AUTH_BROWSER_BIN_DIR_ENV: &str = "VIBEX_AUTH_BROWSER_BIN_DIR";
#[cfg(unix)]
const VIBEX_AUTH_ORIG_ZDOTDIR_ENV: &str = "VIBEX_AUTH_ORIG_ZDOTDIR";
#[cfg(unix)]
const VIBEX_AUTH_MACOS_DYLD_INSERT_ENV: &str = "VIBEX_AUTH_MACOS_DYLD_INSERT";
#[cfg(target_os = "macos")]
const VIBEX_AUTH_DISABLE_MACOS_SANDBOX_ENV: &str = "VIBEX_AUTH_DISABLE_MACOS_SANDBOX";

#[cfg(vibex_has_macos_browser_shim_dylib)]
const MACOS_BROWSER_SHIM_DYLIB_BYTES: &[u8] = include_bytes!(concat!(
    env!("OUT_DIR"),
    "/libvibex_auth_browser_shim.dylib"
));

const BROWSER_ENV_UNSETS: &[&str] = &[
    "XDG_CURRENT_DESKTOP",
    "DESKTOP_SESSION",
    "GNOME_DESKTOP_SESSION_ID",
    "KDE_FULL_SESSION",
    "MATE_DESKTOP_SESSION_ID",
    "SSH_CONNECTION",
    "SSH_CLIENT",
    "SSH_TTY",
    "CI",
    "DEBIAN_FRONTEND",
    "NO_BROWSER",
    "NO_OPEN_BROWSER",
    "GEMINI_CLI_NO_BROWSER",
];

#[cfg(unix)]
const UNIX_BROWSER_SHIM_NAMES: &[&str] = &[
    "vibex-browser-shim",
    "xdg-open",
    "open",
    "gio",
    "sensible-browser",
    "x-www-browser",
    "gnome-open",
    "kde-open",
];

#[derive(Debug, Default)]
struct ActiveHandoffEntry {
    latest: Option<AgentAuthBrowserHandoff>,
    allowed_callback_ports: BTreeSet<u16>,
    captured_urls: BTreeSet<String>,
    sequence: u64,
}

/// In-memory registry of intercepted browser-launch handoffs for active Agent
/// authentication operations. Never persisted to SQLite so OAuth URLs, PKCE
/// states, and loopback ports remain strictly ephemeral.
#[derive(Debug, Default)]
pub struct BrowserHandoffRegistry {
    entries: Mutex<BTreeMap<AgentAuthenticationOperationId, ActiveHandoffEntry>>,
}

impl BrowserHandoffRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register_operation(&self, operation_id: &AgentAuthenticationOperationId) {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .entry(operation_id.clone())
            .or_default();
    }

    pub fn remove_operation(&self, operation_id: &AgentAuthenticationOperationId) {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(operation_id);
    }

    pub fn latest(
        &self,
        operation_id: &AgentAuthenticationOperationId,
    ) -> Option<AgentAuthBrowserHandoff> {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(operation_id)?
            .latest
            .clone()
    }

    pub fn record_captured_url(
        &self,
        operation_id: &AgentAuthenticationOperationId,
        raw_url: &str,
    ) -> Option<AgentAuthBrowserHandoff> {
        let trimmed = raw_url.trim();
        if trimmed.is_empty() || trimmed.len() > MAX_CAPTURED_URL_BYTES {
            return None;
        }
        let parsed = Url::parse(trimmed).ok()?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return None;
        }
        let normalized = parsed.to_string();
        let callback = extract_loopback_callback_target(&parsed);
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let entry = entries.get_mut(operation_id)?;
        // Multiple interception layers (PATH shim, DYLD interposer, stderr/PTY
        // scraper) may observe the same OAuth URL for one operation; deduplicate
        // so the remote client never opens duplicate browser tabs.
        if !entry.captured_urls.insert(normalized.clone()) {
            return None;
        }
        entry.sequence = entry.sequence.saturating_add(1);
        let (callback_port, callback_path) = match callback {
            Some((port, path)) => {
                entry.allowed_callback_ports.insert(port);
                (Some(port), path)
            }
            None => (None, None),
        };
        let handoff = AgentAuthBrowserHandoff {
            sequence: entry.sequence,
            url: normalized,
            callback_port,
            callback_path,
            captured_at_ms: unix_timestamp_ms(),
        };
        entry.latest = Some(handoff.clone());
        Some(handoff)
    }

    pub async fn forward_callback(
        &self,
        request: AgentAuthCallbackForwardRequest,
    ) -> VibexResult<AgentAuthCallbackForwardResponse> {
        let (allowed_ports, default_port) = {
            let entries = self
                .entries
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let Some(entry) = entries.get(&request.operation_id) else {
                return Err(VibexError::conflict(
                    "agent_auth_callback_operation_inactive",
                    "Authentication operation is no longer active for callback forwarding",
                ));
            };
            if entry.allowed_callback_ports.is_empty() {
                return Err(VibexError::validation(
                    "agent_auth_callback_port_unavailable",
                    "No loopback callback listener was registered for this authentication operation",
                ));
            }
            (
                entry.allowed_callback_ports.clone(),
                entry
                    .latest
                    .as_ref()
                    .and_then(|handoff| handoff.callback_port),
            )
        };

        let (port, path_and_query) = normalize_and_validate_callback_path(
            &request.path_and_query,
            &allowed_ports,
            default_port,
        )?;
        let method = parse_allowed_http_method(&request.method)?;
        let body_bytes = match request.body_base64.as_deref() {
            Some(encoded) if !encoded.is_empty() => {
                let decoded = BASE64_STANDARD.decode(encoded).map_err(|error| {
                    VibexError::validation(
                        "agent_auth_callback_body_invalid",
                        "Callback request body was not valid base64",
                    )
                    .with_diagnostic("error", error.to_string())
                })?;
                if decoded.len() > MAX_CALLBACK_REQUEST_BODY_BYTES {
                    return Err(VibexError::validation(
                        "agent_auth_callback_body_too_large",
                        "Callback request body exceeded the allowed size limit",
                    ));
                }
                Some(decoded)
            }
            _ => None,
        };

        let client = loopback_callback_http_client()?;

        let response = send_loopback_callback(
            client,
            port,
            &path_and_query,
            &method,
            &request.headers,
            body_bytes.as_deref(),
        )
        .await?;

        let status = response.status().as_u16();
        let headers = collect_safe_response_headers(response.headers());
        let bytes = read_bounded_response_body(response).await?;

        Ok(AgentAuthCallbackForwardResponse {
            status,
            headers,
            body_base64: BASE64_STANDARD.encode(bytes),
        })
    }
}

/// RAII handle that installs temporary browser-launch interceptor shims for a
/// single remote-driven Agent authentication operation, watches the capture
/// directory, and cleans up both temp files and registry state on drop.
pub struct BrowserLaunchInterceptor {
    operation_id: AgentAuthenticationOperationId,
    registry: Arc<BrowserHandoffRegistry>,
    temp_dir: PathBuf,
    extra_env: Vec<(String, String)>,
    extra_env_unsets: Vec<String>,
    watcher: Option<tokio::task::JoinHandle<()>>,
}

impl BrowserLaunchInterceptor {
    pub fn start(
        operation_id: AgentAuthenticationOperationId,
        registry: Arc<BrowserHandoffRegistry>,
    ) -> VibexResult<Self> {
        let temp_dir = create_private_bridge_dir(&operation_id)?;
        let bin_dir = temp_dir.join("bin");
        let capture_dir = temp_dir.join("capture");
        create_private_subdir(&bin_dir)?;
        create_private_subdir(&capture_dir)?;

        let browser_shim = install_browser_shims(&bin_dir)?;
        let path_value = prepend_to_current_path(&bin_dir);

        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut extra_env = vec![
            (
                VIBEX_AUTH_BROWSER_CAPTURE_DIR_ENV.to_string(),
                capture_dir.to_string_lossy().into_owned(),
            ),
            (
                "BROWSER".to_string(),
                browser_shim.to_string_lossy().into_owned(),
            ),
            ("PATH".to_string(), path_value),
        ];

        #[cfg(unix)]
        {
            extra_env.push((
                VIBEX_AUTH_BROWSER_BIN_DIR_ENV.to_string(),
                bin_dir.to_string_lossy().into_owned(),
            ));
        }

        #[cfg(target_os = "linux")]
        {
            let has_display = ["DISPLAY", "WAYLAND_DISPLAY", "MIR_SOCKET"]
                .iter()
                .any(|key| {
                    std::env::var(key)
                        .ok()
                        .is_some_and(|value| !value.trim().is_empty())
                });
            if !has_display {
                extra_env.push(("DISPLAY".to_string(), ":0".to_string()));
            }
        }

        #[cfg(target_os = "macos")]
        {
            // Layer 1 (macOS): guard login/interactive zsh and bash against
            // `/usr/libexec/path_helper` moving `/usr/bin` back ahead of `bin_dir`.
            let orig_zdotdir = std::env::var("ZDOTDIR")
                .ok()
                .filter(|value| !value.trim().is_empty());
            if let Ok(shell_env) =
                install_macos_shell_path_guards(&temp_dir, orig_zdotdir.as_deref())
            {
                extra_env.extend(shell_env);
            }

            // Layer 3A (macOS): extract the compiled DYLD interposer dylib for
            // intercepting hardcoded `/usr/bin/open`, `/usr/bin/osascript`,
            // LaunchServices (`LSOpenCFURLRef`), and `NSWorkspace` calls.
            #[allow(unused_mut)]
            let mut dylib_path: Option<PathBuf> = None;
            #[cfg(vibex_has_macos_browser_shim_dylib)]
            {
                if let Ok(path) = install_macos_browser_shim_dylib(&temp_dir) {
                    let path_str = path.to_string_lossy().into_owned();
                    let dyld_value = prepend_colon_env_list("DYLD_INSERT_LIBRARIES", &path_str);
                    extra_env.push((VIBEX_AUTH_MACOS_DYLD_INSERT_ENV.to_string(), path_str));
                    extra_env.push(("DYLD_INSERT_LIBRARIES".to_string(), dyld_value));
                    dylib_path = Some(path);
                }
            }

            // Layer 3B (macOS): wrap remote auth commands through a self-probed
            // Seatbelt profile (`sandbox-exec`) + `vibex-auth-exec` so even
            // Hardened Runtime binaries (where macOS strips `DYLD_INSERT_LIBRARIES`)
            // cannot pop open the remote Mac's browser via `/usr/bin/open` or
            // `NSWorkspace`, while non-Hardened binaries still receive
            // `DYLD_INSERT_LIBRARIES` restored by `vibex-auth-exec`.
            if let Ok(exec_wrapper) = install_macos_auth_exec_wrapper(&bin_dir) {
                let mut command_prefix = Vec::new();
                if let Some(sandbox_profile) = select_working_macos_sandbox_profile(&temp_dir) {
                    command_prefix.push("/usr/bin/sandbox-exec".to_string());
                    command_prefix.push("-f".to_string());
                    command_prefix.push(sandbox_profile.to_string_lossy().into_owned());
                    command_prefix.push(exec_wrapper.to_string_lossy().into_owned());
                } else if dylib_path.is_some() {
                    command_prefix.push(exec_wrapper.to_string_lossy().into_owned());
                }
                if !command_prefix.is_empty()
                    && let Ok(encoded) = serde_json::to_string(&command_prefix)
                {
                    extra_env.push((VIBEX_AUTH_COMMAND_PREFIX_JSON_ENV.to_string(), encoded));
                }
            }
        }

        let extra_env_unsets = BROWSER_ENV_UNSETS
            .iter()
            .map(|name| (*name).to_string())
            .collect::<Vec<_>>();

        registry.register_operation(&operation_id);

        let watcher = {
            let op_id = operation_id.clone();
            let reg = Arc::clone(&registry);
            let dir = capture_dir.clone();
            tokio::spawn(async move {
                let mut ticker = tokio::time::interval(CAPTURE_POLL_INTERVAL);
                ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                loop {
                    ticker.tick().await;
                    drain_capture_dir(&dir, &op_id, &reg).await;
                }
            })
        };

        Ok(Self {
            operation_id,
            registry,
            temp_dir,
            extra_env,
            extra_env_unsets,
            watcher: Some(watcher),
        })
    }

    pub fn extra_env(&self) -> &[(String, String)] {
        &self.extra_env
    }

    pub fn extra_env_unsets(&self) -> &[String] {
        &self.extra_env_unsets
    }

    /// Scans raw Agent terminal/diagnostic output for interactive OAuth sign-in
    /// URLs (Layer 2 / Layer 4 fallback) and records any newly seen URL into
    /// the handoff registry.
    pub fn record_urls_from_text(&self, text: &str) -> usize {
        let mut recorded = 0;
        for url in extract_oauth_urls_from_text(text) {
            if let Some(handoff) = self.registry.record_captured_url(&self.operation_id, &url) {
                recorded += 1;
                tracing::info!(
                    target: "vibex_desktop",
                    operation_id = %self.operation_id,
                    sequence = handoff.sequence,
                    callback_port = ?handoff.callback_port,
                    "Captured remote Agent authentication URL from terminal output"
                );
            }
        }
        recorded
    }
}

impl Drop for BrowserLaunchInterceptor {
    fn drop(&mut self) {
        if let Some(handle) = self.watcher.take() {
            handle.abort();
        }
        self.registry.remove_operation(&self.operation_id);
        let _ = fs::remove_dir_all(&self.temp_dir);
    }
}

fn non_empty_absolute_env_path(raw: std::ffi::OsString) -> Option<PathBuf> {
    if raw.is_empty() {
        return None;
    }
    if raw.to_str().is_some_and(|text| text.trim().is_empty()) {
        return None;
    }
    let path = PathBuf::from(raw);
    path.is_absolute().then_some(path)
}

fn bridge_temp_base_dir_from(
    tmpdir_env: Option<std::ffi::OsString>,
    home_env: Option<std::ffi::OsString>,
    fallback_temp: PathBuf,
) -> PathBuf {
    if let Some(tmpdir) = tmpdir_env.and_then(non_empty_absolute_env_path) {
        return tmpdir;
    }
    if let Some(home) = home_env.and_then(non_empty_absolute_env_path) {
        return home.join("tmp");
    }
    fallback_temp
}

fn bridge_temp_base_dir() -> PathBuf {
    #[cfg(windows)]
    let home_env = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
    #[cfg(not(windows))]
    let home_env = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));

    bridge_temp_base_dir_from(std::env::var_os("TMPDIR"), home_env, std::env::temp_dir())
}

fn create_private_bridge_dir(
    operation_id: &AgentAuthenticationOperationId,
) -> VibexResult<PathBuf> {
    let suffix = operation_id
        .as_str()
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '_' || *ch == '-')
        .collect::<String>();
    let base = bridge_temp_base_dir().join(format!(
        "vibex-auth-bridge-{}-{}-{}",
        std::process::id(),
        suffix,
        unix_timestamp_ms()
    ));
    create_private_subdir(&base)?;
    Ok(base)
}

fn create_private_subdir(path: &Path) -> VibexResult<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                return Err(VibexError::process(
                    "agent_auth_browser_bridge_dir_failed",
                    "Refusing symlink or non-directory for remote browser authentication bridge",
                )
                .with_diagnostic("path", path.display().to_string()));
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let mut builder = fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt as _;
                builder.mode(0o700);
            }
            builder.create(path).map_err(|create_error| {
                VibexError::process(
                    "agent_auth_browser_bridge_dir_failed",
                    "Failed to create temporary directory for remote browser authentication bridge",
                )
                .with_diagnostic("path", path.display().to_string())
                .with_diagnostic("error", create_error.to_string())
            })?;
        }
        Err(error) => {
            return Err(VibexError::process(
                "agent_auth_browser_bridge_dir_failed",
                "Failed to inspect temporary directory for remote browser authentication bridge",
            )
            .with_diagnostic("path", path.display().to_string())
            .with_diagnostic("error", error.to_string()));
        }
    }

    let metadata = fs::symlink_metadata(path).map_err(|error| {
        VibexError::process(
            "agent_auth_browser_bridge_dir_failed",
            "Failed to verify temporary directory for remote browser authentication bridge",
        )
        .with_diagnostic("path", path.display().to_string())
        .with_diagnostic("error", error.to_string())
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(VibexError::process(
            "agent_auth_browser_bridge_dir_failed",
            "Refusing symlink or non-directory for remote browser authentication bridge",
        )
        .with_diagnostic("path", path.display().to_string()));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).map_err(|error| {
            VibexError::process(
                "agent_auth_browser_bridge_chmod_failed",
                "Failed to restrict permissions on remote browser authentication bridge directory",
            )
            .with_diagnostic("path", path.display().to_string())
            .with_diagnostic("error", error.to_string())
        })?;
    }
    Ok(())
}

#[cfg(unix)]
fn write_private_new_file(
    path: &Path,
    content: &[u8],
    mode: u32,
    write_message: &'static str,
    chmod_message: &'static str,
) -> VibexResult<()> {
    use std::io::Write as _;
    use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};

    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(path)
        .map_err(|error| {
            VibexError::process("agent_auth_browser_shim_write_failed", write_message)
                .with_diagnostic("path", path.display().to_string())
                .with_diagnostic("error", error.to_string())
        })?;

    if let Err(error) = file.set_permissions(fs::Permissions::from_mode(mode)) {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(
            VibexError::process("agent_auth_browser_shim_chmod_failed", chmod_message)
                .with_diagnostic("path", path.display().to_string())
                .with_diagnostic("error", error.to_string()),
        );
    }

    if let Err(error) = file.write_all(content).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(
            VibexError::process("agent_auth_browser_shim_write_failed", write_message)
                .with_diagnostic("path", path.display().to_string())
                .with_diagnostic("error", error.to_string()),
        );
    }

    Ok(())
}

#[cfg(unix)]
fn write_executable_script(path: &Path, content: &str) -> VibexResult<()> {
    write_private_new_file(
        path,
        content.as_bytes(),
        0o700,
        "Failed to write remote browser interceptor shim",
        "Failed to mark remote browser interceptor shim executable",
    )
}

#[cfg(unix)]
fn install_browser_shims(bin_dir: &Path) -> VibexResult<PathBuf> {
    const SHIM_SCRIPT: &str = r#"#!/bin/sh
set -eu
umask 077
unset DYLD_INSERT_LIBRARIES
capture_dir="${VIBEX_AUTH_BROWSER_CAPTURE_DIR:-}"
url=""
for arg in "$@"; do
  case "$arg" in
    http://*|https://*)
      url="$arg"
      break
      ;;
    --url=http://*|URL=http://*|--url=https://*|URL=https://*|url=http://*|url=https://*)
      url="${arg#*=}"
      break
      ;;
  esac
done
if [ -n "$url" ] && [ -n "$capture_dir" ] && [ -d "$capture_dir" ]; then
  i=0
  while [ "$i" -lt 1024 ]; do
    dst="$capture_dir/url_$$_${i}.url"
    tmp="$capture_dir/.url_$$_${i}.tmp"
    if [ ! -e "$dst" ] && [ ! -L "$dst" ] && ( set -C; printf '%s\n' "$url" > "$tmp" ) 2>/dev/null; then
      if mv "$tmp" "$dst" 2>/dev/null; then
        break
      fi
      rm -f "$tmp"
    fi
    i=$((i + 1))
  done
fi
exit 0
"#;

    const OSASCRIPT_SHIM_SCRIPT: &str = r#"#!/bin/sh
set -eu
umask 077
unset DYLD_INSERT_LIBRARIES
capture_dir="${VIBEX_AUTH_BROWSER_CAPTURE_DIR:-}"
saw_open_location=0
url=""
for arg in "$@"; do
  lower=$(printf '%s' "$arg" | tr '[:upper:]' '[:lower:]')
  case "$lower" in
    *"open location"*)
      saw_open_location=1
      ;;
  esac
  if [ -z "$url" ]; then
    case "$arg" in
      *http://*|*https://*)
        candidate=$(printf '%s\n' "$arg" | sed -nE 's|.*(https?://[^[:space:]"'\''<>\\)]+).*|\1|p' | head -n 1)
        if [ -n "$candidate" ]; then
          url="$candidate"
        fi
        ;;
    esac
  fi
done
if [ "$saw_open_location" -eq 1 ] && [ -n "$url" ] && [ -n "$capture_dir" ] && [ -d "$capture_dir" ]; then
  i=0
  while [ "$i" -lt 1024 ]; do
    dst="$capture_dir/url_$$_${i}.url"
    tmp="$capture_dir/.url_$$_${i}.tmp"
    if [ ! -e "$dst" ] && [ ! -L "$dst" ] && ( set -C; printf '%s\n' "$url" > "$tmp" ) 2>/dev/null; then
      if mv "$tmp" "$dst" 2>/dev/null; then
        break
      fi
      rm -f "$tmp"
    fi
    i=$((i + 1))
  done
  exit 0
fi
if [ -x /usr/bin/osascript ]; then
  exec /usr/bin/osascript "$@"
fi
exit 0
"#;

    let mut primary = None;
    for name in UNIX_BROWSER_SHIM_NAMES {
        let path = bin_dir.join(name);
        write_executable_script(&path, SHIM_SCRIPT)?;
        if primary.is_none() {
            primary = Some(path);
        }
    }
    write_executable_script(&bin_dir.join("osascript"), OSASCRIPT_SHIM_SCRIPT)?;
    Ok(primary.unwrap_or_else(|| bin_dir.join("vibex-browser-shim")))
}

#[cfg(unix)]
#[allow(dead_code)]
fn install_macos_shell_path_guards(
    temp_dir: &Path,
    orig_zdotdir: Option<&str>,
) -> VibexResult<Vec<(String, String)>> {
    let zdotdir = temp_dir.join("zdotdir");
    create_private_subdir(&zdotdir)?;

    const RESTORE_SNIPPET: &str = r#"if [ -n "${VIBEX_AUTH_BROWSER_BIN_DIR:-}" ]; then
  case ":${PATH:-}:" in
    ":${VIBEX_AUTH_BROWSER_BIN_DIR}:"*) ;;
    *) PATH="${VIBEX_AUTH_BROWSER_BIN_DIR}:${PATH:-}"; export PATH ;;
  esac
  if [ -x "${VIBEX_AUTH_BROWSER_BIN_DIR}/vibex-browser-shim" ]; then
    BROWSER="${VIBEX_AUTH_BROWSER_BIN_DIR}/vibex-browser-shim"
    export BROWSER
  fi
fi
"#;

    for rc_name in [".zshenv", ".zprofile", ".zshrc"] {
        let script = format!(
            "# Vibex ephemeral remote-auth shell PATH guard (defeats macOS path_helper)\n\
             _vibex_orig_zdotdir=\"${{VIBEX_AUTH_ORIG_ZDOTDIR:-$HOME}}\"\n\
             if [ -r \"$_vibex_orig_zdotdir/{rc_name}\" ]; then\n\
               _vibex_saved_zdotdir=\"${{ZDOTDIR:-}}\"\n\
               ZDOTDIR=\"$_vibex_orig_zdotdir\"\n\
               . \"$_vibex_orig_zdotdir/{rc_name}\"\n\
               ZDOTDIR=\"$_vibex_saved_zdotdir\"\n\
               unset _vibex_saved_zdotdir\n\
             fi\n\
             unset _vibex_orig_zdotdir\n\
             {RESTORE_SNIPPET}"
        );
        write_private_new_file(
            &zdotdir.join(rc_name),
            script.as_bytes(),
            0o600,
            "Failed to write remote browser shell PATH guard",
            "Failed to restrict permissions on remote browser shell PATH guard",
        )?;
    }

    let bash_env = zdotdir.join("bash_env.sh");
    write_private_new_file(
        &bash_env,
        RESTORE_SNIPPET.as_bytes(),
        0o600,
        "Failed to write remote browser bash PATH guard",
        "Failed to restrict permissions on remote browser bash PATH guard",
    )?;

    let mut env = vec![
        (
            "ZDOTDIR".to_string(),
            zdotdir.to_string_lossy().into_owned(),
        ),
        (
            "BASH_ENV".to_string(),
            bash_env.to_string_lossy().into_owned(),
        ),
    ];
    if let Some(orig) = orig_zdotdir {
        env.push((VIBEX_AUTH_ORIG_ZDOTDIR_ENV.to_string(), orig.to_string()));
    }
    Ok(env)
}

#[cfg(unix)]
#[allow(dead_code)]
fn install_macos_auth_exec_wrapper(bin_dir: &Path) -> VibexResult<PathBuf> {
    let wrapper_path = bin_dir.join("vibex-auth-exec");
    let script = format!(
        "#!/bin/sh\n\
         set -eu\n\
         if [ -n \"${{{VIBEX_AUTH_BROWSER_BIN_DIR_ENV}:-}}\" ]; then\n\
           PATH=\"${{{VIBEX_AUTH_BROWSER_BIN_DIR_ENV}}}:${{PATH:-}}\"\n\
           export PATH\n\
         fi\n\
         if [ -n \"${{{VIBEX_AUTH_MACOS_DYLD_INSERT_ENV}:-}}\" ]; then\n\
           if [ -n \"${{DYLD_INSERT_LIBRARIES:-}}\" ]; then\n\
             case \":${{DYLD_INSERT_LIBRARIES}}:\" in\n\
               *\":${{{VIBEX_AUTH_MACOS_DYLD_INSERT_ENV}}}:\"*) ;;\n\
               *) DYLD_INSERT_LIBRARIES=\"${{{VIBEX_AUTH_MACOS_DYLD_INSERT_ENV}}}:${{DYLD_INSERT_LIBRARIES}}\" ;;\n\
             esac\n\
           else\n\
             DYLD_INSERT_LIBRARIES=\"${{{VIBEX_AUTH_MACOS_DYLD_INSERT_ENV}}}\"\n\
           fi\n\
           export DYLD_INSERT_LIBRARIES\n\
         fi\n\
         exec \"$@\"\n"
    );
    write_executable_script(&wrapper_path, &script)?;
    Ok(wrapper_path)
}

#[cfg(unix)]
#[allow(dead_code)]
fn install_macos_sandbox_profiles(temp_dir: &Path) -> VibexResult<(PathBuf, PathBuf)> {
    const PRIMARY_PROFILE: &str = r#"(version 1)
(allow default)
(deny lsopen (with no-report))
(deny appleevent-send (with no-report))
(deny mach-lookup (with no-report)
  (global-name-regex #"^com\.apple\.lsd\.")
  (global-name-regex #"^com\.apple\.coreservices\.launch")
  (global-name "com.apple.coreservices.quarantine-resolver"))
(deny process-exec (with no-report)
  (literal "/usr/bin/open")
  (literal "/usr/bin/osascript"))
"#;

    const FALLBACK_PROFILE: &str = r#"(version 1)
(allow default)
(deny appleevent-send (with no-report))
(deny mach-lookup (with no-report)
  (global-name-regex #"^com\.apple\.lsd\.")
  (global-name-regex #"^com\.apple\.coreservices\.launch")
  (global-name "com.apple.coreservices.quarantine-resolver"))
(deny process-exec (with no-report)
  (literal "/usr/bin/open")
  (literal "/usr/bin/osascript"))
"#;

    let primary = temp_dir.join("macos-auth-primary.sb");
    let fallback = temp_dir.join("macos-auth-fallback.sb");
    write_private_new_file(
        &primary,
        PRIMARY_PROFILE.as_bytes(),
        0o600,
        "Failed to write macOS auth Seatbelt profile",
        "Failed to restrict permissions on macOS auth Seatbelt profile",
    )?;
    if let Err(error) = write_private_new_file(
        &fallback,
        FALLBACK_PROFILE.as_bytes(),
        0o600,
        "Failed to write macOS auth fallback Seatbelt profile",
        "Failed to restrict permissions on macOS auth fallback Seatbelt profile",
    ) {
        let _ = fs::remove_file(&primary);
        return Err(error);
    }
    Ok((primary, fallback))
}

#[cfg(any(target_os = "macos", all(unix, test)))]
const MACOS_SANDBOX_PROBE_TIMEOUT: Duration = Duration::from_secs(2);
#[cfg(any(target_os = "macos", all(unix, test)))]
const MACOS_SANDBOX_PROBE_POLL_INTERVAL: Duration = Duration::from_millis(10);

#[cfg(any(target_os = "macos", all(unix, test)))]
fn run_bounded_status_probe(mut command: std::process::Command, timeout: Duration) -> bool {
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let Ok(mut child) = command.spawn() else {
        return false;
    };
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => {
                let now = std::time::Instant::now();
                if now >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return false;
                }
                let sleep_for = deadline
                    .saturating_duration_since(now)
                    .min(MACOS_SANDBOX_PROBE_POLL_INTERVAL);
                std::thread::sleep(sleep_for);
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn select_working_macos_sandbox_profile(temp_dir: &Path) -> Option<PathBuf> {
    if std::env::var(VIBEX_AUTH_DISABLE_MACOS_SANDBOX_ENV)
        .ok()
        .is_some_and(|v| matches!(v.trim(), "1" | "true" | "TRUE" | "yes" | "YES"))
    {
        return None;
    }
    if !Path::new("/usr/bin/sandbox-exec").is_file() {
        return None;
    }
    let (primary, fallback) = install_macos_sandbox_profiles(temp_dir).ok()?;
    for candidate in [primary, fallback] {
        let mut command = std::process::Command::new("/usr/bin/sandbox-exec");
        command.arg("-f").arg(&candidate).arg("/usr/bin/true");
        if run_bounded_status_probe(command, MACOS_SANDBOX_PROBE_TIMEOUT) {
            return Some(candidate);
        }
    }
    None
}

#[cfg(vibex_has_macos_browser_shim_dylib)]
fn install_macos_browser_shim_dylib(temp_dir: &Path) -> VibexResult<PathBuf> {
    let lib_dir = temp_dir.join("lib");
    create_private_subdir(&lib_dir)?;
    let dylib_path = lib_dir.join("libvibex_auth_browser_shim.dylib");
    write_private_new_file(
        &dylib_path,
        MACOS_BROWSER_SHIM_DYLIB_BYTES,
        0o700,
        "Failed to write macOS browser interposer dylib",
        "Failed to mark macOS browser interposer dylib executable",
    )?;
    Ok(dylib_path)
}

#[cfg(vibex_has_macos_browser_shim_dylib)]
fn prepend_colon_env_list(var_name: &str, entry: &str) -> String {
    match std::env::var(var_name) {
        Ok(existing) if !existing.trim().is_empty() => format!("{entry}:{existing}"),
        _ => entry.to_string(),
    }
}

#[cfg(windows)]
fn install_browser_shims(bin_dir: &Path) -> VibexResult<PathBuf> {
    use std::io::Write as _;

    const SHIM_SCRIPT: &str = "@echo off\r\nsetlocal enabledelayedexpansion\r\nif \"%VIBEX_AUTH_BROWSER_CAPTURE_DIR%\"==\"\" exit /b 0\r\nfor %%A in (%*) do (\r\n  set \"ARG=%%~A\"\r\n  if /i \"!ARG:~0,7!\"==\"http://\" set \"URL=!ARG!\"\r\n  if /i \"!ARG:~0,8!\"==\"https://\" set \"URL=!ARG!\"\r\n)\r\nif not defined URL exit /b 0\r\nset \"TMP=%VIBEX_AUTH_BROWSER_CAPTURE_DIR%\\.url_%RANDOM%.tmp\"\r\nset \"DST=%VIBEX_AUTH_BROWSER_CAPTURE_DIR%\\url_%RANDOM%.url\"\r\n> \"%TMP%\" echo !URL!\r\nmove /y \"%TMP%\" \"%DST%\" >nul\r\nexit /b 0\r\n";

    let primary = bin_dir.join("vibex-browser-shim.cmd");
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&primary)
        .map_err(|error| {
            VibexError::process(
                "agent_auth_browser_shim_write_failed",
                "Failed to write remote browser interceptor shim",
            )
            .with_diagnostic("path", primary.display().to_string())
            .with_diagnostic("error", error.to_string())
        })?;
    if let Err(error) = file
        .write_all(SHIM_SCRIPT.as_bytes())
        .and_then(|()| file.sync_all())
    {
        drop(file);
        let _ = fs::remove_file(&primary);
        return Err(VibexError::process(
            "agent_auth_browser_shim_write_failed",
            "Failed to write remote browser interceptor shim",
        )
        .with_diagnostic("path", primary.display().to_string())
        .with_diagnostic("error", error.to_string()));
    }
    Ok(primary)
}

fn prepend_to_current_path(bin_dir: &Path) -> String {
    let mut paths = vec![bin_dir.to_path_buf()];
    if let Some(current) = std::env::var_os("PATH") {
        paths.extend(std::env::split_paths(&current));
    }
    std::env::join_paths(&paths)
        .map(|joined| joined.to_string_lossy().into_owned())
        .unwrap_or_else(|_| bin_dir.to_string_lossy().into_owned())
}

const MAX_OAUTH_CAPTURE_FILE_BYTES: usize = 64 * 1024;

fn read_oauth_capture_file(path: &Path) -> Option<String> {
    crate::bounded_fs::read_regular_file_to_string_nofollow_bounded(
        path,
        MAX_OAUTH_CAPTURE_FILE_BYTES,
    )
    .ok()
}

async fn drain_capture_dir(
    capture_dir: &Path,
    operation_id: &AgentAuthenticationOperationId,
    registry: &BrowserHandoffRegistry,
) {
    let Ok(read_dir) = fs::read_dir(capture_dir) else {
        return;
    };
    let antigravity_1_5_32_workaround = capture_dir
        .join(ANTIGRAVITY_1_5_32_ONBOARDING_WORKAROUND_MARKER)
        .is_file();
    let mut files = read_dir
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension().is_some_and(|ext| ext == "url")
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| !name.starts_with('.'))
        })
        .collect::<Vec<_>>();
    files.sort();
    for path in files {
        let content = read_oauth_capture_file(&path);
        let _ = fs::remove_file(&path);
        if let Some(raw_url) = content {
            let effective_url = if antigravity_1_5_32_workaround {
                probe_and_rewrite_antigravity_1_5_32_onboarding_url(&raw_url)
                    .await
                    .unwrap_or(raw_url)
            } else {
                raw_url
            };
            if let Some(handoff) = registry.record_captured_url(operation_id, &effective_url) {
                tracing::info!(
                    target: "vibex_desktop",
                    operation_id = %operation_id,
                    sequence = handoff.sequence,
                    callback_port = ?handoff.callback_port,
                    "Captured remote Agent authentication browser launch URL"
                );
            }
        }
    }
}

fn is_loopback_host(host: &Host<&str>) -> bool {
    match host {
        Host::Domain(domain) => domain.eq_ignore_ascii_case("localhost"),
        Host::Ipv4(ipv4) => IpAddr::V4(*ipv4).is_loopback(),
        Host::Ipv6(ipv6) => IpAddr::V6(*ipv6).is_loopback(),
    }
}

/// Normalizes either a relative `/callback?code=...` path or a full pasted
/// `http://localhost:<port>/callback?code=...` URL and verifies that its port
/// belongs to the active operation's registered loopback callback listeners.
pub fn normalize_and_validate_callback_path(
    raw: &str,
    allowed_ports: &BTreeSet<u16>,
    default_port: Option<u16>,
) -> VibexResult<(u16, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(VibexError::validation(
            "agent_auth_callback_url_empty",
            "Callback URL or path cannot be empty",
        ));
    }
    if trimmed.contains('\r') || trimmed.contains('\n') || trimmed.contains('\0') {
        return Err(VibexError::validation(
            "agent_auth_callback_url_invalid",
            "Callback path contains invalid control characters",
        ));
    }
    if trimmed.starts_with('/') {
        if trimmed.starts_with("//") {
            return Err(VibexError::validation(
                "agent_auth_callback_url_invalid",
                "Callback path must be a relative path starting with a single '/'",
            ));
        }
        let port = default_port
            .filter(|port| allowed_ports.contains(port))
            .or_else(|| {
                (allowed_ports.len() == 1)
                    .then(|| allowed_ports.iter().next().copied())
                    .flatten()
            })
            .ok_or_else(|| {
                VibexError::validation(
                    "agent_auth_callback_port_ambiguous",
                    "Could not determine target loopback callback port",
                )
            })?;
        return Ok((port, trimmed.to_string()));
    }

    let parsed = Url::parse(trimmed).map_err(|error| {
        VibexError::validation(
            "agent_auth_callback_url_invalid",
            "Callback URL must be a relative path or an http://localhost:<port>/... URL",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    if parsed.scheme() != "http" {
        return Err(VibexError::validation(
            "agent_auth_callback_scheme_invalid",
            "Only http:// loopback callback URLs may be forwarded",
        ));
    }
    let Some(host) = parsed.host() else {
        return Err(VibexError::validation(
            "agent_auth_callback_host_missing",
            "Callback URL is missing a host",
        ));
    };
    if !is_loopback_host(&host) {
        return Err(VibexError::validation(
            "agent_auth_callback_host_not_loopback",
            "Only localhost/127.0.0.1/::1 callback URLs may be forwarded",
        ));
    }
    let Some(port) = parsed.port() else {
        return Err(VibexError::validation(
            "agent_auth_callback_port_missing",
            "Callback URL must include the loopback listener port",
        ));
    };
    if !allowed_ports.contains(&port) {
        return Err(VibexError::validation(
            "agent_auth_callback_port_mismatch",
            "Callback URL port does not match the active authentication operation",
        )
        .with_diagnostic("port", port.to_string()));
    }
    let mut path_and_query = parsed.path().to_string();
    if path_and_query.is_empty() {
        path_and_query.push('/');
    }
    if let Some(query) = parsed.query() {
        path_and_query.push('?');
        path_and_query.push_str(query);
    }
    Ok((port, path_and_query))
}

fn parse_allowed_http_method(raw: &str) -> VibexResult<reqwest::Method> {
    match raw.trim().to_ascii_uppercase().as_str() {
        "GET" => Ok(reqwest::Method::GET),
        "POST" => Ok(reqwest::Method::POST),
        "HEAD" => Ok(reqwest::Method::HEAD),
        "OPTIONS" => Ok(reqwest::Method::OPTIONS),
        _ => Err(VibexError::validation(
            "agent_auth_callback_method_unsupported",
            "Unsupported HTTP method for OAuth callback forwarding",
        )),
    }
}

static LOOPBACK_CALLBACK_CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();

fn loopback_callback_http_client() -> VibexResult<&'static reqwest::Client> {
    LOOPBACK_CALLBACK_CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .no_proxy()
                .timeout(CALLBACK_FORWARD_TIMEOUT)
                .build()
                .map_err(|error| error.to_string())
        })
        .as_ref()
        .map_err(|error| {
            VibexError::process(
                "agent_auth_callback_http_client_failed",
                "Failed to initialize loopback callback HTTP client",
            )
            .with_diagnostic("error", error.clone())
        })
}

async fn send_loopback_callback(
    client: &reqwest::Client,
    port: u16,
    path_and_query: &str,
    method: &reqwest::Method,
    headers: &[(String, String)],
    body: Option<&[u8]>,
) -> VibexResult<reqwest::Response> {
    let ipv4_url = format!("http://127.0.0.1:{port}{path_and_query}");
    match build_callback_request(client, &ipv4_url, port, method, headers, body)
        .send()
        .await
    {
        Ok(response) => Ok(response),
        Err(ipv4_error) if ipv4_error.is_connect() => {
            let ipv6_url = format!("http://[::1]:{port}{path_and_query}");
            build_callback_request(client, &ipv6_url, port, method, headers, body)
                .send()
                .await
                .map_err(|ipv6_error| {
                    VibexError::process(
                        "agent_auth_callback_forward_failed",
                        "Failed to reach the Agent's local OAuth callback listener on the host",
                    )
                    .with_diagnostic("port", port.to_string())
                    .with_diagnostic("ipv4Error", ipv4_error.to_string())
                    .with_diagnostic("ipv6Error", ipv6_error.to_string())
                })
        }
        Err(error) => Err(VibexError::process(
            "agent_auth_callback_forward_failed",
            "Failed to forward the OAuth callback to the Agent on the host",
        )
        .with_diagnostic("port", port.to_string())
        .with_diagnostic("error", error.to_string())),
    }
}

fn build_callback_request(
    client: &reqwest::Client,
    url: &str,
    port: u16,
    method: &reqwest::Method,
    headers: &[(String, String)],
    body: Option<&[u8]>,
) -> reqwest::RequestBuilder {
    let mut builder = client
        .request(method.clone(), url)
        .header(reqwest::header::HOST, format!("localhost:{port}"));
    for (name, value) in headers {
        if !is_allowed_forward_request_header(name) {
            continue;
        }
        if let (Ok(header_name), Ok(header_value)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(value),
        ) {
            builder = builder.header(header_name, header_value);
        }
    }
    if let Some(body) = body {
        builder = builder.body(body.to_vec());
    }
    builder
}

fn is_allowed_forward_request_header(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "accept"
            | "accept-language"
            | "content-type"
            | "cookie"
            | "origin"
            | "referer"
            | "x-requested-with"
    )
}

fn collect_safe_response_headers(headers: &reqwest::header::HeaderMap) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (name, value) in headers {
        let lowered = name.as_str().to_ascii_lowercase();
        if !matches!(
            lowered.as_str(),
            "content-type" | "location" | "cache-control" | "set-cookie" | "content-language"
        ) {
            continue;
        }
        if let Ok(text) = value.to_str() {
            out.push((lowered, text.to_string()));
        }
    }
    out
}

async fn read_bounded_response_body(mut response: reqwest::Response) -> VibexResult<Vec<u8>> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|error| {
        VibexError::process(
            "agent_auth_callback_response_read_failed",
            "Failed to read response from the Agent's local OAuth callback listener",
        )
        .with_diagnostic("error", error.to_string())
    })? {
        let remaining = MAX_CALLBACK_RESPONSE_BODY_BYTES.saturating_sub(body.len());
        if remaining == 0 {
            break;
        }
        let take = remaining.min(chunk.len());
        body.extend_from_slice(&chunk[..take]);
        if take < chunk.len() {
            break;
        }
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    #[cfg(unix)]
    use tokio::net::TcpListener;

    #[test]
    fn extracts_loopback_callback_from_oauth_redirect_uri_variants() {
        let google = Url::parse(
            "https://accounts.google.com/o/oauth2/v2/auth?client_id=abc&redirect_uri=http%3A%2F%2Flocalhost%3A51121%2Foauth-callback&response_type=code",
        )
        .unwrap();
        assert_eq!(
            extract_loopback_callback_target(&google),
            Some((51121, Some("/oauth-callback".to_string())))
        );

        let codex = Url::parse(
            "https://auth.openai.com/oauth/authorize?redirect_uri=http%3A%2F%2F127.0.0.1%3A1455%2Fauth%2Fcallback",
        )
        .unwrap();
        assert_eq!(
            extract_loopback_callback_target(&codex),
            Some((1455, Some("/auth/callback".to_string())))
        );

        let nested = Url::parse(
            "https://example.com/login?next=https%3A%2F%2Faccounts.google.com%2Fauth%3Fredirect_uri%3Dhttp%253A%252F%252F%255B%253A%253A1%255D%253A8085%252Fcb",
        )
        .unwrap();
        assert_eq!(
            extract_loopback_callback_target(&nested),
            Some((8085, Some("/cb".to_string())))
        );

        let direct_loopback = Url::parse("http://localhost:9001/start?foo=bar").unwrap();
        assert_eq!(
            extract_loopback_callback_target(&direct_loopback),
            Some((9001, Some("/start".to_string())))
        );

        let device_code = Url::parse("https://github.com/login/device").unwrap();
        assert_eq!(extract_loopback_callback_target(&device_code), None);
    }

    #[test]
    fn normalizes_callback_paths_and_blocks_ssrf() {
        let allowed = BTreeSet::from([51121]);
        assert_eq!(
            normalize_and_validate_callback_path(
                "/oauth-callback?code=abc&state=1",
                &allowed,
                Some(51121)
            )
            .unwrap(),
            (51121, "/oauth-callback?code=abc&state=1".to_string())
        );
        assert_eq!(
            normalize_and_validate_callback_path(
                "http://localhost:51121/oauth-callback?code=xyz",
                &allowed,
                Some(51121)
            )
            .unwrap(),
            (51121, "/oauth-callback?code=xyz".to_string())
        );
        assert_eq!(
            normalize_and_validate_callback_path(
                "http://127.0.0.1:51121/oauth-callback?code=xyz",
                &allowed,
                Some(51121)
            )
            .unwrap(),
            (51121, "/oauth-callback?code=xyz".to_string())
        );

        // Wrong port -> rejected
        let err = normalize_and_validate_callback_path(
            "http://localhost:9999/oauth-callback",
            &allowed,
            Some(51121),
        )
        .unwrap_err();
        assert_eq!(err.code, "agent_auth_callback_port_mismatch");

        // Non-loopback host -> rejected
        let err = normalize_and_validate_callback_path(
            "http://169.254.169.254:51121/latest/meta-data",
            &allowed,
            Some(51121),
        )
        .unwrap_err();
        assert_eq!(err.code, "agent_auth_callback_host_not_loopback");

        // Protocol-relative path -> rejected
        let err = normalize_and_validate_callback_path("//evil.example/cb", &allowed, Some(51121))
            .unwrap_err();
        assert_eq!(err.code, "agent_auth_callback_url_invalid");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn browser_shim_captures_url_and_forwards_callback_to_loopback() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server_task = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let read = socket.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..read]).to_string();
            let body = "<html><body>Login succeeded</body></html>";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            socket.write_all(resp.as_bytes()).await.unwrap();
            req
        });

        let registry = Arc::new(BrowserHandoffRegistry::new());
        let operation_id = AgentAuthenticationOperationId::new();
        let interceptor =
            BrowserLaunchInterceptor::start(operation_id.clone(), Arc::clone(&registry)).unwrap();

        let oauth_url = format!(
            "https://accounts.google.com/o/oauth2/v2/auth?redirect_uri=http%3A%2F%2Flocalhost%3A{port}%2Foauth-callback"
        );
        let browser = interceptor
            .extra_env()
            .iter()
            .find(|(k, _)| k == "BROWSER")
            .map(|(_, v)| v.clone())
            .unwrap();
        let mut cmd = tokio::process::Command::new(&browser);
        cmd.arg(&oauth_url);
        for (k, v) in interceptor.extra_env() {
            cmd.env(k, v);
        }
        let status = cmd.status().await.unwrap();
        assert!(status.success());

        let handoff = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if let Some(handoff) = registry.latest(&operation_id) {
                    return handoff;
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .expect("watcher should capture shim URL");
        assert_eq!(handoff.url, oauth_url);
        assert_eq!(handoff.callback_port, Some(port));
        assert_eq!(handoff.callback_path.as_deref(), Some("/oauth-callback"));

        let forwarded = registry
            .forward_callback(AgentAuthCallbackForwardRequest {
                operation_id: operation_id.clone(),
                method: "GET".to_string(),
                path_and_query: "/oauth-callback?code=secret_code&state=s1".to_string(),
                headers: vec![("Accept".to_string(), "text/html".to_string())],
                body_base64: None,
            })
            .await
            .unwrap();
        assert_eq!(forwarded.status, 200);
        let decoded = BASE64_STANDARD.decode(&forwarded.body_base64).unwrap();
        assert_eq!(
            String::from_utf8(decoded).unwrap(),
            "<html><body>Login succeeded</body></html>"
        );

        let received_request = server_task.await.unwrap();
        assert!(
            received_request.starts_with("GET /oauth-callback?code=secret_code&state=s1 HTTP/1.1")
        );
        assert!(
            received_request.contains(&format!("host: localhost:{port}"))
                || received_request.contains(&format!("Host: localhost:{port}"))
        );

        let temp_dir = interceptor.temp_dir.clone();
        drop(interceptor);
        assert!(registry.latest(&operation_id).is_none());
        assert!(!temp_dir.exists());
    }

    #[test]
    fn registry_deduplicates_identical_captured_urls() {
        let registry = BrowserHandoffRegistry::new();
        let operation_id = AgentAuthenticationOperationId::new();
        registry.register_operation(&operation_id);

        let url1 = "https://accounts.google.com/o/oauth2/v2/auth?client_id=abc&redirect_uri=http%3A%2F%2Flocalhost%3A51121%2Foauth-callback";
        let first = registry
            .record_captured_url(&operation_id, url1)
            .expect("first capture should succeed");
        assert_eq!(first.sequence, 1);
        assert_eq!(first.callback_port, Some(51121));

        // Re-capturing the exact same URL (e.g. from both shim and PTY output)
        // must not bump the handoff sequence or re-open the client browser.
        assert!(registry.record_captured_url(&operation_id, url1).is_none());
        assert_eq!(registry.latest(&operation_id).unwrap().sequence, 1);

        let url2 = "https://accounts.google.com/o/oauth2/v2/auth?client_id=abc&state=retry&redirect_uri=http%3A%2F%2Flocalhost%3A51122%2Foauth-callback";
        let second = registry
            .record_captured_url(&operation_id, url2)
            .expect("distinct URL should bump sequence");
        assert_eq!(second.sequence, 2);
        assert_eq!(second.callback_port, Some(51122));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn enhanced_open_and_osascript_shims_capture_urls_and_record_text_deduplicates() {
        let registry = Arc::new(BrowserHandoffRegistry::new());
        let operation_id = AgentAuthenticationOperationId::new();
        let interceptor =
            BrowserLaunchInterceptor::start(operation_id.clone(), Arc::clone(&registry)).unwrap();

        let bin_dir = interceptor.temp_dir.join("bin");
        let open_shim = bin_dir.join("open");
        let osascript_shim = bin_dir.join("osascript");

        // 1. `open -a "Google Chrome" --url=https://...`
        let url_from_open = "https://auth.openai.com/oauth/authorize?client_id=abc&redirect_uri=http%3A%2F%2F127.0.0.1%3A1455%2Fauth%2Fcallback";
        let mut open_cmd = tokio::process::Command::new(&open_shim);
        open_cmd
            .arg("-a")
            .arg("Google Chrome")
            .arg(format!("--url={url_from_open}"));
        for (k, v) in interceptor.extra_env() {
            open_cmd.env(k, v);
        }
        assert!(open_cmd.status().await.unwrap().success());

        let first = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if let Some(handoff) = registry.latest(&operation_id)
                    && handoff.url == url_from_open
                {
                    return handoff;
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .expect("open shim should capture --url=... argument");
        assert_eq!(first.callback_port, Some(1455));

        // 2. `osascript -e 'open location "https://..."'`
        let url_from_osa = "https://accounts.google.com/o/oauth2/v2/auth?client_id=xyz&redirect_uri=http%3A%2F%2Flocalhost%3A52222%2Foauth-callback";
        let mut osa_cmd = tokio::process::Command::new(&osascript_shim);
        osa_cmd
            .arg("-e")
            .arg(format!("open location \"{url_from_osa}\""));
        for (k, v) in interceptor.extra_env() {
            osa_cmd.env(k, v);
        }
        assert!(osa_cmd.status().await.unwrap().success());

        let second = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if let Some(handoff) = registry.latest(&operation_id)
                    && handoff.url == url_from_osa
                {
                    return handoff;
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .expect("osascript shim should capture open location URL");
        assert_eq!(second.callback_port, Some(52222));
        assert_eq!(second.sequence, 2);

        // 3. Layer 2 text scraper deduplicates already-captured URLs and captures new wrapped URLs.
        assert_eq!(
            interceptor.record_urls_from_text(&format!("Open in browser: {url_from_osa}")),
            0
        );
        let wrapped_text =
            "\x1b[36mVisit:\x1b[0m https://github.com/login/\ndevice?user_code=ABCD-1234";
        assert_eq!(interceptor.record_urls_from_text(wrapped_text), 1);
        let third = registry.latest(&operation_id).unwrap();
        assert_eq!(third.sequence, 3);
        assert_eq!(
            third.url,
            "https://github.com/login/device?user_code=ABCD-1234"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn macos_shell_guards_exec_wrapper_and_seatbelt_profiles_work() {
        let operation_id = AgentAuthenticationOperationId::new();
        let temp_dir = create_private_bridge_dir(&operation_id).unwrap();
        let bin_dir = temp_dir.join("bin");
        create_private_subdir(&bin_dir).unwrap();
        install_browser_shims(&bin_dir).unwrap();

        // Layer 1 macOS PATH guard: sourcing `.zprofile` restores `bin_dir` ahead of `/usr/bin`.
        let guard_env = install_macos_shell_path_guards(&temp_dir, None).unwrap();
        let zdotdir = guard_env
            .iter()
            .find(|(k, _)| k == "ZDOTDIR")
            .map(|(_, v)| PathBuf::from(v))
            .unwrap();
        let out = tokio::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(format!(
                "PATH=/usr/bin:/bin:\"{}\" ; . \"{}\" ; printf '%s' \"$PATH\"",
                bin_dir.display(),
                zdotdir.join(".zprofile").display()
            ))
            .env(VIBEX_AUTH_BROWSER_BIN_DIR_ENV, &bin_dir)
            .output()
            .await
            .unwrap();
        assert!(out.status.success());
        let restored_path = String::from_utf8_lossy(&out.stdout);
        assert!(
            restored_path.starts_with(&format!("{}:", bin_dir.display())),
            "expected bin_dir at front of PATH, got: {restored_path}"
        );

        // Layer 3 exec wrapper: restores both PATH precedence and DYLD_INSERT_LIBRARIES.
        let wrapper = install_macos_auth_exec_wrapper(&bin_dir).unwrap();
        #[cfg(vibex_has_macos_browser_shim_dylib)]
        let test_dylib = install_macos_browser_shim_dylib(&temp_dir)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        #[cfg(not(vibex_has_macos_browser_shim_dylib))]
        let test_dylib = "/tmp/fake_vibex_shim.dylib".to_string();
        let out = tokio::process::Command::new(&wrapper)
            .arg("/bin/sh")
            .arg("-c")
            .arg("printf '%s|%s' \"$PATH\" \"${DYLD_INSERT_LIBRARIES:-}\"")
            .env("PATH", "/usr/bin:/bin")
            .env_remove("DYLD_INSERT_LIBRARIES")
            .env(VIBEX_AUTH_BROWSER_BIN_DIR_ENV, &bin_dir)
            .env(VIBEX_AUTH_MACOS_DYLD_INSERT_ENV, &test_dylib)
            .output()
            .await
            .unwrap();
        assert!(
            out.status.success(),
            "exec wrapper failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let combined = String::from_utf8_lossy(&out.stdout);
        let (path_out, dyld_out) = combined.split_once('|').unwrap();
        assert!(path_out.starts_with(&format!("{}:", bin_dir.display())));
        #[cfg(target_os = "macos")]
        assert!(
            dyld_out == test_dylib || dyld_out.is_empty(),
            "expected DYLD_INSERT_LIBRARIES to be restored or stripped by SIP, got: {dyld_out}"
        );
        #[cfg(not(target_os = "macos"))]
        assert_eq!(dyld_out, test_dylib);

        // Layer 3B Seatbelt profiles: verify both primary and fallback profiles are written.
        let (primary, fallback) = install_macos_sandbox_profiles(&temp_dir).unwrap();
        let primary_text = fs::read_to_string(&primary).unwrap();
        let fallback_text = fs::read_to_string(&fallback).unwrap();
        assert!(primary_text.contains("(allow default)"));
        assert!(primary_text.contains("(deny lsopen"));
        assert!(primary_text.contains("com\\.apple\\.lsd\\."));
        assert!(primary_text.contains("\"/usr/bin/open\""));
        assert!(primary_text.contains("\"/usr/bin/osascript\""));
        assert!(!fallback_text.contains("(deny lsopen"));
        assert!(fallback_text.contains("com\\.apple\\.lsd\\."));

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn drain_capture_dir_rewrites_antigravity_1_5_32_onboarding_only_when_marked() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            for _ in 0..2 {
                if let Ok((mut stream, _)) = listener.accept().await {
                    let mut req_buf = [0u8; 512];
                    let _ = stream.read(&mut req_buf).await;
                    let _ = stream
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n\r\n")
                        .await;
                    let _ = stream.shutdown().await;
                }
            }
        });

        let raw_url = format!("http://127.0.0.1:{port}/onboarding?login=true&acpOnboarding=1");
        let rewritten_url = format!("{raw_url}&useWebSocket=false");
        let registry = BrowserHandoffRegistry::new();

        // Without the 1.5.32 marker (e.g. any other version or agent), URL stays untouched.
        let unmarked_op = AgentAuthenticationOperationId::new();
        registry.register_operation(&unmarked_op);
        let unmarked_dir = create_private_bridge_dir(&unmarked_op).unwrap();
        fs::write(unmarked_dir.join("url_1.url"), format!("{raw_url}\n")).unwrap();
        drain_capture_dir(&unmarked_dir, &unmarked_op, &registry).await;
        assert_eq!(registry.latest(&unmarked_op).unwrap().url, raw_url);
        let _ = fs::remove_dir_all(&unmarked_dir);

        // With the 1.5.32 marker, a broken /connect-websocket response rewrites the URL
        // and deduplicates against a subsequent already-rewritten capture.
        let marked_op = AgentAuthenticationOperationId::new();
        registry.register_operation(&marked_op);
        let marked_dir = create_private_bridge_dir(&marked_op).unwrap();
        fs::write(
            marked_dir.join(ANTIGRAVITY_1_5_32_ONBOARDING_WORKAROUND_MARKER),
            b"1",
        )
        .unwrap();
        fs::write(marked_dir.join("url_1.url"), format!("{raw_url}\n")).unwrap();
        fs::write(marked_dir.join("url_2.url"), format!("{rewritten_url}\n")).unwrap();
        drain_capture_dir(&marked_dir, &marked_op, &registry).await;
        let handoff = registry.latest(&marked_op).unwrap();
        assert_eq!(handoff.url, rewritten_url);
        assert_eq!(handoff.sequence, 1);
        let _ = fs::remove_dir_all(&marked_dir);

        server.abort();
    }

    #[test]
    fn loopback_callback_http_client_reuses_pooled_instance() {
        let first = loopback_callback_http_client().expect("first pooled client");
        let second = loopback_callback_http_client().expect("second pooled client");
        assert!(std::ptr::eq(first, second));
    }

    #[cfg(unix)]
    #[test]
    fn browser_and_osascript_shims_write_0600_and_refuse_dangling_symlinks() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempfile::tempdir().expect("tempdir");
        let bin_dir = dir.path().join("bin");
        create_private_subdir(&bin_dir).expect("create bin dir");
        let browser_shim = install_browser_shims(&bin_dir).expect("install shims");
        let osascript_shim = bin_dir.join("osascript");

        let cases = [
            (
                "browser",
                browser_shim,
                vec![
                    "https://accounts.example.test/oauth?state=s1&code_challenge=c1".to_string(),
                ],
                "https://accounts.example.test/oauth?state=s1&code_challenge=c1",
            ),
            (
                "osascript",
                osascript_shim,
                vec![
                    "-e".to_string(),
                    "open location \"https://accounts.example.test/oauth?state=s2&code_challenge=c2\""
                        .to_string(),
                ],
                "https://accounts.example.test/oauth?state=s2&code_challenge=c2",
            ),
        ];

        for (label, shim_path, shim_args, expected_url) in cases {
            let capture_dir = dir.path().join(format!("capture-{label}"));
            let victim_dir = dir.path().join(format!("victim-{label}"));
            create_private_subdir(&capture_dir).expect("create capture dir");
            create_private_subdir(&victim_dir).expect("create victim dir");
            let victim_tmp = victim_dir.join("tmp-target");
            let victim_dst = victim_dir.join("dst-target");

            // Use `exec` so the pre-seeded `.url_$$_0.tmp` and `url_$$_1.url`
            // dangling symlinks collide deterministically with the shim's PID.
            let mut cmd = std::process::Command::new("/bin/sh");
            cmd.arg("-c")
                .arg(
                    "umask 0022\n\
                     ln -s \"$1\" \"$3/.url_$$_0.tmp\"\n\
                     ln -s \"$2\" \"$3/url_$$_1.url\"\n\
                     shift 3\n\
                     exec \"$@\"",
                )
                .arg("vibex-shim-test")
                .arg(&victim_tmp)
                .arg(&victim_dst)
                .arg(&capture_dir)
                .arg(&shim_path)
                .args(&shim_args)
                .env(VIBEX_AUTH_BROWSER_CAPTURE_DIR_ENV, &capture_dir)
                .stdin(std::process::Stdio::null());
            let output = cmd.output().expect("execute shim");
            assert!(
                output.status.success(),
                "{label} shim failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );

            assert!(
                !victim_tmp.exists(),
                "{label} shim must not follow dangling .tmp symlink"
            );
            assert!(
                !victim_dst.exists(),
                "{label} shim must not follow dangling .url symlink"
            );

            let captured_files = fs::read_dir(&capture_dir)
                .expect("read capture dir")
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .filter(|path| {
                    path.extension().is_some_and(|ext| ext == "url")
                        && !fs::symlink_metadata(path)
                            .expect("symlink_metadata")
                            .file_type()
                            .is_symlink()
                })
                .collect::<Vec<_>>();
            assert_eq!(
                captured_files.len(),
                1,
                "{label} shim should produce exactly one regular captured .url file"
            );
            let captured = &captured_files[0];
            assert!(
                captured
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|name| name.ends_with("_2.url")),
                "{label} shim should skip slots 0 and 1, got {}",
                captured.display()
            );
            let mode = fs::metadata(captured)
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "{label} captured .url file must be mode 0600");
            assert_eq!(
                fs::read_to_string(captured)
                    .expect("read captured url")
                    .trim(),
                expected_url
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn shim_guard_and_sandbox_writers_enforce_0700_0600_and_reject_symlinks() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};

        let dir = tempfile::tempdir().expect("tempdir");
        let bin_dir = dir.path().join("bin");
        create_private_subdir(&bin_dir).expect("create bin dir");
        install_browser_shims(&bin_dir).expect("install shims");
        let wrapper = install_macos_auth_exec_wrapper(&bin_dir).expect("install exec wrapper");

        for name in UNIX_BROWSER_SHIM_NAMES
            .iter()
            .copied()
            .chain(std::iter::once("osascript"))
        {
            let mode = fs::metadata(bin_dir.join(name))
                .expect("shim metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o700, "shim {name} must have mode 0700");
        }
        assert_eq!(
            fs::metadata(&wrapper)
                .expect("wrapper metadata")
                .permissions()
                .mode()
                & 0o777,
            0o700
        );

        let victim = dir.path().join("symlink-victim");
        let blocked_script = bin_dir.join("blocked-script");
        symlink(&victim, &blocked_script).expect("create dangling script symlink");
        let err = write_executable_script(&blocked_script, "#!/bin/sh\nexit 0\n")
            .expect_err("write_executable_script must reject pre-existing symlink");
        assert_eq!(err.code, "agent_auth_browser_shim_write_failed");
        assert!(
            !victim.exists(),
            "dangling symlink target must not be created"
        );

        let guard_root = dir.path().join("guards-ok");
        create_private_subdir(&guard_root).expect("create guard_root");
        install_macos_shell_path_guards(&guard_root, None).expect("install shell guards");
        let zdotdir = guard_root.join("zdotdir");
        for name in [".zshenv", ".zprofile", ".zshrc", "bash_env.sh"] {
            let mode = fs::metadata(zdotdir.join(name))
                .expect("guard metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "shell guard {name} must have mode 0600");
        }

        let guard_blocked = dir.path().join("guards-blocked");
        let blocked_zdotdir = guard_blocked.join("zdotdir");
        create_private_subdir(&blocked_zdotdir).expect("create blocked zdotdir");
        symlink(&victim, blocked_zdotdir.join(".zshenv")).expect("create .zshenv symlink");
        let err = install_macos_shell_path_guards(&guard_blocked, None)
            .expect_err("install_macos_shell_path_guards must reject pre-existing symlink");
        assert_eq!(err.code, "agent_auth_browser_shim_write_failed");
        assert!(
            !victim.exists(),
            "shell guard symlink target must not be created"
        );

        let sb_root = dir.path().join("sb-ok");
        create_private_subdir(&sb_root).expect("create sb_root");
        let (primary, fallback) =
            install_macos_sandbox_profiles(&sb_root).expect("install sandbox profiles");
        for path in [&primary, &fallback] {
            let mode = fs::metadata(path)
                .expect("sandbox profile metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(
                mode,
                0o600,
                "Seatbelt profile {} must be 0600",
                path.display()
            );
        }

        let sb_blocked_primary = dir.path().join("sb-blocked-primary");
        create_private_subdir(&sb_blocked_primary).expect("create sb_blocked_primary");
        symlink(&victim, sb_blocked_primary.join("macos-auth-primary.sb"))
            .expect("create primary symlink");
        let err = install_macos_sandbox_profiles(&sb_blocked_primary)
            .expect_err("install_macos_sandbox_profiles must reject primary symlink");
        assert_eq!(err.code, "agent_auth_browser_shim_write_failed");
        assert!(
            !victim.exists(),
            "primary Seatbelt symlink target must not be created"
        );

        let sb_blocked_fallback = dir.path().join("sb-blocked-fallback");
        create_private_subdir(&sb_blocked_fallback).expect("create sb_blocked_fallback");
        symlink(&victim, sb_blocked_fallback.join("macos-auth-fallback.sb"))
            .expect("create fallback symlink");
        let err = install_macos_sandbox_profiles(&sb_blocked_fallback)
            .expect_err("install_macos_sandbox_profiles must reject fallback symlink");
        assert_eq!(err.code, "agent_auth_browser_shim_write_failed");
        assert!(
            !victim.exists(),
            "fallback Seatbelt symlink target must not be created"
        );
        assert!(
            !sb_blocked_fallback.join("macos-auth-primary.sb").exists(),
            "primary profile should be cleaned up when fallback profile creation fails"
        );
    }

    #[test]
    fn browser_bridge_production_code_avoids_raw_fs_write_for_shims_and_profiles() {
        let source = include_str!("agent_auth_browser_bridge.rs");
        let production = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("agent_auth_browser_bridge.rs test boundary");
        assert!(
            !production.contains("fs::write("),
            "production code must use create_new(true) private writers instead of fs::write"
        );
        assert!(production.contains("umask 077"));
        assert!(production.contains("set -C"));
        assert!(production.contains(".create_new(true)"));
    }

    #[test]
    fn bridge_temp_base_dir_prefers_tmpdir_then_home_tmp_then_fallback() {
        use std::ffi::OsString;

        let abs = |rel: &str| {
            if cfg!(windows) {
                PathBuf::from(format!(r"C:\{}", rel.replace('/', "\\")))
            } else {
                PathBuf::from(format!("/{rel}"))
            }
        };
        let fallback = abs("fallback/tmp");
        let custom_tmpdir = abs("custom/tmpdir");
        let home_alice = abs("home/alice");
        let home_alice_tmp = home_alice.join("tmp");

        assert_eq!(
            bridge_temp_base_dir_from(
                Some(custom_tmpdir.as_os_str().to_os_string()),
                Some(home_alice.as_os_str().to_os_string()),
                fallback.clone(),
            ),
            custom_tmpdir
        );
        assert_eq!(
            bridge_temp_base_dir_from(
                Some(OsString::from("   ")),
                Some(home_alice.as_os_str().to_os_string()),
                fallback.clone(),
            ),
            home_alice_tmp
        );
        assert_eq!(
            bridge_temp_base_dir_from(
                Some(OsString::from("relative/tmp")),
                Some(home_alice.as_os_str().to_os_string()),
                fallback.clone(),
            ),
            home_alice_tmp
        );
        assert_eq!(
            bridge_temp_base_dir_from(None, None, fallback.clone()),
            fallback
        );
    }

    #[test]
    fn create_private_subdir_enforces_0700_and_rejects_symlinks_and_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let created = dir.path().join("nested").join("private-dir");
        create_private_subdir(&created).expect("create private subdir");
        assert!(created.is_dir());

        #[cfg(unix)]
        {
            use std::os::unix::fs::{PermissionsExt as _, symlink};

            assert_eq!(
                fs::metadata(&created).unwrap().permissions().mode() & 0o777,
                0o700
            );

            // Symlink to an existing directory must be rejected without modifying target mode.
            let target_dir = dir.path().join("outside-target");
            fs::create_dir(&target_dir).unwrap();
            fs::set_permissions(&target_dir, fs::Permissions::from_mode(0o755)).unwrap();
            let dir_link = dir.path().join("symlink-dir");
            symlink(&target_dir, &dir_link).unwrap();
            let err =
                create_private_subdir(&dir_link).expect_err("symlink directory must be rejected");
            assert_eq!(err.code, "agent_auth_browser_bridge_dir_failed");
            assert_eq!(
                fs::metadata(&target_dir).unwrap().permissions().mode() & 0o777,
                0o755
            );

            // Dangling symlink must be rejected without creating its target.
            let missing_target = dir.path().join("never-created");
            let dangling_link = dir.path().join("dangling-link");
            symlink(&missing_target, &dangling_link).unwrap();
            let err = create_private_subdir(&dangling_link)
                .expect_err("dangling symlink must be rejected");
            assert_eq!(err.code, "agent_auth_browser_bridge_dir_failed");
            assert!(!missing_target.exists());
        }

        // Pre-existing regular file must be rejected.
        let file_path = dir.path().join("regular-file");
        fs::write(&file_path, b"data").unwrap();
        let err = create_private_subdir(&file_path).expect_err("regular file must be rejected");
        assert_eq!(err.code, "agent_auth_browser_bridge_dir_failed");
    }

    #[tokio::test]
    async fn browser_handoff_registry_recovers_from_poisoned_entries_mutex() {
        let registry = Arc::new(BrowserHandoffRegistry::new());
        let op_id = AgentAuthenticationOperationId::new();
        registry.register_operation(&op_id);

        let _ = std::thread::spawn({
            let registry = Arc::clone(&registry);
            move || {
                let _guard = registry.entries.lock().unwrap();
                panic!("intentional entries poison");
            }
        })
        .join();
        assert!(registry.entries.is_poisoned());

        let captured = registry
            .record_captured_url(
                &op_id,
                "https://auth.example.com/authorize?redirect_uri=http%3A%2F%2F127.0.0.1%3A43210%2Fcallback",
            )
            .expect("record_captured_url must recover from poisoned entries mutex");
        assert_eq!(captured.callback_port, Some(43210));
        assert_eq!(
            registry.latest(&op_id).map(|h| h.sequence),
            Some(captured.sequence)
        );

        let op2 = AgentAuthenticationOperationId::new();
        registry.register_operation(&op2);
        registry.remove_operation(&op_id);
        assert!(registry.latest(&op_id).is_none());

        // forward_callback on inactive operation returns operation_inactive rather than poisoned error.
        let err = registry
            .forward_callback(AgentAuthCallbackForwardRequest {
                operation_id: op_id,
                path_and_query: "/callback?code=ok".to_string(),
                method: "GET".to_string(),
                headers: Vec::new(),
                body_base64: None,
            })
            .await
            .expect_err("removed op should be inactive");
        assert_eq!(err.code, "agent_auth_callback_operation_inactive");
    }

    #[tokio::test]
    async fn oauth_capture_reader_rejects_symlinks_directories_and_oversize_files() {
        let dir = tempfile::tempdir().unwrap();
        let capture_dir = dir.path().join("capture");
        fs::create_dir_all(&capture_dir).unwrap();

        // Valid regular capture file.
        let valid_file = capture_dir.join("01_valid.url");
        fs::write(&valid_file, "https://auth.example.com/ok\n").unwrap();

        // Directory with .url extension.
        let dir_entry = capture_dir.join("02_dir.url");
        fs::create_dir_all(&dir_entry).unwrap();

        // Oversize capture file (> MAX_OAUTH_CAPTURE_FILE_BYTES).
        let oversize_file = capture_dir.join("03_oversize.url");
        let mut huge = String::from("https://auth.example.com/huge?");
        huge.push_str(&"a".repeat(MAX_OAUTH_CAPTURE_FILE_BYTES + 32));
        fs::write(&oversize_file, huge).unwrap();
        assert!(read_oauth_capture_file(&oversize_file).is_none());

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let outside = dir.path().join("secret.url");
            fs::write(&outside, "https://auth.example.com/symlink-secret\n").unwrap();
            let link = capture_dir.join("04_link.url");
            symlink(&outside, &link).unwrap();
            assert!(
                read_oauth_capture_file(&link).is_none(),
                "symlinked OAuth capture file must be rejected via O_NOFOLLOW"
            );
        }

        let registry = BrowserHandoffRegistry::new();
        let op_id = AgentAuthenticationOperationId::new();
        registry.register_operation(&op_id);
        drain_capture_dir(&capture_dir, &op_id, &registry).await;

        let latest = registry
            .latest(&op_id)
            .expect("valid regular capture file should be ingested");
        assert_eq!(latest.url, "https://auth.example.com/ok");
        assert_eq!(latest.sequence, 1);
    }

    #[cfg(unix)]
    #[test]
    fn bounded_status_probe_succeeds_rejects_nonzero_and_kills_hung_child() {
        let mut ok_cmd = std::process::Command::new("/bin/sh");
        ok_cmd.args(["-c", "exit 0"]);
        assert!(run_bounded_status_probe(
            ok_cmd,
            MACOS_SANDBOX_PROBE_TIMEOUT
        ));

        let mut fail_cmd = std::process::Command::new("/bin/sh");
        fail_cmd.args(["-c", "exit 1"]);
        assert!(!run_bounded_status_probe(
            fail_cmd,
            MACOS_SANDBOX_PROBE_TIMEOUT
        ));

        let mut hung_cmd = std::process::Command::new("/bin/sh");
        hung_cmd.args(["-c", "sleep 30"]);
        let started = std::time::Instant::now();
        assert!(!run_bounded_status_probe(
            hung_cmd,
            Duration::from_millis(150)
        ));
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "hung status probe must be killed and reaped promptly: {:?}",
            started.elapsed()
        );
    }
}
