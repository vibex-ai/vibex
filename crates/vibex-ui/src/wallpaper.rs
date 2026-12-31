//! Letting a user wallpaper show through the theme's surfaces.
//!
//! The desktop paints a user image behind the workbench and then paints the
//! theme over it, so an opaque palette would hide the image completely. While a
//! wallpaper is behind them, the roles that are *containers* take an alpha, in
//! calibrated tiers: the base chrome/desk, a floating sheet lift step over the
//! desk, raised panels and controls, and elevated focal plates (cards and the
//! composer).
//!
//! Three rules keep the result predictable:
//!
//! - Only containers fade. Ink, lines, status colors, borders, selection plates,
//!   and the hairline an input is outlined with keep the authored color, so text
//!   over a wallpaper stays legible, a selected row keeps distinct structure,
//!   and a field keeps its edge.
//! - The fade *sets* an alpha rather than multiplying one, so the pass is
//!   idempotent: a client that maps a role and a framework bridge that maps the
//!   same role land on the same color.
//! - The tiers are tuned per appearance for optical symmetry rather than equal
//!   numbers. Dark veils pull bright regions down into a readable dark band
//!   even at moderate alpha, so a dark base stays clearer to preserve luminous
//!   color and depth. Light veils must lift dark shadows in a wallpaper high
//!   enough that dark ink clears readability floors without turning muddy grey,
//!   so light tiers run higher coverage while elevated plates stay crisp and
//!   anchored in both appearances.
//!
//! The legacy component tokens are left alone here, but the framework realigns
//! them to their colors on any edit that changes a color, so the fade reaches
//! them anyway. The client restores the one the framework paints a window's own
//! base plate from, after the appearance pass has closed: a translucent base
//! plate would let the desktop behind the window show through it. Tooltips,
//! hints, and notifications read their plate from a token as well, which is
//! what keeps them readable over any image.

use gpui::Hsla;
use gpui_component::Theme;

/// The alphas a wallpaper's surfaces take, per appearance.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WallpaperSurfaces {
    /// The page and the chrome that frames it: the window desk/background, the
    /// sidebar, the title bar, the status bar, an accordion's body.
    pub base: f32,
    /// Incremental lift alpha painted by a floating `Sheet` card that already
    /// sits on top of the `Desk` baseplate (`base`).
    ///
    /// Calibrated so the two-layer composite (`1 - (1 - base) * (1 - sheet_lift)`)
    /// produces a clean translucent glass card (~69% dark / ~78% light before
    /// any user veil) instead of compounding full base layers into an opaque block.
    pub sheet_lift: f32,
    /// The panels and plates that sit on the page: group boxes, popovers, lists,
    /// tables, tab bars, and the secondary/muted plates (and the scrollbar
    /// thumb; its track paints no plate and so never fades).
    pub raised: f32,
    /// Focal elevated plates — cards, the composer, and the queued-message
    /// tray — that anchor interactive input and structured blocks with firmer
    /// frosted glass coverage in both dark and light appearances.
    pub elevated: f32,
}

impl WallpaperSurfaces {
    /// The tiers a dark appearance paints with.
    ///
    /// Keeps the desk (`0.52`) and two-layer floating sheet (`~0.69` effective)
    /// genuinely translucent so wallpaper color and detail glow through smoked
    /// glass while light ink maintains strong contrast, with anchored elevated
    /// glass plates (`0.86`) for the composer and cards.
    pub const DARK: Self = Self {
        base: 0.52,
        sheet_lift: 0.36,
        raised: 0.72,
        elevated: 0.86,
    };

    /// The tiers a light appearance paints with.
    ///
    /// Higher than the dark appearance at every tier so dark shadows or dark
    /// line-art in a wallpaper cannot bleed through into a muddy dark-grey
    /// field behind dark typography. At `0.62` base and `~0.78` effective sheet
    /// coverage, text stays legible even over pure-black image regions while
    /// elevated white glass plates (`0.88`) stay crisp and grounded.
    pub const LIGHT: Self = Self {
        base: 0.62,
        sheet_lift: 0.42,
        raised: 0.78,
        elevated: 0.88,
    };

    pub fn for_appearance(is_dark: bool) -> Self {
        if is_dark { Self::DARK } else { Self::LIGHT }
    }

    /// Effective combined opacity when a floating `Sheet` (`sheet_lift`)
    /// composites over the `Desk` baseplate (`base`).
    pub const fn effective_sheet_coverage(self) -> f32 {
        1.0 - (1.0 - self.base) * (1.0 - self.sheet_lift)
    }
}

/// Which tier a container role belongs to, if it is a container at all.
///
/// The role is named the way each layer names it: the shared catalog uses
/// kebab-case (`table-head`), the framework's color fields use snake_case
/// (`table_head`), and both spellings have to resolve to one policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tier {
    Base,
    Raised,
    Elevated,
}

fn tier(role: &str) -> Option<Tier> {
    match role {
        // The page itself and the chrome that frames it.
        "background" | "right-rail-surface" | "right_rail_surface" | "accordion" | "sidebar"
        | "status-bar" | "status_bar" | "title-bar" | "title_bar" => Some(Tier::Base),
        // Panels and plates that sit on the page.
        "group-box"
        | "group_box"
        | "popover"
        | "list"
        | "list-head"
        | "list_head"
        | "table"
        | "table-head"
        | "table_head"
        | "table-foot"
        | "table_foot"
        | "tab-bar"
        | "tab_bar"
        | "tab-bar-segmented"
        | "tab_bar_segmented"
        | "secondary"
        | "muted"
        // The scrollbar *track* is deliberately absent. It paints no color at
        // all (see `component_palette::apply_component_palette`), so there is
        // no plate to fade and nothing to veil: the pane behind it, already
        // faded by this same pass, is what shows through. The thumb is still a
        // plate and still fades here.
        | "scrollbar-thumb"
        | "scrollbar_thumb"
        | "scrollbar-thumb-hover"
        | "scrollbar_thumb_hover" => Some(Tier::Raised),
        "card" | "composer-surface" | "composer_surface" | "composer-queue" | "composer_queue" => {
            Some(Tier::Elevated)
        }
        _ => None,
    }
}

/// The alpha `role` takes while a wallpaper is behind the surfaces, or `None`
/// when the role is ink, a line, or a status color and keeps its own.
///
/// Read at paint time by a client whose surfaces are painted from the shared
/// catalog rather than from the framework's theme, so a card and a panel over
/// the same wallpaper fade by the same rule.
pub fn wallpaper_surface_alpha(role: &str, is_dark: bool) -> Option<f32> {
    let surfaces = WallpaperSurfaces::for_appearance(is_dark);
    match tier(role)? {
        Tier::Base => Some(surfaces.base),
        Tier::Raised => Some(surfaces.raised),
        Tier::Elevated => Some(surfaces.elevated),
    }
}

/// `color` with the alpha a wallpaper surface takes, or unchanged for a role
/// that is not a container.
pub fn wallpaper_surface(role: &str, color: Hsla, is_dark: bool) -> Hsla {
    match wallpaper_surface_alpha(role, is_dark) {
        Some(alpha) => color.alpha(alpha),
        None => color,
    }
}

/// Fades the framework theme's container roles so a wallpaper behind them shows
/// through.
///
/// Called by the appearance pass after the component palette is filled in, and
/// only while a wallpaper is actually painted. Applying it to a theme twice is
/// the same as applying it once.
pub fn let_wallpaper_through(theme: &mut Theme, is_dark: bool) {
    let surfaces = WallpaperSurfaces::for_appearance(is_dark);

    macro_rules! fade_to {
        ($alpha:expr; $($field:ident),* $(,)?) => {
            $(
                theme.colors.$field = theme.colors.$field.alpha($alpha);
            )*
        };
    }

    fade_to!(
        surfaces.base;
        background,
        accordion,
        sidebar,
        status_bar,
        title_bar,
    );

    fade_to!(
        surfaces.raised;
        group_box,
        popover,
        list,
        list_head,
        table,
        table_head,
        table_foot,
        tab_bar,
        tab_bar_segmented,
        secondary,
        muted,
        scrollbar_thumb,
        scrollbar_thumb_hover,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::white;

    /// A theme whose container roles are all the same opaque color, so each
    /// assertion reads the alpha the pass chose and nothing else.
    fn opaque_theme() -> Theme {
        let mut theme = Theme::default();
        for color in [
            &mut theme.colors.background,
            &mut theme.colors.accordion,
            &mut theme.colors.sidebar,
            &mut theme.colors.status_bar,
            &mut theme.colors.title_bar,
            &mut theme.colors.group_box,
            &mut theme.colors.popover,
            &mut theme.colors.list,
            &mut theme.colors.list_head,
            &mut theme.colors.table,
            &mut theme.colors.table_head,
            &mut theme.colors.table_foot,
            &mut theme.colors.tab_bar,
            &mut theme.colors.tab_bar_segmented,
            &mut theme.colors.secondary,
            &mut theme.colors.muted,
            &mut theme.colors.scrollbar,
            &mut theme.colors.scrollbar_thumb,
            &mut theme.colors.scrollbar_thumb_hover,
        ] {
            *color = white();
        }
        theme
    }

    #[test]
    fn containers_fade_and_ink_keeps_the_authored_color() {
        for (is_dark, surfaces) in [
            (true, WallpaperSurfaces::DARK),
            (false, WallpaperSurfaces::LIGHT),
        ] {
            let mut theme = opaque_theme();
            let foreground = theme.colors.foreground;
            let border = theme.colors.border;
            let primary = theme.colors.primary;
            let list_active = theme.colors.list_active;
            let input = theme.colors.input;
            let text = theme.colors.group_box_foreground;

            let_wallpaper_through(&mut theme, is_dark);

            assert_eq!(theme.colors.background.a, surfaces.base);
            assert_eq!(theme.colors.sidebar.a, surfaces.base);
            assert_eq!(theme.colors.title_bar.a, surfaces.base);
            assert_eq!(theme.colors.group_box.a, surfaces.raised);
            assert_eq!(theme.colors.popover.a, surfaces.raised);
            assert_eq!(theme.colors.scrollbar_thumb.a, surfaces.raised);
            // The track is not a plate, so the pass leaves it alone. Giving it
            // a raised alpha here is exactly what turned a transparent track
            // back into the page-colored lane it used to be.
            assert_eq!(
                theme.colors.scrollbar.a, 1.0,
                "the scrollbar track keeps the value the palette wrote"
            );

            let mut transparent_track = opaque_theme();
            transparent_track.colors.scrollbar = white().alpha(0.0);
            let_wallpaper_through(&mut transparent_track, is_dark);
            assert_eq!(
                transparent_track.colors.scrollbar.a, 0.0,
                "a transparent track stays transparent over a wallpaper"
            );

            // Ink, lines, accents, a selected row's plate, and the hairline a
            // field is outlined with are not containers.
            assert_eq!(theme.colors.foreground, foreground);
            assert_eq!(theme.colors.border, border);
            assert_eq!(theme.colors.primary, primary);
            assert_eq!(theme.colors.list_active, list_active);
            assert_eq!(theme.colors.input, input, "a field keeps its edge");
            assert_eq!(theme.colors.group_box_foreground, text);
        }
    }

    /// Elevated focal plates (cards, composer, queue) take the firmer elevated
    /// glass tier in both appearances so they stay grounded without reading as
    /// opaque stickers in dark mode or murky washes in light mode.
    #[test]
    fn elevated_plates_use_calibrated_glass_tier_in_both_appearances() {
        for role in ["card", "composer-surface", "composer-queue"] {
            let color = white();
            assert_eq!(
                wallpaper_surface(role, color, true).a,
                WallpaperSurfaces::DARK.elevated,
                "{role} takes the dark elevated glass tier"
            );
            assert_eq!(
                wallpaper_surface(role, color, false).a,
                WallpaperSurfaces::LIGHT.elevated,
                "{role} takes the light elevated glass tier"
            );
        }
    }

    /// Light surfaces need higher veil coverage than dark surfaces so dark
    /// wallpaper shadows never collapse dark text contrast, while dark floating
    /// sheets stay genuinely translucent instead of smothering the wallpaper.
    #[test]
    fn glass_tiers_maintain_optical_legibility_and_translucency_bounds() {
        const {
            assert!(
                WallpaperSurfaces::LIGHT.base > WallpaperSurfaces::DARK.base,
                "light base must lift dark wallpaper regions above contrast floors"
            );
            assert!(
                WallpaperSurfaces::LIGHT.raised > WallpaperSurfaces::DARK.raised,
                "light raised panels must stay firmer than dark ones"
            );
            assert!(
                WallpaperSurfaces::DARK.effective_sheet_coverage() < 0.75,
                "dark floating sheets must stay visibly translucent over a wallpaper"
            );
            assert!(
                WallpaperSurfaces::LIGHT.effective_sheet_coverage() >= 0.75
                    && WallpaperSurfaces::LIGHT.effective_sheet_coverage() <= 0.85,
                "light floating sheets must balance crisp legibility with wallpaper glow"
            );
        }
        for surfaces in [WallpaperSurfaces::DARK, WallpaperSurfaces::LIGHT] {
            assert!(surfaces.base > 0.0, "the page is never fully clear");
            assert!(
                surfaces.sheet_lift > 0.0 && surfaces.sheet_lift < surfaces.base,
                "floating sheet lift is a gentle step over the desk, not a second full base"
            );
            assert!(
                surfaces.raised > surfaces.base,
                "raised panels sit above the base surface"
            );
            assert!(
                surfaces.elevated > surfaces.raised && surfaces.elevated < 1.0,
                "elevated plates stay grounded yet keep subtle glass translucency"
            );
        }
    }

    #[test]
    fn only_containers_take_a_wallpaper_alpha() {
        for role in [
            "foreground",
            "muted-foreground",
            "border",
            "sidebar-border",
            "input",
            "ring",
            "primary",
            "destructive",
            "select",
            "list-active",
            "sidebar-accent",
            "chart-2",
        ] {
            assert_eq!(
                wallpaper_surface(role, white(), true),
                white(),
                "{role} is not a container"
            );
            assert_eq!(wallpaper_surface(role, white(), false), white());
        }
        for role in ["background", "sidebar", "table-head", "table_head"] {
            assert!(wallpaper_surface_alpha(role, true).is_some());
            assert!(wallpaper_surface_alpha(role, false).is_some());
        }
    }

    /// The legacy tokens are what the framework paints a window's base plate and
    /// every tooltip from. They stay authored: a translucent base plate would
    /// let whatever is behind the window show through it.
    #[test]
    fn the_legacy_component_tokens_stay_authored() {
        let mut theme = opaque_theme();
        let background = theme.tokens.background.color;
        let popover = theme.tokens.popover.color;

        let_wallpaper_through(&mut theme, true);

        assert_eq!(theme.tokens.background.color, background);
        assert_eq!(theme.tokens.popover.color, popover);
    }

    /// A client maps a role and the framework bridge maps the same role, so the
    /// pass can run twice over one theme. Setting the alpha rather than
    /// multiplying it is what makes that safe.
    #[test]
    fn fading_twice_lands_on_the_same_color() {
        for is_dark in [true, false] {
            let mut once = opaque_theme();
            let_wallpaper_through(&mut once, is_dark);
            let mut twice = once.clone();
            let_wallpaper_through(&mut twice, is_dark);

            assert_eq!(twice.colors.background, once.colors.background);
            assert_eq!(twice.colors.group_box, once.colors.group_box);
            assert_eq!(twice.colors.scrollbar_thumb, once.colors.scrollbar_thumb);
        }
    }
}
