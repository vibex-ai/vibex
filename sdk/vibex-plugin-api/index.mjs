/**
 * Zero-dependency runtime wrapper for `@vibex-ai/api` v1 over `nsh`'s `host` channel.
 *
 * Inside Vibex's QuickJS runtime, the host injects its own `@vibex-ai/api`
 * (and `@vibex/api`) virtual ES modules automatically; this file provides the
 * matching ESM surface for local unit testing and custom bundler setups.
 */
export const apiVersion = "1.0.0";

export function createVibexApi(host) {
  const call = (method, params = {}) => host.call(method, params ?? {});
  const on = (event, listener) => host.on(event, listener);

  const kv = {
    get: (key) => call("vibex.storage.kv.get", typeof key === "string" ? { key } : key),
    set: (key, value) =>
      call("vibex.storage.kv.set", typeof key === "string" ? { key, value } : key),
    delete: (key) => call("vibex.storage.kv.delete", typeof key === "string" ? { key } : key),
    list: (prefix) =>
      call(
        "vibex.storage.kv.list",
        typeof prefix === "string" ? { prefix } : prefix ?? {},
      ),
  };

  return {
    apiVersion,
    host,
    params: host?.params ?? {},
    call,
    on,
    app: {
      capabilities: () => call("vibex.app.capabilities", {}),
      locale: () => call("vibex.app.locale", {}),
      settings: () => call("vibex.app.settings", {}),
    },
    workspace: {
      listWorkspaces: () => call("vibex.workspace.listWorkspaces", {}),
      activeWorkspace: () => call("vibex.workspace.activeWorkspace", {}),
      listFiles: (params = {}) => call("vibex.workspace.listFiles", params),
      readFile: (params) => call("vibex.workspace.readFile", params),
      writeFile: (params) => call("vibex.workspace.writeFile", params),
      openFileAt: (params) => call("vibex.workspace.openFileAt", params),
      onChange: (listener) => on("workspace.changed", listener),
    },
    git: {
      status: (params = {}) => call("vibex.git.status", params),
      diff: (params = {}) => call("vibex.git.diff", params),
      branches: (params = {}) => call("vibex.git.branches", params),
      log: (params = {}) => call("vibex.git.log", params),
      stage: (params) => call("vibex.git.stage", params),
      commit: (params) => call("vibex.git.commit", params),
      forgeSummary: (params = {}) => call("vibex.git.forge.summary", params),
    },
    agent: {
      activeSession: () => call("vibex.agent.activeSession", {}),
      usageSnapshot: (params = {}) => call("vibex.agent.usageSnapshot", params),
      complete: (params) => call("vibex.agent.helperAi.complete", params),
      sendMessage: (params) => call("vibex.agent.sendMessage", params),
      postCard: (params) => call("vibex.agent.postCard", params),
      subscribeTimeline: (params = { subscribe: true }) =>
        call("vibex.agent.subscribeTimeline", params),
      respondTool: (params) => call("vibex.agent.tools.respond", params),
      helperAi: {
        complete: (params) => call("vibex.agent.helperAi.complete", params),
      },
    },
    bot: {
      activeSession: () => call("vibex.bot.activeSession", {}),
      usageSnapshot: (params = {}) => call("vibex.bot.usageSnapshot", params),
      complete: (params) => call("vibex.bot.helperAi.complete", params),
      sendMessage: (params) => call("vibex.bot.sendMessage", params),
      postCard: (params) => call("vibex.bot.postCard", params),
      subscribeTimeline: (params = { subscribe: true }) =>
        call("vibex.bot.subscribeTimeline", params),
      helperAi: {
        complete: (params) => call("vibex.bot.helperAi.complete", params),
      },
    },
    ui: {
      toast: (params) => call("vibex.ui.toast", params),
      confirm: (params) => call("vibex.ui.confirm", params),
      openSlot: (arg) => call("vibex.ui.openSlot", typeof arg === "string" ? { viewId: arg } : arg),
      closeSlot: (arg) =>
        call(
          "vibex.ui.closeSlot",
          typeof arg === "string" ? { viewId: arg } : arg ?? {},
        ),
      openWindow: (params = {}) => call("vibex.ui.openWindow", params),
      setStatusBadge: (arg = null) =>
        call(
          "vibex.ui.setStatusBadge",
          arg && typeof arg === "object" ? arg : { text: arg },
        ),
      registerCommand: (params) => call("vibex.ui.registerCommand", params),
      onVisibilityChange: (listener) => on("visibility", listener),
    },
    theme: {
      current: () => call("vibex.theme.current", {}),
      applyPreview: (arg) =>
        call("vibex.theme.applyPreview", typeof arg === "string" ? { themeJson: arg } : arg),
      registerRuntimeVariant: (arg) =>
        call(
          "vibex.theme.registerRuntimeVariant",
          typeof arg === "string" ? { themeJson: arg } : arg,
        ),
      clearPreview: () => call("vibex.theme.clearPreview", {}),
      onChange: (listener) => on("theme.changed", listener),
    },
    storage: {
      ...kv,
      kv,
    },
    secrets: {
      has: (key) => call("vibex.secrets.has", typeof key === "string" ? { key } : key),
      requestSet: (params) => call("vibex.secrets.requestSet", params),
    },
    http: {
      request: (params) => call("vibex.http.request", params),
    },
    auth: {
      status: () => call("vibex.auth.status", {}),
      connect: () => call("vibex.auth.connect", {}),
      disconnect: () => call("vibex.auth.disconnect", {}),
    },
    mcp: {
      status: () => call("vibex.mcp.status", {}),
      listOwnTools: () => call("vibex.mcp.listOwnTools", {}),
      callOwnTool: (params) => call("vibex.mcp.callOwnTool", params),
    },
  };
}
