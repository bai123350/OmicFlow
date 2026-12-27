use crate::{
    models,
    storage::{chat::ChatStore, research_settings},
};
use rusqlite::{Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) mod checkpoint;
mod runtime;
pub(crate) mod skill;
pub(crate) use runtime::execute;

const SECTION: &str = "workflow_templates";

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct WorkflowTemplate {
    id: String,
    title: String,
    #[serde(default)]
    description: String,
    steps: Vec<Step>,
    #[serde(default)]
    builtin: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
struct Step {
    id: String,
    title: String,
    instructions: String,
    #[serde(default)]
    depends_on: Vec<String>,
    #[serde(default)]
    specialist_id: Option<String>,
}

fn builtins() -> Vec<WorkflowTemplate> {
    serde_json::from_str(include_str!("builtins.json")).expect("valid bundled workflow templates")
}

fn custom(conn: &Connection) -> Result<BTreeMap<String, WorkflowTemplate>, String> {
    research_settings::read(conn, SECTION)
}

fn find(conn: &Connection, id: &str) -> Result<WorkflowTemplate, String> {
    if let Some(item) = builtins().into_iter().find(|item| item.id == id) {
        return Ok(item);
    }
    custom(conn)?
        .remove(id)
        .ok_or_else(|| "找不到选定的工作流。".into())
}

pub(crate) fn workflow_exists(conn: &Connection, id: &str) -> Result<bool, String> {
    Ok(builtins().iter().any(|item| item.id == id) || custom(conn)?.contains_key(id))
}

pub(crate) fn uses_specialist(conn: &Connection, id: &str) -> Result<bool, String> {
    Ok(builtins()
        .into_iter()
        .chain(custom(conn)?.into_values())
        .any(|item| {
            item.steps
                .iter()
                .any(|step| step.specialist_id.as_deref() == Some(id))
        }))
}

fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn validate_text(text: &str, max: usize, required: bool) -> bool {
    (!required || !text.trim().is_empty())
        && text.chars().count() <= max
        && !text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        && !models::contains_provider_key(text)
}

impl WorkflowTemplate {
    fn layers(&self) -> Result<Vec<Vec<usize>>, String> {
        if !valid_id(&self.id)
            || !validate_text(&self.title, 80, true)
            || !validate_text(&self.description, 400, false)
        {
            return Err(
                "请填写有效的工作流标识、名称（最多 80 字）和说明（最多 400 字），并移除凭据。"
                    .into(),
            );
        }
        if !(1..=8).contains(&self.steps.len()) {
            return Err("每个工作流需要 1 至 8 个步骤。".into());
        }
        let ids: BTreeSet<_> = self.steps.iter().map(|step| step.id.as_str()).collect();
        if ids.len() != self.steps.len() {
            return Err("工作流步骤标识重复。".into());
        }
        for step in &self.steps {
            if !valid_id(&step.id)
                || !validate_text(&step.title, 80, true)
                || !validate_text(&step.instructions, 1000, true)
            {
                return Err(
                    "每步需要有效标识、名称（最多 80 字）和指令（最多 1000 字），并移除凭据。"
                        .into(),
                );
            }
            let deps: BTreeSet<_> = step.depends_on.iter().map(String::as_str).collect();
            if deps.len() != step.depends_on.len() || !deps.is_subset(&ids) {
                return Err(format!("「{}」的前置步骤重复或不存在。", step.title));
            }
        }
        let mut completed = BTreeSet::new();
        let mut layers = Vec::new();
        while completed.len() < self.steps.len() {
            let ready: Vec<_> = self
                .steps
                .iter()
                .enumerate()
                .filter(|(_, step)| {
                    !completed.contains(step.id.as_str())
                        && step
                            .depends_on
                            .iter()
                            .all(|id| completed.contains(id.as_str()))
                })
                .map(|(index, _)| index)
                .collect();
            if ready.is_empty() {
                return Err("工作流的步骤之间存在循环依赖。".into());
            }
            completed.extend(ready.iter().map(|&i| self.steps[i].id.as_str()));
            layers.push(ready);
        }
        Ok(layers)
    }
}

#[tauri::command]
pub(crate) async fn list_workflow_templates(
    store: tauri::State<'_, ChatStore>,
) -> Result<Vec<WorkflowTemplate>, String> {
    store
        .run(|conn| {
            Ok(builtins()
                .into_iter()
                .chain(custom(&conn)?.into_values())
                .collect())
        })
        .await
}

fn save(
    conn: &mut Connection,
    item: WorkflowTemplate,
    previous: Option<&WorkflowTemplate>,
) -> Result<WorkflowTemplate, String> {
    item.layers()?;
    if item.builtin || builtins().iter().any(|row| row.id == item.id) {
        return Err("内置工作流只读。复制后可编辑。".into());
    }
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    for id in item
        .steps
        .iter()
        .filter_map(|step| step.specialist_id.as_deref())
    {
        super::specialists::find(&tx, id)?;
    }
    let mut all = custom(&tx)?;
    if all.get(&item.id) != previous {
        return Err("工作流已被修改或删除，请重新读取后再保存。".into());
    }
    all.insert(item.id.clone(), item.clone());
    research_settings::write(&tx, SECTION, &all)?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(item)
}

#[tauri::command]
pub(crate) async fn save_workflow_template(
    template: WorkflowTemplate,
    previous: Option<WorkflowTemplate>,
    store: tauri::State<'_, ChatStore>,
) -> Result<WorkflowTemplate, String> {
    store
        .run(move |mut conn| save(&mut conn, template, previous.as_ref()))
        .await
}

fn delete(
    conn: &mut Connection,
    id: &str,
    previous: Option<&WorkflowTemplate>,
) -> Result<(), String> {
    if builtins().iter().any(|row| row.id == id) {
        return Err("内置工作流只读。".into());
    }
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    if super::quick_actions::uses_workflow(&tx, id)? {
        return Err("有快捷动作绑定此工作流，请先解除绑定。".into());
    }
    let mut all = custom(&tx)?;
    if all.get(id) != previous {
        return Err("工作流已被修改或删除，请重新读取后再删除。".into());
    }
    all.remove(id).ok_or("找不到选定的工作流。")?;
    research_settings::write(&tx, SECTION, &all)?;
    tx.commit().map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) async fn delete_workflow_template(
    id: String,
    previous: Option<WorkflowTemplate>,
    store: tauri::State<'_, ChatStore>,
) -> Result<(), String> {
    store
        .run(move |mut conn| delete(&mut conn, &id, previous.as_ref()))
        .await
}

#[cfg(test)]
mod tests;
