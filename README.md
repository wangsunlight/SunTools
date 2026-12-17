# SunTools

<p align="center">
  <strong>纯 Rust (GPUI) 打造的跨平台开源离线效率启动器</strong><br/>
  融合极速呼出、智能剪贴板识别、窗口吸附截图与原地贴图、离线 OCR 与常用开发工具箱
</p>

<p align="center">
  <a href="./README_EN.md">English</a> ·
  <a href="#特性亮点">特性亮点</a> ·
  <a href="#默认快捷键">快捷键</a> ·
  <a href="#同类工具对比">对比</a> ·
  <a href="#本地开发与构建">构建</a> ·
  <a href="https://github.com/suntools-dev/SunTools/discussions">功能投票 / Discussions</a>
</p>

> **零登录 · 零遥测 · 纯本地运行 · Apache-2.0 开源**  
> 全部数据仅存于本机 SQLite（WAL），Windows `x86_64` Release 单文件约 **37.95 MB**（含完整 GPUI 图形渲染与原生离线能力），原生适配政企/内网离线环境与国密算法（SM3 / SM4）。

<!-- 界面预览占位：请运行构建后替换或补充实机截图 / GIF 至 docs/images/ -->

## 特性亮点

### 启动器与日常效率
- **100% 纯 Rust & GPU 加速**：基于 [GPUI](https://github.com/zed-industries/gpui) 与 [gpui-component](https://github.com/longbridge/gpui-kit)，无 Electron、无 WebView，轻量极速。
- **极速呼出与多屏跟随**：默认 `Alt + Space`（Windows）/ `Option + Space`（macOS）在**当前鼠标所在显示器**居中偏上呼出；支持 `--silent` 开机静默启动、失焦自动隐藏、`Esc` 逐级返回、`Ctrl/Cmd + D` 将任意工具**保留当前状态**分离为独立窗口。
- **智能内容识别（呼之即来）**：支持在设置中开关与配置**忽略的敏感应用**（内置 1Password / Bitwarden / KeePass / KeePassXC 等密码管理器，并识别 Windows 剪贴板排除标记）。自动识别 JSON、10/13 位时间戳、日期、JWT（含过期状态）、HEX 颜色、URL 与算式。
- **中文拼音模糊匹配 & 动作面板**：基于 `nucleo-matcher` + `pinyin` 支持全拼/首字母匹配与 Frecency 排序；搜索结果支持 `Ctrl/Cmd + K` 或右键打开**动作面板**（打开、管理员身份运行、打开所在目录、复制路径、复制文本/图片内容、独立窗口打开、固定/取消固定到首页）。
- **可自定义首页与首启引导**：首页支持「开发者 / 通用」两套预设、自定义置顶应用/工具卡片以及「最近使用」快捷条；首次启动提供 3 步轻引导并自动检测快捷键冲突。
- **全量应用发现与真实图标**：自动提取并缓存应用真实 PNG 图标；Windows 同时扫描开始菜单、**Microsoft Store / UWP / MSIX 应用**及自定义扫描目录（Scoop / 便携软件）；macOS 扫描 `/Applications`、`/System/Applications`、`~/Applications` 及自定义目录。
- **可视化快捷键录制**：设置页点击即可按下录制（支持 `F1`–`F12` 功能键），无需记忆内部键名，支持冲突校验、一键恢复默认与清除。

### 超级截图与原地贴图
- **窗口自动吸附**：`Alt/Option + A` 冻结全屏（每块屏幕独立 Overlay，原生适配混合 DPI），悬停自动高亮可见窗口并**单击吸附选中**，也支持自由拖拽框选。
- **完整标注与键盘微调**：放大镜像素取色（`C` 复制 HEX）、矩形 / 椭圆 / 箭头 / 画笔 / 马赛克 / 文字 / 序号标注（`1`–`8` 或 `V/R/E/A/B/M/T/N` 切换）、方向键 `1px`（`Shift` `10px`）微调选区、撤销/重做、`Ctrl/Cmd + S` 保存 PNG/JPG/WebP。
- **原地贴图 & 剪贴板一键贴图**：截图后按 `Ctrl/Cmd + T`（或 `P`）在**选区原坐标无缝原地贴图**；全局热键 `Alt/Option + P` 可直接将剪贴板中的**图片或纯文本**渲染为悬浮贴图。贴图支持滚轮缩放、`Shift + 滚轮` 调透明度、右键菜单（复制、保存、OCR、顺时针旋转 90°、鼠标穿透、重置、关闭），并可在系统托盘一键显示/隐藏全部贴图或取消全部穿透。
- **离线 OCR & 截图扫码**：直接复用系统原生引擎（Windows WinRT `Windows.Media.Ocr` / macOS Vision `VNRecognizeTextRequest`），**零额外模型体积**；内置纯 Rust 二维码识别，选中二维码一键解码并可直达链接。

### 内置离线工具箱
- **JSON 工具**：格式化、压缩、实时校验与行列错误定位、一键从剪贴板导入。
- **加密解密与编解码**：Base64 / URL / Unicode / Hex / **HTML Entity**；MD5 / SHA-1/256/512 / HMAC-SHA256 / CRC32 / **SM3（国密）**（支持文件流式哈希校验）；AES-GCM/CBC / ChaCha20-Poly1305 / **SM4（国密）**；JWT 解码与过期校验。
- **正则测试**：实时匹配、`i`/`m`/`s` 标志切换、常用正则模板、捕获组列表、替换预览与一键复制。
- **文本 / JSON 对比（Diff）**：行级差异高亮与统计（`+` / `-` / `=`）、**JSON Key 排序语义对比**、左右交换与 Unified Diff 复制。
- **极速文件搜索**：支持 `*.ext` / `ext:` 过滤、打开、定位、复制路径与文本/图片预览。macOS 复用 Spotlight (`mdfind`)；Windows 支持 Everything IPC 桥接与内置免提权 SQLite FTS5 索引（支持重建自动清理已删除记录、300ms 批量防抖监控、自定义忽略目录与最大结果数）。
- **内联微工具**：
  - **随机生成器**：输入 `uuid` / `uuid7` / `nanoid [长度]` / `pwd [长度]` 直接回车复制。
  - **颜色转换器**：输入 `#HEX` / `rgb()` / `hsl()` 即时互转并匹配最接近的 **Tailwind 色名**。
  - **二维码生成**：输入 `qr <内容>` 或任意网址，右侧实时预览并一键复制图片 / 保存 PNG。
  - **计算器 & 单位/进制换算**、**时间戳与日期互转**、**系统快捷命令**（锁屏、睡眠、清空回收站、切换深浅色等）。

### 日志与诊断
- 日志自动按天滚动写入本机 `logs` 目录（默认保留最近 7 天），并附带 panic 堆栈记录；设置页提供「打开日志」与「复制诊断信息」一键排查入口。

## 同类工具对比

| 维度 | SunTools | uTools | Raycast | PowerToys Run | Snipaste |
| :--- | :---: | :---: | :---: | :---: | :---: |
| 开源协议 | **Apache-2.0** | 闭源 | 闭源 | MIT | 闭源 |
| 技术栈 | **纯 Rust + GPUI** | Electron | Swift (macOS) | .NET / WPF | C++ / Qt |
| 跨平台 | Win + macOS | Win + macOS + Linux | macOS（Win 测试中） | 仅 Windows | Win + macOS |
| 零登录 / 纯离线 | **是** | 需登录/部分联网 | 部分云端 | **是** | **是** |
| 中文拼音模糊搜索 | **内置** | 内置 | 有限 | 弱 | — |
| 截图吸附 + 原地贴图 | **内置** | 需插件 | 无 | 无 | **内置** |
| 系统原生离线 OCR | **内置** | 需插件 | 无 | 独立模块 | 付费/有限 |
| 国密 SM3 / SM4 | **内置** | 需插件 | 无 | 无 | — |

## 默认快捷键

| 操作 | Windows | macOS |
| :--- | :--- | :--- |
| 呼出 / 隐藏主搜索框 | `Alt + Space` | `Option + Space` |
| 触发屏幕截图 | `Alt + A` | `Option + A` |
| 贴图剪贴板（图片 / 文本） | `Alt + P` | `Option + P` |
| 打开当前条目动作面板 | `Ctrl + K` / 右键 | `Cmd + K` / 右键 |
| 分离当前工具为独立窗口 | `Ctrl + D` | `Cmd + D` |
| 返回上一级 / 隐藏 | `Esc` | `Esc` |
| 截图取色 / 保存 / 原地贴图 | `C` / `Ctrl + S` / `Ctrl + T` | `C` / `Cmd + S` / `Cmd + T` |
| 截图微调选区 / 切标注工具 | `方向键` / `1–8` | `方向键` / `1–8` |
| 贴图缩放 / 调透明度 / 菜单 | `滚轮` / `Shift + 滚轮` / 右键 | `滚轮` / `Shift + 滚轮` / 右键 |

> 所有全局热键均可在「设置 → 全局快捷键」中点击直接按键录制。

## 命令行参数

- `--silent`：静默启动到系统托盘（开机自启默认自动附加）
- `--open=<tool>`：直接打开指定工具（`json` / `crypto` / `hash` / `cipher` / `jwt` / `files` / `timestamp` / `regex` / `diff` / `settings`）
- `--theme=<mode>`：临时覆盖主题（`light` / `dark` / `system`）
- `--screenshot`：启动并直接进入截图
- `--settings`：启动并打开设置窗口

## 本地开发与构建

### 前置条件

- **Rust**：最新 `stable` 工具链（edition 2024，含 `rustfmt`、`clippy`）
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

## 开源分发说明

当前 Release 产物尚未配置付费代码签名 / Apple Developer 公证证书：
- **Windows**：首次运行如弹出 SmartScreen 提示，点击“更多信息 → 仍要运行”。
- **macOS**：如提示无法验证开发者，请在“系统设置 → 隐私与安全性”中允许打开；使用截图与 OCR 前需授予“屏幕录制”权限。

## 反馈与共建

欢迎在 [GitHub Discussions](https://github.com/suntools-dev/SunTools/discussions) 投票决定下一个内置工具，或参考 [CONTRIBUTING.md](./CONTRIBUTING.md) 提交 PR。

## License

本项目基于 [Apache License 2.0](./LICENSE) 开源。
