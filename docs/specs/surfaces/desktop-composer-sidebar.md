# Desktop Composer & Sidebar

This specification covers the GPUI desktop sidebar, session-group multi-pane
workspace, hover-preview drawer, runtime-selector popovers, composer input and
densities, and live session activity indicators.

## Sidebar Collapse & Pin State

Project/session sidebars may collapse session groups per project. Keep the
collapsed project ids in the workbench owner rather than inside one rendered
sidebar instance, so inline sidebar, floating drawer, and hover preview all show
the same expanded/collapsed state. A "collapse all" control should snapshot the
previous collapsed-id set before collapsing every project and restore that
snapshot on the next activation. Use recognizable expand/collapse iconography
for this global control rather than history or generic chevron symbols. Pinned
sessions should keep a persistent inline marker before the session title so the
pin state remains visible when the row action buttons are hidden.

## Session-Group Multi-Pane Rendering, Borrows, Caching & Drag/Drop

A session-group workspace renders several Agent sessions side by side, and every
pane owns a complete per-session view: timeline, derived projections, scroll and
measurement state, expansions, runtime selection, and composer. Focus only moves
the keyboard — losing focus must never stop a pane's timeline from updating or
change what that pane renders. The render pass is not the whole frame, though:
virtual lists and custom elements build their rows during layout and prepaint,
after the workspace already handed the borrowed view back. Code that renders or
measures a pane's rows there has to borrow that pane's own view first
(`with_session_view_for_render` in `apps/desktop/src/app/delegation_and_stall.rs`). Resolving
payloads, expansion state, workspace paths, or row heights against whichever
view happens to be borrowed paints the focused session inside another pane and
leaves that pane's layout frozen at its first estimates, which shows up as a
timeline that stops updating and as blank bands between rows. Measurements a
pane records during prepaint belong to the same view, and the transient borrow
is deliberately unweighed so a per-row swap does not re-walk a whole timeline.

The set of sessions that hold a live view is the set of *painted* panes
(`PaneLayout::painted_session_ids`), never the presentation's live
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
re-weigh the view it borrows. Rendering runs once per pane per frame, so
anything a pane starts there is multiplied by the split: syncing auto-continue
from the composer re-entered the completion probe — a backend round trip whose
answer repaints the window — once per pane, per frame, and the workbench never
reached an idle frame. Drive such work from the events that change its inputs (a
session snapshot, an adopted timeline, a preference toggle, a countdown tick, a
submitted message) and let the pane read only what those cached. The same
multiplication applies to derived values and to elements that are not on screen:
share a projection per distinct runtime selection instead of memoizing one slot
a split thrashes, and build a closed dropdown's rows only while it is open. The
pane's own borrow is unweighed (`borrow_session_view_unweighed`); the pane hands
its own borrow back once it has been built, and the workspace drops the pane
views the layout no longer has.

A group pane owns its element tree behind a cached view boundary
(`SessionGroupPaneView` in `apps/desktop/src/app/pane_and_workbench_types.rs`). The workbench is a single
entity, so building the panes inline made every repaint cost N panes and made
one pane's animation everyone's problem: `Window::request_animation_frame`
notifies the view whose tree holds the animated element, and that view was
always the workbench. A cached pane re-renders alone, so a spinner, a shimmer,
or a scrollbar in one pane no longer rebuilds its siblings. Because the pane
still reads the workbench's state, its view observes the workbench and refreshes
on any workbench notify — that is what keeps a cached pane from going stale. The
same rule applies to any long-lived animation inside a pane: a repeating element
is a frame driver for as long as it is mounted, so it must be reserved for work
that is actually in flight. The agent thinking shimmer is the worked example: a
row's `streaming` flag outlives an interrupted turn, so the sweep asks the
session (`borrowed_session_turn_is_live`) and an idle row keeps the label
without the animation.

A drag over the group workspace is resolved per pane, and only the pane that
contains the pointer may claim the shared drop target. GPUI dispatches a typed
`on_drag_move` callback to every rendered target that listens for that drag
type, so each pane measures the same pointer against its own bounds; the
ownership check and the region both live in `session_group_pane_drop_region` in
`apps/desktop/src/app/pane_and_workbench_types.rs`. A pane the pointer is not inside must neither claim
the target nor clear a claim another pane just made — release it only while it
still owns it. Without that check the pane painted last won every move: a tab
dragged inside its own pane resolved to the "merge into this pane" region, which
is a no-op for the pane it came from, while the same drag onto the last-painted
pane still split it. A drag that has not left its own pane cannot reorder tabs,
so below the tab strip it reads as a split on the axis the pointer left the
pane's center along.

The same pane layout (`PaneLayout`) can exist without a group: an *ad-hoc split*
(`PaneHostKey::AdHoc`, `VibexWorkbench::ad_hoc_pane_layout`) opened from the
plain session view. Its entry points all go through one placement path
(`open_session_in_ad_hoc_split`): Alt-click on a sidebar row, the row menu's
**Open in split → Split right / Split down**, and a drag of a sidebar row (or a
pane tab) onto the plain session view. That view answers as a single synthetic
pane (`SINGLE_SESSION_DROP_PANE_ID`) and resolves the pointer through
`session_group_pane_drop_region`, so its regions match a group pane's: right
half splits right, the bottom band splits down, the top adds a tab. Inside the
split the group gestures apply unchanged — tab menus, tab drags, sidebar drops —
except that nothing joins or leaves a group: a sidebar drop is only placed in
the layout and a tab dropped on the sidebar leaves the split. The split is
bounded by `SESSION_GROUP_PANE_LIMIT`; a split past it is refused atomically.
At the limit the row menu's split items are disabled, and an Alt-click stays on
the split with a brief hint instead of falling through to an ordinary click.
It wins over a group for a session it holds (it is only opened explicitly);
selecting a session it does not hold leaves split view without discarding it,
and selecting one of its sessions restores it. Closing the focused pane
(title-bar button, `CloseSessionPane`, Ctrl+Alt+W / Cmd+Ctrl+W) acts only while
the split is on screen — not behind Bot mode, Settings, Usage, Management or
the new-session flow. Every change settles the split the same way: it dissolves
back to the plain view once it has nothing left to split (one pane showing at
most one session, or no session at all), so one pane with several tabs stays a
split; closing its only pane, or merging it, dissolves it. It is local to the
desktop: never written into `SidebarOrganizationState`, never synced to mobile
or remote clients, and never a reason to bump the sidebar revision.

Unlike a group, an ad-hoc split has no single-Worktree rule: its panes may show
sessions of different projects and Worktrees. The right-hand column, Git panel
and file tree follow the focused session as they always do; in
`WorkspaceStateScope::Group` a session the split shows is keyed by its own
Worktree rather than by `group:<id>`, even when it is also a group member,
because preview tabs and file paths are relative to one checkout. An empty pane
(of a split or a group) offers **New chat here**
(`open_new_session_in_pane`): a group pane opens the draft in the group's
Worktree and files it into the group; an ad-hoc pane opens it in the Worktree of
the session beside it (`PaneLayout::draft_anchor_session` — the nearest pane
before it in reading order that shows a session, else the next one). The
created session is placed in that pane (`place_new_session_in_pane`), and a
pane that disappeared while the draft was open is simply skipped.

The split is persisted per runtime authority in the additive
`DesktopUiStateV1::session_split` map (`BTreeMap<authority, PaneLayout>`, keyed
like `sidebar.arrangement_authority`; `serde(default)` and omitted while empty,
so a document without a split keeps its bytes and older builds ignore it). Every
layout change rewrites the active authority's entry and dissolving the split
removes it; moving focus between its panes writes nothing, because a restored
split takes its focus from the selected session. Loading normalizes each entry with
`PaneLayout::normalize_persisted` (bounded ids, each session once, at most
`SESSION_GROUP_PANE_LIMIT` panes, trailing panes closed first) and drops entries
with nothing to split. Switching authority parks the split
(`park_ad_hoc_pane_layout`) without touching the saved copy, and
`restore_ad_hoc_pane_layout` brings it back once that authority's session list
has loaded, dropping sessions that no longer exist and the panes they leave
empty. A restored split applies no automatic layout, so
`SESSION_GROUP_LIVE_PANE_LIMIT` (which bounds automatic layouts) is not involved;
its panes load their timelines only when painted, like a group's.

**Save as group** (title bar, beside Merge panes and Close pane) turns the split
into a session group through `create_session_group`, then gives the group the
split's arrangement and dissolves the split. Groups stay single-Worktree
(`RemoteSessionGroup.workspace_id` and the mobile Worktree cards depend on it),
so the action is enabled only when every session in the split shares one
Worktree, the split holds at least two sessions, and none of them already
belongs to a group (`SaveSplitAsGroupAvailability`); otherwise the button is
disabled and its tooltip says why.

Workbench state that a split shares has to be scoped to the pane when the
surface it drives is per-pane. The Composer geometry (surface, input, and
runtime trigger bounds), the runtime menu flags, and every popover element id
are read or keyed per pane: a popover keeps its open state under its element id
and the command menu anchors to the bounds it recorded, so one shared copy
either opens the control in every pane at once or anchors it to whichever pane
painted last. The geometry therefore lives on the session view, and because
prepaint runs after the element tree is built — with the workspace already
pointing the workbench back at the focused pane — a pane's measurement is parked
by session id (`pending_composer_geometries`) and adopted by that view the next
time the pane renders. Menu flags stay on the workbench but are honoured only by
the pane whose borrowed view is the selected session
(`composer_menu_scope_focused`), and ids carry the pane's session
(`composer_menu_scope`).

## Hover-Preview Sidebar & Popup Latches

Project headers in the session sidebar should display the project name only, not
the workspace root path, to keep the rail scannable. Project-header clicks that
expand/collapse sessions or activate a project are internal sidebar interactions
and must not auto-close a floating sidebar drawer; reserve automatic drawer
closure for explicit navigation actions that intentionally leave the sidebar
context.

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
stale after occlusion. Every dismissal path (item click, Escape, click outside)
emits `DismissEvent`, so the latch cannot stick; each sidebar menu builder must
arm it, and source-inspection tests should assert that.

## Runtime-Selector Dropdowns & Popovers

Desktop new-session runtime selectors adapt at `860px`: above `860px`, show the
icon, selected value, and chevron; at `860px` and below, use fixed `32px`
icon-only triggers while keeping the selector name and current value in the
tooltip. Use the Provider database, current model brand, reasoning brain, and
conversation-mode shield icons in that order.

Non-compact runtime-selector dropdown triggers size intrinsically to the current
selected label. Do not assign per-selector widths or truncate the selected
label; keep the icon, no-wrap label, and chevron non-shrinking. Wrap the
`Popover` in a `flex_none` container so the composer row scrolls and the
new-session row wraps before any trigger is compressed. Applying `flex_none`
directly to `Popover` styles its overlay content rather than its rendered
trigger wrapper.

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
itself, so a legacy `.top(px(gap))` / `.bottom(px(gap))` adds to that default
and doubles the gap. `RuntimePopoverLayoutProbe` in `apps/desktop/src/app/tests/mod.rs`
measures the real laid-out gap for the runtime menus and fails when it drifts:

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

## Composer References Are Atomic Tokens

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
  `@apps/desktop/src/app.rs`, so the trigger scan, the slash-command parser, and
  the submitted prompt keep reading one text.
- **The separator stays outside the token.** The entry's `insertion_text` ends
  with the space that ends the mention; only the word itself becomes the token,
  or the chip would swallow the space and glue itself to the next word.

Only a single triggered word becomes a token. A quick phrase inserts a paragraph
of prose — not a reference and not one editing unit — so it stays ordinary text,
as does anything typed by hand and never picked from the menu. Do not paint a
tint behind typed `/`, `@`, or `$` text to imitate a chip: two visuals for one
idea is what the atomic token replaced.

## Composer Densities

The session and home Composers draw two densities from one renderer: a one-line
bar and the full box. Keep the decision a pure function of what lives *inside*
the surface — the draft's wrapped rows at the bar's own input width (the width
that slot actually painted; the row's fixed widths are only the pre-first-frame
estimate), whether attachments exist, and whether the input is expanded. The
rows that ride *above* the box (continuation prompt, generation status, plan,
goal, collaboration bar, queued messages) are siblings of the surface, not rows
of it, and must never choose its density: a blank draft under an active plan is
still the one-line bar, and rendering the full box there left an empty textarea
with a reserved band under it. "Empty" means no characters at all: a draft of
newlines has rows, and the bar cannot show a second row, so Enter in the slim
bar has to move the surface to the full box instead of pushing the bar's
controls down inside a 48px surface.

The surface itself carries only what edits the draft:

| Density | Attach | Expand | Rephrase |
| --- | --- | --- | --- |
| Slim | row, left of the text | row, left of the text | row, before the run configuration |
| Full | control row, bottom-left | trailing corner, top-right | `composer-runtime-controls-right`, before the run configuration |

The schedule, the terminal, and the context-usage ring are not surface controls:
none of them edits the draft, so they answer for the session as a whole and live
on the line under the surface (`render_composer_footer`). That line keeps the
surface's own horizontal inset and reads, left to right: the session's Agent
mark and project name, then the schedule, the terminal, and the usage ring. Keep
the two halves on one line — the left half names the target, the right half
holds the instruments — and do not add a second floating row above the box for
them: the session's instruments belong to the same baseline as the session it
names.

The line is a caption, not a second toolbar. Its controls are a size under the
bar's own (`COMPOSER_FOOTER_CONTROL_SIZE` = 22, against the bar's 30), and the
left half takes `muted-foreground` rather than the foreground: on a page-colored
backdrop a foreground caption read as body text and pulled the eye back down
past the box. The project line is `text_xs` at medium weight beside a 13px Agent
mark (`COMPOSER_FOOTER_MARK_SIZE`), which keeps both halves on one baseline with
the instruments. Do not raise the footer's controls to the bar's size to make
them easier to hit — they are readouts and rare actions, and the surface above
owns the frequent ones.

The three instruments must also *draw* at one optical size, and neither the kit
nor a naive diameter gets there. A sized `Button` that carries children pads
itself by a fifth of its square on each side and clips the content box, so a
14px glyph inside a 22px seat lost a hair off all four edges of its own stroke
and the clock read as cut; the footer's instrument buttons therefore set
`p(px(0.0))` and let the glyphs occupy the whole seat. The usage ring is the
mirror-image trap: the seat is a 22px square, but `ProgressCircle` paints at
three quarters of the size it is handed, so asking it for the seat drew a 16.5px
disc — the loudest mark on a row of 14px glyphs. It is asked for the square that
paints `COMPOSER_FOOTER_RING_SIZE` (15, a point over the glyphs because a stroke
carries less weight than a solid mark), through `PROGRESS_CIRCLE_DRAWN_SCALE`
rather than a bare `0.75`.

Every instrument glyph — the footer's schedule and terminal, the surface's
attach and expand — takes its ink from `composer_instrument_ink`: a rest step
under the caption's muted ink while the pointer is elsewhere
(`COMPOSER_FOOTER_INSTRUMENT_REST_INK` = 0.70, `COMPOSER_ROW_INSTRUMENT_REST_INK`
= 0.78) and the foreground's near-white under the pointer
(`COMPOSER_INSTRUMENT_HOVER_INK` = 0.92). Do not paint a single static tone and
lean on the button's hover background: the kit's `.icon(...)` tints with the
button's foreground, and a ghost button keeps that foreground unchanged under
the pointer, so a mark that must be dim at rest and bright on hover has to be a
tinted child. Such a child also needs the whole seat — a sized `Button` that
carries children insets and clips it — hence the `p(px(0.0))`.

The fade itself hangs on `composer_instrument_hover_target`, a div drawn
**around** the button, never on the button. Every one of these buttons carries a
tooltip, the kit's tooltip already owns that button's single `on_hover`, and a
second one panics at paint; a group-based variant (`group_hover` on a
`.group(...)` button) compiled and looked right but never fired on screen, which
is why `composer_instrument_hover_wrapper_lifts_the_marks_ink` drives a real
pointer across the seat and reads the fade store back. The wrapper's hitbox sits
on the button's own bounds, so the fade starts and ends where the control does.
Both densities of one control share one fade key (`COMPOSER_ATTACH_HOVER_KEY`,
`COMPOSER_EXPAND_HOVER_KEY`, `COMPOSER_TERMINAL_HOVER_KEY`, and a per-session
`composer-footer-schedule:<id>`): a density flip rebuilds the button under the
pointer, and a renamed key would drop the highlight at the moment the reader is
watching it.

The slim row then reads attach -> expand -> rephrase -> run configuration ->
send, with no fold-menu: five separate controls fit because the row only seats
three of them plus the cascade and the action. The three utility controls share
a 30px seat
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
chip, its padding, and device-pixel rounding all move — and a draft the estimate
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
density estimate: the chip's content box is that figure less the ghost button's
padding, so the row's label cap and the chip's own cap cannot drift apart.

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
paints a disabled primary at fifteen percent of the accent, which on a dark page
is a flat grey hole exactly where the reader expects the button. The control
stays `disabled` — the press is what is gated — while its disc mixes between the
composer's own fill and the foreground, and its arrow takes `background` as ink
once there is something to send.

The trailing corner seats one button (expand), shorter than the input's own
minimum band. The surface's floor is therefore the editor
(`COMPOSER_FULL_SURFACE_MIN_HEIGHT` = the 80px text band + the row's 16px insets
+ the 44px control row + the 2px hairline), and the textarea fills the same
height (`h_full`, never just a minimum: a minimum leaves the editor
content-sized and the frame's centring floats a short draft in the middle of the
band). Past the floor the surface is derived from the draft itself — rows x the
input's line advance plus its own padding, then the row's insets, the control
row, and the surface hairline. Do not grow a fixed base instead: the old
`base + (rows - 2) x advance` reserved a blank band under the last line, and
that band is what the reader sees as wasted input space.

### The Prompt Rephraser

The wand (`composer-rephrase`, Lucide's `wand-sparkles`, fade key
`COMPOSER_REPHRASE_HOVER_KEY`) rewrites the draft through the shared Helper AI
client (`docs/specs/runtime/helper-ai.md`); it is the first consumer of that
client. It is built once per frame by `render_composer_rephrase_control` and
seated by whichever density is drawn (`.children(rephrase_control.take())`),
immediately before the run-configuration control, at the seat size of the row
it lands on. Like every surface instrument it is a ghost button with a tinted
child glyph inside `composer_instrument_hover_target`; the trigger is the
button itself because `Popover::trigger` needs a `Selectable`. It is disabled
while the draft is blank or an Agent action is pending.

The panel is a `Popover` anchored `BottomRight` above the wand. It carries the
three modes (**Fix spelling**, **Rephrase** with an optional one-line
instruction, **Improve with context**), a Run button, and then one of:

- **Setup hint** — the Helper AI source is Off or incomplete: a short sentence
  and an *Open Helper AI settings* button (`open_settings_section(HelperAi)`),
  never a failed request. A remote runtime shows the `helper_unavailable` copy.
- **Running** — a spinner and *Cancel*. Cancel, closing the panel, or the view
  being evicted drops the task, which aborts the helper call; a late answer for
  an older run is ignored by its serial.
- **Preview** — a word-level diff (`similar::TextDiff::from_words`) of the
  draft and the rewrite, flattened into one wrapped paragraph with removed words
  struck through in `danger` and added words in `success`, inside a
  `220px`-max scroll area, with *Discard / Retry / Accept*. Mentions and
  attachments show as their labels, not as placeholders.
- **Error** — friendly copy per code (`rephrase_error_copy`), plus *Open Helper
  AI settings* for `helper_not_configured` / `helper_gateway_unavailable` and
  *Try again* where retrying can help.

**Token safety.** Mentions are inline tokens and attachments are marker text
(`attachment_<n>…_vbx`) whose metadata lives beside the draft. Before a call
`mask_composer_draft` replaces each token span and each marker with `⟦n⟧`,
numbered in reading order; a draft that contains `⟦`/`⟧` is refused only when
it also has something to mask (with no mentions or attachments it is sent, and
read back, verbatim).
`unmask_composer_reply` accepts a reply only if every `⟦1⟧…⟦N⟧` appears exactly
once and no other placeholder or stray bracket appears, then rebuilds the text
and re-attaches each token with `InputContent::with_token` at its new range
(attachment markers are re-padded off their neighbours, words and mentions
alike). Anything else is
refused as `rephrase_lost_attachment` — the rewrite is never applied with a
mention or attachment missing. The reply is passed through `unwrap_reply` first.

**Accept and Undo.** Accept first checks the draft still equals the one the run
read (`rephrase_draft_changed` otherwise), then writes the rewrite with
`set_value` (tokens included, caret at the end), re-syncs attachments and the
command entry, and calls `remember_composer_draft`. The replaced draft (and its
command entry) is kept as the Undo, shown as a pill above the surface and its
docked trays (queue, goal, phone strip) — a
sibling row, so it never chooses the density. Undo restores the exact previous
`InputContent`. The composer's `InputEvent::Change` handler calls
`composer_rephrase_draft_edited`, so the first edit after Accept retires the
Undo instead of letting it throw that edit away, and an edit that empties the
draft puts the rephraser back to rest. `set_value` clears the textarea's own
undo stack, which is why the pill exists.

**Reset.** `set_value` raises no change event, so every path that writes the
composer wholesale — a send (`take_composer_message` and its remote twin), a
queued message's in-composer edit and its submit, a delegation started from the
composer, a history recall — calls `reset_composer_rephrase`: the panel closes,
a run in flight is dropped, the preview or error is forgotten and the Undo is
retired (the mode and the instruction stay). Without it a sent draft would
leave its Undo above the empty composer, and the panel, only hidden while the
draft is blank, would reopen on its old preview at the next keystroke.

**State** lives on `SessionView::composer_rephrase`, so every pane of a group
has its own panel, run and Undo; listeners and the async answer route through
`with_live_composer_view`, which drops an answer for a view the cache already
evicted rather than writing it into a fresh one. Every element id the
rephraser draws (wand, popover, panel controls, diff, Undo pill) and the wand's
fade key carry the pane's `composer_menu_scope`, so panes of a split never
share element state.

**Prompts.** One concise system prompt per mode, all sharing the rules: return
only the rewritten prompt, keep every `⟦n⟧` verbatim exactly once, answer in the
input's language, never answer or execute the prompt. The masked draft is the
user turn. Improve with context — and any mode when the Helper AI's
`include_project_context` is on — reads `CLAUDE.md` and `AGENTS.md` from the
session's workspace root through the file backend, capped at 8 KB each on a
character boundary, and sends them inside the system prompt as reference only,
each quoted in `<file name="…">…</file>` with any closing tag inside the file
defused (`&lt;/file`), so a file cannot end its own quote. They are never added
to the message sent to the Agent. The *Rephrase* mode's instruction runs the
rewrite on Enter.

**Shortcut.** `RephraseComposerDraft` (`rephrase_composer_draft`, default
`cmd-shift-i`, remappable on the shortcuts page) opens the selected session's
panel, or runs it when it is already open and ready. It does nothing over a
terminal (the Composer's terminal mode or a terminal session) or in the bot
space.

The new-session (home) composer does not carry the wand yet.

### The Composer's Height Glide

The two densities are one renderer at two heights, and the surface's height
glides between them (`motion::resolve_height` under `composer_surface_morph_key`)
while the committed layout switches at once so the caret and the draft survive.
Two rules keep the glide from stepping.

**Its frames belong to the `ComposerView`, not the workbench.** A glide runs for
a dozen frames; notifying the workbench for each one rebuilt the sidebar, every
pane, and the transcript beside the composer, and the surface arrived in visible
steps — the shape of an animation that is too expensive to run. `ComposerView`
renders inside `motion::with_height_owner`, so the morph asks that boundary for
its frames, and it ticks the store at the end of its own render (after the read
that may have armed one). Reduced motion, a session switch, and the fullscreen
editor still snap.

**A measurement taken mid-glide does not ask for a repaint.** The surface parks
its bounds for the menus it anchors, and those bounds move every frame of a
glide; a repaint request per step woke the same whole window the morph was
avoiding. `composer_measurement_wants_repaint` holds the request back while
`motion::height_morph_in_flight` says the glide is running — the glide's own
frames repaint the composer, which adopts the parked bounds at the start of
every render, and the settled bounds land once the glide ends.

### The Composer's Edge

`composer_surface_border` answers for two kinds of focus. A focused *pane* takes
the theme's ring outright: which pane the keys reach has to read from across the
window. A caret in the box — the only focus the single-session column has —
takes that ring mixed into the resting hairline
(`COMPOSER_FOCUSED_INPUT_RING_MIX` = 0.6), enough that the box says it is the
thing being typed into without shouting like a pane boundary. The input
subscription asks for the frame on `InputEvent::Focus` and `Blur`; a focus
change is a one-off, not a per-keystroke cost.

## Session Activity Indicators & Animated Marks

Live thinking labels use `activity_indicator::ActivityIndicator`, a seven-cell V
with a soft highlight that travels along the strokes and reverses smoothly. Use
`new(id)` beside a timeline label, with IDs scoped to the owning turn or row;
`Animation::repeat_synced` keeps mounted marks in phase. The fixed rem-sized
canvas changes only cell brightness, preserving adjacent text and row geometry.
Keep the frame budget bounded, and render a fully visible static V for reduced
motion or the opt-in inactive-window pause. Only live turns show the timeline
mark. Sidebar session, group, and workspace rows use
`ActivityIndicator::sidebar(id)`: the dot ring of the TUI's Braille spinner with
one highlight walking it. **Paint the dots, never shape them.** The frame is a
character from the Braille block, and the reader's code font is free to lack it
— JetBrains Mono has no Braille, so the mark drew that font's replacement box
instead of a spinner. The fixed `size_5()` canvas paints the ring dot by dot at
the two-by-four Braille cell centers, so the mark renders in whatever font the
workbench is set to and only brightness carries the motion.

The mark does not replay the TUI's frames. `SIDEBAR_RING` — the character
client's `vibex_tui::glyphs::ACTIVITY_RING`, so the two surfaces walk one table
— holds the six spinner dots in the order the frames light them, and the
animation drives one head around that ring with the same cosine falloff the
timeline sweep uses: every dot takes its turn at full contrast, and none is
skipped. Replaying frames under `with_max_fps` is what made the old mark stutter
— a throttled re-render lands some time *after* the interval it waits for, so
the phase read on arrival jumps whole frames and drops dots.
`vibex_tui::glyphs::spinner_frames(GlyphTier::Full)` still names the dot set and
the pace — one lap lasts the frames' 8 x 100ms — and a test holds the ring to
both. The TUI's turn band draws the same walk on the character grid, one dot per
its 120ms animation tick (`glyphs::activity_ring_frames`): frame `i` lights the
window around ring position `i`, which is what that test reads back. Sample the
mark at the timeline's 30 fps budget: a running row already carries the title
`ShimmerText`, which requests a frame per display refresh, so the old 10 fps cap
never bought the row a frame. The timeline keeps its separate 2100ms cycle. Scope
animation IDs under the domain-keyed row, and park the head at the lap's start
for reduced motion or the opt-in inactive-window pause — the pose gpui's own
reduced-motion handling leaves a repeating animation in. Running marks use the
theme's `primary`; auto-continue sessions and groups use `success` (green).
Workspace aggregates keep `primary` because their sessions can have different
auto-continue settings. Waiting, error, and completion states keep their
distinct symbols.

### Every Animated Mark Rides a View of Its Own

`with_animation` asks the view it was built in for its next frame, and a
notified view rebuilds itself. A mark built inline in `VibexWorkbench::render`
therefore asked the workbench for a frame thirty times a second, and each of
those frames rebuilt the page around the mark: `prepaint` alone measured 8ms on
a short session and 50ms on a long one, so the mark's motion arrived as a stall
and a jump instead of a move — the "animation stutters while fps is high" report
was a frame budget problem, not a frame rate one. Mount the animated element
through `motion::animated_host_cached`, which keeps one `AnimatedHost` entity as
element state (never `Window::use_keyed_state`, whose own observer notifies the
creating view on every change and puts the frames straight back on the page), so
the frames repaint a subtree the size of the mark and the page around it is
drawn again from last frame. The composer companion is the same shape:
`Companion` renders its own lane, and the page hears about it only through
`SurfaceChanged` — the strip appearing or leaving, or a duel covering the page.

## Delegated-Session Disclosure, Ownership Tree Paging, Unread Dot & Shimmer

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
read as one state in two places. The sweep is a frame driver for as long as it
is mounted, so it takes the row's generating gate (`display_state == Running`,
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
builder, so a spinner, an attention glyph, and a dot cannot drift apart between
the two surfaces. The tab's own projection folds in the optimistic local
dispatch and the requests parked on the user exactly as the row's does.

A delegated child row in the ownership tree is that same lane one level down,
and it keeps no column of its own: it fills the description the navigation rows
fill — the session's resolved state, its last message, the queued send it may be
waiting for, its paused auto-continue, its pin — and paints it through the one
`render_sidebar_status_column`. Unread is the only mark a child leaves out,
since its parent's row already reports it. The state is the child session's own
live snapshot, resolved by the same `sidebar_session_row_state` the row above it
uses; the ownership node's task phase never stands in for it, because the phase
moves when the delegation record moves and not when the session does — a row
that read it kept showing `Failed` for a task that had failed and was then
continued, and "active" for a session the reader had since stopped.
