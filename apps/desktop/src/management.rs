//! GPUI management center.
//!
//! This module is intentionally a view/controller layer.  It owns section
//! navigation, input entities, loading generations, and redacted projections;
//! durable records and side effects stay behind `DesktopRuntime::management`.

use std::collections::{BTreeMap, BTreeSet, HashSet};
#[cfg(test)]
use std::num::IntErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use gpui::{
    Anchor, AnyElement, App, Context, Entity, EventEmitter, IntoElement, Render, Task, Window,
    prelude::*,
};
use gpui_component::{
    ColorName, Sizable as _, Theme,
    input::{EditorState, InputEvent, InputState, TextareaState},
    notification::NotificationType,
    tag::Tag,
};
use vibex_backend::{BackendFacade, ManagementProfileSelectionRequest, MutationRequest};
use vibex_core::{
    AgentAuthBrowserHandoff, AgentAuthCatalog, AgentAuthContext,
    AgentAuthContextAuthenticateRequest, AgentAuthContextCancelAuthenticationRequest,
    AgentAuthContextLogoutPreview, AgentAuthContextLogoutRequest, AgentAuthContextMutationResult,
    AgentAuthContextRefreshModelsRequest, AgentAuthContextStatus, AgentAuthContextVerifyRequest,
    AgentAuthEnvironmentUpdateRequest, AgentAuthEnvironmentValue, AgentAuthMethodEffect,
    AgentAuthMethodKind, AgentAuthModelCatalogSnapshot, AgentAuthStatus, AgentAuthenticateRequest,
    AgentAuthenticationCancelRequest, AgentAuthenticationOperationId, AgentId, AgentListRequest,
    AgentManagedInstallStatus, AgentRuntimeOptionProbeRequest, AgentSnapshotEntry,
    AgentUpdateConfigRequest, TerminalAuthActionDescriptor, VibexError, VibexResult,
    unix_timestamp_ms,
};
#[cfg(test)]
use vibex_core::{ProviderKind, ProviderSecretBackend, ProviderSecretSetupState};
use vibex_desktop_model::{
    AgentOrdering, ManagementNavigation, ManagementSection, PairingContextProjection,
    ProviderCenterSnapshot,
};
use vibex_desktop_runtime::{DesktopRuntime, validate_external_open_url};
use vibex_ui::{AgentProviderBindingEditorState, ProjectionCredentialSurface};

mod auth_terminal_modal;
mod controller_agents;
mod controller_plugins;
mod controller_providers;
mod controller_resources;
mod nsh_bridge;
mod nsh_bridge_providers;
mod provider_workspace;
use crate::hint_layer::{self, hint_notification};
use crate::locale::{self, ResolvedLocale};
use crate::terminal_surface::TerminalSurface;
use crate::terminal_transport::{
    LocalTerminalTransport, RemoteTerminalTransport, TerminalTransport,
};

const AGENT_AUTH_TERMINAL_POLL_INTERVAL: Duration = Duration::from_millis(100);
/// The bottom drawer that offers route groups no one has created yet.
///
/// The suggestions are a transient proposal, so they are docked below the
/// saved list rather than being another card in it: the records the reader
/// already made keep their place, and the proposal can be resized or dismissed.
const MANAGEMENT_ROUTE_GROUP_SUGGESTIONS_DEFAULT_HEIGHT: f32 = 260.0;
#[cfg(test)]
/// Releasing the drag below this closes the drawer, the way the changed-files
/// drawer does, so a suggestion panel can be thrown away with the seam alone.
const MANAGEMENT_ROUTE_GROUP_SUGGESTIONS_CLOSE_THRESHOLD: f32 = 172.0;
const MANAGEMENT_AGENT_INSTALL_REFRESH_INTERVAL: Duration = Duration::from_millis(250);
const MANAGEMENT_AGENT_INSTALL_REMOTE_REFRESH_INTERVAL: Duration = Duration::from_millis(500);
/// How long a market query waits after the last keystroke before it searches.
///
/// The field is a live search, but the registry is a network read: the pause
/// turns a typed word into one request instead of one per character. Enter and
/// the Search button still ask immediately.
const MARKET_AUTO_SEARCH_DEBOUNCE: Duration = Duration::from_millis(300);

static MANAGEMENT_JSON_TEMP_SEQ: AtomicU64 = AtomicU64::new(0);
const MAX_MANAGEMENT_JSON_TEMP_ATTEMPTS: usize = 64;
const MAX_MANAGEMENT_PREFS_JSON_BYTES: usize = 1024 * 1024;

fn read_management_json_bounded(path: &Path, max_bytes: usize) -> std::io::Result<Vec<u8>> {
    use std::io::Read as _;

    #[cfg(not(target_os = "linux"))]
    {
        let meta = std::fs::symlink_metadata(path)?;
        if meta.file_type().is_symlink() || !meta.file_type().is_file() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "refusing to read non-regular management JSON file {}",
                    path.display()
                ),
            ));
        }
    }

    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    if !meta.file_type().is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "refusing to read non-regular management JSON file {}",
                path.display()
            ),
        ));
    }
    if meta.len() > max_bytes as u64 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "management JSON file {} exceeds {max_bytes}-byte limit",
                path.display()
            ),
        ));
    }

    let initial_capacity = (meta.len() as usize).min(max_bytes).min(64 * 1024);
    let mut bytes = Vec::with_capacity(initial_capacity);
    file.take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() > max_bytes {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "management JSON file {} exceeds {max_bytes}-byte limit",
                path.display()
            ),
        ));
    }
    Ok(bytes)
}

fn create_unique_private_management_temp(
    path: &Path,
    file_name: &str,
) -> std::io::Result<(PathBuf, std::fs::File)> {
    let pid = std::process::id();
    for _ in 0..MAX_MANAGEMENT_JSON_TEMP_ATTEMPTS {
        let seq = MANAGEMENT_JSON_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = path.with_file_name(format!(".{file_name}.tmp.{pid}.{seq}"));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        match options.open(&candidate) {
            Ok(file) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt as _;
                    if let Err(error) = file.set_permissions(std::fs::Permissions::from_mode(0o600))
                    {
                        drop(file);
                        let _ = std::fs::remove_file(&candidate);
                        return Err(error);
                    }
                }
                return Ok((candidate, file));
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }

    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        format!(
            "failed to allocate unique temporary management JSON file for {}",
            path.display()
        ),
    ))
}

fn rename_management_json_replacing(from: &Path, to: &Path) -> std::io::Result<()> {
    match std::fs::rename(from, to) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::PermissionDenied
            ) && std::fs::symlink_metadata(to).is_ok_and(|meta| !meta.is_dir()) =>
        {
            std::fs::remove_file(to)?;
            std::fs::rename(from, to)
        }
        Err(error) => Err(error),
    }
}

fn write_management_json_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;

    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy())
        .filter(|name| !name.is_empty())
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "management JSON path must include a file name",
            )
        })?;
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent)?;
    }
    let (tmp_path, mut file) = create_unique_private_management_temp(path, &file_name)?;
    let write_result = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(error) = write_result {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(error);
    }
    if let Err(error) = rename_management_json_replacing(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(error);
    }
    Ok(())
}
const PROVIDER_OPTION_WEBSITE_URL: &str = "ccSwitchWebsiteUrl";
const PROVIDER_OPTION_CC_SWITCH_DB_PATH: &str = "ccSwitchDbPath";
/// The mutation id a models.dev catalogue refresh holds while it runs.
///
/// The refresh button reads it back to show its spinner, and the action string
/// is otherwise only meaningful to the mutation that owns it.
const MANAGEMENT_CATALOG_REFRESH_ACTION: &str = "models-catalog-refresh";

const PROVIDER_OPTION_CC_SWITCH_PROVIDER_ID: &str = "ccSwitchProviderId";
const PROVIDER_OPTION_CC_SWITCH_APP_TYPE: &str = "ccSwitchAppType";
const PROVIDER_OPTION_NATIVE_SOURCE: &str = "nativeSource";
/// The Provider Profile option that carries user-configured request headers.
///
/// A JSON object keyed by header name: a string is a literal value, and an
/// object of the form `{"variable":"session_id"}` is a value the runtime fills
/// from the session serving the Agent process.
const PROVIDER_OPTION_HEADER_OVERRIDE: &str = "headerOverrideJson";

/// One persisted request-header value, in the shape the override stores.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ProfileHeaderOverrideValue {
    Literal(String),
    Variable(vibex_core::ModelProviderHeaderVariable),
}

impl ProfileHeaderOverrideValue {
    fn to_json(&self) -> serde_json::Value {
        match self {
            Self::Literal(value) => serde_json::Value::String(value.clone()),
            Self::Variable(variable) => {
                serde_json::json!({ "variable": variable.id() })
            }
        }
    }
}

/// Read every header the override option declares.
///
/// Anything that is not a string or a known variable object is skipped rather
/// than guessed at, so a hand-edited option never turns into a header the user
/// never configured.
fn parse_profile_header_override(raw: &str) -> Vec<(String, ProfileHeaderOverrideValue)> {
    let Some(object) = serde_json::from_str::<serde_json::Value>(raw)
        .ok()
        .and_then(|value| value.as_object().cloned())
    else {
        return Vec::new();
    };
    object
        .into_iter()
        .filter_map(|(name, value)| {
            let name = name.trim().to_string();
            if name.is_empty() {
                return None;
            }
            match &value {
                serde_json::Value::String(literal) => {
                    Some((name, ProfileHeaderOverrideValue::Literal(literal.clone())))
                }
                serde_json::Value::Object(fields) => fields
                    .get("variable")
                    .and_then(serde_json::Value::as_str)
                    .and_then(vibex_core::ModelProviderHeaderVariable::from_id)
                    .map(|variable| (name, ProfileHeaderOverrideValue::Variable(variable))),
                _ => None,
            }
        })
        .collect()
}

/// Encode header rows for the override option.
fn serialize_profile_header_override(entries: &[(String, ProfileHeaderOverrideValue)]) -> String {
    let object = entries
        .iter()
        .map(|(name, value)| (name.clone(), value.to_json()))
        .collect::<serde_json::Map<_, _>>();
    serde_json::Value::Object(object).to_string()
}

/// The part of a request address that identifies the OpenCode Zen gateway.
#[cfg(test)]
const OPENCODE_ZEN_ENDPOINT_MARKER: &str = "opencode.ai/zen/go";

#[cfg(test)]
fn request_url_names_opencode_zen(url: &str) -> bool {
    url.trim()
        .to_ascii_lowercase()
        .contains(OPENCODE_ZEN_ENDPOINT_MARKER)
}

fn management_input_changed(event: &InputEvent) -> bool {
    matches!(event, InputEvent::Change)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ManagementEvent {
    AgentRegistryChanged,
    /// A card's built-in tool icon was clicked. The workbench owns the
    /// persisted preference and the runtime, so the view reports the intent
    /// instead of writing either.
    AgentToolToggled {
        agent_id: String,
        tool: vibex_core::AgentBuiltinTool,
        enabled: bool,
    },
    /// The computer icon was clicked before computer use was set up. The
    /// workbench answers by opening Settings on the computer-use page, where
    /// the switch and the driver install live.
    OpenComputerSettings,
    /// One Agent's route-group cards were dragged into a new order.
    ///
    /// The draft order lives in this view while the drag is in flight, but the
    /// composer's model menu draws the same sources. The workbench owns the
    /// persisted UI state, so it records this order and both surfaces read it.
    RouteGroupOrderChanged {
        agent_id: String,
        ordered_route_ids: Vec<String>,
    },
    /// The user dismissed the Provider sidebar's suggested route groups drawer.
    ///
    /// The workbench persists this preference in UI state so subsequent visits
    /// to the Provider page keep the drawer closed by default until the user
    /// explicitly opens it again.
    RouteGroupRecommendationsDismissed,
    /// A per-Agent managed update override (mode override, pin state, or
    /// restored skipped version) changed in the Management -> Agents card.
    AgentUpdatePolicyChanged {
        agent_id: String,
        policy: Option<vibex_core::AgentPerAgentUpdatePolicy>,
    },
    /// User asked to open an installed plugin's `nsh(js)` UI view from Config
    /// Center into its declared desktop extension slot.
    OpenPluginView {
        plugin_id: String,
        view_id: String,
    },
    /// User clicked "Connect account" on a Cloud Assistant connector plugin in
    /// Config Center and wants to jump straight to Bot Space's Connect dialog.
    OpenConnectCloudAssistant {
        connector_id: vibex_core::CloudAssistantConnectorId,
    },
    /// Installed plugins or their permissions/lifecycle changed and the
    /// desktop `PluginSlotManager` should synchronize active slots & watchers.
    PluginsCatalogChanged,
    /// A plugin's non-secret settings or keychain secret references changed so
    /// mounted `PluginViewMount`s for that plugin receive `settings.changed`.
    PluginSettingsChanged {
        plugin_id: String,
    },
    /// A theme plugin was installed, toggled, uninstalled, previewed, or
    /// reverted so the workbench must refresh its window backdrop and Settings
    /// theme catalog cards.
    ThemeAppearanceChanged,
    /// User committed a plugin theme via "Install & apply" or "Apply theme"
    /// and the workbench must persist the new theme selection immediately.
    ApplyPluginTheme {
        light_id: Option<String>,
        dark_id: Option<String>,
    },
    /// User configured a plugin draft in "Create with AI" and wants to enter
    /// Plugin Creation Mode on the New Session home page (deferred scaffolding).
    StartPluginAuthoringMode(PluginAuthoringDraft),
}

/// Deferred plugin authoring draft carried from Config Center into the New
/// Session home page's Plugin Creation Mode.
///
/// No files are written to disk until the user sends their first prompt;
/// exiting Plugin Creation Mode leaves zero disk artifacts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PluginAuthoringDraft {
    pub template: vibex_core::PluginStarterTemplate,
    pub slug: String,
    pub name: String,
    pub publisher: Option<String>,
    /// Custom local parent directory (`None` uses the runtime default `plugins/dev`).
    pub target_parent_dir: Option<String>,
    /// Human-readable effective target directory (`<parent>/<slug>` locally,
    /// `plugins/dev/<slug>` remotely).
    pub target_dir_display: String,
    /// When `true`, the target directory already exists and the user chose to
    /// continue developing inside it instead of scaffolding a brand-new folder.
    pub reuse_existing_dir: bool,
    pub is_local: bool,
}

impl PluginAuthoringDraft {
    pub(crate) fn display_title(&self) -> String {
        if !self.name.trim().is_empty() {
            self.name.trim().to_owned()
        } else {
            self.slug.clone()
        }
    }
}

/// Why the MCP market is asking the runtime for a window of the registry.
///
/// Every ask is a read from the registry's own search, so the only difference
/// between them is what the view does with the answer: a fresh question resets
/// the pager, while a page or a filter keeps the reader where they are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum McpMarketRequest {
    /// First paint or a new question: a fresh result set.
    Search,
    /// The reader picked another page of the same result set.
    Page,
}

impl McpMarketRequest {
    /// Whether this starts a new result set, which is what resets the page.
    fn starts_a_new_result_set(self) -> bool {
        matches!(self, McpMarketRequest::Search)
    }
}

struct ManagementCenterFeedbackNotification;

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq)]
struct ManagementRouteGroupSuggestionsResizeState {
    start_window_y: f32,
    start_height: f32,
}

#[derive(Clone)]
struct ManagementSnapshot {
    center: ProviderCenterSnapshot,
    provider_profiles: Vec<vibex_core::ProviderProfile>,
    providers: Vec<vibex_core::ModelProviderProfile>,
    provider_bindings: Vec<vibex_core::AgentModelProviderBinding>,
    /// Every reusable route, members in attempt order.
    model_routes: Vec<vibex_core::ModelRoute>,
    /// Which routes each Agent may use, default first.
    agent_model_route_bindings: Vec<vibex_core::AgentModelRouteBinding>,
    /// Explicit unified default-source rows, before legacy fallback.
    agent_model_source_defaults: Vec<vibex_core::AgentModelSourceDefault>,
    /// The advisory models.dev catalogue's freshness.
    catalog_status: Option<vibex_core::ModelCatalogStatus>,
    model_provider_agent_ids: BTreeSet<String>,
    native_import_preview: Option<vibex_core::ProviderNativeImportPreview>,
    agent_profile_states: Vec<AgentProviderProfileState>,
    provider_display_order: BTreeMap<String, i64>,
    projection_states: Vec<AgentProviderProjectionState>,
    health_summaries: Vec<vibex_core::ProviderHealthSummary>,
    /// The local model gateway surface as the authority last reported it.
    gateway: vibex_core::GatewaySnapshot,
}

#[derive(Clone)]
struct AgentProviderProfileState {
    agent_id: String,
    profile_id: String,
    is_default: bool,
}

#[derive(Clone)]
struct AgentProviderProjectionState {
    agent_id: String,
    legacy_profile_id: Option<String>,
    capability: vibex_core::AgentProviderProjectionCapability,
    preview: Option<vibex_core::AgentProviderProjectionPreview>,
}

impl AgentProviderProjectionState {
    /// Whether this projection carries the two controls a Provider needs.
    ///
    /// A runtime profile whose version could not be trusted resolves to the
    /// conservative contract, which has neither a Key field nor a Model pane.
    /// The snapshot lists runtime profiles newest-first, so such a stale entry
    /// can outrank the installed projection; `sync_projection_editor` uses this
    /// to skip it rather than let it decide what the form can author.
    fn authors_model_provider(&self) -> bool {
        let controls = &self.capability.form_controls;
        controls.contains(&vibex_core::AgentProjectionFormControl::ApiKey)
            && controls.contains(&vibex_core::AgentProjectionFormControl::Model)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ManagementMutation {
    Gateway,
    /// Deleting a shared Provider from its own page.
    ProviderDelete(String),
    ProfileCreate,
    ProfileUpdate(String),
    ProfileDelete(String),
    ProviderBind(String),
    ProviderProbe(String),
    AgentAuth {
        agent_id: String,
        action: String,
    },
    ProviderPreview(String),
    /// Writing one Agent's Provider display order after a drag.
    ProviderDisplayOrder(String),
    AgentToggle(String),
    AgentInstall(String),
    AgentRollback(String),
    AgentUpdateCheck(String),
    AgentUninstall(String),
    AgentDiscovery,
    McpAction(String),
    SkillAction(String),
    PromptAction(String),
}

struct ManagementTaskSuccess {
    message: String,
    agent_install_state: Option<(AgentId, vibex_core::AgentManagedInstallState)>,
    provider_profiles: Vec<vibex_core::ProviderProfile>,
    /// The Prompt a save created or updated, so the editor can follow the
    /// record it just wrote instead of guessing an id.
    prompt: Option<vibex_core::Prompt>,
    native_import_preview: Option<vibex_core::ProviderNativeImportPreview>,
}

impl ManagementTaskSuccess {
    fn with_agent_install_state(
        message: String,
        agent_id: AgentId,
        state: vibex_core::AgentManagedInstallState,
    ) -> Self {
        Self {
            message,
            agent_install_state: Some((agent_id, state)),
            provider_profiles: Vec::new(),
            prompt: None,
            native_import_preview: None,
        }
    }

    fn with_prompt(message: String, prompt: vibex_core::Prompt) -> Self {
        Self {
            message,
            agent_install_state: None,
            provider_profiles: Vec::new(),
            prompt: Some(prompt),
            native_import_preview: None,
        }
    }
}

impl From<String> for ManagementTaskSuccess {
    fn from(message: String) -> Self {
        Self {
            message,
            agent_install_state: None,
            provider_profiles: Vec::new(),
            prompt: None,
            native_import_preview: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AgentAuthTerminalState {
    Running,
    Succeeded,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AgentAuthOperationPhase {
    Running,
    Cancelling,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AgentAuthPendingOperation {
    operation_id: AgentAuthenticationOperationId,
    scope: (String, Option<String>),
    method_id: String,
    phase: AgentAuthOperationPhase,
    auth_context: Option<(vibex_core::AgentAuthContextId, i64)>,
}

enum AgentAuthTerminalCompletion {
    Authenticated {
        catalog: Option<AgentAuthCatalog>,
        refresh_error: Option<VibexError>,
    },
    AgentAccount(Box<AgentAuthContextMutationResult>),
    AuthenticationRequired(VibexError),
}

impl ManagementMutation {
    fn concurrent_agent_id(&self) -> Option<&str> {
        match self {
            Self::AgentToggle(action) => Some(
                action
                    .rsplit_once(':')
                    .map_or(action.as_str(), |(_, agent_id)| agent_id),
            ),
            Self::AgentAuth { agent_id, .. }
            | Self::AgentInstall(agent_id)
            | Self::AgentRollback(agent_id)
            | Self::AgentUpdateCheck(agent_id)
            | Self::AgentUninstall(agent_id)
            | Self::ProviderDisplayOrder(agent_id) => Some(agent_id),
            _ => None,
        }
    }
}

/// Which stage of a Config Center refresh is in flight.
///
/// A refresh paints the sections in three stages: the Agent list, the content
/// snapshot, and finally the authoritative probe that refreshes Agent versions.
/// Only the middle stage is needed to show a mutation's result, so the stage is
/// tracked explicitly: a user action must be able to pre-empt the slow probe
/// instead of queueing behind it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ManagementRefreshStage {
    Idle,
    Agents,
    Content,
    Authoritative,
}

/// The editable state of the Providers page's new-route-group form.
///
#[derive(Clone)]
struct AgentInstallTracker {
    started_at_ms: i64,
    post_install_probing: Arc<AtomicBool>,
    last_notified_probing: bool,
}

pub struct ManagementCenter {
    runtime: Option<Arc<DesktopRuntime>>,
    /// Local desktop home directory remembered across remote-instance switches
    /// so live theme try-on previews can always stage Theme Pack v2 assets
    /// locally for the desktop shell.
    local_home_dir: Option<PathBuf>,
    authority_storage_key: Option<String>,
    /// Authority-agnostic handle for the sections whose Remote v2 contract is
    /// implemented. A paired runtime leaves `runtime` empty, so these sections
    /// are the only ones that can drive a headless authority.
    backend: Option<BackendFacade>,
    /// Terminal transport for the current authority; the Agent sign-in
    /// terminal is served by whichever runtime owns the PTY.
    terminal_transport: Option<Arc<dyn TerminalTransport>>,
    navigation: ManagementNavigation,
    snapshot: ProviderCenterSnapshot,
    agent_ordering: AgentOrdering,
    provider_profiles: Vec<vibex_core::ProviderProfile>,
    model_provider_agent_ids: BTreeSet<String>,
    native_import_preview: Option<vibex_core::ProviderNativeImportPreview>,
    agent_profile_states: Vec<AgentProviderProfileState>,
    provider_display_order: BTreeMap<String, i64>,
    projection_states: Vec<AgentProviderProjectionState>,
    projection_editor: AgentProviderBindingEditorState,
    health_summaries: Vec<vibex_core::ProviderHealthSummary>,
    /// The local model gateway surface as the authority last reported it.
    gateway: vibex_core::GatewaySnapshot,
    /// Every shared Provider Profile, once each.
    providers: Vec<vibex_core::ModelProviderProfile>,
    /// Every Agent binding, for the "used by" reverse lookup.
    provider_bindings: Vec<vibex_core::AgentModelProviderBinding>,
    /// Every reusable route, for the Agent route graph.
    model_routes: Vec<vibex_core::ModelRoute>,
    /// Which routes each Agent may use.
    agent_model_route_bindings: Vec<vibex_core::AgentModelRouteBinding>,
    /// Explicit unified default-source rows, before legacy fallback.
    agent_model_source_defaults: Vec<vibex_core::AgentModelSourceDefault>,
    /// Which shared Provider the global Providers page has selected.
    selected_global_provider_id: Option<String>,
    /// The global Providers list filter. Matches name, address, model and Key
    /// name, the four things a user remembers about a Provider.
    /// The advisory models.dev catalogue's freshness, for the Providers page.
    catalog_status: Option<vibex_core::ModelCatalogStatus>,
    /// The global Providers list status filter.
    #[cfg(test)]
    provider_list_filter: ProviderListFilter,
    /// The global Providers list ordering.
    #[cfg(test)]
    provider_sort: ProviderSort,
    /// Providers the user starred, persisted beside the other desktop UI state.
    provider_favorites: BTreeSet<String>,
    provider_favorites_path: Option<PathBuf>,
    /// Templates the user removed from the preset library, keyed by the saved
    /// Provider they were built from.
    ///
    /// A template is a projection of a saved Provider, so "delete this
    /// template" has nothing of its own to delete. The answer is remembered
    /// here, which keeps the Provider record intact and makes the removal
    /// stick across restarts.
    dismissed_user_presets: BTreeSet<String>,
    dismissed_user_presets_path: Option<PathBuf>,
    /// Which half of the Providers page the left column is showing.
    ///
    /// Providers and route groups are two kinds of record the same page owns,
    /// so they are two tabs of one list rather than two navigation items: both
    /// answer "what model source exists", and a group is composed from the
    /// Providers in the other tab.
    providers_sidebar_tab: ProviderSidebarTab,
    /// Which route group the global Providers page has selected.
    selected_global_route_id: Option<String>,
    /// The gateway requests in the range selected on the Routing tab.
    gateway_requests: Vec<vibex_core::GatewayRequestSummary>,
    /// Recent requests kept separately for traffic summaries, which must not
    /// change when the Routing tab selects a historical day.
    gateway_traffic_requests: Vec<vibex_core::GatewayRequestSummary>,
    /// Live or one local calendar day from the gateway's seven-day ledger.
    gateway_request_range: GatewayRequestRange,
    /// Whether another cursor page exists for the selected range.
    gateway_requests_has_more: bool,
    /// Whether the selected range is waiting on its first or next page.
    gateway_requests_loading: bool,
    /// Invalidates an older request-list read when the range changes.
    gateway_requests_generation: u64,
    /// Requests the gateway is serving right now, newest last.
    ///
    /// The ledger draws them ahead of finished rows: a request that is still
    /// running is the answer to "what is happening" while the page is open,
    /// and it is gone from every later read once it finishes.
    gateway_inflight: Vec<vibex_core::GatewayInflight>,
    /// The request the route map is pinned to, picked from the request list.
    gateway_route_pinned: Option<vibex_core::RequestId>,
    /// What this window heard of each recent request while it ran: the
    /// members the gateway announced, in order. The live table keeps only the
    /// member a request is on now; the map needs the ones it left.
    gateway_route_trails: Vec<provider_workspace::GatewayRouteTrail>,
    /// A pending re-read of the request ledger after a request ended.
    gateway_requests_reload_task: Option<Task<()>>,
    /// The direct request-list read started by a range change or paging.
    gateway_request_load_task: Option<Task<()>>,
    /// The failover prompt a session is currently showing, if any.
    ///
    /// At most one at a time: two prompts would mean two held requests against
    /// one route, and whichever the user answered second would already have
    /// expired. A newer prompt replaces an older one, whose request then takes
    /// the countdown's default.
    gateway_failover_prompt: Option<vibex_core::GatewayFailoverPrompt>,
    /// A rejected limit field, shown beside the Key it belongs to.
    /// The gateway-wide token ceiling draft. Created on demand, like a Key's
    /// limits: a gateway with no ceiling has no field to leave empty.
    /// The window the draft is measured over. `None` means "the one already
    /// stored", so opening the page does not silently change it.
    /// A rejected token ceiling, shown under its field.
    gateway_token_limit_error: Option<String>,
    /// The one-shot wake-up for the soonest cooling Key. One at a time: a
    /// second timer would only repeat the first one's read.
    gateway_refresh_task: Option<Task<()>>,
    /// The display-name draft, open only while the header is editing.
    gateway_name_editing: bool,
    gateway_name_error: Option<String>,
    /// The Key whose stored value is being replaced, and the draft for it.
    /// Key values the user explicitly revealed, keyed by
    /// `model_provider_profile_id:credential_id`.
    ///
    /// Only an eye click fills this map; ordinary snapshots carry the masked
    /// hint. It is cleared whenever a fresh snapshot replaces the profile rows,
    /// so a replaced Secret cannot stay on screen.
    revealed_provider_keys: BTreeMap<String, String>,
    /// The Key whose reveal read is in flight, so its eye can show progress.
    revealing_provider_key: Option<String>,
    provider_key_reveal_task: Option<Task<()>>,
    /// Whether the Providers page is showing its own "new Provider" view.
    ///
    /// It replaces the detail pane rather than opening an overlay: the record
    /// is created here, beside the list it lands in, and the Agent dialog that
    /// used to own this form is a different question — which model source one
    /// Agent should use — that the global page must not ask.
    provider_create_page_open: bool,
    provider_detail_tab: ProviderDetailTab,
    route_group_detail_tab: RouteGroupDetailTab,
    /// The gateway detail's selected section, so its cards stay one page
    /// rather than a single long column.
    gateway_detail_tab: GatewayDetailTab,
    traffic_range: TrafficRange,
    provider_model_edit_id: Option<String>,
    /// The in-flight catalogue lookup for the model the inline editor has open.
    provider_model_capability_task: Option<Task<()>>,
    provider_endpoint_probes: Option<Vec<vibex_core::ModelProviderEndpointProbe>>,
    provider_endpoint_probes_profile: Option<vibex_core::ModelProviderProfileId>,
    /// Whether the Providers page is showing its own route-group editor.
    ///
    /// The page version is the same draft the Agent dialog authors, but it is
    /// drawn in the detail pane and saves a global record without binding any
    /// Agent — the reason the Providers page has a New button at all.
    route_group_page_open: bool,
    /// Whether the sidebar's suggested-group panel is currently open.
    ///
    /// Shown on the first visit before dismissal; once closed, it stays hidden
    /// by default on future visits until the reader explicitly opens it again.
    route_group_recommendations_open: bool,
    /// Whether the reader has previously closed the suggested-group panel.
    route_group_recommendations_dismissed: bool,
    /// Whether the Provider workspace's left column folds its Provider list.
    /// Whether the Provider workspace's left column folds its route groups.
    /// Whether the Provider column is in its multi-select mode.
    ///
    /// Selecting is a mode rather than a checkbox that always sits on a card:
    /// the usual gesture on the column is to open a record, and a checkbox
    /// competing with that click would make every card a two-target row.
    workspace_selecting: bool,
    /// The shared Providers the batch bar will act on while selecting.
    workspace_selected_providers: BTreeSet<String>,
    /// The route groups the batch bar will act on while selecting.
    workspace_selected_routes: BTreeSet<String>,
    /// The native configuration preview the import picker is showing.
    ///
    /// `None` means the picker is closed. The preview is read a real `preview()`
    /// call, so the rows the picker offers are the ones the authority would
    /// import, not a guess reconstructed from the snapshot.
    native_import_picker: Option<vibex_core::ProviderNativeImportPreview>,
    /// Why the picker has no rows, when the read itself was fine.
    ///
    /// A scoped read can legitimately find nothing — the Agent has no CC Switch
    /// record, or every one of them is already imported — and that sentence is
    /// more useful than an empty dialog.
    native_import_empty_note: Option<String>,
    /// Counts import reads, so a read that finishes after its dialog closed
    /// cannot fill a later, unrelated picker.
    native_import_generation: u64,
    /// The Agent the picker was opened from, if any.
    ///
    /// The list-level command imports for the machine and offers every item;
    /// the Agent card's command offers only that Agent's own configurations, so
    /// the same picker answers both questions without a second surface.
    native_import_target: Option<AgentId>,
    /// The revision of the route group the detail page's draft was loaded
    /// from, so the Members and Settings tabs reload when the record moves.
    /// The docked suggestion drawer's height, in logical pixels.
    route_group_recommendations_height: f32,
    /// The height of the sidebar region the drawer can occupy. Measured at
    /// prepaint so a restored height is clamped against the current window.
    /// The live seam drag, while the pointer holds the drawer's top edge.
    #[cfg(test)]
    route_group_recommendations_resize: Option<ManagementRouteGroupSuggestionsResizeState>,
    /// The catalogue's suggestion for the Model currently being edited.
    ///
    /// The fields it carries that the Model does not declare yet are filled in
    /// as soon as it arrives; adopted values keep the catalogue as their
    /// source, and the field's own control can still put a value back after an
    /// edit. A failed or missing lookup simply leaves this empty.
    model_capability_suggestion: Option<vibex_core::GatewayCapabilitySuggestion>,
    /// The in-flight catalogue lookup behind the Agent dialog's model settings.
    ///
    /// Kept apart from the Secret read's task: both may be in flight while the
    /// dialog opens, and sharing one slot let either answer cancel the other.
    model_capability_task: Option<Task<()>>,
    pairing: PairingContextProjection,
    pairing_workspace_id: Option<vibex_core::WorkspaceId>,
    loading: bool,
    details_ready: bool,
    mutation: Option<ManagementMutation>,
    agent_mutations: BTreeMap<String, ManagementMutation>,
    agent_install_trackers: BTreeMap<String, AgentInstallTracker>,
    error: Option<String>,
    notice: Option<String>,
    generation: u64,
    refresh_task: Option<Task<()>>,
    refresh_pending: bool,
    refresh_stage: ManagementRefreshStage,
    /// Whether the content stage that is running or starts next belongs to the
    /// first-load chain and should continue into the authoritative probe.
    refresh_full_after_content: bool,
    /// Provider/Agent pairs the page already paints as bound while the next
    /// snapshot is still in flight, with the legacy Profile the pill addresses.
    pending_provider_bindings: BTreeMap<(String, String), vibex_core::ProviderProfileId>,
    /// Provider/Agent pairs the page already paints as unbound while the next
    /// snapshot is still in flight.
    pending_provider_unbinds: BTreeSet<(String, String)>,
    /// Shared Providers the page already hides while the delete is in flight.
    pending_provider_deletes: BTreeSet<String>,
    agent_install_refresh_task: Option<Task<()>>,
    mutation_task: Option<Task<()>>,
    agent_mutation_tasks: BTreeMap<String, Task<()>>,
    agent_auth_task: Option<Task<()>>,
    agent_auth_operation_tasks: BTreeMap<String, Task<()>>,
    agent_auth_cancel_tasks: BTreeMap<String, Task<()>>,
    agent_auth_terminal_monitor_task: Option<Task<()>>,
    discover_agents_after_refresh: bool,
    mcp_import_open: bool,
    skill_import_open: bool,
    custom_agent_editor_open: bool,
    /// Whether the MCP server editor is showing.
    mcp_editor_open: bool,
    /// Server being edited; `None` while creating a new one.
    editing_mcp_server_id: Option<String>,
    mcp_transport_draft: vibex_core::McpServerTransportKind,
    mcp_scope_draft: vibex_core::McpServerScopeKind,
    mcp_name_draft: Entity<InputState>,
    mcp_command_draft: Entity<InputState>,
    mcp_args_draft: Entity<TextareaState>,
    mcp_url_draft: Entity<InputState>,
    mcp_env_draft: Entity<TextareaState>,
    mcp_headers_draft: Entity<TextareaState>,
    mcp_description_draft: Entity<InputState>,
    /// Whether the Skill editor is showing.
    skill_editor_open: bool,
    /// Skill being edited; `None` while creating a new one.
    editing_skill_id: Option<String>,
    skill_name_draft: Entity<InputState>,
    skill_description_draft: Entity<InputState>,
    skill_body_draft: Entity<TextareaState>,
    mcp_discovery: Option<vibex_core::McpServerDiscoveryResponse>,
    skill_discovery: Option<vibex_core::SkillDiscoveryResponse>,
    /// Whether the MCP market view is showing in place of the server list.
    mcp_market_open: bool,
    mcp_market_query: Entity<InputState>,
    /// The page of the index the grid is showing, as the runtime cut it.
    mcp_market_entries: Vec<vibex_core::McpMarketEntry>,
    /// Which page the grid is on. The runtime is asked for this page by offset,
    /// so the view never holds more than the screen it is showing.
    mcp_market_page: usize,
    /// Transport the grid is filtered to; `None` shows every kind.
    mcp_market_transport: Option<MarketTransportFilter>,
    /// True when the registry holds entries beyond the window on screen.
    mcp_market_has_more: bool,
    /// Cursor the next window of this question starts at.
    ///
    /// An opaque registry value, kept exactly as it arrived: paging is a
    /// request to the registry rather than a window this view widened itself.
    mcp_market_next_cursor: Option<String>,
    /// How many entries the registry matched for the current query and filter.
    /// The grid pages through this number rather than through whatever one
    /// request happened to return.
    mcp_market_total: usize,
    /// Entries whose picture is being fetched, so one card asks once.
    mcp_market_icon_pending: BTreeSet<String>,
    /// Skills whose owner avatar is being fetched, keyed by the picture URL.
    ///
    /// A Skill has no picture of its own — every Skill in one repository would
    /// show the same one — so the owner is what a card leads with, and the same
    /// owner is only fetched once.
    skill_market_icon_pending: BTreeSet<String>,
    mcp_market_loading: bool,
    mcp_market_error: Option<String>,
    mcp_market_effective_queries: Vec<String>,
    mcp_market_search_notice: Option<vibex_core::McpMarketSearchNotice>,
    /// Bumped for every market request, so a reply that lost the race cannot
    /// overwrite a newer one, and so the indexing poll stops with the view.
    mcp_market_generation: u64,
    /// The pending pause between a typed MCP query and its automatic search.
    mcp_market_auto_search_task: Option<Task<()>>,
    /// Counts every MCP query edit, so a timer overtaken by a newer edit does
    /// not search for a query the field no longer holds.
    mcp_market_auto_search_generation: u64,
    /// Entry the install form is configuring; `None` while browsing.
    mcp_market_install_target: Option<vibex_core::McpMarketEntry>,
    mcp_market_install_agents: BTreeSet<String>,
    /// Whether the Skill market view is showing in place of the Skill list.
    skill_market_open: bool,
    skill_market_query: Entity<InputState>,
    skill_market_entries: Vec<vibex_core::SkillMarketEntry>,
    /// What each listed Skill says of itself, by entry id.
    ///
    /// The catalog publishes no description with a result, so a card reads one
    /// once and keeps it: the same Skill appears on every page of a browse and
    /// on the search that follows it.
    skill_market_summaries: BTreeMap<String, String>,
    /// Entries whose summary is being read, so one card asks once.
    skill_market_summary_pending: BTreeSet<String>,
    /// Which page of the fetched window the grid is showing.
    skill_market_page: usize,
    skill_market_loading: bool,
    skill_market_error: Option<String>,
    /// Bumped for every Skill search, so a reply that lost the race cannot
    /// replace the results of a newer query or page.
    skill_market_generation: u64,
    /// The pending pause between a typed Skill query and its automatic search.
    skill_market_auto_search_task: Option<Task<()>>,
    /// Counts every Skill query edit, so a timer overtaken by a newer edit does
    /// not search for a query the field no longer holds.
    skill_market_auto_search_generation: u64,
    /// Ranking the browse list asks the registry for.
    skill_market_sort: vibex_core::SkillMarketSort,
    /// The cursor the registry handed back with the last page.
    ///
    /// It is an opaque registry value, so it is stored exactly as it arrived
    /// and echoed back untouched rather than reconstructed.
    skill_market_next_cursor: Option<String>,
    /// True while the next page is being appended to the list already shown.
    skill_market_loading_more: bool,
    /// Entry the install form is configuring; `None` while browsing.
    skill_market_install_target: Option<vibex_core::SkillMarketEntry>,
    skill_market_install_agents: BTreeSet<String>,
    /// The previewed document, held so install writes exactly what was shown.
    skill_market_document: Option<vibex_core::SkillMarketDocument>,
    skill_market_preview_loading: bool,
    /// The reader asked to install before the preview finished arriving.
    ///
    /// The install is what writes the bytes the preview discloses, so it can
    /// only run once the document is here. Wanting it while the folder is still
    /// being read is not a reason to make them wait at a disabled button, so the
    /// click is remembered and the install starts the moment the document
    /// lands.
    skill_market_install_armed: bool,
    mcp_validation: Option<(String, String, bool)>,
    skill_validation: Option<(String, String, bool)>,
    selected_agent_id: Option<String>,
    /// Which built-in tool panels each Agent receives, as the workbench's
    /// settings currently answer.
    ///
    /// Kept as the view's own copy rather than read off the runtime so the
    /// cards render the same on a paired seat, which has no local manager to
    /// ask; the workbench pushes the list here whenever it changes.
    agent_tools: vibex_core::AgentToolPreferences,
    /// Desktop managed Agent update settings mirrored from the workbench so
    /// each managed Agent card can render and edit per-Agent overrides.
    agent_update_settings: vibex_core::AgentUpdateSettings,
    /// Whether computer use is set up and running on this authority.
    ///
    /// Until it is, a per-Agent computer switch cannot mean anything — the
    /// runtime-wide switch and the installed driver are what gate the feature —
    /// so the icon routes to the settings page instead of flipping.
    computer_tools_ready: bool,
    selected_provider_profile_id: Option<String>,
    /// Which route group the Agent's Provider card has selected.
    ///
    /// A route-group row answers the same question a Provider row does — which
    /// model source this card is describing — so it takes the same selected
    /// state instead of reporting itself only through a badge. The two ids are
    /// kept apart because only one list may own the selection at a time.
    selected_agent_route_id: Option<String>,
    agent_auth_scope: Option<(String, Option<String>)>,
    agent_auth_catalog: Option<AgentAuthCatalog>,
    agent_auth_context: Option<AgentAuthContext>,
    agent_auth_model_catalog: Option<AgentAuthModelCatalogSnapshot>,
    agent_auth_logout_preview: Option<AgentAuthContextLogoutPreview>,
    agent_auth_reauthentication: bool,
    agent_auth_loading: bool,
    agent_auth_error: Option<String>,
    agent_auth_generation: u64,
    agent_auth_inputs: BTreeMap<String, Entity<InputState>>,
    agent_auth_clear_values: BTreeSet<String>,
    agent_auth_operations: BTreeMap<String, AgentAuthPendingOperation>,
    agent_auth_terminal: Option<TerminalAuthActionDescriptor>,
    agent_auth_terminal_surface: Option<(String, Entity<TerminalSurface>)>,
    /// Terminal id whose authoritative session is being fetched for attach.
    agent_auth_terminal_surface_pending: Option<String>,
    agent_auth_terminal_surface_task: Option<Task<()>>,
    agent_auth_terminal_state: Option<AgentAuthTerminalState>,
    agent_auth_browser_handoff_task: Option<Task<()>>,
    agent_auth_browser_handoff: Option<AgentAuthBrowserHandoff>,
    agent_auth_browser_handoff_operation_id: Option<AgentAuthenticationOperationId>,
    agent_auth_callback_bridge: Option<crate::agent_auth_bridge::LocalOAuthCallbackBridge>,
    agent_auth_callback_bridge_error: Option<String>,
    agent_auth_callback_submitting: bool,
    agent_auth_callback_submit_task: Option<Task<()>>,
    agent_auth_callback_submit_error: Option<String>,
    /// The order the Agent page's route-group rows were last dragged into.
    ///
    /// Keyed by `agent_id:model_route_id`: one Agent's list must not reorder a
    /// group because another Agent dragged it. A route without an entry keeps
    /// the name order it had before the first drag.
    route_group_display_order: BTreeMap<String, i64>,
    /// The member row being dragged inside the open route-group draft.
    ///
    /// The draft is not saved while the drag runs, so the order is local: the
    /// preview list is the only record and Save writes it.
    selected_mcp_id: Option<String>,
    selected_skill_id: Option<String>,
    /// The in-flight read that fills the API key field for the NSH Agent modal.
    profile_secret_task: Option<Task<()>>,
    prompt_name: Entity<InputState>,
    /// The Prompt body, edited with the Markdown grammar.
    prompt_body: Entity<EditorState>,
    /// The Prompt the editor holds, or `None` while it is creating one.
    ///
    /// The sidebar list and the form read the same value, so selecting a row,
    /// starting a new Prompt, and deleting the open one are one transition
    /// instead of three states that can disagree.
    selected_prompt_id: Option<String>,
    plugins: controller_plugins::PluginCenterHostState,
    nsh: nsh_bridge::ManagementNshState,
    _subscriptions: Vec<gpui::Subscription>,
}

impl EventEmitter<ManagementEvent> for ManagementCenter {}

impl ManagementCenter {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mcp_market_query = cx.new(|cx| {
            InputState::new(window, cx).placeholder(management_locale_text(
                "Search the MCP market",
                "搜索 MCP 市场",
                "搜尋 MCP 市場",
            ))
        });
        let skill_market_query = cx.new(|cx| {
            InputState::new(window, cx).placeholder(management_locale_text(
                "Search the Skill market",
                "搜索 Skill 市场",
                "搜尋 Skill 市場",
            ))
        });
        let mcp_name_draft = cx.new(|cx| {
            InputState::new(window, cx).placeholder(management_locale_text(
                "Server name, for example filesystem",
                "服务名称，例如 filesystem",
                "服務名稱，例如 filesystem",
            ))
        });
        let mcp_command_draft = cx.new(|cx| {
            InputState::new(window, cx).placeholder(management_locale_text(
                "Command, for example npx",
                "命令，例如 npx",
                "命令，例如 npx",
            ))
        });
        let mcp_args_draft = cx.new(|cx| {
            TextareaState::new(window, cx).placeholder(management_locale_text(
                "Arguments, one per line",
                "参数，每行一个",
                "參數，每行一個",
            ))
        });
        let mcp_url_draft =
            cx.new(|cx| InputState::new(window, cx).placeholder("https://example.test/mcp"));
        let mcp_env_draft = cx.new(|cx| {
            TextareaState::new(window, cx).placeholder(management_locale_text(
                "Environment: KEY=value, one per line (optional)",
                "环境变量：KEY=value，每行一个（选填）",
                "環境變數：KEY=value，每行一個（選填）",
            ))
        });
        let mcp_headers_draft = cx.new(|cx| {
            TextareaState::new(window, cx).placeholder(management_locale_text(
                "Headers: Name: value, one per line (optional)",
                "请求头：Name: value，每行一个（选填）",
                "請求標頭：Name: value，每行一個（選填）",
            ))
        });
        let mcp_description_draft = cx.new(|cx| {
            InputState::new(window, cx).placeholder(management_locale_text(
                "Description (optional)",
                "描述（选填）",
                "描述（選填）",
            ))
        });
        let skill_name_draft = cx.new(|cx| {
            InputState::new(window, cx).placeholder(management_locale_text(
                "Skill name",
                "Skill 名称",
                "Skill 名稱",
            ))
        });
        let skill_description_draft = cx.new(|cx| {
            InputState::new(window, cx).placeholder(management_locale_text(
                "Description shown to the Agent (optional)",
                "展示给 Agent 的描述（选填）",
                "展示給 Agent 的描述（選填）",
            ))
        });
        let skill_body_draft = cx.new(|cx| {
            TextareaState::new(window, cx).placeholder(management_locale_text(
                "Skill instructions.",
                "Skill 说明。",
                "Skill 說明。",
            ))
        });
        // Both Prompt fields stay empty: the examples that used to be seeded
        // as values are placeholders now, so nothing a user did not type can
        // be mistaken for content or saved by accident.
        let prompt_name = cx.new(|cx| {
            InputState::new(window, cx).placeholder(management_locale_text(
                "e.g. Review command",
                "例如 检查命令",
                "例如 檢查命令",
            ))
        });
        // A Prompt body is Markdown, so it is written in the component's
        // source editor with the Markdown grammar rather than a plain
        // textarea: the headings, lists, fenced blocks and emphasis the
        // composer inserts are already marked up in the source being written.
        let prompt_body = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("markdown")
                .line_number(false)
                .folding(false)
                .indent_guides(false)
                .soft_wrap(true)
                .placeholder(management_locale_text(
                    "e.g. Review this workspace",
                    "例如 检查此工作区",
                    "例如 檢查此工作區",
                ))
        });
        let subscriptions = vec![
            // Typing runs the market search after a short pause; Enter asks
            // immediately. Both fields are the same control, so the keystroke
            // cannot work in one and be missing in the other.
            cx.subscribe_in(
                &mcp_market_query,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => this.schedule_mcp_market_auto_search(cx),
                    InputEvent::PressEnter { .. } => {
                        this.search_mcp_market(window, cx);
                        cx.stop_propagation();
                    }
                    InputEvent::Focus | InputEvent::Blur => {}
                },
            ),
            cx.subscribe_in(
                &skill_market_query,
                window,
                |this, _, event: &InputEvent, _window, cx| match event {
                    InputEvent::Change => this.schedule_skill_market_auto_search(cx),
                    InputEvent::PressEnter { .. } => {
                        this.search_skill_market(cx);
                        cx.stop_propagation();
                    }
                    InputEvent::Focus | InputEvent::Blur => {}
                },
            ),
            cx.subscribe(&mcp_name_draft, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.subscribe(&mcp_command_draft, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.subscribe(&mcp_args_draft, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.subscribe(&mcp_url_draft, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.subscribe(&mcp_description_draft, |_, _, _: &InputEvent, cx| {
                cx.notify()
            }),
            cx.subscribe(&skill_name_draft, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.subscribe(&skill_description_draft, |_, _, _: &InputEvent, cx| {
                cx.notify()
            }),
            cx.subscribe(&prompt_name, |this, _, event: &InputEvent, cx| {
                if !management_input_changed(event) {
                    return;
                }
                this.sync_prompt_draft_dirty(cx);
                cx.notify();
            }),
            cx.subscribe(&prompt_body, |this, _, event: &InputEvent, cx| {
                if !management_input_changed(event) {
                    return;
                }
                this.sync_prompt_draft_dirty(cx);
                cx.notify();
            }),
        ];
        Self {
            runtime: None,
            local_home_dir: None,
            authority_storage_key: None,
            backend: None,
            terminal_transport: None,
            navigation: ManagementNavigation::default(),
            snapshot: ProviderCenterSnapshot::default(),
            agent_ordering: AgentOrdering::default(),
            provider_profiles: Vec::new(),
            model_provider_agent_ids: BTreeSet::new(),
            native_import_preview: None,
            native_import_picker: None,
            native_import_empty_note: None,
            native_import_generation: 0,
            native_import_target: None,
            agent_profile_states: Vec::new(),
            provider_display_order: BTreeMap::new(),
            projection_states: Vec::new(),
            projection_editor: AgentProviderBindingEditorState::default(),
            health_summaries: Vec::new(),
            pairing: PairingContextProjection::new(None, None, "current_checkout"),
            pairing_workspace_id: None,
            loading: false,
            details_ready: false,
            mutation: None,
            agent_mutations: BTreeMap::new(),
            agent_install_trackers: BTreeMap::new(),
            error: None,
            notice: None,
            generation: 0,
            refresh_task: None,
            refresh_pending: false,
            refresh_stage: ManagementRefreshStage::Idle,
            refresh_full_after_content: false,
            pending_provider_bindings: BTreeMap::new(),
            pending_provider_unbinds: BTreeSet::new(),
            pending_provider_deletes: BTreeSet::new(),
            agent_install_refresh_task: None,
            mutation_task: None,
            agent_mutation_tasks: BTreeMap::new(),
            agent_auth_task: None,
            agent_auth_operation_tasks: BTreeMap::new(),
            agent_auth_cancel_tasks: BTreeMap::new(),
            agent_auth_terminal_monitor_task: None,
            discover_agents_after_refresh: false,
            mcp_import_open: false,
            mcp_editor_open: false,
            editing_mcp_server_id: None,
            mcp_transport_draft: vibex_core::McpServerTransportKind::Stdio,
            mcp_scope_draft: vibex_core::McpServerScopeKind::User,
            mcp_name_draft,
            mcp_command_draft,
            mcp_args_draft,
            mcp_url_draft,
            mcp_env_draft,
            mcp_headers_draft,
            mcp_description_draft,
            skill_editor_open: false,
            editing_skill_id: None,
            skill_name_draft,
            skill_description_draft,
            skill_body_draft,
            skill_import_open: false,
            custom_agent_editor_open: false,
            mcp_discovery: None,
            skill_discovery: None,
            mcp_market_open: false,
            mcp_market_query,
            mcp_market_entries: Vec::new(),
            mcp_market_page: 1,
            mcp_market_transport: None,
            mcp_market_has_more: false,
            mcp_market_next_cursor: None,
            mcp_market_total: 0,
            mcp_market_icon_pending: BTreeSet::new(),
            skill_market_icon_pending: BTreeSet::new(),
            mcp_market_loading: false,
            mcp_market_error: None,
            mcp_market_effective_queries: Vec::new(),
            mcp_market_search_notice: None,
            mcp_market_generation: 0,
            mcp_market_auto_search_task: None,
            mcp_market_auto_search_generation: 0,
            mcp_market_install_target: None,
            mcp_market_install_agents: BTreeSet::new(),
            skill_market_open: false,
            skill_market_query,
            skill_market_entries: Vec::new(),
            skill_market_summaries: BTreeMap::new(),
            skill_market_summary_pending: BTreeSet::new(),
            skill_market_page: 1,
            skill_market_loading: false,
            skill_market_error: None,
            skill_market_generation: 0,
            skill_market_auto_search_task: None,
            skill_market_auto_search_generation: 0,
            skill_market_sort: vibex_core::SkillMarketSort::Recommended,
            skill_market_next_cursor: None,
            skill_market_loading_more: false,
            skill_market_install_target: None,
            skill_market_install_agents: BTreeSet::new(),
            skill_market_document: None,
            skill_market_preview_loading: false,
            skill_market_install_armed: false,
            mcp_validation: None,
            skill_validation: None,
            route_group_display_order: BTreeMap::new(),
            selected_agent_id: None,
            agent_tools: vibex_core::AgentToolPreferences::default(),
            agent_update_settings: vibex_core::AgentUpdateSettings::default(),
            computer_tools_ready: false,
            selected_provider_profile_id: None,
            selected_agent_route_id: None,
            agent_auth_scope: None,
            agent_auth_catalog: None,
            agent_auth_context: None,
            agent_auth_model_catalog: None,
            agent_auth_logout_preview: None,
            agent_auth_reauthentication: false,
            agent_auth_loading: false,
            agent_auth_error: None,
            agent_auth_generation: 0,
            agent_auth_inputs: BTreeMap::new(),
            agent_auth_clear_values: BTreeSet::new(),
            agent_auth_operations: BTreeMap::new(),
            agent_auth_terminal: None,
            agent_auth_terminal_surface: None,
            agent_auth_terminal_surface_pending: None,
            agent_auth_terminal_surface_task: None,
            agent_auth_terminal_state: None,
            agent_auth_browser_handoff_task: None,
            agent_auth_browser_handoff: None,
            agent_auth_browser_handoff_operation_id: None,
            agent_auth_callback_bridge: None,
            agent_auth_callback_bridge_error: None,
            agent_auth_callback_submitting: false,
            agent_auth_callback_submit_task: None,
            agent_auth_callback_submit_error: None,
            selected_mcp_id: None,
            selected_skill_id: None,
            gateway: vibex_core::GatewaySnapshot::default(),
            providers: Vec::new(),
            provider_bindings: Vec::new(),
            model_routes: Vec::new(),
            agent_model_route_bindings: Vec::new(),
            agent_model_source_defaults: Vec::new(),
            gateway_requests: Vec::new(),
            gateway_traffic_requests: Vec::new(),
            gateway_request_range: GatewayRequestRange::Live,
            gateway_requests_has_more: false,
            gateway_requests_loading: false,
            gateway_requests_generation: 0,
            gateway_inflight: Vec::new(),
            gateway_route_pinned: None,
            gateway_route_trails: Vec::new(),
            gateway_requests_reload_task: None,
            gateway_request_load_task: None,
            gateway_failover_prompt: None,
            gateway_token_limit_error: None,
            gateway_refresh_task: None,
            gateway_name_editing: false,
            gateway_name_error: None,
            revealed_provider_keys: BTreeMap::new(),
            revealing_provider_key: None,
            provider_key_reveal_task: None,
            provider_create_page_open: false,
            provider_detail_tab: ProviderDetailTab::Overview,
            route_group_detail_tab: RouteGroupDetailTab::Overview,
            gateway_detail_tab: GatewayDetailTab::Overview,
            traffic_range: TrafficRange::Day,
            provider_model_edit_id: None,
            provider_model_capability_task: None,
            provider_endpoint_probes: None,
            provider_endpoint_probes_profile: None,
            route_group_page_open: false,
            route_group_recommendations_open: true,
            route_group_recommendations_dismissed: false,
            workspace_selecting: false,
            workspace_selected_providers: BTreeSet::new(),
            workspace_selected_routes: BTreeSet::new(),
            route_group_recommendations_height: MANAGEMENT_ROUTE_GROUP_SUGGESTIONS_DEFAULT_HEIGHT,
            #[cfg(test)]
            route_group_recommendations_resize: None,
            model_capability_suggestion: None,
            model_capability_task: None,
            selected_global_provider_id: None,
            catalog_status: None,
            #[cfg(test)]
            provider_list_filter: ProviderListFilter::All,
            #[cfg(test)]
            provider_sort: ProviderSort::Name,
            provider_favorites: BTreeSet::new(),
            provider_favorites_path: None,
            dismissed_user_presets: BTreeSet::new(),
            dismissed_user_presets_path: None,
            providers_sidebar_tab: ProviderSidebarTab::Providers,
            selected_global_route_id: None,
            profile_secret_task: None,
            prompt_name,
            prompt_body,
            selected_prompt_id: None,
            plugins: controller_plugins::PluginCenterHostState::default(),
            nsh: nsh_bridge::ManagementNshState::default(),
            _subscriptions: subscriptions,
        }
    }

    /// Clears cached data, in-flight tasks, and transient modals from the
    /// previous authority across every Config Center section so switching
    /// instances never leaks stale UI or lets an older authority's async reply
    /// overwrite the newly bound instance.
    fn reset_for_instance_switch(&mut self, cx: &mut Context<Self>) {
        if self.plugins.theme_preview.is_some() {
            self.revert_plugin_theme_preview(None, cx);
        }
        self.generation = self.generation.saturating_add(1);
        self.refresh_pending = false;
        self.refresh_stage = ManagementRefreshStage::Idle;
        self.refresh_full_after_content = false;
        // Leave `loading = false` here so the immediately following `refresh(cx)`
        // enters `start_agent_refresh(cx)` instead of mistaking this reset for an
        // in-flight load. `start_agent_refresh(cx)` sets `loading = true` and
        // notifies synchronously on the same tick.
        self.loading = false;
        self.details_ready = false;
        self.refresh_task = None;
        self.mutation = None;
        self.mutation_task = None;
        self.agent_mutations.clear();
        self.agent_mutation_tasks.clear();
        self.agent_install_refresh_task = None;
        self.agent_install_trackers.clear();
        self.discover_agents_after_refresh = false;
        self.custom_agent_editor_open = false;

        // Core snapshot & Providers / Gateway state
        self.snapshot = ProviderCenterSnapshot::default();
        self.provider_profiles.clear();
        self.model_provider_agent_ids.clear();
        self.native_import_preview = None;
        self.agent_profile_states.clear();
        self.provider_display_order.clear();
        self.projection_states.clear();
        self.health_summaries.clear();
        self.gateway = vibex_core::GatewaySnapshot::default();
        self.gateway_requests.clear();
        self.gateway_traffic_requests.clear();
        self.gateway_requests_has_more = false;
        self.gateway_requests_loading = false;
        self.gateway_requests_generation = self.gateway_requests_generation.saturating_add(1);
        self.gateway_inflight.clear();
        self.gateway_route_pinned = None;
        self.gateway_route_trails.clear();
        self.gateway_requests_reload_task = None;
        self.gateway_request_load_task = None;
        self.gateway_failover_prompt = None;
        self.gateway_token_limit_error = None;
        self.gateway_refresh_task = None;
        self.gateway_name_editing = false;
        self.gateway_name_error = None;
        self.provider_favorites.clear();
        self.provider_favorites_path = None;
        self.dismissed_user_presets.clear();
        self.dismissed_user_presets_path = None;
        self.providers.clear();
        self.provider_bindings.clear();
        self.model_routes.clear();
        self.agent_model_route_bindings.clear();
        self.agent_model_source_defaults.clear();
        self.selected_global_provider_id = None;
        self.selected_global_route_id = None;
        self.selected_agent_id = None;
        self.selected_provider_profile_id = None;
        self.selected_agent_route_id = None;
        self.selected_mcp_id = None;
        self.selected_skill_id = None;
        self.selected_prompt_id = None;
        self.navigation
            .mark_dirty(ManagementSection::PromptsHooks, false);
        self.navigation.mark_dirty(ManagementSection::Mcp, false);
        self.navigation.mark_dirty(ManagementSection::Skills, false);
        self.nsh.pending_discard_section = None;
        self.nsh.mcp_pending_discard_section = None;
        self.nsh.skill_pending_discard_section = None;
        self.catalog_status = None;
        self.revealed_provider_keys.clear();
        self.revealing_provider_key = None;
        self.provider_key_reveal_task = None;
        self.profile_secret_task = None;
        self.provider_create_page_open = false;
        self.route_group_page_open = false;
        self.provider_model_edit_id = None;
        self.provider_model_capability_task = None;
        self.provider_endpoint_probes = None;
        self.provider_endpoint_probes_profile = None;
        self.model_capability_suggestion = None;
        self.model_capability_task = None;
        self.pending_provider_bindings.clear();
        self.pending_provider_unbinds.clear();
        self.pending_provider_deletes.clear();
        self.workspace_selecting = false;
        self.workspace_selected_providers.clear();
        self.workspace_selected_routes.clear();
        self.native_import_picker = None;
        self.native_import_empty_note = None;
        self.native_import_generation = self.native_import_generation.wrapping_add(1);
        self.native_import_target = None;

        // MCP / Skill / Prompt transient editors, discoveries, and markets
        self.mcp_import_open = false;
        self.mcp_editor_open = false;
        self.editing_mcp_server_id = None;
        self.mcp_discovery = None;
        self.mcp_validation = None;
        self.mcp_market_entries.clear();
        self.mcp_market_total = 0;
        self.mcp_market_page = 1;
        self.mcp_market_has_more = false;
        self.mcp_market_next_cursor = None;
        self.mcp_market_effective_queries.clear();
        self.mcp_market_search_notice = None;
        self.mcp_market_icon_pending.clear();
        self.mcp_market_loading = false;
        self.mcp_market_error = None;
        self.mcp_market_generation = self.mcp_market_generation.wrapping_add(1);
        self.cancel_mcp_market_auto_search();
        self.mcp_market_install_target = None;

        self.skill_import_open = false;
        self.skill_editor_open = false;
        self.editing_skill_id = None;
        self.skill_discovery = None;
        self.skill_validation = None;
        self.skill_market_entries.clear();
        self.skill_market_page = 1;
        self.skill_market_loading = false;
        self.skill_market_error = None;
        self.skill_market_generation = self.skill_market_generation.wrapping_add(1);
        self.cancel_skill_market_auto_search();
        self.skill_market_next_cursor = None;
        self.skill_market_loading_more = false;
        self.skill_market_install_target = None;
        self.skill_market_document = None;
        self.skill_market_preview_loading = false;
        self.skill_market_install_armed = false;
        self.skill_market_icon_pending.clear();

        // Plugins & NSH bridge caches / modals
        self.plugins.reset_for_instance_switch();
        self.nsh.agent_detail_open = false;
        self.nsh.agent_provider_modal.open = false;
        self.nsh.native_import_modal_open = false;
        self.nsh.auth_terminal_modal_open = false;
        self.nsh.last_auth_terminal_id = None;
        self.nsh.model_import_modal = None;
        self.nsh.model_import_catalog.clear();
        self.nsh.create_preset_id = None;
        self.nsh.create_fetching_models = false;
        self.nsh.create_fetch_generation = self.nsh.create_fetch_generation.wrapping_add(1);
        self.nsh.create_fetched_models.clear();
        self.nsh.market_icon_data_uris.clear();
        self.nsh.bump_prompt_editor();

        // Agent authentication flows
        self.agent_auth_generation = self.agent_auth_generation.saturating_add(1);
        self.agent_auth_task = None;
        self.agent_auth_operations.clear();
        self.agent_auth_operation_tasks.clear();
        self.agent_auth_cancel_tasks.clear();
        self.agent_auth_terminal_monitor_task = None;
        self.clear_agent_auth_terminal(cx);
        self.agent_auth_terminal_surface = None;
        self.agent_auth_terminal_surface_pending = None;
        self.agent_auth_terminal_surface_task = None;
        self.agent_auth_browser_handoff_task = None;
        self.agent_auth_browser_handoff = None;
        self.agent_auth_browser_handoff_operation_id = None;
        self.agent_auth_callback_bridge = None;
        self.agent_auth_callback_bridge_error = None;
        self.agent_auth_callback_submitting = false;
        self.agent_auth_callback_submit_task = None;
        self.agent_auth_callback_submit_error = None;
        self.agent_auth_scope = None;
        self.agent_auth_catalog = None;
        self.agent_auth_context = None;
        self.agent_auth_model_catalog = None;
        self.agent_auth_logout_preview = None;
        self.agent_auth_reauthentication = false;
        self.agent_auth_error = None;
        self.agent_auth_inputs.clear();
        self.agent_auth_clear_values.clear();

        self.error = None;
        self.notice = None;
        self.nsh.clear_inline_feedback();
        cx.notify();
    }

    /// Re-hydrates all Config Center data for the newly bound authority:
    /// core Agents/Providers/MCP/Skills/Prompts snapshot, installed plugin
    /// state (for nav badges & Discover installed status), plus whichever
    /// secondary view is currently active on screen.
    fn rehydrate_for_bound_authority(&mut self, cx: &mut Context<Self>) {
        self.refresh(cx);
        match self.navigation.active {
            ManagementSection::Plugins => self.open_plugins_section(cx),
            ManagementSection::Mcp => {
                self.refresh_plugins_installed(cx);
                if self.mcp_market_open {
                    self.open_mcp_market(cx);
                }
            }
            ManagementSection::Skills => {
                self.refresh_plugins_installed(cx);
                if self.skill_market_open {
                    self.open_skill_market(cx);
                }
            }
            ManagementSection::PromptsHooks => {
                self.refresh_plugins_installed(cx);
                self.nsh.bump_prompt_editor();
            }
            _ => {
                self.refresh_plugins_installed(cx);
            }
        }
    }

    /// Records the local desktop home directory so live theme try-on previews
    /// can always stage Theme Pack v2 assets locally even when the active
    /// management scope is bound to a paired remote authority.
    pub fn set_local_home_dir(&mut self, home_dir: PathBuf) {
        self.local_home_dir = Some(home_dir);
    }

    pub fn set_authority_storage_key(&mut self, key: Option<String>) {
        self.authority_storage_key = key;
    }

    /// Installs the authority-agnostic backend handle.
    ///
    /// A local authority also installs `runtime`; a paired remote authority
    /// installs only this, and every section reads the capabilities it needs
    /// from the facade instead of assuming a local runtime exists.
    pub fn set_backend(&mut self, backend: BackendFacade, cx: &mut Context<Self>) {
        self.runtime = None;
        self.terminal_transport = Some(Arc::new(RemoteTerminalTransport::new(
            backend.terminal().clone(),
            gpui_tokio::Tokio::handle(cx),
        )));
        self.backend = Some(backend);
        self.reset_for_instance_switch(cx);
        self.rehydrate_for_bound_authority(cx);
    }

    /// Adopt the shared Agent ordering maintained by the workbench so the
    /// Agent sidebar matches the new-session selector.
    pub fn set_agent_ordering(&mut self, ordering: AgentOrdering, cx: &mut Context<Self>) {
        if self.agent_ordering != ordering {
            self.agent_ordering = ordering;
            cx.notify();
        }
    }

    /// Adopt the workbench's per-Agent built-in tool answers.
    ///
    /// `computer_ready` says whether computer use is set up on the authority
    /// this view is attached to; the cards need it because an icon that cannot
    /// flip yet has to route to the settings page instead.
    pub fn set_agent_tools(
        &mut self,
        agent_tools: vibex_core::AgentToolPreferences,
        computer_ready: bool,
        cx: &mut Context<Self>,
    ) {
        if self.agent_tools == agent_tools && self.computer_tools_ready == computer_ready {
            return;
        }
        self.agent_tools = agent_tools;
        self.computer_tools_ready = computer_ready;
        cx.notify();
    }

    /// Flip one Agent's built-in tool panel.
    ///
    /// The view updates the list it renders so the glyph changes on the same
    /// frame as the click, and reports the intent; the workbench persists it
    /// and is the one that tells the runtime.
    fn toggle_agent_tool(
        &mut self,
        agent_id: String,
        tool: vibex_core::AgentBuiltinTool,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        self.agent_tools.set_enabled(&agent_id, tool, enabled);
        cx.emit(ManagementEvent::AgentToolToggled {
            agent_id,
            tool,
            enabled,
        });
        cx.notify();
    }

    pub fn set_agent_update_settings(
        &mut self,
        settings: vibex_core::AgentUpdateSettings,
        cx: &mut Context<Self>,
    ) {
        if self.agent_update_settings == settings {
            return;
        }
        self.agent_update_settings = settings;
        cx.notify();
    }

    fn emit_agent_update_policy(
        &mut self,
        agent_id: String,
        mutate: impl FnOnce(&mut vibex_core::AgentPerAgentUpdatePolicy),
        cx: &mut Context<Self>,
    ) {
        let mut policy = self
            .agent_update_settings
            .agent_overrides
            .get(&agent_id)
            .cloned()
            .unwrap_or_default();
        mutate(&mut policy);
        let stored =
            if policy.mode_override.is_none() && !policy.pinned && policy.ignored_version.is_none()
            {
                self.agent_update_settings.agent_overrides.remove(&agent_id);
                None
            } else {
                self.agent_update_settings
                    .agent_overrides
                    .insert(agent_id.clone(), policy.clone());
                Some(policy)
            };
        cx.emit(ManagementEvent::AgentUpdatePolicyChanged {
            agent_id,
            policy: stored,
        });
        cx.notify();
    }

    fn set_agent_update_mode_override(
        &mut self,
        agent_id: String,
        mode_override: Option<vibex_core::AgentAutoUpdateMode>,
        cx: &mut Context<Self>,
    ) {
        self.emit_agent_update_policy(
            agent_id,
            |policy| {
                policy.mode_override = mode_override;
            },
            cx,
        );
    }

    fn set_agent_update_pinned(&mut self, agent_id: String, pinned: bool, cx: &mut Context<Self>) {
        self.emit_agent_update_policy(
            agent_id,
            |policy| {
                policy.pinned = pinned;
            },
            cx,
        );
    }

    fn clear_agent_skipped_version(&mut self, agent_id: String, cx: &mut Context<Self>) {
        self.emit_agent_update_policy(
            agent_id,
            |policy| {
                policy.ignored_version = None;
            },
            cx,
        );
    }

    pub fn set_runtime(&mut self, runtime: Arc<DesktopRuntime>, cx: &mut Context<Self>) {
        let local_facade = Arc::new(vibex_backend::NativeBackend::new(runtime.clone())).facade();
        self.set_local_authority(local_facade, runtime, cx);
    }

    /// Binds a local runtime together with its already-constructed facade in a
    /// single authority switch, avoiding a redundant reset and database refresh
    /// that calling `set_backend` followed by `set_runtime` would trigger.
    pub fn set_local_authority(
        &mut self,
        backend: BackendFacade,
        runtime: Arc<DesktopRuntime>,
        cx: &mut Context<Self>,
    ) {
        // A local authority serves the sign-in terminal from the in-process
        // manager; installing the runtime therefore replaces the transport a
        // preceding `set_backend` installed for a paired authority.
        self.terminal_transport = Some(Arc::new(LocalTerminalTransport::new(
            runtime.terminals().manager(),
        )));
        let runtime_changed = self
            .runtime
            .as_ref()
            .is_none_or(|current| !Arc::ptr_eq(current, &runtime));
        self.backend = Some(backend);
        if runtime_changed {
            self.reset_for_instance_switch(cx);
        }
        self.local_home_dir = Some(runtime.config().home_dir.clone());
        self.authority_storage_key = None;
        self.runtime = Some(runtime);
        self.error = None;
        self.notice = None;
        if runtime_changed || (self.snapshot.agents.is_empty() && !self.loading) {
            self.rehydrate_for_bound_authority(cx);
        }
    }

    pub fn sync_locale(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.prompt_name.update(cx, |input, cx| {
            input.set_placeholder(
                locale::text("e.g. Review command", "例如 检查命令", "例如 檢查命令"),
                window,
                cx,
            )
        });
        // The Prompt body is the Markdown editor, so it cannot share the
        // single-line placeholder above.
        self.prompt_body.update(cx, |input, cx| {
            input.set_placeholder(
                locale::text(
                    "e.g. Review this workspace",
                    "例如 检查此工作区",
                    "例如 檢查此工作區",
                ),
                window,
                cx,
            )
        });
        cx.notify();
    }

    pub fn clear_runtime(&mut self, cx: &mut Context<Self>) {
        self.clear_agent_auth_terminal(cx);
        self.nsh.stop(cx);
        self.nsh.market_icon_data_uris.clear();
        self.plugins.reset_for_instance_switch();
        self.runtime = None;
        self.backend = None;
        self.generation = self.generation.saturating_add(1);
        self.loading = false;
        self.details_ready = false;
        self.refresh_pending = false;
        self.refresh_stage = ManagementRefreshStage::Idle;
        self.refresh_full_after_content = false;
        self.pending_provider_bindings.clear();
        self.pending_provider_unbinds.clear();
        self.pending_provider_deletes.clear();
        self.agent_install_refresh_task = None;
        self.agent_install_trackers.clear();
        self.agent_auth_generation = self.agent_auth_generation.saturating_add(1);
        self.agent_auth_loading = false;
        self.agent_auth_scope = None;
        self.agent_auth_catalog = None;
        self.agent_auth_context = None;
        self.agent_auth_model_catalog = None;
        self.agent_auth_logout_preview = None;
        self.agent_auth_reauthentication = false;
        self.agent_auth_error = None;
        self.agent_auth_inputs.clear();
        self.agent_auth_clear_values.clear();
        self.discover_agents_after_refresh = false;
        self.mcp_import_open = false;
        self.skill_import_open = false;
        self.mcp_discovery = None;
        self.skill_discovery = None;
        self.native_import_preview = None;
        self.nsh.native_import_modal_open = false;
        self.nsh.agent_provider_modal.open = false;
        self.native_import_picker = None;
        self.native_import_empty_note = None;
        self.native_import_generation = self.native_import_generation.wrapping_add(1);
        self.native_import_target = None;
        self.workspace_selecting = false;
        self.workspace_selected_providers.clear();
        self.workspace_selected_routes.clear();
        self.notice = Some(
            management_locale_text(
                "Management runtime is not connected",
                "配置中心运行时未连接",
                "配置中心執行階段未連線",
            )
            .to_string(),
        );
        cx.notify();
    }

    pub fn request_local_agent_discovery(&mut self, cx: &mut Context<Self>) {
        self.navigation.active = ManagementSection::Agents;
        self.discover_agents_after_refresh = true;
        if !self.loading {
            self.discover_agents_after_refresh = false;
            self.discover_local_agents(cx);
        } else {
            cx.notify();
        }
    }

    pub fn show_agent_authentication(&mut self, agent_id: AgentId, cx: &mut Context<Self>) {
        self.navigation.active = ManagementSection::Agents;
        self.custom_agent_editor_open = false;
        self.nsh.agent_detail_open = true;
        let agent_id = agent_id.as_str().to_string();
        if self.selected_agent_id.as_deref() == Some(agent_id.as_str()) {
            self.selected_provider_profile_id = None;
            self.load_agent_auth(true, cx);
        } else {
            self.select_management_agent(agent_id, cx);
        }
        cx.notify();
    }

    pub fn set_pairing_context(
        &mut self,
        workspace: Option<String>,
        workspace_id: Option<vibex_core::WorkspaceId>,
        session_id: Option<String>,
        mode: impl Into<String>,
        cx: &mut Context<Self>,
    ) {
        self.set_pairing_context_inner(workspace, workspace_id, session_id, mode, true, cx);
    }

    pub fn set_pairing_context_without_refresh(
        &mut self,
        workspace: Option<String>,
        workspace_id: Option<vibex_core::WorkspaceId>,
        session_id: Option<String>,
        mode: impl Into<String>,
        cx: &mut Context<Self>,
    ) {
        self.set_pairing_context_inner(workspace, workspace_id, session_id, mode, false, cx);
    }

    fn set_pairing_context_inner(
        &mut self,
        workspace: Option<String>,
        workspace_id: Option<vibex_core::WorkspaceId>,
        session_id: Option<String>,
        mode: impl Into<String>,
        refresh_if_changed: bool,
        cx: &mut Context<Self>,
    ) {
        let default_scope_changed = self.pairing_workspace_id != workspace_id;
        self.pairing = PairingContextProjection::new(workspace, session_id, mode);
        self.pairing_workspace_id = workspace_id;
        if refresh_if_changed && default_scope_changed && self.backend.is_some() {
            self.refresh(cx);
        } else {
            cx.notify();
        }
    }

    fn select_management_agent(&mut self, agent_id: String, cx: &mut Context<Self>) {
        if self.selected_agent_id.as_deref() == Some(agent_id.as_str()) {
            self.schedule_agent_install_refresh(cx);
            return;
        }
        self.custom_agent_editor_open = false;
        self.selected_agent_id = Some(agent_id);
        self.selected_provider_profile_id = None;
        self.sync_projection_editor();
        self.load_agent_auth(false, cx);
        self.schedule_agent_install_refresh(cx);
        cx.notify();
    }

    fn select_provider_profile(&mut self, profile_id: String, cx: &mut Context<Self>) {
        if self.selected_provider_profile_id.as_deref() == Some(profile_id.as_str()) {
            return;
        }
        self.selected_provider_profile_id = Some(profile_id);
        // One row is selected per card, and choosing a Provider answers the
        // question a route group's row was answering.
        self.selected_agent_route_id = None;
        self.sync_projection_editor();
        cx.notify();
    }

    /// Selects one route-group row on the Agent's Provider card.
    ///
    /// It clears the Provider selection for the same reason the Provider path
    /// clears this one: the two lists sit under one heading and a second
    /// highlighted row would say two rows are the card's subject.
    fn select_agent_route_group(&mut self, route_id: String, cx: &mut Context<Self>) {
        if self.selected_agent_route_id.as_deref() == Some(route_id.as_str()) {
            return;
        }
        self.selected_agent_route_id = Some(route_id);
        self.selected_provider_profile_id = None;
        self.sync_projection_editor();
        cx.notify();
    }

    /// Makes a bound route group the one this Agent launches through.
    ///
    /// Binding does not choose among the Agent's groups; the default is a
    /// separate flag on the binding. The row's check is that choice, so it
    /// writes through the same command the Provider row's check writes the
    /// default Profile with.
    fn set_default_agent_route_group(
        &mut self,
        route_id: vibex_core::ModelRouteId,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(agent_id) = self
            .selected_agent_id
            .clone()
            .and_then(|agent_id| vibex_core::AgentId::parse(agent_id).ok())
        else {
            return;
        };
        if self.mutation.is_some() {
            return;
        }
        let active_locale = locale::current_locale();
        self.error = None;
        self.mutation = Some(ManagementMutation::Gateway);
        let this = cx.entity();
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = management_off_thread(cx, async move {
                backend
                    .management()
                    .set_agent_default_model_route(vibex_backend::MutationRequest::new(
                        vibex_core::AgentModelRouteDefaultRequest {
                            agent_id,
                            model_route_id: route_id,
                        },
                    ))
                    .await
            })
            .await;
            this.update(cx, |this, cx| {
                this.mutation = None;
                match outcome {
                    Ok(()) => {
                        this.notice = Some(
                            management_locale_text_for(
                                active_locale,
                                "Default route group updated",
                                "默认路由组已更新",
                                "預設路由組已更新",
                            )
                            .to_string(),
                        );
                        this.refresh(cx);
                    }
                    Err(error) => {
                        this.error = Some(format!("{}: {}", error.code, error.message));
                        cx.notify();
                    }
                }
            });
        }));
    }

    fn current_agent_auth_scope(&self) -> Option<(String, Option<String>)> {
        let agent_id = self.selected_agent_id.as_ref()?;
        self.snapshot.agents.iter().find(|agent| {
            agent.id.as_str() == agent_id
                && agent.added
                && agent.enabled
                && !management_agent_installation_pending(agent.added, &agent.managed_install)
        })?;
        Some((agent_id.clone(), None))
    }

    fn load_agent_auth(&mut self, force: bool, cx: &mut Context<Self>) {
        let Some(scope) = self.current_agent_auth_scope() else {
            self.agent_auth_generation = self.agent_auth_generation.saturating_add(1);
            self.agent_auth_scope = None;
            self.agent_auth_catalog = None;
            self.agent_auth_context = None;
            self.agent_auth_model_catalog = None;
            self.agent_auth_logout_preview = None;
            self.agent_auth_reauthentication = false;
            self.agent_auth_loading = false;
            self.agent_auth_error = None;
            self.agent_auth_inputs.clear();
            self.agent_auth_clear_values.clear();
            self.clear_agent_auth_terminal(cx);
            cx.notify();
            return;
        };
        if self.agent_auth_scope.as_ref() == Some(&scope)
            && self.agent_auth_terminal_state == Some(AgentAuthTerminalState::Running)
        {
            return;
        }
        if !force
            && self.agent_auth_scope.as_ref() == Some(&scope)
            && (self.agent_auth_loading || self.agent_auth_catalog.is_some())
        {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Ok(agent_id) = AgentId::parse(scope.0.clone()) else {
            return;
        };
        let scope_changed = self.agent_auth_scope.as_ref() != Some(&scope);
        self.agent_auth_generation = self.agent_auth_generation.saturating_add(1);
        let generation = self.agent_auth_generation;
        self.agent_auth_scope = Some(scope.clone());
        self.agent_auth_loading = true;
        self.agent_auth_error = None;
        if scope_changed {
            self.agent_auth_catalog = None;
            self.agent_auth_context = None;
            self.agent_auth_model_catalog = None;
            self.agent_auth_logout_preview = None;
            self.agent_auth_reauthentication = false;
            self.agent_auth_inputs.clear();
            self.agent_auth_clear_values.clear();
            self.clear_agent_auth_terminal(cx);
        }
        let entity = cx.weak_entity();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let context = backend
                .agent()
                .ensure_default_agent_auth_context(MutationRequest::new(agent_id.clone()))
                .await
                .map_err(crate::app::remote_error_into_vibex)?;
            let catalog = if force {
                backend
                    .agent()
                    .refresh_agent_auth_methods(MutationRequest::new(agent_id))
                    .await
                    .map_err(crate::app::remote_error_into_vibex)?
            } else {
                backend
                    .agent()
                    .list_agent_auth_methods(agent_id)
                    .await
                    .map_err(crate::app::remote_error_into_vibex)?
            };
            Ok::<_, VibexError>((catalog, Some(context)))
        });
        self.agent_auth_task = Some(cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                if this.agent_auth_generation != generation
                    || this.agent_auth_scope.as_ref() != Some(&scope)
                {
                    return;
                }
                this.agent_auth_loading = false;
                match outcome {
                    Ok(Ok((catalog, context))) => {
                        let reauthentication_still_available =
                            context.as_ref().is_some_and(|context| {
                                context.status == AgentAuthContextStatus::Authenticated
                            }) && agent_auth_catalog_supports_reauthentication(&catalog);
                        this.agent_auth_catalog = Some(catalog);
                        this.agent_auth_context = context;
                        this.agent_auth_logout_preview = None;
                        if !reauthentication_still_available {
                            this.agent_auth_reauthentication = false;
                        }
                        this.agent_auth_error = None;
                        this.agent_auth_inputs.clear();
                        this.agent_auth_clear_values.clear();
                    }
                    Ok(Err(error)) => {
                        this.agent_auth_catalog = None;
                        this.agent_auth_context = None;
                        this.agent_auth_reauthentication = false;
                        this.agent_auth_error = Some(format_agent_auth_error(&error));
                    }
                    Err(error) => {
                        this.agent_auth_catalog = None;
                        this.agent_auth_context = None;
                        this.agent_auth_reauthentication = false;
                        this.agent_auth_error = Some(format!(
                            "{}: {error}",
                            management_error_text(
                                "Authentication discovery failed",
                                "认证方式发现失败",
                                "驗證方式探索失敗",
                            )
                        ));
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn ensure_agent_auth_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_provider_profile_id.is_none() {
            self.agent_auth_inputs.clear();
            self.agent_auth_clear_values.clear();
            return;
        }
        let specs = self
            .agent_auth_catalog
            .as_ref()
            .into_iter()
            .flat_map(|catalog| catalog.methods.iter())
            .filter(|method| method.kind == AgentAuthMethodKind::Environment)
            .flat_map(|method| {
                method.environment.iter().map(move |variable| {
                    (
                        agent_auth_input_key(&method.id, &variable.name),
                        variable.secret,
                        variable.configured,
                    )
                })
            })
            .collect::<Vec<_>>();
        let active_keys = specs
            .iter()
            .map(|(key, _, _)| key.clone())
            .collect::<BTreeSet<_>>();
        self.agent_auth_inputs
            .retain(|key, _| active_keys.contains(key));
        self.agent_auth_clear_values
            .retain(|key| active_keys.contains(key));
        for (key, secret, configured) in specs {
            if self.agent_auth_inputs.contains_key(&key) {
                continue;
            }
            let placeholder = if configured {
                management_locale_text(
                    "Configured - leave blank to keep",
                    "已配置，留空则保持不变",
                    "已設定，留空則保持不變",
                )
            } else {
                management_locale_text("Enter value", "输入凭据", "輸入憑證")
            };
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .masked(secret)
            });
            let input_for_subscription = input.clone();
            let key_for_subscription = key.clone();
            self._subscriptions
                .push(cx.subscribe(&input, move |this, _, _: &InputEvent, cx| {
                    if !input_for_subscription.read(cx).value().trim().is_empty() {
                        this.agent_auth_clear_values.remove(&key_for_subscription);
                    }
                    cx.notify();
                }));
            self.agent_auth_inputs.insert(key, input);
        }
    }

    fn toggle_agent_auth_clear(&mut self, key: String, cx: &mut Context<Self>) {
        if !self.agent_auth_clear_values.remove(&key) {
            self.agent_auth_clear_values.insert(key);
        }
        cx.notify();
    }

    fn begin_agent_reauthentication(&mut self, cx: &mut Context<Self>) {
        let can_reauthenticate = self
            .agent_auth_context
            .as_ref()
            .is_some_and(|context| context.status == AgentAuthContextStatus::Authenticated)
            && self
                .agent_auth_catalog
                .as_ref()
                .is_some_and(agent_auth_catalog_supports_reauthentication);
        if !can_reauthenticate {
            return;
        }
        self.agent_auth_logout_preview = None;
        self.agent_auth_reauthentication = true;
        self.agent_auth_error = None;
        self.clear_agent_auth_terminal(cx);
        cx.notify();
    }

    fn cancel_agent_reauthentication(&mut self, cx: &mut Context<Self>) {
        self.agent_auth_reauthentication = false;
        cx.notify();
    }

    fn authenticate_agent_context(
        &mut self,
        method_id: String,
        scope: (String, Option<String>),
        cx: &mut Context<Self>,
    ) {
        let (Some(backend), Some(context), Some(method)) = (
            self.backend.clone(),
            self.agent_auth_context.clone(),
            self.agent_auth_catalog.as_ref().and_then(|catalog| {
                catalog
                    .methods
                    .iter()
                    .find(|method| method.id == method_id)
                    .cloned()
            }),
        ) else {
            return;
        };
        if method.effect == AgentAuthMethodEffect::RequiresProviderProfile {
            self.agent_auth_error = Some(
                management_error_text(
                    "This sign-in method requires a model provider configuration",
                    "此登录方式需要模型供应商配置",
                    "此登入方式需要模型供應商設定",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }
        let agent_id_key = context.agent_id.as_str().to_string();
        if self.mutation.is_some() || self.agent_mutations.contains_key(&agent_id_key) {
            return;
        }
        let generation = self.agent_auth_generation;
        let operation_id = AgentAuthenticationOperationId::new();
        let mutation = ManagementMutation::AgentAuth {
            agent_id: agent_id_key.clone(),
            action: method.id.clone(),
        };
        self.agent_mutations
            .insert(agent_id_key.clone(), mutation.clone());
        self.agent_auth_operations.insert(
            agent_id_key.clone(),
            AgentAuthPendingOperation {
                operation_id: operation_id.clone(),
                scope: scope.clone(),
                method_id: method.id.clone(),
                phase: AgentAuthOperationPhase::Running,
                auth_context: Some((context.id.clone(), context.revision)),
            },
        );
        self.agent_auth_logout_preview = None;
        self.agent_auth_error = None;
        let active_locale = locale::current_locale();
        let entity = cx.weak_entity();
        let backend_for_callback = backend.clone();
        let Some(transport_for_callback) = self.terminal_transport.clone() else {
            return;
        };
        let is_remote = self.runtime.is_none();
        self.clear_agent_auth_browser_bridge();
        if is_remote {
            self.start_agent_auth_browser_handoff_monitor(
                backend_for_callback.clone(),
                scope.clone(),
                generation,
                operation_id.clone(),
                cx,
            );
        }
        let scope_for_callback = scope.clone();
        let operation_id_for_request = operation_id.clone();
        let operation_id_for_callback = operation_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .authenticate_agent_context(MutationRequest::new(
                    AgentAuthContextAuthenticateRequest {
                        operation_id: operation_id_for_request,
                        auth_context_id: context.id,
                        expected_context_revision: context.revision,
                        method_id: method.id,
                        client_handles_browser: is_remote,
                    },
                ))
                .await
                .map_err(crate::app::remote_error_into_vibex)
        });
        let completed_mutation = mutation;
        let agent_id_for_callback = agent_id_key.clone();
        let task = cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                let operation_is_registered = this
                    .agent_auth_operations
                    .get(&agent_id_for_callback)
                    .is_some_and(|operation| operation.operation_id == operation_id_for_callback);
                let scope_is_current = agent_auth_scope_matches(
                    this.agent_auth_generation,
                    this.agent_auth_scope.as_ref(),
                    generation,
                    &scope_for_callback,
                );
                let interactive = matches!(
                    &outcome,
                    Ok(Ok(result)) if result.terminal.is_some()
                );
                if operation_is_registered && !(interactive && scope_is_current) {
                    this.agent_auth_operations.remove(&agent_id_for_callback);
                }
                if this.agent_mutations.get(&agent_id_for_callback) == Some(&completed_mutation) {
                    this.agent_mutations.remove(&agent_id_for_callback);
                }
                if !operation_is_registered || !scope_is_current {
                    if this.agent_auth_browser_handoff_operation_id.as_ref()
                        == Some(&operation_id_for_callback)
                    {
                        this.clear_agent_auth_browser_bridge();
                    }
                    if let Ok(Ok(result)) = &outcome
                        && let Some(terminal_id) = result
                            .terminal
                            .as_ref()
                            .and_then(|terminal| terminal.terminal_id.clone())
                    {
                        let transport = transport_for_callback.clone();
                        gpui_tokio::Tokio::spawn(cx, async move {
                            let _ = transport.close_terminal(&terminal_id).await;
                        })
                        .detach();
                    }
                    cx.notify();
                    return;
                }
                match outcome {
                    Ok(Ok(result)) => {
                        this.agent_auth_context = Some(result.context);
                        this.agent_auth_model_catalog = result.model_catalog;
                        this.agent_auth_error = None;
                        let terminal_id = result
                            .terminal
                            .as_ref()
                            .and_then(|terminal| terminal.terminal_id.clone());
                        if let Some(terminal) = result.terminal {
                            this.clear_agent_auth_terminal_only(cx);
                            this.agent_auth_terminal = Some(terminal);
                            if let Some(terminal_id) = terminal_id {
                                this.start_agent_auth_context_terminal_monitor(
                                    backend_for_callback.clone(),
                                    transport_for_callback.clone(),
                                    scope_for_callback.clone(),
                                    generation,
                                    operation_id_for_callback.clone(),
                                    terminal_id,
                                    active_locale,
                                    cx,
                                );
                                this.notice = Some(
                                    management_locale_text_for(
                                        active_locale,
                                        "Interactive sign-in terminal opened",
                                        "交互式登录终端已打开",
                                        "互動式登入終端已開啟",
                                    )
                                    .to_string(),
                                );
                            } else {
                                if this.agent_auth_browser_handoff_operation_id.as_ref()
                                    == Some(&operation_id_for_callback)
                                {
                                    this.clear_agent_auth_browser_bridge();
                                }
                                this.agent_auth_terminal_state =
                                    Some(AgentAuthTerminalState::Failed);
                                this.agent_auth_error = Some(
                                    "agent_terminal_auth_terminal_missing: Interactive authentication terminal was not created"
                                        .to_string(),
                                );
                            }
                        } else {
                            if this.agent_auth_browser_handoff_operation_id.as_ref()
                                == Some(&operation_id_for_callback)
                            {
                                this.clear_agent_auth_browser_bridge();
                            }
                            this.agent_auth_reauthentication = false;
                            this.notice = Some(
                                management_locale_text_for(
                                    active_locale,
                                    "Agent account verified",
                                    "Agent 账户已验证",
                                    "Agent 帳戶已驗證",
                                )
                                .to_string(),
                            );
                        }
                    }
                    Ok(Err(error)) if error.code == "agent_authentication_cancelled" => {
                        if this.agent_auth_browser_handoff_operation_id.as_ref()
                            == Some(&operation_id_for_callback)
                        {
                            this.clear_agent_auth_browser_bridge();
                        }
                        this.agent_auth_error = None;
                        this.notice = Some(
                            management_locale_text_for(
                                active_locale,
                                "Agent authentication stopped",
                                "已终止 Agent 登录认证",
                                "已終止 Agent 登入驗證",
                            )
                            .to_string(),
                        );
                    }
                    Ok(Err(error)) => {
                        if this.agent_auth_browser_handoff_operation_id.as_ref()
                            == Some(&operation_id_for_callback)
                        {
                            this.clear_agent_auth_browser_bridge();
                        }
                        this.agent_auth_error = Some(format_agent_auth_error(&error));
                        this.refresh_agent_auth_context_preserving_error(
                            scope_for_callback.clone(),
                            generation,
                            cx,
                        );
                    }
                    Err(error) => {
                        if this.agent_auth_browser_handoff_operation_id.as_ref()
                            == Some(&operation_id_for_callback)
                        {
                            this.clear_agent_auth_browser_bridge();
                        }
                        this.agent_auth_error = Some(format!(
                            "{}: {error}",
                            management_error_text(
                                "Authentication action failed",
                                "认证操作失败",
                                "驗證操作失敗",
                            )
                        ));
                        this.refresh_agent_auth_context_preserving_error(
                            scope_for_callback.clone(),
                            generation,
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        });
        self.agent_auth_operation_tasks
            .retain(|_, existing| !existing.is_ready());
        self.agent_auth_operation_tasks.insert(agent_id_key, task);
        cx.notify();
    }

    /// Re-fetches the latest `AgentAuthContext` (including any server-side
    /// revision bump from a failed verification or concurrent mutation) without
    /// wiping `self.agent_auth_error`, so the next user retry submits the fresh
    /// revision instead of failing with `agent_auth_context_revision_conflict`.
    fn refresh_agent_auth_context_preserving_error(
        &mut self,
        scope: (String, Option<String>),
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        if scope.1.is_some() {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Ok(agent_id) = AgentId::parse(scope.0.clone()) else {
            return;
        };
        let entity = cx.weak_entity();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .ensure_default_agent_auth_context(MutationRequest::new(agent_id))
                .await
                .map_err(crate::app::remote_error_into_vibex)
        });
        cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                if !agent_auth_scope_matches(
                    this.agent_auth_generation,
                    this.agent_auth_scope.as_ref(),
                    generation,
                    &scope,
                ) {
                    return;
                }
                if let Ok(Ok(context)) = outcome {
                    if context.status != AgentAuthContextStatus::Authenticated {
                        this.agent_auth_reauthentication = false;
                    }
                    this.agent_auth_context = Some(context);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn authenticate_agent(&mut self, method_id: String, cx: &mut Context<Self>) {
        if self.mutation.is_some() {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(scope) = self.current_agent_auth_scope() else {
            return;
        };
        if scope.1.is_none() {
            self.authenticate_agent_context(method_id, scope, cx);
            return;
        }
        let Some(method) = self
            .agent_auth_catalog
            .as_ref()
            .and_then(|catalog| catalog.methods.iter().find(|method| method.id == method_id))
            .cloned()
        else {
            return;
        };
        let Ok(agent_id) = AgentId::parse(scope.0.clone()) else {
            return;
        };
        let agent_id_key = agent_id.as_str().to_string();
        if self.agent_mutations.contains_key(&agent_id_key) {
            return;
        }
        let provider_profile_id = scope
            .1
            .as_ref()
            .and_then(|profile_id| vibex_core::ProviderProfileId::parse(profile_id.clone()).ok());
        if method.kind == AgentAuthMethodKind::Environment && provider_profile_id.is_none() {
            self.agent_auth_error = Some(
                management_error_text(
                    "Select or create a Provider configuration before saving environment credentials",
                    "请先选择或创建模型供应商配置，再保存环境凭据",
                    "請先選擇或建立模型供應商設定，再儲存環境憑證",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }
        let values = method
            .environment
            .iter()
            .filter_map(|variable| {
                let key = agent_auth_input_key(&method.id, &variable.name);
                let value = self
                    .agent_auth_inputs
                    .get(&key)
                    .map(|input| input.read(cx).value().trim().to_string())
                    .filter(|value| !value.is_empty());
                let clear = self.agent_auth_clear_values.contains(&key);
                if variable.configured && value.is_none() && !clear {
                    return None;
                }
                Some(AgentAuthEnvironmentValue {
                    name: variable.name.clone(),
                    value,
                    secret: variable.secret,
                    optional: variable.optional,
                    clear,
                })
            })
            .collect::<Vec<_>>();
        let required_credential_cleared = values.iter().any(|value| value.clear && !value.optional);
        let generation = self.agent_auth_generation;
        let operation_id = AgentAuthenticationOperationId::new();
        let mutation = ManagementMutation::AgentAuth {
            agent_id: agent_id_key.clone(),
            action: method.id.clone(),
        };
        self.agent_mutations
            .insert(agent_id_key.clone(), mutation.clone());
        self.agent_auth_operations.insert(
            agent_id_key.clone(),
            AgentAuthPendingOperation {
                operation_id: operation_id.clone(),
                scope: scope.clone(),
                method_id: method.id.clone(),
                phase: AgentAuthOperationPhase::Running,
                auth_context: None,
            },
        );
        self.agent_auth_error = None;
        let active_locale = locale::current_locale();
        let entity = cx.weak_entity();
        let method_id_for_request = method.id.clone();
        let scope_for_callback = scope.clone();
        let backend_for_callback = backend.clone();
        let Some(transport_for_callback) = self.terminal_transport.clone() else {
            return;
        };
        let agent_id_for_monitor = agent_id.clone();
        let provider_profile_id_for_monitor = provider_profile_id.clone();
        let operation_id_for_request = operation_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            if method.kind == AgentAuthMethodKind::Environment && !values.is_empty() {
                backend
                    .agent()
                    .update_agent_auth_environment(MutationRequest::new(
                        AgentAuthEnvironmentUpdateRequest {
                            agent_id: agent_id.clone(),
                            provider_profile_id: provider_profile_id
                                .clone()
                                .expect("environment authentication profile was validated"),
                            method_id: method_id_for_request.clone(),
                            values,
                        },
                    ))
                    .await
                    .map_err(crate::app::remote_error_into_vibex)?;
            }
            if required_credential_cleared {
                let mut catalog = backend
                    .agent()
                    .refresh_agent_auth_methods(MutationRequest::new(agent_id.clone()))
                    .await
                    .map_err(crate::app::remote_error_into_vibex)?;
                catalog.status = AgentAuthStatus::AuthenticationRequired;
                return Ok::<_, VibexError>((catalog, None, true));
            }
            let result = backend
                .agent()
                .authenticate_agent(MutationRequest::new(AgentAuthenticateRequest {
                    operation_id: operation_id_for_request,
                    agent_id: agent_id.clone(),
                    provider_profile_id: provider_profile_id.clone(),
                    method_id: method_id_for_request,
                    extra_env: Vec::new(),
                    extra_env_unsets: Vec::new(),
                }))
                .await
                .map_err(crate::app::remote_error_into_vibex)?;
            let mut catalog = backend
                .agent()
                .refresh_agent_auth_methods(MutationRequest::new(agent_id.clone()))
                .await
                .map_err(crate::app::remote_error_into_vibex)?;
            catalog.status = if result.terminal.is_some() {
                AgentAuthStatus::Unknown
            } else {
                AgentAuthStatus::Authenticated
            };
            Ok::<_, VibexError>((catalog, result.terminal, false))
        });
        let completed_mutation = mutation;
        let agent_id_for_callback = agent_id_key.clone();
        let operation_id_for_callback = operation_id.clone();
        let task = cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                let operation_is_registered = this
                    .agent_auth_operations
                    .get(&agent_id_for_callback)
                    .is_some_and(|operation| operation.operation_id == operation_id_for_callback);
                let scope_is_current = agent_auth_scope_matches(
                    this.agent_auth_generation,
                    this.agent_auth_scope.as_ref(),
                    generation,
                    &scope_for_callback,
                );
                let interactive = matches!(
                    &outcome,
                    Ok(Ok((_, Some(terminal), _))) if terminal.terminal_id.is_some()
                );
                if operation_is_registered && !(interactive && scope_is_current) {
                    this.agent_auth_operations.remove(&agent_id_for_callback);
                }
                if this.agent_mutations.get(&agent_id_for_callback) == Some(&completed_mutation) {
                    this.agent_mutations.remove(&agent_id_for_callback);
                }
                if !operation_is_registered || !scope_is_current {
                    if let Ok(Ok((_, Some(terminal), _))) = &outcome
                        && let Some(terminal_id) = terminal.terminal_id.clone()
                    {
                        let transport = transport_for_callback.clone();
                        gpui_tokio::Tokio::spawn(cx, async move {
                            let _ = transport.close_terminal(&terminal_id).await;
                        })
                        .detach();
                    }
                    cx.notify();
                    return;
                }
                match outcome {
                    Ok(Ok((catalog, terminal, credential_removed))) => {
                        let terminal_started = terminal
                            .as_ref()
                            .is_some_and(|terminal| terminal.terminal_id.is_some());
                        this.agent_auth_catalog = Some(catalog);
                        this.agent_auth_error = None;
                        this.agent_auth_inputs.clear();
                        this.agent_auth_clear_values.clear();
                        if let Some(terminal) = terminal {
                            let terminal_id = terminal.terminal_id.clone();
                            this.clear_agent_auth_terminal(cx);
                            this.agent_auth_terminal = Some(terminal);
                            if let Some(terminal_id) = terminal_id {
                                this.start_agent_auth_terminal_monitor(
                                    backend_for_callback.clone(),
                                    transport_for_callback.clone(),
                                    scope_for_callback.clone(),
                                    generation,
                                    agent_id_for_monitor.clone(),
                                    provider_profile_id_for_monitor.clone(),
                                    operation_id_for_callback.clone(),
                                    terminal_id,
                                    active_locale,
                                    cx,
                                );
                            } else {
                                if let Some(catalog) = this.agent_auth_catalog.as_mut() {
                                    catalog.status = AgentAuthStatus::AuthenticationRequired;
                                }
                                this.agent_auth_terminal_state =
                                    Some(AgentAuthTerminalState::Failed);
                                this.agent_auth_error = Some(
                                    "agent_terminal_auth_terminal_missing: Interactive authentication terminal was not created"
                                        .to_string(),
                                );
                            }
                        }
                        this.notice = this.agent_auth_error.is_none().then(|| {
                            if credential_removed {
                                management_locale_text_for(
                                    active_locale,
                                    "Saved credential removed; sign-in is required",
                                    "已移除保存的凭据，需要重新登录",
                                    "已移除儲存的憑證，需要重新登入",
                                )
                            } else if terminal_started {
                                management_locale_text_for(
                                    active_locale,
                                    "Interactive sign-in terminal opened",
                                    "交互式登录终端已打开",
                                    "互動式登入終端已開啟",
                                )
                            } else {
                                management_locale_text_for(
                                    active_locale,
                                    "Agent authentication completed",
                                    "Agent 认证已完成",
                                    "Agent 驗證已完成",
                                )
                            }
                            .to_string()
                        });
                    }
                    Ok(Err(error)) if error.code == "agent_authentication_cancelled" => {
                        if let Some(catalog) = this.agent_auth_catalog.as_mut() {
                            catalog.status = AgentAuthStatus::AuthenticationRequired;
                        }
                        this.agent_auth_error = None;
                        this.notice = Some(
                            management_locale_text_for(
                                active_locale,
                                "Agent authentication stopped",
                                "已终止 Agent 登录认证",
                                "已終止 Agent 登入驗證",
                            )
                            .to_string(),
                        );
                    }
                    Ok(Err(error)) => {
                        this.agent_auth_error = Some(format_agent_auth_error(&error));
                    }
                    Err(error) => {
                        this.agent_auth_error = Some(format!(
                            "{}: {error}",
                            management_error_text(
                                "Authentication action failed",
                                "认证操作失败",
                                "驗證操作失敗",
                            )
                        ));
                    }
                }
                cx.notify();
            });
        });
        self.agent_auth_operation_tasks
            .retain(|_, existing| !existing.is_ready());
        self.agent_auth_operation_tasks.insert(agent_id_key, task);
        cx.notify();
    }

    fn cancel_agent_authentication(
        &mut self,
        agent_id: String,
        operation_id: AgentAuthenticationOperationId,
        cx: &mut Context<Self>,
    ) {
        let Some(operation) = self.agent_auth_operations.get_mut(&agent_id) else {
            return;
        };
        if operation.operation_id != operation_id
            || operation.phase == AgentAuthOperationPhase::Cancelling
        {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Ok(parsed_agent_id) = AgentId::parse(agent_id.clone()) else {
            return;
        };
        operation.phase = AgentAuthOperationPhase::Cancelling;
        let auth_context = operation.auth_context.clone();
        self.agent_auth_error = None;
        let request = AgentAuthenticationCancelRequest {
            operation_id: operation_id.clone(),
            agent_id: parsed_agent_id,
        };
        let operation_id_for_runner = operation_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            if let Some((auth_context_id, expected_context_revision)) = auth_context {
                backend
                    .agent()
                    .cancel_agent_context_authentication(MutationRequest::new(
                        AgentAuthContextCancelAuthenticationRequest {
                            operation_id: operation_id_for_runner,
                            auth_context_id,
                            expected_context_revision,
                        },
                    ))
                    .await
                    .map_err(crate::app::remote_error_into_vibex)?;
                return Ok::<_, VibexError>(true);
            }
            for attempt in 0..40 {
                if backend
                    .agent()
                    .cancel_agent_authentication(MutationRequest::new(request.clone()))
                    .await
                    .map_err(crate::app::remote_error_into_vibex)?
                {
                    return Ok::<_, VibexError>(true);
                }
                if attempt < 39 {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
            Ok(false)
        });
        let entity = cx.weak_entity();
        let agent_id_for_callback = agent_id.clone();
        let task = cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                let operation_is_registered = this
                    .agent_auth_operations
                    .get(&agent_id_for_callback)
                    .is_some_and(|operation| operation.operation_id == operation_id);
                if !operation_is_registered {
                    return;
                }
                match outcome {
                    Ok(Ok(true)) => {
                        this.agent_auth_operations.remove(&agent_id_for_callback);
                        this.clear_agent_auth_terminal(cx);
                        this.agent_auth_error = None;
                        this.notice = Some(
                            management_locale_text(
                                "Agent authentication stopped",
                                "已终止 Agent 登录认证",
                                "已終止 Agent 登入驗證",
                            )
                            .to_string(),
                        );
                    }
                    Ok(Ok(false)) => {
                        if let Some(operation) =
                            this.agent_auth_operations.get_mut(&agent_id_for_callback)
                        {
                            operation.phase = AgentAuthOperationPhase::Running;
                        }
                        this.agent_auth_error = Some(
                            "agent_authentication_cancel_not_found: Authentication operation could not be stopped"
                                .to_string(),
                        );
                    }
                    Ok(Err(error)) => {
                        if let Some(operation) =
                            this.agent_auth_operations.get_mut(&agent_id_for_callback)
                        {
                            operation.phase = AgentAuthOperationPhase::Running;
                        }
                        this.agent_auth_error = Some(format_agent_auth_error(&error));
                    }
                    Err(error) => {
                        if let Some(operation) =
                            this.agent_auth_operations.get_mut(&agent_id_for_callback)
                        {
                            operation.phase = AgentAuthOperationPhase::Running;
                        }
                        this.agent_auth_error = Some(format!(
                            "{}: {error}",
                            management_error_text(
                                "Stopping authentication failed",
                                "终止认证失败",
                                "終止驗證失敗",
                            )
                        ));
                    }
                }
                cx.notify();
            });
        });
        self.agent_auth_cancel_tasks
            .retain(|_, existing| !existing.is_ready());
        self.agent_auth_cancel_tasks.insert(agent_id, task);
        cx.notify();
    }

    fn verify_agent_auth_context(&mut self, cx: &mut Context<Self>) {
        let (Some(backend), Some(context), Some(scope)) = (
            self.backend.clone(),
            self.agent_auth_context.clone(),
            self.current_agent_auth_scope(),
        ) else {
            return;
        };
        let agent_id_key = context.agent_id.as_str().to_string();
        if self.mutation.is_some() || self.agent_mutations.contains_key(&agent_id_key) {
            return;
        }
        let generation = self.agent_auth_generation;
        let mutation = ManagementMutation::AgentAuth {
            agent_id: agent_id_key.clone(),
            action: "verify".to_string(),
        };
        self.agent_mutations
            .insert(agent_id_key.clone(), mutation.clone());
        self.agent_auth_error = None;
        self.agent_auth_logout_preview = None;
        let entity = cx.weak_entity();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .verify_agent_auth_context(MutationRequest::new(AgentAuthContextVerifyRequest {
                    auth_context_id: context.id,
                    expected_context_revision: context.revision,
                    operation_id: None,
                }))
                .await
                .map_err(crate::app::remote_error_into_vibex)
        });
        let completed_mutation = mutation;
        let agent_id_for_callback = agent_id_key.clone();
        let task = cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                let operation_is_registered =
                    this.agent_mutations.get(&agent_id_for_callback) == Some(&completed_mutation);
                if operation_is_registered {
                    this.agent_mutations.remove(&agent_id_for_callback);
                }
                if !operation_is_registered
                    || !agent_auth_scope_matches(
                        this.agent_auth_generation,
                        this.agent_auth_scope.as_ref(),
                        generation,
                        &scope,
                    )
                {
                    cx.notify();
                    return;
                }
                match outcome {
                    Ok(Ok(result)) => {
                        this.agent_auth_context = Some(result.context);
                        this.agent_auth_model_catalog = result.model_catalog;
                        this.agent_auth_error = None;
                        this.notice = Some(
                            management_locale_text(
                                "Agent account verified",
                                "Agent 账户已验证",
                                "Agent 帳戶已驗證",
                            )
                            .to_string(),
                        );
                    }
                    Ok(Err(error)) => {
                        this.agent_auth_error = Some(format_agent_auth_error(&error));
                        this.load_agent_auth(true, cx);
                    }
                    Err(error) => {
                        this.agent_auth_error = Some(format!(
                            "{}: {error}",
                            management_error_text(
                                "Account verification failed",
                                "账号验证失败",
                                "帳號驗證失敗",
                            )
                        ));
                    }
                }
                cx.notify();
            });
        });
        self.agent_mutation_tasks
            .retain(|_, existing| !existing.is_ready());
        self.agent_mutation_tasks.insert(agent_id_key, task);
        cx.notify();
    }

    fn refresh_agent_auth_models(&mut self, cx: &mut Context<Self>) {
        let (Some(backend), Some(context), Some(scope)) = (
            self.backend.clone(),
            self.agent_auth_context.clone(),
            self.current_agent_auth_scope(),
        ) else {
            return;
        };
        let agent_id_key = context.agent_id.as_str().to_string();
        if self.mutation.is_some() || self.agent_mutations.contains_key(&agent_id_key) {
            return;
        }
        let generation = self.agent_auth_generation;
        let mutation = ManagementMutation::AgentAuth {
            agent_id: agent_id_key.clone(),
            action: "refresh-models".to_string(),
        };
        self.agent_mutations
            .insert(agent_id_key.clone(), mutation.clone());
        self.agent_auth_error = None;
        let entity = cx.weak_entity();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .refresh_agent_auth_models(MutationRequest::new(
                    AgentAuthContextRefreshModelsRequest {
                        auth_context_id: context.id,
                        expected_context_revision: context.revision,
                    },
                ))
                .await
                .map_err(crate::app::remote_error_into_vibex)
        });
        let completed_mutation = mutation;
        let agent_id_for_callback = agent_id_key.clone();
        let task = cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                let operation_is_registered =
                    this.agent_mutations.get(&agent_id_for_callback) == Some(&completed_mutation);
                if operation_is_registered {
                    this.agent_mutations.remove(&agent_id_for_callback);
                }
                if !operation_is_registered
                    || !agent_auth_scope_matches(
                        this.agent_auth_generation,
                        this.agent_auth_scope.as_ref(),
                        generation,
                        &scope,
                    )
                {
                    cx.notify();
                    return;
                }
                match outcome {
                    Ok(Ok(result)) => {
                        let model_count = result
                            .model_catalog
                            .as_ref()
                            .map(|catalog| catalog.models.len())
                            .unwrap_or_default();
                        this.agent_auth_context = Some(result.context);
                        this.agent_auth_model_catalog = result.model_catalog;
                        this.agent_auth_error = None;
                        this.notice = Some(format!(
                            "{} ({model_count})",
                            management_locale_text(
                                "Agent account models refreshed",
                                "Agent 账户模型已刷新",
                                "Agent 帳戶模型已重新整理",
                            )
                        ));
                    }
                    Ok(Err(error)) => {
                        this.agent_auth_error = Some(format_agent_auth_error(&error));
                        this.load_agent_auth(true, cx);
                    }
                    Err(error) => {
                        this.agent_auth_error = Some(format!(
                            "{}: {error}",
                            management_error_text(
                                "Model refresh failed",
                                "模型刷新失败",
                                "模型重新整理失敗",
                            )
                        ));
                    }
                }
                cx.notify();
            });
        });
        self.agent_mutation_tasks
            .retain(|_, existing| !existing.is_ready());
        self.agent_mutation_tasks.insert(agent_id_key, task);
        cx.notify();
    }

    fn logout_agent(&mut self, cx: &mut Context<Self>) {
        if self.mutation.is_some() {
            return;
        }
        let (Some(backend), Some(scope)) = (self.backend.clone(), self.current_agent_auth_scope())
        else {
            return;
        };
        self.agent_auth_reauthentication = false;
        if scope.1.is_none() {
            self.preview_agent_auth_context_logout(scope, cx);
            return;
        }
        let Ok(agent_id) = AgentId::parse(scope.0.clone()) else {
            return;
        };
        let agent_id_key = agent_id.as_str().to_string();
        if self.agent_mutations.contains_key(&agent_id_key) {
            return;
        }
        let provider_profile_id = scope
            .1
            .as_ref()
            .and_then(|profile_id| vibex_core::ProviderProfileId::parse(profile_id.clone()).ok());
        let generation = self.agent_auth_generation;
        let mutation = ManagementMutation::AgentAuth {
            agent_id: agent_id_key.clone(),
            action: "logout".to_string(),
        };
        self.agent_mutations
            .insert(agent_id_key.clone(), mutation.clone());
        self.agent_auth_error = None;
        let active_locale = locale::current_locale();
        let entity = cx.weak_entity();
        let scope_for_callback = scope.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .logout_agent(MutationRequest::new(vibex_core::AgentLogoutRequest {
                    agent_id: agent_id.clone(),
                    provider_profile_id,
                }))
                .await
                .map_err(crate::app::remote_error_into_vibex)?;
            let mut catalog = backend
                .agent()
                .refresh_agent_auth_methods(MutationRequest::new(agent_id))
                .await
                .map_err(crate::app::remote_error_into_vibex)?;
            catalog.status = AgentAuthStatus::AuthenticationRequired;
            Ok::<_, VibexError>(catalog)
        });
        let completed_mutation = mutation;
        let agent_id_for_callback = agent_id_key.clone();
        let task = cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                let operation_is_registered =
                    this.agent_mutations.get(&agent_id_for_callback) == Some(&completed_mutation);
                if operation_is_registered {
                    this.agent_mutations.remove(&agent_id_for_callback);
                }
                let scope_is_current = agent_auth_scope_matches(
                    this.agent_auth_generation,
                    this.agent_auth_scope.as_ref(),
                    generation,
                    &scope_for_callback,
                );
                if !operation_is_registered || !scope_is_current {
                    cx.notify();
                    return;
                }
                match outcome {
                    Ok(Ok(catalog)) => {
                        this.agent_auth_catalog = Some(catalog);
                        this.clear_agent_auth_terminal(cx);
                        this.notice = Some(
                            management_locale_text_for(
                                active_locale,
                                "Agent signed out",
                                "Agent 已退出登录",
                                "Agent 已登出",
                            )
                            .to_string(),
                        );
                    }
                    Ok(Err(error)) => {
                        this.agent_auth_error = Some(format_agent_auth_error(&error));
                    }
                    Err(error) => {
                        this.agent_auth_error = Some(format!(
                            "{}: {error}",
                            management_error_text("Logout failed", "退出登录失败", "登出失敗",)
                        ));
                    }
                }
                cx.notify();
            });
        });
        self.agent_mutation_tasks
            .retain(|_, existing| !existing.is_ready());
        self.agent_mutation_tasks.insert(agent_id_key, task);
        cx.notify();
    }

    fn preview_agent_auth_context_logout(
        &mut self,
        scope: (String, Option<String>),
        cx: &mut Context<Self>,
    ) {
        let (Some(backend), Some(context)) =
            (self.backend.clone(), self.agent_auth_context.clone())
        else {
            return;
        };
        let agent_id_key = context.agent_id.as_str().to_string();
        if self.mutation.is_some() || self.agent_mutations.contains_key(&agent_id_key) {
            return;
        }
        let generation = self.agent_auth_generation;
        let mutation = ManagementMutation::AgentAuth {
            agent_id: agent_id_key.clone(),
            action: "logout-preview".to_string(),
        };
        self.agent_mutations
            .insert(agent_id_key.clone(), mutation.clone());
        self.agent_auth_error = None;
        let entity = cx.weak_entity();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .preview_agent_auth_logout(context.id)
                .await
                .map_err(crate::app::remote_error_into_vibex)
        });
        let completed_mutation = mutation;
        let agent_id_for_callback = agent_id_key.clone();
        let task = cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                let operation_is_registered =
                    this.agent_mutations.get(&agent_id_for_callback) == Some(&completed_mutation);
                if operation_is_registered {
                    this.agent_mutations.remove(&agent_id_for_callback);
                }
                if !operation_is_registered
                    || !agent_auth_scope_matches(
                        this.agent_auth_generation,
                        this.agent_auth_scope.as_ref(),
                        generation,
                        &scope,
                    )
                {
                    cx.notify();
                    return;
                }
                match outcome {
                    Ok(Ok(preview)) => {
                        this.agent_auth_logout_preview = Some(preview);
                        this.agent_auth_error = None;
                    }
                    Ok(Err(error)) => {
                        this.agent_auth_error = Some(format_agent_auth_error(&error));
                    }
                    Err(error) => {
                        this.agent_auth_error = Some(format!(
                            "{}: {error}",
                            management_error_text(
                                "Logout impact check failed",
                                "退出影响检查失败",
                                "登出影響檢查失敗",
                            )
                        ));
                    }
                }
                cx.notify();
            });
        });
        self.agent_mutation_tasks
            .retain(|_, existing| !existing.is_ready());
        self.agent_mutation_tasks.insert(agent_id_key, task);
        cx.notify();
    }

    fn cancel_agent_auth_context_logout(&mut self, cx: &mut Context<Self>) {
        self.agent_auth_logout_preview = None;
        cx.notify();
    }

    fn confirm_agent_auth_context_logout(&mut self, cx: &mut Context<Self>) {
        let (Some(backend), Some(preview), Some(scope)) = (
            self.backend.clone(),
            self.agent_auth_logout_preview.clone(),
            self.current_agent_auth_scope(),
        ) else {
            return;
        };
        let agent_id_key = preview.context.agent_id.as_str().to_string();
        if self.mutation.is_some() || self.agent_mutations.contains_key(&agent_id_key) {
            return;
        }
        let generation = self.agent_auth_generation;
        let mutation = ManagementMutation::AgentAuth {
            agent_id: agent_id_key.clone(),
            action: "logout".to_string(),
        };
        self.agent_mutations
            .insert(agent_id_key.clone(), mutation.clone());
        self.agent_auth_error = None;
        let active_locale = locale::current_locale();
        let affected_count = preview.affected_session_ids.len();
        let entity = cx.weak_entity();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .logout_agent_auth_context(MutationRequest::new(AgentAuthContextLogoutRequest {
                    auth_context_id: preview.context.id,
                    expected_context_revision: preview.context.revision,
                    confirmed_affected_session_count: affected_count,
                }))
                .await
                .map_err(crate::app::remote_error_into_vibex)
        });
        let completed_mutation = mutation;
        let agent_id_for_callback = agent_id_key.clone();
        let task = cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                let operation_is_registered =
                    this.agent_mutations.get(&agent_id_for_callback) == Some(&completed_mutation);
                if operation_is_registered {
                    this.agent_mutations.remove(&agent_id_for_callback);
                }
                if !operation_is_registered
                    || !agent_auth_scope_matches(
                        this.agent_auth_generation,
                        this.agent_auth_scope.as_ref(),
                        generation,
                        &scope,
                    )
                {
                    cx.notify();
                    return;
                }
                match outcome {
                    Ok(Ok(result)) => {
                        let affected_count = result.affected_session_ids.len();
                        this.agent_auth_context = Some(result.context);
                        this.agent_auth_model_catalog = None;
                        this.agent_auth_logout_preview = None;
                        this.clear_agent_auth_terminal(cx);
                        this.agent_auth_error = None;
                        this.notice = Some(format!(
                            "{} ({affected_count})",
                            management_locale_text_for(
                                active_locale,
                                "Agent account signed out; affected sessions",
                                "Agent 账户已退出；受影响会话数",
                                "Agent 帳戶已登出；受影響工作階段數",
                            )
                        ));
                    }
                    Ok(Err(error)) => {
                        this.agent_auth_error = Some(format_agent_auth_error(&error));
                    }
                    Err(error) => {
                        this.agent_auth_error = Some(format!(
                            "{}: {error}",
                            management_error_text("Logout failed", "退出登录失败", "登出失敗")
                        ));
                    }
                }
                cx.notify();
            });
        });
        self.agent_mutation_tasks
            .retain(|_, existing| !existing.is_ready());
        self.agent_mutation_tasks.insert(agent_id_key, task);
        cx.notify();
    }

    fn clear_agent_auth_terminal(&mut self, cx: &mut Context<Self>) {
        self.clear_agent_auth_browser_bridge();
        self.clear_agent_auth_terminal_only(cx);
    }

    fn clear_agent_auth_terminal_only(&mut self, cx: &mut Context<Self>) {
        self.agent_auth_terminal_monitor_task = None;
        self.agent_auth_terminal_surface_task = None;
        self.agent_auth_terminal_surface_pending = None;
        if let (Some(transport), Some(terminal_id)) = (
            self.terminal_transport.clone(),
            self.agent_auth_terminal
                .as_ref()
                .and_then(|terminal| terminal.terminal_id.clone()),
        ) {
            gpui_tokio::Tokio::spawn(cx, async move {
                let _ = transport.close_terminal(&terminal_id).await;
            })
            .detach();
        }
        self.agent_auth_terminal = None;
        self.agent_auth_terminal_surface = None;
        self.agent_auth_terminal_state = None;
    }

    fn clear_agent_auth_browser_bridge(&mut self) {
        self.agent_auth_browser_handoff_task = None;
        self.agent_auth_browser_handoff = None;
        self.agent_auth_browser_handoff_operation_id = None;
        self.agent_auth_callback_bridge = None;
        self.agent_auth_callback_bridge_error = None;
        self.agent_auth_callback_submitting = false;
        self.agent_auth_callback_submit_task = None;
        self.agent_auth_callback_submit_error = None;
    }

    fn start_agent_auth_browser_handoff_monitor(
        &mut self,
        backend: BackendFacade,
        scope: (String, Option<String>),
        generation: u64,
        operation_id: AgentAuthenticationOperationId,
        cx: &mut Context<Self>,
    ) {
        self.agent_auth_browser_handoff_operation_id = Some(operation_id.clone());
        let mut updates = crate::agent_auth_bridge::spawn_remote_auth_browser_handoff_poller(
            cx,
            backend,
            operation_id.clone(),
        );
        let entity = cx.weak_entity();
        self.agent_auth_browser_handoff_task = Some(cx.spawn(async move |_, cx| {
            while let Some(update) = updates.recv().await {
                let mut should_continue = true;
                let updated = entity.update(cx, |this, cx| {
                    if !agent_auth_scope_matches(
                        this.agent_auth_generation,
                        this.agent_auth_scope.as_ref(),
                        generation,
                        &scope,
                    ) || this.agent_auth_browser_handoff_operation_id.as_ref()
                        != Some(&operation_id)
                    {
                        should_continue = false;
                        return;
                    }
                    match update {
                        crate::agent_auth_bridge::RemoteAuthBrowserHandoffUpdate::Handoff {
                            handoff,
                            bridge,
                        } => {
                            if let Some(bridge_result) = bridge {
                                match bridge_result {
                                    Ok(active_bridge) => {
                                        this.agent_auth_callback_bridge = Some(active_bridge);
                                        this.agent_auth_callback_bridge_error = None;
                                    }
                                    Err(error) => {
                                        this.agent_auth_callback_bridge = None;
                                        this.agent_auth_callback_bridge_error = Some(error);
                                    }
                                }
                            } else if handoff.callback_port.is_none() {
                                this.agent_auth_callback_bridge = None;
                                this.agent_auth_callback_bridge_error = None;
                            }
                            let url_to_open = handoff.url.clone();
                            this.agent_auth_browser_handoff = Some(handoff);
                            this.open_agent_auth_link(url_to_open, cx);
                            cx.notify();
                        }
                        crate::agent_auth_bridge::RemoteAuthBrowserHandoffUpdate::Finished => {
                            should_continue = false;
                        }
                    }
                });
                if updated.is_err() || !should_continue {
                    break;
                }
            }
        }));
    }

    fn close_agent_auth_terminal(&mut self, cx: &mut Context<Self>) {
        if self.agent_auth_terminal_state == Some(AgentAuthTerminalState::Running)
            && let Some(agent_id) = self.selected_agent_id.clone()
            && let Some(operation_id) = self
                .agent_auth_operations
                .get(&agent_id)
                .map(|operation| operation.operation_id.clone())
        {
            self.cancel_agent_authentication(agent_id, operation_id, cx);
            return;
        }
        self.clear_agent_auth_terminal(cx);
        cx.notify();
    }

    fn ensure_agent_auth_terminal_surface(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(terminal_id) = self
            .agent_auth_terminal
            .as_ref()
            .and_then(|terminal| terminal.terminal_id.clone())
        else {
            self.agent_auth_terminal_surface = None;
            return;
        };
        if self
            .agent_auth_terminal_surface
            .as_ref()
            .is_some_and(|(id, _)| id == terminal_id.as_str())
            || self.agent_auth_terminal_surface_pending.as_deref() == Some(terminal_id.as_str())
        {
            return;
        }
        let Some(transport) = self.terminal_transport.clone() else {
            return;
        };
        self.agent_auth_terminal_surface_pending = Some(terminal_id.as_str().to_string());
        let entity = cx.weak_entity();
        let window_handle = window.window_handle();
        self.agent_auth_terminal_surface_task = Some(cx.spawn(async move |_, cx| {
            // The session belongs to whichever runtime owns the PTY, so the
            // attach reads it through the transport before building the view.
            let poll_transport = transport.clone();
            let poll_terminal_id = terminal_id.clone();
            let session = match management_off_thread(cx, async move {
                poll_transport
                    .poll_terminal(&poll_terminal_id, i64::MAX)
                    .await
                    .map_err(|error| vibex_backend::BackendError::failed(error.code, error.message))
            })
            .await
            {
                Ok(snapshot) => snapshot.session,
                Err(_) => {
                    let _ = entity.update(cx, |this, _| {
                        this.agent_auth_terminal_surface_pending = None;
                    });
                    return;
                }
            };
            let attached_terminal_id = terminal_id.clone();
            let _ = cx.update_window(window_handle, |_, window, cx| {
                let _ = entity.update(cx, |this, cx| {
                    let is_current = this
                        .agent_auth_terminal
                        .as_ref()
                        .and_then(|terminal| terminal.terminal_id.as_ref())
                        == Some(&attached_terminal_id);
                    this.agent_auth_terminal_surface_pending = None;
                    if !is_current {
                        return;
                    }
                    let workspace_root = PathBuf::from(&session.cwd);
                    let surface = cx.new(|cx| {
                        TerminalSurface::from_shared_session_with_transport(
                            transport,
                            workspace_root,
                            session,
                            window,
                            cx,
                        )
                    });
                    surface.update(cx, |surface, cx| surface.set_active(true, cx));
                    this.agent_auth_terminal_surface =
                        Some((attached_terminal_id.as_str().to_string(), surface));
                    cx.notify();
                });
            });
        }));
    }

    #[allow(clippy::too_many_arguments)]
    fn start_agent_auth_context_terminal_monitor(
        &mut self,
        backend: BackendFacade,
        transport: Arc<dyn TerminalTransport>,
        scope: (String, Option<String>),
        generation: u64,
        operation_id: AgentAuthenticationOperationId,
        terminal_id: vibex_core::TerminalId,
        active_locale: ResolvedLocale,
        cx: &mut Context<Self>,
    ) {
        self.agent_auth_terminal_state = Some(AgentAuthTerminalState::Running);
        let terminal_id_for_runner = terminal_id.clone();
        let operation_id_for_runner = operation_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let terminal_error =
                await_agent_auth_terminal_exit(&transport, &terminal_id_for_runner).await;
            let completion = wait_for_agent_auth_completion(&backend, &operation_id_for_runner)
                .await
                .map(|result| AgentAuthTerminalCompletion::AgentAccount(Box::new(result)));
            match terminal_error {
                Some(error) => {
                    Ok::<_, VibexError>(AgentAuthTerminalCompletion::AuthenticationRequired(error))
                }
                None => completion,
            }
        });
        let entity = cx.weak_entity();
        self.agent_auth_terminal_monitor_task = Some(cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                if !agent_auth_scope_matches(
                    this.agent_auth_generation,
                    this.agent_auth_scope.as_ref(),
                    generation,
                    &scope,
                ) || this
                    .agent_auth_terminal
                    .as_ref()
                    .and_then(|terminal| terminal.terminal_id.as_ref())
                    != Some(&terminal_id)
                {
                    if this.agent_auth_browser_handoff_operation_id.as_ref() == Some(&operation_id)
                    {
                        this.clear_agent_auth_browser_bridge();
                    }
                    return;
                }
                if this.agent_auth_browser_handoff_operation_id.as_ref() == Some(&operation_id) {
                    this.clear_agent_auth_browser_bridge();
                }
                if this
                    .agent_auth_operations
                    .get(&scope.0)
                    .is_some_and(|operation| operation.operation_id == operation_id)
                {
                    this.agent_auth_operations.remove(&scope.0);
                }
                match outcome {
                    Ok(Ok(AgentAuthTerminalCompletion::AgentAccount(result))) => {
                        this.agent_auth_context = Some(result.context);
                        this.agent_auth_model_catalog = result.model_catalog;
                        this.agent_auth_reauthentication = false;
                        this.agent_auth_terminal_state = Some(AgentAuthTerminalState::Succeeded);
                        this.agent_auth_error = None;
                        this.notice = Some(
                            management_locale_text_for(
                                active_locale,
                                "Interactive Agent sign-in completed and verified",
                                "Agent 交互式登录已完成并通过验证",
                                "Agent 互動式登入已完成並通過驗證",
                            )
                            .to_string(),
                        );
                    }
                    Ok(Ok(AgentAuthTerminalCompletion::AuthenticationRequired(error)))
                    | Ok(Err(error)) => {
                        this.agent_auth_terminal_state = Some(AgentAuthTerminalState::Failed);
                        this.agent_auth_error = Some(format_agent_auth_error(&error));
                        this.notice = None;
                        this.refresh_agent_auth_context_preserving_error(
                            scope.clone(),
                            generation,
                            cx,
                        );
                    }
                    Ok(Ok(AgentAuthTerminalCompletion::Authenticated { .. })) => {
                        this.agent_auth_terminal_state = Some(AgentAuthTerminalState::Failed);
                        this.agent_auth_error = Some(
                            "agent_auth_terminal_completion_mismatch: Unexpected authentication result"
                                .to_string(),
                        );
                    }
                    Err(error) => {
                        this.agent_auth_terminal_state = Some(AgentAuthTerminalState::Failed);
                        this.agent_auth_error =
                            Some(format!("agent_terminal_auth_monitor_failed: {error}"));
                        this.notice = None;
                    }
                }
                cx.notify();
            });
        }));
    }

    #[allow(clippy::too_many_arguments)]
    fn start_agent_auth_terminal_monitor(
        &mut self,
        backend: BackendFacade,
        transport: Arc<dyn TerminalTransport>,
        scope: (String, Option<String>),
        generation: u64,
        agent_id: AgentId,
        _provider_profile_id: Option<vibex_core::ProviderProfileId>,
        operation_id: AgentAuthenticationOperationId,
        terminal_id: vibex_core::TerminalId,
        active_locale: ResolvedLocale,
        cx: &mut Context<Self>,
    ) {
        self.agent_auth_terminal_state = Some(AgentAuthTerminalState::Running);
        let terminal_id_for_runner = terminal_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            if let Some(error) =
                await_agent_auth_terminal_exit(&transport, &terminal_id_for_runner).await
            {
                return Ok::<_, VibexError>(AgentAuthTerminalCompletion::AuthenticationRequired(
                    error,
                ));
            }
            let (catalog, refresh_error) = match backend
                .agent()
                .refresh_agent_auth_methods(MutationRequest::new(agent_id))
                .await
            {
                Ok(mut catalog) => {
                    catalog.status = AgentAuthStatus::Authenticated;
                    (Some(catalog), None)
                }
                Err(error) => (None, Some(crate::app::remote_error_into_vibex(error))),
            };
            Ok(AgentAuthTerminalCompletion::Authenticated {
                catalog,
                refresh_error,
            })
        });
        let entity = cx.weak_entity();
        self.agent_auth_terminal_monitor_task = Some(cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                if !agent_auth_scope_matches(
                    this.agent_auth_generation,
                    this.agent_auth_scope.as_ref(),
                    generation,
                    &scope,
                ) || this
                    .agent_auth_terminal
                    .as_ref()
                    .and_then(|terminal| terminal.terminal_id.as_ref())
                    != Some(&terminal_id)
                {
                    return;
                }
                if this
                    .agent_auth_operations
                    .get(&scope.0)
                    .is_some_and(|operation| operation.operation_id == operation_id)
                {
                    this.agent_auth_operations.remove(&scope.0);
                }
                match outcome {
                    Ok(Ok(AgentAuthTerminalCompletion::Authenticated {
                        catalog,
                        refresh_error,
                    })) => {
                        if let Some(catalog) = catalog {
                            this.agent_auth_catalog = Some(catalog);
                        } else if let Some(catalog) = this.agent_auth_catalog.as_mut() {
                            catalog.status = AgentAuthStatus::Authenticated;
                        }
                        this.agent_auth_terminal_state = Some(AgentAuthTerminalState::Succeeded);
                        this.agent_auth_error = refresh_error.as_ref().map(format_agent_auth_error);
                        this.notice = Some(
                            management_locale_text_for(
                                active_locale,
                                "Interactive Agent sign-in completed",
                                "Agent 交互式登录已完成",
                                "Agent 互動式登入已完成",
                            )
                            .to_string(),
                        );
                    }
                    Ok(Ok(AgentAuthTerminalCompletion::AgentAccount(result))) => {
                        this.agent_auth_context = Some(result.context);
                        this.agent_auth_model_catalog = result.model_catalog;
                        this.agent_auth_terminal_state = Some(AgentAuthTerminalState::Succeeded);
                        this.agent_auth_error = None;
                    }
                    Ok(Ok(AgentAuthTerminalCompletion::AuthenticationRequired(error)))
                    | Ok(Err(error)) => {
                        if let Some(catalog) = this.agent_auth_catalog.as_mut() {
                            catalog.status = AgentAuthStatus::AuthenticationRequired;
                        }
                        this.agent_auth_terminal_state = Some(AgentAuthTerminalState::Failed);
                        this.agent_auth_error = Some(format_agent_auth_error(&error));
                        this.notice = None;
                    }
                    Err(error) => {
                        if let Some(catalog) = this.agent_auth_catalog.as_mut() {
                            catalog.status = AgentAuthStatus::AuthenticationRequired;
                        }
                        this.agent_auth_terminal_state = Some(AgentAuthTerminalState::Failed);
                        this.agent_auth_error =
                            Some(format!("agent_terminal_auth_monitor_failed: {error}"));
                        this.notice = None;
                    }
                }
                cx.notify();
            });
        }));
    }

    fn sync_projection_editor(&mut self) {
        let selected_profile_id = self.selected_provider_profile_id.as_deref();
        let selected_agent_id = self.selected_agent_id.as_deref();
        let projection = selected_profile_id
            .and_then(|profile_id| {
                self.projection_states
                    .iter()
                    .find(|projection| projection.legacy_profile_id.as_deref() == Some(profile_id))
            })
            .or_else(|| {
                selected_agent_id.and_then(|agent_id| {
                    // A stale runtime profile can sort first while resolving to
                    // the conservative contract. Prefer a projection that can
                    // author a Provider, and only then accept the first one, so
                    // the installed projection is not shadowed by an entry
                    // whose version is untrusted.
                    self.projection_states
                        .iter()
                        .filter(|projection| projection.agent_id == agent_id)
                        .min_by_key(|projection| !projection.authors_model_provider())
                })
            });
        if let Some(projection) = projection {
            self.projection_editor
                .replace_capability(projection.capability.clone());
            self.projection_editor.preview = projection.preview.clone();
        } else {
            self.projection_editor.capability = None;
            self.projection_editor.preview = None;
        }
    }

    pub fn active_section(&self) -> ManagementSection {
        self.navigation.active
    }

    /// Switch sections, entering MCP and Skill on their discovery surface.
    ///
    /// Both markets are the default answer to "what can I add here?", while the
    /// installed-resource list remains one click away in the sidebar.
    pub fn select_section(
        &mut self,
        section: ManagementSection,
        discard_dirty: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let previous = self.navigation.active;
        let section = management_primary_section(section);
        if !self.navigation.switch(section, discard_dirty) {
            match previous {
                ManagementSection::PromptsHooks => {
                    self.nsh.pending_discard_section = Some(section);
                    self.nsh.bump_pending_discard();
                    self.notice = None;
                }
                ManagementSection::Mcp => {
                    self.nsh.mcp_pending_discard_section = Some(section);
                    self.nsh.bump_mcp_pending_discard();
                    self.notice = None;
                }
                ManagementSection::Skills => {
                    self.nsh.skill_pending_discard_section = Some(section);
                    self.nsh.bump_skill_pending_discard();
                    self.notice = None;
                }
                _ => {
                    self.notice = Some(
                        management_locale_text(
                            "Unsaved changes are still present; confirm discard first",
                            "仍有未保存的修改，请先确认是否放弃",
                            "仍有未儲存的修改，請先確認是否放棄",
                        )
                        .into(),
                    );
                }
            }
            cx.notify();
            return false;
        }
        self.nsh.pending_discard_section = None;
        self.nsh.mcp_pending_discard_section = None;
        self.nsh.skill_pending_discard_section = None;
        if discard_dirty {
            match previous {
                ManagementSection::Mcp => {
                    self.mcp_editor_open = false;
                    self.editing_mcp_server_id = None;
                }
                ManagementSection::Skills => {
                    self.skill_editor_open = false;
                    self.editing_skill_id = None;
                }
                _ => {}
            }
        }
        self.error = None;
        // A create view belongs to the Providers page. Leaving the section
        // hides it, but the page keeps its draft so New can restore it.
        if section != ManagementSection::Providers {
            self.provider_create_page_open = false;
            self.route_group_page_open = false;
            self.collapse_dismissed_route_group_recommendations(cx);
        }
        if section != previous {
            if previous == ManagementSection::Plugins && self.plugins.theme_preview.is_some() {
                self.revert_plugin_theme_preview(None, cx);
            }
            match section {
                ManagementSection::Mcp => self.open_mcp_market(cx),
                ManagementSection::Skills => self.open_skill_market(cx),
                ManagementSection::PromptsHooks => self.nsh.bump_prompt_editor(),
                ManagementSection::Plugins => self.open_plugins_section(cx),
                _ => {}
            }
        }
        cx.notify();
        true
    }

    pub fn is_loading(&self) -> bool {
        self.loading
    }

    pub fn trigger_manual_refresh(&mut self, cx: &mut Context<Self>) {
        self.nsh.clear_inline_feedback();
        self.refresh(cx);
        self.refresh_plugins_installed(cx);
        if self.navigation.active == ManagementSection::Plugins
            && self.plugins.sub_view == vibex_management_ui::PluginsSubView::Discover
        {
            self.search_plugin_market_inner(false, true, cx);
        }
        cx.notify();
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        // Once the first snapshot is on screen, every later refresh is a
        // content update: it only has to repaint what a mutation changed, so
        // it skips the Agent probe and the version probe. The content stage
        // still carries every section of the Config Center.
        if self.details_ready {
            match self.refresh_stage {
                ManagementRefreshStage::Idle | ManagementRefreshStage::Authoritative => {
                    // A user action must not wait for the version probe. Start
                    // the content read now; starting it bumps the generation,
                    // so the older authoritative pass drops its result.
                    self.refresh_pending = false;
                    self.refresh_full_after_content = false;
                    self.start_fast_snapshot(cx);
                }
                ManagementRefreshStage::Agents | ManagementRefreshStage::Content => {
                    // A content read is already in flight; the pass that
                    // follows it will carry this request too.
                    self.refresh_pending = true;
                }
            }
            return;
        }
        if self.loading && self.refresh_task.is_some() {
            self.refresh_pending = true;
            return;
        }
        self.refresh_pending = false;
        self.start_agent_refresh(cx);
    }

    /// Reports that this authority does not serve the management reads yet.
    ///
    /// A paired remote runtime holds no local handle, so the sections whose
    /// aggregated snapshot still loads through one are explicitly unavailable
    /// rather than silently inert.
    fn note_management_reads_unavailable(&mut self, cx: &mut Context<Self>) {
        if self.backend.is_some() {
            self.loading = false;
            self.details_ready = false;
            self.notice = Some(
                management_locale_text(
                    "This runtime does not serve Config Center reads yet. Agent authentication, model providers, MCP, Skills, and Prompts are unavailable until it does.",
                    "当前运行时尚未提供配置中心读取接口。在补齐之前，Agent 认证、模型提供商、MCP、Skills 与提示词均不可用。",
                    "目前執行階段尚未提供配置中心讀取介面。在補齊之前，Agent 驗證、模型提供商、MCP、Skills 與提示詞均無法使用。",
                )
                .to_string(),
            );
        }
        cx.notify();
    }

    fn start_agent_refresh(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            self.note_management_reads_unavailable(cx);
            return;
        };
        self.refresh_stage = ManagementRefreshStage::Agents;
        self.refresh_full_after_content = true;
        self.generation = self.generation.saturating_add(1);
        let generation = self.generation;
        self.loading = true;
        self.error = None;
        let entity = cx.weak_entity();
        let runner =
            gpui_tokio::Tokio::spawn(cx, async move { load_agent_snapshot(backend).await });
        self.refresh_task = Some(cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                if generation != this.generation {
                    return;
                }
                match outcome {
                    Ok(Ok(agents)) => {
                        this.loading = false;
                        this.apply_agent_snapshot(agents, cx);
                        cx.notify();
                        this.start_fast_snapshot(cx);
                    }
                    Ok(Err(error)) => {
                        this.loading = false;
                        this.error = Some(format!("{}: {}", error.code, error.message));
                        cx.notify();
                        this.finish_failed_refresh(cx);
                    }
                    Err(error) => {
                        this.loading = false;
                        this.error = Some(format!(
                            "{}: {error}",
                            management_error_text(
                                "Config center refresh failed",
                                "配置中心刷新失败",
                                "配置中心重新整理失敗",
                            )
                        ));
                        cx.notify();
                        this.finish_failed_refresh(cx);
                    }
                }
            });
        }));
        cx.notify();
    }

    /// Returns a failed refresh to idle and runs the request that arrived while
    /// it was in flight.
    fn finish_failed_refresh(&mut self, cx: &mut Context<Self>) {
        self.refresh_stage = ManagementRefreshStage::Idle;
        self.refresh_full_after_content = false;
        if std::mem::take(&mut self.refresh_pending) {
            self.refresh(cx);
        }
    }

    fn start_fast_snapshot(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            self.note_management_reads_unavailable(cx);
            return;
        };
        self.refresh_stage = ManagementRefreshStage::Content;
        self.generation = self.generation.saturating_add(1);
        let generation = self.generation;
        self.loading = true;
        self.error = None;
        self.gateway_request_load_task = None;
        self.gateway_requests_generation = self.gateway_requests_generation.saturating_add(1);
        let gateway_requests_generation = self.gateway_requests_generation;
        self.gateway_requests_loading = true;
        let gateway_request_query = self.current_gateway_request_query(None);
        let gateway_traffic_query = vibex_core::GatewayRequestQuery::default()
            .with_limit(vibex_core::GATEWAY_REQUEST_PAGE_MAX);
        let default_scope = management_provider_default_scope(self.pairing_workspace_id.clone());
        let entity = cx.weak_entity();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            // The ledger and the live table are separate, small reads. Run
            // them beside the snapshot instead of after it: they change per
            // request and must not add their latency to the Config Center's
            // own content.
            tokio::join!(
                load_snapshot(backend.clone(), default_scope, false),
                backend
                    .management()
                    .model_gateway_requests(gateway_request_query),
                backend.management().model_gateway_inflight(),
                backend
                    .management()
                    .model_gateway_requests(gateway_traffic_query),
            )
        });
        self.refresh_task = Some(cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                if generation != this.generation {
                    return;
                }
                this.loading = false;
                match outcome {
                    Ok((Ok(snapshot), requests, inflight, traffic)) => {
                        if gateway_requests_generation == this.gateway_requests_generation {
                            this.gateway_requests_loading = false;
                            if let Ok(requests) = requests {
                                this.apply_gateway_request_page(requests, false);
                            }
                        }
                        if let Ok(traffic) = traffic {
                            this.gateway_traffic_requests = traffic;
                        }
                        this.gateway_inflight = inflight.unwrap_or_default();
                        this.apply_snapshot(snapshot, cx);
                        cx.notify();
                        let authoritative = std::mem::take(&mut this.refresh_full_after_content);
                        this.refresh_stage = ManagementRefreshStage::Idle;
                        if std::mem::take(&mut this.refresh_pending) {
                            // A mutation landed while this read was in flight.
                            // Re-read the content, but do not follow it with
                            // the slow probe: the request is about what just
                            // changed, not about Agent versions.
                            this.refresh(cx);
                        } else if authoritative {
                            this.start_full_refresh(cx);
                        }
                    }
                    Ok((Err(error), _, _, _)) => {
                        if gateway_requests_generation == this.gateway_requests_generation {
                            this.gateway_requests_loading = false;
                        }
                        this.error = Some(format!("{}: {}", error.code, error.message));
                        cx.notify();
                        this.finish_failed_refresh(cx);
                    }
                    Err(error) => {
                        this.error = Some(format!(
                            "{}: {error}",
                            management_error_text(
                                "Config center refresh failed",
                                "配置中心刷新失败",
                                "配置中心重新整理失敗",
                            )
                        ));
                        cx.notify();
                        this.finish_failed_refresh(cx);
                    }
                }
            });
        }));
        cx.notify();
    }

    fn start_full_refresh(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            self.note_management_reads_unavailable(cx);
            return;
        };
        self.refresh_stage = ManagementRefreshStage::Authoritative;
        self.refresh_full_after_content = false;
        self.generation = self.generation.saturating_add(1);
        let generation = self.generation;
        self.loading = true;
        self.error = None;
        let default_scope = management_provider_default_scope(self.pairing_workspace_id.clone());
        let entity = cx.weak_entity();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            load_snapshot(backend, default_scope, true).await
        });
        self.refresh_task = Some(cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                if generation != this.generation {
                    return;
                }
                this.loading = false;
                this.refresh_stage = ManagementRefreshStage::Idle;
                match outcome {
                    Ok(Ok(snapshot)) => this.apply_snapshot(snapshot, cx),
                    Ok(Err(error)) => {
                        this.error = Some(format!("{}: {}", error.code, error.message))
                    }
                    Err(error) => {
                        this.error = Some(format!(
                            "{}: {error}",
                            management_error_text(
                                "Config center refresh failed",
                                "配置中心刷新失败",
                                "配置中心重新整理失敗",
                            )
                        ))
                    }
                }
                cx.notify();
                if std::mem::take(&mut this.refresh_pending) {
                    this.refresh(cx);
                }
            });
        }));
    }

    fn apply_agent_snapshot(&mut self, agents: Vec<AgentSnapshotEntry>, cx: &mut Context<Self>) {
        self.snapshot.agents = agents
            .into_iter()
            .filter(AgentSnapshotEntry::is_user_visible)
            .collect();
        self.reconcile_selected_agent();
        self.sync_projection_editor();
        self.load_agent_auth(false, cx);
        self.schedule_agent_install_refresh(cx);
    }

    fn reconcile_selected_agent(&mut self) {
        let previous_agent_id = self.selected_agent_id.clone();
        if !self.snapshot.agents.iter().any(|agent| {
            self.selected_agent_id.as_deref() == Some(agent.id.as_str())
                && (self.nsh.agent_detail_open || agent.added || agent.managed_install.managed)
        }) {
            self.selected_agent_id = self
                .snapshot
                .agents
                .iter()
                .find(|agent| agent.added)
                .map(|agent| agent.id.as_str().to_string());
            if self.nsh.agent_detail_open {
                self.nsh.agent_detail_open = false;
            }
        }
        if previous_agent_id != self.selected_agent_id {
            self.selected_provider_profile_id = None;
        }
    }

    fn apply_snapshot(&mut self, snapshot: ManagementSnapshot, cx: &mut Context<Self>) {
        self.details_ready = true;
        self.snapshot = snapshot.center;
        self.load_mcp_market_icons(cx);
        self.load_skill_market_icons(cx);
        self.gateway = snapshot.gateway;
        self.providers = snapshot.providers;
        // A reveal belongs to the exact Secret that was read. A fresh snapshot
        // may carry a replaced value, so every revealed row folds back to its
        // mask instead of showing a stale Secret.
        self.revealed_provider_keys.clear();
        self.revealing_provider_key = None;
        self.provider_bindings = snapshot.provider_bindings;
        // A stale snapshot must not put a Provider back after its delete was
        // requested. Keep the row hidden until a snapshot actually omits it.
        self.pending_provider_deletes
            .retain(|provider_id| self.providers.iter().any(|p| p.id.as_str() == provider_id));
        self.providers
            .retain(|provider| !self.pending_provider_deletes.contains(provider.id.as_str()));
        // A snapshot reconciles the optimistic bind/unbind rows it has caught
        // up with. Entries it does not describe stay until a later read does,
        // so a stale snapshot cannot make a just-bound Agent flicker back out.
        let bindings = &self.provider_bindings;
        let binding_exists = |provider_id: &str, agent_id: &str| {
            bindings.iter().any(|binding| {
                binding.deleted_at_ms.is_none()
                    && binding
                        .model_provider_profile_id
                        .as_ref()
                        .is_some_and(|id| id.as_str() == provider_id)
                    && binding.agent_id.as_str() == agent_id
            })
        };
        self.pending_provider_bindings
            .retain(|(provider_id, agent_id), _| !binding_exists(provider_id, agent_id));
        self.pending_provider_unbinds
            .retain(|(provider_id, agent_id)| binding_exists(provider_id, agent_id));
        self.model_routes = snapshot.model_routes;
        self.agent_model_route_bindings = snapshot.agent_model_route_bindings;
        self.agent_model_source_defaults = snapshot.agent_model_source_defaults;
        self.catalog_status = snapshot.catalog_status;
        self.ensure_provider_favorites_loaded();
        self.ensure_dismissed_user_presets_loaded();
        self.provider_profiles = snapshot.provider_profiles;
        self.provider_display_order = snapshot.provider_display_order;
        self.model_provider_agent_ids = snapshot.model_provider_agent_ids;
        self.native_import_preview = snapshot.native_import_preview;
        self.agent_profile_states = snapshot.agent_profile_states;
        self.projection_states = snapshot.projection_states;
        self.reconcile_selected_agent();
        let selected_agent_id = self.selected_agent_id.as_deref();
        // Read from the shared record, not the legacy row: the legacy row is the
        // launch projection, and a list that read it would be drawing a copy.
        let provider_rows = self.provider_rows();
        let selected_profile_is_valid =
            self.selected_provider_profile_id
                .as_deref()
                .is_some_and(|selected_profile_id| {
                    provider_rows.iter().any(|profile| {
                        Some(profile.agent_id.as_str()) == selected_agent_id
                            && profile.id == selected_profile_id
                    })
                });
        if !selected_profile_is_valid {
            self.selected_provider_profile_id = selected_agent_id.and_then(|agent_id| {
                self.agent_profile_states
                    .iter()
                    .find(|state| state.agent_id == agent_id && state.is_default)
                    .map(|state| state.profile_id.clone())
                    .or_else(|| {
                        provider_rows
                            .iter()
                            .find(|profile| profile.agent_id == agent_id)
                            .map(|profile| profile.id.clone())
                    })
            });
        }
        if !self
            .snapshot
            .mcp_servers
            .iter()
            .any(|server| self.selected_mcp_id.as_deref() == Some(server.id.as_str()))
        {
            self.selected_mcp_id = self
                .snapshot
                .mcp_servers
                .first()
                .map(|server| server.id.as_str().to_string());
        }
        if !self
            .snapshot
            .skills
            .iter()
            .any(|skill| self.selected_skill_id.as_deref() == Some(skill.id.as_str()))
        {
            self.selected_skill_id = self
                .snapshot
                .skills
                .first()
                .map(|skill| skill.id.as_str().to_string());
        }
        self.health_summaries = snapshot.health_summaries;
        self.sync_projection_editor();
        self.load_agent_auth(false, cx);
        self.schedule_agent_install_refresh(cx);
        if std::mem::take(&mut self.discover_agents_after_refresh) {
            self.discover_local_agents(cx);
        }
    }

    /// Puts one Prompt the authority just returned into the list the sidebar
    /// draws.
    ///
    /// The mutation response is authoritative, so waiting for the next
    /// snapshot would only delay the row and the editor behind an unrelated
    /// read.
    fn apply_prompt_success(&mut self, prompt: &vibex_core::Prompt) {
        upsert_prompt(&mut self.snapshot.prompts, prompt);
    }

    fn remove_prompt(&mut self, prompt_id: &str) {
        self.snapshot
            .prompts
            .retain(|prompt| prompt.id.as_str() != prompt_id);
        if self.selected_prompt_id.as_deref() == Some(prompt_id) {
            self.selected_prompt_id = None;
        }
    }

    /// Puts one shared Provider the authority just returned into the list the
    /// global Providers page draws.
    ///
    /// Like a Prompt, the mutation response is the authoritative record; the
    /// refresh that follows only reconciles the data derived from it.
    fn apply_shared_provider_success(&mut self, provider: vibex_core::ModelProviderProfile) {
        upsert_shared_provider(&mut self.providers, provider);
    }

    fn apply_provider_profile_success(
        &mut self,
        provider_profiles: &[vibex_core::ProviderProfile],
    ) {
        for profile in provider_profiles {
            if let Some(existing) = self
                .provider_profiles
                .iter_mut()
                .find(|existing| existing.id == profile.id)
            {
                *existing = profile.clone();
            } else {
                self.provider_profiles.push(profile.clone());
            }

            // Refresh from the shared record rather than projecting the legacy
            // row the mutation returned. The legacy row is the launch
            // projection; drawing the list from it would mean the list shows a
            // copy of what the shared record already holds, and the two could
            // disagree after a v2-side edit.
            self.sync_provider_rows_from_shared(profile);
        }
    }

    /// Replaces one Agent's Provider row with what the shared record says.
    ///
    /// The mutation hands back the legacy Profile because that is still the
    /// launch contract's shape, but a list drawn from it would be showing the
    /// projection. This looks the shared record and its binding up instead, and
    /// falls back to the legacy row only when no shared record exists yet — a
    /// Profile written before this direction existed.
    fn sync_provider_rows_from_shared(&mut self, profile: &vibex_core::ProviderProfile) {
        let shared = self
            .providers
            .iter()
            .find(|provider| provider.legacy_provider_profile_id.as_ref() == Some(&profile.id))
            .and_then(|provider| {
                self.provider_bindings
                    .iter()
                    .find(|binding| {
                        binding.model_provider_profile_id.as_ref() == Some(&provider.id)
                    })
                    .map(|binding| (provider, binding))
            });
        let projection = match shared {
            Some((provider, binding)) => {
                vibex_desktop_model::ProviderProfileProjection::from_shared(provider, binding)
            }
            None => vibex_desktop_model::ProviderProfileProjection::from_profile(profile),
        };
        if let Some(existing) = self
            .snapshot
            .profiles
            .iter_mut()
            .find(|existing| existing.id == projection.id)
        {
            *existing = projection;
        } else {
            self.snapshot.profiles.push(projection);
        }
    }

    fn is_agent_installation_pending(&self, agent_id: &str) -> bool {
        matches!(
            self.agent_mutations.get(agent_id),
            Some(ManagementMutation::AgentInstall(active_id))
                | Some(ManagementMutation::AgentRollback(active_id))
                if active_id == agent_id
        ) || self.snapshot.agents.iter().any(|agent| {
            agent.id.as_str() == agent_id
                && (management_agent_installation_pending(agent.added, &agent.managed_install)
                    || agent.managed_install.progress.is_some()
                    || matches!(
                        agent.managed_install.status,
                        AgentManagedInstallStatus::Installing
                            | AgentManagedInstallStatus::Upgrading
                    ))
        }) || self.runtime.as_ref().is_some_and(|runtime| {
            AgentId::parse(agent_id.to_string()).ok().is_some_and(|id| {
                runtime
                    .management()
                    .providers()
                    .management()
                    .managed_install_progress(&id)
                    .is_some()
            })
        })
    }

    fn selected_agent_installation_pending(&self) -> bool {
        self.selected_agent_id
            .as_deref()
            .is_some_and(|agent_id| self.is_agent_installation_pending(agent_id))
    }

    fn schedule_agent_install_refresh(&mut self, cx: &mut Context<Self>) {
        if self.agent_install_refresh_task.is_some() || !self.selected_agent_installation_pending()
        {
            return;
        }
        let runtime = self.runtime.clone();
        let backend = self.backend.clone();
        if runtime.is_none() && backend.is_none() {
            return;
        }
        let background = cx.background_executor().clone();
        let interval = if runtime.is_some() {
            MANAGEMENT_AGENT_INSTALL_REFRESH_INTERVAL
        } else {
            MANAGEMENT_AGENT_INSTALL_REMOTE_REFRESH_INTERVAL
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            background.timer(interval).await;
            if let Some(runtime) = runtime {
                tokio::task::spawn_blocking(move || {
                    runtime
                        .management()
                        .providers()
                        .management()
                        .list_agents_cached(AgentListRequest {
                            include_disabled: true,
                        })
                })
                .await
                .map_err(|error| {
                    VibexError::process(
                        "management_agent_install_refresh_join_failed",
                        "Agent installation progress refresh task failed",
                    )
                    .with_diagnostic("error", error.to_string())
                })?
            } else if let Some(backend) = backend {
                backend
                    .management()
                    .list_agents(AgentListRequest {
                        include_disabled: true,
                    })
                    .await
                    .map_err(crate::app::remote_error_into_vibex)
            } else {
                Err(VibexError::process(
                    "management_backend_unavailable",
                    "management backend is unavailable",
                ))
            }
        });
        self.agent_install_refresh_task = Some(cx.spawn(async move |entity, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                this.agent_install_refresh_task = None;
                if let Ok(Ok(agents)) = outcome {
                    let next_agents: Vec<_> = agents
                        .agents
                        .into_iter()
                        .filter(AgentSnapshotEntry::is_user_visible)
                        .collect();
                    let mut changed = this.snapshot.agents != next_agents;
                    this.snapshot.agents = next_agents;
                    for agent in &this.snapshot.agents {
                        if let Some(progress) = agent.managed_install.progress.as_ref()
                            && let Some(tracker) =
                                this.agent_install_trackers.get_mut(agent.id.as_str())
                        {
                            tracker.started_at_ms = progress.started_at_ms;
                        }
                    }
                    for tracker in this.agent_install_trackers.values_mut() {
                        let probing_now = tracker.post_install_probing.load(Ordering::Acquire);
                        if probing_now != tracker.last_notified_probing {
                            tracker.last_notified_probing = probing_now;
                            changed = true;
                        }
                    }
                    if changed {
                        cx.notify();
                    }
                }
                if this.selected_agent_installation_pending() {
                    this.schedule_agent_install_refresh(cx);
                } else if !this.loading {
                    this.refresh(cx);
                }
            });
        }));
    }

    fn duplicate_provider_profile(&mut self, profile_id: String, cx: &mut Context<Self>) {
        let Some(profile) = self
            .provider_profiles
            .iter()
            .find(|profile| profile.id.as_str() == profile_id)
            .cloned()
        else {
            return;
        };
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let active_locale = locale::current_locale();
        let copy_name = match active_locale {
            ResolvedLocale::En => format!("{} copy", profile.display_name),
            ResolvedLocale::ZhCn => format!("{} 副本", profile.display_name),
            ResolvedLocale::ZhTw => format!("{} 副本", profile.display_name),
            _ => format!("{} copy", profile.display_name),
        };
        self.begin_simple_task(ManagementMutation::ProfileCreate, cx, async move {
            let agent_id = profile.agent_id.clone();
            let created = backend
                .management()
                .create_agent_model_provider_profile(MutationRequest::new(
                    vibex_core::AgentModelProviderProfileCreateRequest {
                        agent_id: agent_id.clone(),
                        display_name: copy_name,
                        account_alias: profile.account_alias,
                        base_url: profile.base_url,
                        default_model: profile.default_model,
                        small_model: profile.small_model,
                        large_model: profile.large_model,
                        configured_models: profile.configured_models,
                        reasoning_effort: profile.reasoning_effort,
                        sandbox_defaults: Some(profile.sandbox_defaults),
                        network_defaults: Some(profile.network_defaults),
                        permission_defaults: Some(profile.permission_defaults),
                        provider_options: Some(profile.provider_options),
                        secret_references: Vec::new(),
                    },
                ))
                .await
                .map_err(crate::app::remote_error_into_vibex)?;
            let message = match active_locale {
                ResolvedLocale::En => {
                    format!("Duplicated provider configuration {}", created.display_name)
                }
                ResolvedLocale::ZhCn => {
                    format!("已复制供应商配置 {}", created.display_name)
                }
                ResolvedLocale::ZhTw => {
                    format!("已複製供應商配置 {}", created.display_name)
                }
                _ => {
                    format!("Duplicated provider configuration {}", created.display_name)
                }
            };
            Ok(message)
        });
    }

    /// Checks a Provider the create just wrote, with a real minimal request.
    ///
    /// It runs after the save and never undoes it: a probe can be blocked by
    /// something an Agent would pass — a proxy, a rate limit, a vendor that
    /// refuses this client — and deleting a Provider because a test endpoint
    /// was unhappy would make the app harder to configure than the vendor is.
    /// So a pass is reported as readiness and a failure is reported as what it
    /// is: the Provider exists, and its Key did not answer.
    fn verify_new_provider(
        &mut self,
        profile_id: String,
        agent_id: AgentId,
        active_locale: ResolvedLocale,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Ok(provider_profile_id) = vibex_core::ProviderProfileId::parse(profile_id.clone())
        else {
            return;
        };
        if self.mutation.is_some() {
            return;
        }
        self.mutation = Some(ManagementMutation::ProviderProbe(profile_id.clone()));
        let entity = cx.weak_entity();
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = management_off_thread(cx, async move {
                backend
                    .management()
                    .test_agent_model_provider_profile(
                        vibex_core::AgentModelProviderProfileTestRequest {
                            agent_id,
                            provider_profile_id,
                        },
                    )
                    .await
            })
            .await;
            let _ = entity.update(cx, |this, cx| {
                this.mutation = None;
                match outcome {
                    Ok(result)
                        if result.status == vibex_core::AgentModelProviderTestStatus::Pass =>
                    {
                        this.notice = Some(format!(
                            "{} · {}",
                            management_locale_text_for(
                                active_locale,
                                "Provider ready",
                                "供应商已就绪",
                                "供應商已就緒",
                            ),
                            result.message
                        ));
                        this.refresh(cx);
                    }
                    Ok(result) => {
                        this.error = Some(format!(
                            "{}: {} ({})",
                            management_locale_text_for(
                                active_locale,
                                "Provider saved, but its key did not answer",
                                "供应商已保存，但 Key 未通过验证",
                                "供應商已儲存，但 Key 未通過驗證"
                            ),
                            result.message,
                            management_provider_test_status_label(result.status, active_locale)
                        ));
                        this.refresh(cx);
                    }
                    Err(error) => {
                        this.error = Some(format!(
                            "{}: {}: {}",
                            management_locale_text_for(
                                active_locale,
                                "Provider saved, but it could not be verified",
                                "供应商已保存，但无法验证",
                                "供應商已儲存，但無法驗證"
                            ),
                            error.code,
                            error.message
                        ));
                        cx.notify();
                    }
                }
            });
        }));
    }

    fn test_provider_profile(
        &mut self,
        profile_id: String,
        agent_id: String,
        cx: &mut Context<Self>,
    ) {
        let (Ok(provider_profile_id), Ok(agent_id), Some(backend)) = (
            vibex_core::ProviderProfileId::parse(profile_id.clone()),
            AgentId::parse(agent_id),
            self.backend.clone(),
        ) else {
            self.error = Some(
                management_error_text(
                    "Provider profile identity is invalid",
                    "供应商配置标识无效",
                    "供應商配置識別碼無效",
                )
                .into(),
            );
            cx.notify();
            return;
        };
        let active_locale = locale::current_locale();
        self.begin_simple_task(
            ManagementMutation::ProviderProbe(profile_id),
            cx,
            async move {
                backend
                    .management()
                    .test_agent_model_provider_profile(
                        vibex_core::AgentModelProviderProfileTestRequest {
                            agent_id,
                            provider_profile_id,
                        },
                    )
                    .await
                    .map_err(crate::app::remote_error_into_vibex)
                    .map(|result| {
                        format!(
                            "{}: {}",
                            management_provider_test_status_label(result.status, active_locale),
                            result.message
                        )
                    })
            },
        );
    }

    fn toggle_agent(&mut self, agent_id: String, enabled: bool, cx: &mut Context<Self>) {
        let Ok(agent_id) = AgentId::parse(agent_id.clone()) else {
            self.error = Some(
                management_error_text("Invalid Agent id", "Agent 标识无效", "Agent 識別碼無效")
                    .into(),
            );
            cx.notify();
            return;
        };
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let active_locale = locale::current_locale();
        self.begin_simple_task(
            ManagementMutation::AgentToggle(agent_id.as_str().to_string()),
            cx,
            async move {
                backend
                    .management()
                    .update_agent_config(MutationRequest::new(AgentUpdateConfigRequest {
                        agent_id: agent_id.clone(),
                        added: None,
                        enabled: Some(enabled),
                        label_override: None,
                        description_override: None,
                        order_index: None,
                        command: None,
                        env: None,
                        params: None,
                        program_preference: None,
                    }))
                    .await
                    .map_err(crate::app::remote_error_into_vibex)?;
                Ok(management_locale_text_for(
                    active_locale,
                    "Agent updated",
                    "Agent 已更新",
                    "Agent 已更新",
                )
                .to_string())
            },
        );
    }

    fn set_agent_added(&mut self, agent_id: String, added: bool, cx: &mut Context<Self>) {
        let selected_agent = self
            .snapshot
            .agents
            .iter()
            .find(|agent| agent.id.as_str() == agent_id);
        let managed = selected_agent.is_some_and(|agent| agent.managed_install.managed);
        let custom = selected_agent
            .is_some_and(|agent| agent.source_kind == vibex_core::AgentSourceKind::Custom);
        if managed && added {
            self.install_managed_agent(agent_id, false, cx);
            return;
        }
        if managed && !added {
            self.uninstall_managed_agent(agent_id, cx);
            return;
        }
        let Ok(parsed_agent_id) = AgentId::parse(agent_id.clone()) else {
            self.error = Some(
                management_error_text("Invalid Agent id", "Agent 标识无效", "Agent 識別碼無效")
                    .into(),
            );
            cx.notify();
            return;
        };
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if added {
            self.selected_agent_id = Some(agent_id.clone());
        } else if custom && self.selected_agent_id.as_deref() == Some(agent_id.as_str()) {
            self.nsh.agent_detail_open = false;
        }
        let active_locale = locale::current_locale();
        self.begin_simple_task(
            ManagementMutation::AgentToggle(format!(
                "{}:{agent_id}",
                if added { "add" } else { "remove" }
            )),
            cx,
            async move {
                let providers = backend.management();
                if custom && !added {
                    providers
                        .delete_custom_agent(MutationRequest::new(
                            vibex_core::CustomAgentDeleteRequest {
                                agent_id: parsed_agent_id.clone(),
                            },
                        ))
                        .await
                        .map_err(crate::app::remote_error_into_vibex)?;
                    providers
                        .delete_agent_auth_catalog(MutationRequest::new(parsed_agent_id.clone()))
                        .await
                        .map_err(crate::app::remote_error_into_vibex)?;
                    return Ok(management_locale_text_for(
                        active_locale,
                        "Custom Agent deleted; session history was preserved",
                        "自定义 Agent 已删除，会话历史已保留",
                        "自訂 Agent 已刪除，工作階段歷史已保留",
                    )
                    .to_string());
                }
                providers
                    .update_agent_config(MutationRequest::new(AgentUpdateConfigRequest {
                        agent_id: parsed_agent_id.clone(),
                        added: Some(added),
                        enabled: Some(false),
                        label_override: None,
                        description_override: None,
                        order_index: None,
                        command: None,
                        env: None,
                        params: None,
                        program_preference: None,
                    }))
                    .await
                    .map_err(crate::app::remote_error_into_vibex)?;
                if !added {
                    providers
                        .delete_agent_auth_catalog(MutationRequest::new(parsed_agent_id.clone()))
                        .await
                        .map_err(crate::app::remote_error_into_vibex)?;
                    return Ok(management_locale_text_for(
                        active_locale,
                        "Agent removed",
                        "Agent 已移除",
                        "Agent 已移除",
                    )
                    .to_string());
                }
                let refreshed = providers
                    .refresh_agent_snapshot(vibex_core::AgentRefreshSnapshotRequest {
                        agent_id: parsed_agent_id.clone(),
                        cwd_scope: None,
                    })
                    .await
                    .map_err(crate::app::remote_error_into_vibex)?;
                if refreshed.agent.installed {
                    providers
                        .update_agent_config(MutationRequest::new(AgentUpdateConfigRequest {
                            agent_id: parsed_agent_id.clone(),
                            added: None,
                            enabled: Some(true),
                            label_override: None,
                            description_override: None,
                            order_index: None,
                            command: None,
                            env: None,
                            params: None,
                            program_preference: None,
                        }))
                        .await
                        .map_err(crate::app::remote_error_into_vibex)?;
                    let message = management_locale_text_for(
                        active_locale,
                        "Agent added and enabled",
                        "Agent 已添加并启用",
                        "Agent 已新增並啟用",
                    )
                    .to_string();
                    let refresh = backend
                        .agent()
                        .probe_agent_runtime_options(MutationRequest::new(
                            AgentRuntimeOptionProbeRequest {
                                agent_id: parsed_agent_id.clone(),
                            },
                        ))
                        .await
                        .map_err(crate::app::remote_error_into_vibex);
                    Ok(management_append_runtime_option_probe(
                        message,
                        refresh,
                        active_locale,
                    ))
                } else {
                    Ok(management_locale_text_for(
                        active_locale,
                        "Agent added; install it and probe again to enable it",
                        "Agent 已添加；安装后再次检测即可启用",
                        "Agent 已新增；安裝後再次檢測即可啟用",
                    )
                    .to_string())
                }
            },
        );
    }

    /// Installs the Adapter version Vibex verified for this Agent, which may
    /// be older than what is installed.
    fn rollback_managed_agent(&mut self, agent_id: String, cx: &mut Context<Self>) {
        let Ok(parsed_agent_id) = AgentId::parse(agent_id.clone()) else {
            self.error = Some(
                management_error_text("Invalid Agent id", "Agent 标识无效", "Agent 識別碼無效")
                    .into(),
            );
            cx.notify();
            return;
        };
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.selected_agent_id = Some(agent_id.clone());
        let post_install_probing = Arc::new(AtomicBool::new(false));
        if !self.agent_mutations.contains_key(&agent_id) {
            self.agent_install_trackers.insert(
                agent_id.clone(),
                AgentInstallTracker {
                    started_at_ms: unix_timestamp_ms(),
                    post_install_probing: post_install_probing.clone(),
                    last_notified_probing: false,
                },
            );
        }
        let active_locale = locale::current_locale();
        self.begin_simple_task(
            ManagementMutation::AgentRollback(agent_id),
            cx,
            async move {
                backend
                    .management()
                    .rollback_managed_agent(MutationRequest::new(parsed_agent_id.clone()))
                    .await
                    .map_err(crate::app::remote_error_into_vibex)?;
                post_install_probing.store(true, Ordering::Release);
                backend
                    .management()
                    .refresh_agent_snapshot(vibex_core::AgentRefreshSnapshotRequest {
                        agent_id: parsed_agent_id.clone(),
                        cwd_scope: None,
                    })
                    .await
                    .map_err(crate::app::remote_error_into_vibex)?;
                // The Adapter version decides which model catalogue the Agent
                // advertises, so the options the newer version reported must be
                // replaced rather than kept.
                let runtime_probe = backend
                    .agent()
                    .probe_agent_runtime_options(MutationRequest::new(
                        AgentRuntimeOptionProbeRequest {
                            agent_id: parsed_agent_id,
                        },
                    ))
                    .await
                    .map_err(crate::app::remote_error_into_vibex);
                let message = management_locale_text_for(
                    active_locale,
                    "Agent rolled back to the Vibex-verified version",
                    "Agent 已回滚到 Vibex 验证版本",
                    "Agent 已回滾到 Vibex 驗證版本",
                )
                .to_string();
                Ok(management_append_runtime_option_probe(
                    message,
                    runtime_probe,
                    active_locale,
                ))
            },
        );
        self.schedule_agent_install_refresh(cx);
    }

    fn install_managed_agent(&mut self, agent_id: String, upgrading: bool, cx: &mut Context<Self>) {
        let Ok(parsed_agent_id) = AgentId::parse(agent_id.clone()) else {
            self.error = Some(
                management_error_text("Invalid Agent id", "Agent 标识无效", "Agent 識別碼無效")
                    .into(),
            );
            cx.notify();
            return;
        };
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.selected_agent_id = Some(agent_id.clone());
        let post_install_probing = Arc::new(AtomicBool::new(false));
        if !self.agent_mutations.contains_key(&agent_id) {
            self.agent_install_trackers.insert(
                agent_id.clone(),
                AgentInstallTracker {
                    started_at_ms: unix_timestamp_ms(),
                    post_install_probing: post_install_probing.clone(),
                    last_notified_probing: false,
                },
            );
        }
        let active_locale = locale::current_locale();
        self.begin_simple_task(ManagementMutation::AgentInstall(agent_id), cx, async move {
            backend
                .management()
                .install_managed_agent(MutationRequest::new(parsed_agent_id.clone()))
                .await
                .map_err(crate::app::remote_error_into_vibex)?;
            post_install_probing.store(true, Ordering::Release);
            backend
                .management()
                .update_agent_config(MutationRequest::new(AgentUpdateConfigRequest {
                    agent_id: parsed_agent_id.clone(),
                    added: if upgrading { None } else { Some(true) },
                    enabled: Some(true),
                    label_override: None,
                    description_override: None,
                    order_index: None,
                    command: None,
                    env: None,
                    params: None,
                    program_preference: None,
                }))
                .await
                .map_err(crate::app::remote_error_into_vibex)?;
            backend
                .management()
                .refresh_agent_snapshot(vibex_core::AgentRefreshSnapshotRequest {
                    agent_id: parsed_agent_id.clone(),
                    cwd_scope: None,
                })
                .await
                .map_err(crate::app::remote_error_into_vibex)?;
            let runtime_probe = backend
                .agent()
                .probe_agent_runtime_options(MutationRequest::new(AgentRuntimeOptionProbeRequest {
                    agent_id: parsed_agent_id.clone(),
                }))
                .await
                .map_err(crate::app::remote_error_into_vibex);
            let auth_probe = backend
                .agent()
                .refresh_agent_auth_methods(MutationRequest::new(parsed_agent_id))
                .await
                .map_err(crate::app::remote_error_into_vibex);
            let mut message = management_locale_text_for(
                active_locale,
                if upgrading {
                    "Agent upgraded and enabled"
                } else {
                    "Agent installed and enabled"
                },
                if upgrading {
                    "Agent 已升级并启用"
                } else {
                    "Agent 已安装并启用"
                },
                if upgrading {
                    "Agent 已升級並啟用"
                } else {
                    "Agent 已安裝並啟用"
                },
            )
            .to_string();
            message = management_append_runtime_option_probe(message, runtime_probe, active_locale);
            match auth_probe {
                Ok(catalog) => {
                    let count = catalog.methods.len();
                    message.push_str(&match active_locale {
                        ResolvedLocale::En => {
                            format!("; {count} authentication method(s) detected")
                        }
                        ResolvedLocale::ZhCn => format!("；已检测到 {count} 种认证方式"),
                        ResolvedLocale::ZhTw => format!("；已偵測到 {count} 種驗證方式"),
                        _ => {
                            format!("; {count} authentication method(s) detected")
                        }
                    });
                }
                Err(error) => {
                    message.push_str(&match active_locale {
                        ResolvedLocale::En => {
                            format!("; authentication detection pending ({})", error.code)
                        }
                        ResolvedLocale::ZhCn => {
                            format!("；认证方式待重新检测（{}）", error.code)
                        }
                        ResolvedLocale::ZhTw => {
                            format!("；驗證方式待重新偵測（{}）", error.code)
                        }
                        _ => {
                            format!("; authentication detection pending ({})", error.code)
                        }
                    });
                }
            }
            Ok(message)
        });
        self.schedule_agent_install_refresh(cx);
    }

    fn check_managed_agent_update(&mut self, agent_id: String, cx: &mut Context<Self>) {
        let Ok(parsed_agent_id) = AgentId::parse(agent_id.clone()) else {
            return;
        };
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let active_locale = locale::current_locale();
        self.begin_task_with_success(
            ManagementMutation::AgentUpdateCheck(agent_id),
            cx,
            async move {
                let state = backend
                    .management()
                    .check_managed_agent_update(MutationRequest::new(parsed_agent_id.clone()))
                    .await
                    .map_err(crate::app::remote_error_into_vibex)?;
                let message =
                    if state.status == vibex_core::AgentManagedInstallStatus::UpdateAvailable {
                        management_locale_text_for(
                            active_locale,
                            "Agent update available",
                            "Agent 有可用更新",
                            "Agent 有可用更新",
                        )
                        .to_string()
                    } else {
                        management_locale_text_for(
                            active_locale,
                            "Agent is up to date",
                            "Agent 已是最新版本",
                            "Agent 已是最新版本",
                        )
                        .to_string()
                    };
                Ok(ManagementTaskSuccess::with_agent_install_state(
                    message,
                    parsed_agent_id,
                    state,
                ))
            },
        );
    }

    fn uninstall_managed_agent(&mut self, agent_id: String, cx: &mut Context<Self>) {
        let Ok(parsed_agent_id) = AgentId::parse(agent_id.clone()) else {
            return;
        };
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let active_locale = locale::current_locale();
        self.begin_simple_task(
            ManagementMutation::AgentUninstall(agent_id),
            cx,
            async move {
                backend
                    .management()
                    .uninstall_managed_agent(MutationRequest::new(parsed_agent_id))
                    .await
                    .map_err(crate::app::remote_error_into_vibex)?;
                Ok(management_locale_text_for(
                    active_locale,
                    "Agent uninstalled",
                    "Agent 已卸载",
                    "Agent 已解除安裝",
                )
                .to_string())
            },
        );
    }

    fn set_agent_program_preference(
        &mut self,
        agent_id: String,
        preference: vibex_core::AgentProgramPreference,
        cx: &mut Context<Self>,
    ) {
        let Ok(parsed_agent_id) = AgentId::parse(agent_id.clone()) else {
            return;
        };
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let active_locale = locale::current_locale();
        self.begin_simple_task(
            ManagementMutation::AgentToggle(format!("pref:{agent_id}")),
            cx,
            async move {
                let providers = backend.management();
                providers
                    .update_agent_config(MutationRequest::new(AgentUpdateConfigRequest {
                        agent_id: parsed_agent_id.clone(),
                        added: None,
                        enabled: None,
                        label_override: None,
                        description_override: None,
                        order_index: None,
                        command: None,
                        env: None,
                        params: None,
                        program_preference: Some(preference),
                    }))
                    .await
                    .map_err(crate::app::remote_error_into_vibex)?;
                let _ = providers
                    .refresh_agent_snapshot(vibex_core::AgentRefreshSnapshotRequest {
                        agent_id: parsed_agent_id,
                        cwd_scope: None,
                    })
                    .await;
                Ok(management_locale_text_for(
                    active_locale,
                    "Agent source preference updated",
                    "Agent 启动来源偏好已更新",
                    "Agent 啟動來源偏好已更新",
                )
                .to_string())
            },
        );
    }

    fn discover_local_agents(&mut self, cx: &mut Context<Self>) {
        let candidates = self
            .snapshot
            .agents
            .iter()
            .filter(|agent| !agent.added)
            .map(|agent| agent.id.clone())
            .collect::<Vec<_>>();
        if candidates.is_empty() {
            self.notice = Some(
                management_locale_text(
                    "No additional local Agent CLI candidates are available",
                    "没有更多可探测的本地 Agent CLI",
                    "沒有更多可探測的本機 Agent CLI",
                )
                .into(),
            );
            cx.notify();
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let active_locale = locale::current_locale();
        self.begin_simple_task(ManagementMutation::AgentDiscovery, cx, async move {
            let providers = backend.management();
            let mut discovered_count = 0_usize;
            let mut option_refresh = vibex_core::AgentRuntimeOptionProbeResult::default();
            let mut option_refresh_errors = 0_usize;
            for agent_id in candidates {
                providers
                    .update_agent_config(MutationRequest::new(AgentUpdateConfigRequest {
                        agent_id: agent_id.clone(),
                        added: Some(true),
                        enabled: Some(false),
                        label_override: None,
                        description_override: None,
                        order_index: None,
                        command: None,
                        env: None,
                        params: None,
                        program_preference: None,
                    }))
                    .await
                    .map_err(crate::app::remote_error_into_vibex)?;
                let refreshed = providers
                    .refresh_agent_snapshot(vibex_core::AgentRefreshSnapshotRequest {
                        agent_id: agent_id.clone(),
                        cwd_scope: None,
                    })
                    .await
                    .map_err(crate::app::remote_error_into_vibex)?;
                if refreshed.agent.installed {
                    providers
                        .update_agent_config(MutationRequest::new(AgentUpdateConfigRequest {
                            agent_id: agent_id.clone(),
                            added: None,
                            enabled: Some(true),
                            label_override: None,
                            description_override: None,
                            order_index: None,
                            command: None,
                            env: None,
                            params: None,
                            program_preference: None,
                        }))
                        .await
                        .map_err(crate::app::remote_error_into_vibex)?;
                    discovered_count = discovered_count.saturating_add(1);
                    match backend
                        .agent()
                        .probe_agent_runtime_options(MutationRequest::new(
                            AgentRuntimeOptionProbeRequest {
                                agent_id: agent_id.clone(),
                            },
                        ))
                        .await
                    {
                        Ok(result) => {
                            option_refresh
                                .probed_agent_ids
                                .extend(result.probed_agent_ids);
                            option_refresh
                                .failed_agent_ids
                                .extend(result.failed_agent_ids);
                            option_refresh
                                .cached_agent_ids
                                .extend(result.cached_agent_ids);
                        }
                        Err(_) => {
                            option_refresh_errors = option_refresh_errors.saturating_add(1);
                        }
                    }
                } else {
                    providers
                        .update_agent_config(MutationRequest::new(AgentUpdateConfigRequest {
                            agent_id: agent_id.clone(),
                            added: Some(false),
                            enabled: Some(false),
                            label_override: None,
                            description_override: None,
                            order_index: None,
                            command: None,
                            env: None,
                            params: None,
                            program_preference: None,
                        }))
                        .await
                        .map_err(crate::app::remote_error_into_vibex)?;
                }
            }
            let message = match (active_locale, discovered_count) {
                (ResolvedLocale::En, 0) => "No installed local Agent CLI was found".into(),
                (ResolvedLocale::ZhCn, 0) => "未发现已安装的本地 Agent CLI".into(),
                (ResolvedLocale::ZhTw, 0) => "未發現已安裝的本機 Agent CLI".into(),
                (ResolvedLocale::En, count) => {
                    format!("Found and enabled {count} local Agent CLI(s)")
                }
                (ResolvedLocale::ZhCn, count) => {
                    format!("已发现并启用 {count} 个本地 Agent CLI")
                }
                (ResolvedLocale::ZhTw, count) => {
                    format!("已發現並啟用 {count} 個本機 Agent CLI")
                }
                (_, 0) => "No installed local Agent CLI was found".to_string(),
                (_, count) => format!("Found and enabled {count} local Agent CLI(s)"),
            };
            let message =
                management_append_runtime_option_probe(message, Ok(option_refresh), active_locale);
            if option_refresh_errors == 0 {
                Ok(message)
            } else {
                Ok(format!(
                    "{message}; {}",
                    match active_locale {
                        ResolvedLocale::En => format!(
                            "runtime option probing failed for {option_refresh_errors} Agent(s)"
                        ),
                        ResolvedLocale::ZhCn =>
                            format!("{option_refresh_errors} 个 Agent 的运行选项探测失败"),
                        ResolvedLocale::ZhTw =>
                            format!("{option_refresh_errors} 個 Agent 的執行選項探測失敗"),
                        _ => format!(
                            "runtime option probing failed for {option_refresh_errors} Agent(s)"
                        ),
                    }
                ))
            }
        });
    }

    fn probe_agent(&mut self, agent_id: String, cx: &mut Context<Self>) {
        let install_url = self
            .snapshot
            .agents
            .iter()
            .find(|agent| agent.id.as_str() == agent_id)
            .and_then(agent_install_url)
            .map(str::to_string);
        let (Ok(agent_id), Some(backend)) =
            (AgentId::parse(agent_id.clone()), self.backend.clone())
        else {
            return;
        };
        let active_locale = locale::current_locale();
        self.begin_simple_task(
            ManagementMutation::AgentToggle(format!("probe:{agent_id}")),
            cx,
            async move {
                let providers = backend.management();
                let response = providers
                    .refresh_agent_snapshot(vibex_core::AgentRefreshSnapshotRequest {
                        agent_id,
                        cwd_scope: None,
                    })
                    .await
                    .map_err(crate::app::remote_error_into_vibex)?;
                if response.agent.installed && !response.agent.enabled {
                    providers
                        .update_agent_config(MutationRequest::new(AgentUpdateConfigRequest {
                            agent_id: response.agent.id.clone(),
                            added: None,
                            enabled: Some(true),
                            label_override: None,
                            description_override: None,
                            order_index: None,
                            command: None,
                            env: None,
                            params: None,
                            program_preference: None,
                        }))
                        .await
                        .map_err(crate::app::remote_error_into_vibex)?;
                }
                if response.agent.installed {
                    let message = match active_locale {
                        ResolvedLocale::En => {
                            format!("{} was detected and enabled", response.agent.label)
                        }
                        ResolvedLocale::ZhCn => {
                            format!("已检测到并启用 {}", response.agent.label)
                        }
                        ResolvedLocale::ZhTw => {
                            format!("已檢測到並啟用 {}", response.agent.label)
                        }
                        _ => {
                            format!("{} was detected and enabled", response.agent.label)
                        }
                    };
                    let refresh = backend
                        .agent()
                        .probe_agent_runtime_options(MutationRequest::new(
                            AgentRuntimeOptionProbeRequest {
                                agent_id: response.agent.id.clone(),
                            },
                        ))
                        .await
                        .map_err(crate::app::remote_error_into_vibex);
                    return Ok(management_append_runtime_option_probe(
                        message,
                        refresh,
                        active_locale,
                    ));
                }
                if let Some(install_url) = install_url {
                    let validated = validate_external_open_url(&install_url)?;
                    crate::platform::open_external_url(&validated.url)?;
                    return Ok(match active_locale {
                        ResolvedLocale::En => format!(
                            "{} is not installed; the installation page was opened",
                            response.agent.label
                        ),
                        ResolvedLocale::ZhCn => {
                            format!("尚未安装 {}，已打开安装页面", response.agent.label)
                        }
                        ResolvedLocale::ZhTw => {
                            format!("尚未安裝 {}，已開啟安裝頁面", response.agent.label)
                        }
                        _ => format!(
                            "{} is not installed; the installation page was opened",
                            response.agent.label
                        ),
                    });
                }
                Ok(match active_locale {
                    ResolvedLocale::En => {
                        format!("{} was not found on this device", response.agent.label)
                    }
                    ResolvedLocale::ZhCn => {
                        format!("未在此设备上检测到 {}", response.agent.label)
                    }
                    ResolvedLocale::ZhTw => {
                        format!("未在此裝置上檢測到 {}", response.agent.label)
                    }
                    _ => {
                        format!("{} was not found on this device", response.agent.label)
                    }
                })
            },
        );
    }

    fn set_default_provider_profile(
        &mut self,
        profile_id: String,
        agent_id: String,
        cx: &mut Context<Self>,
    ) {
        let (Ok(provider_profile_id), Ok(agent_id), Some(backend)) = (
            vibex_core::ProviderProfileId::parse(profile_id.clone()),
            AgentId::parse(agent_id),
            self.backend.clone(),
        ) else {
            return;
        };
        let active_locale = locale::current_locale();
        let scope = management_provider_default_scope(self.pairing_workspace_id.clone());
        let scope_kind = scope.kind;
        self.begin_simple_task(
            ManagementMutation::ProviderPreview(format!("default:{profile_id}")),
            cx,
            async move {
                backend
                    .management()
                    .select_profile(MutationRequest::new(ManagementProfileSelectionRequest {
                        agent_id,
                        provider_profile_id,
                        scope: Some(scope),
                    }))
                    .await
                    .map_err(crate::app::remote_error_into_vibex)?;
                Ok(management_default_updated_message(active_locale, scope_kind).into())
            },
        );
    }

    /// The Provider rows the Config Center draws, built from the shared record.
    ///
    /// One row per (shared Provider, Agent) pair, because the shared record is
    /// shared and the binding is what says which Agent reaches it. This replaces
    /// reading the legacy Profile: the legacy row is the launch projection now,
    /// so a list that reads it would be showing a copy of what the shared record
    /// already holds.
    fn provider_rows(&self) -> Vec<vibex_desktop_model::ProviderProfileProjection> {
        let mut rows = Vec::new();
        for binding in &self.provider_bindings {
            let Some(provider) = self
                .providers
                .iter()
                .find(|provider| Some(&provider.id) == binding.model_provider_profile_id.as_ref())
            else {
                continue;
            };
            rows.push(vibex_desktop_model::ProviderProfileProjection::from_shared(
                provider, binding,
            ));
        }
        rows
    }

    /// The Provider rows in the order the card draws them.
    ///
    /// The stored order is the display order this Agent already set, with any
    /// row it never placed last. The sort is stable, so unplaced rows keep the
    /// order the snapshot delivered them in — the same order the card draws.
    fn ordered_provider_profile_ids(
        &self,
        profiles: &[vibex_desktop_model::ProviderProfileProjection],
    ) -> Vec<String> {
        let mut rows = profiles.to_vec();
        rows.sort_by_key(|profile| {
            (
                !self
                    .provider_display_order
                    .contains_key(profile.id.as_str()),
                self.provider_display_order
                    .get(profile.id.as_str())
                    .copied()
                    .unwrap_or(i64::MAX),
            )
        });
        rows.into_iter().map(|profile| profile.id).collect()
    }

    fn persist_provider_profile_order(
        &mut self,
        agent_id: &str,
        ordered_ids: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        let Ok(parsed_agent_id) = AgentId::parse(agent_id.to_string()) else {
            return;
        };
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if ordered_ids == self.ordered_provider_profile_ids(&self.provider_rows_for_agent(agent_id))
        {
            return;
        }
        let active_locale = locale::current_locale();
        let entries = ordered_ids
            .iter()
            .map(
                |provider_profile_id| vibex_core::AgentModelProviderDisplayOrderSetEntry {
                    provider_profile_id: vibex_core::ProviderProfileId::parse(
                        provider_profile_id.clone(),
                    )
                    .expect("provider profile ids originate from the loaded snapshot"),
                },
            )
            .collect::<Vec<_>>();
        self.provider_display_order
            .extend(ordered_ids.iter().enumerate().map(|(index, profile_id)| {
                (
                    profile_id.clone(),
                    i64::try_from(index).expect("provider order index fits in i64"),
                )
            }));
        cx.notify();
        self.begin_simple_task(
            ManagementMutation::ProviderDisplayOrder(agent_id.to_string()),
            cx,
            async move {
                backend
                    .management()
                    .set_agent_model_provider_display_order(MutationRequest::new(
                        vibex_core::AgentModelProviderDisplayOrderSetRequest {
                            agent_id: parsed_agent_id,
                            entries,
                        },
                    ))
                    .await
                    .map_err(crate::app::remote_error_into_vibex)?;
                Ok(management_locale_text_for(
                    active_locale,
                    "Provider order updated",
                    "模型供应商顺序已更新",
                    "模型供應商順序已更新",
                )
                .to_string())
            },
        );
    }

    /// Every Provider row recorded for one Agent, before the display order is
    /// applied.
    ///
    /// This is the whole set, not only the rows drawn: the display-order write
    /// replaces the Agent's order and is rejected unless it names every Profile
    /// the Agent holds. The card may draw fewer when a binding is missing.
    fn provider_rows_for_agent(
        &self,
        agent_id: &str,
    ) -> Vec<vibex_desktop_model::ProviderProfileProjection> {
        self.snapshot
            .profiles
            .iter()
            .filter(|profile| profile.agent_id == agent_id)
            .cloned()
            .collect()
    }

    /// The route groups this Agent references, in the order the card draws them.
    ///
    /// A drag order wins over the name order, so a row the user moved stays
    /// where it was dropped. A group without an entry sorts last, which is what
    /// puts a newly bound group below the arranged ones.
    fn ordered_agent_route_groups(&self, agent_id: &str) -> Vec<vibex_core::ModelRoute> {
        let referenced = self
            .agent_model_route_bindings
            .iter()
            .filter(|binding| {
                binding.agent_id.as_str() == agent_id && binding.deleted_at_ms.is_none()
            })
            .map(|binding| binding.model_route_id.clone())
            .collect::<Vec<_>>();
        let mut groups = self
            .model_routes
            .iter()
            .filter(|route| route.kind.via_gateway())
            .filter(|route| referenced.contains(&route.id))
            .cloned()
            .collect::<Vec<_>>();
        groups.sort_by_key(|route| {
            (
                self.route_group_display_order
                    .get(&route_group_order_key(agent_id, route.id.as_str()))
                    .copied()
                    .unwrap_or(i64::MAX),
                route.display_name.to_lowercase(),
            )
        });
        groups
    }

    /// Seeds the drag order from the workbench's persisted UI state.
    ///
    /// The composer reads the same map, so the first paint of the Agent card
    /// and the model menu agree before either is dragged again.
    pub(crate) fn set_route_group_order(
        &mut self,
        order: BTreeMap<String, i64>,
        cx: &mut Context<Self>,
    ) {
        if self.route_group_display_order == order {
            return;
        }
        self.route_group_display_order = order;
        cx.notify();
    }

    fn begin_simple_task<F>(
        &mut self,
        mutation: ManagementMutation,
        cx: &mut Context<Self>,
        work: F,
    ) where
        F: std::future::Future<Output = VibexResult<String>> + Send + 'static,
    {
        self.begin_task_with_success(mutation, cx, async move {
            work.await.map(ManagementTaskSuccess::from)
        });
    }

    fn begin_task_with_success<F>(
        &mut self,
        mutation: ManagementMutation,
        cx: &mut Context<Self>,
        work: F,
    ) where
        F: std::future::Future<Output = VibexResult<ManagementTaskSuccess>> + Send + 'static,
    {
        let concurrent_agent_id = mutation.concurrent_agent_id().map(str::to_string);
        if let Some(agent_id) = concurrent_agent_id.as_deref() {
            if self.agent_mutations.contains_key(agent_id) {
                self.notice = Some(
                    management_locale_text(
                        "Another action for this Agent is still pending",
                        "此 Agent 的另一项操作仍在处理中",
                        "此 Agent 的另一項操作仍在處理中",
                    )
                    .into(),
                );
                cx.notify();
                return;
            }
            self.agent_mutations
                .insert(agent_id.to_string(), mutation.clone());
        } else {
            if self.mutation.is_some() {
                self.notice = Some(
                    management_locale_text(
                        "Another management action is still pending",
                        "另一项配置操作仍在处理中",
                        "另一項配置操作仍在處理中",
                    )
                    .into(),
                );
                cx.notify();
                return;
            }
            self.mutation = Some(mutation.clone());
        }
        let completed_mutation = mutation;
        let entity = cx.weak_entity();
        let runner = gpui_tokio::Tokio::spawn(cx, work);
        let task = cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                if let Some(agent_id) = completed_mutation.concurrent_agent_id() {
                    this.agent_mutations.remove(agent_id);
                    this.agent_install_trackers.remove(agent_id);
                } else {
                    this.mutation = None;
                }
                let agent_registry_changed = matches!(
                    &completed_mutation,
                    ManagementMutation::AgentToggle(_)
                        | ManagementMutation::AgentInstall(_)
                        | ManagementMutation::AgentRollback(_)
                        | ManagementMutation::AgentUpdateCheck(_)
                        | ManagementMutation::AgentUninstall(_)
                        | ManagementMutation::AgentDiscovery
                );
                // The order is optimistic: a rejected write leaves the card
                // showing the dropped order, so read it back.
                let refresh_after_failure = agent_registry_changed
                    || matches!(
                        &completed_mutation,
                        ManagementMutation::ProviderDisplayOrder(_)
                    );
                match outcome {
                    Ok(Ok(success)) => {
                        match &completed_mutation {
                            // Both actions persist the editor's own fields, so
                            // the form now matches the record it belongs to —
                            // unless it was edited while the save was still in
                            // flight, which keeps the tab dirty.
                            ManagementMutation::PromptAction(action)
                                if action.starts_with("create")
                                    || action.starts_with("update:") =>
                            {
                                let saved =
                                    success.prompt.as_ref().or_else(|| this.selected_prompt());
                                let dirty = this.prompt_draft_differs(saved, cx);
                                this.navigation
                                    .mark_dirty(ManagementSection::PromptsHooks, dirty);
                            }
                            ManagementMutation::PromptAction(action)
                                if action.starts_with("delete:") =>
                            {
                                if let Some(prompt_id) = action.strip_prefix("delete:") {
                                    this.remove_prompt(prompt_id);
                                }
                            }
                            _ => {}
                        }
                        if let Some((agent_id, state)) = success.agent_install_state
                            && let Some(agent) = this
                                .snapshot
                                .agents
                                .iter_mut()
                                .find(|agent| agent.id == agent_id)
                        {
                            agent.apply_managed_install_state(state);
                        }
                        this.apply_provider_profile_success(&success.provider_profiles);
                        if let Some(preview) = success.native_import_preview {
                            this.native_import_preview = Some(preview);
                        }
                        if let Some(prompt) = success.prompt.as_ref() {
                            // The mutation response is authoritative, so the
                            // row and the editor update with the toast rather
                            // than after the refresh reads the list again.
                            this.apply_prompt_success(prompt);
                            // The editor keeps the text the user just saved and
                            // the sidebar selects what it belongs to, so the
                            // next Save updates that record instead of creating
                            // a second copy of it.
                            this.selected_prompt_id = Some(prompt.id.as_str().to_string());
                            this.navigation
                                .mark_dirty(ManagementSection::PromptsHooks, false);
                            this.nsh.pending_discard_section = None;
                            this.nsh.bump_prompt_editor();
                        }
                        this.notice = Some(success.message);
                        cx.notify();
                        if !matches!(&completed_mutation, ManagementMutation::AgentUpdateCheck(_)) {
                            this.refresh(cx);
                        }
                        if agent_registry_changed {
                            cx.emit(ManagementEvent::AgentRegistryChanged);
                        }
                    }
                    Ok(Err(error)) => {
                        let message = format!("{}: {}", error.code, error.message);
                        if refresh_after_failure {
                            this.refresh(cx);
                        }
                        if agent_registry_changed {
                            cx.emit(ManagementEvent::AgentRegistryChanged);
                        }
                        this.error = Some(message);
                        cx.notify();
                    }
                    Err(error) => {
                        this.error = Some(format!(
                            "{}: {error}",
                            management_error_text(
                                "Config center action failed",
                                "配置中心操作失败",
                                "配置中心操作失敗",
                            )
                        ));
                        if refresh_after_failure {
                            this.refresh(cx);
                        }
                        if agent_registry_changed {
                            cx.emit(ManagementEvent::AgentRegistryChanged);
                        }
                        cx.notify();
                    }
                }
            });
        });
        if let Some(agent_id) = concurrent_agent_id {
            self.agent_mutation_tasks
                .retain(|_, existing| !existing.is_ready());
            self.agent_mutation_tasks.insert(agent_id, task);
        } else {
            self.mutation_task = Some(task);
        }
    }

    fn present_feedback(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let error = self.error.take().or_else(|| self.plugins.error.take());
        let agent_auth_error = self.agent_auth_error.take();
        let notice = self.notice.take().or_else(|| self.plugins.notice.take());

        if let Some(ref err) = error {
            self.nsh.inline_error = Some(err.clone());
            self.nsh.inline_notice = None;
        }
        if let Some(ref err) = agent_auth_error {
            self.nsh.inline_agent_auth_error = Some(err.clone());
        }
        if let Some(ref msg) = notice {
            self.nsh.inline_notice = Some(msg.clone());
            self.nsh.inline_error = None;
        }

        let notification = error
            .map(|error| {
                hint_notification(
                    NotificationType::Error,
                    locale::localize_error_message(&error),
                )
            })
            .or_else(|| {
                agent_auth_error.map(|error| {
                    hint_notification(
                        NotificationType::Error,
                        locale::localize_error_message(&error),
                    )
                })
            })
            .or_else(|| {
                notice.map(|notice| {
                    hint_notification(NotificationType::Info, locale::localize_ui_message(&notice))
                })
            });
        let Some(notification) = notification else {
            return;
        };

        window.defer(cx, move |window, cx| {
            if Theme::global(cx).notification.placement != Anchor::TopCenter {
                Theme::global_mut(cx).notification.placement = Anchor::TopCenter;
            }
            hint_layer::push(
                window,
                notification
                    .id::<ManagementCenterFeedbackNotification>()
                    .autohide(true),
                cx,
            );
        });
    }

    /// Opens the MCP editor, either for a new server or for an existing one.
    fn open_mcp_editor(
        &mut self,
        server_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let existing = server_id.as_deref().and_then(|id| {
            self.snapshot
                .mcp_servers
                .iter()
                .find(|server| server.id.as_str() == id)
                .cloned()
        });
        // The editor takes the section body, so the other panes stand down.
        self.mcp_market_open = false;
        self.mcp_import_open = false;
        self.mcp_discovery = None;
        self.mcp_market_install_target = None;
        self.mcp_transport_draft = existing
            .as_ref()
            .map(|server| server.transport_kind)
            .unwrap_or(vibex_core::McpServerTransportKind::Stdio);
        self.mcp_scope_draft = existing
            .as_ref()
            .map(|server| server.scope_kind)
            .unwrap_or(vibex_core::McpServerScopeKind::User);
        let set = |state: &Entity<InputState>,
                   value: String,
                   window: &mut Window,
                   cx: &mut Context<Self>| {
            state.update(cx, |state, cx| state.set_value(value, window, cx));
        };
        set(
            &self.mcp_name_draft,
            existing
                .as_ref()
                .map(|server| server.display_name.clone())
                .unwrap_or_default(),
            window,
            cx,
        );
        set(
            &self.mcp_command_draft,
            existing
                .as_ref()
                .and_then(|server| server.command.clone())
                .unwrap_or_default(),
            window,
            cx,
        );
        let args = existing
            .as_ref()
            .map(|server| server.args.join("\n"))
            .unwrap_or_default();
        self.mcp_args_draft
            .update(cx, |state, cx| state.set_value(args, window, cx));
        set(
            &self.mcp_url_draft,
            existing
                .as_ref()
                .and_then(|server| server.url.clone())
                .unwrap_or_default(),
            window,
            cx,
        );
        set(
            &self.mcp_description_draft,
            existing
                .as_ref()
                .and_then(|server| server.description.clone())
                .unwrap_or_default(),
            window,
            cx,
        );
        let env = existing
            .as_ref()
            .map(|server| {
                server
                    .env
                    .iter()
                    .map(|entry| format!("{}={}", entry.name, entry.value))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();
        let headers = existing
            .as_ref()
            .map(|server| {
                server
                    .headers
                    .iter()
                    .map(|entry| format!("{}: {}", entry.name, entry.value))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();
        self.mcp_env_draft
            .update(cx, |state, cx| state.set_value(env, window, cx));
        self.mcp_headers_draft
            .update(cx, |state, cx| state.set_value(headers, window, cx));

        self.editing_mcp_server_id = server_id;
        self.mcp_editor_open = true;
        self.navigation.mark_dirty(ManagementSection::Mcp, false);
        self.nsh.mcp_pending_discard_section = None;
        self.error = None;
        cx.notify();
    }

    fn close_mcp_editor(&mut self, cx: &mut Context<Self>) {
        self.mcp_editor_open = false;
        self.editing_mcp_server_id = None;
        self.navigation.mark_dirty(ManagementSection::Mcp, false);
        self.nsh.mcp_pending_discard_section = None;
        cx.notify();
    }

    /// Skill editor: opens for a new Skill or for an existing one.
    fn open_skill_editor(
        &mut self,
        skill_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let existing = skill_id.as_deref().and_then(|id| {
            self.snapshot
                .skills
                .iter()
                .find(|skill| skill.id.as_str() == id)
                .cloned()
        });
        self.skill_market_open = false;
        self.skill_import_open = false;
        self.skill_discovery = None;
        self.skill_market_install_target = None;
        self.skill_market_document = None;
        self.skill_market_install_armed = false;
        self.skill_name_draft.update(cx, |state, cx| {
            state.set_value(
                existing
                    .as_ref()
                    .map(|skill| skill.display_name.clone())
                    .unwrap_or_default(),
                window,
                cx,
            )
        });
        self.skill_description_draft.update(cx, |state, cx| {
            state.set_value(
                existing
                    .as_ref()
                    .and_then(|skill| skill.description.clone())
                    .unwrap_or_default(),
                window,
                cx,
            )
        });
        self.skill_body_draft.update(cx, |state, cx| {
            state.set_value(
                existing
                    .as_ref()
                    .and_then(|skill| skill.body.clone())
                    .unwrap_or_default(),
                window,
                cx,
            )
        });
        self.editing_skill_id = skill_id;
        self.skill_editor_open = true;
        self.navigation.mark_dirty(ManagementSection::Skills, false);
        self.nsh.skill_pending_discard_section = None;
        self.error = None;
        cx.notify();
    }

    fn close_skill_editor(&mut self, cx: &mut Context<Self>) {
        self.skill_editor_open = false;
        self.editing_skill_id = None;
        self.navigation.mark_dirty(ManagementSection::Skills, false);
        self.nsh.skill_pending_discard_section = None;
        cx.notify();
    }

    /// Agent a newly created MCP server is enabled for.
    ///
    /// The Config Center has no project-scoped selector, so a server authored
    /// here is a user-scope resource; it is enabled for the Agent that is
    /// currently selected so it can be used straight away.
    fn selected_mcp_source_agent(&self) -> AgentId {
        self.selected_agent_id
            .as_deref()
            .and_then(|id| AgentId::parse(id).ok())
            .or_else(|| {
                self.snapshot
                    .agents
                    .iter()
                    .find(|agent| agent.added)
                    .map(|agent| agent.id.clone())
            })
            .unwrap_or_else(|| AgentId::parse("claude").expect("builtin Agent id is valid"))
    }

    /// Show the native-import view in the section body.
    fn open_mcp_import(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.mutation.is_some() {
            return;
        }
        self.mcp_market_open = false;
        self.mcp_editor_open = false;
        self.navigation.mark_dirty(ManagementSection::Mcp, false);
        self.nsh.mcp_pending_discard_section = None;
        self.mcp_import_open = true;
        self.mcp_discovery = None;
        self.discover_mcp_servers(cx);
    }

    fn discover_mcp_servers(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.mutation = Some(ManagementMutation::McpAction("discover".into()));
        self.error = None;
        let entity = cx.weak_entity();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .discover_mcp_sources(vibex_core::McpServerDiscoverRequest {
                    source_agent_id: None,
                })
                .await
                .map_err(crate::app::remote_error_into_vibex)
        });
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                this.mutation = None;
                match outcome {
                    Ok(Ok(discovery)) => {
                        this.notice = Some(match locale::current_locale() {
                            ResolvedLocale::En => format!(
                                "Discovered {} MCP candidate(s)",
                                discovery.discoveries.len()
                            ),
                            ResolvedLocale::ZhCn => {
                                format!("发现 {} 个 MCP 候选项", discovery.discoveries.len())
                            }
                            ResolvedLocale::ZhTw => {
                                format!("發現 {} 個 MCP 候選項", discovery.discoveries.len())
                            }
                            _ => format!(
                                "Discovered {} MCP candidate(s)",
                                discovery.discoveries.len()
                            ),
                        });
                        this.mcp_discovery = Some(discovery);
                    }
                    Ok(Err(error)) => {
                        this.error = Some(format!("{}: {}", error.code, error.message));
                    }
                    Err(error) => {
                        this.error = Some(format!(
                            "{}: {error}",
                            management_error_text(
                                "MCP discovery failed",
                                "MCP 探测失败",
                                "MCP 探測失敗",
                            )
                        ));
                    }
                }
                cx.notify();
            });
        }));
    }

    /// Agents a market install may target, defaulting to every added Agent.
    fn market_default_agents(&self) -> BTreeSet<String> {
        self.snapshot
            .agents
            .iter()
            .filter(|agent| agent.added)
            .map(|agent| agent.id.as_str().to_string())
            .collect()
    }

    /// Show the MCP market in place of the server list.
    ///
    /// The market is a view of the section rather than an overlay, so it can
    /// keep the sidebar and section chrome the user navigated from.
    fn open_mcp_market(&mut self, cx: &mut Context<Self>) {
        if self.mutation.is_some() {
            return;
        }
        self.mcp_market_open = true;
        self.mcp_import_open = false;
        self.mcp_editor_open = false;
        self.navigation.mark_dirty(ManagementSection::Mcp, false);
        self.nsh.mcp_pending_discard_section = None;
        self.mcp_market_install_target = None;
        self.mcp_market_install_agents = self.market_default_agents();
        // Every open is a fresh question: the registry is asked again rather
        // than answered from a walk that may be hours old.
        self.mcp_market_entries.clear();
        self.mcp_market_total = 0;
        self.mcp_market_page = 1;
        self.mcp_market_transport = None;
        self.mcp_market_next_cursor = None;
        self.mcp_market_effective_queries.clear();
        self.mcp_market_search_notice = None;
        self.mcp_market_icon_pending.clear();
        self.cancel_mcp_market_auto_search();
        self.nsh.bump_mcp_market_query();
        self.request_mcp_market(McpMarketRequest::Search, cx);
    }

    /// Ask the registry the current question now.
    ///
    /// A page is addressed by offset because a pager counts pages, and the
    /// runtime walks the registry's cursor until that offset is covered. The
    /// cursor of the answer is kept so the next page starts where this one
    /// ended instead of walking from the first result again.
    fn search_mcp_market(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_mcp_market_auto_search();
        self.request_mcp_market(McpMarketRequest::Search, cx);
    }

    /// Drop a pending automatic search.
    ///
    /// Every path that asks immediately or abandons the view calls this, so a
    /// timer left over from an earlier keystroke cannot ask a question the user
    /// has already answered with Enter, a filter, or a section change.
    fn cancel_mcp_market_auto_search(&mut self) {
        self.mcp_market_auto_search_generation =
            self.mcp_market_auto_search_generation.wrapping_add(1);
        self.mcp_market_auto_search_task = None;
    }

    /// Search once the MCP query has been still for a moment.
    ///
    /// The field is live, so every edit replaces the previous wait and the
    /// request reads the text that is actually in the field when it runs. The
    /// edit also invalidates an answer already in flight, so a slow reply for
    /// the old query cannot replace the list while the new one is pending.
    fn schedule_mcp_market_auto_search(&mut self, cx: &mut Context<Self>) {
        self.cancel_mcp_market_auto_search();
        if !self.mcp_market_open {
            return;
        }
        self.mcp_market_generation = self.mcp_market_generation.wrapping_add(1);
        let generation = self.mcp_market_auto_search_generation;
        let entity = cx.weak_entity();
        self.mcp_market_auto_search_task = Some(cx.spawn(async move |_, cx| {
            cx.background_executor()
                .timer(MARKET_AUTO_SEARCH_DEBOUNCE)
                .await;
            let _ = entity.update(cx, |this, cx| {
                if this.mcp_market_auto_search_generation != generation {
                    return;
                }
                this.mcp_market_auto_search_task = None;
                if management_primary_section(this.navigation.active) != ManagementSection::Mcp
                    || !this.mcp_market_open
                    || this.mcp_market_install_target.is_some()
                    || this.mutation.is_some()
                {
                    return;
                }
                this.request_mcp_market(McpMarketRequest::Search, cx);
            });
        }));
    }

    fn request_mcp_market(&mut self, request: McpMarketRequest, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let query = self.mcp_market_query.read(cx).value().trim().to_string();
        if request.starts_a_new_result_set() {
            self.mcp_market_loading = true;
            self.mcp_market_page = 1;
            self.mcp_market_next_cursor = None;
            self.mcp_market_effective_queries.clear();
            self.mcp_market_search_notice = None;
            cx.notify();
        }
        self.mcp_market_error = None;
        self.mcp_market_generation = self.mcp_market_generation.wrapping_add(1);
        let generation = self.mcp_market_generation;
        let page = self.mcp_market_page.max(1);
        let offset = page.saturating_sub(1).saturating_mul(MARKET_PAGE_SIZE);
        let transport = self
            .mcp_market_transport
            .map(MarketTransportFilter::request_filter);
        // Only the page this view already walked past needs a cursor: a first
        // page is faster from the registry's own beginning, and asking with a
        // stale cursor would read a result set that has since changed.
        let cursor = (offset > 0)
            .then(|| self.mcp_market_next_cursor.clone())
            .flatten();
        let entity = cx.weak_entity();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .search_mcp_market(vibex_core::McpMarketSearchRequest {
                    query: (!query.is_empty()).then_some(query),
                    limit: Some(MARKET_PAGE_SIZE as u32),
                    offset: Some(offset.min(u32::MAX as usize) as u32),
                    cursor,
                    transport,
                })
                .await
                .map_err(crate::app::remote_error_into_vibex)
        });
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                // A reply from a request the user has already moved past would
                // otherwise replace the list under them.
                if this.mcp_market_generation != generation {
                    return;
                }
                this.mcp_market_loading = false;
                match outcome {
                    Ok(Ok(response)) => {
                        // A page past the end can only happen when the result
                        // set shrank under the pager; asking for the last page
                        // that exists is better than showing an empty grid.
                        let last_page = market_page_count(response.total_matches);
                        if response.entries.is_empty()
                            && this.mcp_market_page > last_page
                            && response.total_matches > 0
                        {
                            this.mcp_market_page = last_page;
                            this.request_mcp_market(McpMarketRequest::Page, cx);
                            return;
                        }
                        this.mcp_market_entries = response.entries;
                        this.mcp_market_total = response.total_matches;
                        this.mcp_market_has_more = response.has_more;
                        this.mcp_market_next_cursor = response.next_cursor;
                        this.mcp_market_effective_queries = response.effective_queries;
                        this.mcp_market_search_notice = response.search_notice;
                        this.load_mcp_market_icons(cx);
                    }
                    Ok(Err(error)) => {
                        this.mcp_market_error =
                            Some(management_market_error_text(&error.code, &error.message));
                    }
                    Err(error) => this.mcp_market_error = Some(format!("{error}")),
                }
                cx.notify();
            });
        }));
    }

    /// Load the picture of every market entry or installed MCP server on screen.
    ///
    /// The bytes come from the runtime, so this is one request per card rather
    /// than one per frame, and a picture already in hand is not asked for
    /// again. A failure is simply no picture: the card keeps its transport
    /// glyph, which is what it shows for an entry that published none.
    fn load_mcp_market_icons(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let wanted_entry_ids = self
            .mcp_market_entries
            .iter()
            .filter(|entry| entry.icon_url.is_some())
            .map(|entry| entry.id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .filter(|id| {
                !self.nsh.market_icon_data_uris.contains_key(id)
                    && !self.mcp_market_icon_pending.contains(id)
            })
            .collect::<Vec<_>>();
        for entry_id in wanted_entry_ids {
            self.mcp_market_icon_pending.insert(entry_id.clone());
            let entity = cx.weak_entity();
            let backend = backend.clone();
            let request_id = entry_id.clone();
            // The runtime reads the picture on a blocking worker, and
            // `spawn_blocking` needs a reactor. The read has to start on Tokio
            // rather than on the foreground executor, where it would panic.
            let runner = gpui_tokio::Tokio::spawn(cx, async move {
                backend.management().mcp_market_icon(request_id).await
            });
            cx.spawn(async move |_, cx| {
                let loaded = runner.await.ok().and_then(Result::ok);
                let _ = entity.update(cx, |this, cx| {
                    this.mcp_market_icon_pending.remove(&entry_id);
                    let Some(icon) = loaded else {
                        return;
                    };
                    if icon.bytes.is_empty() {
                        return;
                    }
                    this.nsh
                        .store_market_icon(entry_id, icon.mime.as_deref(), &icon.bytes);
                    cx.notify();
                });
            })
            .detach();
        }

        let wanted_urls = self
            .snapshot
            .mcp_servers
            .iter()
            .filter_map(|server| mcp_market_icon_url(&server.tags))
            .map(str::to_string)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .filter(|url| {
                !self.nsh.market_icon_data_uris.contains_key(url)
                    && !self.skill_market_icon_pending.contains(url)
            })
            .collect::<Vec<_>>();
        for url in wanted_urls {
            self.skill_market_icon_pending.insert(url.clone());
            let entity = cx.weak_entity();
            let backend = backend.clone();
            let request_url = url.clone();
            let runner = gpui_tokio::Tokio::spawn(cx, async move {
                backend.management().market_asset(request_url).await
            });
            cx.spawn(async move |_, cx| {
                let loaded = runner.await.ok().and_then(Result::ok);
                let _ = entity.update(cx, |this, cx| {
                    this.skill_market_icon_pending.remove(&url);
                    let Some(asset) = loaded else {
                        return;
                    };
                    if asset.bytes.is_empty() {
                        return;
                    }
                    this.nsh
                        .store_market_icon(url, asset.mime.as_deref(), &asset.bytes);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// Open the install form for one entry.
    fn begin_mcp_market_install(
        &mut self,
        entry: vibex_core::McpMarketEntry,
        cx: &mut Context<Self>,
    ) {
        self.cancel_mcp_market_auto_search();
        self.mcp_market_install_agents = self.market_default_agents();
        self.mcp_market_install_target = Some(entry);
        cx.notify();
    }

    fn open_skill_market(&mut self, cx: &mut Context<Self>) {
        if self.mutation.is_some() {
            return;
        }
        self.skill_market_open = true;
        self.skill_import_open = false;
        self.skill_editor_open = false;
        self.navigation.mark_dirty(ManagementSection::Skills, false);
        self.nsh.skill_pending_discard_section = None;
        self.skill_market_install_target = None;
        self.skill_market_document = None;
        self.skill_market_install_armed = false;
        self.skill_market_install_agents = self.market_default_agents();
        self.nsh.bump_skill_market_query();
        self.search_skill_market(cx);
    }

    /// Ask the Skill market the current question now.
    fn search_skill_market(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.cancel_skill_market_auto_search();
        let query = skill_market_search_query(&self.skill_market_query.read(cx).value());
        let sort = self.skill_market_sort;
        self.skill_market_generation = self.skill_market_generation.wrapping_add(1);
        let generation = self.skill_market_generation;
        self.skill_market_loading = true;
        self.skill_market_error = None;
        // A new search is a new result set, so it starts from the first screen
        // and forgets the page the previous one had reached.
        self.skill_market_page = 1;
        self.skill_market_next_cursor = None;
        self.skill_market_loading_more = false;
        let entity = cx.weak_entity();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .search_skill_market(vibex_core::SkillMarketSearchRequest {
                    query,
                    limit: Some(SKILL_MARKET_FETCH_LIMIT),
                    cursor: None,
                    sort: Some(sort),
                })
                .await
                .map_err(crate::app::remote_error_into_vibex)
        });
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                // A reply from a query the field has already moved past would
                // otherwise replace the list under the reader.
                if this.skill_market_generation != generation {
                    return;
                }
                this.skill_market_loading = false;
                match outcome {
                    Ok(Ok(response)) => {
                        this.skill_market_entries = response.entries;
                        this.skill_market_next_cursor = response.next_cursor;
                        this.load_skill_market_summaries(cx);
                        this.load_skill_market_icons(cx);
                    }
                    Ok(Err(error)) => {
                        this.skill_market_error =
                            Some(format!("{}: {}", error.code, error.message));
                    }
                    Err(error) => this.skill_market_error = Some(format!("{error}")),
                }
                cx.notify();
            });
        }));
    }

    /// Drop a pending automatic search.
    ///
    /// Every path that asks immediately or abandons the view calls this, so a
    /// timer left over from an earlier keystroke cannot ask a question the user
    /// has already answered with Enter, a sort, or a section change.
    fn cancel_skill_market_auto_search(&mut self) {
        self.skill_market_auto_search_generation =
            self.skill_market_auto_search_generation.wrapping_add(1);
        self.skill_market_auto_search_task = None;
    }

    /// Search once the Skill query has been still for a moment.
    ///
    /// The field is live, so every edit replaces the previous wait and the
    /// request reads the text that is actually in the field when it runs. The
    /// edit also invalidates an answer already in flight, so a slow reply for
    /// the old query cannot replace the list while the new one is pending.
    fn schedule_skill_market_auto_search(&mut self, cx: &mut Context<Self>) {
        self.cancel_skill_market_auto_search();
        if !self.skill_market_open {
            return;
        }
        self.skill_market_generation = self.skill_market_generation.wrapping_add(1);
        let generation = self.skill_market_auto_search_generation;
        let entity = cx.weak_entity();
        self.skill_market_auto_search_task = Some(cx.spawn(async move |_, cx| {
            cx.background_executor()
                .timer(MARKET_AUTO_SEARCH_DEBOUNCE)
                .await;
            let _ = entity.update(cx, |this, cx| {
                if this.skill_market_auto_search_generation != generation {
                    return;
                }
                this.skill_market_auto_search_task = None;
                if management_primary_section(this.navigation.active) != ManagementSection::Skills
                    || !this.skill_market_open
                    || this.skill_market_install_target.is_some()
                    || this.mutation.is_some()
                {
                    return;
                }
                this.search_skill_market(cx);
            });
        }));
    }

    /// Append the registry's next page to the list already on screen.
    ///
    /// Only the browse list pages: a ranked search is answered in one response,
    /// so it has no cursor to follow and the control is not offered.
    fn load_more_skill_market(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(cursor) = self.skill_market_next_cursor.clone() else {
            return;
        };
        if self.skill_market_loading_more {
            return;
        }
        let query = skill_market_search_query(&self.skill_market_query.read(cx).value());
        let sort = self.skill_market_sort;
        let generation = self.skill_market_generation;
        self.skill_market_loading_more = true;
        self.skill_market_error = None;
        let entity = cx.weak_entity();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .search_skill_market(vibex_core::SkillMarketSearchRequest {
                    query,
                    limit: Some(SKILL_MARKET_FETCH_LIMIT),
                    cursor: Some(cursor),
                    sort: Some(sort),
                })
                .await
                .map_err(crate::app::remote_error_into_vibex)
        });
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                // A new query starts a new result set; this older page must not
                // be appended to it.
                if this.skill_market_generation != generation {
                    return;
                }
                this.skill_market_loading_more = false;
                match outcome {
                    Ok(Ok(response)) => {
                        // The registry's cursor pages do not overlap, but a
                        // republished catalog can repeat an entry across them,
                        // and a duplicated card is worse than a missing one.
                        for entry in response.entries {
                            if !this
                                .skill_market_entries
                                .iter()
                                .any(|existing| existing.id == entry.id)
                            {
                                this.skill_market_entries.push(entry);
                            }
                        }
                        this.skill_market_next_cursor = response.next_cursor;
                        this.load_skill_market_summaries(cx);
                        this.load_skill_market_icons(cx);
                    }
                    Ok(Err(error)) => {
                        this.skill_market_error =
                            Some(format!("{}: {}", error.code, error.message));
                    }
                    Err(error) => this.skill_market_error = Some(format!("{error}")),
                }
                cx.notify();
            });
        }));
    }

    /// Load the owner picture each Skill card leads with.
    ///
    /// A Skill publishes no logo of its own, so the repository owner's avatar is
    /// what the card shows; it is loaded through the runtime like every other
    /// market picture, and keyed by its own URL so two Skills of one owner cost
    /// one fetch.
    fn load_skill_market_icons(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let mut wanted = self
            .skill_market_entries
            .iter()
            .filter_map(|entry| entry.icon_url.clone())
            .collect::<BTreeSet<_>>();
        wanted.extend(
            self.snapshot
                .skills
                .iter()
                .filter_map(|skill| skill.source_uri.as_deref())
                .filter_map(skill_market_icon_url_for_source_uri),
        );
        let wanted = wanted
            .into_iter()
            .filter(|url| {
                !self.nsh.market_icon_data_uris.contains_key(url)
                    && !self.skill_market_icon_pending.contains(url)
            })
            .collect::<BTreeSet<_>>();
        for url in wanted {
            self.skill_market_icon_pending.insert(url.clone());
            let entity = cx.weak_entity();
            let backend = backend.clone();
            let request_url = url.clone();
            // The runtime reads the avatar on a blocking worker, so like every
            // other market read it starts on Tokio; polling it from the
            // foreground executor would leave `spawn_blocking` without a
            // reactor and panic the app.
            let runner = gpui_tokio::Tokio::spawn(cx, async move {
                backend.management().market_asset(request_url).await
            });
            cx.spawn(async move |_, cx| {
                let loaded = runner.await.ok().and_then(Result::ok);
                let _ = entity.update(cx, |this, cx| {
                    this.skill_market_icon_pending.remove(&url);
                    let Some(asset) = loaded else {
                        return;
                    };
                    if asset.bytes.is_empty() {
                        return;
                    }
                    this.nsh
                        .store_market_icon(url, asset.mime.as_deref(), &asset.bytes);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// Read what the Skills on the page say of themselves.
    ///
    /// The catalog's list is a name and a counter; the description is the one
    /// part of a card that has to be read from the catalog's own page for the
    /// Skill. It is asked for once per entry and kept, and a failure is simply
    /// no description: the card is still a card without it. Only the entries on
    /// the page being looked at are asked for, because a description nobody has
    /// scrolled to is a request the reader never gets the answer to.
    fn load_skill_market_summaries(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let page = market_page(self.skill_market_page, self.skill_market_entries.len());
        let wanted = market_page_slice(&self.skill_market_entries, page)
            .iter()
            .filter(|entry| {
                !self.skill_market_summaries.contains_key(&entry.id)
                    && !self.skill_market_summary_pending.contains(&entry.id)
            })
            .cloned()
            .collect::<Vec<_>>();
        if wanted.is_empty() {
            return;
        }
        let wanted_chunks: Vec<Vec<vibex_core::SkillMarketEntry>> =
            wanted.chunks(4).map(|chunk| chunk.to_vec()).collect();
        for chunk in wanted_chunks {
            let chunk_ids: Vec<String> = chunk.iter().map(|entry| entry.id.clone()).collect();
            for id in &chunk_ids {
                self.skill_market_summary_pending.insert(id.clone());
            }
            let backend = backend.clone();
            let entity = cx.weak_entity();
            let runner = gpui_tokio::Tokio::spawn(cx, async move {
                backend
                    .management()
                    .skill_market_summaries(vibex_core::SkillMarketSummaryRequest {
                        entries: chunk,
                    })
                    .await
                    .map_err(crate::app::remote_error_into_vibex)
            });
            cx.spawn(async move |_, cx| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    for id in &chunk_ids {
                        this.skill_market_summary_pending.remove(id);
                    }
                    if let Ok(Ok(response)) = outcome {
                        for (id, summary) in response.summaries {
                            this.skill_market_summaries.entry(id).or_insert(summary);
                        }
                        // An entry the catalog answered without a description is
                        // remembered as empty, so paging back to it does not ask
                        // the same question again. A failed request is not
                        // remembered, so the next visit can retry it.
                        for id in chunk_ids {
                            this.skill_market_summaries.entry(id).or_default();
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// Fetch the document before offering install.
    ///
    /// Installing a Skill writes model instructions, so the full text is
    /// disclosed first; the same bytes are then sent back on install.
    fn begin_skill_market_install(
        &mut self,
        entry: vibex_core::SkillMarketEntry,
        cx: &mut Context<Self>,
    ) {
        self.cancel_skill_market_auto_search();
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.skill_market_install_target = Some(entry.clone());
        self.skill_market_document = None;
        // A new target is a new approval: whatever the last card was armed
        // with must not install this one.
        self.skill_market_install_armed = false;
        self.skill_market_preview_loading = true;
        self.skill_market_error = None;
        let entity = cx.weak_entity();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .skill_market_document(vibex_core::SkillMarketDocumentRequest {
                    entry_id: entry.id.clone(),
                    source: entry.source.clone(),
                    slug: entry.slug.clone(),
                })
                .await
                .map_err(crate::app::remote_error_into_vibex)
        });
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                this.skill_market_preview_loading = false;
                match outcome {
                    Ok(Ok(document)) => {
                        this.skill_market_document = Some(document);
                        // The reader already pressed Install while the folder
                        // was being read; the documented bytes are here now, so
                        // the click is honoured without a second press.
                        if this.skill_market_install_armed {
                            this.skill_market_install_armed = false;
                            this.confirm_skill_market_install(cx);
                        }
                    }
                    Ok(Err(error)) => {
                        // A failed read is not an approval; the next click
                        // retries the read rather than installing on top of it.
                        this.skill_market_install_armed = false;
                        this.skill_market_error =
                            Some(format!("{}: {}", error.code, error.message));
                    }
                    Err(error) => {
                        this.skill_market_install_armed = false;
                        this.skill_market_error = Some(format!("{error}"));
                    }
                }
                cx.notify();
            });
        }));
    }

    fn confirm_skill_market_install(&mut self, cx: &mut Context<Self>) {
        let Some(entry) = self.skill_market_install_target.clone() else {
            return;
        };
        let Some(document) = self.skill_market_document.clone() else {
            // The document is what an install writes, so there is nothing to
            // send while the folder is still being read. The press is
            // remembered and run the moment it lands. A press after a failed
            // read starts the read over, so the button is never a dead end.
            self.skill_market_install_armed = true;
            if self.skill_market_preview_loading {
                cx.notify();
            } else {
                self.begin_skill_market_install(entry, cx);
                self.skill_market_install_armed = true;
                cx.notify();
            }
            return;
        };
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let mut agent_ids = Vec::new();
        for agent_id in &self.skill_market_install_agents {
            if let Ok(parsed) = vibex_core::AgentId::parse(agent_id) {
                agent_ids.push(parsed);
            }
        }
        if agent_ids.is_empty() {
            self.error = Some(
                management_error_text(
                    "Select at least one Agent",
                    "请至少选择一个 Agent",
                    "請至少選擇一個 Agent",
                )
                .to_string(),
            );
            return;
        }
        let display_name = entry.name.clone();
        let active_locale = locale::current_locale();
        self.mutation = Some(ManagementMutation::SkillAction(format!(
            "marketInstall:{}",
            entry.id
        )));
        self.error = None;
        let entity = cx.weak_entity();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .install_skill_market_entry(MutationRequest::new(
                    vibex_core::SkillMarketInstallRequest {
                        entry_id: entry.id,
                        agent_ids,
                        document,
                    },
                ))
                .await
                .map_err(crate::app::remote_error_into_vibex)
        });
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                this.mutation = None;
                match outcome {
                    Ok(Ok(result)) => {
                        this.selected_skill_id = Some(result.skill.id.as_str().to_string());
                        this.skill_market_install_target = None;
                        this.skill_market_document = None;
                        this.skill_market_install_armed = false;
                        this.skill_market_open = false;
                        this.notice = Some(match active_locale {
                            ResolvedLocale::En => format!(
                                "Installed Skill {display_name} for {} Agent(s)",
                                result.enabled_agent_ids.len()
                            ),
                            ResolvedLocale::ZhCn => format!(
                                "已为 {} 个 Agent 安装 Skill {display_name}",
                                result.enabled_agent_ids.len()
                            ),
                            ResolvedLocale::ZhTw => format!(
                                "已為 {} 個 Agent 安裝 Skill {display_name}",
                                result.enabled_agent_ids.len()
                            ),
                            _ => format!(
                                "Installed Skill {display_name} for {} Agent(s)",
                                result.enabled_agent_ids.len()
                            ),
                        });
                        this.refresh(cx);
                    }
                    Ok(Err(error)) => {
                        this.error = Some(format!("{}: {}", error.code, error.message));
                    }
                    Err(error) => {
                        this.error = Some(format!(
                            "{}: {error}",
                            management_error_text(
                                "Skill market install failed",
                                "Skill 市场安装失败",
                                "Skill 市場安裝失敗",
                            )
                        ));
                    }
                }
                cx.notify();
            });
        }));
    }

    fn import_mcp_discovery(&mut self, discovery_id: String, cx: &mut Context<Self>) {
        let Some(item) = self
            .mcp_discovery
            .as_ref()
            .and_then(|response| {
                response
                    .discoveries
                    .iter()
                    .find(|item| item.discovery_id == discovery_id)
            })
            .cloned()
        else {
            return;
        };
        let Some(selection) = mcp_import_selection_from_discovery(item) else {
            return;
        };
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let mutation = ManagementMutation::McpAction(format!("import:{discovery_id}"));
        self.mutation = Some(mutation);
        self.error = None;
        let active_locale = locale::current_locale();
        let entity = cx.weak_entity();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .import_mcp_servers(MutationRequest::new(vibex_core::McpServerImportRequest {
                    selections: vec![selection],
                }))
                .await
                .map_err(crate::app::remote_error_into_vibex)
        });
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                this.mutation = None;
                match outcome {
                    Ok(Ok(result)) => {
                        if let Some(imported) = result.imported.first() {
                            this.selected_mcp_id = Some(imported.id.as_str().to_string());
                        }
                        this.mcp_import_open = false;
                        this.mcp_discovery = None;
                        this.notice = Some(match active_locale {
                            ResolvedLocale::En => format!(
                                "Imported {} MCP server(s), updated {}",
                                result.created_count, result.updated_count
                            ),
                            ResolvedLocale::ZhCn => format!(
                                "已导入 {} 个 MCP 服务，更新 {} 个",
                                result.created_count, result.updated_count
                            ),
                            ResolvedLocale::ZhTw => format!(
                                "已匯入 {} 個 MCP 服務，更新 {} 個",
                                result.created_count, result.updated_count
                            ),
                            _ => format!(
                                "Imported {} MCP server(s), updated {}",
                                result.created_count, result.updated_count
                            ),
                        });
                        this.refresh(cx);
                    }
                    Ok(Err(error)) => {
                        this.error = Some(format!("{}: {}", error.code, error.message));
                        cx.notify();
                    }
                    Err(error) => {
                        this.error = Some(format!(
                            "{}: {error}",
                            management_error_text(
                                "MCP import failed",
                                "MCP 导入失败",
                                "MCP 匯入失敗",
                            )
                        ));
                        cx.notify();
                    }
                }
            });
        }));
    }

    fn validate_mcp_server(&mut self, id: String, cx: &mut Context<Self>) {
        let (Ok(mcp_server_id), Some(backend)) = (
            vibex_core::McpServerId::parse(id.clone()),
            self.backend.clone(),
        ) else {
            return;
        };
        if self.mutation.is_some() {
            return;
        }
        self.mutation = Some(ManagementMutation::McpAction(format!("validate:{id}")));
        self.error = None;
        let active_locale = locale::current_locale();
        let entity = cx.weak_entity();
        let validated_id = id;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .validate_mcp_server(vibex_core::McpServerValidateRequest {
                    mcp_server_id: Some(mcp_server_id),
                    candidate: None,
                })
                .await
                .map_err(crate::app::remote_error_into_vibex)
        });
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                this.mutation = None;
                match outcome {
                    Ok(Ok(result)) => {
                        let failed = result.status == vibex_core::McpServerValidationStatus::Fail;
                        let message = format!(
                            "{}: {}",
                            management_mcp_validation_status_label(result.status, active_locale),
                            result.message
                        );
                        this.mcp_validation = Some((validated_id, message.clone(), failed));
                        this.notice = Some(message);
                    }
                    Ok(Err(error)) => {
                        this.error = Some(format!("{}: {}", error.code, error.message));
                    }
                    Err(error) => {
                        this.error = Some(format!("MCP validation task failed: {error}"));
                    }
                }
                cx.notify();
            });
        }));
    }

    fn set_mcp_agent_matrix(
        &mut self,
        id: String,
        agent_id: AgentId,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(matrix) = self
            .snapshot
            .mcp_servers
            .iter()
            .find(|server| server.id.as_str() == id)
            .map(|server| {
                updated_mcp_agent_matrix(server.agent_matrix.clone(), agent_id.clone(), enabled)
            })
        else {
            self.error = Some(
                management_error_text(
                    "MCP server was not found",
                    "未找到 MCP 服务",
                    "找不到 MCP 服務",
                )
                .into(),
            );
            cx.notify();
            return;
        };
        let (Ok(mcp_server_id), Some(backend)) = (
            vibex_core::McpServerId::parse(id.clone()),
            self.backend.clone(),
        ) else {
            return;
        };
        let active_locale = locale::current_locale();
        self.begin_simple_task(
            ManagementMutation::McpAction(format!("agent-matrix:{id}")),
            cx,
            async move {
                backend
                    .management()
                    .set_mcp_server_agent_matrix(MutationRequest::new(
                        vibex_core::McpServerSetAgentMatrixRequest {
                            mcp_server_id,
                            agent_matrix: matrix,
                        },
                    ))
                    .await
                    .map_err(crate::app::remote_error_into_vibex)?;
                Ok(format!(
                    "{}: {}",
                    management_locale_text_for(
                        active_locale,
                        "Agent enablement",
                        "Agent 启用范围",
                        "Agent 啟用範圍",
                    ),
                    management_locale_text_for(
                        active_locale,
                        if enabled { "Enabled" } else { "Disabled" },
                        if enabled { "已启用" } else { "已停用" },
                        if enabled { "已啟用" } else { "已停用" },
                    )
                ))
            },
        );
    }

    /// Applies one answer to every Agent the MCP server can be enabled for.
    fn set_mcp_agent_matrix_all(&mut self, id: String, enabled: bool, cx: &mut Context<Self>) {
        let Some(matrix) = self
            .snapshot
            .mcp_servers
            .iter()
            .find(|server| server.id.as_str() == id)
            .map(|server| server.agent_matrix.clone())
        else {
            self.error = Some(
                management_error_text(
                    "MCP server was not found",
                    "未找到 MCP 服务",
                    "找不到 MCP 服務",
                )
                .into(),
            );
            cx.notify();
            return;
        };
        let agent_ids = self
            .snapshot
            .agents
            .iter()
            .filter(|agent| agent.added)
            .map(|agent| agent.id.clone())
            .collect::<Vec<_>>();
        if agent_ids.is_empty() {
            return;
        }
        let matrix = updated_mcp_agent_matrix_all(matrix, agent_ids, enabled);
        let (Ok(mcp_server_id), Some(backend)) = (
            vibex_core::McpServerId::parse(id.clone()),
            self.backend.clone(),
        ) else {
            return;
        };
        let active_locale = locale::current_locale();
        self.begin_simple_task(
            ManagementMutation::McpAction(format!("agent-matrix-all:{id}")),
            cx,
            async move {
                backend
                    .management()
                    .set_mcp_server_agent_matrix(MutationRequest::new(
                        vibex_core::McpServerSetAgentMatrixRequest {
                            mcp_server_id,
                            agent_matrix: matrix,
                        },
                    ))
                    .await
                    .map_err(crate::app::remote_error_into_vibex)?;
                Ok(format!(
                    "{}: {}",
                    management_locale_text_for(
                        active_locale,
                        "Agent enablement",
                        "Agent 启用范围",
                        "Agent 啟用範圍",
                    ),
                    management_locale_text_for(
                        active_locale,
                        if enabled {
                            "All enabled"
                        } else {
                            "All disabled"
                        },
                        if enabled {
                            "全部启用"
                        } else {
                            "全部取消"
                        },
                        if enabled {
                            "全部啟用"
                        } else {
                            "全部取消"
                        },
                    )
                ))
            },
        );
    }

    fn open_skill_import(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.mutation.is_some() {
            return;
        }
        self.skill_market_open = false;
        self.skill_editor_open = false;
        self.navigation.mark_dirty(ManagementSection::Skills, false);
        self.nsh.skill_pending_discard_section = None;
        self.skill_import_open = true;
        self.skill_discovery = None;
        self.discover_skills(cx);
    }

    fn discover_skills(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let workspace_id = self.pairing_workspace_id.clone().or_else(|| {
            self.snapshot
                .graphs
                .iter()
                .find_map(|graph| graph.workspace_id.clone())
                .or_else(|| {
                    self.snapshot
                        .scheduled
                        .iter()
                        .find_map(|task| task.workspace_id.clone())
                })
        });
        self.mutation = Some(ManagementMutation::SkillAction("discover".into()));
        self.error = None;
        let entity = cx.weak_entity();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .discover_skill_sources(vibex_core::SkillDiscoverRequest {
                    source_agent_id: None,
                    workspace_id,
                })
                .await
                .map_err(crate::app::remote_error_into_vibex)
        });
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                this.mutation = None;
                match outcome {
                    Ok(Ok(discovery)) => {
                        this.notice = Some(match locale::current_locale() {
                            ResolvedLocale::En => format!(
                                "Discovered {} Skill candidate(s)",
                                discovery.discoveries.len()
                            ),
                            ResolvedLocale::ZhCn => {
                                format!("发现 {} 个 Skill 候选项", discovery.discoveries.len())
                            }
                            ResolvedLocale::ZhTw => {
                                format!("發現 {} 個 Skill 候選項", discovery.discoveries.len())
                            }
                            _ => format!(
                                "Discovered {} Skill candidate(s)",
                                discovery.discoveries.len()
                            ),
                        });
                        this.skill_discovery = Some(discovery);
                    }
                    Ok(Err(error)) => {
                        this.error = Some(format!("{}: {}", error.code, error.message));
                    }
                    Err(error) => {
                        this.error = Some(format!(
                            "{}: {error}",
                            management_error_text(
                                "Skill discovery failed",
                                "Skill 探测失败",
                                "Skill 探測失敗",
                            )
                        ));
                    }
                }
                cx.notify();
            });
        }));
    }

    fn import_skill_discovery(&mut self, discovery_id: String, cx: &mut Context<Self>) {
        let Some(item) = self
            .skill_discovery
            .as_ref()
            .and_then(|response| {
                response
                    .discoveries
                    .iter()
                    .find(|item| item.discovery_id == discovery_id)
            })
            .cloned()
        else {
            return;
        };
        let Some(selection) = skill_import_selection_from_discovery(item) else {
            return;
        };
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.mutation = Some(ManagementMutation::SkillAction(format!(
            "import:{discovery_id}"
        )));
        self.error = None;
        let active_locale = locale::current_locale();
        let entity = cx.weak_entity();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .import_skills(MutationRequest::new(vibex_core::SkillImportRequest {
                    selections: vec![selection],
                }))
                .await
                .map_err(crate::app::remote_error_into_vibex)
        });
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                this.mutation = None;
                match outcome {
                    Ok(Ok(result)) => {
                        if let Some(imported) = result.imported.first() {
                            this.selected_skill_id = Some(imported.id.as_str().to_string());
                        }
                        this.skill_import_open = false;
                        this.skill_discovery = None;
                        this.notice = Some(match active_locale {
                            ResolvedLocale::En => format!(
                                "Imported {} Skill(s), updated {}",
                                result.created_count, result.updated_count
                            ),
                            ResolvedLocale::ZhCn => format!(
                                "已导入 {} 个 Skill，更新 {} 个",
                                result.created_count, result.updated_count
                            ),
                            ResolvedLocale::ZhTw => format!(
                                "已匯入 {} 個 Skill，更新 {} 個",
                                result.created_count, result.updated_count
                            ),
                            _ => format!(
                                "Imported {} Skill(s), updated {}",
                                result.created_count, result.updated_count
                            ),
                        });
                        this.refresh(cx);
                    }
                    Ok(Err(error)) => {
                        this.error = Some(format!("{}: {}", error.code, error.message));
                        cx.notify();
                    }
                    Err(error) => {
                        this.error = Some(format!(
                            "{}: {error}",
                            management_error_text(
                                "Skill import failed",
                                "Skill 导入失败",
                                "Skill 匯入失敗",
                            )
                        ));
                        cx.notify();
                    }
                }
            });
        }));
    }

    fn validate_skill(&mut self, id: String, cx: &mut Context<Self>) {
        let (Ok(skill_id), Some(backend)) =
            (vibex_core::SkillId::parse(id.clone()), self.backend.clone())
        else {
            return;
        };
        if self.mutation.is_some() {
            return;
        }
        self.mutation = Some(ManagementMutation::SkillAction(format!("validate:{id}")));
        self.error = None;
        let active_locale = locale::current_locale();
        let entity = cx.weak_entity();
        let validated_id = id;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .validate_skill(vibex_core::SkillValidateRequest {
                    skill_id: Some(skill_id),
                    candidate: None,
                })
                .await
                .map_err(crate::app::remote_error_into_vibex)
        });
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                this.mutation = None;
                match outcome {
                    Ok(Ok(result)) => {
                        let failed = result.status == vibex_core::SkillValidationStatus::Fail;
                        let message = format!(
                            "{}: {}",
                            management_skill_validation_status_label(result.status, active_locale),
                            result.message
                        );
                        this.skill_validation = Some((validated_id, message.clone(), failed));
                        this.notice = Some(message);
                    }
                    Ok(Err(error)) => {
                        this.error = Some(format!("{}: {}", error.code, error.message));
                    }
                    Err(error) => {
                        this.error = Some(format!("Skill validation task failed: {error}"));
                    }
                }
                cx.notify();
            });
        }));
    }

    fn set_skill_agent_matrix(
        &mut self,
        id: String,
        agent_id: AgentId,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(matrix) = self
            .snapshot
            .skills
            .iter()
            .find(|skill| skill.id.as_str() == id)
            .map(|skill| {
                updated_skill_agent_matrix(skill.agent_matrix.clone(), agent_id.clone(), enabled)
            })
        else {
            self.error = Some(
                management_error_text("Skill was not found", "未找到 Skill", "找不到 Skill").into(),
            );
            cx.notify();
            return;
        };
        let (Ok(skill_id), Some(backend)) =
            (vibex_core::SkillId::parse(id.clone()), self.backend.clone())
        else {
            return;
        };
        let active_locale = locale::current_locale();
        self.begin_simple_task(
            ManagementMutation::SkillAction(format!("agent-matrix:{id}")),
            cx,
            async move {
                backend
                    .management()
                    .set_skill_agent_matrix(MutationRequest::new(
                        vibex_core::SkillSetAgentMatrixRequest {
                            skill_id,
                            agent_matrix: matrix,
                        },
                    ))
                    .await
                    .map_err(crate::app::remote_error_into_vibex)?;
                Ok(format!(
                    "{}: {}",
                    management_locale_text_for(
                        active_locale,
                        "Agent enablement",
                        "Agent 启用范围",
                        "Agent 啟用範圍",
                    ),
                    management_locale_text_for(
                        active_locale,
                        if enabled { "Enabled" } else { "Disabled" },
                        if enabled { "已启用" } else { "已停用" },
                        if enabled { "已啟用" } else { "已停用" },
                    )
                ))
            },
        );
    }

    /// Applies one answer to every Agent the Skill can be enabled for.
    fn set_skill_agent_matrix_all(&mut self, id: String, enabled: bool, cx: &mut Context<Self>) {
        let Some(matrix) = self
            .snapshot
            .skills
            .iter()
            .find(|skill| skill.id.as_str() == id)
            .map(|skill| skill.agent_matrix.clone())
        else {
            self.error = Some(
                management_error_text("Skill was not found", "未找到 Skill", "找不到 Skill").into(),
            );
            cx.notify();
            return;
        };
        let agent_ids = self
            .snapshot
            .agents
            .iter()
            .filter(|agent| agent.added)
            .map(|agent| agent.id.clone())
            .collect::<Vec<_>>();
        if agent_ids.is_empty() {
            return;
        }
        let matrix = updated_skill_agent_matrix_all(matrix, agent_ids, enabled);
        let (Ok(skill_id), Some(backend)) =
            (vibex_core::SkillId::parse(id.clone()), self.backend.clone())
        else {
            return;
        };
        let active_locale = locale::current_locale();
        self.begin_simple_task(
            ManagementMutation::SkillAction(format!("agent-matrix-all:{id}")),
            cx,
            async move {
                backend
                    .management()
                    .set_skill_agent_matrix(MutationRequest::new(
                        vibex_core::SkillSetAgentMatrixRequest {
                            skill_id,
                            agent_matrix: matrix,
                        },
                    ))
                    .await
                    .map_err(crate::app::remote_error_into_vibex)?;
                Ok(format!(
                    "{}: {}",
                    management_locale_text_for(
                        active_locale,
                        "Agent enablement",
                        "Agent 启用范围",
                        "Agent 啟用範圍",
                    ),
                    management_locale_text_for(
                        active_locale,
                        if enabled {
                            "All enabled"
                        } else {
                            "All disabled"
                        },
                        if enabled {
                            "全部启用"
                        } else {
                            "全部取消"
                        },
                        if enabled {
                            "全部啟用"
                        } else {
                            "全部取消"
                        },
                    )
                ))
            },
        );
    }

    /// Whether the Prompt editor holds text that `saved` does not.
    fn prompt_draft_differs(&self, saved: Option<&vibex_core::Prompt>, cx: &App) -> bool {
        prompt_draft_differs_from(
            saved,
            &self.prompt_name.read(cx).value(),
            &self.prompt_body.read(cx).value(),
            locale::current_locale(),
        )
    }

    /// The Prompt the editor is editing, while the sidebar's selection still
    /// names a record.
    fn selected_prompt(&self) -> Option<&vibex_core::Prompt> {
        let selected_id = self.selected_prompt_id.as_deref()?;
        self.snapshot
            .prompts
            .iter()
            .find(|prompt| prompt.id.as_str() == selected_id)
    }

    /// Re-reads the Prompts tab's unsaved-changes flag from the form itself.
    ///
    /// The flag is derived rather than latched, so every transition that leaves
    /// the editor holding something that is already stored — loading a record,
    /// starting a blank Prompt, or saving one — stops reporting changes without
    /// each of those paths having to remember to clear it.
    fn sync_prompt_draft_dirty(&mut self, cx: &App) {
        let dirty = self.prompt_draft_differs(self.selected_prompt(), cx);
        self.navigation
            .mark_dirty(ManagementSection::PromptsHooks, dirty);
    }

    /// Loads one Prompt into the editor and marks it as the sidebar selection.
    fn begin_prompt_edit(
        &mut self,
        prompt: &vibex_core::Prompt,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_prompt_id = Some(prompt.id.as_str().to_string());
        let display_name = prompt.display_name.clone();
        let body = prompt.body.clone();
        self.prompt_name
            .update(cx, |state, cx| state.set_value(display_name, window, cx));
        self.prompt_body
            .update(cx, |state, cx| state.set_value(body, window, cx));
        self.sync_prompt_draft_dirty(cx);
        cx.notify();
    }

    /// Drops the selection and clears the form so the next Prompt starts blank.
    ///
    /// This backs both the sidebar's `New` command and the editor's `Cancel`:
    /// the section has one editor, so starting a Prompt and abandoning one are
    /// the same transition.
    fn begin_new_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.selected_prompt_id = None;
        self.prompt_name
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.prompt_body
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.sync_prompt_draft_dirty(cx);
        cx.notify();
    }

    /// Enables or disables one Prompt, which is what admits it to the
    /// composer's quick-phrase tab.
    fn set_prompt_status(
        &mut self,
        prompt: &vibex_core::Prompt,
        status: vibex_core::PromptStatus,
        cx: &mut Context<Self>,
    ) {
        let prompt_id = prompt.id.clone();
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let active_locale = locale::current_locale();
        self.begin_task_with_success(
            ManagementMutation::PromptAction(format!("status:{}", prompt_id.as_str())),
            cx,
            async move {
                let prompt = backend
                    .management()
                    .update_prompt(MutationRequest::new(vibex_core::PromptUpdateRequest {
                        prompt_id,
                        display_name: None,
                        kind: None,
                        status: Some(status),
                        scope_kind: None,
                        project_id: None,
                        workspace_id: None,
                        body: None,
                        description: None,
                        tags: None,
                    }))
                    .await
                    .map_err(crate::app::remote_error_into_vibex)?;
                let message = match (active_locale, prompt.status) {
                    (ResolvedLocale::En, vibex_core::PromptStatus::Enabled) => {
                        format!("Enabled {}", prompt.display_name)
                    }
                    (ResolvedLocale::En, _) => format!("Disabled {}", prompt.display_name),
                    (ResolvedLocale::ZhCn, vibex_core::PromptStatus::Enabled) => {
                        format!("已启用 {}", prompt.display_name)
                    }
                    (ResolvedLocale::ZhCn, _) => format!("已停用 {}", prompt.display_name),
                    (ResolvedLocale::ZhTw, vibex_core::PromptStatus::Enabled) => {
                        format!("已啟用 {}", prompt.display_name)
                    }
                    (ResolvedLocale::ZhTw, _) => format!("已停用 {}", prompt.display_name),
                    (_, vibex_core::PromptStatus::Enabled) => {
                        format!("Enabled {}", prompt.display_name)
                    }
                    (_, _) => format!("Disabled {}", prompt.display_name),
                };
                Ok(ManagementTaskSuccess::with_prompt(message, prompt))
            },
        );
    }

    /// Reads the native configurations this machine already has.
    ///
    /// This is the list-level Import. It is not scoped to the Agent whose page
    /// the reader came from, because a Provider record is shared and the files
    /// belong to the machine. The preview is only a reading: nothing is written
    /// until the picker that lists the items is confirmed, which is what keeps
    /// "import" from silently bringing in every configuration at once.
    fn import_shared_providers(
        &mut self,
        agent_ids: Vec<String>,
        target: Option<AgentId>,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.mutation.is_some() {
            return;
        }
        // A card-scoped read names its own Agent; the list-level one hands over
        // every Agent the machine reports as import-capable.
        let targets = match target.clone() {
            Some(agent_id) => vec![agent_id],
            None => agent_ids
                .into_iter()
                .filter_map(|agent_id| AgentId::parse(agent_id).ok())
                .collect::<Vec<_>>(),
        };
        if targets.is_empty() {
            self.notice = Some(
                management_locale_text(
                    "No Agent on this machine keeps a native Provider configuration to import",
                    "这台机器上没有可导入的原生供应商配置",
                    "這台機器上沒有可匯入的原生供應商設定",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }
        let active_locale = locale::current_locale();
        let existing_profiles = self.provider_profiles.clone();
        self.native_import_generation = self.native_import_generation.wrapping_add(1);
        let generation = self.native_import_generation;
        self.native_import_target = target.clone();
        self.mutation = Some(ManagementMutation::ProviderPreview(
            "native-scan".to_string(),
        ));
        self.error = None;
        self.notice = None;
        let preview_request = vibex_core::ProviderNativeImportPreviewRequest {
            sources: native_import_sources(),
        };
        let runner = {
            let backend = backend.clone();
            gpui_tokio::Tokio::spawn(cx, async move {
                let preview = backend
                    .management()
                    .preview_native_import(preview_request)
                    .await
                    .map_err(crate::app::remote_error_into_vibex)?;
                let scope = match target.as_ref() {
                    Some(agent_id) => vec![agent_id.clone()],
                    None => targets,
                };
                let items = pending_native_import_items(&preview, &existing_profiles, &scope);
                Ok::<_, VibexError>((preview, items))
            })
        };
        let this = cx.entity();
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            this.update(cx, |this, cx| {
                // A read whose dialog was closed in the meantime is stale: it
                // must not reopen, or fill, the picker that replaced it.
                if this.native_import_generation != generation {
                    this.mutation = None;
                    cx.notify();
                    return;
                }
                this.mutation = None;
                match outcome {
                    Err(error) => {
                        this.error = Some(format!(
                            "{}: {error}",
                            management_locale_text("Import failed", "导入失败", "匯入失敗")
                        ));
                    }
                    Ok(Err(error)) => {
                        this.error = Some(format!("{}: {}", error.code, error.message));
                    }
                    Ok(Ok((preview, items))) => {
                        if items.is_empty() {
                            this.notice = Some(match this.native_import_target.clone() {
                                Some(agent_id) => {
                                    native_import_empty_reason(&preview, &agent_id, active_locale)
                                        .into_notice_or_error()
                                }
                                None => management_locale_text(
                                    "Every native Provider configuration is already imported",
                                    "原生供应商配置都已导入过了",
                                    "原生供應商設定都已匯入過了",
                                )
                                .to_string(),
                            });
                            this.native_import_empty_note = this.notice.clone();
                        } else {
                            this.native_import_empty_note = None;
                            this.native_import_picker = Some(preview);
                        }
                    }
                }
                cx.notify();
            });
        }));
    }

    /// Opens the NSH native provider import modal over the Config Center.
    ///
    /// The preview read populates it asynchronously, so the modal opens
    /// immediately in its scanning state and updates once candidates arrive.
    pub(super) fn open_native_import_modal(&mut self, cx: &mut Context<Self>) {
        self.native_import_empty_note = None;
        self.nsh.inline_error = None;
        self.nsh.native_import_modal_open = true;
        cx.notify();
    }

    /// Closes the NSH native provider import modal and invalidates any in-flight scan.
    pub(super) fn close_native_import_modal(&mut self, cx: &mut Context<Self>) {
        self.nsh.native_import_modal_open = false;
        self.nsh.inline_error = None;
        self.native_import_picker = None;
        self.native_import_empty_note = None;
        self.native_import_generation = self.native_import_generation.wrapping_add(1);
        cx.notify();
    }

    /// Writes the configurations checked in the NSH native import modal.
    ///
    /// The modal closes immediately and the writes run as one batch, so a
    /// second confirm cannot interleave with the first.
    pub(super) fn confirm_native_import_items(
        &mut self,
        item_ids: Vec<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(preview) = self.native_import_picker.take() else {
            self.nsh.native_import_modal_open = false;
            cx.notify();
            return false;
        };
        let Some(backend) = self.backend.clone() else {
            self.nsh.native_import_modal_open = false;
            cx.notify();
            return false;
        };
        if self.mutation.is_some() {
            self.native_import_picker = Some(preview);
            return false;
        }
        let selected: BTreeSet<&str> = item_ids.iter().map(String::as_str).collect();
        let picked = self
            .native_import_picker_items(&preview)
            .into_iter()
            .filter(|item| selected.contains(item.import_item_id.as_str()))
            .map(|item| item.import_item_id.clone())
            .collect::<Vec<_>>();
        if picked.is_empty() {
            self.native_import_picker = Some(preview);
            self.notice = Some(
                management_locale_text(
                    "Select at least one configuration to import",
                    "请至少选择一个要导入的配置",
                    "請至少選擇一個要匯入的設定",
                )
                .to_string(),
            );
            cx.notify();
            return false;
        }
        let active_locale = locale::current_locale();
        let preview_request = vibex_core::ProviderNativeImportPreviewRequest {
            sources: native_import_sources(),
        };
        self.nsh.native_import_modal_open = false;
        self.error = None;
        self.mutation = Some(ManagementMutation::ProviderPreview(
            "native-import".to_string(),
        ));
        cx.notify();
        let this = cx.entity();
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let mut imported_profiles = Vec::new();
            let mut missing_secret_count = 0usize;
            let mut failures = Vec::new();
            for import_item_id in picked {
                let backend = backend.clone();
                let preview_request = preview_request.clone();
                let result = management_off_thread(cx, async move {
                    backend
                        .management()
                        .create_profile_from_import(MutationRequest::new(
                            vibex_core::ProviderNativeImportCreateRequest {
                                preview_request: preview_request.clone(),
                                import_item_id,
                            },
                        ))
                        .await
                })
                .await;
                match result {
                    Ok(result) => {
                        if result.diagnostics.iter().any(|diagnostic| {
                            diagnostic.code
                                == "provider_native_import_cc_switch_secret_keychain_unavailable"
                        }) {
                            missing_secret_count += 1;
                        }
                        imported_profiles.push(result.profile);
                    }
                    Err(error) => failures.push((error.code, error.message)),
                }
            }
            this.update(cx, |this, cx| {
                this.mutation = None;
                let imported = imported_profiles.len();
                if let Some((code, message)) = failures.first() {
                    this.error = Some(match active_locale {
                        ResolvedLocale::En => {
                            format!("{code}: {message} (imported {imported})")
                        }
                        ResolvedLocale::ZhCn => {
                            format!("{code}：{message}（已导入 {imported} 个）")
                        }
                        ResolvedLocale::ZhTw => {
                            format!("{code}：{message}（已匯入 {imported} 個）")
                        }
                        _ => {
                            format!("{code}: {message} (imported {imported})")
                        }
                    });
                }
                if imported > 0 {
                    this.notice = Some(match (active_locale, missing_secret_count) {
                        (ResolvedLocale::En, 0) => {
                            format!("Imported {imported} configuration(s)")
                        }
                        (ResolvedLocale::En, missing) => {
                            format!("Imported {imported} configuration(s); {missing} need API Keys")
                        }
                        (ResolvedLocale::ZhCn, 0) => format!("已导入 {imported} 个供应商配置"),
                        (ResolvedLocale::ZhCn, missing) => {
                            format!(
                                "已导入 {imported} 个供应商配置，其中 {missing} 个需要补充 API Key"
                            )
                        }
                        (ResolvedLocale::ZhTw, 0) => format!("已匯入 {imported} 個供應商設定"),
                        (ResolvedLocale::ZhTw, missing) => format!(
                            "已匯入 {imported} 個供應商設定，其中 {missing} 個需要補充 API Key"
                        ),
                        (_, 0) => format!("Imported {imported} configuration(s)"),
                        (_, missing) => {
                            format!("Imported {imported} configuration(s); {missing} need API Keys")
                        }
                    });
                    this.apply_provider_profile_success(&imported_profiles);
                }
                cx.notify();
                this.refresh(cx);
            });
        }));
        true
    }

    /// The preview's items the picker lists, grouped by their import source.
    fn native_import_picker_items(
        &self,
        preview: &vibex_core::ProviderNativeImportPreview,
    ) -> Vec<vibex_core::ProviderNativeImportItem> {
        let existing_profiles = self.provider_profiles.clone();
        let targets = match self.native_import_target.clone() {
            Some(agent_id) => vec![agent_id],
            None => self
                .snapshot
                .agents
                .iter()
                .filter(|agent| agent.added && vibex_core::is_user_visible_agent(&agent.id))
                .filter(|agent| vibex_core::supports_native_provider_import(&agent.id))
                .filter_map(|agent| agent.id.as_str().to_string().parse().ok())
                .collect::<Vec<_>>(),
        };
        pending_native_import_items(preview, &existing_profiles, &targets)
            .into_iter()
            .filter_map(|id| {
                preview
                    .items
                    .iter()
                    .find(|item| item.import_item_id.as_str() == id)
                    .cloned()
            })
            .collect()
    }

    /// The shared Providers the global page lists, each with the Agents that
    /// bind it.
    ///
    /// A Profile appears once here however many Agents reference it. That is
    /// the whole point of this page: the Agent-scoped list showed the same
    /// Provider once per Agent, which made a shared Provider look like three
    /// separate ones.
    fn shared_providers(&self) -> Vec<SharedProviderRow> {
        let mut rows = shared_provider_rows(&self.providers, &self.provider_bindings);
        apply_pending_provider_bindings(
            &mut rows,
            &self.pending_provider_bindings,
            &self.pending_provider_unbinds,
        );
        rows
    }

    /// Lets one Agent reference a route group from the global page.
    fn bind_route_group(
        &mut self,
        agent_id: vibex_core::AgentId,
        route_id: vibex_core::ModelRouteId,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.mutation.is_some() {
            return;
        }
        self.error = None;
        let has_default_before_bind = self
            .resolved_agent_default_source(agent_id.as_str())
            .is_some();
        self.mutation = Some(ManagementMutation::Gateway);
        let this = cx.entity();
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = management_off_thread(cx, async move {
                backend
                    .management()
                    .bind_agent_model_route(vibex_backend::MutationRequest::new(
                        vibex_core::AgentModelRouteBindRequest {
                            agent_id,
                            model_route_id: route_id,
                            make_default: !has_default_before_bind,
                        },
                    ))
                    .await
            })
            .await;
            this.update(cx, |this, cx| {
                this.mutation = None;
                match outcome {
                    Ok(_) => this.refresh(cx),
                    Err(error) => {
                        this.error = Some(format!("{}: {}", error.code, error.message));
                        cx.notify();
                    }
                }
            });
        }));
    }

    /// Deletes a shared Provider and clears the selection that pointed at it.
    fn delete_shared_provider(
        &mut self,
        provider_id: vibex_core::ModelProviderProfileId,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.mutation.is_some() {
            return;
        }
        // The row and its bindings leave the page on the click, not after the
        // write and the snapshot that follows it. Capture them so a rejected
        // delete can put the same records back.
        let previous_selection = self.selected_global_provider_id.clone();
        let removed_provider = self
            .providers
            .iter()
            .find(|provider| provider.id == provider_id)
            .cloned();
        let removed_bindings = self
            .provider_bindings
            .iter()
            .filter(|binding| binding.model_provider_profile_id.as_ref() == Some(&provider_id))
            .cloned()
            .collect::<Vec<_>>();
        self.providers.retain(|provider| provider.id != provider_id);
        self.provider_bindings
            .retain(|binding| binding.model_provider_profile_id.as_ref() != Some(&provider_id));
        self.pending_provider_bindings
            .retain(|(pending_provider, _), _| pending_provider != provider_id.as_str());
        self.pending_provider_unbinds
            .retain(|(pending_provider, _)| pending_provider != provider_id.as_str());
        self.pending_provider_deletes
            .insert(provider_id.as_str().to_string());
        self.selected_global_provider_id = None;

        self.mutation = Some(ManagementMutation::ProviderDelete(
            provider_id.as_str().to_string(),
        ));
        self.error = None;
        cx.notify();

        let this = cx.entity();
        let deleted_id = provider_id.clone();
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = management_off_thread(cx, async move {
                backend
                    .management()
                    .delete_model_provider_profile(vibex_backend::MutationRequest::new(provider_id))
                    .await
            })
            .await;
            this.update(cx, |this, cx| {
                this.mutation = None;
                match outcome {
                    Ok(()) => {
                        this.selected_global_provider_id = None;
                        cx.notify();
                        this.refresh(cx);
                    }
                    Err(error) => {
                        this.pending_provider_deletes.remove(deleted_id.as_str());
                        if let Some(provider) = removed_provider {
                            this.providers.push(provider);
                        }
                        this.provider_bindings.extend(removed_bindings);
                        this.selected_global_provider_id = previous_selection;
                        this.error = Some(format!("{}: {}", error.code, error.message));
                        cx.notify();
                    }
                }
            });
        }));
    }

    fn unbind_model_source(
        &mut self,
        agent_id: vibex_core::AgentId,
        source: UnbindModelSource,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.mutation.is_some() {
            return;
        }
        // Removing the pill is the visible result of the click; the write and
        // the snapshot only confirm it. A rejected write restores the pill.
        let optimistic_pair = match &source {
            UnbindModelSource::Provider(legacy_id) => self
                .providers
                .iter()
                .find(|provider| provider.legacy_provider_profile_id.as_ref() == Some(legacy_id))
                .map(|provider| {
                    (
                        provider.id.as_str().to_string(),
                        agent_id.as_str().to_string(),
                    )
                }),
            UnbindModelSource::Route(_) => None,
        };
        if let Some(pair) = optimistic_pair.as_ref() {
            self.pending_provider_bindings.remove(pair);
            self.pending_provider_unbinds.insert(pair.clone());
            cx.notify();
        }
        self.mutation = Some(ManagementMutation::Gateway);
        self.error = None;
        let this = cx.entity();
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            // Unbinding writes the binding table, so it runs off the frame
            // thread like every other Config Center mutation.
            let outcome = management_off_thread(cx, async move {
                match source {
                    UnbindModelSource::Provider(provider_profile_id) => backend
                        .management()
                        .delete_agent_model_provider_profile(vibex_backend::MutationRequest::new(
                            vibex_core::AgentModelProviderProfileDeleteRequest {
                                agent_id: agent_id.clone(),
                                provider_profile_id,
                            },
                        ))
                        .await
                        .map(|_| true),
                    UnbindModelSource::Route(model_route_id) => {
                        backend
                            .management()
                            .unbind_agent_model_route(vibex_backend::MutationRequest::new(
                                vibex_core::AgentModelRouteUnbindRequest {
                                    agent_id: agent_id.clone(),
                                    model_route_id,
                                },
                            ))
                            .await
                    }
                }
            })
            .await;
            this.update(cx, |this, cx| {
                this.mutation = None;
                match outcome {
                    Ok(_) => {
                        cx.notify();
                        this.refresh(cx);
                    }
                    Err(error) => {
                        if let Some(pair) = optimistic_pair.as_ref() {
                            this.pending_provider_unbinds.remove(pair);
                        }
                        this.error = Some(format!("{}: {}", error.code, error.message));
                        cx.notify();
                    }
                }
            });
        }));
    }

    fn set_agent_default_model_source(
        &mut self,
        agent_id: String,
        source: vibex_core::AgentModelSourceRef,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.mutation.is_some() {
            return;
        }
        let Ok(agent_id) = vibex_core::AgentId::parse(agent_id) else {
            return;
        };
        // The page resolves the default in the scope it is showing, so the
        // write has to use that same scope. A workspace-scoped page that wrote
        // a global row would show the old answer forever.
        let scope = management_provider_default_scope(self.pairing_workspace_id.clone());
        self.mutation = Some(ManagementMutation::Gateway);
        self.error = None;
        let this = cx.entity();
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = management_off_thread(cx, async move {
                backend
                    .management()
                    .set_agent_model_source_default(vibex_backend::MutationRequest::new(
                        vibex_core::SetAgentModelSourceDefaultRequest {
                            scope,
                            agent_id,
                            source,
                        },
                    ))
                    .await
            })
            .await;
            this.update(cx, |this, cx| {
                this.mutation = None;
                match outcome {
                    Ok(_) => {
                        this.notice = Some(
                            management_locale_text(
                                "Default model source updated",
                                "默认模型来源已更新",
                                "預設模型來源已更新",
                            )
                            .to_string(),
                        );
                        this.refresh(cx);
                    }
                    Err(error) => {
                        this.error = Some(format!("{}: {}", error.code, error.message));
                        cx.notify();
                    }
                }
            });
        }));
    }

    /// Clears an explicit default source that no longer resolves.
    ///
    /// The migration already repaired the anomalies it could see. This is the
    /// later case: a source was deleted or disabled after the migration, so the
    /// resolver ignores it and the Agent falls back. Clearing the stored row
    /// makes the page say the same thing the resolver does, instead of showing
    /// a warning forever.
    fn clear_agent_default_model_source(&mut self, agent_id: String, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.mutation.is_some() {
            return;
        }
        let Ok(agent_id) = vibex_core::AgentId::parse(agent_id) else {
            return;
        };
        let scope = management_provider_default_scope(self.pairing_workspace_id.clone());
        self.mutation = Some(ManagementMutation::Gateway);
        self.error = None;
        let this = cx.entity();
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = management_off_thread(cx, async move {
                backend
                .management()
                .clear_agent_model_source_default(vibex_backend::MutationRequest::new(
                    vibex_core::ClearAgentModelSourceDefaultRequest { scope, agent_id },
                ))
                .await
            })
            .await;
            this.update(cx, |this, cx| {
                this.mutation = None;
                match outcome {
                    Ok(cleared) => {
                        this.notice = Some(if cleared {
                            management_locale_text(
                                "Saved default source cleared; the Agent now uses its next default.",
                                "已清除保存的默认模型源；该 Agent 现在使用下一个默认来源。",
                                "已清除儲存的預設模型來源；該 Agent 現在使用下一個預設來源。",
                            )
                        } else {
                            management_locale_text(
                                "There was no saved default source to clear.",
                                "没有可清除的已保存默认模型源。",
                                "沒有可清除的已儲存預設模型來源。",
                            )
                        }
                        .to_string());
                        this.refresh(cx);
                    }
                    Err(error) => {
                        this.error = Some(format!("{}: {}", error.code, error.message));
                        cx.notify();
                    }
                }
            });
        }));
    }

    fn bind_provider_to_agent(
        &mut self,
        agent_id: vibex_core::AgentId,
        profile_id: vibex_core::ProviderProfileId,
        shared_id: Option<vibex_core::ModelProviderProfileId>,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.mutation.is_some() {
            return;
        }
        let active_locale = locale::current_locale();
        let has_default_before_bind = self
            .resolved_agent_default_source(agent_id.as_str())
            .is_some();
        // The Agent pill fills on the click. The snapshot that follows the
        // write confirms the binding, and a rejected write removes the overlay
        // again; waiting for either left the card looking inert.
        let optimistic_pair = shared_id
            .as_ref()
            .map(|shared_id| shared_id.as_str().to_string())
            .or_else(|| {
                self.providers
                    .iter()
                    .find(|provider| {
                        provider.legacy_provider_profile_id.as_ref() == Some(&profile_id)
                    })
                    .map(|provider| provider.id.as_str().to_string())
            })
            .map(|provider_id| (provider_id, agent_id.as_str().to_string()));
        if let Some(pair) = optimistic_pair.as_ref() {
            self.pending_provider_unbinds.remove(pair);
            self.pending_provider_bindings
                .insert(pair.clone(), profile_id.clone());
            cx.notify();
        }

        self.mutation = Some(ManagementMutation::ProviderBind(
            agent_id.as_str().to_string(),
        ));
        self.error = None;
        let this = cx.entity();
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = management_off_thread(cx, async move {
                backend
                    .management()
                    .bind_agent_model_provider(vibex_backend::MutationRequest::new(
                        vibex_core::AgentModelProviderBindRequest {
                            provider_profile_id: profile_id,
                            model_provider_profile_id: shared_id,
                            agent_id: agent_id.clone(),
                            make_default: !has_default_before_bind,
                        },
                    ))
                    .await
            })
            .await;
            this.update(cx, |this, cx| {
                this.mutation = None;
                match outcome {
                    Ok(profile) => {
                        this.notice = Some(format!(
                            "{} · {}",
                            management_locale_text_for(
                                active_locale,
                                "Provider now used by",
                                "该供应商现在也用于",
                                "該供應商現在也用於",
                            ),
                            profile.agent_id.as_str()
                        ));
                        cx.notify();
                        this.refresh(cx);
                    }
                    Err(error) => {
                        if let Some(pair) = optimistic_pair.as_ref() {
                            this.pending_provider_bindings.remove(pair);
                        }
                        this.error = Some(format!("{}: {}", error.code, error.message));
                        cx.notify();
                    }
                }
            });
        }));
    }

    fn management_prefs_dir(&self) -> Option<PathBuf> {
        if let Some(runtime) = self.runtime.as_ref() {
            return Some(runtime.config().home_dir.clone());
        }
        let local_home = self.local_home_dir.as_ref()?;
        let scope = self
            .authority_storage_key
            .as_deref()
            .unwrap_or("remote")
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect::<String>();
        let scope = if scope.is_empty() {
            "remote".to_string()
        } else {
            scope
        };
        Some(local_home.join("remote-management-prefs").join(scope))
    }

    fn ensure_provider_favorites_loaded(&mut self) {
        if self.provider_favorites_path.is_none() {
            let Some(base_dir) = self.management_prefs_dir() else {
                return;
            };
            let path = base_dir.join("management-provider-favorites.json");
            if let Ok(bytes) = read_management_json_bounded(&path, MAX_MANAGEMENT_PREFS_JSON_BYTES)
                && let Ok(ids) = serde_json::from_slice::<Vec<String>>(&bytes)
            {
                self.provider_favorites = ids.into_iter().collect();
            }
            self.provider_favorites_path = Some(path);
        }
    }

    fn save_provider_favorites(&self) {
        let Some(path) = self.provider_favorites_path.as_ref() else {
            return;
        };
        if let Ok(bytes) =
            serde_json::to_vec_pretty(&self.provider_favorites.iter().cloned().collect::<Vec<_>>())
        {
            let _ = write_management_json_atomic(path, &bytes);
        }
    }

    fn toggle_provider_favorite(&mut self, profile_id: String, cx: &mut Context<Self>) {
        self.ensure_provider_favorites_loaded();
        if !self.provider_favorites.remove(&profile_id) {
            self.provider_favorites.insert(profile_id);
        }
        self.save_provider_favorites();
        cx.notify();
    }

    /// Reads the templates the user removed from the preset library.
    fn ensure_dismissed_user_presets_loaded(&mut self) {
        if self.dismissed_user_presets_path.is_none() {
            let Some(base_dir) = self.management_prefs_dir() else {
                return;
            };
            let path = base_dir.join("management-provider-preset-dismissals.json");
            if let Ok(bytes) = read_management_json_bounded(&path, MAX_MANAGEMENT_PREFS_JSON_BYTES)
                && let Ok(ids) = serde_json::from_slice::<Vec<String>>(&bytes)
            {
                self.dismissed_user_presets = ids.into_iter().collect();
            }
            self.dismissed_user_presets_path = Some(path);
        }
    }

    fn save_dismissed_user_presets(&self) {
        let Some(path) = self.dismissed_user_presets_path.as_ref() else {
            return;
        };
        if let Ok(bytes) = serde_json::to_vec_pretty(
            &self
                .dismissed_user_presets
                .iter()
                .cloned()
                .collect::<Vec<_>>(),
        ) {
            let _ = write_management_json_atomic(path, &bytes);
        }
    }

    /// Removes a user-defined template from the library.
    ///
    /// The saved Provider is deliberately left alone: the template is a copy of
    /// it, and a reader who deletes the copy almost never means "delete the
    /// Provider every Agent here uses". The dismissal is remembered by the
    /// record's id, so the template can be brought back by restoring the same
    /// Provider — or by clearing the dismissal — without touching any record.
    fn dismiss_user_preset(&mut self, preset: &vibex_core::ProviderPreset, cx: &mut Context<Self>) {
        let Some(source_id) = preset.source_provider_id.clone() else {
            return;
        };
        self.dismissed_user_presets.insert(source_id.clone());
        self.save_dismissed_user_presets();
        // A form already filled from the removed template keeps its values; only
        // the library row goes away, which is what the reader asked for.
        self.notice = Some(match locale::current_locale() {
            ResolvedLocale::En => format!("Removed the {} template", preset.display_name),
            ResolvedLocale::ZhCn => format!("已移除“{}”模板", preset.display_name),
            ResolvedLocale::ZhTw => format!("已移除「{}」範本", preset.display_name),
            _ => format!("Removed the {} template", preset.display_name),
        });
        cx.notify();
    }

    /// Brings back every template the user removed.
    ///
    /// This is the way out of a dismissal, and it is a page-level command
    /// rather than a per-record one: the dismissed record's row is gone from
    /// the library, so the only place left to offer the undo is where the
    /// library itself is drawn.
    fn restore_dismissed_user_presets(&mut self, cx: &mut Context<Self>) {
        if self.dismissed_user_presets.is_empty() {
            return;
        }
        self.dismissed_user_presets.clear();
        self.save_dismissed_user_presets();
        self.notice = Some(
            management_locale_text(
                "Removed templates are back",
                "已恢复被移除的模板",
                "已恢復被移除的範本",
            )
            .to_string(),
        );
        cx.notify();
    }

    fn provider_health_rank(&self, profile: &vibex_core::ModelProviderProfile) -> u8 {
        let mut rank = 0;
        for binding in self
            .provider_bindings
            .iter()
            .filter(|binding| binding.model_provider_profile_id.as_ref() == Some(&profile.id))
        {
            let Some(legacy_id) = binding.legacy_provider_profile_id.as_ref() else {
                continue;
            };
            for summary in &self.health_summaries {
                if &summary.profile.id != legacy_id {
                    continue;
                }
                rank = rank.max(match summary.overall_status {
                    vibex_core::ProviderHealthStatus::Fail => 4,
                    vibex_core::ProviderHealthStatus::Warn => 3,
                    vibex_core::ProviderHealthStatus::Pass => 2,
                    vibex_core::ProviderHealthStatus::Skipped
                    | vibex_core::ProviderHealthStatus::Unsupported => 1,
                    vibex_core::ProviderHealthStatus::Unknown => 0,
                });
            }
        }
        rank
    }

    fn shared_provider_health_label(
        &self,
        profile: &vibex_core::ModelProviderProfile,
    ) -> (&'static str, vibex_core::ProviderHealthStatus) {
        let rank = self.provider_health_rank(profile);
        match rank {
            4 => (
                management_locale_text("Failing", "异常", "異常"),
                vibex_core::ProviderHealthStatus::Fail,
            ),
            3 => (
                management_locale_text("Warning", "警告", "警告"),
                vibex_core::ProviderHealthStatus::Warn,
            ),
            2 => (
                management_locale_text("Healthy", "健康", "健康"),
                vibex_core::ProviderHealthStatus::Pass,
            ),
            _ => (
                management_locale_text("Unchecked", "未检查", "未檢查"),
                vibex_core::ProviderHealthStatus::Unknown,
            ),
        }
    }

    fn refresh_catalog(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.mutation.is_some() {
            return;
        }
        self.mutation = Some(ManagementMutation::ProviderProbe(
            MANAGEMENT_CATALOG_REFRESH_ACTION.to_string(),
        ));
        self.error = None;
        self.notice = None;
        // The catalogue is the one management read that really awaits: reqwest
        // needs a Tokio reactor, and a GPUI task is polled by GPUI's own
        // executor, where `Handle::current()` panics with "there is no reactor
        // running". Handing the future to the Tokio bridge keeps the fetch on
        // the runtime that owns it; the UI task only waits for its result.
        let this = cx.entity();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.management().refresh_model_catalog().await
        });
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = runner.await;
            this.update(cx, |this, cx| {
                this.mutation = None;
                match outcome {
                    Err(error) => {
                        this.error = Some(format!(
                            "{}: {error}",
                            management_locale_text(
                                "models.dev catalogue refresh failed",
                                "models.dev 目录刷新失败",
                                "models.dev 目錄重新整理失敗",
                            )
                        ));
                    }
                    Ok(Ok(status)) => {
                        this.catalog_status = Some(status);
                        this.notice = Some(
                            management_locale_text(
                                "models.dev catalogue refreshed",
                                "models.dev 目录已刷新",
                                "models.dev 目錄已重新整理",
                            )
                            .to_string(),
                        );
                    }
                    Ok(Err(error)) => {
                        this.error = Some(format!("{}: {}", error.code, error.message));
                    }
                }
                cx.notify();
            });
        }));
    }

    fn test_shared_provider(
        &mut self,
        profile_id: vibex_core::ModelProviderProfileId,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.mutation.is_some() {
            return;
        }
        self.mutation = Some(ManagementMutation::ProviderProbe(format!(
            "shared-test:{}",
            profile_id.as_str()
        )));
        self.error = None;
        self.notice = None;
        let this = cx.entity();
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = management_off_thread(cx, async move {
                backend
                    .management()
                    .test_model_provider_profile(vibex_core::ModelProviderTestRequest {
                        model_provider_profile_id: profile_id,
                    })
                    .await
            })
            .await;
            this.update(cx, |this, cx| {
                this.mutation = None;
                match outcome {
                    Ok(result) => {
                        let latency = result
                            .diagnostics
                            .iter()
                            .find(|diagnostic| diagnostic.key == "latencyMs")
                            .map(|diagnostic| format!(" · {} ms", diagnostic.value))
                            .unwrap_or_default();
                        if result.status == vibex_core::AgentModelProviderTestStatus::Pass {
                            this.notice = Some(format!("{}{latency}", result.message));
                        } else {
                            this.error = Some(format!("{}: {}", result.code, result.message));
                        }
                    }
                    Err(error) => this.error = Some(format!("{}: {}", error.code, error.message)),
                }
                cx.notify();
            });
        }));
    }

    fn test_shared_provider_key(
        &mut self,
        profile_id: vibex_core::ModelProviderProfileId,
        credential_id: vibex_core::RequestId,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.mutation.is_some() {
            return;
        }
        self.mutation = Some(ManagementMutation::ProviderProbe(format!(
            "key-test:{}",
            credential_id.as_str()
        )));
        self.error = None;
        self.notice = None;
        let this = cx.entity();
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = management_off_thread(cx, async move {
                backend
                    .management()
                    .test_model_provider_credential(vibex_core::ModelProviderKeyTestRequest {
                        model_provider_profile_id: profile_id,
                        credential_id,
                    })
                    .await
            })
            .await;
            this.update(cx, |this, cx| {
                this.mutation = None;
                match outcome {
                    Ok(result) => {
                        let latency = result
                            .diagnostics
                            .iter()
                            .find(|diagnostic| diagnostic.key == "latencyMs")
                            .map(|diagnostic| format!(" · {} ms", diagnostic.value))
                            .unwrap_or_default();
                        let models = result
                            .diagnostics
                            .iter()
                            .find(|diagnostic| diagnostic.key == "modelCount")
                            .map(|diagnostic| format!(" · {} models", diagnostic.value))
                            .unwrap_or_default();
                        if result.status == vibex_core::AgentModelProviderTestStatus::Pass {
                            this.notice = Some(format!("{}{models}{latency}", result.message));
                        } else {
                            this.error = Some(format!("{}: {}", result.code, result.message));
                        }
                    }
                    Err(error) => this.error = Some(format!("{}: {}", error.code, error.message)),
                }
                cx.notify();
            });
        }));
    }

    fn test_shared_provider_proxy(
        &mut self,
        profile_id: vibex_core::ModelProviderProfileId,
        credential_id: vibex_core::RequestId,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.mutation.is_some() {
            return;
        }
        self.mutation = Some(ManagementMutation::ProviderProbe(format!(
            "key-proxy-test:{}",
            credential_id.as_str()
        )));
        self.error = None;
        self.notice = None;
        let this = cx.entity();
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = management_off_thread(cx, async move {
                backend
                    .management()
                    .test_model_provider_proxy(vibex_core::ModelProviderProxyTestRequest {
                        model_provider_profile_id: profile_id,
                        credential_id,
                    })
                    .await
            })
            .await;
            this.update(cx, |this, cx| {
                this.mutation = None;
                match outcome {
                    Ok(result) => {
                        let latency = result
                            .diagnostics
                            .iter()
                            .find(|diagnostic| diagnostic.key == "latencyMs")
                            .map(|diagnostic| format!(" · {} ms", diagnostic.value))
                            .unwrap_or_default();
                        if result.status == vibex_core::AgentModelProviderTestStatus::Pass {
                            this.notice = Some(format!("{}{latency}", result.message));
                        } else {
                            this.error = Some(format!("{}: {}", result.code, result.message));
                        }
                    }
                    Err(error) => this.error = Some(format!("{}: {}", error.code, error.message)),
                }
                cx.notify();
            });
        }));
    }

    fn close_shared_provider_model_editor(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.provider_model_edit_id = None;
        self.provider_model_capability_task = None;
        cx.notify();
    }

    /// Turns one model of a shared Provider on or off.
    fn set_shared_provider_model_enabled(
        &mut self,
        profile_id: vibex_core::ModelProviderProfileId,
        model_id: String,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(mut profile) = self
            .providers
            .iter()
            .find(|profile| profile.id == profile_id)
            .cloned()
        else {
            return;
        };
        let Some(model) = profile
            .configured_models
            .iter_mut()
            .find(|model| model.id == model_id)
        else {
            return;
        };
        model.enabled = enabled;
        repair_shared_default_model(&mut profile);
        self.update_shared_provider(
            profile,
            management_locale_text(
                "Model visibility updated",
                "模型可见性已更新",
                "模型可見性已更新",
            ),
            cx,
        );
    }

    /// Removes one model from a shared Provider altogether.
    fn delete_shared_provider_model(
        &mut self,
        profile_id: vibex_core::ModelProviderProfileId,
        model_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mut profile) = self
            .providers
            .iter()
            .find(|profile| profile.id == profile_id)
            .cloned()
        else {
            return;
        };
        profile
            .configured_models
            .retain(|model| model.id != model_id);
        repair_shared_default_model(&mut profile);
        if self.provider_model_edit_id.as_deref() == Some(model_id.as_str()) {
            self.close_shared_provider_model_editor(window, cx);
        }
        self.update_shared_provider(
            profile,
            management_locale_text("Model deleted", "模型已删除", "模型已刪除"),
            cx,
        );
    }

    fn set_shared_provider_default_model(
        &mut self,
        profile_id: vibex_core::ModelProviderProfileId,
        model_id: String,
        cx: &mut Context<Self>,
    ) {
        let Some(mut profile) = self
            .providers
            .iter()
            .find(|profile| profile.id == profile_id)
            .cloned()
        else {
            return;
        };
        if !profile
            .configured_models
            .iter()
            .any(|model| model.enabled && model.id == model_id)
        {
            return;
        }
        profile.default_model_id = Some(model_id);
        self.update_shared_provider(
            profile,
            management_locale_text("Default model updated", "默认模型已更新", "預設模型已更新"),
            cx,
        );
    }

    fn set_shared_provider_models_enabled(
        &mut self,
        profile_id: vibex_core::ModelProviderProfileId,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(mut profile) = self
            .providers
            .iter()
            .find(|profile| profile.id == profile_id)
            .cloned()
        else {
            return;
        };
        if profile.configured_models.is_empty() {
            return;
        }
        for model in &mut profile.configured_models {
            model.enabled = enabled;
        }
        if profile.default_model_id.as_ref().is_none_or(|default| {
            !profile
                .configured_models
                .iter()
                .any(|model| model.enabled && &model.id == default)
        }) {
            profile.default_model_id = profile
                .configured_models
                .iter()
                .find(|model| model.enabled)
                .map(|model| model.id.clone());
        }
        self.update_shared_provider(
            profile,
            management_locale_text(
                "Model visibility updated",
                "模型可见性已更新",
                "模型可見性已更新",
            ),
            cx,
        );
    }

    /// Reveals one Key on request, or folds it back to its mask.
    fn toggle_provider_key_reveal(
        &mut self,
        profile_id: vibex_core::ModelProviderProfileId,
        credential_id: vibex_core::RequestId,
        cx: &mut Context<Self>,
    ) {
        let row_key = provider_key_row_key(&profile_id, &credential_id);
        if self.revealed_provider_keys.remove(&row_key).is_some() {
            cx.notify();
            return;
        }
        if self.revealing_provider_key.as_deref() == Some(row_key.as_str()) {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            self.error = Some(
                management_locale_text(
                    "This runtime cannot read a stored Provider key.",
                    "当前运行时无法读取已保存的供应商 Key。",
                    "目前執行階段無法讀取已儲存的供應商 Key。",
                )
                .to_string(),
            );
            cx.notify();
            return;
        };
        self.revealing_provider_key = Some(row_key.clone());
        self.error = None;
        let entity = cx.weak_entity();
        self.provider_key_reveal_task = Some(cx.spawn(async move |_, cx| {
            let outcome = management_off_thread(cx, async move {
                backend
                    .management()
                    .get_model_provider_credential_secret(
                        vibex_core::ModelProviderCredentialSecretRequest {
                            model_provider_profile_id: profile_id,
                            credential_id,
                        },
                    )
                    .await
            })
            .await;
            let _ = entity.update(cx, |this, cx| {
                // A snapshot or a second eye click may have moved on while the
                // read was in flight; a late value must not appear under a Key
                // whose state has since changed.
                if this.revealing_provider_key.as_deref() != Some(row_key.as_str()) {
                    return;
                }
                this.revealing_provider_key = None;
                match outcome {
                    Ok(response) => {
                        if let Some(value) = response.value.filter(|value| !value.trim().is_empty())
                        {
                            this.revealed_provider_keys.insert(row_key, value);
                        } else {
                            this.error = Some(
                                management_locale_text(
                                    "The stored key could not be read. Add it again to replace it.",
                                    "无法读取已保存的 Key，请重新添加以替换。",
                                    "無法讀取已儲存的 Key，請重新新增以取代。",
                                )
                                .to_string(),
                            );
                        }
                    }
                    Err(error) => {
                        this.error = Some(format!("{}: {}", error.code, error.message));
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// The gateway's sidebar: what it is connected to and how it is doing.
    ///
    /// The list is deliberately short. A gateway is one row, not a catalogue,
    /// and the panel beside it carries every control it has.
    /// Applies one gateway settings change and refreshes the surface.
    fn update_gateway_settings(
        &mut self,
        update: impl FnOnce(&mut vibex_core::GatewaySettingsUpdateRequest),
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.mutation.is_some() {
            return;
        }
        let snapshot = self.gateway.clone();
        let mut request = vibex_core::GatewaySettingsUpdateRequest {
            display_name: snapshot.settings.display_name.clone(),
            token_limit: snapshot.settings.policy.token_limit,
            // Every unrelated edit carries the stored limits forward: the write
            // replaces the whole map, so omitting them would silently clear a
            // limit the user set earlier.
            account_limits: snapshot.settings.policy.account_limits.clone(),
            // Translation is carried forward for the same reason as the limits:
            // the write replaces the policy, and a routing change must not
            // silently re-enable a direction the user turned off.
            translate: snapshot.settings.policy.translate,
            user_agent_mode: Some(snapshot.settings.policy.user_agent_mode),
            // Account commands are one-shot: an unrelated edit sends none, so
            // it cannot re-apply a toggle the user already made.
            account_updates: Vec::new(),
            error_rate_warn_percent: snapshot.settings.policy.error_rate_warn_percent,
            latency_warn_ms: snapshot.settings.policy.latency_warn_ms,
            default_connect_timeout_ms: snapshot.settings.policy.default_connect_timeout_ms,
            default_request_timeout_ms: snapshot.settings.policy.default_request_timeout_ms,
            default_stream_idle_timeout_ms: snapshot.settings.policy.default_stream_idle_timeout_ms,
            cooldown_overrides_ms: snapshot.settings.policy.cooldown_overrides_ms.clone(),
            expected_revision: snapshot.settings.revision,
        };
        update(&mut request);
        self.mutation = Some(ManagementMutation::Gateway);
        self.error = None;
        let this = cx.entity();
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = management_off_thread(cx, async move {
                backend
                    .management()
                    .update_model_gateway_settings(vibex_backend::MutationRequest::new(request))
                    .await
            })
            .await;
            this.update(cx, |this, cx| {
                this.mutation = None;
                match outcome {
                    Ok(gateway) => {
                        this.gateway = gateway;
                        cx.notify();
                    }
                    Err(error) => {
                        this.error = Some(format!("{}: {}", error.code, error.message));
                        cx.notify();
                    }
                }
            });
        }));
    }

    /// Turns the gateway on or off.
    ///
    /// This is the user's control over a live service: turning it off stops the
    /// listener, so no route group can be served and every Agent bound to one
    /// loses it.
    fn set_gateway_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.mutation.is_some() {
            return;
        }
        self.mutation = Some(ManagementMutation::Gateway);
        self.error = None;
        let this = cx.entity();
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = management_off_thread(cx, async move {
                backend
                    .management()
                    .set_model_gateway_enabled(enabled)
                    .await
            })
            .await;
            this.update(cx, |this, cx| {
                this.mutation = None;
                match outcome {
                    Ok(gateway) => {
                        this.gateway = gateway;
                        this.refresh(cx);
                    }
                    Err(error) => {
                        this.error = Some(format!("{}: {}", error.code, error.message));
                        cx.notify();
                    }
                }
            });
        }));
    }

    /// Re-reads the gateway snapshot after a cooldown expires.
    ///
    /// Deliberately narrower than [`Self::refresh`]: a cooldown ending changes
    /// Key health, not the Provider list or the Agent catalogue, and reloading
    /// the whole Config Center for it would make an automatic recovery feel
    /// like a page reset.
    fn reload_gateway_snapshot(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let this = cx.entity();
        cx.spawn(async move |_, cx| {
            let outcome = management_off_thread(cx, async move {
                backend.management().model_gateway_snapshot().await
            })
            .await;
            this.update(cx, |this, cx| {
                if let Ok(snapshot) = outcome {
                    this.gateway = snapshot;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Wakes for the soonest cooldown, at most a minute apart.
    ///
    /// Without this the page keeps drawing "cooling · 12m" after the Key is
    /// ready again: the router recovers on its own, but the surface has no
    /// reason to repaint. A minute-granular countdown also has to be refreshed
    /// to tick, which is why a longer deadline is re-read once a minute rather
    /// than slept through.
    fn schedule_gateway_cooldown_refresh(&mut self, cx: &mut Context<Self>) {
        if self.gateway_refresh_task.is_some() {
            return;
        }
        let now = vibex_core::unix_timestamp_ms();
        let Some(until) = next_gateway_cooldown_expiry(&self.gateway, now) else {
            return;
        };
        let wait = u64::try_from(until.saturating_sub(now))
            .unwrap_or(0)
            .clamp(250, 60_000);
        let this = cx.entity();
        self.gateway_refresh_task = Some(cx.spawn(async move |_, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(wait + 50))
                .await;
            this.update(cx, |this, cx| {
                this.gateway_refresh_task = None;
                this.reload_gateway_snapshot(cx);
            });
        }));
    }

    /// Applies one gateway request event to the ledger's live state.
    ///
    /// The ledger is the only surface that draws a request while it runs, so
    /// this keeps a small table rather than re-reading the gateway on every
    /// event: a request can emit three events in a second, and a round trip for
    /// each would be slower than the thing it describes.
    pub(crate) fn apply_gateway_event(
        &mut self,
        event: vibex_core::GatewayEvent,
        cx: &mut Context<Self>,
    ) {
        self.note_gateway_trail(&event);
        self.nsh.gateway_event_seq = self.nsh.gateway_event_seq.wrapping_add(1);
        match event {
            vibex_core::GatewayEvent::Began(inflight) => {
                self.gateway_inflight
                    .retain(|existing| existing.request_id != inflight.request_id);
                self.gateway_inflight.push(inflight);
                while self.gateway_inflight.len() > DESKTOP_MAX_INFLIGHT {
                    self.gateway_inflight.remove(0);
                }
            }
            vibex_core::GatewayEvent::FirstToken { request_id, at_ms } => {
                if let Some(entry) = self
                    .gateway_inflight
                    .iter_mut()
                    .find(|entry| entry.request_id == request_id)
                {
                    entry.first_token_at_ms = Some(at_ms);
                }
            }
            vibex_core::GatewayEvent::Ended { request_id, .. } => {
                self.gateway_inflight
                    .retain(|entry| entry.request_id != request_id);
                // The ledger row that describes how it ended is written as it
                // ends: re-read it so the request list and the route map show
                // the result instead of the request vanishing.
                self.schedule_gateway_requests_reload(cx);
            }
            vibex_core::GatewayEvent::FailoverAsked(prompt) => {
                self.gateway_failover_prompt = Some(prompt);
            }
            vibex_core::GatewayEvent::FailoverSettled { prompt_id, .. } => {
                if self
                    .gateway_failover_prompt
                    .as_ref()
                    .is_some_and(|prompt| prompt.id == prompt_id)
                {
                    self.gateway_failover_prompt = None;
                }
            }
            // A switch is reported by the prompt it answered, or by the ledger
            // for an automatic one; the Config Center holds no state for it.
            vibex_core::GatewayEvent::FailoverSwitched { .. } => {}
        }
        cx.notify();
    }

    /// Re-reads the request ledger shortly after a request ends.
    ///
    /// Requests often end in bursts; one read a moment later covers all of
    /// them instead of one round trip each.
    fn schedule_gateway_requests_reload(&mut self, cx: &mut Context<Self>) {
        if self.gateway_requests_reload_task.is_some() {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let request_query = self.current_gateway_request_query(None);
        let traffic_query = vibex_core::GatewayRequestQuery::default()
            .with_limit(vibex_core::GATEWAY_REQUEST_PAGE_MAX);
        let generation = self.gateway_requests_generation;
        let this = cx.entity();
        self.gateway_requests_reload_task = Some(cx.spawn(async move |_, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
            let (requests, traffic) = tokio::join!(
                backend.management().model_gateway_requests(request_query),
                backend.management().model_gateway_requests(traffic_query),
            );
            this.update(cx, |this, cx| {
                this.gateway_requests_reload_task = None;
                if let Ok(traffic) = traffic {
                    this.gateway_traffic_requests = traffic;
                }
                if generation == this.gateway_requests_generation
                    && let Ok(requests) = requests
                {
                    this.apply_gateway_request_page(requests, false);
                }
                cx.notify();
            });
        }));
    }

    fn set_shared_provider_enabled(
        &mut self,
        profile_id: vibex_core::ModelProviderProfileId,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(mut profile) = self
            .providers
            .iter()
            .find(|profile| profile.id == profile_id)
            .cloned()
        else {
            return;
        };
        profile.status = if enabled {
            vibex_core::ModelProviderProfileStatus::Enabled
        } else {
            vibex_core::ModelProviderProfileStatus::Disabled
        };
        let message = if enabled {
            management_locale_text("Provider enabled", "供应商已启用", "供應商已啟用")
        } else {
            management_locale_text("Provider disabled", "供应商已停用", "供應商已停用")
        };
        self.update_shared_provider(profile, message, cx);
    }

    /// Writes one shared Provider through the v2 contract.
    ///
    /// Editing a shared Provider from the global page must not fall back to a
    /// v1 Agent-scoped Profile: the whole point of the page is that the record
    /// is shared, and only the v2 update carries the revision the authority
    /// checks.
    fn update_shared_provider(
        &mut self,
        profile: vibex_core::ModelProviderProfile,
        message: &'static str,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.mutation.is_some() {
            return;
        }
        let expected_revision = profile.revision;
        self.mutation = Some(ManagementMutation::Gateway);
        self.error = None;
        let this = cx.entity();
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = management_off_thread(cx, async move {
                backend
                    .management()
                    .update_model_provider_profile(vibex_backend::MutationRequest::new(
                        vibex_core::ModelProviderProfileUpdateRequest {
                            profile,
                            expected_revision,
                        },
                    ))
                    .await
            })
            .await;
            this.update(cx, |this, cx| {
                this.mutation = None;
                match outcome {
                    Ok(profile) => {
                        // The response is the new authoritative record. Apply
                        // it now; the refresh only reconciles the projections
                        // derived from it.
                        this.apply_shared_provider_success(profile);
                        this.notice = Some(message.to_string());
                        cx.notify();
                        this.refresh(cx);
                    }
                    Err(error) => {
                        this.error = Some(format!("{}: {}", error.code, error.message));
                        cx.notify();
                    }
                }
            });
        }));
    }

    /// Removes the token ceiling, returning the gateway to unrestricted use.
    fn clear_gateway_token_limit(&mut self, cx: &mut Context<Self>) {
        self.gateway_token_limit_error = None;
        self.update_gateway_settings(|request| request.token_limit = None, cx);
    }

    /// Allows or refuses one translation direction.
    fn set_gateway_translation(
        &mut self,
        direction: GatewayTranslation,
        allowed: bool,
        cx: &mut Context<Self>,
    ) {
        self.update_gateway_settings(
            move |request| direction.set(&mut request.translate, allowed),
            cx,
        );
    }

    /// Chooses whether the gateway forwards Agent CLI native User-Agent headers
    /// or sends its own default when a Provider has no per-Provider override.
    fn set_gateway_user_agent_mode(
        &mut self,
        mode: vibex_core::GatewayUserAgentMode,
        cx: &mut Context<Self>,
    ) {
        self.update_gateway_settings(move |request| request.user_agent_mode = Some(mode), cx);
    }

    /// Turns one Key on or off without touching its Provider or its secret.
    ///
    /// Re-enabling is also how a Key set aside by an authentication failure
    /// gets another chance; the write clears that cooldown.
    fn set_gateway_key_enabled(
        &mut self,
        profile: vibex_core::ModelProviderProfileId,
        credential: vibex_core::RequestId,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        self.update_gateway_settings(
            move |request| {
                request
                    .account_updates
                    .push(vibex_core::GatewayAccountUpdate {
                        model_provider_profile_id: profile,
                        credential_id: credential,
                        enabled: Some(enabled),
                        preferred: None,
                    });
            },
            cx,
        );
    }

    /// Makes one Key the first the router tries for its Provider, or returns
    /// that Provider to its configured order.
    fn set_gateway_key_preferred(
        &mut self,
        profile: vibex_core::ModelProviderProfileId,
        credential: vibex_core::RequestId,
        preferred: bool,
        cx: &mut Context<Self>,
    ) {
        self.update_gateway_settings(
            move |request| {
                request
                    .account_updates
                    .push(vibex_core::GatewayAccountUpdate {
                        model_provider_profile_id: profile,
                        credential_id: credential,
                        enabled: None,
                        preferred: Some(preferred),
                    });
            },
            cx,
        );
    }

    /// Clears the ledger and refreshes the card.
    fn clear_gateway_requests(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.mutation.is_some() {
            return;
        }
        self.mutation = Some(ManagementMutation::Gateway);
        let this = cx.entity();
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = management_off_thread(cx, async move {
                backend.management().clear_model_gateway_requests().await
            })
            .await;
            this.update(cx, |this, cx| {
                this.mutation = None;
                match outcome {
                    Ok(cleared) => {
                        this.gateway_requests_generation =
                            this.gateway_requests_generation.saturating_add(1);
                        this.gateway_request_load_task = None;
                        this.gateway_requests.clear();
                        this.gateway_traffic_requests.clear();
                        this.gateway_requests_has_more = false;
                        this.gateway_requests_loading = false;
                        this.gateway_route_pinned = None;
                        this.notice = Some(format!(
                            "{} ({cleared})",
                            management_locale_text(
                                "Gateway request records cleared",
                                "网关请求记录已清除",
                                "閘道請求記錄已清除",
                            )
                        ));
                        cx.notify();
                    }
                    Err(error) => {
                        this.error = Some(format!("{}: {}", error.code, error.message));
                        cx.notify();
                    }
                }
            });
        }));
    }

    fn probe_shared_provider_endpoints(
        &mut self,
        profile: &vibex_core::ModelProviderProfile,
        cx: &mut Context<Self>,
    ) {
        let Some(credential) = profile.credentials.first() else {
            self.error = Some(
                management_locale_text(
                    "Add a Key before probing endpoints",
                    "请先添加 Key 再测速",
                    "請先新增 Key 再測速",
                )
                .to_string(),
            );
            cx.notify();
            return;
        };
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.mutation.is_some() {
            return;
        }
        self.mutation = Some(ManagementMutation::ProviderProbe(format!(
            "endpoint-probe:{}",
            profile.id.as_str()
        )));
        self.error = None;
        self.notice = None;
        let profile_id = profile.id.clone();
        let probe_profile_id = profile_id.clone();
        let credential_id = credential.id.clone();
        let this = cx.entity();
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = management_off_thread(cx, async move {
                backend
                    .management()
                    .probe_model_provider_endpoints(vibex_core::ModelProviderEndpointProbeRequest {
                        model_provider_profile_id: profile_id,
                        credential_id,
                    })
                    .await
            })
            .await;
            this.update(cx, |this, cx| {
                this.mutation = None;
                match outcome {
                    Ok(response) => {
                        this.notice = Some(format!(
                            "{} · {}",
                            management_locale_text(
                                "Endpoint probes finished",
                                "端点测速完成",
                                "端點測速完成"
                            ),
                            response.probes.len()
                        ));
                        this.provider_endpoint_probes = Some(response.probes);
                        this.provider_endpoint_probes_profile = Some(probe_profile_id);
                    }
                    Err(error) => this.error = Some(format!("{}: {}", error.code, error.message)),
                }
                cx.notify();
            });
        }));
    }

    fn remove_gateway_key(
        &mut self,
        profile: vibex_core::ModelProviderProfileId,
        credential: vibex_core::RequestId,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.mutation.is_some() {
            return;
        }
        self.mutation = Some(ManagementMutation::Gateway);
        self.error = None;
        let this = cx.entity();
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = management_off_thread(cx, async move {
                backend
                    .management()
                    .remove_model_provider_credential(vibex_backend::MutationRequest::new(
                        vibex_core::RemoveModelProviderCredentialRequest {
                            model_provider_profile_id: profile,
                            credential_id: credential,
                        },
                    ))
                    .await
            })
            .await;
            this.update(cx, |this, cx| {
                this.mutation = None;
                match outcome {
                    Ok(_) => this.refresh(cx),
                    Err(error) => {
                        this.error = Some(format!("{}: {}", error.code, error.message));
                        cx.notify();
                    }
                }
            });
        }));
    }

    /// The saved Providers the picker lists, in the order it draws them.
    fn provider_picker_existing_profiles(
        &self,
        query: &str,
    ) -> Vec<vibex_core::ModelProviderProfile> {
        let normalized = query.trim().to_lowercase();
        let mut existing = self
            .providers
            .iter()
            .filter(|profile| profile.status == vibex_core::ModelProviderProfileStatus::Enabled)
            .filter(|profile| !profile.metadata.only_through_route_groups)
            .filter(|profile| {
                if normalized.is_empty() {
                    return true;
                }
                profile.display_name.to_lowercase().contains(&normalized)
                    || profile
                        .vendor_hint
                        .as_deref()
                        .is_some_and(|vendor| vendor.to_lowercase().contains(&normalized))
                    || profile
                        .endpoints
                        .iter()
                        .any(|endpoint| endpoint.url.to_lowercase().contains(&normalized))
            })
            .cloned()
            .collect::<Vec<_>>();
        existing.sort_by(|left, right| {
            left.display_name
                .to_lowercase()
                .cmp(&right.display_name.to_lowercase())
        });
        existing
    }

    /// The route groups this Agent can reference, in the order the picker
    /// draws them.
    fn provider_picker_route_groups(&self, query: &str) -> Vec<SharedRouteGroupRow> {
        let normalized = query.trim().to_lowercase();
        let mut available =
            shared_route_group_rows(&self.model_routes, &self.agent_model_route_bindings)
                .into_iter()
                .filter(|row| row.route.status == vibex_core::RouteStatus::Enabled)
                .filter(|row| {
                    normalized.is_empty()
                        || row.route.display_name.to_lowercase().contains(&normalized)
                        || row
                            .route
                            .agent_model()
                            .is_some_and(|model| model.to_lowercase().contains(&normalized))
                        || row
                            .route
                            .enabled_members()
                            .filter_map(|member| {
                                self.providers
                                    .iter()
                                    .find(|profile| profile.id == member.model_provider_profile_id)
                                    .map(|profile| profile.display_name.to_lowercase())
                            })
                            .any(|name| name.contains(&normalized))
                })
                .collect::<Vec<_>>();
        available.sort_by(|left, right| {
            left.route
                .display_name
                .to_lowercase()
                .cmp(&right.route.display_name.to_lowercase())
        });
        available
    }

    /// Every preset the library can offer: the table that ships with the
    /// binary, then one user-defined template per saved Provider.
    ///
    /// A template is a projection of a record, not a second record: it is
    /// rebuilt from the saved Providers on every read, so editing or deleting
    /// the Provider shows up here without a migration.
    fn provider_library_presets(&self) -> Vec<vibex_core::ProviderPreset> {
        let mut presets = vibex_core::provider_presets();
        let saved = self
            .providers
            .iter()
            .filter(|profile| !profile.metadata.only_through_route_groups)
            .filter(|profile| !self.dismissed_user_presets.contains(profile.id.as_str()))
            .cloned()
            .collect::<Vec<_>>();
        presets.extend(vibex_core::user_provider_presets(&saved));
        presets
    }

    /// One preset of either kind, by the id it advertises.
    ///
    /// A user-defined template is resolved against the saved Providers rather
    /// than the shipped table: its id never names a built-in preset, so the two
    /// lookups cannot disagree about which record a form came from.
    fn provider_preset_by_id(&self, preset_id: &str) -> Option<vibex_core::ProviderPreset> {
        let saved = self.providers.to_vec();
        vibex_core::user_provider_preset_for(&saved, preset_id)
            .or_else(|| vibex_core::provider_preset(preset_id))
    }

    /// The record kind a preset describes, before the library heading is
    /// decided.
    ///
    /// The two are different questions. A template always sits under
    /// "User-defined", but the form's Kind field still asks what the record is —
    /// a vendor, a relay, or a local server — and a template of a relay must
    /// open on "Relay", not on the library's own heading.
    fn provider_preset_record_kind(&self, preset: &vibex_core::ProviderPreset) -> String {
        if preset.is_user_defined() {
            if let Some(declared) = preset.category.clone()
                && ProviderPresetCategory::ALL
                    .iter()
                    .filter(|known| **known != ProviderPresetCategory::UserDefined)
                    .any(|known| known.metadata_value() == declared)
            {
                return declared;
            }
            // A record saved before the Kind field existed has no declaration.
            // Its address is the only evidence left, and the library's own
            // classifier already reads that.
            return provider_preset_category(preset)
                .metadata_value()
                .to_string();
        }
        provider_preset_category(preset)
            .metadata_value()
            .to_string()
    }

    fn open_agent_auth_link(&mut self, url: String, cx: &mut Context<Self>) {
        match validate_external_open_url(&url)
            .and_then(|validated| crate::platform::open_external_url(&validated.url))
        {
            Ok(()) => {}
            Err(error) => {
                self.agent_auth_error = Some(format_agent_auth_error(&error));
                cx.notify();
            }
        }
    }

    /// Creates one suggested group without opening the editor.
    ///
    /// The suggestion already names the model and the Providers that serve it,
    /// so a click is the whole composition. The backend still validates the
    /// write, which is what makes a race with another window a readable error
    /// rather than a duplicate.
    fn create_recommended_route_group(
        &mut self,
        suggestion: vibex_core::SuggestedModelGroup,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.mutation.is_some() {
            return;
        }
        let name = suggestion.model_id.trim().to_string();
        if name.is_empty() {
            return;
        }
        let route = vibex_core::ModelRoute {
            display_name: name.clone(),
            kind: vibex_core::RouteKind::ModelGroup,
            agent_model_id: Some(name),
            strategy: vibex_core::RouteStrategy::Ordered,
            status: vibex_core::RouteStatus::Enabled,
            pin: vibex_core::GatewayPinScope::Conversation,
            failover: vibex_core::GatewayFailover::Auto,
            members: suggestion
                .members
                .iter()
                .enumerate()
                .map(|(index, member)| {
                    vibex_core::ModelRouteMember::new(
                        member.provider_profile_id.clone(),
                        member.model_id.clone(),
                        index as i64,
                    )
                })
                .collect(),
            ..Default::default()
        };
        self.error = None;
        self.mutation = Some(ManagementMutation::Gateway);
        let this = cx.entity();
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let result = management_off_thread(cx, async move {
                backend
                    .management()
                    .create_model_route(MutationRequest::new(route.clone()))
                    .await
            })
            .await;
            this.update(cx, |this, cx| {
                this.mutation = None;
                match result {
                    Ok(saved) => {
                        this.selected_global_route_id = Some(saved.id.to_string());
                        this.providers_sidebar_tab = ProviderSidebarTab::RouteGroups;
                        this.refresh(cx);
                    }
                    Err(error) => {
                        this.error = Some(format!("{}: {}", error.code, error.message));
                        cx.notify();
                    }
                }
            });
        }));
    }

    /// The model suggestions worth offering.
    ///
    /// The drawer shows at most four: they are a prompt to act, not a
    /// catalogue, and the saved list above is what the reader came to manage.
    fn recommended_route_groups(&self) -> Vec<vibex_core::SuggestedModelGroup> {
        vibex_core::suggested_model_groups(&self.providers, &self.model_routes)
            .into_iter()
            .take(4)
            .collect()
    }

    pub(crate) fn set_route_group_recommendations_dismissed(
        &mut self,
        dismissed: bool,
        cx: &mut Context<Self>,
    ) {
        self.route_group_recommendations_dismissed = dismissed;
        self.route_group_recommendations_open = !dismissed;
        #[cfg(test)]
        {
            self.route_group_recommendations_resize = None;
        }
        self.route_group_recommendations_height = MANAGEMENT_ROUTE_GROUP_SUGGESTIONS_DEFAULT_HEIGHT;
        cx.notify();
    }

    /// Collapses a manually reopened recommendations drawer once the user has
    /// dismissed it, so subsequent visits to the Provider page do not
    /// proactively show it again.
    pub(crate) fn collapse_dismissed_route_group_recommendations(
        &mut self,
        cx: &mut Context<Self>,
    ) {
        if !self.route_group_recommendations_dismissed || !self.route_group_recommendations_open {
            return;
        }
        self.route_group_recommendations_open = false;
        #[cfg(test)]
        {
            self.route_group_recommendations_resize = None;
        }
        self.route_group_recommendations_height = MANAGEMENT_ROUTE_GROUP_SUGGESTIONS_DEFAULT_HEIGHT;
        cx.notify();
    }

    #[cfg(test)]
    pub(in crate::management) fn toggle_route_group_recommendations(
        &mut self,
        cx: &mut Context<Self>,
    ) {
        if self.route_group_recommendations_open {
            self.close_route_group_recommendations(cx);
        } else {
            self.route_group_recommendations_open = true;
            cx.notify();
        }
    }

    #[cfg(test)]
    fn close_route_group_recommendations(&mut self, cx: &mut Context<Self>) {
        self.route_group_recommendations_open = false;
        self.route_group_recommendations_resize = None;
        self.route_group_recommendations_height = MANAGEMENT_ROUTE_GROUP_SUGGESTIONS_DEFAULT_HEIGHT;
        if !self.route_group_recommendations_dismissed {
            self.route_group_recommendations_dismissed = true;
            cx.emit(ManagementEvent::RouteGroupRecommendationsDismissed);
        }
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn route_group_recommendations_dismissed(&self) -> bool {
        self.route_group_recommendations_dismissed
    }

    #[cfg(test)]
    pub(crate) fn route_group_recommendations_open(&self) -> bool {
        self.route_group_recommendations_open
    }

    #[cfg(test)]
    pub(crate) fn dismiss_route_group_recommendations_for_test(&mut self, cx: &mut Context<Self>) {
        self.close_route_group_recommendations(cx);
    }

    #[cfg(test)]
    fn finish_route_group_recommendations_resize(&mut self, cx: &mut Context<Self>) {
        if self.route_group_recommendations_resize.take().is_none() {
            return;
        }
        if management_route_group_suggestions_should_close(self.route_group_recommendations_height)
        {
            self.close_route_group_recommendations(cx);
            return;
        }
        cx.notify();
    }

    /// Copies a group into an application-local draft record.
    ///
    /// The copy is deliberately disabled and is not bound to any Agent: a
    /// clone is a starting point to edit, not a second live source nobody
    /// chose. Member ids and the rules that name them are remapped together so
    /// a copied rule still matches the copied pipeline; no Secret is involved
    /// because a route owns none.
    fn clone_route_group(&mut self, route_id: vibex_core::ModelRouteId, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.mutation.is_some() {
            return;
        }
        let Some(original) = self
            .model_routes
            .iter()
            .find(|route| route.id == route_id)
            .cloned()
        else {
            return;
        };
        let mut cloned = original.clone();
        cloned.id = vibex_core::ModelRouteId::new();
        cloned.display_name = format!("{} (copy)", original.display_name);
        cloned.status = vibex_core::RouteStatus::Disabled;
        cloned.revision = 1;
        cloned.created_at_ms = 0;
        cloned.updated_at_ms = 0;
        cloned.deleted_at_ms = None;
        let mut ids = BTreeMap::<String, vibex_core::ModelRouteMemberId>::new();
        for (index, member) in original.members.iter().enumerate() {
            let new_id = vibex_core::ModelRouteMemberId::new();
            ids.insert(member.id.as_str().to_string(), new_id.clone());
            if let Some(slot) = cloned.members.get_mut(index) {
                slot.id = new_id;
            }
        }
        for rule in &mut cloned.rules {
            if let Some(id) = rule.use_member_id.as_ref()
                && let Some(new_id) = ids.get(id.as_str())
            {
                rule.use_member_id = Some(new_id.clone());
            }
            for id in &mut rule.more_member_ids {
                if let Some(new_id) = ids.get(id.as_str()) {
                    *id = new_id.clone();
                }
            }
        }
        if let Some(pick) = cloned.pick_member_id.as_ref()
            && let Some(new_id) = ids.get(pick.as_str())
        {
            cloned.pick_member_id = Some(new_id.clone());
        }
        if let Some(classifier) = cloned.classifier.as_ref()
            && let Some(new_id) = ids.get(classifier.as_str())
        {
            cloned.classifier = Some(new_id.as_str().to_string());
        }
        if cloned.is_model_group() {
            cloned.agent_model_id = original.agent_model().map(|model| format!("{model}-copy"));
        }
        self.error = None;
        self.mutation = Some(ManagementMutation::Gateway);
        let this = cx.entity();
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = management_off_thread(cx, async move {
                backend
                    .management()
                    .create_model_route(vibex_backend::MutationRequest::new(cloned))
                    .await
            })
            .await;
            this.update(cx, |this, cx| {
                this.mutation = None;
                match outcome {
                    Ok(saved) => {
                        this.selected_global_route_id = Some(saved.id.to_string());
                        this.notice = Some(format!(
                            "{} {}",
                            management_locale_text("Cloned as", "已克隆为", "已複製為"),
                            saved.display_name
                        ));
                        this.refresh(cx);
                    }
                    Err(error) => {
                        this.error = Some(format!("{}: {}", error.code, error.message));
                        cx.notify();
                    }
                }
            });
        }));
    }

    /// The route groups this Agent references.
    ///
    /// A group is a global record, so this card lists only the ones this Agent
    /// references and offers to add or drop a reference. Deleting the record
    /// itself belongs to the Providers page, where every Agent it affects is
    /// visible at once.
    ///
    /// The rows share the Provider row's frame — same height, radius, fill,
    /// selection wash, hover reveal and action buttons — because the two lists
    /// answer one question between them: which model source this Agent uses.
    /// A group row differs only in what it says: a route mark instead of a
    /// vendor brand, and the members it composes instead of one address.
    /// The same answer the session-start path resolves: explicit unified row,
    /// then the route default, then the scoped Provider default.
    fn resolved_agent_default_source(
        &self,
        agent_id: &str,
    ) -> Option<vibex_core::AgentModelSourceRef> {
        let scope = management_provider_default_scope(self.pairing_workspace_id.clone());
        let explicit = self
            .agent_model_source_defaults
            .iter()
            .find(|default| default.agent_id.as_str() == agent_id && default.scope == scope)
            .and_then(|default| default.source.clone())
            .filter(|source| self.default_source_is_usable(source));
        let route_default = self
            .agent_model_route_bindings
            .iter()
            .find(|binding| binding.agent_id.as_str() == agent_id && binding.is_default)
            .map(|binding| {
                vibex_core::AgentModelSourceRef::RouteGroup(binding.model_route_id.clone())
            })
            .filter(|source| self.default_source_is_usable(source));
        let provider_default = self
            .agent_profile_states
            .iter()
            .find(|state| state.agent_id == agent_id && state.is_default)
            .and_then(|state| vibex_core::ProviderProfileId::parse(state.profile_id.clone()).ok())
            .map(vibex_core::AgentModelSourceRef::Provider)
            .filter(|source| self.default_source_is_usable(source));
        explicit.or(route_default).or(provider_default)
    }

    /// Whether a default source still points at an enabled, existing target.
    ///
    /// The resolver ignores a stale explicit row rather than promoting it; the
    /// page mirrors that rule and shows the fallback plus a warning.
    fn default_source_is_usable(&self, source: &vibex_core::AgentModelSourceRef) -> bool {
        match source {
            vibex_core::AgentModelSourceRef::Provider(provider_id) => {
                self.provider_profiles
                    .iter()
                    .find(|profile| &profile.id == provider_id)
                    .is_some_and(|profile| {
                        profile.status == vibex_core::ProviderProfileStatus::Enabled
                    })
                    || self.providers.iter().any(|provider| {
                        provider
                            .legacy_provider_profile_id
                            .as_ref()
                            .is_some_and(|legacy| legacy == provider_id)
                            && provider.status == vibex_core::ModelProviderProfileStatus::Enabled
                    })
            }
            vibex_core::AgentModelSourceRef::RouteGroup(route_id) => self
                .model_routes
                .iter()
                .find(|route| &route.id == route_id)
                .is_some_and(|route| {
                    route.status == vibex_core::RouteStatus::Enabled
                        && route.enabled_members().next().is_some()
                }),
        }
    }

    /// Whether the Agent's explicit unified row points at a stale target.
    fn explicit_default_source_is_stale(&self, agent_id: &str) -> bool {
        let scope = management_provider_default_scope(self.pairing_workspace_id.clone());
        self.agent_model_source_defaults
            .iter()
            .find(|default| default.agent_id.as_str() == agent_id && default.scope == scope)
            .and_then(|default| default.source.as_ref())
            .is_some_and(|source| !self.default_source_is_usable(source))
    }

    /// One default source, said the way both the summary and the repair list
    /// read it. The two surfaces describe the same record, so they must not
    /// spell it two ways.
    fn agent_model_source_display(&self, source: &vibex_core::AgentModelSourceRef) -> String {
        match source {
            vibex_core::AgentModelSourceRef::Provider(provider_id) => {
                let name = self
                    .providers
                    .iter()
                    .find(|provider| {
                        provider
                            .legacy_provider_profile_id
                            .as_ref()
                            .is_some_and(|legacy| legacy == provider_id)
                    })
                    .map(|provider| provider.display_name.clone())
                    .or_else(|| {
                        self.provider_profiles
                            .iter()
                            .find(|profile| profile.id == *provider_id)
                            .map(|profile| profile.display_name.clone())
                    })
                    .unwrap_or_else(|| provider_id.as_str().to_string());
                format!(
                    "{} · {name}",
                    management_locale_text("Provider", "供应商", "供應商")
                )
            }
            vibex_core::AgentModelSourceRef::RouteGroup(route_id) => {
                let name = self
                    .model_routes
                    .iter()
                    .find(|route| route.id == *route_id)
                    .map(|route| route.display_name.clone())
                    .unwrap_or_else(|| route_id.as_str().to_string());
                format!(
                    "{} · {name}",
                    management_locale_text("Route group", "路由组", "路由組")
                )
            }
        }
    }

    fn agent_label_or_id(&self, agent_id: &str) -> String {
        self.snapshot
            .agents
            .iter()
            .find(|agent| agent.id.as_str() == agent_id)
            .map(|agent| agent.label.clone())
            .unwrap_or_else(|| agent_id.to_string())
    }

    fn selected_management_provider_profile(&self) -> Option<vibex_core::ProviderProfile> {
        let agent_id = self.selected_agent_id.as_deref()?;
        let profile_ids = self
            .provider_profiles
            .iter()
            .filter(|profile| {
                profile.agent_id.as_str() == agent_id && profile.deleted_at_ms.is_none()
            })
            .map(|profile| profile.id.as_str().to_string())
            .collect::<Vec<_>>();
        let preferred_id = self
            .selected_provider_profile_id
            .as_ref()
            .filter(|id| profile_ids.contains(id))
            .cloned()
            .or_else(|| {
                self.agent_profile_states
                    .iter()
                    .find(|state| state.agent_id == agent_id && state.is_default)
                    .map(|state| state.profile_id.clone())
            })
            .or_else(|| profile_ids.first().cloned())?;
        self.provider_profiles
            .iter()
            .find(|profile| profile.id.as_str() == preferred_id)
            .cloned()
    }
}

impl Render for ManagementCenter {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.present_feedback(window, cx);
        self.render_nsh_surface(window, cx)
    }
}

fn management_primary_section(section: ManagementSection) -> ManagementSection {
    match section {
        ManagementSection::Agents
        | ManagementSection::ModelProviders
        | ManagementSection::Advanced
        | ManagementSection::Scheduled
        | ManagementSection::Automation
        | ManagementSection::Recovery => ManagementSection::Agents,
        ManagementSection::Providers | ManagementSection::Gateway => ManagementSection::Providers,
        ManagementSection::Mcp => ManagementSection::Mcp,
        ManagementSection::Skills => ManagementSection::Skills,
        ManagementSection::PromptsHooks => ManagementSection::PromptsHooks,
        ManagementSection::Plugins => ManagementSection::Plugins,
    }
}

/// The key a route group's drag order is stored under.
///
/// The order belongs to one Agent's list, not to the global route record: two
/// Agents may reference the same group and arrange their lists differently.
fn route_group_order_key(agent_id: &str, route_id: &str) -> String {
    format!("{agent_id}:{route_id}")
}

/// Runs one Config Center request on the Tokio runtime.
///
/// Every `NativeBackend` management method does its database and keychain work
/// synchronously inside the future it returns, and the Provider probes call
/// `reqwest::blocking`. Polling one of those futures from a GPUI foreground
/// task therefore stops the render loop for the length of the write — which is
/// what froze the Config Center while a Provider was created and only showed
/// the toast once the write had finished.
///
/// Handing the request to `gpui_tokio::Tokio::spawn` moves the block off the UI
/// thread; the caller still awaits the returned task from its own GPUI task, so
/// only the answer crosses back.
///
/// The request is *not* tied to the caller: closing the page, switching
/// sections, or dropping the view must not abort a write halfway through the
/// Provider/Key pair. A detached task forwards the answer through a channel, so
/// a dropped caller loses the notification while the write still finishes, and
/// the next snapshot shows what was actually written. A dropped join (the
/// runtime shut down mid-request) is reported as a cancelled request rather
/// than a panic.
///
/// The Tokio task has to be *detached*, not dropped: dropping the GPUI task
/// returned by `Tokio::spawn` aborts the Tokio future it wraps. Dropping it
/// here cancelled the request immediately, the answer channel closed unsent,
/// and the caller surfaced `management_request_cancelled` — randomly, because
/// a write that happened to finish before the abort won the race.
fn management_off_thread<C, T, F>(cx: &C, request: F) -> Task<vibex_backend::BackendResult<T>>
where
    C: gpui::AppContext,
    T: Send + 'static,
    F: std::future::Future<Output = vibex_backend::BackendResult<T>> + Send + 'static,
{
    let (answer_tx, answer_rx) = tokio::sync::oneshot::channel();
    // `detach` runs the request to completion; see above.
    gpui_tokio::Tokio::spawn(cx, async move {
        let _ = answer_tx.send(request.await);
    })
    .detach();
    cx.background_spawn(async move {
        match answer_rx.await {
            Ok(outcome) => outcome,
            Err(_) => Err(vibex_backend::BackendError::failed(
                "management_request_cancelled",
                "the runtime stopped before the Config Center request answered",
            )),
        }
    })
}

/// Finds Config Center requests a GPUI foreground task polls itself.
///
/// This backs `config_center_requests_never_block_the_frame`. It walks every
/// `cx.spawn` body and reports an awaited statement that names the backend,
/// unless that statement is inside `gpui_tokio::Tokio::spawn` or
/// `management_off_thread` — the two entry points that keep a blocking request
/// off the frame thread. Test modules are skipped because they quote the very
/// shapes this scan looks for.
#[cfg(test)]
fn backend_awaited_by_foreground_tasks(source: &str) -> Vec<String> {
    use std::ops::Range;

    /// The line range of each brace-delimited block opened by `marker`.
    fn blocks(lines: &[&str], marker: &str) -> Vec<Range<usize>> {
        let mut found = Vec::new();
        for (line_index, line) in lines.iter().enumerate() {
            let Some(offset) = line.find(marker) else {
                continue;
            };
            let mut depth = 0usize;
            let mut started = false;
            let mut index = line_index;
            'scan: while index < lines.len() {
                let text = if index == line_index {
                    &lines[index][offset..]
                } else {
                    lines[index]
                };
                for character in text.chars() {
                    match character {
                        '{' => {
                            depth += 1;
                            started = true;
                        }
                        '}' => {
                            depth = depth.saturating_sub(1);
                            if started && depth == 0 {
                                found.push(line_index..index);
                                break 'scan;
                            }
                        }
                        _ => {}
                    }
                }
                index += 1;
            }
        }
        found
    }

    /// The statement that ends on `line`, from its own first line.
    ///
    /// A line that ends with `;`, `{` or `}` closed the previous statement, so
    /// the walk stops there. That keeps a bridge call's own `.await` from
    /// pulling the `backend` inside its closure into the statement text.
    fn statement(lines: &[&str], line: usize, floor: usize) -> String {
        let mut start = line;
        while start > floor {
            let previous = lines[start - 1].trim_end();
            if previous.ends_with(';') || previous.ends_with('{') || previous.ends_with('}') {
                break;
            }
            start -= 1;
        }
        lines[start..=line].join("\n")
    }

    // The helper itself quotes the shapes being looked for, so the scan stops
    // before it as well as before the test module.
    let production = source
        .split("\n#[cfg(test)]\nmod tests {")
        .next()
        .unwrap_or(source)
        .split("\n#[cfg(test)]\nfn backend_awaited_by_foreground_tasks")
        .next()
        .unwrap_or(source);
    let lines: Vec<&str> = production.lines().collect();
    // A bridge call is `bridge(cx, async move { .. })` followed by its own
    // `.await`; the block range ends at the closing brace, so the tail lines
    // are included here or the bridge's own await would look like a direct one.
    let mut off_thread = blocks(&lines, "gpui_tokio::Tokio::spawn")
        .into_iter()
        .chain(blocks(&lines, "management_off_thread("))
        .collect::<Vec<_>>();
    for range in &mut off_thread {
        let mut end = range.end;
        while end + 1 < lines.len() {
            let next = lines[end + 1].trim_start();
            if next.starts_with(".await") || next.is_empty() {
                end += 1;
            } else {
                break;
            }
        }
        range.end = end;
    }

    let mut found = Vec::new();
    for body in blocks(&lines, "cx.spawn") {
        for index in body.clone() {
            if !lines[index].contains(".await") {
                continue;
            }
            if off_thread
                .iter()
                .any(|range| range.start <= index && index <= range.end)
            {
                continue;
            }
            let text = statement(&lines, index, body.start);
            if text.contains("management_off_thread") || text.contains("gpui_tokio::Tokio::spawn") {
                continue;
            }
            if text.contains("backend") && text.contains(".await") {
                found.push(format!("line {}: {}", index + 1, lines[index].trim()));
            }
        }
    }
    found
}

fn management_provider_default_scope(
    workspace_id: Option<vibex_core::WorkspaceId>,
) -> vibex_core::ProviderProfileDefaultScope {
    if let Some(workspace_id) = workspace_id {
        vibex_core::ProviderProfileDefaultScope {
            kind: vibex_core::ProviderDefaultScopeKind::Workspace,
            project_id: None,
            workspace_id: Some(workspace_id),
        }
    } else {
        vibex_core::ProviderProfileDefaultScope {
            kind: vibex_core::ProviderDefaultScopeKind::Global,
            project_id: None,
            workspace_id: None,
        }
    }
}

fn management_default_updated_message(
    active_locale: ResolvedLocale,
    scope_kind: vibex_core::ProviderDefaultScopeKind,
) -> &'static str {
    match scope_kind {
        vibex_core::ProviderDefaultScopeKind::Workspace => management_locale_text_for(
            active_locale,
            "Workspace default Provider configuration updated",
            "工作区默认供应商配置已更新",
            "工作區預設供應商配置已更新",
        ),
        vibex_core::ProviderDefaultScopeKind::Project => management_locale_text_for(
            active_locale,
            "Project default Provider configuration updated",
            "项目默认供应商配置已更新",
            "專案預設供應商配置已更新",
        ),
        vibex_core::ProviderDefaultScopeKind::Global => management_locale_text_for(
            active_locale,
            "Global default Provider configuration updated",
            "全局默认供应商配置已更新",
            "全域預設供應商配置已更新",
        ),
    }
}

fn agent_provider_profile_states(
    agent_id: &str,
    profiles: impl IntoIterator<Item = vibex_core::ProviderProfile>,
    default_profile_id: Option<&vibex_core::ProviderProfileId>,
) -> Vec<AgentProviderProfileState> {
    profiles
        .into_iter()
        .map(|profile| AgentProviderProfileState {
            agent_id: agent_id.to_string(),
            profile_id: profile.id.as_str().to_string(),
            is_default: default_profile_id == Some(&profile.id),
        })
        .collect()
}

fn agent_auth_input_key(method_id: &str, variable_name: &str) -> String {
    format!("{}:{method_id}{variable_name}", method_id.len())
}

/// Whether "re-authenticate" can actually replace the shared credentials for
/// this catalog.
///
/// The rule lives on [`AgentAuthCatalog::supports_reauthentication`] so the
/// desktop, the TUI and any future client answer this the same way. Method kind
/// alone is not evidence: `Agent` kind only means the Agent handles
/// authentication itself, and several Agents answer `authenticate` with an empty
/// result and no side effect.
pub(crate) fn agent_auth_catalog_supports_reauthentication(catalog: &AgentAuthCatalog) -> bool {
    catalog.supports_reauthentication()
}

/// Whether one advertised method can carry a credential change the client can
/// drive. Thin wrapper over [`vibex_core::AgentAuthMethod::is_client_drivable`]
/// so this module keeps one spelling of the rule for its callers.
pub(crate) fn agent_auth_method_is_drivable(
    agent_id: &AgentId,
    supports_logout: bool,
    method: &vibex_core::AgentAuthMethod,
) -> bool {
    method.is_client_drivable(agent_id, supports_logout)
}

/// Whether an advertised method is one a client may act on at all — the shared
/// filter for which methods an Agent-account surface lists.
pub(crate) fn agent_auth_method_is_visible(method: &vibex_core::AgentAuthMethod) -> bool {
    method.is_visible()
}

/// Whether this Agent advertises sign-in methods but none the client can act
/// on, so its credentials live entirely outside Vibex.
///
/// This gates the explanation, not re-authentication: such an Agent still
/// deserves an honest statement rather than a button that cannot do anything.
fn agent_auth_catalog_is_externally_managed(catalog: &AgentAuthCatalog) -> bool {
    catalog.is_externally_managed()
}

fn agent_auth_scope_matches(
    current_generation: u64,
    current_scope: Option<&(String, Option<String>)>,
    expected_generation: u64,
    expected_scope: &(String, Option<String>),
) -> bool {
    current_generation == expected_generation && current_scope == Some(expected_scope)
}

/// Waits until the sign-in terminal leaves the running state.
///
/// The authority reports the terminal's status in its session, so the same
/// wait works for an in-process PTY and for one owned by a paired runtime. The
/// exit code stays with the authority; a failed sign-in still surfaces through
/// the authentication operation's own error code.
async fn await_agent_auth_terminal_exit(
    transport: &Arc<dyn TerminalTransport>,
    terminal_id: &vibex_core::TerminalId,
) -> Option<VibexError> {
    // A cursor beyond any frame keeps the wait read-only: the snapshot still
    // carries the authoritative session and no output is consumed.
    loop {
        match transport.poll_terminal(terminal_id, i64::MAX).await {
            Ok(snapshot) => match terminal_auth_status_error(snapshot.session.status) {
                // Still running: keep waiting for the interactive sign-in.
                None if snapshot.session.status == vibex_core::TerminalStatus::Running => {}
                outcome => return outcome,
            },
            // A terminal the authority no longer knows must not hang the
            // sign-in; the operation poll below decides the outcome.
            Err(_) => return None,
        }
        tokio::time::sleep(AGENT_AUTH_TERMINAL_POLL_INTERVAL).await;
    }
}

/// A sign-in terminal that was killed or lost can never complete the sign-in.
fn terminal_auth_status_error(status: vibex_core::TerminalStatus) -> Option<VibexError> {
    match status {
        vibex_core::TerminalStatus::Exited => None,
        vibex_core::TerminalStatus::Killed => Some(
            VibexError::process(
                "agent_terminal_auth_failed",
                "Interactive Agent authentication did not complete successfully",
            )
            .with_diagnostic("terminalStatus", "killed"),
        ),
        vibex_core::TerminalStatus::Stale => Some(
            VibexError::process(
                "agent_terminal_auth_failed",
                "Interactive Agent authentication did not complete successfully",
            )
            .with_diagnostic("terminalStatus", "stale"),
        ),
        vibex_core::TerminalStatus::Running => None,
    }
}

/// Polls the authority's authentication operation until it reaches a final
/// state and returns the refreshed context with its model catalogue.
async fn wait_for_agent_auth_completion(
    backend: &BackendFacade,
    operation_id: &AgentAuthenticationOperationId,
) -> VibexResult<AgentAuthContextMutationResult> {
    const MAX_POLLS: usize = 2_400;
    for _ in 0..MAX_POLLS {
        let operation = backend
            .agent()
            .get_agent_authentication_operation(operation_id.clone())
            .await
            .map_err(crate::app::remote_error_into_vibex)?;
        match operation.state {
            vibex_core::AgentAuthenticationOperationState::Succeeded => {
                // Verification commits the credential change, which advances the
                // context revision past the fence this operation was opened
                // against. Refresh against the *committed* revision: reusing the
                // operation's own revision makes the compare-and-set reject the
                // request as a stale-revision conflict, so a sign-in that
                // actually succeeded would surface as an error.
                let contexts = backend
                    .agent()
                    .list_agent_auth_contexts()
                    .await
                    .map_err(crate::app::remote_error_into_vibex)?;
                let request = agent_auth_refresh_request_after_sign_in(&operation, &contexts)?;
                return backend
                    .agent()
                    .refresh_agent_auth_models(MutationRequest::new(request))
                    .await
                    .map_err(crate::app::remote_error_into_vibex);
            }
            vibex_core::AgentAuthenticationOperationState::Failed => {
                return Err(VibexError::conflict(
                    operation
                        .error_code
                        .as_deref()
                        .unwrap_or("agent_authentication_verification_failed"),
                    "Interactive Agent authentication failed",
                ));
            }
            vibex_core::AgentAuthenticationOperationState::Cancelled => {
                return Err(VibexError::conflict(
                    "agent_authentication_cancelled",
                    "Interactive Agent authentication was cancelled",
                ));
            }
            _ => tokio::time::sleep(std::time::Duration::from_millis(50)).await,
        }
    }
    Err(VibexError::process(
        "agent_authentication_completion_timeout",
        "Interactive Agent authentication did not reach a final state",
    ))
}

/// Builds the post-sign-in model refresh request against the context revision
/// the authority actually committed.
///
/// The operation stores the revision it was opened against, and verification
/// advances that revision as part of committing the credential change. Reusing
/// the operation's revision therefore fails the compare-and-set fence with
/// `agent_auth_context_revision_conflict`, turning a successful sign-in into an
/// error. The freshly read context is authoritative.
fn agent_auth_refresh_request_after_sign_in(
    operation: &vibex_core::AgentAuthenticationOperation,
    contexts: &[AgentAuthContext],
) -> VibexResult<AgentAuthContextRefreshModelsRequest> {
    let context = contexts
        .iter()
        .find(|context| context.id == operation.auth_context_id)
        .ok_or_else(|| {
            VibexError::validation(
                "agent_auth_context_not_found",
                "Agent authentication context was not found after sign-in",
            )
        })?;
    Ok(AgentAuthContextRefreshModelsRequest {
        auth_context_id: context.id.clone(),
        expected_context_revision: context.revision,
    })
}

fn management_locale_text(
    en: &'static str,
    zh_cn: &'static str,
    zh_tw: &'static str,
) -> &'static str {
    management_locale_text_for(locale::current_locale(), en, zh_cn, zh_tw)
}

/// Splits a textarea into non-empty trimmed lines.
fn management_lines(value: &str) -> Vec<String> {
    value
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(ToString::to_string)
        .collect()
}

/// Splits `KEY=value` lines into pairs, ignoring blank and malformed lines.
fn management_key_value_lines(value: &str) -> Vec<(String, String)> {
    value
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| (key.trim().to_string(), value.trim().to_string()))
        .filter(|(key, _)| !key.is_empty())
        .collect()
}

/// Splits `Name: value` (or `Name=value`) header lines into pairs.
///
/// Blank and `#` comment lines are skipped. Both `:` and `=` are accepted,
/// choosing whichever separator appears first so base64 or query values with
/// `=` after `:` are preserved intact. Returns the 1-based line number of the
/// first malformed line instead of silently dropping headers.
fn management_header_lines(value: &str) -> Result<Vec<(String, String)>, usize> {
    let mut headers = Vec::new();
    for (index, raw_line) in value.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let split_at = match (line.find(':'), line.find('=')) {
            (Some(colon), Some(equals)) => colon.min(equals),
            (Some(colon), None) => colon,
            (None, Some(equals)) => equals,
            (None, None) => return Err(index + 1),
        };
        let name = line[..split_at].trim();
        if name.is_empty() {
            return Err(index + 1);
        }
        let header_value = line[split_at + 1..].trim();
        headers.push((name.to_string(), header_value.to_string()));
    }
    Ok(headers)
}

fn management_error_text(
    en: &'static str,
    _zh_cn: &'static str,
    _zh_tw: &'static str,
) -> &'static str {
    // Error state keeps a canonical key so an already-visible error can follow locale changes.
    en
}

/// Formats an Agent authentication failure for display, appending the raw
/// `rpcMessage` diagnostic when the runtime sentence does not already include
/// it so upstream JSON-RPC rejection details survive localization.
fn format_agent_auth_error(error: &VibexError) -> String {
    let message = error.message.trim_end();
    let rpc_detail = error
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.key == "rpcMessage")
        .map(|diagnostic| diagnostic.value.trim())
        .filter(|detail| !detail.is_empty() && !message.contains(detail));
    match rpc_detail {
        Some(detail) if !message.is_empty() => format!("{}: {message}\n\n{detail}", error.code),
        Some(detail) => format!("{}: {detail}", error.code),
        None => format!("{}: {message}", error.code),
    }
}

fn management_locale_text_for(
    locale: ResolvedLocale,
    en: &'static str,
    zh_cn: &'static str,
    zh_tw: &'static str,
) -> &'static str {
    locale::text_for(locale, en, zh_cn, zh_tw)
}

/// Sidebar grouping: enabled agents first, then added-but-disabled, then
/// not-added catalog agents. Within a group the shared Agent ordering applies.
fn management_agent_group(agent: &AgentSnapshotEntry) -> u8 {
    if !agent.added {
        2
    } else if agent.enabled {
        0
    } else {
        1
    }
}

fn agent_install_url(agent: &AgentSnapshotEntry) -> Option<&str> {
    if let Some(install_url) = agent
        .params
        .get("installUrl")
        .and_then(serde_json::Value::as_str)
        .filter(|install_url| !install_url.trim().is_empty())
    {
        return Some(install_url);
    }

    let identity = format!(
        "{} {} {} {}",
        agent.id,
        agent.label,
        agent
            .command
            .as_ref()
            .map(|command| command.command.as_str())
            .unwrap_or_default(),
        agent.description.as_deref().unwrap_or_default(),
    )
    .to_ascii_lowercase();
    let compact = identity
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>();
    let tokens = identity
        .split(|character: char| !character.is_ascii_alphanumeric())
        .filter(|token| !token.is_empty())
        .collect::<Vec<_>>();
    let has_token = |candidates: &[&str]| {
        candidates
            .iter()
            .any(|candidate| tokens.contains(candidate))
    };

    if compact.contains("opencode") || compact.contains("openaiopencode") {
        Some("https://opencode.ai/docs/")
    } else if compact.contains("codebuddy") {
        Some("https://www.codebuddy.ai/cli")
    } else if compact.contains("githubcopilot") || has_token(&["copilot"]) {
        Some("https://github.com/features/copilot/cli")
    } else if has_token(&["qwen", "tongyi", "dashscope"]) || compact.contains("qwencode") {
        Some("https://qwen.ai/qwencode")
    } else if has_token(&["gemini"]) || compact.contains("geminicli") {
        Some("https://geminicli.com/")
    } else if has_token(&["goose"]) {
        Some("https://goose-docs.ai/docs/getting-started/installation")
    } else if has_token(&["jcode"]) {
        Some("https://jcode.sh")
    } else if has_token(&["qoder"]) {
        Some("https://qoder.com/zh/cli")
    } else if has_token(&["kiro"]) {
        Some("https://kiro.dev/cli/")
    } else if has_token(&["cline"]) {
        Some("https://cline.bot/cli")
    } else if has_token(&["auggie", "augment", "augmentcode"]) {
        Some("https://www.augmentcode.com/product/cli")
    } else if has_token(&["amp", "ampcode", "sourcegraph"]) {
        Some("https://ampcode.com/manual")
    } else if has_token(&["claude", "anthropic"]) || compact.contains("claudecode") {
        Some("https://code.claude.com/docs/quickstart")
    } else if has_token(&["codex", "openai", "chatgpt"]) {
        Some("https://developers.openai.com/codex/cli")
    } else {
        None
    }
}

fn mcp_import_selection_from_discovery(
    item: vibex_core::McpServerDiscovery,
) -> Option<vibex_core::McpServerImportSelection> {
    if item.status != vibex_core::ResourceDiscoveryStatus::Importable {
        return None;
    }
    let candidate = item.candidate?;
    let source_agent_id = item.source_agent_id;
    Some(vibex_core::McpServerImportSelection {
        discovery_id: item.discovery_id,
        enable_agent_ids: vec![source_agent_id.clone()],
        source_agent_id,
        candidate,
    })
}

fn skill_import_selection_from_discovery(
    item: vibex_core::SkillDiscovery,
) -> Option<vibex_core::SkillImportSelection> {
    if item.status != vibex_core::ResourceDiscoveryStatus::Importable {
        return None;
    }
    let source_agent_id = item.source_agent_id;
    Some(vibex_core::SkillImportSelection {
        discovery_id: item.discovery_id,
        enable_agent_ids: vec![source_agent_id.clone()],
        source_agent_id,
        source_path: item.source_path,
        display_name: item.display_name,
        command_name: item.command_name,
        description: item.description,
        content_preview: item.content_preview,
        body: item.body,
    })
}

fn updated_mcp_agent_matrix(
    mut matrix: Vec<vibex_core::McpServerAgentMatrix>,
    agent_id: AgentId,
    enabled: bool,
) -> Vec<vibex_core::McpServerAgentMatrix> {
    let updated_at_ms = unix_timestamp_ms();
    if let Some(entry) = matrix.iter_mut().find(|entry| entry.agent_id == agent_id) {
        entry.enabled = enabled;
        entry.updated_at_ms = updated_at_ms;
    } else {
        matrix.push(vibex_core::McpServerAgentMatrix {
            agent_id,
            enabled,
            source_kind: vibex_core::ResourceAgentMatrixSourceKind::Manual,
            updated_at_ms,
        });
    }
    matrix
}

/// Applies one answer to every Agent in an MCP server's audience.
fn updated_mcp_agent_matrix_all(
    mut matrix: Vec<vibex_core::McpServerAgentMatrix>,
    agent_ids: impl IntoIterator<Item = AgentId>,
    enabled: bool,
) -> Vec<vibex_core::McpServerAgentMatrix> {
    for agent_id in agent_ids {
        matrix = updated_mcp_agent_matrix(matrix, agent_id, enabled);
    }
    matrix
}

fn updated_skill_agent_matrix(
    mut matrix: Vec<vibex_core::SkillAgentMatrix>,
    agent_id: AgentId,
    enabled: bool,
) -> Vec<vibex_core::SkillAgentMatrix> {
    let updated_at_ms = unix_timestamp_ms();
    if let Some(entry) = matrix.iter_mut().find(|entry| entry.agent_id == agent_id) {
        entry.enabled = enabled;
        entry.updated_at_ms = updated_at_ms;
    } else {
        matrix.push(vibex_core::SkillAgentMatrix {
            agent_id,
            enabled,
            source_kind: vibex_core::ResourceAgentMatrixSourceKind::Manual,
            updated_at_ms,
        });
    }
    matrix
}

/// Applies one answer to every Agent in a Skill's audience.
fn updated_skill_agent_matrix_all(
    mut matrix: Vec<vibex_core::SkillAgentMatrix>,
    agent_ids: impl IntoIterator<Item = AgentId>,
    enabled: bool,
) -> Vec<vibex_core::SkillAgentMatrix> {
    for agent_id in agent_ids {
        matrix = updated_skill_agent_matrix(matrix, agent_id, enabled);
    }
    matrix
}

/// Parses one declared token limit from the Model editor.
///
/// An empty field is the "not declared" answer, never a zero: an undeclared
/// limit leaves the Agent's own default in place, while a zero window is not a
/// value any Agent could use. A rejected field is named by the caller, so the
/// error points at the input the user has to correct.
#[cfg(test)]
fn parse_declared_token_limit(value: &str) -> Result<Option<u32>, &'static str> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    match value.parse::<u32>() {
        Ok(tokens) if tokens > 0 => Ok(Some(tokens)),
        Ok(_) => Err("must be greater than zero"),
        Err(error) if matches!(error.kind(), IntErrorKind::PosOverflow) => {
            Err("is larger than a token limit can be")
        }
        Err(_) => Err("must be a whole number of tokens"),
    }
}

#[cfg(test)]
/// Parses the editor's two declared limits together.
///
/// Both fields are read before either is returned, so a rejected value leaves
/// the Model exactly as it was instead of half-applying an edit.
fn declared_token_limits(
    context_window: &str,
    max_output_tokens: &str,
) -> Result<(Option<u32>, Option<u32>), String> {
    let context = parse_declared_token_limit(context_window)
        .map_err(|reason| format!("agent_model_context_tokens_invalid: {reason}"))?;
    let output = parse_declared_token_limit(max_output_tokens)
        .map_err(|reason| format!("agent_model_output_tokens_invalid: {reason}"))?;
    Ok((context, output))
}

fn normalized_provider_models(
    models: &[vibex_core::ProviderConfiguredModel],
) -> Vec<vibex_core::ProviderConfiguredModel> {
    let mut normalized = Vec::new();
    for model in models {
        let id = model.id.trim();
        if id.is_empty()
            || normalized
                .iter()
                .any(|item: &vibex_core::ProviderConfiguredModel| item.id == id)
        {
            continue;
        }
        normalized.push(vibex_core::ProviderConfiguredModel {
            id: id.to_string(),
            display_name: model
                .display_name
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string),
            enabled: model.enabled,
            wire_api: model.wire_api,
            // Declared capabilities are user data: the editor is the only
            // place a thinking-depth table can come from, so saving must not
            // normalize it away.
            capabilities: model.capabilities.clone(),
        });
    }
    normalized
}

/// Replaces the draft catalogue while keeping the declared capabilities of
/// every Model that survives the refresh.
///
/// An Agent-owned catalogue answers which Models exist and which wire protocol
/// each speaks; it does not carry a thinking-depth table, so replacing the
/// draft wholesale would silently drop the user's declaration for a Model the
/// catalogue still advertises.
#[cfg(test)]
fn replace_provider_models_keeping_capabilities(
    current: &mut Vec<vibex_core::ProviderConfiguredModel>,
    incoming: Vec<vibex_core::ProviderConfiguredModel>,
) {
    let previous = std::mem::take(current);
    *current = incoming
        .into_iter()
        .map(|mut model| {
            if let Some(existing) = previous.iter().find(|existing| existing.id == model.id) {
                model.capabilities = existing.capabilities.clone();
            }
            model
        })
        .collect();
}

#[cfg(test)]
/// Adds newly discovered models without touching rows the user already has.
///
/// This is the AutoInclude contract: discovery may add a model, never
/// overwrite a capability, display name, or enabled flag the user set. A model
/// that disappears from the vendor list is left alone for the same reason.
fn merge_discovered_provider_models(
    existing: &[vibex_core::ModelProviderCatalogEntry],
    discovered: Vec<vibex_core::ModelProviderCatalogEntry>,
) -> Vec<vibex_core::ModelProviderCatalogEntry> {
    let mut merged = existing.to_vec();
    for model in discovered {
        if !merged.iter().any(|entry| entry.id == model.id) {
            merged.push(model);
        }
    }
    merged
}

#[cfg(test)]
fn merge_provider_models(
    current: &mut Vec<vibex_core::ProviderConfiguredModel>,
    incoming: Vec<vibex_core::ProviderConfiguredModel>,
) {
    let mut merged = normalized_provider_models(current);
    for model in normalized_provider_models(&incoming) {
        if let Some(existing) = merged.iter_mut().find(|existing| existing.id == model.id) {
            if existing.display_name.is_none() {
                existing.display_name = model.display_name;
            }
            if existing.wire_api.is_none() {
                existing.wire_api = model.wire_api;
            }
        } else {
            merged.push(model);
        }
    }
    *current = merged;
}

fn with_provider_option(
    mut options: vibex_core::ProviderOptions,
    key: &str,
    value: Option<String>,
) -> vibex_core::ProviderOptions {
    options.entries.retain(|entry| entry.key != key);
    if let Some(value) = value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
    {
        options.entries.push(vibex_core::ProviderBindingMetadata {
            key: key.to_string(),
            value,
        });
    }
    options
}

fn native_import_status_is_eligible(status: vibex_core::ProviderNativeImportItemStatus) -> bool {
    matches!(
        status,
        vibex_core::ProviderNativeImportItemStatus::Importable
            | vibex_core::ProviderNativeImportItemStatus::NeedsSecretSetup
            | vibex_core::ProviderNativeImportItemStatus::Partial
    )
}

fn provider_option_value<'a>(
    options: &'a vibex_core::ProviderOptions,
    key: &str,
) -> Option<&'a str> {
    options
        .entries
        .iter()
        .find(|entry| entry.key == key)
        .map(|entry| entry.value.trim())
        .filter(|value| !value.is_empty())
}

fn cc_switch_import_identity(options: &vibex_core::ProviderOptions) -> Option<String> {
    let db_path = provider_option_value(options, PROVIDER_OPTION_CC_SWITCH_DB_PATH)?;
    let provider_id = provider_option_value(options, PROVIDER_OPTION_CC_SWITCH_PROVIDER_ID)?;
    let app_type = provider_option_value(options, PROVIDER_OPTION_CC_SWITCH_APP_TYPE)?;
    Some(format!("{db_path}\0{provider_id}\0{app_type}"))
}

/// The preview items worth importing for one Agent, whatever their source.
///
/// Two filters, both about not lying to the reader: an item that is already
/// present is dropped, and an item whose status says it cannot be imported is
/// dropped. The identity check is the CC Switch one, because that is the only
/// source that reports a stable upstream identity across previews; a Codex or
/// Claude file that is imported twice produces two records the reader can
/// delete, which is better than silently skipping a file they just edited.
///
/// `existing_profiles` is the whole list, not one Agent's: a record imported
/// from another Agent's page already exists, and the list is where the duplicate
/// would show up.
fn pending_native_import_item_ids(
    preview: &vibex_core::ProviderNativeImportPreview,
    existing_profiles: &[vibex_core::ProviderProfile],
    target_agent_id: &AgentId,
) -> Vec<vibex_core::RequestId> {
    let imported_identities = existing_profiles
        .iter()
        .filter_map(|profile| cc_switch_import_identity(&profile.provider_options))
        .collect::<HashSet<_>>();
    let mut seen_item_ids = HashSet::new();
    preview
        .items
        .iter()
        .filter(|item| item.agent_id.as_ref() == Some(target_agent_id))
        .filter(|item| native_import_status_is_eligible(item.status))
        .filter(|item| {
            cc_switch_import_identity(&item.provider_options)
                .is_none_or(|identity| !imported_identities.contains(&identity))
        })
        .filter(|item| seen_item_ids.insert(item.import_item_id.as_str().to_string()))
        .map(|item| item.import_item_id.clone())
        .collect()
}

/// The sources the list-level Import reads.
fn native_import_sources() -> Vec<vibex_core::ProviderNativeImportSource> {
    vec![
        vibex_core::ProviderNativeImportSource::Codex,
        vibex_core::ProviderNativeImportSource::Claude,
        vibex_core::ProviderNativeImportSource::CcSwitch,
    ]
}

/// The preview's importable items across every import-capable Agent.
///
/// One pass per target Agent through [`pending_native_import_item_ids`], then a
/// set over the item ids so a preview that reports the same configuration
/// through two Agents lists it once.
fn pending_native_import_items(
    preview: &vibex_core::ProviderNativeImportPreview,
    existing_profiles: &[vibex_core::ProviderProfile],
    targets: &[AgentId],
) -> Vec<String> {
    let mut seen_item_ids = HashSet::new();
    targets
        .iter()
        .flat_map(|agent_id| pending_native_import_item_ids(preview, existing_profiles, agent_id))
        .map(|id| id.as_str().to_string())
        .filter(|id| seen_item_ids.insert(id.clone()))
        .collect()
}

/// One import source's name in the reader's language.
fn native_import_source_label(source: vibex_core::ProviderNativeImportSource) -> &'static str {
    match source {
        vibex_core::ProviderNativeImportSource::Codex => "Codex",
        vibex_core::ProviderNativeImportSource::Claude => "Claude",
        vibex_core::ProviderNativeImportSource::CcSwitch => "CC Switch",
    }
}

/// Whether a credential actually has a Secret behind it.
///
/// A placeholder is a Key record with a kind and a lookup key but no value, so
/// the setup state — not the presence of the record — is what decides whether
/// the row can promise a value.
fn provider_credential_has_value(
    credential: &vibex_core::ModelProviderCredentialReference,
) -> bool {
    credential
        .credential
        .secret_reference()
        .is_some_and(|reference| {
            reference.setup_state == vibex_core::ProviderSecretSetupState::Available
        })
}

/// Whether a credential's Secret is one this runtime can read back.
fn provider_credential_can_reveal(
    credential: &vibex_core::ModelProviderCredentialReference,
) -> bool {
    provider_credential_has_value(credential)
        && credential
            .credential
            .secret_reference()
            .is_some_and(|reference| {
                matches!(
                    reference.backend,
                    vibex_core::ProviderSecretBackend::OsKeychain
                        | vibex_core::ProviderSecretBackend::HostFile
                )
            })
}

/// Whether importing this item carries its Key along with the settings.
///
/// CC Switch keeps the Key inside its own database, so the import copies it
/// into Vibex's secret store and the new Provider starts working. Every other
/// source only ever contributes a placeholder, because the value is either not
/// in the file or not something Vibex may copy. The two cases share the
/// `NeedsSecretSetup` status, which is why the row has to ask this question
/// before it warns about a missing Key.
fn native_import_moves_its_secret(item: &vibex_core::ProviderNativeImportItem) -> bool {
    provider_option_value(&item.provider_options, PROVIDER_OPTION_NATIVE_SOURCE)
        == Some("cc-switch")
}

/// A configuration address as the narrow picker can show it.
///
/// The full URL stays in the row's accessible name through the record's own
/// label; here the origin and path are enough to tell two relays apart, and a
/// long query string would otherwise truncate the part that differs.
fn compact_native_import_url(base_url: &str) -> String {
    let trimmed = base_url.trim();
    let without_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or(trimmed);
    let without_query = without_scheme
        .split(['?', '#'])
        .next()
        .unwrap_or(without_scheme);
    without_query.trim_end_matches('/').to_string()
}

/// What an import item's status means for the reader, or `None` when it is
/// simply importable.
///
/// The copy names what happens to the Key, because that is the only thing the
/// statuses disagree about: one source carries its Key across, another leaves
/// an empty placeholder behind, and a third file has no Key at all.
fn native_import_item_status_note(
    item: &vibex_core::ProviderNativeImportItem,
) -> Option<&'static str> {
    match item.status {
        vibex_core::ProviderNativeImportItemStatus::Importable => None,
        vibex_core::ProviderNativeImportItemStatus::NeedsSecretSetup => {
            if native_import_moves_its_secret(item) {
                Some(management_locale_text(
                    "Key moves with the import",
                    "Key 会随导入一起迁移",
                    "Key 會隨匯入一起遷移",
                ))
            } else {
                Some(management_locale_text(
                    "Key value must be added after import",
                    "导入后需要填写 Key 值",
                    "匯入後需要填寫 Key 值",
                ))
            }
        }
        vibex_core::ProviderNativeImportItemStatus::Partial => Some(management_locale_text(
            "The file has no Key; only its configuration imports",
            "文件不含 Key，仅导入配置",
            "檔案不含 Key，僅匯入設定",
        )),
        vibex_core::ProviderNativeImportItemStatus::BlockedByParseError => Some(
            management_locale_text("Cannot be read", "无法读取", "無法讀取"),
        ),
    }
}

/// Why a scoped import listed nothing for its Agent.
///
/// A single `provider_native_import_no_candidate` covered four unrelated
/// situations, so the UI could only say "operation failed". Most of them are
/// ordinary states rather than failures — CC Switch is not installed, has no
/// record for this Agent, or has nothing left to import — and the reader needs
/// that sentence, not an error code. Only candidates that exist but cannot be
/// parsed are a real failure.
enum NativeImportEmptyReason {
    /// Nothing to import; reported as an informational notice.
    Notice { message: String },
    /// Candidates exist, but none of them can be imported.
    Failure { message: String },
}

impl NativeImportEmptyReason {
    /// The sentence to put in the notice area when the picker has no rows.
    fn into_notice_or_error(self) -> String {
        match self {
            Self::Notice { message } | Self::Failure { message } => message,
        }
    }
}

fn native_import_empty_reason(
    preview: &vibex_core::ProviderNativeImportPreview,
    target_agent_id: &AgentId,
    locale: ResolvedLocale,
) -> NativeImportEmptyReason {
    let label = vibex_core::builtin_agent_definitions()
        .into_iter()
        .find(|definition| &definition.id == target_agent_id)
        .map(|definition| definition.label)
        .unwrap_or_else(|| target_agent_id.as_str().to_string());
    let cc_switch_items = preview
        .items
        .iter()
        .filter(|item| item.agent_id.as_ref() == Some(target_agent_id))
        .filter(|item| {
            item.source == vibex_core::ProviderNativeImportSource::CcSwitch
                || provider_option_value(&item.provider_options, PROVIDER_OPTION_NATIVE_SOURCE)
                    == Some("cc-switch")
        })
        .collect::<Vec<_>>();

    if cc_switch_items.is_empty() {
        if preview
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "provider_native_import_cc_switch_missing")
        {
            return NativeImportEmptyReason::Notice {
                message: match locale {
                    ResolvedLocale::En => {
                        "The CC Switch provider database was not found".to_string()
                    }
                    ResolvedLocale::ZhCn => "未找到 CC Switch 数据库，无法导入配置".to_string(),
                    ResolvedLocale::ZhTw => "未找到 CC Switch 資料庫，無法匯入設定".to_string(),
                    _ => "The CC Switch provider database was not found".to_string(),
                },
            };
        }
        return NativeImportEmptyReason::Notice {
            message: match locale {
                ResolvedLocale::En => {
                    format!("CC Switch has no provider configuration for {label}")
                }
                ResolvedLocale::ZhCn => format!("CC Switch 中没有 {label} 的供应商配置"),
                ResolvedLocale::ZhTw => format!("CC Switch 中沒有 {label} 的供應商設定"),
                _ => {
                    format!("CC Switch has no provider configuration for {label}")
                }
            },
        };
    }

    if cc_switch_items
        .iter()
        .any(|item| native_import_status_is_eligible(item.status))
    {
        return NativeImportEmptyReason::Notice {
            message: match locale {
                ResolvedLocale::En => {
                    format!("Every {label} provider in CC Switch is already imported")
                }
                ResolvedLocale::ZhCn => format!("{label} 的 CC Switch 供应商配置已全部导入"),
                ResolvedLocale::ZhTw => format!("{label} 的 CC Switch 供應商設定已全部匯入"),
                _ => {
                    format!("Every {label} provider in CC Switch is already imported")
                }
            },
        };
    }

    NativeImportEmptyReason::Failure {
        message: match locale {
            ResolvedLocale::En => {
                format!("Every {label} provider in CC Switch is blocked by a parse error")
            }
            ResolvedLocale::ZhCn => {
                format!("{label} 在 CC Switch 中的供应商配置存在解析错误，无法导入")
            }
            ResolvedLocale::ZhTw => {
                format!("{label} 在 CC Switch 中的供應商設定存在解析錯誤，無法匯入")
            }
            _ => {
                format!("Every {label} provider in CC Switch is blocked by a parse error")
            }
        },
    }
}

fn management_status_badge(label: String, _cx: &App) -> AnyElement {
    Tag::color(ColorName::Neutral)
        .xsmall()
        .child(label)
        .into_any_element()
}

/// Replaces one Prompt in place, or appends the new one.
///
/// The authority returns the record a mutation wrote, so the list can show it
/// before the next snapshot read reaches the view.
fn upsert_prompt(prompts: &mut Vec<vibex_core::Prompt>, prompt: &vibex_core::Prompt) {
    if let Some(existing) = prompts.iter_mut().find(|existing| existing.id == prompt.id) {
        *existing = prompt.clone();
    } else {
        prompts.push(prompt.clone());
    }
}

/// Replaces one shared Provider in place, or appends the new one.
fn upsert_shared_provider(
    providers: &mut Vec<vibex_core::ModelProviderProfile>,
    provider: vibex_core::ModelProviderProfile,
) {
    if let Some(existing) = providers
        .iter_mut()
        .find(|existing| existing.id == provider.id)
    {
        *existing = provider;
    } else {
        providers.push(provider);
    }
}

/// Groups shared Provider Profiles by identity and resolves the Agents that
/// bind each one.
///
/// Applies the bind/unbind rows that are still waiting for a snapshot.
///
/// The page paints the pill the click targets before the write returns. A real
/// binding always wins on the next snapshot, and the pending sets are pruned
/// there; until then this is the only thing that makes the two outside layers
/// agree.
fn apply_pending_provider_bindings(
    rows: &mut [SharedProviderRow],
    pending_binds: &BTreeMap<(String, String), vibex_core::ProviderProfileId>,
    pending_unbinds: &BTreeSet<(String, String)>,
) {
    for (provider_id, agent_id) in pending_unbinds {
        if let Some(row) = rows
            .iter_mut()
            .find(|row| row.profile.id.as_str() == provider_id)
        {
            row.agents.remove(agent_id);
        }
    }
    for (provider_id, agent_id) in pending_binds.keys() {
        if let Some(row) = rows
            .iter_mut()
            .find(|row| row.profile.id.as_str() == provider_id)
        {
            row.agents.insert(agent_id.clone());
        }
    }
}

/// A Profile appears once regardless of how many bindings reference it, which
/// is the property the Agent-scoped list lacked: it filtered by `agent_id`, so
/// one upstream showed up once per Agent.
fn shared_provider_rows(
    profiles: &[vibex_core::ModelProviderProfile],
    bindings: &[vibex_core::AgentModelProviderBinding],
) -> Vec<SharedProviderRow> {
    let mut rows = profiles
        .iter()
        .filter(|profile| profile.deleted_at_ms.is_none())
        .map(|profile| {
            let agents = bindings
                .iter()
                .filter(|binding| {
                    binding.model_provider_profile_id.as_ref() == Some(&profile.id)
                        && binding.deleted_at_ms.is_none()
                })
                .map(|binding| binding.agent_id.as_str().to_string())
                .collect::<BTreeSet<_>>();
            SharedProviderRow {
                profile: profile.clone(),
                agents,
            }
        })
        .collect::<Vec<_>>();
    rows.sort_by(|left, right| {
        left.profile
            .display_name
            .to_lowercase()
            .cmp(&right.profile.display_name.to_lowercase())
            .then(left.profile.id.as_str().cmp(right.profile.id.as_str()))
    });
    rows
}

/// The legacy Provider ids one Agent's bindings point at.
///
/// The Agent page used to derive its Provider rows by filtering the legacy
/// Profile list on `agent_id`. That is the shape the binding replaced: the same
/// upstream bound to three Agents is three legacy Profiles, and a binding is
/// what says which of them this Agent actually selected.
///
/// The ids rather than the records are returned because the page renders the
/// display-safe projection, which carries no Provider options or Secrets. The
/// binding decides *which* rows appear; the legacy id stays the handle every
/// control on the card addresses.
///
/// A binding whose legacy Profile is missing is skipped rather than
/// synthesised: a Profile the authority does not list is one this client cannot
/// edit, and a row that cannot be opened is a dead end.
fn agent_bound_profile_ids(
    agent_id: &vibex_core::AgentId,
    bindings: &[vibex_core::AgentModelProviderBinding],
) -> BTreeSet<String> {
    bindings
        .iter()
        .filter(|binding| binding.deleted_at_ms.is_none() && &binding.agent_id == agent_id)
        .filter_map(|binding| binding.legacy_provider_profile_id.as_ref())
        .map(|profile_id| profile_id.as_str().to_string())
        .collect()
}

/// Whether this Agent already sends through the shared Provider.
///
/// A binding names the shared record as well as the legacy per-Agent profile,
/// and a Provider created by the current flow has only the shared id: the
/// legacy profile is minted later, or never. Asking only for the legacy id
/// therefore missed every record this app created, so an Agent could add the
/// same Provider again and again.
fn agent_uses_shared_provider(
    agent_id: &vibex_core::AgentId,
    profile: &vibex_core::ModelProviderProfile,
    bindings: &[vibex_core::AgentModelProviderBinding],
) -> bool {
    bindings.iter().any(|binding| {
        if binding.deleted_at_ms.is_some() || &binding.agent_id != agent_id {
            return false;
        }
        binding.model_provider_profile_id.as_ref() == Some(&profile.id)
            || match (
                binding.legacy_provider_profile_id.as_ref(),
                profile.legacy_provider_profile_id.as_ref(),
            ) {
                (Some(bound), Some(own)) => bound == own,
                _ => false,
            }
    })
}

/// Why a Key did not serve a reply, in words.
///
/// The stored kind is an enum id; a reader gets the human phrase. Nothing here
/// names a raw id like `failQuota`, because the detail view exists to explain a
/// decision to the person who paid for the Key.
fn gateway_failure_text(
    kind: vibex_core::GatewayFailureKind,
    locale: ResolvedLocale,
) -> &'static str {
    use vibex_core::GatewayFailureKind as Kind;
    match kind {
        Kind::Credit => management_locale_text_for(locale, "out of credit", "余额不足", "餘額不足"),
        Kind::Quota => management_locale_text_for(locale, "out of quota", "额度用尽", "額度用盡"),
        Kind::Rate => management_locale_text_for(locale, "rate limited", "被限流", "被限流"),
        Kind::Auth => management_locale_text_for(locale, "key rejected", "Key 失效", "Key 失效"),
        Kind::Proxy => {
            management_locale_text_for(locale, "proxy refused it", "代理不可用", "代理不可用")
        }
        Kind::Upstream => {
            management_locale_text_for(locale, "upstream unreachable", "无法连接", "無法連線")
        }
        Kind::Other => management_locale_text_for(locale, "unavailable", "暂不可用", "暫不可用"),
    }
}

/// The gateway's own failure code for a request that produced no reply.
///
/// A failed row used to read as a bare "failed" with nothing to look up. The
/// code is what a reader can act on: `model_gateway_translation_failed` names
/// the gateway, `model_gateway_protocol_mismatch` names the endpoint's protocol
/// setting. Only a failed row has one — a successful request's trace is about
/// the route it walked, not about an error.
fn gateway_request_error_code(request: &vibex_core::GatewayRequestSummary) -> Option<String> {
    if matches!(request.outcome, vibex_core::GatewayRequestOutcome::Ok) {
        return None;
    }
    request
        .route
        .as_ref()
        .and_then(|route| route.error_code.clone())
}

/// Points a Provider's default model at an enabled model again after the
/// one it named was turned off or removed.
fn repair_shared_default_model(profile: &mut vibex_core::ModelProviderProfile) {
    if profile.default_model_id.as_ref().is_none_or(|default| {
        !profile
            .configured_models
            .iter()
            .any(|model| model.enabled && &model.id == default)
    }) {
        profile.default_model_id = profile
            .configured_models
            .iter()
            .find(|model| model.enabled)
            .map(|model| model.id.clone());
    }
}

/// The most in-flight requests the ledger keeps, matching the gateway's own
/// bound so a client never holds a request the gateway has already dropped.
const DESKTOP_MAX_INFLIGHT: usize = 8;

/// The Providers page's selection id for its pinned gateway row.
///
/// Provider ids carry the `model_provider_` prefix, so a bare `gateway` can
/// never collide with one.
const GATEWAY_ROW_ID: &str = "gateway";

/// One row of the global Providers page.
#[derive(Clone)]
struct SharedProviderRow {
    profile: vibex_core::ModelProviderProfile,
    /// The Agents that bind this Provider.
    agents: BTreeSet<String>,
}

/// The two records the global Providers page owns.
///
/// A group is not a Provider: it composes several of them and is served by the
/// gateway. Both still answer "what model source exists", so they share one
/// page and one left column instead of becoming two navigation items.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProviderSidebarTab {
    Providers,
    RouteGroups,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ProviderPresetCategory {
    Vendor,
    Relay,
    Local,
    /// Templates built from the user's own saved Providers.
    ///
    /// It sits last because it is the shortest list and the one a reader
    /// arrives at after the library has answered "which vendor is this"; a
    /// template is a copy of something the reader already made.
    UserDefined,
}

impl ProviderPresetCategory {
    const ALL: [Self; 4] = [Self::Vendor, Self::Relay, Self::Local, Self::UserDefined];

    /// The value this category stores in a Provider's metadata.
    fn metadata_value(self) -> &'static str {
        match self {
            Self::Vendor => "vendor",
            Self::Relay => "relay",
            Self::Local => "local",
            Self::UserDefined => "user",
        }
    }

    #[cfg(test)]
    fn label(self) -> &'static str {
        match self {
            Self::Vendor => management_locale_text("Vendors", "供应商", "供應商"),
            Self::Relay => management_locale_text("Relays", "中转", "中轉"),
            Self::Local => management_locale_text("Local", "本机", "本機"),
            Self::UserDefined => management_locale_text("User-defined", "用户自定义", "使用者自訂"),
        }
    }

    #[cfg(test)]
    /// The mark a category's heading carries, beside its name.
    fn icon(self) -> &'static str {
        match self {
            // A vendor is a company; two boxes read as the organisations a
            // Provider list is made of.
            Self::Vendor => "icons/vibex/boxes.svg",
            // A relay forwards one address to another.
            Self::Relay => "icons/vibex/git-branch.svg",
            // A local server is hardware in front of the reader.
            Self::Local => "icons/vibex/server.svg",
            // A template is the reader's own record, not a published one.
            Self::UserDefined => "icons/vibex/pencil.svg",
        }
    }
}

#[cfg(test)]
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProviderSort {
    Name,
    RecentlyUpdated,
    MostAgents,
    Health,
}

#[cfg(test)]
#[allow(dead_code)]
impl ProviderSort {
    const ALL: [Self; 4] = [
        Self::Name,
        Self::RecentlyUpdated,
        Self::MostAgents,
        Self::Health,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Name => management_locale_text("Name", "名称", "名稱"),
            Self::RecentlyUpdated => management_locale_text("Updated", "最近更新", "最近更新"),
            Self::MostAgents => management_locale_text("Agents", "Agent 数", "Agent 數"),
            Self::Health => management_locale_text("Health", "健康", "健康"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GatewayRequestRange {
    Live,
    Day(chrono::NaiveDate),
}

fn gateway_request_days(today: chrono::NaiveDate) -> Vec<chrono::NaiveDate> {
    (0..7)
        .filter_map(|offset| today.checked_sub_days(chrono::Days::new(offset)))
        .collect()
}

/// The local half-open `[start, end)` bounds for one calendar day.
///
/// A few time zones skip midnight at a daylight-saving transition. In that
/// case the first valid local minute is the start of the day.
fn gateway_local_day_bounds(day: chrono::NaiveDate) -> Option<(i64, i64)> {
    use chrono::TimeZone as _;

    let midnight = day.and_hms_opt(0, 0, 0)?;
    let start = (0..=180).find_map(|minute| {
        chrono::Local
            .from_local_datetime(&(midnight + chrono::Duration::minutes(minute)))
            .earliest()
    })?;
    let next_midnight = day
        .checked_add_days(chrono::Days::new(1))?
        .and_hms_opt(0, 0, 0)?;
    let end = (0..=180).find_map(|minute| {
        chrono::Local
            .from_local_datetime(&(next_midnight + chrono::Duration::minutes(minute)))
            .earliest()
    })?;
    (end > start).then(|| (start.timestamp_millis(), end.timestamp_millis()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GatewayDetailTab {
    Overview,
    Routing,
    Keys,
    Advanced,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RouteGroupDetailTab {
    Overview,
    Members,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrafficRange {
    Hour,
    Day,
    Week,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum UnbindModelSource {
    Provider(vibex_core::ProviderProfileId),
    Route(vibex_core::ModelRouteId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProviderDetailTab {
    Overview,
    Models,
    Keys,
    Advanced,
}

#[cfg(test)]
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProviderListFilter {
    All,
    Enabled,
    Disabled,
    NeedsKey,
    Warning,
    Shared,
}

#[cfg(test)]
#[allow(dead_code)]
impl ProviderListFilter {
    const ALL: [Self; 6] = [
        Self::All,
        Self::Enabled,
        Self::Disabled,
        Self::NeedsKey,
        Self::Warning,
        Self::Shared,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::All => management_locale_text("All", "全部", "全部"),
            Self::Enabled => management_locale_text("Enabled", "已启用", "已啟用"),
            Self::Disabled => management_locale_text("Disabled", "已停用", "已停用"),
            Self::NeedsKey => management_locale_text("Needs key", "缺 Key", "缺 Key"),
            Self::Warning => management_locale_text("Needs attention", "需关注", "需關注"),
            Self::Shared => management_locale_text("Shared", "共享", "共用"),
        }
    }
}

/// One row of the global route-group list.
#[derive(Clone)]
struct SharedRouteGroupRow {
    route: vibex_core::ModelRoute,
    /// The Agents that reference this group.
    #[cfg_attr(not(test), allow(dead_code))]
    agents: BTreeSet<String>,
}

/// The live route groups the Providers page lists, each with its users.
///
/// A group composes `(Provider, model)` pairs behind one Agent-facing model
/// id. A materialised `Direct` route is a Provider projection rather than a
/// group, so listing it here would put a row on this page that the page cannot
/// compose or edit.
fn shared_route_group_rows(
    routes: &[vibex_core::ModelRoute],
    bindings: &[vibex_core::AgentModelRouteBinding],
) -> Vec<SharedRouteGroupRow> {
    let mut rows = routes
        .iter()
        .filter(|route| route.deleted_at_ms.is_none())
        .filter(|route| route.kind.via_gateway())
        .map(|route| {
            let agents = bindings
                .iter()
                .filter(|binding| {
                    binding.model_route_id == route.id && binding.deleted_at_ms.is_none()
                })
                .map(|binding| binding.agent_id.as_str().to_string())
                .collect::<BTreeSet<_>>();
            SharedRouteGroupRow {
                route: route.clone(),
                agents,
            }
        })
        .collect::<Vec<_>>();
    rows.sort_by(|left, right| {
        left.route
            .display_name
            .to_lowercase()
            .cmp(&right.route.display_name.to_lowercase())
            .then(left.route.id.as_str().cmp(right.route.id.as_str()))
    });
    rows
}

#[cfg(test)]
/// A cooldown's remaining time, in the shape the rest of the app uses.
fn gateway_cooldown_label(until_ms: Option<i64>) -> String {
    let cooling = management_locale_text("Cooling down", "冷却中", "冷卻中");
    let Some(until_ms) = until_ms else {
        return cooling.to_string();
    };
    let remaining_ms = until_ms.saturating_sub(vibex_core::unix_timestamp_ms());
    if remaining_ms <= 0 {
        return cooling.to_string();
    }
    let minutes = remaining_ms.saturating_add(59_999) / 60_000;
    if minutes < 60 {
        format!(
            "{cooling} · {minutes}{}",
            management_locale_text("m", " 分钟", " 分鐘")
        )
    } else {
        let hours = minutes / 60;
        format!(
            "{cooling} · {hours}{}",
            management_locale_text("h", " 小时", " 小時")
        )
    }
}

#[cfg(test)]
fn gateway_token_window_label_for(
    locale: ResolvedLocale,
    window: vibex_core::GatewayTokenWindow,
) -> &'static str {
    match window {
        vibex_core::GatewayTokenWindow::Day => {
            management_locale_text_for(locale, "day", "天", "天")
        }
        vibex_core::GatewayTokenWindow::Week => {
            management_locale_text_for(locale, "week", "周", "週")
        }
        vibex_core::GatewayTokenWindow::Month => {
            management_locale_text_for(locale, "month", "月", "月")
        }
    }
}

#[cfg(test)]
/// A token count with thousands separators.
///
/// A seven-digit ceiling is unreadable as `20000000`; grouping is what makes
/// the number confirmable at a glance.
fn gateway_token_count(tokens: u64) -> String {
    let digits = tokens.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

/// Reads the token ceiling draft.
///
/// Grouping separators are accepted because that is how the current limit is
/// displayed; removing them before parsing means "1,000,000" round-trips.
/// An empty field is an error here rather than "unlimited": the field only
/// exists next to a window, and removing the ceiling has its own control.
fn parse_gateway_token_limit(
    value: &str,
    window: vibex_core::GatewayTokenWindow,
) -> Result<vibex_core::GatewayTokenLimit, &'static str> {
    let value = value
        .chars()
        .filter(|character| !matches!(character, '_' | ',' | ' '))
        .collect::<String>();
    if value.is_empty() {
        return Err("enter a token count");
    }
    let tokens = value
        .parse::<u64>()
        .map_err(|_| "must be a whole number of tokens")?;
    let limit = vibex_core::GatewayTokenLimit { window, tokens };
    limit.validate().map_err(|_| "must be greater than zero")?;
    Ok(limit)
}

#[cfg(test)]
/// One line describing why the gateway is or is not serving.
fn gateway_runtime_text(state: &vibex_core::ModelGatewayRuntimeState) -> String {
    if let Some(notice) = state.notice.as_deref() {
        return notice.to_string();
    }
    match state.base_url() {
        Some(url) => format!(
            "{} {}",
            management_locale_text("Listening on", "正在监听", "正在監聽"),
            url
        ),
        None => management_locale_text(
            "The gateway is not serving requests; route groups cannot be used.",
            "网关当前未提供服务，路由组无法使用。",
            "閘道目前未提供服務，路由組無法使用。",
        )
        .to_string(),
    }
}

/// Reads the gateway's display-name draft.
///
/// Trimmed, because a name of spaces is empty; length is counted in characters
/// so a CJK name is measured the way the authority measures it.
/// The name a Gateway row shows.
///
/// The stored default is English so the database and the runtime do not depend
/// on the UI locale. The surface still translates that default: a Chinese
/// reader sees `Vibex 网关`, and a name the user typed is shown as typed.
fn gateway_display_name(settings: &vibex_core::ModelGatewaySettings) -> String {
    let default_name = vibex_core::ModelGatewaySettings::default().display_name;
    if settings.display_name == default_name {
        management_locale_text("Vibex Gateway", "Vibex 网关", "Vibex 閘道").to_string()
    } else {
        settings.display_name.clone()
    }
}

fn parse_gateway_display_name(value: &str) -> Result<String, &'static str> {
    let name = value.trim();
    if name.is_empty() {
        return Err("enter a name");
    }
    if name.chars().count() > vibex_core::ModelGatewaySettings::MAX_DISPLAY_NAME_LEN {
        return Err("the name is too long");
    }
    Ok(name.to_string())
}

/// The soonest future cooldown deadline across every upstream Key.
fn next_gateway_cooldown_expiry(
    snapshot: &vibex_core::GatewaySnapshot,
    now_ms: i64,
) -> Option<i64> {
    snapshot
        .upstreams
        .iter()
        .flat_map(|upstream| upstream.keys.iter())
        .filter_map(|key| match key.state {
            vibex_core::GatewayKeyState::Cooling { until_ms, .. } => until_ms,
            _ => None,
        })
        .filter(|until| *until > now_ms)
        .min()
}

/// One protocol direction the gateway may translate into.
///
/// These are switches rather than a free-form policy: a direction is either
/// allowed or refused, and refusing is the safe answer when a deployment is
/// known not to need it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GatewayTranslation {
    ChatCompletions,
    Responses,
    AnthropicMessages,
    Gemini,
}

impl GatewayTranslation {
    #[cfg(test)]
    const ALL: [Self; 4] = [
        Self::ChatCompletions,
        Self::Responses,
        Self::AnthropicMessages,
        Self::Gemini,
    ];

    #[cfg(test)]
    fn allowed(self, policy: &vibex_core::GatewayTranslatePolicy) -> bool {
        match self {
            Self::ChatCompletions => policy.openai_chat_completions,
            Self::Responses => policy.openai_responses,
            Self::AnthropicMessages => policy.anthropic_messages,
            Self::Gemini => policy.google_generative_ai,
        }
    }

    fn set(self, policy: &mut vibex_core::GatewayTranslatePolicy, allowed: bool) {
        match self {
            Self::ChatCompletions => policy.openai_chat_completions = allowed,
            Self::Responses => policy.openai_responses = allowed,
            Self::AnthropicMessages => policy.anthropic_messages = allowed,
            Self::Gemini => policy.google_generative_ai = allowed,
        }
    }
}

/// The key a revealed Key value is stored under.
fn provider_key_row_key(
    profile_id: &vibex_core::ModelProviderProfileId,
    credential_id: &vibex_core::RequestId,
) -> String {
    format!("{}:{}", profile_id.as_str(), credential_id.as_str())
}

/// The credential state as interface language.
///
#[cfg(test)]
/// Whether releasing the suggestion drawer's seam should dismiss it.
///
/// The threshold sits above the minimum height so a deliberate drag to the
/// bottom reads as "close", while the smallest usable panel still opens with
/// its header and one row visible.
fn management_route_group_suggestions_should_close(height: f32) -> bool {
    height <= MANAGEMENT_ROUTE_GROUP_SUGGESTIONS_CLOSE_THRESHOLD
}

/// What a market grid can be narrowed to, in filter order.
///
/// The filter names the consequence rather than the protocol, so `http` and
/// `sse` share one answer: from a user's side both are a remote service, and
/// two chips with the same label would be a worse filter than one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MarketTransportFilter {
    Local,
    Remote,
}

impl MarketTransportFilter {
    /// The wire form the runtime filters the index by.
    ///
    /// The filter is applied there rather than here because the view only ever
    /// holds one page: filtering after the page was cut would leave holes in
    /// the list and a count that does not match what is on screen.
    fn request_filter(self) -> vibex_core::McpMarketTransportFilter {
        match self {
            Self::Local => vibex_core::McpMarketTransportFilter::Local,
            Self::Remote => vibex_core::McpMarketTransportFilter::Remote,
        }
    }
}

/// The date part of an RFC3339 timestamp, which is all a card needs.
///
/// The registry publishes timestamps with sub-second precision and a `Z`; a
/// market card only wants to say roughly how current an entry is, so anything
/// that is not plainly `YYYY-MM-DD` is dropped rather than shown raw.
#[cfg(test)]
fn market_timestamp_date(timestamp: &str) -> Option<String> {
    let date = timestamp.trim().get(..10)?;
    let bytes = date.as_bytes();
    let shaped = bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(index, byte)| matches!(index, 4 | 7) || byte.is_ascii_digit());
    shaped.then(|| date.to_string())
}

/// The publisher and freshness line under an entry's name.
///
/// A registry name is reverse-DNS, so its first segment is the publisher, and
/// the registry's own `updatedAt` says whether the entry is maintained. Both
/// were being thrown away, which is most of why the cards read as bare.
#[cfg(test)]
fn market_entry_publisher_line(entry: &vibex_core::McpMarketEntry) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(author) = entry
        .author
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        parts.push(author.to_string());
    }
    if let Some(updated) = entry.updated_at.as_deref().and_then(market_timestamp_date) {
        parts.push(format!(
            "{} {updated}",
            management_locale_text("Updated", "更新于", "更新於")
        ));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// What the install form is going to ask for, said before the form does.
///
/// An entry with required credentials should not look like a one-click install
/// until the user is already in the form.
#[cfg(test)]
fn market_entry_env_summary(entry: &vibex_core::McpMarketEntry) -> Option<String> {
    let total = entry.env.len();
    if total == 0 {
        return None;
    }
    let required = entry
        .env
        .iter()
        .filter(|variable| variable.required)
        .count();
    Some(match (locale::current_locale(), required) {
        (ResolvedLocale::ZhCn, 0) => format!("{total} 个可选变量"),
        (ResolvedLocale::ZhCn, required) => format!("{total} 个变量，其中 {required} 个必填"),
        (ResolvedLocale::ZhTw, 0) => format!("{total} 個選用變數"),
        (ResolvedLocale::ZhTw, required) => format!("{total} 個變數，其中 {required} 個必填"),
        (ResolvedLocale::En, 0) => format!("{total} optional variables"),
        (ResolvedLocale::En, required) => format!("{required} of {total} variables required"),
        (_, 0) => format!("{total} optional variables"),
        (_, required) => format!("{required} of {total} variables required"),
    })
}

/// The one state a market card calls out, or `None` for a healthy entry.
///
/// The registry publishes several independent facts about an entry and the
/// card used to print all of them, which made every result look equally
/// urgent. Only a fact the user has to act on earns a tag, and only one of
/// them: the lifecycle a publisher declared outranks the local install,
/// because a deprecated server is exactly the case where "you already have
/// this" is the less important half of the sentence.
#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
enum MarketEntryState {
    Removed,
    Deprecated,
    Installed,
}

#[cfg(test)]
impl MarketEntryState {
    fn label(&self) -> &'static str {
        match self {
            Self::Removed => management_locale_text("Removed", "已下架", "已下架"),
            Self::Deprecated => management_locale_text("Deprecated", "已弃用", "已棄用"),
            Self::Installed => management_locale_text("Installed", "已安装", "已安裝"),
        }
    }
}

/// Classify an entry into the single state its card shows.
#[cfg(test)]
fn market_entry_state(
    entry: &vibex_core::McpMarketEntry,
    installed: bool,
) -> Option<MarketEntryState> {
    match entry
        .status
        .as_deref()
        .map(str::trim)
        .filter(|status| !status.is_empty() && *status != "active")
    {
        Some(status) if status.eq_ignore_ascii_case("deleted") => {
            return Some(MarketEntryState::Removed);
        }
        Some(_) => return Some(MarketEntryState::Deprecated),
        None => {}
    }
    installed.then_some(MarketEntryState::Installed)
}

/// The quiet facts about an entry, gathered into one line.
///
/// What published the launcher and which version it pins are how a person
/// tells two similarly named servers apart; they are metadata, not state, so
/// they read as muted text beside the transport chip instead of as more tags.
#[cfg(test)]
fn market_entry_meta_line(entry: &vibex_core::McpMarketEntry) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(kind) = entry
        .package_kind
        .as_deref()
        .map(str::trim)
        .filter(|kind| !kind.is_empty() && !kind.eq_ignore_ascii_case("remote"))
    {
        parts.push(kind.to_string());
    }
    if let Some(version) = entry
        .version
        .as_deref()
        .map(str::trim)
        .filter(|version| !version.is_empty())
    {
        parts.push(version.to_string());
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// The registry entry an installed MCP server came from.
///
/// The tag is written by the install service so it survives restarts and does
/// not depend on the market page still being loaded when the sidebar renders.
#[cfg(test)]
fn mcp_market_entry_id(tags: &[String]) -> Option<&str> {
    tags.iter()
        .find_map(|tag| tag.strip_prefix("market:"))
        .map(str::trim)
        .filter(|entry_id| !entry_id.is_empty())
}

/// The publisher picture saved with a market-installed MCP server.
///
/// The address is part of the install provenance rather than a local asset, so
/// the same public-image policy applies after a restart as when the market card
/// first showed it.
fn mcp_market_icon_url(tags: &[String]) -> Option<&str> {
    tags.iter()
        .find_map(|tag| tag.strip_prefix("market-icon:"))
        .map(str::trim)
        .filter(|url| !url.is_empty())
}

/// The publisher picture used by a Skill installed from the market.
///
/// A market Skill's `source_uri` is `market:<owner>/<repo>/<skill>`. The
/// catalog derives its card image from the repository owner, so an installed
/// Skill can recover the same image without retaining the transient market
/// entry.
fn skill_market_icon_url_for_source_uri(source_uri: &str) -> Option<String> {
    let entry_id = source_uri.strip_prefix("market:")?;
    let owner = entry_id.split('/').next()?.trim();
    (!owner.is_empty()).then(|| format!("https://github.com/{owner}.png?size=96"))
}

/// Turn the entry the user was shown plus the form's answers into a create
/// request. Values the form supplied win over the catalog's defaults, because
/// the form is where a credential the catalog could not know about is entered.
fn market_entry_to_candidate(
    entry: &vibex_core::McpMarketEntry,
    env_values: &[vibex_core::McpServerEnvEntry],
) -> vibex_core::McpServerCreateRequest {
    let mut env = Vec::new();
    let mut headers = Vec::new();
    for requirement in &entry.env {
        let supplied = env_values
            .iter()
            .find(|value| value.name == requirement.name)
            .map(|value| value.value.clone())
            .filter(|value| !value.trim().is_empty());
        let resolved = supplied.or_else(|| requirement.default_value.clone());
        let Some(value) = resolved else {
            continue;
        };
        // The registry publishes a header with a remote entry and a variable
        // with a package; the saved server has to carry it where it belongs,
        // or a remote install answers 401 with the value in the wrong place.
        match requirement.target {
            Some(vibex_core::MarketEnvTarget::Header) => {
                headers.push(vibex_core::McpServerHeaderEntry {
                    name: requirement.name.clone(),
                    value,
                })
            }
            _ => env.push(vibex_core::McpServerEnvEntry {
                name: requirement.name.clone(),
                value,
            }),
        }
    }
    // Values for names the catalog did not declare are still carried: an entry
    // may need a variable the publisher did not annotate.
    for value in env_values {
        if !env.iter().any(|existing| existing.name == value.name)
            && !headers.iter().any(|existing| existing.name == value.name)
            && !value.name.trim().is_empty()
            && !value.value.trim().is_empty()
        {
            env.push(value.clone());
        }
    }
    let mut tags = vec!["market".to_string()];
    if let Some(icon_url) = entry
        .icon_url
        .as_deref()
        .map(str::trim)
        .filter(|url| !url.is_empty())
    {
        tags.push(format!("market-icon:{icon_url}"));
    }
    vibex_core::McpServerCreateRequest {
        display_name: entry.name.clone(),
        transport_kind: entry.transport,
        status: vibex_core::McpServerStatus::Enabled,
        scope_kind: vibex_core::McpServerScopeKind::User,
        project_id: None,
        workspace_id: None,
        command: entry.command.clone(),
        args: entry.args.clone(),
        env,
        url: entry.url.clone(),
        headers,
        description: entry.description.clone(),
        tags,
        secret_references: Vec::new(),
        provider_matrix: Vec::new(),
    }
}

/// Entries a market grid shows on one page.
///
/// The MCP market asks the runtime for exactly one page and the runtime asks
/// the registry for it, so the page is addressed by offset rather than the
/// whole catalog being shipped. The Skill market fetches one window and pages
/// it locally, so this is the window's own page size.
const MARKET_PAGE_SIZE: usize = 20;

/// Entries the Skill market fetches in one go.
///
/// This is one page of the registry's catalog, and the registry caps a page
/// below it: the runtime clamps the request to what the registry will serve, so
/// asking for more would only misreport what arrived. The grid pages through
/// what it holds locally, and the rest of the catalog is reached by following
/// the cursor the registry hands back with each page.
const SKILL_MARKET_FETCH_LIMIT: u32 = 60;

/// Pages a fetched window divides into.
///
/// An empty window still reports one page so the control has a stable value
/// instead of collapsing.
fn market_page_count(entries: usize) -> usize {
    entries.div_ceil(MARKET_PAGE_SIZE).max(1)
}

/// The page a view should show, clamped to the window it is paging through.
///
/// A search that shrinks the results, or a window that closes under the pager,
/// cannot leave the view pointing past the last page.
fn market_page(page: usize, total: usize) -> usize {
    page.clamp(1, market_page_count(total))
}

/// The query the Skill registry will search, or `None` to browse.
///
/// The catalog's search refuses fewer than two characters, so a one-character
/// prefix is a browse rather than an error: the field is live, and the first
/// keystroke of a word must not turn the grid red before the second arrives.
fn skill_market_search_query(value: &str) -> Option<String> {
    let value = value.trim();
    (value.chars().count() >= 2).then(|| value.to_string())
}

/// The slice of a fetched window that one page shows.
fn market_page_slice<T>(entries: &[T], page: usize) -> &[T] {
    let start = page.saturating_sub(1).saturating_mul(MARKET_PAGE_SIZE);
    let end = start.saturating_add(MARKET_PAGE_SIZE).min(entries.len());
    entries.get(start..end).unwrap_or_default()
}

/// Turn a market failure into something a person can act on.
///
/// The registry is slow and sometimes unreachable, and the raw transport error
/// for both reads the same — "error sending request" — which tells a user
/// nothing about whether to wait or check their network.
fn management_market_error_text(code: &str, message: &str) -> String {
    let hint = match code {
        "market_unreachable" => Some(management_locale_text(
            "The registry could not be reached. It is slow under load, so retrying often works; check the network if it keeps failing.",
            "无法连接注册表。注册表在负载高时响应较慢，重试通常可以成功；若持续失败请检查网络。",
            "無法連線登錄表。登錄表在負載高時回應較慢，重試通常可以成功；若持續失敗請檢查網路。",
        )),
        "market_rejected" => Some(management_locale_text(
            "The registry refused the request. It may be rate limiting; try again shortly.",
            "注册表拒绝了请求，可能正在限流，请稍后重试。",
            "登錄表拒絕了請求，可能正在限流，請稍後重試。",
        )),
        "market_response_too_large" | "market_malformed" => Some(management_locale_text(
            "The registry returned something this build cannot read.",
            "注册表返回了当前版本无法解析的内容。",
            "登錄表傳回了目前版本無法解析的內容。",
        )),
        _ => None,
    };
    match hint {
        Some(hint) => format!("{hint} ({code})"),
        None => format!("{code}: {message}"),
    }
}

#[cfg(test)]
/// The count a quick-value chip is labelled with: `128k`, `1M`, or the number.
fn management_token_count_label(tokens: u64) -> String {
    if tokens >= 1_000_000 && tokens.is_multiple_of(1_000_000) {
        format!("{}M", tokens / 1_000_000)
    } else if tokens >= 1_000 && tokens.is_multiple_of(1_000) {
        format!("{}k", tokens / 1_000)
    } else {
        tokens.to_string()
    }
}

/// One entry of the declared-levels field.
///
/// The chips read levels out of the field and write them back, so an entry the
/// vocabulary does not name is kept as the text the user wrote rather than being
/// dropped by the next click, and a level's wire spelling survives a toggle.
#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
enum ReasoningLevelEntry {
    Level {
        level: vibex_core::ProviderReasoningEffortLevel,
        wire: Option<String>,
    },
    Raw(String),
}

#[cfg(test)]
impl ReasoningLevelEntry {
    fn level_and_wire(&self) -> Option<(vibex_core::ProviderReasoningEffortLevel, Option<String>)> {
        match self {
            Self::Level { level, wire } => Some((*level, wire.clone())),
            Self::Raw(_) => None,
        }
    }

    /// The entry as the field spells it: `level`, `level=wire`, or the raw text.
    fn declaration(&self) -> String {
        match self {
            Self::Level { level, wire } => match wire {
                Some(wire) if wire != level.as_str() => format!("{level}={wire}"),
                _ => level.as_str().to_string(),
            },
            Self::Raw(text) => text.clone(),
        }
    }
}

/// Splits the declared-levels field into the entries the chips read.
#[cfg(test)]
fn reasoning_level_entries(text: &str) -> Vec<ReasoningLevelEntry> {
    text.split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(|entry| {
            let (name, wire) = match entry.split_once('=') {
                Some((name, wire)) => (name.trim(), Some(wire.trim().to_string())),
                None => (entry, None),
            };
            match vibex_core::ProviderReasoningEffortLevel::parse(name) {
                Some(level) => ReasoningLevelEntry::Level { level, wire },
                None => ReasoningLevelEntry::Raw(entry.to_string()),
            }
        })
        .collect()
}

/// Adds a level to the declaration, or takes it back out when it is there.
///
/// Levels keep escalation order, which is the order the declaration is stored
/// and shown in, and each keeps the wire spelling it was written with. An entry
/// the vocabulary does not name keeps its own text and its own place, and an
/// emptied declaration is the "follow the Agent default" answer.
#[cfg(test)]
fn toggled_reasoning_levels(text: &str, level: vibex_core::ProviderReasoningEffortLevel) -> String {
    let entries = reasoning_level_entries(text);
    let mut levels = entries
        .iter()
        .filter_map(ReasoningLevelEntry::level_and_wire)
        .collect::<Vec<_>>();
    match levels.iter().position(|(current, _)| *current == level) {
        Some(index) => {
            levels.remove(index);
        }
        None => levels.push((level, None)),
    }
    levels.sort_by_key(|(level, _)| *level);

    // The levels take the slots the declared ones held, so raw entries stay
    // where the user wrote them; a level that was just added has no slot and
    // lands after them.
    let mut remaining = levels.into_iter();
    let mut ordered = Vec::with_capacity(entries.len() + 1);
    for entry in entries {
        match entry {
            ReasoningLevelEntry::Level { .. } => {
                if let Some((level, wire)) = remaining.next() {
                    ordered.push(ReasoningLevelEntry::Level { level, wire });
                }
            }
            raw => ordered.push(raw),
        }
    }
    ordered.extend(remaining.map(|(level, wire)| ReasoningLevelEntry::Level { level, wire }));
    ordered
        .iter()
        .map(ReasoningLevelEntry::declaration)
        .collect::<Vec<_>>()
        .join(", ")
}

fn provider_preset_category(preset: &vibex_core::ProviderPreset) -> ProviderPresetCategory {
    // A template is the reader's own record, whatever that record's kind was:
    // it sits under its own heading, so deleting it is the same gesture for
    // every template and a vendor name can never hide one among the vendors.
    if preset.is_user_defined() {
        return ProviderPresetCategory::UserDefined;
    }
    let local = preset.no_key
        || preset.id.contains("ollama")
        || preset.id.contains("lmstudio")
        || preset.endpoints.values().any(|url| {
            url.contains("127.0.0.1") || url.contains("localhost") || url.contains("[::1]")
        });
    if local {
        return ProviderPresetCategory::Local;
    }
    // A relay answers one key with several vendors' models. That is true of the
    // aggregators, and equally of the coding plans that resell another vendor's
    // models beside their own (`tencent-coding-plan` serves GLM, Kimi and
    // MiniMax under a Tencent key). A plan limited to its own vendor's models
    // is a vendor, not a relay.
    if matches!(
        preset.id.as_str(),
        "openrouter"
            | "opencode-go"
            | "opencode-zen"
            | "clinepass"
            | "commandcode"
            | "requesty"
            | "portkey"
            | "aihubmix"
            | "vercel-gateway"
            | "helicone"
            | "modelscope"
            | "anyrouter"
            | "opendesign"
            | "aiapi-network"
            | "tencent-coding-plan"
            | "volcengine-coding-plan"
            | "alibaba-coding-plan"
    ) {
        return ProviderPresetCategory::Relay;
    }
    ProviderPresetCategory::Vendor
}

/// The Model entries a preset wants out of a fetched id list.
///
/// `offered_models` applies the preset's one filter — the `only` prefix a plan
/// needs, because a plan and its vendor's metered API share a catalogue entry.
/// The protocol comes from the preset, so a Claude-only preset's models are
/// stored with the Anthropic protocol rather than inferred when they are
/// called. The ids themselves are not the preset's: they come from the
/// catalogue, or from the vendor's own list.
fn configured_models_from_preset(
    preset: &vibex_core::ProviderPreset,
    fetched: &[String],
) -> Vec<vibex_core::ProviderConfiguredModel> {
    preset
        .offered_models(fetched)
        .into_iter()
        .map(|id| vibex_core::ProviderConfiguredModel {
            id,
            display_name: None,
            enabled: true,
            wire_api: preset.default_wire_api(),
            capabilities: Default::default(),
        })
        .collect()
}

/// The model id a route group exposes to Agents.
///
/// A group publishes exactly the one Agent-facing id it was authored with,
/// even when its members name different upstream models. The upstream names
/// belong in the detail view, where each member has a row.
fn management_route_group_models(
    route: &vibex_core::ModelRoute,
    _providers: &[vibex_core::ModelProviderProfile],
) -> Vec<String> {
    route
        .agent_model()
        .map(str::to_string)
        .into_iter()
        .collect()
}

/// The Providers a group names, in member order and without repeated names.
///
/// A model group may hold several models at one Provider; the row names the
/// source once rather than repeating the same Provider for each member.
fn management_route_group_provider_names(
    route: &vibex_core::ModelRoute,
    providers: &[vibex_core::ModelProviderProfile],
) -> Vec<String> {
    let mut names = Vec::new();
    for member in route.enabled_members() {
        let Some(profile) = providers
            .iter()
            .find(|profile| profile.id == member.model_provider_profile_id)
        else {
            continue;
        };
        if !names.contains(&profile.display_name) {
            names.push(profile.display_name.clone());
        }
    }
    names
}

fn management_agent_installation_pending(
    added: bool,
    state: &vibex_core::AgentManagedInstallState,
) -> bool {
    added
        && state.managed
        && matches!(
            state.status,
            vibex_core::AgentManagedInstallStatus::NotInstalled
                | vibex_core::AgentManagedInstallStatus::Installing
                | vibex_core::AgentManagedInstallStatus::Upgrading
        )
}

/// What the Agent row says about browser tool delivery.
///
/// Some Agents never receive wire MCP servers, so the browser tools can never
/// reach them; listing them anyway would promise a capability that does not
/// exist. The wording stays with the delivery answer the runtime computed.
fn management_agent_browser_delivery_label(agent_id: &str) -> String {
    use vibex_core::BrowserToolDelivery;
    match vibex_desktop_runtime::BrowserRuntime::delivery_for(agent_id) {
        BrowserToolDelivery::Http => management_locale_text(
            "Browser tools: available over HTTP",
            "浏览器工具：可用（HTTP）",
            "瀏覽器工具：可用（HTTP）",
        )
        .to_string(),
        BrowserToolDelivery::Stdio => management_locale_text(
            "Browser tools: available over the stdio fallback",
            "浏览器工具：可用（stdio 回退）",
            "瀏覽器工具：可用（stdio 後備）",
        )
        .to_string(),
        BrowserToolDelivery::Unavailable => management_locale_text(
            "Browser tools: unavailable — this Agent does not receive MCP tools",
            "浏览器工具：不可用（该 Agent 不接收 MCP 工具）",
            "瀏覽器工具：無法使用（該 Agent 不接收 MCP 工具）",
        )
        .to_string(),
    }
}

/// The hover tip for an Agent card's browser-use icon.
///
/// An Agent that can never receive the server keeps the delivery sentence
/// instead of a switch sentence: there is nothing to turn on, and saying so is
/// better than offering a switch that would silently do nothing.
fn management_agent_browser_tool_tip(agent_id: &str, enabled: bool) -> String {
    if vibex_desktop_runtime::BrowserRuntime::delivery_for(agent_id)
        == vibex_core::BrowserToolDelivery::Unavailable
    {
        return management_agent_browser_delivery_label(agent_id);
    }
    if enabled {
        management_locale_text(
            "Browser use is on for this Agent. Click to turn it off.",
            "此 Agent 已启用浏览器工具，点击可关闭。",
            "此 Agent 已啟用瀏覽器工具，點擊可關閉。",
        )
        .to_string()
    } else {
        management_locale_text(
            "Browser use is off for this Agent. Click to turn it on.",
            "此 Agent 已关闭浏览器工具，点击可启用。",
            "此 Agent 已關閉瀏覽器工具，點擊可啟用。",
        )
        .to_string()
    }
}

/// The hover tip for an Agent card's computer-use icon.
///
/// Three answers, in the order they can be acted on: an Agent that carries the
/// feature itself, an Agent no MCP tool can reach, and everyone else — for whom
/// the tip is either "not set up yet, open Settings" or the switch the click
/// performs.
fn management_agent_computer_tool_tip(agent_id: &str, enabled: bool, ready: bool) -> String {
    use vibex_core::ComputerUseDelivery;
    match vibex_desktop_runtime::ComputerRuntime::use_delivery_for(agent_id) {
        ComputerUseDelivery::NativeAgentFeature => management_locale_text(
            "This Agent has its own computer-use feature. Vibex does not control it.",
            "该 Agent 自带电脑操作能力，Vibex 不会改写它的配置。",
            "該 Agent 自帶電腦操作能力，Vibex 不會改寫它的設定。",
        )
        .to_string(),
        ComputerUseDelivery::Unavailable => management_locale_text(
            "Computer use is unavailable for this Agent — it cannot receive MCP tools.",
            "该 Agent 无法使用电脑操作：它不接收 MCP 工具。",
            "該 Agent 無法使用電腦操作：它不接收 MCP 工具。",
        )
        .to_string(),
        ComputerUseDelivery::McpTool | ComputerUseDelivery::CliSkill => {
            if !ready {
                management_locale_text(
                    "Computer use is not set up yet. Click to open Settings and enable it there.",
                    "电脑操作尚未启用。点击打开设置，在“电脑操作”中启用并下载驱动。",
                    "電腦操作尚未啟用。點擊開啟設定，在「電腦操作」中啟用並下載驅動。",
                )
                .to_string()
            } else if enabled {
                management_locale_text(
                    "Computer use is on for this Agent. Click to turn it off.",
                    "此 Agent 已启用电脑操作，点击可关闭。",
                    "此 Agent 已啟用電腦操作，點擊可關閉。",
                )
                .to_string()
            } else {
                management_locale_text(
                    "Computer use is off for this Agent. Click to turn it on.",
                    "此 Agent 已关闭电脑操作，点击可启用。",
                    "此 Agent 已關閉電腦操作，點擊可啟用。",
                )
                .to_string()
            }
        }
    }
}

/// The hover tip for an Agent card's phone-control icon.
fn management_agent_phone_tool_tip(agent_id: &str, enabled: bool) -> String {
    if vibex_desktop_runtime::BrowserRuntime::delivery_for(agent_id)
        == vibex_core::BrowserToolDelivery::Unavailable
    {
        return management_locale_text(
            "Phone control is unavailable for this Agent — it cannot receive MCP tools.",
            "该 Agent 无法使用手机控制：它不接收 MCP 工具。",
            "該 Agent 無法使用手機控制：它不接收 MCP 工具。",
        )
        .to_string();
    }
    if enabled {
        management_locale_text(
            "Phone control is on for this Agent. Click to turn it off.",
            "此 Agent 已启用手机控制（虚拟副屏），点击可关闭。",
            "此 Agent 已啟用手機控制（虛擬副屏），點擊可關閉。",
        )
        .to_string()
    } else {
        management_locale_text(
            "Phone control is off for this Agent. Click to turn it on.",
            "此 Agent 已关闭手机控制（虚拟副屏），点击可启用。",
            "此 Agent 已關閉手機控制（虛擬副屏），點擊可啟用。",
        )
        .to_string()
    }
}

fn management_agent_status_label(agent: &AgentSnapshotEntry) -> &'static str {
    match agent.managed_install.status {
        vibex_core::AgentManagedInstallStatus::Installing
        | vibex_core::AgentManagedInstallStatus::Upgrading => {
            return management_locale_text("Downloading", "下载中", "下載中");
        }
        vibex_core::AgentManagedInstallStatus::UpdateAvailable => {
            return management_locale_text("Update available", "有可用更新", "有可用更新");
        }
        vibex_core::AgentManagedInstallStatus::Failed => {
            return management_locale_text("Install failed", "安装失败", "安裝失敗");
        }
        vibex_core::AgentManagedInstallStatus::Uninstalling => {
            return management_locale_text("Uninstalling", "卸载中", "解除安裝中");
        }
        vibex_core::AgentManagedInstallStatus::External
        | vibex_core::AgentManagedInstallStatus::NotInstalled
        | vibex_core::AgentManagedInstallStatus::Installed => {}
    }
    if !agent.added {
        return management_locale_text("Not added", "未添加", "未新增");
    }
    if !agent.installed {
        return management_locale_text("Not installed", "未安装", "未安裝");
    }
    if !agent.enabled {
        return management_locale_text("Disabled", "已停用", "已停用");
    }
    match agent.runtime_status {
        vibex_core::AgentRuntimeStatus::Ready => {
            management_locale_text("Available", "可用", "可用")
        }
        vibex_core::AgentRuntimeStatus::ProbeFailed => {
            management_locale_text("Probe failed", "检测失败", "檢測失敗")
        }
        vibex_core::AgentRuntimeStatus::Unavailable => {
            management_locale_text("Unavailable", "不可用", "不可用")
        }
        vibex_core::AgentRuntimeStatus::Disabled => {
            management_locale_text("Disabled", "已停用", "已停用")
        }
        vibex_core::AgentRuntimeStatus::Unknown => {
            management_locale_text("Not checked", "尚未检测", "尚未檢測")
        }
    }
}

fn management_cli_install_method_label(method: vibex_core::CliInstallMethod) -> &'static str {
    match method {
        vibex_core::CliInstallMethod::Homebrew => "Homebrew",
        vibex_core::CliInstallMethod::NpmGlobal => "npm",
        vibex_core::CliInstallMethod::PnpmGlobal => "pnpm",
        vibex_core::CliInstallMethod::UvTool => "uv",
        vibex_core::CliInstallMethod::Cargo => "Cargo",
        vibex_core::CliInstallMethod::Scoop => "Scoop",
        vibex_core::CliInstallMethod::Winget => "winget",
        vibex_core::CliInstallMethod::VendorScript => {
            management_locale_text("Official installer", "官方安装脚本", "官方安裝腳本")
        }
        vibex_core::CliInstallMethod::SystemPath => "PATH",
        vibex_core::CliInstallMethod::VibexManaged => {
            management_locale_text("Vibex managed", "Vibex 托管", "Vibex 託管")
        }
        vibex_core::CliInstallMethod::Unknown => management_locale_text("Local", "本机", "本機"),
    }
}

fn management_resolved_origin_summary(
    origin: &vibex_core::ResolvedAgentProgramOrigin,
) -> (String, Option<String>) {
    match origin {
        vibex_core::ResolvedAgentProgramOrigin::UserCli {
            binary_path,
            install_method,
            ..
        } => (
            format!(
                "{} ({})",
                management_locale_text("Local CLI", "本机 CLI", "本機 CLI"),
                management_cli_install_method_label(*install_method)
            ),
            Some(binary_path.clone()),
        ),
        vibex_core::ResolvedAgentProgramOrigin::UserCliWithManagedAdapter {
            cli_path,
            cli_install_method,
            ..
        } => (
            format!(
                "{} ({})",
                management_locale_text(
                    "Local CLI + Vibex adapter",
                    "本机 CLI + Vibex 适配器",
                    "本機 CLI + Vibex 介面卡"
                ),
                management_cli_install_method_label(*cli_install_method)
            ),
            Some(cli_path.clone()),
        ),
        vibex_core::ResolvedAgentProgramOrigin::ManagedCopy {
            binary_path,
            version,
        } => {
            let label = match version.as_deref() {
                Some(version) => format!(
                    "{} (v{version})",
                    management_locale_text(
                        "Vibex managed copy",
                        "Vibex 托管副本",
                        "Vibex 託管副本"
                    )
                ),
                None => {
                    management_locale_text("Vibex managed copy", "Vibex 托管副本", "Vibex 託管副本")
                        .to_string()
                }
            };
            (label, Some(binary_path.clone()))
        }
        vibex_core::ResolvedAgentProgramOrigin::Custom { command } => (
            management_locale_text("Custom command", "自定义命令", "自訂命令").to_string(),
            Some(command.clone()),
        ),
        vibex_core::ResolvedAgentProgramOrigin::Unavailable { reason } => (
            management_locale_text("Unavailable", "不可用", "不可用").to_string(),
            Some(reason.clone()),
        ),
    }
}

fn management_user_cli_upgrade_command(agent: &AgentSnapshotEntry) -> Option<String> {
    match agent.resolved_origin.as_ref()? {
        vibex_core::ResolvedAgentProgramOrigin::UserCli { install_method, .. } => {
            install_method.upgrade_command(agent.id.as_str())
        }
        vibex_core::ResolvedAgentProgramOrigin::UserCliWithManagedAdapter {
            cli_install_method,
            ..
        } => cli_install_method.upgrade_command(agent.id.as_str()),
        _ => None,
    }
}

fn management_unconfigured_label() -> String {
    management_locale_text("Not configured", "未配置", "未配置").to_string()
}

fn management_provider_test_status_label(
    status: vibex_core::AgentModelProviderTestStatus,
    active_locale: ResolvedLocale,
) -> &'static str {
    match status {
        vibex_core::AgentModelProviderTestStatus::Pass => {
            management_locale_text_for(active_locale, "Passed", "通过", "通過")
        }
        vibex_core::AgentModelProviderTestStatus::Warn => {
            management_locale_text_for(active_locale, "Warning", "警告", "警告")
        }
        vibex_core::AgentModelProviderTestStatus::Fail => {
            management_locale_text_for(active_locale, "Failed", "失败", "失敗")
        }
        vibex_core::AgentModelProviderTestStatus::Unsupported => {
            management_locale_text_for(active_locale, "Unsupported", "不支持", "不支援")
        }
    }
}

fn management_mcp_validation_status_label(
    status: vibex_core::McpServerValidationStatus,
    active_locale: ResolvedLocale,
) -> &'static str {
    match status {
        vibex_core::McpServerValidationStatus::Pass => {
            management_locale_text_for(active_locale, "Passed", "通过", "通過")
        }
        vibex_core::McpServerValidationStatus::Warn => {
            management_locale_text_for(active_locale, "Warning", "警告", "警告")
        }
        vibex_core::McpServerValidationStatus::Fail => {
            management_locale_text_for(active_locale, "Failed", "失败", "失敗")
        }
    }
}

fn management_skill_validation_status_label(
    status: vibex_core::SkillValidationStatus,
    active_locale: ResolvedLocale,
) -> &'static str {
    match status {
        vibex_core::SkillValidationStatus::Pass => {
            management_locale_text_for(active_locale, "Passed", "通过", "通過")
        }
        vibex_core::SkillValidationStatus::Warn => {
            management_locale_text_for(active_locale, "Warning", "警告", "警告")
        }
        vibex_core::SkillValidationStatus::Fail => {
            management_locale_text_for(active_locale, "Failed", "失败", "失敗")
        }
    }
}

/// The name and body the Prompt editor's `Save` submits.
///
/// The two fields are optional: a blank name or body falls back to the same
/// default a Prompt could start from, so these are also the values a draft has
/// to match before the tab stops calling it unsaved.
fn normalized_prompt_draft(
    locale: ResolvedLocale,
    display_name: &str,
    body: &str,
) -> (String, String) {
    let display_name = display_name.trim();
    let display_name = if display_name.is_empty() {
        management_locale_text_for(locale, "Reusable prompt", "可复用提示词", "可重用提示詞")
    } else {
        display_name
    };
    let body = body.trim();
    let body = if body.is_empty() {
        management_locale_text_for(
            locale,
            "Review this workspace.",
            "检查此工作区。",
            "檢查此工作區。",
        )
    } else {
        body
    };
    (display_name.to_string(), body.to_string())
}

fn prompt_bodies_match(saved: &str, draft: &str) -> bool {
    saved == draft || saved.replace("\r\n", "\n") == draft.replace("\r\n", "\n")
}

/// Whether the Prompt editor's two fields hold anything the given record does
/// not.
///
/// `saved` is the record the form belongs to: the selected Prompt, or the one
/// `Save` just persisted. `None` means the editor is still a new Prompt, where
/// any text at all is a draft.
fn prompt_draft_differs_from(
    saved: Option<&vibex_core::Prompt>,
    display_name: &str,
    body: &str,
    locale: ResolvedLocale,
) -> bool {
    let Some(saved) = saved else {
        return !display_name.trim().is_empty() || !body.trim().is_empty();
    };
    if saved.display_name == display_name && prompt_bodies_match(&saved.body, body) {
        return false;
    }
    let (saved_name, saved_body) =
        normalized_prompt_draft(locale, &saved.display_name, &saved.body);
    let (display_name, body) = normalized_prompt_draft(locale, display_name, body);
    saved_name != display_name || !prompt_bodies_match(&saved_body, &body)
}

fn management_model_count(count: usize) -> String {
    match locale::current_locale() {
        ResolvedLocale::En => format!("{count} model(s)"),
        ResolvedLocale::ZhCn => format!("{count} 个模型"),
        ResolvedLocale::ZhTw => format!("{count} 個模型"),
        _ => format!("{count} model(s)"),
    }
}

fn management_runtime_option_probe_message(
    result: &vibex_core::AgentRuntimeOptionProbeResult,
    active_locale: ResolvedLocale,
) -> String {
    let detected = result.probed_agent_ids.len();
    let failed = result.failed_agent_ids.len();
    let cached = result.cached_agent_ids.len();
    match (active_locale, detected, failed, cached) {
        (ResolvedLocale::En, 0, 0, 0) => "Agent runtime option probe was not started".into(),
        (ResolvedLocale::ZhCn, 0, 0, 0) => "未启动 Agent 运行选项探测".into(),
        (ResolvedLocale::ZhTw, 0, 0, 0) => "未啟動 Agent 執行選項探測".into(),
        (ResolvedLocale::En, detected, 0, 0) => {
            format!("Detected and cached runtime options for {detected} Agent(s)")
        }
        (ResolvedLocale::ZhCn, detected, 0, 0) => {
            format!("已探测并缓存 {detected} 个 Agent 的运行选项")
        }
        (ResolvedLocale::ZhTw, detected, 0, 0) => {
            format!("已探測並快取 {detected} 個 Agent 的執行選項")
        }
        (ResolvedLocale::En, 0, 0, cached) => {
            format!("Using cached runtime options for {cached} Agent(s)")
        }
        (ResolvedLocale::ZhCn, 0, 0, cached) => {
            format!("正在使用 {cached} 个 Agent 的运行选项缓存")
        }
        (ResolvedLocale::ZhTw, 0, 0, cached) => {
            format!("正在使用 {cached} 個 Agent 的執行選項快取")
        }
        (ResolvedLocale::En, 0, failed, 0) => {
            format!("Runtime option probing failed for {failed} Agent(s)")
        }
        (ResolvedLocale::ZhCn, 0, failed, 0) => {
            format!("{failed} 个 Agent 的运行选项探测失败")
        }
        (ResolvedLocale::ZhTw, 0, failed, 0) => {
            format!("{failed} 個 Agent 的執行選項探測失敗")
        }
        (ResolvedLocale::En, detected, failed, cached) => {
            format!("Agent runtime options: {detected} detected, {cached} cached, {failed} failed")
        }
        (ResolvedLocale::ZhCn, detected, failed, cached) => {
            format!("Agent 运行选项：{detected} 个已探测，{cached} 个已缓存，{failed} 个失败")
        }
        (ResolvedLocale::ZhTw, detected, failed, cached) => {
            format!("Agent 執行選項：{detected} 個已探測，{cached} 個已快取，{failed} 個失敗")
        }
        // The added languages read the English probe report.
        (_, 0, 0, 0) => "Agent runtime option probe was not started".into(),
        (_, detected, 0, 0) => {
            format!("Detected and cached runtime options for {detected} Agent(s)")
        }
        (_, 0, 0, cached) => format!("Using cached runtime options for {cached} Agent(s)"),
        (_, 0, failed, 0) => format!("Runtime option probing failed for {failed} Agent(s)"),
        (_, detected, failed, cached) => {
            format!("Agent runtime options: {detected} detected, {cached} cached, {failed} failed")
        }
    }
}

fn management_append_runtime_option_probe(
    message: String,
    result: Result<vibex_core::AgentRuntimeOptionProbeResult, VibexError>,
    active_locale: ResolvedLocale,
) -> String {
    match result {
        Ok(result)
            if result.probed_agent_ids.is_empty()
                && result.failed_agent_ids.is_empty()
                && result.cached_agent_ids.is_empty() =>
        {
            message
        }
        Ok(result) => format!(
            "{message}; {}",
            management_runtime_option_probe_message(&result, active_locale)
        ),
        Err(error) => format!(
            "{message}; {} ({})",
            management_locale_text_for(
                active_locale,
                "runtime option probe failed",
                "运行选项探测失败",
                "執行選項探測失敗",
            ),
            error.code
        ),
    }
}

async fn load_agent_snapshot(backend: BackendFacade) -> VibexResult<Vec<AgentSnapshotEntry>> {
    Ok(backend
        .management()
        .list_agents(AgentListRequest {
            include_disabled: true,
        })
        .await
        .map_err(crate::app::remote_error_into_vibex)?
        .agents
        .into_iter()
        .filter(AgentSnapshotEntry::is_user_visible)
        .collect())
}

/// The gateway surface a reading client shows when the authority reported none.
///
/// An older authority, or a bundle assembled before the gateway existed, omits
/// the field entirely. That is "unknown", and unknown has to read as "not
/// serving": the default snapshot's `Starting` would claim a boot is under way
/// and hide the fact that nothing is coming.
fn unreported_gateway_snapshot() -> vibex_core::GatewaySnapshot {
    vibex_core::GatewaySnapshot {
        runtime: vibex_core::ModelGatewayRuntimeState {
            status: vibex_core::ModelGatewayStatus::Unavailable,
            notice: Some(
                management_locale_text(
                    "The gateway state could not be read. Route groups cannot be used until it is.",
                    "没能读到网关状态，在此之前路由组无法使用。",
                    "沒能讀到閘道狀態，在此之前路由組無法使用。",
                )
                .to_string(),
            ),
            ..vibex_core::ModelGatewayRuntimeState::default()
        },
        ..vibex_core::GatewaySnapshot::default()
    }
}

async fn load_snapshot(
    backend: BackendFacade,
    default_scope: vibex_core::ProviderProfileDefaultScope,
    refresh_agent_versions: bool,
) -> VibexResult<ManagementSnapshot> {
    // One aggregated read instead of two dozen sequential ones: the authority
    // assembles the bundle, and the projections below are pure derivations.
    let bundle = backend
        .management()
        .management_snapshot(vibex_core::ManagementSnapshotPayload {
            default_scope: default_scope.clone(),
            refresh_agent_versions,
        })
        .await
        .map_err(crate::app::remote_error_into_vibex)?;
    let catalog_status = backend.management().model_catalog_status().await.ok();

    let agents = bundle.agents;
    let mut catalog = bundle.catalog;
    catalog
        .agents
        .retain(vibex_core::AgentDefinition::is_user_visible);
    let model_provider_agent_ids = vibex_core::model_provider_configurable_agent_ids()?
        .into_iter()
        .map(|agent_id| agent_id.as_str().to_string())
        .collect();
    let profiles = bundle.profiles;
    // An authority that does not report the gateway is not a gateway that is
    // starting. `GatewaySnapshot::default()` says `Starting`, so defaulting to
    // it made a failed read look like a boot in progress — the row sat on
    // "starting" forever, with no upstreams and no address. Unknown is
    // reported as "not running" instead, which is the truth Agents act on.
    let gateway = bundle
        .model_gateway
        .unwrap_or_else(unreported_gateway_snapshot);
    let shared_providers = bundle.model_provider_profiles;
    let provider_bindings = bundle.agent_model_provider_bindings;
    let model_routes = bundle.model_routes;
    let agent_model_route_bindings = bundle.agent_model_route_bindings;
    let native_import_preview = bundle.native_import_preview;

    let mut agent_profile_states = Vec::new();
    let mut provider_display_order = BTreeMap::new();
    let mut projection_states = Vec::new();
    for detail in bundle.agent_details {
        let agent_id = detail.agent_id.as_str().to_string();
        provider_display_order.extend(detail.profiles.iter().filter_map(|item| {
            item.display_order_index
                .map(|order_index| (item.profile.id.as_str().to_string(), order_index))
        }));
        agent_profile_states.extend(agent_provider_profile_states(
            &agent_id,
            detail.profiles.into_iter().map(|item| item.profile),
            detail.default_profile_id.as_ref(),
        ));
        for entry in detail.projections {
            let legacy_profile_id = entry.binding_id.as_ref().and_then(|binding_id| {
                detail
                    .bindings
                    .iter()
                    .find(|binding| &binding.id == binding_id)
                    .and_then(|binding| binding.legacy_provider_profile_id.as_ref())
                    .map(|profile_id| profile_id.as_str().to_string())
            });
            projection_states.push(AgentProviderProjectionState {
                agent_id: agent_id.clone(),
                legacy_profile_id,
                capability: entry.capability,
                preview: entry.preview,
            });
        }
    }

    let mcp_servers = bundle.mcp_servers;
    let skills = bundle.skills;
    let prompts = bundle.prompts;
    let hooks = bundle.hooks;
    let health_summaries = bundle.health_summaries;
    let scheduled = bundle.scheduled;
    let graphs = bundle.automation_graphs;
    Ok(ManagementSnapshot {
        center: ProviderCenterSnapshot {
            agents,
            catalog: Some(catalog),
            profiles: profiles
                .iter()
                .map(vibex_desktop_model::ProviderProfileProjection::from_profile)
                .collect(),
            mcp_servers,
            skills,
            prompts,
            hooks,
            scheduled,
            graphs,
        },
        provider_profiles: profiles,
        model_provider_agent_ids,
        native_import_preview,
        agent_profile_states,
        provider_display_order,
        projection_states,
        health_summaries,
        gateway,
        providers: shared_providers,
        provider_bindings,
        model_routes,
        agent_model_route_bindings,
        agent_model_source_defaults: bundle.agent_model_source_defaults,
        catalog_status,
    })
}

/// Whether a Model already carries the value the catalogue suggests.
///
/// The suggestion is a string because that is how the catalogue spells the
/// field, so the declaration is compared in the same spelling rather than
/// re-parsing it. A missing declaration never matches.
#[cfg(test)]
mod tests {
    use super::*;
    use vibex_desktop_model::{AgentOrderEntry, ordered_agent_ids};

    #[test]
    fn browser_tool_delivery_copy_names_the_unreachable_agents() {
        // The hover tip has to say which Agents can never call the tools,
        // because a listed tool that never arrives reads as a broken one.
        let reachable = management_agent_browser_delivery_label("claude");
        assert!(reachable.contains("HTTP") || reachable.contains("available"));
        // The built-ins reach an Agent whose CLI reads its own MCP file, because
        // they are never written to that file; the row says HTTP for them.
        for agent in ["grok", "cursor", "hermes"] {
            let note = management_agent_browser_delivery_label(agent);
            assert!(
                note.contains("HTTP") || note.contains("available"),
                "{agent} receives the built-in browser server, got {note}"
            );
        }
        // An Agent that drops or rejects the field still gets nothing, and the
        // tip must say so rather than listing a tool that never arrives.
        for agent in ["pi", "factory-droid"] {
            let note = management_agent_browser_delivery_label(agent);
            assert!(
                note.contains("unavailable")
                    || note.contains("不可用")
                    || note.contains("無法使用"),
                "{agent} should be labelled unreachable, got {note}"
            );
        }
    }

    #[test]
    fn agent_tool_tips_carry_the_state_the_click_and_the_blocked_reason() {
        // A reachable Agent's tip is the switch itself, and the two states do
        // not read the same.
        let on = management_agent_browser_tool_tip("claude", true);
        let off = management_agent_browser_tool_tip("claude", false);
        assert_ne!(on, off);
        assert!(on.contains("on") || on.contains("已启用") || on.contains("已啟用"));
        assert!(off.contains("off") || off.contains("已关闭") || off.contains("已關閉"));

        // An Agent that can never receive the server gets the delivery
        // sentence instead of a switch sentence.
        let unreachable = management_agent_browser_tool_tip("pi", true);
        assert!(
            unreachable.contains("unavailable")
                || unreachable.contains("不可用")
                || unreachable.contains("無法使用"),
            "pi should be labelled unreachable, got {unreachable}"
        );

        // Computer use before the feature is set up routes to Settings: the
        // reset is the whole point of the tip.
        let setup = management_agent_computer_tool_tip("claude", false, false);
        assert!(
            setup.contains("Settings") || setup.contains("设置") || setup.contains("設定"),
            "the unset tip should point at Settings, got {setup}"
        );
        // An Agent carrying its own computer-use feature is not offered a
        // switch Vibex cannot honour.
        let native = management_agent_computer_tool_tip("codex", false, true);
        assert!(
            native.contains("own") || native.contains("自带") || native.contains("自帶"),
            "codex should be described through its own feature, got {native}"
        );
        // Once set up, the same Agent gets the switch sentence.
        let ready_on = management_agent_computer_tool_tip("claude", true, true);
        let ready_off = management_agent_computer_tool_tip("claude", false, true);
        assert_ne!(ready_on, ready_off);
        assert!(
            ready_off.contains("off")
                || ready_off.contains("已关闭")
                || ready_off.contains("已關閉")
        );
    }

    use vibex_desktop_model::AgentSortStrategy;

    #[test]
    fn management_drafts_only_change_for_input_value_changes() {
        assert!(management_input_changed(&InputEvent::Change));
        assert!(!management_input_changed(&InputEvent::Focus));
        assert!(!management_input_changed(&InputEvent::Blur));
        assert!(!management_input_changed(&InputEvent::PressEnter {
            secondary: false,
            shift: false,
        }));
    }

    #[gpui::test]
    fn focusing_management_input_does_not_create_unsaved_draft(cx: &mut gpui::TestAppContext) {
        cx.update(gpui_component::init);
        let (center, cx) = cx.add_window_view(ManagementCenter::new);
        let prompt_name = center.read_with(cx, |center, _| center.prompt_name.clone());

        prompt_name.update(cx, |_, cx| cx.emit(InputEvent::Focus));
        cx.run_until_parked();
        assert!(!center.read_with(cx, |center, _| {
            center.navigation.is_dirty(ManagementSection::PromptsHooks)
        }));
    }

    #[gpui::test]
    fn opening_prompt_with_trailing_newline_does_not_block_tab_switch(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(gpui_component::init);
        let (center, cx) = cx.add_window_view(ManagementCenter::new);

        let markdown_prompt = vibex_core::Prompt {
            id: vibex_core::PromptId::parse("prompt_trailing_nl").expect("fixture id"),
            display_name: "Notion · summarize-notion-page".into(),
            kind: vibex_core::PromptKind::ReusablePrompt,
            status: vibex_core::PromptStatus::Enabled,
            scope_kind: vibex_core::PromptScopeKind::User,
            project_id: None,
            workspace_id: None,
            body: "# Summarize Notion Page\n\nFind and read the page.\n".into(),
            description: None,
            tags: Vec::new(),
            created_at_ms: 0,
            updated_at_ms: 0,
            deleted_at_ms: None,
        };
        let empty_body_prompt = vibex_core::Prompt {
            id: vibex_core::PromptId::parse("prompt_empty_body").expect("fixture id"),
            display_name: "Blank template".into(),
            body: String::new(),
            ..markdown_prompt.clone()
        };

        center.update_in(cx, |center, window, cx| {
            center.snapshot.prompts = vec![markdown_prompt.clone(), empty_body_prompt.clone()];
            assert!(center.select_section(ManagementSection::PromptsHooks, false, cx));

            center.begin_prompt_edit(&markdown_prompt, window, cx);
            assert!(
                !center.navigation.is_dirty(ManagementSection::PromptsHooks),
                "opening a prompt with a trailing newline must not mark Prompts dirty"
            );

            center.begin_prompt_edit(&empty_body_prompt, window, cx);
            assert!(
                !center.navigation.is_dirty(ManagementSection::PromptsHooks),
                "opening a prompt with an empty body must not mark Prompts dirty"
            );
        });
        cx.run_until_parked();

        center.update(cx, |center, cx| {
            assert!(
                !center.navigation.is_dirty(ManagementSection::PromptsHooks),
                "async InputEvent::Change from set_value must keep Prompts clean"
            );
            assert!(center.select_section(ManagementSection::Mcp, false, cx));
            assert_eq!(center.active_section(), ManagementSection::Mcp);
            assert!(center.notice.is_none());
        });
    }

    #[gpui::test]
    fn blocked_prompt_tab_switch_requests_discard_confirmation_instead_of_toast(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(gpui_component::init);
        let (center, cx) = cx.add_window_view(ManagementCenter::new);

        center.update(cx, |center, cx| {
            assert!(center.select_section(ManagementSection::PromptsHooks, false, cx));
            center
                .navigation
                .mark_dirty(ManagementSection::PromptsHooks, true);

            assert!(!center.select_section(ManagementSection::Skills, false, cx));
            assert_eq!(center.active_section(), ManagementSection::PromptsHooks);
            assert!(
                center.notice.is_none(),
                "Prompts discard guard should open the interactive dialog instead of an actionless toast"
            );
            assert_eq!(
                center.nsh.pending_discard_section,
                Some(ManagementSection::Skills)
            );
            assert!(center.nsh.pending_discard_nonce > 0);

            let snap = center.build_management_nsh_snapshot(1, false, cx);
            assert!(snap.prompts.dirty);
            assert_eq!(
                snap.prompts.pending_discard_section,
                Some(ManagementSection::Skills)
            );
            assert_eq!(
                snap.prompts.pending_discard_nonce,
                center.nsh.pending_discard_nonce
            );

            assert!(center.select_section(ManagementSection::Skills, true, cx));
            assert_eq!(center.active_section(), ManagementSection::Skills);
            assert!(!center.navigation.is_dirty(ManagementSection::PromptsHooks));
            assert_eq!(center.nsh.pending_discard_section, None);
        });
    }

    #[gpui::test]
    fn mcp_and_skill_dirty_guard_requests_discard_confirmation_and_clears_on_close(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(gpui_component::init);
        let (center, cx) = cx.add_window_view(ManagementCenter::new);

        center.update_in(cx, |center, window, cx| {
            // MCP editor: clean on open, blocks switch with interactive dialog request when dirty.
            assert!(center.select_section(ManagementSection::Mcp, false, cx));
            center.open_mcp_editor(None, window, cx);
            assert!(!center.navigation.is_dirty(ManagementSection::Mcp));

            center.handle_nsh_management_command(
                vibex_management_ui::ManagementCommand::SetMcpDirty { dirty: true },
                window,
                cx,
            );
            assert!(center.navigation.is_dirty(ManagementSection::Mcp));
            assert!(!center.select_section(ManagementSection::Agents, false, cx));
            assert_eq!(center.active_section(), ManagementSection::Mcp);
            assert!(center.notice.is_none());
            assert_eq!(
                center.nsh.mcp_pending_discard_section,
                Some(ManagementSection::Agents)
            );
            let snap = center.build_management_nsh_snapshot(1, false, cx);
            assert!(snap.mcp.dirty);
            assert_eq!(
                snap.mcp.pending_discard_section,
                Some(ManagementSection::Agents)
            );
            assert!(snap.mcp.pending_discard_nonce > 0);

            assert!(center.select_section(ManagementSection::Agents, true, cx));
            assert_eq!(center.active_section(), ManagementSection::Agents);
            assert!(!center.mcp_editor_open);
            assert!(!center.navigation.is_dirty(ManagementSection::Mcp));
            assert_eq!(center.nsh.mcp_pending_discard_section, None);

            // Skills editor: blocks switch when dirty, clears on close, ignores stale SetSkillDirty.
            assert!(center.select_section(ManagementSection::Skills, false, cx));
            center.open_skill_editor(None, window, cx);
            assert!(!center.navigation.is_dirty(ManagementSection::Skills));

            center.handle_nsh_management_command(
                vibex_management_ui::ManagementCommand::SetSkillDirty { dirty: true },
                window,
                cx,
            );
            assert!(center.navigation.is_dirty(ManagementSection::Skills));
            assert!(!center.select_section(ManagementSection::Mcp, false, cx));
            assert_eq!(center.active_section(), ManagementSection::Skills);
            assert!(center.notice.is_none());
            let snap = center.build_management_nsh_snapshot(2, false, cx);
            assert!(snap.skills.dirty);
            assert_eq!(
                snap.skills.pending_discard_section,
                Some(ManagementSection::Mcp)
            );
            assert!(snap.skills.pending_discard_nonce > 0);

            center.close_skill_editor(cx);
            assert!(!center.navigation.is_dirty(ManagementSection::Skills));
            assert_eq!(center.nsh.skill_pending_discard_section, None);

            // A stray SetSkillDirty after closing must not re-dirty Skills or trap navigation.
            center.handle_nsh_management_command(
                vibex_management_ui::ManagementCommand::SetSkillDirty { dirty: true },
                window,
                cx,
            );
            assert!(!center.navigation.is_dirty(ManagementSection::Skills));
            assert!(center.select_section(ManagementSection::Mcp, false, cx));
            assert_eq!(center.active_section(), ManagementSection::Mcp);
        });
    }

    #[gpui::test]
    fn imported_provider_profiles_are_projected_before_refresh(cx: &mut gpui::TestAppContext) {
        cx.update(gpui_component::init);
        let (center, cx) = cx.add_window_view(ManagementCenter::new);
        let mut profile = vibex_core::ProviderProfile::local_default(ProviderKind::Codex);
        profile.display_name = "Imported provider".to_string();

        center.update(cx, |center, _| {
            center.apply_provider_profile_success(std::slice::from_ref(&profile));
            assert_eq!(center.provider_profiles.len(), 1);
            assert_eq!(center.snapshot.profiles.len(), 1);
            assert_eq!(
                center.snapshot.profiles[0].display_name,
                "Imported provider"
            );
        });

        center.update(cx, |center, _| {
            center.apply_provider_profile_success(std::slice::from_ref(&profile));
            assert_eq!(center.provider_profiles.len(), 1);
            assert_eq!(center.snapshot.profiles.len(), 1);
        });
    }

    #[test]
    fn profile_header_override_round_trips_literals_and_variables() {
        let entries = vec![
            (
                "User-Agent".to_string(),
                ProfileHeaderOverrideValue::Literal("vibex/1.0".to_string()),
            ),
            (
                "x-opencode-session".to_string(),
                ProfileHeaderOverrideValue::Variable(
                    vibex_core::ModelProviderHeaderVariable::SessionId,
                ),
            ),
        ];
        let raw = serialize_profile_header_override(&entries);
        let stored: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(stored["User-Agent"], "vibex/1.0");
        assert_eq!(stored["x-opencode-session"]["variable"], "session_id");
        assert_eq!(parse_profile_header_override(&raw), entries);

        // Shapes the editor cannot express are ignored rather than guessed at,
        // so a hand-edited option never sends a header the user never set.
        let parsed = parse_profile_header_override(
            r#"{"ok":"v","var":{"variable":"session_id"},"number":7,"unknown":{"variable":"nope"}}"#,
        );
        assert_eq!(
            parsed,
            vec![
                (
                    "ok".to_string(),
                    ProfileHeaderOverrideValue::Literal("v".to_string())
                ),
                (
                    "var".to_string(),
                    ProfileHeaderOverrideValue::Variable(
                        vibex_core::ModelProviderHeaderVariable::SessionId
                    )
                ),
            ]
        );
    }

    #[test]
    fn opencode_zen_request_urls_are_recognised_by_their_gateway_path() {
        for url in [
            "https://opencode.ai/zen/go",
            "https://opencode.ai/zen/go/v1",
            "  https://OpenCode.ai/Zen/Go/v1  ",
        ] {
            assert!(request_url_names_opencode_zen(url), "{url}");
        }
        // Zen sits beside the rest of OpenCode's endpoints, so only its own path
        // counts: a neighbouring address is a different gateway with its own
        // rules.
        for url in [
            "",
            "https://opencode.ai/zen/v1",
            "https://opencode.ai/zen",
            "https://api.example.com/v1",
        ] {
            assert!(!request_url_names_opencode_zen(url), "{url}");
        }
    }

    #[test]
    fn agent_mutations_are_keyed_by_their_target_agent() {
        for (mutation, expected) in [
            (ManagementMutation::AgentToggle("codex".into()), "codex"),
            (
                ManagementMutation::AgentToggle("add:claude".into()),
                "claude",
            ),
            (
                ManagementMutation::AgentToggle("probe:opencode".into()),
                "opencode",
            ),
            (
                ManagementMutation::AgentAuth {
                    agent_id: "auggie".into(),
                    action: "browser-login".into(),
                },
                "auggie",
            ),
            (ManagementMutation::AgentInstall("pi".into()), "pi"),
            (
                ManagementMutation::AgentUpdateCheck("gemini".into()),
                "gemini",
            ),
            (ManagementMutation::AgentUninstall("kiro".into()), "kiro"),
        ] {
            assert_eq!(mutation.concurrent_agent_id(), Some(expected));
        }
        assert_eq!(
            ManagementMutation::AgentDiscovery.concurrent_agent_id(),
            None
        );
        assert_eq!(
            ManagementMutation::ProfileCreate.concurrent_agent_id(),
            None
        );

        let mut pending = BTreeMap::new();
        pending.insert(
            "codex".to_string(),
            ManagementMutation::AgentInstall("codex".into()),
        );
        assert!(pending.contains_key("codex"));
        assert!(!pending.contains_key("claude"));
    }

    #[test]
    fn added_managed_agents_stay_on_the_download_surface_until_installation_finishes() {
        use vibex_core::{AgentManagedInstallState, AgentManagedInstallStatus};

        for status in [
            AgentManagedInstallStatus::NotInstalled,
            AgentManagedInstallStatus::Installing,
            AgentManagedInstallStatus::Upgrading,
        ] {
            let state = AgentManagedInstallState {
                status,
                ..AgentManagedInstallState::not_installed()
            };
            assert!(management_agent_installation_pending(true, &state));
        }
        for status in [
            AgentManagedInstallStatus::Installed,
            AgentManagedInstallStatus::UpdateAvailable,
            AgentManagedInstallStatus::Failed,
            AgentManagedInstallStatus::Uninstalling,
        ] {
            let state = AgentManagedInstallState {
                status,
                ..AgentManagedInstallState::not_installed()
            };
            assert!(!management_agent_installation_pending(true, &state));
        }

        assert!(!management_agent_installation_pending(
            false,
            &AgentManagedInstallState::not_installed()
        ));
        assert!(!management_agent_installation_pending(
            true,
            &AgentManagedInstallState::external()
        ));
    }

    #[test]
    fn agent_installation_loading_is_driven_by_persisted_install_state() {
        let source = include_str!("management.rs");
        let nsh_bridge = include_str!("management/nsh_bridge.rs");
        let agents_ui = include_str!("../../../crates/vibex-management-ui/src/agents/mod.rs");
        let auth_scope = source
            .split_once("    fn current_agent_auth_scope(")
            .and_then(|(_, tail)| tail.split_once("\n    fn load_agent_auth("))
            .map(|(body, _)| body)
            .expect("Agent authentication scope should remain inspectable");

        assert!(nsh_bridge.contains("management_agent_installation_pending("));
        assert!(agents_ui.contains("render_install_loading_card("));
        assert!(auth_scope.contains("!management_agent_installation_pending("));
        assert!(source.contains("fn schedule_agent_install_refresh("));
        assert!(source.contains("MANAGEMENT_AGENT_INSTALL_REFRESH_INTERVAL"));
    }

    #[test]
    fn market_pages_cover_the_skill_window_without_gaps() {
        let entries: Vec<usize> = (0..SKILL_MARKET_FETCH_LIMIT as usize).collect();
        let pages = market_page_count(entries.len());

        // Every page is a distinct, contiguous window and together they cover
        // the whole result set, so no card is skipped or shown twice.
        let mut seen = Vec::new();
        for page in 1..=pages {
            let slice = market_page_slice(&entries, page);
            let expected = if page == pages {
                entries.len() - (pages - 1) * MARKET_PAGE_SIZE
            } else {
                MARKET_PAGE_SIZE
            };
            assert_eq!(slice.len(), expected);
            seen.extend_from_slice(slice);
        }
        assert_eq!(seen, entries);

        // The last page holds the remainder rather than a whole step.
        let short: Vec<usize> = (0..MARKET_PAGE_SIZE + 3).collect();
        assert_eq!(market_page_count(short.len()), 2);
        assert_eq!(market_page_slice(&short, 2), &short[MARKET_PAGE_SIZE..]);

        // An empty window still reports one page so the control has a value,
        // and a page past the end resolves to the last one that exists.
        assert_eq!(market_page_count(0), 1);
        assert!(market_page_slice::<usize>(&[], 1).is_empty());
        assert_eq!(market_page(9, short.len()), 2);
        assert_eq!(market_page(0, short.len()), 1);
        assert_eq!(market_page(2, 0), 1);
    }

    /// The live Skill field sees every prefix of a word. One character is a
    /// browse, not a search the registry will reject, and whitespace alone is
    /// still no question at all.
    #[test]
    fn a_short_skill_query_browses_instead_of_erroring() {
        assert_eq!(skill_market_search_query(""), None);
        assert_eq!(skill_market_search_query("   "), None);
        assert_eq!(skill_market_search_query("p"), None);
        assert_eq!(skill_market_search_query(" p "), None);
        assert_eq!(skill_market_search_query("pdf"), Some("pdf".to_string()));
        assert_eq!(skill_market_search_query(" pdf "), Some("pdf".to_string()));
    }

    #[test]
    fn market_toolbars_search_while_typing_and_answer_enter() {
        let source = include_str!("management.rs");
        // Both markets draw the same toolbar, so both query fields have to be
        // live and answer Enter: behavior that works in one registry and is
        // missing in the other reads as a broken field, not as another catalog.
        for (query_field, schedule_call, search_call) in [
            (
                "                &mcp_market_query,",
                "this.schedule_mcp_market_auto_search(",
                "this.search_mcp_market(",
            ),
            (
                "                &skill_market_query,",
                "this.schedule_skill_market_auto_search(",
                "this.search_skill_market(",
            ),
        ] {
            let subscription = source
                .split_once(query_field)
                .and_then(|(_, tail)| tail.split_once("            cx.subscribe(&mcp_name_draft,"))
                .map(|(body, _)| body)
                .expect("Market query subscription should remain inspectable");
            assert!(subscription.contains("InputEvent::Change"));
            assert!(subscription.contains(schedule_call));
            assert!(subscription.contains("InputEvent::PressEnter"));
            assert!(subscription.contains(search_call));
        }
    }

    /// A live market query waits for the typing pause instead of spending one
    /// registry read per character, and a newer edit cancels the older wait.
    #[test]
    fn market_auto_search_waits_for_the_typing_pause() {
        let source = include_str!("management.rs");
        let production = source
            .split_once("\n#[cfg(test)]\nmod tests {")
            .map(|(production, _)| production)
            .expect("management tests should remain inspectable");
        assert!(source.contains("const MARKET_AUTO_SEARCH_DEBOUNCE: Duration"));
        for (scheduler, cancel, request) in [
            (
                "fn schedule_mcp_market_auto_search(",
                "self.cancel_mcp_market_auto_search()",
                "this.request_mcp_market(McpMarketRequest::Search, cx);",
            ),
            (
                "fn schedule_skill_market_auto_search(",
                "self.cancel_skill_market_auto_search()",
                "this.search_skill_market(cx);",
            ),
        ] {
            let body = production
                .split_once(scheduler)
                .and_then(|(_, tail)| tail.split_once("\n    fn "))
                .map(|(body, _)| body)
                .unwrap_or_else(|| panic!("{scheduler} should remain inspectable"));
            assert!(
                body.contains("MARKET_AUTO_SEARCH_DEBOUNCE"),
                "{scheduler} should debounce registry reads"
            );
            assert!(
                body.contains("cx.background_executor()"),
                "{scheduler} should wait off the paint path"
            );
            assert!(
                body.contains(cancel),
                "{scheduler} should cancel the wait it replaces"
            );
            assert!(
                body.contains("auto_search_generation"),
                "{scheduler} should ignore a timer a newer edit overtook"
            );
            assert!(
                body.contains(request),
                "{scheduler} should run the market's own search"
            );
        }
    }

    fn market_entry_for_display() -> vibex_core::McpMarketEntry {
        vibex_core::McpMarketEntry {
            id: "io.example/server".to_string(),
            name: "Example".to_string(),
            description: Some("Does a thing".to_string()),
            homepage: Some("https://example.com".to_string()),
            repository: Some("https://github.com/example/server".to_string()),
            author: Some("io.example".to_string()),
            status: Some("active".to_string()),
            updated_at: Some("2026-07-27T15:34:57.496953Z".to_string()),
            transport: vibex_core::McpServerTransportKind::Stdio,
            command: Some("npx".to_string()),
            args: vec!["-y".to_string(), "example@1.0.0".to_string()],
            url: None,
            env: Vec::new(),
            version: Some("1.0.0".to_string()),
            package_kind: Some("npm".to_string()),
            icon_url: Some("https://cdn.example/icon.png".to_string()),
        }
    }

    /// An entry's own picture is what the card leads with, and a picture that
    /// has not arrived yet must not reflow the grid.
    #[test]
    fn a_market_card_leads_with_the_entrys_own_picture() {
        let shared = include_str!("../../../crates/vibex-management-ui/src/shared.rs");
        let slot = shared
            .split_once("pub fn resource_mark_slot(")
            .and_then(|(_, tail)| tail.split_once("\n/// Maximum number of Agent brand logos"))
            .map(|(body, _)| body)
            .expect("the shared NSH mark slot should remain inspectable");
        assert!(
            slot.contains("image(ImageSrc::from(uri.to_string()))"),
            "the card should draw the picture the entry published"
        );
        assert!(
            slot.contains("svg(fallback_icon)"),
            "an entry without a picture should keep its glyph"
        );
        assert!(slot.contains(".size(px(box_px))"));
        assert!(slot.contains(".items_center()"));
        assert!(slot.contains(".justify_center()"));
        assert!(slot.contains(".rounded(px(radius))"));

        let mcp_market = include_str!("../../../crates/vibex-management-ui/src/mcp/market.rs");
        assert!(
            mcp_market.contains("snap.market_icons"),
            "the MCP market grid should hand the card the picture it already loaded"
        );
        assert!(
            mcp_market.contains("resource_mark_slot(icon_uri, icons::plug(), 36.0, theme)"),
            "the MCP market card should use the 36px shared mark slot"
        );
        let nsh_bridge = include_str!("management/nsh_bridge.rs");
        assert!(
            nsh_bridge.contains("store_market_icon"),
            "the desktop host bridge should cache decoded market icons for NSH"
        );
    }

    /// Config Center requests must not be polled by a GPUI foreground task.
    ///
    /// Every `NativeBackend` management method runs its SQLite, keychain and
    /// `reqwest::blocking` probe work inside the future it returns, so polling
    /// one from the frame thread freezes the window for the whole write. That
    /// is what made "Create Provider" hang the Config Center and then show the
    /// toast late. Each such request now goes through `management_off_thread`,
    /// which starts it on Tokio and hands only the answer back.
    ///
    /// The scan is deliberately statement-level: `cx.spawn` bodies are walked
    /// for an awaited statement that names the backend outside a Tokio spawn
    /// or the bridge. That is exactly the shape the bug had, and a new writer
    /// has to use the same entry point.
    #[test]
    fn config_center_requests_never_block_the_frame() {
        for (name, source) in [
            ("management.rs", include_str!("management.rs")),
            (
                "controller_agents.rs",
                include_str!("management/controller_agents.rs"),
            ),
            (
                "auth_terminal_modal.rs",
                include_str!("management/auth_terminal_modal.rs"),
            ),
            (
                "controller_resources.rs",
                include_str!("management/controller_resources.rs"),
            ),
            ("nsh_bridge.rs", include_str!("management/nsh_bridge.rs")),
            (
                "controller_providers.rs",
                include_str!("management/controller_providers.rs"),
            ),
            (
                "nsh_bridge_providers.rs",
                include_str!("management/nsh_bridge_providers.rs"),
            ),
            (
                "provider_workspace/routes.rs",
                include_str!("management/provider_workspace/routes.rs"),
            ),
        ] {
            let found = backend_awaited_by_foreground_tasks(source);
            assert!(
                found.is_empty(),
                "{name}: run these Config Center requests through \
                 `management_off_thread` instead of polling them in the GPUI \
                 task: {found:#?}"
            );
        }
    }

    /// A Config Center request must survive a caller that walks away.
    ///
    /// `gpui_tokio::Tokio::spawn` wraps the Tokio join handle in a GPUI task
    /// that aborts the Tokio future when it is dropped. Dropping that task to
    /// "fire and forget" therefore cancels the request itself: the answer
    /// channel closes unsent and the caller reads the closed channel as
    /// `management_request_cancelled`. Whether it happened at all depended on
    /// the write winning the race against the abort, which is exactly why
    /// repeating the same action sometimes worked.
    ///
    /// `detach` is the only correct way to drop the handle, so every request
    /// started off-thread — the bridge and the terminal cleanups — has to
    /// detach rather than drop.
    #[test]
    fn off_thread_requests_are_detached_not_aborted() {
        for (name, source) in [
            ("management.rs", include_str!("management.rs")),
            (
                "controller_agents.rs",
                include_str!("management/controller_agents.rs"),
            ),
            (
                "auth_terminal_modal.rs",
                include_str!("management/auth_terminal_modal.rs"),
            ),
            (
                "controller_resources.rs",
                include_str!("management/controller_resources.rs"),
            ),
            ("nsh_bridge.rs", include_str!("management/nsh_bridge.rs")),
            (
                "controller_providers.rs",
                include_str!("management/controller_providers.rs"),
            ),
            (
                "nsh_bridge_providers.rs",
                include_str!("management/nsh_bridge_providers.rs"),
            ),
            (
                "provider_workspace/routes.rs",
                include_str!("management/provider_workspace/routes.rs"),
            ),
        ] {
            let production = source
                .split("\n#[cfg(test)]\nmod tests {")
                .next()
                .unwrap_or(source);
            assert!(
                !production.contains("mem::drop(gpui_tokio::Tokio::spawn")
                    && !production.contains("drop(Tokio::spawn"),
                "{name}: detach a Tokio task instead of dropping it, or the \
                 request it carries is aborted before it answers"
            );
        }

        let source = include_str!("management.rs");
        let bridge = source
            .split_once("fn management_off_thread<")
            .and_then(|(_, tail)| tail.split_once("\n/// Finds Config Center requests"))
            .map(|(body, _)| body)
            .expect("the off-thread bridge should remain inspectable");
        assert!(
            bridge.contains(".detach();"),
            "management_off_thread must detach the Tokio task so a dropped \
             caller cannot cancel the write"
        );
    }

    /// The guard above is only worth its keep if it sees a real violation.
    #[test]
    fn the_frame_block_guard_recognizes_a_violation() {
        let sample = r#"
fn save(cx: &mut Context<Self>) {
    let this = cx.entity();
    self.mutation_task = Some(cx.spawn(async move |_, cx| {
        let outcome = backend
            .management()
            .create_model_provider_profile(MutationRequest::new(request))
            .await;
        this.update(cx, |this, cx| {
            this.mutation = None;
            cx.notify();
        });
    }));
}
"#;
        assert_eq!(backend_awaited_by_foreground_tasks(sample).len(), 1);
    }

    /// Market pictures are read on a blocking worker inside the runtime, so the
    /// request has to start on Tokio. Polling it from the foreground executor
    /// leaves `spawn_blocking` without a reactor and panics the app.
    #[test]
    fn market_pictures_load_on_the_tokio_runtime() {
        let source = include_str!("management.rs");
        let production = source
            .split_once("\n#[cfg(test)]\nmod tests {")
            .map(|(production, _)| production)
            .expect("management tests should remain inspectable");
        for loader in ["fn load_mcp_market_icons(", "fn load_skill_market_icons("] {
            let body = production
                .split_once(loader)
                .and_then(|(_, tail)| tail.split_once("\n    ///"))
                .map(|(body, _)| body)
                .expect("the market picture loader should remain inspectable");
            assert!(
                body.contains("gpui_tokio::Tokio::spawn"),
                "{loader} should start its read on the Tokio runtime"
            );
        }
    }

    /// A Skill card carries what a reader picks it by: its name, the
    /// repository it lives in, its install count, its publisher's mark, and
    /// what it says it does.
    #[test]
    fn a_skill_card_carries_every_element_a_reader_picks_by() {
        let market = include_str!("../../../crates/vibex-management-ui/src/skills/market.rs");
        for element in [
            "entry.name.clone()",
            "entry.source",
            "target.slug.clone()",
            "format_compact_number(entry.installs)",
            ".icon_url",
            "market_summaries",
        ] {
            assert!(
                market.contains(element),
                "the Skill market view lost {element}"
            );
        }
        assert!(
            market.contains("entry.official") || market.contains("entry\n        .official"),
            "the Skill market view lost entry.official"
        );
    }

    /// Pressing the card and pressing its button are one gesture, and pressing
    /// a different control inside the card is not that gesture.
    #[test]
    fn both_market_grids_make_the_whole_card_install() {
        let mcp = include_str!("../../../crates/vibex-management-ui/src/mcp/market.rs");
        let skills = include_str!("../../../crates/vibex-management-ui/src/skills/market.rs");
        for (name, market, command) in [
            ("MCP", mcp, "ManagementCommand::BeginMcpMarketInstall"),
            (
                "Skill",
                skills,
                "ManagementCommand::BeginSkillMarketInstall",
            ),
        ] {
            assert!(
                market.matches(command).count() >= 2,
                "both the {name} card body and its Install button should trigger {command}"
            );
            assert!(
                market.contains("ManagementCommand::OpenExternalUrl"),
                "the {name} card should keep external links separate from install"
            );
        }
    }

    /// The registry publishes a full RFC3339 instant; a card only wants the day.
    #[test]
    fn market_timestamps_reduce_to_a_date() {
        assert_eq!(
            market_timestamp_date("2026-07-27T15:34:57.496953Z").as_deref(),
            Some("2026-07-27")
        );
        assert_eq!(
            market_timestamp_date("2026-07-27").as_deref(),
            Some("2026-07-27")
        );
        // Anything that is not plainly a date is dropped rather than shown raw.
        assert!(market_timestamp_date("").is_none());
        assert!(market_timestamp_date("not a date").is_none());
        assert!(market_timestamp_date("2026/07/27T00:00:00Z").is_none());
    }

    #[test]
    fn market_cards_say_who_published_an_entry_and_what_it_needs() {
        let mut entry = market_entry_for_display();
        let publisher = market_entry_publisher_line(&entry).expect("a publisher line");
        assert!(publisher.contains("io.example"));
        assert!(publisher.contains("2026-07-27"));

        // A variable the registry marked required is called out before the
        // install form is ever opened.
        entry.env = vec![
            vibex_core::MarketEnvRequirement {
                name: "API_KEY".to_string(),
                target: Some(vibex_core::MarketEnvTarget::Env),
                description: None,
                required: true,
                secret: true,
                default_value: None,
                placeholder: None,
            },
            vibex_core::MarketEnvRequirement {
                name: "REGION".to_string(),
                target: Some(vibex_core::MarketEnvTarget::Env),
                description: None,
                required: false,
                secret: false,
                default_value: None,
                placeholder: None,
            },
        ];
        let summary = market_entry_env_summary(&entry).expect("a variable summary");
        assert!(summary.contains('1') && summary.contains('2'), "{summary}");
        assert!(market_entry_env_summary(&market_entry_for_display()).is_none());
    }

    #[test]
    fn market_cards_call_out_at_most_one_state() {
        let entry = market_entry_for_display();
        // A healthy, uninstalled entry says nothing: `active` is the normal
        // state and is not worth a tag.
        assert_eq!(market_entry_state(&entry, false), None);
        assert_eq!(
            market_entry_state(&entry, true),
            Some(MarketEntryState::Installed)
        );

        // The publisher's lifecycle outranks the local install, because a
        // deprecated server is exactly where "you already have this" matters
        // less than "it is deprecated".
        let mut deprecated = market_entry_for_display();
        deprecated.status = Some("deprecated".to_string());
        assert_eq!(
            market_entry_state(&deprecated, true),
            Some(MarketEntryState::Deprecated)
        );
        // The lifecycle tags are the ones that shout; "installed" stays quiet.
        assert_ne!(
            MarketEntryState::Installed.label(),
            MarketEntryState::Deprecated.label()
        );

        let mut deleted = market_entry_for_display();
        deleted.status = Some("deleted".to_string());
        assert_eq!(
            market_entry_state(&deleted, false),
            Some(MarketEntryState::Removed)
        );

        // Classification and metadata are separate lanes: what published the
        // launcher and which version it pins never become tags.
        assert_eq!(
            market_entry_meta_line(&entry).as_deref(),
            Some("npm · 1.0.0")
        );
        let mut remote = market_entry_for_display();
        remote.package_kind = Some("remote".to_string());
        remote.version = None;
        assert_eq!(market_entry_meta_line(&remote), None);
    }

    /// The card's own contract, asserted against its NSH source.
    #[test]
    fn market_card_stays_a_chooser_rather_than_a_container() {
        let shared = include_str!("../../../crates/vibex-management-ui/src/shared.rs");
        let card_frame = shared
            .split_once("pub fn catalog_card_frame(")
            .and_then(|(_, tail)| tail.split_once("\n/// Standard 2-line clamped description"))
            .map(|(body, _)| body)
            .expect("shared catalog_card_frame should remain inspectable");
        assert!(
            card_frame.contains("workbench_card(theme)")
                && card_frame.contains(".on_press(on_open)"),
            "catalog_card_frame must build a pressable workbench_card chooser"
        );
        assert!(
            card_frame.contains("FontWeight::SEMIBOLD") && card_frame.contains(".truncate()"),
            "catalog_card_frame title should outrank body text and truncate cleanly"
        );

        for (name, source) in [
            (
                "MCP",
                include_str!("../../../crates/vibex-management-ui/src/mcp/market.rs"),
            ),
            (
                "Skill",
                include_str!("../../../crates/vibex-management-ui/src/skills/market.rs"),
            ),
        ] {
            assert!(
                source.contains("catalog_card_frame("),
                "{name} catalog card must use the shared catalog_card_frame chooser primitive"
            );
            assert!(
                source.contains("card_grid("),
                "{name} catalog must lay out cards inside the adaptive 1–3 column card_grid"
            );
            assert!(
                source.contains("clamp_card_summary("),
                "{name} catalog card should clamp summary lines without vertical clipping"
            );
        }
    }

    #[test]
    fn market_grids_page_the_whole_result_set() {
        let source = include_str!("management.rs");
        let mcp = include_str!("../../../crates/vibex-management-ui/src/mcp/market.rs");
        let skills = include_str!("../../../crates/vibex-management-ui/src/skills/market.rs");

        // The registry is asked for one page at a time, so the view never cuts
        // a page out of a window it fetched: the count it pages through is the
        // registry's own match count.
        assert!(
            mcp.contains("mcp.market_total"),
            "the MCP pager should count what the registry matched"
        );
        assert!(
            !mcp.contains("market_page_slice("),
            "the MCP market should not slice a fetched window: it pages the registry"
        );
        let request = source
            .split_once("    fn request_mcp_market(")
            .and_then(|(_, tail)| {
                tail.split_once("\n    /// Load the picture of every market entry")
            })
            .map(|(body, _)| body)
            .expect("request_mcp_market should remain inspectable");
        assert!(
            request.contains("offset: Some("),
            "the MCP request should address the page by offset"
        );
        assert!(
            request.contains("limit: Some(MARKET_PAGE_SIZE as u32)"),
            "the MCP request should ask for exactly one page"
        );
        assert!(
            request.contains("cursor,"),
            "a page past the first should carry the registry's cursor"
        );
        assert!(
            request.contains("MarketTransportFilter::request_filter"),
            "the transport filter belongs to the request, or paging under it would leave holes"
        );

        // The Skill market fetches one window and pages through it locally.
        assert!(
            skills.contains("market_page_slice("),
            "the Skill market should page the window it fetched"
        );

        for (open, render) in [("MCP market", mcp), ("Skill market", skills)] {
            assert!(
                render.contains("pagination_bar("),
                "{open} should draw the shared NSH pager under its grid"
            );
            assert!(
                render.contains("scroll()"),
                "{open} should own its scrollable grid viewport"
            );
            assert!(!render.contains("Show more"), "{open} still reveals more");
        }
    }

    pub(super) fn provider_options(entries: &[(&str, &str)]) -> vibex_core::ProviderOptions {
        vibex_core::ProviderOptions {
            schema_version: 1,
            entries: entries
                .iter()
                .map(|(key, value)| vibex_core::ProviderBindingMetadata {
                    key: (*key).to_string(),
                    value: (*value).to_string(),
                })
                .collect(),
        }
    }

    pub(super) fn native_import_item(
        id: &str,
        source: vibex_core::ProviderNativeImportSource,
        agent_id: &AgentId,
        status: vibex_core::ProviderNativeImportItemStatus,
        options: vibex_core::ProviderOptions,
    ) -> vibex_core::ProviderNativeImportItem {
        vibex_core::ProviderNativeImportItem {
            import_item_id: vibex_core::RequestId::parse(id).expect("valid import item id"),
            source,
            provider_kind: ProviderKind::Codex,
            agent_id: Some(agent_id.clone()),
            display_name: id.to_string(),
            account_alias: None,
            base_url: None,
            default_model: None,
            small_model: None,
            large_model: None,
            configured_models: Vec::new(),
            reasoning_effort: None,
            provider_options: options,
            secret_references: Vec::new(),
            status,
            redacted_fields: Vec::new(),
            diagnostics: Vec::new(),
        }
    }

    #[test]
    fn management_feedback_uses_a_top_centered_click_dismissable_autohide_notification() {
        let source = include_str!("management.rs");
        let presentation = source
            .split_once("    fn present_feedback(")
            .and_then(|(_, tail)| tail.split_once("\n    fn open_mcp_import("))
            .map(|(body, _)| body)
            .expect("management feedback presenter should remain inspectable");

        assert!(
            presentation
                .contains("Theme::global_mut(cx).notification.placement = Anchor::TopCenter;")
        );
        assert!(presentation.contains("hint_notification("));
        assert!(presentation.contains("NotificationType::Info"));
        assert!(presentation.contains("NotificationType::Error"));
        assert!(presentation.contains("let agent_auth_error = self.agent_auth_error.take();"));
        assert!(presentation.contains(".id::<ManagementCenterFeedbackNotification>()"));
        assert!(presentation.contains(".autohide(true)"));
        assert!(presentation.contains("hint_layer::push("));

        let renderer = source
            .split_once("impl Render for ManagementCenter {")
            .and_then(|(_, tail)| tail.split_once("\nfn management_primary_section("))
            .map(|(body, _)| body)
            .expect("management renderer should remain inspectable");
        assert!(renderer.contains("self.present_feedback(window, cx);"));
        assert!(renderer.contains("self.render_nsh_surface(window, cx)"));
        assert!(!renderer.contains(".bottom_4()"));
    }

    #[test]
    fn format_agent_auth_error_surfaces_rpc_message_without_duplication_across_locales() {
        let rpc_detail = "This client is no longer supported for Gemini Code Assist for individuals.\n\nSet GOOGLE_CLOUD_PROJECT.";
        let diagnostic_only =
            crate::app::remote_error_into_vibex(vibex_backend::BackendError::from(
                VibexError::provider("acp_rpc_error", "ACP agent returned a JSON-RPC error")
                    .with_diagnostic("rpcMessage", rpc_detail),
            ));
        let formatted = format_agent_auth_error(&diagnostic_only);
        assert_eq!(
            formatted,
            format!("acp_rpc_error: ACP agent returned a JSON-RPC error\n\n{rpc_detail}")
        );
        assert_eq!(
            locale::localize_error_message_for(ResolvedLocale::ZhCn, &formatted),
            format!("acp_rpc_error: ACP Agent 返回了 JSON-RPC 错误\n\n{rpc_detail}")
        );
        assert_eq!(
            locale::localize_error_message_for(ResolvedLocale::ZhTw, &formatted),
            format!("acp_rpc_error: ACP Agent 傳回了 JSON-RPC 錯誤\n\n{rpc_detail}")
        );
        assert_eq!(
            locale::localize_error_message_for(ResolvedLocale::En, &formatted),
            formatted
        );

        let already_embedded =
            crate::app::remote_error_into_vibex(vibex_backend::BackendError::from(
                VibexError::provider(
                    "acp_rpc_error",
                    format!("ACP agent returned a JSON-RPC error\n\n{rpc_detail}"),
                )
                .with_diagnostic("rpcMessage", rpc_detail),
            ));
        assert_eq!(format_agent_auth_error(&already_embedded), formatted);
    }

    #[test]
    fn management_sections_collapse_into_tauri_primary_navigation() {
        assert_eq!(
            management_primary_section(ManagementSection::ModelProviders),
            ManagementSection::Agents
        );
        // The gateway is the pinned row of the Providers page, not a top-level
        // section. A cursor stored on the old page resolves to the page that
        // now owns the row.
        assert_eq!(
            management_primary_section(ManagementSection::Gateway),
            ManagementSection::Providers
        );
        assert!(
            !ManagementSection::ALL.contains(&ManagementSection::Gateway),
            "the gateway must not be a navigable section"
        );
        assert_eq!(
            ManagementSection::from_key("gateway"),
            Some(ManagementSection::Gateway),
            "an old stored cursor still has to resolve"
        );
        assert_eq!(
            management_primary_section(ManagementSection::Mcp),
            ManagementSection::Mcp
        );
        assert_eq!(
            management_primary_section(ManagementSection::Skills),
            ManagementSection::Skills
        );
        assert_eq!(
            management_primary_section(ManagementSection::PromptsHooks),
            ManagementSection::PromptsHooks
        );
        assert_eq!(
            management_primary_section(ManagementSection::Plugins),
            ManagementSection::Plugins
        );
        // Removed legacy hidden sections normalize safely to Agents while
        // preserving enum deserialization compatibility.
        for section in [
            ManagementSection::Advanced,
            ManagementSection::Scheduled,
            ManagementSection::Automation,
            ManagementSection::Recovery,
        ] {
            assert_eq!(
                management_primary_section(section),
                ManagementSection::Agents
            );
        }
    }

    #[test]
    fn management_primary_navigation_hides_advanced() {
        let nav_ui = include_str!("../../../crates/vibex-management-ui/src/nav.rs");

        assert!(nav_ui.contains("ManagementSection::Agents"));
        assert!(nav_ui.contains("ManagementSection::Providers"));
        assert!(nav_ui.contains("ManagementSection::Mcp"));
        assert!(nav_ui.contains("ManagementSection::Skills"));
        assert!(nav_ui.contains("ManagementSection::PromptsHooks"));
        assert!(nav_ui.contains("ManagementSection::Plugins"));
        assert!(!nav_ui.contains("ManagementSection::Advanced"));
        assert!(!nav_ui.contains("ManagementSection::Scheduled"));
        assert!(!nav_ui.contains("ManagementSection::Automation"));
        assert!(!nav_ui.contains("ManagementSection::Recovery"));
    }

    #[gpui::test]
    fn entering_mcp_and_skill_sections_opens_their_markets(cx: &mut gpui::TestAppContext) {
        cx.update(gpui_component::init);
        let (center, cx) = cx.add_window_view(ManagementCenter::new);

        center.update(cx, |center, cx| {
            assert!(center.select_section(ManagementSection::Mcp, false, cx));
        });
        assert!(center.read_with(cx, |center, _| center.mcp_market_open));

        center.update(cx, |center, cx| {
            assert!(center.select_section(ManagementSection::Skills, false, cx));
        });
        assert!(center.read_with(cx, |center, _| center.skill_market_open));
    }

    /// A mutation response is a complete record, so the list can show it
    /// immediately instead of waiting for the next snapshot.
    #[test]
    fn a_mutation_result_is_upserted_into_the_visible_list() {
        let mut prompts = Vec::new();
        let mut prompt = vibex_core::Prompt {
            id: vibex_core::PromptId::parse("prompt_upsert_probe").expect("fixture id"),
            display_name: "Reusable prompt".into(),
            kind: vibex_core::PromptKind::ReusablePrompt,
            status: vibex_core::PromptStatus::Enabled,
            scope_kind: vibex_core::PromptScopeKind::User,
            project_id: None,
            workspace_id: None,
            body: "Review this workspace.".into(),
            description: None,
            tags: Vec::new(),
            created_at_ms: 0,
            updated_at_ms: 0,
            deleted_at_ms: None,
        };
        upsert_prompt(&mut prompts, &prompt);
        prompt.display_name = "Edited prompt".into();
        upsert_prompt(&mut prompts, &prompt);
        assert_eq!(prompts.len(), 1, "the same record must not be duplicated");
        assert_eq!(prompts[0].display_name, "Edited prompt");

        let mut providers = Vec::new();
        let provider = vibex_core::ModelProviderProfile {
            display_name: "DeepSeek".into(),
            ..Default::default()
        };
        upsert_shared_provider(&mut providers, provider.clone());
        upsert_shared_provider(&mut providers, provider);
        assert_eq!(providers.len(), 1, "the Provider is replaced in place");
        assert_eq!(providers[0].display_name, "DeepSeek");
    }

    /// A mutation refresh must not sit behind the version probe that the first
    /// load runs. Once the content is on screen, the fast stage is enough.
    #[test]
    fn a_config_center_refresh_preempts_the_authoritative_probe() {
        let source = include_str!("management.rs");
        let refresh = source
            .split_once("    pub fn refresh(")
            .and_then(|(_, tail)| tail.split_once("    /// Reports that this authority"))
            .map(|(body, _)| body)
            .expect("Config Center refresh should remain inspectable");
        assert!(refresh.contains("if self.details_ready"));
        assert!(refresh.contains("ManagementRefreshStage::Authoritative"));
        assert!(refresh.contains("self.start_fast_snapshot(cx)"));
        assert!(refresh.contains("self.refresh_pending = true"));

        let content = source
            .split_once("    fn start_fast_snapshot(")
            .and_then(|(_, tail)| tail.split_once("    fn start_full_refresh("))
            .map(|(body, _)| body)
            .expect("the content stage should remain inspectable");
        assert!(content.contains("this.refresh(cx)"));
        assert!(content.contains("this.start_full_refresh(cx)"));
        assert!(content.contains("refresh_full_after_content"));
    }

    /// Saving a Prompt has to leave its tab clean, so the editor compares the
    /// form with the record it belongs to instead of latching a flag the save
    /// path can forget to clear.
    #[test]
    fn prompt_draft_is_measured_against_the_record_it_edits() {
        let saved = vibex_core::Prompt {
            id: vibex_core::PromptId::parse("prompt_draft_probe").expect("fixture id"),
            // The defaults `Save` fills blank fields with, so the blank form
            // asserted below is this record rather than a change to it.
            display_name: "Reusable prompt".into(),
            kind: vibex_core::PromptKind::ReusablePrompt,
            status: vibex_core::PromptStatus::Enabled,
            scope_kind: vibex_core::PromptScopeKind::User,
            project_id: None,
            workspace_id: None,
            body: "Review this workspace.".into(),
            description: None,
            tags: Vec::new(),
            created_at_ms: 0,
            updated_at_ms: 0,
            deleted_at_ms: None,
        };
        let locale = ResolvedLocale::En;

        // The form the save just submitted: the same text, so nothing is left
        // unsaved and switching tabs must not ask to discard it.
        assert!(!prompt_draft_differs_from(
            Some(&saved),
            "Reusable prompt",
            "Review this workspace.",
            locale
        ));
        // `Save` trims, and fills blank fields with the record's defaults, so
        // neither counts as a change the user still has to store.
        assert!(!prompt_draft_differs_from(
            Some(&saved),
            "  Reusable prompt  ",
            "Review this workspace.\n",
            locale
        ));
        assert!(!prompt_draft_differs_from(Some(&saved), "", "", locale));
        // An edited body or name is still a draft.
        assert!(prompt_draft_differs_from(
            Some(&saved),
            "Reusable prompt",
            "Review this workspace twice.",
            locale
        ));
        assert!(prompt_draft_differs_from(
            Some(&saved),
            "Reference",
            "Review this workspace.",
            locale
        ));
        // A Prompt that has not been created yet holds a draft as soon as it
        // has any text, and none while its fields are still blank.
        assert!(!prompt_draft_differs_from(None, "  ", "", locale));
        assert!(prompt_draft_differs_from(None, "", "Check this.", locale));

        // Saved prompts with trailing newlines, CRLF endings, or empty bodies
        // must not look dirty when loaded verbatim into the editor.
        let mut with_newline = saved.clone();
        with_newline.body = "# Summarize\n\nReview this workspace.\n".into();
        assert!(!prompt_draft_differs_from(
            Some(&with_newline),
            &with_newline.display_name,
            &with_newline.body,
            locale
        ));
        let mut with_crlf = saved.clone();
        with_crlf.body = "First\r\nSecond\r\n".into();
        assert!(!prompt_draft_differs_from(
            Some(&with_crlf),
            &with_crlf.display_name,
            "First\nSecond\n",
            locale
        ));
        let mut empty_body = saved;
        empty_body.body.clear();
        assert!(!prompt_draft_differs_from(
            Some(&empty_body),
            &empty_body.display_name,
            "",
            locale
        ));
    }

    /// Quick phrases are owned by the NSH Prompts section while the removed
    /// legacy hidden Advanced/Hooks GPUI renderers stay deleted.
    #[test]
    fn prompts_tab_owns_the_prompt_card_and_advanced_keeps_hooks() {
        let source = include_str!("management.rs");
        let production = source
            .split_once("\n#[cfg(test)]\nmod tests {")
            .map(|(production, _)| production)
            .expect("management tests should remain inspectable");
        let nsh_bridge = include_str!("management/nsh_bridge.rs");
        assert!(
            nsh_bridge.contains("ManagementSection::PromptsHooks"),
            "NSH bridge should own the Prompts section"
        );
        let prompts_ui = include_str!("../../../crates/vibex-management-ui/src/prompts/mod.rs");
        assert!(
            prompts_ui.contains("pub fn render_prompts_detail(")
                && prompts_ui.contains("pub fn render_prompts_sidebar("),
            "vibex-management-ui should own the Prompt sidebar and detail editor"
        );
        assert!(
            !production.contains("fn render_advanced(")
                && !production.contains("fn render_hooks_card("),
            "removed legacy hidden Advanced/Hooks GPUI renderers must not return"
        );
    }

    /// Prompts are listed the way MCP servers and Skills are: one card per
    /// record in the sidebar, and the body for the record it selects.
    #[test]
    fn prompt_sidebar_lists_prompts_like_every_other_resource() {
        let prompts_ui = include_str!("../../../crates/vibex-management-ui/src/prompts/mod.rs");
        let sidebar = prompts_ui
            .split_once("pub fn render_prompts_sidebar(")
            .and_then(|(_, tail)| tail.split_once("\npub fn render_prompts_detail("))
            .map(|(body, _)| body)
            .expect("the NSH prompts sidebar should remain inspectable");
        assert!(sidebar.contains("ManagementCommand::SelectPrompt"));
        assert!(sidebar.contains("prompt_body_preview("));
        assert!(sidebar.contains("search_bar("));
        assert!(sidebar.contains("ManagementCommand::NewPrompt"));

        let editor = prompts_ui
            .split_once("pub fn render_prompts_detail(")
            .map(|(_, tail)| tail)
            .expect("the NSH prompt editor should remain inspectable");
        assert!(editor.contains("ManagementCommand::SavePrompt"));
        assert!(editor.contains(".multiline(true)"));
        assert!(editor.contains("on_key_with("));
        // The sidebar owns the list, so the body must not draw a second copy.
        assert!(!editor.contains("ManagementCommand::SelectPrompt"));

        let controller = include_str!("management/controller_resources.rs");
        assert!(controller.contains("ManagementCommand::NewPrompt"));
        assert!(controller.contains("ManagementCommand::SavePrompt"));
    }

    /// MCP servers and Skills are delivered through each Agent's own channel,
    /// so neither resource page hosts a native-export card of its own.
    #[test]
    fn resource_pages_do_not_own_native_export_cards() {
        let source = include_str!("management.rs");
        let production = source
            .split_once("\n#[cfg(test)]\nmod tests {")
            .map(|(production, _)| production)
            .expect("management tests should remain inspectable");
        let mcp = include_str!("../../../crates/vibex-management-ui/src/mcp/mod.rs");
        let skills = include_str!("../../../crates/vibex-management-ui/src/skills/mod.rs");

        assert!(!mcp.contains("render_native_export_card("));
        assert!(!skills.contains("render_native_export_card("));
        assert!(!production.contains("ManagementResourceExport"));
        assert!(!production.contains("resource_export_agent_id"));
    }

    /// Remote access and its paired devices live in the mobile pairing dialog
    /// now, so the Config Center must not grow a second copy of them.
    #[test]
    fn config_center_no_longer_renders_remote_device_management() {
        // The assertions below name the removed symbols, so they are checked
        // against the production source only.
        let source = include_str!("management.rs");
        let production = source
            .split_once("\n#[cfg(test)]\nmod tests {")
            .map(|(production, _)| production)
            .expect("management tests should remain inspectable");
        assert!(!production.contains("ManagementSection::Relay"));
        assert!(!production.contains("Remote access and devices"));
        assert!(!production.contains("revoke-device-"));
        assert!(!production.contains("ManagementMutation::RemoteRevoke"));

        let pairing = include_str!("remote_access_pairing.rs");
        let pairing_production = pairing
            .split_once("\n#[cfg(test)]\nmod tests {")
            .map(|(production, _)| production)
            .expect("pairing tests should remain inspectable");
        assert!(pairing_production.contains("MobilePairingPage::Devices"));
        assert!(pairing_production.contains("MobilePairingCommand::RevokeDevice("));
        assert!(pairing_production.contains("MobilePairingCommand::DeleteDevice("));
    }

    #[test]
    fn management_primary_navigation_keeps_each_tab_caption_visible() {
        let nav_ui = include_str!("../../../crates/vibex-management-ui/src/nav.rs");
        assert!(nav_ui.contains("text(entry.label)"));
        assert!(nav_ui.contains("i18n::nav_agents_label(locale)"));
        assert!(nav_ui.contains("i18n::nav_providers_label(locale)"));
        assert!(nav_ui.contains("i18n::nav_mcp_label(locale)"));
        assert!(nav_ui.contains("i18n::nav_skills_label(locale)"));
        assert!(nav_ui.contains("i18n::nav_prompts_label(locale)"));
    }

    /// The unified NSH shell fills the window width and height and clamps
    /// `min_h(0)` on flex panes so inner scroll containers stay bounded.
    #[test]
    fn the_pane_that_does_not_scroll_still_fills_the_window() {
        let lib_ui = include_str!("../../../crates/vibex-management-ui/src/lib.rs");
        assert!(lib_ui.contains(".size_full()"));
        assert!(lib_ui.contains(".flex_1()"));
        assert!(lib_ui.contains(".min_h(px(0.0))"));
    }

    /// The Prompt body fills the remaining viewport height (with a minimum floor),
    /// so a bigger window gives the editor more rows instead of leaving it at a fixed box.
    #[test]
    fn the_prompt_editor_is_as_tall_as_the_interface() {
        let prompts_ui = include_str!("../../../crates/vibex-management-ui/src/prompts/mod.rs");
        let body_editor = prompts_ui
            .split_once("let body_editor = view()")
            .and_then(|(_, tail)| tail.split_once("\n    // Scoped Cmd/Ctrl+S save shortcut"))
            .map(|(body, _)| body)
            .expect("the NSH prompt body editor should remain inspectable");
        assert!(body_editor.contains(".flex_1()"));
        assert!(body_editor.contains(".min_h(px(160.0))"));
        assert!(body_editor.contains(".multiline(true)"));
        assert!(body_editor.contains(".size_full()"));
    }

    #[test]
    fn provider_default_scope_tracks_workspace_context() {
        let global = management_provider_default_scope(None);
        assert_eq!(global.kind, vibex_core::ProviderDefaultScopeKind::Global);
        assert!(global.project_id.is_none());
        assert!(global.workspace_id.is_none());

        let workspace_id =
            vibex_core::WorkspaceId::parse("workspace_management").expect("valid workspace id");
        let workspace = management_provider_default_scope(Some(workspace_id.clone()));
        assert_eq!(
            workspace.kind,
            vibex_core::ProviderDefaultScopeKind::Workspace
        );
        assert!(workspace.project_id.is_none());
        assert_eq!(workspace.workspace_id, Some(workspace_id));
    }

    #[test]
    fn scoped_provider_default_overrides_global_list_marker() {
        let global_profile = vibex_core::ProviderProfile::local_default(ProviderKind::Codex);
        let mut workspace_profile = global_profile.clone();
        workspace_profile.id = vibex_core::ProviderProfileId::parse("provider_workspace")
            .expect("valid Provider profile id");
        workspace_profile.display_name = "Workspace Provider".into();

        let states = agent_provider_profile_states(
            global_profile.agent_id.as_str(),
            vec![global_profile.clone(), workspace_profile.clone()],
            Some(&workspace_profile.id),
        );
        assert_eq!(states.len(), 2);
        assert!(states.iter().any(|state| {
            state.profile_id == workspace_profile.id.as_str() && state.is_default
        }));
        assert!(
            states.iter().any(|state| {
                state.profile_id == global_profile.id.as_str() && !state.is_default
            })
        );
    }

    #[test]
    fn resource_agent_matrix_updates_preserve_other_assignments() {
        let codex = AgentId::parse("codex").expect("valid Agent id");
        let claude = AgentId::parse("claude").expect("valid Agent id");
        let mcp = updated_mcp_agent_matrix(
            vec![vibex_core::McpServerAgentMatrix {
                agent_id: claude.clone(),
                enabled: true,
                source_kind: vibex_core::ResourceAgentMatrixSourceKind::NativeImport,
                updated_at_ms: 1,
            }],
            codex.clone(),
            true,
        );
        assert_eq!(mcp.len(), 2);
        assert!(
            mcp.iter()
                .any(|entry| entry.agent_id == claude && entry.enabled)
        );
        assert!(
            mcp.iter()
                .any(|entry| entry.agent_id == codex && entry.enabled)
        );
        let mcp = updated_mcp_agent_matrix(mcp, claude.clone(), false);
        assert!(mcp.iter().any(|entry| {
            entry.agent_id == claude
                && !entry.enabled
                && entry.source_kind == vibex_core::ResourceAgentMatrixSourceKind::NativeImport
        }));

        let claude = AgentId::parse("claude").expect("valid Agent id");
        let skill = updated_skill_agent_matrix(
            vec![vibex_core::SkillAgentMatrix {
                agent_id: claude.clone(),
                enabled: true,
                source_kind: vibex_core::ResourceAgentMatrixSourceKind::NativeImport,
                updated_at_ms: 1,
            }],
            AgentId::parse("codex").expect("valid Agent id"),
            true,
        );
        assert_eq!(skill.len(), 2);
        let skill = updated_skill_agent_matrix(skill, claude.clone(), false);
        assert!(skill.iter().any(|entry| {
            entry.agent_id == claude
                && !entry.enabled
                && entry.source_kind == vibex_core::ResourceAgentMatrixSourceKind::NativeImport
        }));
    }

    /// The market shortcuts answer for every Agent in one write, not one
    /// request per capsule, and keep the provenance each entry already had.
    #[test]
    fn agent_scope_shortcuts_update_every_matrix_entry() {
        let codex = AgentId::parse("codex").expect("valid Agent id");
        let claude = AgentId::parse("claude").expect("valid Agent id");
        let mcp = updated_mcp_agent_matrix_all(
            vec![vibex_core::McpServerAgentMatrix {
                agent_id: claude.clone(),
                enabled: false,
                source_kind: vibex_core::ResourceAgentMatrixSourceKind::NativeImport,
                updated_at_ms: 1,
            }],
            vec![codex.clone(), claude.clone()],
            true,
        );
        assert_eq!(mcp.len(), 2);
        assert!(mcp.iter().all(|entry| entry.enabled));
        assert!(mcp.iter().any(|entry| {
            entry.agent_id == claude
                && entry.source_kind == vibex_core::ResourceAgentMatrixSourceKind::NativeImport
        }));
        let mcp = updated_mcp_agent_matrix_all(mcp, vec![codex.clone(), claude.clone()], false);
        assert!(mcp.iter().all(|entry| !entry.enabled));

        let skill = updated_skill_agent_matrix_all(
            vec![vibex_core::SkillAgentMatrix {
                agent_id: claude.clone(),
                enabled: true,
                source_kind: vibex_core::ResourceAgentMatrixSourceKind::NativeImport,
                updated_at_ms: 1,
            }],
            vec![codex.clone(), claude.clone()],
            false,
        );
        assert_eq!(skill.len(), 2);
        assert!(skill.iter().all(|entry| !entry.enabled));
        assert!(skill.iter().any(|entry| {
            entry.agent_id == claude
                && entry.source_kind == vibex_core::ResourceAgentMatrixSourceKind::NativeImport
        }));
    }

    /// Every Agent audience offers the same two shortcuts, and each one routes
    /// through the one write its resource owns rather than writing per capsule.
    #[test]
    fn every_agent_audience_offers_enable_all_and_disable_all() {
        let source = include_str!("management.rs")
            .split_once("\n#[cfg(test)]\nmod tests {")
            .map(|(body, _)| body)
            .expect("management.rs production source should remain inspectable");
        assert!(
            !source.contains("fn management_agent_scope_actions("),
            "legacy GPUI management_agent_scope_actions was retired by the NSH migration"
        );
        assert!(source.contains("fn set_mcp_agent_matrix_all("));
        assert!(source.contains("fn set_skill_agent_matrix_all("));
        assert!(source.contains("updated_mcp_agent_matrix_all("));
        assert!(source.contains("updated_skill_agent_matrix_all("));

        let shared = include_str!("../../../crates/vibex-management-ui/src/shared.rs");
        let matrix = shared
            .split_once("pub fn agent_enablement_matrix_card(")
            .and_then(|(_, tail)| tail.split_once("\n/// Normalized candidate row"))
            .map(|(body, _)| body)
            .expect("the shared NSH Agent enablement matrix card should remain inspectable");
        assert!(matrix.contains("\"Enable all\""));
        assert!(matrix.contains("\"Disable all\""));
        for (name, surface) in [
            (
                "MCP detail",
                include_str!("../../../crates/vibex-management-ui/src/mcp/mod.rs"),
            ),
            (
                "MCP market",
                include_str!("../../../crates/vibex-management-ui/src/mcp/market.rs"),
            ),
            (
                "Skills detail",
                include_str!("../../../crates/vibex-management-ui/src/skills/mod.rs"),
            ),
            (
                "Skills market",
                include_str!("../../../crates/vibex-management-ui/src/skills/market.rs"),
            ),
        ] {
            assert!(
                surface.contains("agent_enablement_matrix_card("),
                "{name} must offer the shared Agent scope shortcuts"
            );
        }
        let controller = include_str!("management/controller_resources.rs");
        assert!(controller.contains("ManagementCommand::SetMcpAllAgentsEnabled"));
        assert!(controller.contains("ManagementCommand::SetSkillAllAgentsEnabled"));
    }

    /// Every per-Agent feature in the Config Center asks "which Agents?" with
    /// the same control: a capsule carrying the Agent's logo and name, filled
    /// when the feature is on for it and clicked to change that answer.
    ///
    /// A switch can only answer for one Agent, and a settings row per Agent
    /// turns a short audience into a column of indistinguishable toggles. The
    /// capsule also carries the Agent's own name, so the state reads without a
    /// second "Enabled" column.
    #[test]
    fn per_agent_features_are_chosen_with_logo_capsules() {
        let mod_ui = include_str!("../../../crates/vibex-management-ui/src/providers/mod.rs");
        let badges_ui = include_str!("../../../crates/vibex-nsh-ui/src/controls/badges.rs");
        assert!(mod_ui.contains("agent_capsule("));
        assert!(badges_ui.contains("icons::agent_brand_logo("));
        assert!(badges_ui.contains("icons::star_filled()"));
        assert!(badges_ui.contains("icons::star()"));
        assert!(mod_ui.contains("ManagementCommand::BindSharedProviderAgent"));
        assert!(mod_ui.contains("ManagementCommand::BindRouteGroupAgent"));
        assert!(mod_ui.contains("ManagementCommand::SetAgentDefaultSharedProvider"));
        assert!(mod_ui.contains("ManagementCommand::SetAgentDefaultRouteGroupSource"));
    }

    #[test]
    fn native_import_rejects_parse_blocked_candidates() {
        assert!(native_import_status_is_eligible(
            vibex_core::ProviderNativeImportItemStatus::Importable
        ));
        assert!(native_import_status_is_eligible(
            vibex_core::ProviderNativeImportItemStatus::NeedsSecretSetup
        ));
        assert!(native_import_status_is_eligible(
            vibex_core::ProviderNativeImportItemStatus::Partial
        ));
        assert!(!native_import_status_is_eligible(
            vibex_core::ProviderNativeImportItemStatus::BlockedByParseError
        ));
    }

    #[test]
    fn import_candidates_dedupe_by_item_id_and_skip_imported_profiles() {
        let codex = AgentId::parse("codex").expect("valid Agent id");
        let claude = AgentId::parse("claude").expect("valid Agent id");
        let imported_identity = provider_options(&[
            (PROVIDER_OPTION_CC_SWITCH_DB_PATH, "/tmp/cc-switch.db"),
            (PROVIDER_OPTION_CC_SWITCH_PROVIDER_ID, "already-imported"),
            (PROVIDER_OPTION_CC_SWITCH_APP_TYPE, "codex"),
        ]);
        let mut imported_profile = vibex_core::ProviderProfile::local_default(ProviderKind::Codex);
        imported_profile.provider_options = imported_identity.clone();

        let pending_options = provider_options(&[
            (PROVIDER_OPTION_CC_SWITCH_DB_PATH, "/tmp/cc-switch.db"),
            (PROVIDER_OPTION_CC_SWITCH_PROVIDER_ID, "pending"),
            (PROVIDER_OPTION_CC_SWITCH_APP_TYPE, "codex"),
        ]);
        let fallback_source_options = provider_options(&[
            (PROVIDER_OPTION_NATIVE_SOURCE, "cc-switch"),
            (PROVIDER_OPTION_CC_SWITCH_DB_PATH, "/tmp/cc-switch.db"),
            (PROVIDER_OPTION_CC_SWITCH_PROVIDER_ID, "fallback-source"),
            (PROVIDER_OPTION_CC_SWITCH_APP_TYPE, "codex"),
        ]);
        let preview = vibex_core::ProviderNativeImportPreview {
            preview_id: vibex_core::RequestId::parse("request_preview").expect("valid preview id"),
            sources: vec![vibex_core::ProviderNativeImportSource::CcSwitch],
            files: Vec::new(),
            items: vec![
                native_import_item(
                    "request_imported",
                    vibex_core::ProviderNativeImportSource::CcSwitch,
                    &codex,
                    vibex_core::ProviderNativeImportItemStatus::Importable,
                    imported_identity,
                ),
                native_import_item(
                    "request_pending",
                    vibex_core::ProviderNativeImportSource::CcSwitch,
                    &codex,
                    vibex_core::ProviderNativeImportItemStatus::NeedsSecretSetup,
                    pending_options.clone(),
                ),
                native_import_item(
                    "request_pending",
                    vibex_core::ProviderNativeImportSource::CcSwitch,
                    &codex,
                    vibex_core::ProviderNativeImportItemStatus::Partial,
                    pending_options.clone(),
                ),
                native_import_item(
                    "request_blocked",
                    vibex_core::ProviderNativeImportSource::CcSwitch,
                    &codex,
                    vibex_core::ProviderNativeImportItemStatus::BlockedByParseError,
                    pending_options.clone(),
                ),
                native_import_item(
                    "request_other_agent",
                    vibex_core::ProviderNativeImportSource::CcSwitch,
                    &claude,
                    vibex_core::ProviderNativeImportItemStatus::Importable,
                    pending_options,
                ),
                native_import_item(
                    "request_fallback_source",
                    vibex_core::ProviderNativeImportSource::Codex,
                    &codex,
                    vibex_core::ProviderNativeImportItemStatus::Importable,
                    fallback_source_options,
                ),
            ],
            diagnostics: Vec::new(),
            created_at_ms: 1,
        };

        let ids = pending_native_import_item_ids(&preview, &[imported_profile], &codex)
            .into_iter()
            .map(|id| id.into_string())
            .collect::<Vec<_>>();
        assert_eq!(ids, vec!["request_pending", "request_fallback_source"]);
    }

    /// The list-level import lists what it found and writes only what the
    /// reader leaves checked.
    ///
    /// The old command wrote every candidate on one click. Every importable
    /// item across the import-capable Agents is therefore the picker's list,
    /// and the items already on this machine or blocked by a parse error are
    /// not offered at all.
    #[test]
    fn the_list_import_offers_its_candidates_and_writes_only_the_checked_ones() {
        let codex = AgentId::parse("codex").expect("valid Agent id");
        let claude = AgentId::parse("claude").expect("valid Agent id");
        let imported_identity = provider_options(&[
            (PROVIDER_OPTION_CC_SWITCH_DB_PATH, "/tmp/cc-switch.db"),
            (PROVIDER_OPTION_CC_SWITCH_PROVIDER_ID, "already-imported"),
            (PROVIDER_OPTION_CC_SWITCH_APP_TYPE, "codex"),
        ]);
        let mut imported_profile = vibex_core::ProviderProfile::local_default(ProviderKind::Codex);
        imported_profile.provider_options = imported_identity.clone();
        let preview = vibex_core::ProviderNativeImportPreview {
            preview_id: vibex_core::RequestId::parse("request_preview").expect("valid preview id"),
            sources: native_import_sources(),
            files: Vec::new(),
            items: vec![
                native_import_item(
                    "request_imported",
                    vibex_core::ProviderNativeImportSource::CcSwitch,
                    &codex,
                    vibex_core::ProviderNativeImportItemStatus::Importable,
                    imported_identity,
                ),
                native_import_item(
                    "request_blocked",
                    vibex_core::ProviderNativeImportSource::Codex,
                    &codex,
                    vibex_core::ProviderNativeImportItemStatus::BlockedByParseError,
                    provider_options(&[]),
                ),
                native_import_item(
                    "request_codex",
                    vibex_core::ProviderNativeImportSource::Codex,
                    &codex,
                    vibex_core::ProviderNativeImportItemStatus::Importable,
                    provider_options(&[]),
                ),
                native_import_item(
                    "request_claude",
                    vibex_core::ProviderNativeImportSource::Claude,
                    &claude,
                    vibex_core::ProviderNativeImportItemStatus::NeedsSecretSetup,
                    provider_options(&[]),
                ),
            ],
            diagnostics: Vec::new(),
            created_at_ms: 1,
        };

        let items =
            pending_native_import_items(&preview, &[imported_profile], &[codex.clone(), claude]);
        assert_eq!(
            items,
            vec!["request_codex", "request_claude"],
            "the picker lists every importable item, in preview order"
        );
        // Each item carries the source the picker groups it under, and the
        // status note that tells the reader a Key will be needed afterwards.
        assert_eq!(
            preview.items[2].source,
            vibex_core::ProviderNativeImportSource::Codex
        );
        assert_eq!(
            native_import_item_status_note(&preview.items[3]),
            Some(management_locale_text(
                "Key value must be added after import",
                "导入后需要填写 Key 值",
                "匯入後需要填寫 Key 值",
            ))
        );
        let importable = native_import_item(
            "request_importable",
            vibex_core::ProviderNativeImportSource::Codex,
            &codex,
            vibex_core::ProviderNativeImportItemStatus::Importable,
            provider_options(&[]),
        );
        assert_eq!(
            native_import_item_status_note(&importable),
            None,
            "an ordinary item carries no warning"
        );
        // A CC Switch Key is copied into Vibex during the import, so the same
        // status means the opposite thing there: no warning colour, and a note
        // that says the Key travels with the record.
        let mut migrated = importable.clone();
        migrated.provider_options = provider_options(&[
            (PROVIDER_OPTION_NATIVE_SOURCE, "cc-switch"),
            (PROVIDER_OPTION_CC_SWITCH_DB_PATH, "/tmp/cc-switch.db"),
            (PROVIDER_OPTION_CC_SWITCH_PROVIDER_ID, "migrated"),
            (PROVIDER_OPTION_CC_SWITCH_APP_TYPE, "codex"),
        ]);
        migrated.status = vibex_core::ProviderNativeImportItemStatus::NeedsSecretSetup;
        assert!(
            native_import_moves_its_secret(&migrated),
            "a Key that moves with the import is classified as a migrated secret, not a missing placeholder"
        );
        assert_eq!(
            native_import_item_status_note(&migrated),
            Some(management_locale_text(
                "Key moves with the import",
                "Key 会随导入一起迁移",
                "Key 會隨匯入一起遷移",
            ))
        );
        assert!(
            !native_import_moves_its_secret(&preview.items[3]),
            "a placeholder Key is the case the reader has to finish"
        );
        for source in native_import_sources() {
            assert!(
                !native_import_source_label(source).is_empty(),
                "every group is named"
            );
        }
    }

    #[test]
    fn native_import_empty_reason_classifies_notices_and_failures() {
        let grok = AgentId::parse("grok").expect("valid Agent id");
        let options = provider_options(&[
            (PROVIDER_OPTION_NATIVE_SOURCE, "cc-switch"),
            (PROVIDER_OPTION_CC_SWITCH_DB_PATH, "/tmp/cc-switch.db"),
            (PROVIDER_OPTION_CC_SWITCH_PROVIDER_ID, "grok-alpha"),
            (PROVIDER_OPTION_CC_SWITCH_APP_TYPE, "grokbuild"),
        ]);
        let mut preview = vibex_core::ProviderNativeImportPreview {
            preview_id: vibex_core::RequestId::parse("request_preview").expect("valid preview id"),
            sources: vec![vibex_core::ProviderNativeImportSource::CcSwitch],
            files: Vec::new(),
            items: Vec::new(),
            diagnostics: Vec::new(),
            created_at_ms: 1,
        };

        // Nothing to import is an ordinary state, so the UI must receive a
        // notice sentence instead of an alert.
        let reason = native_import_empty_reason(&preview, &grok, ResolvedLocale::ZhCn);
        let NativeImportEmptyReason::Notice { message } = &reason else {
            panic!("a missing cc-switch record is a notice, not a failure");
        };
        assert!(message.contains("Grok Build"));

        preview
            .diagnostics
            .push(vibex_core::ProviderNativeImportDiagnostic {
                code: "provider_native_import_cc_switch_missing".to_string(),
                message: String::new(),
                source: vibex_core::ProviderNativeImportSource::CcSwitch,
                file_kind: None,
                redacted_details: Vec::new(),
            });
        let NativeImportEmptyReason::Notice { message } =
            native_import_empty_reason(&preview, &grok, ResolvedLocale::ZhCn)
        else {
            panic!("a missing cc-switch database is a notice, not a failure");
        };
        assert!(message.contains("CC Switch"));
        preview.diagnostics.clear();

        preview.items.push(native_import_item(
            "request_grok",
            vibex_core::ProviderNativeImportSource::CcSwitch,
            &grok,
            vibex_core::ProviderNativeImportItemStatus::NeedsSecretSetup,
            options,
        ));
        let NativeImportEmptyReason::Notice { message } =
            native_import_empty_reason(&preview, &grok, ResolvedLocale::ZhCn)
        else {
            panic!("an already imported provider is a notice, not a failure");
        };
        assert!(message.contains("Grok Build"));

        preview.items[0].status = vibex_core::ProviderNativeImportItemStatus::BlockedByParseError;
        let NativeImportEmptyReason::Failure { message } =
            native_import_empty_reason(&preview, &grok, ResolvedLocale::ZhCn)
        else {
            panic!("a candidate blocked by a parse error stays a failure");
        };
        assert!(message.contains("解析错误"));
    }

    #[test]
    fn configured_models_normalize_and_merge_detected_metadata() {
        let mut models = vec![
            vibex_core::ProviderConfiguredModel {
                id: "  gpt-5  ".into(),
                display_name: Some("  Primary  ".into()),
                enabled: true,
                wire_api: None,
                capabilities: Default::default(),
            },
            vibex_core::ProviderConfiguredModel {
                id: "gpt-5".into(),
                display_name: Some("Duplicate".into()),
                enabled: false,
                wire_api: Some(vibex_core::ProviderModelWireApi::OpenaiResponses),
                capabilities: Default::default(),
            },
            vibex_core::ProviderConfiguredModel {
                id: "   ".into(),
                display_name: None,
                enabled: true,
                wire_api: None,
                capabilities: Default::default(),
            },
        ];
        assert_eq!(normalized_provider_models(&models).len(), 1);

        models[0].display_name = None;
        merge_provider_models(
            &mut models,
            vec![
                vibex_core::ProviderConfiguredModel {
                    id: "gpt-5".into(),
                    display_name: Some("Detected GPT-5".into()),
                    enabled: true,
                    wire_api: Some(vibex_core::ProviderModelWireApi::OpenaiResponses),
                    capabilities: Default::default(),
                },
                vibex_core::ProviderConfiguredModel {
                    id: "claude-sonnet".into(),
                    display_name: None,
                    enabled: true,
                    wire_api: Some(vibex_core::ProviderModelWireApi::AnthropicMessages),
                    capabilities: Default::default(),
                },
            ],
        );
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "gpt-5");
        assert_eq!(models[0].display_name.as_deref(), Some("Detected GPT-5"));
        assert_eq!(
            models[0].wire_api,
            Some(vibex_core::ProviderModelWireApi::OpenaiResponses)
        );
        assert_eq!(models[1].id, "claude-sonnet");
    }

    /// A projection that exposes the credential, endpoint, and Model controls,
    /// which is what makes the Provider editor render its whole form.
    fn projection_capability_with_models() -> vibex_core::AgentProviderProjectionCapability {
        use vibex_core::AgentProjectionFormControl as Control;
        vibex_core::AgentProviderProjectionCapability {
            schema_version: vibex_core::PROVIDER_PROJECTION_SCHEMA_VERSION,
            agent_id: AgentId::parse("codex").unwrap(),
            adapter_id: vibex_core::AcpAdapterId::parse("codex-acp").unwrap(),
            descriptor_id: Some(
                vibex_core::AgentProviderProjectionDescriptorId::parse(
                    vibex_core::CODEX_PROJECTION_DESCRIPTOR_ID,
                )
                .unwrap(),
            ),
            descriptor_version: "1".to_string(),
            detected_agent_version: None,
            detected_adapter_version: None,
            match_kind: vibex_core::ProjectionDescriptorMatch::Exact,
            evidence_state: vibex_core::ProjectionEvidenceState::Verified,
            auth_state: vibex_core::ProjectionAuthState::Ready,
            provider_control: vibex_core::AgentProviderControl::Unsupported,
            credential_control: vibex_core::AgentCredentialControl::Unsupported,
            model_control: vibex_core::AgentModelControl::Unsupported,
            credential_kinds: Vec::new(),
            model_interfaces: Vec::new(),
            switch_behavior: vibex_core::ProviderSwitchBehavior::RestartAndResume,
            form_controls: vec![Control::ApiKey, Control::Endpoint, Control::Model],
            diagnostics: Vec::new(),
        }
    }

    /// The full-form projection, attributed to another Agent.
    ///
    /// The capability's Agent id is what `sync_projection_editor` matches on,
    /// so a fixture that needs two Agents cannot reuse the Codex one.
    fn projection_capability_with_models_for(
        agent_id: &str,
    ) -> vibex_core::AgentProviderProjectionCapability {
        let mut capability = projection_capability_with_models();
        capability.agent_id = AgentId::parse(agent_id).expect("fixture Agent id");
        capability
    }

    /// The conservative contract an untrusted runtime version resolves to.
    ///
    /// It carries neither credential nor Model controls, which is what made a
    /// stale runtime profile look like an Agent that cannot author a Provider.
    fn conservative_projection_capability(
        agent_id: &str,
    ) -> vibex_core::AgentProviderProjectionCapability {
        use vibex_core::AgentProjectionFormControl as Control;
        let mut capability = projection_capability_with_models_for(agent_id);
        capability.match_kind = vibex_core::ProjectionDescriptorMatch::Conservative;
        capability.form_controls = vec![
            Control::AdvancedCustomEnvironment,
            Control::ProjectionPreview,
        ];
        capability
    }

    /// A stale runtime profile must not shadow the Agent's authoring projection.
    ///
    /// The snapshot lists runtime profiles newest-first, so an entry whose
    /// version is untrusted can sit in front of the installed projection. The
    /// editor must still pick the one carrying the Key and Model controls.
    #[gpui::test]
    fn the_editor_prefers_the_agents_projection_that_can_author(cx: &mut gpui::TestAppContext) {
        cx.update(gpui_component::init);
        let (center, cx) = cx.add_window_view(ManagementCenter::new);
        center.update(cx, |center, _| {
            center.selected_agent_id = Some("gemini".to_string());
            center.projection_states = vec![
                AgentProviderProjectionState {
                    agent_id: "gemini".to_string(),
                    legacy_profile_id: None,
                    capability: conservative_projection_capability("gemini"),
                    preview: None,
                },
                AgentProviderProjectionState {
                    agent_id: "gemini".to_string(),
                    legacy_profile_id: None,
                    capability: projection_capability_with_models_for("gemini"),
                    preview: None,
                },
            ];
            center.sync_projection_editor();
        });
        center.read_with(cx, |center, _| {
            assert!(
                center
                    .projection_editor
                    .shows(vibex_core::AgentProjectionFormControl::ApiKey)
                    && center
                        .projection_editor
                        .shows(vibex_core::AgentProjectionFormControl::Model),
                "the installed projection must outrank the stale conservative one"
            );
        });
    }

    #[test]
    fn thinking_level_chips_toggle_the_declaration_and_keep_custom_spellings() {
        use vibex_core::ProviderReasoningEffortLevel as Level;

        assert_eq!(toggled_reasoning_levels("", Level::Low), "low");
        assert_eq!(
            toggled_reasoning_levels("low", Level::Medium),
            "low, medium"
        );
        // A level that is already declared is taken back out.
        assert_eq!(
            toggled_reasoning_levels("low, medium", Level::Low),
            "medium"
        );
        // The declaration reads back in escalation order, however it was
        // clicked into place.
        assert_eq!(
            toggled_reasoning_levels("max, off", Level::Medium),
            "off, medium, max"
        );
        // A wire spelling belongs to its own level and survives a toggle.
        assert_eq!(
            toggled_reasoning_levels("low=xlow, high", Level::Minimal),
            "minimal, low=xlow, high"
        );
        // An entry the vocabulary does not name keeps its text and its place.
        assert_eq!(
            toggled_reasoning_levels("turbo, low", Level::High),
            "turbo, low, high"
        );
        assert_eq!(toggled_reasoning_levels("low", Level::Low), "");
        assert_eq!(
            reasoning_level_entries(""),
            Vec::<ReasoningLevelEntry>::new()
        );
        assert_eq!(
            reasoning_level_entries(" off , low=xlow "),
            vec![
                ReasoningLevelEntry::Level {
                    level: Level::Off,
                    wire: None,
                },
                ReasoningLevelEntry::Level {
                    level: Level::Low,
                    wire: Some("xlow".to_string()),
                },
            ]
        );
    }

    #[test]
    fn token_preset_labels_stay_short_and_exact() {
        assert_eq!(management_token_count_label(128_000), "128k");
        assert_eq!(management_token_count_label(1_000_000), "1M");
        assert_eq!(management_token_count_label(4_000), "4k");
        assert_eq!(management_token_count_label(1_500), "1500");
    }

    /// NSH model settings ask the catalogue and expose adopt controls, while
    /// the Agent provider modal renders its own borderless NSH model editor.
    #[test]
    fn both_model_settings_ask_the_catalogue_and_offer_its_values() {
        let detail_ui =
            include_str!("../../../crates/vibex-management-ui/src/providers/provider_detail.rs");
        let nsh_editor =
            include_str!("../../../crates/vibex-management-ui/src/providers/model_editor.rs");
        let agent_modal =
            include_str!("../../../crates/vibex-management-ui/src/agents/provider_modal.rs");
        let controller = include_str!("management/controller_providers.rs");
        assert!(detail_ui.contains("ManagementCommand::RequestProviderModelSuggestion"));
        assert!(detail_ui.contains("render_inline_model_editor("));
        assert!(nsh_editor.contains("ManagementCommand::AdoptProviderModelSuggestion"));
        assert!(controller.contains("nsh_request_provider_model_capability_suggestion("));
        assert!(controller.contains("nsh_adopt_provider_model_suggestion("));
        assert!(agent_modal.contains("render_models_list_pane("));
        assert!(agent_modal.contains("render_model_settings_pane("));
    }

    #[test]
    fn model_capabilities_survive_normalization_merge_and_catalogue_refresh() {
        let mut declared = vibex_core::ProviderModelReasoningEfforts::new();
        declared.insert(vibex_core::ProviderReasoningEffortLevel::Off, None);
        declared.insert(
            vibex_core::ProviderReasoningEffortLevel::High,
            Some("HIGH".into()),
        );
        let capabilities = vibex_core::ProviderModelCapabilities {
            reasoning: Some(true),
            reasoning_efforts: Some(declared),
            context_tokens: Some(1_000_000),
            output_tokens: Some(128_000),
            ..Default::default()
        };
        let declared_model = vibex_core::ProviderConfiguredModel {
            id: "model-a".into(),
            display_name: None,
            enabled: true,
            wire_api: None,
            capabilities: capabilities.clone(),
        };
        let mut models = vec![declared_model.clone()];

        // Saving the profile normalizes the draft; a declaration is user data
        // and must come out unchanged, or the projection would fall back to the
        // Agent default the user just overrode.
        let normalized = normalized_provider_models(&models);
        assert_eq!(normalized[0].capabilities, capabilities);

        // "Fetch models" merges new ids and refreshes metadata, but a Model that
        // survives keeps what it declared.
        merge_provider_models(
            &mut models,
            vec![vibex_core::ProviderConfiguredModel {
                id: "model-a".into(),
                display_name: Some("Model A".into()),
                enabled: true,
                wire_api: Some(vibex_core::ProviderModelWireApi::OpenaiChatCompletions),
                capabilities: Default::default(),
            }],
        );
        assert_eq!(models[0].capabilities, capabilities);
        assert_eq!(models[0].display_name.as_deref(), Some("Model A"));

        // An authoritative Agent catalogue replaces the draft; a Model the
        // catalogue still advertises keeps its declaration, a dropped one goes
        // with the rest of the draft.
        replace_provider_models_keeping_capabilities(
            &mut models,
            vec![
                vibex_core::ProviderConfiguredModel {
                    id: "model-a".into(),
                    display_name: None,
                    enabled: true,
                    wire_api: Some(vibex_core::ProviderModelWireApi::OpenaiChatCompletions),
                    capabilities: Default::default(),
                },
                vibex_core::ProviderConfiguredModel {
                    id: "model-b".into(),
                    display_name: None,
                    enabled: true,
                    wire_api: None,
                    capabilities: Default::default(),
                },
            ],
        );
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].capabilities, capabilities);
        assert_eq!(models[1].capabilities, Default::default());
    }

    #[test]
    fn declared_token_limits_accept_only_positive_whole_numbers() {
        // An empty field is "not declared", which is what every projection
        // needs to keep the Agent's own default.
        assert_eq!(declared_token_limits("", ""), Ok((None, None)));
        assert_eq!(
            declared_token_limits(" 1000000 ", "128000"),
            Ok((Some(1_000_000), Some(128_000)))
        );
        // One declared side does not require the other; OpenCode ignores a
        // half-declared pair while ZCode and the Harness still write theirs.
        assert_eq!(
            declared_token_limits("262144", ""),
            Ok((Some(262_144), None))
        );

        // A zero window is not a window, and a rejected field is named so the
        // error points at the input the user has to correct.
        let zero = declared_token_limits("0", "128000").unwrap_err();
        assert!(
            zero.starts_with("agent_model_context_tokens_invalid:"),
            "{zero}"
        );
        assert_eq!(
            declared_token_limits("1000000", "0").unwrap_err(),
            "agent_model_output_tokens_invalid: must be greater than zero"
        );
        assert_eq!(
            declared_token_limits("abc", "").unwrap_err(),
            "agent_model_context_tokens_invalid: must be a whole number of tokens"
        );
        assert_eq!(
            declared_token_limits("1.5", "").unwrap_err(),
            "agent_model_context_tokens_invalid: must be a whole number of tokens"
        );
        assert_eq!(
            declared_token_limits("", "-1").unwrap_err(),
            "agent_model_output_tokens_invalid: must be a whole number of tokens"
        );
        // Beyond u32 is not a declaration either; it is a typo, and it says so
        // instead of claiming a whole number was not whole.
        assert_eq!(
            declared_token_limits("4294967296", "").unwrap_err(),
            "agent_model_context_tokens_invalid: is larger than a token limit can be"
        );
    }

    #[test]
    fn resource_discovery_imports_only_one_candidate_and_enables_its_source_agent() {
        let codex = AgentId::parse("codex").expect("valid Agent id");
        let mcp = mcp_import_selection_from_discovery(vibex_core::McpServerDiscovery {
            discovery_id: "mcp-candidate".into(),
            source_agent_id: codex.clone(),
            source_path: "/tmp/mcp.json".into(),
            import_key: "mcp-key".into(),
            status: vibex_core::ResourceDiscoveryStatus::Importable,
            candidate: Some(vibex_core::McpServerCreateRequest {
                display_name: "Filesystem".into(),
                transport_kind: vibex_core::McpServerTransportKind::Stdio,
                status: vibex_core::McpServerStatus::Enabled,
                scope_kind: vibex_core::McpServerScopeKind::User,
                project_id: None,
                workspace_id: None,
                command: Some("mcp-filesystem".into()),
                args: Vec::new(),
                env: Vec::new(),
                url: None,
                headers: Vec::new(),
                description: None,
                tags: Vec::new(),
                secret_references: Vec::new(),
                provider_matrix: Vec::new(),
            }),
            existing_mcp_server_id: None,
            diagnostics: Vec::new(),
        })
        .expect("importable MCP candidate");
        assert_eq!(mcp.discovery_id, "mcp-candidate");
        assert_eq!(mcp.enable_agent_ids, vec![codex.clone()]);

        let skill = skill_import_selection_from_discovery(vibex_core::SkillDiscovery {
            discovery_id: "skill-candidate".into(),
            source_agent_id: codex.clone(),
            source_path: "/tmp/SKILL.md".into(),
            import_key: "skill-key".into(),
            status: vibex_core::ResourceDiscoveryStatus::Importable,
            display_name: "Review".into(),
            command_name: "review".into(),
            description: Some("Review changes".into()),
            content_preview: Some("preview".into()),
            body: Some("# Review\n\nReview changes.".into()),
            existing_skill_id: None,
            diagnostics: Vec::new(),
        })
        .expect("importable Skill candidate");
        assert_eq!(skill.discovery_id, "skill-candidate");
        assert_eq!(skill.enable_agent_ids, vec![codex]);
    }

    #[test]
    fn agent_setup_and_managed_install_probe_options_but_ordinary_toggle_does_not() {
        let source = include_str!("management.rs");
        let toggle = source
            .split_once("    fn toggle_agent(")
            .and_then(|(_, tail)| tail.split_once("\n    fn set_agent_added("))
            .map(|(body, _)| body)
            .expect("Agent toggle handler should remain inspectable");
        let add = source
            .split_once("    fn set_agent_added(")
            .and_then(|(_, tail)| tail.split_once("\n    fn rollback_managed_agent("))
            .map(|(body, _)| body)
            .expect("Agent add handler should remain inspectable");
        let managed_rollback = source
            .split_once("    fn rollback_managed_agent(")
            .and_then(|(_, tail)| tail.split_once("\n    fn install_managed_agent("))
            .map(|(body, _)| body)
            .expect("managed Agent rollback handler should remain inspectable");
        let managed_install = source
            .split_once("    fn install_managed_agent(")
            .and_then(|(_, tail)| tail.split_once("\n    fn check_managed_agent_update("))
            .map(|(body, _)| body)
            .expect("managed Agent install handler should remain inspectable");
        let discover = source
            .split_once("    fn discover_local_agents(")
            .and_then(|(_, tail)| tail.split_once("\n    fn probe_agent("))
            .map(|(body, _)| body)
            .expect("Agent discovery handler should remain inspectable");
        let detect_after_install = source
            .split_once("    fn probe_agent(")
            .and_then(|(_, tail)| tail.split_once("\n    fn set_default_provider_profile("))
            .map(|(body, _)| body)
            .expect("Agent install detection handler should remain inspectable");

        // Setup paths probe through the backend facade, so ordinary toggles
        // must not reach for the runtime option probe at all.
        assert!(!toggle.contains(".probe_agent_runtime_options("));
        assert_eq!(add.matches(".probe_agent_runtime_options(").count(), 1);
        assert_eq!(
            managed_rollback
                .matches(".probe_agent_runtime_options(")
                .count(),
            1,
            "a rollback changes the Adapter version, so its model catalogue must be re-probed"
        );
        assert_eq!(
            managed_install
                .matches(".probe_agent_runtime_options(")
                .count(),
            1
        );
        assert!(managed_install.contains(".refresh_agent_auth_methods("));
        let selection = source
            .split_once("    fn reconcile_selected_agent(")
            .and_then(|(_, tail)| tail.split_once("\n    fn apply_snapshot("))
            .map(|(body, _)| body)
            .expect("selected Agent reconciliation should remain inspectable");
        assert!(selection.contains("agent.managed_install.managed"));
        assert_eq!(discover.matches(".probe_agent_runtime_options(").count(), 1);
        assert_eq!(
            detect_after_install
                .matches(".probe_agent_runtime_options(")
                .count(),
            1
        );
    }

    #[test]
    fn agent_settings_expose_authentication_without_internal_runtime_panels() {
        let agents_ui = include_str!("../../../crates/vibex-management-ui/src/agents/mod.rs");

        assert!(agents_ui.contains("auth::render_agent_auth_card("));
        assert!(!agents_ui.contains("render_runtime_verification_card"));
        assert!(!agents_ui.contains("runtime_options_card"));
        assert!(!agents_ui.contains("render_projection_contract"));
    }

    #[test]
    fn agent_settings_show_model_provider_configuration_only_when_supported() {
        let nsh_bridge = include_str!("management/nsh_bridge.rs");
        let agents_ui = include_str!("../../../crates/vibex-management-ui/src/agents/mod.rs");

        assert!(nsh_bridge.contains(".model_provider_agent_ids"));
        assert!(agents_ui.contains("install::render_agent_install_card("));
        assert!(agents_ui.contains("auth::render_agent_auth_card("));
        assert!(agents_ui.contains("if detail.supports_model_providers {"));
        assert!(agents_ui.contains("sources::render_agent_sources_card("));
        assert!(agents_ui.contains("if item.supports_model_providers"));
        assert!(agents_ui.contains("if item.added {"));
    }

    #[test]
    fn agent_details_reveal_consistent_provider_actions_on_hover() {
        let sources_ui = include_str!("../../../crates/vibex-management-ui/src/agents/sources.rs");
        let agents_ui = include_str!("../../../crates/vibex-management-ui/src/agents/mod.rs");

        assert!(agents_ui.contains("render_agent_identity_hero("));
        for command in [
            "ManagementCommand::SetAgentDefaultProviderProfile",
            "ManagementCommand::EditAgentSharedProvider",
            "ManagementCommand::EditAgentProviderProfile",
            "ManagementCommand::DuplicateAgentProviderProfile",
            "ManagementCommand::TestAgentProviderProfile",
            "ConfirmModalState::DeleteProviderProfile",
            "ManagementCommand::ReorderAgentProviderProfiles",
        ] {
            assert!(
                sources_ui.contains(command),
                "missing visible provider action command: {command}"
            );
        }
        assert!(
            sources_ui.contains("brand_mark_slot(")
                && sources_ui.contains("&profile.brand_identity"),
            "Provider rows should render their brand glyph via brand_mark_slot"
        );
    }

    #[test]
    fn agent_details_render_native_credentials_before_peer_provider_configuration() {
        let agents_ui = include_str!("../../../crates/vibex-management-ui/src/agents/mod.rs");
        let auth_ui = include_str!("../../../crates/vibex-management-ui/src/agents/auth.rs");

        assert!(auth_ui.contains("Native credentials"));
        let auth_pos = agents_ui
            .find("auth::render_agent_auth_card(")
            .expect("native credentials should render in the Agent detail stack");
        let sources_pos = agents_ui
            .find("sources::render_agent_sources_card(")
            .expect("model sources should render in the Agent detail stack");
        assert!(
            auth_pos < sources_pos,
            "native credentials must precede the peer model-sources card"
        );
    }

    /// The card's own heading owns Add and Import.
    ///
    /// The actions used to sit on a toolbar under the default-source summary,
    /// beside a count sentence that named both lists. The heading already names
    /// the card, so the controls that grow it belong on that row, and each list
    /// carries its own count at the heading it counts.
    #[test]
    fn model_provider_card_owns_add_and_import_in_its_heading() {
        let sources_ui = include_str!("../../../crates/vibex-management-ui/src/agents/sources.rs");
        let controller = include_str!("management/controller_agents.rs");

        assert!(sources_ui.contains("ManagementCommand::OpenAgentNativeImport"));
        assert!(sources_ui.contains("ManagementCommand::OpenAgentProfileCreator"));
        assert!(controller.contains("self.open_nsh_agent_profile_creator("));
        assert!(controller.contains("self.import_shared_providers("));
        assert!(controller.contains("self.open_native_import_modal(cx)"));
        assert!(sources_ui.contains("Add a Provider configuration"));
        assert!(sources_ui.contains("route_groups_tab: false"));
        assert!(sources_ui.contains("route_groups_tab: true"));
    }

    /// A Provider created from a preset records the protocol the preset names.
    ///
    /// The page's save path used to build its endpoint with no protocol at all,
    /// so a record created from the Anthropic preset was protocol-less: its
    /// first "Fetch models" had nothing to read and a launch guessed Chat
    /// Completions for an address that only answers Messages.
    #[test]
    fn a_provider_created_from_a_preset_records_the_preset_protocol() {
        let controller = include_str!("management/controller_providers.rs");
        let bridge = include_str!("management/nsh_bridge_providers.rs");
        let save = controller
            .split_once("    fn nsh_save_provider_form(")
            .and_then(|(_, tail)| tail.split_once("\n    fn nsh_fetch_shared_provider_models("))
            .map(|(body, _)| body)
            .expect("the NSH Provider save path should remain inspectable");
        assert!(
            bridge.contains(".default_wire_api()") && bridge.contains("preset.endpoints"),
            "preset projection must carry the preset's default protocol and endpoints"
        );
        assert!(
            save.contains("wire_protocol_id: Some(submit.wire_api.wire_protocol_id().to_string())"),
            "the saved endpoint must carry the selected protocol"
        );
        assert!(
            save.contains("key: \"wireApi\""),
            "the created Models must carry the protocol recorded by the form"
        );
    }

    #[test]
    fn model_provider_import_is_offered_only_for_supported_agents() {
        let nsh_bridge = include_str!("management/nsh_bridge.rs");
        let sources_ui = include_str!("../../../crates/vibex-management-ui/src/agents/sources.rs");

        assert!(nsh_bridge.contains("vibex_core::supports_native_provider_import(&agent.id)"));
        assert!(sources_ui.contains("if detail.supports_native_provider_import {"));
        assert_eq!(
            sources_ui
                .matches("ManagementCommand::OpenAgentNativeImport")
                .count(),
            1,
            "the card heading is the only place the import action appears"
        );
    }

    #[test]
    fn agent_authentication_actions_share_method_header_row_without_kind_badges() {
        let auth_ui = include_str!("../../../crates/vibex-management-ui/src/agents/auth.rs");

        assert!(!auth_ui.contains("let kind_label = match method.kind"));
        assert!(auth_ui.contains("ManagementCommand::AuthenticateAgent"));
        assert!(auth_ui.contains("fn render_auth_method_tile("));
    }

    #[test]
    fn agent_update_version_stays_with_local_version_and_uses_success_color() {
        let agents_ui = include_str!("../../../crates/vibex-management-ui/src/agents/mod.rs");
        let install_ui = include_str!("../../../crates/vibex-management-ui/src/agents/install.rs");

        assert!(agents_ui.contains("detail.install.current_version"));
        assert!(agents_ui.contains("latest_version"));
        assert!(agents_ui.contains("status_badge(label, theme.success)"));
        assert!(install_ui.contains("latest_version"));
    }

    /// Provider rows reorder by dragging.
    ///
    /// The card's order is the order its Providers are tried in, and the grip
    /// writes it through the display-order contract. A card that only told the
    /// reader the order lived elsewhere made every reorder a trip to another
    /// surface.
    #[test]
    fn provider_rows_reorder_by_dragging() {
        let sources_ui = include_str!("../../../crates/vibex-management-ui/src/agents/sources.rs");
        let controller = include_str!("management/controller_agents.rs");
        let source = include_str!("management.rs");

        assert!(sources_ui.contains("ManagementCommand::ReorderAgentProviderProfiles"));
        assert!(sources_ui.contains("reorder_ids_by_step("));
        assert!(controller.contains("self.persist_provider_profile_order("));
        assert!(source.contains("set_agent_model_provider_display_order"));
    }

    #[test]
    fn section_heading_counts_only_when_the_list_has_records() {
        let sources_ui = include_str!("../../../crates/vibex-management-ui/src/agents/sources.rs");
        assert!(sources_ui.contains("detail.route_groups.len().to_string()"));
        assert!(sources_ui.contains("detail.provider_profiles.len().to_string()"));
    }

    #[test]
    fn route_group_order_is_scoped_to_one_agent() {
        assert_eq!(
            route_group_order_key("agent-a", "route-1"),
            "agent-a:route-1"
        );
        assert_ne!(
            route_group_order_key("agent-a", "route-1"),
            route_group_order_key("agent-b", "route-1")
        );
    }

    #[test]
    fn agent_detail_modules_use_accessible_icon_actions() {
        let install_ui = include_str!("../../../crates/vibex-management-ui/src/agents/install.rs");
        let auth_ui = include_str!("../../../crates/vibex-management-ui/src/agents/auth.rs");
        let sources_ui = include_str!("../../../crates/vibex-management-ui/src/agents/sources.rs");

        assert!(install_ui.contains("icon_btn("));
        assert!(install_ui.contains("ConfirmModalState::UninstallAgent"));
        assert!(auth_ui.contains("icon_btn("));
        assert!(auth_ui.contains("ManagementCommand::RefreshAgentAuth"));
        assert!(auth_ui.contains("ManagementCommand::VerifyAgentAuth"));
        assert!(auth_ui.contains("ManagementCommand::RefreshAgentAuthModels"));
        assert!(auth_ui.contains("ManagementCommand::BeginAgentReauthentication"));
        assert!(auth_ui.contains("ManagementCommand::RequestAgentLogout"));
        assert!(auth_ui.contains("ManagementCommand::ConfirmAgentLogout"));
        assert!(auth_ui.contains("ManagementCommand::SubmitAgentAuthManualCallback"));
        assert!(sources_ui.contains("icon_btn("));
        assert!(sources_ui.contains("ConfirmModalState::DeleteProviderProfile"));
    }

    #[test]
    fn agent_authentication_surface_covers_dynamic_methods_and_terminal_flow() {
        let nsh_bridge = include_str!("management/nsh_bridge.rs");
        let auth_ui = include_str!("../../../crates/vibex-management-ui/src/agents/auth.rs");
        let auth_modal = include_str!("management/auth_terminal_modal.rs");
        let controller = include_str!("management/controller_agents.rs");

        for expected in [
            "AgentAuthMethodEffect::RequiresProviderProfile",
            "AgentAuthMethodKind::Environment",
            "agent_auth_method_is_drivable(",
            "agent_auth_catalog_is_externally_managed",
            "agent_auth_reauthentication",
            "cat.supports_logout",
        ] {
            assert!(
                nsh_bridge.contains(expected),
                "missing auth projection invariant in nsh_bridge: {expected}"
            );
        }

        for expected in [
            "AgentAuthMethodKind::Agent",
            "AgentAuthMethodKind::Environment",
            "AgentAuthMethodKind::Terminal",
            "for method in &auth.methods",
            "for var in &method.environment",
            "Stop sign-in",
            "ManagementCommand::CancelAgentAuthentication",
            "ManagementCommand::FocusAgentAuthTerminal",
            "ManagementCommand::CloseAgentAuthTerminal",
            "ManagementCommand::ToggleAgentAuthClearEnv",
            "ManagementCommand::BeginAgentReauthentication",
            "ManagementCommand::CancelAgentReauthentication",
            "ManagementCommand::RequestAgentLogout",
            "Native credentials are signed in",
        ] {
            assert!(
                auth_ui.contains(expected),
                "missing auth flow in NSH auth UI: {expected}"
            );
        }

        assert!(auth_modal.contains("agent_auth_terminal_surface"));
        assert!(controller.contains("cancel_agent_authentication"));
    }

    /// A terminal sign-in commits a credential change, and verification
    /// advances the context revision as it does so. The follow-up model refresh
    /// must use the committed revision; reusing the operation's own revision
    /// trips the compare-and-set fence and reports a successful sign-in as
    /// `agent_auth_context_revision_conflict`. This surfaced as soon as
    /// OpenCode's login stopped being a silent `Agent` no-op and actually
    /// opened a terminal.
    #[test]
    fn post_sign_in_refresh_uses_the_committed_context_revision() {
        let operation = vibex_core::AgentAuthenticationOperation {
            operation_id: AgentAuthenticationOperationId::new(),
            auth_context_id: vibex_core::AgentAuthContextId::new(),
            // The revision the operation was opened against, before verification
            // committed the change.
            expected_context_revision: 4,
            method_id: "opencode-login".to_string(),
            state: vibex_core::AgentAuthenticationOperationState::Succeeded,
            error_code: None,
            browser_handoff: None,
            created_at_ms: 0,
            updated_at_ms: 1,
        };
        let context = |revision| AgentAuthContext {
            id: operation.auth_context_id.clone(),
            agent_id: AgentId::parse("opencode").expect("valid Agent id"),
            status: AgentAuthContextStatus::Authenticated,
            account_hint: None,
            account_kind: None,
            plan_label: None,
            plan_tier: None,
            account_email: None,
            sign_in_expires_at_ms: None,
            verification_source: None,
            authenticated_via_method: Some("opencode-login".to_string()),
            revision,
            last_verified_at_ms: Some(2),
            created_at_ms: 0,
            updated_at_ms: 2,
        };

        let request =
            agent_auth_refresh_request_after_sign_in(&operation, &[context(5)]).expect("context");
        assert_eq!(request.auth_context_id, operation.auth_context_id);
        assert_eq!(
            request.expected_context_revision, 5,
            "the refresh must fence on the committed revision, not the operation's stale one"
        );
        assert_ne!(
            request.expected_context_revision, operation.expected_context_revision,
            "the stale operation revision is exactly what the fence rejected"
        );

        let missing = agent_auth_refresh_request_after_sign_in(&operation, &[]).unwrap_err();
        assert_eq!(missing.code, "agent_auth_context_not_found");
    }

    /// Re-authentication is offered only when the client can actually replace
    /// the credentials. Method kind alone is not evidence: `glm-acp-agent`
    /// advertises an `Agent` method and answers `authenticate` with an empty
    /// result, so the old "anything but Environment" rule offered a button that
    /// ran a no-op and reported success.
    #[test]
    fn agent_reauthentication_requires_a_drivable_method() {
        let method = |kind, effect| vibex_core::AgentAuthMethod {
            id: "sign-in".to_string(),
            name: "Sign in".to_string(),
            description: None,
            kind,
            effect,
            environment: Vec::new(),
            credential_link: None,
        };
        let mut catalog = AgentAuthCatalog {
            agent_id: AgentId::parse("glm-acp-agent").expect("valid Agent id"),
            methods: Vec::new(),
            supports_logout: false,
            status: AgentAuthStatus::Authenticated,
            refreshed_at_ms: 0,
        };

        assert!(!agent_auth_catalog_supports_reauthentication(&catalog));

        catalog.methods = vec![method(
            AgentAuthMethodKind::Environment,
            AgentAuthMethodEffect::WritesAgentStateHome,
        )];
        assert!(!agent_auth_catalog_supports_reauthentication(&catalog));

        catalog.methods = vec![method(
            AgentAuthMethodKind::Agent,
            AgentAuthMethodEffect::RequiresProviderProfile,
        )];
        assert!(!agent_auth_catalog_supports_reauthentication(&catalog));

        // glm-acp-agent: an `Agent` method with no terminal descriptor and no
        // logout capability. Nothing the client can drive, so no offer.
        catalog.methods = vec![method(
            AgentAuthMethodKind::Agent,
            AgentAuthMethodEffect::WritesAgentStateHome,
        )];
        assert!(
            !agent_auth_catalog_supports_reauthentication(&catalog),
            "an undrivable Agent method must not offer re-authentication"
        );
        assert!(
            agent_auth_catalog_is_externally_managed(&catalog),
            "and it must be explained as externally managed instead"
        );

        // codex: also an `Agent` method, but the Agent advertises a credential
        // store it can rewrite, and its adapter drives the browser itself.
        catalog.supports_logout = true;
        assert!(
            agent_auth_catalog_supports_reauthentication(&catalog),
            "an Agent that owns a rewritable credential store is drivable"
        );
        assert!(!agent_auth_catalog_is_externally_managed(&catalog));

        // opencode / auggie / deepseek: a real terminal login command.
        catalog.supports_logout = false;
        catalog.methods = vec![method(
            AgentAuthMethodKind::Terminal,
            AgentAuthMethodEffect::AgentManagedExternal,
        )];
        assert!(agent_auth_catalog_supports_reauthentication(&catalog));
        assert!(!agent_auth_catalog_is_externally_managed(&catalog));
    }

    /// A verified browser flow is a sign-in even without an advertised logout.
    ///
    /// Cursor, Grok's `grok.com`, Gemini's `oauth-personal`, Cline, CodeBuddy
    /// and Antigravity's OAuth methods answer `authenticate` by opening a
    /// browser, so gating them on `supports_logout` hid a working sign-in and
    /// claimed the credential was managed outside Vibex. The distinction is per
    /// method, not per Agent: the same Agent's API-key methods still fail
    /// closed.
    #[test]
    fn verified_browser_methods_are_offered_without_logout() {
        let method = |id: &str| vibex_core::AgentAuthMethod {
            id: id.to_string(),
            name: id.to_string(),
            description: None,
            kind: AgentAuthMethodKind::Agent,
            effect: AgentAuthMethodEffect::WritesAgentStateHome,
            environment: Vec::new(),
            credential_link: None,
        };
        let mut catalog = AgentAuthCatalog {
            agent_id: AgentId::parse("cursor").expect("valid Agent id"),
            methods: vec![method("cursor_login")],
            supports_logout: false,
            status: AgentAuthStatus::Authenticated,
            refreshed_at_ms: 0,
        };

        assert!(
            agent_auth_catalog_supports_reauthentication(&catalog),
            "cursor_login opens a browser, so re-authentication is drivable"
        );
        assert!(!agent_auth_catalog_is_externally_managed(&catalog));

        // The same Agent's API-key method does not open anything.
        catalog.methods = vec![method("cursor_api_key")];
        assert!(!agent_auth_catalog_supports_reauthentication(&catalog));

        // zcode advertises a method its bridge does not implement.
        catalog.agent_id = AgentId::parse("zcode").expect("valid Agent id");
        catalog.methods = vec![method("zcode-credentials")];
        assert!(!agent_auth_catalog_supports_reauthentication(&catalog));
        assert!(agent_auth_catalog_is_externally_managed(&catalog));
    }

    /// The explanation must not appear for an Agent whose methods are simply
    /// absent, and it must not survive once a drivable method exists.
    #[test]
    fn externally_managed_explanation_is_limited_to_undrivable_methods() {
        let agent_method = vibex_core::AgentAuthMethod {
            id: "z-ai-api-key".to_string(),
            name: "Z.AI API key".to_string(),
            description: Some("Set Z_AI_API_KEY in the environment".to_string()),
            kind: AgentAuthMethodKind::Agent,
            effect: AgentAuthMethodEffect::WritesAgentStateHome,
            environment: Vec::new(),
            credential_link: None,
        };
        let base = AgentAuthCatalog {
            agent_id: AgentId::parse("glm-acp-agent").expect("valid Agent id"),
            methods: Vec::new(),
            supports_logout: false,
            status: AgentAuthStatus::Unknown,
            refreshed_at_ms: 0,
        };

        assert!(
            !agent_auth_catalog_is_externally_managed(&base),
            "no methods at all is not the externally-managed case"
        );

        let managed = AgentAuthCatalog {
            methods: vec![agent_method.clone()],
            ..base.clone()
        };
        assert!(agent_auth_catalog_is_externally_managed(&managed));

        let drivable = AgentAuthCatalog {
            methods: vec![
                agent_method,
                vibex_core::AgentAuthMethod {
                    id: "setup".to_string(),
                    name: "Interactive setup".to_string(),
                    description: None,
                    kind: AgentAuthMethodKind::Terminal,
                    effect: AgentAuthMethodEffect::AgentManagedExternal,
                    environment: Vec::new(),
                    credential_link: None,
                },
            ],
            ..base
        };
        assert!(
            !agent_auth_catalog_is_externally_managed(&drivable),
            "one drivable method means the Agent is not externally managed"
        );
    }

    #[test]
    fn native_authentication_stays_agent_scoped_and_excludes_provider_credentials() {
        let source = include_str!("management.rs");
        let nsh_bridge = include_str!("management/nsh_bridge.rs");
        let scope = source
            .split_once("    fn current_agent_auth_scope(")
            .and_then(|(_, tail)| tail.split_once("\n    fn load_agent_auth("))
            .map(|(body, _)| body)
            .expect("Agent authentication scope should remain inspectable");
        let load = source
            .split_once("    fn load_agent_auth(")
            .and_then(|(_, tail)| tail.split_once("\n    fn ensure_agent_auth_inputs("))
            .map(|(body, _)| body)
            .expect("Agent authentication loader should remain inspectable");

        assert!(scope.contains("Some((agent_id.clone(), None))"));
        assert!(!scope.contains("selected_provider_profile_id"));
        assert!(load.contains("refresh_agent_auth_methods("));
        assert!(load.contains("list_agent_auth_methods("));
        assert!(
            nsh_bridge.contains("method.effect != AgentAuthMethodEffect::RequiresProviderProfile")
        );
        assert!(nsh_bridge.contains("method.kind != AgentAuthMethodKind::Environment"));
    }

    #[test]
    fn default_agent_account_uses_context_state_and_a_confirmed_global_lifecycle() {
        let source = include_str!("management.rs");
        let nsh_bridge = include_str!("management/nsh_bridge.rs");
        let auth_ui = include_str!("../../../crates/vibex-management-ui/src/agents/auth.rs");
        let load = source
            .split_once("    fn load_agent_auth(")
            .and_then(|(_, tail)| tail.split_once("\n    fn ensure_agent_auth_inputs("))
            .map(|(body, _)| body)
            .expect("Agent authentication loader should remain inspectable");
        let lifecycle = source
            .split_once("    fn verify_agent_auth_context(")
            .and_then(|(_, tail)| tail.split_once("\n    fn clear_agent_auth_terminal("))
            .map(|(body, _)| body)
            .expect("Agent account lifecycle should remain inspectable");

        assert!(load.contains("ensure_default_agent_auth_context("));
        assert!(!load.contains("list_auth_contexts()"));
        assert!(!load.contains("agent_auth_context_not_ready"));
        assert!(load.contains("list_agent_auth_methods("));
        assert!(nsh_bridge.contains("ctx.display_account_summary()"));
        assert!(auth_ui.contains("ManagementCommand::RefreshAgentAuthModels"));
        assert!(auth_ui.contains("Models available to this account"));
        assert!(auth_ui.contains("Signing out also affects the external CLI and Vibex sessions"));
        assert!(auth_ui.contains("ManagementCommand::ConfirmAgentLogout"));
        assert!(lifecycle.contains("verify_agent_auth_context("));
        assert!(lifecycle.contains("refresh_agent_auth_models("));
        assert!(lifecycle.contains("preview_agent_auth_context_logout("));
        assert!(lifecycle.contains("logout_agent_auth_context("));
    }

    #[test]
    fn mcp_editor_parses_arguments_and_key_value_lines() {
        assert_eq!(
            management_lines("  -y \n\n pkg \n"),
            vec!["-y".to_string(), "pkg".to_string()]
        );
        assert!(management_lines("   \n").is_empty());
        assert_eq!(
            management_key_value_lines("TOKEN=abc=def\n\nBAD\n=empty\nSPACED = 1 \n"),
            vec![
                ("TOKEN".to_string(), "abc=def".to_string()),
                ("SPACED".to_string(), "1".to_string()),
            ]
        );
    }

    #[test]
    fn mcp_editor_parses_header_lines_with_colon_or_equals() {
        assert_eq!(
            management_header_lines(
                "Authorization: Bearer tok_123\n\
                 # comment\n\
                 X-Basic: Basic dXNlcjpwYXNz==\n\
                 X-Legacy = legacy-value\n\
                 X-Url: https://a.test?x=1&y=2\n"
            ),
            Ok(vec![
                ("Authorization".to_string(), "Bearer tok_123".to_string()),
                ("X-Basic".to_string(), "Basic dXNlcjpwYXNz==".to_string()),
                ("X-Legacy".to_string(), "legacy-value".to_string()),
                ("X-Url".to_string(), "https://a.test?x=1&y=2".to_string()),
            ])
        );
        assert_eq!(management_header_lines("X-Ok: 1\nBAD\n"), Err(2));
        assert_eq!(management_header_lines(": missing-name"), Err(1));
        assert_eq!(management_header_lines("= missing-name"), Err(1));
    }

    #[test]
    fn market_entry_header_requirement_is_not_duplicated_into_env() {
        let mut entry = market_entry_for_display();
        entry.transport = vibex_core::McpServerTransportKind::Http;
        entry.command = None;
        entry.args.clear();
        entry.url = Some("https://mcp.example.test/mcp".to_string());
        entry.env = vec![vibex_core::MarketEnvRequirement {
            name: "Authorization".to_string(),
            target: Some(vibex_core::MarketEnvTarget::Header),
            description: None,
            required: true,
            secret: true,
            default_value: None,
            placeholder: None,
        }];
        let candidate = market_entry_to_candidate(
            &entry,
            &[
                vibex_core::McpServerEnvEntry {
                    name: "Authorization".to_string(),
                    value: "Bearer secret-token".to_string(),
                },
                vibex_core::McpServerEnvEntry {
                    name: "EXTRA_FLAG".to_string(),
                    value: "1".to_string(),
                },
            ],
        );
        assert_eq!(
            candidate.headers,
            vec![vibex_core::McpServerHeaderEntry {
                name: "Authorization".to_string(),
                value: "Bearer secret-token".to_string(),
            }]
        );
        assert_eq!(
            candidate.env,
            vec![vibex_core::McpServerEnvEntry {
                name: "EXTRA_FLAG".to_string(),
                value: "1".to_string(),
            }]
        );
    }

    #[test]
    fn resource_editors_are_reachable_and_save_through_the_backend() {
        let mcp_mod = include_str!("../../../crates/vibex-management-ui/src/mcp/mod.rs");
        let skills_mod = include_str!("../../../crates/vibex-management-ui/src/skills/mod.rs");
        let mcp_editor = include_str!("../../../crates/vibex-management-ui/src/mcp/editor.rs");
        let skill_editor = include_str!("../../../crates/vibex-management-ui/src/skills/editor.rs");
        let controller = include_str!("management/controller_resources.rs");

        // Both editors have to be reachable from the sidebars & details, not just defined.
        assert!(mcp_mod.contains("ManagementCommand::OpenMcpEditor { server_id: None }"));
        assert!(mcp_mod.contains("ManagementCommand::OpenMcpEditor {"));
        assert!(skills_mod.contains("ManagementCommand::OpenSkillEditor { skill_id: None }"));
        assert!(skills_mod.contains("ManagementCommand::OpenSkillEditor {"));

        // Switching transport has to change which fields are collected, or a
        // stdio server could be saved with a URL and the reverse.
        assert!(mcp_editor.contains("if transport == McpServerTransportKind::Stdio"));
        assert!(mcp_editor.contains("ManagementCommand::SaveMcpEditor("));

        // Creating and updating both ride the backend facade.
        assert!(controller.contains("create_mcp_server("));
        assert!(controller.contains("update_mcp_server("));
        // A new server is enabled for the current Agent, so it is usable
        // without a second trip to the matrix.
        assert!(controller.contains("set_mcp_server_agent_matrix("));
        assert!(controller.contains("create_skill("));
        assert!(controller.contains("update_skill("));
        // The body is what native export writes, so an empty one has to be
        // refused rather than saved as an empty SKILL.md.
        assert!(controller.contains("body: Some(body)"));
        assert!(skill_editor.contains("ManagementCommand::SaveSkillEditor("));
        assert!(skill_editor.contains("multiline_field("));
    }

    #[test]
    fn agent_auth_input_keys_are_unambiguous() {
        assert_ne!(
            agent_auth_input_key("ab", "c"),
            agent_auth_input_key("a", "bc")
        );
    }

    #[test]
    fn agent_auth_async_results_are_fenced_by_generation_and_scope() {
        let scope = ("opencode".to_string(), Some("profile-a".to_string()));
        assert!(agent_auth_scope_matches(4, Some(&scope), 4, &scope));
        assert!(!agent_auth_scope_matches(5, Some(&scope), 4, &scope));
        assert!(!agent_auth_scope_matches(
            4,
            Some(&("opencode".to_string(), Some("profile-b".to_string()))),
            4,
            &scope,
        ));
        assert!(!agent_auth_scope_matches(4, None, 4, &scope));
    }

    #[test]
    fn terminal_auth_exit_status_distinguishes_success_failure_and_signal() {
        // A clean exit is ambiguous: the authority's authentication operation
        // decides whether it succeeded. A killed or lost terminal never can.
        assert!(terminal_auth_status_error(vibex_core::TerminalStatus::Exited).is_none());
        assert!(terminal_auth_status_error(vibex_core::TerminalStatus::Running).is_none());
        let killed = terminal_auth_status_error(vibex_core::TerminalStatus::Killed)
            .expect("a killed sign-in terminal must fail authentication");
        assert_eq!(killed.code, "agent_terminal_auth_failed");
        let stale = terminal_auth_status_error(vibex_core::TerminalStatus::Stale)
            .expect("a lost sign-in terminal must fail authentication");
        assert_eq!(stale.code, "agent_terminal_auth_failed");
    }

    #[test]
    fn custom_agent_editor_uses_the_right_detail_panel_and_persists_supported_fields() {
        let agents_ui = include_str!("../../../crates/vibex-management-ui/src/agents/mod.rs");
        let editor_ui =
            include_str!("../../../crates/vibex-management-ui/src/agents/custom_agent.rs");
        let controller = include_str!("management/controller_agents.rs");

        assert!(agents_ui.contains("if agents.custom_agent_editor_open {"));
        assert!(agents_ui.contains("custom_agent::render_custom_agent_editor("));
        for field in [
            "custom_id",
            "custom_label",
            "custom_description",
            "custom_command",
            "custom_args",
            "custom_env",
        ] {
            assert!(
                editor_ui.contains(field),
                "missing custom Agent field in NSH editor: {field}"
            );
        }
        assert!(controller.contains("fn create_custom_agent_submit("));
        assert!(
            controller.contains("description: (!description.is_empty()).then_some(description)")
        );
        assert!(controller.contains("env,"));
        assert!(controller.contains("line.split_once('=')"));
    }

    #[test]
    fn config_center_snapshot_refreshes_versioned_agents_before_projection_load() {
        let source = include_str!("management.rs");
        let load_snapshot = source
            .split_once("async fn load_snapshot(")
            .and_then(|(_, tail)| tail.split_once("\nfn "))
            .map(|(body, _)| body)
            .expect("management snapshot loader should remain inspectable");
        // The refresh ordering now lives in the authority's assembly function;
        // the loader's job is to forward the flag with the aggregated read.
        assert!(
            load_snapshot.contains("refresh_agent_versions,"),
            "Config Center snapshot must forward the Agent version refresh flag"
        );
        assert!(
            load_snapshot.contains(".management_snapshot("),
            "Config Center snapshot must read the aggregated authority bundle"
        );
    }

    /// A gateway the authority did not report must not claim to be starting.
    ///
    /// This is the shape the whole bug took on screen: a bundle that failed to
    /// assemble left the row on "starting" forever, with no upstreams and no
    /// address, so nothing about it invited a second look.
    #[test]
    fn an_unreported_gateway_reads_as_not_running_rather_than_starting() {
        let snapshot = unreported_gateway_snapshot();
        assert_eq!(
            snapshot.runtime.status,
            vibex_core::ModelGatewayStatus::Unavailable
        );
        assert!(
            snapshot.runtime.notice.is_some(),
            "the surface has to say why there is no address"
        );
        assert!(
            !snapshot.runtime.status.is_routable(),
            "an unknown gateway must never claim to be routable"
        );
        assert!(snapshot.runtime.base_url().is_none());
    }

    #[test]
    fn config_center_refresh_applies_fast_state_before_authoritative_probe() {
        let source = include_str!("management.rs");
        let refresh = source
            .split_once("    fn start_agent_refresh(")
            .and_then(|(_, tail)| tail.split_once("    fn apply_snapshot("))
            .map(|(body, _)| body)
            .expect("Config Center refresh implementation should remain inspectable");

        assert!(refresh.contains("this.apply_agent_snapshot(agents, cx)"));
        assert!(refresh.contains("this.start_fast_snapshot(cx)"));
        assert!(source.contains("load_snapshot(backend, default_scope, false)"));
        assert!(source.contains("load_snapshot(backend, default_scope, true)"));
    }

    #[test]
    fn management_sidebars_hide_scrollbars_without_reserving_a_gutter() {
        let nsh_scroll_surfaces = [
            (
                "mcp",
                include_str!("../../../crates/vibex-management-ui/src/mcp/mod.rs")
                    .split_once("pub fn render_mcp_workbench(")
                    .and_then(|(_, tail)| tail.split_once("\nfn render_mcp_import("))
                    .map(|(body, _)| body)
                    .expect("NSH MCP workbench renderer should remain inspectable"),
            ),
            (
                "skills",
                include_str!("../../../crates/vibex-management-ui/src/skills/mod.rs")
                    .split_once("pub fn render_skills_workbench(")
                    .and_then(|(_, tail)| tail.split_once("\nfn render_skills_import("))
                    .map(|(body, _)| body)
                    .expect("NSH Skills workbench renderer should remain inspectable"),
            ),
            (
                "prompts",
                include_str!("../../../crates/vibex-management-ui/src/prompts/mod.rs")
                    .split_once("pub fn render_prompts_sidebar(")
                    .and_then(|(_, tail)| tail.split_once("\npub fn render_prompts_detail("))
                    .map(|(body, _)| body)
                    .expect("NSH Prompts sidebar renderer should remain inspectable"),
            ),
            (
                "providers",
                include_str!("../../../crates/vibex-management-ui/src/providers/sidebar.rs"),
            ),
        ];

        for (name, surface) in nsh_scroll_surfaces {
            assert!(
                surface.contains("scroll()"),
                "{name} surface must use NSH scroll() without reserving a scrollbar gutter"
            );
            assert!(
                !surface.contains("scroll_gutter"),
                "{name} surface must not reserve a scrollbar gutter"
            );
        }
    }

    #[test]
    fn management_sidebar_cards_share_the_agent_row_geometry_and_states() {
        let agents_ui = include_str!("../../../crates/vibex-management-ui/src/agents/mod.rs");
        assert!(agents_ui.contains("fn render_agent_status_card("));
        assert!(agents_ui.contains("workbench_card(theme)"));
        assert!(agents_ui.contains("brand_mark_slot(&item.id, false, 36.0, 20.0, theme)"));

        let shared = include_str!("../../../crates/vibex-management-ui/src/shared.rs");
        let resource = shared
            .split_once("pub fn resource_sidebar_row(")
            .and_then(|(_, tail)| tail.split_once("\n/// Full-width tonal action button"))
            .map(|(body, _)| body)
            .expect("the NSH resource card should remain inspectable");
        assert!(resource.contains(".flex_row()"));
        assert!(resource.contains("resource_mark_slot(icon_uri, fallback_icon, 36.0, theme)"));
        assert!(resource.contains(".hover("));
        assert!(resource.contains("card_border"));

        let provider = include_str!("../../../crates/vibex-management-ui/src/providers/sidebar.rs");
        assert!(provider.contains("pub fn render_sidebar("));
        assert!(provider.contains(".hover("));
        assert!(provider.contains("card_border"));
    }

    /// MCP and Skill cards name the Agents that enabled them the same way the
    /// Provider cards do: a trailing row of logos, capped at eight with a
    /// remainder count, instead of a sentence that grows with the audience.
    #[test]
    fn resource_cards_show_enabled_agents_as_logos() {
        let shared = include_str!("../../../crates/vibex-management-ui/src/shared.rs");
        assert!(shared.contains("pub const CARD_AGENT_CLUSTER_MAX_VISIBLE: usize = 8;"));
        let cluster = shared
            .split_once("pub fn agent_logo_cluster(")
            .and_then(|(_, tail)| tail.split_once("\n/// Precision hairline sidebar card row"))
            .map(|(body, _)| body)
            .expect("the NSH agent logo cluster should remain inspectable");
        assert!(cluster.contains("ordered.len().min(CARD_AGENT_CLUSTER_MAX_VISIBLE)"));
        assert!(cluster.contains("icons::agent_brand_logo("));
        assert!(cluster.contains("format!(\"{extra}+\")"));

        let resource = shared
            .split_once("pub fn resource_sidebar_row(")
            .and_then(|(_, tail)| tail.split_once("\n/// Full-width tonal action button"))
            .map(|(body, _)| body)
            .expect("the NSH resource card should remain inspectable");
        assert!(resource.contains("agent_logo_cluster(enabled_agent_ids, agents, theme)"));

        let workbenches = [
            (
                "MCP",
                include_str!("../../../crates/vibex-management-ui/src/mcp/mod.rs")
                    .split_once("fn render_mcp_installed_card(")
                    .and_then(|(_, tail)| tail.split_once("\nfn render_mcp_import("))
                    .map(|(body, _)| body)
                    .expect("NSH MCP installed card renderer should remain inspectable"),
            ),
            (
                "Skill",
                include_str!("../../../crates/vibex-management-ui/src/skills/mod.rs")
                    .split_once("fn render_skill_installed_card(")
                    .and_then(|(_, tail)| tail.split_once("\nfn render_skills_import("))
                    .map(|(body, _)| body)
                    .expect("NSH Skills installed card renderer should remain inspectable"),
            ),
        ];
        for (name, card_src) in workbenches {
            assert!(
                card_src.contains("agent_logo_cluster(&enabled_agents, &snap.agents, theme)"),
                "{name} installed cards must render enabled Agents via agent_logo_cluster"
            );
        }
    }

    #[test]
    fn installed_market_resources_recover_their_market_icons() {
        let tags = vec![
            "market".to_string(),
            "market:io.example/server".to_string(),
            "market-icon:https://cdn.example/icon.png".to_string(),
        ];
        assert_eq!(mcp_market_entry_id(&tags), Some("io.example/server"));
        assert_eq!(
            mcp_market_icon_url(&tags),
            Some("https://cdn.example/icon.png")
        );
        assert_eq!(
            skill_market_icon_url_for_source_uri("market:owner/repo/skill").as_deref(),
            Some("https://github.com/owner.png?size=96")
        );
        assert!(skill_market_icon_url_for_source_uri("file:///tmp/skill").is_none());
        assert_eq!(
            market_entry_to_candidate(&market_entry_for_display(), &[]).tags,
            vec![
                "market".to_string(),
                "market-icon:https://cdn.example/icon.png".to_string(),
            ]
        );

        let source = include_str!("management.rs");
        let production = source
            .split_once("\n#[cfg(test)]\nmod tests {")
            .map(|(production, _)| production)
            .expect("management tests should remain inspectable");
        for loader in ["fn load_mcp_market_icons(", "fn load_skill_market_icons("] {
            assert!(production.contains(loader));
        }
        assert!(production.contains(".filter_map(|server| mcp_market_icon_url(&server.tags))"));
        assert!(production.contains(".filter_map(|skill| skill.source_uri.as_deref())"));
        let mcp_ui = include_str!("../../../crates/vibex-management-ui/src/mcp/mod.rs");
        assert!(mcp_ui.contains("mcp_market_entry_id(&server.tags)"));
        assert!(mcp_ui.contains("resource_market_icon_url(&server.tags)"));
        let skills_ui = include_str!("../../../crates/vibex-management-ui/src/skills/mod.rs");
        assert!(skills_ui.contains("skill_market_icon_url_for_source_uri"));
        let nsh_bridge = include_str!("management/nsh_bridge.rs");
        assert!(nsh_bridge.contains("store_market_icon"));
        let apply_snapshot = source
            .split_once("    fn apply_snapshot(")
            .and_then(|(_, tail)| tail.split_once("\n    /// Puts one Prompt"))
            .map(|(body, _)| body)
            .expect("the snapshot application should remain inspectable");
        assert!(apply_snapshot.contains("self.load_mcp_market_icons(cx)"));
        assert!(apply_snapshot.contains("self.load_skill_market_icons(cx)"));
    }

    #[test]
    fn agent_sidebar_keeps_hidden_scrollbars_and_full_row_selection() {
        let agents_ui = include_str!("../../../crates/vibex-management-ui/src/agents/mod.rs");
        let nsh_bridge = include_str!("management/nsh_bridge.rs");

        assert!(agents_ui.contains("scroll()"));
        assert!(!agents_ui.contains("scroll_gutter"));
        assert!(agents_ui.contains("ManagementCommand::SelectAgent"));
        assert!(agents_ui.contains("ManagementCommand::CloseAgentDetail"));
        assert!(agents_ui.contains("ManagementCommand::SetAgentAdded"));
        assert!(agents_ui.contains("ManagementCommand::ToggleAgentEnabled"));
        assert!(agents_ui.contains("ManagementCommand::OpenCustomAgentEditor"));
        assert!(nsh_bridge.contains("ordered_agent_ids("));
        assert!(nsh_bridge.contains("management_agent_group("));
        assert!(agents_ui.contains("workbench_card(theme)"));
    }

    #[test]
    fn agent_sidebar_dot_only_marks_available_acp_updates() {
        let agents_ui = include_str!("../../../crates/vibex-management-ui/src/agents/mod.rs");

        assert!(agents_ui.contains("pub fn has_agent_update(item: &AgentSidebarItem) -> bool"));
        assert!(
            agents_ui.contains("item.managed_status == AgentManagedInstallStatus::UpdateAvailable")
        );
        assert!(agents_ui.contains("let update_available = has_agent_update(item);"));
        assert!(agents_ui.contains("else if update_available {"));
        assert!(agents_ui.contains("theme.success"));
        assert!(!agents_ui.contains("runtime_status"));
    }

    #[test]
    fn agent_sidebar_orders_enabled_disabled_then_unadded_by_name() {
        let definitions = vibex_core::builtin_agent_definitions();
        assert!(definitions.len() >= 5);
        let mut agents = definitions
            .iter()
            .take(5)
            .map(|definition| AgentSnapshotEntry::from_definition(definition, None, None))
            .collect::<Vec<_>>();
        for (agent, (label, added, enabled)) in agents.iter_mut().zip([
            ("Zulu", true, true),
            ("alpha", true, true),
            ("Delta", true, false),
            ("beta", true, false),
            ("Aardvark", false, false),
        ]) {
            agent.label = label.to_string();
            agent.added = added;
            agent.enabled = enabled;
        }

        let order_entries = agents
            .iter()
            .map(|agent| AgentOrderEntry {
                id: agent.id.as_str().to_string(),
                label: agent.label.clone(),
            })
            .collect::<Vec<_>>();
        let shared_order = ordered_agent_ids(&order_entries, &AgentOrdering::default());
        agents.sort_by_cached_key(|agent| {
            (
                management_agent_group(agent),
                shared_order
                    .iter()
                    .position(|id| id == agent.id.as_str())
                    .unwrap_or(usize::MAX),
                agent.id.as_str().to_string(),
            )
        });

        assert_eq!(
            agents
                .iter()
                .map(|agent| agent.label.as_str())
                .collect::<Vec<_>>(),
            vec!["alpha", "Zulu", "beta", "Delta", "Aardvark"]
        );
    }

    #[test]
    fn agent_sidebar_follows_shared_usage_and_manual_ordering_within_groups() {
        let definitions = vibex_core::builtin_agent_definitions();
        let mut agents = definitions
            .iter()
            .take(3)
            .map(|definition| AgentSnapshotEntry::from_definition(definition, None, None))
            .collect::<Vec<_>>();
        for (agent, (label, added, enabled)) in agents.iter_mut().zip([
            ("Alpha", true, true),
            ("Beta", true, true),
            ("Gamma", true, true),
        ]) {
            agent.label = label.to_string();
            agent.added = added;
            agent.enabled = enabled;
        }
        let first_id = agents[0].id.as_str().to_string();
        let second_id = agents[1].id.as_str().to_string();
        let third_id = agents[2].id.as_str().to_string();

        let sort =
            |strategy: AgentSortStrategy, usage: BTreeMap<String, u64>, manual: Vec<String>| {
                let entries = agents
                    .iter()
                    .map(|agent| AgentOrderEntry {
                        id: agent.id.as_str().to_string(),
                        label: agent.label.clone(),
                    })
                    .collect::<Vec<_>>();
                let shared_order = ordered_agent_ids(
                    &entries,
                    &AgentOrdering::new(strategy, manual).with_usage_counts(usage),
                );
                let mut agents = agents.clone();
                agents.sort_by_cached_key(|agent| {
                    (
                        management_agent_group(agent),
                        shared_order
                            .iter()
                            .position(|id| id == agent.id.as_str())
                            .unwrap_or(usize::MAX),
                        agent.id.as_str().to_string(),
                    )
                });
                agents
                    .iter()
                    .map(|agent| agent.id.as_str().to_string())
                    .collect::<Vec<_>>()
            };

        // Usage frequency puts the most used agent first.
        let mut usage = BTreeMap::new();
        usage.insert(third_id.clone(), 5);
        usage.insert(first_id.clone(), 2);
        assert_eq!(
            sort(AgentSortStrategy::UsageFrequency, usage, Vec::new()),
            vec![third_id.clone(), first_id.clone(), second_id.clone()]
        );

        // A manual drag order wins over the strategy.
        assert_eq!(
            sort(
                AgentSortStrategy::Alphabetical,
                BTreeMap::new(),
                vec![second_id.clone(), first_id.clone()]
            ),
            vec![second_id, first_id, third_id]
        );
    }

    #[test]
    fn agent_install_links_match_tauri_agent_identities() {
        let snapshots = vibex_core::builtin_agent_definitions()
            .iter()
            .map(|definition| AgentSnapshotEntry::from_definition(definition, None, None))
            .collect::<Vec<_>>();
        let codex = snapshots
            .iter()
            .find(|agent| agent.id.as_str() == "codex")
            .expect("Codex is present in the built-in catalog");
        assert_eq!(
            agent_install_url(codex),
            Some("https://developers.openai.com/codex/cli")
        );
        let gemini = snapshots
            .iter()
            .find(|agent| agent.id.as_str() == "gemini")
            .expect("Gemini is present in the built-in catalog");
        assert_eq!(agent_install_url(gemini), Some("https://geminicli.com"));
        let cursor = snapshots
            .iter()
            .find(|agent| agent.id.as_str() == "cursor")
            .expect("Cursor is present in the built-in catalog");
        assert_eq!(
            agent_install_url(cursor),
            Some("https://docs.cursor.com/en/cli/overview")
        );
    }
}

#[cfg(test)]
mod gateway_surface_tests {
    use super::*;

    /// The NSH native import modal projects grouped, sorted candidate rows and
    /// opens/closes cleanly without mounting a legacy GPUI dialog.
    #[gpui::test]
    fn the_import_picker_list_paints_its_rows(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_reduce_motion(true);
        });
        let (center, cx) = cx.add_window_view(ManagementCenter::new);
        let codex = AgentId::parse("codex").expect("valid Agent id");
        let options = super::tests::provider_options(&[(PROVIDER_OPTION_NATIVE_SOURCE, "codex")]);
        let preview = vibex_core::ProviderNativeImportPreview {
            preview_id: vibex_core::RequestId::parse("request_preview").expect("valid preview id"),
            sources: vec![vibex_core::ProviderNativeImportSource::Codex],
            files: Vec::new(),
            items: (0..24)
                .map(|index| {
                    let mut item = super::tests::native_import_item(
                        &format!("request_import_{index}"),
                        vibex_core::ProviderNativeImportSource::Codex,
                        &codex,
                        vibex_core::ProviderNativeImportItemStatus::Importable,
                        options.clone(),
                    );
                    item.base_url = Some("https://relay.example.com/v1".to_string());
                    item
                })
                .collect(),
            diagnostics: Vec::new(),
            created_at_ms: 1,
        };
        cx.update(|_, cx| {
            center.update(cx, |center, cx| {
                center.native_import_target = Some(codex.clone());
                center.native_import_picker = Some(preview.clone());
                center.open_native_import_modal(cx);
                let snapshot = center.build_management_nsh_snapshot(2, true, cx);
                let modal = snapshot
                    .native_import_modal
                    .as_ref()
                    .expect("native import modal should be projected when open");
                assert!(modal.scoped_to_agent);
                assert_eq!(modal.sources.len(), 1);
                assert_eq!(modal.sources[0].source_id, "codex");
                assert_eq!(modal.sources[0].items.len(), 24);

                center.close_native_import_modal(cx);
                let closed_snapshot = center.build_management_nsh_snapshot(3, true, cx);
                assert!(closed_snapshot.native_import_modal.is_none());
            });
        });
    }

    /// The route-group tab is a second view of one page, and it has to render
    /// without an Agent and without a selected group.
    ///
    /// The tab is reachable before any Provider exists and before any group has
    /// been created, which used to be the state the page avoided by never
    /// showing groups at all. Drawing it proves the empty state and the detail
    /// fallback both resolve.
    #[gpui::test]
    fn the_route_group_tab_renders_without_a_selection(cx: &mut gpui::TestAppContext) {
        cx.update(gpui_component::init);
        let (center, cx) = cx.add_window_view(ManagementCenter::new);
        cx.update(|_, cx| {
            center.update(cx, |center, cx| {
                center.providers_sidebar_tab = ProviderSidebarTab::RouteGroups;
                center.selected_global_route_id = None;
                cx.notify();
            });
        });
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        assert_eq!(
            cx.update(|_, cx| center.read(cx).providers_sidebar_tab),
            ProviderSidebarTab::RouteGroups,
            "the tab survives a draw, so the column and the pane agree on it"
        );
    }

    /// The Provider controls toolbar draws, and its menus keep the list's
    /// current filter and sort.
    ///
    /// The band mixes a search input with two menu buttons; hosting an input
    /// inside the kit toolbar is the one composition the toolbar's own
    /// keyboard contract warns about, so a real frame is worth drawing here.
    #[gpui::test]
    fn the_provider_controls_toolbar_draws_with_an_input_and_two_menus(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(gpui_component::init);
        let (center, cx) = cx.add_window_view(ManagementCenter::new);
        cx.update(|_, cx| {
            center.update(cx, |center, cx| {
                center.provider_list_filter = ProviderListFilter::NeedsKey;
                center.provider_sort = ProviderSort::Health;
                cx.notify();
            });
        });
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.update(|_, cx| {
            center.update(cx, |center, cx| {
                center.provider_list_filter = ProviderListFilter::All;
                center.provider_sort = ProviderSort::Name;
                cx.notify();
            });
        });
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        assert_eq!(
            cx.update(|_, cx| center.read(cx).provider_list_filter),
            ProviderListFilter::All,
            "the filter survives a draw with the toolbar in place"
        );
        assert_eq!(
            cx.update(|_, cx| center.read(cx).provider_sort),
            ProviderSort::Name,
            "the sort survives a draw with the toolbar in place"
        );
    }

    /// A group saved as a model group must have a row and a detail pane.
    ///
    /// New groups open as model groups, so this is the shape a reader sees
    /// right after pressing Create. Filtering the list to provider groups left
    /// the page looking empty while the gateway counted the saved record.
    #[gpui::test]
    fn the_route_group_tab_renders_a_model_group(cx: &mut gpui::TestAppContext) {
        cx.update(gpui_component::init);
        let (center, cx) = cx.add_window_view(ManagementCenter::new);
        let provider = vibex_core::ModelProviderProfile {
            display_name: "DeepSeek".to_string(),
            ..Default::default()
        };
        let route = vibex_core::ModelRoute {
            display_name: "Route group".to_string(),
            kind: vibex_core::RouteKind::ModelGroup,
            agent_model_id: Some("deepseek-flash".to_string()),
            members: vec![vibex_core::ModelRouteMember::new(
                provider.id.clone(),
                "deepseek-v4.1-flash",
                0,
            )],
            status: vibex_core::RouteStatus::Enabled,
            ..Default::default()
        };
        let selected = route.id.to_string();
        cx.update(|_, cx| {
            center.update(cx, |center, cx| {
                center.providers_sidebar_tab = ProviderSidebarTab::RouteGroups;
                center.selected_global_route_id = Some(selected);
                center.providers = vec![provider];
                center.model_routes = vec![route];
                cx.notify();
            });
        });
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        assert_eq!(
            cx.update(|_, cx| center.read(cx).providers_sidebar_tab),
            ProviderSidebarTab::RouteGroups,
            "the model group renders on the route-group tab"
        );
    }

    /// The gateway section must describe itself in the same three states a
    /// user can be in: serving, unable to serve, and switched off. A silent
    /// degraded state is the one outcome this surface exists to prevent.
    #[test]
    fn gateway_runtime_text_names_every_state() {
        let running = vibex_core::ModelGatewayRuntimeState::running(3425, 2);
        assert!(gateway_runtime_text(&running).contains("3425"));

        let unavailable = vibex_core::ModelGatewayRuntimeState::unavailable("port is in use");
        assert_eq!(gateway_runtime_text(&unavailable), "port is in use");
        assert_eq!(
            unavailable.base_url(),
            None,
            "a stopped gateway must not publish an address an Agent could cache"
        );

        let disabled = vibex_core::ModelGatewayRuntimeState {
            status: vibex_core::ModelGatewayStatus::Disabled,
            notice: Some("The gateway is turned off".to_string()),
            ..vibex_core::ModelGatewayRuntimeState::default()
        };
        assert_eq!(gateway_runtime_text(&disabled), "The gateway is turned off");
    }

    /// An adopted suggestion is recorded as coming from the catalogue, and a
    /// hand-typed value is not.
    ///
    /// This is the rule the Provider spec states in terms of inference: a
    /// catalogue value is data the user adopted, so it must be distinguishable
    /// from a declaration rather than indistinguishable from one.
    #[test]
    fn an_adopted_value_is_marked_as_catalog_and_a_typed_one_is_not() {
        use vibex_core::{ModelCapabilitySource, ProviderModelCapabilities};
        let mut capabilities = ProviderModelCapabilities {
            context_tokens: Some(128_000),
            ..ProviderModelCapabilities::default()
        };
        capabilities.set_source("contextTokens", ModelCapabilitySource::Catalog);
        assert_eq!(
            capabilities.adopted_from_catalog().collect::<Vec<_>>(),
            vec!["contextTokens"]
        );

        // The user edits the field: the value stays, the provenance goes.
        capabilities.context_tokens = Some(64_000);
        capabilities.set_source("contextTokens", ModelCapabilitySource::Declared);
        assert!(
            capabilities.adopted_from_catalog().next().is_none(),
            "a hand-typed value must not still claim to be from the catalogue"
        );
        assert_eq!(capabilities.context_tokens, Some(64_000));
    }

    /// A catalogue value never reaches the projection without the user acting.
    ///
    /// An empty suggestion leaves every capability undeclared, which is what
    /// "no catalogue" must look like: nothing invented, nothing guessed from a
    /// model id.
    #[test]
    fn an_absent_suggestion_declares_nothing() {
        let capabilities = vibex_core::ProviderModelCapabilities::default();
        assert!(capabilities.is_empty());
        assert!(capabilities.adopted_from_catalog().next().is_none());
    }

    /// The token ceiling round-trips through the grouping the page displays.
    ///
    /// The field shows `1,000,000`; a parser that refused the comma would make
    /// the displayed value unsaveable, and one that silently read `1,5` as
    /// something would set a ceiling the user never asked for.
    #[test]
    fn a_token_ceiling_accepts_the_grouping_it_displays() {
        use vibex_core::GatewayTokenWindow;
        assert_eq!(gateway_token_count(1_000_000), "1,000,000");
        assert_eq!(gateway_token_count(20_000_000), "20,000,000");
        assert_eq!(gateway_token_count(999), "999");
        assert_eq!(gateway_token_count(0), "0");

        let limit = parse_gateway_token_limit("1,000,000", GatewayTokenWindow::Day).unwrap();
        assert_eq!(limit.tokens, 1_000_000);
        assert_eq!(limit.window, GatewayTokenWindow::Day);
        assert_eq!(
            parse_gateway_token_limit(" 20_000_000 ", GatewayTokenWindow::Month).unwrap(),
            vibex_core::GatewayTokenLimit {
                tokens: 20_000_000,
                window: GatewayTokenWindow::Month,
            }
        );

        assert!(parse_gateway_token_limit("", GatewayTokenWindow::Day).is_err());
        assert!(parse_gateway_token_limit("0", GatewayTokenWindow::Day).is_err());
        assert!(parse_gateway_token_limit("-1", GatewayTokenWindow::Day).is_err());
        assert!(parse_gateway_token_limit("1.5", GatewayTokenWindow::Day).is_err());
        assert!(parse_gateway_token_limit("many", GatewayTokenWindow::Day).is_err());
    }

    /// A window is a word on screen, never the stored enum id.
    #[test]
    fn a_token_window_is_named_in_words() {
        use vibex_core::GatewayTokenWindow;
        // English happens to use the same word as the id, so the assertion
        // that matters is the translated one: a stored `day` in a Chinese page
        // would be an untranslated enum leaking through.
        for window in GatewayTokenWindow::ALL {
            assert!(!gateway_token_window_label_for(ResolvedLocale::En, window).is_empty());
            let chinese = gateway_token_window_label_for(ResolvedLocale::ZhCn, window);
            assert!(!chinese.is_empty());
            assert_ne!(chinese, window.id());
        }
    }

    /// The wake-up targets the soonest future deadline, not a past one.
    #[test]
    fn the_cooldown_wakeup_targets_the_soonest_future_deadline() {
        let key = |state| vibex_core::GatewayKeySummary {
            credential_id: vibex_core::RequestId::new(),
            display_name: "Key".to_string(),
            masked_hint: "sk-********abcd".to_string(),
            state,
            used_tokens: 0,
            limits: None,

            models: Vec::new(),
            proxy_url: None,
        };
        let mut snapshot = vibex_core::GatewaySnapshot::default();
        snapshot.upstreams.push(vibex_core::GatewayUpstreamSummary {
            model_provider_profile_id: vibex_core::ModelProviderProfileId::new(),
            display_name: "DeepSeek".to_string(),
            model_count: 1,
            keys: vec![
                key(vibex_core::GatewayKeyState::Cooling {
                    kind: vibex_core::GatewayFailureKind::Rate,
                    until_ms: Some(5_000),
                }),
                key(vibex_core::GatewayKeyState::Cooling {
                    kind: vibex_core::GatewayFailureKind::Credit,
                    until_ms: Some(2_000),
                }),
                key(vibex_core::GatewayKeyState::Invalid),
                // A deadline already in the past must not schedule a wake-up.
                key(vibex_core::GatewayKeyState::Cooling {
                    kind: vibex_core::GatewayFailureKind::Rate,
                    until_ms: Some(500),
                }),
            ],
        });
        assert_eq!(
            next_gateway_cooldown_expiry(&snapshot, 1_000),
            Some(2_000),
            "the soonest deadline still ahead wins"
        );
        snapshot.upstreams.clear();
        assert_eq!(next_gateway_cooldown_expiry(&snapshot, 1_000), None);
    }

    /// The gateway page arms the cooldown wake-up, once at a time.
    #[test]
    fn the_gateway_page_wakes_once_for_a_cooling_key() {
        let source = include_str!("management.rs");
        assert!(source.contains("self.schedule_gateway_cooldown_refresh(cx);"));
        let schedule = source
            .split_once("    fn schedule_gateway_cooldown_refresh(")
            .and_then(|(_, tail)| tail.split_once("\n    /// Applies one gateway request event"))
            .map(|(body, _)| body)
            .expect("the cooldown scheduler should remain inspectable");
        assert!(schedule.contains("if self.gateway_refresh_task.is_some()"));
        assert!(schedule.contains("next_gateway_cooldown_expiry"));
        assert!(schedule.contains("reload_gateway_snapshot(cx)"));
    }

    /// The gateway's name is trimmed, non-empty, and measured in characters.
    #[test]
    fn a_gateway_display_name_is_trimmed_and_bounded() {
        assert_eq!(
            parse_gateway_display_name("  Vibex Gateway  "),
            Ok("Vibex Gateway".to_string())
        );
        assert_eq!(parse_gateway_display_name("网关"), Ok("网关".to_string()));
        assert!(parse_gateway_display_name("   ").is_err());
        assert!(parse_gateway_display_name("").is_err());

        let longest = "a".repeat(vibex_core::ModelGatewaySettings::MAX_DISPLAY_NAME_LEN);
        assert!(parse_gateway_display_name(&longest).is_ok());
        assert!(parse_gateway_display_name(&format!("{longest}a")).is_err());
        // Characters, not bytes: a CJK name of the same length fits.
        let cjk = "名".repeat(vibex_core::ModelGatewaySettings::MAX_DISPLAY_NAME_LEN);
        assert!(parse_gateway_display_name(&cjk).is_ok());
    }

    #[test]
    fn the_gateway_default_name_is_localized_by_the_surface() {
        let source = include_str!("management.rs");
        let helper = source
            .split_once("fn gateway_display_name(")
            .and_then(|(_, tail)| tail.split_once("\nfn parse_gateway_display_name("))
            .map(|(body, _)| body)
            .expect("the localized Gateway name helper should remain inspectable");
        assert!(helper.contains("Vibex Gateway"));
        assert!(helper.contains("Vibex 网关"));
        assert!(helper.contains("Vibex 閘道"));
        assert!(source.contains("gateway_display_name(&gateway.settings)"));
        assert!(source.contains("gateway_display_name(&snapshot.settings)"));
    }

    #[test]
    fn the_provider_form_writes_either_scope() {
        let controller = include_str!("management/controller_providers.rs");
        let save = controller
            .split_once("    fn nsh_save_provider_form(")
            .and_then(|(_, tail)| tail.split_once("\n    fn nsh_fetch_shared_provider_models("))
            .map(|(body, _)| body)
            .expect("the NSH Provider form save path should remain inspectable");
        assert!(save.contains("update_shared_provider("));
        assert!(save.contains("create_model_provider_profile("));
        assert!(save.contains("configured_models"));
        assert!(save.contains("default_model_id"));
        assert!(save.contains("proxy_policy"));
        assert!(save.contains("metadata.catalog_id"));
        assert!(save.contains("metadata.only_through_route_groups"));
        assert!(save.contains("profile.headers = headers"));

        let form_ui =
            include_str!("../../../crates/vibex-management-ui/src/providers/provider_form.rs");
        assert!(form_ui.contains("pub fn render_provider_form_sections("));
        let create_ui = include_str!("../../../crates/vibex-management-ui/src/providers/create.rs");
        let detail_ui =
            include_str!("../../../crates/vibex-management-ui/src/providers/provider_detail.rs");
        assert!(create_ui.contains("ManagementCommand::SaveProviderForm"));
        assert!(detail_ui.contains("ManagementCommand::SaveProviderForm"));
    }

    #[test]
    fn the_shared_provider_workbench_has_four_tabs_and_default_source_bindings() {
        let bridge = include_str!("../../../crates/vibex-management-ui/src/bridge.rs");
        let detail_ui =
            include_str!("../../../crates/vibex-management-ui/src/providers/provider_detail.rs");
        let mod_ui = include_str!("../../../crates/vibex-management-ui/src/providers/mod.rs");
        let controller = include_str!("management/controller_providers.rs");
        for tab in [
            "ProviderDetailTab::Overview",
            "ProviderDetailTab::Keys",
            "ProviderDetailTab::Models",
            "ProviderDetailTab::Settings",
        ] {
            assert!(
                bridge.contains(tab) || detail_ui.contains(tab),
                "the NSH provider workbench must keep {tab}"
            );
        }
        assert!(mod_ui.contains("ManagementCommand::SetAgentDefaultSharedProvider"));
        assert!(mod_ui.contains("ManagementCommand::SetAgentDefaultRouteGroupSource"));
        assert!(controller.contains("set_agent_default_model_source("));
    }

    #[test]
    fn endpoint_probes_advanced_controls_and_row_keyboard_are_wired() {
        let detail_ui =
            include_str!("../../../crates/vibex-management-ui/src/providers/provider_detail.rs");
        let controller = include_str!("management/controller_providers.rs");
        for marker in [
            "ManagementCommand::ProbeProviderEndpoints",
            "ManagementCommand::AdoptFastestProviderEndpoint",
            "ManagementCommand::SaveProviderExtraBody",
            "ManagementCommand::SaveProviderOverridesJson",
            "ProviderBehaviourPatch::AuthHeaderMode",
            "ProviderBehaviourPatch::AllowInsecureTls",
        ] {
            assert!(
                detail_ui.contains(marker) || controller.contains(marker),
                "NSH provider workbench must keep {marker}"
            );
        }
        assert!(controller.contains("probe_shared_provider_endpoints("));
        assert!(controller.contains("nsh_adopt_fastest_provider_endpoint("));
    }

    #[test]
    fn traffic_ranges_requests_paging_and_no_export_entry() {
        let source = include_str!("management.rs");
        let mod_ui = include_str!("../../../crates/vibex-management-ui/src/providers/mod.rs");
        let routes_ui =
            include_str!("../../../crates/vibex-management-ui/src/providers/routes_table.rs");
        let bridge = include_str!("management/nsh_bridge_providers.rs");
        assert!(mod_ui.contains("ManagementCommand::SetTrafficRange"));
        assert!(mod_ui.contains(".top_error") && bridge.contains("top_error"));
        assert!(routes_ui.contains("Load older"));
        assert!(routes_ui.contains("ManagementCommand::LoadOlderGatewayRequests"));
        assert!(routes_ui.contains("ManagementCommand::SelectGatewayRequestDay"));
        let production = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(
            !production.contains("self.render_native_export_card(cx)"),
            "the Advanced page must not render an export card"
        );
    }

    /// Import is a picker, not a one-click batch.
    ///
    /// The NSH native import modal owns the check state and groups candidates by
    /// source, and the host commit command writes only the checked item ids.
    #[test]
    fn native_import_is_a_picker_grouped_by_source() {
        let source = include_str!("management.rs");
        let bridge = include_str!("management/nsh_bridge.rs");
        let overlays = include_str!("../../../crates/vibex-management-ui/src/overlays.rs");
        let controller = include_str!("management/controller_providers.rs");
        for (file, text, marker) in [
            ("management.rs", source, "fn open_native_import_modal("),
            ("management.rs", source, "fn close_native_import_modal("),
            ("management.rs", source, "fn confirm_native_import_items("),
            (
                "nsh_bridge.rs",
                bridge,
                "fn build_native_import_modal_view(",
            ),
            (
                "overlays.rs",
                overlays,
                "pub fn render_native_import_modal(",
            ),
            (
                "overlays.rs",
                overlays,
                "ManagementCommand::ConfirmNativeImport",
            ),
            (
                "overlays.rs",
                overlays,
                "ManagementCommand::CloseNativeImportModal",
            ),
            (
                "controller_providers.rs",
                controller,
                "ManagementCommand::ConfirmNativeImport",
            ),
        ] {
            assert!(text.contains(marker), "{file} must keep {marker}");
        }
        // The completion reports through the notice toast, not a legacy GPUI
        // banner or GPUI Dialog.
        let production = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(!production.contains("management-provider-import-report"));
        assert!(!production.contains("render_native_import_report"));
        assert!(
            !production.contains("ManagementNativeImportDialog"),
            "legacy GPUI ManagementNativeImportDialog must remain deleted"
        );
        assert!(!source.contains(&["fn preview_native_", "import("].concat()));
    }

    /// The NSH native import modal shows per-source counts on tabs and the
    /// total checked count across all sources in its footer, inside a bounded
    /// scrollable list.
    #[test]
    fn native_import_shows_counts_on_its_tabs_and_its_footer() {
        let overlays = include_str!("../../../crates/vibex-management-ui/src/overlays.rs");
        assert!(overlays.contains("NativeImportModalLocalState"));
        assert!(overlays.contains("scroll().w_full().max_h(px(320.0))"));
        assert!(overlays.contains("picked.len()"));
        assert!(overlays.contains("group.items.len()"));
        assert!(
            !overlays
                .lines()
                .filter(|line| !line.trim_start().starts_with("//"))
                .any(|line| line.contains(".border")),
            "NSH native import modal must remain borderless tonal"
        );
    }

    /// Opening the NSH native import modal defaults to the first source with
    /// candidates and starts with nothing pre-checked.
    #[test]
    fn native_import_opens_on_a_source_that_has_records() {
        let overlays = include_str!("../../../crates/vibex-management-ui/src/overlays.rs");
        let bridge = include_str!("management/nsh_bridge.rs");
        assert!(
            overlays.contains("self.picked_ids.set(BTreeSet::new())"),
            "NSH native import modal must open with nothing checked"
        );
        assert!(
            overlays.contains(".first()") && overlays.contains(".map(|s| s.source_id.clone())"),
            "NSH native import modal must default to the first source that has candidates"
        );
        assert!(
            bridge.contains("native_import_moves_its_secret(item)"),
            "host projection must distinguish migrated CC Switch keys from missing placeholders"
        );
    }

    /// An imported placeholder is a Key with no Secret, and says so.
    ///
    /// The row used to fall back to the fixed mask whenever `masked_hint` was
    /// empty, so a placeholder looked exactly like a stored Key; the eye then
    /// failed when clicked. The state, not the mask, is what the row reads.
    #[test]
    fn a_key_without_a_value_does_not_wear_a_mask() {
        let placeholder = vibex_core::ModelProviderCredentialReference {
            status: vibex_core::AgentCredentialStatus::Missing,
            credential: vibex_core::AgentCredential::ApiKey {
                secret: vibex_core::ProjectionSecretReference {
                    id: vibex_core::RequestId::new(),
                    backend: ProviderSecretBackend::Placeholder,
                    setup_state: ProviderSecretSetupState::Missing,
                    lookup_key: "OPENAI_API_KEY".to_string(),
                    redacted_hint: "not configured".to_string(),
                    revision: 1,
                    legacy_secret_reference_id: None,
                },
                target_hint: None,
            },
            ..Default::default()
        };
        assert!(!provider_credential_has_value(&placeholder));
        assert!(!provider_credential_can_reveal(&placeholder));

        let mut stored = placeholder.clone();
        stored.status = vibex_core::AgentCredentialStatus::Ready;
        stored.masked_hint = "sk-********abcd".to_string();
        if let vibex_core::AgentCredential::ApiKey { secret, .. } = &mut stored.credential {
            secret.backend = ProviderSecretBackend::OsKeychain;
            secret.setup_state = ProviderSecretSetupState::Available;
        }
        assert!(provider_credential_has_value(&stored));
        assert!(provider_credential_can_reveal(&stored));

        // An environment reference is a real value but not one this runtime can
        // read back, so the row shows it without offering the eye.
        let mut environment = stored.clone();
        if let vibex_core::AgentCredential::ApiKey { secret, .. } = &mut environment.credential {
            secret.backend = ProviderSecretBackend::Environment;
        }
        assert!(provider_credential_has_value(&environment));
        assert!(!provider_credential_can_reveal(&environment));

        let bridge = include_str!("management/nsh_bridge_providers.rs");
        let detail_ui =
            include_str!("../../../crates/vibex-management-ui/src/providers/provider_detail.rs");
        let projector = bridge
            .split_once("    fn project_credential_view(")
            .and_then(|(_, tail)| tail.split_once("\n    fn "))
            .map(|(body, _)| body)
            .expect("the NSH credential projector should remain inspectable");
        assert!(
            projector.contains("provider_credential_has_value(cred)")
                && projector.contains("Not configured"),
            "a placeholder must name its state instead of wearing a mask"
        );
        assert!(
            projector.contains("provider_credential_can_reveal(cred)")
                && detail_ui.contains("if cred.can_reveal"),
            "the reveal eye must only appear for secrets that can be read back"
        );
    }

    #[test]
    fn keys_can_carry_a_model_scope_and_proxy() {
        let controller = include_str!("management/controller_providers.rs");
        let detail_ui =
            include_str!("../../../crates/vibex-management-ui/src/providers/provider_detail.rs");
        for marker in [
            "ManagementCommand::SaveProviderKeyScopeProxy",
            "ManagementCommand::TestProviderKey",
            "ManagementCommand::TestProviderKeyProxy",
        ] {
            assert!(
                detail_ui.contains(marker) && controller.contains(marker),
                "NSH Key scope must keep {marker}"
            );
        }
        for marker in [
            "nsh_save_provider_key_scope_proxy(",
            "test_shared_provider_key(",
            "test_shared_provider_proxy(",
        ] {
            assert!(
                controller.contains(marker),
                "controller_providers must keep {marker}"
            );
        }
        let source = include_str!("management.rs");
        assert!(source.contains("test_model_provider_credential("));
        assert!(source.contains("test_model_provider_proxy("));
    }

    #[test]
    fn gateway_settings_expose_alert_thresholds_and_timeouts() {
        let controller = include_str!("management/controller_providers.rs");
        let gateway_ui =
            include_str!("../../../crates/vibex-management-ui/src/providers/gateway.rs");
        assert!(gateway_ui.contains("ManagementCommand::SaveGatewaySettings"));
        for marker in [
            "fn nsh_save_gateway_settings(",
            "error_rate_warn_percent",
            "latency_warn_ms",
            "default_connect_timeout_ms",
            "default_request_timeout_ms",
            "default_stream_idle_timeout_ms",
        ] {
            assert!(
                controller.contains(marker),
                "Gateway settings controller must keep {marker}"
            );
        }
    }

    #[test]
    fn binding_pills_toggle_and_guard_the_last_source() {
        let controller = include_str!("management/controller_providers.rs");
        let mod_ui = include_str!("../../../crates/vibex-management-ui/src/providers/mod.rs");
        for marker in [
            "ManagementCommand::BindSharedProviderAgent",
            "ManagementCommand::BindRouteGroupAgent",
            "ManagementCommand::SetAgentDefaultSharedProvider",
            "ManagementCommand::SetAgentDefaultRouteGroupSource",
        ] {
            assert!(
                mod_ui.contains(marker) && controller.contains(marker),
                "NSH binding pills must keep {marker}"
            );
        }
        assert!(controller.contains("try_unbind_model_source("));
        assert!(controller.contains("UnbindModelSource::Route"));
        assert!(controller.contains("This is the Agent's only model source"));
    }

    /// The click paints the Agent pill before the write or its snapshot lands.
    #[test]
    fn pending_bindings_paint_before_the_snapshot_arrives() {
        let provider = vibex_core::ModelProviderProfile {
            display_name: "Pending Provider".to_string(),
            ..Default::default()
        };
        let provider_id = provider.id.as_str().to_string();
        let mut rows = shared_provider_rows(&[provider], &[]);
        assert!(rows[0].agents.is_empty());

        let binds = BTreeMap::from([(
            (provider_id.clone(), "codex".to_string()),
            vibex_core::ProviderProfileId::new(),
        )]);
        apply_pending_provider_bindings(&mut rows, &binds, &BTreeSet::new());
        assert!(rows[0].agents.contains("codex"));

        let unbinds = BTreeSet::from([(provider_id, "codex".to_string())]);
        apply_pending_provider_bindings(&mut rows, &BTreeMap::new(), &unbinds);
        assert!(!rows[0].agents.contains("codex"));
    }

    #[test]
    fn advanced_overrides_round_trip_through_metadata() {
        let controller = include_str!("management/controller_providers.rs");
        let detail_ui =
            include_str!("../../../crates/vibex-management-ui/src/providers/provider_detail.rs");
        assert!(detail_ui.contains("ManagementCommand::SaveProviderOverridesJson"));
        for marker in [
            "nsh_save_provider_overrides_json(",
            "authHeaderMode",
            "tlsAcceptInvalid",
            "streamIdleTimeoutMs",
            "modelAliases",
        ] {
            assert!(
                controller.contains(marker),
                "advanced overrides controller must keep {marker}"
            );
        }
    }

    /// The request-body fields are their own editor, and the metadata JSON
    /// editor no longer carries them.
    ///
    /// Two writers for one stored object is the failure this pins down: the
    /// JSON editor wrote `extraBody` back wholesale, so saving the other
    /// overrides would undo a field the row editor had just added.
    #[test]
    fn request_body_fields_have_their_own_editor() {
        let controller = include_str!("management/controller_providers.rs");
        let detail_ui =
            include_str!("../../../crates/vibex-management-ui/src/providers/provider_detail.rs");
        for marker in [
            "ManagementCommand::SaveProviderExtraBody",
            "provider_extra_body",
        ] {
            assert!(
                detail_ui.contains(marker),
                "the NSH request body editor must keep {marker}"
            );
        }
        assert!(controller.contains("fn nsh_save_provider_extra_body("));
        assert!(controller.contains("profile.metadata.extra_body_json"));
        // The metadata JSON editor must not read or write the same field, or the
        // two would overwrite each other's saves.
        let overrides = controller
            .split_once("    fn nsh_save_provider_overrides_json(")
            .and_then(|(_, tail)| tail.split_once("\n    // ── Route Groups"))
            .map(|(body, _)| body)
            .expect("the NSH advanced overrides writer should remain inspectable");
        assert!(
            !overrides.contains("extra_body_json"),
            "body fields moved out of the advanced JSON editor"
        );
        assert!(
            !overrides.contains("\"extraBody\""),
            "the advanced JSON object must not offer a second body-field writer"
        );
    }

    #[test]
    fn shared_keys_support_batch_add_and_limits() {
        let controller = include_str!("management/controller_providers.rs");
        let detail_ui =
            include_str!("../../../crates/vibex-management-ui/src/providers/provider_detail.rs");
        for marker in [
            "ManagementCommand::AddProviderKeysBatch",
            "ManagementCommand::PreferProviderKey",
            "ManagementCommand::SetProviderKeyEnabled",
            "ManagementCommand::SaveProviderKeyLimits",
        ] {
            assert!(
                detail_ui.contains(marker) && controller.contains(marker),
                "NSH shared Keys must keep {marker}"
            );
        }
        assert!(controller.contains("fn nsh_add_provider_keys_batch("));
    }

    /// The route map plays what the gateway announced, not a guess: every
    /// event reaches the trails it is drawn from, and a request already
    /// running when the page opens is drawn from the live table.
    #[test]
    fn the_route_map_is_drawn_from_gateway_events() {
        let source = include_str!("management.rs");
        let handler = source
            .split_once("    pub(crate) fn apply_gateway_event(")
            .and_then(|(_, tail)| tail.split_once("    fn schedule_gateway_requests_reload("))
            .map(|(body, _)| body)
            .expect("the gateway event handler should remain inspectable");
        assert!(handler.contains("self.note_gateway_trail(&event)"));

        let routes = include_str!("management/provider_workspace/routes.rs");
        for marker in [
            "GatewayEvent::Began",
            "GatewayEvent::FirstToken",
            "GatewayEvent::Ended",
            "GatewayRouteTrail::from_inflight(inflight)",
        ] {
            assert!(routes.contains(marker), "the route map must keep {marker}");
        }
        let bridge = include_str!("management/nsh_bridge_providers.rs");
        let canvas =
            include_str!("../../../crates/vibex-management-ui/src/providers/route_stage_canvas.rs");
        assert!(bridge.contains("fn build_gateway_live_slice("));
        assert!(canvas.contains("pub fn render_route_stage_canvas("));
    }

    #[test]
    fn gateway_requests_can_be_searched_and_filtered() {
        let routes_ui =
            include_str!("../../../crates/vibex-management-ui/src/providers/routes_table.rs");
        let routes_runtime = include_str!("management/provider_workspace/routes.rs");
        for marker in [
            "ManagementCommand::SelectGatewayRequestDay",
            "ManagementCommand::LoadOlderGatewayRequests",
            "ConfirmModalState::ClearGatewayRequests",
            "Load older",
        ] {
            assert!(
                routes_ui.contains(marker),
                "the NSH request records table must keep {marker}"
            );
        }
        assert!(routes_runtime.contains("GatewayRequestRange::Day(day)"));
        assert!(routes_runtime.contains("load_gateway_request_page("));
        assert!(
            !routes_ui.contains("清除记录…"),
            "the clear action says what it does without trailing dots"
        );
    }

    #[test]
    fn the_route_group_workbench_has_three_tabs_and_overview_owns_traffic() {
        let source = include_str!("management.rs");
        let route_group_ui =
            include_str!("../../../crates/vibex-management-ui/src/providers/route_group.rs");
        let tabs = source
            .split_once("enum RouteGroupDetailTab {")
            .and_then(|(_, tail)| tail.split_once('}'))
            .map(|(body, _)| body)
            .expect("the route-group tab enum should remain inspectable");
        assert!(
            !tabs.contains("Traffic"),
            "traffic is no longer a destination of its own"
        );
        for marker in [
            "RouteGroupDetailTab::Overview",
            "RouteGroupDetailTab::Members",
            "RouteGroupDetailTab::Settings",
            "ManagementCommand::SetRouteGroupDetailTab",
            "ws_traffic_card(",
        ] {
            assert!(
                route_group_ui.contains(marker),
                "the NSH route-group workbench must keep {marker}"
            );
        }
    }

    /// The route map and the requests it is picked from are one tab: a
    /// record that pins nothing it can be seen beside is the old split.
    #[test]
    fn the_gateway_workbench_has_four_tabs_and_overview_owns_traffic() {
        let gateway_ui =
            include_str!("../../../crates/vibex-management-ui/src/providers/gateway.rs");
        let tabs = gateway_ui
            .split_once("let tab_order: [GatewayDetailTab; 4] = [")
            .and_then(|(_, tail)| tail.split_once("];"))
            .map(|(body, _)| body)
            .expect("the NSH gateway tab list should remain inspectable");
        let order = [
            "GatewayDetailTab::Overview",
            "GatewayDetailTab::Routing",
            "GatewayDetailTab::Keys",
            "GatewayDetailTab::Settings",
        ];
        let positions = order
            .iter()
            .map(|tab| tabs.find(tab).unwrap_or_else(|| panic!("missing {tab}")))
            .collect::<Vec<_>>();
        assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(!gateway_ui.contains("GatewayDetailTab::Traffic"));
        assert!(gateway_ui.contains("render_gateway_routing_tab("));
        assert!(gateway_ui.contains("ws_traffic_card("));
        assert!(gateway_ui.contains("ManagementCommand::SetGatewayDetailTab"));
    }

    #[test]
    fn the_models_tab_searches_filters_and_sets_defaults() {
        let detail_ui =
            include_str!("../../../crates/vibex-management-ui/src/providers/provider_detail.rs");
        let controller = include_str!("management/controller_providers.rs");
        for marker in [
            "Turn on all",
            "ManagementCommand::SetAllProviderModelsEnabled",
            "ManagementCommand::SetProviderDefaultModel",
            "\"reasoning\"",
            "\"vision\"",
        ] {
            assert!(
                detail_ui.contains(marker),
                "the NSH Models tab must keep {marker}"
            );
        }
        assert!(controller.contains("set_shared_provider_models_enabled("));
        assert!(controller.contains("set_shared_provider_default_model("));
    }

    #[test]
    fn the_provider_list_can_favorite_filter_and_sort() {
        let sidebar_ui =
            include_str!("../../../crates/vibex-management-ui/src/providers/sidebar.rs");
        let detail_ui =
            include_str!("../../../crates/vibex-management-ui/src/providers/provider_detail.rs");
        let controller = include_str!("management/controller_providers.rs");
        let source = include_str!("management.rs");
        for marker in [
            "ProviderSortKind::RecentlyUpdated",
            "ProviderSortKind::MostAgents",
            "ProviderSortKind::Health",
            "ProviderFilterKind::Shared",
            "item.favorite",
        ] {
            assert!(
                sidebar_ui.contains(marker),
                "the NSH Providers sidebar must keep {marker}"
            );
        }
        assert!(
            detail_ui.contains("ManagementCommand::ToggleProviderFavorite")
                && controller.contains("ManagementCommand::ToggleProviderFavorite"),
            "NSH Provider favorite toggle must stay wired end to end"
        );
        assert!(
            source.contains("management-provider-favorites.json"),
            "favorites persistence path must remain intact"
        );
    }

    /// The catalogue refresh is the one management command that needs a Tokio
    /// reactor, so it must run on the Tokio bridge rather than a GPUI task.
    ///
    /// It used to be spawned with `cx.spawn` and await reqwest there, which
    /// panicked with "there is no reactor running" and took the process down.
    #[test]
    fn the_catalogue_refresh_runs_on_the_tokio_bridge() {
        let source = include_str!("management.rs");
        let refresh = source
            .split_once("    fn refresh_catalog(")
            .and_then(|(_, tail)| tail.split_once("    fn test_shared_provider("))
            .map(|(body, _)| body)
            .expect("the catalogue refresh should remain inspectable");
        assert!(
            refresh.contains("gpui_tokio::Tokio::spawn(cx, async move {"),
            "the network await belongs on a Tokio worker"
        );
        assert!(
            refresh.find("gpui_tokio::Tokio::spawn").unwrap()
                < refresh.find("refresh_model_catalog().await").unwrap(),
            "the request must be spawned, not awaited on the UI task"
        );
        assert!(
            !refresh.contains("self.mutation_task = Some(cx.spawn(async move |_, cx| {\n            let outcome = backend"),
            "the UI task waits for the bridge, it does not perform the fetch"
        );
    }

    #[test]
    fn the_agent_default_source_summary_reads_before_it_edits() {
        let source = include_str!("management.rs");
        let nsh_bridge = include_str!("management/nsh_bridge.rs");
        let sources_ui = include_str!("../../../crates/vibex-management-ui/src/agents/sources.rs");
        let resolver = source
            .split_once("    fn resolved_agent_default_source(")
            .and_then(|(_, tail)| tail.split_once("    fn toggle_route_group_palette_group("))
            .map(|(body, _)| body)
            .expect("the Agent default-source resolver should remain inspectable");
        assert!(resolver.contains("agent_model_source_defaults"));
        assert!(resolver.contains("model_route_id"));
        assert!(resolver.contains("is_default"));
        assert!(resolver.contains("default_source_is_usable"));
        assert!(resolver.contains("explicit_default_source_is_stale"));
        assert!(nsh_bridge.contains("saved default source is unavailable"));
        assert!(sources_ui.contains("Default model source"));
    }

    /// A stale saved default can be cleared without opening another page.
    #[test]
    fn the_agent_default_source_warning_can_clear_the_stale_row() {
        let sources_ui = include_str!("../../../crates/vibex-management-ui/src/agents/sources.rs");
        let controller = include_str!("management/controller_agents.rs");

        assert!(sources_ui.contains("ManagementCommand::ClearAgentDefaultModelSource"));
        assert!(sources_ui.contains("Clear saved default"));
        assert!(controller.contains("self.clear_agent_default_model_source("));
    }

    /// Each translation switch reads and writes exactly its own field.
    #[test]
    fn translation_switches_map_to_their_policy_fields() {
        let mut policy = vibex_core::GatewayTranslatePolicy {
            openai_chat_completions: false,
            ..vibex_core::GatewayTranslatePolicy::default()
        };
        assert!(!GatewayTranslation::ChatCompletions.allowed(&policy));
        assert!(GatewayTranslation::Responses.allowed(&policy));

        for direction in GatewayTranslation::ALL {
            direction.set(&mut policy, false);
        }
        for direction in GatewayTranslation::ALL {
            assert!(!direction.allowed(&policy), "{direction:?}");
        }

        GatewayTranslation::Gemini.set(&mut policy, true);
        assert!(GatewayTranslation::Gemini.allowed(&policy));
        assert!(!GatewayTranslation::ChatCompletions.allowed(&policy));
    }

    /// Every unrelated gateway edit carries the stored limits forward.
    ///
    /// The settings write replaces the whole limit map, so a routing change made
    /// from the same page must not silently clear a limit set earlier.
    #[test]
    fn a_settings_change_keeps_the_stored_limits() {
        let credential = vibex_core::RequestId::new();
        let mut limits = std::collections::BTreeMap::new();
        limits.insert(
            credential.clone(),
            vibex_core::GatewayAccountLimits {
                max_concurrency: Some(2),
                max_rpm: Some(30),
                ..vibex_core::GatewayAccountLimits::default()
            },
        );
        let policy = vibex_core::GatewayPolicy {
            account_limits: limits.clone(),
            translate: vibex_core::GatewayTranslatePolicy {
                anthropic_messages: false,
                ..vibex_core::GatewayTranslatePolicy::default()
            },
            user_agent_mode: vibex_core::GatewayUserAgentMode::GatewayDefault,
            ..vibex_core::GatewayPolicy::default()
        };
        let request = vibex_core::GatewaySettingsUpdateRequest {
            display_name: "Vibex Gateway".to_string(),
            token_limit: None,
            account_limits: policy.account_limits.clone(),
            translate: policy.translate,
            user_agent_mode: Some(policy.user_agent_mode),
            account_updates: Vec::new(),
            error_rate_warn_percent: policy.error_rate_warn_percent,
            latency_warn_ms: policy.latency_warn_ms,
            default_connect_timeout_ms: policy.default_connect_timeout_ms,
            default_request_timeout_ms: policy.default_request_timeout_ms,
            default_stream_idle_timeout_ms: policy.default_stream_idle_timeout_ms,
            cooldown_overrides_ms: policy.cooldown_overrides_ms.clone(),
            expected_revision: 1,
        };
        assert_eq!(
            request.account_limits.get(&credential),
            Some(&vibex_core::GatewayAccountLimits {
                max_concurrency: Some(2),
                max_rpm: Some(30),
                ..vibex_core::GatewayAccountLimits::default()
            })
        );
        assert!(
            !request.translate.anthropic_messages,
            "a routing edit must not re-enable a direction the user turned off"
        );
        assert_eq!(
            request.user_agent_mode,
            Some(vibex_core::GatewayUserAgentMode::GatewayDefault),
            "unrelated gateway edits must carry the stored User-Agent mode forward"
        );
    }

    /// A degraded gateway is reported in words, not only in colour.
    ///
    /// It is also distinct from "not running": the listener is still bound, and
    /// the user has to be able to tell the two apart to know whether restarting
    /// or waiting is the right move.
    #[test]
    fn a_degraded_gateway_says_so_and_names_the_fallback() {
        let degraded = vibex_core::ModelGatewayRuntimeState {
            status: vibex_core::ModelGatewayStatus::Degraded,
            port: Some(3425),
            route_count: Some(1),
            notice: Some(
                "Repeated upstream failures: only one request at a time is let through until a Provider answers."
                    .to_string(),
            ),
            ..vibex_core::ModelGatewayRuntimeState::default()
        };
        assert!(degraded.status.is_listening());
        // Degraded is a scope, not a shutdown: the listener is up, so the
        // groups that did not step aside must keep being routable and the
        // address must stay published.
        assert!(degraded.status.is_routable());
        assert_eq!(
            degraded.base_url().as_deref(),
            Some("http://127.0.0.1:3425")
        );
        assert!(
            gateway_runtime_text(&degraded).contains("only one request at a time"),
            "a degraded gateway says what it is doing, not that it fell back"
        );
    }

    /// A cooldown says when the Key comes back, not just that it is out.
    ///
    /// A 30-second rate limit and an hour-long credit problem used to read the
    /// same, which left the user with no way to tell whether waiting would help.
    #[test]
    fn a_cooldown_names_its_remaining_time() {
        let now = vibex_core::unix_timestamp_ms();
        let in_twelve_minutes = gateway_cooldown_label(Some(now + 12 * 60 * 1000));
        assert!(in_twelve_minutes.contains("12"), "{in_twelve_minutes}");
        assert!(
            in_twelve_minutes.contains("m") || in_twelve_minutes.contains('分'),
            "{in_twelve_minutes}"
        );

        let in_two_hours = gateway_cooldown_label(Some(now + 150 * 60 * 1000));
        assert!(in_two_hours.contains('2'), "{in_two_hours}");

        // An expired or unknown deadline still says the Key is cooling.
        assert_eq!(
            gateway_cooldown_label(Some(now.saturating_sub(1))),
            management_locale_text("Cooling down", "冷却中", "冷卻中")
        );
        assert_eq!(
            gateway_cooldown_label(None),
            management_locale_text("Cooling down", "冷却中", "冷卻中")
        );
    }

    /// The global page lists a shared Provider once and names every Agent that
    /// binds it.
    ///
    /// This is the acceptance criterion the Agent-scoped list could never meet:
    /// the same upstream appeared once per Agent, so a shared Provider looked
    /// like three of them.
    #[test]
    fn a_shared_provider_appears_once_with_every_agent_that_binds_it() {
        let profile = vibex_core::ModelProviderProfile {
            id: vibex_core::ModelProviderProfileId::new(),
            display_name: "DeepSeek".to_string(),
            status: vibex_core::ModelProviderProfileStatus::Enabled,
            ..Default::default()
        };
        let profile_id = profile.id.clone();
        let bindings = ["claude", "codex", "gemini"]
            .into_iter()
            .map(|agent_id| vibex_core::AgentModelProviderBinding {
                model_provider_profile_id: Some(profile_id.clone()),
                agent_id: vibex_core::AgentId::parse(agent_id).unwrap(),
                deleted_at_ms: None,
                ..Default::default()
            })
            .collect::<Vec<_>>();

        let rows = shared_provider_rows(&[profile], &bindings);
        assert_eq!(rows.len(), 1, "one shared Provider must appear once");
        assert_eq!(
            rows[0].agents.len(),
            3,
            "every binding Agent must be named: {:?}",
            rows[0].agents
        );
    }

    /// A soft-deleted binding no longer counts as a user of the Provider.
    #[test]
    fn a_deleted_binding_drops_out_of_the_used_by_list() {
        let profile = vibex_core::ModelProviderProfile {
            id: vibex_core::ModelProviderProfileId::new(),
            display_name: "DeepSeek".to_string(),
            status: vibex_core::ModelProviderProfileStatus::Enabled,
            ..Default::default()
        };
        let profile_id = profile.id.clone();
        let bindings = vec![
            vibex_core::AgentModelProviderBinding {
                model_provider_profile_id: Some(profile_id.clone()),
                agent_id: vibex_core::AgentId::parse("codex").unwrap(),
                ..Default::default()
            },
            vibex_core::AgentModelProviderBinding {
                model_provider_profile_id: Some(profile_id),
                agent_id: vibex_core::AgentId::parse("claude").unwrap(),
                deleted_at_ms: Some(1),
                ..Default::default()
            },
        ];
        assert_eq!(
            shared_provider_rows(&[profile], &bindings)[0].agents.len(),
            1
        );
    }

    /// A running listener is routable even with no route groups, and a group
    /// with no ready Key cannot actually answer.
    ///
    /// The two facts are separate on purpose: "the listener is up" is the
    /// gateway's own state, while "nothing can answer" is a property of the
    /// groups it serves. Treating the second as the first made a fresh
    /// installation look broken.
    #[test]
    fn a_running_gateway_is_routable_and_an_unready_key_is_not() {
        let mut snapshot = vibex_core::GatewaySnapshot {
            runtime: vibex_core::ModelGatewayRuntimeState::running(3425, 0),
            ..vibex_core::GatewaySnapshot::default()
        };
        assert!(
            snapshot.is_routable(),
            "a listener with no groups is up, not broken"
        );
        assert!(
            !snapshot.has_servable_models(),
            "no models means nothing to serve"
        );
        snapshot.upstreams.push(vibex_core::GatewayUpstreamSummary {
            model_provider_profile_id: vibex_core::ModelProviderProfileId::new(),
            display_name: "DeepSeek".to_string(),
            model_count: 1,
            keys: vec![vibex_core::GatewayKeySummary {
                credential_id: vibex_core::RequestId::new(),
                display_name: "Primary".to_string(),
                masked_hint: "sk-********abcd".to_string(),
                state: vibex_core::GatewayKeyState::Cooling {
                    kind: vibex_core::GatewayFailureKind::Credit,
                    until_ms: Some(1),
                },
                used_tokens: 0,
                limits: None,

                models: Vec::new(),
                proxy_url: None,
            }],
        });
        assert_eq!(snapshot.ready_key_count(), 0);
        assert!(snapshot.is_routable(), "the listener is still up");
        assert!(
            !snapshot.has_servable_models(),
            "a cooling Key cannot serve a group"
        );
    }

    /// A plan's filter is what a fetch applies; the ids still come from the
    /// list it was handed.
    ///
    /// The wiring is `offered_models`'s prefix filter plus the preset's
    /// protocol, so a Claude-only plan's Models are stored with the Anthropic
    /// protocol rather than inferred when they are called.
    #[test]
    fn a_preset_filters_a_fetch_and_stamps_its_protocol() {
        let cline = vibex_core::provider_preset(vibex_core::PROVIDER_PRESET_CLINEPASS).unwrap();
        let metered = configured_models_from_preset(
            &cline,
            &["gpt-5".to_string(), "cline-pass/glm-5.3".to_string()],
        );
        assert_eq!(
            metered
                .iter()
                .map(|model| model.id.as_str())
                .collect::<Vec<_>>(),
            vec!["cline-pass/glm-5.3"]
        );
        assert!(
            metered
                .iter()
                .all(|model| model.enabled && model.wire_api == cline.default_wire_api())
        );

        let command = vibex_core::provider_preset(vibex_core::PROVIDER_PRESET_COMMANDCODE).unwrap();
        let models = configured_models_from_preset(
            &command,
            &["claude-sonnet-5".to_string(), "gpt-5".to_string()],
        );
        assert_eq!(models.len(), 2);
        // The preset's default protocol is Chat Completions, and every model
        // the fetch adds is declared with it rather than guessed from its id.
        assert!(
            models
                .iter()
                .all(|model| model.wire_api == command.default_wire_api())
        );
    }

    /// The Agent page lists the Providers its bindings name, not every legacy
    /// Profile that happens to carry its `agent_id`.
    ///
    /// The two disagree exactly when a binding was removed but the legacy
    /// Profile still exists, which is the state a half-finished migration
    /// leaves behind.
    #[test]
    fn an_agents_providers_come_from_its_bindings() {
        use vibex_core::{
            AgentId, AgentModelProviderBinding, AgentModelProviderBindingId, AgentRuntimeProfileId,
            ModelProviderProfileId, ProviderProfileId,
        };

        let agent = AgentId::parse("claude").unwrap();
        let bound = ProviderProfileId::parse("provider_bound").unwrap();
        let unbound = ProviderProfileId::parse("provider_unbound").unwrap();
        let binding = AgentModelProviderBinding {
            id: AgentModelProviderBindingId::new(),
            legacy_provider_profile_id: Some(bound.clone()),
            agent_id: agent.clone(),
            runtime_profile_id: AgentRuntimeProfileId::new(),
            model_provider_profile_id: Some(ModelProviderProfileId::new()),
            deleted_at_ms: None,
            ..AgentModelProviderBinding::default()
        };
        let deleted = AgentModelProviderBinding {
            legacy_provider_profile_id: Some(unbound.clone()),
            deleted_at_ms: Some(1),
            ..binding.clone()
        };
        // A binding for another Agent must not leak into this one's list.
        let other_agent = AgentModelProviderBinding {
            agent_id: AgentId::parse("codex").unwrap(),
            legacy_provider_profile_id: Some(unbound.clone()),
            ..binding.clone()
        };

        let ids = agent_bound_profile_ids(&agent, &[binding, deleted, other_agent]);
        assert_eq!(ids.len(), 1);
        assert!(ids.contains(bound.as_str()));
        assert!(!ids.contains(unbound.as_str()));
    }

    /// A Provider made by the current flow is recognised as in use.
    ///
    /// Such a record has only the shared id: the legacy per-Agent profile is
    /// minted later or never. Asking the binding for that legacy id alone said
    /// "not in use", so the chooser offered the same Provider again.
    #[test]
    fn a_record_with_only_its_shared_id_still_reads_as_in_use() {
        use vibex_core::{
            AgentId, AgentModelProviderBinding, AgentModelProviderBindingId, AgentRuntimeProfileId,
            ModelProviderProfileId,
        };

        let agent = AgentId::parse("claude").unwrap();
        let shared = ModelProviderProfileId::new();
        let profile = vibex_core::ModelProviderProfile {
            id: shared.clone(),
            display_name: "anyrouter".to_string(),
            ..Default::default()
        };
        let binding = AgentModelProviderBinding {
            id: AgentModelProviderBindingId::new(),
            legacy_provider_profile_id: None,
            model_provider_profile_id: Some(shared.clone()),
            agent_id: agent.clone(),
            runtime_profile_id: AgentRuntimeProfileId::new(),
            deleted_at_ms: None,
            ..AgentModelProviderBinding::default()
        };

        assert!(agent_uses_shared_provider(
            &agent,
            &profile,
            std::slice::from_ref(&binding)
        ));

        // A removed binding is history, not use.
        let removed = AgentModelProviderBinding {
            deleted_at_ms: Some(1),
            ..binding.clone()
        };
        assert!(!agent_uses_shared_provider(&agent, &profile, &[removed]));

        // Another Agent's binding says nothing about this one.
        let other_agent = AgentModelProviderBinding {
            agent_id: AgentId::parse("codex").unwrap(),
            ..binding
        };
        assert!(!agent_uses_shared_provider(
            &agent,
            &profile,
            &[other_agent]
        ));

        // A different Provider is not this one.
        let unrelated = vibex_core::ModelProviderProfile {
            id: ModelProviderProfileId::new(),
            ..profile.clone()
        };
        assert!(!agent_uses_shared_provider(
            &agent,
            &unrelated,
            &[AgentModelProviderBinding {
                agent_id: agent.clone(),
                model_provider_profile_id: Some(ModelProviderProfileId::new()),
                ..AgentModelProviderBinding::default()
            }]
        ));
    }

    /// A preset writes the catalogue id it answers for.
    ///
    /// The capability lookup is keyed by that slug, not by the display name:
    /// without it the lookup fell back to slugging "Anthropic" into
    /// `anthropic` (which happens to work) or "Qwen (DashScope)" into
    /// `qwen--dashscope-` (which does not), so most presets produced no
    /// suggestion at all.
    #[test]
    fn a_preset_records_the_catalogue_id_its_capabilities_come_from() {
        for (preset_id, catalog_id) in [
            (vibex_core::PROVIDER_PRESET_ANTHROPIC, "anthropic"),
            (vibex_core::PROVIDER_PRESET_DEEPSEEK, "deepseek"),
            (vibex_core::PROVIDER_PRESET_MOONSHOT_KIMI, "moonshotai"),
            (vibex_core::PROVIDER_PRESET_ZHIPU_GLM, "zhipuai"),
            (vibex_core::PROVIDER_PRESET_ANTHROPIC, "anthropic"),
        ] {
            let preset = vibex_core::provider_preset(preset_id).expect("the preset ships");
            assert_eq!(
                preset.catalog_id.as_deref(),
                Some(catalog_id),
                "{preset_id} must name the catalogue entry its models come from"
            );
        }
        // The NSH create paths persist `catalog_id` onto the shared profile metadata.
        let agent_ctrl = include_str!("management/controller_agents.rs");
        assert!(agent_ctrl.contains("profile.metadata.catalog_id = Some(catalog_id)"));
    }

    /// Every preset lands in exactly one kind, and every kind says in words
    /// what its rows have in common.
    ///
    /// The chooser reads as blocks, so a preset that matched the search but
    /// belonged to no block would silently disappear from the library.
    #[test]
    fn the_preset_picker_files_every_preset_under_one_kind() {
        let presets = vibex_core::provider_presets();
        let mut counts = std::collections::BTreeMap::new();
        for preset in &presets {
            *counts
                .entry(provider_preset_category(preset))
                .or_insert(0usize) += 1;
        }
        assert_eq!(
            counts.values().sum::<usize>(),
            presets.len(),
            "every preset must belong to exactly one kind"
        );
        assert!(counts.len() >= 3, "all three shipped kinds carry presets");

        let mut icons = BTreeSet::new();
        for category in ProviderPresetCategory::ALL {
            assert!(!category.label().trim().is_empty());
            assert!(icons.insert(category.icon()), "each kind has its own mark");
            if category == ProviderPresetCategory::UserDefined {
                assert!(
                    !counts.contains_key(&category),
                    "a shipped preset is never filed under the user-defined kind"
                );
                continue;
            }
            assert!(
                counts.contains_key(&category),
                "{} ships no preset",
                category.label()
            );
        }

        let modal_ui =
            include_str!("../../../crates/vibex-management-ui/src/agents/provider_modal.rs");
        assert!(modal_ui.contains("two_column_rows("));
        assert!(modal_ui.contains("preset_matches_search("));
    }

    /// A saved Provider is offered as a user-defined template: it sits under
    /// its own heading, it carries the record's models, and it never carries a
    /// credential.
    #[gpui::test]
    fn saved_providers_become_user_defined_presets(cx: &mut gpui::TestAppContext) {
        cx.update(gpui_component::init);
        // Dismissing a template announces it, and the announcement is a hint on
        // the layer the window's Base Root owns.
        cx.update(hint_layer::init);
        let mut built = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let center = cx.new(|cx| ManagementCenter::new(window, cx));
            let root = gpui_base::Root::new(center.clone(), window, cx);
            built = Some(center);
            root
        });
        let center = built.expect("the management window builds its center");
        let profile = vibex_core::ModelProviderProfile {
            display_name: "House relay".to_string(),
            endpoints: vec![vibex_core::ModelProviderEndpoint {
                id: "api".to_string(),
                kind: vibex_core::ModelProviderEndpointKind::Api,
                url: "https://relay.example.com/v1".to_string(),
                wire_protocol_id: Some(
                    vibex_core::WIRE_PROTOCOL_OPENAI_CHAT_COMPLETIONS.to_string(),
                ),
            }],
            configured_models: vec![vibex_core::ModelProviderCatalogEntry {
                id: "gpt-5".to_string(),
                display_name: None,
                enabled: true,
                metadata: Vec::new(),
                capabilities: Default::default(),
            }],
            metadata: vibex_core::ModelProviderMetadata {
                category: Some("relay".to_string()),
                ..Default::default()
            },
            ..Default::default()
        };
        let provider_id = profile.id.as_str().to_string();
        cx.update(|_, cx| {
            center.update(cx, |center, _| center.providers = vec![profile.clone()]);
        });

        let library = center.read_with(cx, |center, _| center.provider_library_presets());
        let template = library
            .iter()
            .find(|preset| preset.is_user_defined())
            .expect("the saved Provider produces a template");
        assert_eq!(template.display_name, "House relay");
        assert_eq!(template.models, vec!["gpt-5".to_string()]);
        assert_eq!(
            provider_preset_category(template),
            ProviderPresetCategory::UserDefined
        );
        // The heading is the library's, while the form's Kind field keeps the
        // record's own kind.
        assert_eq!(
            center.read_with(cx, |center, _| center.provider_preset_record_kind(template)),
            "relay"
        );
        assert_eq!(
            template.id,
            vibex_core::user_provider_preset_id(&provider_id)
        );

        // Removing the template takes the row out of the library and leaves
        // the saved Provider in place, which is the whole promise of the
        // dialog.
        cx.update(|_, cx| {
            center.update(cx, |center, cx| center.dismiss_user_preset(template, cx));
        });
        let library = center.read_with(cx, |center, _| center.provider_library_presets());
        assert!(
            !library.iter().any(|preset| preset.is_user_defined()),
            "a dismissed template leaves the library"
        );
        assert_eq!(
            center.read_with(cx, |center, _| center.providers.len()),
            1,
            "the saved Provider survives its template"
        );

        // The removal is reversible from the library that drew it.
        cx.update(|_, cx| {
            center.update(cx, |center, cx| center.restore_dismissed_user_presets(cx));
        });
        let library = center.read_with(cx, |center, _| center.provider_library_presets());
        assert!(
            library.iter().any(|preset| preset.is_user_defined()),
            "restoring brings back every removed template"
        );
    }

    /// Escape takes the same step back as the Back button, and only closes when
    /// there is no step behind the surface.
    #[test]
    fn escape_steps_back_before_it_closes_the_overlay() {
        let modal =
            include_str!("../../../crates/vibex-management-ui/src/agents/provider_modal.rs");
        assert!(modal.contains("self.from_picker.set(true);"));
        assert!(modal.contains("self.step.set(AgentModalStep::ProviderForm);"));

        let shell = modal
            .split_once("modal_dialog_custom_with_escape(")
            .and_then(|(_, tail)| tail.split_once("\n// ── Step A: Picker"))
            .map(|(body, _)| body)
            .expect("the NSH Provider modal Escape handler should remain inspectable");
        assert!(shell.contains("if saving {"));
        assert!(shell.contains("local.from_picker.get_untracked()"));
        assert!(shell.contains("local.from_picker.set(false);"));
        assert!(shell.contains("local.step.set(AgentModalStep::Picker);"));

        let footer = modal
            .split_once("fn render_form_footer(")
            .and_then(|(_, tail)| tail.split_once("\n    let b_test = bridge.clone();"))
            .map(|(body, _)| body)
            .expect("the NSH Provider modal footer should remain inspectable");
        assert!(footer.contains("if local.from_picker.get() && !updating"));
        assert!(footer.contains("local.from_picker.set(false);"));
        assert!(footer.contains("local.step.set(AgentModalStep::Picker);"));
        assert!(modal.contains("ManagementCommand::CloseAgentProviderModal"));
    }

    #[test]
    fn a_short_suggestions_drawer_is_treated_as_closed() {
        assert!(management_route_group_suggestions_should_close(
            MANAGEMENT_ROUTE_GROUP_SUGGESTIONS_CLOSE_THRESHOLD
        ));
        assert!(!management_route_group_suggestions_should_close(
            MANAGEMENT_ROUTE_GROUP_SUGGESTIONS_CLOSE_THRESHOLD + 1.0
        ));
    }

    /// A route-group row is a Provider row with different contents.
    ///
    /// The two lists sit under one heading and answer one question, so a
    /// difference in frame between them read as a difference in kind. This
    /// pins the shared frame: the same height, radius, fill, selection wash,
    /// hover reveal, and the same icon-rail action frame. The glyph differs by
    /// design — a group composes Providers instead of speaking to a vendor —
    /// but it sits in the same 42px tile, behind the same 36px gutter.
    #[test]
    fn route_group_rows_share_the_provider_row_frame() {
        let sources_ui = include_str!("../../../crates/vibex-management-ui/src/agents/sources.rs");
        let nsh_bridge = include_str!("management/nsh_bridge.rs");
        let controller = include_str!("management/controller_agents.rs");

        assert!(sources_ui.contains("fn render_route_group_row("));
        assert!(sources_ui.contains("fn render_provider_profile_row("));
        assert!(sources_ui.contains("ManagementCommand::SelectAgentRouteGroup"));
        assert!(sources_ui.contains("ManagementCommand::SetAgentDefaultRouteGroup"));
        assert!(sources_ui.contains("ManagementCommand::ReorderAgentRouteGroups"));
        assert!(sources_ui.contains("route_groups_tab: true"));
        assert!(controller.contains("select_agent_route_group("));
        assert!(controller.contains("set_default_agent_route_group("));
        assert!(nsh_bridge.contains("ordered_agent_route_groups(agent_id)"));
        assert!(!sources_ui.contains(".border"));
    }

    /// The Provider card owns route groups, and the routing section is gone.
    #[test]
    fn the_provider_card_owns_route_groups() {
        let sources_ui = include_str!("../../../crates/vibex-management-ui/src/agents/sources.rs");
        let agents_ui = include_str!("../../../crates/vibex-management-ui/src/agents/mod.rs");

        assert!(sources_ui.contains("render_route_groups_section("));
        assert!(sources_ui.contains("render_providers_section("));
        assert!(
            !agents_ui.contains("render_agent_gateway_summary"),
            "the gateway banner is gone: the card lists model sources, it does not announce the service"
        );
        assert!(
            !agents_ui.contains("render_agent_route_graph"),
            "the routing section is gone, not merely reordered"
        );
    }

    /// There is no per-Agent gateway row at all.
    ///
    /// An Agent reaches the gateway by binding a route group, so a card that
    /// listed Agents here would be a second, competing switch. The absence is
    /// what this test asserts, because a leftover helper is how such a control
    /// quietly comes back.
    #[test]
    fn the_gateway_has_no_agent_switch_or_agent_card() {
        let source = include_str!("management.rs");
        let gateway_ui =
            include_str!("../../../crates/vibex-management-ui/src/providers/gateway.rs");
        let overlays = include_str!("../../../crates/vibex-management-ui/src/overlays.rs");
        for removed in [
            concat!("Gateway", "AgentBinding"),
            concat!("set_gateway_", "agent"),
            concat!("fn confirm_gateway_", "agent_switch("),
            concat!("gateway_", "agent_pending"),
            concat!("management-gateway-", "agent-"),
        ] {
            assert!(
                !source.contains(removed) && !gateway_ui.contains(removed),
                "{removed} should no longer exist"
            );
        }

        // The single global switch lives on the NSH Gateway workbench with a
        // confirmation modal before turning the Gateway off.
        assert!(gateway_ui.contains("ManagementCommand::SetGatewayEnabled { enabled: true }"));
        assert!(gateway_ui.contains("ConfirmModalState::DisableGateway"));
        assert!(overlays.contains("ManagementCommand::SetGatewayEnabled { enabled: false }"));
    }

    /// One ledger row, built the way the authority reports it.
    fn ledger_request(
        credential_name: Option<&str>,
        route: Option<vibex_core::GatewayRouteSummary>,
    ) -> vibex_core::GatewayRequestSummary {
        vibex_core::GatewayRequestSummary {
            request_id: vibex_core::RequestId::new(),
            agent_id: Some("codex".to_string()),
            model_provider_profile_id: vibex_core::ModelProviderProfileId::new(),
            provider_name: "DeepSeek".to_string(),
            model_requested: "deepseek/deepseek-chat".to_string(),
            model_served: Some("deepseek-chat".to_string()),
            wire_in: vibex_core::WIRE_PROTOCOL_OPENAI_CHAT_COMPLETIONS.to_string(),
            wire_out: vibex_core::WIRE_PROTOCOL_OPENAI_CHAT_COMPLETIONS.to_string(),
            status: Some(200),
            total_tokens: 1_204,
            input_tokens: 1_024,
            output_tokens: 180,
            cached_read_tokens: 800,
            latency_ms: Some(42),
            outcome: vibex_core::GatewayRequestOutcome::Ok,
            credential_name: credential_name.map(str::to_string),
            route,
            created_at_ms: 0,
        }
    }

    /// Every failure kind is said in words, in every locale, and never as the
    /// stored enum id.
    #[test]
    fn every_failure_kind_has_human_copy() {
        for kind in [
            vibex_core::GatewayFailureKind::Credit,
            vibex_core::GatewayFailureKind::Quota,
            vibex_core::GatewayFailureKind::Rate,
            vibex_core::GatewayFailureKind::Auth,
            vibex_core::GatewayFailureKind::Proxy,
            vibex_core::GatewayFailureKind::Upstream,
            vibex_core::GatewayFailureKind::Other,
        ] {
            for locale in [
                ResolvedLocale::En,
                ResolvedLocale::ZhCn,
                ResolvedLocale::ZhTw,
            ] {
                let text = gateway_failure_text(kind, locale);
                assert!(!text.trim().is_empty(), "{kind:?} has no copy");
                assert_ne!(
                    text,
                    kind.id(),
                    "{kind:?} must not be shown as its stored id"
                );
            }
        }
    }

    /// A request record pins the route map to that request, by pointer and by
    /// keyboard, and shows that it is the one pinned. The record is the way
    /// into a request's route, so the wiring is the feature.
    #[test]
    fn a_request_record_pins_the_route_map() {
        let table =
            include_str!("../../../crates/vibex-management-ui/src/providers/routes_table.rs");
        let stage =
            include_str!("../../../crates/vibex-management-ui/src/providers/route_stage_canvas.rs");
        let bridge = include_str!("management/nsh_bridge_providers.rs");
        let controller = include_str!("management/controller_providers.rs");

        for marker in [
            "ManagementCommand::PinGatewayRequest",
            "ManagementCommand::ReplayGatewayRequest",
            ".on_press(",
        ] {
            assert!(
                table.contains(marker),
                "the NSH request record table must keep {marker}"
            );
        }
        assert!(
            controller.contains("ManagementCommand::PinGatewayRequest")
                && controller.contains("ManagementCommand::ReplayGatewayRequest"),
            "the desktop controller must wire pin and replay commands"
        );
        // Deterministic replay pacing and canvas rendering live in route_stage_canvas.rs.
        assert!(
            stage.contains("pub fn build_replay_schedule(")
                && stage.contains("pub fn eval_replay_dot(")
                && stage.contains("canvas(move || {"),
            "replay must be deterministically scheduled on the single GPU canvas"
        );
        // A failed request names why in the record, using localized copy and the lookup error code.
        assert!(bridge.contains("super::gateway_request_error_code(req)"));
        assert!(bridge.contains("super::gateway_failure_text("));
    }

    /// A failed row names its code; a successful one has none to name.
    #[test]
    fn a_failed_ledger_row_names_the_gateways_error_code() {
        let mut failed = ledger_request(
            Some("Primary"),
            Some(vibex_core::GatewayRouteSummary {
                skipped_cooling: 0,
                skipped_over_limit: 0,
                failed_attempts: Vec::new(),
                skipped_members: Vec::new(),
                error_code: Some("model_gateway_translation_failed".to_string()),
                error_message: None,
                decision: None,
            }),
        );
        failed.outcome = vibex_core::GatewayRequestOutcome::Failed;
        assert_eq!(
            gateway_request_error_code(&failed).as_deref(),
            Some("model_gateway_translation_failed")
        );

        // A success never prints a failure line, even if a trace carries a code
        // from an earlier attempt.
        let mut succeeded = failed.clone();
        succeeded.outcome = vibex_core::GatewayRequestOutcome::Ok;
        assert_eq!(gateway_request_error_code(&succeeded), None);

        // A failure row written before the code existed stays readable.
        let mut legacy = failed;
        legacy.route = None;
        assert_eq!(gateway_request_error_code(&legacy), None);
    }

    /// The list holds every gateway group, and a group's users are counted
    /// from live bindings only.
    #[test]
    fn shared_route_group_rows_count_live_bindings_only() {
        let provider = vibex_core::ModelProviderProfileId::new();
        let model_group = |name: &str, model: &str| vibex_core::ModelRoute {
            display_name: name.to_string(),
            kind: vibex_core::RouteKind::ModelGroup,
            agent_model_id: Some(name.to_string()),
            status: vibex_core::RouteStatus::Enabled,
            members: vec![vibex_core::ModelRouteMember::new(
                provider.clone(),
                model,
                0,
            )],
            ..Default::default()
        };
        let first = model_group("First", "a");
        let second = model_group("Second", "b");
        let live = vibex_core::AgentModelRouteBinding::new(
            AgentId::parse("codex").unwrap(),
            first.id.clone(),
        );
        let mut dropped = vibex_core::AgentModelRouteBinding::new(
            AgentId::parse("claude").unwrap(),
            first.id.clone(),
        );
        dropped.deleted_at_ms = Some(1);
        let second_live = vibex_core::AgentModelRouteBinding::new(
            AgentId::parse("claude").unwrap(),
            second.id.clone(),
        );
        // A direct route is not a group and must not appear in the group tab.
        let mut direct = first.clone();
        direct.id = vibex_core::ModelRouteId::new();
        direct.kind = vibex_core::RouteKind::Direct;

        let rows = shared_route_group_rows(&[first, second, direct], &[live, dropped, second_live]);
        assert_eq!(rows.len(), 2, "only gateway groups are listed");
        assert!(
            rows.iter()
                .all(|row| row.route.kind == vibex_core::RouteKind::ModelGroup),
            "a direct route is not a group"
        );
        let first_row = rows
            .iter()
            .find(|row| row.route.display_name == "First")
            .expect("the first group row");
        assert_eq!(
            first_row.agents.iter().cloned().collect::<Vec<_>>(),
            vec!["codex".to_string()],
            "a released binding is not a user"
        );
        let second_row = rows
            .iter()
            .find(|row| row.route.display_name == "Second")
            .expect("the second group row");
        assert_eq!(
            second_row.agents.iter().cloned().collect::<Vec<_>>(),
            vec!["claude".to_string()],
            "the second group keeps its own live bindings"
        );
    }

    /// A group exposes only the one model Agents ask it for.
    #[test]
    fn a_route_group_lists_the_model_it_actually_exposes() {
        let model = |id: &str| vibex_core::ModelProviderCatalogEntry {
            id: id.to_string(),
            display_name: None,
            enabled: true,
            metadata: Vec::new(),
            capabilities: Default::default(),
        };
        let first = vibex_core::ModelProviderProfile {
            display_name: "First".to_string(),
            configured_models: vec![model("shared"), model("first-only")],
            ..Default::default()
        };
        let second = vibex_core::ModelProviderProfile {
            display_name: "Second".to_string(),
            configured_models: vec![model("shared"), model("second-only")],
            ..Default::default()
        };
        let providers = vec![first.clone(), second.clone()];
        let model_group = vibex_core::ModelRoute {
            kind: vibex_core::RouteKind::ModelGroup,
            agent_model_id: Some("agent-facing".to_string()),
            members: vec![
                vibex_core::ModelRouteMember::new(first.id.clone(), "first-only", 0),
                // The same Provider serving a second upstream model must not
                // add a second source line to the row.
                vibex_core::ModelRouteMember::new(first.id.clone(), "shared", 1),
                vibex_core::ModelRouteMember::new(second.id.clone(), "shared", 2),
            ],
            ..Default::default()
        };
        assert_eq!(
            management_route_group_models(&model_group, &providers),
            vec!["agent-facing".to_string()],
            "a group exposes its virtual id, never its upstream ids"
        );
        assert_eq!(
            management_route_group_provider_names(&model_group, &providers),
            vec!["First".to_string(), "Second".to_string()],
            "a Provider named twice is listed once"
        );
    }

    #[test]
    fn the_route_group_editor_writes_the_gateway_defaults_it_shows() {
        let controller = include_str!("management/controller_providers.rs");
        let route_group_ui =
            include_str!("../../../crates/vibex-management-ui/src/providers/route_group.rs");
        let save = controller
            .split_once("    fn nsh_save_route_group_form(")
            .and_then(|(_, tail)| tail.split_once("    fn nsh_toggle_route_group_enabled("))
            .map(|(body, _)| body)
            .unwrap_or(controller);
        for field in [
            "first_token_timeout_ms",
            "context_tokens",
            "token_limit",
            "reasoning_effort",
            "RouteKind::ModelGroup",
        ] {
            assert!(
                save.contains(field),
                "the NSH route-group save must persist {field}"
            );
        }
        assert!(route_group_ui.contains("ManagementCommand::SaveRouteGroupForm"));
        assert!(route_group_ui.contains("reasoning_effort"));
    }

    /// A catalogue answer stops being a suggestion once the form holds it.
    ///
    /// This is what keeps the editor from listing the values the automatic
    /// fill has just written under an "Apply" button that writes them again.
    #[test]
    fn a_catalogue_value_is_not_suggested_once_the_model_has_it() {
        let mut capabilities = vibex_core::ProviderModelCapabilities::default();
        assert!(!provider_workspace::capability_matches_suggestion(
            &capabilities,
            "contextTokens",
            "1000000"
        ));
        capabilities.context_tokens = Some(1_000_000);
        capabilities.image_input = Some(true);
        assert!(provider_workspace::capability_matches_suggestion(
            &capabilities,
            "contextTokens",
            "1000000"
        ));
        assert!(provider_workspace::capability_matches_suggestion(
            &capabilities,
            "imageInput",
            "true"
        ));
        assert!(!provider_workspace::capability_matches_suggestion(
            &capabilities,
            "imageInput",
            "false"
        ));
    }

    /// The NSH Members tab draws the Provider-grouped model palette with search
    /// and expandable Provider groups.
    #[test]
    fn the_route_group_members_tab_draws_the_grouped_palette() {
        let route_group_ui =
            include_str!("../../../crates/vibex-management-ui/src/providers/route_group.rs");
        for marker in [
            "fn render_route_group_members_tab(",
            "render_members_editor(",
            "render_add_models_palette(",
            "palette_providers",
        ] {
            assert!(
                route_group_ui.contains(marker),
                "the NSH Members tab must keep {marker}"
            );
        }
    }

    /// The NSH Members page fills its flex pane, scrolls its body inside the
    /// detail viewport, and renders the save footer below the editor.
    #[test]
    fn the_route_group_members_page_fills_the_pane_and_scrolls_inside_its_card() {
        let route_group_ui =
            include_str!("../../../crates/vibex-management-ui/src/providers/route_group.rs");
        let detail = route_group_ui
            .split_once("pub fn render_route_group_detail(")
            .and_then(|(_, tail)| tail.split_once("pub fn render_create_route_group("))
            .map(|(body, _)| body)
            .expect("route_group detail renderer should remain inspectable");
        assert!(detail.contains("scroll()"));
        assert!(detail.contains(".flex_1()"));
        assert!(detail.contains(".min_h(px(0.0))"));
        assert!(route_group_ui.contains("render_edit_form_footer("));
    }

    /// A short window must not starve the NSH Members page of scrollable height:
    /// both the detail shell and its scroll container clamp `min_h(px(0.0))` so
    /// flex shrinkage keeps the scroll viewport bounded and reachable.
    #[test]
    fn the_route_group_members_page_still_scrolls_in_a_short_window() {
        let route_group_ui =
            include_str!("../../../crates/vibex-management-ui/src/providers/route_group.rs");
        let detail = route_group_ui
            .split_once("pub fn render_route_group_detail(")
            .and_then(|(_, tail)| tail.split_once("pub fn render_create_route_group("))
            .map(|(body, _)| body)
            .expect("route_group detail renderer should remain inspectable");
        assert!(
            detail.matches(".min_h(px(0.0))").count() >= 2,
            "both the detail column and scroll container must clamp min_h(0) for short windows"
        );
        assert!(detail.contains(".h_full()"));
        assert!(detail.contains("scroll()"));
    }

    /// The NSH Route Group Overview tab scrolls its body under the pinned header.
    #[test]
    fn the_route_group_overview_scrolls_its_body() {
        let route_group_ui =
            include_str!("../../../crates/vibex-management-ui/src/providers/route_group.rs");
        assert!(
            route_group_ui.contains("RouteGroupDetailTab::Overview"),
            "Route Group detail must render its Overview tab"
        );
        assert!(
            route_group_ui.contains("scroll()"),
            "Route Group Overview must scroll its body under the pinned header"
        );
        assert!(
            route_group_ui.contains("PROVIDERS_STAGE_MAX_WIDTH")
                && route_group_ui.contains("centered_stage("),
            "Route Group detail must constrain and center its stage within 1160px"
        );
    }

    /// The NSH Gateway Routing tab renders a single GPU canvas above a full-row
    /// clickable request table with replay controls and no GPUI DataTable gutter.
    #[test]
    fn the_gateway_routing_surface_uses_gpu_canvas_and_clickable_rows() {
        let gateway_ui =
            include_str!("../../../crates/vibex-management-ui/src/providers/gateway.rs");
        let routes_ui =
            include_str!("../../../crates/vibex-management-ui/src/providers/routes_table.rs");
        let canvas_ui =
            include_str!("../../../crates/vibex-management-ui/src/providers/route_stage_canvas.rs");
        for marker in [
            "render_route_stage_canvas(",
            "ManagementCommand::PinGatewayRequest",
            "ManagementCommand::ReplayGatewayRequest",
        ] {
            assert!(
                routes_ui.contains(marker),
                "NSH gateway routing table must keep {marker}"
            );
        }
        assert!(
            gateway_ui.contains("scroll()"),
            "NSH gateway detail must scroll its tab body including the Routing surface"
        );
        assert!(
            gateway_ui.contains("PROVIDERS_STAGE_MAX_WIDTH"),
            "NSH gateway detail must constrain its content stage within 1160px"
        );
        assert!(
            canvas_ui.contains("canvas(move || {"),
            "NSH route stage must render through a single GPU canvas"
        );
        assert!(
            canvas_ui.contains("compute_route_stage_geometry(")
                && canvas_ui.contains("ROUTE_STAGE_MAX_WIDTH")
                && canvas_ui.contains("tile_border"),
            "NSH route stage must protect aspect ratio and frame nodes with 1px hairlines"
        );
    }

    /// The NSH Models tab renders the inline model editor directly in natural
    /// vertical flow inside its scrollable container instead of fixed-height prediction.
    #[test]
    fn the_models_tab_renders_inline_editor_in_natural_flow_scroll() {
        let detail_ui =
            include_str!("../../../crates/vibex-management-ui/src/providers/provider_detail.rs");
        assert!(
            detail_ui.contains("render_inline_model_editor("),
            "NSH Models tab must render the shared inline model editor"
        );
        assert!(
            detail_ui.contains("scroll().flex_1().min_h(px(0.0)).w_full()"),
            "NSH Models tab must scroll inside its flex viewport"
        );
        assert!(
            !detail_ui.contains("MODEL_EDITOR_HEIGHT") && !detail_ui.contains("MODEL_ROW_HEIGHT"),
            "NSH Models tab must never predict fixed row or editor heights"
        );
    }

    #[gpui::test]
    fn route_group_recommendations_dismissal_persists_and_stays_collapsed_on_revisit(
        app_cx: &mut gpui::TestAppContext,
    ) {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        app_cx.update(gpui_component::init);
        let (center, cx) = app_cx.add_window_view(ManagementCenter::new);
        let dismissed_events = Arc::new(AtomicUsize::new(0));
        let dismissed_events_sub = Arc::clone(&dismissed_events);
        let _subscription = cx.update(|_, cx| {
            cx.subscribe(&center, move |_, event: &ManagementEvent, _| {
                if matches!(event, ManagementEvent::RouteGroupRecommendationsDismissed) {
                    dismissed_events_sub.fetch_add(1, Ordering::SeqCst);
                }
            })
        });

        // Fresh state shows the recommendations drawer until dismissed, even
        // across section switches.
        center.read_with(cx, |center, _| {
            assert!(center.route_group_recommendations_open);
            assert!(!center.route_group_recommendations_dismissed);
        });
        cx.update(|_, cx| {
            center.update(cx, |center, cx| {
                center.select_section(ManagementSection::Agents, false, cx);
                center.select_section(ManagementSection::Providers, false, cx);
            });
        });
        center.read_with(cx, |center, _| {
            assert!(
                center.route_group_recommendations_open,
                "switching sections before dismissal keeps recommendations open"
            );
            assert!(!center.route_group_recommendations_dismissed);
        });

        // Closing records dismissal once and emits the persistence event.
        cx.update(|_, cx| {
            center.update(cx, |center, cx| {
                center.close_route_group_recommendations(cx);
            });
        });
        assert_eq!(dismissed_events.load(Ordering::SeqCst), 1);
        center.read_with(cx, |center, _| {
            assert!(!center.route_group_recommendations_open);
            assert!(center.route_group_recommendations_dismissed);
        });

        // Manual reopen still works, keeps dismissal sticky, and does not
        // double-emit when toggled closed again.
        cx.update(|_, cx| {
            center.update(cx, |center, cx| {
                center.toggle_route_group_recommendations(cx);
            });
        });
        center.read_with(cx, |center, _| {
            assert!(center.route_group_recommendations_open);
            assert!(center.route_group_recommendations_dismissed);
        });

        // Switching away and back to Providers collapses a manually reopened
        // drawer once dismissed.
        cx.update(|_, cx| {
            center.update(cx, |center, cx| {
                center.select_section(ManagementSection::Agents, false, cx);
                center.select_section(ManagementSection::Providers, false, cx);
            });
        });
        center.read_with(cx, |center, _| {
            assert!(
                !center.route_group_recommendations_open,
                "returning to Providers must not proactively reopen dismissed suggestions"
            );
            assert!(center.route_group_recommendations_dismissed);
        });

        // Re-entering management also collapses a manually reopened drawer.
        cx.update(|_, cx| {
            center.update(cx, |center, cx| {
                center.toggle_route_group_recommendations(cx);
                assert!(center.route_group_recommendations_open);
                center.collapse_dismissed_route_group_recommendations(cx);
            });
        });
        center.read_with(cx, |center, _| {
            assert!(!center.route_group_recommendations_open);
            assert!(center.route_group_recommendations_dismissed);
        });
        assert_eq!(dismissed_events.load(Ordering::SeqCst), 1);

        // Restoring persisted dismissal starts the drawer closed.
        let (restored, cx_restored) = app_cx.add_window_view(ManagementCenter::new);
        cx_restored.update(|_, cx| {
            restored.update(cx, |center, cx| {
                center.set_route_group_recommendations_dismissed(true, cx);
            });
        });
        restored.read_with(cx_restored, |center, _| {
            assert!(!center.route_group_recommendations_open);
            assert!(center.route_group_recommendations_dismissed);
        });

        // Dragging the drawer below the close threshold also counts as dismissal.
        let (dragged, cx_dragged) = app_cx.add_window_view(ManagementCenter::new);
        let drag_dismissed = Arc::new(AtomicUsize::new(0));
        let drag_dismissed_sub = Arc::clone(&drag_dismissed);
        let _drag_sub = cx_dragged.update(|_, cx| {
            cx.subscribe(&dragged, move |_, event: &ManagementEvent, _| {
                if matches!(event, ManagementEvent::RouteGroupRecommendationsDismissed) {
                    drag_dismissed_sub.fetch_add(1, Ordering::SeqCst);
                }
            })
        });
        cx_dragged.update(|_, cx| {
            dragged.update(cx, |center, cx| {
                center.route_group_recommendations_resize =
                    Some(ManagementRouteGroupSuggestionsResizeState {
                        start_window_y: 0.0,
                        start_height: MANAGEMENT_ROUTE_GROUP_SUGGESTIONS_DEFAULT_HEIGHT,
                    });
                center.route_group_recommendations_height =
                    MANAGEMENT_ROUTE_GROUP_SUGGESTIONS_CLOSE_THRESHOLD;
                center.finish_route_group_recommendations_resize(cx);
            });
        });
        assert_eq!(drag_dismissed.load(Ordering::SeqCst), 1);
        dragged.read_with(cx_dragged, |center, _| {
            assert!(!center.route_group_recommendations_open);
            assert!(center.route_group_recommendations_dismissed);
        });
    }
}

#[cfg(test)]
mod auto_include_tests {
    use super::*;

    fn entry(id: &str) -> vibex_core::ModelProviderCatalogEntry {
        vibex_core::ModelProviderCatalogEntry {
            id: id.to_string(),
            display_name: None,
            enabled: true,
            metadata: Vec::new(),
            capabilities: Default::default(),
        }
    }

    /// AutoInclude adds a discovered model and never rewrites an authored row.
    #[test]
    fn auto_include_adds_only_and_keeps_user_rows() {
        let mut existing = entry("known");
        existing.enabled = false;
        existing.capabilities.context_tokens = Some(123_000);
        let mut rediscovered = entry("known");
        rediscovered.capabilities.context_tokens = Some(999_000);
        let merged =
            merge_discovered_provider_models(&[existing.clone()], vec![rediscovered, entry("new")]);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0], existing, "an authored row must not change");
        assert_eq!(merged[1].id, "new");
    }

    /// The cooldown override editor is wired to the gateway settings write.
    #[test]
    fn cooldown_overrides_are_editable_and_written() {
        let controller = include_str!("management/controller_providers.rs");
        for marker in [
            "cooldown_overrides_ms",
            "cooldowns.insert(kind.to_string(), value)",
        ] {
            assert!(
                controller.contains(marker),
                "the gateway settings controller must keep {marker}"
            );
        }
        let gateway_ui =
            include_str!("../../../crates/vibex-management-ui/src/providers/gateway.rs");
        for marker in [
            "Rate-limit cooldown",
            "Upstream-error cooldown",
            "Proxy-error cooldown",
        ] {
            assert!(
                gateway_ui.contains(marker),
                "the NSH gateway settings surface must keep {marker}"
            );
        }
    }

    #[test]
    fn user_cli_upgrade_command_resolves_only_for_user_managed_origins() {
        let mut entry = vibex_core::AgentSnapshotEntry::from_definition(
            &vibex_core::builtin_agent_definitions()
                .into_iter()
                .find(|d| d.id.as_str() == "claude")
                .expect("claude builtin"),
            None,
            None,
        );
        entry.resolved_origin = Some(
            vibex_core::ResolvedAgentProgramOrigin::UserCliWithManagedAdapter {
                cli_path: "/opt/homebrew/bin/claude".to_string(),
                cli_version: Some("2.1.0".to_string()),
                cli_install_method: vibex_core::CliInstallMethod::Homebrew,
                adapter_path: "/vibex/claude-agent-acp".to_string(),
                adapter_version: Some("0.1.0".to_string()),
            },
        );
        assert_eq!(
            management_user_cli_upgrade_command(&entry).as_deref(),
            Some("brew upgrade claude-code")
        );

        entry.resolved_origin = Some(vibex_core::ResolvedAgentProgramOrigin::ManagedCopy {
            binary_path: "/vibex/managed/claude".to_string(),
            version: Some("2.1.0".to_string()),
        });
        assert_eq!(management_user_cli_upgrade_command(&entry), None);
    }

    #[test]
    fn nsh_agent_provider_modal_replaces_legacy_gpui_kit_dialogs() {
        let management_src = include_str!("management.rs");
        let runtime_section = management_src
            .split_once("#[cfg(test)]\nmod tests")
            .map(|(head, _)| head)
            .expect("mod tests delimiter");
        assert!(
            !runtime_section.contains("window.open_dialog("),
            "ManagementCenter must no longer open GPUI Kit profile dialogs"
        );
        assert!(
            !runtime_section.contains("window.open_alert_dialog("),
            "ManagementCenter must no longer open GPUI Kit alert dialogs"
        );
        assert!(
            !runtime_section.contains("struct ManagementProfileDialog"),
            "legacy GPUI Kit ManagementProfileDialog must be removed"
        );

        let modal_ui =
            include_str!("../../../crates/vibex-management-ui/src/agents/provider_modal.rs");
        for marker in [
            "modal_dialog_custom_with_escape(",
            "Add Configuration",
            "Edit Model Provider",
            "Add Model Provider",
            "Configured providers",
            "Custom provider",
            "New route group",
            "Basic info",
            "Connection & credentials",
            "secret_field(",
            "Available models",
            "Model settings",
            "All Provider settings",
            "Test connection",
            "Detect APIs",
            "Save changes",
            "Add and verify",
            "ManagementCommand::BindAgentExistingProvider",
            "ManagementCommand::BindAgentExistingRouteGroup",
            "ManagementCommand::SaveAgentProfileModal",
            "ws_bare_provider_mark",
        ] {
            assert!(
                modal_ui.contains(marker),
                "NSH Agent provider modal must include {marker}"
            );
        }
    }

    #[gpui::test]
    fn nsh_agent_provider_modal_projects_picker_and_editor_snapshots(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(gpui_component::init);
        let (center, cx) = cx.add_window_view(ManagementCenter::new);

        center.update(cx, |center, cx| {
            center.open_nsh_agent_profile_creator("claude".to_string(), false, cx);
            let snap = center.build_management_nsh_snapshot(1, false, cx);
            let modal = snap
                .agent_provider_modal
                .as_ref()
                .expect("picker modal should project into NSH snapshot");
            assert_eq!(modal.agent_id, "claude");
            assert_eq!(
                modal.initial_mode,
                vibex_management_ui::AgentProviderModalMode::Picker
            );
            assert_eq!(
                modal.initial_tab,
                vibex_management_ui::AgentProviderModalTab::Providers
            );
            assert!(!modal.presets.is_empty());

            center.open_nsh_agent_profile_creator("claude".to_string(), true, cx);
            let snap = center.build_management_nsh_snapshot(2, false, cx);
            let modal = snap
                .agent_provider_modal
                .as_ref()
                .expect("route group picker modal should project");
            assert_eq!(
                modal.initial_tab,
                vibex_management_ui::AgentProviderModalTab::RouteGroups
            );

            let profile = vibex_desktop_model::ProviderProfileProjection {
                id: "profile-1".to_string(),
                agent_id: "claude".to_string(),
                kind: ProviderKind::Claude,
                display_name: "Demo Vendor".to_string(),
                account_alias: Some("work".to_string()),
                base_url: Some("https://api.example.com/v1".to_string()),
                default_model: Some("claude-sonnet".to_string()),
                configured_model_count: 1,
                secret_configured: true,
                status: vibex_core::ProviderProfileStatus::Enabled,
                updated_at_ms: 0,
            };
            center.open_nsh_agent_profile_editor(profile, cx);
            let snap = center.build_management_nsh_snapshot(3, false, cx);
            let modal = snap
                .agent_provider_modal
                .as_ref()
                .expect("editor modal should project into NSH snapshot");
            assert_eq!(
                modal.initial_mode,
                vibex_management_ui::AgentProviderModalMode::Form
            );
            assert_eq!(modal.editing_profile_id.as_deref(), Some("profile-1"));
            assert_eq!(modal.display_name, "Demo Vendor");
            assert_eq!(modal.note, "work");
            assert_eq!(modal.base_url, "https://api.example.com/v1");
            assert!(modal.secret_configured);
        });
    }

    #[gpui::test]
    fn reset_for_instance_switch_does_not_deadlock_following_refresh(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(gpui_component::init);
        let (center, cx) = cx.add_window_view(ManagementCenter::new);

        center.update(cx, |center, cx| {
            center.details_ready = true;
            center.reset_for_instance_switch(cx);
            assert!(
                !center.loading,
                "reset_for_instance_switch must leave loading=false so the immediate refresh(cx) call actually starts loading instead of returning early"
            );
            assert!(!center.details_ready);
            assert!(center.refresh_task.is_none());
        });
    }

    #[gpui::test]
    fn reset_for_instance_switch_preserves_diagnostics_bumps_generations_and_clears_section_state(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(gpui_component::init);
        let (center, cx) = cx.add_window_view(ManagementCenter::new);

        center.update(cx, |center, cx| {
            let diagnostics = crate::plugin_host::PluginDiagnosticsRegistry::default();
            center.set_plugin_diagnostics(diagnostics);
            center.plugins.sub_view = vibex_management_ui::PluginsSubView::Installed;
            center.plugins.initialized = true;
            center.plugins.error = Some("old instance error".to_owned());
            center.nsh.market_icon_data_uris.insert(
                "plugin:old".to_owned(),
                "data:image/svg+xml;base64,AA==".to_owned(),
            );
            center.gateway_requests_loading = true;
            center.mcp_market_loading = true;
            center.skill_market_loading = true;
            center.mcp_editor_open = true;
            center.skill_editor_open = true;

            let prev_auth_gen = center.plugins.authority_generation;
            let prev_market_gen = center.plugins.market_generation;
            let prev_mcp_gen = center.mcp_market_generation;
            let prev_skill_gen = center.skill_market_generation;
            let prev_gw_gen = center.gateway_requests_generation;

            center.reset_for_instance_switch(cx);

            assert!(
                center.plugins.diagnostics.is_some(),
                "host diagnostics registry must survive instance switches"
            );
            assert_eq!(
                center.plugins.sub_view,
                vibex_management_ui::PluginsSubView::Installed,
                "active plugins sub-view must stay on the tab the user was inspecting"
            );
            assert!(!center.plugins.initialized);
            assert!(center.plugins.error.is_none());
            assert!(center.nsh.market_icon_data_uris.is_empty());
            assert!(center.plugins.authority_generation > prev_auth_gen);
            assert!(center.plugins.market_generation > prev_market_gen);
            assert!(center.mcp_market_generation > prev_mcp_gen);
            assert!(center.skill_market_generation > prev_skill_gen);
            assert!(center.gateway_requests_generation > prev_gw_gen);
            assert!(!center.gateway_requests_loading);
            assert!(!center.mcp_market_loading);
            assert!(!center.skill_market_loading);
            assert!(!center.mcp_editor_open);
            assert!(!center.skill_editor_open);
        });
    }

    fn management_json_tmp_entries(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .expect("read_dir")
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp."))
            .collect()
    }

    #[test]
    fn write_management_json_atomic_enforces_0600_overwrites_and_cleans_up_on_rename_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir
            .path()
            .join("nested")
            .join("management-provider-favorites.json");

        write_management_json_atomic(&target, br#"["provider-a"]"#).expect("initial write");
        assert_eq!(std::fs::read(&target).unwrap(), br#"["provider-a"]"#);
        assert!(management_json_tmp_entries(target.parent().unwrap()).is_empty());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                std::fs::metadata(&target).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }

        write_management_json_atomic(&target, br#"["provider-a","provider-b"]"#)
            .expect("atomic overwrite");
        assert_eq!(
            std::fs::read(&target).unwrap(),
            br#"["provider-a","provider-b"]"#
        );
        assert!(management_json_tmp_entries(target.parent().unwrap()).is_empty());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                std::fs::metadata(&target).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }

        let blocking_dir = dir.path().join("blocked.json");
        std::fs::create_dir(&blocking_dir).expect("create blocking dir");
        assert!(
            write_management_json_atomic(&blocking_dir, br#"[]"#).is_err(),
            "rename over existing directory must fail"
        );
        assert!(
            management_json_tmp_entries(dir.path()).is_empty(),
            "failed write_management_json_atomic must clean up sibling .tmp. files"
        );

        let err = write_management_json_atomic(Path::new(""), br#"[]"#)
            .expect_err("empty path must fail with InvalidInput");
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
    }

    #[test]
    #[ignore = "invoked as an isolated subprocess by management tests"]
    fn write_management_json_atomic_bare_relative_helper() {
        if std::env::var_os("VIBEX_MANAGEMENT_JSON_BARE_RELATIVE").is_none() {
            return;
        }
        let path = Path::new("management-provider-favorites.json");
        assert_eq!(path.parent(), Some(Path::new("")));
        write_management_json_atomic(path, br#"["fav-1"]"#)
            .expect("bare relative management JSON write must succeed");
    }

    #[test]
    fn write_management_json_atomic_supports_bare_relative_filename() {
        let dir = tempfile::tempdir().expect("tempdir");
        let output = std::process::Command::new(std::env::current_exe().expect("current_exe"))
            .current_dir(dir.path())
            .args([
                "--exact",
                "management::auto_include_tests::write_management_json_atomic_bare_relative_helper",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("VIBEX_MANAGEMENT_JSON_BARE_RELATIVE", "1")
            .output()
            .expect("run management bare relative helper");
        assert!(
            output.status.success(),
            "management bare relative helper failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let written = dir.path().join("management-provider-favorites.json");
        assert_eq!(std::fs::read(&written).unwrap(), br#"["fav-1"]"#);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                std::fs::metadata(&written).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        assert!(management_json_tmp_entries(dir.path()).is_empty());
    }

    #[gpui::test]
    fn save_provider_favorites_and_dismissed_presets_persist_atomically_0600(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(gpui_component::init);
        let (center, cx) = cx.add_window_view(ManagementCenter::new);
        let dir = tempfile::tempdir().expect("tempdir");
        let favorites_path = dir.path().join("management-provider-favorites.json");
        let dismissals_path = dir
            .path()
            .join("management-provider-preset-dismissals.json");

        center.update(cx, |center, _| {
            center.provider_favorites_path = Some(favorites_path.clone());
            center.provider_favorites.insert("provider-1".to_string());
            center.save_provider_favorites();

            center.dismissed_user_presets_path = Some(dismissals_path.clone());
            center
                .dismissed_user_presets
                .insert("preset-src-1".to_string());
            center.save_dismissed_user_presets();
        });

        let favs: Vec<String> =
            serde_json::from_slice(&std::fs::read(&favorites_path).unwrap()).unwrap();
        assert_eq!(favs, vec!["provider-1".to_string()]);
        let dismissed: Vec<String> =
            serde_json::from_slice(&std::fs::read(&dismissals_path).unwrap()).unwrap();
        assert_eq!(dismissed, vec!["preset-src-1".to_string()]);
        assert!(management_json_tmp_entries(dir.path()).is_empty());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                std::fs::metadata(&favorites_path)
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
            assert_eq!(
                std::fs::metadata(&dismissals_path)
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
    }

    #[test]
    fn read_management_json_bounded_validates_files_size_dirs_symlinks_and_fifos() {
        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir.path().join("management-provider-favorites.json");
        let payload = br#"["provider-a","provider-b"]"#;
        write_management_json_atomic(&target, payload).expect("write valid management json");

        let read_back = read_management_json_bounded(&target, MAX_MANAGEMENT_PREFS_JSON_BYTES)
            .expect("valid regular file should be read");
        assert_eq!(read_back, payload);

        // Exact limit succeeds, limit - 1 fails with InvalidData.
        assert_eq!(
            read_management_json_bounded(&target, payload.len()).expect("exact limit succeeds"),
            payload
        );
        let oversized_err = read_management_json_bounded(&target, payload.len() - 1)
            .expect_err("oversized management JSON must be rejected");
        assert_eq!(oversized_err.kind(), std::io::ErrorKind::InvalidData);

        // Directories are rejected.
        let sub_dir = dir.path().join("not-a-file.json");
        std::fs::create_dir(&sub_dir).expect("create directory");
        let dir_err = read_management_json_bounded(&sub_dir, MAX_MANAGEMENT_PREFS_JSON_BYTES)
            .expect_err("directory must be rejected");
        assert_eq!(dir_err.kind(), std::io::ErrorKind::InvalidData);

        // On Linux, symlinks fail via O_NOFOLLOW and FIFOs fail via O_NONBLOCK without hanging.
        #[cfg(target_os = "linux")]
        {
            use std::ffi::CString;
            use std::os::unix::ffi::OsStrExt as _;

            let link_path = dir.path().join("favorites-link.json");
            std::os::unix::fs::symlink(&target, &link_path).expect("create symlink");
            assert!(
                read_management_json_bounded(&link_path, MAX_MANAGEMENT_PREFS_JSON_BYTES).is_err(),
                "symlink must be rejected via O_NOFOLLOW"
            );

            let fifo_path = dir.path().join("favorites.fifo");
            let c_fifo = CString::new(fifo_path.as_os_str().as_bytes()).expect("fifo CString");
            let rc = unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) };
            assert_eq!(rc, 0, "mkfifo should succeed");
            let fifo_err =
                read_management_json_bounded(&fifo_path, MAX_MANAGEMENT_PREFS_JSON_BYTES)
                    .expect_err("FIFO must be rejected without blocking");
            assert_eq!(fifo_err.kind(), std::io::ErrorKind::InvalidData);
        }
    }
}
