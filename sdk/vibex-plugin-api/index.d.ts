/**
 * TypeScript declarations for `@vibex-ai/api` v1 — the typed HostChannel bridge
 * exposed to sandboxed Vibex `nsh(js)` plugins on Desktop and headless Server.
 *
 * At runtime Vibex injects `@vibex-ai/api` (and the built-in `@vibex/api` alias)
 * as host virtual ES modules; keep `"@vibex-ai/api"` and `"@vibex/api"` marked
 * as external in your bundler (esbuild/Vite) so your bundle imports the
 * host-provided implementation directly.
 */

export type PluginSlotKind =
  | "right_rail"
  | "workbench_tab"
  | "custom_editor"
  | "bot_stage"
  | "bot_inspector"
  | "settings_page"
  | "status_bar"
  | "floating_window";

export type PluginCategory =
  | "all"
  | "native_ui"
  | "theme"
  | "connector"
  | "mcp_bundle"
  | "bot_extension"
  | "development"
  | "data"
  | "productivity";

export interface PluginViewContribution {
  id: string;
  title: string;
  slot: PluginSlotKind;
  entry: string;
  icon?: string;
  iconLight?: string;
  iconDark?: string;
  supportsCompactMobile?: boolean;
}

export interface PluginCustomEditorContribution {
  id: string;
  title: string;
  entry: string;
  filePatterns: string[];
  priority?: "option" | "default";
}

export interface PluginThemeWallpaper {
  light?: string;
  dark?: string;
  fit?: "cover" | "contain" | "tile";
  defaultOpacity?: number;
}

export interface PluginThemeContribution {
  path: string;
  wallpaper?: PluginThemeWallpaper;
}

export interface PluginMcpServerContribution {
  id: string;
  displayName: string;
  transport: "stdio" | "http" | "sse";
  command?: string;
  args?: string[];
  url?: string;
  exposeToAgentsByDefault?: boolean;
}

export interface PluginAgentToolContribution {
  name: string;
  description: string;
  inputSchema: Record<string, unknown>;
}

export interface PluginWebhookContribution {
  id: string;
  displayName?: string;
  authKind: "hmac_sha256" | "bearer_token" | "static_header";
  secretSetting: string;
  signatureHeader?: string;
  deliveryIdHeader?: string;
  eventTypeHeader?: string;
  handlerTool?: string;
}

export interface PluginScheduleContribution {
  id: string;
  displayName?: string;
  intervalSecs: number;
  handlerTool: string;
  enabledByDefault?: boolean;
  arguments?: Record<string, unknown>;
}

export interface PluginImChannelContribution {
  id: string;
  displayName: string;
  outboundTool: string;
  probeTool?: string;
}

export interface PluginGatewayFilterContribution {
  id: string;
  wasm: string;
  description?: string;
  routeGroups?: string[];
  phases?: Array<"request" | "response">;
  failureMode?: "fail_closed" | "fail_open";
  maxFuel?: number;
  priority?: number;
}

export interface PluginHttpRule {
  host: string;
  methods?: string[];
  pathPrefixes?: string[];
}

export interface PluginCapabilities {
  workspace?: Array<"read" | "write">;
  git?: Array<"read" | "write">;
  forge?: Array<"read">;
  agent?: Array<"read" | "send" | "helper_ai" | "tools">;
  theme?: Array<"read" | "provide" | "control">;
  gateway?: Array<"filter">;
  network?: {
    hosts?: string[];
    http?: PluginHttpRule[];
    privateHosts?: string[];
    allowInsecurePrivateHttp?: boolean;
    sockets?: string[];
  };
  storage?: boolean;
  notifications?: boolean;
  clipboard?: boolean;
  windows?: {
    maxCount: number;
  };
  openUrl?: {
    schemes: Array<"https" | "mailto">;
  };
}

export interface PluginManifest {
  schemaVersion: "vibex-plugin.v1";
  apiVersion?: string;
  id: string;
  slug: string;
  name: string;
  nameLocales?: Record<string, string>;
  version: string;
  minVibexVersion: string;
  nshRuntimeVersion?: string;
  publisher: string;
  license: string;
  description: string;
  descriptionLocales?: Record<string, string>;
  category?: PluginCategory;
  tags?: string[];
  icon?: string;
  iconLight?: string;
  iconDark?: string;
  homepage?: string;
  repository?: string;
  contributes?: {
    views?: PluginViewContribution[];
    backgroundEntry?: string;
    customEditors?: PluginCustomEditorContribution[];
    themes?: PluginThemeContribution[];
    mcpServers?: PluginMcpServerContribution[];
    skills?: string[];
    prompts?: string[];
    hooks?: string[];
    agentTools?: PluginAgentToolContribution[];
    webhooks?: PluginWebhookContribution[];
    schedules?: PluginScheduleContribution[];
    imChannels?: PluginImChannelContribution[];
    gatewayFilters?: PluginGatewayFilterContribution[];
    settingsSchema?: Record<string, unknown>;
  };
  capabilities?: PluginCapabilities;
}

export interface PluginLaunchParams {
  readonly pluginId: string;
  readonly slug: string;
  readonly version: string;
  readonly viewId: string;
  readonly slot: PluginSlotKind;
  readonly apiVersion?: string;
  readonly surface?: "desktop" | "server" | "mobile" | "tui";
  readonly grantedCapabilities: readonly string[];
}

export interface VibexApiCapabilities {
  apiVersion: string;
  manifestSchemaVersion: string;
  vibexVersion: string;
  nshRuntimeVersion: string;
  surface: "desktop" | "server" | "mobile" | "tui";
  supportedSlots: PluginSlotKind[];
  supportedMethods: string[];
  grantedCapabilities: string[];
  features: {
    oauthFixedLoopback: boolean;
    oauthCustomScheme: boolean;
    oauthClientCredentials: boolean;
    oauthDeviceCode: boolean;
    privateNetworkProxy: boolean;
    webhooks: boolean;
    schedules: boolean;
    imChannelBridge: boolean;
    compactMobileUi: boolean;
    hostModuleShims: boolean;
    hostBytecodeCache: boolean;
    warmBackgroundWorkers: boolean;
    headlessRpcParity: boolean;
    sourcemapDiagnostics: boolean;
    gatewayWasmFilters: boolean;
  };
}

export interface WorkspaceSummary {
  workspaceId: string;
  projectName: string;
  rootPath: string;
  branch?: string | null;
}

export interface FileEntry {
  name: string;
  path: string;
  kind: "file" | "directory";
  sizeBytes?: number;
}

export interface FileReadResult {
  path: string;
  content: string;
  revision?: string;
  truncated?: boolean;
}

export interface FileWriteResult {
  ok: boolean;
  path: string;
  revision?: string;
}

export interface GitStatusEntry {
  path: string;
  status: string;
  staged: boolean;
  unstaged: boolean;
}

export interface GitStatusSummary {
  branch: string | null;
  clean: boolean;
  ahead: number;
  behind: number;
  entries: GitStatusEntry[];
}

export interface ActiveSessionSummary {
  sessionId: string;
  mode: string;
  title: string;
  workspaceId?: string | null;
}

export interface ThemeSnapshot {
  themeId: string;
  mode: "light" | "dark";
  isDark: boolean;
  catalogGeneration: number;
  reducedMotion: boolean;
  ambientShaderAllowed: boolean;
}

export interface OAuthStatus {
  connected: boolean;
  providerName: string;
  accountLabel?: string | null;
  expiresAtMs?: number | null;
  scopes: string[];
}

export interface HttpRequestParams {
  url: string;
  method?: string;
  headers?: Record<string, string>;
  body?: unknown;
  timeoutMs?: number;
}

export interface HttpResponse {
  status: number;
  ok: boolean;
  headers: Record<string, string>;
  body: string;
  json?: unknown;
}

export interface HelperCompletionParams {
  prompt: string;
  system?: string;
  model?: string;
  maxTokens?: number;
}

export interface ToastParams {
  title?: string;
  message: string;
  level?: "info" | "success" | "warning" | "error";
}

export interface ConfirmParams {
  title?: string;
  message: string;
  confirmLabel?: string;
  cancelLabel?: string;
  destructive?: boolean;
}

export interface OpenWindowParams {
  viewId?: string;
  title?: string;
  width?: number;
  height?: number;
}

export interface AgentToolInvokeEvent {
  callId: string;
  toolName: string;
  prefixedName: string;
  arguments: Record<string, unknown>;
}

export interface WebhookReceivedEvent {
  hookId: string;
  deliveryId?: string | null;
  eventType?: string | null;
  headers: Record<string, string>;
  bodyText: string;
  json?: unknown;
  receivedAtMs: number;
}

export interface ScheduleTickEvent {
  scheduleId: string;
  triggeredAtMs: number;
  arguments?: unknown;
}

export interface VibexHostRpcMap {
  "vibex.app.capabilities": { params: Record<string, never> | undefined; result: VibexApiCapabilities };
  "vibex.app.locale": { params: Record<string, never> | undefined; result: { locale: string; bcp47: string } };
  "vibex.app.settings": { params: Record<string, never> | undefined; result: { values: Record<string, unknown> } };
  "vibex.workspace.listWorkspaces": { params: Record<string, never> | undefined; result: WorkspaceSummary[] };
  "vibex.workspace.activeWorkspace": { params: Record<string, never> | undefined; result: WorkspaceSummary | null };
  "vibex.workspace.listFiles": { params: { workspaceId?: string; path?: string }; result: FileEntry[] };
  "vibex.workspace.readFile": { params: { workspaceId?: string; path: string }; result: FileReadResult };
  "vibex.workspace.writeFile": { params: { workspaceId?: string; path: string; content: string }; result: FileWriteResult };
  "vibex.workspace.openFileAt": { params: { path: string; line?: number; column?: number }; result: { ok: boolean } };
  "vibex.git.status": { params: { workspaceId?: string }; result: GitStatusSummary };
  "vibex.git.diff": { params: { workspaceId?: string; path?: string; staged?: boolean }; result: Record<string, unknown> };
  "vibex.git.branches": { params: { workspaceId?: string }; result: Record<string, unknown> };
  "vibex.git.log": { params: { workspaceId?: string; limit?: number }; result: Record<string, unknown> };
  "vibex.git.stage": { params: { workspaceId?: string; paths: string[] }; result: Record<string, unknown> };
  "vibex.git.commit": { params: { workspaceId?: string; message: string }; result: Record<string, unknown> };
  "vibex.git.forge.summary": { params: { workspaceId?: string; branch?: string; limit?: number }; result: Record<string, unknown> };
  "vibex.agent.activeSession": { params: Record<string, never> | undefined; result: ActiveSessionSummary | null };
  "vibex.agent.usageSnapshot": { params: { days?: number } | undefined; result: Record<string, unknown> };
  "vibex.agent.helperAi.complete": { params: HelperCompletionParams; result: Record<string, unknown> };
  "vibex.agent.sendMessage": { params: { text: string; sessionId?: string }; result: { ok: boolean } };
  "vibex.agent.postCard": { params: { title?: string; markdown: string; tone?: string }; result: { ok: boolean } };
  "vibex.agent.subscribeTimeline": { params: { subscribe?: boolean }; result: { subscribed: boolean } };
  "vibex.agent.tools.respond": { params: { callId: string; ok: boolean; result?: unknown; error?: string }; result: { matched: boolean } };
  "vibex.bot.activeSession": { params: Record<string, never> | undefined; result: ActiveSessionSummary | null };
  "vibex.bot.usageSnapshot": { params: { days?: number } | undefined; result: Record<string, unknown> };
  "vibex.bot.helperAi.complete": { params: HelperCompletionParams; result: Record<string, unknown> };
  "vibex.bot.sendMessage": { params: { text: string; sessionId?: string }; result: { ok: boolean } };
  "vibex.bot.postCard": { params: { title?: string; markdown: string; tone?: string }; result: { ok: boolean } };
  "vibex.bot.subscribeTimeline": { params: { subscribe?: boolean }; result: { subscribed: boolean } };
  "vibex.ui.toast": { params: ToastParams; result: { ok: boolean } };
  "vibex.ui.confirm": { params: ConfirmParams; result: { confirmed: boolean } };
  "vibex.ui.openSlot": { params: { viewId: string }; result: { ok: boolean } };
  "vibex.ui.closeSlot": { params: { viewId?: string }; result: { ok: boolean } };
  "vibex.ui.openWindow": { params: OpenWindowParams; result: { ok: boolean } };
  "vibex.ui.setStatusBadge": { params: { text?: string | null }; result: { ok: boolean } };
  "vibex.ui.registerCommand": { params: { id: string; title: string }; result: { ok: boolean } };
  "vibex.theme.current": { params: Record<string, never> | undefined; result: ThemeSnapshot | null };
  "vibex.theme.applyPreview": { params: { themeJson?: string; theme?: Record<string, unknown> }; result: { ok: boolean } };
  "vibex.theme.registerRuntimeVariant": { params: { themeJson?: string; theme?: Record<string, unknown> }; result: { ok: boolean } };
  "vibex.theme.clearPreview": { params: Record<string, never> | undefined; result: { ok: boolean } };
  "vibex.storage.kv.get": { params: { key: string }; result: unknown };
  "vibex.storage.kv.set": { params: { key: string; value: unknown }; result: { ok: boolean } };
  "vibex.storage.kv.delete": { params: { key: string }; result: { deleted: boolean } };
  "vibex.storage.kv.list": { params: { prefix?: string }; result: { keys: string[] } };
  "vibex.secrets.has": { params: { key: string }; result: { configured: boolean } };
  "vibex.secrets.requestSet": { params: { key: string; reason?: string }; result: { configured: boolean; cancelled: boolean } };
  "vibex.http.request": { params: HttpRequestParams; result: HttpResponse };
  "vibex.auth.status": { params: Record<string, never> | undefined; result: OAuthStatus };
  "vibex.auth.connect": { params: Record<string, never> | undefined; result: OAuthStatus };
  "vibex.auth.disconnect": { params: Record<string, never> | undefined; result: OAuthStatus };
  "vibex.mcp.status": { params: Record<string, never> | undefined; result: { servers: Array<Record<string, unknown>> } };
  "vibex.mcp.listOwnTools": { params: Record<string, never> | undefined; result: { tools: PluginAgentToolContribution[] } };
  "vibex.mcp.callOwnTool": { params: { serverId?: string; name: string; arguments?: Record<string, unknown> }; result: unknown };
}

export interface VibexHostEventMap {
  visibility: "visible" | "hidden";
  "workspace.changed": WorkspaceSummary | null;
  "session.changed": ActiveSessionSummary | null;
  "settings.changed": { pluginId: string };
  "theme.changed": ThemeSnapshot | null;
  "locale.changed": { locale: string; bcp47: string };
  "command.invoked": { commandId: string; payload?: unknown };
  "agent.tool.invoke": AgentToolInvokeEvent;
  "agent.timeline.event": unknown;
  "hook.triggered": { event: string; commandId?: string; viewId?: string; payload?: unknown };
  "webhook.received": WebhookReceivedEvent;
  "schedule.tick": ScheduleTickEvent;
  "customEditor.fileOpened": { workspaceId: string; path: string };
}

export interface VibexHostChannel {
  readonly params: PluginLaunchParams;
  available?(): boolean;
  call<K extends keyof VibexHostRpcMap>(
    method: K,
    params?: VibexHostRpcMap[K]["params"],
  ): Promise<VibexHostRpcMap[K]["result"]>;
  call(method: string, params?: Record<string, unknown>): Promise<unknown>;
  on<K extends keyof VibexHostEventMap>(
    event: K,
    listener: (payload: VibexHostEventMap[K]) => void,
  ): () => void;
  on(event: string, listener: (payload: unknown) => void): () => void;
}

export interface VibexApi {
  readonly apiVersion: string;
  readonly host: VibexHostChannel;
  readonly params: PluginLaunchParams;
  call<K extends keyof VibexHostRpcMap>(
    method: K,
    params?: VibexHostRpcMap[K]["params"],
  ): Promise<VibexHostRpcMap[K]["result"]>;
  call(method: string, params?: Record<string, unknown>): Promise<unknown>;
  on<K extends keyof VibexHostEventMap>(
    event: K,
    listener: (payload: VibexHostEventMap[K]) => void,
  ): () => void;
  on(event: string, listener: (payload: unknown) => void): () => void;
  readonly app: {
    capabilities(): Promise<VibexApiCapabilities>;
    locale(): Promise<{ locale: string; bcp47: string }>;
    settings(): Promise<{ values: Record<string, unknown> }>;
  };
  readonly workspace: {
    listWorkspaces(): Promise<WorkspaceSummary[]>;
    activeWorkspace(): Promise<WorkspaceSummary | null>;
    listFiles(params?: { workspaceId?: string; path?: string }): Promise<FileEntry[]>;
    readFile(params: { workspaceId?: string; path: string }): Promise<FileReadResult>;
    writeFile(params: { workspaceId?: string; path: string; content: string }): Promise<FileWriteResult>;
    openFileAt(params: { path: string; line?: number; column?: number }): Promise<{ ok: boolean }>;
    onChange(listener: (ws: WorkspaceSummary | null) => void): () => void;
  };
  readonly git: {
    status(params?: { workspaceId?: string }): Promise<GitStatusSummary>;
    diff(params?: { workspaceId?: string; path?: string; staged?: boolean }): Promise<Record<string, unknown>>;
    branches(params?: { workspaceId?: string }): Promise<Record<string, unknown>>;
    log(params?: { workspaceId?: string; limit?: number }): Promise<Record<string, unknown>>;
    stage(params: { workspaceId?: string; paths: string[] }): Promise<Record<string, unknown>>;
    commit(params: { workspaceId?: string; message: string }): Promise<Record<string, unknown>>;
    forgeSummary(params?: { workspaceId?: string; branch?: string; limit?: number }): Promise<Record<string, unknown>>;
  };
  readonly agent: {
    activeSession(): Promise<ActiveSessionSummary | null>;
    usageSnapshot(params?: { days?: number }): Promise<Record<string, unknown>>;
    complete(params: HelperCompletionParams): Promise<Record<string, unknown>>;
    sendMessage(params: { text: string; sessionId?: string }): Promise<{ ok: boolean }>;
    postCard(params: { title?: string; markdown: string; tone?: string }): Promise<{ ok: boolean }>;
    subscribeTimeline(params?: { subscribe?: boolean }): Promise<{ subscribed: boolean }>;
    respondTool(params: { callId: string; ok: boolean; result?: unknown; error?: string }): Promise<{ matched: boolean }>;
    helperAi: {
      complete(params: HelperCompletionParams): Promise<Record<string, unknown>>;
    };
  };
  readonly bot: {
    activeSession(): Promise<ActiveSessionSummary | null>;
    usageSnapshot(params?: { days?: number }): Promise<Record<string, unknown>>;
    complete(params: HelperCompletionParams): Promise<Record<string, unknown>>;
    sendMessage(params: { text: string; sessionId?: string }): Promise<{ ok: boolean }>;
    postCard(params: { title?: string; markdown: string; tone?: string }): Promise<{ ok: boolean }>;
    subscribeTimeline(params?: { subscribe?: boolean }): Promise<{ subscribed: boolean }>;
    helperAi: {
      complete(params: HelperCompletionParams): Promise<Record<string, unknown>>;
    };
  };
  readonly ui: {
    toast(params: ToastParams): Promise<{ ok: boolean }>;
    confirm(params: ConfirmParams): Promise<{ confirmed: boolean }>;
    openSlot(viewIdOrParams: string | { viewId: string }): Promise<{ ok: boolean }>;
    closeSlot(viewIdOrParams?: string | { viewId?: string }): Promise<{ ok: boolean }>;
    openWindow(params?: OpenWindowParams): Promise<{ ok: boolean }>;
    setStatusBadge(textOrParams?: string | null | { text?: string | null }): Promise<{ ok: boolean }>;
    registerCommand(params: { id: string; title: string }): Promise<{ ok: boolean }>;
    onVisibilityChange(listener: (state: "visible" | "hidden") => void): () => void;
  };
  readonly theme: {
    current(): Promise<ThemeSnapshot | null>;
    applyPreview(arg: string | { themeJson?: string; theme?: Record<string, unknown> }): Promise<{ ok: boolean }>;
    registerRuntimeVariant(arg: string | { themeJson?: string; theme?: Record<string, unknown> }): Promise<{ ok: boolean }>;
    clearPreview(): Promise<{ ok: boolean }>;
    onChange(listener: (theme: ThemeSnapshot | null) => void): () => void;
  };
  readonly storage: {
    get<T = unknown>(key: string | { key: string }): Promise<T | null>;
    set(key: string | { key: string; value: unknown }, value?: unknown): Promise<{ ok: boolean }>;
    delete(key: string | { key: string }): Promise<{ deleted: boolean }>;
    list(prefix?: string | { prefix?: string }): Promise<{ keys: string[] }>;
    readonly kv: {
      get<T = unknown>(key: string): Promise<T | null>;
      set(key: string, value: unknown): Promise<{ ok: boolean }>;
      delete(key: string): Promise<{ deleted: boolean }>;
      list(prefix?: string): Promise<{ keys: string[] }>;
    };
  };
  readonly secrets: {
    has(key: string | { key: string }): Promise<{ configured: boolean }>;
    requestSet(params: { key: string; reason?: string }): Promise<{ configured: boolean; cancelled: boolean }>;
  };
  readonly http: {
    request(params: HttpRequestParams): Promise<HttpResponse>;
  };
  readonly auth: {
    status(): Promise<OAuthStatus>;
    connect(): Promise<OAuthStatus>;
    disconnect(): Promise<OAuthStatus>;
  };
  readonly mcp: {
    status(): Promise<{ servers: Array<Record<string, unknown>> }>;
    listOwnTools(): Promise<{ tools: PluginAgentToolContribution[] }>;
    callOwnTool(params: { serverId?: string; name: string; arguments?: Record<string, unknown> }): Promise<unknown>;
  };
}

export const apiVersion: string;
export const host: VibexHostChannel;
export const params: PluginLaunchParams;
export function call<K extends keyof VibexHostRpcMap>(
  method: K,
  params?: VibexHostRpcMap[K]["params"],
): Promise<VibexHostRpcMap[K]["result"]>;
export function call(method: string, params?: Record<string, unknown>): Promise<unknown>;
export function on<K extends keyof VibexHostEventMap>(
  event: K,
  listener: (payload: VibexHostEventMap[K]) => void,
): () => void;
export function on(event: string, listener: (payload: unknown) => void): () => void;
export function createVibexApi(host: VibexHostChannel): VibexApi;
export const vibex: VibexApi;
export default vibex;
