use serde::Serialize;
use std::path::PathBuf;

#[cfg(windows)]
pub(super) fn windows_system_directory() -> Result<PathBuf, String> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buffer = [0u16; 260];
    let len = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    if len == 0 || len >= buffer.len() {
        return Err("无法定位 Windows 系统目录。".into());
    }
    Ok(PathBuf::from(OsString::from_wide(&buffer[..len])))
}

#[cfg(windows)]
pub(super) const POWERSHELL: &str = r"WindowsPowerShell\v1.0\powershell.exe";

#[derive(Serialize)]
pub(crate) struct LocalEnvironment {
    powershell: Option<PathBuf>,
    ssh: Option<PathBuf>,
}

#[tauri::command]
pub(crate) async fn detect_local_environment() -> Result<LocalEnvironment, String> {
    tauri::async_runtime::spawn_blocking(|| {
        #[cfg(windows)]
        let powershell = Some(windows_system_directory()?.join(POWERSHELL)).filter(|p| p.is_file());
        #[cfg(not(windows))]
        let powershell = None;

        let ssh = std::env::var_os("PATH").and_then(|paths| {
            std::env::split_paths(&paths)
                .filter(|dir| dir.is_absolute())
                .map(|dir| dir.join(if cfg!(windows) { "ssh.exe" } else { "ssh" }))
                .find(|path| path.is_file())
        });
        Ok(LocalEnvironment { powershell, ssh })
    })
    .await
    .map_err(|_| "读取本机工具路径失败。".to_owned())?
}
