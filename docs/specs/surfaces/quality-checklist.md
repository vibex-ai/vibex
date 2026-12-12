# Surface Quality Checklist

Frontend quality means native desktop (`apps/desktop` on GPUI), native mobile
(`apps/mobile` + `crates/vibex-mobile-ui` on `nsh`), and the terminal client
(`apps/tui`) operate against the same Vibex domain contract while presenting the
right amount of control for each form factor.

Validation gates: `pnpm check`, `pnpm check:mobile-native`, and `cargo test`
suites in the owning crates.

Detailed surface contracts live in:

- [Desktop Components](./desktop-components.md)
- [Desktop Composer & Sidebar](./desktop-composer-sidebar.md)
- [Desktop Styling & Themes](./desktop-styling-themes.md)
- [Desktop Surfaces](./desktop-surfaces.md)
- [Desktop Lifecycle](./desktop-lifecycle.md)
- [Timeline Presentation](./timeline-presentation.md)
- [Mobile Native](./mobile-native.md)
- [Local Workbench Services](../runtime/local-workbench-services.md)

## Review Checklist

- UI renders Vibex timeline and capability types, not raw provider SDK payloads.
- Wide desktop screens follow the GPUI Desktop workbench model; compact and
  mobile screens recompose the same domain components.
- The native mobile client remains a remote client and never runs a local
  Agent/Git/PTY/filesystem.
- Permission, Plan, Tool call, Diff, and command cards are collapsible.
- Destructive remote actions require clear confirmation.
- Dark mode is implemented for every new screen, and curated themes stay
  readable in both light and dark appearances.
- Loading, empty, streaming, error, reconnecting, and permission-pending states
  are handled without layout jumps.
- Components are keyboard accessible where interaction exists.
- Rendering that pauses itself because the window is inactive (paused repeating
  animations, skipped repaints) is an opt-in appearance preference, never an
  unconditional default: it saves power, but it freezes the window the user
  returns to. Record the preference in `AppearanceUiState` and apply it through
  `theme::apply_appearance`.
- Per-frame work in a list does not scale with the selection. A derived value
  the rows share — a drag payload, a batch command's state, a scope comparison —
  is resolved once for the frame and keyed by the scope those rows share, never
  once per painted row. A per-row resolution that rebuilds a projection costs
  `rows x selection x projection` and drops a large multi-selection to
  single-digit frame rates.

## Responsive Requirements

Desktop:

- Left navigation, central workspace, right rail.
- Collapsible panels.
- Split panes and tabs.
- Integrated editor, Git, terminal, and Agent views.
- Management panels rendered inside the central work area must size against the
  available panel width, not just window-width breakpoints. In the three-column
  workbench, an open right rail can still leave a form column too narrow at wide
  window widths; keep dense forms stacked until the measured container width can
  comfortably hold multiple columns.
- Settings rows decide stacked versus inline from the **page** width, not the
  window width. The navigation turns vertical at
  `SETTINGS_VERTICAL_TABS_MIN_WIDTH` and costs the page
  `SETTINGS_NAVIGATION_WIDTH`, so a window wide enough for an inline row can
  still hand it a page that is not: at 768px the page drops from 595px to
  340px. `settings_page_width` is the shared measure and
  `SETTINGS_ROW_INLINE_MIN_PAGE_WIDTH` is the point below which rows stack.
- An inline row owes its label column `SETTINGS_ROW_LABEL_MIN_WIDTH` and gives
  the value the rest, so the value column must stay shrinkable. `flex_none` on
  that column lets one long value take the whole row: the label wraps one
  character per line and the value paints outside the panel.
- A text child of a GPUI flex row is measured as a single unbreakable line
  however narrow the row is, because its min-content size answers with the
  full-line size. Text that has to wrap belongs in a `min_w_0().flex_1()` box or
  a block container, which hands it a definite width; a flex item left on
  `flex-basis: auto` keeps its one-line width and overflows the column it was
  given.

Native mobile:

- Single-column list-to-detail flows.
- Bottom or thumb-accessible action bars.
- Compact timeline cards.
- Permission approvals optimized for quick review.
- GUI Agent timeline content remains primary; terminal data is shown only in the
  shared terminal surface when the session exposes it.

## Test Expectations

Add tests or headless UI coverage for:

- Timeline card rendering by event kind.
- Permission approval and denial flows.
- Reconnect state and timeline catch-up UI.
- Provider injection preview redaction.
- Git diff and destructive action confirmation.
- Mobile layout for session detail, Git changes, terminal, and Provider switch.
- Dark mode snapshots or visual checks for major screens.

## Performance Expectations

- Virtualize long session timelines, file trees, Git diffs, and terminal output
  where needed.
- Keep terminal output rendering buffered and throttled.
- Paginate history and large timeline fetches.
- Render code never probes the filesystem, the environment, or `PATH`. A panel
  that needs a machine fact — installed editors, available shells, font files —
  reads a value probed once per process, warmed from the background executor at
  startup, not recomputed per frame. The Files panel header asking `PATH` for
  sixteen editors on every frame was thousands of `is_file` lookups on Windows
  (`PATHEXT` multiplies each program by a dozen names), about 60 ms per frame,
  and it read as the panel hitching the moment it opened.

## Accessibility Expectations

- Command palette, pairing dialogs, permission dialogs, and settings modals must
  support keyboard navigation and focus management.
- Cards with disclosure state need accessible labels and state.
- Approval buttons must include text labels.
- Color cannot be the only signal for provider health, Git status, or security
  warnings.

## Anti-Patterns

- Do not build provider-specific chat UIs.
- Do not hide failed reconnect or stale timeline state from the user.
- Do not make dark mode depend on one global inversion hack.
- Do not expose destructive actions as swipe-only or hover-only interactions.
