//! The `stderr` diversion, exercised in its own process.
//!
//! This is deliberately not a unit test: diverting `stderr` is process-wide,
//! and the libtest process runs tests in parallel, so a sibling test's failure
//! message could be swallowed while the diversion is up.
//!
//! The end-to-end form of the same contract — a byte written while the
//! interface owns the screen never reaches the terminal — lives in `pty.rs`.

#[cfg(unix)]
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

/// Writes to the descriptor itself.
///
/// `eprintln!` is not enough: libtest installs a thread-local output capture
/// that the macro consults, so a captured line never reaches `stderr` at all
/// and the diversion would look like it worked when it was never exercised.
#[cfg(unix)]
fn write_to_stderr(text: &str) {
    let mut stderr = std::io::stderr();
    stderr
        .write_all(text.as_bytes())
        .expect("stderr accepts a write");
    stderr.flush().expect("stderr flushes");
}

#[cfg(unix)]
#[test]
fn diverted_output_is_captured_and_the_terminal_is_restored() {
    let isolated_home = tempfile::tempdir().expect("isolated VIBEX_HOME");
    let explicit_log =
        std::env::var_os(vibex_tui::console::LOG_ENVIRONMENT).filter(|value| !value.is_empty());
    let expected_default = isolated_home
        .path()
        .join("tmp")
        .join(format!("vibex-tui-{}.log", std::process::id()));
    if explicit_log.is_none() {
        // SAFETY: this integration test runs in its own single-test process.
        unsafe {
            std::env::set_var("VIBEX_HOME", isolated_home.path());
        }
    }

    vibex_tui::console::divert_stderr().expect("the spill file is writable");
    write_to_stderr("console-test-marker-1\n");
    vibex_tui::console::restore_stderr();

    let (captured_path, bytes) = vibex_tui::console::captured().expect("output was captured");
    assert!(bytes > 0, "the spill file recorded no bytes");
    if explicit_log.is_none() {
        assert_eq!(captured_path, expected_default);
        let dir_mode = std::fs::metadata(isolated_home.path().join("tmp"))
            .expect("tmp dir exists")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700, "tmp dir must have 0700 permissions");
    }
    let file_mode = std::fs::metadata(&captured_path)
        .expect("spill file exists")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(file_mode, 0o600, "spill file must have 0600 permissions");

    let spilled = std::fs::read_to_string(&captured_path).expect("the spill file exists");
    assert!(spilled.contains("console-test-marker-1"), "{spilled}");

    // A terminal hand-off (`$EDITOR`) releases the guard and re-acquires it. The
    // second diversion has to append to the same file, not start a new one.
    vibex_tui::console::divert_stderr().expect("the spill file is re-opened");
    write_to_stderr("console-test-marker-2\n");
    vibex_tui::console::restore_stderr();

    let spilled = std::fs::read_to_string(&captured_path).expect("the spill file survives");
    assert!(spilled.contains("console-test-marker-1"), "{spilled}");
    assert!(spilled.contains("console-test-marker-2"), "{spilled}");
}

#[cfg(not(unix))]
#[test]
fn diversion_is_a_no_op_without_unix_descriptors() {
    vibex_tui::console::divert_stderr().expect("no-op diversion succeeds");
    vibex_tui::console::restore_stderr();
    assert!(vibex_tui::console::captured().is_none());
}
