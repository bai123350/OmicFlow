use super::{validate, Source, MAX_BYTES};
use std::{fs::File, io::Read, path::Path};

#[cfg(windows)]
pub(crate) fn open_file(path: &Path) -> Result<File, String> {
    let directory = path.parent().ok_or("项目文件位置无效。")?;
    let _held = crate::research::local::hold_local_directories(directory)?;
    let initial = std::fs::symlink_metadata(path).map_err(|_| "项目中没有可读取的指令文件。")?;
    crate::projects::extensions::open_regular(path, &initial, "项目指令文件")
}

#[cfg(unix)]
pub(crate) fn open_file(path: &Path) -> Result<File, String> {
    use std::{
        ffi::CString,
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::ffi::OsStrExt,
        },
        path::Component,
    };
    // Pin each directory by descriptor. A concurrent rename cannot redirect the
    // final read through a replacement symlink, including a link at .wisp.
    let mut current = File::open("/").map_err(|_| "无法访问项目目录。")?;
    let mut names = path.components().peekable();
    if names.next() != Some(Component::RootDir) {
        return Err("项目位置需要是绝对路径。".into());
    }
    while let Some(component) = names.next() {
        let Component::Normal(name) = component else {
            return Err("项目指令文件位置无效。".into());
        };
        let name = CString::new(name.as_bytes()).map_err(|_| "项目文件名无效。")?;
        let mut flags = libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK;
        if names.peek().is_some() {
            flags |= libc::O_DIRECTORY;
        }
        // SAFETY: name is NUL-terminated and current remains open through openat.
        let fd = unsafe { libc::openat(current.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            return Err("项目中没有可读取的普通指令文件。".into());
        }
        // SAFETY: openat returned a new, owned descriptor.
        current = unsafe { File::from_raw_fd(fd) };
    }
    Ok(current)
}

pub(super) fn preview(root: &Path, source: Source) -> Result<String, String> {
    let path = match source {
        Source::Agents => root.join("AGENTS.md"),
        Source::Wisp => root.join(".wisp").join("WISP.md"),
        Source::Settings => return Err("请选择要预览的项目文件。".into()),
    };
    let file = open_file(&path)?;
    let meta = file.metadata().map_err(|_| "无法检查项目指令文件。")?;
    if !meta.is_file() || meta.len() > MAX_BYTES as u64 + 3 {
        return Err("请选择 4 KiB 以内的普通 UTF-8 文本文件。".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES as u64 + 4)
        .read_to_end(&mut bytes)
        .map_err(|_| "读取项目指令文件失败。")?;
    let text = std::str::from_utf8(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes))
        .map_err(|_| "项目指令文件需要使用 UTF-8 编码。")?;
    validate(text)?;
    Ok(text.to_owned())
}
