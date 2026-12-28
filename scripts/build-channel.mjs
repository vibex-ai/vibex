import { spawnSync } from "node:child_process";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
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

// Linux and macOS packages dispatch `vibex` through the multicall
// `vibex-desktop` binary, so only Windows needs the standalone console
// `vibex.exe` from `vibex-client` (alongside `vibex-installer-env` for NSIS
// PATH edits). `cargo build -p vibex-client` remains available on every
// platform for standalone CLI builds.
const isWindowsTarget = target?.includes("windows") ?? process.platform === "win32";
const packages = [
  "vibex-desktop",
  ...(isWindowsTarget ? ["vibex-client", "vibex-installer-env"] : [])
];
const nativeBuildResult = spawnSync(
  process.env.CARGO || "cargo",
  [
    "build",
    ...packages.flatMap((name) => ["-p", name]),
    "--release",
    "--locked",
    ...(target ? ["--target", target] : []),
    ...(process.platform === "linux"
      ? LINUX_ICF_TARGETS.flatMap((linuxTarget) => [
          "--config",
          `target.${linuxTarget}.rustflags=${LINUX_LLD_ICF_FLAGS}`
        ])
      : [])
  ],
  {
    cwd: ROOT,
    stdio: "inherit",
    env: { ...process.env, VIBEX_CHANNEL: channel }
  }
);

if (nativeBuildResult.error) {
  console.error(`failed to build GPUI ${channel} channel: ${nativeBuildResult.error.message}`);
  process.exit(1);
}
process.exit(nativeBuildResult.status ?? 1);
