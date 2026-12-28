//! `vibex` — the standalone character-grid client.
//!
//! The CLI implementation lives in [`vibex_client::cli`] so the standalone
//! binary (shipped on Windows and available via `cargo build -p vibex-client`)
//! and the Linux/macOS multicall `vibex-desktop` entry point stay identical.

use std::process::ExitCode;

use vibex_client::cli::{InvocationMode, run_main};

fn main() -> ExitCode {
    let arguments = std::env::args().skip(1).collect::<Vec<_>>();
    run_main(arguments, InvocationMode::Standalone)
}
