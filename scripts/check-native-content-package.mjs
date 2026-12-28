import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import console from "node:console";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, statSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const REVIEW = JSON.parse(
  readFileSync(resolve(ROOT, "docs/licenses/pdfium-7881-review.json"), "utf8")
);
const DEB = resolve(
  ROOT,
  "target/hosted-packages/vibex-desktop_0.1.1_amd64.deb"
);
const APPIMAGE = resolve(
  ROOT,
  "target/hosted-packages/vibex-desktop_0.1.1_x86_64.AppImage"
);
const PREPARED = resolve(ROOT, "target/native/pdfium/linux-x86_64");
const PACKAGE_RESOURCE = "usr/lib/vibex-desktop/pdfium";

function fail(message) {
  throw new Error(message);
}

function assert(condition, message) {
  if (!condition) fail(message);
}

function resolveTempBaseDir() {
  try {
    const preferred = process.env.TMPDIR?.trim() || join(homedir(), "tmp");
    mkdirSync(preferred, { recursive: true, mode: 0o700 });
    return preferred;
  } catch {
    return tmpdir();
  }
}

function sha256(path) {
  return createHash("sha256").update(readFileSync(path)).digest("hex");
}

// `vibex status` prints `key=value` lines, one fact per line. A value may be
// absent (`endpoint` only exists for a remote seat), so the parser keeps what
// it is given rather than inventing defaults.
function parseStatus(output) {
  const facts = {};
  for (const line of output.split("\n")) {
    const separator = line.indexOf("=");
    if (separator <= 0) continue;
    facts[line.slice(0, separator)] = line.slice(separator + 1);
  }
  return facts;
}

function run(command, args, options = {}) {
  const result = spawnSync(command, args, {
    cwd: options.cwd ?? ROOT,
    encoding: "utf8",
    env: { ...process.env, LC_ALL: "C", ...(options.env ?? {}) },
    maxBuffer: 128 * 1024 * 1024,
    timeout: options.timeout ?? 120_000
  });
  if (result.error) fail(`${command} failed to start: ${result.error.message}`);
  if (result.status !== 0) {
    process.stderr.write(result.stderr ?? "");
    process.stdout.write(result.stdout ?? "");
    fail(`${command} ${args.join(" ")} failed with status ${result.status ?? "unknown"}`);
  }
  return result.stdout.trim();
}

function fileIdentity(path) {
  assert(existsSync(path) && statSync(path).isFile(), `missing package file ${path}`);
  return { bytes: statSync(path).size, sha256: sha256(path) };
}

function elfIdentity(path) {
  const notes = run("readelf", ["-n", path]);
  const dynamic = run("readelf", ["-d", path]);
  const buildId = notes.match(/Build ID: ([0-9a-f]+)/)?.[1] ?? fail(`missing Build ID: ${path}`);
  const needed = [...dynamic.matchAll(/Shared library: \[([^\]]+)\]/g)]
    .map((match) => match[1])
    .sort();
  const runpath = dynamic.match(/Library runpath: \[([^\]]+)\]/)?.[1] ?? null;
  return { buildId, needed, runpath };
}

function verifyLicenseBundle(root, label) {
  for (const license of REVIEW.licenseFiles) {
    const path = join(root, license.path);
    assert(existsSync(path), `${label} license is missing: ${license.path}`);
    assert(sha256(path) === license.sha256, `${label} license hash drifted: ${license.path}`);
  }
  assert(existsSync(join(root, "PDFIUM-NOTICE.md")), `${label} PDFium notice is missing`);
  assert(existsSync(join(root, "manifest.json")), `${label} PDFium manifest is missing`);
}

function probe(binary, args = []) {
  return JSON.parse(run(binary, [...args, "--probe"]));
}

function validate() {
  assert(REVIEW.review.status === "approved_for_linux_distribution", "PDFium is not approved");
  const archive = REVIEW.archives.find((candidate) => candidate.target === "linux-x86_64");
  assert(archive, "Linux PDFium archive review is missing");
  run("node", ["scripts/prepare-pdfium-runtime.mjs", "--offline"]);
  assert(fileIdentity(join(PREPARED, archive.libraryPath)).sha256 === archive.librarySha256,
    "prepared PDFium source hash drifted");

  assert(existsSync(DEB), "native-content .deb is missing");
  assert(existsSync(APPIMAGE), "native-content AppImage is missing");
  const temporary = mkdtempSync(join(resolveTempBaseDir(), "vibex-native-content-package-"));
  try {
    const debRoot = join(temporary, "deb");
    run("dpkg-deb", ["-x", DEB, debRoot]);
    run(APPIMAGE, ["--appimage-extract"], { cwd: temporary });
    const appImageRoot = join(temporary, "squashfs-root");
    const debPdfium = join(debRoot, PACKAGE_RESOURCE);
    const appImagePdfium = join(appImageRoot, PACKAGE_RESOURCE);
    const debLibrary = join(debPdfium, archive.libraryPath);
    const appImageLibrary = join(appImagePdfium, archive.libraryPath);

    const debIdentity = fileIdentity(debLibrary);
    assert(debIdentity.bytes === archive.libraryBytes, ".deb PDFium byte count drifted");
    assert(debIdentity.sha256 === archive.librarySha256, ".deb PDFium hash drifted");
    verifyLicenseBundle(debPdfium, ".deb");
    verifyLicenseBundle(appImagePdfium, "AppImage");

    const sourceElf = elfIdentity(join(PREPARED, archive.libraryPath));
    const appImageElf = elfIdentity(appImageLibrary);
    assert(appImageElf.buildId === sourceElf.buildId, "AppImage PDFium Build ID drifted");
    assert(JSON.stringify(appImageElf.needed) === JSON.stringify(sourceElf.needed),
      "AppImage PDFium NEEDED set drifted");
    assert(appImageElf.runpath === "$ORIGIN", "AppImage PDFium RUNPATH is not the bounded transform");

    const debProbe = probe(join(debRoot, "usr/bin/vibex-desktop"));
    const appImageProbe = probe(APPIMAGE, ["--appimage-extract-and-run"]);
    assert(JSON.stringify(debProbe) === JSON.stringify(appImageProbe),
      ".deb and AppImage probes differ");

    // On Linux, `vibex` and `vibex-tui` are multicall launchers beside
    // `vibex-desktop` that forward into `--vibex-cli`. Both must reach PATH in
    // the package, and `vibex status` prints one `key=value` line per fact.
    const debClient = join(debRoot, "usr/bin/vibex");
    assert(existsSync(debClient), ".deb is missing the vibex multicall launcher");
    const clientStatus = parseStatus(run(debClient, ["status"]));
    assert(typeof clientStatus.home === "string" && clientStatus.home.length > 0,
      "the packaged vibex client does not report a home directory");
    assert(clientStatus.version.length > 0, "the packaged vibex client reports no version");
    assert(clientStatus.channel === "preview",
      `the preview .deb client reports channel ${clientStatus.channel}`);
    assert(clientStatus["channel-source"] === "packaged",
      "the packaged client does not answer from its compiled channel");
    const appImageClient = join(appImageRoot, "usr/bin/vibex");
    assert(existsSync(appImageClient), "the AppImage is missing the vibex multicall launcher");

    // The explicit name is a launcher installed beside `vibex`, and it must
    // reach the same multicall binary the package put on PATH.
    const debLauncher = join(debRoot, "usr/bin/vibex-tui");
    assert(existsSync(debLauncher), ".deb is missing the vibex-tui launcher");
    const launcherStatus = parseStatus(run(debLauncher, ["status"]));
    assert(launcherStatus.home === clientStatus.home && launcherStatus.version === clientStatus.version,
      "the vibex-tui launcher does not run the packaged vibex client");
    const appImageLauncher = join(appImageRoot, "usr/bin/vibex-tui");
    assert(existsSync(appImageLauncher), "the AppImage is missing the vibex-tui launcher");

    console.log(JSON.stringify({
      status: "passed",
      deb: fileIdentity(DEB),
      appImage: fileIdentity(APPIMAGE),
      pdfium: {
        sourceSha256: archive.librarySha256,
        appImageSha256: sha256(appImageLibrary),
        buildId: sourceElf.buildId,
        needed: sourceElf.needed,
        appImageRunpath: appImageElf.runpath,
        licenseFiles: REVIEW.licenseFiles.length
      }
    }, null, 2));
  } finally {
    rmSync(temporary, { recursive: true, force: true });
  }
}

try {
  validate();
} catch (error) {
  console.error(error.message);
  process.exit(1);
}
