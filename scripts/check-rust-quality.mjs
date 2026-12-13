import { readFileSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const RUST_VERSION = "1.100.0";
const FUTURE_INCOMPAT_ALLOWLIST_PATH =
  "docs/development/rust-future-incompat-allowlist.json";

function fail(message) {
  console.error(message);
  process.exit(1);
}

function read(path) {
  return readFileSync(join(ROOT, path), "utf8");
}

function assertToolchainPin() {
  const cargoManifest = read("Cargo.toml");
  const toolchain = read("rust-toolchain.toml");
  const workflow = read(".github/workflows/ci.yml");
  if (!cargoManifest.includes(`rust-version = "${RUST_VERSION}"`)) {
    fail(`Cargo.toml must pin workspace rust-version to ${RUST_VERSION}`);
  }
  if (!toolchain.includes(`channel = "${RUST_VERSION}"`)) {
    fail(`rust-toolchain.toml must pin channel to ${RUST_VERSION}`);
  }
  if (!workflow.includes(`dtolnay/rust-toolchain@${RUST_VERSION}`)) {
    fail(`CI must pin dtolnay/rust-toolchain to ${RUST_VERSION}`);
  }
}

function loadFutureIncompatAllowlist() {
  const parsed = JSON.parse(read(FUTURE_INCOMPAT_ALLOWLIST_PATH));
  if (parsed.schemaVersion !== "vibex-rust-future-incompat-allowlist.v1") {
    fail(`${FUTURE_INCOMPAT_ALLOWLIST_PATH} has an unsupported schemaVersion`);
  }
  if (!Array.isArray(parsed.packages)) {
    fail(`${FUTURE_INCOMPAT_ALLOWLIST_PATH} packages must be an array`);
  }
  const allowed = new Set();
  for (const entry of parsed.packages) {
    if (
      !entry.name?.trim() ||
      !entry.version?.trim() ||
      !entry.owner?.trim() ||
      !entry.rationale?.trim() ||
      !entry.upstreamIssue?.trim() ||
      !entry.removalGate?.trim()
    ) {
      fail(`future-incompatibility entry ${entry.name ?? "unknown"} is incomplete`);
    }
    const identity = `${entry.name} v${entry.version}`;
    if (allowed.has(identity)) fail(`duplicate future-incompatibility entry ${identity}`);
    allowed.add(identity);
  }
  return allowed;
}

function run(command, args) {
  console.log(`> ${command} ${args.join(" ")}`);
  const result = spawnSync(command, args, { cwd: ROOT, stdio: "inherit" });
  if (result.error) fail(`${command} failed to start: ${result.error.message}`);
  if (result.status !== 0) process.exit(result.status ?? 1);
}

function workspacePackageNames() {
  const result = spawnSync(
    "cargo",
    ["metadata", "--locked", "--no-deps", "--format-version", "1"],
    { cwd: ROOT, encoding: "utf8", maxBuffer: 16 * 1024 * 1024 }
  );
  if (result.error) fail(`cargo metadata failed to start: ${result.error.message}`);
  if (result.status !== 0) {
    process.stderr.write(result.stderr ?? "");
    process.exit(result.status ?? 1);
  }
  const graph = JSON.parse(result.stdout);
  const members = new Set(graph.workspace_members);
  return graph.packages
    .filter((pkg) => members.has(pkg.id))
    .map((pkg) => pkg.name)
    .sort();
}

function runFutureCompatibleCheck(allowedPackages) {
  const args = ["check", "--workspace", "--all-targets", "--locked", "--future-incompat-report"];
  console.log(`> cargo ${args.join(" ")}`);
  const result = spawnSync("cargo", args, {
    cwd: ROOT,
    encoding: "utf8",
    maxBuffer: 128 * 1024 * 1024
  });
  process.stdout.write(result.stdout ?? "");
  process.stderr.write(result.stderr ?? "");
  if (result.error) fail(`cargo failed to start: ${result.error.message}`);
  if (result.status !== 0) process.exit(result.status ?? 1);
  const output = `${result.stdout ?? ""}\n${result.stderr ?? ""}`;
  const reportMatches = [
    ...output.matchAll(
      /packages contain code that will be rejected by a future version of Rust: ([^\n]+)/g
    )
  ];
  const reportedPackages = new Set(
    reportMatches.flatMap((match) => match[1].split(",").map((value) => value.trim()))
  );
  const hasReport =
    output.includes("code that will be rejected by a future version of Rust") ||
    output.includes("cargo report future-incompatibilities --id");
  if (hasReport && reportedPackages.size === 0) {
    fail("Rust future-incompatibility report could not be parsed");
  }
  const unexpected = [...reportedPackages].filter((pkg) => !allowedPackages.has(pkg));
  const stale = [...allowedPackages].filter((pkg) => !reportedPackages.has(pkg));
  if (unexpected.length) {
    fail(`unapproved Rust future-incompatible packages: ${unexpected.join(", ")}`);
  }
  if (stale.length) {
    fail(`stale Rust future-incompatibility exceptions: ${stale.join(", ")}`);
  }
}

assertToolchainPin();
const allowedFutureIncompatibilities = loadFutureIncompatAllowlist();
const workspacePackages = workspacePackageNames();

// `cargo fmt -- --check` makes rustfmt report every difference through
// `rustfmt_diff::make_diff`, whose line matcher allocates O(source × diff). On
// `apps/desktop/src/app.rs` — one file of about 127k lines — that asks for ~52
// GB and aborts with "memory allocation of ... bytes failed" on Linux, macOS
// and Windows alike, so the gate died before clippy or the tests ever ran.
// Formatting the file itself is fine; only the diff report does not scale.
//
// `--emit stdout` prints what rustfmt would write, one `path:` header per file
// it touched, so comparing those bytes to the files on disk answers the same
// question without the quadratic report — and it names the file that differs.
function checkFormatting() {
  const packages = workspacePackages.flatMap((name) => ["--package", name]);
  const emitted = spawnSync("cargo", ["fmt", ...packages, "--", "--emit", "stdout"], {
    cwd: ROOT,
    encoding: "utf8",
    maxBuffer: 512 * 1024 * 1024
  });
  if (emitted.error) fail(`cargo fmt failed to start: ${emitted.error.message}`);
  if (emitted.status !== 0) {
    process.stderr.write(`${emitted.stderr ?? ""}`);
    fail("cargo fmt could not format the workspace");
  }
  const output = `${emitted.stdout ?? ""}`;
  const unformatted = [];
  let checked = 0;
  // Each segment is "<absolute path>:\n\n<formatted source>" on Unix, or
  // "\\?\D:\...\file.rs:\r?\n\r?\n<formatted source>" on Windows.
  const segmentBoundary =
    process.platform === "win32"
      ? /^(?=(?:\\\\\?\\)?[A-Za-z]:[\\/][^\r\n]*\.rs:\r?\n)/mu
      : /^(?=\/[^\n]*\.rs:\n)/mu;
  const segments = output.split(segmentBoundary);
  for (const segment of segments) {
    const newline = segment.indexOf("\n");
    if (newline < 0) continue;
    const header = segment.slice(0, newline).trim();
    if (!header.endsWith(".rs:")) continue;
    const file = header.slice(0, -1).replace(/^\\\\\?\\/u, "");
    // rustfmt writes the header, then a blank separator line, then the source.
    const formatted = segment.slice(newline + 1).replace(/^\r?\n/u, "");
    checked += 1;
    const onDisk = readFileSync(file, "utf8");
    const matches =
      process.platform === "win32"
        ? onDisk.replace(/\r\n/gu, "\n") === formatted.replace(/\r\n/gu, "\n")
        : onDisk === formatted;
    if (!matches) {
      unformatted.push(relative(ROOT, file).split("\\").join("/"));
    }
  }
  if (checked === 0) {
    fail("cargo fmt --emit stdout produced no recognizable Rust file segments");
  }
  if (unformatted.length > 0) {
    fail(
      `these files are not formatted; run \`cargo fmt --all\`:\n${unformatted
        .map((file) => `  ${file}`)
        .join("\n")}`
    );
  }
}

checkFormatting();
runFutureCompatibleCheck(allowedFutureIncompatibilities);
run("cargo", [
  "clippy",
  "--workspace",
  "--all-targets",
  "--locked",
  "--",
  "-D",
  "warnings"
]);
run("cargo", ["test", "--workspace", "--locked", "--no-fail-fast"]);
// The PTY layer drives the real binary through a real pseudo-terminal, which
// needs the harness entry point. It is built only here, so a normal build does
// not carry a second binary. The PTY assertions require a transparent Unix
// byte stream (Kitty keyboard/graphics, OSC 5522, fd stderr diversion), which
// Windows ConPTY strips or does not implement.
if (process.platform !== "win32") {
  run("cargo", [
    "test",
    "--package",
    "vibex-tui",
    "--features",
    "pty-harness",
    "--test",
    "pty",
    "--locked"
  ]);
}
