use super::preferences::LiteratureSettings;
use crate::servers::local_console::{trace, Scope, Source};
use crate::storage::chat::ChatStore;
use kagent_core::{
    agent::research::{parse, LocalResearch},
    agent::research_loop::{DatabaseSearch, Page, SearchKind},
    chat::ChatTurn,
};
use std::{collections::BTreeMap, fs, path::Path};
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::{
    GetDriveTypeW, FILE_ATTRIBUTE_DEVICE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_READ,
};

const ENTRY_LIMIT: usize = 512;
const DISPLAY_LIMIT: usize = 20;
const BOUNDARY: &str = r#"输入「检索文献：图神经网络」可以按关键词查询 Crossref 书目。输入「在本机的 "C:\papers" 整理文献目录」可以盘点已有文件。计算任务需要分配给远端服务器。"#;
const SEARCH_USAGE: &str = "请输入一行题名或关键词，例如「检索文献：graph neural networks」，最多 256 个字符。请移除路径、网址或凭据，并单独发送其他任务。";

pub(crate) fn plain_file(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DEVICE) != 0
        {
            return false;
        }
    }
    metadata.is_file()
}

#[cfg(windows)]
pub(crate) fn hold_local_directories(path: &Path) -> Result<Vec<fs::File>, String> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::path::{Component, Prefix};
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return Err("需要带盘符的本机绝对路径。".into());
    };
    let Prefix::Disk(drive) = prefix.kind() else {
        return Err("本机资料需要位于本地磁盘。".into());
    };
    let root = [u16::from(drive), b':' as u16, b'\\' as u16, 0];
    // SAFETY: a null-terminated drive root, borrowed only during GetDriveTypeW.
    let kind = unsafe { GetDriveTypeW(root.as_ptr()) };
    // Removable, fixed, optical and RAM disks are local.
    if !matches!(kind, 2 | 3 | 5 | 6) {
        return Err("请选择可访问的本地磁盘。".into());
    }
    let mut ancestors: Vec<_> = path.ancestors().filter(|p| p.has_root()).collect();
    ancestors.reverse();
    let mut handles = Vec::new();
    for dir in ancestors {
        // Hold each ancestor without write/delete sharing so it cannot be
        // replaced with a junction between validation and enumeration.
        let handle = fs::OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .open(dir)
            .map_err(|e| format!("无法访问本机目录：{e}"))?;
        let metadata = handle
            .metadata()
            .map_err(|e| format!("无法检查本机目录：{e}"))?;
        if !metadata.is_dir()
            || metadata.file_attributes() & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DEVICE)
                != 0
        {
            return Err("请选择普通目录，路径不能经过链接或重解析点。".into());
        }
        handles.push(handle);
    }
    Ok(handles)
}

fn catalog(directory: &Path) -> Result<String, String> {
    #[cfg(windows)]
    let _held = hold_local_directories(directory)?;
    #[cfg(not(windows))]
    for dir in directory.ancestors().filter(|p| !p.as_os_str().is_empty()) {
        if !fs::symlink_metadata(dir)
            .map_err(|e| format!("无法访问本机目录：{e}"))?
            .is_dir()
        {
            return Err("请选择普通目录，路径不能经过链接。".into());
        }
    }
    let items = fs::read_dir(directory).map_err(|e| format!("无法打开本机目录：{e}"))?;
    let mut checked = 0;
    let mut truncated = false;
    let mut inaccessible = 0;
    let mut counts = BTreeMap::new();
    let mut filenames = Vec::new();
    for entry in items {
        if checked == ENTRY_LIMIT {
            truncated = true;
            break;
        }
        checked += 1;
        let Ok(entry) = entry else {
            inaccessible += 1;
            continue;
        };
        let file = entry.file_name();
        let path = Path::new(&file);
        let Some(extension) = path
            .extension()
            .and_then(|v| v.to_str())
            .map(str::to_ascii_lowercase)
        else {
            continue;
        };
        if !matches!(extension.as_str(), "pdf" | "bib" | "ris" | "enw" | "nbib") {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            inaccessible += 1;
            continue;
        };
        if plain_file(&metadata) {
            let Some(name) = file.to_str() else {
                inaccessible += 1;
                continue;
            };
            *counts.entry(extension).or_insert(0usize) += 1;
            filenames.push(name.to_owned());
        }
    }
    filenames.sort();
    let mut lines = vec![
        format!("本机文献资料目录　{}", directory.display()),
        format!(
            "已检查 {checked} 个直接子项，识别 {} 份资料。",
            filenames.len()
        ),
    ];
    if !counts.is_empty() {
        lines.push(
            counts
                .into_iter()
                .map(|(ext, count)| format!(".{ext} × {count}"))
                .collect::<Vec<_>>()
                .join("、"),
        );
        lines.push(format!(
            "相对于上述目录的文件名（显示 {} 份）",
            filenames.len().min(DISPLAY_LIMIT)
        ));
        for name in filenames.iter().take(DISPLAY_LIMIT) {
            lines.push(format!("  {name:?}"));
        }
    }
    if truncated {
        lines.push(format!(
            "已达到 {ENTRY_LIMIT} 项枚举上限，其余子项尚未统计。"
        ));
    }
    if inaccessible > 0 {
        lines.push(format!("{inaccessible} 个子项无法读取元数据或名称。"));
    }
    lines.push("来源为本机目录条目，仅记录文件名与类型；未读取论文正文或核对引用。".into());
    Ok(lines.join("\n"))
}

pub async fn handle(
    question: &str,
    store: &ChatStore,
    scope: Scope<'_>,
    request_id: Option<&str>,
) -> Result<Option<ChatTurn>, String> {
    handle_with(
        question,
        store,
        scope,
        request_id,
        |query, settings| async move { super::crossref::search_page(&query, &settings, 0).await },
    )
    .await
}

async fn handle_with<F: std::future::Future<Output = Result<Page, String>>>(
    question: &str,
    store: &ChatStore,
    scope: Scope<'_>,
    request_id: Option<&str>,
    search: impl FnOnce(String, LiteratureSettings) -> F,
) -> Result<Option<ChatTurn>, String> {
    let Some(action) = parse(question) else {
        return Ok(None);
    };
    let (revision, mut conversation) = store.load().await?;
    let turn = match action {
        LocalResearch::LiteratureReview(_) => return Ok(None),
        LocalResearch::InvalidSearch => return Err(SEARCH_USAGE.into()),
        LocalResearch::LiteratureSearch(query) => {
            if crate::models::contains_provider_key(&query) {
                return Err(SEARCH_USAGE.into());
            }
            let generated;
            let id = match request_id {
                Some(id) => id,
                None => {
                    generated = uuid::Uuid::new_v4().to_string();
                    &generated
                }
            };
            let _running = store.start_review(id)?;
            let binding = serde_json::json!(["crossref", scope.project]).to_string();
            if let Some(prior) = conversation.cached_review(id, &binding, question)? {
                return Ok(Some(prior));
            }
            let settings = LiteratureSettings::load(store).await?;
            let operation =
                scope.start(Source::Research, &format!("Crossref · 检索书目「{query}」"))?;
            let mut receipt = DatabaseSearch::planned("crossref", "Crossref", SearchKind::Topic);
            receipt.begin_batch(1, &query, Some(settings.description()));
            let page = match trace::topic_query(&mut receipt, search(query, settings.clone())).await
            {
                Ok(page) => page,
                Err(error) => {
                    operation.finish(Err(&error));
                    return Err(error);
                }
            };
            let answer = super::crossref::format_search(&page, &settings);
            if page.empty_result {
                operation.no_results(&answer);
            } else {
                operation.finish(Ok(&answer));
            }
            let urls = page.records.into_iter().map(|r| r.doi_url).collect();
            conversation.record_crossref_result(id, binding, question, answer, urls, receipt)
        }
        LocalResearch::ExplainBoundary => conversation.record_research(question, BOUNDARY.into()),
        LocalResearch::Catalog(directory) => {
            let operation =
                scope.start(Source::Research, &format!("文献目录盘点 · {directory}"))?;
            #[cfg(windows)]
            let answer = {
                tauri::async_runtime::spawn_blocking(move || catalog(Path::new(&directory)))
                    .await
                    .map_err(|_| "本机资料目录读取中断".to_string())?
            };
            #[cfg(not(windows))]
            let answer = {
                let _ = directory;
                Err("本机资料目录工具需要 Windows 桌面。".to_owned())
            };
            operation.finish(answer.as_deref().map_err(String::as_str));
            conversation.record_research(question, answer.unwrap_or_else(|reason| reason))
        }
    };
    store.save(revision, conversation).await?;
    Ok(Some(turn))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::servers::local_console::LocalConsole;
    use kagent_core::chat::Action;

    fn research_scope(console: &LocalConsole) -> Scope<'_> {
        Scope {
            console,
            project: None,
        }
    }

    #[tokio::test]
    async fn search_can_retry_then_restore_without_sending_or_reusing_other_research() {
        let data = tempfile::tempdir().unwrap();
        let store = ChatStore::new(data.path().into());
        let (revision, mut history) = store.load().await.unwrap();
        history.record_research("整理本机目录", "private-filename.pdf".into());
        store.save(revision, history).await.unwrap();
        let question = "请在本机检索文献：图神经网络";
        let console = LocalConsole::default();
        let failed = handle_with(
            question,
            &store,
            research_scope(&console),
            None,
            |query, settings| async move {
                assert_eq!(query, "图神经网络");
                assert_eq!(settings, LiteratureSettings::default());
                Err("检索超时".into())
            },
        )
        .await;
        assert_eq!(failed.unwrap_err(), "检索超时");
        assert_eq!(store.load().await.unwrap().1.history().len(), 1);
        let latest = LiteratureSettings {
            rows: 12,
            ..Default::default()
        };
        store
            .write_research_setting("literature", latest.clone())
            .await
            .unwrap();
        let result = handle_with(
            question,
            &store,
            research_scope(&console),
            None,
            |query, settings| async move {
                assert_eq!(query, "图神经网络");
                assert_eq!(settings, latest);
                Ok(Page {
                    advanced_by: 1,
                    records: vec![kagent_core::agent::research_loop::Citation {
                        title: "示例引用".into(),
                        doi_url: "https://doi.org/10.1000/abc".into(),
                        details: String::new(),
                    }],
                    has_more: false,
                    empty_result: false,
                })
            },
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(result.action, Action::LiteratureSearch);
        assert_eq!(
            serde_json::to_value(&result.research_tool.as_ref().unwrap().database_searches)
                .unwrap(),
            serde_json::json!([{"database":"crossref","label":"Crossref","kind":"topic","status":"succeeded",
                "batches":[{"page":1,"query":"图神经网络","filters":"全部年份 · 全部文献类型 · 按相关性 · 最多 12 条","status":"succeeded","returned":1}],
                "pages_read":1,"returned":1,"added":1}])
        );
        assert_eq!(
            result.research_tool.as_ref().unwrap().source_providers[0].providers,
            ["crossref"]
        );
        let transcript = serde_json::to_value(console.snapshot(None)).unwrap();
        assert_eq!(transcript[0]["source"], "research");
        assert_eq!(transcript[0]["state"], "failed");
        assert_eq!(transcript[0]["output"], "检索超时");
        assert_eq!(transcript[1]["state"], "succeeded");
        assert_eq!(transcript[1]["output"], result.answer);
        assert_eq!(result.mode, "local");
        let id = result.request_id.as_deref().unwrap();
        assert!(kagent_core::agent::valid_request_id(id));
        let reopened = ChatStore::new(data.path().into());
        let replay = crate::agent::dispatcher::report("任务结果", &reopened)
            .await
            .unwrap();
        assert_eq!(replay.answer, result.answer);
        assert_eq!(replay.action, Action::LiteratureSearch);
        let (_, history) = reopened.load().await.unwrap();
        assert_eq!(history.review_binding(id), Some("[\"crossref\",null]"));
        assert!(replay.request_id.is_none());
        assert_eq!(history.history().len(), 3);
        assert_eq!(history.latest_task().unwrap().user, question);
        let context = history.model_context(&Default::default()).to_string();
        for private in ["图神经网络", "示例引用", "doi.org", "private-filename"] {
            assert!(!context.contains(private));
        }
        assert!(reopened.jobs(false).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn empty_quick_crossref_search_records_a_successful_topic_page() {
        let data = tempfile::tempdir().unwrap();
        let store = ChatStore::new(data.path().into());
        let console = LocalConsole::default();
        let snapshots = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let capture = snapshots.clone();
        let recorder = trace::Recorder::with_database_updates(
            console.clone(),
            None,
            |_| {},
            move |snapshot| {
                capture.lock().unwrap().push(serde_json::json!(snapshot));
            },
        );
        let turn = recorder
            .run(async {
                handle_with(
                    "检索文献：图神经网络",
                    &store,
                    research_scope(&console),
                    None,
                    |_, _| async {
                        Ok(Page {
                            advanced_by: 5,
                            records: vec![],
                            has_more: false,
                            empty_result: true,
                        })
                    },
                )
                .await?
                .ok_or_else(|| "missing local result".to_string())
            })
            .await
            .unwrap();
        let activity = turn.research_tool.unwrap();
        let snapshots = snapshots.lock().unwrap();
        assert_eq!(snapshots.len(), 2);
        assert_eq!(
            snapshots[0]["active_search"],
            serde_json::json!({"database":"crossref","kind":"topic"})
        );
        assert!(snapshots[1]["active_search"].is_null());
        assert_eq!(
            snapshots[1]["database_searches"],
            serde_json::json!(activity.database_searches)
        );
        assert_eq!(
            activity.status,
            kagent_core::agent::research_loop::ResearchToolStatus::NoResults
        );
        assert_eq!(
            serde_json::to_value(activity.database_searches).unwrap(),
            serde_json::json!([{
                "database":"crossref", "label":"Crossref", "kind":"topic", "status":"succeeded",
                "batches":[{"page":1,"query":"图神经网络","filters":"全部年份 · 全部文献类型 · 按相关性 · 最多 5 条","status":"succeeded","returned":0}],
                "pages_read":1, "returned":0, "added":0
            }])
        );
        assert!(!activity.can_continue);
    }

    #[tokio::test]
    async fn late_search_after_chat_clear_does_not_restore_a_deleted_conversation() {
        let data = tempfile::tempdir().unwrap();
        let store = ChatStore::new(data.path().into());
        let console = LocalConsole::default();
        let result = handle_with(
            "检索文献: case/control studies",
            &store,
            research_scope(&console),
            None,
            |_, _| async {
                store.clear().await.unwrap();
                Ok(Page {
                    advanced_by: 0,
                    records: Vec::new(),
                    has_more: false,
                    empty_result: true,
                })
            },
        )
        .await;
        assert!(result.unwrap_err().contains("对话已更新"));
        assert!(store.load().await.unwrap().1.history().is_empty());
    }

    #[test]
    fn lists_only_regular_direct_files_without_reading_contents() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        fs::write(root.join("甲 study.PDF"), "秘密正文 DOI=hidden").unwrap();
        fs::write(root.join("a.ris"), "秘密书目").unwrap();
        fs::write(root.join("skip.pdf.exe"), "").unwrap();
        fs::create_dir(root.join("nested.bib")).unwrap();
        fs::write(root.join("nested.bib").join("hidden.pdf"), "").unwrap();
        let text = catalog(root).unwrap();
        assert!(text.contains("识别 2 份资料"));
        assert!(
            text.contains("甲 study.PDF")
                && text.contains("a.ris")
                && text.contains(&root.display().to_string())
        );
        assert!(!text.contains("skip.pdf") && !text.contains("hidden") && !text.contains("秘密"));
    }

    #[test]
    fn limits_enumeration_and_display_and_reports_partial_totals() {
        let directory = tempfile::tempdir().unwrap();
        for i in 0..ENTRY_LIMIT + 2 {
            fs::write(directory.path().join(format!("paper-{i}.bib")), "").unwrap();
        }
        let output = catalog(directory.path()).unwrap();
        assert!(output.contains(&format!("识别 {ENTRY_LIMIT} 份")));
        assert!(output.contains("尚未统计"));
        assert_eq!(
            output.lines().filter(|s| s.starts_with("  ")).count(),
            DISPLAY_LIMIT
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn direct_receipt_survives_reopen_but_does_not_become_model_history() {
        let data = tempfile::tempdir().unwrap();
        let papers = tempfile::tempdir().unwrap();
        fs::write(papers.path().join("project-source.ris"), "private abstract").unwrap();
        let store = ChatStore::new(data.path().into());
        let q = format!("在本机的 \"{}\" 整理文献目录", papers.path().display());
        let console = LocalConsole::default();
        let receipt = handle(&q, &store, research_scope(&console), None)
            .await
            .unwrap()
            .unwrap();
        assert!(
            receipt.answer.contains("project-source.ris")
                && !receipt.answer.contains("private abstract")
        );
        assert!(receipt.request_id.is_none());
        let history = ChatStore::new(data.path().into()).load().await.unwrap().1;
        assert_eq!(history.history().len(), 1);
        assert!(!history
            .model_context(&Default::default())
            .to_string()
            .contains("project-source"));
        let rejected = handle("在本机执行训练", &store, research_scope(&console), None)
            .await
            .unwrap()
            .unwrap();
        assert!(rejected.answer.contains("计算任务需要分配给远端服务器"));
        assert!(store.jobs(false).await.unwrap().is_empty());
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires permission to create a Windows junction in the temporary directory"]
    fn rejects_windows_junctions_even_when_they_are_an_ancestor_of_the_request() {
        let area = tempfile::tempdir().unwrap();
        let root = area.path();
        fs::create_dir_all(root.join("target").join("subdir")).unwrap();
        let result = std::process::Command::new("cmd.exe")
            .args(["/D", "/C", "mklink", "/J", "link", "target"])
            .current_dir(root)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let result = catalog(&root.join("link").join("subdir"));
        fs::remove_dir(root.join("link")).unwrap();
        assert!(result.unwrap_err().contains("重解析点"));
    }

    #[cfg(unix)]
    #[test]
    fn skips_linked_files_and_rejects_linked_directories() {
        use std::os::unix::fs::symlink;
        let directory = tempfile::tempdir().unwrap();
        let external = tempfile::tempdir().unwrap();
        fs::write(external.path().join("private.pdf"), "").unwrap();
        symlink(
            external.path().join("private.pdf"),
            directory.path().join("linked.pdf"),
        )
        .unwrap();
        symlink(external.path(), directory.path().join("external")).unwrap();
        assert!(catalog(directory.path()).unwrap().contains("识别 0 份"));
        assert!(catalog(&directory.path().join("external")).is_err());
    }
}
