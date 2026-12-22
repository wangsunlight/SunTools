use super::{ComGuard, to_wide};
use crate::{SystemAction, fnv1a_hex};
use anyhow::{Context, Result};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_CANCELLED, ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, GetLastError, LPARAM,
    LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::Power::SetSuspendState;
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_DWORD, RegCloseKey, RegCreateKeyExW,
    RegQueryValueExW, RegSetValueExW,
};
use windows_sys::Win32::System::Shutdown::LockWorkStation;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows_sys::Win32::UI::Shell::{
    SEE_MASK_FLAG_NO_UI, SEE_MASK_INVOKEIDLIST, SEE_MASK_NOASYNC, SHCNE_ASSOCCHANGED, SHCNF_IDLIST,
    SHChangeNotify, SHELLEXECUTEINFOW, SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI, SHERB_NOSOUND,
    SHEmptyRecycleBinW, SHParseDisplayName, ShellExecuteExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    HWND_BROADCAST, SMTO_ABORTIFHUNG, SW_SHOW, SendMessageTimeoutW, WM_SETTINGCHANGE,
};

pub fn open_target(target: &str) -> Result<()> {
    with_open_request(target, |request| {
        if unsafe { ShellExecuteExW(request) } != 0 {
            return Ok(());
        }
        let error = unsafe { GetLastError() };
        if error == ERROR_CANCELLED {
            anyhow::bail!("已取消打开");
        }
        anyhow::bail!("无法打开 '{target}'（系统错误 {error}）");
    })
}

fn with_open_request(
    target: &str,
    invoke: impl FnOnce(&mut SHELLEXECUTEINFOW) -> Result<()>,
) -> Result<()> {
    anyhow::ensure!(!target.is_empty() && !target.contains('\0'), "目标路径无效");
    let _com = ComGuard::init_sta();
    let file = to_wide(target);
    let mut request = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: windows_sys::w!("open"),
        lpFile: file.as_ptr(),
        nShow: SW_SHOW,
        ..unsafe { std::mem::zeroed() }
    };
    invoke(&mut request)
}

pub fn open_target_as_admin(target: &str) -> Result<()> {
    with_admin_request(target, |request| {
        if unsafe { ShellExecuteExW(request) } != 0 {
            return Ok(());
        }
        let error = unsafe { GetLastError() };
        if error == ERROR_CANCELLED {
            anyhow::bail!("已取消以管理员身份打开");
        }
        anyhow::bail!("无法以管理员身份打开此应用（系统错误 {error}）");
    })
}

fn is_apps_folder_target(target: &str) -> bool {
    const PREFIX: &str = r"shell:AppsFolder\";
    target
        .get(..PREFIX.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(PREFIX))
}

fn windows_root_dir() -> PathBuf {
    std::env::var_os("SYSTEMROOT")
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var_os("WINDIR").filter(|v| !v.is_empty()))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
}

fn explorer_exe_path() -> PathBuf {
    windows_root_dir().join("explorer.exe")
}

fn shutdown_exe_path() -> PathBuf {
    windows_root_dir().join("System32").join("shutdown.exe")
}

struct CoTaskMemGuard(*mut core::ffi::c_void);

impl Drop for CoTaskMemGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CoTaskMemFree(self.0);
            }
        }
    }
}

struct LocalFreeGuard(*mut core::ffi::c_void);

impl Drop for LocalFreeGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                LocalFree(self.0 as _);
            }
        }
    }
}

fn with_admin_request(
    target: &str,
    invoke: impl FnOnce(&mut SHELLEXECUTEINFOW) -> Result<()>,
) -> Result<()> {
    anyhow::ensure!(!target.is_empty() && !target.contains('\0'), "应用路径无效");
    let _com = ComGuard::init_sta();
    let file = to_wide(target);
    let mut request = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: windows_sys::w!("runas"),
        nShow: SW_SHOW,
        ..unsafe { std::mem::zeroed() }
    };
    if !is_apps_folder_target(target) {
        request.lpFile = file.as_ptr();
        return invoke(&mut request);
    }

    // Packaged apps expose runas through their Shell context menu, not a file path.
    let mut pidl = std::ptr::null_mut();
    let hr = unsafe {
        SHParseDisplayName(
            file.as_ptr(),
            std::ptr::null_mut(),
            &mut pidl,
            0,
            std::ptr::null_mut(),
        )
    };
    anyhow::ensure!(hr >= 0 && !pidl.is_null(), "无法找到此应用，请重新扫描应用");
    let _pidl_guard = CoTaskMemGuard(pidl.cast());
    request.fMask |= SEE_MASK_INVOKEIDLIST;
    request.lpIDList = pidl.cast();
    invoke(&mut request)
}

fn format_explorer_select_arg(path: &Path) -> Option<String> {
    let normalized = path.to_string_lossy().replace('"', "").replace('/', "\\");
    let trimmed = normalized.trim_end_matches('\\');
    if trimmed.is_empty() {
        return None;
    }
    // Drive roots like "C:\" become "C:" after trimming; Explorer cannot `/select` a root drive.
    if trimmed.len() == 2 && trimmed.as_bytes()[1] == b':' {
        return None;
    }
    Some(format!("/select,\"{trimmed}\""))
}

pub fn reveal_in_file_manager(path: &Path) -> Result<()> {
    // Explorer requires `/select,"C:\path with spaces"` — Rust's `Command::arg` would quote
    // the entire flag as `"/select,C:\path with spaces"`, which Explorer silently ignores.
    // A trailing backslash before `"` would escape the closing quote, so normalize `/` and
    // strip trailing `\`, falling back to opening bare drive roots directly.
    let explorer = explorer_exe_path();
    if let Some(arg) = format_explorer_select_arg(path) {
        Command::new(&explorer)
            .raw_arg(arg)
            .spawn()
            .with_context(|| format!("failed to reveal {}", path.display()))?;
    } else {
        let normalized = path.to_string_lossy().replace('/', "\\");
        Command::new(&explorer)
            .arg(normalized)
            .spawn()
            .with_context(|| format!("failed to open {}", path.display()))?;
    }
    Ok(())
}

struct RegKeyGuard(HKEY);

impl Drop for RegKeyGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                RegCloseKey(self.0);
            }
        }
    }
}

fn open_hkcu_rw(subkey: &str) -> Result<RegKeyGuard> {
    let subkey_w = to_wide(subkey);
    let mut hkey: HKEY = std::ptr::null_mut();
    let rc = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            subkey_w.as_ptr(),
            0,
            std::ptr::null(),
            0,
            KEY_READ | KEY_WRITE,
            std::ptr::null(),
            &mut hkey,
            std::ptr::null_mut(),
        )
    };
    anyhow::ensure!(
        rc == ERROR_SUCCESS && !hkey.is_null(),
        "无法打开注册表键 HKCU\\{subkey}（错误 {rc}）"
    );
    Ok(RegKeyGuard(hkey))
}

fn read_reg_dword(hkey: HKEY, name: &str) -> Option<u32> {
    let name_w = to_wide(name);
    let mut ty: u32 = 0;
    let mut value: u32 = 0;
    let mut size = std::mem::size_of::<u32>() as u32;
    let rc = unsafe {
        RegQueryValueExW(
            hkey,
            name_w.as_ptr(),
            std::ptr::null(),
            &mut ty,
            (&mut value as *mut u32).cast::<u8>(),
            &mut size,
        )
    };
    (rc == ERROR_SUCCESS && ty == REG_DWORD && size == 4).then_some(value)
}

fn write_reg_dword(hkey: HKEY, name: &str, value: u32) -> Result<()> {
    let name_w = to_wide(name);
    let rc = unsafe {
        RegSetValueExW(
            hkey,
            name_w.as_ptr(),
            0,
            REG_DWORD,
            (&value as *const u32).cast::<u8>(),
            std::mem::size_of::<u32>() as u32,
        )
    };
    anyhow::ensure!(rc == ERROR_SUCCESS, "写入注册表值 {name} 失败（错误 {rc}）");
    Ok(())
}

pub fn execute_system_action(action: SystemAction) -> Result<()> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    match action {
        SystemAction::LockScreen => {
            let ok = unsafe { LockWorkStation() };
            anyhow::ensure!(
                ok != 0,
                "锁定屏幕失败 ({})",
                std::io::Error::last_os_error()
            );
        }
        SystemAction::Sleep => {
            let ok = unsafe { SetSuspendState(0, 0, 0) };
            anyhow::ensure!(
                ok != 0,
                "进入睡眠状态失败 ({})",
                std::io::Error::last_os_error()
            );
        }
        SystemAction::EmptyTrash => {
            let _com = ComGuard::init_sta();
            // SHEmptyRecycleBinW returns E_UNEXPECTED (0x8000FFFF) when the recycle bin is already empty.
            const E_UNEXPECTED: i32 = 0x8000_FFFF_u32 as i32;
            let hr = unsafe {
                SHEmptyRecycleBinW(
                    std::ptr::null_mut(),
                    std::ptr::null(),
                    SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND,
                )
            };
            anyhow::ensure!(
                hr >= 0 || hr == E_UNEXPECTED,
                "清空回收站失败 (HRESULT 0x{:08X})",
                hr as u32
            );
        }
        SystemAction::ToggleDarkMode => {
            let key = open_hkcu_rw(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
                .context("切换深浅色模式失败")?;
            let cur = read_reg_dword(key.0, "AppsUseLightTheme").unwrap_or(1);
            let next = if cur == 0 { 1 } else { 0 };
            write_reg_dword(key.0, "AppsUseLightTheme", next).context("切换深浅色模式失败")?;
            write_reg_dword(key.0, "SystemUsesLightTheme", next).context("切换深浅色模式失败")?;
            let param = to_wide("ImmersiveColorSet");
            unsafe {
                let mut _res = 0usize;
                SendMessageTimeoutW(
                    HWND_BROADCAST,
                    WM_SETTINGCHANGE,
                    0,
                    param.as_ptr() as LPARAM,
                    SMTO_ABORTIFHUNG,
                    150,
                    &mut _res,
                );
            }
        }
        SystemAction::ToggleHiddenFiles => {
            let key = open_hkcu_rw(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced")
                .context("切换显示隐藏文件失败")?;
            let cur = read_reg_dword(key.0, "Hidden").unwrap_or(2);
            let next = if cur == 1 { 2 } else { 1 };
            write_reg_dword(key.0, "Hidden", next).context("切换显示隐藏文件失败")?;
            let param = to_wide("ShellState");
            unsafe {
                SHChangeNotify(
                    SHCNE_ASSOCCHANGED as i32,
                    SHCNF_IDLIST,
                    std::ptr::null(),
                    std::ptr::null(),
                );
                let mut _res = 0usize;
                SendMessageTimeoutW(
                    HWND_BROADCAST,
                    WM_SETTINGCHANGE,
                    0,
                    param.as_ptr() as LPARAM,
                    SMTO_ABORTIFHUNG,
                    150,
                    &mut _res,
                );
            }
        }
        SystemAction::Restart => {
            let status = Command::new(shutdown_exe_path())
                .args(["/r", "/t", "0"])
                .creation_flags(CREATE_NO_WINDOW)
                .status()
                .context("请求重启失败")?;
            anyhow::ensure!(
                status.success(),
                "请求重启失败（退出码 {:?}）",
                status.code()
            );
        }
        SystemAction::Shutdown => {
            let status = Command::new(shutdown_exe_path())
                .args(["/s", "/t", "0"])
                .creation_flags(CREATE_NO_WINDOW)
                .status()
                .context("请求关机失败")?;
            anyhow::ensure!(
                status.success(),
                "请求关机失败（退出码 {:?}）",
                status.code()
            );
        }
    }
    Ok(())
}

// --- Windows per-user IPC isolation helpers ---

fn current_user_sid_string() -> Option<String> {
    unsafe {
        let mut token = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 || token.is_null() {
            return None;
        }
        struct HandleGuard(windows_sys::Win32::Foundation::HANDLE);
        impl Drop for HandleGuard {
            fn drop(&mut self) {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
        let _token_guard = HandleGuard(token);

        let mut needed: u32 = 0;
        let _ = GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut needed);
        if (needed as usize) < std::mem::size_of::<TOKEN_USER>()
            || GetLastError() != ERROR_INSUFFICIENT_BUFFER
        {
            return None;
        }
        const _: () = assert!(align_of::<usize>() >= align_of::<TOKEN_USER>());
        let word_count = (needed as usize).div_ceil(std::mem::size_of::<usize>());
        let mut buf = vec![0usize; word_count];
        let mut returned: u32 = 0;
        if GetTokenInformation(
            token,
            TokenUser,
            buf.as_mut_ptr().cast(),
            needed,
            &mut returned,
        ) == 0
            || (returned as usize) < std::mem::size_of::<TOKEN_USER>()
        {
            return None;
        }
        // SAFETY: `buf` is `usize`-aligned (>= align_of::<TOKEN_USER>()) and has at least
        // `size_of::<TOKEN_USER>()` initialized bytes written by `GetTokenInformation`.
        let token_user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut sid_wide: *mut u16 = std::ptr::null_mut();
        if ConvertSidToStringSidW(token_user.User.Sid, &mut sid_wide) == 0 || sid_wide.is_null() {
            return None;
        }
        let _sid_guard = LocalFreeGuard(sid_wide.cast());
        let mut len = 0usize;
        while *sid_wide.add(len) != 0 {
            len += 1;
        }
        let sid = String::from_utf16_lossy(std::slice::from_raw_parts(sid_wide, len));
        Some(sid)
    }
}

pub fn current_user_ipc_id() -> String {
    if let Some(sid) = current_user_sid_string() {
        return fnv1a_hex(&sid);
    }
    let domain = std::env::var("USERDOMAIN").unwrap_or_default();
    let user = std::env::var("USERNAME").unwrap_or_else(|_| "unknown".into());
    fnv1a_hex(&format!("{domain}\\{user}").to_ascii_lowercase())
}

pub fn with_current_user_security_descriptor<R>(
    f: impl FnOnce(*const core::ffi::c_void) -> R,
) -> Option<R> {
    let sid = current_user_sid_string()?;
    let sddl = to_wide(format!("D:P(A;;GA;;;{sid})"));
    unsafe {
        let mut sd_ptr: *mut core::ffi::c_void = std::ptr::null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut sd_ptr,
            std::ptr::null_mut(),
        ) == 0
            || sd_ptr.is_null()
        {
            return None;
        }
        let _guard = LocalFreeGuard(sd_ptr);
        Some(f(sd_ptr as *const core::ffi::c_void))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_request_uses_noasync_no_ui_and_validates_target() {
        let target = r"C:\Program Files\SunTools\工具.lnk";
        with_open_request(target, |request| {
            let wide = to_wide(target);
            assert_eq!(
                unsafe { std::slice::from_raw_parts(request.lpFile, wide.len()) },
                wide
            );
            assert_eq!(
                unsafe { std::slice::from_raw_parts(request.lpVerb, 5) },
                to_wide("open")
            );
            assert!(request.lpParameters.is_null());
            assert!(request.lpIDList.is_null());
            assert_eq!(
                request.fMask & (SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI),
                SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI
            );
            assert_eq!(request.nShow, SW_SHOW);
            Ok(())
        })
        .unwrap();
        assert!(with_open_request("", |_| panic!()).is_err());
        assert!(with_open_request("bad\0path", |_| panic!()).is_err());
    }

    #[test]
    fn open_target_fails_cleanly_on_missing_path_on_background_thread() {
        let missing = r"C:\__suntools_nonexistent_path__\missing_target.exe";
        let handle = std::thread::spawn(move || open_target(missing));
        let result = handle.join().unwrap();
        assert!(result.is_err());
    }

    #[test]
    fn admin_request_keeps_the_application_path_and_has_no_arguments() {
        let target = r"C:\Program Files\SunTools\工具.lnk";
        with_admin_request(target, |request| {
            let wide = to_wide(target);
            assert_eq!(
                unsafe { std::slice::from_raw_parts(request.lpFile, wide.len()) },
                wide
            );
            assert!(request.lpParameters.is_null());
            assert!(request.lpIDList.is_null());
            assert_eq!(request.fMask & SEE_MASK_INVOKEIDLIST, 0);
            Ok(())
        })
        .unwrap();
        assert!(with_admin_request("bad\0path", |_| panic!()).is_err());
    }

    #[test]
    #[ignore = "requires Windows Terminal installed"]
    fn terminal_admin_uses_the_shell_item_without_starting_a_process() {
        with_admin_request(
            r"shell:AppsFolder\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App",
            |request| {
                assert!(!request.lpIDList.is_null());
                assert!(request.lpFile.is_null() && request.lpParameters.is_null());
                assert_eq!(request.fMask & SEE_MASK_INVOKEIDLIST, SEE_MASK_INVOKEIDLIST);
                assert_eq!(
                    unsafe { std::slice::from_raw_parts(request.lpVerb, 6) },
                    to_wide("runas")
                );
                Ok(())
            },
        )
        .unwrap();
    }

    #[test]
    fn explorer_select_arg_normalizes_slashes_and_trailing_backslashes() {
        assert_eq!(
            format_explorer_select_arg(Path::new(r"C:\Users\demo\folder\")),
            Some(r#"/select,"C:\Users\demo\folder""#.into())
        );
        assert_eq!(
            format_explorer_select_arg(Path::new("C:/Users/demo/file.txt")),
            Some(r#"/select,"C:\Users\demo\file.txt""#.into())
        );
        assert_eq!(format_explorer_select_arg(Path::new(r"C:\")), None);
    }

    #[test]
    fn current_user_ipc_isolation_helpers_succeed() {
        let sid = current_user_sid_string().unwrap();
        assert!(sid.starts_with("S-1-"), "unexpected SID: {sid}");
        let id = current_user_ipc_id();
        assert_eq!(id.len(), 16);
        assert!(id.bytes().all(|b| b.is_ascii_hexdigit()));
        let got_sd = with_current_user_security_descriptor(|ptr| !ptr.is_null());
        assert_eq!(got_sd, Some(true));
    }

    #[test]
    fn apps_folder_prefix_is_case_insensitive_and_system_binaries_are_absolute() {
        assert!(is_apps_folder_target(r"shell:AppsFolder\Foo!App"));
        assert!(is_apps_folder_target(r"SHELL:appsfolder\Foo!App"));
        assert!(!is_apps_folder_target(r"C:\Program Files\App.exe"));
        assert!(!is_apps_folder_target("中文应用路径"));

        let explorer = explorer_exe_path();
        let shutdown = shutdown_exe_path();
        assert!(explorer.is_absolute());
        assert!(shutdown.is_absolute());
        assert!(explorer.ends_with("explorer.exe"));
        assert!(shutdown.ends_with(Path::new("System32").join("shutdown.exe")));
    }
}
