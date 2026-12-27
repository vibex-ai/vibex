# `@vibex-ai/api`

Official TypeScript declarations and runtime wrapper for Vibex plugins (`vibex-plugin.v1`).

## Installation

```bash
npm install -D @vibex-ai/api
```

## Usage

```ts
import { host, vibex } from "@vibex-ai/api";

const ws = await vibex.workspace.activeWorkspace();
host.on("workspace.changed", (next) => {
  console.log("Active workspace:", next?.projectName);
});
```

Mark `"@vibex-ai/api"` as external in your bundler (`esbuild` / `Vite`) — Vibex injects the authoritative host virtual ES module at runtime inside both Desktop and headless `vibex-server` QuickJS sandboxes.
