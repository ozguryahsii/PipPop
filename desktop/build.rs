fn main() {
    // Build number within one version (desktop/BUILD): while a version
    // number is kept the same for Apple's TestFlight review, each new
    // computer build still gets its own name ("0.7.1-b2").
    println!("cargo:rerun-if-changed=BUILD");
    let build = std::fs::read_to_string("BUILD").unwrap_or_default();
    let build: u32 = build.trim().parse().unwrap_or(1);
    println!("cargo:rustc-env=PIPPOP_BUILD={build}");
    tauri_build::build()
}
