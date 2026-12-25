#!/usr/bin/env node
// Prune old Nightly releases and their git tags from `vibex-ai/vibex-nightly`.
//
// Keeps every release newer than `--keep-days` (default 30) and always keeps
// at least `--keep-min` (default 10) newest releases regardless of age. Only
// tags matching `-nightly.` are ever eligible for deletion.

import { resolve } from "node:path";
import { pathToFileURL } from "node:url";

const DEFAULT_REPOSITORY = "vibex-ai/vibex-nightly";
const DEFAULT_KEEP_DAYS = 30;
const DEFAULT_KEEP_MIN = 10;
const DEFAULT_REQUEST_TIMEOUT_MS = 30_000;
const DAY_MS = 86_400_000;
const NIGHTLY_TAG_PATTERN = /^v\d+\.\d+\.\d+-nightly\.[1-9]\d?\.\d{8}$/u;

function fail(message) {
  throw new Error(message);
}

export function selectReleasesToPrune(
  releases,
  { keepDays = DEFAULT_KEEP_DAYS, keepMin = DEFAULT_KEEP_MIN, nowMs = Date.now() } = {}
) {
  const cutoffMs = nowMs - keepDays * DAY_MS;
  const eligible = releases
    .filter(
      (release) =>
        release &&
        !release.draft &&
        typeof release.tag_name === "string" &&
        NIGHTLY_TAG_PATTERN.test(release.tag_name)
    )
    .map((release) => {
      const timestamp = Date.parse(release.published_at || release.created_at || "");
      return {
        id: release.id,
        tag_name: release.tag_name,
        published_at: release.published_at || release.created_at || "",
        timestamp: Number.isFinite(timestamp) ? timestamp : nowMs
      };
    })
    .sort((left, right) => right.timestamp - left.timestamp);

  return eligible.slice(keepMin).filter((release) => release.timestamp < cutoffMs);
}

function parseArguments(argv) {
  const options = {
    repository: DEFAULT_REPOSITORY,
    keepDays: DEFAULT_KEEP_DAYS,
    keepMin: DEFAULT_KEEP_MIN,
    dryRun: false,
    selfTest: false,
    help: false
  };
  for (let index = 0; index < argv.length; index += 1) {
    const flag = argv[index];
    switch (flag) {
      case "--repository": options.repository = argv[++index] ?? ""; break;
      case "--keep-days": options.keepDays = Number.parseInt(argv[++index] ?? "", 10); break;
      case "--keep-min": options.keepMin = Number.parseInt(argv[++index] ?? "", 10); break;
      case "--dry-run": options.dryRun = true; break;
      case "--self-test": options.selfTest = true; break;
      case "--help":
      case "-h":
        options.help = true;
        break;
      default:
        fail(`unexpected argument: ${flag}`);
    }
  }
  if (!Number.isSafeInteger(options.keepDays) || options.keepDays < 1) {
    fail("--keep-days must be a positive integer");
  }
  if (!Number.isSafeInteger(options.keepMin) || options.keepMin < 1) {
    fail("--keep-min must be a positive integer");
  }
  return options;
}

export async function githubRequest(
  path,
  {
    method = "GET",
    token = "",
    allowNotFound = false,
    timeoutMs = DEFAULT_REQUEST_TIMEOUT_MS,
    fetchImpl = fetch
  } = {}
) {
  const headers = {
    Accept: "application/vnd.github+json",
    "User-Agent": "vibex-prune-nightly",
    "X-GitHub-Api-Version": "2022-11-28"
  };
  if (token) headers.Authorization = `Bearer ${token}`;
  const response = await fetchImpl(`https://api.github.com${path}`, {
    method,
    headers,
    signal: AbortSignal.timeout(timeoutMs)
  });
  if (allowNotFound && (response.status === 404 || response.status === 422)) {
    return null;
  }
  if (!response.ok) {
    const body = await response.text().catch(() => "");
    fail(`GitHub API ${method} ${path} failed (${response.status}): ${body.slice(0, 300)}`);
  }
  if (response.status === 204) return null;
  return response.json();
}

export async function listAllReleases(
  repository,
  token,
  { timeoutMs = DEFAULT_REQUEST_TIMEOUT_MS, fetchImpl = fetch } = {}
) {
  const all = [];
  for (let page = 1; page <= 10; page += 1) {
    const batch = await githubRequest(
      `/repos/${repository}/releases?per_page=100&page=${page}`,
      { token, timeoutMs, fetchImpl }
    );
    if (!Array.isArray(batch) || batch.length === 0) break;
    all.push(...batch);
    if (batch.length < 100) break;
  }
  return all;
}

function assert(condition, message) {
  if (!condition) fail(`self-test failed: ${message}`);
}

async function runSelfTest() {
  const nowMs = Date.parse("2026-12-31T00:00:00Z");
  const makeRelease = (id, daysAgo, tag = `v0.1.15-nightly.${id}.20261201`, draft = false) => ({
    id,
    tag_name: tag,
    draft,
    published_at: new Date(nowMs - daysAgo * DAY_MS).toISOString()
  });

  // 12 releases: 3 recent (<30d), 9 old (>30d), plus 1 stable tag and 1 draft.
  // keepMin=10 => only the 2 oldest nightly releases should be pruned.
  const sample = [
    makeRelease(1, 1),
    makeRelease(2, 5),
    makeRelease(3, 10),
    makeRelease(4, 35),
    makeRelease(5, 40),
    makeRelease(6, 45),
    makeRelease(7, 50),
    makeRelease(8, 55),
    makeRelease(9, 60),
    makeRelease(10, 65),
    makeRelease(11, 70),
    makeRelease(12, 75),
    makeRelease(99, 120, "v0.1.14"),
    makeRelease(100, 120, "v0.1.15-nightly.13.20260901", true)
  ];

  const pruned = selectReleasesToPrune(sample, { keepDays: 30, keepMin: 10, nowMs });
  assert(pruned.length === 2, `expected 2 pruned releases, got ${pruned.length}`);
  assert(pruned[0].id === 11 && pruned[1].id === 12, "pruned oldest two beyond keepMin");

  // When fewer than keepMin exist, nothing is pruned regardless of age.
  const small = [makeRelease(1, 90), makeRelease(2, 100)];
  assert(
    selectReleasesToPrune(small, { keepDays: 30, keepMin: 10, nowMs }).length === 0,
    "never prune below keepMin"
  );

  // listAllReleases must not swallow 404 or 422 responses, and must pass AbortSignal.timeout.
  for (const status of [404, 422]) {
    let sawSignal = false;
    let threw = false;
    try {
      await listAllReleases("vibex-ai/missing-repo", "test-token", {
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
    assert(sawSignal, `listAllReleases (${status}) must supply an AbortSignal timeout`);
    assert(threw, `listAllReleases must throw on HTTP ${status}`);
  }

  // Idempotent DELETE requests with allowNotFound: true continue to tolerate 404/422.
  let deleteSawSignal = false;
  const deleted = await githubRequest("/repos/vibex-ai/vibex-nightly/releases/42", {
    method: "DELETE",
    token: "test-token",
    allowNotFound: true,
    fetchImpl: async (_url, init) => {
      deleteSawSignal = init?.signal instanceof AbortSignal;
      return {
        ok: false,
        status: 404,
        text: async () => "Not Found"
      };
    }
  });
  assert(deleteSawSignal, "DELETE githubRequest must supply an AbortSignal timeout");
  assert(deleted === null, "DELETE with allowNotFound: true must tolerate 404");

  console.log("prune-nightly-releases self-test passed");
}

async function main() {
  const options = parseArguments(process.argv.slice(2));
  if (options.help) {
    console.log(`Usage: node scripts/prune-nightly-releases.mjs [options]

  --repository <owner/repo>  Target release repository (default: ${DEFAULT_REPOSITORY})
  --keep-days <days>         Keep releases newer than N days (default: ${DEFAULT_KEEP_DAYS})
  --keep-min <count>         Always keep at least N newest releases (default: ${DEFAULT_KEEP_MIN})
  --dry-run                  Print releases that would be pruned without deleting them
  --self-test                Run unit tests and exit`);
    return;
  }
  if (options.selfTest) {
    await runSelfTest();
    return;
  }

  const token =
    process.env.VIBEX_NIGHTLY_RELEASE_TOKEN ||
    process.env.NIGHTLY_GITHUB_TOKEN ||
    process.env.GH_TOKEN ||
    process.env.GITHUB_TOKEN ||
    "";
  if (!options.dryRun && !token) {
    fail("VIBEX_NIGHTLY_RELEASE_TOKEN or GH_TOKEN is required to prune releases");
  }

  const releases = await listAllReleases(options.repository, token);
  const toPrune = selectReleasesToPrune(releases, {
    keepDays: options.keepDays,
    keepMin: options.keepMin
  });

  if (toPrune.length === 0) {
    console.log(
      `No nightly releases to prune in ${options.repository} (total=${releases.length}, keepDays=${options.keepDays}, keepMin=${options.keepMin}).`
    );
    return;
  }

  for (const release of toPrune) {
    if (options.dryRun) {
      console.log(`[dry-run] would prune ${release.tag_name} (id=${release.id}, published=${release.published_at})`);
      continue;
    }
    await githubRequest(`/repos/${options.repository}/releases/${release.id}`, {
      method: "DELETE",
      token,
      allowNotFound: true
    });
    await githubRequest(
      `/repos/${options.repository}/git/refs/tags/${encodeURIComponent(release.tag_name)}`,
      {
        method: "DELETE",
        token,
        allowNotFound: true
      }
    );
    console.log(`Pruned ${release.tag_name} (id=${release.id})`);
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  main().catch((error) => {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  });
}
