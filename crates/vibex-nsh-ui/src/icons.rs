//! Crisp monochrome Lucide-style SVG icons and shared `vibex-brands` logo
//! slots for Vibex Native Shell (`nsh`) surfaces.
//!
//! Uses `stroke-width="2.1"` on a 24x24 viewBox and should be rendered at even
//! integer sizes (`12px` / `14px` / `16px`) with `flex_shrink_0()` for sharp
//! rasterization across HiDPI and 1x displays.

use nsh_core::{element::ImageSrc, prelude::*};

fn make(body: &str) -> ImageSrc {
    let markup = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round">{body}</svg>"#
    );
    ImageSrc::svg_markup(&markup)
}

fn make_filled(body: &str) -> ImageSrc {
    let markup = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="currentColor" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round">{body}</svg>"#
    );
    ImageSrc::svg_markup(&markup)
}

// ---------------------------------------------------------------------------
// Navigation & Section Icons
// ---------------------------------------------------------------------------

pub fn settings_2() -> ImageSrc {
    make(
        r#"<path d="M20 7h-9"/><path d="M14 17H5"/><circle cx="17" cy="17" r="3"/><circle cx="7" cy="7" r="3"/>"#,
    )
}

pub fn sliders() -> ImageSrc {
    settings_2()
}

/// Iconify `codicon:extensions` mark for Config Center entries.
pub fn codicon_extensions() -> ImageSrc {
    ImageSrc::svg_markup(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><path fill="currentColor" d="M15 4.957c0-.37-.144-.716-.405-.977L12.01 1.392c-.522-.523-1.431-.523-1.953 0L8 3.452v-.129c0-.772-.628-1.401-1.4-1.401H2.4c-.772 0-1.4.629-1.4 1.401V13.6c0 .77.628 1.4 1.4 1.4h10.267c.771 0 1.4-.629 1.4-1.401V9.395c0-.772-.629-1.401-1.4-1.401h-.13l2.058-2.059c.26-.26.405-.609.405-.978M2.4 2.855h4.2c.257 0 .467.21.467.467v4.671H1.933v-4.67c0-.259.21-.468.467-.468m-.467 10.743v-4.67h5.134v5.137H2.4a.47.47 0 0 1-.467-.467m11.2-4.204v4.204c0 .257-.21.467-.466.467H8V8.927h4.667c.256 0 .466.21.466.467M8 7.993v-1.53l1.529 1.53zm5.935-2.72l-2.586 2.59a.456.456 0 0 1-.633 0L8.13 5.272a.445.445 0 0 1 0-.632l2.586-2.588a.444.444 0 0 1 .633 0l2.586 2.588a.445.445 0 0 1 0 .632"/></svg>"#,
    )
}

/// Iconify `mdi:speedometer` mark for Usage Statistics entries.
pub fn mdi_speedometer() -> ImageSrc {
    ImageSrc::svg_markup(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path fill="currentColor" d="M12 16a3 3 0 0 1-3-3c0-1.12.61-2.1 1.5-2.61l9.71-5.62l-5.53 9.58c-.5.98-1.51 1.65-2.68 1.65m0-13c1.81 0 3.5.5 4.97 1.32l-2.1 1.21C14 5.19 13 5 12 5a8 8 0 0 0-8 8c0 2.21.89 4.21 2.34 5.65h.01c.39.39.39 1.02 0 1.41s-1.03.39-1.42.01A9.97 9.97 0 0 1 2 13A10 10 0 0 1 12 3m10 10c0 2.76-1.12 5.26-2.93 7.07c-.39.38-1.02.38-1.41-.01a.996.996 0 0 1 0-1.41A7.95 7.95 0 0 0 20 13c0-1-.19-2-.54-2.9L20.67 8C21.5 9.5 22 11.18 22 13"/></svg>"#,
    )
}

pub fn palette() -> ImageSrc {
    make(
        r#"<circle cx="13.5" cy="6.5" r=".5" fill="currentColor"/><circle cx="17.5" cy="10.5" r=".5" fill="currentColor"/><circle cx="8.5" cy="7.5" r=".5" fill="currentColor"/><circle cx="6.5" cy="12.5" r=".5" fill="currentColor"/><path d="M12 2C6.5 2 2 6.5 2 12s4.5 10 10 10c.926 0 1.648-.746 1.648-1.688 0-.437-.18-.835-.437-1.125-.29-.289-.438-.652-.438-1.125a1.64 1.64 0 0 1 1.668-1.668h1.996c3.051 0 5.555-2.503 5.555-5.554C21.965 6.012 17.461 2 12 2z"/>"#,
    )
}

pub fn keyboard() -> ImageSrc {
    make(
        r#"<rect width="20" height="16" x="2" y="4" rx="2"/><path d="M6 8h.01"/><path d="M10 8h.01"/><path d="M14 8h.01"/><path d="M18 8h.01"/><path d="M8 12h.01"/><path d="M12 12h.01"/><path d="M16 12h.01"/><path d="M7 16h10"/>"#,
    )
}

pub fn layout_dashboard() -> ImageSrc {
    make(
        r#"<rect width="7" height="9" x="3" y="3" rx="1"/><rect width="7" height="5" x="14" y="3" rx="1"/><rect width="7" height="9" x="14" y="12" rx="1"/><rect width="7" height="5" x="3" y="16" rx="1"/>"#,
    )
}

pub fn bot() -> ImageSrc {
    make(
        r#"<path d="M12 8V4H8"/><rect width="16" height="12" x="4" y="8" rx="2"/><path d="M2 14h2"/><path d="M20 14h2"/><path d="M15 13v2"/><path d="M9 13v2"/>"#,
    )
}

pub fn git_branch() -> ImageSrc {
    make(
        r#"<line x1="6" x2="6" y1="3" y2="15"/><circle cx="18" cy="6" r="3"/><circle cx="6" cy="18" r="3"/><path d="M18 9a9 9 0 0 1-9 9"/>"#,
    )
}

pub fn archive() -> ImageSrc {
    make(
        r#"<rect width="20" height="5" x="2" y="3" rx="1"/><path d="M4 8v11a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8"/><path d="M10 12h4"/>"#,
    )
}

pub fn sparkles() -> ImageSrc {
    make(
        r#"<path d="M9.937 15.5A2 2 0 0 0 8.5 14.063l-6.135-1.582a.5.5 0 0 1 0-.962L8.5 9.936A2 2 0 0 0 9.937 8.5l1.582-6.135a.5.5 0 0 1 .963 0L14.063 8.5A2 2 0 0 0 15.5 9.937l6.135 1.581a.5.5 0 0 1 0 .964L15.5 14.063a2 2 0 0 0-1.437 1.437l-1.582 6.135a.5.5 0 0 1-.963 0z"/><path d="M20 3v4"/><path d="M22 5h-4"/><path d="M4 17v2"/><path d="M5 18H3"/>"#,
    )
}

pub fn square_terminal() -> ImageSrc {
    make(
        r#"<path d="m7 11 2-2-2-2"/><path d="M11 13h4"/><rect width="18" height="18" x="3" y="3" rx="2" ry="2"/>"#,
    )
}

pub fn terminal() -> ImageSrc {
    make(r#"<polyline points="4 17 10 11 4 5"/><line x1="12" x2="20" y1="19" y2="19"/>"#)
}

pub fn globe() -> ImageSrc {
    make(
        r#"<circle cx="12" cy="12" r="10"/><path d="M12 2a14.5 14.5 0 0 0 0 20 14.5 14.5 0 0 0 0-20"/><path d="M2 12h20"/>"#,
    )
}

pub fn monitor() -> ImageSrc {
    make(
        r#"<rect width="20" height="14" x="2" y="3" rx="2"/><line x1="8" x2="16" y1="21" y2="21"/><line x1="12" x2="12" y1="17" y2="21"/>"#,
    )
}

pub fn server() -> ImageSrc {
    make(
        r#"<rect width="20" height="8" x="2" y="2" rx="2" ry="2"/><rect width="20" height="8" x="2" y="14" rx="2" ry="2"/><line x1="6" x2="6.01" y1="6" y2="6"/><line x1="6" x2="6.01" y1="18" y2="18"/>"#,
    )
}

pub fn smartphone() -> ImageSrc {
    make(r#"<rect width="14" height="20" x="5" y="2" rx="2" ry="2"/><path d="M12 18h.01"/>"#)
}

pub fn network() -> ImageSrc {
    make(
        r#"<rect x="16" y="16" width="6" height="6" rx="1"/><rect x="2" y="16" width="6" height="6" rx="1"/><rect x="9" y="2" width="6" height="6" rx="1"/><path d="M5 16v-3a1 1 0 0 1 1-1h12a1 1 0 0 1 1 1v3"/><path d="M12 12V8"/>"#,
    )
}

pub fn key_round() -> ImageSrc {
    make(
        r#"<path d="M2.586 17.414A2 2 0 0 0 2 18.828V21a1 1 0 0 0 1 1h3a1 1 0 0 0 1-1v-1a1 1 0 0 1 1-1h1a1 1 0 0 0 1-1v-1a1 1 0 0 1 1-1h.172a2 2 0 0 0 1.414-.586l.814-.814a6.5 6.5 0 1 0-4-4z"/><circle cx="16.5" cy="7.5" r=".5" fill="currentColor"/>"#,
    )
}

pub fn message_circle() -> ImageSrc {
    make(r#"<path d="M7.9 20A9 9 0 1 0 4 16.1L2 22Z"/>"#)
}

pub fn hard_drive() -> ImageSrc {
    make(
        r#"<line x1="22" x2="2" y1="12" y2="12"/><path d="M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z"/><line x1="6" x2="6.01" y1="16" y2="16"/><line x1="10" x2="10.01" y1="16" y2="16"/>"#,
    )
}

pub fn database() -> ImageSrc {
    make(
        r#"<ellipse cx="12" cy="5" rx="9" ry="3"/><path d="M3 5V19A9 3 0 0 0 21 19V5"/><path d="M3 12A9 3 0 0 0 21 12"/>"#,
    )
}

pub fn package() -> ImageSrc {
    make(
        r#"<path d="M11 21.73a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16V8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73z"/><path d="M12 22V12"/><path d="m3.3 7 7.703 4.734a2 2 0 0 0 1.994 0L20.7 7"/>"#,
    )
}

/// Extension puzzle outline icon (`famicons:extension-puzzle-outline`, MIT).
pub fn extension_puzzle() -> ImageSrc {
    ImageSrc::svg_markup(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 512 512" fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="32"><path d="M413.66 246.1H386a2 2 0 0 1-2-2v-77.24A38.86 38.86 0 0 0 345.14 128H267.9a2 2 0 0 1-2-2V98.34c0-27.14-21.5-49.86-48.64-50.33a49.53 49.53 0 0 0-50.4 49.51V126a2 2 0 0 1-2 2H87.62A39.74 39.74 0 0 0 48 167.62V238a2 2 0 0 0 2 2h26.91c29.37 0 53.68 25.48 54.09 54.85c.42 29.87-23.51 57.15-53.29 57.15H50a2 2 0 0 0-2 2v70.38A39.74 39.74 0 0 0 87.62 464H158a2 2 0 0 0 2-2v-20.93c0-30.28 24.75-56.35 55-57.06c30.1-.7 57 20.31 57 50.28V462a2 2 0 0 0 2 2h71.14A38.86 38.86 0 0 0 384 425.14v-78a2 2 0 0 1 2-2h28.48c27.63 0 49.52-22.67 49.52-50.4s-23.2-48.64-50.34-48.64"/></svg>"#,
    )
}

pub fn file_text() -> ImageSrc {
    make(
        r#"<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/><path d="M10 9H8"/><path d="M16 13H8"/><path d="M16 17H8"/>"#,
    )
}

pub fn book_open() -> ImageSrc {
    make(
        r#"<path d="M12 7v14"/><path d="M3 18a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1h5a4 4 0 0 1 4 4 4 4 0 0 1 4-4h5a1 1 0 0 1 1 1v13a1 1 0 0 1-1 1h-6a3 3 0 0 0-3 3 3 3 0 0 0-3-3z"/>"#,
    )
}

pub fn folder() -> ImageSrc {
    make(
        r#"<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>"#,
    )
}

pub fn cpu() -> ImageSrc {
    make(
        r#"<rect width="16" height="16" x="4" y="4" rx="2"/><rect width="6" height="6" x="9" y="9" rx="1"/><path d="M15 2v2"/><path d="M15 20v2"/><path d="M2 15h2"/><path d="M2 9h2"/><path d="M20 15h2"/><path d="M20 9h2"/><path d="M9 2v2"/><path d="M9 20v2"/>"#,
    )
}

pub fn plug() -> ImageSrc {
    make(
        r#"<path d="M12 22v-5"/><path d="M9 8V2"/><path d="M15 8V2"/><path d="M18 8v5a4 4 0 0 1-4 4h-4a4 4 0 0 1-4-4V8Z"/>"#,
    )
}

pub fn webhook() -> ImageSrc {
    make(
        r#"<path d="M18 16.98h-5.99c-1.1 0-1.95.94-2.48 1.9A4 4 0 0 1 2 17c.01-.7.2-1.4.57-2"/><path d="m6 17 3.13-5.78c.53-.97.1-2.18-.5-3.1a4 4 0 1 1 6.89-4.06"/><path d="m12 6 3.13 5.73C15.66 12.7 16.9 13 18 13a4 4 0 0 1 0 8"/>"#,
    )
}

pub fn route() -> ImageSrc {
    make(
        r#"<circle cx="6" cy="19" r="3"/><path d="M9 19h8.5a3.5 3.5 0 0 0 0-7h-11a3.5 3.5 0 0 1 0-7H15"/><circle cx="18" cy="5" r="3"/>"#,
    )
}

pub fn activity() -> ImageSrc {
    make(
        r#"<path d="M22 12h-2.48a2 2 0 0 0-1.93 1.46l-2.35 8.36a.25.25 0 0 1-.48 0L9.24 2.18a.25.25 0 0 0-.48 0l-2.35 8.36A2 2 0 0 1 4.49 12H2"/>"#,
    )
}

pub fn bar_chart() -> ImageSrc {
    make(r#"<path d="M3 3v18h18"/><path d="M18 17V9"/><path d="M13 17V5"/><path d="M8 17v-3"/>"#)
}

pub fn layers() -> ImageSrc {
    make(
        r#"<polygon points="12 2 2 7 12 12 22 7 12 2"/><polyline points="2 17 12 22 22 17"/><polyline points="2 12 12 17 22 12"/>"#,
    )
}

pub fn info() -> ImageSrc {
    make(r#"<circle cx="12" cy="12" r="10"/><path d="M12 16v-4"/><path d="M12 8h.01"/>"#)
}

// ---------------------------------------------------------------------------
// Inline Control, Action, Status & Table Icons
// ---------------------------------------------------------------------------

pub fn search() -> ImageSrc {
    make(r#"<circle cx="11" cy="11" r="7.5"/><path d="m20 20-3.8-3.8"/>"#)
}

pub fn x_mark() -> ImageSrc {
    make(r#"<path d="M18 6 6 18"/><path d="m6 6 12 12"/>"#)
}

pub fn check() -> ImageSrc {
    make(r#"<path d="M20 6 9 17l-5-5"/>"#)
}

pub fn chevron_down() -> ImageSrc {
    make(r#"<path d="m6 9 6 6 6-6"/>"#)
}

pub fn chevron_up() -> ImageSrc {
    make(r#"<path d="m18 15-6-6-6 6"/>"#)
}

pub fn chevron_right() -> ImageSrc {
    make(r#"<path d="m9 18 6-6-6-6"/>"#)
}

pub fn chevron_left() -> ImageSrc {
    make(r#"<path d="m15 18-6-6 6-6"/>"#)
}

pub fn arrow_up() -> ImageSrc {
    make(r#"<path d="m5 12 7-7 7 7"/><path d="M12 19V5"/>"#)
}

pub fn arrow_down() -> ImageSrc {
    make(r#"<path d="M12 5v14"/><path d="m19 12-7 7-7-7"/>"#)
}

pub fn arrow_up_down() -> ImageSrc {
    make(
        r#"<path d="m21 16-4 4-4-4"/><path d="M17 20V4"/><path d="m3 8 4-4 4 4"/><path d="M7 4v16"/>"#,
    )
}

pub fn grip_vertical() -> ImageSrc {
    make(
        r#"<circle cx="9" cy="12" r="1"/><circle cx="9" cy="5" r="1"/><circle cx="9" cy="19" r="1"/><circle cx="15" cy="12" r="1"/><circle cx="15" cy="5" r="1"/><circle cx="15" cy="19" r="1"/>"#,
    )
}

pub fn plus() -> ImageSrc {
    make(r#"<path d="M5 12h14"/><path d="M12 5v14"/>"#)
}

pub fn minus() -> ImageSrc {
    make(r#"<path d="M5 12h14"/>"#)
}

pub fn refresh() -> ImageSrc {
    make(r#"<path d="M21 12a9 9 0 1 1-2.64-6.36"/><path d="M21 3v6h-6"/>"#)
}

pub fn rotate_ccw() -> ImageSrc {
    make(r#"<path d="M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"/><path d="M3 3v5h5"/>"#)
}

pub fn rotate_cw() -> ImageSrc {
    make(r#"<path d="M21 12a9 9 0 1 1-9-9c2.52 0 4.93 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/>"#)
}

/// Iconify `vscode-icons:file-type-word` polychrome mark.
pub fn file_type_word() -> ImageSrc {
    ImageSrc::svg_markup(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32"><defs><linearGradient id="vscodeWordGrad" x1="4.494" x2="13.832" y1="-1712.086" y2="-1695.914" gradientTransform="translate(0 1720)" gradientUnits="userSpaceOnUse"><stop offset="0" stop-color="#2368c4"/><stop offset=".5" stop-color="#1a5dbe"/><stop offset="1" stop-color="#1146ac"/></linearGradient></defs><path fill="#41a5ee" d="M28.806 3H9.705a1.19 1.19 0 0 0-1.193 1.191V9.5l11.069 3.25L30 9.5V4.191A1.19 1.19 0 0 0 28.806 3"/><path fill="#2b7cd3" d="M30 9.5H8.512V16l11.069 1.95L30 16Z"/><path fill="#185abd" d="M8.512 16v6.5l10.418 1.3L30 22.5V16Z"/><path fill="#103f91" d="M9.705 29h19.1A1.19 1.19 0 0 0 30 27.809V22.5H8.512v5.309A1.19 1.19 0 0 0 9.705 29"/><path d="M16.434 8.2H8.512v16.25h7.922a1.2 1.2 0 0 0 1.194-1.191V9.391A1.2 1.2 0 0 0 16.434 8.2" opacity=".1"/><path d="M15.783 8.85H8.512V25.1h7.271a1.2 1.2 0 0 0 1.194-1.191V10.041a1.2 1.2 0 0 0-1.194-1.191" opacity=".2"/><path d="M15.783 8.85H8.512V23.8h7.271a1.2 1.2 0 0 0 1.194-1.191V10.041a1.2 1.2 0 0 0-1.194-1.191" opacity=".2"/><path d="M15.132 8.85h-6.62V23.8h6.62a1.2 1.2 0 0 0 1.194-1.191V10.041a1.2 1.2 0 0 0-1.194-1.191" opacity=".2"/><path fill="url(#vscodeWordGrad)" d="M3.194 8.85h11.938a1.193 1.193 0 0 1 1.194 1.191v11.918a1.193 1.193 0 0 1-1.194 1.191H3.194A1.19 1.19 0 0 1 2 21.959V10.041A1.19 1.19 0 0 1 3.194 8.85"/><path fill="#fff" d="M6.9 17.988q.035.276.046.481h.028q.015-.195.065-.47c.05-.275.062-.338.089-.465l1.255-5.407h1.624l1.3 5.326a8 8 0 0 1 .162 1h.022a8 8 0 0 1 .135-.975l1.039-5.358h1.477l-1.824 7.748h-1.727l-1.237-5.126q-.054-.222-.122-.578t-.084-.52h-.021q-.021.189-.084.561t-.1.552L7.78 19.871H6.024L4.19 12.127h1.5l1.131 5.418a5 5 0 0 1 .079.443"/></svg>"##,
    )
}

/// Iconify `vscode-icons:file-type-excel` polychrome mark.
pub fn file_type_excel() -> ImageSrc {
    ImageSrc::svg_markup(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32"><defs><linearGradient id="vscodeExcelGrad" x1="4.494" x2="13.832" y1="-2092.086" y2="-2075.914" gradientTransform="translate(0 2100)" gradientUnits="userSpaceOnUse"><stop offset="0" stop-color="#18884f"/><stop offset=".5" stop-color="#117e43"/><stop offset="1" stop-color="#0b6631"/></linearGradient></defs><path fill="#185c37" d="M19.581 15.35L8.512 13.4v14.409A1.19 1.19 0 0 0 9.705 29h19.1A1.19 1.19 0 0 0 30 27.809V22.5Z"/><path fill="#21a366" d="M19.581 3H9.705a1.19 1.19 0 0 0-1.193 1.191V9.5L19.581 16l5.861 1.95L30 16V9.5Z"/><path fill="#107c41" d="M8.512 9.5h11.069V16H8.512Z"/><path d="M16.434 8.2H8.512v16.25h7.922a1.2 1.2 0 0 0 1.194-1.191V9.391A1.2 1.2 0 0 0 16.434 8.2" opacity=".1"/><path d="M15.783 8.85H8.512V25.1h7.271a1.2 1.2 0 0 0 1.194-1.191V10.041a1.2 1.2 0 0 0-1.194-1.191" opacity=".2"/><path d="M15.783 8.85H8.512V23.8h7.271a1.2 1.2 0 0 0 1.194-1.191V10.041a1.2 1.2 0 0 0-1.194-1.191" opacity=".2"/><path d="M15.132 8.85h-6.62V23.8h6.62a1.2 1.2 0 0 0 1.194-1.191V10.041a1.2 1.2 0 0 0-1.194-1.191" opacity=".2"/><path fill="url(#vscodeExcelGrad)" d="M3.194 8.85h11.938a1.193 1.193 0 0 1 1.194 1.191v11.918a1.193 1.193 0 0 1-1.194 1.191H3.194A1.19 1.19 0 0 1 2 21.959V10.041A1.19 1.19 0 0 1 3.194 8.85"/><path fill="#fff" d="m5.7 19.873l2.511-3.884l-2.3-3.862h1.847L9.013 14.6c.116.234.2.408.238.524h.017q.123-.281.26-.546l1.342-2.447h1.7l-2.359 3.84l2.419 3.905h-1.809l-1.45-2.711A2.4 2.4 0 0 1 9.2 16.8h-.024a1.7 1.7 0 0 1-.168.351l-1.493 2.722Z"/><path fill="#33c481" d="M28.806 3h-9.225v6.5H30V4.191A1.19 1.19 0 0 0 28.806 3"/><path fill="#107c41" d="M19.581 16H30v6.5H19.581Z"/></svg>"##,
    )
}

/// Iconify `vscode-icons:file-type-powerpoint` polychrome mark.
pub fn file_type_powerpoint() -> ImageSrc {
    ImageSrc::svg_markup(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32"><defs><linearGradient id="vscodePptGrad" x1="4.494" x2="13.832" y1="-1748.086" y2="-1731.914" gradientTransform="translate(0 1756)" gradientUnits="userSpaceOnUse"><stop offset="0" stop-color="#ca4c28"/><stop offset=".5" stop-color="#c5401e"/><stop offset="1" stop-color="#b62f14"/></linearGradient></defs><path fill="#ed6c47" d="M18.93 17.3L16.977 3h-.146A12.9 12.9 0 0 0 3.953 15.854V16Z"/><path fill="#ff8f6b" d="M17.123 3h-.146v13l6.511 2.6L30 16v-.146A12.9 12.9 0 0 0 17.123 3"/><path fill="#d35230" d="M30 16v.143A12.905 12.905 0 0 1 17.12 29h-.287a12.907 12.907 0 0 1-12.88-12.857V16Z"/><path d="M17.628 9.389V23.26a1.2 1.2 0 0 1-.742 1.1a1.2 1.2 0 0 1-.45.091H7.027a10 10 0 0 1-.521-.65a12.74 12.74 0 0 1-2.553-7.657v-.286A12.7 12.7 0 0 1 6.05 8.85a9 9 0 0 1 .456-.65h9.93a1.2 1.2 0 0 1 1.192 1.189" opacity=".1"/><path d="M16.977 10.04v13.871a1.2 1.2 0 0 1-.091.448a1.2 1.2 0 0 1-1.1.741H7.62q-.309-.314-.593-.65a10 10 0 0 1-.521-.65a12.74 12.74 0 0 1-2.553-7.657v-.286A12.7 12.7 0 0 1 6.05 8.85h9.735a1.2 1.2 0 0 1 1.192 1.19" opacity=".2"/><path d="M16.977 10.04v12.571a1.2 1.2 0 0 1-1.192 1.189H6.506a12.74 12.74 0 0 1-2.553-7.657v-.286A12.7 12.7 0 0 1 6.05 8.85h9.735a1.2 1.2 0 0 1 1.192 1.19" opacity=".2"/><path d="M16.326 10.04v12.571a1.2 1.2 0 0 1-1.192 1.189H6.506a12.74 12.74 0 0 1-2.553-7.657v-.286A12.7 12.7 0 0 1 6.05 8.85h9.084a1.2 1.2 0 0 1 1.192 1.19" opacity=".2"/><path fill="url(#vscodePptGrad)" d="M3.194 8.85h11.938a1.193 1.193 0 0 1 1.194 1.191v11.918a1.193 1.193 0 0 1-1.194 1.191H3.194A1.19 1.19 0 0 1 2 21.959V10.041A1.19 1.19 0 0 1 3.194 8.85"/><path fill="#fff" d="M9.293 12.028a3.3 3.3 0 0 1 2.174.636a2.27 2.27 0 0 1 .756 1.841a2.56 2.56 0 0 1-.373 1.376a2.5 2.5 0 0 1-1.059.935a3.6 3.6 0 0 1-1.591.334H7.687v2.8H6.141v-7.922ZM7.686 15.94h1.331a1.74 1.74 0 0 0 1.177-.351a1.3 1.3 0 0 0 .4-1.025q0-1.309-1.525-1.31H7.686z"/></svg>"##,
    )
}

pub fn copy() -> ImageSrc {
    make(
        r#"<rect width="14" height="14" x="8" y="8" rx="2" ry="2"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2"/>"#,
    )
}

pub fn trash() -> ImageSrc {
    make(
        r#"<path d="M3 6h18"/><path d="M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6"/><path d="M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2"/>"#,
    )
}

pub fn pencil() -> ImageSrc {
    make(
        r#"<path d="M21.174 6.812a1 1 0 0 0-3.986-3.987L3.842 16.174a2 2 0 0 0-.5.83l-1.321 4.352a.5.5 0 0 0 .623.622l4.353-1.32a2 2 0 0 0 .83-.497z"/><path d="m15 5 4 4"/>"#,
    )
}

pub fn eye() -> ImageSrc {
    make(
        r#"<path d="M2.062 12.348a1 1 0 0 1 0-.696 10.75 10.75 0 0 1 19.876 0 1 1 0 0 1 0 .696 10.75 10.75 0 0 1-19.876 0"/><circle cx="12" cy="12" r="3"/>"#,
    )
}

pub fn eye_off() -> ImageSrc {
    make(
        r#"<path d="M10.733 5.076a10.744 10.744 0 0 1 11.205 6.575 1 1 0 0 1 0 .696 10.747 10.747 0 0 1-1.444 2.49"/><path d="M14.084 14.158a3 3 0 0 1-4.242-4.242"/><path d="M17.479 17.499a10.75 10.75 0 0 1-15.417-5.151 1 1 0 0 1 0-.696 10.75 10.75 0 0 1 4.446-5.143"/><path d="m2 2 20 20"/>"#,
    )
}

pub fn external_link() -> ImageSrc {
    make(
        r#"<path d="M15 3h6v6"/><path d="M10 14 21 3"/><path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"/>"#,
    )
}

pub fn upload() -> ImageSrc {
    make(
        r#"<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="17 8 12 3 7 8"/><line x1="12" x2="12" y1="3" y2="15"/>"#,
    )
}

pub fn download() -> ImageSrc {
    make(
        r#"<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="7 10 12 15 17 10"/><line x1="12" x2="12" y1="15" y2="3"/>"#,
    )
}

pub fn import() -> ImageSrc {
    make(
        r#"<path d="M12 3v12"/><path d="m8 11 4 4 4-4"/><path d="M8 5H4a2 2 0 0 0-2 2v10a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2V7a2 2 0 0 0-2-2h-4"/>"#,
    )
}

pub fn filter() -> ImageSrc {
    make(r#"<polygon points="22 3 2 3 10 12.46 10 19 14 21 14 12.46 22 3"/>"#)
}

pub fn star() -> ImageSrc {
    make(
        r#"<polygon points="12 2 15.09 8.26 22 9.27 17 14.14 18.18 21.02 12 17.77 5.82 21.02 7 14.14 2 9.27 8.91 8.26 12 2"/>"#,
    )
}

pub fn star_filled() -> ImageSrc {
    make_filled(
        r#"<polygon points="12 2 15.09 8.26 22 9.27 17 14.14 18.18 21.02 12 17.77 5.82 21.02 7 14.14 2 9.27 8.91 8.26 12 2"/>"#,
    )
}

pub fn link() -> ImageSrc {
    make(
        r#"<path d="M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71"/><path d="M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71"/>"#,
    )
}

pub fn sun() -> ImageSrc {
    make(
        r#"<circle cx="12" cy="12" r="4"/><path d="M12 2v2"/><path d="M12 20v2"/><path d="m4.93 4.93 1.41 1.41"/><path d="m17.66 17.66 1.41 1.41"/><path d="M2 12h2"/><path d="M20 12h2"/><path d="m6.34 17.66-1.41 1.41"/><path d="m19.07 4.93-1.41 1.41"/>"#,
    )
}

pub fn moon() -> ImageSrc {
    make(r#"<path d="M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z"/>"#)
}

pub fn more_horizontal() -> ImageSrc {
    make(
        r#"<circle cx="12" cy="12" r="1"/><circle cx="19" cy="12" r="1"/><circle cx="5" cy="12" r="1"/>"#,
    )
}

pub fn alert_triangle() -> ImageSrc {
    make(
        r#"<path d="m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3Z"/><path d="M12 9v4"/><path d="M12 17h.01"/>"#,
    )
}

pub fn check_circle() -> ImageSrc {
    make(r#"<circle cx="12" cy="12" r="10"/><path d="m9 12 2 2 4-4"/>"#)
}

pub fn x_circle() -> ImageSrc {
    make(r#"<circle cx="12" cy="12" r="10"/><path d="m15 9-6 6"/><path d="m9 9 6 6"/>"#)
}

pub fn shield() -> ImageSrc {
    make(
        r#"<path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/>"#,
    )
}

pub fn shield_alert() -> ImageSrc {
    make(
        r#"<path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/><path d="M12 8v4"/><path d="M12 16h.01"/>"#,
    )
}

pub fn shield_check() -> ImageSrc {
    make(
        r#"<path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/><path d="m9 12 2 2 4-4"/>"#,
    )
}

pub fn mic() -> ImageSrc {
    make(
        r#"<path d="M12 2a3 3 0 0 0-3 3v7a3 3 0 0 0 6 0V5a3 3 0 0 0-3-3Z"/><path d="M19 10v2a7 7 0 0 1-14 0v-2"/><line x1="12" x2="12" y1="19" y2="22"/>"#,
    )
}

pub fn panel_left() -> ImageSrc {
    make(r#"<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M9 3v18"/>"#)
}

pub fn panel_right() -> ImageSrc {
    make(r#"<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M15 3v18"/>"#)
}

pub fn panel_bottom() -> ImageSrc {
    make(r#"<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M3 15h18"/>"#)
}

pub fn play() -> ImageSrc {
    make(r#"<polygon points="6 3 20 12 6 21 6 3"/>"#)
}

pub fn pause() -> ImageSrc {
    make(
        r#"<rect x="6" y="4" width="4" height="16" rx="1"/><rect x="14" y="4" width="4" height="16" rx="1"/>"#,
    )
}

pub fn volume_2() -> ImageSrc {
    make(
        r#"<path d="M11 4.702a.705.705 0 0 0-1.203-.498L6.413 7.587A1.4 1.4 0 0 1 5.416 8H3a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2.416a1.4 1.4 0 0 1 .997.413l3.383 3.384A.705.705 0 0 0 11 19.298z"/><path d="M16 9a5 5 0 0 1 0 6"/><path d="M19.364 18.364a9 9 0 0 0 0-12.728"/>"#,
    )
}

pub fn volume_x() -> ImageSrc {
    make(
        r#"<path d="M11 4.702a.705.705 0 0 0-1.203-.498L6.413 7.587A1.4 1.4 0 0 1 5.416 8H3a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2.416a1.4 1.4 0 0 1 .997.413l3.383 3.384A.705.705 0 0 0 11 19.298z"/><line x1="22" x2="16" y1="9" y2="15"/><line x1="16" x2="22" y1="9" y2="15"/>"#,
    )
}

pub fn repeat() -> ImageSrc {
    make(
        r#"<path d="m17 2 4 4-4 4"/><path d="M3 11v-1a4 4 0 0 1 4-4h14"/><path d="m7 22-4-4 4-4"/><path d="M21 13v1a4 4 0 0 1-4 4H3"/>"#,
    )
}

pub fn bookmark() -> ImageSrc {
    make(r#"<path d="m19 21-7-4-7 4V5a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2v16z"/>"#)
}

pub fn film() -> ImageSrc {
    make(
        r#"<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M7 3v18"/><path d="M3 7.5h4"/><path d="M3 12h18"/><path d="M3 16.5h4"/><path d="M17 3v18"/><path d="M17 7.5h4"/><path d="M17 16.5h4"/>"#,
    )
}

pub fn music() -> ImageSrc {
    make(
        r#"<path d="M9 18V5l12-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="18" cy="16" r="3"/>"#,
    )
}

pub fn power() -> ImageSrc {
    make(r#"<path d="M12 2v10"/><path d="M18.4 6.6a9 9 0 1 1-12.77.04"/>"#)
}

pub fn message_square() -> ImageSrc {
    make(r#"<path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"/>"#)
}

pub fn calendar() -> ImageSrc {
    make(
        r#"<path d="M8 2v4"/><path d="M16 2v4"/><rect width="18" height="18" x="3" y="4" rx="2"/><path d="M3 10h18"/>"#,
    )
}

pub fn calendar_grid() -> ImageSrc {
    make(
        r#"<rect width="7" height="7" x="3" y="3" rx="1.2"/><rect width="7" height="7" x="14" y="3" rx="1.2"/><rect width="7" height="7" x="14" y="14" rx="1.2"/><rect width="7" height="7" x="3" y="14" rx="1.2"/>"#,
    )
}

pub fn inbox() -> ImageSrc {
    make(
        r#"<polyline points="22 12 16 12 14 15 10 15 8 12 2 12"/><path d="M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z"/>"#,
    )
}

pub fn filter_x() -> ImageSrc {
    make(
        r#"<path d="M13.013 3H2l8 9.46V19l4 2v-8.54l.9-1.055"/><path d="m22 3-5 5"/><path d="m17 3 5 5"/>"#,
    )
}

pub fn vibex_mark() -> ImageSrc {
    ImageSrc::svg_markup(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="21 24 68 66"><path fill="currentColor" d="M24.8 27.5H39.7Q41.2 27.5 42.2 29.2L63.6 67.2Q64.6 68.9 63.6 70.6L54.8 86.1Q53.8 87.8 52.8 85.8L24 29.5Q23 27.5 24.8 27.5Z"/><path fill="currentColor" d="M70.1 27.5H85.1Q86.9 27.5 86.1 29.2L77 45.9Q75 47.2 73.4 46L66.5 33.8L68.4 29.2Q68.8 27.5 70.1 27.5Z"/></svg>"#,
    )
}

// ---------------------------------------------------------------------------
// Shared `vibex-brands` Logo Slots
// ---------------------------------------------------------------------------

fn render_brand_mark(
    mark: Option<vibex_brands::Mark>,
    fallback: ImageSrc,
    size_px: f32,
    mono_color: Hsla,
    fallback_color: Hsla,
) -> AnyElement {
    let mut slot = view()
        .size(px(size_px))
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .justify_center();

    if let Some(mark) = mark
        && let Some(bytes) = vibex_brands::mark_bytes(mark.path)
        && let Ok(markup) = std::str::from_utf8(bytes)
    {
        let src = ImageSrc::svg_markup(markup);
        if mark.uses_current_color {
            slot = slot.child(svg(src).size(px(size_px)).text_color(mono_color));
        } else {
            slot = slot.child(image(src).size(px(size_px)));
        }
    } else {
        slot = slot.child(svg(fallback).size(px(size_px)).text_color(fallback_color));
    }

    slot.into_element()
}

/// Resolves an Agent's brand SVG from `vibex-brands` (rendering multicolor marks
/// via `image()` and `currentColor` marks via `svg()` tinted with `mono_color`),
/// falling back cleanly to a monochrome terminal or bot icon.
pub fn agent_brand_logo(
    identity: &str,
    is_terminal: bool,
    size_px: f32,
    mono_color: Hsla,
    fallback_color: Hsla,
) -> AnyElement {
    let fallback = if is_terminal {
        square_terminal()
    } else {
        bot()
    };
    render_brand_mark(
        vibex_brands::agent_mark(identity),
        fallback,
        size_px,
        mono_color,
        fallback_color,
    )
}

/// Resolves a model or provider brand mark from `vibex-brands` across one or
/// more `|`-separated candidate keys without falling prey to loose substring
/// collisions (such as `"deepinfra"` matching `"pi"` or `"sambanova"` matching
/// `"nova"`).
pub fn resolve_model_brand_mark(identity: &str) -> Option<vibex_brands::Mark> {
    let candidates: Vec<&str> = identity
        .split('|')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if candidates.is_empty() {
        return None;
    }

    // 1. Exact/canonical `model_mark` match on each candidate in priority order.
    for candidate in &candidates {
        if let Some(mark) = vibex_brands::model_mark(candidate) {
            return Some(mark);
        }
    }

    // 2. Token-level `model_mark` match (e.g. "Baidu Qianfan" -> "baidu",
    //    "iFlytek Spark" -> "iflytek", "GitHub Models" -> "github").
    for candidate in &candidates {
        for token in candidate.split_whitespace() {
            let trimmed = token.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-');
            if trimmed.len() >= 2
                && let Some(mark) = vibex_brands::model_mark(trimmed)
            {
                return Some(mark);
            }
        }
    }

    // 3. Exact known agent/CLI slug fallback (for native-import source tabs
    //    like "codex", "claude", "cursor", "opencode", "cline", etc.).
    for candidate in &candidates {
        let lower = candidate.to_ascii_lowercase();
        let is_known_agent_slug = matches!(
            lower.as_str(),
            "codex"
                | "claude"
                | "claude-code"
                | "openai"
                | "anthropic"
                | "gemini"
                | "qwen"
                | "qwen-code"
                | "opencode"
                | "cursor"
                | "cline"
                | "copilot"
                | "github-copilot"
                | "kimi"
                | "grok"
                | "hermes"
                | "goose"
                | "kilo"
                | "kiro"
                | "antigravity"
                | "devin"
                | "jcode"
                | "junie"
                | "auggie"
                | "qoder"
                | "qoder-cn"
                | "codebuddy-code"
                | "deepseek-harness"
                | "mistral-vibe"
                | "amp-acp"
                | "codewhale"
                | "crow-cli"
                | "deepagents"
                | "dimcode"
                | "dirac"
                | "factory-droid"
                | "glm-acp-agent"
                | "minion-code"
                | "nova"
                | "poolside"
                | "stakpak"
                | "vtcode"
                | "gitlab-duo"
                | "muse-code"
                | "minimax-code"
                | "bob"
                | "cortex-code"
                | "autohand"
                | "fast-agent"
                | "sigit"
                | "kimchi"
                | "harn"
                | "corust-agent"
                | "trae"
                | "omp"
                | "openhands"
                | "cagent"
                | "blackbox"
                | "openclaw"
                | "command-code"
                | "autodev"
                | "crush"
                | "aider"
        );
        if is_known_agent_slug && let Some(mark) = vibex_brands::agent_mark(&lower) {
            return Some(mark);
        }
    }

    None
}

/// Resolves a model or model-provider brand SVG from `vibex-brands`, falling
/// back cleanly to a monochrome sparkles icon.
pub fn model_brand_logo(
    model_or_provider: &str,
    size_px: f32,
    mono_color: Hsla,
    fallback_color: Hsla,
) -> AnyElement {
    render_brand_mark(
        resolve_model_brand_mark(model_or_provider),
        sparkles(),
        size_px,
        mono_color,
        fallback_color,
    )
}

/// Resolves a model-provider brand SVG from `vibex-brands`, falling back to a
/// crisp bold uppercase monogram initial of `display_name` when no SVG mark
/// exists (for custom user templates and unbranded endpoints).
pub fn provider_brand_logo(
    brand_identity: &str,
    display_name: &str,
    size_px: f32,
    mono_color: Hsla,
    fallback_color: Hsla,
) -> AnyElement {
    let mark =
        resolve_model_brand_mark(brand_identity).or_else(|| resolve_model_brand_mark(display_name));
    if mark.is_some() {
        return render_brand_mark(mark, sparkles(), size_px, mono_color, fallback_color);
    }

    let initial = display_name
        .trim()
        .chars()
        .next()
        .map(|ch| ch.to_uppercase().to_string());
    if let Some(ch) = initial {
        return view()
            .size(px(size_px))
            .flex_shrink_0()
            .flex_row()
            .items_center()
            .justify_center()
            .child(
                text(ch)
                    .text_size(px((size_px * 0.62).clamp(11.0, 18.0)))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(fallback_color),
            )
            .into_element();
    }

    render_brand_mark(None, sparkles(), size_px, mono_color, fallback_color)
}

/// Returns `true` when raw SVG markup references `currentColor` (and does not
/// declare multi-stop gradients), meaning the icon should be tinted with the
/// active theme ink rather than rasterized with a fixed black default.
pub fn svg_uses_current_color(markup: &str) -> bool {
    let lower = markup.to_ascii_lowercase();
    lower.contains("currentcolor")
        && !lower.contains("<lineargradient")
        && !lower.contains("<radialgradient")
}

/// Decodes a `data:image/svg+xml;base64,...` URI into raw SVG markup when the
/// payload is a monochrome `currentColor` icon so `nsh` surfaces can render it
/// through `svg(ImageSrc::svg_markup(...)).text_color(...)`.
pub fn decode_monochrome_svg_data_uri(uri: &str) -> Option<String> {
    const MAX_ENCODED_LEN: usize = 256 * 1024;
    let trimmed = uri.trim();
    let (header, payload) = trimmed.split_once(',')?;
    let header_lower = header.to_ascii_lowercase();
    if !header_lower.starts_with("data:image/svg+xml") || !header_lower.contains(";base64") {
        return None;
    }
    if payload.is_empty() || payload.len() > MAX_ENCODED_LEN {
        return None;
    }
    let bytes = decode_base64_standard(payload)?;
    let markup = String::from_utf8(bytes).ok()?;
    let trimmed_markup = markup.trim();
    if !trimmed_markup.contains("<svg") || !svg_uses_current_color(trimmed_markup) {
        return None;
    }
    Some(trimmed_markup.to_owned())
}

fn decode_base64_standard(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() / 4 * 3);
    let mut buf: u32 = 0;
    let mut bits: u8 = 0;
    for byte in input.bytes() {
        if byte.is_ascii_whitespace() {
            continue;
        }
        if byte == b'=' {
            break;
        }
        let val = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        buf = (buf << 6) | u32::from(val);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_b64(bytes: &[u8]) -> String {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
        for chunk in bytes.chunks(3) {
            let b0 = u32::from(chunk[0]);
            let b1 = if chunk.len() > 1 {
                u32::from(chunk[1])
            } else {
                0
            };
            let b2 = if chunk.len() > 2 {
                u32::from(chunk[2])
            } else {
                0
            };
            let triple = (b0 << 16) | (b1 << 8) | b2;
            out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
            out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
            out.push(if chunk.len() > 1 {
                TABLE[((triple >> 6) & 0x3F) as usize] as char
            } else {
                '='
            });
            out.push(if chunk.len() > 2 {
                TABLE[(triple & 0x3F) as usize] as char
            } else {
                '='
            });
        }
        out
    }

    #[test]
    fn decode_monochrome_svg_data_uri_distinguishes_themed_and_colored_svgs() {
        let themed = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="currentColor" d="M2 2h20v20H2z"/></svg>"#;
        let themed_uri = format!(
            "data:image/svg+xml;base64,{}",
            encode_b64(themed.as_bytes())
        );
        assert_eq!(
            decode_monochrome_svg_data_uri(&themed_uri).as_deref(),
            Some(themed)
        );

        let colored = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><rect width="24" height="24" fill="#c7343a"/></svg>"##;
        let colored_uri = format!(
            "data:image/svg+xml;base64,{}",
            encode_b64(colored.as_bytes())
        );
        assert!(decode_monochrome_svg_data_uri(&colored_uri).is_none());

        assert!(decode_monochrome_svg_data_uri("data:image/png;base64,AAAA").is_none());
    }

    #[test]
    fn official_iconify_monochrome_svgs_resolve_current_color_for_dark_and_light_modes() {
        let notion = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path fill="currentColor" d="M4 4h16v16H4z"/></svg>"#;
        let todo = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><g fill="none"><path stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.5" d="M21.38 6h-9.81m9.81 6h-9.81m9.81 6h-9.81M2.66 7.21l.88 1.08c.36.44.54.66.78.66s.42-.22.77-.67l2.72-3.35"/><rect width="5.15" height="5.15" fill="currentColor" opacity=".2" rx="1.5" transform="matrix(0 -1 -1 0 7.81 18.04)"/><rect width="5.15" height="5.15" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.5" rx="1.5" transform="matrix(0 -1 -1 0 7.81 18.04)"/></g></svg>"#;
        let clock = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><g fill="currentColor" transform="translate(2 2) scale(1.25)"><path d="M8 3.5a.5.5 0 0 0-1 0V9a.5.5 0 0 0 .252.434l3.5 2a.5.5 0 0 0 .496-.868L8 8.71z"/><path d="M8 16A8 8 0 1 0 8 0a8 8 0 0 0 0 16m7-8A7 7 0 1 1 1 8a7 7 0 0 1 14 0"/></g></svg>"#;

        for markup in [notion, todo, clock] {
            let uri = format!(
                "data:image/svg+xml;base64,{}",
                encode_b64(markup.as_bytes())
            );
            let decoded = decode_monochrome_svg_data_uri(&uri)
                .expect("iconify svg must decode as monochrome");
            let drawing = nsh_core::svg::drawing(&decoded)
                .expect("iconify svg must parse into nsh vector drawing");
            assert!(
                drawing.view_paints.iter().any(|(_, vp)| matches!(
                    vp,
                    nsh_core::canvas::ViewPaint::FillCurrentColor
                        | nsh_core::canvas::ViewPaint::StrokeCurrentColor
                )),
                "drawing must bind currentColor to active theme text_color"
            );
        }
    }
}
