//! Local storage and atomic install/uninstall management for future marketplace plugins.
//!
//! Directories under `<data_dir>/plugins/<plugin_id>/` are created lazily on first install so
//! clean installations keep the data directory minimal until external plugins are added.

use anyhow::{Context, Result, bail};
use std::fs;
use std::path::{Path, PathBuf};
use suntools_plugin::{PluginManifest, is_valid_plugin_id};

pub const MANIFEST_FILE: &str = "manifest.json";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginStatus {
    Enabled,
    Disabled,
    Failed(String),
}

#[derive(Debug, Clone)]
pub struct InstalledPlugin {
    pub id: String,
    pub install_dir: PathBuf,
    pub manifest: Result<PluginManifest, String>,
}

/// Snapshot returned to Settings / future Marketplace UIs for every built-in or installed plugin.
#[derive(Debug, Clone)]
pub struct PluginSummary {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub icon: String,
    pub manifest: Option<PluginManifest>,
    pub status: PluginStatus,
    pub install_dir: Option<PathBuf>,
    pub removable: bool,
}

#[derive(Debug, Clone)]
pub struct PluginStore {
    plugins_dir: PathBuf,
    plugin_data_root: PathBuf,
}

impl PluginStore {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            plugins_dir: data_dir.join("plugins"),
            plugin_data_root: data_dir.join("plugin-data"),
        }
    }

    pub fn plugins_dir(&self) -> &Path {
        &self.plugins_dir
    }

    /// Scans installed external plugin directories, isolating malformed manifests into `Err` entries.
    pub fn list_installed(&self) -> Vec<InstalledPlugin> {
        let Ok(entries) = fs::read_dir(&self.plugins_dir) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if !entry.file_type().is_ok_and(|ft| ft.is_dir()) {
                continue;
            }
            let Some(dir_name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            // Skip staging/backup temp directories from interrupted installs.
            if dir_name.starts_with('.') {
                continue;
            }
            let id = dir_name.to_owned();
            let manifest = read_and_validate_manifest(&path, Some(&id));
            out.push(InstalledPlugin {
                id,
                install_dir: path,
                manifest,
            });
        }
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    /// Atomically installs (or upgrades) an external plugin from an unpacked directory containing
    /// a valid `manifest.json`. Symlinks are rejected to prevent path escape.
    pub fn install_from_dir(&self, source_dir: &Path) -> Result<InstalledPlugin> {
        let manifest =
            read_and_validate_manifest(source_dir, None).map_err(|msg| anyhow::anyhow!("{msg}"))?;
        if manifest.id.starts_with("builtin.") || manifest.is_builtin() {
            bail!("不能安装或覆盖内置插件：{}", manifest.id);
        }
        fs::create_dir_all(&self.plugins_dir).context("无法创建插件目录")?;

        let target_dir = self.plugins_dir.join(&manifest.id);
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let staging_dir = self
            .plugins_dir
            .join(format!(".staging-{}-{nonce}", manifest.id));
        let backup_dir = self
            .plugins_dir
            .join(format!(".backup-{}-{nonce}", manifest.id));

        if let Err(err) = copy_dir_no_symlinks(source_dir, &staging_dir) {
            let _ = fs::remove_dir_all(&staging_dir);
            return Err(err).context("复制插件文件失败");
        }

        let had_existing = target_dir.exists();
        if had_existing {
            fs::rename(&target_dir, &backup_dir).context("备份旧版本插件失败")?;
        }
        if let Err(err) = fs::rename(&staging_dir, &target_dir) {
            let _ = fs::remove_dir_all(&staging_dir);
            if had_existing {
                let _ = fs::rename(&backup_dir, &target_dir);
            }
            return Err(err).context("切换插件目录失败");
        }
        if had_existing {
            let _ = fs::remove_dir_all(&backup_dir);
        }

        Ok(InstalledPlugin {
            id: manifest.id.clone(),
            install_dir: target_dir,
            manifest: Ok(manifest),
        })
    }

    /// Uninstalls an installed external plugin by ID, optionally purging its isolated storage.
    pub fn uninstall(&self, plugin_id: &str, purge_data: bool) -> Result<bool> {
        anyhow::ensure!(
            is_valid_plugin_id(plugin_id),
            "插件 ID 格式无效：{plugin_id}"
        );
        anyhow::ensure!(!plugin_id.starts_with("builtin."), "内置插件不支持卸载");

        let target_dir = self.plugins_dir.join(plugin_id);
        let removed = if target_dir.exists() {
            fs::remove_dir_all(&target_dir).context("删除插件目录失败")?;
            true
        } else {
            false
        };
        if purge_data {
            let data_dir = self.plugin_data_root.join(plugin_id);
            if data_dir.exists() {
                fs::remove_dir_all(&data_dir).context("清理插件数据目录失败")?;
            }
        }
        Ok(removed)
    }

    /// Returns an isolated per-plugin persistent data directory (created lazily on request).
    pub fn plugin_data_dir(&self, plugin_id: &str) -> Result<PathBuf> {
        anyhow::ensure!(
            is_valid_plugin_id(plugin_id),
            "插件 ID 格式无效：{plugin_id}"
        );
        let dir = self.plugin_data_root.join(plugin_id);
        fs::create_dir_all(&dir).context("无法创建插件数据目录")?;
        Ok(dir)
    }
}

fn read_and_validate_manifest(
    dir: &Path,
    expected_id: Option<&str>,
) -> Result<PluginManifest, String> {
    let manifest_path = dir.join(MANIFEST_FILE);
    let raw = fs::read(&manifest_path).map_err(|err| format!("无法读取 {MANIFEST_FILE}：{err}"))?;
    let manifest: PluginManifest =
        serde_json::from_slice(&raw).map_err(|err| format!("插件清单 JSON 无效：{err}"))?;
    manifest.validate()?;
    if let Some(expected) = expected_id
        && manifest.id != expected
    {
        return Err(format!(
            "插件目录名 ({expected}) 与清单 ID ({}) 不一致",
            manifest.id
        ));
    }
    Ok(manifest)
}

fn copy_dir_no_symlinks(src: &Path, dst: &Path) -> Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            bail!("插件包中不允许包含符号链接：{}", entry.path().display());
        }
        let target = dst.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_no_symlinks(&entry.path(), &target)?;
        } else if file_type.is_file() {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use suntools_plugin::{FeatureDef, FeatureMode, PluginOrigin, PluginRuntime};

    fn sample_manifest(id: &str, version: &str) -> PluginManifest {
        PluginManifest {
            schema_version: 1,
            id: id.into(),
            name: "Demo Plugin".into(),
            version: version.into(),
            description: "Marketplace demo".into(),
            author: "tester".into(),
            homepage: None,
            icon: "sparkles".into(),
            origin: PluginOrigin::Marketplace {
                registry: Some("https://plugins.suntools.dev".into()),
                package_sha256: None,
            },
            runtime: PluginRuntime::Subprocess {
                entry: "bin/demo".into(),
                args: vec![],
            },
            permissions: vec![],
            features: vec![FeatureDef {
                code: "hello".into(),
                title: "Hello".into(),
                explain: "Say hello".into(),
                cmds: vec!["hi".into()],
                mode: FeatureMode::Command,
                pinnable: true,
                icon: None,
            }],
        }
    }

    #[test]
    fn install_upgrade_and_uninstall_plugin_atomically() {
        let root = tempfile::tempdir().unwrap();
        let store = PluginStore::new(root.path());
        assert!(store.list_installed().is_empty());

        let src = tempfile::tempdir().unwrap();
        fs::create_dir_all(src.path().join("bin")).unwrap();
        fs::write(src.path().join("bin/demo"), b"v1").unwrap();
        fs::write(
            src.path().join(MANIFEST_FILE),
            serde_json::to_vec(&sample_manifest("community.demo", "1.0.0")).unwrap(),
        )
        .unwrap();

        let installed = store.install_from_dir(src.path()).unwrap();
        assert_eq!(installed.id, "community.demo");
        assert_eq!(store.list_installed().len(), 1);

        // Upgrade in place.
        fs::write(src.path().join("bin/demo"), b"v2").unwrap();
        fs::write(
            src.path().join(MANIFEST_FILE),
            serde_json::to_vec(&sample_manifest("community.demo", "2.0.0")).unwrap(),
        )
        .unwrap();
        let upgraded = store.install_from_dir(src.path()).unwrap();
        assert_eq!(upgraded.manifest.unwrap().version, "2.0.0");
        assert_eq!(
            fs::read(upgraded.install_dir.join("bin/demo")).unwrap(),
            b"v2"
        );

        let pdata = store.plugin_data_dir("community.demo").unwrap();
        fs::write(pdata.join("state.json"), b"{}").unwrap();
        assert!(store.uninstall("community.demo", true).unwrap());
        assert!(store.list_installed().is_empty());
        assert!(!pdata.exists());
    }

    #[test]
    fn refuses_builtin_override_and_traversal_ids() {
        let root = tempfile::tempdir().unwrap();
        let store = PluginStore::new(root.path());
        assert!(store.uninstall("builtin.json", false).is_err());
        assert!(store.uninstall("../escape", false).is_err());

        let src = tempfile::tempdir().unwrap();
        fs::write(
            src.path().join(MANIFEST_FILE),
            serde_json::to_vec(&sample_manifest("builtin.spoof", "1.0.0")).unwrap(),
        )
        .unwrap();
        assert!(store.install_from_dir(src.path()).is_err());
    }
}
