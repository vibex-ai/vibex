# Composer Drafts

This specification defines the desktop Composer **Drafts** (`草稿`) workflow:
saving half-written prompts for later use, browsing and previewing saved drafts
without leaving the conversation, restoring or atomically swapping them back
into the Composer, and persisting them safely across restarts.

## Purpose & Product Boundaries

Composer Drafts occupy a distinct role from the pre-send queue and Config Center
Prompts:

| Surface | Intent | Automatic send |
| --- | --- | --- |
| **Drafts** (`草稿`) | Temporary scratchpad for unfinished or deferred prompts | **Never** — restoring always returns editable content to the Composer |
| **Schedule / Queue** | Committed messages waiting for a deadline or idle turn | Yes, when due or when the session settles |
| **Config Center Prompts** | Long-lived reusable templates and quick phrases (`/`) | No — inserts template text |

A draft is never submitted automatically, never carries a `MessageSchedule`, and
never overwrites unsent work in the Composer.

## Entry Points & Visual Contract

Drafts share the same anchor grammar and surface discipline as
[Scheduled Composer Messages](./timeline-state-composer.md#scenario-scheduled-composer-messages)
and [Composer Densities](./desktop-composer-sidebar.md#composer-densities):

1. **New-Session Home Composer** (`apps/desktop/src/app/new_session_render.rs`):
   - Seated as the fourth button in the Composer's trailing vertical icon rail:
     expand (`Maximize`/`Minimize`) -> schedule (`clock.svg`) -> rephrase
     (`wand-sparkles.svg`) -> **drafts** (`icons/vibex/archive.svg`).
   - Uses a single compact ghost icon trigger (`.small().ghost().compact()`),
     marked `.selected(true)` whenever the new-session scope holds at least one
     draft. Its tooltip names the count and shortcut.
2. **Active Session Composer Footer** (`apps/desktop/src/app/timeline_render.rs`):
   - Seated in `render_composer_footer` immediately to the left of the schedule
     clock: **drafts** -> schedule -> terminal -> usage ring.
   - Uses the footer's exact instrument contract:
     - `COMPOSER_FOOTER_CONTROL_SIZE` (`22px`) height, `COMPOSER_FOOTER_GLYPH_SIZE`
       (`14px`) icon (`icons/vibex/archive.svg`), `.p(px(0.0))` on the button so
       the glyph is never clipped;
     - ink driven by `composer_instrument_ink(..., COMPOSER_FOOTER_INSTRUMENT_REST_INK, cx)`
       inside `composer_instrument_hover_target` (never attach a second `on_hover`
       directly onto a button that owns a tooltip);
     - when the current session scope holds one or more drafts, displays a
       compact `tabular-nums` count beside the icon so the control grows
       leftward into open caption space without shifting sibling instruments.
3. **Copy & Icon Hygiene**:
   - Uses `icons/vibex/archive.svg` for the trigger, `IconName::Close` for
     per-row removal, and `icons/vibex/trash-2.svg` for clearing drafts (never
     `IconName::Delete`).
   - Uses `cx.theme()` semantic tokens exclusively; never introduces raw
     `rgb`/`rgba`/`hsla` literals or trailing ellipses (`…` / `...`) on command
     labels.

## Popover Structure & Interactions

Clicking either trigger opens a `Popover` anchored `Anchor::BottomRight` with
`offset(px(8.0))` and `overlay_closable(true)` so it stands above the Composer
and never covers the input box.

- **Width & height bounds**: `min_w(rems(18.0))`, capped at
  `min(rems(26.0), composer_surface_width)`; list scrolls internally past
  `8.5` rows (`32px` per row) so overflow remains visually obvious.
- **Scope tabs (progressive disclosure)**:
  - Default view is the current scope (`Current session` / `当前会话` or
    `New session` / `新建会话`), matching the trigger's count badge.
  - Only when other unarchived scopes under the same `authority_id` hold at
    least one draft does a compact segmented `TabBar` appear at the top with
    `Current (n)` and `All (m)`.
- **Top action when the Composer has content**:
  - Shows a top **`Save as draft`** (`保存为草稿`) action row with the shortcut
    hint (`Shift+Super+S` on Linux/Windows, `⇧⌘S` on macOS). Activating it
    saves the current input, clears the Composer (and any pending draft
    schedule or rephrase undo), closes the popover, and returns focus to the
    Composer.
  - When saved drafts exist below it, a muted caption notes that selecting any
    row swaps it with the current input.
- **Draft rows**:
  - Single-line `32px` row with truncated preview text (newlines collapsed to
    spaces; inline attachment markers formatted as readable labels such as
    `[image.png]`, falling back to muted attachment counts when text is empty).
  - Stable trailing lane: shows attachment count (`📎 N`) and, in the `All`
    tab for foreign scopes, a compact muted source label; reveals the row
    removal button on hover or keyboard focus while also supporting `Delete` /
    `Backspace` on the focused row.
- **Empty-composer live preview**:
  - While the Composer is empty and the popover is open, hovering or keyboard-
    focusing a draft row previews that draft's full multi-line text inside the
    Composer's placeholder layer (taking precedence over predicted input while
    active). Leaving the row or closing the popover immediately restores the
    normal placeholder.
- **Restore & Atomic Swap (Pop + Swap)**:
  - **Empty Composer**: removes the chosen entry from storage and restores its
    text, atomic inline tokens (`@file`, `@agent`, `@bot`, `@session`, `$skill`,
    `/command`), inline attachments, and resolved command entry into the
    Composer, placing the caret at the end and focusing the input.
  - **Non-empty Composer**: atomically pushes a snapshot of the current Composer
    to the top of the current scope's drafts while popping and restoring the
    chosen entry. If persisting fails, neither the current input nor the draft
    list is mutated.
  - Cross-scope restore keeps text, compatible tokens, and attachments; any
    session-bound command entry from another scope is omitted safely.
- **Optimistic Delete, Clear & 6-Second Undo**:
  - Deleting a row or clicking **`Clear drafts`** (shown only when `>= 2` rows
    are visible in the active tab) applies immediately without a modal dialog.
  - Removed entries enter a 6-second scope-scoped undo buffer (`UNDO_TOAST_DURATION`).
    Repeated removals within the window merge into one undo batch.
  - Undo is offered inline in the popover footer while open and through the
    shared top-center `undo_toast` (`hint_layer`) so dismissing the popover
    never strands the user without recovery. Once the 6-second window expires,
    any unreferenced managed image blobs are cleaned up.
- **Keyboard Path**:
  - Dual-purpose customizable shortcut `SaveOrOpenComposerDraft`
    (`save_or_open_composer_draft`, default `cmd-shift-s`, displayed as
    `Shift+Super+S` on Linux/Windows and `⇧⌘S` on macOS):
    - Composer has content -> saves immediately, clears Composer, keeps focus
      in Composer;
    - Composer is empty -> toggles the active Composer's Drafts popover;
    - Ignored during onboarding, in Bot space, in Composer terminal mode or
      terminal sessions, and when a modal/settings overlay owns the window.
  - Inside the popover: `Up` / `Down` / `Home` / `End` move row focus,
    `Enter` / `Space` restores/swaps (or activates `Save as draft`),
    `Delete` / `Backspace` removes the focused row and preserves focus index,
    and `Escape` dismisses the popover and returns focus to the Composer.

## Multi-Pane, Multi-Authority & Lifecycle Invariants

- Trigger IDs, popover IDs, and hover-fade keys carry `composer_menu_scope`
  (`new-session-drafts` or `composer-drafts:<session_id>`) so split panes never
  collide.
- At most one Drafts popover is open across the workbench
  (`prompt_drafts_open: Option<PromptDraftTarget>`). Switching sessions,
  closing a pane, or switching runtime authority closes the open popover and
  clears any active hover preview.
- Entries are tagged with `authority_id` (`local` or remote runtime id) so
  drafts never leak across authorities.
- Session lifecycle:
  - Submitting a new session consumes only the live new-session input; saved
    new-session drafts remain available for future sessions.
  - Deleting a session permanently removes drafts owned by that `session_id`
    and cleans up unreferenced managed image blobs.
  - Archiving a session preserves its drafts for unarchive, while hiding them
    from the `All` tab of other composers.
- While a queued message is being edited in-composer
  (`ComposerQueueEditInComposer`), saving and restoring drafts are disabled
  with an explanatory tooltip so queue-edit state cannot collide with drafts.

## Persistence & Bounded Normalization

Drafts are local shell presentation state stored additively in
`DesktopUiStateV1.composer.prompt_drafts` (`crates/desktop-model/src/ui_state.rs`,
`#[serde(default, skip_serializing_if = "Vec::is_empty")]`).

### Data Model

```rust
pub enum ComposerDraftScope {
    NewSession { project_id: Option<String> },
    Session { session_id: String },
}

pub struct PersistedInlineToken {
    pub id: String,
    pub start: usize, // UTF-8 byte offset into `text`
    pub end: usize,
    pub text: String,
}

pub struct ComposerPromptDraftEntry {
    pub id: String,
    pub authority_id: String,
    pub scope: ComposerDraftScope,
    pub source_label: Option<String>,
    pub created_at_ms: i64,
    pub text: String,
    pub tokens: Vec<PersistedInlineToken>,
    pub attachments: Vec<MessageAttachment>,
    pub command: Option<ComposerQueueCommand>,
}
```

### Managed Image Storage & Bounds

- File-path attachments (`file://`) and text snippets persist in
  `MessageAttachment`.
- Pasted inline image `data:` URIs are stored as content-addressed files under
  `<runtime-home>/draft-attachments/<sha256>.<ext>` and referenced in JSON via
  a bounded `vibex-draft-blob:<sha256>.<ext>` URI so multi-megabyte base64
  payloads never bloat `desktop-ui-state.json`.
- Missing blob files on restore never fail the whole draft: text and remaining
  attachments restore cleanly with a warning hint naming the unavailable count.
- Normalization enforces strict bounds:
  - `COMPOSER_PROMPT_DRAFT_LIMIT = 50` entries total (newest kept, oldest
    evicted);
  - `COMPOSER_PROMPT_DRAFT_TEXT_MAX_CHARS = 32_768`;
  - `COMPOSER_PROMPT_DRAFT_ATTACHMENT_LIMIT = 32`;
  - `COMPOSER_PROMPT_DRAFT_TOKEN_LIMIT = 128`;
  - every `PersistedInlineToken` must fall on valid UTF-8 boundaries with
    `text[start..end] == token.text` and non-overlapping ranges; invalid tokens
    are dropped cleanly while preserving the draft text;
  - duplicate or empty IDs are deduplicated/regenerated, and empty entries
    (blank text and no attachments) are dropped.

## Validation & Error Matrix

| Condition | Required Result |
| --- | --- |
| Composer is empty and user presses `cmd-shift-s` | Toggle the active Composer's Drafts popover |
| Composer has content and user presses `cmd-shift-s` | Save draft, clear Composer + schedule + rephrase undo, keep focus |
| Composer is non-empty and user clicks a saved draft | Atomic swap: push current draft, restore target draft, never auto-send |
| Draft count exceeds `50` | Evict oldest entries past the cap and GC unreferenced managed blobs |
| Managed image blob file is missing on restore | Restore text and valid attachments; show warning notification |
| Stored JSON has corrupt token offsets | Drop malformed token entry only; preserve plain text |
| Editing a queued message in-composer | Disable draft save/restore with explanatory tooltip |
| Session is deleted | Remove session-scoped drafts and GC unreferenced managed blobs |

## Required Verification

- `cargo test -p vibex-desktop-model ui_state --locked` — DTO round-trip,
  legacy JSON compatibility, normalization bounds, token boundary validation,
  and oldest-first eviction.
- `cargo test -p vibex-desktop composer_drafts --locked` — save/clear,
  empty-box restore, non-empty atomic swap, inline token & attachment round-trip,
  cross-scope `All` tab filtering, 6-second merged undo, session deletion
  cleanup, and shortcut context guards.
- `pnpm check:desktop-ui` — WCAG contrast and static UI hygiene guard.
- `VIBEX_UI_DRIVER` verification in Light and Dark themes on both the home
  composer and active session composer (Slim and Full densities).
