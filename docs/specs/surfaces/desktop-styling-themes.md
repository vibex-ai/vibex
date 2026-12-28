# Desktop Styling, Icons, Fonts & Themes

This specification defines icon registration, brand asset rendering, bundled
desktop fonts, semantic styling rules, and the theme token bridge for the GPUI
desktop workbench.

## Icon Assets

`gpui_kit_assets::IconName` names the whole Lucide catalog, but the app
registers only the crate's default bundle (`default-icons.txt`) plus its own
`VIBEX_ASSETS`. A variant outside that bundle — `IconName::Funnel`, for example
— resolves to a path nothing embeds, so the button draws an empty frame with no
error and no placeholder. Reach for a kit variant only when it is in the default
bundle; otherwise add the SVG to `apps/desktop/assets/icons`, register it under
`icons/vibex/` in `apps/desktop/src/assets.rs`, and ask for it with
`Icon::default().path(...)` like the rest of the workbench does.

A new SVG also changes the reviewed icon tree: update `expectedFileCount`,
`treeSha256`, and the provenance counts in `docs/licenses/desktop-policy.json`,
then regenerate with `node scripts/check-licenses.mjs --write`.

### Brand Icons

In GPUI, render SVGs with fixed embedded brand colors through `gpui::img`.
`gpui_component::Icon` paints SVGs as alpha masks and therefore collapses those
colors into one theme color. Reserve `Icon` for `currentColor` SVGs and other
intentionally monochrome glyphs.

## Desktop Bundled Fonts & Default Code Font

The WenQuanYi TTC under `apps/desktop/assets/fonts` is desktop input only, and
it is a **patched** upstream payload:
`apps/desktop/assets/fonts/wqy-microhei/MODIFICATIONS.txt` records that 11,390
full-width glyphs — every modern Hangul syllable plus the covered extension-A
and compatibility ideographs — carried a 1/8 em advance against full-em outlines
upstream, which collapses Korean text into a smear once HarfBuzz honours the
advance. Any CJK face a build treats as text coverage owes every full-width
character — Han, kana, Hangul, fullwidth forms, CJK punctuation — an em advance;
advances and outlines that disagree are not "a bit tight", they are unreadable
Korean, and no layout code downstream can repair them. Bundled fonts stay
registered in the license gate, whose provenance digest and evidence text change
whenever a payload is modified. Naming a family the build does not carry is a
defect: GPUI falls through to its own cascade and lands on the proportional UI
face, which silently breaks the terminal grid.

The desktop's default code font is a family the process actually loaded, not the
platform's monospace name. Linux keeps its font database bounded to the bundled
faces plus a couple of system ones, so `gpui-base`'s typography default
(`DejaVu Sans Mono`) and `gpui-component`'s stand-in list are both absent; the
component probe then lands on `.SystemUIFont`, which the bounded database
answers with the bundled *sans* face. `theme::default_mono_font_family` is the
one place the default is named, and on Linux it names the bundled code family —
the same face the `monospace` alias resolves to. A reader's choice still wins,
and it is installed through `load_selected_font_families`.

## Styling

- Use semantic tokens from `crates/vibex-ui/theme/tokens.json` across desktop
  GPUI and mobile `nsh`. See [Themes](#themes) before adding or changing a
  palette or a role.
- Every panel integrated in the right rail — files, Git, and the child Agent
  timeline — paints the shared `right-rail-surface` token as its base, and the
  section washes inside it layer that same token rather than `sidebar` or
  `background`. A rail panel that paints another surface token reads as a
  different pane from its neighbours.
- Preserve dark mode as a first-class path, and keep every curated theme in both
  appearances equally readable.
- Use shared GPUI / `gpui-component` primitives.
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
  `apps/desktop/src/app.rs`, `apps/desktop/src/app/*.rs`, and `apps/desktop/src/management.rs`.
- Do not default to flat, generic layouts when implementing new screens. Follow
  the current GPUI Desktop workbench and its domain-component language.

## Themes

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
- **The `gpui-component` palette is completed, never left partial.**
  `Theme::change` reloads `gpui-component`'s own palette, so every token an
  appearance pass does not assign keeps a stock neutral color. After mapping the
  product roles, a client calls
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
  color token `gpui-component` defines — the bridge's coverage test fails on a
  framework upgrade that adds one, so a new token is a decision rather than a
  silent stock color.
- **Component colors derive from the active theme; they are not authored
  twice.** Where the catalog owns a matching role the bridge uses it directly
  (`switch` <- `muted`, `danger` <- `destructive`, `success` <- `chart-2`,
  `info` and `link` <- `chart-category-1`). Elsewhere it derives from the theme:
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
  (`scrollbar_thumb` <- `border`, `scrollbar_thumb_hover` <-
  `muted-foreground`); it is what makes the position readable without a groove.

Users can add their own palettes by dropping a theme file into the `themes`
directory under the app home. A file names only the roles it changes;
compilation starts from the built-in default for the entry's appearance and
re-derives every unpinned `*-foreground` against the surface it is painted on.
A malformed entry is reported and skipped without hiding its valid siblings, and
a user theme may shadow a built-in id.
`crates/vibex-ui/theme/example-theme-file.json` is the copy-pasteable reference
and is kept compiling by a test.
