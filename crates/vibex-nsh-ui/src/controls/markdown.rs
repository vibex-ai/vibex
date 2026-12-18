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
