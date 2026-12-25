#!/usr/bin/env node
// Resolve whether today's Nightly release should run and allocate its version.
//
// Reads the current base version from `package.json`, locates the latest green
// CI commit on `main` (unless `--commit-sha` is supplied), compares it against
// the `<!-- vibex-source-sha: <sha> -->` marker embedded in the latest release
// of `vibex-ai/vibex-nightly`, and computes the next monotonic version:
//
//   <major>.<minor>.<patch+1>-nightly.<seq>.<YYYYMMDD>   (1 <= seq <= 99)
//
// The date stamp uses Asia/Shanghai (UTC+8) so the scheduled 03:00 CST run
// carries the calendar day users expect.

import { appendFileSync, readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const DEFAULT_SOURCE_REPO = "vibex-ai/vibex";
const DEFAULT_NIGHTLY_REPO = "vibex-ai/vibex-nightly";
const DEFAULT_BRANCH = "main";
const DEFAULT_WORKFLOW = "ci.yml";
const MAX_NIGHTLY_SEQUENCE = 99;
const DEFAULT_REQUEST_TIMEOUT_MS = 30_000;
const GITHUB_API_ORIGIN = "https://api.github.com";
const DEFAULT_MAX_GITHUB_JSON_BYTES = 16 * 1024 * 1024;
const MAX_ERROR_BODY_BYTES = 64 * 1024;
const SOURCE_SHA_MARKER = /<!--\s*vibex-source-sha:\s*([0-9a-f]{7,40})\s*-->/iu;

function fail(message) {
  throw new Error(message);
}

function escapeRegExp(value) {
  return value.replace(/[.*+?^${}()|[\]\\]/gu, "\\$&");
}

export function formatShanghaiDate(date = new Date()) {
  const parts = new Intl.DateTimeFormat("en-CA", {
    timeZone: "Asia/Shanghai",
    year: "numeric",
    month: "2-digit",
    day: "2-digit"
  }).formatToParts(date);
  const year = parts.find((part) => part.type === "year")?.value ?? "";
  const month = parts.find((part) => part.type === "month")?.value ?? "";
  const day = parts.find((part) => part.type === "day")?.value ?? "";
  const formatted = `${year}${month}${day}`;
  if (!/^\d{8}$/u.test(formatted)) {
    fail(`failed to format Asia/Shanghai date: ${formatted}`);
  }
  return formatted;
}

export function nextNightlyBaseVersion(currentVersion) {
  const match = /^(\d+)\.(\d+)\.(\d+)(?:-[0-9A-Za-z.-]+)?$/u.exec(currentVersion.trim());
  if (!match) fail(`invalid base version in package.json: ${currentVersion}`);
  const major = Number.parseInt(match[1], 10);
  const minor = Number.parseInt(match[2], 10);
  const patch = Number.parseInt(match[3], 10);
  return `${major}.${minor}.${patch + 1}`;
}

export function extractSourceSha(releaseBody) {
  if (typeof releaseBody !== "string") return "";
  const match = SOURCE_SHA_MARKER.exec(releaseBody);
  return match ? match[1].toLowerCase() : "";
}

export function nextNightlySequence(existingTags, nextBase) {
  const pattern = new RegExp(`^v${escapeRegExp(nextBase)}-nightly\\.([1-9]\\d?)\\.(\\d{8})$`, "u");
  let maxSequence = 0;
  for (const tag of existingTags) {
    const match = pattern.exec(tag.trim());
    if (!match) continue;
    const sequence = Number.parseInt(match[1], 10);
    if (sequence > maxSequence) maxSequence = sequence;
  }
  const next = maxSequence + 1;
  if (next > MAX_NIGHTLY_SEQUENCE) {
    fail(
      `nightly sequence for ${nextBase} reached ${MAX_NIGHTLY_SEQUENCE}; cut ${nextBase} or bump package.json before publishing more nightly builds`
    );
  }
  return next;
}

export function findNightlyTagForDate(tags, dateStamp) {
  if (!/^\d{8}$/u.test(dateStamp)) return "";
  const pattern = new RegExp(
    `^v\\d+\\.\\d+\\.\\d+-nightly\\.[1-9]\\d?\\.${escapeRegExp(dateStamp)}$`,
    "u"
  );
  for (const tag of tags) {
    if (typeof tag !== "string") continue;
    const trimmed = tag.trim();
    if (pattern.test(trimmed)) return trimmed;
  }
  return "";
}

export function computeNightlyPlan({
  baseVersion,
  dateStamp,
  existingTags = [],
  publishedTags = existingTags,
  targetSha,
  previousSha = "",
  comparisonStatus = "",
  force = false
}) {
  if (!/^[0-9a-f]{7,40}$/iu.test(targetSha)) {
    fail(`invalid target commit SHA: ${targetSha}`);
  }
  if (!/^\d{8}$/u.test(dateStamp)) {
    fail(`invalid date stamp (expected YYYYMMDD): ${dateStamp}`);
  }
  const normalizedTarget = targetSha.toLowerCase();
  const normalizedPrevious = previousSha.trim().toLowerCase();
  const normalizedComparison = comparisonStatus.trim().toLowerCase();
  const nextBase = nextNightlyBaseVersion(baseVersion);
  const sequence = nextNightlySequence(existingTags, nextBase);
  const version = `${nextBase}-nightly.${sequence}.${dateStamp}`;
  const tag = `v${version}`;

  if (
    !force &&
    normalizedPrevious &&
    (normalizedTarget === normalizedPrevious || normalizedComparison === "identical")
  ) {
    return {
      shouldRelease: false,
      reason: `no new commits since last nightly release (${normalizedPrevious.slice(0, 12)})`,
      version,
      tag,
      commitSha: normalizedTarget,
      previousSha: normalizedPrevious,
      baseVersion,
      nextBase,
      sequence
    };
  }

  if (!force && normalizedPrevious && normalizedComparison === "behind") {
    return {
      shouldRelease: false,
      reason: `target commit (${normalizedTarget.slice(0, 12)}) is behind last nightly release (${normalizedPrevious.slice(0, 12)})`,
      version,
      tag,
      commitSha: normalizedTarget,
      previousSha: normalizedPrevious,
      baseVersion,
      nextBase,
      sequence
    };
  }

  const sameDayTag = findNightlyTagForDate(publishedTags, dateStamp);
  if (!force && sameDayTag) {
    return {
      shouldRelease: false,
      reason: `nightly release already published for ${dateStamp} (${sameDayTag})`,
      version,
      tag,
      commitSha: normalizedTarget,
      previousSha: normalizedPrevious,
      baseVersion,
      nextBase,
      sequence
    };
  }

  return {
    shouldRelease: true,
    reason: force
      ? "forced nightly release"
      : normalizedPrevious
        ? `new commits after ${normalizedPrevious.slice(0, 12)}`
        : "initial nightly release",
    version,
    tag,
    commitSha: normalizedTarget,
    previousSha: normalizedPrevious,
    baseVersion,
    nextBase,
    sequence
  };
}

function parseArguments(argv) {
  const options = {
    sourceRepo: process.env.GITHUB_REPOSITORY || DEFAULT_SOURCE_REPO,
    nightlyRepo: DEFAULT_NIGHTLY_REPO,
    branch: DEFAULT_BRANCH,
    workflow: DEFAULT_WORKFLOW,
    commitSha: "",
    dateStamp: "",
    force: false,
    githubOutput: "",
    selfTest: false,
    help: false
  };
  for (let index = 0; index < argv.length; index += 1) {
    const flag = argv[index];
    switch (flag) {
      case "--source-repo": options.sourceRepo = argv[++index] ?? ""; break;
      case "--nightly-repo": options.nightlyRepo = argv[++index] ?? ""; break;
      case "--branch": options.branch = argv[++index] ?? ""; break;
      case "--workflow": options.workflow = argv[++index] ?? ""; break;
      case "--commit-sha": options.commitSha = argv[++index] ?? ""; break;
      case "--date": options.dateStamp = argv[++index] ?? ""; break;
      case "--force": options.force = true; break;
      case "--github-output": options.githubOutput = argv[++index] ?? ""; break;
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

function toBufferChunk(chunk) {
  if (Buffer.isBuffer(chunk)) return chunk;
  if (typeof chunk === "string") return Buffer.from(chunk);
  if (ArrayBuffer.isView(chunk)) {
    return Buffer.from(chunk.buffer, chunk.byteOffset, chunk.byteLength);
  }
  return Buffer.from(chunk);
}

async function assertGithubApiResponseOrigin(path, response) {
  const resUrl = typeof response?.url === "string" ? response.url : "";
  if (!resUrl) return;
  let parsed = null;
  try {
    parsed = new URL(resUrl);
  } catch {
    parsed = null;
  }
  if (!parsed || parsed.protocol !== "https:" || parsed.origin !== GITHUB_API_ORIGIN) {
    await response.body?.cancel?.().catch(() => {});
    fail(`GitHub API ${path} redirected off ${GITHUB_API_ORIGIN}: ${resUrl}`);
  }
}

async function readBoundedErrorText(response, maxBytes = MAX_ERROR_BODY_BYTES) {
  if (response.body) {
    const chunks = [];
    let bytes = 0;
    try {
      if (typeof response.body.getReader === "function") {
        const reader = response.body.getReader();
        try {
          while (true) {
            const { done, value } = await reader.read();
            if (done) break;
            const data = toBufferChunk(value);
            const remaining = maxBytes - bytes;
            if (data.byteLength > remaining) {
              if (remaining > 0) {
                chunks.push(data.subarray(0, remaining));
                bytes += remaining;
              }
              await reader.cancel().catch(() => {});
              break;
            }
            chunks.push(data);
            bytes += data.byteLength;
            if (bytes >= maxBytes) {
              await reader.cancel().catch(() => {});
              break;
            }
          }
        } finally {
          reader.releaseLock();
        }
      } else {
        let truncated = false;
        for await (const chunk of response.body) {
          const data = toBufferChunk(chunk);
          const remaining = maxBytes - bytes;
          if (data.byteLength > remaining) {
            if (remaining > 0) {
              chunks.push(data.subarray(0, remaining));
              bytes += remaining;
            }
            truncated = true;
            break;
          }
          chunks.push(data);
          bytes += data.byteLength;
          if (bytes >= maxBytes) {
            truncated = true;
            break;
          }
        }
        if (truncated) {
          await response.body.cancel?.().catch(() => {});
        }
      }
    } catch {
      await response.body.cancel?.().catch(() => {});
    }
    return Buffer.concat(chunks, bytes).toString("utf8");
  }
  if (typeof response.text === "function") {
    const raw = await response.text().catch(() => "");
    return Buffer.from(String(raw), "utf8").subarray(0, maxBytes).toString("utf8");
  }
  return "";
}

async function readBoundedJson(response, maxBytes, label) {
  const contentLengthHeader = response.headers?.get?.("content-length");
  if (
    contentLengthHeader !== null &&
    contentLengthHeader !== undefined &&
    contentLengthHeader !== ""
  ) {
    const trimmed = contentLengthHeader.trim();
    if (!/^\d+$/u.test(trimmed)) {
      await response.body?.cancel?.().catch(() => {});
      fail(`${label} sent an invalid Content-Length header: ${contentLengthHeader}`);
    }
    const expectedBytes = Number.parseInt(trimmed, 10);
    if (!Number.isSafeInteger(expectedBytes)) {
      await response.body?.cancel?.().catch(() => {});
      fail(`${label} sent an out-of-range Content-Length header: ${contentLengthHeader}`);
    }
    if (expectedBytes > maxBytes) {
      await response.body?.cancel?.().catch(() => {});
      fail(`${label} Content-Length ${expectedBytes} exceeds maximum allowed ${maxBytes} bytes`);
    }
  }

  if (response.body) {
    const chunks = [];
    let bytes = 0;
    if (typeof response.body.getReader === "function") {
      const reader = response.body.getReader();
      try {
        while (true) {
          const { done, value } = await reader.read();
          if (done) break;
          const data = toBufferChunk(value);
          bytes += data.byteLength;
          if (bytes > maxBytes) {
            await reader.cancel().catch(() => {});
            fail(`${label} body exceeded maximum allowed ${maxBytes} bytes`);
          }
          chunks.push(data);
        }
      } finally {
        reader.releaseLock();
      }
    } else {
      let exceeded = false;
      for await (const chunk of response.body) {
        const data = toBufferChunk(chunk);
        bytes += data.byteLength;
        if (bytes > maxBytes) {
          exceeded = true;
          break;
        }
        chunks.push(data);
      }
      if (exceeded) {
        await response.body.cancel?.().catch(() => {});
        fail(`${label} body exceeded maximum allowed ${maxBytes} bytes`);
      }
    }
    return JSON.parse(Buffer.concat(chunks, bytes).toString("utf8"));
  }
  if (typeof response.arrayBuffer === "function") {
    const buffer = Buffer.from(await response.arrayBuffer());
    if (buffer.byteLength > maxBytes) {
      fail(`${label} body exceeded maximum allowed ${maxBytes} bytes`);
    }
    return JSON.parse(buffer.toString("utf8"));
  }
  if (typeof response.text === "function") {
    const text = await response.text();
    if (Buffer.byteLength(text, "utf8") > maxBytes) {
      fail(`${label} body exceeded maximum allowed ${maxBytes} bytes`);
    }
    return JSON.parse(text);
  }
  return response.json();
}

export async function githubJson(
  path,
  {
    token = "",
    allowNotFound = false,
    timeoutMs = DEFAULT_REQUEST_TIMEOUT_MS,
    maxBytes = DEFAULT_MAX_GITHUB_JSON_BYTES,
    fetchImpl = fetch
  } = {}
) {
  if (!Number.isSafeInteger(maxBytes) || maxBytes < 1) {
    fail(`invalid maxBytes ceiling: ${maxBytes}`);
  }
  const headers = {
    Accept: "application/vnd.github+json",
    "User-Agent": "vibex-nightly-plan",
    "X-GitHub-Api-Version": "2022-11-28"
  };
  if (token) headers.Authorization = `Bearer ${token}`;
  const response = await fetchImpl(`${GITHUB_API_ORIGIN}${path}`, {
    headers,
    redirect: "error",
    signal: AbortSignal.timeout(timeoutMs)
  });
  await assertGithubApiResponseOrigin(path, response);
  if (allowNotFound && response.status === 404) {
    await response.body?.cancel?.().catch(() => {});
    return null;
  }
  if (!response.ok) {
    const body = await readBoundedErrorText(response, MAX_ERROR_BODY_BYTES);
    fail(`GitHub API ${path} failed (${response.status}): ${body.slice(0, 300)}`);
  }
  return readBoundedJson(response, maxBytes, `GitHub API ${path}`);
}

export function isTrustedGreenRun(run, sourceRepo) {
  if (!run || run.conclusion !== "success") return false;
  if (typeof run.head_sha !== "string" || !/^[0-9a-f]{40}$/iu.test(run.head_sha)) return false;
  if (run.event !== "push" && run.event !== "workflow_dispatch") return false;
  const headRepo = run.head_repository?.full_name;
  if (typeof headRepo !== "string" || headRepo.toLowerCase() !== sourceRepo.toLowerCase()) {
    return false;
  }
  return true;
}

export function isCommitOnBranchComparison(comparison) {
  if (!comparison || typeof comparison.status !== "string") return false;
  const status = comparison.status.toLowerCase();
  return (status === "ahead" || status === "identical") && comparison.behind_by === 0;
}

async function resolveLatestGreenSha({ sourceRepo, branch, workflow, token }) {
  const pushRuns = await githubJson(
    `/repos/${sourceRepo}/actions/workflows/${encodeURIComponent(workflow)}/runs?branch=${encodeURIComponent(branch)}&status=success&event=push&per_page=10`,
    { token }
  );
  const pushRun = pushRuns?.workflow_runs?.find((run) => isTrustedGreenRun(run, sourceRepo));
  if (pushRun?.head_sha) return pushRun.head_sha;

  const dispatchRuns = await githubJson(
    `/repos/${sourceRepo}/actions/workflows/${encodeURIComponent(workflow)}/runs?branch=${encodeURIComponent(branch)}&status=success&event=workflow_dispatch&per_page=10`,
    { token }
  );
  const dispatchRun = dispatchRuns?.workflow_runs?.find((run) =>
    isTrustedGreenRun(run, sourceRepo)
  );
  if (dispatchRun?.head_sha) return dispatchRun.head_sha;

  fail(`no successful ${workflow} run found on ${sourceRepo}@${branch}`);
}

async function assertCommitOnBranch({ sourceRepo, branch, targetSha, token }) {
  if (!/^[0-9a-f]{7,40}$/iu.test(targetSha)) {
    fail(`invalid target commit SHA: ${targetSha}`);
  }
  const comparison = await githubJson(
    `/repos/${sourceRepo}/compare/${encodeURIComponent(targetSha)}...${encodeURIComponent(branch)}`,
    { token, allowNotFound: true }
  );
  if (!isCommitOnBranchComparison(comparison)) {
    const status = typeof comparison?.status === "string" ? comparison.status : "not_found";
    const behindBy = typeof comparison?.behind_by === "number" ? comparison.behind_by : "unknown";
    fail(
      `target commit ${targetSha} is not an ancestor of ${sourceRepo}@${branch} (status=${status}, behind_by=${behindBy})`
    );
  }
  const canonical = comparison?.base_commit?.sha;
  if (typeof canonical === "string" && /^[0-9a-f]{40}$/iu.test(canonical)) {
    return canonical.toLowerCase();
  }
  return targetSha.toLowerCase();
}

async function resolveCommitComparison({ sourceRepo, previousSha, targetSha, token }) {
  const comparison = await githubJson(
    `/repos/${sourceRepo}/compare/${encodeURIComponent(previousSha)}...${encodeURIComponent(targetSha)}`,
    { token, allowNotFound: true }
  );
  return typeof comparison?.status === "string" ? comparison.status.toLowerCase() : "";
}

async function resolveRecentNightlyState({ nightlyRepo, token }) {
  const latest = await githubJson(`/repos/${nightlyRepo}/releases/latest`, {
    token,
    allowNotFound: true
  });
  const publishedTags = new Set();
  let previousSha = "";

  if (latest && !latest.draft) {
    if (typeof latest.tag_name === "string" && latest.tag_name.trim()) {
      publishedTags.add(latest.tag_name.trim());
    }
    if (latest.body) {
      previousSha = extractSourceSha(latest.body);
    }
  }

  const releases = await githubJson(`/repos/${nightlyRepo}/releases?per_page=20`, {
    token,
    allowNotFound: true
  });
  if (Array.isArray(releases)) {
    for (const release of releases) {
      if (release.draft) continue;
      if (typeof release.tag_name === "string" && release.tag_name.trim()) {
        publishedTags.add(release.tag_name.trim());
      }
      if (!previousSha && release.body) {
        const sha = extractSourceSha(release.body);
        if (sha) previousSha = sha;
      }
    }
  }

  return {
    previousSha,
    publishedTags: [...publishedTags]
  };
}

async function fetchNightlyTags({ nightlyRepo, token }) {
  const tags = [];
  for (let page = 1; page <= 5; page += 1) {
    const batch = await githubJson(`/repos/${nightlyRepo}/tags?per_page=100&page=${page}`, {
      token,
      allowNotFound: true
    });
    if (!Array.isArray(batch) || batch.length === 0) break;
    for (const entry of batch) {
      if (typeof entry?.name === "string") tags.push(entry.name);
    }
    if (batch.length < 100) break;
  }
  return tags;
}

function writeGithubOutput(outputPath, plan) {
  const lines = [
    `should_release=${plan.shouldRelease ? "true" : "false"}`,
    `reason=${plan.reason}`,
    `version=${plan.version}`,
    `tag=${plan.tag}`,
    `target_rev=${plan.commitSha}`,
    `commit_sha=${plan.commitSha}`,
    `previous_sha=${plan.previousSha}`
  ];
  appendFileSync(outputPath, `${lines.join("\n")}\n`, "utf8");
}

function assert(condition, message) {
  if (!condition) fail(`self-test failed: ${message}`);
}

async function runSelfTest() {
  assert(nextNightlyBaseVersion("0.1.14") === "0.1.15", "next patch base version");
  assert(nextNightlyBaseVersion("0.1.14-rc.1") === "0.1.15", "prerelease base still increments patch");
  assert(
    extractSourceSha("hello\n<!-- vibex-source-sha: 0123456789abcdef0123456789abcdef01234567 -->\n") ===
      "0123456789abcdef0123456789abcdef01234567",
    "extractSourceSha reads marker"
  );
  assert(extractSourceSha("no marker") === "", "extractSourceSha returns empty when absent");

  const existing = [
    "v0.1.14-nightly.5.20261201",
    "v0.1.15-nightly.1.20261212",
    "v0.1.15-nightly.2.20261213",
    "v0.1.15-nightly.12.20261223"
  ];
  assert(nextNightlySequence(existing, "0.1.15") === 13, "sequence uses numeric max + 1");
  assert(nextNightlySequence(existing, "0.1.16") === 1, "new patch resets sequence to 1");

  const skipped = computeNightlyPlan({
    baseVersion: "0.1.14",
    dateStamp: "20261213",
    existingTags: existing,
    targetSha: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    previousSha: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
    force: false
  });
  assert(skipped.shouldRelease === false, "unchanged sha skips release");

  const skippedBehind = computeNightlyPlan({
    baseVersion: "0.1.14",
    dateStamp: "20261213",
    existingTags: existing,
    targetSha: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
    previousSha: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    comparisonStatus: "behind",
    force: false
  });
  assert(skippedBehind.shouldRelease === false, "older commit behind previous nightly skips release");
  assert(skippedBehind.reason.includes("behind"), "behind skip reason explains regression guard");

  const forcedBehind = computeNightlyPlan({
    baseVersion: "0.1.14",
    dateStamp: "20261213",
    existingTags: existing,
    targetSha: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
    previousSha: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    comparisonStatus: "behind",
    force: true
  });
  assert(forcedBehind.shouldRelease === true, "force overrides behind comparison");

  const ahead = computeNightlyPlan({
    baseVersion: "0.1.14",
    dateStamp: "20261214",
    existingTags: existing,
    targetSha: "cccccccccccccccccccccccccccccccccccccccc",
    previousSha: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    comparisonStatus: "ahead",
    force: false
  });
  assert(ahead.shouldRelease === true, "ahead commit on a new day releases normally");

  const skippedSameDay = computeNightlyPlan({
    baseVersion: "0.1.14",
    dateStamp: "20261213",
    existingTags: existing,
    targetSha: "cccccccccccccccccccccccccccccccccccccccc",
    previousSha: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    comparisonStatus: "ahead",
    force: false
  });
  assert(skippedSameDay.shouldRelease === false, "same-day published nightly skips release");
  assert(
    skippedSameDay.reason.includes("20261213") &&
      skippedSameDay.reason.includes("v0.1.15-nightly.2.20261213"),
    `unexpected same-day skip reason: ${skippedSameDay.reason}`
  );

  const skippedSameDayAfterBump = computeNightlyPlan({
    baseVersion: "0.1.15",
    dateStamp: "20261213",
    existingTags: existing,
    targetSha: "cccccccccccccccccccccccccccccccccccccccc",
    previousSha: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    comparisonStatus: "ahead",
    force: false
  });
  assert(
    skippedSameDayAfterBump.shouldRelease === false,
    "same-day guard holds across base version bumps"
  );

  const orphanTagAllowed = computeNightlyPlan({
    baseVersion: "0.1.14",
    dateStamp: "20261213",
    existingTags: existing,
    publishedTags: ["v0.1.15-nightly.1.20261212"],
    targetSha: "cccccccccccccccccccccccccccccccccccccccc",
    previousSha: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    comparisonStatus: "ahead",
    force: false
  });
  assert(
    orphanTagAllowed.shouldRelease === true && orphanTagAllowed.sequence === 13,
    "orphan tag without published release does not block same-day retry while preserving sequence"
  );

  const forcedSameDay = computeNightlyPlan({
    baseVersion: "0.1.14",
    dateStamp: "20261213",
    existingTags: existing,
    targetSha: "cccccccccccccccccccccccccccccccccccccccc",
    previousSha: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    comparisonStatus: "ahead",
    force: true
  });
  assert(forcedSameDay.shouldRelease === true, "force overrides same-day guard");

  const forced = computeNightlyPlan({
    baseVersion: "0.1.14",
    dateStamp: "20261213",
    existingTags: existing,
    targetSha: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    previousSha: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    force: true
  });
  assert(forced.shouldRelease === true, "force overrides unchanged sha");
  assert(forced.version === "0.1.15-nightly.13.20261213", `unexpected version ${forced.version}`);
  assert(forced.tag === "v0.1.15-nightly.13.20261213", `unexpected tag ${forced.tag}`);

  let overflowed = false;
  try {
    nextNightlySequence(["v0.1.15-nightly.99.20261231"], "0.1.15");
  } catch {
    overflowed = true;
  }
  assert(overflowed, "sequence 100 must be rejected");

  assert(/^\d{8}$/u.test(formatShanghaiDate(new Date("2026-12-12T19:05:00Z"))), "formats Shanghai date");
  assert(
    formatShanghaiDate(new Date("2026-12-12T19:05:00Z")) === "20261213",
    "19:05 UTC is next calendar day in Asia/Shanghai"
  );

  const sampleSha = "0123456789abcdef0123456789abcdef01234567";
  assert(
    isTrustedGreenRun(
      {
        conclusion: "success",
        head_sha: sampleSha,
        event: "push",
        head_repository: { full_name: "vibex-ai/vibex" }
      },
      "vibex-ai/vibex"
    ),
    "push run on source repo is trusted"
  );
  assert(
    !isTrustedGreenRun(
      {
        conclusion: "success",
        head_sha: sampleSha,
        event: "pull_request",
        head_repository: { full_name: "attacker/vibex" }
      },
      "vibex-ai/vibex"
    ),
    "fork pull_request run must be rejected"
  );
  assert(
    !isTrustedGreenRun(
      {
        conclusion: "success",
        head_sha: sampleSha,
        event: "push",
        head_repository: { full_name: "attacker/vibex" }
      },
      "vibex-ai/vibex"
    ),
    "run from foreign head_repository must be rejected"
  );
  assert(
    isCommitOnBranchComparison({ status: "ahead", behind_by: 0 }),
    "ancestor commit on branch is accepted"
  );
  assert(
    isCommitOnBranchComparison({ status: "identical", behind_by: 0 }),
    "branch HEAD commit is accepted"
  );
  assert(
    !isCommitOnBranchComparison({ status: "diverged", behind_by: 1 }),
    "diverged commit must be rejected"
  );
  assert(
    !isCommitOnBranchComparison({ status: "behind", behind_by: 2 }),
    "commit ahead of branch must be rejected"
  );
  assert(!isCommitOnBranchComparison(null), "missing comparison must be rejected");

  // githubJson attaches AbortSignal.timeout, returns JSON on 200, tolerates 404
  // when allowNotFound is true, and throws on non-OK HTTP responses.
  let capturedUrl = "";
  let capturedInit = null;
  const okPayload = await githubJson("/repos/vibex-ai/vibex/releases/latest", {
    token: "test-token",
    fetchImpl: async (url, init) => {
      capturedUrl = url;
      capturedInit = init;
      return {
        ok: true,
        status: 200,
        json: async () => ({ tag_name: "v0.2.0" })
      };
    }
  });
  assert(
    capturedUrl === "https://api.github.com/repos/vibex-ai/vibex/releases/latest",
    `unexpected githubJson URL: ${capturedUrl}`
  );
  assert(capturedInit?.signal instanceof AbortSignal, "githubJson must pass an AbortSignal timeout");
  assert(capturedInit?.redirect === "error", "githubJson must disallow redirects");
  assert(
    capturedInit?.headers?.Authorization === "Bearer test-token",
    "githubJson must forward Bearer token"
  );
  assert(okPayload?.tag_name === "v0.2.0", "githubJson must return parsed JSON on 200");

  let notFoundSawSignal = false;
  let notFoundCancelled = false;
  const notFound = await githubJson("/repos/vibex-ai/vibex-nightly/releases/latest", {
    allowNotFound: true,
    fetchImpl: async (_url, init) => {
      notFoundSawSignal = init?.signal instanceof AbortSignal;
      return new Response(
        new ReadableStream({
          cancel() {
            notFoundCancelled = true;
          }
        }),
        { status: 404 }
      );
    }
  });
  assert(notFoundSawSignal, "githubJson allowNotFound request must pass an AbortSignal timeout");
  assert(notFound === null, "githubJson with allowNotFound: true must return null on 404");
  assert(notFoundCancelled, "githubJson allowNotFound 404 must cancel response.body");

  // Oversized Content-Length and chunked JSON bodies must be rejected and cancel response.body.
  let clCancelled = false;
  let clRejected = false;
  try {
    await githubJson("/repos/vibex-ai/vibex/tags", {
      maxBytes: 32,
      fetchImpl: async () =>
        new Response(
          new ReadableStream({
            cancel() {
              clCancelled = true;
            }
          }),
          { status: 200, headers: { "content-length": "128" } }
        )
    });
  } catch (error) {
    clRejected = error instanceof Error && error.message.includes("exceeds maximum allowed 32");
  }
  assert(clRejected && clCancelled, "githubJson must reject oversized Content-Length and cancel body");

  let streamCancelled = false;
  let streamRejected = false;
  try {
    await githubJson("/repos/vibex-ai/vibex/tags", {
      maxBytes: 24,
      fetchImpl: async () =>
        new Response(
          new ReadableStream({
            pull(controller) {
              controller.enqueue(new Uint8Array(16).fill(0x20));
            },
            cancel() {
              streamCancelled = true;
            }
          }),
          { status: 200 }
        )
    });
  } catch (error) {
    streamRejected = error instanceof Error && error.message.includes("exceeded maximum allowed 24");
  }
  assert(streamRejected && streamCancelled, "githubJson must reject oversized streamed JSON and cancel body");

  // Oversized error bodies must stop at MAX_ERROR_BODY_BYTES and cancel the remaining stream.
  let errCancelled = false;
  let errPulls = 0;
  let errRejected = false;
  try {
    await githubJson("/repos/vibex-ai/vibex/tags", {
      fetchImpl: async () =>
        new Response(
          new ReadableStream({
            pull(controller) {
              errPulls += 1;
              controller.enqueue(new Uint8Array(32 * 1024).fill(0x45));
            },
            cancel() {
              errCancelled = true;
            }
          }),
          { status: 502 }
        )
    });
  } catch (error) {
    errRejected = error instanceof Error && error.message.includes("(502)");
  }
  assert(errRejected && errCancelled && errPulls <= 3, "githubJson must bound error bodies and cancel remainder");

  // Off-origin and HTTPS->HTTP downgraded response.url values must be rejected and cancel response.body.
  for (const badUrl of [
    "http://api.github.com/repos/vibex-ai/vibex/tags",
    "https://evil.example/repos/vibex-ai/vibex/tags"
  ]) {
    let badUrlCancelled = false;
    let badUrlRejected = false;
    try {
      await githubJson("/repos/vibex-ai/vibex/tags", {
        fetchImpl: async () => ({
          ok: true,
          status: 200,
          url: badUrl,
          headers: new Headers(),
          body: new ReadableStream({
            cancel() {
              badUrlCancelled = true;
            }
          })
        })
      });
    } catch (error) {
      badUrlRejected = error instanceof Error && error.message.includes("redirected off");
    }
    assert(badUrlRejected && badUrlCancelled, `githubJson must reject ${badUrl} and cancel body`);
  }

  for (const [status, allowNotFound] of [
    [404, false],
    [500, true]
  ]) {
    let sawSignal = false;
    let threw = false;
    try {
      await githubJson("/repos/vibex-ai/vibex/tags", {
        allowNotFound,
        fetchImpl: async (_url, init) => {
          sawSignal = init?.signal instanceof AbortSignal;
          return {
            ok: false,
            status,
            text: async () => `HTTP ${status}`
          };
        }
      });
    } catch (error) {
      threw = error instanceof Error && error.message.includes(`(${status})`);
    }
    assert(sawSignal, `githubJson (${status}) must pass an AbortSignal timeout`);
    assert(threw, `githubJson must throw on HTTP ${status} (allowNotFound=${allowNotFound})`);
  }

  let timedOut = false;
  try {
    await githubJson("/repos/vibex-ai/vibex/tags", {
      timeoutMs: 25,
      fetchImpl: (_url, init) =>
        new Promise((_resolve, reject) => {
          const keepAlive = setTimeout(
            () => reject(new Error("expected AbortSignal timeout")),
            5_000
          );
          init.signal.addEventListener(
            "abort",
            () => {
              clearTimeout(keepAlive);
              reject(init.signal.reason);
            },
            { once: true }
          );
        })
    });
  } catch (error) {
    timedOut = Boolean(error && typeof error === "object" && error.name === "TimeoutError");
  }
  assert(timedOut, "githubJson must abort when timeoutMs elapses");

  console.log("nightly-plan self-test passed");
}

async function main() {
  const options = parseArguments(process.argv.slice(2));
  if (options.help) {
    console.log(`Usage: node scripts/nightly-plan.mjs [options]

  --source-repo <owner/repo>   Source repo for green CI lookup (default: ${DEFAULT_SOURCE_REPO})
  --nightly-repo <owner/repo>  Nightly release repo (default: ${DEFAULT_NIGHTLY_REPO})
  --branch <name>              Branch to watch (default: ${DEFAULT_BRANCH})
  --workflow <file>            CI workflow file (default: ${DEFAULT_WORKFLOW})
  --commit-sha <sha>           Explicit commit SHA override
  --date <YYYYMMDD>            Explicit date stamp override (default: Asia/Shanghai date)
  --force                      Release even when unchanged or already published today
  --github-output <path>       Append key=value outputs to GITHUB_OUTPUT
  --self-test                  Run unit tests and exit`);
    return;
  }
  if (options.selfTest) {
    await runSelfTest();
    return;
  }

  const sourceToken = process.env.GITHUB_TOKEN || process.env.GH_TOKEN || "";
  const nightlyToken =
    process.env.VIBEX_NIGHTLY_RELEASE_TOKEN || process.env.NIGHTLY_GITHUB_TOKEN || sourceToken;

  const packageJson = JSON.parse(readFileSync(resolve(ROOT, "package.json"), "utf8"));
  const baseVersion = packageJson.version;
  const dateStamp = options.dateStamp || formatShanghaiDate();
  const rawTargetSha =
    options.commitSha.trim() ||
    (await resolveLatestGreenSha({
      sourceRepo: options.sourceRepo,
      branch: options.branch,
      workflow: options.workflow,
      token: sourceToken
    }));
  const normalizedTarget = await assertCommitOnBranch({
    sourceRepo: options.sourceRepo,
    branch: options.branch,
    targetSha: rawTargetSha,
    token: sourceToken
  });
  const { previousSha, publishedTags } = await resolveRecentNightlyState({
    nightlyRepo: options.nightlyRepo,
    token: nightlyToken
  });
  const existingTags = await fetchNightlyTags({
    nightlyRepo: options.nightlyRepo,
    token: nightlyToken
  });

  const normalizedPrevious = previousSha.trim().toLowerCase();
  const comparisonStatus =
    !options.force && normalizedPrevious && normalizedTarget !== normalizedPrevious
      ? await resolveCommitComparison({
          sourceRepo: options.sourceRepo,
          previousSha: normalizedPrevious,
          targetSha: normalizedTarget,
          token: sourceToken
        })
      : "";

  const plan = computeNightlyPlan({
    baseVersion,
    dateStamp,
    existingTags,
    publishedTags,
    targetSha: normalizedTarget,
    previousSha: normalizedPrevious,
    comparisonStatus,
    force: options.force
  });

  if (options.githubOutput) {
    writeGithubOutput(options.githubOutput, plan);
  }
  console.log(JSON.stringify(plan, null, 2));
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  main().catch((error) => {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  });
}
