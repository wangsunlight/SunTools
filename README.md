# SunTools

<p align="center">
  <strong>纯 Rust (GPUI) 打造的跨平台效率启动器与开源工具平台</strong><br/>
  融合 macOS Spotlight 的极速呼出与 uTools 的智能识别、微工具集合与独立分离窗口
</p>

## 特性亮点（Phase 1）

- **100% 纯 Rust & GPU 加速**：基于 [GPUI](https://github.com/zed-industries/gpui) 与 [gpui-component](https://github.com/longbridge/gpui-kit)，无 Electron、无 WebView，轻量极速、低内存占用。
- **极速呼出与键盘优先**：默认 `Alt + Space`（Windows）/ `Option + Space`（macOS）呼出，支持 `Esc` 逐级返回、失焦自动隐藏、`Ctrl/Cmd + D` 将工具分离为独立窗口。
- **智能内容识别（呼之即来）**：自动识别输入中的 JSON、10/13 位时间戳、JWT、HEX 颜色与数学表达式，直接置顶推荐对应功能或内联计算结果。
- **中文拼音模糊匹配 & Frecency 排序**：基于 `nucleo-matcher` + `pinyin`，支持全拼、首字母、容错匹配，结合使用频率与最近时间动态加权。
- **本地应用启动**：Windows 扫描开始菜单 `.lnk`，macOS 扫描 `/Applications` 与 `~/Applications`。
- **内置核心工具**：
  - **JSON 工具**：格式化（2/4 空格）、压缩、校验与行列错误定位、按 Key 递归排序、转义/反转义、树形浏览与 JSONPath 复制。
  - **超级截图与贴图**：`Alt/Option + A` 冻结全屏（每块屏幕独立 Overlay，原生适配混合 DPI，直接 GPU 纹理渲染），支持区域框选、放大镜像素取色（`C` 复制 HEX）、矩形/椭圆/箭头/画笔/马赛克/文字/序号标注、撤销/重做、复制、保存 PNG/JPG/WebP 以及 **钉在屏幕上的贴图（Pin）**。
  - **加密解密与编解码**：Base64 / URL / Unicode / HTML Entity / Hex；MD5 / SHA-1/256/512 / HMAC-SHA256 / CRC32 / **SM3（国密）**（支持文件流式哈希校验）；AES-GCM/CBC / ChaCha20-Poly1305 / **SM4（国密）**；JWT 解码与过期校验。
  - **极速文件搜索**：支持 `*.ext` / `ext:` 过滤、打开、定位资源管理器/Finder、复制路径与文本/图片快捷预览。macOS 复用系统 Spotlight (`mdfind`)；Windows 内置免提权 Rust 增量索引（`ignore` + `notify` + SQLite FTS5），若检测到本机运行 Everything 可自动/可选桥接 Everything IPC。
  - **内联微工具**：计算器 / 进制转换 / 常用单位换算、时间戳与日期互转、系统快捷命令（锁屏、睡眠、清空回收站等）。
- **本地优先 & 隐私安全**：全部数据存储于本机 SQLite（WAL），零强制登录、零云端上传。

## 默认快捷键

| 操作 | Windows | macOS |
| :--- | :--- | :--- |
| 呼出 / 隐藏主搜索框 | `Alt + Space` | `Option + Space` |
| 触发屏幕截图 | `Alt + A` | `Option + A` |
| 分离当前工具为独立窗口 | `Ctrl + D` | `Cmd + D` |
| 返回上一级 / 隐藏 | `Esc` | `Esc` |
| 截图时复制当前像素 HEX | `C` | `C` |
| 贴图缩放 / 调透明度 | `滚轮` / `Shift + 滚轮` | `滚轮` / `Shift + 滚轮` |

> 所有全局热键均可在设置中自定义（macOS 若需使用 `Cmd + Space`，请先在系统设置中关闭或修改 Spotlight 快捷键）。

## 目录结构

```text
SunTools/
├── Cargo.toml                  # Cargo Workspace 根清单
├── Packager.toml               # cargo-packager 双端安装包配置
├── assets/                     # 应用图标与静态资源
└── crates/
    ├── suntools-plugin/        # 插件契约 (Manifest / ToolProvider) 与拼音/智能匹配
    ├── suntools-platform/      # Windows & macOS 原生抽象层
    ├── suntools-core/          # 调度引擎、SQLite WAL、配置与 Frecency
    ├── suntools-search/        # 应用与文件搜索引擎
    ├── suntools-capture/       # 截图采集、BGRA 转换与 tiny-skia 标注合成
    ├── suntools-tools/         # 纯 Rust 内置工具逻辑（JSON / 加解密 / 计算 / 时间 / 系统）
    └── suntools-app/           # GPUI 桌面应用宿主与视图
```

## 本地开发与构建

### 前置条件

- **Rust**：最新 `stable` 工具链（含 `rustfmt`、`clippy`）
- **Windows**：Visual Studio C++ Build Tools（包含 Windows SDK）
- **macOS**：Xcode Command Line Tools（及 Metal 支持）

### 常用命令

```bash
# 运行全部核心单元测试
cargo test --workspace

# 格式与静态检查
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings

# 启动开发版
cargo run -p suntools-app

# 构建 Release 版本
cargo build --release -p suntools-app

# 打包安装包（需先安装 cargo install cargo-packager --locked）
cargo packager --release
```

> 提示：首次编译 `gpui` / `gpui-component` 需要编译图形后端与组件库，耗时约 3–6 分钟；后续增量编译为秒级。

## 开源分发说明

当前 Release 产物尚未配置付费代码签名 / Apple Developer 公证证书：
- **Windows**：首次运行如弹出 SmartScreen 提示，点击“更多信息 → 仍要运行”。
- **macOS**：如提示无法验证开发者，请在“系统设置 → 隐私与安全性”中允许打开；使用截图功能前需授予“屏幕录制”权限。

## 路线图

- [x] **Phase 1**：启动器核心、智能匹配、拼音搜索、应用启动、JSON、截图与贴图、加解密（含国密）、文件搜索、双端打包与 CI。
- [ ] **Phase 2**：剪贴板历史（含自动粘贴与敏感应用忽略）、离线 OCR（WinRT / Vision）、截图窗口吸附与扫码、JSON Diff/代码生成、正则/文本 Diff、快捷短语、端口进程速查、书签搜索。
- [ ] **Phase 3**：基于声明式 UI 协议 + WASM/子进程的外部插件平台与开源插件市场（支持自定义私有源）。

## License

本项目基于 [Apache License 2.0](./LICENSE) 开源。
