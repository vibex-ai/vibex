//! Stable, versioned `@vibex/api` v1 wire contracts (`plugin_api_v1`).
//!
//! All payloads crossing the `nsh` `HostChannel` boundary between Vibex and
//! third-party plugins are projected through these dedicated `v1` structs
//! rather than serializing internal `vibex-core` domain structs directly.
//!
//! Compatibility guarantee:
//! - Existing fields in `*V1` structs MUST NOT be renamed, removed, or change
//!   wire type within `v1`.
//! - Additive optional fields (`#[serde(default, skip_serializing_if = "Option::is_none")]`)
//!   are safe across minor host upgrades.
//! - Future surfaces (`apps/mobile`, `apps/tui`) consume the same capability
//!   negotiation payload (`PluginApiCapabilitiesV1`) without changing plugin
//!   wire contracts.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    CURRENT_NSH_RUNTIME_VERSION, PLUGIN_API_VERSION, PLUGIN_MANIFEST_SCHEMA_VERSION,
    PluginOAuthStatus, PluginProxyHttpResponse, PluginSlotKind,
};

/// Feature & version negotiation snapshot returned by zero-privilege RPC
/// `vibex.app.capabilities`.
///
/// Plugins use this payload for progressive enhancement instead of hard-coding
/// host version checks, and future Mobile/TUI hosts can accurately report
/// their supported slot and RPC subsets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginApiCapabilitiesV1 {
    pub api_version: String,
    pub manifest_schema_version: String,
    pub vibex_version: String,
    pub nsh_runtime_version: String,
    /// Host surface hosting this plugin (`"desktop"`, `"server"`, `"mobile"`, `"tui"`).
    pub surface: String,
    pub supported_slots: Vec<PluginSlotKind>,
    pub supported_methods: Vec<String>,
    pub granted_capabilities: Vec<String>,
    /// Indicates readiness flags for cross-surface and connector features.
    pub features: PluginApiFeatureFlagsV1,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginApiFeatureFlagsV1 {
    pub oauth_fixed_loopback: bool,
    pub oauth_custom_scheme: bool,
    pub oauth_client_credentials: bool,
    pub oauth_device_code: bool,
    pub private_network_proxy: bool,
    pub webhooks: bool,
    pub schedules: bool,
    pub im_channel_bridge: bool,
    pub compact_mobile_ui: bool,
    /// Host injects stable `@vibex/api` and `@vibex/ui` ES module shims so
    /// plugins stay insulated from upstream `nsh` module/API reorganizations.
    #[serde(default)]
    pub host_module_shims: bool,
    /// Host compiles and caches plugin JS bundles into engine-matched local
    /// bytecode keyed by `BYTECODE_VERSION` + bundle SHA-256.
    #[serde(default)]
    pub host_bytecode_cache: bool,
    /// Host pools warm headless QuickJS workers across background tool, webhook,
    /// and scheduled invocations with idle TTL eviction.
    #[serde(default)]
    pub warm_background_workers: bool,
    /// Host exposes full non-GUI `@vibex/api` v1 workspace/git/agent RPCs to
    /// headless server and background workers.
    #[serde(default)]
    pub headless_rpc_parity: bool,
    /// Host remaps runtime JS errors and stack frames through SourceMap v3.
    #[serde(default)]
    pub sourcemap_diagnostics: bool,
    /// Host supports deterministic WebAssembly (`vibex:gateway/filter@1.0.0`)
    /// filters on the Model Gateway Canonical IR pipeline.
    #[serde(default)]
    pub gateway_wasm_filters: bool,
}

impl PluginApiCapabilitiesV1 {
    pub fn desktop_default(
        vibex_version: impl Into<String>,
        supported_methods: Vec<String>,
        granted_capabilities: Vec<String>,
    ) -> Self {
        Self {
            api_version: PLUGIN_API_VERSION.to_owned(),
            manifest_schema_version: PLUGIN_MANIFEST_SCHEMA_VERSION.to_owned(),
            vibex_version: vibex_version.into(),
            nsh_runtime_version: CURRENT_NSH_RUNTIME_VERSION.to_owned(),
            surface: "desktop".to_owned(),
            supported_slots: vec![
                PluginSlotKind::RightRail,
                PluginSlotKind::WorkbenchTab,
                PluginSlotKind::CustomEditor,
                PluginSlotKind::BotStage,
                PluginSlotKind::BotInspector,
                PluginSlotKind::SettingsPage,
                PluginSlotKind::StatusBar,
                PluginSlotKind::FloatingWindow,
            ],
            supported_methods,
            granted_capabilities,
            features: PluginApiFeatureFlagsV1 {
                oauth_fixed_loopback: true,
                oauth_custom_scheme: true,
                oauth_client_credentials: true,
                oauth_device_code: true,
                private_network_proxy: true,
                webhooks: true,
                schedules: true,
                im_channel_bridge: true,
                compact_mobile_ui: false,
                host_module_shims: true,
                host_bytecode_cache: true,
                warm_background_workers: true,
                headless_rpc_parity: true,
                sourcemap_diagnostics: true,
                gateway_wasm_filters: true,
            },
        }
    }

    pub fn server_headless(
        vibex_version: impl Into<String>,
        supported_methods: Vec<String>,
        granted_capabilities: Vec<String>,
    ) -> Self {
        Self {
            api_version: PLUGIN_API_VERSION.to_owned(),
            manifest_schema_version: PLUGIN_MANIFEST_SCHEMA_VERSION.to_owned(),
            vibex_version: vibex_version.into(),
            nsh_runtime_version: CURRENT_NSH_RUNTIME_VERSION.to_owned(),
            surface: "server".to_owned(),
            supported_slots: Vec::new(),
            supported_methods,
            granted_capabilities,
            features: PluginApiFeatureFlagsV1 {
                oauth_fixed_loopback: false,
                oauth_custom_scheme: false,
                oauth_client_credentials: true,
                oauth_device_code: true,
                private_network_proxy: true,
                webhooks: true,
                schedules: true,
                im_channel_bridge: true,
                compact_mobile_ui: false,
                host_module_shims: true,
                host_bytecode_cache: true,
                warm_background_workers: true,
                headless_rpc_parity: true,
                sourcemap_diagnostics: true,
                gateway_wasm_filters: true,
            },
        }
    }
}

/// Stable `@vibex/api` v1 workspace summary (`vibex.workspace.activeWorkspace`
/// and elements of `vibex.workspace.listWorkspaces`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginApiWorkspaceV1 {
    pub workspace_id: String,
    pub project_name: String,
    pub root_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

/// Stable `@vibex/api` v1 file entry (`vibex.workspace.listFiles`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginApiFileEntryV1 {
    pub name: String,
    pub path: String,
    /// `"file"` or `"directory"`.
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
}

/// Stable `@vibex/api` v1 file read payload (`vibex.workspace.readFile`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginApiFileReadV1 {
    pub path: String,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    #[serde(default)]
    pub truncated: bool,
}

/// Stable `@vibex/api` v1 file write acknowledgement (`vibex.workspace.writeFile`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginApiFileWriteV1 {
    pub ok: bool,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
}

/// Stable `@vibex/api` v1 Git status entry (`vibex.git.status`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginApiGitStatusEntryV1 {
    pub path: String,
    pub status: String,
    pub staged: bool,
    pub unstaged: bool,
}

/// Stable `@vibex/api` v1 Git status summary (`vibex.git.status`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginApiGitStatusV1 {
    pub branch: Option<String>,
    pub clean: bool,
    pub ahead: u32,
    pub behind: u32,
    pub entries: Vec<PluginApiGitStatusEntryV1>,
}

/// Stable `@vibex/api` v1 active session snapshot (`vibex.agent.activeSession`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginApiSessionV1 {
    pub session_id: String,
    pub mode: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
}

/// Stable `@vibex/api` v1 theme snapshot (`vibex.theme.current`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginApiThemeV1 {
    pub theme_id: String,
    pub mode: String,
    pub is_dark: bool,
    pub catalog_generation: u64,
    pub reduced_motion: bool,
    pub ambient_shader_allowed: bool,
}

/// Stable `@vibex/api` v1 HTTP response (`vibex.http.request`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginApiHttpResponseV1 {
    pub status: u16,
    pub ok: bool,
    pub headers: BTreeMap<String, String>,
    pub body: String,
    #[serde(default)]
    pub json: Option<Value>,
}

impl From<PluginProxyHttpResponse> for PluginApiHttpResponseV1 {
    fn from(resp: PluginProxyHttpResponse) -> Self {
        Self {
            status: resp.status,
            ok: resp.ok,
            headers: resp.headers,
            body: resp.body,
            json: resp.json,
        }
    }
}

/// Stable `@vibex/api` v1 OAuth connection summary (`vibex.auth.*`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginApiOAuthStatusV1 {
    pub connected: bool,
    pub provider_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<i64>,
    #[serde(default)]
    pub scopes: Vec<String>,
}

impl From<PluginOAuthStatus> for PluginApiOAuthStatusV1 {
    fn from(status: PluginOAuthStatus) -> Self {
        Self {
            connected: status.connected,
            provider_name: status.provider_name,
            account_label: status.account_label,
            expires_at_ms: status.expires_at_ms,
            scopes: status.scopes,
        }
    }
}

/// Stable `@vibex/api` v1 inbound webhook event delivered to a plugin's
/// headless handler (`webhook.received`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginApiWebhookEventV1 {
    pub hook_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_type: Option<String>,
    pub headers: BTreeMap<String, String>,
    pub body_text: String,
    #[serde(default)]
    pub json: Option<Value>,
    pub received_at_ms: i64,
}

/// Stable `@vibex/api` v1 scheduled polling tick payload (`schedule.tick`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginApiScheduleTickV1 {
    pub schedule_id: String,
    pub triggered_at_ms: i64,
    #[serde(default)]
    pub arguments: Value,
}

// ---------------------------------------------------------------------------
// Host-injected virtual ES module shims (`@vibex/api` & `@vibex/ui`)
// ---------------------------------------------------------------------------

/// Revision tag folded into host-local bytecode cache keys whenever Vibex
/// updates the injected `@vibex/api`, `@vibex-ai/api`, or UI shim sources.
pub const PLUGIN_VIRTUAL_SHIM_VERSION: &str = "2";

/// Canonical bare ES module specifier for the Vibex host API facade.
pub const PLUGIN_API_MODULE_SPECIFIER: &str = "@vibex/api";

/// Canonical bare ES module specifier for the Vibex native UI facade.
pub const PLUGIN_UI_MODULE_SPECIFIER: &str = "@vibex/ui";

/// JSX/TSX runtime virtual module specifier for `@vibex/ui`.
pub const PLUGIN_UI_JSX_RUNTIME_SPECIFIER: &str = "@vibex/ui/jsx-runtime";

/// JSX/TSX dev runtime virtual module specifier for `@vibex/ui`.
pub const PLUGIN_UI_JSX_DEV_RUNTIME_SPECIFIER: &str = "@vibex/ui/jsx-dev-runtime";

/// Published npm-scoped alias for the Vibex host API facade (`@vibex-ai/api`).
pub const PLUGIN_AI_API_MODULE_SPECIFIER: &str = "@vibex-ai/api";

/// Published npm-scoped alias for the Vibex native UI facade (`@vibex-ai/ui`).
pub const PLUGIN_AI_UI_MODULE_SPECIFIER: &str = "@vibex-ai/ui";

/// Published npm-scoped JSX/TSX runtime specifier (`@vibex-ai/ui/jsx-runtime`).
pub const PLUGIN_AI_UI_JSX_RUNTIME_SPECIFIER: &str = "@vibex-ai/ui/jsx-runtime";

/// Published npm-scoped JSX/TSX dev runtime specifier (`@vibex-ai/ui/jsx-dev-runtime`).
pub const PLUGIN_AI_UI_JSX_DEV_RUNTIME_SPECIFIER: &str = "@vibex-ai/ui/jsx-dev-runtime";

/// Execution surface profile determining which `@vibex/ui` shim chunk is
/// injected alongside `@vibex/api`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PluginUiShimProfile {
    /// Desktop GPUI mount where `nsh/base` UI components are registered.
    Desktop,
    /// Headless JS tool/connector worker (Desktop background worker or
    /// `vibex-server`) where `nsh/base` is not linked; `@vibex/ui` exports
    /// core `nsh` primitives plus harmless no-op stubs for `nsh/base` widgets
    /// so dual-purpose UI + connector bundles run seamlessly headlessly.
    Headless,
}

impl PluginUiShimProfile {
    pub const fn cache_profile_tag(self) -> &'static str {
        match self {
            Self::Desktop => "desktop-nsh-base",
            Self::Headless => "headless",
        }
    }
}

/// Host-injected `@vibex/api` virtual ES module bridging plugins to Vibex's
/// frozen v1 `HostChannel` contract without coupling plugin bundles to raw
/// upstream `nsh` module paths.
pub const PLUGIN_API_SHIM_JS: &str = r#"import { host } from "nsh";

export const apiVersion = "1.0.0";
export { host };
export const params = host.params;

export function call(method, args) {
  return host.call(method, args ?? {});
}

export function on(event, handler) {
  return host.on(event, handler);
}

export const vibex = Object.freeze({
  apiVersion,
  host,
  params,
  call,
  on,
  app: Object.freeze({
    capabilities: () => call("vibex.app.capabilities"),
    locale: () => call("vibex.app.locale"),
    settings: () => call("vibex.app.settings"),
  }),
  workspace: Object.freeze({
    listWorkspaces: () => call("vibex.workspace.listWorkspaces"),
    activeWorkspace: () => call("vibex.workspace.activeWorkspace"),
    listFiles: (args) => call("vibex.workspace.listFiles", args),
    readFile: (args) => call("vibex.workspace.readFile", args),
    writeFile: (args) => call("vibex.workspace.writeFile", args),
    openFileAt: (args) => call("vibex.workspace.openFileAt", args),
  }),
  git: Object.freeze({
    status: (args) => call("vibex.git.status", args),
    diff: (args) => call("vibex.git.diff", args),
    branches: (args) => call("vibex.git.branches", args),
    log: (args) => call("vibex.git.log", args),
    stage: (args) => call("vibex.git.stage", args),
    commit: (args) => call("vibex.git.commit", args),
    forgeSummary: (args) => call("vibex.git.forge.summary", args),
  }),
  agent: Object.freeze({
    activeSession: () => call("vibex.agent.activeSession"),
    usageSnapshot: () => call("vibex.agent.usageSnapshot"),
    complete: (args) => call("vibex.agent.helperAi.complete", args),
    sendMessage: (args) => call("vibex.agent.sendMessage", args),
    postCard: (args) => call("vibex.agent.postCard", args),
    subscribeTimeline: (args) => call("vibex.agent.subscribeTimeline", args),
    respondTool: (args) => call("vibex.agent.tools.respond", args),
  }),
  bot: Object.freeze({
    activeSession: () => call("vibex.bot.activeSession"),
    usageSnapshot: () => call("vibex.bot.usageSnapshot"),
    complete: (args) => call("vibex.bot.helperAi.complete", args),
    sendMessage: (args) => call("vibex.bot.sendMessage", args),
    postCard: (args) => call("vibex.bot.postCard", args),
    subscribeTimeline: (args) => call("vibex.bot.subscribeTimeline", args),
  }),
  ui: Object.freeze({
    toast: (args) => call("vibex.ui.toast", args),
    confirm: (args) => call("vibex.ui.confirm", args),
    openSlot: (args) => call("vibex.ui.openSlot", args),
    closeSlot: (args) => call("vibex.ui.closeSlot", args),
    openWindow: (args) => call("vibex.ui.openWindow", args),
    setStatusBadge: (args) => call("vibex.ui.setStatusBadge", args),
    registerCommand: (args) => call("vibex.ui.registerCommand", args),
  }),
  theme: Object.freeze({
    current: () => call("vibex.theme.current"),
    applyPreview: (args) => call("vibex.theme.applyPreview", args),
    clearPreview: () => call("vibex.theme.clearPreview"),
    registerRuntimeVariant: (args) => call("vibex.theme.registerRuntimeVariant", args),
  }),
  storage: Object.freeze({
    get: (key) => call("vibex.storage.kv.get", typeof key === "string" ? { key } : key),
    set: (key, value) =>
      call("vibex.storage.kv.set", typeof key === "string" ? { key, value } : key),
    delete: (key) => call("vibex.storage.kv.delete", typeof key === "string" ? { key } : key),
    list: (prefix) =>
      call("vibex.storage.kv.list", typeof prefix === "string" ? { prefix } : prefix),
  }),
  secrets: Object.freeze({
    has: (key) => call("vibex.secrets.has", typeof key === "string" ? { key } : key),
    requestSet: (args) => call("vibex.secrets.requestSet", args),
  }),
  http: Object.freeze({
    request: (args) => call("vibex.http.request", args),
  }),
  auth: Object.freeze({
    status: () => call("vibex.auth.status"),
    connect: () => call("vibex.auth.connect"),
    disconnect: () => call("vibex.auth.disconnect"),
  }),
  mcp: Object.freeze({
    status: () => call("vibex.mcp.status"),
    listOwnTools: () => call("vibex.mcp.listOwnTools"),
    callOwnTool: (args) => call("vibex.mcp.callOwnTool", args),
  }),
});

export default vibex;
"#;

/// Host-injected `@vibex/ui` virtual ES module for Desktop GPUI mounts where
/// `nsh/base` is registered. Re-exports stable reactive, layout, and native
/// component primitives so upstream `nsh` refactors are absorbed inside this
/// shim rather than breaking published plugins.
pub const PLUGIN_UI_DESKTOP_SHIM_JS: &str = r#"export {
  View,
  Text,
  Scroll,
  Overlay,
  Image,
  List,
  Canvas,
  Shader,
  ShaderEffect,
  ShaderTransition,
  ScreenEffect,
  ScreenTransition,
  signal,
  computed,
  linkedSignal,
  effect,
  batch,
  untracked,
  cleanup,
  resource,
  context,
  mount,
  split,
  ErrorBoundary,
  Loading,
  token,
  appInfo,
  reduceMotion,
} from "nsh";

export {
  Accordion,
  AccordionHeader,
  AccordionItem,
  AccordionPanel,
  AccordionTrigger,
  AlertDialog,
  Avatar,
  AvatarGroup,
  Button,
  Calendar,
  Carousel,
  CarouselContent,
  CarouselItem,
  CarouselNext,
  CarouselPagination,
  CarouselPaginationItem,
  CarouselPrevious,
  Checkbox,
  Collapsible,
  ColorArea,
  ColorEyeDropper,
  ColorField,
  ColorPicker,
  ColorSlider,
  ColorSwatch,
  Combobox,
  Command,
  ContextMenu,
  DataTable,
  DatePicker,
  Dialog,
  DiffView,
  DockArea,
  Editor,
  HoverCard,
  Input,
  Link,
  Menu,
  MenuButton,
  MenuItem,
  MenuSeparator,
  NavPage,
  NavStack,
  NumberInput,
  OtpInput,
  Pagination,
  Popover,
  Progress,
  Radio,
  RadioGroup,
  ResizablePanel,
  ResizablePanelGroup,
  Scrollbar,
  Select,
  Sheet,
  ShortcutInput,
  Slider,
  SplitView,
  Submenu,
  Switch,
  Tab,
  Table,
  TableBody,
  TableCaption,
  TableCell,
  TableFooter,
  TableHead,
  TableHeader,
  TableRow,
  Tabs,
  TextView,
  TimeField,
  TitleBar,
  Toast,
  ToastStack,
  Toggle,
  ToggleGroup,
  Toolbar,
  ToolbarGroup,
  ToolbarSeparator,
  Tooltip,
  Tree,
  createNavStack,
} from "nsh/base";
"#;

/// Host-injected `@vibex/ui` virtual ES module for headless tool/connector
/// workers (`vibex-server` and desktop headless `agentTools`), where `nsh/base`
/// is absent. Core reactive/layout primitives come from `"nsh"` while desktop
/// widgets are stubbed so dual-purpose UI + connector bundles run headlessly.
pub const PLUGIN_UI_HEADLESS_SHIM_JS: &str = r#"export {
  View,
  Text,
  Scroll,
  Overlay,
  Image,
  List,
  Canvas,
  Shader,
  ShaderEffect,
  ShaderTransition,
  ScreenEffect,
  ScreenTransition,
  signal,
  computed,
  linkedSignal,
  effect,
  batch,
  untracked,
  cleanup,
  resource,
  context,
  mount,
  split,
  ErrorBoundary,
  Loading,
  token,
  appInfo,
  reduceMotion,
} from "nsh";

const __stub = () => null;
export const Accordion = __stub;
export const AccordionHeader = __stub;
export const AccordionItem = __stub;
export const AccordionPanel = __stub;
export const AccordionTrigger = __stub;
export const AlertDialog = __stub;
export const Avatar = __stub;
export const AvatarGroup = __stub;
export const Button = __stub;
export const Calendar = __stub;
export const Carousel = __stub;
export const CarouselContent = __stub;
export const CarouselItem = __stub;
export const CarouselNext = __stub;
export const CarouselPagination = __stub;
export const CarouselPaginationItem = __stub;
export const CarouselPrevious = __stub;
export const Checkbox = __stub;
export const Collapsible = __stub;
export const ColorArea = __stub;
export const ColorEyeDropper = __stub;
export const ColorField = __stub;
export const ColorPicker = __stub;
export const ColorSlider = __stub;
export const ColorSwatch = __stub;
export const Combobox = __stub;
export const Command = __stub;
export const ContextMenu = __stub;
export const DataTable = __stub;
export const DatePicker = __stub;
export const Dialog = __stub;
export const DiffView = __stub;
export const DockArea = __stub;
export const Editor = __stub;
export const HoverCard = __stub;
export const Input = __stub;
export const Link = __stub;
export const Menu = __stub;
export const MenuButton = __stub;
export const MenuItem = __stub;
export const MenuSeparator = __stub;
export const NavPage = __stub;
export const NavStack = __stub;
export const NumberInput = __stub;
export const OtpInput = __stub;
export const Pagination = __stub;
export const Popover = __stub;
export const Progress = __stub;
export const Radio = __stub;
export const RadioGroup = __stub;
export const ResizablePanel = __stub;
export const ResizablePanelGroup = __stub;
export const Scrollbar = __stub;
export const Select = __stub;
export const Sheet = __stub;
export const ShortcutInput = __stub;
export const Slider = __stub;
export const SplitView = __stub;
export const Submenu = __stub;
export const Switch = __stub;
export const Tab = __stub;
export const Table = __stub;
export const TableBody = __stub;
export const TableCaption = __stub;
export const TableCell = __stub;
export const TableFooter = __stub;
export const TableHead = __stub;
export const TableHeader = __stub;
export const TableRow = __stub;
export const Tabs = __stub;
export const TextView = __stub;
export const TimeField = __stub;
export const TitleBar = __stub;
export const Toast = __stub;
export const ToastStack = __stub;
export const Toggle = __stub;
export const ToggleGroup = __stub;
export const Toolbar = __stub;
export const ToolbarGroup = __stub;
export const ToolbarSeparator = __stub;
export const Tooltip = __stub;
export const Tree = __stub;
export const createNavStack = (routes) => ({ routes: routes ?? [], push() {}, pop() {} });
"#;

/// Host-injected JSX/TSX automatic runtime for `@vibex/ui` and `@vibex-ai/ui`.
pub const PLUGIN_UI_JSX_RUNTIME_SHIM_JS: &str = r#"export function Fragment(props) {
  return props?.children ?? null;
}

export function jsx(type, props, key) {
  const nextProps = key !== undefined ? { ...props, key } : props ?? {};
  if (typeof type === "function") {
    return type(nextProps);
  }
  return { __vibexElement: true, type, props: nextProps };
}

export const jsxs = jsx;
export const jsxDEV = jsx;
"#;

const PLUGIN_AI_API_ALIAS_SHIM_JS: &str = r#"export * from "@vibex/api";
export { default } from "@vibex/api";
"#;

const PLUGIN_AI_UI_ALIAS_SHIM_JS: &str = r#"export * from "@vibex/ui";
"#;

const PLUGIN_AI_UI_JSX_RUNTIME_ALIAS_SHIM_JS: &str = r#"export * from "@vibex/ui/jsx-runtime";
"#;

const DESKTOP_VIRTUAL_SHIMS: &[(&str, &str)] = &[
    (PLUGIN_API_MODULE_SPECIFIER, PLUGIN_API_SHIM_JS),
    (PLUGIN_UI_MODULE_SPECIFIER, PLUGIN_UI_DESKTOP_SHIM_JS),
    (
        PLUGIN_UI_JSX_RUNTIME_SPECIFIER,
        PLUGIN_UI_JSX_RUNTIME_SHIM_JS,
    ),
    (
        PLUGIN_UI_JSX_DEV_RUNTIME_SPECIFIER,
        PLUGIN_AI_UI_JSX_RUNTIME_ALIAS_SHIM_JS,
    ),
    (PLUGIN_AI_API_MODULE_SPECIFIER, PLUGIN_AI_API_ALIAS_SHIM_JS),
    (PLUGIN_AI_UI_MODULE_SPECIFIER, PLUGIN_AI_UI_ALIAS_SHIM_JS),
    (
        PLUGIN_AI_UI_JSX_RUNTIME_SPECIFIER,
        PLUGIN_AI_UI_JSX_RUNTIME_ALIAS_SHIM_JS,
    ),
    (
        PLUGIN_AI_UI_JSX_DEV_RUNTIME_SPECIFIER,
        PLUGIN_AI_UI_JSX_RUNTIME_ALIAS_SHIM_JS,
    ),
];

const HEADLESS_VIRTUAL_SHIMS: &[(&str, &str)] = &[
    (PLUGIN_API_MODULE_SPECIFIER, PLUGIN_API_SHIM_JS),
    (PLUGIN_UI_MODULE_SPECIFIER, PLUGIN_UI_HEADLESS_SHIM_JS),
    (
        PLUGIN_UI_JSX_RUNTIME_SPECIFIER,
        PLUGIN_UI_JSX_RUNTIME_SHIM_JS,
    ),
    (
        PLUGIN_UI_JSX_DEV_RUNTIME_SPECIFIER,
        PLUGIN_AI_UI_JSX_RUNTIME_ALIAS_SHIM_JS,
    ),
    (PLUGIN_AI_API_MODULE_SPECIFIER, PLUGIN_AI_API_ALIAS_SHIM_JS),
    (PLUGIN_AI_UI_MODULE_SPECIFIER, PLUGIN_AI_UI_ALIAS_SHIM_JS),
    (
        PLUGIN_AI_UI_JSX_RUNTIME_SPECIFIER,
        PLUGIN_AI_UI_JSX_RUNTIME_ALIAS_SHIM_JS,
    ),
    (
        PLUGIN_AI_UI_JSX_DEV_RUNTIME_SPECIFIER,
        PLUGIN_AI_UI_JSX_RUNTIME_ALIAS_SHIM_JS,
    ),
];

/// Returns the ordered `(module_specifier, es_module_source)` virtual shims
/// injected into every sandboxed plugin QuickJS bundle for `profile`.
pub fn plugin_virtual_shim_chunks(
    profile: PluginUiShimProfile,
) -> &'static [(&'static str, &'static str)] {
    match profile {
        PluginUiShimProfile::Desktop => DESKTOP_VIRTUAL_SHIMS,
        PluginUiShimProfile::Headless => HEADLESS_VIRTUAL_SHIMS,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn golden_plugin_api_v1_capabilities_contract_fields_remain_stable() {
        let caps = PluginApiCapabilitiesV1::desktop_default(
            "0.2.0",
            vec!["vibex.app.capabilities".to_owned()],
            vec!["storage".to_owned()],
        );
        let serialized = serde_json::to_value(&caps).expect("serialize capabilities v1");
        assert_eq!(serialized["apiVersion"], json!(PLUGIN_API_VERSION));
        assert_eq!(
            serialized["manifestSchemaVersion"],
            json!(PLUGIN_MANIFEST_SCHEMA_VERSION)
        );
        assert_eq!(serialized["vibexVersion"], json!("0.2.0"));
        assert_eq!(
            serialized["nshRuntimeVersion"],
            json!(CURRENT_NSH_RUNTIME_VERSION)
        );
        assert_eq!(serialized["surface"], json!("desktop"));
        assert!(serialized["supportedSlots"].is_array());
        assert!(serialized["supportedMethods"].is_array());
        assert!(serialized["grantedCapabilities"].is_array());
        assert_eq!(serialized["features"]["oauthFixedLoopback"], json!(true));
        assert_eq!(serialized["features"]["oauthCustomScheme"], json!(true));
        assert_eq!(serialized["features"]["privateNetworkProxy"], json!(true));
        assert_eq!(serialized["features"]["webhooks"], json!(true));
        assert_eq!(serialized["features"]["schedules"], json!(true));
        assert_eq!(serialized["features"]["imChannelBridge"], json!(true));
        assert_eq!(serialized["features"]["hostModuleShims"], json!(true));
        assert_eq!(serialized["features"]["hostBytecodeCache"], json!(true));

        let roundtrip: PluginApiCapabilitiesV1 =
            serde_json::from_value(serialized).expect("deserialize capabilities v1");
        assert_eq!(roundtrip, caps);

        let desktop_shims = plugin_virtual_shim_chunks(PluginUiShimProfile::Desktop);
        let headless_shims = plugin_virtual_shim_chunks(PluginUiShimProfile::Headless);
        assert_eq!(desktop_shims.len(), 8);
        assert_eq!(headless_shims.len(), 8);
        assert_eq!(desktop_shims[0].0, PLUGIN_API_MODULE_SPECIFIER);
        assert_eq!(desktop_shims[1].0, PLUGIN_UI_MODULE_SPECIFIER);
        assert_eq!(desktop_shims[2].0, PLUGIN_UI_JSX_RUNTIME_SPECIFIER);
        assert_eq!(desktop_shims[3].0, PLUGIN_UI_JSX_DEV_RUNTIME_SPECIFIER);
        assert_eq!(desktop_shims[4].0, PLUGIN_AI_API_MODULE_SPECIFIER);
        assert_eq!(desktop_shims[5].0, PLUGIN_AI_UI_MODULE_SPECIFIER);
        assert_eq!(desktop_shims[6].0, PLUGIN_AI_UI_JSX_RUNTIME_SPECIFIER);
        assert_eq!(desktop_shims[7].0, PLUGIN_AI_UI_JSX_DEV_RUNTIME_SPECIFIER);
        assert_eq!(headless_shims[0].0, PLUGIN_API_MODULE_SPECIFIER);
        assert_eq!(headless_shims[1].0, PLUGIN_UI_MODULE_SPECIFIER);
        assert_eq!(headless_shims[4].0, PLUGIN_AI_API_MODULE_SPECIFIER);
        assert_eq!(headless_shims[5].0, PLUGIN_AI_UI_MODULE_SPECIFIER);
    }

    #[test]
    fn golden_plugin_api_v1_workspace_git_and_http_shapes_are_frozen() {
        let ws = PluginApiWorkspaceV1 {
            workspace_id: "ws_1".to_owned(),
            project_name: "vibex".to_owned(),
            root_path: "/repo".to_owned(),
            branch: Some("main".to_owned()),
        };
        let ws_val = serde_json::to_value(&ws).expect("serialize ws");
        assert_eq!(
            ws_val,
            json!({
                "workspaceId": "ws_1",
                "projectName": "vibex",
                "rootPath": "/repo",
                "branch": "main"
            })
        );

        let status = PluginApiGitStatusV1 {
            branch: Some("main".to_owned()),
            clean: false,
            ahead: 1,
            behind: 0,
            entries: vec![PluginApiGitStatusEntryV1 {
                path: "src/lib.rs".to_owned(),
                status: "modified".to_owned(),
                staged: true,
                unstaged: false,
            }],
        };
        let status_val = serde_json::to_value(&status).expect("serialize git status");
        assert_eq!(status_val["branch"], json!("main"));
        assert_eq!(status_val["clean"], json!(false));
        assert_eq!(status_val["entries"][0]["path"], json!("src/lib.rs"));
        assert_eq!(status_val["entries"][0]["staged"], json!(true));

        let read_res = PluginApiFileReadV1 {
            path: "README.md".to_owned(),
            content: "hello".to_owned(),
            revision: Some("rev1".to_owned()),
            truncated: false,
        };
        let read_val = serde_json::to_value(&read_res).expect("serialize file read");
        assert_eq!(
            read_val,
            json!({
                "path": "README.md",
                "content": "hello",
                "revision": "rev1",
                "truncated": false
            })
        );
    }
}
