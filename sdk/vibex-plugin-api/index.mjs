/**
 * Lightweight zero-dependency runtime wrapper for `@vibex/api` over `nsh`'s `host` export.
 * Usage: `import { host } from "nsh"; const api = createVibexApi(host);`
 */
export function createVibexApi(host) {
  return {
    workspace: {
      listWorkspaces: () => host.call("vibex.workspace.listWorkspaces", {}),
      activeWorkspace: () => host.call("vibex.workspace.activeWorkspace", {}),
      listFiles: (params = {}) => host.call("vibex.workspace.listFiles", params),
      readFile: (params) => host.call("vibex.workspace.readFile", params),
      writeFile: (params) => host.call("vibex.workspace.writeFile", params),
      openFileAt: (params) => host.call("vibex.workspace.openFileAt", params),
      onChange: (listener) => host.on("workspace.changed", listener),
    },
    git: {
      status: (params = {}) => host.call("vibex.git.status", params),
      diff: (params = {}) => host.call("vibex.git.diff", params),
      branches: (params = {}) => host.call("vibex.git.branches", params),
      log: (params = {}) => host.call("vibex.git.log", params),
      stage: (params) => host.call("vibex.git.stage", params),
      commit: (params) => host.call("vibex.git.commit", params),
    },
    agent: {
      activeSession: () => host.call("vibex.agent.activeSession", {}),
      usageSnapshot: (params = {}) => host.call("vibex.agent.usageSnapshot", params),
      helperAi: {
        complete: (params) => host.call("vibex.agent.helperAi.complete", params),
      },
    },
    bot: {
      activeSession: () => host.call("vibex.bot.activeSession", {}),
      usageSnapshot: (params = {}) => host.call("vibex.bot.usageSnapshot", params),
      helperAi: {
        complete: (params) => host.call("vibex.bot.helperAi.complete", params),
      },
    },
    ui: {
      toast: (params) => host.call("vibex.ui.toast", params),
      openSlot: (viewId) => host.call("vibex.ui.openSlot", { viewId }),
      closeSlot: (viewId) => host.call("vibex.ui.closeSlot", viewId ? { viewId } : {}),
      openWindow: (params = {}) => host.call("vibex.ui.openWindow", params),
      setStatusBadge: (text = null) => host.call("vibex.ui.setStatusBadge", { text }),
      onVisibilityChange: (listener) => host.on("visibility", listener),
    },
    theme: {
      current: () => host.call("vibex.theme.current", {}),
      applyPreview: (themeJson) => host.call("vibex.theme.applyPreview", { themeJson }),
      registerRuntimeVariant: (themeJson) =>
        host.call("vibex.theme.registerRuntimeVariant", { themeJson }),
      clearPreview: () => host.call("vibex.theme.clearPreview", {}),
      onChange: (listener) => host.on("theme.changed", listener),
    },
    storage: {
      kv: {
        get: (key) => host.call("vibex.storage.kv.get", { key }),
        set: (key, value) => host.call("vibex.storage.kv.set", { key, value }),
        delete: (key) => host.call("vibex.storage.kv.delete", { key }),
        list: (prefix) => host.call("vibex.storage.kv.list", prefix ? { prefix } : {}),
      },
    },
    secrets: {
      has: (key) => host.call("vibex.secrets.has", { key }),
    },
    mcp: {
      status: () => host.call("vibex.mcp.status", {}),
      listOwnTools: () => host.call("vibex.mcp.listOwnTools", {}),
    },
  };
}
