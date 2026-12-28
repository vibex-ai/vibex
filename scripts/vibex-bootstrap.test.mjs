#!/usr/bin/env node
// Regression tests for scripts/vibex-bootstrap.sh (#47).
//
// Usage: node --test scripts/vibex-bootstrap.test.mjs

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  chmodSync,
  existsSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const SCRIPT_PATH = "./scripts/vibex-bootstrap.sh";

function runSh(snippet, args = [], extraEnv = {}) {
  return spawnSync("sh", ["-s", "--", ...args], {
    cwd: ROOT,
    encoding: "utf8",
    input: snippet,
    shell: false,
    env: {
      ...process.env,
      VIBEX_BOOTSTRAP_SOURCE_ONLY: "1",
      ...extraEnv
    }
  });
}

function makeTempDir(prefix = "vibex-bootstrap-test-") {
  return mkdtempSync(join(tmpdir(), prefix));
}

function futureExpiryMs(offsetMs = 10 * 60 * 1000) {
  return Date.now() + offsetMs;
}

test("vibex-bootstrap.sh passes POSIX sh syntax check and --help", () => {
  const syntax = spawnSync("sh", ["-n", SCRIPT_PATH], { cwd: ROOT, encoding: "utf8" });
  assert.equal(syntax.status, 0, syntax.stderr);

  const help = spawnSync("sh", [SCRIPT_PATH, "--help"], { cwd: ROOT, encoding: "utf8" });
  assert.equal(help.status, 0, help.stderr);
  assert.match(help.stdout, /usage: sh vibex-bootstrap\.sh/u);
});

test("append_authorized_key ensures a trailing newline before appending without corrupting existing keys", () => {
  const dir = makeTempDir();
  try {
    const existingKey = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIExistingKeyBlob existing@host";
    const desktopKey = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIDesktopKeyBlob";
    const snippet = `. "$1"\nappend_authorized_key "$2" "$3"`;

    // 1. Existing file missing a trailing newline must receive a newline first.
    const noNewline = join(dir, "authorized_keys_no_nl");
    writeFileSync(noNewline, existingKey);
    let result = runSh(snippet, [SCRIPT_PATH, noNewline, desktopKey]);
    assert.equal(result.status, 0, result.stderr);
    assert.equal(
      readFileSync(noNewline, "utf8"),
      `${existingKey}\n${desktopKey} vibex:desktop\n`
    );

    // 2. Existing file ending with a trailing space (and no newline) must still get a newline.
    const trailingSpace = join(dir, "authorized_keys_space");
    writeFileSync(trailingSpace, `${existingKey} `);
    result = runSh(snippet, [SCRIPT_PATH, trailingSpace, desktopKey]);
    assert.equal(result.status, 0, result.stderr);
    assert.equal(
      readFileSync(trailingSpace, "utf8"),
      `${existingKey} \n${desktopKey} vibex:desktop\n`
    );

    // 3. Existing file already ending with a newline must not gain an extra blank line.
    const withNewline = join(dir, "authorized_keys_with_nl");
    writeFileSync(withNewline, `${existingKey}\n`);
    result = runSh(snippet, [SCRIPT_PATH, withNewline, desktopKey]);
    assert.equal(result.status, 0, result.stderr);
    assert.equal(
      readFileSync(withNewline, "utf8"),
      `${existingKey}\n${desktopKey} vibex:desktop\n`
    );

    // 4. Empty file must not receive a leading blank line.
    const emptyFile = join(dir, "authorized_keys_empty");
    writeFileSync(emptyFile, "");
    result = runSh(snippet, [SCRIPT_PATH, emptyFile, desktopKey]);
    assert.equal(result.status, 0, result.stderr);
    assert.equal(readFileSync(emptyFile, "utf8"), `${desktopKey} vibex:desktop\n`);

    // 5. Re-running with the same key blob is idempotent.
    result = runSh(snippet, [SCRIPT_PATH, noNewline, desktopKey]);
    assert.equal(result.status, 0, result.stderr);
    assert.equal(
      readFileSync(noNewline, "utf8"),
      `${existingKey}\n${desktopKey} vibex:desktop\n`
    );
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("bootstrap token replay is tracked per nonce and allows subsequent valid tokens", () => {
  const dir = makeTempDir();
  try {
    const stateRoot = join(dir, "var-lib-vibex");
    const legacyMarker = join(stateRoot, "bootstrap-token-used");
    const stateDir = join(stateRoot, "bootstrap-tokens");
    const runTokenFlow = (token) =>
      runSh(
        `. "$1"
TOKEN_STATE_ROOT="$2"
LEGACY_TOKEN_MARKER="$3"
TOKEN_STATE_DIR="$4"
validate_bootstrap_token "$5"
record_bootstrap_token "$5"`,
        [SCRIPT_PATH, stateRoot, legacyMarker, stateDir, token]
      );

    const expiry1 = futureExpiryMs();
    const nonce1 = "0123456789abcdef0123456789abcdef";
    const token1 = `v1.${expiry1}.${nonce1}`;

    // First use succeeds and creates a 0600 marker in a 0700 directory.
    let result = runTokenFlow(token1);
    assert.equal(result.status, 0, result.stderr);
    const marker1 = join(stateDir, nonce1);
    assert.equal(existsSync(marker1), true);
    assert.equal(readFileSync(marker1, "utf8"), `${token1}\n`);
    assert.equal(statSync(stateRoot).mode & 0o777, 0o700);
    assert.equal(statSync(stateDir).mode & 0o777, 0o700);
    assert.equal(statSync(marker1).mode & 0o777, 0o600);

    // Replaying the exact same token fails.
    result = runTokenFlow(token1);
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /this bootstrap token was already used/u);

    // Replaying the same nonce with a different expiry also fails.
    result = runTokenFlow(`v1.${futureExpiryMs(15 * 60 * 1000)}.${nonce1}`);
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /this bootstrap token was already used/u);

    // A fresh valid token with a new nonce succeeds on the same host.
    const nonce2 = "AbCd_0123-EfGh_4567-IjKl_8901";
    const token2 = `v1.${futureExpiryMs()}.${nonce2}`;
    result = runTokenFlow(token2);
    assert.equal(result.status, 0, result.stderr);
    const marker2 = join(stateDir, nonce2);
    assert.equal(existsSync(marker2), true);
    assert.equal(readFileSync(marker2, "utf8"), `${token2}\n`);

    // Replaying the second token fails.
    result = runTokenFlow(token2);
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /this bootstrap token was already used/u);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("legacy bootstrap-token-used rejects exact replay without blocking fresh nonces", () => {
  const dir = makeTempDir();
  try {
    const stateRoot = join(dir, "var-lib-vibex");
    const legacyMarker = join(stateRoot, "bootstrap-token-used");
    const stateDir = join(stateRoot, "bootstrap-tokens");
    const legacyToken = `v1.${futureExpiryMs()}.legacy_nonce_0123456789`;
    const freshToken = `v1.${futureExpiryMs()}.fresh_nonce_0123456789`;

    // Seed legacy marker file as previous script versions wrote it.
    const seed = runSh(`install -d -m 700 "$1"`, [stateRoot]);
    assert.equal(seed.status, 0, seed.stderr);
    writeFileSync(legacyMarker, `${legacyToken}\n`);
    chmodSync(legacyMarker, 0o600);

    const validate = (token) =>
      runSh(
        `. "$1"
TOKEN_STATE_ROOT="$2"
LEGACY_TOKEN_MARKER="$3"
TOKEN_STATE_DIR="$4"
validate_bootstrap_token "$5"`,
        [SCRIPT_PATH, stateRoot, legacyMarker, stateDir, token]
      );

    // Replaying the legacy token is rejected.
    let result = validate(legacyToken);
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /this bootstrap token was already used/u);

    // A fresh token with a new nonce is accepted despite the legacy marker existing.
    result = validate(freshToken);
    assert.equal(result.status, 0, result.stderr);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("validate_bootstrap_token enforces nonce character set, length bounds, and expiry", () => {
  const dir = makeTempDir();
  try {
    const stateRoot = join(dir, "var-lib-vibex");
    const legacyMarker = join(stateRoot, "bootstrap-token-used");
    const stateDir = join(stateRoot, "bootstrap-tokens");
    const validate = (token) =>
      runSh(
        `. "$1"
TOKEN_STATE_ROOT="$2"
LEGACY_TOKEN_MARKER="$3"
TOKEN_STATE_DIR="$4"
validate_bootstrap_token "$5"`,
        [SCRIPT_PATH, stateRoot, legacyMarker, stateDir, token]
      );

    const expiry = futureExpiryMs();

    // Boundary valid lengths: 16 and 128 characters.
    assert.equal(validate(`v1.${expiry}.${"a".repeat(16)}`).status, 0);
    assert.equal(validate(`v1.${expiry}.${"Z".repeat(128)}`).status, 0);

    // Too short (15) and too long (129).
    let res = validate(`v1.${expiry}.${"a".repeat(15)}`);
    assert.notEqual(res.status, 0);
    assert.match(res.stderr, /--token nonce is too short/u);

    res = validate(`v1.${expiry}.${"a".repeat(129)}`);
    assert.notEqual(res.status, 0);
    assert.match(res.stderr, /--token nonce is too long/u);

    // Path traversal, extra dots, spaces, and shell metacharacters are rejected.
    for (const badNonce of [
      "../../etc/passwd1234",
      "../0123456789abcdef",
      "foo/bar0123456789ab",
      "foo.bar0123456789ab",
      "extra.0123456789abcdef",
      "01234567 89abcdef",
      "01234567;89abcdef",
      "01234567$(id)abcd",
      "0123456789abcdef\n"
    ]) {
      res = validate(`v1.${expiry}.${badNonce}`);
      assert.notEqual(res.status, 0, `expected nonce ${JSON.stringify(badNonce)} to fail`);
      assert.match(res.stderr, /--token nonce is invalid/u);
    }

    // Expired token, overlong TTL, non-numeric expiry, and wrong prefix.
    res = validate(`v1.${Date.now() - 60_000}.${"a".repeat(32)}`);
    assert.notEqual(res.status, 0);
    assert.match(res.stderr, /--token has expired/u);

    res = validate(`v1.${Date.now() + 7_200_000}.${"a".repeat(32)}`);
    assert.notEqual(res.status, 0);
    assert.match(res.stderr, /--token TTL is too long/u);

    res = validate(`v1.notanumber.${"a".repeat(32)}`);
    assert.notEqual(res.status, 0);
    assert.match(res.stderr, /--token expiry is invalid/u);

    res = validate(`v2.${expiry}.${"a".repeat(32)}`);
    assert.notEqual(res.status, 0);
    assert.match(res.stderr, /--token is not a Vibex bootstrap token/u);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
