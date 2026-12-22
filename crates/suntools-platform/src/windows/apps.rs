use super::ComGuard;
use super::icon::{
    extract_file_icon_to_dest, extract_shell_item_icon_png, file_icon_cache_key, file_mtime_secs,
};
use crate::{AppEntry, prune_orphan_icons};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, IShellItem2, KF_FLAG_DEFAULT,
    SHGetKnownFolderItem, SIGDN_NORMALDISPLAY,
};
use windows::core::{Interface as _, PWSTR};

struct PendingIcon {
    app_idx: usize,
    path: PathBuf,
    key: String,
    dest: PathBuf,
}

fn load_existing_icons(icons_dir: &Path) -> HashSet<String> {
    let Ok(entries) = std::fs::read_dir(icons_dir) else {
        return HashSet::new();
    };
    let mut existing = HashSet::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        if let Some(s) = name.to_str()
            && s.len() > 4
            && s[s.len() - 4..].eq_ignore_ascii_case(".png")
        {
            existing.insert(s.to_lowercase());
        }
    }
    existing
}

pub fn scan_applications(icons_dir: &Path, extra_dirs: &[PathBuf]) -> Vec<AppEntry> {
    let _ = std::fs::create_dir_all(icons_dir);
    let existing_icons = load_existing_icons(icons_dir);
    let mut roots = Vec::new();
    if let Ok(program_data) = std::env::var("ProgramData") {
        roots.push(
            PathBuf::from(program_data)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        );
    }
    if let Ok(app_data) = std::env::var("APPDATA") {
        roots.push(
            PathBuf::from(app_data)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        );
    }
    for dir in extra_dirs {
        if dir.exists() {
            roots.push(dir.clone());
        }
    }

    let mut seen = HashSet::new();
    let mut apps = Vec::new();
    let mut missing_icons = Vec::new();

    for root in roots {
        if !root.exists() {
            continue;
        }
        collect_shortcuts(
            &root,
            0,
            icons_dir,
            &existing_icons,
            &mut seen,
            &mut apps,
            &mut missing_icons,
        );
    }

    // Enumerate Microsoft Store / UWP / MSIX apps natively via `FOLDERID_AppsFolder` COM.
    // On cold icon caches, overlap UWP enumeration with up to 4 work-stealing STA COM workers
    // extracting missing Start Menu icons in parallel.
    if missing_icons.is_empty() {
        let _com = ComGuard::init_sta();
        collect_uwp_apps_native(icons_dir, &existing_icons, &mut seen, &mut apps);
    } else {
        let worker_count = missing_icons.len().min(4);
        let next_idx = AtomicUsize::new(0);
        let mut uwp_apps = Vec::new();
        let extracted_batches: Vec<Vec<(usize, PathBuf)>> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..worker_count)
                .map(|_| {
                    let missing_ref = &missing_icons;
                    let next_ref = &next_idx;
                    scope.spawn(move || {
                        let _com = ComGuard::init_sta();
                        let mut local = Vec::new();
                        loop {
                            let idx = next_ref.fetch_add(1, Ordering::Relaxed);
                            let Some(task) = missing_ref.get(idx) else {
                                break;
                            };
                            if let Some(saved) = extract_file_icon_to_dest(
                                &task.path, &task.key, icons_dir, &task.dest,
                            ) {
                                local.push((task.app_idx, saved));
                            }
                        }
                        local
                    })
                })
                .collect();

            let _com = ComGuard::init_sta();
            collect_uwp_apps_native(icons_dir, &existing_icons, &mut seen, &mut uwp_apps);

            handles.into_iter().filter_map(|h| h.join().ok()).collect()
        });
        for batch in extracted_batches {
            for (app_idx, saved) in batch {
                if let Some(app) = apps.get_mut(app_idx) {
                    app.icon_path = Some(saved);
                }
            }
        }
        apps.extend(uwp_apps);
    }

    prune_orphan_icons(icons_dir, &apps);
    apps
}

fn collect_shortcuts(
    dir: &Path,
    depth: usize,
    icons_dir: &Path,
    existing_icons: &HashSet<String>,
    seen: &mut HashSet<String>,
    out: &mut Vec<AppEntry>,
    missing_icons: &mut Vec<PendingIcon>,
) {
    if depth > 4 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if file_type.is_dir() {
            collect_shortcuts(
                &path,
                depth + 1,
                icons_dir,
                existing_icons,
                seen,
                out,
                missing_icons,
            );
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_lowercase)
            .unwrap_or_default();
        if ext != "lnk" && ext != "exe" && ext != "appref-ms" {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let lower = stem.to_lowercase();
        if lower.contains("uninstall")
            || lower.contains("卸载")
            || lower.starts_with("readme")
            || lower.ends_with("help")
            || lower.contains("documentation")
        {
            continue;
        }
        let metadata = entry.metadata().ok();
        if ext == "lnk" && metadata.as_ref().map(|m| m.len()).unwrap_or(0) == 0 {
            continue;
        }
        if !seen.insert(lower) {
            continue;
        }
        let mtime = file_mtime_secs(metadata.as_ref());
        let key = file_icon_cache_key(&path, mtime);
        let file_name = format!("{key}.png");
        let dest = icons_dir.join(&file_name);
        let icon_path = if existing_icons.contains(&file_name) {
            Some(dest)
        } else {
            missing_icons.push(PendingIcon {
                app_idx: out.len(),
                path: path.clone(),
                key,
                dest,
            });
            None
        };
        out.push(AppEntry {
            id: format!("app:{}", path.to_string_lossy().to_lowercase()),
            name: stem.to_string(),
            localized_name: None,
            launch_path: path,
            icon_path,
            is_virtual: false,
        });
    }
}

fn pwstr_to_string_and_free(ptr: PWSTR) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    let s = unsafe { ptr.to_string() }.ok();
    unsafe { CoTaskMemFree(Some(ptr.0.cast())) };
    s
}

fn collect_uwp_apps_native(
    icons_dir: &Path,
    existing_icons: &HashSet<String>,
    seen: &mut HashSet<String>,
    out: &mut Vec<AppEntry>,
) {
    let Ok(folder): windows::core::Result<IShellItem> =
        (unsafe { SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None) })
    else {
        return;
    };
    let Ok(enumerator): windows::core::Result<IEnumShellItems> =
        (unsafe { folder.BindToHandler(None, &BHID_EnumItems) })
    else {
        return;
    };

    let mut batch: [Option<IShellItem>; 64] = std::array::from_fn(|_| None);
    loop {
        let mut fetched = 0u32;
        let hr = unsafe { enumerator.Next(&mut batch, Some(&mut fetched)) };
        if hr.is_err() || fetched == 0 {
            break;
        }
        for slot in batch.iter_mut().take(fetched as usize) {
            let Some(item) = slot.take() else {
                continue;
            };
            let Ok(item2) = item.cast::<IShellItem2>() else {
                continue;
            };
            let Some(app_id) = unsafe { item2.GetString(&PKEY_AppUserModel_ID) }
                .ok()
                .and_then(pwstr_to_string_and_free)
            else {
                continue;
            };
            let app_id = app_id.trim();
            // Only pull true AUMID/UWP entries (contain '!') to avoid duplicating desktop shortcuts.
            if app_id.is_empty() || !app_id.contains('!') {
                continue;
            }
            let Some(name) = unsafe { item.GetDisplayName(SIGDN_NORMALDISPLAY) }
                .ok()
                .and_then(pwstr_to_string_and_free)
            else {
                continue;
            };
            let name = name.trim();
            if name.is_empty() {
                continue;
            }
            let lower = name.to_lowercase();
            if lower.contains("uninstall") || lower.contains("卸载") || !seen.insert(lower) {
                continue;
            }
            let icon_path = extract_shell_item_icon_png(&item, app_id, icons_dir, existing_icons);
            let shell_target = format!(r"shell:AppsFolder\{app_id}");
            out.push(AppEntry {
                id: format!("app:uwp:{}", app_id.to_lowercase()),
                name: name.to_string(),
                localized_name: None,
                launch_path: PathBuf::from(shell_target),
                icon_path,
                is_virtual: true,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_apps_folder_enumeration_runs_without_powershell() {
        let dir = tempfile::tempdir().unwrap();
        let _com = ComGuard::init_sta();
        let existing = HashSet::new();
        let mut seen = HashSet::new();
        let mut apps = Vec::new();
        collect_uwp_apps_native(dir.path(), &existing, &mut seen, &mut apps);
        for app in &apps {
            assert!(app.is_virtual);
            assert!(app.id.starts_with("app:uwp:"));
            assert!(
                app.launch_path
                    .to_string_lossy()
                    .starts_with(r"shell:AppsFolder\")
            );
        }
    }

    #[test]
    fn collect_shortcuts_uses_unicode_lowercase_for_dedup() {
        let root = tempfile::tempdir().unwrap();
        let icons = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("Café.exe"), b"exe").unwrap();
        std::fs::write(root.path().join("CAFÉ.exe"), b"exe").unwrap();
        std::fs::write(root.path().join("UninstallApp.exe"), b"exe").unwrap();

        let existing = HashSet::new();
        let mut seen = HashSet::new();
        let mut apps = Vec::new();
        let mut missing = Vec::new();
        collect_shortcuts(
            root.path(),
            0,
            icons.path(),
            &existing,
            &mut seen,
            &mut apps,
            &mut missing,
        );
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].name.to_lowercase(), "café");
    }

    #[test]
    fn orphan_icon_pruning_keeps_active_and_removes_stale_pngs() {
        let dir = tempfile::tempdir().unwrap();
        let active = dir.path().join("keep.png");
        let stale = dir.path().join("stale.png");
        let temp = dir.path().join("broken.tmp");
        std::fs::write(&active, b"png").unwrap();
        std::fs::write(&stale, b"old").unwrap();
        std::fs::write(&temp, b"tmp").unwrap();

        let apps = vec![AppEntry {
            id: "app:keep".into(),
            name: "Keep".into(),
            localized_name: None,
            launch_path: PathBuf::from(r"C:\keep.exe"),
            icon_path: Some(active.clone()),
            is_virtual: false,
        }];
        prune_orphan_icons(dir.path(), &apps);
        assert!(active.exists());
        assert!(!stale.exists());
        assert!(!temp.exists());
    }
}
