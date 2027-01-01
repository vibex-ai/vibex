# Universal File Workbench Runtime, Encoding, Streaming & Native Media Specification

- **Status**: Engineering Contract (Wave 0, Wave 1, Wave 2 Data + Archive incl. `.xz`/`.7z`, Wave 3 + 3.5 Route B Native Media w/ Linux supervised GStreamer helper, Hex Binary Inspector, Large Log Stream, and Bot Live Stage `Document` generalization implemented)
- **Authority**: `DesktopRuntime` (`crates/desktop-runtime`) via `crates/core`, `crates/fs`, `crates/content`, `crates/office`, `crates/vibex-backend`, `crates/remote`, and `crates/vibex-remote-client`
- **Related specs**:
  - [Architecture Baseline](../../architecture/baseline.md)
  - [UI Architecture Boundary](../../architecture/ui-boundary.md)
  - [Local Workbench Services](local-workbench-services.md)
  - [Native Content Preview Runtime](native-content.md)
  - [Office Document Engine & Built-In MCP](office.md)
  - [Remote Protocol](remote-protocol.md)
  - [Rust Dependency Source Guidelines](rust-dependencies.md)
  - [Packaging & PTY Host Environment](packaging-and-pty.md)
  - [Universal File Workbench Surface Specification](../surfaces/universal-file-workbench.md)

---

## 1. Scope & Architectural Invariants

Vibex expands from code, Markdown, PDF, basic images, local HTML, and modern OOXML Office documents into a **Universal File Workbench** covering all high-frequency developer, data, media, document, and archive formats across Desktop, Mobile, and Terminal clients.

### 1.1 Non-Negotiable Invariants

1. **Sole runtime authority (`DesktopRuntime`)**: All filesystem reads/writes, charset decoding/re-encoding, archive inspection, tabular viewport slicing, PDF rasterization, and remote media streaming are owned exclusively by `DesktopRuntime` (hosted inside `apps/desktop` or headless `apps/server`). Mobile (`apps/mobile`) and TUI (`apps/tui`) remain thin `BackendFacade` clients.
2. **Content-sniffing and resource bounds on all untrusted files**: File extensions route to a preview surface, but parsers verify magic headers and enforce strict size, entry-count, compression-ratio (`<= 100:1`), XML-depth, and pixel-area ceilings before allocating unbounded buffers.
3. **Zero link-time native media bloat**: Desktop media playback (Route B) never hard-links GStreamer on macOS, Windows, or Linux. macOS uses system `AVFoundation` (`dlopen`), Windows uses system `Media Foundation` (`IMFMediaEngine`), and Linux dynamically probes `libgstreamer-1.0.so.0` at runtime (`libloading`) so Linux hosts without GStreamer still launch cleanly and AppImage graphics/ABI isolation remains intact.
4. **Published `crates.io` dependencies only**: No vendoring, git overrides, or `[patch.crates-io]` forks ([rust-dependencies.md](rust-dependencies.md)). Every dependency addition passes `pnpm check:licenses`.

---

## 2. Unified File Classification (`crates/desktop-model/src/content_preview.rs`)

`ContentPreviewKind` governs how clients route a workspace or external file:

| Kind | Extensions | Wave | Backend Authority |
| --- | --- | --- | --- |
| `TextEditor` | Source/config/logs + non-UTF-8 CJK/legacy encodings (`GB18030`/`GBK`/`Big5`/`Shift-JIS`/`EUC-KR`/`Windows-1252`) + `> 8 MiB` paged log stream | Wave 1 / Wave 4 | `FileBackend` (`crates/fs`) |
| `Markdown` | `.md` `.mdx` `.markdown` | Shipped | `FileBackend` |
| `Diagram` | `.mmd` `.mermaid` `.puml` `.plantuml` | Wave 1 | `FileBackend` + native diagram SVG/`resvg` renderer |
| `Image` | `.png` `.jpg` `.jpeg` `.gif` `.webp` `.svg` `.bmp` `.ico` `.tif` `.tiff` + **`.avif` `.heic` `.heif`** | Wave 1 | `FileBackend` + OS/native image decoders |
| `Pdf` | `.pdf` | Desktop shipped / Mobile Wave 1 | `PdfBackend` (`DesktopRuntime` supervised PDFium worker) |
| `Office` | `.docx`/`.xlsx`/`.pptx`/templates/macros/`.ods`/`.emf`/`.wmf` + **`.xls` `.xlsb` `.vsdx`** + `.doc`/`.ppt` summary | Shipped / Wave 2 | `OfficeBackend` (`crates/office`) |
| `DataTable` | `.csv` `.tsv` `.sqlite` `.sqlite3` `.db` `.parquet` `.arrow` `.feather` `.safetensors` `.npy` | Wave 2 / Wave 4 | `DataBackend` (`crates/data-viewer`, `<= 4,000` cells/RPC) |
| `Media` | `.mp4` `.mov` `.m4v` `.webm` `.mkv` `.avi` + `.mp3` `.wav` `.flac` `.m4a` `.aac` `.ogg` `.opus` | Wave 3 | Route B: Mobile native `nsh` `video()` + Desktop `NativeComponent` + HTTP `206 Range` `MediaStreamServer` |
| `RichDoc` | `.ipynb` `.odt` `.odp` `.epub` `.rtf` | Wave 4 | Bounded read-only JSON/ZIP/RTF parser |
| `Archive` | `.zip` `.tar` `.gz` `.tgz` `.bz2` `.xz` `.zst` `.jar` `.apk` `.whl` `.7z` `.vbxpkg` | Wave 2 | `ArchiveBackend` (Zip-bomb & path-traversal guarded) |
| `Font` | `.ttf` `.otf` `.woff` `.woff2` | Wave 2 | `skrifa` + `wuff` metadata & glyph projection |
| `HexBinary` | Unknown binaries (`.bin` `.wasm` `.so` `.dll` `.dylib` `.exe` `.o` `.class`) | Wave 2 | `FileBackend::read_file_hex_slice` (`<= 64 KiB` pages) |
| `BrowserPage` | `.html` `.htm` `.xhtml` `.shtml` | Shipped | Embedded Browser + `LocalPreviewServer` |

Plugin-contributed `CustomEditor` entries (`PluginSlotKind::CustomEditor`) take precedence when registered as `Default` for a matching pattern (e.g., `.excalidraw`, `.drawio`, `.glb`, `.stl`, `.har`, `.pem`, `.psd`).

---

## 3. Wave 1 Runtime Contracts

### 3.1 Multi-Encoding Text Decode & Round-Trip (`crates/core` & `crates/fs`)

1. **`FileEncoding` variants (`crates/core/src/file.rs`)**:
   - Existing: `Utf8`, `Utf8Bom`, `Utf16Le`, `Utf16Be`, `Latin1`, `Binary`.
   - Added: `Gb18030` (superset of GBK/GB2312), `Big5`, `ShiftJis`, `EucKr`, `Windows1252`.
2. **Optional override on `FileReadRequest` & `RemoteFileReadRequest`**:
   - `encoding_override: Option<FileEncoding>` (`#[serde(default)]` for backwards wire compatibility). When specified and not `Binary`, `WorkspaceFileService::read_file` decodes strictly with the requested charset instead of auto-detecting.
3. **Deterministic auto-detection order (`crates/fs`)**:
   - `UTF-8 BOM` → `UTF-16 LE BOM` → `UTF-16 BE BOM` → strict `UTF-8` → binary control-byte / NUL rejection → CJK multibyte validity & structural scoring (`Gb18030`, `ShiftJis`, `Big5`, `EucKr`) using `encoding_rs` (already pinned in `Cargo.lock`) → `Windows1252` (when bytes fall in `0x80..=0x9F` printable punctuation) → `Latin1` → `Binary`.
4. **Lossless round-trip write**:
   - `encode_file_content` encodes edits back using `encoding_rs` for `Gb18030` / `Big5` / `ShiftJis` / `EucKr` / `Windows1252`, failing cleanly with `validation/file_write_encoding_unmappable` if characters cannot be represented in the target legacy charset rather than silently writing `?` replacements.

### 3.2 Modern Image Decoding (`.avif`, `.heic`, `.heif`)

1. **Routing**: `crates/fs::preview_kind`, `crates/desktop-model::content_preview_kind_for_path`, and desktop image loader recognize `.avif`, `.heic`, and `.heif` as `Image`.
2. **Platform-native, zero-C-link decoding strategy**:
   - **macOS / iOS**: Decode via system `ImageIO` (`CGImageSourceCreateWithData` through already-pinned `objc2-image-io`), supporting both HEIC/HEIF and AVIF natively without third-party C libraries.
   - **Linux**: Probe system `libheif.so.1` dynamically at runtime via `libloading` (handles both HEIC and AVIF when installed on the host); never hard-link `libheif` or `libdav1d` at compile time.
   - **Windows**: Probe Windows Imaging Component (`IWICImagingFactory`) for installed HEIF/AV1 codecs.
   - **Honest fallback**: If the host lacks a codec for `.avif`/`.heic`/`.heif`, return a typed `capability/image_codec_unavailable` error so the UI displays a calm diagnostic card with **`Open in system app`** rather than an opaque binary failure.
3. **Bounds**: All decoded bitmaps obey `IMAGE_SOURCE_MAX_BYTES` (`<= 16 MiB` source cap for modern camera photos with automatic viewport downscale when needed), `IMAGE_MAX_DIMENSION` (`16,384 px`), and `IMAGE_MAX_DECODED_BYTES` (`64 MiB`).

### 3.3 Remote Paged PDF Backend (`PdfBackend` & Remote v2)

Enables Mobile (`apps/mobile`) and remote Desktop seats to render workspace PDFs without bundling PDFium or downloading entire 100 MiB PDFs to mobile RAM:

1. **DTOs (`crates/core/src/pdf.rs`)**:
   - `OpenPdfSessionRequest { workspace_id, path, password }` → `PdfDocumentSnapshot { session_id, workspace_id, path, page_count, pages: Vec<PdfPageSizePt>, title }`
   - `RenderPdfPageRequest { session_id, page_index, target_width_px }` (`target_width_px` clamped to `64..=2048`) → `PdfRenderedPage { session_id, page_index, width_px, height_px, png_bytes_base64_or_binary }`
   - `ClosePdfSessionRequest { session_id }`
2. **Runtime Authority (`crates/desktop-runtime/src/pdf.rs`)**:
   - Reuses `vibex_content::PdfiumEngine::discover_library_path()` and `PdfDocumentController` under the exact bounds of [native-content.md](native-content.md) (`<= 256 MiB` source, `1..=10,000` pages, `<= 16` concurrent sessions, `300 s` idle eviction, workspace path confinement via `crates/fs`).
   - Renders each requested page to PNG bounded by `<= 4 MiB` encoded payload for safe Remote v2 / Relay E2EE transport.
3. **Remote Protocol v2 (`crates/core/src/remote_v2.rs`, `crates/remote`, `crates/vibex-remote-client`)**:
   - `RemoteWorkbenchRequest::PdfRpc(RemotePdfRpcRequest)` following the `RemoteOfficeRpcRequest` pattern, gated by `BackendCapabilitySnapshot::pdf_remote: bool` (graceful fallback on older servers).

---

## 4. Wave 2–4 Runtime Architecture Summary

### 4.1 Wave 2: `DataBackend` & `ArchiveBackend`

- **`DataBackend` (`crates/data-viewer`)**: Unified bounded viewport engine (`<= 4,000` cells per RPC) serving:
  - **CSV / TSV**: Streaming offset-indexed reader + lossless cell edit & save via `csv`.
  - **SQLite (`.sqlite` / `.sqlite3` / `.db`)**: `rusqlite` opened strictly with `SQLITE_OPEN_READ_ONLY` + `PRAGMA query_only = ON` + extension loading disabled + `5 s` `progress_handler` query timeout + `LIMIT 2,000` cap.
  - **Legacy Excel (`.xls` / `.xlsb`)**: Pure-Rust `calamine` read-only sheet adapter into `OfficeSheetViewport` / `DataViewport`.
- **`ArchiveBackend` (`crates/content::archive`)**: Read-only virtual container index + on-demand single-entry bounded extraction (`zip`, `tar`, `flate2`, `bzip2`, `zstd`, optional `sevenz-rust`), inheriting `crates/office/src/limits.rs` Zip-bomb limits (`<= 10,000` entries, `<= 100:1` ratio, `<= 8 MiB` single entry).
- **Hex & Font Inspection**: `FileBackend::read_file_hex_slice(offset, <= 64 KiB)` + magic header sniffer; `skrifa` + `wuff` font metadata & glyph preview.

### 4.2 Wave 3: Native Media Playback (Route B) & HTTP `206 Range` Streaming

- **Desktop GPUI `NativeComponent("vibex-media-video")`**:
  - **macOS**: `dlopen` `AVFoundation` (`AVPlayer` + `AVPlayerItemVideoOutput`) → `CVPixelBuffer` painted zero-copy via `gpui::surface` / `Window::paint_surface`.
  - **Windows**: `IMFMediaEngine` Frame Server Mode + D3D11/DXGI → BGRA `RenderImage` with mandatory `pending_drop` + `window.drop_image` eviction on every frame swap.
  - **Linux**: `libloading` dynamic probe for `libgstreamer-1.0.so.0` (`playbin` → `appsink(BGRA)` → `RenderImage`, plus audio-only path without waiting for video preroll), isolated inside the supervised self-exec child helper `vibex-desktop --media-gst-helper` over framed stdin/stdout IPC so third-party codec crashes never terminate the main GPUI desktop process.
- **Authenticated HTTP `206 Partial Content` Stream (`MediaStreamServer`)**:
  - Capability-token loopback/remote endpoint supporting `Accept-Ranges: bytes`, `Content-Range`, path confinement, and immediate token revocation on tab close so Mobile and remote Desktop stream large videos without buffering whole files in memory.

### 4.3 Wave 4: Rich Docs, Data Science, Large Logs & Plugin Custom Editors

- **`.ipynb` Notebook**: Pure-Rust JSON cell parser feeding Markdown/code/output projection.
- **`.parquet` / `.arrow` / `.safetensors` / `.npy`**: Supervised worker reading schema/tensor metadata + bounded row slices into `DataViewport`.
- **`.odt` / `.odp` / `.epub` / `.rtf`**: Bounded read-only ZIP/XML/RTF structured document projection.
- **Large Text Stream (`> 8 MiB`)**: Sparse newline offset indexer + `read_file_lines_window` for 100+ MiB logs (`< 32 MiB` resident memory).
- **Legacy `.doc` / `.ppt`**: OLE2 text/metadata extraction + optional local LibreOffice headless conversion to PDF for viewing in `PdfSurface`.

---

## 5. Required Verification Gates

- `cargo test -p vibex-core -p vibex-fs -p vibex-desktop-model -p vibex-content -p vibex-desktop-runtime --locked`
- `pnpm check:affected` / `pnpm check:rust`
- `pnpm check:desktop-ui` (36-theme WCAG contrast & static hygiene)
- `pnpm check:mobile-native` (Android JNI / iOS host contract)
- `pnpm check:licenses` (whenever `Cargo.lock` or workspace crates change)
