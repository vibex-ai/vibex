//! Semantic theme tokens for `vibex-office-ui`, derived strictly from
//! [`vibex_nsh_ui::NshTheme`] with concentric floating-island and sub-well
//! surfaces across all 36 built-in light and dark themes.

use nsh_core::prelude::*;
use vibex_nsh_ui::{NshTheme, mix_hsla, with_alpha};

use crate::bridge::{OfficeMetafileBackdrop, OfficeUiSnapshot};

pub const TOOLBAR_HEIGHT_PX: f32 = 40.0;
pub const FORMULA_BAR_HEIGHT_PX: f32 = 30.0;
pub const STATUS_BAR_HEIGHT_PX: f32 = 26.0;
pub const FLOATING_EDGE_INSET_PX: f32 = 12.0;
pub const FLOATING_BOTTOM_CLEARANCE_PX: f32 = 68.0;
pub const NAVIGATOR_WIDTH_PX: f32 = 204.0;
pub const REVIEW_DRAWER_WIDTH_PX: f32 = 292.0;
pub const COMPACT_BREAKPOINT_PX: f32 = 860.0;

#[derive(Clone, Copy)]
pub struct OfficeTheme {
    pub base: NshTheme,
    /// Full-bleed recessed spatial canvas ground behind pages, slides, and floating islands.
    pub stage_well_bg: Hsla,
    /// Elevated rounded floating island surface (`Left Card`, `Right Review Card`, `Bottom Pods`).
    pub island_bg: Hsla,
    /// Specular hairline rim separating floating islands cleanly from light and dark grounds.
    pub island_rim: Hsla,
    /// Concentric inner sub-well surface inside mode capsules and floating tool pods.
    pub sub_well_bg: Hsla,
    /// Subtle accent fill for the AI co-authoring action inside the bottom floating pod.
    pub ai_pill_bg: Hsla,
    pub ai_pill_border: Hsla,
    /// Audited print-paper / white slide canvas surface (document content ground).
    pub paper_surface: Hsla,
    pub paper_border: Hsla,
    /// Selection frame and subtle wash for active paragraphs, cells, and shapes.
    pub selection_border: Hsla,
    pub selection_wash: Hsla,
    /// Form-fill content-control highlight frame and tint.
    pub form_field_border: Hsla,
    pub form_field_wash: Hsla,
    /// Pending Agent/Bot proposal highlight border and wash.
    pub proposal_border: Hsla,
    pub proposal_wash: Hsla,
    /// Semantic diff additions and removals.
    pub diff_added_bg: Hsla,
    pub diff_added_fg: Hsla,
    pub diff_removed_bg: Hsla,
    pub diff_removed_fg: Hsla,
}

impl OfficeTheme {
    pub fn from_snapshot(snap: &OfficeUiSnapshot) -> Self {
        let base = match snap.theme_palette {
            Some(palette) => NshTheme::from_palette(palette),
            None => NshTheme::for_mode(snap.dark_mode),
        };
        let stage_well_bg = if base.dark {
            mix_hsla(base.canvas_bg, base.fg, 0.03)
        } else {
            mix_hsla(base.canvas_bg, base.fg, 0.04)
        };
        let island_bg = if base.dark {
            mix_hsla(base.card_surface, base.fg, 0.025)
        } else {
            base.card_surface
        };
        let island_rim = if base.dark {
            with_alpha(base.fg, 0.15)
        } else {
            with_alpha(base.fg, 0.12)
        };
        let sub_well_bg = if base.dark {
            mix_hsla(base.canvas_bg, base.fg, 0.055)
        } else {
            mix_hsla(base.canvas_bg, base.fg, 0.05)
        };
        let ai_pill_bg = with_alpha(base.primary, if base.dark { 0.20 } else { 0.13 });
        let ai_pill_border = with_alpha(base.primary, if base.dark { 0.42 } else { 0.32 });

        // Document print pages and slides preserve authored light print fidelity while
        // sitting cleanly on a subtle hairline border in both appearances.
        let paper_surface: Hsla = rgb(0xFFFFFF).into();
        let paper_border = if base.dark {
            with_alpha(base.fg, 0.16)
        } else {
            with_alpha(base.fg, 0.12)
        };

        Self {
            base,
            stage_well_bg,
            island_bg,
            island_rim,
            sub_well_bg,
            ai_pill_bg,
            ai_pill_border,
            paper_surface,
            paper_border,
            selection_border: base.primary,
            selection_wash: with_alpha(base.primary, if base.dark { 0.18 } else { 0.12 }),
            form_field_border: with_alpha(base.info, 0.72),
            form_field_wash: with_alpha(base.info, if base.dark { 0.16 } else { 0.10 }),
            proposal_border: base.warning,
            proposal_wash: with_alpha(base.warning, if base.dark { 0.20 } else { 0.13 }),
            diff_added_bg: with_alpha(base.success, if base.dark { 0.18 } else { 0.12 }),
            diff_added_fg: base.success,
            diff_removed_bg: with_alpha(base.danger, if base.dark { 0.18 } else { 0.12 }),
            diff_removed_fg: base.danger,
        }
    }

    pub fn metafile_backdrop_bg(&self, mode: OfficeMetafileBackdrop) -> Hsla {
        match mode {
            OfficeMetafileBackdrop::Checkerboard => self.base.tile_surface,
            OfficeMetafileBackdrop::Light => rgb(0xF8FAFC).into(),
            OfficeMetafileBackdrop::Dark => rgb(0x111827).into(),
        }
    }
}
