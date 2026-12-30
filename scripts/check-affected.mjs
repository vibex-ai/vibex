#!/usr/bin/env node
// Fast affected-crate Rust verification gate for local & multi-agent iteration.
//
// Detects modified crates from git working-tree changes (or `--base <ref>`),
// computes transitive reverse workspace dependents via `cargo metadata`, and
// runs formatting (changed `.rs` files only), `cargo clippy`, and
// `cargo nextest run` (falling back to `cargo test`) strictly on affected crates.
//
// Usage:
//   node scripts/check-affected.mjs [--base <ref>] [--direct-only] [--list]
//                                   [--no-fmt] [--no-clippy] [--no-test] [--fail-fast]

import { existsSync } from "node:fs";
import { dirname, relative, resolve } from "node:path";
import { spawnSync } from "node:child_process";
import console from "node:console";
import process from "node:process";
import { fileURLToPath, pathToFileURL } from "node:url";
import { executeCheck, reportCheckSummary, spawnStreaming } from "./check-runner.mjs";
import {
  buildTuiPtyTestArgs,
  formatCompileFailureDetails,
  hasCargoNextest,
  recordCargoCompileFailureLine,
  recordCargoTestLine
} from "./check-rust-quality.mjs";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const ROOT_MANIFEST_TRIGGERS = new Set(["Cargo.toml", "Cargo.lock", "rust-toolchain.toml"]);

function normalizeRelPath(filePath) {
  return String(filePath ?? "")
    .replace(/\\/gu, "/")
    .replace(/^\.\//u, "");
}

export function parseAffectedCliArgs(argv) {
  const options = {
    base: null,
    directOnly: false,
    listOnly: false,
    runFmt: true,
    runClippy: true,
    runTest: true,
    failFast: false
  };

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--base") {
      const value = argv[i + 1];
      if (!value || value.startsWith("-")) {
        throw new Error("--base requires a git ref");
      }
      options.base = value;
      i += 1;
      continue;
    }
    if (arg === "--direct-only") {
      options.directOnly = true;
      continue;
    }
    if (arg === "--list") {
      options.listOnly = true;
      continue;
    }
    if (arg === "--no-fmt") {
      options.runFmt = false;
      continue;
    }
    if (arg === "--no-clippy") {
      options.runClippy = false;
      continue;
    }
    if (arg === "--no-test") {
      options.runTest = false;
      continue;
    }
    if (arg === "--fail-fast") {
      options.failFast = true;
      continue;
    }
    throw new Error(`unknown argument: ${arg}`);
  }
  return options;
}

export function computeAffectedPackages(
  changedFiles,
  workspacePackages,
  { rootDir = ROOT, directOnly = false } = {}
) {
  const normalizedFiles = [...new Set(changedFiles.map(normalizeRelPath).filter(Boolean))].sort();
  const workspaceNames = new Set(workspacePackages.map((pkg) => pkg.name));

  // Map each workspace crate directory (longest-prefix first) to its package name.
  const crateRoots = workspacePackages
    .map((pkg) => {
      const manifestDir = dirname(pkg.manifest_path);
      const relDir = normalizeRelPath(relative(rootDir, manifestDir));
      return { name: pkg.name, relDir };
    })
    .sort((a, b) => b.relDir.length - a.relDir.length);

  let fullWorkspace = false;
  const directlyChanged = new Set();
  const changedRustFiles = [];

  for (const file of normalizedFiles) {
    if (ROOT_MANIFEST_TRIGGERS.has(file)) {
      fullWorkspace = true;
    }
    if (file.endsWith(".rs")) {
      changedRustFiles.push(file);
    }
    for (const crate of crateRoots) {
      if (crate.relDir === "" || file === crate.relDir || file.startsWith(`${crate.relDir}/`)) {
        directlyChanged.add(crate.name);
        break;
      }
    }
  }

  if (fullWorkspace) {
    return {
      fullWorkspace: true,
      directlyChanged: [...directlyChanged].sort(),
      affected: workspacePackages.map((pkg) => pkg.name).sort(),
      changedRustFiles
    };
  }

  if (directOnly || directlyChanged.size === 0) {
    const directSorted = [...directlyChanged].sort();
    return {
      fullWorkspace: false,
      directlyChanged: directSorted,
      affected: directSorted,
      changedRustFiles
    };
  }

  // Reverse dependency graph (normal + build dependencies; dev-deps are skipped
  // for transitive expansion so a leaf helper edit does not pull unrelated tests
  // unless directly edited).
  const reverseDeps = new Map();
  for (const pkg of workspacePackages) {
    for (const dep of pkg.dependencies ?? []) {
      if (!workspaceNames.has(dep.name)) continue;
      if (dep.kind === "dev") continue;
      let dependents = reverseDeps.get(dep.name);
      if (!dependents) {
        dependents = new Set();
        reverseDeps.set(dep.name, dependents);
      }
      dependents.add(pkg.name);
    }
  }

  const affected = new Set(directlyChanged);
  const queue = [...directlyChanged];
  while (queue.length > 0) {
    const current = queue.shift();
    for (const dependent of reverseDeps.get(current) ?? []) {
      if (affected.has(dependent)) continue;
      affected.add(dependent);
      queue.push(dependent);
    }
  }

  return {
    fullWorkspace: false,
    directlyChanged: [...directlyChanged].sort(),
    affected: [...affected].sort(),
    changedRustFiles
  };
}

function runGit(args) {
  const result = spawnSync("git", args, {
    cwd: ROOT,
    encoding: "utf8",
    maxBuffer: 32 * 1024 * 1024
  });
  if (result.error || result.status !== 0) {
    return [];
  }
  return String(result.stdout ?? "")
    .split(/\r?\n/u)
    .map((line) => line.trim())
    .filter(Boolean);
}

function collectChangedFiles(baseRef) {
  const files = new Set();

  if (baseRef) {
    for (const f of runGit(["diff", "--name-only", `${baseRef}...HEAD`])) {
      files.add(f);
    }
  }

  // Always include staged, unstaged, and untracked files in the working tree.
  for (const f of runGit(["diff", "--name-only"])) files.add(f);
  for (const f of runGit(["diff", "--name-only", "--cached"])) files.add(f);
  for (const f of runGit(["ls-files", "--others", "--exclude-standard"])) files.add(f);

  // If working tree is clean and no --base was specified, compare current branch against main.
  if (files.size === 0 && !baseRef) {
    const branch = runGit(["rev-parse", "--abbrev-ref", "HEAD"])[0];
    if (branch && branch !== "main" && branch !== "HEAD") {
      for (const f of runGit(["diff", "--name-only", "main...HEAD"])) {
        files.add(f);
      }
    }
  }

  return [...files].sort();
}

function loadWorkspacePackages() {
  const result = spawnSync("cargo", ["metadata", "--locked", "--no-deps", "--format-version", "1"], {
    cwd: ROOT,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024
  });
  if (result.error || result.status !== 0) {
    throw new Error(`cargo metadata failed: ${result.stderr || result.error?.message || result.status}`);
  }
  const graph = JSON.parse(result.stdout);
  const members = new Set(graph.workspace_members);
  return graph.packages
    .filter((pkg) => members.has(pkg.id))
    .sort((a, b) => a.name.localeCompare(b.name));
}

function checkChangedRustFmt(changedRustFiles) {
  const existing = changedRustFiles.filter((file) => existsSync(resolve(ROOT, file)));
  if (existing.length === 0) {
    return { status: "pass", summary: "no modified Rust files to format-check" };
  }
  const args = ["--edition", "2024", "--check", ...existing];
  console.log(`> rustfmt --edition 2024 --check (${existing.length} changed file(s))`);
  const res = spawnSync("rustfmt", args, {
    cwd: ROOT,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024
  });
  if (res.error) {
    return {
      status: "fail",
      summary: `rustfmt failed to start: ${res.error.message}`,
      details: [res.error.message]
    };
  }
  if (res.status !== 0) {
    if (res.stdout) process.stdout.write(res.stdout);
    if (res.stderr) process.stderr.write(res.stderr);
    return {
      status: "fail",
      summary: `unformatted Rust file(s) — run \`rustfmt --edition 2024 <files>\` or \`cargo fmt\``,
      details: existing
    };
  }
  return { status: "pass", summary: `${existing.length} changed Rust file(s) formatted` };
}

async function runAffectedClippy(packages, fullWorkspace) {
  const args = ["clippy"];
  if (fullWorkspace) {
    args.push("--workspace");
  } else {
    for (const pkg of packages) args.push("-p", pkg);
  }
  args.push("--all-targets", "--locked", "--keep-going", "--", "-D", "warnings");

  const failedPackages = new Map();
  const res = await spawnStreaming("cargo", args, {
    cwd: ROOT,
    onLine: (line) => recordCargoCompileFailureLine(line, failedPackages)
  });

  if (res.error || res.status !== 0) {
    const details = formatCompileFailureDetails(failedPackages).map((item) => `clippy failed: ${item}`);
    return {
      status: "fail",
      summary:
        failedPackages.size > 0
          ? `clippy errors in ${failedPackages.size} crate(s)`
          : `cargo clippy exited with status ${res.status ?? 1}`,
      details: details.length > 0 ? details : [`cargo clippy exited with status ${res.status ?? 1}`]
    };
  }
  return {
    status: "pass",
    summary: fullWorkspace
      ? "full workspace clippy passed (-D warnings)"
      : `${packages.length} affected crate(s) passed clippy (-D warnings)`
  };
}

async function runAffectedTests(packages, fullWorkspace) {
  const useNextest = hasCargoNextest();
  const runnerLabel = useNextest ? "cargo nextest" : "cargo test";
  const args = useNextest ? ["nextest", "run"] : ["test"];
  if (fullWorkspace) {
    args.push("--workspace");
  } else {
    for (const pkg of packages) args.push("-p", pkg);
  }
  args.push("--locked", "--no-fail-fast");

  const tracker = {
    failedTests: [],
    failedTestSet: new Set(),
    failedTargets: [],
    failedTargetSet: new Set(),
    compileFailures: new Map()
  };

  const res = await spawnStreaming("cargo", args, {
    cwd: ROOT,
    onLine: (line) => recordCargoTestLine(line, tracker)
  });

  if (res.error || res.status !== 0) {
    const details = [
      ...formatCompileFailureDetails(tracker.compileFailures).map((item) => `compile/link failed: ${item}`),
      ...tracker.failedTests.slice(0, 50).map((name) => `FAILED test: ${name}`)
    ];
    return {
      status: "fail",
      summary:
        tracker.failedTests.length > 0
          ? `${tracker.failedTests.length} failed test(s) via ${runnerLabel}`
          : `${runnerLabel} exited with status ${res.status ?? 1}`,
      details: details.length > 0 ? details : [`${runnerLabel} exited with status ${res.status ?? 1}`]
    };
  }
  return {
    status: "pass",
    summary: fullWorkspace
      ? `full workspace tests passed via ${runnerLabel}`
      : `${packages.length} affected crate(s) passed via ${runnerLabel}`
  };
}

async function runAffectedTuiPtyTest() {
  const useNextest = hasCargoNextest();
  const args = buildTuiPtyTestArgs({ useNextest, ciProfile: false });
  const runnerLabel = useNextest ? "cargo nextest" : "cargo test";
  const res = await spawnStreaming("cargo", args, { cwd: ROOT });
  if (res.error || res.status !== 0) {
    return {
      status: "fail",
      summary: `vibex-tui PTY tests failed via ${runnerLabel}`
    };
  }
  return {
    status: "pass",
    summary: `vibex-tui PTY tests passed via ${runnerLabel}`
  };
}

async function main() {
  let options;
  try {
    options = parseAffectedCliArgs(process.argv.slice(2));
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    console.error(
      "usage: node scripts/check-affected.mjs [--base <ref>] [--direct-only] [--list] [--no-fmt] [--no-clippy] [--no-test] [--fail-fast]"
    );
    process.exit(1);
  }

  const workspacePackages = loadWorkspacePackages();
  const changedFiles = collectChangedFiles(options.base);
  const plan = computeAffectedPackages(changedFiles, workspacePackages, {
    directOnly: options.directOnly
  });

  if (options.listOnly) {
    console.log(
      JSON.stringify(
        {
          fullWorkspace: plan.fullWorkspace,
          directlyChanged: plan.directlyChanged,
          affected: plan.affected,
          changedRustFiles: plan.changedRustFiles
        },
        null,
        2
      )
    );
    return;
  }

  if (!plan.fullWorkspace && plan.affected.length === 0) {
    console.log("No affected Rust crates detected for current changes.");
    return;
  }

  console.log(
    plan.fullWorkspace
      ? `Root manifest changed — checking full workspace (${plan.affected.length} crates)`
      : `Directly changed (${plan.directlyChanged.length}): ${plan.directlyChanged.join(", ")}\nAffected crates (${plan.affected.length}): ${plan.affected.join(", ")}`
  );

  const results = [];
  const shouldStop = () => options.failFast && results.some((item) => item.status === "fail");

  if (options.runFmt) {
    results.push(
      await executeCheck("rustfmt-changed", "Rust formatting (changed files)", () =>
        checkChangedRustFmt(plan.changedRustFiles)
      )
    );
  }
  if (!shouldStop() && options.runClippy) {
    results.push(
      await executeCheck("cargo-clippy-affected", "Cargo clippy (affected)", () =>
        runAffectedClippy(plan.affected, plan.fullWorkspace)
      )
    );
  }
  if (!shouldStop() && options.runTest) {
    results.push(
      await executeCheck("cargo-test-affected", "Cargo tests (affected)", () =>
        runAffectedTests(plan.affected, plan.fullWorkspace)
      )
    );
    if (!shouldStop() && process.platform !== "win32" && plan.affected.includes("vibex-tui")) {
      results.push(
        await executeCheck("vibex-tui-pty-affected", "vibex-tui PTY tests", runAffectedTuiPtyTest)
      );
    }
  }

  reportCheckSummary(`Affected Rust Checks (${process.platform})`, results, {
    writeStepSummary: false
  });
  if (!results.every((item) => item.status !== "fail")) {
    process.exitCode = 1;
  }
}

function isMainModule() {
  return Boolean(process.argv[1]) && pathToFileURL(resolve(process.argv[1])).href === import.meta.url;
}

if (isMainModule()) {
  await main();
}
