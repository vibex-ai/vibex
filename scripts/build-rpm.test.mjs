#!/usr/bin/env node
// Regression tests for scripts/build-rpm.mjs (#49).
//
// Usage: node --test scripts/build-rpm.test.mjs

import assert from "node:assert/strict";
import test from "node:test";

import { rpmVersion } from "./build-rpm.mjs";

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
