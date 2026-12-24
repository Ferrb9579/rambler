fn main() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();

    // Check if blas feature is enabled via CARGO_FEATURE_BLAS env var
    if std::env::var("CARGO_FEATURE_BLAS").is_ok() {
        match target_os.as_str() {
            "macos" => {
                println!("cargo:rustc-link-lib=framework=Accelerate");
            }
            "linux" if std::env::var("CARGO_FEATURE_OPENBLAS").is_ok() => {
                println!("cargo:rustc-link-lib=openblas");
            }
            _ => {
                // Uses the pure-Rust kernels in src/kernels/portable_blas.rs
            }
        }
    }
}
