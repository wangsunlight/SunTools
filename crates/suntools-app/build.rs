fn main() {
    println!("cargo:rerun-if-env-changed=CARGO_CFG_TARGET_ENV");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        // Windows MSVC defaults to a 1 MB main-thread stack, whereas GPUI's nested
        // layout/render tree (matching Zed) expects an 8 MB stack like macOS/Linux.
        println!("cargo:rustc-link-arg=/STACK:8388608");
    }
}
