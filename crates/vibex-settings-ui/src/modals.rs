//! Borderless tonal modals rendered natively inside the NSH Settings root.
//!
//! Every modal mounts its `modal_dialog` shell once per modal identity and
//! scopes snapshot/draft updates to inner `dynamic` nodes and reactive text
//! inputs so background snapshot ticks, list selections, progress ticks, and
//! keystrokes never replay the entrance animation, jump modal height, reset
//! scroll offsets, or drop text input focus.

use std::path::Path;
use std::sync::Arc;

use nsh_base::{button, shortcut_input};
use nsh_core::keymap::{Key, Keystroke};
use nsh_core::prelude::*;

use crate::bridge::{
    ArchivedPreviewRole, ArchivedSessionPreviewSnapshot, BrowserProfileSourcesSnapshot,
    ConnectionsProbeSnapshot, ProvisioningPhase, SettingsBridge, SettingsCommand, SettingsLocale,
    SettingsSnapshot,
};
use crate::controls::{
    callout_banner, danger_btn, format_bytes, ghost_btn, modal_dialog, muted_pill, primary_btn,
    secondary_btn, status_badge, text_field, text_field_interactive, toggle_switch,
};
use crate::icons;
use crate::state::{ActiveSettingsModal, SettingsUiSignals};
use crate::theme::{SettingsTheme, mix_hsla};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SnapshotModalKey {
    SshProgress(String),
    WslProgress(String),
    ArchivedPreview(String),
}

pub fn active_snapshot_modal_key(snap: &SettingsSnapshot) -> Option<SnapshotModalKey> {
    if snap.connections.ssh_progress_dialog_open
        && let Some(prov) = &snap.connections.active_ssh_provisioning
    {
        Some(SnapshotModalKey::SshProgress(prov.profile_id.clone()))
    } else if snap.connections.wsl_progress_dialog_open
        && let Some(prov) = &snap.connections.active_wsl_provisioning
    {
        Some(SnapshotModalKey::WslProgress(prov.distro.clone()))
    } else {
        snap.archived
            .preview
            .as_ref()
            .map(|preview| SnapshotModalKey::ArchivedPreview(preview.session_id.clone()))
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_active_modal_live(
    snapshot_key: Option<SnapshotModalKey>,
    local_modal: Option<ActiveSettingsModal>,
    snap_sig: Signal<Arc<SettingsSnapshot>>,
    archived_preview_sig: Signal<Option<ArchivedSessionPreviewSnapshot>>,
    loc: SettingsLocale,
    signals: SettingsUiSignals,
    bridge: &Arc<SettingsBridge>,
    theme: SettingsTheme,
) -> Option<AnyElement> {
    // 1. Snapshot-driven progress / preview dialogs take precedence when open.
    if let Some(key) = snapshot_key {
        return match key {
            SnapshotModalKey::SshProgress(_) => {
                render_ssh_progress_modal(snap_sig, loc, bridge, theme)
            }
            SnapshotModalKey::WslProgress(_) => {
                render_wsl_progress_modal(snap_sig, loc, bridge, theme)
            }
            SnapshotModalKey::ArchivedPreview(_) => render_archived_preview_modal_live(
                archived_preview_sig,
                loc,
                signals,
                bridge,
                theme,
            ),
        };
    }

    // 2. Local active_modal
    let modal = local_modal?;
    let remote_host = snap_sig.get_untracked().remote_authority_label.clone();
    Some(match modal {
        ActiveSettingsModal::ConfirmClearSessionsAndAttachments => {
            let body = match remote_host.as_deref() {
                Some(host) => match loc {
                    SettingsLocale::ZhCn => format!(
                        "此操作将永久删除远程实例「{host}」上保存的会话历史与上传附件，且无法撤销。"
                    ),
                    SettingsLocale::ZhTw => format!(
                        "此操作將永久刪除遠端實例「{host}」上儲存的工作階段歷史與上傳附件，且無法復原。"
                    ),
                    _ => format!(
                        "This permanently deletes session history and uploaded attachments on \"{host}\". This cannot be undone."
                    ),
                },
                None => loc
                    .tr(
                        "This permanently deletes local session history and uploaded attachments on this device. This cannot be undone.",
                        "此操作将永久删除本机保存的会话历史与上传附件，且无法撤销。",
                        "此操作將永久刪除本機儲存的工作階段歷史與上傳附件，且無法復原。",
                    )
                    .to_string(),
            };
            render_confirm_modal(
                loc.tr(
                    "Clear sessions & attachments",
                    "清理会话与附件",
                    "清除工作階段與附件",
                ),
                body,
                loc.tr("Clear data", "确认清理", "確認清除"),
                true,
                loc,
                signals,
                theme,
                {
                    let b = bridge.clone();
                    move || b.send(SettingsCommand::ClearSessionsAndAttachments)
                },
            )
        }
        ActiveSettingsModal::ConfirmClearTerminalData => {
            let body = match remote_host.as_deref() {
                Some(host) => match loc {
                    SettingsLocale::ZhCn => format!(
                        "确定清除远程实例「{host}」上所有已持久化的终端回滚日志与终端缓存吗？"
                    ),
                    SettingsLocale::ZhTw => format!(
                        "確定清除遠端實例「{host}」上所有已持久化的終端機捲動日誌與終端機快取嗎？"
                    ),
                    _ => format!(
                        "Remove all persisted terminal scrollback logs and saved terminal buffers on \"{host}\"?"
                    ),
                },
                None => loc
                    .tr(
                        "Remove all persisted terminal scrollback logs and saved terminal buffers?",
                        "确定清除所有已持久化的终端回滚日志与终端缓存吗？",
                        "確定清除所有已持久化的終端機捲動日誌與終端機快取嗎？",
                    )
                    .to_string(),
            };
            render_confirm_modal(
                loc.tr("Clear terminal data", "清理终端数据", "清除終端機資料"),
                body,
                loc.tr("Clear terminal data", "确认清理", "確認清除"),
                true,
                loc,
                signals,
                theme,
                {
                    let b = bridge.clone();
                    move || b.send(SettingsCommand::ClearTerminalData)
                },
            )
        }
        ActiveSettingsModal::ConfirmClearDiagnosticData => {
            let body = match remote_host.as_deref() {
                Some(host) => match loc {
                    SettingsLocale::ZhCn => {
                        format!("确定删除远程实例「{host}」上的崩溃转储、诊断包和历史日志文件吗？")
                    }
                    SettingsLocale::ZhTw => {
                        format!("確定刪除遠端實例「{host}」上的當機傾印、診斷套件與歷史日誌檔案嗎？")
                    }
                    _ => format!(
                        "Delete crash dumps, diagnostic bundles, and rotated log files on \"{host}\"?"
                    ),
                },
                None => loc
                    .tr(
                        "Delete crash dumps, diagnostic bundles, and rotated log files from this device?",
                        "确定删除本机上的崩溃转储、诊断包和历史日志文件吗？",
                        "確定刪除本機上的當機傾印、診斷套件與歷史日誌檔案嗎？",
                    )
                    .to_string(),
            };
            render_confirm_modal(
                loc.tr("Clear diagnostic data", "清理诊断数据", "清除診斷資料"),
                body,
                loc.tr("Clear diagnostics", "确认清理", "確認清除"),
                true,
                loc,
                signals,
                theme,
                {
                    let b = bridge.clone();
                    move || b.send(SettingsCommand::ClearDiagnosticData)
                },
            )
        }
        ActiveSettingsModal::ConfirmImportRcData => render_confirm_modal(
            loc.tr("Import RC data", "导入 RC 版本数据", "匯入 RC 版本資料"),
            loc.tr(
                "Import sessions, settings, and workspaces from the detected Vibex RC installation? RC and Stable may have different database schemas; if migration fails, the current data is restored automatically.",
                "确定从检测到的 Vibex RC 安装目录导入会话、设置和工作区吗？RC 与正式版可能使用不同的数据库结构；若迁移失败，当前数据会自动恢复。",
                "確定從偵測到的 Vibex RC 安裝目錄匯入工作階段、設定與工作區嗎？RC 與正式版可能使用不同的資料庫結構；若移轉失敗，目前資料會自動恢復。",
            ),
            loc.tr("Import", "开始导入", "開始匯入"),
            false,
            loc,
            signals,
            theme,
            {
                let b = bridge.clone();
                move || b.send(SettingsCommand::ImportRcData)
            },
        ),
        ActiveSettingsModal::ConfirmClearBrowserData => render_confirm_modal(
            loc.tr("Clear browser data", "清理浏览器数据", "清除瀏覽器資料"),
            loc.tr(
                "Remove cookies, local storage, cache, and saved logins from the embedded Vibex browser profile?",
                "确定清除内置浏览器配置文件中的 Cookie、本地存储、缓存和已保存的登录状态吗？",
                "確定清除內建瀏覽器設定檔中的 Cookie、本機儲存、快取與已儲存的登入狀態嗎？",
            ),
            loc.tr("Clear browser data", "确认清理", "確認清除"),
            true,
            loc,
            signals,
            theme,
            {
                let b = bridge.clone();
                move || b.send(SettingsCommand::ClearBrowserData)
            },
        ),
        ActiveSettingsModal::BrowserProfileImport => {
            render_browser_import_modal(snap_sig, loc, signals, bridge, theme)
        }
        ActiveSettingsModal::CustomShell => {
            render_custom_shell_modal(loc, signals, bridge, theme)
        }
        ActiveSettingsModal::EditShortcut {
            action,
            label,
            default_binding,
        } => render_edit_shortcut_modal(
            &action,
            &label,
            &default_binding,
            snap_sig,
            loc,
            signals,
            bridge,
            theme,
        ),
        ActiveSettingsModal::ConnectionsAddSsh => {
            render_connections_add_ssh_modal(snap_sig, loc, signals, bridge, theme)
        }
        ActiveSettingsModal::ConnectionsBootstrapSsh => {
            render_connections_bootstrap_ssh_modal(snap_sig, loc, signals, bridge, theme)
        }
        ActiveSettingsModal::ConnectionsAddWsl => {
            render_connections_add_wsl_modal(snap_sig, loc, signals, bridge, theme)
        }
        ActiveSettingsModal::ConnectionsPairLink => {
            render_connections_pair_link_modal(snap_sig, loc, signals, bridge, theme)
        }
        ActiveSettingsModal::ConnectionsConfirmRemove {
            id,
            name,
            transport,
        } => {
            let msg = loc.tr_fmt(
                "Remove connection \"{name}\"? You can add it again later.",
                "确定移除连接「{name}」吗？你可以随时重新添加。",
                "確定移除連線「{name}」嗎？你可以隨時重新新增。",
                &[("name", name)],
            );
            let b = bridge.clone();
            render_confirm_modal(
                loc.tr("Remove connection", "移除连接", "移除連線"),
                msg,
                loc.tr("Remove", "移除", "移除"),
                true,
                loc,
                signals,
                theme,
                move || {
                    b.send(SettingsCommand::ConnectionsRemove {
                        id: id.clone(),
                        transport,
                    });
                },
            )
        }
        ActiveSettingsModal::ConnectionsConfirmUninstall {
            profile_id,
            name,
            uses_adopted_home,
        } => render_connections_uninstall_modal(
            &profile_id,
            &name,
            uses_adopted_home,
            loc,
            signals,
            bridge,
            theme,
        ),
        ActiveSettingsModal::ArchivedConfirmDeleteSession { id, title } => {
            let msg = loc.tr_fmt(
                "Permanently delete archived session \"{title}\"? This cannot be undone.",
                "确定永久删除已归档会话「{title}」吗？此操作无法撤销。",
                "確定永久刪除已封存工作階段「{title}」嗎？此操作無法復原。",
                &[("title", title)],
            );
            let b = bridge.clone();
            render_confirm_modal(
                loc.tr(
                    "Delete archived session",
                    "删除已归档会话",
                    "刪除已封存工作階段",
                ),
                msg,
                loc.tr("Delete", "永久删除", "永久刪除"),
                true,
                loc,
                signals,
                theme,
                move || b.send(SettingsCommand::DeleteArchivedSession(id.clone())),
            )
        }
        ActiveSettingsModal::ArchivedConfirmDeleteFolder {
            id,
            name,
            session_count,
        } => {
            let msg = loc.tr_fmt(
                "Permanently delete archived folder \"{name}\" and its {count} session(s)?",
                "确定永久删除已归档文件夹「{name}」及其中的 {count} 个会话吗？",
                "確定永久刪除已封存資料夾「{name}」及其中的 {count} 個工作階段嗎？",
                &[("name", name), ("count", session_count.to_string())],
            );
            let b = bridge.clone();
            render_confirm_modal(
                loc.tr(
                    "Delete archived folder",
                    "删除已归档文件夹",
                    "刪除已封存資料夾",
                ),
                msg,
                loc.tr("Delete", "永久删除", "永久刪除"),
                true,
                loc,
                signals,
                theme,
                move || b.send(SettingsCommand::DeleteArchivedFolder(id.clone())),
            )
        }
        ActiveSettingsModal::ArchivedConfirmDeleteGroup {
            id,
            name,
            session_count,
        } => {
            let msg = loc.tr_fmt(
                "Permanently delete archived group \"{name}\" and its {count} session(s)?",
                "确定永久删除已归档分组「{name}」及其中的 {count} 个会话吗？",
                "確定永久刪除已封存群組「{name}」及其中的 {count} 個工作階段嗎？",
                &[("name", name), ("count", session_count.to_string())],
            );
            let b = bridge.clone();
            render_confirm_modal(
                loc.tr("Delete archived group", "删除已归档分组", "刪除已封存群組"),
                msg,
                loc.tr("Delete", "永久删除", "永久刪除"),
                true,
                loc,
                signals,
                theme,
                move || b.send(SettingsCommand::DeleteArchivedGroup(id.clone())),
            )
        }
        ActiveSettingsModal::ArchivedConfirmDeleteSelected { count } => {
            let msg = loc.tr_fmt(
                "Permanently delete {count} selected archived item(s)? This cannot be undone.",
                "确定永久删除已选中的 {count} 个归档项目吗？此操作无法撤销。",
                "確定永久刪除已選取的 {count} 個封存項目嗎？此操作無法復原。",
                &[("count", count.to_string())],
            );
            let b = bridge.clone();
            render_confirm_modal(
                loc.tr("Delete selected items", "删除选中归档", "刪除選取項目"),
                msg,
                loc.tr("Delete selected", "永久删除", "永久刪除"),
                true,
                loc,
                signals,
                theme,
                move || {
                    let keys: Vec<_> = signals.archived_selected.get_untracked().into_iter().collect();
                    signals.archived_selected.set(Default::default());
                    b.send(SettingsCommand::DeleteSelectedArchived(keys));
                },
            )
        }
        ActiveSettingsModal::ArchivedConfirmDeleteAll {
            session_count,
            container_count,
        } => {
            let msg = loc.tr_fmt(
                "Permanently delete ALL archived items ({sessions} session(s), {containers} folder/group container(s))? This cannot be undone.",
                "确定清空全部已归档内容（共 {sessions} 个会话、{containers} 个文件夹/分组）吗？此操作无法撤销。",
                "確定清空全部已封存內容（共 {sessions} 個工作階段、{containers} 個資料夾/群組）嗎？此操作無法復原。",
                &[
                    ("sessions", session_count.to_string()),
                    ("containers", container_count.to_string()),
                ],
            );
            let b = bridge.clone();
            render_confirm_modal(
                loc.tr("Delete all archived items", "清空全部归档", "清空全部封存"),
                msg,
                loc.tr("Delete all", "全部删除", "全部刪除"),
                true,
                loc,
                signals,
                theme,
                move || {
                    signals.archived_selected.set(Default::default());
                    b.send(SettingsCommand::DeleteAllArchived);
                },
            )
        }
        ActiveSettingsModal::ImChannelConfirmDelete { channel_id, name } => {
            let msg = loc.tr_fmt(
                "Delete IM channel \"{name}\"? All paired identities and session bindings for this channel will be removed.",
                "确定删除消息渠道「{name}」吗？该渠道下所有配对用户与会话绑定都将被移除。",
                "確定刪除訊息管道「{name}」嗎？此管道下所有配對使用者與工作階段綁定都將被移除。",
                &[("name", name)],
            );
            let b = bridge.clone();
            render_confirm_modal(
                loc.tr("Delete IM channel", "删除消息渠道", "刪除訊息管道"),
                msg,
                loc.tr("Delete", "删除", "刪除"),
                true,
                loc,
                signals,
                theme,
                move || b.send(SettingsCommand::ImChannelsDelete(channel_id.clone())),
            )
        }
        ActiveSettingsModal::PhoneRenameDevice { device_id } => {
            render_phone_rename_modal(&device_id, loc, signals, bridge, theme)
        }
        ActiveSettingsModal::PhoneConfirmRevokeDevice { device_id, name } => {
            let title = loc.tr_fmt(
                "Revoke access for “{name}”?",
                "确定撤销“{name}”的访问权限？",
                "確定撤銷「{name}」的存取權限？",
                &[("name", name)],
            );
            let b = bridge.clone();
            render_confirm_modal(
                title,
                loc.tr(
                    "Immediately disconnects this device and blocks further requests until restored.",
                    "将立即断开该设备连接，在恢复前阻止其继续访问。",
                    "將立即中斷該裝置連線，在恢復前阻止其繼續存取。",
                ),
                loc.tr("Revoke", "撤销", "撤銷"),
                true,
                loc,
                signals,
                theme,
                move || b.send(SettingsCommand::RevokePhoneDevice(device_id.clone())),
            )
        }
        ActiveSettingsModal::PhoneConfirmRestoreDevice { device_id, name } => {
            let title = loc.tr_fmt(
                "Restore access for “{name}”?",
                "确定恢复“{name}”的访问权限？",
                "確定恢復「{name}」的存取權限？",
                &[("name", name)],
            );
            let b = bridge.clone();
            render_confirm_modal(
                title,
                loc.tr(
                    "Allows this device to reconnect with its existing credential without pairing again.",
                    "允许该设备使用原有凭据重新连接，无需再次配对。",
                    "允許該裝置使用原有憑證重新連線，無需再次配對。",
                ),
                loc.tr("Restore", "恢复", "恢復"),
                false,
                loc,
                signals,
                theme,
                move || b.send(SettingsCommand::RestorePhoneDevice(device_id.clone())),
            )
        }
        ActiveSettingsModal::PhoneConfirmDeleteDevice {
            device_id,
            name,
            revoked,
        } => {
            let title = loc.tr_fmt(
                "Delete device “{name}”?",
                "确定删除设备“{name}”？",
                "確定刪除裝置「{name}」？",
                &[("name", name)],
            );
            let body = if revoked {
                loc.tr(
                    "Removes this revoked device record from the list. Existing audit history is kept.",
                    "将从列表中移除该已撤销设备的记录，原有审计历史仍会保留。",
                    "將從清單中移除該已撤銷裝置的記錄，原有稽核歷史仍會保留。",
                )
            } else {
                loc.tr(
                    "This device still holds access. Deleting it revokes the grant, disconnects it, and removes the record while audit history is kept.",
                    "该设备仍拥有访问权限。删除将撤销其授权、断开连接并移除记录，原有审计历史仍会保留。",
                    "該裝置仍擁有存取權限。刪除將撤銷其授權、中斷連線並移除記錄，原有稽核歷史仍會保留。",
                )
            };
            let b = bridge.clone();
            render_confirm_modal(
                title,
                body,
                loc.tr("Delete", "删除", "刪除"),
                true,
                loc,
                signals,
                theme,
                move || b.send(SettingsCommand::DeletePhoneDevice(device_id.clone())),
            )
        }
    })
}

#[allow(clippy::too_many_arguments)]
fn render_confirm_modal(
    title: impl Into<String>,
    message: impl Into<String>,
    confirm_label: impl Into<String>,
    danger: bool,
    loc: SettingsLocale,
    signals: SettingsUiSignals,
    theme: SettingsTheme,
    on_confirm: impl Fn() + 'static,
) -> AnyElement {
    let body = text(message.into())
        .text_size(px(12.5))
        .line_height(px(18.5))
        .text_color(theme.fg_secondary)
        .into_element();

    let confirm_btn = if danger {
        danger_btn(confirm_label, None, true, false, 30.0, theme, move || {
            signals.active_modal.set(None);
            on_confirm();
        })
    } else {
        primary_btn(confirm_label, None, false, 30.0, theme, move || {
            signals.active_modal.set(None);
            on_confirm();
        })
    };

    modal_dialog(
        title,
        440.0,
        body,
        vec![
            secondary_btn(
                loc.tr("Cancel", "取消", "取消"),
                None,
                false,
                true,
                30.0,
                theme,
                move || signals.active_modal.set(None),
            ),
            confirm_btn,
        ],
        theme,
        move || signals.active_modal.set(None),
    )
}

fn render_phone_rename_modal(
    device_id: &str,
    loc: SettingsLocale,
    signals: SettingsUiSignals,
    bridge: &Arc<SettingsBridge>,
    theme: SettingsTheme,
) -> AnyElement {
    let did_enter = device_id.to_string();
    let did_save = device_id.to_string();
    let b_enter = bridge.clone();
    let b_save = bridge.clone();

    let body = text_field_interactive(
        move || signals.phone_rename_draft.get(),
        loc.tr("Device name", "设备名称", "裝置名稱"),
        false,
        false,
        true,
        None,
        true,
        false,
        theme,
        move |v| signals.phone_rename_draft.set(v),
        move |v| {
            let trimmed = v.trim().to_string();
            if !trimmed.is_empty() {
                signals.active_modal.set(None);
                b_enter.send(SettingsCommand::RenamePhoneDevice {
                    device_id: did_enter.clone(),
                    name: trimmed,
                });
            }
        },
    );

    let save_btn = dynamic(move || {
        let can_save = !signals.phone_rename_draft.get().trim().is_empty();
        let b_save = b_save.clone();
        let did_save = did_save.clone();
        primary_btn(
            loc.tr("Save", "保存", "儲存"),
            None,
            !can_save,
            30.0,
            theme,
            move || {
                let trimmed = signals
                    .phone_rename_draft
                    .get_untracked()
                    .trim()
                    .to_string();
                if !trimmed.is_empty() {
                    signals.active_modal.set(None);
                    b_save.send(SettingsCommand::RenamePhoneDevice {
                        device_id: did_save.clone(),
                        name: trimmed,
                    });
                }
            },
        )
    })
    .into_element();

    modal_dialog(
        loc.tr("Rename device", "重命名设备", "重新命名裝置"),
        420.0,
        body,
        vec![
            secondary_btn(
                loc.tr("Cancel", "取消", "取消"),
                None,
                false,
                true,
                30.0,
                theme,
                move || signals.active_modal.set(None),
            ),
            save_btn,
        ],
        theme,
        move || signals.active_modal.set(None),
    )
}

fn render_browser_import_modal(
    snap_sig: Signal<Arc<SettingsSnapshot>>,
    loc: SettingsLocale,
    signals: SettingsUiSignals,
    bridge: &Arc<SettingsBridge>,
    theme: SettingsTheme,
) -> AnyElement {
    // Fixed-height scrollable container stays mounted across scanning -> ready
    // and selection changes so the modal neither jumps in height nor resets scroll.
    let body_content = dynamic(move || {
        let snap = snap_sig.get();
        let choice = signals.browser_import_choice.get();
        match &snap.browser_meta.profile_sources {
            BrowserProfileSourcesSnapshot::Unloaded | BrowserProfileSourcesSnapshot::Loading => {
                view()
                    .w_full()
                    .min_h(px(260.0))
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .child(
                        text(loc.tr(
                            "Scanning installed browser profiles on this machine…",
                            "正在扫描本机已安装的浏览器配置文件…",
                            "正在掃描本機已安裝的瀏覽器設定檔…",
                        ))
                        .text_size(px(12.5))
                        .text_color(theme.fg_muted),
                    )
                    .into_element()
            }
            BrowserProfileSourcesSnapshot::Unavailable(err) => callout_banner(
                icons::alert_triangle(),
                err.clone(),
                theme.danger,
                None,
                theme,
            ),
            BrowserProfileSourcesSnapshot::Ready(sources) if sources.is_empty() => view()
                .w_full()
                .min_h(px(260.0))
                .flex_col()
                .items_center()
                .justify_center()
                .child(
                    text(loc.tr(
                        "No importable Chromium browser profiles were detected.",
                        "未检测到可导入的 Chromium 浏览器配置文件。",
                        "未偵測到可匯入的 Chromium 瀏覽器設定檔。",
                    ))
                    .text_size(px(12.5))
                    .text_color(theme.fg_muted),
                )
                .into_element(),
            BrowserProfileSourcesSnapshot::Ready(sources) => {
                let mut list = view().w_full().flex_col().gap(px(6.0));
                for src in sources {
                    let selected = choice
                        .as_ref()
                        .is_some_and(|(b, p)| b == &src.browser_id && p == &src.profile_dir);
                    let bid = src.browser_id.clone();
                    let pdir = src.profile_dir.clone();
                    let bg = if selected {
                        theme.tinted_surface(theme.primary)
                    } else {
                        theme.surface_card
                    };
                    let hov = mix_hsla(bg, theme.fg, 0.05);
                    list = list.child(
                        button()
                            .on_press(move || {
                                signals
                                    .browser_import_choice
                                    .set(Some((bid.clone(), pdir.clone())));
                            })
                            .w_full()
                            .px(px(12.0))
                            .py(px(10.0))
                            .rounded(px(9.0))
                            .bg(bg)
                            .hover(move |s| s.bg(hov))
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(10.0))
                            .child(
                                view()
                                    .flex_col()
                                    .items_start()
                                    .gap(px(2.0))
                                    .child(
                                        text(format!(
                                            "{} · {}",
                                            src.browser_name, src.profile_name
                                        ))
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.fg),
                                    )
                                    .child(
                                        text(loc.tr_fmt(
                                            "{cookies} cookies · {origins} origins · {size}",
                                            "{cookies} 个 Cookie · {origins} 个来源 · {size}",
                                            "{cookies} 個 Cookie · {origins} 個來源 · {size}",
                                            &[
                                                ("cookies", src.cookie_count.to_string()),
                                                ("origins", src.origin_count.to_string()),
                                                ("size", format_bytes(src.size_bytes)),
                                            ],
                                        ))
                                        .text_size(px(11.0))
                                        .text_color(theme.fg_muted),
                                    ),
                            )
                            .child(if selected {
                                svg(icons::check())
                                    .size(px(14.0))
                                    .flex_shrink_0()
                                    .text_color(theme.primary)
                                    .into_element()
                            } else {
                                view().size(px(14.0)).into_element()
                            }),
                    );
                }
                list.into_element()
            }
        }
    });

    let body = view()
        .w_full()
        .flex_col()
        .gap(px(10.0))
        .child(
            view()
                .w_full()
                .h(px(230.0))
                .min_h(px(0.0))
                .overflow_hidden()
                .child(scroll().size_full().child(body_content)),
        )
        .child(
            text(loc.tr(
                "After the import the Agent can act on these sites as you. Cookies and localStorage are copied into the Vibex browser only: your browser's own profile is not changed and nothing is synced back. Pages that are already open need a reload, and Clear browser data removes the imported state again.",
                "导入后，Agent 可以在这些站点上以你的身份操作。Cookie 与 localStorage 只复制到 Vibex 浏览器，不会改动或同步回你的浏览器；已打开的页面需要重新加载，随时可以用“清除浏览器数据”删除导入的状态。",
                "匯入後，Agent 可以在這些站點上以你的身分操作。Cookie 與 localStorage 只複製到 Vibex 瀏覽器，不會變更或同步回你的瀏覽器；已開啟的頁面需要重新載入，隨時可以用「清除瀏覽器資料」刪除匯入的狀態。",
            ))
            .text_size(px(11.5))
            .text_color(theme.fg_muted),
        )
        .into_element();

    let b_footer = bridge.clone();
    let footer_live = dynamic(move || {
        let importing = snap_sig.get().browser_meta.importing;
        let can_import = signals.browser_import_choice.get().is_some() && !importing;
        let b_scan = b_footer.clone();
        let b_imp = b_footer.clone();
        view()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(ghost_btn(
                loc.tr("Rescan", "重新扫描", "重新掃描"),
                Some(icons::refresh()),
                false,
                importing,
                30.0,
                theme,
                move || b_scan.send(SettingsCommand::ScanBrowserProfiles),
            ))
            .child(secondary_btn(
                loc.tr("Cancel", "取消", "取消"),
                None,
                importing,
                true,
                30.0,
                theme,
                move || signals.active_modal.set(None),
            ))
            .child(primary_btn(
                if importing {
                    loc.tr("Importing", "导入中", "匯入中")
                } else {
                    loc.tr("Import profile", "导入配置", "匯入設定檔")
                },
                None,
                !can_import,
                30.0,
                theme,
                move || {
                    if let Some((browser_id, profile_dir)) =
                        signals.browser_import_choice.get_untracked()
                    {
                        b_imp.send(SettingsCommand::ImportBrowserProfile {
                            browser_id,
                            profile_dir,
                        });
                    }
                },
            ))
            .into_element()
    })
    .into_element();

    modal_dialog(
        loc.tr(
            "Import browser profile",
            "导入浏览器登录态与配置",
            "匯入瀏覽器登入狀態與設定檔",
        ),
        520.0,
        body,
        vec![footer_live],
        theme,
        move || signals.active_modal.set(None),
    )
}

fn render_custom_shell_modal(
    loc: SettingsLocale,
    signals: SettingsUiSignals,
    bridge: &Arc<SettingsBridge>,
    theme: SettingsTheme,
) -> AnyElement {
    let err_missing = loc
        .tr(
            "Shell path does not exist.",
            "Shell 路径不存在。",
            "Shell 路徑不存在。",
        )
        .to_string();

    let submit_fn = Arc::new({
        let b_save = bridge.clone();
        let err_missing = err_missing.clone();
        move |raw: String| {
            let path = raw.trim().to_string();
            if path.is_empty() {
                signals.custom_shell_error.set(None);
                b_save.send(SettingsCommand::SetTerminalShell(None));
                signals.active_modal.set(None);
                return;
            }
            if !Path::new(&path).is_file() {
                signals.custom_shell_error.set(Some(err_missing.clone()));
                return;
            }
            signals.custom_shell_error.set(None);
            b_save.send(SettingsCommand::SetTerminalShell(Some(path)));
            signals.active_modal.set(None);
        }
    });

    let on_enter = submit_fn.clone();
    let body = view()
        .w_full()
        .flex_col()
        .gap(px(10.0))
        .child(
            text(loc.tr(
                "Enter the full path to the shell executable (for example /bin/zsh or C:\\Program Files\\PowerShell\\7\\pwsh.exe). Leave empty to use the system default.",
                "输入终端 Shell 可执行文件的完整路径（例如 /bin/zsh 或 /usr/bin/fish），留空则恢复系统默认。",
                "輸入終端機 Shell 執行檔的完整路徑（例如 /bin/zsh 或 /usr/bin/fish），留空則恢復系統預設。",
            ))
            .text_size(px(12.0))
            .line_height(px(17.5))
            .text_color(theme.fg_muted),
        )
        .child(text_field_interactive(
            move || signals.custom_shell_draft.get(),
            "/bin/zsh",
            true,
            false,
            true,
            None,
            true,
            true,
            theme,
            move |v| {
                signals.custom_shell_draft.set(v);
                if signals.custom_shell_error.get_untracked().is_some() {
                    signals.custom_shell_error.set(None);
                }
            },
            move |v| on_enter(v),
        ))
        .child(dynamic(move || {
            if let Some(e) = signals.custom_shell_error.get() {
                callout_banner(icons::alert_triangle(), e, theme.danger, None, theme)
            } else {
                view().size(px(0.0)).into_element()
            }
        }));

    let on_save = submit_fn;
    modal_dialog(
        loc.tr("Custom shell path", "自定义 Shell 路径", "自訂 Shell 路徑"),
        480.0,
        body.into_element(),
        vec![
            secondary_btn(
                loc.tr("Cancel", "取消", "取消"),
                None,
                false,
                true,
                30.0,
                theme,
                move || signals.active_modal.set(None),
            ),
            primary_btn(
                loc.tr("Save", "保存", "儲存"),
                None,
                false,
                30.0,
                theme,
                move || on_save(signals.custom_shell_draft.get_untracked()),
            ),
        ],
        theme,
        move || signals.active_modal.set(None),
    )
}

/// Convert an `nsh/keymap` recorded keystroke (`ctrl+shift+t`, `cmd+-`, `f11`)
/// into GPUI's `-`-delimited chord syntax (`ctrl-shift-t`, `cmd--`, `f11`).
fn nsh_stroke_to_gpui_chord(stroke: &str) -> String {
    let trimmed = stroke.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let Ok(parsed) = Keystroke::parse_with(trimmed, cfg!(target_os = "macos")) else {
        return trimmed.to_ascii_lowercase();
    };
    let mut parts: Vec<String> = Vec::with_capacity(5);
    if parsed.modifiers.ctrl {
        parts.push("ctrl".to_string());
    }
    if parsed.modifiers.alt {
        parts.push("alt".to_string());
    }
    if parsed.modifiers.shift {
        parts.push("shift".to_string());
    }
    if parsed.modifiers.cmd {
        parts.push("cmd".to_string());
    }
    let key = match parsed.key {
        Key::Char(' ') => "space".to_string(),
        Key::Char('-') => {
            if parts.is_empty() {
                return "-".to_string();
            }
            // GPUI parses a trailing `--` after modifiers as the literal `-` key.
            let mut joined = parts.join("-");
            joined.push_str("--");
            return joined;
        }
        Key::Char(c) => c.to_ascii_lowercase().to_string(),
        Key::Enter => "enter".to_string(),
        Key::Escape => "escape".to_string(),
        Key::Tab => "tab".to_string(),
        Key::Backspace => "backspace".to_string(),
        Key::Delete => "delete".to_string(),
        Key::Insert => "insert".to_string(),
        Key::Up => "up".to_string(),
        Key::Down => "down".to_string(),
        Key::Left => "left".to_string(),
        Key::Right => "right".to_string(),
        Key::Home => "home".to_string(),
        Key::End => "end".to_string(),
        Key::PageUp => "pageup".to_string(),
        Key::PageDown => "pagedown".to_string(),
        Key::F(n) => format!("f{n}"),
    };
    parts.push(key);
    parts.join("-")
}

/// Convert a single GPUI `-`-delimited chord (`cmd-k`, `secondary-shift-p`,
/// `cmd--`) into `nsh/keymap` `+`-delimited syntax so `ShortcutInput` renders
/// native platform keycaps. Returns an empty string for incomplete/unparsed
/// manual drafts so the recorder shows its placeholder cleanly.
fn gpui_chord_to_nsh_stroke(chord: &str) -> String {
    let trimmed = chord.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
        return String::new();
    }
    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    let mut cmd = false;
    let mut key: Option<String> = None;

    let tokens: Vec<&str> = trimmed.split('-').collect();
    let mut idx = 0;
    while idx < tokens.len() {
        let tok = tokens[idx];
        let is_last = idx + 1 == tokens.len();
        if tok.is_empty() && idx + 1 < tokens.len() && tokens[idx + 1].is_empty() {
            key = Some("-".to_string());
            idx += 2;
            continue;
        }
        match tok.to_ascii_lowercase().as_str() {
            "ctrl" | "control" if !is_last => ctrl = true,
            "alt" | "opt" | "option" if !is_last => alt = true,
            "shift" if !is_last => shift = true,
            "cmd" | "super" | "win" | "meta" | "platform" if !is_last => cmd = true,
            "secondary" if !is_last => {
                if cfg!(target_os = "macos") {
                    cmd = true;
                } else {
                    ctrl = true;
                }
            }
            other => {
                let normalized = match other {
                    "return" => "enter",
                    "esc" => "escape",
                    "del" => "delete",
                    "minus" => "-",
                    "equal" | "equals" | "+" | "plus" => "=",
                    "comma" => ",",
                    "period" => ".",
                    "slash" => "/",
                    "backslash" => "\\",
                    k => k,
                };
                if !normalized.is_empty() {
                    key = Some(normalized.to_string());
                }
            }
        }
        idx += 1;
    }

    let Some(key) = key else {
        return String::new();
    };
    let mut parts: Vec<&str> = Vec::with_capacity(5);
    if ctrl {
        parts.push("ctrl");
    }
    if alt {
        parts.push("alt");
    }
    if shift {
        parts.push("shift");
    }
    if cmd {
        parts.push("cmd");
    }
    parts.push(&key);
    let candidate = parts.join("+");
    if Keystroke::parse_with(&candidate, cfg!(target_os = "macos")).is_ok() {
        candidate
    } else {
        String::new()
    }
}

#[allow(clippy::too_many_arguments)]
fn render_edit_shortcut_modal(
    action: &str,
    label: &str,
    default_binding: &str,
    snap_sig: Signal<Arc<SettingsSnapshot>>,
    loc: SettingsLocale,
    signals: SettingsUiSignals,
    bridge: &Arc<SettingsBridge>,
    theme: SettingsTheme,
) -> AnyElement {
    let b_clear = bridge.clone();
    let b_record_clear = bridge.clone();
    let action_submit = action.to_string();
    let b_submit = bridge.clone();
    let recording = signal(false);

    let recorder = shortcut_input()
        .w_full()
        .h(px(38.0))
        .px(px(12.0))
        .rounded(px(8.0))
        .flex_row()
        .items_center()
        .justify_center()
        .bg(move || {
            if recording.get() {
                mix_hsla(theme.input_bg, theme.primary, 0.14)
            } else {
                theme.input_bg
            }
        })
        .text_size(px(13.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(move || {
            if recording.get() {
                theme.primary
            } else if gpui_chord_to_nsh_stroke(&signals.shortcut_draft.get()).is_empty() {
                theme.fg_muted
            } else {
                theme.fg
            }
        })
        .cursor(Cursor::Pointer)
        .value(move || {
            let stroke = gpui_chord_to_nsh_stroke(&signals.shortcut_draft.get());
            Some(SharedString::from(stroke))
        })
        .placeholder(move || {
            Some(SharedString::from(if recording.get() {
                loc.tr(
                    "Press keys now… (Esc to cancel, Backspace to clear)",
                    "请直接按下组合键…（Esc 取消，Backspace 清空）",
                    "請直接按下組合鍵…（Esc 取消，Backspace 清空）",
                )
            } else {
                loc.tr(
                    "Click to record a shortcut",
                    "点击此处直接录制快捷键",
                    "點擊此處直接錄製快捷鍵",
                )
            }))
        })
        .accessibility_label(Some(SharedString::from(label.to_string())))
        .on_focus(move || recording.set(true))
        .on_blur(move || recording.set(false))
        .on_change(move |recorded: &SharedString| {
            let next = nsh_stroke_to_gpui_chord(recorded.as_str());
            signals.shortcut_draft.set(next);
            b_record_clear.send(SettingsCommand::ClearShortcutValidationError);
        });

    let body = view()
        .w_full()
        .flex_col()
        .gap(px(10.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(label.to_string())
                        .text_size(px(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg),
                )
                .child(muted_pill(
                    format!(
                        "{} {default_binding}",
                        loc.tr("Default:", "默认：", "預設：")
                    ),
                    true,
                    theme,
                )),
        )
        .child(recorder)
        .child(
            text(loc.tr(
                "Click the box above to record keys, or type GPUI chord syntax (e.g. cmd-k, ctrl-shift-p, alt-1).",
                "点击上方录制框直接按键录制，或手动输入快捷键组合语法（如 cmd-k、ctrl-shift-p、alt-1）。",
                "點擊上方錄製框直接按鍵錄製，或手動輸入快捷鍵組合語法（如 cmd-k、ctrl-shift-p、alt-1）。",
            ))
            .text_size(px(11.5))
            .text_color(theme.fg_muted),
        )
        .child(text_field_interactive(
            move || signals.shortcut_draft.get(),
            default_binding,
            true,
            false,
            false,
            None,
            true,
            true,
            theme,
            move |v| {
                signals.shortcut_draft.set(v);
                b_clear.send(SettingsCommand::ClearShortcutValidationError);
            },
            move |v| {
                let trimmed = v.trim().to_string();
                if !trimmed.is_empty() {
                    b_submit.send(SettingsCommand::SaveShortcut {
                        action: action_submit.clone(),
                        binding: trimmed,
                    });
                }
            },
        ))
        .child(dynamic(move || {
            let snap = snap_sig.get();
            if let Some(err) = &snap.shortcuts.validation_error {
                callout_banner(
                    icons::alert_triangle(),
                    err.clone(),
                    theme.danger,
                    None,
                    theme,
                )
            } else {
                view().size(px(0.0)).into_element()
            }
        }));

    let action_save = action.to_string();
    let b_save = bridge.clone();
    let action_reset = action.to_string();
    let b_reset = bridge.clone();
    let b_close = bridge.clone();
    let b_close2 = bridge.clone();

    let save_btn_live = dynamic(move || {
        let disabled = signals.shortcut_draft.get().trim().is_empty();
        let action_save = action_save.clone();
        let b_save = b_save.clone();
        primary_btn(
            loc.tr("Save", "保存", "儲存"),
            None,
            disabled,
            30.0,
            theme,
            move || {
                b_save.send(SettingsCommand::SaveShortcut {
                    action: action_save.clone(),
                    binding: signals.shortcut_draft.get_untracked().trim().to_string(),
                });
            },
        )
    })
    .into_element();

    modal_dialog(
        loc.tr("Edit keyboard shortcut", "编辑快捷键", "編輯快捷鍵"),
        460.0,
        body.into_element(),
        vec![
            ghost_btn(
                loc.tr("Reset to default", "恢复默认", "恢復預設"),
                Some(icons::rotate_ccw()),
                false,
                false,
                30.0,
                theme,
                move || {
                    b_reset.send(SettingsCommand::ResetShortcut(action_reset.clone()));
                    signals.active_modal.set(None);
                },
            ),
            secondary_btn(
                loc.tr("Cancel", "取消", "取消"),
                None,
                false,
                true,
                30.0,
                theme,
                move || {
                    b_close.send(SettingsCommand::ClearShortcutValidationError);
                    signals.active_modal.set(None);
                },
            ),
            save_btn_live,
        ],
        theme,
        move || {
            b_close2.send(SettingsCommand::ClearShortcutValidationError);
            signals.active_modal.set(None);
        },
    )
}

fn render_connections_add_ssh_modal(
    snap_sig: Signal<Arc<SettingsSnapshot>>,
    loc: SettingsLocale,
    signals: SettingsUiSignals,
    bridge: &Arc<SettingsBridge>,
    theme: SettingsTheme,
) -> AnyElement {
    let b_enter = bridge.clone();
    let b_refresh = bridge.clone();

    let probe_banners = dynamic(move || {
        let snap = snap_sig.get();
        let conn = &snap.connections;
        let mut col = view().w_full().flex_col().gap(px(8.0));
        let mut any = false;
        if let ConnectionsProbeSnapshot::Probing(msg) = &conn.probe_state {
            any = true;
            col = col.child(callout_banner(
                icons::network(),
                msg.clone(),
                theme.primary,
                None,
                theme,
            ));
        } else if let ConnectionsProbeSnapshot::Added(msg) = &conn.probe_state {
            any = true;
            col = col.child(callout_banner(
                icons::check_circle(),
                msg.clone(),
                theme.success,
                None,
                theme,
            ));
        }
        for warn in &conn.host_warnings {
            any = true;
            col = col.child(callout_banner(
                icons::alert_triangle(),
                warn.clone(),
                theme.warning,
                None,
                theme,
            ));
        }
        if any {
            col.into_element()
        } else {
            view().size(px(0.0)).into_element()
        }
    });

    let refresh_btn_live = dynamic(move || {
        let probing = matches!(
            snap_sig.get().connections.probe_state,
            ConnectionsProbeSnapshot::Probing(_)
        );
        let b_refresh = b_refresh.clone();
        ghost_btn(
            loc.tr("Refresh", "刷新", "重新整理"),
            Some(icons::refresh()),
            false,
            probing,
            24.0,
            theme,
            move || b_refresh.send(SettingsCommand::ConnectionsRefreshDiscovery),
        )
    });

    // Fixed-height scrollable host list avoids "small box -> big box" jumps and
    // preserves scroll position when selecting hosts or refreshing discovery.
    let host_list_live = dynamic(move || {
        let snap = snap_sig.get();
        let conn = &snap.connections;
        let selected_host = signals.conn_selected_host.get();
        if conn.discovered_hosts.is_empty() {
            return view()
                .w_full()
                .min_h(px(190.0))
                .flex_col()
                .items_center()
                .justify_center()
                .child(
                    text(loc.tr(
                        "No host aliases found in ~/.ssh/config.",
                        "~/.ssh/config 中未找到主机别名。",
                        "~/.ssh/config 中未找到主機別名。",
                    ))
                    .text_size(px(12.0))
                    .text_color(theme.fg_muted),
                )
                .into_element();
        }
        let mut host_list = view().w_full().flex_col().gap(px(5.0));
        for h in &conn.discovered_hosts {
            let is_sel = selected_host.as_deref() == Some(h.alias.as_str());
            let alias = h.alias.clone();
            let bg = if is_sel {
                theme.tinted_surface(theme.primary)
            } else {
                theme.surface_card
            };
            let hov = mix_hsla(bg, theme.fg, 0.05);
            host_list = host_list.child(
                button()
                    .on_press(move || {
                        signals.conn_selected_host.set(Some(alias.clone()));
                        signals.conn_manual_host.set(alias.clone());
                    })
                    .w_full()
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(8.0))
                    .bg(bg)
                    .hover(move |s| s.bg(hov))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        view()
                            .flex_col()
                            .items_start()
                            .gap(px(1.0))
                            .child(
                                text(h.alias.clone())
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg),
                            )
                            .child(
                                text(h.summary.clone())
                                    .text_size(px(11.0))
                                    .font_family(SharedString::from("monospace"))
                                    .text_color(theme.fg_muted),
                            ),
                    )
                    .child(if is_sel {
                        svg(icons::check())
                            .size(px(14.0))
                            .flex_shrink_0()
                            .text_color(theme.primary)
                            .into_element()
                    } else {
                        view().size(px(14.0)).into_element()
                    }),
            );
        }
        host_list.into_element()
    });

    let body = view()
        .w_full()
        .flex_col()
        .gap(px(12.0))
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(5.0))
                .child(
                    text(loc.tr(
                        "SSH host or user@host[:port]",
                        "SSH 主机别名或 user@host[:port]",
                        "SSH 主機別名或 user@host[:port]",
                    ))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_secondary),
                )
                .child(text_field_interactive(
                    move || signals.conn_manual_host.get(),
                    loc.tr(
                        "devbox or ubuntu@10.0.0.12:22",
                        "devbox 或 ubuntu@10.0.0.12:22",
                        "devbox 或 ubuntu@10.0.0.12:22",
                    ),
                    true,
                    false,
                    true,
                    None,
                    true,
                    false,
                    theme,
                    move |v| signals.conn_manual_host.set(v),
                    move |v| {
                        let target = if !v.trim().is_empty() {
                            v.trim().to_string()
                        } else {
                            signals
                                .conn_selected_host
                                .get_untracked()
                                .unwrap_or_default()
                        };
                        if !target.is_empty() {
                            signals.active_modal.set(None);
                            b_enter.send(SettingsCommand::ConnectionsProbeAndAddSsh(target));
                        }
                    },
                )),
        )
        .child(probe_banners)
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text(loc.tr(
                        "Discovered from ~/.ssh/config",
                        "从 ~/.ssh/config 发现的主机",
                        "從 ~/.ssh/config 探索到的主機",
                    ))
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_muted),
                )
                .child(refresh_btn_live),
        )
        .child(
            view()
                .w_full()
                .h(px(210.0))
                .min_h(px(0.0))
                .overflow_hidden()
                .child(scroll().size_full().child(host_list_live)),
        );

    let b_probe = bridge.clone();
    let probe_btn_live = dynamic(move || {
        let probing = matches!(
            snap_sig.get().connections.probe_state,
            ConnectionsProbeSnapshot::Probing(_)
        );
        let manual = signals.conn_manual_host.get();
        let selected_host = signals.conn_selected_host.get();
        let effective_target = if !manual.trim().is_empty() {
            manual.trim().to_string()
        } else {
            selected_host.unwrap_or_default()
        };
        let b_probe = b_probe.clone();
        primary_btn(
            if probing {
                loc.tr("Probing", "探测中", "探測中")
            } else {
                loc.tr("Probe & add", "探测并添加", "探測並新增")
            },
            None,
            effective_target.is_empty() || probing,
            30.0,
            theme,
            move || {
                signals.active_modal.set(None);
                b_probe.send(SettingsCommand::ConnectionsProbeAndAddSsh(
                    effective_target.clone(),
                ));
            },
        )
    })
    .into_element();

    modal_dialog(
        loc.tr("Add SSH host", "添加 SSH 主机", "新增 SSH 主機"),
        520.0,
        body.into_element(),
        vec![
            secondary_btn(
                loc.tr("Close", "关闭", "關閉"),
                None,
                false,
                true,
                30.0,
                theme,
                move || signals.active_modal.set(None),
            ),
            probe_btn_live,
        ],
        theme,
        move || signals.active_modal.set(None),
    )
}

fn render_connections_bootstrap_ssh_modal(
    snap_sig: Signal<Arc<SettingsSnapshot>>,
    loc: SettingsLocale,
    signals: SettingsUiSignals,
    bridge: &Arc<SettingsBridge>,
    theme: SettingsTheme,
) -> AnyElement {
    let b_gen = bridge.clone();
    let b_enter = bridge.clone();
    let b_output = bridge.clone();

    let output_live = dynamic(move || {
        let snap = snap_sig.get();
        let conn = &snap.connections;
        let mut col = view().w_full().flex_col().gap(px(10.0));
        if let Some(err) = &conn.bootstrap_error {
            col = col.child(callout_banner(
                icons::alert_triangle(),
                err.clone(),
                theme.danger,
                None,
                theme,
            ));
        }
        if let Some(cmd) = &conn.bootstrap_command {
            let b_copy = b_output.clone();
            let cmd_copy = cmd.clone();
            let notice = loc
                .tr("Command copied", "已复制命令", "已複製指令")
                .to_string();
            col = col
                .child(
                    scroll()
                        .w_full()
                        .max_h(px(160.0))
                        .p(px(10.0))
                        .rounded(px(8.0))
                        .bg(theme.field_bg(true))
                        .child(
                            text(cmd.clone())
                                .text_size(px(11.0))
                                .line_height(px(16.0))
                                .font_family(SharedString::from("monospace"))
                                .text_color(theme.fg),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_end()
                        .gap(px(8.0))
                        .child(secondary_btn(
                            loc.tr("Copy command", "复制命令", "複製指令"),
                            Some(icons::copy()),
                            false,
                            true,
                            28.0,
                            theme,
                            move || {
                                b_copy.send(SettingsCommand::CopyToClipboard {
                                    text: cmd_copy.clone(),
                                    notice: Some(notice.clone()),
                                });
                            },
                        )),
                );
        } else if conn.bootstrap_error.is_none() {
            col = col.child(
                view()
                    .w_full()
                    .h(px(120.0))
                    .rounded(px(8.0))
                    .bg(theme.surface_card)
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .px(px(16.0))
                    .child(
                        text(loc.tr(
                            "Enter the target Linux username and click Generate to create the setup command.",
                            "输入目标 Linux 用户名并点击“生成命令”以获取初始化脚本。",
                            "輸入目標 Linux 使用者名稱並點擊「產生指令」以取得初始化腳本。",
                        ))
                        .text_size(px(12.0))
                        .text_color(theme.fg_muted),
                    ),
            );
        }
        col.into_element()
    });

    let body = view()
        .w_full()
        .flex_col()
        .gap(px(12.0))
        .child(
            text(loc.tr(
                "Generate a one-liner that prepares a Linux host with SSH key access and prerequisites for Vibex.",
                "生成一条用于 Linux 主机的初始化命令，自动配置 SSH 公钥与 Vibex 远程运行环境。",
                "產生一條用於 Linux 主機的初始化指令，自動設定 SSH 公鑰與 Vibex 遠端執行環境。",
            ))
            .text_size(px(12.0))
            .line_height(px(17.5))
            .text_color(theme.fg_muted),
        )
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(view().flex_1().child(text_field_interactive(
                    move || signals.conn_bootstrap_user.get(),
                    loc.tr(
                        "Linux username (e.g. ubuntu)",
                        "Linux 用户名（例如 ubuntu）",
                        "Linux 使用者名稱（例如 ubuntu）",
                    ),
                    true,
                    false,
                    true,
                    None,
                    true,
                    false,
                    theme,
                    move |v| signals.conn_bootstrap_user.set(v),
                    move |v| {
                        b_enter.send(SettingsCommand::ConnectionsGenerateBootstrap(v));
                    },
                )))
                .child(primary_btn(
                    loc.tr("Generate", "生成命令", "產生指令"),
                    None,
                    false,
                    32.0,
                    theme,
                    move || {
                        b_gen.send(SettingsCommand::ConnectionsGenerateBootstrap(
                            signals.conn_bootstrap_user.get_untracked(),
                        ));
                    },
                )),
        )
        .child(view().w_full().min_h(px(130.0)).child(output_live));

    let b_recheck = bridge.clone();
    modal_dialog(
        loc.tr("Bootstrap SSH host", "初始化 SSH 主机", "初始化 SSH 主機"),
        560.0,
        body.into_element(),
        vec![
            ghost_btn(
                loc.tr(
                    "Recheck SSH hosts",
                    "重新扫描 SSH 主机",
                    "重新掃描 SSH 主機",
                ),
                Some(icons::refresh()),
                false,
                false,
                30.0,
                theme,
                move || {
                    b_recheck.send(SettingsCommand::ConnectionsRefreshDiscovery);
                    signals
                        .active_modal
                        .set(Some(ActiveSettingsModal::ConnectionsAddSsh));
                },
            ),
            secondary_btn(
                loc.tr("Close", "关闭", "關閉"),
                None,
                false,
                true,
                30.0,
                theme,
                move || signals.active_modal.set(None),
            ),
        ],
        theme,
        move || signals.active_modal.set(None),
    )
}

fn render_connections_add_wsl_modal(
    snap_sig: Signal<Arc<SettingsSnapshot>>,
    loc: SettingsLocale,
    signals: SettingsUiSignals,
    bridge: &Arc<SettingsBridge>,
    theme: SettingsTheme,
) -> AnyElement {
    let b_retry_outer = bridge.clone();
    let distros_live = dynamic(move || {
        let snap = snap_sig.get();
        let conn = &snap.connections;
        let selected = signals
            .conn_wsl_selected
            .get()
            .or_else(|| conn.wsl_distros.first().cloned());

        if conn.wsl_loading {
            return view()
                .w_full()
                .min_h(px(180.0))
                .flex_col()
                .items_center()
                .justify_center()
                .child(
                    text(loc.tr(
                        "Loading WSL distributions…",
                        "正在加载 WSL 发行版…",
                        "正在載入 WSL 發行版…",
                    ))
                    .text_size(px(12.5))
                    .text_color(theme.fg_muted),
                )
                .into_element();
        }
        if let Some(err) = &conn.wsl_error {
            let b_retry = b_retry_outer.clone();
            return callout_banner(
                icons::alert_triangle(),
                err.clone(),
                theme.danger,
                Some(secondary_btn(
                    loc.tr("Retry", "重试", "重試"),
                    Some(icons::refresh()),
                    false,
                    true,
                    26.0,
                    theme,
                    move || b_retry.send(SettingsCommand::ConnectionsLoadWslDistros),
                )),
                theme,
            );
        }
        if conn.wsl_distros.is_empty() {
            return view()
                .w_full()
                .min_h(px(180.0))
                .flex_col()
                .items_center()
                .justify_center()
                .child(
                    text(loc.tr(
                        "No WSL distributions detected on this machine.",
                        "本机未检测到 WSL 发行版。",
                        "本機未偵測到 WSL 發行版。",
                    ))
                    .text_size(px(12.5))
                    .text_color(theme.fg_muted),
                )
                .into_element();
        }

        let mut list = view().w_full().flex_col().gap(px(5.0));
        for distro in &conn.wsl_distros {
            let is_sel = selected.as_deref() == Some(distro.as_str());
            let d = distro.clone();
            let bg = if is_sel {
                theme.tinted_surface(theme.primary)
            } else {
                theme.surface_card
            };
            let hov = mix_hsla(bg, theme.fg, 0.05);
            list = list.child(
                button()
                    .on_press(move || signals.conn_wsl_selected.set(Some(d.clone())))
                    .w_full()
                    .px(px(12.0))
                    .py(px(9.0))
                    .rounded(px(8.0))
                    .bg(bg)
                    .hover(move |s| s.bg(hov))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        text(distro.clone())
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg),
                    )
                    .child(if is_sel {
                        svg(icons::check())
                            .size(px(14.0))
                            .flex_shrink_0()
                            .text_color(theme.primary)
                            .into_element()
                    } else {
                        view().size(px(14.0)).into_element()
                    }),
            );
        }
        list.into_element()
    });

    let check_error_live = dynamic(move || {
        let snap = snap_sig.get();
        let conn = &snap.connections;
        if let Some(err) = &conn.wsl_check_error {
            callout_banner(
                icons::alert_triangle(),
                err.clone(),
                theme.danger,
                None,
                theme,
            )
        } else {
            view().size(px(0.0)).into_element()
        }
    });

    let body = view()
        .w_full()
        .flex_col()
        .gap(px(12.0))
        .child(
            view()
                .w_full()
                .h(px(200.0))
                .min_h(px(0.0))
                .overflow_hidden()
                .child(scroll().size_full().child(distros_live)),
        )
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(5.0))
                .child(
                    text(loc.tr("Server port", "服务端端口", "伺服器連接埠"))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_secondary),
                )
                .child(text_field(
                    move || signals.conn_wsl_port.get(),
                    "8765",
                    true,
                    false,
                    true,
                    Some(160.0),
                    theme,
                    move |v| signals.conn_wsl_port.set(v),
                )),
        )
        .child(check_error_live);

    let b_footer = bridge.clone();
    let footer_live = dynamic(move || {
        let snap = snap_sig.get();
        let conn = &snap.connections;
        let selected = signals
            .conn_wsl_selected
            .get()
            .or_else(|| conn.wsl_distros.first().cloned());
        let can_connect = selected.is_some() && !conn.wsl_checking;
        let b_close = b_footer.clone();
        let b_connect = b_footer.clone();
        view()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(secondary_btn(
                loc.tr("Cancel", "取消", "取消"),
                None,
                conn.wsl_checking,
                true,
                30.0,
                theme,
                move || {
                    b_close.send(SettingsCommand::ConnectionsCloseWslDialog);
                    signals.active_modal.set(None);
                },
            ))
            .child(primary_btn(
                if conn.wsl_checking {
                    loc.tr("Checking", "检查中", "檢查中")
                } else {
                    loc.tr("Connect", "连接", "連線")
                },
                None,
                !can_connect,
                30.0,
                theme,
                move || {
                    if let Some(distro) = selected.clone() {
                        b_connect.send(SettingsCommand::ConnectionsConnectWsl {
                            distro,
                            port_raw: signals.conn_wsl_port.get_untracked(),
                        });
                    }
                },
            ))
            .into_element()
    })
    .into_element();

    let b_close2 = bridge.clone();
    modal_dialog(
        loc.tr("Add WSL distribution", "添加 WSL 发行版", "新增 WSL 發行版"),
        480.0,
        body.into_element(),
        vec![footer_live],
        theme,
        move || {
            b_close2.send(SettingsCommand::ConnectionsCloseWslDialog);
            signals.active_modal.set(None);
        },
    )
}

fn render_connections_pair_link_modal(
    snap_sig: Signal<Arc<SettingsSnapshot>>,
    loc: SettingsLocale,
    signals: SettingsUiSignals,
    bridge: &Arc<SettingsBridge>,
    theme: SettingsTheme,
) -> AnyElement {
    let needs_server_memo = computed(move || {
        let entry = signals.conn_pair_entry.get();
        let trimmed = entry.trim();
        !trimmed.is_empty()
            && !trimmed.contains("://")
            && !trimmed.starts_with("vibex:")
            && !trimmed.starts_with('#')
            && !trimmed.starts_with('{')
    });

    let b_enter1 = bridge.clone();
    let b_enter2 = bridge.clone();
    let server_row_live = dynamic(move || {
        if !needs_server_memo.get() {
            return view().size(px(0.0)).into_element();
        }
        let b_enter2 = b_enter2.clone();
        view()
            .w_full()
            .flex_col()
            .gap(px(4.0))
            .child(
                text(loc.tr("Server address", "服务端地址", "伺服器位址"))
                    .text_size(px(11.5))
                    .text_color(theme.fg_secondary),
            )
            .child(text_field_interactive(
                move || signals.conn_pair_server.get(),
                "http://192.168.1.20:8765",
                true,
                false,
                true,
                None,
                false,
                false,
                theme,
                move |v| signals.conn_pair_server.set(v),
                move |server_url| {
                    let entry = signals.conn_pair_entry.get_untracked();
                    if !entry.trim().is_empty() {
                        b_enter2
                            .send(SettingsCommand::ConnectionsSubmitPairing { entry, server_url });
                    }
                },
            ))
            .into_element()
    });

    let error_live = dynamic(move || {
        let snap = snap_sig.get();
        if let Some(err) = &snap.connections.pairing_error {
            callout_banner(
                icons::alert_triangle(),
                err.clone(),
                theme.danger,
                None,
                theme,
            )
        } else {
            view().size(px(0.0)).into_element()
        }
    });

    let body = view()
        .w_full()
        .flex_col()
        .gap(px(10.0))
        .child(
            text(loc.tr(
                "Paste a vibex:// pairing link, JSON payload, or short pairing code from a remote Vibex server.",
                "粘贴来自远程 Vibex 服务端的 vibex:// 配对链接、JSON 或短配对码。",
                "貼上來自遠端 Vibex 伺服器的 vibex:// 配對連結、JSON 或短配對碼。",
            ))
            .text_size(px(12.0))
            .line_height(px(17.5))
            .text_color(theme.fg_muted),
        )
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(4.0))
                .child(
                    text(loc.tr(
                        "Pairing link or code",
                        "配对链接或配对码",
                        "配對連結或配對碼",
                    ))
                    .text_size(px(11.5))
                    .text_color(theme.fg_secondary),
                )
                .child(text_field_interactive(
                    move || signals.conn_pair_entry.get(),
                    loc.tr(
                        "vibex://pair?... or ABCD-1234",
                        "vibex://pair?... 或 ABCD-1234",
                        "vibex://pair?... 或 ABCD-1234",
                    ),
                    true,
                    false,
                    true,
                    None,
                    true,
                    false,
                    theme,
                    move |v| signals.conn_pair_entry.set(v),
                    move |entry| {
                        if !entry.trim().is_empty() {
                            b_enter1.send(SettingsCommand::ConnectionsSubmitPairing {
                                entry,
                                server_url: signals.conn_pair_server.get_untracked(),
                            });
                        }
                    },
                )),
        )
        .child(server_row_live)
        .child(error_live);

    let b_footer = bridge.clone();
    let footer_live = dynamic(move || {
        let busy = snap_sig.get().connections.pairing_busy;
        let can_submit = !signals.conn_pair_entry.get().trim().is_empty() && !busy;
        let b_close = b_footer.clone();
        let b_submit = b_footer.clone();
        view()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(secondary_btn(
                loc.tr("Cancel", "取消", "取消"),
                None,
                busy,
                true,
                30.0,
                theme,
                move || {
                    b_close.send(SettingsCommand::ConnectionsClosePairingDialog);
                    signals.active_modal.set(None);
                },
            ))
            .child(primary_btn(
                if busy {
                    loc.tr("Pairing", "配对中", "配對中")
                } else {
                    loc.tr("Pair", "立即配对", "立即配對")
                },
                None,
                !can_submit,
                30.0,
                theme,
                move || {
                    b_submit.send(SettingsCommand::ConnectionsSubmitPairing {
                        entry: signals.conn_pair_entry.get_untracked(),
                        server_url: signals.conn_pair_server.get_untracked(),
                    });
                },
            ))
            .into_element()
    })
    .into_element();

    let b_close2 = bridge.clone();
    modal_dialog(
        loc.tr("Pair remote runtime", "配对远程运行时", "配對遠端執行階段"),
        500.0,
        body.into_element(),
        vec![footer_live],
        theme,
        move || {
            b_close2.send(SettingsCommand::ConnectionsClosePairingDialog);
            signals.active_modal.set(None);
        },
    )
}

fn render_connections_uninstall_modal(
    profile_id: &str,
    name: &str,
    uses_adopted_home: bool,
    loc: SettingsLocale,
    signals: SettingsUiSignals,
    bridge: &Arc<SettingsBridge>,
    theme: SettingsTheme,
) -> AnyElement {
    let msg = loc.tr_fmt(
        "Stop and remove the remote Vibex runtime on \"{name}\"?",
        "确定停止并卸载「{name}」上的远程 Vibex 运行时吗？",
        "確定停止並解除安裝「{name}」上的遠端 Vibex 執行階段嗎？",
        &[("name", name.to_string())],
    );

    let mut body = view().w_full().flex_col().gap(px(12.0)).child(
        text(msg)
            .text_size(px(12.5))
            .line_height(px(18.0))
            .text_color(theme.fg_secondary),
    );

    if !uses_adopted_home {
        body = body.child(
            view()
                .w_full()
                .px(px(12.0))
                .py(px(10.0))
                .rounded(px(9.0))
                .bg(theme.surface_card)
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    view()
                        .flex_col()
                        .gap(px(2.0))
                        .flex_1()
                        .child(
                            text(loc.tr(
                                "Also delete remote ~/.vibex data",
                                "同时删除远程 ~/.vibex 数据目录",
                                "同時刪除遠端 ~/.vibex 資料目錄",
                            ))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg),
                        )
                        .child(
                            text(loc.tr(
                                "Permanently deletes sessions and databases stored on the remote host.",
                                "将永久删除远程主机上保存的会话与数据库。",
                                "將永久刪除遠端主機上儲存的工作階段與資料庫。",
                            ))
                            .text_size(px(11.0))
                            .text_color(theme.fg_muted),
                        ),
                )
                .child(dynamic(move || {
                    let remove_home = signals.conn_uninstall_remove_home.get();
                    toggle_switch(remove_home, false, theme, move || {
                        signals.conn_uninstall_remove_home.set(!remove_home);
                    })
                })),
        );
    }

    let b_un = bridge.clone();
    let pid = profile_id.to_string();
    modal_dialog(
        loc.tr(
            "Uninstall remote runtime",
            "卸载远程运行时",
            "解除安裝遠端執行階段",
        ),
        480.0,
        body.into_element(),
        vec![
            secondary_btn(
                loc.tr("Cancel", "取消", "取消"),
                None,
                false,
                true,
                30.0,
                theme,
                move || signals.active_modal.set(None),
            ),
            danger_btn(
                loc.tr("Uninstall", "确认卸载", "確認解除安裝"),
                Some(icons::trash()),
                true,
                false,
                30.0,
                theme,
                move || {
                    let rm_home =
                        !uses_adopted_home && signals.conn_uninstall_remove_home.get_untracked();
                    signals.active_modal.set(None);
                    b_un.send(SettingsCommand::ConnectionsUninstallSshRuntime {
                        profile_id: pid.clone(),
                        remove_home: rm_home,
                    });
                },
            ),
        ],
        theme,
        move || signals.active_modal.set(None),
    )
}

fn render_ssh_progress_modal(
    snap_sig: Signal<Arc<SettingsSnapshot>>,
    loc: SettingsLocale,
    bridge: &Arc<SettingsBridge>,
    theme: SettingsTheme,
) -> Option<AnyElement> {
    let initial_snap = snap_sig.get_untracked();
    let initial = initial_snap.connections.active_ssh_provisioning.as_ref()?;
    let profile_id = initial.profile_id.clone();
    let profile_name = initial.profile_name.clone();

    let b_diag = bridge.clone();
    let progress_live = dynamic(move || {
        let snap = snap_sig.get();
        let Some(prov) = &snap.connections.active_ssh_provisioning else {
            return view().w_full().into_element();
        };
        let total_steps = prov.total_steps.max(1);
        let display_step = if prov.status == ProvisioningPhase::Ready {
            total_steps
        } else {
            prov.step_index.min(total_steps)
        };
        let ratio = if prov.total_steps == 0 {
            0.0
        } else if prov.status == ProvisioningPhase::Ready {
            1.0
        } else {
            (display_step as f32 / total_steps as f32).clamp(0.0, 1.0)
        };
        let (phase_label, phase_color) = match prov.status {
            ProvisioningPhase::Pending => (loc.tr("Pending", "准备中", "準備中"), theme.fg_muted),
            ProvisioningPhase::Running => {
                (loc.tr("Provisioning", "部署中", "部署中"), theme.primary)
            }
            ProvisioningPhase::Cancelling => {
                (loc.tr("Cancelling", "取消中", "取消中"), theme.warning)
            }
            ProvisioningPhase::Ready => (loc.tr("Ready", "已完成", "已完成"), theme.success),
            ProvisioningPhase::Failed => (loc.tr("Failed", "失败", "失敗"), theme.danger),
            ProvisioningPhase::Cancelled => {
                (loc.tr("Cancelled", "已取消", "已取消"), theme.warning)
            }
        };

        let mut col = view()
            .w_full()
            .flex_col()
            .gap(px(12.0))
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        text(format!(
                            "{display_step}/{total_steps} · {}",
                            prov.step_label
                        ))
                        .text_size(px(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg),
                    )
                    .child(status_badge(phase_label, phase_color)),
            )
            .child(
                view()
                    .w_full()
                    .h(px(6.0))
                    .rounded_full()
                    .overflow_hidden()
                    .bg(theme.segmented_track(true))
                    .child(
                        view()
                            .h_full()
                            .w(relative(ratio))
                            .rounded_full()
                            .bg(phase_color),
                    ),
            );

        if let Some(detail) = &prov.detail {
            col = col.child(
                text(detail.clone())
                    .text_size(px(12.0))
                    .text_color(theme.fg_secondary),
            );
        }

        if let Some(err) = &prov.error {
            col = col.child(callout_banner(
                icons::alert_triangle(),
                err.clone(),
                theme.danger,
                None,
                theme,
            ));
        }

        if let Some(diag) = &prov.diagnostic_summary {
            let mut diag_card = view()
                .w_full()
                .p(px(10.0))
                .rounded(px(9.0))
                .bg(theme.surface_card)
                .flex_col()
                .gap(px(6.0))
                .child(
                    text(diag.clone())
                        .text_size(px(11.5))
                        .line_height(px(16.5))
                        .text_color(theme.fg_secondary),
                );
            if let Some(cmd) = &prov.diagnostic_log_command {
                diag_card = diag_card.child(
                    text(cmd.clone())
                        .text_size(px(11.0))
                        .font_family(SharedString::from("monospace"))
                        .text_color(theme.fg_muted),
                );
            }
            if let Some(copy_text) = &prov.log_copy_text {
                let b_copy = b_diag.clone();
                let c = copy_text.clone();
                diag_card = diag_card.child(view().w_full().flex_row().justify_end().child(
                    secondary_btn(
                        loc.tr("Copy diagnostics", "复制诊断信息", "複製診斷資訊"),
                        Some(icons::copy()),
                        false,
                        true,
                        26.0,
                        theme,
                        move || {
                            b_copy.send(SettingsCommand::CopyToClipboard {
                                text: c.clone(),
                                notice: None,
                            });
                        },
                    ),
                ));
            }
            col = col.child(diag_card);
        }

        col.into_element()
    });

    // Separate log visibility memo + persistent scroll container so server.log
    // streaming ticks update text in-place without resetting scroll offset.
    let pid_has_log = profile_id.clone();
    let has_log_memo = computed(move || {
        snap_sig
            .get()
            .connections
            .ssh_log
            .as_ref()
            .is_some_and(|log| log.profile_id == pid_has_log)
    });
    let pid_log_body = profile_id.clone();
    let log_section = dynamic(move || {
        if !has_log_memo.get() {
            return view().size(px(0.0)).into_element();
        }
        let pid_inner = pid_log_body.clone();
        view()
            .w_full()
            .h(px(180.0))
            .min_h(px(0.0))
            .rounded(px(8.0))
            .bg(theme.field_bg(true))
            .overflow_hidden()
            .child(scroll().size_full().p(px(10.0)).child(dynamic(move || {
                let snap = snap_sig.get();
                let Some(log) = &snap.connections.ssh_log else {
                    return view().size(px(0.0)).into_element();
                };
                if log.profile_id != pid_inner {
                    return view().size(px(0.0)).into_element();
                }
                if log.loading {
                    text(loc.tr(
                        "Loading server.log…",
                        "正在加载 server.log…",
                        "正在載入 server.log…",
                    ))
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted)
                    .into_element()
                } else if let Some(err) = &log.error {
                    text(err.clone())
                        .text_size(px(11.5))
                        .text_color(theme.danger)
                        .into_element()
                } else {
                    text(log.text.clone())
                        .text_size(px(11.0))
                        .line_height(px(15.5))
                        .font_family(SharedString::from("monospace"))
                        .text_color(theme.fg_secondary)
                        .into_element()
                }
            })))
            .into_element()
    });

    let body = view()
        .w_full()
        .min_h(px(120.0))
        .flex_col()
        .gap(px(12.0))
        .child(progress_live)
        .child(log_section);

    let b_log = bridge.clone();
    let pid_log = profile_id.clone();
    let b_footer = bridge.clone();
    let pid_retry = profile_id;
    let action_btn_live = dynamic(move || {
        let status = snap_sig
            .get()
            .connections
            .active_ssh_provisioning
            .as_ref()
            .map(|p| p.status);
        match status {
            Some(ProvisioningPhase::Pending | ProvisioningPhase::Running) => {
                let b_cancel = b_footer.clone();
                danger_btn(
                    loc.tr("Cancel setup", "取消部署", "取消部署"),
                    None,
                    false,
                    false,
                    30.0,
                    theme,
                    move || b_cancel.send(SettingsCommand::ConnectionsCancelSshProvisioning),
                )
            }
            Some(ProvisioningPhase::Failed | ProvisioningPhase::Cancelled) => {
                let b_retry = b_footer.clone();
                let pid = pid_retry.clone();
                primary_btn(
                    loc.tr("Retry", "重试", "重試"),
                    Some(icons::refresh()),
                    false,
                    30.0,
                    theme,
                    move || {
                        b_retry.send(SettingsCommand::ConnectionsRetrySshProvisioning(
                            pid.clone(),
                        ))
                    },
                )
            }
            _ => view().size(px(0.0)).into_element(),
        }
    })
    .into_element();

    let b_close = bridge.clone();
    let b_close2 = bridge.clone();

    Some(modal_dialog(
        format!(
            "{} — {}",
            loc.tr("SSH setup", "SSH 部署进度", "SSH 部署進度"),
            profile_name
        ),
        580.0,
        body.into_element(),
        vec![
            ghost_btn(
                loc.tr("View server.log", "查看 server.log", "檢視 server.log"),
                Some(icons::square_terminal()),
                false,
                false,
                30.0,
                theme,
                move || b_log.send(SettingsCommand::ConnectionsRequestSshLog(pid_log.clone())),
            ),
            action_btn_live,
            secondary_btn(
                loc.tr("Close", "关闭", "關閉"),
                None,
                false,
                true,
                30.0,
                theme,
                move || b_close.send(SettingsCommand::ConnectionsCloseSshProgress),
            ),
        ],
        theme,
        move || b_close2.send(SettingsCommand::ConnectionsCloseSshProgress),
    ))
}

fn render_wsl_progress_modal(
    snap_sig: Signal<Arc<SettingsSnapshot>>,
    loc: SettingsLocale,
    bridge: &Arc<SettingsBridge>,
    theme: SettingsTheme,
) -> Option<AnyElement> {
    let initial_snap = snap_sig.get_untracked();
    let initial = initial_snap.connections.active_wsl_provisioning.as_ref()?;
    let distro_title = initial.distro.clone();
    let port_title = initial.port;

    let body = view().w_full().min_h(px(110.0)).child(dynamic(move || {
        let snap = snap_sig.get();
        let Some(prov) = &snap.connections.active_wsl_provisioning else {
            return view().w_full().into_element();
        };
        let total_steps = prov.total_steps.max(1);
        let display_step = if prov.status == ProvisioningPhase::Ready {
            total_steps
        } else {
            prov.step_index.min(total_steps)
        };
        let ratio = if prov.total_steps == 0 {
            0.0
        } else if prov.status == ProvisioningPhase::Ready {
            1.0
        } else {
            (display_step as f32 / total_steps as f32).clamp(0.0, 1.0)
        };
        let (phase_label, phase_color) = match prov.status {
            ProvisioningPhase::Pending => (loc.tr("Pending", "准备中", "準備中"), theme.fg_muted),
            ProvisioningPhase::Running => (loc.tr("Setting up", "配置中", "設定中"), theme.primary),
            ProvisioningPhase::Cancelling => {
                (loc.tr("Cancelling", "取消中", "取消中"), theme.warning)
            }
            ProvisioningPhase::Ready => (loc.tr("Ready", "已完成", "已完成"), theme.success),
            ProvisioningPhase::Failed => (loc.tr("Failed", "失败", "失敗"), theme.danger),
            ProvisioningPhase::Cancelled => {
                (loc.tr("Cancelled", "已取消", "已取消"), theme.warning)
            }
        };

        let mut col = view()
            .w_full()
            .flex_col()
            .gap(px(12.0))
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        text(format!(
                            "{display_step}/{total_steps} · {}",
                            prov.step_label
                        ))
                        .text_size(px(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg),
                    )
                    .child(status_badge(phase_label, phase_color)),
            )
            .child(
                view()
                    .w_full()
                    .h(px(6.0))
                    .rounded_full()
                    .overflow_hidden()
                    .bg(theme.segmented_track(true))
                    .child(
                        view()
                            .h_full()
                            .w(relative(ratio))
                            .rounded_full()
                            .bg(phase_color),
                    ),
            );

        if let Some(detail) = &prov.detail {
            col = col.child(
                text(detail.clone())
                    .text_size(px(12.0))
                    .text_color(theme.fg_secondary),
            );
        }

        if let Some(err) = &prov.error {
            col = col.child(callout_banner(
                icons::alert_triangle(),
                err.clone(),
                theme.danger,
                None,
                theme,
            ));
        }

        col.into_element()
    }));

    let b_retry_outer = bridge.clone();
    let retry_live = dynamic(move || {
        let snap = snap_sig.get();
        let Some(prov) = &snap.connections.active_wsl_provisioning else {
            return view().size(px(0.0)).into_element();
        };
        if matches!(
            prov.status,
            ProvisioningPhase::Failed | ProvisioningPhase::Cancelled
        ) {
            let b_retry = b_retry_outer.clone();
            let distro = prov.distro.clone();
            let port = prov.port;
            primary_btn(
                loc.tr("Retry", "重试", "重試"),
                Some(icons::refresh()),
                false,
                30.0,
                theme,
                move || {
                    b_retry.send(SettingsCommand::ConnectionsRetryWslProvisioning {
                        distro: distro.clone(),
                        port,
                    });
                },
            )
        } else {
            view().size(px(0.0)).into_element()
        }
    })
    .into_element();

    let b_close = bridge.clone();
    let b_close2 = bridge.clone();
    Some(modal_dialog(
        format!("WSL — {distro_title} (:{port_title})"),
        520.0,
        body.into_element(),
        vec![
            retry_live,
            secondary_btn(
                loc.tr("Close", "关闭", "關閉"),
                None,
                false,
                true,
                30.0,
                theme,
                move || b_close.send(SettingsCommand::ConnectionsCloseWslProgress),
            ),
        ],
        theme,
        move || b_close2.send(SettingsCommand::ConnectionsCloseWslProgress),
    ))
}

/// Mounts the archived session preview modal shell and its scroll container
/// once for the active session, updating only the inner message column when
/// `preview_sig` updates (e.g. `loading: true -> false` or loading earlier
/// turns). This prevents the initial height jump, entrance flash, and scroll
/// position reset when older messages are prepended.
pub fn render_archived_preview_modal_live(
    preview_sig: Signal<Option<ArchivedSessionPreviewSnapshot>>,
    loc: SettingsLocale,
    signals: SettingsUiSignals,
    bridge: &Arc<SettingsBridge>,
    theme: SettingsTheme,
) -> Option<AnyElement> {
    let initial = preview_sig.get_untracked()?;
    let b_body = bridge.clone();
    let live_viewport = scroll()
        .size_full()
        .child(dynamic(move || {
            let Some(preview) = preview_sig.get() else {
                return view().w_full().min_h(px(420.0)).into_element();
            };
            render_archived_preview_viewport_inner(&preview, loc, &b_body, theme)
        }))
        .into_element();
    Some(render_archived_preview_shell(
        &initial,
        live_viewport,
        loc,
        signals,
        bridge,
        theme,
    ))
}

fn render_archived_preview_viewport_inner(
    preview: &ArchivedSessionPreviewSnapshot,
    loc: SettingsLocale,
    bridge: &Arc<SettingsBridge>,
    theme: SettingsTheme,
) -> AnyElement {
    if preview.loading {
        return view()
            .w_full()
            .min_h(px(420.0))
            .flex_col()
            .items_center()
            .justify_center()
            .child(
                text(loc.tr(
                    "Loading conversation…",
                    "正在加载会话内容…",
                    "正在載入對話內容…",
                ))
                .text_size(px(12.5))
                .text_color(theme.fg_muted),
            )
            .into_element();
    }

    if let Some(err) = &preview.error {
        return view()
            .w_full()
            .min_h(px(420.0))
            .flex_col()
            .child(callout_banner(
                icons::alert_triangle(),
                err.clone(),
                theme.danger,
                None,
                theme,
            ))
            .into_element();
    }

    if !preview.has_older && preview.turns.is_empty() {
        return view()
            .w_full()
            .min_h(px(420.0))
            .flex_col()
            .items_center()
            .justify_center()
            .child(
                text(loc.tr(
                    "No messages in this archived session.",
                    "该归档会话暂无消息记录。",
                    "此封存工作階段暫無訊息記錄。",
                ))
                .text_size(px(12.0))
                .text_color(theme.fg_muted),
            )
            .into_element();
    }

    let mut turns_col = view().w_full().flex_col().gap(px(8.0));

    if preview.has_older {
        let b_older = bridge.clone();
        let sid = preview.session_id.clone();
        turns_col = turns_col.child(view().w_full().flex_row().justify_center().child(
            secondary_btn(
                if preview.loading_older {
                    loc.tr(
                        "Loading earlier messages",
                        "正在加载更早消息",
                        "正在載入較早訊息",
                    )
                } else {
                    loc.tr("Load earlier messages", "加载更早的消息", "載入較早的訊息")
                },
                None,
                preview.loading_older,
                true,
                28.0,
                theme,
                move || b_older.send(SettingsCommand::LoadOlderArchivedPreview(sid.clone())),
            ),
        ));
    }

    for turn in &preview.turns {
        let (card_bg, author_color) = match turn.role {
            ArchivedPreviewRole::User => (theme.tinted_surface(theme.primary), theme.primary),
            ArchivedPreviewRole::Agent => (theme.surface_card, theme.fg),
            ArchivedPreviewRole::Process => (theme.nested_tile_bg(), theme.fg_muted),
            ArchivedPreviewRole::Error => (theme.tinted_surface(theme.danger), theme.danger),
        };
        turns_col = turns_col.child(
            view()
                .w_full()
                .p(px(10.0))
                .rounded(px(9.0))
                .bg(card_bg)
                .flex_col()
                .gap(px(4.0))
                .child(
                    text(turn.author.clone())
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(author_color),
                )
                .child(
                    text(turn.content.clone())
                        .text_size(px(12.0))
                        .line_height(px(17.5))
                        .text_color(theme.fg),
                ),
        );
    }

    turns_col.into_element()
}

fn render_archived_preview_shell(
    preview: &ArchivedSessionPreviewSnapshot,
    viewport_content: AnyElement,
    loc: SettingsLocale,
    signals: SettingsUiSignals,
    bridge: &Arc<SettingsBridge>,
    theme: SettingsTheme,
) -> AnyElement {
    let body = view()
        .w_full()
        .min_h(px(0.0))
        .flex_col()
        .gap(px(10.0))
        .child(
            view()
                .w_full()
                .flex_shrink_0()
                .flex_row()
                .items_center()
                .flex_wrap()
                .gap(px(6.0))
                .child(muted_pill(preview.badge.clone(), false, theme))
                .child(
                    text(preview.meta_line.clone())
                        .text_size(px(11.5))
                        .text_color(theme.fg_muted),
                ),
        )
        .child(
            view()
                .w_full()
                .h(px(420.0))
                .min_h(px(0.0))
                .overflow_hidden()
                .child(viewport_content),
        );

    let sid_del = preview.session_id.clone();
    let title_del = preview.title.clone();
    let b_close_del = bridge.clone();

    let sid_rest = preview.session_id.clone();
    let b_rest = bridge.clone();

    let sid_open = preview.session_id.clone();
    let b_open = bridge.clone();

    let b_close = bridge.clone();
    let b_close2 = bridge.clone();

    modal_dialog(
        preview.title.clone(),
        740.0,
        body.into_element(),
        vec![
            danger_btn(
                loc.tr("Delete", "删除", "刪除"),
                Some(icons::trash()),
                false,
                false,
                30.0,
                theme,
                move || {
                    b_close_del.send(SettingsCommand::CloseArchivedSessionPreview);
                    signals.active_modal.set(Some(
                        ActiveSettingsModal::ArchivedConfirmDeleteSession {
                            id: sid_del.clone(),
                            title: title_del.clone(),
                        },
                    ));
                },
            ),
            secondary_btn(
                loc.tr("Restore", "恢复", "復原"),
                Some(icons::rotate_ccw()),
                false,
                true,
                30.0,
                theme,
                move || {
                    b_rest.send(SettingsCommand::RestoreArchivedSession(sid_rest.clone()));
                    b_rest.send(SettingsCommand::CloseArchivedSessionPreview);
                },
            ),
            primary_btn(
                loc.tr("Restore & open", "恢复并打开", "復原並開啟"),
                Some(icons::external_link()),
                false,
                30.0,
                theme,
                move || {
                    b_open.send(SettingsCommand::RestoreArchivedSessionAndOpen(
                        sid_open.clone(),
                    ));
                    b_open.send(SettingsCommand::CloseArchivedSessionPreview);
                },
            ),
            secondary_btn(
                loc.tr("Close", "关闭", "關閉"),
                None,
                false,
                true,
                30.0,
                theme,
                move || b_close.send(SettingsCommand::CloseArchivedSessionPreview),
            ),
        ],
        theme,
        move || b_close2.send(SettingsCommand::CloseArchivedSessionPreview),
    )
}

#[cfg(test)]
mod tests {
    use super::{gpui_chord_to_nsh_stroke, nsh_stroke_to_gpui_chord};

    #[test]
    fn shortcut_chord_conversion_roundtrips_common_and_edge_keys() {
        assert_eq!(nsh_stroke_to_gpui_chord("ctrl+shift+p"), "ctrl-shift-p");
        assert_eq!(nsh_stroke_to_gpui_chord("cmd+k"), "cmd-k");
        assert_eq!(nsh_stroke_to_gpui_chord("cmd+-"), "cmd--");
        assert_eq!(nsh_stroke_to_gpui_chord("-"), "-");
        assert_eq!(nsh_stroke_to_gpui_chord("alt+space"), "alt-space");
        assert_eq!(nsh_stroke_to_gpui_chord("f11"), "f11");
        assert_eq!(nsh_stroke_to_gpui_chord(""), "");

        assert_eq!(gpui_chord_to_nsh_stroke("ctrl-shift-p"), "ctrl+shift+p");
        assert_eq!(gpui_chord_to_nsh_stroke("cmd-k"), "cmd+k");
        assert_eq!(gpui_chord_to_nsh_stroke("cmd--"), "cmd+-");
        assert_eq!(gpui_chord_to_nsh_stroke("cmd-+"), "cmd+=");
        assert_eq!(gpui_chord_to_nsh_stroke("alt-space"), "alt+space");
        assert_eq!(gpui_chord_to_nsh_stroke("ctrl-esc"), "ctrl+escape");
        assert_eq!(gpui_chord_to_nsh_stroke(""), "");
        assert_eq!(gpui_chord_to_nsh_stroke("invalid chord with spaces"), "");
    }
}
