//! Read-only `.emf` / `.wmf` vector metafile stage (`metafile_stage.rs`).
//!
//! Renders sanitized script-free SVG vectors inside a zoomable stage with
//! backdrop toggles (`Checkerboard` / `Light` / `Dark`) and 1-click export.

use std::sync::Arc;

use nsh_core::prelude::*;
use vibex_core::OfficeExportFormat;
use vibex_nsh_ui::{empty_state, ghost_btn, icons, secondary_btn};

use crate::{
    bridge::{OfficeBridge, OfficeMetafileBackdrop, OfficeUiCommand, OfficeUiSnapshot},
    theme::{FLOATING_BOTTOM_CLEARANCE_PX, OfficeTheme},
};

pub fn render_metafile_stage(
    snap: &OfficeUiSnapshot,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    let scale = (snap.zoom_percent.clamp(50, 300) as f32) / 100.0;

    let b_chk = Arc::clone(&bridge);
    let b_light = Arc::clone(&bridge);
    let b_dark = Arc::clone(&bridge);
    let b_png = Arc::clone(&bridge);

    let sub_bar = view()
        .w_full()
        .h(px(32.0))
        .px(px(12.0))
        .flex_shrink_0()
        .bg(base.card_surface)
        .border_b_1()
        .border_color(base.divider_border)
        .flex_row()
        .items_center()
        .justify_between()
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(
                    text(locale.tr("Backdrop", "画布底色", "畫布底色"))
                        .text_size(px(11.5))
                        .text_color(base.fg_muted),
                )
                .child(ghost_btn(
                    locale.tr("Neutral", "中性", "中性"),
                    None,
                    snap.metafile_backdrop == OfficeMetafileBackdrop::Checkerboard,
                    false,
                    24.0,
                    base,
                    move || {
                        b_chk.send(OfficeUiCommand::SetMetafileBackdrop(
                            OfficeMetafileBackdrop::Checkerboard,
                        ))
                    },
                ))
                .child(ghost_btn(
                    locale.tr("Light", "浅色", "淺色"),
                    Some(icons::sun()),
                    snap.metafile_backdrop == OfficeMetafileBackdrop::Light,
                    false,
                    24.0,
                    base,
                    move || {
                        b_light.send(OfficeUiCommand::SetMetafileBackdrop(
                            OfficeMetafileBackdrop::Light,
                        ))
                    },
                ))
                .child(ghost_btn(
                    locale.tr("Dark", "深色", "深色"),
                    Some(icons::moon()),
                    snap.metafile_backdrop == OfficeMetafileBackdrop::Dark,
                    false,
                    24.0,
                    base,
                    move || {
                        b_dark.send(OfficeUiCommand::SetMetafileBackdrop(
                            OfficeMetafileBackdrop::Dark,
                        ))
                    },
                )),
        )
        .child(secondary_btn(
            locale.tr("Export PNG", "导出 PNG", "匯出 PNG"),
            Some(icons::download()),
            snap.busy,
            false,
            24.0,
            base,
            move || b_png.send(OfficeUiCommand::ExportArtifact(OfficeExportFormat::Png)),
        ));

    let Some(meta) = snap.metafile.as_ref() else {
        return view()
            .w_full()
            .h_full()
            .flex_col()
            .bg(theme.stage_well_bg)
            .child(sub_bar)
            .child(view().flex_1().w_full().p(px(24.0)).child(empty_state(
                icons::palette(),
                locale.tr(
                    "Converting vector metafile",
                    "正在转换矢量图元文件",
                    "正在轉換向量圖元檔案",
                ),
                None,
                None,
                base,
            )))
            .into_element();
    };

    let display_w = ((meta.width_px.max(120) as f32) * scale).round();
    let display_h = ((meta.height_px.max(90) as f32) * scale).round();
    let backdrop = theme.metafile_backdrop_bg(snap.metafile_backdrop);

    let vector_card = view()
        .w(px(display_w))
        .h(px(display_h))
        .p(px(16.0))
        .rounded(px(8.0))
        .bg(backdrop)
        .border_1()
        .border_color(theme.paper_border)
        .shadow_md()
        .flex_row()
        .items_center()
        .justify_center()
        .child(svg(meta.svg_src.clone()).w_full().h_full());

    view()
        .w_full()
        .h_full()
        .flex_col()
        .bg(theme.stage_well_bg)
        .child(sub_bar)
        .child(
            scroll().flex_1().w_full().child(
                view()
                    .w_full()
                    .pt(px(24.0))
                    .pb(px(FLOATING_BOTTOM_CLEARANCE_PX + 20.0))
                    .px(px(24.0))
                    .flex_col()
                    .items_center()
                    .child(vector_card),
            ),
        )
        .into_element()
}
