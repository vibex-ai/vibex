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
    ActiveTheme as _, Disableable as _, StyledExt as _,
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

/// Workbench-owned reactive mirror of [`vibex_speech::SpeechService`].
#[derive(Default)]
pub(super) struct DesktopSpeechState {
    pub(super) service: Option<Arc<vibex_speech::SpeechService>>,
    pub(super) snapshot: SpeechStatusSnapshot,
    pub(super) level: f32,
    pub(super) elapsed_ms: u64,
    pub(super) pending_live_model_download: Option<String>,
    pub(super) event_task: Option<Task<()>>,
    pub(super) action_task: Option<Task<()>>,
    pub(super) remote_stt_proxy: Option<(String, u16, String, RemoteSpeechProxyAbort)>,
}

pub(super) struct RemoteSpeechProxyAbort(tokio::task::JoinHandle<()>);

impl Drop for RemoteSpeechProxyAbort {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl VibexWorkbench {
    /// Returns whether this desktop client can run local microphone dictation
    /// (independent of whether the active authority is local or remote).
    pub(super) fn has_local_speech_service(&self) -> bool {
        self.speech_state.service.is_some() || self.runtime.is_some() || self.config.is_some()
    }

    /// Lazily resolves the desktop client's local [`vibex_speech::SpeechService`]
    /// and ensures its event pump is running. Microphone capture and local
    /// offline transcription always belong to the machine in front of the user,
    /// so this works identically while driving a remote runtime.
    pub(super) fn ensure_local_speech_service(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<Arc<vibex_speech::SpeechService>> {
        if let Some(service) = self.speech_state.service.clone() {
            if self.speech_state.event_task.is_none() {
                self.start_speech_event_pump_for_service(Arc::clone(&service), cx);
            }
            return Some(service);
        }
        let service = if let Some(runtime) = self.runtime.as_ref() {
            runtime.speech()
        } else {
            let config = self.config.as_ref()?;
            vibex_speech::SpeechService::new(&config.home_dir)
        };
        self.start_speech_event_pump_for_service(Arc::clone(&service), cx);
        Some(service)
    }

    /// Subscribes the desktop UI to the local runtime's global [`SpeechService`]
    /// and fetches the initial offline model & microphone status snapshot.
    pub(super) fn start_speech_event_pump(
        &mut self,
        runtime: Arc<DesktopRuntime>,
        cx: &mut Context<Self>,
    ) {
        self.start_speech_event_pump_for_service(runtime.speech(), cx);
    }

    fn start_speech_event_pump_for_service(
        &mut self,
        speech: Arc<vibex_speech::SpeechService>,
        cx: &mut Context<Self>,
    ) {
        self.speech_state.service = Some(Arc::clone(&speech));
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
        let Some(speech) = self.ensure_local_speech_service(cx) else {
            return;
        };
        let model_id = if self.ui_state.speech.builtin_model_id.trim().is_empty() {
            DEFAULT_SPEECH_BUILTIN_MODEL_ID.to_string()
        } else {
            self.ui_state.speech.builtin_model_id.clone()
        };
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

        let Some(speech) = self.ensure_local_speech_service(cx) else {
            self.push_speech_notice(
                locale::text(
                    "Local microphone dictation service is not ready yet.",
                    "本机语音听写服务尚未就绪，暂时无法启动语音输入。",
                    "本機語音聽寫服務尚未就緒，暫時無法啟動語音輸入。",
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

        let source = match self.resolve_client_speech_transcription_source(cx) {
            Ok(Some(src)) => src,
            Ok(None) => return,
            Err(err) => {
                self.push_speech_notice(err, true, cx);
                return;
            }
        };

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

    fn resolve_client_speech_transcription_source(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Result<Option<vibex_speech::SpeechTranscriptionSource>, String> {
        let state = self.ui_state.speech.clone();
        if !state.enabled {
            return Ok(None);
        }
        match state.stt_source {
            SpeechSttSource::Off => Ok(None),
            SpeechSttSource::Builtin => {
                Ok(Some(vibex_speech::SpeechTranscriptionSource::Builtin {
                    model_id: state.builtin_model_id.clone(),
                    acceleration: state.acceleration,
                    idle_unload_secs: state.idle_unload_secs,
                    language: state.language.clone(),
                }))
            }
            SpeechSttSource::LocalLoopback => {
                Ok(Some(vibex_speech::SpeechTranscriptionSource::HttpEndpoint(
                    vibex_realtime::ComposedSttEndpoint {
                        base_url: state.local_base_url.clone(),
                        model: "whisper-1".to_string(),
                        language: state.language.clone(),
                        bearer_token: None,
                        local_loopback_only: true,
                        timeout: std::time::Duration::from_secs(30),
                    },
                )))
            }
            SpeechSttSource::Provider => {
                if let Some(runtime) = self.local_authority().or_else(|| self.runtime.clone())
                    && let Ok(resolved) = runtime.resolve_speech_transcription_source(&state)
                {
                    return Ok(resolved);
                }
                if self.remote_client.is_some()
                    && let Some(proxy_endpoint) =
                        self.ensure_remote_speech_stt_loopback_proxy(&state, cx)
                {
                    return Ok(Some(vibex_speech::SpeechTranscriptionSource::HttpEndpoint(
                        proxy_endpoint,
                    )));
                }
                Err(locale::text(
                    "Provider STT requires a configured Provider Profile on this machine or the connected remote runtime. You can also switch Speech to Built-in offline.",
                    "本机与当前远程实例均未配置可用的语音识别服务商，也可在语音设置中切换为「内置离线模型」。",
                    "本機與目前遠端執行階段均未設定可用的語音辨識服務商，也可在語音設定中切換為「內建離線模型」。",
                )
                .to_string())
            }
        }
    }

    /// Starts or reuses a loopback `/v1/audio/transcriptions` bridge that
    /// forwards recorded dictation WAV audio over Remote v2 to the active
    /// remote runtime's configured Provider Profile without exposing secrets.
    fn ensure_remote_speech_stt_loopback_proxy(
        &mut self,
        state: &vibex_desktop_model::SpeechUiState,
        cx: &mut Context<Self>,
    ) -> Option<vibex_realtime::ComposedSttEndpoint> {
        let client = self.remote_client.as_ref()?.clone();
        if !gpui_tokio::Tokio::initialized(cx) {
            return None;
        }
        let language_opt = {
            let trimmed = state.language.as_deref().unwrap_or("").trim();
            (!trimmed.is_empty() && trimmed != "auto").then(|| trimmed.to_string())
        };
        if let Some((rt_id, port, token, _)) = self.speech_state.remote_stt_proxy.as_ref()
            && rt_id == &client.runtime_id
        {
            return Some(vibex_realtime::ComposedSttEndpoint {
                base_url: format!("http://127.0.0.1:{port}/v1"),
                model: state.provider_model.clone(),
                language: language_opt,
                bearer_token: Some(token.clone()),
                local_loopback_only: true,
                timeout: std::time::Duration::from_secs(35),
            });
        }
        let std_listener = std::net::TcpListener::bind(("127.0.0.1", 0)).ok()?;
        std_listener.set_nonblocking(true).ok()?;
        let port = std_listener.local_addr().ok()?.port();
        let token = vibex_core::RequestId::new().as_str().to_string();
        let expected_auth = format!("Bearer {token}");
        let backend = client.backend.facade();
        let provider_profile_id = state.provider_profile_id.clone();
        let fallback_lang = state.language.clone().unwrap_or_else(|| "auto".to_string());
        let fallback_model = state.provider_model.clone();
        let tokio = gpui_tokio::Tokio::handle(cx);
        let join = tokio.spawn(async move {
            use base64::Engine as _;
            use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
            let Ok(listener) = tokio::net::TcpListener::from_std(std_listener) else {
                return;
            };
            while let Ok((mut stream, _)) = listener.accept().await {
                let backend = backend.clone();
                let expected_auth = expected_auth.clone();
                let provider_profile_id = provider_profile_id.clone();
                let fallback_lang = fallback_lang.clone();
                let fallback_model = fallback_model.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::with_capacity(64 * 1024);
                    let mut chunk = [0u8; 16 * 1024];
                    let mut header_end = None;
                    let mut content_len = 0usize;
                    loop {
                        let Ok(n) = stream.read(&mut chunk).await else {
                            return;
                        };
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        if buf.len() > 26 * 1024 * 1024 {
                            return;
                        }
                        if header_end.is_none()
                            && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                        {
                            let end = pos + 4;
                            header_end = Some(end);
                            let head_str = String::from_utf8_lossy(&buf[..end]);
                            let authed = head_str.lines().any(|line| {
                                line.to_ascii_lowercase().starts_with("authorization:")
                                    && line[14..].trim() == expected_auth
                            });
                            if !authed {
                                let _ = stream
                                    .write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n")
                                    .await;
                                return;
                            }
                            for line in head_str.lines() {
                                if line.to_ascii_lowercase().starts_with("content-length:") {
                                    content_len = line[15..].trim().parse().unwrap_or(0);
                                }
                            }
                        }
                        if let Some(end) = header_end
                            && buf.len() >= end + content_len
                        {
                            break;
                        }
                    }
                    let Some(end) = header_end else {
                        return;
                    };
                    let body = &buf[end..(end + content_len).min(buf.len())];
                    let Some(wav_start) = body.windows(4).position(|w| w == b"RIFF") else {
                        let _ = stream
                            .write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n")
                            .await;
                        return;
                    };
                    let wav_slice = if wav_start + 8 <= body.len() {
                        let riff_size = u32::from_le_bytes([
                            body[wav_start + 4],
                            body[wav_start + 5],
                            body[wav_start + 6],
                            body[wav_start + 7],
                        ]) as usize;
                        let total = (riff_size + 8).min(body.len() - wav_start);
                        &body[wav_start..wav_start + total]
                    } else {
                        &body[wav_start..]
                    };
                    let wav_base64 = base64::engine::general_purpose::STANDARD.encode(wav_slice);
                    match backend
                        .management()
                        .transcribe_audio(vibex_core::TranscribeAudioRequest {
                            wav_base64,
                            model: Some(fallback_model),
                            language: fallback_lang,
                            provider_profile_id,
                        })
                        .await
                    {
                        Ok(resp) => {
                            let json = serde_json::json!({ "text": resp.text }).to_string();
                            let reply = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                json.len(),
                                json
                            );
                            let _ = stream.write_all(reply.as_bytes()).await;
                        }
                        Err(err) => {
                            let json = serde_json::json!({ "error": err.message }).to_string();
                            let reply = format!(
                                "HTTP/1.1 502 Bad Gateway\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                json.len(),
                                json
                            );
                            let _ = stream.write_all(reply.as_bytes()).await;
                        }
                    }
                });
            }
        });
        self.speech_state.remote_stt_proxy = Some((
            client.runtime_id,
            port,
            token.clone(),
            RemoteSpeechProxyAbort(join),
        ));
        Some(vibex_realtime::ComposedSttEndpoint {
            base_url: format!("http://127.0.0.1:{port}/v1"),
            model: state.provider_model.clone(),
            language: language_opt,
            bearer_token: Some(token),
            local_loopback_only: true,
            timeout: std::time::Duration::from_secs(35),
        })
    }

    pub(super) fn stop_speech_dictation(&mut self, auto_send: bool, cx: &mut Context<Self>) {
        let Some(speech) = self.ensure_local_speech_service(cx) else {
            return;
        };
        let tokio = gpui_tokio::Tokio::handle(cx);
        tokio.spawn(async move {
            let _ = speech.stop_dictation(auto_send).await;
        });
    }

    pub(super) fn cancel_speech_dictation(&mut self, cx: &mut Context<Self>) {
        let Some(speech) = self.ensure_local_speech_service(cx) else {
            return;
        };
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
        let Some(speech) = self.ensure_local_speech_service(cx) else {
            return;
        };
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
        let Some(speech) = self.ensure_local_speech_service(cx) else {
            return;
        };
        let tokio = gpui_tokio::Tokio::handle(cx);
        tokio.spawn(async move {
            let _ = speech.start_model_download(model_id).await;
        });
    }

    pub(super) fn cancel_speech_download(&mut self, cx: &mut Context<Self>) {
        let Some(speech) = self.ensure_local_speech_service(cx) else {
            return;
        };
        let tokio = gpui_tokio::Tokio::handle(cx);
        tokio.spawn(async move {
            let _ = speech.cancel_download().await;
        });
    }

    pub(super) fn link_speech_local_model(&mut self, model_id: String, cx: &mut Context<Self>) {
        let Some(speech) = self.ensure_local_speech_service(cx) else {
            return;
        };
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
        let Some(speech) = self.ensure_local_speech_service(cx) else {
            return;
        };
        let tokio = gpui_tokio::Tokio::handle(cx);
        tokio.spawn(async move {
            let _ = speech.delete_model(&model_id).await;
        });
    }

    pub(super) fn unload_speech_worker(&mut self, cx: &mut Context<Self>) {
        let Some(speech) = self.ensure_local_speech_service(cx) else {
            return;
        };
        let tokio = gpui_tokio::Tokio::handle(cx);
        tokio.spawn(async move {
            let _ = speech.unload_worker().await;
        });
    }

    pub(super) fn refresh_speech_status(&mut self, cx: &mut Context<Self>) {
        let Some(speech) = self.ensure_local_speech_service(cx) else {
            return;
        };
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
        let ready = enabled && self.has_local_speech_service();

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
                        crate::animated_icon::AnimatedIcon::new(
                            crate::animated_icon::AnimatedIconKind::AudioLines,
                            if ready {
                                motion::icon_hover_t(&hover_key)
                            } else {
                                0.0
                            },
                        ),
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
