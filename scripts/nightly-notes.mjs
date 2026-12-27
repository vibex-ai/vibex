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

function formatEntry(item, repository) {
  const prefix = item.scope ? `**${item.scope}**: ` : "";
  const breaking = item.breaking ? "[breaking] " : "";
  const link = `[\`${item.shortSha}\`](https://github.com/${repository}/commit/${item.shortSha})`;
  return `- ${breaking}${prefix}${item.summary} (${link})`;
}

export function renderNightlyNotes({
  version,
  toSha,
  fromRef = "",
  repository = DEFAULT_REPOSITORY,
  commits = []
}) {
  const shortTo = toSha.slice(0, 12);
  const grouped = new Map(GROUPS.map((group) => [group.key, []]));
  for (const commit of commits) {
    if (!commit?.subject?.trim()) continue;
    const item = classifyCommit(commit);
    grouped.get(item.group).push(item);
  }

  const enLines = [
    `Automated Nightly build \`${version}\` from [\`${shortTo}\`](https://github.com/${repository}/commit/${toSha}) on \`main\`.`,
    "",
    "> Nightly builds track daily development and may include unfinished changes. Vibex automatically creates a database backup snapshot before upgrading into Nightly."
  ];
  const zhLines = [
    `基于 \`main\` 分支 [\`${shortTo}\`](https://github.com/${repository}/commit/${toSha}) 自动构建的每日 Nightly 版本 \`${version}\`。`,
    "",
    "> Nightly 构建反映每日最新开发进度，可能包含尚未完全稳定的改动。切入或升级 Nightly 前，Vibex 会自动创建本地数据库备份快照。"
  ];

  let totalItems = 0;
  for (const group of GROUPS) {
    const items = grouped.get(group.key);
    if (!items || items.length === 0) continue;
    totalItems += items.length;
    enLines.push("", `### ${group.en}`, "");
    zhLines.push("", `### ${group.zh}`, "");
    for (const item of items) {
      const line = formatEntry(item, repository);
      enLines.push(line);
      zhLines.push(line);
    }
  }

  if (totalItems === 0) {
    const rangeNoteEn = fromRef
      ? `No new source commits since \`${fromRef.slice(0, 12)}\` (rebuild of \`${shortTo}\`).`
      : `Snapshot build of \`${shortTo}\`.`;
    const rangeNoteZh = fromRef
      ? `自 \`${fromRef.slice(0, 12)}\` 以来无新增源码提交（基于 \`${shortTo}\` 重新构建）。`
      : `基于 \`${shortTo}\` 的快照构建。`;
    enLines.push("", rangeNoteEn);
    zhLines.push("", rangeNoteZh);
  }

  return `## English\n\n${enLines.join("\n")}\n\n## 简体中文\n\n${zhLines.join("\n")}\n`;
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

function parseArguments(argv) {
  const options = {
    version: "",
    from: "",
    to: "HEAD",
    repository: process.env.GITHUB_REPOSITORY || DEFAULT_REPOSITORY,
    output: "",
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

  const empty = renderNightlyNotes({
    version: "0.1.15-nightly.2.20261213",
    toSha: "0123456789abcdef0123456789abcdef01234567",
    fromRef: "0123456789abcdef0123456789abcdef01234567",
    commits: []
  });
  assert(empty.includes("No new source commits"), "handles empty range in English");
  assert(empty.includes("无新增源码提交"), "handles empty range in Chinese");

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
    commits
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
