mod manuscript;
mod matrix;
mod screening;

use super::{
    evidence_package::{package_digest, package_name, validate_package_link, FrozenReport},
    ProjectStore,
};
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
    pub evidence_path: Option<String>,
}

impl ProjectStore {
    pub(crate) async fn deliver_transfer(
        &self,
        project: String,
        content: String,
        attachment: bool,
    ) -> Result<String, String> {
        self.run(move |store| {
            store.in_report_directory(&project, true, |directory| {
                let bytes = content.as_bytes();
                let digest = format!("{:x}", Sha256::digest(bytes));
                // Never use a package-supplied name or extension as a path.
                let name = if attachment {
                    format!("OmicFlow-note-{digest}.txt")
                } else {
                    format!("OmicFlow-project-{digest}.json")
                };
                let path = directory.join(name);
                publish(directory, &path, bytes, &digest)?;
                Ok(path.to_string_lossy().into_owned())
            })
        })
        .await
    }

    #[cfg(test)]
    pub(crate) async fn deliver(
        &self,
        project: String,
        markdown: String,
    ) -> Result<ReportFile, String> {
        self.deliver_frozen(
            project,
            FrozenReport {
                markdown,
                package: None,
            },
        )
        .await
    }

    pub(crate) async fn deliver_frozen(
        &self,
        project: String,
        report: FrozenReport,
    ) -> Result<ReportFile, String> {
        self.deliver_with_outputs(project, report, vec![]).await
    }

    pub(crate) async fn deliver_with_outputs(
        &self,
        project: String,
        report: FrozenReport,
        outputs: Vec<crate::notebook::publication::Snapshot>,
    ) -> Result<ReportFile, String> {
        self.run(move |store| {
            store.in_report_directory(&project, true, |directory| {
                for snapshot in outputs {
                    let (data, ext) = snapshot.file()?;
                    let digest = format!("{:x}", Sha256::digest(&data));
                    let name = format!("OmicFlow-output-{digest}.{ext}");
                    if !report.markdown.contains(&format!("]({name})")) {
                        return Err("静态输出与稿件链接不一致。".into());
                    }
                    publish(directory, &directory.join(name), &data, &digest)?;
                }
                // Publish evidence first so that a published Markdown link always has a target.
                // Both files are content-addressed and a retry can safely finish either step.
                let evidence_path = if let Some(html) = &report.package {
                    let digest = validate_package_link(&report.markdown, html)?;
                    let name = package_name(&digest);
                    let path = directory.join(name);
                    publish(directory, &path, html.as_bytes(), &digest)?;
                    Some(path.to_string_lossy().into_owned())
                } else {
                    None
                };
                let bytes = report.markdown.as_bytes();
                let sha256 = format!("{:x}", Sha256::digest(bytes));
                let path = report_path(directory, &sha256);
                publish(directory, &path, bytes, &sha256)?;
                Ok(ReportFile {
                    path: path.to_string_lossy().into_owned(),
                    sha256,
                    evidence_path,
                })
            })
        })
        .await
    }

    pub(crate) async fn verify_package(
        &self,
        project: String,
        html: String,
    ) -> Result<String, String> {
        self.run(move |store| {
            store.in_report_directory(&project, false, |directory| {
                let digest = package_digest(&html);
                let path = directory.join(package_name(&digest));
                check_existing(&path, &digest, html.len() as u64)?;
                Ok(path.to_string_lossy().into_owned())
            })
        })
        .await
    }

    pub(crate) async fn verify_delivery(
        &self,
        project: String,
        digest: String,
        size: u64,
    ) -> Result<(), String> {
        self.verified_delivery_path(project, digest, size)
            .await
            .map(|_| ())
    }

    pub(crate) async fn verified_delivery_path(
        &self,
        project: String,
        digest: String,
        size: u64,
    ) -> Result<String, String> {
        self.run(move |store| {
            store.in_report_directory(&project, false, |directory| {
                if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err("报告摘要无效。".into());
                }
                let path = report_path(directory, &digest);
                check_existing(&path, &digest, size)?;
                Ok(path.to_string_lossy().into_owned())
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
}

fn publish(directory: &Path, path: &Path, bytes: &[u8], digest: &str) -> Result<(), String> {
    let error = |e: io::Error| format!("写入项目研究报告失败：{e}");
    let mut file = tempfile::Builder::new()
        .prefix(".omicflow-")
        .tempfile_in(directory)
        .map_err(error)?;
    file.write_all(bytes).map_err(error)?;
    file.as_file().sync_all().map_err(error)?;
    // Close the write handle before publishing. A parallel export can verify
    // the destination as soon as the no-clobber rename makes it visible.
    match file.into_temp_path().persist_noclobber(path) {
        Ok(_) => (),
        Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => {
            check_existing(path, digest, bytes.len() as u64)?
        }
        Err(e) => return Err(error(e.error)),
    }
    Ok(())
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
    let file = super::extensions::open_regular_with(&before, "既有报告", |options| {
        // A competing Windows no-clobber rename can make the destination
        // visible just before releasing its delete handle. Keep the read-only
        // sharing flags and verify the bytes once the rename has finished.
        #[cfg(windows)]
        for delay in [5, 10, 20, 40, 80] {
            match options.open(path) {
                Err(e)
                    if e.raw_os_error()
                        == Some(windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION as i32) =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(delay));
                }
                result => return result,
            }
        }
        options.open(path)
    })?;
    let opened = file.metadata().map_err(describe)?;
    if !crate::research::local::plain_file(&opened) || opened.len() != size {
        return Err(conflict.into());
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
    use crate::projects::evidence_package::{EvidenceSection, FileFingerprint};

    #[tokio::test]
    async fn transfer_files_have_fixed_extensions_and_never_replace_edits() {
        let tmp = tempfile::tempdir().unwrap();
        let store = ProjectStore::new(tmp.path().join("app"));
        let project = store.test_project(tmp.path(), "项目移交");
        let save = |attachment| store.deliver_transfer(project.clone(), "notes".into(), attachment);
        let file = save(false).await.unwrap();
        assert_eq!(
            Path::new(&file).parent().unwrap(),
            Path::new(&project).join("reports")
        );
        assert!(file.ends_with(".json") && save(true).await.unwrap().ends_with(".txt"));
        assert_eq!(save(false).await.unwrap(), file);
        fs::write(&file, "edited").unwrap();
        assert!(save(false).await.is_err());
        assert_eq!(fs::read_to_string(file).unwrap(), "edited");
    }

    #[cfg(windows)]
    #[test]
    fn verification_waits_for_a_concurrent_publication_handle() {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("result.html");
        fs::write(&path, b"saved result").unwrap();
        let writer = fs::OpenOptions::new()
            .write(true)
            .share_mode(FILE_SHARE_READ)
            .open(&path)
            .unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(20));
            drop(writer);
        });
        check_existing(&path, &package_digest("saved result"), 12).unwrap();
        release.join().unwrap();
    }

    #[tokio::test]
    async fn old_evidence_keeps_its_observation_after_the_result_is_replaced() {
        let tmp = tempfile::tempdir().unwrap();
        let projects = ProjectStore::new(tmp.path().join("app"));
        let project = projects.test_project(tmp.path(), "两个版本");
        let result = Path::new(&project).join("metrics.csv");
        let capture = || {
            let text = fs::read_to_string(&result).unwrap();
            let digest = format!("{:x}", Sha256::digest(text.as_bytes()));
            FrozenReport::new(
                "# 同一项实验".into(),
                vec![EvidenceSection {
                    title: "原始回执 <node>".into(),
                    text,
                }],
                vec![FileFingerprint {
                    label: "node /run/metrics.csv".into(),
                    sha256: digest,
                }],
            )
        };
        fs::write(&result, "accuracy\n0.81\n").unwrap();
        let baseline = capture();
        let first = projects
            .deliver_frozen(project.clone(), baseline.clone())
            .await
            .unwrap();
        let first_path = first.evidence_path.unwrap();
        let html = fs::read_to_string(&first_path).unwrap();
        assert!(html.contains("0.81") && html.contains("原始回执 &lt;node&gt;"));
        let report = fs::read_to_string(&first.path).unwrap();
        assert!(report.contains(
            Path::new(&first_path)
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
        ));
        fs::write(&result, "accuracy\n0.93\n").unwrap();
        let second = projects
            .deliver_frozen(project.clone(), capture())
            .await
            .unwrap();
        assert_ne!(first.path, second.path);
        assert_ne!(Some(&first_path), second.evidence_path.as_ref());
        assert_eq!(
            projects
                .verify_package(project.clone(), html.clone())
                .await
                .unwrap(),
            first_path
        );
        assert_eq!(fs::read_to_string(&first_path).unwrap(), html);
        fs::write(&first_path, "人工修改").unwrap();
        assert!(projects
            .deliver_frozen(project.clone(), baseline)
            .await
            .is_err());
        assert!(projects.verify_package(project, html).await.is_err());
        assert_eq!(fs::read_to_string(first_path).unwrap(), "人工修改");
    }

    #[tokio::test]
    async fn manuscript_outputs_are_portable_repeatable_and_never_overwrite_edits() {
        use crate::notebook::publication::Snapshot;
        let tmp = tempfile::tempdir().unwrap();
        let projects = ProjectStore::new(tmp.path().join("app"));
        let project = projects
            .register(tmp.path().to_str().unwrap(), Some("Research"))
            .unwrap()
            .path;
        let content = "sample\tscore\nA\t42";
        let digest = format!("{:x}", Sha256::digest(content.as_bytes()));
        let output = || {
            serde_json::from_value::<Snapshot>(serde_json::json!({
            "selection":{"session":1,"revision":2,"cell_id":"59764af0-3cc2-4411-8863-39a934391922",
                "count":3,"language":"r","part":"text","sha256":digest},"content":content}))
            .unwrap()
        };
        let deliver = || {
            projects.deliver_with_outputs(
                project.clone(),
                FrozenReport {
                    markdown: output().markdown(),
                    package: None,
                },
                vec![output()],
            )
        };
        let first = deliver().await.unwrap();
        assert_eq!(first.path, deliver().await.unwrap().path);
        let name = format!("OmicFlow-output-{digest}.txt");
        let dir = Path::new(&first.path).parent().unwrap();
        let moved = tmp.path().join("moved");
        fs::create_dir(&moved).unwrap();
        fs::copy(&first.path, moved.join("report.md")).unwrap();
        fs::copy(dir.join(&name), moved.join(&name)).unwrap();
        assert!(fs::read_to_string(moved.join("report.md"))
            .unwrap()
            .contains(&format!("]({name})")));
        assert_eq!(fs::read_to_string(moved.join(&name)).unwrap(), content);
        fs::write(dir.join(&name), "edited").unwrap();
        assert!(deliver().await.is_err());
        assert_eq!(fs::read_to_string(dir.join(&name)).unwrap(), "edited");
    }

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
