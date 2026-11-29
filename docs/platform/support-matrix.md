# Platform Support Matrix

This page describes the native Vibex product surfaces and the validation
required for a support claim. A successful compile is build evidence; native
pixels, input, packaging, and physical-device behavior require
platform-specific checks.

## Client Surfaces

| Surface | Current role | Build or validation entry point | Support boundary |
| --- | --- | --- | --- |
| Linux desktop | Primary native development target and full local workbench | `pnpm dev:desktop`, `pnpm package:preview` | Release claims require package, input, and rollback evidence for the exact source and lockfile. |
| macOS desktop | Native build target | `cargo check -p vibex-desktop --locked` | Packaging, signing, and physical UI claims require macOS evidence. |
| Windows desktop | Native build target | `cargo check -p vibex-desktop --locked` | Packaging, signing, install, and physical UI claims require Windows evidence. |
| Android | nsh (Native Shell) client replacing the GPUI one, with the same `applicationId` so it upgrades in place | `pnpm build:mobile:android` | Each rebuilt APK needs source-bound device or emulator validation before a release claim. |
| iOS | nsh (Native Shell) client replacing the GPUI one, with the same bundle id so it upgrades in place | `pnpm build:mobile:ios` on macOS | Simulator/device, signing, and distribution validation remain separate release evidence. |
| Relay server | Optional user-self-hosted encrypted transport | `pnpm smoke:relay:local` | Relay is transport only; deployment, TLS, NAT, and device proof are operator-owned. |
| SSH / WSL runtime (beta) | Desktop-provisioned `vibex-server` on a Linux or macOS host over SSH, or in a local WSL2 distro | `scripts/e2e-ssh-docker.sh <server-tarball>`; `pnpm dev:server-artifact` for a development or preview build | Settings → Remote instances; per-platform status in [SSH Remote Runtime](../remote/ssh-runtime.md#support-matrix). A debug or unsigned preview desktop has no update verification key, so it provisions from `VIBEX_DEV_SERVER_ARTIFACT` instead of the signed manifest — see [Developing the feature](../remote/ssh-runtime.md#developing-the-feature). |
| Terminal (TUI) | Character-grid client for an authority or remote runtime | `cargo test -p vibex-tui`, `vibex status` | Requires an interactive terminal; CJK and RTL rendering depend on the user's terminal font and width tables, which are not queryable. Installed as `vibex` and `vibex-tui`; the client serves the channel its package was built as, so no environment variable is needed on first run. |

Desktop is the only authoritative runtime. Mobile is a remote client through the
typed backend facade and `AutoRemoteTransport`; it does not run local Agents,
Git, PTY, or workspace filesystem services.

The TUI is a client in the same sense as mobile: it consumes the
`BackendFacade` domain traits and never reaches past the runtime. It is the only
client that can also be the *authority seat* — when it holds the home lock it
hosts the runtime in-process — so `cargo test -p vibex-tui` covers the seat
decision as well as the interface.

## Capability Boundaries

| Capability | Native desktop | Native mobile |
| --- | --- | --- |
| Agent sessions and timeline | Owned by `DesktopRuntime` and rendered locally | GUI projection and typed mutations; timeline authority remains on desktop |
| Files, Git, and providers | Local services | Remote projection and capability-gated actions |
| Terminal | Native PTY plus shared terminal UI | Remote terminal data when a session exposes it; the Agent session page remains GUI-first |
| Credentials | OS/native desktop storage | App-sandbox credential bundle with restrictive file permissions |
| Pairing and routes | Publishes Direct/Tailnet/Relay offers | Claims one-time offers and selects validated Direct/Tailnet/Relay routes |

## Validation Commands

```bash
pnpm check:licenses
pnpm check:mobile-native
pnpm release:build-smoke
pnpm smoke:relay:local
```

Physical and release-host validation is deliberately separate from the default
developer loop. Run it only when the requested SDK, device, and signing team
are available.
