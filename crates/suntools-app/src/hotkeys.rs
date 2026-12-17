use crate::state::AppEvent;
use anyhow::{Context, Result, bail};
use async_channel::Sender;
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::sync::{Arc, RwLock};
use suntools_core::AppConfig;

#[derive(Default, Clone, Copy)]
struct HotkeyIds {
    launcher: Option<u32>,
    screenshot: Option<u32>,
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

    pub fn apply_config(&mut self, cfg: &AppConfig) {
        if !self.registered.is_empty() {
            let _ = self.manager.unregister_all(&self.registered);
            self.registered.clear();
        }
        let mut next_ids = HotkeyIds::default();

        match parse_hotkey(&cfg.launcher_hotkey) {
            Ok(hk) => match self.manager.register(hk) {
                Ok(()) => {
                    next_ids.launcher = Some(hk.id());
                    self.registered.push(hk);
                    tracing::info!("registered launcher hotkey: {}", cfg.launcher_hotkey);
                }
                Err(err) => {
                    tracing::warn!(
                        "failed to register launcher hotkey '{}': {err}",
                        cfg.launcher_hotkey
                    );
                }
            },
            Err(err) => tracing::warn!("invalid launcher hotkey: {err}"),
        }

        match parse_hotkey(&cfg.screenshot_hotkey) {
            Ok(hk) => match self.manager.register(hk) {
                Ok(()) => {
                    next_ids.screenshot = Some(hk.id());
                    self.registered.push(hk);
                    tracing::info!("registered screenshot hotkey: {}", cfg.screenshot_hotkey);
                }
                Err(err) => {
                    tracing::warn!(
                        "failed to register screenshot hotkey '{}': {err}",
                        cfg.screenshot_hotkey
                    );
                }
            },
            Err(err) => tracing::warn!("invalid screenshot hotkey: {err}"),
        }

        *self.ids.write().unwrap() = next_ids;
    }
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
