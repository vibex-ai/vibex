//! Native Mobile Media controller bridging `MediaBackend` (`WebRemoteBackend`)
//! and an ephemeral loopback HTTP `206 Partial Content` proxy to
//! [`vibex_media_ui::render_media_workbench_with_bridge`] (`MediaHostKind::MobileVideo`,
//! `compact_mode: true`).
//!
//! Feeds a clean `http://127.0.0.1:<port>/stream/<token>/<name>` URL to UIKit
//! `AVPlayer` / Android `MediaPlayer` (`nsh_core::element::video`) so huge
//! workspace videos scrub seamlessly over LAN, pinned self-signed TLS, and
//! E2EE Relay without buffering full files into mobile RAM.

use std::{cell::Cell, rc::Rc, sync::Arc};

use futures_util::StreamExt as _;
use vibex_backend::MediaBackend;
use vibex_core::{MediaSessionId, OpenMediaSessionRequest, WorkspaceId};
use vibex_media_ui::{
    MediaBridge, MediaContentPhase, MediaHostKind, MediaTimestampNote, MediaUiCommand,
    MediaUiSnapshot, PtrEqArc,
};
use vibex_mobile_ui::{copy, screens::files::MobileMediaBridgeSlot, theme};
use vibex_nsh_ui::NshLocale;
use vibex_remote_client::RemoteMediaLoopbackProxy;

use crate::session::detach;

fn push_snapshot(bridge: &MediaBridge, state: &mut MediaUiSnapshot) {
    state.locale = NshLocale::from_shared(copy::language().locale());
    state.dark_mode = theme::background().l < 0.5;
    state.revision = state.revision.saturating_add(1);
    bridge.push_snapshot(Arc::new(state.clone()));
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_mobile_media_controller(
    media_backend: Arc<dyn MediaBackend>,
    workspace_id: WorkspaceId,
    relative_path: String,
    display_title: String,
    run_id: u64,
    file_read_run: Rc<Cell<u64>>,
    alive: Rc<Cell<bool>>,
    on_quote_to_composer: Rc<dyn Fn(String)>,
) -> MobileMediaBridgeSlot {
    let locale = NshLocale::from_shared(copy::language().locale());
    let dark_mode = theme::background().l < 0.5;

    let initial = Arc::new(MediaUiSnapshot {
        revision: 1,
        locale,
        dark_mode,
        compact_mode: true,
        host_kind: MediaHostKind::MobileVideo,
        phase: MediaContentPhase::Loading,
        display_title,
        relative_path: Some(relative_path.clone()),
        system_open_available: false,
        ..MediaUiSnapshot::default()
    });
    let (bridge, mut cmd_rx) = MediaBridge::new(initial);
    let slot = MobileMediaBridgeSlot(Arc::clone(&bridge));

    detach(async move {
        let mut state = (*bridge.latest_snapshot()).clone();
        let mut active_session: Option<MediaSessionId> = None;
        let mut active_proxy: Option<RemoteMediaLoopbackProxy> = None;
        let mut next_note_id: u64 = 1;

        async fn open_and_proxy(
            backend: &Arc<dyn MediaBackend>,
            workspace_id: &WorkspaceId,
            relative_path: &str,
        ) -> Result<
            (vibex_core::MediaDocumentSnapshot, RemoteMediaLoopbackProxy),
            vibex_backend::BackendError,
        > {
            let b = Arc::clone(backend);
            let ws = workspace_id.clone();
            let path = relative_path.to_owned();
            crate::runtime::handle()
                .spawn(async move {
                    let doc = b
                        .open_media_session(OpenMediaSessionRequest {
                            workspace_id: Some(ws),
                            path,
                        })
                        .await?;
                    let proxy = RemoteMediaLoopbackProxy::start(
                        b,
                        doc.session_id.clone(),
                        doc.stream_token.clone(),
                        &doc.title,
                        doc.mime_type.clone(),
                        doc.file_size_bytes,
                    )
                    .await
                    .map_err(|err| {
                        vibex_backend::BackendError::failed(
                            "mobile_media_proxy_bind_failed",
                            err.to_string(),
                        )
                    })?;
                    Ok((doc, proxy))
                })
                .await
                .map_err(|err| {
                    vibex_backend::BackendError::failed("mobile_media_join_error", err.to_string())
                })?
        }

        match open_and_proxy(&media_backend, &workspace_id, &relative_path).await {
            Ok((doc, proxy)) => {
                if !alive.get() || file_read_run.get() != run_id {
                    drop(proxy);
                    let close_b = Arc::clone(&media_backend);
                    let sid = doc.session_id;
                    let _ = crate::runtime::handle()
                        .spawn(async move { close_b.close_media_session(sid).await })
                        .await;
                    return;
                }
                let url = proxy.url().to_string();
                active_session = Some(doc.session_id.clone());
                active_proxy = Some(proxy);
                state.display_title = doc.title.clone();
                state.document = Some(PtrEqArc::new(doc));
                state.playback_url = Some(url);
                state.phase = MediaContentPhase::Ready;
                push_snapshot(&bridge, &mut state);
            }
            Err(err) => {
                if !alive.get() || file_read_run.get() != run_id {
                    return;
                }
                state.phase = MediaContentPhase::Error {
                    code: err.code,
                    message: err.message,
                };
                push_snapshot(&bridge, &mut state);
            }
        }

        while let Some(cmd) = cmd_rx.next().await {
            if !alive.get() || file_read_run.get() != run_id {
                break;
            }
            match cmd {
                MediaUiCommand::QuoteTimestamp {
                    start_secs,
                    end_secs,
                } => {
                    if let Some(anchor) = state.format_quote_at(start_secs, end_secs) {
                        on_quote_to_composer(anchor);
                    }
                }
                MediaUiCommand::DispatchNotesToChat => {
                    if let Some(md) = state.format_notes_for_chat() {
                        on_quote_to_composer(md);
                    }
                }
                MediaUiCommand::ToggleNotes => {
                    state.notes_open = !state.notes_open;
                    push_snapshot(&bridge, &mut state);
                }
                MediaUiCommand::AddNote { start_secs, text } => {
                    let id = next_note_id;
                    next_note_id = next_note_id.saturating_add(1);
                    state.notes.push(MediaTimestampNote {
                        id,
                        start_secs: start_secs.max(0.0),
                        end_secs: None,
                        text,
                    });
                    state.notes.sort_by(|a, b| {
                        a.start_secs
                            .partial_cmp(&b.start_secs)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    });
                    push_snapshot(&bridge, &mut state);
                }
                MediaUiCommand::RemoveNote { id } => {
                    state.notes.retain(|n| n.id != id);
                    push_snapshot(&bridge, &mut state);
                }
                MediaUiCommand::DismissNotice => {
                    state.notice = None;
                    push_snapshot(&bridge, &mut state);
                }
                MediaUiCommand::Reload => {
                    state.phase = MediaContentPhase::Loading;
                    state.playback_url = None;
                    active_proxy = None;
                    push_snapshot(&bridge, &mut state);
                    match open_and_proxy(&media_backend, &workspace_id, &relative_path).await {
                        Ok((doc, proxy)) => {
                            if let Some(prev) = active_session.replace(doc.session_id.clone()) {
                                let close_b = Arc::clone(&media_backend);
                                let _ = crate::runtime::handle()
                                    .spawn(async move { close_b.close_media_session(prev).await })
                                    .await;
                            }
                            let url = proxy.url().to_string();
                            active_proxy = Some(proxy);
                            state.document = Some(PtrEqArc::new(doc));
                            state.playback_url = Some(url);
                            state.phase = MediaContentPhase::Ready;
                        }
                        Err(err) => {
                            state.phase = MediaContentPhase::Error {
                                code: err.code,
                                message: err.message,
                            };
                        }
                    }
                    push_snapshot(&bridge, &mut state);
                }
                MediaUiCommand::OpenInSystemApp => {}
            }
        }

        drop(active_proxy);
        if let Some(sid) = active_session {
            let close_b = Arc::clone(&media_backend);
            let _ = crate::runtime::handle()
                .spawn(async move { close_b.close_media_session(sid).await })
                .await;
        }
    });

    slot
}
