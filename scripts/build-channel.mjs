import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");

// Identical code folding deletes the duplicate monomorphised bodies that make
// the GPUI binaries large, but only lld implements `--icf`; the GNU bfd linker
// rustc reaches through `cc` rejects it. Scope these flags to the Linux GNU
// targets through target rustflags so macOS and Windows links are untouched
// and an outer RUSTFLAGS is never overwritten.
const LINUX_LLD_ICF_FLAGS =
  '["-C", "link-arg=-fuse-ld=lld", "-C", "link-arg=-Wl,--icf=all"]';
const LINUX_ICF_TARGETS = [
  "x86_64-unknown-linux-gnu",
  "aarch64-unknown-linux-gnu"
];

// Rust passes `/OPT:REF,NOICF` to MSVC linkers by default, leaving hundreds of
// thousands of identical monomorphised functions and their `.pdata`/`.xdata`
// unwind records unfolded in Windows release binaries. Passing `/OPT:REF` and
// `/OPT:ICF` via target rustflags overrides `/OPT:NOICF` (matching Linux's
// `--icf=all`), and selecting `lld-link` replaces single-threaded MSVC link
// bottlenecks on both x86_64 and cross-compiled aarch64 builds.
const WINDOWS_ICF_FLAGS =
  '["-C", "link-arg=/OPT:REF", "-C", "link-arg=/OPT:ICF"]';
const WINDOWS_ICF_TARGETS = [
  "x86_64-pc-windows-msvc",
  "aarch64-pc-windows-msvc"
];

export function resolveWindowsLldLink({
  env = process.env,
  arch = process.arch,
  fileExists = existsSync,
  runCommand = spawnSync
} = {}) {
  const explicit = env.VIBEX_WINDOWS_LINKER?.trim();
  if (explicit) return explicit;

  const whereProbe = runCommand("where", ["lld-link.exe"], {
    encoding: "utf8",
    stdio: ["ignore", "pipe", "ignore"],
    windowsHide: true
  });
  if (!whereProbe.error && whereProbe.status === 0) {
    const first = String(whereProbe.stdout ?? "")
      .split(/\r?\n/u)
      .map((line) => line.trim())
      .find(Boolean);
    if (first) return first;
  }

  const llvmDefault = "C:\\Program Files\\LLVM\\bin\\lld-link.exe";
  if (fileExists(llvmDefault)) return llvmDefault;

  const sysrootProbe = runCommand(env.RUSTC || "rustc", ["--print", "sysroot"], {
    encoding: "utf8",
    stdio: ["ignore", "pipe", "ignore"],
    windowsHide: true
  });
  if (!sysrootProbe.error && sysrootProbe.status === 0) {
    const sysroot = String(sysrootProbe.stdout ?? "").trim();
    if (sysroot) {
      const hostTriple =
        arch === "arm64" ? "aarch64-pc-windows-msvc" : "x86_64-pc-windows-msvc";
      const bundled = join(
        sysroot,
        "lib",
        "rustlib",
        hostTriple,
        "bin",
        "gcc-ld",
        "lld-link.exe"
      );
      if (fileExists(bundled)) return bundled;
    }
  }

  return null;
}

export function buildChannelCargoArgs({
  target,
  platform = process.platform,
  windowsLldLink
} = {}) {
  // All desktop platforms dispatch `vibex` through the multicall
  // `vibex-desktop` binary. On Windows, `vibex-installer-env` ships both the
  // HKCU PATH helper and the thin console `vibex-cli-proxy` launcher (staged as
  // `vibex.exe` by scripts/package-desktop-release.mjs) so Windows avoids
  // compiling and bundling a second static `vibex-client` copy. Standalone
  // `cargo build -p vibex-client` remains supported on every platform.
  const isWindowsTarget = target?.includes("windows") ?? platform === "win32";
  const packages = [
    "vibex-desktop",
    ...(isWindowsTarget ? ["vibex-installer-env"] : [])
  ];

  const configArgs = [];
  if (platform === "linux") {
    for (const linuxTarget of LINUX_ICF_TARGETS) {
      configArgs.push("--config", `target.${linuxTarget}.rustflags=${LINUX_LLD_ICF_FLAGS}`);
    }
  } else if (platform === "win32") {
    const resolvedLinker =
      windowsLldLink === undefined ? resolveWindowsLldLink() : windowsLldLink;
    for (const winTarget of WINDOWS_ICF_TARGETS) {
      if (resolvedLinker) {
        configArgs.push(
          "--config",
          `target.${winTarget}.linker=${JSON.stringify(resolvedLinker)}`
        );
      }
      configArgs.push("--config", `target.${winTarget}.rustflags=${WINDOWS_ICF_FLAGS}`);
    }
  }

  return [
    "build",
    ...packages.flatMap((name) => ["-p", name]),
    "--release",
    "--locked",
    ...(target ? ["--target", target] : []),
    ...configArgs
  ];
}

function main() {
  const channel = process.argv[2]?.trim().toLowerCase();
  const targetIndex = process.argv.indexOf("--target");
  const target = targetIndex >= 0 ? process.argv[targetIndex + 1]?.trim() : undefined;

  if (!new Set(["preview", "rc", "stable"]).has(channel)) {
    console.error("usage: node scripts/build-channel.mjs <preview|rc|stable> [--target <triple>]");
    process.exit(2);
  }
  if (targetIndex >= 0 && (!target || target.startsWith("--"))) {
    console.error("--target requires a value");
    process.exit(2);
  }

  const cargoArgs = buildChannelCargoArgs({ target });
  const nativeBuildResult = spawnSync(process.env.CARGO || "cargo", cargoArgs, {
    cwd: ROOT,
    stdio: "inherit",
    env: { ...process.env, VIBEX_CHANNEL: channel }
  });

  if (nativeBuildResult.error) {
    console.error(`failed to build GPUI ${channel} channel: ${nativeBuildResult.error.message}`);
    process.exit(1);
  }
  process.exit(nativeBuildResult.status ?? 1);
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  main();
}
