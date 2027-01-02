#!/usr/bin/env node
// Compose the GitHub Release body for a Vibex tag.
//
// One release page carries three parts, in this order:
//
//   1. the tagged bilingual notes, one level-two section per language;
//   2. a Downloads table rendered from the assets this run is about to upload;
//   3. the contributor credits and the comparison link that close the page.
//
// English is the release's primary language. The notes carry one section per
// language, while the Downloads table and the closing sections are English only
// and follow both note sections, so a reader picks a language once and the
// shared release data stays in one place.
//
// The page deliberately carries no per-change list: a range of several hundred
// commits makes one, and the bilingual notes above already say what changed in
// the terms a reader cares about. Only the facts a change list adds survive
// here — who authored the release, who contributed for the first time, and
// where the full comparison is.
//
// The credits come from two inputs. GitHub's generated notes name each new
// contributor's first pull request, but only for merged pull requests; a range
// built from direct commits generates none. The publish job therefore resolves
// each range author's GitHub account and passes an email-to-login map in. The
// composer names every author in a Contributors section — the release page
// renders an avatar for each @ mention — and keeps the generated notes' pull
// request links for the New Contributors section. Without a map, the composer
// falls back to the generated notes and then to the commit log, crediting by
// name when no login is known.
//
// Usage:
//   node scripts/release-body.mjs \
//     --version 0.1.1 --tag v0.1.1 \
//     --notes docs/operations/release-notes-v0.1.1.md \
//     --assets target/publish \
//     --changelog target/release-body/generated-changelog.md \
//     --contributors target/release-body/contributors.txt \
//     --previous-tag v0.1.0 \
//     --output target/release-body/vibex-release-body.md
//
// Every path is resolved against the repository root. `--output` is optional
// and prints the body instead of writing it; `--assets`, `--changelog` and
// `--contributors` are optional so a local draft can be composed before any
// build exists.

import { execFileSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  renameSync,
  rmSync,
  statSync,
  writeFileSync
} from "node:fs";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const DEFAULT_REPOSITORY = "vibex-ai/vibex";
export const GITHUB_RELEASE_BODY_LIMIT = 125_000;
// Keep generous headroom under GitHub's 125,000-character Release body limit
// for workflow-appended trailers such as `<!-- vibex-source-sha: ... -->`.
export const DEFAULT_MAX_RELEASE_BODY_CHARS = 115_000;
const SECTION_SEPARATOR = "\n\n---\n\n";
const VERSION_PATTERN = /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/u;
const REPOSITORY_PATTERN = /^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/u;
// GitHub logins are alphanumeric with single hyphens and no leading or trailing
// hyphen; bots carry a `[bot]` suffix and are not people to credit.
const LOGIN_PATTERN = /^[A-Za-z0-9](?:[A-Za-z0-9-]{0,37}[A-Za-z0-9])?$/u;

// Desktop platforms in the order the release page lists them. Each row pairs
// the desktop package with the headless server tarball for the same operating
// system and architecture, because both are downloaded from the same release.
const DESKTOP_PLATFORMS = [
  { os: "windows", arch: "x86_64", label: "Windows x64" },
  { os: "windows", arch: "aarch64", label: "Windows ARM64" },
  { os: "macos", arch: "aarch64", label: "macOS Apple Silicon" },
  { os: "macos", arch: "x86_64", label: "macOS Intel" },
  { os: "linux", arch: "x86_64", label: "Linux x64" },
  { os: "linux", arch: "aarch64", label: "Linux ARM64" }
];

const MOBILE_PLATFORMS = ["Android arm64", "iOS"];

const USAGE = `usage: node scripts/release-body.mjs --version <version> --notes <file> [options]

  --version <version>             Release version, without the leading v
  --tag <tag>                     Release tag (default: v<version>)
  --repository <owner/name>       GitHub release repository (default: $GITHUB_REPOSITORY or ${DEFAULT_REPOSITORY})
  --source-repository <owner/name> GitHub source repository for commit compare links (default: --repository)
  --notes <file>                  Tagged release notes document with one section per language
  --assets <directory>            Published asset directory used to render the Downloads table
  --changelog <file>              GitHub generated release notes; its names and links are reused
  --contributors <file>           Email-to-login map for the release range (email<TAB>login)
  --previous-tag <tag>            Tag or commit the page compares against (default: git describe of the tag)
  --to-ref <ref>                  Target git ref for log & compare links when tag lives in another repo
  --max-length <chars>            Hard character cap for the composed body (default: ${DEFAULT_MAX_RELEASE_BODY_CHARS})
  --output <file>                 Write the body here instead of printing it
`;

function fail(message) {
  throw new Error(message);
}

let atomicWriteCounter = 0;

export function writeOutputAtomically(outputPath, content) {
  const dir = dirname(outputPath);
  const base = basename(outputPath);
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
    fail(`could not allocate unique temporary file for ${outputPath}`);
  }
  try {
    renameSync(tmpPath, outputPath);
  } catch (error) {
    rmSync(tmpPath, { force: true });
    throw error;
  }
}

function git(argumentsList, cwd = ROOT) {
  return execFileSync("git", argumentsList, {
    cwd,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
    stdio: ["ignore", "pipe", "pipe"],
    timeout: 30_000
  }).trim();
}

function parseArguments(argv) {
  const values = {};
  for (let index = 0; index < argv.length; index += 1) {
    const flag = argv[index];
    if (flag === "--help" || flag === "-h") return { help: true };
    const key = {
      "--version": "version",
      "--tag": "tag",
      "--repository": "repository",
      "--source-repository": "sourceRepository",
      "--notes": "notes",
      "--assets": "assets",
      "--changelog": "changelog",
      "--contributors": "contributors",
      "--previous-tag": "previousTag",
      "--to-ref": "toRef",
      "--max-length": "maxLength",
      "--output": "output"
    }[flag];
    if (!key) fail(`unknown argument ${flag}`);
    const value = argv[index + 1];
    if (!value || value.startsWith("--")) fail(`${flag} requires a value`);
    index += 1;
    values[key] = value;
  }
  if (!values.version) fail("--version is required");
  if (!values.notes) fail("--notes is required");
  return values;
}

// Level-two headings and their bodies, ignoring headings inside fenced code
// blocks. The notes document uses one section per language, and a diff block
// can otherwise look like a heading in the middle of a migration snippet.
export function parseNotesSections(document) {
  const lines = document.replace(/\r\n?/gu, "\n").split("\n");
  const sections = [];
  let current = null;
  let fence = null;
  for (const line of lines) {
    const marker = /^\s*(`{3,}|~{3,})/u.exec(line);
    if (marker) {
      if (fence === null) fence = marker[1][0];
      else if (fence === marker[1][0]) fence = null;
    }
    if (fence === null) {
      const heading = /^##[ \t]+(.+?)[ \t]*$/u.exec(line);
      if (heading) {
        if (current) sections.push(current);
        current = { heading: heading[1], lines: [] };
        continue;
      }
    }
    if (current) current.lines.push(line);
  }
  if (current) sections.push(current);
  return sections.map((section) => ({
    heading: section.heading,
    body: trimSection(section.lines.join("\n"))
  }));
}

// Drop the horizontal rules a document uses to separate its sections, and the
// trailing blank lines that would otherwise stack before the next separator.
function trimSection(content) {
  const lines = content.replace(/\r\n?/gu, "\n").split("\n");
  while (lines.length > 0 && (lines[0].trim() === "" || /^(?:---|\*\*\*|___)$/u.test(lines[0].trim()))) {
    lines.shift();
  }
  while (lines.length > 0) {
    const last = lines[lines.length - 1].trim();
    if (last !== "" && !/^(?:---|\*\*\*|___)$/u.test(last)) break;
    lines.pop();
  }
  return lines.join("\n").trimEnd();
}

function findSection(sections, headings) {
  for (const heading of headings) {
    const section = sections.find(
      (candidate) => candidate.heading.toLocaleLowerCase("en-US") === heading.toLocaleLowerCase("en-US") && candidate.body !== ""
    );
    if (section) return section;
  }
  return null;
}

// Mirror the resolution the desktop About page uses: English is required, and
// the first Chinese heading a document carries wins, most specific first.
function pickNotesSections(document) {
  const sections = parseNotesSections(document);
  return {
    english: findSection(sections, ["English"]),
    chinese: findSection(sections, ["简体中文", "簡體中文", "中文", "繁體中文", "繁体中文"])
  };
}

function desktopArtifacts(version, { os, arch }) {
  if (os === "windows") {
    return [{ name: `vibex-${version}-windows-${arch}-nsis.exe`, label: "Installer" }];
  }
  if (os === "macos") {
    return [{ name: `vibex-${version}-macos-${arch}-app.dmg`, label: "Disk image" }];
  }
  return [
    { name: `vibex-${version}-linux-${arch}-appimage.AppImage`, label: "AppImage" },
    { name: `vibex-${version}-linux-${arch}-deb.deb`, label: "deb" },
    { name: `vibex-${version}-linux-${arch}-rpm.rpm`, label: "RPM" }
  ];
}

function mobileArtifacts(version) {
  return {
    "Android arm64": [
      { name: `vibex-${version}-android-arm64.apk`, label: "APK" },
      { name: `vibex-${version}-android-arm64.aab`, label: "AAB" }
    ],
    iOS: [
      { name: `vibex-${version}-ios-unsigned.ipa`, label: "Unsigned IPA" },
      { name: `vibex-${version}-ios-simulator.app.zip`, label: "Simulator app" },
      // The nsh host links a static library, not the GPUI client's
      // XCFramework; the row falls back to a dash when neither is published.
      { name: `vibex-${version}-ios-xcframework.zip`, label: "XCFramework" },
      { name: `vibex-${version}-ios-staticlib.zip`, label: "Static library" }
    ]
  };
}

// Render the Downloads table from the exact file names the release publishes.
// A platform whose job produced no artifact keeps its row only when the other
// column has something to offer, and an absent artifact reads as a dash rather
// than a link that 404s.
export function renderDownloads({ version, repository, tag, assetNames }) {
  const names = new Set(assetNames);
  const link = (name) => `https://github.com/${repository}/releases/download/${tag}/${name}`;
  const rows = [];
  let hasMacosDesktop = false;
  for (const platform of DESKTOP_PLATFORMS) {
    const desktop = desktopArtifacts(version, platform).filter((artifact) => names.has(artifact.name));
    const serverName = `vibex-server-${version}-${platform.os}-${platform.arch}.tar.gz`;
    const hasServer = names.has(serverName);
    if (desktop.length === 0 && !hasServer) continue;
    if (platform.os === "macos" && desktop.length > 0) hasMacosDesktop = true;
    rows.push({
      platform: platform.label,
      desktop: desktop.length > 0 ? desktop.map((artifact) => `[${artifact.label}](${link(artifact.name)})`).join(" · ") : "—",
      server: hasServer ? `[Server tarball](${link(serverName)})` : "—"
    });
  }

  const mobile = mobileArtifacts(version);
  const mobileRows = [];
  for (const platform of MOBILE_PLATFORMS) {
    const artifacts = mobile[platform].filter((artifact) => names.has(artifact.name));
    if (artifacts.length === 0) continue;
    mobileRows.push(`| ${platform} | ${artifacts.map((artifact) => `[${artifact.label}](${link(artifact.name)})`).join(" · ")} |`);
  }

  if (rows.length === 0 && mobileRows.length === 0) return "";

  const lines = ["## Downloads", ""];
  if (rows.length > 0) {
    lines.push("| Platform | Desktop client | Server package |", "| --- | --- | --- |");
    for (const row of rows) lines.push(`| ${row.platform} | ${row.desktop} | ${row.server} |`);
    lines.push("");
  }
  if (mobileRows.length > 0) {
    lines.push("### Mobile", "", "| Platform | Package |", "| --- | --- |", ...mobileRows, "");
  }
  if (names.has("SHA256SUMS")) {
    lines.push(`Every artifact publishes a SHA-256 sidecar; [SHA256SUMS](${link("SHA256SUMS")}) covers the whole release.`, "");
  }
  if (hasMacosDesktop) {
    lines.push(
      "> [!NOTE]",
      '> **macOS first launch:** The macOS `.dmg` is ad-hoc signed and not yet notarized by Apple, so Gatekeeper blocks the first launch (*"Apple cannot check it for malicious software"*). Click **Done**, then open **System Settings → Privacy & Security**, scroll down, and click **Open Anyway** (macOS 14 and earlier: right-click **Vibex** in Applications and choose **Open**).',
      ">",
      "> **macOS 首次打开提示：** macOS `.dmg` 目前使用 ad-hoc 签名、尚未经过 Apple 公证，首次打开会提示「无法打开“Vibex”，因为 Apple 无法检查其是否包含恶意软件」。点击 **好 / 完成** 后，前往 **系统设置 → 隐私与安全性** 底部点击 **仍要打开** 即可（macOS 14 及更早版本可在「应用程序」中右键 **Vibex → 打开**）。"
    );
  }
  return lines.join("\n").trimEnd();
}

// Credits and the comparison link: the part of a generated changelog the notes
// cannot state themselves. `contributors` and `newContributors` hold
// ready-to-render list lines, so a GitHub-generated credit keeps the pull
// request it points at, while a resolved login is the @ mention that gives the
// release page an avatar.
export function renderClosing({
  repository,
  compareRepository = repository,
  from,
  to,
  compareTo = to,
  contributors = [],
  newContributors = [],
  fullChangelog = ""
}) {
  const lines = [];
  if (contributors.length > 0) {
    lines.push("## Contributors", "", ...contributors, "");
  }
  if (newContributors.length > 0) {
    lines.push("## New Contributors", "", ...newContributors, "");
  }
  const comparison =
    fullChangelog.trim() ||
    (from
      ? `**Full Changelog**: https://github.com/${compareRepository}/compare/${from}...${compareTo}`
      : `**Full Changelog**: https://github.com/${repository}/releases/tag/${to}`);
  lines.push(comparison);
  return lines.join("\n").trimEnd();
}

// The publish job resolves each author email to a GitHub login and writes one
// `email<TAB>login` line per account. Email is the identity because every
// commit records one and a contributor keeps it across author-name changes.
export function parseContributorMap(document) {
  const map = new Map();
  for (const line of document.replace(/\r\n?/gu, "\n").split("\n")) {
    if (line.trim() === "" || line.trimStart().startsWith("#")) continue;
    const [email, login] = line.split("\t");
    const address = (email ?? "").trim().toLocaleLowerCase("en-US");
    const handle = (login ?? "").trim().replace(/^@/u, "");
    if (address === "" || !LOGIN_PATTERN.test(handle)) continue;
    map.set(address, handle);
  }
  return map;
}

// The parts of GitHub's generated notes this page keeps. Its "What's Changed"
// list is dropped on purpose: several hundred commits per release make it
// longer than everything a reader came for. The authors it names are still
// collected, because a merged pull request is one more way a contributor
// reaches the release, and its login may resolve where the commit email did
// not.
export function parseGeneratedNotes(body) {
  const lines = body.replace(/\r\n?/gu, "\n").split("\n");
  const authors = [];
  const newContributors = [];
  let section = null;
  const remember = (login) => {
    if (!LOGIN_PATTERN.test(login)) return;
    if (authors.some((author) => author.toLocaleLowerCase("en-US") === login.toLocaleLowerCase("en-US"))) return;
    authors.push(login);
  };
  for (const line of lines) {
    if (/^##[ \t]+What's Changed[ \t]*$/u.test(line)) {
      section = "changes";
      continue;
    }
    if (/^##[ \t]+New Contributors[ \t]*$/u.test(line)) {
      section = "new";
      continue;
    }
    if (/^##[ \t]/u.test(line)) {
      section = null;
      continue;
    }
    if (section === "changes") {
      // A generated change entry ends with ` by @author in <pull request>`;
      // any other @ in the title is a mention, not the author.
      const author =
        / by @([A-Za-z0-9-]+(?:\[bot\])?) in https:\/\/github\.com\/[^/\s]+\/[^/\s]+\/pull\/\d+/u.exec(line);
      if (author && !author[1].endsWith("[bot]")) remember(author[1]);
    } else if (section === "new" && /^\*[ \t]+\S/u.test(line)) {
      newContributors.push(line.trimEnd());
      const mention = /^\*[ \t]+@([A-Za-z0-9-]+(?:\[bot\])?)/u.exec(line);
      if (mention && !mention[1].endsWith("[bot]")) remember(mention[1]);
    }
  }
  const comparison = lines.find((line) => /^\*\*Full Changelog\*\*:/u.test(line.trim()));
  return { authors, newContributors, fullChangelog: comparison?.trim() ?? "" };
}

// Walk the range once and keep the first commit per author email, oldest
// first. `contributors` is everyone who authored the release, and
// `newContributors` is the subset with no commit before the previous tag. A
// login from the email map is what renders an avatar; without one the author
// is still credited by name.
function readGitRange({ from, to, loginByEmail = new Map() }) {
  const range = from ? `${from}..${to}` : to;
  // A tag that has not been created yet — a local draft before the tag push —
  // leaves no range to read. The page then carries the comparison link alone
  // rather than failing the release over a courtesy credit.
  let raw = "";
  let history = "";
  try {
    raw = git(["log", "--no-merges", "--format=%an%x00%ae", range]);
    history = from ? git(["log", "--format=%ae", from]) : "";
  } catch {
    return { contributors: [], newContributors: [] };
  }
  const commits = raw
    .split("\n")
    .filter((line) => line.length > 0)
    .map((line) => {
      const [name, email] = line.split("\u0000");
      return { name, email };
    })
    .reverse();

  const known = new Set();
  for (const email of history.split("\n")) {
    if (email !== "") known.add(email.toLocaleLowerCase("en-US"));
  }
  const seen = new Set();
  const contributors = [];
  const newContributors = [];
  for (const commit of commits) {
    // Automated commits carry a `[bot]` author; they are not people to
    // credit, and an unresolved bot would otherwise reach the list by name.
    if (/\[bot\]/u.test(commit.name) || /\[bot\]/u.test(commit.email)) continue;
    const key = commit.email.toLocaleLowerCase("en-US");
    if (seen.has(key)) continue;
    seen.add(key);
    const login = loginByEmail.get(key);
    const entry = login ? { login } : { name: commit.name };
    contributors.push(entry);
    if (!known.has(key)) newContributors.push(entry);
  }
  return { contributors, newContributors };
}

function previousTagFor(to) {
  try {
    return git(["describe", "--tags", "--abbrev=0", "--match", "v[0-9]*", `${to}^`]);
  } catch {
    return "";
  }
}

function revisionFor(tag) {
  try {
    git(["rev-parse", "--verify", "--quiet", `${tag}^{commit}`]);
    return tag;
  } catch {
    return "HEAD";
  }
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

function formatTruncationNotice({ language, compareUrl, isComparisonRange }) {
  if (language === "zh") {
    const link = isComparisonRange
      ? `[完整提交对比](${compareUrl})`
      : `[完整变更记录](${compareUrl})`;
    return `> *为满足 GitHub Release 正文长度上限，本节内容已截断。完整变更请查看${link}。*`;
  }
  const link = isComparisonRange
    ? `[full comparison](${compareUrl})`
    : `[full changelog](${compareUrl})`;
  return `> *Release notes truncated to stay within GitHub's release body limit. See the ${link} for all changes.*`;
}

export function trimMarkdownSection(body, maxChars, notice) {
  if (body.length <= maxChars) return body;
  if (maxChars <= 0) return "";
  if (notice.length >= maxChars) {
    return sliceSafe(notice, maxChars);
  }
  const contentBudget = maxChars - notice.length - 2;
  if (contentBudget <= 0) {
    return notice;
  }

  const lines = body.replace(/\r\n?/gu, "\n").split("\n");
  const kept = [];
  let keptLen = 0;
  let openFenceChar = null;
  let openFenceLen = 0;
  let openFenceStartIndex = -1;

  for (const line of lines) {
    const addition = kept.length === 0 ? line.length : 1 + line.length;
    if (keptLen + addition > contentBudget) {
      break;
    }
    const fenceMatch = /^\s*(`{3,}|~{3,})/u.exec(line);
    if (fenceMatch) {
      const marker = fenceMatch[1];
      if (openFenceChar === null) {
        openFenceChar = marker[0];
        openFenceLen = marker.length;
        openFenceStartIndex = kept.length;
      } else if (
        marker[0] === openFenceChar &&
        marker.length >= openFenceLen &&
        /^\s*(?:`{3,}|~{3,})\s*$/u.test(line)
      ) {
        openFenceChar = null;
        openFenceLen = 0;
        openFenceStartIndex = -1;
      }
    }
    kept.push(line);
    keptLen += addition;
  }

  if (openFenceChar !== null) {
    if (openFenceStartIndex > 0) {
      kept.length = openFenceStartIndex;
    } else {
      const closingFence = openFenceChar.repeat(openFenceLen);
      while (
        kept.length > 0 &&
        kept.join("\n").length + 1 + closingFence.length > contentBudget
      ) {
        kept.pop();
      }
      if (kept.length > 0) {
        kept.push(closingFence);
      }
    }
  }

  while (kept.length > 0) {
    const last = kept[kept.length - 1].trim();
    if (
      last === "" ||
      /^(?:---|\*\*\*|___)$/u.test(last) ||
      /^#{2,6}[ \t]+/u.test(last)
    ) {
      kept.pop();
      continue;
    }
    break;
  }

  if (kept.length === 0) {
    const firstLine = lines[0] ?? "";
    const startsFence = /^\s*(`{3,}|~{3,})/u.test(firstLine);
    if (!startsFence && firstLine.trim() !== "" && contentBudget >= 2) {
      const snippet = sliceSafe(firstLine, contentBudget - 1).trimEnd();
      if (snippet.length > 0) {
        return `${snippet}…\n\n${notice}`;
      }
    }
    return notice;
  }

  return `${kept.join("\n").trimEnd()}\n\n${notice}`;
}

function trimCreditList(lines, maxChars, omittedLabel) {
  if (lines.length === 0) return [];
  const full = lines.join("\n");
  if (full.length <= maxChars) return lines;
  const kept = [];
  let keptLen = 0;
  for (let index = 0; index < lines.length; index += 1) {
    const line = lines[index];
    const remaining = lines.length - (index + 1);
    const suffix = remaining > 0 ? `\n* …and ${remaining} more ${omittedLabel}` : "";
    const nextLen = (kept.length === 0 ? line.length : keptLen + 1 + line.length) + suffix.length;
    if (nextLen > maxChars) break;
    keptLen = kept.length === 0 ? line.length : keptLen + 1 + line.length;
    kept.push(line);
  }
  const omitted = lines.length - kept.length;
  if (omitted > 0) {
    const summaryLine = `* …and ${omitted} more ${omittedLabel}`;
    if (kept.length === 0 && summaryLine.length > maxChars) {
      return [];
    }
    kept.push(summaryLine);
  }
  return kept;
}

function fitClosingToBudget({
  repository,
  compareRepository,
  from,
  to,
  compareTo,
  contributors,
  newContributors,
  fullChangelog,
  maxClosingChars
}) {
  const full = renderClosing({
    repository,
    compareRepository,
    from,
    to,
    compareTo,
    contributors,
    newContributors,
    fullChangelog
  });
  if (full.length <= maxClosingChars) return full;

  const comparisonOnly = renderClosing({
    repository,
    compareRepository,
    from,
    to,
    compareTo,
    contributors: [],
    newContributors: [],
    fullChangelog
  });
  if (comparisonOnly.length >= maxClosingChars) {
    return comparisonOnly;
  }

  let budgetLeft = maxClosingChars - comparisonOnly.length;
  let trimmedContributors = [];
  if (contributors.length > 0) {
    // Overhead for "## Contributors\n\n" + "\n\n" before the next block.
    const headingOverhead = "## Contributors\n\n".length + 2;
    if (budgetLeft > headingOverhead) {
      trimmedContributors = trimCreditList(
        contributors,
        budgetLeft - headingOverhead,
        "contributors"
      );
      if (trimmedContributors.length > 0) {
        budgetLeft -= headingOverhead + trimmedContributors.join("\n").length;
      }
    }
  }

  let trimmedNewContributors = [];
  if (newContributors.length > 0) {
    const headingOverhead = "## New Contributors\n\n".length + 2;
    if (budgetLeft > headingOverhead) {
      trimmedNewContributors = trimCreditList(
        newContributors,
        budgetLeft - headingOverhead,
        "new contributors"
      );
    }
  }

  return renderClosing({
    repository,
    compareRepository,
    from,
    to,
    compareTo,
    contributors: trimmedContributors,
    newContributors: trimmedNewContributors,
    fullChangelog
  });
}

export function buildReleaseBody({
  version,
  repository,
  sourceRepository = repository,
  tag,
  toRef = "",
  notesDocument,
  assetNames = [],
  changelog = "",
  contributorMap = "",
  from = "",
  maxLength = DEFAULT_MAX_RELEASE_BODY_CHARS
}) {
  if (!Number.isFinite(maxLength) || maxLength < 1) {
    fail(`--max-length must be a positive integer: ${maxLength}`);
  }
  const lengthLimit = Math.floor(maxLength);
  const notes = pickNotesSections(notesDocument);
  if (!notes.english) {
    fail("release notes carry no English section; add a level-two `## English` heading");
  }
  const downloads = renderDownloads({ version, repository, tag, assetNames });

  const generated = parseGeneratedNotes(changelog);
  const loginByEmail = parseContributorMap(contributorMap);
  const gitTo = toRef || tag;
  const range =
    from || loginByEmail.size > 0
      ? readGitRange({ from, to: gitTo, loginByEmail })
      : { contributors: [], newContributors: [] };

  // Every author in the range, plus any pull-request author the generated
  // notes name that the commit map did not resolve. A resolved login is an @
  // mention and therefore an avatar on the release page; an unresolved author
  // keeps their name rather than disappearing from the credit. Without a map
  // the commit log can only offer names, and a generated @ login is strictly
  // better than a name, so the login list replaces it instead of duplicating
  // the same person twice.
  const credits = [];
  const seenLogins = new Set();
  const seenNames = new Set();
  const addCredit = (entry) => {
    const handle = entry.login?.toLocaleLowerCase("en-US");
    if (entry.login) {
      if (seenLogins.has(handle) || seenNames.has(handle)) return;
      seenLogins.add(handle);
      credits.push(entry);
      return;
    }
    const name = entry.name.toLocaleLowerCase("en-US");
    if (seenNames.has(name) || seenLogins.has(name)) return;
    seenNames.add(name);
    credits.push(entry);
  };
  if (loginByEmail.size > 0 || generated.authors.length === 0) {
    for (const entry of range.contributors) addCredit(entry);
  }
  for (const login of generated.authors) addCredit({ login });
  const contributorLines = credits.map((entry) => `* ${entry.login ? `@${entry.login}` : entry.name}`);
  const newContributorLines = [];
  if (generated.newContributors.length > 0) {
    newContributorLines.push(...generated.newContributors);
  } else {
    const seenNew = new Set();
    for (const entry of range.newContributors) {
      const key = entry.login ? `login:${entry.login.toLocaleLowerCase("en-US")}` : `name:${entry.name}`;
      if (seenNew.has(key)) continue;
      seenNew.add(key);
      newContributorLines.push(`* ${entry.login ? `@${entry.login}` : entry.name} made their first contribution`);
    }
  }

  const closingOptions = {
    repository,
    compareRepository: sourceRepository,
    from,
    to: tag,
    compareTo: gitTo,
    contributors: contributorLines,
    newContributors: newContributorLines,
    fullChangelog: generated.fullChangelog
  };
  let closing = renderClosing(closingOptions);

  const assemble = (englishBody, chineseBody, closingText) => {
    const parts = [`## English\n\n${englishBody}`];
    if (notes.chinese) parts.push(`## ${notes.chinese.heading}\n\n${chineseBody}`);
    if (downloads !== "") parts.push(downloads);
    if (closingText !== "") parts.push(closingText);
    return `${parts.join(SECTION_SEPARATOR)}\n`;
  };

  const untrimmed = assemble(notes.english.body, notes.chinese?.body ?? "", closing);
  if (untrimmed.length <= lengthLimit) {
    return untrimmed;
  }

  const fallbackCompareUrl = from
    ? `https://github.com/${sourceRepository}/compare/${from}...${gitTo}`
    : `https://github.com/${repository}/releases/tag/${tag}`;
  const compareUrl =
    /https:\/\/[^\s)<>]+/u.exec(generated.fullChangelog)?.[0] ?? fallbackCompareUrl;
  const isComparisonRange = compareUrl.includes("/compare/");
  const enNotice = formatTruncationNotice({
    language: "en",
    compareUrl,
    isComparisonRange
  });
  const zhNotice = notes.chinese
    ? formatTruncationNotice({
        language: "zh",
        compareUrl,
        isComparisonRange
      })
    : "";

  const computeNotesBudget = (closingText) => {
    const fixedParts = [downloads, closingText].filter((part) => part !== "");
    const sectionCount = (notes.chinese ? 2 : 1) + fixedParts.length;
    const separatorsLen = (sectionCount - 1) * SECTION_SEPARATOR.length;
    const fixedLen = fixedParts.reduce((sum, part) => sum + part.length, 0);
    const headingsLen =
      "## English\n\n".length +
      (notes.chinese ? `## ${notes.chinese.heading}\n\n`.length : 0);
    return lengthLimit - separatorsLen - fixedLen - headingsLen - 1;
  };

  const minNotesBudget = enNotice.length + zhNotice.length;
  let availableNotesChars = computeNotesBudget(closing);
  if (
    availableNotesChars < minNotesBudget &&
    (contributorLines.length > 0 || newContributorLines.length > 0)
  ) {
    const maxClosingChars = Math.max(0, closing.length - (minNotesBudget - availableNotesChars));
    closing = fitClosingToBudget({
      ...closingOptions,
      maxClosingChars
    });
    availableNotesChars = computeNotesBudget(closing);
  }

  if (availableNotesChars < minNotesBudget) {
    fail(
      `release body budget (${lengthLimit} chars) is too small to preserve required sections`
    );
  }

  let englishBody = notes.english.body;
  let chineseBody = notes.chinese?.body ?? "";
  if (!notes.chinese) {
    englishBody = trimMarkdownSection(englishBody, availableNotesChars, enNotice);
  } else {
    const half = Math.floor(availableNotesChars / 2);
    const maxEnBudget = availableNotesChars - zhNotice.length;
    const maxZhBudget = availableNotesChars - enNotice.length;
    let enBudget;
    if (englishBody.length <= half && englishBody.length <= maxEnBudget) {
      enBudget = englishBody.length;
    } else if (chineseBody.length <= half && chineseBody.length <= maxZhBudget) {
      enBudget = availableNotesChars - chineseBody.length;
    } else {
      enBudget = Math.max(
        enNotice.length,
        Math.min(maxEnBudget, Math.ceil(availableNotesChars / 2))
      );
    }
    if (englishBody.length > enBudget) {
      englishBody = trimMarkdownSection(englishBody, enBudget, enNotice);
    }
    const zhBudget = availableNotesChars - englishBody.length;
    if (chineseBody.length > zhBudget) {
      chineseBody = trimMarkdownSection(chineseBody, zhBudget, zhNotice);
    }
  }

  const finalBody = assemble(englishBody, chineseBody, closing);
  if (finalBody.length > lengthLimit) {
    fail(
      `release body (${finalBody.length} chars) still exceeds max length (${lengthLimit} chars) after trimming`
    );
  }
  return finalBody;
}

function readAssetNames(directory) {
  if (!existsSync(directory)) fail(`asset directory does not exist: ${directory}`);
  return readdirSync(directory).filter((name) => {
    const path = resolve(directory, name);
    return statSync(path).isFile();
  });
}

function compose(options) {
  const version = options.version;
  if (!VERSION_PATTERN.test(version)) fail(`--version is not a release version: ${version}`);
  const tag = options.tag ?? `v${version}`;
  const repository = options.repository ?? process.env.GITHUB_REPOSITORY ?? DEFAULT_REPOSITORY;
  if (!REPOSITORY_PATTERN.test(repository)) fail(`--repository must be owner/name: ${repository}`);
  const sourceRepository = options.sourceRepository ?? repository;
  if (!REPOSITORY_PATTERN.test(sourceRepository)) {
    fail(`--source-repository must be owner/name: ${sourceRepository}`);
  }

  const notesPath = resolve(ROOT, options.notes);
  if (!existsSync(notesPath)) fail(`release notes do not exist: ${options.notes}`);
  const notesDocument = readFileSync(notesPath, "utf8");
  const assetNames = options.assets ? readAssetNames(resolve(ROOT, options.assets)) : [];

  let changelog = "";
  if (options.changelog && existsSync(resolve(ROOT, options.changelog))) {
    changelog = readFileSync(resolve(ROOT, options.changelog), "utf8");
  }
  let contributorMap = "";
  if (options.contributors && existsSync(resolve(ROOT, options.contributors))) {
    contributorMap = readFileSync(resolve(ROOT, options.contributors), "utf8");
  }
  const toRef = options.toRef ?? "";
  const to = toRef || revisionFor(tag);
  const from = options.previousTag ?? previousTagFor(to);
  let maxLength = DEFAULT_MAX_RELEASE_BODY_CHARS;
  if (options.maxLength !== undefined) {
    if (!/^\d+$/u.test(options.maxLength)) {
      fail(`--max-length must be a positive integer: ${options.maxLength}`);
    }
    maxLength = Number.parseInt(options.maxLength, 10);
  }

  return buildReleaseBody({
    version,
    repository,
    sourceRepository,
    tag,
    toRef,
    notesDocument,
    assetNames,
    changelog,
    contributorMap,
    from,
    maxLength
  });
}

function main(argv) {
  const options = parseArguments(argv);
  if (options.help) {
    console.log(USAGE);
    return;
  }
  const body = compose(options);
  if (!options.output) {
    process.stdout.write(body);
    return;
  }
  const output = resolve(ROOT, options.output);
  writeOutputAtomically(output, body);
  console.log(`release body written to ${options.output}`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  try {
    main(process.argv.slice(2));
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}
