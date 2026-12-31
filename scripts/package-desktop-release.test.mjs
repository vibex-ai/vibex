#!/usr/bin/env node
// Regression tests for scripts/package-desktop-release.mjs (#327).
//
// Usage: node --test scripts/package-desktop-release.test.mjs

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  chmodSync,
  copyFileSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  readlinkSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync
} from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import process from "node:process";
import test from "node:test";

import {
  ensureLinuxAppRun,
  stageWindowsBinaries,
  withoutBinary
} from "./package-desktop-release.mjs";
import { buildChannelCargoArgs, resolveWindowsLldLink } from "./build-channel.mjs";
import { ensureMacosMulticallLinks } from "./sign-macos-app.mjs";

const VALID_ELF_PAYLOAD = Buffer.concat([
  Buffer.from([0x7f, 0x45, 0x4c, 0x46]),
  Buffer.from("valid-apprun-elf-payload")
]);

function resolveTestTempRoot() {
  const preferred = process.env.TMPDIR?.trim() || join(homedir(), "tmp");
  mkdirSync(preferred, { recursive: true, mode: 0o700 });
  return preferred;
}

function createTempCache(t) {
  const dir = mkdtempSync(join(resolveTestTempRoot(), "vibex-apprun-test-"));
  t.after(() => {
    rmSync(dir, { recursive: true, force: true });
  });
  const toolsDir = join(dir, ".cargo-packager", "AppImage");
  mkdirSync(toolsDir, { recursive: true });
  return { cacheRoot: dir, toolsDir, appRunPath: join(toolsDir, "AppRun-x86_64") };
}

function assertHardenedCurlArgs(command, args, expectedUrl) {
  assert.equal(command, "curl");
  const protoIdx = args.indexOf("--proto");
  assert.notEqual(protoIdx, -1, "curl must pass --proto");
  assert.equal(args[protoIdx + 1], "=https", "curl must enforce =https protocol");
  assert.ok(args.includes("--tlsv1.2"), "curl must enforce --tlsv1.2");
  const maxSizeIdx = args.indexOf("--max-filesize");
  assert.notEqual(maxSizeIdx, -1, "curl must pass --max-filesize");
  assert.equal(args[maxSizeIdx + 1], "33554432", "curl must cap download at 32 MiB");
  assert.equal(args[args.length - 1], expectedUrl);
  const outIdx = args.indexOf("-o");
  assert.notEqual(outIdx, -1, "curl must write to a staging temp file via -o");
  return args[outIdx + 1];
}

test("ensureLinuxAppRun skips curl when a valid regular ELF AppRun-x86_64 already exists and ensures 0o755", (t) => {
  const { cacheRoot, appRunPath } = createTempCache(t);
  writeFileSync(appRunPath, VALID_ELF_PAYLOAD);
  chmodSync(appRunPath, 0o644);

  let curlCalls = 0;
  const resolved = ensureLinuxAppRun("x86_64", {
    cacheRoot,
    runCommand: () => {
      curlCalls += 1;
    }
  });

  assert.equal(resolved, appRunPath);
  assert.equal(curlCalls, 0, "valid cached ELF must skip curl");
  assert.equal(statSync(appRunPath).mode & 0o777, 0o755);
  assert.deepEqual(readFileSync(appRunPath), VALID_ELF_PAYLOAD);
});

test("ensureLinuxAppRun self-heals a corrupted or truncated cached AppRun with hardened curl", (t) => {
  for (const corrupted of [Buffer.from("not-an-elf-file"), Buffer.from([0x7f, 0x45])]) {
    const { cacheRoot, toolsDir, appRunPath } = createTempCache(t);
    writeFileSync(appRunPath, corrupted);
    chmodSync(appRunPath, 0o644);

    const url = "https://example.invalid/AppRun-x86_64";
    const invocations = [];
    const resolved = ensureLinuxAppRun("x86_64", {
      cacheRoot,
      url,
      runCommand: (command, args) => {
        invocations.push({ command, args });
        const tempPath = assertHardenedCurlArgs(command, args, url);
        writeFileSync(tempPath, VALID_ELF_PAYLOAD);
      }
    });

    assert.equal(resolved, appRunPath);
    assert.equal(invocations.length, 1);
    const stats = lstatSync(appRunPath);
    assert.equal(stats.isSymbolicLink(), false);
    assert.equal(stats.isFile(), true);
    assert.equal(stats.mode & 0o777, 0o755);
    assert.deepEqual(readFileSync(appRunPath), VALID_ELF_PAYLOAD);
    assert.deepEqual(readdirSync(toolsDir), ["AppRun-x86_64"]);
  }
});

test("ensureLinuxAppRun replaces a symlinked AppRun without modifying the symlink target", (t) => {
  const { cacheRoot, toolsDir, appRunPath } = createTempCache(t);
  const targetPath = join(cacheRoot, "sensitive-target.bin");
  writeFileSync(targetPath, VALID_ELF_PAYLOAD);
  chmodSync(targetPath, 0o600);
  symlinkSync(targetPath, appRunPath);

  const url = "https://example.invalid/AppRun-x86_64";
  const invocations = [];
  ensureLinuxAppRun("x86_64", {
    cacheRoot,
    url,
    runCommand: (command, args) => {
      invocations.push({ command, args });
      const tempPath = assertHardenedCurlArgs(command, args, url);
      writeFileSync(tempPath, VALID_ELF_PAYLOAD);
    }
  });

  assert.equal(invocations.length, 1, "symlinked AppRun must be replaced via fresh download");
  assert.equal(
    statSync(targetPath).mode & 0o777,
    0o600,
    "symlink target permissions must never be modified"
  );
  const installed = lstatSync(appRunPath);
  assert.equal(installed.isSymbolicLink(), false);
  assert.equal(installed.isFile(), true);
  assert.equal(installed.mode & 0o777, 0o755);
  assert.deepEqual(readdirSync(toolsDir), ["AppRun-x86_64"]);
});

test("ensureLinuxAppRun rejects a non-ELF download and cleans up its temporary staging file", (t) => {
  const { cacheRoot, toolsDir, appRunPath } = createTempCache(t);
  const url = "https://example.invalid/AppRun-x86_64";

  assert.throws(
    () =>
      ensureLinuxAppRun("x86_64", {
        cacheRoot,
        url,
        runCommand: (command, args) => {
          const tempPath = assertHardenedCurlArgs(command, args, url);
          writeFileSync(tempPath, Buffer.from("<html>blocked</html>"));
        }
      }),
    /not a valid ELF executable/
  );

  assert.equal(
    readdirSync(toolsDir).length,
    0,
    "failed download must not leave AppRun or temporary .AppRun-* staging files behind"
  );
  assert.throws(() => lstatSync(appRunPath), { code: "ENOENT" });
});

test("desktop packaging registers vibex:// custom URL scheme across macOS, Windows, and Linux", () => {
  const root = join(import.meta.dirname, "..");
  const packagerToml = readFileSync(join(root, "apps/desktop/Packager.toml"), "utf8");
  assert.match(packagerToml, /\[\[deepLinkProtocols\]\]/);
  assert.match(packagerToml, /schemes\s*=\s*\[\s*"vibex"\s*\]/);
  assert.match(
    packagerToml,
    /^\s*role\s*=\s*"viewer"\s*$/m,
    "cargo-packager expects camelCase BundleTypeRole variant `viewer` (not `Viewer`)"
  );

  const nsis = readFileSync(join(root, "apps/desktop/packaging/nsis/installer.nsi"), "utf8");
  const nsisCode = nsis
    .split("\n")
    .filter((line) => !line.trimStart().startsWith(";"))
    .join("\n");
  assert.ok(
    !nsisCode.includes("${BUNDLEID}"),
    "NSIS deep-link template must use defined ${IDENTIFIER} instead of undefined ${BUNDLEID}"
  );
  assert.match(
    nsisCode,
    /WriteRegStr SHCTX "Software\\Classes\\\\\{\{protocol\}\}" "" "URL:\$\{IDENTIFIER\} protocol"/
  );
  assert.match(nsisCode, /\$\{If\} \$R7 ==/);

  const macosSign = readFileSync(join(root, "scripts/sign-macos-app.mjs"), "utf8");
  assert.match(macosSign, /ensureMacosUrlScheme\(app, "vibex"\)/);
  assert.match(macosSign, /CFBundleURLTypes/);

  for (const desktopFile of [
    "apps/desktop/packaging/dev.vibex.desktop.desktop",
    "apps/desktop/packaging/dev.vibex.desktop.preview.desktop",
    "apps/desktop/packaging/dev.vibex.desktop.rc.desktop"
  ]) {
    const content = readFileSync(join(root, desktopFile), "utf8");
    assert.match(content, /^Exec=.*%u$/m, `${desktopFile} must pass %u to vibex-desktop`);
    assert.match(
      content,
      /^MimeType=.*x-scheme-handler\/vibex;/m,
      `${desktopFile} must register x-scheme-handler/vibex`
    );
  }
});

test("withoutBinary removes the standalone vibex binary for macOS while preserving main binary and deepLinkProtocols", () => {
  const root = join(import.meta.dirname, "..");
  const packagerToml = readFileSync(join(root, "apps/desktop/Packager.toml"), "utf8");
  const stripped = withoutBinary(packagerToml, "vibex");

  assert.match(stripped, /path\s*=\s*"vibex-desktop"/);
  assert.doesNotMatch(stripped, /path\s*=\s*"vibex"/);
  assert.match(stripped, /\[\[deepLinkProtocols\]\]/);
  assert.match(stripped, /schemes\s*=\s*\[\s*"vibex"\s*\]/);
  assert.throws(() => withoutBinary(stripped, "vibex"), /missing binary vibex/);
});

test("ensureMacosMulticallLinks maintains a relative Contents/MacOS/vibex symlink", (t) => {
  const scratch = mkdtempSync(join(resolveTestTempRoot(), "vibex-macos-multicall-test-"));
  t.after(() => {
    rmSync(scratch, { recursive: true, force: true });
  });
  const app = join(scratch, "Vibex.app");
  const macosDir = join(app, "Contents", "MacOS");
  mkdirSync(macosDir, { recursive: true });
  writeFileSync(join(macosDir, "vibex-desktop"), "fake-mach-o");

  assert.equal(ensureMacosMulticallLinks(app, "vibex-desktop"), true);
  const linkPath = join(macosDir, "vibex");
  assert.equal(lstatSync(linkPath).isSymbolicLink(), true);
  assert.equal(readlinkSync(linkPath), "vibex-desktop");

  // Idempotent on repeat runs.
  assert.equal(ensureMacosMulticallLinks(app, "vibex-desktop"), false);

  // Replaces a stale regular file or broken symlink cleanly.
  rmSync(linkPath, { force: true });
  writeFileSync(linkPath, "stale-binary");
  assert.equal(ensureMacosMulticallLinks(app, "vibex-desktop"), true);
  assert.equal(lstatSync(linkPath).isSymbolicLink(), true);
  assert.equal(readlinkSync(linkPath), "vibex-desktop");
});

test("Linux multicall vibex and vibex-tui launchers forward to vibex-desktop and prefer Nix wrapped ELF", (t) => {
  if (process.platform === "win32") return;
  const root = join(import.meta.dirname, "..");
  const scratch = mkdtempSync(join(resolveTestTempRoot(), "vibex-linux-launcher-test-"));
  t.after(() => {
    rmSync(scratch, { recursive: true, force: true });
  });
  const binDir = join(scratch, "bin");
  mkdirSync(binDir, { recursive: true });

  const vibexLauncher = join(binDir, "vibex");
  const tuiLauncher = join(binDir, "vibex-tui");
  copyFileSync(join(root, "apps/desktop/packaging/vibex"), vibexLauncher);
  copyFileSync(join(root, "apps/desktop/packaging/vibex-tui"), tuiLauncher);
  chmodSync(vibexLauncher, 0o755);
  chmodSync(tuiLauncher, 0o755);

  const desktopStub = join(binDir, "vibex-desktop");
  writeFileSync(desktopStub, '#!/bin/sh\nprintf "desktop:%s\\n" "$*"\n');
  chmodSync(desktopStub, 0o755);

  const direct = spawnSync(vibexLauncher, ["status", "--channel", "stable"], {
    encoding: "utf8"
  });
  assert.equal(direct.status, 0, direct.stderr);
  assert.equal(direct.stdout.trim(), "desktop:--vibex-cli status --channel stable");

  const viaTui = spawnSync(tuiLauncher, ["--version"], { encoding: "utf8" });
  assert.equal(viaTui.status, 0, viaTui.stderr);
  assert.equal(viaTui.stdout.trim(), "desktop:--vibex-cli --version");

  // Symlinked invocation outside binDir still resolves sibling vibex-desktop.
  const outsideLink = join(scratch, "vibex-link");
  symlinkSync(vibexLauncher, outsideLink);
  const viaLink = spawnSync(outsideLink, ["--help"], { encoding: "utf8" });
  assert.equal(viaLink.status, 0, viaLink.stderr);
  assert.equal(viaLink.stdout.trim(), "desktop:--vibex-cli --help");

  // On NixOS, wrapGApp moves the unwrapped ELF to .vibex-desktop-wrapped.
  const nixWrappedStub = join(binDir, ".vibex-desktop-wrapped");
  writeFileSync(nixWrappedStub, '#!/bin/sh\nprintf "wrapped:%s\\n" "$*"\n');
  chmodSync(nixWrappedStub, 0o755);
  const nixRun = spawnSync(vibexLauncher, ["status"], { encoding: "utf8" });
  assert.equal(nixRun.status, 0, nixRun.stderr);
  assert.equal(nixRun.stdout.trim(), "wrapped:--vibex-cli status");
});

test("stageWindowsBinaries exposes vibex-cli-proxy.exe as vibex.exe beside vibex-desktop.exe", (t) => {
  const scratch = mkdtempSync(join(resolveTestTempRoot(), "vibex-win-stage-test-"));
  t.after(() => {
    rmSync(scratch, { recursive: true, force: true });
  });
  const sourceDir = join(scratch, "release");
  const stageDir = join(scratch, "stage");
  mkdirSync(sourceDir, { recursive: true });
  writeFileSync(join(sourceDir, "vibex-desktop.exe"), "desktop-pe");
  writeFileSync(join(sourceDir, "vibex-cli-proxy.exe"), "proxy-pe");
  writeFileSync(join(sourceDir, "vibex-installer-env.exe"), "env-pe");

  stageWindowsBinaries({ sourceDir, stageDir });

  assert.deepEqual(readdirSync(stageDir).sort(), [
    "vibex-desktop.exe",
    "vibex-installer-env.exe",
    "vibex.exe"
  ]);
  assert.equal(readFileSync(join(stageDir, "vibex.exe"), "utf8"), "proxy-pe");
  assert.equal(readFileSync(join(stageDir, "vibex-desktop.exe"), "utf8"), "desktop-pe");
  assert.equal(readFileSync(join(stageDir, "vibex-installer-env.exe"), "utf8"), "env-pe");

  // Falls back cleanly to copyFileSync when hardlinking across filesystems fails with EXDEV.
  const copyStageDir = join(scratch, "stage-copy");
  stageWindowsBinaries({
    sourceDir,
    stageDir: copyStageDir,
    linkFile: () => {
      const error = new Error("cross-device link");
      error.code = "EXDEV";
      throw error;
    }
  });
  assert.equal(readFileSync(join(copyStageDir, "vibex.exe"), "utf8"), "proxy-pe");

  // Rejects an incomplete release directory.
  rmSync(join(sourceDir, "vibex-cli-proxy.exe"));
  assert.throws(
    () => stageWindowsBinaries({ sourceDir, stageDir: join(scratch, "stage-missing") }),
    /missing built Windows binary/
  );
});

test("buildChannelCargoArgs enables lld-link + /OPT:ICF on Windows without building standalone vibex-client", () => {
  const winArgs = buildChannelCargoArgs({
    target: "aarch64-pc-windows-msvc",
    platform: "win32",
    windowsLldLink: "C:\\Program Files\\LLVM\\bin\\lld-link.exe"
  });
  assert.ok(winArgs.includes("vibex-desktop"));
  assert.ok(winArgs.includes("vibex-installer-env"));
  assert.ok(!winArgs.includes("vibex-client"));
  assert.ok(
    winArgs.includes(
      'target.x86_64-pc-windows-msvc.linker="C:\\\\Program Files\\\\LLVM\\\\bin\\\\lld-link.exe"'
    )
  );
  assert.ok(
    winArgs.includes(
      'target.aarch64-pc-windows-msvc.linker="C:\\\\Program Files\\\\LLVM\\\\bin\\\\lld-link.exe"'
    )
  );
  assert.ok(
    winArgs.includes(
      'target.aarch64-pc-windows-msvc.rustflags=["-C", "link-arg=/OPT:REF", "-C", "link-arg=/OPT:ICF"]'
    )
  );

  // Explicit override wins in resolveWindowsLldLink.
  assert.equal(
    resolveWindowsLldLink({
      env: { VIBEX_WINDOWS_LINKER: "D:\\tools\\lld-link.exe" }
    }),
    "D:\\tools\\lld-link.exe"
  );
  // Falls back to rustc sysroot bundled lld-link.exe when PATH and default LLVM path miss.
  assert.equal(
    resolveWindowsLldLink({
      env: {},
      arch: "x64",
      fileExists: (candidate) => candidate.includes("gcc-ld"),
      runCommand: (command) =>
        command === "where"
          ? { status: 1, stdout: "" }
          : { status: 0, stdout: "/fake/sysroot\n" }
    }),
    "/fake/sysroot/lib/rustlib/x86_64-pc-windows-msvc/bin/gcc-ld/lld-link.exe"
  );
});
