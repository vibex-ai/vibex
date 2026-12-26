//! Sandboxed `nsh(js)` QuickJS execution quotas, capability intersection
//! (`ManifestCapabilities ∩ UserApprovedGrants ∩ HostPolicyCeiling`), safe
//! bundle construction, workspace path confinement, and outbound URL phishing
//! validation.
//!
//! Strictly governed by `docs/specs/runtime/plugins.md` §5.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::net::IpAddr;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use nsh_core::access::Capabilities as NshCapabilities;
use nsh_core::element::description::SetDescription;
use nsh_engine::{BYTECODE_VERSION, Bundle, Chunk, Limits, Policy};
use serde_json::{Value, json};
use url::Url;
use vibex_config_switch::PluginBytecodeCache;
use vibex_core::{
    PLUGIN_VIRTUAL_SHIM_VERSION, PluginHttpRule, PluginId, PluginManifest, PluginSourceKind,
    PluginUiShimProfile, VibexError, VibexResult, is_cloud_metadata_host,
    is_safe_plugin_relative_path, is_valid_plugin_private_host_pattern, plugin_virtual_shim_chunks,
};

/// Default per-instance QuickJS heap ceiling (64 MiB).
pub const PLUGIN_SANDBOX_MEMORY_BYTES: usize = 64 * 1024 * 1024;
/// Default QuickJS call stack ceiling (2 MiB).
pub const PLUGIN_SANDBOX_STACK_BYTES: usize = 2 * 1024 * 1024;
/// Default module load time budget (2,000 ms).
pub const PLUGIN_SANDBOX_LOAD_BUDGET: Duration = Duration::from_millis(2_000);
/// Default per-turn UI event / timer execution budget (250 ms).
pub const PLUGIN_SANDBOX_CALL_BUDGET: Duration = Duration::from_millis(250);
/// Maximum retained native view nodes per mounted plugin surface.
pub const PLUGIN_SANDBOX_MAX_NODES: usize = 4_000;
/// Maximum commit batch op values per turn.
pub const PLUGIN_SANDBOX_MAX_OP_VALUES: usize = 32_768;
/// Maximum canvas draw ops per frame.
pub const PLUGIN_SANDBOX_MAX_CANVAS_OPS: usize = 16_384;
/// Hard desktop ceiling on simultaneously open floating windows per plugin.
pub const PLUGIN_DEFAULT_MAX_FLOATING_WINDOWS: u8 = 2;
/// Maximum file read/write size exposed over `@vibex/api` workspace RPCs.
pub const PLUGIN_WORKSPACE_FILE_MAX_BYTES: usize = 2 * 1024 * 1024;

/// Canonical list of all `@vibex/api` `HostChannel` RPC method names.
pub const ALL_VIBEX_HOST_METHODS: &[&str] = &[
    // Host environment, capability negotiation & own settings (always-allowed read-only)
    "vibex.app.capabilities",
    "vibex.app.locale",
    "vibex.app.settings",
    // Workspace
    "vibex.workspace.listWorkspaces",
    "vibex.workspace.activeWorkspace",
    "vibex.workspace.listFiles",
    "vibex.workspace.readFile",
    "vibex.workspace.writeFile",
    "vibex.workspace.openFileAt",
    // Git & Forge
    "vibex.git.status",
    "vibex.git.diff",
    "vibex.git.branches",
    "vibex.git.log",
    "vibex.git.stage",
    "vibex.git.commit",
    "vibex.git.forge.summary",
    // Agent & Bot
    "vibex.agent.activeSession",
    "vibex.agent.usageSnapshot",
    "vibex.agent.helperAi.complete",
    "vibex.agent.sendMessage",
    "vibex.agent.postCard",
    "vibex.agent.subscribeTimeline",
    "vibex.agent.tools.respond",
    "vibex.bot.activeSession",
    "vibex.bot.usageSnapshot",
    "vibex.bot.helperAi.complete",
    "vibex.bot.sendMessage",
    "vibex.bot.postCard",
    "vibex.bot.subscribeTimeline",
    // UI
    "vibex.ui.toast",
    "vibex.ui.confirm",
    "vibex.ui.openSlot",
    "vibex.ui.closeSlot",
    "vibex.ui.openWindow",
    "vibex.ui.setStatusBadge",
    "vibex.ui.registerCommand",
    // Theme
    "vibex.theme.current",
    "vibex.theme.applyPreview",
    "vibex.theme.clearPreview",
    "vibex.theme.registerRuntimeVariant",
    // Storage, Secrets, Host-Signed HTTP & OAuth
    "vibex.storage.kv.get",
    "vibex.storage.kv.set",
    "vibex.storage.kv.delete",
    "vibex.storage.kv.list",
    "vibex.secrets.has",
    "vibex.secrets.requestSet",
    "vibex.http.request",
    "vibex.auth.status",
    "vibex.auth.connect",
    "vibex.auth.disconnect",
    // MCP
    "vibex.mcp.status",
    "vibex.mcp.listOwnTools",
    "vibex.mcp.callOwnTool",
];

/// Returns the authoritative QuickJS resource limits from
/// `docs/specs/runtime/plugins.md` §5.1.
pub fn plugin_sandbox_limits() -> Limits {
    Limits {
        memory_bytes: PLUGIN_SANDBOX_MEMORY_BYTES,
        stack_bytes: PLUGIN_SANDBOX_STACK_BYTES,
        load_budget: PLUGIN_SANDBOX_LOAD_BUDGET,
        call_budget: PLUGIN_SANDBOX_CALL_BUDGET,
        max_op_values: PLUGIN_SANDBOX_MAX_OP_VALUES,
        max_canvas_ops: PLUGIN_SANDBOX_MAX_CANVAS_OPS,
        max_nodes: PLUGIN_SANDBOX_MAX_NODES,
    }
}

/// Host-enforced policy ceiling applied as the third term of
/// `EffectiveGrant = ManifestCapabilities ∩ UserApprovedGrants ∩ HostPolicyCeiling`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostPolicyCeiling {
    pub allow_local_dev_network: bool,
    pub max_floating_windows: u8,
    pub allow_workspace_write: bool,
    pub allow_git_write: bool,
    pub allow_agent_send: bool,
    pub allow_helper_ai: bool,
    pub allow_theme_control: bool,
    pub denied_capabilities: BTreeSet<String>,
}

impl Default for HostPolicyCeiling {
    fn default() -> Self {
        Self {
            allow_local_dev_network: false,
            max_floating_windows: PLUGIN_DEFAULT_MAX_FLOATING_WINDOWS,
            allow_workspace_write: true,
            allow_git_write: true,
            allow_agent_send: true,
            allow_helper_ai: true,
            allow_theme_control: true,
            denied_capabilities: BTreeSet::new(),
        }
    }
}

/// Effective runtime permissions derived from the strict intersection of
/// manifest declarations, user approvals, and host policy ceilings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectivePluginGrants {
    pub granted_keys: BTreeSet<String>,
    pub allowed_host_rpcs: BTreeSet<String>,
    pub allowed_http_hosts: Vec<String>,
    pub allowed_http_rules: Vec<PluginHttpRule>,
    pub allowed_private_hosts: Vec<String>,
    pub allow_insecure_private_http: bool,
    pub allowed_sockets: Vec<String>,
    pub allowed_open_url_schemes: Vec<String>,
    pub max_windows: u8,
    pub clipboard: bool,
    pub notifications: bool,
    pub has_own_mcp_servers: bool,
}

impl EffectivePluginGrants {
    /// Computes `ManifestCapabilities ∩ UserApprovedGrants ∩ HostPolicyCeiling`.
    ///
    /// Anything not declared in `manifest.capabilities`, not explicitly granted
    /// in `user_grants`, or blocked by `ceiling` is denied closed.
    pub fn compute(
        manifest: &PluginManifest,
        user_grants: &BTreeMap<String, bool>,
        source_kind: PluginSourceKind,
        ceiling: &HostPolicyCeiling,
    ) -> Self {
        let is_local_dev = matches!(
            source_kind,
            PluginSourceKind::LocalDirectory | PluginSourceKind::AiAuthored
        );
        let allow_private_net = is_local_dev && ceiling.allow_local_dev_network;

        let declared = manifest.capabilities.canonical_keys();
        let mut granted_keys = BTreeSet::new();
        for key in declared {
            if ceiling.denied_capabilities.contains(&key) {
                continue;
            }
            if !user_grants.get(&key).copied().unwrap_or(false) {
                continue;
            }
            if key == "workspace.write" && !ceiling.allow_workspace_write {
                continue;
            }
            if key == "git.write" && !ceiling.allow_git_write {
                continue;
            }
            if key == "agent.send" && !ceiling.allow_agent_send {
                continue;
            }
            if key == "agent.helper_ai" && !ceiling.allow_helper_ai {
                continue;
            }
            if key == "theme.control" && !ceiling.allow_theme_control {
                continue;
            }
            granted_keys.insert(key);
        }

        let has_key = |k: &str| granted_keys.contains(k);

        let mut allowed_host_rpcs = BTreeSet::new();
        // Zero-privilege host environment metadata, capability negotiation, and
        // the plugin's own non-secret settings are always readable so every UI
        // plugin can feature-detect, localize cleanly, and honor settingsSchema.
        allowed_host_rpcs.insert("vibex.app.capabilities".to_owned());
        allowed_host_rpcs.insert("vibex.app.locale".to_owned());
        allowed_host_rpcs.insert("vibex.app.settings".to_owned());
        if has_key("workspace.read") {
            for method in [
                "vibex.workspace.listWorkspaces",
                "vibex.workspace.activeWorkspace",
                "vibex.workspace.listFiles",
                "vibex.workspace.readFile",
                "vibex.workspace.openFileAt",
            ] {
                allowed_host_rpcs.insert(method.to_owned());
            }
        }
        if has_key("workspace.write") {
            allowed_host_rpcs.insert("vibex.workspace.writeFile".to_owned());
        }
        if has_key("git.read") {
            for method in [
                "vibex.git.status",
                "vibex.git.diff",
                "vibex.git.branches",
                "vibex.git.log",
            ] {
                allowed_host_rpcs.insert(method.to_owned());
            }
        }
        if has_key("git.write") {
            allowed_host_rpcs.insert("vibex.git.stage".to_owned());
            allowed_host_rpcs.insert("vibex.git.commit".to_owned());
        }
        if has_key("forge.read") {
            allowed_host_rpcs.insert("vibex.git.forge.summary".to_owned());
        }
        if has_key("agent.read") {
            for method in [
                "vibex.agent.activeSession",
                "vibex.agent.usageSnapshot",
                "vibex.agent.subscribeTimeline",
                "vibex.bot.activeSession",
                "vibex.bot.usageSnapshot",
                "vibex.bot.subscribeTimeline",
            ] {
                allowed_host_rpcs.insert(method.to_owned());
            }
        }
        if has_key("agent.send") && ceiling.allow_agent_send {
            for method in [
                "vibex.agent.sendMessage",
                "vibex.agent.postCard",
                "vibex.bot.sendMessage",
                "vibex.bot.postCard",
            ] {
                allowed_host_rpcs.insert(method.to_owned());
            }
        }
        if has_key("agent.helper_ai") && ceiling.allow_helper_ai {
            allowed_host_rpcs.insert("vibex.agent.helperAi.complete".to_owned());
            allowed_host_rpcs.insert("vibex.bot.helperAi.complete".to_owned());
        }
        if !manifest.contributes.agent_tools.is_empty() {
            allowed_host_rpcs.insert("vibex.agent.tools.respond".to_owned());
        }
        if has_key("notifications") {
            allowed_host_rpcs.insert("vibex.ui.toast".to_owned());
            allowed_host_rpcs.insert("vibex.ui.confirm".to_owned());
            allowed_host_rpcs.insert("vibex.ui.setStatusBadge".to_owned());
        }
        if !manifest.contributes.views.is_empty() {
            // A plugin may ask the host to open/close its own declared slots,
            // prompt the user for confirmation, or register commands.
            allowed_host_rpcs.insert("vibex.ui.confirm".to_owned());
            allowed_host_rpcs.insert("vibex.ui.openSlot".to_owned());
            allowed_host_rpcs.insert("vibex.ui.closeSlot".to_owned());
            allowed_host_rpcs.insert("vibex.ui.registerCommand".to_owned());
        }
        let max_windows = manifest
            .capabilities
            .windows
            .as_ref()
            .filter(|w| w.max_count > 0 && has_key(&format!("windows.max:{}", w.max_count)))
            .map(|w| w.max_count.min(ceiling.max_floating_windows))
            .unwrap_or(0);
        if max_windows > 0 {
            allowed_host_rpcs.insert("vibex.ui.openWindow".to_owned());
        }
        if has_key("theme.read") || has_key("theme.provide") || has_key("theme.control") {
            allowed_host_rpcs.insert("vibex.theme.current".to_owned());
        }
        if has_key("theme.provide") || has_key("theme.control") {
            allowed_host_rpcs.insert("vibex.theme.applyPreview".to_owned());
            allowed_host_rpcs.insert("vibex.theme.clearPreview".to_owned());
            allowed_host_rpcs.insert("vibex.theme.registerRuntimeVariant".to_owned());
        }
        if has_key("storage") {
            for method in [
                "vibex.storage.kv.get",
                "vibex.storage.kv.set",
                "vibex.storage.kv.delete",
                "vibex.storage.kv.list",
            ] {
                allowed_host_rpcs.insert(method.to_owned());
            }
        }
        // `vibex.secrets.has` only returns a boolean configured/missing status
        // and never returns plaintext secret material.
        let declares_settings = manifest.contributes.settings_schema.is_some();
        if declares_settings || has_key("storage") {
            allowed_host_rpcs.insert("vibex.secrets.has".to_owned());
            allowed_host_rpcs.insert("vibex.secrets.requestSet".to_owned());
        }
        if manifest.contributes.oauth.is_some() {
            allowed_host_rpcs.insert("vibex.auth.status".to_owned());
            allowed_host_rpcs.insert("vibex.auth.connect".to_owned());
            allowed_host_rpcs.insert("vibex.auth.disconnect".to_owned());
        } else if declares_settings {
            allowed_host_rpcs.insert("vibex.auth.status".to_owned());
        }
        let has_own_mcp_servers = !manifest.contributes.mcp_servers.is_empty();
        if has_own_mcp_servers {
            allowed_host_rpcs.insert("vibex.mcp.status".to_owned());
            allowed_host_rpcs.insert("vibex.mcp.listOwnTools".to_owned());
            allowed_host_rpcs.insert("vibex.mcp.callOwnTool".to_owned());
        }

        let mut allowed_http_hosts = Vec::new();
        for host in &manifest.capabilities.network.hosts {
            let trimmed = host.trim().to_ascii_lowercase();
            let key = format!("network.host:{trimmed}");
            if has_key(&key) && (allow_private_net || !is_private_host_pattern(&trimmed)) {
                allowed_http_hosts.push(trimmed);
            }
        }
        allowed_http_hosts.sort();
        allowed_http_hosts.dedup();

        let mut allowed_http_rules = Vec::new();
        for rule in &manifest.capabilities.network.http {
            let host = rule.host.trim().to_ascii_lowercase();
            let mut methods: Vec<String> = rule
                .methods
                .iter()
                .map(|m| m.trim().to_ascii_uppercase())
                .collect();
            methods.sort();
            methods.dedup();
            let mut prefixes: Vec<String> = rule
                .path_prefixes
                .iter()
                .map(|p| p.trim().to_owned())
                .collect();
            prefixes.sort();
            prefixes.dedup();
            let key = format!(
                "network.http:{host}:[{}]:[{}]",
                methods.join(","),
                prefixes.join(",")
            );
            if has_key(&key) && (allow_private_net || !is_private_host_pattern(&host)) {
                allowed_http_rules.push(PluginHttpRule {
                    host,
                    methods,
                    path_prefixes: prefixes,
                });
            }
        }
        let mut allowed_private_hosts = Vec::new();
        for private_pat in &manifest.capabilities.network.private_hosts {
            let trimmed = private_pat.trim();
            let key = format!("network.private_host:{}", trimmed.to_ascii_lowercase());
            if has_key(&key)
                && is_valid_plugin_private_host_pattern(trimmed)
                && !is_cloud_metadata_host(trimmed)
            {
                allowed_private_hosts.push(trimmed.to_owned());
            }
        }
        allowed_private_hosts.sort();
        allowed_private_hosts.dedup();
        let allow_insecure_private_http = manifest.capabilities.network.allow_insecure_http
            && !allowed_private_hosts.is_empty()
            && has_key("network.private_http_insecure");

        if !allowed_http_hosts.is_empty()
            || !allowed_http_rules.is_empty()
            || !allowed_private_hosts.is_empty()
        {
            allowed_host_rpcs.insert("vibex.http.request".to_owned());
        }

        let mut allowed_sockets = Vec::new();
        for socket in &manifest.capabilities.network.sockets {
            let trimmed = socket.trim().to_ascii_lowercase();
            let key = format!("network.socket:{trimmed}");
            let host_part = trimmed
                .rsplit_once(':')
                .map(|(h, _)| h)
                .unwrap_or(trimmed.as_str());
            if has_key(&key) && (allow_private_net || !is_private_host_pattern(host_part)) {
                allowed_sockets.push(trimmed);
            }
        }
        allowed_sockets.sort();
        allowed_sockets.dedup();

        let mut allowed_open_url_schemes = Vec::new();
        if let Some(open_url) = &manifest.capabilities.open_url {
            for scheme in &open_url.schemes {
                let s = scheme.trim().to_ascii_lowercase();
                if is_safe_open_url_scheme(&s) && has_key(&format!("open_url.scheme:{s}")) {
                    allowed_open_url_schemes.push(s);
                }
            }
        }
        allowed_open_url_schemes.sort();
        allowed_open_url_schemes.dedup();

        Self {
            clipboard: has_key("clipboard"),
            notifications: has_key("notifications"),
            max_windows,
            allowed_host_rpcs,
            allowed_http_hosts,
            allowed_http_rules,
            allowed_private_hosts,
            allow_insecure_private_http,
            allowed_sockets,
            allowed_open_url_schemes,
            has_own_mcp_servers,
            granted_keys,
        }
    }

    /// Returns `true` when `method` is permitted under the active grant
    /// intersection.
    pub fn has_rpc(&self, method: &str) -> bool {
        self.allowed_host_rpcs.contains(method)
    }

    /// Serializes the effective intersection into an `nsh` `capabilities.json`
    /// object. Filesystem (`fs`), process (`process`), `webview`, `application`,
    /// `homeDir`, and `statusBar` are omitted unconditionally so NSH denies
    /// them closed inside the VM.
    pub fn to_nsh_capabilities_json(&self) -> String {
        let mut root = serde_json::Map::new();

        let host_list: Vec<Value> = self
            .allowed_host_rpcs
            .iter()
            .map(|m| Value::String(m.clone()))
            .collect();
        root.insert("host".to_owned(), Value::Array(host_list));

        let mut network = serde_json::Map::new();
        if !self.allowed_http_hosts.is_empty() {
            network.insert("hosts".to_owned(), json!(self.allowed_http_hosts));
        }
        if !self.allowed_http_rules.is_empty() {
            let rules: Vec<Value> = self
                .allowed_http_rules
                .iter()
                .map(|r| {
                    let mut obj = serde_json::Map::new();
                    obj.insert("host".to_owned(), Value::String(r.host.clone()));
                    if !r.methods.is_empty() {
                        obj.insert("methods".to_owned(), json!(r.methods));
                    }
                    if !r.path_prefixes.is_empty() {
                        obj.insert("pathPrefixes".to_owned(), json!(r.path_prefixes));
                    }
                    Value::Object(obj)
                })
                .collect();
            network.insert("http".to_owned(), Value::Array(rules));
        }
        if !self.allowed_sockets.is_empty() {
            network.insert("sockets".to_owned(), json!(self.allowed_sockets));
        }
        if !network.is_empty() {
            root.insert("network".to_owned(), Value::Object(network));
        }

        if !self.allowed_open_url_schemes.is_empty() {
            root.insert(
                "openUrl".to_owned(),
                json!({ "schemes": self.allowed_open_url_schemes }),
            );
        }
        if self.clipboard {
            root.insert("clipboard".to_owned(), Value::Bool(true));
        }
        if self.notifications {
            root.insert("notifications".to_owned(), Value::Bool(true));
        }
        if self.max_windows > 0 {
            root.insert(
                "windows".to_owned(),
                json!({ "maxCount": self.max_windows }),
            );
        }

        Value::Object(root).to_string()
    }

    /// Parses the serialized capability intersection into NSH's typed
    /// [`NshCapabilities`].
    pub fn to_nsh_capabilities(&self) -> VibexResult<NshCapabilities> {
        let json_str = self.to_nsh_capabilities_json();
        nsh_engine::parse_capabilities(&json_str).map_err(|err| {
            VibexError::validation(
                "plugin_capabilities_invalid",
                format!("failed to compile plugin capabilities: {err}"),
            )
        })
    }
}

fn desktop_ui_set_description() -> &'static SetDescription {
    static DESC: OnceLock<SetDescription> = OnceLock::new();
    DESC.get_or_init(|| (&nsh_base::registry()).into())
}

/// Builds a hardened, capability-confined [`nsh_engine::Bundle`] from hydrated
/// UI bundle bytes with host-injected `@vibex/api` and `@vibex/ui` virtual
/// module shims (headless profile, no disk cache).
pub fn build_sandboxed_bundle(
    plugin_id: &PluginId,
    entry_path: &str,
    bundle_bytes: &[u8],
    grants: &EffectivePluginGrants,
    harden: bool,
) -> VibexResult<Bundle> {
    build_sandboxed_bundle_for_surface(
        plugin_id,
        entry_path,
        bundle_bytes,
        grants,
        harden,
        PluginUiShimProfile::Headless,
        None,
    )
}

/// Builds a hardened, capability-confined [`nsh_engine::Bundle`] from hydrated
/// UTF-8 JS source bytes with host-injected `@vibex/api` / `@vibex/ui` virtual
/// module shims and optional host-local HMAC-authenticated AOT QuickJS
/// bytecode caching keyed by [`nsh_engine::BYTECODE_VERSION`].
///
/// Raw unsigned QuickJS bytecode (`.nshc`) in plugin packages is refused
/// unconditionally because QuickJS does not validate untrusted bytecode; only
/// bytecode freshly compiled by this host (or HMAC-verified against the
/// host-private `.cache-key` for the exact current `BYTECODE_VERSION`) is
/// passed to `Bundle::bytecode`. Any compilation or cache I/O failure falls
/// back cleanly to `Bundle::source` + source virtual module chunks.
pub fn build_sandboxed_bundle_for_surface(
    plugin_id: &PluginId,
    entry_path: &str,
    bundle_bytes: &[u8],
    grants: &EffectivePluginGrants,
    harden: bool,
    profile: PluginUiShimProfile,
    home_dir: Option<&Path>,
) -> VibexResult<Bundle> {
    if !is_safe_plugin_relative_path(entry_path) {
        return Err(VibexError::validation(
            "plugin_manifest_entry_path_invalid",
            format!("plugin UI entry `{entry_path}` is not a safe relative path"),
        ));
    }
    if entry_path.ends_with(".nshc") {
        return Err(VibexError::permission(
            "plugin_integrity_failed",
            "unsigned raw QuickJS bytecode (.nshc) is refused; ship a JS bundle (.js)",
        ));
    }
    let raw_source = String::from_utf8(bundle_bytes.to_vec()).map_err(|err| {
        VibexError::validation(
            "plugin_bundle_invalid_utf8",
            format!("plugin JS bundle `{entry_path}` is not valid UTF-8: {err}"),
        )
    })?;
    let source = raw_source
        .strip_prefix('\u{feff}')
        .unwrap_or(&raw_source)
        .to_owned();
    if source.trim().is_empty() {
        return Err(VibexError::validation(
            "plugin_bundle_empty",
            format!("plugin JS bundle `{entry_path}` is empty"),
        ));
    }
    let caps = grants.to_nsh_capabilities()?;
    let mut policy = if harden {
        Policy::default()
    } else {
        Policy::development()
    };
    policy.declared = Some(caps.clone());
    policy.granted = Some(caps);

    let app_id = format!("vibex.plugin.{}", plugin_id.as_str());
    let shims = plugin_virtual_shim_chunks(profile);

    if let Some(home) = home_dir {
        let strip = if harden {
            nsh_js::Strip::Source
        } else {
            nsh_js::Strip::Nothing
        };
        let profile_tag = format!(
            "{}:{}",
            profile.cache_profile_tag(),
            if harden { "rel" } else { "dev" }
        );
        let cache = PluginBytecodeCache::for_home(home);
        if let Ok(compiled) = cache.get_or_compile(
            BYTECODE_VERSION,
            &profile_tag,
            PLUGIN_VIRTUAL_SHIM_VERSION,
            shims,
            &source,
            || compile_entry_and_shims_to_bytecode(&source, shims, profile, strip),
        ) {
            let runtime_chunks: Vec<Chunk> = compiled
                .shim_chunks
                .into_iter()
                // SAFETY: Bytecode was either freshly compiled by this process's
                // `nsh_js::compile_chunk_bytecode` or verified with constant-time
                // HMAC-SHA256 using the host-private `.cache-key` bound to the
                // exact current `BYTECODE_VERSION`, shim sources, and JS source.
                .map(|(id, bytes)| unsafe { Chunk::bytecode(id, bytes) })
                .collect();
            // SAFETY: Same host-authenticated `BYTECODE_VERSION` invariant.
            return Ok(unsafe { Bundle::bytecode(compiled.entry_bytecode) }
                .with_chunks(runtime_chunks)
                .with_app_id(Some(&app_id))
                .with_policy(policy));
        }
    }

    let source_chunks: Vec<Chunk> = shims
        .iter()
        .map(|&(id, code)| Chunk::source(id, code.to_owned()))
        .collect();
    Ok(Bundle::source(source)
        .with_chunks(source_chunks)
        .with_app_id(Some(&app_id))
        .with_policy(policy))
}

type CompiledEntryAndShims = (Vec<u8>, Vec<(String, Vec<u8>)>);

fn compile_entry_and_shims_to_bytecode(
    source: &str,
    shims: &[(&str, &str)],
    profile: PluginUiShimProfile,
    strip: nsh_js::Strip,
) -> Result<CompiledEntryAndShims, String> {
    let ui_sets: Vec<SetDescription> = match profile {
        PluginUiShimProfile::Desktop => vec![desktop_ui_set_description().clone()],
        PluginUiShimProfile::Headless => Vec::new(),
    };
    let mut compile_list: Vec<(&str, &str)> = Vec::with_capacity(shims.len() + 1);
    compile_list.push((nsh_js::BUNDLE_NAME, source));
    compile_list.extend_from_slice(shims);
    let mut compiled = nsh_js::compile_chunk_bytecode(source, &compile_list, strip, &ui_sets)
        .map_err(|err| err.message)?;
    if compiled.len() != shims.len() + 1 {
        return Err(format!(
            "unexpected compiled chunk count: got {}, expected {}",
            compiled.len(),
            shims.len() + 1
        ));
    }
    let entry_bytecode = compiled.remove(0);
    let shim_chunks = shims
        .iter()
        .zip(compiled)
        .map(|(&(id, _), bytes)| (id.to_owned(), bytes))
        .collect();
    Ok((entry_bytecode, shim_chunks))
}

/// Parsed, verified outbound URL ready for host phishing confirmation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedOutboundUrl {
    pub display_url: String,
    pub scheme: String,
    pub ascii_host: String,
}

/// Enforces `docs/specs/runtime/plugins.md` §5.5 outbound URL phishing guards:
/// - Rejects control characters and embedded `username:password@` userinfo.
/// - Requires the URL's scheme to be both safe and present in `allowed_schemes`.
/// - Extracts the ASCII punycode host for explicit display in the host
///   confirmation dialog so IDN homographs are exposed.
pub fn inspect_plugin_outbound_url(
    raw_url: &str,
    allowed_schemes: &[String],
) -> VibexResult<VerifiedOutboundUrl> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return Err(VibexError::validation(
            "plugin_url_rejected",
            "outbound URL is empty or contains control characters",
        ));
    }
    let parsed = Url::parse(trimmed).map_err(|err| {
        VibexError::validation(
            "plugin_url_rejected",
            format!("outbound URL is malformed: {err}"),
        )
    })?;
    let scheme = parsed.scheme().to_ascii_lowercase();
    if !is_safe_open_url_scheme(&scheme)
        || !allowed_schemes
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(&scheme))
    {
        return Err(VibexError::permission(
            "plugin_url_rejected",
            format!("outbound URL scheme `{scheme}` is not permitted for this plugin"),
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(VibexError::validation(
            "plugin_url_rejected",
            "outbound URLs with embedded userinfo credentials are rejected",
        ));
    }
    let ascii_host = match scheme.as_str() {
        "http" | "https" => {
            let host = parsed.host_str().ok_or_else(|| {
                VibexError::validation("plugin_url_rejected", "outbound HTTP(S) URL lacks a host")
            })?;
            host.to_owned()
        }
        _ => parsed.host_str().unwrap_or_default().to_owned(),
    };
    Ok(VerifiedOutboundUrl {
        display_url: parsed.as_str().to_owned(),
        scheme,
        ascii_host,
    })
}

/// Strictly confines a plugin-supplied relative workspace file path inside
/// `workspace_root`, rejecting absolute paths, `..`, backslashes, control
/// characters, and symlink escapes (for both existing reads and new writes).
pub fn resolve_confined_workspace_path(
    workspace_root: &Path,
    relative_path: &str,
) -> VibexResult<PathBuf> {
    let trimmed = relative_path.trim();
    if !is_safe_plugin_relative_path(trimmed) {
        return Err(VibexError::permission(
            "plugin_capability_denied",
            format!("workspace path `{relative_path}` must be a safe relative path"),
        ));
    }
    let rel = Path::new(trimmed);
    if rel.is_absolute() || !rel.components().all(|c| matches!(c, Component::Normal(_))) {
        return Err(VibexError::permission(
            "plugin_capability_denied",
            format!("workspace path `{relative_path}` contains forbidden path components"),
        ));
    }

    let canonical_root = fs::canonicalize(workspace_root).map_err(|err| {
        VibexError::storage(
            "workspace_not_found",
            format!("active workspace directory unavailable: {err}"),
        )
    })?;

    // Inspect every existing prefix component to guarantee zero symlink hops.
    let mut cursor = canonical_root.clone();
    for segment in trimmed.split('/') {
        cursor.push(segment);
        match fs::symlink_metadata(&cursor) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(VibexError::permission(
                        "plugin_capability_denied",
                        format!("workspace path `{relative_path}` traverses a symbolic link"),
                    ));
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                // Remaining tail does not exist yet (valid for `writeFile`).
                // Push remaining segments cleanly without trusting symlinks.
                break;
            }
            Err(err) => {
                return Err(VibexError::storage(
                    "workspace_path_stat_failed",
                    format!("failed to inspect workspace path `{relative_path}`: {err}"),
                ));
            }
        }
    }

    // Reconstruct full target path and verify nearest existing ancestor stays
    // strictly inside `canonical_root`.
    let candidate = canonical_root.join(rel);
    let mut ancestor = candidate.as_path();
    let mut tail: Vec<&std::ffi::OsStr> = Vec::new();
    let resolved = loop {
        if let Ok(real) = fs::canonicalize(ancestor) {
            let mut full = real;
            for part in tail.into_iter().rev() {
                full.push(part);
            }
            break full;
        }
        let Some(name) = ancestor.file_name() else {
            return Err(VibexError::permission(
                "plugin_capability_denied",
                "workspace path could not be anchored",
            ));
        };
        tail.push(name);
        let Some(parent) = ancestor.parent() else {
            return Err(VibexError::permission(
                "plugin_capability_denied",
                "workspace path escaped root",
            ));
        };
        ancestor = parent;
    };

    if !resolved.starts_with(&canonical_root) {
        return Err(VibexError::permission(
            "plugin_capability_denied",
            format!("workspace path `{relative_path}` escapes active workspace root"),
        ));
    }

    Ok(resolved)
}

fn is_safe_open_url_scheme(scheme: &str) -> bool {
    matches!(scheme, "https" | "mailto")
}

fn is_private_host_pattern(pattern: &str) -> bool {
    let lower = pattern.trim().trim_end_matches('.').to_ascii_lowercase();
    if lower.is_empty() || lower == "*" {
        // Wildcard `*` could reach private hosts unless explicitly restricted;
        // disallow `*` on public plugins.
        return true;
    }
    let host = lower.strip_prefix("*.").unwrap_or(&lower);
    if host.is_empty()
        || host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal")
    {
        return true;
    }
    let unbracketed = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    if let Ok(ip) = unbracketed.parse::<IpAddr>() {
        return match ip {
            IpAddr::V4(v4) => {
                v4.is_loopback()
                    || v4.is_private()
                    || v4.is_link_local()
                    || v4.is_unspecified()
                    || v4.is_broadcast()
                    || v4.is_multicast()
            }
            IpAddr::V6(v6) => {
                v6.is_loopback()
                    || v6.is_unspecified()
                    || v6.is_multicast()
                    || v6.is_unique_local()
                    || v6.is_unicast_link_local()
            }
        };
    }
    false
}
