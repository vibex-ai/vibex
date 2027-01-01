//! Linux dynamic GStreamer 1.0 media backend loaded at runtime via `libloading`,
//! isolated inside a supervised self-exec helper (`vibex-desktop --media-gst-helper`).
//!
//! Zero compile-time link dependency on `libgstreamer-1.0`: Linux hosts without
//! GStreamer launch Vibex cleanly and show a calm `media_codec_unavailable`
//! diagnostic card with `Open in system app`. When GStreamer is installed,
//! decoding runs inside the isolated `--media-gst-helper` child process over
//! length-prefixed stdin/stdout frames so third-party codec crashes (`SIGSEGV`/
//! `SIGABRT`) never terminate the main GPUI desktop application.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use gpui::RenderImage;
use nsh_platform_gpui::ComponentContext;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{FrameSlot, PlatformMediaBackend};

pub const MEDIA_GST_HELPER_ARG: &str = "--media-gst-helper";

const FRAME_TAG_EVENT: u8 = 1;
const FRAME_TAG_BGRA: u8 = 2;
const MAX_CMD_FRAME_BYTES: usize = 64 * 1024;
const MAX_EVENT_FRAME_BYTES: usize = 64 * 1024;
const MAX_VIDEO_FRAME_BYTES: usize = 64 * 1024 * 1024;

const GST_STATE_NULL: c_int = 1;
const GST_STATE_PAUSED: c_int = 3;
const GST_STATE_PLAYING: c_int = 4;
const GST_FORMAT_TIME: c_int = 3;
const GST_MAP_READ: u32 = 1;
const GST_SEEK_FLAG_FLUSH: c_int = 1 << 0;
const GST_SEEK_FLAG_KEY_UNIT: c_int = 1 << 2;
const GST_SEEK_TYPE_NONE: c_int = 0;
const GST_SEEK_TYPE_SET: c_int = 1;
const GST_MESSAGE_EOS: u32 = 1 << 0;
const GST_MESSAGE_ERROR: u32 = 1 << 1;
const GST_MESSAGE_BUFFERING: u32 = 1 << 5;
const GST_MESSAGE_ASYNC_DONE: u32 = 1 << 21;

#[repr(C)]
struct GstMiniObject {
    gtype: usize,
    refcount: i32,
    lockstate: i32,
    flags: u32,
    copy: *const c_void,
    dispose: *const c_void,
    free: *const c_void,
    priv_uint: u32,
    priv_pointer: *const c_void,
}

#[repr(C)]
struct GstMessage {
    mini_object: GstMiniObject,
    msg_type: u32,
}

#[repr(C)]
struct GstMapInfo {
    memory: *mut c_void,
    flags: u32,
    data: *mut u8,
    size: usize,
    maxsize: usize,
    user_data: [*mut c_void; 4],
    _gst_reserved: [*mut c_void; 4],
}

#[repr(C)]
struct GError {
    domain: u32,
    code: i32,
    message: *const c_char,
}

#[allow(dead_code)]
struct GstApi {
    _glib: libloading::Library,
    _gobject: libloading::Library,
    _gst: libloading::Library,
    _gstapp: libloading::Library,

    g_free: unsafe extern "C" fn(*mut c_void),
    g_error_free: unsafe extern "C" fn(*mut GError),
    g_object_set_str: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, ...),
    g_object_set_ptr: unsafe extern "C" fn(*mut c_void, *const c_char, *mut c_void, ...),
    g_object_set_bool: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, ...),
    g_object_set_f64: unsafe extern "C" fn(*mut c_void, *const c_char, f64, ...),

    gst_init_check:
        unsafe extern "C" fn(*mut c_int, *mut *mut *mut c_char, *mut *mut GError) -> c_int,
    gst_element_factory_make: unsafe extern "C" fn(*const c_char, *const c_char) -> *mut c_void,
    gst_caps_from_string: unsafe extern "C" fn(*const c_char) -> *mut c_void,
    gst_caps_get_structure: unsafe extern "C" fn(*const c_void, u32) -> *mut c_void,
    gst_structure_get_int: unsafe extern "C" fn(*const c_void, *const c_char, *mut c_int) -> c_int,
    gst_element_set_state: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    gst_element_get_bus: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    gst_bus_timed_pop: unsafe extern "C" fn(*mut c_void, u64) -> *mut GstMessage,
    gst_message_parse_error:
        unsafe extern "C" fn(*mut GstMessage, *mut *mut GError, *mut *mut c_char),
    gst_message_parse_buffering: unsafe extern "C" fn(*mut GstMessage, *mut c_int),
    gst_mini_object_unref: unsafe extern "C" fn(*mut c_void),
    gst_object_unref: unsafe extern "C" fn(*mut c_void),
    gst_sample_get_buffer: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    gst_sample_get_caps: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    gst_buffer_map: unsafe extern "C" fn(*mut c_void, *mut GstMapInfo, u32) -> c_int,
    gst_buffer_unmap: unsafe extern "C" fn(*mut c_void, *mut GstMapInfo),
    gst_element_query_position: unsafe extern "C" fn(*mut c_void, c_int, *mut i64) -> c_int,
    gst_element_query_duration: unsafe extern "C" fn(*mut c_void, c_int, *mut i64) -> c_int,
    gst_element_seek:
        unsafe extern "C" fn(*mut c_void, f64, c_int, c_int, c_int, i64, c_int, i64) -> c_int,

    gst_app_sink_set_caps: unsafe extern "C" fn(*mut c_void, *const c_void),
    gst_app_sink_set_max_buffers: unsafe extern "C" fn(*mut c_void, u32),
    gst_app_sink_set_drop: unsafe extern "C" fn(*mut c_void, c_int),
    gst_app_sink_try_pull_sample: unsafe extern "C" fn(*mut c_void, u64) -> *mut c_void,
    gst_app_sink_try_pull_preroll: unsafe extern "C" fn(*mut c_void, u64) -> *mut c_void,
}

unsafe impl Send for GstApi {}
unsafe impl Sync for GstApi {}

fn load_gst_api() -> Result<&'static GstApi, String> {
    static API: OnceLock<Result<GstApi, String>> = OnceLock::new();
    match API.get_or_init(|| unsafe {
        let glib = libloading::Library::new("libglib-2.0.so.0")
            .map_err(|e| format!("libglib-2.0.so.0 unavailable: {e}"))?;
        let gobject = libloading::Library::new("libgobject-2.0.so.0")
            .map_err(|e| format!("libgobject-2.0.so.0 unavailable: {e}"))?;
        let gst = libloading::Library::new("libgstreamer-1.0.so.0")
            .map_err(|e| format!("libgstreamer-1.0.so.0 unavailable: {e}"))?;
        let gstapp = libloading::Library::new("libgstapp-1.0.so.0")
            .map_err(|e| format!("libgstapp-1.0.so.0 unavailable: {e}"))?;

        macro_rules! sym {
            ($lib:expr, $name:literal, $ty:ty) => {
                *$lib
                    .get::<$ty>($name)
                    .map_err(|e| format!("missing GStreamer symbol: {e}"))?
            };
        }

        let g_free = sym!(glib, b"g_free\0", unsafe extern "C" fn(*mut c_void));
        let g_error_free = sym!(glib, b"g_error_free\0", unsafe extern "C" fn(*mut GError));
        let g_object_set_str = sym!(
            gobject,
            b"g_object_set\0",
            unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, ...)
        );
        let g_object_set_ptr = sym!(
            gobject,
            b"g_object_set\0",
            unsafe extern "C" fn(*mut c_void, *const c_char, *mut c_void, ...)
        );
        let g_object_set_bool = sym!(
            gobject,
            b"g_object_set\0",
            unsafe extern "C" fn(*mut c_void, *const c_char, c_int, ...)
        );
        let g_object_set_f64 = sym!(
            gobject,
            b"g_object_set\0",
            unsafe extern "C" fn(*mut c_void, *const c_char, f64, ...)
        );

        let gst_init_check = sym!(
            gst,
            b"gst_init_check\0",
            unsafe extern "C" fn(*mut c_int, *mut *mut *mut c_char, *mut *mut GError) -> c_int
        );
        let gst_element_factory_make = sym!(
            gst,
            b"gst_element_factory_make\0",
            unsafe extern "C" fn(*const c_char, *const c_char) -> *mut c_void
        );
        let gst_caps_from_string = sym!(
            gst,
            b"gst_caps_from_string\0",
            unsafe extern "C" fn(*const c_char) -> *mut c_void
        );
        let gst_caps_get_structure = sym!(
            gst,
            b"gst_caps_get_structure\0",
            unsafe extern "C" fn(*const c_void, u32) -> *mut c_void
        );
        let gst_structure_get_int = sym!(
            gst,
            b"gst_structure_get_int\0",
            unsafe extern "C" fn(*const c_void, *const c_char, *mut c_int) -> c_int
        );
        let gst_element_set_state = sym!(
            gst,
            b"gst_element_set_state\0",
            unsafe extern "C" fn(*mut c_void, c_int) -> c_int
        );
        let gst_element_get_bus = sym!(
            gst,
            b"gst_element_get_bus\0",
            unsafe extern "C" fn(*mut c_void) -> *mut c_void
        );
        let gst_bus_timed_pop = sym!(
            gst,
            b"gst_bus_timed_pop\0",
            unsafe extern "C" fn(*mut c_void, u64) -> *mut GstMessage
        );
        let gst_message_parse_error = sym!(
            gst,
            b"gst_message_parse_error\0",
            unsafe extern "C" fn(*mut GstMessage, *mut *mut GError, *mut *mut c_char)
        );
        let gst_message_parse_buffering = sym!(
            gst,
            b"gst_message_parse_buffering\0",
            unsafe extern "C" fn(*mut GstMessage, *mut c_int)
        );
        let gst_mini_object_unref = sym!(
            gst,
            b"gst_mini_object_unref\0",
            unsafe extern "C" fn(*mut c_void)
        );
        let gst_object_unref = sym!(
            gst,
            b"gst_object_unref\0",
            unsafe extern "C" fn(*mut c_void)
        );
        let gst_sample_get_buffer = sym!(
            gst,
            b"gst_sample_get_buffer\0",
            unsafe extern "C" fn(*mut c_void) -> *mut c_void
        );
        let gst_sample_get_caps = sym!(
            gst,
            b"gst_sample_get_caps\0",
            unsafe extern "C" fn(*mut c_void) -> *mut c_void
        );
        let gst_buffer_map = sym!(
            gst,
            b"gst_buffer_map\0",
            unsafe extern "C" fn(*mut c_void, *mut GstMapInfo, u32) -> c_int
        );
        let gst_buffer_unmap = sym!(
            gst,
            b"gst_buffer_unmap\0",
            unsafe extern "C" fn(*mut c_void, *mut GstMapInfo)
        );
        let gst_element_query_position = sym!(
            gst,
            b"gst_element_query_position\0",
            unsafe extern "C" fn(*mut c_void, c_int, *mut i64) -> c_int
        );
        let gst_element_query_duration = sym!(
            gst,
            b"gst_element_query_duration\0",
            unsafe extern "C" fn(*mut c_void, c_int, *mut i64) -> c_int
        );
        let gst_element_seek = sym!(
            gst,
            b"gst_element_seek\0",
            unsafe extern "C" fn(*mut c_void, f64, c_int, c_int, c_int, i64, c_int, i64) -> c_int
        );

        let gst_app_sink_set_caps = sym!(
            gstapp,
            b"gst_app_sink_set_caps\0",
            unsafe extern "C" fn(*mut c_void, *const c_void)
        );
        let gst_app_sink_set_max_buffers = sym!(
            gstapp,
            b"gst_app_sink_set_max_buffers\0",
            unsafe extern "C" fn(*mut c_void, u32)
        );
        let gst_app_sink_set_drop = sym!(
            gstapp,
            b"gst_app_sink_set_drop\0",
            unsafe extern "C" fn(*mut c_void, c_int)
        );
        let gst_app_sink_try_pull_sample = sym!(
            gstapp,
            b"gst_app_sink_try_pull_sample\0",
            unsafe extern "C" fn(*mut c_void, u64) -> *mut c_void
        );
        let gst_app_sink_try_pull_preroll = sym!(
            gstapp,
            b"gst_app_sink_try_pull_preroll\0",
            unsafe extern "C" fn(*mut c_void, u64) -> *mut c_void
        );

        let mut err_ptr: *mut GError = std::ptr::null_mut();
        let ok = gst_init_check(std::ptr::null_mut(), std::ptr::null_mut(), &mut err_ptr);
        if ok == 0 {
            let msg = if !err_ptr.is_null() && !(*err_ptr).message.is_null() {
                let s = CStr::from_ptr((*err_ptr).message)
                    .to_string_lossy()
                    .into_owned();
                g_error_free(err_ptr);
                s
            } else {
                "gst_init_check failed".to_string()
            };
            return Err(msg);
        }

        Ok(GstApi {
            _glib: glib,
            _gobject: gobject,
            _gst: gst,
            _gstapp: gstapp,
            g_free,
            g_error_free,
            g_object_set_str,
            g_object_set_ptr,
            g_object_set_bool,
            g_object_set_f64,
            gst_init_check,
            gst_element_factory_make,
            gst_caps_from_string,
            gst_caps_get_structure,
            gst_structure_get_int,
            gst_element_set_state,
            gst_element_get_bus,
            gst_bus_timed_pop,
            gst_message_parse_error,
            gst_message_parse_buffering,
            gst_mini_object_unref,
            gst_object_unref,
            gst_sample_get_buffer,
            gst_sample_get_caps,
            gst_buffer_map,
            gst_buffer_unmap,
            gst_element_query_position,
            gst_element_query_duration,
            gst_element_seek,
            gst_app_sink_set_caps,
            gst_app_sink_set_max_buffers,
            gst_app_sink_set_drop,
            gst_app_sink_try_pull_sample,
            gst_app_sink_try_pull_preroll,
        })
    }) {
        Ok(api) => Ok(api),
        Err(msg) => Err(msg.clone()),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
enum WorkerCmd {
    Load { src: String, audio_only: bool },
    SetPaused { paused: bool },
    SetMuted { muted: bool },
    SetVolume { volume: f32 },
    SetRate { rate: f32 },
    SetRepeat { repeat: bool },
    Seek { seconds: f64 },
    Shutdown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct HelperEventEnvelope {
    name: String,
    payload: Value,
}

fn write_cmd_frame<W: Write>(writer: &mut W, cmd: &WorkerCmd) -> io::Result<()> {
    let bytes = serde_json::to_vec(cmd)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err.to_string()))?;
    if bytes.len() > MAX_CMD_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "media command frame exceeds limit",
        ));
    }
    let len = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
    writer.write_all(&len.to_le_bytes())?;
    writer.write_all(&bytes)?;
    writer.flush()
}

fn read_cmd_frame<R: Read>(reader: &mut R) -> io::Result<Option<WorkerCmd>> {
    let mut len_buf = [0_u8; 4];
    match reader.read_exact(&mut len_buf) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(err) => return Err(err),
    }
    let len = u32::from_le_bytes(len_buf) as usize;
    if len == 0 || len > MAX_CMD_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid media command frame length",
        ));
    }
    let mut buf = vec![0_u8; len];
    reader.read_exact(&mut buf)?;
    let cmd = serde_json::from_slice(&buf)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err.to_string()))?;
    Ok(Some(cmd))
}

fn write_event_packet<W: Write>(writer: &mut W, name: &str, payload: Value) -> io::Result<()> {
    let bytes = serde_json::to_vec(&HelperEventEnvelope {
        name: name.to_string(),
        payload,
    })
    .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err.to_string()))?;
    if bytes.len() > MAX_EVENT_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "media event packet exceeds limit",
        ));
    }
    let len = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
    writer.write_all(&[FRAME_TAG_EVENT])?;
    writer.write_all(&len.to_le_bytes())?;
    writer.write_all(&bytes)?;
    writer.flush()
}

fn write_bgra_packet<W: Write>(
    writer: &mut W,
    width: u32,
    height: u32,
    bgra: &[u8],
) -> io::Result<()> {
    let payload_len = bgra.len().saturating_add(8);
    if payload_len > MAX_VIDEO_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "video frame exceeds IPC budget",
        ));
    }
    let len = u32::try_from(payload_len).unwrap_or(u32::MAX);
    writer.write_all(&[FRAME_TAG_BGRA])?;
    writer.write_all(&len.to_le_bytes())?;
    writer.write_all(&width.to_le_bytes())?;
    writer.write_all(&height.to_le_bytes())?;
    writer.write_all(bgra)?;
    writer.flush()
}

enum DecodedOutputPacket {
    Event(HelperEventEnvelope),
    Bgra {
        width: u32,
        height: u32,
        pixels: Vec<u8>,
    },
}

fn read_output_packet<R: Read>(reader: &mut R) -> io::Result<Option<DecodedOutputPacket>> {
    let mut header = [0_u8; 5];
    match reader.read_exact(&mut header) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(err) => return Err(err),
    }
    let tag = header[0];
    let len = u32::from_le_bytes([header[1], header[2], header[3], header[4]]) as usize;
    match tag {
        FRAME_TAG_EVENT => {
            if len == 0 || len > MAX_EVENT_FRAME_BYTES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid event packet length",
                ));
            }
            let mut buf = vec![0_u8; len];
            reader.read_exact(&mut buf)?;
            let env = serde_json::from_slice(&buf)
                .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err.to_string()))?;
            Ok(Some(DecodedOutputPacket::Event(env)))
        }
        FRAME_TAG_BGRA => {
            if !(8..=MAX_VIDEO_FRAME_BYTES).contains(&len) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid BGRA frame length",
                ));
            }
            let mut dims = [0_u8; 8];
            reader.read_exact(&mut dims)?;
            let width = u32::from_le_bytes([dims[0], dims[1], dims[2], dims[3]]);
            let height = u32::from_le_bytes([dims[4], dims[5], dims[6], dims[7]]);
            let pixel_len = len - 8;
            let expected = (width as usize)
                .checked_mul(height as usize)
                .and_then(|v| v.checked_mul(4));
            if expected != Some(pixel_len) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "BGRA frame dimensions do not match byte length",
                ));
            }
            let mut pixels = vec![0_u8; pixel_len];
            reader.read_exact(&mut pixels)?;
            Ok(Some(DecodedOutputPacket::Bgra {
                width,
                height,
                pixels,
            }))
        }
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unknown media helper frame tag: {tag}"),
        )),
    }
}

enum GstOutputSink {
    HelperStdout(BufWriter<io::Stdout>),
    InProcess {
        cx: ComponentContext,
        frame_slot: Arc<Mutex<FrameSlot>>,
    },
}

impl GstOutputSink {
    fn emit(&mut self, name: &str, payload: Value) {
        match self {
            Self::HelperStdout(w) => {
                let _ = write_event_packet(w, name, payload);
            }
            Self::InProcess { cx, .. } => {
                cx.emit(name, payload);
            }
        }
    }

    fn push_bgra(&mut self, width: u32, height: u32, pixels: Vec<u8>) {
        match self {
            Self::HelperStdout(w) => {
                let _ = write_bgra_packet(w, width, height, &pixels);
            }
            Self::InProcess { cx, frame_slot } => {
                if let Some(img) = image::RgbaImage::from_raw(width, height, pixels) {
                    let render_img = Arc::new(RenderImage::new(vec![image::Frame::new(img)]));
                    if let Ok(mut slot) = frame_slot.lock() {
                        slot.push_image(render_img);
                    }
                    cx.redraw();
                }
            }
        }
    }
}

/// Entrypoint for the isolated `vibex-desktop --media-gst-helper` child process.
///
/// Reads length-prefixed JSON [`WorkerCmd`] frames from `stdin` and writes
/// length-prefixed event / BGRA video packets to `stdout`. Terminates cleanly
/// on `Shutdown` or `stdin` EOF (parent exit).
pub fn run_linux_media_gst_helper_stdio() -> Result<(), String> {
    let (tx, rx) = mpsc::channel::<WorkerCmd>();
    let stdin_reader = std::thread::Builder::new()
        .name("vibex-media-gst-stdin".to_string())
        .spawn(move || {
            let mut reader = BufReader::new(io::stdin());
            loop {
                match read_cmd_frame(&mut reader) {
                    Ok(Some(cmd)) => {
                        let is_shutdown = matches!(cmd, WorkerCmd::Shutdown);
                        if tx.send(cmd).is_err() || is_shutdown {
                            break;
                        }
                    }
                    Ok(None) | Err(_) => {
                        let _ = tx.send(WorkerCmd::Shutdown);
                        break;
                    }
                }
            }
        })
        .map_err(|err| format!("failed to spawn helper stdin reader: {err}"))?;

    let sink = GstOutputSink::HelperStdout(BufWriter::with_capacity(256 * 1024, io::stdout()));
    run_gst_worker(rx, sink);
    let _ = stdin_reader.join();
    Ok(())
}

enum PlayerTransport {
    Supervised {
        stdin: Mutex<Option<BufWriter<ChildStdin>>>,
        child: Arc<Mutex<Option<Child>>>,
        shutting_down: Arc<AtomicBool>,
        reader: Option<JoinHandle<()>>,
    },
    InProcess {
        tx: Option<mpsc::Sender<WorkerCmd>>,
        worker: Option<JoinHandle<()>>,
    },
}

pub(crate) struct LinuxGstPlayer {
    transport: PlayerTransport,
}

impl LinuxGstPlayer {
    pub(crate) fn new(cx: ComponentContext, frame_slot: Arc<Mutex<FrameSlot>>) -> Self {
        let force_in_process = std::env::var("VIBEX_MEDIA_IN_PROCESS")
            .ok()
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
        if !force_in_process
            && let Some(transport) = Self::spawn_supervised(cx.clone(), Arc::clone(&frame_slot))
        {
            return Self { transport };
        }
        let (tx, rx) = mpsc::channel();
        let worker = std::thread::Builder::new()
            .name("vibex-media-gst".to_string())
            .spawn(move || run_gst_worker(rx, GstOutputSink::InProcess { cx, frame_slot }))
            .ok();
        Self {
            transport: PlayerTransport::InProcess {
                tx: Some(tx),
                worker,
            },
        }
    }

    fn spawn_supervised(
        cx: ComponentContext,
        frame_slot: Arc<Mutex<FrameSlot>>,
    ) -> Option<PlayerTransport> {
        let exe = std::env::current_exe().ok()?;
        let mut child = Command::new(exe)
            .arg(MEDIA_GST_HELPER_ARG)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let child_stdin = child.stdin.take()?;
        let child_stdout = child.stdout.take()?;
        let child_arc = Arc::new(Mutex::new(Some(child)));
        let shutting_down = Arc::new(AtomicBool::new(false));
        let shutting_down_reader = Arc::clone(&shutting_down);
        let child_for_reader = Arc::clone(&child_arc);

        let reader = std::thread::Builder::new()
            .name("vibex-media-gst-ipc".to_string())
            .spawn(move || {
                let mut reader = BufReader::with_capacity(256 * 1024, child_stdout);
                let mut fatal_err = false;
                loop {
                    match read_output_packet(&mut reader) {
                        Ok(Some(DecodedOutputPacket::Event(env))) => {
                            cx.emit(&env.name, env.payload);
                        }
                        Ok(Some(DecodedOutputPacket::Bgra {
                            width,
                            height,
                            pixels,
                        })) => {
                            if let Some(img) = image::RgbaImage::from_raw(width, height, pixels) {
                                let render_img =
                                    Arc::new(RenderImage::new(vec![image::Frame::new(img)]));
                                if let Ok(mut slot) = frame_slot.lock() {
                                    slot.push_image(render_img);
                                }
                                cx.redraw();
                            }
                        }
                        Ok(None) => break,
                        Err(_) => {
                            fatal_err = true;
                            break;
                        }
                    }
                }
                if !shutting_down_reader.load(Ordering::Acquire) {
                    let crashed = fatal_err
                        || child_for_reader
                            .lock()
                            .ok()
                            .and_then(|mut g| g.as_mut().and_then(|c| c.try_wait().ok().flatten()))
                            .is_none_or(|status| !status.success());
                    if crashed {
                        cx.emit(
                            "error",
                            json!({
                                "code": "media_decoder_crashed",
                                "message": "Isolated media decoder helper exited unexpectedly. Open in system app to continue.",
                            }),
                        );
                    }
                }
            })
            .ok()?;

        Some(PlayerTransport::Supervised {
            stdin: Mutex::new(Some(BufWriter::new(child_stdin))),
            child: child_arc,
            shutting_down,
            reader: Some(reader),
        })
    }

    fn send(&self, cmd: WorkerCmd) {
        match &self.transport {
            PlayerTransport::Supervised { stdin, .. } => {
                if let Ok(mut guard) = stdin.lock()
                    && let Some(writer) = guard.as_mut()
                    && write_cmd_frame(writer, &cmd).is_err()
                {
                    *guard = None;
                }
            }
            PlayerTransport::InProcess { tx, .. } => {
                if let Some(tx) = tx.as_ref() {
                    let _ = tx.send(cmd);
                }
            }
        }
    }
}

impl PlatformMediaBackend for LinuxGstPlayer {
    fn load(&mut self, src: &str, audio_only: bool) {
        self.send(WorkerCmd::Load {
            src: src.to_string(),
            audio_only,
        });
    }

    fn set_paused(&mut self, paused: bool) {
        self.send(WorkerCmd::SetPaused { paused });
    }

    fn set_muted(&mut self, muted: bool) {
        self.send(WorkerCmd::SetMuted { muted });
    }

    fn set_volume(&mut self, volume: f32) {
        self.send(WorkerCmd::SetVolume { volume });
    }

    fn set_rate(&mut self, rate: f32) {
        self.send(WorkerCmd::SetRate { rate });
    }

    fn set_repeat(&mut self, repeat: bool) {
        self.send(WorkerCmd::SetRepeat { repeat });
    }

    fn seek(&mut self, seconds: f64) {
        self.send(WorkerCmd::Seek { seconds });
    }

    fn shutdown(&mut self) {
        match &mut self.transport {
            PlayerTransport::Supervised {
                stdin,
                child,
                shutting_down,
                reader,
            } => {
                shutting_down.store(true, Ordering::Release);
                if let Ok(guard) = stdin.get_mut() {
                    if let Some(writer) = guard.as_mut() {
                        let _ = write_cmd_frame(writer, &WorkerCmd::Shutdown);
                    }
                    *guard = None;
                }
                if let Ok(mut guard) = child.lock()
                    && let Some(mut proc) = guard.take()
                {
                    let _ = proc.kill();
                    let _ = proc.wait();
                }
                if let Some(handle) = reader.take() {
                    let _ = handle.join();
                }
            }
            PlayerTransport::InProcess { tx, worker } => {
                if let Some(tx) = tx.take() {
                    let _ = tx.send(WorkerCmd::Shutdown);
                }
                if let Some(handle) = worker.take() {
                    let _ = handle.join();
                }
            }
        }
    }
}

struct ActivePipeline {
    playbin: *mut c_void,
    appsink: *mut c_void,
    bus: *mut c_void,
    audio_only: bool,
    preroll_drawn: bool,
    loaded_emitted: bool,
    dims: (u32, u32),
}

impl ActivePipeline {
    fn teardown(self, api: &GstApi) {
        unsafe {
            (api.gst_element_set_state)(self.playbin, GST_STATE_NULL);
            if !self.bus.is_null() {
                (api.gst_object_unref)(self.bus);
            }
            if !self.playbin.is_null() {
                (api.gst_object_unref)(self.playbin);
            }
        }
    }
}

fn to_gstreamer_uri(src: &str) -> String {
    if src.starts_with("http://") || src.starts_with("https://") || src.starts_with("file://") {
        return src.to_string();
    }
    let path = std::path::Path::new(src);
    if let Ok(url) = url::Url::from_file_path(path) {
        url.to_string()
    } else {
        format!("file://{src}")
    }
}

fn decode_sample_to_bgra(api: &GstApi, sample: *mut c_void) -> Option<(Vec<u8>, u32, u32)> {
    unsafe {
        let caps = (api.gst_sample_get_caps)(sample);
        let buffer = (api.gst_sample_get_buffer)(sample);
        if caps.is_null() || buffer.is_null() {
            return None;
        }
        let structure = (api.gst_caps_get_structure)(caps, 0);
        if structure.is_null() {
            return None;
        }
        let mut width: c_int = 0;
        let mut height: c_int = 0;
        if (api.gst_structure_get_int)(structure, c"width".as_ptr(), &mut width) == 0
            || (api.gst_structure_get_int)(structure, c"height".as_ptr(), &mut height) == 0
            || width <= 0
            || height <= 0
            || width > 8192
            || height > 8192
        {
            return None;
        }
        let w = width as u32;
        let h = height as u32;
        let expected = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;

        let mut map: GstMapInfo = std::mem::zeroed();
        if (api.gst_buffer_map)(buffer, &mut map, GST_MAP_READ) == 0 {
            return None;
        }
        let out = if !map.data.is_null() && map.size >= expected {
            let stride = map.size / (h as usize);
            let row = (w as usize) * 4;
            let raw = std::slice::from_raw_parts(map.data, map.size);
            let mut pixels = Vec::with_capacity(expected);
            if stride == row {
                pixels.extend_from_slice(&raw[..expected]);
            } else if stride > row {
                for y in 0..(h as usize) {
                    let start = y * stride;
                    if let Some(slice) = raw.get(start..start + row) {
                        pixels.extend_from_slice(slice);
                    }
                }
            }
            if pixels.len() == expected {
                Some((pixels, w, h))
            } else {
                None
            }
        } else {
            None
        };
        (api.gst_buffer_unmap)(buffer, &mut map);
        out
    }
}

fn query_time_secs(api: &GstApi, playbin: *mut c_void) -> (f64, f64) {
    unsafe {
        let mut pos_ns: i64 = -1;
        let mut dur_ns: i64 = -1;
        let pos_ok = (api.gst_element_query_position)(playbin, GST_FORMAT_TIME, &mut pos_ns) != 0;
        let dur_ok = (api.gst_element_query_duration)(playbin, GST_FORMAT_TIME, &mut dur_ns) != 0;
        let pos = if pos_ok && pos_ns >= 0 {
            pos_ns as f64 / 1_000_000_000.0
        } else {
            0.0
        };
        let dur = if dur_ok && dur_ns > 0 {
            dur_ns as f64 / 1_000_000_000.0
        } else {
            0.0
        };
        (pos, dur)
    }
}

fn run_gst_worker(rx: Receiver<WorkerCmd>, mut sink: GstOutputSink) {
    let mut pipeline: Option<ActivePipeline> = None;
    let mut paused = true;
    let mut muted = false;
    let mut volume = 1.0_f64;
    let mut rate = 1.0_f64;
    let mut repeat = false;
    let mut last_progress = Instant::now();

    loop {
        let poll_timeout = if pipeline.is_some() && !paused {
            Duration::from_millis(8)
        } else if pipeline.is_some() {
            Duration::from_millis(35)
        } else {
            Duration::from_millis(120)
        };

        // Drain all queued commands first.
        match rx.recv_timeout(poll_timeout) {
            Ok(first_cmd) => {
                let mut pending = vec![first_cmd];
                while let Ok(more) = rx.try_recv() {
                    pending.push(more);
                }
                for cmd in pending {
                    match cmd {
                        WorkerCmd::Shutdown => {
                            if let Ok(api) = load_gst_api()
                                && let Some(p) = pipeline.take()
                            {
                                p.teardown(api);
                            }
                            return;
                        }
                        WorkerCmd::Load { src, audio_only } => {
                            let api = match load_gst_api() {
                                Ok(api) => api,
                                Err(msg) => {
                                    sink.emit(
                                        "error",
                                        json!({
                                            "code": "media_codec_unavailable",
                                            "message": format!(
                                                "Install GStreamer (gstreamer + gst-plugins-base/good/libav) to play inline media on Linux: {msg}"
                                            ),
                                        }),
                                    );
                                    continue;
                                }
                            };
                            if let Some(old) = pipeline.take() {
                                old.teardown(api);
                            }
                            let uri = to_gstreamer_uri(&src);
                            let Ok(c_uri) = CString::new(uri) else {
                                continue;
                            };
                            unsafe {
                                let playbin = (api.gst_element_factory_make)(
                                    c"playbin".as_ptr(),
                                    c"vibex_playbin".as_ptr(),
                                );
                                if playbin.is_null() {
                                    sink.emit(
                                        "error",
                                        json!({
                                            "code": "media_codec_unavailable",
                                            "message": "GStreamer playbin element is unavailable (install gst-plugins-base)",
                                        }),
                                    );
                                    continue;
                                }
                                let appsink = if !audio_only {
                                    let sink_el = (api.gst_element_factory_make)(
                                        c"appsink".as_ptr(),
                                        c"vibex_appsink".as_ptr(),
                                    );
                                    if sink_el.is_null() {
                                        (api.gst_object_unref)(playbin);
                                        sink.emit(
                                            "error",
                                            json!({
                                                "code": "media_codec_unavailable",
                                                "message": "GStreamer appsink element is unavailable (install gst-plugins-base)",
                                            }),
                                        );
                                        continue;
                                    }
                                    let caps = (api.gst_caps_from_string)(
                                        c"video/x-raw,format=BGRA".as_ptr(),
                                    );
                                    if !caps.is_null() {
                                        (api.gst_app_sink_set_caps)(sink_el, caps);
                                        (api.gst_mini_object_unref)(caps);
                                    }
                                    (api.gst_app_sink_set_max_buffers)(sink_el, 2);
                                    (api.gst_app_sink_set_drop)(sink_el, 1);
                                    (api.g_object_set_ptr)(
                                        playbin,
                                        c"video-sink".as_ptr(),
                                        sink_el,
                                        std::ptr::null::<c_void>(),
                                    );
                                    sink_el
                                } else {
                                    let fakesink = (api.gst_element_factory_make)(
                                        c"fakesink".as_ptr(),
                                        c"vibex_audio_fakesink".as_ptr(),
                                    );
                                    if !fakesink.is_null() {
                                        (api.g_object_set_ptr)(
                                            playbin,
                                            c"video-sink".as_ptr(),
                                            fakesink,
                                            std::ptr::null::<c_void>(),
                                        );
                                    }
                                    std::ptr::null_mut()
                                };

                                (api.g_object_set_str)(
                                    playbin,
                                    c"uri".as_ptr(),
                                    c_uri.as_ptr(),
                                    std::ptr::null::<c_void>(),
                                );
                                (api.g_object_set_bool)(
                                    playbin,
                                    c"mute".as_ptr(),
                                    i32::from(muted),
                                    std::ptr::null::<c_void>(),
                                );
                                (api.g_object_set_f64)(
                                    playbin,
                                    c"volume".as_ptr(),
                                    volume,
                                    std::ptr::null::<c_void>(),
                                );
                                let bus = (api.gst_element_get_bus)(playbin);
                                let target_state = if paused {
                                    GST_STATE_PAUSED
                                } else {
                                    GST_STATE_PLAYING
                                };
                                (api.gst_element_set_state)(playbin, target_state);
                                pipeline = Some(ActivePipeline {
                                    playbin,
                                    appsink,
                                    bus,
                                    audio_only,
                                    preroll_drawn: false,
                                    loaded_emitted: false,
                                    dims: (0, 0),
                                });
                            }
                        }
                        WorkerCmd::SetPaused { paused: p } => {
                            paused = p;
                            if let (Ok(api), Some(pipe)) = (load_gst_api(), pipeline.as_ref()) {
                                unsafe {
                                    (api.gst_element_set_state)(
                                        pipe.playbin,
                                        if paused {
                                            GST_STATE_PAUSED
                                        } else {
                                            GST_STATE_PLAYING
                                        },
                                    );
                                }
                            }
                        }
                        WorkerCmd::SetMuted { muted: m } => {
                            muted = m;
                            if let (Ok(api), Some(pipe)) = (load_gst_api(), pipeline.as_ref()) {
                                unsafe {
                                    (api.g_object_set_bool)(
                                        pipe.playbin,
                                        c"mute".as_ptr(),
                                        i32::from(muted),
                                        std::ptr::null::<c_void>(),
                                    );
                                }
                            }
                        }
                        WorkerCmd::SetVolume { volume: v } => {
                            volume = f64::from(v.clamp(0.0, 1.0));
                            if let (Ok(api), Some(pipe)) = (load_gst_api(), pipeline.as_ref()) {
                                unsafe {
                                    (api.g_object_set_f64)(
                                        pipe.playbin,
                                        c"volume".as_ptr(),
                                        volume,
                                        std::ptr::null::<c_void>(),
                                    );
                                }
                            }
                        }
                        WorkerCmd::SetRate { rate: r } => {
                            rate = f64::from(r.clamp(0.25, 4.0));
                            if let (Ok(api), Some(pipe)) = (load_gst_api(), pipeline.as_ref()) {
                                let (pos, _) = query_time_secs(api, pipe.playbin);
                                let pos_ns = (pos * 1_000_000_000.0) as i64;
                                unsafe {
                                    (api.gst_element_seek)(
                                        pipe.playbin,
                                        rate,
                                        GST_FORMAT_TIME,
                                        GST_SEEK_FLAG_FLUSH | GST_SEEK_FLAG_KEY_UNIT,
                                        GST_SEEK_TYPE_SET,
                                        pos_ns,
                                        GST_SEEK_TYPE_NONE,
                                        -1,
                                    );
                                }
                            }
                        }
                        WorkerCmd::SetRepeat { repeat: r } => {
                            repeat = r;
                        }
                        WorkerCmd::Seek { seconds: secs } => {
                            if let (Ok(api), Some(pipe)) = (load_gst_api(), pipeline.as_mut()) {
                                let target_ns = (secs.max(0.0) * 1_000_000_000.0) as i64;
                                unsafe {
                                    (api.gst_element_seek)(
                                        pipe.playbin,
                                        rate,
                                        GST_FORMAT_TIME,
                                        GST_SEEK_FLAG_FLUSH | GST_SEEK_FLAG_KEY_UNIT,
                                        GST_SEEK_TYPE_SET,
                                        target_ns,
                                        GST_SEEK_TYPE_NONE,
                                        -1,
                                    );
                                }
                                pipe.preroll_drawn = false;
                            }
                        }
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                if let Ok(api) = load_gst_api()
                    && let Some(p) = pipeline.take()
                {
                    p.teardown(api);
                }
                return;
            }
        }

        // Pump GStreamer bus and pull video frames.
        let Ok(api) = load_gst_api() else {
            continue;
        };
        let mut drop_pipeline = false;
        if let Some(pipe) = pipeline.as_mut() {
            unsafe {
                // 1. Drain pending bus messages non-blockingly.
                if !pipe.bus.is_null() {
                    for _ in 0..16 {
                        let msg = (api.gst_bus_timed_pop)(pipe.bus, 0);
                        if msg.is_null() {
                            break;
                        }
                        let mtype = (*msg).msg_type;
                        if (mtype & GST_MESSAGE_ERROR) != 0 {
                            let mut err_ptr: *mut GError = std::ptr::null_mut();
                            let mut dbg_ptr: *mut c_char = std::ptr::null_mut();
                            (api.gst_message_parse_error)(msg, &mut err_ptr, &mut dbg_ptr);
                            let err_text = if !err_ptr.is_null() && !(*err_ptr).message.is_null() {
                                CStr::from_ptr((*err_ptr).message)
                                    .to_string_lossy()
                                    .into_owned()
                            } else {
                                "GStreamer playback error".to_string()
                            };
                            if !err_ptr.is_null() {
                                (api.g_error_free)(err_ptr);
                            }
                            if !dbg_ptr.is_null() {
                                (api.g_free)(dbg_ptr.cast());
                            }
                            let is_missing_plugin =
                                err_text.to_ascii_lowercase().contains("plugin")
                                    || err_text.to_ascii_lowercase().contains("decoder")
                                    || err_text.to_ascii_lowercase().contains("codec");
                            sink.emit(
                                "error",
                                json!({
                                    "code": if is_missing_plugin { "media_codec_unavailable" } else { "media_playback_error" },
                                    "message": err_text,
                                }),
                            );
                            drop_pipeline = true;
                        } else if (mtype & GST_MESSAGE_EOS) != 0 {
                            if repeat {
                                (api.gst_element_seek)(
                                    pipe.playbin,
                                    rate,
                                    GST_FORMAT_TIME,
                                    GST_SEEK_FLAG_FLUSH,
                                    GST_SEEK_TYPE_SET,
                                    0,
                                    GST_SEEK_TYPE_NONE,
                                    -1,
                                );
                            } else {
                                paused = true;
                                (api.gst_element_set_state)(pipe.playbin, GST_STATE_PAUSED);
                                sink.emit("end", json!({}));
                            }
                        } else if (mtype & GST_MESSAGE_BUFFERING) != 0 {
                            let mut percent: c_int = 100;
                            (api.gst_message_parse_buffering)(msg, &mut percent);
                            sink.emit("buffer", json!({ "buffering": percent < 100 }));
                        } else if (mtype & GST_MESSAGE_ASYNC_DONE) != 0 && !pipe.loaded_emitted {
                            let (_, dur) = query_time_secs(api, pipe.playbin);
                            pipe.loaded_emitted = true;
                            sink.emit(
                                "load",
                                json!({
                                    "duration": dur,
                                    "width": pipe.dims.0,
                                    "height": pipe.dims.1,
                                }),
                            );
                        }
                        (api.gst_mini_object_unref)(msg.cast());
                        if drop_pipeline {
                            break;
                        }
                    }
                }

                // 2. Pull decoded BGRA frame (sample while playing, or preroll poster when paused).
                if !drop_pipeline && !pipe.audio_only && !pipe.appsink.is_null() {
                    let sample = if !paused {
                        (api.gst_app_sink_try_pull_sample)(pipe.appsink, 10_000_000)
                    } else if !pipe.preroll_drawn {
                        (api.gst_app_sink_try_pull_preroll)(pipe.appsink, 5_000_000)
                    } else {
                        std::ptr::null_mut()
                    };
                    if !sample.is_null() {
                        if let Some((pixels, w, h)) = decode_sample_to_bgra(api, sample) {
                            pipe.dims = (w, h);
                            pipe.preroll_drawn = true;
                            sink.push_bgra(w, h, pixels);
                            if !pipe.loaded_emitted {
                                let (_, dur) = query_time_secs(api, pipe.playbin);
                                pipe.loaded_emitted = true;
                                sink.emit(
                                    "load",
                                    json!({
                                        "duration": dur,
                                        "width": w,
                                        "height": h,
                                    }),
                                );
                            }
                        }
                        (api.gst_mini_object_unref)(sample);
                    }
                }

                // 3. Emit throttled progress updates while playing.
                if !drop_pipeline
                    && !paused
                    && last_progress.elapsed() >= Duration::from_millis(200)
                {
                    let (pos, dur) = query_time_secs(api, pipe.playbin);
                    last_progress = Instant::now();
                    sink.emit(
                        "progress",
                        json!({
                            "currentTime": pos,
                            "duration": dur,
                        }),
                    );
                }
            }
        }
        if drop_pipeline && let Some(old) = pipeline.take() {
            old.teardown(api);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supervised_helper_ipc_framing_roundtrips_commands_events_and_bgra() {
        let mut cmd_wire = Vec::new();
        write_cmd_frame(
            &mut cmd_wire,
            &WorkerCmd::Load {
                src: "http://127.0.0.1:9999/clip.mp4".to_string(),
                audio_only: false,
            },
        )
        .unwrap();
        write_cmd_frame(&mut cmd_wire, &WorkerCmd::Seek { seconds: 12.5 }).unwrap();
        write_cmd_frame(&mut cmd_wire, &WorkerCmd::Shutdown).unwrap();

        let mut cursor = io::Cursor::new(cmd_wire);
        assert!(matches!(
            read_cmd_frame(&mut cursor).unwrap(),
            Some(WorkerCmd::Load {
                audio_only: false,
                ..
            })
        ));
        assert!(matches!(
            read_cmd_frame(&mut cursor).unwrap(),
            Some(WorkerCmd::Seek { seconds }) if (seconds - 12.5).abs() < 1e-6
        ));
        assert!(matches!(
            read_cmd_frame(&mut cursor).unwrap(),
            Some(WorkerCmd::Shutdown)
        ));
        assert!(read_cmd_frame(&mut cursor).unwrap().is_none());

        let mut out_wire = Vec::new();
        write_event_packet(&mut out_wire, "load", json!({ "duration": 42.0 })).unwrap();
        write_bgra_packet(&mut out_wire, 2, 2, &[0x11; 16]).unwrap();
        let mut out_cursor = io::Cursor::new(out_wire);
        match read_output_packet(&mut out_cursor).unwrap() {
            Some(DecodedOutputPacket::Event(env)) => {
                assert_eq!(env.name, "load");
                assert_eq!(env.payload["duration"], 42.0);
            }
            _ => panic!("expected event packet"),
        }
        match read_output_packet(&mut out_cursor).unwrap() {
            Some(DecodedOutputPacket::Bgra {
                width,
                height,
                pixels,
            }) => {
                assert_eq!((width, height), (2, 2));
                assert_eq!(pixels, vec![0x11; 16]);
            }
            _ => panic!("expected BGRA frame packet"),
        }
        assert!(read_output_packet(&mut out_cursor).unwrap().is_none());
    }

    #[test]
    fn linux_dynamic_gstreamer_probe_is_non_fatal() {
        // Never panics regardless of whether host has GStreamer installed.
        match load_gst_api() {
            Ok(api) => unsafe {
                let playbin = (api.gst_element_factory_make)(
                    c"playbin".as_ptr(),
                    c"vibex_probe_playbin".as_ptr(),
                );
                if !playbin.is_null() {
                    (api.gst_element_set_state)(playbin, GST_STATE_NULL);
                    (api.gst_object_unref)(playbin);
                }
            },
            Err(reason) => {
                assert!(!reason.is_empty());
            }
        }
    }
}
