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

**SunTools** is a native desktop productivity application for Windows and macOS. It requires no account, collects no telemetry, and stores all configuration and indexes locally. Core tools work offline. Public IP geolocation requires an internet connection.

## Screenshots

<table>
  <tr>
    <td align="center" width="50%">
      <img src="./docs/images/search-qr.png" alt="QR Code Generator" /><br />
      <sub><b>Inline QR Generator</b> · Live preview with one-click copy or PNG export</sub>
    </td>
    <td align="center" width="50%">
      <img src="./docs/images/password.png" alt="Password Generator" /><br />
      <sub><b>Password Generator</b> · Custom length and character sets with instant copy</sub>
    </td>
  </tr>
  <tr>
    <td align="center" width="50%">
      <img src="./docs/images/json-dark.png" alt="JSON Toolkit" /><br />
      <sub><b>JSON Toolkit</b> · Format, minify, syntax highlight &amp; live validation</sub>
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

- **Cursor-Aware Multi-Monitor Launch**: Opens centered on the monitor holding your mouse cursor. Supports hide-on-blur, `Esc` step-back navigation, silent startup to tray (`--silent`), and `Ctrl/Cmd + Shift + O` to detach any tool into a standalone window while preserving its state.
- **Fuzzy and Chinese Pinyin Search** matches app and tool names by full pinyin, initials and fuzzy subsequences, with usage-based ranking. Search results and pinned apps refresh when scanning finishes.
- **Native App Discovery**: Extracts and caches application icons. Indexes Start Menu shortcuts, Microsoft Store / UWP / MSIX apps, and custom folders on Windows; `/Applications`, `/System/Applications`, `~/Applications`, and custom folders on macOS.
- **[Action panel](./docs/images/app-menu.png)** Right-click or press `Ctrl/Cmd + K` to open the menu. Right-click another item to switch targets, or click outside to dismiss it. Depending on the item, you can pin it, reveal it in a folder, copy its path or open it in a separate window. On Windows, you can also run supported apps as administrator.
- **Moving the window** — Drag the SunTools name, an empty part of the toolbar, or the space below the sidebar items.
- **Home & Onboarding**: Choose the Developer or General preset on first launch and check for shortcut conflicts. Later, right-click a search result to pin an app or tool to Home. You can pin up to 12 items or leave the list empty.
- **Click-to-Record Hotkeys**: Click any shortcut slot in Settings and press your key combination directly (including `F1`–`F12`), with conflict checks, clear, and reset-to-default. Failed registration or saving preserves the previous shortcuts.

### Smart Clipboard Detection

- When you open the launcher or return home from a search or tool, SunTools reads the current text available for paste through the system clipboard. This includes text from password managers and text marked as sensitive.
- SunTools checks up to 256 KiB of text locally for JSON, Unix timestamps, dates, Cron expressions, JWTs, IP addresses, URLs and math expressions. Matching items get actions. Ordinary text stays off the home screen. HTTP and HTTPS links can use intranet hosts or international domain names. The preview initially shows only the scheme, host and any non-default port. Select Details for a redacted preview.
- Silent startup and direct launches of Settings, screenshots and standalone tools skip this check. The launcher does not monitor the clipboard in the background or save a clipboard history.

### Screenshot, Annotation & Pinning

- **Window Snapping & Mixed-DPI Displays**: Opens an independent overlay per monitor and focuses the cursor's display first. Hover to highlight visible windows (with gap-bridge anti-flicker hysteresis) and click to snap, drag freely (hold `Space` to pan the active selection in place), or press `R` before selecting to repeat the last crop from the current session.
- **Pixel Loupe & Color Picker**: Displays an 11×11 physical pixel magnifier with coordinates and `#RRGGBB` preview while hovering or resizing selection handles; press `Shift + C` to copy the pixel color under the cursor.
- **Annotation styles** Clicking a tool icon or pressing its shortcut selects the tool and keeps the color panel closed. Click the chevron beside the tool to open the panel, then click it again to close it. The dots on the left set one of three sizes, and the squares on the right offer six colors. Changes apply to new marks.
- **Selection adjustments and export** Arrow keys move the selection by one source image pixel, or ten with `Shift`. You can undo and redo edits and save as PNG, JPG, or WebP.
- **In-Place & Clipboard Pinning**: Press `Ctrl/Cmd + T`, `Ctrl/Cmd + P`, `P`, or your pin hotkey (default `Alt/Option + P`) during capture to pin at its exact screen position; outside screenshot mode, the pin hotkey pins the current clipboard image or plain text as a floating card. Supports scroll zoom, `Shift + Scroll` opacity, 90° rotation, OCR, and tray controls to show/hide all pins.
- **Offline OCR & QR Decoding**: Uses native OS recognition engines (`Windows.Media.Ocr` on Windows, Vision on macOS) without bundling extra ML models, plus built-in QR code decoding with direct URL launch.

### Built-in Offline Utilities

| Utility | Description |
| :--- | :--- |
| **JSON Toolkit** | Pasting formats valid JSON with two-space indentation up to 1 MiB of output. Invalid input stays intact with line and column errors. Includes manual formatting, minification, syntax highlighting and live validation. |
| **Encoding** | Base64, URL, Unicode, Hex, and HTML Entity encoding & decoding |
| **Hash Checksum** | MD5, SHA-1, SHA-256, SHA-512, SM3, and CRC32, with streaming file hashing and expected-hash verification |
| **Symmetric Cipher** | AES-128-GCM, AES-256-GCM, AES-128-CBC, and SM4-CBC (Base64 / Hex output) |
| **JWT Inspector** | Header/payload decoding and expiration check |
| **Timestamp Converter** | Convert Unix seconds, milliseconds, microseconds and nanoseconds to and from local time, UTC and RFC 3339. Add `s`, `ms`, `us` or `ns` to specify the unit, e.g. `1500ms`. RFC 3339 output is unavailable for UTC years outside 0000 through 9999. |
| **Cron Expressions** | Offline parser and visual builder supporting 5-field Linux/Crontab, 6/7-field Spring/Quartz (`L`, `W`, `#`, `?`), and `@daily`/`@hourly` macros, with human-readable summaries, field breakdowns, presets, and next 5–20 local/UTC run previews. |

### Editing and results

- **Home and workspace** Each home preset remembers its own pinned items and their order. The `×` button in an embedded tool hides the workspace. Drafts stay in memory until you quit SunTools.
- **Copying results** All text output fields are read-only. Drag to select text and press `Ctrl/Cmd + C` to copy it. Press `Ctrl/Cmd + A` to select the current field or use its copy button to copy the entire result. In a screenshot recognition popup, copying a selection keeps the popup open. Press `Enter` to copy the full result and close it.
- **JSON** Both the Paste button and `Ctrl/Cmd + V` replace the selection or insert at the cursor, then format valid JSON automatically. If the output would exceed 1 MiB, the original stays editable and you can still format it manually. The editor preserves numeric literals and reports duplicate keys without rewriting the input. Use `Ctrl/Cmd + Z` in the editor to undo formatting, minification or clearing.
- **Encryption** requires a key. Enter or generate one and save it separately. Each encryption generates a fresh IV and produces `st1:<hex IV>:<ciphertext>`. To decrypt, paste the full `st1` output and use the same cipher, key and Base64 or Hex encoding.
- **Screenshots** Right-click a pinned image to open the system menu. The capture overlay retains the selection and annotations if saving is canceled or exporting fails. In an OCR or QR popup, press `Enter` to copy text and close, or `Esc` to return to the selection.

### Inline Search Tools

Type directly in the launcher for instant results:

- **Generators**: `uuid`, `uuid7`, `nanoid [length]`, or `pwd [length]` — press Enter to copy.
- **[QR generator](./docs/images/qr-workspace.png)** Enter text or a URL to preview a QR code, copy the image or save a PNG. For quick previews, enter `qr <text>` in the launcher.
- **[QR image reader](./docs/images/qr-scan.png)** Search for `qrscan` or open the QR tool’s image tab. Click **Capture & Scan**, drag around a QR code on screen and release to see the result. Press `Esc` or right-click to cancel and keep the previous result. You can also choose a file, drop an image or paste a screenshot with `Ctrl/Cmd + V`. Decoding runs locally. Use the arrows to switch between codes, then select text or copy the full result.
- **[Password generator](./docs/images/password.png)** Search for `password` or open the tool from the sidebar. Choose 6 to 128 characters (16 by default), include uppercase letters, lowercase letters, digits or symbols, and optionally exclude similar characters. Changing an option generates a new password. Copy it before leaving the page. The tool keeps no password history.
- **Inline Cron Parsing**: Type a Cron expression like `0 9 * * 1-5`, `@daily`, or `cron <expr>` to inspect its schedule summary and next run time immediately (press Enter to open the Cron workspace or copy the next trigger timestamp).
- **Quick conversions and system commands** Calculate expressions, convert units and number bases, or run actions like lock, sleep, empty trash and toggle dark mode. For an expression that looks like a date, use the `calc` prefix. For example, `calc 1000/10/2` returns `50`. The calculator keeps fractions exact during arithmetic and labels rounded results as approximate. Enter `0b1010`, `0o12` or `0xA` to get decimal `10`.
- Restart, shutdown and emptying the trash require confirmation. Release `Enter` and press it again within five seconds. Pressing `Esc`, switching results or losing window focus cancels confirmation.
- For URLs, `Enter` opens the browser by default. Select the QR result and press `Enter` to copy the image.

### IP Address Lookup

- Type `ip 8.8.8.8` or paste an IPv4 or IPv6 address in the launcher and press Enter on the lookup action. You can also open the tool from the sidebar or by searching for `ip`. Copy individual fields or the entire result.
- Input and clipboard detection run locally. When you submit a public IPv4 address, SunTools sends it to [cip.cc](https://www.cip.cc/) over HTTPS by default and automatically switches to [ipwho.is](https://ipwhois.io/documentation) if the lookup fails. Public IPv6 addresses go directly to ipwho.is.
- Switch tabs to compare location and ISP results for the same public IPv4 address. The cip.cc tab also shows its two additional records, while the ipwho.is tab includes the organization and autonomous system number (ASN). Each tab keeps its result until you edit the address. Locations are approximate and some fields may be unavailable.
- SunTools identifies private, loopback and reserved addresses locally. Usage statistics store the tool ID and omit queried addresses and results.

### cURL Request

- Search for `curl`, `http`, or `api` to open the lightweight HTTP request workspace, type `curl <command or URL>` directly in the launcher, or import a copied `curl` command from the home clipboard banner (always prefills without auto-sending).
- Supports `GET` / `POST` / `PUT` / `PATCH` / `DELETE` / `HEAD` / `OPTIONS`, URL-synced query parameters, custom headers, and `JSON` / `Text` / `Form` bodies. Paste a `curl` command directly into the URL field or click **Import cURL** (compatible with Bash and Windows CMD DevTools exports), and export the current request back to a POSIX `curl` command in one click.
- The response pane opens after sending (with a draggable vertical splitter) and shows status codes, latency, response size, syntax-highlighted JSON/HTML/YAML bodies (with pretty/raw toggle and one-click JSON folding), and copyable response headers, or lets you cancel in-flight requests. Embedded sessions are not cached when switching tools or closing the launcher—only standalone windows retain state until closed. No request history or sensitive headers are written to disk, and usage statistics record only the tool ID.

### Privacy & Diagnostics

- Usage history aggregates links, QR codes, calculations and timestamps by feature. App launches and system commands count only when they succeed. Opening the JSON tool directly leaves the clipboard untouched.
- SunTools saves settings to `config.json` immediately and writes usage counts and timestamps to `usage.json` in batches. Both files are updated atomically. If either file cannot be read, SunTools leaves it untouched.
- Logs rotate daily in the local `logs` directory (retaining the last 7 days) alongside a panic hook. Scroll to **Diagnostics** in **Settings** to open logs or copy diagnostic information.

## Installation

Download the installer for your platform from [Releases](https://github.com/wangsunlight/SunTools/releases):

- **Windows (x86_64)**: `.exe` (NSIS installer) or `-portable.zip` archive
- **macOS (Apple Silicon, 12.0+)**: `.dmg` disk image
- In-app updates require a matching installer digest from `SHA256SUMS.txt`. Installation becomes available after verification. If the file is missing, the release page remains accessible.

### First-Run Notes

Pre-built release binaries are not currently signed with paid code-signing certificates or Apple Developer notarization:

- **Windows**: If SmartScreen prompts on first launch, click **More info → Run anyway**.
- **macOS**: Drag `SunTools.app` into `Applications`. Because release builds are only ad-hoc signed without paid Apple Developer signing or notarization, if macOS reports **"SunTools is damaged and can't be opened"**, remove the quarantine attribute in Terminal and reopen it:

  ```bash
  xattr -dr com.apple.quarantine /Applications/SunTools.app
  ```

  If macOS instead blocks an unverified developer, allow it in **System Settings → Privacy & Security**. Grant **Screen Recording** permission before using screenshot and OCR features.

## Shortcuts

| Action | Windows | macOS |
| :--- | :--- | :--- |
| Toggle launcher | `Alt + Space` | `Option + Space` |
| Start screenshot | `Alt + A` | `Option + A` |
| Pin clipboard (image / text) | `Alt + P` | `Option + P` |
| Open action panel | `Ctrl + K` / Right-click | `Cmd + K` / Right-click |
| Return to search from tool workspace | `Ctrl + Shift + P` | `Cmd + Shift + P` |
| Detach tool to window | `Ctrl + Shift + O` | `Cmd + Shift + O` |
| Close detached tool window | `Ctrl + W` | `Cmd + W` |
| Page through results | `PageUp` / `PageDown` | `PageUp` / `PageDown` |
| Next / previous menu action | `Tab` / `Shift + Tab` | `Tab` / `Shift + Tab` |
| Format JSON, encode or encrypt | `Ctrl + Enter` | `Cmd + Enter` |
| Decode or decrypt | `Ctrl + Shift + Enter` | `Cmd + Shift + Enter` |
| Select a file for hashing | `Ctrl + O` | `Cmd + O` |
| Back / Hide | `Esc` | `Esc` |
| Save / Pin screenshot in-place | `Ctrl + S` / `Alt + P`, `Ctrl + T`, `Ctrl + P`, or `P` | `Cmd + S` / `Option + P`, `Cmd + T`, `Cmd + P`, or `P` |
| Nudge selection / Switch tool | `Arrows` / `1–8` | `Arrows` / `1–8` |
| Pan while dragging / Repeat last crop / Pick HEX color | Hold `Space` / `R` (before selecting) / `Shift + C` | Hold `Space` / `R` (before selecting) / `Shift + C` |
| Copy the screenshot and close with any tool | Double-click the selection | Double-click the selection |
| Move / Close a pin | Drag the image / Double-click it or press `Esc` | Drag the image / Double-click it or press `Esc` |
| Pin zoom / Opacity / Menu | `Scroll` / `Shift + Scroll` / Right-click | `Scroll` / `Shift + Scroll` / Right-click |

> All global hotkeys can be customized directly in **Settings → Global Shortcuts**.

## CLI Options

If SunTools is running, it receives `--settings`, `--screenshot` and `--open` requests. Tools open in a separate window. A silent launch leaves the existing window alone.

| Flag | Description |
| :--- | :--- |
| `--silent` | Start minimized to the system tray (used by auto-start) |
| `--open=<tool>` | Launch directly into `json`, `qr` (`qrcode`), `password` (`pwd`), `ip`, `curl` (`http`), `crypto`, `hash`, `cipher`, `jwt`, `timestamp` (`ts`), `cron` (`crontab`), or `settings` (`prefs`) |
| `--theme=<mode>` | Override theme (`light`, `dark`, `system`) |
| `--screenshot` | Launch straight into screenshot mode |
| `--settings` | Open the standalone Settings window |
| `--allow-multi` | Bypass the single-instance check (useful for local debugging) |

## Building from Source

### Prerequisites

- **Rust**: `1.91+` (edition 2024; exact toolchain and `rustfmt`/`clippy` components are pinned in `rust-toolchain.toml`)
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
# Windows (NSIS installer):
cargo packager --config Packager.toml --formats nsis
# macOS (.app bundle; see .github/workflows/release.yml for ad-hoc signing & hdiutil DMG steps):
MACOSX_DEPLOYMENT_TARGET=12.0 cargo packager --config Packager.toml --formats app
```

## Project Structure

```text
crates/
├── suntools-app       # Desktop entrypoint, window management, tray, hotkeys & UI views
├── suntools-core      # Core engine, JSON settings and usage ranking
├── suntools-plugin    # Plugin manifests, tool interfaces, pinyin matching and shared JSON parser
├── suntools-platform  # Windows / macOS integrations (windows, app scan, OCR, system actions)
├── suntools-capture   # Multi-monitor capture, annotation rendering & pin text cards
├── suntools-search    # Application discovery, pinyin search and ranking
└── suntools-tools     # Built-in utility logic (calculator, crypto, timestamp, etc.)
```

## Contributing

Bug reports, feature requests, and pull requests are welcome. Join the conversation in [Discussions](https://github.com/wangsunlight/SunTools/discussions) or read [CONTRIBUTING.md](./CONTRIBUTING.md) before submitting a PR.

## Acknowledgments

SunTools builds on open-source projects including [GPUI](https://github.com/zed-industries/gpui) and [gpui-component](https://github.com/longbridge/gpui-kit).

## License

Licensed under the [Apache License 2.0](./LICENSE).
