fn main() {
    println!("cargo:rerun-if-changed=src/window_edges.c");
    cc::Build::new().file("src/window_edges.c").warnings(true).compile("nterm_window_edges");
    // A font is opened on the UI thread, deep inside egui frames, and Ghostty uses large
    // stack frames for it. MSVC's 1 MiB default overflowed when creating a floating pane.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/STACK:8388608");
    }
}
