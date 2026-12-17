use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=src/install/glfw.c");
    println!("cargo:rerun-if-changed=src/install/glfw.tbd");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    // Even on Apple silicon the legacy JVM loads Intel libraries.
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("libglfw-legacy.dylib");
    let status = Command::new("xcrun")
        .current_dir("src/install")
        .args(["clang", "-arch", "x86_64", "-dynamiclib", "-Os"])
        .args(["-Wl,-adhoc_codesign", "-Wl,-reexport_library,glfw.tbd"])
        .args(["glfw.c", "-o"])
        .arg(output)
        .status()
        .expect("run the macOS linker for legacy GLFW");
    assert!(status.success(), "could not link legacy GLFW");
}
