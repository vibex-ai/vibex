#!/usr/bin/env node
// Rewrite the AUR `vibex-bin` PKGBUILD for one stable release and publish it.
//
// The package installs the reviewed Linux .deb that the tagged GitHub Release
// already publishes, so this script never builds Vibex: it pins the version,
// records the checksums of both architecture payloads, regenerates .SRCINFO,
// and pushes the result to the AUR git remote.
//
// Stable only. AUR carries exactly one version per package, so publishing a
// release candidate would downgrade every Arch user; the prerelease guard and
// the "never move backwards" comparison below both refuse that.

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
const DEFAULT_PACKAGE = "vibex-bin";
const NIGHTLY_PACKAGE = "vibex-nightly-bin";
const DEFAULT_PKGBUILD = "packaging/aur/vibex-bin/PKGBUILD";
const NIGHTLY_PKGBUILD = "packaging/aur/vibex-nightly-bin/PKGBUILD";
const ARCHITECTURES = ["x86_64", "aarch64"];
const AUR_RPC = "https://aur.archlinux.org/rpc/v5/info";
const AUR_PLAIN_PKGBUILD = "https://aur.archlinux.org/cgit/aur.git/plain/PKGBUILD";
const DEFAULT_REPOSITORY = "vibex-ai/vibex";
const NIGHTLY_REPOSITORY = "vibex-ai/vibex-nightly";
const LICENSE_REPOSITORY = "vibex-ai/vibex";
const DEFAULT_FETCH_TIMEOUT_MS = 120_000;
const DEFAULT_COMMAND_TIMEOUT_MS = 120_000;
const DEFAULT_MAX_DOWNLOAD_BYTES = 1024 * 1024 * 1024;
const DEFAULT_MAX_AUR_RPC_BYTES = 4 * 1024 * 1024;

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

function stagingTmpBase() {
  const tmpBase = process.env.TMPDIR?.trim() || join(homedir(), "tmp");
  mkdirSync(tmpBase, { recursive: true });
  return tmpBase;
}

function parseArguments(argv) {
  const values = {
    version: "",
    channel: "stable",
    packageName: "",
    repository: "",
    licenseRef: "",
    archiveDir: "",
    pkgbuild: "",
    dryRun: false,
    skipPush: false,
    selfTest: false
  };
  for (let index = 0; index < argv.length; index += 1) {
    const flag = argv[index];
    switch (flag) {
      case "--version": values.version = argv[++index] ?? ""; break;
      case "--channel": values.channel = (argv[++index] ?? "").toLowerCase(); break;
      case "--package": values.packageName = argv[++index] ?? ""; break;
      case "--repository": values.repository = argv[++index] ?? ""; break;
      case "--license-ref": values.licenseRef = argv[++index] ?? ""; break;
      case "--archive-dir": values.archiveDir = argv[++index] ?? ""; break;
      case "--pkgbuild": values.pkgbuild = argv[++index] ?? ""; break;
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
  if (!values.packageName) {
    values.packageName = values.channel === "nightly" ? NIGHTLY_PACKAGE : DEFAULT_PACKAGE;
  }
  if (!values.repository) {
    values.repository = values.channel === "nightly" ? NIGHTLY_REPOSITORY : DEFAULT_REPOSITORY;
  }
  if (!values.pkgbuild) {
    values.pkgbuild = values.channel === "nightly" ? NIGHTLY_PKGBUILD : DEFAULT_PKGBUILD;
  }
  if (!values.help && !values.selfTest && !values.version) fail("--version is required");
  return values;
}

// SemVer "MAJOR.MINOR.PATCH" with no prerelease or build suffix. AUR must only
// ever receive a stable release on the stable channel, so anything else is
// rejected outright.
function assertStable(version) {
  if (!/^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/u.test(version)) {
    fail(`refusing to publish a non-stable version to the AUR: ${version}`);
  }
}

function assertNightly(version) {
  if (!/^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)-nightly\.[1-9]\d?\.\d{8}$/u.test(version)) {
    fail(`refusing to publish an invalid nightly version to the AUR: ${version}`);
  }
}

function aurPackageVersion(version, channel) {
  return channel === "nightly" ? version.replace(/-/gu, ".") : version;
}

function compareVersions(left, right) {
  // Strip AUR `-pkgrel` suffix before comparing dotted pkgver components.
  const normalize = (value) => value.split("-")[0].split(".");
  const a = normalize(left);
  const b = normalize(right);
  for (let index = 0; index < Math.max(a.length, b.length); index += 1) {
    const leftPart = a[index] ?? "0";
    const rightPart = b[index] ?? "0";
    const leftNum = /^\d+$/u.test(leftPart) ? Number.parseInt(leftPart, 10) : null;
    const rightNum = /^\d+$/u.test(rightPart) ? Number.parseInt(rightPart, 10) : null;
    if (leftNum !== null && rightNum !== null) {
      if (leftNum !== rightNum) return Math.sign(leftNum - rightNum);
    } else if (leftPart !== rightPart) {
      return leftPart.localeCompare(rightPart);
    }
  }
  return 0;
}

export function parsePkgrel(publishedVersion) {
  const dash = typeof publishedVersion === "string" ? publishedVersion.lastIndexOf("-") : -1;
  if (dash < 0) return 1;
  const raw = publishedVersion.slice(dash + 1).trim();
  if (!/^[1-9]\d*$/u.test(raw)) return 1;
  const parsed = Number.parseInt(raw, 10);
  return Number.isSafeInteger(parsed) && parsed >= 1 ? parsed : 1;
}

function readChecksumArray(source, name) {
  const opener = `${name}=(`;
  const start = source.indexOf(opener);
  if (start < 0) return null;
  const end = source.indexOf("\n)", start);
  if (end < 0) return null;
  const block = source.slice(start + opener.length, end);
  const values = [];
  for (const match of block.matchAll(/'([^']+)'/gu)) {
    values.push(match[1]);
  }
  return values;
}

export function pkgbuildMatchesChecksums(pkgbuildSource, archives, licenseSha) {
  if (typeof pkgbuildSource !== "string" || pkgbuildSource.length === 0) return false;
  for (const arch of ARCHITECTURES) {
    const actual = readChecksumArray(pkgbuildSource, `sha256sums_${arch}`);
    if (!actual || actual.length !== 2) return false;
    if (actual[0] !== archives[arch]?.sha256 || actual[1] !== licenseSha) {
      return false;
    }
  }
  return true;
}

export async function sha256File(file) {
  const hash = createHash("sha256");
  let bytes = 0;
  for await (const chunk of createReadStream(file)) {
    bytes += chunk.byteLength;
    hash.update(chunk);
  }
  if (bytes === 0) fail(`${file} is empty`);
  return hash.digest("hex");
}

// `name=(\n  'value'\n  'value'\n)` — the PKGBUILD keeps one checksum array per
// architecture so an aarch64 install verifies the same payload an x86_64 one
// does instead of inheriting `SKIP`.
function replaceArray(source, name, values) {
  const opener = `${name}=(`;
  const start = source.indexOf(opener);
  if (start < 0) fail(`the PKGBUILD has no ${name} array`);
  const end = source.indexOf("\n)", start);
  if (end < 0) fail(`the ${name} array is unterminated`);
  const body = values.map((value) => `  '${value}'`).join("\n");
  return `${source.slice(0, start)}${opener}\n${body}${source.slice(end)}`;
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

async function parseContentLength(url, response, maxBytes) {
  const contentLengthHeader = response.headers?.get?.("content-length");
  if (contentLengthHeader === null || contentLengthHeader === undefined || contentLengthHeader === "") {
    return null;
  }
  const trimmed = contentLengthHeader.trim();
  if (!/^\d+$/u.test(trimmed)) {
    await response.body?.cancel?.().catch(() => {});
    fail(`${url} sent an invalid Content-Length header: ${contentLengthHeader}`);
  }
  const expectedBytes = Number.parseInt(trimmed, 10);
  if (!Number.isSafeInteger(expectedBytes)) {
    await response.body?.cancel?.().catch(() => {});
    fail(`${url} sent an out-of-range Content-Length header: ${contentLengthHeader}`);
  }
  if (expectedBytes > maxBytes) {
    await response.body?.cancel?.().catch(() => {});
    fail(`${url} Content-Length ${expectedBytes} exceeds maximum allowed ${maxBytes} bytes`);
  }
  return expectedBytes;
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
  const contentEncoding = response.headers?.get?.("content-encoding")?.trim().toLowerCase() ?? "";
  const expectedBytes = await parseContentLength(url, response, maxBytes);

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
  return { sha256: hash.digest("hex"), bytes };
}

export async function currentAurVersion(
  packageName,
  {
    timeoutMs = DEFAULT_FETCH_TIMEOUT_MS,
    fetchImpl = fetch,
    maxBytes = DEFAULT_MAX_AUR_RPC_BYTES
  } = {}
) {
  if (!Number.isSafeInteger(maxBytes) || maxBytes < 1) {
    fail(`invalid maxBytes ceiling: ${maxBytes}`);
  }
  const url = `${AUR_RPC}?arg[]=${encodeURIComponent(packageName)}`;
  const response = await fetchImpl(url, {
    signal: AbortSignal.timeout(timeoutMs)
  });
  await assertNoHttpsDowngrade(url, response);
  if (!response.ok) {
    await response.body?.cancel?.().catch(() => {});
    fail(`AUR RPC answered ${response.status}`);
  }
  await parseContentLength(url, response, maxBytes);

  let payload;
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
            fail(`AUR RPC response exceeded maximum allowed ${maxBytes} bytes`);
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
        fail(`AUR RPC response exceeded maximum allowed ${maxBytes} bytes`);
      }
    }
    payload = JSON.parse(Buffer.concat(chunks, bytes).toString("utf8"));
  } else if (typeof response.arrayBuffer === "function") {
    const buffer = Buffer.from(await response.arrayBuffer());
    if (buffer.byteLength > maxBytes) {
      fail(`AUR RPC response exceeded maximum allowed ${maxBytes} bytes`);
    }
    payload = JSON.parse(buffer.toString("utf8"));
  } else if (typeof response.text === "function") {
    const text = await response.text();
    if (Buffer.byteLength(text, "utf8") > maxBytes) {
      fail(`AUR RPC response exceeded maximum allowed ${maxBytes} bytes`);
    }
    payload = JSON.parse(text);
  } else {
    payload = await response.json();
  }

  const result = payload?.results?.[0];
  return result?.Version ?? null;
}

export async function currentAurPkgbuild(
  packageName,
  {
    timeoutMs = DEFAULT_FETCH_TIMEOUT_MS,
    fetchImpl = fetch,
    maxBytes = DEFAULT_MAX_AUR_RPC_BYTES
  } = {}
) {
  if (!Number.isSafeInteger(maxBytes) || maxBytes < 1) {
    fail(`invalid maxBytes ceiling: ${maxBytes}`);
  }
  const url = `${AUR_PLAIN_PKGBUILD}?h=${encodeURIComponent(packageName)}`;
  const response = await fetchImpl(url, {
    signal: AbortSignal.timeout(timeoutMs)
  });
  await assertNoHttpsDowngrade(url, response);
  if (response.status === 404) {
    await response.body?.cancel?.().catch(() => {});
    return null;
  }
  if (!response.ok) {
    await response.body?.cancel?.().catch(() => {});
    fail(`AUR PKGBUILD request answered ${response.status}`);
  }
  await parseContentLength(url, response, maxBytes);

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
            fail(`AUR PKGBUILD response exceeded maximum allowed ${maxBytes} bytes`);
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
        fail(`AUR PKGBUILD response exceeded maximum allowed ${maxBytes} bytes`);
      }
    }
    return Buffer.concat(chunks, bytes).toString("utf8");
  }
  if (typeof response.arrayBuffer === "function") {
    const buffer = Buffer.from(await response.arrayBuffer());
    if (buffer.byteLength > maxBytes) {
      fail(`AUR PKGBUILD response exceeded maximum allowed ${maxBytes} bytes`);
    }
    return buffer.toString("utf8");
  }
  const text = await response.text();
  if (Buffer.byteLength(text, "utf8") > maxBytes) {
    fail(`AUR PKGBUILD response exceeded maximum allowed ${maxBytes} bytes`);
  }
  return text;
}

function run(command, args, options = {}) {
  return execFileSync(command, args, {
    encoding: "utf8",
    stdio: "pipe",
    timeout: DEFAULT_COMMAND_TIMEOUT_MS,
    ...options
  }).trim();
}

function packageVersionFromSrcinfo(srcinfo) {
  const match = /^\tpkgver = (.+)$/mu.exec(srcinfo);
  return match ? match[1].trim() : null;
}

// `makepkg` refuses to run as root before it even looks at `--printsrcinfo`
// (its EUID guard precedes the mode dispatch), and a container job starts as
// root. Re-entering as an unprivileged user keeps the invocation identical on a
// developer machine, where the guard never fires.
function runMakepkg(args, cwd) {
  if (typeof process.getuid === "function" && process.getuid() === 0) {
    const user = process.env.PKG_BUILDER_USER || "builder";
    return run("runuser", ["-u", user, "--", "makepkg", ...args], { cwd });
  }
  return run("makepkg", args, { cwd });
}

async function runSelfTest() {
  const chunks = [
    Buffer.from("vibex-aur-chunk-1-"),
    Buffer.from("streaming-payload-"),
    Buffer.from("chunk-3\n")
  ];
  const fullPayload = Buffer.concat(chunks);
  const expectedSha = createHash("sha256").update(fullPayload).digest("hex");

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
    assert.equal(chunked.sha256, expectedSha);
    assert.equal(chunked.bytes, fullPayload.byteLength);

    const exact = await sha256Url(`${baseUrl}/stream-length`, { timeoutMs: 5_000 });
    assert.equal(exact.sha256, expectedSha);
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
    assert.equal(fallback.sha256, expectedSha);
    assert.equal(fallback.bytes, fullPayload.byteLength);

    // Verify compressed Content-Encoding does not falsely trip Content-Length mismatch.
    const decoded = await sha256Url("https://example.invalid/LICENSE", {
      timeoutMs: 5_000,
      fetchImpl: async () =>
        new Response(fullPayload, {
          status: 200,
          headers: { "content-encoding": "gzip", "content-length": "10" }
        })
    });
    assert.equal(decoded.sha256, expectedSha);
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

    // Verify currentAurVersion streams bounded JSON, enforces maxBytes, and rejects HTTPS downgrade.
    const aurVer = await currentAurVersion("vibex-bin", {
      timeoutMs: 5_000,
      maxBytes: 1024,
      fetchImpl: async () =>
        new Response(JSON.stringify({ results: [{ Version: "0.2.0-1" }] }), {
          status: 200,
          headers: { "content-type": "application/json" }
        })
    });
    assert.equal(aurVer, "0.2.0-1");

    let aurClCancelled = false;
    await assert.rejects(
      () =>
        currentAurVersion("vibex-bin", {
          timeoutMs: 5_000,
          maxBytes: 16,
          fetchImpl: async () =>
            new Response(
              new ReadableStream({
                cancel() {
                  aurClCancelled = true;
                }
              }),
              { status: 200, headers: { "content-length": "64" } }
            )
        }),
      /exceeds maximum allowed 16 bytes/u
    );
    assert.equal(aurClCancelled, true);

    let aurStreamCancelled = false;
    await assert.rejects(
      () =>
        currentAurVersion("vibex-bin", {
          timeoutMs: 5_000,
          maxBytes: 16,
          fetchImpl: async () =>
            new Response(
              new ReadableStream({
                start(controller) {
                  controller.enqueue(new TextEncoder().encode('{"results":[{"Version":"'));
                  controller.enqueue(new TextEncoder().encode('0.2.0-1"}]}'));
                  controller.close();
                },
                cancel() {
                  aurStreamCancelled = true;
                }
              }),
              { status: 200 }
            )
        }),
      /exceeded maximum allowed 16 bytes/u
    );
    assert.equal(aurStreamCancelled, true);

    let aurDowngradeCancelled = false;
    await assert.rejects(
      () =>
        currentAurVersion("vibex-bin", {
          timeoutMs: 5_000,
          fetchImpl: async () => ({
            ok: true,
            status: 200,
            statusText: "OK",
            url: "http://aur.archlinux.org/rpc/v5/info",
            headers: new Headers(),
            body: new ReadableStream({
              cancel() {
                aurDowngradeCancelled = true;
              }
            })
          })
        }),
      /non-HTTPS URL/u
    );
    assert.equal(aurDowngradeCancelled, true);

    assert.equal(parsePkgrel("0.2.3-1"), 1);
    assert.equal(parsePkgrel("0.2.3-4"), 4);
    assert.equal(parsePkgrel("0.2.3"), 1);
    const samplePkgbuild = [
      "sha256sums_x86_64=(",
      "  'aaa111'",
      "  'lic999'",
      ")",
      "sha256sums_aarch64=(",
      "  'bbb222'",
      "  'lic999'",
      ")"
    ].join("\n");
    assert.equal(
      pkgbuildMatchesChecksums(
        samplePkgbuild,
        { x86_64: { sha256: "aaa111" }, aarch64: { sha256: "bbb222" } },
        "lic999"
      ),
      true
    );
    assert.equal(
      pkgbuildMatchesChecksums(
        samplePkgbuild,
        { x86_64: { sha256: "ccc333" }, aarch64: { sha256: "bbb222" } },
        "lic999"
      ),
      false
    );
    const fetchedPkgbuild = await currentAurPkgbuild("vibex-bin", {
      timeoutMs: 5_000,
      maxBytes: 1024,
      fetchImpl: async () => new Response(samplePkgbuild, { status: 200 })
    });
    assert.equal(fetchedPkgbuild, samplePkgbuild);
    const missingPkgbuild = await currentAurPkgbuild("vibex-bin", {
      timeoutMs: 5_000,
      maxBytes: 1024,
      fetchImpl: async () => new Response("Not Found", { status: 404 })
    });
    assert.equal(missingPkgbuild, null);
  } finally {
    server.closeAllConnections?.();
    await new Promise((resolveClose) => server.close(resolveClose));
  }

  // Verify atomic file writes replace symlinks without traversing them and leave no temp files on failure.
  const tmpDir = mkdtempSync(join(stagingTmpBase(), "vibex-aur-selftest-"));
  try {
    const target = join(tmpDir, "PKGBUILD");
    writeFileAtomically(target, "pkgver=1.0.0\n");
    assert.equal(readFileSync(target, "utf8"), "pkgver=1.0.0\n");

    const binaryTarget = join(tmpDir, ".SRCINFO");
    writeFileAtomically(binaryTarget, Buffer.from("pkgver = 1.0.0\n"));
    assert.equal(readFileSync(binaryTarget, "utf8"), "pkgver = 1.0.0\n");

    if (process.platform !== "win32") {
      const victim = join(tmpDir, "victim.txt");
      writeFileSync(victim, "untouched", "utf8");
      const linkPath = join(tmpDir, "linked-PKGBUILD");
      symlinkSync(victim, linkPath);
      writeFileAtomically(linkPath, "pkgver=2.0.0\n");
      assert.equal(readFileSync(victim, "utf8"), "untouched");
      assert.equal(lstatSync(linkPath).isSymbolicLink(), false);
      assert.equal(readFileSync(linkPath, "utf8"), "pkgver=2.0.0\n");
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

  console.log("publish-aur self-test passed");
}

async function main() {
  const args = parseArguments(process.argv.slice(2));
  if (args.help) {
    console.log(`Usage: node scripts/publish-aur.mjs --version <version> [options]

  --version <version>      release version to package (required)
  --channel <stable|nightly>  release channel (default: stable)
  --package <name>         AUR package name (default: ${DEFAULT_PACKAGE} or ${NIGHTLY_PACKAGE})
  --repository <owner/repo>   GitHub release repository (default: ${DEFAULT_REPOSITORY} or ${NIGHTLY_REPOSITORY})
  --license-ref <ref>      Git ref in ${LICENSE_REPOSITORY} for LICENSE (default: v<version> or main)
  --archive-dir <dir>      use local .deb files instead of downloading them
  --pkgbuild <path>        PKGBUILD to rewrite (default: ${DEFAULT_PKGBUILD} or ${NIGHTLY_PKGBUILD})
  --dry-run                rewrite and verify, print the result, publish nothing
  --skip-push              rewrite and verify without touching the AUR remote
  --self-test              run unit tests and exit`);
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
  const pkgver = aurPackageVersion(version, args.channel);
  const licenseRef = args.licenseRef || (args.channel === "nightly" ? "main" : `v${version}`);

  const published = await currentAurVersion(args.packageName);
  const versionOrder = published ? compareVersions(pkgver, published) : 1;
  if (published && versionOrder < 0) {
    console.log(
      `AUR already carries ${args.packageName} ${published}; nothing newer to publish for ${pkgver}.`
    );
    return;
  }

  const archives = {};
  for (const arch of ARCHITECTURES) {
    const name = releaseAsset(version, arch);
    if (args.archiveDir) {
      const local = join(resolve(args.archiveDir), name);
      if (!existsSync(local)) fail(`missing local archive ${local}`);
      archives[arch] = { path: local, sha256: await sha256File(local) };
    } else {
      const url = `https://github.com/${args.repository}/releases/download/v${version}/${name}`;
      const { sha256: digest, bytes } = await sha256Url(url);
      console.log(`hashed ${name} (${bytes} bytes)`);
      archives[arch] = { sha256: digest };
    }
  }

  let licenseSha;
  if (args.archiveDir) {
    const provided = join(resolve(args.archiveDir), `vibex-${version}-LICENSE`);
    if (!existsSync(provided)) fail(`missing local license copy ${provided}`);
    licenseSha = await sha256File(provided);
  } else {
    const { sha256: digest } = await sha256Url(
      `https://raw.githubusercontent.com/${LICENSE_REPOSITORY}/${licenseRef}/LICENSE`
    );
    licenseSha = digest;
  }

  let pkgrel = 1;
  if (published && versionOrder === 0) {
    const livePkgbuild = await currentAurPkgbuild(args.packageName);
    if (livePkgbuild && pkgbuildMatchesChecksums(livePkgbuild, archives, licenseSha)) {
      console.log(
        `AUR already carries ${args.packageName} ${published} with matching checksums; nothing newer to publish for ${pkgver}.`
      );
      return;
    }
    pkgrel = parsePkgrel(published) + 1;
    console.log(
      `AUR ${args.packageName} ${published} payload checksums changed -> ${pkgver}-${pkgrel}`
    );
  } else {
    console.log(
      published
        ? `AUR ${args.packageName} ${published} -> ${pkgver}-${pkgrel}`
        : `AUR ${args.packageName} is new at ${pkgver}-${pkgrel}`
    );
  }

  const pkgbuildPath = resolve(ROOT, args.pkgbuild);
  let source = readFileSync(pkgbuildPath, "utf8");
  if (/^_tag=.*$/mu.test(source)) {
    source = source.replace(/^_tag=.*$/mu, `_tag=${version}`);
  }
  if (/^_license_ref=.*$/mu.test(source)) {
    source = source.replace(/^_license_ref=.*$/mu, `_license_ref=${licenseRef}`);
  }
  source = source.replace(/^pkgver=.*$/mu, `pkgver=${pkgver}`);
  source = source.replace(/^pkgrel=.*$/mu, `pkgrel=${pkgrel}`);
  for (const arch of ARCHITECTURES) {
    source = replaceArray(source, `sha256sums_${arch}`, [archives[arch].sha256, licenseSha]);
  }
  writeFileAtomically(pkgbuildPath, source);
  console.log(`rewrote ${args.pkgbuild} for ${pkgver}-${pkgrel}`);

  // .SRCINFO is what the AUR actually parses; a stale one hides the version
  // bump from every AUR helper.
  const srcinfo = runMakepkg(["--printsrcinfo"], dirname(pkgbuildPath));
  // The checked-in template carries `SKIP` so a maintainer can dry-run it
  // before the assets exist. That placeholder must never reach the AUR: a
  // published `SKIP` would make every user's `makepkg` accept whatever bytes
  // the release URL happens to serve.
  if (/^\s*sha256sums_\w+ = SKIP$/mu.test(srcinfo)) {
    fail("refusing to write a .SRCINFO that still carries a SKIP checksum");
  }
  for (const arch of ARCHITECTURES) {
    if (!srcinfo.includes(archives[arch].sha256)) {
      fail(`.SRCINFO has no ${arch} payload checksum`);
    }
  }
  writeFileAtomically(join(dirname(pkgbuildPath), ".SRCINFO"), `${srcinfo}\n`);
  if (packageVersionFromSrcinfo(srcinfo) !== pkgver) {
    fail(`generated .SRCINFO reports ${packageVersionFromSrcinfo(srcinfo)} instead of ${pkgver}`);
  }
  console.log(`regenerated .SRCINFO for ${pkgver}`);

  if (args.dryRun || args.skipPush) {
    console.log(args.dryRun ? "dry run: not publishing" : "skip-push: not publishing");
    return;
  }

  // Publishing is a clone-copy-commit-push of exactly the two files the AUR
  // tracks. Anything else in the staging tree would be committed by accident.
  const tmpBase = stagingTmpBase();
  const staging = mkdtempSync(join(tmpBase, "vibex-aur-"));
  try {
    const checkout = join(staging, args.packageName);
    run("git", ["clone", `ssh://aur@aur.archlinux.org/${args.packageName}.git`, checkout]);
    for (const file of ["PKGBUILD", ".SRCINFO"]) {
      writeFileAtomically(join(checkout, file), readFileSync(join(dirname(pkgbuildPath), file)));
    }
    run("git", ["add", "PKGBUILD", ".SRCINFO"], { cwd: checkout });
    run(
      "git",
      ["commit", "-m", `upgpkg: ${args.packageName} ${pkgver}-${pkgrel}`, "-m", `Release ${version}`],
      {
        cwd: checkout,
        env: {
          ...process.env,
          GIT_AUTHOR_NAME: process.env.AUR_GIT_NAME || "PeatBoy",
          GIT_AUTHOR_EMAIL: process.env.AUR_GIT_EMAIL || "peatboy@outlook.com",
          GIT_COMMITTER_NAME: process.env.AUR_GIT_NAME || "PeatBoy",
          GIT_COMMITTER_EMAIL: process.env.AUR_GIT_EMAIL || "peatboy@outlook.com"
        }
      }
    );
    run("git", ["push", "origin", "HEAD:master"], { cwd: checkout });
    console.log(`published ${args.packageName} ${pkgver}-${pkgrel} to the AUR`);
  } finally {
    rmSync(staging, { recursive: true, force: true });
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  main().catch((error) => {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  });
}
