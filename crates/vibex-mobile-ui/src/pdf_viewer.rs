//! Compact Native Shell (`nsh`) Paged PDF Viewer for Vibex Mobile.
//!
//! Built on the shared `vibex_nsh_ui::workbench` concentric floating-island
//! shell so Mobile PDF shares one visual language with Mobile Office and future
//! file workbenches:
//! - `40 px` top spatial bar with page badge (`1 / N`) and `Quote` (`@path#p=N`)
//! - Centered, zoomable, scrollable page canvas (`PtrEqArc` zero-copy image)
//! - Concentric bottom floating capsule (`[ ‹ 1 / N › ]` + `[ − 100% + ]`)

#![forbid(unsafe_code)]

use std::sync::Arc;

use futures_util::StreamExt as _;
use nsh_core::{
    element::{ImageSrc, image},
    prelude::*,
};
use vibex_nsh_ui::{
    NshBridge, NshLocale, PtrEqArc, icons,
    workbench::{
        FLOATING_BOTTOM_CLEARANCE, SpatialWorkbenchTheme, bottom_floating_dock_frame,
        floating_pod_shell, pod_icon_btn, pod_text_btn, spatial_top_bar, sub_well,
        zoom_stepper_well,
    },
};

pub const MOBILE_PDF_MIN_ZOOM: u16 = 75;
pub const MOBILE_PDF_MAX_ZOOM: u16 = 250;
pub const MOBILE_PDF_ZOOM_STEP: u16 = 25;

#[derive(Debug, Clone, PartialEq)]
pub struct MobilePdfUiSnapshot {
    pub revision: u64,
    pub locale: NshLocale,
    pub dark_mode: bool,
    pub title: String,
    pub path: String,
    pub page_count: usize,
    /// Zero-based active page index.
    pub current_page: usize,
    pub zoom_percent: u16,
    /// Base64 PNG data URI wrapped in pointer-equal `PtrEqArc` for O(1) diffing.
    pub page_image_uri: Option<PtrEqArc<String>>,
    pub page_width_pt: f32,
    pub page_height_pt: f32,
    pub loading: bool,
    pub page_loading: bool,
    pub error: Option<String>,
}

impl Default for MobilePdfUiSnapshot {
    fn default() -> Self {
        Self {
            revision: 0,
            locale: NshLocale::En,
            dark_mode: false,
            title: String::new(),
            path: String::new(),
            page_count: 0,
            current_page: 0,
            zoom_percent: 100,
            page_image_uri: None,
            page_width_pt: 595.0,
            page_height_pt: 842.0,
            loading: true,
            page_loading: false,
            error: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MobilePdfCommand {
    PrevPage,
    NextPage,
    GoToPage(usize),
    SetZoomPercent(u16),
    ResetZoom,
    QuotePage,
    Retry,
}

pub type MobilePdfBridge = NshBridge<Arc<MobilePdfUiSnapshot>, MobilePdfCommand>;

/// Clamps a zoom percentage into `[MOBILE_PDF_MIN_ZOOM, MOBILE_PDF_MAX_ZOOM]`.
pub const fn clamp_mobile_pdf_zoom(zoom_percent: u16) -> u16 {
    if zoom_percent < MOBILE_PDF_MIN_ZOOM {
        MOBILE_PDF_MIN_ZOOM
    } else if zoom_percent > MOBILE_PDF_MAX_ZOOM {
        MOBILE_PDF_MAX_ZOOM
    } else {
        zoom_percent
    }
}

/// Clamps a zero-based page index against `page_count`.
pub const fn clamp_mobile_pdf_page(page_index: usize, page_count: usize) -> usize {
    if page_count == 0 {
        0
    } else if page_index >= page_count {
        page_count - 1
    } else {
        page_index
    }
}

/// Formats a conversation grounding citation for the current 0-based PDF page.
pub fn format_pdf_page_quote(path: &str, page_index_zero_based: usize) -> String {
    format!("@{path}#p={}", page_index_zero_based.saturating_add(1))
}

pub fn render_mobile_pdf_viewer(bridge: Arc<MobilePdfBridge>) -> AnyElement {
    let snapshot = signal(bridge.latest_snapshot());
    let mut rx = bridge.subscribe_snapshots();
    spawn(async move {
        while let Some(mut next) = rx.next().await {
            while let Ok(newer) = rx.try_recv() {
                next = newer;
            }
            snapshot.set(next);
        }
    });

    view()
        .flex_1()
        .w_full()
        .h_full()
        .min_h(px(0.0))
        .min_w(px(0.0))
        .child(dynamic(move || {
            let snap = snapshot.get();
            render_pdf_shell(Arc::clone(&bridge), &snap)
        }))
        .into_element()
}

fn render_pdf_shell(bridge: Arc<MobilePdfBridge>, snap: &MobilePdfUiSnapshot) -> AnyElement {
    let theme = SpatialWorkbenchTheme::from_palette_or_mode(None, snap.dark_mode);
    let base = theme.base;
    let locale = snap.locale;

    let page_badge = if snap.page_count > 0 {
        format!("{} / {}", snap.current_page + 1, snap.page_count)
    } else {
        "PDF".to_string()
    };

    let quote_bridge = Arc::clone(&bridge);
    let top_bar = spatial_top_bar(
        view()
            .flex_1()
            .min_w(px(0.0))
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(
                svg(icons::file_text())
                    .size(px(14.0))
                    .flex_shrink_0()
                    .text_color(base.fg_muted),
            )
            .child(
                text(snap.title.clone())
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(base.fg)
                    .truncate(),
            ),
        view()
            .px(px(8.0))
            .h(px(22.0))
            .rounded(px(7.0))
            .bg(theme.sub_well_bg)
            .flex_row()
            .items_center()
            .child(
                text(page_badge.clone())
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(base.fg_muted),
            ),
        pod_text_btn(
            locale.tr("Quote", "引用", "引用"),
            None,
            false,
            snap.page_count == 0,
            theme,
            move || quote_bridge.send(MobilePdfCommand::QuotePage),
        ),
        theme,
    );

    let stage_body: AnyElement = if let Some(err) = snap.error.as_deref() {
        let retry_bridge = Arc::clone(&bridge);
        view()
            .flex_1()
            .w_full()
            .min_h(px(0.0))
            .px(px(24.0))
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(10.0))
            .child(
                text(locale.tr("Unable to preview PDF", "无法预览 PDF", "無法預覽 PDF"))
                    .text_size(px(14.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(base.fg),
            )
            .child(
                text(err.to_string())
                    .text_size(px(12.0))
                    .text_color(base.fg_muted),
            )
            .child(pod_text_btn(
                locale.tr("Retry", "重试", "重試"),
                Some(icons::refresh()),
                false,
                false,
                theme,
                move || retry_bridge.send(MobilePdfCommand::Retry),
            ))
            .into_element()
    } else if snap.loading && snap.page_image_uri.is_none() {
        view()
            .flex_1()
            .w_full()
            .min_h(px(0.0))
            .flex_col()
            .items_center()
            .justify_center()
            .child(
                text(locale.tr("Loading PDF", "正在加载 PDF", "正在載入 PDF"))
                    .text_size(px(13.0))
                    .text_color(base.fg_muted),
            )
            .into_element()
    } else {
        let zoom_ratio = f32::from(clamp_mobile_pdf_zoom(snap.zoom_percent)) / 100.0;
        let aspect = (snap.page_height_pt / snap.page_width_pt.max(1.0)).clamp(0.4, 2.6);
        let base_w = 340.0_f32;
        let card_w = (base_w * zoom_ratio).clamp(240.0, 960.0);
        let card_h = card_w * aspect;
        let img_uri = snap.page_image_uri.as_ref().map(|u| (**u).clone());

        scroll()
            .flex_1()
            .w_full()
            .min_h(px(0.0))
            .child(
                view()
                    .w_full()
                    .pt(px(16.0))
                    .pb(px(FLOATING_BOTTOM_CLEARANCE + 16.0))
                    .px(px(12.0))
                    .flex_col()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        view()
                            .w(px(card_w))
                            .h(px(card_h))
                            .rounded(px(8.0))
                            .overflow_hidden()
                            .bg(base.card_surface)
                            .border_1()
                            .border_color(theme.island_rim)
                            .shadow_md()
                            .items_center()
                            .justify_center()
                            .child(match img_uri {
                                Some(uri) => image(ImageSrc::from(uri))
                                    .w_full()
                                    .h_full()
                                    .object_fit(nsh_core::ResizeMode::Contain)
                                    .into_element(),
                                None => text(locale.tr(
                                    "Rendering page",
                                    "正在渲染页面",
                                    "正在渲染頁面",
                                ))
                                .text_size(px(12.5))
                                .text_color(base.fg_muted)
                                .into_element(),
                            }),
                    )
                    .when(snap.page_loading, |el| {
                        el.child(
                            text(locale.tr("Updating page", "正在更新页面", "正在更新頁面"))
                                .text_size(px(11.5))
                                .text_color(base.fg_muted),
                        )
                    }),
            )
            .into_element()
    };

    let show_dock = snap.page_count > 0 && snap.error.is_none();
    let prev_disabled = snap.current_page == 0;
    let next_disabled = snap.current_page + 1 >= snap.page_count;
    let zoom = clamp_mobile_pdf_zoom(snap.zoom_percent);

    let prev_bridge = Arc::clone(&bridge);
    let next_bridge = Arc::clone(&bridge);
    let zoom_out_bridge = Arc::clone(&bridge);
    let zoom_reset_bridge = Arc::clone(&bridge);
    let zoom_in_bridge = Arc::clone(&bridge);

    let dock = bottom_floating_dock_frame(
        view().w(px(0.0)),
        floating_pod_shell(theme)
            .child(
                sub_well(theme)
                    .child(pod_icon_btn(
                        icons::chevron_left(),
                        false,
                        prev_disabled,
                        theme,
                        move || prev_bridge.send(MobilePdfCommand::PrevPage),
                    ))
                    .child(
                        view().px(px(6.0)).child(
                            text(page_badge)
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(base.fg),
                        ),
                    )
                    .child(pod_icon_btn(
                        icons::chevron_right(),
                        false,
                        next_disabled,
                        theme,
                        move || next_bridge.send(MobilePdfCommand::NextPage),
                    )),
            )
            .child(zoom_stepper_well(
                zoom,
                MOBILE_PDF_MIN_ZOOM,
                MOBILE_PDF_MAX_ZOOM,
                locale,
                theme,
                move || {
                    zoom_out_bridge.send(MobilePdfCommand::SetZoomPercent(
                        zoom.saturating_sub(MOBILE_PDF_ZOOM_STEP),
                    ))
                },
                move || zoom_reset_bridge.send(MobilePdfCommand::ResetZoom),
                move || {
                    zoom_in_bridge.send(MobilePdfCommand::SetZoomPercent(
                        zoom.saturating_add(MOBILE_PDF_ZOOM_STEP),
                    ))
                },
            )),
        view().w(px(0.0)),
    );

    view()
        .flex_1()
        .w_full()
        .h_full()
        .min_h(px(0.0))
        .min_w(px(0.0))
        .bg(theme.stage_well_bg)
        .flex_col()
        .child(top_bar)
        .child(
            view()
                .relative()
                .flex_1()
                .w_full()
                .min_h(px(0.0))
                .child(stage_body)
                .when(show_dock, |el| el.child(dock)),
        )
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mobile_pdf_clamping_and_quote_formatting_are_stable() {
        assert_eq!(clamp_mobile_pdf_zoom(20), MOBILE_PDF_MIN_ZOOM);
        assert_eq!(clamp_mobile_pdf_zoom(125), 125);
        assert_eq!(clamp_mobile_pdf_zoom(500), MOBILE_PDF_MAX_ZOOM);

        assert_eq!(clamp_mobile_pdf_page(5, 0), 0);
        assert_eq!(clamp_mobile_pdf_page(0, 4), 0);
        assert_eq!(clamp_mobile_pdf_page(9, 4), 3);

        assert_eq!(
            format_pdf_page_quote("docs/spec.pdf", 0),
            "@docs/spec.pdf#p=1"
        );
        assert_eq!(
            format_pdf_page_quote("docs/spec.pdf", 11),
            "@docs/spec.pdf#p=12"
        );
    }
}
