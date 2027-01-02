# Vibex Office Document Engine, Worker Isolation & Built-In MCP Runtime Specification

- **Status**: Implemented Engineering Contract
- **Authority**: `DesktopRuntime` (`crates/desktop-runtime`) via `crates/core`, `crates/office` (`vibex-office`), `crates/fs`, `crates/vibex-backend`, `crates/remote`, and `crates/im-channel`
- **Related specs**:
  - [Architecture Baseline](../../architecture/baseline.md)
  - [Workspace Map & Domain Reference](../../architecture/workspace-map.md)
  - [Native Content Preview Runtime](native-content.md)
  - [Rust Dependency Source Guidelines](rust-dependencies.md)
  - [Embedded Browser](embedded-browser.md)
  - [MCP & Skills](mcp-and-skills.md)
  - [Remote Protocol](remote-protocol.md)
  - [Error Handling](error-handling.md)
  - [Vibex Office Workbench Product & Surface Specification](../surfaces/office.md)

---

## 1. Scope, Positioning & Architectural Invariants

Vibex provides native, local-first viewing, lossless editing, formula recalculation, visual verification, and human-reviewed Agent/Bot co-authoring for modern Office Open XML (OOXML) documents and Windows vector metafiles, powered by the Apache-2.0 Rust `betteroffice-*` engine family (`crates.io` `0.8.1`).

This specification defines the authoritative backend domain crate (`crates/office`, package `vibex-office`), shared wire contracts (`crates/core/src/office.rs`), backend capability traits (`crates/vibex-backend/src/office.rs`), supervised worker process isolation, externalized font resolution, and the built-in loopback `Office` MCP server exposed to Project Agents and Bots.

### 1.1 Non-Negotiable Architectural & Ownership Invariants

1. **Sole runtime authority (`DesktopRuntime`).**
   - `DesktopRuntime` (hosted inside `apps/desktop` or headless `apps/server`) is the only process family permitted to parse Office archives, hold live `Yrs` editing sessions, execute formula recalculations, rasterize pages, or write files to disk.
   - Native Mobile (`apps/mobile`), Terminal (`apps/tui`), and paired remote Desktop seats are pure `OfficeBackend` clients over `RemoteGateway` v2. Neither `apps/mobile` nor `apps/tui` links `vibex-office` or any `betteroffice-*` crate.
   - `apps/relay-server` remains zero-knowledge encrypted frame transport only.
2. **Published `crates.io` dependencies only; zero source vendoring or git forks.**
   - In accordance with [Rust Dependency Source Guidelines](rust-dependencies.md), all `betteroffice-*` crates (`betteroffice-docx`, `betteroffice-xlsx`, `betteroffice-pptx`, `betteroffice-opc`, `betteroffice-metafile`, `betteroffice-fonts`) and `yrs` (`0.27`) resolve unmodified from `crates.io` under the workspace `Cargo.lock`.
   - Never add a `[patch.crates-io]` git override or vendored third-party tree.
   - All newly introduced transitive Cargo licenses (`Apache-2.0`, `MIT`, `BSD-3-Clause`, `OFL-1.1`, `ISC`, `Zlib`, `Unicode-3.0`) must pass `pnpm check:licenses` against `docs/licenses/desktop-policy.json`, with regenerated SBOM (`docs/licenses/desktop.cdx.json`) and notices (`docs/licenses/desktop-third-party-notices.md`).
3. **Zero static binary bloat from CJK/international font packs.**
   - `vibex-office` MUST consume `betteroffice-docx`, `betteroffice-xlsx`, `betteroffice-pptx`, and `betteroffice-fonts` with `default-features = false`, explicitly opting out of compile-time `include_bytes!` embedding of multi-megabyte CJK and international font packs (`fonts-cjk`, `fonts-intl`).
   - Font resolution uses external font-pack directories under `<VIBEX_HOME>/fonts/office/` combined with a custom `FontProvider` backed by Vibex's reviewed interface/CJK fallback fonts and system fonts (§3).
4. **Lossless round-trip or explicit refusal — never silent corruption.**
   - Saving an edited `.docx`, `.xlsx`, `.pptx`, or unlocked template patches only the XML parts affected by committed edits; untouched package parts, media, themes, relationships, macros (in macro-stripped copies), and unmodeled XML attributes remain byte-for-byte identical.
   - Any mutation targeting an unmodeled or unsafe construct (e.g., digitally signed packages, external pivot caches, unsupported multi-story shape mutations) MUST return a typed `OfficeEditRefusal` without touching disk.
5. **Process-isolated untrusted parsing and rendering.**
   - Initial archive preflight, complex layout, PNG rasterization, metafile replay, and PDF export run inside a supervised child worker (`--native-content-office-worker`) governed by hard deadlines, cancellation kill-and-reap, memory budgets, and zero content leakage in diagnostics (§4), extending the isolation discipline established in [Native Content Preview Runtime](native-content.md).

---

## 2. Crate Layout & Five-Tier Format Routing

### 2.1 `crates/office` Module Layout

```text
crates/office/
├── Cargo.toml
└── src/
    ├── lib.rs            # Public exports: OfficeService, OfficeMcpHandler, worker entrypoints
    ├── error.rs          # Engine error -> stable VibexError taxonomy & path/content redaction
    ├── limits.rs         # Archive, XML, ReplayBudget, pixmap, and session memory ceilings
    ├── variants.rs       # Content-type sniffing (detect_package_kind), template & macro policies
    ├── fonts.rs          # HybridFontProvider (embedded -> external packs -> Vibex/system fallback)
    ├── blank.rs          # Pure-Rust minimal OOXML generators & template instantiation
    ├── metafile.rs       # Bounded EMF / EMF+ / WMF -> script-free SVG & PNG adapter
    ├── ods_fallback.rs   # Bounded read-only .ods table parser migrated from crates/content
    ├── worker.rs         # Supervised child worker protocol, timeouts, reaper, and soak probes
    ├── session.rs        # Authoritative single-document session, Yrs state, fs revision guard, LRU cache
    ├── docx.rs           # DOCX outline, structured/Markdown read, batch/proposal edits, hit_test, PNG/PDF
    ├── xlsx.rs           # XLSX viewport/recalculation, safe sheet reorder/copy, conditional formatting, chart metadata/PNG
    ├── pptx.rs           # PPTX slide thumbnails/stage PNG, shape tree/notes, hit_test, batch edits, PDF
    ├── proposals.rs      # Pending Agent/Bot proposals, Before/After cropped diff renders, Accept/Reject
    ├── verify.rs         # Round-trip save + reopen + untouched OPC part byte-identity census
    ├── diff.rs           # Semantic + visual OOXML diff for Git Changes review
    ├── service.rs        # Multi-session OfficeService registry & shared UI/Agent session attachment
    ├── bin/
    │   └── vibex-office-worker.rs # Standalone supervised worker binary fallback alongside --native-content-office-worker
    └── mcp/
        ├── mod.rs        # OFFICE_MCP_SERVER_ID ("Office"), session token auth, OfficeMcpHost trait
        ├── http.rs       # Loopback Streamable HTTP MCP endpoint
        ├── stdio.rs      # Thin stdio-to-HTTP forwarder for stdio-only external Agent CLIs
        └── tools.rs      # 12 orthogonal Office MCP tool schemas and handlers
```

### 2.2 Content-Sniffed Five-Tier Format Policy (`variants.rs` & `metafile.rs`)

File extensions select `ContentPreviewKind::Office` in `crates/desktop-model/src/content_preview.rs`, but `crates/office` **never trusts the filename extension for security or engine dispatch**. Every open operation inspects magic bytes (`betteroffice_metafile::is_metafile`) and OPC `[Content_Types].xml` + `_rels/.rels` (`betteroffice_opc::detect_package_kind`) under a strict XML event/depth budget:

| Tier | Extensions & Detected Content Types | Engine Target | In-Memory Load Pipeline | Access Mode & Persistence Contract |
| --- | --- | --- | --- | --- |
| **1. Standard OOXML** | `.docx`, `.xlsx`, `.pptx` (Transitional & ISO Strict OOXML) | `Docx` / `Xlsx` / `Pptx` | Retained source OPC package + bounded parse | `Editable` (or `ReadOnlySignedPackage` if `/_xmlsignatures` is present). Full interactive edits, Agent proposals, and lossless in-place `Save`. |
| **2. Macro-Free Templates & Slideshows** | `.dotx`, `.xltx`, `.potx`, `.ppsx` | Matching family engine | Retained source OPC package; records original main-part `ContentType` override | `TemplateDefaultNew { can_unlock_in_place: true }`. Primary workflow instantiates a new untitled `.docx`/`.xlsx`/`.pptx` via normalized main `ContentType`. Explicit in-place template save restores the authored template/slideshow `ContentType` override before rezipping if structural edits rewrote `[Content_Types].xml`. |
| **3. Macro-Enabled & Add-In Packages** | `.docm`, `.dotm`, `.xlsm`, `.xltm`, `.xlam`, `.pptm`, `.potm`, `.ppsm`, `.ppam` (or any package containing `vbaProject` / `macrosheet` parts regardless of extension) | Matching family engine | Clean-room `betteroffice_opc::sanitize_package` runs **in memory** before engine open, stripping `vbaProject.bin`, Excel 4.0 macrosheets, ActiveX, and external OLE parts | `ReadOnlyMacroPackage`. VBA macros are **never executed**. In-place `Save`, `apply_office_edits` (to source path), and in-place proposals are rejected with `capability/office_macro_package_read_only`. Supports `Save macro-free copy` to a new `.docx`/`.xlsx`/`.pptx` path. |
| **4. Windows Vector Metafiles** | `.emf`, `.wmf` (GDI EMF, dual/pure EMF+, Placeable/Standard WMF) | `Metafile` (`betteroffice-metafile`) | `is_metafile` header check + `to_svg_with_limits` (`ReplayBudget::default()`, `max_svg_bytes = 8 MiB`) | `ReadOnlyFormat`. Emits self-contained SVG (zero `<script>`, zero `<style>`, zero external URLs; embedded bitmaps as `data:image/png;base64`) plus `omitted_records` count. Supports SVG/PNG export. |
| **5. Fallbacks & Reserved** | `.ods` (bounded sheet fallback); `.doc`, `.xls`, `.ppt`, `.xlsb` (legacy binary); `.vsdx`, `.vstx` (Visio reserved) | `OdsReadOnly` / `LegacyUnsupported` / `VsdxReserved` | `.ods` bounded `quick-xml + zip` grid reader; legacy/unreleased formats stop before engine load | `.ods` is `ReadOnlyFormat`; legacy binary formats return structured `LegacyUnsupported` metadata with `system_open_available: true`; `VsdxReserved` reserves wire compatibility for future `crates.io` `betteroffice-vsdx` activation. |

---

## 3. Externalized Font Resolution (`fonts.rs`)

To keep desktop and headless server binaries compact while maintaining high pagination and line-break accuracy across Latin, CJK, and international scripts:

1. **Cargo feature posture**:
   - `vibex-office` enables `features = ["raster", "fonts"]` (and optional `pdf`) on `betteroffice-{docx,xlsx,pptx}` with `default-features = false`.
   - An optional `bundled-latin-fonts` feature may include `betteroffice-fonts-latin` (~4.8 MiB metric-compatible Carlito/Caladea/Liberation/Selawik faces) when offline metric parity is prioritized; `fonts-cjk` (~25.7 MiB) and `fonts-intl` (~2.3 MiB) are never compiled into Vibex binaries.
2. **Four-tier `HybridFontProvider` (`betteroffice_fonts::FontProvider`)**:
   1. **Embedded document fonts**: Fonts embedded inside the OOXML package itself.
   2. **Managed external font packs (`<VIBEX_HOME>/fonts/office/{latin,intl,cjk}/`)**: Loaded lazily on demand from local disk via `BundledFonts::from_pack_directories` when present and manifest-verified.
   3. **Vibex bundled & host system fonts**: Maps CJK and UI fallback requests onto Vibex's reviewed asset fonts (`WenQuanYi Micro Hei`, `IBM Plex Sans`, `Lilex`) and read-only OS font directories without mutating system state.
   4. **Built-in metric backstop**: Falls back to `betteroffice-base-latin` advance-width tables and records every substituted family in `OfficeDocumentSnapshot::font_substitutions` so surfaces can disclose substitutions transparently.

---

## 4. Security Budgets & Supervised Worker Isolation (`limits.rs` & `worker.rs`)

### 4.1 Hard Resource Budgets (`limits.rs`)

| Resource | Hard Limit | Error Code on Violation |
| --- | --- | --- |
| Source archive file size | `> 0 B` and `<= 128 MiB` (`<= 32 MiB` for `.ods` / `.emf` / `.wmf`) | `validation/office_source_size_invalid` |
| ZIP archive entry count | `1..=5,000` (`1..=512` for `.ods`) | `validation/office_archive_entry_count_invalid` |
| Per-entry compression ratio | `<= 100:1` (checked before and during bounded stream read) | `capability/office_archive_zip_bomb` |
| Total inflated package bytes | `<= 512 MiB` (`<= 32 MiB` for `.ods`) | `capability/office_archive_decoded_size_exceeded` |
| Normalized entry paths | Reject `/`, drive letters, `..`, NUL, and case-folded duplicate OPC aliases | `validation/office_archive_path_invalid` |
| XML nesting depth & events | Depth `<= 256`, total XML events `<= 4,000,000`, no DTD or custom entities | `validation/office_xml_malformed` / `capability/office_xml_doctype_unsupported` |
| Single rendered page / slide | Max side `<= 4,096 px`, max area `<= 16,777,216 px`, RGBA preflight checked before allocation | `capability/office_render_exceeds_budget` |
| Metafile SVG output | `ReplayBudget::default()` and `svg_bytes <= 8 MiB` | `capability/office_metafile_exceeds_budget` |
| Open sessions per runtime | `<= 16` concurrent active sessions; LRU idle eviction after `300 s` | `capability/office_session_limit_reached` |

### 4.2 Supervised Child Worker Contract (`worker.rs`)

 mirroring `pdf_worker.rs` in [Native Content Preview Runtime](native-content.md):

1. **Self-exec & standalone worker entrypoints**: Both `vibex-desktop` and `vibex-server` expose `--native-content-office-worker <mode>` using the running binary's verified executable path, with `vibex-office-worker` (`crates/office/src/bin/vibex-office-worker.rs`) available as a sibling binary fallback for standalone/test harnesses.
2. **One-shot preflight & heavy export mode**:
   - Used for untrusted document open preflight, cold thumbnail/page batch rendering, `export_pdf`, `diff_office_revisions`, and standalone metafile conversion.
   - Enforces a `15 s` hard wall-clock deadline (`OFFICE_WORKER_TIMEOUT`). Cancellation or timeout kills the worker process group and reaps the child before returning `conflict/office_cancelled` or `process/office_worker_timeout`.
   - Outputs travel through a `0700` per-request private directory opened with `O_NOFOLLOW | O_NONBLOCK` and device/inode verification; the temporary directory is removed on every exit path.
3. **Supervised session worker mode**:
   - Once a document passes preflight and enters interactive viewing/editing or multi-step Agent tool use, one supervised worker child hosts that document's live `Yrs` / calculation session over length-prefixed JSON-RPC on private stdio pipes.
   - Each RPC carries its own deadline (`10 s` for edits/recalc, `15 s` for page renders). If the worker crashes, hangs, or exceeds its `512 MiB` RSS ceiling, the supervisor kills and reaps it, marks unpersisted in-memory worker state `process/office_worker_restarted`, and preserves the untouched disk file plus recoverable edit journal.
4. **Zero content leakage in diagnostics**:
   - Diagnostics and error payloads record format enums, byte/entry/page counts, timings, worker dispositions, and stable error codes only — **never** file paths, document text, cell formulas/values, author names, or rendered pixels.

---

## 5. Domain DTOs, `OfficeBackend` & Remote Protocol v2 Contracts

### 5.1 Shared DTOs (`crates/core/src/office.rs`)

`crates/core` owns all wire-serializable Office types with zero engine or UI dependencies:

```rust
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct OfficeSessionId(pub String);

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct OfficeProposalId(pub String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OfficeEngineFamily {
    Docx,
    Xlsx,
    Pptx,
    Metafile,
    OdsReadOnly,
    VsdxReserved,
    LegacyUnsupported,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OfficeVariantRole {
    Document,
    Template,
    Slideshow,
    AddIn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OfficeAccessMode {
    Editable,
    TemplateDefaultNew { can_unlock_in_place: bool },
    ReadOnlyMacroPackage,
    ReadOnlySignedPackage,
    ReadOnlyFormat,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeDocumentSnapshot {
    pub session_id: OfficeSessionId,
    pub workspace_id: Option<WorkspaceId>,
    pub path: Option<String>,
    pub detected_extension: String,
    pub engine: OfficeEngineFamily,
    pub role: OfficeVariantRole,
    pub access_mode: OfficeAccessMode,
    pub doc_version: String,
    pub fs_revision: Option<String>,
    pub dirty: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    pub can_export_pdf: bool,
    pub summary: OfficeFormatSummary,
    pub proposals: Vec<OfficeProposalSummary>,
    pub font_substitutions: Vec<OfficeFontSubstitution>,
}
```

Key bounded projection payloads:
- **`OfficeOutlinePage` & `OfficeDocxFlowBlock`**: Paginated structural outline items (`OfficeOutlineNode`) plus structured DOCX reading/authoring flow blocks (`OfficeDocxFlowBlock::Paragraph` with heading/alignment/list/run-mark metadata and `OfficeDocxFlowBlock::Table` with cell-level `para_anchor` bindings) traversed in exact `Document::paragraphs()` order across paragraphs, table cells, and `BlockSdt` so both `w14:paraId` and non-`paraId` documents edit accurately in `AdaptiveFlow`.
- **`OfficeSheetViewport` & `clamp_xlsx_viewport_dimensions`**: 2D virtualized window slice (`sheet_index`, `total_rows`, `total_cols`, `frozen_rows`, `frozen_cols`, `row_start`, `col_start`, `column_widths_pt`, `row_heights_pt`, `cells: Vec<OfficeViewportCell>` including `wrap_text` and `has_border`, `selection_stats: Option<OfficeSelectionStats>`, `charts: Vec<OfficeSheetChartMeta>`, plus `hidden_rows`, `hidden_cols`, `auto_filter_range`, and `active_column_filter: Option<OfficeColumnFilterSummary>`), capped at `<= 4,000` cells (`OFFICE_MAX_SHEET_VIEWPORT_CELLS`) via `clamp_xlsx_viewport_dimensions(row_count, col_count)` so `RemoteGateway` frames and initial sheet loads stay strictly within budget.
- **`OfficeRenderedImage`**: Page, slide, sheet-range, or chart PNG (`target_key`, `width_px`, `height_px`, `page_width_pt`, `page_height_pt`, `png_bytes`, `interactive_boxes: Vec<OfficeHitBox>` enriched with shape/block `label`, `text_excerpt`, `font_size_pt`, `bold`, `italic`, `text_color`, and `fill_color`).
- **`OfficeMetafilePayload`**: Bounded script-free SVG bytes (`kind`, `width_px`, `height_px`, `svg_bytes`, `omitted_records`).
- **`OfficeProposalSummary` & `OfficeProposalDiffRender`**: Attributed author (`Agent` / `Bot` name), note, status (`Pending` / `Accepted` / `AcceptedTracked` / `Rejected` / `Stale`), textual change hunks, recalculation impact count, `OfficeVerifyReport`, and optional before/after cropped PNGs.
- **`OfficeGitDiffSummary`**: Structured semantic diff between Git `HEAD`/index and worktree bytes (changed paragraphs/tables, modified cell formulas & recalculated deltas, affected slide indices, untouched OPC part count, and optional visual thumbnails).

### 5.2 `OfficeBackend` Trait (`crates/vibex-backend/src/office.rs`)

Added to `BackendFacade` (`facade.office()`) with implementations on `NativeBackend`, `WebRemoteBackend`, and `DisconnectedBackend`:

```rust
pub trait OfficeBackend: BackendBound {
    fn open_office_session(&self, req: OpenOfficeSessionRequest) -> BackendFuture<'_, OfficeDocumentSnapshot>;
    fn create_office_document(&self, req: CreateOfficeDocumentRequest) -> BackendFuture<'_, OfficeDocumentSnapshot>;
    fn unlock_office_template(&self, req: MutationRequest<UnlockOfficeTemplateRequest>) -> BackendFuture<'_, OfficeDocumentSnapshot>;
    fn close_office_session(&self, session_id: OfficeSessionId) -> BackendFuture<'_, ()>;

    fn read_office_outline(&self, req: ReadOfficeOutlineRequest) -> BackendFuture<'_, OfficeOutlinePage>;
    fn read_xlsx_viewport(&self, req: ReadXlsxViewportRequest) -> BackendFuture<'_, OfficeSheetViewport>;
    fn render_office_page(&self, req: RenderOfficePageRequest) -> BackendFuture<'_, OfficeRenderedImage>;
    fn read_office_metafile(&self, req: ReadOfficeMetafileRequest) -> BackendFuture<'_, OfficeMetafilePayload>;
    fn render_office_proposal_diff(&self, req: RenderOfficeProposalDiffRequest) -> BackendFuture<'_, OfficeProposalDiffRender>;
    fn diff_office_git_file(&self, req: DiffOfficeGitFileRequest) -> BackendFuture<'_, OfficeGitDiffSummary>;
    fn search_office_document(&self, req: SearchOfficeDocumentRequest) -> BackendFuture<'_, OfficeSearchPage>;

    fn apply_office_edits(&self, req: MutationRequest<ApplyOfficeEditsRequest>) -> BackendFuture<'_, OfficeEditOutcome>;
    fn propose_office_edits(&self, req: MutationRequest<ProposeOfficeEditsRequest>) -> BackendFuture<'_, OfficeProposalSummary>;
    fn decide_office_proposal(&self, req: MutationRequest<DecideOfficeProposalRequest>) -> BackendFuture<'_, OfficeDocumentSnapshot>;
    fn step_office_history(&self, req: MutationRequest<StepOfficeHistoryRequest>) -> BackendFuture<'_, OfficeDocumentSnapshot>;
    fn save_office_document(&self, req: MutationRequest<SaveOfficeDocumentRequest>) -> BackendFuture<'_, OfficeSaveReceipt>;
    fn export_office_artifact(&self, req: ExportOfficeArtifactRequest) -> BackendFuture<'_, OfficeExportReceipt>;
}
```

### 5.3 Remote Protocol v2 & Shared Session Attachment

- **Wire transport (`crates/core/src/remote_v2.rs`)**:
  - `RemoteWorkbenchRequest::OfficeRpc(RemoteOfficeRequest)` carries typed read/write requests; write variants require `MutationRequest` idempotency keys so reconnects never replay a cell edit or proposal acceptance twice.
  - Large rendered PNG/SVG payloads travel over `RemoteBinaryFrameKind::OfficeAsset` (or content-addressed runtime attachment endpoints keyed by `(session_id, target_key)`), avoiding base64 inflation inside JSON timeline/RPC frames.
  - `BackendCapabilitySnapshot` advertises `office: bool` so older remote servers degrade gracefully.
- **Shared human + Agent session attachment**:
  - `OfficeService` indexes open workspace files by `(workspace_id, canonical_path)`.
  - When an Agent or Bot calls `office_open` on a file the user already has open in `vibex-office-ui` (or vice versa), both attach to the **same authoritative `OfficeSession`**, streaming `BackendEvent::OfficeSessionUpdated(OfficeDocumentSnapshot)` to all connected clients immediately.

---

## 6. Built-In `Office` Loopback MCP Server (`crates/office/src/mcp/`)

`crates/desktop-runtime/src/office.rs` (`OfficeRuntime`) hosts a loopback Streamable HTTP MCP endpoint (`OFFICE_MCP_SERVER_ID = "Office"`) plus a stdio bridge for stdio-only ACP adapters, following the exact pattern of `BrowserRuntime` in `crates/desktop-runtime/src/browser.rs`.

### 6.1 Session Scoping, Confinement & Approval Policy

1. **Per-session bearer token**: Each Project Agent session and Bot session (including scheduled routines and IM channel turns) receives a scoped bearer token mapping calls back to `(VibexSessionId, Option<BotId>, allowed_workspace_roots)`.
2. **Path confinement**: Every file path passed to `office_open`, `office_create(template_path)`, or `office_save` is canonicalized through `crates/fs` against the session's permitted workspace root (or the Bot's isolated home workspace + user-attached files). Symlink escapes and hidden dotfile segments (`.git`, `.env`, `.ssh`) are rejected closed.
3. **Proposal-first safety on existing user documents**:
   - Creating a new file (`office_create` + `office_edit` + `office_save` to a **new** non-existent path) executes without interrupting the user.
   - Modifying an **existing** workspace file defaults to `office_propose`, which stages a non-destructive `OfficeProposalSummary` in memory and surfaces a review card in the UI / Bot timeline without overwriting disk.
   - Calling `office_save` to overwrite an existing file with unreviewed direct `office_edit` mutations requires either an already user-accepted proposal or an explicit `PermissionRequest` (`PermissionRiskCategory::FileWrite`) approved by the user.

### 6.2 Twelve Orthogonal MCP Tools

| Tool Name | Read/Write | Purpose & Key Semantics |
| --- | --- | --- |
| `office_open` | Read | Opens an existing `.docx`/`.xlsx`/`.pptx`/template/macro-package/`.emf`/`.wmf`/`.ods` within allowed roots (attaching to a live session if open) and returns `session_id`, detected `engine`, `role`, `access_mode`, `doc_version`, and high-level `summary`. |
| `office_create` | Create | Creates an untitled editable `.docx`, `.xlsx`, or `.pptx` session in memory—either from built-in clean OOXML skeletons (`blank.rs`) or instantiated from an existing `.dotx`/`.xltx`/`.potx` `template_path`. |
| `office_close` | Lifecycle | Releases the caller's lease on `session_id` (if no UI viewer holds it, flushes or evicts according to clean/dirty state). |
| `office_outline` | Read | Paginated structural map: DOCX headings/paragraphs/tables/content-controls/comments; XLSX sheets/used-ranges/tables/defined-names/charts; PPTX slides/layouts/shapes/notes/comments. |
| `office_grep` | Read | Bounded literal/case-insensitive search across paragraphs, displayed cell values/formulas, slide shapes, and comments; returns version-bound `anchor` tokens. |
| `office_read` | Read | Reads exact content at an `anchor`, paragraph range, slide index, or XLSX `A1:D20` range (values, formulas, formatting runs, calculation freshness), or exports bounded anchored Markdown. |
| `office_edit` | Write (Session) | Version-checked (`expect_version`) atomic edit batch (`<= 128` steps) for newly created documents or explicitly authorized direct edits. XLSX operations include conditional rules, sheet reorder, and lossless-safe sheet duplication; unsupported duplicate-sheet structures are refused before mutation. Returns new `doc_version` + recalculation/layout receipt, or typed `OfficeEditRefusal` leaving state untouched. |
| `office_propose` | Write (Proposal) | Stages an attributed (`author`, `note`) edit batch as a pending human-reviewable `OfficeProposalId` without mutating the committed baseline; broadcasts live update to Desktop/Mobile/Bot surfaces. |
| `office_proposal_decide` | Write (Proposal) | Lists proposals, withdraws an Agent's own pending proposal, or applies a decision when authorized (`accept`, `accept_tracked` for Word Tracked Changes, `reject`). |
| `office_render` | Read (Visual) | Renders a DOCX page, PPTX slide, XLSX cell range/chart, `.emf`/`.wmf` diagram, or a pending proposal's cropped before/after region to PNG (with optional anchor labels for multimodal self-check). |
| `office_verify` | Read (Audit) | Trial-saves and reopens the session (or a specific `proposal_id`) in memory, auditing untouched OPC part byte identity and reporting any structural XML element delta (`OfficeVerifyReport`). |
| `office_save` | Write (Disk) | Atomically writes committed state (or a macro-free sanitized copy / `.pdf` / `.svg` / `.png` export) to a workspace path with `crates/fs` revision guarding. Never overwrites existing files silently. |

---

## 7. Shipped Architecture Milestones & Required Verification Gates

1. **Phase 1 (Implemented) — Core DTOs, `crates/office` Engine, Variant/Metafile Guards & Worker Isolation**:
   - Shipped `crates/core/src/office.rs` and `crates/office` (`blank`, `variants`, `fonts`, `metafile`, `ods_fallback`, `worker`, `docx`, `xlsx`, `pptx`, `verify`, and `bin/vibex-office-worker.rs`).
   - Unit and integration tests cover zip-bomb ratio rejection, path-traversal/alias rejection, spoofing `.xlsm`-as-`.xlsx` macro sanitization, `.dotx`/`.potx` template instantiation and `ContentType` preservation, `.emf`/`.wmf` bounded SVG output with zero scripts, worker timeout/crash reap recovery, and zero path/content sentinels in serialized diagnostics.
   - Verified via `node scripts/check-licenses.mjs --write` and `pnpm check:licenses`.
2. **Phase 2 (Implemented) — `OfficeRuntime`, `OfficeBackend`, Remote v2 & Built-In `Office` MCP**:
   - Wired `OfficeService` into `DesktopRuntime`, `BackendFacade`, `RemoteGateway` v2, and loopback `Office` MCP injection for Project Agents and Bots.
   - Verified shared UI + Agent session attachment, `STALE_TARGET` optimistic concurrency refusal, idempotent `MutationRequest` replay over `WebRemoteBackend`, and workspace path confinement.
3. **Phase 3 (Implemented) — `crates/vibex-office-ui` Viewing, Proposal Review & Git Semantic Diff**:
   - Shipped NSH viewing stages, `@file#anchor` selection grounding, proposal review drawer, and semantic OOXML Git diff (see [Vibex Office Workbench Product & Surface Specification](../surfaces/office.md)), replacing legacy `apps/desktop/src/office_surface.rs` and retiring `crates/content/src/office.rs`.
4. **Phase 4 (Implemented) — Spatial 3-Mode Workbench, Persistent Stage Editing, `Bot Live Stage` Modality & Mobile Parity**:
   - Shipped spatial floating-island + 3-mode (`Read` · `Review` · `Edit`) + concentric bottom floating capsules UX with `StageMountKey` persistent `Scroll`/`DataTable` mounting, format-aware incremental refresh, self-write `compute_path_fs_revision` watcher immunity, adaptive DOCX multiline/alignment/color/highlight/font-size/line-spacing/indent/table-row editing, live word count, inline images (insert from workspace path or base64, resize, delete), table cell merge/split & shading/borders, header/footer & `{PAGE}`/`{NUMPAGES}` page numbers, footnotes/endnotes, section page setup (portrait/landscape, A4/Letter, margin presets), and paragraph hyperlinks (with non-`w14:paraId` fallback), styled XLSX `DataTableStyles` selection/range-clear/2D paging, per-column value filtering, row/column hide & unhide visibility collapse, rich cell typography/borders/vertical-alignment/format-painter/row-height drag & AutoFit/hyperlinks/remove-duplicates/multi-key sort/text-to-columns/cell comments/dropdown data validation/tab colors/basic OOXML chart insertion/paste-values/transpose-paste, conditional-format authoring, and sheet rename/reorder/duplication, PPTX direct canvas drag-move with snap-to-center/peer-edge guides & 8-handle resize (`PptxTransformShape`), workspace/inline image insertion (`PptxInsertImage`), native OOXML tables (`PptxInsertTable`, `PptxEditTableCell`, `PptxModifyTableStructure`), slide layout switching (`PptxSetSlideLayout` with 4 built-in blank layouts), slide hide/unhide (`PptxSetSlideHidden`, auto-skipped in Presentation mode), multi-shape align & distribute (`PptxAlignShapes`), connectors (`line`) & extended shapes, shape fill opacity, bullets & line spacing, crisp `2.0×` single-slide PNG export, slide background, shape stroke/rotation/z-order stepping, and `F5`/`Shift+F5` presentation mode with live timer & notes overlay, plus blank document creation (`87` `OfficeEditOperation` variants + Word Tracked Changes `AcceptTracked` attribution), alongside `BotStageModality::Office` (`crates/vibex-bot-ui`, `apps/desktop/src/bot_stage.rs`), compact Mobile `nsh` Office viewer (`apps/mobile/src/office_viewer.rs` over `WebRemoteBackend`), and `/office-proposal` offline deterministic replay in `Fake Agent (Dev)`.

Required gates when modifying Office runtime or UI crates:
```bash
cargo test -p vibex-office --locked
pnpm check:affected
pnpm check:desktop-ui
pnpm check:mobile-native
pnpm check:licenses
```
