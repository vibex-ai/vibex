# SSH Remote Runtime

Vibex desktop can run its authoritative runtime on another machine and drive
it over SSH. The desktop installs `vibex-server` on the remote host, starts it
on loopback with a pinned TLS certificate, opens an `ssh -L` tunnel, fetches a
one-time pairing code over SSH and claims it itself, then connects over
[Remote Protocol v2](protocol-v2.md).

You do not need Docker, an HTTPS certificate, a public port, or a manually
copied pairing code. You do need SSH access to the host — or, for a Linux host
without sshd, an out-of-band console to bootstrap it once.

The same flow covers a WSL2 distro on the local Windows machine, which needs no
sshd at all.

> **Beta.** The feature is always available; see [Enabling it](#enabling-it).

## Contents

- [Quick start (Linux over SSH)](#quick-start-linux-over-ssh)
- [Pairing link (no SSH)](#pairing-link-no-ssh)
- [macOS remote](#macos-remote)
- [Windows 11 + WSL2](#windows-11--wsl2)
- [Linux without sshd (bootstrap)](#linux-without-sshd-bootstrap)
- [Upgrade and rollback](#upgrade-and-rollback)
- [Edit, remove, uninstall](#edit-remove-uninstall)
- [Security boundary](#security-boundary)
- [Developing the feature](#developing-the-feature)
- [Troubleshooting](#troubleshooting)
- [Operations reference](#operations-reference)
- [Enabling it](#enabling-it)
- [Support matrix](#support-matrix)

## Quick start (Linux over SSH)

Prerequisites on the desktop:

- An OpenSSH client (`ssh`, `ssh-keygen`) on `PATH`.
- A host entry in `~/.ssh/config` (or the config file you point Vibex at) that
  logs in **non-interactively** — key or agent authentication. Vibex runs
  every command with `BatchMode=yes`, so password and keyboard-interactive
  prompts are never answered.
- The host key already in `known_hosts`. Vibex never accepts an unknown key on
  your behalf; connect once from a terminal (`ssh <alias>`) and compare the
  fingerprint first.

Prerequisites on the host:

- Linux x86_64 or aarch64 with glibc 2.35 or newer (Ubuntu 22.04+, Debian 12+,
  RHEL 9+).
- `tar` and `sha256sum` (or `shasum`), a writable home directory, and at least
  512 MiB free under it.
- No root access is required; everything lives in your home directory.

Steps:

1. Settings → Remote instances → **Add SSH connection**. Vibex lists the hosts
   it finds in your SSH config.
2. Pick the host and choose **Probe and add**. The probe checks OS,
   architecture, glibc, free space, tools, and whether the runtime port is
   free, then saves the connection and starts provisioning.
3. Provisioning walks through *Resolve host → Check environment → Upload →
   Install → Start → Open tunnel → Pair → Connect → Ready*. A failed step shows
   a diagnostics card with the next step (see [Troubleshooting](#troubleshooting)).
4. When it is Ready, the runtime appears in the title bar's **Remote
   instances** switcher and becomes the active runtime. Switch back to the local
   runtime from the same panel at any time.

The runtime keeps running when SSH disconnects. To reconnect — after a dropped
tunnel or an app restart — the desktop starts the runtime again if it stopped,
re-opens the tunnel, and connects with the stored, pinned credential. If that
fails at launch, the workbench falls back to the local runtime; choose
**Connect** (or **Fix**) on the connection to provision and pair again.

## Pairing link (no SSH)

A runtime that already prints a pairing link can be added directly, without
SSH, a tunnel, or a Docker image. `vibex-server serve` prints a
`vibex://pair#/code/<payload>` line next to the one-time numeric code; the link
carries the server address and, when the runtime uses its own certificate, the
certificate to pin.

1. Start the runtime on the host and copy the `vibex://pair#/code/...` line it
   printed. The code is single-use and expires.
2. Settings → Remote instances → **Connect with pairing link**.
3. Paste the whole link. The dialog hides the address field because the link
   already carries it. If you only have the numeric code, leave the link field
   as the code and enter the runtime's address, for example
   `https://192.168.1.10:8765`.
4. The runtime is added to **Remote connections** as a *Pairing link* instance
   and the desktop connects to it. Reconnect later from that row, or use the
   runtime switcher; **Remove** drops this machine's grant without touching the
   runtime.

A wrong or expired code keeps the dialog open with the reason, so a new code
can be pasted without reopening it. The link is a secret: treat it like the
one-time code and do not paste it into logs or chat.

## macOS remote

macOS hosts are supported as **remote development machines** (beta), on
Apple silicon and Intel.

1. On the Mac, turn on Remote Login: **System Settings → General → Sharing →
   Remote Login**, or run:

   ```bash
   sudo systemsetup -setremotelogin on
   ```

2. Add the Mac as in the [quick start](#quick-start-linux-over-ssh).

The server artifact is ad-hoc signed and uploaded over SSH, so it carries no
quarantine attribute and Gatekeeper does not block it; it is not notarized.

Lifecycle (Runtime Manager → the runtime → *macOS lifecycle*):

- **nohup** (default) — started on demand; survives SSH disconnects, not a
  reboot. The desktop starts it again on the next connect.
- **At login** — a per-user LaunchAgent
  (`~/Library/LaunchAgents/dev.vibex.server.<profile>.plist`, `RunAtLoad`,
  no `KeepAlive`) starts the runtime when that user logs in. LaunchAgents need
  a GUI login session, so enable automatic login if the Mac must come back
  unattended after a reboot.

Sleep pauses the runtime and drops the tunnel; the desktop reconnects after the
Mac wakes. To keep the Mac awake while you work, run `caffeinate -i` on it or
turn on *Prevent automatic sleeping* in System Settings.

## Windows 11 + WSL2

A WSL2 distro on the same Windows machine is treated as a local Linux
environment, not a remote Windows host. No sshd and no SSH keys are involved.

1. Install WSL2 and at least one distro (`wsl --install`).
2. Settings → Remote instances → **Add WSL runtime**, pick the distro, and choose
   **Connect WSL**. The **Runtime port** field defaults to `8765`; change it
   before connecting when a service inside the distro already listens there.
   The dialog checks the port first and shows the conflicting port number, so
   it can be corrected and retried in place.
3. The **WSL runtime setup** dialog reports each step — distro check, manifest,
   runtime download, install, start, forwarding, pairing, connect — and keeps
   running if you close it. The connection stays listed under **Remote
   connections** with its live status, so a failed attempt can be retried or
   inspected from there.

The chosen port is stored in the WSL connection profile and reused for the
install, start, pairing, and every later reconnect.

Vibex runs the Linux x86_64 artifact inside the distro through `wsl.exe`,
installs it under the distro user's `~/.local/share/vibex/server`, and reaches
it through WSL2 localhost forwarding. The Runtime Manager shows it as
`WSL · <distro>`.

The desktop holds the runtime as the foreground process of a `wsl.exe` child,
because WSL stops a distro once its last Windows client exits. After
`wsl --shutdown` (or a crash) the desktop notices the child exit, starts the
distro and the runtime again, and reconnects.

If localhost forwarding is disabled (`localhostForwarding=false` in
`%UserProfile%\.wslconfig`), the connect fails at the forwarding check; turn it
back on and run `wsl --shutdown`.

Native Windows hosts are not supported.

## Linux without sshd (bootstrap)

A fresh VM may have no SSH server. If you can reach a root shell another way —
the cloud provider's web console, a serial console, or cloud-init — Vibex can
generate a one-time command that sets SSH up.

1. Settings → Remote instances → **Bootstrap SSH**.
2. Enter the **existing** Linux account Vibex will connect as (for example
   `ubuntu`, `debian`, `ec2-user`) and choose **Generate command**. The desktop
   public key is read from `~/.ssh/id_ed25519.pub` (or `id_rsa.pub` /
   `id_ecdsa.pub`).
3. **Copy command** and run it in the console within 15 minutes.
4. Add a matching entry to `~/.ssh/config`, add the printed host-key
   fingerprint to `known_hosts` after comparing it, and choose **Recheck SSH**.
   Provisioning then continues over SSH as usual.

The command embeds the audited payload (`scripts/vibex-bootstrap.sh`),
checks its SHA-256 before running it, and passes a token of the form
`v1.<expires-ms>.<nonce>`. The script:

- installs the OpenSSH server with `apt`, `dnf`, `yum`, or `apk`;
- enables and starts sshd, creating its run directory where needed;
- appends the one desktop key to that user's `authorized_keys`;
- prints the host-key fingerprints;
- rejects an expired token, and records a used token under
  `/var/lib/vibex/` so replaying the same command is refused;
- refuses a locked account when sshd has no PAM (Alpine), instead of reporting
  a login that would never work.

It never changes `PasswordAuthentication`, never enables root login, and never
touches the firewall. If the provider's firewall or security group blocks port
22, open it yourself.

For new VMs, `scripts/vibex-bootstrap-cloud-init.yaml` is a cloud-init template
that creates a `vibex` user with your key and installs OpenSSH. Replace the key
placeholder before use. It grants that user passwordless sudo — remove the
`sudo` line if you do not want that.

Without SSH access and without any out-of-band console, a host cannot be
initialized.

## Upgrade and rollback

When the connected runtime is older than the desktop, the Runtime Manager shows
**Update runtime**. Upgrading:

1. downloads the matching server artifact from the signed release manifest and
   verifies its signature, size, and SHA-256;
2. uploads and installs it into a new version directory;
3. stops the old runtime and snapshots its database (with WAL/SHM) under
   `backups/`;
4. starts the new version and waits for health;
5. switches `current`, keeping the old version as `previous`.

If the new version fails health, the desktop stops it, switches back to
`previous`, restores the database snapshot, and starts the old version.

An upgrade **restarts the runtime and interrupts running turns and terminals**;
the desktop asks before it starts. The runtime home — identity, TLS
certificate, device grants, data — is kept, so **no re-pairing is needed**.

Per-connection policy (Runtime Manager → the runtime):

- **Notify** (default) — show Update runtime and wait for you.
- **When idle** — recorded as a preference; there is no background scheduler
  yet, so it behaves like Notify.
- **Pin** — hide the update action for this runtime.

Upgrades never cross channels (stable ↔ rc). Old version directories other
than `current` and `previous` are cleaned up after a successful upgrade.

### Compatibility

The desktop evaluates every connected runtime:

| State | Meaning | Action |
| --- | --- | --- |
| Compatible | Same protocol, channel, and major/minor version | — |
| Update available | Runtime one minor version (or a patch) behind | Update runtime |
| Runtime update required | Runtime two or more minor versions behind, or missing a required capability | Update runtime |
| Update Vibex | Runtime newer than this desktop | Update Vibex (Settings → About) |
| Incompatible | No shared protocol version, a different channel (stable vs rc), or a different major version | Install matching versions on both sides |

The protocol range, channel, and major version are hard gates; the minor and
patch distance only drives the recommendation.

## Edit, remove, uninstall

- **Edit** changes the display name, SSH client and config path, workspace
  roots, and (until the runtime is bound) the local tunnel port. Reconnect to
  apply.
- **Remove** deletes only the local connection profile and credential. The
  remote runtime and its data stay on the host.
- **Uninstall runtime** stops the remote process (and unloads the macOS
  LaunchAgent), deletes the installed versions, and — only if you tick it —
  the runtime home. It refuses any install root outside your remote home and
  never deletes workspace files.

## Security boundary

Trust chain: **SSH host key → your SSH authentication → pinned TLS certificate
→ device grant**.

- **Host keys.** Every `ssh` call passes `StrictHostKeyChecking=yes`. An
  unknown key and a changed key are both hard failures; a changed key shows the
  old and new fingerprints. There is no `accept-new` path.
- **Loopback only.** The runtime binds `127.0.0.1:<port>` on the host and the
  tunnel binds `127.0.0.1:<local-port>` on the desktop, with
  `ExitOnForwardFailure=yes`. Nothing listens on a public interface.
- **TLS pinning.** The runtime's self-signed certificate reaches the desktop
  over SSH, out of band, and is pinned on first use; a different certificate is
  rejected.
- **Pairing code.** Fetched over SSH with `pairing-code --json` and claimed
  directly. It is never shown in the UI, written to the server log (the
  runtime starts with `serve --no-pairing`), included in diagnostics, or
  printed by `Debug`.
- **Artifacts.** Only artifacts listed in a signed release manifest are
  downloaded; size and SHA-256 are checked on the desktop and again on the
  host. There is no unsigned fallback in RC, Stable, or any signed release
  build carrying `VIBEX_UPDATE_PUBLIC_KEY`. A debug or unsigned preview build
  may instead install a tarball you built yourself — see
  [Developing the feature](#developing-the-feature) — and that path is compiled
  out of every RC, Stable, and signed release build.
- **Remote commands.** Scripts are sent on stdin to `sh -s`; every argument is
  shell-quoted, and host names, paths, user names, and keys are validated
  before anything runs.
- **Secrets on disk.** The remote env file is `0600` under a `umask 077`
  state directory. On the desktop the connection profiles and credentials are
  `0600` on Unix; on Windows they rely on the default ACL of your user profile
  directory.
- **Phones.** An SSH or WSL runtime is reachable only through the desktop's
  tunnel. Phones cannot pair with it directly.

## Developing the feature

Provisioning normally reads the headless runtime out of the signed release
manifest, and only a release build carries the verification key that makes the
manifest trustworthy. `pnpm dev:desktop` and the preview package do not, so
every add answered

```text
app_update_verification_key_unavailable: this Vibex build does not contain an update verification key
```

A **debug** or unsigned **preview** build therefore also accepts a locally built tarball:

```bash
# 1. Build and package the server once, then again after each server change.
pnpm dev:server-artifact                       # debug build, host platform
pnpm dev:server-artifact --release             # release build, faster runtime
pnpm dev:server-artifact --target aarch64-unknown-linux-gnu

# 2. Start the debug or preview desktop with the artifact it just printed.
export VIBEX_DEV_SERVER_ARTIFACT="$PWD/target/dev-server-artifacts/vibex-server-0.1.14-linux-x86_64.tar.gz"
pnpm dev:desktop
```

The tarball has the same shape the release ships — one top-level
`vibex-server` — so the install script and the upgrade transaction run
unmodified; size and SHA-256 are computed from the file and verified on the
host exactly as a release artifact is.

| Variable | Meaning |
| --- | --- |
| `VIBEX_DEV_SERVER_ARTIFACT` | Path to a single tarball, or a directory containing per-target tarballs (e.g. `target/dev-server-artifacts` with both `linux-x86_64` and `macos-arm64`). Target OS and architecture are validated before upload so a mismatched binary is never pushed to the host. Unset means "use the signed manifest", which is what RC, Stable, and signed release builds do. |
| `VIBEX_DEV_SERVER_VERSION` | Version to install it as. Defaults to the version in the file name (`vibex-server-<version>-linux-x86_64.tar.gz` → `<version>`), then to this desktop's own version. |

Notes:

- The override is compiled out of RC, Stable, and any signed release build
  carrying `VIBEX_UPDATE_PUBLIC_KEY`: those builds resolve artifacts only
  through the signed manifest. Local unsigned `preview` builds (`pnpm
  package:preview`, `node scripts/build-channel.mjs preview`, or `cargo build
  -p vibex-desktop --release`) honor `VIBEX_DEV_SERVER_ARTIFACT` just like
  `pnpm dev:desktop`.
- The upgrade transaction accepts an **equal** version for a development
  artifact, so the loop is "rebuild the server, Update runtime" without editing
  a version by hand. A downgrade is still refused, and a release artifact keeps
  the strict newer-than rule.
- The connection's channel is derived from the installed version, and a
  development build reports its own version, so a `0.1.14` server pairs with a
  `0.1.14` desktop. Building the server from a different version than the
  desktop puts the connection in `update_recommended` / `desktop_update_required`;
  keep them equal while developing.
- **The tarball must run on the host.** A debug `vibex-server` links the
  developer machine's glibc, so a container or VM with an older libc refuses it
  with `GLIBC_2.xx not found` at the start step. Either develop against a host
  whose glibc is at least yours, build with
  `cargo build -p vibex-server --target <triple>` inside the oldest image you
  target, or package a release build (`pnpm dev:server-artifact --release`).
- `VIBEX_WSL_E2E_ARTIFACT` still works as the older spelling of the same
  override.

## Troubleshooting

Each failure shows a card with the classified cause, next steps, **Copy
diagnostics**, and — once the runtime is installed — **View log** (the last 200
lines of `server.log`) and **Copy log command**.

| Card | Codes | What to do |
| --- | --- | --- |
| SSH client missing | `ssh_client_missing`, `ssh_spawn_failed` | Install OpenSSH: `sudo apt install openssh-client` (Debian/Ubuntu) or `brew install openssh` (macOS). On Windows use WSL instead. |
| No SSH server | `ssh_connection_refused` | Linux: install/start sshd, or use [bootstrap](#linux-without-sshd-bootstrap). On a Mac this card reads *Remote Login is off* — turn on Remote Login. On a first connect, when the OS is not known yet, the card offers both. |
| Authentication failed | `ssh_auth_failed` | Make sure `ssh <alias>` logs in from a terminal without a prompt (key loaded in the agent, right `IdentityFile`), then Retry. |
| Host key unknown | `ssh_host_key_unknown` | Run `ssh <alias>` once in a terminal, compare and accept the fingerprint, then Retry. |
| Host key changed | `ssh_host_key_changed` | Stop. Compare the old and new fingerprints with the host's owner. Only after confirming a legitimate change, remove the old entry with `ssh-keygen -R <host>` and reconnect. |
| Timeout / DNS | `ssh_timeout`, `ssh_dns_failed` | Check the host name, network, VPN, and firewall. |
| Permission | `ssh_permission_denied`, `ssh_environment_home_not_writable` | Fix ownership and write permission of the remote home and install root. |
| Disk | `ssh_environment_disk_low` | Free at least 512 MiB under the remote home. |
| glibc too old | `ssh_environment_glibc_too_old`, `ssh_environment_missing_glibc` | The host needs glibc 2.35+ (Ubuntu 22.04+, Debian 12+, RHEL 9+). musl-only hosts such as Alpine cannot run the runtime. |
| Port busy | `ssh_environment_port_busy` | Another program holds the runtime port. Free it or Retry; the next free port is chosen. A port already served by this host's own Vibex runtime is kept, not skipped. |
| Runtime home locked | `ssh_runtime_home_locked` | Another Vibex host (desktop, TUI authority, or another `vibex-server`) holds `<home>/.vibex-runtime.lock`. When the owner publishes `.vibex-runtime-owner.json`, choose **Attach without interrupting** (forwards over the live owner's loopback gateway) or **Take over as background server** (cooperatively yields the owner and starts `vibex-server`); for a legacy lock without owner metadata, close the other Vibex process or select a separate runtime home. |
| Start failed | `ssh_launch_failed`, `ssh_runtime_start_failed`, `ssh_runtime_health_timeout`, `ssh_runtime_port_conflict`, … | View log, fix the cause it names, Retry. A runtime still bound to an older port is stopped and restarted on the port the connection uses. |
| Version | `ssh_upgrade_incompatible` | Update runtime or Update Vibex, per the compatibility state. |
| Tunnel | `ssh_tunnel_*` | Usually the local port is taken or SSH dropped; Retry. |
| Pairing | `ssh_pairing_*`, `remote_*` | Retry. If the runtime revoked this desktop, choose Connect on the connection to pair again. |
| Upgrade | `ssh_upgrade_*` | The upgrade rolled back to `previous`; View log for the new version's failure. |
| WSL unavailable | `wsl_*` (`wsl_missing`, `wsl_list_spawn_failed`, `wsl_exec_failed`, `wsl_exec_refused`, `wsl_list_timeout`, …) | WSL is reached through `wsl.exe`, not SSH, so an sshd or a key is not the problem. Run `wsl --update` and `wsl -l -v`: no distro listed means WSL itself is not installed or registered. `wsl_exec_refused` means the distro would not run even `/bin/true`, while a `wsl_command_failed` that says a trivial command ran is the command inside the distro failing. Every `wsl.exe` failure keeps the child's own stdout and stderr, and Retry in the **Add WSL runtime** dialog rereads the list without reopening it. |

## Operations reference

On the host (`$HOME` is the remote user's home):

| Path | Contents |
| --- | --- |
| `~/.local/share/vibex/server/<version>/vibex-server` | Installed versions |
| `~/.local/share/vibex/server/current`, `previous` | Symlinks to the active and the rollback version |
| `~/.local/share/vibex/server/home/` | Runtime home: identity, TLS certificate, device grants, `vibex.db`, provider secrets (file store) |
| `~/.local/share/vibex/server/backups/upgrade-*` | Database snapshots taken before upgrades |
| `~/.local/state/vibex/server/runtime.env` | Runtime environment (`0600`) |
| `~/.local/state/vibex/server/server.log` | Server log |
| `~/.local/state/vibex/server/runtime.pid` | PID file |
| `~/Library/LaunchAgents/dev.vibex.server.<profile>.plist` | macOS *At login* lifecycle only |

### Cooperative `VIBEX_HOME` ownership handover

An SSH profile can adopt an existing data directory on the host (for example
`~/.vibex/desktop-<channel>`) instead of the managed `~/.local/share/vibex/server/home/`.
Only one process holds `<home>/.vibex-runtime.lock` at a time. Authoritative
hosts (`vibex-desktop`, `vibex-server`, and a local `vibex` TUI authority) write
`<home>/.vibex-runtime-owner.json` (`0600`) alongside a loopback authenticated
control endpoint.

When provisioning or reconnect encounters a locked home owned by a cooperative
host, the desktop inspects it (`vibex-server home inspect --json`, never
exposing the local control token) and prompts for an explicit choice:

- **Attach without interrupting** — runs `vibex-server home ensure-gateway` so
  the live owner exposes a loopback Remote v2 gateway and forwards the SSH
  tunnel to it without stopping the owner.
- **Take over as background server** — runs `vibex-server home yield --force`,
  waits for `.vibex-runtime.lock` to clear, and starts `vibex-server`. A
  yielded desktop or TUI authority automatically reattaches to the successor's
  loopback gateway as a local client (and reclaims ownership if the external
  host later exits).

Because desktop, TUI authority, and `vibex-server` all derive their TLS
certificate and `server_id` from the same `<home>/relay/desktop-identity.json`
and share `trusted_devices` in SQLite WAL, switching between attaching to a
live desktop and running `vibex-server` on the same home requires no re-pairing.
Uninstalling the server removes only the install root, leaving an adopted
runtime home intact.

Manual control over SSH:

```bash
# status (JSON)
ssh <alias> 'set -a; . ~/.local/state/vibex/server/runtime.env; set +a; ~/.local/share/vibex/server/current/vibex-server status --json'

# inspect or yield a home owner
ssh <alias> 'set -a; . ~/.local/state/vibex/server/runtime.env; set +a; ~/.local/share/vibex/server/current/vibex-server home inspect --json'

# stop
ssh <alias> 'set -a; . ~/.local/state/vibex/server/runtime.env; set +a; ~/.local/share/vibex/server/current/vibex-server stop'

# log
ssh <alias> 'tail -n 200 ~/.local/state/vibex/server/server.log'
```

Manual uninstall (what **Uninstall runtime** does): stop the runtime, then
`rm -rf ~/.local/share/vibex/server` — keep `~/.local/share/vibex/server/home`
if you want to keep identity and data. On macOS also run
`launchctl bootout gui/$(id -u)/dev.vibex.server.<profile>` and delete the
plist.

On the desktop, connection profiles live in the Vibex home as
`ssh-connections.json` and `wsl-connections.json`; the runtime credential sits
in the remote runtime registry next to them.

## Enabling it

SSH and WSL runtimes are part of every build. Their settings live under
**Settings → Remote instances** in the workspace group, next to the other
runtime surfaces; nothing has to be switched on first.

Earlier releases hid that section behind a Developer setting and the
`VIBEX_SSH_REMOTE_RUNTIME` environment variable. Both are gone: an SSH or WSL
runtime that is active in the registry boots and switches like any other remote
runtime. Docker/HTTPS servers, Remote v2 Direct/Relay, and phone pairing are
unchanged.

## Support matrix

Status as verified across the current `0.1.x` releases (including `0.1.14`).
Anything not listed is untested.

| Platform | Status | Verified on |
| --- | --- | --- |
| Linux x86_64 | Beta | Ubuntu 24.04 (CI Docker E2E: provision, uninstall, upgrade + rollback); artifact smoke on Ubuntu 22.04 |
| Linux aarch64 | Experimental | Artifact is built and published (glibc 2.35 baseline); no end-to-end run on aarch64 hardware |
| macOS 14 arm64 | Beta | Real M1 hardware: provision, SSH disconnect, reboot with At login, sleep/wake, upgrade + rollback, uninstall |
| macOS x86_64 | Experimental | x86_64 artifact only under Rosetta on Apple silicon; no Intel Mac run |
| Windows 11 + WSL2 | Beta | Real Windows 11 machine (Arch distro): connect without sshd, recovery after `wsl --shutdown` |
| Bootstrap: Ubuntu / Debian | Beta | Docker Ubuntu 24.04, WSL2 Ubuntu without sshd |
| Bootstrap: RHEL 9, Alpine 3.20 | Experimental | Containers / WSL2 only; Alpine bootstrap works but the runtime itself needs glibc |
| Native Windows host | Unsupported | — |
