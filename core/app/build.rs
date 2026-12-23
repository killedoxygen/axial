use std::{env, path::PathBuf, process::Command};

fn main() {
    use sha2::{Digest, Sha256};
    println!("cargo:rerun-if-env-changed=AXIAL_RUNTIME_COMPILER");
    println!("cargo:rerun-if-changed=../../runtime/compiler.sha256");
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    // Embed the same verified bytes in API and desktop. No runtime search
    // through the working directory or a user-controlled executable path.
    let compiler = env::var_os("AXIAL_RUNTIME_COMPILER").map(|path| {
        let path = PathBuf::from(path)
            .canonicalize()
            .expect("runtime compiler");
        println!("cargo:rerun-if-changed={}", path.display());
        let bytes = std::fs::read(path).expect("read runtime compiler");
        assert_eq!(
            hex::encode(Sha256::digest(&bytes)),
            include_str!("../../runtime/compiler.sha256").trim(),
            "runtime compiler differs from the release pin"
        );
        bytes
    });
    std::fs::write(output.join("compiler.jar"), compiler.unwrap_or_default()).unwrap();

    println!("cargo:rerun-if-changed=src/install/glfw.c");
    println!("cargo:rerun-if-changed=src/install/glfw.tbd");
    let target = ["CARGO_CFG_TARGET_OS", "CARGO_CFG_TARGET_ARCH"].map(|key| env::var(key).unwrap());
    if target != ["macos", "x86_64"] {
        return;
    }
    let output = output.join("libglfw-legacy.dylib");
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
