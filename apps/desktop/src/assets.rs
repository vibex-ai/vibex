use std::{
    borrow::Cow,
    collections::HashMap,
    future::Future,
    sync::{Arc, Mutex, OnceLock},
};

use gpui::{
    AnyElement, App, Asset, AssetSource, Hsla, ImageCacheError, IntoElement, Pixels, RenderImage,
    Result as GpuiResult, SharedString, Styled as _, Window, img,
};
use gpui_component::{ActiveTheme as _, Icon, IconName};
use gpui_kit_assets::Assets as ComponentAssets;
use sha2::{Digest, Sha256};
use vibex_desktop_model::FileIconKind;

const INTER_PACKAGE_ROOT: &str = "../../../node_modules/.pnpm/@fontsource-variable+inter@5.2.8/node_modules/@fontsource-variable/inter";
// Keep every embedded font and icon blob in a `static` rather than a `const`:
// Rust inlines `const` slices at each referencing codegen unit, which emitted
// duplicate multi-megabyte copies (such as `wqy-microhei.ttc`) in `.rodata`.
static INTER_LATIN: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../node_modules/.pnpm/@fontsource-variable+inter@5.2.8/node_modules/@fontsource-variable/inter/files/inter-latin-wght-normal.woff2"
));
static INTER_LATIN_EXT: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../node_modules/.pnpm/@fontsource-variable+inter@5.2.8/node_modules/@fontsource-variable/inter/files/inter-latin-ext-wght-normal.woff2"
));
pub(crate) static IBM_PLEX_SANS_REGULAR: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/assets/fonts/ibm-plex-sans/IBMPlexSans-Regular.ttf"
));
pub(crate) static IBM_PLEX_SANS_ITALIC: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/assets/fonts/ibm-plex-sans/IBMPlexSans-Italic.ttf"
));
pub(crate) static IBM_PLEX_SANS_SEMIBOLD: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/assets/fonts/ibm-plex-sans/IBMPlexSans-SemiBold.ttf"
));
pub(crate) static IBM_PLEX_SANS_SEMIBOLD_ITALIC: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/assets/fonts/ibm-plex-sans/IBMPlexSans-SemiBoldItalic.ttf"
));
pub(crate) static LILEX_REGULAR: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/assets/fonts/lilex/Lilex-Regular.ttf"
));
pub(crate) static LILEX_ITALIC: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/assets/fonts/lilex/Lilex-Italic.ttf"
));
pub(crate) static LILEX_BOLD: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/assets/fonts/lilex/Lilex-Bold.ttf"
));
pub(crate) static LILEX_BOLD_ITALIC: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/assets/fonts/lilex/Lilex-BoldItalic.ttf"
));
/// The bundled sans family, whose italic face is loaded on every platform.
///
/// The interface family is user-configurable and may only install a roman
/// face (a system SF Pro Display, for example), so a run that must render
/// italics — the temporary preview tab — names this family instead of the
/// configured one.
pub const BUNDLED_SANS_FAMILY: &str = "IBM Plex Sans";
/// The bundled code family, loaded on every platform.
///
/// This is the face the generic `monospace` alias resolves to, and the family
/// Linux names as its default code font: the Linux font database is bounded
/// (see `platform::bounded_text`), so the platform default a font stack would
/// name — `DejaVu Sans Mono` — is not in it.
pub const BUNDLED_CODE_FAMILY: &str = "Lilex";
/// The bundled CJK family.
///
/// Shared with the image editor, which parses it with its own font database:
/// kept as a `static` so every module points at the same `.rodata` bytes
/// instead of emitting duplicate 5 MB copies across codegen units.
pub(crate) static WQY_MICROHEI: &[u8] =
    include_bytes!("../assets/fonts/wqy-microhei/wqy-microhei.ttc");
/// The bundled symbol family, used by the terminal and the code workbench.
///
/// Agent TUIs draw status marks, file icons and arrows from the private-use
/// area, which no text font covers. Without a font that does, those cells paint
/// the "missing glyph" box — the tofu an Agent's transcript is full of. Nerd
/// Fonts' symbols-only build covers exactly that area and nothing else, so it
/// cannot steal ordinary text from the code font; it is loaded on every
/// platform because it is not something a user is expected to have installed.
pub const BUNDLED_SYMBOL_FAMILY: &str = "Symbols Nerd Font Mono";
pub(crate) static SYMBOLS_NERD_FONT: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/assets/fonts/nerd-symbols/SymbolsNerdFontMono-Regular.ttf"
));
fn bundled_gpui_font_assets() -> [(&'static str, &'static [u8]); 10] {
    [
        (
            "fonts/ibm-plex-sans/IBMPlexSans-Regular.ttf",
            IBM_PLEX_SANS_REGULAR,
        ),
        (
            "fonts/ibm-plex-sans/IBMPlexSans-Italic.ttf",
            IBM_PLEX_SANS_ITALIC,
        ),
        (
            "fonts/ibm-plex-sans/IBMPlexSans-SemiBold.ttf",
            IBM_PLEX_SANS_SEMIBOLD,
        ),
        (
            "fonts/ibm-plex-sans/IBMPlexSans-SemiBoldItalic.ttf",
            IBM_PLEX_SANS_SEMIBOLD_ITALIC,
        ),
        ("fonts/lilex/Lilex-Regular.ttf", LILEX_REGULAR),
        ("fonts/lilex/Lilex-Italic.ttf", LILEX_ITALIC),
        ("fonts/lilex/Lilex-Bold.ttf", LILEX_BOLD),
        ("fonts/lilex/Lilex-BoldItalic.ttf", LILEX_BOLD_ITALIC),
        ("fonts/wqy-microhei/wqy-microhei.ttc", WQY_MICROHEI),
        (
            "fonts/nerd-symbols/SymbolsNerdFontMono-Regular.ttf",
            SYMBOLS_NERD_FONT,
        ),
    ]
}
static APP_ICON: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/assets/app-icons/icon.png"
));

pub fn window_icon() -> Result<Arc<image::RgbaImage>, String> {
    static WINDOW_ICON: OnceLock<Result<Arc<image::RgbaImage>, String>> = OnceLock::new();

    WINDOW_ICON
        .get_or_init(|| {
            let image = image::load_from_memory_with_format(APP_ICON, image::ImageFormat::Png)
                .map_err(|error| format!("failed to decode Vibex window icon: {error}"))?
                .resize_exact(256, 256, image::imageops::FilterType::Lanczos3)
                .into_rgba8();
            Ok(Arc::new(image))
        })
        .clone()
}

static VIBEX_ASSETS: &[(&str, &[u8])] = &[
    (
        "icons/vibex/settings.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/settings.svg"
        )),
    ),
    (
        "icons/vibex/vibex-mark.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/vibex-mark.svg"
        )),
    ),
    (
        "icons/vibex/openai.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/openai.svg"
        )),
    ),
    (
        "icons/vibex/claude.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/claude.svg"
        )),
    ),
    (
        "icons/vibex/opencode.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/opencode.svg"
        )),
    ),
    (
        "icons/vibex/gemini.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/gemini.svg"
        )),
    ),
    (
        "icons/vibex/qwen.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/qwen.svg"
        )),
    ),
    (
        "icons/vibex/copilot.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/copilot.svg"
        )),
    ),
    (
        "icons/vibex/database.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/database.svg"
        )),
    ),
    (
        "icons/vibex/image.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/image.svg"
        )),
    ),
    (
        "icons/vibex/download.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/download.svg"
        )),
    ),
    (
        "icons/vibex/upload.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/upload.svg"
        )),
    ),
    (
        "icons/vibex/brain.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/brain.svg"
        )),
    ),
    (
        "icons/vibex/shield-alert.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/shield-alert.svg"
        )),
    ),
    (
        "icons/vibex/circle-question-mark.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/circle-question-mark.svg"
        )),
    ),
    (
        "icons/vibex/sparkles.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/sparkles.svg"
        )),
    ),
    (
        "icons/vibex/list-checks.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/list-checks.svg"
        )),
    ),
    (
        "icons/vibex/crosshair.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/crosshair.svg"
        )),
    ),
    (
        "icons/vibex/chevrons-right-left.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/chevrons-right-left.svg"
        )),
    ),
    (
        "icons/vibex/chevrons-left-right.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/chevrons-left-right.svg"
        )),
    ),
    (
        "icons/vibex/import.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/import.svg"
        )),
    ),
    (
        "icons/vibex/plug-zap.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/plug-zap.svg"
        )),
    ),
    (
        "icons/vibex/grip-vertical.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/grip-vertical.svg"
        )),
    ),
    (
        "icons/vibex/activity.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/activity.svg"
        )),
    ),
    (
        "icons/vibex/clock.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/clock.svg"
        )),
    ),
    (
        "icons/vibex/boxes.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/boxes.svg"
        )),
    ),
    (
        "icons/vibex/library.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/library.svg"
        )),
    ),
    (
        "icons/vibex/pin.svg",
        include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/icons/pin.svg")),
    ),
    (
        "icons/vibex/pin-filled.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/pin-filled.svg"
        )),
    ),
    (
        "icons/vibex/pencil.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/pencil.svg"
        )),
    ),
    (
        "icons/vibex/corner-down-right.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/corner-down-right.svg"
        )),
    ),
    (
        "icons/vibex/send.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/send.svg"
        )),
    ),
    (
        "icons/vibex/monitor.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/monitor.svg"
        )),
    ),
    (
        "icons/vibex/smartphone.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/smartphone.svg"
        )),
    ),
    (
        "icons/vibex/circle-slash.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/circle-slash.svg"
        )),
    ),
    (
        "icons/vibex/rotate-ccw.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/rotate-ccw.svg"
        )),
    ),
    (
        "icons/vibex/pause.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/pause.svg"
        )),
    ),
    (
        "icons/vibex/trash-2.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/trash-2.svg"
        )),
    ),
    (
        "icons/vibex/wifi-outlined.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/wifi-outlined.svg"
        )),
    ),
    (
        "icons/vibex/arrow-to-top.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/arrow-to-top.svg"
        )),
    ),
    (
        "icons/vibex/zap.svg",
        include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/icons/zap.svg")),
    ),
    (
        "icons/vibex/message-square.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/message-square.svg"
        )),
    ),
    (
        "icons/vibex/git-branch.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/git-branch.svg"
        )),
    ),
    (
        // The route-group mark: a two-tone `keyline-icons:directions-sharp`
        // arrow crossing a track, distinct from the worktree's branch glyph the
        // group used to borrow.
        "icons/vibex/directions.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/directions.svg"
        )),
    ),
    (
        "icons/vibex/puzzle.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/puzzle.svg"
        )),
    ),
    (
        "icons/vibex/file-code.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/file-code.svg"
        )),
    ),
    (
        "icons/vibex/file-braces.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/file-braces.svg"
        )),
    ),
    (
        "icons/vibex/book-open-text.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/book-open-text.svg"
        )),
    ),
    (
        "icons/vibex/file-archive.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/file-archive.svg"
        )),
    ),
    (
        "icons/vibex/file-terminal.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/file-terminal.svg"
        )),
    ),
    (
        "icons/vibex/code-xml.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/code-xml.svg"
        )),
    ),
    (
        "icons/vibex/hash.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/hash.svg"
        )),
    ),
    (
        "icons/vibex/chevrons-right.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/chevrons-right.svg"
        )),
    ),
    (
        "icons/vibex/chevrons-left.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/chevrons-left.svg"
        )),
    ),
    (
        "icons/vibex/book-open.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/book-open.svg"
        )),
    ),
    (
        "icons/vibex/square-terminal.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/square-terminal.svg"
        )),
    ),
    (
        "icons/vibex/chevrons-down-up.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/chevrons-down-up.svg"
        )),
    ),
    (
        "icons/vibex/columns-2.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/columns-2.svg"
        )),
    ),
    (
        "icons/vibex/text-wrap.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/text-wrap.svg"
        )),
    ),
    (
        "icons/vibex/files.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/files.svg"
        )),
    ),
    // The sidebar project-logo picker and the file/folder row actions ask for
    // these; they shipped as files without being registered, so the surfaces
    // that use them drew nothing at all.
    (
        "icons/vibex/folder.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/folder.svg"
        )),
    ),
    (
        "icons/vibex/box.svg",
        include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/icons/box.svg")),
    ),
    (
        "icons/vibex/globe.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/globe.svg"
        )),
    ),
    (
        "icons/vibex/server.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/server.svg"
        )),
    ),
    (
        "icons/vibex/laptop.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/laptop.svg"
        )),
    ),
    (
        "icons/vibex/os-windows.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/os-windows.svg"
        )),
    ),
    (
        "icons/vibex/terminal.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/terminal.svg"
        )),
    ),
    (
        "icons/vibex/sidebar-left.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/sidebar-left.svg"
        )),
    ),
    (
        "icons/vibex/sidebar-right.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/sidebar-right.svg"
        )),
    ),
    (
        "icons/vibex/cpu.svg",
        include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/icons/cpu.svg")),
    ),
    (
        "icons/vibex/layers.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/layers.svg"
        )),
    ),
    (
        "icons/vibex/rocket.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/rocket.svg"
        )),
    ),
    (
        "icons/vibex/wrench.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/wrench.svg"
        )),
    ),
    (
        "icons/vibex/gift.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/gift.svg"
        )),
    ),
    (
        "icons/vibex/package.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/package.svg"
        )),
    ),
    (
        "icons/vibex/palette.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/palette.svg"
        )),
    ),
    (
        "icons/vibex/gauge.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/gauge.svg"
        )),
    ),
    (
        "icons/vibex/workflow.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/workflow.svg"
        )),
    ),
    (
        "icons/vibex/briefcase.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/briefcase.svg"
        )),
    ),
    (
        "icons/vibex/braces.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/braces.svg"
        )),
    ),
    (
        "icons/vibex/chart-column.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/chart-column.svg"
        )),
    ),
    (
        "icons/vibex/scissors.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/scissors.svg"
        )),
    ),
    (
        "icons/vibex/circle-outline.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/circle-outline.svg"
        )),
    ),
    (
        "icons/vibex/mosaic.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/mosaic.svg"
        )),
    ),
    (
        "icons/vibex/rectangle-outline.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/rectangle-outline.svg"
        )),
    ),
    (
        "icons/vibex/file-text.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/file-text.svg"
        )),
    ),
    (
        "icons/vibex/file-plus.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/file-plus.svg"
        )),
    ),
    (
        "icons/vibex/folder-plus.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/folder-plus.svg"
        )),
    ),
    (
        "icons/vibex/pencil.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/pencil.svg"
        )),
    ),
    (
        "icons/vibex/audio-lines.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/audio-lines.svg"
        )),
    ),
    (
        "icons/vibex/clipboard-paste.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/clipboard-paste.svg"
        )),
    ),
    (
        "icons/vibex/coffee.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/coffee.svg"
        )),
    ),
    (
        "icons/vibex/file-cog.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/file-cog.svg"
        )),
    ),
    (
        "icons/vibex/file-key.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/file-key.svg"
        )),
    ),
    (
        "icons/vibex/file-lock.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/file-lock.svg"
        )),
    ),
    (
        "icons/vibex/file-spreadsheet.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/file-spreadsheet.svg"
        )),
    ),
    (
        "icons/vibex/file-symlink.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/file-symlink.svg"
        )),
    ),
    (
        "icons/vibex/file-type.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/file-type.svg"
        )),
    ),
    (
        "icons/vibex/file-video-camera.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/file-video-camera.svg"
        )),
    ),
    // The Composer's attach control. It is Lucide's `paperclip` (ISC, the same
    // set `gpui-kit-assets` bundles): the kit names its icons from a curated
    // default list, and that list has no paperclip, so the component's
    // `IconName` cannot reach one. A `+` stood in for it and read as "add a
    // row to the composer" rather than "attach a file to this message".
    (
        "icons/vibex/paperclip.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/paperclip.svg"
        )),
    ),
    // The Provider section's filter-and-sort button draws this glyph. It lives
    // outside the gpui-kit default bundle, so naming it there resolved to an
    // unregistered path and the button drew an empty frame.
    // The Composer's prompt rephraser. It is Lucide's `wand-sparkles` (ISC, the
    // same set `gpui-kit-assets` bundles), which the kit's curated list lacks.
    (
        "icons/vibex/wand-sparkles.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/wand-sparkles.svg"
        )),
    ),
    (
        "icons/vibex/funnel.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/funnel.svg"
        )),
    ),
    // The IM channel entry's chat bubble. It is Lucide's `message-circle` (ISC,
    // the same set `gpui-kit-assets` bundles) because the component asset source
    // embeds only a curated subset and this row needed one outside it. Replace
    // the file with any other 24px outline glyph — Iconify's `ci:chat-circle`,
    // say — to change the row without touching this table.
    (
        "icons/vibex/chat-circle.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/chat-circle.svg"
        )),
    ),
    // Settings navigation icons outside the gpui-kit-assets default subset.
    // Lucide `keyboard` and `archive` (ISC), matching the bundled icon set.
    (
        "icons/vibex/keyboard.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/keyboard.svg"
        )),
    ),
    (
        "icons/vibex/archive.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/archive.svg"
        )),
    ),
    // Iconify `andrsrxn:key-tab` hint shown at the end of a predicted composer prompt.
    (
        "icons/vibex/key-tab.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/key-tab.svg"
        )),
    ),
    // Iconify `keyline-icons:message-lines-fill` and `keyline-icons:bot-circle-fill`
    // marks shown on the left sidebar's `Projects | Bots` segmented tab switcher.
    (
        "icons/vibex/message-lines-fill.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/message-lines-fill.svg"
        )),
    ),
    (
        "icons/vibex/bot-circle-fill.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/bot-circle-fill.svg"
        )),
    ),
    // Iconify `octicon:device-desktop-24` mark shown on the title bar's runtime
    // manager trigger button.
    (
        "icons/vibex/device-desktop.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/device-desktop.svg"
        )),
    ),
    // Iconify `codicon:extensions` mark for Config Center surfaces.
    (
        "icons/vibex/extensions.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/extensions.svg"
        )),
    ),
    // Iconify `mdi:speedometer` mark for Usage Statistics surfaces.
    (
        "icons/vibex/speedometer.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/speedometer.svg"
        )),
    ),
    // Pop-out and dock-back icons for standalone floating session windows.
    (
        "icons/vibex/popout-window.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/popout-window.svg"
        )),
    ),
    (
        "icons/vibex/dock-back.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/dock-back.svg"
        )),
    ),
];

macro_rules! bundled_icon_asset {
    ($path:literal) => {
        (
            concat!("icons/vibex/", $path),
            include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/icons/", $path)),
        )
    };
}

static PROJECT_LOGO_ASSETS: &[(&str, &[u8])] = &[
    bundled_icon_asset!("folder.svg"),
    bundled_icon_asset!("briefcase.svg"),
    bundled_icon_asset!("box.svg"),
    bundled_icon_asset!("globe.svg"),
    bundled_icon_asset!("server.svg"),
    bundled_icon_asset!("cpu.svg"),
    bundled_icon_asset!("layers.svg"),
    bundled_icon_asset!("braces.svg"),
    bundled_icon_asset!("rocket.svg"),
    bundled_icon_asset!("wrench.svg"),
    bundled_icon_asset!("gift.svg"),
    bundled_icon_asset!("chart-column.svg"),
    bundled_icon_asset!("palette.svg"),
    bundled_icon_asset!("gauge.svg"),
    bundled_icon_asset!("workflow.svg"),
    bundled_icon_asset!("package.svg"),
];

static FILE_INTEGRATION_ASSETS: &[(&str, &[u8])] = &[
    bundled_icon_asset!("audio-lines.svg"),
    bundled_icon_asset!("clipboard-paste.svg"),
    bundled_icon_asset!("coffee.svg"),
    bundled_icon_asset!("file-cog.svg"),
    bundled_icon_asset!("file-key.svg"),
    bundled_icon_asset!("file-lock.svg"),
    bundled_icon_asset!("file-plus.svg"),
    bundled_icon_asset!("file-symlink.svg"),
    bundled_icon_asset!("file-spreadsheet.svg"),
    bundled_icon_asset!("file-text.svg"),
    bundled_icon_asset!("file-type-excel.svg"),
    bundled_icon_asset!("file-type-powerpoint.svg"),
    bundled_icon_asset!("file-type-word.svg"),
    bundled_icon_asset!("file-type.svg"),
    bundled_icon_asset!("file-video-camera.svg"),
    bundled_icon_asset!("rectangle-outline.svg"),
    bundled_icon_asset!("circle-outline.svg"),
    bundled_icon_asset!("mosaic.svg"),
    bundled_icon_asset!("folder-plus.svg"),
    bundled_icon_asset!("scissors.svg"),
    bundled_icon_asset!("open-tools/clion.svg"),
    bundled_icon_asset!("open-tools/cursor.svg"),
    bundled_icon_asset!("open-tools/goland.svg"),
    bundled_icon_asset!("open-tools/intellij-idea.svg"),
    bundled_icon_asset!("open-tools/jetbrains.svg"),
    bundled_icon_asset!("open-tools/phpstorm.svg"),
    bundled_icon_asset!("open-tools/pycharm.svg"),
    bundled_icon_asset!("open-tools/rider.svg"),
    bundled_icon_asset!("open-tools/sublime-text.svg"),
    bundled_icon_asset!("open-tools/visual-studio-code.svg"),
    bundled_icon_asset!("open-tools/webstorm.svg"),
    bundled_icon_asset!("open-tools/windsurf.svg"),
    bundled_icon_asset!("open-tools/xcode.svg"),
    bundled_icon_asset!("open-tools/zed.svg"),
];

static AGENT_BRAND_ASSETS: &[(&str, &[u8])] = &[
    bundled_icon_asset!("agents/aider.svg"),
    bundled_icon_asset!("agents/amp-acp.svg"),
    bundled_icon_asset!("agents/antigravity.svg"),
    bundled_icon_asset!("agents/auggie.svg"),
    bundled_icon_asset!("agents/autodev.svg"),
    bundled_icon_asset!("agents/autohand.svg"),
    bundled_icon_asset!("agents/blackbox.svg"),
    bundled_icon_asset!("agents/bob.svg"),
    bundled_icon_asset!("agents/cagent.svg"),
    bundled_icon_asset!("agents/cline.svg"),
    bundled_icon_asset!("agents/codebuddy-code.svg"),
    bundled_icon_asset!("agents/codewhale.svg"),
    bundled_icon_asset!("agents/command-code.svg"),
    bundled_icon_asset!("agents/cortex-code.svg"),
    bundled_icon_asset!("agents/corust-agent.svg"),
    bundled_icon_asset!("agents/crow-cli.svg"),
    bundled_icon_asset!("agents/crush.svg"),
    bundled_icon_asset!("agents/cursor.svg"),
    bundled_icon_asset!("agents/deepagents.svg"),
    bundled_icon_asset!("agents/deepseek-harness.svg"),
    bundled_icon_asset!("agents/devin.svg"),
    bundled_icon_asset!("agents/dimcode.svg"),
    bundled_icon_asset!("agents/dirac.svg"),
    bundled_icon_asset!("agents/factory-droid.svg"),
    bundled_icon_asset!("agents/fast-agent.svg"),
    bundled_icon_asset!("agents/gitlab-duo.svg"),
    bundled_icon_asset!("agents/glm-acp-agent.svg"),
    bundled_icon_asset!("agents/goose.svg"),
    bundled_icon_asset!("agents/grok.svg"),
    bundled_icon_asset!("agents/harn.svg"),
    bundled_icon_asset!("agents/hermes.svg"),
    bundled_icon_asset!("agents/jcode.svg"),
    bundled_icon_asset!("agents/junie.svg"),
    bundled_icon_asset!("agents/kilo.svg"),
    bundled_icon_asset!("agents/kimchi.svg"),
    bundled_icon_asset!("agents/kimi.svg"),
    bundled_icon_asset!("agents/kiro.svg"),
    bundled_icon_asset!("agents/minimax-code.svg"),
    bundled_icon_asset!("agents/minion-code.svg"),
    bundled_icon_asset!("agents/mistral-vibe.svg"),
    bundled_icon_asset!("agents/muse-code.svg"),
    bundled_icon_asset!("agents/nova.svg"),
    bundled_icon_asset!("agents/omp.svg"),
    bundled_icon_asset!("agents/openclaw.svg"),
    bundled_icon_asset!("agents/openhands.svg"),
    bundled_icon_asset!("agents/pi.svg"),
    bundled_icon_asset!("agents/poolside.svg"),
    bundled_icon_asset!("agents/qoder.svg"),
    bundled_icon_asset!("agents/sigit.svg"),
    bundled_icon_asset!("agents/stakpak.svg"),
    bundled_icon_asset!("agents/trae.svg"),
    bundled_icon_asset!("agents/vtcode.svg"),
];

// OpenRouter model provider marks are derived from the copied provider/model slug.
// A keyword is the slug prefix before the first '-', '_', or whitespace;
// dots remain part of a keyword (for example, `qwen3.5`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ModelBrandRule {
    keyword: &'static str,
    asset: BrandAsset,
}

const OPENROUTER_PROVIDER_BRANDS: &[(&str, BrandAsset)] = &[
    (
        "aion-labs",
        colored_model_asset("icons/vibex/model-providers/aion-labs.svg"),
    ),
    (
        "alibaba",
        colored_model_asset("icons/vibex/model-providers/alibaba.svg"),
    ),
    (
        "amazon",
        colored_model_asset("icons/vibex/model-providers/amazon.svg"),
    ),
    (
        "anthracite-org",
        colored_model_asset("icons/vibex/model-providers/anthracite-org.svg"),
    ),
    (
        "anthropic",
        colored_model_asset("icons/vibex/model-providers/anthropic.svg"),
    ),
    (
        "arcee-ai",
        colored_model_asset("icons/vibex/model-providers/arcee-ai.svg"),
    ),
    (
        "baai",
        themed_model_asset("icons/vibex/model-providers/baai.svg"),
    ),
    (
        "baidu",
        colored_model_asset("icons/vibex/model-providers/baidu.svg"),
    ),
    (
        "black-forest-labs",
        colored_model_asset("icons/vibex/model-providers/black-forest-labs.svg"),
    ),
    (
        "bytedance",
        colored_model_asset("icons/vibex/model-providers/bytedance.svg"),
    ),
    (
        "bytedance-seed",
        colored_model_asset("icons/vibex/model-providers/bytedance-seed.svg"),
    ),
    (
        "canopylabs",
        colored_model_asset("icons/vibex/model-providers/canopylabs.svg"),
    ),
    (
        "cognitivecomputations",
        colored_model_asset("icons/vibex/model-providers/cognitivecomputations.svg"),
    ),
    (
        "cohere",
        colored_model_asset("icons/vibex/model-providers/cohere.svg"),
    ),
    (
        "deepgram",
        themed_model_asset("icons/vibex/model-providers/deepgram.svg"),
    ),
    (
        "deepseek",
        colored_model_asset("icons/vibex/model-providers/deepseek.svg"),
    ),
    (
        "deepseek-ai",
        colored_model_asset("icons/vibex/model-providers/deepseek.svg"),
    ),
    (
        "dots-studio",
        colored_model_asset("icons/vibex/model-providers/dots-studio.svg"),
    ),
    (
        "fish-audio",
        colored_model_asset("icons/vibex/model-providers/fish-audio.svg"),
    ),
    (
        "google",
        colored_model_asset("icons/vibex/model-providers/google.svg"),
    ),
    (
        "gryphe",
        colored_model_asset("icons/vibex/model-providers/gryphe.svg"),
    ),
    (
        "hexgrad",
        colored_model_asset("icons/vibex/model-providers/hexgrad.svg"),
    ),
    (
        "heygen",
        colored_model_asset("icons/vibex/model-providers/heygen.svg"),
    ),
    (
        "ibm-granite",
        themed_model_asset("icons/vibex/model-providers/ibm-granite.svg"),
    ),
    (
        "inception",
        themed_model_asset("icons/vibex/model-providers/inception.svg"),
    ),
    (
        "inclusionai",
        colored_model_asset("icons/vibex/model-providers/inclusionai.svg"),
    ),
    (
        "intfloat",
        colored_model_asset("icons/vibex/model-providers/intfloat.svg"),
    ),
    (
        "krea",
        colored_model_asset("icons/vibex/model-providers/krea.svg"),
    ),
    (
        "kwaipilot",
        colored_model_asset("icons/vibex/model-providers/kwaipilot.svg"),
    ),
    (
        "kwaivgi",
        colored_model_asset("icons/vibex/model-providers/kwaivgi.svg"),
    ),
    (
        "liquid",
        themed_model_asset("icons/vibex/model-providers/liquid.svg"),
    ),
    (
        "mancer",
        colored_model_asset("icons/vibex/model-providers/mancer.svg"),
    ),
    (
        "meituan",
        colored_model_asset("icons/vibex/model-providers/meituan.svg"),
    ),
    (
        "meta",
        colored_model_asset("icons/vibex/model-providers/meta.svg"),
    ),
    (
        "meta-llama",
        colored_model_asset("icons/vibex/model-providers/meta-llama.svg"),
    ),
    (
        "microsoft",
        colored_model_asset("icons/vibex/model-providers/microsoft.svg"),
    ),
    (
        "minimax",
        colored_model_asset("icons/vibex/model-providers/minimax.svg"),
    ),
    (
        "mistralai",
        colored_model_asset("icons/vibex/model-providers/mistral.svg"),
    ),
    (
        "moonshotai",
        themed_model_asset("icons/vibex/model-providers/kimi.svg"),
    ),
    (
        "morph",
        colored_model_asset("icons/vibex/model-providers/morph.svg"),
    ),
    (
        "nex-agi",
        themed_model_asset("icons/vibex/model-providers/nex-agi.svg"),
    ),
    (
        "nousresearch",
        themed_model_asset("icons/vibex/agents/hermes.svg"),
    ),
    (
        "nvidia",
        colored_model_asset("icons/vibex/model-providers/nvidia.svg"),
    ),
    (
        "openai",
        themed_model_asset("icons/vibex/model-providers/openai.svg"),
    ),
    (
        "openrouter",
        colored_model_asset("icons/vibex/model-providers/openrouter.svg"),
    ),
    (
        "perceptron",
        colored_model_asset("icons/vibex/model-providers/perceptron.svg"),
    ),
    (
        "perplexity",
        colored_model_asset("icons/vibex/model-providers/perplexity.svg"),
    ),
    (
        "poolside",
        themed_model_asset("icons/vibex/agents/poolside.svg"),
    ),
    (
        "qwen",
        colored_model_asset("icons/vibex/model-providers/qwen.svg"),
    ),
    (
        "recraft",
        themed_model_asset("icons/vibex/model-providers/recraft.svg"),
    ),
    (
        "rekaai",
        colored_model_asset("icons/vibex/model-providers/rekaai.svg"),
    ),
    (
        "relace",
        colored_model_asset("icons/vibex/model-providers/relace.svg"),
    ),
    (
        "runway",
        colored_model_asset("icons/vibex/model-providers/runway.svg"),
    ),
    (
        "sakana",
        colored_model_asset("icons/vibex/model-providers/sakana.svg"),
    ),
    (
        "sao10k",
        colored_model_asset("icons/vibex/model-providers/sao10k.svg"),
    ),
    (
        "sentence-transformers",
        colored_model_asset("icons/vibex/model-providers/sentence-transformers.svg"),
    ),
    (
        "sesame",
        colored_model_asset("icons/vibex/model-providers/sesame.svg"),
    ),
    (
        "sourceful",
        colored_model_asset("icons/vibex/model-providers/sourceful.svg"),
    ),
    (
        "stepfun",
        colored_model_asset("icons/vibex/model-providers/stepfun.svg"),
    ),
    (
        "tencent",
        colored_model_asset("icons/vibex/model-providers/tencent.svg"),
    ),
    (
        "thedrummer",
        colored_model_asset("icons/vibex/model-providers/thedrummer.svg"),
    ),
    (
        "thenlper",
        colored_model_asset("icons/vibex/model-providers/thenlper.svg"),
    ),
    (
        "thinkingmachines",
        colored_model_asset("icons/vibex/model-providers/thinkingmachines.svg"),
    ),
    (
        "undi95",
        colored_model_asset("icons/vibex/model-providers/undi95.svg"),
    ),
    (
        "upstage",
        colored_model_asset("icons/vibex/model-providers/upstage.svg"),
    ),
    (
        "voyageai",
        colored_model_asset("icons/vibex/model-providers/voyageai.svg"),
    ),
    (
        "writer",
        themed_model_asset("icons/vibex/model-providers/writer.svg"),
    ),
    (
        "x-ai",
        themed_model_asset("icons/vibex/model-providers/xai.svg"),
    ),
    (
        "xiaomi",
        colored_model_asset("icons/vibex/model-providers/xiaomi.svg"),
    ),
    (
        "z-ai",
        themed_model_asset("icons/vibex/model-providers/zhipu.svg"),
    ),
    (
        "groq",
        themed_model_asset("icons/vibex/model-providers/groq.svg"),
    ),
    (
        "nebius",
        themed_model_asset("icons/vibex/model-providers/nebius.svg"),
    ),
    (
        "sambanova",
        themed_model_asset("icons/vibex/model-providers/sambanova.svg"),
    ),
    (
        "novita",
        colored_model_asset("icons/vibex/model-providers/novita.svg"),
    ),
    (
        "deepinfra",
        colored_model_asset("icons/vibex/model-providers/deepinfra.svg"),
    ),
    (
        "hyperbolic",
        colored_model_asset("icons/vibex/model-providers/hyperbolic.svg"),
    ),
    (
        "cerebras",
        colored_model_asset("icons/vibex/model-providers/cerebras.svg"),
    ),
    (
        "ai21",
        colored_model_asset("icons/vibex/model-providers/ai21.svg"),
    ),
    (
        "baichuan",
        themed_model_asset("icons/vibex/model-providers/baichuan.svg"),
    ),
    (
        "yi",
        colored_model_asset("icons/vibex/model-providers/yi.svg"),
    ),
    (
        "iflytek",
        colored_model_asset("icons/vibex/model-providers/iflytek.svg"),
    ),
    (
        "modelscope",
        colored_model_asset("icons/vibex/model-providers/modelscope.svg"),
    ),
    (
        "volcengine",
        colored_model_asset("icons/vibex/model-providers/volcengine.svg"),
    ),
    (
        "aihubmix",
        colored_model_asset("icons/vibex/model-providers/aihubmix.svg"),
    ),
    (
        "vercel",
        themed_model_asset("icons/vibex/model-providers/vercel.svg"),
    ),
    (
        "moonshot-ai",
        themed_model_asset("icons/vibex/model-providers/kimi.svg"),
    ),
    (
        "moonshotai-cn",
        themed_model_asset("icons/vibex/model-providers/kimi.svg"),
    ),
    (
        "z-ai",
        themed_model_asset("icons/vibex/model-providers/zhipu.svg"),
    ),
    (
        "zai",
        themed_model_asset("icons/vibex/model-providers/zhipu.svg"),
    ),
    (
        "zhipuai",
        themed_model_asset("icons/vibex/model-providers/zhipu.svg"),
    ),
    (
        "xai",
        themed_model_asset("icons/vibex/model-providers/xai.svg"),
    ),
    (
        "x-ai",
        themed_model_asset("icons/vibex/model-providers/xai.svg"),
    ),
    (
        "mistral",
        colored_model_asset("icons/vibex/model-providers/mistral.svg"),
    ),
    (
        "mistralai",
        colored_model_asset("icons/vibex/model-providers/mistral.svg"),
    ),
    (
        "moonshotai-cn",
        themed_model_asset("icons/vibex/model-providers/kimi.svg"),
    ),
    (
        "kimi-code-plan-cn",
        themed_model_asset("icons/vibex/model-providers/kimi.svg"),
    ),
    (
        "kimi-code-plan-global",
        themed_model_asset("icons/vibex/model-providers/kimi.svg"),
    ),
    (
        "zhipuai-coding-plan",
        themed_model_asset("icons/vibex/model-providers/zhipu.svg"),
    ),
    (
        "minimax-cn",
        colored_model_asset("icons/vibex/model-providers/minimax.svg"),
    ),
    (
        "minimax-coding-plan",
        colored_model_asset("icons/vibex/model-providers/minimax.svg"),
    ),
    (
        "minimax-cn-coding-plan",
        colored_model_asset("icons/vibex/model-providers/minimax.svg"),
    ),
    (
        "stepfun-ai",
        colored_model_asset("icons/vibex/model-providers/stepfun.svg"),
    ),
    (
        "stepfun-ai-step-plan",
        colored_model_asset("icons/vibex/model-providers/stepfun.svg"),
    ),
    (
        "stepfun-step-plan",
        colored_model_asset("icons/vibex/model-providers/stepfun.svg"),
    ),
    (
        "xiaomi-token-plan-cn",
        colored_model_asset("icons/vibex/model-providers/xiaomi.svg"),
    ),
    (
        "xiaomi-token-plan-ams",
        colored_model_asset("icons/vibex/model-providers/xiaomi.svg"),
    ),
    (
        "xiaomi-token-plan-sgp",
        colored_model_asset("icons/vibex/model-providers/xiaomi.svg"),
    ),
    (
        "tencent-tokenhub",
        colored_model_asset("icons/vibex/model-providers/tencent.svg"),
    ),
    (
        "tencent-token-plan",
        colored_model_asset("icons/vibex/model-providers/tencent.svg"),
    ),
    (
        "tencent-coding-plan",
        colored_model_asset("icons/vibex/model-providers/tencent.svg"),
    ),
    (
        "volcengine-coding-plan",
        colored_model_asset("icons/vibex/model-providers/bytedance.svg"),
    ),
    (
        "alibaba-coding-plan-cn",
        colored_model_asset("icons/vibex/model-providers/alibaba.svg"),
    ),
    (
        "siliconflow-cn",
        colored_model_asset("icons/vibex/model-providers/siliconflow.svg"),
    ),
    (
        "siliconflow",
        colored_model_asset("icons/vibex/model-providers/siliconflow.svg"),
    ),
    (
        "togetherai",
        colored_model_asset("icons/vibex/model-providers/together.svg"),
    ),
    (
        "fireworks-ai",
        colored_model_asset("icons/vibex/model-providers/fireworks.svg"),
    ),
    (
        "github",
        themed_model_asset("icons/vibex/model-providers/github.svg"),
    ),
    (
        "opencode",
        themed_model_asset("icons/vibex/model-providers/opencode.svg"),
    ),
    (
        "opencode-go",
        themed_model_asset("icons/vibex/model-providers/opencode.svg"),
    ),
    (
        "opencode-zen",
        themed_model_asset("icons/vibex/model-providers/opencode.svg"),
    ),
    (
        "clinepass",
        themed_model_asset("icons/vibex/model-providers/cline.svg"),
    ),
    (
        "commandcode",
        themed_model_asset("icons/vibex/model-providers/commandcode.svg"),
    ),
    (
        "novita-ai",
        colored_model_asset("icons/vibex/model-providers/novita.svg"),
    ),
    (
        "reka",
        colored_model_asset("icons/vibex/model-providers/rekaai.svg"),
    ),
    (
        "anyrouter",
        themed_model_asset("icons/vibex/model-providers/anyrouter.svg"),
    ),
    (
        "opendesign",
        themed_model_asset("icons/vibex/model-providers/opendesign.svg"),
    ),
    (
        "open-design",
        themed_model_asset("icons/vibex/model-providers/opendesign.svg"),
    ),
    (
        "ollama",
        themed_model_asset("icons/vibex/model-providers/ollama.svg"),
    ),
    (
        "lmstudio",
        themed_model_asset("icons/vibex/model-providers/lmstudio.svg"),
    ),
    (
        "lm-studio",
        themed_model_asset("icons/vibex/model-providers/lmstudio.svg"),
    ),
    (
        "magpie",
        themed_model_asset("icons/vibex/model-providers/magpie.svg"),
    ),
];

// Longer prefixes handle model names whose first keyword is shared by providers.
const OPENROUTER_MODEL_BRAND_PREFIXES: &[(&str, BrandAsset)] = &[
    (
        "microsoft/mai",
        colored_model_asset("icons/vibex/model-providers/mai.svg"),
    ),
    (
        "deepgram/flux",
        themed_model_asset("icons/vibex/model-providers/deepgram.svg"),
    ),
    (
        "deepgram/nova",
        themed_model_asset("icons/vibex/model-providers/deepgram.svg"),
    ),
    (
        "cohere/rerank",
        colored_model_asset("icons/vibex/model-providers/cohere.svg"),
    ),
    (
        "voyageai/rerank",
        colored_model_asset("icons/vibex/model-providers/voyageai.svg"),
    ),
    (
        "nvidia/llama",
        colored_model_asset("icons/vibex/model-providers/nvidia.svg"),
    ),
    (
        "meta-llama/llama",
        colored_model_asset("icons/vibex/model-providers/meta-llama.svg"),
    ),
    (
        "flux-tts",
        themed_model_asset("icons/vibex/model-providers/deepgram.svg"),
    ),
    (
        "nova-3",
        themed_model_asset("icons/vibex/model-providers/deepgram.svg"),
    ),
    (
        "rerank-4",
        colored_model_asset("icons/vibex/model-providers/cohere.svg"),
    ),
    (
        "rerank-v3.5",
        colored_model_asset("icons/vibex/model-providers/cohere.svg"),
    ),
    (
        "llama-nemotron",
        colored_model_asset("icons/vibex/model-providers/nvidia.svg"),
    ),
];

const OPENROUTER_MODEL_BRANDS: &[ModelBrandRule] = &[
    ModelBrandRule {
        keyword: "mai",
        asset: colored_model_asset("icons/vibex/model-providers/mai.svg"),
    },
    ModelBrandRule {
        keyword: "multilingual",
        asset: colored_model_asset("icons/vibex/model-providers/intfloat.svg"),
    },
    ModelBrandRule {
        keyword: "bodybuilder",
        asset: colored_model_asset("icons/vibex/model-providers/openrouter.svg"),
    },
    ModelBrandRule {
        keyword: "happyhorse",
        asset: colored_model_asset("icons/vibex/model-providers/alibaba.svg"),
    },
    ModelBrandRule {
        keyword: "paraphrase",
        asset: colored_model_asset("icons/vibex/model-providers/sentence-transformers.svg"),
    },
    ModelBrandRule {
        keyword: "perceptron",
        asset: colored_model_asset("icons/vibex/model-providers/perceptron.svg"),
    },
    ModelBrandRule {
        keyword: "transcribe",
        asset: colored_model_asset("icons/vibex/model-providers/fish-audio.svg"),
    },
    ModelBrandRule {
        keyword: "unslopnemo",
        asset: colored_model_asset("icons/vibex/model-providers/thedrummer.svg"),
    },
    ModelBrandRule {
        keyword: "codestral",
        asset: colored_model_asset("icons/vibex/agents/mistral-vibe.svg"),
    },
    ModelBrandRule {
        keyword: "ministral",
        asset: colored_model_asset("icons/vibex/agents/mistral-vibe.svg"),
    },
    ModelBrandRule {
        keyword: "riverflow",
        asset: colored_model_asset("icons/vibex/model-providers/sourceful.svg"),
    },
    ModelBrandRule {
        keyword: "deepseek",
        asset: colored_model_asset("icons/vibex/agents/deepseek-harness.svg"),
    },
    ModelBrandRule {
        keyword: "devstral",
        asset: colored_model_asset("icons/vibex/agents/mistral-vibe.svg"),
    },
    ModelBrandRule {
        keyword: "mythomax",
        asset: colored_model_asset("icons/vibex/model-providers/gryphe.svg"),
    },
    ModelBrandRule {
        keyword: "nemotron",
        asset: colored_model_asset("icons/vibex/model-providers/nvidia.svg"),
    },
    ModelBrandRule {
        keyword: "parakeet",
        asset: colored_model_asset("icons/vibex/model-providers/nvidia.svg"),
    },
    ModelBrandRule {
        keyword: "seedance",
        asset: colored_model_asset("icons/vibex/model-providers/bytedance.svg"),
    },
    ModelBrandRule {
        keyword: "seedream",
        asset: colored_model_asset("icons/vibex/model-providers/bytedance-seed.svg"),
    },
    ModelBrandRule {
        keyword: "wizardlm",
        asset: colored_model_asset("icons/vibex/model-providers/microsoft.svg"),
    },
    ModelBrandRule {
        keyword: "command",
        asset: colored_model_asset("icons/vibex/model-providers/cohere.svg"),
    },
    ModelBrandRule {
        keyword: "cydonia",
        asset: colored_model_asset("icons/vibex/model-providers/thedrummer.svg"),
    },
    ModelBrandRule {
        keyword: "dolphin",
        asset: colored_model_asset("icons/vibex/model-providers/cognitivecomputations.svg"),
    },
    ModelBrandRule {
        keyword: "granite",
        asset: themed_model_asset("icons/vibex/model-providers/ibm-granite.svg"),
    },
    ModelBrandRule {
        keyword: "hunyuan",
        asset: colored_model_asset("icons/vibex/model-providers/tencent.svg"),
    },
    ModelBrandRule {
        keyword: "inkling",
        asset: colored_model_asset("icons/vibex/model-providers/thinkingmachines.svg"),
    },
    ModelBrandRule {
        keyword: "longcat",
        asset: colored_model_asset("icons/vibex/model-providers/meituan.svg"),
    },
    ModelBrandRule {
        keyword: "mercury",
        asset: themed_model_asset("icons/vibex/model-providers/inception.svg"),
    },
    ModelBrandRule {
        keyword: "minimax",
        asset: colored_model_asset("icons/vibex/model-providers/minimax.svg"),
    },
    ModelBrandRule {
        keyword: "mistral",
        asset: colored_model_asset("icons/vibex/agents/mistral-vibe.svg"),
    },
    ModelBrandRule {
        keyword: "mixtral",
        asset: colored_model_asset("icons/vibex/agents/mistral-vibe.svg"),
    },
    ModelBrandRule {
        keyword: "orpheus",
        asset: colored_model_asset("icons/vibex/model-providers/canopylabs.svg"),
    },
    ModelBrandRule {
        keyword: "palmyra",
        asset: colored_model_asset("icons/vibex/model-providers/writer.svg"),
    },
    ModelBrandRule {
        keyword: "qwen2.5",
        asset: colored_model_asset("icons/vibex/qwen.svg"),
    },
    ModelBrandRule {
        keyword: "qwen3.5",
        asset: colored_model_asset("icons/vibex/qwen.svg"),
    },
    ModelBrandRule {
        keyword: "qwen3.6",
        asset: colored_model_asset("icons/vibex/qwen.svg"),
    },
    ModelBrandRule {
        keyword: "qwen3.7",
        asset: colored_model_asset("icons/vibex/qwen.svg"),
    },
    ModelBrandRule {
        keyword: "qwen3.8",
        asset: colored_model_asset("icons/vibex/qwen.svg"),
    },
    ModelBrandRule {
        keyword: "recraft",
        asset: themed_model_asset("icons/vibex/model-providers/recraft.svg"),
    },
    ModelBrandRule {
        keyword: "skyfall",
        asset: colored_model_asset("icons/vibex/model-providers/thedrummer.svg"),
    },
    ModelBrandRule {
        keyword: "trinity",
        asset: colored_model_asset("icons/vibex/model-providers/arcee-ai.svg"),
    },
    ModelBrandRule {
        keyword: "voxtral",
        asset: colored_model_asset("icons/vibex/agents/mistral-vibe.svg"),
    },
    ModelBrandRule {
        keyword: "whisper",
        asset: themed_model_asset("icons/vibex/openai.svg"),
    },
    ModelBrandRule {
        keyword: "avatar",
        asset: colored_model_asset("icons/vibex/model-providers/heygen.svg"),
    },
    ModelBrandRule {
        keyword: "claude",
        asset: colored_model_asset("icons/vibex/claude.svg"),
    },
    ModelBrandRule {
        keyword: "flux.2",
        asset: colored_model_asset("icons/vibex/model-providers/black-forest-labs.svg"),
    },
    ModelBrandRule {
        keyword: "fusion",
        asset: colored_model_asset("icons/vibex/model-providers/openrouter.svg"),
    },
    ModelBrandRule {
        keyword: "gemini",
        asset: colored_model_asset("icons/vibex/gemini.svg"),
    },
    ModelBrandRule {
        keyword: "hailuo",
        asset: colored_model_asset("icons/vibex/model-providers/minimax.svg"),
    },
    ModelBrandRule {
        keyword: "hermes",
        asset: themed_model_asset("icons/vibex/agents/hermes.svg"),
    },
    ModelBrandRule {
        keyword: "kokoro",
        asset: colored_model_asset("icons/vibex/model-providers/hexgrad.svg"),
    },
    ModelBrandRule {
        keyword: "laguna",
        asset: themed_model_asset("icons/vibex/agents/poolside.svg"),
    },
    ModelBrandRule {
        keyword: "magnum",
        asset: colored_model_asset("icons/vibex/model-providers/anthracite-org.svg"),
    },
    ModelBrandRule {
        keyword: "pareto",
        asset: colored_model_asset("icons/vibex/model-providers/openrouter.svg"),
    },
    ModelBrandRule {
        keyword: "relace",
        asset: colored_model_asset("icons/vibex/model-providers/relace.svg"),
    },
    ModelBrandRule {
        keyword: "rerank",
        asset: colored_model_asset("icons/vibex/model-providers/voyageai.svg"),
    },
    ModelBrandRule {
        keyword: "sakana",
        asset: colored_model_asset("icons/vibex/model-providers/sakana.svg"),
    },
    ModelBrandRule {
        keyword: "speech",
        asset: colored_model_asset("icons/vibex/model-providers/minimax.svg"),
    },
    ModelBrandRule {
        keyword: "voyage",
        asset: colored_model_asset("icons/vibex/model-providers/voyageai.svg"),
    },
    ModelBrandRule {
        keyword: "weaver",
        asset: colored_model_asset("icons/vibex/model-providers/mancer.svg"),
    },
    ModelBrandRule {
        keyword: "aleph",
        asset: colored_model_asset("icons/vibex/model-providers/runway.svg"),
    },
    ModelBrandRule {
        keyword: "chirp",
        asset: colored_model_asset("icons/vibex/gemini.svg"),
    },
    ModelBrandRule {
        keyword: "ernie",
        asset: colored_model_asset("icons/vibex/model-providers/baidu.svg"),
    },
    ModelBrandRule {
        keyword: "gemma",
        asset: colored_model_asset("icons/vibex/gemini.svg"),
    },
    ModelBrandRule {
        keyword: "kling",
        asset: colored_model_asset("icons/vibex/model-providers/kwaivgi.svg"),
    },
    ModelBrandRule {
        keyword: "llama",
        asset: colored_model_asset("icons/vibex/model-providers/meta-llama.svg"),
    },
    ModelBrandRule {
        keyword: "lyria",
        asset: colored_model_asset("icons/vibex/gemini.svg"),
    },
    ModelBrandRule {
        keyword: "morph",
        asset: colored_model_asset("icons/vibex/model-providers/morph.svg"),
    },
    ModelBrandRule {
        keyword: "multi",
        asset: colored_model_asset("icons/vibex/model-providers/sentence-transformers.svg"),
    },
    ModelBrandRule {
        keyword: "north",
        asset: colored_model_asset("icons/vibex/model-providers/cohere.svg"),
    },
    ModelBrandRule {
        keyword: "qwen3",
        asset: colored_model_asset("icons/vibex/qwen.svg"),
    },
    ModelBrandRule {
        keyword: "solar",
        asset: colored_model_asset("icons/vibex/model-providers/upstage.svg"),
    },
    ModelBrandRule {
        keyword: "sonar",
        asset: colored_model_asset("icons/vibex/model-providers/perplexity.svg"),
    },
    ModelBrandRule {
        keyword: "aion",
        asset: colored_model_asset("icons/vibex/model-providers/aion-labs.svg"),
    },
    ModelBrandRule {
        keyword: "aura",
        asset: themed_model_asset("icons/vibex/model-providers/deepgram.svg"),
    },
    ModelBrandRule {
        keyword: "auto",
        asset: colored_model_asset("icons/vibex/model-providers/openrouter.svg"),
    },
    ModelBrandRule {
        keyword: "dots",
        asset: colored_model_asset("icons/vibex/model-providers/dots-studio.svg"),
    },
    ModelBrandRule {
        keyword: "flux",
        asset: colored_model_asset("icons/vibex/model-providers/black-forest-labs.svg"),
    },
    ModelBrandRule {
        keyword: "free",
        asset: colored_model_asset("icons/vibex/model-providers/openrouter.svg"),
    },
    ModelBrandRule {
        keyword: "fugu",
        asset: colored_model_asset("icons/vibex/model-providers/sakana.svg"),
    },
    ModelBrandRule {
        keyword: "grok",
        asset: themed_model_asset("icons/vibex/agents/grok.svg"),
    },
    ModelBrandRule {
        keyword: "kimi",
        asset: colored_model_asset("icons/vibex/agents/kimi.svg"),
    },
    ModelBrandRule {
        keyword: "krea",
        asset: colored_model_asset("icons/vibex/model-providers/krea.svg"),
    },
    ModelBrandRule {
        keyword: "l3.1",
        asset: colored_model_asset("icons/vibex/model-providers/sao10k.svg"),
    },
    ModelBrandRule {
        keyword: "l3.3",
        asset: colored_model_asset("icons/vibex/model-providers/sao10k.svg"),
    },
    ModelBrandRule {
        keyword: "ling",
        asset: colored_model_asset("icons/vibex/model-providers/inclusionai.svg"),
    },
    ModelBrandRule {
        keyword: "mimo",
        asset: colored_model_asset("icons/vibex/model-providers/xiaomi.svg"),
    },
    ModelBrandRule {
        keyword: "muse",
        asset: colored_model_asset("icons/vibex/model-providers/meta.svg"),
    },
    ModelBrandRule {
        keyword: "nova",
        asset: colored_model_asset("icons/vibex/model-providers/amazon.svg"),
    },
    ModelBrandRule {
        keyword: "pplx",
        asset: colored_model_asset("icons/vibex/model-providers/perplexity.svg"),
    },
    ModelBrandRule {
        keyword: "qwen",
        asset: colored_model_asset("icons/vibex/qwen.svg"),
    },
    ModelBrandRule {
        keyword: "reka",
        asset: colored_model_asset("icons/vibex/model-providers/rekaai.svg"),
    },
    ModelBrandRule {
        keyword: "remm",
        asset: colored_model_asset("icons/vibex/model-providers/undi95.svg"),
    },
    ModelBrandRule {
        keyword: "s2.1",
        asset: colored_model_asset("icons/vibex/model-providers/fish-audio.svg"),
    },
    ModelBrandRule {
        keyword: "seed",
        asset: colored_model_asset("icons/vibex/model-providers/bytedance-seed.svg"),
    },
    ModelBrandRule {
        keyword: "sora",
        asset: themed_model_asset("icons/vibex/openai.svg"),
    },
    ModelBrandRule {
        keyword: "step",
        asset: colored_model_asset("icons/vibex/model-providers/stepfun.svg"),
    },
    ModelBrandRule {
        keyword: "text",
        asset: themed_model_asset("icons/vibex/openai.svg"),
    },
    ModelBrandRule {
        keyword: "all",
        asset: colored_model_asset("icons/vibex/model-providers/sentence-transformers.svg"),
    },
    ModelBrandRule {
        keyword: "bge",
        asset: colored_model_asset("icons/vibex/model-providers/baai.svg"),
    },
    ModelBrandRule {
        keyword: "csm",
        asset: colored_model_asset("icons/vibex/model-providers/sesame.svg"),
    },
    ModelBrandRule {
        keyword: "gen",
        asset: colored_model_asset("icons/vibex/model-providers/runway.svg"),
    },
    ModelBrandRule {
        keyword: "glm",
        asset: themed_model_asset("icons/vibex/agents/glm-acp-agent.svg"),
    },
    ModelBrandRule {
        keyword: "gpt",
        asset: themed_model_asset("icons/vibex/openai.svg"),
    },
    ModelBrandRule {
        keyword: "gte",
        asset: colored_model_asset("icons/vibex/model-providers/thenlper.svg"),
    },
    ModelBrandRule {
        keyword: "hy3",
        asset: colored_model_asset("icons/vibex/model-providers/tencent.svg"),
    },
    ModelBrandRule {
        keyword: "hy4",
        asset: colored_model_asset("icons/vibex/model-providers/tencent.svg"),
    },
    ModelBrandRule {
        keyword: "kat",
        asset: colored_model_asset("icons/vibex/model-providers/kwaipilot.svg"),
    },
    ModelBrandRule {
        keyword: "lfm",
        asset: colored_model_asset("icons/vibex/model-providers/liquid.svg"),
    },
    ModelBrandRule {
        keyword: "nex",
        asset: themed_model_asset("icons/vibex/model-providers/nex-agi.svg"),
    },
    ModelBrandRule {
        keyword: "phi",
        asset: colored_model_asset("icons/vibex/model-providers/microsoft.svg"),
    },
    ModelBrandRule {
        keyword: "veo",
        asset: colored_model_asset("icons/vibex/gemini.svg"),
    },
    ModelBrandRule {
        keyword: "wan",
        asset: colored_model_asset("icons/vibex/model-providers/alibaba.svg"),
    },
    ModelBrandRule {
        keyword: "e5",
        asset: colored_model_asset("icons/vibex/model-providers/intfloat.svg"),
    },
    ModelBrandRule {
        keyword: "hy",
        asset: colored_model_asset("icons/vibex/model-providers/tencent.svg"),
    },
    ModelBrandRule {
        keyword: "l3",
        asset: colored_model_asset("icons/vibex/model-providers/sao10k.svg"),
    },
    ModelBrandRule {
        keyword: "o1",
        asset: themed_model_asset("icons/vibex/openai.svg"),
    },
    ModelBrandRule {
        keyword: "o3",
        asset: themed_model_asset("icons/vibex/openai.svg"),
    },
    ModelBrandRule {
        keyword: "o4",
        asset: themed_model_asset("icons/vibex/openai.svg"),
    },
    ModelBrandRule {
        keyword: "s1",
        asset: colored_model_asset("icons/vibex/model-providers/fish-audio.svg"),
    },
    ModelBrandRule {
        keyword: "s2",
        asset: colored_model_asset("icons/vibex/model-providers/fish-audio.svg"),
    },
    ModelBrandRule {
        keyword: "ui",
        asset: colored_model_asset("icons/vibex/model-providers/bytedance.svg"),
    },
];

// Keep model IDs emitted by the built-in Agent integrations on their existing marks.
const MODEL_AGENT_COMPATIBILITY_BRANDS: &[(&str, BrandAsset)] = &[
    ("opencode", colored_model_asset("icons/vibex/opencode.svg")),
    ("codex", themed_model_asset("icons/vibex/openai.svg")),
    ("chatgpt", themed_model_asset("icons/vibex/openai.svg")),
    ("copilot", themed_model_asset("icons/vibex/copilot.svg")),
    ("tongyi", colored_model_asset("icons/vibex/qwen.svg")),
    ("dashscope", colored_model_asset("icons/vibex/qwen.svg")),
];

// Catalog snapshot: 486 unique slugs and 121 keyword families.
macro_rules! bundled_model_provider_asset {
    ($file:literal) => {
        (
            concat!("icons/vibex/model-providers/", $file),
            include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/assets/icons/model-providers/",
                $file
            )),
        )
    };
}

static MODEL_PROVIDER_ASSETS: &[(&str, &[u8])] = &[
    bundled_model_provider_asset!("aion-labs.svg"),
    bundled_model_provider_asset!("alibaba.svg"),
    bundled_model_provider_asset!("amazon.svg"),
    bundled_model_provider_asset!("anthracite-org.svg"),
    bundled_model_provider_asset!("arcee-ai.svg"),
    bundled_model_provider_asset!("baai.svg"),
    bundled_model_provider_asset!("baidu.svg"),
    bundled_model_provider_asset!("black-forest-labs.svg"),
    bundled_model_provider_asset!("bytedance-seed.svg"),
    bundled_model_provider_asset!("bytedance.svg"),
    bundled_model_provider_asset!("canopylabs.svg"),
    bundled_model_provider_asset!("cognitivecomputations.svg"),
    bundled_model_provider_asset!("cohere.svg"),
    bundled_model_provider_asset!("deepgram.svg"),
    bundled_model_provider_asset!("dots-studio.svg"),
    bundled_model_provider_asset!("fish-audio.svg"),
    bundled_model_provider_asset!("gryphe.svg"),
    bundled_model_provider_asset!("aihubmix.svg"),
    bundled_model_provider_asset!("ai21.svg"),
    bundled_model_provider_asset!("anthropic.svg"),
    bundled_model_provider_asset!("anyrouter.svg"),
    bundled_model_provider_asset!("commandcode.svg"),
    bundled_model_provider_asset!("opendesign.svg"),
    bundled_model_provider_asset!("openai.svg"),
    bundled_model_provider_asset!("google.svg"),
    bundled_model_provider_asset!("qwen.svg"),
    bundled_model_provider_asset!("kimi.svg"),
    bundled_model_provider_asset!("zhipu.svg"),
    bundled_model_provider_asset!("xai.svg"),
    bundled_model_provider_asset!("mistral.svg"),
    bundled_model_provider_asset!("deepseek.svg"),
    bundled_model_provider_asset!("cline.svg"),
    bundled_model_provider_asset!("fireworks.svg"),
    bundled_model_provider_asset!("github.svg"),
    bundled_model_provider_asset!("lmstudio.svg"),
    bundled_model_provider_asset!("magpie.svg"),
    bundled_model_provider_asset!("ollama.svg"),
    bundled_model_provider_asset!("opencode.svg"),
    bundled_model_provider_asset!("siliconflow.svg"),
    bundled_model_provider_asset!("together.svg"),
    bundled_model_provider_asset!("vllm.svg"),
    bundled_model_provider_asset!("vercel.svg"),
    bundled_model_provider_asset!("baichuan.svg"),
    bundled_model_provider_asset!("cerebras.svg"),
    bundled_model_provider_asset!("deepinfra.svg"),
    bundled_model_provider_asset!("groq.svg"),
    bundled_model_provider_asset!("hyperbolic.svg"),
    bundled_model_provider_asset!("iflytek.svg"),
    bundled_model_provider_asset!("modelscope.svg"),
    bundled_model_provider_asset!("nebius.svg"),
    bundled_model_provider_asset!("novita.svg"),
    bundled_model_provider_asset!("sambanova.svg"),
    bundled_model_provider_asset!("volcengine.svg"),
    bundled_model_provider_asset!("yi.svg"),
    bundled_model_provider_asset!("hexgrad.svg"),
    bundled_model_provider_asset!("heygen.svg"),
    bundled_model_provider_asset!("ibm-granite.svg"),
    bundled_model_provider_asset!("inception.svg"),
    bundled_model_provider_asset!("inclusionai.svg"),
    bundled_model_provider_asset!("intfloat.svg"),
    bundled_model_provider_asset!("krea.svg"),
    bundled_model_provider_asset!("kwaipilot.svg"),
    bundled_model_provider_asset!("kwaivgi.svg"),
    bundled_model_provider_asset!("liquid.svg"),
    bundled_model_provider_asset!("mai.svg"),
    bundled_model_provider_asset!("mancer.svg"),
    bundled_model_provider_asset!("meituan.svg"),
    bundled_model_provider_asset!("meta-llama.svg"),
    bundled_model_provider_asset!("meta.svg"),
    bundled_model_provider_asset!("microsoft.svg"),
    bundled_model_provider_asset!("minimax.svg"),
    bundled_model_provider_asset!("morph.svg"),
    bundled_model_provider_asset!("nex-agi.svg"),
    bundled_model_provider_asset!("nvidia.svg"),
    bundled_model_provider_asset!("openrouter.svg"),
    bundled_model_provider_asset!("perceptron.svg"),
    bundled_model_provider_asset!("perplexity.svg"),
    bundled_model_provider_asset!("recraft.svg"),
    bundled_model_provider_asset!("rekaai.svg"),
    bundled_model_provider_asset!("relace.svg"),
    bundled_model_provider_asset!("runway.svg"),
    bundled_model_provider_asset!("sakana.svg"),
    bundled_model_provider_asset!("sao10k.svg"),
    bundled_model_provider_asset!("sentence-transformers.svg"),
    bundled_model_provider_asset!("sesame.svg"),
    bundled_model_provider_asset!("sourceful.svg"),
    bundled_model_provider_asset!("stepfun.svg"),
    bundled_model_provider_asset!("tencent.svg"),
    bundled_model_provider_asset!("thedrummer.svg"),
    bundled_model_provider_asset!("thenlper.svg"),
    bundled_model_provider_asset!("thinkingmachines.svg"),
    bundled_model_provider_asset!("undi95.svg"),
    bundled_model_provider_asset!("upstage.svg"),
    bundled_model_provider_asset!("voyageai.svg"),
    bundled_model_provider_asset!("writer.svg"),
    bundled_model_provider_asset!("xiaomi.svg"),
];
pub struct VibexAssets;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AgentBrandAsset {
    pub(crate) path: &'static str,
    pub(crate) uses_current_color: bool,
}

type BrandAsset = AgentBrandAsset;

const fn colored_agent_asset(path: &'static str) -> BrandAsset {
    BrandAsset {
        path,
        uses_current_color: false,
    }
}

const fn themed_agent_asset(path: &'static str) -> BrandAsset {
    BrandAsset {
        path,
        uses_current_color: true,
    }
}

const fn colored_model_asset(path: &'static str) -> BrandAsset {
    colored_agent_asset(path)
}

const fn themed_model_asset(path: &'static str) -> BrandAsset {
    themed_agent_asset(path)
}

const CATALOG_AGENT_BRANDS: &[(&str, BrandAsset)] = &[
    ("aider", colored_agent_asset("icons/vibex/agents/aider.svg")),
    (
        "antigravity",
        colored_agent_asset("icons/vibex/agents/antigravity.svg"),
    ),
    (
        "amp-acp",
        colored_agent_asset("icons/vibex/agents/amp-acp.svg"),
    ),
    (
        "auggie",
        themed_agent_asset("icons/vibex/agents/auggie.svg"),
    ),
    (
        "autodev",
        colored_agent_asset("icons/vibex/agents/autodev.svg"),
    ),
    (
        "autohand",
        themed_agent_asset("icons/vibex/agents/autohand.svg"),
    ),
    (
        "blackbox",
        themed_agent_asset("icons/vibex/agents/blackbox.svg"),
    ),
    ("bob", themed_agent_asset("icons/vibex/agents/bob.svg")),
    (
        "cagent",
        themed_agent_asset("icons/vibex/agents/cagent.svg"),
    ),
    ("cline", themed_agent_asset("icons/vibex/agents/cline.svg")),
    (
        "codebuddy-code",
        colored_agent_asset("icons/vibex/agents/codebuddy-code.svg"),
    ),
    (
        "codewhale",
        themed_agent_asset("icons/vibex/agents/codewhale.svg"),
    ),
    (
        "command-code",
        themed_agent_asset("icons/vibex/agents/command-code.svg"),
    ),
    (
        "cortex-code",
        themed_agent_asset("icons/vibex/agents/cortex-code.svg"),
    ),
    (
        "corust-agent",
        themed_agent_asset("icons/vibex/agents/corust-agent.svg"),
    ),
    (
        "crow-cli",
        colored_agent_asset("icons/vibex/agents/crow-cli.svg"),
    ),
    ("crush", colored_agent_asset("icons/vibex/agents/crush.svg")),
    (
        "cursor",
        themed_agent_asset("icons/vibex/agents/cursor.svg"),
    ),
    (
        "deepagents",
        themed_agent_asset("icons/vibex/agents/deepagents.svg"),
    ),
    (
        "deepseek-harness",
        colored_agent_asset("icons/vibex/agents/deepseek-harness.svg"),
    ),
    ("devin", themed_agent_asset("icons/vibex/agents/devin.svg")),
    (
        "dimcode",
        colored_agent_asset("icons/vibex/agents/dimcode.svg"),
    ),
    ("dirac", themed_agent_asset("icons/vibex/agents/dirac.svg")),
    (
        "factory-droid",
        themed_agent_asset("icons/vibex/agents/factory-droid.svg"),
    ),
    (
        "fast-agent",
        colored_agent_asset("icons/vibex/agents/fast-agent.svg"),
    ),
    (
        "gitlab-duo",
        themed_agent_asset("icons/vibex/agents/gitlab-duo.svg"),
    ),
    (
        "glm-acp-agent",
        themed_agent_asset("icons/vibex/agents/glm-acp-agent.svg"),
    ),
    (
        "zcode",
        themed_agent_asset("icons/vibex/agents/glm-acp-agent.svg"),
    ),
    ("goose", themed_agent_asset("icons/vibex/agents/goose.svg")),
    ("grok", themed_agent_asset("icons/vibex/agents/grok.svg")),
    ("harn", colored_agent_asset("icons/vibex/agents/harn.svg")),
    (
        "hermes",
        themed_agent_asset("icons/vibex/agents/hermes.svg"),
    ),
    ("jcode", themed_agent_asset("icons/vibex/agents/jcode.svg")),
    ("junie", colored_agent_asset("icons/vibex/agents/junie.svg")),
    ("kilo", themed_agent_asset("icons/vibex/agents/kilo.svg")),
    (
        "kimchi",
        colored_agent_asset("icons/vibex/agents/kimchi.svg"),
    ),
    ("kiro", colored_agent_asset("icons/vibex/agents/kiro.svg")),
    ("kimi", colored_agent_asset("icons/vibex/agents/kimi.svg")),
    (
        "minimax-code",
        colored_agent_asset("icons/vibex/agents/minimax-code.svg"),
    ),
    (
        "minion-code",
        themed_agent_asset("icons/vibex/agents/minion-code.svg"),
    ),
    (
        "mistral-vibe",
        colored_agent_asset("icons/vibex/agents/mistral-vibe.svg"),
    ),
    (
        "muse-code",
        themed_agent_asset("icons/vibex/agents/muse-code.svg"),
    ),
    ("nova", themed_agent_asset("icons/vibex/agents/nova.svg")),
    ("omp", colored_agent_asset("icons/vibex/agents/omp.svg")),
    (
        "openclaw",
        colored_agent_asset("icons/vibex/agents/openclaw.svg"),
    ),
    (
        "openhands",
        colored_agent_asset("icons/vibex/agents/openhands.svg"),
    ),
    ("pi", themed_agent_asset("icons/vibex/agents/pi.svg")),
    (
        "poolside",
        themed_agent_asset("icons/vibex/agents/poolside.svg"),
    ),
    (
        "qoder-cn",
        colored_agent_asset("icons/vibex/agents/qoder.svg"),
    ),
    ("qoder", colored_agent_asset("icons/vibex/agents/qoder.svg")),
    ("sigit", colored_agent_asset("icons/vibex/agents/sigit.svg")),
    (
        "stakpak",
        themed_agent_asset("icons/vibex/agents/stakpak.svg"),
    ),
    ("trae", colored_agent_asset("icons/vibex/agents/trae.svg")),
    (
        "vtcode",
        themed_agent_asset("icons/vibex/agents/vtcode.svg"),
    ),
];

fn agent_keyword_matches(identity: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let bytes = identity.as_bytes();
    let mut start = 0;
    while let Some(offset) = identity[start..].find(needle) {
        let index = start + offset;
        let end = index + needle.len();
        let before_ok = index == 0 || !bytes[index - 1].is_ascii_alphanumeric();
        let after_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
        if before_ok && after_ok {
            return true;
        }
        let step = identity[index..].chars().next().map_or(1, char::len_utf8);
        start = index + step;
    }
    false
}

pub(crate) fn agent_brand_asset(identity: &str) -> Option<BrandAsset> {
    let identity = identity.to_ascii_lowercase();
    let asset = if identity.contains("opencode") {
        BrandAsset {
            path: "icons/vibex/opencode.svg",
            uses_current_color: false,
        }
    } else if identity.contains("gemini") {
        BrandAsset {
            path: "icons/vibex/gemini.svg",
            uses_current_color: false,
        }
    } else if identity.contains("qwen")
        || identity.contains("tongyi")
        || identity.contains("dashscope")
    {
        BrandAsset {
            path: "icons/vibex/qwen.svg",
            uses_current_color: false,
        }
    } else if identity.contains("copilot") {
        BrandAsset {
            path: "icons/vibex/copilot.svg",
            uses_current_color: true,
        }
    } else if identity.contains("claude") || identity.contains("anthropic") {
        BrandAsset {
            path: "icons/vibex/claude.svg",
            uses_current_color: false,
        }
    } else if identity.contains("codex")
        || identity.contains("openai")
        || identity.contains("chatgpt")
    {
        BrandAsset {
            path: "icons/vibex/openai.svg",
            uses_current_color: true,
        }
    } else {
        return CATALOG_AGENT_BRANDS.iter().find_map(|(needle, asset)| {
            agent_keyword_matches(&identity, needle).then_some(*asset)
        });
    };
    Some(asset)
}

pub(crate) fn agent_brand_icon(
    identity: &str,
    size: Pixels,
    current_color: Option<Hsla>,
) -> AnyElement {
    agent_brand_logo(identity, size, current_color)
        .unwrap_or_else(|| themed_icon(Icon::new(IconName::Bot).size(size), current_color))
}

pub(crate) fn agent_brand_logo(
    identity: &str,
    size: Pixels,
    current_color: Option<Hsla>,
) -> Option<AnyElement> {
    agent_brand_asset(identity).map(|asset| brand_asset_icon(asset, size, current_color))
}

pub(crate) fn model_brand_icon(
    model: &str,
    size: Pixels,
    current_color: Option<Hsla>,
) -> Option<AnyElement> {
    model_brand_asset(model).map(|asset| brand_asset_icon(asset, size, current_color))
}

/// Keyed lookups match a whole segment, never a prefix mid-word.
///
/// The brand tables hold catalogue ids (`xai`, `zai`, `meta`), and a record's
/// fields are whole ids too. Letting `xai` match inside `xai-something`,
/// `openai` inside `openai-compatible`, or `meta` inside `metaverse` labelled
/// unrelated records with the wrong mark.
fn model_keyword_matches(model: &str, keyword: &str) -> bool {
    model.starts_with(keyword)
        && model.as_bytes().get(keyword.len()).is_none_or(|character| {
            matches!(
                character,
                b'-' | b'_' | b'.' | b'/' | b':' | b' ' | b'\t' | b'\n' | b'\r'
            )
        })
}

fn model_brand_prefix(model: &str) -> Option<BrandAsset> {
    OPENROUTER_MODEL_BRAND_PREFIXES
        .iter()
        .filter(|(prefix, _)| model_keyword_matches(model, prefix))
        .max_by_key(|(prefix, _)| prefix.len())
        .map(|(_, asset)| *asset)
}

fn brand_svg_markup_cache() -> &'static Mutex<HashMap<String, Option<Arc<str>>>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<Arc<str>>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn load_brand_svg_markup(path: &str) -> Option<Arc<str>> {
    let cache = brand_svg_markup_cache();
    {
        let guard = cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(cached) = guard.get(path) {
            return cached.clone();
        }
    }
    let loaded = VibexAssets.load(path).ok().flatten().and_then(|bytes| {
        std::str::from_utf8(bytes.as_ref())
            .ok()
            .map(Arc::<str>::from)
    });
    cache
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(path.to_string(), loaded.clone());
    loaded
}

pub(crate) fn model_brand_asset(model: &str) -> Option<BrandAsset> {
    let normalized = model.trim().to_ascii_lowercase();
    let normalized = normalized.strip_prefix('~').unwrap_or(&normalized);
    if normalized.is_empty() {
        return None;
    }

    // Explicit model/provider exceptions must win over generic keywords.
    if let Some(asset) = model_brand_prefix(normalized) {
        return Some(asset);
    }

    let (provider, model_name) = normalized
        .split_once('/')
        .map_or((normalized, normalized), |(provider, model_name)| {
            (provider, model_name)
        });
    if let Some((_, asset)) = OPENROUTER_PROVIDER_BRANDS
        .iter()
        .find(|(candidate, _)| *candidate == provider)
    {
        return Some(*asset);
    }

    if let Some(asset) = model_brand_prefix(model_name) {
        return Some(asset);
    }

    if let Some(rule) = OPENROUTER_MODEL_BRANDS
        .iter()
        .filter(|rule| model_keyword_matches(model_name, rule.keyword))
        .max_by_key(|rule| rule.keyword.len())
    {
        return Some(rule.asset);
    }

    if let Some((_, asset)) = MODEL_AGENT_COMPATIBILITY_BRANDS
        .iter()
        .find(|(keyword, _)| model_keyword_matches(model_name, keyword))
    {
        return Some(*asset);
    }

    // Keep the aliases accepted by the original Tauri model selector.
    if ["gpt", "o1", "o3", "o4", "o5"]
        .iter()
        .any(|keyword| model_keyword_matches(model_name, keyword))
    {
        agent_brand_asset("openai")
    } else if ["opus", "sonnet", "haiku"]
        .iter()
        .any(|keyword| model_keyword_matches(model_name, keyword))
    {
        agent_brand_asset("claude")
    } else {
        None
    }
}

fn open_tool_brand_asset(tool_id: &str) -> Option<BrandAsset> {
    let asset = match tool_id {
        "vscode" | "vscode_insiders" => BrandAsset {
            path: "icons/vibex/open-tools/visual-studio-code.svg",
            uses_current_color: false,
        },
        "cursor" => BrandAsset {
            path: "icons/vibex/open-tools/cursor.svg",
            uses_current_color: true,
        },
        "windsurf" => BrandAsset {
            path: "icons/vibex/open-tools/windsurf.svg",
            uses_current_color: true,
        },
        "zed" => BrandAsset {
            path: "icons/vibex/open-tools/zed.svg",
            uses_current_color: true,
        },
        "intellij" => BrandAsset {
            path: "icons/vibex/open-tools/intellij-idea.svg",
            uses_current_color: false,
        },
        "fleet" | "rustrover" => BrandAsset {
            path: "icons/vibex/open-tools/jetbrains.svg",
            uses_current_color: false,
        },
        "clion" => BrandAsset {
            path: "icons/vibex/open-tools/clion.svg",
            uses_current_color: false,
        },
        "goland" => BrandAsset {
            path: "icons/vibex/open-tools/goland.svg",
            uses_current_color: false,
        },
        "phpstorm" => BrandAsset {
            path: "icons/vibex/open-tools/phpstorm.svg",
            uses_current_color: false,
        },
        "pycharm" => BrandAsset {
            path: "icons/vibex/open-tools/pycharm.svg",
            uses_current_color: false,
        },
        "rider" => BrandAsset {
            path: "icons/vibex/open-tools/rider.svg",
            uses_current_color: false,
        },
        "sublime_text" => BrandAsset {
            path: "icons/vibex/open-tools/sublime-text.svg",
            uses_current_color: false,
        },
        "webstorm" => BrandAsset {
            path: "icons/vibex/open-tools/webstorm.svg",
            uses_current_color: false,
        },
        "xcode" => BrandAsset {
            path: "icons/vibex/open-tools/xcode.svg",
            uses_current_color: false,
        },
        _ => return None,
    };
    Some(asset)
}

pub(crate) fn open_tool_brand_icon(
    tool_id: &str,
    size: Pixels,
    current_color: Hsla,
) -> Option<AnyElement> {
    let asset = open_tool_brand_asset(tool_id)?;
    let current_color = if tool_id == "windsurf" {
        gpui::rgb(0x06b6d4).into()
    } else {
        current_color
    };
    Some(brand_asset_icon(asset, size, Some(current_color)))
}

fn brand_asset_icon(asset: BrandAsset, size: Pixels, current_color: Option<Hsla>) -> AnyElement {
    if !asset.uses_current_color {
        // GPUI's Icon paints SVGs as alpha masks; img preserves the embedded brand colors.
        return agent_brand_intrinsic_width(asset.path).map_or_else(
            || img(asset.path).size(size).flex_none().into_any_element(),
            |intrinsic_width| exact_size_polychrome_svg(asset.path, size, intrinsic_width),
        );
    }
    themed_icon(Icon::default().path(asset.path).size(size), current_color)
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct SizedSvgSource {
    path: &'static str,
    logical_size_bits: u32,
    intrinsic_width: u16,
}

enum SizedSvgAsset {}

impl Asset for SizedSvgAsset {
    type Source = SizedSvgSource;
    type Output = Result<Arc<RenderImage>, ImageCacheError>;

    fn load(
        source: Self::Source,
        cx: &mut App,
    ) -> impl Future<Output = Self::Output> + Send + 'static {
        let asset_source = cx.asset_source().clone();
        let svg_renderer = cx.svg_renderer();
        async move {
            let bytes = asset_source
                .load(source.path)
                .map_err(|error| ImageCacheError::Asset(error.to_string().into()))?
                .ok_or_else(|| {
                    ImageCacheError::Asset(
                        format!("Embedded resource not found: {}", source.path).into(),
                    )
                })?;
            let logical_size = f32::from_bits(source.logical_size_bits);
            svg_renderer
                .render_single_frame(&bytes, logical_size / f32::from(source.intrinsic_width))
                .map_err(Into::into)
        }
    }
}

fn exact_size_polychrome_svg(path: &'static str, size: Pixels, intrinsic_width: u16) -> AnyElement {
    let source = SizedSvgSource {
        path,
        logical_size_bits: f32::from(size).to_bits(),
        intrinsic_width,
    };
    img(move |window: &mut Window, cx: &mut App| window.get_asset::<SizedSvgAsset>(&source, cx))
        .size(size)
        .flex_none()
        .into_any_element()
}

fn agent_brand_intrinsic_width(path: &str) -> Option<u16> {
    match path {
        "icons/vibex/opencode.svg"
        | "icons/vibex/agents/antigravity.svg"
        | "icons/vibex/agents/harn.svg" => Some(16),
        "icons/vibex/agents/deepseek-harness.svg"
        | "icons/vibex/agents/minimax-code.svg"
        | "icons/vibex/agents/openhands.svg"
        | "icons/vibex/agents/trae.svg" => Some(24),
        "icons/vibex/gemini.svg" => Some(32),
        "icons/vibex/agents/autodev.svg" | "icons/vibex/agents/codebuddy-code.svg" => Some(40),
        "icons/vibex/agents/aider.svg"
        | "icons/vibex/agents/dimcode.svg"
        | "icons/vibex/agents/omp.svg" => Some(64),
        "icons/vibex/agents/crush.svg" => Some(84),
        "icons/vibex/agents/crow-cli.svg"
        | "icons/vibex/agents/fast-agent.svg"
        | "icons/vibex/agents/kimi.svg" => Some(100),
        "icons/vibex/agents/openclaw.svg" => Some(120),
        "icons/vibex/agents/junie.svg" => Some(128),
        "icons/vibex/agents/qoder.svg" => Some(180),
        "icons/vibex/agents/kimchi.svg" => Some(240),
        "icons/vibex/qwen.svg" | "icons/vibex/claude.svg" => Some(256),
        "icons/vibex/agents/mistral-vibe.svg" => Some(512),
        "icons/vibex/agents/sigit.svg" => Some(960),
        "icons/vibex/agents/amp-acp.svg" => Some(1024),
        "icons/vibex/agents/kiro.svg" => Some(1200),
        _ => None,
    }
}

fn themed_icon(icon: Icon, color: Option<Hsla>) -> AnyElement {
    if let Some(color) = color {
        icon.text_color(color).into_any_element()
    } else {
        icon.into_any_element()
    }
}

/// File identity uses the same shape and type color in trees and inline labels.
/// The caller owns size and emphasis within its surface.
pub(crate) fn file_icon(kind: FileIconKind, cx: &App) -> Icon {
    let token = match kind {
        FileIconKind::Archive => "right-rail-file-icon-archive",
        FileIconKind::Audio => "right-rail-file-icon-audio",
        FileIconKind::Code | FileIconKind::Java | FileIconKind::Rust | FileIconKind::TypeScript => {
            "right-rail-file-icon-code"
        }
        FileIconKind::Config => "right-rail-file-icon-config",
        FileIconKind::Database | FileIconKind::Spreadsheet | FileIconKind::Excel => {
            "right-rail-file-icon-data"
        }
        FileIconKind::Directory => "right-rail-file-icon-directory",
        FileIconKind::Font => "right-rail-file-icon-font",
        FileIconKind::Image | FileIconKind::Svg => "right-rail-file-icon-image",
        FileIconKind::Json => "right-rail-file-icon-json",
        FileIconKind::Lock => "right-rail-file-icon-lock",
        FileIconKind::Markdown | FileIconKind::Word => "right-rail-file-icon-markdown",
        FileIconKind::Markup | FileIconKind::PowerPoint => "right-rail-file-icon-markup",
        FileIconKind::JavaScript | FileIconKind::Script => "right-rail-file-icon-script",
        FileIconKind::Secret => "right-rail-file-icon-secret",
        FileIconKind::Style => "right-rail-file-icon-style",
        FileIconKind::Symlink => "right-rail-file-icon-symlink",
        FileIconKind::Video => "right-rail-file-icon-video",
        FileIconKind::Pdf
        | FileIconKind::Office
        | FileIconKind::Text
        | FileIconKind::File
        | FileIconKind::Other => "right-rail-file-icon-text",
    };
    let icon = match kind {
        FileIconKind::Directory => Icon::new(IconName::Folder),
        FileIconKind::Code
        | FileIconKind::Rust
        | FileIconKind::TypeScript
        | FileIconKind::JavaScript => Icon::default().path("icons/vibex/file-code.svg"),
        FileIconKind::Java => Icon::default().path("icons/vibex/coffee.svg"),
        FileIconKind::Script => Icon::default().path("icons/vibex/file-terminal.svg"),
        FileIconKind::Json => Icon::default().path("icons/vibex/file-braces.svg"),
        FileIconKind::Markdown => Icon::default().path("icons/vibex/book-open-text.svg"),
        FileIconKind::Image => Icon::default().path("icons/vibex/image.svg"),
        FileIconKind::Svg | FileIconKind::Markup => {
            Icon::default().path("icons/vibex/code-xml.svg")
        }
        FileIconKind::Archive => Icon::default().path("icons/vibex/file-archive.svg"),
        FileIconKind::Database => Icon::default().path("icons/vibex/database.svg"),
        FileIconKind::Spreadsheet | FileIconKind::Excel => {
            Icon::default().path("icons/vibex/file-spreadsheet.svg")
        }
        FileIconKind::Style => Icon::default().path("icons/vibex/hash.svg"),
        FileIconKind::Audio => Icon::default().path("icons/vibex/audio-lines.svg"),
        FileIconKind::Video => Icon::default().path("icons/vibex/file-video-camera.svg"),
        FileIconKind::Symlink => Icon::default().path("icons/vibex/file-symlink.svg"),
        FileIconKind::Config => Icon::default().path("icons/vibex/file-cog.svg"),
        FileIconKind::Lock => Icon::default().path("icons/vibex/file-lock.svg"),
        FileIconKind::Secret => Icon::default().path("icons/vibex/file-key.svg"),
        FileIconKind::Font => Icon::default().path("icons/vibex/file-type.svg"),
        FileIconKind::Pdf
        | FileIconKind::Word
        | FileIconKind::PowerPoint
        | FileIconKind::Office
        | FileIconKind::Text
        | FileIconKind::File
        | FileIconKind::Other => Icon::default().path("icons/vibex/file-text.svg"),
    };
    icon.text_color(crate::theme::semantic_color(token, cx.theme().is_dark()))
}

pub(crate) fn polychrome_file_icon_path(kind: FileIconKind) -> Option<&'static str> {
    match kind {
        FileIconKind::Word => Some("icons/vibex/file-type-word.svg"),
        FileIconKind::Excel => Some("icons/vibex/file-type-excel.svg"),
        FileIconKind::PowerPoint => Some("icons/vibex/file-type-powerpoint.svg"),
        _ => None,
    }
}

/// Renders a [`FileIconKind`] at `size`, preserving authored polychrome SVG
/// artwork (`vscode-icons:file-type-{word,excel,powerpoint}`) while tinting
/// monochrome glyphs with semantic file-type theme tokens.
pub(crate) fn file_icon_element(
    kind: FileIconKind,
    size: Pixels,
    ignored: bool,
    cx: &App,
) -> AnyElement {
    use gpui::{ParentElement as _, prelude::FluentBuilder as _};

    if let Some(asset_path) = polychrome_file_icon_path(kind) {
        let el = exact_size_polychrome_svg(asset_path, size, 32);
        if ignored {
            return gpui::div()
                .size(size)
                .flex_none()
                .opacity(0.35)
                .child(el)
                .into_any_element();
        }
        return el;
    }
    file_icon(kind, cx)
        .size(size)
        .when(ignored, |icon| icon.opacity(0.35))
        .into_any_element()
}

impl AssetSource for VibexAssets {
    fn load(&self, path: &str) -> GpuiResult<Option<Cow<'static, [u8]>>> {
        if let Some(bytes) = crate::plugin_theme_visuals::load_dynamic_asset(path) {
            return Ok(Some(bytes));
        }
        if let Some((_, bytes)) = bundled_gpui_font_assets()
            .into_iter()
            .chain(VIBEX_ASSETS.iter().copied())
            .chain(PROJECT_LOGO_ASSETS.iter().copied())
            .chain(FILE_INTEGRATION_ASSETS.iter().copied())
            .chain(AGENT_BRAND_ASSETS.iter().copied())
            .chain(MODEL_PROVIDER_ASSETS.iter().copied())
            .chain(vibex_ui::BOT_SVG_ASSETS.iter().copied())
            .find(|(asset_path, _)| *asset_path == path)
        {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        ComponentAssets.load(path)
    }

    fn list(&self, path: &str) -> GpuiResult<Vec<SharedString>> {
        let mut assets = ComponentAssets.list(path)?;
        assets.extend(
            bundled_gpui_font_assets()
                .into_iter()
                .chain(VIBEX_ASSETS.iter().copied())
                .chain(PROJECT_LOGO_ASSETS.iter().copied())
                .chain(FILE_INTEGRATION_ASSETS.iter().copied())
                .chain(AGENT_BRAND_ASSETS.iter().copied())
                .chain(MODEL_PROVIDER_ASSETS.iter().copied())
                .chain(vibex_ui::BOT_SVG_ASSETS.iter().copied())
                .filter(|(asset_path, _)| asset_path.starts_with(path))
                .map(|(asset_path, _)| SharedString::from(asset_path)),
        );
        Ok(assets)
    }
}
pub const INTER_OFL_NOTICE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../node_modules/.pnpm/@fontsource-variable+inter@5.2.8/node_modules/@fontsource-variable/inter/LICENSE"
));

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetLoadReport {
    pub family: &'static str,
    pub package_root: &'static str,
    pub font_count: usize,
    pub font_sha256: [String; 2],
    pub notice_sha256: String,
}

fn bundled_font_payloads_for_target(is_windows: bool, is_linux: bool) -> Vec<Cow<'static, [u8]>> {
    let mut fonts = Vec::new();
    // DirectWrite rejects WOFF2 and TTC blobs; skip them on Windows so startup
    // does not pay for guaranteed font-set rejections.
    if !is_windows {
        fonts.push(Cow::Borrowed(INTER_LATIN));
        fonts.push(Cow::Borrowed(INTER_LATIN_EXT));
    }
    if !is_linux {
        fonts.extend(
            [
                IBM_PLEX_SANS_REGULAR,
                IBM_PLEX_SANS_ITALIC,
                IBM_PLEX_SANS_SEMIBOLD,
                IBM_PLEX_SANS_SEMIBOLD_ITALIC,
                LILEX_REGULAR,
                LILEX_ITALIC,
                LILEX_BOLD,
                LILEX_BOLD_ITALIC,
            ]
            .into_iter()
            .map(Cow::Borrowed),
        );
    }
    if !is_windows {
        fonts.push(Cow::Borrowed(WQY_MICROHEI));
    }
    // Not a user-installed family: the private-use area an Agent draws from is
    // empty in every text font, so this face is what turns its icons into
    // glyphs instead of missing-glyph boxes.
    fonts.push(Cow::Borrowed(SYMBOLS_NERD_FONT));
    fonts
}

pub fn load_fonts(cx: &mut App) -> Result<AssetLoadReport, String> {
    let fonts =
        bundled_font_payloads_for_target(cfg!(target_os = "windows"), cfg!(target_os = "linux"));
    // Load all candidate faces in a single batch so the platform text system
    // builds its font collection once rather than once per face. Fall back to
    // per-face loading only if a platform rejects an individual face.
    let loaded = if cx.text_system().add_fonts(fonts.clone()).is_ok() {
        fonts.len()
    } else {
        let mut loaded = 0;
        let mut last_error = None;
        for font in fonts {
            match cx.text_system().add_fonts(vec![font]) {
                Ok(()) => loaded += 1,
                Err(error) => last_error = Some(error),
            }
        }
        if loaded == 0 {
            return Err(format!(
                "failed to load bundled desktop fonts: {}",
                last_error
                    .map(|error| error.to_string())
                    .unwrap_or_else(|| "no fonts were accepted".to_string())
            ));
        }
        loaded
    };
    if loaded > 0 {
        crate::platform::bump_font_table_generation();
    }
    Ok(asset_report())
}

pub fn asset_report() -> AssetLoadReport {
    AssetLoadReport {
        family: "Inter Variable",
        package_root: INTER_PACKAGE_ROOT,
        font_count: 2,
        font_sha256: [sha256(INTER_LATIN), sha256(INTER_LATIN_EXT)],
        notice_sha256: sha256(INTER_OFL_NOTICE.as_bytes()),
    }
}

fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A registered path renders; an unregistered one renders nothing at all,
    /// with no error and no placeholder, so a typo in a path produces an
    /// invisible button rather than a visible failure. This scans every literal
    /// icon path the workbench asks for and resolves it through the real asset
    /// source.
    #[test]
    fn every_icon_path_the_workbench_requests_is_bundled() {
        let assets = VibexAssets;
        let mut checked = 0;
        for (module, source) in [
            ("app.rs", crate::app::app_source()),
            ("bot_wiring.rs", include_str!("bot_wiring.rs")),
            ("code_workbench.rs", include_str!("code_workbench.rs")),
            ("management.rs", include_str!("management.rs")),
            (
                "management/nsh_bridge_providers.rs",
                include_str!("management/nsh_bridge_providers.rs"),
            ),
            ("usage.rs", include_str!("usage.rs")),
        ] {
            for (index, _) in source.match_indices("icons/") {
                let rest = &source[index..];
                let Some(end) = rest.find('"') else {
                    continue;
                };
                let path = &rest[..end];
                // Skip interpolated paths: the test can only resolve literals.
                if path.contains('{') || path.contains('\n') || !path.ends_with(".svg") {
                    continue;
                }
                assert!(
                    assets
                        .load(path)
                        .expect("asset lookup should not fail")
                        .is_some(),
                    "{module} asks for {path}, which is not in the asset bundle"
                );
                checked += 1;
            }
        }
        assert!(
            checked > 10,
            "the scan found only {checked} icon paths; it is probably not reading the app source"
        );
    }

    /// The panel glyphs take their color from the theme. A literal fill or
    /// stroke would look right in one theme and disappear in the other.
    #[test]
    fn the_panel_glyphs_follow_the_active_theme() {
        let assets = VibexAssets;
        for path in [
            "icons/vibex/sidebar-left.svg",
            "icons/vibex/sidebar-right.svg",
        ] {
            let bytes = assets
                .load(path)
                .expect("asset lookup should not fail")
                .expect("the panel glyph should be bundled");
            let svg = std::str::from_utf8(&bytes).expect("the panel glyph should be UTF-8");
            assert!(
                svg.contains("stroke=\"currentColor\""),
                "{path} should stroke with currentColor"
            );
            assert!(
                !svg.contains("fill=\"#") && !svg.contains("stroke=\"#"),
                "{path} should not carry a literal color"
            );
        }
        for path in [
            "icons/vibex/message-lines-fill.svg",
            "icons/vibex/bot-circle-fill.svg",
            "icons/vibex/device-desktop.svg",
            "icons/vibex/extensions.svg",
            "icons/vibex/speedometer.svg",
        ] {
            let bytes = assets
                .load(path)
                .expect("asset lookup should not fail")
                .expect("the sidebar mode tab glyph should be bundled");
            let svg =
                std::str::from_utf8(&bytes).expect("the sidebar mode tab glyph should be UTF-8");
            assert!(
                svg.contains("fill=\"currentColor\""),
                "{path} should fill with currentColor"
            );
            assert!(
                !svg.contains("fill=\"#") && !svg.contains("stroke=\"#"),
                "{path} should not carry a literal color"
            );
        }
    }

    #[test]
    fn window_icon_is_high_contrast_and_rounded() {
        let icon = window_icon().expect("bundled window icon should decode");

        assert_eq!(icon.dimensions(), (256, 256));
        assert_eq!(*icon.get_pixel(0, 0), image::Rgba([0, 0, 0, 0]));
        assert!(icon.pixels().any(|pixel| pixel.0 == [255, 255, 255, 255]));
    }

    /// The renditions the macOS bundle carries. macOS draws an app icon exactly
    /// as provided, so these place the same artwork on the platform icon grid:
    /// an 824x824 body centred on a 1024x1024 canvas. The full-bleed
    /// `icon-*.png` renditions stay in use for Linux, Windows, and the tray,
    /// where the window manager owns the icon shape.
    const MACOS_APP_ICONS: &[(u32, &[u8])] = &[
        (
            16,
            include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/assets/app-icons/icon-macos-16.png"
            )),
        ),
        (
            32,
            include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/assets/app-icons/icon-macos-32.png"
            )),
        ),
        (
            48,
            include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/assets/app-icons/icon-macos-48.png"
            )),
        ),
        (
            128,
            include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/assets/app-icons/icon-macos-128.png"
            )),
        ),
        (
            256,
            include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/assets/app-icons/icon-macos-256.png"
            )),
        ),
    ];
    const MACOS_ICON_BODY_RATIO: f32 = 824.0 / 1024.0;

    fn macos_app_icon(size: u32) -> image::RgbaImage {
        let (_, bytes) = MACOS_APP_ICONS
            .iter()
            .copied()
            .find(|(icon_size, _)| *icon_size == size)
            .expect("macOS app icon size should be bundled");
        image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
            .expect("bundled macOS app icon should decode")
            .into_rgba8()
    }

    fn bounds_matching(
        icon: &image::RgbaImage,
        matches: impl Fn(&image::Rgba<u8>) -> bool,
    ) -> Option<(u32, u32, u32, u32)> {
        let mut bounds: Option<(u32, u32, u32, u32)> = None;
        for (x, y, pixel) in icon.enumerate_pixels() {
            if !matches(pixel) {
                continue;
            }
            bounds = Some(match bounds {
                Some((x0, y0, x1, y1)) => (x0.min(x), y0.min(y), x1.max(x), y1.max(y)),
                None => (x, y, x, y),
            });
        }
        bounds
    }

    /// The icon body as a viewer sees it: the platform grid leaves a transparent
    /// margin, so the edge is where the artwork reaches half opacity.
    fn icon_body(icon: &image::RgbaImage) -> (u32, u32, u32, u32) {
        bounds_matching(icon, |pixel| pixel.0[3] >= 128)
            .expect("macOS app icon body should not be empty")
    }

    fn icon_mark(icon: &image::RgbaImage) -> (u32, u32, u32, u32) {
        bounds_matching(icon, |pixel| {
            pixel.0[3] >= 128 && pixel.0[0] > 200 && pixel.0[1] > 200 && pixel.0[2] > 200
        })
        .expect("macOS app icon should carry the Vibex mark")
    }

    #[test]
    fn macos_app_icons_place_the_artwork_on_the_platform_icon_grid() {
        for (size, _) in MACOS_APP_ICONS {
            let icon = macos_app_icon(*size);
            assert_eq!(icon.dimensions(), (*size, *size));
            for corner in [
                (0, 0),
                (*size - 1, 0),
                (0, *size - 1),
                (*size - 1, *size - 1),
            ] {
                assert_eq!(
                    *icon.get_pixel(corner.0, corner.1),
                    image::Rgba([0, 0, 0, 0]),
                    "the {size}px macOS app icon must keep its grid margin transparent"
                );
            }

            let (x0, y0, x1, y1) = icon_body(&icon);
            let measured = (x1 - x0 + 1).max(y1 - y0 + 1) as f32;
            let expected = *size as f32 * MACOS_ICON_BODY_RATIO;
            assert!(
                (measured - expected).abs() <= 1.5,
                "the {size}px macOS app icon draws a {measured}px body; the icon grid expects {expected}px"
            );
            let (left, top) = (x0, y0);
            let (right, bottom) = (*size - 1 - x1, *size - 1 - y1);
            assert!(
                left.abs_diff(right) <= 1 && top.abs_diff(bottom) <= 1,
                "the {size}px macOS app icon is off the grid centre: {left}/{right}px horizontal and {top}/{bottom}px vertical margins"
            );
        }

        // Grid geometry alone would still accept a stale copy of the artwork, so
        // the largest rendition has to carry the same mark as the master icon.
        let rendered = macos_app_icon(256);
        let (x0, y0, x1, y1) = icon_body(&rendered);
        let body = (x1 - x0 + 1).max(y1 - y0 + 1);
        let (mark_x0, mark_y0, mark_x1, mark_y1) = icon_mark(&rendered);
        let rendered_mark = [
            (mark_x0 - x0) as f32 / body as f32,
            (mark_y0 - y0) as f32 / body as f32,
            (mark_x1 - x0) as f32 / body as f32,
            (mark_y1 - y0) as f32 / body as f32,
        ];
        let (mark_x0, mark_y0, mark_x1, mark_y1) =
            icon_mark(&window_icon().expect("bundled window icon should decode"));
        let master_mark = [
            mark_x0 as f32 / 256.0,
            mark_y0 as f32 / 256.0,
            mark_x1 as f32 / 256.0,
            mark_y1 as f32 / 256.0,
        ];
        for (edge, master_edge) in rendered_mark.iter().zip(master_mark.iter()) {
            assert!(
                (edge - master_edge).abs() <= 0.02,
                "the macOS app icon mark {rendered_mark:?} drifted from the master icon mark {master_mark:?}"
            );
        }
    }

    #[test]
    fn multicolor_agent_brands_use_polychrome_image_elements() {
        for identity in [
            "Claude Code",
            "Google Gemini",
            "Google Antigravity",
            "OpenCode",
            "Qwen Code",
            "aider",
            "amp-acp",
            "autodev",
            "codebuddy-code",
            "crush",
            "deepseek-harness",
            "dimcode",
            "fast-agent",
            "harn",
            "kimchi",
            "kimi",
            "kiro",
            "minimax-code",
            "omp",
            "openclaw",
            "openhands",
            "qoder",
            "sigit",
            "trae",
        ] {
            let mut icon = agent_brand_icon(identity, gpui::px(16.0), None);
            assert!(
                icon.downcast_mut::<gpui::Img>().is_some(),
                "{identity} must bypass GPUI's monochrome Icon renderer"
            );
        }
    }

    #[test]
    fn monochrome_agent_brands_follow_the_active_theme() {
        let assets = VibexAssets;

        for identity in [
            "auggie",
            "blackbox",
            "cagent",
            "cline",
            "codewhale",
            "command-code",
            "cursor",
            "deepagents",
            "devin",
            "dirac",
            "factory-droid",
            "gitlab-duo",
            "glm-acp-agent",
            "zcode",
            "goose",
            "grok",
            "hermes",
            "jcode",
            "kilo",
            "minion-code",
            "nova",
            "pi",
            "poolside",
            "stakpak",
            "vtcode",
        ] {
            let asset = agent_brand_asset(identity).unwrap();
            assert!(asset.uses_current_color, "{identity}");
            let bytes = assets.load(asset.path).unwrap().unwrap();
            assert!(
                std::str::from_utf8(&bytes)
                    .unwrap()
                    .contains("currentColor"),
                "{identity} must expose a theme-paintable SVG mask"
            );

            let mut icon = agent_brand_icon(identity, gpui::px(16.0), None);
            assert!(
                icon.downcast_mut::<gpui::Img>().is_none(),
                "{identity} must use GPUI's theme-aware Icon renderer"
            );
        }
    }

    #[test]
    fn zcode_uses_the_glm_agent_brand_asset() {
        assert_eq!(
            agent_brand_asset("zcode"),
            agent_brand_asset("glm-acp-agent")
        );
        assert_eq!(
            agent_brand_asset("ZCode ACP Server"),
            agent_brand_asset("glm-acp-agent")
        );
    }

    #[test]
    fn agent_brand_logo_is_optional_for_text_fallbacks() {
        assert!(agent_brand_logo("OpenCode", gpui::px(16.0), None).is_some());
        assert!(agent_brand_logo("custom acp", gpui::px(16.0), None).is_none());
    }

    #[test]
    fn every_catalog_agent_has_a_loadable_brand_asset() {
        let assets = VibexAssets;

        for entry in vibex_core::acp_agent_catalog_entries() {
            let asset = agent_brand_asset(entry.id)
                .unwrap_or_else(|| panic!("{} is missing a brand asset", entry.id));
            assert!(
                assets.load(asset.path).unwrap().is_some(),
                "{} points to an unregistered brand asset: {}",
                entry.id,
                asset.path
            );

            let mut icon = agent_brand_icon(entry.id, gpui::px(16.0), None);
            assert_eq!(
                icon.downcast_mut::<gpui::Img>().is_some(),
                !asset.uses_current_color,
                "{} uses the wrong renderer for its brand asset",
                entry.id
            );
            if !asset.uses_current_color && asset.path.ends_with(".svg") {
                assert!(
                    agent_brand_intrinsic_width(asset.path).is_some(),
                    "{} must rasterize at its requested display size",
                    entry.id
                );
            }
        }
    }

    #[test]
    fn every_builtin_project_logo_asset_is_embedded() {
        let assets = VibexAssets;
        for (path, bytes) in PROJECT_LOGO_ASSETS {
            assert!(assets.load(path).unwrap().is_some(), "{path}");
            assert!(bytes.starts_with(b"<svg"), "{path} should be an SVG");
        }
    }

    #[test]
    fn agent_brand_svgs_rasterize_at_requested_2x_size() {
        let assets = VibexAssets;
        let renderer = gpui::SvgRenderer::new(Arc::new(VibexAssets));

        for identity in [
            "OpenCode",
            "aider",
            "amp-acp",
            "autodev",
            "codebuddy-code",
            "crush",
            "deepseek-harness",
            "crow-cli",
            "dimcode",
            "fast-agent",
            "harn",
            "junie",
            "kimchi",
            "kimi",
            "kiro",
            "minimax-code",
            "mistral-vibe",
            "omp",
            "openclaw",
            "openhands",
            "qoder",
            "sigit",
            "trae",
        ] {
            let asset = agent_brand_asset(identity).unwrap();
            let intrinsic_width = agent_brand_intrinsic_width(asset.path).unwrap();
            let bytes = assets.load(asset.path).unwrap().unwrap();
            let image = renderer
                .render_single_frame(&bytes, 28.0 / f32::from(intrinsic_width))
                .unwrap();

            assert_eq!(u32::from(image.size(0).width), 56, "{identity}");
            assert_eq!(u32::from(image.size(0).height), 56, "{identity}");
        }
    }

    #[test]
    fn model_brands_match_tauri_model_name_detection() {
        let openai = agent_brand_asset("openai");
        assert_eq!(model_brand_asset("gpt-5.5"), openai);
        assert_eq!(model_brand_asset("o3-mini"), openai);
        assert_eq!(
            model_brand_asset("claude-sonnet-4"),
            agent_brand_asset("claude")
        );
        assert_eq!(
            model_brand_asset("gemini-2.5-pro"),
            agent_brand_asset("gemini")
        );
        assert_eq!(model_brand_asset("custom-model"), None);
    }

    #[test]
    fn openrouter_model_keywords_resolve_provider_marks() {
        let expected = |model: &str, path: &str| {
            assert_eq!(
                model_brand_asset(model).map(|asset| asset.path),
                Some(path),
                "{model}"
            );
        };

        expected("hy4-preview", "icons/vibex/model-providers/tencent.svg");
        expected(
            "tencent/hy4-preview",
            "icons/vibex/model-providers/tencent.svg",
        );
        expected(
            "~TENCENT/HY4-PREVIEW",
            "icons/vibex/model-providers/tencent.svg",
        );
        expected("gpt-5", "icons/vibex/openai.svg");
        expected(
            "microsoft/mai-image-2.5",
            "icons/vibex/model-providers/mai.svg",
        );
        expected("opencode-default", "icons/vibex/opencode.svg");
        expected("codex_model_mini", "icons/vibex/openai.svg");

        // Provider-qualified IDs take precedence over shared model keywords.
        expected(
            "deepgram/flux-tts",
            "icons/vibex/model-providers/deepgram.svg",
        );
        expected(
            "deepgram/nova-3",
            "icons/vibex/model-providers/deepgram.svg",
        );
        expected(
            "nvidia/llama-nemotron-rerank-vl-1b-v2",
            "icons/vibex/model-providers/nvidia.svg",
        );
        expected(
            "cohere/rerank-4-pro",
            "icons/vibex/model-providers/cohere.svg",
        );

        // Unqualified IDs retain the catalog's disambiguation rules.
        expected("flux-tts", "icons/vibex/model-providers/deepgram.svg");
        expected("nova-3", "icons/vibex/model-providers/deepgram.svg");
        expected("rerank-4", "icons/vibex/model-providers/cohere.svg");
        expected("llama-nemotron", "icons/vibex/model-providers/nvidia.svg");
    }

    #[test]
    fn model_keyword_matching_requires_a_token_boundary() {
        assert!(model_keyword_matches("gpt-5", "gpt"));
        assert!(model_keyword_matches("flux.2-pro", "flux.2"));
        assert!(!model_keyword_matches("gptish", "gpt"));
        assert!(!model_keyword_matches("notgpt-5", "gpt"));
        assert_eq!(model_brand_asset("gptish"), None);
        assert_eq!(model_brand_asset("vendor/gptish"), None);
        assert_eq!(
            model_brand_asset("vendor/flux-tts").map(|asset| asset.path),
            Some("icons/vibex/model-providers/deepgram.svg")
        );
    }

    #[test]
    fn every_openrouter_brand_rule_points_to_a_registered_asset() {
        let assets = VibexAssets;
        for (provider, asset) in OPENROUTER_PROVIDER_BRANDS {
            assert!(
                assets.load(asset.path).unwrap().is_some(),
                "provider {provider} points to an unregistered asset {}",
                asset.path
            );
        }
        for rule in OPENROUTER_MODEL_BRANDS {
            assert!(
                assets.load(rule.asset.path).unwrap().is_some(),
                "keyword {} points to an unregistered asset {}",
                rule.keyword,
                rule.asset.path
            );
        }
    }

    /// A vendor the catalogue lists wears its mark, including its regions and
    /// its plans.
    ///
    /// A regional host and a plan are separate catalogue entries, so a lookup
    /// that only knew the base vendor left the derived ones showing an initial.
    /// The entry a preset answers for is therefore what decides the mark.
    #[test]
    fn catalogue_vendors_resolve_to_their_brand_mark() {
        for catalog_id in [
            "anthropic",
            "openai",
            "google",
            "deepseek",
            "moonshotai",
            "moonshotai-cn",
            "kimi-code-plan-cn",
            "zhipuai",
            "zai",
            "zhipuai-coding-plan",
            "openrouter",
            "xai",
            "mistral",
            "groq",
            "siliconflow",
            "cohere",
            "togetherai",
            "fireworks-ai",
            "perplexity",
            "cerebras",
            "deepinfra",
            "hyperbolic",
            "nebius",
            "novita-ai",
            "sambanova",
            "minimax",
            "minimax-cn",
            "minimax-coding-plan",
            "alibaba",
            "alibaba-coding-plan-cn",
            "baidu",
            "volcengine",
            "volcengine-coding-plan",
            "tencent",
            "tencent-tokenhub",
            "tencent-coding-plan",
            "iflytek",
            "yi",
            "stepfun",
            "stepfun-ai",
            "stepfun-step-plan",
            "baichuan",
            "upstage",
            "reka",
            "ai21",
            "nvidia",
            "github",
            "aihubmix",
            "vercel",
            "opencode",
            "opencode-go",
            "modelscope",
            "xiaomi",
            "xiaomi-token-plan-cn",
        ] {
            assert!(
                model_brand_icon(catalog_id, gpui::px(16.0), None).is_some(),
                "{catalog_id} must resolve to a bundled mark"
            );
        }
    }

    /// A provider mark is rendered the way its own colours require.
    ///
    /// A brand whose mark is its colour (Gemini's four, MiniMax's pink) must be
    /// drawn as it is, or it stops being that brand. A mark that is a
    /// near-black or white silhouette must paint with the theme, or it
    /// disappears on one of the two surfaces. So the table has to agree with
    /// the file rather than pick one rule for everything.
    #[test]
    fn every_provider_mark_is_rendered_the_way_its_colours_require() {
        for (provider, asset) in OPENROUTER_PROVIDER_BRANDS {
            let source = bundled_gpui_font_assets()
                .into_iter()
                .chain(VIBEX_ASSETS.iter().copied())
                .chain(PROJECT_LOGO_ASSETS.iter().copied())
                .chain(FILE_INTEGRATION_ASSETS.iter().copied())
                .chain(AGENT_BRAND_ASSETS.iter().copied())
                .chain(MODEL_PROVIDER_ASSETS.iter().copied())
                .find(|(path, _)| *path == asset.path)
                .map(|(_, bytes)| bytes)
                .unwrap_or_else(|| {
                    panic!("{provider} points at an unregistered asset {}", asset.path)
                });
            let source = std::str::from_utf8(source).expect("a provider mark is UTF-8");

            let paints_with_theme = asset.uses_current_color;
            let carries_colour = source.contains("fill=\"#");
            assert!(
                paints_with_theme || carries_colour,
                "{provider} would paint nothing: no theme mask and no colour"
            );
            if paints_with_theme {
                assert!(
                    source.contains("currentColor"),
                    "{provider} is drawn with the theme but its file has no mask"
                );
            }
        }
    }

    /// A mark must be visible on both surfaces, not merely painted.
    ///
    /// The renderer test above proves a file is drawn the way its colours
    /// require. This one proves the result reads: a white glyph on a black
    /// plate has its own contrast on a dark surface and none on a light one, so
    /// a plate that is nearly black must not rely on a near-white glyph being
    /// visible. A mark like that has to be a bare silhouette painted with the
    /// theme instead.
    #[test]
    fn no_provider_mark_relies_on_a_white_glyph_over_its_own_dark_plate() {
        fn luminance(hex: &str) -> Option<f32> {
            let hex = hex.trim_start_matches('#');
            let expanded = match hex.len() {
                3 => hex.chars().flat_map(|c| [c, c]).collect::<String>(),
                6 => hex.to_string(),
                _ => return None,
            };
            let channel = |i: usize| {
                u8::from_str_radix(&expanded[i..i + 2], 16)
                    .ok()
                    .map(|v| v as f32 / 255.0)
            };
            let (r, g, b) = (channel(0)?, channel(2)?, channel(4)?);
            let linear = |c: f32| {
                if c <= 0.03928 {
                    c / 12.92
                } else {
                    ((c + 0.055) / 1.055).powf(2.4)
                }
            };
            Some(0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b))
        }

        for (provider, asset) in OPENROUTER_PROVIDER_BRANDS {
            if asset.uses_current_color {
                continue;
            }
            let source = bundled_gpui_font_assets()
                .into_iter()
                .chain(VIBEX_ASSETS.iter().copied())
                .chain(PROJECT_LOGO_ASSETS.iter().copied())
                .chain(FILE_INTEGRATION_ASSETS.iter().copied())
                .chain(AGENT_BRAND_ASSETS.iter().copied())
                .chain(MODEL_PROVIDER_ASSETS.iter().copied())
                .find(|(path, _)| *path == asset.path)
                .map(|(_, bytes)| bytes)
                .expect("a provider mark is registered");
            let source = std::str::from_utf8(source).expect("a provider mark is UTF-8");

            // Every colour the file paints, wherever it is declared: a plate
            // may carry its fill on the shape itself rather than on a (rect).
            let shades = source
                .split("fill=\"#")
                .skip(1)
                .filter_map(|tail| tail.split('"').next())
                .filter_map(luminance)
                .collect::<Vec<_>>();
            if shades.is_empty() {
                continue;
            }
            let darkest = shades.iter().copied().reduce(f32::min).unwrap_or(1.0);
            let lightest = shades.iter().copied().fold(0.0_f32, f32::max);
            // What makes a mark vanish on a light surface is a filled plate:
            // a shape that covers the whole viewBox. A dark drawing with light
            // highlights (`aion-labs`' statue) is a picture, and its dark parts
            // are the subject rather than a background, so it reads.
            let plate = source.split("<rect").skip(1).any(|rect| {
                rect.split('>').next().is_some_and(|attrs| {
                    attrs.contains("fill=\"#")
                        && !attrs.contains("x=")
                        && !attrs.contains("y=")
                        // A plate may omit its own size and let the viewBox
                        // size it, so a fixed width is not required.
                        && !attrs.contains("width=\"2")
                })
            });
            assert!(
                !(plate && darkest < 0.03 && lightest > 0.85),
                "{provider} paints a light glyph on its own dark plate, so it vanishes on a \
                 light surface; draw it as a theme silhouette instead"
            );
        }
    }

    /// A keyword matches a whole segment, so one entry cannot claim another's
    /// name by accident.
    #[test]
    fn a_brand_keyword_does_not_match_inside_another_word() {
        assert!(model_keyword_matches("xai", "xai"));
        assert!(!model_keyword_matches("xaiver", "xai"));
        assert!(model_keyword_matches("claude-sonnet-4-5", "claude"));
        assert!(!model_keyword_matches("metaverse", "meta"));
    }

    #[test]
    fn model_provider_svgs_are_path_based_and_rasterizable() {
        let assets = VibexAssets;
        let renderer = gpui::SvgRenderer::new(Arc::new(VibexAssets));

        // A count, not a claim about which marks exist: the table grows as a
        // vendor's logo is added, and this test's subject is that every entry
        // is a rasterizable vector rather than a count.
        assert_eq!(MODEL_PROVIDER_ASSETS.len(), 96);
        for (path, bytes) in MODEL_PROVIDER_ASSETS {
            let source = std::str::from_utf8(bytes).expect("provider SVG should be UTF-8");
            assert!(source.contains("<svg"), "{path} should be an SVG");
            assert!(
                source.contains("<path"),
                "{path} should contain vector paths"
            );
            assert!(
                !source.contains("<image"),
                "{path} must not embed a raster image"
            );
            assert!(
                !source.contains("data:image"),
                "{path} must not contain a data URI"
            );
            assert!(assets.load(path).unwrap().is_some(), "{path}");

            let image = renderer
                .render_single_frame(bytes, 1.0)
                .unwrap_or_else(|error| panic!("{path} failed to rasterize: {error}"));
            assert!(u32::from(image.size(0).width) > 0, "{path} has no width");
            assert!(u32::from(image.size(0).height) > 0, "{path} has no height");
        }
    }

    #[test]
    fn open_tool_brands_cover_every_detected_desktop_tool() {
        for tool_id in [
            "vscode",
            "vscode_insiders",
            "cursor",
            "windsurf",
            "zed",
            "intellij",
            "webstorm",
            "pycharm",
            "goland",
            "rustrover",
            "clion",
            "phpstorm",
            "rider",
            "fleet",
            "sublime_text",
            "xcode",
        ] {
            assert!(
                open_tool_brand_asset(tool_id).is_some(),
                "missing {tool_id}"
            );
        }
        assert_eq!(open_tool_brand_asset("unknown"), None);
    }

    #[test]
    fn multicolor_open_tool_brands_bypass_the_icon_mask() {
        for tool_id in ["vscode", "intellij", "clion", "xcode"] {
            let mut icon = open_tool_brand_icon(tool_id, gpui::px(16.0), gpui::black()).unwrap();
            assert!(
                icon.downcast_mut::<gpui::Img>().is_some(),
                "{tool_id} must preserve its embedded colors"
            );
        }
        for tool_id in ["cursor", "windsurf", "zed"] {
            let mut icon = open_tool_brand_icon(tool_id, gpui::px(16.0), gpui::black()).unwrap();
            assert!(icon.downcast_mut::<gpui::Img>().is_none());
        }
    }

    #[test]
    fn bundled_font_and_notice_are_bounded_and_identified() {
        let report = asset_report();
        assert_eq!(report.family, "Inter Variable");
        assert_eq!(report.font_count, 2);
        assert!(report.font_sha256.iter().all(|hash| hash.len() == 64));
        assert_eq!(report.notice_sha256.len(), 64);
        assert!(INTER_OFL_NOTICE.contains("SIL OPEN FONT LICENSE"));
    }

    /// Every full-width character the CJK face covers advances a full em.
    ///
    /// Upstream WenQuanYi Micro Hei 0.2.0-beta declares 256/2048 em for 11,390
    /// glyphs whose outlines are an em wide: every modern Hangul syllable, the
    /// covered extension-A ideographs and 218 compatibility ideographs.
    /// HarfBuzz honours the advance, so Korean text drawn with that face lays
    /// every syllable on top of the next — the whole label becomes one smear,
    /// and no layout work downstream can see it, because the glyphs are placed
    /// exactly where the font says. The bundled TTC is patched for that (see
    /// its `MODIFICATIONS.txt`); this keeps a font refresh from silently
    /// reinstating the defect.
    ///
    /// The scan is by character class rather than by outline width on purpose:
    /// a wide outline at a proportional advance is correct for a Greek letter
    /// with a diacritic, while every code point in these ranges is a character
    /// that must occupy one em in any CJK face.
    #[test]
    fn every_full_width_character_advances_a_full_em() {
        let faces = ttf_parser::fonts_in_collection(WQY_MICROHEI).unwrap_or(1);
        assert_eq!(faces, 2, "the CJK asset is the two-face Micro Hei TTC");
        for index in 0..faces {
            let face = ttf_parser::Face::parse(WQY_MICROHEI, index)
                .unwrap_or_else(|error| panic!("face {index} does not parse: {error}"));
            let em = f32::from(face.units_per_em());
            let mut checked = 0;
            for (first, last) in [
                (0x3000, 0x303F), // CJK symbols and punctuation
                (0x3041, 0x30FA), // hiragana and katakana
                (0x3400, 0x4DBF), // CJK extension A
                (0x4E00, 0x9FFF), // CJK unified ideographs
                (0xAC00, 0xD7A3), // Hangul syllables
                (0xF900, 0xFAFF), // CJK compatibility ideographs
                (0xFF01, 0xFF60), // fullwidth forms
            ] {
                for code_point in first..=last {
                    let character = char::from_u32(code_point).unwrap();
                    let Some(glyph) = face.glyph_index(character) else {
                        continue;
                    };
                    let advance = face.glyph_hor_advance(glyph).unwrap_or(0);
                    assert_eq!(
                        f32::from(advance),
                        em,
                        "face {index} renders U+{code_point:04X} ({character}) at {advance} of \
                         {em}; full-width characters must advance a full em"
                    );
                    checked += 1;
                }
            }
            assert!(
                checked > 30_000,
                "face {index} only covers {checked} full-width characters; the CJK coverage is gone"
            );
        }
    }

    /// The Korean syllables the UI actually renders land on whole-em advances.
    ///
    /// The scan above works per code point; this names the characters a Korean
    /// reader sees first, so a face that kept its outlines but lost the Hangul
    /// mapping still fails.
    #[test]
    fn korean_syllables_resolve_to_full_width_advances() {
        let face = ttf_parser::Face::parse(WQY_MICROHEI, 0).expect("the CJK face parses");
        let em = f32::from(face.units_per_em());
        for syllable in ["한", "국", "어", "설", "정", "변", "경", "취", "소"] {
            let character = syllable.chars().next().unwrap();
            let glyph = face
                .glyph_index(character)
                .unwrap_or_else(|| panic!("the CJK face has no glyph for {syllable}"));
            let advance = face.glyph_hor_advance(glyph).unwrap();
            assert_eq!(
                f32::from(advance),
                em,
                "{syllable} advances {advance} of {em}; Korean text would overlap"
            );
        }
    }

    #[test]
    fn load_brand_svg_markup_recovers_from_poisoned_cache_mutex() {
        let cache = brand_svg_markup_cache();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = cache.lock().unwrap_or_else(|e| e.into_inner());
            panic!("intentional poison for brand svg cache recovery test");
        }));
        assert!(cache.is_poisoned());

        let first = load_brand_svg_markup("icons/vibex/openai.svg")
            .expect("brand SVG should load after cache poison");
        let second = load_brand_svg_markup("icons/vibex/openai.svg")
            .expect("cached brand SVG should resolve after poison");
        assert!(first.contains("<svg"));
        assert!(Arc::ptr_eq(&first, &second));
    }

    #[test]
    fn bundled_fonts_share_a_single_static_rodata_slice() {
        let assets = VibexAssets;
        for (path, expected) in [
            ("fonts/wqy-microhei/wqy-microhei.ttc", WQY_MICROHEI),
            (
                "fonts/ibm-plex-sans/IBMPlexSans-Regular.ttf",
                IBM_PLEX_SANS_REGULAR,
            ),
            ("fonts/lilex/Lilex-Regular.ttf", LILEX_REGULAR),
            (
                "fonts/nerd-symbols/SymbolsNerdFontMono-Regular.ttf",
                SYMBOLS_NERD_FONT,
            ),
        ] {
            let loaded = assets
                .load(path)
                .expect("font asset lookup should not fail")
                .expect("bundled font should exist");
            assert!(
                std::ptr::eq(loaded.as_ptr(), expected.as_ptr()) && loaded.len() == expected.len(),
                "{path} should borrow the same static slice as its backing symbol"
            );
        }
    }

    #[test]
    fn bundled_font_payloads_skip_directwrite_unsupported_formats_on_windows() {
        let windows_fonts = bundled_font_payloads_for_target(true, false);
        assert_eq!(windows_fonts.len(), 9);
        assert!(
            !windows_fonts.iter().any(|blob| {
                std::ptr::eq(blob.as_ptr(), INTER_LATIN.as_ptr())
                    || std::ptr::eq(blob.as_ptr(), INTER_LATIN_EXT.as_ptr())
                    || std::ptr::eq(blob.as_ptr(), WQY_MICROHEI.as_ptr())
            }),
            "Windows font batch must skip WOFF2 and TTC payloads rejected by DirectWrite"
        );
        assert!(
            windows_fonts
                .iter()
                .any(|blob| std::ptr::eq(blob.as_ptr(), SYMBOLS_NERD_FONT.as_ptr())),
            "Windows font batch must keep Symbols Nerd Font Mono"
        );

        let macos_fonts = bundled_font_payloads_for_target(false, false);
        assert_eq!(macos_fonts.len(), 12);

        let linux_fonts = bundled_font_payloads_for_target(false, true);
        assert_eq!(linux_fonts.len(), 4);
    }
}
