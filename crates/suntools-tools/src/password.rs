use rand::Rng;
use suntools_plugin::{PluginManifest, ToolProvider};

pub const MIN_LENGTH: usize = 6;
pub const MAX_LENGTH: usize = 128;
pub const SIMILAR: &str = "0Oo1Il";
pub const SYMBOLS: &str = "!@#$%^&*()-_=+[]{}?";

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PasswordOptions {
    pub length: usize,
    pub lowercase: bool,
    pub uppercase: bool,
    pub digits: bool,
    pub symbols: bool,
    pub exclude_similar: bool,
}

impl Default for PasswordOptions {
    fn default() -> Self {
        Self {
            length: 16,
            lowercase: true,
            uppercase: true,
            digits: true,
            symbols: true,
            exclude_similar: false,
        }
    }
}

impl PasswordOptions {
    /// Draw from the selected alphabet, rejecting candidates missing a required
    /// class. This gives each valid string of the requested length equal weight.
    pub fn generate(&self) -> Option<String> {
        let groups = [
            (self.lowercase, "abcdefghijklmnopqrstuvwxyz"),
            (self.uppercase, "ABCDEFGHIJKLMNOPQRSTUVWXYZ"),
            (self.digits, "0123456789"),
            (self.symbols, SYMBOLS),
        ];
        let mut alphabet = Vec::new();
        let mut required = 0u8;
        for (index, (enabled, chars)) in groups.into_iter().enumerate() {
            if enabled {
                let flag = 1u8 << index;
                let before = alphabet.len();
                alphabet.extend(
                    chars
                        .chars()
                        .filter(|&ch| !self.exclude_similar || !SIMILAR.contains(ch))
                        .map(|ch| (ch, flag)),
                );
                if alphabet.len() > before {
                    required |= flag;
                }
            }
        }
        if alphabet.is_empty() {
            return None;
        }
        let length = self.length.clamp(MIN_LENGTH, MAX_LENGTH);
        let mut rng = rand::rng();
        let mut value = String::with_capacity(length);
        loop {
            let mut present = 0;
            for _ in 0..length {
                let (ch, flag) = alphabet[rng.random_range(0..alphabet.len())];
                value.push(ch);
                present |= flag;
            }
            if present == required {
                return Some(value);
            }
            crate::crypto_tool::wipe_string(&mut value);
        }
    }
}

pub struct PasswordProvider(PluginManifest);

impl Default for PasswordProvider {
    fn default() -> Self {
        Self(PluginManifest::builtin(
            "builtin.password",
            "dices",
            suntools_plugin::builtin::features("builtin.password"),
        ))
    }
}

impl ToolProvider for PasswordProvider {
    fn manifest(&self) -> &PluginManifest {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_enabled_class_is_present_and_disabled_classes_are_absent() {
        for mask in 0..16 {
            for length in [0, 6, 17, 128, 129] {
                let options = PasswordOptions {
                    length,
                    lowercase: mask & 1 != 0,
                    uppercase: mask & 2 != 0,
                    digits: mask & 4 != 0,
                    symbols: mask & 8 != 0,
                    exclude_similar: true,
                };
                let value = options.generate();
                if mask == 0 {
                    assert!(value.is_none());
                    continue;
                }
                let text = value.unwrap();
                assert_eq!(text.len(), length.clamp(MIN_LENGTH, MAX_LENGTH));
                assert!(!text.chars().any(|c| SIMILAR.contains(c)));
                assert_eq!(
                    text.chars().any(|c| c.is_ascii_lowercase()),
                    options.lowercase
                );
                assert_eq!(
                    text.chars().any(|c| c.is_ascii_uppercase()),
                    options.uppercase
                );
                assert_eq!(text.chars().any(|c| c.is_ascii_digit()), options.digits);
                assert_eq!(text.chars().any(|c| SYMBOLS.contains(c)), options.symbols);
            }
        }
    }
}
