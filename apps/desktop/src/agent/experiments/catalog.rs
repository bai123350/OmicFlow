use crate::{servers::ssh, storage::chat::ChatStore};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Recipe {
    pub(crate) name: String,
    pub(crate) host: String,
    pub(crate) root: String,
    pub(crate) script: String,
    pub(crate) script_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) dataset_output: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) input_check: Option<super::input_check::Rules>,
    pub(crate) inputs: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) companions: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) environment_lock: Option<super::environment::Lock>,
    pub(crate) parameters: BTreeMap<String, Vec<String>>,
    pub(crate) max_seconds: u32,
}

pub(super) fn db(error: rusqlite::Error) -> String {
    format!("读写已登记实验失败：{error}")
}

pub(super) fn project_key(project: &str) -> Result<String, String> {
    if project.is_empty() || project.len() > 4096 || project.chars().any(char::is_control) {
        return Err("实验需要已打开的项目。".into());
    }
    Ok(project.to_owned())
}

// These paths are interpreted on the Linux host, including on a Windows desktop.
// The runner also checks filesystem links when opening each registered path.
fn relative_file(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 4096
        && !value.contains('\\')
        && !value.contains(':')
        && !value.chars().any(char::is_control)
        && value
            .split('/')
            .all(|part| !part.is_empty() && !matches!(part, "." | "..") && part.len() <= 255)
        && value.split('/').next() != Some(".omicflow-runs")
}

fn script_language(script: &str) -> Option<&'static str> {
    let ext = std::path::Path::new(script).extension()?.to_str()?;
    [("py", "Python"), ("r", "R")]
        .into_iter()
        .find_map(|(suffix, language)| ext.eq_ignore_ascii_case(suffix).then_some(language))
}

fn dataset_format(path: &str) -> Option<&'static str> {
    let (_, suffix) = path.rsplit_once('.')?;
    ["csv", "tsv", "parquet", "arrow", "feather", "rds"]
        .into_iter()
        .find(|format| suffix.eq_ignore_ascii_case(format))
}

pub(super) fn validate_script(root: &str, script: &str) -> Result<(), String> {
    if root.len() > 4096 || !root.strip_prefix('/').is_some_and(relative_file) {
        return Err("实验根目录须为 Linux 绝对目录，不能包含空路径段、. 或 ..。".into());
    }
    if !relative_file(script) || script_language(script).is_none() {
        return Err("请选择实验根目录下的 .py 或 .R 脚本。".into());
    }
    Ok(())
}

fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 80
        && value.starts_with(char::is_alphanumeric)
        && value
            .chars()
            .all(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.'))
}

impl Recipe {
    pub(super) fn selection_fields(&self) -> serde_json::Value {
        serde_json::json!({
            "name": self.name,
            "language": script_language(&self.script),
            "dataset_format": self.dataset_output.as_deref().and_then(dataset_format),
            "inputs": self.inputs.keys().collect::<Vec<_>>(),
            "parameters": self.parameters,
            "max_seconds": self.max_seconds,
        })
    }

    pub(super) fn validate(&self) -> Result<(), String> {
        self.validate_fields()?;
        match &self.environment_lock {
            Some(lock) if !lock.valid_for(self) => Err("登记环境和输入文件的指纹无效。".into()),
            None if !self.companions.is_empty() => {
                Err("附加文件需要锁定 Python 标准库环境。".into())
            }
            _ => Ok(()),
        }
    }

    pub(super) fn validate_fields(&self) -> Result<(), String> {
        if let Some(check) = &self.input_check {
            check.encode()?;
            if self
                .inputs
                .values()
                .any(|p| !matches!(dataset_format(p), Some("csv" | "tsv")))
            {
                return Err("启用预检时，全部主输入须为 CSV 或 TSV。".into());
            }
        }
        if self.name.trim() != self.name
            || self.name.is_empty()
            || self.name.len() > 160
            || self.name.chars().any(char::is_control)
        {
            return Err("实验名称须为不超过 160 字节的单行文字。".into());
        }
        ssh::validate_host(&self.host)?;
        validate_script(&self.root, &self.script)?;
        if !super::transport::digest(&self.script_sha256) {
            return Err("脚本 SHA-256 须为从实验主机核验取得的 64 位小写十六进制摘要。".into());
        }
        if let Some(path) = &self.dataset_output {
            if !relative_file(path)
                || path.split('/').any(|part| part.starts_with('.'))
                || path.eq_ignore_ascii_case("metrics.csv")
                || dataset_format(path).is_none()
            {
                return Err("输出数据集须为运行目录内的 CSV、TSV、Parquet、Arrow、Feather 或 RDS 文件，不能使用隐藏路径或根目录中的 metrics.csv。".into());
            }
        }
        if self.inputs.is_empty()
            || self.inputs.len() > 64
            || self.inputs.iter().any(|(alias, path)| {
                !identifier(alias) || !relative_file(path) || path == &self.script
            })
        {
            return Err("请登记 1 至 64 个具名输入，每个输入应指向根目录内的独立数据文件。".into());
        }
        if self.companions.len() > 16
            || self.companions.values().collect::<BTreeSet<_>>().len() != self.companions.len()
            || self.companions.iter().any(|(alias, path)| {
                !identifier(alias)
                    || self.inputs.contains_key(alias)
                    || !relative_file(path)
                    || path == &self.script
                    || self.inputs.values().any(|p| p == path)
            })
        {
            return Err("最多登记 16 个附加文件，名称和路径不能重复或与主输入冲突。".into());
        }
        if self.parameters.len() > 64
            || self.parameters.iter().any(|(key, values)| {
                !identifier(key)
                    || values.is_empty()
                    || values.len() > 128
                    || values.iter().any(|value| {
                        value.is_empty()
                            || value.len() > 4096
                            || value.trim() != value
                            || value.chars().any(char::is_control)
                    })
                    || values.iter().collect::<BTreeSet<_>>().len() != values.len()
            })
        {
            return Err("参数必须具名；每个参数须登记 1 至 128 个不同的单行可选值。".into());
        }
        if !(1..=86_400).contains(&self.max_seconds) {
            return Err("实验时限须在 1 至 86400 秒内。".into());
        }
        Ok(())
    }

    pub(super) fn check_selection(
        &self,
        input: &str,
        params: &BTreeMap<String, String>,
        seconds: u32,
    ) -> Result<(), String> {
        if !self.inputs.contains_key(input) {
            return Err("请选择该实验已登记的输入。".into());
        }
        if params.len() != self.parameters.len()
            || self.parameters.iter().any(|(name, choices)| {
                !params
                    .get(name)
                    .is_some_and(|selected| choices.contains(selected))
            })
        {
            return Err("每个已登记参数均须选择一个允许值。".into());
        }
        if seconds == 0 || seconds > self.max_seconds {
            return Err("本次时限超出该实验允许的范围。".into());
        }
        Ok(())
    }
}

fn initialize(conn: &Connection) -> Result<(), String> {
    conn.execute_batch("CREATE TABLE IF NOT EXISTS desktop_experiment_recipes(
        project TEXT NOT NULL, name TEXT NOT NULL, recipe TEXT NOT NULL, PRIMARY KEY(project,name));")
        .map_err(db)
}

pub(super) fn lookup(conn: &Connection, project: &str, name: &str) -> Result<Recipe, String> {
    initialize(conn)?;
    let json: String = conn
        .query_row(
            "SELECT recipe FROM desktop_experiment_recipes WHERE project=?1 AND name=?2",
            params![project, name],
            |row| row.get(0),
        )
        .optional()
        .map_err(db)?
        .ok_or("当前项目没有这个已登记的实验。")?;
    serde_json::from_str(&json).map_err(|_| "已登记的实验配方无法读取。".into())
}

pub(super) async fn save_recipe(
    store: &ChatStore,
    project: &str,
    recipe: Recipe,
) -> Result<(), String> {
    let project = project_key(project)?;
    recipe.validate()?;
    let encoded = serde_json::to_string(&recipe).map_err(|e| e.to_string())?;
    if encoded.len() > 96 * 1024 {
        return Err("实验配方超过 96 KiB，请减少文件、参数或可选值。".into());
    }
    store
        .run(move |conn| {
            initialize(&conn)?;
            conn.execute(
                "INSERT INTO desktop_experiment_recipes(project,name,recipe) VALUES(?1,?2,?3)
            ON CONFLICT(project,name) DO UPDATE SET recipe=excluded.recipe",
                params![project, recipe.name, encoded],
            )
            .map_err(db)?;
            Ok(())
        })
        .await
}

pub(super) async fn recipes(store: &ChatStore, project: &str) -> Result<Vec<Recipe>, String> {
    let project = project_key(project)?;
    store.run(move |conn| all(&conn, &project)).await
}

pub(super) fn all(conn: &Connection, project: &str) -> Result<Vec<Recipe>, String> {
    initialize(conn)?;
    let mut stmt = conn
        .prepare("SELECT recipe FROM desktop_experiment_recipes WHERE project=?1 ORDER BY name")
        .map_err(db)?;
    let rows = stmt
        .query_map([project], |row| row.get::<_, String>(0))
        .map_err(db)?;
    rows.map(|row| {
        serde_json::from_str(&row.map_err(db)?).map_err(|_| "已登记的实验配方无法读取。".to_owned())
    })
    .collect()
}
