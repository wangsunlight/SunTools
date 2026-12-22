# Contributing to SunTools

感谢关注并参与 **SunTools**！本项目采用 `Apache-2.0` 协议开源，欢迎任何形式的 Bug 报告、功能建议与 Pull Request。

## 架构约定

1. **核心逻辑与 UI 解耦**：所有不依赖 GPUI 的业务逻辑请放在 `crates/suntools-*` 对应 crate 中，确保可以通过 `cargo test --workspace --locked --features suntools-app/ui-tests` 在无头环境中快速验证。
2. **平台差异分层**：所有原生 OS FFI 调用（Win32/WinRT、AppKit/Vision）统一收口在 `crates/suntools-platform`；其余 crate 仅保留必要的轻量平台条件编译（`crates/suntools-capture` 的截图后端与系统字体路径、`crates/suntools-core/src/config.rs` 的默认热键修饰键展示、`crates/suntools-app` 的窗口交互、更新安装流程及快捷键提示）。新增系统 API 绑定请优先放入 `suntools-platform`。
3. **内置工具与外部插件现状**：
   - **内置工具**：在 `suntools-plugin/src/builtin.rs` 定义稳定的功能 ID、别名和打开方式，在 `register_builtin_providers` 注册提供者。仅生成动态结果的提供者应关闭 `match_manifest_in_search`。修改入口时请验证搜索、固定项和命令行，并为已持久化的旧 ID 保留迁移规则。
   - **外部插件基础层**：`suntools-plugin/src/manifest.rs` 已定义清单契约（`PluginManifest`）、权限声明与 `ExecuteResult` 协议，`suntools-core/src/plugins.rs`（`PluginStore`）提供本地插件目录扫描、原子安装/卸载与独立数据目录，`suntools-app/src/views/plugin_detail.rs` 负责渲染 `ExecuteResult::ShowDetail` 结果。清单中预留的 `Subprocess` / `Wasm` 外部运行时尚未接入执行引擎，当前仍以内置 `NativeBuiltin` 工具为主。
4. **许可证兼容**：请勿引入 GPL 等强传染性依赖，优先选择 `Apache-2.0`、`MIT`、`BSD`、`ISC`、`Zlib` 等宽松协议 crate。

## 提交前检查

```bash
cargo fmt --all -- --check
cargo check --workspace --locked --all-targets
cargo clippy --workspace --locked --all-targets --features suntools-app/ui-tests -- -D warnings
cargo test --workspace --locked --features suntools-app/ui-tests
```

## macOS 特别说明

- AppKit / `NSWindow` 相关调用必须在主线程执行。
- 涉及屏幕录制权限的改动，请保留未授权时的优雅降级与引导逻辑。
