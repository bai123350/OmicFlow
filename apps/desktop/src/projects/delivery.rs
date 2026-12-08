use super::ProjectStore;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read, Write},
    path::Path,
};

#[derive(Serialize)]
pub(crate) struct ReportFile {
    pub path: String,
    pub sha256: String,
}

impl ProjectStore {
    pub(crate) async fn deliver(
        &self,
        project: String,
        markdown: String,
    ) -> Result<ReportFile, String> {
        self.run(move |store| store.write_delivery(&project, markdown.as_bytes()))
            .await
    }

    pub(crate) async fn verify_delivery(
        &self,
        project: String,
        digest: String,
        size: u64,
    ) -> Result<(), String> {
        self.run(move |store| {
            store.in_report_directory(&project, false, |directory| {
                if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err("报告摘要无效。".into());
                }
                check_existing(&report_path(directory, &digest), &digest, size)
            })
        })
        .await
    }

    fn in_report_directory<T>(
        &self,
        project: &str,
        create: bool,
        work: impl FnOnce(&Path) -> Result<T, String>,
    ) -> Result<T, String> {
        if !self.list()?.iter().any(|entry| entry.path == project) {
            return Err("请从首页打开该研究计划所属的项目，再导出报告。".into());
        }
        let root = Path::new(project);
        #[cfg(windows)]
        let _root_guard = crate::research::local::hold_local_directories(root)?;
        #[cfg(not(windows))]
        super::check_local_directory(root)?;
        let directory = root.join("reports");
        if create {
            match fs::create_dir(&directory) {
                Ok(()) => (),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
                Err(e) => return Err(format!("创建项目报告目录失败：{e}")),
            }
        }
        #[cfg(windows)]
        let _report_guard = crate::research::local::hold_local_directories(&directory)?;
        #[cfg(not(windows))]
        super::check_local_directory(&directory)?;
        work(&directory)
    }

    fn write_delivery(&self, project: &str, bytes: &[u8]) -> Result<ReportFile, String> {
        self.in_report_directory(project, true, |directory| {
            let sha256 = format!("{:x}", Sha256::digest(bytes));
            let path = report_path(directory, &sha256);
            let error = |e: io::Error| format!("写入项目研究报告失败：{e}");
            let mut file = tempfile::Builder::new()
                .prefix(".omicflow-")
                .tempfile_in(directory)
                .map_err(error)?;
            file.write_all(bytes).map_err(error)?;
            file.as_file().sync_all().map_err(error)?;
            // Close the write handle before publishing. A parallel export can verify
            // the destination as soon as the no-clobber rename makes it visible.
            match file.into_temp_path().persist_noclobber(&path) {
                Ok(_) => (),
                Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => {
                    check_existing(&path, &sha256, bytes.len() as u64)?
                }
                Err(e) => return Err(error(e.error)),
            }
            Ok(ReportFile {
                path: path.to_string_lossy().into_owned(),
                sha256,
            })
        })
    }
}

pub(super) fn report_path(directory: &Path, digest: &str) -> std::path::PathBuf {
    directory.join(format!("科研报告-{digest}.md"))
}

fn check_existing(path: &Path, digest: &str, size: u64) -> Result<(), String> {
    let conflict = "同名报告的内容或文件类型已改变，请移开该文件后重新导出。";
    let describe = |e: io::Error| format!("核对已有报告失败：{e}");
    let before = fs::symlink_metadata(path).map_err(describe)?;
    if !crate::research::local::plain_file(&before) || before.len() != size {
        return Err(conflict.into());
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
        };
        options
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .share_mode(FILE_SHARE_READ);
    }
    let file = options.open(path).map_err(describe)?;
    let opened = file.metadata().map_err(describe)?;
    if !crate::research::local::plain_file(&opened) || opened.len() != size {
        return Err(conflict.into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (before.dev(), before.ino()) != (opened.dev(), opened.ino()) {
            return Err(conflict.into());
        }
    }
    let mut hasher = Sha256::new();
    let read = io::copy(&mut file.take(size.saturating_add(1)), &mut hasher).map_err(describe)?;
    if read != size || format!("{:x}", hasher.finalize()) != digest {
        return Err(conflict.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn exports_are_atomic_and_repeatable_and_never_replace_edited_results() {
        let tmp = tempfile::tempdir().unwrap();
        let projects = ProjectStore::new(tmp.path().join("app"));
        let path = projects
            .register(tmp.path().to_str().unwrap(), Some("研究"))
            .unwrap()
            .path;
        let bytes = "# 实验结果\n";
        let (a, b) = tokio::join!(
            projects.deliver(path.clone(), bytes.into()),
            projects.deliver(path.clone(), bytes.into())
        );
        let (a, b) = (a.unwrap(), b.unwrap());
        assert_eq!(a.path, b.path);
        assert_eq!(
            a.sha256,
            format!("{:x}", Sha256::digest(fs::read(&a.path).unwrap()))
        );
        fs::write(&a.path, "人工修改").unwrap();
        assert!(projects.deliver(path.clone(), bytes.into()).await.is_err());
        assert_eq!(fs::read_to_string(&a.path).unwrap(), "人工修改");
        let updated = projects.deliver(path, "新的回执".into()).await.unwrap();
        assert_ne!(updated.path, a.path);
        assert!(projects
            .deliver(tmp.path().to_string_lossy().into_owned(), bytes.into())
            .await
            .is_err());
    }
}
