fn main() {
    // With the static C runtime (.cargo/config.toml), rustc turns the dynamic UCRT off and
    // tauri-build turns the static one off: it wants the dynamic UCRT with a static VC runtime.
    // MSVC's linker still finds ucrt.lib by itself; lld-link (the Windows build on Linux) does
    // not, and the app does not link. Name it, as tauri-build intends.
    let msvc = std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    let static_crt = std::env::var("CARGO_CFG_TARGET_FEATURE")
        .is_ok_and(|f| f.split(',').any(|f| f == "crt-static"));
    if msvc && static_crt {
        println!("cargo:rustc-link-arg=ucrt.lib");
    }
    tauri_build::build()
}
