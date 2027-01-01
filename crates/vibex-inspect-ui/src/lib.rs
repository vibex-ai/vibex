//! Cross-platform Native Shell (`nsh`) Spatial Inspection Workbenches (`vibex-inspect-ui`).
//!
//! Provides two zero-copy, bounded-memory file workbenches built on Vibex's
//! shared concentric floating-island spatial grammar (`vibex-nsh-ui::workbench`):
//! - **Hex Binary Inspector (`hex`)**: 3-column monospace Hex/ASCII view with a
//!   Right Byte Interpreter Island (`UInt8..64`, `Int8..64`, `Float32/64`, `UTF-8`),
//!   hex offset navigation, and `@path#0xOFFSET+LEN` AI grounding.
//! - **Large Log Stream Workbench (`log_stream`)**: O(1) tail seek, bounded line
//!   windows (`<= 500` lines/RPC), streaming filter, line jump, and `@path:start-end`
//!   AI grounding for files larger than 8 MiB.
//!
//! # Invariants
//! - `#![forbid(unsafe_code)]`
//! - Zero `gpui` / `desktop-runtime` dependencies.
//! - Zero raw hex/rgb literals (strictly `SpatialWorkbenchTheme` semantic tokens).
//! - Zero trailing ellipses (`…` / `...`) on buttons, triggers, or menus.

#![forbid(unsafe_code)]

pub mod hex;
pub mod log_stream;

pub use hex::{
    ByteInterpretation, HEX_DEFAULT_SELECTION_LEN, HexBridge, HexContentPhase, HexUiCommand,
    HexUiSnapshot, HexWorkbenchRoot, interpret_bytes, parse_hex_or_dec_offset,
    render_hex_workbench_with_bridge,
};
pub use log_stream::{
    LogStreamBridge, LogStreamContentPhase, LogStreamUiCommand, LogStreamUiSnapshot,
    LogStreamWorkbenchRoot, render_log_stream_workbench_with_bridge,
};
pub use vibex_nsh_ui::workbench::PtrEqArc;

pub const INSPECT_MIN_ZOOM: u16 = 75;
pub const INSPECT_MAX_ZOOM: u16 = 150;
pub const INSPECT_ZOOM_STEP: u16 = 15;

pub fn clamp_inspect_zoom(zoom: u16) -> u16 {
    zoom.clamp(INSPECT_MIN_ZOOM, INSPECT_MAX_ZOOM)
}

pub fn format_human_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.2} GB", b / GIB)
    } else if b >= MIB {
        format!("{:.1} MB", b / MIB)
    } else if b >= KIB {
        format!("{:.1} KB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}
