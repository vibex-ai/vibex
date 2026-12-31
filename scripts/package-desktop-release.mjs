import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import {
  chmodSync,
  closeSync,
  constants as fsConstants,
  copyFileSync,
  existsSync,
  linkSync,
  lstatSync,
  mkdirSync,
  openSync,
  readdirSync,
  readFileSync,
  readSync,
  renameSync,
  rmSync,
  statSync,
  writeFileSync
} from "node:fs";
import { homedir } from "node:os";
import { basename, dirname, join, relative, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import { buildRpmPackage } from "./build-rpm.mjs";
import { compressDebPackage } from "./compress-deb.mjs";
import { compressMacosDmg, verifyMacosDmg } from "./sign-macos-app.mjs";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const PLATFORMS = new Set(["linux", "macos", "windows"]);
// Cross-packaged architectures are released as deb (Linux), dmg (macOS), and
// NSIS (Windows); cargo-packager 0.11.8 supports the deb, dmg, and nsis
// bundlers for cross targets, while AppImage (linuxdeploy) is host-arch only.
const ARCHITECTURES = new Set(["x86_64", "aarch64"]);
const CHANNELS = new Set(["preview", "rc", "stable"]);
const TARGET_TRIPLES = {
  "linux-x86_64": "x86_64-unknown-linux-gnu",
  "linux-aarch64": "aarch64-unknown-linux-gnu",
  "macos-x86_64": "x86_64-apple-darwin",
  "macos-aarch64": "aarch64-apple-darwin",
  "windows-x86_64": "x86_64-pc-windows-msvc",
  "windows-aarch64": "aarch64-pc-windows-msvc"
};
// Keep macOS input dimensions within cargo-packager's supported ICNS types.
//
// macOS draws an app icon exactly as the bundle provides it, so these are the
// icon-grid renditions, not the full-bleed Linux/Windows artwork: an 824x824
// body inside a 1024x1024 canvas (100 px transparent margin on every side) with
// the platform corner radius of 185.4 px. A full-bleed rendition renders about
// a quarter larger than neighbouring Dock icons.
const MACOS_ICON_INPUTS = [
  "assets/app-icons/icon-macos-16.png",
  "assets/app-icons/icon-macos-32.png",
  "assets/app-icons/icon-macos-48.png",
  "assets/app-icons/icon-macos-128.png",
  "assets/app-icons/icon-macos-256.png"
];

function fail(message) {
  throw new Error(message);
}

const HASH_CHUNK_BYTES = 1024 * 1024;
let atomicWriteCounter = 0;

function nextSiblingTempPath(targetPath) {
  const seq = atomicWriteCounter++;
  return join(
    dirname(targetPath),
    `.${basename(targetPath)}.tmp.${process.pid}.${Date.now()}.${seq}`
  );
}

export function writeFileAtomically(targetPath, content, options = {}) {
  mkdirSync(dirname(targetPath), { recursive: true });
  const writeOptions =
    typeof content === "string"
      ? { encoding: "utf8", ...options, flag: "wx" }
      : { ...options, flag: "wx" };
  let tempPath = "";
  for (let attempt = 0; attempt < 64; attempt += 1) {
    const candidate = nextSiblingTempPath(targetPath);
    try {
      writeFileSync(candidate, content, writeOptions);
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
    fail(`could not allocate unique temporary file for ${targetPath}`);
  }
  try {
    renameSync(tempPath, targetPath);
  } catch (error) {
    rmSync(tempPath, { force: true });
    throw error;
  }
}

export function copyFileToUniqueTemp(sourcePath, destinationPath) {
  mkdirSync(dirname(destinationPath), { recursive: true });
  for (let attempt = 0; attempt < 64; attempt += 1) {
    const candidate = nextSiblingTempPath(destinationPath);
    try {
      copyFileSync(sourcePath, candidate, fsConstants.COPYFILE_EXCL);
      return candidate;
    } catch (error) {
      if (error && typeof error === "object" && error.code === "EEXIST") {
        continue;
      }
      rmSync(candidate, { force: true });
      throw error;
    }
  }
  fail(`could not allocate unique staging file for ${destinationPath}`);
}

export function readElfMagic(filePath) {
  const header = Buffer.alloc(4);
  const fd = openSync(filePath, "r");
  try {
    let offset = 0;
    while (offset < header.length) {
      const bytesRead = readSync(fd, header, offset, header.length - offset, offset);
      if (bytesRead <= 0) break;
      offset += bytesRead;
    }
    return header.subarray(0, offset);
  } finally {
    closeSync(fd);
  }
}

function parseArguments() {
  const values = process.argv.slice(2);
  const argumentsByName = {};
  for (let index = 0; index < values.length; index += 1) {
    const flag = values[index];
    if (!flag.startsWith("--")) fail(`unexpected argument ${flag}`);
    const value = values[++index];
    if (!value || value.startsWith("--")) fail(`${flag} requires a value`);
    argumentsByName[flag.slice(2)] = value;
  }
  for (const name of ["platform", "channel", "version"]) {
    if (!argumentsByName[name]) fail(`--${name} is required`);
  }
  if (!PLATFORMS.has(argumentsByName.platform)) {
    fail(`unsupported desktop platform: ${argumentsByName.platform}`);
  }
  if (!CHANNELS.has(argumentsByName.channel)) {
    fail(`unsupported release channel: ${argumentsByName.channel}`);
  }
  if (argumentsByName.arch && !ARCHITECTURES.has(argumentsByName.arch)) {
    fail(`unsupported desktop architecture: ${argumentsByName.arch}`);
  }
  return argumentsByName;
}

function repositoryPath(value) {
  return relative(ROOT, value).split("\\").join("/");
}

function read(path) {
  return readFileSync(join(ROOT, path), "utf8");
}

function run(command, args, options = {}) {
  console.log(`> ${command} ${args.join(" ")}`);
  const result = spawnSync(command, args, {
    cwd: ROOT,
    env: options.env ?? process.env,
    stdio: "inherit",
    windowsHide: true
  });
  if (result.error) fail(`${command} failed to start: ${result.error.message}`);
  if (result.status !== 0) fail(`${command} exited with status ${result.status ?? "unknown"}`);
}

function fieldValue(source, field) {
  const match = source.match(new RegExp(`^${field}\\s*=\\s*"((?:[^"\\\\]|\\\\.)*)"$`, "m"));
  if (!match) fail(`Packager configuration is missing ${field}`);
  return match[1];
}

function withField(source, field, value) {
  const line = `${field} = ${JSON.stringify(value)}`;
  const pattern = new RegExp(`^${field}\\s*=.*$`, "m");
  if (!pattern.test(source)) fail(`generic Packager configuration is missing ${field}`);
  return source.replace(pattern, line);
}

function withIcons(source, icons) {
  const pattern = /^icons\s*=\s*\[[\s\S]*?^\]\n/m;
  if (!pattern.test(source)) fail("generic Packager configuration is missing icons");
  const replacement = [
    "icons = [",
    ...icons.map((icon) => `  ${JSON.stringify(icon)},`),
    "]",
    ""
  ].join("\n");
  return source.replace(pattern, replacement);
}

function withoutResources(source) {
  const pattern = /^resources\s*=\s*\[[\s\S]*?^\]\n/m;
  if (!pattern.test(source)) fail("channel Packager configuration is missing resources");
  return source.replace(pattern, "");
}

function escapeRegExp(value) {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

export function withoutBinary(source, binaryPath) {
  const pattern = new RegExp(
    `(?:^#.*\\n)*^\\[\\[binaries\\]\\]\\n(?:^(?!\\[)[^\\n]*\\n)*?^path\\s*=\\s*"${escapeRegExp(binaryPath)}"\\n(?:^(?!\\[)[^\\n]*\\n)*`,
    "m"
  );
  if (!pattern.test(source)) {
    fail(`generic Packager configuration is missing binary ${binaryPath}`);
  }
  return source.replace(pattern, "");
}

function shellQuoted(value) {
  return `'${value.split("'").join("'\\''")}'`;
}

// cargo-packager signs a bundle only for a configured signing identity, and
// that signing always adds the hardened runtime and a secure timestamp. Until a
// Developer ID certificate exists, the bundle is ad-hoc signed by a hook
// instead: the hook runs ahead of every format, and ahead of the dmg format the
// finished app bundle is waiting to be packed into it.
function withMacosBundleSigning(source, appBundle) {
  if (/^beforeEachPackageCommand\s*=/m.test(source)) {
    fail("generic Packager configuration already sets beforeEachPackageCommand");
  }
  const hook = [process.execPath, join(ROOT, "scripts", "sign-macos-app.mjs"), appBundle]
    .map(shellQuoted)
    .join(" ");
  // A top-level key has to precede the first table header.
  return `beforeEachPackageCommand = ${JSON.stringify(hook)}\n${source}`;
}

function writePlatformConfig(
  platform,
  arch,
  channel,
  triple,
  cross,
  packageDirectory,
  binariesDirOverride = null
) {
  let config;
  if (platform === "linux") {
    // The Linux ARM64 deb omits the PDFium resource payload: its distribution
    // approval covers linux-x86_64 only, mirroring the macOS/Windows packages.
    config = withoutResources(read(`apps/desktop/Packager.${channel}.toml`));
  } else {
    const channelConfig = read(`apps/desktop/Packager.${channel}.toml`);
    config = read("apps/desktop/Packager.toml");
    for (const field of ["name", "productName", "version", "identifier", "description"]) {
      config = withField(config, field, fieldValue(channelConfig, field));
    }
    if (platform === "macos") {
      config = withIcons(config, MACOS_ICON_INPUTS);
      // macOS dispatches `vibex` through the multicall `vibex-desktop` binary
      // via a relative `Contents/MacOS/vibex -> vibex-desktop` symlink created
      // before bundle signing, avoiding a second ~200 MiB static Mach-O copy.
      config = withoutBinary(config, "vibex");
      // The Windows launcher is a batch file, so it only belongs to the NSIS
      // package. macOS and Linux add their own launcher, and a `.cmd` inside an
      // `.app` would be dead weight the signature has to seal.
      config = config.replace(
        /^resources = \[[\s\S]*?^\]\n/m,
        "",
      );
      config = config.replace(/\n\[nsis\][\s\S]*$/, "\n");
      const appBundle = join(packageDirectory, `${fieldValue(channelConfig, "productName")}.app`);
      config = withMacosBundleSigning(config, appBundle);
    }
    if (platform === "windows") {
      // NSIS cannot carry the user's whole PATH in a variable, so the installer
      // delegates both edits to this helper. It has to sit beside the app in
      // the package; the NSIS template copies it there and deletes it on
      // uninstall.
      config += [
        "",
        "[[binaries]]",
        'path = "vibex-installer-env"',
        "main = false",
        ""
      ].join("\n");
    }
  }
  if (binariesDirOverride) {
    config = withField(config, "binariesDir", binariesDirOverride);
  } else if (cross) {
    config = withField(config, "binariesDir", `../../target/${triple}/release`);
  }
  const output = join(
    ROOT,
    "apps",
    "desktop",
    `.Packager.release-${process.pid}-${channel}-${platform}-${arch}.toml`
  );
  writeFileAtomically(output, config);
  return output;
}

// Stages Windows release binaries into a dedicated per-run directory where the
// thin console proxy `vibex-cli-proxy.exe` is exposed as `vibex.exe`. This
// keeps `vibex` as a first-class `[[binaries]]` entry for cargo-packager while
// avoiding a filename collision with standalone `vibex-client` (`apps/tui`).
export function stageWindowsBinaries({
  sourceDir,
  stageDir,
  linkFile = linkSync,
  copyFile = copyFileSync
}) {
  const entries = [
    ["vibex-desktop.exe", "vibex-desktop.exe"],
    ["vibex-cli-proxy.exe", "vibex.exe"],
    ["vibex-installer-env.exe", "vibex-installer-env.exe"]
  ];
  rmSync(stageDir, { recursive: true, force: true });
  mkdirSync(stageDir, { recursive: true });
  for (const [sourceName, stagedName] of entries) {
    const sourcePath = join(sourceDir, sourceName);
    if (!existsSync(sourcePath)) {
      fail(`missing built Windows binary ${sourcePath}`);
    }
    const destinationPath = join(stageDir, stagedName);
    try {
      linkFile(sourcePath, destinationPath);
    } catch (error) {
      if (
        error &&
        typeof error === "object" &&
        (error.code === "EXDEV" || error.code === "EPERM" || error.code === "ENOSYS")
      ) {
        copyFile(sourcePath, destinationPath);
      } else {
        throw error;
      }
    }
  }
  return stageDir;
}

function filesUnder(directory) {
  if (!existsSync(directory)) return [];
  const files = [];
  for (const entry of readdirSync(directory, { withFileTypes: true })) {
    const path = join(directory, entry.name);
    if (entry.isDirectory()) files.push(...filesUnder(path));
    else if (entry.isFile()) files.push(path);
  }
  return files;
}

function exactlyOne(values, label) {
  if (values.length !== 1) {
    fail(`expected exactly one ${label}, found ${values.length}`);
  }
  return values[0];
}

function hostArchitecture() {
  if (process.arch === "x64") return "x86_64";
  if (process.arch === "arm64") return "aarch64";
  return fail(`unsupported host architecture: ${process.arch}`);
}

function normalizedArtifacts(platform, arch, version, packageDirectory) {
  const files = filesUnder(packageDirectory);
  if (platform === "linux") {
    const deb = exactlyOne(
      files.filter((path) => path.endsWith(".deb")),
      "Linux deb package"
    );
    const rpm = exactlyOne(
      files.filter((path) => path.endsWith(".rpm")),
      "Linux rpm package"
    );
    const artifacts = [
      {
        source: deb,
        name: `vibex-${version}-linux-${arch}-deb.deb`,
        package: "deb",
        os: "linux",
        arch
      },
      {
        source: rpm,
        name: `vibex-${version}-linux-${arch}-rpm.rpm`,
        package: "rpm",
        os: "linux",
        arch
      }
    ];
    if (arch === "x86_64") {
      const appImage = exactlyOne(
        files.filter((path) => path.endsWith(".AppImage")),
        "Linux AppImage package"
      );
      artifacts.push({
        source: appImage,
        name: `vibex-${version}-linux-x86_64-appimage.AppImage`,
        package: "appimage",
        os: "linux",
        arch: "x86_64"
      });
    }
    return artifacts;
  }
  const extension = platform === "macos" ? ".dmg" : ".exe";
  const source = exactlyOne(
    files.filter((path) => path.toLowerCase().endsWith(extension)),
    `${platform} package`
  );
  const packageName = platform === "macos" ? "app" : "nsis";
  return [
    {
      source,
      name: `vibex-${version}-${platform}-${arch}-${packageName}.${platform === "macos" ? "dmg" : "exe"}`,
      package: packageName,
      os: platform,
      arch
    }
  ];
}

export function digest(filePath) {
  const hash = createHash("sha256");
  const buffer = Buffer.allocUnsafe(HASH_CHUNK_BYTES);
  const fd = openSync(filePath, "r");
  try {
    let bytesRead = 0;
    while ((bytesRead = readSync(fd, buffer, 0, buffer.length, null)) > 0) {
      hash.update(bytesRead === buffer.length ? buffer : buffer.subarray(0, bytesRead));
    }
  } finally {
    closeSync(fd);
  }
  return hash.digest("hex");
}

const MAX_APPRUN_BYTES = 33554432;

function hasValidElfMagic(header) {
  return (
    header.length >= 4 &&
    header[0] === 0x7f &&
    header[1] === 0x45 &&
    header[2] === 0x4c &&
    header[3] === 0x46
  );
}

function inspectCachedAppRun(filePath) {
  let stats;
  try {
    stats = lstatSync(filePath);
  } catch (error) {
    if (error && typeof error === "object" && error.code === "ENOENT") {
      return { exists: false, valid: false };
    }
    throw error;
  }
  if (stats.isSymbolicLink() || !stats.isFile()) {
    return { exists: true, valid: false };
  }
  try {
    return { exists: true, valid: hasValidElfMagic(readElfMagic(filePath)) };
  } catch {
    return { exists: true, valid: false };
  }
}

// cargo-packager 0.11.8 downloads AppRun into `<cache-dir>/.cargo-packager/AppImage/`
// and sets its permissions to 0764. Under umask 0022, copying it into AppDir yields
// mode 0744, which newer continuous appimagetool builds reject because group/other
// execute bits are missing (requires >= 0755). Pre-staging the binary with mode 0755
// causes cargo-packager to skip its download+chmod step and preserve 0755 in AppDir.
export function ensureLinuxAppRun(arch, options = {}) {
  const xdgCache = process.env.XDG_CACHE_HOME;
  const defaultCacheRoot =
    xdgCache && xdgCache.startsWith("/") ? xdgCache : join(homedir(), ".cache");
  const cacheRoot = options.cacheRoot ?? defaultCacheRoot;
  const runCommand = options.runCommand ?? run;
  const toolsDir = join(cacheRoot, ".cargo-packager", "AppImage");
  const appRunPath = join(toolsDir, `AppRun-${arch}`);
  mkdirSync(toolsDir, { recursive: true });

  const cached = inspectCachedAppRun(appRunPath);
  if (cached.valid) {
    chmodSync(appRunPath, 0o755);
    return appRunPath;
  }
  if (cached.exists) {
    rmSync(appRunPath, { force: true, recursive: true });
  }

  const downloadUrl =
    options.url ??
    `https://github.com/tauri-apps/binary-releases/releases/download/apprun-old/AppRun-${arch}`;
  const tempPath = nextSiblingTempPath(appRunPath);
  try {
    runCommand("curl", [
      "-fsSL",
      "--proto",
      "=https",
      "--tlsv1.2",
      "--max-filesize",
      String(MAX_APPRUN_BYTES),
      "--connect-timeout",
      "15",
      "--max-time",
      "120",
      "--retry",
      "3",
      "--retry-delay",
      "2",
      "-o",
      tempPath,
      downloadUrl
    ]);
    const downloaded = inspectCachedAppRun(tempPath);
    if (!downloaded.valid) {
      fail(`downloaded AppRun-${arch} is not a valid ELF executable`);
    }
    chmodSync(tempPath, 0o755);
    renameSync(tempPath, appRunPath);
  } catch (error) {
    rmSync(tempPath, { force: true, recursive: true });
    throw error;
  }
  return appRunPath;
}

function main() {
  const { platform, channel, version } = parseArguments();
  const arch = process.argv.includes("--arch")
    ? process.argv[process.argv.indexOf("--arch") + 1]
    : hostArchitecture();
  const triple = TARGET_TRIPLES[`${platform}-${arch}`];
  if (!triple) fail(`unsupported platform/architecture combination: ${platform}-${arch}`);
  const cross = arch !== hostArchitecture();
  const channelConfig = read(`apps/desktop/Packager.${channel}.toml`);
  const configuredVersion = fieldValue(channelConfig, "version");
  if (configuredVersion !== version) {
    fail(`--version ${version} does not match Packager.${channel}.toml ${configuredVersion}`);
  }
  const packageDirectory = join(ROOT, "target", "release-packages", `${channel}-${platform}-${arch}`);
  const artifactDirectory = join(ROOT, "target", "release-artifacts");
  rmSync(packageDirectory, { recursive: true, force: true });
  rmSync(artifactDirectory, { recursive: true, force: true });
  mkdirSync(packageDirectory, { recursive: true });
  mkdirSync(artifactDirectory, { recursive: true });

  if (platform === "linux" && arch === "x86_64") {
    run(process.execPath, ["scripts/prepare-pdfium-runtime.mjs"]);
    ensureLinuxAppRun(arch);
  }

  const buildEnvironment = { ...process.env, VIBEX_CHANNEL: channel, NO_STRIP: "1" };
  if (process.env.VIBEX_UPDATE_SIGNING_ENABLED === "true" && !process.env.VIBEX_UPDATE_PUBLIC_KEY?.trim()) {
    fail("VIBEX_UPDATE_PUBLIC_KEY is required when updater signing is enabled");
  }
  if (process.env.VIBEX_UPDATE_SIGNING_ENABLED !== "true") {
    delete buildEnvironment.VIBEX_UPDATE_PUBLIC_KEY;
  }
  run(
    process.execPath,
    cross
      ? ["scripts/build-channel.mjs", channel, "--target", triple]
      : ["scripts/build-channel.mjs", channel],
    { env: buildEnvironment }
  );

  let windowsStageDir = null;
  let generatedConfig = null;
  try {
    if (platform === "windows") {
      const cargoTargetRoot = process.env.CARGO_TARGET_DIR?.trim()
        ? resolve(ROOT, process.env.CARGO_TARGET_DIR.trim())
        : join(ROOT, "target");
      windowsStageDir = stageWindowsBinaries({
        sourceDir: cross
          ? join(cargoTargetRoot, triple, "release")
          : join(cargoTargetRoot, "release"),
        stageDir: join(ROOT, "target", "release-packages", `${channel}-${platform}-${arch}-bin`)
      });
    }
    const windowsBinariesDir = windowsStageDir
      ? relative(join(ROOT, "apps", "desktop"), windowsStageDir).split("\\").join("/")
      : null;

    generatedConfig =
      platform === "linux" && arch === "x86_64"
        ? null
        : writePlatformConfig(
            platform,
            arch,
            channel,
            triple,
            cross,
            packageDirectory,
            windowsBinariesDir
          );
    const config = generatedConfig ?? join(ROOT, "apps", "desktop", `Packager.${channel}.toml`);
    // macOS names the app format too: a dmg-only run builds the bundle after
    // the dmg hook has already run, which leaves the bundle unsigned.
    const formats =
      platform === "linux" && arch === "aarch64"
        ? "deb"
        : { linux: "deb,appimage", macos: "app,dmg", windows: "nsis" }[platform];
    run(
      "cargo",
      [
        "packager",
        "--config",
        config,
        "--formats",
        formats,
        "--out-dir",
        packageDirectory,
        ...(cross ? ["--target", triple] : [])
      ],
      { env: buildEnvironment }
    );
    // cargo-packager fixes the deb payload to gzip; xz is what keeps the
    // published package to a fraction of the installed tree.
    if (platform === "linux") {
      for (const entry of readdirSync(packageDirectory)) {
        if (!entry.endsWith(".deb")) continue;
        const result = compressDebPackage(join(packageDirectory, entry));
        if (result) {
          console.log(`${entry}: ${result.before} -> ${result.after} bytes`);
        }
      }
      // cargo-packager 0.11.8 has no rpm bundler, so the reviewed deb payload is
      // repacked by scripts/build-rpm.mjs. The channel configuration supplies
      // the package metadata; the generated cross config only moves the
      // binaries and drops the PDFium resources for the deferred architectures.
      const deb = exactlyOne(
        readdirSync(packageDirectory).filter((entry) => entry.endsWith(".deb")),
        "Linux deb package"
      );
      buildRpmPackage({
        deb: join(packageDirectory, deb),
        outDir: packageDirectory,
        configPath: `apps/desktop/Packager.${channel}.toml`,
        target: triple
      });
    }
  } finally {
    if (generatedConfig) rmSync(generatedConfig, { force: true });
    if (windowsStageDir) rmSync(windowsStageDir, { recursive: true, force: true });
  }

  // Repack cargo-packager's UDZO (zlib) dmg into ULMO (LZMA), then verify the
  // signature inside the final dmg that users actually download.
  if (platform === "macos") {
    const dmg = exactlyOne(
      filesUnder(packageDirectory).filter((path) => path.toLowerCase().endsWith(".dmg")),
      "macOS dmg"
    );
    compressMacosDmg(dmg);
    verifyMacosDmg(dmg, `${fieldValue(channelConfig, "productName")}.app`);
  }

  const artifacts = normalizedArtifacts(platform, arch, version, packageDirectory).map((artifact) => {
    const destination = join(artifactDirectory, artifact.name);
    const tempDest = copyFileToUniqueTemp(artifact.source, destination);
    let sha256;
    let size;
    try {
      size = statSync(tempDest).size;
      if (size <= 0) {
        fail(`staged artifact is empty: ${artifact.name}`);
      }
      sha256 = digest(tempDest);
      renameSync(tempDest, destination);
    } catch (error) {
      rmSync(tempDest, { force: true });
      throw error;
    }
    writeFileAtomically(`${destination}.sha256`, `${sha256}  ${artifact.name}\n`);
    return {
      ...artifact,
      source: repositoryPath(destination),
      size,
      sha256
    };
  });
  writeFileAtomically(
    join(artifactDirectory, "release-assets.json"),
    `${JSON.stringify({ schemaVersion: "vibex-release-assets.v1", platform, arch, channel, version, artifacts }, null, 2)}\n`
  );
  console.log(`Desktop ${platform}-${arch} artifacts written to ${repositoryPath(artifactDirectory)}`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  try {
    main();
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}
