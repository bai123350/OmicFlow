//! Only a completed, committed workflow can seed a project skill. Proposals
//! are outside the skill catalogue until the user approves the exact preview.
use super::{validate_text, WorkflowTemplate};
use crate::{
    agent::specialists::Specialist,
    projects::{extensions::packages, ProjectStore},
    storage::{chat::ChatStore, report_exports},
};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

mod comparison;

const STALE: &str = "技能草稿已变化，请重新选择成功回执并预览。";

fn db(e: rusqlite::Error) -> String {
    format!("访问工作流技能草稿失败：{e}")
}

fn schema(c: &Connection) -> Result<(), String> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS workflow_skill_proposals (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        session INTEGER NOT NULL REFERENCES desktop_chat_sessions(id) ON DELETE CASCADE,
        project TEXT NOT NULL, receipt TEXT NOT NULL, title TEXT NOT NULL,
        steps INTEGER NOT NULL, created TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
        draft TEXT NOT NULL, revision INTEGER NOT NULL DEFAULT 0, preview TEXT,
        UNIQUE(session,project,receipt)
    )",
    )
    .map_err(db)?;
    comparison::schema(c)
}

pub(crate) fn clear(c: &Connection, session: i64) -> Result<(), String> {
    schema(c)?;
    c.execute(
        "DELETE FROM workflow_skill_proposals WHERE session=?1",
        [session],
    )
    .map_err(db)?;
    Ok(())
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Draft {
    description: String,
    inputs: String,
    procedure: String,
    failures: String,
}

impl Draft {
    fn markdown(&self, name: &str, receipt: &str) -> Result<String, String> {
        if !validate_text(&self.description, 400, true)
            || !validate_text(&self.inputs, 2000, true)
            || !validate_text(&self.procedure, 8192, true)
            || !validate_text(&self.failures, 2000, true)
        {
            return Err(
                "请填写技能说明、输入要求、执行步骤和失败案例，精简过长内容并移除凭据。".into(),
            );
        }
        self.render(name, receipt)
    }

    fn render(&self, name: &str, receipt: &str) -> Result<String, String> {
        let description =
            serde_json::to_string(self.description.trim()).map_err(|e| e.to_string())?;
        Ok(format!(
            "---\nname: {name}\ndescription: {description}\n---\n\
             来源工作流回执 {receipt}\n\n## 输入要求\n{}\n\n## 执行步骤\n{}\n\n## 失败案例与处理\n{}\n",
            self.inputs.trim(), self.procedure.trim(), self.failures.trim()
        ))
    }

    fn encode(&self) -> Result<String, String> {
        serde_json::to_string(self).map_err(|e| e.to_string())
    }
}

pub(super) struct Source {
    receipt: String,
    title: String,
    steps: usize,
    draft: Draft,
}

impl Source {
    // Use the actual dependency order and the expert instructions at run time.
    // Neither the user's material nor the model's output becomes instructions.
    pub(super) fn capture(
        template: &WorkflowTemplate,
        experts: &BTreeMap<String, Specialist>,
        receipt: &str,
    ) -> Result<Self, String> {
        let mut procedure = String::new();
        let layers = template.layers()?;
        let first = &template.steps[layers[0][0]].title;
        for (stage, layer) in layers.into_iter().enumerate() {
            for index in layer {
                let step = &template.steps[index];
                let deps = if step.depends_on.is_empty() {
                    "原始输入".into()
                } else {
                    step.depends_on.join("、")
                };
                procedure.push_str(&format!(
                    "阶段 {} · {}（{}）\n依据 {}。{}\n",
                    stage + 1,
                    step.title,
                    step.id,
                    deps,
                    step.instructions
                ));
                if let Some(expert) = step.specialist_id.as_ref().and_then(|id| experts.get(id)) {
                    procedure.push_str(&format!("{} · {}\n", expert.name, expert.instructions));
                }
                procedure.push('\n');
            }
        }
        Ok(Self {
            receipt: receipt.into(),
            title: template.title.clone(),
            steps: template.steps.len(),
            draft: Draft {
                description: template.title.clone(),
                inputs: format!("提交研究问题、适用范围和可核查的原始材料。\n{}", template.description).trim().into(),
                procedure: procedure.trim().into(),
                failures: format!("若「{first}」缺少必要材料，列出缺项并暂停依赖该步的判断。若来源互相矛盾，分别标注出处与不确定性，交由用户复核。"),
            },
        })
    }

    pub(super) fn record(
        &self,
        tx: &Transaction<'_>,
        project: &str,
        session: i64,
    ) -> Result<(), String> {
        report_exports::active_session(tx, Some(session))?;
        schema(tx)?;
        tx.execute("INSERT OR IGNORE INTO workflow_skill_proposals(session,project,receipt,title,steps,draft)
                    VALUES(?1,?2,?3,?4,?5,?6)",
                    params![session,project,self.receipt,self.title,self.steps,self.draft.encode()?]).map_err(db)?;
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Request {
    List,
    Open {
        id: i64,
    },
    Preview {
        id: i64,
        revision: i64,
        draft: Draft,
        dataset: Option<String>,
    },
    Suggest {
        id: i64,
        revision: i64,
        draft: Draft,
        dataset: String,
    },
    Answers {
        id: i64,
        revision: i64,
        digest: String,
        submission: comparison::Submission,
    },
    Approve {
        id: i64,
        revision: i64,
        digest: String,
        answer_hash: Option<String>,
    },
}

fn run(
    conn: &mut Connection,
    project: &str,
    session: i64,
    request: Request,
) -> Result<Value, String> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(db)?;
    report_exports::active_session(&tx, Some(session))?;
    schema(&tx)?;
    let result = match request {
        Request::List => {
            let mut stmt = tx
                .prepare(
                    "SELECT id,title,steps,receipt,created FROM workflow_skill_proposals
                WHERE session=?1 AND project=?2 ORDER BY id DESC LIMIT 100",
                )
                .map_err(db)?;
            let rows = stmt.query_map(params![session,project], |r| {
                Ok(json!({"id": r.get::<_,i64>(0)?, "title": r.get::<_,String>(1)?,
                    "steps":r.get::<_,usize>(2)?, "receipt":r.get::<_,String>(3)?, "created":r.get::<_,String>(4)?}))
            }).map_err(db)?.collect::<rusqlite::Result<Vec<_>>>().map_err(db)?;
            Value::Array(rows)
        }
        Request::Open { id }
        | Request::Suggest { id, .. }
        | Request::Preview { id, .. }
        | Request::Answers { id, .. }
        | Request::Approve { id, .. } => {
            let (receipt, mut revision, encoded, preview): (String, i64, String, Option<String>) =
                tx.query_row(
                    "SELECT receipt,revision,draft,preview FROM workflow_skill_proposals
                    WHERE id=?1 AND session=?2 AND project=?3",
                    params![id, session, project],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()
                .map_err(db)?
                .ok_or(STALE)?;
            if crate::models::contains_provider_key(&encoded) {
                return Err("此回执的指令包含已登记凭据，无法生成技能。".into());
            }
            let name = format!("workflow-{id}");
            let saved: Draft = serde_json::from_str(&encoded).map_err(|e| e.to_string())?;
            let cases = comparison::Dataset::load(&tx, project, session)?;
            match request {
                Request::Open { .. } => {
                    json!({"name":name,"draft":saved,"revision":revision,"dataset":cases.summary(),"history":comparison::history(&tx,id)?})
                }
                Request::Suggest {
                    revision: expected,
                    draft,
                    dataset,
                    ..
                } if revision == expected => {
                    cases.verify(Some(&dataset))?;
                    cases.suggest(draft, &name, &receipt)?
                }
                Request::Preview {
                    revision: expected,
                    draft,
                    dataset,
                    ..
                } if revision == expected => {
                    cases.verify(dataset.as_deref())?;
                    let markdown = draft.markdown(&name, &receipt)?;
                    let digest = packages::workflow_package(&tx, project, &markdown, None)?;
                    revision += 1;
                    let comparison = cases.preview(&tx, id, revision, &saved, &draft, &digest)?;
                    tx.execute("UPDATE workflow_skill_proposals SET revision=?2,draft=?3,preview=?4 WHERE id=?1",
                        params![id,revision,draft.encode()?,digest]).map_err(db)?;
                    json!({"revision":revision,"markdown":markdown,"digest":digest,"comparison":comparison})
                }
                Request::Answers {
                    revision: expected,
                    digest,
                    submission,
                    ..
                } if revision == expected && preview.as_ref() == Some(&digest) => {
                    let markdown = saved.markdown(&name, &receipt)?;
                    if packages::workflow_package(&tx, project, &markdown, None)? != digest {
                        return Err(STALE.into());
                    }
                    cases.record_answers(&tx, id, revision, &saved, &digest, submission)?
                }
                Request::Approve {
                    revision: expected,
                    digest,
                    answer_hash,
                    ..
                } if revision == expected && preview.as_ref() == Some(&digest) => {
                    let markdown = saved.markdown(&name, &receipt)?;
                    cases.approve(&tx, id, revision, &saved, &digest, answer_hash.as_deref())?;
                    packages::workflow_package(&tx, project, &markdown, Some(&digest))?;
                    tx.execute("UPDATE workflow_skill_proposals SET revision=revision+1,preview=NULL WHERE id=?1", [id]).map_err(db)?;
                    json!({"name": name})
                }
                _ => return Err(STALE.into()),
            }
        }
    };
    tx.commit().map_err(db)?;
    Ok(result)
}

#[tauri::command]
pub(crate) async fn workflow_skill(
    project_path: String,
    session_id: i64,
    request: Request,
    projects: tauri::State<'_, ProjectStore>,
    store: tauri::State<'_, ChatStore>,
) -> Result<Value, String> {
    projects.registered_name(project_path.clone()).await?;
    store
        .run(move |mut conn| run(&mut conn, &project_path, session_id, request))
        .await
}

#[cfg(test)]
mod tests;
