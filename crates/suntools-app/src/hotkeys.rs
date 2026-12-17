use crate::state::AppEvent;
use anyhow::{Context, Result, bail};
use async_channel::Sender;
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use gpui_kit::Keystroke;
use std::sync::{Arc, RwLock};
use suntools_core::AppConfig;

#[derive(Default, Clone, Copy)]
struct HotkeyIds {
    launcher: Option<u32>,
    screenshot: Option<u32>,
    pin_clipboard: Option<u32>,
}

/// Manages global OS hotkey registration (must live on the main/UI thread on Windows & macOS).
pub struct HotkeyController {
    manager: GlobalHotKeyManager,
    registered: Vec<HotKey>,
    ids: Arc<RwLock<HotkeyIds>>,
}

impl HotkeyController {
    pub fn new(events_tx: Sender<AppEvent>) -> Result<Self> {
        let manager =
            GlobalHotKeyManager::new().context("failed to initialize GlobalHotKeyManager")?;
        let ids = Arc::new(RwLock::new(HotkeyIds::default()));
        let ids_bg = Arc::clone(&ids);

        std::thread::Builder::new()
            .name("suntools-hotkey-listener".into())
            .spawn(move || {
                let receiver = GlobalHotKeyEvent::receiver();
                while let Ok(event) = receiver.recv() {
                    if event.state != HotKeyState::Pressed {
                        continue;
                    }
                    let snap = *ids_bg.read().unwrap();
                    if Some(event.id) == snap.launcher {
                        let _ = events_tx.try_send(AppEvent::ToggleLauncher);
                    } else if Some(event.id) == snap.screenshot {
                        let _ = events_tx.try_send(AppEvent::StartScreenshot);
                    } else if Some(event.id) == snap.pin_clipboard {
                        let _ = events_tx.try_send(AppEvent::PinClipboard);
                    }
                }
            })
            .ok();

        Ok(Self {
            manager,
            registered: Vec::new(),
            ids,
        })
    }

    fn register_one(&mut self, label: &str, spec: &str, warnings: &mut Vec<String>) -> Option<u32> {
        if spec.trim().is_empty() {
            return None;
        }
        match parse_hotkey(spec) {
            Ok(hk) => match self.manager.register(hk) {
                Ok(()) => {
                    self.registered.push(hk);
                    tracing::info!("registered {label} hotkey: {spec}");
                    Some(hk.id())
                }
                Err(err) => {
                    let msg = format!(
                        "{label}热键 {} 注册失败（可能已被其他程序占用）",
                        AppConfig::display_hotkey(spec)
                    );
                    tracing::warn!("{msg}: {err}");
                    warnings.push(msg);
                    None
                }
            },
            Err(err) => {
                let msg = format!("{label}热键无效：{err}");
                tracing::warn!("{msg}");
                warnings.push(msg);
                None
            }
        }
    }

    /// Registers hotkeys from `cfg` and returns human-readable warnings for any failed registration.
    pub fn apply_config(&mut self, cfg: &AppConfig) -> Vec<String> {
        if !self.registered.is_empty() {
            let _ = self.manager.unregister_all(&self.registered);
            self.registered.clear();
        }
        let mut warnings = Vec::new();
        let next_ids = HotkeyIds {
            launcher: self.register_one("呼出", &cfg.launcher_hotkey, &mut warnings),
            screenshot: self.register_one("截图", &cfg.screenshot_hotkey, &mut warnings),
            pin_clipboard: self.register_one(
                "贴图剪贴板",
                &cfg.pin_clipboard_hotkey,
                &mut warnings,
            ),
        };
        *self.ids.write().unwrap() = next_ids;
        warnings
    }
}

/// Converts a recorded GPUI `Keystroke` into a persisted hotkey spec string (e.g. `"Alt+KeyA"`, `"F1"`).
/// Returns `None` for bare modifier keys or unsupported keys.
pub fn keystroke_to_spec(ks: &Keystroke) -> Option<String> {
    let key_lower = ks.key.trim().to_ascii_lowercase();
    if key_lower.is_empty()
        || matches!(
            key_lower.as_str(),
            "control"
                | "ctrl"
                | "alt"
                | "option"
                | "shift"
                | "platform"
                | "super"
                | "meta"
                | "win"
                | "command"
        )
    {
        return None;
    }
    let code_token = match key_lower.as_str() {
        "space" | " " => "Space".to_string(),
        "tab" => "Tab".to_string(),
        "f1" | "f2" | "f3" | "f4" | "f5" | "f6" | "f7" | "f8" | "f9" | "f10" | "f11" | "f12" => {
            key_lower.to_ascii_uppercase()
        }
        "`" | "backquote" => "Backquote".to_string(),
        "/" | "slash" => "Slash".to_string(),
        ";" | "semicolon" => "Semicolon".to_string(),
        s if s.len() == 1 => {
            let b = s.as_bytes()[0];
            if b.is_ascii_alphabetic() {
                format!("Key{}", (b as char).to_ascii_uppercase())
            } else if b.is_ascii_digit() {
                format!("Digit{}", b as char)
            } else {
                return None;
            }
        }
        _ => return None,
    };

    let is_fn = code_token.starts_with('F') && code_token.len() >= 2;
    let has_mod =
        ks.modifiers.control || ks.modifiers.alt || ks.modifiers.shift || ks.modifiers.platform;
    // Require at least one modifier for non-function keys so normal typing cannot be hijacked.
    if !is_fn && !has_mod {
        return None;
    }

    let mut parts = Vec::new();
    if ks.modifiers.control {
        parts.push("Control");
    }
    if ks.modifiers.alt {
        parts.push("Alt");
    }
    if ks.modifiers.shift {
        parts.push("Shift");
    }
    if ks.modifiers.platform {
        parts.push("Super");
    }
    parts.push(&code_token);
    let spec = parts.join("+");
    parse_hotkey(&spec).ok()?;
    Some(spec)
}

pub fn parse_hotkey(spec: &str) -> Result<HotKey> {
    let mut mods = Modifiers::empty();
    let mut code: Option<Code> = None;

    for raw_part in spec.split('+') {
        let part = raw_part.trim();
        if part.is_empty() {
            continue;
        }
        match part.to_ascii_lowercase().as_str() {
            "alt" | "option" | "opt" => mods |= Modifiers::ALT,
            "ctrl" | "control" => mods |= Modifiers::CONTROL,
            "shift" => mods |= Modifiers::SHIFT,
            "super" | "meta" | "cmd" | "command" | "win" => mods |= Modifiers::SUPER,
            other => {
                code = Some(parse_code(other)?);
            }
        }
    }

    let key_code = code.ok_or_else(|| anyhow::anyhow!("热键 '{spec}' 缺少主键"))?;
    let opt_mods = if mods.is_empty() { None } else { Some(mods) };
    Ok(HotKey::new(opt_mods, key_code))
}

fn parse_code(s: &str) -> Result<Code> {
    Ok(match s {
        "space" => Code::Space,
        "enter" | "return" => Code::Enter,
        "tab" => Code::Tab,
        "escape" | "esc" => Code::Escape,
        "backspace" => Code::Backspace,
        "f1" => Code::F1,
        "f2" => Code::F2,
        "f3" => Code::F3,
        "f4" => Code::F4,
        "f5" => Code::F5,
        "f6" => Code::F6,
        "f7" => Code::F7,
        "f8" => Code::F8,
        "f9" => Code::F9,
        "f10" => Code::F10,
        "f11" => Code::F11,
        "f12" => Code::F12,
        "a" | "keya" => Code::KeyA,
        "b" | "keyb" => Code::KeyB,
        "c" | "keyc" => Code::KeyC,
        "d" | "keyd" => Code::KeyD,
        "e" | "keye" => Code::KeyE,
        "f" | "keyf" => Code::KeyF,
        "g" | "keyg" => Code::KeyG,
        "h" | "keyh" => Code::KeyH,
        "i" | "keyi" => Code::KeyI,
        "j" | "keyj" => Code::KeyJ,
        "k" | "keyk" => Code::KeyK,
        "l" | "keyl" => Code::KeyL,
        "m" | "keym" => Code::KeyM,
        "n" | "keyn" => Code::KeyN,
        "o" | "keyo" => Code::KeyO,
        "p" | "keyp" => Code::KeyP,
        "q" | "keyq" => Code::KeyQ,
        "r" | "keyr" => Code::KeyR,
        "s" | "keys" => Code::KeyS,
        "t" | "keyt" => Code::KeyT,
        "u" | "keyu" => Code::KeyU,
        "v" | "keyv" => Code::KeyV,
        "w" | "keyw" => Code::KeyW,
        "x" | "keyx" => Code::KeyX,
        "y" | "keyy" => Code::KeyY,
        "z" | "keyz" => Code::KeyZ,
        "0" | "digit0" => Code::Digit0,
        "1" | "digit1" => Code::Digit1,
        "2" | "digit2" => Code::Digit2,
        "3" | "digit3" => Code::Digit3,
        "4" | "digit4" => Code::Digit4,
        "5" | "digit5" => Code::Digit5,
        "6" | "digit6" => Code::Digit6,
        "7" | "digit7" => Code::Digit7,
        "8" | "digit8" => Code::Digit8,
        "9" | "digit9" => Code::Digit9,
        "backquote" | "`" => Code::Backquote,
        "slash" | "/" => Code::Slash,
        "semicolon" | ";" => Code::Semicolon,
        _ => bail!("不支持的按键: {s}"),
    })
}
