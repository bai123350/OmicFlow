//! Platform folder selection for the desktop project home.
#[cfg(windows)]
#[tauri::command]
pub(crate) async fn select_project_folder(
    window: tauri::Window,
    initial_directory: Option<String>,
    language: Option<String>,
) -> Result<Option<String>, String> {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let owner = window.clone();
    let english = language.as_deref() == Some("en");
    window
        .run_on_main_thread(move || {
            let result = owner
                .hwnd()
                .map_err(|error| error.to_string())
                .and_then(|hwnd| {
                    windows_picker::choose(hwnd, initial_directory.as_deref(), english).map_err(
                        |error| {
                            if english {
                                format!("Could not choose a folder: {error}")
                            } else {
                                format!("无法选择文件夹：{error}")
                            }
                        },
                    )
                });
            let _ = sender.send(result);
        })
        .map_err(|error| error.to_string())?;
    receiver.await.map_err(|_| {
        if english {
            "The folder picker was closed".to_owned()
        } else {
            "文件夹选择窗口已关闭".to_owned()
        }
    })?
}

#[cfg(windows)]
mod windows_picker {
    use windows::{
        core::{w, Result, HRESULT, HSTRING},
        Win32::{
            Foundation::{ERROR_CANCELLED, HWND},
            System::Com::{
                CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
            },
            UI::Shell::{
                FileOpenDialog, IFileOpenDialog, IShellItem, SHCreateItemFromParsingName,
                FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS,
                SIGDN_FILESYSPATH,
            },
        },
    };

    pub(super) fn choose(
        owner: HWND,
        initial: Option<&str>,
        english: bool,
    ) -> Result<Option<String>> {
        // Balance both S_OK and S_FALSE on the window's own STA thread.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
        let result = show_dialog(owner, initial, english);
        unsafe { CoUninitialize() };
        result
    }

    fn show_dialog(owner: HWND, initial: Option<&str>, english: bool) -> Result<Option<String>> {
        // The live Tauri window owns this modal dialog. All COM objects are used and
        // released on its thread before choose() uninitializes the apartment.
        unsafe {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            dialog.SetOptions(
                dialog.GetOptions()?
                    | FOS_PICKFOLDERS
                    | FOS_FORCEFILESYSTEM
                    | FOS_PATHMUSTEXIST
                    | FOS_NOCHANGEDIR,
            )?;
            dialog.SetTitle(if english {
                w!("Select Folder")
            } else {
                w!("选择文件夹")
            })?;
            if let Some(directory) =
                initial.and_then(|path| super::super::LocalDirectory::open(path).ok())
            {
                let path = HSTRING::from(directory.path.as_str());
                let folder: Result<IShellItem> = SHCreateItemFromParsingName(&path, None);
                if let Ok(folder) = folder {
                    let _ = dialog.SetFolder(&folder);
                }
            }
            match dialog.Show(Some(owner)) {
                Err(error) if error.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => {
                    return Ok(None)
                }
                result => result?,
            }
            let path = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
            let decoded = path.to_string();
            CoTaskMemFree(Some(path.0.cast()));
            Ok(Some(decoded?))
        }
    }
}

#[cfg(not(windows))]
#[tauri::command]
pub(crate) async fn select_project_folder(
    language: Option<String>,
) -> Result<Option<String>, String> {
    if language.as_deref() == Some("en") {
        Err("Enter the absolute path of a local folder.".to_owned())
    } else {
        Err("请在路径输入框中填写本机文件夹的绝对路径。".to_owned())
    }
}
