//! Links Clang's runtime on macOS for the prebuilt ONNX Runtime.
//!
//! The ONNX Runtime that `ort` links statically on macOS (1.31, with
//! CoreML) calls `__isPlatformVersionAtLeast`, Clang's helper behind
//! `@available`. std defines it as a weak internal symbol, but an LTO build
//! (the `release` and `dist` profiles) drops it as unreferenced from Rust
//! and the link fails. `libclang_rt.osx.a` defines it too; the linker only
//! pulls that member while the symbol is undefined (issue #65).

use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=CC");
    let macos = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos");
    // `ort-load-dynamic` links no ONNX Runtime.
    let static_ort = std::env::var_os("CARGO_FEATURE_INDEXER").is_some()
        && std::env::var_os("CARGO_FEATURE_ORT_LOAD_DYNAMIC").is_none();
    if !(macos && static_ort) {
        return;
    }
    match clang_runtime_dir() {
        Some(dir) => {
            println!("cargo:rustc-link-search=native={}", dir.display());
            // Not bundled into the rlib: the archive is universal (several
            // architectures), which only the system linker reads.
            println!("cargo:rustc-link-lib=static:-bundle=clang_rt.osx");
        }
        None => println!(
            "cargo:warning=libclang_rt.osx.a not found next to the C compiler: linking ONNX \
             Runtime may fail with an undefined __isPlatformVersionAtLeast"
        ),
    }
}

/// The directory of `libclang_rt.osx.a`, under the C compiler's resource
/// directory.
fn clang_runtime_dir() -> Option<PathBuf> {
    let cc = std::env::var("CC").unwrap_or_else(|_| "cc".to_owned());
    let output = Command::new(cc).arg("-print-resource-dir").output().ok()?;
    if !output.status.success() {
        return None;
    }
    let resource_dir = String::from_utf8(output.stdout).ok()?;
    let dir = PathBuf::from(resource_dir.trim())
        .join("lib")
        .join("darwin");
    dir.join("libclang_rt.osx.a").is_file().then_some(dir)
}
