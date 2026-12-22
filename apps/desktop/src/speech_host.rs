//! Desktop workbench Speech-to-Text controller (`VibexWorkbench` extension).
//!
//! Bridges [`vibex_speech::SpeechService`] to:
//! - Settings › Speech (model downloads, local `.gguf` linking via native file
//!   picker, worker memory unloading, hardware acceleration, idle auto-unload);
//! - Project Chat Composer (hover pre-warm, 1-click dictation, live level/timer,
//!   auto-send when pressing Send mid-recording, draft insertion);
//! - Bot Chat Composer (shared mic lease, live level/timer, scoped draft insertion).

use std::sync::Arc;

use gpui::prelude::*;
use gpui::{AnyElement, Context, SharedString, Task, div, px};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    notification::NotificationType,
};
use vibex_desktop_model::{DEFAULT_SPEECH_BUILTIN_MODEL_ID, SpeechAcceleration, SpeechSttSource};
use vibex_desktop_runtime::DesktopRuntime;
use vibex_settings_ui::{
    SettingsSection, SpeechDownloadSnapshot, SpeechModelRowSnapshot, SpeechRuntimeMetaSnapshot,
};
use vibex_speech::{
    SpeechDictationPhase, SpeechDictationTarget, SpeechEvent, SpeechStatusSnapshot,
};

use super::{
    COMPOSER_ROW_INSTRUMENT_REST_INK, COMPOSER_SURFACE_GLYPH_SIZE, VibexWorkbench,
    composer_instrument_glyph, composer_instrument_hover_target, composer_instrument_ink, locale,
    motion,
};
use crate::hint_layer::{self, hint_notification};

const COMPOSER_SPEECH_HOVER_KEY: &str = "composer-speech-hover:";
const COMPOSER_SPEECH_ICON: &str = "icons/vibex/audio-lines.svg";

/// Workbench-owned reactive mirror of [`vibex_speech::SpeechService`].
#[derive(Default)]
pub(super) struct DesktopSpeechState {
    pub(super) snapshot: SpeechStatusSnapshot,
    pub(super) level: f32,
    pub(super) elapsed_ms: u64,
    pub(super) pending_live_model_download: Option<String>,
    pub(super) event_task: Option<Task<()>>,
    pub(super) action_task: Option<Task<()>>,
}

impl VibexWorkbench {
    /// Subscribes the desktop UI to the local runtime's global [`SpeechService`]
    /// and fetches the initial offline model & microphone status snapshot.
    pub(super) fn start_speech_event_pump(
        &mut self,
        runtime: Arc<DesktopRuntime>,
        cx: &mut Context<Self>,
    ) {
        let speech = runtime.speech();
        let mut rx = speech.subscribe_events();
        let speech_init = Arc::clone(&speech);
        let tokio = gpui_tokio::Tokio::handle(cx);

        self.speech_state.event_task = Some(cx.spawn(async move |this, cx| {
            let speech_first = Arc::clone(&speech_init);
            if let Ok(initial) = tokio
                .spawn(async move { speech_first.status_snapshot().await })
                .await
            {
                let _ = this.update(cx, |wb, cx| {
                    wb.speech_state.snapshot = initial;
                    wb.notify_speech_settings_view(cx);
                    cx.notify();
                });
            }

            loop {
                match rx.recv().await {
                    Ok(event) => {
                        let keep_going = this
                            .update(cx, |wb, cx| {
                                wb.handle_speech_event(event, cx);
                            })
                            .is_ok();
                        if !keep_going {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        let speech_fresh = Arc::clone(&speech_init);
                        let Ok(fresh) = tokio
                            .spawn(async move { speech_fresh.status_snapshot().await })
                            .await
                        else {
                            break;
                        };
                        if this
                            .update(cx, |wb, cx| {
                                wb.speech_state.snapshot = fresh;
                                wb.notify_speech_settings_view(cx);
                                cx.notify();
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        }));
    }

    fn notify_speech_settings_view(&self, cx: &mut Context<Self>) {
        if self.settings_open {
            let settings_view = self.settings_view.clone();
            cx.defer(move |cx| {
                settings_view.update(cx, |settings, cx| {
                    settings.notify_settings_changed(cx);
                });
            });
        }
    }

    fn handle_speech_event(&mut self, event: SpeechEvent, cx: &mut Context<Self>) {
        match event {
            SpeechEvent::StatusChanged(snap) => {
                if let SpeechDictationPhase::Recording {
                    level, elapsed_ms, ..
                } = &snap.dictation
                {
                    self.speech_state.level = *level;
                    self.speech_state.elapsed_ms = *elapsed_ms;
                } else {
                    self.speech_state.level = 0.0;
                    self.speech_state.elapsed_ms = 0;
                }
                self.speech_state.snapshot = *snap;
                if let Some(pending_id) = self.speech_state.pending_live_model_download.clone() {
                    let s = &self.speech_state.snapshot;
                    let model_installed = s.runtime_installed
                        && s.models
                            .iter()
                            .any(|m| m.entry.id == pending_id && m.installed);
                    if s.download.is_none() && model_installed {
                        self.speech_state.pending_live_model_download = None;
                        let model_name = vibex_speech::find_speech_model(&pending_id)
                            .map(|m| m.name)
                            .unwrap_or(pending_id);
                        let msg = locale::text(
                            "{model} installed. Live Co-Pilot voice conversation is now ready.",
                            "语音识别模型（{model}）下载安装完成，现在可以正常使用实时协同的语音对话功能。",
                            "語音辨識模型（{model}）下載安裝完成，現在可以正常使用即時協同的語音對話功能。",
                        )
                        .replace("{model}", &model_name);
                        self.push_speech_notice_with_tone(msg, NotificationType::Success, cx);
                    } else if s.download.is_none() && s.last_error.is_some() {
                        self.speech_state.pending_live_model_download = None;
                    }
                }
                self.notify_speech_settings_view(cx);
                cx.notify();
            }
            SpeechEvent::DictationLevel {
                level, elapsed_ms, ..
            } => {
                self.speech_state.level = level;
                self.speech_state.elapsed_ms = elapsed_ms;
                cx.notify();
            }
            SpeechEvent::DictationCompleted {
                target,
                text,
                auto_send,
            } => {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    self.push_speech_notice(
                        locale::text(
                            "No speech detected.",
                            "未检测到有效语音。",
                            "未偵測到有效語音。",
                        ),
                        false,
                        cx,
                    );
                    cx.notify();
                    return;
                }
                match target {
                    SpeechDictationTarget::ProjectComposer { .. } => {
                        self.apply_project_dictation_transcript(trimmed.to_string(), auto_send, cx);
                    }
                    SpeechDictationTarget::BotComposer { scope_key } => {
                        self.bot_shell.speech_dictation_insert_seq =
                            self.bot_shell.speech_dictation_insert_seq.wrapping_add(1);
                        let seq = self.bot_shell.speech_dictation_insert_seq;
                        self.bot_shell.pending_dictation_insert =
                            Some((seq, scope_key, trimmed.to_string(), auto_send));
                        cx.notify();
                    }
                }
            }
            SpeechEvent::DictationError { message, .. } => {
                self.push_speech_notice(message, true, cx);
                cx.notify();
            }
        }
    }

    fn apply_project_dictation_transcript(
        &mut self,
        transcript: String,
        auto_send: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(handle) = self.window_handle else {
            return;
        };
        // Defer so the workbench lease held by `handle_speech_event` is released
        // before re-entering the workbench inside the window update.
        let entity = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = cx.update_window(handle, move |_, window, cx| {
                let _ = entity.update(cx, |wb, cx| {
                    let input = wb.ensure_composer_input(window, cx);
                    let current = input.read(cx).value().to_string();
                    let next = append_dictated_text(&current, &transcript);
                    input.update(cx, |state, cx| {
                        state.set_value(next, window, cx);
                    });
                    if auto_send {
                        wb.submit_composer(window, cx);
                    } else {
                        cx.notify();
                    }
                });
            });
        });
    }

    fn push_speech_notice(
        &self,
        message: impl Into<String>,
        is_warning: bool,
        cx: &mut Context<Self>,
    ) {
        let tone = if is_warning {
            NotificationType::Warning
        } else {
            NotificationType::Info
        };
        self.push_speech_notice_with_tone(message, tone, cx);
    }

    fn push_speech_notice_with_tone(
        &self,
        message: impl Into<String>,
        tone: NotificationType,
        cx: &mut Context<Self>,
    ) {
        let Some(handle) = self.window_handle else {
            return;
        };
        let msg = message.into();
        cx.defer(move |cx| {
            let _ = cx.update_window(handle, move |_, window, cx| {
                let hint = hint_notification(tone, msg);
                hint_layer::push(window, hint, cx);
            });
        });
    }

    /// Ensures Speech-to-Text is automatically enabled with the recommended built-in
    /// offline model (`SenseVoice Small`) when opening Bot Live Co-Pilot without
    /// STT configured or installed, starting the download in the background and
    /// notifying the user.
    pub(super) fn ensure_speech_ready_for_bot_live(&mut self, cx: &mut Context<Self>) {
        let auto_enabled = !self.ui_state.speech.enabled
            || self.ui_state.speech.stt_source == SpeechSttSource::Off;
        if auto_enabled {
            self.ui_state.speech.enabled = true;
            self.ui_state.speech.stt_source = SpeechSttSource::Builtin;
            if self.ui_state.speech.builtin_model_id.trim().is_empty() {
                self.ui_state.speech.builtin_model_id = DEFAULT_SPEECH_BUILTIN_MODEL_ID.to_string();
            }
            self.ui_state.speech.normalize();
            self.queue_ui_state();
            self.notify_speech_settings_view(cx);
        }

        if self.ui_state.speech.stt_source != SpeechSttSource::Builtin {
            return;
        }
        let Some(runtime) = self.local_authority() else {
            return;
        };
        let model_id = if self.ui_state.speech.builtin_model_id.trim().is_empty() {
            DEFAULT_SPEECH_BUILTIN_MODEL_ID.to_string()
        } else {
            self.ui_state.speech.builtin_model_id.clone()
        };
        let speech = runtime.speech();
        if speech.is_builtin_model_ready(&model_id) {
            return;
        }

        let model_name = vibex_speech::find_speech_model(&model_id)
            .map(|m| m.name)
            .unwrap_or_else(|| model_id.clone());
        self.speech_state.pending_live_model_download = Some(model_id.clone());
        let tokio = gpui_tokio::Tokio::handle(cx);
        tokio.spawn(async move {
            let _ = speech.start_model_download(model_id).await;
        });

        let msg = if auto_enabled {
            locale::text(
                "Built-in offline speech recognition enabled ({model}). Downloading in the background — live voice conversation will work automatically once installation finishes.",
                "已自动启用内置离线语音识别并选择推荐模型（{model}），正在后台下载，下载安装完成后即可正常使用实时协同的对话功能。",
                "已自動啟用內建離線語音辨識並選擇推薦模型（{model}），正在背景下載，下載安裝完成後即可正常使用即時協同的對話功能。",
            )
            .replace("{model}", &model_name)
        } else {
            locale::text(
                "Downloading offline speech recognition model ({model}) in the background — live voice conversation will work automatically once installation finishes.",
                "正在后台下载离线语音识别模型（{model}），下载安装完成后即可正常使用实时协同的对话功能。",
                "正在背景下載離線語音辨識模型（{model}），下載安裝完成後即可正常使用即時協同的對話功能。",
            )
            .replace("{model}", &model_name)
        };
        self.push_speech_notice(msg, false, cx);
    }

    /// True when the Project Chat composer is actively recording voice dictation.
    pub(super) fn is_project_composer_recording(&self) -> bool {
        matches!(
            self.speech_state.snapshot.dictation,
            SpeechDictationPhase::Recording {
                target: SpeechDictationTarget::ProjectComposer { .. },
                ..
            }
        )
    }

    /// Toggles voice dictation for `target`, automatically enabling Built-in offline
    /// speech (`SenseVoice Small`) and starting the one-time download on first use.
    pub(super) fn toggle_speech_dictation(
        &mut self,
        target: SpeechDictationTarget,
        cx: &mut Context<Self>,
    ) {
        match &self.speech_state.snapshot.dictation {
            SpeechDictationPhase::Recording { .. } => {
                self.stop_speech_dictation(false, cx);
                return;
            }
            SpeechDictationPhase::PreparingModel { .. }
            | SpeechDictationPhase::Transcribing { .. } => return,
            SpeechDictationPhase::Idle => {}
        }

        let Some(runtime) = self.local_authority() else {
            self.push_speech_notice(
                locale::text(
                    "Local runtime is unavailable for microphone dictation.",
                    "本地运行时未就绪，暂时无法启动语音听写。",
                    "本機執行階段未就緒，暫時無法啟動語音聽寫。",
                ),
                true,
                cx,
            );
            return;
        };

        // Zero-config first-use: pressing any mic button auto-enables Built-in offline STT.
        if !self.ui_state.speech.enabled || self.ui_state.speech.stt_source == SpeechSttSource::Off
        {
            self.ui_state.speech.enabled = true;
            self.ui_state.speech.stt_source = SpeechSttSource::Builtin;
            if self.ui_state.speech.builtin_model_id.trim().is_empty() {
                self.ui_state.speech.builtin_model_id = DEFAULT_SPEECH_BUILTIN_MODEL_ID.to_string();
            }
            self.ui_state.speech.normalize();
            self.queue_ui_state();
        }

        let source = match runtime.resolve_speech_transcription_source(&self.ui_state.speech) {
            Ok(Some(src)) => src,
            Ok(None) => return,
            Err(err) => {
                self.push_speech_notice(err.message, true, cx);
                return;
            }
        };

        let speech = runtime.speech();
        let tokio = gpui_tokio::Tokio::handle(cx);
        let join = tokio.spawn(async move { speech.start_dictation(target, source).await });

        self.speech_state.action_task = Some(cx.spawn(async move |this, cx| {
            let result = join.await;
            let _ = this.update(cx, |wb, cx| {
                wb.speech_state.action_task = None;
                match result {
                    Ok(Ok(true)) => {}
                    Ok(Ok(false)) => {
                        wb.push_speech_notice(
                            locale::text(
                                "Downloading offline speech model (SenseVoice Small). Check Settings > Speech for progress.",
                                "正在首次下载离线语音模型（SenseVoice Small），可在「设置 › 语音输入」查看进度。",
                                "正在首次下載離線語音模型（SenseVoice Small），可在「設定 › 語音輸入」檢視進度。",
                            ),
                            false,
                            cx,
                        );
                    }
                    Ok(Err(err)) => {
                        wb.push_speech_notice(err.to_string(), true, cx);
                    }
                    Err(_) => {}
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn stop_speech_dictation(&mut self, auto_send: bool, cx: &mut Context<Self>) {
        let Some(runtime) = self.local_authority() else {
            return;
        };
        let speech = runtime.speech();
        let tokio = gpui_tokio::Tokio::handle(cx);
        tokio.spawn(async move {
            let _ = speech.stop_dictation(auto_send).await;
        });
    }

    pub(super) fn cancel_speech_dictation(&mut self, cx: &mut Context<Self>) {
        let Some(runtime) = self.local_authority() else {
            return;
        };
        let speech = runtime.speech();
        let tokio = gpui_tokio::Tokio::handle(cx);
        tokio.spawn(async move {
            speech.cancel_dictation().await;
        });
    }

    /// Pre-warms the installed offline speech worker on mic hover so clicking record
    /// incurs zero cold-start latency. Never initiates network downloads.
    pub(super) fn hover_prepare_speech_model(&mut self, cx: &mut Context<Self>) {
        if !self.ui_state.speech.enabled
            || self.ui_state.speech.stt_source != SpeechSttSource::Builtin
        {
            return;
        }
        let Some(runtime) = self.local_authority() else {
            return;
        };
        let speech = runtime.speech();
        let model_id = self.ui_state.speech.builtin_model_id.clone();
        let accel = self.ui_state.speech.acceleration;
        let idle = self.ui_state.speech.idle_unload_secs;
        let tokio = gpui_tokio::Tokio::handle(cx);
        tokio.spawn(async move {
            speech
                .prepare_model_if_installed(&model_id, accel, idle)
                .await;
        });
    }

    // -----------------------------------------------------------------------
    // Settings › Speech Actions & Snapshot Projection
    // -----------------------------------------------------------------------

    pub(super) fn download_speech_model(&mut self, model_id: String, cx: &mut Context<Self>) {
        let Some(runtime) = self.local_authority() else {
            return;
        };
        let speech = runtime.speech();
        let tokio = gpui_tokio::Tokio::handle(cx);
        tokio.spawn(async move {
            let _ = speech.start_model_download(model_id).await;
        });
    }

    pub(super) fn cancel_speech_download(&mut self, cx: &mut Context<Self>) {
        let Some(runtime) = self.local_authority() else {
            return;
        };
        let speech = runtime.speech();
        let tokio = gpui_tokio::Tokio::handle(cx);
        tokio.spawn(async move {
            let _ = speech.cancel_download().await;
        });
    }

    pub(super) fn link_speech_local_model(&mut self, model_id: String, cx: &mut Context<Self>) {
        let Some(runtime) = self.local_authority() else {
            return;
        };
        let speech = runtime.speech();
        let tokio = gpui_tokio::Tokio::handle(cx);
        self.speech_state.action_task = Some(cx.spawn(async move |this, cx| {
            let picked = rfd::AsyncFileDialog::new()
                .add_filter("GGUF speech model", &["gguf"])
                .pick_file()
                .await;
            let Some(file) = picked else {
                return;
            };
            let path = file.path().to_path_buf();
            let join = tokio.spawn(async move { speech.link_local_model(&model_id, &path).await });
            let res = join.await;
            let _ = this.update(cx, |wb, cx| {
                wb.speech_state.action_task = None;
                match res {
                    Ok(Ok(snap)) => {
                        wb.speech_state.snapshot = snap;
                        wb.notify_speech_settings_view(cx);
                        wb.push_speech_notice(
                            locale::text(
                                "Local GGUF speech model linked.",
                                "已成功链接本地 GGUF 语音模型。",
                                "已成功連結本機 GGUF 語音模型。",
                            ),
                            false,
                            cx,
                        );
                    }
                    Ok(Err(err)) => {
                        wb.push_speech_notice(err.to_string(), true, cx);
                    }
                    Err(_) => {}
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn delete_speech_model(&mut self, model_id: String, cx: &mut Context<Self>) {
        let Some(runtime) = self.local_authority() else {
            return;
        };
        let speech = runtime.speech();
        let tokio = gpui_tokio::Tokio::handle(cx);
        tokio.spawn(async move {
            let _ = speech.delete_model(&model_id).await;
        });
    }

    pub(super) fn unload_speech_worker(&mut self, cx: &mut Context<Self>) {
        let Some(runtime) = self.local_authority() else {
            return;
        };
        let speech = runtime.speech();
        let tokio = gpui_tokio::Tokio::handle(cx);
        tokio.spawn(async move {
            let _ = speech.unload_worker().await;
        });
    }

    pub(super) fn refresh_speech_status(&mut self, cx: &mut Context<Self>) {
        let Some(runtime) = self.local_authority() else {
            return;
        };
        let speech = runtime.speech();
        let tokio = gpui_tokio::Tokio::handle(cx);
        let join = tokio.spawn(async move { speech.status_snapshot().await });
        cx.spawn(async move |this, cx| {
            if let Ok(snap) = join.await {
                let _ = this.update(cx, |wb, cx| {
                    wb.speech_state.snapshot = snap;
                    wb.notify_speech_settings_view(cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn set_speech_acceleration(
        &mut self,
        acceleration: SpeechAcceleration,
        cx: &mut Context<Self>,
    ) {
        if self.ui_state.speech.acceleration != acceleration {
            self.ui_state.speech.acceleration = acceleration;
            self.ui_state.speech.normalize();
            self.queue_ui_state();
            // Unload running worker so next run respects the updated backend.
            self.unload_speech_worker(cx);
            cx.notify();
        }
    }

    pub(super) fn build_speech_runtime_meta_snapshot(&self) -> SpeechRuntimeMetaSnapshot {
        let s = &self.speech_state.snapshot;
        let models = if s.models.is_empty() {
            vibex_speech::curated_speech_models()
                .into_iter()
                .map(|entry| SpeechModelRowSnapshot {
                    id: entry.id,
                    name: entry.name,
                    description_en: entry.description_en,
                    description_zh: entry.description_zh,
                    size_bytes: entry.size_bytes,
                    license: entry.license,
                    recommended: entry.recommended,
                    installed: false,
                    linked_source: None,
                    loaded: false,
                    downloading: false,
                })
                .collect()
        } else {
            s.models
                .iter()
                .map(|m| SpeechModelRowSnapshot {
                    id: m.entry.id.clone(),
                    name: m.entry.name.clone(),
                    description_en: m.entry.description_en.clone(),
                    description_zh: m.entry.description_zh.clone(),
                    size_bytes: m.entry.size_bytes,
                    license: m.entry.license.clone(),
                    recommended: m.entry.recommended,
                    installed: m.installed,
                    linked_source: m.linked_source.clone(),
                    loaded: m.loaded,
                    downloading: m.downloading,
                })
                .collect()
        };

        SpeechRuntimeMetaSnapshot {
            runtime_installed: s.runtime_installed,
            runtime_version: if s.runtime_version.is_empty() {
                vibex_speech::TRANSCRIBE_ENGINE_VERSION.to_string()
            } else {
                s.runtime_version.clone()
            },
            runtime_supported: s.runtime_supported
                || vibex_speech::current_host_runtime_artifact().is_some(),
            vad_installed: s.vad_installed,
            loaded_model_id: s.loaded_model_id.clone(),
            loaded_backend: s.loaded_backend.clone(),
            loaded_vad: s.loaded_vad,
            cpal_input_available: s.cpal_input_available,
            default_input_device_name: s.default_input_device_name.clone(),
            download: s.download.as_ref().map(|d| SpeechDownloadSnapshot {
                model_id: d.model_id.clone(),
                stage: d.stage.clone(),
                downloaded_bytes: d.downloaded_bytes,
                total_bytes: d.total_bytes,
            }),
            models,
            last_error: s.last_error.clone(),
        }
    }

    // -----------------------------------------------------------------------
    // Project Chat Composer Voice Input Button
    // -----------------------------------------------------------------------

    pub(super) fn render_composer_speech_control(
        &mut self,
        seat: f32,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let scope = self.composer_menu_scope();
        let hover_key = format!("{COMPOSER_SPEECH_HOVER_KEY}{scope}");
        let session_id = self
            .view_session_id
            .as_ref()
            .map(|id| id.as_str().to_string());

        let is_recording = matches!(
            &self.speech_state.snapshot.dictation,
            SpeechDictationPhase::Recording {
                target: SpeechDictationTarget::ProjectComposer { .. },
                ..
            }
        );
        let is_transcribing = matches!(
            &self.speech_state.snapshot.dictation,
            SpeechDictationPhase::Transcribing {
                target: SpeechDictationTarget::ProjectComposer { .. },
            } | SpeechDictationPhase::PreparingModel {
                target: SpeechDictationTarget::ProjectComposer { .. },
                ..
            }
        );
        let download_pct = self.speech_state.snapshot.download.as_ref().map(|d| {
            d.downloaded_bytes
                .saturating_mul(100)
                .checked_div(d.total_bytes)
                .unwrap_or(0)
                .min(100) as u8
        });

        let btn_id: gpui::SharedString = format!("composer-speech-btn-{scope}").into();

        if is_recording {
            let secs = self.speech_state.elapsed_ms / 1000;
            let timer = format!("{}:{:02}", secs / 60, secs % 60);
            return Button::new(btn_id)
                .danger()
                .compact()
                .h(px(seat))
                .px_2()
                .rounded(px(seat / 2.0))
                .child(
                    h_flex()
                        .items_center()
                        .gap_1p5()
                        .child(
                            div()
                                .size(px(7.0))
                                .rounded_full()
                                .bg(cx.theme().button_danger_foreground),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_medium()
                                .text_color(cx.theme().button_danger_foreground)
                                .child(timer),
                        ),
                )
                .tooltip(locale::text(
                    "Stop voice input and transcribe",
                    "停止录音并转文字",
                    "停止錄音並轉文字",
                ))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.stop_speech_dictation(false, cx);
                }))
                .into_any_element();
        }

        if is_transcribing {
            return Button::new(btn_id)
                .ghost()
                .compact()
                .size(px(seat))
                .rounded(px(seat / 2.0))
                .loading(true)
                .disabled(true)
                .tooltip(locale::text(
                    "Transcribing speech",
                    "正在语音转文字",
                    "正在語音轉文字",
                ))
                .into_any_element();
        }

        if let Some(pct) = download_pct {
            let accent = cx.theme().info;
            return Button::new(btn_id)
                .ghost()
                .compact()
                .h(px(seat))
                .px_2()
                .rounded(px(seat / 2.0))
                .child(
                    div()
                        .text_xs()
                        .font_medium()
                        .text_color(accent)
                        .child(format!("{pct}%")),
                )
                .tooltip(locale::text(
                    "Downloading offline speech model — open Speech settings",
                    "正在下载离线语音模型 — 打开语音输入设置",
                    "正在下載離線語音模型 — 開啟語音輸入設定",
                ))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_settings_section(SettingsSection::Speech, window, cx);
                }))
                .into_any_element();
        }

        let ink = composer_instrument_ink(
            motion::hover_t(&hover_key),
            COMPOSER_ROW_INSTRUMENT_REST_INK,
            cx,
        );
        let ready = enabled && self.local_authority().is_some();

        let prewarm_id = SharedString::from(format!("{hover_key}:prewarm"));
        div()
            .id(prewarm_id)
            .flex_none()
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if *hovered {
                    this.hover_prepare_speech_model(cx);
                }
            }))
            .child(composer_instrument_hover_target(
                &hover_key,
                cx.entity_id(),
                Button::new(btn_id)
                    .ghost()
                    .compact()
                    .size(px(seat))
                    .rounded(px(seat / 2.0))
                    .p(px(0.0))
                    .child(composer_instrument_glyph(
                        Icon::default().path(COMPOSER_SPEECH_ICON),
                        COMPOSER_SURFACE_GLYPH_SIZE,
                        ink,
                    ))
                    .tooltip(locale::text("Voice input", "语音输入", "語音輸入"))
                    .disabled(!ready)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_speech_dictation(
                            SpeechDictationTarget::ProjectComposer {
                                session_id: session_id.clone(),
                            },
                            cx,
                        );
                    })),
            ))
            .into_any_element()
    }
}

/// Appends dictated text into an existing composer draft with natural CJK/ASCII spacing.
pub(super) fn append_dictated_text(existing: &str, transcript: &str) -> String {
    let addition = transcript.trim();
    if addition.is_empty() {
        return existing.to_string();
    }
    if existing.trim().is_empty() {
        return addition.to_string();
    }
    let needs_space = !existing.ends_with(char::is_whitespace)
        && existing
            .chars()
            .last()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        && addition
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric());
    if needs_space {
        format!("{existing} {addition}")
    } else {
        format!("{existing}{addition}")
    }
}
