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
import { createHash } from "node:crypto";
import {
  chmodSync,
  copyFileSync,
  mkdirSync,
  readFileSync,
  renameSync,
  rmSync,
  statSync,
  writeFileSync
} from "node:fs";
import { basename, join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

const ARCHES = new Set(["x86_64", "aarch64"]);
const SYSTEMS = new Set(["linux", "macos"]);
const TAR_TIMEOUT_MS = 120_000;

function fail(message) {
  throw new Error(message);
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
  const stage = join(outputDir, `.stage-server-${arch}-${process.pid}`);
  const tempTarball = `${tarball}.${process.pid}.tmp`;
  const tempSha256 = `${sha256Path}.${process.pid}.tmp`;
  rmSync(stage, { recursive: true, force: true });
  rmSync(tempTarball, { force: true });
  rmSync(tempSha256, { force: true });
  mkdirSync(stage, { recursive: true });

  let digest;
  let size;
  try {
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

    const tarballStat = statSync(tempTarball);
    if (!tarballStat.isFile() || tarballStat.size <= 0) {
      fail(`packaged archive is empty: ${tempTarball}`);
    }
    size = tarballStat.size;
    digest = createHash("sha256").update(readFileSync(tempTarball)).digest("hex");
    writeFileSync(tempSha256, `${digest}  ${basename(tarball)}\n`);
    renameSync(tempTarball, tarball);
    renameSync(tempSha256, sha256Path);
  } finally {
    rmSync(stage, { recursive: true, force: true });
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
