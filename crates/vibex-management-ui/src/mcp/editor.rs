//! Create / Edit MCP server form with local NSH draft Signals inside a
//! centered reading-width workbench stage.

use std::sync::Arc;

use nsh_core::prelude::*;
use vibex_core::{McpServerScopeKind, McpServerTransportKind};
use vibex_nsh_ui::{
    NshLocale, NshTheme, SegmentItem, accent_cta_btn, callout_banner, centered_stage, icons,
    multiline_field, secondary_btn, section_card, segmented_control, status_badge, text_field,
    workbench_breadcrumb_bar,
};

use crate::{
    bridge::{
        ManagementBridge, ManagementCommand, ManagementSnapshot, McpEditorSubmit,
        parse_mcp_header_lines,
    },
    mcp::McpLocalState,
    overlays::ConfirmModalState,
    shared::{DETAIL_STAGE_MAX_WIDTH, STAGE_HORIZONTAL_PADDING},
};

fn field_block(
    label: &str,
    hint: Option<&str>,
    control: AnyElement,
    theme: NshTheme,
) -> AnyElement {
    let mut col = view().w_full().flex_col().gap(px(5.0)).child(
        text(label.to_string())
            .text_size(px(12.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.fg),
    );
    if let Some(h) = hint {
        col = col.child(
            text(h.to_string())
                .text_size(px(11.0))
                .text_color(theme.fg_muted),
        );
    }
    col.child(control).into_element()
}

/// Live-snapshot MCP editor that keeps all form inputs stably mounted across
/// background snapshot updates so typing and IME composition never lose focus.
pub fn render_mcp_editor_live(
    snap_sig: Signal<Arc<ManagementSnapshot>>,
    local: McpLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let busy_fn = move || snap_sig.get().mcp.busy_action.is_some();
    let name_lookup = move || snap_sig.with_untracked(|snap| local.active_editor_name(snap));
    render_mcp_editor_inner(
        busy_fn,
        name_lookup,
        local,
        confirm_modal,
        locale,
        theme,
        bridge,
    )
}

pub fn render_mcp_editor(
    snap: &ManagementSnapshot,
    local: McpLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let busy = snap.mcp.busy_action.is_some();
    let snap_owned = snap.clone();
    render_mcp_editor_inner(
        move || busy,
        move || local.active_editor_name(&snap_owned),
        local,
        confirm_modal,
        locale,
        theme,
        bridge,
    )
}

#[allow(clippy::too_many_arguments)]
fn render_mcp_editor_inner(
    is_busy: impl Fn() -> bool + Copy + 'static,
    resolve_name: impl Fn() -> Option<String> + Clone + 'static,
    local: McpLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let b_back = bridge.clone();
    let name_for_back = resolve_name.clone();
    let header = view().w_full().flex_shrink_0().child(dynamic(move || {
        let is_edit = local.draft_editing_id.get().is_some();
        let title = if is_edit {
            locale.tr("Edit MCP server", "编辑 MCP 服务器", "編輯 MCP 伺服器")
        } else {
            locale.tr("New MCP server", "新建 MCP 服务器", "新增 MCP 伺服器")
        };
        let dirty_badge = dynamic(move || {
            if local.is_dirty() {
                status_badge(locale.tr("Unsaved", "未保存", "未儲存"), theme.warning).into_element()
            } else {
                view().size(px(0.0)).into_element()
            }
        });
        let b_close = b_back.clone();
        let name_cb = name_for_back.clone();
        workbench_breadcrumb_bar(
            locale.tr("MCP Servers", "MCP 服务器", "MCP 伺服器"),
            title,
            Some(dirty_badge.into_element()),
            Vec::new(),
            DETAIL_STAGE_MAX_WIDTH,
            STAGE_HORIZONTAL_PADDING,
            theme,
            move || {
                if local.is_dirty_untracked() {
                    confirm_modal.set(Some(ConfirmModalState::DiscardMcpEditor {
                        name: name_cb(),
                    }));
                } else {
                    local.discard_draft();
                    b_close.send(ManagementCommand::CloseMcpEditor);
                }
            },
        )
    }));

    let error_slot = dynamic(move || {
        if let Some(err) = local.draft_error.get() {
            callout_banner(icons::alert_triangle(), err, theme.danger, None, theme)
        } else {
            view().size(px(0.0)).into_element()
        }
    });

    let b_transport = bridge.clone();
    let transport_picker = dynamic(move || {
        let active_idx = match local.draft_transport.get() {
            McpServerTransportKind::Stdio => 0,
            McpServerTransportKind::Http => 1,
            McpServerTransportKind::Sse => 2,
        };
        let b = b_transport.clone();
        segmented_control(
            vec![
                SegmentItem::text("stdio"),
                SegmentItem::text("HTTP"),
                SegmentItem::text("SSE"),
            ],
            active_idx,
            false,
            32.0,
            false,
            theme,
            move |idx| {
                let next = match idx {
                    1 => McpServerTransportKind::Http,
                    2 => McpServerTransportKind::Sse,
                    _ => McpServerTransportKind::Stdio,
                };
                local.draft_transport.set(next);
                local.draft_error.set(None);
                local.sync_dirty(&b);
            },
        )
    });

    let b_scope = bridge.clone();
    let scope_picker = dynamic(move || {
        let active_idx = match local.draft_scope.get() {
            McpServerScopeKind::Workspace => 1,
            _ => 0,
        };
        let b = b_scope.clone();
        segmented_control(
            vec![
                SegmentItem::text(locale.tr("User", "用户", "使用者")),
                SegmentItem::text(locale.tr("Workspace", "工作区", "工作區")),
            ],
            active_idx,
            false,
            32.0,
            false,
            theme,
            move |idx| {
                local.draft_scope.set(if idx == 1 {
                    McpServerScopeKind::Workspace
                } else {
                    McpServerScopeKind::User
                });
                local.sync_dirty(&b);
            },
        )
    });

    let b_name = bridge.clone();
    let b_desc = bridge.clone();
    let identity_card = section_card(
        Some(locale.tr("Identity", "基本信息", "基本資訊")),
        Some(locale.tr(
            "Configure the display name, transport protocol, and visibility scope.",
            "设置显示名称、传输协议以及作用域。",
            "設定顯示名稱、傳輸協定與作用域。",
        )),
        None,
        vec![
            field_block(
                locale.tr("Name", "名称", "名稱"),
                None,
                text_field(
                    move || local.draft_name.get(),
                    locale.tr("e.g. GitHub MCP", "例如：GitHub MCP", "例如：GitHub MCP"),
                    false,
                    false,
                    false,
                    None,
                    theme,
                    move |v| {
                        local.draft_name.set(v);
                        local.draft_error.set(None);
                        local.sync_dirty(&b_name);
                    },
                ),
                theme,
            ),
            view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .gap(px(16.0))
                .child(
                    view()
                        .flex_col()
                        .gap(px(5.0))
                        .child(
                            text(locale.tr("Transport", "传输方式", "傳輸方式"))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg),
                        )
                        .child(transport_picker),
                )
                .child(
                    view()
                        .flex_col()
                        .gap(px(5.0))
                        .child(
                            text(locale.tr("Scope", "作用域", "作用域"))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg),
                        )
                        .child(scope_picker),
                )
                .into_element(),
            field_block(
                locale.tr("Description", "描述", "描述"),
                None,
                text_field(
                    move || local.draft_description.get(),
                    locale.tr("Optional short summary", "可选的简短说明", "可選的簡短說明"),
                    false,
                    false,
                    false,
                    None,
                    theme,
                    move |v| {
                        local.draft_description.set(v);
                        local.sync_dirty(&b_desc);
                    },
                ),
                theme,
            ),
        ],
        theme,
    );

    let b_conn = bridge.clone();
    let connection_card = dynamic(move || {
        let transport = local.draft_transport.get();
        if transport == McpServerTransportKind::Stdio {
            let b_cmd = b_conn.clone();
            let b_args = b_conn.clone();
            let b_env = b_conn.clone();
            section_card(
                Some(locale.tr(
                    "Local process (stdio)",
                    "本地进程（stdio）",
                    "本地處理程序（stdio）",
                )),
                None,
                None,
                vec![
                    field_block(
                        locale.tr("Command", "启动命令", "啟動指令"),
                        None,
                        text_field(
                            move || local.draft_command.get(),
                            "npx",
                            true,
                            false,
                            false,
                            None,
                            theme,
                            move |v| {
                                local.draft_command.set(v);
                                local.draft_error.set(None);
                                local.sync_dirty(&b_cmd);
                            },
                        ),
                        theme,
                    ),
                    field_block(
                        locale.tr("Arguments", "启动参数", "啟動參數"),
                        Some(locale.tr(
                            "One argument per line.",
                            "每行填写一个参数。",
                            "每行填寫一個參數。",
                        )),
                        multiline_field(
                            move || local.draft_args.get(),
                            "-y\n@modelcontextprotocol/server-github",
                            true,
                            78.0,
                            false,
                            theme,
                            move |v| {
                                local.draft_args.set(v);
                                local.sync_dirty(&b_args);
                            },
                        ),
                        theme,
                    ),
                    field_block(
                        locale.tr("Environment", "环境变量", "環境變數"),
                        Some(locale.tr(
                            "KEY=VALUE, one pair per line.",
                            "每行一对 KEY=VALUE。",
                            "每行一對 KEY=VALUE。",
                        )),
                        multiline_field(
                            move || local.draft_env.get(),
                            "GITHUB_TOKEN=...",
                            true,
                            78.0,
                            false,
                            theme,
                            move |v| {
                                local.draft_env.set(v);
                                local.sync_dirty(&b_env);
                            },
                        ),
                        theme,
                    ),
                ],
                theme,
            )
            .into_element()
        } else {
            let b_url = b_conn.clone();
            let b_headers = b_conn.clone();
            section_card(
                Some(locale.tr("Remote endpoint", "远程端点", "遠端端點")),
                None,
                None,
                vec![
                    field_block(
                        locale.tr("URL", "服务 URL", "服務 URL"),
                        None,
                        text_field(
                            move || local.draft_url.get(),
                            "https://mcp.example.com/mcp",
                            true,
                            false,
                            false,
                            None,
                            theme,
                            move |v| {
                                local.draft_url.set(v);
                                local.draft_error.set(None);
                                local.sync_dirty(&b_url);
                            },
                        ),
                        theme,
                    ),
                    field_block(
                        locale.tr("Headers", "请求头", "請求標頭"),
                        Some(locale.tr(
                            "Key: Value (or Key=Value), one per line. Lines starting with # are ignored.",
                            "每行一条 Key: Value（或 Key=Value），以 # 开头的行会被忽略。",
                            "每行一條 Key: Value（或 Key=Value），以 # 開頭的行會被忽略。",
                        )),
                        multiline_field(
                            move || local.draft_headers.get(),
                            "Authorization: Bearer ...",
                            true,
                            92.0,
                            false,
                            theme,
                            move |v| {
                                local.draft_headers.set(v);
                                local.draft_error.set(None);
                                local.sync_dirty(&b_headers);
                            },
                        ),
                        theme,
                    ),
                ],
                theme,
            )
            .into_element()
        }
    });

    let b_cancel = bridge.clone();
    let b_save = bridge;
    let name_for_cancel = resolve_name;
    let save_button = dynamic(move || {
        let busy = is_busy();
        let b = b_save.clone();
        accent_cta_btn(
            locale.tr("Save", "保存", "儲存"),
            None,
            busy,
            32.0,
            theme,
            move || {
                let name = local.draft_name.get_untracked();
                let transport = local.draft_transport.get_untracked();
                let command = local.draft_command.get_untracked();
                let url = local.draft_url.get_untracked();
                let headers_text = local.draft_headers.get_untracked();

                if name.trim().is_empty() {
                    local.draft_error.set(Some(
                        locale
                            .tr(
                                "Enter an MCP server name before saving.",
                                "请先输入 MCP 服务器名称后再保存。",
                                "請先輸入 MCP 伺服器名稱後再儲存。",
                            )
                            .to_string(),
                    ));
                    return;
                }
                if transport == McpServerTransportKind::Stdio && command.trim().is_empty() {
                    local.draft_error.set(Some(
                        locale
                            .tr(
                                "Enter a command for stdio MCP servers.",
                                "请为 stdio MCP 服务器填写启动命令。",
                                "請為 stdio MCP 伺服器填寫啟動指令。",
                            )
                            .to_string(),
                    ));
                    return;
                }
                if transport != McpServerTransportKind::Stdio {
                    if url.trim().is_empty() {
                        local.draft_error.set(Some(
                            locale
                                .tr(
                                    "Enter a URL for HTTP/SSE MCP servers.",
                                    "请为 HTTP/SSE MCP 服务器填写 URL。",
                                    "請為 HTTP/SSE MCP 伺服器填寫 URL。",
                                )
                                .to_string(),
                        ));
                        return;
                    }
                    if let Err(line) = parse_mcp_header_lines(&headers_text) {
                        local.draft_error.set(Some(locale.tr_fmt(
                            "Header line {line} must use Key: Value or Key=Value.",
                            "请求头第 {line} 行格式有误，请使用 Key: Value 或 Key=Value。",
                            "請求標頭第 {line} 行格式有誤，請使用 Key: Value 或 Key=Value。",
                            &[("line", line.to_string())],
                        )));
                        return;
                    }
                }

                local.draft_error.set(None);
                local.discard_draft();
                b.send(ManagementCommand::SaveMcpEditor(McpEditorSubmit {
                    editing_id: local.draft_editing_id.get_untracked(),
                    transport,
                    scope: local.draft_scope.get_untracked(),
                    name,
                    command,
                    args_text: local.draft_args.get_untracked(),
                    url,
                    env_text: local.draft_env.get_untracked(),
                    headers_text,
                    description: local.draft_description.get_untracked(),
                }));
            },
        )
    });

    let footer = view()
        .w_full()
        .flex_shrink_0()
        .py(px(12.0))
        .bg(theme.card_surface)
        .border_t_1()
        .border_t_color(theme.divider_border)
        .child(centered_stage(
            DETAIL_STAGE_MAX_WIDTH,
            STAGE_HORIZONTAL_PADDING,
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_end()
                .gap(px(8.0))
                .child(secondary_btn(
                    locale.tr("Cancel", "取消", "取消"),
                    None,
                    false,
                    false,
                    32.0,
                    theme,
                    move || {
                        if local.is_dirty_untracked() {
                            confirm_modal.set(Some(ConfirmModalState::DiscardMcpEditor {
                                name: name_for_cancel(),
                            }));
                        } else {
                            local.discard_draft();
                            b_cancel.send(ManagementCommand::CloseMcpEditor);
                        }
                    },
                ))
                .child(save_button),
        ));

    view()
        .size_full()
        .flex_col()
        .min_h(px(0.0))
        .min_w(px(0.0))
        .child(header)
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .child(centered_stage(
                    DETAIL_STAGE_MAX_WIDTH,
                    STAGE_HORIZONTAL_PADDING,
                    view()
                        .w_full()
                        .pb(px(28.0))
                        .flex_col()
                        .gap(px(14.0))
                        .child(error_slot)
                        .child(identity_card)
                        .child(connection_card),
                )),
        )
        .child(footer)
        .into_element()
}
