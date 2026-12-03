use crate::{projects::ProjectStore, storage::chat::ChatStore, token_usage};
use chrono::{Days, Local, NaiveDate};
use rusqlite::TransactionBehavior;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};

const MAX_ENTRIES: u64 = 150_000;
const SCAN_LIMIT: Duration = Duration::from_secs(4);

#[derive(Default, Serialize)]
struct Footprint {
    bytes: u64,
    files: u64,
    unreadable: u64,
    skipped_links: u64,
    partial: bool,
}

#[derive(Serialize)]
pub(crate) struct Overview {
    app_path: PathBuf,
    app: Footprint,
    project: Option<Footprint>,
    conversations: u64,
    usage_calls: u64,
}

fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes()
            & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
            != 0
        {
            return true;
        }
    }
    metadata.file_type().is_symlink()
}

fn measure(root: PathBuf, limit: u64, deadline: Instant) -> Footprint {
    let mut footprint = Footprint::default();
    let mut pending = vec![root];
    let mut visited = 0;
    while let Some(path) = pending.pop() {
        if visited >= limit || Instant::now() >= deadline {
            footprint.partial = true;
            break;
        }
        visited += 1;
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(_) => {
                footprint.unreadable += 1;
                continue;
            }
        };
        if is_link(&metadata) {
            footprint.skipped_links += 1;
        } else if metadata.is_file() {
            footprint.bytes = footprint.bytes.saturating_add(metadata.len());
            footprint.files += 1;
        } else if metadata.is_dir() {
            match fs::read_dir(&path) {
                Ok(entries) => {
                    for entry in entries {
                        if visited + pending.len() as u64 >= limit || Instant::now() >= deadline {
                            footprint.partial = true;
                            break;
                        }
                        match entry {
                            Ok(entry) => pending.push(entry.path()),
                            Err(_) => footprint.unreadable += 1,
                        }
                    }
                }
                Err(_) => footprint.unreadable += 1,
            }
        }
    }
    footprint
}

#[tauri::command]
pub(crate) async fn read_storage_overview(
    project_path: Option<String>,
    store: tauri::State<'_, ChatStore>,
    projects: tauri::State<'_, ProjectStore>,
) -> Result<Overview, String> {
    if let Some(path) = project_path.clone() {
        projects.registered_name(path).await?;
    }
    let (conversations, usage_calls) = store
        .run(|conn| {
            crate::storage::sessions::initialize(&conn).map_err(|e| e.to_string())?;
            let conversations = conn
                .query_row("SELECT COUNT(*) FROM desktop_chat_sessions", [], |r| {
                    r.get(0)
                })
                .map_err(|e| e.to_string())?;
            let usage = token_usage::count_before(&conn, None)?;
            Ok((conversations, usage))
        })
        .await?;
    let app_path = store.data_dir().to_path_buf();
    tauri::async_runtime::spawn_blocking(move || {
        let app = measure(app_path.clone(), MAX_ENTRIES, Instant::now() + SCAN_LIMIT);
        let project = project_path.map(|path| {
            measure(
                PathBuf::from(path),
                MAX_ENTRIES,
                Instant::now() + SCAN_LIMIT,
            )
        });
        Overview {
            app_path,
            app,
            project,
            conversations,
            usage_calls,
        }
    })
    .await
    .map_err(|_| "无法计算本机存储占用。".into())
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Retention {
    Month,
    Quarter,
    Year,
}

impl Retention {
    fn cutoff(&self, today: NaiveDate) -> Option<String> {
        let days = match self {
            Self::Month => 29,
            Self::Quarter => 89,
            Self::Year => 364,
        };
        today
            .checked_sub_days(Days::new(days))
            .map(|date| date.to_string())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Cleanup {
    before: String,
    calls: u64,
}

#[tauri::command]
pub(crate) async fn preview_storage_cleanup(
    retention: Retention,
    store: tauri::State<'_, ChatStore>,
) -> Result<Cleanup, String> {
    let before = retention
        .cutoff(Local::now().date_naive())
        .ok_or("无法计算保留日期。")?;
    store
        .run(move |conn| {
            Ok(Cleanup {
                calls: token_usage::count_before(&conn, Some(&before))?,
                before,
            })
        })
        .await
}

fn apply_cleanup(
    conn: &mut rusqlite::Connection,
    retention: Retention,
    today: NaiveDate,
    preview: &Cleanup,
) -> Result<u64, String> {
    let before = retention.cutoff(today).ok_or("无法计算保留日期。")?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    if before != preview.before || token_usage::count_before(&tx, Some(&before))? != preview.calls {
        return Err("用量记录或日期已变更，请重新预览后再清理。".into());
    }
    let deleted = token_usage::delete_before(&tx, &before)?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(deleted as u64)
}

#[tauri::command]
pub(crate) async fn apply_storage_cleanup(
    retention: Retention,
    preview: Cleanup,
    store: tauri::State<'_, ChatStore>,
) -> Result<u64, String> {
    store
        .run(move |mut conn| {
            apply_cleanup(&mut conn, retention, Local::now().date_naive(), &preview)
        })
        .await
}

#[tauri::command]
pub(crate) async fn compact_conversation_database(
    store: tauri::State<'_, ChatStore>,
) -> Result<(), String> {
    let _idle = store
        .session_gate
        .try_write()
        .map_err(|_| "对话正在运行，请稍后整理会话数据库。")?;
    store
        .run(|conn| {
            conn.execute_batch("VACUUM")
                .map_err(|_| "暂时无法整理对话数据库，请稍后重试。".into())
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_partial_counts_when_measurement_hits_its_bound() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir(tmp.path().join("sub")).unwrap();
        fs::write(tmp.path().join("a.txt"), b"12").unwrap();
        fs::write(tmp.path().join("sub/b.txt"), b"345").unwrap();
        let scan = |limit| measure(tmp.path().to_owned(), limit, Instant::now() + SCAN_LIMIT);
        let all = scan(10);
        assert_eq!((all.bytes, all.files, all.partial), (5, 2, false));
        assert!(scan(1).partial);
    }

    #[test]
    fn stale_cleanup_is_rejected_and_keeps_recent_calls() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 3).unwrap();
        let mut conn = rusqlite::Connection::open_in_memory().unwrap();
        token_usage::count_before(&conn, None).unwrap();
        conn.execute_batch("INSERT INTO model_usage (call_id,day,provider,model) VALUES ('old','2026-07-01','fixture','one'),('recent','2026-11-04','fixture','two')").unwrap();
        let mut preview = Cleanup {
            before: "2026-11-04".into(),
            calls: 0,
        };
        assert!(apply_cleanup(&mut conn, Retention::Month, day, &preview).is_err());
        preview.calls = 1;
        assert_eq!(
            apply_cleanup(&mut conn, Retention::Month, day, &preview).unwrap(),
            1
        );
        assert_eq!(token_usage::count_before(&conn, None).unwrap(), 1);
        assert_eq!(
            token_usage::count_before(&conn, Some(&preview.before)).unwrap(),
            0
        );
    }

    #[cfg(unix)]
    #[test]
    fn scan_counts_links_without_following_them() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("other"), b"external").unwrap();
        std::os::unix::fs::symlink(outside.path(), tmp.path().join("outside")).unwrap();
        let total = measure(tmp.path().to_owned(), 10, Instant::now() + SCAN_LIMIT);
        assert_eq!((total.bytes, total.files, total.skipped_links), (0, 0, 1));
    }
}
