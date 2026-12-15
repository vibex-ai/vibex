//! Crisp monochrome SVG icons for the NSH Usage Statistics dashboard.

use nsh_core::element::ImageSrc;

fn make(body: &str) -> ImageSrc {
    let markup = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.85" stroke-linecap="round" stroke-linejoin="round">{body}</svg>"#
    );
    ImageSrc::svg_markup(&markup)
}

pub fn bot() -> ImageSrc {
    make(
        r#"<path d="M12 8V4H8"/><rect width="16" height="12" x="4" y="8" rx="2"/><path d="M2 14h2"/><path d="M20 14h2"/><path d="M15 13v2"/><path d="M9 13v2"/>"#,
    )
}

pub fn folder() -> ImageSrc {
    make(
        r#"<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>"#,
    )
}

pub fn database() -> ImageSrc {
    make(
        r#"<ellipse cx="12" cy="5" rx="9" ry="3"/><path d="M3 5V19A9 3 0 0 0 21 19V5"/><path d="M3 12A9 3 0 0 0 21 12"/>"#,
    )
}

pub fn sparkles() -> ImageSrc {
    make(
        r#"<path d="M12 3 13.8 8.2 19 10 13.8 11.8 12 17 10.2 11.8 5 10 10.2 8.2 12 3Z"/><path d="M19 15l.9 2.1L22 18l-2.1.9L19 21l-.9-2.1L16 18l2.1-.9L19 15Z"/>"#,
    )
}

pub fn message_square() -> ImageSrc {
    make(r#"<path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"/>"#)
}

pub fn refresh() -> ImageSrc {
    make(r#"<path d="M21 12a9 9 0 1 1-2.64-6.36"/><path d="M21 3v6h-6"/>"#)
}

pub fn chevron_down() -> ImageSrc {
    make(r#"<path d="m6 9 6 6 6-6"/>"#)
}

pub fn chevron_up() -> ImageSrc {
    make(r#"<path d="m18 15-6-6-6 6"/>"#)
}

pub fn bar_chart() -> ImageSrc {
    make(r#"<path d="M3 3v18h18"/><path d="M18 17V9"/><path d="M13 17V5"/><path d="M8 17v-3"/>"#)
}

pub fn calendar_grid() -> ImageSrc {
    make(
        r#"<rect width="7" height="7" x="3" y="3" rx="1.2"/><rect width="7" height="7" x="14" y="3" rx="1.2"/><rect width="7" height="7" x="14" y="14" rx="1.2"/><rect width="7" height="7" x="3" y="14" rx="1.2"/>"#,
    )
}

pub fn layers() -> ImageSrc {
    make(
        r#"<polygon points="12 2 2 7 12 12 22 7 12 2"/><polyline points="2 17 12 22 22 17"/><polyline points="2 12 12 17 22 12"/>"#,
    )
}

pub fn inbox() -> ImageSrc {
    make(
        r#"<polyline points="22 12 16 12 14 15 10 15 8 12 2 12"/><path d="M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z"/>"#,
    )
}

pub fn alert_triangle() -> ImageSrc {
    make(
        r#"<path d="m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3Z"/><path d="M12 9v4"/><path d="M12 17h.01"/>"#,
    )
}

pub fn check() -> ImageSrc {
    make(r#"<path d="M20 6 9 17l-5-5"/>"#)
}

pub fn x_mark() -> ImageSrc {
    make(r#"<path d="M18 6 6 18"/><path d="m6 6 12 12"/>"#)
}

pub fn search() -> ImageSrc {
    make(r#"<circle cx="11" cy="11" r="7.5"/><path d="m20 20-3.8-3.8"/>"#)
}

pub fn arrow_up() -> ImageSrc {
    make(r#"<path d="m5 12 7-7 7 7"/><path d="M12 19V5"/>"#)
}

pub fn arrow_down() -> ImageSrc {
    make(r#"<path d="M12 5v14"/><path d="m19 12-7 7-7-7"/>"#)
}

pub fn arrow_up_down() -> ImageSrc {
    make(r#"<path d="m7 15 5 5 5-5"/><path d="m7 9 5-5 5 5"/>"#)
}

pub fn filter_x() -> ImageSrc {
    make(
        r#"<path d="M13.013 3H2l8 9.46V19l4 2v-8.54l.9-1.055"/><path d="m22 3-5 5"/><path d="m17 3 5 5"/>"#,
    )
}
