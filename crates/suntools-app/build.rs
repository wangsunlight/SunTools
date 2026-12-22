fn main() {
    println!("cargo:rerun-if-env-changed=CARGO_CFG_TARGET_ENV");
    println!("cargo:rerun-if-env-changed=CARGO_CFG_TARGET_OS");
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();

    if target_os == "windows" {
        // Windows executables default to a 1 MB main-thread stack, whereas GPUI's nested
        // layout/render tree (matching Zed) expects an 8 MB stack like macOS/Linux.
        match target_env.as_str() {
            "msvc" => println!("cargo:rustc-link-arg=/STACK:8388608"),
            "gnu" => println!("cargo:rustc-link-arg=-Wl,--stack,8388608"),
            _ => {}
        }

        #[cfg(target_os = "windows")]
        embed_windows_resources();

        #[cfg(not(target_os = "windows"))]
        println!(
            "cargo:warning=Cross-compiling for Windows from a non-Windows host: skipping embedded Windows icon and version resources"
        );
    }
}

#[cfg(target_os = "windows")]
fn embed_windows_resources() {
    let icon_path = "../../assets/icon.ico";
    println!("cargo:rerun-if-changed={icon_path}");

    let mut res = winresource::WindowsResource::new();
    // gpui_platform_windows::load_icon() loads the icon at integer resource ID 1.
    res.set_icon_with_id(icon_path, "1");
    res.set("ProductName", "SunTools");
    res.set("FileDescription", "SunTools");
    res.set("OriginalFilename", "suntools.exe");
    res.compile()
        .expect("failed to compile Windows icon and version resources");
}
