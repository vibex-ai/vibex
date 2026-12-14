import { spawnSync } from "node:child_process";
import { randomUUID } from "node:crypto";

const repoRoot = process.cwd();
const args = new Set(process.argv.slice(2));
const dryRun = args.has("--dry-run") || process.env.VIBEX_FORGE_SMOKE_DRY_RUN === "1";
const skipCargoTests =
  args.has("--skip-tests") || process.env.VIBEX_FORGE_SMOKE_SKIP_TESTS === "1";

function runCommand(program, cmdArgs, options = {}) {
  const result = spawnSync(program, cmdArgs, {
    cwd: repoRoot,
    encoding: "utf8",
    env: process.env,
    ...options
  });
  return {
    status: result.status ?? 1,
    stdout: (result.stdout ?? "").trim(),
    stderr: (result.stderr ?? "").trim(),
    error: result.error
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
      { stdio: "inherit" }
    );
    if (testRun.status !== 0) {
      throw new Error(`vibex-forge unit/contract suite failed with exit code ${testRun.status}`);
    }
    report.cargoContractTests = "passed";
  } else {
    report.cargoContractTests = "skipped";
  }

  // 2. Readiness probe: gh CLI installation & auth status.
  const ghVersion = runCommand("gh", ["--version"]);
  if (ghVersion.error || ghVersion.status !== 0) {
    if (dryRun) {
      report.ghVersion = "not-installed";
      console.log(JSON.stringify(report, null, 2));
      return;
    }
    throw new Error(
      "gh CLI is required for live smoke:forge. Install https://cli.github.com/ or run with --dry-run."
    );
  }
  report.ghVersion = ghVersion.stdout.split("\n")[0] ?? "installed";

  const authStatus = runCommand("gh", ["auth", "status"]);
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

try {
  main();
} catch (error) {
  console.error(error instanceof Error ? error.message : String(error));
  process.exit(1);
}
