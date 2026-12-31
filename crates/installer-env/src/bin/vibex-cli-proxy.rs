//! Console-subsystem CLI launcher staged as `vibex.exe` in Windows packages.

fn main() {
    std::process::exit(vibex_installer_env::cli_proxy::run_from_env());
}
