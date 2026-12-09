use super::{LocalDirectory, ProjectStore};
use serde::Serialize;
use std::{
    fs,
    io::{self, ErrorKind},
    path::{Path, PathBuf},
};

#[derive(Default, Debug, Serialize)]
pub(crate) struct Selection {
    files: Vec<SelectedFile>,
    failures: Vec<FailedFile>,
}

#[derive(Debug, Serialize)]
struct SelectedFile {
    name: String,
    path: String,
}

#[derive(Debug, Serialize)]
struct FailedFile {
    name: String,
    error: String,
}

impl ProjectStore {
    pub(super) fn prepare_file_project(&self, project: &str) -> Result<LocalDirectory, String> {
        self.verify_file_project(project)?;
        let directory = LocalDirectory::open(project)?;
        if directory.path != project {
            return Err("项目目录的位置已改变，请重新打开项目。".into());
        }
        Ok(directory)
    }

    pub(super) fn verify_file_project(&self, project: &str) -> Result<(), String> {
        if !self.list()?.iter().any(|entry| entry.path == project) {
            return Err("请先打开要接收文件的项目。".into());
        }
        Ok(())
    }
}

pub(super) fn adopt_files(project: &LocalDirectory, paths: Vec<String>) -> Selection {
    let root = Path::new(&project.path);
    let mut result = Selection::default();
    for path in paths {
        let path = Path::new(&path);
        match adopt_file(root, path) {
            Ok(file) => result.files.push(file),
            Err(error) => result.failures.push(FailedFile {
                name: path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("文件")
                    .to_owned(),
                error,
            }),
        }
    }
    result
}

fn adopt_file(root: &Path, path: &Path) -> Result<SelectedFile, String> {
    #[cfg(windows)]
    if !path
        .to_str()
        .is_some_and(kagent_core::agent::research::valid_local_research_path)
    {
        return Err("请选择本地磁盘上的普通文件。".into());
    }
    let parent = path
        .parent()
        .and_then(Path::to_str)
        .ok_or("无法识别文件所在目录。")?;
    let _source_directory = LocalDirectory::open(parent)?;
    let initial = fs::symlink_metadata(path).map_err(|e| format!("无法检查所选文件：{e}"))?;
    let mut source = super::extensions::open_regular(path, &initial, "所选文件")?;
    let canonical = fs::canonicalize(path).map_err(|e| format!("无法确定所选文件路径：{e}"))?;
    let normal = canonical
        .to_str()
        .ok_or("文件路径需要是有效的 Unicode 文本。")?;
    #[cfg(windows)]
    let normal = normal.strip_prefix(r"\\?\").unwrap_or(normal);
    let original = Path::new(normal);
    let name = original
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| kagent_core::agent::research::valid_folder_name(name))
        .ok_or("所选文件的名称无效。")?;
    let adopted = if original.starts_with(root) {
        original.to_owned()
    } else {
        copy_into_uploads(root, name, &mut source)?
    };
    Ok(SelectedFile {
        name: adopted
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or("无法显示文件名称。")?
            .into(),
        path: adopted.to_str().ok_or("无法显示文件路径。")?.into(),
    })
}

fn copy_into_uploads(root: &Path, name: &str, source: &mut fs::File) -> Result<PathBuf, String> {
    let directory = root.join("uploads");
    match fs::create_dir(&directory) {
        Ok(()) => (),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => (),
        Err(error) => return Err(format!("无法创建项目 uploads 目录：{error}")),
    }
    let held = LocalDirectory::open(directory.to_str().ok_or("项目上传目录路径无效。")?)?;
    let directory = Path::new(&held.path);
    if !directory.starts_with(root) {
        return Err("项目 uploads 目录已移动，请重新打开项目。".into());
    }
    let describe = |error| format!("无法复制文件到项目 uploads 目录：{error}");
    let mut pending = tempfile::Builder::new()
        .prefix(".omicflow-")
        .tempfile_in(directory)
        .map_err(describe)?;
    io::copy(source, pending.as_file_mut()).map_err(describe)?;
    pending.as_file().sync_all().map_err(describe)?;
    let mut staged = pending.into_temp_path();
    let mut number = 1_u32;
    loop {
        let destination = if number == 1 {
            directory.join(name)
        } else {
            directory.join(collision_name(name, number))
        };
        match staged.persist_noclobber(&destination) {
            Ok(()) => return Ok(destination),
            Err(error)
                if error.error.kind() == ErrorKind::AlreadyExists
                    || fs::symlink_metadata(&destination).is_ok() =>
            {
                staged = error.path;
                number = number
                    .checked_add(1)
                    .ok_or("同名文件过多，无法选择新文件名。")?;
            }
            Err(error) => return Err(describe(error.error)),
        }
    }
}

fn collision_name(name: &str, number: u32) -> String {
    let stem = Path::new(name)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or(name);
    let extension = name.strip_prefix(stem).unwrap_or_default();
    let suffix = format!(" ({number})");
    // Keep a collision name within the 255-unit Win32 component limit even
    // when the selected filename already occupied that whole component.
    let extension = utf16_prefix(extension, 255 - suffix.len()).trim_end_matches(['.', ' ']);
    let stem = utf16_prefix(stem, 255 - suffix.len() - extension.encode_utf16().count());
    format!("{stem}{suffix}{extension}")
}

fn utf16_prefix(text: &str, length: usize) -> &str {
    let mut remaining = length;
    for (index, c) in text.char_indices() {
        let Some(left) = remaining.checked_sub(c.len_utf16()) else {
            return &text[..index];
        };
        remaining = left;
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::Path};

    #[test]
    fn composer_files_keep_project_references_and_import_collisions_without_overwrites() {
        let temp = tempfile::tempdir().unwrap();
        let projects = ProjectStore::new(temp.path().join("application"));
        let project_path = projects.test_project(temp.path(), "项目");
        let project = projects.prepare_file_project(&project_path).unwrap();
        let root = Path::new(&project.path);
        let existing = root.join("已有资料.csv");
        fs::write(&existing, "original project file").unwrap();
        let empty = adopt_files(&project, Vec::new());
        assert!(empty.files.is_empty() && empty.failures.is_empty());
        let inside = adopt_files(&project, vec![existing.to_str().unwrap().into()]);
        assert!(inside.failures.is_empty());
        assert_eq!(Path::new(&inside.files[0].path), existing);
        let uploads = root.join("uploads");
        assert!(!uploads.exists());

        fs::create_dir(&uploads).unwrap();
        let first_path = uploads.join("data.csv");
        fs::write(&first_path, "existing imported file").unwrap();
        let external = temp.path().join("data.csv");
        fs::write(&external, "outside project").unwrap();
        let second_dir = temp.path().join("another input folder");
        fs::create_dir(&second_dir).unwrap();
        let second_in = second_dir.join("data.csv");
        fs::write(&second_in, "second source file").unwrap();
        let selected = adopt_files(
            &project,
            vec![
                external.to_str().unwrap().into(),
                second_in.to_str().unwrap().into(),
            ],
        );
        assert!(selected.failures.is_empty(), "{:?}", selected.failures);
        assert_eq!(selected.files.len(), 2);
        assert_ne!(selected.files[0].path, selected.files[1].path);
        for (file, expected) in selected
            .files
            .iter()
            .zip(["outside project", "second source file"])
        {
            let file_path = Path::new(&file.path);
            assert_eq!(file_path.parent(), Some(uploads.as_path()));
            assert_eq!(
                file_path.file_name().and_then(|name| name.to_str()),
                Some(file.name.as_str())
            );
            assert_eq!(fs::read_to_string(file_path).unwrap(), expected);
        }
        assert_eq!(
            fs::read_to_string(&first_path).unwrap(),
            "existing imported file"
        );
        assert_eq!(fs::read_to_string(&external).unwrap(), "outside project");
        assert_eq!(fs::read_dir(&uploads).unwrap().count(), 3);
    }

    #[test]
    fn composer_files_report_partial_failure_and_reject_unregistered_projects() {
        let temp = tempfile::tempdir().unwrap();
        let projects = ProjectStore::new(temp.path().join("application"));
        assert!(projects
            .prepare_file_project(temp.path().to_str().unwrap())
            .is_err());
        let project_path = projects.test_project(temp.path(), "Project");
        let project = projects.prepare_file_project(&project_path).unwrap();
        let root = Path::new(&project.path);
        let uploads = root.join("uploads");
        fs::write(&uploads, "existing non-directory").unwrap();
        let inside = root.join("existing.csv");
        fs::write(&inside, "inside").unwrap();
        let outside = temp.path().join("external.csv");
        fs::write(&outside, "outside").unwrap();
        let selected = adopt_files(
            &project,
            vec![
                outside.to_str().unwrap().into(),
                inside.to_str().unwrap().into(),
            ],
        );
        assert_eq!(selected.files.len(), 1);
        assert_eq!(Path::new(&selected.files[0].path), inside);
        assert_eq!(selected.failures.len(), 1);
        assert_eq!(selected.failures[0].name, "external.csv");
        assert_eq!(
            fs::read_to_string(uploads).unwrap(),
            "existing non-directory"
        );
    }
}
