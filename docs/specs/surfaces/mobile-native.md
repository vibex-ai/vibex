# Mobile Native (`nsh`)

`apps/mobile` is the native mobile client built on Native Shell (`nsh`):
platform-native views (Android views, UIKit) driven by `crates/vibex-mobile-ui`
over the shared `crates/vibex-ui` projections and remote protocol. The PC
`DesktopRuntime` remains the sole authoritative state owner.

## Compact Right Rail (Workbench Page)

The mobile right-rail workbench (`crates/vibex-mobile-ui/src/screens/session/workbench.rs`
and its surface modules in `workbench_surfaces.rs`) is the full-page side panel
beside the conversation that hosts `WorkbenchTab::{Files, Changes, Terminal}`.
The left side panel (`crates/vibex-mobile-ui/src/screens/session/tree.rs`) is
the project/session navigation tree.

- **One header row.** The workbench header (`theme::HEADER_HEIGHT` = 52 pt)
  pairs the close control (`surface::round_button` calling `pager.close()`) with
  a single segmented tab track (`surface::segment_track` / `surface::segment`)
  for Files, Changes, and Terminal. Do not draw a duplicate title band above the
  tabs. Pull/push counts ride beside the Changes tab label in monospace micro
  type (`↓behind`, `↑ahead`) rather than heavy alert badges. Do not put the tab
  strip in a horizontal scroller: that axis belongs to the pager's own swipe.
- **At most two chrome rows per surface.** One context row (branch and totals,
  or commit query) and one filter/mode row. Every extra chrome band steals
  readable height on a phone.
- **One primary action per surface.** Keep secondary toolbar controls as bare
  round buttons or compact pills rather than rows of competing framed boxes.
- **Touch targets and row heights.** Every navigation and action control clears
  `theme::TOUCH_TARGET` (`44.0` pt) on its own or inside a full-height segmented
  track. Standard card/list rows use `theme::ROW_HEIGHT` (`52.0` pt), and tree
  rows respect `theme::sidebar_row_height()` (`>= 46.0` pt, scaling with the
  active text-size step).
- **Statuses are tinted pills.** Change-status indicators use `theme::tint(color)`
  behind the semantic status color (`status_added`, `status_modified`,
  `status_untracked`, `accent_red`) with fixed-width mono addition/deletion
  columns aligned along the right edge.
- **Empty panes say one thing, centred.** Use `surface::empty_state(icon, title,
  body)` so empty Files, Changes, Terminal, or no-active-session states centre
  cleanly in the pane rather than pinning text to the top-left corner.
- **The pager owns navigation; tabs unwind locally first.** Closing the
  workbench calls `pager.close()`, while `WorkbenchTab::back` unwinds nested
  file previews, diffs, or commit history inside the active tab before returning
  to the conversation page.

## Native Mobile Host Contract

### Scope / Trigger

- Trigger: changing `apps/mobile`, `crates/vibex-mobile-ui`, shared Agent
  timeline projections, or the native pairing/storage/input code.
- The contract covers Android and iOS source structure and the GUI session
  behavior. It does not require a platform SDK on every development machine.

### Signatures

```text
cargo check -p vibex-mobile --locked
cargo test -p vibex-mobile --locked
node scripts/check-mobile-native.mjs
node scripts/check-mobile-native.mjs --self-test
node apps/mobile/scripts/check-upgrade.mjs
node apps/mobile/scripts/check-upgrade.mjs --self-test
pnpm build:mobile:android
pnpm build:mobile:ios
```

### Contracts

- `apps/mobile` is an `nsh` app whose views are the platform's own (Android
  views, UIKit), with the screens in `crates/vibex-mobile-ui`. The Java and
  Swift hosts own only what the runtime cannot reach — camera, scanner,
  notifications, the connection service, LAN discovery, share intake, voice, and
  virtual-screen control — and reach the library through one JNI/FFI boundary
  that `scripts/check-mobile-native.mjs` pins. No DOM, browser host, or
  downloaded application bundle is part of the product.
- The client preserves the application id, bundle ids, `versionCode` scheme, and
  signing key across upgrades so an existing install updates cleanly and keeps
  its data. `apps/mobile/scripts/check-upgrade.mjs` pins all of them; changing
  any is a deliberate release decision, not a rename.
- The mobile view consumes `AgentWorkflowController` and the shared desktop
  timeline projection. User bubbles, Agent Markdown, process/tool details,
  approval cards, and the composer remain GUI components; a terminal cannot be
  substituted for the session page.
- The mobile treatment is visual and ergonomic: restrained dark surfaces,
  compact spacing, clear secondary text, full-page side navigation, and
  thumb-safe explicit actions. Vibex labels, state semantics, and approval
  behavior remain authoritative.
- Pairing, route selection, reconnect, and credential storage stay outside View
  rendering. Credentials are validated, atomically persisted, and redacted from
  diagnostics; the PC remains the state authority.
- Native typography is the platform's own: the phone draws with the platform's
  text engine and system families (SF on iOS, Roboto on Android), carrying every
  system weight and the platform's CJK cascade (PingFang, Noto Sans CJK) without
  bundling a UI face or an emoji font. The terminal surface uses
  `theme::TERMINAL_FONT_FAMILY` (bundled `Lilex` + `Symbols Nerd Font Mono` with
  `Menlo`/`monospace` fallback).
- The phone's safe-area and keyboard geometry come from the platform through
  `nsh`; screens apply `.pt_safe_area()`, `.pb_safe_area()`, and horizontal
  safe-area insets (`.px_safe_area()` / `.pl_safe_area_plus(...)` /
  `.pr_safe_area_plus(...)`) for landscape cutouts and iPadOS window controls,
  never deriving a content rectangle of their own.
- **Phone portrait lock with tablet/foldable landscape support.** Phones stay
  locked to portrait (`UISupportedInterfaceOrientations` portrait-only on
  iPhone; runtime `smallestScreenWidthDp < 600` portrait lock on Android), while
  iPad (`TARGETED_DEVICE_FAMILY: "1,2"`, `UISupportedInterfaceOrientations~ipad`
  all four orientations, `UIWindowSceneDelegate` for Split View / Stage Manager)
  and Android tablets, unfolded foldables, and multi-window sessions
  (`android:resizeableActivity="true"`, `screenLayout|smallestScreenSize` config
  handling) rotate and resize freely without recreating the running app. Both
  QR pairing scanners adapt preview rotation and tap-to-focus coordinates across
  orientations. Wide viewports (`crates/vibex-mobile-ui/src/layout.rs`) bound
  readable columns (`PROSE_MAX_WIDTH`, `FORM_MAX_WIDTH`,
  `WIDE_CONTENT_MAX_WIDTH`) and center bottom sheets, toasts, and attached
  context menus rather than stretching phone chrome edge-to-edge.
- **Responsive multi-pane tablet workspace (zero-remount).**
  `crates/vibex-mobile-ui/src/screens/session/pager.rs` classifies the live
  `nsh` window into `Compact` (`width < 680pt` or `height < 500pt`), `Medium`
  (`680–1079pt` with `height >= 500pt`), and `Expanded` (`>= 1080pt` with
  `height >= 500pt`) inside one stable three-slot tree so crossing breakpoints
  (Split View drag, Stage Manager resize, foldable open/close) never remounts
  the session tree, transcript, composer, or workbench. `Compact` preserves the
  phone's three-page swipe pager; `Medium` pins a collapsible left Sessions
  column (`280pt`) beside the conversation and presents Workbench as a right
  slide-over drawer (`360–460pt`, tap-outside scrim to close); `Expanded`
  supports side-by-side three-column docking (left Sessions `296pt`, center
  Conversation, toggleable right Workbench `396pt`) with both conversation and
  workbench terminals active concurrently. Context menus anchor to their
  triggering pane (`Menu::scoped`), Settings opens as a centered Master-Detail
  modal on wide viewports, and workspace/session terminal resizes debounce
  trailing changes (`120 ms`) after an immediate leading resize.
- **Tablet peripherals (hardware keyboard, resizable splits, pointer hover).**
  `nsh` physical keyboard bindings (`on_key_with`) wire `mod+b` (toggle
  sidebar), `mod+j` / `mod+shift+b` (toggle Workbench), `mod+n` (new session),
  `mod+f` (find in active terminal or transcript), `mod+1`/`2`/`3` (jump to
  Workbench Files/Changes/Terminal), `mod+,` (toggle Settings), `escape`
  (unified back/dismiss fallback to hiding the keyboard), and `mod+enter`
  (send prompt from Session, New Session, and Bot Room composers while leaving
  plain `Enter` for multiline editing). In `Expanded` mode, 1pt hairline split
  dividers (`13pt` horizontal hit-slop, `Cursor::ColResize`) let users drag
  sidebar (`240–380pt`) and Workbench (`320–560pt`) widths while preserving at
  least `400pt` for the center column, persisting widths across restarts in
  `vibex.mobile.settings.v1`. Primary chrome controls, segmented tracks,
  composer pills, sidebar rows, and tablet Settings rows provide restrained
  pointer hover states and `Cursor::Pointer` feedback for trackpad/mouse use.
- The phone's text fields are the platform's own (Android `EditText`, UIKit text
  input through `nsh`'s text engine), so composition, selection, IME actions,
  and the caret belong to the system. The app owns the document; it never
  reimplements an input method or shadows the keyboard height with a guess.
- Pairing honors the transport encoded in the trusted
  `vibex://open/<transport>` entry instead of silently preferring another route.
- The Android host Activity is recreated freely: a replacement Activity handle
  replaces the old one, and pending events addressed to the previous instance
  are dropped rather than delivered into a dead view.
- The session page is the center of a three-page horizontal composition. A
  right-moving finger opens the project/session page from the left; a
  left-moving finger opens the workspace-tools page from the right. Both pages
  follow the pointer continuously after a horizontal threshold, cover the full
  safe-area-adjusted viewport when open, close with the inverse gesture, and
  settle using `theme::DRAWER_SNAP_TRAVEL_RATIO`, `theme::DRAWER_SWIPE_VELOCITY`,
  and `theme::DRAWER_SWIPE_STRAIGHTNESS` with symmetric hysteresis and a faster
  close animation (`DRAWER_CLOSE_ANIMATION_MS` vs `DRAWER_OPEN_ANIMATION_MS`).
  Reversing that transition requires a materially stronger final-direction
  delta, so release-adjacent direction jitter cannot override the travel
  decision. A tap and clearly vertical pan remain available to the underlying
  control or scroller.
- Files, Changes (Git), and Terminal live in the right workbench page and remain
  selectable through its segmented tab track. Do not duplicate these launchers
  in a strip on the center session page. The center-page swipe must reach the
  left project/session page independently, while the top-left menu button
  remains as an explicit fallback entry.
- Native touch scrolling is a platform contract, not a view-level acceleration
  workaround. Android and iOS emit the full per-event finger translation, use a
  bounded recent velocity window, and continue a moving release with time-based
  deceleration. A stationary hold suppresses momentum and a new touch stops any
  active deceleration immediately.
- A variable-height mobile timeline gives every unmeasured Turn a non-zero
  initial height hint. The first frame must expose the complete estimated scroll
  extent before off-screen Turns are measured; intrinsic measurements replace
  hints as rows render. Virtualizing rows without this initial extent can clamp
  the first upward gesture to the small measured tail.
- The left project/session page and timeline own independent persistent scroll
  containers. Vertical scrolling inside an open side page is isolated so the
  timeline does not move behind it, and once a horizontal pager drag begins,
  inserting or revealing the side page must keep the active gesture owner
  attached through release rather than stranding the page at a partial offset.
- A bottom sheet's own pull claims only vertical gestures: a pan becomes the
  sheet's once it has travelled at least 1.6x further down (or up) than across.
  A sideways-dominant pan stays with the list under the finger — the runtime
  sheet's Agent strip swiped back to its first logo, drift downward included —
  and a page's back swipe must stand down for a pan that started inside a strip
  that scrolls sideways.
- A mobile client can create a session through the shared typed backend using an
  available runtime and desktop-owned workspace. Pending ACP elicitation forms
  render as explicit text/number/boolean/single/multi controls and resolve
  through `AgentWorkflowController`; they are never silently omitted.
- Every interactive control has a stable size and an explicit pressed/disabled/
  busy state. Loading, empty, streaming, reconnecting, error, and pending
  approval states must be renderable without layout jumps.

### Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Old mobile runtime tree or stale host metadata returns | `check-mobile-native` fails. |
| Mobile view bypasses the shared controller or renders a terminal-only session | Review fails; no platform build claim. |
| Pairing record is malformed, mismatched, or not redacted | Storage validation fails closed and the record is cleared. |
| Stored connection cannot reach Desktop | Keep the credential and show Retry plus explicit Disconnect; do not force re-pairing. |
| No session exists | Offer typed session creation after runtime/workspace catalogs load; never make the composer a silent no-op. |
| Agent requests elicitation input | Render and validate the compact form, or show a typed unsupported-field error; never drop the request. |
| Safe-area or IME inset changes | Refresh and recompute root padding from platform-reported `nsh` safe-area insets without hard-coded device geometry. |
| Android text input is focused | `dumpsys input_method` identifies the native `EditText` view as `mServedView`, reports a non-null `mServedInputConnection`, and exposes text input rather than the `DecorView` fallback. |
| Placeholder is tapped while its document is empty | Resolve the selection to document offset zero; never slice with the shaped placeholder's byte offset. |
| Android Activity is recreated while its process survives | Replace the platform Activity handle, discard stale events, and start normally without a one-shot initialization panic. |
| A moving Android touch receives `ACTION_UP` | Apply the final pointer delta, end the direct pan, then continue with bounded time-based momentum from Android's monotonic event timestamps. |
| A touch is held still before release or a new touch begins during momentum | Do not fling after the hold; cancel existing momentum immediately when the new touch lands. |
| A variable-height timeline opens at the bottom before off-screen Turns are measured | Its estimated maximum offset already covers every Turn, so the first upward gesture is not clamped to the measured tail. |
| A horizontal pan starts on the center session page | Right-moving fingers reveal the left project/session page; left-moving fingers reveal the right workbench page, tracking finger motion one-for-one. |
| A side page mounts or becomes visible before the current touch ends | Keep the pager gesture owner attached through release; never leave the first partial offset as a settled state. |
| A side page reaches its open state after an inset or viewport-width change | Resolve its travel from the current safe-area-adjusted viewport width and cover the center page completely; do not retain a fixed drawer width. |
| The project/session page is open and receives a vertical scroll | Move only that page's list; the timeline offset remains unchanged. |
| Approval or composer action is unavailable while the server is busy | The control is disabled with an explicit busy state; no duplicate mutation is sent. |
| Timeline generation/sequence is stale | Ignore the result and request authoritative refresh. |

### Good / Base / Bad Cases

- Good: from the session page, drag right to reveal Sessions or left to reveal
  the workbench; either page tracks one-for-one, covers the viewport, and closes
  with the inverse gesture.
- Good: the top-left menu button opens the same full-width Sessions page as the
  right-moving gesture.
- Base: a slow horizontal drag remains linear and settles past the travel
  threshold toward the next page; a vertical pan continues scrolling the
  timeline or active side page.
- Bad: make the left page edge-only or button-only, remove the explicit menu
  fallback, keep a fixed-width floating drawer, leave workspace launchers on the
  session page, or let a side page and the timeline scroll together.
- Good: a moving touch preserves the final release delta and decelerates
  smoothly while its drawer or timeline remains the scroll target.
- Base: a stationary hold does not reuse an older movement sample to create a
  fling.
- Bad: an overlay cuts off an active pager gesture after its first move, the
  platform emits only raw move deltas with no momentum, or unmeasured virtual
  Turns contribute zero height to the first-frame scroll range.

### Tests Required

- `cargo test -p vibex-mobile --locked` covers storage atomicity and
  malformed-file removal, secret-redacted `Debug`, settings/draft/host
  migration, pairing flows, theme sync, and route bundle validation. The screens
  themselves are covered by headless tests in `crates/vibex-mobile-ui`.
- `cargo test -p vibex-ui --locked` covers the shared controller, timeline
  projection, approval surfaces, and compact shell semantics.
- `node scripts/check-mobile-native.mjs --self-test` checks the host contract in
  both directions: every native method the Java host declares has a Rust export,
  the manifest keeps the permissions and components those paths need, and the
  iOS project/plists keep the keys the Swift code reads. `check-upgrade.mjs`
  pins the application id, `versionCode` scheme, bundle ids, and upgrade rules.
- Android-target compilation (`cargo check --target aarch64-linux-android`) must
  pass; a host-only check cannot validate code behind
  `cfg(target_os = "android")`.
- Android and iOS device validation must separately exercise touch/keyboard,
  full-page navigation in both directions, safe-area/IME changes, timeline
  streaming, approval and elicitation resolution, new-session creation,
  send/stop/continue, reconnect, and credential redaction before a release
  claim.
- Android device validation must also recreate the Activity at least twice in
  the same process while checking native and Java crash logs.

### Wrong vs Correct

```text
Wrong: copy a terminal screen into mobile, keep a second session reducer, or
       load a remote page at runtime.
Correct: native views (nsh) -> shared AgentWorkflowController -> authoritative
         desktop timeline -> compact GUI cards and composer.

Wrong: center session page -> button-only or edge-only fixed drawer;
       center session page -> persistent Files/Changes/Terminal strip.
Correct: menu fallback + full-page Sessions <- right swipe - center session -
         left swipe -> full-page workbench with segmented tabs.
```

## Phone Safe Areas And The Android Host

### Scope / Trigger

- Changing the Android host Activity, the iOS host view, or anything that
  depends on where the system bars and the keyboard leave the content.
- `nsh` owns the window and reports edge insets to the app; the platform hosts
  must not compute their own content rectangles.

### Signatures

```text
nsh platform window insets -> view().pt_safe_area().pb_safe_area() / safe-area values
AndroidManifest.xml: android:launchMode="singleTask", android:windowSoftInputMode="adjustResize"
```

### Contracts

- The platform reports **edge distances in density-independent points** for the
  current window; the app lays out inside them. A host that derives a content
  rect from its own view size and hands it to a differently sized window
  produces oversized padding that no amount of waiting fixes.
- Insets are edge distances, not a content rectangle: bars and the keyboard
  overlap, they do not stack, and an inset change must refresh layout even when
  no resize or remote event occurs.
- The host Activity is `singleTask` with `adjustResize`: a share or pairing link
  re-enters the running app through `onNewIntent` instead of stacking a second
  task, and the keyboard shrinks the view rather than covering the composer.
- Rotation must not rebuild application state; the app process owns the session
  and the host view re-attaches to it.

### Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Insets arrive before the view is laid out | Apply the latest report when the view appears. |
| Portrait -> landscape -> portrait | Restore usable portrait bounds with no stale right/bottom padding. |
| System bars change without a resize | Refresh layout from the new edge distances. |
| Keyboard opens over the composer | The composer stays above it, and the timeline scrolls to the caret. |
| A share or pairing link arrives while the app runs | `singleTask` re-enters the Activity through `onNewIntent`, no second task. |

### Tests Required

- `node scripts/check-mobile-native.mjs --self-test` rejects an Activity that
  drops `adjustResize`, `singleTask`, or the insets wiring.
- Build the Android target. On a device, repeat rotations in both directions,
  open and close the keyboard, and check that the composer and side pages never
  sit under the system bars.

### Wrong vs Correct

```text
Wrong: host view size -> content rect -> a differently sized window -> oversized padding.
Correct: host edge distances -> nsh safe-area layout -> padded content in the current window.
```

## Native Mobile QR Pairing Entry

### Scope / Trigger

- Trigger: changing the first-run mobile screen, native camera integration,
  pairing result delivery, or the one-time desktop pairing claim.

### Signatures

```text
PairingHost.on_scan -> Action
host::request_scan() -> HostRequest::Scan
Android NativeHost.nativeScanResult(value: String) -> ()
Android NativeHost static initializer -> System.loadLibrary("nsh")
iOS HostBridge.swift -> vibex_mobile_scan_result(value: *const char) -> ()
claim_pairing_link(link: String) -> BackendResult<MobileCredentialBundle>
```

### Contracts

- An unpaired mobile client opens on a QR pairing surface. The primary action
  launches the platform camera scanner; the screen must not expose a text field
  for pasting the pairing link or secret fragment on first-run QR entry.
- Android uses a non-exported camera Activity and iOS presents its own scanner
  view controller. Both accept only full `vibex://open/<transport>#/pair/...`
  entries and leave unrelated QR codes unhandled.
- Every Android class that declares a Java-to-Rust native method (notably
  `apps/mobile/android/app/src/main/java/ai/vibex/mobile/NativeHost.java`) loads
  `libnsh.so` in a static initializer (`System.loadLibrary("nsh")`). The scanner
  Activity may be restored directly after process death, so it cannot rely on
  the main Activity loading first; `scripts/check-mobile-native.mjs` compares
  every declared native method with its Rust export.
- Native callbacks enqueue the opaque link without logging or persisting it. The
  app consumes the result once, then delegates parsing, expiry, selected-route,
  identity, claim, and credential validation to the pairing owner in
  `crates/vibex-mobile-pairing`.
- Camera permissions are declared by each platform host. Permission denial or a
  missing camera returns to the pairing screen and never falls back to manual
  secret entry.
- A successful claim persists only the validated credential bundle through the
  app's storage; session/private transport keys keep their in-memory and
  redaction boundaries.

### Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Camera permission denied or camera unavailable | Show a native camera error, dismiss the scanner, and keep the QR pairing screen available. |
| QR value does not start with `vibex://open/` | Keep scanning; do not forward or log the value. |
| Pairing offer is malformed, expired, or route-invalid | The structured pairing error is shown on the QR pairing screen; no credential is saved. |
| Native result callback fires more than once | Consume one pending value and let the pairing busy guard prevent duplicate claims. |
| A host declares a native callback with no Rust export | `check-mobile-native` fails; never ship the `UnsatisfiedLinkError` path. |
| Pairing claim and credential validation succeed | Atomically save the bundle and enter the connecting flow. |

### Good / Base / Bad Cases

- Good: scan a Desktop-generated Direct, Tailnet, or self-hosted Relay QR code;
  the encoded transport reaches `claim_pairing_link` unchanged.
- Good: after process death Android restores the scanner Activity first,
  `NativeHost`'s static initializer loads `libnsh.so`, delivers one JNI result,
  and enters the paired interface.
- Base: cancel the native scanner and remain on the QR pairing screen.
- Bad: render a "paste pairing link" text field on the primary QR screen, log a
  scanned value, or parse and claim the offer inside the Java/Swift host.

### Tests Required

- `cargo test -p vibex-mobile --locked` asserts pending scan results are
  consumed once and retains pairing route, credential validation, storage, and
  redaction coverage.
- `node scripts/check-mobile-native.mjs` asserts the camera declarations, the
  native result bridge, library loading, and the absence of a paste field; its
  self-test must reject each missing bridge.
- Device qualification covers allow, deny, cancel, unrelated QR, expired offer,
  and one successful pairing for every supported route.

### Wrong vs Correct

```text
Wrong: scanner Activity restored -> JNI callback into an unloaded library -> crash.
Correct: NativeHost static initializer -> one-shot result queue -> claim_pairing_link -> validated storage.
```

## Runtime Switching Uses The Pairing Page

`screens::pairing::pairing` opens directly from the project/session footer,
Settings, and the unavailable-connection screen. The pairing page owns the
saved-runtime list and its management actions; do not insert a separate
runtime-list page before it.

- Opening this page in switcher mode (`PairingHost.switcher`) preserves the
  active backend, controller, selected session, and composer draft. The screen
  continues to describe the underlying connection, and a pairing visit is
  tracked alongside it so Back returns to the page it came from.
- An in-app switcher visit shows a leading Back button wired to
  `PairingHost.on_close_switcher`. A first-launch pairing page has no parent and
  no Back button. Back navigation dismisses nested sheets first
  (`on_close_details`, `on_close_actions`, `on_close_rename`,
  `on_close_remove`) before closing the switcher back to its parent page
  (preserving Settings beneath pairing when opened from Settings). An in-flight
  claim keeps its busy guard (`PairingHost.busy`).
- The active runtime (`PairingHost.active_id`) shows its live transport state;
  other saved runtimes show probe reachability. Selecting the active runtime
  returns without reconnecting. Selecting another runtime installs its saved
  credential through `PairingHost.on_pick_saved` (or `on_pick_route` for an
  explicit transport override). A connection attempt's completion may update the
  page only while its backend is still active; cancellation from a previous
  runtime cannot replace the page.
- Disconnect/retry/connect remain in the active runtime's action sheet. Removing
  another runtime (`PairingHost.on_remove_saved`) returns to the pairing list
  without losing its parent page; removing the active runtime retains fallback
  selection behavior.
- Disconnect never deletes a saved runtime. Every Disconnect surface — the
  active runtime's action sheet, the unavailable-connection screen, and Settings
  — drops the transport through `PairingHost.on_disconnect` and returns to the
  pairing page with the credential, the runtime list, and the active selection
  untouched. Delete only through the runtime action sheet's confirmed Remove,
  which names the credential it erases.

```text
Footer -> pairing (switcher) -> runtime actions -> details -> Back -> actions -> Back -> pairing -> Back -> footer
```

Run `cargo test -p vibex-mobile --locked`, mobile Clippy, and
`pnpm check:mobile-native`. UI interaction coverage must activate the footer and
Back button, dispatch the system Back key, preserve backend/session/draft
identity, and unwind nested runtime sheets to the page that opened pairing. Host
tests do not replace Android/iOS gesture and connection qualification.

## The Connecting Page Wears The Product Lockup

`crates/vibex-mobile-ui/src/screens/connecting.rs` (`screens::connecting::connecting`)
renders the launch-time connection screen and the post-failure unavailable page
from one view driven by `ConnectingHost.state: Signal<ConnectionState>`
(`ConnectionState::{Connecting, Online, Offline}`) and `ConnectingHost.error`:

- **One lockup, one geometry.** Both states wear `brand::wordmark()`: the
  inlined `crates/vibex-mobile-ui/assets/icons/vibex-mark.svg` supplies the
  capital "V" and the label completes "ibex". `brand::wordmark_at` sizes the
  mark with `theme::wordmark_mark(size)`, never a frozen pixel box, so the
  reader's text-size step keeps its point on the label's baseline.
- **Connection state drives status dot and recovery actions.** The status dot
  maps `Connecting` to `theme::color_token("warning")`, `Online` to
  `theme::color_token("chart-1")`, and `Offline` to `theme::accent_red()`. The
  `Retry` primary button is hidden while `state == ConnectionState::Connecting`
  and shown once the attempt is no longer connecting; `Switch runtime` and
  `Disconnect` render as filled block buttons (`ui::action::block`) directly on
  `theme::block_page_adaptive()`.
- **Motion honors `motion::reduce_motion()`.** Animated indicators across mobile
  screens (such as the pairing activity phase and scroll transitions) read
  `crates/vibex-mobile-ui/src/motion.rs` (`motion::reduce_motion()`), so
  enabling reduced motion stops custom motion immediately while keeping static
  state readable.
- **Action buttons lead with inlined crate icons.** Retry, Switch runtime, and
  Disconnect draw inlined SVGs from `crates/vibex-mobile-ui/assets/icons/`
  (`refresh.svg`, `plug-zap.svg`), spaced by `theme::SPACING_SM` inside buttons
  clearing `theme::TOUCH_TARGET`. Inlining via `include_str!` / `icon!` ensures
  a missing asset fails at compile time instead of painting an empty box.

## The Phone's Text Ladder Is Mixed, Not Faded

Text that looks dim on a phone is usually not a palette problem but an **alpha
fade composited over an already-dim surface**. `crates/vibex-mobile-ui/src/theme.rs`
keeps every text step opaque by mixing roles channel-by-channel:

- **Page text ladder:**
  - `theme::foreground()` — primary body text and icons; pages inherit primary
    text rather than stepping the whole shell down.
  - `theme::text_secondary()` — `foreground().mix(muted_foreground(), 0.53)` for
    values and descriptions one step below foreground.
  - `theme::text_muted()` — `muted_foreground().mix(foreground(), 0.65)` for
    supporting metadata and captions.
  - `theme::muted_foreground()` — quietest hints and placeholders.
- **Side-page text ladder:**
  - `theme::sidebar_text_secondary()` —
    `blend(color_token("sidebar-foreground"), muted_foreground(), 0.45)` for
    tool glyphs and footer labels.
  - `theme::sidebar_text_muted()` —
    `blend(muted_foreground(), color_token("sidebar-foreground"), 0.12)` for the
    quietest metadata on side pages.
  - `theme::sidebar_duotone_ink()` — `muted_foreground()` in dark mode, lifted
    20% toward `block_page()` in light mode so duotone washes stay subtle while
    the stroke stays above 3:1.
- **Do not alpha-fade text roles.** Use `blend` / `mix` between palette roles so
  lightness steps stay predictable across both light and dark appearances, and
  verify contrast against the actual surface (`block_page`, `background_card`,
  `sidebar_bg`) whenever introducing a new text token.

## Mobile Notices Are Toasts

A phone shows one narrow column of content, so a notice never takes a line in a
page's layout. Transient failures and feedback — a failed operation, a rename or
added project, a dropped connection, a reconnect that gave up — float over the
page through the reactive `nsh_core` component `ui::toast::toast` in
`crates/vibex-mobile-ui/src/ui/toast.rs`:

```rust
pub fn toast(
    notice: Signal<Option<SharedString>>,
    top: f32,
    on_dismiss: impl Fn() + Clone + 'static,
) -> View
```

- **Reactive signal, single source of truth.** The owning screen holds
  `notice: Signal<Option<SharedString>>` and passes it to `ui::toast::toast`
  with an `on_dismiss` callback that clears the signal. Nothing paints an inline
  error strip into the page layout; setting the signal displays the toast, and
  clearing it hides the toast immediately.
- **Generation-fenced auto-dismiss and tap-to-dismiss.** Each new `Some(...)`
  message increments an internal generation counter and starts a fresh timer
  (`TOAST_LIFETIME_MS = 4000` ms). An earlier timer cannot dismiss a newer
  message, and tapping anywhere on the toast calls `on_dismiss` immediately.
- **Solid surface under the top bar.** The toast floats at `z_index(20)` and
  `top(px(top))` below the status bar and page header, painted on
  `theme::floating_pane_solid()` with `theme::hairline` border and shadow so it
  stays legible over a live transcript. Compute `top` from the active safe-area
  and header metrics rather than fixing a startup pixel coordinate.
- **Sheet-scoped validation exception.** Inline validation is allowed only
  inside an active sheet or dialog for a field the user is editing (such as a
  new-project path or runtime rename), where it dismisses with the sheet.
- **Stale connection teardown does not raise notices.** Abandoning a previous
  backend fails in-flight requests on the closed socket; gate responses with the
  active-host check before applying data or setting a notice. Direct user
  actions (a failed send) still announce, and connection state transitions
  announce once per state change rather than once per in-flight request.

Tests that assert a notice was announced — or that none was — must mount the
screen that owns the `notice` signal, because `ui::toast::toast` reads that
signal directly rather than a global queue.

## Mobile Streaming Motion & Smooth Bottom-Follow

Streaming responses on the mobile session page (both project sessions and Bot
chat) balance velvety perceived smoothness with mobile battery/CPU discipline
and touch-scroll authority:

- **30 Hz leading+trailing delta coalescing (`apps/mobile/src/session.rs`).**
  Pure streaming payloads (`TimelinePayload::AgentMessageDelta` and non-final
  `TimelinePayload::Reasoning`) publish immediately on the leading edge (0 ms
  added TTFT) and coalesce subsequent deltas within a 33 ms window into a single
  timeline projection. Structural events (final `AgentMessage`, final
  `Reasoning`, tools, approvals, errors, session state changes, sequence gaps)
  always publish immediately, and session switches invalidate pending coalesced
  timers via generation fencing. Streaming Bot bubbles anchor their row IDs to
  the first delta sequence of the burst (`bot-stream:{flush}:{first_seq}:{idx}`)
  so `nsh`'s virtual list and `MarkdownStream` stay stably mounted across
  consecutive deltas.
- **Adaptive 33 ms streaming reveal pacing (`crates/vibex-mobile-ui/src/motion.rs`).**
  Active streaming `agent_prose`, `bot_agent_bubble`, and expanded
  `reasoning_row` views pass their body through `motion::paced_streaming_body`,
  which advances along UTF-8, ASCII-word, trailing-punctuation, and same-line
  inline Markdown delimiter boundaries at ~30 Hz without holding idle timers.
  Streaming rows first observed longer than 96 bytes (session switches, cached
  resumes, virtual-list cell recycles) cold-seed immediately to full length, and
  copy, share, image extraction, and transcript find always read the unpaced
  authoritative `body`.
- **Native animated bottom-follow.**
  The transcript `list` pairs `.alignment(ListAlignment::Bottom)` and
  `.follow_end(px(120.0))` with
  `.follow_end_animated(move || !motion::reduce_motion())` so large arriving
  blocks (code blocks, tables, cards) glide into view via platform-native scroll
  animation while small line arrivals stay tightly anchored and user touch
  gestures retain immediate cancel authority.
- **One-shot native row & jump-button entrances.**
  `motion::LiveRowEntranceTracker` permits a one-shot platform-composited
  opacity + upward-rise entrance (`160 ms` / `6 pt`) only for newly arriving
  tail rows (`<= 4` unseen rows per update), silently suppressing initial load,
  session switch, older-history prepends, bulk syncs, virtual-list cell
  recycles, and streaming-to-final Agent handoffs. The floating "Jump to latest"
  button enters with a matching `150 ms` / `8 pt` native fade-rise.
- **Reduce Motion compliance.**
  When `motion::reduce_motion()` is enabled, streaming pacing bypasses
  immediately to full text, `follow_end_animated` disables animated catch-up,
  and row/button fade-rise animations snap instantly with zero allocated
  `AnimatedValue`s.

## Native Mobile Device Validation

Device qualification is tied to the exact source, Cargo lock, and produced
application artifact. A host-side check proves source and type contracts only.

Required device scenarios are:

- first frame and safe-area layout;
- touch scrolling plus full-page Sessions/workbench gestures from the center
  session page and inverse gestures from both open pages;
- IME commit, selection, paste, keyboard resize, and focus recovery;
- GUI timeline streaming, Markdown, process expansion, and approval actions;
- send, stop, continue, disconnect, reconnect, and authoritative catch-up;
- Direct/Tailnet/Relay route selection and credential persistence/redaction;
- foreground/background lifecycle and network transition.

Missing device scenarios remain untested and are never inferred from a
successful Rust or Gradle/Xcode compile. Qualification notes store bounded
platform labels and status only — never pairing links, tokens, device serials,
prompts, file contents, or terminal bytes.
