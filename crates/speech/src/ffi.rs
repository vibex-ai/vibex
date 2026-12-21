//! Dynamic C-ABI bindings to `transcribe.cpp` v0.6.0 (`libtranscribe`) and
//! Silero VAD v6.2 (`include/transcribe/vad.h`) via `libloading`.
//!
//! Only loaded inside the isolated `--speech-worker` subprocess so any native
//! library fault or `SIGKILL` during cancel/unload never affects the UI host.

#![allow(unsafe_code)]

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::Path;

use libloading::Library;
use vibex_desktop_model::SpeechAcceleration;

use crate::{SpeechError, SpeechResult};

const TRANSCRIBE_OK: c_int = 0;
const TRANSCRIBE_ERR_BACKEND: c_int = 8;

const TRANSCRIBE_BACKEND_AUTO: c_int = 0;
const TRANSCRIBE_BACKEND_CPU: c_int = 1;

const MAX_CHUNK_SAMPLES: usize = 16_000 * 28; // 28 s bounded chunk for non-streaming models

#[repr(C)]
struct TranscribeModel {
    _private: [u8; 0],
}

#[repr(C)]
struct TranscribeSession {
    _private: [u8; 0],
}

#[repr(C)]
struct TranscribeVadSession {
    _private: [u8; 0],
}

#[repr(C)]
struct TranscribeModelLoadParams {
    struct_size: u64,
    backend: c_int,
    device: *mut c_void,
    no_mmap: bool,
    metadata_only: bool,
}

#[repr(C)]
struct TranscribeSessionParams {
    struct_size: u64,
    n_threads: c_int,
    kv_type: c_int,
    n_ctx: i32,
}

#[repr(C)]
struct TranscribeRunParams {
    struct_size: u64,
    task: c_int,
    timestamps: c_int,
    pnc: c_int,
    itn: c_int,
    diarize: c_int,
    language: *const c_char,
    target_language: *const c_char,
    keep_special_tags: bool,
    family: *const c_void,
    spec_k_drafts: i32,
    vocabulary: *const *const c_char,
    n_vocabulary: i32,
    prompt: *const c_char,
    prefix: *const c_char,
    transcript_style: c_int,
}

#[repr(C)]
struct TranscribeVadInfo {
    struct_size: u64,
    sample_rate: i32,
    frame_samples: i32,
}

#[repr(C)]
struct TranscribeVadSessionParams {
    struct_size: u64,
    n_threads: i32,
}

#[repr(C)]
struct TranscribeVadParams {
    struct_size: u64,
    threshold: f64,
    neg_threshold: f64,
    min_speech_ms: i32,
    min_silence_ms: i32,
    speech_pad_ms: i32,
    max_speech_ms: i32,
}

#[repr(C)]
struct TranscribeVadResult {
    struct_size: u64,
    n_probs: i32,
    first_frame: i64,
    n_segments: i32,
}

#[repr(C)]
struct TranscribeVadSegment {
    struct_size: u64,
    start_sample: i64,
    end_sample: i64,
}

type FnStatusString = unsafe extern "C" fn(c_int) -> *const c_char;
type FnInitBackends = unsafe extern "C" fn(*const c_char) -> c_int;
type FnModelLoadParamsInit = unsafe extern "C" fn(*mut TranscribeModelLoadParams);
type FnSessionParamsInit = unsafe extern "C" fn(*mut TranscribeSessionParams);
type FnRunParamsInit = unsafe extern "C" fn(*mut TranscribeRunParams);
type FnOpen = unsafe extern "C" fn(
    *const c_char,
    *const TranscribeModelLoadParams,
    *const TranscribeSessionParams,
    *mut *mut TranscribeSession,
) -> c_int;
type FnSessionFree = unsafe extern "C" fn(*mut TranscribeSession);
type FnGetModel = unsafe extern "C" fn(*const TranscribeSession) -> *const TranscribeModel;
type FnModelBackend = unsafe extern "C" fn(*const TranscribeModel) -> *const c_char;
type FnModelLoadFile = unsafe extern "C" fn(
    *const c_char,
    *const TranscribeModelLoadParams,
    *mut *mut TranscribeModel,
) -> c_int;
type FnModelFree = unsafe extern "C" fn(*mut TranscribeModel);
type FnRun = unsafe extern "C" fn(
    *mut TranscribeSession,
    *const f32,
    c_int,
    *const TranscribeRunParams,
) -> c_int;
type FnFullText = unsafe extern "C" fn(*const TranscribeSession) -> *const c_char;
type FnDetectedLanguage = unsafe extern "C" fn(*const TranscribeSession) -> *const c_char;

type FnVadInfoInit = unsafe extern "C" fn(*mut TranscribeVadInfo);
type FnVadSessionParamsInit = unsafe extern "C" fn(*mut TranscribeVadSessionParams);
type FnVadParamsInit = unsafe extern "C" fn(*mut TranscribeVadParams);
type FnVadResultInit = unsafe extern "C" fn(*mut TranscribeVadResult);
type FnVadSegmentInit = unsafe extern "C" fn(*mut TranscribeVadSegment);
type FnVadGetInfo = unsafe extern "C" fn(*const TranscribeModel, *mut TranscribeVadInfo) -> c_int;
type FnVadSessionInit = unsafe extern "C" fn(
    *mut TranscribeModel,
    *const TranscribeVadSessionParams,
    *mut *mut TranscribeVadSession,
) -> c_int;
type FnVadSessionFree = unsafe extern "C" fn(*mut TranscribeVadSession);
type FnVadRun = unsafe extern "C" fn(
    *mut TranscribeVadSession,
    *const f32,
    c_int,
    *const TranscribeVadParams,
) -> c_int;
type FnVadStreamFeed = unsafe extern "C" fn(*mut TranscribeVadSession, *const f32, c_int) -> c_int;
type FnVadStreamReset = unsafe extern "C" fn(*mut TranscribeVadSession);
type FnVadGetResult =
    unsafe extern "C" fn(*const TranscribeVadSession, *mut TranscribeVadResult) -> c_int;
type FnVadProbs = unsafe extern "C" fn(*const TranscribeVadSession) -> *const f32;
type FnVadGetSegment =
    unsafe extern "C" fn(*const TranscribeVadSession, c_int, *mut TranscribeVadSegment) -> c_int;

struct VadSymbols {
    info_init: FnVadInfoInit,
    session_params_init: FnVadSessionParamsInit,
    params_init: FnVadParamsInit,
    result_init: FnVadResultInit,
    segment_init: FnVadSegmentInit,
    get_info: FnVadGetInfo,
    session_init: FnVadSessionInit,
    session_free: FnVadSessionFree,
    run: FnVadRun,
    stream_feed: FnVadStreamFeed,
    stream_reset: FnVadStreamReset,
    get_result: FnVadGetResult,
    probs: FnVadProbs,
    get_segment: FnVadGetSegment,
}

/// Output of one offline transcription pass inside the isolated worker.
#[derive(Debug, Clone)]
pub struct TranscribeOutput {
    pub text: String,
    pub detected_language: Option<String>,
    pub speech_detected: bool,
}

/// Loaded `libtranscribe` ASR session + optional Silero VAD session.
pub struct TranscribeEngine {
    _lib: Library,
    status_string: FnStatusString,
    run_params_init: FnRunParamsInit,
    run: FnRun,
    full_text: FnFullText,
    detected_language: FnDetectedLanguage,
    session_free: FnSessionFree,
    model_free: FnModelFree,
    asr_session: *mut TranscribeSession,
    vad_syms: Option<VadSymbols>,
    vad_model: *mut TranscribeModel,
    vad_session: *mut TranscribeVadSession,
    backend_used: String,
}

impl TranscribeEngine {
    /// Loads `libtranscribe` from `library_path`, registers sibling `ggml` backends
    /// from `artifact_dir`, opens the ASR model (auto-retrying on CPU if GPU fails),
    /// and optionally loads Silero VAD v6.2 on CPU with 1 thread.
    pub fn load(
        artifact_dir: &Path,
        library_path: &Path,
        model_path: &Path,
        vad_path: Option<&Path>,
        acceleration: SpeechAcceleration,
    ) -> SpeechResult<Self> {
        let lib = unsafe { Library::new(library_path) }.map_err(|e| {
            SpeechError::Runtime(format!(
                "failed to load transcribe library `{}`: {e}",
                library_path.display()
            ))
        })?;

        let status_string: FnStatusString = resolve_symbol(&lib, b"transcribe_status_string\0")?;
        let init_backends: FnInitBackends = resolve_symbol(&lib, b"transcribe_init_backends\0")?;
        let model_load_params_init: FnModelLoadParamsInit =
            resolve_symbol(&lib, b"transcribe_model_load_params_init\0")?;
        let session_params_init: FnSessionParamsInit =
            resolve_symbol(&lib, b"transcribe_session_params_init\0")?;
        let run_params_init: FnRunParamsInit =
            resolve_symbol(&lib, b"transcribe_run_params_init\0")?;
        let open_fn: FnOpen = resolve_symbol(&lib, b"transcribe_open\0")?;
        let session_free: FnSessionFree = resolve_symbol(&lib, b"transcribe_session_free\0")?;
        let get_model: FnGetModel = resolve_symbol(&lib, b"transcribe_get_model\0")?;
        let model_backend: FnModelBackend = resolve_symbol(&lib, b"transcribe_model_backend\0")?;
        let model_load_file: FnModelLoadFile =
            resolve_symbol(&lib, b"transcribe_model_load_file\0")?;
        let model_free: FnModelFree = resolve_symbol(&lib, b"transcribe_model_free\0")?;
        let run: FnRun = resolve_symbol(&lib, b"transcribe_run\0")?;
        let full_text: FnFullText = resolve_symbol(&lib, b"transcribe_full_text\0")?;
        let detected_language: FnDetectedLanguage =
            resolve_symbol(&lib, b"transcribe_detected_language\0")?;

        let artifact_c = path_to_cstring(artifact_dir)?;
        let rc = unsafe { init_backends(artifact_c.as_ptr()) };
        if rc != TRANSCRIBE_OK {
            tracing::warn!(
                status = rc,
                detail = %c_status_text(status_string, rc),
                "transcribe_init_backends returned non-OK; continuing with built-in backends"
            );
        }

        let threads = recommended_cpu_threads();
        let mut session_params: TranscribeSessionParams = unsafe { std::mem::zeroed() };
        unsafe { session_params_init(&mut session_params) };
        session_params.n_threads = threads;

        let model_c = path_to_cstring(model_path)?;
        let mut load_params: TranscribeModelLoadParams = unsafe { std::mem::zeroed() };
        unsafe { model_load_params_init(&mut load_params) };
        load_params.backend = match acceleration {
            SpeechAcceleration::Auto => TRANSCRIBE_BACKEND_AUTO,
            SpeechAcceleration::Cpu => TRANSCRIBE_BACKEND_CPU,
        };

        let mut asr_session: *mut TranscribeSession = std::ptr::null_mut();
        let mut open_rc = unsafe {
            open_fn(
                model_c.as_ptr(),
                &load_params,
                &session_params,
                &mut asr_session,
            )
        };
        if open_rc == TRANSCRIBE_ERR_BACKEND && acceleration == SpeechAcceleration::Auto {
            tracing::warn!(
                "GPU acceleration failed to load speech model; retrying automatically on CPU"
            );
            load_params.backend = TRANSCRIBE_BACKEND_CPU;
            asr_session = std::ptr::null_mut();
            open_rc = unsafe {
                open_fn(
                    model_c.as_ptr(),
                    &load_params,
                    &session_params,
                    &mut asr_session,
                )
            };
        }
        if open_rc != TRANSCRIBE_OK || asr_session.is_null() {
            return Err(SpeechError::Runtime(format!(
                "transcribe_open failed ({open_rc}): {}",
                c_status_text(status_string, open_rc)
            )));
        }

        let backend_used = unsafe {
            let model_ptr = get_model(asr_session);
            if model_ptr.is_null() {
                "unknown".to_string()
            } else {
                let raw = model_backend(model_ptr);
                if raw.is_null() {
                    "cpu".to_string()
                } else {
                    CStr::from_ptr(raw).to_string_lossy().into_owned()
                }
            }
        };

        let mut vad_syms = load_vad_symbols(&lib);
        let mut vad_model: *mut TranscribeModel = std::ptr::null_mut();
        let mut vad_session: *mut TranscribeVadSession = std::ptr::null_mut();
        if let (Some(vpath), Some(vsyms)) = (vad_path, vad_syms.as_ref()) {
            match open_silero_vad(
                vpath,
                model_load_params_init,
                model_load_file,
                model_free,
                vsyms,
            ) {
                Ok((m, s)) => {
                    vad_model = m;
                    vad_session = s;
                }
                Err(err) => {
                    tracing::warn!(error = %err, "Silero VAD failed to load; degrading to raw audio");
                    vad_syms = None;
                }
            }
        }

        Ok(Self {
            _lib: lib,
            status_string,
            run_params_init,
            run,
            full_text,
            detected_language,
            session_free,
            model_free,
            asr_session,
            vad_syms,
            vad_model,
            vad_session,
            backend_used,
        })
    }

    pub fn backend_used(&self) -> &str {
        &self.backend_used
    }

    pub fn has_vad(&self) -> bool {
        !self.vad_session.is_null() && self.vad_syms.is_some()
    }

    /// Feeds 16 kHz mono `i16` PCM into streaming Silero VAD and returns per-frame
    /// speech probabilities (`0.0..=1.0`, one per 512-sample / 32 ms frame).
    pub fn vad_feed_i16(&mut self, pcm_16k: &[i16]) -> SpeechResult<Vec<f32>> {
        let Some(vsyms) = self.vad_syms.as_ref() else {
            return Ok(Vec::new());
        };
        if self.vad_session.is_null() || pcm_16k.is_empty() {
            return Ok(Vec::new());
        }
        let samples: Vec<f32> = pcm_16k.iter().map(|&s| f32::from(s) / 32768.0).collect();
        let rc = unsafe {
            (vsyms.stream_feed)(self.vad_session, samples.as_ptr(), samples.len() as c_int)
        };
        if rc != TRANSCRIBE_OK {
            return Err(SpeechError::Runtime(format!(
                "transcribe_vad_stream_feed failed ({rc}): {}",
                c_status_text(self.status_string, rc)
            )));
        }
        let mut res: TranscribeVadResult = unsafe { std::mem::zeroed() };
        unsafe { (vsyms.result_init)(&mut res) };
        let res_rc = unsafe { (vsyms.get_result)(self.vad_session, &mut res) };
        if res_rc != TRANSCRIBE_OK || res.n_probs <= 0 {
            return Ok(Vec::new());
        }
        let ptr = unsafe { (vsyms.probs)(self.vad_session) };
        if ptr.is_null() {
            return Ok(Vec::new());
        }
        let slice = unsafe { std::slice::from_raw_parts(ptr, res.n_probs as usize) };
        Ok(slice.to_vec())
    }

    pub fn vad_reset(&mut self) {
        if let Some(vsyms) = self.vad_syms.as_ref()
            && !self.vad_session.is_null()
        {
            unsafe { (vsyms.stream_reset)(self.vad_session) };
        }
    }

    /// Transcribes 16 kHz mono `i16` PCM audio, optionally filtering silence and
    /// splitting long audio cleanly at natural Silero VAD pauses.
    pub fn transcribe_i16(
        &mut self,
        pcm_16k: &[i16],
        language: Option<&str>,
        use_vad: bool,
    ) -> SpeechResult<TranscribeOutput> {
        if pcm_16k.is_empty() {
            return Ok(TranscribeOutput {
                text: String::new(),
                detected_language: None,
                speech_detected: false,
            });
        }
        let samples: Vec<f32> = pcm_16k.iter().map(|&s| f32::from(s) / 32768.0).collect();

        // Build speech chunks via Silero VAD when available, gracefully falling back
        // to bounded raw chunks if VAD is unavailable or fails.
        let chunks: Vec<&[f32]> = if use_vad && self.has_vad() {
            match self.extract_vad_segments(&samples) {
                Ok(segs) if segs.is_empty() => {
                    return Ok(TranscribeOutput {
                        text: String::new(),
                        detected_language: None,
                        speech_detected: false,
                    });
                }
                Ok(segs) => group_vad_segments_into_slices(&samples, &segs),
                Err(err) => {
                    tracing::warn!(error = %err, "Silero VAD pass failed; transcribing raw audio");
                    samples.chunks(MAX_CHUNK_SAMPLES).collect()
                }
            }
        } else {
            samples.chunks(MAX_CHUNK_SAMPLES).collect()
        };

        let lang_c = language
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(CString::new)
            .transpose()
            .map_err(|_| SpeechError::InvalidConfig("language contains NUL byte".to_string()))?;

        let mut parts = Vec::new();
        let mut detected_language = None;
        for chunk in chunks {
            if chunk.is_empty() {
                continue;
            }
            let mut run_params: TranscribeRunParams = unsafe { std::mem::zeroed() };
            unsafe { (self.run_params_init)(&mut run_params) };
            if let Some(ref lc) = lang_c {
                run_params.language = lc.as_ptr();
            }
            let rc = unsafe {
                (self.run)(
                    self.asr_session,
                    chunk.as_ptr(),
                    chunk.len() as c_int,
                    &run_params,
                )
            };
            if rc != TRANSCRIBE_OK {
                return Err(SpeechError::Runtime(format!(
                    "transcribe_run failed ({rc}): {}",
                    c_status_text(self.status_string, rc)
                )));
            }
            let text_raw = unsafe { (self.full_text)(self.asr_session) };
            if !text_raw.is_null() {
                let text = unsafe { CStr::from_ptr(text_raw) }
                    .to_string_lossy()
                    .trim()
                    .to_string();
                if !text.is_empty() {
                    parts.push(text);
                }
            }
            if detected_language.is_none() {
                let dl_raw = unsafe { (self.detected_language)(self.asr_session) };
                if !dl_raw.is_null() {
                    let dl = unsafe { CStr::from_ptr(dl_raw) }
                        .to_string_lossy()
                        .trim()
                        .to_string();
                    if !dl.is_empty() {
                        detected_language = Some(dl);
                    }
                }
            }
        }

        let joined = join_transcript_chunks(&parts);
        let speech_detected = !joined.is_empty();
        Ok(TranscribeOutput {
            text: joined,
            detected_language,
            speech_detected,
        })
    }

    fn extract_vad_segments(&mut self, samples: &[f32]) -> SpeechResult<Vec<(usize, usize)>> {
        let Some(vsyms) = self.vad_syms.as_ref() else {
            return Ok(vec![(0, samples.len())]);
        };
        let mut params: TranscribeVadParams = unsafe { std::mem::zeroed() };
        unsafe { (vsyms.params_init)(&mut params) };
        params.threshold = 0.45;
        params.min_speech_ms = 180;
        params.min_silence_ms = 260;
        params.speech_pad_ms = 80;
        params.max_speech_ms = 28_000;

        let rc = unsafe {
            (vsyms.run)(
                self.vad_session,
                samples.as_ptr(),
                samples.len() as c_int,
                &params,
            )
        };
        if rc != TRANSCRIBE_OK {
            return Err(SpeechError::Runtime(format!(
                "transcribe_vad_run failed ({rc}): {}",
                c_status_text(self.status_string, rc)
            )));
        }

        let mut res: TranscribeVadResult = unsafe { std::mem::zeroed() };
        unsafe { (vsyms.result_init)(&mut res) };
        let res_rc = unsafe { (vsyms.get_result)(self.vad_session, &mut res) };
        if res_rc != TRANSCRIBE_OK {
            return Err(SpeechError::Runtime(format!(
                "transcribe_vad_get_result failed ({res_rc})"
            )));
        }

        let mut segments = Vec::with_capacity(res.n_segments.max(0) as usize);
        for i in 0..res.n_segments {
            let mut seg: TranscribeVadSegment = unsafe { std::mem::zeroed() };
            unsafe { (vsyms.segment_init)(&mut seg) };
            let seg_rc = unsafe { (vsyms.get_segment)(self.vad_session, i, &mut seg) };
            if seg_rc == TRANSCRIBE_OK && seg.end_sample > seg.start_sample {
                let start = (seg.start_sample.max(0) as usize).min(samples.len());
                let end = (seg.end_sample.max(0) as usize).min(samples.len());
                if end > start {
                    segments.push((start, end));
                }
            }
        }
        Ok(segments)
    }
}

impl Drop for TranscribeEngine {
    fn drop(&mut self) {
        if let Some(vsyms) = self.vad_syms.as_ref()
            && !self.vad_session.is_null()
        {
            unsafe { (vsyms.session_free)(self.vad_session) };
            self.vad_session = std::ptr::null_mut();
        }
        if !self.vad_model.is_null() {
            unsafe { (self.model_free)(self.vad_model) };
            self.vad_model = std::ptr::null_mut();
        }
        if !self.asr_session.is_null() {
            unsafe { (self.session_free)(self.asr_session) };
            self.asr_session = std::ptr::null_mut();
        }
    }
}

fn open_silero_vad(
    vad_path: &Path,
    model_load_params_init: FnModelLoadParamsInit,
    model_load_file: FnModelLoadFile,
    model_free: FnModelFree,
    vsyms: &VadSymbols,
) -> SpeechResult<(*mut TranscribeModel, *mut TranscribeVadSession)> {
    let mut load_params: TranscribeModelLoadParams = unsafe { std::mem::zeroed() };
    unsafe { model_load_params_init(&mut load_params) };
    load_params.backend = TRANSCRIBE_BACKEND_CPU;

    let path_c = path_to_cstring(vad_path)?;
    let mut model: *mut TranscribeModel = std::ptr::null_mut();
    let rc = unsafe { model_load_file(path_c.as_ptr(), &load_params, &mut model) };
    if rc != TRANSCRIBE_OK || model.is_null() {
        return Err(SpeechError::Runtime(format!(
            "failed loading Silero VAD model (status {rc})"
        )));
    }

    let mut info: TranscribeVadInfo = unsafe { std::mem::zeroed() };
    unsafe { (vsyms.info_init)(&mut info) };
    let info_rc = unsafe { (vsyms.get_info)(model, &mut info) };
    if info_rc != TRANSCRIBE_OK || info.sample_rate != 16_000 || info.frame_samples != 512 {
        unsafe { model_free(model) };
        return Err(SpeechError::Runtime(format!(
            "unexpected Silero VAD format (rate={}, frame={})",
            info.sample_rate, info.frame_samples
        )));
    }

    let mut sparams: TranscribeVadSessionParams = unsafe { std::mem::zeroed() };
    unsafe { (vsyms.session_params_init)(&mut sparams) };
    sparams.n_threads = 1;

    let mut session: *mut TranscribeVadSession = std::ptr::null_mut();
    let s_rc = unsafe { (vsyms.session_init)(model, &sparams, &mut session) };
    if s_rc != TRANSCRIBE_OK || session.is_null() {
        unsafe { model_free(model) };
        return Err(SpeechError::Runtime(format!(
            "failed creating Silero VAD session (status {s_rc})"
        )));
    }
    Ok((model, session))
}

fn load_vad_symbols(lib: &Library) -> Option<VadSymbols> {
    Some(VadSymbols {
        info_init: resolve_symbol(lib, b"transcribe_vad_info_init\0").ok()?,
        session_params_init: resolve_symbol(lib, b"transcribe_vad_session_params_init\0").ok()?,
        params_init: resolve_symbol(lib, b"transcribe_vad_params_init\0").ok()?,
        result_init: resolve_symbol(lib, b"transcribe_vad_result_init\0").ok()?,
        segment_init: resolve_symbol(lib, b"transcribe_vad_segment_init\0").ok()?,
        get_info: resolve_symbol(lib, b"transcribe_vad_get_info\0").ok()?,
        session_init: resolve_symbol(lib, b"transcribe_vad_session_init\0").ok()?,
        session_free: resolve_symbol(lib, b"transcribe_vad_session_free\0").ok()?,
        run: resolve_symbol(lib, b"transcribe_vad_run\0").ok()?,
        stream_feed: resolve_symbol(lib, b"transcribe_vad_stream_feed\0").ok()?,
        stream_reset: resolve_symbol(lib, b"transcribe_vad_stream_reset\0").ok()?,
        get_result: resolve_symbol(lib, b"transcribe_vad_get_result\0").ok()?,
        probs: resolve_symbol(lib, b"transcribe_vad_probs\0").ok()?,
        get_segment: resolve_symbol(lib, b"transcribe_vad_get_segment\0").ok()?,
    })
}

fn resolve_symbol<T: Copy>(lib: &Library, name: &[u8]) -> SpeechResult<T> {
    let sym: libloading::Symbol<'_, T> = unsafe { lib.get(name) }.map_err(|e| {
        let label = String::from_utf8_lossy(name)
            .trim_end_matches('\0')
            .to_string();
        SpeechError::Runtime(format!(
            "missing symbol `{label}` in transcribe library: {e}"
        ))
    })?;
    Ok(*sym)
}

fn path_to_cstring(path: &Path) -> SpeechResult<CString> {
    CString::new(path.to_string_lossy().as_bytes())
        .map_err(|_| SpeechError::InvalidConfig("path contains NUL byte".to_string()))
}

fn c_status_text(status_string: FnStatusString, rc: c_int) -> String {
    let ptr = unsafe { status_string(rc) };
    if ptr.is_null() {
        format!("status {rc}")
    } else {
        unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned()
    }
}

/// Caps CPU inference threads to `min(cores, max(2, cores / 2))` so local ASR
/// never starves coding Agents or desktop UI responsiveness.
pub fn recommended_cpu_threads() -> c_int {
    let cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    let capped = cores.min((cores / 2).max(2));
    capped.clamp(1, 16) as c_int
}

/// Groups contiguous VAD speech segments into bounded slices (`<= MAX_CHUNK_SAMPLES`)
/// so pauses inside a single utterance keep natural phrasing while long clips split safely.
fn group_vad_segments_into_slices<'a>(
    samples: &'a [f32],
    segments: &[(usize, usize)],
) -> Vec<&'a [f32]> {
    let mut out = Vec::new();
    let mut cur_start: Option<usize> = None;
    let mut cur_end: usize = 0;

    for &(start, end) in segments {
        if let Some(s) = cur_start {
            if end.saturating_sub(s) <= MAX_CHUNK_SAMPLES {
                cur_end = end;
            } else {
                out.push(&samples[s..cur_end]);
                cur_start = Some(start);
                cur_end = end;
            }
        } else {
            cur_start = Some(start);
            cur_end = end;
        }
    }
    if let Some(s) = cur_start
        && cur_end > s
    {
        out.push(&samples[s..cur_end]);
    }
    out
}

fn join_transcript_chunks(parts: &[String]) -> String {
    let mut out = String::new();
    for part in parts {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !out.is_empty() {
            let prev_cjk = out.chars().last().is_some_and(is_cjk_char);
            let next_cjk = trimmed.chars().next().is_some_and(is_cjk_char);
            if !prev_cjk && !next_cjk {
                out.push(' ');
            }
        }
        out.push_str(trimmed);
    }
    out
}

fn is_cjk_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3000..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recommended_cpu_threads_is_bounded() {
        let t = recommended_cpu_threads();
        assert!((1..=16).contains(&t));
    }

    #[test]
    fn join_transcript_chunks_respects_cjk_and_latin_spacing() {
        assert_eq!(
            join_transcript_chunks(&["你好".to_string(), "世界".to_string()]),
            "你好世界"
        );
        assert_eq!(
            join_transcript_chunks(&["hello".to_string(), "world".to_string()]),
            "hello world"
        );
        assert_eq!(
            join_transcript_chunks(&["打开".to_string(), "Settings".to_string()]),
            "打开Settings"
        );
    }
}
