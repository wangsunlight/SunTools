<div align="center">

<img src="./assets/icon.png" alt="SunTools" width="84" height="84" />

# SunTools

**跨平台、本地优先的开源桌面效率启动器与工具箱**

集应用与文件搜索、剪贴板智能识别、截图贴图、离线 OCR 与常用开发工具于一体

<p>
  <a href="https://github.com/wangsunlight/SunTools/actions/workflows/ci.yml">
    <img src="https://github.com/wangsunlight/SunTools/actions/workflows/ci.yml/badge.svg" alt="CI" />
  </a>
  <a href="https://github.com/wangsunlight/SunTools/releases">
    <img src="https://img.shields.io/github/v/release/wangsunlight/SunTools?include_prereleases" alt="Release" />
  </a>
  <img src="https://img.shields.io/badge/platform-Windows%20%7C%20macOS-blue" alt="Platform" />
  <a href="./LICENSE">
    <img src="https://img.shields.io/badge/license-Apache--2.0-green" alt="License" />
  </a>
</p>

<p>
  <a href="./README_EN.md">English</a> ·
  <a href="#界面预览">界面预览</a> ·
  <a href="#功能特性">功能特性</a> ·
  <a href="#安装与使用">安装使用</a> ·
  <a href="#快捷键">快捷键</a> ·
  <a href="#从源码构建">从源码构建</a> ·
  <a href="#参与贡献">参与贡献</a>
</p>

<br />

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="./docs/images/launcher-dark.png" />
  <source media="(prefers-color-scheme: light)" srcset="./docs/images/launcher-light.png" />
  <img src="./docs/images/launcher-dark.png" alt="SunTools 启动器主界面" width="760" />
</picture>

</div>

---

**SunTools** 是一款面向 Windows 与 macOS 的原生桌面效率应用。无需登录账号、不含遥测上报，所有配置与索引数据均保存在本地，可完全离线使用。

## 界面预览

<table>
  <tr>
    <td align="center" width="50%">
      <img src="./docs/images/search-color.png" alt="颜色转换" /><br />
      <sub><b>内联颜色转换</b> · HEX / RGB / HSL 互转与 Tailwind 色名匹配</sub>
    </td>
    <td align="center" width="50%">
      <img src="./docs/images/search-qr.png" alt="二维码生成" /><br />
      <sub><b>内联二维码生成</b> · 输入即预览，一键复制图片或保存 PNG</sub>
    </td>
  </tr>
  <tr>
    <td align="center" width="50%">
      <img src="./docs/images/json-dark.png" alt="JSON 格式化" /><br />
      <sub><b>JSON 工具</b> · 格式化、压缩、语法高亮与实时校验</sub>
    </td>
    <td align="center" width="50%">
      <img src="./docs/images/diff-dark.png" alt="文本与 JSON 差异对比" /><br />
      <sub><b>文本 / JSON 差异对比</b> · 行级高亮与 Key 排序语义 Diff</sub>
    </td>
  </tr>
  <tr>
    <td align="center" width="50%">
      <img src="./docs/images/regex-dark.png" alt="正则测试" /><br />
      <sub><b>正则测试</b> · 实时匹配、常用模板与命名捕获组</sub>
    </td>
    <td align="center" width="50%">
      <img src="./docs/images/hash-dark.png" alt="哈希校验" /><br />
      <sub><b>哈希校验</b> · 单次计算 MD5 / SHA / SM3 / CRC32，支持文件校验</sub>
    </td>
  </tr>
  <tr>
    <td align="center" width="50%">
      <img src="./docs/images/timestamp-dark.png" alt="时间戳转换" /><br />
      <sub><b>时间戳转换</b> · 实时时钟与多格式时间互转</sub>
    </td>
    <td align="center" width="50%">
      <img src="./docs/images/json-light.png" alt="浅色主题" /><br />
      <sub><b>深浅色主题</b> · 支持浅色、深色与跟随系统自动切换</sub>
    </td>
  </tr>
</table>

## 功能特性

### 启动器与搜索

- **多屏跟随与流畅交互**：在当前鼠标所在显示器呼出主窗口，支持失焦自动隐藏、`Esc` 逐级返回、开机静默启动（`--silent`），以及按 `Ctrl/Cmd + D` 将任意工具保留当前状态分离为独立窗口。
- **中文拼音模糊匹配**：支持全拼、首字母模糊搜索，并结合使用频率与近期度（Frecency）动态排序。
- **全量应用发现**：自动提取并缓存应用图标。Windows 扫描开始菜单、Microsoft Store / UWP / MSIX 应用及自定义目录；macOS 扫描 `/Applications`、`/System/Applications`、`~/Applications` 及自定义目录。
- **动作面板**：在任意搜索结果上按 `Ctrl/Cmd + K` 或右键可打开动作面板，支持打开、管理员身份运行（Windows）、打开所在目录、复制路径、复制文本/图片内容、独立窗口打开及固定到首页。
- **首页与首启引导** 首次启动时可选择「开发者」或「通用」预设，并检查快捷键冲突。之后可在搜索结果中右键固定常用应用和工具。
- **可视化快捷键录制**：在设置中点击即可直接按下按键录制（支持 `F1`–`F12`），支持冲突校验、清除与一键恢复默认。

### 剪贴板智能识别

- 呼出启动器时自动识别剪贴板中的 JSON、10/13 位时间戳、日期、JWT（含过期状态）、颜色值、URL 与算式，并提供一键直达操作。
- 在「偏好设置 → 常规」开启「呼出时识别剪贴板」后，点击「忽略应用」管理名单。关闭识别会保留名单。默认忽略 1Password、Bitwarden、KeePass 等密码管理器，Windows 下同时遵循系统剪贴板排除标记。

### 截图、标注与贴图

- **窗口吸附与多屏适配**：每块屏幕独立覆盖层，适配混合 DPI；悬停自动高亮可见窗口并单击吸附，也支持自由拖拽框选。
- **标注与微调**：提供放大镜像素取色（`C` 复制 HEX），矩形、椭圆、箭头、画笔、马赛克、文字、序号等标注工具，支持撤销/重做、方向键 `1px`（`Shift` `10px`）微调选区，以及保存为 PNG / JPG / WebP。
- **原地贴图与剪贴板贴图**：截图后按 `Ctrl/Cmd + T`（或 `P`）在原坐标原地贴图；通过全局热键 `Alt/Option + P` 可将剪贴板中的图片或纯文本直接渲染为悬浮贴图。贴图支持滚轮缩放、`Shift + 滚轮` 调整透明度、旋转 90°、OCR、鼠标穿透等操作，并可在系统托盘统一显示/隐藏或取消穿透。
- **离线 OCR 与扫码**：直接调用系统原生识别能力（Windows `Windows.Media.Ocr` / macOS Vision），无需额外下载识别模型；支持框选二维码一键解码并打开链接。

### 内置离线工具

| 工具 | 说明 |
| :--- | :--- |
| **JSON 工具** | 格式化、压缩、语法高亮、实时校验与行列错误定位，支持从剪贴板一键导入 |
| **编解码** | Base64、URL、Unicode、Hex、HTML Entity 编码与解码 |
| **哈希校验** | MD5、SHA-1、SHA-256、SHA-512、SM3（国密）、CRC32，支持文件流式计算与期望值自动比对 |
| **对称加解密** | AES-128-GCM、AES-256-GCM、AES-128-CBC、SM4-CBC（支持 Base64 / Hex 输出） |
| **JWT 解析** | Header / Payload 解码与过期状态校验 |
| **正则测试** | 实时匹配、`i` / `m` / `s` 标志切换、常用模板、捕获组提取与替换预览 |
| **文本 / JSON 差异对比** | 行级差异高亮与统计（`+` / `-` / `=`）、JSON Key 排序语义 Diff、左右交换、复制 Unified Diff |
| **文件搜索** | 支持 `*.ext` / `ext:` 过滤、打开、定位与文本/图片预览；macOS 复用 Spotlight，Windows 支持 Everything IPC 与内置免提权 SQLite FTS5 索引 |
| **时间戳转换** | 实时时钟，支持 Unix 秒 / 毫秒、本地时间、UTC、RFC 3339 互转 |

### 编辑与结果

- **JSON** 保留原始数字写法，遇到重复键会指出问题并保留原文。格式化、压缩或清空后，可在编辑器内按 `Ctrl/Cmd + Z` 撤销。
- **加解密** 请先输入或生成密钥并单独保存。每次加密都会生成新的随机 IV，输出形如 `st1:<IV 的十六进制>:<密文>`。解密时使用相同算法、密钥和 Base64 或 Hex 格式。只有旧版裸密文需要手动填写 IV。
- **Diff 与正则** 分别最多预览 5,000 行和 500 条匹配。统计、导出差异和复制全部匹配使用完整输入。JSON 对比与导出都会先排序对象键。
- **文件搜索** 在「偏好设置 → 搜索与诊断」管理应用目录和 Windows 内置索引。检测到 Everything 运行时可切换优先使用它。内置索引启动后会核对目录。单轮最多扫描 15 万项，达到上限或遇到无法读取的目录时会提示索引不完整并保留历史条目。文本预览仅读取前 8 KiB。
- **截图** 取消保存或导出失败后可继续编辑选区。识别结果弹窗内按 `Enter` 复制文本并关闭，按 `Esc` 返回选区。

### 搜索框内联工具

无需打开完整面板，在主搜索框输入即可获得即时结果：

- **随机生成**：`uuid` / `uuid7` / `nanoid [长度]` / `pwd [长度]`，回车直接复制。
- **颜色转换**：输入 `#HEX`、`rgb()` 或 `hsl()`，实时互转并匹配最接近的 Tailwind 色名。
- **二维码生成**：输入 `qr <内容>` 或网址，右侧实时预览并支持复制图片或保存 PNG。
- **常用换算与系统命令**：表达式计算、单位/进制换算，以及锁屏、睡眠、清空回收站、切换深浅色等快捷命令。

### 隐私与诊断

- 链接、二维码、算式和时间戳按功能累计使用次数。直接打开 JSON 工具时不会自动读取剪贴板。
- 所有配置、常用度记录与本地文件索引均存储在用户目录下的 SQLite 数据库（WAL 模式）。
- 运行日志按天保存在本地 `logs` 目录，默认保留最近 7 天并记录异常堆栈。在「偏好设置 → 搜索与诊断」可以打开日志或复制诊断信息。

## 安装与使用

前往 [Releases](https://github.com/wangsunlight/SunTools/releases) 页面下载对应平台的安装包：

- **Windows (x86_64)**：`.exe`（NSIS 安装包）或 `-portable.zip` 便携版
- **macOS (Apple Silicon，12.0+)**：`.dmg` 镜像
- 每次发布均附带 `SHA256SUMS.txt` 校验文件

### 首次运行说明

当前预构建安装包尚未配置付费代码签名与 Apple Developer 公证证书：

- **Windows**：若弹出 SmartScreen 提示，点击「更多信息 → 仍要运行」即可。
- **macOS**：若提示无法验证开发者，请在「系统设置 → 隐私与安全性」中允许打开；使用截图与 OCR 功能前需授予「屏幕录制」权限。

## 快捷键

| 操作 | Windows | macOS |
| :--- | :--- | :--- |
| 呼出 / 隐藏主搜索框 | `Alt + Space` | `Option + Space` |
| 触发屏幕截图 | `Alt + A` | `Option + A` |
| 贴图剪贴板（图片 / 文本） | `Alt + P` | `Option + P` |
| 打开动作面板 | `Ctrl + K` / 右键 | `Cmd + K` / 右键 |
| 分离当前工具为独立窗口 | `Ctrl + D` | `Cmd + D` |
| 搜索结果翻页 | `PageUp` / `PageDown` | `PageUp` / `PageDown` |
| 动作面板中选择下一项 / 上一项 | `Tab` / `Shift + Tab` | `Tab` / `Shift + Tab` |
| 文件搜索中选中关键词 / 复制路径 | `Ctrl + L` / `Ctrl + Shift + C` | `Cmd + L` / `Cmd + Shift + C` |
| 跳到预览中的下一处 / 上一处差异 | `F3` / `Shift + F3` | `F3` / `Shift + F3` |
| JSON 格式化、编码或加密 | `Ctrl + Enter` | `Cmd + Enter` |
| 解码或解密 | `Ctrl + Shift + Enter` | `Cmd + Shift + Enter` |
| 哈希校验中选择文件 | `Ctrl + O` | `Cmd + O` |
| 返回上一级 / 隐藏 | `Esc` | `Esc` |
| 截图取色 / 保存 / 原地贴图 | `C` / `Ctrl + S` / `Ctrl + T` | `C` / `Cmd + S` / `Cmd + T` |
| 截图微调选区 / 切换标注工具 | `方向键` / `1–8` | `方向键` / `1–8` |
| 贴图缩放 / 透明度 / 右键菜单 | `滚轮` / `Shift + 滚轮` / 右键 | `滚轮` / `Shift + 滚轮` / 右键 |

> 所有全局热键均可在「偏好设置 → 常规 → 全局快捷键」中自定义录制。

## 命令行参数

已有实例时，`--settings`、`--screenshot` 和 `--open` 会转交给该实例。指定工具会在独立窗口打开，`--silent` 不唤起主窗口。

| 参数 | 说明 |
| :--- | :--- |
| `--silent` | 静默启动到系统托盘（开机自启默认附加） |
| `--open=<tool>` | 启动并直接打开指定工具：`json`、`crypto`、`hash`、`cipher`、`jwt`、`files`、`timestamp`、`regex`、`diff`、`settings` |
| `--theme=<mode>` | 临时指定外观主题：`light`、`dark`、`system` |
| `--screenshot` | 启动并直接进入截图模式 |
| `--settings` | 启动并打开独立设置窗口 |
| `--allow-multi` | 跳过单实例检查（主要用于本地调试） |

## 从源码构建

### 环境要求

- **Rust**：最新 `stable` 工具链（edition 2024，含 `rustfmt` 与 `clippy`）
- **Windows**：Visual Studio C++ Build Tools（含 Windows SDK）
- **macOS**：Xcode Command Line Tools（macOS 12.0+）

### 常用命令

```bash
git clone https://github.com/wangsunlight/SunTools.git
cd SunTools

# 启动开发版
cargo run --locked -p suntools-app

# 运行测试与检查
cargo test --workspace --locked --features suntools-app/ui-tests
cargo fmt --all -- --check
cargo clippy --workspace --locked --all-targets --features suntools-app/ui-tests -- -D warnings

# 构建 Release 版本
cargo build --locked --release -p suntools-app

# 打包安装包（需先执行 cargo install cargo-packager --locked）
cargo packager --release
```

## 项目结构

```text
crates/
├── suntools-app       # 桌面端入口、窗口管理、托盘、全局热键与界面视图
├── suntools-core      # 核心引擎、配置管理、SQLite 存储与 Frecency 排序
├── suntools-plugin    # 插件清单、工具接口契约与拼音模糊匹配
├── suntools-platform  # Windows / macOS 平台能力适配（窗口、应用扫描、OCR、系统命令等）
├── suntools-capture   # 多屏截图、标注渲染与贴图卡片生成
├── suntools-search    # 应用搜索、Spotlight / Everything 桥接与本地 FTS5 文件索引
└── suntools-tools     # 内置工具业务逻辑（JSON、加解密、正则、Diff、时间戳等）
```

## 参与贡献

欢迎提交 Issue 报告问题、在 [Discussions](https://github.com/wangsunlight/SunTools/discussions) 提出功能建议，或直接发起 Pull Request。提交代码前请先阅读 [CONTRIBUTING.md](./CONTRIBUTING.md)。

## 致谢

SunTools 的界面与基础能力得益于众多优秀的开源项目，包括 [GPUI](https://github.com/zed-industries/gpui) 与 [gpui-component](https://github.com/longbridge/gpui-kit) 等。

## 开源协议

本项目基于 [Apache License 2.0](./LICENSE) 开源。
