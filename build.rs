//! Linker settings for slimfps.exe.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=slimfps.manifest");
    let windows = std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows");
    let msvc = std::env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|env| env == "msvc");
    if windows && msvc {
        let folder = std::env::var("CARGO_MANIFEST_DIR").unwrap();
        for option in [
            "/MANIFEST:EMBED".to_owned(),
            format!("/MANIFESTINPUT:{folder}\\slimfps.manifest"),
            // Load Windows' DLLs only from System32, never from the folder the
            // program is in. It may run as administrator from Downloads.
            "/DEPENDENTLOADFLAG:0x800".to_owned(),
        ] {
            println!("cargo:rustc-link-arg-bins={option}");
        }
    }
}
