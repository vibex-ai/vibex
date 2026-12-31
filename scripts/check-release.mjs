import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  renameSync,
  rmSync,
  writeFileSync
} from "node:fs";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { checkWhatsNew } from "./release-notes.mjs";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const WRITE = process.argv.includes("--write");
const SELF_TEST = process.argv.includes("--self-test");
// PDFium distribution is approved for linux-x86_64 only; every other desktop
// packaging target ships without the embedded PDFium runtime until its native
// runtime review completes.
const EXPECTED_PDFIUM_APPROVED_ARCHITECTURES = { linux: ["x86_64"] };
const REQUIRED_APPIMAGE_EXCLUDED_LIBS = 'excludedLibs = ["libpdfium.so", "libwayland*"]';

function path(relativePath) {
  return resolve(ROOT, relativePath);
}

function readJson(relativePath) {
  return JSON.parse(readFileSync(path(relativePath), "utf8"));
}

function source(relativePath) {
  return readFileSync(path(relativePath), "utf8");
}

// Windows runners check text sources out with CRLF, so multi-line contract
// assertions must match against normalized line endings.
function workflowSource(relativePath) {
  return source(relativePath).split("\r\n").join("\n");
}

function sha256(relativePath) {
  return createHash("sha256").update(readFileSync(path(relativePath))).digest("hex");
}

function currentCommit() {
  try {
    return execFileSync("git", ["rev-parse", "--verify", "HEAD"], {
      cwd: ROOT,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "ignore"],
      timeout: 30_000
    }).trim();
  } catch {
    return null;
  }
}

let atomicWriteCounter = 0;

function writeFileAtomically(targetPath, content) {
  const dir = dirname(targetPath);
  const base = basename(targetPath);
  mkdirSync(dir, { recursive: true });
  let tempPath = "";
  for (let attempt = 0; attempt < 64; attempt += 1) {
    const seq = atomicWriteCounter++;
    const candidate = join(dir, `.${base}.tmp.${process.pid}.${Date.now()}.${seq}`);
    try {
      writeFileSync(candidate, content, { encoding: "utf8", flag: "wx" });
      tempPath = candidate;
      break;
    } catch (error) {
      if (error && typeof error === "object" && error.code === "EEXIST") {
        continue;
      }
      rmSync(candidate, { force: true });
      throw error;
    }
  }
  if (!tempPath) {
    throw new Error(`could not allocate unique temporary file for ${targetPath}`);
  }
  try {
    renameSync(tempPath, targetPath);
  } catch (error) {
    rmSync(tempPath, { force: true });
    throw error;
  }
}

function assert(condition, message) {
  if (!condition) throw new Error(message);
}

function result(name, status, classification, notes) {
  return { name, status, classification, notes };
}

function runCheck(name, check, classification = "deterministic") {
  try {
    check();
    return result(name, "pass", classification, "passed");
  } catch (error) {
    return result(name, "fail", classification, error instanceof Error ? error.message : String(error));
  }
}

function validateAppImageGraphicsBoundary(configPath, config) {
  assert(
    config.includes(REQUIRED_APPIMAGE_EXCLUDED_LIBS),
    `${configPath} must leave Wayland libraries to the host graphics stack`
  );
}

function readAppSource() {
  const chunks = [source("apps/desktop/src/app.rs")];
  const subDir = path("apps/desktop/src/app");
  if (existsSync(subDir)) {
    const entries = readdirSync(subDir, { withFileTypes: true }).sort((a, b) =>
      a.name.localeCompare(b.name)
    );
    for (const entry of entries) {
      if (entry.isFile() && entry.name.endsWith(".rs")) {
        chunks.push(readFileSync(join(subDir, entry.name), "utf8"));
      }
    }
  }
  return chunks.join("\n");
}

function validateStableIdentity() {
  assert(existsSync(path("apps/desktop/Cargo.toml")), "current desktop shell is missing");
  const runtime = source("crates/desktop-runtime/src/lib.rs");
  const app = readAppSource();
  for (const value of [
    "dev.vibex.desktop",
    "dev.vibex.desktop.preview",
    "dev.vibex.desktop.rc",
    "desktop-preview",
    "desktop-rc",
    "desktop-stable"
  ]) {
    assert(runtime.includes(value), `missing GPUI release identity ${value}`);
  }
  assert(runtime.includes("acquire_home_lock: true"), "desktop release homes must retain locking");
  assert(app.includes('option_env!("VIBEX_CHANNEL")'), "packaged channel identity is not embedded");
  assert(app.includes("release_channel_override_rejected"), "packaged channels allow runtime override");
  assert(app.includes("stable_channel_requires_release_build"), "stable identity is not build-gated");
}

function validatePackaging() {
  const packageJson = readJson("package.json");
  const appImagePackagingConfigs = ["linux", "preview", "rc", "stable"].map(
    (name) => `apps/desktop/Packager.${name}.toml`
  );
  const linuxPackagingConfigs = [
    "apps/desktop/Packager.toml",
    ...appImagePackagingConfigs
  ];
  for (const configPath of linuxPackagingConfigs) {
    const config = source(configPath);
    assert(
      config.includes("libgtk-3-0"),
      `${configPath} is missing its GTK 3 runtime dependency`
    );
    assert(
      !config.includes("appindicator"),
      `${configPath} still asks for a tray runtime the ksni backend does not use`
    );
  }
  for (const configPath of appImagePackagingConfigs) {
    validateAppImageGraphicsBoundary(configPath, source(configPath));
  }
  const channels = [
    ["preview", "dev.vibex.desktop.preview", "Vibex Preview"],
    ["rc", "dev.vibex.desktop.rc", "Vibex RC"],
    ["stable", "dev.vibex.desktop", "Vibex"]
  ];
  for (const [channel, applicationId, productName] of channels) {
    const config = source(`apps/desktop/Packager.${channel}.toml`);
    const desktopEntryPath = `apps/desktop/packaging/${applicationId}.desktop`;
    const desktopEntry = source(desktopEntryPath);
    assert(config.includes(`identifier = "${applicationId}"`), `${channel} package id drifted`);
    assert(config.includes(`productName = "${productName}"`), `${channel} product name drifted`);
    assert(config.includes('assets/app-icons/icon.png'), `${channel} package does not own its icon`);
    assert(config.includes('assets/app-icons/icon-256.png'), `${channel} package is missing its taskbar icon size`);
    assert(config.includes(`packaging/${applicationId}.desktop`), `${channel} package is missing its app-id desktop entry`);
    assert(desktopEntry.includes(`StartupWMClass=${applicationId}`), `${channel} desktop entry app id drifted`);
    assert(desktopEntry.includes("Icon=vibex-desktop"), `${channel} desktop entry icon drifted`);
    assert(
      /^Categories=\S+;$/mu.test(desktopEntry),
      `${channel} desktop entry needs one main Categories value; appimagetool refuses an empty or missing key`
    );
    assert(
      config.includes('category = "Developer Tool"'),
      `${channel} Packager config must categorize the generated entry too`
    );
    assert(
      !config.includes("../web/dist") && !config.includes("../mobile-wasm/dist"),
      `${channel} desktop package must not embed browser or mobile runtime assets`
    );
    // Linux packages dispatch `vibex` and `vibex-tui` through the multicall
    // `vibex-desktop` binary via launchers instead of bundling a second copy of
    // the runtime. The binary still answers from the channel it was compiled as.
    assert(
      !/^\s*path\s*=\s*"vibex"\s*$/mu.test(config),
      `${channel} Linux package still declares a duplicate standalone vibex binary`
    );
    assert(
      config.includes('"packaging/vibex" = "/usr/bin/vibex"'),
      `${channel} package does not install the vibex multicall launcher`
    );
    assert(
      config.includes('"packaging/vibex-tui" = "/usr/bin/vibex-tui"'),
      `${channel} package does not install the vibex-tui launcher`
    );
    const command = packageJson.scripts?.[`package:${channel}`] ?? "";
    assert(command.includes(`build-channel.mjs ${channel}`), `${channel} package command drifted`);
    assert(command.includes("--formats deb,appimage"), `${channel} package formats drifted`);
    assert(command.includes("compress-deb.mjs"), `${channel} package does not xz-compress its deb`);
    // cargo-packager has no rpm bundler, so every channel repacks the reviewed
    // deb into an rpm with the dedicated builder after the deb is final.
    assert(command.includes("build-rpm.mjs"), `${channel} package does not build the rpm`);
    assert(
      command.includes(`--config apps/desktop/Packager.${channel}.toml`),
      `${channel} rpm build does not read the channel configuration`
    );
  }
  // The Windows installer is the only place a `vibex` typed in a shell can come
  // from, so its directory has to reach PATH. The generic config points at the
  // vendored template, and that template both writes and removes the entry.
  const windowsConfig = source("apps/desktop/Packager.toml");
  assert(
    windowsConfig.includes('template = "packaging/nsis/installer.nsi"'),
    "the Windows installer does not use the template that registers the client on PATH"
  );
  assert(
    windowsConfig.includes('"packaging/vibex-tui.cmd"'),
    "the Windows package does not ship the vibex-tui launcher"
  );
  const nsisTemplate = source("apps/desktop/packaging/nsis/installer.nsi").split("\r\n").join("\n");
  for (const required of [
    "AddInstallDirectoryToPath",
    "un.RemoveInstallDirectoryFromPath",
    '"$INSTDIR\\vibex-installer-env.exe" add "$INSTDIR"',
    '"$INSTDIR\\vibex-installer-env.exe" remove "$INSTDIR"',
  ]) {
    assert(nsisTemplate.includes(required), `the NSIS template is missing ${required}`);
  }
  // NSIS stops at 1023 characters. Reading `HKCU\Environment\Path` with
  // `ReadRegStr` turns a longer value into an empty string, and writing it back
  // then replaces the user's PATH. Both edits belong to the helper.
  assert(
    !/ReadRegStr\s+\$\w+\s+HKCU\s+"Environment"/u.test(nsisTemplate),
    "the NSIS template reads HKCU Environment with ReadRegStr, which truncates a long PATH"
  );
  assert(
    !/WriteReg(?:Expand)?Str\s+HKCU\s+"Environment"/u.test(nsisTemplate),
    "the NSIS template writes HKCU Environment directly instead of using vibex-installer-env"
  );
  assert(
    !/DeleteReg(?:Value|Key)\s+HKCU\s+"Environment"/u.test(nsisTemplate),
    "the NSIS template deletes HKCU Environment directly instead of using vibex-installer-env"
  );
  assert(
    windowsConfig.includes('installMode = "currentUser"'),
    "the PATH helper edits HKCU, so the NSIS installer must stay currentUser"
  );
  assert(
    windowsConfig.includes('compression = "lzma"'),
    "the Windows NSIS installer must use lzma compression"
  );
  assert(
    nsisTemplate.includes("SetCompressorDictSize 32"),
    "the Windows NSIS template must configure a 32 MiB LZMA dictionary"
  );
  assert(
    source("scripts/build-channel.mjs").includes('"vibex-installer-env"'),
    "the channel build does not build the Windows PATH helper and CLI proxy crate"
  );
  assert(
    !source("scripts/build-channel.mjs").includes('"vibex-client"'),
    "the channel build still compiles a duplicate standalone vibex-client binary on Windows"
  );
  assert(
    source("scripts/package-desktop-release.mjs").includes('path = "vibex-installer-env"') &&
      source("scripts/package-desktop-release.mjs").includes("stageWindowsBinaries") &&
      source("scripts/package-desktop-release.mjs").includes('"vibex-cli-proxy.exe"'),
    "the Windows package must stage the PATH helper and thin vibex-cli-proxy launcher"
  );
  assert(
    existsSync(path("crates/installer-env/Cargo.toml")) &&
      source("crates/installer-env/Cargo.toml").includes('name = "vibex-cli-proxy"'),
    "the installer PATH helper / Windows CLI proxy crate is missing vibex-cli-proxy"
  );
  const installerEnv = source("crates/installer-env/src/registry.rs");
  for (const required of [
    "RegQueryValueExW",
    "RegSetValueExW",
    "REG_EXPAND_SZ",
    "SendMessageTimeoutW"
  ]) {
    assert(installerEnv.includes(required), `the PATH helper no longer uses ${required}`);
  }
  assert(
    source("apps/desktop/packaging/vibex").includes("--vibex-cli") &&
      source("apps/desktop/packaging/vibex").includes(".vibex-desktop-wrapped"),
    "the Linux vibex multicall launcher stopped forwarding to vibex-desktop"
  );
  assert(
    source("apps/desktop/packaging/vibex-tui").includes('exec "$dir/vibex" "$@"'),
    "the Linux vibex-tui launcher stopped forwarding to the client beside it"
  );
  assert(
    source("scripts/package-desktop-release.mjs").includes('withoutBinary(config, "vibex")'),
    "macOS desktop packaging still bundles a duplicate standalone vibex binary"
  );
  assert(
    source("scripts/sign-macos-app.mjs").includes("ensureMacosMulticallLinks("),
    "macOS bundle signing does not create the Contents/MacOS/vibex multicall symlink"
  );

  const workflow = workflowSource(".github/workflows/release-candidate.yml");
  assert(workflow.includes("ubuntu-24.04"), "candidate workflow lost its Linux host");
  assert(workflow.includes("--formats deb,appimage"), "candidate workflow formats drifted");
  assert(workflow.includes("compress-deb.mjs"), "candidate workflow does not xz-compress its deb");
  assert(workflow.includes("build-rpm.mjs"), "candidate workflow does not build the rpm");
  assert(/^\s*rpm\s*$/mu.test(workflow), "candidate workflow does not install rpmbuild");
  for (const dependency of [
    "libglib2.0-dev",
    "libgtk-3-dev",
    "libwebkit2gtk-4.1-dev"
  ]) {
    assert(workflow.includes(dependency), `candidate workflow is missing ${dependency}`);
  }
  assert(
    !workflow.includes("appindicator"),
    "candidate workflow still installs a dev package the ksni tray does not build against"
  );
  const releaseWorkflow = workflowSource(".github/workflows/release.yml");
  for (const dependency of [
    "libglib2.0-dev",
    "libgtk-3-dev",
    "libwebkit2gtk-4.1-dev"
  ]) {
    assert(releaseWorkflow.includes(dependency), `publish workflow is missing ${dependency}`);
  }
  assert(
    !releaseWorkflow.includes("appindicator"),
    "publish workflow still installs a dev package the ksni tray does not build against"
  );
  // Every Linux desktop job repacks its deb into an rpm, so both the amd64 and
  // the cross amd64/arm64 apt sets have to carry rpmbuild. The publish job
  // binds the rpm to the updater manifest as a system installer and refuses a
  // release that lost one of the two architectures.
  assert(/^\s*rpm\s*$/mu.test(releaseWorkflow), "publish workflow does not install rpmbuild");
  assert(
    releaseWorkflow.includes("require_artifact_class '*-linux-*-rpm.rpm'"),
    "publish workflow does not require the Linux rpm artifacts"
  );
  assert(
    releaseWorkflow.includes("|rpm|system_installer|"),
    "publish workflow updater manifest does not bind the rpm package"
  );
  const releaseMatrix = [
    ["linux", "x86_64", "ubuntu-24.04", "x86_64-unknown-linux-gnu"],
    ["linux", "aarch64", "ubuntu-24.04", "aarch64-unknown-linux-gnu"],
    ["macos", "x86_64", "macos-15", "x86_64-apple-darwin"],
    ["macos", "aarch64", "macos-15", "aarch64-apple-darwin"],
    ["windows", "x86_64", "windows-2025", "x86_64-pc-windows-msvc"],
    ["windows", "aarch64", "windows-2025", "aarch64-pc-windows-msvc"]
  ];
  for (const [platform, arch, runner, target] of releaseMatrix) {
    const matrixEntry = `platform: ${platform}\n            runner: ${runner}\n            arch: ${arch}\n            target: ${target}`;
    assert(
      releaseWorkflow.includes(matrixEntry),
      `publish workflow is missing the ${platform}-${arch} release matrix entry`
    );
  }
  // GitHub retired every macOS 14 runner image on 2026-11-02. A job that still
  // asks for one dies during provisioning with "The configuration
  // 'macos-14-arm64-us-default' is not supported" before a single step runs, so
  // no workflow may name that label again.
  for (const workflowPath of readdirSync(path(".github/workflows"))) {
    if (!workflowPath.endsWith(".yml") && !workflowPath.endsWith(".yaml")) continue;
    const workflow = workflowSource(`.github/workflows/${workflowPath}`);
    assert(
      !/^\s*(?:runs-on|runner):\s*macos-1[0-4]\S*\s*$/mu.test(workflow),
      `.github/workflows/${workflowPath} requests a retired macOS runner image; macOS jobs must pin macos-15 or newer`
    );
  }
  assert(
    releaseWorkflow.includes("--arch ${{ matrix.arch }}"),
    "publish workflow does not pass the release architecture to the packaging script"
  );
  for (const required of [
    "gcc-aarch64-linux-gnu",
    "g++-aarch64-linux-gnu",
    "/usr/aarch64-linux-gnu/bin/ld.lld",
    "libwebkit2gtk-4.1-dev:arm64",
    "CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER"
  ]) {
    assert(
      releaseWorkflow.includes(required),
      `publish workflow is missing the Linux arm64 cross-build contract ${required}`
    );
  }
  assert(
    releaseWorkflow.includes("Multi-Arch: same packages must resolve to one version") &&
      releaseWorkflow.includes("--allow-downgrades"),
    "publish workflow lost the Linux arm64 Multi-Arch version alignment"
  );
  assert(
    releaseWorkflow.includes("name: desktop-${{ matrix.platform }}-${{ matrix.arch }}-${{ github.sha }}"),
    "publish workflow artifact names lost their architecture segment"
  );
  assert(
    releaseWorkflow.includes("manifest_arch"),
    "publish workflow updater manifest does not normalize artifact architectures"
  );
  assert(
    releaseWorkflow.includes("for attempt in 1 2 3") && releaseWorkflow.includes("gh release delete"),
    "publish workflow lost its recovery from a rolled-back release upload"
  );
  for (const required of [
    "platform: linux",
    "platform: macos",
    "platform: windows",
    "name: Desktop ${{ matrix.platform }} ${{ matrix.arch }}",
    "mobile-android",
    "mobile-ios",
    "download-artifact",
    "gh release create",
    "package-desktop-release.mjs",
    "VIBEX_UPDATE_SIGNING_ENABLED",
    "ANDROID_NDK_HOME",
    "ANDROID_NDK_ROOT",
    "MARKETING_VERSION",
    "generated_key",
    "SHA256SUMS"
  ]) {
    assert(releaseWorkflow.includes(required), `publish workflow is missing ${required}`);
  }
  // Mobile packaging runs by default on tag pushes, with
  // VIBEX_MOBILE_RELEASES_ENABLED == 'false' as an explicit opt-out switch.
  // The opt-out switch and the publish job's tolerance for a skipped mobile
  // job are one mechanism: keep mobile on by default (never opt-in on `== 'true'`)
  // while still letting an explicit opt-out ship desktop and server releases.
  assert(
    (releaseWorkflow.match(/vars\.VIBEX_MOBILE_RELEASES_ENABLED != 'false'/gu) ?? []).length === 2 &&
      !releaseWorkflow.includes("vars.VIBEX_MOBILE_RELEASES_ENABLED == 'true'") &&
      releaseWorkflow.includes("needs.mobile-android.result == 'skipped'") &&
      releaseWorkflow.includes("needs.mobile-ios.result == 'skipped'"),
    "publish workflow must run mobile builds by default with VIBEX_MOBILE_RELEASES_ENABLED != 'false' and skipped-job handling"
  );
  // The APK is the one mobile artifact the signed updater manifest insists on,
  // so that requirement has to follow the same switch. Demanding it
  // unconditionally fails every release whose mobile jobs were skipped, which
  // is exactly what the skipped-job gate above exists to allow. Publishing it
  // when it is there stays a separate, unconditional step so a replay can carry
  // an APK the reused run produced.
  assert(
    (releaseWorkflow.match(/require_artifact_class '\*-android-arm64\.apk'/gu) ?? []).length === 1 &&
      /if \[\[ "\$\{MOBILE_ANDROID_RESULT:-\}" == 'success' \]\]; then\s+require_artifact_class '\*-android-arm64\.apk' 'Android APK'\s+fi/u.test(
        releaseWorkflow
      ) &&
      /apk="target\/publish\/vibex-\$\{version\}-android-arm64\.apk"[\s\S]{0,400}?if \[\[ -f "\$\{apk\}" \]\]; then/u.test(
        releaseWorkflow
      ),
    "publish workflow requires an Android APK even when the mobile jobs were skipped"
  );
  // A publish that fails after the artifacts were built must be replayable
  // without rebuilding them: an hour of native packaging sits behind every one
  // of those bundles, and they stay downloadable for two weeks. A replay starts
  // no build job, publishes the tag from a named run's bundles, and refuses a
  // run whose commit is not the tag's.
  for (const required of [
    "workflow_dispatch:",
    "artifacts_run_id",
    "rebuild_targets",
    "run-id: ${{ inputs.artifacts_run_id }}",
    "ref: ${{ inputs.tag || github.ref }}",
    "Verify the reused run built this tag",
    "Download rebuilt artifacts",
    "steps.release.outputs.commit"
  ]) {
    assert(
      releaseWorkflow.includes(required),
      `publish workflow cannot replay a release from an earlier run's artifacts: ${required}`
    );
  }
  assert(
    (releaseWorkflow.match(/github\.event_name == 'push'/gu) ?? []).length >= 6,
    "publish workflow replay would rebuild every package it is meant to reuse"
  );
  // The desktop About page resolves the changelog from a per-release notes
  // asset, so the publish workflow must stage the tagged document under the
  // exact name the updater requests.
  assert(
    releaseWorkflow.includes('notes="docs/operations/release-notes-v${version}.md"'),
    "publish workflow does not read the release notes for the published version"
  );
  assert(
    releaseWorkflow.includes("target/publish/vibex-release-notes.md"),
    "publish workflow does not stage vibex-release-notes.md for upload"
  );
  assert(
    releaseWorkflow.includes("has no English section"),
    "publish workflow does not require an English release-notes section"
  );
  // The release page itself is composed from the tagged notes, a Downloads
  // table built from the assets this run publishes, the generated changelog and
  // the resolved contributor logins. Losing any of them ships a page without the
  // part readers came for, and `--generate-notes` alone would drop the first
  // two.
  for (const required of [
    "fetch-depth: 0",
    "releases/generate-notes",
    "scripts/release-body.mjs",
    "scripts/release-contributors.mjs",
    "--contributors target/release-body/contributors.txt",
    "--notes-file target/release-body/vibex-release-body.md"
  ]) {
    assert(
      releaseWorkflow.includes(required),
      `publish workflow does not compose the release body: ${required}`
    );
  }
  assert(
    !releaseWorkflow.includes("--generate-notes"),
    "publish workflow still lets GitHub generate the whole body, which drops the notes and the Downloads table"
  );
  assert(
    releaseWorkflow.includes('node scripts/release-notes.mjs --version "${version}" --check'),
    "publish workflow does not validate release notes and bundled What's New summaries"
  );
  assert(existsSync(path("scripts/release-notes.mjs")), "release notes script is missing");
  assert(existsSync(path("scripts/release-notes.test.mjs")), "release notes self-test is missing");
  assert(
    source("scripts/release-notes.mjs").includes("checkWhatsNew"),
    "release notes script does not validate bundled What's New summaries"
  );
  const whatsNewDir = path("crates/vibex-ui/whats-new");
  assert(existsSync(whatsNewDir), "bundled What's New directory crates/vibex-ui/whats-new is missing");
  const whatsNewFiles = readdirSync(whatsNewDir)
    .filter((entry) => entry.endsWith(".json"))
    .sort();
  assert(whatsNewFiles.length > 0, "crates/vibex-ui/whats-new must contain at least one release summary");
  for (const fileName of whatsNewFiles) {
    const version = fileName.slice(0, -".json".length);
    const problems = checkWhatsNew(source(`crates/vibex-ui/whats-new/${fileName}`), version, {
      whatsNewDir
    });
    assert(
      problems.length === 0,
      `bundled What's New summary crates/vibex-ui/whats-new/${fileName} is invalid: ${problems.join("; ")}`
    );
  }
  assert(existsSync(path("scripts/release-body.mjs")), "release body composer is missing");
  assert(
    existsSync(path("scripts/release-contributors.mjs")),
    "release contributor resolver is missing"
  );
  assert(
    existsSync(path("scripts/release-contributors.test.mjs")),
    "release contributor resolver self-test is missing"
  );
  assert(
    existsSync(path("scripts/release-body.test.mjs")),
    "release body composer self-test is missing"
  );
  // Container images publish from their own tag/branch-triggered workflow.
  // Keep the registry, the build inputs, the architecture coverage, and the
  // "latest only points at a stable release" guarantee under contract.
  const containerWorkflow = workflowSource(".github/workflows/publish-container-images.yml");
  for (const required of [
    "ghcr.io",
    "deploy/server/Dockerfile",
    "deploy/relay/Dockerfile",
    "apps/server/Cargo.toml",
    "apps/relay-server/Cargo.toml",
    "linux/amd64",
    "linux/arm64",
    "ubuntu-24.04-arm",
    "push-by-digest=true",
    "type=raw,value=rc,enable=",
    "type=raw,value=latest,enable=",
    "latest=false"
  ]) {
    assert(
      containerWorkflow.includes(required),
      `container image workflow is missing ${required}`
    );
  }
  const latestTagRule =
    containerWorkflow.split("\n").find((line) => line.includes("value=latest,enable=")) ?? "";
  assert(
    latestTagRule.includes("refs/tags/") && latestTagRule.includes("contains(github.ref_name, '-')"),
    "container image workflow must not publish latest for a prerelease tag"
  );
  // Docker Hub is a mirror of the GHCR release, so it must stay a copy rather
  // than a second build, must never carry a prerelease, and must not be able to
  // withhold the images operators already pull from GHCR.
  for (const required of [
    "scripts/mirror-registry.mjs",
    "DOCKERHUB_NAMESPACE: ${{ vars.DOCKERHUB_NAMESPACE || 'vibexai' }}",
    "DOCKERHUB_TOKEN",
    "docker.io",
    "continue-on-error: true"
  ]) {
    assert(containerWorkflow.includes(required), `Docker Hub mirror is missing ${required}`);
  }
  // The Docker Hub repository name must match the GHCR one, so an operator
  // swaps the registry prefix and nothing else. A rename here would silently
  // ship an image no document mentions.
  const mirrorScript = source("scripts/mirror-registry.mjs");
  assert(
    mirrorScript.includes("/vibex-${service}`"),
    "Docker Hub mirror must keep the published image names"
  );
  const dockerHubJob = containerWorkflow.split("\n  dockerhub:")[1] ?? "";
  assert(
    dockerHubJob.includes("contains(github.ref_name, '-')"),
    "Docker Hub mirror must not run for a prerelease tag"
  );
  assert(
    !dockerHubJob.includes("docker/build-push-action"),
    "Docker Hub mirror must copy the published manifest list, not rebuild it"
  );
  assert(
    mirrorScript.includes("imagetools") && mirrorScript.includes("create"),
    "registry mirrors must copy manifest lists with buildx imagetools"
  );

  // CNB is the China-reachable mirror, so it carries the same contract as
  // Docker Hub: a copy of the GHCR index, stable only, and never able to
  // withhold the GHCR images.
  for (const required of [
    "docker.cnb.cool",
    "CNB_NAMESPACE: ${{ vars.CNB_NAMESPACE || 'vibex-ai/vibex' }}",
    "CNB_TOKEN",
    "username: cnb"
  ]) {
    assert(containerWorkflow.includes(required), `CNB mirror is missing ${required}`);
  }
  const cnbJob = containerWorkflow.split("\n  cnb:")[1] ?? "";
  assert(
    cnbJob.includes("contains(github.ref_name, '-')"),
    "CNB mirror must not run for a prerelease tag"
  );
  assert(
    cnbJob.includes("continue-on-error: true"),
    "CNB mirror must not be able to withhold the GHCR images"
  );
  assert(
    !cnbJob.includes("docker/build-push-action"),
    "CNB mirror must copy the published manifest list, not rebuild it"
  );

  // The AUR package republishes the release .deb. AUR carries exactly one
  // version per package, so a prerelease pushed there downgrades every Arch
  // user; keep the stable-only gate, the checksum recording, and the pinned
  // host keys under contract.
  const aurWorkflow = workflowSource(".github/workflows/publish-aur.yml");
  for (const required of [
    "types: [published]",
    "packaging/aur/vibex-bin/PKGBUILD",
    "scripts/publish-aur.mjs",
    "makepkg",
    "namcap",
    "AUR_SSH_PRIVATE_KEY",
    "aur.archlinux.org ssh-ed25519",
    "RELEASE_PRERELEASE",
    // `gh` downloads the release payloads; it is not part of base-devel.
    "github-cli",
    "gh release download",
    // makepkg refuses to run as root, and the container job is root.
    "runuser -u builder",
    "useradd",
    // `publish-aur.mjs` re-enters makepkg as `builder`, which writes into both
    // the PKGBUILD directory (`--printsrcinfo`) and SRCDEST (its download
    // cache). Handing over only the workspace aborts with "You do not have
    // write permission for the directory $SRCDEST"; handing over either one
    // later than the first write aborts the same way.
    'chown -R builder:builder "${GITHUB_WORKSPACE}" "${SRCDEST}"'
  ]) {
    assert(aurWorkflow.includes(required), `AUR workflow is missing ${required}`);
  }
  // Every step that runs makepkg has to hand both directories over first, not
  // just the earliest one: the build and publish steps each invoke it again.
  assert(
    aurWorkflow.split('chown -R builder:builder "${GITHUB_WORKSPACE}" "${SRCDEST}"').length - 1 >= 3,
    "AUR workflow must hand the workspace and SRCDEST to the builder before each makepkg run"
  );
  assert(
    aurWorkflow.includes("is not a stable x.y.z release"),
    "AUR workflow does not refuse a prerelease tag"
  );
  // `archlinux:base-devel` is a rolling tag: the image can be older than the
  // package databases it points at. `pacman -Sy <packages>` then resolves a
  // newer openssl against libraries the image still links to `libcrypto.so=3`
  // and aborts with "failed to prepare transaction (could not satisfy
  // dependencies)". The install has to be a full upgrade in the same
  // transaction, never a partial one.
  assert(
    aurWorkflow.includes("pacman -Syu --noconfirm"),
    "AUR workflow must upgrade the Arch container, not refresh its database alone"
  );
  assert(
    !/pacman -Sy(?![u])/u.test(aurWorkflow),
    "AUR workflow uses a partial upgrade (`pacman -Sy`); the Arch container needs `-Syu`"
  );
  // `publish-aur.yml` listens for `release: published`, but GitHub never starts
  // a workflow from an event the default token produced — and the release is
  // created with that token. Without an explicit dispatch the AUR job silently
  // never runs, which is how ten releases shipped without a single AUR run.
  assert(
    releaseWorkflow.includes("gh workflow run publish-aur.yml"),
    "publish workflow does not dispatch the AUR workflow; the Release event alone never reaches it"
  );
  // `gh workflow run` needs the actions scope; `contents: write` alone cannot
  // start another workflow.
  assert(
    releaseWorkflow.includes("actions: write"),
    "publish workflow cannot dispatch another workflow without `actions: write`"
  );
  const aurPackage = source("packaging/aur/vibex-bin/PKGBUILD");
  assert(
    /^pkgname=vibex-bin$/mu.test(aurPackage),
    "AUR package name drifted"
  );
  assert(
    aurPackage.includes("license=('AGPL-3.0-or-later')"),
    "AUR package lost its license declaration"
  );
  assert(
    aurPackage.includes("StartupWMClass=dev.vibex.desktop"),
    "AUR desktop entry must keep the stable window class"
  );
  assert(
    !/^NoDisplay=true$/mu.test(aurPackage),
    "AUR desktop entry must stay visible in application menus"
  );

  for (const required of [
    "sign-android-release.sh",
    "VIBEX_ANDROID_KEYSTORE_BASE64",
    "VIBEX_ANDROID_KEYSTORE_PASSWORD"
  ]) {
    assert(releaseWorkflow.includes(required), `publish workflow is missing Android signing contract ${required}`);
  }
  const androidSigningScript = source("apps/mobile/scripts/sign-android-release.sh");
  for (const required of ["apksigner", "zipalign", "jarsigner", "VIBEX_RELEASE_CHANNEL"]) {
    assert(
      androidSigningScript.includes(required),
      `Android signing script is missing ${required}`
    );
  }
  assert(
    !releaseWorkflow.includes("app-release-unsigned.apk \"${output}/vibex-"),
    "publish workflow must not publish an unsigned Android APK"
  );
  // The phone client that ships is the nsh one; an installed GPUI build is
  // replaced by it in place. Its release path has to keep producing the same
  // artifacts (an APK and an AAB, plus the unsigned device IPA) and keep the
  // identity that makes an in-place upgrade possible.
  const androidHostScript = source("apps/mobile/scripts/build-android-host.sh");
  assert(
    androidHostScript.includes(":app:bundleRelease"),
    "Android release workflow must produce an AAB"
  );
  for (const required of [
    "app-release-unsigned.apk",
    "app-release.aab",
    "VIBEX_MOBILE_VERSION",
    "VIBEX_MOBILE_ABIS"
  ]) {
    assert(
      androidHostScript.includes(required),
      `Android host script is missing ${required}`
    );
  }
  // The versionCode and applicationId are what make an install an update; the
  // checker pins both against the GPUI client's build file.
  assert(
    releaseWorkflow.includes("apps/mobile/scripts/check-upgrade.mjs") ||
      releaseWorkflow.includes("Verify native mobile contract"),
    "publish workflow does not run the mobile upgrade contract"
  );
  const iosBuildScript = source("apps/mobile/scripts/build-ios-host.sh");
  assert(
    iosBuildScript.includes("--crate-type staticlib"),
    "iOS release build must emit a static library"
  );
  assert(
    iosBuildScript.includes("cargo rustc -p vibex-mobile"),
    "iOS release build must select the nsh library target"
  );
  // The unsigned device IPA is how an iOS build ships without an Apple account.
  // Keep it unsigned by contract: a signed bundle would need credentials the
  // release pipeline deliberately does not hold, and the artifact name would
  // stop describing its contents.
  const iosIpaScript = source("apps/mobile/scripts/package-ios-unsigned-ipa.sh");
  for (const required of [
    "build-ios-host.sh",
    "VIBEX_IOS_SIGNING_ALLOWED=NO",
    "Payload/Vibex.app",
    "refusing to publish a signed bundle as an unsigned IPA"
  ]) {
    assert(
      iosIpaScript.includes(required),
      `iOS unsigned packaging script is missing ${required}`
    );
  }
  assert(
    iosIpaScript.includes("vibex-${VERSION}-ios-unsigned.ipa"),
    "iOS unsigned packaging script does not name the device IPA"
  );
  // A different bundle id installs beside the installed app instead of
  // replacing it, which is the failure the packaging step must refuse.
  assert(
    iosIpaScript.includes('"ai.vibex.mobile"'),
    "iOS packaging script does not check the bundle id an update depends on"
  );
  assert(
    releaseWorkflow.includes("package-ios-unsigned-ipa.sh"),
    "publish workflow does not package the unsigned iOS device IPA"
  );
  assert(
    releaseWorkflow.includes('"${output}"/*.ipa'),
    "publish workflow does not checksum the unsigned iOS device IPA"
  );
  const desktopReleaseScript = source("scripts/package-desktop-release.mjs");
  assert(
    desktopReleaseScript.includes("withIcons(config, MACOS_ICON_INPUTS)"),
    "macOS release packaging must select a supported ICNS input set"
  );
  // macOS draws an app icon exactly as provided, so the bundle must carry the
  // icon-grid renditions (824x824 body on a 1024x1024 canvas) instead of the
  // full-bleed Linux/Windows artwork, which renders about a quarter larger than
  // neighbouring Dock icons.
  for (const icon of [
    "icon-macos-16.png",
    "icon-macos-32.png",
    "icon-macos-48.png",
    "icon-macos-128.png",
    "icon-macos-256.png"
  ]) {
    assert(
      desktopReleaseScript.includes(`assets/app-icons/${icon}`),
      `macOS release packaging is missing ${icon}`
    );
    assert(
      existsSync(path(`apps/desktop/assets/app-icons/${icon}`)),
      `macOS release packaging references a missing icon: ${icon}`
    );
  }
  assert(
    !desktopReleaseScript.includes("assets/app-icons/icon-16.png"),
    "macOS release packaging must not fall back to the full-bleed icon renditions"
  );
  // Gatekeeper reports a downloaded bundle that carries only the linker's
  // signature as damaged, with no way to open it, so the bundle is sealed
  // before the dmg is packed and the signature is read back from the dmg.
  assert(
    desktopReleaseScript.includes("withMacosBundleSigning(config, appBundle)") &&
      desktopReleaseScript.includes('macos: "app,dmg"'),
    "macOS release packaging must sign the app bundle before the dmg is assembled"
  );
  assert(
    desktopReleaseScript.includes("compressMacosDmg(dmg)"),
    "macOS release packaging must repack the dmg with ULMO (LZMA) compression"
  );
  assert(
    desktopReleaseScript.includes("verifyMacosDmg(dmg,"),
    "macOS release packaging must verify the app signature inside the dmg"
  );
  assert(
    desktopReleaseScript.indexOf("compressMacosDmg(dmg)") <
      desktopReleaseScript.indexOf("verifyMacosDmg(dmg,"),
    "macOS release packaging must verify the signature after ULMO dmg repacking"
  );
  const macosSigningScript = source("scripts/sign-macos-app.mjs");
  for (const required of [
    '"--sign", "-"',
    '"--strict"',
    "Info\\.plist entries=",
    "Sealed Resources version=",
    '"-format", "ULMO"'
  ]) {
    assert(
      macosSigningScript.includes(required),
      `macOS bundle signing is missing ${required}`
    );
  }
  assert(
    desktopReleaseScript.includes("--formats"),
    "desktop release packager must select an explicit platform format"
  );
  assert(
    desktopReleaseScript.includes("buildRpmPackage") &&
      desktopReleaseScript.includes("-linux-${arch}-rpm.rpm"),
    "desktop release packager must build and publish the Linux rpm"
  );
  assert(
    existsSync(path("scripts/build-rpm.mjs")),
    "the Linux rpm builder is missing"
  );
  assert(
    source("scripts/build-rpm.mjs").includes('"_binary_payload w9.xzdio"'),
    "the Linux rpm builder must xz-compress its binary payload"
  );
  assert(
    desktopReleaseScript.includes("const ARCHITECTURES = new Set([\"x86_64\", \"aarch64\"])"),
    "desktop release packager lost its cross-architecture set"
  );
  assert(
    desktopReleaseScript.includes("TARGET_TRIPLES"),
    "desktop release packager lost its target triple map"
  );
  assert(
    desktopReleaseScript.includes('"--target", triple'),
    "cross-architecture packaging must pass --target to cargo packager"
  );
  assert(
    desktopReleaseScript.includes('withField(config, "binariesDir"') &&
      desktopReleaseScript.includes("binariesDir"),
    "cross-architecture packaging must repoint binariesDir at the target triple build directory"
  );
  assert(
    desktopReleaseScript.includes("withoutResources"),
    "deferred-architecture packaging must drop the Linux-only PDFium resources"
  );
  assert(
    desktopReleaseScript.includes('platform === "linux" && arch === "x86_64"'),
    "desktop release packager must gate the approved PDFium runtime to linux-x86_64"
  );
  for (const triple of [
    "x86_64-unknown-linux-gnu",
    "aarch64-unknown-linux-gnu",
    "x86_64-apple-darwin",
    "aarch64-apple-darwin",
    "x86_64-pc-windows-msvc",
    "aarch64-pc-windows-msvc"
  ]) {
    assert(
      desktopReleaseScript.includes(triple),
      `desktop release packager is missing the ${triple} release target`
    );
  }
  const buildChannelScript = source("scripts/build-channel.mjs");
  assert(
    buildChannelScript.includes('"--target", target'),
    "channel build script must forward --target to cargo build"
  );
  for (const required of [
    "x86_64-unknown-linux-gnu",
    "aarch64-unknown-linux-gnu",
    "-fuse-ld=lld",
    "-Wl,--icf=all"
  ]) {
    assert(
      buildChannelScript.includes(required),
      `channel build script is missing Linux lld/ICF wiring ${required}`
    );
  }
  for (const required of [
    "x86_64-pc-windows-msvc",
    "aarch64-pc-windows-msvc",
    "lld-link.exe",
    "link-arg=/OPT:REF",
    "link-arg=/OPT:ICF"
  ]) {
    assert(
      buildChannelScript.includes(required),
      `channel build script is missing Windows lld-link/ICF wiring ${required}`
    );
  }
}

function validateUiStateSafety() {
  const model = source("crates/desktop-model/src/ui_state.rs");
  for (const retained of [
    "load_read_only",
    "load_or_default",
    "backup_snapshot",
    "decode_and_migrate",
    "back_up_corrupt_state",
    "replace_file"
  ]) {
    assert(model.includes(retained), `UI-state safety capability is missing: ${retained}`);
  }
  assert(existsSync(path("crates/backup")), "data backup crate was removed");
  assert(existsSync(path("crates/desktop-runtime/src/home_lock.rs")), "runtime home lock was removed");
}

function validateCurrentReleaseDocs() {
  const runbook = source("docs/operations/release.md");
  const matrix = source("docs/operations/release-packaging-matrix.md");
  assert(
    /published[- ]artifact/.test(runbook),
    "runbook does not preserve published-artifact rollback"
  );
  assert(matrix.includes("package:stable"), "packaging matrix omits the stable desktop package");
  assert(
    runbook.includes("release-notes-v<version>.md") &&
      runbook.includes("vibex-release-notes.md") &&
      runbook.includes("crates/vibex-ui/whats-new/<version>.json") &&
      runbook.includes("scripts/release-notes.mjs"),
    "runbook does not document the localized release-notes asset and bundled What's New summary"
  );
  // The runbook is where a release owner learns what the Release page will
  // carry, so the composed parts and the deliberate omission have to stay
  // documented next to it.
  for (const required of [
    "scripts/release-body.mjs",
    "--notes-file",
    "New Contributors",
    "Downloads"
  ]) {
    assert(runbook.includes(required), `runbook does not document the release page: ${required}`);
  }
}

function validateDependencyAndSupplyChain() {
  const metadata = JSON.parse(
    execFileSync("cargo", ["metadata", "--locked", "--no-deps", "--format-version", "1"], {
      cwd: ROOT,
      encoding: "utf8",
      maxBuffer: 128 * 1024 * 1024,
      timeout: 60_000
    })
  );
  assert(metadata.packages.some((pkg) => pkg.name === "vibex-desktop"), "current desktop Cargo package is missing");
  assert(!metadata.packages.some((pkg) => pkg.name === "vibex-desktop-gpui"), "old desktop Cargo package remains");
  const policy = readJson("docs/licenses/desktop-policy.json");
  const packageJson = readJson("package.json");
  const fontVersion = packageJson.devDependencies?.["@fontsource-variable/inter"];
  const desktopAssets = source("apps/desktop/src/assets.rs");
  assert(fontVersion === "5.2.8", "GPUI build-time Inter dependency is not pinned at the workspace root");
  assert(
    desktopAssets.includes(`@fontsource-variable+inter@${fontVersion}/`),
    "GPUI embedded Inter path does not match the declared workspace dependency"
  );
  const appIcons = policy.assetInputs?.find(
    (input) => input.id === "vibex-desktop-application-icons"
  );
  assert(appIcons?.root === "apps/desktop/assets/app-icons", "application icon ownership drifted");
  const sbom = readJson("docs/licenses/desktop.cdx.json");
  assert(sbom.bomFormat === "CycloneDX" && sbom.components?.length > 0, "release SBOM is invalid");
}

function validateServerRelease() {
  const dockerfile = source("deploy/server/Dockerfile.build");
  assert(
    dockerfile.includes("FROM debian:bookworm-slim@sha256:"),
    "server builder must pin the Debian 12 base image by digest"
  );
  assert(
    dockerfile.includes("--default-toolchain 1.100.0"),
    "server builder must pin the workspace Rust toolchain"
  );
  for (const required of [
    "gcc-aarch64-linux-gnu",
    "g++-aarch64-linux-gnu",
    "CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER"
  ]) {
    assert(dockerfile.includes(required), `server builder is missing ${required}`);
  }
  for (const required of [
    "scripts/check-server-artifact.mjs",
    "scripts/package-server-release.mjs"
  ]) {
    assert(existsSync(path(required)), `server release script is missing: ${required}`);
  }

  const workflow = workflowSource(".github/workflows/release.yml");
  for (const required of [
    "name: Server Linux",
    "deploy/server/Dockerfile.build",
    "cargo build -p vibex-server --release --locked",
    "for arch in x86_64 aarch64",
    "--max-glibc 2.35",
    "scripts/check-server-artifact.mjs",
    "scripts/package-server-release.mjs",
    "--server-artifact",
    "require_artifact_class 'vibex-server-*-linux-x86_64.tar.gz'",
    "require_artifact_class 'vibex-server-*-linux-aarch64.tar.gz'",
    "name: server-linux-${{ github.sha }}",
    // The macOS server job has one matrix entry per architecture, so a shared
    // artifact name makes the two uploads overwrite each other and the
    // aggregate job fails the release as missing an architecture.
    "name: server-macos-${{ matrix.arch }}-${{ github.sha }}"
  ]) {
    assert(workflow.includes(required), `publish workflow is missing server release contract ${required}`);
  }
  assert(
    workflow.includes("docker run --rm"),
    "server artifact must be linked inside the pinned builder, not on the runner"
  );

  const manifest = source("crates/app-update/src/manifest.rs");
  assert(manifest.includes("pub struct ServerArtifact"), "update manifest has no headless server artifact type");
  assert(manifest.includes("server_artifacts"), "update manifest has no server artifact field");
  const generator = source("crates/app-update/src/bin/vibex-update-manifest.rs");
  assert(generator.includes("--server-artifact"), "manifest generator cannot add a server artifact");
}

// Three-part numeric comparison, used to keep the flake from claiming a
// release the workspace has not reached yet.
function compareVersions(left, right) {
  const parse = (value) => value.split(".").map((part) => Number.parseInt(part, 10));
  const a = parse(left);
  const b = parse(right);
  for (let index = 0; index < Math.max(a.length, b.length); index += 1) {
    const delta = (a[index] ?? 0) - (b[index] ?? 0);
    if (delta !== 0) return Math.sign(delta);
  }
  return 0;
}

// The flake republishes the Linux release binaries instead of building Vibex.
// Keep the parts that make a prebuilt payload runnable on NixOS, the desktop
// entry that puts Vibex in the application menu, and the release-time bump
// under contract: a change to any of them breaks the install the issue asked
// for, and none of it is exercised by the Rust or TypeScript gates.
function validateNixFlake() {
  assert(existsSync(path("flake.nix")), "the official Nix flake is missing");
  assert(existsSync(path("flake.lock")), "the Nix flake is not locked");
  const flake = source("flake.nix");
  const pinned = /^\s*version = "([^"]+)";$/mu.exec(flake)?.[1];
  // The flake is bumped after a release publishes, so between the version bump
  // in `package.json` and the `publish-nix.yml` commit it legitimately trails
  // the workspace. It must never run ahead: that would pin a payload the
  // Release does not carry yet.
  const workspaceVersion = readJson("package.json").version;
  assert(
    /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/u.test(pinned ?? ""),
    `flake.nix pins a non-stable version: ${pinned}`
  );
  assert(
    compareVersions(pinned, workspaceVersion) <= 0,
    `flake.nix pins ${pinned}, ahead of the workspace ${workspaceVersion}`
  );
  for (const system of ["x86_64-linux", "aarch64-linux"]) {
    const hash = new RegExp(`^\\s*${system} = "sha256-[A-Za-z0-9+/=]+";$`, "mu");
    assert(hash.test(flake), `flake.nix has no ${system} release payload hash`);
  }
  for (const required of [
    // Without these the published ELF tree cannot start on NixOS: the
    // interpreter and RUNPATH still point at /lib64 and /usr/lib.
    "autoPatchelfHook",
    "runtimeDependencies",
    // GTK reads its modules, pixbuf loaders and schemas from the environment,
    // so the desktop binary is launched through a wrapper.
    "wrapGAppsHook3",
    "wrapGApp",
    // The application-menu surface the request names.
    "vibex-desktop.desktop",
    "startupWMClass",
    // The GUI resolves PDFium at ../lib/vibex-desktop/pdfium next to its own
    // binary, the same layout every other Linux package ships.
    "usr/lib/vibex-desktop",
    // The terminal client ships beside the GUI so a shell user needs nothing
    // extra; its launcher is a shell script, not an ELF.
    "usr/bin/vibex-tui",
    "usr/bin/vibex"
  ]) {
    assert(flake.includes(required), `flake.nix is missing ${required}`);
  }
  assert(
    flake.includes("github:NixOS/nixpkgs/nixos-unstable"),
    "flake.nix does not track nixpkgs-unstable"
  );
  assert(
    flake.includes('vibex-${version}-linux-${arch}-deb.deb'),
    "flake.nix no longer republishes the published Linux .deb"
  );

  const workflow = workflowSource(".github/workflows/publish-nix.yml");
  for (const required of [
    "types: [published]",
    "scripts/publish-nix.mjs",
    "flake.nix",
    "RELEASE_PRERELEASE",
    "gh release download",
    "nix flake check",
    "contents: write",
    "nix build .#vibex",
    "vibex-desktop.desktop"
  ]) {
    assert(workflow.includes(required), `Nix workflow is missing ${required}`);
  }
  assert(
    workflow.includes("is not a stable x.y.z release"),
    "Nix workflow does not refuse a prerelease tag"
  );
  // `publish-nix.yml` listens for `release: published`, but GitHub never starts
  // a workflow from an event the default token produced, so the publish job has
  // to dispatch it explicitly.
  assert(
    workflowSource(".github/workflows/release.yml").includes("gh workflow run publish-nix.yml"),
    "publish workflow does not dispatch the Nix workflow; the Release event alone never reaches it"
  );
  const converter = source("scripts/publish-nix.mjs");
  for (const required of ["--version", "sha256-", "flake.nix", "assertStable"]) {
    assert(converter.includes(required), `publish-nix.mjs is missing ${required}`);
  }
}

function validateSelfTest() {
  const tampered = source("apps/desktop/Packager.stable.toml").replace(
    'identifier = "dev.vibex.desktop"',
    'identifier = "dev.vibex.tampered"'
  );
  let rejected = false;
  try {
    assert(tampered.includes('identifier = "dev.vibex.desktop"'), "fixture package id drifted");
  } catch {
    rejected = true;
  }
  assert(rejected, "release checker self-test accepted a drifted stable package identity");

  const configPath = "apps/desktop/Packager.stable.toml";
  const missingWaylandExclusion = source(configPath).replace(
    REQUIRED_APPIMAGE_EXCLUDED_LIBS,
    'excludedLibs = ["libpdfium.so"]'
  );
  rejected = false;
  try {
    validateAppImageGraphicsBoundary(configPath, missingWaylandExclusion);
  } catch {
    rejected = true;
  }
  assert(rejected, "release checker self-test accepted bundled Wayland libraries");

  const aheadFlake = source("flake.nix").replace(
    /^\s*version = "([^"]+)";$/mu,
    '      version = "99.0.0";'
  );
  rejected = false;
  try {
    const pinned = /^\s*version = "([^"]+)";$/mu.exec(aheadFlake)?.[1];
    assert(
      compareVersions(pinned, readJson("package.json").version) <= 0,
      "fixture flake version ran ahead of the workspace"
    );
  } catch {
    rejected = true;
  }
  assert(rejected, "release checker self-test accepted a flake pinned ahead of the workspace");
}

function validateNightlyRelease() {
  const workflow = workflowSource(".github/workflows/nightly-release.yml");
  for (const required of [
    "vibex-ai/vibex-nightly",
    "VIBEX_NIGHTLY_RELEASE_TOKEN",
    "scripts/nightly-plan.mjs",
    "scripts/inject-nightly-version.mjs",
    "scripts/nightly-notes.mjs",
    "scripts/prune-nightly-releases.mjs",
    "--channel nightly",
    "VIBEX_RELEASE_CHANNEL: nightly",
    "vibex-source-sha:"
  ]) {
    assert(workflow.includes(required), `nightly release workflow is missing ${required}`);
  }
  const aurNightly = source("packaging/aur/vibex-nightly-bin/PKGBUILD");
  assert(/^pkgname=vibex-nightly-bin$/mu.test(aurNightly), "nightly AUR package name drifted");
  assert(
    aurNightly.includes("vibex-ai/vibex-nightly"),
    "nightly AUR PKGBUILD must download from vibex-ai/vibex-nightly"
  );
  assert(
    aurNightly.includes("conflicts=('vibex' 'vibex-bin')"),
    "nightly AUR PKGBUILD must conflict with vibex and vibex-bin"
  );
  assert(
    aurNightly.includes("StartupWMClass=dev.vibex.desktop"),
    "nightly AUR desktop entry must keep the stable window class"
  );
  assert(
    source("scripts/compress-deb.mjs").includes("normalizeControlTarVersion"),
    "compress-deb.mjs must normalize Debian prerelease versions with ~"
  );
  assert(
    source("docs/operations/release.md").includes("## Nightly"),
    "docs/operations/release.md is missing the Nightly section"
  );
}

const checks = [
  runCheck("stable_identity", validateStableIdentity),
  runCheck("packaging", validatePackaging),
  runCheck("server_release", validateServerRelease),
  runCheck("nix_flake", validateNixFlake),
  runCheck("nightly_release", validateNightlyRelease),
  runCheck("ui_state_safety", validateUiStateSafety),
  runCheck("current_release_docs", validateCurrentReleaseDocs),
  runCheck("dependency_and_supply_chain", validateDependencyAndSupplyChain)
];
if (SELF_TEST) checks.push(runCheck("checker_self_test", validateSelfTest));

const commit = currentCommit();
assert(!WRITE || commit, "release preflight evidence requires a committed HEAD");

const report = {
  schemaVersion: "release-preflight.v3",
  generatedAtMs: Date.now(),
  commit: commit ?? "uncommitted-worktree",
  cargoLockSha256: sha256("Cargo.lock"),
  overallStatus: checks.every((check) => check.status === "pass") ? "pass" : "fail",
  releaseOwner: "apps/desktop",
  rollbackMechanism: "published_release_artifacts",
  acceptedPdfiumApprovedArchitectures: EXPECTED_PDFIUM_APPROVED_ARCHITECTURES,
  checks
};

if (WRITE) {
  const evidencePath = path("docs/release/release-preflight.json");
  // The evidence directory is not tracked, so a fresh checkout does not have
  // it; create it instead of failing the documented `pnpm release:preflight`.
  writeFileAtomically(evidencePath, `${JSON.stringify(report, null, 2)}\n`);
}
console.log(JSON.stringify(report, null, 2));
if (report.overallStatus !== "pass") process.exitCode = 1;
