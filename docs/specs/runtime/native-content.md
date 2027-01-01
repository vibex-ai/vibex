# Native Content Preview Runtime

Bounded PDF rendering, supervised per-request PDFium process isolation, and
content surface lifecycle contracts for `crates/content` and desktop native
preview surfaces.

> **Note**: Office Open XML (`.docx`/`.xlsx`/`.pptx`, templates, macro-sanitized read-only), `.emf`/`.wmf` metafile, and `.ods` handling migrated out of `crates/content` into `crates/office` (`vibex-office`) and `crates/vibex-office-ui`; see [Office Document Engine & Built-In MCP](office.md) and [Office Workbench Surface](../surfaces/office.md). The bounded Office ZIP/XML parsing scenario below remains as the baseline untrusted archive/XML hygiene contract inherited by `crates/office`.

## Scenario: Bounded PDF Controller Load And Render Lifecycle

### 1. Scope / Trigger

- Trigger: GPUI or another local preview opens and renders PDF bytes through
  `PdfDocumentController` and the reviewed PDFium runtime.
- A PDF feasibility spike proves engine viability only. Product-controller
  behavior requires separate evidence through the actual controller API.

### 2. Signatures

```text
PdfDocumentController::activate(generation)
PdfDocumentController::open(&PdfiumEngine, bytes, password, generation)
PdfDocumentController::render_viewport(
  &PdfiumEngine, password, PdfViewportRequest, &PdfCancellationToken
)
PdfDocumentController::close(generation)
read_pdf_source(path) -> Vec<u8>

vibex-desktop --native-content-pdf-controller \
  <pdfium-library> <fixture.pdf> <encrypted-fixture.pdf> \
  <too-many-pages.pdf> <extreme-page.pdf> <oversized-source.pdf> <output.json>
VIBEX_PDF_ENCRYPTED_FIXTURE_PASSWORD=<reviewed-test-password>
```

### 3. Contracts

- A caller must activate a non-zero generation before `open()`. A mismatched
  generation returns `conflict/pdf_activation_stale` without clearing the
  current document.
- Once a generation is accepted for a new open, transition to `Loading` and
  release the previous source bytes, metadata, and decoded-page cache before
  source-size validation or a native PDFium call. A failed reload must never
  leave the old document visible.
- Empty or over-256-MiB source, native load, page-count, and page-metadata
  failures all increment `loadFailures`, clear `documentLoaded`, and transition
  the lifecycle to `Error` with a stable code.
- Filesystem callers use `read_pdf_source()` before PDFium binding. It rejects
  metadata size 0 or greater than 256 MiB without reading the file, then reads
  through a 256-MiB+1 limiter and rechecks the resulting length so a file that
  grows between metadata and read cannot cause an unbounded allocation.
- Accept 1-10,000 pages. Viewports require an ordered in-range page span and a
  target width from 64 through 4,096 pixels. Render visible pages plus one page
  of overscan on each bounded side.
- Cache keys include page index and target width. The decoded RGBA cache is
  bounded by both page count and bytes, uses LRU eviction, and never inserts a
  page larger than the byte budget.
- Page metadata dimensions must be finite and positive. Before calling PDFium
  render, estimate `targetWidth * ceil(targetWidth * heightPoints / widthPoints) * 4`
  with checked arithmetic and reject work above the cache byte budget. Do not
  allocate a large native bitmap and discover the budget violation only at cache
  insertion.
- Check cancellation before native rendering, between pages, and before cache
  insertion. Cancellation returns `conflict/pdf_render_cancelled` and increments
  only the bounded cancellation counter.
- `close()` releases source bytes, metadata, and decoded pages. Diagnostics
  contain engine/version, counts, stable codes, and resource budgets only; never
  paths, PDF text, source bytes, passwords, or rendered content.
- Controller evidence is distinct from `pdf_spike`. The deterministic encrypted
  fixture uses a fixed file ID and reviewed test-only PDF 1.4 Standard Security
  Handler input; its generator and SHA-256 are committed. The test password may
  enter only the fixture contract and the runner's temporary environment. It
  must not enter CLI arguments, controller state, evidence, diagnostics, or
  logs, and the legacy fixture encryption is not a production recommendation.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Generation was not activated or changed | `conflict/pdf_activation_stale`; preserve current state. |
| Empty or source over 256 MiB | `validation/pdf_source_size_invalid`; clear old state and enter `Error`. |
| Source metadata cannot be read | `storage/pdf_source_metadata_failed`; do not bind PDFium. |
| Source grows past 256 MiB after metadata | Limited read returns at most 256 MiB+1, then `validation/pdf_source_size_invalid`. |
| Corrupt PDFium format | `validation/pdf_document_corrupt`; increment `loadFailures`. |
| Password required or incorrect | `capability/pdf_password_required`. |
| Correct reviewed fixture password | Open and render normally without storing the password. |
| Zero pages or more than 10,000 | `capability/pdf_page_count_unsupported`. |
| Metadata lookup fails | `process/pdf_page_metadata_failed`; increment `loadFailures`. |
| Non-finite or non-positive page dimensions | `validation/pdf_page_dimensions_invalid`. |
| Invalid viewport or width | `validation/pdf_viewport_invalid`; do not render. |
| Estimated RGBA exceeds cache bytes | `capability/pdf_page_exceeds_cache_budget` before native render. |
| Pre-cancelled or cancelled render | `conflict/pdf_render_cancelled`; do not insert the pending page. |
| One decoded page exceeds cache bytes | `capability/pdf_page_exceeds_cache_budget`. |
| Close succeeds | lifecycle `Closed`, zero resident pages/bytes, no loaded metadata. |

### 5. Good / Base / Bad Cases

- Good: activate generation 2 while generation 1 content is loaded, open corrupt
  bytes, and observe `Error`, no metadata, zero resident cache, and one
  additional load failure.
- Good: render page 0 at fit width twice; the second viewport reuses both page 0
  and its one-page overscan without incrementing native render requests.
- Good: the deterministic encrypted fixture fails with `pdf_password_required`
  for no password and an incorrect password, then opens/renders with the
  reviewed password; both failures clear document/cache state and no report
  contains the password.
- Good: a sparse 256-MiB+1 source is rejected before content allocation; a
  deterministic 10,001-page fixture fails with `pdf_page_count_unsupported`; an
  extreme page fails RGBA preflight with `pdf_page_exceeds_cache_budget` and
  adds zero native render requests.
- Base: scan a 12-page fixture with a three-page cache; resident pages remain at
  or below three and eviction is non-zero.
- Bad: validate or call PDFium first, then clear the previous document only
  after the new load succeeds. A failed reload can expose stale content under
  the new target.
- Bad: rename an old feasibility report and treat its private cache
  implementation as proof that `PdfDocumentController` honors lifecycle,
  cancellation, and close contracts.
- Bad: call `fs::read()` first and rely on `open(bytes)` to reject an oversized
  source after the entire file has already been allocated.

### 6. Tests Required

- Unit-test activation, load-state reset, failure accounting, LRU page/byte
  bounds, oversized-page rejection, pre-render byte estimation, cancellation
  token sharing, and diagnostic redaction.
- Run the real controller against the reviewed Linux PDFium library and 12-page
  fixture. Assert metadata, fit/zoom aspect ratio, overscan indexes, cache
  reuse/eviction, pre-cancellation, source-size/corrupt errors, failed-reload
  clearing, and close release.
- Verify the deterministic encrypted fixture byte-for-byte. Run missing,
  incorrect, and correct password cases through real PDFium; assert exact codes,
  failure counts, zero retained state after failure, successful correct-password
  rendering, and a repository evidence scan that rejects the fixture password.
- Verify the deterministic large fixtures and a temporary sparse oversized
  source. Assert exact error codes, page-count failure cleanup, zero native
  render requests for the extreme page, and zero decoded bytes for every
  rejected input.
- Bind committed evidence to controller source, lifecycle source, CLI runner,
  fixture, PDFium review, root lockfile, and runtime library SHA-256. Run its
  negative self-test.
- Recapture the older engine-feasibility and Native Content evidence when their
  bound source trees change; rebuild Linux packages before the final root
  `pnpm check`.

### 7. Wrong vs Correct

#### Wrong

```rust
let document = engine.load(bytes)?;
self.bytes = Some(bytes);
self.metadata = Some(read_metadata(document)?);
self.cache.clear();
```

#### Correct

```rust
self.lifecycle.begin_load(generation)?;
self.clear_document();
let document = match engine.load(bytes) {
    Ok(document) => document,
    Err(error) => return self.fail_open(generation, error),
};
// Stage bounded metadata, finish lifecycle, then publish the new document state.
```

## Scenario: Supervised Per-Request PDFium Worker

### 1. Scope / Trigger

- Trigger: product GPUI PDF loading or page rendering invokes PDFium against an
  untrusted local document.
- Thread cancellation and generation fencing are insufficient because a native
  crash or non-returning call can terminate or permanently occupy the desktop
  process.

### 2. Signatures

```text
run_isolated_pdf_request(
  libraryPath, documentPath, generation, pageIndex, targetWidth,
  timeout, &PdfCancellationToken, PdfWorkerFaultMode
) -> IsolatedPdfExecution

vibex-desktop --native-content-pdf-worker-once \
  <pdfium-library> <fixture.pdf> <generation> <page-index> <target-width> \
  <output-directory> <report.json> <none|crash|hang>

vibex-desktop --native-content-pdf-worker-supervisor \
  <pdfium-library> <fixture.pdf> <output.json>

vibex-desktop --native-content-pdf-worker-soak \
  <pdfium-library> <fixture.pdf> <output.json>
```

### 3. Contracts

- Spawn one child process per PDF request. The child alone binds PDFium, owns
  the `PdfDocumentController`, reads the source, decodes pages, and writes
  bounded RGBA files plus a versioned JSON report into a request-specific
  temporary directory.
- The parent polls without blocking the GPUI foreground. Cancellation or the
  15-second hard deadline kills and waits for the child before returning.
  Normal, error, crash, timeout, and cancellation paths must reap every
  successfully spawned child.
- Child output paths must be one normal path component. Validate checked RGBA
  byte dimensions and actual file length before constructing a `PdfPageBitmap`.
- The temporary directory is removed on every parent return path. Child stdout,
  stderr, document paths, PDF text, page pixels, and passwords are not copied
  into diagnostics or evidence.
- After child exit, current controller/native resident items and bytes are zero.
  A separate `lastWorkerResources` projection may report the last child's
  bounded peak cache metrics; it is not current residency.
- The first production boundary deliberately sacrifices controller-cache reuse
  across requests. GPUI may retain only its separately bounded `RenderImage`
  cache.
- The Linux soak runs 49 requests: 37 normal renders, four pre-cancellations,
  four aborts, and four hard timeouts, with a successful normal request after
  every fault. It samples `/proc` for parent RSS, open FDs, and direct children,
  and compares request-owned temporary directory counts before and after. Parent
  RSS growth is bounded to 64 MiB; current native resources remain zero.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Current executable or temporary directory unavailable | `pdf_worker_executable_unavailable` / `pdf_worker_temp_failed`; no child claimed. |
| Child cannot spawn | `pdf_worker_spawn_failed`; no child claimed or reaped. |
| Cancellation token changes while child runs | Kill and reap; `pdf_render_cancelled`; disposition `cancelled`. |
| Hard deadline expires | Kill and reap; `pdf_worker_timeout`; disposition `timed_out`. |
| Child aborts or exits non-zero | Reap; `pdf_worker_crashed`; disposition `crashed`. |
| Report schema/path/bitmap length is invalid | `pdf_worker_protocol_failed`; temporary files removed. |
| Child returns a typed controller error | Preserve the stable error code; disposition `clean_exit`; current resources zero. |
| Child succeeds | Return metadata/pages, reap child, remove temporary files, and expose only bounded last-worker metrics. |
| Soak ends with child/FD/temp-dir growth | Report `status=failed`; do not publish passing evidence. |
| Parent RSS grows by more than 64 MiB | Report `status=failed`; keep raw paths/content out of the report. |
| Non-Linux host invokes the `/proc` soak | Return an explicit unavailable error; retain source compatibility without a false pass. |

### 5. Good / Base / Bad Cases

- Good: a normal render succeeds, an injected abort becomes
  `pdf_worker_crashed`, the following render succeeds, an injected hang becomes
  `pdf_worker_timeout`, and the next render succeeds; all five children are
  started and reaped.
- Good: the GPUI surface cancels an obsolete page request, rejects its stale
  generation, and starts only the latest pending page after the old child is
  reaped.
- Base: opening an encrypted PDF returns `pdf_password_required` from a cleanly
  exited worker with zero current and last-worker resident bytes.
- Good: 49 soak requests start and reap 49 children, recover after all 12
  injected cancel/crash/timeout faults, retain the initial FD/child/temp-dir
  counts, and remain within the 64 MiB parent RSS growth budget.
- Bad: run PDFium in a background thread and call dropping the future crash
  containment.
- Bad: report the last child's decoded cache as current desktop-process native
  memory.

### 6. Tests Required

- Unit-test released resource budgets, unsafe/nested bitmap paths, and checked
  RGBA size overflow.
- Run the real supervisor against the reviewed Linux PDFium library and fixture.
  Assert normal render, crash detection, hard timeout, recovery after both
  failures, five children started, five children reaped, and all privacy flags
  false.
- Commit source-bound evidence and negative self-tests that reject missed crash,
  missed timeout, unreaped child, failed recovery, or privacy leakage.
- The same evidence includes the real Linux soak and rejects child, FD,
  temp-directory, RSS-budget, current-resource, or privacy drift.
- Surface evidence must assert `resources` is released, `lastWorkerResources` is
  bounded, `workerProcesses.currentProcesses == 0`, and started/reaped counts
  match.

### 7. Wrong vs Correct

#### Wrong

```rust
cx.background_spawn(async move { controller.render_viewport(&engine, request, &token) });
// Dropping this future cannot contain abort() or a native call that never returns.
```

#### Correct

```rust
let execution = run_isolated_pdf_request(
    &library, &document, generation, page, width,
    PDF_WORKER_TIMEOUT, &token, PdfWorkerFaultMode::None,
);
// Publish only after the child is reaped and the UI generation is still current.
```

## Scenario: Bounded Office ZIP/XML Parsing

### 1. Scope / Trigger

- Trigger: GPUI or another local preview parses DOCX, XLSX, ODS, or PPTX bytes.
- Office archives are untrusted local input even when selected through a native
  file dialog; parsing must be bounded before a model reaches UI state.

### 2. Signatures

```text
OfficeDocumentController::open(path, bytes, generation)
OfficeDocumentController::open_with_control(
  path, bytes, generation, &OfficeCancellationToken, timeout
)

OfficeParserDiagnostics {
  archiveEntries, decodedBytes, rejectedEntries,
  cancelledRequests, timedOutRequests, documentLoaded, resources
}
```

### 3. Contracts

- Reject empty/source-oversized input, excessive entry counts, unsafe archive
  paths, decoded entries over 16 MiB, aggregate decoded bytes over 32 MiB, and
  compression ratios over 100 before XML model construction.
- One shared parse guard checks cancellation and the deadline in archive
  enumeration, XML event loops, slide enumeration, and before/after bounded part
  reads.
- XML is well formed only when EOF is reached at depth zero. `quick-xml` can
  emit EOF for an unclosed element without returning a reader error, so EOF
  alone is not success.
- Reject DTDs and custom entity references. Numeric and the five predefined XML
  references may be decoded without enabling entity expansion.
- Text budgets are UTF-8 byte budgets. Truncate only at a character boundary;
  never use `chars().take(remaining_bytes)` because multibyte text can exceed
  the byte cap.
- Any supported-format failure moves the lifecycle to `Error` with a stable
  code. Diagnostics retain counts/codes only and never paths, XML, cell values,
  paragraphs, slide text, or source bytes.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Cancellation token set | `conflict/office_parse_cancelled`; increment cancellation count. |
| Deadline reached | `process/office_parse_timeout`; increment timeout count. |
| EOF with non-zero XML depth | `validation/office_xml_malformed`. |
| DTD present | `capability/office_xml_doctype_unsupported`. |
| Unknown/custom entity | `capability/office_xml_entity_unsupported`. |
| Invalid UTF-8 part | `validation/office_part_encoding_unsupported`. |
| Unsafe path / entry count / size / ratio | The matching bounded `office_archive_*` error. |

### 5. Good / Base / Bad Cases

- Good: a DOCX containing CJK/emoji truncates at or below 256 KiB on a valid
  UTF-8 boundary, while cancellation/timeout counters remain content-free.
- Base: XLSX without `sharedStrings.xml` parses inline/numeric cells; if the
  optional part exists but is malformed, the error propagates instead of being
  silently converted to "missing".
- Bad: call `.ok()` on an optional archive part and swallow malformed XML,
  cancellation, timeout, or encoding failures.
- Bad: accept `<a>text` because the XML reader returned EOF without an error.

### 6. Tests Required

- Normal DOCX, XLSX/ODS 80 x 20, ordered PPTX, and legacy unsupported cases.
- Path traversal, entry-count, oversized entry, compression-ratio, malformed
  XML, invalid encoding, depth, DTD/entity, cancellation, timeout, and
  source-size cases.
- Multibyte text test asserting total bytes stay within `OFFICE_TEXT_LIMIT` and
  the result remains a valid character boundary.
- Serialize diagnostics after success and failure and scan for fixture
  content/path sentinels.
- Run `cargo test -p vibex-content --locked`, scoped Clippy with repository
  allowances, and root `pnpm check` before commit.

### 7. Wrong vs Correct

#### Wrong

```rust
Event::Eof => break;
output.push(value.chars().take(remaining_bytes).collect());
let shared = read_archive_text(archive, "xl/sharedStrings.xml", stats).ok();
```

#### Correct

```rust
Event::Eof if depth != 0 => {
    return Err(VibexError::validation("office_xml_malformed", "Office XML is malformed"));
}
Event::Eof => break;
let mut end = value.len().min(remaining_bytes);
while end > 0 && !value.is_char_boundary(end) { end -= 1; }
let shared = read_optional_archive_text(archive, "xl/sharedStrings.xml", stats, guard)?;
```
