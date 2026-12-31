#!/usr/bin/env node
// Self-test for scripts/check-runner.mjs, scripts/check-rust-quality.mjs, and
// scripts/check-all.mjs.
//
// Usage: node scripts/check-ci-runner.test.mjs

import assert from "node:assert/strict";
import process from "node:process";

import {
  executeCheck,
  formatDuration,
  formatGithubStepSummaryMarkdown,
  formatTerminalSummary,
  spawnStreaming,
  stripAnsi
} from "./check-runner.mjs";
import {
  buildTuiPtyTestArgs,
  buildWorkspaceTestArgs,
  computeExcludedTestPackages,
  computeWindowsParallelTestWorkers,
  formatCompileFailureDetails,
  hasCargoNextest,
  orderPackagesForParallelTests,
  parseCargoCompileFailures,
  parseCargoTestFailures,
  parseFutureIncompatOutput
} from "./check-rust-quality.mjs";
import { computeAffectedPackages, parseAffectedCliArgs } from "./check-affected.mjs";
import { parseCliArgs } from "./check-all.mjs";

// 1. ANSI stripping and duration formatting.
assert.equal(
  stripAnsi("\x1b[1m\x1b[31merror\x1b[0m: could not compile `vibex-core` (lib)"),
  "error: could not compile `vibex-core` (lib)"
);
assert.equal(formatDuration(450), "450ms");
assert.equal(formatDuration(12500), "12.5s");
assert.equal(formatDuration(125000), "2m 5.0s");

// 2. Cargo compile failure parsing: distinguish lib/build failures from test/bin-only failures.
const compileOutput = [
  "error: could not compile `vibex-core` (lib) due to 2 previous errors",
  'error: could not compile `vibex-tui` (test "render") due to 1 previous error',
  "error: could not compile `vibex-tui` (lib test) due to 1 previous error",
  'error: could not compile `vibex-server` (bin "vibex-server") due to 1 previous error',
  "error: could not compile `vibex-native` (build script) due to 1 previous error",
  "error: failed to run custom build command for `openssl-sys v0.9.104 (/tmp/openssl-sys)`"
].join("\r\n");

const parsedCompile = parseCargoCompileFailures(compileOutput);
assert.equal(parsedCompile.get("vibex-core")?.blocksDependents, true);
assert.equal(parsedCompile.get("vibex-tui")?.blocksDependents, false);
assert.deepEqual([...parsedCompile.get("vibex-tui").targets].sort(), ["lib test", 'test "render"']);
assert.equal(parsedCompile.get("vibex-server")?.blocksDependents, false);
assert.equal(parsedCompile.get("vibex-native")?.blocksDependents, true);
assert.equal(parsedCompile.get("openssl-sys")?.blocksDependents, true);
assert.deepEqual(formatCompileFailureDetails(parsedCompile), [
  "openssl-sys (custom build)",
  "vibex-core (lib)",
  "vibex-native (build script)",
  'vibex-server (bin "vibex-server")',
  'vibex-tui (lib test, test "render")'
]);

// 3. Reverse-dependency exclusion for `cargo test --workspace --exclude ...`.
const workspacePackages = [
  { id: "ws/core", name: "vibex-core", dependencies: [] },
  {
    id: "ws/runtime",
    name: "vibex-runtime",
    dependencies: [{ name: "vibex-core", kind: null }]
  },
  {
    id: "ws/desktop",
    name: "vibex-desktop",
    dependencies: [{ name: "vibex-runtime", kind: null }]
  },
  {
    id: "ws/tui",
    name: "vibex-tui",
    dependencies: []
  },
  {
    id: "ws/tui-app",
    name: "vibex-tui-app",
    dependencies: [{ name: "vibex-tui", kind: null }]
  },
  {
    id: "ws/standalone",
    name: "vibex-standalone",
    dependencies: []
  }
];

const libAndTestFailures = parseCargoCompileFailures(
  [
    "error: could not compile `vibex-core` (lib) due to 1 previous error",
    'error: could not compile `vibex-tui` (test "render") due to 1 previous error'
  ].join("\n")
);

const exclusion = computeExcludedTestPackages(libAndTestFailures, workspacePackages);
assert.deepEqual(exclusion.directlyFailed, ["vibex-core", "vibex-tui"]);
assert.deepEqual(exclusion.blockedDependents, ["vibex-desktop", "vibex-runtime"]);
// vibex-tui failed only in a test target, so vibex-tui-app and vibex-standalone remain testable.
assert.deepEqual(exclusion.excluded, [
  "vibex-core",
  "vibex-desktop",
  "vibex-runtime",
  "vibex-tui"
]);

// 4. External crate failure maps to affected workspace crates through full metadata.
const externalFailure = parseCargoCompileFailures(
  "error: failed to run custom build command for `openssl-sys v0.9.104`"
);
const fullMetadata = {
  packages: [
    ...workspacePackages,
    { id: "ext/openssl-sys", name: "openssl-sys" },
    { id: "ext/native-tls", name: "native-tls" }
  ],
  resolve: {
    nodes: [
      { id: "ext/openssl-sys", deps: [] },
      { id: "ext/native-tls", deps: [{ pkg: "ext/openssl-sys" }] },
      { id: "ws/runtime", deps: [{ pkg: "ext/native-tls" }, { pkg: "ws/core" }] },
      { id: "ws/desktop", deps: [{ pkg: "ws/runtime" }] },
      { id: "ws/core", deps: [] },
      { id: "ws/standalone", deps: [] }
    ]
  }
};
const externalExclusion = computeExcludedTestPackages(
  externalFailure,
  workspacePackages,
  fullMetadata
);
assert.deepEqual(externalExclusion.externalFailed, ["openssl-sys"]);
assert.deepEqual(externalExclusion.excluded, ["vibex-desktop", "vibex-runtime"]);

// 5. Cargo test failure parser collects multiple test failures across multiple targets.
const testOutput = [
  "running 3 tests",
  "test operator::tests::registers_builtin ... ok",
  "test operator::tests::handles_timeout ... FAILED",
  "test operator::tests::handles_timeout ... FAILED",
  "error: test failed, to rerun pass `-p vibex-core --lib`",
  "running 2 tests",
  "test theme::tests::resolves_ansi_palette ... FAILED",
  "error: test failed, to rerun pass `-p vibex-tui --test render`"
].join("\n");

const parsedTests = parseCargoTestFailures(testOutput);
assert.deepEqual(parsedTests.failedTests, [
  "operator::tests::handles_timeout",
  "theme::tests::resolves_ansi_palette"
]);
assert.deepEqual(parsedTests.failedTargets, [
  "-p vibex-core --lib",
  "-p vibex-tui --test render"
]);

// 5b. Cargo nextest failure parsing and command construction.
const nextestOutput = [
  "        PASS [   0.015s] ( 1/13) vibex-core path::tests::ok_case",
  "        FAIL [   0.042s] ( 2/13) vibex-core operator::tests::handles_timeout",
  "   TIMED OUT [  30.001s] vibex-tui::integration timeline::hangs"
].join("\n");
const parsedNextest = parseCargoTestFailures(nextestOutput);
assert.deepEqual(parsedNextest.failedTests, [
  "vibex-core operator::tests::handles_timeout",
  "vibex-tui::integration timeline::hangs"
]);
assert.deepEqual(buildWorkspaceTestArgs(["vibex-desktop"], { useNextest: true, ciProfile: true }), [
  "nextest",
  "run",
  "--profile",
  "ci",
  "--workspace",
  "--exclude",
  "vibex-desktop",
  "--locked",
  "--no-fail-fast"
]);
assert.deepEqual(buildWorkspaceTestArgs([], { useNextest: false, ciProfile: true }), [
  "test",
  "--workspace",
  "--locked",
  "--no-fail-fast"
]);
assert.deepEqual(buildTuiPtyTestArgs({ useNextest: true, ciProfile: false }), [
  "nextest",
  "run",
  "--package",
  "vibex-tui",
  "--features",
  "pty-harness",
  "--test",
  "pty",
  "--locked",
  "--no-fail-fast"
]);

// Windows skips nextest's process-per-test mode by default (unless explicitly forced)
// and orders heaviest workspace test packages first for package-level parallelism.
assert.equal(
  hasCargoNextest({
    platform: "win32",
    env: {},
    probeCommand: () => ({ status: 0 })
  }),
  false
);
assert.equal(
  hasCargoNextest({
    platform: "win32",
    env: { VIBEX_FORCE_NEXTEST: "1" },
    probeCommand: () => ({ status: 0 })
  }),
  true
);
assert.equal(
  hasCargoNextest({
    platform: "linux",
    env: {},
    probeCommand: () => ({ status: 0 })
  }),
  true
);
assert.deepEqual(
  orderPackagesForParallelTests([
    "vibex-ui",
    "vibex-db",
    "vibex-desktop-runtime",
    "vibex-core",
    "vibex-agent"
  ]),
  ["vibex-desktop-runtime", "vibex-agent", "vibex-db", "vibex-core", "vibex-ui"]
);
assert.equal(computeWindowsParallelTestWorkers({ cpuCount: 4, env: {} }), 3);
assert.equal(computeWindowsParallelTestWorkers({ cpuCount: 2, env: {} }), 2);
assert.equal(
  computeWindowsParallelTestWorkers({ cpuCount: 4, env: { VIBEX_WIN_TEST_WORKERS: "2" } }),
  2
);

// 5c. Affected-crate detection for `scripts/check-affected.mjs`.
const affectedWorkspace = [
  {
    name: "vibex-core",
    manifest_path: "/repo/crates/core/Cargo.toml",
    dependencies: []
  },
  {
    name: "vibex-tui",
    manifest_path: "/repo/crates/vibex-tui/Cargo.toml",
    dependencies: [{ name: "vibex-core", kind: null }]
  },
  {
    name: "vibex-desktop",
    manifest_path: "/repo/apps/desktop/Cargo.toml",
    dependencies: [{ name: "vibex-tui", kind: null }]
  },
  {
    name: "vibex-mobile",
    manifest_path: "/repo/apps/mobile/Cargo.toml",
    dependencies: [{ name: "vibex-core", kind: null }]
  }
];
const tuiAffected = computeAffectedPackages(
  ["crates/vibex-tui/src/view.rs"],
  affectedWorkspace,
  { rootDir: "/repo" }
);
assert.equal(tuiAffected.fullWorkspace, false);
assert.deepEqual(tuiAffected.directlyChanged, ["vibex-tui"]);
assert.deepEqual(tuiAffected.affected, ["vibex-desktop", "vibex-tui"]);
assert.deepEqual(tuiAffected.changedRustFiles, ["crates/vibex-tui/src/view.rs"]);

const directOnlyAffected = computeAffectedPackages(
  ["crates/vibex-tui/src/view.rs"],
  affectedWorkspace,
  { rootDir: "/repo", directOnly: true }
);
assert.deepEqual(directOnlyAffected.affected, ["vibex-tui"]);

const rootManifestAffected = computeAffectedPackages(["Cargo.toml"], affectedWorkspace, {
  rootDir: "/repo"
});
assert.equal(rootManifestAffected.fullWorkspace, true);
assert.equal(rootManifestAffected.affected.length, 4);

assert.deepEqual(parseAffectedCliArgs(["--base", "main", "--direct-only", "--no-clippy"]), {
  base: "main",
  directOnly: true,
  listOnly: false,
  runFmt: true,
  runClippy: false,
  runTest: true,
  failFast: false
});
assert.throws(() => parseAffectedCliArgs(["--base"]), /--base requires a git ref/u);

// 6. Future-incompat parser.
const compat = parseFutureIncompatOutput([
  "warning: the following packages contain code that will be rejected by a future version of Rust: foo v0.1.0, bar v0.2.3",
  "note: to see what the problems were, use the option `--future-incompat-report`, or run `cargo report future-incompatibilities --id 1`"
]);
assert.equal(compat.hasReport, true);
assert.deepEqual([...compat.reportedPackages].sort(), ["bar v0.2.3", "foo v0.1.0"]);

// 7. CLI argument parsing for check-all.mjs.
assert.deepEqual(parseCliArgs([]), { failFast: false, only: null });
assert.deepEqual(parseCliArgs(["--fail-fast"]), { failFast: true, only: null });
assert.deepEqual(parseCliArgs(["--only", "frontend"]), { failFast: false, only: "frontend" });
assert.deepEqual(parseCliArgs(["--fail-fast", "--only", "rust"]), {
  failFast: true,
  only: "rust"
});
assert.throws(() => parseCliArgs(["--only", "invalid"]), /invalid --only value/u);
assert.throws(() => parseCliArgs(["--bogus"]), /unknown argument/u);

// 8. Streaming process helper strips ANSI and splits CRLF cleanly.
const capturedLines = [];
const streamResult = await spawnStreaming(
  process.execPath,
  [
    "-e",
    'process.stdout.write("\\x1b[32mline-1\\x1b[0m\\r\\nline-2\\n"); process.stderr.write("err-1");'
  ],
  {
    echoCommand: false,
    pipeOutput: false,
    onLine: (line, stream) => capturedLines.push(`${stream}:${line}`)
  }
);
assert.equal(streamResult.status, 0);
assert.deepEqual(capturedLines.sort(), ["stderr:err-1", "stdout:line-1", "stdout:line-2"]);

// 8b. Streaming process helper does not hang when a grandchild inherits stdout/stderr pipes.
const leakedStarted = Date.now();
const leakedLines = [];
const leakedResult = await spawnStreaming(
  process.execPath,
  [
    "-e",
    `const { spawn } = require("node:child_process");
     const holder = spawn(process.execPath, ["-e", "setTimeout(() => {}, 5000)"], { detached: true, stdio: "inherit" });
     holder.unref();
     process.stdout.write("parent-done\\n");`
  ],
  {
    echoCommand: false,
    pipeOutput: false,
    closeDrainMs: 150,
    onLine: (line) => leakedLines.push(line)
  }
);
const leakedElapsed = Date.now() - leakedStarted;
assert.equal(leakedResult.status, 0);
assert.ok(leakedLines.includes("parent-done"));
assert.ok(
  leakedElapsed < 2500,
  `spawnStreaming waited ${leakedElapsed}ms for a grandchild holding inherited pipes`
);

// 9. Multi-failure summary formatting (terminal + GitHub Step Summary Markdown).
const results = [];
results.push(await executeCheck("c1", "Check One", () => ({ status: "pass", summary: "ok" })));
results.push(
  await executeCheck("c2", "Check Two", () => ({
    status: "fail",
    summary: "2 issues | found",
    details: ["first issue", "second `issue`"]
  }))
);
results.push(
  await executeCheck("c3", "Check Three", () => {
    throw new Error("boom line 1\nboom line 2");
  })
);
assert.deepEqual(
  results.map((r) => r.status),
  ["pass", "fail", "fail"]
);

const terminalSummary = formatTerminalSummary("Test Suite", results);
assert.ok(terminalSummary.includes("Result: FAIL (1 passed, 2 failed, 0 skipped"));
assert.ok(terminalSummary.includes("first issue"));
assert.ok(terminalSummary.includes("boom line 1"));

const markdownSummary = formatGithubStepSummaryMarkdown("Test Suite", results);
assert.ok(markdownSummary.includes("| Check Two | FAIL |"));
assert.ok(markdownSummary.includes("2 issues \\| found"));
assert.ok(markdownSummary.includes("- `second 'issue'`"));
assert.ok(markdownSummary.includes("#### Check Three"));

console.log("check-ci-runner self-test passed");
