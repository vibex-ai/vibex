# Post-Update What's New & Feature Notification Surface

> **Status**: Proposal (4-phase rollout)
> **Scope**: `crates/vibex-ui`, `crates/desktop-model`, `crates/vibex-settings-ui`, `apps/desktop`, `crates/vibex-mobile-ui`, `apps/mobile`, `scripts/release-notes.mjs`, `scripts/check-release.mjs`
> **Related contracts**:
> - [Architecture Baseline](../../architecture/baseline.md)
> - [UI Architecture Boundary](../../architecture/ui-boundary.md)
> - [Desktop Application Updates](../runtime/app-update.md)
> - [Desktop Surfaces](desktop-surfaces.md)
> - [Mobile Native](mobile-native.md)

This specification defines Vibex's client-side post-update notification system ("What's New"): a bundled, localized, surface-aware summary and feature-tip presentation triggered once on first launch after a client upgrades, backed by a shared platform-neutral engine in `crates/vibex-ui` and native presentations on Desktop (`nsh` modal dialog + GPUI floating sidebar card) and Mobile (`nsh`).

---

## 1. Goals & Non-Goals

### Goals

1. **Immediate, offline-capable first-launch discovery**: Show concise, user-facing highlights and actionable tips immediately when a user opens an upgraded Desktop or Mobile client — without waiting for background update checks or requiring GitHub network access.
2. **Surface-aware relevance**: Author one structured summary per release while filtering entries to the running surface (`desktop`, `mobile`, `tui`), so desktop-only polish never clutters phone screens and mobile-only updates never clutter desktop dialogs.
3. **Proportional interruption**: Match visual weight to release significance — focused modal (`Dialog` on Desktop, `Bottom Sheet` on Mobile) for notable releases, non-blocking subtle indicator for bug-fix patches, and complete silence for internal/packaging builds or Nightly builds.
4. **Zero noise on fresh installs and edge cases**: Never show update notes to first-time installers, never dump historical versions on users upgrading from pre-feature releases, never re-show already-acknowledged versions after a downgrade/re-upgrade, and never stack over higher-priority startup overlays.
5. **Actionable follow-through**: Allow entries to carry typed in-app navigation CTAs (opening Appearance settings, Plugins, Bot Link, Pairing, or full release notes) and allow Mobile to surface a gentle compatibility hint when the connected host runtime is older than a newly shipped capability requires.
6. **Single release workflow**: Integrate authoring and validation directly into `scripts/release-notes.mjs` and `pnpm check:release` alongside `docs/operations/release-notes-v<version>.md`.

### Non-Goals

- **Not a remote push or marketing banner server**: Vibex remains local-first and zero-server for product announcements. No telemetry endpoint or remote notice service is introduced.
- **Not a replacement for full release notes**: `docs/operations/release-notes-v<version>.md` (published as `vibex-release-notes.md`) remains the complete changelog rendered on GitHub Releases and in Desktop `Settings → About`.
- **Not part of updater trust**: What's New metadata is strictly informational UI content and never participates in Ed25519 manifest verification or update installation decisions.
- **No cross-device read synchronization**: Desktop and Mobile update on independent schedules and may run disconnected; each client owns its own local read watermark.

---

## 2. Architecture & Ownership Boundaries

Per [Architecture Baseline](../../architecture/baseline.md) and [UI Architecture Boundary](../../architecture/ui-boundary.md):

```text
crates/vibex-ui (default-features = false)
  ├── whats-new/<version>.json       # Authoritative bundled highlight catalog
  ├── build.rs                       # Validates & embeds retained versions at compile time
  └── src/whats_new.rs               # Schema, SemVer range filter, trigger state machine, locale fallback
        │
        ├──> crates/desktop-model    # Persisted WhatsNewUiState inside DesktopUiStateV1
        ├──> crates/vibex-settings-ui# About snapshot & SettingsCommand extensions
        ├──> apps/desktop            # Overlay arbitration, NSH modal dialog, GPUI sidebar subtle card, CTA router, UI driver
        │
        ├──> crates/vibex-mobile-ui  # Native Bottom Sheet, subtle banner, About entry, host-version hint
        ├──> apps/mobile             # StoredSettings fields, fresh-install detection, host version read, back-key wiring
        │
        └──> crates/vibex-tui        # Future consumer (reuses crates/vibex-ui::whats_new with zero extra deps)
```

### Invariants

1. **Client-local state only**: `DesktopRuntime`, SQLite, Remote Protocol v2, `SidebarOrganizationState`, and `apps/relay-server` do not store, transmit, or arbitrate What's New state.
2. **Framework-neutral core**: `crates/vibex-ui/src/whats_new.rs` compiles under `default-features = false` with zero GPUI, `nsh`, filesystem, or network dependencies (adds `semver.workspace = true` to `crates/vibex-ui/Cargo.toml`).
3. **No remote protocol additions**: Mobile reads the connected host's version from `RemoteServerInfoV2::desktop_version` already negotiated during handshake (`WebRemoteBackend::transport().server_info()`).

---

## 3. Content Catalog & Schema

### 3.1 File Layout & Compile-Time Embedding

Each non-nightly release adds one structured JSON file under:

```text
crates/vibex-ui/whats-new/<version>.json
```

Optional offline preview media (PNG, JPEG, WebP, SVG, or animated GIF / WebP, capped at 4 MiB per file) may live alongside it under:

```text
crates/vibex-ui/whats-new/media/<version>/<asset>
```

For example: `crates/vibex-ui/whats-new/0.2.2.json` and `crates/vibex-ui/whats-new/media/0.2.2/demo.gif`.

A `crates/vibex-ui/build.rs` script scans `whats-new/*.json` and `whats-new/media/**/*`, validates JSON syntax and filename/version parity at compile time, sorts entries in descending SemVer order, retains the newest **15** releases to keep binary size bounded, and emits a generated Rust module (`BUNDLED_WHATS_NEW_FILES` and `BUNDLED_WHATS_NEW_MEDIA`) included by `crates/vibex-ui/src/whats_new.rs`.

Each `WhatsNewItem` may optionally include a `detail: { blocks: [...] }` payload mixing ordered `text` (localized Markdown) and `image` (static PNG/JPEG/WebP/SVG or animated GIF/WebP via `media/...`, `https://...`, or `data:image/...`, with optional `darkSrc`, `zhSrc`, `zhDarkSrc`, `animated`, `alt`, `caption`, and `aspectRatio`) blocks rendered on demand when a user clicks to expand the card. Chinese locales (`zh-CN` / `zh-TW`) resolve `zhDarkSrc` / `zhSrc`, while English and other locales resolve `darkSrc` / `src`.

### 3.2 JSON Format

```json
{
  "schema": 1,
  "version": "0.2.2",
  "presentation": "modal",
  "items": [
    {
      "id": "bot-link",
      "kind": "highlight",
      "surfaces": ["desktop", "mobile"],
      "title": {
        "en": "Bot Link across devices",
        "zh-CN": "Bot Link 跨设备互联",
        "zh-TW": "Bot Link 跨裝置互聯"
      },
      "summary": {
        "en": "Connect Bots over LAN, Tailnet, or Relay with 4 plain-language permission presets.",
        "zh-CN": "通过局域网、Tailnet 或 Relay 连接不同设备的 Bot，内置 4 档权限预设守住本机安全。",
        "zh-TW": "透過區域網路、Tailnet 或 Relay 連接不同裝置的 Bot，內建 4 檔權限預設守住本機安全。"
      },
      "action": {
        "kind": "open_bot_link",
        "label": {
          "en": "Try Bot Link",
          "zh-CN": "去体验",
          "zh-TW": "去體驗"
        }
      },
      "requiresHostMinVersion": "0.2.2"
    },
    {
      "id": "sidebar-frosted-glass",
      "kind": "tip",
      "surfaces": ["desktop"],
      "title": {
        "en": "Sidebar frosted glass is now on by default",
        "zh-CN": "侧边栏磨砂玻璃已默认开启",
        "zh-TW": "側邊欄毛玻璃已預設開啟"
      },
      "summary": {
        "en": "Adjust opacity, wallpaper blur, or switch back to a solid sidebar anytime in Appearance.",
        "zh-CN": "可随时在「设置 → 外观」微调透明度与壁纸模糊度，或一键切回纯色背景。",
        "zh-TW": "可隨時在「設定 → 外觀」微調透明度與桌布模糊度，或一鍵切回純色背景。"
      },
      "action": {
        "kind": "open_settings_section",
        "section": "appearance",
        "label": {
          "en": "Appearance",
          "zh-CN": "去调整",
          "zh-TW": "去調整"
        }
      }
    }
  ]
}
```

### 3.3 Rust Types (`crates/vibex-ui/src/whats_new.rs`)

```rust
pub const WHATS_NEW_SCHEMA_VERSION: u32 = 1;
pub const MAX_ITEMS_PER_RELEASE: usize = 5;
pub const DEFAULT_EXPANDED_RELEASES: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WhatsNewSurface {
    Desktop,
    Mobile,
    Tui,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WhatsNewPresentation {
    Silent = 0,
    Subtle = 1,
    Modal = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WhatsNewItemKind {
    Highlight,
    Tip,
    Fix,
    Breaking,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WhatsNewSettingsTarget {
    General,
    Appearance,
    Layout,
    Workbench,
    Session,
    Speech,
    Notifications,
    About,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WhatsNewActionKind {
    OpenSettingsSection { section: WhatsNewSettingsTarget },
    OpenPlugins,
    OpenBotLink,
    OpenPairing,
    OpenReleaseNotes,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalizedText {
    pub en: String,
    #[serde(rename = "zh-CN", default)]
    pub zh_cn: Option<String>,
    #[serde(rename = "zh-TW", default)]
    pub zh_tw: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WhatsNewAction {
    #[serde(flatten)]
    pub kind: WhatsNewActionKind,
    pub label: LocalizedText,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WhatsNewItem {
    pub id: String,
    pub kind: WhatsNewItemKind,
    pub surfaces: Vec<WhatsNewSurface>,
    pub title: LocalizedText,
    pub summary: LocalizedText,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<WhatsNewAction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requires_host_min_version: Option<String>,
    /// Optional feature flag key; if the client reports this feature as already
    /// active/configured, this tip item is omitted during automatic launch display.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip_if_feature_active: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WhatsNewEntry {
    pub schema: u32,
    pub version: String,
    pub presentation: WhatsNewPresentation,
    pub items: Vec<WhatsNewItem>,
}
```

### 3.4 Authoring & Copy Constraints

- **Maximum items**: `0..=5` items per release (`items: []` forces effective presentation to `Silent`).
- **Locale coverage**: `en` and `zh-CN` are required; `zh-TW` is recommended and falls back cleanly via `LocalizedText::resolve(locale)`:
  - `zh-TW` / `zh-Hant` → `zh_tw` → `zh_cn` → `en`
  - `zh-CN` / `zh` → `zh_cn` → `en`
  - all other locales → `en`
- **Length bounds** (checked by `scripts/release-notes.mjs --check` and unit tests):
  - `title`: `en` ≤ 70 chars; `zh-CN` / `zh-TW` ≤ 40 chars.
  - `summary`: `en` ≤ 160 chars; `zh-CN` / `zh-TW` ≤ 85 chars.
  - `action.label`: `en` ≤ 24 chars; `zh-CN` / `zh-TW` ≤ 10 chars; **no trailing ellipses (`…` or `...`)**.
- **ID uniqueness**: `item.id` is lowercase kebab-case and unique within a release.
- **No external raw URLs in actions**: actions are restricted to the closed `WhatsNewActionKind` enum; opening GitHub release notes resolves via the release's official repository URL derived from the channel/version.

---

## 4. Trigger State Machine & Edge-Case Rules

### 4.1 Pure Decision API

All launch-time decision logic lives in one pure function in `crates/vibex-ui/src/whats_new.rs`:

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseBuildKind {
    Stable,
    Rc,
    Preview,
    Nightly,
    Development,
}

#[derive(Debug, Clone)]
pub struct LaunchWhatsNewInput<'a> {
    pub surface: WhatsNewSurface,
    pub current_version: &'a str,
    pub build_kind: ReleaseBuildKind,
    pub show_after_update: bool,
    pub is_fresh_install: bool,
    pub last_seen_version: Option<&'a str>,
    pub dismissed_tip_ids: &'a BTreeSet<String>,
    pub active_features: &'a BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchWhatsNewDecision {
    /// Do not display anything on launch. If `silent_mark_seen` is `Some(v)`,
    /// persist `advance_seen_version(last_seen, v)` immediately so future
    /// upgrades have an accurate starting point.
    Silent {
        silent_mark_seen: Option<String>,
    },
    /// Show the non-blocking subtle indicator (Desktop sidebar card / Mobile banner).
    ShowSubtle {
        entries: Vec<WhatsNewEntry>,
        since_version: Option<String>,
    },
    /// Show the focused modal (Desktop Dialog / Mobile Bottom Sheet).
    ShowModal {
        entries: Vec<WhatsNewEntry>,
        since_version: Option<String>,
    },
}
```

### 4.2 Deterministic Transition Matrix

| Scenario | Condition | Decision | Watermark Mutation |
| --- | --- | --- | --- |
| Unparseable / dev build | `Version::parse(current)` fails or `Development` | `Silent { None }` | None (never corrupts stored version) |
| Nightly build | `build_kind == Nightly` (i.e. `-nightly.` prerelease) | `Silent { None }` | **Unchanged** — trying Nightly and returning to Stable still presents the next Stable release cleanly |
| Fresh install | `is_fresh_install == true` | `Silent { Some(current) }` | Stamp `current` silently (on Desktop: when onboarding finishes/skips; on Mobile: on initial boot) |
| Preference disabled | `show_after_update == false` | `Silent { Some(current) }` | Advance watermark silently so re-enabling later does not replay old versions |
| Same or older version | `last_seen >= current` | `Silent { None }` | None (monotonic — never regresses on downgrade) |
| Legacy upgrade (pre-feature user) | `is_fresh_install == false && last_seen == None` | Filter **only** `entry.version == current` for `surface` | On explicit dismiss: stamp `current`; if 0 matching items → `Silent { Some(current) }` |
| Single or multi-version upgrade | `last_seen < current` | Collect all entries in `(last_seen, current]` newest-first, filtered by `surface`, excluding `dismissed_tip_ids` & `skip_if_feature_active` | On explicit dismiss: `advance_seen_version(last_seen, current)`; if 0 matching items → `Silent { Some(current) }` |
| Presentation resolution | Multiple entries collected | Take `max(entry.presentation)` across non-empty entries (`Modal > Subtle > Silent`) | Same as above |

### 4.3 Monotonic Watermark Helper

```rust
pub fn advance_seen_version(existing: Option<&str>, current: &str) -> String {
    match (
        existing.and_then(|v| Version::parse(v.trim()).ok()),
        Version::parse(current.trim()).ok(),
    ) {
        (Some(prev), Some(curr)) if prev > curr => prev.to_string(),
        _ => current.trim().to_string(),
    }
}
```

### 4.4 Manual Re-Entry Helper

`entries_up_to(surface, current_version)` returns all non-empty entries for `surface` with `entry.version <= current_version` (newest-first), **ignoring** `dismissed_tip_ids` and `skip_if_feature_active`, so manually opening "What's New" from `Settings → About` always presents a predictable, complete summary history.

### 4.5 Explicit Acknowledge Semantics

The persisted `last_seen_version` is written when:
- A `Silent { silent_mark_seen: Some(v) }` decision is evaluated (one-shot idempotent write); or
- The user explicitly closes the `Modal` (`Got it`, `×`, `Escape`, backdrop tap, swipe-down, hardware back); or
- The user activates any in-app CTA button inside the `Modal`; or
- The user clicks `×` to dismiss the `Subtle` card/banner.

Simply mounting the dialog does **not** advance the watermark: if the app crashes or quits before the user acknowledges it, the notice remains available on the next launch.

---

## 5. Persistence Contracts

### 5.1 Desktop (`crates/desktop-model/src/ui_state.rs`)

Add a dedicated `WhatsNewUiState` sub-struct to `DesktopUiStateV1` with `#[serde(default)]` so existing `desktop-ui-state.json` files decode cleanly with zero schema version bump:

```rust
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WhatsNewUiState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_version: Option<String>,
    #[serde(default = "default_show_whats_new_after_update")]
    pub show_after_update: bool,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub dismissed_tip_ids: BTreeSet<String>,
}
```

- Bounded normalization in `DesktopUiStateV1::normalize()`:
  - `last_seen_version` bounded to 80 chars;
  - `dismissed_tip_ids` capped at 128 entries (each ≤ 80 chars).
- **Fresh-install vs legacy-upgrade detection on Desktop**:
  - `UiStateStore::load_read_only()` exposes `loaded_from_disk: bool` (whether `desktop-ui-state.json` existed prior to this boot).
  - `is_fresh_install = !loaded_from_disk || ui_state.onboarding.should_show_on_launch()`.
  - When first-run onboarding finishes or is dismissed (`dismiss_onboarding` / `complete_onboarding`), Desktop silently sets `ui_state.whats_new.last_seen_version = Some(advance_seen_version(..., current_version))`.
  - When an existing user upgrades from a pre-feature version (`loaded_from_disk == true`, onboarding already completed/auto-skipped, `last_seen_version == None`), `is_fresh_install` is `false` and the state machine shows only `current_version`.

### 5.2 Mobile (`apps/mobile/src/settings.rs`)

Extend `StoredSettings` (key `vibex.mobile.settings.v1`) with backward-compatible defaults:

```rust
#[serde(default)]
whats_new_seen_version: Option<String>,
#[serde(default = "default_true")]
show_whats_new_after_update: bool,
#[serde(default)]
whats_new_dismissed_tips: Vec<String>,
```

Expose corresponding signals on `SettingsState`:
- `show_whats_new_after_update: Signal<bool>`
- `whats_new_seen_version: Signal<Option<String>>`
- helper methods `acknowledge_whats_new(&self, version: &str)` and `set_show_whats_new_after_update(&self, enabled: bool)`.

- **Fresh-install vs legacy-upgrade detection on Mobile**:
  - At startup in `apps/mobile/src/lib.rs`, before creating defaults:
    - `had_settings = Storage::get_item(SETTINGS_KEY).is_some()`
    - `had_legacy_import = imported_from_legacy_gpui_client` (already computed in `SettingsState::new`)
    - `had_credentials = !pairing.saved_hosts().is_empty()`
  - `is_fresh_install = !had_settings && !had_legacy_import && !had_credentials`.
  - Fresh installs stamp `whats_new_seen_version = Some(current_version)` silently and proceed directly to the Pairing screen without interruption.

---

## 6. Desktop Surface Specification (NSH Modal + GPUI Sidebar Card + Settings)

### 6.1 Startup Overlay Priority Arbitration

Desktop strictly avoids stacked overlays. The effective startup priority order is:

1. `StartupLoading` (full-screen cover while runtime initializes)
2. `RuntimeStatus::Failed` / `HomeLocked` / `Yielded` (blocking recovery states)
3. Plugin Safe Mode recovery prompt (if a plugin crashed the prior launch)
4. First-run `Onboarding` takeover (`apps/desktop/src/onboarding.rs`)
5. **What's New** (`Modal` or `Subtle`), suppressed if `VIBEX_FOUNDATION_OPEN_SETTINGS` opened Settings at startup or if a modal dialog is already open

When `onboarding` is open on launch, What's New is not evaluated as a popup; once onboarding completes/skips, the watermark is stamped silently.

### 6.2 Presentation A: Centered NSH Modal Dialog (`apps/desktop/src/whats_new_nsh.rs` + `whats_new_dialog.rs`)

- **Rendering Architecture**:
  - The centered modal dialog is rendered entirely by **Native Shell (`nsh` + `vibex-nsh-ui`)** via `WhatsNewNshRoot`, mounted through `crate::nsh_host::mount_nsh_view` and managed lazily by `NshSurfaceHost` inside `WhatsNewDesktopState` (created on open, live-synced on theme/font/zoom/locale/viewport change, and stopped & dropped immediately on dismiss).
  - Resolves opaque authored palette colors (`build_whats_new_modal_palette`) so the floating modal remains crisp even when wallpaper translucency is active behind the workbench.
- **Geometry & Layout**:
  - Width: `580px` max (clamped to `viewport_width - 32px` on compact windows, min `340px`).
  - Height: content-fitted scrollable body up to `min(78% viewport height - 152px, 520px)` via native NSH `scroll()`.
  - Semantic tokens only (`NshTheme` three-tier tonal hierarchy + `1px` hairlines) — zero raw `rgb`/`rgba`/`hsla` literals.
- **Anatomy & Interactive Rich Details**:
  - **Hero Header**: Tinted top header wash + sculpted `40px` sparkles emblem (`icons::sparkles()`) + title (`What's new in Vibex` / `Vibex 更新亮点`) + monospace version pill (`v0.2.2`) + subtitle + close icon button (`×`).
  - **Body**:
    - Grouped by version when `entries.len() > 1`, showing the newest `DEFAULT_EXPANDED_RELEASES` (2) versions expanded with older releases collapsible under `Show earlier updates (N)`.
    - Each item renders in an elevated tonal card (`rounded(12px)`) with kind badge (`New` / `Tip` / `Fix` / `Change`), bold title, readable summary, optional right-aligned compact outline CTA button (isolated press handling so clicking CTA does not toggle expansion), and expand chevron when `item.detail` is configured.
    - Clicking an expandable card reveals its rich detail drawer with smooth NSH entrance motion (`page_enter_motion_spec`), rendering ordered `text` blocks (localized Markdown with clickable links) and `image` blocks (static PNG/JPEG/WebP/SVG and animated GIF/WebP with `GIF` pill badge, loading/offline fallback states, theme-aware `darkSrc`, and optional caption).
    - Clicking any expanded image or GIF opens an integrated in-modal **Media Lightbox** (`overlay()`) for zoomed inspection (`Escape` or click outside closes the lightbox first without dismissing the What's New dialog).
  - **Footer**:
    - Left: ghost button `Full release notes` / `完整发布说明` (navigates to `Settings → About` release notes section, or opens the official release URL if offline notes are absent).
    - Right: primary button `Got it` / `知道了`.
- **Keyboard, Focus & Animation**:
  - Smooth native NSH entrance motion (`modal_scrim_motion_spec` + `modal_card_motion_spec`), honoring `reduced_motion`.
  - `Escape` closes the media lightbox first if open; otherwise dismisses the dialog, stops the NSH host, advances the watermark (for non-preview sessions), and returns focus to the workbench.

### 6.3 Presentation B: Floating Subtle Sidebar Card (GPUI, Patch Releases)

- Rendered as a **floating overlay card pinned to the bottom of the left sidebar column, hovering above the sidebar surface/footer** (visible only when `decision == ShowSubtle` and not dismissed).
- Positioned absolutely over the bottom inset of the left sidebar with subtle border elevation and backdrop separation so it never shifts sidebar tree layout or jumps scroll position, and clears cleanly once dismissed.
- Layout: compact bordered floating card (`rounded-md`, subtle accent tint and soft elevation) displaying:
  - Line 1: status dot + `Updated to v0.2.2` / `已更新到 v0.2.2`
  - Line 2: muted `See what changed` / `查看更新内容`
  - Top-right `×` close button (stops click propagation, dismisses card, and advances watermark).
- Clicking the card body opens the centered NSH What's New dialog (`WhatsNewNshRoot`) for the pending range and clears the floating card.
- In collapsed/rail-only sidebar widths, degrades to a floating compact dot-badged icon button pinned at the bottom of the rail with tooltip `Updated to v0.2.2` that opens the dialog on click.

### 6.4 Typed Action Routing (`apps/desktop`)

Activating an item CTA inside `WhatsNewNshRoot` closes the dialog, advances the watermark, and dispatches:

| `WhatsNewActionKind` | Desktop Behavior |
| --- | --- |
| `OpenSettingsSection { section }` | Opens Settings dialog focused on the matching `SettingsSection` |
| `OpenPlugins` | Opens Config Center → `Plugins` tab |
| `OpenBotLink` | Switches to Bot mode and opens Bot Link pairing dialog |
| `OpenPairing` | Opens Remote Access / Mobile Pairing dialog |
| `OpenReleaseNotes` | Opens Settings → `About` scrolled to release notes (fallback: opens official GitHub Release URL) |

### 6.5 Settings Integration (`crates/vibex-settings-ui`)

- **`AboutSettingsSnapshot`** (`crates/vibex-settings-ui/src/bridge.rs`):
  - `pub has_whats_new_entries: bool`
  - `pub show_whats_new_after_update: bool`
- **`SettingsCommand`** (`crates/vibex-settings-ui/src/bridge.rs`):
  - `OpenWhatsNew`
  - `SetShowWhatsNewAfterUpdate(bool)`
- **About page (`crates/vibex-settings-ui/src/sections_system.rs`)**:
  - Beside the existing update card / release notes block, add a quiet outline button `View highlights` / `查看更新亮点` (sends `SettingsCommand::OpenWhatsNew`) when `has_whats_new_entries` is true.
  - Under the Updates preference rows (next to `Show update prompts`), add toggle `Show what's new after updates` / `更新后显示新功能提示` (sends `SettingsCommand::SetShowWhatsNewAfterUpdate`).

### 6.6 Deterministic Preview & UI Driver Support

- **Environment override**: `VIBEX_FORCE_WHATS_NEW` accepts `1` / `modal` / `subtle` / `multi`:
  - Forces immediate launch display for local QA and screenshot capture.
  - Operates in **preview mode** — never mutates `ui_state.whats_new.last_seen_version`.
- **UI Driver (`apps/desktop/src/app/ui_driver.rs`)**:
  - Add `DriverCommand::WhatsNew { action: WhatsNewDriverAction }` supporting:
    - `whats-new open` (opens modal in preview mode)
    - `whats-new subtle` (shows sidebar subtle card in preview mode)
    - `whats-new close` (closes modal/subtle preview)
  - Enables offline Light/Dark + narrow/wide automated screenshot verification via `VIBEX_UI_DRIVER`.

---

## 7. Mobile Surface Specification (`apps/mobile` + `crates/vibex-mobile-ui`)

### 7.1 Startup Sequencing & Non-Interference

- Mobile never displays What's New during initial unpaired `Pairing` setup, while `Connecting`, or on top of an active permission approval / elicitation sheet.
- When an already-paired user upgrades and reaches the paired workspace (or resumes with a saved host), Mobile evaluates `evaluate_launch_whats_new(...)`:
  - `ShowModal`: schedules presentation after a short `400ms` settle delay (cancelled if the user opens Settings, a composer keyboard, or an approval sheet first, and retried cleanly once those close).
  - `ShowSubtle`: mounts the compact dismissible top/drawer banner immediately without modal interception.
- Hardware back button (Android) and `Escape` key (iPadOS / Android external keyboard) in `apps/mobile/src/lib.rs` check `whats_new_open` ahead of enclosing pages and dismiss the sheet cleanly.

### 7.2 Presentation A: Native Bottom Sheet (`crates/vibex-mobile-ui/src/ui/whats_new_sheet.rs`)

Built strictly on existing `nsh` primitives (`ui::sheet::bottom_sheet`, `sheet_header`, `sheet_body`, `sheet_card`) and shared theme tokens (`crates/vibex-mobile-ui/src/theme.rs`):

- **Geometry**:
  - Grabber bar (`44 × 5 pt`), `RADIUS_SHEET` (`22 pt`) top corners, scrim opacity `0.55`, swipe-to-dismiss enabled.
  - Phone: full width minus safe-area insets.
  - Tablet / Foldable (`Expanded` layout): automatically constrained and centered via `layout::sheet_horizontal_inset`.
- **Anatomy**:
  - **Header**: `sheet_header` with `What's New` / `Vibex 新功能` + compact version pill (`v0.2.2`) + `32×32` circular close button (`hit_slop(6.0)`).
  - **Scrollable body**:
    - Only items matching `WhatsNewSurface::Mobile`.
    - Multi-version folding identical to Desktop (`DEFAULT_EXPANDED_RELEASES = 2`).
    - Each item in a `sheet_card()` (`RADIUS_CARD = 10 pt`) with kind pill, bold title (`font_detail()`), concise summary (`font_micro()`), optional inline action row (for mobile-supported actions such as `OpenSettingsSection`, `OpenBotLink`, `OpenPairing`).
    - **Host version compatibility hint** (when `item.requires_host_min_version` is set):
      - Reads `connected_host_version: Option<String>` from `SessionService` (backed by `RemoteServerInfoV2::desktop_version`).
      - If connected and `Version::parse(host) < Version::parse(required)`, renders a compact warning strip inside the card:
        - EN: `Update your paired Desktop/Server to v{required} to use this feature.`
        - ZH: `当前连接的主机为 v{host}，将其同步更新至 v{required} 后即可使用。`
      - If disconnected or host version is unreadable, omits the strip cleanly (fail-quiet, never falsely warns).
  - **Footer** (pinned above home indicator via `pb_safe_area_plus`):
    - Full-width primary button (`height >= 44 pt`): `Got it` / `知道了`.
    - Secondary quiet button (`height >= 36 pt`): `Full release notes` / `查看完整发布说明` (opens official GitHub Releases page for the channel/version).

### 7.3 Presentation B: Compact Subtle Banner (Patch Releases)

- Displayed at the top of the session drawer (or top of the main viewport below safe area) as a single compact pill/card row (`Updated to v0.2.2 · View` + `×`), with `TOUCH_TARGET` (`44 pt`) height.
- Tapping the row opens `whats_new_sheet` and dismisses the banner; tapping `×` dismisses and advances `whats_new_seen_version`.

### 7.4 Mobile Settings & About Integration

In `crates/vibex-mobile-ui/src/screens/settings.rs`:
- **About page**:
  - Replace the direct browser redirect on `Release notes` / `发布说明` with opening the in-app `whats_new_sheet` (populated with `entries_up_to(WhatsNewSurface::Mobile, current_version)`), keeping the external GitHub Releases link inside the sheet footer.
  - Add a switch row `Show what's new after updates` / `更新后显示新功能提示` bound to `SettingsState::show_whats_new_after_update`.

---

## 8. Release Pipeline & Validation Gates

### 8.1 `scripts/release-notes.mjs` Integration

- `--version <v> --scaffold`:
  - Continues creating `docs/operations/release-notes-v<v>.md`.
  - Additionally creates `crates/vibex-ui/whats-new/<v>.json` (never overwriting an existing file) pre-populated with `schema: 1`, `version: "<v>"`, `presentation: "modal"`, and commented/placeholder-flagged template guidance (using a sentinel value such as `"TODO"` that `--check` rejects).
- `--version <v> --check`:
  - Continues validating `docs/operations/release-notes-v<v>.md`.
  - Additionally validates `crates/vibex-ui/whats-new/<v>.json` for non-nightly releases:
    1. File exists and parses as valid UTF-8 JSON.
    2. `schema === 1` and `version === <v>`.
    3. `presentation` is one of `modal` | `subtle` | `silent`; if `items.length === 0`, `presentation` must be `silent`.
    4. `items.length <= 5`, unique kebab-case `id`s, valid `kind` and non-empty `surfaces`.
    5. Required `en` and `zh-CN` strings are non-empty, contain no `TODO`/placeholder markers, have no trailing ellipses on `action.label`, and stay within character length caps.
    6. Every `action.kind` matches the allowed closed enum and any `requiresHostMinVersion` parses as valid SemVer.

### 8.2 CI & Local Quality Gates

- `.github/workflows/release.yml` already executes `node scripts/release-notes.mjs --version "${version}" --check` before publishing; extending `--check` enforces What's New integrity automatically with zero extra workflow jobs.
- `.github/workflows/nightly-release.yml` does **not** require a `whats-new/<nightly>.json` file (Nightly is auto-silent by design).
- `scripts/check-release.mjs` asserts that `scripts/release-notes.mjs` validates `crates/vibex-ui/whats-new/<version>.json` and that `docs/operations/release.md` documents the requirement.

---

## 9. Phased Implementation & Verification Plan

### Phase 1 — Shared Core & Catalog (`crates/vibex-ui`)
- Add `semver.workspace = true` to `crates/vibex-ui/Cargo.toml`.
- Implement `crates/vibex-ui/src/whats_new.rs`, `crates/vibex-ui/build.rs`, and seed `crates/vibex-ui/whats-new/0.2.1.json`.
- Unit tests covering: schema validation, locale fallback (`zh-TW` / `zh-CN` / `en` / unknown), surface filtering, fresh-install silence, legacy single-version fallback, multi-version `(seen, current]` ordering & folding, monotonic `advance_seen_version`, Nightly suppression without mutating stable watermark, `skip_if_feature_active`, and `requires_host_min_version` comparison.
- **Gate**: `cargo test -p vibex-ui --locked` and `cargo test -p vibex-ui --no-default-features --locked`.

### Phase 2 — Desktop Persistence, Settings & GPUI Surfaces
- Add `WhatsNewUiState` to `DesktopUiStateV1` (`crates/desktop-model/src/ui_state.rs`) with round-trip & legacy-decode tests.
- Extend `AboutSettingsSnapshot` and `SettingsCommand` (`crates/vibex-settings-ui`) and add About controls (`sections_system.rs`).
- Implement `apps/desktop/src/whats_new_dialog.rs`, sidebar subtle card, startup overlay arbitration, CTA routing, `VIBEX_FORCE_WHATS_NEW`, and `VIBEX_UI_DRIVER` `whats-new` commands.
- **Gates**:
  - `cargo test -p vibex-desktop-model --locked`
  - `cargo test -p vibex-settings-ui --locked`
  - `cargo test -p vibex-desktop --locked` (behavioral GPUI tests for overlay priority, Escape dismissal, and CTA routing)
  - `pnpm check:desktop-ui` (36-theme WCAG contrast + static hygiene)
  - Visual screenshot verification in Light/Dark & wide/narrow layouts via `VIBEX_UI_DRIVER`.

### Phase 3 — Mobile Persistence & Native Sheet (`apps/mobile`, `crates/vibex-mobile-ui`)
- Extend `StoredSettings` & `SettingsState` (`apps/mobile/src/settings.rs`) with fresh-install detection and watermark persistence.
- Expose `SessionService::host_server_version()` from `RemoteServerInfoV2::desktop_version`.
- Implement `crates/vibex-mobile-ui/src/ui/whats_new_sheet.rs`, compact subtle banner, host-version mismatch chip, and wire into `apps/mobile/src/lib.rs` (including back-key/Escape handling and About screen entry).
- **Gates**:
  - `pnpm check:mobile-native`
  - `cargo test -p vibex-mobile-ui --locked`
  - `cargo test -p vibex-mobile --locked`

### Phase 4 — Release Tooling & Documentation
- Extend `scripts/release-notes.mjs` (`--scaffold` and `--check`), `scripts/check-release.mjs`, and `docs/operations/release.md`.
- Add script unit tests covering valid, empty-silent, missing-file, over-length, and invalid-action fixtures.
- **Gates**: `pnpm check:release`, `pnpm check:rust`, `pnpm check:licenses`.
