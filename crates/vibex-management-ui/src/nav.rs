//! Unified 52px Config Center top navigation bar matching the Repo Hub chrome.
//!
//! Structure:
//! - Left: Config Center title & optional remote host badge (`flex_1`, pinned left)
//! - Center: Recessed segmented pill strip (`Agents`, `Provider`, `Plugins`, `MCP`, `Skills`, `Prompt`)
//! - Right: Live Gateway status pill (`flex_1`, pinned right)

use std::sync::Arc;

use nsh_base::button;
use nsh_core::{element::ImageSrc, prelude::*};
use vibex_desktop_model::ManagementSection;
use vibex_nsh_ui::{NshLocale, NshTheme, icons, status_pill};

use crate::{
    bridge::{ManagementBridge, ManagementCommand, ManagementSnapshot},
    i18n,
    mcp::McpLocalState,
    overlays::ConfirmModalState,
    prompts::PromptsLocalState,
    skills::SkillsLocalState,
};

/// Responsive breakpoint below which compact header rules apply.
pub const COMPACT_LAYOUT_MAX_WIDTH: f32 = 820.0;

struct NavEntry {
    section: ManagementSection,
    label: &'static str,
    icon: ImageSrc,
    count: usize,
    gateway_running: bool,
    attention_dot: bool,
}

#[derive(Clone, Copy, Default)]
struct NavAttentionFlags {
    mcp: bool,
    skills: bool,
    prompts: bool,
}

#[derive(Clone)]
struct NavUnsavedContext {
    mcp_dirty: bool,
    mcp_name: Option<String>,
    skills_dirty: bool,
    skill_name: Option<String>,
    prompts_dirty: bool,
    prompt_identity: (Option<String>, Option<String>),
}

fn nav_entries(snap: &ManagementSnapshot, attention: NavAttentionFlags) -> Vec<NavEntry> {
    let locale = snap.locale;
    vec![
        NavEntry {
            section: ManagementSection::Agents,
            label: i18n::nav_agents_label(locale),
            icon: icons::bot(),
            count: snap.nav.agents_count,
            gateway_running: false,
            attention_dot: false,
        },
        NavEntry {
            section: ManagementSection::Providers,
            label: i18n::nav_providers_label(locale),
            icon: icons::server(),
            count: snap.nav.providers_count,
            gateway_running: snap.nav.gateway_running,
            attention_dot: false,
        },
        NavEntry {
            section: ManagementSection::Plugins,
            label: i18n::nav_plugins_label(locale),
            icon: icons::extension_puzzle(),
            count: snap.nav.plugins_count,
            gateway_running: false,
            attention_dot: snap.nav.plugins_attention,
        },
        NavEntry {
            section: ManagementSection::Mcp,
            label: i18n::nav_mcp_label(locale),
            icon: icons::plug(),
            count: snap.nav.mcp_count,
            gateway_running: false,
            attention_dot: attention.mcp,
        },
        NavEntry {
            section: ManagementSection::Skills,
            label: i18n::nav_skills_label(locale),
            icon: icons::sparkles(),
            count: snap.nav.skills_count,
            gateway_running: false,
            attention_dot: attention.skills,
        },
        NavEntry {
            section: ManagementSection::PromptsHooks,
            label: i18n::nav_prompts_label(locale),
            icon: icons::file_text(),
            count: snap.nav.prompts_count,
            gateway_running: false,
            attention_dot: attention.prompts,
        },
    ]
}

fn section_matches(entry: ManagementSection, active: ManagementSection) -> bool {
    entry == active
        || (entry == ManagementSection::Providers && active == ManagementSection::Gateway)
}

#[allow(clippy::too_many_arguments)]
fn request_section(
    target: ManagementSection,
    active: ManagementSection,
    mcp_local: McpLocalState,
    skills_local: SkillsLocalState,
    prompts_local: PromptsLocalState,
    unsaved: NavUnsavedContext,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    bridge: &Arc<ManagementBridge>,
    on_reset_active: &Arc<dyn Fn(ManagementSection)>,
) {
    let has_unsaved_mcp =
        active == ManagementSection::Mcp && (mcp_local.is_dirty_untracked() || unsaved.mcp_dirty);
    let has_unsaved_skill = active == ManagementSection::Skills
        && (skills_local.is_dirty_untracked() || unsaved.skills_dirty);
    let has_unsaved_prompt = active == ManagementSection::PromptsHooks
        && (prompts_local.is_dirty_untracked() || unsaved.prompts_dirty);
    let prompt_editor_open = prompts_local.editor_open.get_untracked();

    if section_matches(target, active) {
        if has_unsaved_mcp {
            confirm_modal.set(Some(ConfirmModalState::DiscardMcpEditor {
                name: unsaved.mcp_name,
            }));
            return;
        }
        if has_unsaved_skill {
            confirm_modal.set(Some(ConfirmModalState::DiscardSkillEditor {
                name: unsaved.skill_name,
            }));
            return;
        }
        if has_unsaved_prompt {
            if prompt_editor_open {
                confirm_modal.set(Some(ConfirmModalState::DiscardPromptBackToList {
                    prompt_name: unsaved.prompt_identity.1,
                }));
            } else {
                prompts_local.editor_open.set(true);
            }
            return;
        }
        on_reset_active(target);
        return;
    }

    if has_unsaved_mcp {
        confirm_modal.set(Some(ConfirmModalState::DiscardMcpChanges {
            target_section: target,
            name: unsaved.mcp_name,
        }));
        return;
    }
    if has_unsaved_skill {
        confirm_modal.set(Some(ConfirmModalState::DiscardSkillChanges {
            target_section: target,
            name: unsaved.skill_name,
        }));
        return;
    }
    if has_unsaved_prompt {
        confirm_modal.set(Some(ConfirmModalState::DiscardPromptChanges {
            target_section: target,
            prompt_id: unsaved.prompt_identity.0,
            prompt_name: unsaved.prompt_identity.1,
            editor_was_open: prompt_editor_open,
        }));
        return;
    }
    bridge.send(ManagementCommand::SelectSection {
        section: target,
        discard_dirty: false,
    });
}

/// Clean `52px` top navigation bar matching the Repo Hub's centered pill-track
/// navigation aesthetic across all five Config Center sections.
#[allow(clippy::too_many_arguments)]
pub fn render_top_nav_bar(
    snap: &ManagementSnapshot,
    compact: bool,
    mcp_local: McpLocalState,
    skills_local: SkillsLocalState,
    prompts_local: PromptsLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    providers_detail_open: Signal<bool>,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
    on_reset_active: impl Fn(ManagementSection) + 'static,
) -> AnyElement {
    let locale = snap.locale;
    let active = snap.active_section;
    let attention = NavAttentionFlags {
        mcp: mcp_local.is_dirty() || snap.mcp.dirty,
        skills: skills_local.is_dirty() || snap.skills.dirty,
        prompts: prompts_local.is_dirty() || snap.prompts.dirty,
    };
    let unsaved = NavUnsavedContext {
        mcp_dirty: snap.mcp.dirty,
        mcp_name: mcp_local.active_editor_name(snap),
        skills_dirty: snap.skills.dirty,
        skill_name: skills_local.active_editor_name(snap),
        prompts_dirty: snap.prompts.dirty,
        prompt_identity: prompts_local.active_prompt_identity(snap),
    };
    let on_reset_active: Arc<dyn Fn(ManagementSection)> = Arc::new(on_reset_active);

    // Center: Segmented Pill Track (Repo Hub chrome)
    let mut tab_strip = view()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .gap(px(2.0))
        .p(px(3.0))
        .rounded(px(10.0))
        .bg(theme.pill_track);

    for entry in nav_entries(snap, attention) {
        let is_active = section_matches(entry.section, active);
        let b = bridge.clone();
        let reset_cb = on_reset_active.clone();
        let target = entry.section;
        let entry_unsaved = unsaved.clone();

        let bg: Hsla = if is_active {
            theme.surface_card
        } else {
            rgba(0x00000000).into()
        };
        let hover_bg = if is_active {
            theme.surface_card
        } else {
            theme.surface_hover
        };
        let fg = if is_active { theme.fg } else { theme.fg_muted };

        let mut item = button()
            .on_press(move || {
                request_section(
                    target,
                    active,
                    mcp_local,
                    skills_local,
                    prompts_local,
                    entry_unsaved.clone(),
                    confirm_modal,
                    &b,
                    &reset_cb,
                )
            })
            .flex_row()
            .items_center()
            .flex_shrink_0()
            .gap(px(5.5))
            .h(px(28.0))
            .px(px(10.5))
            .rounded(px(7.5))
            .bg(bg)
            .transition_all()
            .duration(140.0)
            .ease_out()
            .hover(move |s| s.bg(hover_bg))
            .child(
                svg(entry.icon)
                    .size(px(13.5))
                    .flex_shrink_0()
                    .text_color(fg),
            )
            .child(
                text(entry.label)
                    .text_size(px(12.5))
                    .font_weight(if is_active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(fg)
                    .truncate(),
            );

        if entry.gateway_running {
            item = item.child(
                view()
                    .size(px(5.5))
                    .rounded_full()
                    .flex_shrink_0()
                    .bg(theme.success),
            );
        } else if entry.attention_dot {
            item = item.child(
                view()
                    .size(px(5.5))
                    .rounded_full()
                    .flex_shrink_0()
                    .bg(theme.warning),
            );
        }

        if entry.count > 0 && !compact {
            item = item.child(
                view()
                    .min_w(px(18.0))
                    .px(px(5.0))
                    .h(px(16.0))
                    .rounded_full()
                    .bg(if is_active {
                        theme.surface_active
                    } else {
                        theme.surface_subtle
                    })
                    .items_center()
                    .justify_center()
                    .flex_shrink_0()
                    .child(
                        text(entry.count.to_string())
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .tabular_nums()
                            .text_color(if is_active { theme.fg } else { theme.fg_muted }),
                    ),
            );
        }

        if is_active {
            item = item.shadow_xs();
        }

        tab_strip = tab_strip.child(item);
    }

    // Left: Config Center anchor (+ remote badge when active)
    let mut left = view()
        .flex_1()
        .min_w(px(0.0))
        .overflow_hidden()
        .flex_row()
        .items_center()
        .justify_start()
        .gap(px(8.0));

    if !compact {
        left = left.child(
            view()
                .flex_row()
                .items_center()
                .gap(px(7.0))
                .min_w(px(0.0))
                .overflow_hidden()
                .child(
                    text(i18n::config_center_title(locale))
                        .flex_shrink(1.0)
                        .min_w(px(0.0))
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg)
                        .truncate(),
                ),
        );
    }

    if let Some(remote) = snap.nav.remote_label.as_deref() {
        left = left.child(status_pill(remote, theme.info, true, theme));
    }

    // Right: Gateway capsule
    let mut right = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .justify_end()
        .gap(px(6.0));

    if !compact && snap.nav.gateway_running {
        let port_label = snap
            .nav
            .gateway_port
            .map(|p| format!("Gateway :{p}"))
            .unwrap_or_else(|| "Gateway".to_string());
        let b_gw = bridge;
        let reset_gw = on_reset_active;
        let gw_unsaved = unsaved;
        let hover_bg = theme.surface_hover;
        right = right.child(
            button()
                .on_press(move || {
                    if active == ManagementSection::Mcp
                        && (mcp_local.is_dirty_untracked() || gw_unsaved.mcp_dirty)
                    {
                        confirm_modal.set(Some(ConfirmModalState::DiscardMcpChanges {
                            target_section: ManagementSection::Gateway,
                            name: gw_unsaved.mcp_name.clone(),
                        }));
                        return;
                    }
                    if active == ManagementSection::Skills
                        && (skills_local.is_dirty_untracked() || gw_unsaved.skills_dirty)
                    {
                        confirm_modal.set(Some(ConfirmModalState::DiscardSkillChanges {
                            target_section: ManagementSection::Gateway,
                            name: gw_unsaved.skill_name.clone(),
                        }));
                        return;
                    }
                    if active == ManagementSection::PromptsHooks
                        && (prompts_local.is_dirty_untracked() || gw_unsaved.prompts_dirty)
                    {
                        confirm_modal.set(Some(ConfirmModalState::DiscardPromptChanges {
                            target_section: ManagementSection::Gateway,
                            prompt_id: gw_unsaved.prompt_identity.0.clone(),
                            prompt_name: gw_unsaved.prompt_identity.1.clone(),
                            editor_was_open: prompts_local.editor_open.get_untracked(),
                        }));
                        return;
                    }
                    if !section_matches(ManagementSection::Providers, active) {
                        request_section(
                            ManagementSection::Providers,
                            active,
                            mcp_local,
                            skills_local,
                            prompts_local,
                            gw_unsaved.clone(),
                            confirm_modal,
                            &b_gw,
                            &reset_gw,
                        );
                    }
                    providers_detail_open.set(true);
                    b_gw.send(ManagementCommand::SelectWorkspaceGateway);
                })
                .h(px(30.0))
                .px(px(10.0))
                .rounded(px(8.0))
                .bg(theme.surface_card)
                .border_1()
                .border_color(theme.card_border)
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .flex_shrink_0()
                .transition_all()
                .duration(120.0)
                .ease_out()
                .hover(move |s| s.bg(hover_bg))
                .child(
                    view()
                        .size(px(6.0))
                        .rounded_full()
                        .flex_shrink_0()
                        .bg(theme.success),
                )
                .child(
                    text(port_label)
                        .text_size(px(11.5))
                        .font_family(SharedString::from("monospace"))
                        .text_color(theme.fg_secondary)
                        .truncate(),
                ),
        );
    }

    if compact {
        return view()
            .relative()
            .w_full()
            .h(px(52.0))
            .flex_shrink_0()
            .px(px(12.0))
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .border_b_1()
            .border_color(theme.divider_border)
            .child(
                scroll()
                    .horizontal()
                    .flex_1()
                    .min_w(px(0.0))
                    .child(tab_strip),
            )
            .into_element();
    }

    view()
        .relative()
        .w_full()
        .h(px(52.0))
        .flex_shrink_0()
        .px(px(16.0))
        .flex_row()
        .items_center()
        .gap(px(12.0))
        .border_b_1()
        .border_color(theme.divider_border)
        .child(left)
        .child(tab_strip)
        .child(right)
        .into_element()
}

/// Section title helper for narrow headers and breadcrumbs.
pub fn section_title(section: ManagementSection, locale: NshLocale) -> &'static str {
    match section {
        ManagementSection::Agents => i18n::nav_agents_label(locale),
        ManagementSection::Providers | ManagementSection::Gateway => {
            i18n::nav_providers_label(locale)
        }
        ManagementSection::Mcp => i18n::nav_mcp_label(locale),
        ManagementSection::Skills => i18n::nav_skills_label(locale),
        ManagementSection::PromptsHooks => i18n::nav_prompts_label(locale),
        ManagementSection::Plugins => i18n::nav_plugins_label(locale),
        _ => i18n::config_center_title(locale),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nav_tab_order_places_plugins_before_mcp() {
        let snap = ManagementSnapshot::default();
        let order: Vec<ManagementSection> = nav_entries(&snap, NavAttentionFlags::default())
            .into_iter()
            .map(|e| e.section)
            .collect();
        assert_eq!(
            order,
            vec![
                ManagementSection::Agents,
                ManagementSection::Providers,
                ManagementSection::Plugins,
                ManagementSection::Mcp,
                ManagementSection::Skills,
                ManagementSection::PromptsHooks,
            ]
        );
    }
}
