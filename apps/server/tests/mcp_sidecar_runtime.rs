use std::process::{Command, Stdio};

#[test]
fn stdio_mcp_sidecars_do_not_panic_with_nested_tokio_runtime() {
    let bin = env!("CARGO_BIN_EXE_vibex-server");
    for flag in ["--agent-delegation-mcp", "--browser-mcp", "--computer-mcp"] {
        let output = Command::new(bin)
            .arg(flag)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .unwrap_or_else(|error| panic!("failed to run vibex-server {flag}: {error}"));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            !stderr.contains("Cannot start a runtime from within a runtime"),
            "vibex-server {flag} entered a nested Tokio runtime: {stderr}"
        );
        assert!(
            !stderr.contains("panicked at"),
            "vibex-server {flag} panicked on startup: {stderr}"
        );
    }
}
