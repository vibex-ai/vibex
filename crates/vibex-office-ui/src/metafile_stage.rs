//! Read-only persistent `.emf` / `.wmf` vector metafile stage (`metafile_stage.rs`).
//!
//! Renders sanitized script-free SVG vectors inside a persistent `Scroll` host
//! with backdrop toggles (`Checkerboard` / `Light` / `Dark`) and 1-click export.

use std::sync::Arc;

use nsh_core::prelude::*;
use vibex_core::OfficeExportFormat;
use vibex_nsh_ui::{empty_state, ghost_btn, icons, secondary_btn};

use crate::{
    bridge::{OfficeBridge, OfficeMetafileBackdrop, OfficeUiCommand, OfficeUiSnapshot},
    theme::{FLOATING_BOTTOM_CLEARANCE_PX, OfficeTheme},
};

pub fn render_persistent_metafile_stage(
    effective_snap: Memo<Arc<OfficeUiSnapshot>>,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let h_scroll_ref = element_ref();
    let last_h_scroll_serial = signal(0_u64);
    {
        let h_ref = h_scroll_ref;
        effect(move || {
            if let Some((serial, dx)) = effective_snap.with(|s| s.h_scroll_request)
                && serial > last_h_scroll_serial.get_untracked()
            {
                last_h_scroll_serial.set(serial);
                h_ref.scroll_by(Point {
                    x: Points(dx),
                    y: Points::ZERO,
                });
            }
        });
    }

    let b_bar = Arc::clone(&bridge);
    view()
        .w_full()
        .h_full()
        .flex_col()
        .bg(move || OfficeTheme::from_snapshot(&effective_snap.get()).stage_well_bg)
        .child(dynamic(move || {
            let snap = effective_snap.get();
            let theme = OfficeTheme::from_snapshot(&snap);
            render_metafile_subbar(&snap, theme, Arc::clone(&b_bar))
        }))
        .child(
            scroll().flex_1().w_full().child(
                scroll()
                    .horizontal()
                    .element_ref(&h_scroll_ref)
                    .w_full()
                    .child(dynamic(move || {
                        let snap = effective_snap.get();
                        let theme = OfficeTheme::from_snapshot(&snap);
                        let locale = snap.locale;
                        let base = theme.base;
                        let Some(meta) = snap.metafile.as_ref() else {
                            return view()
                                .min_w(relative(1.0))
                                .p(px(24.0))
                                .child(empty_state(
                                    icons::palette(),
                                    locale.tr(
                                        "Converting vector metafile",
                                        "正在转换矢量图元文件",
                                        "正在轉換向量圖元檔案",
                                    ),
                                    None,
                                    None,
                                    base,
                                ))
                                .into_element();
                        };
                        let scale = (snap.zoom_percent.clamp(50, 300) as f32) / 100.0;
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
                            .min_w(relative(1.0))
                            .pt(px(24.0))
                            .pb(px(FLOATING_BOTTOM_CLEARANCE_PX + 20.0))
                            .px(px(24.0))
                            .flex_col()
                            .items_center()
                            .child(vector_card)
                            .into_element()
                    })),
            ),
        )
        .into_element()
}

fn render_metafile_subbar(
    snap: &OfficeUiSnapshot,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    let b_chk = Arc::clone(&bridge);
    let b_light = Arc::clone(&bridge);
    let b_dark = Arc::clone(&bridge);
    let b_png = bridge;

    view()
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
        ))
        .into_element()
}
