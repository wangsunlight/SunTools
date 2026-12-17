# Contributing to SunTools

感谢关注并参与 **SunTools**！本项目采用 `Apache-2.0` 协议开源，欢迎任何形式的 Bug 报告、功能建议与 Pull Request。

## 架构约定

1. **核心逻辑与 UI 解耦**：所有不依赖 GPUI 的业务逻辑请放在 `crates/suntools-*` 对应 crate 中，确保可以通过 `cargo test --workspace` 在无头环境中快速验证。
2. **平台差异收敛**：所有 `#[cfg(target_os = "windows")]` / `#[cfg(target_os = "macos")]` 代码必须集中在 `crates/suntools-platform`（以及 `suntools-app` 的极少量窗口挂载处）。
3. **新增内置工具**：请同时提供 `PluginManifest` 与 `ToolProvider` 实现，并在 `suntools-app` 的视图注册表中挂载。
4. **许可证兼容**：请勿引入 GPL 等强传染性依赖，优先选择 `Apache-2.0`、`MIT`、`BSD`、`ISC`、`Zlib` 等宽松协议 crate。

## 提交前检查

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## macOS 特别说明

- AppKit / `NSWindow` 相关调用必须在主线程执行。
- 涉及屏幕录制权限的改动，请保留未授权时的优雅降级与引导逻辑。
