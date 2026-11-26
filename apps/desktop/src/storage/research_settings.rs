use super::chat::ChatStore;
use rusqlite::OptionalExtension;
use serde::{de::DeserializeOwned, Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ResearchSection {
    Agent,
    Literature,
    Report,
}

#[tauri::command]
pub(crate) async fn reset_research_settings(
    section: ResearchSection,
    store: tauri::State<'_, ChatStore>,
) -> Result<(), String> {
    let section = match section {
        ResearchSection::Agent => "agent",
        ResearchSection::Literature => "literature",
        ResearchSection::Report => "report",
    };
    store
        .run(move |conn| {
            conn.execute_batch(TABLE).map_err(|e| e.to_string())?;
            conn.execute(
                "DELETE FROM desktop_research_settings WHERE section=?1",
                [section],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        })
        .await
}

const TABLE: &str = "CREATE TABLE IF NOT EXISTS desktop_research_settings (
    section TEXT PRIMARY KEY, settings TEXT NOT NULL
)";

pub(super) fn read<T: DeserializeOwned + Default>(
    conn: &rusqlite::Connection,
    section: &str,
) -> Result<T, String> {
    conn.execute_batch(TABLE).map_err(|e| e.to_string())?;
    let saved: Option<String> = conn
        .query_row(
            "SELECT settings FROM desktop_research_settings WHERE section=?1",
            [section],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    match saved {
        Some(value) => serde_json::from_str(&value)
            .map_err(|_| "科研设置格式无效，可恢复此页默认设置。".into()),
        None => Ok(T::default()),
    }
}

impl ChatStore {
    pub(crate) async fn read_research_setting<T>(&self, section: &'static str) -> Result<T, String>
    where
        T: DeserializeOwned + Default + Send + 'static,
    {
        self.run(move |conn| read(&conn, section)).await
    }

    pub(crate) async fn write_research_setting<T>(
        &self,
        section: &'static str,
        value: T,
    ) -> Result<(), String>
    where
        T: Serialize + Send + 'static,
    {
        self.run(move |conn| write(&conn, section, &value)).await
    }

    /// Update a single part of a section without overwriting a concurrent edit.
    pub(crate) async fn update_research_setting<T>(
        &self,
        section: &'static str,
        update: impl FnOnce(&mut T) + Send + 'static,
    ) -> Result<T, String>
    where
        T: DeserializeOwned + Default + Serialize + Send + 'static,
    {
        self.run(move |mut conn| {
            let tx = conn
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .map_err(|e| e.to_string())?;
            let mut settings = read(&tx, section)?;
            update(&mut settings);
            write(&tx, section, &settings)?;
            tx.commit().map_err(|e| e.to_string())?;
            Ok(settings)
        })
        .await
    }
}

fn write<T: Serialize>(
    conn: &rusqlite::Connection,
    section: &str,
    value: &T,
) -> Result<(), String> {
    let value = serde_json::to_string(value).map_err(|e| e.to_string())?;
    conn.execute_batch(TABLE).map_err(|e| e.to_string())?;
    conn.execute(
        "INSERT INTO desktop_research_settings(section,settings) VALUES(?1,?2)
         ON CONFLICT(section) DO UPDATE SET settings=excluded.settings",
        [section, &value],
    )
    .map_err(|e| format!("保存科研设置失败：{e}"))?;
    Ok(())
}
