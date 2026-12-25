#!/usr/bin/env node
// Pin the official Nix flake to one stable release and publish the bump.
//
// The flake installs the Linux `.deb` the tagged GitHub Release already
// publishes, so this script never builds Vibex. It records the version and the
// SHA-256 of both architecture payloads in `flake.nix`, commits the result on
// the default branch, and lets the workflow prove the package builds from
// those exact bytes before anything is pushed.
//
// Stable only: NixOS users pin the flake commit and read the version from it,
// so a prerelease would publish a package that claims to be a release while
// the release page still calls it a candidate.

import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import {
  createReadStream,
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  renameSync,
  rmSync,
  symlinkSync,
  writeFileSync
} from "node:fs";
import { createServer } from "node:http";
import { homedir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const DEFAULT_FLAKE = "flake.nix";
const ARCHITECTURES = {
  "x86_64-linux": "x86_64",
  "aarch64-linux": "aarch64"
};
const REPOSITORY = "vibex-ai/vibex";
const DEFAULT_BRANCH = "main";
const DEFAULT_FETCH_TIMEOUT_MS = 120_000;
const DEFAULT_COMMAND_TIMEOUT_MS = 120_000;
const DEFAULT_MAX_DOWNLOAD_BYTES = 1024 * 1024 * 1024;
// The bot identity that authors the bump and also has to be available to a
// rebase, which runs `git commit` internally without the env the commit below
// passes.
const BOT_NAME = "github-actions[bot]";
const BOT_EMAIL = "41898282+github-actions[bot]@users.noreply.github.com";

function identity() {
  return {
    name: process.env.NIX_GIT_NAME || BOT_NAME,
    email: process.env.NIX_GIT_EMAIL || BOT_EMAIL
  };
}

// `git commit` needs an author and committer; a CI runner has neither. Passing
// them as `-c` flags covers the commands that create objects internally
// (rebase), while the commit below also passes them through the environment.
function gitIdentityArgs() {
  const { name, email } = identity();
  return ["-c", `user.name=${name}`, "-c", `user.email=${email}`];
}

function fail(message) {
  throw new Error(message);
}

let atomicWriteCounter = 0;

function writeFileAtomically(targetPath, content) {
  const dir = dirname(targetPath);
  const base = basename(targetPath);
  mkdirSync(dir, { recursive: true });
  const writeOptions =
    typeof content === "string" ? { encoding: "utf8", flag: "wx" } : { flag: "wx" };
  let tempPath = "";
  for (let attempt = 0; attempt < 64; attempt += 1) {
    const seq = atomicWriteCounter++;
    const candidate = join(dir, `.${base}.tmp.${process.pid}.${Date.now()}.${seq}`);
    try {
      writeFileSync(candidate, content, writeOptions);
      tempPath = candidate;
      break;
    } catch (error) {
      if (error && typeof error === "object" && error.code === "EEXIST") {
        continue;
      }
      rmSync(candidate, { force: true });
      throw error;
    }
  }
  if (!tempPath) {
    fail(`could not allocate unique temporary file for ${targetPath}`);
  }
  try {
    renameSync(tempPath, targetPath);
  } catch (error) {
    rmSync(tempPath, { force: true });
    throw error;
  }
}

function parseArguments(argv) {
  const values = {
    version: "",
    channel: "stable",
    archiveDir: "",
    flake: DEFAULT_FLAKE,
    sourceFlake: "",
    targetRepoDir: "",
    repository: "",
    branch: DEFAULT_BRANCH,
    dryRun: false,
    skipPush: false,
    selfTest: false
  };
  for (let index = 0; index < argv.length; index += 1) {
    const flag = argv[index];
    switch (flag) {
      case "--version": values.version = argv[++index] ?? ""; break;
      case "--channel": values.channel = (argv[++index] ?? "").toLowerCase(); break;
      case "--archive-dir": values.archiveDir = argv[++index] ?? ""; break;
      case "--flake": values.flake = argv[++index] ?? ""; break;
      case "--source-flake": values.sourceFlake = argv[++index] ?? ""; break;
      case "--target-repo-dir": values.targetRepoDir = argv[++index] ?? ""; break;
      case "--repository": values.repository = argv[++index] ?? ""; break;
      case "--branch": values.branch = argv[++index] ?? ""; break;
      case "--dry-run": values.dryRun = true; break;
      case "--skip-push": values.skipPush = true; break;
      case "--self-test": values.selfTest = true; break;
      case "--help": values.help = true; break;
      default: fail(`unexpected argument ${flag}`);
    }
  }
  if (!["stable", "nightly"].includes(values.channel)) {
    fail(`unsupported --channel '${values.channel}' (expected stable or nightly)`);
  }
  if (!values.repository) {
    values.repository = values.channel === "nightly" ? "vibex-ai/vibex-nightly" : REPOSITORY;
  }
  if (!values.help && !values.selfTest && !values.version) fail("--version is required");
  return values;
}

// SemVer "MAJOR.MINOR.PATCH" with no prerelease or build suffix.
function assertStable(version) {
  if (!/^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/u.test(version)) {
    fail(`refusing to pin the Nix flake to a non-stable version: ${version}`);
  }
}

function assertNightly(version) {
  if (!/^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)-nightly\.[1-9]\d?\.\d{8}$/u.test(version)) {
    fail(`refusing to pin the Nightly Nix flake to an invalid nightly version: ${version}`);
  }
}

export async function sha256SriFile(file) {
  const hash = createHash("sha256");
  let bytes = 0;
  for await (const chunk of createReadStream(file)) {
    bytes += chunk.byteLength;
    hash.update(chunk);
  }
  if (bytes === 0) fail(`${file} is empty`);
  return `sha256-${hash.digest("base64")}`;
}

function releaseAsset(version, arch) {
  return `vibex-${version}-linux-${arch}-deb.deb`;
}

function toBufferChunk(chunk) {
  if (Buffer.isBuffer(chunk)) return chunk;
  if (typeof chunk === "string") return Buffer.from(chunk);
  if (ArrayBuffer.isView(chunk)) {
    return Buffer.from(chunk.buffer, chunk.byteOffset, chunk.byteLength);
  }
  return Buffer.from(chunk);
}

async function assertNoHttpsDowngrade(requestUrl, response) {
  const reqUrl = String(requestUrl);
  const resUrl = typeof response?.url === "string" ? response.url : "";
  if (
    reqUrl.toLowerCase().startsWith("https://") &&
    resUrl &&
    !resUrl.toLowerCase().startsWith("https://")
  ) {
    await response.body?.cancel?.().catch(() => {});
    fail(`${requestUrl} redirected to non-HTTPS URL: ${resUrl}`);
  }
}

export async function sha256Url(
  url,
  {
    timeoutMs = DEFAULT_FETCH_TIMEOUT_MS,
    fetchImpl = fetch,
    maxBytes = DEFAULT_MAX_DOWNLOAD_BYTES
  } = {}
) {
  if (!Number.isSafeInteger(maxBytes) || maxBytes < 1) {
    fail(`invalid maxBytes ceiling: ${maxBytes}`);
  }
  const response = await fetchImpl(url, {
    redirect: "follow",
    signal: AbortSignal.timeout(timeoutMs)
  });
  await assertNoHttpsDowngrade(url, response);
  if (!response.ok) {
    await response.body?.cancel?.().catch(() => {});
    fail(`cannot download ${url}: ${response.status} ${response.statusText}`);
  }
  const contentLengthHeader = response.headers?.get?.("content-length");
  const contentEncoding = response.headers?.get?.("content-encoding")?.trim().toLowerCase() ?? "";
  let expectedBytes = null;
  if (contentLengthHeader !== null && contentLengthHeader !== undefined && contentLengthHeader !== "") {
    const trimmed = contentLengthHeader.trim();
    if (!/^\d+$/u.test(trimmed)) {
      await response.body?.cancel?.().catch(() => {});
      fail(`${url} sent an invalid Content-Length header: ${contentLengthHeader}`);
    }
    expectedBytes = Number.parseInt(trimmed, 10);
    if (!Number.isSafeInteger(expectedBytes)) {
      await response.body?.cancel?.().catch(() => {});
      fail(`${url} sent an out-of-range Content-Length header: ${contentLengthHeader}`);
    }
    if (expectedBytes > maxBytes) {
      await response.body?.cancel?.().catch(() => {});
      fail(`${url} Content-Length ${expectedBytes} exceeds maximum allowed ${maxBytes} bytes`);
    }
  }

  const hash = createHash("sha256");
  let bytes = 0;
  if (response.body) {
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
            fail(`${url} body exceeded maximum allowed ${maxBytes} bytes`);
          }
          hash.update(data);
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
        hash.update(data);
      }
      if (exceeded) {
        await response.body.cancel?.().catch(() => {});
        fail(`${url} body exceeded maximum allowed ${maxBytes} bytes`);
      }
    }
  } else {
    const buffer = Buffer.from(await response.arrayBuffer());
    bytes = buffer.byteLength;
    if (bytes > maxBytes) {
      fail(`${url} body exceeded maximum allowed ${maxBytes} bytes`);
    }
    hash.update(buffer);
  }

  if (bytes === 0) fail(`${url} answered with an empty body`);
  if (
    expectedBytes !== null &&
    (!contentEncoding || contentEncoding === "identity") &&
    bytes !== expectedBytes
  ) {
    fail(`${url} truncated body: expected ${expectedBytes} bytes, received ${bytes}`);
  }
  return { sha256: `sha256-${hash.digest("base64")}`, bytes };
}

function run(command, args, options = {}) {
  return execFileSync(command, args, {
    encoding: "utf8",
    stdio: "pipe",
    timeout: DEFAULT_COMMAND_TIMEOUT_MS,
    ...options
  }).trim();
}

// The flake keeps the version in one `let` binding whose comment names this
// script. Rewriting the first bare `version = "x.y.z";` leaves the rest of the
// declaration untouched, including the comment above it.
function withVersion(source, version) {
  const pattern = /^\s*version = "[^"]*";$/mu;
  if (!pattern.test(source)) fail("flake.nix has no `version = \"...\";` line");
  return source.replace(pattern, (line) => line.replace(/"[^"]*"/u, `"${version}"`));
}

function withReleaseRepository(source, repository) {
  if (repository === REPOSITORY) return source;
  return source
    .replaceAll(
      `https://github.com/${REPOSITORY}/releases/`,
      `https://github.com/${repository}/releases/`
    )
    .replaceAll(
      `downloadPage = "https://github.com/${REPOSITORY}/releases";`,
      `downloadPage = "https://github.com/${repository}/releases";`
    );
}

// One `debHashes` entry per platform. The attribute name is matched literally
// and anchored at the start of a line, so a `x86_64-linux` hash can never land
// in the `aarch64-linux` entry, and an architecture missing from the table
// fails instead of silently reusing another payload.
function withHash(source, system, hash) {
  const prefix = `${system} = "`;
  const lines = source.split("\n");
  const index = lines.findIndex((line) => line.trimStart().startsWith(prefix));
  if (index < 0) fail(`flake.nix has no ${system} entry in debHashes`);
  const line = lines[index];
  const start = line.indexOf(prefix) + prefix.length;
  const end = line.indexOf('"', start);
  if (end < 0) fail(`the ${system} entry in debHashes is unterminated`);
  lines[index] = `${line.slice(0, start)}${hash}${line.slice(end)}`;
  return lines.join("\n");
}

function pinnedVersion(source) {
  const match = /^\s*version = "([^"]+)";$/mu.exec(source);
  return match ? match[1] : null;
}

// A release can take tens of minutes, and another merge can land on the branch
// while the flake is being verified. The push is therefore retried once on top
// of the newest branch tip instead of failing a job that has already proven the
// package builds. The rebase only runs on a clean worktree: replaying someone
// else's uncommitted work is never the right recovery.
function push(branch, version, repoDir) {
  const attempt = () => run("git", ["push", "origin", `HEAD:${branch}`], { cwd: repoDir });
  try {
    attempt();
  } catch (error) {
    const subject = error instanceof Error ? error.message : String(error);
    // Only tracked changes block the recovery: a rebase refuses to overwrite
    // local modifications to tracked files, while a stray untracked file (a
    // local `result` symlink, an editor backup) is not something the rebase
    // would touch.
    const status = run("git", ["status", "--porcelain", "--untracked-files=no"], { cwd: repoDir });
    if (status !== "") fail(`push rejected and the worktree is not clean: ${subject}`);
    run("git", ["fetch", "origin", branch], { cwd: repoDir });
    run("git", [...gitIdentityArgs(), "rebase", `origin/${branch}`], { cwd: repoDir });
    attempt();
  }
  console.log(`pushed the ${version} flake bump to ${branch}`);
}

async function runSelfTest() {
  const chunks = [
    Buffer.from("vibex-nix-chunk-1-"),
    Buffer.from("streaming-payload-"),
    Buffer.from("chunk-3\n")
  ];
  const fullPayload = Buffer.concat(chunks);
  const expectedSri = `sha256-${createHash("sha256").update(fullPayload).digest("base64")}`;

  const server = createServer((req, res) => {
    if (req.url === "/stream-chunked") {
      res.writeHead(200, { "Content-Type": "application/octet-stream" });
      let index = 0;
      const sendNext = () => {
        if (index < chunks.length) {
          res.write(chunks[index++]);
          setImmediate(sendNext);
        } else {
          res.end();
        }
      };
      sendNext();
      return;
    }
    if (req.url === "/stream-length") {
      res.writeHead(200, {
        "Content-Type": "application/octet-stream",
        "Content-Length": String(fullPayload.byteLength)
      });
      res.write(chunks[0]);
      setImmediate(() => {
        res.write(chunks[1]);
        setImmediate(() => res.end(chunks[2]));
      });
      return;
    }
    if (req.url === "/empty") {
      res.writeHead(200, { "Content-Length": "0" });
      res.end();
      return;
    }
    if (req.url === "/slow-headers") {
      return;
    }
    if (req.url === "/slow-body") {
      res.writeHead(200, { "Content-Type": "application/octet-stream" });
      res.write(chunks[0]);
      return;
    }
    if (req.url === "/truncated") {
      res.writeHead(200, {
        "Content-Type": "application/octet-stream",
        "Content-Length": "100"
      });
      res.write("short-body", () => res.socket?.destroy());
      return;
    }
    res.writeHead(404);
    res.end();
  });

  await new Promise((resolveListen) => server.listen(0, "127.0.0.1", resolveListen));
  const { port } = server.address();
  const baseUrl = `http://127.0.0.1:${port}`;
  try {
    const chunked = await sha256Url(`${baseUrl}/stream-chunked`, { timeoutMs: 5_000 });
    assert.equal(chunked.sha256, expectedSri);
    assert.equal(chunked.bytes, fullPayload.byteLength);

    const exact = await sha256Url(`${baseUrl}/stream-length`, { timeoutMs: 5_000 });
    assert.equal(exact.sha256, expectedSri);
    assert.equal(exact.bytes, fullPayload.byteLength);

    await assert.rejects(
      () => sha256Url(`${baseUrl}/empty`, { timeoutMs: 5_000 }),
      /answered with an empty body/u
    );

    await assert.rejects(
      () => sha256Url(`${baseUrl}/slow-headers`, { timeoutMs: 80 }),
      (error) => error?.name === "TimeoutError" || error?.name === "AbortError"
    );

    await assert.rejects(
      () => sha256Url(`${baseUrl}/slow-body`, { timeoutMs: 80 }),
      (error) => error?.name === "TimeoutError" || error?.name === "AbortError"
    );

    await assert.rejects(() => sha256Url(`${baseUrl}/truncated`, { timeoutMs: 5_000 }));

    // Verify explicit Content-Length mismatch detection even when a stream closes cleanly.
    await assert.rejects(
      () =>
        sha256Url("https://example.invalid/asset.deb", {
          timeoutMs: 5_000,
          fetchImpl: async () =>
            new Response(
              new ReadableStream({
                start(controller) {
                  controller.enqueue(new TextEncoder().encode("0123456789"));
                  controller.close();
                }
              }),
              { status: 200, headers: { "content-length": "100" } }
            )
        }),
      /truncated body: expected 100 bytes, received 10/u
    );

    // Verify fallback to arrayBuffer() when response.body is null.
    const fallback = await sha256Url("https://example.invalid/fallback.deb", {
      timeoutMs: 5_000,
      fetchImpl: async () => ({
        ok: true,
        status: 200,
        statusText: "OK",
        headers: new Headers({ "content-length": String(fullPayload.byteLength) }),
        body: null,
        arrayBuffer: async () => fullPayload
      })
    });
    assert.equal(fallback.sha256, expectedSri);
    assert.equal(fallback.bytes, fullPayload.byteLength);

    // Verify compressed Content-Encoding does not falsely trip Content-Length mismatch.
    const decoded = await sha256Url("https://example.invalid/asset", {
      timeoutMs: 5_000,
      fetchImpl: async () =>
        new Response(fullPayload, {
          status: 200,
          headers: { "content-encoding": "gzip", "content-length": "10" }
        })
    });
    assert.equal(decoded.sha256, expectedSri);
    assert.equal(decoded.bytes, fullPayload.byteLength);

    // Verify maxBytes Content-Length pre-check rejects and cancels response.body.
    let clCancelled = false;
    await assert.rejects(
      () =>
        sha256Url("https://example.invalid/too-large.deb", {
          timeoutMs: 5_000,
          maxBytes: 16,
          fetchImpl: async () =>
            new Response(
              new ReadableStream({
                cancel() {
                  clCancelled = true;
                }
              }),
              { status: 200, headers: { "content-length": "32" } }
            )
        }),
      /Content-Length 32 exceeds maximum allowed 16 bytes/u
    );
    assert.equal(clCancelled, true, "oversized Content-Length must cancel response.body");

    // Verify chunked streaming overflow rejects and cancels response.body immediately.
    let streamCancelled = false;
    let pullCount = 0;
    await assert.rejects(
      () =>
        sha256Url("https://example.invalid/stream-overflow.deb", {
          timeoutMs: 5_000,
          maxBytes: 12,
          fetchImpl: async () =>
            new Response(
              new ReadableStream({
                pull(controller) {
                  pullCount += 1;
                  controller.enqueue(new Uint8Array(8).fill(0x61));
                },
                cancel() {
                  streamCancelled = true;
                }
              }),
              { status: 200 }
            )
        }),
      /exceeded maximum allowed 12 bytes/u
    );
    assert.equal(streamCancelled, true, "streaming overflow must cancel response.body");
    assert.ok(pullCount <= 3, `expected early stream cancellation, got ${pullCount} pulls`);

    // Verify fallback !response.body enforces maxBytes.
    await assert.rejects(
      () =>
        sha256Url("https://example.invalid/fallback-overflow.deb", {
          timeoutMs: 5_000,
          maxBytes: 4,
          fetchImpl: async () => ({
            ok: true,
            status: 200,
            statusText: "OK",
            headers: new Headers(),
            body: null,
            arrayBuffer: async () => fullPayload
          })
        }),
      /exceeded maximum allowed 4 bytes/u
    );

    // Verify HTTPS -> HTTP redirect downgrade rejection cancels response.body.
    let downgradeCancelled = false;
    await assert.rejects(
      () =>
        sha256Url("https://example.invalid/asset.deb", {
          timeoutMs: 5_000,
          fetchImpl: async () => ({
            ok: true,
            status: 200,
            statusText: "OK",
            url: "http://example.invalid/asset.deb",
            headers: new Headers(),
            body: new ReadableStream({
              cancel() {
                downgradeCancelled = true;
              }
            })
          })
        }),
      /non-HTTPS URL/u
    );
    assert.equal(downgradeCancelled, true, "HTTPS downgrade must cancel response.body");
  } finally {
    server.closeAllConnections?.();
    await new Promise((resolveClose) => server.close(resolveClose));
  }

  // Verify atomic file writes replace symlinks without traversing them and leave no temp files on failure.
  const tmpBase = process.env.TMPDIR?.trim() || join(homedir(), "tmp");
  mkdirSync(tmpBase, { recursive: true });
  const tmpDir = mkdtempSync(join(tmpBase, "vibex-nix-selftest-"));
  try {
    const flakeTarget = join(tmpDir, "flake.nix");
    writeFileAtomically(flakeTarget, 'version = "1.0.0";\n');
    assert.equal(readFileSync(flakeTarget, "utf8"), 'version = "1.0.0";\n');

    const lockTarget = join(tmpDir, "flake.lock");
    writeFileAtomically(lockTarget, Buffer.from('{"version":7}\n'));
    assert.equal(readFileSync(lockTarget, "utf8"), '{"version":7}\n');

    if (process.platform !== "win32") {
      const victim = join(tmpDir, "victim.txt");
      writeFileSync(victim, "untouched", "utf8");
      const linkPath = join(tmpDir, "linked-flake.nix");
      symlinkSync(victim, linkPath);
      writeFileAtomically(linkPath, 'version = "2.0.0";\n');
      assert.equal(readFileSync(victim, "utf8"), "untouched");
      assert.equal(lstatSync(linkPath).isSymbolicLink(), false);
      assert.equal(readFileSync(linkPath, "utf8"), 'version = "2.0.0";\n');
    }

    const dirTarget = join(tmpDir, "blocked-dir");
    mkdirSync(dirTarget);
    assert.throws(() => writeFileAtomically(dirTarget, "blocked"));
    assert.deepEqual(
      readdirSync(tmpDir).filter((name) => name.includes(".tmp.")),
      []
    );
  } finally {
    rmSync(tmpDir, { recursive: true, force: true });
  }

  // Verify subprocess runner enforces timeouts.
  assert.throws(
    () => run(process.execPath, ["-e", "setTimeout(() => {}, 5_000)"], { timeout: 100 }),
    (error) => error?.code === "ETIMEDOUT"
  );

  console.log("publish-nix self-test passed");
}

async function main() {
  const args = parseArguments(process.argv.slice(2));
  if (args.help) {
    console.log(`Usage: node scripts/publish-nix.mjs --version <version> [options]

  --version <version>        release to pin (required)
  --channel <stable|nightly> release channel (default: stable)
  --archive-dir <dir>        use local .deb files instead of downloading them
  --flake <path>             flake to rewrite (default: ${DEFAULT_FLAKE})
  --source-flake <path>      optional template flake to seed from before rewriting
  --target-repo-dir <dir>    git repo root to commit/push in (default: repo root)
  --repository <owner/repo>  release source (default: ${REPOSITORY} or vibex-ai/vibex-nightly)
  --branch <name>            branch to commit the bump on (default: ${DEFAULT_BRANCH})
  --dry-run                  rewrite and verify, print the result, publish nothing
  --skip-push                rewrite and verify without committing or pushing
  --self-test                run unit tests and exit`);
    return;
  }
  if (args.selfTest) {
    await runSelfTest();
    return;
  }

  const version = args.version;
  if (args.channel === "nightly") {
    assertNightly(version);
  } else {
    assertStable(version);
  }

  const repoDir = args.targetRepoDir ? resolve(ROOT, args.targetRepoDir) : ROOT;
  const hashes = {};
  for (const [system, arch] of Object.entries(ARCHITECTURES)) {
    const name = releaseAsset(version, arch);
    if (args.archiveDir) {
      const local = join(resolve(args.archiveDir), name);
      if (!existsSync(local)) fail(`missing local archive ${local}`);
      hashes[system] = await sha256SriFile(local);
    } else {
      const url = `https://github.com/${args.repository}/releases/download/v${version}/${name}`;
      const { sha256: digest, bytes } = await sha256Url(url);
      console.log(`hashed ${name} (${bytes} bytes)`);
      hashes[system] = digest;
    }
  }

  const flakePath = resolve(repoDir, args.flake);
  const templatePath = args.sourceFlake ? resolve(ROOT, args.sourceFlake) : flakePath;
  let source = readFileSync(templatePath, "utf8");
  source = withReleaseRepository(source, args.repository);
  source = withVersion(source, version);
  for (const [system, hash] of Object.entries(hashes)) {
    source = withHash(source, system, hash);
  }
  writeFileAtomically(flakePath, source);
  console.log(`rewrote ${args.flake} for ${version}`);

  const filesToStage = [args.flake];
  if (args.sourceFlake) {
    const sourceLock = join(dirname(templatePath), "flake.lock");
    const targetLock = join(dirname(flakePath), "flake.lock");
    if (existsSync(sourceLock) && !existsSync(targetLock)) {
      writeFileAtomically(targetLock, readFileSync(sourceLock));
    }
    if (existsSync(targetLock)) {
      filesToStage.push("flake.lock");
    }
  }

  // Read the file back instead of trusting the replacements: a formatting
  // change in the template must fail here rather than publish a flake that
  // still names the previous release.
  const written = readFileSync(flakePath, "utf8");
  if (pinnedVersion(written) !== version) {
    fail(`flake.nix reports ${pinnedVersion(written)} instead of ${version}`);
  }
  for (const [system, hash] of Object.entries(hashes)) {
    if (!written.includes(`${system} = "${hash}";`)) {
      fail(`flake.nix has no ${system} payload hash`);
    }
  }

  if (args.dryRun || args.skipPush) {
    console.log(args.dryRun ? "dry run: not publishing" : "skip-push: not publishing");
    return;
  }

  // Explicit paths only so nothing else in the worktree can ride along.
  run("git", ["add", ...filesToStage], { cwd: repoDir });
  // A replayed workflow rewrites the same bytes a completed run already
  // committed. `git commit` would then abort with "nothing to commit" and
  // turn a successful replay into a failure, so an empty staged diff means
  // the flake is already pinned and the push has nothing left to do.
  if (run("git", ["diff", "--cached", "--name-only"], { cwd: repoDir }) === "") {
    console.log(`${args.flake} already pins ${version}; nothing to publish`);
    return;
  }
  const { name, email } = identity();
  run("git", ["commit", "-m", `chore(nix): pin the flake to ${version}`], {
    cwd: repoDir,
    env: {
      ...process.env,
      GIT_AUTHOR_NAME: name,
      GIT_AUTHOR_EMAIL: email,
      GIT_COMMITTER_NAME: name,
      GIT_COMMITTER_EMAIL: email
    }
  });
  push(args.branch, version, repoDir);
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  main().catch((error) => {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  });
}
