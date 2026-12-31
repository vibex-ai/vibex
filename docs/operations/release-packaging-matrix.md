# Release Packaging Matrix

Release artifacts are built from the checked-in Rust workspace and the native
mobile projects. Desktop packaging and mobile packaging are independent; neither
embeds the other product's assets.

| Product | Artifact | Build command | Determinism | Required validation |
| --- | --- | --- | --- | --- |
| Desktop Preview | Linux `.deb`/AppImage/`.rpm` | `pnpm package:preview` | Source, Cargo lock, PDFium lock | `pnpm check:release`, package smoke, native content gates |
| Desktop RC/Stable Linux x86_64 | `.deb`/AppImage/`.rpm` | `pnpm package:rc` / `pnpm package:stable` | Source, Cargo lock, release channel, reviewed Linux PDFium | Release runbook, signing, install and rollback evidence |
| Desktop RC/Stable Linux aarch64 | `.deb`/`.rpm` (cross-built, no PDFium payload) | `node scripts/package-desktop-release.mjs --platform linux --arch aarch64` | Source, Cargo lock, release channel, cross toolchain | Package existence and checksum; native validation deferred with the PDFium review |
| Desktop RC/Stable macOS aarch64/x86_64 | `.dmg` | `node scripts/package-desktop-release.mjs --platform macos --arch aarch64\|x86_64` | Source, Cargo lock, native macOS runner | Package existence and checksum; ad-hoc bundle signature read back from the dmg; Developer ID signing and notarization when credentials exist |
| Desktop RC/Stable Windows x86_64/aarch64 | NSIS `.exe` | `node scripts/package-desktop-release.mjs --platform windows --arch x86_64\|aarch64` | Source, Cargo lock, native Windows runner (aarch64 via cross-compile) | Package existence and checksum; Authenticode when credentials exist |
| Android mobile | Signed nsh APK + AAB, upgrading the GPUI client in place | `pnpm package:mobile:android` locally; tagged workflow signs before upload | Rust source, Cargo lock, nsh crates, Gradle wrapper, Android API 35/NDK, the GPUI client's release key | `pnpm check:mobile-native` (applicationId, versionCode scheme, legacy files), `apksigner`/`jarsigner` verification, APK/AAB checksum, device validation |
| iOS mobile | Unsigned simulator app + unsigned device IPA + Rust static library, upgrading the GPUI client in place | `pnpm build:mobile:ios` and `pnpm package:mobile:ios` on macOS | Rust source, Cargo lock, nsh crates, XcodeGen project | `pnpm check:mobile-native` (bundle ids, no entitlements), simulator/device validation; the installer re-signs the IPA, see [Installing the Unsigned iOS Build](./ios-unsigned-install.md) |
| Headless server Linux x86_64/aarch64 | `vibex-server-<version>-linux-<arch>.tar.gz` + `.sha256` | `deploy/server/Dockerfile.build` in the tagged workflow; the link step runs inside the pinned Debian 12 image | Debian 12 base digest, Rust 1.100.0, Cargo lock, deterministic tar | `scripts/check-server-artifact.mjs` (ELF arch, no `libdbus`/`libsystemd`, `GLIBC_*` ≤ 2.35), `sha256sum -c`, clean Ubuntu 22.04/24.04 `--version` and `config-check` |
| Relay | Transport container | `pnpm smoke:relay:local` plus deployment scripts | Rust source and Cargo lock | Health/API smoke, TLS/NAT/operator validation |
| Terminal (TUI) | Ships inside the desktop packages as a second, non-main `vibex` binary, plus the `vibex-tui` launcher on Linux and Windows | Same package commands as the desktop channel | Same as the desktop channel, including the compiled channel the binary answers from | `vibex status` must report the channel the package was built as (`channel-source=packaged`), `/usr/bin/vibex-tui` and `/usr/bin/vibex` must both be present in the `.deb`, AppImage, and RPM, the NSIS installer must put its directory on the user `PATH`, and the console subsystem must be verified on Windows. |
| Nix flake | `flake.nix` that republishes the published Linux `.deb` with `autoPatchelfHook` | `.github/workflows/publish-nix.yml`; local dry run is `node scripts/publish-nix.mjs --version <x.y.z> --dry-run` | Stable only; the SHA-256 of the release `.deb` payloads and a locked nixpkgs input | `nix flake check` and `nix build .#vibex` build the package from the release assets in CI, the desktop entry and icons are present, and the patched `vibex-tui` runs |
| AUR `vibex-bin` | `PKGBUILD` + `.SRCINFO` that unpack the published Linux `.deb` | `.github/workflows/publish-aur.yml`; local dry run is `node scripts/publish-aur.mjs --version <x.y.z> --dry-run` | Stable only; the checksums of the release `.deb` payloads | `makepkg` must build the package from the release assets, `namcap` runs on it, and `publish-aur.mjs` refuses a prerelease or a version that is not newer than the AUR's |

## Linux AppImage Packaging Rules

- Keep `libwayland*` outside the AppImage. Wayland client, cursor, and EGL
  libraries form a host graphics ABI boundary and must match the installed
  Mesa or proprietary driver stack.
- `pnpm check:release` enforces the exclusion across the Linux, Preview, RC,
  and Stable AppImage configurations.
- AppImage packaging stays x86_64-only. The linuxdeploy toolchain cannot
  process cross-architecture binaries, so aarch64 releases ship the `.deb`
  package instead of an AppImage.
- Every desktop entry that reaches the AppDir must carry exactly one main
  `Categories=` value. linuxdeploy picks the desktop file to promote to the
  AppDir root by directory order, so both the checked-in app-id entry and the
  entry cargo-packager generates from `category` have to be valid:
  `appimagetool` aborts with `.desktop file is missing a Categories= key` when
  the entry it happens to pick has an empty or absent key. The generator is
  configured through `category`, because it always writes `Categories=` (empty
  when unset) and would otherwise silently depend on which file linuxdeploy
  chose. `pnpm check:release` enforces both.

## Linux deb Packaging Rules

- cargo-packager writes the deb payload as `control.tar.gz` + `data.tar.gz` and
  exposes no compression setting, so every packaging command repacks both
  members into xz with `scripts/compress-deb.mjs`. Only those two tar members
  change; the installed tree and the control fields stay untouched.
- The repack uses xz preset 9 and removes more than a third of the published
  `.deb` (the 0.1.0-rc.8 preview payload drops from 119.8 MB to 69.8 MB).
- Building a `.deb` requires `xz` on the packaging host; the repacked package
  must still extract with `dpkg-deb -x`/`-e`.

## Linux rpm Packaging Rules

- cargo-packager 0.11.8 has no RPM bundler and the project pins no separate RPM
  tool, so `scripts/build-rpm.mjs` repacks the reviewed `.deb` payload with
  `rpmbuild`. The installed files, modes, and embedded PDFium runtime stay
  byte-identical to the `.deb`; only the package metadata is new.
- The generated spec neutralizes rpmbuild's `brp-strip` scripts by pointing
  `__strip` and `__objcopy` at `/bin/true`. Stripping would rewrite the already
  reviewed ELF payload and cannot process the cross-built aarch64 binaries.
- `rpmbuild` compresses the binary payload with `w9.xzdio` (xz level 9),
  matching `scripts/compress-deb.mjs` so the published `.rpm` keeps the same
  size reduction as the `.deb` without altering any installed bytes.
- `rpmbuild` derives library `Requires` from the ELF `NEEDED` entries, so the
  native x86_64 and cross-built aarch64 packages carry the same SONAME-based
  dependencies; `/bin/sh` is required explicitly for the `vibex-tui` launcher.
- A prerelease version keeps its ordering: the first `-` becomes RPM's `~`, so
  `0.1.0-preview.1` orders below the final `0.1.0`.
- Building an `.rpm` requires `rpmbuild` on the packaging host: the `rpm`
  package on Debian/Ubuntu (installed on the release runners) and `rpm-tools`
  on Arch.
- The release publishes `vibex-<version>-linux-<arch>-rpm.rpm` beside the deb.
  The updater manifest binds it as an `rpm`/`system_installer` artifact, and the
  app-update crate already detects an RPM installation and hands the verified
  package to the system installer.

## Terminal Client Rules

- On Linux, macOS, and Windows, the desktop package ships a single multicall
  `vibex-desktop` binary rather than a second ~140–200 MiB static copy of the
  runtime. All three platforms dispatch `vibex` into the shared
  `vibex_client::cli` entry point before any GUI initialization, and it still
  answers from the channel that package was built as (`VIBEX_CHANNEL` is
  exported by `scripts/build-channel.mjs` before cargo runs). `VIBEX_CHANNEL`
  still overrides it at runtime, and `--channel` is the one-run flag; `--home`
  wins over all of them.
- On Linux, `apps/desktop/packaging/vibex` (`/usr/bin/vibex`) forwards to the
  sibling `vibex-desktop` binary (preferring `.vibex-desktop-wrapped` on NixOS)
  with `--vibex-cli`, and `apps/desktop/packaging/vibex-tui`
  (`/usr/bin/vibex-tui`) forwards to the sibling `vibex` launcher. Both are
  installed by the deb and AppImage configs and copied out of the `.deb` by the
  RPM builder, Nix flake, and AUR `PKGBUILD`.
- On macOS, `scripts/package-desktop-release.mjs` strips the standalone `vibex`
  binary entry and `scripts/sign-macos-app.mjs` creates a relative internal
  symlink `Vibex.app/Contents/MacOS/vibex -> vibex-desktop` before bundle
  signing, so the signature seals the bundle and `argv[0]` dispatches directly
  into CLI mode. macOS still does not install a PATH entry: a dmg is a
  drag-to-Applications bundle with no installer script of its own.
- On Windows, the release GUI binary sets `windows_subsystem = "windows"` so
  GUI launches never open a console window, while `scripts/build-channel.mjs`
  builds the thin console-subsystem `vibex-cli-proxy` launcher in
  `crates/installer-env` and `scripts/package-desktop-release.mjs` stages it as
  `vibex.exe` beside `vibex-desktop.exe` (plus
  `apps/desktop/packaging/vibex-tui.cmd` forwarding to `vibex.exe`). The proxy
  forwards all arguments to `vibex-desktop.exe --vibex-cli`, where
  `vibex-desktop.exe` attaches to the parent console while preserving any
  redirected pipe/file standard handles. Standalone `cargo build -p vibex-client`
  remains supported on every platform.
- Windows reaches PATH through the vendored `apps/desktop/packaging/nsis/installer.nsi`,
  which adds the per-user install directory on install and removes it on
  uninstall. Re-sync that file when `CARGO_PACKAGER_VERSION` moves; only the two
  PATH functions, deep-link fixes, and LZMA dictionary directive differ from
  cargo-packager's template.

## Windows PATH Rules

- The only writer of `HKCU\Environment\Path` is the `vibex-installer-env` binary
  in `crates/installer-env`. The NSIS template must never read or write that
  value directly. `ReadRegStr` stores at most 1023 characters, so a longer
  `Path` reads as an empty string; an earlier template wrote `$INSTDIR` in that
  case and replaced the user's whole `Path`.
- The helper asks `RegQueryValueExW` for the real byte length, preserves
  `REG_SZ` versus `REG_EXPAND_SZ`, compares whole entries case-insensitively,
  and deletes the value only when no other entry remains. A read it cannot
  complete is an error, never an empty value to write back.
- The installer stays `installMode = "currentUser"` because the helper edits
  `HKCU`. A per-machine installer would need a separate implementation.
- The NSIS configuration sets `compression = "lzma"` (`SetCompressor /SOLID
  "lzma"` with `SetCompressorDictSize 32`) so the Windows installer compresses
  the large static Rust/GPUI binary with a 32 MiB LZMA dictionary while staying
  within 32-bit `makensis` and end-user installation RAM budgets, mirroring
  Linux deb's xz compression. The unmodified NSIS 3.09 LZMA module's licensing
  terms (CPL-1.0 with NSIS COPYING's linking exception) are tracked in
  `docs/licenses/desktop-policy.json`, and `pnpm check:release` enforces
  `compression = "lzma"` and `SetCompressorDictSize 32`.
- `scripts/build-channel.mjs` builds `vibex-installer-env` (which emits both
  `vibex-installer-env.exe` and `vibex-cli-proxy.exe`) for Windows targets and
  `scripts/package-desktop-release.mjs` stages them into the generated Packager
  config. `pnpm check:release` rejects a template that reintroduces
  `ReadRegStr`/`WriteRegStr` for `HKCU\Environment`, and checks this wiring.

## Binary Linking Rules

- Linux `x86_64` and `aarch64` release links run through lld with `--icf=all`
  from `scripts/build-channel.mjs`: identical code folding removes the duplicate
  monomorphised bodies, which the GNU bfd linker rustc reaches by default
  cannot do because it has no ICF implementation.
- The Linux flags are scoped to `x86_64-unknown-linux-gnu` and
  `aarch64-unknown-linux-gnu`, and the packaging host needs `ld.lld` (the `lld`
  package on Debian/Ubuntu, plus the target-scoped `ld.lld` symlink for cross
  `aarch64-linux-gnu-gcc`) before a release build can link.
- Windows `x86_64` and `aarch64` release links resolve `lld-link.exe` (via
  `VIBEX_WINDOWS_LINKER`, `PATH`, the standard LLVM path, or the bundled
  toolchain `gcc-ld\lld-link.exe`) and pass `/OPT:REF` and `/OPT:ICF` from
  `scripts/build-channel.mjs`, overriding rustc's default `/OPT:NOICF` to fold
  duplicate monomorphised functions and their `.pdata`/`.xdata` unwind metadata
  while eliminating single-threaded MSVC `link.exe` bottlenecks.

## Headless Server Packaging Rules

- Linux server artifacts are linked inside `deploy/server/Dockerfile.build`, a
  Debian 12 image pinned by digest. Never build them on the `ubuntu-24.04`
  release runner: its glibc is too new and the artifact would not run on
  Ubuntu 22.04.
- The supported floor is glibc 2.35 (Ubuntu 22.04). Building on Debian 12 is
  not enough on its own; `scripts/check-server-artifact.mjs` fails when any
  referenced `GLIBC_*` symbol is newer than 2.35.
- The headless server must not link `libdbus` or `libsystemd`; the OS keychain
  is an opt-in desktop/TUI feature. The same checker enforces this.
- The tarball contains exactly one top-level `vibex-server` file, plus a
  `.sha256` beside it. The signed updater manifest carries the entries in
  `server_artifacts`, selected by OS and architecture.
- macOS server artifacts need Developer ID signing and notarization; they stay
  deferred until those credentials are available and do not block the Linux
  artifacts.

## Cross-Architecture Packaging Rules

- Non-native targets are built with `cargo build --target <triple>` through
  `scripts/build-channel.mjs --target` and packaged with
  `cargo packager --target <triple>`.
- Linux aarch64 cross-builds on the x86_64 runner require the Ubuntu ports
  apt sources, the `aarch64-linux-gnu` GNU toolchain, the `:arm64` GTK/WebKit
  development packages, and the pkg-config/cargo cross environment.
- Multi-Arch `:same` packages must hold one version per architecture, so the
  workflow aligns every installed `:same` package to the version published for
  arm64 before the `:arm64` packages install (`--allow-downgrades` also covers
  a ports archive that lags behind amd64). Ubuntu publishes amd64 and ports
  updates hours apart, and a single drifted pair — python3.12, libc6,
  graphite2, harfbuzz, freetype, libssl3 — otherwise makes apt reject the
  whole `:arm64` set with "held broken packages".
- The Linux aarch64 deb, macOS, and Windows packages carry no embedded PDFium
  runtime: distribution approval is scoped to linux-x86_64.

## macOS App Icon Rules

- macOS draws an app icon exactly as the bundle provides it: it neither pads nor
  masks the artwork. The macOS ICNS inputs are therefore the `icon-macos-*.png`
  grid renditions — an 824x824 body centred on a 1024x1024 canvas with the
  platform corner radius — while Linux, Windows, and the tray keep the
  full-bleed `icon-*.png` renditions, whose shape their window manager owns.
- A full-bleed rendition in the macOS bundle renders roughly a quarter larger
  than neighbouring Dock icons, so `pnpm check:release` rejects a macOS icon set
  that falls back to the full-bleed files.
- Regenerating the `icon-macos-*.png` renditions from a new master icon is part
  of the artwork change, not a packaging step: the checked-in files are reviewed
  and audited like every other reviewed asset input.

## macOS Bundle Signing Rules

- The app bundle is ad-hoc signed before it is packed into the dmg. Apple
  Silicon runs only signed code, so the linker signs each arm64 executable by
  itself, but that signature binds no Info.plist and seals no resources.
  Gatekeeper reports a downloaded bundle that carries only it as "damaged",
  with no way to open it. A sealed bundle gets the ordinary unidentified
  developer prompt instead, which the user allows once.
- `scripts/sign-macos-app.mjs` runs as cargo-packager's
  `beforeEachPackageCommand`. The packager therefore names both formats,
  `app,dmg`: in a dmg-only run the bundle is built after the dmg's hook, and
  ships unsigned.
- Nested executables are signed first, under `<bundle identifier>.<file name>`,
  then the bundle. After cargo-packager emits its default `UDZO` (zlib) dmg,
  `scripts/sign-macos-app.mjs` repacks the UDIF container with `hdiutil convert
  -format ULMO` (LZMA, macOS 10.15+) to mirror Linux xz and Windows NSIS lzma
  compression without touching the signed bundle inside; the packager then
  reads the signature back from the final mounted `ULMO` dmg and fails unless
  it verifies strictly, names the bundle identifier, binds the Info.plist, and
  seals the resources.
- The ad-hoc signature carries no hardened runtime and no secure timestamp,
  because cargo-packager's own signing adds both and they have not run on a
  Mac. Developer ID signing and notarization stay deferred until those
  credentials exist, and the hardened runtime has to land with them, since
  notarization requires it.

## Mobile Packaging Rules

- `apps/mobile` contains the source-owned Android and iOS project
  definitions; it is the only mobile client in the tree.
- Rust is built as a shared library for Android and as a static library for
  iOS, which the Xcode project links.
- Build outputs (`jniLibs`, XCFramework contents, APKs, and Xcode projects) are
  ignored and must be regenerated from the exact source identity.
- Mobile release validation must exercise the GUI Agent timeline, pairing,
  reconnect, approvals, composer, and route selection. A terminal-only smoke is
  not sufficient for the product session surface.
- Signing credentials and provisioning profiles remain outside source control.
- Tagged releases use `.github/workflows/release.yml`: native desktop jobs and
  mobile jobs upload to the GitHub Actions artifact store, then one aggregation
  job publishes all assets to the matching GitHub Release.
- Standard GitHub-hosted runners are the default cost-free path for public
  repositories. Optional updater signing is skipped unless its repository
  variable and secrets are explicitly enabled.
