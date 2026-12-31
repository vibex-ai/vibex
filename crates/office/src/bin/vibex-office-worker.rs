fn main() {
    let code = vibex_office::worker::try_run_office_worker_from_env_args().unwrap_or_else(|| {
        let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
        vibex_office::worker::run_office_worker_cli(&args)
    });
    std::process::exit(code);
}
