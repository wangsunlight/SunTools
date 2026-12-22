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
    manager: Box<dyn Registration>,
    registered: Vec<HotKey>,
    ids: Arc<RwLock<HotkeyIds>>,
}

impl gpui_kit::Global for HotkeyController {}

trait Registration {
    fn register(&self, key: HotKey) -> Result<()>;
    fn unregister(&self, key: HotKey) -> Result<()>;
}

impl Registration for GlobalHotKeyManager {
    fn register(&self, key: HotKey) -> Result<()> {
        Ok(GlobalHotKeyManager::register(self, key)?)
    }
    fn unregister(&self, key: HotKey) -> Result<()> {
        Ok(GlobalHotKeyManager::unregister(self, key)?)
    }
}

fn bindings(cfg: &AppConfig) -> [&str; 3] {
    [
        &cfg.launcher_hotkey,
        &cfg.screenshot_hotkey,
        &cfg.pin_clipboard_hotkey,
    ]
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
                    let snap = *ids_bg.read().unwrap_or_else(|e| e.into_inner());
                    if Some(event.id) == snap.launcher {
                        let _ = events_tx.try_send(AppEvent::ToggleLauncher);
                    } else if Some(event.id) == snap.screenshot {
                        let _ = events_tx.try_send(AppEvent::StartScreenshot);
                    } else if Some(event.id) == snap.pin_clipboard {
                        let _ = events_tx.try_send(AppEvent::PinClipboard);
                    }
                }
            })
            .context("failed to start hotkey listener")?;

        Ok(Self {
            manager: Box::new(manager),
            registered: Vec::new(),
            ids,
        })
    }

    /// Keep working combinations live until new registrations AND persistence succeed.
    /// On startup we can still use the other keys if one is already occupied.
    pub fn apply_config(
        &mut self,
        previous: Option<&AppConfig>,
        cfg: &AppConfig,
        persist: impl FnOnce() -> Result<()>,
    ) -> Result<Vec<String>> {
        let mut added = Vec::new();
        let mut next = Vec::new();
        let mut ids = [None; 3];
        let active = *self.ids.read().unwrap_or_else(|e| e.into_inner());
        let previous_ids = [active.launcher, active.screenshot, active.pin_clipboard];
        let mut warnings = Vec::new();
        let result = (|| {
            for (i, spec) in bindings(cfg).into_iter().enumerate() {
                if spec.trim().is_empty() {
                    continue;
                }
                let label = ["呼出", "截图", "贴图剪贴板"][i];
                let register = || -> Result<HotKey> {
                    let key = parse_hotkey(spec).with_context(|| format!("{label}热键无效"))?;
                    anyhow::ensure!(!next.contains(&key), "{label}热键与其他操作重复");
                    if !self.registered.contains(&key) {
                        self.manager.register(key).with_context(|| {
                            format!(
                                "{label}热键 {} 注册失败（可能已被其他程序占用）",
                                AppConfig::display_hotkey(spec)
                            )
                        })?;
                    }
                    Ok(key)
                };
                match register() {
                    Ok(key) => {
                        ids[i] = Some(key.id());
                        if !self.registered.contains(&key) {
                            added.push(key);
                        }
                        next.push(key);
                    }
                    Err(err) => {
                        // An unchanged, already unavailable startup binding must not block fixing another.
                        if previous.is_some_and(|prev| {
                            let prev_spec = bindings(prev)[i];
                            let same = (prev_spec.trim().is_empty() && spec.trim().is_empty())
                                || hotkeys_conflict(prev_spec, spec);
                            !same || previous_ids[i].is_some()
                        }) {
                            return Err(err);
                        }
                        warnings.push(err.to_string());
                    }
                }
            }
            persist()
        })();
        if let Err(err) = result {
            self.release(&added);
            return Err(err);
        }
        let [launcher, screenshot, pin_clipboard] = ids;
        *self.ids.write().unwrap_or_else(|e| e.into_inner()) = HotkeyIds {
            launcher,
            screenshot,
            pin_clipboard,
        };
        let removed: Vec<_> = self
            .registered
            .iter()
            .copied()
            .filter(|k| !next.contains(k))
            .collect();
        self.release(&removed);
        self.registered = next;
        Ok(warnings)
    }

    fn release(&self, keys: &[HotKey]) {
        for &key in keys {
            if let Err(err) = self.manager.unregister(key) {
                tracing::warn!("failed to release shortcut: {err}");
            }
        }
    }

    #[cfg(test)]
    pub fn simulated() -> Self {
        Self {
            manager: Box::<SimulatedKeys>::default(),
            registered: Vec::new(),
            ids: Default::default(),
        }
    }
}

impl Drop for HotkeyController {
    fn drop(&mut self) {
        self.release(&self.registered);
    }
}

#[cfg(test)]
#[derive(Default)]
struct SimulatedKeys(std::cell::RefCell<Vec<HotKey>>);
#[cfg(test)]
impl Registration for SimulatedKeys {
    fn register(&self, key: HotKey) -> Result<()> {
        let mut keys = self.0.borrow_mut();
        anyhow::ensure!(
            key != parse_hotkey("F12")? && !keys.contains(&key),
            "occupied"
        );
        keys.push(key);
        Ok(())
    }
    fn unregister(&self, key: HotKey) -> Result<()> {
        self.0.borrow_mut().retain(|k| *k != key);
        Ok(())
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
        "`" | "~" | "backquote" => "Backquote".to_string(),
        "-" | "_" | "minus" => "Minus".to_string(),
        "=" | "+" | "equal" => "Equal".to_string(),
        "[" | "{" | "bracketleft" => "BracketLeft".to_string(),
        "]" | "}" | "bracketright" => "BracketRight".to_string(),
        "\\" | "|" | "backslash" => "Backslash".to_string(),
        ";" | ":" | "semicolon" => "Semicolon".to_string(),
        "'" | "\"" | "quote" => "Quote".to_string(),
        "," | "<" | "comma" => "Comma".to_string(),
        "." | ">" | "period" => "Period".to_string(),
        "/" | "?" | "slash" => "Slash".to_string(),
        "!" => "Digit1".to_string(),
        "@" => "Digit2".to_string(),
        "#" => "Digit3".to_string(),
        "$" => "Digit4".to_string(),
        "%" => "Digit5".to_string(),
        "^" => "Digit6".to_string(),
        "&" => "Digit7".to_string(),
        "*" => "Digit8".to_string(),
        "(" => "Digit9".to_string(),
        ")" => "Digit0".to_string(),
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

    let is_fn = matches!(
        code_token.as_str(),
        "F1" | "F2" | "F3" | "F4" | "F5" | "F6" | "F7" | "F8" | "F9" | "F10" | "F11" | "F12"
    );
    // Require Ctrl, Alt, or Cmd/Win for non-function keys; reject bare keys and Shift-only combos.
    let has_primary_mod = ks.modifiers.control || ks.modifiers.alt || ks.modifiers.platform;
    if !is_fn && !has_primary_mod {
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

/// Semantic hotkey conflict check using parsed OS hotkey IDs
/// (e.g. `"Ctrl+A"` conflicts with `"Control+KeyA"`, `"Alt+Space"` with `"Option+Space"`).
pub fn hotkeys_conflict(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim(), b.trim());
    if a.is_empty() || b.is_empty() {
        return false;
    }
    match (parse_hotkey(a), parse_hotkey(b)) {
        (Ok(ka), Ok(kb)) => ka.id() == kb.id(),
        _ => a.eq_ignore_ascii_case(b),
    }
}

/// Returns `true` when `ks` represents the same key combination as `spec`.
pub fn keystroke_matches_hotkey(ks: &Keystroke, spec: &str) -> bool {
    let spec = spec.trim();
    if spec.is_empty() {
        return false;
    }
    keystroke_to_spec(ks).is_some_and(|recorded| hotkeys_conflict(&recorded, spec))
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
                if code.is_some() {
                    bail!("热键 '{spec}' 包含多个主键");
                }
                code = Some(parse_code(other)?);
            }
        }
    }

    let key_code = code.ok_or_else(|| anyhow::anyhow!("热键 '{spec}' 缺少主键"))?;
    if !is_function_key(key_code)
        && !mods.intersects(Modifiers::CONTROL | Modifiers::ALT | Modifiers::SUPER)
    {
        bail!("热键 '{spec}' 必须包含 Ctrl、Alt 或 Cmd/Win 修饰键（或单独使用 F1–F12）");
    }
    let opt_mods = if mods.is_empty() { None } else { Some(mods) };
    Ok(HotKey::new(opt_mods, key_code))
}

fn is_function_key(code: Code) -> bool {
    matches!(
        code,
        Code::F1
            | Code::F2
            | Code::F3
            | Code::F4
            | Code::F5
            | Code::F6
            | Code::F7
            | Code::F8
            | Code::F9
            | Code::F10
            | Code::F11
            | Code::F12
    )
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
        "minus" | "-" => Code::Minus,
        "equal" | "=" => Code::Equal,
        "bracketleft" | "[" => Code::BracketLeft,
        "bracketright" | "]" => Code::BracketRight,
        "backslash" | "\\" => Code::Backslash,
        "semicolon" | ";" => Code::Semicolon,
        "quote" | "'" => Code::Quote,
        "comma" | "," => Code::Comma,
        "period" | "." => Code::Period,
        "slash" | "/" => Code::Slash,
        _ => bail!("不支持的按键: {s}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replacement_keeps_old_keys_on_conflict_or_failed_save() {
        let mut ctrl = HotkeyController::simulated();
        let cfg = AppConfig::default();
        ctrl.apply_config(None, &cfg, || Ok(())).unwrap();
        let old = ctrl.registered.clone();
        let mut next = cfg.clone();
        next.launcher_hotkey = "F8".into();
        next.screenshot_hotkey = "F12".into();
        assert!(
            ctrl.apply_config(Some(&cfg), &next, || panic!("must not save on conflict"))
                .is_err()
        );
        assert_eq!(old, ctrl.registered);
        next.screenshot_hotkey = cfg.screenshot_hotkey.clone();
        assert!(
            ctrl.apply_config(Some(&cfg), &next, || bail!("read-only"))
                .is_err()
        );
        assert_eq!(old, ctrl.registered);
        assert_eq!(ctrl.ids.read().unwrap().launcher, Some(old[0].id()));
        ctrl.apply_config(Some(&cfg), &next, || Ok(())).unwrap();
        assert_eq!(
            ctrl.ids.read().unwrap().launcher,
            Some(parse_hotkey("F8").unwrap().id())
        );
        std::mem::swap(&mut next.launcher_hotkey, &mut next.screenshot_hotkey);
        ctrl.apply_config(Some(&cfg), &next, || Ok(())).unwrap();
        assert_eq!(
            ctrl.ids.read().unwrap().screenshot,
            Some(parse_hotkey("F8").unwrap().id())
        );
    }

    #[test]
    fn parse_hotkey_rejects_multiple_primary_keys_and_detects_semantic_conflicts() {
        assert!(parse_hotkey("Alt+A+B").is_err());
        assert!(parse_hotkey("Ctrl+Space+K").is_err());
        assert!(hotkeys_conflict("Ctrl+A", "Control+KeyA"));
        assert!(hotkeys_conflict("Alt+Space", "Option+Space"));
        assert!(hotkeys_conflict("Shift+Cmd+P", "Super+Shift+KeyP"));
        assert!(!hotkeys_conflict("Alt+A", "Alt+P"));
        assert!(!hotkeys_conflict("", ""));
        assert!(!hotkeys_conflict("Alt+A", ""));
    }

    #[test]
    fn keystroke_matches_configured_hotkey_semantically() {
        let alt_p = Keystroke::parse("alt-p").unwrap();
        assert!(keystroke_matches_hotkey(&alt_p, "Alt+KeyP"));
        assert!(keystroke_matches_hotkey(&alt_p, "Option+P"));
        assert!(!keystroke_matches_hotkey(&alt_p, "Alt+KeyA"));
        assert!(!keystroke_matches_hotkey(&alt_p, ""));

        let f3 = Keystroke::parse("f3").unwrap();
        assert!(keystroke_matches_hotkey(&f3, "F3"));
        assert!(keystroke_matches_hotkey(&f3, "f3"));
        assert!(!keystroke_matches_hotkey(&f3, "F2"));

        let ctrl_shift_p = Keystroke::parse("ctrl-shift-p").unwrap();
        assert!(keystroke_matches_hotkey(
            &ctrl_shift_p,
            "Control+Shift+KeyP"
        ));
        assert!(keystroke_matches_hotkey(&ctrl_shift_p, "Shift+Ctrl+P"));

        let bare_p = Keystroke::parse("p").unwrap();
        assert!(!keystroke_matches_hotkey(&bare_p, "Alt+KeyP"));
    }

    #[test]
    fn rejects_bare_and_shift_only_non_function_hotkeys() {
        for bad in [
            "Space",
            "Enter",
            "Escape",
            "Backspace",
            "A",
            "KeyA",
            "Digit1",
            "Shift+KeyA",
            "Shift+Space",
            "Shift+Digit1",
        ] {
            assert!(parse_hotkey(bad).is_err(), "expected {bad} to be rejected");
        }
        assert!(parse_hotkey("F1").is_ok());
        assert!(parse_hotkey("Shift+F1").is_ok());
        assert!(parse_hotkey("Control+Shift+KeyA").is_ok());
        assert!(parse_hotkey("Alt+Space").is_ok());

        for bad_ks in ["a", "space", "shift-a", "shift-space", "shift-1"] {
            let ks = Keystroke::parse(bad_ks).unwrap();
            assert_eq!(
                keystroke_to_spec(&ks),
                None,
                "expected keystroke {bad_ks} to be rejected"
            );
        }
        assert_eq!(
            keystroke_to_spec(&Keystroke::parse("f5").unwrap()).as_deref(),
            Some("F5")
        );
        assert_eq!(
            keystroke_to_spec(&Keystroke::parse("shift-f5").unwrap()).as_deref(),
            Some("Shift+F5")
        );
    }

    #[test]
    fn keystroke_to_spec_maps_shifted_symbols_back_to_base_codes() {
        for (sym, expected_code) in [
            ("!", "Digit1"),
            ("@", "Digit2"),
            ("#", "Digit3"),
            ("$", "Digit4"),
            ("%", "Digit5"),
            ("^", "Digit6"),
            ("&", "Digit7"),
            ("*", "Digit8"),
            ("(", "Digit9"),
            (")", "Digit0"),
            ("_", "Minus"),
            ("+", "Equal"),
            ("{", "BracketLeft"),
            ("}", "BracketRight"),
            ("|", "Backslash"),
            (":", "Semicolon"),
            ("\"", "Quote"),
            ("<", "Comma"),
            (">", "Period"),
            ("?", "Slash"),
            ("~", "Backquote"),
        ] {
            let ks = Keystroke {
                modifiers: gpui_kit::Modifiers {
                    control: true,
                    shift: true,
                    ..Default::default()
                },
                key: sym.to_string(),
                key_char: Some(sym.to_string()),
            };
            assert_eq!(
                keystroke_to_spec(&ks).as_deref(),
                Some(format!("Control+Shift+{expected_code}").as_str()),
                "failed mapping shifted symbol {sym}"
            );
        }
    }
}
