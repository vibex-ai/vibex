//! Config Center `Plugins` workbench (`Discover` | `Installed` | `Published`),
//! 5-Tab sticky-breadcrumb Detail Workbench, permission-delta upgrade review,
//! 30-day idle cleanup modal, local/archive/link import flow, live theme try-on
//! pill, and external link confirmation guard.

pub mod detail;
pub mod publish;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use nsh_base::button;
use nsh_core::{element::ImageSrc, prelude::*};
use vibex_core::{
    InstalledPlugin, PluginCategory, PluginCheckSeverity, PluginLifecycleState, PluginMarketEntry,
    PluginSourceKind, PluginThemeSwatch, PluginTrustTier, PluginVisibility,
};
use vibex_nsh_ui::{
    FilterChipItem, NshLocale, NshTheme, SegmentItem, accent_cta_btn, bind_card_grid_reveal_slot,
    callout_banner, card_grid, card_grid_columns, centered_stage, contrast_fg, danger_btn,
    empty_state, format_bytes, format_compact_number, ghost_btn, icon_btn, icons,
    modal_dialog_custom, muted_pill, outline_action_btn, pill_filter_bar, search_bar,
    search_bar_submit, secondary_btn, section_card, segmented_control, skeleton_bar, status_badge,
    status_pill, text_field, toggle_switch, tonal_tile, tonal_tooltip, with_alpha,
};

use crate::{
    bridge::{
        ManagementBridge, ManagementCommand, ManagementSnapshot, PluginCreateStarterTemplate,
        PluginDetailTab, PluginMarketSort, PluginPermissionRiskTier, PluginsSubView,
        classify_plugin_permission_tier, group_installed_plugins, parse_safe_external_link_host,
    },
    i18n,
    shared::{
        STAGE_HORIZONTAL_PADDING, WORKBENCH_STAGE_MAX_WIDTH, card_footer_meta_text,
        card_summary_text, catalog_card_frame, catalog_card_skeleton, quiet_installed_indicator,
        resource_mark_slot, reveal_block, toolbar_divider, workbench_section_header,
        workbench_toolbar_dock,
    },
};

/// Source filter inside the `Installed` sub-view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstalledSourceFilter {
    All,
    Marketplace,
    LocalDev,
    AiAuthored,
}

impl InstalledSourceFilter {
    fn id(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Marketplace => "marketplace",
            Self::LocalDev => "local",
            Self::AiAuthored => "ai",
        }
    }

    fn from_id(id: &str) -> Self {
        match id {
            "marketplace" => Self::Marketplace,
            "local" => Self::LocalDev,
            "ai" => Self::AiAuthored,
            _ => Self::All,
        }
    }

    fn matches(self, source: PluginSourceKind) -> bool {
        match self {
            Self::All => true,
            Self::Marketplace => matches!(
                source,
                PluginSourceKind::Marketplace | PluginSourceKind::GitRepository
            ),
            Self::LocalDev => source == PluginSourceKind::LocalDirectory,
            Self::AiAuthored => source == PluginSourceKind::AiAuthored,
        }
    }
}

/// Active lightbox preview items `(url, optional caption)` and current index.
pub type ScreenshotLightboxState = (Vec<(String, Option<String>)>, usize);

/// Local NSH Signals owned by the Plugins workbench.
#[derive(Clone, Copy)]
pub struct PluginsLocalState {
    pub market_query_nonce: Signal<u64>,
    pub market_query: Signal<String>,
    pub market_favorites_only: Signal<bool>,
    pub installed_search: Signal<String>,
    pub installed_source_filter: Signal<InstalledSourceFilter>,
    pub installed_favorites_only: Signal<bool>,
    pub turned_off_expanded: Signal<bool>,
    pub detail_tab: Signal<PluginDetailTab>,
    pub last_detail_plugin_id: Signal<Option<String>>,
    pub import_path_nonce: Signal<u64>,
    pub import_path_input: Signal<String>,
    pub install_review_nonce: Signal<u64>,
    pub install_approved_perms: Signal<BTreeSet<String>>,
    pub idle_review_open: Signal<bool>,
    pub idle_selected_ids: Signal<BTreeSet<String>>,
    pub external_link_confirm: Signal<Option<String>>,
    pub screenshot_lightbox: Signal<Option<ScreenshotLightboxState>>,
    pub uninstall_confirm: Signal<Option<(String, String)>>,
    pub withdraw_confirm: Signal<Option<(String, String, String)>>,
    pub secret_drafts: Signal<BTreeMap<String, String>>,
    pub secret_reveals: Signal<BTreeMap<String, Signal<bool>>>,
    pub settings_drafts: Signal<BTreeMap<String, String>>,
    pub settings_errors: Signal<BTreeMap<String, String>>,
    pub create_draft_nonce: Signal<u64>,
    pub create_parent_dir_nonce: Signal<u64>,
    pub create_template: Signal<PluginCreateStarterTemplate>,
    pub create_slug: Signal<String>,
    pub create_name: Signal<String>,
    pub create_parent_dir: Signal<String>,
    pub device_code_copied: Signal<Option<String>>,
    pub publish_dir_nonce: Signal<u64>,
    pub publish_dir_input: Signal<String>,
    pub publish_visibility: Signal<PluginVisibility>,
    pub publish_release_notes: Signal<String>,
    pub publish_notes_preview: Signal<bool>,
    pub publish_submit_pr: Signal<bool>,
}

impl PluginsLocalState {
    pub fn init() -> Self {
        Self {
            market_query_nonce: signal(0),
            market_query: signal(String::new()),
            market_favorites_only: signal(false),
            installed_search: signal(String::new()),
            installed_source_filter: signal(InstalledSourceFilter::All),
            installed_favorites_only: signal(false),
            turned_off_expanded: signal(false),
            detail_tab: signal(PluginDetailTab::Overview),
            last_detail_plugin_id: signal(None),
            import_path_nonce: signal(0),
            import_path_input: signal(String::new()),
            install_review_nonce: signal(0),
            install_approved_perms: signal(BTreeSet::new()),
            idle_review_open: signal(false),
            idle_selected_ids: signal(BTreeSet::new()),
            external_link_confirm: signal(None),
            screenshot_lightbox: signal(None),
            uninstall_confirm: signal(None),
            withdraw_confirm: signal(None),
            secret_drafts: signal(BTreeMap::new()),
            secret_reveals: signal(BTreeMap::new()),
            settings_drafts: signal(BTreeMap::new()),
            settings_errors: signal(BTreeMap::new()),
            create_draft_nonce: signal(0),
            create_parent_dir_nonce: signal(0),
            create_template: signal(PluginCreateStarterTemplate::NativeUi),
            create_slug: signal(String::new()),
            create_name: signal(String::new()),
            create_parent_dir: signal(String::new()),
            device_code_copied: signal(None),
            publish_dir_nonce: signal(0),
            publish_dir_input: signal(String::new()),
            publish_visibility: signal(PluginVisibility::Public),
            publish_release_notes: signal(String::new()),
            publish_notes_preview: signal(false),
            publish_submit_pr: signal(true),
        }
    }

    pub fn sync_from_snapshot(&self, snap: &ManagementSnapshot) {
        let plugins = &snap.plugins;
        if self.market_query_nonce.get_untracked() != plugins.market_query_nonce {
            self.market_query_nonce.set(plugins.market_query_nonce);
            self.market_query.set(plugins.market_query_seed.clone());
        }
        if self.import_path_nonce.get_untracked() != plugins.import_path_nonce {
            self.import_path_nonce.set(plugins.import_path_nonce);
            self.import_path_input.set(plugins.import_path_seed.clone());
        }
        if let Some(review) = plugins.pending_install_review.as_ref()
            && self.install_review_nonce.get_untracked() != review.review_nonce
        {
            self.install_review_nonce.set(review.review_nonce);
            self.install_approved_perms
                .set(review.plan.requested_permissions.iter().cloned().collect());
        }
        if let Some(pub_modal) = plugins.publish_modal.as_ref()
            && self.publish_dir_nonce.get_untracked() != pub_modal.source_dir_nonce
        {
            self.publish_dir_nonce.set(pub_modal.source_dir_nonce);
            self.publish_dir_input
                .set(pub_modal.source_dir_seed.clone());
            self.publish_visibility.set(pub_modal.visibility);
            self.publish_release_notes
                .set(pub_modal.release_notes.clone());
            self.publish_notes_preview.set(false);
            self.publish_submit_pr.set(pub_modal.submit_registry_pr);
        }
        if self.create_draft_nonce.get_untracked() != plugins.create_ai_draft_nonce {
            self.create_draft_nonce.set(plugins.create_ai_draft_nonce);
            self.create_parent_dir_nonce
                .set(plugins.create_ai_parent_dir_nonce);
            self.create_template.set(plugins.create_ai_template_seed);
            self.create_slug.set(plugins.create_ai_slug_seed.clone());
            self.create_name.set(plugins.create_ai_name_seed.clone());
            self.create_parent_dir
                .set(plugins.create_ai_parent_dir_seed.clone());
        } else if self.create_parent_dir_nonce.get_untracked() != plugins.create_ai_parent_dir_nonce
        {
            self.create_parent_dir_nonce
                .set(plugins.create_ai_parent_dir_nonce);
            self.create_parent_dir
                .set(plugins.create_ai_parent_dir_seed.clone());
        }
        if plugins.device_auth.is_none() && self.device_code_copied.get_untracked().is_some() {
            self.device_code_copied.set(None);
        }
        if self.last_detail_plugin_id.get_untracked() != plugins.selected_detail_id {
            self.last_detail_plugin_id
                .set(plugins.selected_detail_id.clone());
            self.secret_drafts.set(BTreeMap::new());
            self.secret_reveals.set(BTreeMap::new());
            self.settings_drafts.set(BTreeMap::new());
            self.settings_errors.set(BTreeMap::new());
        }
        if plugins.selected_detail_id.is_none()
            && self.detail_tab.get_untracked() != PluginDetailTab::Overview
        {
            self.detail_tab.set(PluginDetailTab::Overview);
        }
    }

    /// Returns a stable per-`(plugin_id, setting_key)` reveal signal without
    /// subscribing the caller to `secret_reveals` mutations, preventing eye
    /// toggle resets and signal leaks on every re-render.
    pub fn secret_reveal_signal(&self, scoped_key: &str) -> Signal<bool> {
        let mut map = self.secret_reveals.get_untracked();
        if let Some(&sig) = map.get(scoped_key) {
            return sig;
        }
        let sig = signal(false);
        map.insert(scoped_key.to_owned(), sig);
        self.secret_reveals.set(map);
        sig
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum PluginModalKey {
    DeviceAuth(String),
    PublishModal,
    CreateAi,
    InstallReview(u64),
    UpdateReview(String),
    Import,
    IdleReview,
    UninstallConfirm(String, String),
    WithdrawConfirm(String, String, String),
    ExternalLink(String),
    ScreenshotLightbox(Vec<(String, Option<String>)>, usize),
}

/// Live-snapshot Plugins workbench mounted inside Config Center.
#[allow(clippy::too_many_arguments)]
pub fn render_plugins_workbench_live(
    snap_sig: Signal<Arc<ManagementSnapshot>>,
    local: PluginsLocalState,
    root_width: Signal<f32>,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let b_body = bridge.clone();
    let main_surface = dynamic(move || {
        let snap = snap_sig.get();
        let width = root_width.get();
        let body = if snap.plugins.selected_detail_id.is_some() {
            detail::render_plugin_detail_workbench(&snap, local, theme, b_body.clone())
        } else {
            render_plugins_overview(&snap, local, width, locale, theme, b_body.clone())
        };

        let mut root = view()
            .relative()
            .size_full()
            .flex_col()
            .min_h(px(0.0))
            .child(body);

        // Floating live theme try-on strip when active.
        if let Some(preview) = snap.plugins.theme_preview.as_ref() {
            root = root.child(render_theme_preview_pill(
                &snap.plugins,
                preview,
                locale,
                theme,
                b_body.clone(),
            ));
        }

        root.into_element()
    });

    // Keep plugin modals outside `main_surface` and keyed ONLY on modal
    // identity so typing, toggling permissions, validation refreshes, and
    // background snapshot ticks never rebuild the Plugins workbench or remount
    // the open modal shell / focused inputs.
    let active_modal_key = computed(move || {
        let snap_modal = snap_sig.with(|snap| {
            if let Some(auth) = snap.plugins.device_auth.as_ref() {
                Some(PluginModalKey::DeviceAuth(auth.device_code_id.clone()))
            } else if snap.plugins.publish_modal.is_some() {
                Some(PluginModalKey::PublishModal)
            } else if snap.plugins.create_ai_modal_open {
                Some(PluginModalKey::CreateAi)
            } else if let Some(review) = snap.plugins.pending_install_review.as_ref() {
                Some(PluginModalKey::InstallReview(review.review_nonce))
            } else if let Some(candidate) = snap.plugins.pending_update_review.as_ref() {
                Some(PluginModalKey::UpdateReview(
                    candidate.plugin_id.as_str().to_owned(),
                ))
            } else if snap.plugins.import_modal_open {
                Some(PluginModalKey::Import)
            } else {
                None
            }
        });
        if snap_modal.is_some() {
            return snap_modal;
        }
        if local.idle_review_open.get() {
            Some(PluginModalKey::IdleReview)
        } else if let Some((plugin_id, display_name)) = local.uninstall_confirm.get() {
            Some(PluginModalKey::UninstallConfirm(plugin_id, display_name))
        } else if let Some((plugin_id, display_name, version)) = local.withdraw_confirm.get() {
            Some(PluginModalKey::WithdrawConfirm(
                plugin_id,
                display_name,
                version,
            ))
        } else if let Some(url) = local.external_link_confirm.get() {
            Some(PluginModalKey::ExternalLink(url))
        } else {
            local
                .screenshot_lightbox
                .get()
                .map(|(items, active_idx)| PluginModalKey::ScreenshotLightbox(items, active_idx))
        }
    });

    let b_modal = bridge;
    let modal_layer = dynamic(move || {
        let Some(key) = active_modal_key.get() else {
            return view().size(px(0.0)).into_element();
        };
        match key {
            PluginModalKey::DeviceAuth(_) => {
                publish::render_device_auth_modal(snap_sig, local, locale, theme, b_modal.clone())
            }
            PluginModalKey::PublishModal => publish::render_publish_confirmation_modal(
                snap_sig,
                local,
                locale,
                theme,
                b_modal.clone(),
            ),
            PluginModalKey::CreateAi => publish::render_create_with_ai_modal(
                snap_sig,
                local,
                locale,
                theme,
                b_modal.clone(),
            ),
            PluginModalKey::InstallReview(_) => {
                render_install_permission_modal(snap_sig, local, locale, theme, b_modal.clone())
            }
            PluginModalKey::UpdateReview(_) => {
                render_update_delta_modal(snap_sig, locale, theme, b_modal.clone())
            }
            PluginModalKey::Import => {
                render_import_modal(snap_sig, local, locale, theme, b_modal.clone())
            }
            PluginModalKey::IdleReview => {
                render_idle_review_modal(snap_sig, local, locale, theme, b_modal.clone())
            }
            PluginModalKey::UninstallConfirm(plugin_id, display_name) => {
                render_uninstall_confirm_modal(
                    plugin_id,
                    display_name,
                    local,
                    locale,
                    theme,
                    b_modal.clone(),
                )
            }
            PluginModalKey::WithdrawConfirm(plugin_id, display_name, version) => {
                render_withdraw_confirm_modal(
                    plugin_id,
                    display_name,
                    version,
                    local,
                    locale,
                    theme,
                    b_modal.clone(),
                )
            }
            PluginModalKey::ExternalLink(url) => {
                render_external_link_guard_modal(url, local, locale, theme, b_modal.clone())
            }
            PluginModalKey::ScreenshotLightbox(items, active_idx) => {
                render_screenshot_lightbox_modal(items, active_idx, local, locale, theme)
            }
        }
    });

    bind_card_grid_reveal_slot(
        view()
            .relative()
            .size_full()
            .child(main_surface)
            .child(modal_layer),
        0,
    )
    .into_element()
}

fn render_plugins_overview(
    snap: &ManagementSnapshot,
    local: PluginsLocalState,
    root_width: f32,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let plugins = &snap.plugins;
    let enabled_count = plugins
        .installed
        .iter()
        .filter(|p| p.lifecycle_state == PluginLifecycleState::Enabled)
        .count();
    let installed_count = plugins.installed.len();
    let published_count = plugins
        .published
        .as_ref()
        .map(|p| p.plugins.len() + p.drafts.len())
        .unwrap_or(0);

    let summary = Some(if installed_count > 0 {
        locale.tr_fmt(
            "{enabled} active of {total} installed · themes, native panels & connectors",
            "已启用 {enabled} / {total} 个 · 主题皮肤、原生面板与连接器扩展",
            "已啟用 {enabled} / {total} 個 · 主題外觀、原生面板與連接器擴充",
            &[
                ("enabled", enabled_count.to_string()),
                ("total", installed_count.to_string()),
            ],
        )
    } else {
        locale
            .tr(
                "Discover themes, native panels, connectors, and MCP/Skill bundles or create your own",
                "发现主题皮肤、原生面板、连接器与 MCP/Skill 能力包，或用 AI 自主创建",
                "探索主題外觀、原生面板、連接器與 MCP/Skill 能力包，或用 AI 自主建立",
            )
            .to_string()
    });

    let is_local = plugins.is_local_authority;
    let b_import = bridge.clone();
    let b_create = bridge.clone();
    let header = workbench_section_header(
        i18n::plugins_section_title(locale),
        summary,
        vec![
            view()
                .tooltip(tonal_tooltip(
                    if is_local {
                        locale.tr(
                            "Import local folder, .vbxpkg archive, or link",
                            "导入本地目录、.vbxpkg 压缩包或链接",
                            "匯入本機資料夾、.vbxpkg 壓縮檔或連結",
                        )
                    } else {
                        locale.tr(
                            "Upload a .vbxpkg archive or install from a public https:// URL",
                            "上传 .vbxpkg 压缩包，或通过公开 https:// 链接安装插件",
                            "上傳 .vbxpkg 壓縮檔，或透過公開 https:// 連結安裝外掛",
                        )
                    },
                    theme,
                ))
                .child(secondary_btn(
                    locale.tr("Import", "导入插件", "匯入外掛"),
                    Some(icons::import()),
                    false,
                    false,
                    30.0,
                    theme,
                    move || b_import.send(ManagementCommand::OpenPluginImportModal),
                ))
                .into_element(),
            view()
                .tooltip(tonal_tooltip(
                    if is_local {
                        locale.tr(
                            "Scaffold a new plugin locally with AI",
                            "用 AI 在本地生成新插件脚手架",
                            "用 AI 在本機建立新外掛範本",
                        )
                    } else {
                        locale.tr(
                            "Scaffold a new plugin on the remote runtime with AI",
                            "在远程运行时上用 AI 生成新插件脚手架",
                            "在遠端執行階段上用 AI 建立新外掛範本",
                        )
                    },
                    theme,
                ))
                .child(accent_cta_btn(
                    locale.tr("Create with AI", "用 AI 创建插件", "用 AI 建立外掛"),
                    Some(icons::sparkles()),
                    false,
                    30.0,
                    theme,
                    move || b_create.send(ManagementCommand::StartCreatePluginWithAi),
                ))
                .into_element(),
        ],
        theme,
    );

    let active_idx = match plugins.sub_view {
        PluginsSubView::Discover => 0,
        PluginsSubView::Installed => 1,
        PluginsSubView::Published => 2,
    };
    let b_seg = bridge.clone();
    let switcher = segmented_control(
        vec![
            SegmentItem::text(locale.tr("Discover", "发现市场", "探索市集")),
            SegmentItem::text(if installed_count > 0 {
                format!(
                    "{} ({installed_count})",
                    locale.tr("Installed", "已安装", "已安裝")
                )
            } else {
                locale.tr("Installed", "已安装", "已安裝").to_string()
            }),
            SegmentItem::text(if published_count > 0 {
                format!(
                    "{} ({published_count})",
                    locale.tr("Published", "我的发布", "我的發佈")
                )
            } else {
                locale.tr("Published", "我的发布", "我的發佈").to_string()
            }),
        ],
        active_idx,
        false,
        30.0,
        false,
        theme,
        move |idx| {
            let sub_view = match idx {
                0 => PluginsSubView::Discover,
                1 => PluginsSubView::Installed,
                _ => PluginsSubView::Published,
            };
            b_seg.send(ManagementCommand::SetPluginsSubView { sub_view });
        },
    );

    let stage_inner_w =
        (root_width.min(WORKBENCH_STAGE_MAX_WIDTH) - STAGE_HORIZONTAL_PADDING * 2.0).max(0.0);
    let columns = card_grid_columns(stage_inner_w);

    let mut stage_col = view()
        .w_full()
        .pt(px(22.0))
        .pb(px(56.0))
        .flex_col()
        .gap(px(16.0))
        .child(header);

    if plugins.safe_mode {
        let b_exit_safe = bridge.clone();
        let safe_msg = if plugins.auto_safe_mode {
            locale.tr(
                "Automatic Safe Mode is active after consecutive startup crashes. Third-party plugins and themes are paused so you can disable or uninstall suspect plugins before resuming.",
                "检测到连续启动异常，Vibex 已自动进入安全模式。第三方插件与主题已暂时停用，你可以在下方禁用或卸载可疑插件后再恢复加载。",
                "偵測到連續啟動異常，Vibex 已自動進入安全模式。第三方外掛與主題已暫時停用，你可以在下方停用或解除安裝可疑外掛後再恢復載入。",
            )
        } else {
            locale.tr(
                "Safe Mode is active (--safe-mode). Third-party plugins, themes, and native panel slots are paused for this session.",
                "安全模式已开启（--safe-mode）。本次会话暂不加载第三方插件、主题与原生面板槽位。",
                "安全模式已開啟（--safe-mode）。本次工作階段暫不載入第三方外掛、主題與原生面板槽位。",
            )
        };
        stage_col = stage_col.child(callout_banner(
            icons::shield_alert(),
            safe_msg,
            theme.warning,
            Some(secondary_btn(
                locale.tr(
                    "Exit Safe Mode & reload",
                    "退出安全模式并重载插件",
                    "退出安全模式並重載外掛",
                ),
                Some(icons::refresh()),
                plugins.busy_action.is_some(),
                false,
                26.0,
                theme,
                move || b_exit_safe.send(ManagementCommand::ExitPluginSafeMode),
            )),
            theme,
        ));
    }

    if let Some(busy_msg) = plugins.busy_message.as_deref() {
        stage_col = stage_col.child(render_busy_progress_banner(busy_msg, theme));
    }

    let sub_content = match plugins.sub_view {
        PluginsSubView::Discover => {
            render_discover_view(snap, local, switcher, columns, locale, theme, bridge)
        }
        PluginsSubView::Installed => {
            render_installed_view(snap, local, switcher, locale, theme, bridge)
        }
        PluginsSubView::Published => {
            render_published_view(snap, local, switcher, locale, theme, bridge)
        }
    };

    stage_col = stage_col.child(sub_content);

    let content = centered_stage(
        WORKBENCH_STAGE_MAX_WIDTH,
        STAGE_HORIZONTAL_PADDING,
        stage_col,
    );
    scroll()
        .flex_1()
        .w_full()
        .min_h(px(0.0))
        .child(content)
        .into_element()
}

// ---------------------------------------------------------------------------
// Sub-View 1: Discover (Zero-Server Signed Public Marketplace)
// ---------------------------------------------------------------------------

fn render_discover_view(
    snap: &ManagementSnapshot,
    local: PluginsLocalState,
    switcher: AnyElement,
    columns: usize,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let plugins = &snap.plugins;
    let cur_category = plugins.market_category;
    let cur_official = plugins.market_official_only;
    let cur_sort = plugins.market_sort;
    let cur_fav_only = local.market_favorites_only.get();
    let fav_count = plugins.favorite_plugin_ids.len();

    let fav_label = if fav_count > 0 {
        format!(
            "{} ({fav_count})",
            locale.tr("Favorites", "已收藏", "已收藏")
        )
    } else {
        locale.tr("Favorites", "已收藏", "已收藏").to_string()
    };
    let favorites_toggle = ghost_btn(
        fav_label,
        Some(if cur_fav_only {
            icons::star_filled()
        } else {
            icons::star()
        }),
        cur_fav_only,
        false,
        28.0,
        theme,
        move || {
            local.market_favorites_only.set(!cur_fav_only);
        },
    );

    let b_trust = bridge.clone();
    let trust_toggle = ghost_btn(
        locale.tr("Official & Verified", "官方与认证", "官方與認證"),
        Some(icons::shield_check()),
        cur_official,
        plugins.market_loading,
        28.0,
        theme,
        move || {
            b_trust.send(ManagementCommand::SearchPluginMarket {
                query: local.market_query.get_untracked(),
                category: cur_category,
                official_only: !cur_official,
                sort: cur_sort,
            });
        },
    );

    let b_sort = bridge.clone();
    let sort_label = match cur_sort {
        PluginMarketSort::Popular => locale.tr("Popular", "最热门", "最熱門"),
        PluginMarketSort::RecentlyUpdated => locale.tr("Recently updated", "最近更新", "最近更新"),
        PluginMarketSort::Newest => locale.tr("Newest", "最新发布", "最新發佈"),
    };
    let sort_btn = ghost_btn(
        sort_label,
        Some(icons::arrow_up_down()),
        false,
        plugins.market_loading,
        28.0,
        theme,
        move || {
            let next = match cur_sort {
                PluginMarketSort::Popular => PluginMarketSort::RecentlyUpdated,
                PluginMarketSort::RecentlyUpdated => PluginMarketSort::Newest,
                PluginMarketSort::Newest => PluginMarketSort::Popular,
            };
            b_sort.send(ManagementCommand::SearchPluginMarket {
                query: local.market_query.get_untracked(),
                category: cur_category,
                official_only: cur_official,
                sort: next,
            });
        },
    );

    let b_refresh = bridge.clone();
    let refresh_btn = loading_ghost_btn(
        locale.tr("Refresh", "刷新", "重新整理"),
        locale.tr("Refreshing...", "刷新中...", "重新整理中..."),
        Some(icons::refresh()),
        false,
        plugins.market_loading,
        plugins.market_loading,
        28.0,
        theme,
        move || {
            b_refresh.send(ManagementCommand::RefreshPluginMarket);
        },
    );

    let left_controls = view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(8.0))
        .child(switcher)
        .child(toolbar_divider(theme))
        .child(favorites_toggle)
        .child(trust_toggle)
        .child(sort_btn)
        .child(refresh_btn)
        .into_element();

    let b_search = bridge.clone();
    let b_submit = bridge.clone();
    let search_ctrl = view()
        .w(px(260.0))
        .child(search_bar_submit(
            local.market_query,
            locale.tr(
                "Search plugins, themes, and tools",
                "搜索插件、主题与工具",
                "搜尋外掛、主題與工具",
            ),
            false,
            30.0,
            theme,
            move |q| {
                local.market_query.set(q);
            },
            move |q| {
                b_submit.send(ManagementCommand::SearchPluginMarket {
                    query: q,
                    category: cur_category,
                    official_only: cur_official,
                    sort: cur_sort,
                });
            },
        ))
        .into_element();

    let dock = workbench_toolbar_dock(left_controls, search_ctrl);

    let categories = [
        ("all", PluginCategory::All),
        ("native_ui", PluginCategory::NativeUi),
        ("theme", PluginCategory::Theme),
        ("mcp_bundle", PluginCategory::McpBundle),
        ("bot_extension", PluginCategory::BotExtension),
        ("connector", PluginCategory::Connector),
        ("development", PluginCategory::Development),
        ("data", PluginCategory::Data),
        ("productivity", PluginCategory::Productivity),
        ("other", PluginCategory::Other),
    ];
    let active_cat_id = match cur_category.unwrap_or(PluginCategory::All) {
        PluginCategory::All => "all",
        PluginCategory::NativeUi => "native_ui",
        PluginCategory::Theme => "theme",
        PluginCategory::McpBundle => "mcp_bundle",
        PluginCategory::BotExtension => "bot_extension",
        PluginCategory::Connector => "connector",
        PluginCategory::Development => "development",
        PluginCategory::Data => "data",
        PluginCategory::Productivity => "productivity",
        PluginCategory::Other => "other",
    };
    let chips: Vec<FilterChipItem> = categories
        .iter()
        .map(|(id, cat)| FilterChipItem::new(*id, i18n::plugin_category_label(*cat, locale)))
        .collect();
    let category_bar = pill_filter_bar(chips, active_cat_id, theme, move |id| {
        let next_cat = match id.as_str() {
            "native_ui" => Some(PluginCategory::NativeUi),
            "theme" => Some(PluginCategory::Theme),
            "mcp_bundle" => Some(PluginCategory::McpBundle),
            "bot_extension" => Some(PluginCategory::BotExtension),
            "connector" => Some(PluginCategory::Connector),
            "development" => Some(PluginCategory::Development),
            "data" => Some(PluginCategory::Data),
            "productivity" => Some(PluginCategory::Productivity),
            "other" => Some(PluginCategory::Other),
            _ => None,
        };
        b_search.send(ManagementCommand::SearchPluginMarket {
            query: local.market_query.get_untracked(),
            category: next_cat,
            official_only: cur_official,
            sort: cur_sort,
        });
    });

    let mut body = view()
        .w_full()
        .flex_col()
        .gap(px(14.0))
        .child(dock)
        .child(category_bar);

    if let Some(err) = plugins.market_error.as_deref() {
        let b_retry = bridge.clone();
        body = body.child(callout_banner(
            icons::alert_triangle(),
            err,
            theme.warning,
            Some(loading_secondary_btn(
                locale.tr("Retry", "重试", "重試"),
                locale.tr("Retrying...", "重试中...", "重試中..."),
                Some(icons::refresh()),
                plugins.market_loading,
                plugins.market_loading,
                false,
                26.0,
                theme,
                move || {
                    b_retry.send(ManagementCommand::RefreshPluginMarket);
                },
            )),
            theme,
        ));
    } else if plugins.market_stale {
        let b_stale_refresh = bridge.clone();
        let over_48h = plugins.market_catalog_generated_at_ms.is_some_and(|ts| {
            vibex_core::unix_timestamp_ms().saturating_sub(ts)
                > vibex_core::PLUGIN_CATALOG_MAX_AGE_MS
        });
        let stale_message = if over_48h {
            locale.tr(
                "Showing cached signed catalog (last refresh was over 48 hours ago)",
                "当前显示本地缓存的签名目录（距上次刷新已超过 48 小时）",
                "目前顯示本機快取的簽章目錄（距上次重新整理已超過 48 小時）",
            )
        } else {
            locale.tr(
                "Showing locally cached signed catalog; newer plugins may be available",
                "当前显示本地缓存的签名目录，可能不是最新列表",
                "目前顯示本機快取的簽章目錄，可能不是最新清單",
            )
        };
        body = body.child(callout_banner(
            icons::info(),
            stale_message,
            theme.warning,
            Some(loading_secondary_btn(
                locale.tr("Refresh catalog", "刷新目录", "重新整理目錄"),
                locale.tr("Refreshing...", "刷新中...", "重新整理中..."),
                Some(icons::refresh()),
                plugins.market_loading,
                plugins.market_loading,
                false,
                26.0,
                theme,
                move || {
                    b_stale_refresh.send(ManagementCommand::RefreshPluginMarket);
                },
            )),
            theme,
        ));
    }

    if plugins.market_loading {
        let skeletons: Vec<AnyElement> = (0..6).map(|_| catalog_card_skeleton(theme)).collect();
        body = body.child(card_grid(skeletons, columns, 16.0));
        return body.into_element();
    }

    let visible_entries: Vec<&PluginMarketEntry> = if cur_fav_only {
        plugins
            .market_entries
            .iter()
            .filter(|entry| {
                plugins
                    .favorite_plugin_ids
                    .contains(entry.plugin_id.as_str())
            })
            .collect()
    } else {
        plugins.market_entries.iter().collect()
    };

    if visible_entries.is_empty() {
        if cur_fav_only {
            let has_any_favorites = !plugins.favorite_plugin_ids.is_empty();
            body = body.child(reveal_block(
                empty_state(
                    icons::star(),
                    if has_any_favorites {
                        locale.tr(
                            "No favorited plugins match your filter",
                            "当前筛选条件下暂无已收藏插件",
                            "目前篩選條件下暫無已收藏外掛",
                        )
                    } else {
                        locale.tr(
                            "No favorite plugins yet",
                            "暂无收藏的插件",
                            "暫無收藏的外掛",
                        )
                    },
                    Some(
                        if has_any_favorites {
                            locale.tr(
                                "Switch category or clear search to view your other saved plugins.",
                                "可切换分类或清空搜索词，查看其余已收藏插件。",
                                "可切換分類或清除搜尋詞，檢視其餘已收藏外掛。",
                            )
                        } else {
                            locale.tr(
                                "Click the star on any plugin card or detail page to save it here.",
                                "点击插件卡片或详情页上的星标，即可将常用插件收藏到这里。",
                                "點擊外掛卡片或詳情頁上的星標，即可將常用外掛收藏到這裡。",
                            )
                        }
                        .to_string(),
                    ),
                    Some(secondary_btn(
                        locale.tr("Browse all plugins", "浏览全部插件", "瀏覽全部外掛"),
                        None,
                        false,
                        false,
                        30.0,
                        theme,
                        move || local.market_favorites_only.set(false),
                    )),
                    theme,
                ),
                2,
            ));
            return body.into_element();
        }
        let b_import_empty = bridge.clone();
        body = body.child(reveal_block(
            empty_state(
                icons::extension_puzzle(),
                locale.tr(
                    "No plugins match your filter",
                    "暂无匹配的公开插件",
                    "暫無符合條件的公開外掛",
                ),
                Some(
                    if plugins.is_local_authority {
                        locale.tr(
                            "Adjust filters or import a local folder / .vbxpkg archive directly.",
                            "可调整筛选条件，或直接导入本地插件目录 / .vbxpkg 安装包。",
                            "可調整篩選條件，或直接匯入本機外掛資料夾 / .vbxpkg 安裝包。",
                        )
                    } else {
                        locale.tr(
                            "Adjust filters, upload a local .vbxpkg archive, or install from a public https:// release link.",
                            "可调整筛选条件、上传本地 .vbxpkg 压缩包，或通过公开 https:// 发布链接安装。",
                            "可調整篩選條件、上傳本機 .vbxpkg 壓縮檔，或透過公開 https:// 發佈連結安裝。",
                        )
                    }
                    .to_string(),
                ),
                Some(secondary_btn(
                    locale.tr("Import plugin", "导入插件", "匯入外掛"),
                    Some(icons::import()),
                    false,
                    false,
                    30.0,
                    theme,
                    move || b_import_empty.send(ManagementCommand::OpenPluginImportModal),
                )),
                theme,
            ),
            2,
        ));
        return body.into_element();
    }

    let cards: Vec<AnyElement> = visible_entries
        .into_iter()
        .map(|entry| render_discover_card(snap, entry, locale, theme, bridge.clone()))
        .collect();
    body = body.child(card_grid(cards, columns, 16.0));

    if plugins.market_has_more {
        let b_more = bridge;
        body = body.child(
            view()
                .w_full()
                .pt(px(8.0))
                .flex_row()
                .justify_center()
                .child(loading_secondary_btn(
                    locale.tr("Load more", "加载更多", "載入更多"),
                    locale.tr("Loading...", "加载中...", "載入中..."),
                    None,
                    plugins.market_loading_more,
                    plugins.market_loading_more,
                    false,
                    30.0,
                    theme,
                    move || b_more.send(ManagementCommand::LoadMorePluginMarket),
                )),
        );
    }

    body.into_element()
}

pub(super) fn localized_plugin_text<'a>(
    default_text: &'a str,
    locales: &'a std::collections::BTreeMap<String, String>,
    locale: NshLocale,
) -> &'a str {
    let tag = locale.bcp47();
    let short = tag.split('-').next().unwrap_or(tag);
    let extra: &[&str] = match locale {
        NshLocale::ZhCn => &["zh-Hans"],
        NshLocale::ZhTw => &["zh-Hant", "zh-CN"],
        _ => &[],
    };
    for key in std::iter::once(&tag)
        .chain(extra.iter())
        .chain(std::iter::once(&short))
    {
        if let Some(text) = locales.get(*key).map(String::as_str)
            && !text.trim().is_empty()
        {
            return text;
        }
    }
    default_text
}

pub(super) fn localized_plugin_description<'a>(
    default_desc: &'a str,
    locales: &'a std::collections::BTreeMap<String, String>,
    locale: NshLocale,
) -> &'a str {
    localized_plugin_text(default_desc, locales, locale)
}

/// Resolves the best plugin icon data URI for the active light/dark mode
/// (`plugin:<id>:dark` / `plugin:<id>:light` with fallback to `plugin:<id>`).
pub(super) fn resolve_plugin_icon_uri<'a>(
    snap: &'a ManagementSnapshot,
    plugin_id: &str,
) -> Option<&'a str> {
    let base = format!("plugin:{plugin_id}");
    let primary = if snap.dark_mode {
        format!("{base}:dark")
    } else {
        format!("{base}:light")
    };
    let secondary = if snap.dark_mode {
        format!("{base}:light")
    } else {
        format!("{base}:dark")
    };
    snap.market_icons
        .get(&primary)
        .or_else(|| snap.market_icons.get(&base))
        .or_else(|| snap.market_icons.get(&secondary))
        .map(String::as_str)
}

fn render_discover_card(
    snap: &ManagementSnapshot,
    entry: &PluginMarketEntry,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let plugin_id_str = entry.plugin_id.as_str().to_string();
    let installed_rec = snap
        .plugins
        .installed
        .iter()
        .find(|p| p.plugin_id == entry.plugin_id);
    let pending_update = snap
        .plugins
        .update_candidates
        .iter()
        .find(|u| u.plugin_id == entry.plugin_id);

    let icon_uri = resolve_plugin_icon_uri(snap, entry.plugin_id.as_str());
    let fallback_icon = if entry.has_themes {
        icons::palette()
    } else if entry.category == PluginCategory::BotExtension {
        icons::bot()
    } else if entry.category == PluginCategory::Connector {
        icons::plug()
    } else {
        icons::extension_puzzle()
    };
    let icon_tile = resource_mark_slot(icon_uri, fallback_icon, 38.0, theme).into_element();

    let trust_color = match entry.trust_tier {
        PluginTrustTier::Official => theme.info,
        PluginTrustTier::Verified => theme.success,
        PluginTrustTier::Community => theme.fg_muted,
        PluginTrustTier::LocalDev => theme.warning,
    };
    let title_badge = Some(
        status_badge(
            i18n::plugin_trust_label(entry.trust_tier, locale),
            trust_color,
        )
        .into_element(),
    );

    let mut chips: Vec<&'static str> = Vec::new();
    if entry.category == PluginCategory::BotExtension {
        chips.push(locale.tr("Bot Extension", "Bot 扩展", "Bot 擴充"));
    } else if entry.category == PluginCategory::Connector {
        chips.push(locale.tr("Connector", "连接器", "連接器"));
    }
    if entry.has_native_ui {
        chips.push(locale.tr("Panel", "原生面板", "原生面板"));
    }
    if entry.has_themes {
        chips.push(locale.tr("Theme", "主题", "主題"));
    }
    if entry.has_mcp_servers {
        chips.push("MCP");
    }

    let mut body_col = view()
        .w_full()
        .flex_col()
        .gap(px(8.0))
        .child(card_summary_text(
            localized_plugin_description(&entry.description, &entry.description_locales, locale),
            false,
            theme,
        ));
    if !chips.is_empty() {
        let mut chip_row = view().flex_row().flex_wrap().gap(px(5.0));
        for chip in chips {
            chip_row = chip_row.child(muted_pill(chip, false, theme));
        }
        body_col = body_col.child(chip_row);
    }
    if entry.has_themes
        && let Some(swatch_bar) = entry
            .theme_swatch
            .as_ref()
            .and_then(|s| render_theme_palette_swatch(s, theme))
    {
        body_col = body_col.child(swatch_bar);
    }

    let footer_label = format!(
        "@{} · v{} · ↓ {}",
        entry.publisher,
        entry.latest_version,
        format_compact_number(entry.downloads),
    );
    let footer_meta = card_footer_meta_text(footer_label, false, None, theme);

    let is_fav = snap.plugins.favorite_plugin_ids.contains(&plugin_id_str);
    let id_fav = plugin_id_str.clone();
    let b_fav = bridge.clone();
    let fav_btn = Some(
        view()
            .tooltip(tonal_tooltip(
                if is_fav {
                    locale.tr("Remove from favorites", "取消收藏", "取消收藏")
                } else {
                    locale.tr("Favorite", "收藏", "收藏")
                },
                theme,
            ))
            .child(icon_btn(
                if is_fav {
                    icons::star_filled()
                } else {
                    icons::star()
                },
                24.0,
                12.5,
                if is_fav {
                    theme.warning
                } else {
                    with_alpha(theme.fg_muted, 0.70)
                },
                false,
                theme,
                move || {
                    b_fav.send(ManagementCommand::TogglePluginFavorite {
                        plugin_id: id_fav.clone(),
                    });
                },
            ))
            .into_element(),
    );

    let id_open = plugin_id_str.clone();
    let b_open = bridge.clone();
    let id_action = plugin_id_str.clone();
    let b_action = bridge.clone();

    let any_busy = snap.plugins.busy_action.is_some();
    let this_inspecting = is_plugin_action_busy(&snap.plugins, &plugin_id_str, "inspect");
    let this_installing = is_plugin_action_busy(&snap.plugins, &plugin_id_str, "install")
        || is_plugin_action_busy(&snap.plugins, &plugin_id_str, "install_apply");
    let this_updating = is_plugin_action_busy(&snap.plugins, &plugin_id_str, "update");
    let this_trying = is_plugin_action_busy(&snap.plugins, &plugin_id_str, "try");

    let primary_action = if pending_update.is_some() {
        loading_accent_cta_btn(
            locale.tr("Update", "更新", "更新"),
            locale.tr("Updating...", "更新中...", "更新中..."),
            None,
            this_updating,
            any_busy,
            26.0,
            theme,
            move || {
                b_action.send(ManagementCommand::OpenPluginUpdateReview {
                    plugin_id: id_action.clone(),
                })
            },
        )
    } else if installed_rec.is_some() {
        quiet_installed_indicator(
            locale.tr("Installed", "已安装", "已安裝"),
            theme,
            move || {
                b_action.send(ManagementCommand::OpenPluginDetail {
                    plugin_id: id_action.clone(),
                    from_market: false,
                })
            },
        )
    } else {
        let install_loading = this_inspecting || this_installing;
        let install_loading_label = if this_inspecting {
            locale.tr("Checking...", "检查中...", "檢查中...")
        } else {
            locale.tr("Installing...", "安装中...", "安裝中...")
        };
        loading_outline_action_btn(
            locale.tr("Install", "安装", "安裝"),
            install_loading_label,
            None,
            install_loading,
            any_busy,
            26.0,
            theme,
            move || {
                b_action.send(ManagementCommand::RequestPluginInstall {
                    plugin_id: Some(id_action.clone()),
                    version: None,
                    source_uri: None,
                    apply_theme: false,
                })
            },
        )
    };

    let trailing_action = if entry.has_themes && installed_rec.is_none() {
        let id_try = plugin_id_str;
        let slug_try = entry.slug.clone();
        let b_try = bridge;
        view()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(loading_ghost_btn(
                locale.tr("Try theme", "试穿主题", "試套主題"),
                locale.tr("Loading...", "加载中...", "載入中..."),
                None,
                this_trying,
                this_trying,
                any_busy,
                26.0,
                theme,
                move || {
                    b_try.send(ManagementCommand::TryPluginTheme {
                        plugin_id: id_try.clone(),
                        theme_slug: slug_try.clone(),
                    })
                },
            ))
            .child(primary_action)
            .into_element()
    } else {
        primary_action
    };

    let display_name = localized_plugin_text(&entry.name, &entry.name_locales, locale).to_owned();
    catalog_card_frame(
        icon_tile,
        display_name,
        title_badge,
        None,
        fav_btn,
        body_col.into_element(),
        footer_meta,
        trailing_action,
        theme,
        move || {
            b_open.send(ManagementCommand::OpenPluginDetail {
                plugin_id: id_open.clone(),
                from_market: true,
            })
        },
    )
}

// ---------------------------------------------------------------------------
// Sub-View 2: Installed (Two-Tier Grouping, Idle Cleanup & Advisory Banner)
// ---------------------------------------------------------------------------

fn render_installed_view(
    snap: &ManagementSnapshot,
    local: PluginsLocalState,
    switcher: AnyElement,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let plugins = &snap.plugins;
    let query = local.installed_search.get();
    let source_filter = local.installed_source_filter.get();
    let fav_only = local.installed_favorites_only.get();
    let installed_fav_count = plugins
        .installed
        .iter()
        .filter(|p| plugins.favorite_plugin_ids.contains(p.plugin_id.as_str()))
        .count();

    let fav_label = if installed_fav_count > 0 {
        format!(
            "{} ({installed_fav_count})",
            locale.tr("Favorites", "已收藏", "已收藏")
        )
    } else {
        locale.tr("Favorites", "已收藏", "已收藏").to_string()
    };
    let favorites_toggle = ghost_btn(
        fav_label,
        Some(if fav_only {
            icons::star_filled()
        } else {
            icons::star()
        }),
        fav_only,
        false,
        28.0,
        theme,
        move || {
            local.installed_favorites_only.set(!fav_only);
        },
    );

    let b_check = bridge.clone();
    let update_count = plugins.update_candidates.len();
    let any_busy = plugins.busy_action.is_some();
    let checking_updates = plugins.busy_action.as_deref() == Some("updates");
    let update_btn = if update_count > 0 {
        let first_id = plugins.update_candidates[0].plugin_id.as_str().to_string();
        accent_cta_btn(
            locale.tr_fmt(
                "Review & update ({n})",
                "查看更新 ({n})",
                "檢視更新 ({n})",
                &[("n", update_count.to_string())],
            ),
            Some(icons::refresh()),
            any_busy,
            28.0,
            theme,
            move || {
                b_check.send(ManagementCommand::OpenPluginUpdateReview {
                    plugin_id: first_id.clone(),
                })
            },
        )
    } else {
        loading_secondary_btn(
            locale.tr("Check updates", "检查更新", "檢查更新"),
            locale.tr("Checking...", "检查中...", "檢查中..."),
            Some(icons::refresh()),
            checking_updates,
            any_busy,
            false,
            28.0,
            theme,
            move || b_check.send(ManagementCommand::CheckPluginUpdates),
        )
    };

    let b_refresh_installed = bridge.clone();
    let refresh_installed_btn = loading_ghost_btn(
        locale.tr("Refresh", "刷新", "重新整理"),
        locale.tr("Refreshing...", "刷新中...", "重新整理中..."),
        Some(icons::refresh()),
        false,
        plugins.loading,
        plugins.loading || any_busy,
        28.0,
        theme,
        move || b_refresh_installed.send(ManagementCommand::RefreshPluginsInstalled),
    );

    let left_controls = view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(8.0))
        .child(switcher)
        .child(toolbar_divider(theme))
        .child(favorites_toggle)
        .child(update_btn)
        .child(refresh_installed_btn)
        .into_element();

    let search_ctrl = view()
        .w(px(240.0))
        .child(search_bar(
            local.installed_search,
            locale.tr(
                "Filter installed plugins",
                "筛选已安装插件",
                "篩選已安裝外掛",
            ),
            false,
            30.0,
            theme,
            move |q| local.installed_search.set(q),
        ))
        .into_element();

    let source_chips = pill_filter_bar(
        vec![
            FilterChipItem::new("all", locale.tr("All", "全部", "全部")),
            FilterChipItem::new("marketplace", locale.tr("Marketplace", "市场", "市集")),
            FilterChipItem::new("local", locale.tr("Local dev", "本地开发", "本機開發")),
            FilterChipItem::new("ai", locale.tr("Created with AI", "AI 创建", "AI 建立")),
        ],
        source_filter.id(),
        theme,
        move |id| {
            local
                .installed_source_filter
                .set(InstalledSourceFilter::from_id(&id))
        },
    );

    let mut body = view()
        .w_full()
        .flex_col()
        .gap(px(14.0))
        .child(workbench_toolbar_dock(left_controls, search_ctrl))
        .child(source_chips);

    // Security advisory danger banners for any quarantined plugin.
    for blocked in plugins
        .installed
        .iter()
        .filter(|p| p.lifecycle_state == PluginLifecycleState::DisabledByAdvisory)
    {
        let adv = plugins
            .advisories
            .iter()
            .find(|a| a.plugin_id == blocked.plugin_id);
        let msg = if let Some(adv) = adv {
            format!(
                "{} v{} — {} ({}): {}",
                blocked.display_name,
                blocked.installed_version,
                locale.tr("Blocked for safety", "已因安全通告停用", "已因安全通告停用"),
                adv.advisory_id,
                adv.reason
            )
        } else {
            format!(
                "{} v{} — {}",
                blocked.display_name,
                blocked.installed_version,
                blocked.last_error_message.as_deref().unwrap_or_else(|| {
                    locale.tr("Blocked for safety", "已因安全通告停用", "已因安全通告停用")
                })
            )
        };
        let pid_del = blocked.plugin_id.as_str().to_string();
        let name_del = blocked.display_name.clone();
        let adv_url = adv.and_then(|a| a.reference_url.clone());
        let mut actions = view().flex_row().items_center().gap(px(6.0));
        if let Some(url) = adv_url {
            actions = actions.child(ghost_btn(
                locale.tr("View advisory", "查看通告", "檢視通告"),
                Some(icons::external_link()),
                false,
                false,
                26.0,
                theme,
                move || local.external_link_confirm.set(Some(url.clone())),
            ));
        }
        let uninstalling = is_plugin_action_busy(plugins, &pid_del, "uninstall");
        actions = actions.child(loading_danger_btn(
            locale.tr("Uninstall plugin", "卸载插件", "解除安裝外掛"),
            locale.tr("Uninstalling...", "卸载中...", "解除安裝中..."),
            Some(icons::trash()),
            false,
            uninstalling,
            any_busy,
            26.0,
            theme,
            move || {
                local
                    .uninstall_confirm
                    .set(Some((pid_del.clone(), name_del.clone())))
            },
        ));
        body = body.child(callout_banner(
            icons::shield_alert(),
            msg,
            theme.danger,
            Some(actions.into_element()),
            theme,
        ));
    }

    // Version incompatibility banners surfaced by startup compatibility reconciliation (P0-3).
    let incompatible_plugins: Vec<_> = plugins
        .installed
        .iter()
        .filter(|p| p.lifecycle_state == PluginLifecycleState::Incompatible)
        .collect();
    if !incompatible_plugins.is_empty() {
        let names = incompatible_plugins
            .iter()
            .map(|p| format!("{} v{}", p.display_name, p.installed_version))
            .collect::<Vec<_>>()
            .join(", ");
        let detail_hint = incompatible_plugins
            .first()
            .and_then(|p| p.last_error_message.as_deref())
            .unwrap_or_default();
        let msg = if detail_hint.is_empty() {
            format!(
                "{}: {names}",
                locale.tr(
                    "Paused due to host version incompatibility (settings preserved)",
                    "因与当前 Vibex / nsh 版本不兼容已暂停（配置与密钥已保留）",
                    "因與目前 Vibex / nsh 版本不相容已暫停（設定與金鑰已保留）",
                )
            )
        } else {
            format!(
                "{}: {names} — {detail_hint}",
                locale.tr(
                    "Paused due to host version incompatibility (settings preserved)",
                    "因与当前 Vibex / nsh 版本不兼容已暂停（配置与密钥已保留）",
                    "因與目前 Vibex / nsh 版本不相容已暫停（設定與金鑰已保留）",
                )
            )
        };
        let b_check = bridge.clone();
        let check_action = loading_secondary_btn(
            locale.tr("Check compatible updates", "检查适配更新", "檢查適配更新"),
            locale.tr("Checking...", "检查中...", "檢查中..."),
            Some(icons::refresh()),
            checking_updates,
            any_busy,
            false,
            26.0,
            theme,
            move || b_check.send(ManagementCommand::CheckPluginUpdates),
        );
        body = body.child(callout_banner(
            icons::alert_triangle(),
            msg,
            theme.warning,
            Some(check_action.into_element()),
            theme,
        ));
    }

    // Conditional 30-day idle cleanup banner.
    if !plugins.idle_plugin_ids.is_empty() {
        let idle_count = plugins.idle_plugin_ids.len();
        let default_ids: BTreeSet<String> = plugins
            .idle_plugin_ids
            .iter()
            .map(|id| id.as_str().to_string())
            .collect();
        body = body.child(callout_banner(
            icons::info(),
            locale.tr_fmt(
                "{n} installed plugins have not been used in 30 days",
                "{n} 个已安装插件已超过 30 天未使用",
                "{n} 個已安裝外掛已超過 30 天未使用",
                &[("n", idle_count.to_string())],
            ),
            theme.info,
            Some(secondary_btn(
                locale.tr("Review unused", "清理闲置插件", "清理閒置外掛"),
                None,
                false,
                false,
                26.0,
                theme,
                move || {
                    local.idle_selected_ids.set(default_ids.clone());
                    local.idle_review_open.set(true);
                },
            )),
            theme,
        ));
    }

    if plugins.loading && plugins.installed.is_empty() {
        let skel_rows: Vec<AnyElement> = (0..3)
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
                            .child(skeleton_bar(Some(180.0), 14.0, theme))
                            .child(skeleton_bar(Some(320.0), 11.0, theme)),
                    )
                    .child(skeleton_bar(Some(88.0), 24.0, theme))
                    .into_element()
            })
            .collect();
        body = body.child(section_card(None, None, None, skel_rows, theme));
        return body.into_element();
    }

    // Filter installed list.
    let q_lower = query.trim().to_ascii_lowercase();
    let filtered: Vec<&InstalledPlugin> = plugins
        .installed
        .iter()
        .filter(|p| {
            source_filter.matches(p.source_kind)
                && (!fav_only || plugins.favorite_plugin_ids.contains(p.plugin_id.as_str()))
                && (q_lower.is_empty()
                    || p.display_name.to_ascii_lowercase().contains(&q_lower)
                    || p.slug.to_ascii_lowercase().contains(&q_lower)
                    || p.plugin_id.as_str().to_ascii_lowercase().contains(&q_lower)
                    || p.manifest
                        .description
                        .to_ascii_lowercase()
                        .contains(&q_lower))
        })
        .collect();

    if filtered.is_empty() {
        if fav_only {
            body = body.child(empty_state(
                icons::star(),
                if installed_fav_count > 0 {
                    locale.tr(
                        "No favorited installed plugins match your filter",
                        "当前筛选条件下暂无已收藏的已安装插件",
                        "目前篩選條件下暫無已收藏的已安裝外掛",
                    )
                } else {
                    locale.tr(
                        "No favorited installed plugins yet",
                        "暂无已收藏的已安装插件",
                        "暫無已收藏的已安裝外掛",
                    )
                },
                Some(
                    if installed_fav_count > 0 {
                        locale.tr(
                            "Switch source filter or clear search to view your other favorited plugins.",
                            "可切换来源筛选或清空搜索词，查看其余已收藏插件。",
                            "可切換來源篩選或清除搜尋詞，檢視其餘已收藏外掛。",
                        )
                    } else {
                        locale.tr(
                            "Click the star on any installed plugin row or detail page to save it here.",
                            "点击已安装插件右侧或详情页上的星标，即可将其加入收藏。",
                            "點擊已安裝外掛右側或詳情頁上的星標，即可將其加入收藏。",
                        )
                    }
                    .to_string(),
                ),
                Some(secondary_btn(
                    locale.tr("Show all installed", "显示全部已安装", "顯示全部已安裝"),
                    None,
                    false,
                    false,
                    30.0,
                    theme,
                    move || local.installed_favorites_only.set(false),
                )),
                theme,
            ));
            return body.into_element();
        }
        let b_disc = bridge;
        body = body.child(empty_state(
            icons::extension_puzzle(),
            if plugins.installed.is_empty() {
                locale.tr(
                    "No plugins installed yet",
                    "尚未安装任何插件",
                    "尚未安裝任何外掛",
                )
            } else {
                locale.tr(
                    "No matching installed plugins",
                    "没有匹配的已安装插件",
                    "沒有符合的已安裝外掛",
                )
            },
            Some(
                locale
                    .tr(
                        "Browse the Discover tab or import a local plugin folder to get started.",
                        "可前往“发现市场”浏览安装，或点击右上角“导入插件”加载本地目录。",
                        "可前往「探索市集」瀏覽安裝，或點擊右上角「匯入外掛」載入本機資料夾。",
                    )
                    .to_string(),
            ),
            Some(secondary_btn(
                locale.tr("Browse Discover", "前往发现市场", "前往探索市集"),
                None,
                false,
                false,
                30.0,
                theme,
                move || {
                    b_disc.send(ManagementCommand::SetPluginsSubView {
                        sub_view: PluginsSubView::Discover,
                    })
                },
            )),
            theme,
        ));
        return body.into_element();
    }

    let (active_group, turned_off_group) = group_installed_plugins(&filtered);

    if !active_group.is_empty() {
        let rows: Vec<AnyElement> = active_group
            .iter()
            .map(|plugin| render_installed_row(snap, plugin, locale, theme, bridge.clone()))
            .collect();
        body = body.child(section_card(None, None, None, rows, theme));
    }

    if !turned_off_group.is_empty() {
        let expanded = local.turned_off_expanded.get();
        let off_count = turned_off_group.len();
        let toggle_header = button()
            .on_press(move || local.turned_off_expanded.set(!expanded))
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .py(px(4.0))
            .child(
                svg(if expanded {
                    icons::chevron_down()
                } else {
                    icons::chevron_right()
                })
                .size(px(14.0))
                .text_color(theme.fg_muted),
            )
            .child(
                text(locale.tr_fmt(
                    "Turned off ({n})",
                    "已关闭 ({n})",
                    "已關閉 ({n})",
                    &[("n", off_count.to_string())],
                ))
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_muted),
            );
        body = body.child(toggle_header);
        if expanded {
            let rows: Vec<AnyElement> = turned_off_group
                .iter()
                .map(|plugin| render_installed_row(snap, plugin, locale, theme, bridge.clone()))
                .collect();
            body = body.child(section_card(None, None, None, rows, theme));
        }
    }

    body.into_element()
}

fn render_installed_row(
    snap: &ManagementSnapshot,
    plugin: &InstalledPlugin,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let pid = plugin.plugin_id.as_str().to_string();
    let is_enabled = plugin.lifecycle_state == PluginLifecycleState::Enabled;
    let is_blocked = plugin.lifecycle_state == PluginLifecycleState::DisabledByAdvisory;
    let update = snap
        .plugins
        .update_candidates
        .iter()
        .find(|u| u.plugin_id == plugin.plugin_id);

    let icon_uri = resolve_plugin_icon_uri(snap, plugin.plugin_id.as_str());
    let fallback_icon = match plugin.category {
        PluginCategory::Theme => icons::palette(),
        PluginCategory::Connector => icons::plug(),
        _ => icons::extension_puzzle(),
    };

    let mut badges = view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .child(muted_pill(
            format!("v{}", plugin.installed_version),
            true,
            theme,
        ))
        .child(muted_pill(
            i18n::plugin_source_label(plugin.source_kind, locale),
            false,
            theme,
        ));
    if !plugin.manifest.contributes.cloud_assistants.is_empty() {
        badges = badges.child(status_pill(
            locale.tr("Cloud Assistant", "云端助手连接器", "雲端助手連接器"),
            theme.info,
            false,
            theme,
        ));
    }
    if plugin.pinned_version.is_some() {
        badges = badges.child(status_pill(
            locale.tr("Pinned", "已锁定版本", "已鎖定版本"),
            theme.info,
            false,
            theme,
        ));
    }
    if is_blocked {
        badges = badges.child(status_pill(
            i18n::plugin_lifecycle_label(plugin.lifecycle_state, locale),
            theme.danger,
            true,
            theme,
        ));
    } else if let Some(cand) = update {
        badges = badges.child(status_pill(
            locale.tr_fmt(
                "Update to v{v}",
                "可更新至 v{v}",
                "可更新至 v{v}",
                &[("v", cand.target_version.clone())],
            ),
            theme.warning,
            true,
            theme,
        ));
    }

    let has_tools = !plugin.manifest.contributes.mcp_servers.is_empty()
        || !plugin.manifest.contributes.agent_tools.is_empty();

    let any_busy = snap.plugins.busy_action.is_some();
    let tools_busy = is_plugin_action_busy(&snap.plugins, &pid, "tools_exposed");
    let toggle_busy = is_plugin_action_busy(&snap.plugins, &pid, "toggle");

    let mut trailing = view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .flex_shrink_0();
    if has_tools && !is_blocked {
        let pid_tools = pid.clone();
        let next_expose = !plugin.expose_tools_to_agents;
        let b_tools = bridge.clone();
        trailing = trailing.child(loading_ghost_btn(
            if plugin.expose_tools_to_agents {
                locale.tr("Tools for Agents", "对 Agent 开放工具", "對 Agent 開放工具")
            } else {
                locale.tr("Tools hidden", "已对 Agent 隐藏", "已對 Agent 隱藏")
            },
            locale.tr("Saving...", "保存中...", "儲存中..."),
            Some(if plugin.expose_tools_to_agents {
                icons::eye()
            } else {
                icons::eye_off()
            }),
            plugin.expose_tools_to_agents,
            tools_busy,
            any_busy,
            26.0,
            theme,
            move || {
                b_tools.send(ManagementCommand::SetPluginToolsExposed {
                    plugin_id: pid_tools.clone(),
                    expose: next_expose,
                })
            },
        ));
    }

    let is_fav = snap.plugins.favorite_plugin_ids.contains(&pid);
    let pid_fav = pid.clone();
    let b_fav = bridge.clone();
    trailing = trailing.child(
        view()
            .tooltip(tonal_tooltip(
                if is_fav {
                    locale.tr("Remove from favorites", "取消收藏", "取消收藏")
                } else {
                    locale.tr("Favorite", "收藏", "收藏")
                },
                theme,
            ))
            .child(icon_btn(
                if is_fav {
                    icons::star_filled()
                } else {
                    icons::star()
                },
                26.0,
                13.0,
                if is_fav {
                    theme.warning
                } else {
                    with_alpha(theme.fg_muted, 0.70)
                },
                false,
                theme,
                move || {
                    b_fav.send(ManagementCommand::TogglePluginFavorite {
                        plugin_id: pid_fav.clone(),
                    });
                },
            )),
    );

    let pid_detail = pid.clone();
    let b_detail = bridge.clone();
    trailing = trailing.child(secondary_btn(
        locale.tr("Details", "详情配置", "詳情設定"),
        None,
        false,
        false,
        26.0,
        theme,
        move || {
            b_detail.send(ManagementCommand::OpenPluginDetail {
                plugin_id: pid_detail.clone(),
                from_market: false,
            })
        },
    ));

    let pid_toggle = pid.clone();
    let b_toggle = bridge.clone();
    if toggle_busy {
        trailing = trailing.child(
            view()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .child(spinning_refresh_svg(12.5, theme.primary))
                .child(
                    text(if is_enabled {
                        locale.tr("Disabling...", "停用中...", "停用中...")
                    } else {
                        locale.tr("Enabling...", "启用中...", "啟用中...")
                    })
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
                ),
        );
    }
    trailing = trailing.child(toggle_switch(
        is_enabled,
        is_blocked || any_busy,
        theme,
        move || {
            b_toggle.send(ManagementCommand::SetPluginEnabled {
                plugin_id: pid_toggle.clone(),
                enabled: !is_enabled,
            })
        },
    ));

    let pid_click = pid;
    let b_click = bridge;
    view()
        .w_full()
        .px(px(14.0))
        .py(px(12.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            button()
                .on_press(move || {
                    b_click.send(ManagementCommand::OpenPluginDetail {
                        plugin_id: pid_click.clone(),
                        from_market: false,
                    })
                })
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .child(resource_mark_slot(icon_uri, fallback_icon, 36.0, theme))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            view()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    text(
                                        localized_plugin_text(
                                            &plugin.display_name,
                                            &plugin.manifest.name_locales,
                                            locale,
                                        )
                                        .to_owned(),
                                    )
                                    .text_size(px(13.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.fg)
                                    .truncate(),
                                )
                                .child(badges),
                        )
                        .child(
                            text(
                                localized_plugin_description(
                                    &plugin.manifest.description,
                                    &plugin.manifest.description_locales,
                                    locale,
                                )
                                .to_owned(),
                            )
                            .text_size(px(12.0))
                            .text_color(theme.fg_muted)
                            .truncate(),
                        ),
                ),
        )
        .child(trailing)
        .into_element()
}

// ---------------------------------------------------------------------------
// Sub-View 3: Published (Zero-Server Creator Console & Draft Recovery)
// ---------------------------------------------------------------------------

fn render_published_view(
    snap: &ManagementSnapshot,
    local: PluginsLocalState,
    switcher: AnyElement,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    publish::render_published_workbench(snap, local, switcher, locale, theme, bridge)
}

// ---------------------------------------------------------------------------
// Shared Busy Helpers & Floating Live Theme Preview Pill
// ---------------------------------------------------------------------------

pub(super) fn is_plugin_action_busy(
    plugins: &crate::bridge::PluginsSlice,
    plugin_id: &str,
    action: &str,
) -> bool {
    plugins.busy_action.as_deref() == Some(action)
        && plugins
            .busy_plugin_id
            .as_deref()
            .is_some_and(|id| id == plugin_id)
}

pub(super) fn spinning_refresh_svg(size_px: f32, color: Hsla) -> AnyElement {
    let mut glyph = svg(icons::refresh())
        .size(px(size_px))
        .flex_shrink_0()
        .text_color(color);
    if !reduce_motion() {
        glyph = glyph.animation(KeyframeAnimation::new(Keyframes::Spin).duration(1000.0));
    }
    glyph.into_element()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn loading_accent_cta_btn(
    label: impl Into<String>,
    loading_label: impl Into<String>,
    icon: Option<ImageSrc>,
    loading: bool,
    disabled: bool,
    height_px: f32,
    theme: NshTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    if !loading {
        return accent_cta_btn(label, icon, disabled, height_px, theme, on_press);
    }
    let fg = theme.accent_cta_fg();
    button()
        .disabled(true)
        .on_press(|| {})
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .h(px(height_px))
        .px(px(14.0))
        .rounded(px(8.0))
        .flex_shrink_0()
        .bg(theme.accent_cta_bg())
        .border_1()
        .border_color(theme.accent_cta_border())
        .opacity(0.78)
        .child(spinning_refresh_svg(14.0, fg))
        .child(
            text(loading_label.into())
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(fg)
                .truncate(),
        )
        .into_element()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn loading_secondary_btn(
    label: impl Into<String>,
    loading_label: impl Into<String>,
    icon: Option<ImageSrc>,
    loading: bool,
    disabled: bool,
    elevated: bool,
    height_px: f32,
    theme: NshTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    if !loading {
        return secondary_btn(label, icon, disabled, elevated, height_px, theme, on_press);
    }
    let base_bg = if elevated {
        theme.tile_surface
    } else {
        theme.card_surface
    };
    button()
        .disabled(true)
        .on_press(|| {})
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .h(px(height_px))
        .px(px(10.0))
        .rounded(px(8.0))
        .flex_shrink_0()
        .bg(base_bg)
        .border_1()
        .border_color(theme.control_border)
        .opacity(0.78)
        .child(spinning_refresh_svg(14.0, theme.fg_secondary))
        .child(
            text(loading_label.into())
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg)
                .truncate(),
        )
        .into_element()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn loading_ghost_btn(
    label: impl Into<String>,
    loading_label: impl Into<String>,
    icon: Option<ImageSrc>,
    active: bool,
    loading: bool,
    disabled: bool,
    height_px: f32,
    theme: NshTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    if !loading {
        return ghost_btn(label, icon, active, disabled, height_px, theme, on_press);
    }
    let bg = if active {
        theme.surface_active
    } else {
        rgba(0x00000000).into()
    };
    let fg = if active { theme.fg } else { theme.fg_secondary };
    button()
        .disabled(true)
        .on_press(|| {})
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .h(px(height_px))
        .px(px(8.0))
        .rounded(px(7.0))
        .flex_shrink_0()
        .bg(bg)
        .opacity(0.78)
        .child(spinning_refresh_svg(14.0, fg))
        .child(
            text(loading_label.into())
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(fg)
                .truncate(),
        )
        .into_element()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn loading_danger_btn(
    label: impl Into<String>,
    loading_label: impl Into<String>,
    icon: Option<ImageSrc>,
    solid: bool,
    loading: bool,
    disabled: bool,
    height_px: f32,
    theme: NshTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    if !loading {
        return danger_btn(label, icon, solid, disabled, height_px, theme, on_press);
    }
    let (bg, fg) = if solid {
        (theme.danger, contrast_fg(theme.danger))
    } else {
        (
            with_alpha(theme.danger, if theme.dark { 0.16 } else { 0.11 }),
            theme.danger,
        )
    };
    button()
        .disabled(true)
        .on_press(|| {})
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .h(px(height_px))
        .px(px(10.0))
        .rounded(px(8.0))
        .flex_shrink_0()
        .bg(bg)
        .opacity(0.78)
        .child(spinning_refresh_svg(14.0, fg))
        .child(
            text(loading_label.into())
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(fg)
                .truncate(),
        )
        .into_element()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn loading_outline_action_btn(
    label: impl Into<String>,
    loading_label: impl Into<String>,
    icon: Option<ImageSrc>,
    loading: bool,
    disabled: bool,
    height_px: f32,
    theme: NshTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    if !loading {
        return outline_action_btn(label, icon, disabled, height_px, theme, on_press);
    }
    button()
        .disabled(true)
        .on_press(|| {})
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .h(px(height_px))
        .px(px(10.0))
        .rounded(px(7.0))
        .flex_shrink_0()
        .bg(theme.tile_surface)
        .border_1()
        .border_color(theme.control_border)
        .opacity(0.78)
        .child(spinning_refresh_svg(12.5, theme.fg_secondary))
        .child(
            text(loading_label.into())
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg)
                .truncate(),
        )
        .into_element()
}

pub(super) fn render_busy_progress_banner(message: &str, theme: NshTheme) -> AnyElement {
    view()
        .w_full()
        .px(px(12.0))
        .py(px(9.0))
        .rounded(px(9.0))
        .bg(theme.tinted_surface(theme.primary))
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .child(spinning_refresh_svg(14.0, theme.primary))
        .child(
            text(message.to_owned())
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg)
                .truncate(),
        )
        .into_element()
}

fn render_theme_preview_pill(
    plugins: &crate::bridge::PluginsSlice,
    preview: &crate::bridge::PluginThemePreviewBannerView,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let b_revert = bridge.clone();
    let b_primary = bridge;
    let pid = preview.plugin_id.clone();
    let any_busy = plugins.busy_action.is_some();
    let inspecting = is_plugin_action_busy(plugins, &preview.plugin_id, "inspect");
    let installing = is_plugin_action_busy(plugins, &preview.plugin_id, "install_apply")
        || is_plugin_action_busy(plugins, &preview.plugin_id, "install");
    let action_loading = inspecting || installing;

    let mut actions = view().flex_row().items_center().gap(px(8.0));
    if !preview.installed {
        actions = actions.child(loading_accent_cta_btn(
            locale.tr("Install & apply", "安装并应用", "安裝並套用"),
            if inspecting {
                locale.tr("Checking...", "检查中...", "檢查中...")
            } else {
                locale.tr(
                    "Installing & applying...",
                    "安装并应用中...",
                    "安裝並套用中...",
                )
            },
            None,
            action_loading,
            any_busy,
            26.0,
            theme,
            move || {
                b_primary.send(ManagementCommand::RequestPluginInstall {
                    plugin_id: Some(pid.clone()),
                    version: None,
                    source_uri: None,
                    apply_theme: true,
                })
            },
        ));
    } else {
        actions = actions.child(accent_cta_btn(
            locale.tr("Apply theme", "应用此主题", "套用此主題"),
            Some(icons::check()),
            any_busy,
            26.0,
            theme,
            move || {
                b_primary.send(ManagementCommand::ApplyPluginTheme {
                    plugin_id: pid.clone(),
                })
            },
        ));
    }
    actions = actions.child(secondary_btn(
        locale.tr("Revert", "恢复原主题", "還原主題"),
        Some(icons::rotate_ccw()),
        any_busy,
        true,
        26.0,
        theme,
        move || b_revert.send(ManagementCommand::RevertPluginThemePreview),
    ));

    let leading_icon = if action_loading {
        spinning_refresh_svg(15.0, theme.primary)
    } else {
        svg(icons::palette())
            .size(px(15.0))
            .text_color(theme.primary)
            .into_element()
    };

    view()
        .absolute()
        .bottom(px(16.0))
        .left(px(0.0))
        .right(px(0.0))
        .pointer_events(PointerEvents::BoxNone)
        .flex_row()
        .justify_center()
        .child(
            view()
                .pointer_events(PointerEvents::Auto)
                .px(px(14.0))
                .py(px(8.0))
                .rounded_full()
                .bg(theme.surface_card)
                .border_1()
                .border_color(theme.card_border)
                .shadow_md()
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .child(leading_icon)
                .child(
                    text(if inspecting {
                        locale.tr_fmt(
                            "Checking \"{name}\"...",
                            "正在检查“{name}”...",
                            "正在檢查「{name}」...",
                            &[("name", preview.theme_name.clone())],
                        )
                    } else if installing {
                        locale.tr_fmt(
                            "Installing \"{name}\"...",
                            "正在安装并应用“{name}”...",
                            "正在安裝並套用「{name}」...",
                            &[("name", preview.theme_name.clone())],
                        )
                    } else {
                        locale.tr_fmt(
                            "Previewing \"{name}\"",
                            "正在试穿主题“{name}”",
                            "正在試套主題「{name}」",
                            &[("name", preview.theme_name.clone())],
                        )
                    })
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg),
                )
                .child(actions),
        )
        .into_element()
}

fn render_import_modal(
    snap_sig: Signal<Arc<ManagementSnapshot>>,
    local: PluginsLocalState,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let is_local = snap_sig.with_untracked(|s| s.plugins.is_local_authority);
    let b_close = bridge.clone();
    let b_folder = bridge.clone();
    let b_archive = bridge.clone();
    let b_footer = bridge;

    let picker_row = dynamic(move || {
        let busy = snap_sig.with(|s| s.plugins.busy_action.is_some());
        let b_folder = b_folder.clone();
        let b_archive = b_archive.clone();
        let mut row = view().flex_row().items_center().gap(px(8.0));
        if is_local {
            row = row.child(secondary_btn(
                locale.tr("Load local folder", "选择本地目录", "選擇本機資料夾"),
                Some(icons::folder()),
                busy,
                true,
                28.0,
                theme,
                move || b_folder.send(ManagementCommand::PickLocalPluginFolder),
            ));
        }
        row = row.child(secondary_btn(
            locale.tr(
                "Select .vbxpkg archive",
                "选择 .vbxpkg 压缩包",
                "選擇 .vbxpkg 壓縮檔",
            ),
            Some(icons::archive()),
            busy,
            true,
            28.0,
            theme,
            move || b_archive.send(ManagementCommand::PickLocalPluginArchive),
        ));
        row.into_element()
    });

    let status_slot = dynamic(move || {
        let (busy_action, busy_msg, err) = snap_sig.with(|s| {
            (
                s.plugins.busy_action.clone(),
                s.plugins.busy_message.clone(),
                s.plugins.error.clone(),
            )
        });
        let import_busy = matches!(
            busy_action.as_deref(),
            Some("check" | "inspect" | "install" | "install_apply" | "attach")
        );
        if import_busy {
            let msg = busy_msg.unwrap_or_else(|| {
                if busy_action.as_deref() == Some("check") {
                    locale
                        .tr(
                            "Validating plugin package...",
                            "正在校验插件包...",
                            "正在驗證外掛包...",
                        )
                        .to_owned()
                } else {
                    locale
                        .tr("Installing plugin...", "正在安装插件...", "正在安裝外掛...")
                        .to_owned()
                }
            });
            return render_busy_progress_banner(&msg, theme);
        }
        if let Some(err) = err {
            return callout_banner(icons::alert_triangle(), err, theme.danger, None, theme);
        }
        view().size(px(0.0)).into_element()
    });

    let report_slot = dynamic(move || {
        let report = snap_sig.with(|s| s.plugins.import_report.clone());
        let Some(report) = report else {
            return view().size(px(0.0)).into_element();
        };
        let mut rep_col = view().w_full().flex_col().gap(px(6.0)).child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(status_pill(
                    if report.valid {
                        locale.tr("Validation passed", "校验通过", "驗證通過")
                    } else {
                        locale.tr("Validation failed", "校验未通过", "驗證未通過")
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
        for finding in report.findings.iter().take(6) {
            let color = match finding.severity {
                PluginCheckSeverity::Error => theme.danger,
                PluginCheckSeverity::Warning => theme.warning,
            };
            let prefix = finding
                .path
                .as_deref()
                .map(|p| format!("[{p}] "))
                .unwrap_or_default();
            rep_col = rep_col.child(
                text(format!("{prefix}{}", finding.message))
                    .text_size(px(11.5))
                    .text_color(color),
            );
        }
        tonal_tile(theme).p(px(12.0)).child(rep_col).into_element()
    });

    let body = view()
        .w_full()
        .flex_col()
        .gap(px(12.0))
        .child(
            text(if is_local {
                locale.tr(
                    "Load a local plugin directory, a .vbxpkg package archive, or a public https:// release URL.",
                    "加载本地插件目录、.vbxpkg 压缩包，或粘贴公开 https:// 发布链接。",
                    "載入本機外掛資料夾、.vbxpkg 壓縮檔，或貼上公開 https:// 發佈連結。",
                )
            } else {
                locale.tr(
                    "Connected to a remote runtime. Select a local .vbxpkg archive to upload, or paste a public https:// release URL to install on the host.",
                    "当前连接的是远程运行时：可选择本机 .vbxpkg 压缩包上传安装，或粘贴公开 https:// 发布链接（不支持直接挂载宿主机本地目录）。",
                    "目前連線的是遠端執行階段：可選擇本機 .vbxpkg 壓縮檔上傳安裝，或貼上公開 https:// 發佈連結（不支援直接掛載主機本機資料夾）。",
                )
            })
            .text_size(px(12.5))
            .text_color(theme.fg_secondary),
        )
        .child(picker_row)
        .child(text_field(
            local.import_path_input,
            if is_local {
                locale.tr(
                    "/path/to/plugin-dir or https://.../plugin-1.0.0.vbxpkg",
                    "/本地/插件路径 或 https://.../plugin-1.0.0.vbxpkg",
                    "/本機/外掛路徑 或 https://.../plugin-1.0.0.vbxpkg",
                )
            } else {
                locale.tr(
                    "/path/to/plugin.vbxpkg or https://.../plugin-1.0.0.vbxpkg",
                    "/本机/plugin.vbxpkg 或 https://.../plugin-1.0.0.vbxpkg",
                    "/本機/plugin.vbxpkg 或 https://.../plugin-1.0.0.vbxpkg",
                )
            },
            true,
            false,
            true,
            None,
            theme,
            move |val| local.import_path_input.set(val),
        ))
        .child(status_slot)
        .child(report_slot);

    let footer = dynamic(move || {
        let busy_action = snap_sig.with(|s| s.plugins.busy_action.clone());
        let any_busy = busy_action.is_some();
        let checking = busy_action.as_deref() == Some("check");
        let inspecting = busy_action.as_deref() == Some("inspect");
        let installing = matches!(
            busy_action.as_deref(),
            Some("install" | "install_apply" | "attach")
        );
        let path_trimmed = local.import_path_input.get().trim().to_string();
        let lower_path = path_trimmed.to_ascii_lowercase();
        let looks_like_upload_archive = !path_trimmed.is_empty()
            && !lower_path.starts_with("http://")
            && !lower_path.starts_with("https://")
            && !lower_path.starts_with("file://")
            && (lower_path.ends_with(".vbxpkg")
                || lower_path.ends_with(".vbx")
                || lower_path.ends_with(".zip")
                || lower_path.ends_with(".tar.gz")
                || lower_path.ends_with(".tgz"));
        let can_submit = if is_local {
            !path_trimmed.is_empty()
        } else {
            vibex_core::is_valid_plugin_public_https_url(&path_trimmed) || looks_like_upload_archive
        };
        let b_check = b_footer.clone();
        let b_cancel = b_footer.clone();
        let b_install = b_footer.clone();

        let footer_leading = if is_local {
            loading_secondary_btn(
                locale.tr("Validate package", "运行校验", "執行驗證"),
                locale.tr("Validating...", "校验中...", "驗證中..."),
                Some(icons::shield_check()),
                checking,
                !can_submit || any_busy,
                true,
                30.0,
                theme,
                move || {
                    let dir = local.import_path_input.get_untracked().trim().to_string();
                    if !dir.is_empty() {
                        b_check.send(ManagementCommand::CheckLocalPlugin { directory: dir });
                    }
                },
            )
        } else {
            view().into_element()
        };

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
            .justify_between()
            .gap(px(8.0))
            .child(footer_leading)
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(ghost_btn(
                        locale.tr("Cancel", "取消", "取消"),
                        None,
                        false,
                        false,
                        30.0,
                        theme,
                        move || b_cancel.send(ManagementCommand::ClosePluginImportModal),
                    ))
                    .child(loading_accent_cta_btn(
                        locale.tr("Install plugin", "安装插件", "安裝外掛"),
                        if inspecting {
                            locale.tr("Checking...", "检查中...", "檢查中...")
                        } else {
                            locale.tr("Installing...", "安装中...", "安裝中...")
                        },
                        None,
                        inspecting || installing,
                        !can_submit || any_busy,
                        30.0,
                        theme,
                        move || {
                            let source = local.import_path_input.get_untracked().trim().to_string();
                            if !source.is_empty() {
                                b_install.send(ManagementCommand::RequestPluginInstall {
                                    plugin_id: None,
                                    version: None,
                                    source_uri: Some(source),
                                    apply_theme: false,
                                });
                            }
                        },
                    )),
            )
            .into_element()
    })
    .into_element();

    modal_dialog_custom(
        text(locale.tr("Import plugin", "导入插件", "匯入外掛"))
            .text_size(px(15.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.fg)
            .into_element(),
        520.0,
        body.into_element(),
        Some(footer),
        theme,
        move || b_close.send(ManagementCommand::ClosePluginImportModal),
    )
}

fn render_install_permission_modal(
    snap_sig: Signal<Arc<ManagementSnapshot>>,
    local: PluginsLocalState,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let Some(review) = snap_sig.with_untracked(|s| s.plugins.pending_install_review.clone()) else {
        return view().size(px(0.0)).into_element();
    };
    let plan = review.plan;
    let manifest = plan.manifest;
    let has_advisories = !plan.advisories.is_empty();
    let requested_permissions = plan.requested_permissions;

    let trust_color = match plan.trust_tier {
        PluginTrustTier::Official => theme.info,
        PluginTrustTier::Verified => theme.success,
        PluginTrustTier::Community => theme.fg_muted,
        PluginTrustTier::LocalDev => theme.warning,
    };

    let mut body = view().w_full().flex_col().gap(px(12.0)).child(
        view()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .child(
                text(format!(
                    "{} v{}",
                    localized_plugin_text(&manifest.name, &manifest.name_locales, locale),
                    manifest.version
                ))
                .text_size(px(13.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg),
            )
            .child(status_badge(
                i18n::plugin_trust_label(plan.trust_tier, locale),
                trust_color,
            ))
            .child(muted_pill(format!("@{}", manifest.publisher), false, theme)),
    );

    if has_advisories {
        for adv in &plan.advisories {
            body = body.child(callout_banner(
                icons::shield_alert(),
                format!("{}: {}", adv.advisory_id, adv.reason),
                theme.danger,
                None,
                theme,
            ));
        }
    } else if !plan.compatible {
        body = body.child(callout_banner(
            icons::alert_triangle(),
            locale.tr_fmt(
                "Requires Vibex >= {v}",
                "需要 Vibex >= {v} 才能安装",
                "需要 Vibex >= {v} 才能安裝",
                &[("v", manifest.min_vibex_version.clone())],
            ),
            theme.warning,
            None,
            theme,
        ));
    } else {
        body = body.child(
            text(locale.tr(
                "Review the capabilities requested by this plugin before installing. Unchecked permissions stay denied closed.",
                "安装前请确认该插件申请的权限，取消勾选的权限将保持拒绝状态。",
                "安裝前請確認該外掛申請的權限，取消勾選的權限將保持拒絕狀態。",
            ))
            .text_size(px(12.0))
            .text_color(theme.fg_secondary),
        );
    }

    let perms_slot = dynamic(move || {
        let selected = local.install_approved_perms.get();
        let mut read_rows: Vec<AnyElement> = Vec::new();
        let mut modify_rows: Vec<AnyElement> = Vec::new();
        let mut operate_rows: Vec<AnyElement> = Vec::new();

        for perm in &requested_permissions {
            let checked = selected.contains(perm);
            let perm_key = perm.clone();
            let row = view()
                .w_full()
                .px(px(10.0))
                .py(px(7.0))
                .rounded(px(8.0))
                .bg(theme.tile_surface)
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(perm.clone())
                        .text_size(px(12.0))
                        .font_family(SharedString::from("monospace"))
                        .text_color(theme.fg)
                        .truncate(),
                )
                .child(toggle_switch(checked, has_advisories, theme, move || {
                    let mut next = local.install_approved_perms.get_untracked();
                    if next.contains(&perm_key) {
                        next.remove(&perm_key);
                    } else {
                        next.insert(perm_key.clone());
                    }
                    local.install_approved_perms.set(next);
                }))
                .into_element();
            match classify_plugin_permission_tier(perm) {
                PluginPermissionRiskTier::Read => read_rows.push(row),
                PluginPermissionRiskTier::Modify => modify_rows.push(row),
                PluginPermissionRiskTier::Operate => operate_rows.push(row),
            }
        }

        let push_group =
            |mut parent: View, title: &'static str, title_color: Hsla, rows: Vec<AnyElement>| {
                if rows.is_empty() {
                    return parent;
                }
                let mut group = view().w_full().flex_col().gap(px(6.0)).child(
                    text(title)
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(title_color),
                );
                for row in rows {
                    group = group.child(row);
                }
                parent = parent.child(group);
                parent
            };

        let mut wrap = view().w_full().flex_col().gap(px(12.0));
        wrap = push_group(
            wrap,
            locale.tr("Read", "只读权限", "唯讀權限"),
            theme.fg_muted,
            read_rows,
        );
        wrap = push_group(
            wrap,
            locale.tr("Modify", "可修改权限", "可修改權限"),
            theme.warning,
            modify_rows,
        );
        wrap = push_group(
            wrap,
            locale.tr("Operate & network", "可操作与网络权限", "可操作與網路權限"),
            theme.danger,
            operate_rows,
        );
        wrap.into_element()
    });
    body = body.child(perms_slot);

    let b_close = bridge.clone();
    let b_footer = bridge;
    let plugin_id = review.plugin_id.clone();
    let version = review.version.clone();
    let source_uri = review.source_uri.clone();
    let apply_theme = review.apply_theme;
    let blocked = has_advisories || !plan.compatible;

    let footer = dynamic(move || {
        let busy_action = snap_sig.with(|s| s.plugins.busy_action.clone());
        let any_busy = busy_action.is_some();
        let installing = matches!(busy_action.as_deref(), Some("install" | "install_apply"));
        let b_cancel = b_footer.clone();
        let b_confirm = b_footer.clone();
        let plugin_id = plugin_id.clone();
        let version = version.clone();
        let source_uri = source_uri.clone();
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
                any_busy,
                30.0,
                theme,
                move || b_cancel.send(ManagementCommand::ClosePluginInstallReview),
            ))
            .child(loading_accent_cta_btn(
                if apply_theme {
                    locale.tr("Approve & apply", "同意并安装应用", "同意並安裝套用")
                } else {
                    locale.tr("Approve & install", "同意并安装", "同意並安裝")
                },
                locale.tr("Installing...", "安装中...", "安裝中..."),
                Some(icons::shield_check()),
                installing,
                blocked || any_busy,
                30.0,
                theme,
                move || {
                    let approved: Vec<String> = local
                        .install_approved_perms
                        .get_untracked()
                        .into_iter()
                        .collect();
                    b_confirm.send(ManagementCommand::InstallPlugin {
                        plugin_id: plugin_id.clone(),
                        version: version.clone(),
                        source_uri: source_uri.clone(),
                        approved_permissions: approved,
                        apply_theme,
                    });
                },
            ))
            .into_element()
    })
    .into_element();

    modal_dialog_custom(
        text(locale.tr(
            "Review plugin permissions",
            "安装前权限确认",
            "安裝前權限確認",
        ))
        .text_size(px(15.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.fg)
        .into_element(),
        520.0,
        body.into_element(),
        Some(footer),
        theme,
        move || b_close.send(ManagementCommand::ClosePluginInstallReview),
    )
}

fn render_update_delta_modal(
    snap_sig: Signal<Arc<ManagementSnapshot>>,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let Some(candidate) = snap_sig.with_untracked(|s| s.plugins.pending_update_review.clone())
    else {
        return view().size(px(0.0)).into_element();
    };
    let delta = &candidate.delta;
    let b_close = bridge.clone();
    let b_footer = bridge;
    let pid = candidate.plugin_id.as_str().to_string();
    let target_ver = candidate.target_version.clone();

    let mut body = view().w_full().flex_col().gap(px(12.0)).child(
        text(format!(
            "{}: v{} → v{}",
            candidate.plugin_id, candidate.current_version, candidate.target_version
        ))
        .text_size(px(13.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.fg),
    );

    if delta.has_escalated_permissions {
        body = body.child(callout_banner(
            icons::shield_alert(),
            locale.tr(
                "This update adds new permissions or Agent tools and paused auto-update for your review.",
                "本次更新新增了权限或 Agent 工具，已暂停自动更新等待你的确认。",
                "本次更新新增了權限或 Agent 工具，已暫停自動更新等待你的確認。",
            ),
            theme.warning,
            None,
            theme,
        ));
    }

    let mut added_items: Vec<String> = Vec::new();
    for p in &delta.added_permissions {
        added_items.push(locale.tr_fmt(
            "+ permission: {name}",
            "+ 权限：{name}",
            "+ 權限：{name}",
            &[("name", p.clone())],
        ));
    }
    for m in &delta.added_mcp_servers {
        added_items.push(locale.tr_fmt(
            "+ MCP: {name}",
            "+ MCP：{name}",
            "+ MCP：{name}",
            &[("name", m.clone())],
        ));
    }
    for t in &delta.added_agent_tools {
        added_items.push(locale.tr_fmt(
            "+ tool: {name}",
            "+ 工具：{name}",
            "+ 工具：{name}",
            &[("name", t.clone())],
        ));
    }
    for th in &delta.added_themes {
        added_items.push(locale.tr_fmt(
            "+ theme: {name}",
            "+ 主题：{name}",
            "+ 主題：{name}",
            &[("name", th.clone())],
        ));
    }
    let mut removed_items: Vec<String> = Vec::new();
    for p in &delta.removed_permissions {
        removed_items.push(locale.tr_fmt(
            "- permission: {name}",
            "- 权限：{name}",
            "- 權限：{name}",
            &[("name", p.clone())],
        ));
    }
    for m in &delta.removed_mcp_servers {
        removed_items.push(locale.tr_fmt(
            "- MCP: {name}",
            "- MCP：{name}",
            "- MCP：{name}",
            &[("name", m.clone())],
        ));
    }

    if !added_items.is_empty() {
        let mut col = view().w_full().flex_col().gap(px(4.0)).child(
            text(locale.tr("Added", "新增能力", "新增能力"))
                .text_size(px(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.warning),
        );
        for item in added_items {
            col = col.child(
                text(item)
                    .text_size(px(12.0))
                    .font_family(SharedString::from("monospace"))
                    .text_color(theme.fg),
            );
        }
        body = body.child(tonal_tile(theme).p(px(12.0)).child(col));
    }

    if !removed_items.is_empty() {
        let mut col = view().w_full().flex_col().gap(px(4.0)).child(
            text(locale.tr("Removed", "移除能力", "移除能力"))
                .text_size(px(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg_muted),
        );
        for item in removed_items {
            col = col.child(
                text(item)
                    .text_size(px(12.0))
                    .font_family(SharedString::from("monospace"))
                    .text_color(theme.fg_secondary),
            );
        }
        body = body.child(tonal_tile(theme).p(px(12.0)).child(col));
    }

    let update_status_slot = dynamic(move || {
        let (busy_action, busy_msg, err) = snap_sig.with(|s| {
            (
                s.plugins.busy_action.clone(),
                s.plugins.busy_message.clone(),
                s.plugins.error.clone(),
            )
        });
        if busy_action.as_deref() == Some("update") {
            let msg = busy_msg.unwrap_or_else(|| {
                locale
                    .tr(
                        "Downloading & updating plugin...",
                        "正在下载并更新插件...",
                        "正在下載並更新外掛...",
                    )
                    .to_owned()
            });
            return render_busy_progress_banner(&msg, theme);
        }
        if let Some(err) = err {
            return callout_banner(icons::alert_triangle(), err, theme.danger, None, theme);
        }
        view().size(px(0.0)).into_element()
    });
    body = body.child(update_status_slot);

    let footer = dynamic(move || {
        let (any_busy, updating) = snap_sig.with(|s| {
            (
                s.plugins.busy_action.is_some(),
                s.plugins.busy_action.as_deref() == Some("update"),
            )
        });
        let b_cancel = b_footer.clone();
        let b_apply = b_footer.clone();
        let pid = pid.clone();
        let target_ver = target_ver.clone();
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
                updating,
                30.0,
                theme,
                move || b_cancel.send(ManagementCommand::ClosePluginUpdateReview),
            ))
            .child(loading_accent_cta_btn(
                locale.tr("Approve & update", "确认并更新", "確認並更新"),
                locale.tr("Updating...", "更新中...", "更新中..."),
                Some(icons::check()),
                updating,
                any_busy,
                30.0,
                theme,
                move || {
                    b_apply.send(ManagementCommand::ApplyPluginUpdate {
                        plugin_id: pid.clone(),
                        target_version: Some(target_ver.clone()),
                        approved_new_permissions: true,
                    })
                },
            ))
            .into_element()
    })
    .into_element();

    modal_dialog_custom(
        text(locale.tr("Review plugin update", "审核插件更新", "審核外掛更新"))
            .text_size(px(15.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.fg)
            .into_element(),
        500.0,
        body.into_element(),
        Some(footer),
        theme,
        move || b_close.send(ManagementCommand::ClosePluginUpdateReview),
    )
}

fn render_idle_review_modal(
    snap_sig: Signal<Arc<ManagementSnapshot>>,
    local: PluginsLocalState,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let rows = dynamic(move || {
        let selected = local.idle_selected_ids.get();
        let idle_plugins: Vec<InstalledPlugin> = snap_sig.with(|snap| {
            snap.plugins
                .installed
                .iter()
                .filter(|p| snap.plugins.idle_plugin_ids.contains(&p.plugin_id))
                .cloned()
                .collect()
        });

        let mut rows = view().w_full().flex_col().gap(px(6.0));
        for plugin in &idle_plugins {
            let pid = plugin.plugin_id.as_str().to_string();
            let checked = selected.contains(&pid);
            let pid_toggle = pid.clone();
            rows = rows.child(
                view()
                    .w_full()
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(8.0))
                    .bg(theme.tile_surface)
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        text(format!(
                            "{} (v{})",
                            plugin.display_name, plugin.installed_version
                        ))
                        .text_size(px(12.5))
                        .text_color(theme.fg),
                    )
                    .child(toggle_switch(checked, false, theme, move || {
                        let mut next = local.idle_selected_ids.get_untracked();
                        if next.contains(&pid_toggle) {
                            next.remove(&pid_toggle);
                        } else {
                            next.insert(pid_toggle.clone());
                        }
                        local.idle_selected_ids.set(next);
                    })),
            );
        }
        rows.into_element()
    });

    let b_footer = bridge;
    let footer = dynamic(move || {
        let any_busy = snap_sig.with(|s| s.plugins.busy_action.is_some());
        let selected = local.idle_selected_ids.get();
        let selected_vec: Vec<String> = selected.iter().cloned().collect();
        let has_sel = !selected_vec.is_empty();
        let disabled = !has_sel || any_busy;
        let ids_keep = selected_vec.clone();
        let ids_disable = selected_vec.clone();
        let ids_uninstall = selected_vec;
        let b_keep = b_footer.clone();
        let b_disable = b_footer.clone();
        let b_uninstall = b_footer.clone();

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
            .justify_between()
            .gap(px(8.0))
            .child(secondary_btn(
                locale.tr("Keep forever", "永久保留", "永久保留"),
                None,
                disabled,
                true,
                28.0,
                theme,
                move || {
                    b_keep.send(ManagementCommand::MarkPluginsKept {
                        plugin_ids: ids_keep.clone(),
                    });
                    local.idle_review_open.set(false);
                },
            ))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(secondary_btn(
                        locale.tr("Disable selected", "停用所选", "停用所選"),
                        None,
                        disabled,
                        true,
                        28.0,
                        theme,
                        move || {
                            b_disable.send(ManagementCommand::BatchDisablePlugins {
                                plugin_ids: ids_disable.clone(),
                            });
                            local.idle_review_open.set(false);
                        },
                    ))
                    .child(danger_btn(
                        locale.tr("Uninstall selected", "卸载所选", "解除安裝所選"),
                        Some(icons::trash()),
                        true,
                        disabled,
                        28.0,
                        theme,
                        move || {
                            b_uninstall.send(ManagementCommand::BatchUninstallPlugins {
                                plugin_ids: ids_uninstall.clone(),
                            });
                            local.idle_review_open.set(false);
                        },
                    )),
            )
            .into_element()
    })
    .into_element();

    modal_dialog_custom(
        text(locale.tr(
            "Unused plugins (30+ days)",
            "30 天未使用插件清理",
            "30 天未使用外掛清理",
        ))
        .text_size(px(15.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.fg)
        .into_element(),
        480.0,
        rows.into_element(),
        Some(footer),
        theme,
        move || local.idle_review_open.set(false),
    )
}

fn render_uninstall_confirm_modal(
    plugin_id: String,
    display_name: String,
    local: PluginsLocalState,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let body = text(locale.tr_fmt(
        "Uninstall \"{name}\"? Projected MCP servers, Skills, Prompts, and theme registrations from this plugin will be removed.",
        "确定卸载“{name}”？该插件提供的主题、MCP 服务、Skill 与 Prompt 投射将一并移除。",
        "確定解除安裝「{name}」？該外掛提供的主題、MCP 服務、Skill 與 Prompt 投射將一併移除。",
        &[("name", display_name)],
    ))
    .text_size(px(13.0))
    .text_color(theme.fg_secondary)
    .into_element();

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
            move || local.uninstall_confirm.set(None),
        ))
        .child(danger_btn(
            locale.tr("Uninstall plugin", "卸载插件", "解除安裝外掛"),
            Some(icons::trash()),
            true,
            false,
            30.0,
            theme,
            move || {
                bridge.send(ManagementCommand::UninstallPlugin {
                    plugin_id: plugin_id.clone(),
                    purge_settings: true,
                });
                local.uninstall_confirm.set(None);
            },
        ))
        .into_element();

    modal_dialog_custom(
        text(locale.tr("Uninstall plugin", "卸载插件", "解除安裝外掛"))
            .text_size(px(15.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.fg)
            .into_element(),
        440.0,
        body,
        Some(footer),
        theme,
        move || local.uninstall_confirm.set(None),
    )
}

fn render_withdraw_confirm_modal(
    plugin_id: String,
    display_name: String,
    version: String,
    local: PluginsLocalState,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let body = text(locale.tr_fmt(
        "Withdraw \"{name}\" v{version}? This marks the GitHub release as withdrawn so new installations and auto-updates skip it.",
        "确定撤回“{name}” v{version}？该版本将被标记为已撤回，新安装与自动更新都将跳过该版本。",
        "確定撤回「{name}」 v{version}？該版本將被標記為已撤回，新安裝與自動更新都將跳過該版本。",
        &[("name", display_name), ("version", version.clone())],
    ))
    .text_size(px(13.0))
    .text_color(theme.fg_secondary)
    .into_element();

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
            move || local.withdraw_confirm.set(None),
        ))
        .child(danger_btn(
            locale.tr("Withdraw version", "确认撤回", "確認撤回"),
            None,
            true,
            false,
            30.0,
            theme,
            move || {
                bridge.send(ManagementCommand::WithdrawPublishedPluginVersion {
                    plugin_id: plugin_id.clone(),
                    version: version.clone(),
                });
                local.withdraw_confirm.set(None);
            },
        ))
        .into_element();

    modal_dialog_custom(
        text(locale.tr(
            "Withdraw published version",
            "撤回已发布版本",
            "撤回已發佈版本",
        ))
        .text_size(px(15.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.fg)
        .into_element(),
        460.0,
        body,
        Some(footer),
        theme,
        move || local.withdraw_confirm.set(None),
    )
}

fn render_external_link_guard_modal(
    url: String,
    local: PluginsLocalState,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let host_opt = parse_safe_external_link_host(&url);
    let can_open = host_opt.is_some();
    let host_display = host_opt.unwrap_or_else(|| {
        locale
            .tr(
                "Rejected unsafe URL (must be credentials-free https://)",
                "链接不安全（必须为无凭证的公开 https:// 地址）",
                "連結不安全（必須為無憑證的公開 https:// 位址）",
            )
            .to_string()
    });

    let body = view()
        .w_full()
        .flex_col()
        .gap(px(8.0))
        .child(
            text(locale.tr(
                "Verify the destination host before opening this plugin link in your browser:",
                "在系统浏览器中打开插件外链前，请核对目标域名：",
                "在系統瀏覽器中開啟外掛外連前，請核對目標網域：",
            ))
            .text_size(px(12.5))
            .text_color(theme.fg_secondary),
        )
        .child(
            tonal_tile(theme).p(px(12.0)).child(
                view()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        text(host_display)
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .font_family(SharedString::from("monospace"))
                            .text_color(if can_open { theme.fg } else { theme.danger }),
                    )
                    .child(
                        text(url.clone())
                            .text_size(px(11.5))
                            .font_family(SharedString::from("monospace"))
                            .text_color(theme.fg_muted),
                    ),
            ),
        )
        .into_element();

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
            move || local.external_link_confirm.set(None),
        ))
        .child(accent_cta_btn(
            locale.tr("Open in browser", "在浏览器中打开", "在瀏覽器中開啟"),
            Some(icons::external_link()),
            !can_open,
            30.0,
            theme,
            move || {
                bridge.send(ManagementCommand::OpenExternalUrl { url: url.clone() });
                local.external_link_confirm.set(None);
            },
        ))
        .into_element();

    modal_dialog_custom(
        text(locale.tr("Open external link", "打开外部链接", "開啟外部連結"))
            .text_size(px(15.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.fg)
            .into_element(),
        460.0,
        body,
        Some(footer),
        theme,
        move || local.external_link_confirm.set(None),
    )
}

fn render_screenshot_lightbox_modal(
    items: Vec<(String, Option<String>)>,
    active_idx: usize,
    local: PluginsLocalState,
    locale: NshLocale,
    theme: NshTheme,
) -> AnyElement {
    let total = items.len();
    let idx = active_idx.min(total.saturating_sub(1));
    let Some((url, caption)) = items.get(idx).cloned() else {
        local.screenshot_lightbox.set(None);
        return view().into_element();
    };

    let title_text = match caption.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(cap) if total > 1 => format!("{cap} ({}/{})", idx + 1, total),
        Some(cap) => cap.to_owned(),
        None if total > 1 => format!(
            "{} ({}/{})",
            locale.tr("Preview", "预览", "預覽"),
            idx + 1,
            total
        ),
        None => locale.tr("Preview", "预览", "預覽").to_owned(),
    };

    let body = view()
        .w_full()
        .flex_col()
        .gap(px(10.0))
        .child(
            view()
                .w_full()
                .h(px(460.0))
                .rounded(px(10.0))
                .overflow_hidden()
                .bg(theme.surface_subtle)
                .border_1()
                .border_color(theme.card_border)
                .items_center()
                .justify_center()
                .child(
                    image(ImageSrc::from(url))
                        .w_full()
                        .h_full()
                        .object_fit(ResizeMode::Contain)
                        .fade_duration(120.0),
                ),
        )
        .into_element();

    let mut footer_row = view()
        .w_full()
        .flex_shrink_0()
        .px(px(20.0))
        .py(px(14.0))
        .border_t_1()
        .border_color(theme.divider_border)
        .bg(theme.footer_bg())
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0));

    let mut nav_group = view().flex_row().items_center().gap(px(6.0));
    if total > 1 {
        let items_prev = items.clone();
        let prev_idx = if idx == 0 { total - 1 } else { idx - 1 };
        let items_next = items;
        let next_idx = (idx + 1) % total;
        nav_group = nav_group
            .child(secondary_btn(
                locale.tr("Previous", "上一张", "上一張"),
                None,
                false,
                false,
                28.0,
                theme,
                move || {
                    local
                        .screenshot_lightbox
                        .set(Some((items_prev.clone(), prev_idx)));
                },
            ))
            .child(secondary_btn(
                locale.tr("Next", "下一张", "下一張"),
                None,
                false,
                false,
                28.0,
                theme,
                move || {
                    local
                        .screenshot_lightbox
                        .set(Some((items_next.clone(), next_idx)));
                },
            ));
    }

    footer_row = footer_row.child(nav_group).child(ghost_btn(
        locale.tr("Close", "关闭", "關閉"),
        None,
        false,
        false,
        28.0,
        theme,
        move || local.screenshot_lightbox.set(None),
    ));

    modal_dialog_custom(
        text(title_text)
            .text_size(px(14.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.fg)
            .truncate()
            .into_element(),
        780.0,
        body,
        Some(footer_row.into_element()),
        theme,
        move || local.screenshot_lightbox.set(None),
    )
}

fn parse_swatch_color(raw: &str) -> Option<Hsla> {
    let hex = raw.trim().strip_prefix('#')?;
    let (r, g, b, a) = match hex.len() {
        3 => (
            u8::from_str_radix(&hex[0..1], 16).ok()? * 17,
            u8::from_str_radix(&hex[1..2], 16).ok()? * 17,
            u8::from_str_radix(&hex[2..3], 16).ok()? * 17,
            255u8,
        ),
        6 => (
            u8::from_str_radix(&hex[0..2], 16).ok()?,
            u8::from_str_radix(&hex[2..4], 16).ok()?,
            u8::from_str_radix(&hex[4..6], 16).ok()?,
            255u8,
        ),
        8 => (
            u8::from_str_radix(&hex[0..2], 16).ok()?,
            u8::from_str_radix(&hex[2..4], 16).ok()?,
            u8::from_str_radix(&hex[4..6], 16).ok()?,
            u8::from_str_radix(&hex[6..8], 16).ok()?,
        ),
        _ => return None,
    };
    let packed = ((r as u32) << 24) | ((g as u32) << 16) | ((b as u32) << 8) | (a as u32);
    Some(rgba(packed).into())
}

pub(super) fn render_theme_palette_swatch_stops(
    raw_stops: &[String],
    height_px: f32,
    theme: NshTheme,
) -> Option<View> {
    let colors: Vec<Hsla> = raw_stops
        .iter()
        .filter_map(|hex| parse_swatch_color(hex))
        .take(5)
        .collect();
    if colors.len() < 2 {
        return None;
    }

    let mut strip = view()
        .w_full()
        .h(px(height_px))
        .rounded(px(6.0))
        .border_1()
        .border_color(theme.card_border)
        .overflow_hidden()
        .flex_row();

    for (idx, color) in colors.into_iter().enumerate() {
        let stop = match idx {
            0 | 1 => view().flex_1().h_full().bg(color),
            2 => view().w(px(34.0)).h_full().bg(color),
            3 => view().w(px(24.0)).h_full().bg(color),
            _ => view().w(px(20.0)).h_full().bg(color),
        };
        strip = strip.child(stop);
    }
    Some(strip)
}

fn render_theme_palette_swatch(swatch: &PluginThemeSwatch, theme: NshTheme) -> Option<View> {
    let raw_stops = if theme.dark {
        if !swatch.dark.is_empty() {
            &swatch.dark
        } else {
            &swatch.light
        }
    } else if !swatch.light.is_empty() {
        &swatch.light
    } else {
        &swatch.dark
    };
    render_theme_palette_swatch_stops(raw_stops, 20.0, theme)
}
