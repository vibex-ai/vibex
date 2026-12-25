use std::collections::{BTreeMap, HashSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};

use vibex_core::{
    AgentCommandConfig, AgentConfig, AgentDefinition, AgentId, AgentLaunchClass,
    AgentProgramPreference, AgentSourceKind, CliInstallMethod, ResolvedAgentProgramOrigin,
    builtin_agent_launch_class, builtin_agent_user_acp_command_candidates,
    builtin_agent_user_native_cli_names,
};
use vibex_db::AgentManagedInstallationRecord;

static HOST_SHELL_SEARCH_PATHS: OnceLock<RwLock<Vec<PathBuf>>> = OnceLock::new();
static HOST_SHELL_ENV_VARS: OnceLock<RwLock<BTreeMap<String, String>>> = OnceLock::new();

fn host_shell_paths_lock() -> &'static RwLock<Vec<PathBuf>> {
    HOST_SHELL_SEARCH_PATHS.get_or_init(|| RwLock::new(Vec::new()))
}

fn host_shell_env_vars_lock() -> &'static RwLock<BTreeMap<String, String>> {
    HOST_SHELL_ENV_VARS.get_or_init(|| RwLock::new(BTreeMap::new()))
}

/// Registers additional executable search directories captured from the user's
/// login shell environment (for example when a desktop GUI app launches with a
/// minimal system `PATH`).
pub fn set_host_shell_search_paths(paths: Vec<PathBuf>) {
    *host_shell_paths_lock()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = paths;
}

/// Returns the currently registered login-shell search directories.
pub fn host_shell_search_paths() -> Vec<PathBuf> {
    host_shell_paths_lock()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

/// Registers sanitized environment variables captured from the user's login
/// shell so GUI-launched Agent subprocesses inherit native CLI settings such as
/// `CODEX_HOME`, `CLAUDE_CONFIG_DIR`, gateway base URLs, and proxy settings.
pub fn set_host_shell_env_vars(vars: BTreeMap<String, String>) {
    *host_shell_env_vars_lock()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = vars;
}

/// Returns the currently registered login-shell environment variables.
pub fn host_shell_env_vars() -> BTreeMap<String, String> {
    host_shell_env_vars_lock()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

/// Looks up one variable from the registered login-shell environment.
pub fn host_shell_env_var(key: &str) -> Option<String> {
    let guard = host_shell_env_vars_lock()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(value) = guard.get(key) {
        return Some(value.clone());
    }
    #[cfg(windows)]
    {
        guard
            .iter()
            .find(|(candidate, _)| candidate.eq_ignore_ascii_case(key))
            .map(|(_, value)| value.clone())
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Effective program selection produced by arbitrating `AgentProgramPreference`
/// across user-installed CLIs, Vibex-managed installations, and explicit custom
/// commands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedAgentProgram {
    pub command: Option<AgentCommandConfig>,
    pub extra_env: BTreeMap<String, String>,
    pub origin: ResolvedAgentProgramOrigin,
    pub preference: AgentProgramPreference,
}

/// Minimum and known-broken version policy for a user-installed CLI binary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UserCliCompatibilityPolicy {
    pub min_user_version: Option<&'static str>,
    pub broken_user_versions: &'static [&'static str],
}

/// Returns the user-CLI compatibility policy for built-in Agents whose older
/// releases lack required ACP flags or contain known protocol breakages.
pub fn user_cli_compatibility_policy(agent_id: &AgentId) -> UserCliCompatibilityPolicy {
    match agent_id.as_str() {
        "claude" => UserCliCompatibilityPolicy {
            min_user_version: Some("1.0.0"),
            broken_user_versions: &[],
        },
        "kimi" => UserCliCompatibilityPolicy {
            min_user_version: Some("1.0.0"),
            broken_user_versions: &[],
        },
        "gemini" => UserCliCompatibilityPolicy {
            min_user_version: Some("0.1.0"),
            broken_user_versions: &[],
        },
        _ => UserCliCompatibilityPolicy {
            min_user_version: None,
            broken_user_versions: &[],
        },
    }
}

/// Parses the leading `major.minor.patch` triple out of a CLI version string
/// such as `"v1.2.3"`, `"claude 2.0.14 (Claude Code)"`, or `"1.4"`.
pub fn parse_cli_semver_triple(raw: &str) -> Option<(u64, u64, u64)> {
    for token in raw.split(|ch: char| ch.is_whitespace() || ch == '(' || ch == ')' || ch == ',') {
        let trimmed = token.trim().trim_start_matches('v').trim_start_matches('V');
        let core = trimmed.split(['-', '+']).next().unwrap_or("");
        let mut parts = core.split('.');
        let Some(major) = parts.next().and_then(|p| p.parse::<u64>().ok()) else {
            continue;
        };
        let Some(minor) = parts.next().and_then(|p| p.parse::<u64>().ok()) else {
            continue;
        };
        let patch = parts
            .next()
            .and_then(|p| p.parse::<u64>().ok())
            .unwrap_or(0);
        return Some((major, minor, patch));
    }
    None
}

/// Checks whether `detected_version` satisfies `agent_id`'s user CLI
/// compatibility policy. Returns `Err(reason)` when the version is below
/// `min_user_version` or matches `broken_user_versions`.
pub fn check_user_cli_version_compatibility(
    agent_id: &AgentId,
    detected_version: &str,
) -> Result<(), String> {
    let policy = user_cli_compatibility_policy(agent_id);
    let Some(detected) = parse_cli_semver_triple(detected_version) else {
        return Ok(());
    };
    for broken in policy.broken_user_versions {
        if let Some(broken_triple) = parse_cli_semver_triple(broken)
            && detected == broken_triple
        {
            return Err(format!(
                "version {}.{}.{} has a known compatibility issue",
                detected.0, detected.1, detected.2
            ));
        }
    }
    if let Some(min_raw) = policy.min_user_version
        && let Some(min_triple) = parse_cli_semver_triple(min_raw)
        && detected < min_triple
    {
        return Err(format!(
            "version {}.{}.{} is below the minimum supported version {}",
            detected.0, detected.1, detected.2, min_raw
        ));
    }
    Ok(())
}

/// Applies the user-CLI version compatibility gate to an already resolved
/// program when a user CLI version has been probed.
///
/// If the user CLI fails compatibility and a usable Vibex-managed copy exists,
/// transparently falls back to `ManagedCopy`. Otherwise transitions to
/// `Unavailable` with an actionable reason (including an upgrade command hint
/// when known).
pub fn apply_user_cli_compatibility_policy(
    definition: &AgentDefinition,
    resolved: ResolvedAgentProgram,
    detected_version: Option<&str>,
    managed_record: Option<&AgentManagedInstallationRecord>,
) -> ResolvedAgentProgram {
    let Some(version) = detected_version.map(str::trim).filter(|v| !v.is_empty()) else {
        return resolved;
    };
    let install_method = match &resolved.origin {
        ResolvedAgentProgramOrigin::UserCli { install_method, .. } => Some(*install_method),
        ResolvedAgentProgramOrigin::UserCliWithManagedAdapter {
            cli_install_method, ..
        } => Some(*cli_install_method),
        _ => None,
    };
    let Some(install_method) = install_method else {
        return resolved;
    };
    let Err(incompatibility) = check_user_cli_version_compatibility(&definition.id, version) else {
        return resolved;
    };

    if let Some(record) = managed_record
        && record.state.has_usable_installation()
        && let Some(managed_cmd) = record.command.clone()
    {
        return ResolvedAgentProgram {
            origin: ResolvedAgentProgramOrigin::ManagedCopy {
                binary_path: managed_cmd.command.clone(),
                version: record.state.installed_version.clone(),
            },
            command: Some(managed_cmd),
            extra_env: BTreeMap::new(),
            preference: resolved.preference,
        };
    }

    let upgrade_suffix = install_method
        .upgrade_command(definition.id.as_str())
        .map(|cmd| format!("; upgrade with `{cmd}`"))
        .unwrap_or_default();
    ResolvedAgentProgram {
        command: definition.command.clone(),
        extra_env: BTreeMap::new(),
        origin: ResolvedAgentProgramOrigin::Unavailable {
            reason: format!("{} CLI {incompatibility}{upgrade_suffix}", definition.label),
        },
        preference: resolved.preference,
    }
}

/// Returns `true` when `path` (or its symlink target) points inside a macOS GUI
/// `.app/Contents/MacOS/` bundle, which must not be mistaken for a CLI binary.
pub fn is_macos_gui_app_binary(path: &Path) -> bool {
    if path_looks_like_macos_gui_bundle(path) {
        return true;
    }
    if let Ok(canonical) = fs::canonicalize(path)
        && path_looks_like_macos_gui_bundle(&canonical)
    {
        return true;
    }
    false
}

fn path_looks_like_macos_gui_bundle(path: &Path) -> bool {
    let normalized = path
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    normalized.contains(".app/contents/macos/")
}

/// Classifies how a discovered CLI binary was installed from its filesystem
/// location (following symlinks when possible).
pub fn classify_cli_install_method(path: &Path, managed_root: Option<&Path>) -> CliInstallMethod {
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if let Some(root) = managed_root {
        let canonical_root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        if path.starts_with(root) || canonical.starts_with(&canonical_root) {
            return CliInstallMethod::VibexManaged;
        }
    }
    classify_cli_install_method_from_path_str(&canonical.to_string_lossy())
        .or_else(|| classify_cli_install_method_from_path_str(&path.to_string_lossy()))
        .unwrap_or(CliInstallMethod::Unknown)
}

fn classify_cli_install_method_from_path_str(raw: &str) -> Option<CliInstallMethod> {
    let normalized = raw.replace('\\', "/").to_ascii_lowercase();
    if normalized.contains("/.vibex/agents/") || normalized.contains("/vibex/agents/") {
        return Some(CliInstallMethod::VibexManaged);
    }
    if normalized.contains("/homebrew/")
        || normalized.contains("/opt/homebrew/")
        || normalized.contains("/linuxbrew/")
        || normalized.contains("/cellar/")
    {
        return Some(CliInstallMethod::Homebrew);
    }
    if normalized.contains("/pnpm/") || normalized.ends_with("/pnpm") {
        return Some(CliInstallMethod::PnpmGlobal);
    }
    if normalized.contains("/.nvm/")
        || normalized.contains("/fnm/")
        || normalized.contains("/fnm_multishells/")
        || normalized.contains("/.volta/")
        || normalized.contains("/node_modules/")
        || normalized.contains("/appdata/roaming/npm/")
        || normalized.contains("/.npm-global/")
        || normalized.contains("/.npm-packages/")
    {
        return Some(CliInstallMethod::NpmGlobal);
    }
    if normalized.contains("/.local/share/uv/") || normalized.contains("/uv/tools/") {
        return Some(CliInstallMethod::UvTool);
    }
    if normalized.contains("/.cargo/bin/") {
        return Some(CliInstallMethod::Cargo);
    }
    if normalized.contains("/scoop/shims/") || normalized.contains("/scoop/apps/") {
        return Some(CliInstallMethod::Scoop);
    }
    if normalized.contains("/microsoft/winget/") {
        return Some(CliInstallMethod::Winget);
    }
    if normalized.contains("/.claude/local/")
        || normalized.contains("/.opencode/bin/")
        || normalized.contains("/.gemini/antigravity")
        || normalized.contains("/.cursor/")
        || normalized.contains("/.jcode/")
        || normalized.contains("/.kimi/")
        || normalized.contains("/.codebuddy/")
        || normalized.contains("/.local/bin/")
        || normalized.contains("/.bun/bin/")
    {
        return Some(CliInstallMethod::VendorScript);
    }
    if normalized.starts_with("/usr/bin/")
        || normalized.starts_with("/usr/local/bin/")
        || normalized.starts_with("/bin/")
        || normalized.starts_with("c:/windows/")
    {
        return Some(CliInstallMethod::SystemPath);
    }
    None
}

/// Appends additional cross-platform user-CLI search directories (captured host
/// shell `PATH`, vendor self-install locations, and Cargo/uv/Windows toolchain
/// roots) into `candidates`.
pub(crate) fn push_extended_user_binary_candidates(
    candidates: &mut Vec<PathBuf>,
    seen: &mut HashSet<String>,
    command: &str,
    push_variants: impl Fn(&mut Vec<PathBuf>, &mut HashSet<String>, PathBuf),
) {
    for dir in host_shell_search_paths() {
        if !dir.as_os_str().is_empty() {
            push_variants(candidates, seen, dir.join(command));
        }
    }

    if let Some(home) = dirs::home_dir() {
        for prefix in [
            &[".claude", "local"][..],
            &[".opencode", "bin"][..],
            &[".gemini", "antigravity-cli", "bin"][..],
            &[".gemini", "antigravity", "bin"][..],
            &[".cargo", "bin"][..],
            &[".uv", "bin"][..],
            &[".jcode", "builds", "current"][..],
            &[".kimi", "bin"][..],
            &[".codebuddy", "bin"][..],
            &[".cursor", "bin"][..],
            &["bin"][..],
        ] {
            let mut candidate = home.clone();
            for component in prefix {
                candidate.push(component);
            }
            candidate.push(command);
            push_variants(candidates, seen, candidate);
        }

        #[cfg(windows)]
        {
            push_variants(
                candidates,
                seen,
                home.join("scoop").join("shims").join(command),
            );
        }
    }

    #[cfg(windows)]
    {
        push_extended_windows_toolchain_candidates(candidates, seen, command, &push_variants);
    }
}

#[cfg(windows)]
fn push_extended_windows_toolchain_candidates(
    candidates: &mut Vec<PathBuf>,
    seen: &mut HashSet<String>,
    command: &str,
    push_variants: &impl Fn(&mut Vec<PathBuf>, &mut HashSet<String>, PathBuf),
) {
    if let Some(appdata) = non_empty_env_dir("APPDATA") {
        push_variants(candidates, seen, appdata.join("pnpm").join(command));
        push_windows_versioned_candidates(
            candidates,
            seen,
            appdata.join("fnm").join("node-versions"),
            &["installation"],
            command,
            push_variants,
        );
    }
    if let Some(local_appdata) = non_empty_env_dir("LOCALAPPDATA") {
        push_variants(candidates, seen, local_appdata.join("pnpm").join(command));
        push_variants(
            candidates,
            seen,
            local_appdata.join("Volta").join("bin").join(command),
        );
        push_windows_versioned_candidates(
            candidates,
            seen,
            local_appdata.join("fnm").join("node-versions"),
            &["installation"],
            command,
            push_variants,
        );
        push_windows_programs_candidates(
            candidates,
            seen,
            local_appdata.join("Programs"),
            command,
            push_variants,
        );
    }
    if let Some(nvm_home) = non_empty_env_dir("NVM_HOME") {
        push_windows_versioned_candidates(candidates, seen, nvm_home, &[], command, push_variants);
    }
    if let Some(program_files) = non_empty_env_dir("ProgramFiles") {
        push_variants(
            candidates,
            seen,
            program_files.join("Git").join("cmd").join(command),
        );
        push_variants(
            candidates,
            seen,
            program_files
                .join("Git")
                .join("usr")
                .join("bin")
                .join(command),
        );
    }
}

#[cfg(windows)]
fn non_empty_env_dir(key: &str) -> Option<PathBuf> {
    env::var_os(key)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

#[cfg(windows)]
fn push_windows_versioned_candidates(
    candidates: &mut Vec<PathBuf>,
    seen: &mut HashSet<String>,
    versions_dir: PathBuf,
    suffix: &[&str],
    command: &str,
    push_variants: &impl Fn(&mut Vec<PathBuf>, &mut HashSet<String>, PathBuf),
) {
    let Ok(entries) = fs::read_dir(versions_dir) else {
        return;
    };
    let mut discovered = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false))
        .map(|entry| {
            let mut candidate = entry.path();
            for component in suffix {
                candidate.push(component);
            }
            candidate.push(command);
            candidate
        })
        .collect::<Vec<_>>();
    discovered.sort_by(|left, right| right.cmp(left));
    for candidate in discovered {
        push_variants(candidates, seen, candidate);
    }
}

#[cfg(windows)]
fn push_windows_programs_candidates(
    candidates: &mut Vec<PathBuf>,
    seen: &mut HashSet<String>,
    programs_dir: PathBuf,
    command: &str,
    push_variants: &impl Fn(&mut Vec<PathBuf>, &mut HashSet<String>, PathBuf),
) {
    let Ok(entries) = fs::read_dir(programs_dir) else {
        return;
    };
    let mut dirs = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false))
        .map(|entry| entry.path())
        .collect::<Vec<_>>();
    dirs.sort();
    for dir in dirs {
        push_variants(candidates, seen, dir.join(command));
        push_variants(candidates, seen, dir.join("bin").join(command));
    }
}

/// When `codex` resolves to an npm JavaScript wrapper (`bin/codex.js`), tries
/// to locate the platform-native `codex` binary shipped alongside it so launch
/// bypasses an extra Node.js wrapper hop when possible.
pub fn resolve_codex_native_binary(binary_path: &Path) -> Option<PathBuf> {
    let canonical = fs::canonicalize(binary_path).unwrap_or_else(|_| binary_path.to_path_buf());
    let file_name = canonical.file_name()?.to_string_lossy();
    if !file_name.eq_ignore_ascii_case("codex.js") {
        return None;
    }
    let package_root = canonical.parent()?.parent()?;
    let target_triple = current_codex_vendor_target_triple()?;
    let binary_name = if cfg!(windows) { "codex.exe" } else { "codex" };

    let direct = package_root
        .join("vendor")
        .join(target_triple)
        .join("codex")
        .join(binary_name);
    if direct.is_file() {
        return Some(direct);
    }

    if let Some(pkg_suffix) = current_codex_platform_package_suffix() {
        let nested = package_root
            .join("node_modules")
            .join("@openai")
            .join(format!("codex-{pkg_suffix}"))
            .join("vendor")
            .join(target_triple)
            .join("codex")
            .join(binary_name);
        if nested.is_file() {
            return Some(nested);
        }
        if let Some(scope_dir) = package_root.parent() {
            let sibling = scope_dir
                .join(format!("codex-{pkg_suffix}"))
                .join("vendor")
                .join(target_triple)
                .join("codex")
                .join(binary_name);
            if sibling.is_file() {
                return Some(sibling);
            }
        }
    }
    None
}

fn current_codex_vendor_target_triple() -> Option<&'static str> {
    match (env::consts::OS, env::consts::ARCH) {
        ("macos", "aarch64") => Some("aarch64-apple-darwin"),
        ("macos", "x86_64") => Some("x86_64-apple-darwin"),
        ("linux", "x86_64") => Some("x86_64-unknown-linux-musl"),
        ("linux", "aarch64") => Some("aarch64-unknown-linux-musl"),
        ("windows", "x86_64") => Some("x86_64-pc-windows-msvc"),
        ("windows", "aarch64") => Some("aarch64-pc-windows-msvc"),
        _ => None,
    }
}

fn current_codex_platform_package_suffix() -> Option<&'static str> {
    match (env::consts::OS, env::consts::ARCH) {
        ("macos", "aarch64") => Some("darwin-arm64"),
        ("macos", "x86_64") => Some("darwin-x64"),
        ("linux", "x86_64") => Some("linux-x64"),
        ("linux", "aarch64") => Some("linux-arm64"),
        ("windows", "x86_64") => Some("win32-x64"),
        ("windows", "aarch64") => Some("win32-arm64"),
        _ => None,
    }
}

/// Resolves the effective ACP launch command, extra bridge environment, and
/// provenance origin for an Agent according to its `AgentProgramPreference`.
pub fn resolve_agent_program(
    definition: &AgentDefinition,
    agent_config: Option<&AgentConfig>,
    managed_record: Option<&AgentManagedInstallationRecord>,
) -> ResolvedAgentProgram {
    resolve_agent_program_with_resolver(
        definition,
        agent_config,
        managed_record,
        crate::resolve_binary_path,
    )
}

/// Resolves a user-installed native CLI binary for an Agent (used both for ACP
/// bridging and for Terminal mode precedence), excluding Vibex's own managed
/// install directory and macOS GUI `.app` bundles.
pub fn resolve_user_native_cli_path(
    agent_id: &AgentId,
    managed_install_root: Option<&Path>,
) -> Option<String> {
    resolve_user_native_cli_with_resolver(
        agent_id,
        managed_install_root,
        &crate::resolve_binary_path,
    )
    .map(|(path, _)| path)
}

pub(crate) fn resolve_agent_program_with_resolver<F>(
    definition: &AgentDefinition,
    agent_config: Option<&AgentConfig>,
    managed_record: Option<&AgentManagedInstallationRecord>,
    resolve_bin: F,
) -> ResolvedAgentProgram
where
    F: Fn(&str) -> Option<String>,
{
    let preference = if definition.source_kind == AgentSourceKind::Custom {
        AgentProgramPreference::CustomCommand
    } else {
        agent_config
            .map(|config| config.program_preference)
            .unwrap_or(AgentProgramPreference::PreferUser)
    };

    let managed_root = managed_record
        .and_then(|record| record.install_root.as_deref())
        .map(PathBuf::from);
    let usable_managed = managed_record.and_then(|record| {
        if record.state.has_usable_installation() {
            record
                .command
                .as_ref()
                .map(|command| (command.clone(), record.state.installed_version.clone()))
        } else {
            None
        }
    });

    match preference {
        AgentProgramPreference::CustomCommand => {
            let command = agent_config
                .and_then(|config| config.command.clone())
                .or_else(|| definition.command.clone());
            let origin = match &command {
                Some(cmd) => ResolvedAgentProgramOrigin::Custom {
                    command: cmd.command.clone(),
                },
                None => ResolvedAgentProgramOrigin::Unavailable {
                    reason: "custom command is not configured".to_string(),
                },
            };
            ResolvedAgentProgram {
                command,
                extra_env: BTreeMap::new(),
                origin,
                preference,
            }
        }
        AgentProgramPreference::PreferManaged => {
            if let Some((managed_cmd, version)) = usable_managed {
                return ResolvedAgentProgram {
                    origin: ResolvedAgentProgramOrigin::ManagedCopy {
                        binary_path: managed_cmd.command.clone(),
                        version,
                    },
                    command: Some(managed_cmd),
                    extra_env: BTreeMap::new(),
                    preference,
                };
            }
            resolve_user_preferred_program(
                definition,
                managed_root.as_deref(),
                None,
                preference,
                &resolve_bin,
            )
        }
        AgentProgramPreference::PreferUser => resolve_user_preferred_program(
            definition,
            managed_root.as_deref(),
            usable_managed,
            preference,
            &resolve_bin,
        ),
    }
}

fn resolve_user_preferred_program<F>(
    definition: &AgentDefinition,
    managed_root: Option<&Path>,
    usable_managed: Option<(AgentCommandConfig, Option<String>)>,
    preference: AgentProgramPreference,
    resolve_bin: &F,
) -> ResolvedAgentProgram
where
    F: Fn(&str) -> Option<String>,
{
    let launch_class = builtin_agent_launch_class(&definition.id);
    match launch_class {
        AgentLaunchClass::NativeAcp | AgentLaunchClass::CompanionAcpServer => {
            if let Some((command, install_method)) =
                resolve_user_acp_command(definition, managed_root, resolve_bin)
            {
                let binary_path = command.command.clone();
                return ResolvedAgentProgram {
                    command: Some(command),
                    extra_env: BTreeMap::new(),
                    origin: ResolvedAgentProgramOrigin::UserCli {
                        binary_path,
                        version: None,
                        install_method,
                    },
                    preference,
                };
            }
            if let Some((managed_cmd, version)) = usable_managed {
                return ResolvedAgentProgram {
                    origin: ResolvedAgentProgramOrigin::ManagedCopy {
                        binary_path: managed_cmd.command.clone(),
                        version,
                    },
                    command: Some(managed_cmd),
                    extra_env: BTreeMap::new(),
                    preference,
                };
            }
            let reason = match launch_class {
                AgentLaunchClass::CompanionAcpServer => {
                    format!(
                        "ACP server for {} is not installed locally or managed by Vibex",
                        definition.label
                    )
                }
                _ => format!(
                    "{} CLI was not found on PATH and no managed copy is installed",
                    definition.label
                ),
            };
            ResolvedAgentProgram {
                command: definition.command.clone(),
                extra_env: BTreeMap::new(),
                origin: ResolvedAgentProgramOrigin::Unavailable { reason },
                preference,
            }
        }
        AgentLaunchClass::AdapterBridgedCli => {
            let user_cli = resolve_bridged_cli_with_resolver(
                &definition.id,
                managed_root,
                resolve_bin,
                cfg!(windows),
            );
            let user_adapter = resolve_user_acp_command(definition, managed_root, resolve_bin);
            let is_claude = definition.id.as_str() == "claude";
            let is_codex = definition.id.as_str() == "codex";

            if let Some((cli_path, cli_install_method)) = user_cli {
                let effective_cli_path = if is_codex {
                    resolve_codex_native_binary(Path::new(&cli_path))
                        .map(|path| path.to_string_lossy().to_string())
                        .unwrap_or(cli_path)
                } else {
                    cli_path
                };

                if let Some((managed_cmd, adapter_version)) = usable_managed {
                    let mut extra_env = BTreeMap::new();
                    if is_claude {
                        extra_env.insert(
                            "CLAUDE_CODE_EXECUTABLE".to_string(),
                            effective_cli_path.clone(),
                        );
                    } else if is_codex {
                        extra_env.insert("CODEX_PATH".to_string(), effective_cli_path.clone());
                    }
                    let adapter_path = managed_cmd.command.clone();
                    return ResolvedAgentProgram {
                        command: Some(managed_cmd),
                        extra_env,
                        origin: ResolvedAgentProgramOrigin::UserCliWithManagedAdapter {
                            cli_path: effective_cli_path,
                            cli_version: None,
                            cli_install_method,
                            adapter_path,
                            adapter_version,
                        },
                        preference,
                    };
                }

                if let Some((adapter_cmd, adapter_method)) = user_adapter {
                    let mut extra_env = BTreeMap::new();
                    if is_claude {
                        extra_env.insert(
                            "CLAUDE_CODE_EXECUTABLE".to_string(),
                            effective_cli_path.clone(),
                        );
                    } else if is_codex {
                        extra_env.insert("CODEX_PATH".to_string(), effective_cli_path.clone());
                    }
                    let binary_path = adapter_cmd.command.clone();
                    return ResolvedAgentProgram {
                        command: Some(adapter_cmd),
                        extra_env,
                        origin: ResolvedAgentProgramOrigin::UserCli {
                            binary_path,
                            version: None,
                            install_method: adapter_method,
                        },
                        preference,
                    };
                }

                return ResolvedAgentProgram {
                    command: definition.command.clone(),
                    extra_env: BTreeMap::new(),
                    origin: ResolvedAgentProgramOrigin::Unavailable {
                        reason: format!(
                            "Found {} CLI at {effective_cli_path}, but its ACP adapter is not installed yet",
                            definition.label
                        ),
                    },
                    preference,
                };
            }

            if let Some((adapter_cmd, adapter_method)) = user_adapter {
                let binary_path = adapter_cmd.command.clone();
                return ResolvedAgentProgram {
                    command: Some(adapter_cmd),
                    extra_env: BTreeMap::new(),
                    origin: ResolvedAgentProgramOrigin::UserCli {
                        binary_path,
                        version: None,
                        install_method: adapter_method,
                    },
                    preference,
                };
            }

            if let Some((managed_cmd, version)) = usable_managed {
                return ResolvedAgentProgram {
                    origin: ResolvedAgentProgramOrigin::ManagedCopy {
                        binary_path: managed_cmd.command.clone(),
                        version,
                    },
                    command: Some(managed_cmd),
                    extra_env: BTreeMap::new(),
                    preference,
                };
            }

            ResolvedAgentProgram {
                command: definition.command.clone(),
                extra_env: BTreeMap::new(),
                origin: ResolvedAgentProgramOrigin::Unavailable {
                    reason: format!("{} CLI and ACP adapter are not installed", definition.label),
                },
                preference,
            }
        }
    }
}

fn resolve_user_acp_command<F>(
    definition: &AgentDefinition,
    managed_root: Option<&Path>,
    resolve_bin: &F,
) -> Option<(AgentCommandConfig, CliInstallMethod)>
where
    F: Fn(&str) -> Option<String>,
{
    for candidate in builtin_agent_user_acp_command_candidates(definition) {
        let Some(resolved_path) = resolve_bin(&candidate.command) else {
            continue;
        };
        let path = Path::new(&resolved_path);
        if is_macos_gui_app_binary(path) {
            continue;
        }
        let method = classify_cli_install_method(path, managed_root);
        if method == CliInstallMethod::VibexManaged {
            continue;
        }
        return Some((
            AgentCommandConfig {
                command: resolved_path,
                args: candidate.args,
            },
            method,
        ));
    }
    None
}

/// Resolves the user CLI an ACP adapter is told to launch (for Claude, through
/// `CLAUDE_CODE_EXECUTABLE`).
///
/// The Claude adapter starts that path directly, without a shell. On Windows
/// only a native `claude.exe` can be started that way: the npm `claude` shell
/// script and the `claude.cmd` wrapper cannot, and an npm install may also be
/// an older JavaScript build than the adapter's bundled Claude Code. So on
/// Windows only `claude.exe` is looked up; without one the adapter keeps its
/// bundled Claude Code.
fn resolve_bridged_cli_with_resolver<F>(
    agent_id: &AgentId,
    managed_root: Option<&Path>,
    resolve_bin: &F,
    windows: bool,
) -> Option<(String, CliInstallMethod)>
where
    F: Fn(&str) -> Option<String>,
{
    if windows && agent_id.as_str() == "claude" {
        return resolve_user_cli_names_with_resolver(&["claude.exe"], managed_root, resolve_bin);
    }
    resolve_user_native_cli_with_resolver(agent_id, managed_root, resolve_bin)
}

fn resolve_user_native_cli_with_resolver<F>(
    agent_id: &AgentId,
    managed_root: Option<&Path>,
    resolve_bin: &F,
) -> Option<(String, CliInstallMethod)>
where
    F: Fn(&str) -> Option<String>,
{
    resolve_user_cli_names_with_resolver(
        builtin_agent_user_native_cli_names(agent_id),
        managed_root,
        resolve_bin,
    )
}

fn resolve_user_cli_names_with_resolver<F>(
    binary_names: &[&str],
    managed_root: Option<&Path>,
    resolve_bin: &F,
) -> Option<(String, CliInstallMethod)>
where
    F: Fn(&str) -> Option<String>,
{
    for binary_name in binary_names {
        let Some(resolved_path) = resolve_bin(binary_name) else {
            continue;
        };
        let path = Path::new(&resolved_path);
        if is_macos_gui_app_binary(path) {
            continue;
        }
        let method = classify_cli_install_method(path, managed_root);
        if method == CliInstallMethod::VibexManaged {
            continue;
        }
        return Some((resolved_path, method));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{
        AgentManagedDistributionKind, AgentManagedInstallState, AgentManagedInstallStatus,
        builtin_agent_definitions,
    };

    fn def(id: &str) -> AgentDefinition {
        builtin_agent_definitions()
            .into_iter()
            .find(|definition| definition.id.as_str() == id)
            .unwrap()
    }

    fn managed_record(
        agent_id: &str,
        command: &str,
        args: &[&str],
        version: &str,
        install_root: &str,
    ) -> AgentManagedInstallationRecord {
        AgentManagedInstallationRecord {
            agent_id: AgentId::parse(agent_id).unwrap(),
            registry_agent_id: agent_id.to_string(),
            state: AgentManagedInstallState {
                managed: true,
                status: AgentManagedInstallStatus::Installed,
                distribution_kind: Some(AgentManagedDistributionKind::Npm),
                installed_version: Some(version.to_string()),
                available_version: Some(version.to_string()),
                last_error_code: None,
                last_error_message: None,
                updated_at_ms: Some(1),
                progress: None,
            },
            command: Some(AgentCommandConfig {
                command: command.to_string(),
                args: args.iter().map(|arg| (*arg).to_string()).collect(),
            }),
            install_root: Some(install_root.to_string()),
            updated_at_ms: 1,
        }
    }

    #[test]
    fn class_a_prefers_user_cli_then_falls_back_to_managed() {
        let gemini = def("gemini");
        let managed = managed_record(
            "gemini",
            "/home/user/.vibex/agents/gemini/0.71.1/bin/gemini",
            &["--acp"],
            "0.71.1",
            "/home/user/.vibex/agents/gemini/0.71.1",
        );

        let user_resolved =
            resolve_agent_program_with_resolver(&gemini, None, Some(&managed), |bin| {
                (bin == "gemini").then(|| "/opt/homebrew/bin/gemini".to_string())
            });
        assert_eq!(
            user_resolved.command,
            Some(AgentCommandConfig {
                command: "/opt/homebrew/bin/gemini".to_string(),
                args: vec!["--acp".to_string()],
            })
        );
        assert_eq!(
            user_resolved.origin,
            ResolvedAgentProgramOrigin::UserCli {
                binary_path: "/opt/homebrew/bin/gemini".to_string(),
                version: None,
                install_method: CliInstallMethod::Homebrew,
            }
        );

        let fallback = resolve_agent_program_with_resolver(&gemini, None, Some(&managed), |_| None);
        assert_eq!(fallback.command, managed.command);
        assert_eq!(
            fallback.origin,
            ResolvedAgentProgramOrigin::ManagedCopy {
                binary_path: "/home/user/.vibex/agents/gemini/0.71.1/bin/gemini".to_string(),
                version: Some("0.71.1".to_string()),
            }
        );
    }

    #[test]
    fn class_b_claude_bridges_user_cli_via_claude_code_executable() {
        let claude = def("claude");
        let managed = managed_record(
            "claude",
            "/home/user/.vibex/agents/claude/0.26.1/node_modules/.bin/claude-agent-acp",
            &[],
            "0.26.1",
            "/home/user/.vibex/agents/claude/0.26.1",
        );

        // On Windows the bridge looks up `claude.exe`; elsewhere `claude`.
        let bridged = resolve_agent_program_with_resolver(&claude, None, Some(&managed), |bin| {
            matches!(bin, "claude" | "claude.exe")
                .then(|| "/home/user/.claude/local/claude".to_string())
        });
        assert_eq!(bridged.command, managed.command);
        assert_eq!(
            bridged
                .extra_env
                .get("CLAUDE_CODE_EXECUTABLE")
                .map(String::as_str),
            Some("/home/user/.claude/local/claude")
        );
        assert_eq!(
            bridged.origin,
            ResolvedAgentProgramOrigin::UserCliWithManagedAdapter {
                cli_path: "/home/user/.claude/local/claude".to_string(),
                cli_version: None,
                cli_install_method: CliInstallMethod::VendorScript,
                adapter_path:
                    "/home/user/.vibex/agents/claude/0.26.1/node_modules/.bin/claude-agent-acp"
                        .to_string(),
                adapter_version: Some("0.26.1".to_string()),
            }
        );
    }

    #[test]
    fn windows_claude_bridge_only_uses_a_native_exe() {
        let claude = AgentId::parse("claude").unwrap();
        let npm_shim = r"C:\Users\u\AppData\Roaming\npm\claude";
        let native = r"C:\Users\u\.local\bin\claude.exe";

        // npm's extensionless shell script (or claude.cmd) comes first on PATH,
        // and a native install exists: the bridge must pick the native exe.
        let both = |bin: &str| match bin {
            "claude" => Some(npm_shim.to_string()),
            "claude.exe" => Some(native.to_string()),
            _ => None,
        };
        assert_eq!(
            resolve_bridged_cli_with_resolver(&claude, None, &both, true).map(|(path, _)| path),
            Some(native.to_string())
        );

        // Only the npm shim: no bridge, so the adapter keeps its bundled CLI.
        let npm_only = |bin: &str| (bin == "claude").then(|| npm_shim.to_string());
        assert_eq!(
            resolve_bridged_cli_with_resolver(&claude, None, &npm_only, true),
            None
        );

        // Other platforms keep resolving `claude`.
        assert_eq!(
            resolve_bridged_cli_with_resolver(&claude, None, &npm_only, false)
                .map(|(path, _)| path),
            Some(npm_shim.to_string())
        );
    }

    #[test]
    fn class_b_codex_bridges_user_cli_via_codex_path() {
        let codex = def("codex");
        let managed = managed_record(
            "codex",
            "/home/user/.vibex/agents/codex/2.16.0/node_modules/.bin/codex-acp",
            &[],
            "2.16.0",
            "/home/user/.vibex/agents/codex/2.16.0",
        );

        let bridged = resolve_agent_program_with_resolver(&codex, None, Some(&managed), |bin| {
            (bin == "codex").then(|| "/usr/local/bin/codex".to_string())
        });
        assert_eq!(bridged.command, managed.command);
        assert_eq!(
            bridged.extra_env.get("CODEX_PATH").map(String::as_str),
            Some("/usr/local/bin/codex")
        );
        assert_eq!(
            bridged.origin,
            ResolvedAgentProgramOrigin::UserCliWithManagedAdapter {
                cli_path: "/usr/local/bin/codex".to_string(),
                cli_version: None,
                cli_install_method: CliInstallMethod::SystemPath,
                adapter_path: "/home/user/.vibex/agents/codex/2.16.0/node_modules/.bin/codex-acp"
                    .to_string(),
                adapter_version: Some("2.16.0".to_string()),
            }
        );
    }

    #[test]
    fn class_c_companion_server_ignores_interactive_cli_and_uses_managed() {
        let pi = def("pi");
        let managed = managed_record(
            "pi",
            "/home/user/.vibex/agents/pi/0.0.35/node_modules/.bin/pi-acp",
            &[],
            "0.0.35",
            "/home/user/.vibex/agents/pi/0.0.35",
        );
        // Only interactive `pi` is installed, not `pi-acp`.
        let resolved = resolve_agent_program_with_resolver(&pi, None, Some(&managed), |bin| {
            (bin == "pi").then(|| "/usr/local/bin/pi".to_string())
        });
        assert_eq!(resolved.command, managed.command);
        assert!(matches!(
            resolved.origin,
            ResolvedAgentProgramOrigin::ManagedCopy { .. }
        ));
    }

    #[test]
    fn prefer_managed_honors_managed_copy_even_when_user_cli_exists() {
        let gemini = def("gemini");
        let managed = managed_record(
            "gemini",
            "/home/user/.vibex/agents/gemini/0.71.1/bin/gemini",
            &["--acp"],
            "0.71.1",
            "/home/user/.vibex/agents/gemini/0.71.1",
        );
        let config = AgentConfig {
            agent_id: gemini.id.clone(),
            runtime_kind: gemini.runtime_kind,
            source_kind: gemini.source_kind,
            label_override: None,
            description_override: None,
            enabled: true,
            order_index: 10,
            command: None,
            env: BTreeMap::new(),
            params: serde_json::json!({}),
            program_preference: AgentProgramPreference::PreferManaged,
            created_at_ms: 1,
            updated_at_ms: 1,
            deleted_at_ms: None,
        };
        let resolved =
            resolve_agent_program_with_resolver(&gemini, Some(&config), Some(&managed), |bin| {
                (bin == "gemini").then(|| "/opt/homebrew/bin/gemini".to_string())
            });
        assert_eq!(resolved.command, managed.command);
        assert!(matches!(
            resolved.origin,
            ResolvedAgentProgramOrigin::ManagedCopy { .. }
        ));
    }

    #[test]
    fn macos_gui_app_bundles_are_filtered_out() {
        assert!(is_macos_gui_app_binary(Path::new(
            "/Applications/Claude.app/Contents/MacOS/Claude"
        )));
        assert!(!is_macos_gui_app_binary(Path::new(
            "/opt/homebrew/bin/claude"
        )));

        let claude = def("claude");
        let resolved = resolve_agent_program_with_resolver(&claude, None, None, |bin| {
            (bin == "claude").then(|| "/Applications/Claude.app/Contents/MacOS/Claude".to_string())
        });
        assert!(matches!(
            resolved.origin,
            ResolvedAgentProgramOrigin::Unavailable { .. }
        ));
    }

    #[test]
    fn install_method_classifies_cross_platform_paths() {
        assert_eq!(
            classify_cli_install_method(Path::new("/opt/homebrew/bin/gemini"), None),
            CliInstallMethod::Homebrew
        );
        assert_eq!(
            classify_cli_install_method(
                Path::new("C:\\Users\\dev\\AppData\\Roaming\\npm\\gemini.cmd"),
                None
            ),
            CliInstallMethod::NpmGlobal
        );
        assert_eq!(
            classify_cli_install_method(
                Path::new("C:\\Users\\dev\\scoop\\shims\\opencode.exe"),
                None
            ),
            CliInstallMethod::Scoop
        );
        assert_eq!(
            classify_cli_install_method(Path::new("/home/dev/.cargo/bin/codex"), None),
            CliInstallMethod::Cargo
        );
        assert_eq!(
            classify_cli_install_method(
                Path::new("/home/dev/.vibex/agents/gemini/0.71.1/bin/gemini"),
                None
            ),
            CliInstallMethod::VibexManaged
        );
        assert_eq!(
            classify_cli_install_method(Path::new("/home/dev/.jcode/builds/current/jcode"), None),
            CliInstallMethod::VendorScript
        );
        assert_eq!(
            CliInstallMethod::VendorScript
                .upgrade_command("jcode")
                .as_deref(),
            Some("jcode update")
        );
    }

    #[test]
    fn user_cli_compatibility_policy_parses_versions_and_falls_back_cleanly() {
        assert_eq!(
            parse_cli_semver_triple("claude 2.0.14 (Claude Code)"),
            Some((2, 0, 14))
        );
        assert_eq!(parse_cli_semver_triple("v0.9.3-beta.1"), Some((0, 9, 3)));
        assert_eq!(parse_cli_semver_triple("1.4"), Some((1, 4, 0)));

        let claude = AgentId::parse("claude").unwrap();
        assert!(check_user_cli_version_compatibility(&claude, "2.0.14").is_ok());
        assert!(check_user_cli_version_compatibility(&claude, "0.8.2").is_err());

        let def = vibex_core::builtin_agent_definitions()
            .into_iter()
            .find(|d| d.id.as_str() == "claude")
            .expect("claude definition");
        let user_resolved = ResolvedAgentProgram {
            command: Some(AgentCommandConfig {
                command: "/opt/homebrew/bin/claude".to_string(),
                args: Vec::new(),
            }),
            extra_env: BTreeMap::new(),
            origin: ResolvedAgentProgramOrigin::UserCli {
                binary_path: "/opt/homebrew/bin/claude".to_string(),
                version: Some("0.8.2".to_string()),
                install_method: CliInstallMethod::Homebrew,
            },
            preference: AgentProgramPreference::PreferUser,
        };

        // Without a managed copy, reports Unavailable with Homebrew upgrade hint.
        let degraded =
            apply_user_cli_compatibility_policy(&def, user_resolved.clone(), Some("0.8.2"), None);
        match degraded.origin {
            ResolvedAgentProgramOrigin::Unavailable { reason } => {
                assert!(reason.contains("0.8.2"));
                assert!(reason.contains("brew upgrade claude-code"));
            }
            other => panic!("expected Unavailable, got {other:?}"),
        }

        // With a usable managed copy, transparently falls back to ManagedCopy.
        let managed = AgentManagedInstallationRecord {
            agent_id: claude.clone(),
            registry_agent_id: "claude".to_string(),
            install_root: Some("/home/dev/.vibex/agents/claude".to_string()),
            command: Some(AgentCommandConfig {
                command: "/home/dev/.vibex/agents/claude/bin/claude-acp".to_string(),
                args: Vec::new(),
            }),
            state: vibex_core::AgentManagedInstallState {
                managed: true,
                status: vibex_core::AgentManagedInstallStatus::Installed,
                installed_version: Some("1.2.0".to_string()),
                ..Default::default()
            },
            updated_at_ms: 0,
        };
        let fallback =
            apply_user_cli_compatibility_policy(&def, user_resolved, Some("0.8.2"), Some(&managed));
        assert!(matches!(
            fallback.origin,
            ResolvedAgentProgramOrigin::ManagedCopy { .. }
        ));
    }

    #[test]
    fn host_shell_rwlocks_recover_from_poison() {
        let prev_paths = host_shell_search_paths();
        let prev_env = host_shell_env_vars();

        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = host_shell_paths_lock().write().unwrap();
            panic!("poison host_shell_paths_lock");
        }));
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = host_shell_env_vars_lock().write().unwrap();
            panic!("poison host_shell_env_vars_lock");
        }));
        assert!(host_shell_paths_lock().is_poisoned());
        assert!(host_shell_env_vars_lock().is_poisoned());

        let expected_paths = vec![PathBuf::from("/opt/vibex-recovered/bin")];
        set_host_shell_search_paths(expected_paths.clone());
        assert_eq!(host_shell_search_paths(), expected_paths);

        let mut expected_env = BTreeMap::new();
        expected_env.insert(
            "VIBEX_POISON_TEST_KEY".to_string(),
            "recovered-value".to_string(),
        );
        set_host_shell_env_vars(expected_env.clone());
        assert_eq!(host_shell_env_vars(), expected_env);
        assert_eq!(
            host_shell_env_var("VIBEX_POISON_TEST_KEY").as_deref(),
            Some("recovered-value")
        );

        // Restore previous state and clear poison so sibling tests see clean globals.
        set_host_shell_search_paths(prev_paths);
        set_host_shell_env_vars(prev_env);
        host_shell_paths_lock().clear_poison();
        host_shell_env_vars_lock().clear_poison();
    }
}
