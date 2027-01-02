#!/usr/bin/env node
// Self-test for scripts/release-body.mjs.
//
// The release body is assembled from inputs CI cannot re-derive once the release
// is public: the tagged notes, the asset list and the generated changelog.
// These cases pin the parts that would silently ship an unreadable release page
// — language selection, the Downloads table, and the contributor credits.
//
// Usage: node scripts/release-body.test.mjs

import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";

import {
  DEFAULT_MAX_RELEASE_BODY_CHARS,
  GITHUB_RELEASE_BODY_LIMIT,
  buildReleaseBody,
  parseContributorMap,
  parseGeneratedNotes,
  parseNotesSections,
  renderClosing,
  renderDownloads,
  trimMarkdownSection,
  writeOutputAtomically
} from "./release-body.mjs";
import { renderNightlyNotes } from "./nightly-notes.mjs";

const NOTES = [
  "# Vibex v0.2.0 Release Notes",
  "",
  "- Released: 2026-11-07 · Range: `v0.1.0...v0.2.0` · 3 commits",
  "",
  "---",
  "",
  "## English",
  "",
  "### Highlights",
  "",
  "- An English highlight.",
  "",
  "```diff",
  "## 中文",
  "-old",
  "+new",
  "```",
  "",
  "---",
  "",
  "## 中文",
  "",
  "### 亮点",
  "",
  "- 一个中文亮点。",
  ""
].join("\n");

// A fenced `## 中文` line inside a diff must not open a language section, or
// the English body would be cut in the middle of a migration snippet.
const sections = parseNotesSections(NOTES);
assert.deepEqual(
  sections.map((section) => section.heading),
  ["English", "中文"],
  "a heading inside a fenced block opened a section"
);
assert.ok(sections[0].body.includes("## 中文"), "the fenced heading was dropped from the body");
assert.ok(!sections[0].body.endsWith("---"), "the section separator leaked into a language body");

// The page keeps the contributor names, the new-contributor credit and the
// comparison link from the generated notes; the per-change list is dropped on
// purpose.
const generated = [
  "## What's Changed",
  "* feat(desktop): a change by @ada in https://github.com/vibex-ai/vibex/pull/1",
  "* fix(tui): another change by @grace in https://github.com/vibex-ai/vibex/pull/2",
  "",
  "## New Contributors",
  "* @ada made their first contribution in https://github.com/vibex-ai/vibex/pull/1",
  "",
  "**Full Changelog**: https://github.com/vibex-ai/vibex/compare/v0.1.0...v0.2.0",
  ""
].join("\n");
const parsed = parseGeneratedNotes(generated);
assert.deepEqual(
  parsed.newContributors,
  ["* @ada made their first contribution in https://github.com/vibex-ai/vibex/pull/1"],
  "the contributor credit was not lifted from the generated notes"
);
assert.deepEqual(
  parsed.authors,
  ["ada", "grace"],
  "the pull request authors were not collected from the generated notes"
);
assert.equal(
  parsed.fullChangelog,
  "**Full Changelog**: https://github.com/vibex-ai/vibex/compare/v0.1.0...v0.2.0",
  "the comparison link was not lifted from the generated notes"
);

const body = buildReleaseBody({
  version: "0.2.0",
  repository: "vibex-ai/vibex",
  tag: "v0.2.0",
  notesDocument: NOTES,
  assetNames: [],
  changelog: generated
});
assert.ok(body.startsWith("## English\n"), "the body must open with the English section");
assert.ok(body.indexOf("## English") < body.indexOf("## 中文"), "Chinese must follow English");
assert.ok(
  body.indexOf("## 中文") < body.indexOf("## Contributors"),
  "the contributor list must follow both language sections"
);
assert.ok(
  body.includes("## Contributors\n\n* @ada\n* @grace\n"),
  "the contributor list must name every pull request author with an @ mention"
);
assert.ok(
  body.indexOf("## Contributors") < body.indexOf("## New Contributors"),
  "the full contributor list must precede the new-contributor credit"
);
assert.ok(
  !body.includes("## What's Changed"),
  "the per-change list must not reach the release page"
);
assert.ok(
  !body.includes("feat(desktop): a change"),
  "a generated change entry must not reach the release page"
);
assert.ok(body.includes("* @ada made their first contribution"), "the contributor credit was dropped");
assert.ok(
  body.trimEnd().endsWith(
    "**Full Changelog**: https://github.com/vibex-ai/vibex/compare/v0.1.0...v0.2.0"
  ),
  "the page must close with the comparison link"
);
assert.ok(body.includes("Thank") === false, "the composer must not invent closing prose");

// A release with no new contributor keeps the comparison link and drops the
// empty heading, so the page never ends on a section with nothing under it.
const noCredit = renderClosing({
  repository: "vibex-ai/vibex",
  from: "v0.1.0",
  to: "v0.2.0",
  newContributors: []
});
assert.ok(!noCredit.includes("New Contributors"), "an empty new-contributor section was rendered");
assert.ok(noCredit.startsWith("**Full Changelog**"), "the comparison link must still close the page");
assert.ok(
  renderClosing({ repository: "vibex-ai/vibex", from: "", to: "v0.0.1" }).includes("/releases/tag/v0.0.1"),
  "the first release needs a comparison link that points at its own tag"
);

// Every release names all of its authors, even when nobody is new: that list
// is what gives the release page's Contributors block every avatar.
const veterans = renderClosing({
  repository: "vibex-ai/vibex",
  from: "v0.1.0",
  to: "v0.2.0",
  contributors: ["* @ada", "* @grace"]
});
assert.ok(veterans.startsWith("## Contributors\n\n* @ada\n* @grace\n"), "the contributor list is malformed");
assert.ok(!veterans.includes("New Contributors"), "a release with no new contributor rendered the heading");
assert.ok(veterans.trimEnd().endsWith("/compare/v0.1.0...v0.2.0"), "the comparison link was dropped");

// The publish job writes an email-to-login map; only a valid person login is
// accepted, and a bot or malformed line is ignored instead of rendering a
// broken @ mention.
const map = parseContributorMap(
  [
    "# resolved by scripts/release-contributors.mjs",
    "peatboy@outlook.com\tPeatBoy",
    "0xbet4@gmail.com\t@bet4it",
    "",
    "bot@example.com\tgithub-actions[bot]",
    "broken@example.com",
    "\tnobody"
  ].join("\n")
);
assert.equal(map.get("peatboy@outlook.com"), "PeatBoy", "a resolved login was dropped");
assert.equal(map.get("0xbet4@gmail.com"), "bet4it", "a leading @ was not stripped");
assert.equal(map.size, 2, "a bot or malformed line entered the contributor map");
const botNotes = parseGeneratedNotes(
  [
    "## What's Changed",
    "* chore(deps): bump a dependency by @dependabot[bot] in https://github.com/vibex-ai/vibex/pull/9",
    "* fix: a change by @ada in https://github.com/vibex-ai/vibex/pull/10"
  ].join("\n")
);
assert.deepEqual(botNotes.authors, ["ada"], "a bot mention entered the contributor list");

// The table lists only artifacts this release actually publishes, and pairs a
// desktop package with the server tarball for the same OS and architecture.
const downloads = renderDownloads({
  version: "0.2.0",
  repository: "vibex-ai/vibex",
  tag: "v0.2.0",
  assetNames: [
    "vibex-0.2.0-linux-x86_64-appimage.AppImage",
    "vibex-0.2.0-linux-x86_64-deb.deb",
    "vibex-0.2.0-linux-x86_64-rpm.rpm",
    "vibex-0.2.0-macos-aarch64-app.dmg",
    "vibex-server-0.2.0-linux-x86_64.tar.gz",
    "SHA256SUMS"
  ]
});
assert.ok(downloads.startsWith("## Downloads\n"), "the downloads section lost its heading");
assert.ok(
  downloads.includes(
    "| Linux x64 | [AppImage](https://github.com/vibex-ai/vibex/releases/download/v0.2.0/vibex-0.2.0-linux-x86_64-appimage.AppImage) · [deb](https://github.com/vibex-ai/vibex/releases/download/v0.2.0/vibex-0.2.0-linux-x86_64-deb.deb) · [RPM](https://github.com/vibex-ai/vibex/releases/download/v0.2.0/vibex-0.2.0-linux-x86_64-rpm.rpm) | [Server tarball](https://github.com/vibex-ai/vibex/releases/download/v0.2.0/vibex-server-0.2.0-linux-x86_64.tar.gz)"
  ),
  "the Linux row does not pair the desktop package with its server tarball"
);
assert.ok(downloads.includes("| macOS Apple Silicon |"), "the macOS row is missing");
assert.ok(!downloads.includes("Windows x64"), "an absent platform still claimed a row");
assert.ok(!downloads.includes("Linux ARM64"), "an absent architecture still claimed a row");
// A platform with no server tarball keeps a dash instead of a dead link.
assert.ok(
  downloads.includes(
    "| macOS Apple Silicon | [Disk image](https://github.com/vibex-ai/vibex/releases/download/v0.2.0/vibex-0.2.0-macos-aarch64-app.dmg) | — |"
  ),
  "a missing server tarball must render as a dash"
);
assert.ok(downloads.includes("[SHA256SUMS]"), "the aggregate checksum file was not linked");
assert.ok(
  downloads.includes("> [!NOTE]") &&
    downloads.includes("**macOS first launch:**") &&
    downloads.includes("**macOS 首次打开提示：**"),
  "the macOS Gatekeeper first-launch note was not rendered under Downloads"
);

// Releases without a macOS desktop dmg must not show the macOS desktop note.
const linuxOnlyDownloads = renderDownloads({
  version: "0.2.0",
  repository: "vibex-ai/vibex",
  tag: "v0.2.0",
  assetNames: [
    "vibex-0.2.0-linux-x86_64-deb.deb",
    "vibex-server-0.2.0-macos-aarch64.tar.gz",
    "SHA256SUMS"
  ]
});
assert.ok(
  !linuxOnlyDownloads.includes("**macOS first launch:**"),
  "the macOS desktop note was rendered without a macOS desktop dmg"
);

// A body without an English section is unreleasable: the About page resolves
// English first and would otherwise render an empty changelog.
assert.throws(
  () =>
    buildReleaseBody({
      version: "0.2.0",
      repository: "vibex-ai/vibex",
      tag: "v0.2.0",
      notesDocument: "## 中文\n\n- 没有英文。\n",
      assetNames: [],
      changelog: ""
    }),
  /English/u,
  "a notes document without English was accepted"
);

// Nightly releases host assets in vibex-ai/vibex-nightly while comparing
// source commits in vibex-ai/vibex.
const nightlyBody = buildReleaseBody({
  version: "0.1.15-nightly.1.20261213",
  repository: "vibex-ai/vibex-nightly",
  sourceRepository: "vibex-ai/vibex",
  tag: "v0.1.15-nightly.1.20261213",
  toRef: "bbbbbbbbbbbb",
  from: "aaaaaaaaaaaa",
  notesDocument: "## English\n\n- Nightly test.\n\n## 简体中文\n\n- 每日构建测试。\n",
  assetNames: ["vibex-0.1.15-nightly.1.20261213-linux-x86_64-deb.deb"]
});
assert.ok(
  nightlyBody.includes(
    "https://github.com/vibex-ai/vibex-nightly/releases/download/v0.1.15-nightly.1.20261213/vibex-0.1.15-nightly.1.20261213-linux-x86_64-deb.deb"
  ),
  "nightly downloads must point to the nightly repository"
);
assert.ok(
  nightlyBody.includes("https://github.com/vibex-ai/vibex/compare/aaaaaaaaaaaa...bbbbbbbbbbbb"),
  "nightly comparison link must point to the source repository"
);

// Oversized bilingual notes (300k+ chars raw) must be trimmed strictly under
// the hard safety cap while preserving ## English, ## 简体中文, ## Downloads,
// Contributors, New Contributors, Full Changelog, and headroom for workflow
// trailers like <!-- vibex-source-sha: ... -->.
const fullAssetSet = [
  "vibex-0.2.4-nightly.1.20270102-windows-x86_64-nsis.exe",
  "vibex-0.2.4-nightly.1.20270102-windows-aarch64-nsis.exe",
  "vibex-0.2.4-nightly.1.20270102-macos-aarch64-app.dmg",
  "vibex-0.2.4-nightly.1.20270102-macos-x86_64-app.dmg",
  "vibex-0.2.4-nightly.1.20270102-linux-x86_64-appimage.AppImage",
  "vibex-0.2.4-nightly.1.20270102-linux-x86_64-deb.deb",
  "vibex-0.2.4-nightly.1.20270102-linux-x86_64-rpm.rpm",
  "vibex-0.2.4-nightly.1.20270102-linux-aarch64-appimage.AppImage",
  "vibex-0.2.4-nightly.1.20270102-linux-aarch64-deb.deb",
  "vibex-0.2.4-nightly.1.20270102-linux-aarch64-rpm.rpm",
  "vibex-server-0.2.4-nightly.1.20270102-linux-x86_64.tar.gz",
  "vibex-server-0.2.4-nightly.1.20270102-linux-aarch64.tar.gz",
  "vibex-server-0.2.4-nightly.1.20270102-macos-aarch64.tar.gz",
  "vibex-server-0.2.4-nightly.1.20270102-macos-x86_64.tar.gz",
  "vibex-0.2.4-nightly.1.20270102-android-arm64.apk",
  "vibex-0.2.4-nightly.1.20270102-android-arm64.aab",
  "vibex-0.2.4-nightly.1.20270102-ios-unsigned.ipa",
  "vibex-0.2.4-nightly.1.20270102-ios-simulator.app.zip",
  "vibex-0.2.4-nightly.1.20270102-ios-staticlib.zip",
  "SHA256SUMS"
];
const hugeEnLines = Array.from(
  { length: 1_200 },
  (_, index) => `- **desktop**: oversized english entry #${index} ${"detail ".repeat(14).trim()}`
);
const hugeZhLines = Array.from(
  { length: 1_200 },
  (_, index) => `- **desktop**: 超长中文条目 #${index} ${"详细说明 ".repeat(14).trim()}`
);
const hugeNotesDoc = [
  "## English",
  "",
  "### Features",
  "",
  ...hugeEnLines,
  "",
  "## 简体中文",
  "",
  "### 新功能",
  "",
  ...hugeZhLines,
  ""
].join("\n");
assert.ok(hugeNotesDoc.length > 250_000, "fixture notes must exceed GitHub's 125k limit");

const targetSha = "0123456789abcdef0123456789abcdef01234567";
const previousSha = "fedcba9876543210fedcba9876543210fedcba98";
const oversizedReleaseBody = buildReleaseBody({
  version: "0.2.4-nightly.1.20270102",
  repository: "vibex-ai/vibex-nightly",
  sourceRepository: "vibex-ai/vibex",
  tag: "v0.2.4-nightly.1.20270102",
  toRef: targetSha,
  from: previousSha,
  notesDocument: hugeNotesDoc,
  assetNames: fullAssetSet,
  changelog: [
    "## What's Changed",
    "* feat(desktop): a change by @ada in https://github.com/vibex-ai/vibex/pull/101",
    "* fix(runtime): a fix by @grace in https://github.com/vibex-ai/vibex/pull/102",
    "",
    "## New Contributors",
    "* @ada made their first contribution in https://github.com/vibex-ai/vibex/pull/101",
    ""
  ].join("\n")
});
const workflowTrailer = `\n<!-- vibex-source-sha: ${targetSha} -->\n`;
const withTrailer = `${oversizedReleaseBody}${workflowTrailer}`;
assert.ok(
  oversizedReleaseBody.length <= DEFAULT_MAX_RELEASE_BODY_CHARS,
  `composed body exceeded cap: ${oversizedReleaseBody.length} > ${DEFAULT_MAX_RELEASE_BODY_CHARS}`
);
assert.ok(
  withTrailer.length < 120_000 && withTrailer.length < GITHUB_RELEASE_BODY_LIMIT,
  `body with workflow trailer must stay under 120,000 chars: got ${withTrailer.length}`
);
const oversizedLines = withTrailer.split("\n");
assert.ok(oversizedLines.includes("## English"), "trimmed body lost exact ## English heading");
assert.ok(oversizedLines.includes("## 简体中文"), "trimmed body lost exact ## 简体中文 heading");
assert.ok(oversizedLines.includes("## Downloads"), "trimmed body lost exact ## Downloads heading");
assert.ok(oversizedLines.includes("## Contributors"), "trimmed body lost exact ## Contributors heading");
assert.ok(
  oversizedLines.includes("## New Contributors"),
  "trimmed body lost exact ## New Contributors heading"
);
assert.ok(
  oversizedReleaseBody.includes("**macOS first launch:**") &&
    oversizedReleaseBody.includes("[SHA256SUMS]"),
  "Downloads table was truncated or corrupted"
);
assert.ok(
  oversizedReleaseBody.includes("* @ada") && oversizedReleaseBody.includes("* @grace"),
  "Contributors list was dropped"
);
assert.ok(
  oversizedReleaseBody.includes(
    `**Full Changelog**: https://github.com/vibex-ai/vibex/compare/${previousSha}...${targetSha}`
  ),
  "Full Changelog link was dropped"
);
assert.ok(
  oversizedReleaseBody.includes("Release notes truncated") &&
    oversizedReleaseBody.includes("本节内容已截断"),
  "bilingual truncation notices were not emitted"
);
assert.ok(
  oversizedReleaseBody.indexOf("## English") < oversizedReleaseBody.indexOf("## 简体中文") &&
    oversizedReleaseBody.indexOf("## 简体中文") < oversizedReleaseBody.indexOf("## Downloads") &&
    oversizedReleaseBody.indexOf("## Downloads") < oversizedReleaseBody.indexOf("## Contributors") &&
    oversizedReleaseBody.indexOf("## Contributors") <
      oversizedReleaseBody.indexOf("**Full Changelog**:"),
  "trimmed body broke section ordering"
);
assert.ok(withTrailer.includes(`<!-- vibex-source-sha: ${targetSha} -->`), "trailer check");

// End-to-end pipeline: 1,500+ long commits through nightly-notes -> release-body -> trailer.
const pipelineCommits = Array.from({ length: 1_600 }, (_, index) => ({
  sha: index.toString(16).padStart(40, "1"),
  subject: `fix(desktop): nightly pipeline item #${index} ${"payload ".repeat(22).trim()}`
}));
const generatedNightlyNotes = renderNightlyNotes({
  version: "0.2.4-nightly.1.20270102",
  toSha: targetSha,
  fromRef: previousSha,
  repository: "vibex-ai/vibex",
  commits: pipelineCommits
});
const pipelineBody = buildReleaseBody({
  version: "0.2.4-nightly.1.20270102",
  repository: "vibex-ai/vibex-nightly",
  sourceRepository: "vibex-ai/vibex",
  tag: "v0.2.4-nightly.1.20270102",
  toRef: targetSha,
  from: previousSha,
  notesDocument: generatedNightlyNotes,
  assetNames: fullAssetSet,
  changelog: generated
});
const pipelineWithTrailer = `${pipelineBody}${workflowTrailer}`;
assert.ok(
  pipelineWithTrailer.length < 120_000,
  `end-to-end nightly body with trailer exceeded 120,000 chars: ${pipelineWithTrailer.length}`
);
for (const heading of ["## English", "## 简体中文", "## Downloads", "## Contributors"]) {
  assert.ok(
    pipelineWithTrailer.split("\n").includes(heading),
    `end-to-end nightly body missing ${heading}`
  );
}
assert.ok(
  pipelineWithTrailer.includes(`https://github.com/vibex-ai/vibex/compare/${previousSha}...${targetSha}`),
  "end-to-end nightly body missing source comparison URL"
);

// Asymmetric notes: short English + oversized Chinese keeps English untouched.
const asymmetricBody = buildReleaseBody({
  version: "0.2.4-nightly.1.20270102",
  repository: "vibex-ai/vibex-nightly",
  sourceRepository: "vibex-ai/vibex",
  tag: "v0.2.4-nightly.1.20270102",
  toRef: targetSha,
  from: previousSha,
  notesDocument: `## English\n\n- Concise summary.\n\n## 简体中文\n\n${hugeZhLines.join("\n")}\n`,
  assetNames: ["vibex-0.2.4-nightly.1.20270102-linux-x86_64-deb.deb"]
});
assert.ok(
  asymmetricBody.length <= DEFAULT_MAX_RELEASE_BODY_CHARS,
  "asymmetric oversized body exceeded cap"
);
assert.ok(
  asymmetricBody.includes("## English\n\n- Concise summary.\n\n---\n\n## 简体中文"),
  "short English section must not be truncated when only Chinese is oversized"
);
assert.ok(
  asymmetricBody.includes("本节内容已截断"),
  "oversized Chinese section must carry truncation notice"
);

// Trimming must never leave an unclosed code fence or dangling subheading.
const fencedBody = [
  "### Highlights",
  "",
  "- Safe line one.",
  "",
  "### Migration",
  "",
  "```diff",
  "## 简体中文",
  ...Array.from({ length: 20 }, (_, i) => `+line ${i} ${"x".repeat(40)}`),
  "```"
].join("\n");
const trimmedFenced = trimMarkdownSection(
  fencedBody,
  350,
  "> *Truncated.*"
);
assert.ok(trimmedFenced.length <= 350, "trimmed fenced section exceeded budget");
assert.ok(!trimmedFenced.includes("```diff"), "unclosed fence was not rolled back");
assert.ok(!trimmedFenced.includes("### Migration"), "dangling subheading was not dropped");
assert.ok(trimmedFenced.includes("- Safe line one."), "valid prefix line was lost");
assert.ok(trimmedFenced.endsWith("> *Truncated.*"), "truncation notice was dropped");

// Pathological contributor list + oversized notes still stay within maxLength.
const manyAuthors = Array.from(
  { length: 2_000 },
  (_, index) => `* feat: pr #${index} by @contributor-${index} in https://github.com/vibex-ai/vibex/pull/${index + 1}`
);
const tightBody = buildReleaseBody({
  version: "0.2.4-nightly.1.20270102",
  repository: "vibex-ai/vibex-nightly",
  sourceRepository: "vibex-ai/vibex",
  tag: "v0.2.4-nightly.1.20270102",
  toRef: targetSha,
  from: previousSha,
  notesDocument: hugeNotesDoc,
  assetNames: ["vibex-0.2.4-nightly.1.20270102-linux-x86_64-deb.deb"],
  changelog: ["## What's Changed", ...manyAuthors, ""].join("\n"),
  maxLength: 5_000
});
assert.ok(tightBody.length <= 5_000, `tight budget body exceeded 5,000 chars: ${tightBody.length}`);
for (const heading of ["## English", "## 简体中文", "## Downloads", "## Contributors"]) {
  assert.ok(
    tightBody.split("\n").includes(heading),
    `tight budget body missing ${heading}`
  );
}
assert.ok(
  tightBody.includes("**Full Changelog**:"),
  "tight budget body lost Full Changelog link"
);

// Atomic output staging creates/overwrites target files cleanly and removes its
// sibling temp file when the final rename fails.
const tmpBase = process.env.TMPDIR || join(homedir(), "tmp");
mkdirSync(tmpBase, { recursive: true });
const atomicSandbox = mkdtempSync(join(tmpBase, "vibex-release-body-"));
try {
  const nestedDir = join(atomicSandbox, "nested");
  const targetPath = join(nestedDir, "release-body.md");

  writeOutputAtomically(targetPath, "first-body\n");
  assert.equal(readFileSync(targetPath, "utf8"), "first-body\n", "atomic output create failed");
  assert.equal(
    readdirSync(nestedDir).filter((name) => name.includes(".tmp.")).length,
    0,
    "atomic output create left temporary files behind"
  );

  writeOutputAtomically(targetPath, "second-body\n");
  assert.equal(readFileSync(targetPath, "utf8"), "second-body\n", "atomic output overwrite failed");
  assert.equal(
    readdirSync(nestedDir).filter((name) => name.includes(".tmp.")).length,
    0,
    "atomic output overwrite left temporary files behind"
  );

  const occupiedTarget = join(nestedDir, "occupied-dir");
  mkdirSync(occupiedTarget, { recursive: true });
  assert.throws(
    () => writeOutputAtomically(occupiedTarget, "should-fail\n"),
    "renaming over an existing directory must fail"
  );
  assert.equal(
    readdirSync(nestedDir).filter((name) => name.includes(".tmp.")).length,
    0,
    "failed atomic output rename must clean up temporary sibling files"
  );
} finally {
  rmSync(atomicSandbox, { recursive: true, force: true });
}

console.log("release-body self-test passed");
