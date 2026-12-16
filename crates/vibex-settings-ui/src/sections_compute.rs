//! Compute workers settings page (issue #45): paired workers with their
//! health and the "enable for agents" switch, minting a worker pairing code,
//! and the runtime's compute jobs with state, duration, exit code, output
//! size, a Cancel button while they run, and the worker's wipe receipt once
//! they settle. Strictly borderless tonal color-block design.
//!
//! Every string goes through [`SettingsLocale::tr`], which reads the shared
//! copy table for the seven added languages.

use std::sync::Arc;

use nsh_core::prelude::*;

use crate::{
    bridge::{
        ComputeJobRow, ComputeWorkerRow, ComputeWorkersStatus, SettingsBridge, SettingsCommand,
        SettingsLocale, SettingsSnapshot,
    },
    controls::{
        callout_banner, card_block, danger_btn, format_bytes, ghost_btn, muted_pill, secondary_btn,
        setting_row, settings_card, status_badge, toggle_switch,
    },
    icons,
    state::SettingsUiSignals,
    theme::SettingsTheme,
};

fn is_highlighted(signals: SettingsUiSignals, title: &str) -> bool {
    signals
        .highlighted_title
        .get()
        .as_deref()
        .is_some_and(|h| h.eq_ignore_ascii_case(title))
}

/// The label for a job state (runtime-side states included).
pub(crate) fn job_state_label(locale: SettingsLocale, state: &str) -> &'static str {
    match state {
        "packing" => locale.tr("Packing", "正在打包", "正在打包"),
        "awaiting_approval" => locale.tr("Awaiting approval", "等待批准", "等待核准"),
        "uploading" => locale.tr("Uploading", "正在上传", "正在上傳"),
        "receiving" => locale.tr("Uploading", "正在上传", "正在上傳"),
        "queued" => locale.tr("Queued", "排队中", "排隊中"),
        "preparing" => locale.tr("Preparing", "准备中", "準備中"),
        "running" => locale.tr("Running", "运行中", "執行中"),
        "wiping" => locale.tr("Wiping", "正在清除", "正在清除"),
        "succeeded" => locale.tr("Succeeded", "成功", "成功"),
        "failed" => locale.tr("Failed", "失败", "失敗"),
        "cancelled" => locale.tr("Cancelled", "已取消", "已取消"),
        "timed_out" => locale.tr("Timed out", "已超时", "已逾時"),
        "lost" => locale.tr("Lost", "已丢失", "已遺失"),
        "denied" => locale.tr("Denied", "已拒绝", "已拒絕"),
        _ => locale.tr("Error", "错误", "錯誤"),
    }
}

/// `m:ss`, or `h:mm:ss` past an hour; digits read the same in every locale.
pub(crate) fn format_duration(ms: i64) -> String {
    let total = ms.max(0) / 1000;
    let (hours, minutes, seconds) = (total / 3600, (total / 60) % 60, total % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

fn worker_badge(locale: SettingsLocale, worker: &ComputeWorkerRow, theme: SettingsTheme) -> View {
    if !worker.active {
        status_badge(locale.tr("Revoked", "已撤销", "已撤銷"), theme.fg_muted)
    } else if !worker.connected {
        status_badge(locale.tr("Offline", "离线", "離線"), theme.fg_muted)
    } else if !worker.runs_jobs {
        status_badge(
            locale.tr("Update needed", "需要更新", "需要更新"),
            theme.warning,
        )
    } else if worker.accepting_jobs || worker.unavailable_reason.is_none() {
        status_badge(
            locale.tr("Ready for jobs", "可接收任务", "可接收任務"),
            theme.success,
        )
    } else {
        status_badge(
            locale.tr("Not taking jobs", "暂不接收任务", "暫不接收任務"),
            theme.danger,
        )
    }
}

fn worker_description(locale: SettingsLocale, worker: &ComputeWorkerRow) -> String {
    let mut parts = Vec::new();
    if let Some(platform) = worker.platform.as_deref() {
        parts.push(platform.to_string());
    }
    if let Some(version) = worker.version.as_deref() {
        parts.push(format!("v{version}"));
    }
    if worker.connected && worker.runs_jobs {
        parts.push(locale.tr_fmt(
            "{running} running · {queued} queued",
            "{running} 个运行中 · {queued} 个排队",
            "{running} 個執行中 · {queued} 個排隊",
            &[
                ("running", worker.running.to_string()),
                ("queued", worker.queued.to_string()),
            ],
        ));
    }
    if worker.connected && !worker.runs_jobs {
        parts.push(
            locale
                .tr(
                    "This worker only reports status. Update vibex-server on it to run jobs.",
                    "该节点只报告状态。请在其上更新 vibex-server 以运行任务。",
                    "此節點只回報狀態。請在其上更新 vibex-server 以執行任務。",
                )
                .to_string(),
        );
    }
    match worker.unavailable_reason.as_deref() {
        Some("compute_platform_unsupported") => parts.push(
            locale
                .tr(
                    "Windows workers cannot run jobs yet; run the worker under WSL2, Linux or macOS.",
                    "Windows 节点暂不能运行任务；请在 WSL2、Linux 或 macOS 上运行节点。",
                    "Windows 節點暫不能執行任務；請在 WSL2、Linux 或 macOS 上執行節點。",
                )
                .to_string(),
        ),
        Some("compute_worker_unhealthy" | "compute_wipe_unverified") => parts.push(
            locale
                .tr(
                    "A job directory could not be verified as deleted; restart the worker after checking it.",
                    "有任务目录未能确认已删除；请检查后重启该节点。",
                    "有任務目錄未能確認已刪除；請檢查後重新啟動該節點。",
                )
                .to_string(),
        ),
        _ => {}
    }
    parts.join(" · ")
}

fn receipt_block(
    locale: SettingsLocale,
    job: &ComputeJobRow,
    theme: SettingsTheme,
) -> Option<AnyElement> {
    let receipt = job.receipt.as_ref()?;
    let summary = locale.tr_fmt(
        "Wiped {files} files, {dirs} folders, {links} links · {bytes}",
        "已清除 {files} 个文件、{dirs} 个文件夹、{links} 个链接 · {bytes}",
        "已清除 {files} 個檔案、{dirs} 個資料夾、{links} 個連結 · {bytes}",
        &[
            ("files", receipt.files.to_string()),
            ("dirs", receipt.dirs.to_string()),
            ("links", receipt.links.to_string()),
            ("bytes", format_bytes(receipt.bytes)),
        ],
    );
    let verified = if receipt.verified {
        status_badge(
            locale.tr("Wipe verified", "清除已确认", "清除已確認"),
            theme.success,
        )
    } else {
        status_badge(
            locale.tr("Wipe not verified", "清除未确认", "清除未確認"),
            theme.danger,
        )
    };
    let mut line = view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(8.0))
        .child(verified)
        .child(
            text(summary)
                .text_size(px(11.5))
                .line_height(px(16.0))
                .text_color(theme.fg_muted),
        );
    if let Some(hash) = receipt.manifest_sha256.as_deref() {
        line = line.child(muted_pill(
            locale.tr_fmt(
                "Manifest {hash}",
                "清单 {hash}",
                "清單 {hash}",
                &[("hash", hash.chars().take(12).collect())],
            ),
            true,
            theme,
        ));
    }
    Some(card_block(line.into_element(), false, theme))
}

fn job_description(locale: SettingsLocale, job: &ComputeJobRow) -> String {
    let mut parts = vec![job.worker_name.clone()];
    if let Some(code) = job.exit_code {
        parts.push(locale.tr_fmt(
            "Exit {code}",
            "退出码 {code}",
            "結束代碼 {code}",
            &[("code", code.to_string())],
        ));
    }
    if let Some(ms) = job.duration_ms {
        parts.push(locale.tr_fmt(
            "Duration {duration}",
            "耗时 {duration}",
            "耗時 {duration}",
            &[("duration", format_duration(ms))],
        ));
    }
    parts.push(locale.tr_fmt(
        "Output {size}",
        "输出 {size}",
        "輸出 {size}",
        &[("size", format_bytes(job.output_bytes))],
    ));
    if job.disconnected {
        parts.push(
            locale
                .tr(
                    "Waiting for the worker",
                    "等待节点重新连接",
                    "等待節點重新連線",
                )
                .to_string(),
        );
    }
    if let Some(code) = job.error_code.as_deref() {
        parts.push(code.to_string());
    }
    parts.join(" · ")
}

pub fn render_compute_workers_page(
    snap: &SettingsSnapshot,
    stacked: bool,
    signals: SettingsUiSignals,
    theme: SettingsTheme,
    bridge: Arc<SettingsBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let cw = snap.compute_workers.clone();
    let page_title = locale.tr("Compute workers", "计算节点", "運算節點");

    match cw.status {
        ComputeWorkersStatus::Loading => {
            return settings_card(
                Some(page_title),
                None,
                None,
                vec![setting_row(
                    page_title,
                    None,
                    status_badge(locale.tr("Loading", "加载中", "載入中"), theme.fg_muted)
                        .into_element(),
                    stacked,
                    false,
                    theme,
                )],
                theme,
            )
            .into_element();
        }
        ComputeWorkersStatus::Unavailable => {
            return settings_card(
                Some(page_title),
                None,
                None,
                vec![card_block(
                    callout_banner(
                        icons::info(),
                        locale.tr(
                            "Compute workers are managed by the runtime they are paired with. Switch to the local runtime to see them.",
                            "计算节点由与其配对的运行时管理。请切换到本地运行时查看。",
                            "運算節點由與其配對的執行階段管理。請切換到本機執行階段查看。",
                        ),
                        theme.info,
                        None,
                        theme,
                    ),
                    false,
                    theme,
                )],
                theme,
            )
            .into_element();
        }
        ComputeWorkersStatus::Ready => {}
    }

    // -- Workers --
    let mut worker_rows = Vec::new();
    if let Some(pairing) = cw.pairing.as_ref() {
        let mut block = view().flex_col().gap(px(8.0)).child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    text(
                        locale
                            .tr("Pairing code", "配对码", "配對碼")
                            .to_string(),
                    )
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg),
                )
                .child(muted_pill(pairing.code.clone(), true, theme))
                .child(
                    text(
                        locale
                            .tr("Valid for 10 minutes", "10 分钟内有效", "10 分鐘內有效")
                            .to_string(),
                    )
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
                ),
        );
        match pairing.command.clone() {
            Some(command) => {
                let b_copy = bridge.clone();
                let notice = locale
                    .tr("Command copied", "命令已复制", "命令已複製")
                    .to_string();
                block = block
                    .child(
                        text(
                            locale
                                .tr(
                                    "Run on the worker machine:",
                                    "在节点机器上运行：",
                                    "在節點機器上執行：",
                                )
                                .to_string(),
                        )
                        .text_size(px(11.5))
                        .text_color(theme.fg_muted),
                    )
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(view().min_w(px(0.0)).flex_1().child(muted_pill(
                                command.clone(),
                                true,
                                theme,
                            )))
                            .child(secondary_btn(
                                locale.tr("Copy command", "复制命令", "複製命令"),
                                Some(icons::copy()),
                                false,
                                true,
                                26.0,
                                theme,
                                move || {
                                    b_copy.send(SettingsCommand::CopyToClipboard {
                                        text: command.clone(),
                                        notice: Some(notice.clone()),
                                    })
                                },
                            )),
                    );
            }
            None => {
                block = block.child(
                    text(locale.tr_fmt(
                        "Turn on Tailscale or Direct access in Remote access first, then run on the worker: vibex-server worker pair --runtime <URL> --code {code}",
                        "请先在远程访问中开启 Tailscale 或直连访问，然后在节点上运行：vibex-server worker pair --runtime <URL> --code {code}",
                        "請先在遠端存取中開啟 Tailscale 或直連存取，然後在節點上執行：vibex-server worker pair --runtime <URL> --code {code}",
                        &[("code", pairing.code.clone())],
                    ))
                    .text_size(px(11.5))
                    .line_height(px(16.0))
                    .text_color(theme.fg_muted),
                );
            }
        }
        worker_rows.push(card_block(block.into_element(), false, theme));
    }

    if cw.workers.is_empty() {
        worker_rows.push(card_block(
            callout_banner(
                icons::info(),
                locale.tr(
                    "No compute worker is paired yet. Add one, then run the pairing command on the worker machine.",
                    "尚未配对计算节点。请先添加，然后在节点机器上运行配对命令。",
                    "尚未配對運算節點。請先新增，然後在節點機器上執行配對命令。",
                ),
                theme.info,
                None,
                theme,
            ),
            false,
            theme,
        ));
    }
    let mut any_enabled = false;
    for worker in &cw.workers {
        let busy = cw.busy_id.as_deref() == Some(worker.device_id.as_str());
        let enabled = worker.enabled;
        any_enabled |= enabled && worker.active;
        let b_toggle = bridge.clone();
        let device_id = worker.device_id.clone();
        let control = view()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .child(worker_badge(locale, worker, theme))
            .child(
                text(
                    locale
                        .tr(
                            "Allow agents to run jobs",
                            "允许 Agent 运行任务",
                            "允許 Agent 執行任務",
                        )
                        .to_string(),
                )
                .text_size(px(11.5))
                .text_color(theme.fg_muted),
            )
            .child(toggle_switch(
                enabled,
                busy || !worker.active,
                theme,
                move || {
                    b_toggle.send(SettingsCommand::SetComputeWorkerEnabled {
                        device_id: device_id.clone(),
                        enabled: !enabled,
                    });
                },
            ))
            .into_element();
        worker_rows.push(setting_row(
            worker.name.clone(),
            Some(worker_description(locale, worker)),
            control,
            stacked,
            is_highlighted(signals, &worker.name),
            theme,
        ));
    }
    if any_enabled {
        worker_rows.push(card_block(
            callout_banner(
                icons::shield_alert(),
                locale.tr(
                    "Jobs run as the worker's OS user and can read anything that user can, including the worker's pairing secrets. Run each worker as a dedicated OS user, and use separate users for runtimes that do not trust each other.",
                    "任务以节点的操作系统用户身份运行，可读取该用户能读取的任何内容，包括节点的配对密钥。请为每个节点使用专用的操作系统用户，并为互不信任的运行时使用不同的用户。",
                    "任務以節點的作業系統使用者身分執行，可讀取該使用者能讀取的任何內容，包括節點的配對金鑰。請為每個節點使用專用的作業系統使用者，並為互不信任的執行階段使用不同的使用者。",
                ),
                theme.warning,
                None,
                theme,
            ),
            false,
            theme,
        ));
    }
    if let Some(error) = cw.error.as_deref() {
        worker_rows.push(card_block(
            callout_banner(icons::x_circle(), error, theme.danger, None, theme),
            false,
            theme,
        ));
    }

    let b_add = bridge.clone();
    let b_refresh = bridge.clone();
    let header_actions = view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(secondary_btn(
            locale.tr("Add compute worker", "添加计算节点", "新增運算節點"),
            Some(icons::plus()),
            cw.busy_id.as_deref() == Some("pairing"),
            false,
            26.0,
            theme,
            move || b_add.send(SettingsCommand::CreateComputeWorkerPairing),
        ))
        .child(ghost_btn(
            locale.tr("Refresh", "刷新", "重新整理"),
            Some(icons::refresh()),
            false,
            false,
            26.0,
            theme,
            move || b_refresh.send(SettingsCommand::RefreshComputeWorkers),
        ))
        .into_element();
    let workers_card = settings_card(
        Some(locale.tr("Paired workers", "已配对节点", "已配對節點")),
        Some(locale.tr(
            "Agents can use a worker only after you allow it. Every run still asks for approval.",
            "只有在你允许后 Agent 才能使用节点；每次运行仍需批准。",
            "只有在你允許後 Agent 才能使用節點；每次執行仍需核准。",
        )),
        Some(header_actions),
        worker_rows,
        theme,
    );

    // -- Jobs --
    let mut job_rows = Vec::new();
    if cw.jobs.is_empty() {
        job_rows.push(card_block(
            text(
                locale
                    .tr("No compute jobs yet.", "暂无计算任务。", "尚無運算任務。")
                    .to_string(),
            )
            .text_size(px(12.0))
            .text_color(theme.fg_muted)
            .into_element(),
            false,
            theme,
        ));
    }
    for job in &cw.jobs {
        let color = match job.state.as_str() {
            "succeeded" => theme.success,
            "failed" | "timed_out" | "lost" | "error" => theme.danger,
            "cancelled" | "denied" => theme.fg_muted,
            "awaiting_approval" => theme.warning,
            _ => theme.info,
        };
        let mut control = view()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(status_badge(job_state_label(locale, &job.state), color));
        if !job.finished {
            let b_cancel = bridge.clone();
            let job_id = job.job_id.clone();
            let busy = cw.busy_id.as_deref() == Some(job.job_id.as_str());
            control = control.child(danger_btn(
                locale.tr("Cancel job", "取消任务", "取消任務"),
                None,
                false,
                busy,
                26.0,
                theme,
                move || {
                    b_cancel.send(SettingsCommand::CancelComputeJob {
                        job_id: job_id.clone(),
                    })
                },
            ));
        }
        job_rows.push(setting_row(
            job.command.clone(),
            Some(job_description(locale, job)),
            control.into_element(),
            stacked,
            false,
            theme,
        ));
        if let Some(receipt) = receipt_block(locale, job, theme) {
            job_rows.push(receipt);
        }
    }
    let jobs_card = settings_card(
        Some(locale.tr("Jobs", "任务", "任務")),
        None,
        None,
        job_rows,
        theme,
    );

    view()
        .flex_col()
        .w_full()
        .gap(px(20.0))
        .child(workers_card)
        .child(jobs_card)
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_read_as_clock_time() {
        assert_eq!(format_duration(0), "0:00");
        assert_eq!(format_duration(65_400), "1:05");
        assert_eq!(format_duration(3_725_000), "1:02:05");
        assert_eq!(format_duration(-5), "0:00");
    }

    #[test]
    fn every_job_state_has_a_label_in_every_language() {
        let states = [
            "packing",
            "awaiting_approval",
            "uploading",
            "receiving",
            "queued",
            "preparing",
            "running",
            "wiping",
            "succeeded",
            "failed",
            "cancelled",
            "timed_out",
            "lost",
            "denied",
            "error",
        ];
        for locale in [
            SettingsLocale::En,
            SettingsLocale::ZhCn,
            SettingsLocale::Ja,
            SettingsLocale::Ru,
        ] {
            for state in states {
                assert!(!job_state_label(locale, state).is_empty());
            }
        }
        assert_eq!(
            job_state_label(SettingsLocale::En, "timed_out"),
            "Timed out"
        );
        assert_ne!(
            job_state_label(SettingsLocale::De, "timed_out"),
            "Timed out"
        );
    }
}
