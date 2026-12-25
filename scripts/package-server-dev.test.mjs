#!/usr/bin/env node
// Tests for scripts/package-server-dev.mjs (#302).
//
// Usage: node --test scripts/package-server-dev.test.mjs

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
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
import { basename, join } from "node:path";
import process from "node:process";
import test from "node:test";

import {
  hashFileSha256,
  packageServerDevArchive,
  resolveStageBaseDir
} from "./package-server-dev.mjs";

function makeTempDir(t) {
  const tempRoot =
    process.env.TMPDIR?.trim() ||
    (process.env.HOME?.trim() ? join(process.env.HOME.trim(), "tmp") : tmpdir());
  mkdirSync(tempRoot, { recursive: true });
  const dir = mkdtempSync(join(tempRoot, "vibex-package-server-dev-test-"));
  t.after(() => {
    rmSync(dir, { recursive: true, force: true });
  });
  return dir;
}

test("resolveStageBaseDir prefers TMPDIR, falls back to HOME/tmp, and hashFileSha256 streams multi-chunk files", (t) => {
  const workDir = makeTempDir(t);
  const explicitTmp = join(workDir, "explicit-tmp");
  const fakeHome = join(workDir, "fake-home");

  assert.equal(resolveStageBaseDir({ TMPDIR: explicitTmp, HOME: fakeHome }), explicitTmp);
  assert.equal(statSync(explicitTmp).isDirectory(), true);

  const homeTmp = resolveStageBaseDir({ TMPDIR: "   ", HOME: fakeHome });
  assert.equal(homeTmp, join(fakeHome, "tmp"));
  assert.equal(statSync(homeTmp).isDirectory(), true);

  // Hash a 200 KiB file (> 3x the 64 KiB streaming chunk size) and verify digest parity.
  const largeFile = join(workDir, "large-dev-artifact.bin");
  const payload = Buffer.alloc(200 * 1024);
  for (let i = 0; i < payload.length; i += 1) {
    payload[i] = (i * 29 + 7) & 0xff;
  }
  writeFileSync(largeFile, payload);
  const expected = createHash("sha256").update(payload).digest("hex");
  assert.equal(hashFileSha256(largeFile), expected);
});

test("packageServerDevArchive produces a valid tar.gz with 0755 vibex-server, streaming sha256, and zero leftovers", (t) => {
  const workDir = makeTempDir(t);
  const inputBinary = join(workDir, "raw-dev-server");
  const outputDir = join(workDir, "out");
  const extractDir = join(workDir, "extracted");
  const payload = Buffer.from("#!/bin/sh\necho vibex-dev-server\n", "utf8");
  writeFileSync(inputBinary, payload);
  chmodSync(inputBinary, 0o644);

  const result = packageServerDevArchive({
    binary: inputBinary,
    output: outputDir,
    version: "0.2.0",
    system: "linux",
    arch: "x86_64"
  });

  const expectedName = "vibex-server-0.2.0-linux-x86_64.tar.gz";
  const expectedTarball = join(outputDir, expectedName);
  assert.equal(result.tarball, expectedTarball);
  assert.equal(result.size, statSync(expectedTarball).size);
  assert.ok(result.size > 0);
  const actualDigest = createHash("sha256").update(readFileSync(expectedTarball)).digest("hex");
  assert.equal(result.sha256, actualDigest);
  assert.deepEqual(readdirSync(outputDir), [expectedName]);

  mkdirSync(extractDir, { recursive: true });
  execFileSync("tar", ["-xzf", expectedTarball, "-C", extractDir]);
  assert.deepEqual(readdirSync(extractDir), ["vibex-server"]);
  const extractedBinary = join(extractDir, "vibex-server");
  assert.deepEqual(readFileSync(extractedBinary), payload);
  assert.equal(statSync(extractedBinary).mode & 0o777, 0o755);
});

test("packageServerDevArchive stages under HOME/tmp outside outputDir, reserves nonce tempTarball, and cleans up on failure", (t) => {
  const workDir = makeTempDir(t);
  const fakeHome = join(workDir, "fake-home");
  const inputBinary = join(workDir, "server-bin");
  const outputDir = join(workDir, "out");
  const inspectingTar = join(workDir, "inspecting-tar.mjs");
  const recordedInfoFile = join(workDir, "recorded-info.json");
  writeFileSync(inputBinary, "binary-content");

  // Record the staging dir (-C) and reserved tempTarball (-czf), verify the
  // tempTarball was pre-reserved via `wx` before tar runs, then fail partway.
  writeFileSync(
    inspectingTar,
    `#!${process.execPath}
import { existsSync, writeFileSync } from "node:fs";
const stageIdx = process.argv.indexOf("-C");
const outIdx = process.argv.indexOf("-czf");
const stageDir = stageIdx !== -1 ? process.argv[stageIdx + 1] : null;
const tempTarball = outIdx !== -1 ? process.argv[outIdx + 1] : null;
const existedBeforeTar = tempTarball ? existsSync(tempTarball) : false;
if (tempTarball) {
  writeFileSync(tempTarball, "partial-corrupted-dev-tarball");
}
writeFileSync(
  ${JSON.stringify(recordedInfoFile)},
  JSON.stringify({ stageDir, tempTarball, existedBeforeTar }),
  "utf8"
);
process.exit(2);
`
  );
  chmodSync(inspectingTar, 0o755);

  assert.throws(() =>
    packageServerDevArchive({
      binary: inputBinary,
      output: outputDir,
      version: "0.2.0",
      system: "linux",
      arch: "x86_64",
      tarBin: inspectingTar,
      env: { TMPDIR: "", HOME: fakeHome }
    })
  );

  const info = JSON.parse(readFileSync(recordedInfoFile, "utf8"));
  const expectedStageBase = join(fakeHome, "tmp");
  assert.ok(
    info.stageDir.startsWith(expectedStageBase),
    `stage dir must live under HOME/tmp (${expectedStageBase}): ${info.stageDir}`
  );
  assert.ok(
    basename(info.stageDir).startsWith("vibex-stage-server-dev-"),
    `stage dir should use vibex-stage-server-dev- prefix: ${info.stageDir}`
  );
  assert.ok(
    !info.stageDir.startsWith(outputDir),
    `stage dir must live outside outputDir: ${info.stageDir}`
  );
  assert.equal(info.existedBeforeTar, true, "tempTarball must be reserved via wx before tar runs");
  assert.match(
    basename(info.tempTarball),
    /^vibex-server-0\.2\.0-linux-x86_64\.tar\.gz\.\d+\.\d+\.[0-9a-f]{12}\.tmp$/
  );

  // Both staging dir and reserved tempTarball must be removed in finally.
  assert.throws(() => statSync(info.stageDir), { code: "ENOENT" });
  assert.throws(() => statSync(info.tempTarball), { code: "ENOENT" });
  assert.deepEqual(readdirSync(outputDir), []);
});

test("packageServerDevArchive refuses to overwrite an existing directory target", (t) => {
  const workDir = makeTempDir(t);
  const inputBinary = join(workDir, "server-bin");
  const outputDir = join(workDir, "out");
  writeFileSync(inputBinary, "binary-content");

  const tarballName = "vibex-server-0.2.0-linux-x86_64.tar.gz";
  mkdirSync(join(outputDir, tarballName), { recursive: true });

  assert.throws(
    () =>
      packageServerDevArchive({
        binary: inputBinary,
        output: outputDir,
        version: "0.2.0",
        system: "linux",
        arch: "x86_64"
      }),
    /refusing to overwrite directory/
  );
  assert.deepEqual(readdirSync(outputDir), [tarballName]);
});
