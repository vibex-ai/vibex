# Component Guidelines

Vibex UI components must make Agent activity, local workspace state, and remote
approval flows readable across desktop and mobile. `apps/desktop` is the only
visual, interaction, and information-architecture baseline.

Current evidence: [Architecture Baseline](../guides/architecture-baseline.md), GPUI Desktop source, and
source-bound GPUI parity evidence.

React/Tailwind/shadcn/Radix sections retained below are historical evidence from
deleted legacy apps, not maintenance contracts. Their paths, APIs, and test
instructions must not be used to build current GPUI components.

## Layout Components

PC desktop uses a multi-panel workbench:

- Left navigation for projects and conversations.
- Central area for Agent chat, editor, terminal, or integrated workspace tabs.
- Right rail for files, Git, details, or contextual panels.
- Collapsible sidebar, file panel, Git panel, and terminal panel.
- Split panes and tab navigation.

Compact GPUI shells use single-task list-to-detail navigation:

- Host/device list.
- Project list.
- Session list.
- Session detail.
- Permission approval.
- Files, Git, terminal, Provider settings, and system settings.

Keep layout state explicit and serializable enough for persistence or restore.

### Compact Right Rail

The mobile right rail (`crates/vibex-mobile-ui/src/screens/session/tree.rs` and the
workspace panels in `crates/vibex-mobile-ui/src/screens`) is the drawer that hosts
Files, Git, and Terminal. It owns its entire header, and the drawer that carries
it must not draw a second one: a duplicate title row costs a phone a whole band
of height to repeat the tab that is already selected, and it leaves two controls
claiming to be the way out.

- **One header row.** The surface switch is a strip of text tabs plus the close
  control. The selected tab carries the only fill in the row (`row_active_bg`)
  and the only semibold weight; the others recede to `text_muted`. A count (open
  changes, running terminals) rides beside its label in mono micro type instead
  of a coloured badge, so it reads as part of the word rather than as an alert.
  Do not put the tab strip in a horizontal scroller: that axis belongs to the
  drawer's own close swipe.
- **At most two chrome rows per surface.** One context row (the branch and its
  totals, or the commit query) and one filter row (the mode switch and the
  actions that belong to the mode). Every extra band is a row of content the
  reader loses on a phone.
- **One primary action per surface.** It is filled with `primary()` and is the
  only filled control on the rail. Everything else is either a bare glyph target
  (`toolbar_icon_button`) or a filled pill (`chip_action`); avoid framed,
  bordered buttons in rail toolbars, because a row of five equal boxes has no
  hierarchy left to show.
- **Touch targets.** Every navigation and action control clears
  `theme::TOUCH_TARGET` (44px) on its own; a control that cannot, such as the
  half of a segmented track, must sit inside a 44px track. Rows are taller than
  their controls (52px against 44px) so the padding stays ink, not hitbox.
- **List rows are inset cards.** File, change, and commit rows carry a
  `TREE_ROW_INSET` horizontal inset and a rounded fill, so a selected row reads
  as a card under the pane's border instead of a full-bleed band. Any absolute
  child (a tree guide rail) subtracts that inset to stay aligned with the rows
  above it.
- **Statuses are tinted pills, not bordered chips.** A change status fills
  `color.opacity(0.18)` behind `color` and shows the one-letter code; additions
  and deletions sit in fixed-width mono columns so magnitudes compare down the
  right edge.
- **Empty panes say one thing, centred.** `empty_state(icon, label)` centres a
  glyph and a sentence in the space the content would have filled;
  `centered_pane_state` does the same for an absolutely positioned surface such
  as the terminal grid. A message in the top-left corner of an empty pane reads
  as a mistake.
- **The rail reports, the app animates.** The drawer belongs to `MobileApp`, so
  the rail's close control calls a handler installed through
  `MobileWorkbench::set_close_handler` rather than touching drawer state. A
  source contract asserts the app installs it, because a close control that
  reports to nobody is a dead button.

### Top Bar Critical Actions

Top-bar actions that open core surfaces, such as mobile/Web pairing and
settings, must remain reachable at narrow desktop widths. Keep these controls
outside the shrinkable title/path/status content flow, usually by anchoring them
to the right side next to native window controls and reserving matching
right-side padding on the draggable/title region.

Do not hide critical top-bar actions with breakpoint-only classes such as
`hidden ... min-[860px]:flex`. Non-critical badges may hide first, but the
buttons that open pairing, settings, or other primary workbench controls should
stay visible.

Icon-only top-bar controls and right-rail activity/plugin buttons should expose
a shadcn/Radix tooltip whose text matches the button's accessible title or
`aria-label`. For right-edge activity bars, place tooltips on the left side so
they remain visible inside the workbench viewport. Keep these icon-button
tooltips subtle and arrowless; the label text is the affordance. Icon-button
tooltips should wait about one second before opening so rapid button scanning
does not create visual noise, and they should close immediately when the pointer
leaves the trigger rather than staying hoverable and covering adjacent buttons.

The same contract applies to native GPUI controls. A `gpui_component::Button`
with a visible `.label(...)` uses that label as its AccessKit name. An icon-only
button may use `.tooltip(...)` as the accessible-name fallback, and the rendered
button must project the resolved value through `aria_label`; giving the floating
tooltip itself `Role::Tooltip` does not name its trigger. When both are present,
the visible label wins so explanatory tooltip copy cannot replace the command's
short accessible name.

### Documentation Help Buttons

A surface that needs a help affordance uses `gpui_ext::docs_help_button(id,
label, url)` rather than composing its own glyph button. The helper owns one
geometry (a 24px ghost target with a 14px `circle-question-mark` child, matching
the panel headers around it), sets `label` as both tooltip and AccessKit name,
and passes the URL through `validate_external_open_url` before the platform
opens it. Documentation pages live as `DOCS_*_URL` constants in the same module
so a domain change is one edit, and the glyph stays a child rather than
`Button::icon` so the frame owns its size. `gpui_ext` tests assert every docs URL
passes the external-open boundary and that the glyph is in the asset bundle,
because an unregistered icon path renders as nothing with no error.

### Icon Assets

`gpui_kit_assets::IconName` names the whole Lucide catalog, but the app registers
only the crate's default bundle (`default-icons.txt`) plus its own `VIBEX_ASSETS`.
A variant outside that bundle — `IconName::Funnel`, for example — resolves to a
path nothing embeds, so the button draws an empty frame with no error and no
placeholder. Reach for a kit variant only when it is in the default bundle;
otherwise add the SVG to `apps/desktop/assets/icons`, register it under
`icons/vibex/` in `apps/desktop/src/assets.rs`, and ask for it with
`Icon::default().path(...)` like the rest of the workbench does.

A new SVG also changes the reviewed icon tree: update `expectedFileCount`,
`treeSha256`, and the provenance counts in `docs/licenses/desktop-policy.json`,
then regenerate with `node scripts/check-licenses.mjs --write`.

### Window Caption Controls

The workbench draws its own minimize/maximize/close buttons only when it owns the
caption. The decision is one platform policy in `apps/desktop/src/app.rs`
(`resolve_window_controls`); the title bar only renders what that policy returns.

- macOS keeps its AppKit traffic lights, so the workbench draws nothing.
- Windows keeps the right-hand trio. GPUI maps those buttons to system hit areas
  (`WindowControlArea`), so the system runs the command, owns Snap Layouts, and
  keeps the native title-bar double click.
- Linux draws caption buttons only when the compositor negotiated client-side
  decorations. A compositor that answers `xdg-decoration` with `SERVER_SIDE`
  (Hyprland does) owns the caption, and painting a second one duplicates it.
- Web has no window to control and draws nothing.

For a client-decorated Linux window the desktop's own layout decides which
buttons exist and which edge they sit on: read GTK's `gtk-decoration-layout`
(`appmenu:close`, `:minimize,maximize,close`) instead of hard-coding the GNOME
order, fall back to the right-hand trio when the value cannot be read, and honor
a layout that names no caption button as "no buttons". Drop buttons outside the
window's advertised capabilities (`Window::window_controls`); closing always
survives.

Caption buttons render in `window-controls-left` / `window-controls-right`
clusters that sit outside the `WindowControlArea::Drag` region, and each button
stops mouse-down propagation so pressing a caption never starts a window move.
Every button carries the localized tooltip as its `aria_label`, and the maximize
button swaps to the restore glyph while `Window::is_maximized()` is true.

### The window title still names the application

A client-drawn title bar does not remove the system title. Windows labels a
taskbar button with its window title, so a workbench window that opens with
`TitleBar::title_bar_options()` (whose `title` is `None`) shows the icon alone:
the button has no name, and hover previews are blank too. The desktop therefore
opens the workbench with `vibex_desktop::workbench_titlebar(application_id)` —
the component's client-drawn options with `title` set to the channel's product
name (`Vibex`, `Vibex RC`, `Vibex Preview`). The same helper names a workbench
window the tray restores, since that is a new platform window and starts without
a title again. `vibex_desktop::titled_titlebar` applies the same defaults to a
window with a name of its own.

- Every top-level window owns a taskbar button, so every one of them needs a
  title: the computer-use panel and its floating strip, and the detached editor,
  name themselves rather than inheriting an empty caption.
- The name comes from the channel identity, not from a hard-coded string, so a
  preview build does not claim the stable application's name.
- Setting `title` keeps the other `TitlebarOptions` values: `appears_transparent`
  is what makes the caption client-drawn in the first place.

### The native appearance follows the theme

A window that keeps AppKit's traffic lights also keeps AppKit's window border,
and AppKit paints both from the application's effective `NSAppearance` rather
than from the pixels a surface happens to paint. In the unfocused state that
tone is a dimmed neutral the system derives itself, so a light theme left on a
dark Mac hands macOS a dark-mode chrome against a light title bar: the inactive
lights come out near-white and read as gone until the window is focused or
hovered. No amount of layout, `traffic_light_position`, or repaint work changes
that — the buttons are drawn, in the wrong tone.

`theme::apply_appearance` therefore pins the native appearance to the theme
before it resolves the mode (`pin_native_appearance` → `App::set_window_appearance`):
`Light` and `Dark` state their own side, and only `System` clears the override so
AppKit follows the OS. Two rules keep it honest:

- Pin *first*. `Theme::sync_system_appearance` reads the window appearance, so an
  override left over from the previous theme would be read back as the system's
  own choice.
- Republish only on change. The appearance pass runs on every theme edit and
  every window bind, and in `System` mode from the appearance observer itself;
  publishing `NSAppearance` posts AppKit notifications that bring that observer
  back around, so an unchanged value is a no-op behind a process-wide tag.

This is a native-chrome rule, not a palette one: it changes nothing about the
surfaces the workbench paints, and it is a no-op on platforms whose
`set_window_appearance` does nothing (Linux, Windows).

### Floating window chrome

`render_title_bar` is an overlay, not a layout row: it is positioned against the
window (`absolute().top_0().left_0().right_0()`) and paints above the shell but below
overlays. Every column that must not underlap it reserves `TITLE_BAR_HEIGHT` at its
top — the inline sidebar, the workbench column, the preview and right-rail panels,
and the activity rail — so a panel reads as a column under the bar instead of a
surface behind it, while every column keeps its full height.

The strip splits its treatment at the sidebar seam. The workbench end (the main
segment and the right cluster) paints the chrome surface and the closing hairline,
which is a child of the bar rather than a border so it can start past an open
sidebar — a rail that is open runs its own tone and seam up to the window edge, and
nothing separates it from the chrome. The control cluster owns no surface at all:
it keeps only the reserved width (the docked sidebar's width, or the collapsed
width) so the session title stays aligned with the workbench column, and its
controls keep one set of metrics — a square `TITLE_BAR_CONTROL_SIZE` control, a
`TITLE_BAR_CONTROL_GAP` inside a group, a `TITLE_BAR_GROUP_GAP` between groups, and a
`TITLE_BAR_CLUSTER_PAD` inset.

Anything interactive placed in the top `TITLE_BAR_HEIGHT` of a column without that
reservation is covered by the drag region, and a press on it starts a window move
instead of the control's command. A collapsed right rail draws no seam of its own:
the activity strip only adds its divider while the panel it belongs to is open. The
management view's compact sidebar limits read `TITLE_BAR_HEIGHT` too, so the chrome
height lives in one constant.

### Embedded terminal window

A terminal-mode session is not the workbench column: the column frames the Agent's
TUI so it reads as a window set into the app. `render_session_terminal_page` paints
a `SESSION_TERMINAL_FRAME_INSET` gutter in the sidebar tone around
`session-terminal-window`, which clips its contents with the column background and
`SESSION_TERMINAL_WINDOW_RADIUS` corners. `TerminalSurfaceMode::Session` therefore
paints no background of its own (`paints_surface_background` is false): an opaque
grid fill is a rectangle, and it would square off the corners the window cuts. The
surface still keeps its own cell inset (`SESSION_TERMINAL_PADDING`, wider than the
composer's inline inset), so the window's arc never falls on a glyph and the grid
stops short of the frame on all four sides.

The page draws no header. A terminal session's title, Agent and capability state
already ride the title bar and the sidebar row; a second row repeating the title
costs the grid height without telling the reader anything new. Status that has no
home there belongs in the Agent's own TUI, which owns the window's whole body.

A wheel over a program that reports its own mouse state (`modes.mouse_reporting`,
unless shift is held for local scrollback) is forwarded as a mouse report, and that
report must carry the cell under the pointer (`cell_at_position`, with the grid's
middle as the fallback for the insets). A full-screen CLI hit-tests the wheel
against its own layout: the transcript scrolls under the pointer and the header
does not, so reporting every wheel at (0, 0) lands on the header and the reader
sees a terminal that will not scroll.

### GPUI Button hover ownership

The kit's `gpui-component` `Button` renderer owns the enabled/unselected hover
style. Do not call GPUI's generic `InteractiveElement::hover` directly on a
`Button`: the caller populates the base element's hover slot, then `Button::render`
tries to populate the same slot and GPUI panics with `hover style already set`.
Use a built-in `ButtonVariants` style and shared theme tokens. Use `.on_hover(...)`
only when an event callback is required; it does not replace the visual hover
contract. If a genuinely new visual variant is needed, express and test it through
the component variant API or a dedicated semantic control instead of stacking a
second generic hover refinement.

Wrong:

```rust
Button::new("preview-pane-new")
    .ghost()
    .hover(|style| style.bg(cx.theme().background))
```

Correct:

```rust
Button::new("preview-pane-new").ghost()
```

Regression coverage must render the enabled, unselected control through a real
GPUI fixture because compile-only and model tests do not execute `Button::render`.
The Code Workbench source contract additionally rejects a direct hover override on
its preview-tab add button.

### GPUI Entity update reentrancy

An entity update callback must not synchronously update the same entity through
another handle. GPUI panics when an `Entity::update` for `FoundationSettings`
(or any other view) is re-entered, including when a sibling workbench callback
publishes a result back to that view. Defer the cross-entity update until the
current effect cycle completes:

```rust
let settings = self.settings_view.clone();
cx.defer(move |cx| {
    let _ = settings.update(cx, |settings, cx| {
        settings.operation_note = note;
        cx.notify();
    });
});
```

Keep local state mutations inside the active callback; only the hand-off to a
currently-updating entity needs to be deferred.

The direction matters less than the lease: a view handing work back to the
workbench hits the same panic when the workbench is the entity already on the
stack. `FoundationSettings::activate_settings_section` is reached from callbacks
that run inside `VibexWorkbench::update` (the sidebar's More menu opens the
archived page, the General page's Manage button does the same, and the command
palette switches sections), so every section that touches the workbench defers
that touch instead of performing it inline: the archived list loads through
`request_archived_sessions_load`, the storage probe through
`request_storage_usage_probe`, and the About update check through
`request_about_update_check`. A reading call is not exempt — a leased entity
panics on `read_with` too, and `WeakEntity::read_with(..).ok()` does not turn
that panic into an `Err`.

### GPUI Cached Views Take Their Size From the Cache Style

`AnyView::cached(style)` / `Entity::cached(style)` lays the view's root out at
`style` alone: the cached subtree is not measured, so its content cannot size
it. A view cached with only `w_full()` gets no height, and whatever it paints
overlaps the elements after it. Give a cached view a style that fixes both
axes, or embed the entity uncached (`.child(entity)`) and let its content size
it. Caching does not shorten an animation either: a view's
`window.request_animation_frame()` marks every ancestor view dirty, so the
parents re-render each frame regardless.

When a view draws between nodes that ordinary layout places — wires between
cards — measure instead of hard-coding geometry: give each node an absolutely
positioned `canvas` whose prepaint records its bounds into shared state, and
let the drawing canvases read those bounds in their paint closure. Prepaint
runs for the whole tree before paint, so the drawing always matches the frame
it is painted in (see `management/provider_workspace/route_stage.rs`).

### GPUI Dialog Input Lifetime

A `window.open_dialog` builder is evaluated again on every repaint of the view
that renders the dialog layer, and the workbench repaints often. An
`Entity<InputState>` created inside the builder is therefore replaced on each
rebuild: the text resets to its default value and the focus handle the user is
typing into disappears, which reads as an input that cannot be edited at all.

Create the input entity once before `open_dialog`, move it into the builder, and
request focus from `window.on_next_frame` because the dialog's focus trap claims
focus while it mounts. Select the current value so typing replaces it rather
than appending to it:

```rust
// Wrong: a new entity on every dialog repaint.
window.open_dialog(cx, move |dialog, window, cx| {
    let input = cx.new(|cx| InputState::new(window, cx).default_value(current));
    dialog.child(Input::new(&input))
});

// Correct: one entity, focused after the dialog mounts.
let input = cx.new(|cx| InputState::new(window, cx).default_value(current.clone()));
let input_for_focus = input.clone();
let selection_end = current.len();
window.open_dialog(cx, move |dialog, _window, cx| {
    dialog.child(Input::new(&input))
});
window.on_next_frame(move |window, cx| {
    input_for_focus.update(cx, |input, cx| {
        input.set_selected_range(0..selection_end, cx);
        input.focus(window, cx);
    });
});
```

A dialog that can reject its input must surface the reason inside the dialog.
Notes rendered on the page behind a modal are occluded, so a rejected value
looks like an unresponsive control. The exception is a rejection raised while the
dialog is still open for a correction that is not tied to a field: route it
through the notification layer, which stacks above every dialog.

A mobile overlay sheet that exists to be typed into — a rename, a new-project
path — follows the same rule from the other side: focus its field and call
`crate::platform::show_keyboard()` when the sheet opens. The mobile app keeps its
kit input entities for the lifetime of the app, so the failure is not a replaced
entity but a sheet that opens with the caret nowhere: the first keystroke is lost
and the user has to tap the field before the keyboard appears.

### Mobile Terminal IME Sink

The phone's keyboard only ever commits into a real text field, so the mobile
terminal renders an invisible one behind the grid and forwards every edit to the
PTY. Two rules keep that sink honest, and both were learned from a Backspace
that deleted one character and stopped:

- **Seed the sink, never empty it.** A Backspace is computed by the keyboard
  from the document it is bound to. On an empty field the deletion removes no
  character, no change is emitted, and the key never leaves the phone. The sink
  therefore holds one space in front of the caret (`TERMINAL_SINK_SEED`), and
  every keystroke is read as the difference between the value it held and the
  value it holds: appended text is typed, a truncated value is one DEL per
  removed character.
- **Re-seed in the change handler, not on the next paint.** Refilling on paint
  leaves the field holding the previous keystroke while the next one arrives; a
  fast or held Backspace then edits text the terminal never saw, and the diff
  drops it. `InputState::set_value` is the kit's silent write — it does not emit
  `InputEvent::Change` — so re-seeding from inside the change handler cannot
  re-enter it.

The same applies to any field whose value is a transport for keystrokes rather
than something the user reads back.

### Light Hints

Transient feedback that answers an action the user just took — a link copied, a
device paired, storage cleared, a setting rejected — is a light hint and must be
shown on the workbench's hint layer (`hint_layer::push`). Do not hand-roll a
banner, strip, or colored box in the page for it.

The reasons are the ones the layer already solves: the hint stacks above sheets
and dialogs, it auto-hides, it is click-dismissable, and a hint pushed with the
same `.id::<T>()` replaces the previous one instead of stacking duplicates. A
page banner has none of that and needs the page to remember to clear it on the
next action. That the hint clears a dialog backdrop is not free — it comes from
the layer's deferred priority, so read "Overlay Layer Z-Order" before moving or
re-mounting the layer.

```rust
struct GitMutationNotification;

Theme::global_mut(cx).notification.placement = Anchor::TopCenter;
hint_layer::push(
    window,
    hint_notification(NotificationType::Success, message)
        .id::<GitMutationNotification>()
        .autohide(true),
    cx,
);
```

Rules that keep the pattern consistent:

- Build every hint through `hint_layer::hint_notification`. It carries the
  message the card paints, and the card carries the one icon button that copies
  that message whole, or the hint's `.copy_text` when it has one. A hint built on
  the kit's `Notification` instead shows text
  the kit paints as plain, unselectable, uncopyable content — including the error
  text the user most often needs to paste somewhere else — and brings back the
  close button the card deliberately does not have. A source contract in `app.rs`
  rejects the kit's card in every file that raises hints, so a new hint cannot
  regress to a message with no way out.
- Set `Theme::global_mut(cx).notification.placement = Anchor::TopCenter` before
  pushing, and give each hint family its own private zero-sized id type so
  unrelated hints do not replace each other.
- One failure is one card. When the same failure reaches the workbench along
  several paths — a failed turn is the error item on its timeline and also the
  send that was waiting on it — every report pushes the same hint, keyed to its
  subject with `.id_for::<T>(key)` (`agent_failure_hint` keys to the session). A
  different session's failure keeps its own card.
- A failed send reports where its account belongs (`report_send_failure`). The
  runtime records a failed turn in one step — the error item and the session's
  move to `AgentSessionState::Error` — so the snapshot read after the send says
  whether it ended a turn: `Error` with a newer `updated_at_ms`. Such a failure
  joins the card and never also writes the composer's error strip. A send refused
  before it became a turn left no record, so the strip keeps the reason readable
  until it is dismissed. A new session's first message always lands on the card,
  because the reader may have left the session by then, and that card only turns
  autohide off when the message never became a turn.
- A card may summarize something longer. `.copy_text(details)` hands the
  diagnostics to the copy button, whose label then says it copies details, so the
  card stays one readable line and the raw error can still leave the app. A hint
  that replaces a mounted one with the same id merges what the older one could
  copy, line by line and in arrival order: the reports need not know the same
  things — only the timeline holds the provider's own words — and they need not
  arrive in a fixed order.
- Pick the type from the meaning, not the page: `success` for a completed action,
  `error` for one that failed, `info` for a neutral result, `warning` for one the
  user should look at. Do not paint a failure with a success tone.
- Present the hint from `render` when the producer has no `Window` (an async
  callback or a background task). Keep the pending hint on the owner entity, take
  it in the presenter, and push it inside `window.defer` so the push never
  re-enters the update that produced it.
- Keep a message that is still true on screen as state instead of a hint:
  connection status with a retry affordance, loading and progress lines, and
  persistent error banners with a recovery action are not light hints.
- Keep a validation message inside the dialog or field that rejected the value;
  the notification layer is for results, not for pointing at the control that
  needs correcting.

#### The hint card is the workbench's, not the kit's

`hint_layer` owns the card as well as the layer. A kit `Notification` is sealed:
it always paints a close button in its top right corner, revealed on hover, and
dismisses on a click only when the caller opts in with `.on_click`. A hint is a
message, not a form, so the workbench paints its own card — tone glyph, message,
copy button — on the kit's toast stack and lifecycle
(`gpui_base::{ToastManager, ToastStack}`), which keeps the enter and exit
transitions, autohide, replace-by-id, and hover-pauses-the-countdown behavior.
The card keeps the kit notification's geometry and elevation, and the manager's
durations stay in step with the card's animation because the manager unmounts an
ending hint on its own clock (`hint_motion`).

- The whole card dismisses; there is no second close control. A middle click and
  Escape do the same. Escape works while the keyboard is on the layer (the stack
  is a tab stop and the copy button sits inside it), which is what keeps a hint
  that outlives its autohide — a failed session fork — dismissable without a
  pointer.
- The card is a plain message with no hover-revealed affordance, so nothing has
  to be discovered by pointing at it. Dismissal is never the only way out: the
  card auto-hides unless the hint asked for `.autohide(false)`.
- `.on_click` on a hint is what the press does *besides* dismissing — the
  dev-server notice opens the browser panel that way. The card dismisses first so
  the notice never outlives the answer to it.

The copy button owns two interactions that a hint must not lose, and each one is
covered by a test in `app.rs`:

- A press on the button is also a click on the card, and the card dismisses
  itself on any click. The press stops propagating at the button, so copying a
  message does not take it off the screen before the user has read it.
- A button takes focus on mouse down unless the press is prevented. The kit's
  `Button` prevents it, and the test pins that: copying a hint must leave the
  caret in whatever the user was typing at.

### GPUI Post-Mutation Scroll Timing

When a GPUI action changes text or other content whose layout determines a scroll
range, do not calculate the final scroll target in the first `on_next_frame`
callback. GPUI runs next-frame callbacks before that frame's `draw`, so the first
callback can still observe the pre-mutation layout and clamp the requested offset
against a stale scroll range. Use the first callback as a layout barrier and apply
the cursor or item reveal from a second next-frame callback after the updated
content has been drawn.

Cover this behavior with a real GPUI layout test. The test must perform the content
mutation in the same action order as production, advance both frame boundaries,
and assert that the target range is actually laid out inside the viewport. A
source-string assertion or a test that only checks callback registration does not
prove scroll behavior.

### Overlay Layer Z-Order

Since GPUI Kit 0.7.0 the window root owns the overlay layers: `gpui_base::Root`
— the type `gpui_component::Root` re-exports — mounts the sheet, dialog and
notification layers itself. Application views must not render them:
`Root::render_sheet_layer`, `Root::render_dialog_layer` and
`Root::render_notification_layer` no longer exist, and `Root` no longer exposes
the notification list. Calling `gpui_component::init`, constructing `Root`, or
invoking `window.open_sheet` alone is still not evidence that the corresponding
layer is rendered. Keep sheet state in the window/root owner
(`has_active_sheet`, `close_sheet`) so title-bar buttons, Escape/outside close,
and programmatic startup all observe one overlay.

Mounting order is not z-order. Only inline content paints in tree order: the kit
renders dialogs through `gpui_base::Dialog`, which is a `deferred` draw at
priority `10 + layer`, popups (menus, selects, popovers, `gpui_base::Popup`) at
`POPUP_PRIORITY` (100), and tooltips at 200. The kit's own notification layer is
inline inside `Root`, so a hint left there paints *under* every dialog backdrop
and is dimmed by it.

Any overlay whose content must stay readable over a dialog — the workbench's
top-centered hint layer, for example — therefore has to be deferred at a priority
inside the band it belongs to. The workbench mounts its own as a root plugin:
`apps/desktop/src/hint_layer.rs` registers a `gpui_base::RootPlugin` through
`hint_layer::init`, hosts its own hint list and card, and defers the list at
`HINT_LAYER_PRIORITY` (99). Deliver hints with `hint_layer::push`, not
`window.push_notification`, so they reach that layer instead of the inline one:

```rust
// apps/desktop/src/hint_layer.rs
const HINT_LAYER_PRIORITY: usize = 99;

impl Render for HintLayer {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        deferred(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(self.list.clone()),
        )
        .with_priority(HINT_LAYER_PRIORITY)
    }
}
```

Pick the band from what the surface is for: above the dialog band for transient
feedback that answers an action taken in the dialog, below `POPUP_PRIORITY` so an
open menu or the tooltip under the pointer still wins. Assert the result against
the painted scene (`window.painted_quads()`), not against the element tree: two
layers can sit in the order the root mounts them and still paint the wrong way
round.

Floating sidebars rendered with shadcn/Radix `Sheet` must account for nested
portaled overlays such as `DropdownMenu`. If a sidebar action menu portals its
content outside the Sheet subtree, the Sheet outside-interaction handler should
ignore interactions inside that menu content so opening or using the menu does
not collapse the sidebar drawer. Check both the wrapper event target and Radix
`event.detail.originalEvent.target`, and prefer `DropdownMenu modal={false}`
for action menus inside Sheet content to avoid competing modal focus layers.

Project/session sidebars may collapse session groups per project. Keep the
collapsed project ids in the workbench owner rather than inside one rendered
sidebar instance, so inline sidebar, floating drawer, and hover preview all show
the same expanded/collapsed state. A "collapse all" control should snapshot the
previous collapsed-id set before collapsing every project and restore that
snapshot on the next activation. Use recognizable expand/collapse iconography
for this global control rather than history or generic chevron symbols. Pinned
sessions should keep a persistent inline marker before the session title so the
pin state remains visible when the row action buttons are hidden.

A session-group workspace renders several Agent sessions side by side, and every
pane owns a complete per-session view: timeline, derived projections, scroll and
measurement state, expansions, runtime selection and composer. Focus only moves
the keyboard — losing focus must never stop a pane's timeline from updating or
change what that pane renders. The render pass is not the whole frame, though:
virtual lists and custom elements build their rows during layout and prepaint,
after the workspace already handed the borrowed view back. Code that renders or
measures a pane's rows there has to borrow that pane's own view first
(`with_session_view_for_render` in `apps/desktop/src/app.rs`). Resolving
payloads, expansion state, workspace paths or row heights against whichever view
happens to be borrowed paints the focused session inside another pane and leaves
that pane's layout frozen at its first estimates, which shows up as a timeline
that stops updating and as blank bands between rows. Measurements a pane records
during prepaint belong to the same view, and the transient borrow is
deliberately unweighed so a per-row swap does not re-walk a whole timeline.

The set of sessions that hold a live view is the set of *painted* panes
(`SessionGroupUiState::painted_session_ids`), never the presentation's live
budget (`live_session_ids`, which is focus-ordered and cut to
`SESSION_GROUP_LIVE_PANE_LIMIT` for an Agent-requested layout). A hand-split
workspace is bounded by `SESSION_GROUP_PANE_LIMIT` instead: every pane it paints
owns a complete view and its active tab always renders its conversation, so
moving the keyboard to a sibling cannot evict a view or swap a transcript for a
"select this pane" placeholder. The live budget therefore orders and bounds what
an automatic layout may ask for; it is not the renderer's visibility rule.

The same rule covers input that arrives without focusing the pane. A wheel event
is routed to the element under the pointer, so scrolling a pane the keyboard is
not on clears that pane's follow state — borrow its view in the listener too. A
follow state written into the borrowed (focused) view leaves the scrolled pane
still following its own stream, so the next chunk drags the reader back to the
bottom, and the focused pane stops following for a reason the user never asked
for. Mouse-down interactions do not need this: the pane focuses itself on
mouse-down before the click handler runs.

A pane's render pass must be free of asynchronous side effects, and it must not
re-weigh the view it borrows. Rendering runs once per pane per frame, so anything
a pane starts there is multiplied by the split: syncing auto-continue from the
composer re-entered the completion probe — a backend round trip whose answer
repaints the window — once per pane, per frame, and the workbench never reached an
idle frame. Drive such work from the events that change its inputs (a session
snapshot, an adopted timeline, a preference toggle, a countdown tick, a submitted
message) and let the pane read only what those cached. The same multiplication
applies to derived values and to elements that are not on screen: share a
projection per distinct runtime selection instead of memoizing one slot a split
thrashes, and build a closed dropdown's rows only while it is open. The pane's own
borrow is unweighed (`borrow_session_view_unweighed`); the pane hands its own
borrow back once it has been built, and the workspace drops the pane views the
layout no longer has.

A group pane owns its element tree behind a cached view boundary
(`SessionGroupPaneView` in `apps/desktop/src/app.rs`). The workbench is a single
entity, so building the panes inline made every repaint cost N panes and made one
pane's animation everyone's problem: `Window::request_animation_frame` notifies
the view whose tree holds the animated element, and that view was always the
workbench. A cached pane re-renders alone, so a spinner, a shimmer or a
scrollbar in one pane no longer rebuilds its siblings. Because the pane still
reads the workbench's state, its view observes the workbench and refreshes on any
workbench notify — that is what keeps a cached pane from going stale. The same
rule applies to any long-lived animation inside a pane: a repeating element is a
frame driver for as long as it is mounted, so it must be reserved for work that
is actually in flight. The agent thinking shimmer is the worked example: a row's
`streaming` flag outlives an interrupted turn, so the sweep asks the session
(`borrowed_session_turn_is_live`) and an idle row keeps the label without the
animation.

A drag over the group workspace is resolved per pane, and only the pane that
contains the pointer may claim the shared drop target. GPUI dispatches a typed
`on_drag_move` callback to every rendered target that listens for that drag type,
so each pane measures the same pointer against its own bounds; the ownership
check and the region both live in `session_group_pane_drop_region` in
`apps/desktop/src/app.rs`. A pane the pointer is not inside must neither claim
the target nor clear a claim another pane just made — release it only while it
still owns it. Without that check the pane painted last won every move: a tab
dragged inside its own pane resolved to the "merge into this pane" region, which
is a no-op for the pane it came from, while the same drag onto the last-painted
pane still split it. A drag that has not left its own pane cannot reorder tabs,
so below the tab strip it reads as a split on the axis the pointer left the
pane's center along.

Workbench state that a split shares has to be scoped to the pane when the
surface it drives is per-pane. The Composer geometry (surface, input and runtime
trigger bounds), the runtime menu flags, and every popover element id are read or
keyed per pane: a popover keeps its open state under its element id and the
command menu anchors to the bounds it recorded, so one shared copy either opens
the control in every pane at once or anchors it to whichever pane painted last.
The geometry therefore lives on the session view, and because prepaint runs after
the element tree is built — with the workspace already pointing the workbench
back at the focused pane — a pane's measurement is parked by session id
(`pending_composer_geometries`) and adopted by that view the next time the pane
renders. Menu flags stay on the workbench but are honoured only by the pane whose
borrowed view is the selected session (`composer_menu_scope_focused`), and ids
carry the pane's session (`composer_menu_scope`).

A drag must never leave window-level text selection armed. GPUI's selection layer
anchors at any press that does not ask it not to, and while a drag is live it
ignores the pointer, so a selection left over from the press is extended by the
first moves after the release — a resize left a paragraph selected in the pane
beside the seam, and a sidebar row or group tab selected the conversation it was
dropped into.

`apps/desktop/src/selection_guard.rs` handles this once for the whole product. It
is a `RootPlugin` registered next to `hint_layer::init`, so every window root — the
workbench, the detached preview, the computer-use panel — mounts it, and it is
painted after application content so its listeners run ahead of drop targets in
the bubble phase. It clears the window selection on the first move or release
seen with `cx.has_active_drag()`, at most once per press. Text selection never sets
an active drag, so dragging inside an input is unaffected.

A control that owns a press but is *not* a drag still suppresses the selection
itself, with `gpui_base::GlobalState::suppress_text_selection` from a bubble-phase
mouse-down handler. A resizable divider cannot: its grab band occludes, so no
ancestor of it is in the press's bubble path. Group splits therefore paint a guard
band (`session_group_split_guard`) in front of each divider — normal hit behavior,
so the divider underneath still reads as hovered and still owns the drag — whose
own press suppresses the selection; the band covers exactly the divider's grab
area, placed from the shares the layout already stores.

Project headers in the session sidebar should display the project name only,
not the workspace root path, to keep the rail scannable. Project-header clicks
that expand/collapse sessions or activate a project are internal sidebar
interactions and must not auto-close a floating Sheet/sidebar; reserve automatic
drawer closure for explicit navigation actions that intentionally leave the
sidebar context.

When explicit navigation closes a hover-preview sidebar, suppress hover-driven
reopening for longer than the sidebar's exit transition. The closing panel stays
mounted during that transition, and residual pointer events from a slightly
dragged click can otherwise reverse the animation halfway through. Capture the
pre-navigation hover state before clearing it and use the shared suppression
path; docked sidebar navigation must keep its requested-open preference.

```rust
let hover_preview_was_open = self.sidebar_hover_preview_open;
// Apply navigation state before clearing the preview.
if hover_preview_was_open {
    self.suppress_sidebar_hover_preview();
} else {
    self.close_sidebar_hover_preview();
}
```

Regression coverage must assert both the requested-open/drawer result and that
hover-preview navigation enters the suppression path.

Popup menus opened from a hover-preview sidebar (row context menus, ellipsis
dropdown menus) occlude the sidebar panel, so the panel's `on_hover(false)`
fires while the pointer is over the menu and would collapse the sidebar out
from under it. Latch the preview open whenever such a menu is built: set a
menu-open latch (which also cancels any pending close), subscribe to the menu
entity's `DismissEvent` to release the latch, and guard the delayed-close
scheduler with the latch. On dismissal, re-arm the auto-close only when the
pointer is outside both the floating panel and the title-bar trigger strip,
measured from `window.mouse_position()` because the panel's hover state is
stale after occlusion. Every dismissal path (item click, Escape, click
outside) emits `DismissEvent`, so the latch cannot stick; each sidebar menu
builder must arm it, and source-inspection tests should assert that.

Panel resize handles should stay below floating sidebars, drawers, dialogs, and
other portaled overlays in z-index. The resize hot zone only needs to sit above
its owning panel content; using overlay-level z-index values can make resize
guides or hover zones bleed through floating sidebar previews.

Brand and product logos that are unavailable in lucide-react should render
through Iconify React in offline mode, using a checked-in subset of Iconify logo
data rather than hand-drawn local SVG approximations or runtime network icon
fetches. Prefer multicolor `logos:*` icons for products such as VS Code,
JetBrains IDEs, OpenAI, Claude, and Gemini; use `simple-icons:*` only when no
multicolor logo exists in Iconify. When extracting a local Iconify subset, keep
the source collection's root-level default `width` and `height` values as well
as per-icon overrides; missing collection dimensions can produce a too-narrow
SVG viewBox and visibly clip logos.

In GPUI, render SVGs with fixed embedded brand colors through `gpui::img`.
`gpui_component::Icon` paints SVGs as alpha masks and therefore collapses those
colors into one theme color. Reserve `Icon` for `currentColor` SVGs and other
intentionally monochrome glyphs.

GPUI new-session runtime selectors must follow the Tauri responsive contract.
Above `860px`, show the icon, selected value, and chevron; at `860px` and below,
use fixed `32px` icon-only triggers while keeping the selector name and current
value in the tooltip. Use the Provider database, current model brand, reasoning
brain, and conversation-mode shield icons in that order.

Non-compact runtime-selector dropdown triggers size intrinsically to the current
selected label. Do not assign per-selector widths or truncate the selected label;
keep the icon, no-wrap label, and chevron non-shrinking. Wrap the `Popover` in a
`flex_none` container so the composer row scrolls and the new-session row wraps
before any trigger is compressed. Applying `flex_none` directly to `Popover`
styles its overlay content rather than its rendered trigger wrapper.

When the composer runtime-selector row is narrower than its contents, keep it
horizontally scrollable without rendering a scrollbar. GPUI's x-only overflow
maps a regular mouse wheel's vertical delta onto the horizontal axis, so users
can move through the choices by scrolling directly over the row.

```rust
// Wrong: short values waste space and long values are clipped.
Button::new("runtime-selector").w(px(112.0)).child(truncated_label);

// Correct: the selected label contributes its full intrinsic width.
let trigger = Button::new("runtime-selector").px_2().child(intrinsic_content);
div().flex_none().child(Popover::new("runtime-menu").trigger(trigger));
```

The trigger gap is `Popover::offset`, not a `top`/`bottom` inset. Since GPUI Kit
0.7.0 the popover subtracts `offset` (default `0.25rem`) from the trigger edge
itself, so a legacy `.top(px(gap))` / `.bottom(px(gap))` adds to that default and
doubles the gap. `RenderPopoverLayoutProbe` in `app.rs` measures the real laid-out
gap for the runtime menus and fails when it drifts:

```rust
// Wrong: 4px inset on top of the default 4px offset reads as 8px.
let popover = Popover::new(id).anchor(anchor).trigger(trigger).child(panel)
    .map(|popover| match anchor {
        Anchor::TopLeft | Anchor::TopCenter | Anchor::TopRight => popover.top(px(4.0)),
        _ => popover.bottom(px(4.0)),
    });

// Correct: the anchor picks the side, `offset` is the gap.
let popover = Popover::new(id).anchor(anchor).trigger(trigger).child(panel)
    .offset(px(RUNTIME_MENU_TRIGGER_GAP));
```

A popover whose panel stays mounted through an exit animation must start that
timeline only while the panel is actually up. The runtime cascades hold the
panel in the tree with `open(menu_open || closing.is_some())`, and
`motion::menu_out` begins at full opacity, so a close started for a menu that
was never opened mounts the panel *inside* its own exit: choosing a run option
from a sibling dropdown flashed the whole Agent/provider panel beside its
trigger before fading it out. Guard the shared close helper on the panel's own
open flag rather than trusting every caller to check first, and cover both
surfaces with a source-inspection test.

### Composer References Are Atomic Tokens

A reference the user picks from the suggestion menu — `/command`, `@file`,
`$skill` — is inserted as an atomic inline token, not as text a painter later
tints. `replace_composer_trigger` writes it with
`TextareaState::replace_range_with_token`, so the input owns it: the caret steps
over it, one backspace deletes it whole, and a click opens what it names.

The token carries the entry's own id, which is what a click resolves:
`composer_token_reference_path` strips the `reference:file:` prefix and the
workbench opens that path in a tab. A command or a skill token names nothing
openable and leaves the click to the input.

Two constraints keep the document honest:

- **The token text is the text the Agent is sent.** Never a label, never a
  prettier spelling: the chip may show `@app.rs`, but the document holds
  `@apps/desktop/src/app.rs`, so the trigger scan, the slash-command parser and
  the submitted prompt keep reading one text.
- **The separator stays outside the token.** The entry's `insertion_text` ends
  with the space that ends the mention; only the word itself becomes the token,
  or the chip would swallow the space and glue itself to the next word.

Only a single triggered word becomes a token. A quick phrase inserts a paragraph
of prose — not a reference and not one editing unit — so it stays ordinary text,
as does anything typed by hand and never picked from the menu. Do not paint a
tint behind typed `/`, `@` or `$` text to imitate a chip: two visuals for one
idea is what the atomic token replaced.

### Composer densities

The session and home Composers draw two densities from one renderer: a
one-line bar and the full box. Keep the decision a pure function of what lives
*inside* the surface — the draft's wrapped rows at the bar's own input width
(the width that slot actually painted; the row's fixed widths are only the
pre-first-frame estimate), whether attachments exist, and whether the input is
expanded. The rows that ride *above* the box (continuation prompt, generation
status, plan, goal, collaboration bar, queued messages) are siblings of the
surface, not rows of it, and must never choose its density: a blank draft under
an active plan is still the one-line bar, and rendering the full box there left
an empty textarea with a reserved band under it. "Empty" means no characters at
all: a draft of newlines has rows, and the bar cannot show a second row, so
Enter in the slim bar has to move the surface to the full box instead of
pushing the bar's controls down inside a 48px surface.

The surface itself carries only what edits the draft:

| Density | Attach | Expand |
| --- | --- | --- |
| Slim | row, left of the text | row, left of the text |
| Full | control row, bottom-left | trailing corner, top-right |

The schedule, the terminal and the context-usage ring are not surface controls:
none of them edits the draft, so they answer for the session as a whole and
live on the line under the surface (`render_composer_footer`). That line keeps
the surface's own horizontal inset and reads, left to right: the session's
Agent mark and project name, then the schedule, the terminal and the usage
ring. Keep the two halves on one line — the left half names the target, the
right half holds the instruments — and do not add a second floating row above
the box for them: the session's instruments belong to the same baseline as the
session it names.

The line is a caption, not a second toolbar. Its controls are a size under the
bar's own (`COMPOSER_FOOTER_CONTROL_SIZE` = 22, against the bar's 30), and the
left half takes `muted-foreground` rather than the foreground: on a page-colored
backdrop a foreground caption read as body text and pulled the eye back down
past the box. The project line is `text_xs` at medium weight beside a 13px
Agent mark (`COMPOSER_FOOTER_MARK_SIZE`), which keeps both halves on one
baseline with the instruments. Do not raise the footer's controls to the bar's
size to make them easier to hit — they are readouts and rare actions, and the
surface above owns the frequent ones.

The three instruments must also *draw* at one optical size, and neither the kit
nor a naive diameter gets there. A sized `Button` that carries children pads
itself by a fifth of its square on each side and clips the content box, so a
14px glyph inside a 22px seat lost a hair off all four edges of its own stroke
and the clock read as cut; the footer's instrument buttons therefore set
`p(px(0.0))` and let the glyphs occupy the whole seat. The usage ring is the
mirror-image trap: the seat is a 22px square, but `ProgressCircle` paints at
three quarters of the size it is handed, so asking it for the seat drew a
16.5px disc — the loudest mark on a row of 14px glyphs. It is asked for the
square that paints `COMPOSER_FOOTER_RING_SIZE` (15, a point over the glyphs
because a stroke carries less weight than a solid mark), through
`PROGRESS_CIRCLE_DRAWN_SCALE` rather than a bare `0.75`.

Every instrument glyph — the footer's schedule and terminal, the surface's
attach and expand — takes its ink from `composer_instrument_ink`: a rest step
under the caption's muted ink while the pointer is elsewhere
(`COMPOSER_FOOTER_INSTRUMENT_REST_INK` = 0.70, `COMPOSER_ROW_INSTRUMENT_REST_INK`
= 0.78) and the foreground's near-white under the pointer
(`COMPOSER_INSTRUMENT_HOVER_INK` = 0.92). Do not paint a single static tone and
lean on the button's hover background: the kit's `.icon(...)` tints with the
button's foreground, and a ghost button keeps that foreground unchanged under the
pointer, so a mark that must be dim at rest and bright on hover has to be a
tinted child. Such a child also needs the whole seat — a sized `Button` that
carries children insets and clips it — hence the `p(px(0.0))`.

The fade itself hangs on `composer_instrument_hover_target`, a div drawn **around**
the button, never on the button. Every one of these buttons carries a tooltip,
the kit's tooltip already owns that button's single `on_hover`, and a second one
panics at paint; a group-based variant (`group_hover` on a `.group(...)` button)
compiled and looked right but never fired on screen, which is why
`composer_instrument_hover_wrapper_lifts_the_marks_ink` drives a real pointer
across the seat and reads the fade store back. The wrapper's hitbox sits on the
button's own bounds, so the fade starts and ends where the control does. Both
densities of one control share one fade key (`COMPOSER_ATTACH_HOVER_KEY`,
`COMPOSER_EXPAND_HOVER_KEY`, `COMPOSER_TERMINAL_HOVER_KEY`, and a per-session
`composer-footer-schedule:<id>`): a density flip rebuilds the button under the
pointer, and a renamed key would drop the highlight at the moment the reader is
watching it.

The slim row then reads attach → expand → run configuration → send, with no
fold-menu: four separate controls fit because the row only seats two of them
plus the cascade and the action. The two utility controls share a 30px seat
(`COMPOSER_SLIM_ROW_CONTROL_SIZE`) and draw 15px marks in muted ink; the send
disc is the row's tallest control at 32px (`COMPOSER_SLIM_PRIMARY_ACTION_SIZE`)
and its only saturated mark, so the row gains its weight from color rather than
from size. The attach glyph is the bundled `paperclip` (ISC), not the kit's
`Plus`: a `+` on a message composer reads as "add a row to the draft", and the
paperclip says "attach a file to this message" without a tooltip. The bar's
height is the disc plus its 7px inset above and below and the surface's hairline
(`COMPOSER_SLIM_SURFACE_HEIGHT` = 48), and its radius is exactly half of it
(`COMPOSER_SLIM_SURFACE_RADIUS`), which is what closes both ends into
semicircles. The row's fixed widths are what `composer_slim_input_width`
subtracts when no bar has painted yet, so a new control there must be added to
that figure as well. Prefer the width the input slot actually painted: the
estimate was a few pixels wide at the wrap boundary — the run-configuration
chip, its padding and device-pixel rounding all move — and a draft the estimate
called one line wrapped inside the painted bar. That measurement lives on the
row's own prepaint and is recorded only while the surface is the bar; the full
box's input is wider, and reading it would flip the density back. Drafts
carrying inline tokens (`@file`, `@agent`) follow the same rule — measure their
chips against the slim input width via `LineWrapper` rather than falling back to
the live textarea's `wrap_row_count`, which unwraps in the full box and makes
the surface oscillate between densities every frame.

The run-configuration chip names the **supplier and the model together** —
`provider/model` — through `runtime_provider_model_label`, the same pair the
home page's chip and the panel's rows use. A bare model name was ambiguous: two
Providers can serve one model, and a chip that showed only the model left the
reader unable to tell which one a turn would run as. An Agent account reads
`Agent account/model`, because there the Agent is the account; a Provider
Profile keeps the name its owner gave it, and a route shows its own label. The
pair truncates inside the chip's 360px cap while the thinking depth beside it
keeps its width, and the tooltip spells the pair out and names the account on
its own line, so a clipped chip still leaves the whole selection readable. The
cap is one constant (`COMPOSER_RUNTIME_CHIP_MAX_WIDTH`), shared with the slim
density estimate: the chip's content box is that figure less the ghost
button's padding, so the row's label cap and the chip's own cap cannot drift
apart.

The surface's fill is `composer-surface` lifted a few points toward the
foreground in a dark appearance (`composer_surface_fill`). The authored plate
sits only three points above the page, which is right for a card that a hairline
already separates, but it left the one surface the reader types into looking
like a hole. A light appearance keeps the authored color. The edge follows the
same rule (`composer_surface_border`): the focused pane still takes the ring,
while a dark appearance draws its own stronger hairline instead of the theme's
ten-percent `border`, which is tuned for two adjacent plates rather than for the
one edge that has to say where the box begins.

The send disc keeps its own fill rather than the kit's primary variant: the kit
paints a disabled primary at fifteen percent of the accent, which on a dark
page is a flat grey hole exactly where the reader expects the button. The
control stays `disabled` — the press is what is gated — while its disc mixes
between the composer's own fill and the foreground, and its arrow takes
`background` as ink once there is something to send.

The trailing corner seats one button (expand), shorter than the input's own
minimum band. The surface's floor is therefore the editor
(`COMPOSER_FULL_SURFACE_MIN_HEIGHT` = the 80px text band + the row's 16px
insets + the 44px control row + the 2px hairline), and the textarea fills the
same height (`h_full`, never just a minimum: a minimum leaves the editor
content-sized and the frame's centring floats a short draft in the middle of
the band). Past the floor the surface is derived from the draft itself — rows ×
the input's line advance plus its own padding, then the row's insets, the
control row and the surface hairline. Do not grow a fixed base instead: the
old `base + (rows - 2) × advance` reserved a blank band under the last line,
and that band is what the reader sees as wasted input space.

### The composer's height glide

The two densities are one renderer at two heights, and the surface's height
glides between them (`motion::resolve_height` under
`composer_surface_morph_key`) while the committed layout switches at once so the
caret and the draft survive. Two rules keep the glide from stepping.

**Its frames belong to the ComposerView, not the workbench.** A glide runs for a
dozen frames; notifying the workbench for each one rebuilt the sidebar, every
pane and the transcript beside the composer, and the surface arrived in visible
steps — the shape of an animation that is too expensive to run. `ComposerView`
renders inside `motion::with_height_owner`, so the morph asks that boundary for
its frames, and it ticks the store at the end of its own render (after the read
that may have armed one). Reduced motion, a session switch and the fullscreen
editor still snap.

**A measurement taken mid-glide does not ask for a repaint.** The surface parks
its bounds for the menus it anchors, and those bounds move every frame of a
glide; a repaint request per step woke the same whole window the morph was
avoiding. `composer_measurement_wants_repaint` holds the request back while
`motion::height_morph_in_flight` says the glide is running — the glide's own
frames repaint the composer, which adopts the parked bounds at the start of
every render, and the settled bounds land once the glide ends.

### The composer's edge

`composer_surface_border` answers for two kinds of focus. A focused *pane* takes
the theme's ring outright: which pane the keys reach has to read from across the
window. A caret in the box — the only focus the single-session column has —
takes that ring mixed into the resting hairline
(`COMPOSER_FOCUSED_INPUT_RING_MIX` = 0.6), enough that the box says it is the
thing being typed into without shouting like a pane boundary. The input
subscription asks for the frame on `InputEvent::Focus` and `Blur`; a focus
change is a one-off, not a per-keystroke cost.

### Session activity indicators

Live thinking labels use `activity_indicator::ActivityIndicator`, a seven-cell
V with a soft highlight that travels along the strokes and reverses smoothly.
Use `new(id)` beside a timeline label, with IDs scoped to the owning turn or row;
`Animation::repeat_synced` keeps mounted marks in phase.
The fixed rem-sized canvas changes only cell brightness, preserving adjacent
text and row geometry. Keep the frame budget bounded, and render a fully
visible static V for reduced motion or the opt-in inactive-window pause.
Only live turns show the timeline mark. Sidebar session, group, and workspace
rows use `ActivityIndicator::sidebar(id)`: the dot ring of the TUI's Braille
spinner with one highlight walking it. **Paint the dots, never shape them.** The
frame is a character from the Braille block, and the reader's code font is free
to lack it — JetBrains Mono has no Braille, so the mark drew that font's
replacement box instead of a spinner. The fixed `size_5()` canvas paints the
ring dot by dot at the two-by-four Braille cell centers, so the mark renders in
whatever font the workbench is set to and only brightness carries the motion.

The mark does not replay the TUI's frames. `SIDEBAR_RING` — the character
client's `vibex_tui::glyphs::ACTIVITY_RING`, so the two surfaces walk one table
— holds the six spinner dots in the order the frames light them, and the
animation drives one head around that ring with the same cosine falloff the
timeline sweep uses: every dot takes its turn at full contrast, and none is
skipped. Replaying frames under
`with_max_fps` is what made the old mark stutter — a throttled re-render lands
some time *after* the interval it waits for, so the phase read on arrival jumps
whole frames and drops dots. `vibex_tui::glyphs::spinner_frames(GlyphTier::Full)`
still names the dot set and the pace — one lap lasts the frames' 8 × 100ms — and
a test holds the ring to both. The TUI's turn band draws the same walk on the
character grid, one dot per its 120ms animation tick
(`glyphs::activity_ring_frames`): frame `i` lights the window around ring
position `i`, which is what that test reads back. Sample the mark at the
timeline's 30 fps budget:
a running row already carries the title `ShimmerText`, which requests a frame per
display refresh, so the old 10 fps cap never bought the row a frame. The timeline
keeps its separate 2100ms cycle. Scope animation IDs under the domain-keyed row,
and park the head at the lap's start for reduced motion or the opt-in
inactive-window pause — the pose gpui's own reduced-motion handling leaves a
repeating animation in.
Running marks use the theme's
`primary`; auto-continue sessions and groups use `success` (green). Workspace
aggregates keep `primary` because their sessions can have different
auto-continue settings. Waiting, error, and completion states keep their
distinct symbols.

### Every animated mark rides a view of its own

`with_animation` asks the view it was built in for its next frame, and a
notified view rebuilds itself. A mark built inline in `VibexWorkbench::render`
therefore asked the workbench for a frame thirty times a second, and each of
those frames rebuilt the page around the mark: `prepaint` alone measured 8ms on
a short session and 50ms on a long one, so the mark's motion arrived as a stall
and a jump instead of a move — the "animation stutters while fps is high" report
was a frame budget problem, not a frame rate one. Mount the animated element
through `motion::animated_host`, which keeps one `AnimatedHost` entity as element
state (never `Window::use_keyed_state`, whose own observer notifies the creating
view on every change and puts the frames straight back on the page), so the
frames repaint a subtree the size of the mark and the page around it is drawn
again from last frame. The composer companion is the same shape: `Companion`
renders its own lane, and the page hears about it only through `SurfaceChanged` —
the strip appearing or leaving, or a duel covering the page.

The delegated-session disclosure follows the same rule of not claiming what the
workbench does not know. A session row shows the chevron only when its children
are known — from an ownership-tree node or a loaded branch page. A branch nobody
has fetched is unknown, not "probably a parent": guessing drew a disclosure in
front of every row whose branch had not loaded, shifting the row's logo and
title out of column for a toggle that expanded to nothing. The disclosure
reappears on the parent's row as soon as the branch loads, which opening any of
its children already does.

The line a row paints about its branch is held to that same rule: its counts are
the session's descendants, and never the session itself. A row's own running
task and its own pending request are its own state, already drawn by its status
column, so the ownership walk seeds from the session's children rather than from
the session. Seeding from the session put "1 waiting" under a leaf whose own
approval request was pending, which read as a sub-session nobody could open; a
parent still reports the child that waits, which is what the line is for.

The ownership tree behind those disclosures pages itself, and the sidebar never
pages it on the reader's behalf. The root page describes sessions the session
list already holds, so it advances one page per background pass and draws no
row: a "Load more sessions" button in the footer read as a paged session list
and did nothing visible when clicked, and it stayed there for as long as the
tree had more roots than one page. A branch draws its page row — loading, retry,
more children, or the refusal the branch limit produced — inside the branch,
under the row the reader asked from.

A session's unread completion dot means "the final answer landed while you were
looking elsewhere", so the mark is raised only by a final `AgentMessage` the
reader did not have on screen. The live event stream and the polling fallback
both deliver the same committed item, so the two ingest paths are a genuine
duplicate and not two completions: the row keeps a per-session high-water
sequence for final answers, and an answer at or below it — the turn the reader
watched end, or one already badged — leaves the dot alone. Without that
watermark the replayed item arrives after the reader switches away and badges a
turn they just saw finish. A genuinely later turn sits past the mark and still
raises the dot.

The running cue also reaches the session title: a sidebar row whose session is
generating sweeps the title through `ShimmerText` at the shared timeline
duration and spread, so the pulse in the status column and the light on the text
read as one state in two places. The sweep is a frame driver for as long as it is
mounted, so it takes the row's generating gate (`display_state == Running`,
which already folds in the optimistic local dispatch) and nothing weaker — a
parked, scheduled, initializing, or idle row keeps the plain truncated title
with no animation. Its element ID is scoped to the row's session. That
optimistic dispatch is an answer to one submission, so the authority's own
settle retires it: a row stops sweeping and spinning when the runtime reports
the turn settled, not when the submission's future finally returns — which can
be a minute after the boundary on a long turn, because the runtime compacts the
turn's streamed rows after publishing it.

A session tab in a group pane's strip is the same row in a narrower lane, so it
resolves the same two things from the same places: the title takes `ShimmerText`
under the same `display_state == Running` gate with the shared duration and
spread, and the trailing slot draws `session_status_mark_for` — the row's own
builder, so a spinner, an attention glyph and a dot cannot drift apart between
the two surfaces. The tab's own projection folds in the optimistic local dispatch
and the requests parked on the user exactly as the row's does.

A delegated child row in the ownership tree is that same lane one level down, and
it keeps no column of its own: it fills the description the navigation rows fill
— the session's resolved state, its last message, the queued send it may be
waiting for, its paused auto-continue, its pin — and paints it through the one
`render_sidebar_status_column`. Unread is the only mark a child leaves out, since
its parent's row already reports it. The state is the child session's own live
snapshot, resolved by the same `sidebar_session_row_state` the row above it uses;
the ownership node's task phase never stands in for it, because the phase moves
when the delegation record moves and not when the session does — a row that read
it kept showing `Failed` for a task that had failed and was then continued, and
"active" for a session the reader had since stopped.

## Timeline Cards

Render Agent activity through provider-neutral cards:

- User message.
- Agent message.
- Reasoning/thought.
- Plan step and Todo.
- Tool call.
- Command execution.
- File operation.
- Git diff update.
- MCP call.
- Permission request.
- Compact/context boundary.
- Subagent/task event.
- Delegation, Team, and automation run event.
- Error, warning, and system notice.

Cards that can grow large must be collapsible. Tool, diff, terminal, and plan
cards should support compact summaries for mobile.

Desktop process activity uses compact disclosure rows, projected by
`vibex_ui::timeline::Activity` from the row and its latest typed payload. The
action and target are separate: commands show their invocation, files show a
basename badge and available diff counts, and plans show completed/total steps.
Keep the original file path in the accessible label, details, and operation
identity; equal basenames must not merge distinct files. File labels
handle both path separators and decode file URI basenames independently of
the host platform. Use
`assets::file_icon` with `file_icon_descriptor` so timeline badges and file trees
share their file-type shapes and theme colors.
Collapsed labels normalize whitespace to one line; expanded details retain the
original invocation, indentation, and result. `timeline_tool_detail` prepares
readable arguments and results inside the cached projection. Known arguments
lead with their command, path, or query and retain every additional field;
`ToolCardDetailBlock::Invocation` keeps the original input for copying. Prefer
bounded `AgentEventRawExtension` output over an abbreviated summary, including
for enhanced command cards. A terminal attachment summary is not captured
output, and an empty output snapshot must not restore an older summary.
Recognized result envelopes expose their text with real line breaks and retain
nonzero exit codes. Unknown fields or non-text content keep the full JSON;
partial JSON remains verbatim. Calls without input use a known file location or
invocation summary, and calls without output must still disclose their input
or tool identity. Tool projections include the
resolved locale in their cache validity so language changes refresh labels
without waiting for a new tool event.

Mobile and TUI consume the same portable activity and detail projections; the
desktop wrapper supplies its locale. Follow [Timeline Presentation](./timeline-presentation.md)
for their disclosure, streaming, cache, and copy contracts.

Activity rows share one icon column and a stretching connector rail. Their
headers and expanded details start at the same text column. Bounded monospace
bodies start with content; copy buttons share that row and name the copied
field through their tooltip and accessible label. Omit repeated section
headings, successful exit codes, and the current workspace's command directory;
keep a different working directory and failing exit code visible. Height
estimates follow the visible content and metadata. Use the module's
relative header metrics (`ROW_HEIGHT_REM`, `SUMMARY_HEIGHT_REM`) for layout and
first-height estimates. Window rem or code-font changes invalidate nested unit
measurements as well as turn heights, so cached geometry cannot outlive its
type scale.

Tool headers use regular-weight, muted text at rest. Their hover feedback
brightens text and icons without painting a row background or showing a tooltip.
Enhanced command and file-operation headers also omit hover tooltips; keep full
invocations and paths in accessible labels and expanded details. Use
`ButtonCustomVariant::new(cx).foreground(color)` for transparent rest, hover,
and pressed surfaces, and keyed child elements with `group_hover` for the text
and icon changes. Do not override the Button's own hover slot. The row owns the
hover group; neighboring rows must remain unchanged. Failure colors, keyboard
focus rings, and the full-width click target remain visible and functional.
The disclosure chevron follows the content in a nonshrinking slot; long targets
truncate before the chevron or status indicators.
Keep muted text above the contrast floor on both the timeline and its file
badges, including tinted dark and light themes; reducing opacity uniformly can
make an otherwise readable theme fail on the badge surface.

`ActivitySummary` counts semantic operations and failures from typed status.
Repeated changes to the same explicitly known file path count once; unknown
paths remain separate operations. Generic plan tools such as `update_plan`
belong to planning, even though their name contains an editing verb. Keep the
group summary muted and mark failures on their own rows. Successful rows need
no repeated completion badge; running, failure and pending approval remain
explicit, including a running indication on a collapsed group.

`agent_turn_file_changes` shares file counts between the generation status and
the turn's file summary. With file snapshots, compare the first baseline with
the latest contents; individual operation counts can include intermediate work.
For a first `FileOperationKind::Write` with no `old_text`, retain an explicit
empty baseline instead of filling it from a later edit. Against a known empty
baseline, every remaining line is added and no line is removed. A full snapshot
replaces the current line count; a compact `UnifiedDiffV1` patch adjusts it by
additions minus deletions; deletion resets it to zero. This preserves creation
counts when persisted history mixes snapshots and patches. Keep existing-file
baselines and the Git fallback for unavailable counts. Regression tests cover
new-file edits, mixed snapshot/patch sequences, and create-then-delete: creating
183 lines and editing `+7/-1` yields `+189/-0` for that file.

Running tool labels and group summaries use the component `ShimmerText` with
the shared timeline sweep and spread. `activity_turn_is_live` checks the owning
session and rejects finished or superseded turns; `timeline_activity::is_running`
also requires an unfinished operation without failure or pending approval.
Never animate from `row.streaming` alone: interrupted rows can retain that flag.
Shimmer is the running cue for tool rows and group summaries; do not add a
trailing loading spinner. Failed activities use danger-colored text and
activity icons, without a trailing failure badge. Reduced motion keeps the
label static, while its accessible label still conveys the running state.
Search highlighting takes precedence over the target's shimmer so a live
result remains readable.
UI tests verify hover colors and painted surfaces, narrow-width disclosure
geometry, and that settled or reduced-motion text requests no further frames.

`timeline_activity::group_open(turn, group, explicit, auto_collapse)` gives
the reader's choice precedence. Otherwise, an unfinished turn without a
conclusion opens its trailing activity group and any earlier group containing
an active operation; settled groups collapse when commentary follows or the
turn ends. `auto_collapse` (the session's **Auto-collapse tool calls**
preference, mirrored to mobile through `AgentTimelineDisplaySettings`) folds
a live run to its one-line summary instead of opening it, because the summary
already counts changed files, commands, reads and failures. A run holding an
approval-pending row still opens itself: the request is an affordance, not
activity, and must never wait behind a summary. File-operation detail
preferences choose the renderer inside the group rather than splitting the
activity run. Enhanced command cards retain their separate approval surface.
The effective group expansion is part of the measured-unit revision and of
every timeline height fingerprint: an automatic collapse must release the old
height even when the tool's sequence has not advanced.

Commentary and final answers use the normal body foreground. Reasoning retains
its muted text presentation so progress explanations read above tool metadata.
A finished answer with no process rows has no empty
process-duration header. Command approval actions remain reachable outside the
command's collapsed details.

Disclosure headers use the component `Button` for focus and keyboard behavior.
`timeline_disclosure_progress` uses the framework spring and theme control token,
keyed by session and row; it honors reduced motion and reverses from the current
value. `TimelineDisclosure` lays out settled open content normally on the first
frame; only an active transition uses retained height plus clipping. History
must not pass through a zero-height measurement frame or replay an entry effect.

Windowed process runs place consecutive visible units after the preceding
unit's current measured bottom (`timeline_process_measured_origin`). A pinned
offscreen unit keeps its own cached origin. The gap handed to that placement is
the window's own container gap and nothing else: the unit run separates its
units by `TIMELINE_PROCESS_UNIT_GAP`, while an expanded process group's windowed
body stacks its rows adjacently, exactly as the inline body it stands in for
does. The placement and the height the window reserves in the flow are derived
from the same table, so a gap the table does not hold walks every sibling after
the first past the reserved bottom and the window's own clip cuts the newest
rows off. Clip the run while the total extent catches up, invalidate nested
heights on disclosure changes, and wake an idle view when a deferred turn
measurement differs from its virtual extent. Active disclosure motion may shrink
immediately; the streaming text shrink guard must not hold a manually closing
tool open. Cached unit heights bypass body-based estimation. GPUI layout
regressions cover repeated open/close without overlap, pinned units, first-frame
history height, reversal, and settled content resize; a windowed group body also
asserts that its rows stay adjacent and inside the box it reserved.
Activity tests additionally cover semantic counts, exact invocation details,
automatic versus explicit disclosure state, and pointer/keyboard operation with
aligned columns at narrow widths and multiple rem sizes.

A reasoning card is the one card that is read while it is still arriving, so its
body is drawn as a *window* while the Agent is still thinking rather than as a
block that grows with the thought. The body keeps its natural height and is
pinned to the bottom of a box capped at `REASONING_WINDOW_HEIGHT` — six rows of
the Markdown surface's line height, the same count the TUI's
`STREAMING_WINDOW_LINES` keeps — with `overflow_hidden`, so every row a delta
adds pushes one row off the top instead of making the timeline row taller. A `…`
row above the box says older rows have left it, and the card's existing connector
bar stretches to the window, which is what makes it read as the window's height.
The window is the default (`ReasoningExpansionMode::Window`), and it opens on its
own for the thought the Agent is on, the way the TUI draws a running thought; the
reader's own collapse still wins. `Full` renders every row the thought has
produced as it arrives. Either way, a thought the Agent has finished with is not
streaming any more and expands in full: the window is for content that is still
moving.

A user message delivered by a queued action marks itself on the bubble's lower
edge through the kit's reaction region (`BubbleReactions` with an icon-only ghost
`Button`), never through a chip above the bubble or a tinted bubble border. The
glyph carries the delivery hue (steer green, interrupted resend yellow) so the
hue survives hover, while the delivery label is the button's tooltip and its
accessibility name. A bubble that owns a reaction reserves the strip the pill
hangs into (the kit anchors it `1.25rem` below the edge) so the mark cannot
overlap the row's hover action line.

Delegation and Team cards should show parent/child session links, role or slot,
current state, pending permission ownership, and latest result summary without
requiring components to read provider-native child-turn payloads.

## Preview Components

Generated result previews are part of the coding workflow, not a separate office
suite. Preview UI should support:

- Markdown, code/text, HTML, image, diff, logs, test reports, and common binary
  file summaries.
- Source/preview toggles where both representations matter.
- Multi-tab preview state on desktop.
- Snapshot/version history when the backend exposes it.
- Open in system app, download, copy path/content, and request-Agent-edit
  actions.

Mobile/Web previews should stay lightweight: read-only rendering, diff review,
history inspection, and explicit "ask Agent to modify" flows are preferred over
large embedded editors.

### Markdown Table Scrolling

When a Markdown table is wider than its viewport, keep a persistent
`ScrollHandle` for that table node and attach the overflow container and visible
horizontal scrollbar to the same handle. A predominantly vertical wheel gesture
over the table must move that handle horizontally and stop propagation while
the table has horizontal overflow, including at either horizontal edge. This
prevents the table and its scrollable page or timeline ancestor from moving at
the same time. If the table has no horizontal overflow, leave the event
unconsumed so normal page scrolling still works.

Cover this behavior with a real GPUI layout test: place a wide table inside a
parent with a non-zero vertical scroll range, dispatch a vertical
`ScrollWheelEvent` over a laid-out table cell, then assert that the table's x
offset changed and the parent's y offset remained zero.

### Editor Selection Under Overlays

The kit's editor paints its selection only while its own focus handle is focused,
so any surface that takes focus — the right-click context menu, a dialog, a
select — opens over text that no longer looks selected. The workbench mirrors
the range into a `TextDecoration` background in the selection colour for as long
as the editor is unfocused (`CodeWorkbench::sync_editor_selection_mirror`), and
clears it on focus so the real highlight takes over. Do not "fix" this by
refocusing the editor under an open menu: the menu owns the keyboard while it is
open, and refocusing would send typing and Escape into the document.

Cover it with a GPUI test that activates the window first — an inactive window
strips the focus paths out of its focus events, so a blur would never be
delivered — then focuses the editor with a selection, blurs the window, and
asserts the mirrored range appears and clears again on focus.

### Empty States

Empty-state cards rendered inside right rails, preview tabs, file panels, Git
panels, and other resizable workbench panes must size against the available pane
width, not their content's intrinsic minimum width. Use `w-full min-w-0` on the
card/container plus normal text wrapping on title and description. Otherwise
narrow panes can collapse Chinese or long unspaced copy into one-character-wide
vertical columns.

### Diff Views

Diff line highlighting must define readable foreground colors for both light
and dark themes. Do not use light-only text classes such as `text-*-100` unless
they are guarded by a `dark:` variant; in light theme, added/deleted/hunk text
should use darker foregrounds while the background carries the status tint.

Diff summary counts must come from the same line-level edit script used to
render the preview. Do not treat everything between a shared prefix and suffix
as changed: separate edits with unchanged lines between them would inflate both
the added and removed counts. Preview context and truncation may bound rendered
rows, but must not change the full edit-script totals.

A height-capped GPUI diff must resolve that cap into a definite scroll viewport.
Give the stateful node that tracks the persistent `ScrollHandle` an explicit
bounded size, use GPUI overflow on that node, and attach both-axis scrollbars to
the same handle. Content-sized descendants inside an ancestor with only a
maximum height are not sufficient evidence that vertical wheel scrolling works.

When that diff viewport is nested inside a scrollable timeline, attach an
`on_scroll_wheel` handler to the same stateful node and call
`cx.stop_propagation()` unconditionally. GPUI applies the viewport's overflow
scroll before bubble listeners run, so the diff still moves while the timeline
does not. Leaving the event unconsumed makes both scroll handles move; consuming
it only when the diff is away from an edge introduces unwanted scroll chaining
at the first or last row.

Cover both axes with a real GPUI layout test: render content taller and wider
than the viewport inside a parent with a non-zero scroll range, dispatch
vertical and horizontal `ScrollWheelEvent` values inside the diff, and assert
the diff handle offsets, the parent offset remaining zero, and a late row's
changed bounds for the vertical path. Compile-only checks and source-string
assertions do not exercise GPUI layout, wheel routing, or event propagation.

### GPUI File Tree Menus And Inline Editing

`CodeRightRail` owns the context target and the name input. The file tree has one
context-menu trigger. Capture the right press from the tree to the row and then
the compact-directory segment, so the most specific path wins before the menu's
deferred builder runs. Do not nest row and empty-space popup triggers: two menus
for one press can cover each other, making the first command act on the workspace
root and leaving the other popup visible afterward. Cover the first press with
a real pointer test.

The open menu snapshots its target. `file_context_target` retains the popup's
entity id and target path until `DismissEvent`, so the row keeps its full-row
selection frame after the pointer moves into the menu. Ignore dismissal from a
previous popup after a new target has opened. Copy paths, clipboard commands,
rename and delete must all use that same snapshot; the delete menu label is
simply `Delete`, with the affected path shown in the confirmation.

Creating an entry expands the target directory, inserts the blank input directly
beneath it, scrolls it into view and focuses it after the menu closes. Selecting
a compact directory segment first exposes the correct parent for insertion.
Enter or blur submits a nonempty name; empty blur and Escape cancel without a
mutation. Rename shares the retained input, and clicking it must not focus its
containing directory row. Finishing or canceling restores tree focus only while
the input owns focus; a blur keeps the user's new focus destination. Validation
appears beneath the input and wraps within the pane.

Keep the input and action until `FileMutationFinished` arrives. A submitting
input is read-only, so Enter followed by blur cannot submit twice or lose the
draft. A failed mutation restores editing with the name and error intact.
Completion and UI state are fenced by the workspace generation; switching
workspaces clears the draft, context target and file clipboard.

`code_workbench::file_panel_tests` exercises first-click copy/cut, current-target
clipboard values, compact-segment targets, menu dismissal, name-input focus,
cancellation and native file mutations. Rendering or compilation alone does not
prove the event ordering.

### File Tree Icons

Desktop file trees, including the right rail file preview panel, should keep
file icon shape and file-type color in one descriptor map keyed by filename or
extension. Do not maintain parallel icon and color maps that can drift.

File-type icon colors should come from theme CSS variables, not raw Tailwind
color classes. Keep Git status, selected state, and ignored state readable as
separate row/text state; file-type color must not become the only status signal.

When a directory contains exactly one child and that child is also a directory,
desktop file trees may compact the chain into one row such as
`archive / 2026-06`. The compacted row should render the full loaded
single-directory chain, not a fixed number of segments. Each displayed segment
should remain independently clickable; selecting a segment should make the
following rows render from that directory as the temporary subtree root, while a
row-level toggle should expand/collapse every directory path in the displayed
chain together. Segment selection may add the clicked chain to expanded state
once, but derived effects that watch selected path or rendered rows must not
re-add chain paths after the user toggles them closed. Do not restrict
expand/collapse to only the folder icon or one segment button. Segment-specific
hover/focus affordances should apply only when the row displays a real compact
chain with more than one segment, and the hover state should remain visible for
as long as the pointer stays over the segment hit area. Prefer text emphasis or
a highlighted subtle underline rather than fading to a neutral gray; use
explicit pointer/focus state when CSS pseudo-class hover does not remain stable
in nested row controls. Avoid dark inline background chips or persistent blocks
that compete with the full-row selection state.
Git Changes trees should use the same compact directory-chain visual language
as the Files panel, with a single checkbox for the compacted directory row and a
row-level expand/collapse action that toggles every directory path in the chain
together.
Git Changes file-name status colors should reuse the Files panel status text
mapping where it does not conflict with Git semantics: unstaged new files are
red, staged added files use the added color, modified-like files use the
modified color, and deleted files keep a muted strikethrough state. Keep the
short status badge as the precise Git state indicator.
Git History commit-file lists should reuse the Git Changes tree renderer and
directory compaction instead of building a separate tree. Convert
`GitCommitDetail.files` into the same view-model shape used by Git Changes
rows, but keep history rows read-only: no staging checkboxes or working-tree
mutation affordances. When the history surface only needs the file list, request
commit detail with `includePatch: false` so selecting a commit does not load a
large patch unnecessarily.

Selected file rows should use a full-row highlight frame, not just text color,
so selection remains obvious when file-type icon colors and Git status colors
are also present.

Desktop file trees may support drag-to-move for files and directories through
the typed file rename/move mutation. Drop targets should be directories only,
including the workspace root, and must reject no-op moves, moving into the same
path, and moving a directory into one of its descendants. For compact directory
chains, dragging the row should move the first displayed segment so the whole
chain moves together, while dragging a hovered segment should move that specific
directory. Segments may also act as directory drop targets when doing so keeps
the target unambiguous. While dragging inside a scrollable file tree, hovering
near the top or bottom edge should auto-scroll the list so users can move items
beyond the currently visible rows. When a hovered directory drop target is
expanded, the visible rows in that directory subtree should receive a subtle
full-row range highlight in addition to the stronger target-row highlight, so
the destination scope is clear. Visible non-directory rows inside an expanded
directory may also accept drops by resolving the destination to their parent
directory, so users do not have to release exactly on the directory row after
the intended folder is already expanded. Do not make every draggable row or
segment show a persistent hand/grab cursor in its normal hover state; keep the
normal file-tree cursor calm and reserve grab-style cursor feedback for the
active drag state.

File tree typeahead should be scoped to currently rendered rows only. When the
file tree panel has focus and users type characters, show the current typed
buffer in the panel without truncating it, highlight visible files and visible
directory segments whose displayed names contain that exact continuous text,
and mark the matched substring characters with a subtle background. Keep that
substring highlight stable until the user deletes the entire typed buffer,
presses an explicit clear key such as Escape, or focus leaves the file tree
panel; do not clear it through a short inactivity timer. Do not search folded,
unloaded, or otherwise hidden descendants.

Desktop file trees should provide a right-click context menu on both rows and
empty file-tree space. Row context targets should act on that file, directory,
symlink, or compact-chain segment target; empty-space context targets should
act on the workspace root or currently shown root so users can create or paste
even in an empty directory. Keep filesystem mutations behind typed file hooks
and backend service commands instead of direct browser-only state updates.
File explorer panel headers may include compact workspace-level actions such as
a fullscreen toggle and an Open With dropdown. Fullscreen should enlarge only
the right-rail file panel surface and keep a clear exit affordance in the same
header. Header Open With actions operate on the workspace root and should show
stable system actions such as File Manager and Native Terminal plus only
backend-detected installed IDE/project tools; do not hard-code unavailable IDEs
in the UI, and do not pass arbitrary shell command strings from React. When
space allows, prefer a split button: the primary side shows the currently
selected tool icon only and directly opens the workspace root with that tool,
while the chevron side only opens the tool menu. Before the user selects a
tool, the primary side should show the same generic Open In icon used by the
menu entry.
Menus should include create file/folder, cut, copy, paste, copy relative path,
copy absolute path, copy file name, rename, delete, and Open In actions where
the current target supports them. Destructive delete still requires explicit
confirmation through an app-styled Dialog, not a native `window.confirm`, and
Open In must use desktop shell capabilities only after resolving the selected
relative path against the workspace root. The Editor Open In action must be
disabled for directories, symlinks with unknown targets, compressed archives,
media, fonts, executables, database files, Office/PDF documents, and other
known binary-like extensions such as `gz`. Default App and Native Terminal Open
In actions should call backend/Tauri file commands with the workspace-relative
path, not construct absolute filesystem paths in React; Native Terminal opens a
directory directly and a file's parent directory. Row and empty-space Open In
menus should also include backend-detected IDE/project tools, grouped separately
from fixed system actions, and call the typed open-with-tool command for the
current context target path. File rows should not show
persistent or hover-only trailing delete icons; keep destructive actions in the
context menu or editor chrome. New file/folder actions should insert an inline
pending row under the target directory with a focused name input; Enter or blur
commits the typed name, Escape cancels, and empty input cancels without
mutation. Guard the pending row against duplicate Enter/blur submission until
the create mutation settles, and prefer read-only/submitting styling over
disabling the input if disabling would trigger blur and re-enter the commit
path. Rename must use the same inline input interaction in the existing row or
compact-chain segment instead of a native prompt. Inline create/rename
validation or mutation errors should render beneath the pending input with
wrapping text so narrow right rails do not hide the message horizontally. When
inline rename is started from a Radix context menu, defer mounting/focusing the
input until after the context menu has closed; otherwise the menu's close-time
focus restore can blur the new input and commit the unchanged name, making edit
mode appear to flash and immediately exit. Directory rename must update every
visible file-tree cache entry whose path or parent path is the renamed directory
or one of its descendants, and must also copy expanded subtree query cache keys
from the old directory path to the new directory path; otherwise stale expanded
subtree data can make the folder appear to revert even though the filesystem
rename succeeded.
If the app has a global native `contextmenu` suppressor, it must skip
Radix/shadcn context menu triggers so Radix can receive the unmodified
right-click event and position the custom menu. While a row context menu is
open, the target row should use the same full-row selected frame as normal file
selection. If users right-click a different row while a context menu is already
open, the previous menu should be replaced by a newly positioned menu for the
new target.

Wrong:

```tsx
const iconByExtension = new Map([["md", BookOpenText]]);
const colorByExtension = new Map([["md", "text-blue-400"]]);
```

Correct:

```tsx
const iconByExtension = new Map([
  ["md", { icon: BookOpenText, tone: "markdown" }]
]);
```

## Rendering Performance for High-Frequency Workbench Panels

The desktop workbench owner component subscribes to high-frequency state
(terminal polling, git status, file tree, chat streams). Any panel it renders —
especially the compound preview panel, whose tab strip renders one Radix
`ContextMenu` tree per tab — must be isolated behind `memo` boundaries with
referentially stable props, or every unrelated state tick re-renders the whole
panel tree and the UI feels sluggish as tab count grows.

### Convention: memo boundaries need stable props end to end

**What**: Wrapping a component in `memo` is only half the contract. Every prop
passed to it (and to memoized children like `PreviewTabButton`) must be
referentially stable: callbacks via `useCallback`, derived arrays/maps/values
via `useMemo`, and constant fallbacks as module-level constants (e.g.
`const EMPTY_OPEN_TOOLS: FileOpenTool[] = []`), never fresh `[]`/`{}` literals
or inline arrows in JSX.

**Why**: A prior perf pass found `PreviewTabButton` was already `memo(...)` but
completely ineffective because the pane view passed six inline handler consts
and a per-tab `openTools.filter(...)` array — new identities every render.

**Wrong**:

```tsx
<PreviewTabButton
  detectedOpenTools={fileOpenPath ? openTools.filter((t) => t.kind === "ide") : []}
  onOpenTabInEditor={(tab) => { /* inline const or arrow, new identity per render */ }}
/>
```

**Correct**:

```tsx
const ideOpenTools = useMemo(() => openTools.filter((t) => t.kind === "ide"), [openTools]);
const handleOpenTabInEditor = useCallback((tab: PreviewTab) => { ... }, [onOpenFileForEdit]);

<PreviewTabButton
  detectedOpenTools={fileOpenPath && selectedWorkspaceId ? ideOpenTools : EMPTY_OPEN_TOOLS}
  onOpenTabInEditor={handleOpenTabInEditor}
/>
```

Per-item shared derived state (such as the closable-tab count feeding every
tab's context-menu enablement) must be computed once per pane with `useMemo`,
not rescanned inside each tab render.

> **Warning**: The repo ESLint config does not enable
> `react-hooks/exhaustive-deps`. Dependency arrays for new `useCallback`/
> `useMemo` hooks must be audited manually; list every component-scope reactive
> capture. React-query `mutation.mutate` and Zustand actions are stable and safe
> to depend on directly.

> **Warning**: Do not replace the per-tab Radix `ContextMenu` in the preview
> tab strip with a single shared context menu. That direction was tried and
> rolled back because it felt slower in desktop testing; do not reapply it
> without profiling evidence.

## Permission Components

Permission UI must show:

- Requested action.
- Provider/session/project context.
- Risk category.
- Details and diff/command preview where applicable.
- Available responses.
- Which device/user resolved it after completion.

Primary approve/deny actions must be reachable by thumb on mobile. Dangerous
actions need clear confirmation, especially terminal commands, file deletion,
Git revert, push, and native config export.

In the conversation timeline, an adjacent `Command` and command-risk
`PermissionRequest` from the same turn form one interaction. Render the command
once, put the approval actions in its footer, and let the pending permission
override any provisional `Running` label. Do not stack a second permission card
that repeats the same command.

Permission presentation is a user-facing projection, not a dump of provider
transport details. Parse structured input to recover actionable fields such as
the command, arguments, and working directory, while suppressing correlation,
routing, and response-option fields such as `requestId`, `toolCallId`, `tool`,
and `options`. A standalone permission card may retain additional clearly
user-facing details, but raw JSON and provider bookkeeping do not belong in the
message body.

When a turn is blocked on approval, both the command card and the pending-turn
footer must say that confirmation is awaited; neither may imply that execution
is already running. Resolved historical permissions keep their outcome and no
longer render response buttons.

## Provider Components

Provider UI must show Vibex Provider Profiles, not raw config files. Components
for runtime injection preview should display redacted env, headers, endpoints,
SDK options, CLI args, and temporary config overlay paths.

The Agent detail surface is a user-facing authentication and Profile-management
surface, not a diagnostics console:

- Render dynamically advertised Agent, environment, and terminal auth methods
  before the selected Agent's Provider Profiles.
- Keep method choices as separated rows within one authentication section; do
  not nest decorative method cards inside an outer card.
- Secret environment fields use masked inputs and expose only a configured
  marker plus an explicit clear action. Optional fields are labeled; exact
  Agent-provided environment names remain visible.
- The native Desktop Provider Profile API Key editor is the deliberate local
  exception: it may resolve the saved value through `DesktopRuntime`, place it
  in a masked `InputState`, and expose the standard eye toggle. Do not represent
  a configured key with a fixed `***` placeholder because the toggle would have
  no original value to reveal. The plaintext remains confined to that local
  editor state and the Secret mutation request.
- Render logout only when advertised. A terminal method opens the shared
  Terminal surface with a close action and explicit running/success/failure
  state.
- Do not render runtime verification, runtime-option snapshots, Provider
  projection internals, raw ACP payloads, or resolved authentication-method
  credential values in the Agent detail surface. The local Provider Profile
  editor exception above applies only to its explicit masked API Key control.

Native export UI must always include diff, backup, atomic write, and rollback
information.

## Styling

- Use semantic tokens from `crates/vibex-ui/theme/tokens.json` across desktop and native mobile GPUI. See [Themes](#themes) before adding or changing a palette or a role.
- Every panel integrated in the right rail — files, Git, and the child Agent
  timeline — paints the shared `right-rail-surface` token as its base, and the
  section washes inside it layer that same token rather than `sidebar` or
  `background`. A rail panel that paints another surface token reads as a
  different pane from its neighbours.
- Preserve dark mode as a first-class path, and keep every curated theme in both appearances equally readable.
- Use shared GPUI/gpui-component primitives; legacy React may keep shadcn/Radix until cutover.
- GPUI delete, remove, clear, and destructive close actions must use the shared
  `icons/vibex/trash-2.svg` glyph. Do not use `IconName::Delete`: the locked
  component library renders it as a backspace-style symbol rather than a trash
  can, which makes destructive actions ambiguous. Conditional actions must
  return `Icon` values from every branch:

  ```rust
  // Wrong: renders the backspace-style delete glyph.
  Button::new("delete-item").icon(IconName::Delete);

  // Correct: uses the shared destructive-action glyph.
  Button::new("delete-item").icon(Icon::default().path("icons/vibex/trash-2.svg"));

  // Correct: both conditional branches resolve to Icon.
  button.icon(if clearing {
      Icon::new(IconName::Undo2)
  } else {
      Icon::default().path("icons/vibex/trash-2.svg")
  });
  ```

  Desktop source-contract coverage must reject `IconName::Delete` in
  `apps/desktop/src/app.rs` and `apps/desktop/src/management.rs`.
- Text-bearing overlays such as dialogs, sheets, dropdown menus, selects,
  context menus, command palettes, and tooltips should avoid scale/zoom
  animations and backdrop blur. In Tauri/WebKit these effects can keep text on
  a composited layer and make glyphs look soft or fuzzy. Prefer opacity and
  slide-only transitions with opaque `bg-popover` surfaces. For centered
  dialogs, prefer `inset` plus auto margins over translating the content
  container with `transform`; transform-based centering can soften all text
  inside the dialog.
- Do not default to flat, generic layouts when implementing new screens. Follow the
  current GPUI Desktop workbench and its domain-component language.

### Themes

`crates/vibex-ui/theme/tokens.json` is keyed by theme id. Each entry carries a
display name, the appearance it is authored for (`light` or `dark`), the full
semantic role map, and a syntax highlight block. `defaultTheme` names the
product default for each appearance. The file is the only place a built-in
palette is authored; `scripts/generate-tokens.mjs` validates it, converts OKLCH
to sRGB, and emits `crates/vibex-ui/src/generated_tokens.rs`.

- **A theme variant belongs to exactly one appearance.** A light palette is not
  a valid dark selection; resolvers reject the mismatch and fall back to the
  appearance's default rather than painting unreadable text.
- **Light and dark selections are independent.** Persisted state stores one
  theme id per appearance, so any light palette can pair with any dark one.
  Never collapse them into a single "current theme" setting.
- **All themes carry the same role set.** A new role must be added to every
  theme in `tokens.json`; the generator rejects a file whose themes disagree on
  role names or order. Add the role to the default themes first, then to the
  curated ones.
- **Resolve colors through the active theme, never a fixed pair.** Use
  `cx.theme()` for component surfaces and `theme::semantic_color(name, is_dark)`
  where no context is available. A missing role panics by design: it is a
  build-time contract between the token source and the call site.
- **Derived tones follow the theme.** Washes, scrims, and mixed plates must be
  computed from the active theme's own background or foreground so a warm or
  tinted palette does not receive neutral grey chrome.
- **Contrast is a gate, not a preference.** Body and muted text must clear
  4.5:1 against the surface they are painted on, in every theme.
- **The gpui-component palette is completed, never left partial.**
  `Theme::change` reloads gpui-component's own palette, so every token an
  appearance pass does not assign keeps a stock neutral color. After mapping
  the product roles, a client calls
  `vibex_ui::apply_component_palette(theme, active_theme)` inside
  `Theme::update(cx, |theme| ...)`, which publishes the result to the base layer
  that owns scrollbars, resize handles, and the text view defaults and refreshes
  every window. Skipping either step is what leaves switches, segmented tabs,
  outline buttons, and skeletons grey under a tinted palette. Write the theme
  through `Theme::update`, not `Theme::global_mut` plus a manual
  `Theme::sync_base`: only the kit's write path also reconciles the color and
  token maps and keeps the projection in step.
- **Token ownership is explicit.** `CORE_TOKENS` is what a client maps before
  the bridge runs (surfaces, text, borders, washes, high-contrast overrides);
  `COMPONENT_TOKENS` is what the bridge owns. The two must together cover every
  color token gpui-component defines — the bridge's coverage test fails on a
  framework upgrade that adds one, so a new token is a decision rather than a
  silent stock color.
- **Component colors derive from the active theme; they are not authored
  twice.** Where the catalog owns a matching role the bridge uses it directly
  (`switch` ← `muted`, `danger` ← `destructive`, `success` ← `chart-2`,
  `info` and `link` ← `chart-category-1`). Elsewhere it derives from the theme:
  status inks take the pole that contrasts most with their plate, hover and
  pressed plates mix toward the theme foreground, and `_light` swatches mix
  toward the theme background.
- **A scrollbar track paints nothing; the thumb is the scrollbar.** One
  `scrollbar` token paints the bar of every pane, and those panes are different
  tones — the page, the sidebar, a card, a popover, a settings module. Authoring
  the track as any one of them draws a stripe of that tone through the others,
  which is what a page-colored lane across a sidebar list looked like. The
  bridge therefore maps `scrollbar` to the theme background at zero alpha: the
  track takes whatever plate it lies on, and over a wallpaper it shows the veil
  the region already painted, so `let_wallpaper_through` must leave it alone
  instead of giving it the raised alpha back. Keep the thumb opaque
  (`scrollbar_thumb` ← `border`, `scrollbar_thumb_hover` ← `muted-foreground`);
  it is what makes the position readable without a groove.

Users can add their own palettes by dropping a theme file into the `themes`
directory under the app home. A file names only the roles it changes;
compilation starts from the built-in default for the entry's appearance and
re-derives every unpinned `*-foreground` against the surface it is painted on.
A malformed entry is reported and skipped without hiding its valid siblings,
and a user theme may shadow a built-in id. `crates/vibex-ui/theme/example-theme-file.json`
is the copy-pasteable reference and is kept compiling by a test.

## Accessibility

- Interactive cards need keyboard focus states.
- Collapsible cards need accessible expanded/collapsed state.
- Dialogs and command palettes must trap focus.
- Controlled dialogs whose trigger is rendered outside their Radix `Dialog` root must
  capture the opening element and restore it after Escape, Cancel, or close when that
  element is still connected. Do not prevent Radix close autofocus when the original
  trigger was removed by the completed action.
- Workbench dialogs that can open at narrow desktop widths should keep the
  shadcn/Radix `DialogContent` centered unless intentionally anchored, size
  against viewport margins such as `calc(100vw - 2rem)` and
  `calc(100vh - 2rem)`, and keep the outer content non-scrolling when possible
  so the built-in close button remains reachable.
- Long dialog forms should split their layout into a bounded field scroll area
  and a `DialogFooter` with `shrink-0`, so submit/cancel actions do not float in
  the middle of form content when the available height is narrow.
- Dialogs that use a `flex` column shell with `flex-1` body content and
  `overflow-hidden` must set an explicit viewport-bounded height, not only
  `max-height`; otherwise a transform-free `h-fit` dialog shell can collapse the
  body region and leave only the header visible.
- Approval buttons need labels that describe the action, not only icons.
- Terminal views need copy/select behavior that works without pointer-only
  interactions.

## Anti-Patterns

- Do not render raw JSON provider events as user-facing UI.
- Do not create separate Claude and Codex timeline component trees.
- Do not put destructive actions in icon-only buttons.
- Do not make mobile controls depend on hover.
- Do not append a trailing ellipsis (`…` or `...`) to buttons, menu items, or dropdown trigger labels — even when clicking opens a dialog, confirmation, picker, or separate flow. Use clean verb/noun labels (`Open`, `打开`, `Browse`, `Delete`, `Edit`) instead.
