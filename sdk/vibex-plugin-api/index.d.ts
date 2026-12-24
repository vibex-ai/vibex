/**
 * TypeScript declarations for `@vibex/api` — the typed HostChannel bridge
 * exposed to sandboxed Vibex `nsh(js)` plugins.
 *
 * Every RPC call enforces the strict intersection:
 * `EffectiveGrant = ManifestCapabilities ∩ UserApprovedGrants ∩ HostPolicyCeiling`.
 * Undeclared or unapproved calls reject with `permission/plugin_capability_denied`.
 */

declare module "@vibex/api" {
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

  export interface PluginHttpRule {
    host: string;
    methods?: string[];
    pathPrefixes?: string[];
  }

  export interface PluginCapabilities {
    workspace?: Array<"read" | "write">;
    git?: Array<"read" | "write">;
    agent?: Array<"read" | "send" | "helper_ai" | "tools">;
    theme?: Array<"read" | "provide" | "control">;
    network?: {
      hosts?: string[];
      http?: PluginHttpRule[];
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
    id: string;
    slug: string;
    name: string;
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
    homepage?: string;
    repository?: string;
    contributes?: {
      views?: PluginViewContribution[];
      customEditors?: PluginCustomEditorContribution[];
      themes?: PluginThemeContribution[];
      mcpServers?: PluginMcpServerContribution[];
      skills?: string[];
      prompts?: string[];
      hooks?: string[];
      agentTools?: PluginAgentToolContribution[];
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
    readonly grantedCapabilities: readonly string[];
  }

  export interface WorkspaceSummary {
    workspaceId: string;
    projectName: string;
    rootPath: string;
  }

  export interface FileReadResult {
    path: string;
    content: string;
  }

  export interface ActiveSessionSummary {
    sessionId: string;
    mode: string;
    title: string;
    workspaceId?: string | null;
  }

  export interface ThemeSnapshot {
    themeId: string;
    mode: string;
    isDark: boolean;
    catalogGeneration: number;
    reducedMotion: boolean;
    ambientShaderAllowed: boolean;
  }

  export interface HelperCompletionParams {
    prompt: string;
    system?: string;
    model?: string;
    maxTokens?: number;
  }

  export interface HelperCompletionResult {
    text: string;
    model?: string;
  }

  export interface ToastParams {
    title?: string;
    message: string;
    level?: "info" | "success" | "warning" | "error";
  }

  export interface OpenWindowParams {
    viewId?: string;
    title?: string;
    width?: number;
    height?: number;
  }

  /** Complete typed RPC request/response map over `nsh`'s `host.call`. */
  export interface VibexHostRpcMap {
    "vibex.workspace.listWorkspaces": {
      params: Record<string, never> | undefined;
      result: unknown[];
    };
    "vibex.workspace.activeWorkspace": {
      params: Record<string, never> | undefined;
      result: WorkspaceSummary | null;
    };
    "vibex.workspace.listFiles": {
      params: { workspaceId?: string; path?: string };
      result: unknown[];
    };
    "vibex.workspace.readFile": {
      params: { workspaceId?: string; path: string };
      result: FileReadResult;
    };
    "vibex.workspace.writeFile": {
      params: { workspaceId?: string; path: string; content: string };
      result: { ok?: boolean; path?: string };
    };
    "vibex.workspace.openFileAt": {
      params: { path: string; line?: number; column?: number };
      result: { ok: boolean };
    };
    "vibex.git.status": {
      params: { workspaceId?: string };
      result: Record<string, unknown>;
    };
    "vibex.git.diff": {
      params: { workspaceId?: string; path?: string; staged?: boolean };
      result: Record<string, unknown>;
    };
    "vibex.git.branches": {
      params: { workspaceId?: string };
      result: Record<string, unknown>;
    };
    "vibex.git.log": {
      params: { workspaceId?: string; limit?: number };
      result: Record<string, unknown>;
    };
    "vibex.git.stage": {
      params: { workspaceId?: string; paths: string[] };
      result: Record<string, unknown>;
    };
    "vibex.git.commit": {
      params: { workspaceId?: string; message: string };
      result: Record<string, unknown>;
    };
    "vibex.agent.activeSession": {
      params: Record<string, never> | undefined;
      result: ActiveSessionSummary | null;
    };
    "vibex.agent.usageSnapshot": {
      params: { days?: number };
      result: Record<string, unknown>;
    };
    "vibex.agent.helperAi.complete": {
      params: HelperCompletionParams;
      result: HelperCompletionResult;
    };
    "vibex.bot.activeSession": {
      params: Record<string, never> | undefined;
      result: ActiveSessionSummary | null;
    };
    "vibex.bot.usageSnapshot": {
      params: { days?: number };
      result: Record<string, unknown>;
    };
    "vibex.bot.helperAi.complete": {
      params: HelperCompletionParams;
      result: HelperCompletionResult;
    };
    "vibex.ui.toast": {
      params: ToastParams;
      result: { ok: boolean };
    };
    "vibex.ui.openSlot": {
      params: { viewId: string };
      result: { ok: boolean };
    };
    "vibex.ui.closeSlot": {
      params: { viewId?: string };
      result: { ok: boolean };
    };
    "vibex.ui.openWindow": {
      params: OpenWindowParams;
      result: { ok: boolean };
    };
    "vibex.ui.setStatusBadge": {
      params: { text?: string | null };
      result: { ok: boolean };
    };
    "vibex.theme.current": {
      params: Record<string, never> | undefined;
      result: ThemeSnapshot | null;
    };
    "vibex.theme.applyPreview": {
      params: { themeJson: string } | { theme: Record<string, unknown> };
      result: { ok: boolean };
    };
    "vibex.theme.registerRuntimeVariant": {
      params: { themeJson: string } | { theme: Record<string, unknown> };
      result: { ok: boolean };
    };
    "vibex.theme.clearPreview": {
      params: Record<string, never> | undefined;
      result: { ok: boolean };
    };
    "vibex.storage.kv.get": {
      params: { key: string };
      result: unknown;
    };
    "vibex.storage.kv.set": {
      params: { key: string; value: unknown };
      result: { ok: boolean };
    };
    "vibex.storage.kv.delete": {
      params: { key: string };
      result: { deleted: boolean };
    };
    "vibex.storage.kv.list": {
      params: { prefix?: string };
      result: { keys: string[] };
    };
    "vibex.secrets.has": {
      params: { key: string };
      result: { configured: boolean };
    };
    "vibex.mcp.status": {
      params: Record<string, never> | undefined;
      result: { servers: Array<Record<string, unknown>> };
    };
    "vibex.mcp.listOwnTools": {
      params: Record<string, never> | undefined;
      result: { tools: PluginAgentToolContribution[] };
    };
  }

  /** Host events pushed via `host.on(event, listener)`. */
  export interface VibexHostEventMap {
    visibility: "visible" | "hidden";
    "workspace.changed": WorkspaceSummary | null;
    "session.changed": ActiveSessionSummary | null;
    "theme.changed": ThemeSnapshot | null;
    "customEditor.fileOpened": { workspaceId: string; path: string };
  }

  export interface VibexHostChannel {
    readonly params: PluginLaunchParams;
    available(): boolean;
    call<K extends keyof VibexHostRpcMap>(
      method: K,
      params?: VibexHostRpcMap[K]["params"],
    ): Promise<VibexHostRpcMap[K]["result"]>;
    on<K extends keyof VibexHostEventMap>(
      event: K,
      listener: (payload: VibexHostEventMap[K]) => void,
    ): () => void;
  }

  export interface VibexApi {
    readonly workspace: {
      listWorkspaces(): Promise<unknown[]>;
      activeWorkspace(): Promise<WorkspaceSummary | null>;
      listFiles(params?: { workspaceId?: string; path?: string }): Promise<unknown[]>;
      readFile(params: { workspaceId?: string; path: string }): Promise<FileReadResult>;
      writeFile(params: {
        workspaceId?: string;
        path: string;
        content: string;
      }): Promise<{ ok?: boolean; path?: string }>;
      openFileAt(params: {
        path: string;
        line?: number;
        column?: number;
      }): Promise<{ ok: boolean }>;
      onChange(listener: (ws: WorkspaceSummary | null) => void): () => void;
    };
    readonly git: {
      status(params?: { workspaceId?: string }): Promise<Record<string, unknown>>;
      diff(params?: {
        workspaceId?: string;
        path?: string;
        staged?: boolean;
      }): Promise<Record<string, unknown>>;
      branches(params?: { workspaceId?: string }): Promise<Record<string, unknown>>;
      log(params?: { workspaceId?: string; limit?: number }): Promise<Record<string, unknown>>;
      stage(params: { workspaceId?: string; paths: string[] }): Promise<Record<string, unknown>>;
      commit(params: { workspaceId?: string; message: string }): Promise<Record<string, unknown>>;
    };
    readonly agent: {
      activeSession(): Promise<ActiveSessionSummary | null>;
      usageSnapshot(params?: { days?: number }): Promise<Record<string, unknown>>;
      helperAi: {
        complete(params: HelperCompletionParams): Promise<HelperCompletionResult>;
      };
    };
    readonly bot: {
      activeSession(): Promise<ActiveSessionSummary | null>;
      usageSnapshot(params?: { days?: number }): Promise<Record<string, unknown>>;
      helperAi: {
        complete(params: HelperCompletionParams): Promise<HelperCompletionResult>;
      };
    };
    readonly ui: {
      toast(params: ToastParams): Promise<{ ok: boolean }>;
      openSlot(viewId: string): Promise<{ ok: boolean }>;
      closeSlot(viewId?: string): Promise<{ ok: boolean }>;
      openWindow(params?: OpenWindowParams): Promise<{ ok: boolean }>;
      setStatusBadge(text?: string | null): Promise<{ ok: boolean }>;
      onVisibilityChange(listener: (state: "visible" | "hidden") => void): () => void;
    };
    readonly theme: {
      current(): Promise<ThemeSnapshot | null>;
      applyPreview(themeJson: string): Promise<{ ok: boolean }>;
      registerRuntimeVariant(themeJson: string): Promise<{ ok: boolean }>;
      clearPreview(): Promise<{ ok: boolean }>;
      onChange(listener: (theme: ThemeSnapshot | null) => void): () => void;
    };
    readonly storage: {
      kv: {
        get<T = unknown>(key: string): Promise<T | null>;
        set(key: string, value: unknown): Promise<{ ok: boolean }>;
        delete(key: string): Promise<{ deleted: boolean }>;
        list(prefix?: string): Promise<{ keys: string[] }>;
      };
    };
    readonly secrets: {
      has(key: string): Promise<{ configured: boolean }>;
    };
    readonly mcp: {
      status(): Promise<{ servers: Array<Record<string, unknown>> }>;
      listOwnTools(): Promise<{ tools: PluginAgentToolContribution[] }>;
    };
  }

  /** Creates a typed `@vibex/api` wrapper bound to an `nsh/host` channel. */
  export function createVibexApi(host: VibexHostChannel): VibexApi;
}
