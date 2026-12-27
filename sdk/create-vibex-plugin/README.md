# `create-vibex-plugin`

Official project scaffolding CLI for Vibex plugins (`vibex-plugin.v1`).

## Templates

| Template | Output |
| --- | --- |
| `native-ui` | TypeScript + TSX + esbuild (`ui/bundle.js` + `ui/bundle.js.map` SourceMap v3) |
| `connector` | TSX panel + dedicated `contributes.backgroundEntry` warm QuickJS worker (`bg/worker.js`) + `${secret:...}` HTTP proxy + webhooks + schedules |
| `theme` | WCAG AA paired light/dark `vibex-theme-file.v1` theme pack |
| `gateway-wasm` | Deterministic Rust `wasm32-unknown-unknown` filter (`vibex:gateway/filter@1.0.0`) for Vibex Model Gateway |
| `mcp-bundle` | Layer 1 Skills + Prompts + MCP workflow bundle |

## Usage

```bash
npx create-vibex-plugin my-plugin --template connector --publisher acme
```

All generated TypeScript projects automatically mark `"@vibex-ai/api"`, `"@vibex-ai/ui"`, `"@vibex-ai/ui/*"`, `"@vibex/api"`, `"@vibex/ui"`, `"@vibex/ui/*"`, `"nsh"`, and `"nsh/*"` as external in `scripts/build.mjs` and emit SourceMap v3 files (`*.js.map`) so Vibex remaps QuickJS runtime stack frames back to your original `.ts` / `.tsx` lines in **Config Center → Plugins → Diagnostics**.
