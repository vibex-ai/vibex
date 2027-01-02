// Fast static UI & test-hygiene guard for the GPUI desktop workbench.
//
// Enforces five desktop UI invariants without compiling `vibex-desktop`:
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
//   5. No new direct `.activate_window()` / `.remove_window()` calls outside
//      the audited allowlist in desktop/UI production code (route through
//      `crate::gpui_ext::defer_window_activation` / `defer_window_removal` to
//      prevent GPUI entity double-lease panics).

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

// Audited non-test files allowed to call `.activate_window()` or
// `.remove_window()` directly: the shared `gpui_ext` deferral helpers,
// already-deferred lifecycle paths with stale-handle recovery or closing
// guards, `SystemTray` global handlers outside `VibexWorkbench`, and
// self-window Escape/titlebar close handlers. Counts are strict upper bounds:
// route any new window activation or removal through
// `crate::gpui_ext::defer_window_activation` / `defer_window_removal`.
export const AUDITED_WINDOW_LIFECYCLE_BUDGETS = new Map([
  ["apps/desktop/src/system_tray.rs", 7],
  ["apps/desktop/src/session_popout.rs", 6],
  ["apps/desktop/src/gpui_ext/mod.rs", 2],
  ["apps/desktop/src/app/composer_actions.rs", 2],
  ["apps/desktop/src/app/workbench_init.rs", 1],
  ["apps/desktop/src/plugin_slots.rs", 1],
  ["apps/desktop/src/app/helpers_layout_composer.rs", 1]
]);

const DELETE_ICON_RE = /\bIconName::Delete\b/g;
const RAW_COLOR_RE = /\b(?:rgb|rgba|hsla)\s*\(/g;
const APP_SOURCE_CALL_RE = /\bapp_source\s*\(\s*\)/g;
const DIRECT_WINDOW_LIFECYCLE_RE = /\.\s*(?:activate_window|remove_window)\s*\(\s*\)/g;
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

function isRustIdentChar(ch) {
  return Boolean(ch) && /[A-Za-z0-9_]/u.test(ch);
}

// Replaces Rust comments and string/char literals with spaces while preserving
// newlines so regex checks keep exact 1-based line numbers and ignore prose.
export function stripRustCommentsAndStrings(sourceText) {
  const out = [];
  const len = sourceText.length;
  let i = 0;

  while (i < len) {
    const ch = sourceText[i];
    const next = sourceText[i + 1];

    // Line comment
    if (ch === "/" && next === "/") {
      while (i < len && sourceText[i] !== "\n") {
        out.push(" ");
        i += 1;
      }
      continue;
    }

    // Nested block comment
    if (ch === "/" && next === "*") {
      let depth = 1;
      out.push(" ", " ");
      i += 2;
      while (i < len && depth > 0) {
        if (sourceText[i] === "/" && sourceText[i + 1] === "*") {
          depth += 1;
          out.push(" ", " ");
          i += 2;
        } else if (sourceText[i] === "*" && sourceText[i + 1] === "/") {
          depth -= 1;
          out.push(" ", " ");
          i += 2;
        } else {
          out.push(sourceText[i] === "\n" ? "\n" : " ");
          i += 1;
        }
      }
      continue;
    }

    // Raw string literal: r"...", r#"..."#, br#"..."#, cr#"..."#
    if (
      (ch === "r" && !isRustIdentChar(sourceText[i - 1])) ||
      ((ch === "b" || ch === "c") && next === "r" && !isRustIdentChar(sourceText[i - 1]))
    ) {
      let j = ch === "r" ? i + 1 : i + 2;
      let hashes = 0;
      while (j < len && sourceText[j] === "#") {
        hashes += 1;
        j += 1;
      }
      if (sourceText[j] === '"') {
        while (i <= j) {
          out.push(" ");
          i += 1;
        }
        while (i < len) {
          if (sourceText[i] === '"') {
            let match = true;
            for (let h = 0; h < hashes; h += 1) {
              if (sourceText[i + 1 + h] !== "#") {
                match = false;
                break;
              }
            }
            if (match) {
              for (let k = 0; k <= hashes; k += 1) {
                out.push(" ");
                i += 1;
              }
              break;
            }
          }
          out.push(sourceText[i] === "\n" ? "\n" : " ");
          i += 1;
        }
        continue;
      }
    }

    // Normal string literal (including b"..." / c"...")
    if (ch === '"') {
      out.push(" ");
      i += 1;
      while (i < len) {
        if (sourceText[i] === "\\") {
          out.push(" ");
          i += 1;
          if (i < len) {
            out.push(sourceText[i] === "\n" ? "\n" : " ");
            i += 1;
          }
          continue;
        }
        if (sourceText[i] === '"') {
          out.push(" ");
          i += 1;
          break;
        }
        out.push(sourceText[i] === "\n" ? "\n" : " ");
        i += 1;
      }
      continue;
    }

    // Char literal (distinguished from Rust lifetimes like `'a` / `'static`)
    if (ch === "'") {
      if (next === "\\") {
        let j = i + 2;
        while (j < len && sourceText[j] !== "'" && sourceText[j] !== "\n" && j - i <= 12) {
          j += 1;
        }
        if (sourceText[j] === "'") {
          while (i <= j) {
            out.push(" ");
            i += 1;
          }
          continue;
        }
      } else if (next && next !== "'" && next !== "\n" && sourceText[i + 2] === "'") {
        out.push(" ", " ", " ");
        i += 3;
        continue;
      }
    }

    out.push(ch);
    i += 1;
  }

  return out.join("");
}

function skipWhitespaceAndAttributes(code, start) {
  const len = code.length;
  let i = start;
  while (i < len) {
    while (i < len && /\s/u.test(code[i])) i += 1;
    if (code[i] === "#" && code[i + 1] === "[") {
      let depth = 1;
      i += 2;
      while (i < len && depth > 0) {
        if (code[i] === "[") depth += 1;
        else if (code[i] === "]") depth -= 1;
        i += 1;
      }
      continue;
    }
    break;
  }
  return i;
}

function blankRangePreservingLines(chars, start, end) {
  for (let i = start; i < end && i < chars.length; i += 1) {
    if (chars[i] !== "\n") chars[i] = " ";
  }
}

function scanBalancedBraces(code, openBraceIdx) {
  const len = code.length;
  let depth = 0;
  let i = openBraceIdx;
  while (i < len) {
    if (code[i] === "{") depth += 1;
    else if (code[i] === "}") {
      depth -= 1;
      if (depth === 0) return i + 1;
    }
    i += 1;
  }
  return len;
}

const CFG_TEST_ATTR_RE = /#\s*\[\s*cfg\s*\(\s*test\s*\)\s*\]/gu;
const CFG_TEST_ITEM_KEYWORDS = new Set([
  "async",
  "const",
  "enum",
  "extern",
  "fn",
  "for",
  "if",
  "impl",
  "let",
  "loop",
  "macro_rules",
  "match",
  "mod",
  "pub",
  "return",
  "static",
  "struct",
  "trait",
  "type",
  "unsafe",
  "use",
  "while"
]);

// Strips every `#[cfg(test)]`-gated item, block, statement, or struct field
// from comment/string-stripped Rust code while preserving line numbers and
// keeping production code that appears after inline `#[cfg(test)]` helpers.
export function stripCfgTestItems(strippedCode) {
  const chars = [...strippedCode];
  const len = strippedCode.length;
  CFG_TEST_ATTR_RE.lastIndex = 0;
  let cursor = 0;

  while (cursor < len) {
    CFG_TEST_ATTR_RE.lastIndex = cursor;
    const match = CFG_TEST_ATTR_RE.exec(strippedCode);
    if (!match) break;

    const attrStart = match.index;
    const attrEnd = attrStart + match[0].length;
    const bodyStart = skipWhitespaceAndAttributes(strippedCode, attrEnd);
    let end = bodyStart;

    if (bodyStart < len) {
      if (strippedCode[bodyStart] === "{") {
        end = scanBalancedBraces(strippedCode, bodyStart);
      } else {
        let wordEnd = bodyStart;
        while (wordEnd < len && isRustIdentChar(strippedCode[wordEnd])) {
          wordEnd += 1;
        }
        const firstWord = strippedCode.slice(bodyStart, wordEnd);
        if (CFG_TEST_ITEM_KEYWORDS.has(firstWord)) {
          let parenDepth = 0;
          let bracketDepth = 0;
          let i = bodyStart;
          while (i < len) {
            const ch = strippedCode[i];
            if (ch === "(") parenDepth += 1;
            else if (ch === ")") parenDepth = Math.max(0, parenDepth - 1);
            else if (ch === "[") bracketDepth += 1;
            else if (ch === "]") bracketDepth = Math.max(0, bracketDepth - 1);
            else if (parenDepth === 0 && bracketDepth === 0) {
              if (ch === ";") {
                end = i + 1;
                break;
              }
              if (ch === "{") {
                end = scanBalancedBraces(strippedCode, i);
                break;
              }
            }
            i += 1;
          }
          if (i >= len) end = len;
        } else {
          let parenDepth = 0;
          let bracketDepth = 0;
          let braceDepth = 0;
          let i = bodyStart;
          while (i < len) {
            const ch = strippedCode[i];
            if (ch === "(") parenDepth += 1;
            else if (ch === ")") {
              if (parenDepth === 0) {
                end = i;
                break;
              }
              parenDepth -= 1;
            } else if (ch === "[") bracketDepth += 1;
            else if (ch === "]") {
              if (bracketDepth === 0) {
                end = i;
                break;
              }
              bracketDepth -= 1;
            } else if (ch === "{") braceDepth += 1;
            else if (ch === "}") {
              if (braceDepth === 0) {
                end = i;
                break;
              }
              braceDepth -= 1;
            } else if (
              parenDepth === 0 &&
              bracketDepth === 0 &&
              braceDepth === 0 &&
              (ch === "," || ch === ";")
            ) {
              end = i + 1;
              break;
            }
            i += 1;
          }
          if (i >= len) end = len;
        }
      }
    }

    blankRangePreservingLines(chars, attrStart, end);
    cursor = Math.max(end, attrEnd);
  }

  return chars.join("");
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

    if (
      !testFile &&
      (fullSource.includes("activate_window") || fullSource.includes("remove_window"))
    ) {
      const prodCode = stripCfgTestItems(stripRustCommentsAndStrings(fullSource));
      const lifecycleMatches = [...prodCode.matchAll(DIRECT_WINDOW_LIFECYCLE_RE)];
      const lifecycleBudget = AUDITED_WINDOW_LIFECYCLE_BUDGETS.get(relPath) ?? 0;
      if (lifecycleMatches.length > lifecycleBudget) {
        const firstLine = lineNumberAt(prodCode, lifecycleMatches[lifecycleBudget]?.index ?? 0);
        errors.push(
          `${relPath}:${firstLine}: ${lifecycleMatches.length} direct .activate_window()/.remove_window() call(s) exceed audited budget of ${lifecycleBudget} (use crate::gpui_ext::defer_window_activation / defer_window_removal to avoid GPUI re-entrancy panics; see docs/specs/surfaces/desktop-components.md#entity-update-reentrancy)`
        );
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
    ],
    [
      "unapproved direct activate_window() in desktop production code",
      new Map([
        [
          "apps/desktop/src/sample.rs",
          "fn raise(window: &mut Window) { window.activate_window(); }\n"
        ]
      ]),
      true
    ],
    [
      "unapproved multi-line remove_window() in shared UI crate",
      new Map([
        [
          "crates/vibex-settings-ui/src/sample.rs",
          "fn close(window: &mut Window) {\n    window\n        .remove_window();\n}\n"
        ]
      ]),
      true
    ],
    [
      "direct window lifecycle calls in comments, strings, or #[cfg(test)] are ignored",
      new Map([
        [
          "apps/desktop/src/sample.rs",
          [
            "// Never call window.activate_window() inline.",
            "/* Or window.remove_window() /* nested */ inline. */",
            'const DOC: &str = "window.activate_window() and window.remove_window()";',
            'const RAW: &str = r#"window.remove_window()"#;',
            "fn ok<'a>(_: &'a str) -> char { '\"' }",
            "#[cfg(test)]",
            "mod tests { fn t(w: &mut Window) { w.activate_window(); w.remove_window(); } }"
          ].join("\n")
        ]
      ]),
      false
    ],
    [
      "audited window lifecycle file within budget passes",
      new Map([
        [
          "apps/desktop/src/app/workbench_init.rs",
          "fn reopen(handle: AnyWindowHandle, cx: &mut App) { let _ = handle.update(cx, |_, w, _| w.activate_window()); }\n"
        ]
      ]),
      false
    ],
    [
      "audited window lifecycle file exceeding budget fails",
      new Map([
        [
          "apps/desktop/src/app/workbench_init.rs",
          "fn reopen(w: &mut Window) { w.activate_window(); w.remove_window(); }\n"
        ]
      ]),
      true
    ],
    [
      "production remove_window() after an inline #[cfg(test)] helper is still caught",
      new Map([
        [
          "apps/desktop/src/sample.rs",
          [
            "struct S {",
            "    #[cfg(test)]",
            "    count: usize,",
            "}",
            "#[cfg(test)]",
            "fn helper(w: &mut Window) { w.remove_window(); }",
            "fn prod_close(w: &mut Window) { w.remove_window(); }"
          ].join("\n")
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
