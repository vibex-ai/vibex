#![forbid(unsafe_code)]
//! Seat resolution and CLI dispatch shared by every Vibex character-grid
//! entry point.
//!
//! The standalone `vibex` binary, `vibex-server tui`, and the multicall
//! `vibex-desktop` binary all share seat resolution and command-line handling
//! here rather than re-deriving them. `crates/vibex-tui` itself stays ignorant
//! of all of it.

pub mod cli;
pub mod seat;
