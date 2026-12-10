#[cfg(any(windows, test))]
mod composer_files;
pub(crate) mod defaults;
pub(crate) mod delivery;
pub(crate) mod evidence_package;
pub(crate) mod extensions;
pub(crate) mod literature_summary;
pub(crate) mod picker;
pub(crate) mod report;

use kagent_core::agent::research::valid_folder_name;
use rusqlite::{params, Connection, TransactionBehavior};
use serde::Serialize;
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};
use tauri::State;

const RECENT_LIMIT: usize = 32;

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Project {
    name: String,
    path: String,
}

#[derive(Clone)]
pub struct ProjectStore {
    database: Arc<Mutex<Connection>>,
}

impl ProjectStore {
    pub fn open(directory: PathBuf) -> Result<Self, String> {
        let db = crate::storage::open_database(&directory, "projects.sqlite3", |db| {
            db.execute_batch(
                "CREATE TABLE IF NOT EXISTS recent_projects (
                id INTEGER PRIMARY KEY, path TEXT NOT NULL UNIQUE, name TEXT NOT NULL
            )",
            )
            .map_err(db_error)
        })?;
        Ok(Self {
            database: Arc::new(Mutex::new(db)),
        })
    }

    #[cfg(test)]
    pub fn new(directory: PathBuf) -> Self {
        Self::open(directory).unwrap()
    }

    #[cfg(test)]
    pub(crate) fn test_project(&self, parent: &Path, name: &str) -> String {
        self.register(parent.to_str().unwrap(), Some(name))
            .unwrap()
            .path
    }

    fn connect(&self) -> Result<MutexGuard<'_, Connection>, String> {
        self.database
            .lock()
            .map_err(|_| "项目数据库连接已中断".into())
    }

    fn register(&self, directory: &str, new_name: Option<&str>) -> Result<Project, String> {
        let directory = LocalDirectory::open(directory)?;
        let mut path = PathBuf::from(&directory.path);
        if let Some(name) = new_name {
            if !valid_folder_name(name) || name.trim().is_empty() {
                return Err("请输入一个有效的文件夹名，名称中不能含路径或设备名。".into());
            }
            path.push(name);
        }
        let path_text = path.to_str().ok_or("项目路径需要是有效的 Unicode 文本。")?;
        #[cfg(windows)]
        if !kagent_core::agent::research::valid_local_research_path(path_text) {
            return Err("项目路径超出本机文献目录支持的范围。".into());
        }
        let project = Project {
            name: path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(path_text)
                .into(),
            path: path_text.into(),
        };
        let mut db = self.connect()?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_error)?;
        // Reopening a directory gives it the newest id in the same transaction as pruning.
        tx.execute(
            "INSERT OR REPLACE INTO recent_projects(path, name) VALUES (?1, ?2)",
            params![project.path, project.name],
        )
        .map_err(db_error)?;
        tx.execute(
            "DELETE FROM recent_projects WHERE id NOT IN
                (SELECT id FROM recent_projects ORDER BY id DESC LIMIT ?1)",
            [RECENT_LIMIT],
        )
        .map_err(db_error)?;
        if new_name.is_some() {
            fs::create_dir(&path).map_err(|e| {
                if e.kind() == ErrorKind::AlreadyExists {
                    "该名称已存在。可以打开已有项目，或换一个名称。".to_string()
                } else {
                    format!("无法创建项目文件夹：{e}")
                }
            })?;
        }
        tx.commit().map_err(|e| {
            if new_name.is_some() {
                format!(
                    "文件夹 {} 已创建，保存项目记录失败。可用「打开项目」重新登记：{e}",
                    project.path
                )
            } else {
                db_error(e)
            }
        })?;
        Ok(project)
    }

    fn list(&self) -> Result<Vec<Project>, String> {
        let db = self.connect()?;
        let mut query = db
            .prepare("SELECT name, path FROM recent_projects ORDER BY id DESC LIMIT ?1")
            .map_err(db_error)?;
        let rows = query
            .query_map([RECENT_LIMIT], |row| {
                Ok(Project {
                    name: row.get(0)?,
                    path: row.get(1)?,
                })
            })
            .map_err(db_error)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(db_error)
    }

    async fn run<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&Self) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        let store = self.clone();
        tauri::async_runtime::spawn_blocking(move || operation(&store))
            .await
            .map_err(|e| format!("无法访问本机项目：{e}"))?
    }

    pub(crate) async fn registered_name(&self, path: String) -> Result<String, String> {
        self.run(move |store| {
            if !Path::new(&path).is_dir() {
                return Err("项目目录当前不可用。".into());
            }
            store
                .connect()?
                .query_row(
                    "SELECT name FROM recent_projects WHERE path=?1",
                    [path],
                    |row| row.get(0),
                )
                .map_err(|_| "请先打开要共享的项目。".into())
        })
        .await
    }
}

fn db_error(error: rusqlite::Error) -> String {
    format!("无法读写最近项目：{error}")
}

/// Keep validated ancestors open through creation, registration or shell folder selection.
struct LocalDirectory {
    path: String,
    #[cfg(windows)]
    _ancestors: Vec<fs::File>,
}

impl LocalDirectory {
    fn open(directory: &str) -> Result<Self, String> {
        let input = Path::new(directory);
        #[cfg(windows)]
        let ancestors = {
            if !kagent_core::agent::research::valid_local_research_path(directory) {
                return Err("请选择带盘符的本机绝对目录。".into());
            }
            crate::research::local::hold_local_directories(input)?
        };
        #[cfg(not(windows))]
        check_local_directory(input)?;
        let canonical = fs::canonicalize(input).map_err(|e| format!("无法打开项目目录：{e}"))?;
        let path = canonical
            .to_str()
            .ok_or("项目路径需要是有效的 Unicode 文本。")?;
        #[cfg(windows)]
        let path = path.strip_prefix(r"\\?\").unwrap_or(path);
        Ok(Self {
            path: path.to_owned(),
            #[cfg(windows)]
            _ancestors: ancestors,
        })
    }
}

#[cfg(not(windows))]
fn check_local_directory(path: &Path) -> Result<(), String> {
    if !path.is_absolute()
        || path
            .components()
            .any(|c| c == std::path::Component::ParentDir)
    {
        return Err("请选择本机绝对目录。".into());
    }
    for ancestor in path.ancestors() {
        if !fs::symlink_metadata(ancestor)
            .map_err(|e| format!("无法检查项目目录：{e}"))?
            .is_dir()
        {
            return Err("请选择普通目录，路径不能经过链接。".into());
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn project_create(
    store: State<'_, ProjectStore>,
    parent: String,
    name: String,
) -> Result<Project, String> {
    store.run(move |s| s.register(&parent, Some(&name))).await
}

#[tauri::command]
pub async fn project_open(store: State<'_, ProjectStore>, path: String) -> Result<Project, String> {
    store.run(move |s| s.register(&path, None)).await
}

#[tauri::command]
pub async fn project_list(store: State<'_, ProjectStore>) -> Result<Vec<Project>, String> {
    store.run(ProjectStore::list).await
}

#[cfg(test)]
mod tests;
