/// The binary carries the interface as it was built last.
fn main() {
    println!("cargo:rerun-if-changed=../../frontend/dist");
    assert!(
        std::env::var_os("CARGO_FEATURE_EMBEDDED_FRONTEND").is_none()
            || std::path::Path::new("../../frontend/dist/index.html").exists(),
        "The interface is not built yet: pnpm --dir frontend run build"
    );
}
