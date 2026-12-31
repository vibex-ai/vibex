fn main() {
    if std::env::var_os("CARGO_CFG_TARGET_OS").as_deref() == Some(std::ffi::OsStr::new("windows")) {
        // GPUI's Windows layout and paint recursion exceeds the default 1 MiB
        // OS primary-thread stack. Reserve 32 MiB on the primary thread so the
        // Win32 message loop can stay on the main thread rather than spawning a
        // secondary thread.
        let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
        if target_env == "msvc" {
            println!("cargo:rustc-link-arg=/STACK:33554432");
        } else {
            println!("cargo:rustc-link-arg=-Wl,--stack,33554432");
        }
        println!("cargo:rerun-if-changed=resources/windows/icon.rc");
        println!("cargo:rerun-if-changed=assets/app-icons/icon.ico");
        embed_resource::compile("resources/windows/icon.rc", embed_resource::NONE)
            .manifest_optional()
            .expect("failed to embed the Vibex Windows application icon");
    }
}
