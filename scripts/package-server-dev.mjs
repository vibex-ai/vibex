#!/usr/bin/env node
// Package a local `vibex-server` for the development/preview Remote-instances flow.
//
// The signed release manifest is the only artifact source RC, Stable, and
// signed release builds have, and it needs `VIBEX_UPDATE_PUBLIC_KEY` at compile
// time. A debug or unsigned preview build has no such key, so `apps/desktop`
// accepts a locally built tarball through `VIBEX_DEV_SERVER_ARTIFACT` instead
// (see `apps/desktop/src/ssh_connection/dev_artifact.rs`). This script builds
// that tarball and prints the environment it wants.
//
// The output is the same shape the release ships — a gzipped tar whose only
// top-level entry is `vibex-server` — because the remote install script and the
// upgrade transaction verify exactly that.
//
// Usage:
//   node scripts/package-server-dev.mjs                 # debug build, linux
//   node scripts/package-server-dev.mjs --release       # release build
//   node scripts/package-server-dev.mjs --target aarch64-unknown-linux-gnu
//
// Then, in the shell that runs `pnpm dev:desktop` or a preview build:
//   export VIBEX_DEV_SERVER_ARTIFACT=target/dev-server-artifacts/vibex-server-<version>-linux-<arch>.tar.gz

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
  statSync
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const OUTPUT = join(ROOT, "target", "dev-server-artifacts");
const TAR_TIMEOUT_MS = 120_000;
const HASH_CHUNK_BYTES = 64 * 1024;

const TARGET_ARCH = {
  "x86_64-unknown-linux-gnu": "x86_64",
  "aarch64-unknown-linux-gnu": "aarch64",
  "x86_64-apple-darwin": "x86_64",
  "aarch64-apple-darwin": "aarch64"
};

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

function parseArguments(argv) {
  const values = { release: false, target: undefined };
  for (let index = 0; index < argv.length; index += 1) {
    const flag = argv[index];
    if (flag === "--release") {
      values.release = true;
      continue;
    }
    if (flag === "--target") {
      const value = argv[index + 1];
      if (!value || value.startsWith("--")) fail("--target requires a value");
      values.target = value;
      index += 1;
      continue;
    }
    fail(`unknown argument ${flag}`);
  }
  return values;
}

// The workspace version is the version the desktop reports, and it is what the
// installer puts under `server/<version>/`; reading it from Cargo keeps the two
// from drifting.
function workspaceVersion() {
  const metadata = JSON.parse(
    execFileSync("cargo", ["metadata", "--locked", "--no-deps", "--format-version", "1"], {
      cwd: ROOT,
      encoding: "utf8",
      timeout: 30_000
    })
  );
  const desktop = metadata.packages.find((pkg) => pkg.name === "vibex-desktop");
  if (!desktop) fail("cargo metadata does not list vibex-desktop");
  return desktop.version;
}

export function packageServerDevArchive({
  binary,
  output = OUTPUT,
  version,
  system,
  arch,
  tarBin = "tar",
  timeoutMs = TAR_TIMEOUT_MS,
  env = process.env
}) {
  const binaryPath = resolve(binary);
  const outputDir = resolve(output);
  let binaryStat;
  try {
    binaryStat = statSync(binaryPath);
  } catch {
    fail(`the build did not produce ${binaryPath}`);
  }
  if (!binaryStat.isFile() || binaryStat.size === 0) {
    fail(`${binaryPath} is not a non-empty file`);
  }

  mkdirSync(outputDir, { recursive: true });
  const name = `vibex-server-${version}-${system}-${arch}.tar.gz`;
  const tarball = join(outputDir, name);
  assertNotDirectory(tarball);

  const nonce = `${process.pid}.${Date.now()}.${randomBytes(6).toString("hex")}`;
  const tempTarball = `${tarball}.${nonce}.tmp`;

  let stage;
  let reservedTempTarball = false;
  let sha256;
  let size;
  try {
    stage = mkdtempSync(join(resolveStageBaseDir(env), "vibex-stage-server-dev-"));
    closeSync(openSync(tempTarball, "wx"));
    reservedTempTarball = true;

    const staged = join(stage, "vibex-server");
    copyFileSync(binaryPath, staged);
    chmodSync(staged, 0o755);
    // One top-level file, normalised ownership: the remote install script
    // compares `tar -tzf` against exactly `vibex-server`.
    const tarArgs =
      process.platform === "darwin"
        ? ["-czf", tempTarball, "-C", stage, "vibex-server"]
        : [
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
          ];
    execFileSync(tarBin, tarArgs, {
      stdio: ["ignore", "ignore", "pipe"],
      timeout: timeoutMs
    });

    const tarballStat = lstatSync(tempTarball);
    if (!tarballStat.isFile() || tarballStat.size <= 0) {
      fail(`tar produced an empty archive at ${tempTarball}`);
    }
    size = tarballStat.size;
    sha256 = hashFileSha256(tempTarball);
    renameSync(tempTarball, tarball);
    reservedTempTarball = false;
  } finally {
    if (reservedTempTarball) {
      rmSync(tempTarball, { force: true });
    }
    if (stage) {
      rmSync(stage, { recursive: true, force: true });
    }
  }

  return {
    tarball,
    sha256,
    size
  };
}

function main(argv) {
  const { release, target } = parseArguments(argv);
  const version = workspaceVersion();
  const arch = target
    ? TARGET_ARCH[target]
    : TARGET_ARCH[
        `${process.arch === "arm64" ? "aarch64" : "x86_64"}-${process.platform === "darwin" ? "apple-darwin" : "unknown-linux-gnu"}`
      ];
  if (!arch) fail(`unsupported target ${target ?? `${process.platform}/${process.arch}`}`);
  if (process.platform !== "linux" && process.platform !== "darwin") {
    fail("the headless runtime only builds for linux and macOS");
  }
  const system = target
    ? target.includes("apple-darwin")
      ? "macos"
      : "linux"
    : process.platform === "darwin"
      ? "macos"
      : "linux";

  const cargoArgs = [
    "build",
    "-p",
    "vibex-server",
    "--locked",
    ...(release ? ["--release"] : []),
    ...(target ? ["--target", target] : [])
  ];
  console.log(`package-server-dev: cargo ${cargoArgs.join(" ")}`);
  execFileSync("cargo", cargoArgs, { cwd: ROOT, stdio: "inherit" });

  const profileDirectory = release ? "release" : "debug";
  const binary = join(
    ROOT,
    "target",
    ...(target ? [target] : []),
    profileDirectory,
    "vibex-server"
  );
  const { tarball, sha256, size } = packageServerDevArchive({
    binary,
    output: OUTPUT,
    version,
    system,
    arch
  });

  console.log("");
  console.log("packaged the development server artifact:");
  console.log(`  ${tarball}`);
  console.log(`  version ${version}  ${system}/${arch}  ${size} bytes  sha256 ${sha256}`);
  console.log("");
  console.log("point the debug or preview desktop at it before launching:");
  console.log(`  export VIBEX_DEV_SERVER_ARTIFACT=${tarball}`);
  console.log("or point at the directory when connecting to multiple OS/arch hosts (e.g. Linux + macOS):");
  console.log(`  export VIBEX_DEV_SERVER_ARTIFACT=${OUTPUT}`);
  console.log("");
  console.log("this override works in debug and unsigned preview builds; RC, Stable, and signed release builds keep using the signed manifest.");
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  try {
    main(process.argv.slice(2));
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    console.error(`package-server-dev: ${message}`);
    process.exitCode = 1;
  }
}
