#!/usr/bin/env node
// Regression tests for scripts/prepare-pdfium-runtime.mjs (#84).
//
// Usage: node --test scripts/prepare-pdfium-runtime.test.mjs

import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync
} from "node:fs";
import { homedir, tmpdir } from "node:os";
import { dirname, join } from "node:path";
import process from "node:process";
import test from "node:test";

import {
  downloadArchiveBounded,
  stagePreparedOutput,
  verifyPrepared
} from "./prepare-pdfium-runtime.mjs";

function sha256(content) {
  return createHash("sha256").update(content).digest("hex");
}

function resolveTestTempRoot() {
  try {
    const preferred = process.env.TMPDIR?.trim() || join(homedir(), "tmp");
    mkdirSync(preferred, { recursive: true, mode: 0o700 });
    return preferred;
  } catch {
    return tmpdir();
  }
}

function buildPreparedFixture(dir) {
  const libraryBytes = Buffer.from("fake-pdfium-shared-library-bytes");
  const licenseRootBytes = Buffer.from("BSD-3-Clause PDFium license text\n");
  const licenseNestedBytes = Buffer.from("FreeType license text\n");

  const manifest = {
    schemaVersion: "vibex-pdfium-runtime.v1",
    engineVersion: "7881",
    build: "chromium/7881",
    target: "linux-x86_64",
    source: "https://example.invalid/pdfium-linux-x64.tgz",
    archive: { bytes: 123, sha256: sha256("archive") },
    library: {
      path: "lib/libpdfium.so",
      bytes: libraryBytes.length,
      sha256: sha256(libraryBytes)
    },
    licenses: [
      { path: "LICENSE", sha256: sha256(licenseRootBytes), expression: "BSD-3-Clause" },
      { path: "licenses/freetype.txt", sha256: sha256(licenseNestedBytes), expression: "FTL" }
    ],
    output: "target/native/pdfium/linux-x86_64",
    distributionApproved: true
  };

  mkdirSync(join(dir, dirname(manifest.library.path)), { recursive: true });
  writeFileSync(join(dir, manifest.library.path), libraryBytes, { flag: "wx" });
  writeFileSync(join(dir, "LICENSE"), licenseRootBytes, { flag: "wx" });
  mkdirSync(join(dir, "licenses"), { recursive: true });
  writeFileSync(join(dir, "licenses/freetype.txt"), licenseNestedBytes, { flag: "wx" });
  writeFileSync(join(dir, "PDFIUM-NOTICE.md"), "# Notice\n", { flag: "wx" });
  writeFileSync(join(dir, "manifest.json"), `${JSON.stringify(manifest, null, 2)}\n`, {
    flag: "wx"
  });

  return { manifest, libraryBytes };
}

function createPreparedDir(t) {
  const tempRoot = resolveTestTempRoot();
  const dir = mkdtempSync(join(tempRoot, "vibex-pdfium-verify-test-"));
  t.after(() => {
    rmSync(dir, { recursive: true, force: true });
  });

  const { manifest, libraryBytes } = buildPreparedFixture(dir);
  return { dir, manifest, libraryBytes };
}

test("verifyPrepared returns true for a complete, valid prepared directory", (t) => {
  const { dir, manifest } = createPreparedDir(t);
  assert.equal(verifyPrepared(dir, manifest), true);
});

test("verifyPrepared returns false without throwing when library is missing or a directory", (t) => {
  const { dir, manifest } = createPreparedDir(t);
  const libPath = join(dir, manifest.library.path);
  rmSync(libPath);
  assert.equal(verifyPrepared(dir, manifest), false);

  mkdirSync(libPath);
  assert.equal(verifyPrepared(dir, manifest), false);
});

test("verifyPrepared returns false without throwing when library bytes or hash are corrupted", (t) => {
  const { dir, manifest, libraryBytes } = createPreparedDir(t);
  const libPath = join(dir, manifest.library.path);

  // Truncated / size mismatch
  writeFileSync(libPath, libraryBytes.subarray(0, 4));
  assert.equal(verifyPrepared(dir, manifest), false);

  // Same byte length, different SHA-256
  const tampered = Buffer.from(libraryBytes);
  tampered[0] ^= 0xff;
  writeFileSync(libPath, tampered);
  assert.equal(verifyPrepared(dir, manifest), false);
});

test("verifyPrepared returns false without throwing when a license file is missing, a directory, or corrupted", (t) => {
  const { dir, manifest } = createPreparedDir(t);
  const licensePath = join(dir, "licenses/freetype.txt");

  rmSync(licensePath);
  assert.equal(verifyPrepared(dir, manifest), false);

  mkdirSync(licensePath);
  assert.equal(verifyPrepared(dir, manifest), false);

  rmSync(licensePath, { recursive: true });
  writeFileSync(licensePath, "corrupted license text\n");
  assert.equal(verifyPrepared(dir, manifest), false);
});

test("verifyPrepared returns false without throwing when PDFIUM-NOTICE.md is missing or a directory", (t) => {
  const { dir, manifest } = createPreparedDir(t);
  const noticePath = join(dir, "PDFIUM-NOTICE.md");

  rmSync(noticePath);
  assert.equal(verifyPrepared(dir, manifest), false);

  mkdirSync(noticePath);
  assert.equal(verifyPrepared(dir, manifest), false);
});

test("verifyPrepared returns false without throwing when manifest.json is missing or invalid", (t) => {
  const { dir, manifest } = createPreparedDir(t);
  const manifestPath = join(dir, "manifest.json");

  writeFileSync(manifestPath, "{not-json");
  assert.equal(verifyPrepared(dir, manifest), false);

  rmSync(manifestPath);
  assert.equal(verifyPrepared(dir, manifest), false);
});

test("stagePreparedOutput swaps verified stage atomically and preserves existing output on failure", (t) => {
  const root = mkdtempSync(join(resolveTestTempRoot(), "vibex-pdfium-stage-test-"));
  t.after(() => {
    rmSync(root, { recursive: true, force: true });
  });

  const output = join(root, "linux-x86_64");
  const sampleDir = join(root, "sample");
  mkdirSync(sampleDir);
  const { manifest } = buildPreparedFixture(sampleDir);
  rmSync(sampleDir, { recursive: true, force: true });

  // 1. Fresh atomic staging succeeds and leaves no .stage-/.prev- directories.
  stagePreparedOutput(output, manifest, (stagedDir) => {
    buildPreparedFixture(stagedDir);
  });
  assert.equal(verifyPrepared(output, manifest), true);
  assert.deepEqual(readdirSync(root).sort(), ["linux-x86_64"]);

  // 2. Failed verification must keep the previous output intact and clean up staging dir.
  writeFileSync(join(output, "sentinel.txt"), "previous-good-output");
  assert.throws(
    () => {
      stagePreparedOutput(output, manifest, (stagedDir) => {
        writeFileSync(join(stagedDir, "PDFIUM-NOTICE.md"), "# Incomplete\n", { flag: "wx" });
      });
    },
    /failed verification/
  );
  assert.equal(readFileSync(join(output, "sentinel.txt"), "utf8"), "previous-good-output");
  assert.deepEqual(readdirSync(root).sort(), ["linux-x86_64"]);

  // 3. Successful replacement swaps in fresh output and deletes .prev- backup.
  stagePreparedOutput(output, manifest, (stagedDir) => {
    buildPreparedFixture(stagedDir);
  });
  assert.equal(verifyPrepared(output, manifest), true);
  assert.deepEqual(readdirSync(root).sort(), ["linux-x86_64"]);
});

test("downloadArchiveBounded streams an in-bounds payload atomically via wx", async (t) => {
  const root = mkdtempSync(join(resolveTestTempRoot(), "vibex-pdfium-download-test-"));
  t.after(() => {
    rmSync(root, { recursive: true, force: true });
  });

  const chunks = [Buffer.from("hello-"), Buffer.from("pdfium-"), Buffer.from("archive")];
  const expected = Buffer.concat(chunks);
  const destination = join(root, "pdfium.tgz");

  const body = new globalThis.ReadableStream({
    start(controller) {
      for (const chunk of chunks) {
        controller.enqueue(chunk);
      }
      controller.close();
    }
  });

  await downloadArchiveBounded("https://example.invalid/pdfium.tgz", destination, expected.length, {
    maxCeilingBytes: expected.length,
    fetchImpl: async () => ({
      ok: true,
      status: 200,
      url: "https://cdn.example.invalid/pdfium.tgz",
      headers: new globalThis.Headers({ "content-length": String(expected.length) }),
      body
    })
  });

  assert.deepEqual(readFileSync(destination), expected);

  // Calling again on an existing destination must fail via wx without deleting it.
  await assert.rejects(
    () =>
      downloadArchiveBounded("https://example.invalid/pdfium.tgz", destination, expected.length, {
        maxCeilingBytes: expected.length,
        fetchImpl: async () => ({
          ok: true,
          status: 200,
          url: "https://cdn.example.invalid/pdfium.tgz",
          headers: new globalThis.Headers({ "content-length": String(expected.length) }),
          body: new globalThis.ReadableStream({
            start(controller) {
              controller.enqueue(Buffer.from("overwrite"));
              controller.close();
            }
          })
        })
      }),
    { code: "EEXIST" }
  );
  assert.deepEqual(readFileSync(destination), expected);
});

test("downloadArchiveBounded rejects oversized Content-Length before reading body or creating destination", async (t) => {
  const root = mkdtempSync(join(resolveTestTempRoot(), "vibex-pdfium-cl-test-"));
  t.after(() => {
    rmSync(root, { recursive: true, force: true });
  });

  const destination = join(root, "oversized.tgz");
  let pulled = false;
  let cancelled = false;
  const body = new globalThis.ReadableStream(
    {
      pull() {
        pulled = true;
      },
      cancel() {
        cancelled = true;
      }
    },
    { highWaterMark: 0 }
  );

  await assert.rejects(
    () =>
      downloadArchiveBounded("https://example.invalid/oversized.tgz", destination, 64, {
        maxCeilingBytes: 64,
        fetchImpl: async () => ({
          ok: true,
          status: 200,
          url: "https://cdn.example.invalid/oversized.tgz",
          headers: new globalThis.Headers({ "content-length": "65" }),
          body
        })
      }),
    /exceeded the bounded archive size/
  );

  assert.equal(pulled, false);
  assert.equal(cancelled, true);
  assert.equal(existsSync(destination), false);
});

test("downloadArchiveBounded aborts chunked stream overflow mid-transfer and removes partial file", async (t) => {
  const root = mkdtempSync(join(resolveTestTempRoot(), "vibex-pdfium-stream-test-"));
  t.after(() => {
    rmSync(root, { recursive: true, force: true });
  });

  const destination = join(root, "chunked-overflow.tgz");
  let chunksPulled = 0;
  let cancelled = false;
  const body = new globalThis.ReadableStream(
    {
      pull(controller) {
        chunksPulled += 1;
        controller.enqueue(Buffer.alloc(32, chunksPulled));
      },
      cancel() {
        cancelled = true;
      }
    },
    { highWaterMark: 0 }
  );

  await assert.rejects(
    () =>
      downloadArchiveBounded("https://example.invalid/chunked.tgz", destination, 64, {
        maxCeilingBytes: 64,
        fetchImpl: async () => ({
          ok: true,
          status: 200,
          url: "https://cdn.example.invalid/chunked.tgz",
          headers: new globalThis.Headers(),
          body
        })
      }),
    /exceeded the bounded archive size/
  );

  assert.equal(cancelled, true);
  assert.equal(chunksPulled, 3);
  assert.equal(existsSync(destination), false);
});

test("downloadArchiveBounded rejects HTTPS-to-HTTP redirect downgrade before creating destination", async (t) => {
  const root = mkdtempSync(join(resolveTestTempRoot(), "vibex-pdfium-downgrade-test-"));
  t.after(() => {
    rmSync(root, { recursive: true, force: true });
  });

  const destination = join(root, "downgraded.tgz");
  let cancelled = false;
  const body = new globalThis.ReadableStream({
    cancel() {
      cancelled = true;
    }
  });

  await assert.rejects(
    () =>
      downloadArchiveBounded("https://example.invalid/pdfium.tgz", destination, 64, {
        maxCeilingBytes: 64,
        fetchImpl: async () => ({
          ok: true,
          status: 200,
          url: "http://insecure.example.invalid/pdfium.tgz",
          headers: new globalThis.Headers({ "content-length": "16" }),
          body
        })
      }),
    /non-HTTPS redirect/
  );

  assert.equal(cancelled, true);
  assert.equal(existsSync(destination), false);
});
