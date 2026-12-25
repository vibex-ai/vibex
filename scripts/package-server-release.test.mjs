#!/usr/bin/env node
// Tests for scripts/package-server-release.mjs (#98).
//
// Usage: node --test scripts/package-server-release.test.mjs

import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  chmodSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import process from "node:process";
import test from "node:test";
import { fileURLToPath } from "node:url";

import {
  hashFileSha256,
  packageServerRelease,
  resolveStageBaseDir
} from "./package-server-release.mjs";

const SCRIPT_PATH = resolve(dirname(fileURLToPath(import.meta.url)), "package-server-release.mjs");

function makeTempDir(t) {
  const tempRoot = process.env.TMPDIR || tmpdir();
  mkdirSync(tempRoot, { recursive: true });
  const dir = mkdtempSync(join(tempRoot, "vibex-package-server-test-"));
  t.after(() => {
    rmSync(dir, { recursive: true, force: true });
  });
  return dir;
}

test("CLI packages a valid tar.gz with 0755 vibex-server, matching sha256, and zero leftover temp files", (t) => {
  const workDir = makeTempDir(t);
  const inputBinary = join(workDir, "raw-server-bin");
  const outputDir = join(workDir, "out");
  const extractDir = join(workDir, "extracted");
  const payload = Buffer.from("#!/bin/sh\necho vibex-server-binary\n", "utf8");
  writeFileSync(inputBinary, payload);
  chmodSync(inputBinary, 0o644);

  const stdout = execFileSync(
    process.execPath,
    [
      SCRIPT_PATH,
      "--version",
      "0.2.0",
      "--arch",
      "x86_64",
      "--os",
      "linux",
      "--binary",
      inputBinary,
      "--output",
      outputDir
    ],
    { encoding: "utf8" }
  );

  const parsed = JSON.parse(stdout);
  const expectedName = "vibex-server-0.2.0-linux-x86_64.tar.gz";
  const tarballPath = join(outputDir, expectedName);
  const sha256Path = join(outputDir, `${expectedName}.sha256`);

  assert.equal(parsed.artifact, tarballPath);
  assert.equal(parsed.size, statSync(tarballPath).size);
  assert.ok(parsed.size > 0);

  const actualDigest = createHash("sha256").update(readFileSync(tarballPath)).digest("hex");
  assert.equal(parsed.sha256, actualDigest);
  assert.equal(readFileSync(sha256Path, "utf8"), `${actualDigest}  ${expectedName}\n`);

  const entries = readdirSync(outputDir).sort();
  assert.deepEqual(entries, [expectedName, `${expectedName}.sha256`]);

  mkdirSync(extractDir, { recursive: true });
  execFileSync("tar", ["-xzf", tarballPath, "-C", extractDir]);
  const extractedEntries = readdirSync(extractDir);
  assert.deepEqual(extractedEntries, ["vibex-server"]);
  const extractedBinary = join(extractDir, "vibex-server");
  assert.deepEqual(readFileSync(extractedBinary), payload);
  assert.equal(statSync(extractedBinary).mode & 0o777, 0o755);
});

test("CLI rejects invalid invocations without leaving partial artifacts", (t) => {
  const workDir = makeTempDir(t);
  const outputDir = join(workDir, "out");
  const emptyBinary = join(workDir, "empty-bin");
  mkdirSync(outputDir, { recursive: true });
  writeFileSync(emptyBinary, "");

  for (const args of [
    ["--version", "0.2.0", "--arch", "x86_64", "--os", "linux", "--binary", join(workDir, "missing"), "--output", outputDir],
    ["--version", "0.2.0", "--arch", "x86_64", "--os", "linux", "--binary", emptyBinary, "--output", outputDir],
    ["--version", "not-a-semver", "--arch", "x86_64", "--os", "linux", "--binary", emptyBinary, "--output", outputDir],
    ["--version", "0.2.0", "--arch", "mips64", "--os", "linux", "--binary", emptyBinary, "--output", outputDir]
  ]) {
    const result = spawnSync(process.execPath, [SCRIPT_PATH, ...args], { encoding: "utf8" });
    assert.notEqual(result.status, 0);
    assert.deepEqual(readdirSync(outputDir), []);
  }
});

test("packageServerRelease cleans up stage and temp files if tar fails partway", (t) => {
  const workDir = makeTempDir(t);
  const inputBinary = join(workDir, "server-bin");
  const outputDir = join(workDir, "out");
  const fakeTar = join(workDir, "fake-failing-tar.mjs");
  writeFileSync(inputBinary, "binary-content");

  // Fake tar writes partial bytes to the -czf output path and exits non-zero.
  writeFileSync(
    fakeTar,
    `#!${process.execPath}
import { writeFileSync } from "node:fs";
const idx = process.argv.indexOf("-czf");
if (idx !== -1 && process.argv[idx + 1]) {
  writeFileSync(process.argv[idx + 1], "partial-corrupted-tarball");
}
process.exit(2);
`
  );
  chmodSync(fakeTar, 0o755);

  assert.throws(() =>
    packageServerRelease({
      version: "0.2.0",
      arch: "x86_64",
      os: "linux",
      binary: inputBinary,
      output: outputDir,
      tarBin: fakeTar
    })
  );

  assert.deepEqual(readdirSync(outputDir), []);
});

test("packageServerRelease enforces subprocess timeout and cleans up temp files", (t) => {
  const workDir = makeTempDir(t);
  const inputBinary = join(workDir, "server-bin");
  const outputDir = join(workDir, "out");
  const hangingTar = join(workDir, "fake-hanging-tar.mjs");
  writeFileSync(inputBinary, "binary-content");

  writeFileSync(
    hangingTar,
    `#!${process.execPath}
import { writeFileSync } from "node:fs";
const idx = process.argv.indexOf("-czf");
if (idx !== -1 && process.argv[idx + 1]) {
  writeFileSync(process.argv[idx + 1], "in-progress-tarball");
}
setTimeout(() => {}, 10_000);
`
  );
  chmodSync(hangingTar, 0o755);

  assert.throws(
    () =>
      packageServerRelease({
        version: "0.2.0",
        arch: "aarch64",
        os: "linux",
        binary: inputBinary,
        output: outputDir,
        tarBin: hangingTar,
        timeoutMs: 150
      }),
    (error) => error && error.code === "ETIMEDOUT"
  );

  assert.deepEqual(readdirSync(outputDir), []);
});

test("resolveStageBaseDir prefers TMPDIR, falls back to HOME/tmp, and hashFileSha256 streams multi-chunk files", (t) => {
  const workDir = makeTempDir(t);
  const explicitTmp = join(workDir, "explicit-tmp");
  const fakeHome = join(workDir, "fake-home");

  assert.equal(resolveStageBaseDir({ TMPDIR: explicitTmp, HOME: fakeHome }), explicitTmp);
  assert.equal(statSync(explicitTmp).isDirectory(), true);

  const homeTmp = resolveStageBaseDir({ TMPDIR: "", HOME: fakeHome });
  assert.equal(homeTmp, join(fakeHome, "tmp"));
  assert.equal(statSync(homeTmp).isDirectory(), true);

  // Hash a 200 KiB file (> 3x the 64 KiB streaming chunk size) and verify digest parity.
  const largeFile = join(workDir, "large-artifact.bin");
  const payload = Buffer.alloc(200 * 1024);
  for (let i = 0; i < payload.length; i += 1) {
    payload[i] = (i * 31) & 0xff;
  }
  writeFileSync(largeFile, payload);
  const expected = createHash("sha256").update(payload).digest("hex");
  assert.equal(hashFileSha256(largeFile), expected);
});

test("packageServerRelease stages outside outputDir and refuses to overwrite directory targets", (t) => {
  const workDir = makeTempDir(t);
  const inputBinary = join(workDir, "server-bin");
  const outputDir = join(workDir, "out");
  const inspectingTar = join(workDir, "inspecting-tar.mjs");
  const recordedStageFile = join(workDir, "recorded-stage.txt");
  writeFileSync(inputBinary, "binary-content");

  // Record the -C staging directory passed to tar, then fail so cleanup is verified.
  writeFileSync(
    inspectingTar,
    `#!${process.execPath}
import { writeFileSync } from "node:fs";
const idx = process.argv.indexOf("-C");
if (idx !== -1 && process.argv[idx + 1]) {
  writeFileSync(${JSON.stringify(recordedStageFile)}, process.argv[idx + 1], "utf8");
}
process.exit(1);
`
  );
  chmodSync(inspectingTar, 0o755);

  assert.throws(() =>
    packageServerRelease({
      version: "0.2.0",
      arch: "x86_64",
      os: "linux",
      binary: inputBinary,
      output: outputDir,
      tarBin: inspectingTar
    })
  );

  const recordedStage = readFileSync(recordedStageFile, "utf8");
  assert.ok(
    !recordedStage.startsWith(outputDir),
    `stage dir must live outside outputDir: ${recordedStage}`
  );
  assert.throws(() => statSync(recordedStage), { code: "ENOENT" });
  assert.deepEqual(readdirSync(outputDir), []);

  // Refuse to overwrite an existing directory at tarball or sha256 destination.
  const tarballDir = join(outputDir, "vibex-server-0.2.0-linux-x86_64.tar.gz");
  mkdirSync(tarballDir, { recursive: true });
  assert.throws(
    () =>
      packageServerRelease({
        version: "0.2.0",
        arch: "x86_64",
        os: "linux",
        binary: inputBinary,
        output: outputDir
      }),
    /refusing to overwrite directory/
  );
  assert.deepEqual(readdirSync(outputDir), ["vibex-server-0.2.0-linux-x86_64.tar.gz"]);
});
