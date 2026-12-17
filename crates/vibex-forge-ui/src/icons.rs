//! Crisp monochrome SVG icons for the NSH Repo Hub.

use nsh_core::element::ImageSrc;

fn make(body: &str) -> ImageSrc {
    let markup = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.85" stroke-linecap="round" stroke-linejoin="round">{body}</svg>"#
    );
    ImageSrc::svg_markup(&markup)
}

pub fn git_pull_request() -> ImageSrc {
    make(
        r#"<circle cx="18" cy="18" r="3"/><circle cx="6" cy="6" r="3"/><path d="M13 6h3a2 2 0 0 1 2 2v7"/><line x1="6" x2="6" y1="9" y2="21"/>"#,
    )
}

pub fn git_merge() -> ImageSrc {
    make(
        r#"<circle cx="18" cy="18" r="3"/><circle cx="6" cy="6" r="3"/><path d="M6 21V9a9 9 0 0 0 9 9"/>"#,
    )
}

pub fn git_branch() -> ImageSrc {
    make(
        r#"<line x1="6" x2="6" y1="3" y2="15"/><circle cx="18" cy="6" r="3"/><circle cx="6" cy="18" r="3"/><path d="M18 9a9 9 0 0 1-9 9"/>"#,
    )
}

pub fn circle_dot() -> ImageSrc {
    make(
        r#"<circle cx="12" cy="12" r="9.5"/><circle cx="12" cy="12" r="1.4" fill="currentColor"/>"#,
    )
}

pub fn play_circle() -> ImageSrc {
    make(r#"<circle cx="12" cy="12" r="9.5"/><polygon points="10 8.5 16 12 10 15.5 10 8.5"/>"#)
}

pub fn tag() -> ImageSrc {
    make(
        r#"<path d="M12.586 2.586A2 2 0 0 0 11.172 2H4a2 2 0 0 0-2 2v7.172a2 2 0 0 0 .586 1.414l8.704 8.704a2.426 2.426 0 0 0 3.42 0l6.58-6.58a2.426 2.426 0 0 0 0-3.42z"/><circle cx="7.5" cy="7.5" r=".75" fill="currentColor"/>"#,
    )
}

pub fn kanban() -> ImageSrc {
    make(
        r#"<rect width="18" height="18" x="3" y="3" rx="2.5"/><path d="M8 7v7"/><path d="M12 7v4"/><path d="M16 7v10"/>"#,
    )
}

pub fn search() -> ImageSrc {
    make(r#"<circle cx="11" cy="11" r="7.5"/><path d="m20 20-3.8-3.8"/>"#)
}

pub fn plus() -> ImageSrc {
    make(r#"<path d="M12 5v14"/><path d="M5 12h14"/>"#)
}

pub fn refresh() -> ImageSrc {
    make(r#"<path d="M21 12a9 9 0 1 1-2.64-6.36"/><path d="M21 3v6h-6"/>"#)
}

pub fn chevron_down() -> ImageSrc {
    make(r#"<path d="m6 9 6 6 6-6"/>"#)
}

pub fn more_horizontal() -> ImageSrc {
    make(
        r#"<circle cx="12" cy="12" r="1.2" fill="currentColor"/><circle cx="19" cy="12" r="1.2" fill="currentColor"/><circle cx="5" cy="12" r="1.2" fill="currentColor"/>"#,
    )
}

pub fn external_link() -> ImageSrc {
    make(
        r#"<path d="M15 3h6v6"/><path d="M10 14 21 3"/><path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"/>"#,
    )
}

pub fn copy() -> ImageSrc {
    make(
        r#"<rect width="13" height="13" x="9" y="9" rx="2.5"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/>"#,
    )
}

pub fn check() -> ImageSrc {
    make(r#"<path d="M20 6 9 17l-5-5"/>"#)
}

pub fn check_circle() -> ImageSrc {
    make(r#"<circle cx="12" cy="12" r="9.5"/><path d="m9 12 2 2 4-4"/>"#)
}

pub fn x_circle() -> ImageSrc {
    make(r#"<circle cx="12" cy="12" r="9.5"/><path d="m15 9-6 6"/><path d="m9 9 6 6"/>"#)
}

pub fn x_mark() -> ImageSrc {
    make(r#"<path d="M18 6 6 18"/><path d="m6 6 12 12"/>"#)
}

pub fn clock() -> ImageSrc {
    make(r#"<circle cx="12" cy="12" r="9.5"/><polyline points="12 7 12 12 15.5 14"/>"#)
}

pub fn sparkles() -> ImageSrc {
    make(
        r#"<path d="M12 3 13.8 8.2 19 10 13.8 11.8 12 17 10.2 11.8 5 10 10.2 8.2 12 3Z"/><path d="M19 15l.9 2.1L22 18l-2.1.9L19 21l-.9-2.1L16 18l2.1-.9L19 15Z"/>"#,
    )
}

pub fn eye() -> ImageSrc {
    make(
        r#"<path d="M2.062 12.348a1 1 0 0 1 0-.696 10.75 10.75 0 0 1 19.876 0 1 1 0 0 1 0 .696 10.75 10.75 0 0 1-19.876 0"/><circle cx="12" cy="12" r="3"/>"#,
    )
}

pub fn message_square() -> ImageSrc {
    make(r#"<path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"/>"#)
}

pub fn file_code() -> ImageSrc {
    make(
        r#"<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v5h5"/><path d="m10 13-2 2 2 2"/><path d="m14 17 2-2-2-2"/>"#,
    )
}

pub fn sliders() -> ImageSrc {
    make(
        r#"<line x1="21" x2="14" y1="4" y2="4"/><line x1="10" x2="3" y1="4" y2="4"/><line x1="21" x2="12" y1="12" y2="12"/><line x1="8" x2="3" y1="12" y2="12"/><line x1="21" x2="16" y1="20" y2="20"/><line x1="12" x2="3" y1="20" y2="20"/><line x1="14" x2="14" y1="2" y2="6"/><line x1="8" x2="8" y1="10" y2="14"/><line x1="16" x2="16" y1="18" y2="22"/>"#,
    )
}

pub fn shield_alert() -> ImageSrc {
    make(
        r#"<path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/><path d="M12 8v4"/><path d="M12 16h.01"/>"#,
    )
}

pub fn terminal() -> ImageSrc {
    make(r#"<polyline points="5 8 10 13 5 18"/><line x1="12" x2="19" y1="18" y2="18"/>"#)
}

pub fn trash() -> ImageSrc {
    make(
        r#"<path d="M3 6h18"/><path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6"/><path d="M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"/>"#,
    )
}

pub fn bot() -> ImageSrc {
    make(
        r#"<path d="M12 8V4H8"/><rect width="16" height="12" x="4" y="8" rx="2"/><path d="M2 14h2"/><path d="M20 14h2"/><path d="M15 13v2"/><path d="M9 13v2"/>"#,
    )
}

pub fn layers() -> ImageSrc {
    make(
        r#"<polygon points="12 2 2 7 12 12 22 7 12 2"/><polyline points="2 12 12 17 22 12"/><polyline points="2 17 12 22 22 17"/>"#,
    )
}

pub fn quote() -> ImageSrc {
    make(
        r#"<path d="M16 3a2 2 0 0 0-2 2v6a2 2 0 0 0 2 2 1 1 0 0 1 1 1v1a2 2 0 0 1-2 2 1 1 0 0 0-1 1v2a1 1 0 0 0 1 1 6 6 0 0 0 6-6V5a2 2 0 0 0-2-2z"/><path d="M5 3a2 2 0 0 0-2 2v6a2 2 0 0 0 2 2 1 1 0 0 1 1 1v1a2 2 0 0 1-2 2 1 1 0 0 0-1 1v2a1 1 0 0 0 1 1 6 6 0 0 0 6-6V5a2 2 0 0 0-2-2z"/>"#,
    )
}

pub fn arrow_right() -> ImageSrc {
    make(r#"<path d="M5 12h14"/><path d="m13 6 6 6-6 6"/>"#)
}

pub fn git_pull_request_draft() -> ImageSrc {
    make(
        r#"<circle cx="18" cy="18" r="3"/><circle cx="6" cy="6" r="3"/><path d="M18 6V5"/><path d="M18 11v-1"/><line x1="6" x2="6" y1="9" y2="21"/>"#,
    )
}

pub fn git_pull_request_closed() -> ImageSrc {
    make(
        r#"<circle cx="6" cy="6" r="3"/><circle cx="18" cy="18" r="3"/><line x1="6" x2="6" y1="9" y2="21"/><path d="m21 3-6 6"/><path d="m15 3 6 6"/>"#,
    )
}

pub fn git_commit() -> ImageSrc {
    make(
        r#"<circle cx="12" cy="12" r="3.5"/><line x1="3" x2="8.5" y1="12" y2="12"/><line x1="15.5" x2="21" y1="12" y2="12"/>"#,
    )
}

pub fn alert_circle() -> ImageSrc {
    make(
        r#"<circle cx="12" cy="12" r="9.5"/><line x1="12" x2="12" y1="8" y2="12.5"/><line x1="12" x2="12.01" y1="16" y2="16"/>"#,
    )
}

pub fn chevron_right() -> ImageSrc {
    make(r#"<path d="m9 6 6 6-6 6"/>"#)
}

pub fn folder() -> ImageSrc {
    make(
        r#"<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>"#,
    )
}

pub fn download() -> ImageSrc {
    make(
        r#"<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="7 10 12 15 17 10"/><line x1="12" x2="12" y1="15" y2="3"/>"#,
    )
}

pub fn package() -> ImageSrc {
    make(
        r#"<path d="m7.5 4.27 9 5.15"/><path d="M21 8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16Z"/><path d="m3.3 7 8.7 5 8.7-5"/><path d="M12 22V12"/>"#,
    )
}

pub fn corner_down_right() -> ImageSrc {
    make(r#"<polyline points="15 10 20 15 15 20"/><path d="M4 4v7a4 4 0 0 0 4 4h12"/>"#)
}

pub fn edit() -> ImageSrc {
    make(r#"<path d="M12 20h9"/><path d="M16.5 3.5a2.12 2.12 0 0 1 3 3L7 19l-4 1 1-4Z"/>"#)
}

pub fn arrow_left() -> ImageSrc {
    make(r#"<path d="M19 12H5"/><path d="m11 18-6-6 6-6"/>"#)
}

pub fn pause() -> ImageSrc {
    make(
        r#"<rect x="6" y="4" width="4" height="16" rx="1"/><rect x="14" y="4" width="4" height="16" rx="1"/>"#,
    )
}

pub fn play() -> ImageSrc {
    make(r#"<polygon points="6 4 20 12 6 20 6 4"/>"#)
}

pub fn shield_check() -> ImageSrc {
    make(
        r#"<path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/><path d="m9 12 2 2 4-4"/>"#,
    )
}
