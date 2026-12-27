#!/usr/bin/env node
/**
 * Official Vibex plugin scaffolding CLI (`create-vibex-plugin`).
 *
 * Scaffolds TypeScript + TSX + esbuild (+ SourceMap v3) projects and
 * Model Gateway WebAssembly filter crates conforming to `vibex-plugin.v1`.
 *
 * Usage:
 *   npx create-vibex-plugin my-plugin --template native-ui --publisher acme
 *   npx create-vibex-plugin jira-sync --template connector --publisher acme
 *   npx create-vibex-plugin pii-guard --template gateway-wasm --publisher acme
 */
import fs from "node:fs";
import path from "node:path";
import process from "node:process";

const TEMPLATES = new Set([
  "native-ui",
  "connector",
  "theme",
  "gateway-wasm",
  "mcp-bundle",
]);

function printUsage() {
  console.log(`create-vibex-plugin — Scaffold a Vibex plugin (vibex-plugin.v1)

Usage:
  create-vibex-plugin [dir] [options]

Options:
  --template, -t <kind>   Starter template: native-ui | connector | theme | gateway-wasm | mcp-bundle
  --publisher, -p <id>    Lowercase publisher segment (default: "local")
  --slug, -s <slug>       Lowercase kebab-case plugin slug (default: derived from dir)
  --name, -n <title>      Human-readable plugin display name
  --dir, -d <path>        Target directory (default: ./<slug>)
  --force                 Allow writing into an existing non-empty directory
  --help, -h              Show this help text
`);
}

function toKebabSlug(raw) {
  return String(raw || "my-plugin")
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 48) || "my-plugin";
}

function toDisplayName(slug) {
  return slug
    .split("-")
    .filter(Boolean)
    .map((part) => part[0].toUpperCase() + part.slice(1))
    .join(" ");
}

function parseArgs(argv) {
  const opts = {
    template: "native-ui",
    publisher: "local",
    slug: "",
    name: "",
    dir: "",
    force: false,
    help: false,
  };
  const positional = [];
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "-h" || arg === "--help") {
      opts.help = true;
    } else if (arg === "--force") {
      opts.force = true;
    } else if (arg === "-t" || arg === "--template") {
      opts.template = argv[++i] || "";
    } else if (arg.startsWith("--template=")) {
      opts.template = arg.slice("--template=".length);
    } else if (arg === "-p" || arg === "--publisher") {
      opts.publisher = argv[++i] || "";
    } else if (arg.startsWith("--publisher=")) {
      opts.publisher = arg.slice("--publisher=".length);
    } else if (arg === "-s" || arg === "--slug") {
      opts.slug = argv[++i] || "";
    } else if (arg.startsWith("--slug=")) {
      opts.slug = arg.slice("--slug=".length);
    } else if (arg === "-n" || arg === "--name") {
      opts.name = argv[++i] || "";
    } else if (arg.startsWith("--name=")) {
      opts.name = arg.slice("--name=".length);
    } else if (arg === "-d" || arg === "--dir") {
      opts.dir = argv[++i] || "";
    } else if (arg.startsWith("--dir=")) {
      opts.dir = arg.slice("--dir=".length);
    } else if (!arg.startsWith("-")) {
      positional.push(arg);
    } else {
      throw new Error(`Unknown option: ${arg}`);
    }
  }
  if (!opts.dir && positional[0]) {
    opts.dir = positional[0];
  }
  if (!opts.slug) {
    opts.slug = toKebabSlug(path.basename(opts.dir || "my-vibex-plugin"));
  } else {
    opts.slug = toKebabSlug(opts.slug);
  }
  opts.publisher = toKebabSlug(opts.publisher || "local");
  if (!opts.dir) {
    opts.dir = path.resolve(process.cwd(), opts.slug);
  } else {
    opts.dir = path.resolve(process.cwd(), opts.dir);
  }
  if (!opts.name) {
    opts.name = toDisplayName(opts.slug);
  }
  if (!TEMPLATES.has(opts.template)) {
    throw new Error(
      `Unsupported template "${opts.template}". Choose one of: ${[...TEMPLATES].join(", ")}`,
    );
  }
  return opts;
}

function writeFile(root, relPath, content) {
  const fullPath = path.join(root, relPath);
  fs.mkdirSync(path.dirname(fullPath), { recursive: true });
  fs.writeFileSync(fullPath, content, "utf8");
}

function buildEsbuildScript(entries) {
  const entryJson = JSON.stringify(entries, null, 2);
  return `import * as esbuild from "esbuild";
import process from "node:process";

const watch = process.argv.includes("--watch");
const entries = ${entryJson};

/** @type {import("esbuild").BuildOptions} */
const sharedOptions = {
  bundle: true,
  format: "esm",
  platform: "neutral",
  target: ["es2022"],
  sourcemap: true,
  jsx: "automatic",
  jsxImportSource: "@vibex-ai/ui",
  // Vibex injects @vibex-ai/*, @vibex/*, and nsh virtual modules at runtime.
  external: [
    "@vibex-ai/api",
    "@vibex-ai/ui",
    "@vibex-ai/ui/*",
    "@vibex/api",
    "@vibex/ui",
    "@vibex/ui/*",
    "nsh",
    "nsh/*",
  ],
  logLevel: "info",
};

async function run() {
  if (watch) {
    const contexts = await Promise.all(
      entries.map((entry) =>
        esbuild.context({
          ...sharedOptions,
          entryPoints: [entry.in],
          outfile: entry.out,
        }),
      ),
    );
    await Promise.all(contexts.map((ctx) => ctx.watch()));
    console.log("Watching plugin sources for Vibex hot reload...");
    return;
  }

  await Promise.all(
    entries.map((entry) =>
      esbuild.build({
        ...sharedOptions,
        entryPoints: [entry.in],
        outfile: entry.out,
      }),
    ),
  );
}

run().catch((err) => {
  console.error(err);
  process.exit(1);
});
`;
}

function buildPackScript() {
  return `import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

const manifest = JSON.parse(fs.readFileSync("vibex-plugin.json", "utf8"));
const outDir = path.resolve("dist");
fs.mkdirSync(outDir, { recursive: true });
const archivePath = path.join(outDir, \`\${manifest.slug}-\${manifest.version}.vbxpkg\`);
const candidates = [
  "vibex-plugin.json",
  "README.md",
  "ui",
  "bg",
  "themes",
  "wasm",
  "skills",
  "prompts",
  "hooks",
  "assets",
].filter((entry) => fs.existsSync(entry));

execFileSync("tar", ["-czf", archivePath, ...candidates], { stdio: "inherit" });
console.log(\`Packed \${archivePath}\`);
`;
}

function buildTsConfig() {
  return JSON.stringify(
    {
      compilerOptions: {
        target: "ES2022",
        module: "ESNext",
        moduleResolution: "Bundler",
        jsx: "react-jsx",
        jsxImportSource: "@vibex-ai/ui",
        strict: true,
        noEmit: true,
        skipLibCheck: true,
      },
      include: ["src/**/*"],
    },
    null,
    2,
  ) + "\n";
}

function scaffoldNativeUi(opts) {
  const pluginId = `${opts.publisher}.${opts.slug}`;
  const manifest = {
    schemaVersion: "vibex-plugin.v1",
    apiVersion: "1",
    id: pluginId,
    slug: opts.slug,
    name: opts.name,
    version: "0.1.0",
    minVibexVersion: "0.2.0",
    publisher: opts.publisher,
    license: "MIT",
    description: `${opts.name} native UI panel built with TypeScript + TSX.`,
    category: "native_ui",
    contributes: {
      views: [
        {
          id: "main",
          title: opts.name,
          slot: "right_rail",
          entry: "ui/bundle.js",
        },
      ],
      agentTools: [
        {
          name: "status",
          description: `Inspect ${opts.name} runtime state`,
          inputSchema: {
            type: "object",
            properties: {},
          },
        },
      ],
    },
    capabilities: {
      storage: true,
      workspace: ["read"],
    },
  };

  writeFile(opts.dir, "vibex-plugin.json", JSON.stringify(manifest, null, 2) + "\n");
  writeFile(
    opts.dir,
    "package.json",
    JSON.stringify(
      {
        name: `vibex-plugin-${opts.slug}`,
        version: "0.1.0",
        private: true,
        type: "module",
        scripts: {
          dev: "node scripts/build.mjs --watch",
          build: "node scripts/build.mjs",
          typecheck: "tsc --noEmit",
          pack: "npm run build && node scripts/pack.mjs",
        },
        devDependencies: {
          "@vibex-ai/api": "^1.0.0",
          "@vibex-ai/ui": "^1.0.0",
          esbuild: "^0.25.0",
          typescript: "^5.8.0",
        },
      },
      null,
      2,
    ) + "\n",
  );
  writeFile(opts.dir, "tsconfig.json", buildTsConfig());
  writeFile(
    opts.dir,
    "scripts/build.mjs",
    buildEsbuildScript([{ in: "src/index.tsx", out: "ui/bundle.js" }]),
  );
  writeFile(opts.dir, "scripts/pack.mjs", buildPackScript());
  writeFile(
    opts.dir,
    "src/index.tsx",
    `import { host, vibex } from "@vibex-ai/api";
import { Button, Text, View, signal } from "@vibex-ai/ui";

const count = signal(0);
const workspaceName = signal("Loading workspace...");

async function refreshWorkspace() {
  const ws = await vibex.workspace.activeWorkspace();
  workspaceName.set(ws ? \`\${ws.projectName} (\${ws.rootPath})\` : "No active workspace");
}

void refreshWorkspace();
host.on("workspace.changed", () => {
  void refreshWorkspace();
});

host.on("agent.tool.invoke", async (req) => {
  try {
    if (req.toolName === "status") {
      await vibex.agent.respondTool({
        callId: req.callId,
        ok: true,
        result: {
          plugin: "${pluginId}",
          clicks: count(),
          workspace: workspaceName(),
        },
      });
    }
  } catch (err) {
    await vibex.agent.respondTool({
      callId: req.callId,
      ok: false,
      error: err instanceof Error ? err.stack || err.message : String(err),
    });
  }
});

export default function App() {
  return (
    <View style={{ flexDirection: "column", gap: 10, padding: 14 }}>
      <Text style={{ fontSize: 15, fontWeight: 600 }}>${opts.name}</Text>
      <Text style={{ fontSize: 12 }}>{() => workspaceName()}</Text>
      <Text style={{ fontSize: 12 }}>{() => \`Clicks: \${count()}\`}</Text>
      <Button
        label="Increment"
        variant="primary"
        onClick={() => {
          count.update((n) => n + 1);
          void vibex.storage.set("clicks", count());
        }}
      />
    </View>
  );
}
`,
  );
  // Pre-seed a runnable JS entry so the folder passes `plugin_check` immediately.
  writeFile(
    opts.dir,
    "ui/bundle.js",
    `import { host, vibex } from "@vibex-ai/api";
import { Button, Text, View, signal } from "@vibex-ai/ui";

const count = signal(0);
host.on("agent.tool.invoke", async (req) => {
  if (req.toolName === "status") {
    await vibex.agent.respondTool({
      callId: req.callId,
      ok: true,
      result: { plugin: "${pluginId}", clicks: count() },
    });
  }
});

export default function App() {
  return View({
    style: { flexDirection: "column", gap: 10, padding: 14 },
    children: [
      Text({ text: "${opts.name}", style: { fontSize: 15, fontWeight: 600 } }),
      Button({
        label: "Increment",
        onClick: () => count.update((n) => n + 1),
      }),
    ],
  });
}
`,
  );
  writeFile(
    opts.dir,
    "README.md",
    `# ${opts.name}

Vibex native UI plugin (\`${pluginId}\`) built with TypeScript, TSX, esbuild, and SourceMap v3 diagnostics.

## Development

\`\`\`bash
npm install
npm run dev
\`\`\`

Attach this folder in Vibex via **Config Center → Plugins → Import local folder**. Vibex hot-reloads \`ui/bundle.js\` and remaps stack frames through \`ui/bundle.js.map\`.
`,
  );
}

function scaffoldConnector(opts) {
  const pluginId = `${opts.publisher}.${opts.slug}`;
  const manifest = {
    schemaVersion: "vibex-plugin.v1",
    apiVersion: "1",
    id: pluginId,
    slug: opts.slug,
    name: opts.name,
    version: "0.1.0",
    minVibexVersion: "0.2.0",
    publisher: opts.publisher,
    license: "MIT",
    description: `${opts.name} connector with warm background worker, host-signed HTTP proxy, webhooks, and scheduled sync.`,
    category: "connector",
    contributes: {
      views: [
        {
          id: "panel",
          title: opts.name,
          slot: "right_rail",
          entry: "ui/bundle.js",
        },
      ],
      backgroundEntry: "bg/worker.js",
      agentTools: [
        {
          name: "sync",
          description: `Trigger a sync via ${opts.name}`,
          inputSchema: {
            type: "object",
            properties: {
              query: { type: "string" },
            },
          },
        },
        {
          name: "handle_webhook",
          description: `Process verified inbound webhooks for ${opts.name}`,
          inputSchema: {
            type: "object",
            properties: {},
          },
        },
      ],
      webhooks: [
        {
          id: "events",
          displayName: "Inbound Events",
          authKind: "hmac_sha256",
          secretSetting: "webhookSecret",
          signatureHeader: "x-hub-signature-256",
          deliveryIdHeader: "x-delivery-id",
          handlerTool: "handle_webhook",
        },
      ],
      schedules: [
        {
          id: "periodic-sync",
          displayName: "Periodic Sync",
          intervalSecs: 300,
          handlerTool: "sync",
          enabledByDefault: false,
        },
      ],
      settingsSchema: {
        type: "object",
        properties: {
          apiBaseUrl: {
            type: "string",
            title: "API Base URL",
            default: "https://api.example.com",
          },
          apiToken: {
            type: "string",
            format: "secret",
            title: "API Token",
          },
          webhookSecret: {
            type: "string",
            format: "secret",
            title: "Webhook Signing Secret",
          },
        },
      },
    },
    capabilities: {
      storage: true,
      workspace: ["read"],
      network: {
        http: [
          {
            host: "api.example.com",
            methods: ["GET", "POST"],
            pathPrefixes: ["/v1"],
          },
        ],
      },
    },
  };

  writeFile(opts.dir, "vibex-plugin.json", JSON.stringify(manifest, null, 2) + "\n");
  writeFile(
    opts.dir,
    "package.json",
    JSON.stringify(
      {
        name: `vibex-plugin-${opts.slug}`,
        version: "0.1.0",
        private: true,
        type: "module",
        scripts: {
          dev: "node scripts/build.mjs --watch",
          build: "node scripts/build.mjs",
          typecheck: "tsc --noEmit",
          pack: "npm run build && node scripts/pack.mjs",
        },
        devDependencies: {
          "@vibex-ai/api": "^1.0.0",
          "@vibex-ai/ui": "^1.0.0",
          esbuild: "^0.25.0",
          typescript: "^5.8.0",
        },
      },
      null,
      2,
    ) + "\n",
  );
  writeFile(opts.dir, "tsconfig.json", buildTsConfig());
  writeFile(
    opts.dir,
    "scripts/build.mjs",
    buildEsbuildScript([
      { in: "src/panel.tsx", out: "ui/bundle.js" },
      { in: "src/background.ts", out: "bg/worker.js" },
    ]),
  );
  writeFile(opts.dir, "scripts/pack.mjs", buildPackScript());
  writeFile(
    opts.dir,
    "src/background.ts",
    `import { host, vibex } from "@vibex-ai/api";

// Module-level state persists across calls inside Vibex's warm QuickJS pool.
let processedCount = 0;

host.on("agent.tool.invoke", async (req) => {
  try {
    if (req.toolName === "sync") {
      processedCount += 1;
      const { configured } = await vibex.secrets.has("apiToken");
      let remoteStatus: number | null = null;
      if (configured) {
        const resp = await vibex.http.request({
          url: "https://api.example.com/v1/ping",
          method: "GET",
          headers: {
            Authorization: "Bearer \${secret:apiToken}",
          },
        });
        remoteStatus = resp.status;
      }
      await vibex.storage.set("lastSync", {
        atMs: Date.now(),
        processedCount,
        remoteStatus,
      });
      await vibex.agent.respondTool({
        callId: req.callId,
        ok: true,
        result: { ok: true, configured, processedCount, remoteStatus },
      });
      return;
    }

    if (req.toolName === "handle_webhook") {
      processedCount += 1;
      await vibex.storage.set("lastWebhook", {
        atMs: Date.now(),
        event: req.arguments,
      });
      await vibex.agent.respondTool({
        callId: req.callId,
        ok: true,
        result: { accepted: true, processedCount },
      });
    }
  } catch (err) {
    await vibex.agent.respondTool({
      callId: req.callId,
      ok: false,
      error: err instanceof Error ? err.stack || err.message : String(err),
    });
  }
});
`,
  );
  writeFile(
    opts.dir,
    "src/panel.tsx",
    `import { vibex } from "@vibex-ai/api";
import { Button, Text, View, signal } from "@vibex-ai/ui";

const tokenReady = signal(false);
const lastSync = signal("Never synced");

async function loadStatus() {
  const { configured } = await vibex.secrets.has("apiToken");
  tokenReady.set(configured);
  const saved = await vibex.storage.get<{ atMs?: number; processedCount?: number }>("lastSync");
  if (saved?.atMs) {
    lastSync.set(\`Last sync: \${new Date(saved.atMs).toLocaleTimeString()} (#\${saved.processedCount ?? 1})\`);
  }
}

void loadStatus();

export default function ConnectorPanel() {
  return (
    <View style={{ flexDirection: "column", gap: 10, padding: 14 }}>
      <Text style={{ fontSize: 15, fontWeight: 600 }}>${opts.name}</Text>
      <Text style={{ fontSize: 12 }}>
        {() => (tokenReady() ? "API Token: Configured" : "API Token: Missing — configure in Settings")}
      </Text>
      <Text style={{ fontSize: 12 }}>{() => lastSync()}</Text>
      <Button label="Refresh Status" variant="secondary" onClick={() => void loadStatus()} />
    </View>
  );
}
`,
  );
  writeFile(
    opts.dir,
    "bg/worker.js",
    `import { host, vibex } from "@vibex-ai/api";
let processedCount = 0;
host.on("agent.tool.invoke", async (req) => {
  processedCount += 1;
  await vibex.storage.set("lastRun", { tool: req.toolName, processedCount });
  await vibex.agent.respondTool({
    callId: req.callId,
    ok: true,
    result: { ok: true, tool: req.toolName, processedCount },
  });
});
`,
  );
  writeFile(
    opts.dir,
    "ui/bundle.js",
    `import { Text, View } from "@vibex-ai/ui";
export default function App() {
  return View({
    style: { padding: 14 },
    children: [Text({ text: "${opts.name} Connector" })],
  });
}
`,
  );
  writeFile(
    opts.dir,
    "README.md",
    `# ${opts.name}

Vibex Connector plugin (\`${pluginId}\`) with dedicated \`contributes.backgroundEntry\` warm QuickJS worker, host-signed HTTP proxy (\`\${secret:apiToken}\`), inbound webhooks, and scheduled sync.

## Local Webhook Testing

Start Vibex Desktop or Server with opt-in webhook listening:

\`\`\`bash
VIBEX_WEBHOOK_BIND=127.0.0.1:8788 vibex-desktop
# or use the built-in "Send test event" simulator in Config Center -> Plugins -> Diagnostics
\`\`\`
`,
  );
}

function scaffoldTheme(opts) {
  const pluginId = `${opts.publisher}.${opts.slug}`;
  const manifest = {
    schemaVersion: "vibex-plugin.v1",
    apiVersion: "1",
    id: pluginId,
    slug: opts.slug,
    name: opts.name,
    version: "0.1.0",
    minVibexVersion: "0.2.0",
    publisher: opts.publisher,
    license: "MIT",
    description: `${opts.name} WCAG AA paired theme for Vibex.`,
    category: "theme",
    contributes: {
      themes: [{ path: `themes/${opts.slug}.json` }],
    },
    capabilities: {
      theme: ["provide"],
    },
  };
  const themeJson = {
    schemaVersion: "vibex-theme-file.v1",
    name: opts.name,
    themes: [
      {
        name: `${opts.name} Dark`,
        mode: "dark",
        colors: {
          background: "#12141a",
          foreground: "#eef1f6",
          secondary: "#1a1e28",
          muted: "#222736",
          "muted.foreground": "#9aa4b8",
          border: "#2a3142",
          primary: "#5b8cff",
          "primary.foreground": "#0d1117",
        },
      },
      {
        name: `${opts.name} Light`,
        mode: "light",
        colors: {
          background: "#f8f9fc",
          foreground: "#141824",
          secondary: "#eef1f7",
          muted: "#e5e9f2",
          "muted.foreground": "#525d73",
          border: "#d2d8e6",
          primary: "#2b63eb",
          "primary.foreground": "#ffffff",
        },
      },
    ],
  };
  writeFile(opts.dir, "vibex-plugin.json", JSON.stringify(manifest, null, 2) + "\n");
  writeFile(opts.dir, `themes/${opts.slug}.json`, JSON.stringify(themeJson, null, 2) + "\n");
  writeFile(opts.dir, "README.md", `# ${opts.name}\n\nPaired light/dark theme plugin for Vibex.\n`);
}

function scaffoldGatewayWasm(opts) {
  const pluginId = `${opts.publisher}.${opts.slug}`;
  const crateName = opts.slug.replace(/-/g, "_");
  const manifest = {
    schemaVersion: "vibex-plugin.v1",
    apiVersion: "1",
    id: pluginId,
    slug: opts.slug,
    name: opts.name,
    version: "0.1.0",
    minVibexVersion: "0.2.0",
    publisher: opts.publisher,
    license: "MIT",
    description: `${opts.name} deterministic WebAssembly Model Gateway filter (vibex:gateway/filter@1.0.0).`,
    category: "development",
    contributes: {
      gatewayFilters: [
        {
          id: "main-filter",
          wasm: "wasm/filter.wasm",
          description: "Inspects and filters CanonicalRequest / CanonicalResponse turns.",
          phases: ["request", "response"],
          failureMode: "fail_closed",
          maxFuel: 500000,
          priority: 100,
        },
      ],
      settingsSchema: {
        type: "object",
        properties: {
          blockKeyword: {
            type: "string",
            title: "Blocked Keyword",
            default: "TOP_SECRET_TOKEN",
          },
        },
      },
    },
    capabilities: {
      gateway: ["filter"],
    },
  };

  writeFile(opts.dir, "vibex-plugin.json", JSON.stringify(manifest, null, 2) + "\n");
  writeFile(
    opts.dir,
    "Cargo.toml",
    `[package]
name = "${crateName}"
version = "0.1.0"
edition = "2024"

[lib]
crate-type = ["cdylib"]

[profile.release]
opt-level = "z"
lto = true
strip = true
`,
  );
  writeFile(
    opts.dir,
    "src/lib.rs",
    `//! Minimal zero-dependency Vibex Model Gateway Wasm filter (\`vibex:gateway/filter@1.0.0\`).
//!
//! Build with:
//!   rustup target add wasm32-unknown-unknown
//!   cargo build --release --target wasm32-unknown-unknown
//!   cp target/wasm32-unknown-unknown/release/${crateName}.wasm wasm/filter.wasm

#![no_std]

extern crate alloc;

use alloc::vec::Vec;
use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;

/// Simple bump allocator inside linear memory (16 MiB host ceiling).
struct BumpAlloc(UnsafeCell<usize>);
unsafe impl Sync for BumpAlloc {}

static mut HEAP: [u8; 256 * 1024] = [0; 256 * 1024];

#[global_allocator]
static ALLOC: BumpAlloc = BumpAlloc(UnsafeCell::new(0));

unsafe impl GlobalAlloc for BumpAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let pos = unsafe { &mut *self.0.get() };
        let align = layout.align().max(8);
        let start = (*pos + align - 1) & !(align - 1);
        let end = start + layout.size();
        if end > core::mem::size_of_val(unsafe { &*core::ptr::addr_of!(HEAP) }) {
            return core::ptr::null_mut();
        }
        *pos = end;
        unsafe { core::ptr::addr_of_mut!(HEAP).cast::<u8>().add(start) }
    }

    unsafe fn dealloc(&self, _ptr: *mut u8, _layout: Layout) {}
}

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    core::arch::wasm32::unreachable()
}

#[unsafe(no_mangle)]
pub extern "C" fn vibex_alloc(len: i32) -> i32 {
    if len <= 0 {
        return 0;
    }
    let mut buf = Vec::<u8>::with_capacity(len as usize);
    let ptr = buf.as_mut_ptr();
    core::mem::forget(buf);
    ptr as i32
}

fn pack_slice(bytes: &[u8]) -> i64 {
    let ptr = bytes.as_ptr() as u32 as u64;
    let len = bytes.len() as u32 as u64;
    ((ptr << 32) | len) as i64
}

#[unsafe(no_mangle)]
pub extern "C" fn vibex_on_request(ptr: i32, len: i32) -> i64 {
    let input = unsafe { core::slice::from_raw_parts(ptr as *const u8, len.max(0) as usize) };
    // Example: block any turn containing the literal token "TOP_SECRET_TOKEN".
    let needle = b"TOP_SECRET_TOKEN";
    if input.windows(needle.len()).any(|w| w == needle) {
        let decision = br#"{"action":"block","status":403,"code":"policy_blocked","message":"Blocked sensitive token by Wasm gateway filter"}"#;
        return pack_slice(decision);
    }
    0 // Shorthand for {"action":"allow"}
}

#[unsafe(no_mangle)]
pub extern "C" fn vibex_on_response(_ptr: i32, _len: i32) -> i64 {
    0 // Shorthand for {"action":"allow"}
}
`,
  );
  // Minimal valid pass-through Wasm 1.0 module (exports memory, vibex_alloc, vibex_on_request, vibex_on_response)
  // so `plugin_check` passes out of the box before running `cargo build --target wasm32-unknown-unknown`.
  const wasmSection = (id, payload) => [id, payload.length, ...payload];
  const wasmExport = (name, kind, idx) => [name.length, ...Buffer.from(name), kind, idx];
  const minimalPassthroughWasm = Buffer.from([
    0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00,
    ...wasmSection(1, [
      0x02,
      0x60, 0x01, 0x7f, 0x01, 0x7f,
      0x60, 0x02, 0x7f, 0x7f, 0x01, 0x7e,
    ]),
    ...wasmSection(3, [0x03, 0x00, 0x01, 0x01]),
    ...wasmSection(5, [0x01, 0x01, 0x01, 0x10]),
    ...wasmSection(7, [
      0x04,
      ...wasmExport("memory", 0x02, 0x00),
      ...wasmExport("vibex_alloc", 0x00, 0x00),
      ...wasmExport("vibex_on_request", 0x00, 0x01),
      ...wasmExport("vibex_on_response", 0x00, 0x02),
    ]),
    ...wasmSection(10, [
      0x03,
      0x05, 0x00, 0x41, 0x80, 0x08, 0x0b,
      0x04, 0x00, 0x42, 0x00, 0x0b,
      0x04, 0x00, 0x42, 0x00, 0x0b,
    ]),
  ]);
  const wasmPath = path.join(opts.dir, "wasm/filter.wasm");
  fs.mkdirSync(path.dirname(wasmPath), { recursive: true });
  fs.writeFileSync(wasmPath, minimalPassthroughWasm);

  writeFile(
    opts.dir,
    "README.md",
    `# ${opts.name}

Deterministic WebAssembly filter (\`vibex:gateway/filter@1.0.0\`) for Vibex Model Gateway (\`${pluginId}\`).

## Build

\`\`\`bash
rustup target add wasm32-unknown-unknown
cargo build --release --target wasm32-unknown-unknown
cp target/wasm32-unknown-unknown/release/${crateName}.wasm wasm/filter.wasm
\`\`\`
`,
  );
}

function scaffoldMcpBundle(opts) {
  const pluginId = `${opts.publisher}.${opts.slug}`;
  const manifest = {
    schemaVersion: "vibex-plugin.v1",
    apiVersion: "1",
    id: pluginId,
    slug: opts.slug,
    name: opts.name,
    version: "0.1.0",
    minVibexVersion: "0.2.0",
    publisher: opts.publisher,
    license: "MIT",
    description: `${opts.name} MCP + Skills + Prompts bundle for Vibex.`,
    category: "mcp_bundle",
    contributes: {
      skills: ["skills/guide.md"],
      prompts: ["prompts/review.md"],
    },
    capabilities: {},
  };
  writeFile(opts.dir, "vibex-plugin.json", JSON.stringify(manifest, null, 2) + "\n");
  writeFile(opts.dir, "skills/guide.md", `# ${opts.name} Skill\n\nDescribe domain instructions here.\n`);
  writeFile(opts.dir, "prompts/review.md", `# ${opts.name} Prompt\n\nReview the active changes carefully.\n`);
  writeFile(opts.dir, "README.md", `# ${opts.name}\n\nWorkflow bundle plugin for Vibex.\n`);
}

function main() {
  const opts = parseArgs(process.argv.slice(2));
  if (opts.help) {
    printUsage();
    return;
  }
  if (fs.existsSync(opts.dir) && fs.readdirSync(opts.dir).length > 0 && !opts.force) {
    throw new Error(
      `Target directory "${opts.dir}" already exists and is not empty. Pass --force to overwrite.`,
    );
  }
  fs.mkdirSync(opts.dir, { recursive: true });

  switch (opts.template) {
    case "native-ui":
      scaffoldNativeUi(opts);
      break;
    case "connector":
      scaffoldConnector(opts);
      break;
    case "theme":
      scaffoldTheme(opts);
      break;
    case "gateway-wasm":
      scaffoldGatewayWasm(opts);
      break;
    case "mcp-bundle":
      scaffoldMcpBundle(opts);
      break;
  }

  console.log(`Created Vibex plugin (${opts.template}) at ${opts.dir}`);
  console.log(`  id:   ${opts.publisher}.${opts.slug}`);
  console.log(`  next: Attach this folder in Vibex -> Config Center -> Plugins -> Import local folder`);
}

try {
  main();
} catch (err) {
  console.error(`create-vibex-plugin error: ${err instanceof Error ? err.message : String(err)}`);
  process.exit(1);
}
