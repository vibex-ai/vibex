// Fast static UI & test-hygiene guard for the GPUI desktop workbench.
//
// Enforces four desktop UI invariants without compiling `vibex-desktop`:
//   1. No `IconName::Delete` in production desktop or UI crate code (use
//      `icons/vibex/trash-2.svg`, per `docs/specs/surfaces/desktop-styling-themes.md`).
//   2. No trailing ellipses (`…` or `...`) on button or menu command labels
//      (Vibex override in `.agents/skills/gpui-kit-design-guides/SKILL.md`).
//   3. No unapproved raw color constructors (`rgb(...)`, `rgba(...)`,
//      `hsla(...)`) in `apps/desktop/src` production code outside the audited
//      raster/palette/shadow allowlist.
//   4. Strict ratchet ceiling on `app_source()` substring-scraping calls in
//      `apps/desktop/src` so UI layout refactors are never locked down by new
//      source-text assertions.

import { existsSync, readdirSync, readFileSync } from "node:fs";
import { dirname, join, relative, resolve, sep } from "node:path";
import console from "node:console";
import process from "node:process";
import { fileURLToPath, pathToFileURL } from "node:url";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");

// Audited non-test files allowed to construct low-level `rgb`/`rgba`/`hsla`
// values (theme token bridge, game raster palettes, avatar luminance math,
// inline-code tint math, and neutral shadow alpha inks). Counts are upper
// bounds: reducing usage is always welcome, adding new raw colors is rejected.
export const AUDITED_RAW_COLOR_BUDGETS = new Map([
  ["apps/desktop/src/arena/palette.rs", 38],
  ["apps/desktop/src/arena/clock.rs", 8],
  ["apps/desktop/src/arena/mod.rs", 4],
  ["apps/desktop/src/inline_tokens.rs", 6],
  ["apps/desktop/src/usage_hover.rs", 6],
  ["apps/desktop/src/markdown.rs", 4],
  ["apps/desktop/src/app/new_session_render.rs", 3],
  ["apps/desktop/src/selection_menu.rs", 2],
  ["apps/desktop/src/theme.rs", 2],
  ["apps/desktop/src/assets.rs", 1],
  ["apps/desktop/src/bot_wiring.rs", 1]
]);

// Frozen ratchet ceilings for `app_source()` calls per file. Counts may shrink
// as fragile source-string assertions are replaced by behavioral GPUI tests or
// static lint rules, but must never grow or spread to new files.
export const APP_SOURCE_RATCHET_CEILINGS = new Map([
  ["apps/desktop/src/app/tests/runtime_and_sidebar.rs", 129],
  ["apps/desktop/src/app/tests/scheduling_and_pacing.rs", 101],
  ["apps/desktop/src/app/tests/settings_and_helper_ai.rs", 98],
  ["apps/desktop/src/app/tests/chip_and_draft.rs", 56],
  ["apps/desktop/src/app/tests/route_picker.rs", 23],
  ["apps/desktop/src/app/tests/file_ops_and_preview.rs", 14],
  ["apps/desktop/src/team_tests.rs", 5],
  ["apps/desktop/src/message_schedule_tests.rs", 5],
  ["apps/desktop/src/composer_rephrase.rs", 3],
  ["apps/desktop/src/timeline_activity_tests.rs", 2],
  ["apps/desktop/src/gpui_ext/mod.rs", 2],
  ["apps/desktop/src/bot_wiring.rs", 2],
  ["apps/desktop/src/skeleton.rs", 1],
  ["apps/desktop/src/remote_read_pacing_tests.rs", 1],
  ["apps/desktop/src/assets.rs", 1],
  ["apps/desktop/src/app/source_test_support.rs", 1]
]);

const DELETE_ICON_RE = /\bIconName::Delete\b/g;
const RAW_COLOR_RE = /\b(?:rgb|rgba|hsla)\s*\(/g;
const APP_SOURCE_CALL_RE = /\bapp_source\s*\(\s*\)/g;
const COMMAND_ELLIPSIS_RE =
  /(?:\.label|PopupMenuItem::new)\(\s*(?:locale::text\(\s*"(?:[^"\\]|\\.)*?(?:\.\.\.|…)"\s*,|"(?:[^"\\]|\\.)*?(?:\.\.\.|…)")/gs;

function collectRustFiles(baseDir, out = []) {
  if (!existsSync(baseDir)) return out;
  for (const entry of readdirSync(baseDir, { withFileTypes: true })) {
    if (entry.name === "target" || entry.name === ".git") continue;
    const full = join(baseDir, entry.name);
    if (entry.isDirectory()) {
      collectRustFiles(full, out);
    } else if (entry.isFile() && entry.name.endsWith(".rs")) {
      out.push(full);
    }
  }
  return out;
}

function isDedicatedTestFile(relPath) {
  const base = relPath.split("/").pop() ?? "";
  return (
    relPath.includes("/tests/") ||
    base === "tests.rs" ||
    base.endsWith("_tests.rs") ||
    base.endsWith("_test.rs") ||
    base === "source_test_support.rs" ||
    base === "test_support.rs"
  );
}

export function splitProductionPrefix(sourceText) {
  const lines = sourceText.split(/\r?\n/u);
  for (let index = 0; index < lines.length; index += 1) {
    if (lines[index].trim().startsWith("#[cfg(test)]")) {
      return lines.slice(0, index).join("\n");
    }
  }
  return sourceText;
}

function lineNumberAt(text, offset) {
  let line = 1;
  for (let i = 0; i < offset && i < text.length; i += 1) {
    if (text.charCodeAt(i) === 10) line += 1;
  }
  return line;
}

export function auditDesktopUiFiles(fileMap) {
  const errors = [];

  for (const [relPath, fullSource] of fileMap.entries()) {
    const isDesktop = relPath.startsWith("apps/desktop/src/");
    const testFile = isDedicatedTestFile(relPath);
    const prodSource = testFile ? "" : splitProductionPrefix(fullSource);

    if (prodSource) {
      for (const match of prodSource.matchAll(DELETE_ICON_RE)) {
        const line = lineNumberAt(prodSource, match.index ?? 0);
        errors.push(
          `${relPath}:${line}: forbidden IconName::Delete (use icons/vibex/trash-2.svg instead)`
        );
      }

      for (const match of prodSource.matchAll(COMMAND_ELLIPSIS_RE)) {
        const line = lineNumberAt(prodSource, match.index ?? 0);
        const preview = match[0].replace(/\s+/gu, " ").slice(0, 90);
        errors.push(
          `${relPath}:${line}: forbidden trailing ellipsis on command/menu label (${preview})`
        );
      }

      if (isDesktop) {
        const colorMatches = [...prodSource.matchAll(RAW_COLOR_RE)];
        const budget = AUDITED_RAW_COLOR_BUDGETS.get(relPath) ?? 0;
        if (colorMatches.length > budget) {
          const firstLine = lineNumberAt(prodSource, colorMatches[budget]?.index ?? 0);
          errors.push(
            `${relPath}:${firstLine}: ${colorMatches.length} raw rgb/rgba/hsla call(s) exceed audited budget of ${budget} (resolve semantic tokens via cx.theme() or tokens.json)`
          );
        }
      }
    }

    if (isDesktop) {
      const appSourceCalls = [...fullSource.matchAll(APP_SOURCE_CALL_RE)].length;
      const ceiling = APP_SOURCE_RATCHET_CEILINGS.get(relPath) ?? 0;
      if (appSourceCalls > ceiling) {
        errors.push(
          `${relPath}: ${appSourceCalls} app_source() call(s) exceed ratchet ceiling of ${ceiling} (write behavioral GPUI tests or static lint checks instead of source-string assertions)`
        );
      }
    }
  }

  return errors;
}

export function runDesktopUiLint({ root = ROOT } = {}) {
  const files = [];
  collectRustFiles(join(root, "apps/desktop/src"), files);
  const cratesDir = join(root, "crates");
  if (existsSync(cratesDir)) {
    for (const entry of readdirSync(cratesDir, { withFileTypes: true })) {
      if (entry.isDirectory() && entry.name.endsWith("-ui")) {
        collectRustFiles(join(cratesDir, entry.name, "src"), files);
      }
    }
  }
  files.sort();

  const fileMap = new Map();
  for (const fullPath of files) {
    const relPath = relative(root, fullPath).split(sep).join("/");
    fileMap.set(relPath, readFileSync(fullPath, "utf8"));
  }

  const errors = auditDesktopUiFiles(fileMap);
  return {
    ok: errors.length === 0,
    checkedFileCount: fileMap.size,
    errors,
    summary:
      errors.length === 0
        ? `Desktop UI static guard passed (${fileMap.size} Rust UI files audited)`
        : `${errors.length} desktop UI lint violation(s)`
  };
}

function runSelfTest() {
  const cases = [
    [
      "IconName::Delete in production code",
      new Map([
        [
          "apps/desktop/src/sample.rs",
          'fn view() { Button::new("del").icon(IconName::Delete); }\n'
        ]
      ]),
      true
    ],
    [
      "IconName::Delete inside #[cfg(test)] block is ignored",
      new Map([
        [
          "apps/desktop/src/sample.rs",
          'fn view() {}\n#[cfg(test)]\nmod tests { const X: &str = "IconName::Delete"; }\n'
        ]
      ]),
      false
    ],
    [
      "trailing ellipsis on PopupMenuItem label",
      new Map([
        [
          "apps/desktop/src/sample.rs",
          'fn menu() { PopupMenuItem::new(locale::text("Open…", "打开…", "開啟…")); }\n'
        ]
      ]),
      true
    ],
    [
      "unapproved raw rgb() literal in desktop UI",
      new Map([["apps/desktop/src/sample.rs", "fn paint() { let _ = rgb(0xff0000); }\n"]]),
      true
    ],
    [
      "new app_source() call in unapproved test file",
      new Map([
        [
          "apps/desktop/src/new_feature_tests.rs",
          "#[test]\nfn locks_markup() { let s = crate::app::app_source(); assert!(!s.is_empty()); }\n"
        ]
      ]),
      true
    ]
  ];

  for (const [label, fileMap, shouldFail] of cases) {
    const errors = auditDesktopUiFiles(fileMap);
    if (shouldFail && errors.length === 0) {
      throw new Error(`desktop UI lint self-test accepted invalid case: ${label}`);
    }
    if (!shouldFail && errors.length > 0) {
      throw new Error(
        `desktop UI lint self-test rejected valid case (${label}): ${errors.join("; ")}`
      );
    }
  }
  console.log("Desktop UI static guard self-test passed");
}

function isMainModule() {
  return Boolean(process.argv[1]) && pathToFileURL(resolve(process.argv[1])).href === import.meta.url;
}

if (isMainModule()) {
  if (process.argv.includes("--self-test")) {
    runSelfTest();
  } else {
    const result = runDesktopUiLint();
    if (!result.ok) {
      for (const err of result.errors) {
        console.error(`  - ${err}`);
      }
      console.error(result.summary);
      process.exit(1);
    }
    console.log(result.summary);
  }
}
