#!/usr/bin/env node
// Prepare the bilingual release notes document a tag publishes.
//
// The published notes are authored prose, not a commit dump: they explain what
// a reader can now do. Everything a script can derive is gathered here instead,
// so writing a release starts from the real range rather than a blank page.
//
// Modes:
//   --context <file>   Write the release brief: range, grouped commits, changed
//                      areas, the previous release's structure, and the open
//                      pull requests that landed in the range.
//   --scaffold         Create docs/operations/release-notes-v<version>.md and
//                      (for non-nightly versions)
//                      crates/vibex-ui/whats-new/<version>.json from the brief.
//                      Never overwrites existing files, and every machine-written
//                      placeholder is rejected by --check so an unfinished draft
//                      cannot reach a release page or bundled client catalog.
//   --check            Validate the release notes document and (for non-nightly
//                      versions) the bundled What's New JSON summary for <version>.
//
// Usage:
//   node scripts/release-notes.mjs --version 0.2.0 --context target/release-notes/context.md
//   node scripts/release-notes.mjs --version 0.2.0 --scaffold
//   node scripts/release-notes.mjs --version 0.2.0 --check

import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const VERSION_PATTERN = /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/u;
const SEMVER_NUMERIC_ID = /^(?:0|[1-9]\d*)$/u;
const SEMVER_PRE_ID = /^[0-9A-Za-z-]+$/u;
const KEBAB_CASE_PATTERN = /^[a-z0-9]+(?:-[a-z0-9]+)*$/u;
const FEATURE_FLAG_PATTERN = /^[a-z0-9][a-z0-9_-]*$/u;

const WHATS_NEW_SCHEMA_VERSION = 1;
const MAX_ITEMS_PER_RELEASE = 5;
const MAX_TITLE_CHARS_EN = 70;
const MAX_TITLE_CHARS_CJK = 40;
const MAX_SUMMARY_CHARS_EN = 160;
const MAX_SUMMARY_CHARS_CJK = 85;
const MAX_ACTION_LABEL_CHARS_EN = 24;
const MAX_ACTION_LABEL_CHARS_CJK = 10;
const MAX_DETAIL_BLOCKS_PER_ITEM = 6;
const MAX_DETAIL_TEXT_CHARS_EN = 1200;
const MAX_DETAIL_TEXT_CHARS_CJK = 600;
const MAX_DETAIL_CAPTION_CHARS_EN = 140;
const MAX_DETAIL_CAPTION_CHARS_CJK = 70;
const VALID_MEDIA_EXTENSIONS = [".png", ".jpg", ".jpeg", ".webp", ".gif", ".svg"];
const VALID_DATA_IMAGE_PREFIXES = [
  "data:image/png;",
  "data:image/jpeg;",
  "data:image/jpg;",
  "data:image/webp;",
  "data:image/gif;",
  "data:image/svg+xml;",
  "data:image/svg+xml,"
];

const VALID_PRESENTATIONS = new Set(["modal", "subtle", "silent"]);
const VALID_ITEM_KINDS = new Set(["highlight", "tip", "fix", "breaking"]);
const VALID_SURFACES = new Set(["desktop", "mobile", "tui"]);
const VALID_ACTION_KINDS = new Set([
  "open_settings_section",
  "open_plugins",
  "open_bot_link",
  "open_pairing",
  "open_release_notes"
]);
const VALID_SETTINGS_SECTIONS = new Set([
  "general",
  "appearance",
  "layout",
  "workbench",
  "session",
  "speech",
  "notifications",
  "about"
]);

// The desktop resolves these headings; English is required and the Chinese
// section is what a Chinese interface shows instead of falling back to English.
const LANGUAGE_SECTIONS = ["English", "中文"];
const USAGE = `usage: node scripts/release-notes.mjs --version <version> [options]

  --version <version>   Release version, without the leading v
  --previous-tag <tag>  Tag the range starts after (default: git describe)
  --context <file>      Write the release brief instead of printing it
  --scaffold            Create the notes and bundled What's New files for this version
  --check               Validate the notes and bundled What's New files for this version
`;

function fail(message) {
  throw new Error(message);
}

let atomicWriteCounter = 0;

function writeFileAtomically(filePath, content) {
  const dir = dirname(filePath);
  const base = basename(filePath);
  mkdirSync(dir, { recursive: true });
  let tmpPath = "";
  for (let attempt = 0; attempt < 64; attempt += 1) {
    const seq = atomicWriteCounter++;
    const candidate = join(dir, `.${base}.tmp.${process.pid}.${Date.now()}.${seq}`);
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
    fail(`could not allocate unique temporary file for ${filePath}`);
  }
  try {
    renameSync(tmpPath, filePath);
  } catch (error) {
    rmSync(tmpPath, { force: true });
    throw error;
  }
}

function git(argumentsList, fallback) {
  try {
    return execFileSync("git", argumentsList, {
      cwd: ROOT,
      encoding: "utf8",
      maxBuffer: 64 * 1024 * 1024,
      stdio: ["ignore", "pipe", "pipe"],
      timeout: 30_000
    }).trim();
  } catch {
    if (fallback !== undefined) return fallback;
    throw new Error(`git ${argumentsList.join(" ")} failed`);
  }
}

function parseArguments(argv) {
  const values = { mode: "context" };
  for (let index = 0; index < argv.length; index += 1) {
    const flag = argv[index];
    if (flag === "--help" || flag === "-h") return { help: true };
    if (flag === "--scaffold" || flag === "--check") {
      values.mode = flag.slice(2);
      continue;
    }
    const key = {
      "--version": "version",
      "--previous-tag": "previousTag",
      "--context": "context"
    }[flag];
    if (!key) fail(`unknown argument ${flag}`);
    const value = argv[index + 1];
    if (!value || value.startsWith("--")) fail(`${flag} requires a value`);
    index += 1;
    values[key] = value;
  }
  if (!values.version) fail("--version is required");
  if (!VERSION_PATTERN.test(values.version)) fail(`--version is not a release version: ${values.version}`);
  if (values.context) values.mode = "context";
  return values;
}

function notesPath(version, rootDir = ROOT) {
  return resolve(rootDir, "docs", "operations", `release-notes-v${version}.md`);
}

function whatsNewPath(version, rootDir = ROOT) {
  return resolve(rootDir, "crates", "vibex-ui", "whats-new", `${version}.json`);
}

export function isNightlyVersion(version) {
  if (typeof version !== "string") return false;
  const dash = version.indexOf("-");
  if (dash < 0) return false;
  return version.slice(dash + 1).split(".")[0] === "nightly";
}

function isPlainObject(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function isValidSemverNoBuild(value) {
  if (typeof value !== "string" || value.trim() !== value || value.includes("+")) {
    return false;
  }
  const dash = value.indexOf("-");
  const core = dash >= 0 ? value.slice(0, dash) : value;
  const pre = dash >= 0 ? value.slice(dash + 1) : "";
  const parts = core.split(".");
  if (parts.length !== 3 || !parts.every((part) => SEMVER_NUMERIC_ID.test(part))) {
    return false;
  }
  if (dash >= 0) {
    if (pre === "") return false;
    for (const id of pre.split(".")) {
      if (!SEMVER_PRE_ID.test(id)) return false;
      if (/^\d+$/u.test(id) && !SEMVER_NUMERIC_ID.test(id)) return false;
    }
  }
  return true;
}

function isKebabCase(value) {
  return typeof value === "string" && value.length > 0 && value.length <= 64 && KEBAB_CASE_PATTERN.test(value);
}

function isFeatureFlagKey(value) {
  return typeof value === "string" && value.length > 0 && value.length <= 64 && FEATURE_FLAG_PATTERN.test(value);
}

function containsPlaceholderMarker(value) {
  if (value.includes("<!--") || value.includes("-->")) return true;
  return value.split(/[^A-Za-z0-9]+/u).some((token) => token === "TODO" || token === "TBD");
}

function validateSingleCopy(problems, value, field, maxChars, forbidTrailingEllipsis) {
  if (typeof value !== "string") {
    problems.push(`\`${field}\` must be a string`);
    return;
  }
  const trimmed = value.trim();
  if (trimmed.length === 0) {
    problems.push(`\`${field}\` must not be empty`);
    return;
  }
  if (containsPlaceholderMarker(trimmed)) {
    problems.push(`\`${field}\` contains an unfinished placeholder marker`);
  }
  const charCount = [...trimmed].length;
  if (charCount > maxChars) {
    problems.push(`\`${field}\` exceeds ${maxChars} chars (got ${charCount})`);
  }
  if (forbidTrailingEllipsis && (trimmed.endsWith("…") || trimmed.endsWith("..."))) {
    problems.push(`\`${field}\` must not end with a trailing ellipsis`);
  }
}

function validateLocalizedText(problems, value, field, maxEn, maxCjk, forbidTrailingEllipsis) {
  if (!isPlainObject(value)) {
    problems.push(`\`${field}\` must be an object with \`en\` and \`zh-CN\``);
    return;
  }
  validateSingleCopy(problems, value.en, `${field}.en`, maxEn, forbidTrailingEllipsis);
  validateSingleCopy(problems, value["zh-CN"], `${field}.zh-CN`, maxCjk, forbidTrailingEllipsis);
  if (value["zh-TW"] !== undefined && value["zh-TW"] !== null) {
    validateSingleCopy(problems, value["zh-TW"], `${field}.zh-TW`, maxCjk, forbidTrailingEllipsis);
  }
}

// Mirrors crates/vibex-ui/src/whats_new.rs so CI catches schema, copy, and
// action drift before a release tag builds desktop or mobile artifacts.
function validateMediaSrc(problems, value, field, whatsNewDir) {
  if (typeof value !== "string" || value.trim() === "" || value.trim() !== value) {
    problems.push(`\`${field}\` must be a trimmed non-empty media source`);
    return;
  }
  if (value.startsWith("https://")) {
    try {
      const parsed = new URL(value);
      if (parsed.protocol !== "https:" || !parsed.hostname) {
        problems.push(`\`${field}\` must use https:// with a valid host`);
      }
    } catch {
      problems.push(`\`${field}\` is not a valid HTTPS URL`);
    }
    return;
  }
  if (value.startsWith("media/")) {
    const rel = value.slice("media/".length);
    if (
      rel.length === 0 ||
      rel.startsWith("/") ||
      rel.includes("\\") ||
      rel.split("/").some((seg) => seg === "" || seg === "." || seg === "..")
    ) {
      problems.push(`\`${field}\` has unsafe bundled media path \`${value}\``);
      return;
    }
    const lower = rel.toLowerCase();
    if (!VALID_MEDIA_EXTENSIONS.some((ext) => lower.endsWith(ext))) {
      problems.push(
        `\`${field}\` \`${value}\` must use a supported image/animation extension (.png, .jpg, .jpeg, .webp, .gif, .svg)`
      );
      return;
    }
    if (whatsNewDir) {
      const resolved = resolve(whatsNewDir, value);
      if (!existsSync(resolved)) {
        problems.push(`\`${field}\` references missing bundled media \`crates/vibex-ui/whats-new/${value}\``);
      }
    }
    return;
  }
  if (value.startsWith("data:image/")) {
    if (!VALID_DATA_IMAGE_PREFIXES.some((prefix) => value.startsWith(prefix))) {
      problems.push(`\`${field}\` uses an unsupported image data URI`);
    }
    return;
  }
  problems.push(`\`${field}\` must start with \`https://\`, \`media/\`, or \`data:image/\``);
}

function isValidAspectRatioHint(value) {
  if (typeof value !== "string") return false;
  const trimmed = value.trim();
  if (trimmed.toLowerCase() === "auto") return true;
  const parts = trimmed.split(":");
  if (parts.length !== 2) return false;
  const w = Number(parts[0].trim());
  const h = Number(parts[1].trim());
  if (!Number.isFinite(w) || !Number.isFinite(h) || w <= 0 || h <= 0) return false;
  const ratio = w / h;
  return ratio >= 0.5 && ratio <= 3.5;
}

function validateWhatsNewDetail(problems, detail, field, whatsNewDir) {
  if (!isPlainObject(detail)) {
    problems.push(`\`${field}\` must be an object`);
    return;
  }
  if (!Array.isArray(detail.blocks) || detail.blocks.length === 0) {
    problems.push(`\`${field}.blocks\` must be a non-empty array`);
    return;
  }
  if (detail.blocks.length > MAX_DETAIL_BLOCKS_PER_ITEM) {
    problems.push(`\`${field}.blocks\` has ${detail.blocks.length} blocks (max ${MAX_DETAIL_BLOCKS_PER_ITEM})`);
  }
  for (let i = 0; i < detail.blocks.length; i += 1) {
    const block = detail.blocks[i];
    const blockField = `${field}.blocks[${i}]`;
    if (!isPlainObject(block)) {
      problems.push(`\`${blockField}\` must be an object`);
      continue;
    }
    if (block.type === "text") {
      validateLocalizedText(
        problems,
        block.content,
        `${blockField}.content`,
        MAX_DETAIL_TEXT_CHARS_EN,
        MAX_DETAIL_TEXT_CHARS_CJK,
        false
      );
    } else if (block.type === "image") {
      validateMediaSrc(problems, block.src, `${blockField}.src`, whatsNewDir);
      if (block.darkSrc !== undefined && block.darkSrc !== null) {
        validateMediaSrc(problems, block.darkSrc, `${blockField}.darkSrc`, whatsNewDir);
      }
      if (block.zhSrc !== undefined && block.zhSrc !== null) {
        validateMediaSrc(problems, block.zhSrc, `${blockField}.zhSrc`, whatsNewDir);
      }
      if (block.zhDarkSrc !== undefined && block.zhDarkSrc !== null) {
        validateMediaSrc(problems, block.zhDarkSrc, `${blockField}.zhDarkSrc`, whatsNewDir);
      }
      if (block.animated !== undefined && block.animated !== null && typeof block.animated !== "boolean") {
        problems.push(`\`${blockField}.animated\` must be a boolean`);
      }
      if (block.alt !== undefined && block.alt !== null) {
        validateLocalizedText(
          problems,
          block.alt,
          `${blockField}.alt`,
          MAX_DETAIL_CAPTION_CHARS_EN,
          MAX_DETAIL_CAPTION_CHARS_CJK,
          false
        );
      }
      if (block.caption !== undefined && block.caption !== null) {
        validateLocalizedText(
          problems,
          block.caption,
          `${blockField}.caption`,
          MAX_DETAIL_CAPTION_CHARS_EN,
          MAX_DETAIL_CAPTION_CHARS_CJK,
          false
        );
      }
      if (block.aspectRatio !== undefined && block.aspectRatio !== null && !isValidAspectRatioHint(block.aspectRatio)) {
        problems.push(`\`${blockField}.aspectRatio\` \`${String(block.aspectRatio)}\` must be \`auto\` or \`W:H\` in 0.5..=3.5`);
      }
    } else {
      problems.push(`\`${blockField}.type\` \`${String(block.type)}\` must be \`text\` or \`image\``);
    }
  }
}

export function checkWhatsNew(rawJson, expectedVersion, options = {}) {
  const whatsNewDir = options?.whatsNewDir;
  let entry;
  try {
    entry = JSON.parse(rawJson);
  } catch (error) {
    return [`invalid JSON: ${error instanceof Error ? error.message : String(error)}`];
  }
  if (!isPlainObject(entry)) {
    return ["root value must be a JSON object"];
  }

  const problems = [];
  if (entry.schema !== WHATS_NEW_SCHEMA_VERSION) {
    problems.push(`unsupported schema version ${JSON.stringify(entry.schema)} (expected ${WHATS_NEW_SCHEMA_VERSION})`);
  }
  if (!isValidSemverNoBuild(entry.version)) {
    problems.push(`version \`${String(entry.version)}\` must be trimmed SemVer without build metadata`);
  } else if (expectedVersion && entry.version !== expectedVersion) {
    problems.push(`entry version \`${entry.version}\` does not match expected \`${expectedVersion}\``);
  }
  if (!VALID_PRESENTATIONS.has(entry.presentation)) {
    problems.push(`presentation \`${String(entry.presentation)}\` must be one of modal, subtle, silent`);
  }
  if (!Array.isArray(entry.items)) {
    problems.push("`items` must be an array");
    return problems;
  }

  const versionLabel = typeof entry.version === "string" && entry.version.trim() !== "" ? entry.version : expectedVersion ?? "<unknown>";
  if (entry.items.length > MAX_ITEMS_PER_RELEASE) {
    problems.push(`release \`${versionLabel}\` has ${entry.items.length} items (max ${MAX_ITEMS_PER_RELEASE})`);
  }
  if (entry.items.length === 0 && entry.presentation !== "silent") {
    problems.push(`release \`${versionLabel}\` has empty items and must set presentation to \`silent\``);
  }

  const seenIds = new Set();
  for (let index = 0; index < entry.items.length; index += 1) {
    const item = entry.items[index];
    if (!isPlainObject(item)) {
      problems.push(`item[${index}] in \`${versionLabel}\` must be an object`);
      continue;
    }

    const itemId = typeof item.id === "string" && item.id.trim() !== "" ? item.id : `item[${index}]`;
    if (!isKebabCase(item.id)) {
      problems.push(`item id \`${String(item.id)}\` in \`${versionLabel}\` must be lowercase kebab-case (1..=64 chars)`);
    } else if (seenIds.has(item.id)) {
      problems.push(`duplicate item id \`${item.id}\` in \`${versionLabel}\``);
    } else {
      seenIds.add(item.id);
    }

    if (!VALID_ITEM_KINDS.has(item.kind)) {
      problems.push(`item \`${itemId}\` in \`${versionLabel}\` has invalid kind \`${String(item.kind)}\``);
    }

    if (!Array.isArray(item.surfaces) || item.surfaces.length === 0) {
      problems.push(`item \`${itemId}\` in \`${versionLabel}\` must list at least one surface`);
    } else {
      const seenSurfaces = new Set();
      for (const surface of item.surfaces) {
        if (!VALID_SURFACES.has(surface)) {
          problems.push(`item \`${itemId}\` in \`${versionLabel}\` lists invalid surface \`${String(surface)}\``);
        } else if (seenSurfaces.has(surface)) {
          problems.push(`item \`${itemId}\` in \`${versionLabel}\` lists duplicate surface \`${surface}\``);
        } else {
          seenSurfaces.add(surface);
        }
      }
    }

    validateLocalizedText(problems, item.title, `${versionLabel}/${itemId}.title`, MAX_TITLE_CHARS_EN, MAX_TITLE_CHARS_CJK, false);
    validateLocalizedText(problems, item.summary, `${versionLabel}/${itemId}.summary`, MAX_SUMMARY_CHARS_EN, MAX_SUMMARY_CHARS_CJK, false);

    if (item.detail !== undefined && item.detail !== null) {
      validateWhatsNewDetail(problems, item.detail, `${versionLabel}/${itemId}.detail`, whatsNewDir);
    }

    if (item.action !== undefined && item.action !== null) {
      if (!isPlainObject(item.action)) {
        problems.push(`\`${versionLabel}/${itemId}.action\` must be an object`);
      } else {
        if (!VALID_ACTION_KINDS.has(item.action.kind)) {
          problems.push(`item \`${itemId}\` in \`${versionLabel}\` has invalid action kind \`${String(item.action.kind)}\``);
        } else if (item.action.kind === "open_settings_section") {
          if (!VALID_SETTINGS_SECTIONS.has(item.action.section)) {
            problems.push(`item \`${itemId}\` in \`${versionLabel}\` has invalid settings section \`${String(item.action.section)}\``);
          }
        } else if (item.action.section !== undefined) {
          problems.push(`item \`${itemId}\` in \`${versionLabel}\` must not set \`action.section\` for kind \`${item.action.kind}\``);
        }
        validateLocalizedText(
          problems,
          item.action.label,
          `${versionLabel}/${itemId}.action.label`,
          MAX_ACTION_LABEL_CHARS_EN,
          MAX_ACTION_LABEL_CHARS_CJK,
          true
        );
      }
    }

    if (item.requiresHostMinVersion !== undefined && item.requiresHostMinVersion !== null) {
      if (!isValidSemverNoBuild(item.requiresHostMinVersion)) {
        problems.push(
          `item \`${itemId}\` in \`${versionLabel}\` has invalid requiresHostMinVersion \`${String(item.requiresHostMinVersion)}\``
        );
      }
    }

    if (item.skipIfFeatureActive !== undefined && item.skipIfFeatureActive !== null) {
      if (!isFeatureFlagKey(item.skipIfFeatureActive)) {
        problems.push(
          `item \`${itemId}\` in \`${versionLabel}\` has invalid skipIfFeatureActive \`${String(item.skipIfFeatureActive)}\``
        );
      }
    }
  }

  return problems;
}

export function renderWhatsNewTemplate(version) {
  return `${JSON.stringify(
    {
      schema: WHATS_NEW_SCHEMA_VERSION,
      version,
      presentation: "modal",
      items: [
        {
          id: "headline-feature",
          kind: "highlight",
          surfaces: ["desktop", "mobile"],
          title: {
            en: "TODO: Headline feature title (<= 70 chars)",
            "zh-CN": "TODO：核心新功能标题（<= 40 字）"
          },
          summary: {
            en: "TODO: Explain in 1-2 short sentences what users can now do (<= 160 chars).",
            "zh-CN": "TODO：用 1-2 句说明用户现在可以完成什么（<= 85 字）。"
          }
        }
      ]
    },
    null,
    2
  )}\n`;
}

function previousTag(version) {
  const tag = `v${version}`;
  const exists = git(["rev-parse", "--verify", "--quiet", `${tag}^{commit}`], "");
  if (exists) return git(["describe", "--tags", "--abbrev=0", "--match", "v[0-9]*", `${tag}^`], "");
  return git(["describe", "--tags", "--abbrev=0", "--match", "v[0-9]*"], "");
}

function revisionFor(tag) {
  const exists = git(["rev-parse", "--verify", "--quiet", `${tag}^{commit}`], "");
  return exists ? tag : "HEAD";
}

// Conventional commit subjects carry the area a change belongs to in their
// scope, which is what a release brief groups by.
function classify(subject) {
  const match = /^([a-z]+)(?:\(([^)]*)\))?(!)?:[ \t]+(.+)$/u.exec(subject.trim());
  if (!match) return { type: "other", scope: "", breaking: false, summary: subject.trim() };
  const [, type, scope = "", bang, summary] = match;
  return { type, scope, breaking: bang === "!", summary };
}

function readCommits(from, to) {
  const range = from ? `${from}..${to}` : to;
  const raw = git(["log", "--no-merges", "--format=%H%x00%an%x00%ae%x00%s", range], "");
  return raw
    .split("\n")
    .filter((line) => line.length > 0)
    .map((line) => {
      const [sha, name, email, subject] = line.split("\u0000");
      return { sha, name, email, subject, ...classify(subject) };
    })
    .reverse();
}

function changedAreas(from, to) {
  const range = from ? `${from}..${to}` : to;
  const counts = new Map();
  for (const path of git(["diff", "--name-only", range], "").split("\n")) {
    if (path === "") continue;
    const parts = path.split("/");
    const area = parts.length === 1 ? "(root)" : parts.slice(0, 2).join("/");
    counts.set(area, (counts.get(area) ?? 0) + 1);
  }
  return [...counts.entries()].sort((left, right) => right[1] - left[1]);
}

function previousHeadings(tag) {
  if (!tag) return [];
  const document = git(["show", `${tag}:docs/operations/release-notes-v${tag.replace(/^v/u, "")}.md`], "");
  return document
    .split("\n")
    .filter((line) => /^#{2,3}[ \t]+\S/u.test(line))
    .slice(0, 40);
}

function openPullRequests(from) {
  // Pull requests are optional context: a repository that merges directly has
  // none, and a run without a token cannot list them.
  const since = from ? git(["log", "-1", "--format=%cI", from], "") : "";
  if (since === "") return [];
  try {
    const output = execFileSync(
      "gh",
      [
        "pr",
        "list",
        "--state",
        "merged",
        "--limit",
        "300",
        "--json",
        "number,title,mergedAt,author",
        "--jq",
        `.[] | select(.mergedAt >= "${since}") | "\\(.number)\t\\(.title)\t\\(.author.login)"`
      ],
      {
        cwd: ROOT,
        encoding: "utf8",
        stdio: ["ignore", "pipe", "ignore"],
        maxBuffer: 16 * 1024 * 1024,
        timeout: 30_000
      }
    ).trim();
    return output === "" ? [] : output.split("\n");
  } catch {
    return [];
  }
}

export function renderContext({ version, tag, from, commits, areas, headings, pullRequests }) {
  const lines = [
    `# Release brief — Vibex ${tag}`,
    "",
    `- Range: \`${from || "(start of history)"}...${tag}\``,
    `- Commits: ${commits.length}`,
    `- Merged pull requests in range: ${pullRequests.length}`,
    ""
  ];

  const breaking = commits.filter((commit) => commit.breaking);
  if (breaking.length > 0) {
    lines.push("## Breaking changes", "");
    for (const commit of breaking) lines.push(`- ${commit.subject} (${commit.sha.slice(0, 7)})`);
    lines.push("");
  }

  const byType = new Map();
  for (const commit of commits) {
    if (commit.type === "chore" && /^chore\(release\)/u.test(commit.subject)) continue;
    const list = byType.get(commit.type) ?? [];
    list.push(commit);
    byType.set(commit.type, list);
  }
  for (const type of ["feat", "fix", "perf", "refactor", "docs", "test", "build", "ci", "chore", "other"]) {
    const list = byType.get(type);
    if (!list || list.length === 0) continue;
    lines.push(`## ${type} (${list.length})`, "");
    const byScope = new Map();
    for (const commit of list) {
      const key = commit.scope || "(none)";
      const entries = byScope.get(key) ?? [];
      entries.push(commit);
      byScope.set(key, entries);
    }
    for (const [scope, entries] of byScope) {
      lines.push(`**${scope}**`, "");
      for (const commit of entries) lines.push(`- ${commit.summary} — \`${commit.sha.slice(0, 7)}\``);
      lines.push("");
    }
  }

  if (pullRequests.length > 0) {
    lines.push("## Merged pull requests", "", ...pullRequests.map((line) => `- ${line}`), "");
  }

  lines.push("## Changed areas", "", ...areas.map(([area, count]) => `- \`${area}\` — ${count} files`), "");

  if (headings.length > 0) {
    lines.push(`## Structure of the previous release notes (${from || "none"})`, "", ...headings.map((line) => `- \`${line}\``), "");
  }

  return lines.join("\n").trimEnd();
}

// A draft that still carries only comments is not a release note; the composer
// strips them, so the page would render empty. --check rejects that.
const PLACEHOLDER = /<!--[\s\S]*?-->/gu;

// Strips HTML comments until the text stops changing.
//
// One pass is not enough: an opening `<!--` nested inside a comment survives
// it, so `<!--<!--x-->-->` comes back as `-->` and a section that carries only
// comments would still look non-empty to `--check`. Repeating the replacement
// removes the leftovers a single pass creates.
function stripComments(text) {
  let stripped = text;
  for (;;) {
    const next = stripped.replace(PLACEHOLDER, "");
    if (next === stripped) return stripped;
    stripped = next;
  }
}

export function checkNotes(document) {
  const problems = [];
  const heading = /^#[ \t]+Vibex[ \t]+v?\S+/mu.test(document);
  if (!heading) problems.push("the document does not open with a `# Vibex v<version> Release Notes` heading");

  const sections = new Map();
  for (const match of document.matchAll(/^##[ \t]+(.+?)[ \t]*$/gmu)) {
    const start = match.index + match[0].length;
    const rest = document.slice(start);
    const next = /^##[ \t]/mu.exec(rest);
    sections.set(match[1].toLocaleLowerCase("en-US"), stripComments(next ? rest.slice(0, next.index) : rest).trim());
  }
  for (const language of LANGUAGE_SECTIONS) {
    const body = sections.get(language.toLocaleLowerCase("en-US"));
    if (body === undefined) problems.push(`the document has no \`## ${language}\` section`);
    else if (body === "") problems.push(`the \`## ${language}\` section is empty or only carries comments`);
  }
  return problems;
}

export function scaffoldReleaseFiles({ version, brief, rootDir = ROOT }) {
  const path = notesPath(version, rootDir);
  const nightly = isNightlyVersion(version);
  const summaryPath = nightly ? null : whatsNewPath(version, rootDir);
  const notesExists = existsSync(path);
  const summaryExists = summaryPath ? existsSync(summaryPath) : true;

  if (notesExists && summaryExists) {
    const existingList = summaryPath ? `${path} and ${summaryPath}` : path;
    fail(`${existingList} already exist; edit them instead of regenerating them`);
  }

  // The brief stays out of the document: it is working material with commit
  // subjects and internal paths, and an HTML comment would smuggle it into the
  // published page. It is written beside the notes under `target/` instead.
  const contextPath = resolve(rootDir, "target", "release-notes", `context-v${version}.md`);
  writeFileAtomically(contextPath, `${brief}\n`);

  let notesCreated = false;
  if (!notesExists) {
    const document = [
      `# Vibex v${version} Release Notes`,
      "",
      `- Released: ${new Date().toISOString().slice(0, 10)}`,
      "",
      "---",
      "",
      "## English",
      "",
      "<!--",
      "Write the release for a reader deciding whether to upgrade. Group by product",
      "area, name the API a change adds, and cite the pull request when there is one.",
      `The brief for this range is in target/release-notes/context-v${version}.md.`,
      "-->",
      "",
      "## 中文",
      "",
      "<!-- 中文段落与英文段落一一对应，标题与分组保持一致。 -->",
      ""
    ].join("\n");
    mkdirSync(dirname(path), { recursive: true });
    try {
      writeFileSync(path, document, { encoding: "utf8", flag: "wx" });
      notesCreated = true;
    } catch (error) {
      if (error && typeof error === "object" && error.code === "EEXIST") {
        fail(`${path} already exists; edit it instead of regenerating it`);
      }
      throw error;
    }
  }

  let whatsNewCreated = false;
  if (summaryPath && !summaryExists) {
    mkdirSync(dirname(summaryPath), { recursive: true });
    try {
      writeFileSync(summaryPath, renderWhatsNewTemplate(version), { encoding: "utf8", flag: "wx" });
      whatsNewCreated = true;
    } catch (error) {
      if (error && typeof error === "object" && error.code === "EEXIST") {
        fail(`${summaryPath} already exists; edit it instead of regenerating it`);
      }
      throw error;
    }
  }

  return { path, contextPath, whatsNewPath: summaryPath, notesCreated, whatsNewCreated };
}

function main(argv) {
  const options = parseArguments(argv);
  if (options.help) {
    console.log(USAGE);
    return;
  }
  const version = options.version;

  if (options.mode === "check") {
    const path = notesPath(version);
    if (!existsSync(path)) fail(`release notes are missing: docs/operations/release-notes-v${version}.md`);
    const problems = checkNotes(readFileSync(path, "utf8"));
    if (!isNightlyVersion(version)) {
      const summaryPath = whatsNewPath(version);
      if (!existsSync(summaryPath)) {
        problems.push(`bundled What's New summary is missing: crates/vibex-ui/whats-new/${version}.json`);
      } else {
        for (const issue of checkWhatsNew(readFileSync(summaryPath, "utf8"), version, {
          whatsNewDir: dirname(summaryPath)
        })) {
          problems.push(`crates/vibex-ui/whats-new/${version}.json: ${issue}`);
        }
      }
    }
    if (problems.length > 0) fail(`release notes for ${version} are not publishable:\n- ${problems.join("\n- ")}`);
    console.log(`release notes for ${version} are publishable`);
    return;
  }

  const tag = `v${version}`;
  const to = revisionFor(tag);
  const from = options.previousTag ?? previousTag(version);
  const commits = readCommits(from, to);
  const brief = renderContext({
    version,
    tag,
    from,
    commits,
    areas: changedAreas(from, to),
    headings: previousHeadings(from),
    pullRequests: openPullRequests(from)
  });

  if (options.mode === "scaffold") {
    const { path, contextPath, whatsNewPath: summaryPath, notesCreated, whatsNewCreated } = scaffoldReleaseFiles({
      version,
      brief
    });
    if (notesCreated) console.log(`release notes scaffold written to ${path}`);
    else console.log(`release notes already exist and were kept untouched: ${path}`);
    if (summaryPath) {
      if (whatsNewCreated) console.log(`bundled What's New scaffold written to ${summaryPath}`);
      else console.log(`bundled What's New summary already exists and was kept untouched: ${summaryPath}`);
    }
    console.log(`release brief written to ${contextPath}`);
    return;
  }

  if (options.context) {
    const path = resolve(ROOT, options.context);
    writeFileAtomically(path, `${brief}\n`);
    console.log(`release brief written to ${options.context}`);
    return;
  }
  process.stdout.write(`${brief}\n`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  try {
    main(process.argv.slice(2));
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}
