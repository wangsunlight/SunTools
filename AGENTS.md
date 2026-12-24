# SunTools AI Agent 行为规范

本文档面向在本仓库中协作的 AI 编程助手（Antigravity、Codex、Cursor、Copilot 等），定义 SunTools 的架构边界、工程不变量、UI/安全底线与提交前验证要求。动手修改前请先阅读相关模块与既有测试，不要凭猜测编造 API。

## 1. 项目概览与工具链

- **定位**：跨平台（Windows / macOS）、本地优先、无账号、无遥测的开源原生桌面效率启动器与开发工具箱（`Apache-2.0`）。
- **工具链**：Rust edition `2024`（MSRV `1.91`），根目录 `rust-toolchain.toml` 锁定 `1.100.1`（含 `rustfmt`、`clippy`）；格式遵循 `rustfmt.toml`（`max_width = 100`）。
- **编译告警零容忍**：CI 在 `windows-latest` 与 `macos-latest` 上统一设置 `RUSTFLAGS="-D warnings"`。
- **依赖与许可证**：
  - 禁止引入 GPL / AGPL 等强传染性协议 crate，优先使用 `Apache-2.0`、`MIT`、`BSD`、`ISC`、`Zlib`。
  - 依赖统一在根 `Cargo.toml` 的 `[workspace.dependencies]` 声明，各子 crate 通过 `.workspace = true` 引用；修改依赖后务必更新 `Cargo.lock` 以保持 `--locked` 可构建。
  - UI 依赖锁定在 `gpui-kit` facade（重导出固定版本的 `gpui` 与 `gpui-component`），禁止绕过 `gpui-kit` 单独引入冲突版本。
- **行尾格式**：遵循 `.gitattributes`——源码与文档使用 LF，仅 `.bat` / `.cmd` / `.ps1` 使用 CRLF。

## 2. Workspace 分层与职责边界

```text
crates/
├── suntools-plugin    # 插件清单契约、ToolProvider trait、内置工具路由(builtin.rs)、拼音/模糊/智能匹配、共享 JSON 解析器
├── suntools-platform  # 唯一收口原生 OS FFI（Win32/WinRT、AppKit/Vision、.icns 解析）
├── suntools-core      # SunToolsEngine 调度、原子 JSON 存储(config/usage)、frecency 排序、PluginStore
├── suntools-search    # 应用扫描、图标缓存与搜索提供者
├── suntools-capture   # 跨平台多屏截图（Windows 原生直出 BGRA / 非 Windows xcap）、tiny-skia 标注渲染
├── suntools-tools     # 纯 Rust 内置工具业务逻辑（计算器、加解密、时间戳、密码、二维码、IP、cURL、JSON、系统命令）
└── suntools-app       # GPUI 桌面端入口、窗口管理、全局热键、托盘、单实例 IPC、更新器与全部 UI 视图
```

硬性分层约束：
1. **核心逻辑与 UI 解耦**：所有不依赖 GPUI 的业务逻辑、解析、校验、算法必须放在对应非 UI crate，确保可在无头环境快速单测。
2. **原生 FFI 收口**：新增 Win32 / WinRT / AppKit / Vision / CoreGraphics 等 OS API 调用必须放入 `crates/suntools-platform`；其余 crate 仅保留最小必要的轻量 `#[cfg]`（参考 `CONTRIBUTING.md`）。

## 3. 内置工具与插件契约

- **单一真相源**：内置工具的 ID、别名、`pinnable`、`cli_names`、`ipc_byte` 统一在 `crates/suntools-plugin/src/builtin.rs`（`ToolRoute` / `TOOLS`）维护，并在 `crates/suntools-app/src/main.rs` 的 `register_builtin_providers` 中注册。
- **新增/调整工具入口时的同步清单**：
  1. `crates/suntools-plugin/src/builtin.rs`（`ToolRoute` 与 `TOOLS`）
  2. `crates/suntools-app/src/instance.rs`（`LaunchAction` 单字节协议，若支持 CLI/IPC 唤起）
  3. `crates/suntools-app/src/state.rs`（`ActiveTool` 及 `from_route`）
  4. `crates/suntools-app/src/views/mod.rs`（`build_tool_view`）
- **动态提供者**：仅返回动态搜索结果的 `ToolProvider` 应重写 `match_manifest_in_search() -> false`。
- **持久化迁移**：重命名或移除已可固定的工具 ID 时，必须在 `crates/suntools-core/src/config.rs` 的 `migrate_and_normalize_pins` 保留兼容迁移规则，避免静默清空用户首页固定项。
- **外部插件安全边界**：
  - 严禁绕过 `crates/suntools-core/src/engine.rs` 中的 `sanitize_provider_items`（强制将非内置插件结果绑定到其声明的 `plugin_id`，并将 `ItemKind::System` / `App` 降级为 `Tool`）。
  - `ToolProvider::execute` 必须在后台线程执行，禁止阻塞 GPUI 主线程。
  - 清单预留的 `Subprocess` / `Wasm` 运行时尚未接入执行引擎，切勿在文案、文档或测试中误宣称已启用。

## 4. GPUI / `gpui-kit` UI 与交互规范

- **统一设计令牌与控件封装**：优先复用 `crates/suntools-app/src/ui/mod.rs` 与 `gpui-kit` 组件，不要在各视图重复造轮子或硬编码孤立颜色：
  - 颜色必须来自 `Palette::of(cx)`（由 `apply_suntools_theme` 同步到 `gpui-kit` `Theme`），所有视图必须同时兼容 Dark 与 Light 主题。
  - 遵循 4px 间距网格（`SPACE_1..SPACE_5`）、标准单行输入框高度 `INPUT_H`（30px）、常规按钮/图标按钮高度 `CONTROL_H`（26px）。
  - **单行 `Input` 高度注意**：`gpui-component` 的固有 `Input::h` 仅对多行编辑器生效，单行输入框必须使用 `ui::apple_input`（内部通过 `Styled::h` 控制高度）。
  - 按钮与反馈统一使用 `apple_primary_btn`、`apple_filled_btn`、`apple_ghost_btn`、`icon_label_btn`、`apple_icon_btn`、`apple_pill_chip`、`kbd_chip`、`inline_error`、`status_badge`、`surface_card`、`EmptyState`、`ToastState`。
- **只读输出**：文本输出区统一使用 `ui::readonly_output`、`readonly_line`、`preview_line`、`preview_text`，确保支持鼠标拖选与 `Ctrl/Cmd+C`、`Ctrl/Cmd+A` 且不可被用户改写。
- **统一工具栏头部**：所有工具页顶部使用 `apple_tool_header` / `apple_tool_header_pr`：
  - `embedded == true`：52px 拖拽区，右侧预留悬浮按钮空间；Windows 拖拽区内所有可交互子元素必须调用 `.occlude()`。
  - `embedded == false`：44px 非拖拽紧凑工具栏（独立原生标题栏窗口）。
- **无障碍与可测性**：图标按钮和交互控件需提供稳定 `id`、清晰的中文标签 / `.tooltip(...)` / `aria_label` / `aria_selected`，确保无头 UI 测试能通过 `w.find(id)` 稳定断言。
- **中文文案与跨平台提示**：界面面向用户文案与错误提示使用简洁自然的简体中文；快捷键提示需区分 Windows（`Ctrl` / `Alt`）与 macOS（`Cmd` / `Option`）。

## 5. 窗口生命周期、并发与平台安全

- **原生句柄与锁顺序**：
  - 严禁跨 `.await` 点或在持有 GPUI `App` 可变借用期间直接操作 `RawWindowHandle`；原生窗口操作必须经 `state::run_native_deferred` / `run_native_for_handle` / `with_live_raw_handle` 在执行前重新校验窗口存活。
  - 操作 `AppState.windows` 锁时，**必须先拷贝所需句柄并释放锁，再调用 `cx.update_window(...)`**，防止主线程重入死锁。
  - 全局共享互斥/读写锁统一做 poison recovery（`SharedMutex`、`read_lock`、`write_lock`），防止单次回调 panic 级联瘫痪热键/托盘/窗口事件。
- **独立 OS 线程隔离阻塞与 COM**：
  - 原生文件/目录对话框（`rfd`）与阻塞型 shell / OS 操作必须通过 `spawn_native_dialog`、`run_embedded_dialog`、`spawn_shell_action` 在独立 OS 线程运行，避免阻塞 UI 线程或触发 Windows COM STA/MTA 冲突。
- **GPU 图像资源管理**：
  - 持有 `Arc<RenderImage>` 的视图在替换或 `cx.on_release` 销毁时，必须调用 `cx.drop_image(...)` 释放 GPU 纹理。
  - 窗口注册表（`WindowRegistry`）对贴图/截图视图仅持有 `WeakEntity`，不得延长图像内存寿命。
  - 将图像传递给另一独立窗口时，使用 `state::clone_render_image` 生成独立 `ImageId`，避免源窗口关闭时误驱逐目标窗口纹理。
- **macOS 特别约束**：
  - 所有 AppKit / `NSWindow` / `NSScreen` 调用必须在主线程执行（通过 `MainThreadMarker::new()` 保护）。
  - 涉及屏幕录制权限的改动必须保留未授权时的优雅降级与引导流程。
  - 修改平台分支代码时，仔细检查 `#[cfg(target_os = ...)]` 边界，避免在另一平台触发 `-D warnings` 下的未使用导入或死代码报错。

## 6. 安全、隐私与本地持久化底线

- **隐私与零静默外联**：
  - 严禁后台监听系统剪贴板；严禁将剪贴板历史、密码历史、IP 查询记录或 cURL 请求/响应落盘。
  - 剪贴板智能识别仅在主启动器可见、已完成首启且非只读恢复态时按需读取（带字节上限），写入剪贴板统一走 `copy_text_to_clipboard` 以抑制自触发回环。
  - 搜索框和剪贴板识别出的 URL、IP、cURL 命令**绝不允许自动发起网络请求**，只能预填表单或等待用户显式确认触发。
  - 使用统计（`usage.json`）仅记录功能/条目 ID 与频次，不得写入用户输入、密钥、URL 参数或查询目标。
- **原子持久化与配置保护**：
  - `config.json` 与 `usage.json` 必须经 `JsonStore::save` 执行“同目录临时文件 + `sync_all` + 原子重命名（含 Windows 瞬时锁重试）”。
  - 配置解析失败或遇到不支持的高版本 `schema_version` 时，必须进入 `read_only` 保护态，**绝不能覆盖原文件**。
  - 并发修改配置优先使用 `SunToolsEngine::mutate_config`，消除读-改-写竞态。
- **加密、IPC、更新器与高危动作**：
  - 对称加解密必须维持认证加密/认证信封校验（AEAD 或 `st2` HMAC 校验）与常时间比较（`ct_eq`），密钥与敏感中间缓冲使用 `zeroize` / `wipe_bytes` / `wipe_string` / `SecretBytes` 清零。
  - 单实例 IPC（`crates/suntools-app/src/instance.rs`）保持严格单字节 `LaunchAction` 协议，禁止扩展为接收任意文件路径、命令行或载荷。
  - 内置更新器（`crates/suntools-app/src/updater.rs`）必须保留可信 HTTPS 校验、`SHA256SUMS.txt` 强制验签、下载体量上限与安装前二次 SHA-256 校验。
  - 重启、关机、清空回收站等破坏性系统命令必须保留二次确认流程。

## 7. 测试与提交前强制检查

完成任何代码修改后，必须在本地运行并全部通过以下 4 项检查（与 `.github/workflows/ci.yml` 对齐）：

```bash
cargo fmt --all -- --check
cargo check --workspace --locked --all-targets
cargo clippy --workspace --locked --all-targets --features suntools-app/ui-tests -- -D warnings
cargo test --workspace --locked --features suntools-app/ui-tests
```

测试要求：
- 业务模块新增或修复 bug 必须补齐单元测试（含边界与错误路径）。
- UI 交互、快捷键、只读结果、主题或控件变更，应复用 `crates/suntools-app/src/ui_tests.rs`（`#[cfg(feature = "ui-tests")]`）编写无头 GPUI 测试；测试中禁止依赖真实系统托盘、全局热键、桌面剪贴板、真实用户数据目录或外部网络。
- 不得以删除/弱化已有断言、随意添加 `#[allow(...)]` 或跳过检查的方式应付失败。

## 8. 文档、发布与工作流约定

- **版本同步**：`Cargo.toml` 的 `[workspace.package].version` 与 `Packager.toml` 的 `version` 必须保持一致（CI 强校验）。
- **工具链同步**：更新 `rust-toolchain.toml` 时，须同步更新 `.github/workflows/ci.yml` 与 `.github/workflows/release.yml` 中的 `toolchain`。
- **双语文档同步**：变更用户可见特性、快捷键、CLI 参数、安装说明或隐私行为时，同步更新 `README.md` 与 `README_EN.md`。
- **Commit 规范**：使用 Conventional Commits（如 `feat(scope): ...`、`fix(scope): ...`、`refactor(ui): ...`、`build(infra): ...`、`chore(release): ...`）。
- **AI 协作纪律**：
  - 改动保持聚焦与最小化，不做未经请求的顺手大重构。
  - 若任务存在歧义、破坏性变更或涉及跨平台代码但当前环境无法在另一 OS 编译验证，应明确向用户说明未验证范围与风险，不将单平台通过表述为全平台已验证。
