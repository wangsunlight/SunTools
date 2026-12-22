use anyhow::{Context, Result};
use serde::Serialize;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tempfile::NamedTempFile;

pub(crate) const CONFIG: &str = "config.json";
pub(crate) const USAGE: &str = "usage.json";

#[derive(Clone)]
pub(crate) struct JsonStore {
    dir: PathBuf,
}

impl JsonStore {
    pub fn open(dir: &Path) -> Result<Self> {
        fs::create_dir_all(dir)?;
        Ok(Self { dir: dir.into() })
    }

    pub fn load(&self, name: &str) -> Result<Option<Vec<u8>>> {
        match fs::read(self.dir.join(name)) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err).with_context(|| format!("无法读取 {name}")),
        }
    }

    pub fn save(&self, name: &str, value: &impl Serialize) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(value)?;
        // Stage in the same directory so readers never see a partial JSON file.
        let mut file = NamedTempFile::new_in(&self.dir)?;
        file.write_all(&bytes)?;
        file.as_file().sync_all()?;
        let dest = self.dir.join(name);
        const RETRY_DELAYS_MS: [u64; 4] = [5, 10, 15, 20];
        let mut attempt = 0;
        loop {
            match file.persist(&dest) {
                Ok(_) => return Ok(()),
                Err(err)
                    if attempt < RETRY_DELAYS_MS.len()
                        && is_transient_persist_error(&err.error) =>
                {
                    std::thread::sleep(Duration::from_millis(RETRY_DELAYS_MS[attempt]));
                    attempt += 1;
                    file = err.file;
                }
                Err(err) => {
                    return Err(err).with_context(|| format!("无法保存 {name}"));
                }
            }
        }
    }
}

fn is_transient_persist_error(err: &std::io::Error) -> bool {
    if cfg!(windows) {
        err.kind() == ErrorKind::PermissionDenied || matches!(err.raw_os_error(), Some(5 | 32 | 33))
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SunToolsEngine, ThemeMode};

    #[test]
    fn repeated_saves_and_restart_use_only_the_two_json_files() {
        let dir = tempfile::tempdir().unwrap();
        {
            let engine = SunToolsEngine::open(dir.path()).unwrap();
            for theme in [ThemeMode::Light, ThemeMode::Dark] {
                let mut config = engine.config();
                config.theme = theme;
                engine.update_config(config).unwrap();
                engine.record_use("app:editor");
                engine.flush_usage().unwrap();
            }
        }
        let engine = SunToolsEngine::open(dir.path()).unwrap();
        assert_eq!(engine.config().theme, ThemeMode::Dark);
        let usage: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.path().join(USAGE)).unwrap()).unwrap();
        assert_eq!(usage["entries"]["app:editor"]["count"], 2);
        let mut files: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        files.sort();
        assert_eq!(files, [CONFIG, USAGE]);
    }
}
