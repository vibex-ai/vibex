import { dirname, resolve } from "node:path";
import console from "node:console";
import process from "node:process";
import { fileURLToPath, pathToFileURL } from "node:url";
import {
  executeCheck,
  reportCheckSummary,
  spawnStreaming
} from "./check-runner.mjs";
import { runRustQualityChecks } from "./check-rust-quality.mjs";
import { runLicenseChecks } from "./check-licenses.mjs";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const VALID_SUITES = new Set(["rust", "frontend", "licenses"]);

function pnpmInvocation(args) {
  const execPath = process.env.npm_execpath;
  if (execPath && /\.(?:c|m)?js$/iu.test(execPath)) {
    return {
      command: process.execPath,
      args: [execPath, ...args],
      shell: false,
      displayCommand: `pnpm ${args.join(" ")}`
    };
  }
  return {
    command: "pnpm",
    args,
    shell: process.platform === "win32",
    displayCommand: `pnpm ${args.join(" ")}`
  };
}

async function runPnpmCommand(args) {
  const invocation = pnpmInvocation(args);
  console.log(`> ${invocation.displayCommand}`);
  const result = await spawnStreaming(invocation.command, invocation.args, {
    cwd: ROOT,
    shell: invocation.shell,
    echoCommand: false
  });
  if (result.error) {
    const message = `${invocation.displayCommand} failed to start: ${result.error.message}`;
    console.error(message);
    return { status: "fail", summary: message, details: [message] };
  }
  if (result.status !== 0) {
    const message = `${invocation.displayCommand} exited with status ${result.status ?? 1}`;
    return { status: "fail", summary: message, details: [message] };
  }
  return {
    status: "pass",
    summary: `${invocation.displayCommand} passed`
  };
}

export async function runFrontendChecks({ failFast = false } = {}) {
  const results = [];
  results.push(
    await executeCheck("frontend-typecheck", "Frontend typecheck", () =>
      runPnpmCommand(["-r", "--if-present", "typecheck"])
    )
  );
  if (failFast && results.some((item) => item.status === "fail")) {
    return { ok: false, results };
  }
  results.push(
    await executeCheck("frontend-lint", "Frontend lint", () => runPnpmCommand(["run", "lint"]))
  );
  if (failFast && results.some((item) => item.status === "fail")) {
    return { ok: false, results };
  }
  results.push(
    await executeCheck("design-tokens", "Design tokens & WCAG contrast gate", () =>
      runPnpmCommand(["run", "check:desktop-ui"])
    )
  );
  return {
    ok: results.every((item) => item.status !== "fail"),
    results
  };
}

export async function runAllChecks({
  failFast = false,
  only = null,
  reportSummary = true,
  writeStepSummary = true
} = {}) {
  const results = [];
  const shouldStop = () => failFast && results.some((item) => item.status === "fail");

  if (!only || only === "rust") {
    const rust = await runRustQualityChecks({
      failFast,
      reportSummary: false,
      writeStepSummary: false
    });
    results.push(...rust.results);
  }

  if ((!only || only === "frontend") && !shouldStop()) {
    const frontend = await runFrontendChecks({ failFast });
    results.push(...frontend.results);
  }

  if ((!only || only === "licenses") && !shouldStop()) {
    results.push(
      await executeCheck("licenses", "License, asset & SBOM audit", () => {
        const licenseResult = runLicenseChecks({ write: false });
        if (!licenseResult.ok) {
          return {
            status: "fail",
            summary: licenseResult.summary,
            details: licenseResult.errors
          };
        }
        return {
          status: "pass",
          summary: licenseResult.summary
        };
      })
    );
  }

  const label = only ? `Quality Checks: ${only} (${process.platform})` : `Default Checks (${process.platform})`;
  if (reportSummary) {
    reportCheckSummary(label, results, { writeStepSummary });
  }
  return {
    ok: results.every((item) => item.status !== "fail"),
    results
  };
}

export function parseCliArgs(argv) {
  let failFast = false;
  let only = null;
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === "--fail-fast") {
      failFast = true;
      continue;
    }
    if (arg === "--only") {
      const value = argv[index + 1];
      if (!value || !VALID_SUITES.has(value)) {
        throw new Error(
          `invalid --only value ${JSON.stringify(value)}; expected one of: ${[...VALID_SUITES].join(", ")}`
        );
      }
      only = value;
      index += 1;
      continue;
    }
    throw new Error(`unknown argument: ${arg}`);
  }
  return { failFast, only };
}

function isMainModule() {
  return Boolean(process.argv[1]) && pathToFileURL(resolve(process.argv[1])).href === import.meta.url;
}

if (isMainModule()) {
  let options;
  try {
    options = parseCliArgs(process.argv.slice(2));
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    console.error("usage: node scripts/check-all.mjs [--fail-fast] [--only rust|frontend|licenses]");
    process.exit(1);
  }
  const { ok } = await runAllChecks(options);
  if (!ok) process.exitCode = 1;
}
