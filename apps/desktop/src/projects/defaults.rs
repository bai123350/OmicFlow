use super::LocalDirectory;
use crate::storage::{chat::ChatStore, research_settings};
use rusqlite::Connection;
use serde::Serialize;
use tauri::{State, WebviewWindow};

const SECTION: &str = "new_project_parent_directory";

#[derive(Serialize)]
pub(crate) struct View {
    path: Option<String>,
    available: bool,
}

fn load(conn: &Connection) -> Result<View, String> {
    let path: Option<String> = research_settings::read(conn, SECTION)?;
    let available = path
        .as_deref()
        .is_some_and(|path| LocalDirectory::open(path).is_ok());
    Ok(View { path, available })
}

fn save(conn: &Connection, path: Option<String>) -> Result<View, String> {
    let directory = path.as_deref().map(LocalDirectory::open).transpose()?;
    let path = directory.as_ref().map(|local| local.path.clone());
    research_settings::write(conn, SECTION, &path)?;
    Ok(View {
        available: path.is_some(),
        path,
    })
}

#[tauri::command]
pub(crate) async fn get_project_directory_default(
    window: WebviewWindow,
    store: State<'_, ChatStore>,
) -> Result<View, String> {
    if window.label() != "main" {
        return Err("请从主窗口读取项目目录。".into());
    }
    store.run(|conn| load(&conn)).await
}

#[tauri::command]
pub(crate) async fn save_project_directory_default(
    window: WebviewWindow,
    store: State<'_, ChatStore>,
    path: Option<String>,
) -> Result<View, String> {
    if window.label() != "main" {
        return Err("请从主窗口设置项目目录。".into());
    }
    store.run(move |conn| save(&conn, path)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn default_requires_an_existing_local_directory_and_survives_a_missing_directory() {
        let db = Connection::open_in_memory().unwrap();
        let sandbox = tempfile::tempdir().unwrap();
        let root = sandbox.path().join("projects");
        let missing = sandbox.path().join("missing");
        fs::create_dir(&root).unwrap();
        assert!(load(&db).unwrap().path.is_none());
        let valid = save(&db, Some(root.to_str().unwrap().into())).unwrap();
        assert!(valid.available);
        for invalid in [
            missing.to_str().unwrap(),
            "relative",
            r"\\example.test\share",
        ] {
            assert!(save(&db, Some(invalid.into())).is_err());
            assert_eq!(load(&db).unwrap().path, valid.path);
        }
        assert!(!missing.exists());
        fs::rename(&root, sandbox.path().join("moved")).unwrap();
        let stale = load(&db).unwrap();
        assert_eq!(stale.path, valid.path);
        assert!(!stale.available);
        assert!(save(&db, None).unwrap().path.is_none());
    }
}
