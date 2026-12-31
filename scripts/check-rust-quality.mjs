import { readFileSync } from "node:fs";
import { availableParallelism } from "node:os";
import { dirname, join, relative, resolve } from "node:path";
import { spawnSync } from "node:child_process";
import console from "node:console";
import process from "node:process";
import { fileURLToPath, pathToFileURL } from "node:url";
import {
  executeCheck,
  formatDuration,
  makeSkippedCheck,
  reportCheckSummary,
  spawnStreaming
} from "./check-runner.mjs";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const RUST_VERSION = "1.100.0";
const FUTURE_INCOMPAT_ALLOWLIST_PATH =
  "docs/development/rust-future-incompat-allowlist.json";
const MAX_REPORTED_FAILED_TESTS = 50;
// Ordered heaviest-first based on measured Windows test-binary durations so
// long-running suites start immediately at t=0 and do not form a late tail.
const WINDOWS_HEAVY_TEST_PACKAGES = [
  "vibex-desktop-runtime",
  "vibex-agent",
  "vibex-db",
  "vibex-config-switch",
  "vibex-git",
  "vibex-remote",
  "vibex-desktop",
  "vibex-mobile",
  "vibex-model-gateway",
  "vibex-server",
  "vibex-browser",
  "vibex-agent-acp",
  "vibex-im-channel",
  "vibex-operator"
];

function read(path) {
  return readFileSync(join(ROOT, path), "utf8");
}

function targetBlocksDependents(targetDescription) {
  if (!targetDescription) return true;
  const normalized = targetDescription.trim();
  if (normalized === "lib" || normalized === "build script" || normalized === "custom build") {
    return true;
  }
  if (
    normalized === "lib test" ||
    /^test\s+".*"$/u.test(normalized) ||
    /^bin\s+".*"(?:\s+test)?$/u.test(normalized) ||
    /^example\s+".*"(?:\s+test)?$/u.test(normalized) ||
    /^bench\s+".*"(?:\s+test)?$/u.test(normalized)
  ) {
    return false;
  }
  return true;
}

export function recordCargoCompileFailureLine(line, failedPackages) {
  const compileMatch = /^error: could not compile `([^`]+)`(?:\s+\(([^)]+)\))?/u.exec(line);
  if (compileMatch) {
    const pkgName = compileMatch[1];
    const target = compileMatch[2] ?? "unknown";
    let entry = failedPackages.get(pkgName);
    if (!entry) {
      entry = { targets: new Set(), blocksDependents: false };
      failedPackages.set(pkgName, entry);
    }
    entry.targets.add(target);
    if (targetBlocksDependents(target)) {
      entry.blocksDependents = true;
    }
    return true;
  }

  const buildScriptMatch =
    /^error: failed to run custom build command for `([^\s`]+)\s+v[^\s`]+/u.exec(line);
  if (buildScriptMatch) {
    const pkgName = buildScriptMatch[1];
    let entry = failedPackages.get(pkgName);
    if (!entry) {
      entry = { targets: new Set(), blocksDependents: false };
      failedPackages.set(pkgName, entry);
    }
    entry.targets.add("custom build");
    entry.blocksDependents = true;
    return true;
  }

  return false;
}

export function parseCargoCompileFailures(text) {
  const failedPackages = new Map();
  for (const line of String(text ?? "").split(/\r?\n/u)) {
    recordCargoCompileFailureLine(line, failedPackages);
  }
  return failedPackages;
}

export function formatCompileFailureDetails(failedPackages) {
  return [...failedPackages.entries()]
    .sort(([left], [right]) => left.localeCompare(right))
    .map(([name, info]) => {
      const targets = [...info.targets].sort().join(", ");
      return `${name} (${targets})`;
    });
}

export function hasCargoNextest({
  platform = process.platform,
  env = process.env,
  probeCommand = spawnSync
} = {}) {
  if (env.VIBEX_NO_NEXTEST === "1") return false;
  // `cargo-nextest` spawns one OS process per test (~11k CreateProcess calls
  // across the workspace). On Windows, per-process PE/DLL load overhead turns
  // sub-millisecond unit tests into a multi-minute bottleneck, so Windows uses
  // package-level parallel in-process `cargo test` by default instead.
  if (platform === "win32" && env.VIBEX_FORCE_NEXTEST !== "1") return false;
  const probe = probeCommand("cargo", ["nextest", "--version"], {
    cwd: ROOT,
    stdio: "ignore"
  });
  return !probe.error && probe.status === 0;
}

export function orderPackagesForParallelTests(packageNames) {
  const rankByName = new Map(
    WINDOWS_HEAVY_TEST_PACKAGES.map((name, index) => [name, index])
  );
  return [...packageNames].sort((left, right) => {
    const leftRank = rankByName.get(left);
    const rightRank = rankByName.get(right);
    if (leftRank !== undefined && rightRank !== undefined) return leftRank - rightRank;
    if (leftRank !== undefined) return -1;
    if (rightRank !== undefined) return 1;
    return left.localeCompare(right);
  });
}

export function computeWindowsParallelTestWorkers({
  cpuCount = availableParallelism(),
  env = process.env
} = {}) {
  const explicit = Number.parseInt(env.VIBEX_WIN_TEST_WORKERS ?? "", 10);
  if (Number.isInteger(explicit) && explicit > 0) {
    return explicit;
  }
  return Math.max(1, Math.min(3, cpuCount));
}

export function buildWorkspaceTestArgs(
  excluded = [],
  { useNextest = false, ciProfile = Boolean(process.env.CI) } = {}
) {
  const args = useNextest ? ["nextest", "run"] : ["test"];
  if (useNextest && ciProfile) {
    args.push("--profile", "ci");
  }
  args.push("--workspace");
  for (const name of excluded) {
    args.push("--exclude", name);
  }
  args.push("--locked", "--no-fail-fast");
  return args;
}

export function buildTuiPtyTestArgs({
  useNextest = false,
  ciProfile = Boolean(process.env.CI)
} = {}) {
  const args = useNextest ? ["nextest", "run"] : ["test"];
  if (useNextest && ciProfile) {
    args.push("--profile", "ci");
  }
  args.push(
    "--package",
    "vibex-tui",
    "--features",
    "pty-harness",
    "--test",
    "pty",
    "--locked",
    "--no-fail-fast"
  );
  return args;
}

export function recordCargoTestLine(line, tracker) {
  const failedTestMatch = /^test (.+) \.\.\. FAILED$/u.exec(line);
  if (failedTestMatch) {
    const name = failedTestMatch[1].trim();
    if (!tracker.failedTestSet.has(name)) {
      tracker.failedTestSet.add(name);
      tracker.failedTests.push(name);
    }
    return;
  }

  const nextestFailedMatch =
    /^\s*(?:FAIL|TIMED OUT|ABORT)\s+\[[^\]]+\]\s+(?:\([^)]+\)\s+)?(.+?)\s*$/u.exec(line);
  if (nextestFailedMatch) {
    const name = nextestFailedMatch[1].trim();
    if (!tracker.failedTestSet.has(name)) {
      tracker.failedTestSet.add(name);
      tracker.failedTests.push(name);
    }
    return;
  }

  const rerunMatch = /^error: test failed, to rerun pass [`']([^`']+)[`']/u.exec(line);
  if (rerunMatch) {
    const target = rerunMatch[1].trim();
    if (!tracker.failedTargetSet.has(target)) {
      tracker.failedTargetSet.add(target);
      tracker.failedTargets.push(target);
    }
    return;
  }

  recordCargoCompileFailureLine(line, tracker.compileFailures);
}

export function parseCargoTestFailures(text) {
  const tracker = {
    failedTests: [],
    failedTestSet: new Set(),
    failedTargets: [],
    failedTargetSet: new Set(),
    compileFailures: new Map()
  };
  for (const line of String(text ?? "").split(/\r?\n/u)) {
    recordCargoTestLine(line, tracker);
  }
  return {
    failedTests: tracker.failedTests,
    failedTargets: tracker.failedTargets,
    compileFailures: tracker.compileFailures
  };
}

export function computeExcludedTestPackages(
  failedPackages,
  workspacePackages,
  fullMetadataGraph = null
) {
  const workspaceNames = new Set(workspacePackages.map((pkg) => pkg.name));
  const reverseDeps = new Map();
  for (const pkg of workspacePackages) {
    for (const dep of pkg.dependencies ?? []) {
      if (!workspaceNames.has(dep.name)) continue;
      let dependents = reverseDeps.get(dep.name);
      if (!dependents) {
        dependents = new Set();
        reverseDeps.set(dep.name, dependents);
      }
      dependents.add(pkg.name);
    }
  }

  const excluded = new Set();
  const directlyFailed = [];
  const blockedDependents = new Set();
  const externalFailed = [];
  const queue = [];

  for (const [pkgName, info] of failedPackages.entries()) {
    if (workspaceNames.has(pkgName)) {
      directlyFailed.push(pkgName);
      excluded.add(pkgName);
      if (info.blocksDependents) {
        queue.push(pkgName);
      }
    } else {
      externalFailed.push(pkgName);
    }
  }

  if (externalFailed.length > 0 && fullMetadataGraph?.resolve?.nodes) {
    const pkgById = new Map(fullMetadataGraph.packages.map((pkg) => [pkg.id, pkg]));
    const fullReverse = new Map();
    for (const node of fullMetadataGraph.resolve.nodes) {
      for (const dep of node.deps ?? []) {
        let parents = fullReverse.get(dep.pkg);
        if (!parents) {
          parents = new Set();
          fullReverse.set(dep.pkg, parents);
        }
        parents.add(node.id);
      }
    }

    const externalNameSet = new Set(externalFailed);
    const seenIds = new Set();
    const idQueue = [];
    for (const pkg of fullMetadataGraph.packages) {
      if (externalNameSet.has(pkg.name)) {
        seenIds.add(pkg.id);
        idQueue.push(pkg.id);
      }
    }
    while (idQueue.length > 0) {
      const currentId = idQueue.shift();
      for (const parentId of fullReverse.get(currentId) ?? []) {
        if (seenIds.has(parentId)) continue;
        seenIds.add(parentId);
        idQueue.push(parentId);
        const parentPkg = pkgById.get(parentId);
        if (parentPkg && workspaceNames.has(parentPkg.name) && !excluded.has(parentPkg.name)) {
          excluded.add(parentPkg.name);
          blockedDependents.add(parentPkg.name);
          queue.push(parentPkg.name);
        }
      }
    }
  }

  while (queue.length > 0) {
    const current = queue.shift();
    for (const dependent of reverseDeps.get(current) ?? []) {
      if (excluded.has(dependent)) continue;
      excluded.add(dependent);
      blockedDependents.add(dependent);
      queue.push(dependent);
    }
  }

  return {
    excluded: [...excluded].sort(),
    directlyFailed: directlyFailed.sort(),
    blockedDependents: [...blockedDependents].sort(),
    externalFailed: externalFailed.sort()
  };
}

export function parseFutureIncompatOutput(lines) {
  const reportedPackages = new Set();
  let hasReport = false;
  for (const line of lines) {
    if (
      line.includes("code that will be rejected by a future version of Rust") ||
      line.includes("cargo report future-incompatibilities --id")
    ) {
      hasReport = true;
    }
    const match =
      /packages contain code that will be rejected by a future version of Rust: ([^\n]+)/u.exec(
        line
      );
    if (match) {
      for (const value of match[1].split(",")) {
        const trimmed = value.trim();
        if (trimmed) reportedPackages.add(trimmed);
      }
    }
  }
  return { hasReport, reportedPackages };
}

function checkToolchainPin() {
  const errors = [];
  const cargoManifest = read("Cargo.toml");
  const toolchain = read("rust-toolchain.toml");
  const workflow = read(".github/workflows/ci.yml");

  if (!cargoManifest.includes(`rust-version = "${RUST_VERSION}"`)) {
    errors.push(`Cargo.toml must pin workspace rust-version to ${RUST_VERSION}`);
  }
  if (!toolchain.includes(`channel = "${RUST_VERSION}"`)) {
    errors.push(`rust-toolchain.toml must pin channel to ${RUST_VERSION}`);
  }
  if (!workflow.includes(`dtolnay/rust-toolchain@${RUST_VERSION}`)) {
    errors.push(`CI must pin dtolnay/rust-toolchain to ${RUST_VERSION}`);
  }

  if (errors.length > 0) {
    for (const error of errors) console.error(error);
    return {
      status: "fail",
      summary: `${errors.length} toolchain pin mismatch(es)`,
      details: errors
    };
  }
  return {
    status: "pass",
    summary: `pinned to Rust ${RUST_VERSION}`
  };
}

function loadFutureIncompatAllowlist() {
  const errors = [];
  let parsed;
  try {
    parsed = JSON.parse(read(FUTURE_INCOMPAT_ALLOWLIST_PATH));
  } catch (error) {
    const message = `Failed to parse ${FUTURE_INCOMPAT_ALLOWLIST_PATH}: ${error instanceof Error ? error.message : String(error)}`;
    console.error(message);
    return { allowed: new Set(), valid: false, errors: [message] };
  }

  if (parsed.schemaVersion !== "vibex-rust-future-incompat-allowlist.v1") {
    errors.push(`${FUTURE_INCOMPAT_ALLOWLIST_PATH} has an unsupported schemaVersion`);
  }
  if (!Array.isArray(parsed.packages)) {
    errors.push(`${FUTURE_INCOMPAT_ALLOWLIST_PATH} packages must be an array`);
    for (const error of errors) console.error(error);
    return { allowed: new Set(), valid: false, errors };
  }

  const allowed = new Set();
  for (const entry of parsed.packages) {
    if (
      !entry.name?.trim() ||
      !entry.version?.trim() ||
      !entry.owner?.trim() ||
      !entry.rationale?.trim() ||
      !entry.upstreamIssue?.trim() ||
      !entry.removalGate?.trim()
    ) {
      errors.push(`future-incompatibility entry ${entry.name ?? "unknown"} is incomplete`);
      continue;
    }
    const identity = `${entry.name} v${entry.version}`;
    if (allowed.has(identity)) {
      errors.push(`duplicate future-incompatibility entry ${identity}`);
    } else {
      allowed.add(identity);
    }
  }

  if (errors.length > 0) {
    for (const error of errors) console.error(error);
  }
  return { allowed, valid: errors.length === 0, errors };
}

function loadWorkspaceMetadata({ noDeps = true } = {}) {
  const args = ["metadata", "--locked", "--format-version", "1"];
  if (noDeps) args.splice(2, 0, "--no-deps");
  const result = spawnSync("cargo", args, {
    cwd: ROOT,
    encoding: "utf8",
    maxBuffer: 128 * 1024 * 1024
  });
  if (result.error) {
    throw new Error(`cargo metadata failed to start: ${result.error.message}`);
  }
  if (result.status !== 0) {
    if (result.stderr) process.stderr.write(result.stderr);
    throw new Error(`cargo metadata exited with status ${result.status ?? 1}`);
  }
  return JSON.parse(result.stdout);
}

// `cargo fmt -- --check` makes rustfmt report every difference through
// `rustfmt_diff::make_diff`, whose line matcher allocates O(source × diff). On
// `apps/desktop/src/app.rs` — one file of about 127k lines — that asks for ~52
// GB and aborts with "memory allocation of ... bytes failed" on Linux, macOS
// and Windows alike, so the gate died before clippy or the tests ever ran.
// Formatting the file itself is fine; only the diff report does not scale.
//
// `--emit stdout` prints what rustfmt would write, one `path:` header per file
// it touched, so comparing those bytes to the files on disk answers the same
// question without the quadratic report — and it names the file that differs.
function checkFormatting(workspacePackageNames) {
  const packages = workspacePackageNames.flatMap((name) => ["--package", name]);
  console.log(`> cargo fmt (${workspacePackageNames.length} workspace packages) -- --emit stdout`);
  const emitted = spawnSync("cargo", ["fmt", ...packages, "--", "--emit", "stdout"], {
    cwd: ROOT,
    encoding: "utf8",
    maxBuffer: 512 * 1024 * 1024
  });
  if (emitted.error) {
    const message = `cargo fmt failed to start: ${emitted.error.message}`;
    console.error(message);
    return { status: "fail", summary: message, details: [message] };
  }
  if (emitted.status !== 0) {
    process.stderr.write(`${emitted.stderr ?? ""}`);
    const message = "cargo fmt could not format the workspace";
    console.error(message);
    return { status: "fail", summary: message, details: [message] };
  }

  const output = `${emitted.stdout ?? ""}`;
  const unformatted = [];
  let checked = 0;
  // Each segment is "<absolute path>:\n\n<formatted source>" on Unix, or
  // "\\?\D:\...\file.rs:\r?\n\r?\n<formatted source>" on Windows.
  const segmentBoundary =
    process.platform === "win32"
      ? /^(?=(?:\\\\\?\\)?[A-Za-z]:[\\/][^\r\n]*\.rs:\r?\n)/mu
      : /^(?=\/[^\n]*\.rs:\n)/mu;
  const segments = output.split(segmentBoundary);
  for (const segment of segments) {
    const newline = segment.indexOf("\n");
    if (newline < 0) continue;
    const header = segment.slice(0, newline).trim();
    if (!header.endsWith(".rs:")) continue;
    const file = header.slice(0, -1).replace(/^\\\\\?\\/u, "");
    // rustfmt writes the header, then a blank separator line, then the source.
    const formatted = segment.slice(newline + 1).replace(/^\r?\n/u, "");
    checked += 1;
    const onDisk = readFileSync(file, "utf8");
    const matches =
      process.platform === "win32"
        ? onDisk.replace(/\r\n/gu, "\n") === formatted.replace(/\r\n/gu, "\n")
        : onDisk === formatted;
    if (!matches) {
      unformatted.push(relative(ROOT, file).split("\\").join("/"));
    }
  }

  if (checked === 0) {
    const message = "cargo fmt --emit stdout produced no recognizable Rust file segments";
    console.error(message);
    return { status: "fail", summary: message, details: [message] };
  }

  if (unformatted.length > 0) {
    unformatted.sort();
    const message = `these files are not formatted; run \`cargo fmt --all\`:\n${unformatted
      .map((file) => `  ${file}`)
      .join("\n")}`;
    console.error(message);
    return {
      status: "fail",
      summary: `${unformatted.length} unformatted file(s) — run \`cargo fmt --all\``,
      details: unformatted
    };
  }

  return {
    status: "pass",
    summary: `${checked} Rust file(s) formatted`
  };
}

async function runCargoCheckCompileProbe() {
  const args = [
    "check",
    "--workspace",
    "--all-targets",
    "--locked",
    "--keep-going"
  ];
  const failedPackages = new Map();

  const result = await spawnStreaming("cargo", args, {
    cwd: ROOT,
    onLine: (line) => {
      recordCargoCompileFailureLine(line, failedPackages);
    }
  });

  return {
    failedPackages,
    compileFailed: Boolean(result.error) || result.status !== 0
  };
}

async function runClippyAndFutureIncompatStep(allowlistState) {
  const args = [
    "clippy",
    "--workspace",
    "--all-targets",
    "--locked",
    "--keep-going",
    "--future-incompat-report",
    "--",
    "-D",
    "warnings"
  ];
  const failedPackages = new Map();
  const futureIncompatLines = [];

  const result = await spawnStreaming("cargo", args, {
    cwd: ROOT,
    onLine: (line) => {
      recordCargoCompileFailureLine(line, failedPackages);
      if (
        line.includes("future version of Rust") ||
        line.includes("future-incompatibilities")
      ) {
        futureIncompatLines.push(line);
      }
    }
  });

  const errors = [];
  let clippyFailed = false;

  if (result.error) {
    clippyFailed = true;
    const message = `cargo clippy failed to start: ${result.error.message}`;
    console.error(message);
    errors.push(message);
  } else if (result.status !== 0) {
    clippyFailed = true;
    const failedSummary = formatCompileFailureDetails(failedPackages);
    if (failedSummary.length > 0) {
      errors.push(...failedSummary.map((item) => `clippy/compile failed: ${item}`));
    } else {
      errors.push(`cargo clippy exited with status ${result.status ?? 1}`);
    }
  }

  if (allowlistState.valid) {
    const { hasReport, reportedPackages } = parseFutureIncompatOutput(futureIncompatLines);
    if (hasReport && reportedPackages.size === 0) {
      const message = "Rust future-incompatibility report could not be parsed";
      console.error(message);
      errors.push(message);
    } else {
      const unexpected = [...reportedPackages].filter((pkg) => !allowlistState.allowed.has(pkg));
      if (unexpected.length > 0) {
        const message = `unapproved Rust future-incompatible packages: ${unexpected.join(", ")}`;
        console.error(message);
        errors.push(message);
      }
      // Only assert stale exceptions when compilation completed cleanly; a
      // partial build with compile errors may never reach an allowlisted crate.
      if (!clippyFailed) {
        const stale = [...allowlistState.allowed].filter((pkg) => !reportedPackages.has(pkg));
        if (stale.length > 0) {
          const message = `stale Rust future-incompatibility exceptions: ${stale.join(", ")}`;
          console.error(message);
          errors.push(message);
        }
      }
    }
  }

  // When clippy fails, distinguish lint-only failures from genuine compilation
  // errors so workspace tests still run for every compilable crate.
  let compileFailed = false;
  let compileFailedPackages = new Map();
  if (clippyFailed && !result.error) {
    console.log(
      "Note: running `cargo check` probe to isolate hard compile failures from clippy-only lint errors"
    );
    const probe = await runCargoCheckCompileProbe();
    compileFailed = probe.compileFailed;
    compileFailedPackages = probe.failedPackages;
  } else if (result.error) {
    compileFailed = true;
    compileFailedPackages = failedPackages;
  }

  if (errors.length > 0) {
    const summaryParts = [];
    if (clippyFailed) {
      summaryParts.push(
        failedPackages.size > 0
          ? `clippy/compile errors in ${failedPackages.size} crate(s)`
          : "clippy/compilation failed"
      );
    }
    const compatErrorCount = errors.filter(
      (line) => !line.startsWith("clippy/compile failed:") && !line.startsWith("cargo clippy")
    ).length;
    if (compatErrorCount > 0 && (!clippyFailed || failedPackages.size > 0)) {
      summaryParts.push(`${compatErrorCount} future-incompat issue(s)`);
    }
    return {
      outcome: {
        status: "fail",
        summary: summaryParts.join("; ") || errors[0],
        details: errors
      },
      failedPackages: compileFailedPackages,
      compileFailed
    };
  }

  return {
    outcome: {
      status: "pass",
      summary: "all targets passed -D warnings, future-incompat allowlist verified"
    },
    failedPackages: new Map(),
    compileFailed: false
  };
}

function formatTestFailureOutcome(result, tracker, extraNotes = []) {
  const details = [...extraNotes];
  for (const item of formatCompileFailureDetails(tracker.compileFailures)) {
    details.push(`compile/link failed: ${item}`);
  }
  for (const target of tracker.failedTargets) {
    details.push(`rerun: cargo test ${target}`);
  }
  const shownTests = tracker.failedTests.slice(0, MAX_REPORTED_FAILED_TESTS);
  for (const testName of shownTests) {
    details.push(`FAILED test: ${testName}`);
  }
  if (tracker.failedTests.length > MAX_REPORTED_FAILED_TESTS) {
    details.push(
      `... and ${tracker.failedTests.length - MAX_REPORTED_FAILED_TESTS} more failed test(s)`
    );
  }

  const summaryParts = [];
  if (tracker.failedTests.length > 0) {
    summaryParts.push(`${tracker.failedTests.length} failed test(s)`);
  }
  if (tracker.compileFailures.size > 0) {
    summaryParts.push(`${tracker.compileFailures.size} crate(s) failed to compile/link`);
  }
  if (summaryParts.length === 0) {
    summaryParts.push(`cargo test exited with status ${result.status ?? 1}`);
  }
  if (extraNotes.length > 0) {
    summaryParts.push(extraNotes[0]);
  }

  return {
    status: "fail",
    summary: summaryParts.join("; "),
    details: details.length > 0 ? details : [`cargo test exited with status ${result.status ?? 1}`]
  };
}

async function runWindowsParallelWorkspaceTests(
  workspacePackages,
  initialExcluded,
  extraNotes,
  tuiCompileBlocked
) {
  const excludedSet = new Set(initialExcluded);
  const tracker = {
    failedTests: [],
    failedTestSet: new Set(),
    failedTargets: [],
    failedTargetSet: new Set(),
    compileFailures: new Map()
  };

  // Build every compilable workspace test binary in a single Cargo invocation
  // first so parallel package runners below only execute prebuilt binaries.
  const buildArgs = [
    ...buildWorkspaceTestArgs([...excludedSet].sort(), { useNextest: false }),
    "--no-run"
  ];
  const buildResult = await spawnStreaming("cargo", buildArgs, {
    cwd: ROOT,
    onLine: (line) => recordCargoTestLine(line, tracker)
  });

  if (buildResult.error) {
    const message = `cargo test --no-run failed to start: ${buildResult.error.message}`;
    console.error(message);
    return {
      outcome: { status: "fail", summary: message, details: [message, ...extraNotes] },
      excludedSet,
      tuiCompileBlocked
    };
  }

  let buildFailed = buildResult.status !== 0;
  if (buildFailed && tracker.compileFailures.size > 0) {
    const buildExclusion = computeExcludedTestPackages(tracker.compileFailures, workspacePackages);
    for (const pkgName of buildExclusion.excluded) {
      excludedSet.add(pkgName);
    }
  }

  const packagesToRun = orderPackagesForParallelTests(
    workspacePackages
      .map((pkg) => pkg.name)
      .filter((name) => !excludedSet.has(name))
  );

  if (packagesToRun.length === 0) {
    return {
      outcome: formatTestFailureOutcome(buildResult, tracker, extraNotes),
      excludedSet,
      tuiCompileBlocked
    };
  }

  const workerCount = Math.min(computeWindowsParallelTestWorkers(), packagesToRun.length);
  console.log(
    `> running ${packagesToRun.length} workspace test package(s) in parallel via cargo test (${workerCount} workers)`
  );

  let nextIndex = 0;
  let failedPackageCount = 0;
  let lastFailedResult = buildResult;

  const runWorker = async () => {
    while (true) {
      const current = nextIndex;
      nextIndex += 1;
      if (current >= packagesToRun.length) return;

      const pkgName = packagesToRun[current];
      const pkgLines = [];
      const started = Date.now();
      const pkgResult = await spawnStreaming(
        "cargo",
        ["test", "--package", pkgName, "--locked", "--no-fail-fast"],
        {
          cwd: ROOT,
          echoCommand: false,
          pipeOutput: false,
          onLine: (line) => {
            pkgLines.push(line);
            recordCargoTestLine(line, tracker);
          }
        }
      );
      const elapsed = formatDuration(Date.now() - started);

      if (pkgResult.error || pkgResult.status !== 0) {
        failedPackageCount += 1;
        lastFailedResult = pkgResult;
        console.error(`[FAIL] cargo test -p ${pkgName} (${elapsed})`);
        for (const line of pkgLines) {
          console.error(`  ${line}`);
        }
      } else {
        console.log(`[PASS] cargo test -p ${pkgName} (${elapsed})`);
      }
    }
  };

  await Promise.all(Array.from({ length: workerCount }, () => runWorker()));

  if (buildFailed || failedPackageCount > 0) {
    return {
      outcome: formatTestFailureOutcome(lastFailedResult, tracker, extraNotes),
      excludedSet,
      tuiCompileBlocked
    };
  }

  const testedCount = packagesToRun.length;
  return {
    outcome: {
      status: "pass",
      summary:
        excludedSet.size > 0
          ? `${testedCount}/${workspacePackages.length} compilable workspace crates passed via parallel cargo test (${workerCount} workers, ${excludedSet.size} excluded due to compile errors)`
          : `all ${workspacePackages.length} workspace crates passed via parallel cargo test (${workerCount} workers)`
    },
    excludedSet,
    tuiCompileBlocked
  };
}

async function runWorkspaceTestsStep(workspacePackages, checkState) {
  let exclusion = {
    excluded: [],
    directlyFailed: [],
    blockedDependents: [],
    externalFailed: []
  };

  if (checkState.compileFailed && checkState.failedPackages.size > 0) {
    const workspaceNameSet = new Set(workspacePackages.map((pkg) => pkg.name));
    const hasExternalFailure = [...checkState.failedPackages.keys()].some(
      (name) => !workspaceNameSet.has(name)
    );
    let fullMetadata = null;
    if (hasExternalFailure) {
      try {
        fullMetadata = loadWorkspaceMetadata({ noDeps: false });
      } catch (error) {
        console.error(
          `Warning: could not load full cargo metadata to map external compile failures: ${error instanceof Error ? error.message : String(error)}`
        );
      }
    }
    exclusion = computeExcludedTestPackages(
      checkState.failedPackages,
      workspacePackages,
      fullMetadata
    );
  }

  const excludedSet = new Set(exclusion.excluded);
  const tuiCompileBlocked =
    exclusion.blockedDependents.includes("vibex-tui") ||
    checkState.failedPackages.get("vibex-tui")?.blocksDependents === true;
  if (exclusion.excluded.length > 0 && exclusion.excluded.length >= workspacePackages.length) {
    return {
      outcome: {
        status: "skip",
        summary: `all ${workspacePackages.length} workspace crates affected by compile errors`
      },
      excludedSet,
      tuiCompileBlocked
    };
  }

  const extraNotes = [];
  if (exclusion.excluded.length > 0) {
    const testedCount = workspacePackages.length - exclusion.excluded.length;
    const note = `excluded ${exclusion.excluded.length} uncompilable crate(s) (${exclusion.excluded.join(", ")}) to test remaining ${testedCount} crate(s)`;
    console.log(`Note: ${note}`);
    extraNotes.push(note);
  }

  const useNextest = hasCargoNextest();
  if (!useNextest && process.platform === "win32") {
    return runWindowsParallelWorkspaceTests(
      workspacePackages,
      exclusion.excluded,
      extraNotes,
      tuiCompileBlocked
    );
  }

  const args = buildWorkspaceTestArgs(exclusion.excluded, { useNextest });
  const runnerLabel = useNextest ? "cargo nextest" : "cargo test";

  const tracker = {
    failedTests: [],
    failedTestSet: new Set(),
    failedTargets: [],
    failedTargetSet: new Set(),
    compileFailures: new Map()
  };

  const result = await spawnStreaming("cargo", args, {
    cwd: ROOT,
    onLine: (line) => recordCargoTestLine(line, tracker)
  });

  if (result.error) {
    const message = `${runnerLabel} failed to start: ${result.error.message}`;
    console.error(message);
    return {
      outcome: { status: "fail", summary: message, details: [message, ...extraNotes] },
      excludedSet,
      tuiCompileBlocked
    };
  }
  if (result.status !== 0) {
    return {
      outcome: formatTestFailureOutcome(result, tracker, extraNotes),
      excludedSet,
      tuiCompileBlocked
    };
  }

  const testedCount = workspacePackages.length - exclusion.excluded.length;
  return {
    outcome: {
      status: "pass",
      summary:
        exclusion.excluded.length > 0
          ? `${testedCount}/${workspacePackages.length} compilable workspace crates passed via ${runnerLabel} (${exclusion.excluded.length} excluded due to compile errors)`
          : `all ${workspacePackages.length} workspace crates passed via ${runnerLabel}`
    },
    excludedSet,
    tuiCompileBlocked
  };
}

async function runTuiPtyTestStep() {
  const useNextest = hasCargoNextest();
  const args = buildTuiPtyTestArgs({ useNextest });
  const runnerLabel = useNextest ? "cargo nextest" : "cargo test";
  const tracker = {
    failedTests: [],
    failedTestSet: new Set(),
    failedTargets: [],
    failedTargetSet: new Set(),
    compileFailures: new Map()
  };

  const result = await spawnStreaming("cargo", args, {
    cwd: ROOT,
    onLine: (line) => recordCargoTestLine(line, tracker)
  });

  if (result.error) {
    const message = `${runnerLabel} (vibex-tui pty) failed to start: ${result.error.message}`;
    console.error(message);
    return { status: "fail", summary: message, details: [message] };
  }
  if (result.status !== 0) {
    return formatTestFailureOutcome(result, tracker);
  }
  return {
    status: "pass",
    summary: `vibex-tui PTY harness tests passed via ${runnerLabel}`
  };
}

export async function runRustQualityChecks({
  failFast = false,
  reportSummary = false,
  writeStepSummary = false
} = {}) {
  const results = [];
  const shouldStop = () => failFast && results.some((item) => item.status === "fail");

  results.push(await executeCheck("rust-toolchain-pin", "Rust toolchain pin", checkToolchainPin));
  if (shouldStop()) return finish(results, reportSummary, writeStepSummary);

  let allowlistState = { allowed: new Set(), valid: false, errors: [] };
  results.push(
    await executeCheck("rust-future-incompat-allowlist", "Rust future-incompat allowlist", () => {
      allowlistState = loadFutureIncompatAllowlist();
      if (!allowlistState.valid) {
        return {
          status: "fail",
          summary: `${allowlistState.errors.length} allowlist validation error(s)`,
          details: allowlistState.errors
        };
      }
      return {
        status: "pass",
        summary: `${allowlistState.allowed.size} allowlisted exception(s)`
      };
    })
  );
  if (shouldStop()) return finish(results, reportSummary, writeStepSummary);

  let workspacePackages = [];
  let metadataOk = false;
  results.push(
    await executeCheck("rust-workspace-metadata", "Cargo workspace metadata", () => {
      const graph = loadWorkspaceMetadata({ noDeps: true });
      const members = new Set(graph.workspace_members);
      workspacePackages = graph.packages
        .filter((pkg) => members.has(pkg.id))
        .sort((left, right) => left.name.localeCompare(right.name));
      metadataOk = true;
      return {
        status: "pass",
        summary: `${workspacePackages.length} workspace crates resolved`
      };
    })
  );
  if (!metadataOk) {
    const reason = "Cargo workspace metadata failed to load";
    results.push(makeSkippedCheck("rustfmt", "Rust formatting (rustfmt)", reason));
    results.push(
      makeSkippedCheck("cargo-clippy", "Cargo clippy (-D warnings) & future-incompat", reason)
    );
    results.push(makeSkippedCheck("cargo-test", "Cargo workspace tests", reason));
    results.push(makeSkippedCheck("vibex-tui-pty-test", "vibex-tui PTY tests", reason));
    return finish(results, reportSummary, writeStepSummary);
  }

  const workspacePackageNames = workspacePackages.map((pkg) => pkg.name);

  results.push(
    await executeCheck("rustfmt", "Rust formatting (rustfmt)", () =>
      checkFormatting(workspacePackageNames)
    )
  );
  if (shouldStop()) return finish(results, reportSummary, writeStepSummary);

  let checkState = { failedPackages: new Map(), compileFailed: false };
  results.push(
    await executeCheck("cargo-clippy", "Cargo clippy (-D warnings) & future-incompat", async () => {
      const step = await runClippyAndFutureIncompatStep(allowlistState);
      checkState = {
        failedPackages: step.failedPackages,
        compileFailed: step.compileFailed
      };
      return step.outcome;
    })
  );
  if (shouldStop()) return finish(results, reportSummary, writeStepSummary);

  let tuiCompileBlocked = false;
  results.push(
    await executeCheck("cargo-test", "Cargo workspace tests", async () => {
      const step = await runWorkspaceTestsStep(workspacePackages, checkState);
      tuiCompileBlocked = step.tuiCompileBlocked;
      return step.outcome;
    })
  );
  if (shouldStop()) return finish(results, reportSummary, writeStepSummary);

  // The PTY layer drives the real binary through a real pseudo-terminal, which
  // needs the harness entry point. It is built only here, so a normal build does
  // not carry a second binary. The PTY assertions require a transparent Unix
  // byte stream (Kitty keyboard/graphics, OSC 5522, fd stderr diversion), which
  // Windows ConPTY strips or does not implement.
  if (process.platform === "win32") {
    results.push(
      makeSkippedCheck(
        "vibex-tui-pty-test",
        "vibex-tui PTY tests",
        "skipped on Windows (ConPTY does not preserve raw Unix PTY byte streams)"
      )
    );
  } else if (tuiCompileBlocked) {
    results.push(
      makeSkippedCheck(
        "vibex-tui-pty-test",
        "vibex-tui PTY tests",
        "skipped because vibex-tui (or a dependency) failed to compile in cargo check"
      )
    );
  } else {
    results.push(
      await executeCheck("vibex-tui-pty-test", "vibex-tui PTY tests", runTuiPtyTestStep)
    );
  }

  return finish(results, reportSummary, writeStepSummary);
}

function finish(results, reportSummary, writeStepSummary) {
  if (reportSummary) {
    reportCheckSummary(`Rust Quality Checks (${process.platform})`, results, {
      writeStepSummary
    });
  }
  return {
    ok: results.every((item) => item.status !== "fail"),
    results
  };
}

function isMainModule() {
  return Boolean(process.argv[1]) && pathToFileURL(resolve(process.argv[1])).href === import.meta.url;
}

if (isMainModule()) {
  const args = process.argv.slice(2);
  const unknown = args.filter((arg) => arg !== "--fail-fast");
  if (unknown.length > 0) {
    console.error("usage: node scripts/check-rust-quality.mjs [--fail-fast]");
    process.exit(1);
  }
  const failFast = args.includes("--fail-fast");
  const { ok } = await runRustQualityChecks({
    failFast,
    reportSummary: true,
    writeStepSummary: true
  });
  if (!ok) process.exitCode = 1;
}
