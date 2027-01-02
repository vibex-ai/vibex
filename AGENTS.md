# Vibex Project Instructions

Vibex is a Rust-first, local-first AI coding workbench (`0.2.3`, AGPL-3.0-or-later).
A GPUI desktop app, a native mobile client, and a terminal client share one design system and render the same authoritative runtime.

## 1. Repository Layout

| Surface / Service | Source | Stack |
| --- | --- | --- |
| Native desktop | `apps/desktop` | Rust + GPUI (`gpui-fast`, `gpui-component`) |
| Native mobile | `apps/mobile` | Rust on Native Shell (`nsh`): UIKit / Android views over `crates/vibex-mobile-ui` |
| Terminal | `apps/tui` | Rust (`ratatui` character grid in `crates/vibex-tui`) |
| Headless server | `apps/server` | Rust (`vibex-server`, runs `DesktopRuntime` headlessly) |
| Relay transport | `apps/relay-server` | Rust (E2EE room bridge & push relay; transport only) |

- `crates/`: 46 Rust workspace crates covering core DTOs (`core`), shared models (`desktop-model`), runtime authority (`desktop-runtime`), agents/ACP (`agent`, `agent-acp`, `agent-claude`, `agent-codex`), providers & gateway (`config-switch`, `model-catalog`, `model-gateway`), persistence & workbench (`db`, `fs`, `git`, `forge`, `workspace-snapshot`, `terminal`, `content`, `backup`, `diagnostics`), remote/operator (`remote`, `relay`, `vibex-remote-client`, `operator`), capabilities (`browser`, `computer`, `phone`, `bot`, `im-channel`, `app-update`), and shared UI/client libraries (`vibex-backend`, `vibex-ui`, `vibex-nsh-ui`, `vibex-management-ui`, `vibex-settings-ui`, `vibex-usage-ui`, `vibex-topbar-ui`, `vibex-bot-ui`, `vibex-forge-ui`, `vibex-mobile-ui`, `vibex-mobile-pairing`, `vibex-tui`, `vibex-terminal-ui`, `vibex-brands`, `vibex-locale`, `gpui-tokio`, `installer-env`).
- `scripts/`: Node.js build, quality gate, release, and license tooling.
- `docs/`: Architecture authorities, subsystem engineering specs, operations runbooks, and parity/protocol docs.
- The pnpm workspace covers `apps/*` only; there is no top-level `packages/`.

Toolchain: Rust `1.100.0` (pinned by `rust-toolchain.toml`), edition 2024, Node.js 22, pnpm `11.3.0` (pinned by `package.json`).

## 2. Architectural Invariants

Read [docs/architecture/baseline.md](docs/architecture/baseline.md) before changes spanning desktop, mobile, TUI, server, or remote transport:

- `apps/desktop` is the source of visual, interaction, and information-architecture truth. Native mobile derives Agent session semantics from it while using a Zedra-aligned compact native treatment.
- `DesktopRuntime` (hosted by `apps/desktop` or headless `apps/server`) is the only authoritative state owner; mobile and TUI are clients.
- Shared UI contracts, projections, and tokens live in `crates/vibex-ui` (`default-features = false` for non-GPUI clients); the desktop app is not compiled as the mobile app.
- Relay (`apps/relay-server`) is encrypted transport only — never a second database or state authority.
- There is no WebUI/PWA product. `apps/mobile` is the native mobile client, and neither desktop nor relay hosts mobile web assets.

## 3. Documentation & Specs Map

Read the relevant spec before changing a subsystem:

- [docs/architecture/baseline.md](docs/architecture/baseline.md) — product boundaries, state ownership, client/runtime contracts
- [docs/architecture/acp-runtime.md](docs/architecture/acp-runtime.md) — ACP adapter runtime, process strategies, daemon lifecycle
- [docs/architecture/workspace-map.md](docs/architecture/workspace-map.md) — full 5-app / 39-crate map & domain reference index
- [docs/architecture/ui-boundary.md](docs/architecture/ui-boundary.md) — desktop / native mobile UI sharing boundary
- [docs/architecture/model-routing.md](docs/architecture/model-routing.md) — operator overview of Model Gateway & model-level route groups
- [docs/tui/README.md](docs/tui/README.md) & [docs/tui/architecture.md](docs/tui/architecture.md) — TUI UX contract & architecture invariants
- [docs/specs/README.md](docs/specs/README.md) — complete index of engineering specs under `docs/specs/runtime/` and `docs/specs/surfaces/`

Project-scoped skills (such as `gpui-kit` and `gpui-kit-design-guides`) live under `.agents/skills/` (symlinked into `.claude/skills/`). Read them before designing or changing GPUI screens and components.

## 4. Local-Only Private Research (`docs/research/`)

`docs/research/` is gitignored (`/.gitignore`) and reserved for local-only raw research notes, third-party comparisons, and unreleased design drafts.

- **Never force-stage (`git add -f`) anything under `docs/research/`.**
- **Never run `git clean -fdx` / `git clean -fdX` without checking `docs/research/` first** — ignored local files have no backup in this repository.
- When promoting a conclusion from local research into `docs/specs/` or `docs/architecture/`, rewrite it as a clean, shareable engineering contract with no local absolute paths or third-party source excerpts.

## 5. Development & Verification Commands

Run everything from the repository root:

```bash
pnpm install --frozen-lockfile

pnpm dev:desktop            # cargo run -p vibex-desktop --locked
pnpm check:desktop-ui       # sub-second WCAG theme contrast + desktop UI static guard
pnpm check:mobile-native    # native mobile crate and project contract

pnpm check:affected         # fast fmt + clippy + nextest/test on git-changed crates & dependents (--direct-only for inner loop)
pnpm check:rust             # full Rust fmt, clippy, and workspace checks (uses cargo-nextest when installed)
pnpm check:frontend         # per-package typecheck, eslint, and desktop UI static guard
pnpm check:licenses         # license policy and third-party notices
pnpm lint
```

`apps/` holds no TypeScript since the legacy web/Capacitor host was removed, so `pnpm lint` usually matches nothing; it stays wired up to prevent web code from being reintroduced under `apps/`.

`pnpm check` chains the full quality gates (Rust fmt/clippy/tests, frontend checks, licenses) — during iteration, prefer `pnpm check:affected` (or `pnpm check:affected --direct-only` / targeted `cargo nextest run -p <crate> --locked`) covering the crates you touched.

### Desktop UI Verification & Hygiene

When changing `apps/desktop`, `crates/vibex-ui`, or `crates/vibex-*-ui`:

- **Prevent GPUI entity re-entrancy panics** (see [docs/specs/surfaces/desktop-components.md](docs/specs/surfaces/desktop-components.md#entity-update-reentrancy) and [docs/specs/surfaces/desktop-state.md](docs/specs/surfaces/desktop-state.md#gpui-parent--child-entity-updates)):
  - Never synchronously `update`, `read`, or `read_with` an entity (especially `VibexWorkbench`) that is already leased on the current call stack — including reverse reads from child updates, component delegates (`TableDelegate`), or sibling callbacks. Note that `WeakEntity::read_with(..).ok()` / `WeakEntity::update(..).ok()` does **not** catch a lease panic. Pass owned snapshots into child updates, or break cross-entity cycles with `cx.defer`.
  - Never synchronously call `window.activate_window()` or `window.remove_window()` on another window while an entity (such as `VibexWorkbench`) is leased: activating a window or dropping `Box<Window>` during removal can synchronously fire `observe_window_activation` / `on_window_closed` and double-lease the entity. Always clear/take stored window handles first and use `crate::gpui_ext::defer_window_activation` / `crate::gpui_ext::defer_window_removal` (or `cx.defer` with stale-handle recovery / closing guards), and cover new window lifecycle paths with behavioral GPUI tests.
- **Run `pnpm check:desktop-ui` before finishing**: validates all 36 built-in themes against the WCAG 2.x contrast matrix (`>= 4.5:1` text, `>= 3.0:1` status/destructive) and rejects `IconName::Delete` (use `icons/vibex/trash-2.svg`), trailing ellipses (`…` / `...`) on command/menu labels, unapproved raw `rgb`/`rgba`/`hsla` literals, unapproved direct `.activate_window()`/`.remove_window()` calls, and any new `app_source()` source-string assertions (write behavioral GPUI tests instead).
- **Replay edge UI states offline with `VIBEX_FAKE_AGENT=1`**: auto-registers `Fake Agent (Dev)` (`vibex-desktop --fake-acp-agent`) with deterministic slash scenarios (`/help`, `/basic`, `/stream`, `/reasoning`, `/tools`, `/approval`, `/elicitation`, `/plan`, `/error`, plus optional `delay=<ms>`).
- **Verify Light/Dark & responsive layouts non-intrusively with `VIBEX_UI_DRIVER`**: run an isolated instance (`VIBEX_HOME="$HOME/tmp/vibex-ui-check"`) driven over `stdin` or a script file (`appearance light|dark|system`, `theme <id>`, `mode project|bot`, `onboarding close`, `settings open|close`, `resize <W>x<H>`, `inspector`, `wait <ms>`, `screenshot <path.png>`, `quit`):

```bash
VIBEX_HOME="$HOME/tmp/vibex-ui-check" VIBEX_FAKE_AGENT=1 \
  VIBEX_UI_DRIVER=stdin VIBEX_UI_DRIVER_SIZE=1280x820 \
  cargo run -p vibex-desktop --features driver --locked
```

`smoke:*` targets exercise real subsystems (`smoke:db`, `smoke:git`, `smoke:pty`, `smoke:codex`, `smoke:claude`, `smoke:agents`, `smoke:browser`, `smoke:computer`, `smoke:backup`, `smoke:relay:local`); `e2e:regression` and `package:*` cover regression harnesses and packaging.

### Release Notes

A release publishes one page with three parts: bilingual notes (English first, then Chinese), an English Downloads table built from published assets, and English contributor credits followed by the comparison link.

```bash
node scripts/release-notes.mjs --version <version> --context target/release-notes/context.md
node scripts/release-notes.mjs --version <version> --scaffold
node scripts/release-notes.mjs --version <version> --check

node scripts/release-body.mjs --version <version> \
  --notes docs/operations/release-notes-v<version>.md --output <file>
```

See [docs/operations/release.md](docs/operations/release.md#release-page) and `.agents/commands/release-notes.md`.
