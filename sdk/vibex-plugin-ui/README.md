# `@vibex-ai/ui`

Official TypeScript declarations and automatic TSX/JSX runtime for Vibex native plugin UI components (`vibex-plugin.v1`).

## Installation

```bash
npm install -D @vibex-ai/ui
```

## `tsconfig.json`

```json
{
  "compilerOptions": {
    "jsx": "react-jsx",
    "jsxImportSource": "@vibex-ai/ui"
  }
}
```

Mark `"@vibex-ai/ui"` and `"@vibex-ai/ui/*"` as external in your bundler — Vibex injects the native GPUI-backed UI components and JSX runtime inside its sandbox at runtime.
