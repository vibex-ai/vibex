#!/usr/bin/env node
// Self-test for scripts/release-contributors.mjs.
//
// The map this script writes decides which authors the release page can mention
// by `@`; a bot or a malformed login would render a broken credit, and a
// repeated email would cost an extra API call. These cases pin both rules.
//
// Usage: node scripts/release-contributors.test.mjs

import assert from "node:assert/strict";
import {
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import {
  collectContributors,
  uniqueAuthors,
  writeOutputAtomically
} from "./release-contributors.mjs";

// One commit per email is enough to resolve the account, and the range order is
// restored later by the composer. Newest-first output must keep the newest
// commit for each address.
const authors = uniqueAuthors(
  [
    "peatboy@outlook.com\tc3",
    "bet4@example.com\tc2",
    "peatboy@outlook.com\tc1",
    "Bet4@example.com\tc4"
  ].join("\n")
);
assert.deepEqual(
  authors,
  [
    { email: "bet4@example.com", sha: "c2" },
    { email: "peatboy@outlook.com", sha: "c3" }
  ],
  "repeated emails were not collapsed to one commit"
);

// A lookup failure or an unattributable commit only costs that author their
// mention; the rest of the map still ships. Bots never enter the map.
const logins = new Map([
  ["c1", "PeatBoy"],
  ["c2", "bet4"],
  ["c3", "github-actions[bot]"],
  ["c4", ""]
]);
const warned = [];
const rows = collectContributors({
  repository: "vibex-ai/vibex",
  authors: [
    { email: "peatboy@outlook.com", sha: "c1" },
    { email: "bet4@example.com", sha: "c2" },
    { email: "github-actions[bot]@users.noreply.github.com", sha: "c3" },
    { email: "missing@example.com", sha: "c4" },
    { email: "broken@example.com", sha: "c5" }
  ],
  lookup: (_repository, sha) => {
    if (sha === "c5") throw new Error("commit is not on GitHub");
    return logins.get(sha);
  },
  warn: (message) => warned.push(message)
});
assert.deepEqual(
  rows,
  ["peatboy@outlook.com\tPeatBoy", "bet4@example.com\tbet4"],
  "the email-to-login map does not name exactly the resolved people"
);
assert.equal(warned.length, 3, "a lookup failure, a bot and an unattributed commit must each warn");
assert.ok(warned.some((message) => message.includes("github-actions[bot]")), "the bot was not reported");
assert.ok(warned.some((message) => message.includes("missing@example.com")), "the unattributed author was not reported");
assert.ok(warned.some((message) => message.includes("broken@example.com")), "the failed lookup was not reported");

// writeOutputAtomically creates missing parent directories, replaces existing
// content atomically, and never leaves `.tmp` files behind (including on error).
const tempRoot = process.env.TMPDIR || tmpdir();
mkdirSync(tempRoot, { recursive: true });
const workDir = mkdtempSync(join(tempRoot, "vibex-release-contributors-test-"));
try {
  const nestedDir = join(workDir, "nested", "release-body");
  const outputPath = join(nestedDir, "contributors.txt");

  writeOutputAtomically(outputPath, "peatboy@outlook.com\tPeatBoy\n");
  assert.equal(
    readFileSync(outputPath, "utf8"),
    "peatboy@outlook.com\tPeatBoy\n",
    "writeOutputAtomically did not write initial content"
  );
  assert.deepEqual(
    readdirSync(nestedDir),
    ["contributors.txt"],
    "writeOutputAtomically left temporary files behind after initial write"
  );

  writeOutputAtomically(outputPath, "bet4@example.com\tbet4\n");
  assert.equal(
    readFileSync(outputPath, "utf8"),
    "bet4@example.com\tbet4\n",
    "writeOutputAtomically did not atomically replace existing content"
  );
  assert.deepEqual(
    readdirSync(nestedDir),
    ["contributors.txt"],
    "writeOutputAtomically left temporary files behind after overwrite"
  );

  const blockingDir = join(nestedDir, "blocking-dir");
  mkdirSync(blockingDir, { recursive: true });
  assert.throws(
    () => writeOutputAtomically(blockingDir, "should-fail\n"),
    "writeOutputAtomically must fail when target path is a directory"
  );
  assert.ok(
    !readdirSync(nestedDir).some((entry) => entry.endsWith(".tmp")),
    "writeOutputAtomically must remove its temporary file when rename fails"
  );

  // Predictable PID-based symlink trap and symlinked target path must never clobber targets.
  if (process.platform !== "win32") {
    const sentinel = join(workDir, "sentinel.txt");
    writeFileSync(sentinel, "untouched\n", "utf8");

    const predictableTrap = `${outputPath}.${process.pid}.tmp`;
    symlinkSync(sentinel, predictableTrap);
    writeOutputAtomically(outputPath, "alice@example.com\talice\n");
    assert.equal(
      readFileSync(sentinel, "utf8"),
      "untouched\n",
      "nonce-unique wx temp files must never write through a predictable .pid.tmp symlink"
    );
    assert.equal(
      readFileSync(outputPath, "utf8"),
      "alice@example.com\talice\n",
      "outputPath must contain the new content"
    );
    rmSync(predictableTrap, { force: true });

    const symlinkTarget = join(nestedDir, "symlink-target.txt");
    symlinkSync(sentinel, symlinkTarget);
    writeOutputAtomically(symlinkTarget, "bob@example.com\tbob\n");
    assert.equal(
      readFileSync(sentinel, "utf8"),
      "untouched\n",
      "atomic rename must replace a symlink target without modifying its referent"
    );
    assert.ok(
      lstatSync(symlinkTarget).isFile() && !lstatSync(symlinkTarget).isSymbolicLink(),
      "replaced target must be a regular file"
    );
    assert.equal(readFileSync(symlinkTarget, "utf8"), "bob@example.com\tbob\n");
  }
} finally {
  rmSync(workDir, { recursive: true, force: true });
}

console.log("release-contributors self-test passed");
