import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import console from "node:console";
import {
  copyFileSync,
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  renameSync,
  rmSync,
  statSync,
  writeFileSync
} from "node:fs";
import { homedir, tmpdir } from "node:os";
import { basename, dirname, join, relative, resolve, sep } from "node:path";
import process from "node:process";
import { fileURLToPath, pathToFileURL } from "node:url";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const REVIEW_PATH = "docs/licenses/pdfium-7881-review.json";
const RELEASE_URL =
  "https://github.com/bblanchon/pdfium-binaries/releases/download/chromium%2F7881";
const OUTPUT_ROOT = resolve(ROOT, "target/native/pdfium");

let stageSeq = 0;

function resolveTempBaseDir() {
  try {
    const preferred = process.env.TMPDIR?.trim() || join(homedir(), "tmp");
    mkdirSync(preferred, { recursive: true, mode: 0o700 });
    return preferred;
  } catch {
    return tmpdir();
  }
}

function fail(message) {
  throw new Error(message);
}

function sha256(content) {
  return createHash("sha256").update(content).digest("hex");
}

function targetFromHost() {
  const key = `${process.platform}-${process.arch}`;
  const targets = {
    "linux-x64": "linux-x86_64",
    "darwin-x64": "macos-x86_64",
    "darwin-arm64": "macos-aarch64",
    "win32-x64": "windows-x86_64"
  };
  return targets[key] ?? fail(`unsupported PDFium host ${key}`);
}

function parseArguments() {
  const args = process.argv.slice(2);
  let target = targetFromHost();
  let offline = false;
  let allowDeferred = false;
  for (let index = 0; index < args.length; index += 1) {
    if (args[index] === "--target") {
      target = args[++index] ?? fail("--target requires a value");
    } else if (args[index] === "--offline") {
      offline = true;
    } else if (args[index] === "--allow-deferred") {
      allowDeferred = true;
    } else {
      fail(`unknown argument ${args[index]}`);
    }
  }
  return { target, offline, allowDeferred };
}

function repositoryPath(path) {
  const absolute = resolve(path);
  if (absolute !== ROOT && !absolute.startsWith(`${ROOT}${sep}`)) {
    fail(`path escapes repository: ${path}`);
  }
  return relative(ROOT, absolute).split(sep).join("/");
}

function verifyFile(path, bytes, digest, label) {
  if (!existsSync(path) || !statSync(path).isFile()) fail(`${label} is missing`);
  const content = readFileSync(path);
  if (content.length !== bytes) fail(`${label} byte count changed`);
  if (sha256(content) !== digest) fail(`${label} SHA-256 changed`);
  return content;
}

function manifestFor(review, archive, output) {
  return {
    schemaVersion: "vibex-pdfium-runtime.v1",
    engineVersion: review.engine.version,
    build: review.engine.build,
    target: archive.target,
    source: `${RELEASE_URL}/${archive.asset}`,
    archive: {
      bytes: archive.archiveBytes,
      sha256: archive.archiveSha256
    },
    library: {
      path: archive.libraryPath,
      bytes: archive.libraryBytes,
      sha256: archive.librarySha256
    },
    licenses: review.licenseFiles.map(({ path, sha256: digest, expression }) => ({
      path,
      sha256: digest,
      expression
    })),
    output: repositoryPath(output),
    distributionApproved: review.review.registeredTargets.includes(archive.target)
  };
}

function isRegularFile(path) {
  try {
    return statSync(path).isFile();
  } catch {
    return false;
  }
}

function matchesExpectedFile(path, expectedSha256, expectedBytes = null) {
  try {
    const stats = statSync(path);
    if (!stats.isFile()) return false;
    if (expectedBytes !== null && stats.size !== expectedBytes) return false;
    const content = readFileSync(path);
    if (expectedBytes !== null && content.length !== expectedBytes) return false;
    return sha256(content) === expectedSha256;
  } catch {
    return false;
  }
}

export function verifyPrepared(output, manifest) {
  const manifestPath = join(output, "manifest.json");
  if (!isRegularFile(manifestPath)) return false;
  let actual;
  try {
    actual = JSON.parse(readFileSync(manifestPath, "utf8"));
  } catch {
    return false;
  }
  if (JSON.stringify(actual) !== JSON.stringify(manifest)) return false;
  if (
    !manifest?.library ||
    !matchesExpectedFile(
      join(output, manifest.library.path),
      manifest.library.sha256,
      manifest.library.bytes
    )
  ) {
    return false;
  }
  if (!Array.isArray(manifest.licenses)) return false;
  for (const license of manifest.licenses) {
    if (!matchesExpectedFile(join(output, license.path), license.sha256)) {
      return false;
    }
  }
  return isRegularFile(join(output, "PDFIUM-NOTICE.md"));
}

async function download(url, destination, expectedBytes) {
  const response = await fetch(url, {
    redirect: "follow",
    signal: AbortSignal.timeout(180_000)
  });
  if (!response.ok) fail(`PDFium download returned HTTP ${response.status}`);
  const content = Buffer.from(await response.arrayBuffer());
  if (content.length > Math.max(expectedBytes, 16 * 1024 * 1024)) {
    fail("PDFium download exceeded the bounded archive size");
  }
  writeFileSync(destination, content, { flag: "wx" });
}

function extractArchive(archive, output) {
  const result = spawnSync("tar", ["-xzf", archive, "-C", output], {
    cwd: ROOT,
    encoding: "utf8",
    timeout: 60_000
  });
  if (result.error) fail(`tar failed to start: ${result.error.message}`);
  if (result.status !== 0) fail(`tar extraction failed: ${result.stderr ?? "unknown error"}`);
}

function writeNotice(output, review) {
  const notice = `# PDFium Runtime Notices

Vibex distributes the pinned PDFium ${review.engine.version} runtime from
${review.engine.binaryRepository}, release ${review.engine.binaryRelease}.

Portions of this software are copyright The FreeType Project
(https://www.freetype.org). All rights reserved.

This software is based in part on the work of the Independent JPEG Group.

The complete, unmodified license texts are included in this directory under
\`LICENSE\` and \`licenses/\`. Names of upstream projects or contributors may not be
used to endorse Vibex. PDFium and its bundled components are provided without warranty.
`;
  writeFileSync(join(output, "PDFIUM-NOTICE.md"), notice, { flag: "wx" });
}

export function stagePreparedOutput(output, manifest, populateStage) {
  const parent = dirname(output);
  const name = basename(output);
  mkdirSync(parent, { recursive: true });
  const seq = (stageSeq += 1);
  const token = `${name}-${process.pid}-${Date.now()}-${seq}`;
  const stagedOutput = join(parent, `.stage-${token}`);
  const backupOutput = join(parent, `.prev-${token}`);
  let movedOldToBackup = false;
  try {
    mkdirSync(stagedOutput, { recursive: false });
    populateStage(stagedOutput);
    if (!verifyPrepared(stagedOutput, manifest)) {
      fail("prepared PDFium runtime failed verification");
    }
    if (lstatSync(output, { throwIfNoEntry: false })) {
      renameSync(output, backupOutput);
      movedOldToBackup = true;
    }
    renameSync(stagedOutput, output);
    if (movedOldToBackup) {
      rmSync(backupOutput, { recursive: true, force: true });
    }
  } catch (error) {
    rmSync(stagedOutput, { recursive: true, force: true });
    if (
      movedOldToBackup &&
      !lstatSync(output, { throwIfNoEntry: false }) &&
      lstatSync(backupOutput, { throwIfNoEntry: false })
    ) {
      try {
        renameSync(backupOutput, output);
      } catch {
        // Preserve the original failure if restoring the previous directory also fails.
      }
    }
    throw error;
  }
}

async function main() {
  const { target, offline, allowDeferred } = parseArguments();
  const review = JSON.parse(readFileSync(resolve(ROOT, REVIEW_PATH), "utf8"));
  if (review.schemaVersion !== "vibex-pdfium-native-review.v1") fail("invalid PDFium review");
  if (review.review.status !== "approved_for_linux_distribution") {
    fail("PDFium distribution is not approved");
  }
  const archive = review.archives.find((candidate) => candidate.target === target);
  if (!archive) fail(`PDFium target ${target} is not registered`);
  const approved = review.review.registeredTargets.includes(target);
  if (!approved && !allowDeferred) {
    fail(`PDFium target ${target} is deferred until native validation`);
  }

  const output = resolve(OUTPUT_ROOT, target);
  const manifest = manifestFor(review, archive, output);
  if (verifyPrepared(output, manifest)) {
    console.log(`PDFium runtime verified at ${repositoryPath(output)}`);
    return;
  }
  if (offline) fail(`prepared PDFium runtime is stale or missing at ${repositoryPath(output)}`);

  const tempRoot = resolveTempBaseDir();
  const temporary = mkdtempSync(join(tempRoot, "vibex-pdfium-runtime-"));
  try {
    const archivePath = join(temporary, archive.asset);
    const extracted = join(temporary, "extracted");
    mkdirSync(extracted, { recursive: true });
    await download(`${RELEASE_URL}/${archive.asset}`, archivePath, archive.archiveBytes);
    verifyFile(
      archivePath,
      archive.archiveBytes,
      archive.archiveSha256,
      "downloaded PDFium archive"
    );
    extractArchive(archivePath, extracted);
    verifyFile(
      join(extracted, archive.libraryPath),
      archive.libraryBytes,
      archive.librarySha256,
      "extracted PDFium library"
    );
    for (const license of review.licenseFiles) {
      const content = readFileSync(join(extracted, license.path));
      if (sha256(content) !== license.sha256) fail(`PDFium license changed: ${license.path}`);
    }

    stagePreparedOutput(output, manifest, (stagedOutput) => {
      mkdirSync(join(stagedOutput, dirname(archive.libraryPath)), { recursive: true });
      copyFileSync(join(extracted, archive.libraryPath), join(stagedOutput, archive.libraryPath));
      for (const license of review.licenseFiles) {
        const destination = join(stagedOutput, license.path);
        mkdirSync(dirname(destination), { recursive: true });
        copyFileSync(join(extracted, license.path), destination);
      }
      writeNotice(stagedOutput, review);
      writeFileSync(
        join(stagedOutput, "manifest.json"),
        `${JSON.stringify(manifest, null, 2)}\n`,
        { flag: "wx" }
      );
    });
    console.log(`PDFium runtime prepared at ${repositoryPath(output)}`);
  } finally {
    rmSync(temporary, { recursive: true, force: true });
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  await main().catch((error) => {
    console.error(error instanceof Error ? error.message : String(error));
    process.exit(1);
  });
}
