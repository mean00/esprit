use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-env-changed=LN_FREERTOS_GENERATED_RS");

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR not set"));
    let dst = out_dir.join("freertos_generated.rs");

    let src = match env::var_os("LN_FREERTOS_GENERATED_RS") {
        Some(p) if !p.is_empty() => PathBuf::from(p),
        _ => Path::new("src/kernel/esprit/generated.rs").to_path_buf(),
    };

    println!("cargo:rerun-if-changed={}", src.display());
    let contents = fs::read_to_string(&src).unwrap_or_else(|e| {
        panic!("failed to read {}: {e}", src.display());
    });
    // `include!()` rejects `//!` inner doc comments.
    let sanitized: String = contents
        .lines()
        .map(|line| {
            if let Some(rest) = line.strip_prefix("//!") {
                format!("//{rest}\n")
            } else {
                format!("{line}\n")
            }
        })
        .collect();
    fs::write(&dst, sanitized).unwrap_or_else(|e| {
        panic!("failed to write {}: {e}", dst.display());
    });
}
