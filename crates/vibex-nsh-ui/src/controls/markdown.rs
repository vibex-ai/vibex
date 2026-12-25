//! Native Markdown renderer via `nsh_base::text_view` with clickable links.

use nsh_base::text_view;
use nsh_core::prelude::*;

use crate::theme::NshTheme;

/// Render Markdown content via `nsh_base::text_view`, falling back to a muted
/// placeholder when `content` is blank.
pub fn markdown_view(
    content: String,
    empty_fallback: &'static str,
    theme: NshTheme,
    on_open_url: impl Fn(String) + 'static,
) -> AnyElement {
    if content.trim().is_empty() {
        return text(empty_fallback)
            .text_size(px(12.5))
            .text_color(theme.fg_muted)
            .into_element();
    }

    text_view()
        .w_full()
        .markdown(content)
        .selectable(true)
        .text_size(px(12.5))
        .line_height(px(19.5))
        .text_color(theme.fg)
        .on_link_press(move |ev: &nsh_base::text_view::TextViewLinkPressEvent| {
            on_open_url(ev.url.to_string());
        })
        .into_element()
}

/// Render Markdown content via `nsh_base::text_view` with both link-press and
/// inline image-press callbacks (used for lightbox zoom on plugin READMEs).
pub fn markdown_view_with_image_press(
    content: String,
    empty_fallback: &'static str,
    theme: NshTheme,
    on_open_url: impl Fn(String) + 'static,
    on_image_press: impl Fn(String, String) + 'static,
) -> AnyElement {
    if content.trim().is_empty() {
        return text(empty_fallback)
            .text_size(px(12.5))
            .text_color(theme.fg_muted)
            .into_element();
    }

    text_view()
        .w_full()
        .markdown(content)
        .selectable(true)
        .text_size(px(12.5))
        .line_height(px(19.5))
        .text_color(theme.fg)
        .on_link_press(move |ev: &nsh_base::text_view::TextViewLinkPressEvent| {
            on_open_url(ev.url.to_string());
        })
        .on_image_press(move |img: &nsh_base::text_view::Image| {
            on_image_press(img.src.clone(), img.alt.clone());
        })
        .into_element()
}
