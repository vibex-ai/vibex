# Packaging And PTY Host Environment

Linux packaging ABI contracts (AppImage graphics stack isolation and `.deb`-derived
RPM packaging) and PTY child environment isolation / emulator capability
declaration contracts.

## Scenario: Linux AppImage Host Graphics ABI

### 1. Scope / Trigger

- Trigger: changing Linux desktop dependencies, AppImage packager configuration,
  the GPUI/WGPU renderer, or tagged/candidate Linux release workflows.
- AppImage launches cross an ABI boundary between libraries captured from the
  Ubuntu build runner and Mesa or proprietary graphics drivers installed on the
  user's host.

### 2. Signatures

```text
apps/desktop/Packager.{linux,preview,rc,stable}.toml:
  [appimage]
  excludedLibs = ["libpdfium.so", "libwayland*"]

pnpm check:release
node scripts/check-release.mjs --self-test
cargo packager --config apps/desktop/Packager.<channel>.toml --formats appimage
<artifact>.AppImage --appimage-extract
```

### 3. Contracts

- Every source-owned Linux AppImage configuration excludes `libwayland*`.
  Wayland client, cursor, and EGL libraries must come from the host and match
  its Mesa or proprietary driver stack.
- Do not narrow the exclusion to `libwayland-client.so.0`. Loading host client
  code alongside bundled cursor or EGL code still creates a mixed Wayland ABI.
- `scripts/check-release.mjs` validates all four configurations and its negative
  self-test must reject a removed Wayland exclusion.
- Package acceptance inspects the generated filesystem. A correct TOML file is
  not evidence that the packager honored its exclusion glob.
- Run the packaged artifact with disposable `HOME` and XDG directories. When a
  non-build-runner Wayland environment is available, keep the process alive
  through `vibex-foundation: runtime-ready`; do not treat package creation as a
  startup smoke.
- The host must provide the normal desktop Wayland runtime. Missing host
  libraries are an installation prerequisite failure, not permission to bundle
  build-runner copies beside host graphics drivers.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Any AppImage config omits `libwayland*` | `pnpm check:release` fails with the config path. |
| The release checker accepts that omission | `node scripts/check-release.mjs --self-test` fails. |
| Extracted `usr/lib` contains a `libwayland*` entry | Reject the artifact before upload or release. |
| Startup resolves Wayland libraries from the AppImage | Reject the artifact as a mixed host/package graphics stack. |
| Startup panics in EGL or reports missing `wl_*` symbols | Inspect loader resolution first; do not patch the upstream panic as the primary fix. |
| Host does not provide the required Wayland SONAMEs | Report the missing system runtime; do not silently restore bundled Wayland libraries. |

### 5. Good / Base / Bad Cases

- Good: an Ubuntu-built AppImage contains no `libwayland*`, resolves Wayland
  libraries from an Arch/NVIDIA host, reaches `runtime-ready`, and remains live.
- Base: the four configurations pass static checks and extraction finds no
  matching library; the current machine lacks a second Wayland graphics stack,
  so that unavailable smoke is reported rather than fabricated.
- Bad: the AppImage bundles Ubuntu's `libwayland-client.so.0`, then a newer host
  EGL driver requests `wl_display_create_queue_with_name` or
  `wl_fixes_interface` and GPUI/WGPU aborts during EGL initialization.
- Bad: force Vulkan-only startup or catch the `khronos-egl` panic while leaving
  the incompatible mixed library stack in the published artifact.

### 6. Tests Required

- Run `pnpm check:release` and `node scripts/check-release.mjs --self-test`.
- Build the affected channel with the pinned `cargo-packager` version, extract
  the AppImage, and assert `find squashfs-root/usr/lib -name 'libwayland*'`
  produces no paths.
- On an available non-build-runner Wayland host, launch with disposable `HOME`,
  `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, and `XDG_CACHE_HOME`; assert the process
  reaches `vibex-foundation: runtime-ready` and does not exit during the bounded
  observation.
- When diagnosing a regression, use loader diagnostics to assert
  `libwayland-client`, `libwayland-cursor`, and `libwayland-egl` resolve outside
  the AppImage mount.

### 7. Wrong vs Correct

#### Wrong

```toml
[appimage]
excludedLibs = ["libpdfium.so"]
```

```text
cargo packager succeeded -> accept and publish the AppImage
```

#### Correct

```toml
[appimage]
excludedLibs = ["libpdfium.so", "libwayland*"]
```

```text
static contract -> build -> extract and inspect -> isolated Wayland startup -> publish
```

## Scenario: Linux RPM Packaging

### 1. Scope / Trigger

- Trigger: changing the Linux desktop package commands, `scripts/build-rpm.mjs`,
  the updater manifest, or a tagged/candidate Linux release workflow.
- The pinned cargo-packager (0.11.8) has no RPM bundler, so the RPM is derived
  from the reviewed `.deb` rather than from the packager itself.

### 2. Signatures

```text
scripts/build-rpm.mjs --config apps/desktop/Packager.<channel>.toml --out-dir <dir>
rpmbuild -bb <generated.spec> --target <triple> --define "_topdir <dir>"
pnpm package:{preview,rc,stable}
node scripts/check-release.mjs
```

### 3. Contracts

- `scripts/build-rpm.mjs` extracts `data.tar.*` from the `.deb` ar archive and
  drives `rpmbuild`; the installed files, modes, and embedded PDFium runtime
  stay byte-identical to the reviewed `.deb`.
- The generated spec sets `__strip` and `__objcopy` to `/bin/true`. Stripping
  would rewrite the reviewed ELF payload and cannot process the cross-built
  aarch64 binaries.
- `rpmbuild` derives library `Requires` from ELF `NEEDED`; `/bin/sh` is required
  explicitly for the `vibex-tui` launcher. Never hand-translate Debian package
  names into RPM names.
- A prerelease `-` becomes RPM's `~`, so `0.1.0-preview.1` sorts below `0.1.0`.
- The GPU/channel identity comes from the same `build-channel.mjs` build as the
  deb and AppImage, so `vibex status` reports `channel-source=packaged`.
- The release publishes `vibex-<version>-linux-<arch>-rpm.rpm` for x86_64 and
  aarch64 and binds it in the updater manifest as `rpm`/`system_installer`.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| `rpmbuild` is missing on the packaging host | `build-rpm.mjs` fails with the host requirement. |
| The `.deb` carries no `data.tar` | Fail before staging. |
| The staged tree is empty | Fail instead of emitting an empty RPM. |
| `__strip` is left at the host `strip` | Reject: it rewrites reviewed bytes and fails on aarch64. |
| The release lacks `*-linux-*-rpm.rpm` | `require_artifact_class` fails the publish job. |
| The manifest omits the rpm artifact | `pnpm check:release` fails. |

### 5. Good / Base / Bad Cases

- Good: the x86_64 RPM contains the same PDFium runtime as the `.deb`, carries
  `libc.so.6()(64bit)` requirements, and installs on an RPM distro.
- Base: the aarch64 RPM is cross-built on the x86_64 runner without the PDFium
  payload and still carries the SONAME requirements from the aarch64 ELF.
- Bad: running the host `strip` over the aarch64 payload, which aborts the build
  and would have altered the reviewed binaries.

### 6. Tests Required

- Run `pnpm check:release` and `node scripts/release-body.test.mjs`.
- Build the affected channel `.deb`, run `scripts/build-rpm.mjs`, and assert
  `rpm -qp --qf '%{ARCH}'` reports the expected architecture.
- Assert the RPM dependency set matches the deb's runtime libraries by SONAME,
  not by distro package name.

### 7. Wrong vs Correct

#### Wrong

```text
deb -> hand-written Requires mapping -> rpmbuild with the host strip
```

#### Correct

```text
reviewed deb -> extract data.tar -> spec with __strip=/bin/true -> rpmbuild -> SHA-256 sidecar
```

## Scenario: Packaged Linux PTY Host Environment

### 1. Scope / Trigger

- Trigger: `TerminalManager` starts an interactive user shell from a Linux
  AppImage process whose launcher injected package-private runtime environment.

### 2. Signatures

```text
TerminalManager::spawn_runtime(cwd, session) -> TerminalSession
sanitize_terminal_environment(&mut portable_pty::CommandBuilder)

AppImage detection: APPDIR = absolute path
Filtered path-list keys: PATH, LD_LIBRARY_PATH, GSETTINGS_SCHEMA_DIR,
  GST_PLUGIN_SYSTEM_PATH, GST_PLUGIN_SYSTEM_PATH_1_0, PERLLIB,
  PYTHONHOME, PYTHONPATH, QT_PLUGIN_PATH, XDG_DATA_DIRS
Removed launcher keys: APPDIR, APPIMAGE, ARGV0, OWD,
  PYTHONDONTWRITEBYTECODE
```

### 3. Contracts

- Sanitize only the PTY child command. Do not mutate the desktop process
  environment because the packaged binary still needs its AppImage libraries
  and resource paths.
- When `APPDIR` is an absolute path, remove path-list entries rooted beneath it
  and preserve every host entry in order. Remove a key when no host entry
  remains.
- Remove AppImage launcher markers and the launcher-owned Python bytecode flag
  from the child. Preserve unrelated user variables exactly.
- Missing or non-absolute `APPDIR` means ordinary development/native launch;
  leave the environment unchanged. Non-Linux implementations are no-ops.
- This boundary prevents host commands from loading the AppImage runtime. In
  particular, linuxdeploy may set `PYTHONHOME=<APPDIR>/usr` without packaging
  Python's standard library, causing shell startup helpers to fail importing
  `encodings`.

### 4. Validation & Error Matrix

- Absolute `APPDIR` plus mixed host/AppImage `PATH` -> retain host entries only.
- `PYTHONHOME` or `PYTHONPATH` contains only AppImage paths -> remove the key.
- Package-only `LD_LIBRARY_PATH` -> remove it from the PTY child.
- Missing/relative `APPDIR` -> no environment rewrite.
- Path-list reconstruction fails -> remove the affected package-contaminated
  key rather than passing an invalid value to the shell.
- Unrelated environment entry -> preserve byte-for-byte.

### 5. Good / Base / Bad Cases

- Good: an AppImage terminal starts the user's fish/bash shell, and a Python
  greeting helper resolves the host Python and imports `encodings` normally.
- Base: `cargo run` has no `APPDIR`; the terminal inherits the developer's
  virtualenv and other ordinary environment unchanged.
- Bad: clear the whole child environment, which loses the user's PATH, locale,
  SSH agent, toolchain, and shell configuration.
- Bad: pass AppImage `PYTHONHOME`, `PYTHONPATH`, or `LD_LIBRARY_PATH` into the
  interactive shell because the desktop process itself needed them.

### 6. Tests Required

- Unit-test a mixed AppImage/host PATH and assert order-preserving host output.
- Assert `PYTHONHOME`, `PYTHONPATH`, launcher markers, and package-only library
  paths are absent after sanitation.
- Assert an unrelated sentinel variable survives unchanged.
- Run the terminal service tests and compile the GPUI desktop target after
  changing this boundary.

### 7. Wrong vs Correct

#### Wrong

```rust
let command = CommandBuilder::new(shell); // inherits APPDIR Python/runtime paths
pair.slave.spawn_command(command)?;
```

#### Correct

```rust
let mut command = CommandBuilder::new(shell);
command.cwd(cwd);
sanitize_terminal_environment(&mut command); // child-only host environment
pair.slave.spawn_command(command)?;
```

## Scenario: A PTY Child Must Be Told What The Emulator Is

### 1. Scope / Trigger

- Trigger: a program started inside a Vibex terminal tab reads the *outer*
  terminal's identity from the inherited environment and draws for a terminal
  that is not there.
- Concretely: the desktop runs inside kitty, a tab is opened, and the Vibex TUI
  is started in it. `TERM=xterm-kitty` and `KITTY_WINDOW_ID` survive into the
  child, picture detection concludes it can place images, and every Agent brand
  mark is drawn as blank cells because the PTY emulator has no pixel layer and
  drops the APC the picture travels in.

### 2. Signatures

```text
vibex_terminal_ui::child_environment() -> ChildEnvironment
  ChildEnvironment::removed() -> impl Iterator<Item = &'static str>
  ChildEnvironment::written() -> impl Iterator<Item = (&'static str, &'static str)>

TerminalManager::spawn_runtime(cwd, session) -> TerminalSession
TerminalManager::create_command(workspace_root, request) -> TerminalSession
declare_pty_terminal_environment(&mut portable_pty::CommandBuilder)

Written: TERM=xterm-256color, COLORTERM=truecolor, VIBEX_TUI_IMAGE=off
Removed: KITTY_WINDOW_ID, KITTY_PID, KITTY_PUBLIC_KEY, KITTY_LISTEN_ON,
  TERM_PROGRAM, TERM_PROGRAM_VERSION, LC_TERMINAL, LC_TERMINAL_VERSION,
  GHOSTTY_RESOURCES_DIR, WEZTERM_EXECUTABLE, WEZTERM_PANE,
  WT_SESSION, WT_PROFILE_ID
```

### 3. Contracts

- The emulator states what it can draw; the PTY host only applies it. The claim
  lives in `vibex-terminal-ui::capability` because the grid is what a child
  writes into, and another host that forgot it would reintroduce the bug from a
  different file.
- The emulator has no pixel layer (`DRAWS_PICTURES == false`): the native core
  drops the APC an image protocol travels in, and the WASM fallback keeps even
  less. `TERM` must therefore not name a graphics terminal.
- `COLORTERM=truecolor` is stated, not inferred: the emulator resolves `Rgb`
  cells faithfully, while `xterm-256color` is a name that does not promise
  24-bit colour. Leaving it out drops the page to the 256-colour cube.
- `VIBEX_TUI_IMAGE=off` is the TUI's own override and outranks detection, so a
  mark falls back to the Agent's name even if another pixel claim leaks back in
  later. It is set *after* the clears; it is not itself cleared.
- A caller-supplied `request.env` cannot override these three: the declaration
  is applied last in `create_command`.
- Everything else the reader exported is preserved byte-for-byte, including
  `PATH`, locale, SSH agent, and unrelated `VIBEX_*`.

### 4. Validation & Error Matrix

- Child inherits `TERM=xterm-kitty` -> child sees `xterm-256color`.
- Child inherits `KITTY_WINDOW_ID` / `KITTY_PUBLIC_KEY` -> both absent, so the
  kitty OSC 5522 clipboard probe is not attempted either.
- Child inherits no `COLORTERM` -> `truecolor` is filled in.
- Caller passes `TERM_PROGRAM=iTerm.app` in `request.env` -> resolution still
  ends with the declared values.
- Caller passes an unrelated variable -> preserved.
- Explicit command terminal (`create_command`) -> same declaration applied.

### 5. Good / Base / Bad Cases

- Good: the TUI started in a tab names the Agent in the new-session sentence,
  the composer's info line, and the session list, instead of leaving those cells
  blank.
- Base: a shell in a tab still resolves a normal 24-bit palette and a name every
  tool recognises.
- Bad: inherit the outer terminal's environment unchanged — the client spends
  cells on escapes the emulator discards and reports success.
- Bad: clear the whole environment, which loses PATH, locale, and the reader's
  own tooling.
- Bad: keep the variable list in the PTY host rather than the emulator, so a
  second host (remote seat, new spawn path) silently keeps the bug.

### 6. Tests Required

- `vibex-terminal-ui` asserts `DRAWS_PICTURES` is false, `TERM_NAME` names no
  graphics terminal, and the override is neither in the clear list nor written
  twice.
- `vibex-terminal-ui` asserts an image-protocol APC leaves the cells it would
  have covered empty — the evidence that the declaration is necessary.
- `vibex-terminal` asserts the builder ends with `TERM=xterm-256color`,
  `COLORTERM=truecolor`, `VIBEX_TUI_IMAGE=off`, no outer-terminal names, and the
  reader's sentinel preserved.
- `vibex-terminal` spawns a real shell and asserts the same values from inside
  it, so the test covers the spawn path and not only the builder.

### 7. Wrong vs Correct

#### Wrong

```rust
// The desktop's own environment says "kitty"; the child believes it.
let command = CommandBuilder::new(shell);
```

#### Correct

```rust
let mut command = CommandBuilder::new(shell);
sanitize_terminal_environment(&mut command);
declare_pty_terminal_environment(&mut command); // the emulator's own claim
```
