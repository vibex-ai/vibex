#!/usr/bin/env node
// Self-test for scripts/release-notes.mjs.
//
// Pins the markdown release-notes checks, the bundled What's New JSON schema
// and copy limits, and the non-overwriting scaffold behavior so malformed or
// unfinished release metadata cannot reach a release build.
//
// Usage: node scripts/release-notes.test.mjs

import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import {
  checkNotes,
  checkWhatsNew,
  isNightlyVersion,
  renderWhatsNewTemplate,
  scaffoldReleaseFiles
} from "./release-notes.mjs";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");

// --- Markdown release notes checks ---

const VALID_NOTES = [
  "# Vibex v0.2.2 Release Notes",
  "",
  "- Released: 2026-12-29",
  "",
  "## English",
  "",
  "- Added concise post-update highlights.",
  "",
  "## 中文",
  "",
  "- 新增更新后亮点提示。",
  ""
].join("\n");

assert.deepEqual(checkNotes(VALID_NOTES), [], "valid bilingual release notes should pass");

const COMMENT_ONLY_NOTES = [
  "# Vibex v0.2.2 Release Notes",
  "",
  "## English",
  "",
  "<!<!--nested-->--outer-->",
  "",
  "## 中文",
  "",
  "<!-- draft -->",
  ""
].join("\n");
assert.equal(checkNotes(COMMENT_ONLY_NOTES).length, 2, "comment-only sections must be rejected");
assert.ok(
  checkNotes("## English\n\nHello\n").some((msg) => msg.includes("heading")),
  "missing top heading must be rejected"
);

// --- Nightly version detection ---

assert.equal(isNightlyVersion("0.2.1"), false);
assert.equal(isNightlyVersion("0.2.1-rc.1"), false);
assert.equal(isNightlyVersion("0.2.1-preview.2"), false);
assert.equal(isNightlyVersion("0.2.1-nightly.1.20261229"), true);
assert.equal(isNightlyVersion("0.2.1-nightly"), true);

// --- Bundled real catalog fixture ---

const realSummaryPath = resolve(ROOT, "crates", "vibex-ui", "whats-new", "0.2.1.json");
assert.deepEqual(
  checkWhatsNew(readFileSync(realSummaryPath, "utf8"), "0.2.1", {
    whatsNewDir: dirname(realSummaryPath)
  }),
  [],
  "bundled crates/vibex-ui/whats-new/0.2.1.json must pass checkWhatsNew"
);

// --- Valid What's New fixtures ---

function makeValidEntry(overrides = {}) {
  return {
    schema: 1,
    version: "0.2.2",
    presentation: "modal",
    items: [
      {
        id: "faster-reconnect",
        kind: "highlight",
        surfaces: ["desktop", "mobile"],
        title: {
          en: "Faster remote reconnects",
          "zh-CN": "远程主机重连更流畅",
          "zh-TW": "遠端主機重連更流暢"
        },
        summary: {
          en: "Switching hosts and waking from sleep now resumes active timelines immediately.",
          "zh-CN": "切换主机或设备唤醒后可立即恢复当前会话时间线。"
        },
        action: {
          kind: "open_settings_section",
          section: "appearance",
          label: {
            en: "Appearance",
            "zh-CN": "去调整"
          }
        },
        requiresHostMinVersion: "0.2.2",
        skipIfFeatureActive: "remote_fast_reconnect"
      }
    ],
    ...overrides
  };
}

assert.deepEqual(checkWhatsNew(JSON.stringify(makeValidEntry()), "0.2.2"), []);
assert.deepEqual(
  checkWhatsNew(JSON.stringify(makeValidEntry({ presentation: "subtle" })), "0.2.2"),
  []
);
assert.deepEqual(
  checkWhatsNew(JSON.stringify({ schema: 1, version: "0.2.2", presentation: "silent", items: [] }), "0.2.2"),
  [],
  "empty items with presentation silent must pass"
);

// --- Unfinished scaffold must fail validation ---

const scaffoldIssues = checkWhatsNew(renderWhatsNewTemplate("0.2.2"), "0.2.2");
assert.ok(
  scaffoldIssues.some((msg) => msg.includes("placeholder")),
  "unfinished scaffold template must be rejected by checkWhatsNew"
);

// --- Top-level validation failures ---

assert.ok(checkWhatsNew("{bad json", "0.2.2")[0].includes("invalid JSON"));
assert.ok(checkWhatsNew("[]", "0.2.2")[0].includes("JSON object"));
assert.ok(
  checkWhatsNew(JSON.stringify(makeValidEntry({ schema: 2 })), "0.2.2").some((msg) =>
    msg.includes("unsupported schema")
  )
);
assert.ok(
  checkWhatsNew(JSON.stringify(makeValidEntry({ version: "0.2.3" })), "0.2.2").some((msg) =>
    msg.includes("does not match expected")
  )
);
assert.ok(
  checkWhatsNew(JSON.stringify(makeValidEntry({ version: "0.2.2+build.1" })), "0.2.2+build.1").some((msg) =>
    msg.includes("without build metadata")
  )
);
assert.ok(
  checkWhatsNew(JSON.stringify(makeValidEntry({ version: "01.2.2" })), "01.2.2").some((msg) =>
    msg.includes("trimmed SemVer")
  )
);
assert.ok(
  checkWhatsNew(JSON.stringify(makeValidEntry({ presentation: "banner" })), "0.2.2").some((msg) =>
    msg.includes("presentation")
  )
);
assert.ok(
  checkWhatsNew(JSON.stringify({ schema: 1, version: "0.2.2", presentation: "modal", items: [] }), "0.2.2").some(
    (msg) => msg.includes("must set presentation to `silent`")
  )
);

// --- Item count, id, kind, and surface failures ---

const sixItems = Array.from({ length: 6 }, (_, index) => ({
  id: `item-${index + 1}`,
  kind: "fix",
  surfaces: ["desktop"],
  title: { en: `Fix ${index + 1}`, "zh-CN": `修复 ${index + 1}` },
  summary: { en: "Concise bug fix.", "zh-CN": "简明问题修复。" }
}));
assert.ok(
  checkWhatsNew(JSON.stringify(makeValidEntry({ items: sixItems })), "0.2.2").some((msg) =>
    msg.includes("max 5")
  )
);

const duplicateIdEntry = makeValidEntry();
duplicateIdEntry.items.push({ ...duplicateIdEntry.items[0] });
assert.ok(
  checkWhatsNew(JSON.stringify(duplicateIdEntry), "0.2.2").some((msg) =>
    msg.includes("duplicate item id")
  )
);

const badIdEntry = makeValidEntry();
badIdEntry.items[0].id = "Bad_Id";
assert.ok(
  checkWhatsNew(JSON.stringify(badIdEntry), "0.2.2").some((msg) =>
    msg.includes("lowercase kebab-case")
  )
);

const badSurfacesEntry = makeValidEntry();
badSurfacesEntry.items[0].surfaces = ["desktop", "desktop", "web"];
const surfaceIssues = checkWhatsNew(JSON.stringify(badSurfacesEntry), "0.2.2");
assert.ok(surfaceIssues.some((msg) => msg.includes("duplicate surface")));
assert.ok(surfaceIssues.some((msg) => msg.includes("invalid surface")));

const emptySurfacesEntry = makeValidEntry();
emptySurfacesEntry.items[0].surfaces = [];
assert.ok(
  checkWhatsNew(JSON.stringify(emptySurfacesEntry), "0.2.2").some((msg) =>
    msg.includes("at least one surface")
  )
);

// --- Localized copy limits, missing locales, and placeholders ---

const overLengthEntry = makeValidEntry();
overLengthEntry.items[0].title.en = "A".repeat(71);
overLengthEntry.items[0].title["zh-CN"] = "中".repeat(41);
overLengthEntry.items[0].summary.en = "B".repeat(161);
overLengthEntry.items[0].summary["zh-CN"] = "字".repeat(86);
overLengthEntry.items[0].action.label.en = "C".repeat(25);
overLengthEntry.items[0].action.label["zh-CN"] = "按".repeat(11);
const lengthIssues = checkWhatsNew(JSON.stringify(overLengthEntry), "0.2.2");
assert.equal(lengthIssues.length, 6, `expected 6 length errors, got: ${lengthIssues.join("; ")}`);

const missingZhEntry = makeValidEntry();
delete missingZhEntry.items[0].summary["zh-CN"];
assert.ok(
  checkWhatsNew(JSON.stringify(missingZhEntry), "0.2.2").some((msg) =>
    msg.includes("summary.zh-CN")
  )
);

const placeholderEntry = makeValidEntry();
placeholderEntry.items[0].summary.en = "TBD ship details later";
assert.ok(
  checkWhatsNew(JSON.stringify(placeholderEntry), "0.2.2").some((msg) =>
    msg.includes("placeholder")
  )
);

// --- Action, trailing ellipsis, host version, and feature flag failures ---

const ellipsisEntry = makeValidEntry();
ellipsisEntry.items[0].action.label.en = "Open settings...";
ellipsisEntry.items[0].action.label["zh-CN"] = "去调整…";
const ellipsisIssues = checkWhatsNew(JSON.stringify(ellipsisEntry), "0.2.2");
assert.equal(
  ellipsisIssues.filter((msg) => msg.includes("trailing ellipsis")).length,
  2,
  "trailing ASCII and Unicode ellipses on action labels must be rejected"
);

const invalidActionEntry = makeValidEntry();
invalidActionEntry.items[0].action = {
  kind: "open_url",
  label: { en: "Open", "zh-CN": "打开" }
};
assert.ok(
  checkWhatsNew(JSON.stringify(invalidActionEntry), "0.2.2").some((msg) =>
    msg.includes("invalid action kind")
  )
);

const invalidSectionEntry = makeValidEntry();
invalidSectionEntry.items[0].action.section = "billing";
assert.ok(
  checkWhatsNew(JSON.stringify(invalidSectionEntry), "0.2.2").some((msg) =>
    msg.includes("invalid settings section")
  )
);

const straySectionEntry = makeValidEntry();
straySectionEntry.items[0].action = {
  kind: "open_plugins",
  section: "general",
  label: { en: "Plugins", "zh-CN": "看插件" }
};
assert.ok(
  checkWhatsNew(JSON.stringify(straySectionEntry), "0.2.2").some((msg) =>
    msg.includes("must not set `action.section`")
  )
);

const badHostAndFlagEntry = makeValidEntry();
badHostAndFlagEntry.items[0].requiresHostMinVersion = "0.2";
badHostAndFlagEntry.items[0].skipIfFeatureActive = "Bad Key!";
const metadataIssues = checkWhatsNew(JSON.stringify(badHostAndFlagEntry), "0.2.2");
assert.ok(metadataIssues.some((msg) => msg.includes("requiresHostMinVersion")));
assert.ok(metadataIssues.some((msg) => msg.includes("skipIfFeatureActive")));

// --- Rich expandable detail block validation ---
const richDetailEntry = makeValidEntry();
richDetailEntry.items[0].detail = {
  blocks: [
    {
      type: "text",
      content: {
        en: "Expanded **Markdown** walkthrough.",
        "zh-CN": "展开后的 **Markdown** 图文说明。"
      }
    },
    {
      type: "image",
      src: "https://example.com/demo.gif",
      darkSrc: "media/0.2.2/demo-dark.webp",
      zhSrc: "media/0.2.2/demo-zh.gif",
      zhDarkSrc: "media/0.2.2/demo-zh-dark.gif",
      animated: true,
      alt: { en: "Demo preview", "zh-CN": "动图预览" },
      caption: { en: "Live animation", "zh-CN": "动态效果演示" },
      aspectRatio: "16:9"
    }
  ]
};
assert.deepEqual(checkWhatsNew(JSON.stringify(richDetailEntry), "0.2.2"), []);

const badDetailEntry = makeValidEntry();
badDetailEntry.items[0].detail = {
  blocks: [
    {
      type: "image",
      src: "http://insecure.example.com/demo.gif",
      darkSrc: "media/../escape.png",
      aspectRatio: "10:1"
    }
  ]
};
const detailIssues = checkWhatsNew(JSON.stringify(badDetailEntry), "0.2.2");
assert.ok(detailIssues.some((msg) => msg.includes("must start with `https://`")));
assert.ok(detailIssues.some((msg) => msg.includes("unsafe bundled media path")));
assert.ok(detailIssues.some((msg) => msg.includes("aspectRatio")));

const missingBundledMediaEntry = makeValidEntry();
missingBundledMediaEntry.items[0].detail = {
  blocks: [{ type: "image", src: "media/0.2.2/does-not-exist.png" }]
};
assert.ok(
  checkWhatsNew(JSON.stringify(missingBundledMediaEntry), "0.2.2", {
    whatsNewDir: dirname(realSummaryPath)
  }).some((msg) => msg.includes("missing bundled media"))
);

// --- Non-overwriting scaffold behavior in ~/tmp ---

const tmpRootParent = join(homedir(), "tmp");
mkdirSync(tmpRootParent, { recursive: true });
const sandbox = mkdtempSync(join(tmpRootParent, "vibex-release-notes-test-"));
try {
  // Non-nightly release creates both markdown notes and What's New JSON.
  const created = scaffoldReleaseFiles({
    version: "0.2.2",
    brief: "# Release brief",
    rootDir: sandbox
  });
  assert.equal(created.notesCreated, true);
  assert.equal(created.whatsNewCreated, true);
  assert.ok(existsSync(created.path));
  assert.ok(existsSync(created.whatsNewPath));
  assert.ok(existsSync(created.contextPath));
  assert.ok(
    checkWhatsNew(readFileSync(created.whatsNewPath, "utf8"), "0.2.2").length > 0,
    "scaffolded What's New JSON must fail validation until edited"
  );

  // Running scaffold again refuses to overwrite existing files.
  assert.throws(
    () => scaffoldReleaseFiles({ version: "0.2.2", brief: "# Again", rootDir: sandbox }),
    /already exist/u
  );

  // If markdown notes already exist but What's New JSON is missing, scaffold
  // creates only the missing JSON while keeping the authored markdown intact.
  const authoredNotes = "# Vibex v0.2.3 Release Notes\n\n## English\n\nReady.\n\n## 中文\n\n就绪。\n";
  const notes023 = resolve(sandbox, "docs", "operations", "release-notes-v0.2.3.md");
  mkdirSync(dirname(notes023), { recursive: true });
  writeFileSync(notes023, authoredNotes, "utf8");
  const partial = scaffoldReleaseFiles({
    version: "0.2.3",
    brief: "# Brief 0.2.3",
    rootDir: sandbox
  });
  assert.equal(partial.notesCreated, false);
  assert.equal(partial.whatsNewCreated, true);
  assert.equal(readFileSync(notes023, "utf8"), authoredNotes);
  assert.ok(existsSync(partial.whatsNewPath));

  // Nightly release skips creating crates/vibex-ui/whats-new/<version>.json.
  const nightly = scaffoldReleaseFiles({
    version: "0.2.4-nightly.1.20261229",
    brief: "# Nightly brief",
    rootDir: sandbox
  });
  assert.equal(nightly.notesCreated, true);
  assert.equal(nightly.whatsNewPath, null);
  assert.equal(nightly.whatsNewCreated, false);
} finally {
  rmSync(sandbox, { recursive: true, force: true });
}

console.log("release-notes self-test passed");
