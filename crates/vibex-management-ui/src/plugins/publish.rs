//! Zero-server Published Creator Console, `Create with AI` 4-card starter
//! modal, GitHub OAuth 2.0 Device Flow dialog, and Native Publish Confirmation
//! Card (`docs/specs/surfaces/plugins.md` §6).

use std::sync::Arc;

use nsh_base::{button, input};
use nsh_core::prelude::*;
use vibex_core::{
    PLUGIN_MAX_RELEASE_NOTES_CHARS, PluginCheckSeverity, PluginPublisherDeviceAuthState,
    PluginVisibility, PublishedPluginSummary,
};
use vibex_nsh_ui::{
    NshLocale, NshTheme, accent_cta_btn, callout_banner, empty_state, format_bytes,
    format_compact_number, ghost_btn, icon_btn, icons, markdown_view, modal_dialog_custom,
    muted_pill, secondary_btn, section_card, setting_row, skeleton_bar, status_pill, text_field,
    toggle_switch, tonal_tile, tonal_tooltip, with_alpha,
};

use crate::{
    bridge::{
        ManagementBridge, ManagementCommand, ManagementSnapshot, PluginCreateStarterTemplate,
        PluginsSlice,
    },
    i18n,
    plugins::{
        PluginsLocalState, is_plugin_action_busy, loading_accent_cta_btn, loading_ghost_btn,
        loading_secondary_btn, render_busy_progress_banner,
    },
    shared::workbench_toolbar_dock,
};

/// Sub-View 3: `Published` Creator Console (GitHub Device Flow publisher strip,
/// published repositories with visibility controls, and saved publish drafts).
pub fn render_published_workbench(
    snap: &ManagementSnapshot,
    local: PluginsLocalState,
    switcher: AnyElement,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let plugins = &snap.plugins;
    let published_resp = plugins.published.as_ref();
    let account = published_resp.and_then(|p| p.account.as_ref());
    let published_list = published_resp.map(|p| p.plugins.as_slice()).unwrap_or(&[]);
    let drafts = published_resp.map(|p| p.drafts.as_slice()).unwrap_or(&[]);

    let is_local = plugins.is_local_authority;
    let any_busy = plugins.busy_action.is_some();
    let starting_device_auth = plugins.busy_action.as_deref() == Some("device-auth");
    let signing_out = plugins.busy_action.as_deref() == Some("sign_out");
    let initial_loading = plugins.published_loading && published_resp.is_none();

    let b_refresh = bridge.clone();
    let b_pub = bridge.clone();
    let trailing = view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(loading_ghost_btn(
            locale.tr("Refresh", "刷新", "重新整理"),
            locale.tr("Refreshing...", "刷新中...", "重新整理中..."),
            Some(icons::refresh()),
            false,
            plugins.published_loading,
            plugins.published_loading || any_busy,
            28.0,
            theme,
            move || b_refresh.send(ManagementCommand::RefreshPublishedPlugins),
        ))
        .child(loading_accent_cta_btn(
            locale.tr("Publish plugin", "发布插件", "發佈外掛"),
            locale.tr("Connecting...", "连接中...", "連接中..."),
            Some(icons::upload()),
            starting_device_auth && account.is_none(),
            !is_local || any_busy || initial_loading,
            28.0,
            theme,
            move || b_pub.send(ManagementCommand::OpenPluginPublishModal { source_dir: None }),
        ))
        .into_element();

    let dock = workbench_toolbar_dock(switcher, trailing);
    let mut body = view().w_full().flex_col().gap(px(16.0)).child(dock);

    if !is_local {
        body = body.child(callout_banner(
            icons::info(),
            locale.tr(
                "Connected to a remote runtime: publishing from a local directory requires a local Vibex runtime. You can still create plugins with AI, view published plugins, change visibility, unlist, or withdraw versions here.",
                "当前连接的是远程运行时：从本地目录打包发布仅支持本地 Vibex 运行时；远程模式下仍可用 AI 创建插件、查看已发布列表、修改可见性、下架或撤回版本。",
                "目前連線的是遠端執行階段：從本機資料夾打包發佈僅支援本機 Vibex 執行階段；遠端模式下仍可用 AI 建立外掛、檢視已發佈清單、修改可見性、下架或撤回版本。",
            ),
            theme.info,
            None,
            theme,
        ));
    }

    if initial_loading {
        let account_skel = section_card(
            Some(locale.tr(
                "GitHub publisher account",
                "GitHub 发布者账号",
                "GitHub 發佈者帳號",
            )),
            None,
            None,
            vec![
                view()
                    .w_full()
                    .px(px(14.0))
                    .py(px(14.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        view()
                            .flex_1()
                            .flex_col()
                            .gap(px(8.0))
                            .child(skeleton_bar(Some(160.0), 14.0, theme))
                            .child(skeleton_bar(Some(360.0), 11.0, theme)),
                    )
                    .child(skeleton_bar(Some(96.0), 28.0, theme))
                    .into_element(),
            ],
            theme,
        );
        let list_skel_rows: Vec<AnyElement> = (0..3)
            .map(|_| {
                view()
                    .w_full()
                    .px(px(14.0))
                    .py(px(14.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        view()
                            .flex_1()
                            .flex_col()
                            .gap(px(8.0))
                            .child(skeleton_bar(Some(200.0), 14.0, theme))
                            .child(skeleton_bar(Some(340.0), 11.0, theme)),
                    )
                    .child(skeleton_bar(Some(140.0), 26.0, theme))
                    .into_element()
            })
            .collect();
        body = body.child(account_skel).child(section_card(
            Some(locale.tr(
                "Published on GitHub",
                "已发布到 GitHub 的插件",
                "已發佈至 GitHub 的外掛",
            )),
            None,
            None,
            list_skel_rows,
            theme,
        ));
        return body.into_element();
    }

    // GitHub Publisher account card (Device Flow, zero Vibex server).
    let account_card = if let Some(acct) = account {
        let b_out = bridge.clone();
        section_card(
            Some(locale.tr("GitHub publisher account", "GitHub 发布者账号", "GitHub 發佈者帳號")),
            None,
            None,
            vec![setting_row(
                format!("@{}", acct.handle),
                Some(
                    locale
                        .tr(
                            "Token stored in OS keychain only. Public plugins publish with topic vibex-plugin; private plugins sync via your private repos.",
                            "令牌仅保存在系统钥匙串中。公开插件带 vibex-plugin 主题自动收录，私有插件通过你的私有仓库免费跨设备同步。",
                            "權杖僅儲存在系統鑰匙圈中。公開外掛附帶 vibex-plugin 主題自動收錄，私有外掛透過你的私有儲存庫免費跨裝置同步。",
                        )
                        .to_string(),
                ),
                loading_ghost_btn(
                    locale.tr("Sign out", "退出登录", "登出"),
                    locale.tr("Signing out...", "退出中...", "登出中..."),
                    None,
                    false,
                    signing_out,
                    any_busy,
                    26.0,
                    theme,
                    move || b_out.send(ManagementCommand::SignOutPublisher),
                ),
                false,
                false,
                theme,
            )],
            theme,
        )
    } else {
        let b_connect = bridge.clone();
        section_card(
            Some(locale.tr(
                "Connect GitHub to publish",
                "连接 GitHub 即可发布你的插件",
                "連接 GitHub 即可發佈你的外掛",
            )),
            None,
            None,
            vec![setting_row(
                locale.tr("GitHub OAuth Device Flow", "GitHub OAuth 设备码授权", "GitHub OAuth 裝置碼授權"),
                Some(
                    locale
                        .tr(
                            "No Vibex account required. Browsing, installing, and local dev work offline; sign in only when uploading Public or Private plugins.",
                            "无需注册 Vibex 账号。浏览、安装与本地开发免登录，仅在发布公开或私有同步插件时通过 GitHub 设备码授权。",
                            "無需註冊 Vibex 帳號。瀏覽、安裝與本機開發免登入，僅在發佈公開或私有同步外掛時透過 GitHub 裝置碼授權。",
                        )
                        .to_string(),
                ),
                loading_accent_cta_btn(
                    locale.tr("Connect GitHub", "连接 GitHub", "連接 GitHub"),
                    locale.tr("Connecting...", "连接中...", "連接中..."),
                    Some(icons::link()),
                    starting_device_auth,
                    any_busy,
                    28.0,
                    theme,
                    move || b_connect.send(ManagementCommand::StartPublisherDeviceAuth),
                ),
                false,
                false,
                theme,
            )],
            theme,
        )
    };
    body = body.child(account_card);

    if published_list.is_empty() && drafts.is_empty() {
        let b_start = bridge.clone();
        body = body.child(empty_state(
            icons::upload(),
            locale.tr(
                "No published plugins yet",
                "尚未发布过插件",
                "尚未發佈過外掛",
            ),
            Some(
                locale
                    .tr(
                        "Scaffold a plugin with AI or select any local plugin directory to validate and publish directly to GitHub Releases.",
                        "可以先用 AI 创建脚手架，或直接选择本地插件目录完成校验并发布到 GitHub Releases。",
                        "可以先用 AI 建立範本，或直接選擇本機外掛資料夾完成驗證並發佈至 GitHub Releases。",
                    )
                    .to_string(),
            ),
            is_local.then(|| {
                loading_secondary_btn(
                    locale.tr("Publish local folder", "发布本地插件目录", "發佈本機外掛資料夾"),
                    locale.tr("Connecting...", "连接中...", "連接中..."),
                    Some(icons::folder()),
                    starting_device_auth,
                    any_busy,
                    false,
                    30.0,
                    theme,
                    move || {
                        b_start.send(ManagementCommand::OpenPluginPublishModal { source_dir: None })
                    },
                )
            }),
            theme,
        ));
    } else if !published_list.is_empty() {
        let rows: Vec<AnyElement> = published_list
            .iter()
            .map(|item| {
                let seed_dir = drafts
                    .iter()
                    .find(|d| d.slug == item.slug)
                    .map(|d| d.source_dir.clone())
                    .or_else(|| {
                        snap.plugins
                            .installed
                            .iter()
                            .find(|p| {
                                p.plugin_id == item.plugin_id
                                    && matches!(
                                        p.source_kind,
                                        vibex_core::PluginSourceKind::LocalDirectory
                                            | vibex_core::PluginSourceKind::AiAuthored
                                    )
                            })
                            .and_then(|p| p.source_uri.clone())
                    });
                render_published_row(
                    plugins,
                    item,
                    is_local,
                    seed_dir,
                    local,
                    locale,
                    theme,
                    bridge.clone(),
                )
            })
            .collect();
        body = body.child(section_card(
            Some(locale.tr(
                "Published on GitHub",
                "已发布到 GitHub 的插件",
                "已發佈至 GitHub 的外掛",
            )),
            None,
            None,
            rows,
            theme,
        ));
    }

    if !drafts.is_empty() {
        let rows: Vec<AnyElement> = drafts
            .iter()
            .map(|draft| {
                let b_resume = bridge.clone();
                let dir = draft.source_dir.clone();
                view()
                    .w_full()
                    .px(px(14.0))
                    .py(px(10.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                text(format!("{} · v{}", draft.slug, draft.version))
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg),
                            )
                            .child(
                                text(draft.source_dir.clone())
                                    .text_size(px(11.5))
                                    .font_family(SharedString::from("monospace"))
                                    .text_color(theme.fg_muted)
                                    .truncate(),
                            ),
                    )
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(muted_pill(
                                i18n::plugin_visibility_label(draft.visibility, locale),
                                false,
                                theme,
                            ))
                            .child(secondary_btn(
                                locale.tr("Publish", "继续发布", "繼續發佈"),
                                None,
                                !is_local || any_busy,
                                false,
                                26.0,
                                theme,
                                move || {
                                    b_resume.send(ManagementCommand::OpenPluginPublishModal {
                                        source_dir: Some(dir.clone()),
                                    })
                                },
                            )),
                    )
                    .into_element()
            })
            .collect();
        body = body.child(section_card(
            Some(locale.tr("Saved publish drafts", "本地发布草稿", "本機發佈草稿")),
            None,
            None,
            rows,
            theme,
        ));
    }

    body.into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_published_row(
    plugins: &PluginsSlice,
    item: &PublishedPluginSummary,
    is_local: bool,
    seed_dir: Option<String>,
    local: PluginsLocalState,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let pid = item.plugin_id.as_str().to_string();
    let any_busy = plugins.busy_action.is_some();
    let updating_visibility = is_plugin_action_busy(plugins, &pid, "visibility");
    let withdrawing = is_plugin_action_busy(plugins, &pid, "withdraw");
    let vis_color = match item.visibility {
        PluginVisibility::Public => theme.success,
        PluginVisibility::Private => theme.info,
        PluginVisibility::Unlisted => theme.fg_muted,
    };
    let next_vis = match item.visibility {
        PluginVisibility::Public => PluginVisibility::Unlisted,
        PluginVisibility::Private | PluginVisibility::Unlisted => PluginVisibility::Public,
    };
    let toggle_label = match item.visibility {
        PluginVisibility::Public => locale.tr("Unlist", "取消公开索引", "取消公開索引"),
        PluginVisibility::Private | PluginVisibility::Unlisted => {
            locale.tr("Make public", "设为公开", "設為公開")
        }
    };
    let b_vis = bridge.clone();
    let pid_vis = pid.clone();
    let b_open = bridge.clone();
    let b_pub_new = bridge;
    let repo_url = item.repository_url.clone();
    let latest_ver = item.latest_version.clone();
    let display_name = item.name.clone();

    let mut meta_parts = Vec::new();
    if !item.latest_version.is_empty() {
        meta_parts.push(format!("v{}", item.latest_version));
    }
    meta_parts.push(item.repository_url.clone());
    meta_parts.push(format!("↓ {}", format_compact_number(item.downloads)));
    let meta_line = meta_parts.join(" · ");

    let mut title_row = view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(
            text(item.name.clone())
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg)
                .truncate(),
        )
        .child(status_pill(
            i18n::plugin_visibility_label(item.visibility, locale),
            vis_color,
            false,
            theme,
        ));
    if item.visibility == PluginVisibility::Public {
        title_row = title_row.child(muted_pill(
            if item.indexed {
                locale.tr("Indexed", "已收录", "已收錄")
            } else {
                locale.tr("Pending index", "待收录", "待收錄")
            },
            false,
            theme,
        ));
    }

    let mut actions = view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .child(ghost_btn(
            locale.tr("Open repo", "打开仓库", "開啟儲存庫"),
            Some(icons::external_link()),
            false,
            false,
            26.0,
            theme,
            move || {
                b_open.send(ManagementCommand::OpenExternalUrl {
                    url: repo_url.clone(),
                })
            },
        ))
        .child(secondary_btn(
            locale.tr("Publish new version", "发布新版本", "發佈新版本"),
            Some(icons::upload()),
            !is_local || any_busy,
            false,
            26.0,
            theme,
            move || {
                b_pub_new.send(ManagementCommand::OpenPluginPublishModal {
                    source_dir: seed_dir.clone(),
                })
            },
        ))
        .child(loading_secondary_btn(
            toggle_label,
            locale.tr("Updating...", "更新中...", "更新中..."),
            None,
            updating_visibility,
            any_busy,
            false,
            26.0,
            theme,
            move || {
                b_vis.send(ManagementCommand::SetPublishedPluginVisibility {
                    plugin_id: pid_vis.clone(),
                    visibility: next_vis,
                })
            },
        ));
    if !latest_ver.is_empty() {
        let pid_withdraw = pid;
        let name_withdraw = display_name;
        let ver_withdraw = latest_ver.clone();
        actions = actions.child(loading_ghost_btn(
            locale.tr_fmt(
                "Withdraw v{v}",
                "撤回 v{v}",
                "撤回 v{v}",
                &[("v", latest_ver)],
            ),
            locale.tr("Withdrawing...", "撤回中...", "撤回中..."),
            None,
            false,
            withdrawing,
            any_busy,
            26.0,
            theme,
            move || {
                local.withdraw_confirm.set(Some((
                    pid_withdraw.clone(),
                    name_withdraw.clone(),
                    ver_withdraw.clone(),
                )));
            },
        ));
    }

    view()
        .w_full()
        .px(px(14.0))
        .py(px(12.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .gap(px(4.0))
                .child(title_row)
                .child(
                    text(meta_line)
                        .text_size(px(11.5))
                        .font_family(SharedString::from("monospace"))
                        .text_color(theme.fg_muted)
                        .truncate(),
                ),
        )
        .child(actions)
        .into_element()
}

/// 4-card `Create with AI` Starter Modal (`Native Panel`, `Theme`, `Connector`, `AI Workflow Bundle`).
pub fn render_create_with_ai_modal(
    snap_sig: Signal<Arc<ManagementSnapshot>>,
    local: PluginsLocalState,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let (is_local_authority, default_parent_dir) = snap_sig.with_untracked(|s| {
        (
            s.plugins.is_local_authority,
            s.plugins.create_ai_default_parent_dir.clone(),
        )
    });

    let card_grid_slot = dynamic(move || {
        let selected = local.create_template.get();
        let templates = [
            (
                PluginCreateStarterTemplate::NativeUi,
                icons::extension_puzzle(),
                locale.tr("Native Panel Plugin", "原生面板插件", "原生面板外掛"),
                locale.tr(
                    "Sandboxed nsh(js) panel with @vibex/api HostChannel & hot reload.",
                    "带 @vibex/api 沙箱桥接与热重载的 nsh(js) 原生面板。",
                    "具備 @vibex/api 沙箱橋接與熱重載的 nsh(js) 原生面板。",
                ),
            ),
            (
                PluginCreateStarterTemplate::Theme,
                icons::palette(),
                locale.tr("Theme Plugin", "主题皮肤插件", "主題外觀外掛"),
                locale.tr(
                    "Paired Light/Dark semantic palette passing WCAG AA 4.5:1 contrast.",
                    "通过 4.5:1 对比度校验的浅色/深色配对语义主题包。",
                    "通過 4.5:1 對比度驗證的淺色/深色配對語意主題包。",
                ),
            ),
            (
                PluginCreateStarterTemplate::Connector,
                icons::plug(),
                locale.tr("Connector Plugin", "连接器插件", "連接器外掛"),
                locale.tr(
                    "External API, webhook, and scheduled sync with secret-injected HTTP proxy.",
                    "外部服务 API、Webhook 与定时同步集成，支持密钥注入代理与 OAuth。",
                    "外部服務 API、Webhook 與排程同步整合，支援金鑰注入代理與 OAuth。",
                ),
            ),
            (
                PluginCreateStarterTemplate::CloudAssistant,
                icons::bot(),
                locale.tr(
                    "Cloud Assistant Connector",
                    "云端助手连接器",
                    "雲端助手連接器",
                ),
                locale.tr(
                    "Connect a hosted AI assistant into Bot Space with zero local workspace access.",
                    "把外部云端 AI 助手接入 Bot 空间，零本地工作区访问权限。",
                    "將外部雲端 AI 助手接入 Bot 空間，零本機工作區存取權限。",
                ),
            ),
            (
                PluginCreateStarterTemplate::McpBundle,
                icons::layers(),
                locale.tr("AI Workflow Bundle", "AI 工作流能力包", "AI 工作流能力包"),
                locale.tr(
                    "Reusable Agent skills, prompts, and schema-validated lightweight tools.",
                    "可复用的 Agent Skill、Prompt 模板与轻量工具集合。",
                    "可複用的 Agent Skill、Prompt 範本與輕量工具集合。",
                ),
            ),
        ];

        let mut card_grid = view().w_full().flex_col().gap(px(10.0));
        for chunk in templates.chunks(2) {
            let mut row = view().w_full().flex_row().gap(px(10.0));
            for &(tpl, ref icon_path, title, desc) in chunk {
                let is_selected = selected == tpl;
                row = row.child(
                    button()
                        .on_press(move || local.create_template.set(tpl))
                        .flex_1()
                        .p(px(12.0))
                        .rounded(px(10.0))
                        .bg(if is_selected {
                            theme.surface_subtle
                        } else {
                            theme.surface_card
                        })
                        .border_1()
                        .border_color(if is_selected {
                            theme.primary
                        } else {
                            theme.card_border
                        })
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(svg(icon_path.clone()).size(px(15.0)).text_color(
                                    if is_selected {
                                        theme.primary
                                    } else {
                                        theme.fg_muted
                                    },
                                ))
                                .child(
                                    text(title)
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.fg),
                                ),
                        )
                        .child(text(desc).text_size(px(11.5)).text_color(theme.fg_muted)),
                );
            }
            card_grid = card_grid.child(row);
        }
        card_grid.into_element()
    });

    let (slug_placeholder, name_placeholder) = match local.create_template.get_untracked() {
        PluginCreateStarterTemplate::NativeUi => ("my-awesome-plugin", "My Awesome Plugin"),
        PluginCreateStarterTemplate::Theme => ("my-custom-theme", "My Custom Theme"),
        PluginCreateStarterTemplate::Connector => ("my-service-connector", "My Service Connector"),
        PluginCreateStarterTemplate::CloudAssistant => ("my-cloud-assistant", "My Cloud Assistant"),
        PluginCreateStarterTemplate::McpBundle => ("my-workflow-kit", "My Workflow Kit"),
    };

    let b_clear_slug = bridge.clone();
    let b_clear_dir = bridge.clone();
    let b_pick_dir = bridge.clone();
    let b_status = bridge.clone();

    let location_block: AnyElement = if is_local_authority {
        let dir_placeholder = if default_parent_dir.is_empty() {
            "plugins/dev".to_owned()
        } else {
            default_parent_dir.clone()
        };
        view()
            .w_full()
            .flex_col()
            .gap(px(4.0))
            .child(
                text(locale.tr("Project location", "工程保存位置", "專案儲存位置"))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg),
            )
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(view().flex_1().min_w(px(0.0)).child(text_field(
                        local.create_parent_dir,
                        dir_placeholder,
                        true,
                        false,
                        true,
                        None,
                        theme,
                        move |v| {
                            local.create_parent_dir.set(v);
                            let has_status = snap_sig.with_untracked(|s| {
                                s.plugins.create_ai_validation_error.is_some()
                                    || s.plugins.create_ai_conflict.is_some()
                            });
                            if has_status {
                                b_clear_dir.send(ManagementCommand::ClearCreatePluginStatus);
                            }
                        },
                    )))
                    .child(secondary_btn(
                        locale.tr("Browse", "选择目录", "選擇資料夾"),
                        Some(icons::folder()),
                        false,
                        true,
                        30.0,
                        theme,
                        move || b_pick_dir.send(ManagementCommand::PickCreatePluginParentFolder),
                    )),
            )
            .into_element()
    } else {
        dynamic(move || {
            let selected = local.create_template.get();
            let tpl_slug_placeholder = match selected {
                PluginCreateStarterTemplate::NativeUi => "my-awesome-plugin",
                PluginCreateStarterTemplate::Theme => "my-custom-theme",
                PluginCreateStarterTemplate::Connector => "my-service-connector",
                PluginCreateStarterTemplate::CloudAssistant => "my-cloud-assistant",
                PluginCreateStarterTemplate::McpBundle => "my-workflow-kit",
            };
            let slug_trimmed = local.create_slug.get().trim().to_ascii_lowercase();
            let parent_now = local.create_parent_dir.get();
            let effective_parent = if parent_now.trim().is_empty() {
                default_parent_dir.as_str()
            } else {
                parent_now.trim()
            };
            let preview_slug = if slug_trimmed.is_empty() {
                tpl_slug_placeholder
            } else {
                slug_trimmed.as_str()
            };
            let target_dir_preview = if effective_parent.is_empty() {
                format!("plugins/dev/{preview_slug}")
            } else {
                format!("{}/{preview_slug}", effective_parent.trim_end_matches('/'))
            };
            view()
                .w_full()
                .flex_col()
                .gap(px(4.0))
                .child(
                    text(locale.tr("Project location", "工程保存位置", "專案儲存位置"))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg),
                )
                .child(
                    text(locale.tr_fmt(
                        "Remote runtime managed directory: {path}",
                        "远程运行时托管目录：{path}",
                        "遠端執行階段受管目錄：{path}",
                        &[("path", target_dir_preview)],
                    ))
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
                )
                .into_element()
        })
        .into_element()
    };

    let status_slot = dynamic(move || {
        let (validation_err, conflict) = snap_sig.with(|s| {
            (
                s.plugins.create_ai_validation_error.clone(),
                s.plugins.create_ai_conflict.clone(),
            )
        });
        if validation_err.is_none() && conflict.is_none() {
            return view().size(px(0.0)).into_element();
        }
        let mut col = view().w_full().flex_col().gap(px(8.0));
        if let Some(err) = validation_err.as_deref() {
            col = col.child(callout_banner(
                icons::alert_triangle(),
                err,
                theme.danger,
                None,
                theme,
            ));
        }
        if let Some(conflict) = conflict.as_ref() {
            let suggested_slug = conflict.suggested_slug.clone();
            let b_use_suggested = b_status.clone();
            let b_continue_existing = b_status.clone();
            let mut actions = view().flex_row().items_center().flex_wrap().gap(px(8.0));
            if conflict.can_continue_existing {
                actions = actions.child(secondary_btn(
                    locale.tr(
                        "Continue in existing folder",
                        "继续开发已有目录",
                        "繼續開發已有資料夾",
                    ),
                    Some(icons::folder()),
                    false,
                    true,
                    28.0,
                    theme,
                    move || {
                        let parent_raw = local.create_parent_dir.get_untracked();
                        let parent_dir =
                            (!parent_raw.trim().is_empty()).then(|| parent_raw.trim().to_owned());
                        b_continue_existing.send(ManagementCommand::EnterPluginAuthoringMode {
                            template: local.create_template.get_untracked(),
                            slug: local.create_slug.get_untracked().trim().to_owned(),
                            name: local.create_name.get_untracked().trim().to_owned(),
                            parent_dir,
                            reuse_existing_dir: true,
                        });
                    },
                ));
            }
            actions = actions.child(secondary_btn(
                locale.tr_fmt(
                    "Use {slug}",
                    "改用 {slug}",
                    "改用 {slug}",
                    &[("slug", suggested_slug.clone())],
                ),
                Some(icons::sparkles()),
                false,
                true,
                28.0,
                theme,
                move || {
                    local.create_slug.set(suggested_slug.clone());
                    b_use_suggested.send(ManagementCommand::ClearCreatePluginStatus);
                },
            ));
            col = col.child(
                tonal_tile(theme)
                    .p(px(12.0))
                    .border_color(with_alpha(theme.warning, 0.45))
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        text(locale.tr_fmt(
                            "Folder `{path}` already exists and is not empty. Continue working inside it or switch to a new slug.",
                            "目录 `{path}` 已存在且非空。你可以直接继续开发该目录，或改用新的插件标识。",
                            "資料夾 `{path}` 已存在且非空。你可以直接繼續開發該資料夾，或改用新的外掛識別碼。",
                            &[("path", conflict.target_dir.clone())],
                        ))
                        .text_size(px(12.0))
                        .text_color(theme.fg),
                    )
                    .child(actions),
            );
        }
        col.into_element()
    });

    let body = view()
        .w_full()
        .flex_col()
        .gap(px(12.0))
        .child(card_grid_slot)
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(4.0))
                .child(
                    text(locale.tr(
                        "Plugin slug (lowercase kebab-case)",
                        "插件标识 slug（小写连字符）",
                        "外掛識別碼 slug（小寫連字號）",
                    ))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg),
                )
                .child(text_field(
                    local.create_slug,
                    slug_placeholder,
                    true,
                    false,
                    true,
                    None,
                    theme,
                    move |v| {
                        local.create_slug.set(v);
                        let has_status = snap_sig.with_untracked(|s| {
                            s.plugins.create_ai_validation_error.is_some()
                                || s.plugins.create_ai_conflict.is_some()
                        });
                        if has_status {
                            b_clear_slug.send(ManagementCommand::ClearCreatePluginStatus);
                        }
                    },
                )),
        )
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(4.0))
                .child(
                    text(locale.tr(
                        "Display name (optional)",
                        "显示名称（可选）",
                        "顯示名稱（選填）",
                    ))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg),
                )
                .child(text_field(
                    local.create_name,
                    name_placeholder,
                    false,
                    false,
                    true,
                    None,
                    theme,
                    move |v| local.create_name.set(v),
                )),
        )
        .child(location_block)
        .child(status_slot);

    let b_close = bridge.clone();
    let b_cancel = bridge.clone();
    let b_create = bridge;
    let footer = view()
        .w_full()
        .flex_shrink_0()
        .px(px(20.0))
        .py(px(14.0))
        .border_t_1()
        .border_color(theme.divider_border)
        .bg(theme.footer_bg())
        .flex_row()
        .items_center()
        .justify_end()
        .gap(px(8.0))
        .child(ghost_btn(
            locale.tr("Cancel", "取消", "取消"),
            None,
            false,
            false,
            30.0,
            theme,
            move || b_cancel.send(ManagementCommand::CloseCreatePluginWithAi),
        ))
        .child(dynamic(move || {
            let can_submit = !local.create_slug.get().trim().is_empty();
            let b_create = b_create.clone();
            accent_cta_btn(
                locale.tr(
                    "Start plugin creation",
                    "进入插件创作模式",
                    "進入外掛創作模式",
                ),
                Some(icons::sparkles()),
                !can_submit,
                30.0,
                theme,
                move || {
                    let parent_raw = local.create_parent_dir.get_untracked();
                    let parent_dir =
                        (!parent_raw.trim().is_empty()).then(|| parent_raw.trim().to_owned());
                    b_create.send(ManagementCommand::EnterPluginAuthoringMode {
                        template: local.create_template.get_untracked(),
                        slug: local.create_slug.get_untracked().trim().to_owned(),
                        name: local.create_name.get_untracked().trim().to_owned(),
                        parent_dir,
                        reuse_existing_dir: false,
                    })
                },
            )
            .into_element()
        }))
        .into_element();

    modal_dialog_custom(
        text(locale.tr(
            "Create plugin with AI",
            "用 AI 创建新插件",
            "用 AI 建立新外掛",
        ))
        .text_size(px(15.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.fg)
        .into_element(),
        600.0,
        body.into_element(),
        Some(footer),
        theme,
        move || b_close.send(ManagementCommand::CloseCreatePluginWithAi),
    )
}

/// 1-Step OAuth 2.0 Device Flow authorization modal (shared by GitHub
/// Publisher sign-in and connector plugin `device_code` OAuth flows).
pub fn render_device_auth_modal(
    snap_sig: Signal<Arc<ManagementSnapshot>>,
    local: PluginsLocalState,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let Some(auth) = snap_sig.with_untracked(|s| s.plugins.device_auth.clone()) else {
        return view().size(px(0.0)).into_element();
    };
    let b_close = bridge.clone();
    let b_cancel = bridge.clone();
    let b_open = bridge.clone();
    let b_copy = bridge.clone();
    let b_poll = bridge;
    let verify_url = auth.verification_uri.clone();
    let device_id = auth.device_code_id.clone();
    let code_to_copy = auth.user_code.clone();
    let copy_notice = locale
        .tr(
            "Verification code copied to clipboard",
            "验证码已复制到剪贴板",
            "驗證碼已複製到剪貼簿",
        )
        .to_owned();
    let provider = auth
        .provider_name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("GitHub")
        .to_owned();
    let is_plugin_oauth = auth.plugin_id.is_some();

    let copy_btn_slot = dynamic(move || {
        let is_copied = local.device_code_copied.get().as_deref() == Some(code_to_copy.as_str());
        let code_for_click = code_to_copy.clone();
        let copy_notice = copy_notice.clone();
        let b_copy = b_copy.clone();
        view()
            .flex_shrink_0()
            .tooltip(tonal_tooltip(
                if is_copied {
                    locale.tr("Copied", "已复制", "已複製")
                } else {
                    locale.tr("Copy code", "复制验证码", "複製驗證碼")
                },
                theme,
            ))
            .child(icon_btn(
                if is_copied {
                    icons::check()
                } else {
                    icons::copy()
                },
                28.0,
                15.0,
                if is_copied {
                    theme.success
                } else {
                    theme.fg_muted
                },
                false,
                theme,
                move || {
                    local.device_code_copied.set(Some(code_for_click.clone()));
                    b_copy.send(ManagementCommand::CopyToClipboard {
                        text: code_for_click.clone(),
                        notice: copy_notice.clone(),
                    });
                },
            ))
            .into_element()
    });

    let provider_status = provider.clone();
    let status_pill_slot = dynamic(move || {
        let state = snap_sig.with(|s| {
            s.plugins
                .device_auth
                .as_ref()
                .map(|a| a.state)
                .unwrap_or(PluginPublisherDeviceAuthState::Pending)
        });
        let (status_label, status_color) = match state {
            PluginPublisherDeviceAuthState::Pending => (
                locale.tr_fmt(
                    "Waiting for {provider} approval",
                    "等待你在浏览器中确认 {provider} 授权",
                    "等待你在瀏覽器中確認 {provider} 授權",
                    &[("provider", provider_status.clone())],
                ),
                theme.info,
            ),
            PluginPublisherDeviceAuthState::SlowDown => (
                locale.tr_fmt(
                    "Waiting for {provider} (rate limited)",
                    "等待 {provider} 响应",
                    "等待 {provider} 回應",
                    &[("provider", provider_status.clone())],
                ),
                theme.warning,
            ),
            PluginPublisherDeviceAuthState::Authorized => (
                locale.tr("Authorized", "授权成功", "授權成功").to_owned(),
                theme.success,
            ),
            PluginPublisherDeviceAuthState::Expired => (
                locale
                    .tr(
                        "Device code expired",
                        "设备码已过期，请重试",
                        "裝置碼已過期，請重試",
                    )
                    .to_owned(),
                theme.danger,
            ),
            PluginPublisherDeviceAuthState::Denied => (
                locale
                    .tr("Authorization declined", "已拒绝授权", "已拒絕授權")
                    .to_owned(),
                theme.danger,
            ),
        };
        status_pill(status_label, status_color, true, theme).into_element()
    });

    let intro_copy = locale.tr_fmt(
        "Open {provider} verification and enter the one-time code below. Your OAuth token stays strictly inside your OS keychain.",
        "打开 {provider} 验证页面并输入下方一次性设备码。授权令牌仅保存在系统密钥链中，绝不会暴露给插件脚本。",
        "開啟 {provider} 驗證頁面並輸入下方一次性裝置碼。授權權杖僅儲存在系統鑰匙圈中，絕不會暴露給外掛腳本。",
        &[("provider", provider.clone())],
    );

    let device_feedback_slot = dynamic(move || {
        let (polling, message, state) = snap_sig.with(|s| {
            s.plugins
                .device_auth
                .as_ref()
                .map(|a| (a.polling, a.message.clone(), a.state))
                .unwrap_or((false, None, PluginPublisherDeviceAuthState::Pending))
        });
        if polling {
            return render_busy_progress_banner(
                locale.tr(
                    "Checking authorization status...",
                    "正在检查授权状态...",
                    "正在檢查授權狀態...",
                ),
                theme,
            );
        }
        if let Some(msg) = message.filter(|m| !m.trim().is_empty()) {
            let tone = match state {
                PluginPublisherDeviceAuthState::Expired
                | PluginPublisherDeviceAuthState::Denied => theme.danger,
                PluginPublisherDeviceAuthState::SlowDown => theme.warning,
                _ => theme.info,
            };
            return callout_banner(icons::info(), msg, tone, None, theme);
        }
        view().size(px(0.0)).into_element()
    });

    let body = view()
        .w_full()
        .flex_col()
        .gap(px(14.0))
        .child(
            text(intro_copy)
                .text_size(px(12.5))
                .text_color(theme.fg_secondary),
        )
        .child(
            tonal_tile(theme)
                .p(px(16.0))
                .flex_col()
                .items_center()
                .gap(px(8.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .gap(px(12.0))
                        .child(view().w(px(28.0)).flex_shrink_0())
                        .child(
                            view().flex_shrink_0().child(
                                text(auth.user_code.clone())
                                    .text_size(px(24.0))
                                    .font_family(SharedString::from("monospace"))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.fg),
                            ),
                        )
                        .child(copy_btn_slot),
                )
                .child(
                    text(auth.verification_uri.clone())
                        .text_size(px(12.0))
                        .font_family(SharedString::from("monospace"))
                        .text_color(theme.fg_muted),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(status_pill_slot)
                .child(secondary_btn(
                    locale.tr_fmt(
                        "Open {provider} verification",
                        "打开 {provider} 验证页",
                        "開啟 {provider} 驗證頁",
                        &[("provider", provider.clone())],
                    ),
                    Some(icons::external_link()),
                    false,
                    true,
                    28.0,
                    theme,
                    move || {
                        b_open.send(ManagementCommand::OpenExternalUrl {
                            url: verify_url.clone(),
                        })
                    },
                )),
        )
        .child(device_feedback_slot);

    let footer = dynamic(move || {
        let (polling, terminal) = snap_sig.with(|s| {
            s.plugins
                .device_auth
                .as_ref()
                .map(|a| {
                    (
                        a.polling,
                        matches!(
                            a.state,
                            PluginPublisherDeviceAuthState::Authorized
                                | PluginPublisherDeviceAuthState::Expired
                                | PluginPublisherDeviceAuthState::Denied
                        ),
                    )
                })
                .unwrap_or((false, false))
        });
        let b_cancel = b_cancel.clone();
        let b_poll = b_poll.clone();
        let device_id = device_id.clone();
        view()
            .w_full()
            .flex_shrink_0()
            .px(px(20.0))
            .py(px(14.0))
            .border_t_1()
            .border_color(theme.divider_border)
            .bg(theme.footer_bg())
            .flex_row()
            .items_center()
            .justify_end()
            .gap(px(8.0))
            .child(ghost_btn(
                locale.tr("Cancel", "取消", "取消"),
                None,
                false,
                false,
                30.0,
                theme,
                move || b_cancel.send(ManagementCommand::CancelPublisherDeviceAuth),
            ))
            .child(loading_accent_cta_btn(
                locale.tr(
                    "Check authorization",
                    "立即检查授权状态",
                    "立即檢查授權狀態",
                ),
                locale.tr("Checking...", "检查中...", "檢查中..."),
                None,
                polling,
                polling || terminal,
                30.0,
                theme,
                move || {
                    b_poll.send(ManagementCommand::PollPublisherDeviceAuth {
                        device_code_id: device_id.clone(),
                    })
                },
            ))
            .into_element()
    })
    .into_element();

    let modal_title = if is_plugin_oauth {
        locale.tr_fmt(
            "Connect {provider}",
            "连接 {provider} 账号",
            "連接 {provider} 帳號",
            &[("provider", provider)],
        )
    } else {
        locale
            .tr(
                "Connect GitHub account",
                "连接 GitHub 发布账号",
                "連接 GitHub 發佈帳號",
            )
            .to_owned()
    };

    modal_dialog_custom(
        text(modal_title)
            .text_size(px(15.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.fg)
            .into_element(),
        480.0,
        body.into_element(),
        Some(footer),
        theme,
        move || b_close.send(ManagementCommand::CancelPublisherDeviceAuth),
    )
}

/// Native Publish Confirmation Card (`docs/specs/surfaces/plugins.md` §6.2).
pub fn render_publish_confirmation_modal(
    snap_sig: Signal<Arc<ManagementSnapshot>>,
    local: PluginsLocalState,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let b_close = bridge.clone();
    let b_pick = bridge.clone();
    let b_check = bridge.clone();
    let b_open_link = bridge.clone();
    let b_footer = bridge;

    let report_slot = dynamic(move || {
        let (handle, modal_opt) = snap_sig.with(|snap| {
            let handle = snap
                .plugins
                .published
                .as_ref()
                .and_then(|p| p.account.as_ref())
                .map(|a| a.handle.clone())
                .unwrap_or_else(|| "your-github".to_owned());
            (handle, snap.plugins.publish_modal.clone())
        });
        let Some(modal) = modal_opt else {
            return view().size(px(0.0)).into_element();
        };
        let Some(report) = modal.report.as_ref() else {
            return view().size(px(0.0)).into_element();
        };
        let mut rep_col = view().w_full().flex_col().gap(px(6.0)).child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(status_pill(
                    if report.valid {
                        locale.tr("Checks passed", "发布前校验通过", "發佈前驗證通過")
                    } else {
                        locale.tr(
                            "Checks failed",
                            "校验未通过，无法发布",
                            "驗證未通過，無法發佈",
                        )
                    },
                    if report.valid {
                        theme.success
                    } else {
                        theme.danger
                    },
                    true,
                    theme,
                ))
                .child(
                    text(locale.tr_fmt(
                        "{count} files · {size}",
                        "{count} 个文件 · {size}",
                        "{count} 個檔案 · {size}",
                        &[
                            ("count", report.file_count.to_string()),
                            ("size", format_bytes(report.total_bytes)),
                        ],
                    ))
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
                ),
        );

        if let Some(manifest) = report.manifest.as_ref() {
            let perms = manifest.capabilities.canonical_keys();
            rep_col = rep_col
                .child(
                    text(format!(
                        "{} · @{}/vibex-plugin-{} · v{}",
                        manifest.name, handle, manifest.slug, manifest.version
                    ))
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg),
                )
                .child(
                    text(locale.tr_fmt(
                        "Views: {views} · Themes: {themes} · MCP: {mcp} · Skills: {skills} · Permissions: {perms}",
                        "视图：{views} · 主题：{themes} · MCP：{mcp} · Skills：{skills} · 权限：{perms}",
                        "檢視：{views} · 主題：{themes} · MCP：{mcp} · Skills：{skills} · 權限：{perms}",
                        &[
                            ("views", manifest.contributes.views.len().to_string()),
                            ("themes", manifest.contributes.themes.len().to_string()),
                            ("mcp", manifest.contributes.mcp_servers.len().to_string()),
                            ("skills", manifest.contributes.skills.len().to_string()),
                            ("perms", perms.len().to_string()),
                        ],
                    ))
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
                );
        }

        for finding in report.findings.iter().take(5) {
            let color = match finding.severity {
                PluginCheckSeverity::Error => theme.danger,
                PluginCheckSeverity::Warning => theme.warning,
            };
            rep_col = rep_col.child(
                text(format!("[{}] {}", finding.code, finding.message))
                    .text_size(px(11.5))
                    .text_color(color),
            );
        }
        if !modal.files.is_empty() {
            let mut file_col = view().w_full().pt(px(4.0)).flex_col().gap(px(2.0)).child(
                text(locale.tr_fmt(
                    "Package files ({count})",
                    "打包文件清单（共 {count} 个）",
                    "打包檔案清單（共 {count} 個）",
                    &[("count", report.file_count.to_string())],
                ))
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg_secondary),
            );
            for path in modal.files.iter().take(12) {
                file_col = file_col.child(
                    text(path.clone())
                        .text_size(px(11.0))
                        .font_family(SharedString::from("monospace"))
                        .text_color(theme.fg_muted)
                        .truncate(),
                );
            }
            if report.file_count > 12 {
                file_col = file_col.child(
                    text(locale.tr_fmt(
                        "+ {more} more files",
                        "+ 其余 {more} 个文件",
                        "+ 其餘 {more} 個檔案",
                        &[("more", report.file_count.saturating_sub(12).to_string())],
                    ))
                    .text_size(px(11.0))
                    .text_color(theme.fg_muted),
                );
            }
            rep_col = rep_col.child(file_col);
        }
        tonal_tile(theme).p(px(12.0)).child(rep_col).into_element()
    });

    // Visibility selector (`Public` vs `Only me` private sync).
    let visibility_slot = dynamic(move || {
        let vis = local.publish_visibility.get();
        let locked = snap_sig.with(|s| {
            s.plugins
                .publish_modal
                .as_ref()
                .is_some_and(|m| m.busy || m.checking)
        });
        let mut col = view().w_full().flex_col().gap(px(12.0)).child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(ghost_btn(
                    locale.tr(
                        "Public (Marketplace)",
                        "公开（上架市场）",
                        "公開（上架市場）",
                    ),
                    None,
                    vis == PluginVisibility::Public,
                    locked,
                    28.0,
                    theme,
                    move || local.publish_visibility.set(PluginVisibility::Public),
                ))
                .child(ghost_btn(
                    locale.tr(
                        "Only me (Private repo sync)",
                        "仅自己可见（私有仓库同步）",
                        "僅自己可見（私有儲存庫同步）",
                    ),
                    None,
                    vis == PluginVisibility::Private,
                    locked,
                    28.0,
                    theme,
                    move || local.publish_visibility.set(PluginVisibility::Private),
                )),
        );
        if vis == PluginVisibility::Public {
            let submit_pr = local.publish_submit_pr.get();
            col = col.child(setting_row(
                locale.tr(
                    "Submit fast-track PR to vibex-ai/vibex-plugins",
                    "自动向 vibex-ai/vibex-plugins 提交快速收录 PR",
                    "自動向 vibex-ai/vibex-plugins 提交快速收錄 PR",
                ),
                None,
                toggle_switch(submit_pr, locked, theme, move || {
                    local.publish_submit_pr.set(!submit_pr);
                }),
                false,
                false,
                theme,
            ));
        }
        col.into_element()
    });

    let notes_mode_toggle_slot = dynamic(move || {
        let is_preview = local.publish_notes_preview.get();
        view()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .child(ghost_btn(
                locale.tr("Write", "编辑", "編輯"),
                None,
                !is_preview,
                false,
                24.0,
                theme,
                move || local.publish_notes_preview.set(false),
            ))
            .child(ghost_btn(
                locale.tr("Preview", "预览", "預覽"),
                None,
                is_preview,
                false,
                24.0,
                theme,
                move || local.publish_notes_preview.set(true),
            ))
            .into_element()
    });

    let notes_editor_slot = dynamic(move || {
        let is_preview = local.publish_notes_preview.get();
        let b_open_link = b_open_link.clone();
        view()
            .w_full()
            .rounded(px(8.0))
            .bg(theme.field_bg(true))
            .border_1()
            .border_color(move || {
                if local.publish_release_notes.get().chars().count()
                    > PLUGIN_MAX_RELEASE_NOTES_CHARS
                {
                    theme.danger
                } else {
                    theme.input_border
                }
            })
            .overflow_hidden()
            .child(if is_preview {
                scroll()
                    .w_full()
                    .min_h(px(128.0))
                    .max_h(px(220.0))
                    .px(px(10.0))
                    .py(px(8.0))
                    .child(dynamic(move || {
                        let b_open_link = b_open_link.clone();
                        markdown_view(
                            local.publish_release_notes.get(),
                            locale.tr("Nothing to preview yet", "暂无可预览内容", "尚無可預覽內容"),
                            theme,
                            move |url| {
                                b_open_link.send(ManagementCommand::OpenExternalUrl { url });
                            },
                        )
                        .into_element()
                    }))
            } else {
                scroll()
                    .w_full()
                    .min_h(px(128.0))
                    .max_h(px(220.0))
                    .px(px(10.0))
                    .py(px(8.0))
                    .child(
                        input()
                            .multiline(true)
                            .value(local.publish_release_notes)
                            .placeholder(locale.tr(
                                "## What's new\n\n- Added ...\n- Fixed ...",
                                "支持 Markdown 格式，例如：\n\n## 新增\n- ...\n\n## 修复\n- ...",
                                "支援 Markdown 格式，例如：\n\n## 新增\n- ...\n\n## 修復\n- ...",
                            ))
                            .placeholder_color(theme.fg_muted)
                            .caret_color(theme.primary)
                            .font_family(SharedString::from("monospace"))
                            .text_size(px(12.5))
                            .line_height(px(18.5))
                            .text_color(theme.fg)
                            .w_full()
                            .min_h(px(112.0))
                            .on_change(move |v: &str| {
                                local.publish_release_notes.set(v.to_owned())
                            }),
                    )
            })
            .into_element()
    });

    let notes_counter_slot = dynamic(move || {
        let notes_char_count = local.publish_release_notes.get().chars().count();
        let notes_too_long = notes_char_count > PLUGIN_MAX_RELEASE_NOTES_CHARS;
        text(format!(
            "{notes_char_count} / {PLUGIN_MAX_RELEASE_NOTES_CHARS}"
        ))
        .text_size(px(11.0))
        .font_family(SharedString::from("monospace"))
        .text_color(if notes_too_long {
            theme.danger
        } else {
            theme.fg_muted
        })
        .into_element()
    });

    let published_result_slot = dynamic(move || {
        let done = snap_sig.with(|s| {
            s.plugins
                .publish_modal
                .as_ref()
                .and_then(|m| m.published_result.clone())
        });
        let Some(done) = done else {
            return view().size(px(0.0)).into_element();
        };
        callout_banner(
            icons::check(),
            locale.tr_fmt(
                "Published v{version} · {url} (SHA-256: {sha})",
                "已发布 v{version} · {url}（SHA-256：{sha}）",
                "已發佈 v{version} · {url}（SHA-256：{sha}）",
                &[
                    ("version", done.version.clone()),
                    ("url", done.release_url.clone()),
                    ("sha", done.sha256[..done.sha256.len().min(12)].to_owned()),
                ],
            ),
            theme.success,
            None,
            theme,
        )
        .into_element()
    });

    let dir_actions_slot = dynamic(move || {
        let (checking, busy) = snap_sig.with(|s| {
            s.plugins
                .publish_modal
                .as_ref()
                .map(|m| (m.checking, m.busy))
                .unwrap_or((false, false))
        });
        let dir_empty = local.publish_dir_input.get().trim().is_empty();
        let b_pick = b_pick.clone();
        let b_check = b_check.clone();
        view()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(secondary_btn(
                locale.tr("Browse", "选择目录", "選擇資料夾"),
                Some(icons::folder()),
                checking || busy,
                true,
                30.0,
                theme,
                move || b_pick.send(ManagementCommand::PickPublishPluginFolder),
            ))
            .child(loading_secondary_btn(
                locale.tr("Validate", "运行校验", "執行驗證"),
                locale.tr("Validating...", "校验中...", "驗證中..."),
                Some(icons::shield_check()),
                checking,
                checking || busy || dir_empty,
                true,
                30.0,
                theme,
                move || {
                    let dir = local.publish_dir_input.get_untracked().trim().to_owned();
                    if !dir.is_empty() {
                        b_check
                            .send(ManagementCommand::CheckPublishPluginFolder { directory: dir });
                    }
                },
            ))
            .into_element()
    });

    let modal_status_slot = dynamic(move || {
        let (checking, busy, err) = snap_sig.with(|s| {
            let (checking, busy) = s
                .plugins
                .publish_modal
                .as_ref()
                .map(|m| (m.checking, m.busy))
                .unwrap_or((false, false));
            (checking, busy, s.plugins.error.clone())
        });
        if checking {
            return render_busy_progress_banner(
                locale.tr(
                    "Validating plugin manifest and package files...",
                    "正在校验插件清单与打包文件...",
                    "正在驗證外掛清單與打包檔案...",
                ),
                theme,
            );
        }
        if busy {
            return render_busy_progress_banner(
                locale.tr(
                    "Packaging and publishing to GitHub Releases...",
                    "正在打包并发布至 GitHub Releases...",
                    "正在打包並發佈至 GitHub Releases...",
                ),
                theme,
            );
        }
        if let Some(err) = err {
            return callout_banner(icons::alert_triangle(), err, theme.danger, None, theme);
        }
        view().size(px(0.0)).into_element()
    });

    let body = view()
        .w_full()
        .flex_col()
        .gap(px(12.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(view().flex_1().child(text_field(
                    local.publish_dir_input,
                    "/path/to/your-plugin",
                    true,
                    false,
                    true,
                    None,
                    theme,
                    move |v| local.publish_dir_input.set(v),
                )))
                .child(dir_actions_slot),
        )
        .child(modal_status_slot)
        .child(report_slot)
        .child(visibility_slot)
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(6.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    text(locale.tr(
                                        "Release notes",
                                        "版本更新说明",
                                        "版本更新說明",
                                    ))
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg),
                                )
                                .child(muted_pill("Markdown", false, theme)),
                        )
                        .child(notes_mode_toggle_slot),
                )
                .child(notes_editor_slot)
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            text(locale.tr(
                                "Supports Markdown headings, lists, links, and code blocks",
                                "支持 Markdown 标题、列表、链接与代码块",
                                "支援 Markdown 標題、清單、連結與程式碼區塊",
                            ))
                            .text_size(px(11.0))
                            .text_color(theme.fg_muted),
                        )
                        .child(notes_counter_slot),
                ),
        )
        .child(published_result_slot);

    let footer = dynamic(move || {
        let vis = local.publish_visibility.get();
        let notes_too_long =
            local.publish_release_notes.get().chars().count() > PLUGIN_MAX_RELEASE_NOTES_CHARS;
        let (checking, busy, can_publish, version_tag) = snap_sig.with(|snap| {
            let Some(modal) = snap.plugins.publish_modal.as_ref() else {
                return (false, false, false, String::new());
            };
            let can_publish = modal
                .report
                .as_ref()
                .is_some_and(|r| r.valid && r.manifest.is_some());
            let version_tag = modal
                .report
                .as_ref()
                .and_then(|r| r.manifest.as_ref())
                .map(|m| m.version.clone())
                .unwrap_or_default();
            (modal.checking, modal.busy, can_publish, version_tag)
        });
        let commit_label = if vis == PluginVisibility::Private {
            if version_tag.is_empty() {
                locale
                    .tr("Upload private plugin", "上传私有插件", "上傳私有外掛")
                    .to_owned()
            } else {
                locale.tr_fmt(
                    "Upload private v{version}",
                    "上传私有版 v{version}",
                    "上傳私有版 v{version}",
                    &[("version", version_tag.clone())],
                )
            }
        } else if version_tag.is_empty() {
            locale
                .tr("Publish to GitHub", "发布到 GitHub", "發佈至 GitHub")
                .to_owned()
        } else {
            locale.tr_fmt(
                "Publish v{version} to GitHub",
                "发布 v{version} 到 GitHub",
                "發佈 v{version} 至 GitHub",
                &[("version", version_tag.clone())],
            )
        };
        let b_cancel = b_footer.clone();
        let b_commit = b_footer.clone();

        view()
            .w_full()
            .flex_shrink_0()
            .px(px(20.0))
            .py(px(14.0))
            .border_t_1()
            .border_color(theme.divider_border)
            .bg(theme.footer_bg())
            .flex_row()
            .items_center()
            .justify_end()
            .gap(px(8.0))
            .child(ghost_btn(
                locale.tr("Cancel", "取消", "取消"),
                None,
                false,
                busy,
                30.0,
                theme,
                move || b_cancel.send(ManagementCommand::ClosePluginPublishModal),
            ))
            .child(loading_accent_cta_btn(
                commit_label,
                locale.tr("Publishing...", "正在发布...", "正在發佈..."),
                Some(icons::upload()),
                busy,
                !can_publish || checking || busy || notes_too_long,
                30.0,
                theme,
                move || {
                    b_commit.send(ManagementCommand::ConfirmPublishPlugin {
                        source_dir: local.publish_dir_input.get_untracked().trim().to_owned(),
                        visibility: local.publish_visibility.get_untracked(),
                        release_notes: local.publish_release_notes.get_untracked(),
                        submit_registry_pr: local.publish_submit_pr.get_untracked(),
                    })
                },
            ))
            .into_element()
    })
    .into_element();

    modal_dialog_custom(
        text(locale.tr(
            "Publish plugin to GitHub",
            "发布插件到 GitHub",
            "發佈外掛至 GitHub",
        ))
        .text_size(px(15.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.fg)
        .into_element(),
        580.0,
        body.into_element(),
        Some(footer),
        theme,
        move || b_close.send(ManagementCommand::ClosePluginPublishModal),
    )
}
