# SunTools

<p align="center">
  <strong>A cross-platform, local-first productivity launcher written in pure Rust (GPUI)</strong><br/>
  Combining instant search, smart clipboard detection, window-snapping screenshots & pinning, offline OCR, and everyday developer utilities
</p>

<p align="center">
  <a href="./README.md">简体中文</a> ·
  <a href="#highlights">Highlights</a> ·
  <a href="#default-shortcuts">Shortcuts</a> ·
  <a href="#comparison">Comparison</a> ·
  <a href="#development--build">Build</a> ·
  <a href="https://github.com/suntools-dev/SunTools/discussions">Feature Voting</a>
</p>

> **No account · No telemetry · 100% offline · Apache-2.0**  
> All data stays in a local SQLite (WAL) database. The Windows `x86_64` release single binary is **37.95 MB** (including GPUI rendering and native offline tooling), ideal for privacy-conscious developers and air-gapped environments (including SM3 / SM4).

## Highlights

### Launcher & Productivity
- **100% Pure Rust & GPU-Accelerated**: Built on [GPUI](https://github.com/zed-industries/gpui) and [gpui-component](https://github.com/longbridge/gpui-kit) — no Electron, no WebView.
- **Cursor-Aware Multi-Monitor Launch**: Opens centered on the monitor holding the mouse cursor (`Alt + Space` on Windows / `Option + Space` on macOS). Supports `--silent` auto-start, hide-on-blur, `Esc` step-back, and `Ctrl/Cmd + D` to detach any tool into a standalone window **without losing state**.
- **Privacy-Aware Smart Clipboard Banner**: Toggleable in Settings with an ignored-apps list (pre-populated with 1Password, Bitwarden, KeePass, KeePassXC, etc.) plus Windows clipboard exclusion marker detection. Detects JSON, Unix timestamps, dates, JWT (with expiry badge), colors, URLs, and math expressions.
- **Pinyin Fuzzy Search & Action Panel**: Powered by `nucleo-matcher`, `pinyin`, and Frecency ranking. Press `Ctrl/Cmd + K` (or right-click) on any result for actions: open, run as administrator (Windows), reveal in folder, copy path, copy file content (text/image), open detached, or pin/unpin to home.
- **Customizable Home & First-Run Onboarding**: Switch between Developer and General presets, pin favorite apps/tools, access a "Recent" strip, and resolve hotkey conflicts during first launch.
- **Native App Discovery & Real Icons**: Extracts and caches real PNG app icons. Windows indexes Start Menu shortcuts, **Microsoft Store / UWP / MSIX apps**, and custom directories; macOS indexes `/Applications`, `/System/Applications`, `~/Applications`, and custom directories.
- **Click-to-Record Hotkeys**: Click any shortcut slot in Settings and press your key combo directly (supports `F1`–`F12`), with conflict checks, reset, and clear.

### Screenshot & Pinning
- **Automatic Window Snapping**: `Alt/Option + A` freezes every monitor in an independent mixed-DPI overlay. Hover to highlight visible windows and click to snap, or drag freely.
- **Annotations & Keyboard Precision**: Pixel magnifier color picker (`C` to copy HEX), rectangle, ellipse, arrow, brush, mosaic, text, and numbered badges (`1`–`8` or `V/R/E/A/B/M/T/N`), arrow-key `1px` nudging (`Shift` for `10px`), undo/redo, and `Ctrl/Cmd + S` save (PNG/JPG/WebP).
- **In-Place Pinning & Pin Clipboard**: Press `Ctrl/Cmd + T` (or `P`) to pin a screenshot right at its original screen coordinates. Press `Alt/Option + P` globally to pin the current clipboard **image or plain text** as a floating note card. Pin windows support scroll zoom, `Shift + Scroll` opacity, right-click menu (copy, save, OCR, rotate 90°, click-through, reset, close), and tray toggles to show/hide or restore click-through for all pins.
- **Offline OCR & QR Decoding**: Uses native OS engines (WinRT `Windows.Media.Ocr` on Windows, Vision `VNRecognizeTextRequest` on macOS) with **zero bundled ML models**, plus pure-Rust QR code decoding with one-click copy or URL launch.

### Built-in Offline Utilities
- **JSON**: Format, minify, live validation with line/column errors, and quick paste.
- **Crypto & Encoding**: Base64 / URL / Unicode / Hex / **HTML Entity**; MD5 / SHA-1/256/512 / HMAC-SHA256 / CRC32 / **SM3** (with streaming file hashing); AES-GCM/CBC / ChaCha20-Poly1305 / **SM4**; JWT decode & expiry check.
- **Regex Tester**: Live matching, `i`/`m`/`s` flags, common templates, capture groups, and replace preview.
- **Text / JSON Diff**: Line-by-line diff with stats (`+` / `-` / `=`), **key-sorted semantic JSON diff**, swap sides, and unified diff copy.
- **Fast File Search**: `*.ext` / `ext:` filtering, preview, and reveal. Uses Spotlight (`mdfind`) on macOS; Everything IPC bridge plus an unprivileged SQLite FTS5 indexer on Windows (with stale-entry pruning on rebuild, 300ms debounced watcher, custom ignored directories, and configurable max results).
- **Inline Micro-Tools**:
  - **Generators**: Type `uuid`, `uuid7`, `nanoid [len]`, or `pwd [len]` and press Enter to copy.
  - **Color Converter**: Type `#HEX`, `rgb()`, or `hsl()` for instant conversions and the nearest **Tailwind** color token.
  - **QR Generator**: Type `qr <text>` or any URL for a live preview and one-click copy/save PNG.
  - **Calculator / Radix / Unit Converter**, **Timestamp Converter**, and **System Commands** (lock, sleep, empty trash, toggle dark mode, etc.).

### Logging & Diagnostics
- Daily rolling logs are written to the local `logs` directory (keeping the last 7 days) alongside a panic hook. Settings provides one-click **Open Logs** and **Copy Diagnostics** buttons.

## Comparison

| Aspect | SunTools | uTools | Raycast | PowerToys Run | Snipaste |
| :--- | :---: | :---: | :---: | :---: | :---: |
| License | **Apache-2.0** | Proprietary | Proprietary | MIT | Proprietary |
| Stack | **Pure Rust + GPUI** | Electron | Swift (macOS) | .NET / WPF | C++ / Qt |
| Platforms | Win + macOS | Win + macOS + Linux | macOS (Win beta) | Windows only | Win + macOS |
| No login / Offline | **Yes** | Account required | Partial cloud | **Yes** | **Yes** |
| Chinese Pinyin search | **Built-in** | Built-in | Limited | Weak | — |
| Snap screenshot + pin | **Built-in** | Plugin | No | No | **Built-in** |
| Native offline OCR | **Built-in** | Plugin | No | Separate tool | Paid/limited |
| SM3 / SM4 | **Built-in** | Plugin | No | No | — |

## Default Shortcuts

| Action | Windows | macOS |
| :--- | :--- | :--- |
| Toggle launcher | `Alt + Space` | `Option + Space` |
| Start screenshot | `Alt + A` | `Option + A` |
| Pin clipboard (image/text) | `Alt + P` | `Option + P` |
| Open action panel | `Ctrl + K` / Right-click | `Cmd + K` / Right-click |
| Detach tool to window | `Ctrl + D` | `Cmd + D` |
| Back / Hide | `Esc` | `Esc` |
| Pick color / Save / Pin in-place | `C` / `Ctrl + S` / `Ctrl + T` | `C` / `Cmd + S` / `Cmd + T` |
| Nudge selection / Switch tool | `Arrows` / `1–8` | `Arrows` / `1–8` |
| Pin zoom / Opacity / Menu | `Scroll` / `Shift + Scroll` / Right-click | `Scroll` / `Shift + Scroll` / Right-click |

## CLI Flags

- `--silent`: Start minimized to the system tray (used automatically by auto-start)
- `--open=<tool>`: Launch directly into `json`, `crypto`, `hash`, `cipher`, `jwt`, `files`, `timestamp`, `regex`, `diff`, or `settings`
- `--theme=<mode>`: Override theme (`light`, `dark`, `system`)
- `--screenshot`: Start straight into screenshot mode
- `--settings`: Open the Settings window on launch

## Development & Build

```bash
cargo test --workspace
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo run -p suntools-app
cargo build --release -p suntools-app
cargo packager --release
```

## Contributing & Feedback

Vote on upcoming built-in tools in [GitHub Discussions](https://github.com/suntools-dev/SunTools/discussions) or see [CONTRIBUTING.md](./CONTRIBUTING.md).

## License

Licensed under the [Apache License 2.0](./LICENSE).
