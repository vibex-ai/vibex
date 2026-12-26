# Embedded browser

The embedded browser is a **tool panel** — the same rank as the terminal and the
document preview — backed by the system Chrome/Chromium/Edge over the Chrome
DevTools Protocol. It is not an application shell and it is not a WebUI product.
Keep that wording in docs, comments and UI copy; the phrasing is what keeps the
architecture from drifting.

## Ownership

The runtime owns everything that has authority:

| Owned by the runtime (`crates/browser`, assembled by `crates/desktop-runtime`) | Owned by the client |
| --- | --- |
| Browser process, isolated `user-data-dir`, CDP connection | Frame decoding and painting |
| Tab / ref / generation state | Input capture and coordinate conversion |
| Screencast frame slots and the ack credit | Address bar, dialog cards, file-chooser cards |
| Domain policy, downloads, dialogs, file choosers | The preview-panel tab that hosts the surface |
| The operation ledger and its persistence | |

A client never holds a CDP connection. It reaches the browser through
`BrowserBackend` (native: in-process service; remote: Remote v2 via
`RemoteWorkbenchRequest::BrowserRpc` and `RemoteAttachmentKind::Browser` /
`RemoteBinaryFrameKind::BrowserFrame`, gated by `browser` and `browser_frames`
in `enabled_features`), which mirrors the `TerminalBackend` seam.

## Detection

`discovery::detect_installations` walks `PATH`, the macOS bundles and the Windows
install directories, and the answer is cached for the process. It is called from
`BrowserService::new`, so it runs on **every** runtime start — which is why
nothing in it may start a browser:

- **`--version` is only a version switch on Unix.** Windows Chrome ignores it
  and boots the whole browser instead, and because the probe passes no
  `--user-data-dir` it boots the user's own profile and exits only when that
  window is closed. Detection therefore started a browser window on every launch
  of the app, and with no browser already running, waiting for that process
  blocked the runtime's construction for as long as the window stayed open.
  Windows reports no version at all; nothing in the product reads the field.
- On Unix the probe runs against a deadline: a browser that never answers is
  killed and reported as an unknown version, because the version is display
  metadata and must never hold the startup.

## Two channels, one target

- **Humans** watch `Page.startScreencast` frames rendered as GPUI textures.
- **Agents** read `Accessibility.getFullAXTree`, pruned to a bounded element
  list. Cross-origin frames live in their own target, so each attached child
  session is read separately and merged with its elements marked as framed
  (`PrunedElement::frame_session`). A merged element is only usable if every
  `DOM.*` call about it runs on that child session, which is what
  `BrowserInner::element_session` resolves — resolving a frame's
  `backendNodeId` on the tab's own session fails with "node not found".
- **Diagnostics** (`Runtime.consoleAPICalled`, `Runtime.exceptionThrown`,
  `Log.entryAdded`, failed `Network` responses) are always on, because for a
  coding agent they are usually the most useful signal on the page.

Both channels attach to the same flattened CDP session per tab, so what the
agent acts on and what the user sees cannot diverge.

## Invariants that are easy to break

1. **Every replacement frame releases the previous texture.**
   `RenderImage::new` mints a new `ImageId` and the sprite atlas has no
   eviction, so a per-frame image without a matching `Window::drop_image` grows
   GPU memory without bound. `BrowserSurface` parks the outgoing image in
   `pending_drop` and releases it at the top of the next paint, because
   `drop_image` needs a `&mut Window`. Any new per-frame image path needs the
   same treatment.

2. **Frames use latest-value semantics, never a queue.** A frame that arrives
   while the consumer is busy replaces the one waiting; `dropped_frames` reports
   the gap. Queueing decoded frames costs hundreds of megabytes per second of
   backlog.

3. **`Page.screencastFrameAck` is credit-based.** The ack is sent after a
   consumer takes a frame, so Chrome's encoder follows the consumer's rate. A
   hidden panel therefore costs nothing, and an immediate ack would let Chrome
   run unbounded.

4. **Input coordinates are viewport CSS pixels and never include the scroll
   offset.** The panel scales by the frame metadata's `deviceWidth/Height`
   divided by drawn size, then divides by `pageScaleFactor`. Encoded image
   dimensions can differ because of display density or downsampling and are
   only a fallback when metadata is unavailable. Adding `scrollOffsetX/Y`
   makes every click and highlight drift. `dispatch_input` converts pointer
   positions from CSS pixels into the scaled host view once, at the CDP edge;
   wheel deltas remain CSS pixels.

5. **Refs are generation-scoped.** `r{generation}-{index}` is invalid after any
   observation, navigation or rerender in the same tab. A stale ref is refused
   with an explanation telling the model to observe again — never resolved
   against the new element list.

6. **A failed load does not move the tab's URL.** Chrome navigates to
   `chrome-error://chromewebdata/` when a page does not load;
   `is_chrome_error_page` keeps that internal URL out of `tab.url`, so the
   address bar and the Agent keep seeing what was actually requested. The error
   page still renders as a frame and the failure stays in the network
   diagnostics — a page that silently reported the error URL as its address is
   how a broken launch-time proxy went unnoticed.

7. **Every CDP command carries a deadline.** The DevTools channel is known never
   to settle when the page is wedged. `BROWSER_CDP_COMMAND_TIMEOUT_MS` is the
   default; do not add a command without one.

8. **Chrome must be spawned by the runtime.** A stdio MCP sidecar is spawned and
   owned by a third-party agent CLI, so the runtime has no child handle for it
   and cannot clean up anything it starts. `shutdown_inner` stops the browser
   next to the terminals.

9. **Downloads default to denied and file choosers are intercepted.** A page
   never chooses a write path and never opens a native dialog that does not
   exist in headless mode. When the reader allows downloads the behaviour is
   `allowAndName` into `<runtime home>/downloads` — outside the workspace, so a
   page cannot drop a file where a later build step would pick it up — and the
   runtime renames Chrome's guid to `sanitize_download_filename`'s answer, so
   the page influences the name and nothing else. Two downloads of the same name
   are two files (`unique_download_path`), never one overwritten file. Events
   stay enabled while downloads are denied: a refused save is announced as
   `BrowserDownloadState::Blocked` so the panel can prompt the reader, instead of
   a click that silently produces nothing. Chrome reports one download once per
   session that carries a download behaviour, and the browser-level policy the
   settings install is in force beside the per-tab one, so
   `handle_download_will_begin` remembers the guids it has answered and drops the
   repeats. Without that, one refused save produced two identical notifications
   and two ledger rows.

10. **The browser service is polled inside the Tokio runtime, always.**
   `BrowserService` is a Tokio citizen: it spawns Chrome, opens async pipes,
   arms a deadline on every CDP command and `tokio::spawn`s frame acks. The
   panel, however, drives it from GPUI's executor, which has no Tokio context —
   so `LocalBrowserTransport` installs the runtime for the duration of each poll
   (`runtime_context`, `LocalBrowserTransport::run`). Skipping that seam for one
   call panics on the first click of the browser entry with
   `there is no reactor running, must be called from the context of a Tokio 1.x
   runtime`, raised from tokio's pidfd reaper inside `Command::spawn`. A new
   panel-side call must go through the transport (or `run`), never straight at
   the service, and `BrowserFrameStream::next` needs it too because the frame
   stream is awaited outside the transport.

11. **Framing belongs to the transport, never to a caller.** The pipe separates
   messages with a NUL byte; the loopback websocket carries one JSON document per
   text frame. `CdpWriter` owns that difference, so no caller appends a
   terminator. A NUL that reaches the websocket makes Chrome answer
   `-32700 JSON: unprocessed input remains` — a response with **no `id`**, which
   `CdpInner::route` cannot attribute to a pending command, so it is dropped and
   the command dies as an eight-second `cdp_command_timeout` instead of an error.
   Every command failed that way on the websocket transport, which is the
   Windows one: the panel could not open a single tab there while the pipe-based
   platforms were unaffected. `cdp::tests` pins both halves (a real websocket
   server must receive a terminator-free frame, a pipe pair a NUL-terminated
   one), and `route` now logs an error response it cannot attribute rather than
   letting a protocol error look like a timeout.

12. **The loopback endpoint is read only from a file this launch wrote.**
   `--remote-debugging-port=0` publishes the real port in
   `<profile>/DevToolsActivePort`, and the runtime keeps one profile directory
   per browser family for the life of the install. A browser that was killed
   (`shutdown_inner` kills the process group; it does not ask Chrome to exit)
   leaves that file behind, and reading the leftover connects to a dead port and
   a `/devtools/browser/<uuid>` only the dead browser knew: the browser started
   and the tab still never opened, on every run after the first.
   `launch_with_port` removes the file before spawning and refuses a file older
   than the launch, because "the file exists" is not the same statement as "this
   browser wrote it".

## Scenario: Viewport and frame sizing

### 1. Scope / Trigger

Changing browser-panel layout, display scaling, resize scheduling, screencast
resolution, or pointer-coordinate conversion.

### 2. Signatures

`BrowserSurface::schedule_viewport(width: f32, height: f32, scale_factor: f32, cx)`
forwards the measured page area through `BrowserTransport::set_viewport` to
`BrowserService::set_viewport(tab_id, width: u32, height: u32, device_scale_factor: f64)`.

### 3. Contracts

- Viewport width and height are **CSS pixels**, measured from the frame area
  after browser chrome has taken its space. Send the complete logical size;
  never multiply it by display scale or clamp it to an encoder budget.
- Record the browser host's `window.devicePixelRatio` before applying device
  emulation. Keep this native density in the tab record; page-opened tabs
  inherit it from their opener.
- `apply_viewport` sets CSS device metrics with the panel's `deviceScaleFactor`,
  `scale = panel density / host density`, and `dontSetVisibleSize = true`.
  Then `Emulation.setVisibleSize` sizes the host surface to
  `round(CSS size * scale)`. The host's native density turns that surface into
  the required physical pixels. Setting only `deviceScaleFactor` changes page
  metrics but leaves the headless compositor too small for HiDPI capture.
- Never keep an emulation `viewport` override for a live page: it is a
  document-space capture clip. On repaint, its root transform cancels document
  scrolling and shifts content, including fixed elements, inside the tab.
  Ordinary emulation `scale` preserves the scrolling viewport.
- Apply these metrics when preparing a tab, including the default size and
  page-opened tabs that inherit their opener's viewport. A first resize matching
  the cached default must not leave Chrome at its unrelated startup size.
- The `Page.startScreencast` `maxWidth` and `maxHeight` follow
  `round(CSS size * display density)`, without fixed width/height caps. Both
  JPEG and PNG preserve that physical resolution; the quality choice controls
  compression. The encoded-payload limit (`BROWSER_MAX_FRAME_BYTES`) and
  latest-value delivery remain separate bounds on transport and buffering.
- `img` defaults to `Contain` even with `w_full().h_full()`. The browser uses
  `ObjectFit::Fill` so encoder rounding and the previous frame during the resize
  debounce cannot leave margins. Correct viewport sizing preserves page
  proportions once the resized frame arrives.
- Resize requests are debounced for 160 ms. Cache a request only when a
  transport and tab exist; attaching a tab or cancelling its pending resize
  clears the cached request so the next layout sends the current size.
- The runtime publishes the tab's logical CSS viewport as metadata
  `device_width/height`. Raw CDP `deviceWidth/Height` describe the scaled
  compositor surface, while public input and DOM geometry use CSS pixels.
  Passing those raw dimensions through scales clicks and highlights by the
  DPI again. Preserve `page_scale_factor` and use the normalized metadata for
  input over the whole painted frame.
- `dispatch_input` multiplies pointer `x/y` by `panel density / host density`
  before sending CDP mouse events. Human and Agent input share this conversion;
  callers must not apply it themselves. Wheel deltas already have CSS units
  and must not be scaled with the pointer position.

### 4. Validation & Error Matrix

- A zero viewport dimension becomes one pixel in the service.
- A non-finite or non-positive display scale becomes 1; otherwise the service
  bounds it to `[0.25, 8]`.
- An unavailable, non-finite, or non-positive native host density returns
  `browser_display_scale_unavailable` rather than guessing a capture scale.
- Integer compositor/encoder rounding may differ by one physical pixel;
  it must not reduce the pixel density or crop page content.
- Positive metadata dimensions take precedence over encoded dimensions for
  input. Without either size, no pointer coordinate is sent.

### 5. Good/Base/Bad Cases

- Base: a `960 × 640` page at 1x keeps that layout and frame size.
- Good: a `900 × 2000` page at 1x produces a `900 × 2000` frame; an
  `800 × 1200` page at 2x keeps its CSS layout and produces `1600 × 2400`.
- Good: scrolling to `(200, 300)` moves document content left and up by those
  CSS offsets while fixed corners remain in place, including after repaint.
- Bad: truncating the page height to 1600 changes its aspect ratio, then
  `Contain` leaves margins and clicks calculated from the whole panel drift.
- Also bad: moving the 1600-pixel cap to the encoder makes the page fill the
  panel but downscales its detail before enlarging it again. Raising only the
  encoder budget still leaves HiDPI blurry if the compositor stays at 1x.
- Also bad: an explicit document-space `viewport` produces a sharp initial
  frame, then leaves blank space above the page after scrolling and repainting.

### 6. Tests Required

- `browser_surface::tests` checks measured frame bounds against transported
  logical dimensions at tall, wide, fractional-DPI and 2x sizes, late attach,
  and the real surface's pointer mapping with several encoded resolutions.
- `crates/browser/tests/viewport.rs` checks the page's actual
  `innerWidth/innerHeight/devicePixelRatio`, normalized frame metadata, physical
  encoded dimensions, visible corners, single-pixel contrast at 2x, and actual
  mouse coordinates against the system browser in both JPEG and PNG modes.
  Include the initial default size, density-only changes, fractional density,
  portrait/landscape 4K frames, and a browser host running at 2x.
- Exercise real wheel events in both axes and return to the origin. Require
  a main-thread repaint after scrolling, using a scroll listener that recolors
  a fixed marker. Verify fixed corners, document content, scroll metadata,
  retained pixel detail, and pointer positions together; also check Agent
  clicks that resolve a DOM box through the shared input path.
- Wait for a complete resized frame; a previous layout can still be encoding
  when the CDP resize finishes. Upper bounds and aspect ratio alone are not
  clarity checks: the earlier test accepted `720 × 1600` for a `900 × 2000`
  panel and accepted 1x captures on a 2x display.
- The first compositor frame after a wheel event can look correct before a
  main-thread repaint exposes capture drift. Checking only that first frame
  misses the scrolling regression.

### 7. Wrong vs Correct

Wrong: pass `min(logical_size * display_scale, encoder_limit)` as the page's
viewport and calculate clicks from JPEG/PNG dimensions.

Correct: preserve CSS layout, size the compositor and encoder for the display's
physical pixels without a document-space capture clip, and publish logical
metadata for input. Convert pointer positions only at the CDP edge. Verify
retained pixel detail and full coverage after resizing, scrolling, and repainting.

## Security rules

- **Isolated profile, always.** `--user-data-dir` points under the runtime data
  directory, never at the user's real profile and never inside the workspace.
  Chrome 136 and later refuse remote debugging against the default profile
  anyway. The one exception is an **explicit, one-shot import** the reader
  confirms in Settings: login state is *copied* into the isolated profile and
  the source profile is only ever read. See
  [Importing a real profile's login state](#importing-a-real-profiles-login-state).
- **`--remote-debugging-pipe` wherever it is available**, so no TCP port is
  opened. The loopback port fallback exists only for platforms where the pipe
  transport is not implemented and is read back from `DevToolsActivePort`
  (invariant 12 covers which of that file's contents may be trusted).
- **Never `--no-sandbox`.** In a container, configure user namespaces or seccomp
  instead.
- **Loopback is not blanket-trusted.** Only origins the runtime positively
  identified as *this workspace's* development server skip approval; every other
  loopback and private-network target prompts, because the browser runs on the
  runtime host and can reach services that are not exposed at all. The
  dev-server exemption is per workspace: a server detected in one project never
  opens another project's sessions.
- **An approval is remembered per origin, never per host.**
  `http://localhost:5173` and `http://localhost:2375` are two decisions;
  approving the first must not expose a local Docker socket or a database
  console. A one-off "approve" applies to the retry that carries it and is not
  written down at all.
- **Opening a tab is a navigation.** `browser_create_tab` with a URL goes
  through the same policy as `browser_navigate`. A tab that could be opened
  anywhere would make the approval card optional, which is how an Agent reached
  an unapproved origin without ever calling `browser_navigate`.
- **The child's proxy environment is decided at launch, not inherited.** Chrome
  parses `all_proxy` as an HTTP proxy even when it names a SOCKS server, so a
  shell exporting `all_proxy=socks5://127.0.0.1:7891` (Clash-style) makes every
  navigation fail with `ERR_EMPTY_RESPONSE`. `browser_proxy_for` therefore drops
  `all_proxy` when `http_proxy` and `https_proxy` both exist — those are parsed
  correctly and take precedence — and otherwise hands the same URL to Chrome as
  `--proxy-server`, where the scheme is honored. `no_proxy` stays in the
  environment; only Chrome's built-in loopback bypass covers the translated
  flag. Any new launch variable needs the same kind of review: the panel
  inherits whatever shell started the workbench, and a broken proxy looks
  exactly like a broken page.
- **`browser_upload` and `browser_preview_open` resolve symbolic links and
  confine the result to the agent's authorized roots.** Local previews are
  served as a `data:` URL so the page never learns an absolute path. Being
  inside a root is not consent: both ask the human first through
  `browser_local_file_approval_required`, whose card lists the file names and
  deliberately offers no "always allow" — a file sent to a page leaves the
  workspace, and the approval is spent by the retry that carries it.
- **A local page a human opened is served over loopback, not as `data:`.** A
  `data:` document has no origin, so the page's own `<link>`, `<script>` and
  `<img>` references resolve to nothing: the reader gets an unstyled document
  and the panel looks broken. The workbench therefore runs one
  `vibex_browser::preview::LocalPreviewServer` per previewed directory — an
  ephemeral `127.0.0.1` port plus a per-server random token in the path — and
  navigates the panel's tab at it. The boundary is the directory, not the
  workspace: the server refuses `..`, dotfiles, backslashes and any request
  whose canonical path leaves that directory, and answers `GET` only. The URL
  the page sees carries the token and the file's path *inside* the directory,
  never the directory itself.

  This path is for files a **human** opened in the workbench. An Agent's
  `browser_preview_open` keeps the approval card and the `data:` URL: one
  approved file must not become a directory a page can read. Nothing here
  widens `workspace_roots` or the navigation policy: the server is created by
  the desktop client off one file the human chose, and the tab is navigated by
  the human-driven `BrowserService::navigate`, which has no approval prompt by
  design.

  The server lives in the desktop process, so it only exists where the file and
  the browser are on the same machine; `BrowserTransport::runs_locally` is what
  the workbench asks before it takes this path. A paired remote runtime keeps
  its Chrome on the far host, and its workspaces keep opening pages in the
  editor. A server stops when the last tab rendering a file from its directory
  closes — a stopped server never comes back at the same port, which is why a
  restored tab is served again from the file it remembers and not from the
  saved URL.
- **Page content is untrusted data.** Every tool description carries
  `BROWSER_UNTRUSTED_CONTENT_NOTICE`, and page-derived results — the AX element
  list from `browser_observe` / `browser_find`, and `browser_extract` — are
  wrapped in `BROWSER_UNTRUSTED_CONTENT_BEGIN` / `_END` delimiters. The notice
  alone is a sentence at the end; the fence is what makes where the page stops
  and the runtime's own text starts unambiguous.
- **No blocking notice stands between the user and the browser.** A first
  attempt parked `open_browser` behind a modal risk card; the card rendered
  without its buttons, and because the overlay was deliberately not closable the
  panel became unusable. `BROWSER_RISK_DISCLAIMER_VERSION` and
  `has_acknowledged_risk_disclaimer` exist but nothing shows a notice, and
  `BrowserUnavailableReason::DisclaimerPending` stays reserved vocabulary. If a
  notice is wanted again it must be **non-blocking** — an inline banner in the
  panel, or a dialog built with an explicit footer like the RC-import card — and
  it must always have a way out that does not depend on a button rendering.
  Nothing that a user cannot dismiss may gate a feature.
- **Auth challenges and permission prompts are declined by Chrome, not by us.**
  Headless has no UI for either, and Chrome cancels both on its own: a 401 page
  settles and `navigator.geolocation` resolves to a denial. `Fetch` is
  deliberately **not** enabled to make that explicit — `Fetch.authRequired` only
  fires for requests the patterns match, and enabling it without patterns pauses
  every request (a first attempt hung `Page.navigate` until its deadline). The
  live transport test pins both behaviours so a Chrome change fails a test
  instead of freezing the panel.

## Audit and transparency

`BrowserActionRecord.summary` is the human's record of what the Agent did, so it
names the exact URL and, for a fill, the value that was typed. URLs keep their
credentials, query strings and fragments; stripping them made the record less
useful than the page itself. `browser_recording_*` keeps the same values in
memory for Playwright export, and the panel says so: `BrowserSession::recording`
carries the flag in the session snapshot and the panel renders a banner while it
is set, refreshed by the `SessionChanged` the tool emits. `Debug` for frames,
observations, tabs, sessions and network entries may print metadata only, but
the persisted `browser_audit_records` row carries the summary shown in the panel.

## MCP delivery

The runtime exposes browser tools over a loopback Streamable HTTP endpoint
(`POST /mcp`, `Authorization: Bearer <session token>`) and, for agents that
cannot use HTTP MCP, through a stateless stdio sidecar that forwards the same
JSON-RPC to that endpoint. One handler serves both, so behaviour cannot drift.

- Every request must pass the loopback `Host` and `Origin` checks, which is what
  blocks DNS rebinding.
- Bearer tokens are `btok_<session id>_<mac>` with
  `mac = SHA256(global secret ‖ 0x00 ‖ session id)`. The session id is in the
  clear so the endpoint can find the session; the MAC is what authenticates it,
  and a token minted for one session cannot be replayed for another.
- A built-in server id must be checked against the set
  (`vibex_core::is_builtin_mcp_server_id`), never against one constant: a second
  built-in server compared against a single id is treated as a user server and
  dropped on every profile that has not enabled the optional MCP flag.
- A built-in server may be described more than once to offer a preferred
  transport and a fallback. `wire_mcp_servers` keeps the first entry whose
  transport the agent supports and drops later entries with the same id;
  forwarding both would register the server twice.
- A **built-in** server also reaches the agents whose CLI reads its own MCP
  file (`grok`, `cursor`, `hermes`). The double-registration reason for keeping
  the wire empty on that tier applies to *user* servers, which are already in
  the agent's file; a built-in is never written to a native file, because it
  carries a per-session endpoint and token that a static file cannot hold. The
  tier therefore forwards the built-ins only, and on the transport they declare
  rather than on an `mcpCapabilities` answer those adapters have no reason to
  give (`McpWireDelivery::forwards_builtin_servers`).
- `pi` and `factory-droid` still receive nothing — one drops the field, the
  other rejects it — and are reported as unavailable rather than listed with
  tools they can never call.

## Element ↔ code

`browser_element_source` and the panel's Alt+click run the *same* probe
(`execute::probe_element_source`), so an Agent and a human can never get
different answers about which file rendered an element.

- The probe reads the framework's own dev hook — Svelte's `__svelte_meta`,
  Vue's `__vueParentComponent.type.__file`, React's
  `__REACT_DEVTOOLS_GLOBAL_HOOK__` fibers. A production build exposes none of
  them, so the answer is an explicit "needs a development build" rather than a
  wrong file.
- Alt+click resolves the element under the pointer and the page **never sees
  the click**: looking for code must not also press the button. It travels
  through `BrowserTransport::element_source_at` and reaches the editor as
  `BrowserSurfaceEvent::SourceLocated`, which the workbench opens with
  `open_file_search_result`.
- Nothing about a miss is silent. A page with no mapping, a point with no
  element and an unavailable transport all set the panel's `source_notice`,
  which renders inline under the toolbar; a resolved-but-approximate answer
  (React 19's missing `_debugSource`, Vue's file without a line) opens the file
  and says the line is not exact.
- A point inside a cross-origin frame resolves to the frame element itself on
  the parent document. That is the honest answer for a document this session
  cannot see into, and it is where a fuller per-frame lookup would start.

The reverse direction is the editor's Alt+click, and it is a separate seam:
`BrowserTransport::highlight_source` marks every element the framework says came
from that file, picks the closest line, scrolls it into view and draws the same
`Overlay.highlightNode` box an agent's action uses, so a watcher never has to
ask which of the two they are looking at. Four rules matter:

- **The page is not rewritten.** The lookup sets one marker attribute on the
  matched element and clears it afterwards; nothing is inserted into a
  framework's tree.
- **A miss is visible.** No framework hook, no matching line, an approximate
  file-only answer (Vue) and a transport error all reach the reader as a hint —
  "I pressed it and nothing happened" is the failure this feature must not have.
- **Every visible panel is asked.** Two panes can each show a browser tab and
  only one renders the file; the tabs are tried in order and the first hit wins.
- **The line comes from the caret, not the pointer.** The click has already
  moved the caret by the time the button is released, so the line is the one the
  reader aimed at even when the pointer sat on a wrapped row.

## Panel wiring (the parts that are easy to leave dangling)

The preview tab strip marks a tab an Agent opened (`IconName::Bot`, from
`BrowserTab.owner`), because a page can move on its own and the reader should
not have to guess whether they drove it.

The runtime already owns the browser; the panel is a subscriber. Three wires
have been dropped once and must stay:

1. **Every runtime event the panel renders has a consumer.** `DialogOpened` and
   `FileChooserOpened` are the page blocking on a human, `DialogClosed` is the
   page unblocking itself, `SessionChanged` is the execution source moving under
   the panel, `Availability` is the browser appearing or vanishing, and
   `DevServerDetected` is the offer to open a server the terminal just printed.
   `apply_browser_event` sends each to the surface that owns the tab; a variant
   that falls into `_ => {}` is a feature that silently does not exist.
2. **Pausing is an explicit act, and a hand-over needs a hand-back.** Clicking,
   scrolling or typing in the page must never pause the Agent: the panel
   forwards all of it, and the Agent's next call has to keep working
   (`dispatch_input` only marks activity). The reader pauses on purpose with the
   play/pause control the panel floats over a page the Agent is driving
   (`pause_agent_operations`: `execution_source = User`, `user_engaged`,
   `tab.aborted`), and only `resume_agent_operations` re-arms it — the panel
   offers that button and says the Agent must observe again.
   `browser_request_help` uses the same pause, so both paths land in one state.
   The other direction matters just as much: `mark_source` runs once per tool
   call — every tool, not the handful that remembered — and emits
   `SessionChanged` when the source actually moves. Clients paint the tab mark
   and the pause control from the session snapshot, so a silent flip left the
   mark on whichever tab happened to be repainted next.
3. **The activity list is the ledger, not a second one.** The panel's
   "activity" list reads the session ledger through `BrowserTransport::ledger`
   when it opens and appends `BrowserServiceEvent::Action` while it is open, so
   a record the runtime reports appears without a refetch and no client keeps a
   parallel history. `apply_browser_event` has no catch-all arm: every variant
   has a consumer, and the next one that does not should fail to compile rather
   than fall into `_ => {}`.
4. **Detection lives in the runtime, not in the UI.** `observe_terminal_output`
   is fed by the PTY reader through `TerminalManager::set_output_observer`, so a
   URL printed on a terminal tab nobody is watching still counts, and an origin
   joins the allow-list only after `probe_candidate` answers.

## A browser tab across a restart

A runtime browser tab does not survive the runtime process: the Chrome target,
its CDP session and its navigation history are gone, and `BrowserTabId` is a
fresh UUID per tab. The preview tab is therefore the durable half, and it
carries the one piece of page state that can be restored — the address.

- **The address lives in the preview target.** `PreviewTarget::Browser {
  browser_tab_id, url }` (`url` optional and omitted when absent, so an older
  UI-state file still reads). The surface reports the address it sees on
  `BrowserSurfaceEvent::TabChanged`, and the workbench writes it through
  `PreviewState::remember_browser_url` — a real navigation is what persists, not
  a repaint.
- **A local page also keeps the file it renders.** `PreviewTarget::Browser`
  carries an optional `preview_path`, set when a tab was opened from a project
  page. The runtime id and the loopback port both die with the process; the path
  does not, so a restored page tab is served again by a fresh
  `LocalPreviewServer` instead of navigating at a port nothing is listening on.
  `PreviewState::browser_preview_path` and `browser_tab_for_preview_path` are
  the read side, the second one so opening a page that is already on screen
  brings its tab forward rather than starting a second server.
- **A saved tab with no binding is reopened, not left waiting.** Restore
  hydration (`ensure_browser_surface`) and a browser transport installed after
  the layout was restored (`set_browser_transport`) both call
  `start_browser_restore`: ensure the workspace's session, `create_tab` at the
  remembered address, then `PreviewState::rebind_browser_tab` moves the preview
  tab to the new runtime id (panes, fullscreen and side-preview references
  included) and the surface, its subscription, its label and its active flag
  are rekeyed with it. History is not restored and cannot be: a new target
  starts at the address.
- **No address, no guess.** A tab saved before addresses were remembered has
  none to reopen, so it opens the configured start page — the same answer a new
  tab gets. An unavailable transport, a missing workspace and a refused
  `create_tab` all report their reason on the surface.
- **The idle placeholder is never the answer to a missing runtime tab.**
  "Waiting for the browser to start" is only correct while an attach is
  actually in flight; a restored tab that will not be attached must say why,
  which is why `set_pending_message` / `set_unattached_reason` exist and why
  `phase_message` reads the pending message in the idle phase. A restored tab
  stuck on the placeholder is the regression this contract guards.
- **A reopen in flight is cancelled by the workspace it belonged to.**
  `browser_restores` keys the attempt by the previous run's runtime id; a
  workspace change drops the entries, and a completion whose preview tab is
  gone closes the runtime tab it created instead of leaking a Chrome target.

The stored address is **local UI state**, not an audit record: it keeps its
query string and fragment, the way a browser's own session restore does, because
a stripped address reopens the wrong page. `BrowserActionRecord` and the
persisted `browser_audit_records` table now keep the same exact URL, and neither
is the place a restorable address may be read back from.

## New-tab page and search engine

A browser tab created without an address — the right-rail button, the "+" menu,
a restored tab with nothing remembered — opens the reader's **start page**, and
a bare keyword typed in the address bar goes to the reader's **search engine**.
Both live in `BrowserUiState` (`crates/desktop-model/src/browser.rs`), which the
settings own and the panel applies:

- **A preset plus a custom value, never a blank.** `BrowserStartPage` and
  `BrowserSearchEngine` are preset enums (Google, Bing, Baidu, … plus `Custom`);
  the custom address/template sits next to the selection. `resolved_start_page`
  and `resolved_search_url` fall back to the default preset when a custom value
  is unusable, so a half-typed URL can never reach `create_tab` as an empty
  address. Google is the default for both.
- **The selection survives editing, the fallback is what runs.** `normalize`
  only trims and bounds: moving a `Custom` selection back to a preset while the
  reader is still typing would make the field they are about to fill in
  unreachable. The settings card reports the missing value inline instead.
- **A custom search URL carries `{query}`.** A template without the placeholder
  cannot search, so it is treated as unusable and the default engine is used;
  `SEARCH_QUERY_PLACEHOLDER` is the one documented placeholder, and
  `browser_surface::search_url` form-encodes the keyword into it (spaces, `&`
  and non-ASCII included).
- **The address bar decides first, the engine second.** `normalize_address`
  keeps its old rule — an explicit scheme, a host-bearing URL, or a bare host
  becomes an address — and only what is left over becomes a search, now on the
  configured engine rather than a hard-coded one.
- **Only the panel's own tabs.** An Agent's `create_tab` keeps `about:blank`
  unless the Agent named a URL: the start page is a reader preference, not a
  runtime default.
- **The setting reaches what is already open.** The workbench pushes the search
  template into every live surface (`set_search_template`); the start page is
  read when a tab is created, because it cannot apply to a page already loaded.

## The browser shell the screencast cannot supply

Chrome's own popups and dialogs are browser UI; a screencast carries only the
page. Each one needs a panel-side answer:

| Missing surface | What the panel does |
| --- | --- |
| JS dialogs (`alert`/`confirm`/`prompt`/`beforeunload`) | card from `DialogOpened`, answered through `handle_dialog` |
| File chooser | card from `FileChooserOpened`; the human's "Choose file" opens the workbench's own file browser and the confirmed path goes through `resolve_file_chooser`, while the Agent attaches files with `browser_upload`; cancelling sends an empty list |
| `<select>` popup | `probe_select_hint` on hover, then the panel's own list; `select_menu_at` / `choose_select_option` apply the choice and dispatch `input` + `change` |
| Clipboard | Ctrl/Cmd+C reads the selection with `selection_text` and writes the system clipboard; Ctrl/Cmd+X does the same before letting the page cut, so the text is not stranded in Chrome's clipboard; Ctrl/Cmd+V types the system clipboard into the page with `Input.insertText`; Shift/Alt combinations stay with the page |
| Downloads | denied by default; when allowed, `Browser.setDownloadBehavior` is `allowAndName` into the runtime's own directory and `Browser.downloadWillBegin` / `Browser.downloadProgress` rename the guid to the sanitized name. Both events are browser-level, so they are dispatched *before* the session-id early return in the event pump. The panel renders `Download` events as a popup with a progress bar and the saved path, plus a folder button that reveals the directory the event carries (`BrowserDownload::directory`, created on demand) and a close button; a refused save (events stay on under `deny`) becomes a `Blocked` row plus a notification |
| Permissions, HTTP auth | denied by Chrome itself (see Security rules) |
| Agent control | a page the Agent drives (or has paused) floats a large play/pause button in the frame's bottom-right corner with an animated bloom, drawn from two blurred shadows; it is hidden where no local service can pause the Agent, and while a dialog or file chooser card is up. The tab strip draws the operating Agent's own mark in that Agent's own colors — the browser tab names its Agent session, the client's session list names the Agent, and `agent_brand_icon` keeps the logo's brand colors — falling back to the generic robot only when the client cannot name the Agent. Whether the Agent is driving is the pause control's business, not the logo's |
| Find in page | no browser UI exists, so the panel owns Ctrl/Cmd+F. The chord is claimed before focus is consulted, so the host asks the focused surface first: `CodeWorkbench::open_focused_editor_find` / `open_focused_browser_find` answer for the file or page under the caret, and only a conversation that really has the keyboard opens the session search. `find_in_page` walks text nodes and paints with the CSS Custom Highlight API, never by wrapping hits in `<mark>`: a foreign node inside a framework's tree makes its next render throw. The active hit is marked with one attribute because Chrome will not scroll to a bare range |
| Mouse cursor | a frame carries no cursor, so `cursor_at` reads `getComputedStyle(el).cursor` at the hovered point and the panel maps it onto a native shape (`cursor_style_for`). Throttled to one probe per round trip; a keyword the platform cannot express falls back to the arrow |
| Frame quality | JPEG 80 by default; the panel's HD toggle restarts the screencast as lossless PNG (`BrowserCaptureQuality`). The choice is a preference, so the panels follow each other and it survives a restart |

The `<select>` probe runs on hover rather than on click on purpose: a click that
waited for a round trip would reach the page after its own release, and Chrome
would never synthesize the click.

Two input translations are easy to get wrong and are pinned by tests:

- **The wheel sign differs.** GPUI reports a positive `y` when the user scrolls
  *up* (its own list tests simulate scrolling up with `+100`); the DOM, which
  `Input.dispatchMouseEvent` follows, scrolls *down* on a positive `deltaY`.
  `wheel_delta_cdp` flips both axes and converts line deltas first. Passing the
  GPUI value through inverts every page.
- **A line delta is worth 40 CSS pixels, not a text line.** Every desktop
  backend reports a wheel notch as three lines (X11 and Wayland's
  `SCROLL_LINES = 3.0`, Windows' `WHEEL_DELTA` converted through the system's
  lines-per-notch), while Chromium's own step is
  `cc::kPixelsPerLineStep = 40` — so one notch is 120 px in Chrome.
  `WHEEL_LINE_STEP` must stay 40: scaling by a line of text (16 px) made a notch
  travel 48 px, and the panel scrolled visibly shorter than the system browser.
  Precise pixel deltas from a trackpad pass through untouched.
- **A move must say which buttons are held.** CDP's `buttons` mask is what turns
  a `mouseMoved` into a drag; without it a scrollbar drag, a text selection, a
  slider and an HTML5 drop all die at the first move. `BrowserInput::MouseMove`
  carries the mask, filled from `MouseMoveEvent::dragging()`.
- **Space and Enter are keys *and* characters.** A `rawKeyDown` produces no
  character at all — a space never reached a text field and Enter never broke a
  line in a textarea — so `key_input` sends them as `keyDown` with the text
  Chrome would have generated (`page_key_text`), and the panel claims the
  keystroke so the platform's text path cannot insert it twice. Other printable
  characters still travel the text path only. F5/Ctrl+R reload, Ctrl+L focuses
  the address bar, and Ctrl/Cmd+C/X/V are the panel's (`browser_command`,
  `clipboard_command`).

## Importing a real profile's login state

Settings → Browser can copy a local Chromium-family profile's cookies and
localStorage into the isolated profile, so the Agent opens sites the reader is
already signed in to. This is the one place the runtime reads a browser profile
that is not its own, and every part of it is bounded by that fact.

- **Explicit, user-only, one-shot.** The import runs only from the settings card
  the reader clicks; it is not a tool, it is not on the MCP surface, and no
  Agent can trigger it. It copies state once — it never shares, mirrors or
  writes back the source profile, and nothing is re-read later.
- **The source is read, never opened.** Cookies are read by launching a
  throwaway browser against a *copy* of the profile (`Local State` plus the
  cookie store, under `<home>/browser/import/<id>/`). Chrome performs its own
  decryption, which is why this works on every platform and version — on
  Windows it is also the only way past App-Bound Encryption, where no
  third-party decryptor can read the values. localStorage is read from a copy of
  `Local Storage/leveldb` with `rusty-leveldb`; Chrome's record format is
  `_<origin>\x00<encoding><name>` with `<encoding><value>`, where `0` is UTF-16
  and `1` is one byte per character.
- **The staging tree never outlives the call.** It holds a copy of the reader's
  cookie store, so it is deleted on success and on failure, and a new import
  sweeps whatever a killed run left behind.
- **`DOMStorage.setDOMStorageItem` needs a document.** Chrome answers
  `Frame not found for the given storage id` for an origin no frame has loaded,
  so localStorage is restored per origin: a hidden tab loads the origin once and
  seeds it from a `Page.addScriptToEvaluateOnNewDocument` script, which runs
  before the page's own scripts and therefore restores a session a site reads at
  boot. The script reports how many entries it wrote, and that count is the
  import's evidence; an origin that never commits, a third-party partition
  (`origin^nonce`) and a `chrome-extension:` origin are counted as skipped
  rather than silently dropped. The hidden tab is created the way `create_tab`
  creates one (`creating_targets` guard, `ignored_targets` entry) so the panel
  never adopts it, and it is always closed.
- **Counts cross every seam.** A cookie value is a live credential: it never
  reaches a `Debug` impl, a log line, the audit table, the transport payload or
  interface copy. `BrowserLoginImportReport` and `BrowserDataClearReport` are
  counts, and `ExportedCookie`/`ExportedStorage` keep their payloads out of
  `Debug`. The ledger row records browser family, profile directory and counts
  with empty session/tab ids, because the action belongs to the profile rather
  than to a tab.
- **Clear is one directory.** The browser is stopped first (Windows will not
  delete open files) and `<home>/browser` is removed, which covers profiles,
  imported state, caches and any staging tree. `stop_browser` deliberately does
  not latch `shutting_down`: the next tab starts a fresh browser, so clearing is
  not a shutdown.
- **Desktop and server only.** The reader is behind the `profile-import` cargo
  feature, which `vibex-desktop-runtime` enables. The mobile client compiles
  `vibex-browser` through `vibex-backend` and has no browser panel, so it must
  not gain SQLite's bundled C library and a LevelDB reader for nothing. On a
  paired remote runtime the settings rows are disabled: the profile to import
  from lives on the runtime host, not on the client.

`crates/browser` carries the tests: the pure parts (storage key/value decoding,
partitioned-cookie mapping, path-component validation, `Debug` redaction) plus
live tests that build a source profile with a real browser and assert the
round-trip — cookies and localStorage read back, then written into a service's
isolated profile and read back out of it. A machine without a browser is the
only reason those may skip.

## Approvals

Domain approval reuses `PermissionRiskCategory::Network` and the existing
permission card; no new risk variant is introduced, because that would force
edits to the exhaustive risk-label matches on desktop and mobile.

Two facts the browser layer has to handle itself:

- The runtime keeps **no permission policy store**, so "always allow for this
  session" is remembered by the browser layer.
- Pending permissions have **no global expiry**. The browser card therefore
  carries its own TTL and denies on timeout.

## Tool tiers

| Tier | Audience | Content |
| --- | --- | --- |
| Coarse | weak models | one call does a whole job (`browser_open_and_read`, `browser_click_by_name`) |
| Fine | strong models | full observe/find/click/fill/press surface |
| Visual | multimodal models | fine plus screenshots and visual regression |

Extend `AGENTS_ACCEPTING_IMAGE_TOOL_RESULTS` only after confirming an agent
forwards image content from a tool result, and say so in the commit.

## Testing

`crates/browser` carries the unit tests for the parts that fail silently or
dangerously: reference lifecycle, URL classification and path authorization,
CDP framing, tool tiering, audit transparency and Playwright mapping. The GPUI surface
covers coordinate conversion and decode layout. `apps/desktop` exposes an
`EmbeddedBrowserContractProbe` (`--probe`) asserting that degradation stays
explicit, the tier ladder is monotonic, the frame drop is present, and audited
records carry the page content and form value they acted on.

`cdp::tests` pins the framing rule of invariant 11 against both transports: a
real websocket server must receive one JSON text frame with no NUL, and a pipe
pair must receive a NUL-terminated one. `process::tests` pins that an endpoint
file written before the launch is not this launch's (invariant 12), and
`discovery::tests` pins that a browser which never answers `--version` is killed
at the deadline — and that Windows never starts one to find out.

**A machine without a browser is the only reason a browser test may skip.**
`BrowserError::is_browser_missing` is the one predicate for that, and every other
failure panics: the integration tests used to swallow any error from
`ensure_session` as "no usable browser", so a transport that could not open a
single tab read as a machine that had no Chrome. That is how the Windows
transport shipped broken, and `page_tabs` now also carries the restart case — a
second service on the same profile directory has to open a tab after the first
browser was killed — because it is the only test that covers the leftover
endpoint file.

`preview::tests` pins the local preview server's boundary the same way: a page
and its sibling stylesheet are served through one capability URL, a directory
request opens its `index.html`, spaces and non-ASCII names round-trip, and
traversal, dotfiles, a wrong token, a symlink leaving the directory and a file
over the size cap are all refused — with the refusal asserted to be a bare 404
that carries none of the file's content. `apps/desktop` covers the wiring:
opening a page in the file tree creates a browser tab and starts exactly one
server per directory, reopening it comes forward instead of making a second tab,
closing the last tab stops the server, and a tab restored from a saved layout is
served again from its file rather than navigated at the dead port.

The CI browser smoke (`.github/workflows/ci.yml`) runs on `ubuntu-latest` and
`windows-latest` for the same reason: Windows is the only platform whose CDP
transport is the loopback port, and the job exists so that path is exercised
under its own name.

`browser_transport::tests` guards the executor seam described in invariant 10:
one test polls runtime-bound work (a process spawn plus a timer) from a thread
with no Tokio context, and one opens a real session and tab through
`LocalBrowserTransport` from such a thread. That second one skips when detection
finds no browser at all — the environment where the whole feature is explicitly
unavailable — and is the regression test for the first-click crash.

`panel_tools` waits for its fixture page to reach the accessibility tree instead
of sleeping a fixed interval: the tree is built a frame or two behind layout, and
with four browsers starting at once the name lookup of `browser_click_by_name`
otherwise ran before the link it was looking for existed there.

`process::tests` pins the launch-time proxy decision (invariant-adjacent, see the
Security rules): `all_proxy` alone or beside one scheme variable becomes a
`--proxy-server` flag, `all_proxy` beside both scheme variables is dropped, and
an http-only environment is passed through untouched. The decision is a pure
function of a lookup closure, so the tests never touch the process environment
that other tests share.

The same live test also covers the shell fallbacks, because each of them is only
real against a browser: the page's own selection comes back through
`selection_text`; a rendered `<select>` is found by point, its options read, a
choice applied and read back; a 401 settles the tab instead of hanging it; and
geolocation resolves to a denial. Downloads are covered there too — an allowed
one reports progress and the path it landed at, a refused one is announced as
`Blocked` with nothing written — and a chosen file is handed to the page's
`<input type=file>` through `resolve_file_chooser`. `browser_surface::tests`
holds the pure parts — which keystrokes mean copy, cut and paste, which keys
carry a character, the browser commands a page never sees, how close a click
must be to a probed point, dialog cards and download rows belonging to their own
tab. `code_workbench::tests` pins the find chord reaching the focused editor or
browser panel and staying with the conversation when neither holds the keyboard.
`management::tests` and `desktop-runtime` pin the per-Agent delivery copy, and
`desktop-model` pins that an old UI-state file reads as "notice not accepted".
