import { spawnSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import { lstatSync, mkdirSync, statSync } from "node:fs";
import { homedir } from "node:os";
import { isAbsolute, join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

const repoRoot = process.cwd();
const args = new Set(process.argv.slice(2));
const dryRun = args.has("--dry-run") || process.env.VIBEX_FORGE_SMOKE_DRY_RUN === "1";
const skipCargoTests =
  args.has("--skip-tests") || process.env.VIBEX_FORGE_SMOKE_SKIP_TESTS === "1";

export const DEFAULT_COMMAND_TIMEOUT_MS = 30_000;
export const CARGO_TEST_TIMEOUT_MS = 300_000;
const DEFAULT_MAX_BUFFER_BYTES = 16 * 1024 * 1024;

export function resolveChildTmpDir(env = process.env) {
  const existingTmpDir = env.TMPDIR?.trim();
  if (existingTmpDir && isAbsolute(existingTmpDir)) {
    try {
      if (statSync(existingTmpDir).isDirectory()) {
        return existingTmpDir;
      }
    } catch {
      // Fall through to $HOME/tmp when TMPDIR does not exist or is inaccessible.
    }
  }

  const home = env.HOME?.trim() || homedir();
  if (!home || !isAbsolute(home)) {
    return null;
  }
  try {
    if (!statSync(home).isDirectory()) {
      return null;
    }
  } catch {
    return null;
  }

  const homeTmp = join(home, "tmp");
  try {
    const existing = lstatSync(homeTmp);
    if (existing.isSymbolicLink() || !existing.isDirectory()) {
      return null;
    }
    return homeTmp;
  } catch (error) {
    if (error?.code !== "ENOENT") {
      return null;
    }
    try {
      mkdirSync(homeTmp, { recursive: true, mode: 0o700 });
      const created = lstatSync(homeTmp);
      if (!created.isSymbolicLink() && created.isDirectory()) {
        return homeTmp;
      }
    } catch {
      return null;
    }
  }
  return null;
}

function buildChildEnv(baseEnv = process.env, extraEnv) {
  const merged = extraEnv ? { ...baseEnv, ...extraEnv } : { ...baseEnv };
  const resolvedTmpDir = resolveChildTmpDir(merged);
  if (resolvedTmpDir) {
    merged.TMPDIR = resolvedTmpDir;
  }
  return merged;
}

function formatSpawnError(program, timeoutMs, error) {
  if (!error) {
    return "";
  }
  if (error.code === "ETIMEDOUT") {
    return `${program} timed out after ${timeoutMs}ms (${error.message})`;
  }
  return `${program} failed to spawn: ${error.message}`;
}

export function runCommand(program, cmdArgs, options = {}) {
  const timeoutMs = options.timeout ?? DEFAULT_COMMAND_TIMEOUT_MS;
  const { env: optionEnv, ...restOptions } = options;
  const result = spawnSync(program, cmdArgs, {
    cwd: repoRoot,
    encoding: "utf8",
    maxBuffer: DEFAULT_MAX_BUFFER_BYTES,
    ...restOptions,
    timeout: timeoutMs,
    env: buildChildEnv(process.env, optionEnv)
  });
  const stdout = typeof result.stdout === "string" ? result.stdout.trim() : "";
  let stderr = typeof result.stderr === "string" ? result.stderr.trim() : "";
  if (result.error) {
    const detail = formatSpawnError(program, timeoutMs, result.error);
    stderr = stderr ? `${stderr}\n${detail}` : detail;
  } else if (result.status === null && result.signal) {
    const detail = `${program} terminated by signal ${result.signal}`;
    stderr = stderr ? `${stderr}\n${detail}` : detail;
  }
  return {
    status: result.error ? 1 : (result.status ?? 1),
    signal: result.signal ?? null,
    stdout,
    stderr,
    error: result.error ?? null
  };
}

function parseOwnerRepoFromRemote(remoteUrl) {
  const trimmed = remoteUrl.trim();
  const httpsMatch = trimmed.match(/github\.com[:/]([^/]+)\/([^/]+?)(?:\.git)?$/i);
  if (httpsMatch) {
    return `${httpsMatch[1]}/${httpsMatch[2]}`;
  }
  return null;
}

function resolveTargetRepo() {
  const explicit = process.env.VIBEX_FORGE_SMOKE_REPO?.trim();
  if (explicit) {
    if (!/^[^/\s]+\/[^/\s]+$/.test(explicit)) {
      throw new Error(
        `VIBEX_FORGE_SMOKE_REPO must be formatted as owner/repo (got '${explicit}')`
      );
    }
    return explicit;
  }
  const remote = runCommand("git", ["remote", "get-url", "origin"]);
  if (remote.error) {
    if (remote.error.code === "ETIMEDOUT") {
      throw new Error(`git remote get-url origin failed: ${remote.stderr}`);
    }
    return null;
  }
  if (remote.status === 0 && remote.stdout) {
    const inferred = parseOwnerRepoFromRemote(remote.stdout);
    if (inferred) {
      return inferred;
    }
  }
  return null;
}

function main() {
  const report = {
    ok: true,
    dryRun,
    cargoContractTests: null,
    ghVersion: null,
    ghAuthenticated: false,
    targetRepo: null,
    graphqlProbe: null,
    listChecks: null,
    mutationRoundTrip: null
  };

  // 1. Run mock-CliRunner unit & contract suite in crates/forge.
  if (!skipCargoTests) {
    const testRun = runCommand(
      "cargo",
      ["test", "-j", "2", "-p", "vibex-forge", "--locked"],
      { stdio: "inherit", timeout: CARGO_TEST_TIMEOUT_MS }
    );
    if (testRun.error) {
      throw new Error(`vibex-forge unit/contract suite failed: ${testRun.stderr}`);
    }
    if (testRun.status !== 0) {
      const detail = testRun.stderr ? `: ${testRun.stderr}` : "";
      throw new Error(
        `vibex-forge unit/contract suite failed with exit code ${testRun.status}${detail}`
      );
    }
    report.cargoContractTests = "passed";
  } else {
    report.cargoContractTests = "skipped";
  }

  // 2. Readiness probe: gh CLI installation & auth status.
  const ghVersion = runCommand("gh", ["--version"]);
  if (ghVersion.error || ghVersion.status !== 0) {
    if (ghVersion.error && ghVersion.error.code !== "ENOENT") {
      throw new Error(`gh --version failed: ${ghVersion.stderr}`);
    }
    if (dryRun) {
      report.ghVersion = "not-installed";
      console.log(JSON.stringify(report, null, 2));
      return;
    }
    const detail = ghVersion.stderr ? `\n${ghVersion.stderr}` : "";
    throw new Error(
      `gh CLI is required for live smoke:forge. Install https://cli.github.com/ or run with --dry-run.${detail}`
    );
  }
  report.ghVersion = ghVersion.stdout.split("\n")[0] ?? "installed";

  const authStatus = runCommand("gh", ["auth", "status"]);
  if (authStatus.error) {
    throw new Error(`gh auth status failed: ${authStatus.stderr}`);
  }
  report.ghAuthenticated = authStatus.status === 0;
  if (!report.ghAuthenticated) {
    if (dryRun) {
      console.log(JSON.stringify(report, null, 2));
      return;
    }
    throw new Error(
      `gh CLI is not authenticated. Run 'gh auth login' first, or run with --dry-run.\n${authStatus.stderr}`
    );
  }

  const targetRepo = resolveTargetRepo();
  report.targetRepo = targetRepo;
  if (!targetRepo) {
    if (dryRun) {
      console.log(JSON.stringify(report, null, 2));
      return;
    }
    throw new Error(
      "Unable to resolve target GitHub repository. Set VIBEX_FORGE_SMOKE_REPO=owner/repo."
    );
  }

  if (dryRun) {
    console.log(JSON.stringify(report, null, 2));
    return;
  }

  const [owner, name] = targetRepo.split("/");

  // 3. GraphQL PR & Issue read probe.
  const graphqlQuery = `
    query($owner: String!, $name: String!) {
      repository(owner: $owner, name: $name) {
        nameWithOwner
        pullRequests(first: 5, states: [OPEN], orderBy: { field: UPDATED_AT, direction: DESC }) {
          totalCount
        }
        issues(first: 5, states: [OPEN], orderBy: { field: UPDATED_AT, direction: DESC }) {
          totalCount
        }
      }
      rateLimit {
        remaining
        limit
        resetAt
      }
    }
  `;
  const gql = runCommand("gh", [
    "api",
    "graphql",
    "-f",
    `query=${graphqlQuery}`,
    "-F",
    `owner=${owner}`,
    "-F",
    `name=${name}`
  ]);
  if (gql.status !== 0) {
    throw new Error(`GraphQL read probe failed for ${targetRepo}: ${gql.stderr}`);
  }
  const gqlJson = JSON.parse(gql.stdout);
  report.graphqlProbe = {
    nameWithOwner: gqlJson?.data?.repository?.nameWithOwner ?? null,
    openPrCount: gqlJson?.data?.repository?.pullRequests?.totalCount ?? null,
    openIssueCount: gqlJson?.data?.repository?.issues?.totalCount ?? null,
    rateLimitRemaining: gqlJson?.data?.rateLimit?.remaining ?? null
  };

  // 4. PR, Issue, and Actions CI run list reads.
  const prList = runCommand("gh", [
    "pr",
    "list",
    "-R",
    targetRepo,
    "--limit",
    "5",
    "--json",
    "number,title,state,headRefOid"
  ]);
  if (prList.status !== 0) {
    throw new Error(`gh pr list failed for ${targetRepo}: ${prList.stderr}`);
  }
  const issueList = runCommand("gh", [
    "issue",
    "list",
    "-R",
    targetRepo,
    "--limit",
    "5",
    "--json",
    "number,title,state"
  ]);
  if (issueList.status !== 0) {
    throw new Error(`gh issue list failed for ${targetRepo}: ${issueList.stderr}`);
  }
  const runList = runCommand("gh", [
    "run",
    "list",
    "-R",
    targetRepo,
    "--limit",
    "5",
    "--json",
    "databaseId,workflowName,status,conclusion"
  ]);
  if (runList.status !== 0) {
    throw new Error(`gh run list failed for ${targetRepo}: ${runList.stderr}`);
  }
  report.listChecks = {
    prs: JSON.parse(prList.stdout).length,
    issues: JSON.parse(issueList.stdout).length,
    ciRuns: JSON.parse(runList.stdout).length
  };

  // 5. Optional opt-in ledger-marked comment round-trip on a disposable PR.
  if (process.env.VIBEX_FORGE_SMOKE_MUTATE === "1") {
    const prNumber = process.env.VIBEX_FORGE_SMOKE_PR?.trim();
    if (!prNumber || !/^\d+$/.test(prNumber)) {
      throw new Error(
        "VIBEX_FORGE_SMOKE_MUTATE=1 requires VIBEX_FORGE_SMOKE_PR=<number> targeting a disposable PR."
      );
    }
    const opKey = `smoke:${randomUUID()}`;
    const marker = `<!-- vibex-op:${opKey} -->`;
    const body = `Vibex smoke:forge ledger marker round-trip verification.\n\n${marker}`;
    const comment = runCommand("gh", [
      "pr",
      "comment",
      prNumber,
      "-R",
      targetRepo,
      "--body",
      body
    ]);
    if (comment.status !== 0) {
      throw new Error(`gh pr comment failed on #${prNumber}: ${comment.stderr}`);
    }
    const readback = runCommand("gh", [
      "pr",
      "view",
      prNumber,
      "-R",
      targetRepo,
      "--json",
      "comments"
    ]);
    if (readback.status !== 0) {
      throw new Error(`gh pr view read-back failed on #${prNumber}: ${readback.stderr}`);
    }
    const comments = JSON.parse(readback.stdout)?.comments ?? [];
    const found = comments.some((c) => typeof c.body === "string" && c.body.includes(marker));
    if (!found) {
      throw new Error(`Ledger marker ${marker} was not observed in PR #${prNumber} comments.`);
    }
    report.mutationRoundTrip = {
      prNumber: Number(prNumber),
      markerVerified: true
    };
  } else {
    report.mutationRoundTrip = "skipped (set VIBEX_FORGE_SMOKE_MUTATE=1 and VIBEX_FORGE_SMOKE_PR=<n> on a disposable repo to test writes)";
  }

  console.log(JSON.stringify(report, null, 2));
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  try {
    main();
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exit(1);
  }
}
