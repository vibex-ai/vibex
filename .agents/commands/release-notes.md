# Release Notes

Write the notes a Vibex release publishes, from a version such as `0.1.1`.
When no version is supplied, use the `version` in the workspace `Cargo.toml`.

## Gather

1. Write the brief for the range:

   ```bash
   node scripts/release-notes.mjs --version <version> --context target/release-notes/context-v<version>.md
   ```

   It lists the pending commits grouped by type and scope, the changed areas,
   the structure of the previous release's notes and the pull requests merged in
   the range. Read it before writing: it is the map of what actually landed.

2. Read the previous document with
   `git show v<previous>:docs/operations/release-notes-v<previous>.md` to match
   its section names, its level of detail and its tone.

3. Open the body of every change that adds a component, a public API, a
   platform, a setting or a behaviour a reader can notice. Take API names,
   method names and migration snippets from the code or the pull request —
   never invent a name from a commit subject. Fix-only changes may be
   summarised from their subject.

4. Scaffold the document and bundled in-app summary when they do not exist yet:

   ```bash
   node scripts/release-notes.mjs --version <version> --scaffold
   ```

   It writes `docs/operations/release-notes-v<version>.md` (header and two
   language headings) and, for non-nightly releases,
   `crates/vibex-ui/whats-new/<version>.json` (schema v1 template with `TODO`
   placeholders) without overwriting any existing file.

## Write

Produce two files for non-nightly releases:

1. Full bilingual release notes at `docs/operations/release-notes-v<version>.md`:

```markdown
# Vibex v<version> Release Notes

- Released: <YYYY-MM-DD>

---

## English

### 🚀 Highlights

- **<Feature>** — what a reader can now do.

### 🛠 New features

**<Product area>**

- <What changed for the person using it.>

### ⚡️ Performance

### 🔧 Under the hood

---

## 中文

### 🚀 核心亮点

### 🛠 新功能

### ⚡️ 性能

### 🔧 底层
```

Rules:

- Group by product area, ordered by significance: the headline features first,
  then the surface they belong to (desktop, mobile, TUI, gateway, remote,
  packaging). Drop a section that has nothing to say; merge small ones.
- Every bullet says what a reader can now do, not which file changed. Name the
  identifier in backticks.
- Leave out chores, CI, lockfile refreshes, test-only changes and version bumps.
- The Chinese section mirrors the English one heading for heading; it is written
  prose, not a translation dump.
- Cite a pull request when the change has one; do not invent links for direct
  commits.
- Both language sections are required. `--check` rejects a document that lost
  one, or that still carries only the scaffold comments.

2. Concise bundled post-update summary at `crates/vibex-ui/whats-new/<version>.json`
   (non-nightly releases only; Nightly builds stay silent and omit this file):

   - Set `schema: 1`, `version: "<version>"`, and `presentation` to `"modal"`
     (major/minor highlight releases), `"subtle"` (lightweight patch notices),
     or `"silent"` with `items: []` (bugfix-only patches that need no prompt).
   - Keep `items` focused (at most 5), with unique lowercase kebab-case `id`s,
     explicit `surfaces` (`desktop`, `mobile`, `tui`), and both `en` and `zh-CN`
     copy within length limits (`title` ≤ 70 / 32 chars, `summary` ≤ 160 / 85
     chars, `action.label` ≤ 24 / 10 chars with no trailing `…` or `...`).
   - Only use allowed typed `action.kind` values (`open_settings_section`,
     `open_plugins`, `open_bot_link`, `open_pairing`, `open_release_notes`), and
     set `requiresHostMinVersion` when a mobile item depends on a newer host.

## Verify

```bash
node scripts/release-notes.mjs --version <version> --check
node scripts/release-contributors.mjs --version <version> \
  --output target/release-notes/contributors.txt
node scripts/release-body.mjs --version <version> \
  --notes docs/operations/release-notes-v<version>.md \
  --contributors target/release-notes/contributors.txt \
  --output target/release-notes/body-v<version>.md
```

Read the composed body: it must open with English, carry the Chinese section,
continue with the Downloads table, and close with the contributor list, the New
Contributors credit and the comparison link. There is no per-change list — these
notes are the changelog, so write them as the only thing a reader will see above
the download links. The publish job builds the same body and fails the release
when the notes are missing or unpublishable.

Do not create or edit a GitHub Release by hand; the tagged workflow owns it.
