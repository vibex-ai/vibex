//! Authoritative paged PDF rendering runtime for Remote Protocol v2 and Mobile thin clients.
//!
//! Reuses `vibex_content::{PdfiumEngine, PdfDocumentController, read_pdf_source}` on a single
//! lazily-spawned dedicated worker thread (PDFium's C++ bindings are single-threaded and `!Send`).
//! Every `OpenSession` enforces workspace path confinement through `WorkspaceFileService`, bounds
//! concurrent sessions (`MAX_PDF_REMOTE_SESSIONS`), evicts idle sessions after
//! `PDF_REMOTE_SESSION_IDLE_TIMEOUT_SECS`, and returns PNG-encoded page renders capped at
//! `MAX_PDF_RENDERED_PNG_BYTES`.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex as StdMutex, mpsc};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use image::ImageEncoder as _;
use tokio::sync::oneshot;
use vibex_content::{
    PdfCancellationToken, PdfDocumentController, PdfViewportRequest, PdfiumEngine, read_pdf_source,
};
use vibex_core::{
    MAX_PDF_REMOTE_SESSIONS, MAX_PDF_RENDERED_PNG_BYTES, MIN_PDF_TARGET_WIDTH_PX,
    OpenPdfSessionRequest, PDF_REMOTE_SESSION_IDLE_TIMEOUT_SECS, PdfDocumentSnapshot,
    PdfPageSizePt, PdfRenderedPage, PdfSessionId, RemotePdfAction, RenderPdfPageRequest,
    VibexError, VibexResult, WorkspaceId, clamp_pdf_target_width_px,
};
use vibex_db::{DbConnectionPool, WorkspaceRepository};
use vibex_fs::WorkspaceFileService;

const PDF_IDLE_TIMEOUT: Duration = Duration::from_secs(PDF_REMOTE_SESSION_IDLE_TIMEOUT_SECS);

enum PdfWorkerCommand {
    OpenSession {
        workspace_id: WorkspaceId,
        path: String,
        title: String,
        bytes: Vec<u8>,
        password: Option<String>,
        reply: oneshot::Sender<VibexResult<PdfDocumentSnapshot>>,
    },
    RenderPage {
        req: RenderPdfPageRequest,
        reply: oneshot::Sender<VibexResult<PdfRenderedPage>>,
    },
    CloseSession {
        session_id: PdfSessionId,
        reply: oneshot::Sender<VibexResult<()>>,
    },
}

struct ActivePdfSession {
    controller: PdfDocumentController,
    password: Option<String>,
    last_accessed: Instant,
}

pub struct PdfRuntime {
    db_pool: DbConnectionPool,
    worker: StdMutex<Option<mpsc::Sender<PdfWorkerCommand>>>,
}

impl PdfRuntime {
    pub fn new(db_pool: DbConnectionPool) -> Arc<Self> {
        Arc::new(Self {
            db_pool,
            worker: StdMutex::new(None),
        })
    }

    fn ensure_worker(&self) -> VibexResult<mpsc::Sender<PdfWorkerCommand>> {
        let mut guard = self
            .worker
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(tx) = guard.as_ref() {
            return Ok(tx.clone());
        }
        let (tx, rx) = mpsc::channel::<PdfWorkerCommand>();
        std::thread::Builder::new()
            .name("vibex-pdf-runtime".to_string())
            .spawn(move || pdf_worker_loop(rx))
            .map_err(|err| {
                VibexError::process(
                    "pdf_worker_spawn_failed",
                    format!("failed to start PDF runtime worker: {err}"),
                )
            })?;
        *guard = Some(tx.clone());
        Ok(tx)
    }

    fn resolve_and_read_workspace_pdf(
        &self,
        workspace_id: &WorkspaceId,
        rel_path: &str,
    ) -> VibexResult<(String, String, Vec<u8>)> {
        let conn = self.db_pool.open()?;
        let Some((_, workspace)) = WorkspaceRepository::get(&conn, workspace_id)? else {
            return Err(VibexError::storage(
                "workspace_not_found",
                format!("workspace {} does not exist", workspace_id.as_str()),
            ));
        };
        let fs_service = WorkspaceFileService::new(&workspace.root_path, workspace_id.clone())?;
        let resolved = fs_service.resolve_existing_path(workspace_id, rel_path)?;
        let ext = resolved
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase);
        if ext.as_deref() != Some("pdf") {
            return Err(VibexError::validation(
                "pdf_path_invalid_extension",
                "target file is not a PDF document",
            ));
        }
        let bytes = read_pdf_source(&resolved)?;
        let normalized_path = rel_path.replace('\\', "/");
        let title = Path::new(&normalized_path)
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| !name.is_empty())
            .unwrap_or(&normalized_path)
            .to_string();
        Ok((normalized_path, title, bytes))
    }

    pub async fn open_session(
        &self,
        req: OpenPdfSessionRequest,
    ) -> VibexResult<PdfDocumentSnapshot> {
        let db_pool = self.db_pool.clone();
        let workspace_id = req.workspace_id.clone();
        let req_path = req.path.clone();
        let (path, title, bytes) = tokio::task::spawn_blocking(move || {
            let helper = PdfRuntime {
                db_pool,
                worker: StdMutex::new(None),
            };
            helper.resolve_and_read_workspace_pdf(&workspace_id, &req_path)
        })
        .await
        .map_err(|err| {
            VibexError::process(
                "pdf_open_join_failed",
                format!("PDF open task failed: {err}"),
            )
        })??;

        let tx = self.ensure_worker()?;
        let (reply_tx, reply_rx) = oneshot::channel();
        tx.send(PdfWorkerCommand::OpenSession {
            workspace_id: req.workspace_id,
            path,
            title,
            bytes,
            password: req.password,
            reply: reply_tx,
        })
        .map_err(|_| {
            VibexError::process(
                "pdf_worker_unavailable",
                "PDF runtime worker stopped unexpectedly",
            )
        })?;
        reply_rx.await.map_err(|_| {
            VibexError::process(
                "pdf_worker_unavailable",
                "PDF runtime worker closed before replying",
            )
        })?
    }

    pub async fn render_page(&self, req: RenderPdfPageRequest) -> VibexResult<PdfRenderedPage> {
        let tx = self.ensure_worker()?;
        let (reply_tx, reply_rx) = oneshot::channel();
        tx.send(PdfWorkerCommand::RenderPage {
            req,
            reply: reply_tx,
        })
        .map_err(|_| {
            VibexError::process(
                "pdf_worker_unavailable",
                "PDF runtime worker stopped unexpectedly",
            )
        })?;
        reply_rx.await.map_err(|_| {
            VibexError::process(
                "pdf_worker_unavailable",
                "PDF runtime worker closed before replying",
            )
        })?
    }

    pub async fn close_session(&self, session_id: PdfSessionId) -> VibexResult<()> {
        let tx = {
            let guard = self
                .worker
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.clone()
        };
        let Some(tx) = tx else {
            return Ok(());
        };
        let (reply_tx, reply_rx) = oneshot::channel();
        if tx
            .send(PdfWorkerCommand::CloseSession {
                session_id,
                reply: reply_tx,
            })
            .is_err()
        {
            return Ok(());
        }
        reply_rx.await.unwrap_or(Ok(()))
    }

    pub async fn execute_remote_action(
        &self,
        action: RemotePdfAction,
    ) -> VibexResult<serde_json::Value> {
        match action {
            RemotePdfAction::OpenSession(req) => {
                let snapshot = self.open_session(req).await?;
                serde_json::to_value(snapshot)
                    .map_err(|err| VibexError::process("pdf_serialize_failed", err.to_string()))
            }
            RemotePdfAction::RenderPage(req) => {
                let page = self.render_page(req).await?;
                serde_json::to_value(page)
                    .map_err(|err| VibexError::process("pdf_serialize_failed", err.to_string()))
            }
            RemotePdfAction::CloseSession { session_id } => {
                self.close_session(session_id).await?;
                Ok(serde_json::json!({ "closed": true }))
            }
        }
    }
}

fn pdf_worker_loop(rx: mpsc::Receiver<PdfWorkerCommand>) {
    let mut engine: Option<PdfiumEngine> = None;
    let mut sessions: BTreeMap<PdfSessionId, ActivePdfSession> = BTreeMap::new();

    while let Ok(command) = rx.recv() {
        evict_idle_sessions(&mut sessions);
        match command {
            PdfWorkerCommand::OpenSession {
                workspace_id,
                path,
                title,
                bytes,
                password,
                reply,
            } => {
                let outcome = (|| -> VibexResult<PdfDocumentSnapshot> {
                    let eng = ensure_pdfium_engine(&mut engine)?;
                    let file_size_bytes = bytes.len() as u64;
                    let mut controller = PdfDocumentController::new();
                    let _ = controller.activate(1)?;
                    let metadata = controller.open(eng, bytes, password.as_deref(), 1)?;
                    let page_count = metadata.page_count;
                    let pages = metadata
                        .pages
                        .iter()
                        .map(|p| PdfPageSizePt {
                            page_index: p.page_index,
                            width_points: p.width_points,
                            height_points: p.height_points,
                        })
                        .collect();
                    evict_if_full(&mut sessions);
                    let session_id = PdfSessionId::new();
                    sessions.insert(
                        session_id.clone(),
                        ActivePdfSession {
                            controller,
                            password,
                            last_accessed: Instant::now(),
                        },
                    );
                    Ok(PdfDocumentSnapshot {
                        session_id,
                        workspace_id,
                        path,
                        title,
                        page_count,
                        pages,
                        file_size_bytes,
                    })
                })();
                let _ = reply.send(outcome);
            }
            PdfWorkerCommand::RenderPage { req, reply } => {
                let outcome = (|| -> VibexResult<PdfRenderedPage> {
                    let eng = ensure_pdfium_engine(&mut engine)?;
                    let session = sessions.get_mut(&req.session_id).ok_or_else(|| {
                        VibexError::conflict(
                            "pdf_session_not_found",
                            "PDF session expired or does not exist; reopen the document",
                        )
                    })?;
                    session.last_accessed = Instant::now();
                    let (page_count, page_meta) = {
                        let meta = session.controller.metadata().ok_or_else(|| {
                            VibexError::conflict("pdf_not_loaded", "PDF document is not loaded")
                        })?;
                        let page_meta = *meta.pages.get(req.page_index).ok_or_else(|| {
                            VibexError::validation(
                                "pdf_page_out_of_range",
                                format!(
                                    "requested page {} exceeds page count {}",
                                    req.page_index, meta.page_count
                                ),
                            )
                        })?;
                        (meta.page_count, page_meta)
                    };
                    if req.page_index >= page_count {
                        return Err(VibexError::validation(
                            "pdf_page_out_of_range",
                            "requested PDF page is out of range",
                        ));
                    }

                    let mut target_width = clamp_pdf_target_width_px(req.target_width_px);
                    for attempt in 0..2 {
                        let cancellation = PdfCancellationToken::default();
                        let bitmaps = session.controller.render_viewport(
                            eng,
                            session.password.as_deref(),
                            PdfViewportRequest {
                                first_visible_page: req.page_index,
                                last_visible_page: req.page_index,
                                target_width,
                            },
                            &cancellation,
                        )?;
                        let bitmap = bitmaps
                            .into_iter()
                            .find(|b| b.page_index == req.page_index)
                            .ok_or_else(|| {
                                VibexError::process(
                                    "pdf_page_render_missing",
                                    "PDF renderer did not produce the requested page",
                                )
                            })?;
                        let png_bytes = encode_rgba_png(bitmap.width, bitmap.height, &bitmap.rgba)?;
                        if png_bytes.len() <= MAX_PDF_RENDERED_PNG_BYTES {
                            return Ok(PdfRenderedPage {
                                session_id: req.session_id,
                                page_index: req.page_index,
                                width_px: bitmap.width,
                                height_px: bitmap.height,
                                page_width_pt: page_meta.width_points,
                                page_height_pt: page_meta.height_points,
                                png_bytes,
                            });
                        }
                        if attempt == 0 && target_width > MIN_PDF_TARGET_WIDTH_PX * 2 {
                            target_width = (target_width / 2).max(MIN_PDF_TARGET_WIDTH_PX);
                            continue;
                        }
                        return Err(VibexError::capability(
                            "pdf_page_payload_too_large",
                            "Rendered PDF page PNG exceeds the 4 MiB transport budget",
                        ));
                    }
                    unreachable!("PDF render loop always returns within two attempts")
                })();
                let _ = reply.send(outcome);
            }
            PdfWorkerCommand::CloseSession { session_id, reply } => {
                sessions.remove(&session_id);
                let _ = reply.send(Ok(()));
            }
        }
    }
}

fn ensure_pdfium_engine(slot: &mut Option<PdfiumEngine>) -> VibexResult<&PdfiumEngine> {
    if slot.is_none() {
        let lib_path = PdfiumEngine::discover_library_path()?;
        *slot = Some(PdfiumEngine::bind(lib_path)?);
    }
    Ok(slot.as_ref().expect("PDFium engine initialized"))
}

fn evict_idle_sessions(sessions: &mut BTreeMap<PdfSessionId, ActivePdfSession>) {
    let now = Instant::now();
    sessions.retain(|_, s| now.duration_since(s.last_accessed) <= PDF_IDLE_TIMEOUT);
}

fn evict_if_full(sessions: &mut BTreeMap<PdfSessionId, ActivePdfSession>) {
    while sessions.len() >= MAX_PDF_REMOTE_SESSIONS {
        let Some(oldest) = sessions
            .iter()
            .min_by_key(|(_, s)| s.last_accessed)
            .map(|(id, _)| id.clone())
        else {
            break;
        };
        sessions.remove(&oldest);
    }
}

fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> VibexResult<Vec<u8>> {
    let mut out = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut out);
    encoder
        .write_image(rgba, width, height, image::ExtendedColorType::Rgba8)
        .map_err(|err| {
            VibexError::process(
                "pdf_png_encode_failed",
                format!("failed to encode PDF page PNG: {err}"),
            )
        })?;
    Ok(out)
}

/// Authority-backed paged PDF RPC source for `RemoteGateway`.
pub struct PdfSource {
    pdf: Arc<std::sync::OnceLock<Arc<PdfRuntime>>>,
}

impl PdfSource {
    pub fn new() -> (Self, Arc<std::sync::OnceLock<Arc<PdfRuntime>>>) {
        let cell = Arc::new(std::sync::OnceLock::new());
        (Self { pdf: cell.clone() }, cell)
    }

    fn runtime(&self) -> VibexResult<Arc<PdfRuntime>> {
        self.pdf.get().cloned().ok_or_else(|| {
            VibexError::capability(
                "pdf_unavailable",
                "Paged PDF runtime is not initialized on this service",
            )
        })
    }
}

#[async_trait]
impl vibex_remote::RemotePdfSource for PdfSource {
    async fn execute(&self, action: RemotePdfAction) -> VibexResult<serde_json::Value> {
        let runtime = self.runtime()?;
        runtime.execute_remote_action(action).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn pdf_runtime_rejects_traversal_non_pdf_and_unknown_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("vibex.db");
        let ws_root = dir.path().join("ws");
        std::fs::create_dir_all(&ws_root).unwrap();
        std::fs::write(ws_root.join("notes.txt"), "not a pdf").unwrap();

        let mut conn = vibex_db::open_database(&db_path).unwrap();
        vibex_db::apply_migrations(&mut conn).unwrap();
        let (_, workspace) = vibex_db::WorkspaceRepository::ensure(
            &conn,
            &ws_root,
            vibex_core::WorkspaceMode::CurrentCheckout,
        )
        .unwrap();
        let pool = DbConnectionPool::new(db_path);
        let runtime = PdfRuntime::new(pool);

        // Traversal outside workspace fails closed before touching PDFium.
        let traversal = runtime
            .open_session(OpenPdfSessionRequest {
                workspace_id: workspace.id.clone(),
                path: "../secret.pdf".into(),
                password: None,
            })
            .await
            .unwrap_err();
        assert_eq!(traversal.code, "path_traversal_rejected");

        // Non-PDF extension fails closed.
        let non_pdf = runtime
            .open_session(OpenPdfSessionRequest {
                workspace_id: workspace.id.clone(),
                path: "notes.txt".into(),
                password: None,
            })
            .await
            .unwrap_err();
        assert_eq!(non_pdf.code, "pdf_path_invalid_extension");

        // Close on an unknown session before worker spawn succeeds idempotently.
        runtime
            .close_session(PdfSessionId("pdf_missing".into()))
            .await
            .unwrap();

        // PNG encoder round-trips a synthetic 2x2 RGBA bitmap cleanly.
        let png = encode_rgba_png(2, 2, &[255; 16]).unwrap();
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
    }
}
