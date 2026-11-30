use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo::rustc-check-cfg=cfg(vibex_has_macos_browser_shim_dylib)");
    println!("cargo:rerun-if-changed=src/macos_browser_shim.c");
    println!("cargo:rerun-if-env-changed=MACOSX_DEPLOYMENT_TARGET");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "macos" || !cfg!(target_os = "macos") {
        return;
    }

    let target_arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let clang_arch = match target_arch.as_str() {
        "aarch64" => "arm64",
        "x86_64" => "x86_64",
        other => {
            println!("cargo:warning=Unsupported macOS target arch for browser shim dylib: {other}");
            return;
        }
    };

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let src_path = manifest_dir.join("src").join("macos_browser_shim.c");
    let dylib_path = out_dir.join("libvibex_auth_browser_shim.dylib");

    let mut clang = Command::new("clang");
    clang
        .arg("-dynamiclib")
        .arg("-O2")
        .arg("-Wall")
        .arg("-Wextra")
        .arg("-Wno-deprecated-declarations")
        .arg("-arch")
        .arg(clang_arch)
        .arg("-install_name")
        .arg("@loader_path/libvibex_auth_browser_shim.dylib");

    if let Ok(min_version) = env::var("MACOSX_DEPLOYMENT_TARGET")
        && !min_version.trim().is_empty()
    {
        clang.arg(format!("-mmacosx-version-min={}", min_version.trim()));
    }

    clang
        .arg("-framework")
        .arg("CoreFoundation")
        .arg("-framework")
        .arg("CoreServices")
        .arg("-lobjc")
        .arg("-o")
        .arg(&dylib_path)
        .arg(&src_path);

    let status = clang
        .status()
        .expect("failed to invoke clang for macOS browser shim dylib");
    if !status.success() {
        panic!("clang failed to compile macos_browser_shim.c with status {status}");
    }

    // Ad-hoc sign the dylib so Apple Silicon accepts it without Gatekeeper complaints.
    let _ = Command::new("codesign")
        .arg("--force")
        .arg("--sign")
        .arg("-")
        .arg(&dylib_path)
        .status();

    println!("cargo:rustc-cfg=vibex_has_macos_browser_shim_dylib");
}
