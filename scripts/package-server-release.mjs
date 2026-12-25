#!/usr/bin/env node
// Package one checked headless server binary as a release asset.
//
// Output:
//   vibex-server-<version>-<os>-<arch>.tar.gz
//   vibex-server-<version>-<os>-<arch>.tar.gz.sha256
//
// The tarball contains exactly one top-level file named `vibex-server`, so the
// installer never has to guess a path. The archive is written with normalised
// ownership and timestamps to keep rebuilds comparable.
//
// Usage:
//   node scripts/package-server-release.mjs \
//     --version 0.2.0 --arch x86_64 --os linux \
//     --binary target/x86_64-unknown-linux-gnu/release/vibex-server \
//     --output target/server-artifacts

import { execFileSync } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import {
  chmodSync,
  closeSync,
  copyFileSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  openSync,
  readSync,
  renameSync,
  rmSync,
  statSync,
  writeFileSync
} from "node:fs";
import { tmpdir } from "node:os";
import { basename, join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

const ARCHES = new Set(["x86_64", "aarch64"]);
const SYSTEMS = new Set(["linux", "macos"]);
const TAR_TIMEOUT_MS = 120_000;
const HASH_CHUNK_BYTES = 64 * 1024;

function fail(message) {
  throw new Error(message);
}

function assertNotDirectory(targetPath) {
  let existingStat = null;
  try {
    existingStat = lstatSync(targetPath);
  } catch (error) {
    if (error?.code !== "ENOENT") {
      throw error;
    }
  }
  if (existingStat?.isDirectory()) {
    fail(`refusing to overwrite directory: ${targetPath}`);
  }
}

export function resolveStageBaseDir(env = process.env) {
  const preferred =
    env.TMPDIR?.trim() ||
    (env.HOME?.trim() ? join(env.HOME.trim(), "tmp") : tmpdir());
  mkdirSync(preferred, { recursive: true });
  return preferred;
}

export function hashFileSha256(filePath) {
  const hash = createHash("sha256");
  const buffer = Buffer.allocUnsafe(HASH_CHUNK_BYTES);
  const fd = openSync(filePath, "r");
  try {
    while (true) {
      const bytesRead = readSync(fd, buffer, 0, buffer.length, null);
      if (bytesRead === 0) {
        break;
      }
      hash.update(bytesRead === buffer.length ? buffer : buffer.subarray(0, bytesRead));
    }
  } finally {
    closeSync(fd);
  }
  return hash.digest("hex");
}

function validateReleaseOptions(values) {
  for (const required of ["version", "arch", "binary", "output"]) {
    if (!values[required]) fail(`--${required} is required`);
  }
  if (!/^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/.test(values.version)) {
    fail("--version is not a release version");
  }
  if (!ARCHES.has(values.arch)) {
    fail("--arch must be x86_64 or aarch64");
  }
  if (!SYSTEMS.has(values.os)) {
    fail("--os must be linux or macos");
  }
  return values;
}

function parseArguments(argv) {
  const values = { os: "linux" };
  for (let index = 0; index < argv.length; index += 1) {
    const flag = argv[index];
    const value = argv[index + 1];
    if (!flag.startsWith("--") || value === undefined) {
      fail(`invalid argument ${flag ?? ""}`.trim());
    }
    index += 1;
    const key = {
      "--version": "version",
      "--arch": "arch",
      "--os": "os",
      "--binary": "binary",
      "--output": "output"
    }[flag];
    if (!key) fail(`unknown argument ${flag}`);
    values[key] = value;
  }
  return validateReleaseOptions(values);
}

export function packageServerRelease({
  version,
  arch,
  os = "linux",
  binary,
  output,
  tarBin = "tar",
  timeoutMs = TAR_TIMEOUT_MS
}) {
  validateReleaseOptions({ version, arch, os, binary, output });
  const binaryPath = resolve(binary);
  const outputDir = resolve(output);
  let binaryStat;
  try {
    binaryStat = statSync(binaryPath);
  } catch {
    fail(`binary does not exist: ${binaryPath}`);
  }
  if (!binaryStat.isFile() || binaryStat.size === 0) {
    fail(`binary is not a non-empty file: ${binaryPath}`);
  }

  mkdirSync(outputDir, { recursive: true });
  const name = `vibex-server-${version}-${os}-${arch}.tar.gz`;
  const tarball = join(outputDir, name);
  const sha256Path = join(outputDir, `${name}.sha256`);
  assertNotDirectory(tarball);
  assertNotDirectory(sha256Path);

  const nonce = `${process.pid}.${Date.now()}.${randomBytes(6).toString("hex")}`;
  const tempTarball = `${tarball}.${nonce}.tmp`;
  const tempSha256 = `${sha256Path}.${nonce}.tmp`;

  let stage;
  let digest;
  let size;
  try {
    stage = mkdtempSync(join(resolveStageBaseDir(), `vibex-stage-server-${arch}-`));
    closeSync(openSync(tempTarball, "wx"));

    const stagedBinary = join(stage, "vibex-server");
    copyFileSync(binaryPath, stagedBinary);
    chmodSync(stagedBinary, 0o755);
    const tarArgs =
      os === "linux"
        ? [
            "--sort=name",
            "--mtime=@0",
            "--owner=0",
            "--group=0",
            "--numeric-owner",
            "-czf",
            tempTarball,
            "-C",
            stage,
            "vibex-server"
          ]
        : ["-czf", tempTarball, "-C", stage, "vibex-server"];
    execFileSync(tarBin, tarArgs, {
      stdio: ["ignore", "ignore", "pipe"],
      timeout: timeoutMs
    });

    const tarballStat = lstatSync(tempTarball);
    if (!tarballStat.isFile() || tarballStat.size <= 0) {
      fail(`packaged archive is empty: ${tempTarball}`);
    }
    size = tarballStat.size;
    digest = hashFileSha256(tempTarball);
    writeFileSync(tempSha256, `${digest}  ${basename(tarball)}\n`, {
      encoding: "utf8",
      flag: "wx"
    });
    renameSync(tempTarball, tarball);
    renameSync(tempSha256, sha256Path);
  } finally {
    if (stage) {
      rmSync(stage, { recursive: true, force: true });
    }
    rmSync(tempTarball, { force: true });
    rmSync(tempSha256, { force: true });
  }

  return {
    artifact: tarball,
    sha256: digest,
    size
  };
}

function main(argv) {
  const options = parseArguments(argv);
  const result = packageServerRelease(options);
  console.log(JSON.stringify(result, null, 2));
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  try {
    main(process.argv.slice(2));
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    console.error(`package-server-release: ${message}`);
    process.exitCode = 1;
  }
}
