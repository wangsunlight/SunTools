//! Local storage and atomic install/uninstall management for future marketplace plugins.
//!
//! Directories under `<data_dir>/plugins/<plugin_id>/` are created lazily on first install so
//! clean installations keep the data directory minimal until external plugins are added.

use anyhow::{Context, Result, bail};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use suntools_plugin::{PluginManifest, is_valid_plugin_id};

pub const MANIFEST_FILE: &str = "manifest.json";

const MAX_MANIFEST_BYTES: u64 = 256 * 1024;
const MAX_PLUGIN_DEPTH: usize = 16;
const MAX_PLUGIN_FILES: usize = 2048;
const MAX_PLUGIN_TOTAL_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginStatus {
    Enabled,
    Disabled,
    NotLoaded,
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
        let src_meta = fs::symlink_metadata(source_dir)
            .with_context(|| format!("无法访问插件源目录：{}", source_dir.display()))?;
        if src_meta.file_type().is_symlink() {
            bail!("插件源目录不能是符号链接：{}", source_dir.display());
        }
        if !src_meta.is_dir() {
            bail!("插件源路径不是目录：{}", source_dir.display());
        }

        let manifest =
            read_and_validate_manifest(source_dir, None).map_err(|msg| anyhow::anyhow!("{msg}"))?;
        fs::create_dir_all(&self.plugins_dir).context("无法创建插件目录")?;

        let target_dir = self.plugins_dir.join(&manifest.id);
        let staging_holder = ManagedTempDir::new_in(&self.plugins_dir, ".staging-")
            .context("无法创建插件暂存目录")?;
        let staging_dir = staging_holder.path().join(&manifest.id);

        let mut limits = CopyLimits::default();
        copy_dir_no_symlinks(source_dir, &staging_dir, 0, &mut limits)
            .context("复制插件文件失败")?;

        // Re-validate manifest inside the private staging directory to eliminate TOCTOU races.
        let staged_manifest = read_and_validate_manifest(&staging_dir, Some(&manifest.id))
            .map_err(|msg| anyhow::anyhow!("{msg}"))?;

        let had_existing = target_dir.exists();
        let backup_holder = if had_existing {
            Some(
                ManagedTempDir::new_in(&self.plugins_dir, ".backup-")
                    .context("无法创建插件备份目录")?,
            )
        } else {
            None
        };
        let backup_dir = backup_holder
            .as_ref()
            .map(|holder| holder.path().join(&staged_manifest.id));

        if let Some(backup) = &backup_dir {
            fs::rename(&target_dir, backup).context("备份旧版本插件失败")?;
        }
        if let Err(err) = fs::rename(&staging_dir, &target_dir) {
            if let Some(backup) = &backup_dir {
                let _ = fs::rename(backup, &target_dir);
            }
            return Err(err).context("切换插件目录失败");
        }
        // `backup_holder` and `staging_holder` drop here, clearing any read-only files on Windows
        // and automatically removing temporary directories.

        Ok(InstalledPlugin {
            id: staged_manifest.id.clone(),
            install_dir: target_dir,
            manifest: Ok(staged_manifest),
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
            remove_dir_all_force(&target_dir).context("删除插件目录失败")?;
            true
        } else {
            false
        };
        if purge_data {
            let data_dir = self.plugin_data_root.join(plugin_id);
            if data_dir.exists() {
                remove_dir_all_force(&data_dir).context("清理插件数据目录失败")?;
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

struct ManagedTempDir(Option<tempfile::TempDir>);

impl ManagedTempDir {
    fn new_in(parent: &Path, prefix: &str) -> io::Result<Self> {
        let dir = tempfile::Builder::new().prefix(prefix).tempdir_in(parent)?;
        Ok(Self(Some(dir)))
    }

    fn path(&self) -> &Path {
        self.0
            .as_ref()
            .map(tempfile::TempDir::path)
            .unwrap_or_else(|| Path::new(""))
    }
}

impl Drop for ManagedTempDir {
    fn drop(&mut self) {
        if let Some(dir) = self.0.take() {
            clear_readonly_recursive(dir.path());
            let _ = dir.close();
        }
    }
}

#[cfg(windows)]
#[allow(clippy::permissions_set_readonly_false)]
fn clear_readonly_recursive(path: &Path) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return;
    };
    if meta.file_type().is_symlink() {
        return;
    }
    let mut perms = meta.permissions();
    if perms.readonly() {
        perms.set_readonly(false);
        let _ = fs::set_permissions(path, perms);
    }
    if meta.is_dir()
        && let Ok(entries) = fs::read_dir(path)
    {
        for entry in entries.flatten() {
            clear_readonly_recursive(&entry.path());
        }
    }
}

#[cfg(not(windows))]
fn clear_readonly_recursive(_path: &Path) {}

fn remove_dir_all_force(path: &Path) -> io::Result<()> {
    clear_readonly_recursive(path);
    fs::remove_dir_all(path)
}

fn read_and_validate_manifest(
    dir: &Path,
    expected_id: Option<&str>,
) -> Result<PluginManifest, String> {
    let manifest_path = dir.join(MANIFEST_FILE);
    let meta = fs::symlink_metadata(&manifest_path)
        .map_err(|err| format!("无法访问 {MANIFEST_FILE}：{err}"))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(format!("{MANIFEST_FILE} 必须是常规文件且不能是符号链接"));
    }
    if meta.len() > MAX_MANIFEST_BYTES {
        return Err(format!(
            "{MANIFEST_FILE} 体积超过限制（最大 {} KiB）",
            MAX_MANIFEST_BYTES / 1024
        ));
    }
    let mut raw = Vec::with_capacity(meta.len() as usize);
    let file =
        fs::File::open(&manifest_path).map_err(|err| format!("无法读取 {MANIFEST_FILE}：{err}"))?;
    file.take(MAX_MANIFEST_BYTES + 1)
        .read_to_end(&mut raw)
        .map_err(|err| format!("无法读取 {MANIFEST_FILE}：{err}"))?;
    if raw.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(format!(
            "{MANIFEST_FILE} 体积超过限制（最大 {} KiB）",
            MAX_MANIFEST_BYTES / 1024
        ));
    }
    let manifest: PluginManifest =
        serde_json::from_slice(&raw).map_err(|err| format!("插件清单 JSON 无效：{err}"))?;
    manifest.validate_external()?;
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

struct CopyLimits {
    files: usize,
    bytes: u64,
    max_depth: usize,
    max_files: usize,
    max_bytes: u64,
}

impl Default for CopyLimits {
    fn default() -> Self {
        Self {
            files: 0,
            bytes: 0,
            max_depth: MAX_PLUGIN_DEPTH,
            max_files: MAX_PLUGIN_FILES,
            max_bytes: MAX_PLUGIN_TOTAL_BYTES,
        }
    }
}

fn copy_dir_no_symlinks(
    src: &Path,
    dst: &Path,
    depth: usize,
    limits: &mut CopyLimits,
) -> Result<()> {
    if depth > limits.max_depth {
        bail!("插件目录嵌套深度超过上限（{}）", limits.max_depth);
    }
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            bail!("插件包中不允许包含符号链接：{}", entry.path().display());
        }
        let target = dst.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_no_symlinks(&entry.path(), &target, depth + 1, limits)?;
        } else if file_type.is_file() {
            limits.files = limits
                .files
                .checked_add(1)
                .filter(|&n| n <= limits.max_files)
                .ok_or_else(|| anyhow::anyhow!("插件包文件数量超过上限（{}）", limits.max_files))?;
            let remaining = limits.max_bytes.saturating_sub(limits.bytes);
            let mut src_file = fs::File::open(entry.path())?;
            let mut dst_file = fs::File::create(&target)?;
            let copied = io::copy(&mut src_file.by_ref().take(remaining + 1), &mut dst_file)?;
            if copied > remaining {
                bail!("插件包总大小超过上限（{} 字节）", limits.max_bytes);
            }
            limits.bytes += copied;
        } else {
            bail!("插件包包含不支持的特殊文件：{}", entry.path().display());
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

        // Rejects external plugin claiming NativeBuiltin runtime.
        let mut native_spoof = sample_manifest("community.spoof", "1.0.0");
        native_spoof.runtime = PluginRuntime::NativeBuiltin;
        fs::write(
            src.path().join(MANIFEST_FILE),
            serde_json::to_vec(&native_spoof).unwrap(),
        )
        .unwrap();
        assert!(store.install_from_dir(src.path()).is_err());
    }

    #[test]
    fn copy_limits_and_readonly_uninstall_cleanup_work() {
        let src = tempfile::tempdir().unwrap();
        let dst = tempfile::tempdir().unwrap();
        fs::write(src.path().join("a.bin"), vec![0u8; 64]).unwrap();
        fs::write(src.path().join("b.bin"), vec![0u8; 64]).unwrap();

        let mut byte_cap = CopyLimits {
            max_bytes: 100,
            ..Default::default()
        };
        assert!(copy_dir_no_symlinks(src.path(), dst.path(), 0, &mut byte_cap).is_err());

        let dst2 = tempfile::tempdir().unwrap();
        let mut file_cap = CopyLimits {
            max_files: 1,
            ..Default::default()
        };
        assert!(copy_dir_no_symlinks(src.path(), dst2.path(), 0, &mut file_cap).is_err());

        // Installing and uninstalling a plugin with read-only files leaves no residue.
        let root = tempfile::tempdir().unwrap();
        let store = PluginStore::new(root.path());
        let pkg = tempfile::tempdir().unwrap();
        let bin_dir = pkg.path().join("bin");
        fs::create_dir_all(&bin_dir).unwrap();
        let demo_path = bin_dir.join("demo");
        fs::write(&demo_path, b"readonly-binary").unwrap();
        fs::write(
            pkg.path().join(MANIFEST_FILE),
            serde_json::to_vec(&sample_manifest("community.ro", "1.0.0")).unwrap(),
        )
        .unwrap();

        let installed = store.install_from_dir(pkg.path()).unwrap();
        let installed_bin = installed.install_dir.join("bin/demo");
        let mut perms = fs::metadata(&installed_bin).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&installed_bin, perms).unwrap();

        assert!(store.uninstall("community.ro", true).unwrap());
        assert!(!installed.install_dir.exists());
        // No leaked .staging-* or .backup-* directories.
        assert_eq!(fs::read_dir(store.plugins_dir()).unwrap().count(), 0);
    }
}
