import { appendFileSync } from "node:fs";
import { spawn } from "node:child_process";
import console from "node:console";
import process from "node:process";
import { StringDecoder } from "node:string_decoder";

const ANSI_PATTERN = /\x1b\[[0-9;?]*[ -/]*[@-~]/gu;

export function stripAnsi(text) {
  return String(text ?? "").replace(ANSI_PATTERN, "");
}

export function isGithubActions() {
  return process.env.GITHUB_ACTIONS === "true";
}

export function formatDuration(ms) {
  if (!Number.isFinite(ms) || ms < 0) return "0.0s";
  if (ms < 1000) return `${Math.round(ms)}ms`;
  const seconds = ms / 1000;
  if (seconds < 60) return `${seconds.toFixed(1)}s`;
  const minutes = Math.floor(seconds / 60);
  const rem = seconds - minutes * 60;
  return `${minutes}m ${rem.toFixed(1)}s`;
}

function escapeGithubCommandValue(value) {
  return String(value ?? "")
    .replaceAll("%", "%25")
    .replaceAll("\r", "%0D")
    .replaceAll("\n", "%0A");
}

function escapeGithubCommandProperty(value) {
  return escapeGithubCommandValue(value)
    .replaceAll(":", "%3A")
    .replaceAll(",", "%2C");
}

export function emitGithubAnnotation(level, title, message) {
  if (!isGithubActions()) return;
  const safeTitle = escapeGithubCommandProperty(title);
  const safeMessage = escapeGithubCommandValue(message);
  console.log(`::${level} title=${safeTitle}::${safeMessage}`);
}

export function beginCheckGroup(title) {
  if (isGithubActions()) {
    console.log(`::group::${title}`);
  } else {
    console.log(`\n=== ${title} ===`);
  }
}

export function endCheckGroup() {
  if (isGithubActions()) {
    console.log("::endgroup::");
  }
}

/**
 * Spawn a child process, streaming stdout and stderr directly to the parent
 * process in real time while feeding ANSI-stripped complete lines to `onLine`.
 */
export function spawnStreaming(command, args, options = {}) {
  const {
    cwd,
    env,
    shell = false,
    onLine = null,
    echoCommand = true,
    pipeOutput = true,
    closeDrainMs = 2000
  } = options;

  if (echoCommand) {
    console.log(`> ${command} ${args.join(" ")}`);
  }

  return new Promise((resolve) => {
    let child;
    try {
      child = spawn(command, args, {
        cwd,
        env,
        shell,
        stdio: ["inherit", "pipe", "pipe"]
      });
    } catch (error) {
      resolve({ status: null, signal: null, error });
      return;
    }

    const decoders = {
      stdout: new StringDecoder("utf8"),
      stderr: new StringDecoder("utf8")
    };
    const buffers = { stdout: "", stderr: "" };
    const flushed = { stdout: false, stderr: false };
    let drainTimer = null;

    function handleChunk(streamName, targetStream, chunk) {
      if (settled) return;
      if (pipeOutput) {
        targetStream.write(chunk);
      }
      if (!onLine) return;
      buffers[streamName] += decoders[streamName].write(chunk);
      const parts = buffers[streamName].split(/\r?\n/u);
      buffers[streamName] = parts.pop() ?? "";
      for (const line of parts) {
        onLine(stripAnsi(line), streamName);
      }
    }

    function flushStream(streamName) {
      if (flushed[streamName]) return;
      flushed[streamName] = true;
      if (!onLine) return;
      buffers[streamName] += decoders[streamName].end();
      if (buffers[streamName].length > 0) {
        onLine(stripAnsi(buffers[streamName]), streamName);
        buffers[streamName] = "";
      }
    }

    child.stdout?.on("data", (chunk) => handleChunk("stdout", process.stdout, chunk));
    child.stderr?.on("data", (chunk) => handleChunk("stderr", process.stderr, chunk));

    let settled = false;
    function finish(status, signal, error) {
      if (settled) return;
      settled = true;
      if (drainTimer !== null) {
        clearTimeout(drainTimer);
        drainTimer = null;
      }
      flushStream("stdout");
      flushStream("stderr");
      resolve({ status, signal, error });
    }

    child.on("error", (error) => {
      finish(null, null, error);
    });

    // On Windows (and occasionally Unix), a test binary may spawn a grandchild
    // process that inherits stdout/stderr pipe handles. Waiting solely on
    // `close` would block forever even after the child itself has exited. Wait
    // briefly after `exit` for normal pipe draining, then tear down lingering
    // streams so the runner can continue.
    child.on("exit", (code, signal) => {
      if (settled) return;
      drainTimer = setTimeout(() => {
        if (settled) return;
        child.stdout?.destroy();
        child.stderr?.destroy();
        finish(code, signal, null);
      }, closeDrainMs);
    });

    child.on("close", (code, signal) => {
      finish(code, signal, null);
    });
  });
}

/**
 * Run a single check inside a visual group, capturing timing and normalizing
 * the result shape `{ id, name, status: "pass" | "fail" | "skip", durationMs, summary, details }`.
 */
export async function executeCheck(id, name, fn) {
  const startedAt = Date.now();
  beginCheckGroup(name);
  let result;
  try {
    const outcome = await fn();
    const durationMs = Date.now() - startedAt;
    if (outcome && typeof outcome === "object" && "status" in outcome) {
      result = {
        id,
        name,
        status: outcome.status,
        durationMs,
        summary: outcome.summary ?? "",
        details: Array.isArray(outcome.details) ? outcome.details : []
      };
    } else {
      result = {
        id,
        name,
        status: "pass",
        durationMs,
        summary: typeof outcome === "string" ? outcome : "",
        details: []
      };
    }
  } catch (error) {
    const durationMs = Date.now() - startedAt;
    const message = error instanceof Error ? error.message : String(error);
    console.error(message);
    result = {
      id,
      name,
      status: "fail",
      durationMs,
      summary: message.split(/\r?\n/u)[0] ?? "failed",
      details: message.split(/\r?\n/u).filter(Boolean)
    };
  } finally {
    endCheckGroup();
  }

  if (result.status === "fail") {
    const headline = result.summary || `${name} failed`;
    emitGithubAnnotation("error", name, headline);
    console.error(`[FAIL] ${name} (${formatDuration(result.durationMs)}): ${headline}`);
  } else if (result.status === "skip") {
    console.log(`[SKIP] ${name}: ${result.summary || "skipped"}`);
  } else {
    console.log(`[PASS] ${name} (${formatDuration(result.durationMs)})`);
  }

  return result;
}

export function makeSkippedCheck(id, name, reason) {
  const result = {
    id,
    name,
    status: "skip",
    durationMs: 0,
    summary: reason,
    details: []
  };
  console.log(`[SKIP] ${name}: ${reason}`);
  return result;
}

function statusTag(status) {
  if (status === "pass") return "PASS";
  if (status === "fail") return "FAIL";
  return "SKIP";
}

function statusBadge(status) {
  if (status === "pass") return "PASS";
  if (status === "fail") return "FAIL";
  return "SKIP";
}

function escapeMarkdownCell(text) {
  return String(text ?? "")
    .replaceAll("|", "\\|")
    .replace(/\r?\n/gu, " ")
    .trim();
}

export function formatTerminalSummary(title, results) {
  const passed = results.filter((item) => item.status === "pass").length;
  const failed = results.filter((item) => item.status === "fail");
  const skipped = results.filter((item) => item.status === "skip").length;
  const totalMs = results.reduce((sum, item) => sum + (item.durationMs ?? 0), 0);

  const lines = [
    "",
    `================ ${title} ================`,
    `Result: ${failed.length === 0 ? "PASS" : "FAIL"} (${passed} passed, ${failed.length} failed, ${skipped} skipped, ${formatDuration(totalMs)})`,
    ""
  ];

  for (const item of results) {
    const suffix = item.summary ? ` - ${item.summary}` : "";
    lines.push(
      `  [${statusTag(item.status)}] ${item.name} (${formatDuration(item.durationMs)})${suffix}`
    );
  }

  if (failed.length > 0) {
    lines.push("", "Failed check details:");
    for (const item of failed) {
      lines.push(`\n* ${item.name}:`);
      const detailLines =
        item.details.length > 0 ? item.details : item.summary ? [item.summary] : ["check failed"];
      for (const detail of detailLines) {
        lines.push(`    ${detail}`);
      }
    }
  }

  lines.push("============================================", "");
  return lines.join("\n");
}

export function formatGithubStepSummaryMarkdown(title, results) {
  const passed = results.filter((item) => item.status === "pass").length;
  const failed = results.filter((item) => item.status === "fail");
  const skipped = results.filter((item) => item.status === "skip").length;
  const totalMs = results.reduce((sum, item) => sum + (item.durationMs ?? 0), 0);

  const lines = [
    `## ${title}`,
    "",
    `**Overall:** ${failed.length === 0 ? "PASS" : "FAIL"} — ${passed} passed, ${failed.length} failed, ${skipped} skipped (${formatDuration(totalMs)})`,
    "",
    "| Check | Status | Duration | Notes |",
    "| --- | --- | ---: | --- |"
  ];

  for (const item of results) {
    lines.push(
      `| ${escapeMarkdownCell(item.name)} | ${statusBadge(item.status)} | ${formatDuration(item.durationMs)} | ${escapeMarkdownCell(item.summary)} |`
    );
  }

  if (failed.length > 0) {
    lines.push("", "### Failure Details", "");
    for (const item of failed) {
      lines.push(`#### ${item.name}`, "");
      const detailLines =
        item.details.length > 0 ? item.details : item.summary ? [item.summary] : ["check failed"];
      for (const detail of detailLines) {
        lines.push(`- \`${String(detail).replaceAll("`", "'")}\``);
      }
      lines.push("");
    }
  } else {
    lines.push("");
  }

  return `${lines.join("\n")}\n`;
}

export function reportCheckSummary(title, results, { writeStepSummary = true } = {}) {
  const terminalOutput = formatTerminalSummary(title, results);
  const hasFailures = results.some((item) => item.status === "fail");
  if (hasFailures) {
    console.error(terminalOutput);
  } else {
    console.log(terminalOutput);
  }

  const summaryPath = process.env.GITHUB_STEP_SUMMARY;
  if (writeStepSummary && summaryPath) {
    try {
      appendFileSync(summaryPath, formatGithubStepSummaryMarkdown(title, results), "utf8");
    } catch (error) {
      console.error(
        `Warning: could not write GITHUB_STEP_SUMMARY: ${error instanceof Error ? error.message : String(error)}`
      );
    }
  }
}
