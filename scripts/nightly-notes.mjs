#!/usr/bin/env node
// Generate bilingual release notes (`## English` and `## 简体中文`) for a
// Nightly release from the commit range on `main`.
//
// The output conforms to the same heading contract that both the desktop About
// page (`vibex-release-notes.md`) and `scripts/release-body.mjs` expect.

import { execFileSync } from "node:child_process";
import {
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  renameSync,
  rmSync,
  writeFileSync
} from "node:fs";
import { homedir, tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const DEFAULT_REPOSITORY = "vibex-ai/vibex";
export const DEFAULT_MAX_COMMITS = 120;
export const DEFAULT_MAX_SECTION_CHARS = 32_000;
const MAX_CAPPED_SUMMARY_CHARS = 1_000;
const CONVENTIONAL_PATTERN =
  /^([a-zA-Z]+)(?:\(([^)]+)\))?(!)?:\s*(.+)$/u;

const GROUPS = [
  { key: "feat", en: "Features", zh: "新功能" },
  { key: "fix", en: "Fixes", zh: "修复" },
  { key: "perf", en: "Performance", zh: "性能优化" },
  { key: "refactor", en: "Refactoring", zh: "重构" },
  { key: "other", en: "Other Changes", zh: "其他变更" }
];

function fail(message) {
  throw new Error(message);
}

function git(args) {
  return execFileSync("git", args, {
    cwd: ROOT,
    encoding: "utf8",
    maxBuffer: 32 * 1024 * 1024,
    stdio: ["ignore", "pipe", "pipe"],
    timeout: 30_000
  }).trim();
}

let atomicWriteCounter = 0;

export function writeOutputAtomically(outPath, content) {
  const dir = dirname(outPath);
  const base = basename(outPath);
  mkdirSync(dir, { recursive: true });
  let tmpPath = "";
  for (let attempt = 0; attempt < 64; attempt += 1) {
    const suffix = attempt === 0 ? `${Date.now()}` : `${Date.now()}.${atomicWriteCounter++}`;
    const candidate = join(dir, `.${base}.tmp.${process.pid}.${suffix}`);
    try {
      writeFileSync(candidate, content, { encoding: "utf8", flag: "wx" });
      tmpPath = candidate;
      break;
    } catch (error) {
      if (error && typeof error === "object" && error.code === "EEXIST") {
        continue;
      }
      rmSync(candidate, { force: true });
      throw error;
    }
  }
  if (!tmpPath) {
    fail(`could not allocate unique temporary file for ${outPath}`);
  }
  try {
    renameSync(tmpPath, outPath);
  } catch (error) {
    rmSync(tmpPath, { force: true });
    throw error;
  }
}

export function classifyCommit(commit) {
  const subject = commit.subject.trim();
  const match = CONVENTIONAL_PATTERN.exec(subject);
  const shortSha = commit.sha.slice(0, 8);
  if (!match) {
    return {
      group: "other",
      scope: "",
      breaking: false,
      summary: subject,
      shortSha
    };
  }
  const type = match[1].toLowerCase();
  const scope = (match[2] ?? "").trim();
  const breaking = Boolean(match[3]);
  const summary = match[4].trim();
  const group = ["feat", "fix", "perf", "refactor"].includes(type) ? type : "other";
  return { group, scope, breaking, summary, shortSha };
}

function sliceSafe(text, maxChars) {
  if (maxChars <= 0) return "";
  if (text.length <= maxChars) return text;
  let end = maxChars;
  const lastCode = text.charCodeAt(end - 1);
  if (lastCode >= 0xd800 && lastCode <= 0xdbff) {
    end -= 1;
  }
  return text.slice(0, end);
}

function formatEntry(item, repository, maxSummaryChars = Infinity) {
  const prefix = item.scope ? `**${item.scope}**: ` : "";
  const breaking = item.breaking ? "[breaking] " : "";
  const summary =
    Number.isFinite(maxSummaryChars) && item.summary.length > maxSummaryChars
      ? `${sliceSafe(item.summary, Math.max(1, maxSummaryChars - 1)).trimEnd()}…`
      : item.summary;
  const link = `[\`${item.shortSha}\`](https://github.com/${repository}/commit/${item.shortSha})`;
  return `- ${breaking}${prefix}${summary} (${link})`;
}

function buildComparisonUrl({ repository, fromRef, toSha }) {
  return fromRef
    ? `https://github.com/${repository}/compare/${fromRef}...${toSha}`
    : `https://github.com/${repository}/commits/${toSha}`;
}

function formatOmissionNotice({ shown, total, repository, fromRef, toSha }) {
  const omitted = total - shown;
  const url = buildComparisonUrl({ repository, fromRef, toSha });
  if (fromRef) {
    return {
      en: `> Showing ${shown} of ${total} commits (${omitted} omitted for length). See the [full comparison](${url}) for all changes.`,
      zh: `> 为控制发布说明长度，仅展示 ${total} 条提交中的 ${shown} 条（已省略 ${omitted} 条）。完整变更请查看[完整提交对比](${url})。`
    };
  }
  return {
    en: `> Showing ${shown} of ${total} commits (${omitted} omitted for length). See the [commit history](${url}) for all changes.`,
    zh: `> 为控制发布说明长度，仅展示 ${total} 条提交中的 ${shown} 条（已省略 ${omitted} 条）。完整变更请查看[提交历史](${url})。`
  };
}

function renderSection({ heading, introLines, grouped, groupLabelKey, repository, maxSummaryChars = Infinity, trailingNotice = "" }) {
  const lines = [`## ${heading}`, "", ...introLines];
  for (const group of GROUPS) {
    const items = grouped.get(group.key);
    if (!items || items.length === 0) continue;
    lines.push("", `### ${group[groupLabelKey]}`, "");
    for (const item of items) {
      lines.push(formatEntry(item, repository, maxSummaryChars));
    }
  }
  if (trailingNotice) {
    lines.push("", trailingNotice);
  }
  return lines.join("\n");
}

export function renderNightlyNotes({
  version,
  toSha,
  fromRef = "",
  repository = DEFAULT_REPOSITORY,
  commits = [],
  maxCommits = DEFAULT_MAX_COMMITS,
  maxSectionChars = DEFAULT_MAX_SECTION_CHARS
}) {
  const shortTo = toSha.slice(0, 12);
  const normalizedFromRef = fromRef.trim();
  const commitCap = Number.isFinite(maxCommits)
    ? Math.max(0, Math.floor(maxCommits))
    : DEFAULT_MAX_COMMITS;
  const sectionCharBudget = Number.isFinite(maxSectionChars)
    ? Math.max(1, Math.floor(maxSectionChars))
    : DEFAULT_MAX_SECTION_CHARS;

  const grouped = new Map(GROUPS.map((group) => [group.key, []]));
  let totalCommits = 0;
  for (const commit of commits) {
    if (!commit?.subject?.trim()) continue;
    const item = classifyCommit(commit);
    grouped.get(item.group).push(item);
    totalCommits += 1;
  }

  const enIntro = [
    `Automated Nightly build \`${version}\` from [\`${shortTo}\`](https://github.com/${repository}/commit/${toSha}) on \`main\`.`,
    "",
    "> Nightly builds track daily development and may include unfinished changes. Vibex automatically creates a database backup snapshot before upgrading into Nightly."
  ];
  const zhIntro = [
    `基于 \`main\` 分支 [\`${shortTo}\`](https://github.com/${repository}/commit/${toSha}) 自动构建的每日 Nightly 版本 \`${version}\`。`,
    "",
    "> Nightly 构建反映每日最新开发进度，可能包含尚未完全稳定的改动。切入或升级 Nightly 前，Vibex 会自动创建本地数据库备份快照。"
  ];

  if (totalCommits === 0) {
    const rangeNoteEn = normalizedFromRef
      ? `No new source commits since \`${normalizedFromRef.slice(0, 12)}\` (rebuild of \`${shortTo}\`).`
      : `Snapshot build of \`${shortTo}\`.`;
    const rangeNoteZh = normalizedFromRef
      ? `自 \`${normalizedFromRef.slice(0, 12)}\` 以来无新增源码提交（基于 \`${shortTo}\` 重新构建）。`
      : `基于 \`${shortTo}\` 的快照构建。`;
    const enSection = [`## English`, "", ...enIntro, "", rangeNoteEn].join("\n");
    const zhSection = [`## 简体中文`, "", ...zhIntro, "", rangeNoteZh].join("\n");
    return `${enSection}\n\n${zhSection}\n`;
  }

  if (totalCommits <= commitCap) {
    const fullEn = renderSection({
      heading: "English",
      introLines: enIntro,
      grouped,
      groupLabelKey: "en",
      repository
    });
    const fullZh = renderSection({
      heading: "简体中文",
      introLines: zhIntro,
      grouped,
      groupLabelKey: "zh",
      repository
    });
    if (fullEn.length <= sectionCharBudget && fullZh.length <= sectionCharBudget) {
      return `${fullEn}\n\n${fullZh}\n`;
    }
  }

  // Round-robin across commit groups so every category stays represented while
  // enforcing both the entry cap and the per-language character budget.
  const effectiveCommitCap = Math.min(commitCap, totalCommits - 1);
  const selected = new Map(GROUPS.map((group) => [group.key, []]));
  const cursors = new Map(GROUPS.map((group) => [group.key, 0]));
  const blocked = new Set();
  const enHeader = [`## English`, "", ...enIntro].join("\n");
  const zhHeader = [`## 简体中文`, "", ...zhIntro].join("\n");
  let shown = 0;
  let enLen = enHeader.length;
  let zhLen = zhHeader.length;

  while (shown < effectiveCommitCap) {
    let addedInRound = false;
    for (const group of GROUPS) {
      if (shown >= effectiveCommitCap) break;
      if (blocked.has(group.key)) continue;
      const items = grouped.get(group.key);
      const cursor = cursors.get(group.key);
      if (!items || cursor >= items.length) {
        blocked.add(group.key);
        continue;
      }
      const item = items[cursor];
      const line = formatEntry(item, repository, MAX_CAPPED_SUMMARY_CHARS);
      const isFirstInGroup = selected.get(group.key).length === 0;
      const enDelta = isFirstInGroup
        ? `\n\n### ${group.en}\n\n${line}`.length
        : `\n${line}`.length;
      const zhDelta = isFirstInGroup
        ? `\n\n### ${group.zh}\n\n${line}`.length
        : `\n${line}`.length;
      const nextNotice = formatOmissionNotice({
        shown: shown + 1,
        total: totalCommits,
        repository,
        fromRef: normalizedFromRef,
        toSha
      });
      if (
        enLen + enDelta + 2 + nextNotice.en.length <= sectionCharBudget &&
        zhLen + zhDelta + 2 + nextNotice.zh.length <= sectionCharBudget
      ) {
        selected.get(group.key).push(item);
        cursors.set(group.key, cursor + 1);
        enLen += enDelta;
        zhLen += zhDelta;
        shown += 1;
        addedInRound = true;
      } else {
        blocked.add(group.key);
      }
    }
    if (!addedInRound) break;
  }

  const notice = formatOmissionNotice({
    shown,
    total: totalCommits,
    repository,
    fromRef: normalizedFromRef,
    toSha
  });
  const enSection = renderSection({
    heading: "English",
    introLines: enIntro,
    grouped: selected,
    groupLabelKey: "en",
    repository,
    maxSummaryChars: MAX_CAPPED_SUMMARY_CHARS,
    trailingNotice: notice.en
  });
  const zhSection = renderSection({
    heading: "简体中文",
    introLines: zhIntro,
    grouped: selected,
    groupLabelKey: "zh",
    repository,
    maxSummaryChars: MAX_CAPPED_SUMMARY_CHARS,
    trailingNotice: notice.zh
  });

  return `${enSection}\n\n${zhSection}\n`;
}

function resolveCommitList(fromRef, toRef) {
  let effectiveFrom = fromRef.trim();
  if (!effectiveFrom) {
    try {
      effectiveFrom = git(["describe", "--tags", "--abbrev=0", "--match", "v[0-9]*", `${toRef}^`]);
    } catch {
      effectiveFrom = "";
    }
  }
  const rangeArgs = effectiveFrom
    ? [`${effectiveFrom}..${toRef}`]
    : ["-n", "30", toRef];
  let raw = "";
  try {
    raw = git(["log", "--no-merges", "--format=%H%x1f%s", ...rangeArgs]);
  } catch {
    return { effectiveFrom, commits: [] };
  }
  const commits = raw
    .split("\n")
    .filter((line) => line.length > 0)
    .map((line) => {
      const [sha, subject] = line.split("\u001f");
      return { sha: sha ?? "", subject: subject ?? "" };
    })
    .filter((entry) => entry.sha && entry.subject);
  return { effectiveFrom, commits };
}

function parseNonNegativeInt(flag, raw) {
  if (!raw || !/^\d+$/u.test(raw)) {
    fail(`${flag} requires a non-negative integer`);
  }
  return Number.parseInt(raw, 10);
}

function parseArguments(argv) {
  const options = {
    version: "",
    from: "",
    to: "HEAD",
    repository: process.env.GITHUB_REPOSITORY || DEFAULT_REPOSITORY,
    output: "",
    maxCommits: DEFAULT_MAX_COMMITS,
    maxSectionChars: DEFAULT_MAX_SECTION_CHARS,
    selfTest: false,
    help: false
  };
  for (let index = 0; index < argv.length; index += 1) {
    const flag = argv[index];
    switch (flag) {
      case "--version": options.version = argv[++index] ?? ""; break;
      case "--from": options.from = argv[++index] ?? ""; break;
      case "--to": options.to = argv[++index] ?? ""; break;
      case "--repository": options.repository = argv[++index] ?? ""; break;
      case "--output": options.output = argv[++index] ?? ""; break;
      case "--max-commits":
        options.maxCommits = parseNonNegativeInt("--max-commits", argv[++index]);
        break;
      case "--max-section-chars":
        options.maxSectionChars = parseNonNegativeInt("--max-section-chars", argv[++index]);
        if (options.maxSectionChars < 1) fail("--max-section-chars must be at least 1");
        break;
      case "--self-test": options.selfTest = true; break;
      case "--help":
      case "-h":
        options.help = true;
        break;
      default:
        fail(`unexpected argument: ${flag}`);
    }
  }
  return options;
}

function assert(condition, message) {
  if (!condition) fail(`self-test failed: ${message}`);
}

export function resolveSelfTestTempBaseDir(env = process.env) {
  const configured = typeof env.TMPDIR === "string" ? env.TMPDIR.trim() : "";
  if (configured) {
    mkdirSync(configured, { recursive: true });
    return configured;
  }
  let home = "";
  try {
    home = homedir();
  } catch {
    home = "";
  }
  if (home) {
    const homeTmp = join(home, "tmp");
    mkdirSync(homeTmp, { recursive: true, mode: 0o700 });
    return homeTmp;
  }
  return tmpdir();
}

function runSelfTest() {
  const rendered = renderNightlyNotes({
    version: "0.1.15-nightly.1.20261213",
    toSha: "0123456789abcdef0123456789abcdef01234567",
    fromRef: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    commits: [
      { sha: "1111111111111111", subject: "feat(desktop): add nightly update toggle" },
      { sha: "2222222222222222", subject: "fix(mobile): enforce nightly repo boundary" },
      { sha: "3333333333333333", subject: "perf(db): avoid extra wal sync" },
      { sha: "4444444444444444", subject: "chore: update workflow pins" }
    ]
  });
  assert(rendered.includes("## English"), "includes English section");
  assert(rendered.includes("## 简体中文"), "includes Chinese section");
  assert(rendered.includes("### Features"), "groups features in English");
  assert(rendered.includes("### 新功能"), "groups features in Chinese");
  assert(rendered.includes("**desktop**: add nightly update toggle"), "formats scoped feat");
  assert(rendered.includes("### Fixes"), "groups fixes");
  assert(rendered.includes("### Performance"), "groups perf");
  assert(rendered.includes("### Other Changes"), "groups chore under other");
  assert(!rendered.includes("omitted for length"), "does not truncate small normal commit ranges");
  assert(!rendered.includes("已省略"), "does not emit Chinese omission notice for small ranges");

  const empty = renderNightlyNotes({
    version: "0.1.15-nightly.2.20261213",
    toSha: "0123456789abcdef0123456789abcdef01234567",
    fromRef: "0123456789abcdef0123456789abcdef01234567",
    commits: []
  });
  assert(empty.includes("No new source commits"), "handles empty range in English");
  assert(empty.includes("无新增源码提交"), "handles empty range in Chinese");

  // Huge commit range (1,500+ long commits) must stay strictly within budget,
  // keep every category represented, preserve both language headings, and link
  // to the full GitHub compare view.
  const toSha = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
  const fromSha = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
  const prefixes = ["feat(desktop)", "fix(runtime)", "perf(db)", "refactor(ui)", "chore(ci)"];
  const oversizedCommits = Array.from({ length: 1_550 }, (_, index) => ({
    sha: index.toString(16).padStart(40, "0"),
    subject: `${prefixes[index % prefixes.length]}: commit #${index} ${"detail ".repeat(24).trim()}`
  }));
  const oversized = renderNightlyNotes({
    version: "0.2.4-nightly.1.20270102",
    toSha,
    fromRef: fromSha,
    repository: "vibex-ai/vibex",
    commits: oversizedCommits
  });
  const [oversizedEn, oversizedZh] = oversized.trimEnd().split("\n\n## 简体中文\n\n");
  assert(Boolean(oversizedEn) && Boolean(oversizedZh), "oversized notes keep both language sections");
  const fullOversizedZh = `## 简体中文\n\n${oversizedZh}`;
  assert(
    oversizedEn.length <= DEFAULT_MAX_SECTION_CHARS,
    `English section exceeded budget: ${oversizedEn.length} > ${DEFAULT_MAX_SECTION_CHARS}`
  );
  assert(
    fullOversizedZh.length <= DEFAULT_MAX_SECTION_CHARS,
    `Chinese section exceeded budget: ${fullOversizedZh.length} > ${DEFAULT_MAX_SECTION_CHARS}`
  );
  assert(
    Buffer.byteLength(oversized, "utf8") < 256 * 1024,
    "oversized nightly notes must stay below desktop About 256 KiB limit"
  );
  for (const heading of [
    "## English",
    "### Features",
    "### Fixes",
    "### Performance",
    "### Refactoring",
    "### Other Changes"
  ]) {
    assert(oversizedEn.includes(heading), `oversized English section missing ${heading}`);
  }
  for (const heading of [
    "## 简体中文",
    "### 新功能",
    "### 修复",
    "### 性能优化",
    "### 重构",
    "### 其他变更"
  ]) {
    assert(fullOversizedZh.includes(heading), `oversized Chinese section missing ${heading}`);
  }
  const expectedCompareUrl = `https://github.com/vibex-ai/vibex/compare/${fromSha}...${toSha}`;
  assert(
    oversizedEn.includes(expectedCompareUrl) && oversizedEn.includes("1550 commits"),
    "oversized English section must link to full GitHub comparison"
  );
  assert(
    fullOversizedZh.includes(expectedCompareUrl) && fullOversizedZh.includes("1550 条提交"),
    "oversized Chinese section must link to full GitHub comparison"
  );
  const enBullets = oversizedEn.split("\n").filter((line) => line.startsWith("- ")).length;
  const zhBullets = fullOversizedZh.split("\n").filter((line) => line.startsWith("- ")).length;
  assert(
    enBullets > 0 && enBullets <= DEFAULT_MAX_COMMITS && enBullets === zhBullets,
    `rendered bullet count out of bounds: en=${enBullets}, zh=${zhBullets}`
  );

  // Oversized range without fromRef falls back to the repository commit history link.
  const withoutFrom = renderNightlyNotes({
    version: "0.2.4-nightly.1.20270102",
    toSha,
    fromRef: "",
    repository: "vibex-ai/vibex",
    commits: oversizedCommits.slice(0, 300)
  });
  const expectedCommitsUrl = `https://github.com/vibex-ai/vibex/commits/${toSha}`;
  assert(
    withoutFrom.includes(`[commit history](${expectedCommitsUrl})`) &&
      withoutFrom.includes(`[提交历史](${expectedCommitsUrl})`),
    "omission notice must fall back to commit history link when fromRef is unknown"
  );

  // Character budget must cap output even when commit count is under DEFAULT_MAX_COMMITS.
  const longSubjectCommits = Array.from({ length: 60 }, (_, index) => ({
    sha: (index + 1).toString(16).padStart(40, "a"),
    subject: `feat(core): entry ${index} ${"x".repeat(750)}`
  }));
  const charCapped = renderNightlyNotes({
    version: "0.2.4-nightly.1.20270102",
    toSha,
    fromRef: fromSha,
    repository: "vibex-ai/vibex",
    commits: longSubjectCommits
  });
  const [charCappedEn, charCappedZhBody] = charCapped.trimEnd().split("\n\n## 简体中文\n\n");
  const charCappedZh = `## 简体中文\n\n${charCappedZhBody}`;
  assert(
    charCappedEn.length <= DEFAULT_MAX_SECTION_CHARS &&
      charCappedZh.length <= DEFAULT_MAX_SECTION_CHARS,
    "long-subject commits must respect per-section character budget"
  );
  assert(
    charCappedEn.split("\n").filter((line) => line.startsWith("- ")).length < 60 &&
      charCappedEn.includes(expectedCompareUrl),
    "character-capped notes must omit overflow commits and include compare link"
  );

  // A single pathologically huge commit still yields valid bounded notes.
  const singleHuge = renderNightlyNotes({
    version: "0.2.4-nightly.1.20270102",
    toSha,
    fromRef: fromSha,
    repository: "vibex-ai/vibex",
    commits: [{ sha: "c".repeat(40), subject: `fix: ${"z".repeat(50_000)}` }]
  });
  const [singleHugeEn, singleHugeZhBody] = singleHuge.trimEnd().split("\n\n## 简体中文\n\n");
  assert(
    singleHugeEn.length <= DEFAULT_MAX_SECTION_CHARS &&
      `## 简体中文\n\n${singleHugeZhBody}`.length <= DEFAULT_MAX_SECTION_CHARS &&
      singleHuge.includes("Showing 0 of 1 commits"),
    "single oversized commit must still produce bounded notes with omission notice"
  );

  const tempBaseDir = resolveSelfTestTempBaseDir();
  const tempRoot = mkdtempSync(join(tempBaseDir, "vibex-nightly-notes-"));
  try {
    const customTmp = join(tempRoot, "custom-tmp");
    assert(
      resolveSelfTestTempBaseDir({ TMPDIR: customTmp }) === customTmp,
      "prefers explicit TMPDIR when set"
    );
    const home = homedir();
    if (home) {
      assert(
        resolveSelfTestTempBaseDir({ TMPDIR: "" }) === join(home, "tmp"),
        "prefers ~/tmp when TMPDIR is empty"
      );
    }

    const nestedDir = join(tempRoot, "nested");
    const targetPath = join(nestedDir, "notes.md");

    writeOutputAtomically(targetPath, "first-draft\n");
    assert(readFileSync(targetPath, "utf8") === "first-draft\n", "creates target atomically");
    assert(
      readdirSync(nestedDir).filter((name) => name.includes(".tmp.")).length === 0,
      "leaves no .tmp. files after create"
    );

    writeOutputAtomically(targetPath, "second-draft\n");
    assert(readFileSync(targetPath, "utf8") === "second-draft\n", "overwrites target atomically");
    assert(
      readdirSync(nestedDir).filter((name) => name.includes(".tmp.")).length === 0,
      "leaves no .tmp. files after overwrite"
    );

    const blockingDir = join(nestedDir, "occupied-dir");
    mkdirSync(blockingDir, { recursive: true });
    let renameFailed = false;
    try {
      writeOutputAtomically(blockingDir, "should-fail\n");
    } catch {
      renameFailed = true;
    }
    assert(renameFailed, "fails cleanly when rename target is a directory");
    assert(
      readdirSync(nestedDir).filter((name) => name.includes(".tmp.")).length === 0,
      "cleans up .tmp. files when rename fails"
    );
  } finally {
    rmSync(tempRoot, { recursive: true, force: true });
  }

  console.log("nightly-notes self-test passed");
}

function main() {
  const options = parseArguments(process.argv.slice(2));
  if (options.help) {
    console.log(`Usage: node scripts/nightly-notes.mjs --version <version> [options]

  --version <version>        Nightly version string (required)
  --from <ref>               Previous commit SHA or tag (optional)
  --to <ref>                 Target commit SHA or ref (default: HEAD)
  --repository <owner/repo>  Source repository for commit links (default: ${DEFAULT_REPOSITORY})
  --max-commits <count>      Maximum commits rendered per language (default: ${DEFAULT_MAX_COMMITS})
  --max-section-chars <n>    Maximum characters per language section (default: ${DEFAULT_MAX_SECTION_CHARS})
  --output <path>            Write Markdown to path instead of stdout
  --self-test                Run unit tests and exit`);
    return;
  }
  if (options.selfTest) {
    runSelfTest();
    return;
  }
  if (!options.version) fail("--version is required");
  const resolvedTo = git(["rev-parse", "--verify", `${options.to}^{commit}`]);
  const { effectiveFrom, commits } = resolveCommitList(options.from, resolvedTo);
  const markdown = renderNightlyNotes({
    version: options.version,
    toSha: resolvedTo,
    fromRef: effectiveFrom,
    repository: options.repository,
    commits,
    maxCommits: options.maxCommits,
    maxSectionChars: options.maxSectionChars
  });
  if (options.output) {
    const outPath = resolve(ROOT, options.output);
    writeOutputAtomically(outPath, markdown);
    console.log(`nightly release notes written to ${options.output}`);
  } else {
    process.stdout.write(markdown);
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  try {
    main();
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}
