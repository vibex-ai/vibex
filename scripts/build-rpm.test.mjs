#!/usr/bin/env node
// Regression tests for scripts/build-rpm.mjs (#49).
//
// Usage: node --test scripts/build-rpm.test.mjs

import assert from "node:assert/strict";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync
} from "node:fs";
import { join } from "node:path";
import test from "node:test";

import {
  copyFileAtomically,
  resolveTempBaseDir,
  rpmVersion,
  run
} from "./build-rpm.mjs";

function makeScratchDir(prefix) {
  return mkdtempSync(join(resolveTempBaseDir(), prefix));
}

test("rpmVersion handles stable and v-prefixed versions", () => {
  assert.equal(rpmVersion("0.2.0"), "0.2.0");
  assert.equal(rpmVersion("v0.2.0"), "0.2.0");
  assert.equal(rpmVersion("1.12.3"), "1.12.3");
});

test("rpmVersion keeps single-hyphen nightly and prerelease versions identical", () => {
  assert.equal(rpmVersion("0.1.15-nightly.1.20261213"), "0.1.15~nightly.1.20261213");
  assert.equal(rpmVersion("v0.1.15-nightly.1.20261213"), "0.1.15~nightly.1.20261213");
  assert.equal(rpmVersion("0.2.0-rc.1"), "0.2.0~rc.1");
});

test("rpmVersion normalizes multi-hyphen prerelease and build-metadata versions without hyphens", () => {
  assert.equal(rpmVersion("0.2.0-rc-1"), "0.2.0~rc_1");
  assert.equal(rpmVersion("0.2.0-alpha-2+exp.1"), "0.2.0~alpha_2+exp.1");
  assert.equal(rpmVersion("0.2.0-alpha-2+exp-1"), "0.2.0~alpha_2+exp_1");
  assert.equal(rpmVersion("v0.2.0-beta-1-hotfix-2+sha-abc123"), "0.2.0~beta_1_hotfix_2+sha_abc123");
  assert.equal(rpmVersion("0.2.0+build-1"), "0.2.0+build_1");
  assert.ok(!rpmVersion("0.2.0-rc-1").includes("-"));
});

test("rpmVersion rejects characters disallowed by rpmbuild", () => {
  for (const invalid of ["", "v", "0.2.0 rc1", "0.2.0:1", "0.2.0/rc", "0.2.0@1"]) {
    assert.throws(
      () => rpmVersion(invalid),
      /cannot express version .* as an RPM version/u,
      `expected ${JSON.stringify(invalid)} to be rejected`
    );
  }
});

test("resolveTempBaseDir prefers TMPDIR, then homedir()/tmp, falling back only when unavailable", () => {
  const scratch = makeScratchDir("vibex-build-rpm-test-");
  try {
    const explicitTmp = join(scratch, "explicit-tmp");
    const resolvedExplicit = resolveTempBaseDir({
      env: { TMPDIR: `  ${explicitTmp}  ` },
      getHomeDir: () => join(scratch, "unused-home"),
      getFallbackTmpDir: () => join(scratch, "unused-fallback")
    });
    assert.equal(resolvedExplicit, explicitTmp);
    assert.ok(existsSync(explicitTmp));

    const fakeHome = join(scratch, "home");
    const resolvedHomeTmp = resolveTempBaseDir({
      env: { TMPDIR: "   " },
      getHomeDir: () => fakeHome,
      getFallbackTmpDir: () => join(scratch, "unused-fallback")
    });
    assert.equal(resolvedHomeTmp, join(fakeHome, "tmp"));
    assert.ok(existsSync(resolvedHomeTmp));

    // When homedir()/tmp cannot be created as a directory (blocked by a regular file),
    // fall back cleanly to getFallbackTmpDir.
    const blockedHome = join(scratch, "blocked-home");
    mkdirSync(blockedHome, { recursive: true });
    writeFileSync(join(blockedHome, "tmp"), "not a directory\n");
    const fallbackDir = join(scratch, "fallback");
    const resolvedFallback = resolveTempBaseDir({
      env: {},
      getHomeDir: () => blockedHome,
      getFallbackTmpDir: () => fallbackDir
    });
    assert.equal(resolvedFallback, fallbackDir);
    assert.ok(existsSync(fallbackDir));

    const resolvedNoHome = resolveTempBaseDir({
      env: {},
      getHomeDir: () => {
        throw new Error("homedir unavailable");
      },
      getFallbackTmpDir: () => fallbackDir
    });
    assert.equal(resolvedNoHome, fallbackDir);
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
});

test("copyFileAtomically stages non-empty files, replaces cleanly, and cleans up on errors", () => {
  const scratch = makeScratchDir("vibex-build-rpm-copy-");
  try {
    const outDir = join(scratch, "out");
    const src1 = join(scratch, "pkg-v1.rpm");
    const src2 = join(scratch, "pkg-v2.rpm");
    const emptySrc = join(scratch, "pkg-empty.rpm");
    const dest = join(outDir, "vibex-0.2.0-1.x86_64.rpm");

    writeFileSync(src1, "rpm-payload-v1");
    writeFileSync(src2, "rpm-payload-v2-updated");
    writeFileSync(emptySrc, "");

    copyFileAtomically(src1, dest);
    assert.equal(readFileSync(dest, "utf8"), "rpm-payload-v1");
    assert.deepEqual(readdirSync(outDir), ["vibex-0.2.0-1.x86_64.rpm"]);

    // Atomic replacement leaves no leftover temp files.
    copyFileAtomically(src2, dest);
    assert.equal(readFileSync(dest, "utf8"), "rpm-payload-v2-updated");
    assert.deepEqual(readdirSync(outDir), ["vibex-0.2.0-1.x86_64.rpm"]);

    // Empty source file fails verification, preserves existing destination, and cleans up staged file.
    assert.throws(
      () => copyFileAtomically(emptySrc, dest),
      /staged RPM output is empty/u
    );
    assert.equal(readFileSync(dest, "utf8"), "rpm-payload-v2-updated");
    assert.deepEqual(readdirSync(outDir), ["vibex-0.2.0-1.x86_64.rpm"]);

    // Rename failure (destination is a directory) cleans up staged temp file.
    const dirDest = join(outDir, "occupied.rpm");
    mkdirSync(dirDest);
    assert.throws(() => copyFileAtomically(src2, dirDest));
    assert.deepEqual(
      readdirSync(outDir).sort(),
      ["occupied.rpm", "vibex-0.2.0-1.x86_64.rpm"]
    );
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
});

test("run enforces subprocess timeouts and surfaces timeout errors clearly", () => {
  const out = run(process.execPath, ["-e", "process.stdout.write('ok')"], {
    stdio: ["ignore", "pipe", "pipe"],
    timeoutMs: 5_000
  });
  assert.equal(out, "ok");

  assert.throws(
    () =>
      run(process.execPath, ["-e", "setTimeout(() => {}, 10_000)"], {
        stdio: ["ignore", "pipe", "pipe"],
        timeoutMs: 150
      }),
    /timed out after 150ms/u
  );
});
