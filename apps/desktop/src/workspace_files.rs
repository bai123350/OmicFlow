use crate::{agent::dispatcher::Dispatcher, projects::ProjectStore, servers::ssh};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Read},
    path::{Component, Path, PathBuf},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::State;

const ENTRY_LIMIT: usize = 500;
const PATH_LIMIT: usize = 4096;
const TEXT_LIMIT: usize = 128 * 1024;
const IMAGE_LIMIT: usize = 2 * 1024 * 1024;
const IMAGE_HEADER: usize = 12;
const REMOTE_SCRIPT: &str = include_str!("workspace_files_remote.py");
const REMOTE_HEADER: &[u8] = b"KAGENTFILES\0";
const REMOTE_LIST_LIMIT: usize = 1024 * 1024;

// Only the native folder picker can grant an additional root to the Files pane.
static PICKED_FOLDER: Mutex<Option<PathBuf>> = Mutex::new(None);

#[cfg(windows)]
pub(crate) fn remember_picked_folder(path: &str) -> Result<(), String> {
    *PICKED_FOLDER.lock().map_err(|_| "无法保存文件夹选择。")? = Some(local_path(path)?);
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum EntryKind {
    Directory,
    File,
    Other,
}

#[derive(Deserialize, Serialize)]
struct Entry {
    name: String,
    kind: EntryKind,
    size: Option<u64>,
    modified: Option<i64>,
}

#[derive(Serialize)]
struct FileEntry {
    #[serde(flatten)]
    details: Entry,
    path: String,
}

#[derive(Serialize)]
pub(crate) struct FileListing {
    path: String,
    parent: Option<String>,
    entries: Vec<FileEntry>,
    truncated: bool,
}

#[derive(Deserialize)]
struct RemoteListing {
    path: String,
    parent: Option<String>,
    entries: Vec<Entry>,
    truncated: bool,
}

impl FileListing {
    fn sort(mut self) -> Self {
        self.entries.sort_by_cached_key(|entry| {
            (
                entry.details.kind,
                entry.details.name.to_lowercase(),
                entry.details.name.clone(),
            )
        });
        self
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum PreviewKind {
    Text,
    Image,
    Unsupported,
}

#[derive(Serialize)]
pub(crate) struct FilePreview {
    kind: PreviewKind,
    content: String,
    truncated: bool,
}

fn checked_path(path: &str) -> Result<&str, String> {
    if path.is_empty() || path.len() > PATH_LIMIT || path.contains('\0') {
        return Err("文件路径为空、过长或包含无效字符。".into());
    }
    Ok(path)
}

fn local_path(path: &str) -> Result<PathBuf, String> {
    let input = Path::new(checked_path(path)?);
    if !input.is_absolute() {
        return Err("请输入本机绝对路径。".into());
    }
    #[cfg(windows)]
    if !matches!(input.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::Disk(_)))
    {
        return Err("请选择本机磁盘上的普通文件或目录。".into());
    }
    let mut path = PathBuf::new();
    for component in input.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                path.pop();
            }
            other => {
                if cfg!(windows)
                    && matches!(other, Component::Normal(name) if !kagent_core::agent::research::valid_folder_name(&name.to_string_lossy()))
                {
                    return Err("请选择本机磁盘上的普通文件或目录。".into());
                }
                path.push(other.as_os_str());
            }
        }
    }
    Ok(path)
}

async fn authorized_local(
    projects: &ProjectStore,
    project: Option<&str>,
    requested: Option<&str>,
) -> Result<(PathBuf, PathBuf), String> {
    let picked = PICKED_FOLDER
        .lock()
        .map_err(|_| "无法读取文件夹选择。")?
        .clone();
    let project_root = project.map(local_path).transpose()?;
    let path = requested
        .map(local_path)
        .transpose()?
        .or_else(|| project_root.clone())
        .or_else(|| picked.clone())
        .ok_or("请打开本机项目，或点击「选择文件夹」选择要浏览的目录。")?;
    if let Some(root) = picked.filter(|root| path.starts_with(root)) {
        return Ok((path, root));
    }
    if let (Some(root), Some(registered)) = (project_root, project) {
        if path.starts_with(&root) {
            projects.registered_name(registered.to_owned()).await?;
            return Ok((path, root));
        }
    }
    Err("此路径位于项目之外。请点击「选择文件夹」授权浏览该目录。".into())
}

fn display_path(path: &Path) -> Result<String, String> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| "无法显示此文件路径。".into())
}

#[cfg(not(windows))]
fn hold_directories(path: &Path) -> Result<(), String> {
    for directory in path.ancestors().filter(|path| !path.as_os_str().is_empty()) {
        let details = fs::symlink_metadata(directory)
            .map_err(|error| format!("无法访问本机目录：{error}"))?;
        if !details.is_dir() {
            return Err("请选择普通目录，路径不能经过符号链接。".into());
        }
    }
    Ok(())
}

#[cfg(windows)]
use crate::research::local::hold_local_directories as hold_directories;

fn entry_kind(details: &fs::Metadata) -> EntryKind {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_DEVICE, FILE_ATTRIBUTE_REPARSE_POINT,
        };
        if details.file_attributes() & (FILE_ATTRIBUTE_DEVICE | FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return EntryKind::Other;
        }
    }
    if details.is_dir() {
        EntryKind::Directory
    } else if details.is_file() {
        EntryKind::File
    } else {
        EntryKind::Other
    }
}

fn modified_millis(time: SystemTime) -> Option<i64> {
    match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => i64::try_from(duration.as_millis()).ok(),
        Err(error) => i64::try_from(error.duration().as_millis())
            .ok()
            .map(|value| -value),
    }
}

fn list_local(directory: &Path) -> Result<FileListing, String> {
    #[cfg(windows)]
    let _held = hold_directories(directory)?;
    #[cfg(not(windows))]
    hold_directories(directory)?;
    let paths = fs::read_dir(directory).map_err(|error| format!("无法打开本机目录：{error}"))?;
    let mut entries = Vec::new();
    let mut truncated = false;
    for (index, item) in paths.enumerate() {
        if index == ENTRY_LIMIT {
            truncated = true;
            break;
        }
        let item = item.map_err(|error| format!("无法读取本机目录：{error}"))?;
        let Ok(name) = item.file_name().into_string() else {
            truncated = true;
            continue;
        };
        let path = display_path(&item.path())?;
        let details = item.metadata().ok();
        let kind = details.as_ref().map_or(EntryKind::Other, entry_kind);
        let size = details
            .as_ref()
            .filter(|_| kind == EntryKind::File)
            .map(fs::Metadata::len);
        let modified = details
            .and_then(|metadata| metadata.modified().ok())
            .and_then(modified_millis);
        entries.push(FileEntry {
            details: Entry {
                name,
                kind,
                size,
                modified,
            },
            path,
        });
    }
    Ok(FileListing {
        path: display_path(directory)?,
        parent: directory.parent().map(display_path).transpose()?,
        entries,
        truncated,
    }
    .sort())
}

fn image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else {
        None
    }
}

fn read_preview(mut file: impl Read) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::with_capacity(IMAGE_HEADER);
    (&mut file)
        .take(IMAGE_HEADER as u64)
        .read_to_end(&mut bytes)?;
    let limit = if image_mime(&bytes).is_some() {
        IMAGE_LIMIT
    } else {
        TEXT_LIMIT
    };
    file.take((limit + 1 - bytes.len()) as u64)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

pub(crate) fn preview_bytes(bytes: &[u8]) -> FilePreview {
    let unsupported = |truncated| FilePreview {
        kind: PreviewKind::Unsupported,
        content: String::new(),
        truncated,
    };
    if let Some(mime) = image_mime(bytes) {
        if bytes.len() > IMAGE_LIMIT {
            return unsupported(true);
        }
        return FilePreview {
            kind: PreviewKind::Image,
            content: format!("data:{mime};base64,{}", STANDARD.encode(bytes)),
            truncated: false,
        };
    }
    let truncated = bytes.len() > TEXT_LIMIT;
    let sample = &bytes[..bytes.len().min(TEXT_LIMIT)];
    let sample = sample.strip_prefix(b"\xef\xbb\xbf").unwrap_or(sample);
    let text = match std::str::from_utf8(sample) {
        Ok(text) => text,
        Err(error) if truncated && error.error_len().is_none() => {
            std::str::from_utf8(&sample[..error.valid_up_to()]).expect("valid UTF-8 prefix")
        }
        Err(_) => return unsupported(false),
    };
    if text.chars().any(|character| {
        character.is_control() && !matches!(character, '\n' | '\r' | '\t' | '\u{000c}')
    }) {
        return unsupported(false);
    }
    FilePreview {
        kind: PreviewKind::Text,
        content: text.to_owned(),
        truncated,
    }
}

fn verified_text(bytes: &[u8], expected: &str) -> Result<String, String> {
    use sha2::{Digest, Sha256};

    if bytes.len() > TEXT_LIMIT {
        return Err(format!(
            "快照超过 {} KiB，无法核验完整文件。",
            TEXT_LIMIT / 1024
        ));
    }
    // Hash the exact payload, including the optional UTF-8 BOM, before display.
    if format!("{:x}", Sha256::digest(bytes)) != expected {
        return Err("远端脚本与记录的 SHA-256 不符，已停止显示。".into());
    }
    let preview = preview_bytes(bytes);
    if preview.kind != PreviewKind::Text {
        return Err("快照不是可显示的 UTF-8 文本。".into());
    }
    Ok(preview.content)
}

pub(crate) async fn verified_remote_text(
    routes: &Dispatcher,
    host: &str,
    path: &str,
    sha256: &str,
) -> Result<String, String> {
    require_alias(routes, host)?;
    checked_path(path)?;
    let response = read_remote(host, "preview", path, TEXT_LIMIT + 1).await?;
    verified_text(remote_payload(&response)?, sha256)
}

pub(crate) const SNAPSHOT_LIMIT: usize = 16 * 1024 * 1024;

/// Use the same no-follow file reader as previews, but never return a prefix
/// for digest verification. The extra byte detects larger files of any format.
pub(crate) async fn remote_snapshot(
    routes: &Dispatcher,
    host: &str,
    path: &str,
) -> Result<Vec<u8>, String> {
    require_alias(routes, host)?;
    checked_path(path)?;
    let response = read_remote(host, "snapshot", path, SNAPSHOT_LIMIT + 1).await?;
    let bytes = remote_payload(&response)?;
    if bytes.len() > SNAPSHOT_LIMIT {
        return Err("单个产物或脚本超过 16 MiB，无法完整核验或归档。".into());
    }
    Ok(bytes.to_vec())
}

fn preview_local(path: &Path) -> Result<FilePreview, String> {
    let directory = path.parent().ok_or("请选择要预览的文件。")?;
    #[cfg(windows)]
    let _held = hold_directories(directory)?;
    #[cfg(not(windows))]
    hold_directories(directory)?;
    let initial =
        fs::symlink_metadata(path).map_err(|error| format!("无法检查本机文件：{error}"))?;
    if entry_kind(&initial) != EntryKind::File {
        return Err("请选择可预览的普通文件。".into());
    }
    let file = crate::projects::extensions::open_regular(path, &initial, "本机文件")?;
    let bytes = read_preview(file).map_err(|error| format!("无法读取本机文件：{error}"))?;
    Ok(preview_bytes(&bytes))
}

fn require_alias(routes: &Dispatcher, host: &str) -> Result<(), String> {
    ssh::validate_host(host)?;
    if !routes.helpers().contains_key(host) {
        return Err("此服务器尚未在服务器列表接入，请刷新后重试。".into());
    }
    Ok(())
}

async fn read_remote(
    host: &str,
    action: &str,
    path: &str,
    limit: usize,
) -> Result<Vec<u8>, String> {
    let (action, text_limit, image_limit) = if action == "snapshot" {
        ("preview", SNAPSHOT_LIMIT, SNAPSHOT_LIMIT)
    } else {
        (action, TEXT_LIMIT, IMAGE_LIMIT)
    };
    let command = format!(
        "python3 -B -c {} {} {} {ENTRY_LIMIT} {text_limit} {image_limit}",
        ssh::quote_shell_arg(REMOTE_SCRIPT),
        ssh::quote_shell_arg(action),
        ssh::quote_shell_arg(path),
    );
    ssh::read_ssh(host, &command, limit + REMOTE_HEADER.len()).await
}

fn remote_payload(bytes: &[u8]) -> Result<&[u8], String> {
    bytes
        .strip_prefix(REMOTE_HEADER)
        .ok_or_else(|| "服务器返回的文件数据格式无效。".into())
}

#[tauri::command]
pub(crate) async fn workspace_list_files(
    host: Option<String>,
    path: Option<String>,
    project_path: Option<String>,
    projects: State<'_, ProjectStore>,
    routes: State<'_, Dispatcher>,
) -> Result<FileListing, String> {
    let Some(host) = host else {
        let (path, root) =
            authorized_local(&projects, project_path.as_deref(), path.as_deref()).await?;
        return tokio::task::spawn_blocking(move || {
            let mut listing = list_local(&path)?;
            if path == root {
                listing.parent = None;
            }
            Ok(listing)
        })
        .await
        .map_err(|error| format!("无法读取本机目录：{error}"))?;
    };
    require_alias(&routes, &host)?;
    let path = path
        .as_deref()
        .map(checked_path)
        .transpose()?
        .unwrap_or_default();
    let bytes = read_remote(&host, "list", path, REMOTE_LIST_LIMIT).await?;
    let result: RemoteListing = serde_json::from_slice(remote_payload(&bytes)?)
        .map_err(|_| "服务器返回的目录数据格式无效。")?;
    let entries = result
        .entries
        .into_iter()
        .map(|details| FileEntry {
            path: format!("{}/{}", result.path.trim_end_matches('/'), details.name),
            details,
        })
        .collect();
    Ok(FileListing {
        path: result.path,
        parent: result.parent,
        entries,
        truncated: result.truncated,
    }
    .sort())
}

#[tauri::command]
pub(crate) async fn workspace_preview_file(
    host: Option<String>,
    path: String,
    project_path: Option<String>,
    projects: State<'_, ProjectStore>,
    routes: State<'_, Dispatcher>,
) -> Result<FilePreview, String> {
    checked_path(&path)?;
    let Some(host) = host else {
        let (path, _) = authorized_local(&projects, project_path.as_deref(), Some(&path)).await?;
        return tokio::task::spawn_blocking(move || preview_local(&path))
            .await
            .map_err(|error| format!("无法读取本机文件：{error}"))?;
    };
    require_alias(&routes, &host)?;
    let bytes = read_remote(&host, "preview", &path, IMAGE_LIMIT + 1).await?;
    Ok(preview_bytes(remote_payload(&bytes)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_snapshot_checks_original_bytes_and_never_returns_partial_or_binary_text() {
        use sha2::{Digest, Sha256};

        let bytes = b"\xef\xbb\xbfprint(17)\r\n";
        let digest = "783f9c0dec3b3c2ee9887f788658a8c6161837d079e1852b1f990c5196fe54e5";
        assert_eq!(verified_text(bytes, digest).unwrap(), "print(17)\r\n");
        assert!(verified_text(b"print(17)\r\n", digest).is_err());
        assert!(verified_text(b"\xef\xbb\xbfprint(17)\n", digest).is_err());
        let large = vec![b'x'; TEXT_LIMIT + 1];
        for invalid in [&large[..], b"\xff", b"abc\0def", b"GIF89a"] {
            let hash = format!("{:x}", Sha256::digest(invalid));
            assert!(verified_text(invalid, &hash).is_err());
        }
    }

    #[tokio::test]
    async fn local_access_requires_registration_or_a_picked_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let projects = ProjectStore::new(tmp.path().join("settings"));
        let project = projects.test_project(tmp.path(), "lab");
        let file = Path::new(&project).join("notes.txt");
        let allowed = authorized_local(&projects, Some(&project), file.to_str())
            .await
            .unwrap();
        assert_eq!(allowed, (file, PathBuf::from(&project)));

        let sibling = projects.test_project(tmp.path(), "lab-old");
        assert!(authorized_local(&projects, Some(&project), Some(&sibling))
            .await
            .is_err());
        let traversal = Path::new(&project).join("..").join("lab-old");
        assert!(
            authorized_local(&projects, Some(&project), traversal.to_str())
                .await
                .is_err()
        );
        let unknown = tmp.path().join("unregistered");
        fs::create_dir(&unknown).unwrap();
        assert!(
            authorized_local(&projects, unknown.to_str(), unknown.to_str())
                .await
                .is_err()
        );
        assert!(authorized_local(&projects, None, unknown.to_str())
            .await
            .is_err());
        #[cfg(windows)]
        {
            remember_picked_folder(unknown.to_str().unwrap()).unwrap();
            let child = unknown.join("notes.txt");
            assert_eq!(
                authorized_local(&projects, None, child.to_str())
                    .await
                    .unwrap(),
                (child, unknown)
            );
            *PICKED_FOLDER.lock().unwrap() = None;
        }
    }

    #[test]
    fn local_lists_literal_names_and_bounds_large_directories() {
        let scratch = tempfile::tempdir().unwrap();
        let directory = if cfg!(windows) {
            scratch.path().to_path_buf()
        } else {
            scratch.path().canonicalize().unwrap()
        };
        let directory = local_path(directory.to_str().unwrap()).unwrap();
        let child = directory.join("分析 ' 结果");
        fs::create_dir(&child).unwrap();
        let path = directory.join("a's notes.txt");
        fs::write(&path, "中文").unwrap();

        let listing = list_local(&directory).unwrap();
        assert_eq!(listing.path, display_path(&directory).unwrap());
        assert_eq!(
            listing.parent,
            directory.parent().map(display_path).transpose().unwrap()
        );
        assert_eq!(listing.entries[0].details.kind, EntryKind::Directory);
        assert_eq!(listing.entries[0].path, display_path(&child).unwrap());
        assert_eq!(listing.entries[1].details.size, Some(6));
        assert!(listing.entries[1].details.modified.is_some());
        assert_eq!(preview_local(&path).unwrap().content, "中文");
        assert!(preview_local(&child).is_err());

        for index in 0..ENTRY_LIMIT {
            fs::File::create(directory.join(format!("sample-{index}.txt"))).unwrap();
        }
        let listing = list_local(&directory).unwrap();
        assert!(listing.truncated);
        assert_eq!(listing.entries.len(), ENTRY_LIMIT);
    }

    #[test]
    fn previews_stop_at_their_limit_and_never_return_partial_images() {
        let mut input = vec![b'a'; TEXT_LIMIT - 1];
        input.extend_from_slice("中".as_bytes());
        let bytes = read_preview(input.as_slice()).unwrap();
        assert_eq!(bytes.len(), TEXT_LIMIT + 1);
        let preview = preview_bytes(&bytes);
        assert_eq!(preview.kind, PreviewKind::Text);
        assert_eq!(preview.content.len(), TEXT_LIMIT - 1);
        assert!(preview.truncated);
        assert_eq!(preview_bytes(b"a\0b").kind, PreviewKind::Unsupported);
        assert_eq!(preview_bytes(b"<svg></svg>").kind, PreviewKind::Text);

        let image = b"GIF89a";
        let preview = preview_bytes(image);
        assert_eq!(preview.kind, PreviewKind::Image);
        assert_eq!(preview.content, "data:image/gif;base64,R0lGODlh");
        let mut large = image.to_vec();
        large.resize(IMAGE_LIMIT + 2, 0);
        let bytes = read_preview(large.as_slice()).unwrap();
        assert_eq!(bytes.len(), IMAGE_LIMIT + 1);
        let preview = preview_bytes(&bytes);
        assert_eq!(preview.kind, PreviewKind::Unsupported);
        assert!(preview.truncated);
        assert!(preview.content.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn unix_links_and_special_files_are_not_previewed_or_traversed() {
        use std::{ffi::CString, os::unix::ffi::OsStrExt, os::unix::fs::symlink};

        let scratch = tempfile::tempdir().unwrap();
        let directory = scratch.path().canonicalize().unwrap();
        let fifo = directory.join("fifo");
        let name = CString::new(fifo.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        let link = directory.join("link");
        symlink(&directory, &link).unwrap();

        let entries = list_local(&directory).unwrap().entries;
        assert!(entries
            .iter()
            .all(|entry| entry.details.kind == EntryKind::Other));
        assert!(preview_local(&fifo).is_err());
        assert!(preview_local(&link).is_err());
        assert!(list_local(&link).is_err());
    }
}
