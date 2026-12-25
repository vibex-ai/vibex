#!/usr/bin/env node
// Tests for scripts/sync-model-catalog.mjs atomic write hardening (#286).
//
// Usage: node --test scripts/sync-model-catalog.test.mjs

import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import process from "node:process";
import test from "node:test";

import { writeFileAtomic } from "./sync-model-catalog.mjs";

function makeTempDir(t) {
  const tempRoot =
    process.env.TMPDIR?.trim() ||
    (process.env.HOME?.trim() ? join(process.env.HOME.trim(), "tmp") : tmpdir());
  mkdirSync(tempRoot, { recursive: true });
  const dir = mkdtempSync(join(tempRoot, "vibex-sync-model-catalog-test-"));
  t.after(() => {
    rmSync(dir, { recursive: true, force: true });
  });
  return dir;
}

test("writeFileAtomic writes and replaces target files cleanly with zero leftover temps", (t) => {
  const dir = makeTempDir(t);
  const target = join(dir, "models-dev-bundled.json");

  writeFileAtomic(target, '{"v":1}\n');
  assert.equal(readFileSync(target, "utf8"), '{"v":1}\n');
  assert.deepEqual(readdirSync(dir), ["models-dev-bundled.json"]);

  writeFileAtomic(target, '{"v":2}\n');
  assert.equal(readFileSync(target, "utf8"), '{"v":2}\n');
  assert.deepEqual(readdirSync(dir), ["models-dev-bundled.json"]);
});

test("writeFileAtomic refuses to overwrite an existing directory without leaving temp files", (t) => {
  const dir = makeTempDir(t);
  const targetDir = join(dir, "models-dev-bundled.json");
  mkdirSync(targetDir);

  assert.throws(
    () => writeFileAtomic(targetDir, '{"v":1}\n'),
    /refusing to overwrite directory/
  );
  assert.deepEqual(readdirSync(dir), ["models-dev-bundled.json"]);
});
