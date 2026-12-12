#!/usr/bin/env node
// Inject an ephemeral Nightly version into workspace manifests for CI builds.
//
// Nightly builds never commit version bumps back to `vibex-ai/vibex`. Instead,
// every CI build job checks out the target commit and runs this script once
// before invoking `cargo --locked`, `package-desktop-release.mjs`, or mobile
// build scripts so compiled binaries, packages, and `Cargo.lock` agree on the
// exact Nightly version.

import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const DEFAULT_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const NIGHTLY_VERSION_PATTERN = /^\d+\.\d+\.\d+-nightly\.[1-9]\d?\.\d{8}$/u;

function fail(message) {
  throw new Error(message);
}

export function assertNightlyVersion(version) {
  if (!NIGHTLY_VERSION_PATTERN.test(version)) {
    fail(
      `invalid nightly version '${version}' (expected X.Y.Z-nightly.<1..99>.<YYYYMMDD>)`
    );
  }
}

export function parseWorkspaceMembers(cargoToml) {
  const match = /\[workspace\][\s\S]*?members\s*=\s*\[([\s\S]*?)\]/u.exec(cargoToml);
  if (!match) fail("root Cargo.toml has no [workspace] members array");
  const members = [];
  for (const entry of match[1].matchAll(/"([^"]+)"/gu)) {
    members.push(entry[1]);
  }
  if (members.length === 0) fail("root Cargo.toml [workspace].members is empty");
  return members;
}

export function updateCargoPackageToml(source, newVersion) {
  const lines = source.split(/\r?\n/u);
  let inPackage = false;
  let packageName = "";
  let updatedVersion = false;
  for (let index = 0; index < lines.length; index += 1) {
    const trimmed = lines[index].trim();
    if (/^\[[^\]]+\]$/u.test(trimmed)) {
      inPackage = trimmed === "[package]";
      continue;
    }
    if (!inPackage) continue;
    const nameMatch = /^name\s*=\s*"([^"]+)"/u.exec(trimmed);
    if (nameMatch) packageName = nameMatch[1];
    if (/^version\s*=\s*"[^"]+"/u.test(trimmed)) {
      lines[index] = lines[index].replace(
        /^(\s*version\s*=\s*)"[^"]+"/u,
        `$1"${newVersion}"`
      );
      updatedVersion = true;
    }
  }
  if (!packageName) fail("Cargo.toml [package] section is missing name");
  if (!updatedVersion) fail(`Cargo.toml for ${packageName} is missing [package].version`);
  const eol = source.includes("\r\n") ? "\r\n" : "\n";
  return { packageName, content: lines.join(eol) };
}

export function updateCargoLock(lockSource, memberNames, newVersion) {
  const eol = lockSource.includes("\r\n") ? "\r\n" : "\n";
  const blocks = lockSource.split(/\r?\n(?=\[\[package\]\])/u);
  let updatedCount = 0;
  const rewritten = blocks.map((block) => {
    if (!block.startsWith("[[package]]")) return block;
    const nameMatch = /^name\s*=\s*"([^"]+)"$/mu.exec(block);
    if (!nameMatch || !memberNames.has(nameMatch[1])) return block;
    if (/^source\s*=/mu.test(block)) return block;
    if (!/^version\s*=\s*"[^"]+"$/mu.test(block)) {
      fail(`Cargo.lock workspace package ${nameMatch[1]} is missing version`);
    }
    updatedCount += 1;
    return block.replace(/^version\s*=\s*"[^"]+"$/mu, `version = "${newVersion}"`);
  });
  if (updatedCount !== memberNames.size) {
    fail(
      `Cargo.lock updated ${updatedCount} workspace packages, expected ${memberNames.size}`
    );
  }
  return rewritten.join(eol);
}

function updateJsonVersion(filePath, newVersion) {
  const original = readFileSync(filePath, "utf8");
  const pattern = /("version"\s*:\s*)"[^"]+"/u;
  if (!pattern.test(original)) fail(`${filePath} is missing a "version" field`);
  writeFileSync(filePath, original.replace(pattern, `$1"${newVersion}"`), "utf8");
}

function updatePackagerToml(filePath, newVersion) {
  const original = readFileSync(filePath, "utf8");
  const pattern = /^(version\s*=\s*)"[^"]+"/mu;
  if (!pattern.test(original)) fail(`${filePath} is missing top-level version`);
  writeFileSync(filePath, original.replace(pattern, `$1"${newVersion}"`), "utf8");
}

function updateIosProjectYml(filePath, newVersion) {
  const original = readFileSync(filePath, "utf8");
  const pattern = /^(\s*MARKETING_VERSION:\s*)"[^"]+"/mu;
  if (!pattern.test(original)) fail(`${filePath} is missing MARKETING_VERSION`);
  writeFileSync(filePath, original.replace(pattern, `$1"${newVersion}"`), "utf8");
}

function updateAndroidGradle(filePath, newVersion) {
  const original = readFileSync(filePath, "utf8");
  const pattern = /(def\s+vibexVersionName\s*=\s*project\.findProperty\('vibexVersion'\)\s*\?:\s*)'[^']+'/u;
  if (!pattern.test(original)) fail(`${filePath} is missing vibexVersionName fallback`);
  writeFileSync(filePath, original.replace(pattern, `$1'${newVersion}'`), "utf8");
}

export function injectNightlyVersion(rootDir, version) {
  assertNightlyVersion(version);
  const rootCargoPath = join(rootDir, "Cargo.toml");
  const members = parseWorkspaceMembers(readFileSync(rootCargoPath, "utf8"));
  const memberNames = new Set();

  for (const member of members) {
    const manifestPath = join(rootDir, member, "Cargo.toml");
    const updated = updateCargoPackageToml(readFileSync(manifestPath, "utf8"), version);
    memberNames.add(updated.packageName);
    writeFileSync(manifestPath, updated.content, "utf8");
  }

  const lockPath = join(rootDir, "Cargo.lock");
  const updatedLock = updateCargoLock(readFileSync(lockPath, "utf8"), memberNames, version);
  writeFileSync(lockPath, updatedLock, "utf8");

  updateJsonVersion(join(rootDir, "package.json"), version);
  updatePackagerToml(join(rootDir, "apps", "desktop", "Packager.stable.toml"), version);
  updateJsonVersion(join(rootDir, "apps", "mobile", "nsh.json"), version);
  updateIosProjectYml(join(rootDir, "apps", "mobile", "ios", "project.yml"), version);
  updateAndroidGradle(
    join(rootDir, "apps", "mobile", "android", "app", "build.gradle"),
    version
  );

  return { memberCount: memberNames.size };
}

function parseArguments(argv) {
  const options = { version: "", root: DEFAULT_ROOT, selfTest: false, help: false };
  for (let index = 0; index < argv.length; index += 1) {
    const flag = argv[index];
    switch (flag) {
      case "--version": options.version = argv[++index] ?? ""; break;
      case "--root": options.root = resolve(argv[++index] ?? ""); break;
      case "--self-test": options.selfTest = true; break;
      case "--help":
      case "-h":
        options.help = true;
        break;
      default:
        fail(`unexpected argument: ${flag}`);
    }
  }
  return options;
}

function assert(condition, message) {
  if (!condition) fail(`self-test failed: ${message}`);
}

function runSelfTest() {
  const tmpBase = join(homedir(), "tmp");
  mkdirSync(tmpBase, { recursive: true });
  const sandbox = mkdtempSync(join(tmpBase, "vibex-inject-nightly-"));
  try {
    mkdirSync(join(sandbox, "apps", "desktop"), { recursive: true });
    mkdirSync(join(sandbox, "apps", "mobile", "ios"), { recursive: true });
    mkdirSync(join(sandbox, "apps", "mobile", "android", "app"), { recursive: true });
    mkdirSync(join(sandbox, "crates", "core"), { recursive: true });

    writeFileSync(
      join(sandbox, "Cargo.toml"),
      `[workspace]\nmembers = [\n  "apps/desktop",\n  "crates/core",\n]\n`
    );
    writeFileSync(
      join(sandbox, "apps", "desktop", "Cargo.toml"),
      `[package]\nname = "vibex-desktop"\nversion = "0.1.14"\n\n[dependencies]\nfoo = { version = "0.1.14" }\n`
    );
    writeFileSync(
      join(sandbox, "crates", "core", "Cargo.toml"),
      `[package]\nname = "vibex-core"\nversion = "0.1.14"\n`
    );
    writeFileSync(
      join(sandbox, "Cargo.lock"),
      [
        "version = 4",
        "",
        "[[package]]",
        'name = "external-crate"',
        'version = "0.1.14"',
        'source = "registry+https://github.com/rust-lang/crates.io-index"',
        "",
        "[[package]]",
        'name = "vibex-core"',
        'version = "0.1.14"',
        "",
        "[[package]]",
        'name = "vibex-desktop"',
        'version = "0.1.14"',
        ""
      ].join("\n")
    );
    writeFileSync(join(sandbox, "package.json"), '{\n  "name": "vibex",\n  "version": "0.1.14"\n}\n');
    writeFileSync(
      join(sandbox, "apps", "desktop", "Packager.stable.toml"),
      'name = "vibex-desktop"\nversion = "0.1.14"\nidentifier = "dev.vibex.desktop"\n'
    );
    writeFileSync(
      join(sandbox, "apps", "mobile", "nsh.json"),
      '{\n  "name": "Vibex",\n  "version": "0.1.14"\n}\n'
    );
    writeFileSync(
      join(sandbox, "apps", "mobile", "ios", "project.yml"),
      'settings:\n  base:\n    MARKETING_VERSION: "0.1.14"\n'
    );
    writeFileSync(
      join(sandbox, "apps", "mobile", "android", "app", "build.gradle"),
      "def vibexVersionName = project.findProperty('vibexVersion') ?: '0.1.14'\n"
    );

    const version = "0.1.15-nightly.3.20261215";
    const summary = injectNightlyVersion(sandbox, version);
    assert(summary.memberCount === 2, "updated both workspace members");

    const desktopCargo = readFileSync(join(sandbox, "apps", "desktop", "Cargo.toml"), "utf8");
    assert(desktopCargo.includes(`version = "${version}"`), "desktop package version updated");
    assert(
      desktopCargo.includes('foo = { version = "0.1.14" }'),
      "dependency version must not be touched"
    );

    const lock = readFileSync(join(sandbox, "Cargo.lock"), "utf8");
    assert(
      lock.includes('name = "external-crate"\nversion = "0.1.14"'),
      "external crate in Cargo.lock must stay unchanged"
    );
    assert(
      lock.includes(`name = "vibex-desktop"\nversion = "${version}"`),
      "workspace member in Cargo.lock updated"
    );
    assert(
      readFileSync(join(sandbox, "apps", "desktop", "Packager.stable.toml"), "utf8").includes(
        `version = "${version}"`
      ),
      "Packager.stable.toml updated"
    );
    assert(
      readFileSync(join(sandbox, "apps", "mobile", "ios", "project.yml"), "utf8").includes(
        `MARKETING_VERSION: "${version}"`
      ),
      "iOS project.yml updated"
    );
    assert(
      readFileSync(join(sandbox, "apps", "mobile", "android", "app", "build.gradle"), "utf8").includes(
        `'${version}'`
      ),
      "Android build.gradle fallback updated"
    );

    let rejected = false;
    try {
      assertNightlyVersion("0.1.15");
    } catch {
      rejected = true;
    }
    assert(rejected, "non-nightly version rejected");

    // Verify real workspace Cargo.toml parses cleanly without mutating anything.
    const realMembers = parseWorkspaceMembers(
      readFileSync(join(DEFAULT_ROOT, "Cargo.toml"), "utf8")
    );
    assert(realMembers.length >= 20, "real workspace members parsed");
    for (const member of realMembers) {
      assert(existsSync(join(DEFAULT_ROOT, member, "Cargo.toml")), `member exists: ${member}`);
    }

    console.log("inject-nightly-version self-test passed");
  } finally {
    rmSync(sandbox, { recursive: true, force: true });
  }
}

function main() {
  const options = parseArguments(process.argv.slice(2));
  if (options.help) {
    console.log(`Usage: node scripts/inject-nightly-version.mjs --version <X.Y.Z-nightly.seq.YYYYMMDD>

  --version <version>  Nightly version to inject into workspace manifests
  --root <dir>         Workspace root override (default: repo root)
  --self-test          Run unit tests in ~/tmp and exit`);
    return;
  }
  if (options.selfTest) {
    runSelfTest();
    return;
  }
  if (!options.version) fail("--version is required");
  const { memberCount } = injectNightlyVersion(options.root, options.version);
  console.log(
    `Injected Nightly version ${options.version} across ${memberCount} Cargo workspace members and packaging manifests`
  );
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  try {
    main();
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}
