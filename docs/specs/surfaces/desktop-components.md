# Desktop Components

Vibex UI components make Agent activity, local workspace state, and remote
approval flows readable across desktop and mobile. `apps/desktop` (Rust + GPUI)
is the authoritative visual, interaction, and information-architecture baseline.

See also:

- [Desktop Composer & Sidebar](./desktop-composer-sidebar.md)
- [Desktop Styling & Themes](./desktop-styling-themes.md)
- [Desktop Surfaces](./desktop-surfaces.md)
- [Desktop Lifecycle](./desktop-lifecycle.md)
- [Timeline Presentation](./timeline-presentation.md)
- [Mobile Native](./mobile-native.md)

## Layout Components

PC desktop uses a multi-panel workbench:

- Left navigation for projects and conversations.
- Central area for Agent chat, editor, terminal, or integrated workspace tabs.
- Right rail for files, Git, details, or contextual panels.
- Collapsible sidebar, file panel, Git panel, and terminal panel.
- Split panes and tab navigation.

Keep layout state explicit and serializable enough for persistence or restore.
Mobile single-task list-to-detail navigation is specified in
[Mobile Native](./mobile-native.md).

## Top Bar Critical Actions

Top-bar actions that open core surfaces — such as mobile pairing and settings —
must remain reachable at narrow desktop widths. Keep these controls outside the
shrinkable title, path, and status content flow by anchoring them to the right
side next to native window controls and reserving matching right-side padding on
the draggable title region.

Do not hide critical top-bar actions at narrow widths. Non-critical status
badges may hide first, while buttons that open pairing, settings, or other
primary workbench controls stay visible.

Icon-only top-bar controls and right-rail activity/plugin buttons must expose a
tooltip whose text matches the button's accessible label. For right-edge
activity bars, place tooltips on the left side so they remain visible inside the
workbench viewport. Keep icon-button tooltips subtle and arrowless; the label
text is the affordance. Icon-button tooltips should wait about one second before
opening so rapid scanning does not create visual noise, and they should close
immediately when the pointer leaves the trigger rather than staying hoverable
and covering adjacent buttons.

For GPUI controls: a `gpui_component::Button` with a visible `.label(...)` uses
that label as its AccessKit name. An icon-only button may use `.tooltip(...)` as
the accessible-name fallback, and the rendered button must project the resolved
value through `aria_label`; giving the floating tooltip itself `Role::Tooltip`
does not name its trigger. When both are present, the visible label wins so
explanatory tooltip copy cannot replace the command's short accessible name.

## Documentation Help Buttons

A surface that needs a help affordance uses `gpui_ext::docs_help_button(id,
label, url)` rather than composing its own glyph button. The helper owns one
geometry (a 24px ghost target with a 14px `circle-question-mark` child, matching
the panel headers around it), sets `label` as both tooltip and AccessKit name,
and passes the URL through `validate_external_open_url` before the platform
opens it. Documentation pages live as `DOCS_*_URL` constants in the same module
so a domain change is one edit, and the glyph stays a child rather than
`Button::icon` so the frame owns its size. `gpui_ext` tests assert every docs
URL passes the external-open boundary and that the glyph is in the asset bundle,
because an unregistered icon path renders as nothing with no error.

## Window Chrome

### Window Caption Controls

The workbench draws its own minimize/maximize/close buttons only when it owns
the caption. The decision is one platform policy in `apps/desktop/src/app/helpers_layout_composer.rs`
(`resolve_window_controls`); the title bar only renders what that policy returns.

- macOS keeps its AppKit traffic lights, so the workbench draws nothing.
- Windows keeps the right-hand trio. GPUI maps those buttons to system hit areas
  (`WindowControlArea`), so the system runs the command, owns Snap Layouts, and
  keeps the native title-bar double click.
- Linux draws caption buttons only when the compositor negotiated client-side
  decorations. A compositor that answers `xdg-decoration` with `SERVER_SIDE`
  (Hyprland does) owns the caption, and painting a second one duplicates it.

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

### The Window Title Still Names the Application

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

### The Native Appearance Follows the Theme

A window that keeps AppKit's traffic lights also keeps AppKit's window border,
and AppKit paints both from the application's effective `NSAppearance` rather
than from the pixels a surface happens to paint. In the unfocused state that
tone is a dimmed neutral the system derives itself, so a light theme left on a
dark Mac hands macOS a dark-mode chrome against a light title bar: the inactive
lights come out near-white and read as gone until the window is focused or
hovered. No amount of layout, `traffic_light_position`, or repaint work changes
that — the buttons are drawn, in the wrong tone.

`theme::apply_appearance` therefore pins the native appearance to the theme
before it resolves the mode (`pin_native_appearance` ->
`App::set_window_appearance`): `Light` and `Dark` state their own side, and only
`System` clears the override so AppKit follows the OS. Two rules keep it honest:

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

### Floating Window Chrome

`render_title_bar` is an overlay, not a layout row: it is positioned against the
window (`absolute().top_0().left_0().right_0()`) and paints above the shell but
below overlays. Every column that must not underlap it reserves
`TITLE_BAR_HEIGHT` at its top — the inline sidebar, the workbench column, the
preview and right-rail panels, and the activity rail — so a panel reads as a
column under the bar instead of a surface behind it, while every column keeps
its full height.

The strip splits its treatment at the sidebar seam. The workbench end (the main
segment and the right cluster) paints the chrome surface and the closing
hairline, which is a child of the bar rather than a border so it can start past
an open sidebar — a rail that is open runs its own tone and seam up to the
window edge, and nothing separates it from the chrome. The control cluster owns
no surface at all: it keeps only the reserved width (the docked sidebar's width,
or the collapsed width) so the session title stays aligned with the workbench
column, and its controls keep one set of metrics — a square
`TITLE_BAR_CONTROL_SIZE` control, a `TITLE_BAR_CONTROL_GAP` inside a group, a
`TITLE_BAR_GROUP_GAP` between groups, and a `TITLE_BAR_CLUSTER_PAD` inset.

Anything interactive placed in the top `TITLE_BAR_HEIGHT` of a column without
that reservation is covered by the drag region, and a press on it starts a
window move instead of the control's command. A collapsed right rail draws no
seam of its own: the activity strip only adds its divider while the panel it
belongs to is open. The management view's compact sidebar limits read
`TITLE_BAR_HEIGHT` too, so the chrome height lives in one constant.

### Embedded Terminal Window

A terminal-mode session is not the workbench column: the column frames the
Agent's TUI so it reads as a window set into the app.
`render_session_terminal_page` paints a `SESSION_TERMINAL_FRAME_INSET` gutter in
the sidebar tone around `session-terminal-window`, which clips its contents with
the column background and `SESSION_TERMINAL_WINDOW_RADIUS` corners.
`TerminalSurfaceMode::Session` therefore paints no background of its own
(`paints_surface_background` is false): an opaque grid fill is a rectangle, and
it would square off the corners the window cuts. The surface still keeps its own
cell inset (`SESSION_TERMINAL_PADDING`, wider than the composer's inline inset),
so the window's arc never falls on a glyph and the grid stops short of the frame
on all four sides.

The page draws no header. A terminal session's title, Agent, and capability
state already ride the title bar and the sidebar row; a second row repeating the
title costs the grid height without telling the reader anything new. Status that
has no home there belongs in the Agent's own TUI, which owns the window's whole
body.

A wheel over a program that reports its own mouse state (`modes.mouse_reporting`,
unless shift is held for local scrollback) is forwarded as a mouse report, and
that report must carry the cell under the pointer (`cell_at_position`, with the
grid's middle as the fallback for the insets). A full-screen CLI hit-tests the
wheel against its own layout: the transcript scrolls under the pointer and the
header does not, so reporting every wheel at (0, 0) lands on the header and the
reader sees a terminal that will not scroll.

## GPUI Interaction & Entity Rules

### Button Hover Ownership

The kit's `gpui-component` `Button` renderer owns the enabled/unselected hover
style. Do not call GPUI's generic `InteractiveElement::hover` directly on a
`Button`: the caller populates the base element's hover slot, then
`Button::render` tries to populate the same slot and GPUI panics with
`hover style already set`. Use a built-in `ButtonVariants` style and shared
theme tokens. Use `.on_hover(...)` only when an event callback is required; it
does not replace the visual hover contract. If a genuinely new visual variant is
needed, express and test it through the component variant API or a dedicated
semantic control instead of stacking a second generic hover refinement.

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
GPUI fixture because compile-only and model tests do not execute
`Button::render`. The Code Workbench source contract additionally rejects a
direct hover override on its preview-tab add button.

### Entity Update Reentrancy

GPUI leases each `Entity<T>` exclusively for the duration of an `Entity::update`
call. Any synchronous `update`, `read`, or `read_with` against an entity that is
already leased on the current call stack panics at runtime (`double lease` /
re-entrant borrow). This applies to **reads as well as writes**, and wrapping a
call in `WeakEntity::read_with(..).ok()` or `WeakEntity::update(..).ok()` does
**not** convert a lease panic into an `Err`.

Treat these four patterns as mandatory re-entrancy boundaries in `apps/desktop`:

1. **Cross-entity callbacks and hand-offs**: an update callback on entity `A`
   must not synchronously update or read `A` through another handle (including
   when a sibling workbench callback publishes a result back to `A`, or when a
   view such as `FoundationSettings::activate_settings_section` runs inside
   `VibexWorkbench::update` and needs to call back into `VibexWorkbench`). Keep
   local state mutations inside the active callback and defer the cross-entity
   hand-off to the end of the effect cycle with `cx.defer`:

   ```rust
   let settings = self.settings_view.clone();
   cx.defer(move |cx| {
       let _ = settings.update(cx, |settings, cx| {
           settings.operation_note = note;
           cx.notify();
       });
   });
   ```

   For example, `FoundationSettings::activate_settings_section` is reached from
   callbacks that run inside `VibexWorkbench::update` (the sidebar's More menu,
   the General page's Manage button, and the command palette), so every section
   that touches the workbench defers that touch (`request_archived_sessions_load`,
   `request_storage_usage_probe`, `request_about_update_check`).

2. **Parent-to-child updates and delegates**: when a parent entity updates a
   child entity or refreshes an entity-backed delegate (`TableDelegate`, list
   delegates), never let the child or delegate upgrade and read the parent
   inline. Snapshot the required parent data before entering the child update
   and pass owned values across the boundary (see
   [GPUI Parent / Child Entity Updates](./desktop-state.md#gpui-parent--child-entity-updates)).

3. **Window activation (`activate_window`)**: activating a separate window from
   inside an entity update (for example raising an existing detached preview,
   session pop-out, Computer/Phone panel, Bot Live pill, or plugin floating
   window, or raising the main window on dock-back) can synchronously deliver
   the main window's `observe_window_activation` callback on native platforms.
   Because that observer updates `VibexWorkbench`, inline activation panics.
   Always defer activation through `crate::gpui_ext::defer_window_activation`
   (or `cx.defer` when stale-handle recovery is needed, checking
   `cx.windows().contains(&handle)` synchronously first and retaining a deferred
   `.is_err()` fallback):

   ```rust
   // Wrong: synchronous OS activation can re-enter `observe_window_activation`.
   let _ = handle.update(cx, |_, window, cx| {
       window.activate_window();
       cx.activate(true);
       window.refresh();
   });

   // Correct: runs at the end of the effect cycle after entity leases end.
   defer_window_activation(handle, cx, true, |window, _| window.refresh());
   ```

4. **Owned-window removal (`remove_window`)**: calling
   `handle.update(cx, |_, window, _| window.remove_window())` synchronously
   drops `Box<Window>` during `trail()`, which both invokes `on_window_closed`
   observers and destroys the native window — returning OS focus to the main
   window and potentially firing `observe_window_activation` inline. Always
   `.take()` / remove the handle from entity state first (so close observers
   never clear a replacement window or stop a handed-over stream), then defer
   teardown through `crate::gpui_ext::defer_window_removal` (or `cx.defer` with
   a closing-window guard cell such as `preview_window_closing` /
   `closing_window_id` when the close observer performs a hand-back):

   ```rust
   // Wrong: destroys the native window while `VibexWorkbench` is still leased.
   if let Some(handle) = self.computer_panel_window.take() {
       let _ = handle.update(cx, |_, window, _| window.remove_window());
   }

   // Correct: state is detached synchronously; OS window teardown is deferred.
   if let Some(handle) = self.computer_panel_window.take() {
       defer_window_removal(handle, cx);
   }
   ```

**Testing requirement:** GPUI's `TestPlatform` delivers
`observe_window_activation` asynchronously on the foreground executor, so a test
that only calls a method and waits for `run_until_parked()` will not catch an
inline activation bug. Behavioral GPUI regression tests must assert directly
inside the entity's `update` closure that `cx.active_window()` has not yet
switched and `cx.windows().contains(&handle)` is still `true` before the update
returns, then verify activation/removal completed once `cx.update` flushes
effects. For removal paths, also register a synchronous `cx.on_window_closed`
probe that updates the owning entity directly — any inline `remove_window()`
regression will then fail immediately with a double-lease panic.

### Cached Views Take Their Size From the Cache Style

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
it is painted in (see `apps/desktop/src/management/provider_workspace/route_stage.rs`).

### Dialog Input Lifetime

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
looks like an unresponsive control. The exception is a rejection raised while
the dialog is still open for a correction that is not tied to a field: route it
through the hint layer, which stacks above every dialog.

### Post-Mutation Scroll Timing

When a GPUI action changes text or other content whose layout determines a
scroll range, do not calculate the final scroll target in the first
`on_next_frame` callback. GPUI runs next-frame callbacks before that frame's
`draw`, so the first callback can still observe the pre-mutation layout and
clamp the requested offset against a stale scroll range. Use the first callback
as a layout barrier and apply the cursor or item reveal from a second next-frame
callback after the updated content has been drawn.

Cover this behavior with a real GPUI layout test. The test must perform the
content mutation in the same action order as production, advance both frame
boundaries, and assert that the target range is actually laid out inside the
viewport. A source-string assertion or a test that only checks callback
registration does not prove scroll behavior.

## Light Hints

Transient feedback that answers an action the user just took — create, save,
delete, test, copy a link, pair a device, generate a code, clear storage, apply
a filter, reject a setting — is a light hint and must be pushed onto the
workbench's top hint layer (`hint_layer::push`). A panel must never hand-roll a
fixed, non-dismissible banner, strip, or colored box in its own layout for
action results. Review any new panel for a `.when_some(self.error…, …)` or
`.when_some(self.notice…, …)` strip before shipping it.

**Why:** An in-panel strip sits between the reader and the controls it
describes, shifts the form down after the click that caused it, cannot be
dismissed, and forces the page to remember to clear it on the next action. The
hint layer already paints above sheets and dialog backdrops (`HINT_LAYER_PRIORITY`
between the dialog band and the popup band — see [Overlay Layer Z-Order](#overlay-layer-z-order)),
auto-hides, is click-dismissible, and replaces duplicates by `.id::<T>()`
instead of stacking them. The mobile counterpart is
[Mobile Notices Are Toasts](./mobile-native.md#mobile-notices-are-toasts).

### Pushing Hints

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

When the producer has no `Window` (an async callback or background task), keep a
`pending_hint: Option<PendingHint>` on the owner entity — never a persistent
"current notice" field — take it in `render`, and push inside `window.defer` so
the layer is mutated between frames without re-entering render or the producing
update (`apps/desktop/src/im_channels.rs` is the reference):

```rust
fn hint(&mut self, tone: NotificationType, message: impl Into<SharedString>) {
    self.pending_hint = Some(PendingHint {
        tone,
        message: message.into(),
        copy_text: None,
    });
}

fn present_hint(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let Some(pending) = self.pending_hint.take() else { return };
    window.defer(cx, move |window, cx| {
        Theme::global_mut(cx).notification.placement = Anchor::TopCenter;
        hint_layer::push(
            window,
            hint_notification(pending.tone, pending.message)
                .id::<ImChannelHint>()
                .autohide(!matches!(pending.tone, NotificationType::Error)),
            cx,
        );
    });
}
```

Wrong vs Correct:

```text
Wrong:   self.notice = Some("Channel deleted."); -> a green strip pinned at the
         top of the panel, pushing the form down, with no way to dismiss it.
Correct: self.hint(NotificationType::Success, "Channel deleted."); -> a
         top-centered hint card above the dialog, replaced by the next result.
```

Rules that keep the pattern consistent:

- Build every hint through `hint_layer::hint_notification`. It carries the
  message the card paints, and the card carries the one icon button that copies
  that message whole, or the hint's `.copy_text` when it has one. A hint built
  on the kit's `Notification` instead paints plain, unselectable, uncopyable
  content — including the error text the user most often needs to paste
  somewhere else — and brings back the close button the card deliberately omits.
  A source contract in `apps/desktop/src/app/tests/` rejects the kit's card in every
  file that raises hints.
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
  joins the card and never also writes the composer's error strip. A send
  refused before it became a turn left no record, so the strip keeps the reason
  readable until it is dismissed. A new session's first message always lands on
  the card, because the reader may have left the session by then, and that card
  only turns autohide off when the message never became a turn.
- A card may summarize something longer. `.copy_text(details)` hands diagnostics
  (or an action output such as a pairing code or URL) to the copy button, whose
  label then says it copies details, so the card stays one readable line and the
  raw text can still leave the app. A hint that replaces a mounted one with the
  same id merges what the older one could copy, line by line and in arrival
  order: the reports need not know the same things — only the timeline holds the
  provider's own words — and they need not arrive in a fixed order.
- Pick the type from the meaning, not the page: `Success` for a completed
  action, `Error` for one that failed, `Info` for a neutral result, `Warning`
  for one the user should look at. Do not paint a failure with a success tone.
  Error hints may stay until dismissed (`autohide(false)`); success and info
  hints autohide.
- Keep a message that is still true on screen as state instead of a hint:
  connection status with a retry affordance, loading and progress lines, and
  persistent error banners with a recovery action are not light hints.
- Keep field-scoped validation inside the dialog or field that rejected the
  value (dismissible with the surface that owns it); the hint layer is for
  results, not for pointing at the control that needs correcting.

### The Hint Card Is the Workbench's, Not the Kit's

`hint_layer` (`apps/desktop/src/hint_layer.rs`) owns the card as well as the
layer. A kit `Notification` is sealed: it always paints a close button in its
top right corner, revealed on hover, and dismisses on a click only when the
caller opts in with `.on_click`. A hint is a message, not a form, so the
workbench paints its own card — tone glyph, message, copy button — on the kit's
toast stack and lifecycle (`gpui_base::{ToastManager, ToastStack}`), which keeps
the enter and exit transitions, autohide, replace-by-id, and
hover-pauses-the-countdown behavior. The card keeps the kit notification's
geometry and elevation, and the manager's durations stay in step with the card's
animation because the manager unmounts an ending hint on its own clock
(`hint_motion`).

- The whole card dismisses; there is no second close control. A middle click and
  Escape do the same. Escape works while the keyboard is on the layer (the stack
  is a tab stop and the copy button sits inside it), which is what keeps a hint
  that outlives its autohide — a failed session fork — dismissible without a
  pointer.
- The card is a plain message with no hover-revealed affordance, so nothing has
  to be discovered by pointing at it. Dismissal is never the only way out: the
  card auto-hides unless the hint asked for `.autohide(false)`.
- `.on_click` on a hint is what the press does *besides* dismissing — the
  dev-server notice opens the browser panel that way. The card dismisses first
  so the notice never outlives the answer to it.

The copy button owns two interactions that a hint must not lose, and each one is
covered by a test in `apps/desktop/src/app/tests/`:

- A press on the button is also a click on the card, and the card dismisses
  itself on any click. The press stops propagating at the button, so copying a
  message does not take it off the screen before the user has read it.
- A button takes focus on mouse down unless the press is prevented. The kit's
  `Button` prevents it, and the test pins that: copying a hint must leave the
  caret in whatever the user was typing at.

## Overlay Layer Z-Order

Since GPUI Kit 0.7.0 the window root owns the overlay layers: `gpui_base::Root`
— the type `gpui_component::Root` re-exports — mounts the sheet, dialog, and
notification layers itself. Application views must not render them:
`Root::render_sheet_layer`, `Root::render_dialog_layer`, and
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
top-centered hint layer, for example — therefore has to be deferred at a
priority inside the band it belongs to. The workbench mounts its own as a root
plugin: `apps/desktop/src/hint_layer.rs` registers a `gpui_base::RootPlugin`
through `hint_layer::init`, hosts its own hint list and card, and defers the
list at `HINT_LAYER_PRIORITY` (99). Deliver hints with `hint_layer::push`, not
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
feedback that answers an action taken in the dialog, below `POPUP_PRIORITY` so
an open menu or the tooltip under the pointer still wins. Assert the result
against the painted scene (`window.painted_quads()`), not against the element
tree: two layers can sit in the order the root mounts them and still paint the
wrong way round.

### Resize Handles

Panel resize handles must stay below floating sidebars, drawers, dialogs, and
other overlays in z-order. The resize hot zone only needs to sit above its
owning panel content; using overlay-level priority values can make resize guides
or hover zones bleed through floating sidebar previews.

## Window Drag Selection Guard

A drag must never leave window-level text selection armed. GPUI's selection
layer anchors at any press that does not ask it not to, and while a drag is live
it ignores the pointer, so a selection left over from the press is extended by
the first moves after the release — a resize left a paragraph selected in the
pane beside the seam, and a sidebar row or group tab selected the conversation
it was dropped into.

`apps/desktop/src/selection_guard.rs` handles this once for the whole product.
It is a `RootPlugin` registered next to `hint_layer::init`, so every window root
— the workbench, the detached preview, the computer-use panel — mounts it, and
it is painted after application content so its listeners run ahead of drop
targets in the bubble phase. It clears the window selection on the first move or
release seen with `cx.has_active_drag()`, at most once per press. Text selection
never sets an active drag, so dragging inside an input is unaffected.

A control that owns a press but is *not* a drag still suppresses the selection
itself, with `gpui_base::GlobalState::suppress_text_selection` from a
bubble-phase mouse-down handler. A resizable divider cannot: its grab band
occludes, so no ancestor of it is in the press's bubble path. Group splits
therefore paint a guard band (`session_group_split_guard`) in front of each
divider — normal hit behavior, so the divider underneath still reads as hovered
and still owns the drag — whose own press suppresses the selection; the band
covers exactly the divider's grab area, placed from the shares the layout
already stores.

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

## Accessibility

- Interactive cards need keyboard focus states.
- Collapsible cards need accessible expanded/collapsed state.
- Dialogs and command palettes must trap focus.
- Approval buttons need labels that describe the action, not only icons.
- Terminal views need copy/select behavior that works without pointer-only
  interactions.

## Anti-Patterns

- Do not render raw JSON provider events as user-facing UI.
- Do not create separate Claude and Codex timeline component trees.
- Do not put destructive actions in icon-only buttons.
- Do not make mobile controls depend on hover.
- Do not append a trailing ellipsis (`…` or `...`) to buttons, menu items, or
  dropdown trigger labels — even when clicking opens a dialog, confirmation,
  picker, or separate flow. Use clean verb/noun labels (`Open`, `打开`,
  `Browse`, `Delete`, `Edit`) instead.
