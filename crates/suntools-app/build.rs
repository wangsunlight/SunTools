fn main() {
    println!("cargo:rerun-if-env-changed=CARGO_CFG_TARGET_ENV");
    println!("cargo:rerun-if-env-changed=CARGO_CFG_TARGET_OS");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        // Windows MSVC defaults to a 1 MB main-thread stack, whereas GPUI's nested
        // layout/render tree (matching Zed) expects an 8 MB stack like macOS/Linux.
        println!("cargo:rustc-link-arg=/STACK:8388608");
    }

    #[cfg(target_os = "windows")]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_windows_resources();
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
