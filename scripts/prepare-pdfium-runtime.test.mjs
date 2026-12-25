#!/usr/bin/env node
// Regression tests for scripts/prepare-pdfium-runtime.mjs (#84).
//
// Usage: node --test scripts/prepare-pdfium-runtime.test.mjs

import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import process from "node:process";
import test from "node:test";

import { verifyPrepared } from "./prepare-pdfium-runtime.mjs";

function sha256(content) {
  return createHash("sha256").update(content).digest("hex");
}

function createPreparedDir(t) {
  const tempRoot = process.env.TMPDIR || tmpdir();
  mkdirSync(tempRoot, { recursive: true });
  const dir = mkdtempSync(join(tempRoot, "vibex-pdfium-verify-test-"));
  t.after(() => {
    rmSync(dir, { recursive: true, force: true });
  });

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
  writeFileSync(join(dir, manifest.library.path), libraryBytes);
  writeFileSync(join(dir, "LICENSE"), licenseRootBytes);
  mkdirSync(join(dir, "licenses"), { recursive: true });
  writeFileSync(join(dir, "licenses/freetype.txt"), licenseNestedBytes);
  writeFileSync(join(dir, "PDFIUM-NOTICE.md"), "# Notice\n");
  writeFileSync(join(dir, "manifest.json"), `${JSON.stringify(manifest, null, 2)}\n`);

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
