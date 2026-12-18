<div align="center">

<img src="./assets/icon.png" alt="SunTools" width="84" height="84" />

# SunTools

**A cross-platform, local-first, open-source productivity launcher and utility suite**

Instant search, smart clipboard detection, screenshot & pinning, offline OCR, and everyday developer tools in one place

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
  <a href="./README.md">简体中文</a> ·
  <a href="#screenshots">Screenshots</a> ·
  <a href="#features">Features</a> ·
  <a href="#installation">Installation</a> ·
  <a href="#shortcuts">Shortcuts</a> ·
  <a href="#building-from-source">Build</a> ·
  <a href="#contributing">Contributing</a>
</p>

<br />

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="./docs/images/launcher-dark.png" />
  <source media="(prefers-color-scheme: light)" srcset="./docs/images/launcher-light.png" />
  <img src="./docs/images/launcher-dark.png" alt="SunTools Launcher" width="760" />
</picture>

</div>

---

**SunTools** is a native desktop productivity application for Windows and macOS. It requires no account, collects no telemetry, stores all configuration and indexes locally, and works completely offline.

## Screenshots

<table>
  <tr>
    <td align="center" width="50%">
      <img src="./docs/images/search-color.png" alt="Color Converter" /><br />
      <sub><b>Inline Color Converter</b> · HEX / RGB / HSL conversion &amp; nearest Tailwind token</sub>
    </td>
    <td align="center" width="50%">
      <img src="./docs/images/search-qr.png" alt="QR Code Generator" /><br />
      <sub><b>Inline QR Generator</b> · Live preview with one-click copy or PNG export</sub>
    </td>
  </tr>
  <tr>
    <td align="center" width="50%">
      <img src="./docs/images/json-dark.png" alt="JSON Toolkit" /><br />
      <sub><b>JSON Toolkit</b> · Format, minify, syntax highlight &amp; live validation</sub>
    </td>
    <td align="center" width="50%">
      <img src="./docs/images/diff-dark.png" alt="Text and JSON Diff" /><br />
      <sub><b>Text / JSON Diff</b> · Line-level highlights &amp; key-sorted semantic diff</sub>
    </td>
  </tr>
  <tr>
    <td align="center" width="50%">
      <img src="./docs/images/regex-dark.png" alt="Regex Tester" /><br />
      <sub><b>Regex Tester</b> · Live matching, presets &amp; named capture groups</sub>
    </td>
    <td align="center" width="50%">
      <img src="./docs/images/hash-dark.png" alt="Hash Checksum" /><br />
      <sub><b>Hash Checksum</b> · MD5 / SHA / SM3 / CRC32 with streaming file hashing</sub>
    </td>
  </tr>
  <tr>
    <td align="center" width="50%">
      <img src="./docs/images/timestamp-dark.png" alt="Timestamp Converter" /><br />
      <sub><b>Timestamp Converter</b> · Live clock &amp; multi-format date conversion</sub>
    </td>
    <td align="center" width="50%">
      <img src="./docs/images/json-light.png" alt="Light Theme" /><br />
      <sub><b>Light &amp; Dark Themes</b> · Supports light, dark, and system-following appearance</sub>
    </td>
  </tr>
</table>

## Features

### Launcher & Search

- **Cursor-Aware Multi-Monitor Launch**: Opens centered on the monitor holding your mouse cursor. Supports hide-on-blur, `Esc` step-back navigation, silent startup to tray (`--silent`), and `Ctrl/Cmd + D` to detach any tool into a standalone window while preserving its state.
- **Fuzzy & Chinese Pinyin Search**: Matches full pinyin, initials, and fuzzy subsequences, ranked with Frecency.
- **Native App Discovery**: Extracts and caches application icons. Indexes Start Menu shortcuts, Microsoft Store / UWP / MSIX apps, and custom folders on Windows; `/Applications`, `/System/Applications`, `~/Applications`, and custom folders on macOS.
- **Action Panel**: Press `Ctrl/Cmd + K` or right-click any result to open, run as administrator (Windows), reveal in folder, copy path, copy text/image content, open in a detached window, or pin/unpin to home.
- **Home & Onboarding** Choose the Developer or General preset on first launch and check for shortcut conflicts. Later, right-click a search result to pin an app or tool to Home.
- **Click-to-Record Hotkeys**: Click any shortcut slot in Settings and press your key combination directly (including `F1`–`F12`), with conflict checks, clear, and reset-to-default.

### Smart Clipboard Detection

- Automatically detects JSON, 10/13-digit Unix timestamps, dates, JWTs (with expiry status), colors, URLs, and math expressions in your clipboard when opening the launcher, offering one-click actions.
- In **Settings → General**, enable clipboard detection to manage **Ignored Apps**. Turning detection off keeps the list. SunTools ignores password managers such as 1Password, Bitwarden and KeePass by default and respects Windows clipboard exclusion markers.

### Screenshot, Annotation & Pinning

- **Window Snapping & Mixed-DPI Displays**: Opens an independent overlay per monitor. Hover to highlight visible windows and click to snap, or drag to select freely.
- **Annotations & Precision Controls**: Pixel magnifier color picker (`C` to copy HEX), rectangle, ellipse, arrow, brush, mosaic, text, and numbered badges, undo/redo, `1px` arrow-key nudging (`Shift` for `10px`), and save as PNG, JPG, or WebP.
- **In-Place & Clipboard Pinning**: Press `Ctrl/Cmd + T` (or `P`) to pin a capture at its exact screen position, or press `Alt/Option + P` globally to pin the current clipboard image or plain text as a floating card. Supports scroll zoom, `Shift + Scroll` opacity, 90° rotation, OCR, click-through, and tray controls to show/hide or restore all pins.
- **Offline OCR & QR Decoding**: Uses native OS recognition engines (`Windows.Media.Ocr` on Windows, Vision on macOS) without bundling extra ML models, plus built-in QR code decoding with direct URL launch.

### Built-in Offline Utilities

| Utility | Description |
| :--- | :--- |
| **JSON Toolkit** | Format, minify, syntax highlight, live validation with line/column errors, and quick paste |
| **Encoding** | Base64, URL, Unicode, Hex, and HTML Entity encoding & decoding |
| **Hash Checksum** | MD5, SHA-1, SHA-256, SHA-512, SM3, and CRC32, with streaming file hashing and expected-hash verification |
| **Symmetric Cipher** | AES-128-GCM, AES-256-GCM, AES-128-CBC, and SM4-CBC (Base64 / Hex output) |
| **JWT Inspector** | Header/payload decoding and expiration check |
| **Regex Tester** | Live matching, `i` / `m` / `s` flags, common templates, capture groups, and replace preview |
| **Text / JSON Diff** | Line-level diff highlights & stats (`+` / `-` / `=`), key-sorted semantic JSON diff, swap sides, and unified diff copy |
| **File Search** | `*.ext` / `ext:` filtering, preview, and reveal; Spotlight on macOS, Everything IPC or an unprivileged local SQLite FTS5 indexer on Windows |
| **Timestamp Converter** | Live clock and conversion between Unix seconds/milliseconds, local time, UTC, and RFC 3339 |

### Editing and results

- **JSON** preserves numeric literals and reports duplicate keys without rewriting the input. Use `Ctrl/Cmd + Z` in the editor to undo formatting, minification or clearing.
- **Encryption** requires a key. Enter or generate one and save it separately. Each encryption generates a fresh IV and produces `st1:<hex IV>:<ciphertext>`. Use the same cipher, key and Base64 or Hex encoding to decrypt. Supply the IV manually for legacy ciphertext.
- **Diff and regex** preview up to 5,000 lines and 500 matches respectively. Totals, unified diff export and copying all matches use the full input. JSON comparison and export both sort object keys.
- **File search** Manage app folders and the built-in Windows index in **Settings → Search & Diagnostics**. When Everything is running, you can choose to use it first. The built-in index checks for changes on startup. Incomplete scans retain old entries and display a warning if the 150,000-entry limit is reached or a directory cannot be read. Text previews read at most 8 KiB.
- **Screenshots** retain the selection and annotations if saving is canceled or exporting fails. In an OCR or QR popup, press `Enter` to copy text and close, or `Esc` to return to the selection.

### Inline Search Tools

Type directly in the launcher for instant results:

- **Generators**: `uuid`, `uuid7`, `nanoid [length]`, or `pwd [length]` — press Enter to copy.
- **Color Converter**: `#HEX`, `rgb()`, or `hsl()` with instant conversion and nearest Tailwind color token.
- **QR Generator**: `qr <text>` or any URL for a live preview with copy-image and save-PNG actions.
- **Quick Conversions & System Commands**: Math expressions, radix/unit conversion, and system actions (lock, sleep, empty trash, toggle dark mode, etc.).

### Privacy & Diagnostics

- Usage history aggregates links, QR codes, calculations and timestamps by feature. Opening the JSON tool directly leaves the clipboard untouched.
- Settings, Frecency history, and local file indexes are stored in a local SQLite database (WAL mode).
- Logs rotate daily in the local `logs` directory (retaining the last 7 days) alongside a panic hook. Use **Settings → Search & Diagnostics** to open logs or copy diagnostic information.

## Installation

Download the installer for your platform from [Releases](https://github.com/wangsunlight/SunTools/releases):

- **Windows (x86_64)**: `.exe` (NSIS installer) or `-portable.zip` archive
- **macOS (Apple Silicon, 12.0+)**: `.dmg` disk image
- Every release includes a `SHA256SUMS.txt` checksum file

### First-Run Notes

Pre-built release binaries are not currently signed with paid code-signing certificates or Apple Developer notarization:

- **Windows**: If SmartScreen prompts on first launch, click **More info → Run anyway**.
- **macOS**: If macOS blocks the unverified developer, allow it in **System Settings → Privacy & Security**. Grant **Screen Recording** permission before using screenshot and OCR features.

## Shortcuts

| Action | Windows | macOS |
| :--- | :--- | :--- |
| Toggle launcher | `Alt + Space` | `Option + Space` |
| Start screenshot | `Alt + A` | `Option + A` |
| Pin clipboard (image / text) | `Alt + P` | `Option + P` |
| Open action panel | `Ctrl + K` / Right-click | `Cmd + K` / Right-click |
| Detach tool to window | `Ctrl + D` | `Cmd + D` |
| Page through results | `PageUp` / `PageDown` | `PageUp` / `PageDown` |
| Next / previous menu action | `Tab` / `Shift + Tab` | `Tab` / `Shift + Tab` |
| Select file query / copy selected path | `Ctrl + L` / `Ctrl + Shift + C` | `Cmd + L` / `Cmd + Shift + C` |
| Next / previous change in preview | `F3` / `Shift + F3` | `F3` / `Shift + F3` |
| Format JSON, encode or encrypt | `Ctrl + Enter` | `Cmd + Enter` |
| Decode or decrypt | `Ctrl + Shift + Enter` | `Cmd + Shift + Enter` |
| Select a file for hashing | `Ctrl + O` | `Cmd + O` |
| Back / Hide | `Esc` | `Esc` |
| Pick color / Save / Pin in-place | `C` / `Ctrl + S` / `Ctrl + T` | `C` / `Cmd + S` / `Cmd + T` |
| Nudge selection / Switch tool | `Arrows` / `1–8` | `Arrows` / `1–8` |
| Pin zoom / Opacity / Menu | `Scroll` / `Shift + Scroll` / Right-click | `Scroll` / `Shift + Scroll` / Right-click |

> All global hotkeys can be customized directly in **Settings → General → Global Shortcuts**.

## CLI Options

If SunTools is running, it receives `--settings`, `--screenshot` and `--open` requests. Tools open in a separate window. A silent launch leaves the existing window alone.

| Flag | Description |
| :--- | :--- |
| `--silent` | Start minimized to the system tray (used by auto-start) |
| `--open=<tool>` | Launch directly into `json`, `crypto`, `hash`, `cipher`, `jwt`, `files`, `timestamp`, `regex`, `diff`, or `settings` |
| `--theme=<mode>` | Override theme (`light`, `dark`, `system`) |
| `--screenshot` | Launch straight into screenshot mode |
| `--settings` | Open the standalone Settings window |
| `--allow-multi` | Bypass the single-instance check (useful for local debugging) |

## Building from Source

### Prerequisites

- **Rust**: Latest `stable` toolchain (edition 2024, with `rustfmt` and `clippy`)
- **Windows**: Visual Studio C++ Build Tools (with Windows SDK)
- **macOS**: Xcode Command Line Tools (macOS 12.0+)

### Commands

```bash
git clone https://github.com/wangsunlight/SunTools.git
cd SunTools

# Run in development mode
cargo run --locked -p suntools-app

# Run tests and checks
cargo test --workspace --locked --features suntools-app/ui-tests
cargo fmt --all -- --check
cargo clippy --workspace --locked --all-targets --features suntools-app/ui-tests -- -D warnings

# Build release binary
cargo build --locked --release -p suntools-app

# Package installers (requires: cargo install cargo-packager --locked)
cargo packager --release
```

## Project Structure

```text
crates/
├── suntools-app       # Desktop entrypoint, window management, tray, hotkeys & UI views
├── suntools-core      # Core engine, config, SQLite storage & Frecency ranking
├── suntools-plugin    # Plugin manifest, tool provider contract & pinyin fuzzy matching
├── suntools-platform  # Windows / macOS integrations (windows, app scan, OCR, system actions)
├── suntools-capture   # Multi-monitor capture, annotation rendering & pin text cards
├── suntools-search    # App search, Spotlight / Everything bridges & local FTS5 indexer
└── suntools-tools     # Built-in utility logic (JSON, crypto, regex, diff, timestamp, etc.)
```

## Contributing

Bug reports, feature requests, and pull requests are welcome. Join the conversation in [Discussions](https://github.com/wangsunlight/SunTools/discussions) or read [CONTRIBUTING.md](./CONTRIBUTING.md) before submitting a PR.

## Acknowledgments

SunTools builds on open-source projects including [GPUI](https://github.com/zed-industries/gpui) and [gpui-component](https://github.com/longbridge/gpui-kit).

## License

Licensed under the [Apache License 2.0](./LICENSE).
