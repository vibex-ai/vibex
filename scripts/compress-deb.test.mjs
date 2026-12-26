#!/usr/bin/env node
// Regression tests for scripts/compress-deb.mjs (#189).
//
// Usage: node --test scripts/compress-deb.test.mjs

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync
} from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";
import process from "node:process";
import test from "node:test";
import { gzipSync } from "node:zlib";

import { compressDebPackage, normalizeControlTarVersion, parseAr } from "./compress-deb.mjs";

function resolveTestTempRoot() {
  try {
    const preferred = process.env.TMPDIR?.trim() || join(homedir(), "tmp");
    mkdirSync(preferred, { recursive: true, mode: 0o700 });
    return preferred;
  } catch {
    return tmpdir();
  }
}

function buildTarSingleFile(name, content) {
  const payload = Buffer.from(content, "utf8");
  const header = Buffer.alloc(512, 0);
  header.write(name, 0, Math.min(name.length, 100), "utf8");
  header.write("0000644\0", 100, 8, "ascii");
  header.write("0000000\0", 108, 8, "ascii");
  header.write("0000000\0", 116, 8, "ascii");
  header.write(`${payload.length.toString(8).padStart(11, "0")}\0`, 124, 12, "ascii");
  header.write("00000000000\0", 136, 12, "ascii");
  header.fill(0x20, 148, 156);
  header.write("0", 156, 1, "ascii");
  header.write("ustar\0", 257, 6, "ascii");
  header.write("00", 263, 2, "ascii");
  let checksum = 0;
  for (let i = 0; i < 512; i += 1) checksum += header[i];
  header.write(`${checksum.toString(8).padStart(6, "0")}\0 `, 148, 8, "ascii");

  const paddedLen = Math.ceil(payload.length / 512) * 512;
  const dataBlock = Buffer.alloc(paddedLen, 0);
  payload.copy(dataBlock, 0);
  const trailer = Buffer.alloc(1024, 0);
  return Buffer.concat([header, dataBlock, trailer]);
}

function buildAr(members) {
  const chunks = [Buffer.from("!<arch>\n", "latin1")];
  for (const { name, data } of members) {
    const header = [
      name.padEnd(16),
      "0".padEnd(12),
      "0".padEnd(6),
      "0".padEnd(6),
      "100644".padEnd(8),
      String(data.length).padEnd(10),
      "`\n"
    ].join("");
    chunks.push(Buffer.from(header, "latin1"), data);
    if (data.length % 2 === 1) chunks.push(Buffer.from("\n", "latin1"));
  }
  return Buffer.concat(chunks);
}

test("normalizeControlTarVersion rewrites Debian prerelease hyphen to tilde", () => {
  const controlText = "Package: vibex-desktop\nVersion: 0.2.0-preview.3\nArchitecture: amd64\n";
  const tar = buildTarSingleFile("./control", controlText);
  const normalized = normalizeControlTarVersion(tar);
  assert.equal(normalized.length, tar.length);
  assert.match(normalized.toString("utf8"), /Version: 0\.2\.0~preview\.3/);
});

test("compressDebPackage repacks atomically, leaves no .tmp artifacts, and is idempotent", (t) => {
  const hasXz = spawnSync("xz", ["--version"], { stdio: "ignore" }).status === 0;
  if (!hasXz) {
    t.skip("xz binary not available in test environment");
    return;
  }

  const dir = mkdtempSync(join(resolveTestTempRoot(), "vibex-compress-deb-test-"));
  t.after(() => {
    rmSync(dir, { recursive: true, force: true });
  });

  const debPath = join(dir, "sample.deb");
  const controlTar = buildTarSingleFile(
    "./control",
    "Package: vibex-desktop\nVersion: 0.2.0-nightly.1\nArchitecture: amd64\n"
  );
  const dataTar = buildTarSingleFile("./usr/bin/vibex", "binary-placeholder-content\n".repeat(64));
  const debBytes = buildAr([
    { name: "debian-binary", data: Buffer.from("2.0\n", "utf8") },
    { name: "control.tar.gz", data: gzipSync(controlTar) },
    { name: "data.tar.gz", data: gzipSync(dataTar) }
  ]);
  writeFileSync(debPath, debBytes);

  const result = compressDebPackage(debPath);
  assert.ok(result && result.before === debBytes.length && result.after > 0);
  assert.deepEqual(readdirSync(dir), ["sample.deb"], "no .tmp artifacts may remain");

  const repacked = parseAr(readFileSync(debPath));
  assert.deepEqual(
    repacked.map((m) => m.name),
    ["debian-binary", "control.tar.xz", "data.tar.xz"]
  );

  // Decompress control.tar.xz and confirm version normalization persisted.
  const xzOut = spawnSync("xz", ["--decompress", "--stdout"], {
    input: repacked[1].data
  });
  assert.equal(xzOut.status, 0);
  assert.match(xzOut.stdout.toString("utf8"), /Version: 0\.2\.0~nightly\.1/);

  // Second invocation is idempotent and leaves no temp files.
  assert.equal(compressDebPackage(debPath), null);
  assert.deepEqual(readdirSync(dir), ["sample.deb"]);
});

test("compressDebPackage rejects corrupted archives without leaving .tmp artifacts", (t) => {
  const dir = mkdtempSync(join(resolveTestTempRoot(), "vibex-compress-deb-corrupt-"));
  t.after(() => {
    rmSync(dir, { recursive: true, force: true });
  });

  const debPath = join(dir, "corrupt.deb");
  writeFileSync(debPath, "not-an-ar-archive");
  assert.throws(() => compressDebPackage(debPath), /ar magic/);
  assert.deepEqual(readdirSync(dir), ["corrupt.deb"]);
});

test("compressDebPackage rejects gzip bombs exceeding maxDecompressedBytes without leaving .tmp artifacts", (t) => {
  const dir = mkdtempSync(join(resolveTestTempRoot(), "vibex-compress-deb-bomb-"));
  t.after(() => {
    rmSync(dir, { recursive: true, force: true });
  });

  const debPath = join(dir, "bomb.deb");
  const bombDataGz = gzipSync(Buffer.alloc(64 * 1024, 0));
  const debBytes = buildAr([
    { name: "debian-binary", data: Buffer.from("2.0\n", "utf8") },
    { name: "control.tar.xz", data: Buffer.from("already-xz", "utf8") },
    { name: "data.tar.gz", data: bombDataGz }
  ]);
  writeFileSync(debPath, debBytes);

  assert.throws(
    () => compressDebPackage(debPath, { maxDecompressedBytes: 8 * 1024 }),
    (err) => err instanceof RangeError || err?.code === "ERR_BUFFER_TOO_LARGE"
  );
  assert.deepEqual(readdirSync(dir), ["bomb.deb"], "no .tmp artifacts may remain");
  assert.deepEqual(readFileSync(debPath), debBytes, "original archive must stay untouched");
});

test("compressDebPackage rejects symlinked paths, non-regular files, and oversized archives", (t) => {
  const dir = mkdtempSync(join(resolveTestTempRoot(), "vibex-compress-deb-guard-"));
  t.after(() => {
    rmSync(dir, { recursive: true, force: true });
  });

  const targetPath = join(dir, "target.deb");
  const controlTar = buildTarSingleFile(
    "./control",
    "Package: vibex-desktop\nVersion: 0.2.0\nArchitecture: amd64\n"
  );
  const debBytes = buildAr([
    { name: "debian-binary", data: Buffer.from("2.0\n", "utf8") },
    { name: "control.tar.gz", data: gzipSync(controlTar) }
  ]);
  writeFileSync(targetPath, debBytes);

  const linkPath = join(dir, "link.deb");
  symlinkSync(targetPath, linkPath);
  assert.throws(() => compressDebPackage(linkPath), /refusing non-regular \.deb path/);
  assert.deepEqual(readFileSync(targetPath), debBytes, "symlink target must not be modified");

  const dirPath = join(dir, "dir.deb");
  mkdirSync(dirPath);
  assert.throws(() => compressDebPackage(dirPath), /refusing non-regular \.deb path/);

  const oversizedPath = join(dir, "oversized.deb");
  writeFileSync(oversizedPath, Buffer.alloc(1024, 0x41));
  assert.throws(
    () => compressDebPackage(oversizedPath, { maxArchiveBytes: 512 }),
    /exceeds maximum allowed size \(512 bytes\)/
  );
});
