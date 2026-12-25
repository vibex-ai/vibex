//! Crisp monochrome SVG icons and shared `vibex-brands` agent marks for the
//! Vibex desktop topbar NSH surfaces.

use nsh_core::element::ImageSrc;

fn make(body: &str) -> ImageSrc {
    let markup = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.0" stroke-linecap="round" stroke-linejoin="round">{body}</svg>"#
    );
    ImageSrc::svg_markup(&markup)
}

/// Resolve an Agent's brand mark from `vibex-brands`, falling back to a clean
/// monochrome bot glyph.
pub fn agent_brand_src(agent_id: &str, label: &str) -> ImageSrc {
    let identity = vibex_brands::identity(&[agent_id, label]);
    vibex_brands::agent_mark(&identity)
        .and_then(|mark| vibex_brands::mark_bytes(mark.path))
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .map(ImageSrc::svg_markup)
        .unwrap_or_else(bot)
}

pub fn search() -> ImageSrc {
    make(r#"<circle cx="11" cy="11" r="7.5"/><path d="m20 20-3.8-3.8"/>"#)
}

pub fn x_mark() -> ImageSrc {
    make(r#"<path d="M18 6 6 18"/><path d="m6 6 12 12"/>"#)
}

pub fn check() -> ImageSrc {
    make(r#"<path d="M20 6 9 17l-5-5"/>"#)
}

pub fn chevron_right() -> ImageSrc {
    make(r#"<path d="m9 18 6-6-6-6"/>"#)
}

pub fn chevron_left() -> ImageSrc {
    make(r#"<path d="m15 18-6-6 6-6"/>"#)
}

pub fn chevron_down() -> ImageSrc {
    make(r#"<path d="m6 9 6 6 6-6"/>"#)
}

pub fn chevron_up() -> ImageSrc {
    make(r#"<path d="m18 15-6-6-6 6"/>"#)
}

pub fn bot() -> ImageSrc {
    make(
        r#"<path d="M12 8V4H8"/><rect width="16" height="12" x="4" y="8" rx="2"/><path d="M2 14h2"/><path d="M20 14h2"/><path d="M15 13v2"/><path d="M9 13v2"/>"#,
    )
}

pub fn settings() -> ImageSrc {
    make(
        r#"<path d="M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0l-.15-.08a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.1a2 2 0 0 1 1 1.72v.51a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.39a2 2 0 0 0-.73-2.73l-.15-.08a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2z"/><circle cx="12" cy="12" r="3"/>"#,
    )
}

pub fn sliders() -> ImageSrc {
    make(
        r#"<path d="M20 7h-9"/><path d="M14 17H5"/><circle cx="17" cy="17" r="3"/><circle cx="7" cy="7" r="3"/>"#,
    )
}

pub fn plus() -> ImageSrc {
    make(r#"<path d="M5 12h14"/><path d="M12 5v14"/>"#)
}

pub fn folder() -> ImageSrc {
    make(
        r#"<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>"#,
    )
}

pub fn terminal() -> ImageSrc {
    make(r#"<polyline points="4 17 10 11 4 5"/><line x1="12" x2="20" y1="19" y2="19"/>"#)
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

pub fn devices() -> ImageSrc {
    make(
        r#"<path d="M18 8V6a2 2 0 0 0-2-2H4a2 2 0 0 0-2 2v7a2 2 0 0 0 2 2h8"/><path d="M10 19v-3.96 3.15"/><path d="M7 19h5"/><rect width="6" height="10" x="16" y="12" rx="2"/>"#,
    )
}

pub fn wifi() -> ImageSrc {
    make(
        r#"<path d="M12 20h.01"/><path d="M2 8.82a15 15 0 0 1 20 0"/><path d="M5 12.859a10 10 0 0 1 14 0"/><path d="M8.5 16.429a5 5 0 0 1 7 0"/>"#,
    )
}

pub fn network() -> ImageSrc {
    make(
        r#"<rect x="16" y="16" width="6" height="6" rx="1"/><rect x="2" y="16" width="6" height="6" rx="1"/><rect x="9" y="2" width="6" height="6" rx="1"/><path d="M5 16v-3a1 1 0 0 1 1-1h12a1 1 0 0 1 1 1v3"/><path d="M12 12V8"/>"#,
    )
}

pub fn shield() -> ImageSrc {
    make(
        r#"<path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/>"#,
    )
}

pub fn shield_check() -> ImageSrc {
    make(
        r#"<path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/><path d="m9 12 2 2 4-4"/>"#,
    )
}

pub fn cloud() -> ImageSrc {
    make(r#"<path d="M17.5 19H9a7 7 0 1 1 6.71-9h1.79a4.5 4.5 0 1 1 0 9Z"/>"#)
}

pub fn qr_code() -> ImageSrc {
    make(
        r#"<rect width="5" height="5" x="3" y="3" rx="1"/><rect width="5" height="5" x="16" y="3" rx="1"/><rect width="5" height="5" x="3" y="16" rx="1"/><path d="M21 16h-3a2 2 0 0 0-2 2v3"/><path d="M21 21v.01"/><path d="M12 7v3a2 2 0 0 1-2 2H7"/><path d="M3 12h.01"/><path d="M12 3h.01"/><path d="M12 16v.01"/><path d="M16 12h1"/><path d="M21 12v.01"/><path d="M12 21v-1"/>"#,
    )
}

pub fn link() -> ImageSrc {
    make(
        r#"<path d="M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71"/><path d="M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71"/>"#,
    )
}

pub fn copy() -> ImageSrc {
    make(
        r#"<rect width="14" height="14" x="8" y="8" rx="2" ry="2"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2"/>"#,
    )
}

pub fn pencil() -> ImageSrc {
    make(
        r#"<path d="M21.174 6.812a1 1 0 0 0-3.986-3.987L3.842 16.174a2 2 0 0 0-.5.83l-1.321 4.352a.5.5 0 0 0 .623.622l4.353-1.32a2 2 0 0 0 .83-.497z"/><path d="m15 5 4 4"/>"#,
    )
}

pub fn trash() -> ImageSrc {
    make(
        r#"<path d="M3 6h18"/><path d="M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6"/><path d="M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2"/>"#,
    )
}

pub fn refresh() -> ImageSrc {
    make(r#"<path d="M21 12a9 9 0 1 1-2.64-6.36"/><path d="M21 3v6h-6"/>"#)
}

pub fn rotate_ccw() -> ImageSrc {
    make(r#"<path d="M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"/><path d="M3 3v5h5"/>"#)
}

pub fn help_circle() -> ImageSrc {
    make(
        r#"<circle cx="12" cy="12" r="10"/><path d="M9.09 9a3 3 0 0 1 5.83 1c0 2-3 3-3 3"/><path d="M12 17h.01"/>"#,
    )
}

pub fn check_circle() -> ImageSrc {
    make(r#"<circle cx="12" cy="12" r="10"/><path d="m9 12 2 2 4-4"/>"#)
}

pub fn alert_triangle() -> ImageSrc {
    make(
        r#"<path d="m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3Z"/><path d="M12 9v4"/><path d="M12 17h.01"/>"#,
    )
}

pub fn info() -> ImageSrc {
    make(r#"<circle cx="12" cy="12" r="10"/><path d="M12 16v-4"/><path d="M12 8h.01"/>"#)
}

pub fn download() -> ImageSrc {
    make(
        r#"<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="7 10 12 15 17 10"/><line x1="12" x2="12" y1="15" y2="3"/>"#,
    )
}

pub fn power() -> ImageSrc {
    make(r#"<path d="M12 2v10"/><path d="M18.4 6.6a9 9 0 1 1-12.77.04"/>"#)
}

pub fn sparkles() -> ImageSrc {
    make(
        r#"<path d="M9.937 15.5A2 2 0 0 0 8.5 14.063l-6.135-1.582a.5.5 0 0 1 0-.962L8.5 9.936A2 2 0 0 0 9.937 8.5l1.582-6.135a.5.5 0 0 1 .963 0L14.063 8.5A2 2 0 0 0 15.5 9.937l6.135 1.581a.5.5 0 0 1 0 .964L15.5 14.063a2 2 0 0 0-1.437 1.437l-1.582 6.135a.5.5 0 0 1-.963 0z"/><path d="M20 3v4"/><path d="M22 5h-4"/>"#,
    )
}

pub fn message_square() -> ImageSrc {
    make(r#"<path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"/>"#)
}

pub fn layers() -> ImageSrc {
    make(
        r#"<polygon points="12 2 2 7 12 12 22 7 12 2"/><polyline points="2 17 12 22 22 17"/><polyline points="2 12 12 17 22 12"/>"#,
    )
}

pub fn bar_chart() -> ImageSrc {
    make(r#"<path d="M3 3v18h18"/><path d="M18 17V9"/><path d="M13 17V5"/><path d="M8 17v-3"/>"#)
}

pub fn command_key() -> ImageSrc {
    make(r#"<path d="M15 6v12a3 3 0 1 0 3-3H6a3 3 0 1 0 3 3V6a3 3 0 1 0-3 3h12a3 3 0 1 0-3-3"/>"#)
}

pub fn git_branch() -> ImageSrc {
    make(
        r#"<line x1="6" x2="6" y1="3" y2="15"/><circle cx="18" cy="6" r="3"/><circle cx="6" cy="18" r="3"/><path d="M18 9a9 9 0 0 1-9 9"/>"#,
    )
}

pub fn square_stop() -> ImageSrc {
    make(r#"<rect width="14" height="14" x="5" y="5" rx="2"/>"#)
}

pub fn arrow_up_down() -> ImageSrc {
    make(r#"<path d="m7 15 5 5 5-5"/><path d="m7 9 5-5 5 5"/>"#)
}

pub fn corner_down_left() -> ImageSrc {
    make(r#"<polyline points="9 10 4 15 9 20"/><path d="M20 4v7a4 4 0 0 1-4 4H4"/>"#)
}

pub fn external_link() -> ImageSrc {
    make(
        r#"<path d="M15 3h6v6"/><path d="M10 14 21 3"/><path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"/>"#,
    )
}

pub fn arrow_left() -> ImageSrc {
    make(r#"<path d="m12 19-7-7 7-7"/><path d="M19 12H5"/>"#)
}

pub fn arrow_right() -> ImageSrc {
    make(r#"<path d="M5 12h14"/><path d="m12 5 7 7-7 7"/>"#)
}

pub fn laptop() -> ImageSrc {
    make(
        r#"<path d="M20 16V7a2 2 0 0 0-2-2H6a2 2 0 0 0-2 2v9m16 0H4m16 0 1.28 2.55a1 1 0 0 1-.9 1.45H3.62a1 1 0 0 1-.9-1.45L4 16"/>"#,
    )
}

pub fn os_windows() -> ImageSrc {
    make(
        r#"<rect x="3" y="3" width="7.5" height="7.5" rx="1"/><rect x="13.5" y="3" width="7.5" height="7.5" rx="1"/><rect x="3" y="13.5" width="7.5" height="7.5" rx="1"/><rect x="13.5" y="13.5" width="7.5" height="7.5" rx="1"/>"#,
    )
}

pub fn cpu() -> ImageSrc {
    make(
        r#"<rect width="16" height="16" x="4" y="4" rx="2"/><rect width="6" height="6" x="9" y="9" rx="1"/><path d="M15 2v2"/><path d="M15 20v2"/><path d="M2 15h2"/><path d="M2 9h2"/><path d="M20 15h2"/><path d="M20 9h2"/><path d="M9 2v2"/><path d="M9 20v2"/>"#,
    )
}

pub fn puzzle() -> ImageSrc {
    make(
        r#"<path d="M19.439 7.85c-.049.322.059.648.289.878l1.568 1.568c.47.47.706 1.087.706 1.704s-.235 1.233-.706 1.704l-1.611 1.611a.98.98 0 0 1-.837.276c-.47-.07-.802-.48-.968-.925a2.501 2.501 0 1 0-3.214 3.214c.446.166.855.497.925.968a.979.979 0 0 1-.276.837l-1.61 1.61a2.404 2.404 0 0 1-1.705.707 2.402 2.402 0 0 1-1.704-.706l-1.568-1.568a1.026 1.026 0 0 0-.877-.29c-.493.074-.84.504-1.02.968a2.5 2.5 0 1 1-3.237-3.237c.464-.18.894-.527.967-1.02a1.026 1.026 0 0 0-.289-.877l-1.568-1.568A2.402 2.402 0 0 1 1.998 12c0-.617.236-1.234.706-1.704L4.23 8.77c.24-.24.581-.353.917-.303.515.077.877.528 1.073 1.01a2.5 2.5 0 1 0 3.259-3.259c-.482-.196-.933-.558-1.01-1.073-.05-.336.062-.676.303-.917l1.525-1.525A2.402 2.402 0 0 1 12 1.998c.617 0 1.234.236 1.704.706l1.568 1.568c.23.23.556.338.877.29.493-.074.84-.504 1.02-.968a2.5 2.5 0 1 1 3.237 3.237c-.464.18-.894.527-.967 1.02Z"/>"#,
    )
}

/// Map a quick-action icon identifier from the desktop host to a crisp SVG icon.
pub fn action_icon(kind: &str) -> ImageSrc {
    match kind {
        "plus" => plus(),
        "search" => search(),
        "folder" => folder(),
        "panel_left" => panel_left(),
        "panel_right" => panel_right(),
        "panel_bottom" => panel_bottom(),
        "terminal" => terminal(),
        "globe" => globe(),
        "monitor" => monitor(),
        "smartphone" => smartphone(),
        "bot" => bot(),
        "bar_chart" => bar_chart(),
        "git_branch" => git_branch(),
        "server" => server(),
        "network" => network(),
        "settings" => settings(),
        "sliders" => sliders(),
        "refresh" => refresh(),
        "stop" => square_stop(),
        "layers" => layers(),
        "sparkles" => sparkles(),
        "puzzle" => puzzle(),
        "arrow_left" => arrow_left(),
        "arrow_right" => arrow_right(),
        _ => command_key(),
    }
}
