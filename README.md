<div align="center">

<img src="./assets/icon.png" alt="SunTools" width="84" height="84" />

# SunTools

**跨平台、本地优先的开源桌面效率启动器与工具箱**

集应用和工具搜索、剪贴板智能识别、截图贴图、离线 OCR 与常用开发工具于一体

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

**SunTools** 是一款面向 Windows 与 macOS 的原生桌面效率应用。无需登录账号、不含遥测上报，所有配置与索引数据均保存在本地。核心工具可离线使用，公网 IP 归属地查询需要联网。

## 界面预览

<table>
  <tr>
    <td align="center" width="50%">
      <img src="./docs/images/search-qr.png" alt="二维码生成" /><br />
      <sub><b>内联二维码生成</b> · 输入即预览，一键复制图片或保存 PNG</sub>
    </td>
    <td align="center" width="50%">
      <img src="./docs/images/password.png" alt="密码生成" /><br />
      <sub><b>密码生成</b> · 自定义长度与字符类型，一键重新生成与复制</sub>
    </td>
  </tr>
  <tr>
    <td align="center" width="50%">
      <img src="./docs/images/json-dark.png" alt="JSON 格式化" /><br />
      <sub><b>JSON 工具</b> · 格式化、压缩、语法高亮与实时校验</sub>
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

- **多屏跟随与流畅交互**：在当前鼠标所在显示器呼出主窗口，支持失焦自动隐藏、`Esc` 逐级返回、开机静默启动（`--silent`），以及按 `Ctrl/Cmd + Shift + O` 将任意工具保留当前状态分离为独立窗口。
- **中文拼音模糊匹配** 应用和工具支持全拼、首字母和模糊搜索，结合使用频率与近期使用情况排序。应用扫描完成后，搜索结果和首页固定项会自动刷新。
- **全量应用发现**：自动提取并缓存应用图标。Windows 扫描开始菜单、Microsoft Store / UWP / MSIX 应用及自定义目录；macOS 扫描 `/Applications`、`/System/Applications`、`~/Applications` 及自定义目录。
- **[动作面板](./docs/images/app-menu.png)** 右键或按 `Ctrl/Cmd + K` 打开菜单。直接右键另一项即可切换目标，点击空白处关闭。可按项目类型选择固定到首页、打开所在目录、复制路径或在独立窗口中打开。Windows 应用还可以选择「以管理员身份打开」，部分应用可能不支持此操作。
- **移动窗口**：拖动左上角的 SunTools 标题、工具栏空白处或侧栏下方空白处即可移动窗口。
- **首页与首启引导**：首次启动时可选择「开发者」或「通用」预设，并检查快捷键冲突。之后可在搜索结果中右键固定常用应用和工具，最多 12 项。取消所有固定项后，首页会保留空列表。
- **可视化快捷键录制**：在设置中点击即可直接按下按键录制（支持 `F1`–`F12`），支持冲突校验、清除与一键恢复默认。新组合注册或保存失败时保留原快捷键。

### 剪贴板智能识别

- 唤起主窗口或从搜索、工具返回首页时，SunTools 通过系统剪贴板读取当前可粘贴的文本。所有应用都使用同一规则，包括来自密码管理器或带敏感标记的文本。
- 本地识别 256 KiB 以内的 JSON、10/13 位或带单位的时间戳、日期、Cron 表达式、JWT、IP 地址、URL 与算式，匹配时显示操作建议。普通文本不会直接出现在首页。HTTP 和 HTTPS 链接支持内网主机名和中文域名。默认只显示协议、主机和非默认端口，点击「详情」可展开经过脱敏的预览。
- 静默启动、直接进入设置、截图或独立工具窗口时，不会触发启动器的剪贴板识别。启动器不在后台监听剪贴板，也不保存剪贴板历史。

### 截图、标注与贴图

- **窗口吸附与多屏适配**：每块屏幕独立覆盖层并优先聚焦当前光标所在屏幕，适配混合 DPI；悬停自动高亮可见窗口（带非对称缝隙防抖）并单击吸附，拖拽框选时按住 `Space` 可实时平移整个选区，未框选前按 `R` 可复用本次会话中的上次选区。
- **像素放大镜与取色**：悬停或拖拽调整选区边界时自动显示 11×11 物理像素放大镜、实时坐标与 `#RRGGBB` 色值预览，按 `Shift + C` 一键复制光标像素色值。
- **标注样式** 点击工具图标或按快捷键只选择工具，颜色面板保持收起。点工具旁的下箭头展开面板，再点一次收起。左侧圆点切换三档大小，右侧方块切换六种颜色。样式只影响后续标注。
- **选区微调与导出** 方向键每次移动选区 1 个原图像素，按住 `Shift` 时移动 10 个像素。支持撤销、重做和保存为 PNG、JPG 或 WebP。
- **原地贴图与剪贴板贴图**：截图后按 `Ctrl/Cmd + T`、`Ctrl/Cmd + P`、`P` 或贴图快捷键（默认 `Alt/Option + P`）可在原坐标原地贴图；在非截图状态下按贴图快捷键可将剪贴板中的图片或纯文本直接渲染为悬浮贴图。右键贴图可打开系统菜单。贴图支持滚轮缩放、`Shift + 滚轮` 调整透明度、旋转 90°、OCR 等操作，并可在系统托盘统一显示/隐藏全部贴图。
- **离线 OCR 与扫码**：直接调用系统原生识别能力（Windows `Windows.Media.Ocr` / macOS Vision），无需额外下载识别模型；支持框选二维码一键解码并打开链接。

### 内置离线工具

| 工具 | 说明 |
| :--- | :--- |
| **JSON 工具** | 粘贴有效 JSON 时自动按两空格缩进格式化，展开后超过 1 MiB 时保留原文。无效 JSON 保留原文并标注错误行列。支持手动格式化、压缩、语法高亮与实时校验 |
| **编解码** | Base64、URL、Unicode、Hex、HTML Entity 编码与解码 |
| **哈希校验** | MD5、SHA-1、SHA-256、SHA-512、SM3（国密）、CRC32，支持文件流式计算与期望值自动比对 |
| **对称加解密** | AES-128-GCM、AES-256-GCM、AES-128-CBC、SM4-CBC（支持 Base64 / Hex 输出） |
| **JWT 解析** | Header / Payload 解码与过期状态校验 |
| **时间戳转换** | 实时时钟，支持 Unix 秒、毫秒、微秒、纳秒与本地时间、UTC、RFC 3339 互转。可用 `s`、`ms`、`us`、`ns` 指定单位，例如 `1500ms`。UTC 年份超出 0000 至 9999 时，RFC 3339 栏会提示不可用 |
| **Cron 表达式** | 离线解析与可视化生成 5 位 Linux / Crontab、6/7 位 Spring / Quartz（含 `L` / `W` / `#` / `?` 与 `@daily` 等宏），实时展示中文语义、逐字段拆解、本地/UTC 未来 5–20 次触发时间与常用模板 |

### 编辑与结果

- **首页与工作区** 两套首页预设分别记住固定项和顺序。点击内嵌工具右上角的 `×` 隐藏工作区，草稿在本次运行期间保留在内存中，退出程序后清除。
- **复制结果** 所有文本输出框均为只读。拖选文字后按 `Ctrl/Cmd + C` 复制选中内容，按 `Ctrl/Cmd + A` 全选当前输出框。旁边的复制按钮可复制整段结果。截图识别时，复制选中文字会保留窗口，按 `Enter` 可复制全部并关闭。
- **JSON** 工具栏「粘贴」和 `Ctrl/Cmd + V` 都会替换选区或在光标处插入文本，有效内容会自动格式化。若格式化结果超过 1 MiB，编辑器会保留原文，仍可手动格式化。保留原始数字写法，遇到重复键会指出问题并保留原文。格式化、压缩或清空后，可在编辑器内按 `Ctrl/Cmd + Z` 撤销。
- **加解密** 请先输入或生成密钥并单独保存。每次加密都会生成新的随机 IV，输出形如 `st1:<IV 的十六进制>:<密文>`。解密时请粘贴完整的 `st1` 输出，并使用相同的算法、密钥和 Base64 或 Hex 格式。
- **截图** 取消保存或导出失败后可继续编辑选区。识别结果弹窗内按 `Enter` 复制文本并关闭，按 `Esc` 返回选区。

### 搜索框内联工具

无需打开完整面板，在主搜索框输入即可获得即时结果：

- **随机生成**：`uuid` / `uuid7` / `nanoid [长度]` / `pwd [长度]`，回车直接复制。
- **[二维码生成](./docs/images/qr-workspace.png)** 在二维码页输入文本或网址，即可预览、复制图片或保存 PNG。在搜索框输入 `qr <内容>` 可快速生成。
- **[二维码图片解析](./docs/images/qr-scan.png)** 搜索“扫码”或进入“二维码 → 图片解析”。点击“截图识别”，框选二维码，松开鼠标即可查看结果。按 `Esc` 或右键取消会保留上次结果。也可以选择文件、拖入图片或按 `Ctrl/Cmd + V` 粘贴截图。多码图片可用左右箭头切换结果，支持拖选文字或整段复制。
- **[密码生成](./docs/images/password.png)** 搜索“密码”或从侧栏打开。默认 16 位，支持 6 到 128 位，可分别选择大小写字母、数字和特殊符号，也可排除易混淆字符。调整选项会自动重新生成。离开页面前请复制需要的密码，工具不保存密码历史。
- **Cron 即时解析**：直接输入 `0 9 * * 1-5`、`@daily` 或 `cron <表达式>`，立即显示中文语义与最近一次触发时间（回车打开解析与生成页或直接复制触发时间）。
- **常用换算与系统命令** 支持算式、单位和进制换算，也可以锁屏、睡眠、清空回收站或切换深浅色。算式与日期格式重合时，加上 `calc` 前缀，例如 `calc 1000/10/2` 得到 `50`。中间计算会保留分数精度，结果需要舍入时会标注“近似”。直接输入 `0b1010`、`0o12` 或 `0xA` 都会得到十进制的 `10`。
- 重启、关机和清空回收站需要二次确认。松开 `Enter`，在 5 秒内再按一次即可确认。按 `Esc`、切换选项或窗口失焦会取消确认。
- 输入网址时，默认按 `Enter` 在浏览器中打开。选择二维码结果后按 `Enter` 复制二维码图片。

### IP 地址查询

- 在搜索框输入 `ip 8.8.8.8` 或直接粘贴 IPv4、IPv6 地址，选择查询结果并按回车。也可搜索 `ip` 或从侧栏打开工具，输入地址后点击「查询」。支持逐项复制或复制全部。
- 输入和剪贴板识别均在本地完成。提交查询后，公网 IPv4 默认通过 HTTPS 发送给 [cip.cc](https://www.cip.cc/)，查询失败时自动切换到 [ipwho.is](https://ipwhois.io/documentation)。公网 IPv6 直接通过 ipwho.is 查询。
- 两个标签页分别展示归属地和运营商。cip.cc 还会显示「数据二」「数据三」，ipwho.is 则提供所属机构和自治系统号（ASN）。切换标签可查询同一公网 IPv4，切回时复用已有结果，编辑地址后清空。归属地仅供参考，部分字段可能缺失。
- 私有、回环和保留地址仅在本地显示类型。使用统计仅记录工具 ID，查询地址和结果不写入历史记录。

### cURL 请求

- 搜索 `curl`、`http`、`api` 或「请求」打开工具，也可在搜索框直接输入 `curl <命令或 URL>`，或在首页通过剪贴板智能识别导入 `curl` 命令（仅预填表单，绝不自动发送请求）。
- 支持选择常见 HTTP 方法（`GET` / `POST` / `PUT` / `PATCH` / `DELETE` / `HEAD` / `OPTIONS`）、Query 参数与 URL 同步、自定义请求头、以及 `JSON` / `Text` / `Form` 请求体；支持一键导入剪贴板 `curl` 命令（兼容 Bash 与 Windows CMD DevTools 复制格式）、在 URL 栏直接粘贴 `curl` 自动解析，以及一键复制为 POSIX `curl` 命令。
- 响应区在发送请求后展开（支持上下拖动调整比例），展示状态码、耗时与体积，支持 JSON/HTML/YAML 语法高亮、JSON 格式化/原文切换、一键折叠、响应头逐项复制与请求中途取消；内嵌模式切换工具或关闭后不缓存请求与响应，仅独立窗口在关闭前保留当前会话，不落盘请求历史或敏感请求头，使用统计仅记录工具 ID。

### 隐私与诊断

- 链接、二维码、算式和时间戳按功能累计使用次数。应用启动和系统命令只有在操作成功后才会计次。直接打开 JSON 工具时不会自动读取剪贴板。
- 设置修改后立即写入数据目录的 `config.json`，使用次数和最近使用时间在后台批量写入 `usage.json`。两个文件均采用原子写入，读取失败时保留原文件。
- 运行日志按天保存在本地 `logs` 目录，默认保留最近 7 天并记录异常堆栈。在「偏好设置」中向下滚动到「诊断」，即可打开日志或复制诊断信息。

## 安装与使用

前往 [Releases](https://github.com/wangsunlight/SunTools/releases) 页面下载对应平台的安装包：

- **Windows (x86_64)**：`.exe`（NSIS 安装包）或 `-portable.zip` 便携版
- **macOS (Apple Silicon，12.0+)**：`.dmg` 镜像
- 应用内更新需要 `SHA256SUMS.txt` 和对应的安装包摘要。校验通过后才提供安装操作，缺少校验文件时可查看发布页。

### 首次运行说明

当前预构建安装包尚未配置付费代码签名与 Apple Developer 公证证书：

- **Windows**：若弹出 SmartScreen 提示，点击「更多信息 → 仍要运行」即可。
- **macOS**：安装时将 `SunTools.app` 拖入 `Applications`（应用程序）。由于未经过付费 Apple Developer 签名与公证（仅含免费 ad-hoc 签名），首次打开若提示**「已损坏，无法打开」**，请在终端执行以下命令移除隔离属性后重新打开：

  ```bash
  xattr -dr com.apple.quarantine /Applications/SunTools.app
  ```

  若仅提示「无法验证开发者」，在「系统设置 → 隐私与安全性」中点击允许打开即可；使用截图与 OCR 功能前需授予「屏幕录制」权限。

## 快捷键

| 操作 | Windows | macOS |
| :--- | :--- | :--- |
| 呼出 / 隐藏主搜索框 | `Alt + Space` | `Option + Space` |
| 触发屏幕截图 | `Alt + A` | `Option + A` |
| 贴图剪贴板（图片 / 文本） | `Alt + P` | `Option + P` |
| 打开动作面板 | `Ctrl + K` / 右键 | `Cmd + K` / 右键 |
| 工具面板内快速返回搜索 | `Ctrl + Shift + P` | `Cmd + Shift + P` |
| 分离当前工具为独立窗口 | `Ctrl + Shift + O` | `Cmd + Shift + O` |
| 关闭独立工具窗口 | `Ctrl + W` | `Cmd + W` |
| 搜索结果翻页 | `PageUp` / `PageDown` | `PageUp` / `PageDown` |
| 动作面板中选择下一项 / 上一项 | `Tab` / `Shift + Tab` | `Tab` / `Shift + Tab` |
| JSON 格式化、编码或加密 | `Ctrl + Enter` | `Cmd + Enter` |
| 解码或解密 | `Ctrl + Shift + Enter` | `Cmd + Shift + Enter` |
| 哈希校验中选择文件 | `Ctrl + O` | `Cmd + O` |
| 返回上一级 / 隐藏 | `Esc` | `Esc` |
| 截图保存 / 原地贴图 | `Ctrl + S` / `Alt + P`、`Ctrl + T`、`Ctrl + P` 或 `P` | `Cmd + S` / `Option + P`、`Cmd + T`、`Cmd + P` 或 `P` |
| 截图微调选区 / 切换标注工具 | `方向键` / `1–8` | `方向键` / `1–8` |
| 拖拽框选时平移选区 / 复用上次选区 / 取色 | 按住 `Space` / 未框选时按 `R` / `Shift + C` | 按住 `Space` / 未框选时按 `R` / `Shift + C` |
| 复制截图并关闭（任意标注工具） | 双击选区 | 双击选区 |
| 移动 / 关闭贴图 | 左键拖动图片 / 双击图片或 `Esc` | 拖动图片 / 双击图片或 `Esc` |
| 贴图缩放 / 透明度 / 右键菜单 | `滚轮` / `Shift + 滚轮` / 右键 | `滚轮` / `Shift + 滚轮` / 右键 |

> 所有全局热键均可在「偏好设置 → 全局快捷键」中自定义录制。

## 命令行参数

已有实例时，`--settings`、`--screenshot` 和 `--open` 会转交给该实例。指定工具会在独立窗口打开，`--silent` 不唤起主窗口。

| 参数 | 说明 |
| :--- | :--- |
| `--silent` | 静默启动到系统托盘（开机自启默认附加） |
| `--open=<tool>` | 直接打开指定工具，支持 `json`、`qr`（`qrcode`）、`password`（`pwd`）、`ip`、`curl`（`http`）、`crypto`、`hash`、`cipher`、`jwt`、`timestamp`（`ts`）、`cron`（`crontab`）、`settings`（`prefs`） |
| `--theme=<mode>` | 临时指定外观主题：`light`、`dark`、`system` |
| `--screenshot` | 启动并直接进入截图模式 |
| `--settings` | 启动并打开独立设置窗口 |
| `--allow-multi` | 跳过单实例检查（主要用于本地调试） |

## 从源码构建

### 环境要求

- **Rust**：`1.91+`（edition 2024，仓库根目录已通过 `rust-toolchain.toml` 锁定工具链版本并包含 `rustfmt` 与 `clippy`）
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
# Windows（生成 NSIS 安装包）：
cargo packager --config Packager.toml --formats nsis
# macOS（生成 SunTools.app，DMG 组装流程见 .github/workflows/release.yml）：
MACOSX_DEPLOYMENT_TARGET=12.0 cargo packager --config Packager.toml --formats app
```

## 项目结构

```text
crates/
├── suntools-app       # 桌面端入口、窗口管理、托盘、全局热键与界面视图
├── suntools-core      # 核心引擎、JSON 配置与使用频率排序
├── suntools-plugin    # 插件清单、工具接口、拼音模糊匹配与共享 JSON 解析器
├── suntools-platform  # Windows / macOS 平台能力适配（窗口、应用扫描、OCR、系统命令等）
├── suntools-capture   # 多屏截图、标注渲染与贴图卡片生成
├── suntools-search    # 应用发现、拼音搜索与结果排序
└── suntools-tools     # 内置工具业务逻辑（计算器、加解密、时间戳等）
```

## 参与贡献

欢迎提交 Issue 报告问题、在 [Discussions](https://github.com/wangsunlight/SunTools/discussions) 提出功能建议，或直接发起 Pull Request。提交代码前请先阅读 [CONTRIBUTING.md](./CONTRIBUTING.md)。

## 致谢

SunTools 的界面与基础能力得益于众多优秀的开源项目，包括 [GPUI](https://github.com/zed-industries/gpui) 与 [gpui-component](https://github.com/longbridge/gpui-kit) 等。

## 开源协议

本项目基于 [Apache License 2.0](./LICENSE) 开源。
