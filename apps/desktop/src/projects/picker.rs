//! Owner-modal platform pickers for folders and composer file references.
#[cfg(windows)]
use super::{composer_files, ProjectStore};
#[cfg(windows)]
use crate::storage::chat::ChatStore;
#[cfg(windows)]
use windows_picker::Target;

#[cfg(windows)]
#[tauri::command]
pub(crate) async fn select_project_folder(
    window: tauri::Window,
    initial_directory: Option<String>,
    language: Option<String>,
    for_browsing: Option<bool>,
) -> Result<Option<String>, String> {
    let path = native_selection(window, initial_directory, language, Target::Folder)
        .await?
        .and_then(|paths| paths.into_iter().next());
    if let Some(path) = path.as_deref().filter(|_| for_browsing == Some(true)) {
        crate::workspace_files::remember_picked_folder(path)?;
    }
    Ok(path)
}

#[cfg(windows)]
#[tauri::command]
pub(crate) async fn select_composer_files(
    window: tauri::Window,
    project_path: String,
    session_id: i64,
    language: Option<String>,
    projects: tauri::State<'_, ProjectStore>,
    store: tauri::State<'_, ChatStore>,
) -> Result<composer_files::Selection, String> {
    if session_id <= 0 {
        return Err("请先打开要添加文件的会话。".into());
    }
    store.verify_session(Some(session_id)).await?;
    let project = projects
        .run(move |projects| projects.prepare_file_project(&project_path))
        .await?;
    let Some(paths) =
        native_selection(window, Some(project.path.clone()), language, Target::Files).await?
    else {
        return Ok(composer_files::Selection::default());
    };
    let _session = store.session_gate.read().await;
    store.verify_session(Some(session_id)).await?;
    projects
        .run(move |projects| {
            projects.verify_file_project(&project.path)?;
            Ok(composer_files::adopt_files(&project, paths))
        })
        .await
}

#[cfg(windows)]
async fn native_selection(
    window: tauri::Window,
    initial_directory: Option<String>,
    language: Option<String>,
    target: Target,
) -> Result<Option<Vec<String>>, String> {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let owner = window.clone();
    let english = language.as_deref() == Some("en");
    window
        .run_on_main_thread(move || {
            let result = owner
                .hwnd()
                .map_err(|error| error.to_string())
                .and_then(|hwnd| {
                    windows_picker::choose(hwnd, initial_directory.as_deref(), english, target)
                        .map_err(|error| {
                            let message = match (target, english) {
                                (Target::Folder, true) => "Could not choose a folder",
                                (Target::Folder, false) => "无法选择文件夹",
                                (Target::Files, true) => "Could not choose files",
                                (Target::Files, false) => "无法选择文件",
                            };
                            format!("{message}: {error}")
                        })
                });
            let _ = sender.send(result);
        })
        .map_err(|error| error.to_string())?;
    receiver.await.map_err(|_| {
        if english {
            "The selection window was closed".to_owned()
        } else {
            "选择窗口已关闭".to_owned()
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
                FOS_ALLOWMULTISELECT, FOS_DONTADDTORECENT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM,
                FOS_NOCHANGEDIR, FOS_NODEREFERENCELINKS, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS,
                SIGDN_FILESYSPATH,
            },
        },
    };

    #[derive(Clone, Copy)]
    pub(super) enum Target {
        Folder,
        Files,
    }

    pub(super) fn choose(
        owner: HWND,
        initial: Option<&str>,
        english: bool,
        target: Target,
    ) -> Result<Option<Vec<String>>> {
        // Balance both S_OK and S_FALSE on the window's own STA thread.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
        let result = show_dialog(owner, initial, english, target);
        unsafe { CoUninitialize() };
        result
    }

    fn show_dialog(
        owner: HWND,
        initial: Option<&str>,
        english: bool,
        target: Target,
    ) -> Result<Option<Vec<String>>> {
        // The live Tauri window owns this modal dialog. All COM objects are used and
        // released on its thread before choose() uninitializes the apartment.
        unsafe {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            let mode = match target {
                Target::Folder => FOS_PICKFOLDERS,
                Target::Files => {
                    FOS_ALLOWMULTISELECT
                        | FOS_FILEMUSTEXIST
                        | FOS_NODEREFERENCELINKS
                        | FOS_DONTADDTORECENT
                }
            };
            dialog.SetOptions(
                dialog.GetOptions()?
                    | mode
                    | FOS_FORCEFILESYSTEM
                    | FOS_PATHMUSTEXIST
                    | FOS_NOCHANGEDIR,
            )?;
            dialog.SetTitle(match (target, english) {
                (Target::Folder, true) => w!("Select folder"),
                (Target::Folder, false) => w!("选择文件夹"),
                (Target::Files, true) => w!("Add local files"),
                (Target::Files, false) => w!("添加本机文件"),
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
            let paths = match target {
                Target::Folder => vec![display_path(dialog.GetResult()?)?],
                Target::Files => {
                    let items = dialog.GetResults()?;
                    (0..items.GetCount()?)
                        .map(|index| display_path(items.GetItemAt(index)?))
                        .collect::<Result<Vec<_>>>()?
                }
            };
            Ok(Some(paths))
        }
    }

    fn display_path(item: IShellItem) -> Result<String> {
        // The Shell allocates a UTF-16 path with the COM allocator.
        unsafe {
            let path = item.GetDisplayName(SIGDN_FILESYSPATH)?;
            let decoded = path.to_string();
            CoTaskMemFree(Some(path.0.cast()));
            Ok(decoded?)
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

#[cfg(not(windows))]
#[tauri::command]
pub(crate) async fn select_composer_files(language: Option<String>) -> Result<(), String> {
    if language.as_deref() == Some("en") {
        Err("The local file picker is available in the Windows desktop app.".into())
    } else {
        Err("本机文件选择器适用于 Windows 桌面应用。".into())
    }
}
