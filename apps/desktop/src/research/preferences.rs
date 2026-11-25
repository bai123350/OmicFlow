use crate::storage::chat::ChatStore;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SortOrder {
    Relevance,
    Newest,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum WorkType {
    All,
    Journal,
    Conference,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LiteratureSettings {
    pub(super) rows: u8,
    pub(super) sort: SortOrder,
    pub(super) from_year: Option<u16>,
    pub(super) to_year: Option<u16>,
    pub(super) work_type: WorkType,
}

impl Default for LiteratureSettings {
    fn default() -> Self {
        Self {
            rows: 5,
            sort: SortOrder::Relevance,
            from_year: None,
            to_year: None,
            work_type: WorkType::All,
        }
    }
}

impl LiteratureSettings {
    pub(super) fn description(&self) -> String {
        let years = match (self.from_year, self.to_year) {
            (Some(from), Some(to)) => format!("{from}–{to} 年"),
            (Some(from), None) => format!("{from} 年起"),
            (None, Some(to)) => format!("截至 {to} 年"),
            (None, None) => "全部年份".into(),
        };
        let kind = match self.work_type {
            WorkType::Journal => "期刊论文",
            WorkType::Conference => "会议论文",
            WorkType::All => "全部文献类型",
        };
        let order = match self.sort {
            SortOrder::Relevance => "按相关性",
            SortOrder::Newest => "按出版日期从新到旧",
        };
        format!("{years} · {kind} · {order} · 最多 {} 条", self.rows)
    }

    fn validate(&self) -> Result<(), String> {
        if !(1..=20).contains(&self.rows) {
            return Err("每次检索的书目数应为 1 至 20 条。".into());
        }
        for year in [self.from_year, self.to_year].into_iter().flatten() {
            if !(1000..=9999).contains(&year) {
                return Err("请输入四位出版年份。".into());
            }
        }
        if matches!((self.from_year, self.to_year), (Some(from), Some(to)) if from > to) {
            return Err("起始年份应早于或等于截止年份。".into());
        }
        Ok(())
    }

    pub(super) async fn load(store: &ChatStore) -> Result<Self, String> {
        let settings: Self = store.read_research_setting("literature").await?;
        settings.validate()?;
        Ok(settings)
    }

    async fn save(self, store: &ChatStore) -> Result<Self, String> {
        self.validate()?;
        store
            .write_research_setting("literature", self.clone())
            .await?;
        Ok(self)
    }
}

#[tauri::command]
pub(crate) async fn get_literature_settings(
    store: tauri::State<'_, ChatStore>,
) -> Result<LiteratureSettings, String> {
    LiteratureSettings::load(&store).await
}

#[tauri::command]
pub(crate) async fn save_literature_settings(
    settings: LiteratureSettings,
    store: tauri::State<'_, ChatStore>,
) -> Result<LiteratureSettings, String> {
    settings.save(&store).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn retains_filters_across_restarts_and_rejects_invalid_edits() {
        let data = tempfile::tempdir().unwrap();
        let store = ChatStore::new(data.path().into());
        assert_eq!(
            LiteratureSettings::load(&store).await.unwrap(),
            LiteratureSettings::default()
        );
        let settings = LiteratureSettings {
            rows: 20,
            sort: SortOrder::Newest,
            from_year: Some(2019),
            to_year: Some(2023),
            work_type: WorkType::Conference,
        };
        settings.clone().save(&store).await.unwrap();
        for invalid in [
            LiteratureSettings {
                rows: 0,
                ..settings.clone()
            },
            LiteratureSettings {
                rows: 21,
                ..settings.clone()
            },
            LiteratureSettings {
                to_year: Some(2010),
                ..settings.clone()
            },
            LiteratureSettings {
                from_year: Some(99),
                ..settings.clone()
            },
        ] {
            assert!(invalid.save(&store).await.is_err());
        }
        store.clear().await.unwrap();
        let reopened = ChatStore::new(data.path().into());
        assert_eq!(LiteratureSettings::load(&reopened).await.unwrap(), settings);
    }
}
